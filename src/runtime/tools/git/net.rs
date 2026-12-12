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
    fetched_sha_argv, get_url_argv, import_argv, ls_remote_argv, origins_argv, proxy_argv,
    push_argv, scratch_files,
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
    /// The host of a URL leads to an address of this machine or its network.
    LocalHost(String),
    /// The object store changed after it was vetted.
    ObjectsChanged,
    Failed(NetFailure),
}

impl NetFault {
    /// The notice for the user and the model.
    pub fn notice(&self, url: &RemoteUrl, op: RemoteOp, branch: &str, limit: Duration) -> String {
        let fixed = match self {
            Self::Failed(failure) => return failure.notice(url, op, branch, limit),
            Self::LocalHost(host) => {
                return format!(
                    "{host} resolves to an address of this machine or its own network (loopback, private, link-local): remote git refuses it"
                );
            }
            Self::ObjectsChanged => {
                "the object store of this repository changed while remote git was checking it: ask again"
            }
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
    /// Most entries the walk of `objects/` looks at.
    walk_cap: usize,
}

/// Most entries looked at under `objects/` for a link.
const WALK_MAX: usize = crate::core::ai::tools::git::remote::OBJECTS_WALK_MAX;

/// `(dev, ino, mtime, mtime nanoseconds)` of a folder.
type Stat = (u64, u64, i64, i64);

/// The `objects` folder, its `pack` folder and its `info` folder.
type Identity = [Stat; 3];

fn stat_of(meta: &std::fs::Metadata) -> Stat {
    (meta.dev(), meta.ino(), meta.mtime(), meta.mtime_nsec())
}

/// Only the `(dev, ino)` of each folder: what stays the same while git adds files.
fn inodes(identity: &Identity) -> [(u64, u64); 3] {
    identity.map(|(dev, ino, ..)| (dev, ino))
}

/// The cheap checks on a real `objects` folder, run on every call: a real
/// directory (never a link), no alternates file of its own (only "not found"
/// counts as none), and the `pack` and `info` folders not links. Returns the
/// identities, with their modification times.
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
        Ok(m) if m.is_dir() => stat_of(&m),
        Ok(_) => return Err(NetFault::ObjectsOutside),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (0, 0, 0, 0),
        Err(e) => return Err(e.into()),
    };
    let info = match std::fs::symlink_metadata(objects.join("info")) {
        Ok(m) if m.file_type().is_symlink() => return Err(NetFault::SymlinkedObjects),
        Ok(m) => stat_of(&m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (0, 0, 0, 0),
        Err(e) => return Err(e.into()),
    };
    Ok([stat_of(&meta), pack, info])
}

/// The full walk, once per operation: no link anywhere under `objects/`.
/// Every entry error is returned, never skipped; more than `cap` entries is
/// refused with its own notice.
/// `None` for an entry that vanished (a concurrent gc removes files); every
/// other error stays an error.
fn gone<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn walk_objects(objects: &Path, cap: usize) -> Result<(), NetFault> {
    let (mut stack, mut seen) = (vec![objects.to_path_buf()], 0);
    while let Some(dir) = stack.pop() {
        let Some(entries) = gone(std::fs::read_dir(&dir))? else {
            continue;
        };
        for entry in entries {
            let Some(entry) = gone(entry)? else { continue };
            seen += 1;
            let Some(kind) = gone(entry.file_type())? else {
                continue;
            };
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
            walk_cap: WALK_MAX,
        })
    }

    /// Checks the real object store again, cheaply: the same objects and pack
    /// folders as at creation, no alternates file of its own. Run before every
    /// unjailed call; the walk for links is done once, by [`vet`].
    pub fn verify(&self) -> Result<(), NetFault> {
        if inodes(&identity_of(&self.objects)?) == inodes(&self.identity) {
            Ok(())
        } else {
            Err(NetFault::ObjectsOutside)
        }
    }

    /// [`verify`](Self::verify), and the folders also keep the modification
    /// times they had when [`vet`] walked them.
    fn verify_since(&self, window: &Identity) -> Result<(), NetFault> {
        self.verify()?;
        if identity_of(&self.objects)? == *window {
            Ok(())
        } else {
            Err(NetFault::ObjectsChanged)
        }
    }

    /// The walk of `objects/`, off the async threads. Returns the identities
    /// seen at its start, which must be the ones at its end.
    async fn walk(&self) -> Result<Identity, NetFault> {
        let (objects, cap, made) = (self.objects.clone(), self.walk_cap, inodes(&self.identity));
        tokio::task::spawn_blocking(move || {
            let before = identity_of(&objects)?;
            if inodes(&before) != made {
                return Err(NetFault::ObjectsOutside);
            }
            walk_objects(&objects, cap)?;
            if identity_of(&objects)? == before {
                Ok(before)
            } else {
                Err(NetFault::ObjectsChanged)
            }
        })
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
    /// What `objects/` looked like when it was walked.
    window: Identity,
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
    // `http.<url>.followRedirects` beats a plain `-c`, so it is set for the URL.
    let mut out = vec![
        "-c".to_owned(),
        format!("http.curloptResolve={}:{port}:{ip}", target.host),
        "-c".to_owned(),
        format!("http.{}.followRedirects=false", target.url.as_str()),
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

/// `ssh -G` for an ssh or scp URL, with the same environment and, once the
/// address is vetted, the same pin options as the connection (so `Match host`
/// evaluates as it will at connect time). Its output is vetted: no proxy, no
/// local command, no provider, no file a worker can write. Returns the text.
async fn ssh_g(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    url: &RemoteUrl,
    target: Option<&Target>,
) -> Result<String, NetFault> {
    let system = Path::new("/etc/ssh");
    vet_files(
        &ssh_config_files(ctx.ssh_config.as_deref(), system),
        &ctx.writable,
    )?;
    let ip = target.map(|t| t.ip.to_string());
    let pin = match (target, &ip) {
        (Some(t), Some(ip)) => Some(SshPin {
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
    Ok(text)
}

/// The host the user's `~/.ssh/config` resolves an ssh or scp URL to (an
/// alias, `HostName`) goes through the same host rules as the URL, so an alias
/// cannot point at a local host. Returns the host to resolve and the name its
/// key is kept under: the alias of the config, else `[host]:port` on a port
/// other than 22 (OpenSSH looks a `HostKeyAlias` up as it is, with no port).
async fn check_resolved_host(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    url: &RemoteUrl,
) -> Result<(String, String), NetFault> {
    if url.scheme() == Scheme::Https {
        return Ok((url.name().to_owned(), url.name().to_owned()));
    }
    let text = ssh_g(ctx, read, scratch, url, None).await?;
    let value = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::trim)
    };
    let host = value("hostname ").ok_or(NetFault::Failed(NetFailure::Other))?;
    host_ok(host).map_err(NetFault::Url)?;
    let port = value("port ").or(url.port()).unwrap_or("22");
    let alias = match value("hostkeyalias ").filter(|a| *a != "none") {
        Some(alias) => alias.to_owned(),
        None if port == "22" => host.to_owned(),
        None => format!("[{host}]:{port}"),
    };
    Ok((host.to_owned(), alias))
}

/// The first IPv4 address, or the first one when there is none.
fn pick(ips: &[Ip]) -> Option<Ip> {
    ips.iter().find(|ip| ip.is_ipv4()).or(ips.first()).copied()
}

/// Looks `host` up with the injected resolver, off the async threads, and
/// refuses it when any address is local (loopback, private, link-local,
/// CGNAT, reserved) or the one it pins is one of this machine's own. Pins the
/// first IPv4 address (the first one when there is none): the connection goes
/// there, not to a second lookup.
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
        let ip = pick(&ips);
        let local = ips.iter().any(|ip| is_local(*ip)) || ip.is_some_and(|ip| resolver.is_own(ip));
        io::Result::Ok((ip, local))
    });
    let (ip, local) = match tokio::time::timeout(ctx.timeout, lookup).await {
        Err(_) => return Err(NetFault::Failed(NetFailure::LookupTimeout)),
        Ok(Err(e)) => return Err(io::Error::other(e).into()),
        Ok(Ok(Err(_))) => return Err(NetFault::Failed(NetFailure::Unreachable)),
        Ok(Ok(Ok(found))) => found,
    };
    if local {
        return Err(NetFault::LocalHost(host));
    }
    let ip = ip.ok_or(NetFault::Failed(NetFailure::Unreachable))?;
    Ok(Target {
        url,
        host,
        alias,
        ip,
    })
}

/// Refuses an https URL that goes through a proxy: the proxy resolves the
/// name, so the pin would mean nothing. The environment is the one the step
/// will get; git is asked for `http.proxy` and `http.<url>.proxy`.
async fn check_no_proxy(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    url: &RemoteUrl,
) -> Result<(), NetFault> {
    const NAMES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
    if NAMES
        .iter()
        .any(|name| read(name).is_some_and(|v| !v.is_empty()))
    {
        return Err(NetFault::Failed(NetFailure::ProxySet));
    }
    let done = net_run(ctx, read, scratch, proxy_argv(scratch.safe(), url)).await?;
    match (done.ended.exit, done.ended.timed_out) {
        (Some(0), false) if !raw(&done).trim().is_empty() => {
            Err(NetFault::Failed(NetFailure::ProxySet))
        }
        (Some(0 | 1), false) => Ok(()),
        _ => Err(NetFault::Failed(failure_of(&done))),
    }
}

/// One effective URL, checked and pinned. For ssh the final `ssh -G`, with the
/// pin, must still say the connection goes to the vetted address.
async fn vet_url(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    push: bool,
    version: (u32, u32),
) -> Result<Target, NetFault> {
    let url = effective_urls(ctx, read, scratch, push).await?;
    if url.scheme() == Scheme::Https {
        check_no_proxy(ctx, read, scratch, &url).await?;
    }
    let names = check_resolved_host(ctx, read, scratch, &url).await?;
    let target = pin_target(ctx, url, names, version).await?;
    if target.url.scheme() != Scheme::Https {
        let text = ssh_g(ctx, read, scratch, &target.url, Some(&target)).await?;
        let host = text.lines().find_map(|l| l.strip_prefix("hostname "));
        if host.map(str::trim) != Some(target.ip.to_string().as_str()) {
            return Err(NetFault::SshOption("hostname".to_owned()));
        }
    }
    Ok(target)
}

/// The only way to a [`Vetted`]: the git version, the config files, the
/// effective URL (and, for a push, the push URL: `pushInsteadOf` can send it
/// elsewhere), and for each URL its resolved host and addresses. The walk of
/// `objects/` for links runs here, once, and its result is the window the
/// steps keep. `home` is for `~/` includes.
pub async fn vet(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    op: RemoteOp,
    home: Option<&Path>,
) -> Result<Vetted, NetFault> {
    let version = check_git_version(ctx, read).await?;
    let window = scratch.walk().await?;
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
        window,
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
    scratch.verify_since(&vetted.window)?;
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
    // A push is the one step that cannot be undone: walk the objects again.
    scratch.walk().await?;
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
