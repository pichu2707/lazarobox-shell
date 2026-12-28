//! One turn of a CLI engine as a child process.
//!
//! - No shell: the program is the absolute path `find_on_path` found (or the
//!   jail helper) and every argument is one `argv` element.
//! - stdin gets the transcript and is then closed. The history never goes into
//!   `argv`, which `ps` shows.
//! - The working directory is a private empty folder and `TMPDIR` a private
//!   per-turn one, so a project file (`CLAUDE.md`, `AGENTS.md`) cannot steer
//!   the CLI and a jailed CLI has somewhere to write.
//! - The child leads its own process group. Dropping the turn (a cancel) or
//!   any way out of it kills the whole group.
//! - stdout is decoded as it arrives; the final event is held back until the
//!   process has exited, because a failing exit or the jail marker overrules a
//!   `Done` (see `core::ai::chat::cli::verdict`).
//! - Nothing here opens a credential file. The jail layout is built from
//!   paths and `symlink_metadata`/`canonicalize` only; the only file content
//!   read is the first bytes of the CLI itself (its shebang or ELF header).

use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::FutureExt;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{ChildStderr, ChildStdin, ChildStdout, Command},
    sync::mpsc,
    time::timeout,
};

mod home;
mod notes;

use super::fresh_decoder;
use crate::{
    core::ai::{
        chat::{
            adapters::{Job, Wire},
            cli::{Exit, STDERR_CAP, verdict},
            engine::{ChatError, StreamEvent},
            opencode,
            stream::StreamDecoder,
        },
        codex_install::{CodexInstall, codex_home_of},
        jail::{
            Cli, CliLayout, ELF_HEAD_BYTES, Interpreter, JailArgs, JailOff, JailPolicy,
            JailRefusal, JailSpec, JailSupport, Launch, Os, SeatbeltFault, ShimGrant, Untrusted,
            WriteCause, elf_interp_at, interp_path, is_scratch, jail_policy, jail_spec_with,
            launch, parse_shebang,
            rpath::{homebrew_openssl_files, macos_openssl_files, search_dirs, shebang_env},
        },
        tools::wiring,
    },
    runtime::{
        ai_detect::{self, find_on_path, wait_exit_unreaped},
        chat_store,
        jail::resolve,
        loopback::{Stop, TOO_LONG, Timeouts, Wait},
        proc::GroupKill,
        tools::pending,
    },
};

/// Size of one read from the child's pipes.
const READ_SIZE: usize = 16 * 1024;
/// How long a CLI gets to exit once it has said it is done (or closed stdout)
/// before its group is killed.
pub const EXIT_GRACE: Duration = Duration::from_secs(2);

pub const CANNOT_PREPARE_HOME: &str = "cannot prepare the private home of the CLI";

/// The longest reason appended to [`CANNOT_PREPARE_HOME`].
const REASON_CAP: usize = 160;
/// Starts the error of an orchestrator turn that could not get its tools.
const COORDINATOR_NO_TOOLS: &str = "the coordinator cannot get its tools";
/// What to do about it when the cause is a path others could write.
const COORDINATOR_FIX_PERMISSIONS: &str = "; run lazarobox from a folder not writable by group or \
     others, or assign another engine to orchestrate";
/// What to do about any other cause.
const COORDINATOR_FIX_ENGINE: &str = "; assign another engine to orchestrate";

/// What an orchestrator turn without its tools is told to do. Only a path
/// others can write is fixed by permissions; one that could not be inspected,
/// or any other cause, is not.
fn coordinator_advice(refusal: Option<&JailRefusal>) -> &'static str {
    match refusal {
        Some(JailRefusal::UntrustedInterpreter {
            why: Untrusted::Writable { .. },
            ..
        }) => COORDINATOR_FIX_PERMISSIONS,
        _ => COORDINATOR_FIX_ENGINE,
    }
}

pub const CANNOT_PREPARE: &str = "cannot prepare the private working directory";

/// A file the CLI is told about by path sits where its flag would be split.
pub const UNUSABLE_FILE_PATH: &str =
    "the data folder path has a comma or edge whitespace, which the CLI would read as two paths";

/// Everything a CLI turn needs from the machine. Built once at startup; the
/// tests build their own.
#[derive(Clone, Debug)]
pub struct CliEnv {
    /// The `PATH` the CLI is looked up in.
    pub path: OsString,
    /// `$HOME`, when it is an absolute path.
    pub home: Option<PathBuf>,
    /// `<data home>/lazarobox`, where the private folders live.
    pub data: Option<PathBuf>,
    pub jail: JailSupport,
    /// The program that applies the jail and execs the CLI. On Linux it is
    /// `/proc/self/exe`. Elsewhere it is a snapshot of this program's
    /// canonical path taken at startup: a binary replaced at that path after
    /// start is the one that runs (it takes write access as the same user),
    /// and a deleted one makes the spawn fail, which is never a bare run.
    pub helper: PathBuf,
    pub timeouts: Timeouts,
    /// See [`EXIT_GRACE`].
    pub grace: Duration,
    /// `$CODEX_HOME`, when it is an absolute path: codex keeps its login and
    /// state there instead of in `~/.codex`.
    pub codex_home: Option<PathBuf>,
    /// `$GEMINI_CLI_HOME`, when it is an absolute path: gemini keeps its
    /// state in `<it>/.gemini` instead of `~/.gemini`.
    pub gemini_home: Option<PathBuf>,
    /// Which CLIs have already had their login notice in this run (a bit
    /// each): the notice is shown once, not on every turn. Clones share it.
    pub noticed: Arc<AtomicU8>,
    /// This program's canonical executable, resolved once at startup (inside a
    /// jailed CLI `/proc/self/exe` is node): what an engine runs as its MCP
    /// shim. `None` turns the tools off.
    pub shim: Option<PathBuf>,
    /// Variables set for the child before the scrub runs. Empty in the app;
    /// the tests use it to give the child something to scrub, because the
    /// test process cannot change its own environment safely.
    pub(crate) inject: Vec<(OsString, OsString)>,
}

/// The program that applies the jail, and the jail support to use with it.
/// Linux re-execs `/proc/self/exe` (it survives an upgrade of the binary on
/// disk). Elsewhere there is no such path: the resolved `current_exe` is
/// used, and when it cannot be resolved there is no helper, so an available
/// jail becomes unavailable (a required CLI is refused, never run bare).
fn helper_for(
    os: Os,
    jail: JailSupport,
    exe: impl FnOnce() -> io::Result<PathBuf>,
) -> (PathBuf, JailSupport) {
    if os == Os::Linux {
        return (PathBuf::from("/proc/self/exe"), jail);
    }
    match exe() {
        Ok(exe) => (exe, jail),
        Err(_) => {
            let jail = match jail {
                JailSupport::Available { .. } => {
                    JailSupport::Unavailable(JailOff::NoSeatbelt(SeatbeltFault::NoHelper))
                }
                off @ JailSupport::Unavailable(_) => off,
            };
            (PathBuf::new(), jail)
        }
    }
}

/// Why an exempt CLI (claude on macOS) runs without the jail.
const EXEMPT_REASON: &str =
    "claude keeps its macOS Keychain login, so it never runs jailed on macOS";

/// The variable that makes gemini trust its working folder; only a wired
/// gemini turn sets it, so one inherited from the user's shell is dropped.
const GEMINI_TRUST_ENV: &str = "GEMINI_CLI_TRUST_WORKSPACE";

/// The variable that holds opencode's permissions; every turn sets it, so one
/// inherited from the user's shell is dropped.
const OPENCODE_CONTENT_ENV: &str = "OPENCODE_CONFIG_CONTENT";
/// Every variable with this prefix is dropped from the child's environment
/// (a switch of a later opencode version too), then the turn's own pinned
/// ones are set again.
const OPENCODE_PREFIX: &str = "OPENCODE_";

/// Variables the child never inherits: the agents it could be talked into
/// using (ssh, gpg, askpass helpers) and the state of an outer Claude Code
/// session, which would make the CLI think it runs inside one. Settings
/// (`ANTHROPIC_*`, proxy, certificates, XDG, `HOME`, `PATH`, the D-Bus
/// address a keyring login needs) are kept. The API key variables
/// (`GEMINI_API_KEY`, `GOOGLE_*`, `OPENAI_API_KEY`) pass through on purpose:
/// they are how the user logs in to the CLI.
const SCRUBBED: [&str; 13] = [
    GEMINI_TRUST_ENV,
    // Replace gemini's system prompt, or its settings and trusted folders,
    // with files of the user's.
    "GEMINI_SYSTEM_MD",
    "GEMINI_CLI_SYSTEM_SETTINGS_PATH",
    "GEMINI_CLI_SYSTEM_DEFAULTS_PATH",
    "GEMINI_CLI_TRUSTED_FOLDERS_PATH",
    "SSH_AUTH_SOCK",
    "SSH_AGENT_PID",
    "SSH_ASKPASS",
    "GIT_ASKPASS",
    "GPG_AGENT_INFO",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SSE_PORT",
];

impl CliEnv {
    /// The real machine: the process environment and `/proc/self/exe` as the
    /// jail helper (it survives an upgrade of the binary on disk).
    pub fn from_env(jail: JailSupport) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|h| h.is_absolute());
        let data = chat_store::resolve_path(
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
        .and_then(|db| db.parent().map(Path::to_path_buf));
        let (helper, jail) = helper_for(Os::CURRENT, jail, || {
            std::env::current_exe().and_then(fs::canonicalize)
        });
        Self {
            path: std::env::var_os("PATH").unwrap_or_default(),
            home,
            data,
            jail,
            helper,
            timeouts: Timeouts::CLI,
            grace: EXIT_GRACE,
            codex_home: std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
            gemini_home: std::env::var_os("GEMINI_CLI_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute()),
            noticed: Arc::default(),
            shim: std::env::current_exe()
                .and_then(fs::canonicalize)
                .ok()
                .filter(|p| p.is_absolute()),
            inject: Vec::new(),
        }
    }

    /// The same machine with another `PATH` (the process one extended with the
    /// login shell's). Never touches the process environment.
    pub fn with_path(mut self, path: OsString) -> Self {
        self.path = path;
        self
    }

    /// What the child gets set before the scrub: its `PATH` (the one the CLI
    /// was found on, so a script's `#!/usr/bin/env node` and the tools the CLI
    /// starts resolve the same way) and then `inject`, which wins.
    fn child_vars(&self) -> Vec<(OsString, OsString)> {
        let path = (OsString::from("PATH"), self.path.clone());
        std::iter::once(path)
            .chain(self.inject.iter().cloned())
            .collect()
    }
}

/// A private folder: created 0700, or an existing real folder of ours made
/// 0700. A symlink, a file or a foreign owner is refused.
pub(crate) fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            // SAFETY: geteuid has no preconditions and cannot fail.
            let me = unsafe { libc::geteuid() };
            if !meta.is_dir() || meta.uid() != me {
                return Err(io::Error::other("not a private folder"));
            }
            if meta.permissions().mode() & 0o777 != 0o700 {
                fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path),
        Err(e) => Err(e),
    }
}

/// Removes its folder when dropped: the turn ended, was cancelled or failed.
struct TmpDir(PathBuf);

impl Drop for TmpDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What is known of a process by its `comm`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Comm {
    /// Surely not there.
    Gone,
    /// There, with this `comm`.
    Is(String),
    /// It could not be checked (a failing `ps`, an unreadable file). Never
    /// read as gone: the sweeps keep what they cannot check.
    Unknown,
}

/// The `comm` of a process (`self` or a pid). Linux reads `/proc`; elsewhere
/// (macOS has none) `/bin/ps` answers, so the sweeps of a crashed run's
/// leftovers work there too. The two spellings differ (a short name, a full
/// path); [`alive_by_comm`] compares them by file name.
pub(crate) fn read_comm(who: &str) -> Comm {
    #[cfg(target_os = "linux")]
    {
        match fs::read_to_string(format!("/proc/{who}/comm")) {
            Ok(comm) => Comm::Is(comm),
            // No such pid, or it ended while it was read.
            Err(e)
                if e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(libc::ESRCH) =>
            {
                Comm::Gone
            }
            Err(_) => Comm::Unknown,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let pid = match who {
            "self" => std::process::id(),
            who => match who.parse() {
                Ok(pid) => pid,
                Err(_) => return Comm::Unknown,
            },
        };
        if !is_pid(pid) {
            return Comm::Gone;
        }
        comm_from_ps(
            std::process::Command::new("/bin/ps")
                .args(["-o", "comm=", "-p", &pid.to_string()])
                .output(),
        )
    }
}

/// Our own `comm`, when it can be read. Without it nobody can be told apart,
/// so the sweeps sweep nothing.
pub(crate) fn own_comm() -> Option<String> {
    match read_comm("self") {
        Comm::Is(comm) => Some(comm),
        Comm::Gone | Comm::Unknown => None,
    }
}

/// Whether `pid` can be a process id: positive and within `pid_t`. A larger
/// number is never asked of `ps`, which would reject it with an error.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn is_pid(pid: u32) -> bool {
    (1..=i32::MAX as u32).contains(&pid)
}

/// The outcome of `ps -o comm= -p PID`. Only `ps` ending with status 1 and
/// nothing on stdout says the process is [gone](Comm::Gone); a `ps` that cannot
/// run, ends any other way, or prints nothing or bytes that are not text says
/// nothing, which is [unknown](Comm::Unknown), never gone.
#[cfg_attr(target_os = "linux", allow(dead_code))]
fn comm_from_ps(out: io::Result<std::process::Output>) -> Comm {
    let Ok(out) = out else {
        return Comm::Unknown;
    };
    let Ok(text) = String::from_utf8(out.stdout) else {
        return Comm::Unknown;
    };
    let text = text.trim();
    match (out.status.code(), text.is_empty()) {
        (Some(0), false) => Comm::Is(text.to_owned()),
        (Some(1), true) => Comm::Gone,
        _ => Comm::Unknown,
    }
}

/// A `comm` as it is compared: its file name, cut to the 15 bytes Linux keeps
/// in `/proc/<pid>/comm` (macOS prints the whole path). `None` without a name.
fn comm_name(comm: &str) -> Option<&str> {
    let name = Path::new(comm.trim()).file_name()?.to_str()?;
    let mut end = name.len().min(15);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    Some(&name[..end])
}

/// Whether `pid` is a live process of this program (same `comm` as ours). A
/// recycled pid that now belongs to something else counts as dead. Our own pid
/// is always alive, and so is one that cannot be checked. (An instance in
/// another PID namespace that shares the data folder looks dead from here.)
#[cfg(test)]
fn is_lazarobox(pid: u32) -> bool {
    alive_by_comm(pid, own_comm().as_deref(), &|p| read_comm(&p.to_string()))
}

pub(crate) fn alive_by_comm(pid: u32, own: Option<&str>, read: &dyn Fn(u32) -> Comm) -> bool {
    if pid == std::process::id() {
        return true;
    }
    let Some(own) = own.and_then(comm_name) else {
        return false;
    };
    match read(pid) {
        Comm::Gone => false,
        Comm::Unknown => true,
        Comm::Is(comm) => comm_name(&comm) == Some(own),
    }
}

/// [`sweep_stale`] given our own `comm` and a way to read others'. Without our
/// own `comm` nobody can be told apart, so nothing is swept.
fn sweep_with(scratch: &Path, own: Option<&str>, read: &dyn Fn(u32) -> Comm) {
    if own.is_some() {
        sweep_stale(scratch, &|pid| alive_by_comm(pid, own, read));
    }
}

/// Best effort: removes the turn folders (`<pid>-<n>`) of runs that are gone
/// (crashed or killed before they could wipe their own). A folder whose pid
/// `alive` accepts, or whose name is not of that shape, stays.
fn sweep_stale(scratch: &Path, alive: &dyn Fn(u32) -> bool) {
    let Ok(entries) = fs::read_dir(scratch) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let pid = name
            .to_str()
            .and_then(|n| n.split_once('-'))
            .and_then(|(pid, turn)| turn.bytes().all(|b| b.is_ascii_digit()).then_some(pid))
            .and_then(|pid| pid.parse::<u32>().ok());
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if pid.is_some_and(|pid| is_dir && !alive(pid)) {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

static TURNS: AtomicU64 = AtomicU64::new(0);

/// The private folders of one turn.
struct Dirs {
    cwd: PathBuf,
    tmp: PathBuf,
    _guard: TmpDir,
}

impl Dirs {
    fn create(data: &Path) -> io::Result<Self> {
        ensure_private_dir(data)?;
        let cwd = data.join("cli-cwd");
        let scratch = data.join("cli-tmp");
        ensure_private_dir(&cwd)?;
        ensure_private_dir(&scratch)?;
        sweep_with(&scratch, own_comm().as_deref(), &|p| {
            read_comm(&p.to_string())
        });
        let own = scratch.join(format!(
            "{}-{}",
            std::process::id(),
            TURNS.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&own)?;
        let guard = TmpDir(own.clone());
        Ok(Self {
            cwd: fs::canonicalize(cwd)?,
            tmp: fs::canonicalize(own)?,
            _guard: guard,
        })
    }
}

/// Reads at most `max` bytes from the start of a file.
pub(crate) fn read_head(path: &Path, max: usize) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max as u64)
        .read_to_end(&mut head)
        .ok()?;
    Some(head)
}

/// Who must not be able to write a file or folder for it to be trusted.
#[derive(Clone, Copy)]
enum Rule {
    /// Neither group nor others: the AI CLI jail.
    Jail,
    /// Not others. The group may write only when the file is the user's, in
    /// the user's own group, and that group is private to the user. The
    /// update install: Debian's umask 002 makes `~/.cargo` 0775 with a
    /// private group, and the cargo behind it is the user's own. A shared
    /// group (`users`, `staff`) lets its other members swap the file, and a
    /// root-owned folder with group write is open to whoever is in its group.
    OwnGroup,
}

/// What is known about the owner of a file or folder, for [`Rule::open`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Owner {
    /// The file belongs to the user running lazarobox (not root, not another).
    user_is_me: bool,
    /// The file's group is the user's own (effective) group.
    group_is_mine: bool,
    /// That group is private to the user, see [`private_group`].
    group_private: bool,
}

impl Owner {
    /// Group write is harmless: only the user can be in the group.
    fn group_is_just_me(self) -> bool {
        self.user_is_me && self.group_is_mine && self.group_private
    }
}

impl Rule {
    /// Whether a file or folder of `mode` is writable under this rule.
    fn open(self, mode: u32, owner: Owner) -> bool {
        match self {
            Rule::Jail => mode & 0o022 != 0,
            Rule::OwnGroup => mode & 0o002 != 0 || (mode & 0o020 != 0 && !owner.group_is_just_me()),
        }
    }
}

/// Whether `group` is private to `user`: the user-private-group convention,
/// a group named like the user with no member but the user.
fn private_group(user: &str, group: &str, members: &[&str]) -> bool {
    !user.is_empty() && group == user && members.iter().all(|member| *member == user)
}

/// The name of the user `uid`, `None` when the lookup fails.
fn user_name(uid: libc::uid_t) -> Option<String> {
    let mut buf = vec![0u8; 1024];
    loop {
        // SAFETY: an all-zero `passwd` is a valid out-parameter.
        let mut entry: libc::passwd = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: `entry`, `buf` and `found` outlive the call, and the length
        // given is the buffer's own.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                &mut entry,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < LOOKUP_LIMIT {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() || entry.pw_name.is_null() {
            return None;
        }
        // SAFETY: on success `pw_name` is a NUL-terminated string in `buf`.
        let name = unsafe { std::ffi::CStr::from_ptr(entry.pw_name) };
        return name.to_str().ok().map(str::to_owned);
    }
}

/// The name and the explicit members of the group `gid`, `None` when the
/// lookup fails.
fn group_entry(gid: libc::gid_t) -> Option<(String, Vec<String>)> {
    let mut buf = vec![0u8; 1024];
    loop {
        // SAFETY: an all-zero `group` is a valid out-parameter.
        let mut entry: libc::group = unsafe { std::mem::zeroed() };
        let mut found: *mut libc::group = std::ptr::null_mut();
        // SAFETY: as for `getpwuid_r` above.
        let rc = unsafe {
            libc::getgrgid_r(
                gid,
                &mut entry,
                buf.as_mut_ptr().cast(),
                buf.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < LOOKUP_LIMIT {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() || entry.gr_name.is_null() {
            return None;
        }
        // SAFETY: on success `gr_name` is a NUL-terminated string in `buf`.
        let name = unsafe { std::ffi::CStr::from_ptr(entry.gr_name) }
            .to_str()
            .ok()?
            .to_owned();
        let mut members = Vec::new();
        let mut at = entry.gr_mem;
        // SAFETY: `gr_mem` is a NULL-terminated array of C strings in `buf`
        // (or null, which is no members).
        while !at.is_null() && unsafe { !(*at).is_null() } {
            let member = unsafe { std::ffi::CStr::from_ptr(*at) };
            members.push(member.to_str().ok()?.to_owned());
            at = unsafe { at.add(1) };
        }
        return Some((name, members));
    }
}

/// The largest buffer a name lookup may grow to before it counts as failed.
const LOOKUP_LIMIT: usize = 1 << 20;

/// Whether the user's own (effective) group is private to them. Any lookup
/// that fails says no: the group-write allowance fails closed.
pub(crate) fn own_group_is_private() -> bool {
    // SAFETY: `geteuid` and `getegid` have no arguments and cannot fail.
    let (uid, gid) = unsafe { (libc::geteuid(), libc::getegid()) };
    let (Some(user), Some((group, members))) = (user_name(uid), group_entry(gid)) else {
        return false;
    };
    let members: Vec<&str> = members.iter().map(String::as_str).collect();
    private_group(&user, &group, &members)
}

/// Whether the interpreter at `path` may run a CLI inside the jail. Its
/// canonical path must not be under a scratch folder (`/tmp`, `/var/tmp`, where
/// anyone can plant a program, and their `/private` spellings on macOS) and
/// neither its folder nor the file may be writable by group or others (they
/// could swap it).
fn interpreter_trust(path: &Path) -> Result<PathBuf, (PathBuf, Untrusted)> {
    trust(path, Rule::Jail)
}

/// `Ok` when the program at `exe` passes the trust check the tools need, else
/// the same sentence the chat shows when it turns them off (`--check-install`).
pub fn check_install(exe: &Path, home: Option<&Path>) -> Result<(), String> {
    interpreter_trust(exe).map(drop).map_err(|(path, why)| {
        let refusal = JailRefusal::UntrustedInterpreter { path, why };
        format!("tools would be off: {}", refusal.hint(home))
    })
}

/// Whether a path is under a scratch folder.
fn in_scratch(path: &Path) -> bool {
    is_scratch(path)
}

/// The mode, owner and group of a file or folder.
#[derive(Debug, PartialEq, Eq)]
struct Stat {
    mode: u32,
    uid: libc::uid_t,
    gid: libc::gid_t,
}

/// What reading a file or folder gave. A read that failed is `Unchecked`, not
/// writable: the notice must not blame the permissions for an I/O error.
fn judge(p: &Path, stat: io::Result<Stat>) -> Result<Stat, Untrusted> {
    stat.map_err(|e| Untrusted::Unchecked {
        path: p.to_path_buf(),
        kind: e.kind(),
    })
}

/// [`interpreter_trust`] under `rule`. The jail checks the file and its
/// folder; [`Rule::OwnGroup`] also checks every folder above, and the folders
/// that hold the link `path` itself when it is a link (a `cargo` that is a
/// link to `rustup`: whoever can write the link's folder can swap the link).
fn trust(path: &Path, rule: Rule) -> Result<PathBuf, (PathBuf, Untrusted)> {
    let Some(real) = resolve(path) else {
        return Err((path.to_path_buf(), Untrusted::Unresolvable));
    };
    if in_scratch(&real) {
        return Err((real, Untrusted::Scratch));
    }
    let group_private = matches!(rule, Rule::OwnGroup) && own_group_is_private();
    let closed = |p: &Path| {
        let stat = fs::metadata(p).map(|meta| Stat {
            mode: meta.permissions().mode(),
            uid: meta.uid(),
            gid: meta.gid(),
        });
        let stat = judge(p, stat)?;
        // SAFETY: `geteuid` and `getegid` have no arguments and cannot fail.
        let (me, my_group) = unsafe { (libc::geteuid(), libc::getegid()) };
        let owner = Owner {
            user_is_me: stat.uid == me,
            group_is_mine: stat.gid == my_group,
            group_private,
        };
        if !rule.open(stat.mode, owner) {
            return Ok(());
        }
        Err(Untrusted::Writable {
            paths: vec![p.to_path_buf()],
            foreign: if owner.user_is_me {
                Vec::new()
            } else {
                vec![p.to_path_buf()]
            },
            cause: WriteCause::of_mode(stat.mode),
        })
    };
    // The jail reports every path it refuses, so one command fixes them all;
    // the update install stops at the first.
    let mut offenders = Vec::new();
    let mut note = |result: Result<(), Untrusted>| match result {
        Err(Untrusted::Writable {
            paths,
            foreign,
            cause,
        }) if matches!(rule, Rule::Jail) => {
            offenders.push((paths, foreign, cause));
            Ok(())
        }
        other => other,
    };
    if let Err(why) = note(closed(&real)) {
        return Err((real, why));
    }
    let dirs = match rule {
        Rule::Jail => 1,
        Rule::OwnGroup => usize::MAX,
    };
    let mut seen = 0;
    for dir in real.ancestors().skip(1).take(dirs) {
        if let Err(why) = note(closed(dir)) {
            return Err((real, why));
        }
        seen += 1;
    }
    if !offenders.is_empty() {
        let cause = WriteCause::union(offenders.iter().map(|(_, _, cause)| *cause));
        // The folder first, then the file.
        let foreign: Vec<PathBuf> = offenders.iter().flat_map(|(_, f, _)| f.clone()).collect();
        let mut paths: Vec<PathBuf> = offenders.into_iter().flat_map(|(p, _, _)| p).collect();
        paths.sort_by_key(|path| path.components().count());
        return Err((
            real,
            Untrusted::Writable {
                paths,
                foreign,
                cause,
            },
        ));
    }
    if seen == 0 {
        return Err((real, Untrusted::Unresolvable));
    }
    if matches!(rule, Rule::OwnGroup) {
        let holder = path.parent().and_then(|dir| fs::canonicalize(dir).ok());
        let Some(holder) = holder else {
            return Err((real, Untrusted::Unresolvable));
        };
        if in_scratch(&holder) {
            return Err((real, Untrusted::Scratch));
        }
        for dir in holder.ancestors() {
            if let Err(why) = closed(dir) {
                return Err((real, why));
            }
        }
    }
    Ok(real)
}

/// The real path of the program at `path` when lazarobox may run it on its
/// own account: the [`interpreter_trust`] rule. Run that path, not `path`, so
/// what was checked is what runs.
pub(crate) fn trusted_real_path(path: &Path) -> Option<PathBuf> {
    interpreter_trust(path).ok()
}

/// [`trusted_real_path`] for the `cargo` of the update install: the user's own
/// group may write to it and to the folders above (see [`Rule::OwnGroup`]).
pub(crate) fn trusted_cargo_path(path: &Path) -> Option<PathBuf> {
    trust(path, Rule::OwnGroup).ok()
}

/// The interpreter a script asks for by bare name (`#!/usr/bin/env node`): the
/// one installed next to the CLI as it was found (npm, nvm, volta and the like
/// put `node` beside the global packages' `bin` links), else the first on
/// `PATH`. The first on `PATH` can be a different install whose libraries the
/// jail does not grant. A candidate that is not [trusted](interpreter_trust)
/// is skipped; when none is left the refusal names the first one skipped, or
/// the missing name.
fn interpreter_for(
    found: &Path,
    name: &str,
    path: &std::ffi::OsStr,
) -> Result<PathBuf, JailRefusal> {
    let beside = found.parent().into_iter().map(Path::to_path_buf);
    let listed = std::env::split_paths(path).filter(|dir| dir.is_absolute());
    let mut skipped = None;
    for candidate in beside
        .chain(listed)
        .filter_map(|dir| find_on_path(name, dir.as_os_str()))
    {
        match interpreter_trust(&candidate) {
            Ok(real) => return Ok(real),
            Err((path, why)) => {
                skipped.get_or_insert(JailRefusal::UntrustedInterpreter { path, why });
            }
        }
    }
    Err(skipped.unwrap_or_else(|| JailRefusal::NoInterpreter(name.to_owned())))
}

/// The ELF loader (`PT_INTERP`) of the executable at `path`. The program
/// headers are in the first bytes of the file; the string they point to can
/// be anywhere, so it is read from where they say. Only these two small reads
/// happen: the file is an executable, not a credential.
pub(crate) fn read_loader(path: &Path) -> Option<PathBuf> {
    let head = read_head(path, ELF_HEAD_BYTES)?;
    let (offset, size) = elf_interp_at(&head)?;
    let mut file = fs::File::open(path).ok()?;
    file.seek(SeekFrom::Start(offset)).ok()?;
    let mut raw = vec![0u8; size];
    file.read_exact(&mut raw).ok()?;
    interp_path(&raw)
}

/// The library folders the ELF executable at `path` names in its own search
/// path (`$ORIGIN` is its folder). Only small reads of the executable itself.
pub(crate) fn elf_search_dirs(path: &Path) -> Vec<PathBuf> {
    let (Some(head), Some(origin), Ok(file)) = (
        read_head(path, ELF_HEAD_BYTES),
        path.parent(),
        fs::File::open(path),
    ) else {
        return Vec::new();
    };
    search_dirs(&head, origin, &|offset, len| {
        let mut buf = vec![0u8; len];
        let mut filled = 0;
        while filled < len {
            let n = file
                .read_at(&mut buf[filled..], offset.checked_add(filled as u64)?)
                .ok()?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        Some(buf)
    })
}

/// The existing folders among `dirs`, resolved and without repeats.
fn existing_dirs(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for real in dirs.iter().filter_map(|d| resolve(d)) {
        if fs::metadata(&real).is_ok_and(|m| m.is_dir()) && !out.contains(&real) {
            out.push(real);
        }
    }
    out
}

/// The existing regular files among `files`, resolved and without repeats.
fn existing_files(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for real in files.iter().filter_map(|f| resolve(f)) {
        if fs::metadata(&real).is_ok_and(|m| m.is_file()) && !out.contains(&real) {
            out.push(real);
        }
    }
    out
}

/// What macOS needs on top of the layout: the `env` a `#!/usr/bin/env node`
/// script starts, and the OpenSSL config of a Homebrew `node`. Candidates
/// only; the caller keeps the ones that exist. Linux gets neither.
fn os_grants(os: Os, head: &[u8], interpreter: Option<&Path>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let helpers = shebang_env(os, head).into_iter().collect();
    let files = interpreter.map_or_else(Vec::new, |node| macos_openssl_files(os, node));
    (helpers, files)
}

/// The layout of the CLI at `binary`, and the spec the jail would enforce for
/// it, or why the layout cannot be jailed (a path the rules refuse, a CLI
/// that cannot be resolved).
fn jail_plan(
    env: &CliEnv,
    cli: Cli,
    binary: &Path,
    dirs: &Dirs,
    shim: Option<(&Path, &Path)>,
) -> Result<(CliLayout, JailSpec), JailRefusal> {
    let home_dir = env.home.as_deref().ok_or(JailRefusal::NoHome)?;
    let home = resolve(home_dir).ok_or_else(|| JailRefusal::HomeMissing(home_dir.to_path_buf()))?;
    let bin = resolve(binary).ok_or_else(|| JailRefusal::Unreadable(binary.to_path_buf()))?;
    let head =
        read_head(&bin, ELF_HEAD_BYTES).ok_or_else(|| JailRefusal::Unreadable(bin.clone()))?;
    let interpreter = match parse_shebang(&head) {
        Some(Interpreter::Path(path)) => {
            Some(resolve(&path).ok_or(JailRefusal::InterpreterMissing(path))?)
        }
        // `interpreter_for` returns a resolved, trusted path.
        Some(Interpreter::OnPath(name)) => Some(interpreter_for(binary, &name, &env.path)?),
        None => None,
    };
    // The file the kernel starts is the interpreter of a script, else the CLI.
    // A loader the file names must resolve to a regular file; anything else
    // (a folder, a pipe, a missing path) refuses the layout. The spec then
    // refuses a broad place such as `/tmp`.
    let loaders = match read_loader(interpreter.as_deref().unwrap_or(&bin)) {
        None => Vec::new(),
        Some(loader) => {
            let real = resolve(&loader).ok_or_else(|| JailRefusal::BadLoader(loader.clone()))?;
            if !fs::metadata(&real).is_ok_and(|meta| meta.is_file()) {
                return Err(JailRefusal::BadLoader(real));
            }
            vec![real]
        }
    };
    // The folders the started program names as its library path, and the
    // OpenSSL files a Homebrew build reads, are read-only rules. Nothing else
    // of an install is opened.
    let named = elf_search_dirs(interpreter.as_deref().unwrap_or(&bin));
    let (os_helpers, os_files) = os_grants(Os::CURRENT, &head, interpreter.as_deref());
    let mut data_files = existing_files(&homebrew_openssl_files(&named));
    for file in existing_files(&os_files) {
        if !data_files.contains(&file) {
            data_files.push(file);
        }
    }
    let shim = shim
        .map(|(exe, socket)| -> Result<ShimGrant, JailRefusal> {
            // The shim and its loader run inside the jail with whatever the
            // CLI is allowed, so they pass the check an interpreter does.
            let untrusted = |(path, why)| JailRefusal::UntrustedInterpreter { path, why };
            interpreter_trust(exe).map_err(untrusted)?;
            let loader = read_loader(exe)
                .map(|l| resolve(&l).ok_or(JailRefusal::BadLoader(l)))
                .transpose()?;
            if let Some(loader) = &loader {
                interpreter_trust(loader).map_err(untrusted)?;
            }
            let socket =
                resolve(socket).ok_or_else(|| JailRefusal::Unreadable(socket.to_path_buf()))?;
            Ok(ShimGrant {
                binary: exe.to_path_buf(),
                loader,
                socket,
            })
        })
        .transpose()?;
    let layout = CliLayout {
        cli,
        home,
        codex_home: env.codex_home.as_deref().and_then(resolve),
        gemini_home: match (cli, env.gemini_home.as_deref()) {
            (Cli::Gemini, Some(set)) => Some(
                home::checked_gemini_home(set, env.home.as_deref())
                    .map_err(JailRefusal::BadGeminiHome)?,
            ),
            _ => None,
        },
        binary: bin.clone(),
        interpreter,
        loaders,
        lib_dirs: existing_dirs(&named),
        data_files,
        helpers: existing_files(&os_helpers),
        shim,
        cwd: dirs.cwd.clone(),
        tmp: dirs.tmp.clone(),
    };
    let spec =
        jail_spec_with(&layout, &resolve)?.retain_existing(|p| fs::symlink_metadata(p).is_ok());
    Ok((layout, spec))
}

/// Why the CLI at `binary` would run without its jail here, in a few words
/// and in full: the system cannot jail, or its layout is refused. `None` when
/// it can be jailed (or cannot be told). Nothing is started.
pub(crate) fn jail_note(env: &CliEnv, cli: Cli, binary: &Path) -> Option<JailNote> {
    jail_note_with(Os::CURRENT, env, cli, binary)
}

/// A jail reason: `short` fits a menu row, `full` says what to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct JailNote {
    pub short: String,
    pub full: String,
}

/// The short form of [`jail_note_with`].
#[cfg(test)]
fn jail_note_on(os: Os, env: &CliEnv, cli: Cli, binary: &Path) -> Option<String> {
    jail_note_with(os, env, cli, binary).map(|n| n.short)
}

/// [`jail_note`] for a given system.
fn jail_note_with(os: Os, env: &CliEnv, cli: Cli, binary: &Path) -> Option<JailNote> {
    if jail_policy(cli, os) == JailPolicy::Exempt {
        let why = "uses macOS Keychain".to_owned();
        return Some(JailNote {
            short: why.clone(),
            full: why,
        });
    }
    let home = env.home.as_deref();
    if let JailSupport::Unavailable(off) = env.jail {
        return Some(match cli {
            Cli::Claude => JailNote {
                short: JailRefusal::Unsupported(off).short(home),
                full: off.text(),
            },
            Cli::Codex | Cli::Gemini | Cli::Opencode => JailNote {
                short: off.short_required(),
                full: off.text_required(),
            },
        });
    }
    let dirs = Dirs::create(env.data.as_deref()?).ok()?;
    let refusal = jail_plan(env, cli, binary, &dirs, None).err()?;
    let install = layout_of(env, cli, binary);
    Some(JailNote {
        short: refusal.short(home),
        full: refusal.hint_for(home, install),
    })
}

/// `(cli, layout)` for a message about codex's refused layout; `None` for
/// another CLI or a layout with no name. Only the text of a message reads it.
fn layout_of(env: &CliEnv, cli: Cli, binary: &Path) -> Option<(&'static str, &'static str)> {
    (cli == Cli::Codex)
        .then(|| codex_install(env, binary))
        .flatten()
        .and_then(CodexInstall::label)
        .map(|label| ("codex", label))
}

/// How the codex at `binary` is installed, from its real path and the real
/// `$CODEX_HOME` (else `~/.codex`). For messages only.
pub(crate) fn codex_install(env: &CliEnv, binary: &Path) -> Option<CodexInstall> {
    let real = resolve(binary)?;
    let state = codex_home_of(env.codex_home.as_deref(), env.home.as_deref())?;
    let state = resolve(&state).unwrap_or(state);
    Some(CodexInstall::detect(&real, &state))
}

/// The helper command line that runs `job` jailed, or why the layout cannot
/// be jailed.
fn jailed(
    env: &CliEnv,
    job: &Job,
    args: &[OsString],
    binary: &Path,
    dirs: &Dirs,
    shim: Option<&Wired>,
) -> Result<(PathBuf, Vec<OsString>), JailRefusal> {
    let grant = env.shim.as_deref().zip(shim.map(|w| w.socket.as_path()));
    let (layout, spec) = jail_plan(env, job.cli, binary, dirs, grant)?;
    let bin = layout.binary.clone();
    // A script starts through its interpreter, which is granted by exact
    // path. Left to the kernel, `#!/usr/bin/env node` would run `env`, which
    // the jail does not grant.
    let rest = args.iter().cloned();
    let (program, argv) = match layout.interpreter {
        Some(interpreter) => (
            interpreter,
            std::iter::once(bin.into_os_string()).chain(rest).collect(),
        ),
        None => (bin, rest.collect()),
    };
    let args = JailArgs {
        min_abi: None,
        arg0: None,
        spec,
        program,
        argv,
    };
    Ok((env.helper.clone(), args.render()))
}

/// The child process: no shell, the private folders, a scrubbed environment
/// and a process group of its own.
fn command(
    program: &Path,
    argv: Vec<OsString>,
    (cwd, tmp): (&Path, &Path),
    inject: &[(OsString, OsString)],
) -> Command {
    let mut command = Command::new(program);
    command
        .args(argv)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command.envs(inject.iter().map(|(k, v)| (k, v)));
    for name in SCRUBBED {
        command.env_remove(name);
    }
    // Any `OPENCODE_*` (opencode reads many, and new ones appear), inherited
    // or injected, is dropped; the turn's pinned ones come back below.
    let prefixed = |name: &OsStr| {
        name.as_encoded_bytes()
            .starts_with(OPENCODE_PREFIX.as_bytes())
    };
    for (name, _) in std::env::vars_os().chain(inject.iter().cloned()) {
        if prefixed(&name) {
            command.env_remove(name);
        }
    }
    // The wired turn's own value is set after the scrub, so it wins.
    command.envs(
        inject
            .iter()
            .filter(|(k, _)| {
                k == GEMINI_TRUST_ENV
                    || k == OPENCODE_CONTENT_ENV
                    || opencode::ENV.iter().any(|(pinned, _)| k == pinned)
            })
            .map(|(k, v)| (k, v)),
    );
    // The jail ignores a relative `$CODEX_HOME`, so the child must not use it.
    let codex_home = inject
        .iter()
        .rev()
        .find(|(k, _)| k == "CODEX_HOME")
        .map(|(_, v)| v.clone())
        .or_else(|| std::env::var_os("CODEX_HOME"));
    if codex_home.is_some_and(|v| !Path::new(&v).is_absolute()) {
        command.env_remove("CODEX_HOME");
    }
    command
        .env("NO_COLOR", "1")
        .env("TMPDIR", tmp)
        .kill_on_drop(true)
        .process_group(0);
    command
}

/// Spawns, retrying the one error a binary that is being written gives.
async fn spawn(
    program: &Path,
    argv: &[OsString],
    (cwd, tmp): (&Path, &Path),
    inject: &[(OsString, OsString)],
) -> io::Result<tokio::process::Child> {
    let mut attempt = 0;
    loop {
        match command(program, argv.to_vec(), (cwd, tmp), inject).spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempt < 4 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

async fn send(tx: &mpsc::Sender<StreamEvent>, event: StreamEvent) {
    let _ = tx.send(event).await;
}

async fn fail(tx: &mpsc::Sender<StreamEvent>, text: String) {
    send(tx, StreamEvent::Error(ChatError::Failed(text))).await;
}

/// What the turn runs: the program and its argv, and the private folders.
struct Plan {
    program: PathBuf,
    argv: Vec<OsString>,
    dirs: Dirs,
    /// Said to the user before the turn starts, when the CLI runs without the
    /// jail it would normally have.
    notice: Option<String>,
    /// The variables the child gets before the scrub.
    vars: Vec<(OsString, OsString)>,
    /// The engine gets the tool server: the config, the flags and the jail
    /// grant are all in.
    wired: bool,
    /// The working folder when it is not the shared empty one.
    cwd: Option<PathBuf>,
    /// The bit of `CliEnv::noticed` to set once `notice` is delivered.
    noticed_bit: u8,
    /// Why the tools are off and what to do, when they are: an orchestrator
    /// turn ends with it instead of running as text.
    tools_why: Option<String>,
}

impl Plan {
    /// The working folder and the `TMPDIR` the child starts with.
    fn folders(&self) -> (&Path, &Path) {
        let cwd = self.cwd.as_deref().unwrap_or(&self.dirs.cwd);
        (cwd, &self.dirs.tmp)
    }
}

/// The CLI's argv: the job's own, then the flag and path of each of the job's
/// files, in order. Each file is written into the turn's private temp folder
/// (0600, new), which the jail lets the CLI read and which is wiped after the
/// turn.
fn full_args(job: &Job, dirs: &Dirs) -> io::Result<Vec<OsString>> {
    let mut argv: Vec<OsString> = job.args.iter().map(OsString::from).collect();
    for file in &job.tmp_files {
        let path = dirs.tmp.join(file.name);
        // gemini splits a path flag on `,` and trims each part, so it would
        // load another path: refuse the turn instead.
        if !path.to_str().is_some_and(wiring::policy_flag_safe) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        write_private(&path, file.content.as_bytes())?;
        argv.extend([OsString::from(file.flag), path.into_os_string()]);
    }
    Ok(argv)
}

/// A new file, 0600, in the turn's private folder.
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?
        .write_all(bytes)
}

/// What the MCP tools add to a turn: flags, variables and the socket the jail
/// must let the engine reach.
struct Wired {
    args: Vec<OsString>,
    /// Flags of the text-only argv this wiring replaces (first match each).
    drops: Vec<&'static str>,
    vars: Vec<(OsString, OsString)>,
    socket: PathBuf,
    /// Where the engine runs instead of the shared empty folder, when its
    /// config is read from the working folder (gemini).
    cwd: Option<PathBuf>,
}

/// The files and folders `wire_mcp` may have made in the turn's folder. The
/// token is in some of them, so a turn that does not use them removes them
/// (the folder is wiped after the turn anyway).
fn unwrite_mcp(dirs: &Dirs) {
    let _ = fs::remove_file(dirs.tmp.join("mcp.json"));
    let _ = fs::remove_file(dirs.tmp.join(GEMINI_POLICY_FILE));
    let _ = fs::remove_dir_all(dirs.tmp.join(GEMINI_WORK_DIR));
}

/// The private working folder of a wired gemini, in the turn's folder: its
/// `.gemini/settings.json` is the workspace config gemini reads.
const GEMINI_WORK_DIR: &str = "work";
const GEMINI_POLICY_FILE: &str = "gemini-mcp-policy.toml";

/// Writes gemini's workspace settings (0600, in 0700 folders) and the policy
/// that allows our server; the working folder is the one to run in.
fn write_gemini(
    shim: &Path,
    dirs: &Dirs,
    wire: &wiring::McpWire,
) -> Option<(Vec<String>, PathBuf)> {
    let work = dirs.tmp.join(GEMINI_WORK_DIR);
    let policy = dirs.tmp.join(GEMINI_POLICY_FILE);
    let wiring = wiring::gemini(shim, &policy, wire)?;
    let config = work.join(".gemini");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&config)
        .ok()?;
    write_private(&config.join("settings.json"), wiring.settings.as_bytes()).ok()?;
    write_private(&policy, wiring.policy.as_bytes()).ok()?;
    Some((wiring.args, work))
}

/// What the engine is told about the tools, and writes the config file where
/// the engine takes one (claude's holds the token: 0600, in the turn folder
/// that is wiped). `None` when the job has no wire, there is no shim program,
/// the engine has no wiring, or the file cannot be written: the turn then
/// runs as text.
fn wire_mcp(env: &CliEnv, job: &Job, dirs: &Dirs) -> Option<Wired> {
    let wire = job.mcp.as_ref()?;
    let shim = env.shim.as_deref()?;
    let mut cwd = None;
    let (args, drops, vars) = match job.cli {
        // opencode's tools come later, over MCP: its jobs never carry a wire.
        Cli::Opencode => return None,
        Cli::Claude => {
            let path = dirs.tmp.join("mcp.json");
            let wiring = wiring::claude(shim, &path, wire)?;
            write_private(&path, wiring.config.as_bytes()).ok()?;
            let vars = wiring.env.into_iter().map(|(k, v)| (k.into(), v.into()));
            (wiring.args, wiring.drops, vars.collect())
        }
        // The token is only in codex's environment: `env_vars` names it, so
        // codex hands it on to the shim.
        Cli::Codex => {
            let wiring = wiring::codex(shim, wire)?;
            let vars = wiring
                .env
                .into_iter()
                .map(|(k, v)| (k.into(), v.reveal().into()));
            (wiring.args, Vec::new(), vars.collect())
        }
        // gemini reads the workspace settings of its working folder; the token
        // is in that file only (0600), and in none of its argv or env. The
        // folder is trusted by env var: `--skip-trust` sets it only after the
        // workspace settings were read as untrusted, which drops `mcpServers`.
        Cli::Gemini => {
            let Some((args, work)) = write_gemini(shim, dirs, wire) else {
                unwrite_mcp(dirs);
                return None;
            };
            cwd = Some(work);
            let trust = vec![(GEMINI_TRUST_ENV.into(), "true".into())];
            (args, Vec::new(), trust)
        }
    };
    Some(Wired {
        args: args.into_iter().map(OsString::from).collect(),
        drops,
        vars,
        socket: wire.socket.clone(),
        cwd,
    })
}

/// Whether the tools of `job` will be wired: the CLI will run jailed, and
/// there is a shim program to wire. A bare CLI would reach the shim without
/// the jail, so it gets no tools (see `plan`). A jailed layout the jail refuses
/// later still falls back to text only; that rare case is accepted.
pub(super) fn runs_jailed(env: &CliEnv, job: &Job) -> bool {
    launch(job.jail, env.jail) == Launch::Jailed && env.shim.is_some()
}

/// Decides how the CLI starts. `Err` is the final event of a turn that never
/// spawns anything.
fn plan(env: &CliEnv, job: &Job) -> Result<Plan, StreamEvent> {
    plan_for(env, job, true)
}

/// [`plan`]; `private` gives codex and gemini their private home, which only a
/// chat turn needs.
fn plan_for(env: &CliEnv, job: &Job, private: bool) -> Result<Plan, StreamEvent> {
    let how = launch(job.jail, env.jail);
    let home = env.home.as_deref();
    let refused = |why: &JailRefusal| StreamEvent::Error(ChatError::Jail(why.hint(home)));
    if how == Launch::Refuse {
        let JailSupport::Unavailable(off) = env.jail else {
            return Err(refused(&JailRefusal::Unsupported(JailOff::NotProbed)));
        };
        // Refused for lacking the jail: say what to use instead.
        return Err(StreamEvent::Error(ChatError::Jail(off.text_required())));
    }
    let Some(binary) = find_on_path(job.binary, &env.path) else {
        let text = format!("{} was not found on PATH", job.binary);
        return Err(StreamEvent::Error(ChatError::Failed(text)));
    };
    let dirs = env
        .data
        .as_deref()
        .and_then(|data| Dirs::create(data).ok())
        .ok_or_else(|| StreamEvent::Error(ChatError::Failed(CANNOT_PREPARE.into())))?;
    let argv = full_args(job, &dirs).map_err(|e| {
        let text = match e.kind() {
            io::ErrorKind::InvalidInput => UNUSABLE_FILE_PATH,
            _ => CANNOT_PREPARE,
        };
        StreamEvent::Error(ChatError::Failed(text.into()))
    })?;
    // The tools are wired only for a jailed run: a bare CLI would reach the
    // shim without the jail that confines what it can do.
    let mut wired = (how == Launch::Jailed)
        .then(|| wire_mcp(env, job, &dirs))
        .flatten();
    // codex and gemini keep the user's instructions and skills in their state
    // folder: a chat turn gives them a private one (see `home`) and is refused
    // when it cannot, never run with the user's own folder. The model listing
    // and `--version` read none of it and get no home.
    let mut noticed_bit = 0;
    let (private, home_notice, home_cwd, dotenv) = if private {
        let prepared = home::prepare(env, job.cli, &dirs.tmp).map_err(|e| {
            let reason: String = e.to_string().chars().take(REASON_CAP).collect();
            StreamEvent::Error(ChatError::Failed(format!(
                "{CANNOT_PREPARE_HOME}: {reason}"
            )))
        })?;
        // The login notice is shown once per run, not on every turn.
        let bit = match job.cli {
            Cli::Claude => 0,
            Cli::Codex => 1,
            Cli::Gemini => 2,
            Cli::Opencode => 3,
        };
        // Counted as shown only once it is delivered (see `process_turn`).
        let notice = prepared
            .notice
            .filter(|_| env.noticed.load(Ordering::Relaxed) & bit == 0);
        noticed_bit = if notice.is_some() { bit } else { 0 };
        (prepared.vars, notice, prepared.cwd, prepared.dotenv)
    } else {
        (Vec::new(), None, None, None)
    };
    // A wired gemini runs in its own work folder: the private `.env` goes there
    // too, or the tools are left off.
    if wired.is_some() && dotenv.is_some() {
        let had = wired.is_some();
        wired = with_dotenv(wired, dotenv.as_deref());
        if had && wired.is_none() {
            unwrite_mcp(&dirs);
        }
    }
    let vars = |wired: Option<&Wired>| {
        let mut vars = env.child_vars();
        vars.extend(private.iter().cloned());
        vars.extend(wired.into_iter().flat_map(|w| w.vars.iter().cloned()));
        vars
    };
    // What the user is told when the job asked for tools and the turn has none.
    let tools_off = |notice: Option<String>| {
        let off = "tools are off for this turn: they could not be set up";
        match (job.mcp.is_some(), notice) {
            (false, notice) => notice,
            (true, None) => Some(off.to_owned()),
            (true, Some(notice)) => Some(format!("{notice}; {off}")),
        }
    };
    let reason = match (how, env.jail) {
        _ if job.jail == JailPolicy::Exempt => EXEMPT_REASON.to_owned(),
        (Launch::Jailed, _) => {
            let mut result = None;
            // Why the attempt with the tools was refused, to name it when the
            // turn goes on without them.
            let mut tools_refusal: Option<JailRefusal> = None;
            // With the tools first; if the jail refuses that layout (say the
            // shim program sits in a place it never grants), again without
            // them. The jail is never widened to fit the tools.
            let tries = match wired.take() {
                Some(w) => vec![Some(w), None],
                None => vec![None],
            };
            for attempt in tries {
                let mut full = argv.clone();
                if let Some(w) = &attempt {
                    // The tools prompt, on this attempt only.
                    if let Some(text) = &job.tools {
                        let len = job.args.len().min(full.len());
                        full.splice(..len, text.args.iter().map(OsString::from));
                    }
                    // Once, from the front: the system prompt that follows the
                    // fixed flags could itself read like one of them.
                    for flag in &w.drops {
                        let at = full.iter().position(|a| a == flag);
                        debug_assert!(at.is_some(), "{flag} is not in the argv");
                        if let Some(at) = at {
                            full.remove(at);
                        }
                    }
                    full.extend(w.args.iter().cloned());
                }
                match jailed(env, job, &full, &binary, &dirs, attempt.as_ref()) {
                    Ok((program, argv)) => {
                        let why_off = match &tools_refusal {
                            Some(why) => why.hint(home),
                            None => "the tools could not be set up".to_owned(),
                        };
                        let why_off =
                            format!("{why_off}{}", coordinator_advice(tools_refusal.as_ref()));
                        let notice = tools_off(None)
                            .filter(|_| attempt.is_none())
                            .map(|generic| match &tools_refusal {
                                // A path others could swap, or one that cannot
                                // be inspected, is a cause with a fix: never
                                // the generic line alone (issue #496).
                                Some(
                                    why @ JailRefusal::UntrustedInterpreter {
                                        why: Untrusted::Writable { .. } | Untrusted::Unchecked { .. },
                                        ..
                                    },
                                ) => format!("tools are off: {}", why.hint(home)),
                                _ => generic,
                            });
                        return Ok(Plan {
                            program,
                            argv,
                            vars: vars(attempt.as_ref()),
                            dirs,
                            notice: joined(notice, home_notice),
                            tools_why: attempt.is_none().then_some(why_off),
                            wired: attempt.is_some(),
                            cwd: attempt.and_then(|w| w.cwd).or_else(|| home_cwd.clone()),
                            noticed_bit,
                        });
                    }
                    Err(why) => {
                        if attempt.is_some() {
                            tools_refusal = Some(why.clone());
                        }
                        result = Some(why);
                    }
                }
                // The config holds the token: it does not stay for a turn that
                // was not told about it.
                unwrite_mcp(&dirs);
            }
            let why = result.expect("both attempts ran");
            // Layered: the flags alone are text-only, so a layout the jail
            // refuses runs bare. Required: no jail, no process.
            if job.jail == JailPolicy::Required {
                let layout = layout_of(env, job.cli, &binary);
                return Err(StreamEvent::Error(ChatError::Jail(
                    why.hint_for(home, layout),
                )));
            }
            why.hint(home)
        }
        (_, JailSupport::Unavailable(off)) => off.text(),
        (_, JailSupport::Available { .. }) => "the jail is off".to_owned(),
    };
    Ok(Plan {
        program: binary,
        argv,
        vars: vars(None),
        dirs,
        wired: false,
        cwd: home_cwd,
        noticed_bit,
        tools_why: Some(format!("{reason}{COORDINATOR_FIX_ENGINE}")),
        notice: joined(
            tools_off(Some(format!(
                "{} runs without the jail here: {reason}",
                job.binary
            ))),
            home_notice,
        ),
    })
}

/// The wired turn with the private `.env` placed in its work folder, or `None`
/// (the tools are then left off) when it cannot be written there.
fn with_dotenv(wired: Option<Wired>, dotenv: Option<&str>) -> Option<Wired> {
    let (Some(w), Some(text)) = (&wired, dotenv) else {
        return wired;
    };
    let placed = w
        .cwd
        .as_ref()
        .is_none_or(|work| write_private(&work.join(".env"), text.as_bytes()).is_ok());
    placed.then_some(wired).flatten()
}

/// Two notices as one line.
fn joined(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(a), Some(b)) => Some(format!("{a}; {b}")),
        (a, b) => a.or(b),
    }
}

/// Runs `codex debug models` the way a codex turn starts: the same plan (the
/// jail helper with the codex layout, `Required`: no jail, no process), the
/// same private folders and scrubbed environment. stdin is closed. `Err` is
/// the reason on any failure; stderr is read only for its last line.
pub(crate) async fn run_listing(
    env: &CliEnv,
    limit: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    run_codex(env, &["debug", "models"], limit, cap).await
}

/// `codex --version` the same way: its binary may sit in the writable state
/// folder (the standalone install), so it never runs outside the jail.
pub(crate) async fn run_version(
    env: &CliEnv,
    limit: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    run_codex(env, &["--version"], limit, cap).await
}

/// The argv of claude's model listing: the `/model` slash command (no model
/// turn, no cost) with the text-only flags of a chat turn. Not
/// `--disable-slash-commands`, which would send `/model` to the model as a
/// prompt.
const CLAUDE_LISTING_ARGS: &[&str] = &[
    "-p",
    "/model",
    "--output-format",
    "json",
    "--tools",
    "",
    "--strict-mcp-config",
    "--safe-mode",
    "--permission-prompts",
    "none",
    "--no-session-persistence",
];

/// Runs `claude -p /model --output-format json` the way a claude turn starts
/// (the jail helper with the claude layout, the private folders and scrubbed
/// environment, stdin closed), except that the jail is `Required`: where a
/// turn would run bare, nothing is started.
pub(crate) async fn run_claude_listing(
    env: &CliEnv,
    limit: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    let job = Job {
        wire: Wire::ClaudeStreamJson,
        binary: "claude",
        cli: Cli::Claude,
        args: CLAUDE_LISTING_ARGS
            .iter()
            .map(|a| (*a).to_owned())
            .collect(),
        stdin: Vec::new(),
        jail: JailPolicy::Required,
        tmp_files: Vec::new(),
        mcp: None,
        tools: None,
    };
    run_jailed(env, &job, limit, cap).await
}

async fn run_codex(
    env: &CliEnv,
    args: &[&str],
    limit: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    let job = Job {
        wire: Wire::CodexJsonl,
        binary: "codex",
        cli: Cli::Codex,
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        stdin: Vec::new(),
        jail: JailPolicy::Required,
        tmp_files: Vec::new(),
        mcp: None,
        tools: None,
    };
    run_jailed(env, &job, limit, cap).await
}

/// Runs a `Required` job with stdin closed and returns its capped stdout.
async fn run_jailed(
    env: &CliEnv,
    job: &Job,
    limit: Duration,
    cap: usize,
) -> Result<Vec<u8>, String> {
    let plan = match plan_for(env, job, false) {
        Ok(plan) => plan,
        Err(StreamEvent::Error(ChatError::Jail(why))) => return Err(format!("jail: {why}")),
        Err(StreamEvent::Error(ChatError::Failed(text))) => return Err(text),
        Err(_) => return Err(format!("could not start {}", job.binary)),
    };
    // Defence in depth: `Required` never plans a bare run (it refuses
    // instead), so this is unreachable today. If a future policy change let
    // the plan fall back to a bare run, the listing must not use it.
    if plan.notice.is_some() {
        return Err("jail: the jail is off".to_owned());
    }
    ai_detect::run_capped_why(
        || {
            let mut command = command(
                &plan.program,
                plan.argv.clone(),
                (&plan.dirs.cwd, &plan.dirs.tmp),
                &env.child_vars(),
            );
            command.stderr(Stdio::piped());
            command
        },
        limit,
        cap,
    )
    .await
    .map_err(|failure| failure.text(job.binary, limit, cap))
}

/// Writes the transcript, then drops the pipe: the CLI sees EOF.
async fn write_stdin(mut stdin: ChildStdin, bytes: &[u8]) {
    // A CLI that exits without reading closes the pipe: not an error here, the
    // exit status tells.
    let _ = stdin.write_all(bytes).await;
    let _ = stdin.shutdown().await;
}

/// Reads stderr to its end, keeping the last `STDERR_CAP` bytes.
async fn read_stderr(mut stderr: ChildStderr) -> Vec<u8> {
    let mut tail = Vec::new();
    let mut buf = vec![0u8; READ_SIZE];
    while let Ok(n) = stderr.read(&mut buf).await {
        if n == 0 {
            break;
        }
        tail.extend_from_slice(&buf[..n]);
        if tail.len() > STDERR_CAP {
            tail.drain(..tail.len() - STDERR_CAP);
        }
    }
    tail
}

/// How the output ended: the decoder's final event (held back) and whether
/// any answer text went out.
struct Relayed {
    last: Option<StreamEvent>,
    answered: bool,
}

/// Decodes stdout and forwards every event but the final one. The turn's
/// `live` notes hear whether the CLI is at a pause, and a user message the
/// CLI echoes (`NoteTaken` from the decoder) goes to them, never to the app as it is: a note is said taken once the model
/// answered, by text, thinking or the end of the turn, and not after a failure.
async fn relay(
    stdout: &mut ChildStdout,
    timeouts: &Timeouts,
    decoder: &mut (dyn StreamDecoder + Send),
    tx: &mpsc::Sender<StreamEvent>,
    live: Option<&notes::Live>,
) -> Result<Relayed, Stop> {
    let mut wait = Wait::new(timeouts);
    let mut buf = vec![0u8; READ_SIZE];
    let mut answered = false;
    loop {
        let n = wait.read(stdout, &mut buf, tx).await?;
        let events = if n == 0 {
            decoder.finish()
        } else {
            decoder.feed(&buf[..n])
        };
        live.inspect(|live| live.pausing(decoder.pausing()));
        if let Some((secrets, personal)) = live
            .map(notes::Live::masked)
            .filter(|(secrets, personal)| secrets + personal > 0)
        {
            let masked = StreamEvent::Masked { secrets, personal };
            tx.send(masked).await.map_err(|_| Stop::Cancelled)?;
        }
        for event in events {
            if let StreamEvent::NoteTaken(text) = &event {
                live.inspect(|live| live.echoed(text));
                continue;
            }
            let answer = matches!(
                event,
                StreamEvent::Delta(_) | StreamEvent::ThinkingDelta(_) | StreamEvent::Done(_)
            );
            let said = live.filter(|_| answer).map(notes::Live::answered);
            for note in said.unwrap_or_default() {
                tx.send(StreamEvent::NoteTaken(note))
                    .await
                    .map_err(|_| Stop::Cancelled)?;
            }
            if matches!(event, StreamEvent::Done(_) | StreamEvent::Error(_)) {
                return Ok(Relayed {
                    last: Some(event),
                    answered,
                });
            }
            answered |= matches!(event, StreamEvent::Delta(_));
            tx.send(event).await.map_err(|_| Stop::Cancelled)?;
        }
        if n == 0 {
            return Ok(Relayed {
                last: None,
                answered,
            });
        }
    }
}

/// Lets the leader exit by itself for up to `grace`, then kills the group and
/// reaps. `Some` only for a leader that exited on its own.
async fn settle(
    child: &mut tokio::process::Child,
    group: &mut GroupKill,
    pid: libc::pid_t,
    grace: Duration,
) -> Option<Exit> {
    let exited = matches!(timeout(grace, wait_exit_unreaped(pid)).await, Ok(Some(_)));
    // The leader is still unreaped here, so its group id is still ours: kill
    // what it left behind before reaping.
    let status = group.kill_and_reap(child).await.ok();
    status.filter(|_| exited).map(|status| Exit {
        code: status.code(),
    })
}

/// Tells the session of a turn that asked for tools that its engine runs as
/// text after all: nothing will connect, so the socket and token go now.
fn unwire(job: &Job) {
    if let Some(wire) = &job.mcp {
        wire.unwire.call();
    }
}

/// Runs one CLI turn and sends its events to `tx`. Exactly one `Done` or
/// `Error` ends it, unless it is cancelled: dropping the future (or the
/// receiver) kills the process group and sends nothing more.
pub async fn process_turn(env: &CliEnv, job: Job, tx: &mpsc::Sender<StreamEvent>) {
    let mut plan = match plan(env, &job) {
        Ok(plan) => plan,
        Err(event) => {
            unwire(&job);
            return send(tx, event).await;
        }
    };
    if !plan.wired {
        unwire(&job);
        // A coordinator without its tools cannot orchestrate: asking the model
        // anyway only burns tokens on "I have no spawn_agent tool". A plain
        // chat or a worker with a wire goes on as text, with the notice.
        if job.mcp.as_ref().is_some_and(|wire| wire.coordinator) {
            let why = plan.tools_why.take().unwrap_or_default();
            let text = format!("{COORDINATOR_NO_TOOLS}: {why}");
            return send(tx, StreamEvent::Error(ChatError::Jail(text))).await;
        }
    }
    if let Some(line) = plan.notice.take()
        && tx.send(StreamEvent::Notice(line)).await.is_ok()
    {
        env.noticed.fetch_or(plan.noticed_bit, Ordering::Relaxed);
    }
    // Declared in this order so the group guard drops before the child, and
    // the private folders last.
    let mut child = match spawn(&plan.program, &plan.argv, plan.folders(), &plan.vars).await {
        Ok(child) => child,
        Err(e) => {
            let text = format!("could not start {}: {}", job.binary, e.kind());
            return fail(tx, text).await;
        }
    };
    let pid = child.id().map(|p| p as libc::pid_t);
    let (Some(mut group), Some(stdin), Some(stdout), Some(stderr)) = (
        pid.and_then(GroupKill::new),
        child.stdin.take(),
        child.stdout.take(),
        child.stderr.take(),
    ) else {
        // `kill_on_drop` takes the child down.
        return fail(tx, format!("could not start {}", job.binary)).await;
    };
    let pid = pid.expect("a group exists only for a known pid");
    let mut stdout = stdout;

    let mut decoder = fresh_decoder(job.wire, plan.wired);
    // The tools prompt is in the stdin of a wired attempt only, and so is a
    // stdin that stays open for the user's queued notes.
    let (text, live) = match (&job.tools, plan.wired) {
        (Some(tools), true) => (
            &tools.stdin,
            tools.notes.then(|| notes::Live::new(&tools.stdin)),
        ),
        _ => (&job.stdin, None),
    };
    let mut stdin_task = match &live {
        Some(live) => live.feed(stdin).boxed(),
        None => write_stdin(stdin, text).boxed(),
    }
    .fuse();
    let mut stderr_task = std::pin::pin!(read_stderr(stderr).fuse());
    let mut stderr_tail = None;
    let relayed = {
        // A worker turn's total pauses while it waits for the user.
        let mut relaying = std::pin::pin!(pending::total_limit(
            env.timeouts.total,
            relay(&mut stdout, &env.timeouts, &mut *decoder, tx, live.as_ref())
        ));
        loop {
            tokio::select! {
                done = &mut relaying => break done,
                () = &mut stdin_task => {}
                tail = &mut stderr_task => stderr_tail = Some(tail),
            }
        }
    };
    // The output ended: so does the input. A CLI that reads notes on stdin
    // would take one written now as another turn.
    drop(stdin_task);
    let ended = match relayed {
        Ok(Ok(relayed)) => relayed,
        Ok(Err(Stop::Cancelled)) => {
            group.kill_and_reap(&mut child).await.ok();
            return;
        }
        Ok(Err(stop)) => {
            group.kill_and_reap(&mut child).await.ok();
            let error = match stop {
                Stop::Failed(text) => ChatError::Failed(text.into()),
                Stop::Error(error) => error,
                Stop::Cancelled => return,
            };
            return send(tx, StreamEvent::Error(error)).await;
        }
        Err(_) => {
            group.kill_and_reap(&mut child).await.ok();
            return fail(tx, TOO_LONG.into()).await;
        }
    };

    // The decoder's own error (a refused tool, malformed data, a failure the
    // CLI reported) is final: the process is stopped now, with no grace to
    // exit. A stream that just ended (`Interrupted`) still waits, because the
    // exit status or the jail marker explains it.
    let decoder_error =
        matches!(&ended.last, Some(StreamEvent::Error(e)) if *e != ChatError::Interrupted);
    // A note claude read but never took into this turn would start a second
    // one: no grace either. The note stays queued for the next turn.
    let untaken = live.as_ref().is_some_and(notes::Live::untaken);
    let exit = if decoder_error || untaken {
        group.kill_and_reap(&mut child).await.ok();
        None
    } else {
        settle(&mut child, &mut group, pid, env.grace).await
    };
    // The group is dead and reaped: the pipes reach EOF at once.
    let tail = match stderr_tail {
        Some(tail) => tail,
        None => timeout(Duration::from_millis(500), &mut stderr_task)
            .await
            .unwrap_or_default(),
    };
    // The token of this turn's session is shown nowhere, not even if the CLI
    // echoes its config on stderr.
    let stderr = String::from_utf8_lossy(&tail);
    let stderr = match job.mcp.as_ref().map(|wire| wire.token.reveal()) {
        Some(token) if !token.is_empty() => stderr.replace(token, "(..)"),
        _ => stderr.into_owned(),
    };
    let last = verdict(job.binary, ended.last, ended.answered, exit, &stderr);
    send(tx, last).await;
}

#[cfg(test)]
mod tests;
