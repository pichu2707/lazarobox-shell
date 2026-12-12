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
    let sb = Sandbox::new();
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
            scratch_parent: self.sb.path("run"),
            timeout: Duration::from_secs(60),
            fsize: 64 * 1024 * 1024,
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

    fn scratch(&self) -> NetScratch {
        let common = self.work.join(".git");
        NetScratch::create(
            &self.ctx().scratch_parent,
            &self.ctx().writable,
            &common,
            false,
            &self.url(),
            None,
            &[],
        )
        .unwrap()
    }

    async fn run(&self, scratch: &NetScratch, argv: Vec<String>) -> Done {
        net_run(&self.ctx(), &self.read(), scratch, argv)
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

// --- the scratch repo (2.2) ---

#[test]
fn scratch_fresh_distinct_0700() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fx();
    let (a, b) = (fx.scratch(), fx.scratch());
    assert_ne!(a.path(), b.path());
    for s in [&a, &b] {
        let mode = std::fs::metadata(s.path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        assert!(
            s.path()
                .starts_with(std::fs::canonicalize(fx.sb.path("run")).unwrap())
        );
        assert_eq!(s.safe().as_str(), s.path().to_str().unwrap());
    }
}

#[test]
fn scratch_only_forced_keys_empty_hooks() {
    let fx = fx();
    let s = fx.scratch();
    let files: Vec<String> = tree(s.path())
        .iter()
        .map(|(p, _)| p.display().to_string())
        .collect();
    assert_eq!(files, ["HEAD", "config", "objects/info/alternates"]);
    let config = std::fs::read_to_string(s.path().join("config")).unwrap();
    let keys: Vec<&str> = config
        .lines()
        .filter(|l| l.contains('='))
        .map(|l| l.trim())
        .collect();
    assert_eq!(keys.len(), 3, "{config}");
    assert!(
        keys[0].starts_with("repositoryformatversion") && keys[2].starts_with("url = \"ssh://")
    );
    assert_eq!(
        std::fs::read_dir(s.path().join("hooks")).unwrap().count(),
        0
    );
    let alt = std::fs::read_to_string(s.path().join("objects/info/alternates")).unwrap();
    let objects = std::fs::canonicalize(fx.work.join(".git/objects")).unwrap();
    assert_eq!(alt, format!("{}\n", objects.display()));
}

#[test]
fn scratch_removed_on_drop() {
    let fx = fx();
    let s = fx.scratch();
    let path = s.path().to_path_buf();
    assert!(path.exists());
    drop(s);
    assert!(!path.exists());
}

fn dead_pid() -> i32 {
    (3_900_000..4_190_000)
        .find(|pid| {
            // SAFETY: signal 0 only asks whether the pid exists.
            unsafe {
                libc::kill(*pid, 0) == -1
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            }
        })
        .unwrap()
}

#[test]
fn sweep_dead_pid_and_24h_max_64() {
    let dir = tempfile::tempdir().unwrap();
    let (dead, live) = (dead_pid(), std::process::id());
    let mk = |name: String| {
        let p = dir.path().join(name);
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("config"), "x").unwrap();
        p
    };
    let gone = mk(format!("gitnet-{dead}-1-aa"));
    let kept = mk(format!("gitnet-{live}-1-aa"));
    let other = mk("something-else".to_owned());
    let old = mk(format!("gitnet-{live}-2-bb"));
    let day = Duration::from_secs(25 * 3600);
    std::fs::File::open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - day)
        .unwrap();
    assert_eq!(sweep_stale(dir.path()), 2);
    assert!(!gone.exists() && !old.exists());
    assert!(
        kept.exists() && other.exists(),
        "a live pid or a foreign name was removed"
    );
    for n in 0..70 {
        mk(format!("gitnet-{dead}-{n}-cc"));
    }
    assert_eq!(sweep_stale(dir.path()), 64);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2 + 6);
}

#[test]
fn refuses_chained_alternates_notice() {
    let fx = fx();
    let info = fx.work.join(".git/objects/info");
    std::fs::create_dir_all(&info).unwrap();
    std::fs::write(info.join("alternates"), "/elsewhere/objects\n").unwrap();
    let r = NetScratch::create(
        &fx.ctx().scratch_parent,
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    let fault = r.err().unwrap();
    assert!(matches!(fault, NetFault::ChainedAlternates), "{fault:?}");
    assert!(
        fault
            .notice(&fx.url(), RemoteOp::Fetch, "main", fx.ctx().timeout)
            .contains("alternates")
    );
}

#[test]
fn refuses_symlinked_objects() {
    let fx = fx();
    let objects = fx.work.join(".git/objects");
    let moved = fx.sb.path("moved-objects");
    std::fs::rename(&objects, &moved).unwrap();
    std::os::unix::fs::symlink(&moved, &objects).unwrap();
    let r = NetScratch::create(
        &fx.ctx().scratch_parent,
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(matches!(r.err().unwrap(), NetFault::SymlinkedObjects));
}

#[test]
fn refuses_objects_outside_common() {
    let fx = fx();
    // A common dir reached through a linked parent: objects resolve elsewhere.
    let real = fx.sb.path("elsewhere");
    std::fs::create_dir_all(real.join("objects")).unwrap();
    let common = fx.sb.path("via-link");
    std::os::unix::fs::symlink(fx.work.join(".git"), &common).unwrap();
    let ok = NetScratch::create(
        &fx.ctx().scratch_parent,
        &fx.ctx().writable,
        &common,
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(
        matches!(ok.err().unwrap(), NetFault::ObjectsOutside),
        "the common dir must be given canonical (from the canonical root)"
    );
    let missing = NetScratch::create(
        &fx.ctx().scratch_parent,
        &fx.ctx().writable,
        &real.join("nope"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(matches!(missing.err().unwrap(), NetFault::ObjectsOutside));
    let r = NetScratch::create(
        &fx.ctx().scratch_parent,
        &fx.ctx().writable,
        Path::new("rel/.git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(matches!(r.err().unwrap(), NetFault::Path(_)));
}

// --- the git behaviours the design assumes (2.3) ---

// A3: a global `includeIf gitdir:` for the real repo does not match the scratch.
#[test]
fn a3_includeif_gitdir_does_not_match_scratch() {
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
    let s = fx.scratch();
    let git_dir = format!("--git-dir={}", s.path().display());
    let scratch = fx
        .sb
        .run(fx.sb.dir.path(), &[&git_dir, "config", "lbx.matched"], &env);
    assert!(!scratch.status.success() && scratch.stdout.is_empty());
}

// A4 and A10: a fetch leaves the alternates file and the real objects alone and
// stores what it downloads in the scratch; the bare scratch pushes a raw sha
// whose objects only the alternates hold.
#[tokio::test]
async fn a4_fetch_leaves_alternates_file_objects_only_in_scratch() {
    let fx = fx();
    let s = fx.scratch();
    let (alt_before, real_before) = (
        tree(&s.path().join("objects/info")),
        tree(&fx.work.join(".git/objects")),
    );
    let done = fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    assert_eq!(done.ended.exit, Some(0), "{}", text(&done));
    assert_eq!(tree(&s.path().join("objects/info")), alt_before);
    assert_eq!(tree(&fx.work.join(".git/objects")), real_before);
    let fetched = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&fetched).trim(), fx.c1);
    let packs = tree(&s.path().join("objects"))
        .iter()
        .filter(|(p, _)| p.starts_with("pack") || p.components().count() == 2)
        .count();
    assert!(packs > 0, "nothing was stored in the scratch");
}

#[tokio::test]
async fn a10_bare_pushes_raw_sha_from_alternates() {
    let fx = fx();
    fx.sb.git(&fx.work, &["checkout", "-q", "-b", "feat"]);
    let c2 = fx.sb.commit(&fx.work, "c2");
    let s = fx.scratch();
    let branch = check_push_branch("feat", &[]).unwrap();
    let done = fx.run(&s, push_argv(s.safe(), &c2, &branch).unwrap()).await;
    assert_eq!(done.ended.exit, Some(0), "{}", text(&done));
    assert_eq!(parse_push_porcelain(&text(&done)), Some(PushResult::Pushed));
    assert_eq!(fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]), c2);
}

// A5: by default git starts a child `git for-each-ref` in the alternate; the
// forced `core.alternateRefsCommand=true` stops it.
#[test]
fn a5_default_alternate_refs_starts_child_and_true_stops_it() {
    let fx = fx();
    let s = fx.scratch();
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
    let s = fx.scratch();
    let fetch = fx.run(&s, get_url_argv(s.safe(), false)).await;
    let push = fx.run(&s, get_url_argv(s.safe(), true)).await;
    let tail = fx.remote.display().to_string();
    assert_eq!(text(&fetch).trim(), format!("https://mirror.invalid{tail}"));
    assert_eq!(text(&push).trim(), format!("ssh://git@push.invalid{tail}"));
}

// A14: a global credential helper applies in the scratch under the hardening.
#[tokio::test]
async fn a14_global_credential_helper_applies_in_scratch() {
    let fx = fx();
    let global = fx.sb.home().join(".gitconfig");
    std::fs::write(
        &global,
        "[credential]\n\thelper = \"!f() { echo username=lbx; echo password=AAAAAAAA; }; f\"\n",
    )
    .unwrap();
    let s = fx.scratch();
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
    let s = fx.scratch();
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
    let s = fx.scratch();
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
        NetFailure::NoSpace,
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
    let ssh = Path::new("/usr/bin/ssh");
    if !ssh.exists() {
        eprintln!("SKIP: no /usr/bin/ssh");
        return;
    }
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
    let s = fx.scratch();
    assert_eq!(
        fx.run(&s, fetch_argv(s.safe(), "main").unwrap())
            .await
            .ended
            .exit,
        Some(0)
    );
    let sha = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&sha).trim(), fx.c1);
    let listed = fx.run(&s, ls_remote_argv(s.safe())).await;
    assert!(
        text(&listed).contains("ref: refs/heads/main\tHEAD"),
        "{}",
        text(&listed)
    );
}

#[tokio::test]
async fn fake_ssh_push_end_to_end() {
    let fx = fx();
    fx.sb.git(&fx.work, &["checkout", "-q", "-b", "feat"]);
    let c2 = fx.sb.commit(&fx.work, "c2");
    let s = fx.scratch();
    let branch = check_push_branch("feat", &[]).unwrap();
    let done = fx.run(&s, push_argv(s.safe(), &c2, &branch).unwrap()).await;
    assert_eq!(
        parse_push_porcelain(&text(&done)),
        Some(PushResult::Pushed),
        "{}",
        text(&done)
    );
    assert_eq!(fx.sb.git(&fx.remote, &["rev-parse", "refs/heads/feat"]), c2);
}

#[tokio::test]
async fn fake_ssh_records_argv_env() {
    let fx = fx();
    let s = fx.scratch();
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

#[tokio::test]
async fn fake_ssh_host_key_failure_notice() {
    let fx = fx();
    std::fs::write(
        &fx.ssh,
        "#!/bin/sh\necho 'Host key verification failed.' >&2\nexit 255\n",
    )
    .unwrap();
    let s = fx.scratch();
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
    let s = fx.scratch();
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
    fx.sb.git(&fx.work, &["checkout", "-q", "-b", "feat"]);
    let c2 = fx.sb.commit(&fx.work, "c2");
    let before = tree(&fx.work.join(".git"));
    let s = fx.scratch();
    fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    let branch = check_push_branch("feat", &[]).unwrap();
    fx.run(&s, push_argv(s.safe(), &c2, &branch).unwrap()).await;
    assert_eq!(tree(&fx.work.join(".git")), before);
}

#[tokio::test]
async fn net_step_cwd_and_paths_in_scratch() {
    let fx = fx();
    let s = fx.scratch();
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
    fx.sb.git(&fx.work, &["checkout", "-q", "-b", "feat"]);
    let head = fx.sb.git(&fx.work, &["rev-parse", "HEAD"]);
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
    let s = fx.scratch();
    let fetched = fx.run(&s, fetch_argv(s.safe(), "main").unwrap()).await;
    assert_eq!(fetched.ended.exit, Some(0), "{}", text(&fetched));
    let sha = fx.run(&s, fetched_sha_argv(s.safe())).await;
    assert_eq!(text(&sha).trim(), fx.c1);
    let branch = check_push_branch("feat", &[]).unwrap();
    let pushed = fx
        .run(&s, push_argv(s.safe(), &head, &branch).unwrap())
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
    let s = fx.scratch();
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
    let s = fx.scratch();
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
    let s = fx.scratch();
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
    let ssh = PathBuf::from("/usr/bin/ssh");
    if !ssh.exists() {
        eprintln!("SKIP: no /usr/bin/ssh");
        return;
    }
    let fx = fx();
    // ssh reads the config of the passwd home, not $HOME: the context names a
    // sandbox file, which becomes `-F` of both `ssh -G` and the connection.
    let config = fx.sb.path("ssh_config");
    std::fs::write(&config, "Host evil.example.com\n\tHostName 127.0.0.1\nHost fine.example.com\n\tHostName real.example.net\n").unwrap();
    let mut ctx = fx.ctx();
    ctx.setup.ssh = ssh;
    ctx.setup.ssh_config = Some(config);
    let s = fx.scratch();
    let evil = check_url("ssh://git@evil.example.com/o/r.git").unwrap();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &evil).await;
    assert!(
        matches!(r, Err(NetFault::Url(UrlError::IpLiteral))),
        "{r:?}"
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
    let s = fx.scratch();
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
// config) would be tried next to ours, so the scratch file must be the only one.
#[tokio::test]
async fn scratch_config_is_the_only_url_source() {
    let fx = fx();
    let s = fx.scratch();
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
    let s = fx.scratch();
    assert!(origins_ok(&fx.ctx(), &fx.read(), &s, None).await.is_ok());
    let planted = fx.work.join("evil.cfg");
    std::fs::write(&planted, "[core]\n\tsshCommand = x\n").unwrap();
    let global = fx.sb.home().join(".gitconfig");
    std::os::unix::fs::symlink(&planted, &global).unwrap();
    let r = origins_ok(&fx.ctx(), &fx.read(), &s, None).await;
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
    let r = origins_ok(&fx.ctx(), &fx.read(), &s, None).await;
    assert!(
        matches!(r, Err(NetFault::Origin(OriginError::Writable))),
        "{r:?}"
    );
}

// --- the jailed import (A17) ---

// A17 (partly): the import reads the scratch and needs nothing else of it. The
// jail itself is stood in by a script here (as in the other git tests), so
// what is checked is the rule the jail gets (the scratch read-only, never
// writable) and that the import works with exactly that.
#[test]
fn a17_import_rules_grant_the_scratch_read_only() {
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
    };
    let scratch = PathBuf::from("/run/user/1000/lazarobox-run/gitnet-1-0-a");
    let dirs = Dirs {
        ro: vec![scratch.clone()],
        rw: vec![PathBuf::from("/home/u/proj/.git")],
    };
    let spec = jail_spec(&layout, &|_| None, &dirs, Path::new("/home/u/.config")).unwrap();
    assert!(spec.ro.contains(&scratch) && !spec.rw.contains(&scratch));
    assert!(!spec.rwx.contains(&scratch));
}

#[tokio::test]
async fn import_brings_the_fetched_commit_into_the_real_repo() {
    // The root must be outside /tmp (the jail refuses it): a folder inside the
    // worktree, removed on drop. HOME is a folder in it, never the real one.
    let Ok(base) = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")) else {
        eprintln!("SKIP import test: cannot make a folder inside the worktree");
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
        scratch_parent: base_path.join("run"),
        timeout: Duration::from_secs(60),
        fsize: 64 * 1024 * 1024,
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
    let scratch = NetScratch::create(
        &net.scratch_parent,
        &net.writable,
        &root.join(".git"),
        false,
        &url,
        None,
        &[],
    )
    .unwrap();
    let fetched = net_run(
        &net,
        &read,
        &scratch,
        fetch_argv(scratch.safe(), "main").unwrap(),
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
    let ran = match import(&ctx, &repo, &scratch, "main", &read).await {
        Ok(ran) => ran,
        Err(NetFault::Jail(Fault::Spec(_))) => {
            eprintln!("SKIP import test: git is not in a system place here");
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

// --- review gate: the files ssh and git read, and the scratch itself ---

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
        assert!(matches!(r, Err(NetFault::Config(_))), "{name}: {r:?}");
    }
    let dir_link = fx.sb.path("dirlink");
    link(&work, &dir_link);
    let r = vet_files(&[dir_link.join(".gitconfig")], &writable);
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
}

#[test]
fn ssh_config_files_follow_includes_and_the_system_dir() {
    let fx = fx();
    let home = fx.sb.path("pw-home/.ssh");
    std::fs::create_dir_all(home.join("conf.d")).unwrap();
    let system = fx.sb.path("etc-ssh");
    std::fs::create_dir_all(system.join("ssh_config.d")).unwrap();
    std::fs::write(system.join("ssh_config"), "Include ssh_config.d/*.conf\n").unwrap();
    std::fs::write(system.join("ssh_config.d/10.conf"), "").unwrap();
    let main = home.join("config");
    std::fs::write(
        &main,
        "Include conf.d/*\nInclude /abs/extra.cfg\nInclude ~/other\n# Include nope\nHost x\n",
    )
    .unwrap();
    std::fs::write(home.join("conf.d/a"), "Include deeper\n").unwrap();
    std::fs::write(home.join("conf.d/deeper"), "").unwrap();
    let files = ssh_config_files(Some(&main), &system);
    let has = |p: PathBuf| assert!(files.contains(&p), "{p:?} missing in {files:?}");
    has(main.clone());
    has(system.join("ssh_config"));
    has(system.join("ssh_config.d/10.conf"));
    has(home.join("conf.d/a"));
    has(home.join("conf.d/deeper"));
    has(PathBuf::from("/abs/extra.cfg"));
    assert!(!files.iter().any(|f| f.ends_with("nope")));
    let loop_cfg = home.join("loop");
    std::fs::write(&loop_cfg, "Include loop\n").unwrap();
    assert!(
        ssh_config_files(Some(&loop_cfg), &system).len() < 20,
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
    let files = files_named_by(text);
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
    let s = fx.scratch();
    let before = fx.log();
    let r = check_resolved_host(&ctx, &fx.read(), &s, &fx.url()).await;
    assert!(matches!(r, Err(NetFault::Config(_))), "{r:?}");
    assert!(!marker.exists(), "the planted ProxyCommand ran");
    assert_eq!(fx.log(), before, "ssh was started before the vetting");
}

#[tokio::test]
async fn ssh_g_output_with_a_proxy_or_a_writable_known_hosts_is_refused() {
    let fx = fx();
    let s = fx.scratch();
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
    let s = fx.scratch();
    let mut ctx = fx.ctx();
    ctx.setup.writable = vec![std::fs::canonicalize(&fx.work).unwrap()];
    ctx.setup.passwd_home = Some(fx.sb.home());
    assert!(
        origins_ok(&ctx, &fx.read(), &s, Some(&fx.sb.home()))
            .await
            .is_ok()
    );
    ctx.setup.passwd_home = Some(ctx.setup.writable[0].clone());
    let r = origins_ok(&ctx, &fx.read(), &s, Some(&fx.sb.home())).await;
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

// A-W4/B-W4: the objects folder is checked again before every unjailed call.
#[tokio::test]
async fn net_run_rechecks_alternates_and_the_objects_and_pack_identity() {
    let fx = fx();
    let s = fx.scratch();
    let argv = || fetched_sha_argv(s.safe());
    assert!(
        net_run(&fx.ctx(), &fx.read(), &s, argv()).await.is_ok(),
        "control"
    );
    let objects = fx.work.join(".git/objects");
    // the pack folder swapped for a link
    let pack = objects.join("pack");
    std::fs::rename(&pack, fx.sb.path("old-pack")).unwrap();
    link(&fx.sb.path("elsewhere"), &pack);
    assert!(matches!(
        net_run(&fx.ctx(), &fx.read(), &s, argv()).await,
        Err(NetFault::SymlinkedObjects)
    ));
    std::fs::remove_file(&pack).unwrap();
    std::fs::rename(fx.sb.path("old-pack"), &pack).unwrap();
    // an alternates file of its own
    std::fs::create_dir_all(objects.join("info")).unwrap();
    std::fs::write(objects.join("info/alternates"), "/x\n").unwrap();
    assert!(matches!(
        net_run(&fx.ctx(), &fx.read(), &s, argv()).await,
        Err(NetFault::ChainedAlternates)
    ));
    std::fs::remove_file(objects.join("info/alternates")).unwrap();
    assert!(net_run(&fx.ctx(), &fx.read(), &s, argv()).await.is_ok());
    // the objects folder swapped for another one (a new inode)
    let moved = fx.sb.path("old-objects");
    std::fs::rename(&objects, &moved).unwrap();
    std::fs::create_dir(&objects).unwrap();
    assert!(matches!(
        net_run(&fx.ctx(), &fx.read(), &s, argv()).await,
        Err(NetFault::ObjectsOutside)
    ));
}

// A-W4/B-S4: where the scratch folders live must be ours and private.
#[test]
fn scratch_parent_must_be_a_private_real_directory_of_ours() {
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
    // create makes the parent when it is missing, private, and refuses a loose one.
    let made = NetScratch::create(
        &fx.sb.path("fresh"),
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(made.is_ok());
    assert_eq!(
        std::fs::metadata(fx.sb.path("fresh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let loose = NetScratch::create(
        &parent,
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(matches!(loose.err().unwrap(), NetFault::Parent));
}

// A-W5/B-S5: a scratch folder that a live run holds is never swept.
#[test]
fn sweep_leaves_a_locked_scratch_alone() {
    let fx = fx();
    let s = fx.scratch();
    let parent = s.path().parent().unwrap().to_path_buf();
    let stale = parent.join(format!("gitnet-{}-9-zz", dead_pid()));
    std::fs::create_dir(&stale).unwrap();
    let held = hold_lock(&stale);
    assert_eq!(
        sweep_stale(&parent),
        0,
        "a locked folder with a dead pid name"
    );
    assert!(stale.exists());
    drop(held);
    // The lock is an flock on the open file description, which a process that a
    // parallel test forks inherits until it execs: the folder stays locked for a
    // moment after `held` is dropped, so the sweep is retried (up to 2 s).
    let swept = (0..100).find_map(|_| {
        let n = sweep_stale(&parent);
        std::thread::sleep(Duration::from_millis(20));
        (n > 0).then_some(n)
    });
    assert_eq!(swept, Some(1));
    assert!(s.path().exists(), "the live scratch is untouched");
}

// A-W1/B-W6: the scratch parent is outside every folder a worker can write, as
// the real jail rules grant them, so no exemption is needed for its config.
#[tokio::test]
async fn scratch_parent_is_outside_every_jail_grant_and_origins_ok_passes() {
    use crate::core::ai::toolchain::{Layout, Vars};
    use crate::core::ai::tools::allow::Program;
    use crate::runtime::tools::git::jail_spec;
    let fx = fx();
    let root = std::fs::canonicalize(&fx.work).unwrap();
    let layout = Layout {
        tool: Program::Cargo,
        home: fx.sb.home(),
        root: root.clone(),
        program: git_path(),
        tmp: fx.sb.path("jail-tmp"),
        vars: Vars::default(),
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
        eprintln!("SKIP: git is not in a system place here");
        return;
    };
    let granted: Vec<PathBuf> = spec.rwx.iter().chain(&spec.rw).cloned().collect();
    let s = fx.scratch();
    assert!(
        !granted.iter().any(|g| s.path().starts_with(g)),
        "{granted:?}"
    );
    let mut ctx = fx.ctx();
    ctx.setup.writable = granted;
    ctx.setup.passwd_home = Some(fx.sb.home());
    assert!(
        origins_ok(&ctx, &fx.read(), &s, Some(&fx.sb.home()))
            .await
            .is_ok()
    );
}

// Env values that name a file or a socket may not lead into a worker place.
#[tokio::test]
async fn env_paths_inside_a_writable_place_are_refused() {
    let fx = fx();
    let s = fx.scratch();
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

/// Holds the scratch lock of `dir` until the returned file is dropped.
fn hold_lock(dir: &Path) -> std::fs::File {
    let file = std::fs::File::open(dir).unwrap();
    assert!(lock(&file), "the lock was already held");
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
    let s = fx.scratch();
    let (ctx, read) = (fx.ctx(), fx.read());
    let vetted = vet(&ctx, &read, &s, RemoteOp::Fetch, None).await.unwrap();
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
    let s = fx.scratch();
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
        let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None).await;
        assert!(matches!(r, Err(NetFault::LocalHost(_))), "{ip}: {r:?}");
    }
    // an address of this machine's own interfaces, public as it looks
    let mut own = Fake::all(&["198.51.100.20"]);
    own.own = vec!["198.51.100.20".parse().unwrap()];
    let r = vet(
        &with_resolver(&fx, own),
        &fx.read(),
        &s,
        RemoteOp::Fetch,
        None,
    )
    .await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))));
    // one local address among public ones refuses the host
    let mixed = Fake::all(&["203.0.113.7", "10.0.0.1"]);
    let r = vet(
        &with_resolver(&fx, mixed),
        &fx.read(),
        &s,
        RemoteOp::Fetch,
        None,
    )
    .await;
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
    let s = fx.scratch();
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
    let ctx = with_resolver(&fx, resolver);
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None)
            .await
            .is_ok()
    );
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Push, None).await;
    assert!(matches!(r, Err(NetFault::LocalHost(_))), "{r:?}");
    let ok = vet(&fx.ctx(), &fx.read(), &s, RemoteOp::Push, None)
        .await
        .unwrap();
    assert_eq!(ok.push_url().unwrap().host(), "push.example.com");
}

#[tokio::test]
async fn a_step_needs_a_token_of_its_own_scratch_and_a_push_token_to_push() {
    let fx = fx();
    let (a, b) = (fx.scratch(), fx.scratch());
    let (ctx, read) = (fx.ctx(), fx.read());
    let vetted = vet(&ctx, &read, &a, RemoteOp::Fetch, None).await.unwrap();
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

#[test]
fn walk_past_the_cap_has_its_own_failure_and_entry_errors_are_not_skipped() {
    let fx = fx();
    let objects = fx.work.join(".git/objects");
    let r = walk_objects(&objects, 2);
    assert!(
        matches!(r, Err(NetFault::Failed(NetFailure::ObjectsTooMany))),
        "{r:?}"
    );
    let notice = NetFault::Failed(NetFailure::ObjectsTooMany).notice(
        &fx.url(),
        RemoteOp::Fetch,
        "main",
        fx.ctx().timeout,
    );
    assert!(
        notice.contains("object store") && !notice.contains("too long"),
        "{notice}"
    );
    assert!(walk_objects(&objects, 500_000).is_ok());
}

/// Puts a folder's mode back when it goes out of scope, even on a panic.
struct Restore(PathBuf);

impl Drop for Restore {
    fn drop(&mut self) {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        let _ = std::fs::set_permissions(&self.0, mode);
    }
}

// A folder that cannot be listed is an error, not an empty one.
#[test]
fn an_unlistable_folder_is_an_error_not_an_empty_one() {
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("SKIP: root can list a folder with mode 000");
        return;
    }
    let fx = fx();
    let objects = fx.work.join(".git/objects");
    let locked = objects.join("zz");
    std::fs::create_dir(&locked).unwrap();
    let _restore = Restore(locked.clone());
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    assert!(
        std::fs::read_dir(&locked).is_err(),
        "the folder is listable"
    );
    let r = walk_objects(&objects, 500_000);
    assert!(matches!(r, Err(NetFault::Io(_))), "{r:?}");
}

#[test]
fn an_alternates_path_that_cannot_be_read_is_not_taken_as_absent() {
    let fx = fx();
    let objects = fx.work.join(".git/objects");
    std::fs::remove_dir_all(objects.join("info")).unwrap();
    std::fs::write(objects.join("info"), "a file where a folder should be").unwrap();
    let r = identity_of(&objects);
    assert!(matches!(r, Err(NetFault::Io(_))), "{r:?}");
}

#[tokio::test]
async fn vet_walks_objects_for_links_once() {
    let fx = fx();
    let s = fx.scratch();
    link(
        &fx.sb.path("elsewhere"),
        &fx.work.join(".git/objects/ab-link"),
    );
    let r = vet(&fx.ctx(), &fx.read(), &s, RemoteOp::Fetch, None).await;
    assert!(matches!(r, Err(NetFault::SymlinkedObjects)), "{r:?}");
}

#[tokio::test]
async fn exec_refuses_git_ssh_and_ssh_config_in_a_writable_place() {
    let fx = fx();
    let s = fx.scratch();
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

#[test]
fn create_refuses_a_scratch_parent_in_a_writable_place() {
    let fx = fx();
    let parent = fx.work.join("scratches");
    let r = NetScratch::create(
        &parent,
        &fx.ctx().writable,
        &fx.work.join(".git"),
        false,
        &fx.url(),
        None,
        &[],
    );
    assert!(matches!(r, Err(NetFault::Config(_))), "{:?}", r.err());
}

// --- review round 2 (S1e) ---

/// Global git config that turns the scratch URL into https ones: pull and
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
    let (s, ctx) = (fx.scratch(), fx.ctx());
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None)
            .await
            .is_ok(),
        "control"
    );
    for name in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        let read = read_with(&fx, name, "http://proxy.invalid:3128");
        let r = vet(&ctx, &read, &s, RemoteOp::Fetch, None).await;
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
        let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None).await;
        assert!(
            matches!(r, Err(NetFault::Failed(NetFailure::ProxySet))),
            "{config}: {r:?}"
        );
    }
    https_global(&fx, "[http]\n\tproxy =\n");
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None)
            .await
            .is_ok(),
        "empty means none"
    );
    // an ssh target does not go through an https proxy
    std::fs::write(fx.sb.home().join(".gitconfig"), "").unwrap();
    let read = read_with(&fx, "HTTPS_PROXY", "http://proxy.invalid:3128");
    assert!(vet(&ctx, &read, &s, RemoteOp::Fetch, None).await.is_ok());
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
    let s = fx.scratch();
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
    let s = fx.scratch();
    vet(&fx.ctx(), &fx.read(), &s, RemoteOp::Fetch, None)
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
    let ssh = PathBuf::from("/usr/bin/ssh");
    if !ssh.exists() {
        eprintln!("SKIP: no /usr/bin/ssh");
        return;
    }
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
    let s = NetScratch::create(
        &ctx.scratch_parent,
        &ctx.writable,
        &fx.work.join(".git"),
        false,
        &url,
        None,
        &[],
    )
    .unwrap();
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None).await;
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
    let s = NetScratch::create(
        &ctx.scratch_parent,
        &ctx.writable,
        &fx.work.join(".git"),
        false,
        &url,
        None,
        &[],
    )
    .unwrap();
    let vetted = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None)
        .await
        .unwrap();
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

// Item 4: the objects window between `vet` and each step.
#[tokio::test]
async fn objects_changed_after_vet_is_refused_and_push_walks_again() {
    let fx = fx();
    let objects = fx.work.join(".git/objects");
    std::fs::create_dir(objects.join("zz")).unwrap();
    let (s, ctx, read) = (fx.scratch(), fx.ctx(), fx.read());
    let vetted = vet(&ctx, &read, &s, RemoteOp::Push, None).await.unwrap();
    assert!(
        fetch(&ctx, &read, &s, &vetted, "main").await.is_ok(),
        "control"
    );
    // a link planted deep, in a folder the cheap window does not watch
    link(&fx.sb.path("elsewhere"), &objects.join("zz/ab-link"));
    assert!(fetch(&ctx, &read, &s, &vetted, "main").await.is_ok());
    let branch = check_push_branch("feat/x", &[]).unwrap();
    let sha = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";
    let r = push(&ctx, &read, &s, &vetted, sha, &branch).await;
    assert!(matches!(r, Err(NetFault::SymlinkedObjects)), "{r:?}");
    std::fs::remove_file(objects.join("zz/ab-link")).unwrap();
    // a change of the folders it does watch (here: a file in `pack`)
    std::thread::sleep(Duration::from_millis(30));
    std::fs::write(objects.join("pack/tmp_new"), "x").unwrap();
    let r = fetch(&ctx, &read, &s, &vetted, "main").await;
    assert!(matches!(r, Err(NetFault::ObjectsChanged)), "{r:?}");
    std::thread::sleep(Duration::from_millis(30));
    std::fs::create_dir(objects.join("info")).ok();
    std::fs::write(objects.join("info/note"), "x").unwrap();
    let r = fetch(&ctx, &read, &s, &vetted, "main").await;
    assert!(matches!(r, Err(NetFault::ObjectsChanged)), "{r:?}");
}

#[tokio::test]
async fn vet_refuses_an_object_store_past_the_entry_cap_with_its_own_failure() {
    let fx = fx();
    let mut s = fx.scratch();
    s.walk_cap = 2;
    let r = vet(&fx.ctx(), &fx.read(), &s, RemoteOp::Fetch, None).await;
    assert!(
        matches!(r, Err(NetFault::Failed(NetFailure::ObjectsTooMany))),
        "{r:?}"
    );
}

// Item 5a: a concurrent gc removes entries; that is not an error.
#[test]
fn a_vanished_entry_is_not_an_error_but_every_other_error_is() {
    let fx = fx();
    assert_eq!(gone(Ok(3)).unwrap(), Some(3));
    assert!(
        gone(Err::<(), _>(io::Error::from(io::ErrorKind::NotFound)))
            .unwrap()
            .is_none()
    );
    assert!(
        gone(Err::<(), _>(io::Error::from(
            io::ErrorKind::PermissionDenied
        )))
        .is_err()
    );
    assert!(walk_objects(&fx.work.join(".git/objects/vanished"), 10).is_ok());
}

// Item 5b: a lookup that timed out is its own failure, and sent nothing.
#[tokio::test]
async fn a_dns_timeout_is_its_own_failure_and_never_says_a_push_may_have_gone_out() {
    let fx = fx();
    let s = fx.scratch();
    let mut slow = Fake::public();
    slow.delay = Duration::from_millis(2500);
    let mut ctx = with_resolver(&fx, slow);
    ctx.setup.timeout = Duration::from_secs(1);
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Push, None).await;
    let Err(fault) = r else { panic!("{r:?}") };
    assert!(
        matches!(fault, NetFault::Failed(NetFailure::LookupTimeout)),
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
    let s = fx.scratch();
    https_global(&fx, "");
    let mut resolver = Fake::public();
    resolver.named.push((
        "push.example.com".to_owned(),
        vec!["10.0.0.1".parse().unwrap()],
    ));
    let ctx = with_resolver(&fx, resolver);
    let Err(fault) = vet(&ctx, &fx.read(), &s, RemoteOp::Push, None).await else {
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
    let Err(fault) = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None).await else {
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
    let s = fx.scratch();
    let r = vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None).await;
    assert!(matches!(r, Err(NetFault::NoPin)), "{r:?}");
    // an ssh target does not need it
    std::fs::write(fx.sb.home().join(".gitconfig"), "").unwrap();
    assert!(
        vet(&ctx, &fx.read(), &s, RemoteOp::Fetch, None)
            .await
            .is_ok()
    );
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
    let (s, read) = (fx.scratch(), fx.read());
    let vetted = vet(&ctx, &read, &s, RemoteOp::Push, None).await.unwrap();
    fetch(&ctx, &read, &s, &vetted, "main").await.unwrap();
    ls_remote(&ctx, &read, &s, &vetted).await.unwrap();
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
