//! The network step of remote git (#973): the only git that runs outside the
//! jail. It runs against a scratch bare repo that lazarobox writes byte by
//! byte, never in the user's repo, with an environment rebuilt from an
//! allowlist (`remote::env`) and the forced `-c` settings of `remote`.
//! Everything that touches the user's repo (the import of the fetched
//! objects) goes through the jail like any git call.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{Ctx, Dirs, Fault, Ran, Repo, jailed};
use crate::core::ai::tools::git::remote::env::{
    Ssh, check_net_env, net_env, supports_known_hosts_command,
};
use crate::core::ai::tools::git::remote::notice::{NetFailure, classify};
use crate::core::ai::tools::git::remote::url::{RemoteUrl, Scheme, UrlError, check_url, host_ok};
use crate::core::ai::tools::git::remote::{
    OriginError, Refusal, RemoteOp, SafePath, check_origins, get_url_argv, import_argv,
    origins_argv, scratch_files,
};
use crate::runtime::tools::runner::{Done, Run, spawn_net};
use crate::runtime::tools::scratch::Scratch;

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
    /// Every place a worker can write: the root, the git dirs, caches, the
    /// scratch parent. No config file and no `PATH` entry may live there.
    pub writable: Vec<PathBuf>,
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
        let objects = common.as_path().join("objects");
        let meta = std::fs::symlink_metadata(&objects).map_err(|_| NetFault::ObjectsOutside)?;
        if meta.file_type().is_symlink() {
            return Err(NetFault::SymlinkedObjects);
        }
        let real = |p: &Path| std::fs::canonicalize(p).map_err(|_| NetFault::ObjectsOutside);
        let real_objects = real(&objects)?;
        if !meta.is_dir() || real_objects != real(common.as_path())?.join("objects") {
            return Err(NetFault::ObjectsOutside);
        }
        if std::fs::symlink_metadata(objects.join("info/alternates")).is_ok() {
            return Err(NetFault::ChainedAlternates);
        }
        let objects = SafePath::new(&real_objects).map_err(NetFault::Path)?;
        let files =
            scratch_files(url, push_url, &objects, sha256, haves).map_err(NetFault::Path)?;
        sweep_stale(parent);
        let dir = Scratch::unique(parent, "gitnet")?;
        let safe = SafePath::new(dir.path()).map_err(NetFault::Path)?;
        for (rel, body) in files {
            let path = dir.path().join(rel);
            std::fs::create_dir_all(path.parent().unwrap_or(dir.path()))?;
            File::create_new(path)?.write_all(body.as_bytes())?;
        }
        for rel in EMPTY_DIRS {
            std::fs::create_dir_all(dir.path().join(rel))?;
        }
        Ok(Self { dir, safe })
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
        let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .is_ok_and(|age| age > STALE_AFTER)
        });
        // SAFETY: signal 0 sends nothing; it only asks whether the pid exists.
        let dead = unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if real_dir && (dead || old) && std::fs::remove_dir_all(entry.path()).is_ok() {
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
    let run = Run {
        program: program.to_path_buf(),
        argv: argv.into_iter().map(OsString::from).collect(),
        cwd: cwd.to_path_buf(),
        env,
        timeout: ctx.timeout,
    };
    Ok(spawn_net(run, ctx.fsize).await?)
}

/// One git call of the network step, in the scratch repo.
pub async fn net_run(
    ctx: &NetCtx,
    read: Read<'_>,
    scratch: &NetScratch,
    argv: Vec<String>,
) -> Result<Done, NetFault> {
    exec(ctx, read, &ctx.git, argv, scratch.path()).await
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
    let mut argv = vec!["-G".to_owned()];
    if let Some(port) = url.port() {
        argv.extend(["-p".to_owned(), port.to_owned()]);
    }
    argv.push(url.ssh_target());
    let done = exec(ctx, read, &ctx.ssh, argv, scratch.path()).await?;
    let text = output(&done)?;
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
