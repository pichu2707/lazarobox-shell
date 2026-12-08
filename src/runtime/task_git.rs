//! The git work of the task board (task-board S2): a task's worktree and the
//! sizes of the worktrees. Each command runs on its own thread and answers
//! once; the UI thread never waits for git or the disk.

use std::{
    ffi::OsString,
    fs,
    os::unix::fs::MetadataExt,
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use super::workspace;
use crate::core::tasks::{
    TaskId,
    launch::{
        self, Size, TaskGitCmd, TaskGitReply, base_ref, branch_name, validate, worktree_path,
    },
};

/// The longest a size is counted; a bigger tree answers `at least`.
const SIZE_CAP: Duration = Duration::from_secs(5);

/// The runtime's handle on the git work.
pub struct TaskGit {
    replies: tokio::sync::mpsc::Sender<TaskGitReply>,
}

pub fn spawn(replies: tokio::sync::mpsc::Sender<TaskGitReply>) -> TaskGit {
    TaskGit { replies }
}

impl TaskGit {
    /// Starts the command on a thread; returns at once. A thread that cannot
    /// start answers with a failure.
    pub fn send(&self, cmd: TaskGitCmd) {
        let seq = seq_of(&cmd);
        let replies = self.replies.clone();
        let started = std::thread::Builder::new()
            .name("task-git".to_owned())
            .spawn(move || {
                let reply = catch_unwind(AssertUnwindSafe(|| handle(&Git::default(), cmd)));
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
    }
}

fn failed(seq: u64, reason: &str) -> TaskGitReply {
    TaskGitReply::Failed {
        seq,
        reason: reason.to_owned(),
    }
}

/// The git program: `git`, or another for a test.
struct Git(OsString);

impl Default for Git {
    fn default() -> Git {
        Git(OsString::from("git"))
    }
}

fn handle(git: &Git, cmd: TaskGitCmd) -> TaskGitReply {
    match cmd {
        TaskGitCmd::Sizes { seq, paths } => TaskGitReply::Sizes {
            seq,
            sizes: paths
                .into_iter()
                .map(|p| (p.clone(), size_of(&p)))
                .collect(),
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

/// The size of the folder `path`; a path that is not absolute or has `..` is
/// never read.
fn size_of(path: &str) -> Size {
    let path = Path::new(path);
    let plain = path.is_absolute() && !path.components().any(|c| c.as_os_str() == "..");
    if plain {
        dir_size(path, SIZE_CAP)
    } else {
        Size::Unknown
    }
}

/// The disk the tree under `path` takes (blocks, not lengths), symlinks
/// counted as themselves and never followed. `at least` past `cap`.
fn dir_size(path: &Path, cap: Duration) -> Size {
    let end = Instant::now() + cap;
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Size::Unknown;
    };
    let (mut total, mut todo) = (meta.blocks() * 512, vec![path.to_owned()]);
    while let Some(dir) = todo.pop() {
        if Instant::now() >= end {
            return Size::AtLeast(total);
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.path().symlink_metadata() else {
                continue;
            };
            total += meta.blocks() * 512;
            if meta.is_dir() {
                todo.push(entry.path());
            }
        }
    }
    Size::Bytes(total)
}

impl Git {
    /// Runs git in `dir`: its output, or why it failed. Never reads a
    /// terminal.
    fn run(&self, dir: &Path, args: &[&str]) -> Result<String, Option<std::io::Error>> {
        let out = Command::new(&self.0)
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .output()
            .map_err(Some)?;
        if !out.status.success() {
            return Err(None);
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    /// Like [`Git::run`], with the line of the git that is missing.
    fn ask(&self, dir: &Path, args: &[&str], why: &str) -> Result<String, String> {
        self.run(dir, args).map_err(|e| match e {
            Some(e) if e.kind() == std::io::ErrorKind::NotFound => {
                "tasks: git is not installed or not on PATH".to_owned()
            }
            _ => format!("tasks: {why}"),
        })
    }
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
    let (repo, _) =
        workspace::memory_root(Path::new(cwd), None).ok_or("tasks need a git repo".to_owned())?;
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
    let start = git.ask(
        &repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
        "the base cannot be read",
    )?;
    let target = path.to_string_lossy().into_owned();
    git.ask(
        &repo,
        &["worktree", "add", "-b", &branch, &target, &base],
        "git could not create the worktree",
    )?;
    Ok((branch, target, base, start))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use std::path::PathBuf;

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
    fn add_refused_under_tmp() {
        let dir = tempfile::tempdir_in("/tmp").unwrap();
        let repo = dir.path().canonicalize().unwrap().join("app");
        fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        assert!(reason(add(&Git::default(), &repo, "a")).contains("/tmp"));
    }

    #[test]
    fn git_missing_notice() {
        let (_dir, repo) = rig();
        let git = Git(OsString::from("lazarobox-no-such-git"));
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
        let Size::Bytes(n) = dir_size(&tree, Duration::from_secs(5)) else {
            panic!("not counted");
        };
        assert!((4096..(1 << 19)).contains(&n), "{n}");
        assert_eq!(
            dir_size(&tree.join("missing"), Duration::from_secs(5)),
            Size::Unknown
        );
    }

    #[test]
    fn sizes_cap_5s_at_least() {
        let (_dir, repo) = rig();
        assert!(matches!(dir_size(&repo, Duration::ZERO), Size::AtLeast(_)));
        assert_eq!(SIZE_CAP, Duration::from_secs(5));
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
}
