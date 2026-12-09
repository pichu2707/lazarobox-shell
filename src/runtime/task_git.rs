//! The git work of the task board (task-board S2): a task's worktree and the
//! sizes of the worktrees. Each command runs on its own thread and answers
//! once; the UI thread never waits for git or the disk.

use std::{
    ffi::OsString,
    fs,
    io::Read,
    os::unix::fs::MetadataExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use super::{ai_detect::find_on_path, workspace};
use crate::core::tasks::{
    TaskId,
    launch::{
        self, Size, TaskGitCmd, TaskGitReply, base_ref, branch_name, validate, worktree_path,
    },
};

/// The longest a `Sizes` command counts, all its folders together; a bigger
/// tree answers `at least`.
const SIZE_CAP: Duration = Duration::from_secs(5);

/// The git variables that would send git to another repo than `-C` names.
const GIT_ENV: [&str; 10] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_DISCOVERY_ACROSS_FILESYSTEM",
    "GIT_PREFIX",
];
/// The runtime's handle on the git work.
pub struct TaskGit {
    replies: tokio::sync::mpsc::Sender<TaskGitReply>,
    /// The `PATH` the terminal agents are looked up on.
    path: OsString,
}

pub fn spawn(replies: tokio::sync::mpsc::Sender<TaskGitReply>, path: OsString) -> TaskGit {
    TaskGit { replies, path }
}

impl TaskGit {
    /// Starts the command on a thread; returns at once. A thread that cannot
    /// start answers with a failure.
    pub fn send(&self, cmd: TaskGitCmd) {
        let seq = seq_of(&cmd);
        let replies = self.replies.clone();
        let path = self.path.clone();
        let started = std::thread::Builder::new()
            .name("task-git".to_owned())
            .spawn(move || {
                let reply = catch_unwind(AssertUnwindSafe(|| {
                    handle(
                        &Git {
                            path,
                            ..Git::default()
                        },
                        cmd,
                    )
                }));
                let reply = reply.unwrap_or_else(|_| failed(seq, "an internal error stopped git"));
                let _ = replies.blocking_send(reply);
            });
        if started.is_err() {
            let _ = self
                .replies
                .try_send(failed(seq, "git could not be started"));
        }
    }
}

/// The answer for a command with no thread to run it.
pub fn unavailable(cmd: &TaskGitCmd) -> TaskGitReply {
    failed(seq_of(cmd), "tasks: the git thread is not running")
}

fn seq_of(cmd: &TaskGitCmd) -> u64 {
    match cmd {
        TaskGitCmd::Sizes { seq, .. } | TaskGitCmd::Add { seq, .. } => *seq,
        TaskGitCmd::Agents => 0,
    }
}

fn failed(seq: u64, reason: &str) -> TaskGitReply {
    TaskGitReply::Failed {
        seq,
        reason: reason.to_owned(),
    }
}

/// The git program, and how long a query and a `worktree add` may run.
struct Git {
    prog: OsString,
    query: Duration,
    add: Duration,
    path: OsString,
}

impl Default for Git {
    fn default() -> Git {
        Git {
            prog: OsString::from("git"),
            query: Duration::from_secs(10),
            add: Duration::from_secs(120),
            path: OsString::new(),
        }
    }
}

/// Why a git call gave nothing.
enum Fail {
    Missing,
    Late(u64),
    /// The first line git wrote to stderr.
    Git(String),
}

fn handle(git: &Git, cmd: TaskGitCmd) -> TaskGitReply {
    match cmd {
        TaskGitCmd::Agents => TaskGitReply::Agents {
            found: (launch::TERMINAL_AGENTS.into_iter())
                .filter(|name| find_on_path(name, &git.path).is_some())
                .map(str::to_owned)
                .collect(),
        },
        TaskGitCmd::Sizes { seq, paths } => TaskGitReply::Sizes {
            seq,
            sizes: sizes_of(&paths, Instant::now() + SIZE_CAP),
        },
        TaskGitCmd::Add {
            seq,
            cwd,
            id,
            title,
        } => match add(git, &cwd, id, &title) {
            Ok((branch, path, base, start)) => TaskGitReply::Added {
                seq,
                id,
                branch,
                path,
                base,
                start,
            },
            Err(reason) => failed(seq, &reason),
        },
    }
}

/// The size of each folder, all counted before `end`; a path that is not
/// absolute or has `..` is never read.
fn sizes_of(paths: &[String], end: Instant) -> Vec<(String, Size)> {
    let size = |p: &str| {
        let path = Path::new(p);
        let plain = path.is_absolute() && !path.components().any(|c| c.as_os_str() == "..");
        if plain {
            dir_size(path, end)
        } else {
            Size::Unknown
        }
    };
    paths.iter().map(|p| (p.clone(), size(p))).collect()
}

/// The disk the tree under `path` takes (blocks, not lengths), symlinks
/// counted as themselves and never followed, other filesystems left out.
/// `at least` past `end`, which is read every 256 entries.
fn dir_size(path: &Path, end: Instant) -> Size {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Size::Unknown;
    };
    let (root, mut seen) = (meta.dev(), 0u32);
    let (mut total, mut todo) = (meta.blocks() * 512, vec![path.to_owned()]);
    while let Some(dir) = todo.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if seen % 256 == 0 && Instant::now() >= end {
                return Size::AtLeast(total);
            }
            seen += 1;
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            if meta.dev() != root {
                continue;
            }
            total += meta.blocks() * 512;
            if meta.is_dir() {
                todo.push(entry.path());
            }
        }
    }
    Size::Bytes(total)
}

/// The text of `pipe`, read on its own thread so a full pipe never stops git.
fn drain(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_end(&mut bytes);
        }
        let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
    });
    rx
}

/// The line of `text` that says why git failed (`fatal:` or `error:`, else the
/// first one), with no control characters, cut at 120.
fn first_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let why = |l: &&str| l.starts_with("fatal:") || l.starts_with("error:");
    let line = lines().find(why).or_else(|| lines().next());
    let line = line.unwrap_or_default();
    line.chars().filter(|c| !c.is_control()).take(120).collect()
}

impl Git {
    /// The command `git -C dir args`, cut off from the git variables of the
    /// environment. Never reads a terminal.
    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.prog);
        cmd.arg("-C").arg(dir).args(args).current_dir(dir);
        cmd.env("GIT_TERMINAL_PROMPT", "0");
        for var in GIT_ENV {
            cmd.env_remove(var);
        }
        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    /// Runs git in `dir`: its output, or why it failed. A git that outlives
    /// its limit is killed.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<String, Fail> {
        let limit = [self.query, self.add][usize::from(args.starts_with(&["worktree", "add"]))];
        let mut child = self
            .command(dir, args)
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Fail::Missing,
                _ => Fail::Git(first_line(&e.to_string())),
            })?;
        let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
        let end = Instant::now() + limit;
        let status = loop {
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
                Ok(None) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(Fail::Late(limit.as_secs()));
                }
                Err(e) => return Err(Fail::Git(first_line(&e.to_string()))),
            }
        };
        let read = |rx: mpsc::Receiver<String>| rx.recv_timeout(Duration::from_secs(1));
        if !status.success() {
            return Err(Fail::Git(first_line(&read(err).unwrap_or_default())));
        }
        Ok(read(out).unwrap_or_default().trim().to_owned())
    }

    /// Like [`Git::run`], with the line of the git that is missing.
    fn ask(&self, dir: &Path, args: &[&str], why: &str) -> Result<String, String> {
        self.run(dir, args).map_err(|e| match e {
            Fail::Missing => "tasks: git is not installed or not on PATH".to_owned(),
            Fail::Late(s) => format!("tasks: git did not finish in {s} s"),
            Fail::Git(line) if line.is_empty() => format!("tasks: {why}"),
            Fail::Git(line) => format!("tasks: {why}: {line}"),
        })
    }
}

/// Whether `path` is a worktree of `repo` on `branch` already.
fn registered(git: &Git, repo: &Path, path: &Path, branch: &str) -> bool {
    let Ok(list) = git.run(repo, &["worktree", "list", "--porcelain"]) else {
        return false;
    };
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let (want, path) = (format!("refs/heads/{branch}"), canon(path));
    list.split("\n\n").any(|block| {
        let field = |key: &str| block.lines().find_map(|l| l.strip_prefix(key));
        field("worktree ").is_some_and(|p| canon(Path::new(p)) == path)
            && field("branch ") == Some(want.as_str())
    })
}

/// The repository `cwd` belongs to: the one git runs in.
fn repo_of(cwd: &Path) -> Result<PathBuf, String> {
    let (repo, _) = workspace::memory_root(cwd, None).ok_or("tasks need a git repo")?;
    // A test build never runs git in the checkout it was built from (or its
    // main one): a temp folder that is not a repo would walk up to it.
    #[cfg(test)]
    if let Some((own, _)) = workspace::memory_root(Path::new(env!("CARGO_MANIFEST_DIR")), None)
        && own == repo
    {
        return Err("tests never use the project's own repo".to_owned());
    }
    Ok(repo)
}

/// Creates the worktree and branch of task `id`: `(branch, path, base,
/// start)`. Every value is checked before the first git call that changes
/// anything; a failure leaves nothing behind.
fn add(
    git: &Git,
    cwd: &str,
    id: TaskId,
    title: &str,
) -> Result<(String, String, String, String), String> {
    let repo = repo_of(Path::new(cwd))?;
    let branch = branch_name(id, title);
    let path = worktree_path(&repo, id, title).map_err(|r| r.line().to_owned())?;
    git.ask(
        &repo,
        &["rev-parse", "--verify", "-q", "HEAD"],
        "the repo has no commits yet",
    )?;
    let origin = git.run(
        &repo,
        &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
    );
    let main = git.run(&repo, &["symbolic-ref", "--short", "-q", "HEAD"]);
    let base =
        base_ref(origin.ok().as_deref(), main.ok().as_deref()).map_err(|r| r.line().to_owned())?;
    validate(&repo, &branch, &path, &base).map_err(|r| r.line().to_owned())?;
    let target = path.to_string_lossy().into_owned();
    let start = git.ask(
        &repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        "the base cannot be read",
    )?;
    // The worktree of an earlier try (its record failed, or a hook did): adopt.
    if registered(git, &repo, &path, &branch) {
        return Ok((branch, target, base, start));
    }
    launch::path_free(&path).map_err(|r| r.line().to_owned())?;
    let exists = [
        "rev-parse",
        "--verify",
        "-q",
        &format!("refs/heads/{branch}"),
    ];
    if git.run(&repo, &exists).is_ok() {
        return Err("tasks: that branch already exists".to_owned());
    }
    let made = git.ask(
        &repo,
        &[
            "worktree",
            "add",
            "--no-track",
            "-b",
            &branch,
            &target,
            &base,
        ],
        "git could not create the worktree",
    );
    // A hook that fails after git made the worktree still leaves one.
    if made.is_err() && !registered(git, &repo, &path, &branch) {
        return made.map(|_| unreachable!());
    }
    Ok((branch, target, base, start))
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsStr, os::unix::fs::symlink};

    use super::*;

    /// A repo `app` with one commit, in a folder that is not under `/tmp`.
    fn rig() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        let commit = ["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q"];
        run(
            &repo,
            &[&commit[..], &["--allow-empty", "-m", "first"]].concat(),
        );
        (dir, repo)
    }

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn add(git: &Git, repo: &Path, title: &str) -> TaskGitReply {
        let cmd = TaskGitCmd::Add {
            seq: 3,
            cwd: repo.to_string_lossy().into_owned(),
            id: TaskId(7),
            title: title.to_owned(),
        };
        handle(git, cmd)
    }

    fn reason(reply: TaskGitReply) -> String {
        match reply {
            TaskGitReply::Failed { reason, .. } => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn add_records_start_commit() {
        let (_dir, repo) = rig();
        let head = run(&repo, &["rev-parse", "HEAD"]);
        let TaskGitReply::Added {
            seq,
            id,
            branch,
            path,
            base,
            start,
        } = add(&Git::default(), &repo, "Fix Login")
        else {
            panic!("not added");
        };
        assert_eq!(
            (seq, id, branch.as_str(), base.as_str()),
            (3, TaskId(7), "task/7-fix-login", "main")
        );
        assert_eq!(start, head);
        let want = repo.parent().unwrap().join("app-task-7-fix-login");
        assert_eq!(PathBuf::from(&path), want);
        assert_eq!(
            run(&want, &["rev-parse", "--abbrev-ref", "HEAD"]),
            "task/7-fix-login"
        );
    }

    #[test]
    fn linked_worktree_origin_is_the_main_checkout() {
        let (_dir, repo) = rig();
        let TaskGitReply::Added { path, .. } = add(&Git::default(), &repo, "one") else {
            panic!("not added");
        };
        let TaskGitReply::Added { path: second, .. } =
            add(&Git::default(), Path::new(&path), "two")
        else {
            panic!("not added");
        };
        assert_eq!(
            PathBuf::from(second),
            repo.parent().unwrap().join("app-task-7-two")
        );
    }

    #[test]
    fn add_refused_existing_dir() {
        let (_dir, repo) = rig();
        let taken = repo.parent().unwrap().join("app-task-7-fix");
        fs::create_dir(&taken).unwrap();
        assert!(reason(add(&Git::default(), &repo, "fix")).contains("already exists"));
        assert_eq!(fs::read_dir(&taken).unwrap().count(), 0);
        run(&repo, &["branch", "task/7-other"]);
        assert!(reason(add(&Git::default(), &repo, "other")).contains("branch"));
    }

    #[test]
    fn add_refused_without_commits_or_repo() {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        assert!(reason(add(&Git::default(), &repo, "a")).contains("no commits"));
        let plain = tempfile::tempdir_in("/tmp").unwrap();
        let plain = plain.path();
        assert!(reason(add(&Git::default(), plain, "a")).contains("git repo"));
    }

    #[test]
    fn a_folder_inside_a_real_repo_never_resolves_to_it() {
        // The folder is inside this checkout but is not a repo itself: the walk
        // up would reach the checkout (or its main one) and plan beside it.
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let loose = dir.path().canonicalize().unwrap().join("app");
        fs::create_dir(&loose).unwrap();
        let got = repo_of(&loose);
        assert!(got.is_err(), "resolved to {got:?}");
        assert!(reason(add(&Git::default(), &loose, "a")).contains("own repo"));
        let own = Path::new(env!("CARGO_MANIFEST_DIR"));
        assert!(repo_of(own).is_err(), "the project's own checkout");
    }

    #[test]
    fn add_refused_under_tmp() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        assert!(reason(add(&Git::default(), &repo, "a")).contains("/tmp"));
    }

    #[test]
    fn retry_after_a_failed_record_adopts_the_worktree() {
        let (_dir, repo) = rig();
        let first = add(&Git::default(), &repo, "retry");
        let second = add(&Git::default(), &repo, "retry");
        assert_eq!(first, second);
        assert!(matches!(second, TaskGitReply::Added { .. }), "{second:?}");
    }

    #[test]
    fn failing_hook_adopts_the_worktree() {
        let (_dir, repo) = rig();
        let hook = repo.join(".git/hooks/post-checkout");
        crate::runtime::test_script::write_executable(&hook, "#!/bin/sh\nexit 1\n");
        let got = add(&Git::default(), &repo, "hooked");
        assert!(matches!(got, TaskGitReply::Added { .. }), "{got:?}");
        assert!(repo.parent().unwrap().join("app-task-7-hooked").exists());
    }

    #[test]
    fn new_branch_never_tracks_its_base() {
        let (_dir, repo) = rig();
        run(&repo, &["config", "branch.autoSetupMerge", "always"]);
        assert!(matches!(
            add(&Git::default(), &repo, "solo"),
            TaskGitReply::Added { .. }
        ));
        let out = Command::new("git")
            .args(["config", "--get", "branch.task/7-solo.merge"])
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
    }

    #[test]
    fn git_failure_carries_its_reason_line() {
        let (_dir, repo) = rig();
        let parent = repo.parent().unwrap();
        let mode = fs::metadata(parent).unwrap().permissions();
        fs::set_permissions(parent, std::os::unix::fs::PermissionsExt::from_mode(0o555)).unwrap();
        let got = add(&Git::default(), &repo, "locked");
        fs::set_permissions(parent, mode).unwrap();
        let line = reason(got);
        assert!(line.contains(": fatal: "), "{line}");
        assert!(!line.contains('\n'), "{line}");
    }

    #[test]
    fn git_missing_notice() {
        let (_dir, repo) = rig();
        let git = Git {
            prog: OsString::from("lazarobox-no-such-git"),
            ..Git::default()
        };
        assert!(reason(add(&git, &repo, "a")).contains("git is not installed"));
        assert!(!repo.parent().unwrap().join("app-task-7-a").exists());
    }

    #[test]
    fn sizes_no_follow_symlinks() {
        let (_dir, repo) = rig();
        let big = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        fs::write(big.path().join("big"), vec![1u8; 1 << 20]).unwrap();
        let tree = repo.parent().unwrap().join("tree");
        fs::create_dir(&tree).unwrap();
        fs::write(tree.join("small"), vec![1u8; 4096]).unwrap();
        symlink(big.path(), tree.join("out")).unwrap();
        let Size::Bytes(n) = dir_size(&tree, soon()) else {
            panic!("not counted");
        };
        assert!((4096..(1 << 19)).contains(&n), "{n}");
        assert_eq!(dir_size(&tree.join("missing"), soon()), Size::Unknown);
    }

    #[test]
    fn sizes_cap_5s_at_least() {
        let (_dir, repo) = rig();
        assert!(matches!(dir_size(&repo, Instant::now()), Size::AtLeast(_)));
        assert_eq!(SIZE_CAP, Duration::from_secs(5));
    }

    fn soon() -> Instant {
        Instant::now() + Duration::from_secs(5)
    }

    /// A `git` that sleeps for `worktree` (or for everything) and is the real
    /// one otherwise.
    fn slow_git(dir: &Path, all: bool, query: u64, add: u64) -> Git {
        let prog = dir.join("slow-git");
        let on = if all { "*" } else { "*worktree*add*" };
        let text =
            format!("#!/bin/sh\ncase \"$*\" in {on}) exec sleep 30;; esac\nexec git \"$@\"\n");
        crate::runtime::test_script::write_executable(&prog, text);
        Git {
            prog: prog.into_os_string(),
            query: Duration::from_secs(query),
            add: Duration::from_secs(add),
            path: OsString::new(),
        }
    }

    #[test]
    fn slow_query_is_cut() {
        let (dir, repo) = rig();
        let git = slow_git(dir.path(), true, 1, 5);
        let line = reason(add(&git, &repo, "q"));
        assert!(line.contains("git did not finish in 1 s"), "{line}");
    }

    #[test]
    fn slow_worktree_add_is_cut_and_leaves_no_record() {
        let (dir, repo) = rig();
        let git = slow_git(dir.path(), false, 5, 1);
        let started = Instant::now();
        let line = reason(add(&git, &repo, "w"));
        assert!(line.contains("git did not finish in 1 s"), "{line}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn inherited_git_env_never_reaches_git() {
        let git = Git::default();
        let cmd = git.command(Path::new("/srv/app"), &["status"]);
        let envs: Vec<_> = cmd.get_envs().collect();
        for var in GIT_ENV {
            assert!(envs.contains(&(OsStr::new(var), None)), "{var}");
        }
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, ["-C", "/srv/app", "status"]);
    }

    #[test]
    fn sizes_share_one_deadline_across_paths() {
        let (_dir, repo) = rig();
        let path = repo.to_string_lossy().into_owned();
        let sizes = sizes_of(&[path.clone(), path], Instant::now());
        assert!(sizes.iter().all(|(_, s)| matches!(s, Size::AtLeast(_))));
    }

    #[test]
    fn sizes_check_the_clock_inside_a_big_folder() {
        let (_dir, repo) = rig();
        let tree = repo.parent().unwrap().join("wide");
        fs::create_dir(&tree).unwrap();
        for n in 0..600 {
            fs::write(tree.join(n.to_string()), "x").unwrap();
        }
        let Size::AtLeast(n) = dir_size(&tree, Instant::now()) else {
            panic!("not cut");
        };
        assert!(n < 600 * 4096, "{n}");
    }

    #[test]
    fn sizes_stay_on_the_filesystem_of_the_worktree() {
        // `/dev/shm` is a mount inside `/dev`: its bytes are not the tree's.
        let shm = Path::new("/dev/shm");
        let (Ok(dev), Ok(inner)) = (fs::metadata("/dev"), fs::metadata(shm)) else {
            return;
        };
        if dev.dev() == inner.dev() {
            return;
        }
        let Ok(big) = tempfile::tempdir_in(shm) else {
            return;
        };
        fs::write(big.path().join("big"), vec![1u8; 8 << 20]).unwrap();
        let Size::Bytes(n) = dir_size(Path::new("/dev"), soon()) else {
            panic!("not counted");
        };
        assert!(n < (4 << 20), "{n}");
    }

    #[test]
    fn sizes_answer_with_the_paths_asked() {
        let (_dir, repo) = rig();
        let path = repo.to_string_lossy().into_owned();
        let cmd = TaskGitCmd::Sizes {
            seq: 9,
            paths: vec![path.clone(), "rel/../x".to_owned()],
        };
        let TaskGitReply::Sizes { seq, sizes } = handle(&Git::default(), cmd) else {
            panic!("no sizes");
        };
        assert_eq!(seq, 9);
        assert!(matches!(sizes[0], (ref p, Size::Bytes(_)) if *p == path));
        assert_eq!(sizes[1], ("rel/../x".to_owned(), Size::Unknown));
    }

    #[test]
    fn agents_are_the_terminal_programs_found_on_the_path() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["codex", "opencode", "vim"] {
            crate::runtime::test_script::write_executable(&dir.path().join(name), "#!/bin/sh\n");
        }
        let git = Git {
            path: dir.path().as_os_str().to_owned(),
            ..Git::default()
        };
        let TaskGitReply::Agents { found } = handle(&git, TaskGitCmd::Agents) else {
            panic!("not the agents");
        };
        assert_eq!(found, ["codex", "opencode"]);
    }
}
