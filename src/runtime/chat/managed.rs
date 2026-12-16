//! A llama-server that lazarobox starts itself (`[ai.servers.llamacpp]` with
//! `managed = true`).
//!
//! Trust model:
//!
//! - Nothing starts on config load or on detection. Only a chat turn whose
//!   engine is llamacpp, or a menu save that turns it on, starts it, at most
//!   one at a time. A turn on an unmanaged llamacpp (installed, stopped) whose
//!   selected model names exactly one local GGUF (its full path, or its file
//!   stem; a split model by its first part) turns it on as a menu pick would:
//!   `managed = true` and the model path are saved, the status line says
//!   `starting llama-server with <file>…`, and the message goes once it is
//!   ready. A summary you ask for (`Prefix s`) and a model you pick for a failed
//!   worker do the same before they go out; the orchestrator does it only for
//!   a llamacpp coordinator. Automatic compaction and the idle digest never
//!   start it. Several matches, or none, start nothing: the chat says to pick
//!   a model in the menu, or how to start it by hand.
//! - The program is `llama-server`, looked up in the login `PATH` lazarobox
//!   gives its tools (absolute entries only, never the current folder) and run
//!   by that absolute path with that `PATH`, one argv element per argument:
//!   `--host 127.0.0.1 --port <port> -m <model>`, then `--fit-ctx 16384` when
//!   the `args` and the environment size no window (`-c`, `--fit-ctx`,
//!   `--fit`) and this llama-server lists the flag in `--help`, then the extra
//!   `args` of the config. Without it, `--fit` may shrink an unset window
//!   (4096 on one server), which a tool turn overflows. No shell parses the model path or the
//!   arguments.
//! - One server per model, each on its own port: the configured port and the
//!   seven after it are looked at in order. A ready llama-server there that
//!   serves the same model file (its `/props` `model_path`), behind a socket
//!   of this same user, is used as it is: another lazarobox's, or one the user
//!   started. It is never ours to stop; when it goes away the next turn starts
//!   ours. Anything else that answers (another model, a server still loading,
//!   another program, a socket of another user) is left alone, and ours starts
//!   on the first silent port. With none silent, the turn fails and nothing
//!   starts.
//! - Ours, used by another lazarobox, is still ours to stop. The idle stop
//!   waits while it answers a request that is none of our turns (`/slots`),
//!   and the quit prompt names it then: quitting cuts that reply.
//! - Before a start, after the program is found, the model file must exist;
//!   it is checked on every start, never at load.
//! - It runs in its own process group, so stopping it takes its children too.
//!   Quitting lazarobox stops it ([`Managed::shutdown`]); dropping it kills the
//!   group as a backstop, so a cancelled start leaves nothing running.
//! - On Linux the kernel kills it when lazarobox dies without quitting (a
//!   crash, SIGKILL): it is started with a parent-death signal. That signal
//!   follows the thread that started it, which is a runtime worker that lives
//!   as long as lazarobox. macOS has no such signal; there, and as a second
//!   line on Linux, the watcher stops its group (see `runtime::watch`).
//! - Its output goes to a log file in lazarobox's state folder, emptied on
//!   each start and never followed through a symlink. A failed start shows its
//!   last line, sanitized.

use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures::future::BoxFuture;
use tokio::{process::Command, sync::Mutex, time::sleep};

use crate::{
    core::ai::window::{MANAGED_MIN_WINDOW, sets_window},
    runtime::{
        ai_detect::{VERSION_TIMEOUT, find_on_path, http_get, run_capped, stderr_note},
        proc::GroupKill,
    },
};

/// Most bytes of `llama-server --help` read (it prints about 60 KB).
const HELP_CAP: usize = 512 * 1024;

/// How long a start waits for the model to load and the server to answer.
const START_WAIT: Duration = Duration::from_secs(90);
/// How often a start asks whether the server answers.
const START_POLL: Duration = Duration::from_millis(250);
/// How long stopping the server may take.
const SHUTDOWN: Duration = Duration::from_secs(3);
/// How much of the log's end is read for the failure line.
const TAIL: usize = 4096;

/// Why a turn that still holds a replaced server does not start it.
pub const REPLACED: &str = "llama-server was switched to another model; send again";

/// How many ports, from the configured one, a server may run on.
const PORTS: u16 = 8;

/// What answers on a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Seen {
    /// Nothing.
    Silent,
    /// Something that is not ready: a server still loading, another program.
    Busy,
    /// A ready server (`GET /v1/models` is 200), with the model file it serves
    /// when it is a llama-server of this user that says so.
    Ready(Option<PathBuf>),
}

/// What answers on a port. A seam so the start logic is tested without a real
/// server.
pub type Probe = Arc<dyn Fn(u16) -> BoxFuture<'static, Seen> + Send + Sync>;

/// The real probe: the detection's loopback GET, then `/props` for the model
/// of a server whose socket is this user's.
pub fn models_probe() -> Probe {
    Arc::new(|port| {
        Box::pin(async move {
            match http_get(port, "/v1/models").await {
                None => Seen::Silent,
                Some((200, _)) => {
                    let ours = tokio::task::spawn_blocking(move || owner::is_ours(port))
                        .await
                        .unwrap_or(false);
                    let model = match http_get(port, "/props").await {
                        Some((200, body)) if ours => served_model(&body),
                        _ => None,
                    };
                    Seen::Ready(model)
                }
                Some(_) => Seen::Busy,
            }
        })
    })
}

/// How many requests a llama-server answers now, `None` when it does not
/// say. A seam so the checks are tested without a real server.
pub type Slots = Arc<dyn Fn(u16) -> BoxFuture<'static, Option<usize>> + Send + Sync>;

/// The real one: the slots of `GET /slots` that are processing.
pub fn slots_probe() -> Slots {
    Arc::new(|port| {
        Box::pin(async move {
            match http_get(port, "/slots").await {
                Some((200, body)) => processing(&body),
                _ => None,
            }
        })
    })
}

/// How many slots of a `/slots` answer are processing.
fn processing(body: &[u8]) -> Option<usize> {
    let slots: Vec<serde_json::Value> = serde_json::from_slice(body).ok()?;
    let busy = |slot: &&serde_json::Value| slot.get("is_processing") == Some(&true.into());
    Some(slots.iter().filter(busy).count())
}

/// The model file a llama-server's `/props` names (`model_path`).
fn served_model(body: &[u8]) -> Option<PathBuf> {
    let props: serde_json::Value = serde_json::from_slice(body).ok()?;
    Some(PathBuf::from(props.get("model_path")?.as_str()?))
}

/// Whether `a` and `b` name the same model file: the same file once links are
/// followed, or the same path when either cannot be read.
fn same_model(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// The OS side of a started server. `group` is declared before `child` so it
/// drops first: a dropped server still kills the whole group while the leader
/// has not been reaped, and `kill_on_drop` covers a refused group.
struct Process {
    group: Option<GroupKill>,
    child: tokio::process::Child,
}

impl Process {
    /// Whether the server has ended. When it has, it is reaped (its pid is
    /// never signalled again), after SIGKILL to what it left in its group.
    fn ended(&mut self) -> bool {
        match self.group.as_mut() {
            Some(group) => group.reap_if_exited(&mut self.child).is_some(),
            None => !matches!(self.child.try_wait(), Ok(None)),
        }
    }
}

pub struct Managed {
    program: OsString,
    path: OsString,
    model: PathBuf,
    /// The first port it may run on.
    base: u16,
    /// The port it runs on, or that the server it uses runs on; `base` until
    /// it is known.
    port: AtomicU16,
    /// Extra arguments, after the ones lazarobox sets.
    args: Vec<String>,
    log: Option<PathBuf>,
    probe: Probe,
    slots: Slots,
    wait: Duration,
    running: Mutex<Option<Process>>,
    /// Replaced by another model: it never starts again.
    retired: AtomicBool,
    /// Turns that hold a [`Lease`]: while any does, it is never idle.
    busy: AtomicUsize,
    /// When a turn last started or ended, or the server last started.
    last_used: std::sync::Mutex<Instant>,
}

/// A turn's hold on the server: counted as in use until it is dropped, when
/// the idle time starts again.
pub struct Lease(Arc<Managed>);

impl Lease {
    /// The port of the server the turn talks to.
    pub fn port(&self) -> u16 {
        self.0.port()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        // The clock resets first, so an idle check never sees the turn
        // over with its old last use.
        self.0.touch();
        self.0.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Managed {
    /// The server lazarobox starts with `model` on `port` or one of the seven
    /// after it, writing to `log`, found on `path`.
    pub fn new(path: OsString, model: PathBuf, port: u16, log: Option<PathBuf>) -> Self {
        Self::with(
            OsString::from("llama-server"),
            path,
            model,
            port,
            log,
            models_probe(),
            START_WAIT,
        )
    }

    /// The same server, started with `args` after the arguments lazarobox
    /// sets (`[ai.servers.llamacpp] args`).
    pub fn with_args(mut self, args: Vec<String>) -> Self {
        self.args = args;
        self
    }

    /// The same server, asking `slots` how many requests it answers.
    #[cfg(test)]
    pub(crate) fn with_slots(mut self, slots: Slots) -> Self {
        self.slots = slots;
        self
    }

    /// Whether the server we started answers a request that is none of our
    /// turns: another lazarobox uses it, and stopping it now cuts that reply.
    pub async fn answering_others(&self) -> bool {
        if self.running.lock().await.is_none() {
            return false;
        }
        let answering = (self.slots)(self.port()).await.unwrap_or(0);
        answering > self.busy.load(Ordering::SeqCst)
    }

    /// [`Managed::new`] with the program, the probe and the start wait given.
    pub(crate) fn with(
        program: OsString,
        path: OsString,
        model: PathBuf,
        port: u16,
        log: Option<PathBuf>,
        probe: Probe,
        wait: Duration,
    ) -> Self {
        Self {
            program,
            path,
            model,
            base: port,
            port: AtomicU16::new(port),
            args: Vec::new(),
            log,
            probe,
            slots: slots_probe(),
            wait,
            running: Mutex::new(None),
            retired: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
            last_used: std::sync::Mutex::new(Instant::now()),
        }
    }

    /// The port it runs on, or that the server it uses runs on: known once
    /// [`Managed::ensure`] is Ok.
    pub fn port(&self) -> u16 {
        self.port.load(Ordering::SeqCst)
    }

    /// [`Managed::ensure`] for a turn: the server counts as in use from now
    /// until the lease is dropped, so the idle stop never cuts the turn.
    pub async fn lease(self: &Arc<Self>) -> Result<Lease, String> {
        // Counted before the start: an idle check that runs meanwhile waits
        // for the lock and then sees the turn.
        self.busy.fetch_add(1, Ordering::SeqCst);
        let lease = Lease(Arc::clone(self));
        self.touch();
        self.ensure().await?;
        Ok(lease)
    }

    /// Stops the server when no turn holds it, none used it for `idle` up to
    /// `now` and it answers no other lazarobox; the next turn starts it
    /// again. `true` when it stopped one.
    pub async fn stop_if_idle(&self, idle: Duration, now: Instant) -> bool {
        // Held while it stops: a turn waiting to start never meets the old
        // server still answering on the port.
        let mut running = self.running.lock().await;
        if self.busy.load(Ordering::SeqCst) > 0 {
            return false;
        }
        let last = *self
            .last_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if now.saturating_duration_since(last) < idle || running.is_none() {
            return false;
        }
        // Another lazarobox that uses it is being answered: never cut it, and
        // count the idle time from now.
        if (self.slots)(self.port()).await.unwrap_or(0) > 0 {
            self.touch();
            return false;
        }
        let Some(process) = running.take() else {
            return false;
        };
        stop(process).await;
        true
    }

    fn touch(&self) {
        *self
            .last_used
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    /// Ok once the server we started answers, or a server of this user with
    /// the same model does; ours is started first when there is neither. The
    /// error is the one reason, already safe to show.
    pub async fn ensure(&self) -> Result<(), String> {
        let mut running = self.running.lock().await;
        // Read under the lock: `retire` sets it before taking the lock, so a
        // start that got the lock first is the one it stops.
        if self.retired.load(Ordering::SeqCst) {
            return Err(REPLACED.to_owned());
        }
        if let Some(process) = running.as_mut() {
            // Ours and still running.
            if !process.ended() {
                return Ok(());
            }
            *running = None;
        }
        let mut free = None;
        for port in self.ports() {
            match (self.probe)(port).await {
                Seen::Ready(Some(model)) if same_model(&model, &self.model) => {
                    self.port.store(port, Ordering::SeqCst);
                    return Ok(());
                }
                Seen::Silent if free.is_none() => free = Some(port),
                _ => {}
            }
        }
        let Some(port) = free else {
            let last = self.ports().last().unwrap_or(self.base);
            return Err(format!(
                "llama-server not started: no free port on 127.0.0.1 from {} to {last}",
                self.base
            ));
        };
        self.port.store(port, Ordering::SeqCst);
        // Held here until it answers: a cancelled turn drops it, which kills it.
        let fit = self.asks_for_window().await;
        let mut process = self.spawn(port, fit)?;
        let deadline = Instant::now() + self.wait;
        loop {
            sleep(START_POLL).await;
            if process.ended() {
                // Another lazarobox started the same model on this port first.
                if let Seen::Ready(Some(model)) = (self.probe)(port).await
                    && same_model(&model, &self.model)
                {
                    return Ok(());
                }
                return Err(self.failure("llama-server stopped"));
            }
            if let Seen::Ready(_) = (self.probe)(port).await {
                *running = Some(process);
                // The idle time counts from the start, also one the menu made.
                self.touch();
                return Ok(());
            }
            if Instant::now() >= deadline {
                stop(process).await;
                return Err(self.failure(&format!(
                    "llama-server did not answer within {} s",
                    self.wait.as_secs()
                )));
            }
        }
    }

    /// The ports it may run on, in order.
    fn ports(&self) -> impl Iterator<Item = u16> + use<> {
        let base = self.base;
        (0..PORTS).filter_map(move |step| base.checked_add(step))
    }

    /// Whether to add `--fit-ctx`: the user sized no window and this
    /// llama-server lists the flag in its `--help`, so an older one never
    /// refuses to start over it. Any doubt is `false`: today's command line.
    async fn asks_for_window(&self) -> bool {
        let env = |name: &str| std::env::var_os(name).is_some();
        if sets_window(&self.args, env) {
            return false;
        }
        let Some(program) = (self.program.to_str()).and_then(|name| find_on_path(name, &self.path))
        else {
            return false;
        };
        let help = run_capped(
            || {
                let mut command = Command::new(&program);
                command
                    .arg("--help")
                    .env("PATH", &self.path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .kill_on_drop(true)
                    .process_group(0);
                command
            },
            VERSION_TIMEOUT,
            HELP_CAP,
        )
        .await;
        help.is_some_and(|text| String::from_utf8_lossy(&text).contains("--fit-ctx"))
    }

    fn spawn(&self, port: u16, fit: bool) -> Result<Process, String> {
        const MISSING: &str = "could not start llama-server: is it on the PATH?";
        let program = self
            .program
            .to_str()
            .and_then(|name| find_on_path(name, &self.path))
            .ok_or_else(|| MISSING.to_owned())?;
        // Checked on every start, never at load: a drive mounted later makes
        // the next turn work.
        if !self.model.is_file() {
            return Err(format!(
                "llama-server not started: model file not found: {}",
                self.model.display()
            ));
        }
        let (stdout, stderr) = match self.log.as_deref().map(open_log) {
            Some(Ok(file)) => match file.try_clone() {
                Ok(copy) => (Stdio::from(file), Stdio::from(copy)),
                Err(_) => (Stdio::null(), Stdio::null()),
            },
            _ => (Stdio::null(), Stdio::null()),
        };
        let mut command = Command::new(program);
        command
            .env("PATH", &self.path)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg(port.to_string())
            .arg("-m")
            .arg(&self.model);
        if fit {
            command.arg("--fit-ctx").arg(MANAGED_MIN_WINDOW.to_string());
        }
        command
            .args(&self.args)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .kill_on_drop(true)
            .process_group(0);
        #[cfg(target_os = "linux")]
        {
            let parent = std::process::id() as libc::pid_t;
            // SAFETY: the closure runs in the child between fork and exec and
            // only makes async-signal-safe calls (prctl, getppid).
            unsafe {
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) == -1 {
                        return Err(io::Error::last_os_error());
                    }
                    // We died before the signal was set: it will never come.
                    if libc::getppid() != parent {
                        // A raw error: allocating here is not safe.
                        return Err(io::Error::from_raw_os_error(libc::ESRCH));
                    }
                    Ok(())
                });
            }
        }
        let child = command.spawn().map_err(|_| MISSING.to_owned())?;
        let group = child
            .id()
            .and_then(|pid| GroupKill::new(pid.try_into().ok()?));
        Ok(Process { group, child })
    }

    /// `what`, with the last line of the log when it has one.
    fn failure(&self, what: &str) -> String {
        match self
            .log
            .as_deref()
            .and_then(log_tail)
            .and_then(|t| stderr_note(&t))
        {
            Some(line) => format!("{what}: {line}"),
            None => what.to_owned(),
        }
    }

    /// Stops it for good, once another model replaced it.
    pub async fn retire(&self) {
        self.retired.store(true, Ordering::SeqCst);
        self.shutdown().await;
    }

    /// Stops the server we started, whole group, in at most 3 s.
    pub async fn shutdown(&self) {
        if let Some(process) = self.running.lock().await.take() {
            stop(process).await;
        }
    }

    /// The pid of the running server, for tests.
    #[cfg(test)]
    pub(crate) async fn pid(&self) -> Option<u32> {
        self.running.lock().await.as_ref()?.child.id()
    }
}

/// Kills the group and reaps the leader; on a timeout the armed guard kills
/// again as it drops.
async fn stop(mut process: Process) {
    let Process { group, child } = &mut process;
    let kill = async {
        match group {
            Some(group) => {
                let _ = group.kill_and_reap(child).await;
            }
            None => {
                let _ = child.kill().await;
            }
        }
    };
    let _ = tokio::time::timeout(SHUTDOWN, kill).await;
}

/// The log, emptied, private to the user and never through a symlink. `mode`
/// only applies to a new file, so one left by an earlier start is made private
/// through its open handle.
fn open_log(path: &Path) -> io::Result<fs::File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// The end of the log, read without following a symlink.
fn log_tail(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    Some(bytes[bytes.len().saturating_sub(TAIL)..].to_vec())
}

mod owner;
#[cfg(test)]
mod tests;
