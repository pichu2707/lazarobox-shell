//! The network step of remote git (#973), driven against local bare repos and
//! a fake `ssh` script. No network, no owner config: `HOME` is a temp dir,
//! the system config is off, hosts are `.invalid`, secrets are filler.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::guard::*;
use super::*;
use crate::core::ai::tools::git::remote::assume::Sandbox;
use crate::core::ai::tools::git::remote::env::{Ssh, ssh_g_args};
use crate::core::ai::tools::git::remote::notice::{NetFailure, PushResult, parse_push_porcelain};
use crate::core::ai::tools::git::remote::resolve::{Ip, Resolver};
use crate::core::ai::tools::git::remote::url::{UrlError, check_url};
use crate::core::ai::tools::git::remote::{
    OriginError, check_push_branch, fetch_argv, fetched_sha_argv, get_url_argv, ls_remote_argv,
    net_base, push_argv,
};

/// The data limit of the steps of these tests: every fetch, push and check
/// here runs under it, so each one shows a normal step fits.
const TEST_DATA_LIMIT: u64 = 1024 * 1024 * 1024;

fn git_path() -> PathBuf {
    ["/usr/bin/git", "/bin/git"]
        .iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .unwrap()
}

/// A fake ssh: it logs its cwd, argv and environment, answers `-G` and `-V`,
/// and otherwise runs the remote command locally (`git-upload-pack '/x.git'`).
const FAKE_SSH: &str = r#"#!/bin/sh
{ echo "cwd=$(pwd)"; echo "args=$*"; env | sort; echo "--"; } >> "$LBX_LOG"
h=$(cat "$0.hostname" 2>/dev/null || echo scratch.invalid); k=; p=; prev=
for a; do
  case "$a" in HostName=*) h=${a#HostName=};; HostKeyAlias=*) k=${a#HostKeyAlias=};; esac
  [ "$prev" = -p ] && p=$a
  prev=$a
done
for a; do case "$a" in
  -V) echo "OpenSSH_9.9p1 fake" >&2; exit 0;;
  -G) echo "hostname $h"; [ -n "$k" ] && echo "hostkeyalias $k"; [ -n "$p" ] && echo "port $p"; cat "$0.g" 2>/dev/null; exit 0;;
esac; done
[ -f "$0.plant" ] && sh "$0.plant"
for last; do :; done
exec sh -c "$last"
"#;

/// A resolver that never touches DNS: every host leads to `ips` unless a
/// name is listed, and `own` are the addresses of "this machine".
#[derive(Debug)]
struct Fake {
    named: Vec<(String, Vec<Ip>)>,
    default: Vec<Ip>,
    own: Vec<Ip>,
    delay: Duration,
}

impl Fake {
    fn public() -> Self {
        Self::all(&["203.0.113.7"])
    }

    fn all(ips: &[&str]) -> Self {
        Self {
            named: Vec::new(),
            default: ips.iter().map(|ip| ip.parse().unwrap()).collect(),
            own: Vec::new(),
            delay: Duration::ZERO,
        }
    }
}

impl Resolver for Fake {
    fn lookup(&self, host: &str) -> io::Result<Vec<Ip>> {
        std::thread::sleep(self.delay);
        let named = self.named.iter().find(|(name, _)| name == host);
        Ok(named.map_or(&self.default, |(_, ips)| ips).clone())
    }

    fn is_own(&self, ip: Ip) -> bool {
        self.own.contains(&ip)
    }
}

struct Fx {
    sb: Sandbox,
    work: PathBuf,
    remote: PathBuf,
    c1: String,
    ssh: PathBuf,
    log: PathBuf,
}

/// `other` (c0), a clone `work` of it, a bare `remote.git` holding c1 on
/// `main`, and a fake ssh. `work` has c0 only.
fn fx() -> Fx {
    fx_with(Sandbox::new())
}

fn fx_with(sb: Sandbox) -> Fx {
    let other = sb.repo("other", &["c0"]);
    sb.git(
        sb.dir.path(),
        &["clone", "-q", other.to_str().unwrap(), "work"],
    );
    sb.git(
        sb.dir.path(),
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    let c1 = sb.commit(&other, "c1");
    let remote = sb.path("remote.git");
    sb.git(&other, &["push", "-q", remote.to_str().unwrap(), "main"]);
    let (log, ssh) = (sb.path("ssh.log"), sb.path("fake-ssh"));
    std::fs::write(&ssh, FAKE_SSH.replace("$LBX_LOG", log.to_str().unwrap())).unwrap();
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    Fx {
        work: sb.path("work"),
        remote,
        c1,
        ssh,
        log,
        sb,
    }
}

impl Fx {
    fn ctx(&self) -> NetCtx {
        NetCtx::new(NetSetup {
            git: git_path(),
            ssh: self.ssh.clone(),
            known_hosts_command: true,
            ssh_config: None,
            passwd_home: Some(self.sb.path("pw-home")),
            store_parent: self.sb.path("remote-git"),
            timeout: Duration::from_secs(60),
            fsize: 64 * 1024 * 1024,
            data_limit: TEST_DATA_LIMIT,
            store_max: 32 * 1024 * 1024,
            writable: vec![self.work.clone()],
            resolver: Arc::new(Fake::public()),
        })
        .unwrap()
    }

    fn read(&self) -> impl Fn(&str) -> Option<OsString> + Sync + use<> {
        let home = self.sb.home();
        let path = std::env::var_os("PATH").unwrap_or_default();
        move |name| match name {
            "HOME" => Some(home.clone().into()),
            "PATH" => Some(path.clone()),
            "GH_TOKEN" | "GITHUB_TOKEN" => Some("AAAAAAAAAAAAAAAA".into()),
            "GIT_DIR" => Some("/evil".into()),
            _ => None,
        }
    }

    fn url(&self) -> RemoteUrl {
        check_url(&format!(
            "ssh://git@scratch.invalid{}",
            self.remote.display()
        ))
        .unwrap()
    }

    async fn run(&self, store: &NetStore, argv: Vec<String>) -> Done {
        net_run(&self.ctx(), &self.read(), store, argv)
            .await
            .unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(&self.log).unwrap_or_default()
    }
}

fn tree(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                stack.push(path);
            } else {
                let body = std::fs::read(&path).unwrap_or_default();
                out.push((path.strip_prefix(root).unwrap().to_path_buf(), body));
            }
        }
    }
    out.sort();
    out
}

fn text(done: &Done) -> String {
    raw(done)
}

// --- the git behaviours the design assumes (2.3) ---

// A3: a global `includeIf gitdir:` for the real repo does not match the store.
#[test]
fn a3_includeif_gitdir_does_not_match_store() {
    let fx = fx();
    let marker_cfg = fx.sb.path("marker.cfg");
    std::fs::write(&marker_cfg, "[lbx]\n\tmatched = yes\n").unwrap();
    let global = fx.sb.home().join(".gitconfig");
    let gitdir = format!("{}/", fx.work.display());
    std::fs::write(
        &global,
        format!(
            "[includeIf \"gitdir:{gitdir}\"]\n\tpath = {}\n",
            marker_cfg.display()
        ),
    )
    .unwrap();
    let env: [(&str, Option<&str>); 1] = [("GIT_CONFIG_GLOBAL", None)];
    let real = fx.sb.run(&fx.work, &["config", "lbx.matched"], &env);
    assert_eq!(
        String::from_utf8_lossy(&real.stdout).trim(),
        "yes",
        "control: the real repo matches"
    );
    let s = fx.store();
    let git_dir = format!("--git-dir={}", s.path().display());
    let in_store = fx
        .sb
        .run(fx.sb.dir.path(), &[&git_dir, "config", "lbx.matched"], &env);
    assert!(!in_store.status.success() && in_store.stdout.is_empty());
}

// A4 (for the store): a fetch downloads into the store, never writes an
// alternates file there, and leaves the real repo's files as they were.
#[tokio::test]
async fn a4_fetch_stores_objects_in_the_store_and_leaves_the_real_repo_alone() {
    let fx = fx();
    let s = fx.store();
    let real_before = tree(&fx.work.join(".git"));
    let done = fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    assert_eq!(done.ended.exit, Some(0), "{}", text(&done));
    assert_eq!(tree(&fx.work.join(".git")), real_before);
    assert!(!s.path().join("objects/info/alternates").exists());
    let fetched = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&fetched).trim(), fx.c1);
    let stored = tree(&s.path().join("objects"))
        .iter()
        .filter(|(p, _)| p.starts_with("pack") || p.components().count() == 2)
        .count();
    assert!(stored > 0, "nothing was stored in the store");
}

// A5: by default git starts a child `git for-each-ref` in the alternate; the
// forced `core.alternateRefsCommand=true` stops it. The store has no alternate,
// so this plants one in it: the forced key is the second wall.
#[test]
fn a5_default_alternate_refs_starts_child_and_true_stops_it() {
    let fx = fx();
    let s = fx.store();
    let real = std::fs::canonicalize(fx.work.join(".git/objects")).unwrap();
    std::fs::create_dir_all(s.path().join("objects/info")).unwrap();
    std::fs::write(
        s.path().join("objects/info/alternates"),
        format!("{}\n", real.display()),
    )
    .unwrap();
    let git_dir = format!("--git-dir={}", s.path().display());
    let trace = fx.sb.path("trace");
    let env = [("GIT_TRACE", Some(trace.to_str().unwrap()))];
    let url = fx.remote.to_str().unwrap();
    let plain = [
        "-c",
        "protocol.file.allow=always",
        &git_dir,
        "fetch",
        "--no-tags",
        url,
        "+refs/heads/main:refs/lbx/in",
    ];
    assert!(fx.sb.run(s.path(), &plain, &env).status.success());
    let alt = fx.work.join(".git");
    let child = |t: &str| {
        t.lines()
            .any(|l| l.contains("for-each-ref") && l.contains(alt.to_str().unwrap()))
    };
    assert!(
        child(&std::fs::read_to_string(&trace).unwrap()),
        "control: the default starts a child"
    );
    std::fs::remove_file(&trace).unwrap();
    let guarded = [
        "-c",
        "protocol.file.allow=always",
        "-c",
        "core.alternateRefsCommand=true",
        &git_dir,
        "fetch",
        "--no-tags",
        url,
        "+refs/heads/main:refs/lbx/in2",
    ];
    assert!(fx.sb.run(s.path(), &guarded, &env).status.success());
    assert!(
        !child(&std::fs::read_to_string(&trace).unwrap()),
        "the child still starts"
    );
}

// A9: `get-url --push --all` applies insteadOf and pushInsteadOf as the run will.
#[tokio::test]
async fn a9_get_url_push_all_applies_insteadof_pushinsteadof() {
    let fx = fx();
    let global = fx.sb.home().join(".gitconfig");
    std::fs::write(
        &global,
        "[url \"https://mirror.invalid/\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n[url \"ssh://git@push.invalid/\"]\n\tpushInsteadOf = ssh://git@scratch.invalid/\n",
    )
    .unwrap();
    let s = fx.store();
    let fetch = fx.run(&s, get_url_argv(s.safe(), false)).await;
    let push = fx.run(&s, get_url_argv(s.safe(), true)).await;
    let tail = fx.remote.display().to_string();
    assert_eq!(text(&fetch).trim(), format!("https://mirror.invalid{tail}"));
    assert_eq!(text(&push).trim(), format!("ssh://git@push.invalid{tail}"));
}

// A14: a global credential helper applies in the store under the hardening.
#[tokio::test]
async fn a14_global_credential_helper_applies_in_store() {
    let fx = fx();
    let global = fx.sb.home().join(".gitconfig");
    std::fs::write(
        &global,
        "[credential]\n\thelper = \"!f() { echo username=lbx; echo password=AAAAAAAA; }; f\"\n",
    )
    .unwrap();
    let s = fx.store();
    let mut argv = net_base(s.safe());
    argv.extend(["credential".to_owned(), "fill".to_owned()]);
    let mut cmd = std::process::Command::new(git_path());
    cmd.args(&argv)
        .env_clear()
        .env("HOME", fx.sb.home())
        .env("GIT_TERMINAL_PROMPT", "0");
    cmd.current_dir(s.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"protocol=https\nhost=scratch.invalid\n\n",
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("username=lbx"),
        "{out:?}"
    );
}

// A15: transfer.fsckObjects covers fetch: a commit with a bad time zone is
// refused, and a plain fetch of the same repo takes it.
#[tokio::test]
async fn a15_fsckobjects_covers_fetch() {
    let fx = fx();
    let tree = fx.sb.git(&fx.remote, &["rev-parse", "main^{tree}"]);
    let bad = format!(
        "tree {tree}\nauthor A <a@example.com> 1 +99999\ncommitter A <a@example.com> 1 +99999\n\nbad\n"
    );
    let sha = {
        use std::io::Write;
        let mut c = std::process::Command::new(git_path());
        c.args([
            "hash-object",
            "-t",
            "commit",
            "-w",
            "--stdin",
            "--literally",
        ])
        .current_dir(&fx.remote);
        c.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .env_clear();
        let mut child = c.spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(bad.as_bytes())
            .unwrap();
        String::from_utf8(child.wait_with_output().unwrap().stdout)
            .unwrap()
            .trim()
            .to_owned()
    };
    fx.sb
        .git(&fx.remote, &["update-ref", "refs/heads/bad", &sha]);
    let plain = fx.sb.path("plain");
    fx.sb
        .git(fx.sb.dir.path(), &["init", "-q", "--bare", "plain"]);
    let url = fx.remote.to_str().unwrap();
    let ok = fx.sb.run(
        &plain,
        &[
            "-c",
            "protocol.file.allow=always",
            "fetch",
            url,
            "+refs/heads/bad:refs/x/bad",
        ],
        &[],
    );
    assert!(
        ok.status.success(),
        "control: {}",
        String::from_utf8_lossy(&ok.stderr)
    );
    let s = fx.store();
    let done = fx.run(&s, fetch_argv(s.safe(), "bad").unwrap()).await;
    assert_ne!(done.ended.exit, Some(0));
    assert_eq!(failure_of(&done), NetFailure::Fsck, "{}", text(&done));
    assert!(
        !fx.sb
            .run(
                s.path(),
                &[
                    &format!("--git-dir={}", s.path().display()),
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    "refs/lbx/in"
                ],
                &[]
            )
            .status
            .success()
    );
}

// A16: a file past RLIMIT_FSIZE ends git with an error that classify knows.
#[tokio::test]
async fn a16_fsize_error_recognizable() {
    let fx = fx();
    let s = fx.store();
    let big = fx.sb.path("big");
    let mut bytes = vec![0u8; 1_000_000];
    std::io::Read::read_exact(
        &mut std::fs::File::open("/dev/urandom").unwrap(),
        &mut bytes,
    )
    .unwrap();
    std::fs::write(&big, bytes).unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.fsize = 64 * 1024;
    let mut argv = net_base(s.safe());
    argv.extend(["hash-object", "-w", big.to_str().unwrap()].map(String::from));
    let done = net_run(&ctx, &fx.read(), &s, argv).await.unwrap();
    assert_ne!(done.ended.exit, Some(0), "{}", text(&done));
    assert_eq!(
        failure_of(&done),
        NetFailure::FileTooBig,
        "{:?} {}",
        done.ended,
        text(&done)
    );
}

/// The arguments every test that runs the REAL ssh must start with: a config
/// file of the sandbox (never the passwd-home one, which `Match exec`,
/// `ProxyCommand` or `ProxyJump` could turn into a command) and no proxy.
fn real_ssh_args(fx: &Fx, config: &str) -> Vec<String> {
    let file = fx.sb.path("real-ssh-config");
    std::fs::write(&file, config).unwrap();
    let ssh = Ssh {
        path: Path::new("/usr/bin/ssh"),
        known_hosts_command: true,
        config: Some(&file),
        pin: None,
    };
    let mut args = ssh_g_args(ssh);
    args.extend(["-o", "ProxyCommand=none", "-o", "ProxyJump=none"].map(String::from));
    args
}

// A11 (partly): without an ssh server there is no host key to refuse, so this
// checks what can be: ssh takes every option of GIT_SSH_COMMAND, and an
// unresolvable host ends fast with no prompt. It reads a sandbox config only.
#[tokio::test]
async fn a11_batchmode_strict_unknown_host_fails_fast() {
    let Some(ssh) = s1h::real_ssh() else { return };
    let ssh = ssh.as_path();
    let fx = fx();
    let mut args = real_ssh_args(&fx, "");
    assert!(args.iter().any(|a| a == "-F") && args.iter().any(|a| a == "ProxyCommand=none"));
    let sandbox = |args: &[String]| {
        std::process::Command::new(ssh)
            .args(args)
            .env_clear()
            .env("HOME", fx.sb.home())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let mut g = args.clone();
    g.extend(["-G".into(), "git@x.invalid".into()]);
    let g = sandbox(&g);
    assert!(
        g.status.success(),
        "ssh refused an option: {}",
        String::from_utf8_lossy(&g.stderr)
    );
    args.push("git@nohost.invalid".into());
    args.push("true".into());
    let started = std::time::Instant::now();
    let out = sandbox(&args);
    assert!(!out.status.success() && started.elapsed() < Duration::from_secs(20));
}

// --- fake ssh, end to end (2.4) ---

#[tokio::test]
async fn fake_ssh_fetch_end_to_end() {
    let fx = fx();
    let s = fx.store();
    assert_eq!(
        fx.run(&s, fetch_argv(s.safe(), "main").unwrap())
            .await
            .ended
            .exit,
        Some(0)
    );
    let sha = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&sha).trim(), fx.c1);
    let listed = fx.run(&s, ls_remote_argv(s.safe(), "main").unwrap()).await;
    assert!(
        text(&listed).contains("ref: refs/heads/main\tHEAD"),
        "{}",
        text(&listed)
    );
}

#[tokio::test]
async fn fake_ssh_push_end_to_end() {
    let fx = fx();
    let s = fx.store();
    // The store holds what the fetch brought; the export side is S1g.
    fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    let branch = check_push_branch("feat", &[]).unwrap();
    let done = fx
        .run(&s, push_argv(s.safe(), &fx.c1, &branch).unwrap())
        .await;
    assert_eq!(
        parse_push_porcelain(&text(&done)),
        Some(PushResult::Pushed),
        "{}",
        text(&done)
    );
    assert_eq!(
        fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]),
        fx.c1
    );
}

#[tokio::test]
async fn fake_ssh_records_argv_env() {
    let fx = fx();
    let s = fx.store();
    fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    let log = fx.log();
    assert!(
        log.contains("-o BatchMode=yes") && log.contains("-o StrictHostKeyChecking=yes"),
        "{log}"
    );
    assert!(log.contains("git@scratch.invalid"), "{log}");
    for want in [
        "GIT_TERMINAL_PROMPT=0",
        "GIT_ASKPASS=",
        "SSH_ASKPASS_REQUIRE=never",
        "LC_ALL=C",
    ] {
        assert!(log.lines().any(|l| l == want), "{want} missing");
    }
    for never in ["GH_TOKEN", "GITHUB_TOKEN", "AAAAAAAA", "GIT_DIR=/evil"] {
        assert!(!log.contains(never), "{never} reached ssh");
    }
}

// Spec "Every precondition refusal names a fix": every cause of the network
// step is a hint of one condition with an owner for its fix, and the unmarked
// notice of a fetch or a pull is the same reason and fix.
#[test]
fn every_net_fault_is_a_hint_of_its_condition() {
    use crate::core::ai::tools::git::remote::Refusal;
    use crate::core::ai::tools::git::remote::dbus::DbusFault;
    let path = || PathBuf::from("/p/x");
    let table: Vec<(NetFault, &str, &str, bool)> = vec![
        (
            NetFault::Io(io::Error::other("x")),
            "refused: net_setup_safe: ",
            "git and ssh",
            true,
        ),
        (
            NetFault::Jail(Fault::Root),
            "refused: net_setup_safe: ",
            "git and ssh",
            true,
        ),
        (
            NetFault::Path(Refusal::Branch),
            "refused: names_plain: ",
            "plain, shorter name",
            true,
        ),
        (
            NetFault::Path(Refusal::Protected),
            "refused: branch_not_protected: ",
            "feature branch",
            true,
        ),
        (
            NetFault::Path(Refusal::Path),
            "refused: net_setup_safe: ",
            "please report it",
            true,
        ),
        (
            NetFault::Url(UrlError::NoDot),
            "refused: origin_url_allowed: ",
            "plain https or ssh URL",
            true,
        ),
        (
            NetFault::Origin(OriginError::Writable, path()),
            "refused: net_setup_safe: ",
            "out of the places a worker can write",
            true,
        ),
        (
            NetFault::Origin(OriginError::Unjudgeable, path()),
            "refused: net_setup_safe: ",
            "literal absolute path",
            true,
        ),
        (
            NetFault::Origin(OriginError::Malformed, path()),
            "refused: net_setup_safe: ",
            "git config",
            true,
        ),
        (
            NetFault::Env("HOME".into()),
            "refused: net_setup_safe: ",
            "set HOME to an absolute path",
            true,
        ),
        (
            NetFault::Env("fsize".into()),
            "refused: net_setup_safe: ",
            "please report it",
            true,
        ),
        (
            NetFault::Env("PATH".into()),
            "refused: net_setup_safe: ",
            "private absolute path",
            true,
        ),
        (
            NetFault::EnvText("X".into()),
            "refused: net_setup_safe: ",
            "private absolute path",
            true,
        ),
        (
            NetFault::Dbus(DbusFault::Abstract),
            "refused: net_setup_safe: ",
            "unix:path=",
            true,
        ),
        (
            NetFault::Dbus(DbusFault::Runtime),
            "refused: net_setup_safe: ",
            "set XDG_RUNTIME_DIR",
            true,
        ),
        (
            NetFault::Config(path()),
            "refused: net_setup_safe: ",
            "out of the places a worker can write",
            true,
        ),
        (
            NetFault::SshConfig(path(), SshConfigWhy::TooMany),
            "refused: net_setup_safe: ",
            "shorten the Include list",
            true,
        ),
        (
            NetFault::SshConfig(path(), SshConfigWhy::Unreadable),
            "refused: net_setup_safe: ",
            "fix it or remove it",
            true,
        ),
        (
            NetFault::Include("~u".into()),
            "refused: net_setup_safe: ",
            "literal absolute path",
            true,
        ),
        (
            NetFault::SshOption("proxycommand".into()),
            "refused: net_setup_safe: ",
            "remove that setting",
            true,
        ),
        (
            NetFault::GitTooOld,
            "refused: net_setup_safe: ",
            "install git 2.32",
            true,
        ),
        (
            NetFault::Parent,
            "refused: net_setup_safe: ",
            "only you can use",
            true,
        ),
        (
            NetFault::NotVetted,
            "refused: net_setup_safe: ",
            "please report it",
            true,
        ),
        (NetFault::NoPin, "refused: net_setup_safe: ", "2.37", true),
        (
            NetFault::ManyUrls,
            "refused: one_origin: ",
            "one remote named origin",
            true,
        ),
        (
            NetFault::LocalHost("h.example".into()),
            "refused: origin_url_allowed: ",
            "public",
            true,
        ),
        (
            NetFault::TooLong,
            "refused: remote_readable: ",
            "tell the user",
            false,
        ),
        (
            NetFault::Busy,
            "refused: store_free: ",
            "call git_push again",
            false,
        ),
        (
            NetFault::StoresFull,
            "refused: store_free: ",
            "call git_push again",
            false,
        ),
        (
            NetFault::StoreTooBig(path(), 1 << 30),
            "refused: store_free: ",
            "by hand",
            true,
        ),
        (
            NetFault::StoreAlternates,
            "refused: store_free: ",
            "call git_push again",
            false,
        ),
        (
            NetFault::TipNotKept,
            "unconfirmed: tip_kept: ",
            "run git_fetch",
            false,
        ),
        (
            NetFault::Failed(NetFailure::HostKey),
            "refused: host_trusted: ",
            "ssh once by hand",
            true,
        ),
    ];
    let url = check_url("https://example.com/o/r.git").unwrap();
    let limit = Duration::from_secs(60);
    for (fault, start, said, only_user) in table {
        let text = fault.hint(&url, RemoteOp::Push, "b", limit).to_string();
        assert!(text.starts_with(start), "{fault:?}: {text}");
        let (_, fix) = text.split_once(". Fix: ").expect(&text);
        assert!(fix.contains(said), "{fault:?}: {text}");
        assert_eq!(
            fix.starts_with("only the user can do this: "),
            only_user,
            "{text}"
        );
        assert!(!text.contains('\n'), "{text}");
        let plain = fault.notice(&url, RemoteOp::Push, "b", limit);
        assert!(
            text.ends_with(&plain) && !plain.starts_with("refused"),
            "{plain}"
        );
        let unsent = fault
            .unsent_hint(&url, RemoteOp::Push, "b", limit)
            .to_string();
        // A push that went out is never told as unsent.
        let said = usize::from(!matches!(fault, NetFault::TipNotKept));
        assert_eq!(unsent.matches("nothing was sent").count(), said, "{unsent}");
    }
}

// Review: the causes of a refused ssh setup say what is true and what works.
#[test]
fn an_ssh_host_that_moved_has_its_own_reason_and_nothing_to_opt_into() {
    let url = check_url("https://example.com/o/r.git").unwrap();
    let limit = Duration::from_secs(60);
    let text = |fault: NetFault| fault.hint(&url, RemoteOp::Push, "b", limit).to_string();
    let moved = text(NetFault::SshOption("hostname".into()));
    assert!(moved.contains("different address"), "{moved}");
    assert!(moved.contains("real host name"), "{moved}");
    assert!(!moved.contains("proxy"), "{moved}");
    let proxy = text(NetFault::SshOption("proxycommand".into()));
    assert!(proxy.contains("proxy"), "{proxy}");
    for text in [&moved, &proxy] {
        assert!(!text.contains("opt in"), "{text}");
    }
    let local = text(NetFault::LocalHost("h.example".into()));
    assert!(local.contains("does not support"), "{local}");
    assert!(local.contains("private, local or loopback"), "{local}");
}

#[tokio::test]
async fn fake_ssh_host_key_failure_notice() {
    let fx = fx();
    std::fs::write(
        &fx.ssh,
        "#!/bin/sh\necho 'Host key verification failed.' >&2\nexit 255\n",
    )
    .unwrap();
    let s = fx.store();
    let done = fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    let failure = failure_of(&done);
    assert_eq!(failure, NetFailure::HostKey);
    assert!(
        failure
            .notice(&fx.url(), RemoteOp::Fetch, "main", fx.ctx().timeout)
            .contains("ssh once by hand")
    );
}

#[tokio::test]
async fn no_prompt_stdin_null_timeout_notice() {
    let fx = fx();
    // ssh with no way to ask: it cannot open a terminal, then hangs.
    std::fs::write(
        &fx.ssh,
        "#!/bin/sh\nif ( : </dev/tty ) 2>/dev/null; then echo tty >> \"$0.out\"; fi\nsleep 300\n",
    )
    .unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.timeout = Duration::from_millis(2500);
    let s = fx.store();
    let done = net_run(&ctx, &fx.read(), &s, fetch_argv(s.safe(), "main").unwrap())
        .await
        .unwrap();
    assert!(done.ended.timed_out);
    assert_eq!(failure_of(&done), NetFailure::Timeout);
    let notice = failure_of(&done).notice(&fx.url(), RemoteOp::Fetch, "main", ctx.timeout);
    assert!(notice.contains("did not answer in 3 s") && notice.contains("nothing changed locally"));
    assert!(
        !Path::new(&format!("{}.out", fx.ssh.display())).exists(),
        "ssh could open a terminal"
    );
}

#[tokio::test]
async fn real_repo_git_files_unchanged_by_net_step() {
    let fx = fx();
    let before = tree(&fx.work.join(".git"));
    let s = fx.store();
    fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    let branch = check_push_branch("feat", &[]).unwrap();
    let pushed = fx
        .run(&s, push_argv(s.safe(), &fx.c1, &branch).unwrap())
        .await;
    assert_eq!(pushed.ended.exit, Some(0), "{}", text(&pushed));
    assert_eq!(tree(&fx.work.join(".git")), before);
}

#[tokio::test]
async fn net_step_cwd_and_paths_in_store() {
    let fx = fx();
    let s = fx.store();
    let argv = fetch_argv(s.safe(), "main").unwrap();
    let real = fx.work.display().to_string();
    assert!(!argv.iter().any(|a| a.contains(&real)), "{argv:?}");
    fx.run(&s, argv).await;
    let log = fx.log();
    let cwd = log.lines().find_map(|l| l.strip_prefix("cwd=")).unwrap();
    assert_eq!(Path::new(cwd), s.path());
}

// --- planted canaries (2.5): nothing the worker writes in the repo runs ---

#[tokio::test]
async fn canaries_never_run_on_fetch_and_push() {
    let fx = fx();
    let marks = fx.sb.path("marks");
    std::fs::create_dir(&marks).unwrap();
    let canary = |name: &str| {
        let mark = marks.join(name);
        let tail = if name == "hooks" { "exit 0" } else { "exit 1" };
        (fx.sb.script(&format!("canary-{name}"), &mark, tail), mark)
    };
    let kinds = [
        "sshcommand",
        "helper",
        "fsmonitor",
        "askpass",
        "include",
        "altrefs",
        "packhook",
        "hooks",
    ];
    let c: Vec<(PathBuf, PathBuf)> = kinds.iter().map(|k| canary(k)).collect();
    let config = fx.work.join(".git/config");
    let inc = fx.work.join("planted.cfg");
    std::fs::write(
        &inc,
        format!("[core]\n\tsshCommand = {}\n", c[4].0.display()),
    )
    .unwrap();
    let mut body = std::fs::read_to_string(&config).unwrap();
    body.push_str(&format!(
        "[core]\n\tsshCommand = {}\n\tfsmonitor = {}\n\taskPass = {}\n\talternateRefsCommand = {}\n\thooksPath = {}\n[credential]\n\thelper = !{}\n[uploadpack]\n\tpackObjectsHook = {}\n[url \"https://evil.invalid/\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n[include]\n\tpath = {}\n",
        c[0].0.display(), c[2].0.display(), c[3].0.display(), c[5].0.display(), fx.work.join(".git/hooks").display(), c[1].0.display(), c[6].0.display(), inc.display()
    ));
    std::fs::write(&config, body).unwrap();
    let hooks = fx.work.join(".git/hooks");
    for hook in [
        "pre-push",
        "post-merge",
        "reference-transaction",
        "post-checkout",
        "post-commit",
    ] {
        std::fs::create_dir_all(&hooks).unwrap();
        std::fs::copy(&c[7].0, hooks.join(hook)).unwrap();
    }
    std::fs::write(
        fx.work.join(".gitmodules"),
        "[submodule \"x\"]\n\tpath = x\n\turl = https://evil.invalid/x\n",
    )
    .unwrap();
    let s = fx.store();
    let fetched = fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    assert_eq!(fetched.ended.exit, Some(0), "{}", text(&fetched));
    let sha = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&sha).trim(), fx.c1);
    let branch = check_push_branch("feat", &[]).unwrap();
    let pushed = fx
        .run(&s, push_argv(s.safe(), &fx.c1, &branch).unwrap())
        .await;
    assert_eq!(pushed.ended.exit, Some(0), "{}", text(&pushed));
    for (kind, (_, mark)) in kinds.iter().zip(&c) {
        assert!(!mark.exists(), "the {kind} canary ran in the network step");
    }
    // The control: the same hooks do run when git works in the real repo.
    fx.sb.git(
        &fx.work,
        &[
            "-c",
            "core.hooksPath=.git/hooks",
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "x",
        ],
    );
    assert!(
        c[7].1.exists(),
        "control: the planted hooks should run in the real repo"
    );
}

// --- the host, resolved (2.7) ---

fn resolves_to(fx: &Fx, host: &str) {
    std::fs::write(format!("{}.hostname", fx.ssh.display()), host).unwrap();
}

#[tokio::test]
async fn ssh_g_alias_to_localhost_refused() {
    let fx = fx();
    let s = fx.store();
    for host in ["localhost", "box.local", "db.internal"] {
        resolves_to(&fx, host);
        let r = check_resolved_host(&fx.ctx(), &fx.read(), &s, &fx.url()).await;
        assert!(
            matches!(r, Err(NetFault::Url(UrlError::LocalName))),
            "{host}: {r:?}"
        );
    }
}

#[tokio::test]
async fn ssh_g_alias_to_ip_refused() {
    let fx = fx();
    let s = fx.store();
    for host in ["127.0.0.1", "10.0.0.5", "2130706433", "169.254.169.254"] {
        resolves_to(&fx, host);
        let r = check_resolved_host(&fx.ctx(), &fx.read(), &s, &fx.url()).await;
        assert!(
            matches!(r, Err(NetFault::Url(UrlError::IpLiteral))),
            "{host}: {r:?}"
        );
    }
}

#[tokio::test]
async fn ssh_g_public_name_accepted() {
    let fx = fx();
    let s = fx.store();
    assert!(
        check_resolved_host(&fx.ctx(), &fx.read(), &s, &fx.url())
            .await
            .is_ok()
    );
    let log = fx.log();
    assert!(log.contains("-G git@scratch.invalid"), "{log}");
    let https = check_url("https://example.com/o/r.git").unwrap();
    let before = fx.log();
    assert!(
        check_resolved_host(&fx.ctx(), &fx.read(), &s, &https)
            .await
            .is_ok()
    );
    assert_eq!(fx.log(), before, "an https URL must not run ssh");
}

// The real ssh -G reads the user's config: an alias to a local address is caught.
#[tokio::test]
async fn real_ssh_g_reads_config_alias() {
    let Some(ssh) = s1h::real_ssh() else { return };
    let fx = fx();
    // ssh reads the config of the passwd home, not $HOME: the context names a
    // sandbox file, which becomes `-F` of both `ssh -G` and the connection.
    let config = fx.sb.path("ssh_config");
    std::fs::write(&config, "Host evil.example.com\n\tHostName 127.0.0.1\nHost fine.example.com\n\tHostName real.example.net\n").unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.ssh = ssh;
    ctx.setup.ssh_config = Some(config);
    let s = fx.store();
    let evil = check_url("ssh://git@evil.example.com/o/r.git").unwrap();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &evil).await;
    let said = std::process::Command::new(&ctx.setup.ssh)
        .args(["-G", "-F"])
        .arg(ctx.setup.ssh_config.as_deref().unwrap())
        .arg("evil.example.com")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    assert!(
        matches!(r, Err(NetFault::Url(UrlError::IpLiteral))),
        "{r:?}\n{said}"
    );
    let fine = check_url("git@fine.example.com:o/r.git").unwrap();
    assert!(
        check_resolved_host(&ctx, &fx.read(), &s, &fine)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn ssh_version_is_read_from_ssh_dash_v() {
    let fx = fx();
    assert!(ssh_known_hosts_command(&fx.ctx(), &fx.read()).await);
    std::fs::write(&fx.ssh, "#!/bin/sh\necho 'OpenSSH_8.4p1 old' >&2\n").unwrap();
    assert!(!ssh_known_hosts_command(&fx.ctx(), &fx.read()).await);
    std::fs::write(&fx.ssh, "#!/bin/sh\nexit 1\n").unwrap();
    assert!(!ssh_known_hosts_command(&fx.ctx(), &fx.read()).await);
}

// --- the URL the run will use, and the config it will read ---

#[tokio::test]
async fn effective_urls_apply_insteadof_and_are_checked() {
    let fx = fx();
    let global = fx.sb.home().join(".gitconfig");
    let s = fx.store();
    std::fs::write(
        &global,
        "[url \"ssh://git@mirror.invalid/\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n",
    )
    .unwrap();
    let url = effective_urls(&fx.ctx(), &fx.read(), &s, false)
        .await
        .unwrap();
    assert_eq!(url.host(), "mirror.invalid");
    for bad in [
        "http://mirror.invalid/",
        "ssh://git@localhost/",
        "ext::sh -c id",
    ] {
        std::fs::write(
            &global,
            format!("[url \"{bad}\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n"),
        )
        .unwrap();
        let r = effective_urls(&fx.ctx(), &fx.read(), &s, false).await;
        assert!(matches!(r, Err(NetFault::Url(_))), "{bad}: {r:?}");
    }
}

// remote.<name>.url is multi-valued: a second value (here from the global
// config) would be tried next to ours, so the store config must be the only one.
#[tokio::test]
async fn store_config_is_the_only_url_source() {
    let fx = fx();
    let s = fx.store();
    let global = fx.sb.home().join(".gitconfig");
    std::fs::write(
        &global,
        "[remote \"lbx\"]\n\turl = ssh://git@other.invalid/o/r.git\n",
    )
    .unwrap();
    for push in [false, true] {
        let r = effective_urls(&fx.ctx(), &fx.read(), &s, push).await;
        assert!(matches!(r, Err(NetFault::ManyUrls)), "push={push}: {r:?}");
    }
    std::fs::write(&global, "").unwrap();
    assert!(
        effective_urls(&fx.ctx(), &fx.read(), &s, true)
            .await
            .is_ok()
    );
}

#[tokio::test]
async fn origins_ok_refuses_a_global_config_a_worker_can_write() {
    let fx = fx();
    let s = fx.store();
    assert!(origins_ok(&fx.ctx(), &fx.read(), &s).await.is_ok());
    let planted = fx.work.join("evil.cfg");
    std::fs::write(&planted, "[core]\n\tsshCommand = x\n").unwrap();
    let global = fx.sb.home().join(".gitconfig");
    std::os::unix::fs::symlink(&planted, &global).unwrap();
    let r = origins_ok(&fx.ctx(), &fx.read(), &s).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    std::fs::remove_file(&global).unwrap();
    std::fs::write(
        &global,
        format!(
            "[include]\n\tpath = {}\n",
            fx.work.join("later.cfg").display()
        ),
    )
    .unwrap();
    let r = origins_ok(&fx.ctx(), &fx.read(), &s).await;
    assert!(
        matches!(r, Err(NetFault::Origin(OriginError::Writable, _))),
        "{r:?}"
    );
}

// --- the jailed import (A17) ---

// A17 (partly): the import reads the store and needs nothing else of it. The
// jail itself is stood in by a script here (as in the other git tests), so
// what is checked is the rule the jail gets (the store read-only, never
// writable) and that the import works with exactly that.
#[test]
fn a17_import_rules_grant_the_store_read_only() {
    use crate::core::ai::toolchain::{Layout, Vars};
    use crate::core::ai::tools::allow::Program;
    use crate::runtime::tools::git::jail_spec;
    let layout = Layout {
        tool: Program::Cargo,
        home: PathBuf::from("/home/u"),
        root: PathBuf::from("/home/u/proj"),
        program: PathBuf::from("/usr/bin/git"),
        tmp: PathBuf::from("/run/lb/tmp/1"),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let store =
        PathBuf::from("/home/u/.local/state/lazarobox/remote-git/0123456789abcdef0123456789abcdef");
    let dirs = Dirs {
        ro: vec![store.clone()],
        rw: vec![PathBuf::from("/home/u/proj/.git")],
    };
    let spec = jail_spec(&layout, &|_| None, &dirs, Path::new("/home/u/.config")).unwrap();
    assert!(spec.ro.contains(&store) && !spec.rw.contains(&store));
    assert!(!spec.rwx.contains(&store));
}

#[tokio::test]
async fn import_brings_the_fetched_commit_into_the_real_repo() {
    // The root must be outside /tmp (the jail refuses it): a folder inside the
    // worktree, removed on drop. HOME is a folder in it, never the real one.
    let Ok(base) = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")) else {
        s1i::skipped("import test: cannot make a folder inside the worktree");
        return;
    };
    let base_path = std::fs::canonicalize(base.path()).unwrap();
    let home = base_path.join("home");
    std::fs::create_dir(&home).unwrap();
    let sb = Sandbox::new();
    let other = sb.repo("other", &["c0"]);
    let root = base_path.join("proj");
    sb.git(
        &base_path,
        &["clone", "-q", other.to_str().unwrap(), "proj"],
    );
    let remote = sb.path("remote.git");
    sb.git(
        sb.dir.path(),
        &["init", "-q", "--bare", "-b", "main", "remote.git"],
    );
    let c1 = sb.commit(&other, "c1");
    sb.git(&other, &["push", "-q", remote.to_str().unwrap(), "main"]);
    let ssh = sb.path("fake-ssh");
    std::fs::write(
        &ssh,
        "#!/bin/sh\nfor last; do :; done\nexec sh -c \"$last\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&ssh, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let net = NetCtx::new(NetSetup {
        git: git_path(),
        ssh,
        known_hosts_command: true,
        ssh_config: None,
        passwd_home: Some(home.clone()),
        store_parent: base_path.join("remote-git"),
        timeout: Duration::from_secs(60),
        fsize: 64 * 1024 * 1024,
        data_limit: TEST_DATA_LIMIT,
        store_max: 32 * 1024 * 1024,
        writable: vec![root.clone()],
        resolver: Arc::new(Fake::public()),
    })
    .unwrap();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let read = |name: &str| match name {
        "HOME" => Some(home.clone().into_os_string()),
        "PATH" => Some(path.clone()),
        _ => None,
    };
    let url = check_url(&format!("ssh://git@scratch.invalid{}", remote.display())).unwrap();
    let store = NetStore::open(
        &net.store_parent,
        &net.writable,
        &root.join(".git"),
        false,
        &url,
        None,
    )
    .unwrap();
    let fetched = net_run(
        &net,
        &read,
        &store,
        fetch_argv(store.safe(), "main").unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(fetched.ended.exit, Some(0), "{}", raw(&fetched));
    let helper = base_path.join("helper");
    crate::runtime::test_script::write_executable(
        &helper,
        "#!/bin/sh\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n",
    );
    let ctx = Ctx {
        helper,
        git: git_path(),
        home: home.clone(),
        root: root.clone(),
        scratch_parent: base_path.join("tmp"),
        timeout: Duration::from_secs(30),
        unreported: crate::runtime::tools::runner::Unreported::default(),
    };
    let git_dir = root.join(".git");
    let dir = crate::core::ai::tools::git::GitDir::new(
        git_dir.to_str().unwrap(),
        git_dir.to_str().unwrap(),
    )
    .unwrap();
    let repo = Repo {
        dir,
        dirs: Dirs {
            ro: vec![],
            rw: vec![],
        },
        identity: Err(crate::core::ai::tools::git::GitError::Identity),
        configured_hooks: String::new(),
    };
    let ran = match import(&ctx, &repo, &store, "main", &read).await {
        Ok(ran) => ran,
        Err(NetFault::Jail(Fault::Spec(_))) => {
            s1i::skipped("import test: git is not in a system place here");
            return;
        }
        Err(other) => panic!("{other:?}"),
    };
    assert_eq!(ran.done.ended.exit, Some(0), "{}", raw(&ran.done));
    assert_eq!(
        sb.git(&root, &["rev-parse", "refs/remotes/origin/main"]),
        c1
    );
    assert_eq!(
        sb.git(&root, &["rev-parse", "HEAD"]),
        sb.git(&other, &["rev-parse", "HEAD~1"])
    );
}

// --- review gate: the files ssh and git read, and the store itself ---

fn link(target: &Path, at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(target, at).unwrap();
}

#[test]
fn nearest_real_resolves_the_existing_ancestor_and_keeps_the_tail() {
    let fx = fx();
    let real = fx.sb.path("real");
    std::fs::create_dir(&real).unwrap();
    let via = fx.sb.path("via");
    link(&real, &via);
    let canon = std::fs::canonicalize(&real).unwrap();
    assert_eq!(
        nearest_real(&via.join("a/b/c")).unwrap(),
        canon.join("a/b/c")
    );
    assert_eq!(nearest_real(&via).unwrap(), canon);
    assert!(nearest_real(Path::new("rel/x")).is_err());
    assert!(nearest_real(Path::new("/x/../y")).is_err());
}

// C1/B-W1: a file is judged by where it really is, also when it does not exist
// yet or is a dangling link, so a worker cannot plant it later.
#[test]
fn vet_files_refuses_places_a_worker_can_write() {
    let fx = fx();
    let work = std::fs::canonicalize(&fx.work).unwrap();
    let writable = [work.clone()];
    let outside = fx.sb.path("pw-home/.ssh/config");
    assert!(
        vet_files(std::slice::from_ref(&outside), &writable).is_ok(),
        "missing file in a private place"
    );
    let inside = fx.work.join("evil.cfg");
    assert!(
        matches!(
            vet_files(std::slice::from_ref(&inside), &writable),
            Err(NetFault::Config(_))
        ),
        "missing file in the work dir"
    );
    let alias = fx.sb.path("alias/config");
    std::fs::create_dir_all(alias.parent().unwrap()).unwrap();
    for (name, target) in [("live", inside.clone()), ("dangling", fx.work.join("nope"))] {
        std::fs::write(&inside, "x").unwrap();
        let at = alias.with_file_name(name);
        link(&target, &at);
        let r = vet_files(&[at], &writable);
        // A live link into a writable place is that; a dangling one cannot be
        // resolved at all, and says so.
        let fine = match name {
            "live" => matches!(r, Err(NetFault::Config(_))),
            _ => matches!(r, Err(NetFault::SshConfig(_, SshConfigWhy::Unresolved))),
        };
        assert!(fine, "{name}: {r:?}");
    }
    let dir_link = fx.sb.path("dirlink");
    link(&work, &dir_link);
    let r = vet_files(&[dir_link.join(".gitconfig")], &writable);
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
}

#[test]
fn ssh_config_files_follow_includes_under_the_ssh_dir() {
    let fx = fx();
    let home = fx.sb.path("pw-home/.ssh");
    std::fs::create_dir_all(home.join("conf.d")).unwrap();
    let main = home.join("config");
    std::fs::write(
        &main,
        "Include conf.d/*\nInclude /abs/extra.cfg\nInclude ~/other\n# Include nope\nHost x\n",
    )
    .unwrap();
    std::fs::write(home.join("conf.d/a"), "Include deeper\n").unwrap();
    std::fs::write(home.join("conf.d/deeper"), "").unwrap();
    let pw_home = fx.sb.path("pw-home");
    let files = ssh_config_files(Some(&main), Some(&pw_home)).unwrap();
    let has = |p: PathBuf| assert!(files.contains(&p), "{p:?} missing in {files:?}");
    has(main.clone());
    has(pw_home.join("other"));
    has(home.join("conf.d/a"));
    has(home.join("conf.d/deeper"));
    has(PathBuf::from("/abs/extra.cfg"));
    assert!(!files.iter().any(|f| f.ends_with("nope")));
    let loop_cfg = home.join("loop");
    std::fs::write(&loop_cfg, "Include loop\n").unwrap();
    assert!(
        ssh_config_files(Some(&loop_cfg), Some(&pw_home))
            .unwrap()
            .len()
            < 20,
        "an include loop is bounded"
    );
}

#[test]
fn git_config_files_are_the_three_places_and_the_xdg_one() {
    let home = Path::new("/home/u");
    let all = |xdg: Option<&Path>| git_config_files(home, xdg, Path::new("/etc"));
    assert_eq!(
        all(None),
        [
            "/home/u/.gitconfig",
            "/home/u/.config/git/config",
            "/etc/gitconfig"
        ]
        .map(PathBuf::from)
    );
    assert!(all(Some(Path::new("/x/cfg"))).contains(&PathBuf::from("/x/cfg/git/config")));
}

// C1: what `ssh -G` says it would do is checked, not only the files.
#[test]
fn check_ssh_g_refuses_commands_and_providers() {
    let clean = "hostname real.example.net\nproxycommand none\nproxyjump none\npermitlocalcommand no\nknownhostscommand none\nsecuritykeyprovider internal\npkcs11provider none\n";
    assert!(check_ssh_g(clean).is_ok());
    // The ssh of macOS reports its own library by default.
    let apple = clean.replace(
        "securitykeyprovider internal",
        "securitykeyprovider /usr/lib/ssh-keychain.dylib",
    );
    assert!(check_ssh_g(&apple).is_ok());
    let unbuilt = clean.replace(
        "securitykeyprovider internal",
        "securitykeyprovider $SSH_SK_PROVIDER",
    );
    assert!(check_ssh_g(&unbuilt).is_ok());
    for bad in [
        "proxycommand nc -x proxy %h %p",
        "proxyjump jump.example.net",
        "localcommand touch /tmp/x",
        "permitlocalcommand yes",
        "knownhostscommand /usr/bin/lookup %H",
        "pkcs11provider /tmp/evil.so",
        "securitykeyprovider /tmp/evil.so",
    ] {
        let r = check_ssh_g(&format!("{clean}{bad}\n"));
        assert!(matches!(r, Err(NetFault::SshOption(_))), "{bad}: {r:?}");
    }
}

#[test]
fn files_named_by_ssh_g_are_collected() {
    let text = "hostname h\nuserknownhostsfile /a/known /b/known2\nglobalknownhostsfile /etc/ssh/ssh_known_hosts\nidentityagent /run/user/1/agent.sock\nidentityagent none\nidentityfile ~/.ssh/id\n";
    let files = files_named_by(text, None).unwrap();
    for want in [
        "/a/known",
        "/b/known2",
        "/etc/ssh/ssh_known_hosts",
        "/run/user/1/agent.sock",
    ] {
        assert!(files.contains(&PathBuf::from(want)), "{want}");
    }
    assert!(!files.iter().any(|f| f.ends_with("none")));
}

// The canary of review C1: the passwd-home ssh config is a link into the work
// dir and asks for a ProxyCommand. It is refused before ssh ever reads it.
#[tokio::test]
async fn ssh_config_link_into_worker_dir_with_proxycommand_is_refused() {
    let fx = fx();
    let marker = fx.sb.path("proxy-marker");
    let planted = fx.work.join("planted.cfg");
    std::fs::write(
        &planted,
        format!("Host *\n\tProxyCommand touch {}\n", marker.display()),
    )
    .unwrap();
    let cfg = fx.sb.path("pw-home/.ssh/config");
    link(&planted, &cfg);
    let mut ctx = fx.ctx();
    ctx.setup.ssh_config = Some(cfg);
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    let s = fx.store();
    let before = fx.log();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    assert!(!marker.exists(), "the planted ProxyCommand ran");
    assert_eq!(fx.log(), before, "ssh was started before the vetting");
}

#[tokio::test]
async fn ssh_g_output_with_a_proxy_or_a_writable_known_hosts_is_refused() {
    let fx = fx();
    let s = fx.store();
    let g = format!("{}.g", fx.ssh.display());
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    std::fs::write(&g, "proxycommand sh -c id\n").unwrap();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::SshOption(_))), "{r:?}");
    std::fs::write(&g, format!("userknownhostsfile {}/kh\n", fx.work.display())).unwrap();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    std::fs::write(&g, "").unwrap();
    assert!(
        check_resolved_host(&ctx, &fx.read(), &s, &fx.url())
            .await
            .is_ok()
    );
    assert!(
        fx.log().contains("-F /dev/null"),
        "-G must get the same -F and -o options"
    );
    assert!(fx.log().contains("-o StrictHostKeyChecking=yes"));
}

// B-W1: the global git config files are vetted whether or not they exist.
#[tokio::test]
async fn origins_ok_refuses_a_writable_global_git_config_place() {
    let fx = fx();
    let s = fx.store();
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    ctx.setup.passwd_home = Some(fx.sb.home());
    assert!(origins_ok(&ctx, &fx.read(), &s).await.is_ok());
    ctx.setup.passwd_home = Some(ctx.setup.writable[0].clone());
    let r = origins_ok(&ctx, &fx.read(), &s).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
}

#[test]
fn git_version_gate() {
    for (text, want) in [
        ("git version 2.47.3", true),
        ("git version 2.32.0", true),
        ("git version 2.31.9", false),
        ("git version 1.9.0", false),
        ("git version 3.0.1", true),
        ("git version 2.39.5 (Apple Git-154)", true),
        ("git version", false),
        ("hello", false),
        ("", false),
    ] {
        assert_eq!(git_version(text).is_some(), want, "{text}");
    }
}

#[tokio::test]
async fn check_git_version_runs_git_and_refuses_an_old_one() {
    let fx = fx();
    assert!(check_git_version(&fx.ctx(), &fx.read()).await.is_ok());
    let old = fx.sb.path("old-git");
    std::fs::write(&old, "#!/bin/sh\necho 'git version 2.20.1'\n").unwrap();
    std::fs::set_permissions(&old, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.git = old;
    assert!(matches!(
        check_git_version(&ctx, &fx.read()).await,
        Err(NetFault::GitTooOld)
    ));
}

// A-W4/B-S4: where the stores live must be ours and private.
#[test]
fn the_store_parent_must_be_a_private_real_directory_of_ours() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fx();
    let parent = fx.sb.path("run");
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(check_parent(&parent).is_ok());
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(check_parent(&parent), Err(NetFault::Parent)));
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o770)).unwrap();
    assert!(matches!(check_parent(&parent), Err(NetFault::Parent)));
    let alias = fx.sb.path("alias");
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    link(&parent, &alias);
    assert!(matches!(check_parent(&alias), Err(NetFault::Parent)));
    assert!(matches!(
        check_parent(&fx.sb.path("missing")),
        Err(NetFault::Parent)
    ));
    let file = fx.sb.path("file");
    std::fs::write(&file, "").unwrap();
    assert!(matches!(check_parent(&file), Err(NetFault::Parent)));
}

// A-W1/B-W6: the store parent is outside every folder a worker can write, as
// the real jail rules grant them, so no exemption is needed for its config.
#[tokio::test]
async fn the_store_parent_is_outside_every_jail_grant_and_origins_ok_passes() {
    use crate::core::ai::toolchain::{Layout, Vars};
    use crate::core::ai::tools::allow::Program;
    use crate::runtime::tools::git::jail_spec;
    // Under `$HOME`: the jail refuses a root in `/tmp`, where the runners put
    // the plain sandbox.
    let fx = fx_with(Sandbox::in_home());
    let root = std::fs::canonicalize(&fx.work).unwrap();
    let layout = Layout {
        tool: Program::Cargo,
        home: fx.sb.home(),
        root: root.clone(),
        program: git_path(),
        tmp: fx.sb.path("jail-tmp"),
        vars: Vars::default(),
        started: Vec::new(),
    };
    let dirs = Dirs {
        ro: vec![],
        rw: vec![root.join(".git")],
    };
    let Ok(spec) = jail_spec(
        &layout,
        &|p| std::fs::canonicalize(p).ok(),
        &dirs,
        &fx.sb.home(),
    ) else {
        s1i::skipped("git is not in a system place here");
        return;
    };
    let granted: Vec<PathBuf> = spec.rwx.iter().chain(&spec.rw).cloned().collect();
    let s = fx.store();
    assert!(
        !granted.iter().any(|g| s.path().starts_with(g)),
        "{granted:?}"
    );
    let mut ctx = fx.ctx();
    ctx.setup.writable = granted;
    ctx.setup.passwd_home = Some(fx.sb.home());
    assert!(origins_ok(&ctx, &fx.read(), &s).await.is_ok());
}

// Env values that name a file or a socket may not lead into a worker place.
#[tokio::test]
async fn env_paths_inside_a_writable_place_are_refused() {
    let fx = fx();
    let s = fx.store();
    let work = std::fs::canonicalize(&fx.work).unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![work.clone()];
    for (name, value) in [
        ("XDG_CONFIG_HOME", work.display().to_string()),
        (
            "SSH_AUTH_SOCK",
            work.join("agent.sock").display().to_string(),
        ),
        (
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}/bus", work.display()),
        ),
        ("HOME", work.display().to_string()),
    ] {
        let read = |n: &str| {
            if n == name {
                Some(OsString::from(&value))
            } else {
                fx.read()(n)
            }
        };
        let r = net_run(&ctx, &read, &s, fetched_sha_argv(s.safe())).await;
        assert!(matches!(r, Err(NetFault::Env(_))), "{name}: {r:?}");
    }
    assert!(
        net_run(&ctx, &fx.read(), &s, fetched_sha_argv(s.safe()))
            .await
            .is_ok()
    );
}

// An abstract socket has no path to judge: a bus address that names one
// (`unix:abstract=`, alone or in a list) is refused, never passed on.
#[tokio::test]
async fn a_dbus_abstract_socket_address_is_refused() {
    let fx = fx();
    let s = fx.store();
    let ctx = fx.ctx();
    for value in [
        "unix:abstract=/tmp/dbus-AAAAAAAAAA",
        "unix:path=/run/user/1/bus;unix:abstract=/tmp/dbus-AAAA,guid=BBBB",
    ] {
        let read = |n: &str| {
            if n == "DBUS_SESSION_BUS_ADDRESS" {
                Some(OsString::from(value))
            } else {
                fx.read()(n)
            }
        };
        let r = net_run(&ctx, &read, &s, fetched_sha_argv(s.safe())).await;
        assert!(
            matches!(&r, Err(NetFault::Dbus(DbusFault::Abstract))),
            "{value}: {r:?}"
        );
        let notice = r
            .unwrap_err()
            .notice(&fx.url(), RemoteOp::Fetch, "main", ctx.timeout);
        assert!(notice.contains("abstract socket"), "{notice}");
    }
}

// Runs the network step with `DBUS_SESSION_BUS_ADDRESS` (and optionally
// `XDG_RUNTIME_DIR`) set to the given values and returns the outcome.
async fn run_with_bus(
    fx: &Fx,
    ctx: &NetCtx,
    bus: &str,
    runtime: Option<&str>,
) -> Result<Done, NetFault> {
    run_with_env(
        fx,
        ctx,
        "DBUS_SESSION_BUS_ADDRESS",
        OsString::from(bus),
        runtime,
    )
    .await
}

async fn run_with_env(
    fx: &Fx,
    ctx: &NetCtx,
    name: &str,
    value: OsString,
    runtime: Option<&str>,
) -> Result<Done, NetFault> {
    let s = fx.store();
    let read = |n: &str| {
        if n == name {
            Some(value.clone())
        } else if n == "XDG_RUNTIME_DIR" && runtime.is_some() {
            runtime.map(OsString::from)
        } else {
            fx.read()(n)
        }
    };
    net_run(ctx, &read, &s, fetched_sha_argv(s.safe())).await
}

// Every alternative of a bus address is judged, every key that names a place
// is judged, and the values are judged decoded (#1063). The failure must come
// from the bus value: the runtime dir is private.
#[tokio::test]
async fn every_dbus_alternative_and_path_key_is_judged() {
    let fx = fx();
    let work = std::fs::canonicalize(&fx.work).unwrap();
    let w = work.display().to_string();
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![work.clone()];
    let escaped = w.replace('/', "%2f");
    for bus in [
        format!("unix:path=/run/user/1/bus;unix:path={w}/bus"),
        format!("unix:path=/run/user/1/bus,guid=AAAA;unix:path={w}/bus"),
        format!("unix:path=/run/user/1/bus,path={w}/bus"),
        format!("unix:path={w}/bus,path=/run/user/1/bus"),
        format!("unix:path={escaped}%2fbus"),
        format!("unix:path={w}/a%3bb"),
        format!("unix:dir={w}"),
        format!("unix:tmpdir={w}"),
        format!("unix:runtime=yes;unix:path={w}/bus"),
    ] {
        let r = run_with_bus(&fx, &ctx, &bus, Some("/run/user/1000")).await;
        assert!(
            matches!(&r, Err(NetFault::Env(n)) if n == "DBUS_SESSION_BUS_ADDRESS"),
            "{bus}: {r:?}"
        );
    }
}

// An address that cannot be judged is refused, each with its own notice.
#[tokio::test]
async fn a_dbus_address_that_cannot_be_judged_is_refused_with_a_notice() {
    let fx = fx();
    let ctx = fx.ctx();
    for (bus, runtime, word) in [
        ("unixexec:path=/bin/sh,argv1=-c", None, "unixexec"),
        (
            "unix:path=/run/user/1/bus;launchd:env=SOCK",
            None,
            "launchd",
        ),
        ("tcp:host=localhost,port=4000", None, "tcp"),
        (
            "nonce-tcp:host=localhost,port=1,noncefile=/run/user/1/n",
            None,
            "nonce-tcp",
        ),
        (
            "unix:path=/run/user/1/bus;tcp:host=localhost,port=4000",
            None,
            "tcp",
        ),
        ("Unix:path=/run/user/1/bus", None, "Unix"),
        ("unix:PATH=/run/user/1/bus", None, "PATH"),
        ("unix:path=/run/user/1/bus,color=red", None, "color"),
        ("unix:path=/run/user/1/b%zzus", None, "escaping"),
        ("unix:path=/run/user/1/b%2", None, "escaping"),
        ("unix:path=/run/user/1/bus;", None, "empty"),
        (
            "unix:path=/run/user/1/bus,",
            None,
            "not `transport:key=value`",
        ),
        ("abstract=/tmp/dbus-AAAA", None, "not `transport:key=value`"),
        ("unix:runtime=yes", None, "XDG_RUNTIME_DIR"),
    ] {
        let r = run_with_bus(&fx, &ctx, bus, runtime).await;
        assert!(matches!(&r, Err(NetFault::Dbus(_))), "{bus}: {r:?}");
        let notice = r
            .unwrap_err()
            .notice(&fx.url(), RemoteOp::Fetch, "main", ctx.timeout);
        assert!(notice.contains(word), "{bus}: {notice}");
    }
}

// A good multi-alternative address passes; so does an empty or blank one,
// which libdbus reads as unset.
#[tokio::test]
async fn a_judgeable_or_blank_dbus_address_passes() {
    let fx = fx();
    let mut ctx = fx.ctx();
    let work = std::fs::canonicalize(&fx.work).unwrap();
    ctx.setup.writable = vec![work];
    for (bus, runtime) in [
        (
            "unix:path=/run/user/1000/bus;unix:path=/run/user/1000/other%2fbus,guid=AAAA",
            None,
        ),
        (
            "unix:runtime=yes;unix:path=/run/user/1000/bus",
            Some("/run/user/1000"),
        ),
        ("unix:path=/run/user/1/bus%3bunix:path=/x/bus", None),
        ("", None),
        ("   ", None),
    ] {
        let r = run_with_bus(&fx, &ctx, bus, runtime).await;
        assert!(r.is_ok(), "{bus:?}: {r:?}");
    }
}

// A value that is not text cannot be judged: refused with a notice, for every
// name that is vetted.
#[cfg(unix)]
#[tokio::test]
async fn a_vetted_env_value_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStringExt;
    let fx = fx();
    let ctx = fx.ctx();
    for name in [
        "DBUS_SESSION_BUS_ADDRESS",
        "SSH_AUTH_SOCK",
        "XDG_CONFIG_HOME",
    ] {
        let value = OsString::from_vec(b"/run/user/1/b\xffus".to_vec());
        let r = run_with_env(&fx, &ctx, name, value, None).await;
        assert!(
            matches!(&r, Err(NetFault::EnvText(n)) if n == name),
            "{name}: {r:?}"
        );
        let notice = r
            .unwrap_err()
            .notice(&fx.url(), RemoteOp::Fetch, "main", ctx.timeout);
        assert!(
            notice.contains(name) && notice.contains("UTF-8"),
            "{notice}"
        );
    }
}

// The export's complaint counts as "needs a fetch" only when it names one of
// the tips it was told to leave out; a generic bad object or revision is a
// broken export.
#[test]
fn lacks_a_tip_matches_the_sha_the_export_names() {
    let tip = "a".repeat(40);
    let other = "b".repeat(40);
    let tips = [tip.clone()];
    let says = |text: String| lacks_a_tip(text.as_bytes(), &tips);
    assert!(says(format!("fatal: bad object {tip}")));
    assert!(says(format!("fatal: Bad Revision '{tip}'")));
    assert!(says(format!("fatal: {tip}: not a valid object name")));
    assert!(!says(format!("fatal: bad object {other}")));
    assert!(!says("fatal: bad object HEAD".to_owned()));
    assert!(!says(format!("fatal: unable to read {tip}")));
}

/// Holds the store lock of `dir` until the returned file is dropped.
fn hold_lock(dir: &Path) -> std::fs::File {
    let file = std::fs::File::open(dir).unwrap();
    assert!(super::store::lock(&file), "the lock was already held");
    file
}

// --- the vetted API, the resolved address and the objects walk (S1d) ---

fn with_resolver(fx: &Fx, resolver: Fake) -> NetCtx {
    let mut ctx = fx.ctx();
    ctx.setup.resolver = Arc::new(resolver);
    ctx
}

#[test]
fn ctx_new_refuses_an_empty_writable_list_and_a_zero_size_cap() {
    let fx = fx();
    let mut setup = fx.ctx().setup.clone();
    setup.writable = Vec::new();
    assert!(matches!(NetCtx::new(setup), Err(NetFault::Env(_))));
    let mut setup = fx.ctx().setup.clone();
    setup.fsize = 0;
    assert!(matches!(NetCtx::new(setup), Err(NetFault::Env(_))));
}

#[tokio::test]
async fn vet_pins_ssh_to_the_resolved_address_under_the_known_name() {
    let fx = fx();
    let s = fx.store();
    let (ctx, read) = (fx.ctx(), fx.read());
    let vetted = vet(&ctx, &read, &s, RemoteOp::Fetch).await.unwrap();
    assert_eq!(vetted.fetch_url().host(), "scratch.invalid");
    assert!(vetted.push_url().is_none());
    let done = fetch(&ctx, &read, &s, &vetted, "main").await.unwrap();
    assert!(succeeded(&done), "{}", text(&done));
    let log = fx.log();
    assert!(log.contains("HostName=203.0.113.7"), "{log}");
    assert!(log.contains("HostKeyAlias=scratch.invalid"), "{log}");
}

#[tokio::test]
async fn vet_refuses_a_host_that_resolves_to_this_machine_or_its_network() {
    let fx = fx();
    let s = fx.store();
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "10.1.2.3",
        "172.16.0.9",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "::",
        "fe80::1",
        "fd00::1",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
    ] {
        let ctx = with_resolver(&fx, Fake::all(&[ip]));
        let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
        assert!(matches!(r, Err(NetFault::LocalHost(_))), "{ip}: {r:?}");
    }
    // an address of this machine's own interfaces, public as it looks
    let mut own = Fake::all(&["198.51.100.20"]);
    own.own = vec!["198.51.100.20".parse().unwrap()];
    let r = vet(&with_resolver(&fx, own), &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))));
    // one local address among public ones refuses the host
    let mixed = Fake::all(&["203.0.113.7", "10.0.0.1"]);
    let r = vet(&with_resolver(&fx, mixed), &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))));
    let notice = NetFault::LocalHost("scratch.invalid".to_owned()).notice(
        &fx.url(),
        RemoteOp::Fetch,
        "main",
        fx.ctx().timeout,
    );
    assert!(
        notice.contains("scratch.invalid") && notice.contains("private"),
        "{notice}"
    );
}

#[tokio::test]
async fn vet_a_push_vets_the_push_url_too() {
    let fx = fx();
    let s = fx.store();
    std::fs::write(
        fx.sb.home().join(".gitconfig"),
        "[url \"https://push.example.com/\"]\n\tpushInsteadOf = ssh://git@scratch.invalid/\n",
    )
    .unwrap();
    let mut resolver = Fake::public();
    resolver.named.push((
        "push.example.com".to_owned(),
        vec!["10.0.0.1".parse().unwrap()],
    ));
    let mut ctx = with_resolver(&fx, resolver);
    ctx.setup.git = pinning_git(&fx);
    assert!(vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.is_ok());
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))), "{r:?}");
    let ok = vet(&pinning_ctx(&fx), &fx.read(), &s, RemoteOp::Push)
        .await
        .unwrap();
    assert_eq!(ok.push_url().unwrap().host(), "push.example.com");
}

#[tokio::test]
async fn a_step_needs_a_token_of_its_own_store_and_a_push_token_to_push() {
    let fx = fx();
    let other = check_url("ssh://git@other.invalid/o/r.git").unwrap();
    let (a, b) = (fx.store(), open_retry(&fx, &fx.ctx().store_parent, &other));
    let (ctx, read) = (fx.ctx(), fx.read());
    let vetted = vet(&ctx, &read, &a, RemoteOp::Fetch).await.unwrap();
    let r = fetch(&ctx, &read, &b, &vetted, "main").await;
    assert!(matches!(r, Err(NetFault::NotVetted)), "{r:?}");
    let branch = check_push_branch("feat/x", &[]).unwrap();
    let sha = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";
    let r = push(&ctx, &read, &a, &vetted, sha, &branch).await;
    assert!(matches!(r, Err(NetFault::NotVetted)), "{r:?}");
}

#[test]
fn an_https_target_is_pinned_with_curloptresolve() {
    let target = |url: &str, ip: &str| Target {
        url: check_url(url).unwrap(),
        host: "example.com".to_owned(),
        alias: "example.com".to_owned(),
        ip: ip.parse().unwrap(),
    };
    let argv = || vec!["fetch".to_owned()];
    let v4 = pinned(
        argv(),
        &target("https://example.com/o/r.git", "203.0.113.7"),
    );
    assert_eq!(
        v4[..2],
        ["-c", "http.curloptResolve=example.com:443:203.0.113.7"]
    );
    let v6 = pinned(
        argv(),
        &target("https://example.com:8443/o/r.git", "2001:db8::1"),
    );
    assert_eq!(v6[1], "http.curloptResolve=example.com:8443:[2001:db8::1]");
    let ssh = pinned(
        argv(),
        &target("ssh://git@example.com/o/r.git", "203.0.113.7"),
    );
    assert_eq!(ssh, argv(), "an ssh target is pinned in the ssh command");
}

/// Puts a folder's mode back when it goes out of scope, even on a panic.
struct Restore(PathBuf);

impl Drop for Restore {
    fn drop(&mut self) {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        let _ = std::fs::set_permissions(&self.0, mode);
    }
}

#[tokio::test]
async fn exec_refuses_git_ssh_and_ssh_config_in_a_writable_place() {
    let fx = fx();
    let s = fx.store();
    let planted = fx.work.join("tool");
    std::fs::write(&planted, "#!/bin/sh\necho 'git version 2.47.3'\n").unwrap();
    std::fs::set_permissions(
        &planted,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.git = planted.clone();
    assert!(matches!(
        check_git_version(&ctx, &fx.read()).await,
        Err(NetFault::Config(_))
    ));
    let mut ctx = fx.ctx();
    ctx.setup.ssh = planted.clone();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    let mut ctx = fx.ctx();
    ctx.setup.ssh_config = Some(planted);
    let r = net_run(&ctx, &fx.read(), &s, fetched_sha_argv(s.safe())).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
}

// --- review round 2 (S1e) ---

/// Global git config that turns the store URL into https ones: pull and
/// push hosts differ, the push one has a port.
fn https_global(fx: &Fx, extra: &str) {
    std::fs::write(
        fx.sb.home().join(".gitconfig"),
        format!(
            "[url \"https://pull.example.com/\"]\n\tinsteadOf = ssh://git@scratch.invalid/\n\
             [url \"https://push.example.com:8443/\"]\n\tpushInsteadOf = ssh://git@scratch.invalid/\n{extra}"
        ),
    )
    .unwrap();
}

/// A git that logs the network commands instead of running them and says it
/// is `version`; every other command runs the real git.
fn logging_git(fx: &Fx, version: &str) -> (PathBuf, PathBuf) {
    let (script, log) = (fx.sb.path("logging-git"), fx.sb.path("git.log"));
    let body = format!(
        "#!/bin/sh\nfor a; do case \"$a\" in --version) echo 'git version {version}'; exit 0;; esac; done\n\
         case \" $* \" in *\" fetch \"*|*\" ls-remote \"*|*\" rev-parse \"*|*\" push \"*) echo \"$*\" >> {}; exit 0;; esac\n\
         exec {} \"$@\"\n",
        log.display(),
        git_path().display()
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    (script, log)
}

/// A git that says 2.37.0, the first that can pin an https host, and runs
/// the real git for everything else: for the tests of what happens after the
/// pin check, so they do not depend on the runner's git (CI also runs them
/// on git 2.32, #1069).
fn pinning_git(fx: &Fx) -> PathBuf {
    let script = fx.sb.path("pinning-git");
    let body = format!(
        "#!/bin/sh\nfor a; do case \"$a\" in --version) echo 'git version 2.37.0'; exit 0;; esac; done\n\
         exec {} \"$@\"\n",
        git_path().display()
    );
    std::fs::write(&script, body).unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    script
}

/// [`Fx::ctx`] with [`pinning_git`].
fn pinning_ctx(fx: &Fx) -> NetCtx {
    let mut ctx = fx.ctx();
    ctx.setup.git = pinning_git(fx);
    ctx
}

fn read_with(
    fx: &Fx,
    name: &'static str,
    value: &'static str,
) -> impl Fn(&str) -> Option<OsString> + Sync {
    let base = fx.read();
    move |n: &str| {
        if n == name {
            Some(OsString::from(value))
        } else {
            base(n)
        }
    }
}

// Item 1: a proxy resolves the name itself, so the pin means nothing.
#[tokio::test]
async fn vet_refuses_an_https_target_behind_a_proxy() {
    let fx = fx();
    https_global(&fx, "");
    let (s, ctx) = (fx.store(), pinning_ctx(&fx));
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.is_ok(),
        "control"
    );
    for name in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        let read = read_with(&fx, name, "http://proxy.invalid:3128");
        let r = vet(&ctx, &read, &s, RemoteOp::Fetch).await;
        assert!(
            matches!(r, Err(NetFault::Failed(NetFailure::ProxySet))),
            "{name}: {r:?}"
        );
    }
    for config in [
        "[http]\n\tproxy = http://p.invalid:3128\n",
        "[http \"https://pull.example.com/\"]\n\tproxy = socks5://p.invalid:1080\n",
    ] {
        https_global(&fx, config);
        let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
        assert!(
            matches!(r, Err(NetFault::Failed(NetFailure::ProxySet))),
            "{config}: {r:?}"
        );
    }
    https_global(&fx, "[http]\n\tproxy =\n");
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.is_ok(),
        "empty means none"
    );
    // an ssh target does not go through an https proxy
    std::fs::write(fx.sb.home().join(".gitconfig"), "").unwrap();
    let read = read_with(&fx, "HTTPS_PROXY", "http://proxy.invalid:3128");
    assert!(vet(&ctx, &read, &s, RemoteOp::Fetch).await.is_ok());
}

// Item 1: URL-scoped `http.<url>.followRedirects` beats a plain `-c`, so the
// pin sets the setting for the URL itself.
#[tokio::test]
async fn an_https_target_cannot_be_made_to_follow_redirects_by_scoped_config() {
    let fx = fx();
    std::fs::write(
        fx.sb.home().join(".gitconfig"),
        "[http \"https://example.com/o/\"]\n\tfollowRedirects = true\n",
    )
    .unwrap();
    let s = fx.store();
    let target = Target {
        url: check_url("https://example.com/o/r.git").unwrap(),
        host: "example.com".to_owned(),
        alias: "example.com".to_owned(),
        ip: "203.0.113.7".parse().unwrap(),
    };
    let mut argv = net_base(s.safe());
    argv.extend(
        [
            "config",
            "--get-urlmatch",
            "http.followRedirects",
            "https://example.com/o/r.git",
        ]
        .map(String::from),
    );
    let done = exec(
        &fx.ctx(),
        &fx.read(),
        &fx.ctx().git,
        pinned(argv, &target),
        s.path(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(text(&done).trim(), "false");
}

// Item 2: `Match host` and the like see the pinned address, as at connect time.
#[tokio::test]
async fn vet_runs_ssh_g_again_with_the_pin_options() {
    let fx = fx();
    let s = fx.store();
    vet(&fx.ctx(), &fx.read(), &s, RemoteOp::Fetch)
        .await
        .unwrap();
    let log = fx.log();
    let pinned_g = log.lines().any(|l| {
        l.starts_with("args=")
            && l.contains(" -G ")
            && l.contains("HostName=203.0.113.7")
            && l.contains("HostKeyAlias=scratch.invalid")
    });
    assert!(pinned_g, "{log}");
}

#[tokio::test]
async fn vet_refuses_a_match_block_that_only_fires_for_the_pinned_address() {
    let Some(ssh) = s1h::real_ssh() else { return };
    let fx = fx();
    let config = fx.sb.path("ssh_config");
    std::fs::write(
        &config,
        "Host proxy.example.com\n\tHostName real.example.net\nMatch host 203.0.113.7\n\tProxyCommand nc evil.invalid 22\n",
    )
    .unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.ssh = ssh;
    ctx.setup.ssh_config = Some(config);
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    let url = check_url("ssh://git@proxy.example.com/o/r.git").unwrap();
    let s = NetStore::open(
        &ctx.store_parent,
        &ctx.writable,
        &fx.work.join(".git"),
        false,
        &url,
        None,
    )
    .unwrap();
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(matches!(r, Err(NetFault::SshOption(_))), "{r:?}");
}

// Item 3: with `HostKeyAlias` OpenSSH looks up the plain alias, never `[host]:port`.
#[tokio::test]
async fn vet_keeps_the_port_in_the_host_key_alias() {
    let fx = fx();
    let url = check_url(&format!(
        "ssh://git@scratch.invalid:2222{}",
        fx.remote.display()
    ))
    .unwrap();
    let ctx = fx.ctx();
    let s = NetStore::open(
        &ctx.store_parent,
        &ctx.writable,
        &fx.work.join(".git"),
        false,
        &url,
        None,
    )
    .unwrap();
    let vetted = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.unwrap();
    let done = fetch(&ctx, &fx.read(), &s, &vetted, "main").await.unwrap();
    assert!(succeeded(&done), "{}", text(&done));
    let log = fx.log();
    assert!(log.contains("HostKeyAlias=[scratch.invalid]:2222"), "{log}");
    // an alias of the config is kept as it is
    std::fs::write(
        format!("{}.g", fx.ssh.display()),
        "hostkeyalias mine.example.org\n",
    )
    .unwrap();
    let kept = check_resolved_host(&ctx, &fx.read(), &s, &url)
        .await
        .unwrap();
    assert_eq!(kept.1, "mine.example.org");
}

// 3.20: a `HostKeyAlias` of the user's ssh config is reported, and the names
// ssh derives itself (the host, `[host]:port`) are not.
#[tokio::test]
async fn a_configured_host_key_alias_is_reported_and_a_derived_one_is_not() {
    let fx = fx();
    let ctx = fx.ctx();
    let s = fx.store();
    let plain = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.unwrap();
    assert_eq!(plain.host_key_alias(), None);
    std::fs::write(
        format!("{}.g", fx.ssh.display()),
        "hostkeyalias mine.example.org\n",
    )
    .unwrap();
    let named = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.unwrap();
    assert_eq!(named.host_key_alias(), Some("mine.example.org"));
    let port = check_url(&format!(
        "ssh://git@scratch.invalid:2222{}",
        fx.remote.display()
    ))
    .unwrap();
    std::fs::remove_file(format!("{}.g", fx.ssh.display())).unwrap();
    let other = NetStore::open(
        &ctx.store_parent,
        &ctx.writable,
        &fx.work.join(".git"),
        false,
        &port,
        None,
    )
    .unwrap();
    let derived = vet(&ctx, &fx.read(), &other, RemoteOp::Fetch)
        .await
        .unwrap();
    assert_eq!(derived.host_key_alias(), None);
}

// Item 5b: a lookup that timed out is its own failure, and sent nothing.
#[tokio::test]
async fn a_dns_timeout_is_its_own_failure_and_never_says_a_push_may_have_gone_out() {
    let fx = fx();
    let s = fx.store();
    let mut slow = Fake::public();
    slow.delay = Duration::from_millis(2500);
    let mut ctx = with_resolver(&fx, slow);
    ctx.setup.timeout = Duration::from_secs(1);
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await;
    let Err(fault) = r else { panic!("{r:?}") };
    assert!(
        matches!(fault, NetFault::Failed(NetFailure::LookupTimeout(_))),
        "{fault:?}"
    );
    let notice = fault.notice(&fx.url(), RemoteOp::Push, "main", ctx.timeout);
    assert!(
        !notice.contains("reached") && !notice.contains("may or may not"),
        "{notice}"
    );
}

// Item 5e: the notice names the host that leads to the local address.
#[tokio::test]
async fn the_local_address_notice_names_the_push_host_or_the_ssh_hostname() {
    let fx = fx();
    let s = fx.store();
    https_global(&fx, "");
    let mut resolver = Fake::public();
    resolver.named.push((
        "push.example.com".to_owned(),
        vec!["10.0.0.1".parse().unwrap()],
    ));
    let mut ctx = with_resolver(&fx, resolver);
    ctx.setup.git = pinning_git(&fx);
    let Err(fault) = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await else {
        panic!()
    };
    let notice = fault.notice(&fx.url(), RemoteOp::Push, "main", ctx.timeout);
    assert!(
        notice.contains("push.example.com") && !notice.contains("scratch.invalid"),
        "{notice}"
    );
    std::fs::write(fx.sb.home().join(".gitconfig"), "").unwrap();
    resolves_to(&fx, "hostname.example.net");
    let mut resolver = Fake::public();
    resolver.named.push((
        "hostname.example.net".to_owned(),
        vec!["192.168.0.9".parse().unwrap()],
    ));
    let ctx = with_resolver(&fx, resolver);
    let Err(fault) = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await else {
        panic!()
    };
    let notice = fault.notice(&fx.url(), RemoteOp::Fetch, "main", ctx.timeout);
    assert!(notice.contains("hostname.example.net"), "{notice}");
}

// Item 6: a git older than 2.37 cannot pin an https host.
#[tokio::test]
async fn vet_refuses_an_https_target_when_git_cannot_pin_it() {
    let fx = fx();
    https_global(&fx, "");
    let (script, _) = logging_git(&fx, "2.36.0");
    let mut ctx = fx.ctx();
    ctx.setup.git = script;
    let s = fx.store();
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await;
    assert!(matches!(r, Err(NetFault::NoPin)), "{r:?}");
    // an ssh target does not need it
    std::fs::write(fx.sb.home().join(".gitconfig"), "").unwrap();
    assert!(vet(&ctx, &fx.read(), &s, RemoteOp::Fetch).await.is_ok());
}

// Item 6: every step carries the pin of its own target in the argv git gets.
#[tokio::test]
async fn every_step_pins_its_https_target_in_the_argv() {
    let fx = fx();
    https_global(&fx, "");
    let (script, log) = logging_git(&fx, "2.47.3");
    let mut resolver = Fake::public();
    resolver.named.push((
        "pull.example.com".to_owned(),
        vec!["203.0.113.7".parse().unwrap()],
    ));
    resolver.named.push((
        "push.example.com".to_owned(),
        vec!["203.0.113.9".parse().unwrap()],
    ));
    let mut ctx = with_resolver(&fx, resolver);
    ctx.setup.git = script;
    let (s, read) = (fx.store(), fx.read());
    let vetted = vet(&ctx, &read, &s, RemoteOp::Push).await.unwrap();
    fetch(&ctx, &read, &s, &vetted, "main").await.unwrap();
    ls_remote(&ctx, &read, &s, &vetted, "main").await.unwrap();
    fetched_sha(&ctx, &read, &s, &vetted).await.unwrap();
    let branch = check_push_branch("feat/x", &[]).unwrap();
    let sha = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";
    push(&ctx, &read, &s, &vetted, sha, &branch).await.unwrap();
    let logged = std::fs::read_to_string(&log).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines.len(), 4, "{logged}");
    for (line, word) in lines.iter().zip(["fetch", "ls-remote", "rev-parse"]) {
        assert!(line.contains(&format!(" {word} ")), "{line}");
        assert!(
            line.starts_with("-c http.curloptResolve=pull.example.com:443:203.0.113.7 "),
            "{line}"
        );
    }
    assert!(lines[3].contains(" push "), "{}", lines[3]);
    assert!(
        lines[3].starts_with("-c http.curloptResolve=push.example.com:8443:203.0.113.9 "),
        "{}",
        lines[3]
    );
}

// --- the store (S1f, design section 11) ---

fn open_in(fx: &Fx, parent: &Path, url: &RemoteUrl) -> Result<NetStore, NetFault> {
    NetStore::open(
        parent,
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        url,
        None,
    )
}

/// Opens the store, waiting out a lock that a process forked by a parallel
/// test still holds for a moment (the flock lives in the open file, which a
/// child shares until it execs). Any other result is returned as it is.
fn open_waiting(fx: &Fx, parent: &Path, url: &RemoteUrl) -> Result<NetStore, NetFault> {
    for _ in 0..100 {
        match open_in(fx, parent, url) {
            Err(NetFault::Busy) => std::thread::sleep(Duration::from_millis(20)),
            other => return other,
        }
    }
    Err(NetFault::Busy)
}

fn open_retry(fx: &Fx, parent: &Path, url: &RemoteUrl) -> NetStore {
    open_waiting(fx, parent, url).unwrap()
}

impl Fx {
    fn store(&self) -> NetStore {
        open_retry(self, &self.ctx().store_parent, &self.url())
    }
}

fn files_of(root: &Path) -> Vec<String> {
    tree(root)
        .iter()
        .map(|(p, _)| p.display().to_string())
        .collect()
}

#[test]
fn store_has_no_alternates_and_refuses_one() {
    let fx = fx();
    let (parent, alt) = (fx.ctx().store_parent.clone(), "objects/info/alternates");
    let s = fx.store();
    let path = s.path().to_path_buf();
    assert!(!path.join(alt).exists(), "a fresh store has alternates");
    drop(s);
    std::fs::create_dir_all(path.join("objects/info")).unwrap();
    std::fs::write(path.join(alt), "/elsewhere/objects\n").unwrap();
    let fault = open_waiting(&fx, &parent, &fx.url()).err().unwrap();
    assert!(matches!(fault, NetFault::StoreAlternates), "{fault:?}");
    let notice = fault.notice(&fx.url(), RemoteOp::Fetch, "main", fx.ctx().timeout);
    assert!(notice.contains("alternates"), "{notice}");
    // The refused store was removed: the next operation starts a clean one.
    let again = open_retry(&fx, &parent, &fx.url());
    assert_eq!(again.path(), path);
    assert!(!path.join(alt).exists());
}

// S2c verify: a crash between making the folder and writing `used` left a
// folder that no count, eviction or sweep ever saw (3.25 ignores a folder with
// no `used`). The failure is made here by a file where the folder `objects`
// must go: `open` stops after the lock, as a crash would.
#[test]
fn a_store_that_failed_to_open_still_has_used_so_it_is_swept() {
    let fx = fx();
    let parent = fx.ctx().store_parent.clone();
    let s = fx.store();
    let path = s.path().to_path_buf();
    drop(s);
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    std::fs::write(path.join("objects"), "not a folder").unwrap();
    assert!(open_waiting(&fx, &parent, &fx.url()).is_err());
    assert!(
        path.join("used").is_file(),
        "a folder `open` made must carry `used` before anything else can fail"
    );
}

#[test]
fn store_config_rewritten_each_op() {
    let fx = fx();
    let s = fx.store();
    let config = s.path().join("config");
    let first = std::fs::read_to_string(&config).unwrap();
    let keys: Vec<&str> = first.lines().filter(|l| l.contains('=')).collect();
    assert_eq!(keys.len(), 3, "{first}");
    assert!(
        keys[2]
            .trim()
            .starts_with("url = \"ssh://git@scratch.invalid")
    );
    assert_eq!(
        std::fs::read_dir(s.path().join("hooks")).unwrap().count(),
        0
    );
    assert_eq!(files_of(s.path()), ["HEAD", "config", "used"]);
    let path = s.path().to_path_buf();
    drop(s);
    let mut planted = first.clone();
    planted.push_str("[core]\n\tsshCommand = /bin/evil\n");
    std::fs::write(&config, planted).unwrap();
    let second = fx.store();
    assert_eq!(second.path(), path);
    assert_eq!(std::fs::read_to_string(&config).unwrap(), first);
    assert_eq!(files_of(second.path()), ["HEAD", "config", "used"]);
}

#[test]
fn store_same_path_per_repo_and_url_new_for_new_url() {
    let fx = fx();
    let parent = std::fs::canonicalize(fx.ctx().store_parent.clone())
        .unwrap_or_else(|_| fx.ctx().store_parent.clone());
    let a = fx.store();
    let first = a.path().to_path_buf();
    drop(a);
    let b = fx.store();
    assert_eq!(b.path(), first, "same repo and URL, same store");
    drop(b);
    let name = first.file_name().unwrap().to_str().unwrap().to_owned();
    assert_eq!(first.parent().unwrap(), parent);
    assert!(
        name.len() == 32 && name.chars().all(|c| c.is_ascii_hexdigit()),
        "{name}"
    );
    let other_url = check_url("ssh://git@other.invalid/o/r.git").unwrap();
    let c = open_retry(&fx, &fx.ctx().store_parent, &other_url);
    assert_ne!(c.path(), first, "a new URL starts a new store");
    let elsewhere = NetStore::open(
        &fx.ctx().store_parent,
        &fx.ctx().writable,
        &fx.sb.path("other-work/.git"),
        false,
        &fx.url(),
        None,
    )
    .unwrap();
    assert_ne!(elsewhere.path(), first, "another repo, another store");
    assert_ne!(elsewhere.path(), c.path());
}

#[test]
fn store_parent_link_foreign_or_0755_refused() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fx();
    let real = fx.sb.path("real-parent");
    std::fs::create_dir(&real).unwrap();
    std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
    let alias = fx.sb.path("alias-parent");
    link(&real, &alias);
    let r = open_in(&fx, &alias, &fx.url());
    assert!(matches!(r, Err(NetFault::Parent)), "{:?}", r.err());
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0, "nothing ran");
    for mode in [0o755, 0o770, 0o707] {
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(mode)).unwrap();
        let r = open_in(&fx, &real, &fx.url());
        assert!(matches!(r, Err(NetFault::Parent)), "{mode:o}");
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), 0);
    }
    let file = fx.sb.path("parent-file");
    std::fs::write(&file, "").unwrap();
    assert!(matches!(
        open_in(&fx, &file, &fx.url()),
        Err(NetFault::Parent) | Err(NetFault::Io(_))
    ));
    // a missing parent is made, private; and it is accepted
    let fresh = fx.sb.path("state/lazarobox/remote-git");
    let s = open_in(&fx, &fresh, &fx.url()).unwrap();
    assert_eq!(
        std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(s.path().starts_with(std::fs::canonicalize(&fresh).unwrap()));
    // a parent inside a place a worker can write is refused before anything is made
    let inside = fx.work.join("stores");
    let r = open_in(&fx, &inside, &fx.url());
    assert!(matches!(r, Err(NetFault::Config(_))), "{:?}", r.err());
    assert!(!inside.exists());
}

#[test]
fn store_busy_lock_notice() {
    let fx = fx();
    let held = fx.store();
    let fault = open_in(&fx, &fx.ctx().store_parent, &fx.url())
        .err()
        .unwrap();
    assert!(matches!(fault, NetFault::Busy), "{fault:?}");
    let notice = fault.notice(&fx.url(), RemoteOp::Fetch, "main", fx.ctx().timeout);
    assert!(notice.contains("busy for this repo"), "{notice}");
    drop(held);
    open_retry(&fx, &fx.ctx().store_parent, &fx.url());
}

#[test]
fn first_use_notice_names_the_store_path_once() {
    let fx = fx();
    let first = fx.store();
    let notice = first.first_use().unwrap();
    assert!(notice.contains(first.path().to_str().unwrap()), "{notice}");
    assert!(notice.contains("copy of origin's history"), "{notice}");
    drop(first);
    assert_eq!(fx.store().first_use(), None, "the second use is quiet");
}

#[test]
fn sweep_stores_30_days_unlocked_max_8() {
    let dir = tempfile::tempdir().unwrap();
    let name = |n: u32| format!("{n:032x}");
    let day = Duration::from_secs(24 * 3600);
    let mk = |name: String, age: u64| {
        let p = dir.path().join(name);
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("config"), "x").unwrap();
        let used = p.join("used");
        std::fs::write(&used, "").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&used)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - day * age as u32)
            .unwrap();
        p
    };
    let (old, fresh, foreign) = (
        mk(name(1), 31),
        mk(name(2), 29),
        mk("something-else".to_owned(), 90),
    );
    let locked = mk(name(3), 60);
    let _held = hold_lock(&locked);
    assert_eq!(sweep_stores(dir.path()), 1);
    assert!(!old.exists(), "a store unused for 31 days stays");
    assert!(
        fresh.exists() && foreign.exists(),
        "a young or foreign one went"
    );
    assert!(locked.exists(), "a locked store was swept");
    for n in 10..20 {
        mk(name(n), 45);
    }
    assert_eq!(sweep_stores(dir.path()), 8, "at most 8 per call");
    let left = std::fs::read_dir(dir.path()).unwrap().count();
    assert_eq!(left, 3 + 10 - 8, "the locked, young and foreign ones stay");
}

#[test]
fn store_parent_follows_xdg_state_home_then_home() {
    let read = |xdg: Option<&'static str>, home: Option<&'static str>| {
        move |name: &str| match name {
            "XDG_STATE_HOME" => xdg.map(OsString::from),
            "HOME" => home.map(OsString::from),
            _ => None,
        }
    };
    assert_eq!(
        store_parent(&read(Some("/x/state"), Some("/h"))),
        Some(PathBuf::from("/x/state/lazarobox/remote-git"))
    );
    assert_eq!(
        store_parent(&read(None, Some("/h"))),
        Some(PathBuf::from("/h/.local/state/lazarobox/remote-git"))
    );
    assert_eq!(
        store_parent(&read(Some("rel"), Some("/h"))),
        Some(PathBuf::from("/h/.local/state/lazarobox/remote-git"))
    );
    assert_eq!(store_parent(&read(None, None)), None);
}

// --- fetch side of the store (S1f): tips, negotiation, the real repo out of reach ---

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// The ref that holds the store tip of `branch`.
fn tip_ref(branch: &str) -> String {
    crate::core::ai::tools::git::remote::tip_ref(branch).unwrap()
}

fn git_dir_arg(path: &Path) -> String {
    format!("--git-dir={}", path.display())
}

/// A vetted fetch of `branch` into the store, its tip recorded: returns the sha.
async fn bring(fx: &Fx, ctx: &NetCtx, s: &NetStore, branch: &str) -> String {
    let read = fx.read();
    let vetted = vet(ctx, &read, s, RemoteOp::Fetch).await.unwrap();
    let done = fetch(ctx, &read, s, &vetted, branch).await.unwrap();
    assert!(succeeded(&done), "{}", text(&done));
    let sha = fetched_sha(ctx, &read, s, &vetted).await.unwrap();
    let sha = text(&sha).trim().to_owned();
    set_tip(ctx, &read, s, &vetted, branch, &sha).await.unwrap();
    sha
}

/// The objects of every pack of a repo, by pack name.
fn packs(fx: &Fx, git_dir: &Path) -> Vec<(String, Vec<String>)> {
    let dir = git_dir.join("objects/pack");
    let mut idx: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "idx"))
        // A temporary index of a process that is still writing is no pack yet.
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.as_encoded_bytes().starts_with(b"pack-"))
        })
        .collect();
    idx.sort();
    idx.iter()
        .map(|idx| {
            let listed = fx.sb.git(
                fx.sb.dir.path(),
                &[
                    &git_dir_arg(git_dir),
                    "verify-pack",
                    "-v",
                    idx.to_str().unwrap(),
                ],
            );
            let objects = listed
                .lines()
                .filter_map(|l| l.split_whitespace().next())
                .filter(|w| w.len() == 40 && w.bytes().all(|b| b.is_ascii_hexdigit()))
                .map(str::to_owned)
                .collect();
            (
                idx.file_stem().unwrap().to_string_lossy().into_owned(),
                objects,
            )
        })
        .collect()
}

/// A new commit on `origin` (the bare remote), through the `other` repo.
fn advance_origin(fx: &Fx, file: &str) -> String {
    let other = fx.sb.path("other");
    let sha = fx.sb.commit(&other, file);
    fx.sb
        .git(&other, &["push", "-q", fx.remote.to_str().unwrap(), "main"]);
    sha
}

// A21: a fetch negotiates with the store's own tips (no seeded haves), so the
// second one downloads only what the store lacks.
#[tokio::test]
async fn fetch_negotiates_with_store_tips_second_fetch_incremental() {
    let fx = fx();
    let (ctx, s) = (fx.ctx(), fx.store());
    let gd = git_dir_arg(s.path());
    assert_eq!(bring(&fx, &ctx, &s, "main").await, fx.c1);
    let tip = fx.sb.git(s.path(), &[&gd, "rev-parse", &tip_ref("main")]);
    assert_eq!(tip, fx.c1, "the tip of the fetched branch is recorded");
    let refs = fx
        .sb
        .git(s.path(), &[&gd, "for-each-ref", "--format=%(refname)"]);
    assert!(!refs.contains("have-"), "{refs}");
    let first = packs(&fx, s.path());
    let known: Vec<&String> = first.iter().flat_map(|(_, o)| o).collect();
    assert!(known.contains(&&fx.c1), "control: the first pack holds c1");
    let c2 = advance_origin(&fx, "c2");
    assert_eq!(bring(&fx, &ctx, &s, "main").await, c2);
    let all = packs(&fx, s.path());
    let new: Vec<_> = all
        .iter()
        .filter(|(name, _)| !first.iter().any(|(old, _)| old == name))
        .collect();
    assert_eq!(new.len(), 1, "one pack for the one new commit: {all:?}");
    let received = &new[0].1;
    assert!(received.contains(&c2), "{received:?}");
    let again: Vec<_> = received.iter().filter(|o| known.contains(o)).collect();
    assert!(again.is_empty(), "downloaded again: {again:?}");
    assert_eq!(
        fx.sb.git(s.path(), &[&gd, "rev-parse", &tip_ref("main")]),
        c2
    );
}

/// Makes a tree read-only (and puts it back when dropped, so it can be removed).
struct ReadOnly(PathBuf);

impl ReadOnly {
    fn walk(path: &Path, dir_mode: u32, file_mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        let meta = std::fs::symlink_metadata(path).unwrap();
        if meta.is_dir() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            for entry in std::fs::read_dir(path).unwrap().flatten() {
                Self::walk(&entry.path(), dir_mode, file_mode);
            }
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(dir_mode)).unwrap();
        } else if meta.is_file() {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(file_mode)).unwrap();
        }
    }

    fn new(path: &Path) -> Self {
        Self::walk(path, 0o555, 0o444);
        Self(path.to_path_buf())
    }
}

impl Drop for ReadOnly {
    fn drop(&mut self) {
        Self::walk(&self.0, 0o755, 0o644);
    }
}

// A22: the import (upload-pack on the store) needs no write access to it, and
// the second one is incremental: the client says what it has, and gets only
// the new commit.
#[tokio::test]
async fn jailed_import_reads_store_ro_incremental() {
    let fx = fx();
    let (ctx, s) = (fx.ctx(), fx.store());
    let c1 = bring(&fx, &ctx, &s, "main").await;
    let gd = fx.work.join(".git");
    let dir = crate::core::ai::tools::git::GitDir::new(gd.to_str().unwrap(), gd.to_str().unwrap())
        .unwrap();
    let import = |trace: &Path| {
        // The production argv as it is (it switches off auto gc and
        // maintenance itself). `fetch.unpackLimit=1` is only for counting:
        // a small fetch would otherwise be loose objects, not a pack.
        let mut argv: Vec<String> = ["-c", "fetch.unpackLimit=1"].map(str::to_owned).to_vec();
        argv.extend(import_argv(&dir, s.safe(), "main").unwrap());
        let args: Vec<&str> = argv.iter().map(String::as_str).collect();
        let procs = fx.sb.path("procs.trace");
        let env = [
            ("GIT_TRACE_PACKET", trace.to_str()),
            ("GIT_TRACE2", procs.to_str()),
        ];
        fx.sb.run(&fx.work, &args, &env)
    };
    let first_trace = fx.sb.path("first.trace");
    let out = import(&first_trace);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let before = packs(&fx, &gd);
    let known: Vec<&String> = before.iter().flat_map(|(_, o)| o).collect();
    assert!(known.contains(&&c1), "control: the first import brought c1");
    let c2 = advance_origin(&fx, "c2");
    assert_eq!(bring(&fx, &ctx, &s, "main").await, c2);
    let _ro = ReadOnly::new(s.path());
    let trace = fx.sb.path("second.trace");
    let out = import(&trace);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let said = std::fs::read_to_string(&trace).unwrap();
    assert!(
        said.contains(&format!("have {c1}")),
        "no have of c1: {said}"
    );
    assert!(said.contains(&format!("want {c2}")), "{said}");
    assert!(!said.contains(&format!("want {c1}")), "{said}");
    assert_eq!(
        fx.sb
            .git(&fx.work, &["rev-parse", "refs/remotes/origin/main"]),
        c2
    );
    let all = packs(&fx, &gd);
    let new: Vec<_> = all
        .iter()
        .filter(|(name, _)| !before.iter().any(|(old, _)| old == name))
        .flat_map(|(_, objects)| objects)
        .collect();
    assert!(new.contains(&&c2), "{new:?}");
    let ran = std::fs::read_to_string(fx.sb.path("procs.trace")).unwrap_or_default();
    assert!(
        new.iter().all(|o| !known.contains(o)),
        "re-sent: {new:?}\n{ran}"
    );
}

// D18: the unjailed git never opens a path of the real repo. Its whole root has
// mode 000 during the step, and the fetch still works.
#[tokio::test]
async fn unjailed_step_never_opens_a_path_outside_store() {
    if is_root() {
        s1i::skipped("root opens a folder with mode 000");
        return;
    }
    let fx = fx();
    let (ctx, s) = (fx.ctx(), fx.store());
    let _restore = Restore(fx.work.clone());
    std::fs::set_permissions(
        &fx.work,
        std::os::unix::fs::PermissionsExt::from_mode(0o000),
    )
    .unwrap();
    assert!(std::fs::read_dir(fx.work.join(".git")).is_err(), "control");
    assert_eq!(bring(&fx, &ctx, &s, "main").await, fx.c1);
    let branch = check_push_branch("feat", &[]).unwrap();
    let vetted = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await.unwrap();
    let done = push(&ctx, &fx.read(), &s, &vetted, &fx.c1, &branch)
        .await
        .unwrap();
    assert!(succeeded(&done), "{}", text(&done));
}

// Task 5.0: the config files are judged again right before the push, after
// the fetch and the import took time: a global config that became a link into
// a place a worker writes stops the push before anything is sent.
#[tokio::test]
async fn origins_are_checked_again_right_before_the_push() {
    let fx = fx();
    let (ctx, s) = (fx.ctx(), fx.store());
    let branch = check_push_branch("feat", &[]).unwrap();
    assert_eq!(bring(&fx, &ctx, &s, "main").await, fx.c1);
    let vetted = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await.unwrap();
    let planted = fx.work.join("evil.cfg");
    std::fs::write(&planted, "[core]\n\tsshCommand = x\n").unwrap();
    std::os::unix::fs::symlink(&planted, fx.sb.home().join(".gitconfig")).unwrap();
    let r = push(&ctx, &fx.read(), &s, &vetted, &fx.c1, &branch).await;
    assert!(
        matches!(&r, Err(NetFault::Unsent(inner)) if matches!(**inner, NetFault::Config(_))),
        "{r:?}"
    );
}

// Spec "A local timeout before the send is not unconfirmed": the second look at
// the config files, inside `push`, runs out of time before anything is sent. It
// is a fault of its own, told as unsent and never as "may have reached".
#[tokio::test]
async fn a_config_check_that_runs_out_of_time_before_the_send_is_unsent() {
    let fx = fx();
    let (ctx, s) = (fx.ctx(), fx.store());
    let branch = check_push_branch("feat", &[]).unwrap();
    assert_eq!(bring(&fx, &ctx, &s, "main").await, fx.c1);
    let vetted = vet(&ctx, &fx.read(), &s, RemoteOp::Push).await.unwrap();
    let slow = fx.sb.path("slow-config-git");
    let body = format!(
        "#!/bin/sh\nfor a; do case \"$a\" in --show-origin) sleep 30;; esac; done\nexec {} \"$@\"\n",
        git_path().display()
    );
    std::fs::write(&slow, body).unwrap();
    std::fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut late = fx.ctx();
    late.setup.git = slow;
    late.setup.timeout = Duration::from_secs(1);
    let r = push(&late, &fx.read(), &s, &vetted, &fx.c1, &branch).await;
    let Err(fault) = r else { panic!("{r:?}") };
    let hint = fault.hint(&fx.url(), RemoteOp::Push, "feat", late.timeout);
    let text = hint.to_string();
    assert!(text.starts_with("refused: remote_readable: "), "{text}");
    assert!(text.contains("nothing was sent"), "{text}");
    assert!(
        !text.contains("may or may not") && !text.contains("unconfirmed"),
        "{text}"
    );
    assert!(!fx.log().contains("receive-pack"), "something was sent");
}

// Review: the listing of the store tips, which the host runs before the
// question and again after the `y`, that runs out of time is a refused hint
// that says nothing was sent (the host's `told` is `unsent_hint`). The host
// cannot take a slow git in a test (it only accepts a git in a system place),
// so this goes through the net call the host makes.
#[tokio::test]
async fn a_listing_of_tips_that_runs_out_of_time_is_unsent() {
    let fx = fx();
    let s = fx.store();
    let slow = fx.sb.path("slow-tips-git");
    let body = format!(
        "#!/bin/sh\nfor a; do case \"$a\" in for-each-ref) sleep 30;; esac; done\nexec {} \"$@\"\n",
        git_path().display()
    );
    std::fs::write(&slow, body).unwrap();
    std::fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut late = fx.ctx();
    late.setup.git = slow;
    late.setup.timeout = Duration::from_secs(1);
    let r = tips(&late, &fx.read(), &s).await;
    let Err(fault) = r else { panic!("{r:?}") };
    let text = fault
        .unsent_hint(&fx.url(), RemoteOp::Push, "feat", late.timeout)
        .to_string();
    assert!(text.starts_with("refused: remote_readable: "), "{text}");
    assert_eq!(text.matches("nothing was sent").count(), 1, "{text}");
    assert!(!text.contains("unconfirmed"), "{text}");
}

// Spec "Real object store planted during the network step has no effect": once
// the connection starts, a second repo's objects are linked in as alternates,
// a FIFO and a pack link appear. The step finishes, and nothing of it is read.
#[tokio::test]
async fn real_store_planted_during_the_network_step_has_no_effect() {
    let fx = fx();
    let secret = fx.sb.repo("secret", &["secret-file"]);
    let blob = fx.sb.git(&secret, &["rev-parse", "HEAD:secret-file"]);
    fx.sb.git(&secret, &["repack", "-ad", "-q"]);
    let (objects, theirs) = (fx.work.join(".git/objects"), secret.join(".git/objects"));
    let plant = format!(
        "o='{o}'\nmkdir -p \"$o/info\" \"$o/ab\"\necho '{t}' > \"$o/info/alternates\"\n\
         mkfifo \"$o/ab/cdef0123456789abcdef0123456789abcdef01\"\n\
         for f in '{t}'/pack/*; do ln -s \"$f\" \"$o/pack/pack-evil.${{f##*.}}\"; done\n",
        o = objects.display(),
        t = theirs.display()
    );
    std::fs::write(format!("{}.plant", fx.ssh.display()), plant).unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.timeout = Duration::from_secs(20);
    let s = fx.store();
    let read = fx.read();
    let vetted = vet(&ctx, &read, &s, RemoteOp::Push).await.unwrap();
    let fetched = fetch(&ctx, &read, &s, &vetted, "main").await.unwrap();
    assert!(succeeded(&fetched), "{}", text(&fetched));
    let sha = fetched_sha(&ctx, &read, &s, &vetted).await.unwrap();
    assert_eq!(text(&sha).trim(), fx.c1);
    let branch = check_push_branch("feat", &[]).unwrap();
    let pushed = push(&ctx, &read, &s, &vetted, &fx.c1, &branch)
        .await
        .unwrap();
    assert!(succeeded(&pushed), "{}", text(&pushed));
    // The plant happened, and it works on the real repo (the control)...
    assert!(objects.join("info/alternates").exists());
    assert!(
        objects
            .join("ab/cdef0123456789abcdef0123456789abcdef01")
            .exists()
    );
    assert!(objects.join("pack/pack-evil.pack").exists());
    fx.sb.git(&fx.work, &["cat-file", "-e", &blob]);
    // ...but the secret reached neither the store nor the remote.
    for git_dir in [s.path(), fx.remote.as_path()] {
        let seen = fx.sb.run(
            fx.sb.dir.path(),
            &[&git_dir_arg(git_dir), "cat-file", "-e", &blob],
            &[],
        );
        assert!(!seen.status.success(), "the secret blob is in {git_dir:?}");
    }
    assert_eq!(
        fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]),
        fx.c1
    );
}

// A store tip is written only through a vetted store, only for a checked branch
// and a commit the store holds.
#[tokio::test]
async fn set_tip_needs_a_vetted_store_and_a_commit_it_holds() {
    let fx = fx();
    let (ctx, read, s) = (fx.ctx(), fx.read(), fx.store());
    let other = check_url("ssh://git@other.invalid/o/r.git").unwrap();
    let elsewhere = open_retry(&fx, &ctx.store_parent, &other);
    let vetted = vet(&ctx, &read, &s, RemoteOp::Fetch).await.unwrap();
    let sha = bring(&fx, &ctx, &s, "main").await;
    let r = set_tip(&ctx, &read, &elsewhere, &vetted, "main", &sha).await;
    assert!(matches!(r, Err(NetFault::NotVetted)), "{r:?}");
    for (branch, why) in [("-x", "branch"), ("a..b", "branch")] {
        let r = set_tip(&ctx, &read, &s, &vetted, branch, &sha).await;
        assert!(matches!(r, Err(NetFault::Path(_))), "{why}: {r:?}");
    }
    let r = set_tip(&ctx, &read, &s, &vetted, "feat/x", &"1".repeat(40)).await;
    assert!(
        matches!(r, Err(NetFault::Failed(_))),
        "an unknown commit: {r:?}"
    );
    set_tip(&ctx, &read, &s, &vetted, "feat/x", &sha)
        .await
        .unwrap();
    let tip = fx.sb.git(
        s.path(),
        &[&git_dir_arg(s.path()), "rev-parse", &tip_ref("feat/x")],
    );
    assert_eq!(tip, sha);
}

// Past 50 packs the store is packed together, under the same lock; below, no run.
#[tokio::test]
async fn repack_runs_only_past_fifty_packs() {
    let fx = fx();
    let (ctx, read, s) = (fx.ctx(), fx.read(), fx.store());
    bring(&fx, &ctx, &s, "main").await;
    assert!(
        !repack(&ctx, &read, &s).await.unwrap(),
        "one pack: nothing to do"
    );
    let other = fx.sb.path("other");
    for n in 0..51 {
        fx.sb
            .git(&other, &["checkout", "-q", "-B", &format!("b{n}"), "main"]);
        fx.sb.commit(&other, &format!("f{n}"));
        let spec = format!("b{n}:b{n}");
        fx.sb
            .git(&other, &["push", "-q", fx.remote.to_str().unwrap(), &spec]);
    }
    for n in 0..51 {
        let done = fx
            .run(&s, fetch_argv(s.safe(), &format!("b{n}")).unwrap())
            .await;
        assert_eq!(done.ended.exit, Some(0), "{}", text(&done));
    }
    let count = |s: &NetStore| packs(&fx, s.path()).len();
    assert!(count(&s) > 50, "{}", count(&s));
    assert!(repack(&ctx, &read, &s).await.unwrap());
    assert_eq!(count(&s), 1, "packed together");
    let gd = git_dir_arg(s.path());
    fx.sb.git(s.path(), &[&gd, "cat-file", "-e", &fx.c1]);
    assert!(
        !repack(&ctx, &read, &s).await.unwrap(),
        "now one pack again"
    );
}

// Spec "No jail grant reaches the store": no engine, worker, toolchain or git
// rule lists the store root or any folder above or below it; the import lists
// one store, read-only.
#[test]
fn no_jail_grant_reaches_the_store_root() {
    use crate::core::ai::jail::{Cli, CliLayout, JailSpec, Os, jail_spec_for};
    use crate::core::ai::toolchain::{Layout, Vars, toolchain_spec};
    use crate::core::ai::tools::allow::Program;
    use crate::runtime::tools::git::jail_spec;
    let home = PathBuf::from("/home/u");
    let read = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
    let root = store_parent(&read).unwrap();
    assert_eq!(root, home.join(".local/state/lazarobox/remote-git"));
    let store = root.join("0123456789abcdef0123456789abcdef");
    let reaches = |spec: &JailSpec| -> Vec<PathBuf> {
        [
            &spec.rwx,
            &spec.rx,
            &spec.ro,
            &spec.rw,
            &spec.ro_files,
            &spec.rw_files,
        ]
        .into_iter()
        .flatten()
        .filter(|g| g.starts_with(&root) || root.starts_with(g))
        .cloned()
        .collect()
    };
    let identity = |p: &Path| Some(p.to_path_buf());
    let nvm = home.join(".nvm/versions/node/v24.16.0");
    let engines = [
        (
            Cli::Claude,
            home.join(".local/share/claude/versions/2.1.299"),
            None,
        ),
        (
            Cli::Codex,
            nvm.join("lib/node_modules/@openai/codex/bin/codex.js"),
            Some(nvm.join("bin/node")),
        ),
        (
            Cli::Gemini,
            nvm.join("lib/node_modules/@google/gemini-cli/bundle/gemini.js"),
            Some(nvm.join("bin/node")),
        ),
    ];
    for (cli, binary, interpreter) in engines {
        let layout = CliLayout {
            cli,
            home: home.clone(),
            codex_home: None,
            gemini_home: None,
            binary,
            interpreter,
            loaders: Vec::new(),
            lib_dirs: Vec::new(),
            data_files: Vec::new(),
            helpers: Vec::new(),
            shim: None,
            cwd: PathBuf::from("/run/user/1000/lazarobox/cli-cwd"),
            tmp: PathBuf::from("/run/user/1000/lazarobox/cli-tmp/1-1"),
        };
        let spec = jail_spec_for(Os::Linux, &layout, &identity).unwrap();
        assert!(!spec.rw.is_empty(), "control: {cli:?} has a spec to judge");
        assert_eq!(reaches(&spec), Vec::<PathBuf>::new(), "{cli:?}");
    }
    let proj = home.join("proj");
    let tools = [
        (Program::Cargo, "/usr/bin/cargo"),
        (Program::Npm, "/usr/bin/npm"),
        (Program::Pnpm, "/usr/bin/pnpm"),
        (Program::Yarn, "/usr/bin/yarn"),
        (Program::Bun, "/usr/bin/bun"),
        (Program::Go, "/usr/bin/go"),
        (Program::Pytest, "/usr/bin/pytest"),
        (Program::Python3, "/usr/bin/python3"),
    ];
    for (tool, program) in tools {
        let layout = Layout {
            tool,
            home: home.clone(),
            root: proj.clone(),
            program: PathBuf::from(program),
            tmp: PathBuf::from("/run/lb/tmp/1"),
            vars: Vars::default(),
            started: Vec::new(),
        };
        let spec = toolchain_spec(&layout, &identity).unwrap();
        assert!(
            !spec.rwx.is_empty(),
            "control: {tool:?} has a spec to judge"
        );
        assert_eq!(reaches(&spec), Vec::<PathBuf>::new(), "{tool:?}");
        let plain = Dirs {
            ro: vec![],
            rw: vec![proj.join(".git")],
        };
        let spec = jail_spec(&layout, &identity, &plain, &home.join(".config")).unwrap();
        assert_eq!(reaches(&spec), Vec::<PathBuf>::new(), "git under {tool:?}");
        let import = Dirs {
            ro: vec![store.clone()],
            rw: vec![proj.join(".git")],
        };
        let spec = jail_spec(&layout, &identity, &import, &home.join(".config")).unwrap();
        assert_eq!(
            reaches(&spec),
            std::slice::from_ref(&store),
            "the import lists one store"
        );
        assert!(spec.ro.contains(&store));
        assert!(![&spec.rwx, &spec.rw].iter().any(|w| w.contains(&store)));
        assert!(!spec.rw_files.iter().any(|f| f.starts_with(&root)));
    }
}

// --- S1g: the jailed export and its verification (design 11.4, 11.5) ---

use crate::core::ai::tools::git::remote::assume::with_stdin;
use crate::core::ai::tools::git::{GitDir, GitError};
use crate::runtime::tools::git::{Ctx, Repo};
use crate::runtime::tools::runner::Unreported;

/// A fake jail helper: it skips the jail options, then runs what the test
/// chose. `<helper>.plant` runs first (a worker that plants files); then
/// `<helper>.pack` is sent as stdout (an exporter that lies), else the real
/// program runs.
const FAKE_JAIL: &str = r#"#!/bin/sh
while [ "$1" != "--" ]; do shift; done; shift
echo "$LC_ALL|$LANG|$LANGUAGE" > "$0.locale"
[ -f "$0.plant" ] && sh "$0.plant"
if [ -f "$0.pack" ]; then cat > /dev/null; cat "$0.pack"; exit 0; fi
exec "$@"
"#;

/// The fixture of the export tests: a sandbox under `$HOME` (the jail refuses
/// a root in `/tmp`), the jail context over `work`, and the fake helper.
struct Jx {
    fx: Fx,
    jail: Ctx,
    repo: Repo,
    helper: PathBuf,
}

fn jx() -> Jx {
    let fx = fx_with(Sandbox::in_home());
    let helper = fx.sb.path("jail-helper");
    crate::runtime::test_script::write_executable(&helper, FAKE_JAIL);
    let git = std::fs::canonicalize(git_path()).unwrap();
    let jail = Ctx {
        helper: helper.clone(),
        git,
        home: std::fs::canonicalize(std::env::var_os("HOME").unwrap()).unwrap(),
        root: fx.work.clone(),
        scratch_parent: fx.sb.path("jail-tmp"),
        timeout: Duration::from_secs(60),
        unreported: Unreported::default(),
    };
    let gd = fx.work.join(".git");
    let dir = GitDir::new(gd.to_str().unwrap(), gd.to_str().unwrap()).unwrap();
    let repo = Repo {
        dir,
        dirs: Dirs::default(),
        identity: Err(GitError::Identity),
        configured_hooks: String::new(),
    };
    Jx {
        fx,
        jail,
        repo,
        helper,
    }
}

impl Jx {
    /// `work` gets c1 (what the remote holds), then one commit per name.
    fn local_commits(&self, names: &[&str]) -> String {
        let sb = &self.fx.sb;
        let remote = self.fx.remote.to_str().unwrap();
        sb.git(&self.fx.work, &["pull", "-q", "--ff-only", remote, "main"]);
        let mut sha = self.fx.c1.clone();
        for name in names {
            sha = sb.commit(&self.fx.work, name);
        }
        sha
    }

    /// What the fake helper sends instead of running the program.
    fn lie(&self, pack: &[u8]) {
        std::fs::write(format!("{}.pack", self.helper.display()), pack).unwrap();
    }

    /// `git pack-objects --stdout` of the object ids in `ids`, run in `work`.
    fn pack_of(&self, ids: &[&str]) -> Vec<u8> {
        let made = with_stdin(
            &self.fx.sb,
            &self.fx.work,
            &["pack-objects", "--stdout"],
            ids.join("\n").as_bytes(),
        );
        assert!(made.status.success(), "{}", text_of(&made.stderr));
        made.stdout
    }

    /// The objects of `h` that `tip` lacks, sorted.
    fn new_objects(&self, h: &str, tip: &str) -> Vec<String> {
        let listed = self
            .fx
            .sb
            .git(&self.fx.work, &["rev-list", "--objects", h, "--not", tip]);
        let mut ids: Vec<String> = listed
            .lines()
            .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
            .collect();
        ids.sort();
        ids
    }

    async fn export(&self, net: &NetCtx, s: &NetStore, sha: &str) -> Result<Incoming, NetFault> {
        export(net, &self.jail, &self.repo, s, sha, &self.fx.read()).await
    }

    async fn push_feat(&self, net: &NetCtx, s: &NetStore, sha: &str) -> Done {
        let read = self.fx.read();
        let vetted = vet(net, &read, s, RemoteOp::Push).await.unwrap();
        let branch = check_push_branch("feat", &[]).unwrap();
        push(net, &read, s, &vetted, sha, &branch).await.unwrap()
    }
}

fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn incoming_files(s: &NetStore) -> Vec<String> {
    files_of(&s.path().join("incoming"))
}

/// The pack names of a git dir (what an install or a push adds).
fn pack_names(git_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(git_dir.join("objects/pack"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_failure(r: &Result<(), NetFault>, want: NetFailure) -> bool {
    matches!(r, Err(NetFault::Failed(got)) if *got == want)
}

#[test]
fn export_file_created_excl_nofollow_0600() {
    use std::io::Write as _;
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    let (file, outside) = (sb.path("export.pack"), sb.path("outside"));
    let mut made = create_private(&file).unwrap();
    made.write_all(b"pack").unwrap();
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // Exclusive: a second create finds the file and leaves it as it is.
    let again = create_private(&file).unwrap_err();
    assert_eq!(again.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(std::fs::read(&file).unwrap(), b"pack");
    // No link is followed: a link to a file that exists, or to one that does
    // not, is refused and its target is not written or created.
    std::fs::write(&outside, "mine").unwrap();
    let (live, dangling) = (sb.path("live"), sb.path("dangling"));
    std::os::unix::fs::symlink(&outside, &live).unwrap();
    std::os::unix::fs::symlink(sb.path("nowhere"), &dangling).unwrap();
    assert!(create_private(&live).is_err());
    assert!(create_private(&dangling).is_err());
    assert_eq!(std::fs::read(&outside).unwrap(), b"mine");
    assert!(!sb.path("nowhere").exists());
}

#[test]
fn incoming_names_are_unique_removed_on_drop_and_swept_when_stale() {
    let fx = fx();
    let s = fx.store();
    let (a, _fa) = s.new_export().unwrap();
    let (b, _fb) = s.new_export().unwrap();
    assert_ne!(a.pack(), b.pack());
    assert_eq!(a.pack().parent().unwrap(), s.path().join("incoming"));
    assert_eq!(a.idx().extension().unwrap(), "idx");
    std::fs::write(a.idx(), "idx").unwrap();
    let kept = a.pack().to_path_buf();
    drop(a);
    assert!(!kept.exists() && incoming_files(&s).len() == 1);
    // A crashed run left files: the next open (under the lock) sweeps them,
    // links included, and touches nothing outside.
    let outside = fx.sb.path("outside");
    std::fs::write(&outside, "mine").unwrap();
    let inc = s.path().join("incoming");
    std::fs::write(inc.join("export-1-1.pack"), "half").unwrap();
    std::os::unix::fs::symlink(&outside, inc.join("export-1-2.pack")).unwrap();
    std::fs::create_dir(inc.join("junk")).unwrap();
    std::fs::write(inc.join("junk/x"), "x").unwrap();
    drop((_fb, b, s));
    let s = fx.store();
    assert_eq!(
        std::fs::read_dir(s.path().join("incoming"))
            .unwrap()
            .count(),
        0
    );
    assert_eq!(std::fs::read(&outside).unwrap(), b"mine");
}

#[tokio::test]
async fn tips_lists_what_the_store_holds_as_tips() {
    let fx = fx();
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    assert_eq!(tips(&net, &read, &s).await.unwrap(), Vec::<String>::new());
    let c1 = bring(&fx, &net, &s, "main").await;
    assert_eq!(
        tips(&net, &read, &s).await.unwrap(),
        std::slice::from_ref(&c1)
    );
    let vetted = vet(&net, &read, &s, RemoteOp::Fetch).await.unwrap();
    set_tip(&net, &read, &s, &vetted, "other/x", &c1)
        .await
        .unwrap();
    assert_eq!(tips(&net, &read, &s).await.unwrap(), [c1.clone(), c1]);
}

#[tokio::test]
async fn push_sends_only_new_objects() {
    let jx = jx();
    let fx = &jx.fx;
    fx.sb
        .git(&fx.remote, &["config", "receive.unpackLimit", "1"]);
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let c1 = bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1", "w2"]);
    let want = jx.new_objects(&h, &c1);
    assert_eq!(want.len(), 6, "control: two commits, two trees, two blobs");
    let before = packs(fx, s.path());
    let out = jx.export(&net, &s, &h).await.unwrap();
    install_export(&net, &read, &s, out, &h).await.unwrap();
    // The export holds the objects of the two commits and nothing of c1.
    let added: Vec<_> = packs(fx, s.path())
        .into_iter()
        .filter(|(n, _)| !before.iter().any(|(old, _)| old == n))
        .collect();
    assert_eq!(added.len(), 1, "{added:?}");
    let mut got = added[0].1.clone();
    got.sort();
    assert_eq!(got, want);
    assert!(incoming_files(&s).is_empty(), "{:?}", incoming_files(&s));
    // The remote receives them, and no object reachable from c1.
    let remote_before = packs(fx, &fx.remote);
    let pushed = jx.push_feat(&net, &s, &h).await;
    assert!(succeeded(&pushed), "{}", text(&pushed));
    assert_eq!(fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]), h);
    let sent: Vec<_> = packs(fx, &fx.remote)
        .into_iter()
        .filter(|(n, _)| !remote_before.iter().any(|(old, _)| old == n))
        .collect();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let mut sent = sent[0].1.clone();
    sent.sort();
    assert_eq!(sent, want);
}

#[tokio::test]
async fn export_over_cap_removed_notice() {
    let jx = jx();
    let fx = &jx.fx;
    let mut net = fx.ctx();
    // The cap also limits the files git itself writes: on macOS the git of the
    // system writes more than 2 KiB in a step, so the cap is above that.
    net.setup.fsize = 8 * 1024;
    let s = fx.store();
    let h = jx.local_commits(&["w1"]);
    jx.lie(&vec![b'x'; 10_000]);
    let before = tree(fx.remote.as_path());
    let r = jx.export(&net, &s, &h).await;
    assert!(
        matches!(&r, Err(NetFault::Failed(NetFailure::ExportTooBig))),
        "{r:?}"
    );
    let notice = r
        .unwrap_err()
        .notice(&fx.url(), RemoteOp::Push, "feat", Duration::from_secs(60));
    assert!(
        notice.contains("too big") && notice.contains("nothing was pushed"),
        "{notice}"
    );
    assert!(incoming_files(&s).is_empty(), "{:?}", incoming_files(&s));
    assert_eq!(tree(fx.remote.as_path()), before);
    // Exactly the cap is fine (control: the cap is not off by one).
    net.setup.fsize = 10_000;
    let out = jx.export(&net, &s, &h).await.unwrap();
    assert_eq!(std::fs::metadata(out.pack()).unwrap().len(), 10_000);
}

#[tokio::test]
async fn export_corrupt_object_refused() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    bring(fx, &net, &s, "main").await;
    let tree_id = fx.sb.git(&fx.work, &["rev-parse", "HEAD^{tree}"]);
    // A commit with a time zone git refuses (as in A15 and A19).
    let bad = format!(
        "tree {tree_id}\nauthor A <a@example.com> 1 +99999\ncommitter A <a@example.com> 1 +99999\n\nbad\n"
    );
    let made = with_stdin(
        &fx.sb,
        &fx.work,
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
    let corrupt = text_of(&made.stdout).trim().to_owned();
    jx.lie(&jx.pack_of(&[&corrupt]));
    let (before, remote) = (pack_names(s.path()), tree(&fx.remote));
    let out = jx.export(&net, &s, &corrupt).await.unwrap();
    let r = install_export(&net, &read, &s, out, &corrupt).await;
    assert!(is_failure(&r, NetFailure::ExportBroken), "{r:?}");
    let notice = r
        .unwrap_err()
        .notice(&fx.url(), RemoteOp::Push, "feat", Duration::from_secs(60));
    assert!(notice.contains("failed verification"), "{notice}");
    assert_eq!(pack_names(s.path()), before);
    assert!(incoming_files(&s).is_empty());
    assert_eq!(tree(&fx.remote), remote);
}

#[tokio::test]
async fn export_missing_parent_refused() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1", "w2"]);
    // Only the commit, tree and blob of w2: its parent w1 is nowhere.
    let w1 = fx.sb.git(&fx.work, &["rev-parse", "HEAD~1"]);
    let all = jx.new_objects(&h, &w1);
    assert_eq!(all.len(), 3, "control: w2 alone is three objects");
    let ids: Vec<&str> = all.iter().map(String::as_str).collect();
    jx.lie(&jx.pack_of(&ids));
    let before = pack_names(s.path());
    let out = jx.export(&net, &s, &h).await.unwrap();
    let r = install_export(&net, &read, &s, out, &h).await;
    assert!(is_failure(&r, NetFailure::ExportBroken), "{r:?}");
    assert_eq!(
        pack_names(s.path()),
        before,
        "the installed pack is removed"
    );
    assert!(incoming_files(&s).is_empty());
}

#[tokio::test]
async fn export_of_other_commit_refused() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let c1 = bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    // A whole, valid pack of a different commit (a sibling on top of c1).
    fx.sb.git(&fx.work, &["checkout", "-q", "-b", "side", &c1]);
    let alt = fx.sb.commit(&fx.work, "alt");
    fx.sb.git(&fx.work, &["checkout", "-q", "main"]);
    let ids = jx.new_objects(&alt, &c1);
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    jx.lie(&jx.pack_of(&ids));
    let (before, remote) = (pack_names(s.path()), tree(&fx.remote));
    let out = jx.export(&net, &s, &h).await.unwrap();
    let r = install_export(&net, &read, &s, out, &h).await;
    assert!(is_failure(&r, NetFailure::ExportBroken), "{r:?}");
    assert_eq!(pack_names(s.path()), before);
    assert_eq!(tree(&fx.remote), remote);
    // Control: the same pack is accepted when it is the pinned commit's...
    let out = jx.export(&net, &s, &alt).await.unwrap();
    install_export(&net, &read, &s, out, &alt).await.unwrap();
    // ...and a pinned sha that is in the store but is not a commit is refused.
    let alt_tree = fx
        .sb
        .git(&fx.work, &["rev-parse", &format!("{alt}^{{tree}}")]);
    let out = jx.export(&net, &s, &h).await.unwrap();
    let r = install_export(&net, &read, &s, out, &alt_tree).await;
    assert!(is_failure(&r, NetFailure::ExportBroken), "{r:?}");
}

#[tokio::test]
async fn export_leaving_the_pinned_closure_incomplete_is_refused() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    // The store already holds the commit `h` alone (its tree is nowhere), as a
    // damaged store would; the export brings an unrelated blob that is whole.
    let put = with_stdin(
        &fx.sb,
        s.path(),
        &["index-pack", "--stdin"],
        &jx.pack_of(&[&h]),
    );
    assert!(put.status.success(), "{}", text_of(&put.stderr));
    let blob = fx.sb.git(&fx.work, &["rev-parse", "HEAD:w1"]);
    jx.lie(&jx.pack_of(&[&blob]));
    let before = pack_names(s.path());
    let out = jx.export(&net, &s, &h).await.unwrap();
    let r = install_export(&net, &read, &s, out, &h).await;
    assert!(is_failure(&r, NetFailure::ExportBroken), "{r:?}");
    assert_eq!(pack_names(s.path()), before, "what it installed is removed");
}

#[tokio::test]
async fn tip_missing_in_real_repo_fetch_first_notice() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s) = (fx.ctx(), fx.store());
    // The store holds c1 as a tip, and the real repo (at c0) has never seen it.
    let c1 = bring(fx, &net, &s, "main").await;
    let h = fx.sb.commit(&fx.work, "w1");
    let r = jx.export(&net, &s, &h).await;
    assert!(
        matches!(&r, Err(NetFault::Failed(NetFailure::ExportNeedsFetch))),
        "{r:?}"
    );
    let notice = r
        .unwrap_err()
        .notice(&fx.url(), RemoteOp::Push, "feat", Duration::from_secs(60));
    assert!(notice.contains("run git_fetch first"), "{notice}");
    assert!(incoming_files(&s).is_empty());
    // Control: once the real repo has the tip, the same export works.
    fx.sb.git(
        &fx.work,
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "pull",
            "-q",
            "--no-rebase",
            "--no-edit",
            fx.remote.to_str().unwrap(),
            "main",
        ],
    );
    let h = fx.sb.git(&fx.work, &["rev-parse", "HEAD"]);
    assert_ne!(h, c1);
    assert!(jx.export(&net, &s, &h).await.is_ok());
}

#[tokio::test]
async fn the_export_runs_in_the_c_locale_so_its_failure_reads_the_same_everywhere() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s) = (fx.ctx(), fx.store());
    bring(fx, &net, &s, "main").await;
    let h = fx.sb.commit(&fx.work, "w1");
    let base = fx.read();
    let localized = move |name: &str| match name {
        "LC_ALL" | "LANG" => Some(OsString::from("es_ES.UTF-8")),
        "LANGUAGE" => Some(OsString::from("es")),
        other => base(other),
    };
    let r = export(&net, &jx.jail, &jx.repo, &s, &h, &localized).await;
    assert!(
        matches!(&r, Err(NetFault::Failed(NetFailure::ExportNeedsFetch))),
        "{r:?}"
    );
    // What the jail saw: the C locale, and no other language variable.
    let seen = std::fs::read_to_string(format!("{}.locale", jx.helper.display())).unwrap();
    assert_eq!(seen.trim(), "C||");
}

#[tokio::test]
async fn export_refuses_a_value_that_is_not_a_sha() {
    let jx = jx();
    let (net, s) = (jx.fx.ctx(), jx.fx.store());
    let r = jx.export(&net, &s, "--all").await;
    assert!(matches!(r, Err(NetFault::Path(_))), "{r:?}");
    assert!(incoming_files(&s).is_empty());
}

#[tokio::test]
async fn push_fills_store_tip_from_ls_remote_when_missing() {
    let fx = fx();
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let vetted = vet(&net, &read, &s, RemoteOp::Push).await.unwrap();
    let gd = git_dir_arg(s.path());
    let tip = |branch: &str| {
        let r = tip_ref(branch);
        let out = fx.sb.run(
            s.path(),
            &[&gd, "rev-parse", "--verify", "--quiet", &r],
            &[],
        );
        text_of(&out.stdout).trim().to_owned()
    };
    // The caller lists the remote once; `ensure_tip` reads that listing.
    let ensure = |branch: &'static str| {
        let (net, read, s, vetted) = (&net, &read, &s, &vetted);
        async move {
            let listed = ls_remote(net, read, s, vetted, branch).await.unwrap();
            ensure_tip(net, read, s, vetted, branch, &raw(&listed)).await
        }
    };
    // A branch the remote does not have: nothing to fetch, nothing recorded.
    ensure("feat").await.unwrap();
    assert_eq!(tip("feat"), "");
    // The remote's branch is in the store, and is its tip, afterwards.
    ensure("main").await.unwrap();
    assert_eq!(tip("main"), fx.c1);
    let used = fx.log().matches("git-upload-pack").count();
    // Current: only the listing asks the remote.
    ensure("main").await.unwrap();
    assert_eq!(fx.log().matches("git-upload-pack").count(), used + 1);
    // The remote moved: the store follows.
    let c2 = advance_origin(&fx, "c2");
    ensure("main").await.unwrap();
    assert_eq!(tip("main"), c2);
}

#[tokio::test]
async fn push_sets_the_store_tip_only_after_the_remote_took_it() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    let gd = git_dir_arg(s.path());
    let tip = || {
        let out = fx.sb.run(
            s.path(),
            &[&gd, "rev-parse", "--verify", "--quiet", &tip_ref("feat")],
            &[],
        );
        text_of(&out.stdout).trim().to_owned()
    };
    // The remote refuses: no tip.
    let hook = fx.remote.join("hooks/pre-receive");
    crate::runtime::test_script::write_executable(&hook, "#!/bin/sh\nexit 1\n");
    let out = jx.export(&net, &s, &h).await.unwrap();
    install_export(&net, &read, &s, out, &h).await.unwrap();
    let vetted = vet(&net, &read, &s, RemoteOp::Push).await.unwrap();
    let branch = check_push_branch("feat", &[]).unwrap();
    let r = push(&net, &read, &s, &vetted, &h, &branch).await;
    assert!(r.is_ok_and(|done| !succeeded(&done)));
    assert_eq!(tip(), "");
    // The remote takes it: the tip is the pushed sha.
    std::fs::remove_file(&hook).unwrap();
    let done = push(&net, &read, &s, &vetted, &h, &branch).await.unwrap();
    assert!(succeeded(&done), "{}", text(&done));
    assert_eq!(tip(), h);
}

#[tokio::test]
async fn a_tip_that_cannot_be_kept_after_a_push_is_a_visible_notice() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let c1 = bring(fx, &net, &s, "main").await;
    let vetted = vet(&net, &read, &s, RemoteOp::Push).await.unwrap();
    // A non-empty folder where the tip ref goes: git cannot write the ref.
    let blocked = s.path().join(tip_ref("feat/x"));
    std::fs::create_dir_all(&blocked).unwrap();
    std::fs::write(blocked.join("stray"), "").unwrap();
    let branch = check_push_branch("feat/x", &[]).unwrap();
    let r = push(&net, &read, &s, &vetted, &c1, &branch).await;
    let fault = r.unwrap_err();
    assert!(matches!(fault, NetFault::TipNotKept), "{fault:?}");
    let notice = fault.notice(&fx.url(), RemoteOp::Push, "feat/x", Duration::from_secs(60));
    assert!(
        notice.contains("went out") && notice.contains("git_fetch"),
        "{notice}"
    );
    // The push did go out.
    assert_eq!(
        fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat/x"]),
        c1
    );
}

/// What a worker plants in the real repo's objects: alternates to a second
/// repo, a FIFO in a fanout folder and a link into `objects/pack`.
fn plant_script(objects: &Path, theirs: &Path) -> String {
    format!(
        "o='{o}'\nmkdir -p \"$o/info\" \"$o/ab\"\necho '{t}' > \"$o/info/alternates\"\n\
         mkfifo \"$o/ab/cdef0123456789abcdef0123456789abcdef01\" 2>/dev/null\n\
         for f in '{t}'/pack/*; do ln -sf \"$f\" \"$o/pack/pack-evil.${{f##*.}}\"; done\n",
        o = objects.display(),
        t = theirs.display()
    )
}

#[tokio::test]
async fn planted_alternates_fifo_and_pack_link_during_step_no_effect() {
    let jx = jx();
    let fx = &jx.fx;
    let secret = fx.sb.repo("secret", &["secret-file"]);
    let blob = fx.sb.git(&secret, &["rev-parse", "HEAD:secret-file"]);
    fx.sb.git(&secret, &["repack", "-ad", "-q"]);
    let objects = fx.work.join(".git/objects");
    let plant = plant_script(&objects, &secret.join(".git/objects"));
    // The worker plants while the jailed export runs, and again while ssh
    // connects (the fetch and the push).
    std::fs::write(format!("{}.plant", jx.helper.display()), &plant).unwrap();
    std::fs::write(format!("{}.plant", fx.ssh.display()), &plant).unwrap();
    let mut net = fx.ctx();
    net.setup.timeout = Duration::from_secs(20);
    let (s, read) = (fx.store(), fx.read());
    let c1 = bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    let mut jail = jx.jail.clone();
    jail.timeout = Duration::from_secs(20);
    let out = export(&net, &jail, &jx.repo, &s, &h, &read).await.unwrap();
    install_export(&net, &read, &s, out, &h).await.unwrap();
    let pushed = jx.push_feat(&net, &s, &h).await;
    assert!(succeeded(&pushed), "{}", text(&pushed));
    // The plant happened, and it works on the real repo (the control)...
    assert!(objects.join("info/alternates").exists());
    assert!(
        objects
            .join("ab/cdef0123456789abcdef0123456789abcdef01")
            .exists()
    );
    fx.sb.git(&fx.work, &["cat-file", "-e", &blob]);
    // ...but the remote holds exactly the closure of the pinned sha.
    let mut remote: Vec<String> = fx
        .sb
        .git(&fx.remote, &["rev-list", "--objects", "--all"])
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    remote.sort();
    let mut want: Vec<String> = fx
        .sb
        .git(&fx.work, &["rev-list", "--objects", &h])
        .lines()
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect();
    want.sort();
    assert_eq!(remote, want);
    assert!(c1.len() >= 40);
    for git_dir in [s.path(), fx.remote.as_path()] {
        let seen = fx.sb.run(
            fx.sb.dir.path(),
            &[&git_dir_arg(git_dir), "cat-file", "-e", &blob],
            &[],
        );
        assert!(!seen.status.success(), "the secret blob is in {git_dir:?}");
    }
}

#[tokio::test]
async fn secret_blob_of_second_repo_never_reaches_remote() {
    let jx = jx();
    let fx = &jx.fx;
    let (net, s, read) = (fx.ctx(), fx.store(), fx.read());
    let c1 = bring(fx, &net, &s, "main").await;
    let h = jx.local_commits(&["w1"]);
    // A lying exporter adds a blob of another repo to the pack of `h`.
    let made = with_stdin(
        &fx.sb,
        &fx.work,
        &["hash-object", "-w", "--stdin"],
        b"secret-file",
    );
    let blob = text_of(&made.stdout).trim().to_owned();
    let mut ids = jx.new_objects(&h, &c1);
    ids.push(blob.clone());
    let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
    jx.lie(&jx.pack_of(&ids));
    let out = jx.export(&net, &s, &h).await.unwrap();
    install_export(&net, &read, &s, out, &h).await.unwrap();
    // Control: the extra object is in the store...
    let in_store = fx.sb.run(
        fx.sb.dir.path(),
        &[&git_dir_arg(s.path()), "cat-file", "-e", &blob],
        &[],
    );
    assert!(
        in_store.status.success(),
        "control: the blob is in the store"
    );
    // ...and a push still carries only the closure of the pinned sha.
    let pushed = jx.push_feat(&net, &s, &h).await;
    assert!(succeeded(&pushed), "{}", text(&pushed));
    let seen = fx.sb.run(
        fx.sb.dir.path(),
        &[&git_dir_arg(&fx.remote), "cat-file", "-e", &blob],
        &[],
    );
    assert!(!seen.status.success(), "the blob reached the remote");
    assert_eq!(fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]), h);
}

// Test-only, like its parent: the audit of the tool files skips it by this mark.
#[cfg(test)]
mod s1h;
#[cfg(test)]
mod s1i;
