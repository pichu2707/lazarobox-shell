//! The network step of remote git (#973): the only git that runs outside the
//! jail. It runs only in the store (`store`), a bare repo that lazarobox
//! writes byte by byte and no worker can reach, never in the user's repo, with
//! an environment rebuilt from an allowlist (`remote::env`) and the forced
//! `-c` settings of `remote`. Everything that touches the user's repo (the
//! import of the fetched objects) goes through the jail like any git call.

pub mod guard;
pub mod store;

use std::ffi::OsString;
use std::io::{self, Write as _};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use super::{Ctx, Dirs, Fault, Ran, Repo, jailed, jailed_with};
use crate::core::ai::tools::git::parse_count;
use crate::core::ai::tools::git::remote::dbus::{DbusFault, dbus_paths};
use crate::core::ai::tools::git::remote::env::{
    Ssh, SshPin, check_net_env, net_env, ssh_g_args, supports_known_hosts_command,
};
use crate::core::ai::tools::git::remote::notice::{
    NetFailure, PushResult, classify, exit_of, parse_push_porcelain, shown,
};
use crate::core::ai::tools::git::remote::resolve::{Ip, Resolver, is_local};
use crate::core::ai::tools::git::remote::url::{RemoteUrl, Scheme, UrlError, check_url, host_ok};
use crate::core::ai::tools::git::remote::{
    OriginError, PushBranch, REMOTE, Refusal, RemoteOp, SafePath, check_origins_at, check_sha,
    closure_argv, export_argv, export_input, fetch_argv, fetched_sha_argv, get_url_argv,
    heads_probe_argv, import_argv, index_pack_argv, ls_remote_argv, origins_argv, parse_tips,
    proxy_argv, push_argv, remote_default, remote_head, remote_proxy_argv, remote_tip, repack_argv,
    rev_parse_commit_argv, set_tip_argv, store_outgoing_argv, store_outgoing_count_argv, tips_argv,
};
use crate::core::ai::tools::hint::{Cond, Hint};
use crate::runtime::tools::runner::{Done, Run, spawn_net, spawn_streaming};
use guard::{
    check_ssh_g, files_named_by, git_config_files, git_version, passwd_home, ssh_config_files,
    vet_files,
};
pub use store::{
    Incoming, NetStore, STORES_MAX, create_private, evict_stores, store_parent, sweep_stores,
};

type Read<'a> = &'a (dyn Fn(&str) -> Option<OsString> + Sync);

/// The data memory one network step may use (`RLIMIT_DATA`, per process): the
/// heap and private writable mappings, thread stacks included. Git maps packs
/// read-only, which it does not count (`RLIMIT_AS` would, and would break a
/// normal fetch of a big repo). It bounds the one thing a hostile pack does: an
/// object that claims a size git then allocates for whole (a commit, a tree or
/// a delta; a blob past `core.bigFileThreshold` is streamed). Measured: a
/// fetch's `index-pack --strict` of a 24 MB pack (4,600 commits) runs at 256
/// MiB on a 32-core machine (the floor is about 8 MiB of stack per thread plus
/// the object table); 4 GiB leaves room for a history of millions of commits.
/// Only Linux enforces it (since 4.7); macOS ignores `RLIMIT_DATA`, so there it
/// is not promised.
pub const DATA_LIMIT: u64 = 4 * 1024 * 1024 * 1024;

/// The most bytes one store may hold. Past it a step first packs the store,
/// and is refused if it is still over (`NetFault::StoreTooBig`). With at most
/// `STORES_MAX` stores the worst case is 16 x 1 GiB = 16 GiB; a repo whose
/// history needs more is refused with a notice, not left to fill the disk.
/// It may not pass `fsize` (1 GiB): a repack writes one pack, which that cap
/// bounds, so a larger store would die by SIGXFSZ when it is packed.
pub const STORE_MAX: u64 = 1024 * 1024 * 1024;

/// Packs past which the store is packed together.
const REPACK_AFTER: usize = 50;

/// What the network step needs. Every path is canonical. It is the input of
/// [`NetCtx::new`], which checks it.
#[derive(Clone, Debug)]
pub struct NetSetup {
    pub git: PathBuf,
    pub ssh: PathBuf,
    /// Whether `ssh -V` said OpenSSH 8.5 or later ([`ssh_known_hosts_command`]).
    pub known_hosts_command: bool,
    /// The vetted ssh config file (`-F`); `None` reads `/dev/null`, and the
    /// user is told so (`notice::NO_SSH_CONFIG`). The system config is never read.
    pub ssh_config: Option<PathBuf>,
    /// Where the stores live (private, outside any worker grant).
    pub store_parent: PathBuf,
    pub timeout: Duration,
    /// `RLIMIT_FSIZE` of the step, in bytes.
    pub fsize: u64,
    /// `RLIMIT_DATA` of the step, in bytes ([`DATA_LIMIT`] is the value to
    /// use). Linux only: other systems do not enforce it.
    pub data_limit: u64,
    /// The most bytes one store may hold, after packing it ([`STORE_MAX`] is
    /// the value to use).
    pub store_max: u64,
    /// Every place a worker can write, as the jail grants them (the root, the
    /// git dirs, the caches and the run's temp dir). The store parent is NOT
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
    /// The limit of the push step alone, so a test need not hurry the others.
    #[cfg(test)]
    pub push_timeout: Option<Duration>,
}

impl NetCtx {
    pub fn new(setup: NetSetup) -> Result<Self, NetFault> {
        if setup.writable.is_empty() {
            return Err(NetFault::Env("writable".to_owned()));
        }
        if setup.fsize == 0 {
            return Err(NetFault::Env("fsize".to_owned()));
        }
        if setup.data_limit == 0 {
            return Err(NetFault::Env("data_limit".to_owned()));
        }
        // A repack writes one pack, which `fsize` caps.
        if setup.store_max == 0 || setup.store_max > setup.fsize {
            return Err(NetFault::Env("store_max".to_owned()));
        }
        Ok(Self {
            setup,
            #[cfg(test)]
            push_timeout: None,
        })
    }

    /// The time limit of the push step: the one of every step.
    pub fn push_limit(&self) -> Duration {
        #[cfg(test)]
        if let Some(limit) = self.push_timeout {
            return limit;
        }
        self.timeout
    }
}

impl Deref for NetCtx {
    type Target = NetSetup;

    fn deref(&self) -> &NetSetup {
        &self.setup
    }
}

/// Why an ssh config file (or a path to vet) cannot be followed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SshConfigWhy {
    /// It, or a folder an `Include` glob lists, cannot be read.
    Unreadable,
    NotUtf8,
    /// More than `guard::MAX_FILES` files.
    TooMany,
    /// `Include` nested past `guard::MAX_DEPTH` levels.
    TooDeep,
    /// Its real place cannot be found (a dangling link, a loop, a `..`).
    Unresolved,
}

/// Why a step was refused or failed.
#[derive(Debug)]
pub enum NetFault {
    Io(io::Error),
    Jail(Fault),
    Path(Refusal),
    Url(UrlError),
    /// Why, and the path or value that was refused.
    Origin(OriginError, PathBuf),
    Env(String),
    /// The session bus address cannot be judged (#1063).
    Dbus(DbusFault),
    /// A vetted environment value that is not UTF-8 text, so cannot be judged.
    EnvText(String),
    /// A config file, socket or known-hosts file in a place a worker can write
    /// (and nothing else: the other causes have their own variants).
    Config(PathBuf),
    /// An ssh config file that cannot be followed, for the reason given.
    SshConfig(PathBuf, SshConfigWhy),
    /// A word of the ssh config (an `Include`, a known-hosts file) that cannot
    /// be expanded or judged here: a token, `~user`, a glob, a quote, an
    /// unclosed quote or no home.
    Include(String),
    /// `ssh -G` says ssh would run a proxy, a local command or a provider.
    SshOption(String),
    GitTooOld,
    /// The store parent is not a private real directory of ours.
    Parent,
    /// `get-url` gave no value or more than one: the store config must be the
    /// only source of the URL (`remote.<name>.url` is multi-valued).
    ManyUrls,
    TooLong,
    /// The token does not belong to this store, or lacks the push URL.
    NotVetted,
    /// An https URL needs `http.curloptResolve` to pin the address (git 2.37).
    NoPin,
    /// The host of a URL leads to an address of this machine or its network.
    LocalHost(String),
    /// Another lazarobox holds the store of this repo.
    Busy,
    /// `STORES_MAX` stores exist and every other one is in use.
    StoresFull,
    /// The store is over `store_max` even after packing; it holds the path.
    StoreTooBig(PathBuf, u64),
    /// A push went out, but the store could not record the new tip.
    TipNotKept,
    /// The store held an `objects/info/alternates` file: it was removed.
    StoreAlternates,
    Failed(NetFailure),
    /// A fault of a local step that runs before anything is sent.
    Unsent(Box<NetFault>),
}

pub const REPORT: &str = "this is a setup error in lazarobox, please report it";
const ABSOLUTE: &str = "use a literal absolute path";
const WRITABLE: &str =
    "move it out of the places a worker can write (the project folder, the run folders)";

impl NetFault {
    /// The notice of a fetch or a pull: the reason and the fix, with no marker.
    pub fn notice(&self, url: &RemoteUrl, op: RemoteOp, branch: &str, limit: Duration) -> String {
        self.hint(url, op, branch, limit).unmarked()
    }

    /// [`Self::hint`] of a step that runs before anything is sent: it says
    /// that nothing was sent, once. A push that went out is never told so.
    pub fn unsent_hint(
        &self,
        url: &RemoteUrl,
        op: RemoteOp,
        branch: &str,
        limit: Duration,
    ) -> Hint {
        match self {
            Self::Failed(failure) => failure.unsent_hint(url, op, branch, limit),
            Self::TipNotKept => self.hint(url, op, branch, limit),
            Self::Unsent(inner) => inner.unsent_hint(url, op, branch, limit),
            _ => self.hint(url, op, branch, limit).unsent(),
        }
    }

    /// The one table of the causes: condition, reason and fix.
    pub fn hint(&self, url: &RemoteUrl, op: RemoteOp, branch: &str, limit: Duration) -> Hint {
        let tool = match op {
            RemoteOp::Fetch => "git_fetch",
            RemoteOp::Pull => "git_pull",
            RemoteOp::Push => "git_push",
        };
        let wait = format!("wait a moment, then call {tool} again");
        let setup = |why: String, fix: &str| Hint::user(Cond::NetSetupSafe, why, fix);
        match self {
            Self::Failed(failure) => failure.hint(url, op, branch, limit),
            Self::Unsent(inner) => inner.unsent_hint(url, op, branch, limit),
            Self::LocalHost(host) => Hint::user(
                Cond::OriginUrlAllowed,
                format!("{} resolves to an address of this machine or its own network (loopback, private, link-local): remote git refuses it", shown(host)),
                "remote git does not support a private, local or loopback host: use an origin on a public host name, then ask again",
            ),
            Self::Busy => Hint::model(
                Cond::StoreFree,
                "remote git is busy for this repo: another lazarobox is using its store",
                wait,
            ),
            Self::StoresFull => Hint::model(
                Cond::StoreFree,
                "remote git keeps a copy of origin's history for each repo and the limit of repos is reached, with the others in use",
                wait,
            ),
            Self::StoreTooBig(path, limit) => Hint::user(
                Cond::StoreFree,
                format!("the history of this repo is over the {} the local copy may hold, even packed: removing {} only resets the copy and the next fetch will refuse again", human_bytes(*limit), shown(&path.to_string_lossy())),
                "fetch or push this repo by hand, outside lazarobox",
            ),
            Self::TipNotKept => tip_hint(branch, "the commit"),
            Self::StoreAlternates => Hint::model(
                Cond::StoreFree,
                "the remote git store of this repo held an objects/info/alternates file: it was removed",
                format!("call {tool} again"),
            ),
            Self::Path(why) => {
                let (cond, fix) = match why {
                    Refusal::Branch => (Cond::NamesPlain, "use a plain, shorter name"),
                    Refusal::Protected => (Cond::BranchNotProtected, "check out a feature branch and ask for the push again from there"),
                    _ => (Cond::NetSetupSafe, REPORT),
                };
                Hint::user(cond, why.reason(), fix)
            }
            Self::Url(why) => why.hint(),
            Self::Origin(why, path) => origin_hint(*why, path),
            Self::ManyUrls => Hint::user(
                Cond::OneOrigin,
                "origin does not resolve to exactly one URL: remote git refuses it",
                "leave one remote named origin with one URL",
            ),
            Self::Env(name) => env_hint(name),
            Self::Dbus(why) => dbus_hint(why),
            Self::EnvText(name) => setup(
                format!("{} is not valid UTF-8 text and cannot be judged: remote git refuses it", shown(name)),
                "set it to a private absolute path or unset it",
            ),
            Self::Config(path) => setup(
                format!("{} is a config file, socket or known-hosts file in a place a worker can write: remote git refuses it", shown(&path.to_string_lossy())),
                WRITABLE,
            ),
            Self::SshConfig(path, why) => ssh_config_hint(path, *why),
            Self::Include(word) => setup(
                format!("{} in your ssh config cannot be expanded or judged here (a token, ~user, a glob, a quote, a trailing / or no home)", shown(word)),
                ABSOLUTE,
            ),
            Self::SshOption(key) if key == "hostname" => setup(
                "ssh would connect to a different address than the one remote git checked and pinned (a HostName, Match or alias in your ssh config redirects origin)".to_owned(),
                "set origin to the real host name instead of an ssh alias, or remove the HostName or Match line that redirects it, then ask again",
            ),
            Self::SshOption(_) => setup(
                "your ssh config sets a proxy, a local command or a key provider: remote git refuses it".to_owned(),
                "remove that setting from your ssh config",
            ),
            Self::GitTooOld => setup(
                "this git is older than the one remote git was checked on (2.32): remote git refuses it".to_owned(),
                "install git 2.32 or newer in a system place, then ask again",
            ),
            Self::Parent => setup(
                "the folder for the network step is not private to you: remote git refuses it".to_owned(),
                "make it a real folder that only you can use (not a link, no access for group or others)",
            ),
            Self::NotVetted => setup("the network step was not vetted for this store".to_owned(), REPORT),
            Self::NoPin => setup(
                "this git cannot pin the address of an https host (it needs 2.37): remote git refuses it".to_owned(),
                "install git 2.37 or newer in a system place, or use an ssh origin",
            ),
            Self::TooLong => Hint::model(
                Cond::RemoteReadable,
                "the output of the network step was too long to read",
                "tell the user",
            ),
            Self::Io(_) | Self::Jail(_) => setup(
                "the network step could not be started".to_owned(),
                "check that git and ssh can run here, then ask again",
            ),
        }
    }
}

/// A push the remote took whose tip the store could not record. `has` is
/// the commit origin/`branch` now has.
pub fn tip_hint(branch: &str, has: &str) -> Hint {
    let why = format!(
        "the push went out and origin/{branch} has {has}, but the local copy of origin's history was not updated"
    );
    let fix = "run git_fetch; do not push this commit again";
    Hint::model(Cond::TipKept, why, fix)
}

/// What is wrong with an ssh config file and how to fix it.
fn ssh_config_hint(path: &Path, why: SshConfigWhy) -> Hint {
    let path = shown(&path.to_string_lossy());
    let (why, fix) = match why {
        SshConfigWhy::Unreadable => (
            format!("{path} cannot be read (permissions, or not a file or folder)"),
            "fix it or remove it from your ssh config".to_owned(),
        ),
        SshConfigWhy::NotUtf8 => (
            format!("{path} is not valid UTF-8 text, so it cannot be read as an ssh config"),
            "fix or remove it".to_owned(),
        ),
        SshConfigWhy::TooMany => (
            format!(
                "your ssh config includes more than {} files (at {path})",
                guard::MAX_FILES
            ),
            "shorten the Include list".to_owned(),
        ),
        SshConfigWhy::TooDeep => (
            format!(
                "your ssh config nests Include more than {} levels deep (at {path})",
                guard::MAX_DEPTH
            ),
            "flatten the chain".to_owned(),
        ),
        SshConfigWhy::Unresolved => (
            format!("{path} cannot be resolved (dangling link, loop or ..)"),
            "fix or remove it".to_owned(),
        ),
    };
    Hint::user(Cond::NetSetupSafe, why, fix)
}

/// A limit as the user reads it: whole GiB or MiB when it is one.
fn human_bytes(bytes: u64) -> String {
    const MIB: u64 = 1 << 20;
    match bytes {
        b if b >= MIB << 10 && b.is_multiple_of(MIB << 10) => format!("{} GiB", b >> 30),
        b if b >= MIB && b.is_multiple_of(MIB) => format!("{} MiB", b >> 20),
        b => format!("{b} bytes"),
    }
}

/// What a refused setting or variable is and how to fix it.
fn env_hint(name: &str) -> Hint {
    let (why, fix) = match name {
        "HOME" => (
            "HOME is not an absolute path and no passwd home was found",
            "set HOME to an absolute path",
        ),
        "writable" => (
            "no place a worker can write was given to check against",
            REPORT,
        ),
        "fsize" => ("the file size limit of the network step is 0", REPORT),
        "data_limit" => ("the memory limit of the network step is 0", REPORT),
        "store_max" => (
            "the store size limit is 0 or above the file size limit (a repack cannot write a pack past it)",
            REPORT,
        ),
        other => {
            return Hint::user(
                Cond::NetSetupSafe,
                format!("{other} leads into a place a worker can write"),
                "set it to a private absolute path",
            );
        }
    };
    Hint::user(Cond::NetSetupSafe, why, fix)
}

/// Why the session bus address was refused and the fix.
fn dbus_hint(why: &DbusFault) -> Hint {
    const FIX: &str = "use a `unix:path=` address or unset it";
    let (why, fix) = match why {
        DbusFault::Empty => (
            "DBUS_SESSION_BUS_ADDRESS is empty or has an empty alternative".to_owned(),
            FIX.to_owned(),
        ),
        DbusFault::Malformed(part) => (
            format!(
                "DBUS_SESSION_BUS_ADDRESS has a part that is not `transport:key=value` ({})",
                shown(part)
            ),
            FIX.to_owned(),
        ),
        DbusFault::Escape(value) => (
            format!(
                "DBUS_SESSION_BUS_ADDRESS has a value with bad escaping ({})",
                shown(value)
            ),
            FIX.to_owned(),
        ),
        DbusFault::Transport(name) => (
            format!(
                "DBUS_SESSION_BUS_ADDRESS uses the transport {}, which may run a program or find its socket elsewhere and cannot be judged",
                shown(name)
            ),
            FIX.to_owned(),
        ),
        DbusFault::Key(transport, key) => (
            format!(
                "DBUS_SESSION_BUS_ADDRESS has the key {} for {}, which cannot be judged",
                shown(key),
                shown(transport)
            ),
            FIX.to_owned(),
        ),
        DbusFault::Abstract => (
            "DBUS_SESSION_BUS_ADDRESS names an abstract socket, which cannot be judged like a path"
                .to_owned(),
            FIX.to_owned(),
        ),
        DbusFault::Runtime => (
            "DBUS_SESSION_BUS_ADDRESS says runtime=yes but XDG_RUNTIME_DIR is not an absolute path"
                .to_owned(),
            format!("set XDG_RUNTIME_DIR or {FIX}"),
        ),
        DbusFault::Relative(path) => (
            format!(
                "DBUS_SESSION_BUS_ADDRESS names a path that is not absolute ({})",
                shown(path)
            ),
            FIX.to_owned(),
        ),
    };
    Hint::user(
        Cond::NetSetupSafe,
        format!("{why}: remote git refuses it"),
        fix,
    )
}

/// Which git config path was refused, why, and the fix.
fn origin_hint(why: OriginError, path: &Path) -> Hint {
    let path = shown(&path.to_string_lossy());
    let (why, fix) = match why {
        OriginError::Unjudgeable => (
            format!("{path} cannot be expanded or judged here"),
            ABSOLUTE,
        ),
        OriginError::Unresolved => (
            format!("{path} cannot be resolved (dangling link, loop or ..)"),
            "fix or remove it",
        ),
        OriginError::Relative => (
            format!("{path} is not an absolute path in your git config"),
            "write it as an absolute path",
        ),
        OriginError::Writable => (
            format!("{path} is in a place a worker can write: remote git refuses to read it"),
            WRITABLE,
        ),
        OriginError::Malformed => (
            "the list of your git config files could not be read: remote git refuses it".to_owned(),
            "check that `git config --list --show-origin` works in this repo",
        ),
        OriginError::Source => (
            format!("{path} is a git config source other than a file: remote git refuses it"),
            "use a plain config file",
        ),
    };
    Hint::user(Cond::NetSetupSafe, why, fix)
}

impl From<io::Error> for NetFault {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The text of a finished step, as git printed it (no cleaning: it is parsed).
pub fn raw(done: &Done) -> String {
    String::from_utf8_lossy(&done.capture.bytes()).into_owned()
}

/// Why a step that did not end well ended: its stderr, its status (a signal
/// counts as `128 + n`, so SIGXFSZ reads as over the file size limit) and the
/// timeout.
pub fn failure_of(done: &Done) -> NetFailure {
    let ended = &done.ended;
    let exit = exit_of(ended.exit, ended.signal);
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

/// Proof that the URLs of one store went through every check, in this
/// order: git version, config files, effective URLs, resolved host and
/// address. Only [`vet`] makes one, and every network step takes it, so no
/// step runs on an unvetted URL. It holds the URLs it vetted and the address
/// each one is pinned to.
#[derive(Debug)]
pub struct Vetted {
    store: PathBuf,
    fetch: Target,
    push: Option<Target>,
}

impl Vetted {
    pub fn fetch_url(&self) -> &RemoteUrl {
        &self.fetch.url
    }

    /// The `HostKeyAlias` of the user's ssh config when one applies to the
    /// fetch host: the name ssh checks the host key under instead of the
    /// host itself or `[host]:port` (#973, 3.20).
    pub fn host_key_alias(&self) -> Option<&str> {
        let Target { host, alias, .. } = &self.fetch;
        let derived = alias == host || alias.starts_with(&format!("[{host}]:"));
        (!derived).then_some(alias.as_str())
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
    // A `http.<url>.*` setting beats a plain `-c`, so each one is set for the
    // URL as well. A proxy added after the vetting is cleared here, and a
    // scoped `curloptResolve` of the user cannot beat the pin.
    let (url, resolve) = (target.url.as_str(), format!("{}:{port}:{ip}", target.host));
    let mut out: Vec<String> = [
        format!("http.curloptResolve={resolve}"),
        format!("http.{url}.curloptResolve={resolve}"),
        format!("http.{url}.followRedirects=false"),
        "http.proxy=".to_owned(),
        format!("http.{url}.proxy="),
        format!("remote.{REMOTE}.proxy="),
    ]
    .into_iter()
    .flat_map(|setting| ["-c".to_owned(), setting])
    .collect();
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
    exec_within(ctx, read, program, argv, cwd, target, ctx.timeout).await
}

/// [`exec`] with its own time limit.
async fn exec_within(
    ctx: &NetCtx,
    read: Read<'_>,
    program: &Path,
    argv: Vec<String>,
    cwd: &Path,
    target: Option<&Target>,
    limit: Duration,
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
        timeout: limit,
    };
    #[cfg(test)]
    let argv = run.argv.clone();
    let done = spawn_net(run, ctx.fsize, Some(ctx.data_limit)).await?;
    #[cfg(test)]
    record_step(argv, &done);
    Ok(done)
}

#[cfg(test)]
thread_local! {
    /// How each step of this test thread ended, so that a failed test can say
    /// which one failed and with what (#1094).
    static STEPS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Notes a step in [`STEPS`]: its arguments without the `-c` settings, how it
/// ended and, unless it exited 0, what it printed.
#[cfg(test)]
fn record_step(argv: Vec<OsString>, done: &Done) {
    let mut args = argv.into_iter();
    let mut shown = Vec::new();
    while let Some(arg) = args.next() {
        if arg == "-c" {
            args.next();
        } else {
            shown.push(arg);
        }
    }
    let said = if succeeded(done) {
        String::new()
    } else {
        raw(done)
    };
    STEPS.with_borrow_mut(|steps| steps.push(format!("{shown:?} -> {:?}\n{said}", done.ended)));
}

/// The names that hold a file, a folder or a socket: none may lead into a
/// place a worker can write. The bus address is parsed whole (every
/// alternative, every path-like key, decoded; #1063): what cannot be judged is
/// refused, an abstract socket included (#973, 3.15).
fn vet_env_paths(env: &[(OsString, OsString)], writable: &[PathBuf]) -> Result<(), NetFault> {
    const NAMES: [&str; 6] = [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_RUNTIME_DIR",
        "SSH_AUTH_SOCK",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
    ];
    let vet = |name: &str, path: &str| {
        if path.starts_with('/') && vet_files(&[PathBuf::from(path)], writable).is_err() {
            return Err(NetFault::Env(name.to_owned()));
        }
        Ok(())
    };
    let runtime = env
        .iter()
        .find(|(n, _)| n == "XDG_RUNTIME_DIR")
        .and_then(|(_, v)| v.to_str().map(str::to_owned));
    for (name, value) in env {
        let name = name.to_string_lossy();
        let vetted = name == "DBUS_SESSION_BUS_ADDRESS" || NAMES.contains(&name.as_ref());
        if !vetted {
            continue;
        }
        let Some(text) = value.to_str() else {
            return Err(NetFault::EnvText(name.into_owned()));
        };
        if name == "DBUS_SESSION_BUS_ADDRESS" {
            // libdbus reads an empty or blank address as unset: nothing to judge.
            if text.trim().is_empty() {
                continue;
            }
            for path in dbus_paths(text, runtime.as_deref()).map_err(NetFault::Dbus)? {
                vet(&name, &path)?;
            }
        } else {
            vet(&name, text)?;
        }
    }
    Ok(())
}

/// One git call in the store that opens no connection (config and URL reads).
async fn net_run(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    argv: Vec<String>,
) -> Result<Done, NetFault> {
    exec(ctx, read, &ctx.git, argv, store.path(), None).await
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

/// The home git reads in the step: the `HOME` of the step's environment (the
/// one `net_env` passes), else the passwd home. No home at all is refused.
fn step_home(read: Read<'_>, passwd: Option<PathBuf>) -> Result<PathBuf, NetFault> {
    absolute(read, "HOME")
        .or(passwd)
        .ok_or_else(|| NetFault::Env("HOME".to_owned()))
}

/// What `net_env` passes for a path variable: absolute values only.
fn absolute(read: Read<'_>, name: &str) -> Option<PathBuf> {
    read(name)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

/// The `XDG_CONFIG_HOME` git reads in the step (empty and relative values are
/// not passed, so they count as unset).
fn step_xdg(read: Read<'_>) -> Option<PathBuf> {
    absolute(read, "XDG_CONFIG_HOME")
}

/// Checks every config file the store would read (`origins_argv`):
/// none may be in a place a worker can write, directly, through a link or
/// through an include. Run it before each network step.
async fn origins_ok(ctx: &NetCtx, read: Read<'_>, store: &NetStore) -> Result<(), NetFault> {
    let passwd = ctx.passwd_home.clone().or_else(passwd_home);
    let home = step_home(read, passwd.clone())?;
    let xdg = step_xdg(read);
    // Git reads the step's home; ssh, and a step without `HOME`, the passwd one.
    for home in [Some(&home), passwd.as_ref()].into_iter().flatten() {
        vet_files(
            &git_config_files(home, xdg.as_deref(), Path::new("/etc")),
            &ctx.writable,
        )?;
    }
    let done = net_run(ctx, read, store, origins_argv(store.safe())).await?;
    check_origins_at(&output(&done)?, &ctx.writable, Some(&home))
        .map_err(|(why, path)| NetFault::Origin(why, path))
}

/// Keeps the store under `store_max` bytes: past it the store is packed
/// together (unjailed, no network), and if it is still over the step is
/// refused with [`NetFault::StoreTooBig`], never left to grow.
async fn check_size(ctx: &NetCtx, read: Read<'_>, store: &NetStore) -> Result<(), NetFault> {
    if tree_bytes(store.path())? <= ctx.store_max {
        return Ok(());
    }
    let done = net_run(ctx, read, store, repack_argv(store.safe())).await?;
    // A repack that hit the file size limit: the history does not fit.
    let too_big = || NetFault::StoreTooBig(store.path().to_path_buf(), ctx.store_max);
    if !succeeded(&done) && failure_of(&done) == NetFailure::FileTooBig {
        return Err(too_big());
    }
    output(&done)?;
    if tree_bytes(store.path())? <= ctx.store_max {
        return Ok(());
    }
    Err(too_big())
}

/// The bytes of every file under `dir`; links are counted as links, never
/// followed.
fn tree_bytes(dir: &Path) -> io::Result<u64> {
    let (mut total, mut todo) = (0, vec![dir.to_path_buf()]);
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                todo.push(entry.path());
            } else {
                total += meta.len();
            }
        }
    }
    Ok(total)
}

/// The one URL the run will use, after the global `insteadOf` (and, for a
/// push, `pushInsteadOf`), validated again. Zero or several values are
/// refused: the store config is the only source of the URL.
async fn effective_urls(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    push: bool,
) -> Result<RemoteUrl, NetFault> {
    let done = net_run(ctx, read, store, get_url_argv(store.safe(), push)).await?;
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
    store: &NetStore,
    url: &RemoteUrl,
    target: Option<&Target>,
) -> Result<String, NetFault> {
    let home = ctx.passwd_home.clone().or_else(passwd_home);
    let config = ssh_config_files(ctx.ssh_config.as_deref(), home.as_deref())?;
    vet_files(&config, &ctx.writable)?;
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
    let done = exec(ctx, read, &ctx.ssh, argv, store.path(), None).await?;
    let text = output(&done)?;
    check_ssh_g(&text)?;
    vet_files(&files_named_by(&text, home.as_deref())?, &ctx.writable)?;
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
    store: &NetStore,
    url: &RemoteUrl,
) -> Result<(String, String), NetFault> {
    if url.scheme() == Scheme::Https {
        return Ok((url.name().to_owned(), url.name().to_owned()));
    }
    let text = ssh_g(ctx, read, store, url, None).await?;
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

/// How long one lookup may take: a budget of its own, never past the timeout
/// of the step.
const LOOKUP_BUDGET: Duration = Duration::from_secs(10);
/// Lookups that may be running at once for one repo.
const LOOKUPS_MAX: usize = 4;
// A lookup that timed out keeps its thread until the resolver returns, so it
// is counted in its repo's gate until then, not until the timeout.

/// The lookup gate of the repo whose store folder is `key`: one counter per
/// repo, so a repo whose lookups hang cannot starve another repo's (#973,
/// 3.19). One counter is kept for each repo seen by the process.
fn gate_of(key: &str) -> &'static AtomicUsize {
    static GATES: std::sync::Mutex<Vec<(String, &'static AtomicUsize)>> =
        std::sync::Mutex::new(Vec::new());
    let mut gates = GATES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, gate)) = gates.iter().find(|(name, _)| name == key) {
        return gate;
    }
    let gate: &'static AtomicUsize = Box::leak(Box::new(AtomicUsize::new(0)));
    gates.push((key.to_owned(), gate));
    gate
}

fn lookup_budget(timeout: Duration) -> Duration {
    timeout.min(LOOKUP_BUDGET)
}

fn unreachable(host: &str) -> NetFault {
    NetFault::Failed(NetFailure::Unreachable(Some(host.to_owned())))
}

/// Frees a lookup slot when the lookup's thread ends.
struct Slot(&'static AtomicUsize);

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Looks `host` up with the injected resolver, off the async threads, and
/// refuses it when any address is local (loopback, private, link-local,
/// CGNAT, reserved) or the one it pins is one of this machine's own. Pins the
/// first IPv4 address (the first one when there is none): the connection goes
/// there, not to a second lookup. Only the pinned address is asked about
/// `is_own`: the others are never connected to.
async fn pin_target(
    ctx: &NetCtx,
    url: RemoteUrl,
    names: (String, String),
    version: (u32, u32),
    repo: &str,
) -> Result<Target, NetFault> {
    pin_gated(ctx, url, names, version, (gate_of(repo), LOOKUPS_MAX)).await
}

/// [`pin_target`] with its own lookup gate: the counter and its cap.
async fn pin_gated(
    ctx: &NetCtx,
    url: RemoteUrl,
    (host, alias): (String, String),
    version: (u32, u32),
    (gate, cap): (&'static AtomicUsize, usize),
) -> Result<Target, NetFault> {
    if url.scheme() == Scheme::Https && version < (2, 37) {
        return Err(NetFault::NoPin);
    }
    let timed_out = || NetFault::Failed(NetFailure::LookupTimeout(host.clone()));
    // Over the cap the lookup is not started: it counts as late.
    let taken = gate.fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
        (n < cap).then_some(n + 1)
    });
    if taken.is_err() {
        return Err(timed_out());
    }
    let slot = Slot(gate);
    let (resolver, name) = (Arc::clone(&ctx.resolver), host.clone());
    let lookup = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let ips = resolver.lookup(&name)?;
        let ip = pick(&ips);
        let local = ips.iter().any(|ip| is_local(*ip)) || ip.is_some_and(|ip| resolver.is_own(ip));
        io::Result::Ok((ip, local))
    });
    let (ip, local) = match tokio::time::timeout(lookup_budget(ctx.timeout), lookup).await {
        Err(_) => return Err(timed_out()),
        Ok(Err(e)) => return Err(io::Error::other(e).into()),
        Ok(Ok(Err(_))) => return Err(unreachable(&host)),
        Ok(Ok(Ok(found))) => found,
    };
    if local {
        return Err(NetFault::LocalHost(host));
    }
    let ip = ip.ok_or_else(|| unreachable(&host))?;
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
    store: &NetStore,
    url: &RemoteUrl,
) -> Result<(), NetFault> {
    const NAMES: [&str; 4] = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"];
    if NAMES
        .iter()
        .any(|name| read(name).is_some_and(|v| !v.is_empty()))
    {
        return Err(NetFault::Failed(NetFailure::ProxySet));
    }
    // `http.proxy` (and `http.<url>.proxy`), then `remote.<name>.proxy`.
    for argv in [
        proxy_argv(store.safe(), url),
        remote_proxy_argv(store.safe()),
    ] {
        let done = net_run(ctx, read, store, argv).await?;
        match (done.ended.exit, done.ended.timed_out) {
            (Some(0), false) if !raw(&done).trim().is_empty() => {
                return Err(NetFault::Failed(NetFailure::ProxySet));
            }
            (Some(0 | 1), false) => {}
            _ => return Err(NetFault::Failed(failure_of(&done))),
        }
    }
    Ok(())
}

/// One effective URL, checked and pinned. For ssh the final `ssh -G`, with the
/// pin, must still say the connection goes to the vetted address.
async fn vet_url(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    push: bool,
    version: (u32, u32),
) -> Result<Target, NetFault> {
    let url = effective_urls(ctx, read, store, push).await?;
    if url.scheme() == Scheme::Https {
        check_no_proxy(ctx, read, store, &url).await?;
    }
    let names = check_resolved_host(ctx, read, store, &url).await?;
    let target = pin_target(ctx, url, names, version, &store.name()).await?;
    if target.url.scheme() != Scheme::Https {
        let text = ssh_g(ctx, read, store, &target.url, Some(&target)).await?;
        let host = text.lines().find_map(|l| l.strip_prefix("hostname "));
        if host.map(str::trim) != Some(target.ip.to_string().as_str()) {
            return Err(NetFault::SshOption("hostname".to_owned()));
        }
    }
    Ok(target)
}

/// The only way to a [`Vetted`]: the git version, the config files, the
/// effective URL (and, for a push, the push URL: `pushInsteadOf` can send it
/// elsewhere), and for each URL its resolved host and addresses.
pub async fn vet(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    op: RemoteOp,
) -> Result<Vetted, NetFault> {
    let version = check_git_version(ctx, read).await?;
    origins_ok(ctx, read, store).await?;
    check_size(ctx, read, store).await?;
    let fetch = vet_url(ctx, read, store, false, version).await?;
    let push = if op == RemoteOp::Push {
        Some(vet_url(ctx, read, store, true, version).await?)
    } else {
        None
    };
    Ok(Vetted {
        store: store.path().to_path_buf(),
        fetch,
        push,
    })
}

/// One network step: runs `argv` in the store against the vetted
/// address of the fetch URL, or of the push URL.
async fn step(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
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
        .filter(|_| vetted.store == store.path())
        .ok_or(NetFault::NotVetted)?;
    let argv = pinned(argv, target);
    let limit = if push { ctx.push_limit() } else { ctx.timeout };
    let dir = store.path();
    exec_within(ctx, read, &ctx.git, argv, dir, Some(target), limit).await
}

/// The network fetch of one branch into the store.
pub async fn fetch(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    branch: &str,
) -> Result<Done, NetFault> {
    let argv = fetch_argv(store.safe(), branch).map_err(NetFault::Path)?;
    step(ctx, read, store, vetted, false, argv).await
}

/// The commit the network fetch brought.
pub async fn fetched_sha(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
) -> Result<Done, NetFault> {
    let argv = fetched_sha_argv(store.safe());
    step(ctx, read, store, vetted, false, argv).await
}

/// The branch the server calls its default, and the tip of `branch`.
pub async fn ls_remote(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    branch: &str,
) -> Result<Done, NetFault> {
    let argv = ls_remote_argv(store.safe(), branch).map_err(NetFault::Path)?;
    step(ctx, read, store, vetted, false, argv).await
}

/// Whether the remote has no branch at all (`ls-remote --heads --exit-code`
/// ends 2). Any other ending, a failure included, says it is not known to be
/// empty.
pub async fn is_empty(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
) -> Result<bool, NetFault> {
    let argv = heads_probe_argv(store.safe());
    let done = step(ctx, read, store, vetted, false, argv).await?;
    Ok(done.ended.exit == Some(2) && !done.ended.timed_out)
}

/// Pushes one commit to one branch, to the vetted push URL.
pub async fn push(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    sha: &str,
    branch: &PushBranch,
) -> Result<Done, NetFault> {
    let argv = push_argv(store.safe(), sha, branch).map_err(NetFault::Path)?;
    // The fetch, the import and the export took time since `vet`: the config
    // files are judged once more, right before anything is sent (#973, 5.0).
    (origins_ok(ctx, read, store).await).map_err(|f| NetFault::Unsent(Box::new(f)))?;
    let done = step(ctx, read, store, vetted, true, argv).await?;
    // The remote has it: the next export leaves its closure out. The push went
    // out whatever happens here, so a failure is its own visible fault.
    let took = matches!(
        parse_push_porcelain(&raw(&done)),
        Some(PushResult::Pushed | PushResult::UpToDate)
    );
    if succeeded(&done) && took {
        set_tip(ctx, read, store, vetted, branch.as_str(), sha)
            .await
            .map_err(|_| NetFault::TipNotKept)?;
    }
    Ok(done)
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

/// Records the commit a vetted fetch brought as the tip of `branch`: the ref
/// the next fetch negotiates with. Only through a store that was vetted.
pub async fn set_tip(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    branch: &str,
    sha: &str,
) -> Result<(), NetFault> {
    let argv = set_tip_argv(store.safe(), branch, sha).map_err(NetFault::Path)?;
    if vetted.store != store.path() {
        return Err(NetFault::NotVetted);
    }
    output(&net_run(ctx, read, store, argv).await?).map(drop)
}

/// Packs the store together once it holds more than [`REPACK_AFTER`] packs
/// (every fetch keeps one). Returns whether it ran.
pub async fn repack(ctx: &NetCtx, read: Read<'_>, store: &NetStore) -> Result<bool, NetFault> {
    let packs = std::fs::read_dir(store.path().join("objects/pack"))?
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "pack"))
        .count();
    if packs <= REPACK_AFTER {
        return Ok(false);
    }
    output(&net_run(ctx, read, store, repack_argv(store.safe())).await?)?;
    Ok(true)
}

/// The tips the store holds (the commits it got from origin or pushed).
pub async fn tips(ctx: &NetCtx, read: Read<'_>, store: &NetStore) -> Result<Vec<String>, NetFault> {
    let done = net_run(ctx, read, store, tips_argv(store.safe())).await?;
    parse_tips(&output(&done)?).map_err(NetFault::Path)
}

/// Whether the jailed export said the real repo lacks a commit it was told
/// to leave out (a store tip it never fetched): the complaint must name one
/// of `tips`, so a bad object or revision elsewhere is a broken export.
fn lacks_a_tip(stderr: &[u8], tips: &[String]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    ["bad object", "bad revision", "not a valid object"]
        .iter()
        .any(|sign| text.contains(sign))
        && tips
            .iter()
            .any(|tip| text.contains(&tip.to_ascii_lowercase()))
}

/// The jailed export of `sha` over the store tips: `pack-objects` in the real
/// repo's jail, its stdout streamed into a file of the store's `incoming/`
/// that lazarobox made (the jail never gets a path into the store). Past the
/// cap (`net.fsize`) the export is killed and dropped. The file is removed
/// on every way out but success.
pub async fn export(
    net: &NetCtx,
    ctx: &Ctx,
    repo: &Repo,
    store: &NetStore,
    sha: &str,
    read: Read<'_>,
) -> Result<Incoming, NetFault> {
    check_sha(sha).map_err(NetFault::Path)?;
    let held = tips(net, read, store).await?;
    let input = export_input(sha, &held).map_err(NetFault::Path)?;
    let (incoming, mut file) = store.new_export()?;
    let cap = net.fsize;
    // Its stderr is read for one sign: in the C locale, whatever the user's.
    let in_c = |name: &str| match name {
        "LC_ALL" => Some(OsString::from("C")),
        "LANG" | "LANGUAGE" => None,
        _ => read(name),
    };
    let start = |run| spawn_streaming(run, input, cap, move |chunk| file.write_all(chunk));
    let (done, ..) = jailed_with(
        ctx,
        &repo.dirs,
        export_argv(&repo.dir),
        true,
        &in_c,
        false,
        start,
    )
    .await
    .map_err(NetFault::Jail)?;
    let ended = &done.ended;
    if done.over {
        return Err(NetFault::Failed(NetFailure::ExportTooBig));
    }
    if ended.exit != Some(0) || ended.timed_out {
        let failure = if lacks_a_tip(&done.stderr, &held) {
            NetFailure::ExportNeedsFetch
        } else {
            NetFailure::ExportBroken
        };
        return Err(NetFault::Failed(failure));
    }
    Ok(incoming)
}

/// Verifies an export in the store, unjailed: `index-pack --strict`, the
/// pack and its index moved into `objects/pack`, the pinned `sha` a commit
/// there, and its closure above the tips complete. A failure removes what it
/// installed (a pack the store already had stays) and ends with
/// [`NetFailure::ExportBroken`].
pub async fn install_export(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    export: Incoming,
    sha: &str,
) -> Result<(), NetFault> {
    let broken = || NetFault::Failed(NetFailure::ExportBroken);
    check_sha(sha).map_err(NetFault::Path)?;
    let (pack, idx) = (export.pack(), export.idx());
    let (pack_arg, idx_arg) = (
        SafePath::new(pack).map_err(NetFault::Path)?,
        SafePath::new(&idx).map_err(NetFault::Path)?,
    );
    let indexed = net_run(
        ctx,
        read,
        store,
        index_pack_argv(store.safe(), &idx_arg, &pack_arg, ctx.fsize),
    );
    let indexed = indexed.await?;
    if !succeeded(&indexed) {
        return Err(broken());
    }
    // The name comes from index-pack's own output, and must be a hash.
    let printed = raw(&indexed);
    let hash = printed.trim().trim_start_matches("pack\t");
    check_sha(hash).map_err(|_| broken())?;
    let name = store
        .path()
        .join("objects/pack")
        .join(format!("pack-{hash}"));
    // From the first rename on, what was moved is removed on any way out but
    // success (a pack the store already had stays).
    let mut moved = Moved {
        files: [name.with_extension("pack"), name.with_extension("idx")],
        armed: !name.with_extension("pack").exists(),
    };
    std::fs::rename(pack, &moved.files[0])?;
    std::fs::rename(&idx, &moved.files[1])?;
    let checked = async {
        let rev = rev_parse_commit_argv(store.safe(), sha).map_err(NetFault::Path)?;
        let found = net_run(ctx, read, store, rev).await?;
        if !succeeded(&found) || raw(&found).trim() != sha {
            return Err(broken());
        }
        let walk = closure_argv(store.safe(), sha).map_err(NetFault::Path)?;
        if !succeeded(&net_run(ctx, read, store, walk).await?) {
            return Err(broken());
        }
        Ok(())
    };
    let result = checked.await;
    moved.armed &= result.is_err();
    result
}

/// The pack and index an install moved into `objects/pack`: removed when this
/// drops while `armed`, so no way out of the install leaves an orphan.
struct Moved {
    files: [PathBuf; 2],
    armed: bool,
}

impl Drop for Moved {
    fn drop(&mut self) {
        if self.armed {
            for file in &self.files {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Makes sure the store holds what the remote's `branch` points at as a tip:
/// reads where `branch` is from `listing` (the `ls-remote` of the caller, so
/// the remote is asked once) and fetches it when no store tip is that commit
/// (so the next export leaves its closure out). A branch the remote does not
/// have needs nothing.
pub async fn ensure_tip(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    branch: &str,
    listing: &str,
) -> Result<(), NetFault> {
    let Some(remote) = remote_tip(listing, branch) else {
        return Ok(());
    };
    ensure_ref(ctx, read, store, vetted, branch, &remote).await
}

/// For a branch the remote does not have: makes sure the store holds the
/// remote's default branch tip (the `HEAD` line of `listing`), so a new branch
/// is counted and exported above what the remote really has.
pub async fn ensure_default_tip(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    listing: &str,
) -> Result<(), NetFault> {
    let (Some(name), Some(tip)) = (remote_default(listing), remote_head(listing)) else {
        return Ok(());
    };
    ensure_ref(ctx, read, store, vetted, &name, &tip).await
}

/// Holds `remote` as the store tip of `branch`, fetching it when missing.
async fn ensure_ref(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    vetted: &Vetted,
    branch: &str,
    remote: &str,
) -> Result<(), NetFault> {
    if tips(ctx, read, store)
        .await?
        .iter()
        .any(|tip| tip == remote)
    {
        return Ok(());
    }
    output(&fetch(ctx, read, store, vetted, branch).await?)?;
    let got = output(&fetched_sha(ctx, read, store, vetted).await?)?;
    set_tip(ctx, read, store, vetted, branch, got.trim()).await
}

/// How many commits [`outgoing_in_store`] would list.
pub async fn outgoing_count_in_store(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    branch: &str,
    sha: &str,
    remote: Option<&str>,
) -> Result<usize, NetFault> {
    let argv =
        store_outgoing_count_argv(store.safe(), sha, branch, remote).map_err(NetFault::Path)?;
    let done = net_run(ctx, read, store, argv).await?;
    let count = parse_count(&output(&done)?);
    count.ok_or(NetFault::Failed(NetFailure::ExportBroken))
}

/// The commits of `sha` the remote lacks, listed in the store (never in the
/// user's repo): above the remote's `branch` tip, or above the store tips.
pub async fn outgoing_in_store(
    ctx: &NetCtx,
    read: Read<'_>,
    store: &NetStore,
    branch: &str,
    sha: &str,
    remote: Option<&str>,
) -> Result<Vec<String>, NetFault> {
    let argv = store_outgoing_argv(store.safe(), sha, branch, remote).map_err(NetFault::Path)?;
    let done = net_run(ctx, read, store, argv).await?;
    parse_tips(&output(&done)?).map_err(NetFault::Path)
}

/// The jailed import: fetches the store into
/// `refs/remotes/origin/<branch>` of the real repo. The store is read-only
/// in the jail; `protocol.file` is allowed for this call only.
pub async fn import(
    ctx: &Ctx,
    repo: &Repo,
    store: &NetStore,
    branch: &str,
    read: Read<'_>,
) -> Result<Ran, NetFault> {
    let argv = import_argv(&repo.dir, store.safe(), branch).map_err(NetFault::Path)?;
    let dirs = Dirs {
        ro: vec![store.path().to_path_buf()],
        rw: repo.dirs.rw.clone(),
    };
    jailed(ctx, &dirs, argv, false, read, true)
        .await
        .map_err(NetFault::Jail)
}

#[cfg(test)]
mod tests;
