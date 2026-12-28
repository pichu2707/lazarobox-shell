//! The spawn core of `run_command` (design D14). It starts one program with a
//! given environment, with stdout and stderr on a single pipe (so the order is
//! kept), stdin on `/dev/null` and the program leading its own process group,
//! and reads what it prints into a [`Capture`].
//!
//! It sits below the allow-list: it runs whatever it is given, so only code
//! that has already judged the program may call it. This is the one tool file
//! the audit lets start a process.

use std::ffi::OsString;
use std::fs::File;
use std::future::Future;
use std::io;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe::Receiver;
use tokio::process::Command;
use tokio::time::MissedTickBehavior;

use crate::core::ai::jail::{BUSY_WORD, SETUP_WORD, SYSTEM_WORD};
use crate::core::ai::jail::{
    JailArgs, JailSpec, JailSupport, NOT_ENFORCED_MARKER, NetBind, Rlimits, STATUS_FD,
    STATUS_FD_VAR,
};
use crate::core::ai::toolchain::{SYSTEM_RX, env::scrub};
use crate::core::ai::tools::allow::Program;
use crate::core::ai::tools::live::LiveTail;
use crate::core::ai::tools::run::{Capture, Ended};
use crate::runtime::ai_detect::wait_exit_unreaped;
use crate::runtime::proc::GroupKill;
use crate::runtime::tools::integrity::{self, Change};
use crate::runtime::tools::locked;
use crate::runtime::tools::scratch::{Reserved, Scratch};

/// One program to start. The environment is cleared first: `env` is all the
/// program sees.
#[derive(Clone, Debug)]
pub struct Run {
    pub program: PathBuf,
    pub argv: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
    pub timeout: Duration,
}

/// A program the allow-list let through, ready to run in the toolchain jail.
#[derive(Debug)]
pub struct Job {
    /// The `lazarobox` binary that serves `__jail-exec`.
    pub helper: PathBuf,
    /// The rules for the run (`toolchain_spec`); [`profile`] adds the rest.
    pub spec: JailSpec,
    /// `None` for `run_shell`: the program is bash, not one tool.
    pub tool: Option<Program>,
    /// The canonical program and its argv (the allow-list already judged them).
    pub program: PathBuf,
    pub argv: Vec<OsString>,
    /// The canonical project root: the one `rwx` folder.
    pub root: PathBuf,
    pub cwd: PathBuf,
    /// `cwd`, held open since it was approved: the program starts in this
    /// folder, not in whatever the path leads to by then.
    pub dir: Arc<OwnedFd>,
    /// The private `TMPDIR`, already in `spec.rw`. Removed when the run ends.
    pub scratch: Scratch,
    pub timeout: Duration,
    /// How many compile jobs the run may start (`[build] jobs`): set on top
    /// of the scrubbed environment.
    pub build_env: Vec<(OsString, OsString)>,
    /// Where the changes of a run that is dropped (cancelled) before it ends
    /// go. Keep a clone and [`Unreported::drain`] it after each call.
    pub unreported: Unreported,
}

/// The watched-place changes of runs that were dropped before they could
/// return a [`Ran`]. A cancelled `run_jailed` takes its after-snapshot as it
/// is dropped and pushes the diff here; X-d1 drains it (it is a shared handle:
/// clone it into the [`Job`], keep the clone) and treats what it finds like
/// the `changes` of a run that finished. A run that finishes never pushes.
///
/// The drop-time snapshot reads the file system, so it runs on its own
/// detached thread, never on the runtime's: the sink may fill shortly after
/// the drop, not at it. Drain it again later (before a commit or a push, say)
/// and not only right after the cancellation. If that thread cannot start, a
/// [`Kind::Unchecked`] change is pushed instead.
#[derive(Clone, Debug, Default)]
pub struct Unreported(Arc<Mutex<Vec<Change>>>);

impl Unreported {
    /// Takes every change handed over so far, oldest first.
    pub fn drain(&self) -> Vec<Change> {
        std::mem::take(&mut *self.lock())
    }

    /// A copy of what is held, left in place: the user is told of it, and the
    /// next result still carries it for the model.
    pub fn peek(&self) -> Vec<Change> {
        self.lock().clone()
    }

    pub(crate) fn push(&self, changes: Vec<Change>) {
        self.lock().extend(changes);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Change>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Holds the "before" of a run. If the run is dropped (or fails) before it
/// took its own "after", this takes it as it drops, on a detached thread (the
/// drop may run on a runtime thread, which must not block on the file
/// system): the group is already signalled by then (the spawn future drops
/// first), so what a program wrote before it died is seen; a write in the
/// instant between the signal and the death can still be missed (a
/// documented limit). The result reaches [`Job::unreported`] when the thread
/// is done.
pub(crate) struct AfterOnDrop {
    root: PathBuf,
    /// Git dirs outside the root that are watched too (a linked worktree's).
    extra: Vec<PathBuf>,
    before: Option<integrity::Snapshot>,
    unreported: Unreported,
}

impl AfterOnDrop {
    pub(crate) fn new(
        root: PathBuf,
        extra: Vec<PathBuf>,
        before: integrity::Snapshot,
        unreported: Unreported,
    ) -> Self {
        Self {
            root,
            extra,
            before: Some(before),
            unreported,
        }
    }

    /// The "before", for a run that takes its own "after".
    pub(crate) fn disarm(&mut self) -> integrity::Snapshot {
        self.before.take().unwrap_or_default()
    }
}

impl Drop for AfterOnDrop {
    fn drop(&mut self) {
        let Some(before) = self.before.take() else {
            return;
        };
        let (root, extra) = (self.root.clone(), self.extra.clone());
        let sink = self.unreported.clone();
        let spawned = std::thread::Builder::new()
            .name("lbx-after-snapshot".to_owned())
            .spawn(move || {
                let changes =
                    integrity::compare(&before, &integrity::again(&before, &root, &extra));
                if !changes.is_empty() {
                    sink.push(changes);
                }
            });
        if spawned.is_err() {
            // Fail closed: nothing was compared.
            self.unreported.push(vec![Change {
                path: PathBuf::from(".git"),
                kind: integrity::Kind::Unchecked,
                before: None,
                after: Some(b"could not take the after-snapshot of a dropped run".to_vec()),
                mode: (None, None),
            }]);
        }
    }
}

/// The private folders of a run. Whatever way the run ends they are removed:
/// by [`Cleanup::finish`] when it ended normally (the caller runs it off the
/// runtime), and by a detached thread when the guard is dropped (the run was
/// cancelled or failed to start), so no runtime thread waits on the removal.
struct Cleanup(Vec<Scratch>);

impl Cleanup {
    fn take(&mut self) -> Vec<Scratch> {
        std::mem::take(&mut self.0)
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        let folders = self.take();
        if folders.is_empty() {
            return;
        }
        // If no thread can start, the closure (and the folders) drop here:
        // the removal then runs inline rather than not at all.
        let _ = std::thread::Builder::new()
            .name("lbx-scratch-cleanup".to_owned())
            .spawn(move || drop(folders));
    }
}

/// A finished jailed run: how it went and which watched places in the root it
/// changed (X-d1 shows them with a diff and offers to put them back).
#[derive(Debug)]
pub struct Ran {
    pub done: Done,
    pub changes: Vec<Change>,
    /// What of the private folders could not be removed (their paths): say
    /// so, do not assume they are gone.
    pub leftovers: Vec<PathBuf>,
    /// What the helper said on its status channel when it could not apply the
    /// rules. The program cannot write there, so unlike its output this can
    /// be believed.
    pub not_enforced: Option<String>,
    /// Not every folder was searched for git dirs the run may have changed.
    pub partial: bool,
    /// A lock another program keeps was not waited for: a folder made for
    /// the run may stay.
    pub waited_out: bool,
}

/// The two settings every toolchain run gets, whatever the spec says: TCP
/// listening open (a dev server) and the core, file-size and CPU limits.
pub fn profile(spec: JailSpec) -> JailSpec {
    JailSpec {
        net_bind: NetBind::Open,
        rlimits: Rlimits::Toolchain,
        ..spec
    }
}

/// The switches by which husky, simple-git-hooks and cargo-husky install
/// nothing.
const HOOKS_OFF: [(&str, &str); 3] = [
    ("HUSKY", "0"),
    ("SKIP_INSTALL_SIMPLE_GIT_HOOKS", "1"),
    ("CARGO_HUSKY_DONT_INSTALL_HOOKS", "1"),
];

/// What a contained command can still reach on this system, if anything:
/// abstract sockets are closed by Landlock's scope, which starts at ABI 6.
pub fn abstract_note(support: JailSupport) -> Option<String> {
    match support {
        // Only Linux has them, and only there is the number Landlock's.
        JailSupport::Available { abi, .. } if cfg!(target_os = "linux") && abi < 6 => Some(
            "this kernel is older than 6.12: abstract sockets of this system (X11, which may let a command type into your windows, or an older D-Bus) stay reachable"
                .to_owned(),
        ),
        _ => None,
    }
}

/// Why a command cannot run contained.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Uncontained {
    /// The system does not allow it: the run keeps the protections it had
    /// without containment, and says so.
    Refused(String),
    /// Setting it up failed, for any other reason: nothing may run.
    Failed(String),
}

/// Why a command cannot run contained, or `None` when it can: the helper runs
/// `/bin/true` once with the rules, environment and folder the command would
/// get, and once more when it takes too long. A path of `spec.locked` that does
/// not exist yet is left out. Blocking: call it off the runtime.
pub fn containment(
    helper: &Path,
    spec: &JailSpec,
    env: &[(OsString, OsString)],
    cwd: &Path,
) -> Option<Uncontained> {
    containment_within(helper, spec, env, cwd, PROBE_LIMIT)
}

/// The longest one try of the probe of [`containment`] is waited for.
const PROBE_LIMIT: Duration = Duration::from_secs(10);

/// What one start of the helper told.
enum Probed {
    Contained,
    /// The word after the marker, and the reason.
    Said(&'static str, String),
    Silent(String),
    Slow,
}

fn containment_within(
    helper: &Path,
    spec: &JailSpec,
    env: &[(OsString, OsString)],
    cwd: &Path,
    limit: Duration,
) -> Option<Uncontained> {
    let mut spec = profile(spec.clone());
    spec.contain = true;
    spec.locked.retain(|path| path.exists());
    let told = |spec: &JailSpec, env: &[(OsString, OsString)], cwd: &Path| match probe(
        helper, spec, env, cwd, limit,
    ) {
        Probed::Slow => probe(helper, spec, env, cwd, limit),
        other => other,
    };
    let failed = |why: String| Some(Uncontained::Failed(why));
    match told(&spec, env, cwd) {
        Probed::Contained => None,
        Probed::Said(SYSTEM_WORD, why) => Some(Uncontained::Refused(why)),
        Probed::Said(BUSY_WORD, why) => failed(format!(
            "a limit of this system was reached; if it keeps happening, run it in a pane ({why})"
        )),
        // Ours, unless the system cannot even do the bare steps.
        Probed::Said(SETUP_WORD, why) => {
            let bare = JailSpec {
                rx: SYSTEM_RX
                    .into_iter()
                    .map(PathBuf::from)
                    .filter(|path| path.exists())
                    .collect(),
                contain: true,
                trial: true,
                ..JailSpec::default()
            };
            match told(&bare, &[], Path::new("/")) {
                Probed::Said(SYSTEM_WORD, _) => Some(Uncontained::Refused(why)),
                _ => failed(why),
            }
        }
        Probed::Said(_, why) | Probed::Silent(why) => failed(why),
        Probed::Slow => failed(format!(
            "checking it took too long (twice over {} s): a busy machine does that, try again",
            limit.as_secs()
        )),
    }
}

/// One start of the helper.
fn probe(
    helper: &Path,
    spec: &JailSpec,
    env: &[(OsString, OsString)],
    cwd: &Path,
    limit: Duration,
) -> Probed {
    let program = std::fs::canonicalize("/bin/true").unwrap_or_else(|_| "/bin/true".into());
    // Granted by name: where it resolves to is the system's choice, and a
    // probe that could not run it would refuse every command.
    let mut spec = spec.clone();
    if program.is_file() {
        spec.rx.push(program.clone());
    }
    let args = JailArgs {
        min_abi: None,
        // `/bin/true` may be one binary of many, which goes by its name.
        arg0: Some("true".into()),
        spec,
        program,
        argv: Vec::new(),
    };
    let failed = || Probed::Silent("the sandbox helper failed".to_owned());
    let run = std::process::Command::new(helper)
        .args(args.render())
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = run else {
        return failed();
    };
    let started = std::time::Instant::now();
    while matches!(child.try_wait(), Ok(None)) {
        if started.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Probed::Slow;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let Ok(done) = child.wait_with_output() else {
        return failed();
    };
    if done.status.success() {
        return Probed::Contained;
    }
    let text = String::from_utf8_lossy(&done.stderr);
    let Some(why) = text
        .lines()
        .find_map(|line| line.strip_prefix(NOT_ENFORCED_MARKER))
        .map(|why| why.trim_start_matches(':').trim())
    else {
        // No marker: what it did say names the fault best.
        return match text.lines().find(|line| !line.trim().is_empty()) {
            Some(line) => Probed::Silent(format!("the sandbox helper failed: {}", line.trim())),
            None => failed(),
        };
    };
    [SYSTEM_WORD, BUSY_WORD, SETUP_WORD]
        .into_iter()
        .find_map(|word| Some(Probed::Said(word, why.strip_prefix(word)?.to_owned())))
        .unwrap_or_else(|| Probed::Silent(why.to_owned()))
}

/// Runs `job` through the jail helper with a scrubbed environment. `read`
/// stands in for the parent's environment. The private folders are made
/// before the program starts and removed after it (or if the future is
/// dropped); the watched places of the root are read before and after.
pub async fn run_jailed(
    job: Job,
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
) -> io::Result<Ran> {
    run_jailed_live(job, read, None).await
}

/// Where the last lines of a running command are told. It must not block, and
/// answers whether it took them: what it did not take is offered again.
pub type LiveSink = dyn Fn(Vec<String>) -> bool + Send + Sync;

/// The shortest time between two tellings of a [`LiveSink`].
pub const LIVE_EVERY: Duration = Duration::from_millis(200);

/// [`run_jailed`], telling `live` the last lines while the program runs.
pub async fn run_jailed_live(
    job: Job,
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    live: Option<&LiveSink>,
) -> io::Result<Ran> {
    let mut job = job;
    // Lazarobox's folder has to exist to be locked. Where it cannot be made,
    // the command cannot make it either.
    // What is there already, a linked worktree's `.git` file included, stays
    // locked: only a place that cannot be made is left out.
    let mut reserved = Vec::new();
    let mut no_repository = false;
    let mut waited_out = false;
    let until = crate::runtime::tools::scratch::patience_ends();
    for name in [locked::LZR, ".git"] {
        let place = job.root.join(name);
        if job.spec.locked.contains(&place) {
            // It may wait for a lock: not on the async thread.
            let at = place.clone();
            let made = tokio::task::spawn_blocking(move || Reserved::new_by(&at, until))
                .await
                .map_err(io::Error::other)
                .and_then(|made| made);
            match made {
                // Held until the run ends.
                Ok(made) => {
                    no_repository |= name == ".git" && made.ours();
                    waited_out |= made.waited_out();
                    reserved.push(made);
                }
                Err(_) => job.spec.locked.retain(|path| *path != place),
            }
        }
    }
    let tmp = job.scratch.path().to_path_buf();
    let mut cleanup = Cleanup(vec![job.scratch]);
    let mut env = scrub(read, &job.root, &tmp);
    env.extend(job.build_env);
    // go would stop at an empty `.git` it cannot read a revision from. What
    // the user set stays.
    if no_repository {
        let set = env.iter().rev().find(|(name, _)| name == "GOFLAGS");
        let mut flags = set
            .map(|(_, value)| value.clone())
            .or_else(|| read("GOFLAGS"))
            .unwrap_or_default();
        if !flags.is_empty() {
            flags.push(" ");
        }
        flags.push("-buildvcs=false");
        env.push(("GOFLAGS".into(), flags));
    }
    // Hook installers would fail on the read-only `.git`, and cargo-husky
    // fails the whole build: each is told not to try.
    if !job.spec.locked.is_empty() {
        for (name, value) in HOOKS_OFF {
            env.push((name.into(), value.into()));
        }
    }
    // The user's git config is not granted, and git dies on one it cannot
    // read: a test that makes its own repository would fail.
    env.push(("GIT_CONFIG_GLOBAL".into(), "/dev/null".into()));
    // A shell command line may start any of the tools.
    if job.tool.is_none_or(|tool| tool == Program::Bun) {
        env.extend(crate::core::ai::toolchain::env::bun(&tmp));
    }
    // `go run` and `go test` execute what they build, and the private TMPDIR
    // never executes: they get a folder under the `rwx` root.
    let go = match job.tool {
        Some(tool) => tool == Program::Go,
        None => (job.argv.last())
            .is_some_and(|line| line.to_string_lossy().split_whitespace().any(|w| w == "go")),
    };
    if go {
        let gotmp = Scratch::unique(&job.root, ".lbx-gotmp")?;
        env.push((OsString::from("GOTMPDIR"), gotmp.path().into()));
        // Since Go 1.24 `go run` keeps the program in the build cache and runs
        // it from there, which the cache never allows. The linker's cache key
        // holds this variable's text, so a value of the run's own links again,
        // into GOTMPDIR, and the compiled packages are still reused. Any value
        // but "0" and "1" leaves the choice of linker as it is.
        // Only for `run`: `build` would write another binary each time and
        // `test` would not reuse what it linked. So a test that itself calls
        // `go run` twice on the same code still fails the second time.
        if job.argv.first().is_some_and(|verb| verb == "run") {
            env.push((OsString::from("GO_EXTLINK_ENABLED"), gotmp.path().into()));
        }
        cleanup.0.push(gotmp);
    }
    let args = JailArgs {
        min_abi: None,
        // The proxies (`cargo`, `go`) run under their own name, whatever they
        // canonicalize to.
        arg0: Some(OsString::from(job.tool.map_or("bash", Program::name))),
        spec: profile(job.spec),
        program: job.program,
        argv: job.argv,
    };
    let mut guard = AfterOnDrop::new(
        job.root.clone(),
        Vec::new(),
        watched_run(&job.root).await,
        job.unreported,
    );
    // The helper's own channel: the program is started with it closed.
    let (status, report) = io::pipe()?;
    // The helper stays until the program has ended: it holds the locks too,
    // for when lazarobox is killed. It closes them before the program starts,
    // which only a contained command's helper does.
    let mut keep = Vec::new();
    if args.spec.contain {
        for fd in reserved.iter().filter_map(Reserved::lock_fd) {
            keep.push(high(fd)?);
        }
    }
    let started = spawn_with(
        Run {
            program: job.helper,
            argv: args.render(),
            cwd: job.cwd,
            env,
            timeout: job.timeout,
        },
        Some(report),
        None,
        Some(job.dir.as_fd()),
        live,
        &keep,
    )
    .await;
    let done = match started {
        Ok(done) => done,
        Err(error) => {
            // The program may have run before the error: say what it changed.
            after_failure(guard).await;
            return Err(error);
        }
    };
    let not_enforced = said(status);
    let after = watched_run(&job.root).await;
    let partial = after.partial();
    let changes = integrity::compare(&guard.disarm(), &after);
    let folders = cleanup.take();
    let leftovers = tokio::task::spawn_blocking(move || {
        folders
            .into_iter()
            .flat_map(Scratch::finish)
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    Ok(Ran {
        done,
        changes,
        leftovers,
        not_enforced,
        partial,
        waited_out,
    })
}

/// Takes the "after" of a run that failed once it had started and hands the
/// changes to the sink before the error is returned. The drop of the guard
/// would do it on a detached thread, which the caller cannot wait for: it
/// drains the sink right after the error.
async fn after_failure(mut guard: AfterOnDrop) {
    let after = watched(&guard.root, &guard.extra).await;
    let changes = integrity::compare(&guard.disarm(), &after);
    if !changes.is_empty() {
        guard.unreported.push(changes);
    }
}

/// What the helper wrote on its status pipe, when it is the "not enforced"
/// line. Called after the run ended, so every writer is gone and the read ends
/// at once; it never waits.
fn said(reader: io::PipeReader) -> Option<String> {
    crate::runtime::proc::nonblocking(&reader);
    let mut text = Vec::new();
    // At most a line is read; an error or "would block" is "nothing said".
    let _ = reader.take(4096).read_to_end(&mut text);
    String::from_utf8_lossy(&text)
        .lines()
        .find(|line| line.starts_with(NOT_ENFORCED_MARKER))
        .map(str::to_owned)
}

/// [`integrity::snapshot_nested`] off the event loop.
async fn watched_run(root: &Path) -> integrity::Snapshot {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || integrity::snapshot_nested(&root))
        .await
        .unwrap_or_default()
}

/// [`integrity::snapshot_with_git_dirs`] off the event loop.
pub(crate) async fn watched(root: &Path, extra: &[PathBuf]) -> integrity::Snapshot {
    let (root, extra) = (root.to_path_buf(), extra.to_vec());
    tokio::task::spawn_blocking(move || integrity::snapshot_with_git_dirs(&root, &extra))
        .await
        .unwrap_or_default()
}

/// How a run went.
#[derive(Debug)]
pub struct Done {
    pub ended: Ended,
    pub capture: Capture,
    pub duration: Duration,
}

/// Bytes read from the pipe at a time.
const CHUNK: usize = 16 * 1024;

/// A copy of `fd`, on the same lock, out of the way of the descriptors a child
/// is handed by number.
fn high(fd: BorrowedFd<'_>) -> io::Result<OwnedFd> {
    let low = fd.try_clone_to_owned()?;
    if low.as_raw_fd() > STATUS_FD {
        return Ok(low);
    }
    // `low` still has the number, so the next copy gets a higher one.
    fd.try_clone_to_owned()
}

/// Starts `run`, reads its output until it ends and reaps it. Dropping the
/// future kills the whole process group.
pub async fn spawn_core(run: Run) -> io::Result<Done> {
    spawn_with(run, None, None, None, None, &[]).await
}

/// [`spawn_core`] for the network step of remote git (#973), which runs
/// outside the jail: the program leads a new SESSION (no controlling terminal,
/// so ssh and git cannot open `/dev/tty` and take the screen; the session
/// leader is also the group leader, so the group kill works) and no file it
/// writes may pass `fsize` bytes (a hostile pack cannot fill the disk).
/// SIGXFSZ is ignored, and programs started by this one inherit that: a write
/// past the cap fails with EFBIG and the program can say so. By the signal,
/// git's parent would only report that its `index-pack` failed.
pub async fn spawn_net(run: Run, fsize: u64, data: Option<u64>) -> io::Result<Done> {
    spawn_with(run, None, Some((fsize, data)), None, None, &[]).await
}

/// [`spawn_core`], handing the program `status` as descriptor [`STATUS_FD`]
/// (its number in [`STATUS_FD_VAR`]) for the jail helper to report on.
async fn spawn_with(
    run: Run,
    status: Option<io::PipeWriter>,
    caps: Option<(u64, Option<u64>)>,
    dir: Option<BorrowedFd<'_>>,
    live: Option<&LiveSink>,
    keep: &[OwnedFd],
) -> io::Result<Done> {
    let started = Instant::now();
    let (reader, writer) = io::pipe()?;
    let mut command = Command::new(&run.program);
    command
        .args(&run.argv)
        .env_clear()
        .envs(run.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .stdout(writer.try_clone()?)
        .stderr(writer)
        .kill_on_drop(true);
    // A held folder takes the place of `run.cwd`, before any descriptor is
    // moved by the steps below.
    match dir {
        Some(dir) => crate::runtime::proc::start_in(&mut command, dir.as_raw_fd()),
        None => {
            command.current_dir(&run.cwd);
        }
    }
    match caps {
        None => {
            command.process_group(0);
        }
        Some((fsize, data)) => new_session_with_cap(&mut command, fsize, data),
    }
    if let Some(status) = &status {
        command.env(STATUS_FD_VAR, STATUS_FD.to_string());
        crate::runtime::proc::hand_over(&mut command, status.as_raw_fd(), STATUS_FD);
    }
    for fd in keep {
        crate::runtime::proc::hand_over(&mut command, fd.as_raw_fd(), fd.as_raw_fd());
    }
    let mut child = spawn(&mut command).await?;
    // The command holds the write ends: until it is gone the pipe never ends.
    drop(command);
    drop(status);
    let pid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
    // Declared after `child`, so it drops first and kills the group.
    let Some(mut group) = pid.and_then(GroupKill::new) else {
        return Err(io::Error::other("could not own the process group"));
    };
    let pid = pid.expect("a group exists only for a known pid");
    let mut pipe = Receiver::from_file(File::from(OwnedFd::from(reader)))?;

    let mut capture = Capture::new();
    let mut buf = vec![0u8; CHUNK];
    let mut open = true;
    let exit = wait_exit_unreaped(pid);
    let deadline = tokio::time::sleep(run.timeout);
    tokio::pin!(exit, deadline);
    let mut timed_out = false;
    let mut tail = LiveTail::default();
    let mut told = None;
    // The first tick is at once: it says that the program started.
    let mut tick = tokio::time::interval(LIVE_EVERY);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            read = pipe.read(&mut buf), if open => match read {
                Ok(n) if n > 0 => {
                    capture.push(&buf[..n]);
                    if live.is_some() {
                        tail.push(&buf[..n]);
                    }
                }
                _ => open = false,
            },
            _ = tick.tick(), if live.is_some() => {
                let lines = Some(tail.lines());
                if lines != told && lines.clone().zip(live).is_some_and(|(l, say)| say(l)) {
                    told = lines;
                }
            }
            _ = &mut exit => break,
            _ = &mut deadline => {
                timed_out = true;
                break;
            }
        }
    }
    // The leader is still unreaped, so its group is still ours to kill: on a
    // timeout, and on a normal exit too, for what the leader left behind.
    let status = bounded(group.kill_and_reap(&mut child), REAP).await?;
    if open {
        drain(&mut pipe, &mut capture, &mut buf).await;
    }
    Ok(Done {
        ended: Ended {
            exit: status.code(),
            signal: status.signal(),
            timed_out,
            cancelled: false,
        },
        capture,
        duration: started.elapsed(),
    })
}

/// `setsid`, an `RLIMIT_FSIZE` of `limit` bytes with SIGXFSZ ignored and, on
/// Linux, an
/// `RLIMIT_DATA` of `data` bytes in the child, before exec. `RLIMIT_DATA`
/// counts the heap and private writable mappings and not the read-only
/// mappings of packs; macOS does not enforce it, so it is not set there.
fn new_session_with_cap(command: &mut Command, limit: u64, data: Option<u64>) {
    let cap = |bytes: u64| libc::rlimit {
        rlim_cur: bytes as libc::rlim_t,
        rlim_max: bytes as libc::rlim_t,
    };
    let (fsize, data) = (cap(limit), data.map(cap));
    // SAFETY: the closure only calls `setsid`, `signal` and `setrlimit`, which
    // are async-signal-safe, and reads plain data.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1
                || libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR
                || libc::setrlimit(libc::RLIMIT_FSIZE, &fsize) == -1
            {
                return Err(io::Error::last_os_error());
            }
            #[cfg(target_os = "linux")]
            if let Some(data) = &data
                && libc::setrlimit(libc::RLIMIT_DATA, data) == -1
            {
                return Err(io::Error::last_os_error());
            }
            #[cfg(not(target_os = "linux"))]
            let _ = &data;
            Ok(())
        });
    }
}

/// What [`spawn_capped`] read. `over` says stdout went past its cap: the group
/// was killed and `stdout` holds only the first `cap` bytes, which a caller
/// must not parse.
#[derive(Debug)]
pub struct Split {
    pub ended: Ended,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub over: bool,
}

/// The most stderr bytes [`spawn_capped`] keeps; the rest is read and dropped.
pub const STDERR_CAP: usize = 8 * 1024;

/// One pipe of [`spawn_capped`]: the first `cap` bytes read, and whether more
/// came.
struct Lane {
    kept: Vec<u8>,
    cap: usize,
    over: bool,
    open: bool,
    chunk: Vec<u8>,
}

impl Lane {
    fn new(cap: usize) -> Self {
        Self {
            kept: Vec::new(),
            cap,
            over: false,
            open: true,
            chunk: vec![0; CHUNK],
        }
    }

    fn feed(&mut self, read: io::Result<usize>) {
        match read {
            Ok(n) if n > 0 => {
                let room = self.cap - self.kept.len();
                self.kept.extend_from_slice(&self.chunk[..n.min(room)]);
                self.over |= n > room;
            }
            _ => self.open = false,
        }
    }
}

/// Reads both pipes until both end, or until stdout goes past its cap.
async fn pump(out: &mut Lane, out_pipe: &mut Receiver, err: &mut Lane, err_pipe: &mut Receiver) {
    while (out.open || err.open) && !out.over {
        tokio::select! {
            read = out_pipe.read(&mut out.chunk), if out.open => out.feed(read),
            read = err_pipe.read(&mut err.chunk), if err.open => err.feed(read),
        }
    }
}

/// Reads both pipes to their end, whether or not stdout already went over its
/// cap: [`pump`] stops at the cap, but the other pipe may not have been read
/// yet and what the program wrote last is still in it. The caller bounds it
/// with [`DRAIN`]; `Lane` keeps only the first `cap` bytes either way.
async fn drain_lanes(
    out: &mut Lane,
    out_pipe: &mut Receiver,
    err: &mut Lane,
    err_pipe: &mut Receiver,
) {
    while out.open || err.open {
        tokio::select! {
            read = out_pipe.read(&mut out.chunk), if out.open => out.feed(read),
            read = err_pipe.read(&mut err.chunk), if err.open => err.feed(read),
        }
    }
}

/// Starts `run` like [`spawn_core`], but with stdout and stderr on separate
/// pipes: stdout stops at `stdout_cap` (the group is killed, `over` is set),
/// stderr keeps its first [`STDERR_CAP`] bytes. Dropping the future kills the
/// whole process group.
pub async fn spawn_capped(run: Run, stdout_cap: usize) -> io::Result<Split> {
    capped(run, None, stdout_cap).await
}

/// [`spawn_capped`] with `stdin` fed to the program (a GitHub write, #543).
pub async fn spawn_capped_fed(run: Run, stdin: Vec<u8>, stdout_cap: usize) -> io::Result<Split> {
    capped(run, Some(stdin), stdout_cap).await
}

async fn capped(run: Run, stdin: Option<Vec<u8>>, stdout_cap: usize) -> io::Result<Split> {
    let ((out_r, out_w), (err_r, err_w)) = (io::pipe()?, io::pipe()?);
    let mut command = Command::new(&run.program);
    command
        .args(&run.argv)
        .current_dir(&run.cwd)
        .env_clear()
        .envs(run.env.iter().map(|(name, value)| (name, value)))
        .stdin(match &stdin {
            Some(_) => Stdio::piped(),
            None => Stdio::null(),
        })
        .stdout(out_w)
        .stderr(err_w)
        .kill_on_drop(true)
        .process_group(0);
    let mut child = spawn(&mut command).await?;
    // The command holds the write ends: until it is gone the pipes never end.
    drop(command);
    if let (Some(text), Some(pipe)) = (stdin, child.stdin.take()) {
        feed(text, pipe);
    }
    let pid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
    let Some(mut group) = pid.and_then(GroupKill::new) else {
        return Err(io::Error::other("could not own the process group"));
    };
    let pid = pid.expect("a group exists only for a known pid");
    let receiver = |fd: io::PipeReader| Receiver::from_file(File::from(OwnedFd::from(fd)));
    let (mut out_pipe, mut err_pipe) = (receiver(out_r)?, receiver(err_r)?);
    let (mut out, mut err) = (Lane::new(stdout_cap), Lane::new(STDERR_CAP));
    let exit = wait_exit_unreaped(pid);
    let deadline = tokio::time::sleep(run.timeout);
    tokio::pin!(exit, deadline);
    let mut timed_out = false;
    tokio::select! {
        () = pump(&mut out, &mut out_pipe, &mut err, &mut err_pipe) => {}
        _ = &mut exit => {}
        _ = &mut deadline => timed_out = true,
    }
    let status = bounded(group.kill_and_reap(&mut child), REAP).await?;
    // What was written last is still in the pipes. Both are read to their
    // end, kept to their caps, for at most DRAIN: a writer that escaped the
    // group and holds a pipe open is not read on.
    let rest = drain_lanes(&mut out, &mut out_pipe, &mut err, &mut err_pipe);
    let _ = tokio::time::timeout(DRAIN, rest).await;
    Ok(Split {
        ended: Ended {
            exit: status.code(),
            signal: status.signal(),
            timed_out,
            cancelled: false,
        },
        stdout: out.kept,
        stderr: err.kept,
        over: out.over,
    })
}

/// Writes `text` to a program's stdin in its own task: a program that reads
/// late must not hold the reads of its output. The write ends with the
/// program (a broken pipe) or when it is done.
fn feed(text: Vec<u8>, mut pipe: tokio::process::ChildStdin) {
    tokio::spawn(async move {
        let _ = tokio::io::copy(&mut text.as_slice(), &mut pipe).await;
    });
}

/// What [`spawn_streaming`] saw: how the program ended, its first
/// [`STDERR_CAP`] bytes of stderr, and whether stdout went past the cap.
#[derive(Debug)]
pub struct Streamed {
    pub ended: Ended,
    pub stderr: Vec<u8>,
    pub over: bool,
}

/// The bytes of stdout handed to a sink, up to a cap.
struct Capped<F> {
    sink: F,
    left: u64,
    over: bool,
}

impl<F: FnMut(&[u8]) -> io::Result<()>> Capped<F> {
    /// Hands the sink what fits under the cap; the rest sets `over`.
    fn push(&mut self, chunk: &[u8]) -> io::Result<()> {
        let take = usize::try_from(self.left).map_or(chunk.len(), |left| left.min(chunk.len()));
        if take > 0 {
            (self.sink)(&chunk[..take])?;
            self.left -= take as u64;
        }
        self.over |= take < chunk.len();
        Ok(())
    }
}

/// Starts `run` for the jailed export of remote git (#973): `stdin` is fed to
/// the program, its stdout goes to `sink` in chunks (at most `cap` bytes in
/// all: past that the group is killed and `over` is set), and its stderr is
/// kept apart (its first [`STDERR_CAP`] bytes). A sink error kills the group
/// and is returned. Dropping the future kills the whole process group.
pub async fn spawn_streaming(
    run: Run,
    stdin: Vec<u8>,
    cap: u64,
    sink: impl FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<Streamed> {
    let ((out_r, out_w), (err_r, err_w)) = (io::pipe()?, io::pipe()?);
    let mut command = Command::new(&run.program);
    command
        .args(&run.argv)
        .current_dir(&run.cwd)
        .env_clear()
        .envs(run.env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(out_w)
        .stderr(err_w)
        .kill_on_drop(true)
        .process_group(0);
    let mut child = spawn(&mut command).await?;
    // The command holds the write ends: until it is gone the pipes never end.
    drop(command);
    if let Some(pipe) = child.stdin.take() {
        feed(stdin, pipe);
    }
    let pid = child.id().and_then(|id| libc::pid_t::try_from(id).ok());
    let Some(mut group) = pid.and_then(GroupKill::new) else {
        return Err(io::Error::other("could not own the process group"));
    };
    let pid = pid.expect("a group exists only for a known pid");
    let receiver = |fd: io::PipeReader| Receiver::from_file(File::from(OwnedFd::from(fd)));
    let (mut out_pipe, mut err_pipe) = (receiver(out_r)?, receiver(err_r)?);
    let mut out = Capped {
        sink,
        left: cap,
        over: false,
    };
    let (mut err, mut chunk, mut out_open) = (Lane::new(STDERR_CAP), vec![0u8; CHUNK], true);
    let exit = wait_exit_unreaped(pid);
    let deadline = tokio::time::sleep(run.timeout);
    tokio::pin!(exit, deadline);
    let mut timed_out = false;
    while (out_open || err.open) && !out.over {
        tokio::select! {
            read = out_pipe.read(&mut chunk), if out_open => match read {
                Ok(n) if n > 0 => out.push(&chunk[..n])?,
                _ => out_open = false,
            },
            read = err_pipe.read(&mut err.chunk), if err.open => err.feed(read),
            _ = &mut exit => break,
            _ = &mut deadline => {
                timed_out = true;
                break;
            }
        }
    }
    let status = bounded(group.kill_and_reap(&mut child), REAP).await?;
    // What was written last is still in the pipes: read it, for at most DRAIN.
    let rest = async {
        while (out_open && !out.over) || err.open {
            tokio::select! {
                read = out_pipe.read(&mut chunk), if out_open && !out.over => match read {
                    Ok(n) if n > 0 => out.push(&chunk[..n])?,
                    _ => out_open = false,
                },
                read = err_pipe.read(&mut err.chunk), if err.open => err.feed(read),
            }
        }
        io::Result::Ok(())
    };
    if let Ok(done) = tokio::time::timeout(DRAIN, rest).await {
        done?;
    }
    Ok(Streamed {
        ended: Ended {
            exit: status.code(),
            signal: status.signal(),
            timed_out,
            cancelled: false,
        },
        stderr: err.kept,
        over: out.over,
    })
}

/// How long the final kill-and-reap may take. After SIGKILL it is immediate;
/// a process stuck in the kernel is not, and must not hold the caller.
const REAP: Duration = Duration::from_secs(5);

/// `wait`, or an error when it takes more than `limit`.
async fn bounded<T>(wait: impl Future<Output = io::Result<T>>, limit: Duration) -> io::Result<T> {
    match tokio::time::timeout(limit, wait).await {
        Ok(done) => done,
        Err(_) => Err(io::Error::other(
            "the program did not end after it was killed",
        )),
    }
}

/// How long the pipe is read after the group is killed. What the program wrote
/// last is still in the pipe; a grandchild that left the group and kept the
/// write end open must not hold the run (a documented limit).
const DRAIN: Duration = Duration::from_millis(500);

/// Reads what is left in the pipe, up to its end or [`DRAIN`].
async fn drain(pipe: &mut Receiver, capture: &mut Capture, buf: &mut [u8]) {
    let rest = async {
        loop {
            match pipe.read(buf).await {
                Ok(n) if n > 0 => capture.push(&buf[..n]),
                _ => break,
            }
        }
    };
    let _ = tokio::time::timeout(DRAIN, rest).await;
}

/// A binary that was written a moment ago fails with ETXTBSY while another
/// fork still holds its write handle: that one error is retried briefly.
async fn spawn(command: &mut Command) -> io::Result<tokio::process::Child> {
    let mut attempt = 0;
    loop {
        match command.spawn() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempt < 4 => {
                attempt += 1;
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            other => return other,
        }
    }
}

#[cfg(test)]
mod tests;
