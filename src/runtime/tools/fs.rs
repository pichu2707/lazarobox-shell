//! The read tools: `read_file`, `list_dir` and `find_dir`. Read only: no
//! process, no socket, no write, and no path that the policy refuses.
//!
//! Known limit: a regular file with more than one hard link is refused by
//! `read_file`, because a hard link to a secret has an ordinary path. Files
//! that are legitimately hard-linked (pnpm and nix stores, git objects) are
//! refused with it. Listings still show their names.

use std::{
    collections::VecDeque,
    ffi::OsStr,
    ffi::OsString,
    io::Read,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use crate::core::ai::tools::windows::WinDrives;
use crate::{
    core::{
        ai::{
            memory::redact::redact,
            sanitize::clean,
            tools::{
                Call, Lines,
                paths::{
                    PathVerdict, REFUSED, SecretRoots, is_excluded_name, is_git_secret,
                    real_target, resolve,
                },
            },
        },
        config::config_path,
    },
    runtime::{
        chat_store::resolve_path,
        tools::{
            open::{fd_path, open_beneath},
            staged::{MARKER, StagedView, plain},
        },
    },
};

/// The caps pinned by the design.
#[derive(Clone, Debug)]
pub struct Limits {
    /// `read_file`: bytes of text.
    pub read_bytes: usize,
    /// `list_dir`: entries returned.
    pub list_entries: usize,
    /// `find_dir`: folder levels below HOME.
    pub depth: usize,
    /// `find_dir`: entries looked at (also bounds one `list_dir` scan).
    pub visited: usize,
    /// `find_dir`: wall time.
    pub time: Duration,
    /// `find_dir`: paths returned.
    pub results: usize,
    /// A test seam that makes every looked-at entry cost this long, as a slow
    /// filesystem would.
    #[cfg(test)]
    pub(crate) entry_delay: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            read_bytes: 64 * 1024,
            list_entries: 200,
            depth: 8,
            visited: 20_000,
            time: Duration::from_secs(2),
            results: 20,
            #[cfg(test)]
            entry_delay: Duration::ZERO,
        }
    }
}

/// What a call may see: the environment values it needs, read by the caller.
#[derive(Clone, Debug)]
pub struct ToolEnv {
    pub home: Option<OsString>,
    pub xdg_config_home: Option<OsString>,
    pub xdg_data_home: Option<OsString>,
    /// The chat's origin cwd, against which a relative path is read.
    pub origin: PathBuf,
    /// The Windows drives of WSL for the drive read policy. `None` reads the
    /// ones the runtime knows at each call (the own profile arrives later);
    /// a test sets its own.
    pub drives: Option<WinDrives>,
    /// The Windows drive folder the user let the chat write in (openspec
    /// `wsl-drive-access` D7), the chat's resolved folder. `None` for every
    /// call but a chat's file tools after the user's `y`.
    pub drive_grant: Option<PathBuf>,
}

/// Why a call failed. The text is short and never holds file content or a
/// path.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Failure {
    Refused,
    NotText,
    /// A file that starts with the SQLite header: binary, but worth saying so.
    Sqlite,
    Unreadable,
    TimedOut,
    EmptyQuery,
    NotReadTool,
    /// A `grep` pattern that is too long or not a valid expression.
    BadPattern,
    /// The path no longer leads to the file the question named.
    Moved,
}

impl Failure {
    /// The text that goes back to the model.
    pub fn message(self) -> &'static str {
        match self {
            Failure::Refused => REFUSED,
            Failure::NotText => "the file is not text",
            Failure::Sqlite => SQLITE_MESSAGE,
            Failure::Unreadable => "could not read",
            Failure::TimedOut => "timed out",
            Failure::EmptyQuery => "the query is empty",
            Failure::NotReadTool => "not a read tool",
            Failure::BadPattern => "the pattern is not a valid expression",
            Failure::Moved => MOVED,
        }
    }
}

/// What a SQLite file is answered with: the user's pane is the way in, and
/// `sqlite3` is not read-only by name, so it still waits for the user's Enter.
const SQLITE_MESSAGE: &str = "the file is a SQLite database, not text; propose a sqlite3 command for the user to run in their pane";

/// The first bytes of every SQLite database.
const SQLITE_HEADER: &[u8] = b"SQLite format 3\0";

/// Why `bytes` are not text, when they hold a NUL byte.
fn binary(bytes: &[u8]) -> Option<Failure> {
    if bytes.starts_with(SQLITE_HEADER) {
        Some(Failure::Sqlite)
    } else if bytes.contains(&0) {
        Some(Failure::NotText)
    } else {
        None
    }
}

/// Returned when the read window holds one run of text with no whitespace to
/// cut at (minified JSON, base64): showing any of it could show half a secret.
pub const NO_CUT_MARKER: &str = "[not shown: no safe cut point in the read window]";

/// Said after a `read_file` window when lines follow it; the line number of
/// the next window completes it.
pub const MORE_MARKER_PREFIX: &str = "[more lines follow: next start_line";

/// Bytes of a file a window read looks at, to find its lines.
const PAGE_SCAN: usize = 1024 * 1024;

/// Bytes read past the cap so redaction sees a whole secret.
const REDACT_MARGIN: usize = 1024;

/// Appended when a name was left out because it looks like a secret. It does
/// not depend on any query, so it tells nothing about which name was left out.
/// A harmless name can match (`sk-learn-extras`): it is omitted too.
pub const OMITTED_MARKER: &str = "[some names omitted: they look like secrets]";

/// Appended when `list_dir` cut the list.
pub const LIST_MARKER: &str = "[truncated: more entries than the list cap]";

/// Appended when `find_dir` hit a depth, visit, time or result bound.
pub const FIND_MARKER: &str = "[truncated: the search was bounded]";

/// Appended when `read_file` cut the text at the cap.
pub const READ_MARKER: &str = "[truncated: the file is larger than the read cap]";

/// Said after a `read_file` window that reaches the end of the scanned head
/// of a file larger than the scan limit: more text exists, but not reachable.
pub const SCAN_MARKER: &str = "[truncated: the rest of the file is past the scan limit]";

/// When a walk must stop: its wall-time deadline or the caller's cancel flag.
/// Checked per entry and before each `canonicalize`, so a cancelled or late
/// call stops touching the disk. A syscall already blocked (a hung open on a
/// dead mount) cannot be interrupted and can still pin one blocking thread.
pub(super) struct Budget<'a> {
    deadline: Instant,
    cancel: &'a AtomicBool,
    #[cfg(test)]
    entry_delay: Duration,
}

impl<'a> Budget<'a> {
    pub(super) fn new(limits: &Limits, cancel: &'a AtomicBool) -> Self {
        Budget {
            deadline: Instant::now() + limits.time,
            cancel,
            #[cfg(test)]
            entry_delay: limits.entry_delay,
        }
    }

    pub(super) fn spent(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }
}

#[cfg(test)]
thread_local! {
    /// Folders `find_dir` opened on this thread, so a test can see a spent
    /// budget stop the walk.
    static OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// What one folder open costs on this thread, as a slow mount would.
    static OPEN_DELAY: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// A test's way to change the disk at the last moment before a read: a hook
/// runs once, just before the next `read_file` against its origin judges its
/// path, on whatever thread the read runs.
#[cfg(test)]
pub(crate) mod hooks {
    use std::{
        path::{Path, PathBuf},
        sync::{Mutex, PoisonError},
    };

    type Hook = Box<dyn FnOnce() + Send>;

    static BEFORE_READ: Mutex<Vec<(PathBuf, Hook)>> = Mutex::new(Vec::new());

    /// Runs `hook` once, before the next read whose origin is `origin`.
    pub(crate) fn before_read(origin: &Path, hook: impl FnOnce() + Send + 'static) {
        let mut hooks = BEFORE_READ.lock().unwrap_or_else(PoisonError::into_inner);
        hooks.push((origin.to_path_buf(), Box::new(hook)));
    }

    pub(super) fn fire(origin: &Path) {
        let ready: Vec<Hook> = {
            let mut hooks = BEFORE_READ.lock().unwrap_or_else(PoisonError::into_inner);
            let (ready, kept) = std::mem::take(&mut *hooks)
                .into_iter()
                .partition(|(at, _)| at == origin);
            *hooks = kept;
            ready.into_iter().map(|(_, hook)| hook).collect()
        };
        ready.into_iter().for_each(|hook| hook());
    }
}

/// Runs one read tool, synchronously. Builds the secret roots ONCE for the
/// whole call and refuses the call when they cannot be built.
#[cfg(test)]
pub fn execute(call: &Call, env: &ToolEnv, limits: &Limits) -> Result<String, Failure> {
    execute_with(call, env, limits, &AtomicBool::new(false))
}

/// [`execute`] that stops early when `cancel` is set or `limits.time` passes.
#[cfg(test)]
pub fn execute_with(
    call: &Call,
    env: &ToolEnv,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<String, Failure> {
    execute_over(call, env, limits, cancel, None)
}

/// [`execute_with`] that also shows the staged changes in `view` (marked as
/// pending). With `None` it is exactly [`execute_with`]. With a view, text
/// that comes from the disk can no longer forge the marker.
#[cfg(test)]
pub fn execute_over(
    call: &Call,
    env: &ToolEnv,
    limits: &Limits,
    cancel: &AtomicBool,
    view: Option<&StagedView>,
) -> Result<String, Failure> {
    execute_within(call, env, limits, cancel, view, Within::Anywhere)
}

/// Where a `read_file` may lead. The other tools keep their own bounds.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Within {
    /// Anywhere the path guard allows.
    Anywhere,
    /// Only inside the real root of the chat (`ToolEnv::origin`), judged on
    /// the path the read opens: a read the approval mode let go because it
    /// stayed in the root.
    Root,
    /// Only the real path the question named, `None` when it could not be
    /// told. A `grep` must still find the root of the chat there.
    Named(Option<PathBuf>),
}

/// What the model is told when [`Within::Named`] does not hold.
pub(crate) const MOVED: &str =
    "the path leads elsewhere than the question named: nothing was read; ask again";

/// `execute_over` with a `read_file` kept [`Within`] a bound.
pub fn execute_within(
    call: &Call,
    env: &ToolEnv,
    limits: &Limits,
    cancel: &AtomicBool,
    view: Option<&StagedView>,
    within: Within,
) -> Result<String, Failure> {
    let roots = load_roots(env)?;
    let budget = Budget::new(limits, cancel);
    // A search asked about walks the chat's root: still the one asked about.
    if let (Within::Named(named), Call::Grep { .. }) = (&within, call)
        && env.origin.canonicalize().ok() != *named
    {
        return Err(Failure::Moved);
    }
    match call {
        Call::ReadFile { path, lines } => {
            read_file(&roots, env, path, *lines, limits, view, within)
        }
        Call::ListDir { path } => list_dir(&roots, &budget, env, path, limits, view),
        Call::FindDir { query } => find_dir(&roots, &budget, query, limits).map(plain),
        // Whether `grep` may run is decided before this, by `ask_for`; `glob`
        // names files only and needs no approval.
        Call::Glob { pattern, dir } => {
            super::search::glob_over(pattern, dir.as_deref(), env, limits, cancel, view)
        }
        Call::Grep { pattern, dir } => {
            super::search::grep_over(pattern, dir.as_deref(), env, limits, cancel, view)
        }
        // A user tool runs on its own server and an orchestration call goes
        // to the run manager: neither runs here.
        Call::RunInPane { .. }
        | Call::External { .. }
        | Call::CreateDir { .. }
        | Call::WriteFile { .. }
        | Call::EditFile { .. }
        | Call::RunCommand { .. }
        | Call::RunShell { .. }
        | Call::GitStatus
        | Call::ListPanes
        | Call::ReadPane { .. }
        | Call::GitDiff { .. }
        | Call::GitLog { .. }
        | Call::GitAdd { .. }
        | Call::GitInit
        | Call::GitCommit { .. }
        | Call::GitIdentitySet { .. }
        | Call::GitCommitReauthor
        | Call::GitBranchDelete { .. }
        | Call::GitFetch
        | Call::GitPull
        | Call::GitPush
        | Call::ProposeBatch
        | Call::Github(_)
        | Call::GithubWrite(_)
        | Call::IssueDraft(_)
        | Call::MemoryNote(_)
        | Call::BoardRead
        | Call::NeedsSpecification { .. }
        | Call::Orchestra(_) => Err(Failure::NotReadTool),
    }
}

/// The secret roots for one call. HOME unset, empty or relative refuses, and
/// so does a root that cannot be read; there is no fallback to `/`.
pub(crate) fn load_roots(env: &ToolEnv) -> Result<SecretRoots, Failure> {
    let home = env
        .home
        .as_ref()
        .filter(|home| !home.is_empty())
        .ok_or(Failure::Refused)?;
    let parent = |path: Option<PathBuf>| path.and_then(|p| p.parent().map(Path::to_path_buf));
    let extra: Vec<PathBuf> = [
        parent(config_path(env.xdg_config_home.clone(), Some(home.clone()))),
        parent(resolve_path(
            env.xdg_data_home.as_deref(),
            Some(home.as_os_str()),
        )),
    ]
    .into_iter()
    .flatten()
    .collect();
    SecretRoots::load(Path::new(home), &extra)
        .map(|roots| {
            let drives = env.drives.clone();
            roots
                .with_drives(drives.unwrap_or_else(crate::runtime::win_drives::drives))
                .with_grant(env.drive_grant.clone())
        })
        .ok_or(Failure::Refused)
}

/// Opens the already resolved `real` path and proves the descriptor is that
/// path and still allowed. No symlink is followed in any component, so a link
/// swapped in after the judgment fails the open; the descriptor's own path is
/// read back and judged against the same snapshot of roots.
pub fn open_checked(roots: &SecretRoots, real: &Path, dir: bool) -> Result<OwnedFd, Failure> {
    open_checked_errno(roots, real, dir).map_err(|(failure, _)| failure)
}

/// [`open_checked`] that also gives the `errno` of a failed open (`None` for
/// a refusal made before or after the open), for a caller that tells a macOS
/// denial apart from a refusal.
pub fn open_checked_errno(
    roots: &SecretRoots,
    real: &Path,
    dir: bool,
) -> Result<OwnedFd, (Failure, Option<i32>)> {
    if !roots.judge_real(real) {
        return Err((Failure::Refused, None));
    }
    // HOME, or the Windows drive the path lies on under WSL.
    let base = roots.base_of(real);
    let rel = real
        .strip_prefix(base)
        .map_err(|_| (Failure::Refused, None))?;
    let fd = open_beneath(base, rel, dir).map_err(|error| {
        // No safe open on this platform: the tool cannot work at all. An OS
        // error of that kind is about the file (macOS opens a socket with
        // `EOPNOTSUPP`), so it is refused like any other.
        let failure =
            if error.kind() == std::io::ErrorKind::Unsupported && error.raw_os_error().is_none() {
                Failure::Unreadable
            } else {
                Failure::Refused
            };
        (failure, error.raw_os_error())
    })?;
    match fd_path(&fd) {
        Ok(opened) if opened == real && roots.judge_real(&opened) => Ok(fd),
        _ => Err((Failure::Refused, None)),
    }
}

/// Reads a file. Kept [`Within::Root`], the path is judged in the same step
/// as the open: the open follows no link in any component and the descriptor
/// is proved to be the real path that was judged inside the root, so a link
/// swapped in at any moment cannot lead the read outside it.
fn read_file(
    roots: &SecretRoots,
    env: &ToolEnv,
    path: &str,
    window: Option<Lines>,
    limits: &Limits,
    view: Option<&StagedView>,
    within: Within,
) -> Result<String, Failure> {
    let root = match &within {
        Within::Root => Some(env.origin.canonicalize().map_err(|_| Failure::Refused)?),
        Within::Named(named) if real_target(roots, &env.origin, path) != *named => {
            return Err(Failure::Moved);
        }
        Within::Anywhere | Within::Named(_) => None,
    };
    let inside = |real: &Path| root.as_ref().is_none_or(|root| real.starts_with(root));
    #[cfg(test)]
    hooks::fire(&env.origin);
    // A staged text goes through the same cut, clean and redaction as a file.
    // It is in memory, so judging where it would be written is enough.
    // Looked up under one resolution of the path, the one judged here: the
    // named file when there is one, never the path followed again.
    let staged = view.and_then(|view| {
        let real = match &within {
            Within::Named(named) => named.clone(),
            Within::Anywhere | Within::Root => real_target(roots, &env.origin, path),
        }?;
        view.file_at(roots, &env.origin, path, &real)
            .filter(|_| inside(&real))
    });
    if let Some(text) = staged {
        let bytes = text.as_bytes().to_vec();
        let body = match window {
            Some(window) => window_text(bytes, window, limits),
            None => head_text(bytes, limits),
        }?;
        return Ok(format!("{MARKER}\n{body}"));
    }
    let PathVerdict::Allowed(real) = resolve(roots, &env.origin, path) else {
        return Err(Failure::Refused);
    };
    // Kept in the root: judged on the real path, which the open proves.
    if !inside(&real) {
        return Err(Failure::Refused);
    }
    // Looked up again: it must still be the path that was named. The open
    // follows no link, so what it opens is that path or nothing.
    if matches!(&within, Within::Named(named) if named.as_ref() != Some(&real)) {
        return Err(Failure::Moved);
    }
    read_real(roots, &real, window, limits)
}

/// Reads the file at `real`, a path already resolved and judged with
/// `roots`: opened with no link followed, proven to be that path and judged
/// again ([`open_checked`]), and paged by `window` like any read. A worker
/// read inside its run's scope comes here with the path the scope returned,
/// so the request is never resolved again.
pub(crate) fn read_real(
    roots: &SecretRoots,
    real: &Path,
    window: Option<Lines>,
    limits: &Limits,
) -> Result<String, Failure> {
    // Judged on the real path, so a link to it is refused too.
    if is_git_secret(real) {
        return Err(Failure::Refused);
    }
    let file = std::fs::File::from(open_checked(roots, real, false)?);
    let meta = file.metadata().map_err(|_| Failure::Unreadable)?;
    // A directory, FIFO, socket or device: refused like any hidden path.
    if !meta.is_file() {
        return Err(Failure::Refused);
    }
    // A hard link to a secret has an ordinary path. Files that really are
    // hard-linked (pnpm and nix stores, git objects) are refused too.
    if meta.nlink() > 1 {
        return Err(Failure::Refused);
    }
    match window {
        Some(window) => read_window(file, window, limits),
        None => read_head(file, limits),
    }
    .map(plain)
}

/// The start of an opened file, as far as the read cap allows.
fn read_head(file: std::fs::File, limits: &Limits) -> Result<String, Failure> {
    // Read a margin past the cap: a secret that straddles the cap must be
    // redacted whole, and only then is the text cut.
    let window = limits.read_bytes + REDACT_MARGIN;
    let mut bytes = Vec::new();
    file.take(window as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unreadable)?;
    head_text(bytes, limits)
}

/// The start of `bytes` (a file, or a staged text) as far as the cap allows.
fn head_text(mut bytes: Vec<u8>, limits: &Limits) -> Result<String, Failure> {
    let window = limits.read_bytes + REDACT_MARGIN;
    if let Some(failure) = binary(&bytes) {
        return Err(failure);
    }
    let more = bytes.len() > window;
    bytes.truncate(window);
    let text = decode(bytes, more)?;
    // Clean first: a zero-width or control character inside a token would
    // otherwise hide it from the redaction.
    let mut out = redact(&clean(&text)).text;
    // The window edge may have cut a token in two, and redaction cannot see
    // a secret it only half has: drop the trailing partial token, even when
    // redaction left the text under the cap.
    if more {
        let had_text = !out.trim().is_empty();
        out.truncate(out.rfind(char::is_whitespace).unwrap_or(0));
        if had_text && out.trim().is_empty() {
            return Ok(NO_CUT_MARKER.to_owned());
        }
    }
    let cut = cap(&mut out, limits.read_bytes) || more;
    if cut {
        out.push('\n');
        out.push_str(READ_MARKER);
    }
    Ok(out)
}

/// UTF-8 text from `bytes`. When the read was cut (`more`), a character split
/// by the cut is the only decoding error allowed.
fn decode(bytes: Vec<u8>, more: bool) -> Result<String, Failure> {
    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(error) if more && error.utf8_error().error_len().is_none() => {
            let valid = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).map_err(|_| Failure::NotText)
        }
        Err(_) => Err(Failure::NotText),
    }
}

/// Cuts `out` to at most `max` bytes on a character boundary. Whether it cut.
fn cap(out: &mut String, max: usize) -> bool {
    if out.len() <= max {
        return false;
    }
    let mut end = max;
    while !out.is_char_boundary(end) {
        end -= 1;
    }
    out.truncate(end);
    true
}

/// `window.max` lines from line `window.start` of an opened file. The head
/// of the file (up to [`PAGE_SCAN`]) is cleaned and redacted as a whole
/// BEFORE it is cut into lines, so a secret that spans lines is seen whole.
/// Line numbers count the lines of that cleaned text.
fn read_window(file: std::fs::File, window: Lines, limits: &Limits) -> Result<String, Failure> {
    let mut bytes = Vec::new();
    file.take(PAGE_SCAN as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Unreadable)?;
    window_text(bytes, window, limits)
}

/// [`read_window`] over the bytes themselves.
fn window_text(mut bytes: Vec<u8>, window: Lines, limits: &Limits) -> Result<String, Failure> {
    if let Some(failure) = binary(&bytes) {
        return Err(failure);
    }
    let scan_cut = bytes.len() > PAGE_SCAN;
    bytes.truncate(PAGE_SCAN);
    let text = redact(&clean(&decode(bytes, scan_cut)?)).text;
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    // A scan that stopped mid-line holds a partial last line: never show it.
    if scan_cut && lines.last().is_some_and(|line| !line.ends_with('\n')) {
        lines.pop();
    }
    let from = (window.start as usize).saturating_sub(1);
    if from >= lines.len() {
        return Ok(if scan_cut {
            "[empty window: the file is larger than the scan limit]".to_owned()
        } else {
            format!("[empty window: the file has {} lines]", lines.len())
        });
    }
    let mut end = lines.len().min(from.saturating_add(window.max as usize));
    // Cut at the last whole line that fits the read cap, so the next window
    // can start right after it.
    let mut size = 0usize;
    let fits = lines[from..end]
        .iter()
        .take_while(|line| {
            size += line.len();
            size <= limits.read_bytes
        })
        .count();
    let mut out;
    if fits == 0 {
        // One line alone is over the cap: cut it, there is no whole line to end on.
        out = lines[from].to_owned();
        cap(&mut out, limits.read_bytes);
        out.push('\n');
        out.push_str(READ_MARKER);
        return Ok(out);
    }
    end = from + fits;
    out = lines[from..end].concat();
    if end < lines.len() {
        out.push_str(&format!("{MORE_MARKER_PREFIX} {}]", end + 1));
    } else if scan_cut {
        // What follows lies past the scan: a next start_line could not read it.
        out.push_str(SCAN_MARKER);
    }
    Ok(out)
}

/// What a directory entry is, as far as the tools care. A symlink is its own
/// kind: it is reported as such, never followed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Dir,
    File,
    Link,
    Other,
    /// The type could not be told (macOS `DT_UNKNOWN` and a failed `fstatat`):
    /// never shown, never entered.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Unknown,
}

impl Kind {
    pub(super) fn is_dir(self) -> bool {
        self == Kind::Dir
    }
    pub(super) fn is_file(self) -> bool {
        self == Kind::File
    }
    pub(super) fn is_symlink(self) -> bool {
        self == Kind::Link
    }
}

/// The entries of an open directory, at most `max` of them, and whether more
/// were left. Read through the descriptor itself (see `read_dir_fd`), so it is
/// the opened directory and not a path that is listed. A symlink is reported as
/// such, never followed.
pub(super) fn entries(
    fd: &OwnedFd,
    max: usize,
    budget: &Budget,
) -> Result<(Vec<(OsString, Kind)>, bool), Failure> {
    let dir = read_dir_fd(fd).map_err(|_| Failure::Unreadable)?;
    let mut out = Vec::new();
    for entry in dir {
        if out.len() == max || budget.spent() {
            return Ok((out, true));
        }
        #[cfg(test)]
        std::thread::sleep(budget.entry_delay);
        out.push(entry.map_err(|_| Failure::Unreadable)?);
    }
    Ok((out, false))
}

/// Linux: the descriptor is listed through `/proc/self/fd`.
#[cfg(target_os = "linux")]
fn read_dir_fd(
    fd: &OwnedFd,
) -> std::io::Result<impl Iterator<Item = std::io::Result<(OsString, Kind)>>> {
    let dir = std::fs::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd()))?;
    Ok(dir.map(|entry| {
        let entry = entry?;
        let kind = entry.file_type()?;
        let kind = if kind.is_dir() {
            Kind::Dir
        } else if kind.is_file() {
            Kind::File
        } else if kind.is_symlink() {
            Kind::Link
        } else {
            Kind::Other
        };
        Ok((entry.file_name(), kind))
    }))
}

/// macOS: `fdopendir` on a duplicate of the descriptor. Written without a macOS
/// compiler at hand: keep it small.
#[cfg(target_os = "macos")]
fn read_dir_fd(
    fd: &OwnedFd,
) -> std::io::Result<impl Iterator<Item = std::io::Result<(OsString, Kind)>>> {
    use std::{ffi::CStr, os::unix::ffi::OsStrExt};

    struct Dir(*mut libc::DIR);
    impl Drop for Dir {
        fn drop(&mut self) {
            // SAFETY: `self.0` came from `fdopendir` and is closed once, here.
            unsafe { libc::closedir(self.0) };
        }
    }
    impl Iterator for Dir {
        type Item = std::io::Result<(OsString, Kind)>;
        fn next(&mut self) -> Option<Self::Item> {
            loop {
                // SAFETY: `readdir` returns NULL at the end or on an error, told
                // apart by `errno`; the entry is read before the next call.
                let entry = unsafe {
                    *libc::__error() = 0;
                    libc::readdir(self.0)
                };
                if entry.is_null() {
                    // SAFETY: `__error` points at this thread's `errno`.
                    return match unsafe { *libc::__error() } {
                        0 => None,
                        errno => Some(Err(std::io::Error::from_raw_os_error(errno))),
                    };
                }
                // SAFETY: a non-NULL entry has a NUL-terminated `d_name`.
                let (name, d_type) = unsafe {
                    let entry = &*entry;
                    (
                        CStr::from_ptr(entry.d_name.as_ptr()).to_bytes(),
                        entry.d_type,
                    )
                };
                if name == b"." || name == b".." {
                    continue;
                }
                let kind = match d_type {
                    libc::DT_DIR => Kind::Dir,
                    libc::DT_REG => Kind::File,
                    libc::DT_LNK => Kind::Link,
                    // SAFETY: `self.0` is the open stream.
                    libc::DT_UNKNOWN => kind_at(unsafe { libc::dirfd(self.0) }, name),
                    _ => Kind::Other,
                };
                return Some(Ok((OsStr::from_bytes(name).to_os_string(), kind)));
            }
        }
    }

    // SAFETY: `fcntl` takes no pointer here; a failed duplicate is -1. The
    // duplicate keeps close-on-exec, which a plain `dup` would drop.
    let copy = unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if copy < 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: on success `fdopendir` owns `copy`; on failure it is still ours.
    let dir = unsafe { libc::fdopendir(copy) };
    if dir.is_null() {
        let error = std::io::Error::last_os_error();
        // SAFETY: `copy` is a descriptor this function owns.
        unsafe { libc::close(copy) };
        return Err(error);
    }
    // The duplicate shares its offset with `fd`: start from the top.
    // SAFETY: `dir` is a valid open stream.
    unsafe { libc::rewinddir(dir) };
    Ok(Dir(dir))
}

/// The kind of `name` in the folder `dirfd`, from `fstatat` without following a
/// link. Any failure is `Unknown`, which `visible` hides.
#[cfg(any(target_os = "macos", test))]
fn kind_at(dirfd: i32, name: &[u8]) -> Kind {
    let Ok(name) = std::ffi::CString::new(name) else {
        return Kind::Unknown;
    };
    // SAFETY: `stat` is plain data; `fstatat` fills it when it returns 0.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `name` is NUL-terminated and `st` is a valid out pointer.
    let rc = unsafe { libc::fstatat(dirfd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
    if rc != 0 {
        return Kind::Unknown;
    }
    match st.st_mode & libc::S_IFMT {
        libc::S_IFDIR => Kind::Dir,
        libc::S_IFREG => Kind::File,
        libc::S_IFLNK => Kind::Link,
        _ => Kind::Other,
    }
}

/// Whether `dir/name` may be shown. A link is judged by where it leads, and a
/// dangling one is hidden.
pub(super) fn visible(
    roots: &SecretRoots,
    budget: &Budget,
    dir: &Path,
    name: &OsStr,
    kind: Kind,
) -> bool {
    if kind == Kind::Unknown || is_excluded_name(&name.to_string_lossy()) {
        return false;
    }
    let full = dir.join(name);
    if kind.is_symlink() {
        !budget.spent()
            && full
                .canonicalize()
                .is_ok_and(|real| roots.judge_real(&real))
    } else {
        roots.judge_real(&full)
    }
}

/// Whether redaction would change the name. Such a name is skipped: neither
/// listed nor matched, and a folder with one is not entered. Showing it as
/// `[REDACTED]`, or matching a query against the raw name, would tell the
/// model which prefixes of a key exist.
pub(super) fn redaction_changes(name: &OsStr) -> bool {
    let line = one_line(name);
    redact(&line).text != line
}

/// A name that fits on one line: escapes and bidi marks are gone, and so is
/// every remaining control character.
pub(super) fn one_line(name: &OsStr) -> String {
    clean(&name.to_string_lossy())
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn list_dir(
    roots: &SecretRoots,
    budget: &Budget,
    env: &ToolEnv,
    path: &str,
    limits: &Limits,
    view: Option<&StagedView>,
) -> Result<String, Failure> {
    // A folder only the batch makes (no disk yet) has no real path to resolve.
    let virtual_dir = view.and_then(|v| v.dir(roots, &env.origin, path));
    let (real, fd) = match (resolve(roots, &env.origin, path), virtual_dir) {
        (PathVerdict::Allowed(real), _) => {
            let fd = open_checked(roots, &real, true)?;
            (real, Some(fd))
        }
        (_, Some(real)) => (real, None),
        _ => return Err(Failure::Refused),
    };
    let (found, scan_cut) = match &fd {
        Some(fd) => entries(fd, limits.visited, budget)?,
        None => (Vec::new(), false),
    };
    let mut omitted = false;
    let mut shown: Vec<(String, char, bool)> = found
        .iter()
        .filter(|(name, kind)| visible(roots, budget, &real, name, *kind))
        .filter(|(name, _)| {
            let hide = redaction_changes(name);
            omitted |= hide;
            !hide
        })
        .map(|(name, kind)| {
            let tag = if kind.is_dir() {
                'd'
            } else if kind.is_file() {
                'f'
            } else if kind.is_symlink() {
                'l'
            } else {
                '?'
            };
            (plain(one_line(name)), tag, false)
        })
        .collect();
    // Names the batch adds. One already on disk keeps its row: only its
    // content is staged.
    for (name, is_dir) in view.map(|v| v.children(&real)).unwrap_or_default() {
        let known = found.iter().any(|(n, _)| *n == name);
        if known {
            continue;
        }
        let hidden = is_excluded_name(&name.to_string_lossy())
            || !roots.judge_real(&real.join(&name))
            || redaction_changes(&name);
        if hidden {
            omitted = true;
            continue;
        }
        shown.push((one_line(&name), if is_dir { 'd' } else { 'f' }, true));
    }
    shown.sort();
    let cut = scan_cut || shown.len() > limits.list_entries;
    shown.truncate(limits.list_entries);
    let mut lines: Vec<String> = shown
        .into_iter()
        .map(|(name, tag, pending)| match pending {
            true => format!("{tag} {name} {MARKER}"),
            false => format!("{tag} {name}"),
        })
        .collect();
    if lines.is_empty() && !cut && !omitted {
        lines.push("(empty)".into());
    }
    if omitted {
        lines.push(OMITTED_MARKER.into());
    }
    if cut {
        lines.push(LIST_MARKER.into());
    }
    Ok(lines.join("\n"))
}

/// Breadth-first search below HOME for folders whose name contains `query`.
/// Each folder is opened without following a link and judged again; a link is
/// never entered; excluded folders are skipped, never entered. The bounds are
/// depth, entries looked at, wall time and results.
fn find_dir(
    roots: &SecretRoots,
    budget: &Budget,
    query: &str,
    limits: &Limits,
) -> Result<String, Failure> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Err(Failure::EmptyQuery);
    }
    let mut queue = VecDeque::from([PathBuf::new()]);
    let (mut visited, mut cut, mut omitted) = (0usize, false, false);
    let mut found: Vec<String> = Vec::new();
    'search: while let Some(rel) = queue.pop_front() {
        // A spent budget stops the walk before the next open, even when the
        // folders left in the queue have no entries to trip the per-entry check.
        if budget.spent() {
            cut = true;
            break;
        }
        let level = rel.components().count();
        let dir = roots.home().join(&rel);
        #[cfg(test)]
        {
            OPENS.with(|c| c.set(c.get() + 1));
            std::thread::sleep(OPEN_DELAY.with(|c| c.get()));
        }
        let Ok(fd) = open_checked(roots, &dir, true) else {
            continue;
        };
        let Ok((mut children, more)) = entries(&fd, limits.visited, budget) else {
            continue;
        };
        cut |= more;
        children.sort_by(|a, b| a.0.cmp(&b.0));
        for (name, kind) in children {
            visited += 1;
            if budget.spent() || visited > limits.visited {
                cut = true;
                break 'search;
            }
            if !kind.is_dir() || !visible(roots, budget, &dir, &name, kind) {
                continue;
            }
            if redaction_changes(&name) {
                omitted = true;
                continue;
            }
            if level >= limits.depth {
                // Frontier: nothing here is reported, only noted as unexplored.
                cut = true;
                break;
            }
            let child = rel.join(&name);
            // The joined path can read as a secret where no part does alone.
            if redaction_changes(child.as_os_str()) {
                omitted = true;
                continue;
            }
            if name.to_string_lossy().to_lowercase().contains(&needle) {
                found.push(format!("~/{}", one_line(child.as_os_str())));
                if found.len() == limits.results {
                    cut = true;
                    break 'search;
                }
            }
            queue.push_back(child);
        }
    }
    let mut out = if found.is_empty() {
        "no match".to_owned()
    } else {
        found.join("\n")
    };
    if omitted {
        out.push('\n');
        out.push_str(OMITTED_MARKER);
    }
    if cut {
        out.push('\n');
        out.push_str(FIND_MARKER);
    }
    Ok(out)
}

// Needs the file tools: they open files below HOME without a link, Linux and macOS.
// `cfg(test)` stays on its own line: the audit drops exactly that attribute.
#[cfg(test)]
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    pub(super) struct Fixture {
        pub dir: tempfile::TempDir,
        pub home: PathBuf,
    }

    pub(super) fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let home = root.join("home");
        for sub in ["home/dev/app", "home/.ssh", "home/outside-link", "outside"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        fs::remove_dir(root.join("home/outside-link")).unwrap();
        fs::write(home.join("dev/app/main.rs"), "fn main() {}\n").unwrap();
        fs::write(home.join(".ssh/id"), "SECRET-TOKEN-123").unwrap();
        fs::write(root.join("outside/note.txt"), "out").unwrap();
        Fixture { dir, home }
    }

    pub(super) fn env(home: &Path) -> ToolEnv {
        ToolEnv {
            drives: Default::default(),
            drive_grant: None,
            home: Some(home.into()),
            xdg_config_home: None,
            xdg_data_home: None,
            origin: home.to_path_buf(),
        }
    }

    fn read(env: &ToolEnv, path: &str) -> Result<String, Failure> {
        execute(
            &Call::ReadFile {
                path: path.into(),
                lines: None,
            },
            env,
            &Limits::default(),
        )
    }

    #[test]
    fn reads_a_text_file_by_tilde_absolute_and_relative_path() {
        let f = fixture();
        let mut e = env(&f.home);
        let abs = f.home.join("dev/app/main.rs");
        assert_eq!(read(&e, "~/dev/app/main.rs").unwrap(), "fn main() {}\n");
        assert_eq!(read(&e, abs.to_str().unwrap()).unwrap(), "fn main() {}\n");
        e.origin = f.home.join("dev");
        assert_eq!(read(&e, "app/main.rs").unwrap(), "fn main() {}\n");
    }

    #[test]
    fn home_unset_empty_or_relative_refuses_every_call_and_never_uses_root() {
        let f = fixture();
        for home in [
            None,
            Some(OsString::new()),
            Some("relative/home".into()),
            Some("/".into()),
        ] {
            let mut e = env(&f.home);
            e.home = home;
            e.origin = f.home.clone();
            for call in [
                Call::ReadFile {
                    path: "~/dev/app/main.rs".into(),
                    lines: None,
                },
                Call::ReadFile {
                    path: "/etc/hostname".into(),
                    lines: None,
                },
                Call::ListDir { path: "~".into() },
                Call::FindDir {
                    query: "app".into(),
                },
            ] {
                assert_eq!(
                    execute(&call, &e, &Limits::default()),
                    Err(Failure::Refused),
                    "{:?} {call:?}",
                    e.home
                );
            }
        }
    }

    #[test]
    fn an_unreadable_secret_root_refuses_the_whole_call() {
        let f = fixture();
        fs::remove_dir_all(f.home.join(".ssh")).unwrap();
        let looped = f.home.join(".ssh");
        symlink(&looped, &looped).unwrap();
        assert_eq!(
            read(&env(&f.home), "~/dev/app/main.rs"),
            Err(Failure::Refused)
        );
    }

    #[test]
    fn the_lazarobox_config_and_data_dirs_are_extra_roots_even_when_moved_by_xdg() {
        let f = fixture();
        let data = f.home.join("custom-data/lazarobox");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("chat.db"), "rows").unwrap();
        let config = f.home.join("custom-config/lazarobox");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("config.toml"), "token").unwrap();
        let mut e = env(&f.home);
        assert!(read(&e, "~/custom-data/lazarobox/chat.db").is_ok());
        e.xdg_data_home = Some(f.home.join("custom-data").into());
        e.xdg_config_home = Some(f.home.join("custom-config").into());
        assert_eq!(
            read(&e, "~/custom-data/lazarobox/chat.db"),
            Err(Failure::Refused)
        );
        assert_eq!(
            read(&e, "~/custom-config/lazarobox/config.toml"),
            Err(Failure::Refused)
        );
    }

    #[test]
    fn the_per_turn_cli_files_with_the_token_are_refused_under_any_data_dir() {
        let f = fixture();
        let turn_files = |data: &Path| {
            let turn = data.join("cli-tmp/42-1");
            fs::create_dir_all(turn.join("work/.gemini")).unwrap();
            fs::write(turn.join("mcp.json"), "TOKEN").unwrap();
            fs::write(turn.join("work/.gemini/settings.json"), "TOKEN").unwrap();
        };
        let mut e = env(&f.home);
        // The default data dir, then one moved by `XDG_DATA_HOME` in HOME.
        turn_files(&f.home.join(".local/share/lazarobox"));
        turn_files(&f.home.join("moved/lazarobox"));
        for (data, xdg) in [(".local/share", None), ("moved", Some("moved"))] {
            e.xdg_data_home = xdg.map(|x| f.home.join(x).into());
            for file in ["mcp.json", "work/.gemini/settings.json"] {
                let path = format!("~/{data}/lazarobox/cli-tmp/42-1/{file}");
                assert_eq!(read(&e, &path), Err(Failure::Refused), "{path}");
            }
        }
    }

    #[test]
    fn excluded_outside_and_missing_paths_give_the_same_refusal() {
        let f = fixture();
        symlink(f.home.join("../outside/note.txt"), f.home.join("link")).unwrap();
        let e = env(&f.home);
        for path in [
            "~/.ssh/id",
            "../outside/note.txt",
            "~/link",
            "~/nope",
            "~root/x",
        ] {
            let err = read(&e, path).unwrap_err();
            assert_eq!(err, Failure::Refused, "{path}");
            assert_eq!(err.message(), REFUSED);
        }
    }

    #[test]
    fn nul_bytes_and_invalid_utf8_are_not_text_and_the_error_holds_no_content() {
        let f = fixture();
        fs::write(f.home.join("bin"), b"SECRET-TOKEN-123\0more").unwrap();
        fs::write(f.home.join("latin"), b"SECRET-TOKEN-123 \xe9 caf\xe9").unwrap();
        let e = env(&f.home);
        for path in ["~/bin", "~/latin"] {
            let err = read(&e, path).unwrap_err();
            assert_eq!(err, Failure::NotText, "{path}");
            assert!(!err.message().contains("SECRET-TOKEN-123"));
        }
    }

    #[test]
    fn a_big_file_is_cut_at_the_cap_on_a_char_boundary_and_says_so() {
        let f = fixture();
        let limits = Limits {
            read_bytes: 9,
            ..Limits::default()
        };
        fs::write(f.home.join("big"), "aaaaaaaaé-tail").unwrap();
        let out = execute(
            &Call::ReadFile {
                path: "~/big".into(),
                lines: None,
            },
            &env(&f.home),
            &limits,
        )
        .unwrap();
        assert_eq!(out, format!("aaaaaaaa\n{READ_MARKER}"));
        fs::write(f.home.join("exact"), "012345678").unwrap();
        let out = execute(
            &Call::ReadFile {
                path: "~/exact".into(),
                lines: None,
            },
            &env(&f.home),
            &limits,
        )
        .unwrap();
        assert_eq!(out, "012345678");
    }

    #[test]
    fn recognizable_secrets_are_redacted() {
        let f = fixture();
        fs::write(f.home.join("conf"), "key = sk-abcDEF1234567890\nname = x\n").unwrap();
        let out = read(&env(&f.home), "~/conf").unwrap();
        assert!(!out.contains("sk-abcDEF1234567890"), "{out}");
        assert!(out.contains("name = x"));
    }

    fn numbered(count: usize) -> String {
        (1..=count).map(|n| format!("line {n}\n")).collect()
    }

    fn page(env: &ToolEnv, path: &str, start: u32, max: u32, limits: &Limits) -> String {
        let call = Call::ReadFile {
            path: path.into(),
            lines: Some(Lines { start, max }),
        };
        execute(&call, env, limits).unwrap()
    }

    // Spec (code-search, read_file paging): Window.
    #[test]
    fn a_window_returns_the_requested_lines_and_says_more_follow() {
        let f = fixture();
        fs::write(f.home.join("long"), numbered(500)).unwrap();
        let out = page(&env(&f.home), "~/long", 100, 20, &Limits::default());
        let want: String = (100..120).map(|n| format!("line {n}\n")).collect();
        assert_eq!(out, format!("{want}{MORE_MARKER_PREFIX} 120]"));
        // The last window has nothing after it: no marker.
        let tail = page(&env(&f.home), "~/long", 491, 20, &Limits::default());
        let want: String = (491..=500).map(|n| format!("line {n}\n")).collect();
        assert_eq!(tail, want);
    }

    // Spec (code-search, read_file paging): Past the end.
    #[test]
    fn a_start_past_the_end_is_an_empty_window_with_a_note() {
        let f = fixture();
        fs::write(f.home.join("ten"), numbered(10)).unwrap();
        let out = page(&env(&f.home), "~/ten", 50, 20, &Limits::default());
        assert_eq!(out, "[empty window: the file has 10 lines]");
        // One past the last line is also empty; the last line is not.
        let edge = page(&env(&f.home), "~/ten", 11, 5, &Limits::default());
        assert_eq!(edge, "[empty window: the file has 10 lines]");
        assert_eq!(
            page(&env(&f.home), "~/ten", 10, 5, &Limits::default()),
            "line 10\n"
        );
    }

    // Spec (code-search, read_file paging): Window.
    #[test]
    fn a_window_ending_at_the_scan_limit_does_not_offer_an_unreadable_start() {
        let f = fixture();
        let mut text = String::new();
        while text.len() < PAGE_SCAN + 100 {
            text.push_str("0123456789\n");
        }
        fs::write(f.home.join("huge"), &text).unwrap();
        let lines_scanned = PAGE_SCAN / 11;
        let out = page(
            &env(&f.home),
            "~/huge",
            lines_scanned as u32 - 1,
            100,
            &Limits::default(),
        );
        assert!(out.ends_with(SCAN_MARKER), "{out:?}");
        assert!(!out.contains(MORE_MARKER_PREFIX), "{out:?}");
    }

    #[test]
    fn a_window_is_redacted_and_bounded_by_the_read_cap() {
        let f = fixture();
        fs::write(
            f.home.join("conf"),
            "a\nkey = sk-abcDEF1234567890\nname = x\n",
        )
        .unwrap();
        let out = page(&env(&f.home), "~/conf", 2, 2, &Limits::default());
        assert!(!out.contains("sk-abcDEF1234567890"), "{out}");
        assert!(out.contains("name = x"), "{out}");
        fs::write(f.home.join("wide"), numbered(500)).unwrap();
        let limits = Limits {
            read_bytes: 20,
            ..Limits::default()
        };
        let out = page(&env(&f.home), "~/wide", 1, 100, &limits);
        // Cut at a whole line, and the next window starts right after it.
        assert_eq!(out, format!("line 1\nline 2\n{MORE_MARKER_PREFIX} 3]"));
        let next = page(&env(&f.home), "~/wide", 3, 100, &limits);
        assert_eq!(next, format!("line 3\nline 4\n{MORE_MARKER_PREFIX} 5]"));
        // A single line over the cap has no whole-line cut: the cap marker stays.
        fs::write(f.home.join("one"), format!("{}\nnext\n", "w".repeat(50))).unwrap();
        let out = page(&env(&f.home), "~/one", 1, 5, &limits);
        assert_eq!(out, format!("{}\n{READ_MARKER}", "w".repeat(20)));
    }

    #[test]
    fn a_sqlite_file_gets_its_own_message_and_other_binaries_keep_theirs() {
        let f = fixture();
        let mut db = b"SQLite format 3\0".to_vec();
        db.extend_from_slice(b"SECRET-ROW-1\0\0");
        fs::write(f.home.join("app.db"), &db).unwrap();
        fs::write(f.home.join("bin"), b"SQLite format 4\0x").unwrap();
        let e = env(&f.home);
        let paged = Call::ReadFile {
            path: "~/app.db".into(),
            lines: Some(Lines { start: 1, max: 5 }),
        };
        for result in [
            read(&e, "~/app.db"),
            execute(&paged, &e, &Limits::default()),
        ] {
            let err = result.unwrap_err();
            assert_eq!(err, Failure::Sqlite);
            let text = err.message();
            assert!(text.contains("SQLite database") && text.contains("sqlite3"));
            assert!(
                text.contains("for the user to run in their pane")
                    && !text.contains("SECRET-ROW-1")
            );
            assert!(!text.contains("run_in_pane"));
        }
        assert_eq!(read(&e, "~/bin").unwrap_err(), Failure::NotText);
    }

    #[test]
    fn a_paged_read_still_refuses_binary_and_secret_files() {
        let f = fixture();
        fs::write(f.home.join("bin"), b"a\0b\n").unwrap();
        let call = |path: &str| Call::ReadFile {
            path: path.into(),
            lines: Some(Lines { start: 1, max: 5 }),
        };
        let run = |path: &str| execute(&call(path), &env(&f.home), &Limits::default());
        assert_eq!(run("~/bin"), Err(Failure::NotText));
        assert_eq!(run("~/.ssh/id"), Err(Failure::Refused));
    }

    // Spec (code-write, Deny rules): reads of `.git/config` are refused.
    #[test]
    fn git_config_files_are_refused_with_the_standard_text() {
        let f = fixture();
        let git = f.home.join("dev/app/.git");
        fs::create_dir_all(git.join("modules/sub")).unwrap();
        for file in ["config", "config.worktree", "modules/sub/config"] {
            fs::write(git.join(file), "[remote]\nurl = https://x\n").unwrap();
        }
        fs::write(git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::create_dir_all(f.home.join("dev/app/src")).unwrap();
        fs::write(f.home.join("dev/app/src/config"), "ok\n").unwrap();
        symlink(git.join("config"), f.home.join("dev/app/alias")).unwrap();
        let e = env(&f.home);
        for path in [
            "~/dev/app/.git/config",
            "~/dev/app/.git/config.worktree",
            "~/dev/app/.git/modules/sub/config",
            "~/dev/app/alias",
        ] {
            let err = read(&e, path).unwrap_err();
            assert_eq!((err, err.message()), (Failure::Refused, REFUSED), "{path}");
        }
        assert_eq!(
            read(&e, "~/dev/app/.git/HEAD").unwrap(),
            "ref: refs/heads/main\n"
        );
        assert_eq!(read(&e, "~/dev/app/src/config").unwrap(), "ok\n");
    }

    // `.git/FETCH_HEAD` lists the remote URLs a fetch used: refused like the
    // git configuration, also through a link.
    #[test]
    fn fetch_head_is_refused_like_the_git_config() {
        let f = fixture();
        let git = f.home.join("dev/app/.git");
        fs::create_dir_all(&git).unwrap();
        fs::write(git.join("FETCH_HEAD"), "abc\t\thttps://u:tok@host/r\n").unwrap();
        symlink(git.join("FETCH_HEAD"), f.home.join("dev/app/alias")).unwrap();
        let e = env(&f.home);
        for path in ["~/dev/app/.git/FETCH_HEAD", "~/dev/app/alias"] {
            let err = read(&e, path).unwrap_err();
            assert_eq!((err, err.message()), (Failure::Refused, REFUSED), "{path}");
        }
    }

    // A read kept within the root is judged on the file it opens: a link in
    // the root that leads out of it, or a path that climbs out, reads nothing.
    #[test]
    fn a_read_kept_within_the_root_refuses_what_leads_out_of_it() {
        let f = fixture();
        let mut e = env(&f.home);
        e.origin = f.home.join("dev/app");
        fs::write(f.home.join("dev/other.txt"), "other").unwrap();
        symlink(
            f.home.join("dev/other.txt"),
            f.home.join("dev/app/link.txt"),
        )
        .unwrap();
        let read_in = |path: &str, within| {
            let call = Call::ReadFile {
                path: path.into(),
                lines: None,
            };
            let cancel = AtomicBool::new(false);
            execute_within(&call, &e, &Limits::default(), &cancel, None, within)
        };
        assert_eq!(read_in("link.txt", Within::Anywhere).unwrap(), "other");
        assert_eq!(read_in("link.txt", Within::Root), Err(Failure::Refused));
        assert_eq!(read_in("../other.txt", Within::Root), Err(Failure::Refused));
        assert_eq!(read_in("main.rs", Within::Root).unwrap(), "fn main() {}\n");
    }

    #[test]
    fn a_hard_link_to_a_secret_is_refused() {
        let f = fixture();
        fs::hard_link(f.home.join(".ssh/id"), f.home.join("innocent.txt")).unwrap();
        assert_eq!(read(&env(&f.home), "~/innocent.txt"), Err(Failure::Refused));
        // The same file with one link is fine.
        fs::write(f.home.join("solo.txt"), "ok").unwrap();
        assert_eq!(read(&env(&f.home), "~/solo.txt").unwrap(), "ok");
    }

    #[test]
    fn a_fifo_a_directory_and_a_device_are_not_read_and_never_block() {
        let f = fixture();
        let fifo = std::ffi::CString::new(f.home.join("pipe").to_str().unwrap()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        let e = env(&f.home);
        let _socket = std::os::unix::net::UnixListener::bind(f.home.join("sock")).unwrap();
        for path in ["~/pipe", "~/dev", "~/sock"] {
            assert_eq!(read(&e, path), Err(Failure::Refused), "{path}");
        }
    }

    #[test]
    fn a_token_split_by_a_zero_width_char_is_redacted() {
        let f = fixture();
        fs::write(f.home.join("conf"), "k = sk-abcDEF\u{200b}1234567890\n").unwrap();
        let out = read(&env(&f.home), "~/conf").unwrap();
        assert!(!out.contains("1234567890"), "{out:?}");
        assert!(out.contains("[REDACTED]"), "{out:?}");
    }

    #[test]
    fn a_secret_straddling_the_cap_is_redacted_whole_before_the_cut() {
        let f = fixture();
        fs::write(f.home.join("conf"), "xxxxxxxxx sk-abcDEF1234567890 tail").unwrap();
        let limits = Limits {
            read_bytes: 20,
            ..Limits::default()
        };
        let out = execute(
            &Call::ReadFile {
                path: "~/conf".into(),
                lines: None,
            },
            &env(&f.home),
            &limits,
        )
        .unwrap();
        assert_eq!(out, format!("xxxxxxxxx [REDACTED]\n{READ_MARKER}"));
    }

    #[test]
    fn a_secret_cut_by_the_window_edge_never_survives_even_when_redaction_shrank_the_text() {
        let f = fixture();
        let secret = format!("sk-{}", "a1B2".repeat(50));
        let mut text = String::new();
        for _ in 0..9 {
            text.push_str(&secret);
            text.push(' ');
        }
        // The window is read_bytes + REDACT_MARGIN = 2024 bytes: the last
        // secret starts at 2016 and is cut by the edge.
        text.push_str(&"p".repeat(2016 - text.len() - 1));
        text.push(' ');
        assert_eq!(text.len(), 2016);
        text.push_str("sk-QWERTYUIOPASDF1234567890 tail");
        fs::write(f.home.join("conf"), &text).unwrap();
        let limits = Limits {
            read_bytes: 1000,
            ..Limits::default()
        };
        let out = execute(
            &Call::ReadFile {
                path: "~/conf".into(),
                lines: None,
            },
            &env(&f.home),
            &limits,
        )
        .unwrap();
        assert!(!out.contains("sk-"), "{out:?}");
        assert!(out.ends_with(READ_MARKER), "{out:?}");
        assert!(out.contains("[REDACTED]"), "{out:?}");
    }

    #[test]
    fn an_entry_of_unknown_kind_is_never_visible() {
        let f = fixture();
        let roots = SecretRoots::load(&f.home, &[]).unwrap();
        let cancel = AtomicBool::new(false);
        let budget = Budget::new(&Limits::default(), &cancel);
        let dir = f.home.join("dev/app");
        let name = OsStr::new("main.rs");
        assert!(visible(&roots, &budget, &dir, name, Kind::File));
        assert!(visible(&roots, &budget, &dir, name, Kind::Other));
        assert!(!visible(&roots, &budget, &dir, name, Kind::Unknown));
    }

    #[test]
    fn kind_at_tells_dir_file_and_link_without_following_and_fails_closed() {
        let f = fixture();
        let dir = std::fs::File::open(f.home.join("dev/app")).unwrap();
        symlink("main.rs", f.home.join("dev/app/ln")).unwrap();
        let at = |name: &str| kind_at(dir.as_raw_fd(), name.as_bytes());
        assert_eq!(at("main.rs"), Kind::File);
        assert_eq!(at("ln"), Kind::Link);
        assert_eq!(at("missing"), Kind::Unknown);
        assert_eq!(at("bad\0name"), Kind::Unknown);
        let parent = std::fs::File::open(f.home.join("dev")).unwrap();
        assert_eq!(kind_at(parent.as_raw_fd(), b"app"), Kind::Dir);
    }

    #[test]
    fn a_window_with_no_safe_cut_point_says_so_instead_of_an_empty_body() {
        let f = fixture();
        // Minified JSON or base64: one long line, no whitespace to cut at.
        fs::write(f.home.join("blob"), "A".repeat(3000)).unwrap();
        let limits = Limits {
            read_bytes: 100,
            ..Limits::default()
        };
        let out = execute(
            &Call::ReadFile {
                path: "~/blob".into(),
                lines: None,
            },
            &env(&f.home),
            &limits,
        )
        .unwrap();
        assert_eq!(out, NO_CUT_MARKER);
    }

    #[test]
    fn a_link_swapped_in_after_the_judgment_is_not_followed() {
        let f = fixture();
        let roots = SecretRoots::load(&f.home, &[]).unwrap();
        let real = f.home.join("dev/app/main.rs");
        assert!(open_checked(&roots, &real, false).is_ok());
        // The file becomes a link to a secret.
        fs::remove_file(&real).unwrap();
        symlink(f.home.join(".ssh/id"), &real).unwrap();
        assert_eq!(
            open_checked(&roots, &real, false).unwrap_err(),
            Failure::Refused
        );
        // A parent folder becomes a link to another folder.
        fs::remove_file(&real).unwrap();
        fs::rename(f.home.join("dev/app"), f.home.join("dev/app-moved")).unwrap();
        symlink(f.home.join("../outside"), f.home.join("dev/app")).unwrap();
        assert_eq!(
            open_checked(&roots, &real, false).unwrap_err(),
            Failure::Refused
        );
    }

    #[test]
    fn the_opened_descriptor_is_judged_again_against_the_snapshot() {
        let f = fixture();
        let roots = SecretRoots::load(&f.home, &[]).unwrap();
        // Opens fine, but the policy refuses what it is.
        for secret in [f.home.join(".ssh/id"), f.home.join("../outside/note.txt")] {
            assert!(open_checked(&roots, &secret, false).is_err(), "{secret:?}");
        }
    }

    fn list(env: &ToolEnv, path: &str, limits: &Limits) -> Result<String, Failure> {
        execute(&Call::ListDir { path: path.into() }, env, limits)
    }

    fn find(env: &ToolEnv, query: &str, limits: &Limits) -> Result<String, Failure> {
        execute(
            &Call::FindDir {
                query: query.into(),
            },
            env,
            limits,
        )
    }

    #[test]
    fn list_dir_returns_sorted_entries_with_kinds_and_omits_excluded_ones() {
        let f = fixture();
        let dev = f.home.join("dev");
        fs::create_dir_all(dev.join("zeta")).unwrap();
        fs::write(dev.join("a.txt"), "x").unwrap();
        fs::write(dev.join(".env"), "x").unwrap();
        fs::write(dev.join(".NPMRC"), "x").unwrap();
        fs::create_dir_all(dev.join(".env.d")).unwrap();
        symlink(dev.join("a.txt"), dev.join("ok-link")).unwrap();
        symlink(f.home.join(".ssh/id"), dev.join("secret-link")).unwrap();
        symlink(f.home.join("nowhere"), dev.join("dangling")).unwrap();
        let out = list(&env(&f.home), "~/dev", &Limits::default()).unwrap();
        assert_eq!(out, "f a.txt\nd app\nl ok-link\nd zeta");
    }

    #[test]
    fn a_leftover_write_temp_is_not_listed_found_or_read() {
        let f = fixture();
        let dev = f.home.join("dev");
        let temp = ".lbx-0123456789abcdef0123456789abcdef.tmp";
        fs::write(dev.join(temp), "half written").unwrap();
        fs::create_dir_all(dev.join("lbx-keep")).unwrap();
        fs::create_dir_all(dev.join("lbx-up/.lbx-fedcba9876543210fedcba9876543210.tmp")).unwrap();
        let e = env(&f.home);
        let listed = list(&e, "~/dev", &Limits::default()).unwrap();
        assert_eq!(listed, "d app\nd lbx-keep\nd lbx-up");
        assert_eq!(read(&e, &format!("~/dev/{temp}")), Err(Failure::Refused));
        let found = find(&e, "lbx", &Limits::default()).unwrap();
        assert_eq!(found, "~/dev/lbx-keep\n~/dev/lbx-up");
    }

    #[test]
    fn list_dir_of_home_hides_the_secret_folders() {
        let f = fixture();
        fs::create_dir_all(f.home.join(".claude")).unwrap();
        let out = list(&env(&f.home), "~", &Limits::default()).unwrap();
        assert_eq!(out, "d dev");
    }

    #[test]
    fn list_dir_cleans_control_and_bidi_names_and_cannot_forge_a_line() {
        let f = fixture();
        fs::write(f.home.join("a\nf fake\u{202e}b\x1b[31m"), "x").unwrap();
        let out = list(&env(&f.home), "~", &Limits::default()).unwrap();
        assert_eq!(out.lines().count(), 2, "{out:?}");
        assert!(out.chars().all(|c| !c.is_control() || c == '\n'), "{out:?}");
        assert!(!out.contains('\u{202e}'));
    }

    #[test]
    fn list_dir_stops_at_the_cap_and_says_so() {
        let f = fixture();
        for n in 0..5 {
            fs::write(f.home.join(format!("f{n}")), "x").unwrap();
        }
        let limits = Limits {
            list_entries: 3,
            ..Limits::default()
        };
        let out = list(&env(&f.home), "~", &limits).unwrap();
        assert_eq!(out.lines().count(), 4, "{out}");
        assert!(out.ends_with(LIST_MARKER), "{out}");
        let out = list(&env(&f.home), "~/dev", &limits).unwrap();
        assert!(!out.contains("truncated"), "{out}");
    }

    #[test]
    fn list_dir_refuses_excluded_outside_missing_and_file_targets() {
        let f = fixture();
        let e = env(&f.home);
        symlink(f.home.join("../outside"), f.home.join("dev/out")).unwrap();
        for path in [
            "~/.ssh",
            "~/dev/out",
            "..",
            "~/missing",
            "~/dev/app/main.rs",
        ] {
            assert_eq!(
                list(&e, path, &Limits::default()),
                Err(Failure::Refused),
                "{path}"
            );
        }
    }

    #[test]
    fn find_dir_finds_nested_folders_case_insensitively_as_tilde_paths() {
        let f = fixture();
        fs::create_dir_all(f.home.join("dev/Curso-Rust/src")).unwrap();
        fs::create_dir_all(f.home.join("old/deep/curso-rust-2")).unwrap();
        let out = find(&env(&f.home), "curso-rust", &Limits::default()).unwrap();
        assert_eq!(out, "~/dev/Curso-Rust\n~/old/deep/curso-rust-2");
        assert_eq!(
            find(&env(&f.home), "zzz", &Limits::default()).unwrap(),
            "no match"
        );
        assert_eq!(
            find(&env(&f.home), "  ", &Limits::default()),
            Err(Failure::EmptyQuery)
        );
    }

    #[test]
    fn find_dir_skips_excluded_folders_and_does_not_descend_into_them() {
        let f = fixture();
        for dir in [
            ".ssh/curso-rust",
            ".claude/curso-rust",
            "x/.env.d/curso-rust",
            ".aws",
        ] {
            fs::create_dir_all(f.home.join(dir)).unwrap();
        }
        assert_eq!(
            find(&env(&f.home), "curso-rust", &Limits::default()).unwrap(),
            "no match"
        );
        assert_eq!(
            find(&env(&f.home), "aws", &Limits::default()).unwrap(),
            "no match"
        );
        assert_eq!(
            find(&env(&f.home), ".env", &Limits::default()).unwrap(),
            "no match"
        );
    }

    #[test]
    fn find_dir_never_follows_a_symlink() {
        let f = fixture();
        fs::create_dir_all(f.home.join("../outside/curso-rust")).unwrap();
        symlink(f.home.join("../outside"), f.home.join("dev/gate")).unwrap();
        symlink(f.home.join("dev/app"), f.home.join("curso-link")).unwrap();
        assert_eq!(
            find(&env(&f.home), "curso", &Limits::default()).unwrap(),
            "no match"
        );
    }

    #[test]
    fn find_dir_obeys_the_depth_and_result_caps_and_says_so() {
        let f = fixture();
        fs::create_dir_all(f.home.join("a/b/c/target")).unwrap();
        let shallow = Limits {
            depth: 3,
            ..Limits::default()
        };
        let out = find(&env(&f.home), "target", &shallow).unwrap();
        assert_eq!(out, format!("no match\n{FIND_MARKER}"));
        let deep = Limits {
            depth: 4,
            ..Limits::default()
        };
        assert_eq!(
            find(&env(&f.home), "target", &deep).unwrap(),
            "~/a/b/c/target"
        );
        for n in 0..3 {
            fs::create_dir_all(f.home.join(format!("t{n}-hit"))).unwrap();
        }
        let few = Limits {
            results: 2,
            ..Limits::default()
        };
        let out = find(&env(&f.home), "hit", &few).unwrap();
        assert_eq!(out.lines().count(), 3, "{out}");
        assert!(out.ends_with(FIND_MARKER));
    }

    #[test]
    fn find_dir_obeys_the_visited_cap() {
        let f = fixture();
        for n in 0..10 {
            fs::create_dir_all(f.home.join(format!("d{n}"))).unwrap();
        }
        let limits = Limits {
            visited: 4,
            ..Limits::default()
        };
        let out = find(&env(&f.home), "d9", &limits).unwrap();
        assert!(out.ends_with(FIND_MARKER), "{out}");
    }

    #[test]
    fn find_dir_ends_at_its_time_bound_on_a_slow_filesystem() {
        let f = fixture();
        for n in 0..200 {
            fs::create_dir_all(f.home.join(format!("d{n}"))).unwrap();
        }
        let limits = Limits {
            time: Duration::from_millis(40),
            entry_delay: Duration::from_millis(5),
            ..Limits::default()
        };
        let start = Instant::now();
        let out = find(&env(&f.home), "nothing", &limits).unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(400),
            "{:?}",
            start.elapsed()
        );
        assert!(out.ends_with(FIND_MARKER), "{out}");
    }

    // A user tool runs on its own server, never through the read path.
    #[test]
    fn a_user_tool_is_not_a_read_tool() {
        let f = fixture();
        let call = Call::External {
            name: "fs__write".into(),
            server: "fs".into(),
            tool: "write".into(),
            args: serde_json::json!({}),
        };
        let cancel = AtomicBool::new(false);
        let out = execute_with(&call, &env(&f.home), &Limits::default(), &cancel);
        assert_eq!(out, Err(Failure::NotReadTool));
    }

    // Spec (agent-tools, approval model): `execute_with` never asks; asking is
    // the host's job (`ask_for`), so a Local grep, which has no ask, runs here.
    // Needs the file tools: they open files below HOME without a link, Linux and macOS.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn grep_and_glob_are_dispatched_through_execute_with() {
        let f = fixture();
        let cancel = AtomicBool::new(false);
        let run = |call: Call| execute_with(&call, &env(&f.home), &Limits::default(), &cancel);
        let grep = |pattern: &str, dir: Option<&str>| Call::Grep {
            pattern: pattern.into(),
            dir: dir.map(Into::into),
        };
        let out = run(grep("fn main", None)).unwrap();
        assert!(out.starts_with("dev/app/main.rs:1:fn main() {}"), "{out}");
        assert_eq!(
            run(grep("fn main", Some("dev"))).unwrap(),
            "dev/app/main.rs:1:fn main() {}"
        );
        let glob = Call::Glob {
            pattern: "**/*.rs".into(),
            dir: None,
        };
        assert_eq!(run(glob).unwrap(), "dev/app/main.rs");
        assert_eq!(run(grep("(", None)), Err(Failure::BadPattern));
    }

    #[test]
    fn a_cancelled_find_dir_stops_at_once_and_says_it_was_bounded() {
        let f = fixture();
        for n in 0..200 {
            fs::create_dir_all(f.home.join(format!("d{n}"))).unwrap();
        }
        let limits = Limits {
            entry_delay: Duration::from_millis(20),
            ..Limits::default()
        };
        let cancel = AtomicBool::new(true);
        let call = Call::FindDir { query: "d1".into() };
        let start = Instant::now();
        let out = execute_with(&call, &env(&f.home), &limits, &cancel).unwrap();
        assert!(
            start.elapsed() < Duration::from_millis(150),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(out, format!("no match\n{FIND_MARKER}"));
    }

    #[test]
    fn a_cancelled_list_dir_does_not_resolve_links_and_says_it_was_cut() {
        let f = fixture();
        symlink(f.home.join("dev"), f.home.join("a-link")).unwrap();
        let cancel = AtomicBool::new(true);
        let call = Call::ListDir { path: "~".into() };
        let out = execute_with(&call, &env(&f.home), &Limits::default(), &cancel).unwrap();
        assert_eq!(out, LIST_MARKER);
        let live = AtomicBool::new(false);
        let out = execute_with(&call, &env(&f.home), &Limits::default(), &live).unwrap();
        assert_eq!(out, "l a-link\nd dev");
        assert!(!live.load(Ordering::Relaxed));
    }

    #[test]
    fn the_visited_cap_is_exact() {
        // dev, .ssh, dev/app and app/main.rs: four entries in all.
        let f = fixture();
        let exact = Limits {
            visited: 4,
            ..Limits::default()
        };
        assert_eq!(find(&env(&f.home), "zzz", &exact).unwrap(), "no match");
        let short = Limits {
            visited: 3,
            ..Limits::default()
        };
        let out = find(&env(&f.home), "zzz", &short).unwrap();
        assert_eq!(out, format!("no match\n{FIND_MARKER}"));
    }

    #[test]
    fn a_name_that_redaction_would_change_is_neither_listed_nor_found() {
        let f = fixture();
        fs::write(f.home.join("sk-abcDEF1234567890"), "x").unwrap();
        fs::create_dir_all(f.home.join("dev/sk-ghiJKL1234567890/inner-hit")).unwrap();
        fs::create_dir_all(f.home.join("dev/plain-hit")).unwrap();
        let out = list(&env(&f.home), "~", &Limits::default()).unwrap();
        assert_eq!(out, format!("d dev\n{OMITTED_MARKER}"));
        let out = list(&env(&f.home), "~/dev", &Limits::default()).unwrap();
        assert_eq!(out, format!("d app\nd plain-hit\n{OMITTED_MARKER}"));
        // A prefix of the key must not confirm that such a name exists.
        for query in ["sk-g", "sk-ghiJKL", "ghiJKL1234567890", "REDACTED"] {
            let out = find(&env(&f.home), query, &Limits::default()).unwrap();
            assert_eq!(out, format!("no match\n{OMITTED_MARKER}"), "{query}");
        }
        // Nor is the folder entered: its children would carry the name.
        assert_eq!(
            find(&env(&f.home), "inner-hit", &Limits::default()).unwrap(),
            format!("no match\n{OMITTED_MARKER}")
        );
        assert_eq!(
            find(&env(&f.home), "plain-hit", &Limits::default()).unwrap(),
            format!("~/dev/plain-hit\n{OMITTED_MARKER}")
        );
    }

    #[test]
    fn the_omitted_marker_appears_only_when_something_was_omitted() {
        let f = fixture();
        let out = list(&env(&f.home), "~/dev", &Limits::default()).unwrap();
        assert_eq!(out, "d app");
        assert_eq!(
            find(&env(&f.home), "app", &Limits::default()).unwrap(),
            "~/dev/app"
        );
    }

    #[test]
    fn a_joined_path_that_redaction_would_change_is_not_a_result() {
        let f = fixture();
        // `token=` and `abc` are harmless alone; `token=/abc` reads as an
        // assignment whose value is `/abc`.
        fs::create_dir_all(f.home.join("token=/abc")).unwrap();
        let name = OsStr::new("token=");
        assert!(!redaction_changes(name));
        assert!(redaction_changes(OsStr::new("token=/abc")));
        let out = find(&env(&f.home), "abc", &Limits::default()).unwrap();
        assert!(!out.contains("abc"), "{out}");
        assert!(out.contains(OMITTED_MARKER), "{out}");
    }

    #[test]
    fn a_spent_budget_stops_find_dir_before_it_opens_the_next_folder() {
        let f = fixture();
        for n in 0..200 {
            fs::create_dir_all(f.home.join(format!("d{n}"))).unwrap();
        }
        // Every open costs 10 ms; the call has 60 ms.
        let limits = Limits {
            time: Duration::from_millis(60),
            ..Limits::default()
        };
        OPEN_DELAY.with(|c| c.set(Duration::from_millis(10)));
        OPENS.with(|c| c.set(0));
        let out = find(&env(&f.home), "nothing", &limits).unwrap();
        let opens = OPENS.with(|c| c.get());
        assert!(opens < 20, "{opens} folders were opened");
        assert!(out.ends_with(FIND_MARKER), "{out}");
    }

    #[test]
    fn a_hard_linked_file_is_listed_by_name_but_not_readable() {
        let f = fixture();
        fs::hard_link(f.home.join(".ssh/id"), f.home.join("linked.txt")).unwrap();
        let e = env(&f.home);
        let out = list(&e, "~", &Limits::default()).unwrap();
        assert!(out.contains("f linked.txt"), "{out}");
        assert!(!out.contains("SECRET"));
        assert_eq!(read(&e, "~/linked.txt"), Err(Failure::Refused));
    }

    #[test]
    fn the_tools_leave_the_tree_untouched() {
        let f = fixture();
        let snapshot = |root: &Path| {
            let mut all = Vec::new();
            let mut stack = vec![root.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for entry in fs::read_dir(&dir).unwrap() {
                    let p = entry.unwrap().path();
                    let meta = fs::symlink_metadata(&p).unwrap();
                    all.push((p.clone(), meta.len(), meta.modified().unwrap()));
                    if meta.is_dir() {
                        stack.push(p);
                    }
                }
            }
            all.sort();
            all
        };
        let before = snapshot(f.dir.path());
        let e = env(&f.home);
        let _ = read(&e, "~/dev/app/main.rs");
        let _ = read(&e, "~/.ssh/id");
        let _ = list(&e, "~/dev", &Limits::default());
        let _ = find(&e, "app", &Limits::default());
        assert_eq!(snapshot(f.dir.path()), before);
    }
}
