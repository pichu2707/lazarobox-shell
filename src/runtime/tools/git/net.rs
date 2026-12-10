//! The network step of remote git (#973): the only git that runs outside the
//! jail. It runs against a scratch bare repo that lazarobox writes byte by
//! byte, never in the user's repo, with an environment rebuilt from an
//! allowlist (`remote::env`) and the forced `-c` settings of `remote`.
//! Everything that touches the user's repo (the import of the fetched
//! objects) goes through the jail like any git call.

pub mod guard;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write as _};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{Ctx, Dirs, Fault, Ran, Repo, jailed};
use crate::core::ai::tools::git::remote::env::{
    Ssh, check_net_env, net_env, ssh_g_args, supports_known_hosts_command,
};
use crate::core::ai::tools::git::remote::notice::{NetFailure, classify};
use crate::core::ai::tools::git::remote::url::{RemoteUrl, Scheme, UrlError, check_url, host_ok};
use crate::core::ai::tools::git::remote::{
    OriginError, Refusal, RemoteOp, SafePath, check_origins, get_url_argv, import_argv,
    origins_argv, scratch_files,
};
use crate::runtime::tools::runner::{Done, Run, spawn_net};
use crate::runtime::tools::scratch::Scratch;
use guard::{
    check_parent, check_ssh_g, files_named_by, git_config_files, git_version_ok, passwd_home,
    ssh_config_files, vet_files,
};

type Read<'a> = &'a (dyn Fn(&str) -> Option<OsString> + Sync);

/// Stale scratch folders removed per sweep, and how old a live pid's is.
const SWEEP_MAX: usize = 64;
const STALE_AFTER: Duration = Duration::from_secs(24 * 3600);
/// The folders a bare repo needs, empty (no hook can be in `hooks`).
const EMPTY_DIRS: [&str; 4] = ["hooks", "refs/heads", "refs/lbx", "objects/pack"];

/// What the network step needs. Every path is canonical.
#[derive(Clone, Debug)]
pub struct NetCtx {
    pub git: PathBuf,
    pub ssh: PathBuf,
    /// Whether `ssh -V` said OpenSSH 8.5 or later ([`ssh_known_hosts_command`]).
    pub known_hosts_command: bool,
    /// The vetted ssh config file (`-F`); `None` reads `/dev/null`.
    pub ssh_config: Option<PathBuf>,
    /// Where each scratch repo is made (private, outside any worker grant).
    pub scratch_parent: PathBuf,
    pub timeout: Duration,
    /// `RLIMIT_FSIZE` of the step, in bytes.
    pub fsize: u64,
    /// Every place a worker can write, as the jail grants them (the root, the
    /// git dirs, the caches and the run's temp dir). The scratch parent is NOT
    /// one of them: no worker rule reaches it, so its config needs no
    /// exemption. No config file, `PATH` entry or socket may lead into these.
    pub writable: Vec<PathBuf>,
    /// The home of the user in the password database (`None`: look it up).
    pub passwd_home: Option<PathBuf>,
}

/// Why a step was refused or failed.
#[derive(Debug)]
pub enum NetFault {
    Io(io::Error),
    Jail(Fault),
    Path(Refusal),
    Url(UrlError),
    Origin(OriginError),
    Env(String),
    /// A config file, socket or known-hosts file in a place a worker can write.
    Config(PathBuf),
    /// `ssh -G` says ssh would run a proxy, a local command or a provider.
    SshOption(String),
    GitTooOld,
    /// The scratch parent is not a private real directory of ours.
    Parent,
    /// The real repo has its own `objects/info/alternates`.
    ChainedAlternates,
    SymlinkedObjects,
    ObjectsOutside,
    /// `get-url` gave no value or more than one: the scratch file must be the
    /// only source of the URL (`remote.<name>.url` is multi-valued).
    ManyUrls,
    TooLong,
    Failed(NetFailure),
}

impl NetFault {
    /// The notice for the user and the model.
    pub fn notice(&self, url: &RemoteUrl, op: RemoteOp, branch: &str) -> String {
        let fixed = match self {
            Self::Failed(failure) => return failure.notice(url, op, branch),
            Self::Path(why) => why.reason(),
            Self::Url(why) => why.reason(),
            Self::ChainedAlternates => {
                "this repository borrows objects from another one (objects/info/alternates): remote git refuses that"
            }
            Self::SymlinkedObjects => {
                "the objects folder of this repository is a link: remote git refuses it"
            }
            Self::ObjectsOutside => {
                "the objects folder is not inside the git directory: remote git refuses it"
            }
            Self::Origin(_) => {
                "a git config file that a worker could write would be read: remote git refuses it"
            }
            Self::ManyUrls => "origin does not resolve to exactly one URL: remote git refuses it",
            Self::Env(_) => "the environment of the network step was refused",
            Self::Config(_) => {
                "a config file, socket or known-hosts file that a worker could write would be used: remote git refuses it"
            }
            Self::SshOption(_) => {
                "your ssh config sets a proxy, a local command or a key provider: remote git refuses it until you opt in"
            }
            Self::GitTooOld => {
                "this git is older than the one remote git was checked on (2.32): remote git refuses it"
            }
            Self::Parent => {
                "the folder for the network step is not private to you: remote git refuses it"
            }
            Self::TooLong => "the output of the network step was too long to read",
            Self::Io(_) | Self::Jail(_) => "the network step could not be started",
        };
        fixed.to_owned()
    }
}

impl From<io::Error> for NetFault {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// A scratch bare repo: made fresh, removed when dropped.
#[derive(Debug)]
pub struct NetScratch {
    dir: Scratch,
    safe: SafePath,
    /// Held while the scratch lives: a sweep skips a locked folder.
    _lock: File,
    objects: PathBuf,
    /// `(dev, ino)` of the objects folder when the scratch was made.
    identity: (u64, u64),
}

/// Most entries looked at under `objects/` for a link.
const WALK_MAX: usize = 500_000;

/// The checks on a real `objects` folder: no alternates file of its own, a
/// real directory (never a link), no link anywhere inside it. Returns its
/// `(dev, ino)`.
fn check_objects(objects: &Path) -> Result<(u64, u64), NetFault> {
    let meta = std::fs::symlink_metadata(objects).map_err(|_| NetFault::ObjectsOutside)?;
    if meta.file_type().is_symlink() {
        return Err(NetFault::SymlinkedObjects);
    }
    if !meta.is_dir() {
        return Err(NetFault::ObjectsOutside);
    }
    if std::fs::symlink_metadata(objects.join("info/alternates")).is_ok() {
        return Err(NetFault::ChainedAlternates);
    }
    let (mut stack, mut seen) = (vec![objects.to_path_buf()], 0);
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)?.flatten() {
            seen += 1;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(NetFault::SymlinkedObjects);
            }
            if kind.is_dir() {
                stack.push(entry.path());
            }
            if seen > WALK_MAX {
                return Err(NetFault::TooLong);
            }
        }
    }
    Ok((meta.dev(), meta.ino()))
}

/// Takes the lock of a folder without waiting.
fn lock(file: &File) -> bool {
    // SAFETY: flock on a descriptor this process owns.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

impl NetScratch {
    /// Writes the scratch repo of one call: `HEAD`, `config` (the only place
    /// of the URL), the alternates file pointing at the real object store of
    /// `common` and one ref per `have`. The real repo is refused when its
    /// objects folder is a link or not inside `common`, or when it has an
    /// alternates file of its own (a chained alternate could reach another
    /// repo's objects).
    pub fn create(
        parent: &Path,
        common: &Path,
        sha256: bool,
        url: &RemoteUrl,
        push_url: Option<&RemoteUrl>,
        haves: &[String],
    ) -> Result<Self, NetFault> {
        let common = SafePath::new(common).map_err(NetFault::Path)?;
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|_| NetFault::ObjectsOutside);
        let real_common = real(common.as_path())?;
        if real_common != common.as_path() {
            return Err(NetFault::ObjectsOutside);
        }
        let objects = real_common.join("objects");
        if real(&objects)? != objects {
            let linked =
                std::fs::symlink_metadata(&objects).is_ok_and(|m| m.file_type().is_symlink());
            return Err(if linked {
                NetFault::SymlinkedObjects
            } else {
                NetFault::ObjectsOutside
            });
        }
        let identity = check_objects(&objects)?;
        let safe_objects = SafePath::new(&objects).map_err(NetFault::Path)?;
        let files =
            scratch_files(url, push_url, &safe_objects, sha256, haves).map_err(NetFault::Path)?;
        if parent.exists() {
            check_parent(parent)?;
        }
        sweep_stale(parent);
        let dir = Scratch::unique(parent, "gitnet")?;
        check_parent(parent)?;
        let safe = SafePath::new(dir.path()).map_err(NetFault::Path)?;
        let guard = File::open(dir.path())?;
        if !lock(&guard) || std::fs::metadata(dir.path())?.mode() & 0o077 != 0 {
            return Err(NetFault::Parent);
        }
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap_or(dir.path()))?;
            File::create_new(path)?.write_all(body.as_bytes())?;
        }
        for rel in EMPTY_DIRS {
            std::fs::create_dir_all(dir.path().join(rel))?;
        }
        Ok(Self {
            dir,
            safe,
            _lock: guard,
            objects,
            identity,
        })
    }

    /// Checks the real object store again: the same folder as at creation, no
    /// alternates file of its own, no link inside. Run before every unjailed call.
    pub fn verify(&self) -> Result<(), NetFault> {
        if check_objects(&self.objects)? == self.identity {
            Ok(())
        } else {
            Err(NetFault::ObjectsOutside)
        }
    }

    pub fn path(&self) -> &Path {
        self.dir.path()
    }

    pub fn safe(&self) -> &SafePath {
        &self.safe
    }
}

/// Removes the scratch folders (`gitnet-<pid>-...`) a crash left behind: the
/// pid is gone (`kill(pid, 0)` says ESRCH) or the folder is older than 24 h.
/// At most [`SWEEP_MAX`] per call; returns how many it removed. Links and
/// names of any other shape are left alone.
pub fn sweep_stale(parent: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        if removed == SWEEP_MAX {
            break;
        }
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.strip_prefix("gitnet-"))
            .and_then(|rest| rest.split('-').next())
            .and_then(|pid| pid.parse::<libc::pid_t>().ok())
            .filter(|pid| *pid > 0);
        let Some(pid) = pid else { continue };
        let real_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let free = File::open(entry.path()).is_ok_and(|dir| lock(&dir));
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .is_ok_and(|age| age > STALE_AFTER)
        });
        // SAFETY: signal 0 sends nothing; it only asks whether the pid exists.
        let dead = unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if real_dir && free && (dead || old) && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The text of a finished step, as git printed it (no cleaning: it is parsed).
pub fn raw(done: &Done) -> String {
    String::from_utf8_lossy(&done.capture.bytes()).into_owned()
}

/// Why a step that did not end well ended: its stderr, its status (a signal
/// counts as `128 + n`, so SIGXFSZ reads as a full disk) and the timeout.
pub fn failure_of(done: &Done) -> NetFailure {
    let ended = &done.ended;
    let exit = ended.exit.or(ended.signal.map(|s| 128 + s));
    classify(&raw(done), exit, ended.timed_out)
}

fn succeeded(done: &Done) -> bool {
    done.ended.exit == Some(0) && !done.ended.timed_out
}

/// The output of a step that must have ended well and whole.
fn output(done: &Done) -> Result<String, NetFault> {
    if !succeeded(done) {
        return Err(NetFault::Failed(failure_of(done)));
    }
    if done.capture.truncated() {
        return Err(NetFault::TooLong);
    }
    Ok(raw(done))
}

/// Runs `program` unjailed with the allowlisted environment, checked, in `cwd`.
async fn exec(
    ctx: &NetCtx,
    read: Read<'_>,
    program: &Path,
    argv: Vec<String>,
    cwd: &Path,
) -> Result<Done, NetFault> {
    let ssh = Ssh {
        path: &ctx.ssh,
        known_hosts_command: ctx.known_hosts_command,
        config: ctx.ssh_config.as_deref(),
    };
    let env = net_env(read, ssh, &ctx.writable).map_err(NetFault::Env)?;
    check_net_env(&env, ssh).map_err(NetFault::Env)?;
    vet_env_paths(&env, &ctx.writable)?;
    let run = Run {
        program: program.to_path_buf(),
        argv: argv.into_iter().map(OsString::from).collect(),
        cwd: cwd.to_path_buf(),
        env,
        timeout: ctx.timeout,
    };
    Ok(spawn_net(run, ctx.fsize).await?)
}

/// The names that hold a file, a folder or a socket: none may lead into a
/// place a worker can write. The bus address holds the path after `path=`.
fn vet_env_paths(env: &[(OsString, OsString)], writable: &[PathBuf]) -> Result<(), NetFault> {
    const NAMES: [&str; 7] = [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "SSH_AUTH_SOCK",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "DBUS_SESSION_BUS_ADDRESS",
    ];
    for (name, value) in env {
        let name = name.to_string_lossy();
        let text = value.to_string_lossy();
        let path = if name == "DBUS_SESSION_BUS_ADDRESS" {
            text.split(';').find_map(|a| {
                a.split(',').find_map(|p| {
                    p.strip_prefix("unix:path=")
                        .or_else(|| p.strip_prefix("path="))
                })
            })
        } else {
            Some(text.as_ref())
        };
        if let (true, Some(path)) = (
            NAMES.contains(&name.as_ref()),
            path.filter(|p| p.starts_with('/')),
        ) && vet_files(&[PathBuf::from(path)], writable).is_err()
        {
            return Err(NetFault::Env(name.into_owned()));
        }
    }
    Ok(())
}

/// One git call of the network step, in the scratch repo. The real object
/// store is checked again first.
pub async fn net_run(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    argv: Vec<String>,
) -> Result<Done, NetFault> {
    scratch.verify()?;
    exec(ctx, read, &ctx.git, argv, scratch.path()).await
}

/// Refuses a git older than the design was checked on.
pub async fn check_git_version(ctx: &NetCtx, read: Read<'_>) -> Result<(), NetFault> {
    let done = exec(
        ctx,
        read,
        &ctx.git,
        vec!["--version".to_owned()],
        Path::new("/"),
    )
    .await?;
    if git_version_ok(&output(&done)?) {
        Ok(())
    } else {
        Err(NetFault::GitTooOld)
    }
}

/// Checks every config file the scratch repo would read (`origins_argv`):
/// none may be in a place a worker can write, directly, through a link or
/// through an include. Run it before each network step.
pub async fn origins_ok(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    home: Option<&Path>,
) -> Result<(), NetFault> {
    let homes = [
        read("HOME").map(PathBuf::from),
        ctx.passwd_home.clone().or_else(passwd_home),
    ];
    let xdg = read("XDG_CONFIG_HOME").map(PathBuf::from);
    for home in homes.iter().flatten() {
        vet_files(
            &git_config_files(home, xdg.as_deref(), Path::new("/etc")),
            &ctx.writable,
        )?;
    }
    let done = net_run(ctx, read, scratch, origins_argv(scratch.safe())).await?;
    check_origins(&output(&done)?, &ctx.writable, home).map_err(NetFault::Origin)
}

/// The one URL the run will use, after the global `insteadOf` (and, for a
/// push, `pushInsteadOf`), validated again. Zero or several values are
/// refused: the scratch config is the only source of the URL.
pub async fn effective_urls(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    push: bool,
) -> Result<RemoteUrl, NetFault> {
    let done = net_run(ctx, read, scratch, get_url_argv(scratch.safe(), push)).await?;
    let text = output(&done)?;
    let mut lines = text.lines().filter(|l| !l.is_empty());
    match (lines.next(), lines.next()) {
        (Some(line), None) => check_url(line).map_err(NetFault::Url),
        _ => Err(NetFault::ManyUrls),
    }
}

/// `ssh -G` for an ssh or scp URL, with the same environment: the host the
/// user's `~/.ssh/config` resolves it to (an alias, `HostName`) goes through
/// the same host rules as the URL, so an alias cannot point at a local host.
pub async fn check_resolved_host(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    url: &RemoteUrl,
) -> Result<(), NetFault> {
    if url.scheme() == Scheme::Https {
        return Ok(());
    }
    let system = Path::new("/etc/ssh");
    vet_files(
        &ssh_config_files(ctx.ssh_config.as_deref(), system),
        &ctx.writable,
    )?;
    let ssh = Ssh {
        path: &ctx.ssh,
        known_hosts_command: ctx.known_hosts_command,
        config: ctx.ssh_config.as_deref(),
    };
    let mut argv = ssh_g_args(ssh);
    argv.push("-G".to_owned());
    if let Some(port) = url.port() {
        argv.extend(["-p".to_owned(), port.to_owned()]);
    }
    argv.push(url.ssh_target());
    let done = exec(ctx, read, &ctx.ssh, argv, scratch.path()).await?;
    let text = output(&done)?;
    check_ssh_g(&text)?;
    vet_files(&files_named_by(&text), &ctx.writable)?;
    let host = text.lines().find_map(|l| l.strip_prefix("hostname "));
    host_ok(host.ok_or(NetFault::Failed(NetFailure::Other))?.trim()).map_err(NetFault::Url)
}

/// Whether `ssh -V` names OpenSSH 8.5 or later (`KnownHostsCommand`). Any
/// failure counts as older: only that option is then left out.
pub async fn ssh_known_hosts_command(ctx: &NetCtx, read: Read<'_>) -> bool {
    let done = exec(ctx, read, &ctx.ssh, vec!["-V".to_owned()], Path::new("/")).await;
    done.is_ok_and(|done| supports_known_hosts_command(&raw(&done)))
}

/// The jailed import: fetches the scratch repo into
/// `refs/remotes/origin/<branch>` of the real repo. The scratch is read-only
/// in the jail; `protocol.file` is allowed for this call only.
pub async fn import(
    ctx: &Ctx,
    repo: &Repo,
    scratch: &NetScratch,
    branch: &str,
    read: Read<'_>,
) -> Result<Ran, NetFault> {
    let argv = import_argv(&repo.dir, scratch.safe(), branch).map_err(NetFault::Path)?;
    let dirs = Dirs {
        ro: vec![scratch.path().to_path_buf()],
        rw: repo.dirs.rw.clone(),
    };
    jailed(ctx, &dirs, argv, false, read, true)
        .await
        .map_err(NetFault::Jail)
}

#[cfg(test)]
mod tests;
