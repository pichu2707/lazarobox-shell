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
use std::ops::Deref;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use super::{Ctx, Dirs, Fault, Ran, Repo, jailed};
use crate::core::ai::tools::git::remote::env::{
    Ssh, SshPin, check_net_env, net_env, ssh_g_args, supports_known_hosts_command,
};
use crate::core::ai::tools::git::remote::notice::{NetFailure, classify};
use crate::core::ai::tools::git::remote::resolve::{Ip, Resolver, is_local};
use crate::core::ai::tools::git::remote::url::{RemoteUrl, Scheme, UrlError, check_url, host_ok};
use crate::core::ai::tools::git::remote::{
    OriginError, PushBranch, Refusal, RemoteOp, SafePath, check_origins, fetch_argv,
    fetched_sha_argv, get_url_argv, import_argv, ls_remote_argv, origins_argv, push_argv,
    scratch_files,
};
use crate::runtime::tools::runner::{Done, Run, spawn_net};
use crate::runtime::tools::scratch::Scratch;
use guard::{
    check_parent, check_ssh_g, files_named_by, git_config_files, git_version, passwd_home,
    ssh_config_files, vet_files,
};

type Read<'a> = &'a (dyn Fn(&str) -> Option<OsString> + Sync);

/// Stale scratch folders removed per sweep, and how old a live pid's is.
const SWEEP_MAX: usize = 64;
const STALE_AFTER: Duration = Duration::from_secs(24 * 3600);
/// The folders a bare repo needs, empty (no hook can be in `hooks`).
const EMPTY_DIRS: [&str; 4] = ["hooks", "refs/heads", "refs/lbx", "objects/pack"];

/// What the network step needs. Every path is canonical. It is the input of
/// [`NetCtx::new`], which checks it.
#[derive(Clone, Debug)]
pub struct NetSetup {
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
    /// How host names are looked up (the system one, or a fake in tests).
    pub resolver: Arc<dyn Resolver>,
}

/// A checked [`NetSetup`]: at least one writable place (an empty list would
/// vet nothing) and a size cap above zero (zero means no cap to some callers).
#[derive(Clone, Debug)]
pub struct NetCtx {
    setup: NetSetup,
}

impl NetCtx {
    pub fn new(setup: NetSetup) -> Result<Self, NetFault> {
        if setup.writable.is_empty() {
            return Err(NetFault::Env("writable".to_owned()));
        }
        if setup.fsize == 0 {
            return Err(NetFault::Env("fsize".to_owned()));
        }
        Ok(Self { setup })
    }
}

impl Deref for NetCtx {
    type Target = NetSetup;

    fn deref(&self) -> &NetSetup {
        &self.setup
    }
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
    /// The token does not belong to this scratch, or lacks the push URL.
    NotVetted,
    /// An https URL needs `http.curloptResolve` to pin the address (git 2.37).
    NoPin,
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
            Self::NotVetted => "the network step was not vetted for this scratch repo",
            Self::NoPin => {
                "this git cannot pin the address of an https host (it needs 2.37): remote git refuses it"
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
    /// The identities of the objects and pack folders when the scratch was made.
    identity: Identity,
}

/// Most entries looked at under `objects/` for a link.
const WALK_MAX: usize = 500_000;

/// `(dev, ino)` of the objects folder and of its `pack` folder.
type Identity = [(u64, u64); 2];

/// The cheap checks on a real `objects` folder, run on every call: a real
/// directory (never a link), no alternates file of its own (only "not found"
/// counts as none), and the `pack` folder not a link. Returns the identities.
fn identity_of(objects: &Path) -> Result<Identity, NetFault> {
    let meta = std::fs::symlink_metadata(objects).map_err(|_| NetFault::ObjectsOutside)?;
    if meta.file_type().is_symlink() {
        return Err(NetFault::SymlinkedObjects);
    }
    if !meta.is_dir() {
        return Err(NetFault::ObjectsOutside);
    }
    match std::fs::symlink_metadata(objects.join("info/alternates")) {
        Ok(_) => return Err(NetFault::ChainedAlternates),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let pack = match std::fs::symlink_metadata(objects.join("pack")) {
        Ok(m) if m.file_type().is_symlink() => return Err(NetFault::SymlinkedObjects),
        Ok(m) if m.is_dir() => (m.dev(), m.ino()),
        Ok(_) => return Err(NetFault::ObjectsOutside),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (0, 0),
        Err(e) => return Err(e.into()),
    };
    Ok([(meta.dev(), meta.ino()), pack])
}

/// The full walk, once per operation: no link anywhere under `objects/`.
/// Every entry error is returned, never skipped; more than `cap` entries is
/// refused with its own notice.
fn walk_objects(objects: &Path, cap: usize) -> Result<(), NetFault> {
    let (mut stack, mut seen) = (vec![objects.to_path_buf()], 0);
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            seen += 1;
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(NetFault::SymlinkedObjects);
            }
            if kind.is_dir() {
                stack.push(entry.path());
            }
            if seen > cap {
                return Err(NetFault::Failed(NetFailure::ObjectsTooMany));
            }
        }
    }
    Ok(())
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
    /// repo's objects). The scratch parent must be outside every `writable`
    /// place. The walk of `objects/` is [`vet`]'s, once per operation.
    pub fn create(
        parent: &Path,
        writable: &[PathBuf],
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
        let identity = identity_of(&objects)?;
        let safe_objects = SafePath::new(&objects).map_err(NetFault::Path)?;
        let files =
            scratch_files(url, push_url, &safe_objects, sha256, haves).map_err(NetFault::Path)?;
        vet_files(&[parent.to_path_buf()], writable)?;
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

    /// Checks the real object store again, cheaply: the same objects and pack
    /// folders as at creation, no alternates file of its own. Run before every
    /// unjailed call; the walk for links is done once, by [`vet`].
    pub fn verify(&self) -> Result<(), NetFault> {
        if identity_of(&self.objects)? == self.identity {
            Ok(())
        } else {
            Err(NetFault::ObjectsOutside)
        }
    }

    /// The walk of `objects/`, off the async threads.
    async fn walk(&self) -> Result<(), NetFault> {
        let objects = self.objects.clone();
        tokio::task::spawn_blocking(move || walk_objects(&objects, WALK_MAX))
            .await
            .map_err(io::Error::other)?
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

/// Where a vetted URL connects: the address its host was resolved to, once.
#[derive(Debug)]
struct Target {
    url: RemoteUrl,
    /// The host that was resolved (what curl is told to reach `ip` for).
    host: String,
    /// The name ssh looks the host key up under.
    alias: String,
    ip: Ip,
}

/// Proof that the URLs of one scratch repo went through every check, in this
/// order: git version, config files, effective URLs, resolved host and
/// address. Only [`vet`] makes one, and every network step takes it, so no
/// step runs on an unvetted URL. It holds the URLs it vetted and the address
/// each one is pinned to.
#[derive(Debug)]
pub struct Vetted {
    scratch: PathBuf,
    fetch: Target,
    push: Option<Target>,
}

impl Vetted {
    pub fn fetch_url(&self) -> &RemoteUrl {
        &self.fetch.url
    }

    /// The push URL (`pushInsteadOf` applied); only when vetted for a push.
    pub fn push_url(&self) -> Option<&RemoteUrl> {
        self.push.as_ref().map(|t| &t.url)
    }
}

/// `argv` with the pin of an https target: curl connects to `ip` for the host.
fn pinned(argv: Vec<String>, target: &Target) -> Vec<String> {
    if target.url.scheme() != Scheme::Https {
        return argv;
    }
    let port = target.url.port().unwrap_or("443");
    let ip = if target.ip.is_ipv6() {
        format!("[{}]", target.ip)
    } else {
        target.ip.to_string()
    };
    let mut out = vec![
        "-c".to_owned(),
        format!("http.curloptResolve={}:{port}:{ip}", target.host),
    ];
    out.extend(argv);
    out
}

/// Runs `program` unjailed with the allowlisted environment, checked, in
/// `cwd`. The programs and the ssh config must be outside every writable place.
/// An ssh `target` pins the connection to its vetted address.
async fn exec(
    ctx: &NetCtx,
    read: Read<'_>,
    program: &Path,
    argv: Vec<String>,
    cwd: &Path,
    target: Option<&Target>,
) -> Result<Done, NetFault> {
    let mut files = vec![ctx.git.clone(), ctx.ssh.clone()];
    files.extend(ctx.ssh_config.clone());
    vet_files(&files, &ctx.writable)?;
    let ip = target.map(|t| t.ip.to_string());
    let pin = match (target, &ip) {
        (Some(t), Some(ip)) if t.url.scheme() != Scheme::Https => Some(SshPin {
            ip,
            alias: &t.alias,
        }),
        _ => None,
    };
    let ssh = Ssh {
        path: &ctx.ssh,
        known_hosts_command: ctx.known_hosts_command,
        config: ctx.ssh_config.as_deref(),
        pin,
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

/// One git call in the scratch repo that opens no connection (config and URL
/// reads). The real object store is checked again first.
async fn net_run(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    argv: Vec<String>,
) -> Result<Done, NetFault> {
    scratch.verify()?;
    exec(ctx, read, &ctx.git, argv, scratch.path(), None).await
}

/// Refuses a git older than the design was checked on; returns its version.
async fn check_git_version(ctx: &NetCtx, read: Read<'_>) -> Result<(u32, u32), NetFault> {
    let done = exec(
        ctx,
        read,
        &ctx.git,
        vec!["--version".to_owned()],
        Path::new("/"),
        None,
    )
    .await?;
    git_version(&output(&done)?).ok_or(NetFault::GitTooOld)
}

/// Checks every config file the scratch repo would read (`origins_argv`):
/// none may be in a place a worker can write, directly, through a link or
/// through an include. Run it before each network step.
async fn origins_ok(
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
async fn effective_urls(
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
/// Returns the host to resolve and the name its key is kept under.
async fn check_resolved_host(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    url: &RemoteUrl,
) -> Result<(String, String), NetFault> {
    if url.scheme() == Scheme::Https {
        return Ok((url.name().to_owned(), url.name().to_owned()));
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
        pin: None,
    };
    let mut argv = ssh_g_args(ssh);
    argv.push("-G".to_owned());
    if let Some(port) = url.port() {
        argv.extend(["-p".to_owned(), port.to_owned()]);
    }
    argv.push(url.ssh_target());
    let done = exec(ctx, read, &ctx.ssh, argv, scratch.path(), None).await?;
    let text = output(&done)?;
    check_ssh_g(&text)?;
    vet_files(&files_named_by(&text), &ctx.writable)?;
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    let host = value("hostname ").ok_or(NetFault::Failed(NetFailure::Other))?;
    host_ok(host).map_err(NetFault::Url)?;
    let alias = value("hostkeyalias ")
        .filter(|a| *a != "none")
        .unwrap_or(host);
    Ok((host.to_owned(), alias.to_owned()))
}

/// Looks `host` up with the injected resolver, off the async threads, and
/// refuses it when any address is local (loopback, private, link-local,
/// CGNAT, one of this machine's own). Pins the first IPv4 address (the first
/// one when there is none): the connection goes there, not to a second lookup.
async fn pin_target(
    ctx: &NetCtx,
    url: RemoteUrl,
    (host, alias): (String, String),
    version: (u32, u32),
) -> Result<Target, NetFault> {
    if url.scheme() == Scheme::Https && version < (2, 37) {
        return Err(NetFault::NoPin);
    }
    let (resolver, name) = (Arc::clone(&ctx.resolver), host.clone());
    let lookup = tokio::task::spawn_blocking(move || {
        let ips = resolver.lookup(&name)?;
        let local = ips.iter().any(|ip| is_local(*ip) || resolver.is_own(*ip));
        io::Result::Ok((ips, local))
    });
    let (ips, local) = match tokio::time::timeout(ctx.timeout, lookup).await {
        Err(_) => return Err(NetFault::Failed(NetFailure::Timeout)),
        Ok(Err(e)) => return Err(io::Error::other(e).into()),
        Ok(Ok(Err(_))) => return Err(NetFault::Failed(NetFailure::Unreachable)),
        Ok(Ok(Ok(found))) => found,
    };
    if local {
        return Err(NetFault::Failed(NetFailure::LocalAddress));
    }
    let ip = ips.iter().find(|ip| ip.is_ipv4()).or(ips.first()).copied();
    let ip = ip.ok_or(NetFault::Failed(NetFailure::Unreachable))?;
    Ok(Target {
        url,
        host,
        alias,
        ip,
    })
}

/// One effective URL, checked and pinned.
async fn vet_url(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    push: bool,
    version: (u32, u32),
) -> Result<Target, NetFault> {
    let url = effective_urls(ctx, read, scratch, push).await?;
    let names = check_resolved_host(ctx, read, scratch, &url).await?;
    pin_target(ctx, url, names, version).await
}

/// The only way to a [`Vetted`]: the git version, the config files, the
/// effective URL (and, for a push, the push URL: `pushInsteadOf` can send it
/// elsewhere), and for each URL its resolved host and addresses. The walk of
/// `objects/` for links runs here, once. `home` is for `~/` includes.
pub async fn vet(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    op: RemoteOp,
    home: Option<&Path>,
) -> Result<Vetted, NetFault> {
    let version = check_git_version(ctx, read).await?;
    scratch.walk().await?;
    origins_ok(ctx, read, scratch, home).await?;
    let fetch = vet_url(ctx, read, scratch, false, version).await?;
    let push = if op == RemoteOp::Push {
        Some(vet_url(ctx, read, scratch, true, version).await?)
    } else {
        None
    };
    Ok(Vetted {
        scratch: scratch.path().to_path_buf(),
        fetch,
        push,
    })
}

/// One network step: runs `argv` in the scratch repo against the vetted
/// address of the fetch URL, or of the push URL.
async fn step(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    vetted: &Vetted,
    push: bool,
    argv: Vec<String>,
) -> Result<Done, NetFault> {
    let target = if push {
        vetted.push.as_ref()
    } else {
        Some(&vetted.fetch)
    };
    let target = target
        .filter(|_| vetted.scratch == scratch.path())
        .ok_or(NetFault::NotVetted)?;
    scratch.verify()?;
    let argv = pinned(argv, target);
    exec(ctx, read, &ctx.git, argv, scratch.path(), Some(target)).await
}

/// The network fetch of one branch into the scratch repo.
pub async fn fetch(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    vetted: &Vetted,
    branch: &str,
) -> Result<Done, NetFault> {
    let argv = fetch_argv(scratch.safe(), branch).map_err(NetFault::Path)?;
    step(ctx, read, scratch, vetted, false, argv).await
}

/// The commit the network fetch brought.
pub async fn fetched_sha(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    vetted: &Vetted,
) -> Result<Done, NetFault> {
    let argv = fetched_sha_argv(scratch.safe());
    step(ctx, read, scratch, vetted, false, argv).await
}

/// The branch the server calls its default.
pub async fn ls_remote(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    vetted: &Vetted,
) -> Result<Done, NetFault> {
    let argv = ls_remote_argv(scratch.safe());
    step(ctx, read, scratch, vetted, false, argv).await
}

/// Pushes one commit to one branch, to the vetted push URL.
pub async fn push(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    vetted: &Vetted,
    sha: &str,
    branch: &PushBranch,
) -> Result<Done, NetFault> {
    let argv = push_argv(scratch.safe(), sha, branch).map_err(NetFault::Path)?;
    step(ctx, read, scratch, vetted, true, argv).await
}

/// Whether `ssh -V` names OpenSSH 8.5 or later (`KnownHostsCommand`). Any
/// failure counts as older: only that option is then left out.
pub async fn ssh_known_hosts_command(ctx: &NetCtx, read: Read<'_>) -> bool {
    let done = exec(
        ctx,
        read,
        &ctx.ssh,
        vec!["-V".to_owned()],
        Path::new("/"),
        None,
    )
    .await;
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
