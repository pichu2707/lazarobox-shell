//! The git behaviours the design assumes (A1, A2, A6, A7, A8, A12), run
//! against the real git in temp dirs. No network: the "remotes" are local
//! bare repos and the ssh program is a script. Nothing reads the owner's
//! config: `HOME` is a temp dir and the system config is off.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use super::notice::{PushResult, parse_push_porcelain};
use super::url::check_url;
use super::{
    OriginError, SafePath, check_origins, check_push_branch, fetch_argv, fetched_sha_argv,
    import_argv, ls_remote_argv, merge_argv, push_argv, store_files,
};
use crate::core::ai::tools::git::GitDir;

/// A temp `HOME` and the helpers to run git with a cleared environment.
pub(crate) struct Sandbox {
    pub(crate) dir: tempfile::TempDir,
}

impl Sandbox {
    pub(crate) fn new() -> Self {
        // The real path: on macOS `$TMPDIR` is under `/var`, a link to
        // `/private/var`, and git and the stores name the real one.
        let tmp = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = tempfile::tempdir_in(tmp).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        Self { dir }
    }

    /// A sandbox under `$HOME`: the git jail refuses a root in `/tmp`.
    pub(crate) fn in_home() -> Self {
        let home = std::fs::canonicalize(std::env::var_os("HOME").unwrap()).unwrap();
        let dir = tempfile::tempdir_in(home).unwrap();
        std::fs::create_dir(dir.path().join("home")).unwrap();
        Self { dir }
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    pub(crate) fn home(&self) -> PathBuf {
        self.path("home")
    }

    /// `git args` in `cwd`: a cleared environment, `HOME` in the sandbox, no
    /// system config, `GIT_CONFIG_GLOBAL=/dev/null` unless `env` sets another
    /// value (`None` removes it, as the design does for the real config).
    pub(crate) fn run(&self, cwd: &Path, args: &[&str], env: &[(&str, Option<&str>)]) -> Output {
        let mut cmd = Command::new("git");
        cmd.current_dir(cwd).env_clear().args(args);
        let path = std::env::var_os("PATH").unwrap_or_default();
        cmd.env("PATH", path).env("HOME", self.home());
        cmd.env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        cmd.env("GIT_CONFIG_GLOBAL", "/dev/null");
        cmd.env("GIT_CEILING_DIRECTORIES", self.dir.path());
        for (name, value) in env {
            match value {
                Some(v) => cmd.env(name, v),
                None => cmd.env_remove(name),
            };
        }
        cmd.output().unwrap()
    }

    pub(crate) fn git(&self, cwd: &Path, args: &[&str]) -> String {
        let out = self.run(cwd, args, &[]);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    /// A repo on `main` with one commit per name in `files`.
    pub(crate) fn repo(&self, name: &str, files: &[&str]) -> PathBuf {
        let dir = self.path(name);
        std::fs::create_dir(&dir).unwrap();
        self.git(&dir, &["init", "-q", "-b", "main"]);
        for f in files {
            self.commit(&dir, f);
        }
        dir
    }

    pub(crate) fn commit(&self, repo: &Path, file: &str) -> String {
        std::fs::write(repo.join(file), file).unwrap();
        self.git(repo, &["add", file]);
        let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
        self.git(
            repo,
            &[who[0], who[1], who[2], who[3], "commit", "-q", "-m", file],
        );
        self.git(repo, &["rev-parse", "HEAD"])
    }

    /// An executable script that appends its name to `marker`.
    pub(crate) fn script(&self, name: &str, marker: &Path, tail: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.path(name);
        let body = format!("#!/bin/sh\necho {name} >> '{}'\n{tail}\n", marker.display());
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
}

// Review: a test never finds a repo above its sandbox (the owner's, say).
#[test]
fn sandbox_stops_repo_discovery_at_its_root() {
    let sb = Sandbox::new();
    sb.git(sb.dir.path(), &["init", "-q", "-b", "main"]);
    let below = sb.path("below");
    std::fs::create_dir(&below).unwrap();
    let found = sb.run(&below, &["rev-parse", "--git-dir"], &[]);
    assert!(!found.status.success(), "found a repo above the sandbox");
    assert!(
        text(&found).contains("not a git repository"),
        "{}",
        text(&found)
    );
}

fn ran(marker: &Path) -> bool {
    marker.exists()
}

fn text(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

// A1: an empty GIT_ASKPASS skips core.askPass and SSH_ASKPASS. The control
// run (no GIT_ASKPASS) shows that both would have run.
#[test]
fn a1_empty_git_askpass_disables_core_askpass_and_ssh_askpass() {
    let sb = Sandbox::new();
    let (core_mark, ssh_mark) = (sb.path("core.mark"), sb.path("ssh.mark"));
    let core = sb.script("core-askpass", &core_mark, "echo AAAAAAAA");
    let ssh = sb.script("ssh-askpass", &ssh_mark, "echo AAAAAAAA");
    let global = sb.path("gitconfig");
    std::fs::write(&global, format!("[core]\n\taskPass = {}\n", core.display())).unwrap();
    let fill = |env: &[(&str, Option<&str>)]| {
        let mut cmd = Command::new("git");
        cmd.current_dir(sb.dir.path())
            .env_clear()
            .args(["credential", "fill"]);
        cmd.env("PATH", std::env::var_os("PATH").unwrap_or_default());
        cmd.env("HOME", sb.home()).env("GIT_CONFIG_NOSYSTEM", "1");
        cmd.env("GIT_CEILING_DIRECTORIES", sb.dir.path());
        cmd.env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_GLOBAL", &global);
        cmd.env("SSH_ASKPASS", &ssh);
        for (name, value) in env {
            cmd.env(name, value.unwrap());
        }
        let mut child = cmd
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        use std::io::Write;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"protocol=https\nhost=example.invalid\n\n")
            .unwrap();
        child.wait().unwrap();
    };
    fill(&[("GIT_ASKPASS", Some(""))]);
    assert!(
        !ran(&core_mark) && !ran(&ssh_mark),
        "an askpass program ran"
    );
    fill(&[]);
    assert!(
        ran(&core_mark),
        "control: core.askPass should run without the empty GIT_ASKPASS"
    );
    std::fs::write(&global, "").unwrap();
    fill(&[]);
    assert!(
        ran(&ssh_mark),
        "control: SSH_ASKPASS should run when nothing else is set"
    );
}

// A2: GIT_SSH_COMMAND beats core.sshCommand, in the global and the repo config.
#[test]
fn a2_git_ssh_command_beats_core_sshcommand() {
    let sb = Sandbox::new();
    let (planted, ours) = (sb.path("planted.mark"), sb.path("ours.mark"));
    let planted_ssh = sb.script("planted-ssh", &planted, "exit 255");
    let our_ssh = sb.script("our-ssh", &ours, "exit 255");
    let repo = sb.repo("repo", &[]);
    sb.git(
        &repo,
        &["config", "core.sshCommand", planted_ssh.to_str().unwrap()],
    );
    let global = sb.path("gitconfig");
    std::fs::write(
        &global,
        format!("[core]\n\tsshCommand = {}\n", planted_ssh.display()),
    )
    .unwrap();
    let url = "ssh://git@example.invalid/o/r.git";
    let global_env = ("GIT_CONFIG_GLOBAL", Some(global.to_str().unwrap()));
    sb.run(&repo, &["ls-remote", url], &[global_env]);
    assert!(
        ran(&planted) && !ran(&ours),
        "control: core.sshCommand should run alone"
    );
    std::fs::remove_file(&planted).unwrap();
    let env = [
        global_env,
        ("GIT_SSH_COMMAND", Some(our_ssh.to_str().unwrap())),
    ];
    sb.run(&repo, &["ls-remote", url], &env);
    assert!(ran(&ours), "GIT_SSH_COMMAND did not run");
    assert!(!ran(&planted), "core.sshCommand ran");
}

// A6: protocol.file.allow=always beats protocol.allow=never, so the jailed
// import can read the scratch while every other call refuses file transports.
// It runs the real `import_argv`, and checks that A8's operand guard holds.
#[test]
fn a6_file_allow_always_beats_protocol_allow_never() {
    let sb = Sandbox::new();
    let source = sb.repo("source", &["a"]);
    let tip = sb.git(&source, &["rev-parse", "HEAD"]);
    sb.git(&source, &["update-ref", "refs/lbx/in", &tip]);
    let work = sb.repo("work", &[]);
    let gd = work.join(".git");
    let dir = GitDir::new(gd.to_str().unwrap(), gd.to_str().unwrap()).unwrap();
    let argv = import_argv(&dir, &SafePath::new(&source.join(".git")).unwrap(), "main").unwrap();
    let args: Vec<&str> = argv.iter().map(String::as_str).collect();
    let out = sb.run(&work, &args, &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        sb.git(&work, &["rev-parse", "refs/remotes/origin/main"]),
        tip
    );
    let refused = sb.run(
        &work,
        &[
            "-c",
            "protocol.allow=never",
            "fetch",
            source.to_str().unwrap(),
        ],
        &[],
    );
    assert!(
        !refused.status.success(),
        "control: protocol.allow=never should refuse a file remote"
    );
    assert!(text(&refused).contains("not allowed"), "{}", text(&refused));
}

// A7: with GIT_CONFIG_GLOBAL unset, git reads ~/.gitconfig and the XDG file,
// and --show-origin lists an included file with its own origin. Set to one
// path, the other file is lost.
#[test]
fn a7_unset_global_reads_both_files_show_origin_lists_includes() {
    let sb = Sandbox::new();
    let (xdg, inc) = (sb.path("xdg"), sb.path("included"));
    std::fs::create_dir_all(xdg.join("git")).unwrap();
    std::fs::write(&inc, "[c]\n\tthree = 3\n").unwrap();
    let home_cfg = sb.home().join(".gitconfig");
    std::fs::write(
        &home_cfg,
        format!("[a]\n\tone = 1\n[include]\n\tpath = {}\n", inc.display()),
    )
    .unwrap();
    std::fs::write(xdg.join("git/config"), "[b]\n\ttwo = 2\n").unwrap();
    let list = ["config", "--show-origin", "-z", "--list"];
    let env = [
        ("GIT_CONFIG_GLOBAL", None),
        ("XDG_CONFIG_HOME", Some(xdg.to_str().unwrap())),
    ];
    let out = sb.run(sb.dir.path(), &list, &env);
    assert!(out.status.success(), "{}", text(&out));
    let raw = String::from_utf8(out.stdout).unwrap();
    for (origin, key) in [
        (home_cfg.display().to_string(), "a.one"),
        (xdg.join("git/config").display().to_string(), "b.two"),
        (inc.display().to_string(), "c.three"),
    ] {
        assert!(
            raw.contains(&format!("file:{origin}\0{key}\n")),
            "{key} from {origin} in {raw:?}"
        );
    }
    assert_eq!(
        check_origins(&raw, &[sb.path("elsewhere")], Some(&sb.home())),
        Ok(())
    );
    assert_eq!(
        check_origins(&raw, std::slice::from_ref(&inc), Some(&sb.home())),
        Err(OriginError::Writable)
    );
    let one = [
        ("GIT_CONFIG_GLOBAL", Some(home_cfg.to_str().unwrap())),
        env[1],
    ];
    let only = sb.run(sb.dir.path(), &list, &one);
    let only = String::from_utf8(only.stdout).unwrap();
    assert!(
        only.contains("a.one") && !only.contains("b.two"),
        "{only:?}"
    );
}

// A8: --end-of-options works for fetch, push, merge and ls-remote, and it is
// what keeps an operand that looks like an option from being one. The real
// builders run against local bare repos (the URL in the scratch config is a
// local path, as the S1b tests do with a fake ssh).
#[test]
fn a8_end_of_options_fetch_push_merge_lsremote() {
    let sb = Sandbox::new();
    let other = sb.repo("other", &["c0"]);
    let work = sb.path("work");
    sb.git(
        sb.dir.path(),
        &["clone", "-q", other.to_str().unwrap(), "work"],
    );
    let remote = sb.path("remote.git");
    sb.git(
        sb.dir.path(),
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    let c1 = sb.commit(&other, "c1");
    sb.git(&other, &["push", "-q", remote.to_str().unwrap(), "main"]);

    let scratch_dir = sb.path("scratch");
    let scratch = SafePath::new(&scratch_dir).unwrap();
    let url = check_url("https://scratch.invalid/o/r.git").unwrap();
    let mut rewritten = false;
    for (name, body) in store_files(&url, None, false) {
        // `url` is multi-valued: an extra `-c` value would be tried next to
        // this one, so the local path replaces it in the file itself.
        let had_url = body.contains(url.as_str());
        let body = body.replace(url.as_str(), remote.to_str().unwrap());
        // No URL that could reach a network may survive in any scratch file.
        assert!(
            !body.contains("scratch.invalid"),
            "{name:?} still names the URL"
        );
        rewritten |= had_url;
        let at = scratch_dir.join(name);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, body).unwrap();
    }
    assert!(rewritten, "the scratch config held no URL to rewrite");
    for dir in ["refs/heads", "objects/pack"] {
        std::fs::create_dir_all(scratch_dir.join(dir)).unwrap();
    }
    let local = |argv: Vec<String>| -> Vec<String> {
        let mut with = vec!["-c".to_owned(), "protocol.file.allow=always".to_owned()];
        with.extend(argv);
        with
    };
    let run = |cwd: &Path, argv: Vec<String>| {
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        sb.run(cwd, &args, &[])
    };

    let fetched = run(&scratch_dir, local(fetch_argv(&scratch, "main").unwrap()));
    assert!(fetched.status.success(), "{}", text(&fetched));
    let sha = run(&scratch_dir, local(fetched_sha_argv(&scratch)));
    assert_eq!(String::from_utf8(sha.stdout).unwrap().trim(), c1);

    let listed = run(
        &scratch_dir,
        local(ls_remote_argv(&scratch, "main").unwrap()),
    );
    let listed = String::from_utf8(listed.stdout).unwrap();
    assert!(listed.contains("ref: refs/heads/main\tHEAD"), "{listed:?}");

    let gd = work.join(".git");
    let dir = GitDir::new(gd.to_str().unwrap(), gd.to_str().unwrap()).unwrap();
    let imported = run(&work, import_argv(&dir, &scratch, "main").unwrap());
    assert!(imported.status.success(), "{}", text(&imported));
    let merged = run(&work, merge_argv(&dir, &c1).unwrap());
    assert!(merged.status.success(), "{}", text(&merged));
    assert_eq!(sb.git(&work, &["rev-parse", "HEAD"]), c1);

    // The store holds what the fetch brought, so that is what it can push.
    let pushed = run(
        &scratch_dir,
        local(push_argv(&scratch, &c1, &check_push_branch("feat", &[]).unwrap()).unwrap()),
    );
    assert!(pushed.status.success(), "{}", text(&pushed));
    let out = String::from_utf8(pushed.stdout).unwrap();
    assert_eq!(
        parse_push_porcelain(&out),
        Some(PushResult::Pushed),
        "{out:?}"
    );
    assert_eq!(sb.git(&remote, &["rev-parse", "refs/heads/feat"]), c1);

    // The guard: an operand that looks like an option stays an operand.
    let marker = sb.path("upload.mark");
    let upload = sb.script("upload-pack", &marker, "exit 1");
    let option = format!("--upload-pack={}", upload.display());
    let exposed = sb.run(
        &work,
        &["ls-remote", &option, remote.to_str().unwrap()],
        &[],
    );
    assert!(
        ran(&marker),
        "control: the option should run without --end-of-options: {}",
        text(&exposed)
    );
    std::fs::remove_file(&marker).unwrap();
    for words in [
        vec!["ls-remote", "--end-of-options", &option],
        vec!["fetch", "--end-of-options", &option],
    ] {
        let guarded = sb.run(&work, &words, &[]);
        assert!(!guarded.status.success());
        assert!(!ran(&marker), "{words:?} ran the option");
    }
    let abort = sb.run(
        &work,
        &["merge", "--ff-only", "--end-of-options", "--abort"],
        &[],
    );
    assert!(
        text(&abort).contains("not something we can merge"),
        "{}",
        text(&abort)
    );
}

// A12: a command-line `-c core.hooksPath` beats the global and the repo one.
#[test]
fn a12_cli_hookspath_beats_global() {
    let sb = Sandbox::new();
    let (global_mark, local_mark) = (sb.path("global.mark"), sb.path("local.mark"));
    let (global_hooks, local_hooks) = (sb.path("global-hooks"), sb.path("local-hooks"));
    for (dir, mark) in [(&global_hooks, &global_mark), (&local_hooks, &local_mark)] {
        std::fs::create_dir(dir).unwrap();
        let hook = sb.script("post-commit", mark, "");
        std::fs::rename(hook, dir.join("post-commit")).unwrap();
    }
    let global = sb.path("gitconfig");
    std::fs::write(
        &global,
        format!("[core]\n\thooksPath = {}\n", global_hooks.display()),
    )
    .unwrap();
    let repo = sb.repo("repo", &[]);
    sb.git(
        &repo,
        &["config", "core.hooksPath", local_hooks.to_str().unwrap()],
    );
    let env = [("GIT_CONFIG_GLOBAL", Some(global.to_str().unwrap()))];
    let who = ["-c", "user.name=Test", "-c", "user.email=test@example.com"];
    let commit = |extra: &[&str]| {
        let mut args: Vec<&str> = who.to_vec();
        args.extend(extra);
        args.extend(["commit", "-q", "--allow-empty", "-m", "x"]);
        let out = sb.run(&repo, &args, &env);
        assert!(out.status.success(), "{}", text(&out));
    };
    commit(&[]);
    assert!(ran(&local_mark), "control: the repo hooks should run");
    std::fs::remove_file(&local_mark).unwrap();
    commit(&["-c", "core.hooksPath=/dev/null"]);
    assert!(
        !ran(&local_mark) && !ran(&global_mark),
        "a hook ran under -c core.hooksPath=/dev/null"
    );
}

// --- the assumptions of the object-store isolation (design 11.8) ---

/// `git args` in `cwd` with `input` on stdin; the bytes of its stdout.
pub(crate) fn with_stdin(sb: &Sandbox, cwd: &Path, args: &[&str], input: &[u8]) -> Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut cmd = Command::new("git");
    cmd.current_dir(cwd).env_clear().args(args);
    cmd.env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", sb.home())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CEILING_DIRECTORIES", sb.dir.path());
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

/// The object ids a pack file holds, read by `verify-pack -v` in `git_dir`.
fn pack_objects(sb: &Sandbox, git_dir: &Path, idx: &Path) -> Vec<String> {
    let dir = format!("--git-dir={}", git_dir.display());
    let listed = sb.git(
        sb.dir.path(),
        &[&dir, "verify-pack", "-v", idx.to_str().unwrap()],
    );
    let mut ids: Vec<String> = listed
        .lines()
        .filter_map(|l| l.split_whitespace().next())
        .filter(|w| w.len() == 40 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .collect();
    ids.sort();
    ids
}

/// A new empty bare repo `name` in the sandbox.
fn bare(sb: &Sandbox, name: &str) -> PathBuf {
    sb.git(sb.dir.path(), &["init", "-q", "--bare", name]);
    sb.path(name)
}

// A18: `pack-objects --revs --stdout` with `H --not T` on stdin gives a
// non-thin pack of exactly closure(H) minus closure(T): an empty repo indexes
// it, and it holds the three objects of the new commit and nothing of T.
#[test]
fn a18_pack_objects_revs_stdout_gives_exactly_the_new_closure() {
    let sb = Sandbox::new();
    let repo = sb.repo("repo", &["c0", "c1"]);
    let t = sb.git(&repo, &["rev-parse", "HEAD"]);
    let h = sb.commit(&repo, "c2");
    let mut want: Vec<String> = sb
        .git(&repo, &["rev-list", "--objects", &h, "--not", &t])
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    want.sort();
    assert_eq!(want.len(), 3, "control: commit, tree and blob are new");
    let input = format!("{h}\n--not\n{t}\n");
    let made = with_stdin(
        &sb,
        &repo,
        &["pack-objects", "--revs", "--stdout"],
        input.as_bytes(),
    );
    assert!(made.status.success(), "{}", text(&made));
    let empty = bare(&sb, "empty.git");
    let indexed = with_stdin(&sb, &empty, &["index-pack", "--stdin"], &made.stdout);
    assert!(indexed.status.success(), "a thin pack: {}", text(&indexed));
    let name = String::from_utf8(indexed.stdout).unwrap();
    let idx = empty.join(format!(
        "objects/pack/pack-{}.idx",
        name.trim().trim_start_matches("pack\t")
    ));
    assert_eq!(pack_objects(&sb, &empty, &idx), want);
}

// A19: `index-pack --strict` refuses a corrupt object and a dangling link;
// the same packs go through without it, or complete.
#[test]
fn a19_index_pack_strict_refuses_a_corrupt_object_and_a_dangling_link() {
    let sb = Sandbox::new();
    let repo = sb.repo("repo", &["c0"]);
    let commit = sb.git(&repo, &["rev-parse", "HEAD"]);
    let tree = sb.git(&repo, &["rev-parse", "HEAD^{tree}"]);
    let blob = sb.git(&repo, &["rev-parse", "HEAD:c0"]);
    let pack_of = |ids: &[&str]| {
        let made = with_stdin(
            &sb,
            &repo,
            &["pack-objects", "--stdout"],
            ids.join("\n").as_bytes(),
        );
        assert!(made.status.success(), "{}", text(&made));
        made.stdout
    };
    let index = |name: &str, pack: &[u8], strict: bool| {
        let empty = bare(&sb, name);
        let file = sb.path(&format!("{name}.pack"));
        std::fs::write(&file, pack).unwrap();
        let mut args = vec!["index-pack"];
        if strict {
            args.push("--strict");
        }
        args.push(file.to_str().unwrap());
        sb.run(&empty, &args, &[])
    };
    // a dangling link: the tree names a blob the pack does not hold
    let dangling = pack_of(&[&commit, &tree]);
    let refused = index("dangling.git", &dangling, true);
    assert!(!refused.status.success(), "a dangling link went through");
    assert!(
        index("whole.git", &pack_of(&[&commit, &tree, &blob]), true)
            .status
            .success(),
        "control: the whole pack is accepted"
    );
    // a corrupt object: a commit with a time zone git refuses (as in A15)
    let bad = format!(
        "tree {tree}\nauthor A <a@example.com> 1 +99999\ncommitter A <a@example.com> 1 +99999\n\nbad\n"
    );
    let made = with_stdin(
        &sb,
        &repo,
        &[
            "hash-object",
            "-t",
            "commit",
            "-w",
            "--stdin",
            "--literally",
        ],
        bad.as_bytes(),
    );
    let corrupt = String::from_utf8(made.stdout).unwrap().trim().to_owned();
    let pack = pack_of(&[&corrupt, &tree, &blob]);
    assert!(!index("corrupt.git", &pack, true).status.success());
    assert!(
        index("lenient.git", &pack, false).status.success(),
        "control: only --strict refuses it"
    );
}

// A20: a push from a store without alternates that holds the remote tip sends
// only the objects of H that the tip lacks (the remote keeps the pack it gets).
#[test]
fn a20_push_from_a_store_without_alternates_sends_only_h_minus_tip() {
    let sb = Sandbox::new();
    let other = sb.repo("other", &["c0", "c1"]);
    let remote = bare(&sb, "remote.git");
    let url = remote.to_str().unwrap();
    sb.git(&other, &["push", "-q", url, "main"]);
    sb.git(&remote, &["config", "receive.unpackLimit", "1"]);
    let tip = sb.git(&other, &["rev-parse", "HEAD"]);
    // the store: it fetched the tip, and has no alternates file
    let store = bare(&sb, "store.git");
    let dir = format!("--git-dir={}", store.display());
    let fetched = sb.run(
        sb.dir.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            &dir,
            "fetch",
            "-q",
            url,
            "+refs/heads/main:refs/lbx/in",
        ],
        &[],
    );
    assert!(fetched.status.success(), "{}", text(&fetched));
    assert!(!store.join("objects/info/alternates").exists());
    // H arrives as an export would: a pack of H minus the tip, indexed in the store
    let h = sb.commit(&other, "c2");
    let input = format!("{h}\n--not\n{tip}\n");
    let made = with_stdin(
        &sb,
        &other,
        &["pack-objects", "--revs", "--stdout"],
        input.as_bytes(),
    );
    assert!(made.status.success(), "{}", text(&made));
    let indexed = with_stdin(&sb, &store, &["index-pack", "--stdin"], &made.stdout);
    assert!(indexed.status.success(), "{}", text(&indexed));
    let packs = |git_dir: &Path| -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(git_dir.join("objects/pack"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "idx"))
            .collect();
        found.sort();
        found
    };
    let before = packs(&remote);
    let spec = format!("{h}:refs/heads/feat");
    let pushed = sb.run(
        sb.dir.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            &dir,
            "push",
            "-q",
            url,
            &spec,
        ],
        &[],
    );
    assert!(pushed.status.success(), "{}", text(&pushed));
    assert_eq!(sb.git(&remote, &["rev-parse", "refs/heads/feat"]), h);
    let new: Vec<PathBuf> = packs(&remote)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    assert_eq!(new.len(), 1, "{new:?}");
    let mut want: Vec<String> = sb
        .git(&other, &["rev-list", "--objects", &h, "--not", &tip])
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    want.sort();
    assert_eq!(pack_objects(&sb, &remote, &new[0]), want);
}
