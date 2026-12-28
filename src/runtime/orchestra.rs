//! The run manager: the runtime side of the orchestrator (D1). It holds the
//! run of each orchestrating pane, starts its workers as single engine turns
//! and answers the orchestrator's calls through the handle
//! [`RunManager::start`] returns.
//!
//! A worker turn is a chat turn apart from its prompt and folder: the chat's
//! [`Runner`] (adapter flags, jail, environment scrub, timeouts), a fresh
//! [`Pipe`] (sanitizer, answer cap, error texts), the system prompt of its
//! kind and a tool session keyed by worker that offers its toolset only (D7).
//! Its tool rows and asks go to the orchestrator turn's channel and approver
//! (D4). Nothing falls back to another engine: an unavailable one refuses the
//! worker, which halts the run (D5, D9).
//!
//! What the app hears goes on its own channel, `(PaneId, OrchestraEvent)`,
//! because a worker can outlive a turn. The log carries ids, kinds, statuses
//! and error classes, never a prompt, an answer, an error text or a path.

use std::{
    collections::{HashMap, HashSet},
    fmt,
    io::Read,
    panic::AssertUnwindSafe,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures::{
    FutureExt,
    future::{BoxFuture, join_all},
};
use tokio::{
    sync::{Notify, mpsc},
    task::JoinHandle,
    time::Instant,
};

use super::{
    chat::{self, Pipe, Runner, TURN_CHANNEL},
    mcp::{Dispatch, Hub, Outcome, external::Slot},
    prompts::load_prompt,
    tools::{
        Answered, Approver, Judges, Late, OrchHandle, Orchestra, Pending, ToolHost, TurnScope,
        WorkerScope, fs::load_roots, pending,
    },
};
use crate::core::ai::chat::prompts::{read_only_worker_system, worker_git_note, worker_system};
use crate::core::ai::guard::{self, Ingress, SessionGuard};
use crate::core::ai::sanitize::{clean, redact_tokens};
use crate::core::{
    ai::{
        chat::{
            GH_FAILED_NOTICE, INTERRUPTED,
            adapters::{Adapter, adapter_for, is_cli_engine},
            approval::{ApprovalAsk, worker_label},
            engine::Usage,
            engine::{
                Answer, CallId, ChatError, ChatMessage, ChatRequest, MCP_VERIFIED, Role,
                StreamEvent, Tools, locality, tools_for,
            },
            guidance::guidance,
            jail_error,
            stream::ERROR_CAP,
            usage::{SideRun, TurnUsage},
        },
        config::{Profile, Task},
        jail,
        orchestra::{
            RunId, WorkerId, WorkerKey,
            brief::Brief,
            changes::Change,
            commands::Ran,
            errors::classify,
            event::{Degrade, shared_engine_notice},
            feature::FeatureError,
            judge::JudgeLevel,
            ledger::{FinishError, Handoff, HandoffError, Judgement, Unit},
            limit::Count,
            review::Assessment,
            rounds::ROUNDS,
            run::{
                CancelOutcome, CollectError, NextTurn, NotHalted, Refusal, Roster, Run, RunLimits,
                RunState, StepDone, TurnEnd, UserChoice, WorkerEvent,
            },
            scope::{Dropped, ReadScope},
            steps::{Gate, Mark, READ_ONLY, Step, StepError, WRITE_OFF, WRITE_OFF_CORRECTION},
            tools::OrchCall,
            worker::{ErrorClass, WorkerSpec, WorkerStatus},
        },
        tools::{
            label,
            paths::SecretRoots,
            registry::{Family, FamilySet},
            stage::StageKey,
            wiring::{McpWire, Secret},
        },
    },
    layout::PaneId,
};

pub use crate::core::ai::orchestra::event::{Continuation, OrchestraEvent, TraceItem, WorkerRow};

mod norms;
mod review;

pub use review::Reviewed;

#[cfg(test)]
tokio::task_local! {
    /// The dispatch of a server engine's worker turn, for the fake engine of
    /// the tests: the adapters read their own, which is private to `chat`.
    static TEST_DISPATCH: Arc<dyn Dispatch>;
}

/// Says what is staged after a correction, in a test.
#[cfg(test)]
type Restage = fn(&[Change]) -> Option<Vec<Change>>;

/// Said when an ask found no orchestrator turn open to hear it.
const DENIED_IN_GAP: &str = "a tool approval was refused between two orchestrator turns; \
     the worker can ask again";
/// Said when the orchestrator moved to a new turn while the ask was sent.
const DENIED_ON_MOVE: &str = "a tool approval was refused when the orchestrator moved on; \
     the worker can ask again";

/// What a call of a run that ended, or was replaced, answers.
const ENDED: &str = "run ended";
/// The summary of a run the user finished from the held close, when the
/// orchestrator never wrote one.
const NO_SUMMARY: &str = "finished by the user; the orchestrator wrote no summary";

/// What opens a continuation turn's message; the ledger follows, wrapped.
const CONTINUE_HEAD: &str = "Your previous turn ended while the run is still open. Below is the run ledger: \
     the goal and one row per worker. Collect finished workers, write a `handoff` for each, \
     and call `finish` when the goal is met.";

/// Opens the re-ask continuation, which is a user message: it says the text
/// is the app's, so a model does not read it as the user's request.
const REASK_MARKER: &str = "[lazarobox instruction, not from the user]";

/// Follows the re-ask text and points to where the user's request is.
const REASK_GOAL_LINE: &str = "The user's request is the Goal inside the data block below. \
     Do not answer this instruction; call the tool.";

/// Where a worker's tool rows and asks go. A worker outlives the orchestrator
/// turn that spawned it (S4 continuations), so its channel and approver are
/// looked up when it acts, not captured at spawn. They change together, under
/// one lock.
struct Route {
    key: WorkerKey,
    trace: Tracer,
    /// The worker's own count of asks that wait for the user, whatever turn
    /// it has outlived: its turn's timers and its deadline pause on it (D5).
    /// Its own, never the turn's: a sibling's ask must not stop its clock.
    own: Pending,
    state: Mutex<Current>,
}

struct Current {
    events: mpsc::Sender<StreamEvent>,
    approver: Arc<dyn Approver>,
    /// Counts the retargets, so a failed send can tell whether the route moved.
    generation: u64,
    /// The last gap a denied ask was said for.
    said: Option<u64>,
}

impl Route {
    fn new(
        key: WorkerKey,
        trace: Tracer,
        events: mpsc::Sender<StreamEvent>,
        approver: Arc<dyn Approver>,
    ) -> Arc<Self> {
        Arc::new(Self {
            key,
            trace,
            own: Pending::new(),
            state: Mutex::new(Current {
                events,
                approver,
                generation: 0,
                said: None,
            }),
        })
    }

    /// Points the worker at a new turn. Its asks in flight under the old turn
    /// are denied first (the worker may ask again): their wait sits under a
    /// turn the new prompt would not name. Then the new turn's approver of
    /// this worker takes over, a new attempt of its session.
    fn retarget(&self, events: mpsc::Sender<StreamEvent>, turn: &Arc<dyn Approver>) {
        let mut state = lock(&self.state);
        state.approver.end_worker(self.key);
        state.approver = turn.for_worker(self.key).unwrap_or_else(|| turn.clone());
        state.events = events;
        state.generation += 1;
    }

    /// A channel for the worker's scope whose events reach the current turn's.
    /// It lives as long as the worker's session: a failed send never stops it.
    fn forward(route: &Arc<Self>) -> mpsc::Sender<StreamEvent> {
        let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
        let route = route.clone();
        tokio::spawn(async move {
            while let Some(event) = rx.recv().await {
                route.deliver(event).await;
            }
        });
        tx
    }

    /// Sends `event` to the current turn. A send that fails is retried once
    /// on the new turn when the route moved meanwhile (a plain row only: an
    /// ask in flight was denied by the move). Between turns nobody can see an
    /// ask, so its announcement ends the worker's session (denying the wait)
    /// until the next turn attaches; a plain row is dropped.
    async fn deliver(&self, event: StreamEvent) {
        self.trace.row(&event);
        let (to, seen) = {
            let state = lock(&self.state);
            (state.events.clone(), state.generation)
        };
        self.send_from(event, to, seen).await;
    }

    /// `deliver` once the channel `to` and the generation `seen` were read.
    async fn send_from(&self, event: StreamEvent, to: mpsc::Sender<StreamEvent>, seen: u64) {
        let asks = matches!(
            &event,
            StreamEvent::ToolCall {
                approval: Some(_),
                ..
            }
        );
        let retry = if to.send(event.clone()).await.is_ok() {
            return;
        } else {
            let mut state = lock(&self.state);
            if state.generation == seen {
                if asks {
                    // Said first: the worker hears the denial after this.
                    self.say_denied(&mut state, seen, DENIED_IN_GAP);
                    state.approver.end_worker(self.key);
                }
                return;
            }
            if asks {
                self.say_denied(&mut state, seen, DENIED_ON_MOVE);
            }
            state.events.clone()
        };
        if !asks {
            let _ = retry.send(event).await;
        }
    }

    /// Says a denied ask once per worker and gap (the turn generation it was
    /// sent under), however many asks the gap held.
    fn say_denied(&self, state: &mut Current, gap: u64, text: &str) {
        if state.said.replace(gap) != Some(gap) {
            self.trace
                .notice(format!("worker {}: {text}", self.key.worker.0));
        }
    }
}

/// The approver of a worker: whatever its route points at now.
struct Rerouted(Arc<Route>);

impl Approver for Rerouted {
    fn ask(&self, id: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        // The turn's approver counts the ask for the turn's timers; the
        // worker's own count hears it at once, before the app may queue it,
        // so the worker's clock stops while it waits (D5).
        let (current, also) = {
            let state = lock(&self.0.state);
            (state.approver.clone(), self.0.own.enter())
        };
        let wait = current.ask(id, ask);
        async move {
            let _also = also;
            wait.await
        }
        .boxed()
    }

    fn is_over(&self) -> bool {
        lock(&self.0.state).approver.is_over()
    }
}

/// What follows an orchestrator turn that ended.
enum Next {
    Settle,
    Go(OrchestraEvent),
    Stop(String),
    /// The run stays open for the user's reply (a gate stands).
    Wait(OrchestraEvent),
    /// The answer gate re-asks: the pane's line, then the continuation.
    Reask {
        line: OrchestraEvent,
        go: OrchestraEvent,
    },
}

/// What the coordinator is told with the reply to a run that waited for it
/// after the user lifted its step gates.
pub const LIFT_NOTE: &str = "lazarobox: the user lifted the step gates for this run: spawn, finish and turn ends are not gated now; spawn the worker again if the work still stands.";

/// What `collect` answers when no nonce can be drawn: unwrapped text never
/// goes out.
const NO_NONCE: &str = "the result cannot be wrapped now";

/// Why workers of a live run are stopped for their engine.
#[derive(Clone, Copy)]
pub enum StoppedBy {
    /// The global switch was turned on.
    Global,
    /// The chat moved into a project that is local only.
    Project,
}

impl StoppedBy {
    /// The reason a stopped worker's notice gives.
    fn worker(self) -> &'static str {
        match self {
            Self::Global => "local only is on",
            Self::Project => "this project is local only",
        }
    }

    /// What the notice of a run left with no worker names.
    fn run(self) -> &'static str {
        match self {
            Self::Global => "local only",
            Self::Project => "the project's local only rule",
        }
    }
}

/// What an orchestrator turn hands its run when it starts. Nothing is asked:
/// the run starts at once (agent-orchestrator, Read scope of a run).
pub struct OrchScope {
    /// The availability of every task, from the menu and the run's override.
    pub roster: Roster,
    /// The chat's origin: what a worker's relative path is read against.
    pub origin: PathBuf,
    /// The read-scope roots, as typed: the chat origin by default, never
    /// model or worker text. Each one passes the path policy or is dropped.
    pub roots: Vec<String>,
    /// What the user asked, verbatim: the ledger of a continuation turn
    /// carries it (S4). Unused when the scope attaches to a run.
    pub goal: String,
    /// Each worker's deadline (`worker_timeout_secs`).
    pub deadline: Duration,
    pub limits: RunLimits,
    /// What the AI menu allows the workers spawned from this turn (D17).
    pub ceiling: FamilySet,
    pub profile: Profile,
    /// The orchestrator turn's channel and approver: a worker's tool rows and
    /// asks go there (D4), and `pending` lets that turn's timers see a
    /// worker's ask waiting.
    pub events: mpsc::Sender<StreamEvent>,
    pub approver: Arc<dyn Approver>,
    pub pending: Pending,
    /// The coordinator pane's vault: its workers restore with it.
    pub guard: SessionGuard,
}

/// Where the run manager's events go.
pub type Events = mpsc::UnboundedSender<(PaneId, OrchestraEvent)>;

/// One line of the run manager's log. Made of ids, kinds, statuses and error
/// classes only, so no prompt, answer, error text or path can reach a log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct LogLine {
    pub run: RunId,
    pub worker: WorkerId,
    pub kind: Task,
    pub status: WorkerStatus,
    pub class: Option<ErrorClass>,
}

impl fmt::Display for LogLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (run, worker) = (self.run.0, self.worker.0);
        write!(f, "run {run} worker {worker} {}", self.kind.id())?;
        write!(f, " {}", self.status.label())?;
        match self.class {
            Some(class) => write!(f, " {}", class.id()),
            None => Ok(()),
        }
    }
}

/// Where the log lines go.
pub type Log = Arc<dyn Fn(LogLine) + Send + Sync>;

/// Hands out run ids: microseconds of the wall clock, always above the last
/// one. A run id names sockets and, later, handoff keys and stored runs, so
/// it is never reused, not even by a later process: the clock has moved on.
#[derive(Default)]
struct RunIds {
    last: u64,
}

impl RunIds {
    /// Raises the last id to the highest the store has seen.
    fn raise(&mut self, floor: u64) {
        self.last = self.last.max(floor);
    }

    fn next(&mut self, now_micros: u64) -> RunId {
        self.last = now_micros.max(self.last.saturating_add(1));
        RunId(self.last)
    }
}

fn clock_micros() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX))
}

/// Reads the highest run id the store has seen.
/// (a short read-only look at the store: the error is why it failed).
type RunFloor = Box<dyn Fn() -> Result<u64, String> + Send + Sync>;

/// How much streamed text waits before it is sent to the app.
const FLUSH_BYTES: usize = 4096;
/// How long streamed text waits at most.
const FLUSH_AFTER: Duration = Duration::from_millis(50);

/// Tells the app what one worker's turn does, for its transcript view (S9).
/// Streamed text is coalesced (a delta is a few bytes and each event wakes
/// the app); any other step, the timer and the end of the turn flush it first,
/// so the order is kept and no tail is lost. The text is already sanitized by
/// the pipe and the tool rows are clipped by the host that made them; the app
/// sanitizes and caps whatever it keeps anyway.
#[derive(Clone)]
struct Tracer {
    events: Events,
    pane: PaneId,
    key: WorkerKey,
    waiting: Arc<Mutex<String>>,
}

impl Tracer {
    fn new(events: Events, pane: PaneId, key: WorkerKey) -> Self {
        Self {
            events,
            pane,
            key,
            waiting: Arc::default(),
        }
    }

    fn emit(&self, item: TraceItem) {
        let (run, worker) = (self.key.run, self.key.worker);
        // Nobody listens once the app is gone.
        let _ = self
            .events
            .send((self.pane, OrchestraEvent::Trace { run, worker, item }));
    }

    /// What the worker's turn used, for the usage store (ai-cost 5).
    fn usage(&self, engine: String, usage: TurnUsage) {
        let (run, worker) = (self.key.run, self.key.worker);
        let _ = self.events.send((
            self.pane,
            OrchestraEvent::Usage {
                run,
                worker,
                engine,
                usage: Box::new(usage),
            },
        ));
    }

    /// A line for the pane's transcript about this worker.
    fn notice(&self, text: String) {
        let _ = self
            .events
            .send((self.pane, OrchestraEvent::Notice { text }));
    }

    /// A step that is not streamed text: after the text said before it.
    fn send(&self, item: TraceItem) {
        self.flush();
        self.emit(item);
    }

    /// A piece of the answer: sent with the next ones, within [`FLUSH_AFTER`].
    fn text(&self, piece: String) {
        if piece.is_empty() {
            return;
        }
        let (full, first) = {
            let mut waiting = lock(&self.waiting);
            let first = waiting.is_empty();
            waiting.push_str(&piece);
            (waiting.len() >= FLUSH_BYTES, first)
        };
        if full {
            self.flush();
        } else if first {
            let late = self.clone();
            tokio::spawn(async move {
                tokio::time::sleep(FLUSH_AFTER).await;
                late.flush();
            });
        }
    }

    /// Sends the waiting text. The send is made under the lock, so two
    /// flushes cannot swap their pieces.
    fn flush(&self) {
        let mut waiting = lock(&self.waiting);
        if !waiting.is_empty() {
            self.emit(TraceItem::Text(std::mem::take(&mut waiting)));
        }
    }

    /// What a tool row of the worker adds to its transcript. The rows come
    /// from the host (clipped and flat): the app caps them again.
    fn row(&self, event: &StreamEvent) {
        match event {
            StreamEvent::ToolCall {
                id,
                name,
                summary,
                approval,
                ..
            } => self.send(TraceItem::Call {
                id: *id,
                name: name.clone(),
                summary: summary.clone(),
                asks: approval.is_some(),
            }),
            StreamEvent::ToolResult {
                id,
                status,
                summary,
                work,
            } => self.send(TraceItem::Result {
                id: *id,
                status: *status,
                summary: summary.clone(),
                work: *work,
            }),
            // A failed `gh` read's stderr, for the worker view only (#811):
            // third-party text, so it never feeds a model. Only the host's
            // own gh notice passes; the worker's turn loop drops notices.
            StreamEvent::Notice(line) if line.starts_with(GH_FAILED_NOTICE) => {
                self.send(TraceItem::Notice(line.clone()));
            }
            _ => {}
        }
    }
}

/// The run of one pane, with what its workers' turns need.
struct Live {
    run: Run,
    /// The user's goal, verbatim: the ledger of every continuation holds it.
    goal: String,
    scope: ReadScope,
    /// The roots the scope refused, sanitized, with why.
    dropped: Vec<Dropped>,
    origin: PathBuf,
    profile: Profile,
    events: mpsc::Sender<StreamEvent>,
    approver: Arc<dyn Approver>,
    pending: Pending,
    guard: SessionGuard,
    /// Where each running worker's tool rows and asks go: the run's current
    /// orchestrator turn, retargeted by [`RunManager::attach`].
    routes: HashMap<WorkerId, Arc<Route>>,
    /// The turn of each worker that runs. Aborting one drops its adapter,
    /// which kills its process group.
    tasks: HashMap<WorkerId, JoinHandle<()>>,
    /// The status each worker's row last showed.
    shown: HashMap<WorkerId, WorkerStatus>,
    /// The failure the last alert showed.
    alerted: Option<WorkerId>,
    /// The error of a retried worker's failed attempt, which its next prompt
    /// is followed by (wrapped).
    retry: HashMap<WorkerId, String>,
    /// The orchestrator turn that started the run is over: the run ends once
    /// it has nothing left to do (see [`RunManager::turn_ended`]).
    turn_over: bool,
    /// The run waits for the user's reply: a spawn gate refusal stood when its
    /// turn ended with nothing pending (W3, option B). Cleared by the reply.
    waiting: bool,
    /// The app was told the run is undelegated (once per run).
    told_undelegated: bool,
    /// The run's tests line was said (once per run).
    told_tests: bool,
    /// The local engines the pane was told two workers share (once each).
    told_shared: HashSet<String>,
    /// What the run keeps for its receipt-driven reviews (S7b).
    review: review::State,
    /// The user's judge consent (J9): `None` until answered. A cancelled ask
    /// is not an answer.
    judges: Option<bool>,
    /// Ends the run when its wall clock passes (`run_timeout_mins`).
    clock: Option<JoinHandle<()>>,
}

impl Drop for Live {
    /// The backstop of a run dropped without being ended, its manager's
    /// included: its worker turns would otherwise run on to their deadline.
    fn drop(&mut self) {
        for task in self.tasks.values().chain(&self.clock) {
            task.abort();
        }
    }
}

/// What worker turns need to offer tools: the host that runs the calls and
/// the hub of per-worker sockets, made when the first CLI worker starts.
struct Tooling {
    host: Arc<ToolHost>,
    dirs: Vec<PathBuf>,
    hub: Mutex<Option<Hub<WorkerKey>>>,
}

/// What the alert says when a retry cannot be sealed.
const NO_SEAL: &str = "could not seal the previous error";

/// Why a decision about a failure was not applied.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecideError {
    /// No failure waits for the user.
    NotHalted,
    /// The run the answer was for has ended or been replaced.
    Moved,
    /// A retry needs a nonce to wrap the failure and none could be drawn.
    NoNonce,
}

impl From<NotHalted> for DecideError {
    fn from(_: NotHalted) -> Self {
        Self::NotHalted
    }
}

/// The runs of every orchestrating pane. Shared as an `Arc`: the handles it
/// gives out and its workers' turns hold it weakly.
pub struct RunManager {
    runner: Runner,
    /// The config folder the prompt overrides are read from; `None` reads
    /// none.
    prompts: Option<PathBuf>,
    events: Events,
    tooling: Option<Tooling>,
    log: Option<Log>,
    /// Whether a read-scope root is a broad scratch folder (`jail::is_scratch`).
    scratch: fn(&Path) -> bool,
    /// Where a nonce's bytes come from: the OS CSPRNG (a test swaps it).
    nonce: fn() -> Option<[u8; 8]>,
    ids: Mutex<RunIds>,
    /// The highest run id the store has seen, read before the first id of
    /// the process (S9); `None` reads none.
    floor: Option<RunFloor>,
    /// Whether the floor was read: held while it is, so a second start waits
    /// for it, and apart from `ids` so the read never blocks an id.
    floor_read: Mutex<bool>,
    runs: Mutex<HashMap<PaneId, Live>>,
    /// Set by `shutdown`, under the `runs` lock: no run starts after it.
    closed: AtomicBool,
    /// Woken whenever a worker's status changes, for `wait`.
    changed: Notify,
    /// Where a test says what is staged after a correction.
    #[cfg(test)]
    restage: Option<Restage>,
    /// Where a test says what the staged diff text is.
    #[cfg(test)]
    diff: Option<fn() -> crate::core::ai::orchestra::changes::StagedDiff>,
    /// What the runner stamps each turn from; `None` tells no window.
    live: Option<crate::runtime::chat::LiveServers>,
}

impl RunManager {
    pub fn new(runner: Runner, prompts: Option<PathBuf>, events: Events) -> Self {
        Self {
            runner,
            prompts,
            events,
            tooling: None,
            log: None,
            scratch: jail::is_scratch,
            nonce: nonce_bytes,
            ids: Mutex::default(),
            floor: None,
            floor_read: Mutex::new(false),
            runs: Mutex::default(),
            closed: AtomicBool::new(false),
            changed: Notify::new(),
            #[cfg(test)]
            restage: None,
            #[cfg(test)]
            diff: None,
            live: None,
        }
    }

    /// Lets workers run their tools through `host`, with session sockets in
    /// the first of `dirs` that is a private folder of ours. Without it a
    /// worker runs as text and its run's read scope grants nothing.
    /// The live server state the runner stamps turns from, read here to
    /// tell a worker whose prompt passes its Ollama window (#557).
    pub fn with_live(mut self, live: crate::runtime::chat::LiveServers) -> Self {
        self.live = Some(live);
        self
    }

    pub fn with_tools(mut self, host: Arc<ToolHost>, dirs: Vec<PathBuf>) -> Self {
        self.tooling = Some(Tooling {
            host,
            dirs,
            hub: Mutex::new(None),
        });
        self
    }

    /// Starts run ids above what `floor` reads, once, before the first id: the
    /// highest one the store has seen, so a clock set back across a restart
    /// never reuses one (S9). It may read a file; a failure reads zero.
    pub fn with_run_floor(
        mut self,
        floor: impl Fn() -> Result<u64, String> + Send + Sync + 'static,
    ) -> Self {
        self.floor = Some(Box::new(floor));
        self
    }

    /// The next run id for a run of `pane`. The first one reads the floor,
    /// outside the `ids` lock; a read that fails is said to the pane once and
    /// the ids go on from the clock alone.
    fn next_run(&self, pane: PaneId) -> RunId {
        if let Some(floor) = &self.floor {
            let mut read = lock(&self.floor_read);
            if !std::mem::replace(&mut *read, true) {
                match floor() {
                    Ok(floor) => lock(&self.ids).raise(floor),
                    Err(why) => {
                        let text = format!(
                            "run ids could not be checked against stored runs (ids follow the clock this session): {why}"
                        );
                        let _ = self.events.send((pane, OrchestraEvent::Notice { text }));
                    }
                }
            }
        }
        lock(&self.ids).next(clock_micros())
    }

    /// Judges broad scratch folders with `scratch` instead of the jail's:
    /// tests build their homes under `/tmp`, which the jail counts as one.
    #[cfg(test)]
    pub(crate) fn with_scratch(mut self, scratch: fn(&Path) -> bool) -> Self {
        self.scratch = scratch;
        self
    }

    /// Draws nonce bytes with `nonce`, so a test can make the draw fail.
    #[cfg(test)]
    pub(crate) fn with_nonce(mut self, nonce: fn() -> Option<[u8; 8]>) -> Self {
        self.nonce = nonce;
        self
    }

    /// Sends a line to `log` for every change of a worker's status.
    pub fn with_log(mut self, log: Log) -> Self {
        self.log = Some(log);
        self
    }

    /// Starts the run of an orchestrator turn of `pane`, replacing any run
    /// the pane had, which ends as [`RunManager::cancel`] ends it. Its handle
    /// is what the turn's host (`TurnScope::orchestra`) calls. The turn itself
    /// runs on `orchestrate`: when that engine is unusable no run starts, no
    /// other engine is tried, and the error is the engine guidance. After
    /// `shutdown` no run starts.
    pub fn start(
        self: &Arc<Self>,
        pane: PaneId,
        scope: OrchScope,
    ) -> Result<(RunId, OrchHandle), String> {
        if let Some(reason) = guidance(scope.roster.get(Task::Coordinator)) {
            return Err(reason);
        }
        let run = self.next_run(pane);
        let (read_scope, dropped) = self.read_scope(run, &scope.origin, &scope.roots);

        let live = Live {
            scope: read_scope,
            dropped,
            goal: scope.goal,
            run: Run::new(run, scope.roster, scope.deadline)
                .with_limits(scope.limits)
                .with_ceiling(scope.ceiling),
            origin: scope.origin,
            profile: scope.profile,
            events: scope.events,
            approver: scope.approver,
            pending: scope.pending,
            guard: scope.guard,
            routes: HashMap::new(),
            tasks: HashMap::new(),
            shown: HashMap::new(),
            alerted: None,
            retry: HashMap::new(),
            review: review::State::default(),
            judges: None,
            turn_over: false,
            waiting: false,
            told_undelegated: false,
            told_tests: false,
            told_shared: HashSet::new(),
            clock: self.start_clock(pane, run, scope.limits.wall),
        };
        let old = {
            let mut runs = lock(&self.runs);
            if self.closed.load(Ordering::SeqCst) {
                return Err(ENDED.to_owned());
            }
            runs.insert(pane, live)
        };
        if let Some(old) = old {
            self.end(pane, old);
        }
        Ok((run, self.handle(pane, run)))
    }

    /// Starts the continuation turn of run `run` of `pane` (S4, D8): the new
    /// turn's channel, approver and pending count replace the old turn's for
    /// the workers spawned from now on, and the run, its workers, roster and
    /// limits stay as they are. `Err` when the run ended or was replaced.
    pub fn attach(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        scope: OrchScope,
    ) -> Result<(RunId, OrchHandle), String> {
        let attached = self.on_run(pane, run, |live| {
            // The workers that survive into this turn ask and report through
            // it: the earlier turn's channel and approver are dead.
            // A worker that is over keeps its session closed: only the ones
            // still queued or running are pointed at the new turn.
            // Later spawns follow the menu as it is now; workers already
            // started keep the tools they started with (D17).
            live.run.set_ceiling(scope.ceiling);
            let run = &live.run;
            live.routes.retain(|id, _| {
                matches!(
                    run.status(*id),
                    Some(WorkerStatus::Queued | WorkerStatus::Running)
                )
            });
            for route in live.routes.values() {
                route.retarget(scope.events.clone(), &scope.approver);
            }
            live.events = scope.events;
            live.approver = scope.approver;
            live.pending = scope.pending;
            live.guard = scope.guard;
            live.turn_over = false;
            // The reply starts clean: a refusal that stood is not carried, and
            // a new one makes the run wait again.
            if std::mem::take(&mut live.waiting) {
                live.run.forget_gate();
            }
        });
        attached.ok_or_else(|| ENDED.to_owned())?;
        Ok((run, self.handle(pane, run)))
    }

    /// The timer of a run's wall clock; none for a run with no limit.
    fn start_clock(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        wall: Duration,
    ) -> Option<JoinHandle<()>> {
        Instant::now().checked_add(wall)?;
        let manager = Arc::downgrade(self);
        Some(tokio::spawn(async move {
            tokio::time::sleep(wall).await;
            if let Some(manager) = manager.upgrade() {
                manager.expire(pane, run, wall);
            }
        }))
    }

    /// The wall clock of run `run` of `pane` passed: the run ends as a
    /// cancel ends it (its workers are killed), after `Expired` names why.
    /// A run that ended or was replaced ignores it.
    fn expire(self: &Arc<Self>, pane: PaneId, run: RunId, after: Duration) {
        let live = {
            let mut runs = lock(&self.runs);
            if runs.get(&pane).is_none_or(|live| live.run.id() != run) {
                return;
            }
            runs.remove(&pane)
        };
        if let Some(live) = live {
            self.send(pane, OrchestraEvent::Expired { run, after });
            self.end(pane, live);
        }
    }

    fn handle(self: &Arc<Self>, pane: PaneId, run: RunId) -> OrchHandle {
        Arc::new(Bound {
            manager: Arc::downgrade(self),
            pane,
            run,
        })
    }

    /// The read scope of `run` over `roots`, with the roots it dropped; it
    /// grants nothing without tooling or when the secret roots cannot be
    /// built.
    fn read_scope(&self, run: RunId, origin: &Path, roots: &[String]) -> (ReadScope, Vec<Dropped>) {
        let Some(tooling) = &self.tooling else {
            return (ReadScope::denied(run), Vec::new());
        };
        let Ok(secrets) = load_roots(&tooling.host.env(origin)) else {
            return (ReadScope::denied(run), Vec::new());
        };
        let inputs: Vec<&str> = roots.iter().map(String::as_str).collect();
        ReadScope::new(run, &secrets, origin, &inputs, &self.scratch)
    }

    /// The read scope of the run of `pane`, for display: the roots its reads
    /// run unasked under, and the roots it dropped with why. `None` without a
    /// run.
    pub fn reviews(&self, pane: PaneId, run: RunId) -> Vec<Reviewed> {
        review::reviews(self, pane, run)
    }

    pub fn scope(&self, pane: PaneId) -> Option<(Vec<PathBuf>, Vec<Dropped>)> {
        let runs = lock(&self.runs);
        let live = runs.get(&pane)?;
        Some((live.scope.roots(), live.dropped.clone()))
    }

    /// Ctrl+C on `pane`: ends its run, if it has one. Returns at once.
    pub fn cancel(self: &Arc<Self>, pane: PaneId) {
        let live = lock(&self.runs).remove(&pane);
        if let Some(live) = live {
            self.end(pane, live);
        }
    }

    /// Whether run `run` of `pane` is the live one: it has not ended and was
    /// not replaced.
    pub fn is_live(&self, pane: PaneId, run: RunId) -> bool {
        lock(&self.runs)
            .get(&pane)
            .is_some_and(|live| live.run.id() == run)
    }

    /// The orchestrator turn of run `run` of `pane` ended. With work pending
    /// (a worker live, or a finished one with no handoff) the run continues
    /// in a new turn, or stops at `max_turns` (S4, D8). Otherwise it ends by
    /// itself, with its `Ended`, once none of its workers is queued or
    /// running and no failure waits for the user: at once, or when its last
    /// worker finishes (user decision, 2026-10-29). A run that ended or was
    /// replaced ignores it.
    pub fn turn_ended_as(self: &Arc<Self>, pane: PaneId, run: RunId, end: TurnEnd) {
        let next = self.on_run(pane, run, |live| {
            let next = self.next_turn(live, end);
            if matches!(next, Next::Settle) {
                self.tell_undelegated(pane, live);
            }
            // A run that continues waits for the turn the app starts: it must
            // not end under it when its last worker finishes meanwhile.
            live.turn_over = !matches!(next, Next::Go(_) | Next::Reask { .. });
            live.waiting = matches!(next, Next::Wait(_));
            next
        });
        match next {
            Some(Next::Settle) => self.settle(pane, run),
            Some(Next::Go(event) | Next::Wait(event)) => self.send(pane, event),
            Some(Next::Reask { line, go }) => {
                self.send(pane, line);
                self.send(pane, go);
            }
            Some(Next::Stop(reason)) => {
                let live = lock(&self.runs).remove(&pane);
                if let Some(live) = live {
                    self.send(pane, OrchestraEvent::Stopped { run, reason });
                    self.end(pane, live);
                }
            }
            None => {}
        }
    }

    /// [`RunManager::turn_ended_as`] for a turn that did not end in an
    /// answer (tests of the runs that never reach the answer gate).
    #[cfg(test)]
    pub fn turn_ended(self: &Arc<Self>, pane: PaneId, run: RunId) {
        self.turn_ended_as(pane, run, TurnEnd::default());
    }

    /// Tells the pane, once, how the tests stand for a run that closes: a
    /// pass, the docs-only exemption or the user's choice (S4, J15).
    fn say_tests(&self, pane: PaneId, live: &mut Live) {
        if let Some(text) = live.run.tests_note().filter(|_| !live.told_tests) {
            live.told_tests = true;
            self.send(pane, OrchestraEvent::Notice { text });
        }
    }

    /// The user pressed Enter on the held close of run `run`: the run
    /// finishes with the orchestrator's summary, the choice in its report, and
    /// ends. A run that is gone is said (`Dropped`), never ignored.
    pub fn close(self: &Arc<Self>, pane: PaneId, run: RunId) {
        let kept = self.on_run(pane, run, |live| live.run.confirm_close());
        let Some(summary) = kept else {
            self.send(pane, OrchestraEvent::Dropped { run });
            return;
        };
        let out = self.finish_run(pane, run, summary.as_deref().unwrap_or(NO_SUMMARY));
        if out.is_error {
            self.on_run(pane, run, |live| live.run.unconfirm_close());
            let text = format!("run not finished: {}", out.text);
            self.send(pane, OrchestraEvent::Notice { text });
            return;
        }
        self.on_run(pane, run, |live| live.waiting = false);
        self.settle(pane, run);
    }

    /// Tells the app, once, that `live` answered with no worker (D27).
    fn tell_undelegated(&self, pane: PaneId, live: &mut Live) {
        if live.run.undelegated() && !live.told_undelegated {
            live.told_undelegated = true;
            self.send(pane, OrchestraEvent::Undelegated { run: live.run.id() });
        }
    }

    /// What follows the orchestrator turn of `live` (D8): the continuation
    /// built from the run ledger, wrapped as data under a nonce drawn for it
    /// (never a worker transcript), the stop at `max_turns`, or nothing.
    fn next_turn(&self, live: &mut Live, end: TurnEnd) -> Next {
        let max = live.run.limits().turns;
        match live.run.next_turn_after(end) {
            NextTurn::Settle => Next::Settle,
            NextTurn::Hold => Next::Wait(OrchestraEvent::CloseWait {
                run: live.run.id(),
                text: live.run.hold_line().unwrap_or_default(),
            }),
            NextTurn::Wait(step) => Next::Wait(OrchestraEvent::Waits {
                run: live.run.id(),
                step,
                gate: live.run.last_gate().map_or(Gate::Spawn, |(gate, _)| gate),
                closed: live.run.steps().closed_steps(),
            }),
            NextTurn::Reask { step, written } => {
                let (text, line) = live.run.reask_texts(step, written);
                let run = live.run.id();
                let line = OrchestraEvent::GateRefused {
                    run,
                    gate: Gate::Answer,
                    step,
                    reason: refusal_reason(&line),
                };
                match (self.nonce)() {
                    Some(bytes) => {
                        let ledger = live.run.run_ledger(&live.goal).render();
                        let ledger = label::wrap(&label::nonce_from(bytes), &ledger);
                        let turn = live.run.turns();
                        let text = format!("{REASK_MARKER} {text}\n{REASK_GOAL_LINE}\n\n{ledger}");
                        let go = OrchestraEvent::Continue(Continuation {
                            run,
                            turn,
                            max,
                            text,
                        });
                        Next::Reask { line, go }
                    }
                    None => Next::Stop(format!(
                        "run stopped: the ledger cannot go to the orchestrator ({NO_NONCE})"
                    )),
                }
            }
            NextTurn::Capped(taken) => {
                let gate = live
                    .run
                    .last_gate()
                    .map_or_else(String::new, |(gate, step)| {
                        format!(
                            "; the {} gate still refused at step {}",
                            gate.label(),
                            step.label()
                        )
                    });
                let open = live.run.open_note();
                Next::Stop(format!(
                    "run stopped: it took max_turns ({taken}) orchestrator turns; running workers were cancelled{gate}{open}"
                ))
            }
            NextTurn::Limit(brief) => Next::Stop(format!(
                "run stopped: brief {} asked for a clearer brief a third time; the limit is {ROUNDS} rounds of clarification per brief; running workers were cancelled",
                brief.0
            )),
            NextTurn::Continue(turn) => match (self.nonce)() {
                Some(bytes) => {
                    let ledger = live.run.run_ledger(&live.goal).render();
                    let text = label::wrap(&label::nonce_from(bytes), &ledger);
                    let run = live.run.id();
                    Next::Go(OrchestraEvent::Continue(Continuation {
                        run,
                        turn,
                        max,
                        text: format!("{CONTINUE_HEAD}\n\n{text}"),
                    }))
                }
                None => Next::Stop(format!(
                    "run stopped: the ledger cannot go to the orchestrator ({NO_NONCE})"
                )),
            },
        }
    }

    /// Ends run `run` of `pane` if its turn is over and it has nothing left
    /// to do: no worker queued or running, no failure waiting for the user.
    fn settle(self: &Arc<Self>, pane: PaneId, run: RunId) {
        let done = {
            let mut runs = lock(&self.runs);
            let over = runs.get(&pane).is_some_and(|live| {
                live.run.id() == run
                    && live.turn_over
                    && !live.waiting
                    && !matches!(live.run.state(), RunState::Halted { .. })
                    && (1..)
                        .map_while(|n| live.run.status(WorkerId(n)))
                        .all(|status| {
                            !matches!(status, WorkerStatus::Queued | WorkerStatus::Running)
                        })
            });
            if over { runs.remove(&pane) } else { None }
        };
        if let Some(mut live) = done {
            self.say_tests(pane, &mut live);
            self.end(pane, live);
        }
    }

    /// The user's answer to the failure that halted the run of `pane`.
    /// `Retry` relaunches the failed worker on its spec, its prompt followed
    /// by the failure's text wrapped as untrusted data; `Cancel` ends the run.
    /// `NotHalted` when no failure waits for the user, and `NoNonce` when a
    /// retry cannot wrap the failure for the model (as `collect`, never the
    /// plain prompt); nothing changes in either case.
    pub fn decide(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        choice: UserChoice,
        ceiling: FamilySet,
    ) -> Result<(), DecideError> {
        let mut runs = lock(&self.runs);
        // An answer is for the run it was given for; one that finds it ended
        // or replaced is dropped, and said.
        let Some(live) = runs.get_mut(&pane).filter(|live| live.run.id() == run) else {
            self.send(pane, OrchestraEvent::Dropped { run });
            return Err(DecideError::Moved);
        };
        let RunState::Halted {
            worker,
            class,
            text,
        } = live.run.state()
        else {
            self.send(pane, OrchestraEvent::Dropped { run });
            return Err(NotHalted.into());
        };
        let (worker, class, text) = (*worker, *class, text.clone());
        let retry = choice == UserChoice::Retry;
        // Drawn before the run changes, so a failed draw leaves it halted.
        let wrapped = if retry {
            let Some(bytes) = (self.nonce)() else {
                // The app dropped its alert on the key: bring it back, with why.
                let reason = NO_SEAL.to_owned();
                let declined = OrchestraEvent::Declined {
                    run,
                    worker,
                    class,
                    text,
                    reason,
                };
                self.send(pane, declined);
                return Err(DecideError::NoNonce);
            };
            Some(label::wrap(&label::nonce_from(bytes), &text))
        } else {
            None
        };
        // A retry or a relaunch is a new process: it follows the menu as the
        // user answers, not as it was at the spawn.
        live.run.set_ceiling(ceiling);
        live.run.decide(now(), choice)?;
        if *live.run.state() == RunState::Cancelled {
            let live = runs.remove(&pane);
            drop(runs);
            if let Some(live) = live {
                self.end(pane, live);
            }
            return Ok(());
        }
        match wrapped {
            Some(wrapped) => live.retry.insert(worker, wrapped),
            None => live.retry.remove(&worker),
        };
        // A failure after a decision alerts again, the same worker's too.
        live.alerted = None;
        self.sync(pane, live);
        Ok(())
    }

    /// Quitting: ends every run now (see [`RunManager::cancel`]) and starts
    /// none after. The future resolves once every worker turn is gone, its
    /// adapter dropped and so its process group killed.
    pub fn shutdown(self: &Arc<Self>) -> BoxFuture<'static, ()> {
        let ended: Vec<_> = {
            let mut runs = lock(&self.runs);
            self.closed.store(true, Ordering::SeqCst);
            runs.drain().collect()
        };
        let tasks: Vec<_> = ended
            .into_iter()
            .flat_map(|(pane, live)| self.end(pane, live))
            .collect();
        // No session is left: dropping the hub removes its sockets.
        if let Some(tooling) = &self.tooling {
            lock(&tooling.hub).take();
        }
        join_all(tasks).map(drop).boxed()
    }

    /// Ends a run already taken out of `runs`: its workers end `cancelled`,
    /// their turns are aborted (which drops their adapters and kills their
    /// process groups) and their sessions closed (which denies their asks
    /// and drops their calls in flight). Their rows go out, then `Ended`;
    /// nothing of the run follows, since no call or turn finds it any more.
    /// Returns the aborted turns, for `shutdown` to wait on.
    fn end(self: &Arc<Self>, pane: PaneId, mut live: Live) -> Vec<JoinHandle<()>> {
        let run = live.run.id();
        // A handoff the orchestrator never wrote is built here, so the ledger
        // is whole whatever ended the run (D17): the ones for workers that
        // already ended first, `blocked` while a failure waited.
        let mut built = live.run.fallbacks();
        live.run.cancel_run(now());
        built.extend(live.run.fallbacks());
        let approver = live.approver.clone();
        // The words an aborted worker had buffered come before `Ended`.
        for route in live.routes.values() {
            route.trace.flush();
        }
        let tasks: Vec<_> = live
            .tasks
            .drain()
            .map(|(worker, task)| {
                task.abort();
                self.close_session(&approver, WorkerKey { run, worker });
                task
            })
            .collect();
        self.sync(pane, &mut live);
        self.announce_built(pane, run, built);
        // The run denied the batches its workers proposed: none stays as an
        // orphan for a later `y`. The app closes the views on `Ended`.
        if let Some(tooling) = &self.tooling {
            tooling.host.end_run_batches(pane, run);
        }
        self.send(pane, OrchestraEvent::Ended { run });
        tasks
    }

    /// Runs `f` on the run `run` of `pane`; `None` once it ended or was
    /// replaced.
    /// Bounds the spawns of `pane`'s live run from now on by `ceiling`
    /// (D15, D17). Workers already started keep their spec; a pane without a
    /// live run ignores it.
    pub fn set_ceiling(&self, pane: PaneId, ceiling: FamilySet) {
        if let Some(live) = lock(&self.runs).get_mut(&pane) {
            live.run.set_ceiling(ceiling);
        }
    }

    /// The user lifted the step gates of `pane` (W3, D24): run `run`, all or
    /// nothing, when it is the one live there; another run is left as it is. With no run that is open there is
    /// nothing to lift, nothing is kept, and the pane is told so. Only the app
    /// calls it, from a key press: no `OrchCall` reaches it.
    pub fn gates_off(&self, pane: PaneId, run: RunId) {
        let lifted = lock(&self.runs)
            .get_mut(&pane)
            .filter(|live| live.run.id() == run)
            .filter(|live| matches!(live.run.state(), RunState::Open | RunState::Halted { .. }))
            .map(|live| live.run.lift_gates())
            .is_some();
        let text = if lifted {
            "gates off: spawn, finish and answer gates lifted for this run"
        } else {
            "gates off: no live run, nothing lifted"
        };
        self.send(
            pane,
            OrchestraEvent::Notice {
                text: text.to_owned(),
            },
        );
    }

    /// The line the coordinator gets with the user's reply to run `run` of
    /// `pane`, once: the run waited for it and the user lifted the gates. The
    /// app asks before the reply turn starts; the model is told in plain words
    /// that it can spawn and finish again (W3, option B).
    pub fn reply_note(&self, pane: PaneId, run: RunId) -> Option<&'static str> {
        self.on_run(pane, run, |live| {
            (live.waiting && live.run.gates_lifted()).then_some(LIFT_NOTE)
        })
        .flatten()
    }

    fn on_run<T>(&self, pane: PaneId, run: RunId, f: impl FnOnce(&mut Live) -> T) -> Option<T> {
        let mut runs = lock(&self.runs);
        let live = runs.get_mut(&pane).filter(|live| live.run.id() == run)?;
        Some(f(live))
    }

    /// One orchestration call of the run `run` of `pane`.
    fn call(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        call: OrchCall,
    ) -> BoxFuture<'static, Outcome> {
        let now = match call {
            OrchCall::Spawn { task, prompt } => self.spawn(pane, run, task, &prompt),
            OrchCall::SpawnSimple { brief } => self.spawn_simple(pane, run, brief),
            OrchCall::Wait { ids, timeout } => {
                return self.clone().wait(pane, run, ids, timeout).boxed();
            }
            OrchCall::Collect { id } => self.collect(pane, run, id),
            OrchCall::Cancel { id } => self.cancel_worker(pane, run, id),
            OrchCall::Handoff { id, note } => self.handoff(pane, run, id, note),
            OrchCall::StepHandoff { step, mark, note } => {
                self.handoff_step(pane, run, step, mark, note)
            }
            OrchCall::Feature { specs, tasks, note } => {
                self.feature_build(pane, run, &specs, &tasks, note)
            }
            OrchCall::Correct {
                spec,
                text,
                correction,
            } => self.feature_correct(pane, run, &spec, &text, &correction),
            OrchCall::Raise { tier, reason } => self.raise(pane, run, &tier, &reason),
            OrchCall::Finish { summary } => self.finish_run(pane, run, &summary),
        };
        async move { now }.boxed()
    }

    /// Creates a worker: it starts when a slot is free, or ends `refused`
    /// when its engine is unavailable, which halts the run.
    fn spawn(self: &Arc<Self>, pane: PaneId, run: RunId, task: Task, prompt: &str) -> Outcome {
        self.spawn_with(pane, run, task, |live| live.run.spawn(now(), task, prompt))
    }

    /// A `simple` worker from its brief: a brief that is refused creates no
    /// worker, and the coordinator and the pane hear the same text.
    fn spawn_simple(self: &Arc<Self>, pane: PaneId, run: RunId, brief: Brief) -> Outcome {
        self.spawn_with(pane, run, Task::Simple, |live| {
            let origin = live.origin.clone();
            live.run.spawn_simple(now(), brief, &origin)
        })
    }

    fn spawn_with(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        task: Task,
        create: impl FnOnce(&mut Live) -> Result<WorkerId, Refusal>,
    ) -> Outcome {
        let spawned = self.on_run(pane, run, |live| {
            let id = match create(live) {
                Ok(id) => id,
                // A gate has its own event: the pane hears the gate and the
                // step, not a bare spawn refusal.
                Err(Refusal::Gate(step)) => {
                    return self.gate_refused(pane, live, Gate::Spawn, step);
                }
                Err(refusal) => {
                    let said = match refusal {
                        Refusal::Paused => "run paused".to_owned(),
                        Refusal::Ended => ENDED.to_owned(),
                        Refusal::ReadOnly => READ_ONLY.to_owned(),
                        Refusal::WriteOff => WRITE_OFF.to_owned(),
                        Refusal::Brief(error) => error.text(),
                        Refusal::Round(error) => error.text(),
                        Refusal::Overlap { worker, path, held } => {
                            overlap_text(worker, &path, &held)
                        }
                        Refusal::WorkerCap(cap) => {
                            format!("worker limit reached: max_workers is {cap}")
                        }
                        // Taken by the arm above.
                        Refusal::Gate(_) => String::new(),
                    };
                    let said = refusal_reason(&said);
                    return self.refused(pane, live, task, said.clone(), said);
                }
            };
            self.sync(pane, live);
            if let Some(text) = live.run.role_note(id) {
                self.send(pane, OrchestraEvent::Notice { text });
            }
            let status = live.run.status(id).unwrap_or(WorkerStatus::Refused);
            if status == WorkerStatus::Refused {
                // A refusal says why, so the coordinator can tell the user;
                // the pane gets the bare reason.
                let why = (live.run.result(id)).and_then(|r| r.error.as_ref());
                let reason = why.map(|(_, reason)| refusal_reason(reason));
                let head = format!("worker {}: {}", id.0, status.label());
                let text = match &reason {
                    Some(reason) => format!("{head}: {reason}"),
                    None => head,
                };
                let shown = reason.unwrap_or_else(|| status.label().to_owned());
                return self.refused(pane, live, task, shown, text);
            }
            let mut text = format!("worker {}: {}", id.0, status.label());
            if let Some(names) = live.run.brief_extra(id) {
                text.push_str(&format!("; brief extra fields: {names}"));
            }
            Outcome {
                text,
                is_error: false,
            }
        });
        spawned.unwrap_or_else(|| error(ENDED))
    }

    /// The error result of a step gate that refused: the coordinator gets
    /// `gate`'s text and the pane the same, redacted and capped once. The run
    /// goes on (W3).
    fn gate_refused(&self, pane: PaneId, live: &Live, gate: Gate, step: Step) -> Outcome {
        let reason = refusal_reason(&gate.refusal(step, &live.run.steps().closed_steps()));
        let run = live.run.id();
        let event = OrchestraEvent::GateRefused {
            run,
            gate,
            step,
            reason: reason.clone(),
        };
        self.send(pane, event);
        error(reason)
    }

    /// The error result of a spawn that did not run: the coordinator gets
    /// `text`, and the pane `reason`; both are already redacted and capped.
    fn refused(
        &self,
        pane: PaneId,
        live: &Live,
        kind: Task,
        reason: String,
        text: String,
    ) -> Outcome {
        let run = live.run.id();
        self.send(pane, OrchestraEvent::SpawnRefused { run, kind, reason });
        error(text)
    }

    /// The status of each id once none of them is queued or running, the run
    /// halts, or `timeout` seconds pass.
    async fn wait(
        self: Arc<Self>,
        pane: PaneId,
        run: RunId,
        ids: Vec<WorkerId>,
        timeout: u16,
    ) -> Outcome {
        let until = Instant::now() + Duration::from_secs(u64::from(timeout));
        loop {
            // Made before the check: a change between the check and the
            // sleep still wakes it.
            let changed = self.changed.notified();
            let report = self.on_run(pane, run, |live| {
                let report = live.run.wait_report(&ids);
                let settled = report
                    .iter()
                    .all(|(_, label)| !matches!(*label, "queued" | "running"));
                let lines: Vec<_> = report
                    .iter()
                    .map(|(id, label)| format!("{}: {label}", id.0))
                    .collect();
                (settled, lines.join("\n"))
            });
            let Some((settled, text)) = report else {
                return error(ENDED);
            };
            if settled || Instant::now() >= until {
                return Outcome {
                    text,
                    is_error: false,
                };
            }
            tokio::select! {
                () = changed => {}
                () = tokio::time::sleep_until(until) => {}
            }
        }
    }

    /// The final text of a finished worker, wrapped as untrusted data under
    /// a nonce drawn for this call alone. A worker that ended otherwise
    /// hands over no text: its error stays on the screen.
    fn collect(&self, pane: PaneId, run: RunId, id: WorkerId) -> Outcome {
        let collected = self.on_run(pane, run, |live| {
            let Some(bytes) = (self.nonce)() else {
                return error(NO_NONCE);
            };
            match live.run.collect_wrapped(bytes, id) {
                Ok(text) => Outcome {
                    text,
                    is_error: false,
                },
                Err(CollectError::Unknown) => error(format!("no worker {}", id.0)),
                Err(CollectError::NotFinished) => error(format!("worker {} is not finished", id.0)),
                Err(CollectError::Ended(status)) => error(format!(
                    "worker {} ended {} with no text",
                    id.0,
                    status.label()
                )),
            }
        });
        collected.unwrap_or_else(|| error(ENDED))
    }

    /// Stores the orchestrator's handoff for worker `id` and tells the app.
    /// The ack says what was stored. The run keeps the handoff in memory; the
    /// app stores it in engram on hearing the event.
    fn handoff(&self, pane: PaneId, run: RunId, id: WorkerId, note: Judgement) -> Outcome {
        let stored = self.on_run(pane, run, |live| {
            let forced = live.run.forced_by();
            match live.run.handoff(id, note) {
                Ok(handoff) => {
                    let mut text = match forced {
                        Some(failed) => format!(
                            "handoff {}: {} (forced: worker {} failed)",
                            id.0,
                            handoff.verdict.label(),
                            failed.0
                        ),
                        None => format!("handoff {}: {}", id.0, handoff.verdict.label()),
                    };
                    // The app's check of the claimed files, next to the verdict
                    // and never in its place (W4).
                    let lines = handoff.audit.iter().flat_map(|audit| audit.lines());
                    for line in lines {
                        text.push_str(&format!("; {line}"));
                    }
                    if !handoff.extra.is_empty() {
                        text.push_str(&format!("; brief extra fields: {}", handoff.extra));
                    }
                    self.announce_handoff(pane, run, handoff);
                    fine(text)
                }
                Err(HandoffError::Unknown) => error(format!("no worker {}", id.0)),
                Err(HandoffError::NotFinished) => error(format!("worker {} is not finished", id.0)),
                Err(HandoffError::Ended) => error(ENDED),
            }
        });
        stored.unwrap_or_else(|| error(ENDED))
    }

    /// Stores the orchestrator's handoff for an ODD step and closes the step;
    /// refused out of order. The app stores it like a worker's.
    fn handoff_step(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        step: Step,
        mark: Mark,
        note: Judgement,
    ) -> Outcome {
        let stored = self.on_run(pane, run, |live| {
            match live.run.handoff_step(step, mark, note) {
                Ok(StepDone { handoff, refused }) => {
                    let mut text = live.run.steps().reply(step, handoff.verdict);
                    if !refused.is_empty() {
                        text.push_str(&format!(
                            "; read-only: code workers refused: {}",
                            ids_text(&refused)
                        ));
                        // The rows and the transcript line for the refused.
                        self.sync(pane, live);
                    }
                    self.announce_handoff(pane, run, handoff);
                    fine(text)
                }
                Err(StepError::Gate) => {
                    self.gate_refused(pane, live, Gate::Finish, Step::Implement)
                }
                Err(refused) => step_refusal(refused),
            }
        });
        stored.unwrap_or_else(|| error(ENDED))
    }

    /// Builds the feature document, which closes `track`: the step's handoff
    /// and the document go to the app, which stores both.
    fn feature_build(
        &self,
        pane: PaneId,
        run: RunId,
        specs: &[String],
        tasks: &[String],
        note: Judgement,
    ) -> Outcome {
        let built = self.on_run(pane, run, |live| {
            match live.run.feature_build(&live.goal, specs, tasks, note) {
                Ok((handoff, doc)) => {
                    let text = format!(
                        "{}; feature document: {} specs, {} tasks, key orchestra/{}/feature",
                        live.run.steps().reply(Step::Track, handoff.verdict),
                        doc.specs().len(),
                        doc.tasks().len(),
                        run.0
                    );
                    self.announce_handoff(pane, run, handoff);
                    self.send(
                        pane,
                        OrchestraEvent::Feature {
                            run,
                            doc: Box::new(doc),
                        },
                    );
                    fine(text)
                }
                Err(refused) => step_refusal(refused),
            }
        });
        built.unwrap_or_else(|| error(ENDED))
    }

    /// A user correction of the document: the log gains it and one
    /// requirement changes; the app stores the document again, same key.
    fn feature_correct(
        &self,
        pane: PaneId,
        run: RunId,
        spec: &str,
        text: &str,
        correction: &str,
    ) -> Outcome {
        let fixed = self.on_run(pane, run, |live| {
            match live.run.feature_correct(spec, text, correction) {
                Ok(doc) => {
                    let ack = format!("{spec} rewritten, log entry L{}", doc.entries());
                    self.send(
                        pane,
                        OrchestraEvent::Feature {
                            run,
                            doc: Box::new(doc),
                        },
                    );
                    fine(ack)
                }
                Err(refused) => step_refusal(refused),
            }
        });
        fixed.unwrap_or_else(|| error(ENDED))
    }

    /// Ends the run for the orchestrator: refused with a reason while a
    /// worker is live, a failure waits or handoffs are missing (once); then
    /// lazarobox builds the missing handoffs and the run is `Finished`. The
    /// run leaves the manager when the turn ends, as ever.
    fn finish_run(&self, pane: PaneId, run: RunId, summary: &str) -> Outcome {
        let finished = self.on_run(pane, run, |live| match live.run.finish(summary) {
            Ok(built) => {
                self.announce_built(pane, run, built);
                self.tell_undelegated(pane, live);
                let ledger = live.run.run_ledger(&live.goal).render();
                let summary = live.run.summary().unwrap_or(summary);
                let summary = match live.run.tests_note() {
                    Some(note) => format!("{summary}\n{note}"),
                    None => summary.to_owned(),
                };
                self.say_tests(pane, live);
                self.send(
                    pane,
                    OrchestraEvent::Closed {
                        run,
                        ledger,
                        summary,
                    },
                );
                fine("run finished")
            }
            Err(FinishError::Ended) => error(ENDED),
            Err(FinishError::Paused) => error("run paused"),
            Err(FinishError::Gate) => self.gate_refused(pane, live, Gate::Finish, Step::Implement),
            Err(FinishError::Live(ids)) => {
                error(format!("workers not finished: {}", ids_text(&ids)))
            }
            Err(FinishError::Missing(ids)) => {
                error(format!("handoffs missing: {}", ids_text(&ids)))
            }
            Err(FinishError::Evidence(line)) => error(format!(
                "the run waits for the user, who decides whether to finish without passing tests: {line}"
            )),
        });
        finished.unwrap_or_else(|| error(ENDED))
    }

    /// The handoffs lazarobox built: the app hears each, then which workers
    /// they were for (never a silent fallback).
    fn announce_built(&self, pane: PaneId, run: RunId, built: Vec<Handoff>) {
        let workers: Vec<_> = built
            .iter()
            .filter_map(|handoff| match handoff.unit {
                Unit::Worker(worker) => Some(worker),
                Unit::Step(_) | Unit::Receipt(..) => None,
            })
            .collect();
        for handoff in built {
            self.announce_handoff(pane, run, handoff);
        }
        if !workers.is_empty() {
            self.send(pane, OrchestraEvent::Filled { run, workers });
        }
    }

    /// A handoff exists: the app hears it and stores it (engram, or the
    /// degraded mode).
    fn announce_handoff(&self, pane: PaneId, run: RunId, handoff: Handoff) {
        self.send(
            pane,
            OrchestraEvent::Handoff {
                run,
                handoff: Box::new(handoff),
            },
        );
    }

    /// Cancels one worker: its turn is aborted and its session closed, and
    /// its slot goes to the next queued worker. One that already ended stays
    /// as it was.
    pub fn cancel_worker(self: &Arc<Self>, pane: PaneId, run: RunId, id: WorkerId) -> Outcome {
        let cancelled = self.on_run(pane, run, |live| match self.cancel_in(pane, live, id) {
            CancelOutcome::Cancelled => fine(format!("worker {}: cancelled", id.0)),
            CancelOutcome::AlreadyEnded => {
                let status = live.run.status(id).map_or("", WorkerStatus::label);
                fine(format!("worker {} already ended: {status}", id.0))
            }
            CancelOutcome::Unknown => error(format!("no worker {}", id.0)),
        });
        cancelled.unwrap_or_else(|| error(ENDED))
    }

    /// Cancels worker `id` of `live`: its last words, its turn aborted, its
    /// session closed and the rows moved on.
    fn cancel_in(self: &Arc<Self>, pane: PaneId, live: &mut Live, id: WorkerId) -> CancelOutcome {
        let run = live.run.id();
        let outcome = live.run.cancel(now(), id);
        if outcome == CancelOutcome::Cancelled {
            // Its last words come before its terminal row.
            if let Some(route) = live.routes.remove(&id) {
                route.trace.flush();
            }
            if let Some(task) = live.tasks.remove(&id) {
                task.abort();
            }
            self.close_session(&live.approver, WorkerKey { run, worker: id });
            self.sync(pane, live);
            self.disclose(pane, live, id);
        }
        outcome
    }

    /// Local only was turned on: the live run of `pane` takes `roster` for
    /// every worker, retry and judge it starts from now on, and its queued and
    /// running workers on an engine `refused` names are cancelled, each with a
    /// line saying why. A worker that ended says nothing.
    pub fn local_only_on(
        self: &Arc<Self>,
        pane: PaneId,
        roster: Roster,
        refused: impl Fn(&str, Option<&str>) -> bool,
    ) {
        self.stop_refused(pane, roster, StoppedBy::Global, refused);
    }

    /// What `Effect::OrchLocalOnly` carries, applied: the run takes `roster` and
    /// its workers on an engine `rule` refuses are stopped, worded for the
    /// project rule when `project` is set.
    pub fn apply_policy(
        self: &Arc<Self>,
        pane: PaneId,
        roster: Roster,
        policy: (
            crate::core::ai::config::LocalRule,
            Option<crate::core::ai::Detection>,
        ),
        project: bool,
    ) {
        let (rule, detection) = policy;
        let by = if project {
            StoppedBy::Project
        } else {
            StoppedBy::Global
        };
        self.stop_refused(pane, roster, by, |engine, model| {
            crate::core::ai::chat::engine::refused_by_rule(&rule, detection.as_ref(), engine, model)
        });
    }

    /// [`Self::local_only_on`] for either cause: the global switch, or the
    /// chat's folder moving into a local project (`by` words the lines).
    pub fn stop_refused(
        self: &Arc<Self>,
        pane: PaneId,
        roster: Roster,
        by: StoppedBy,
        refused: impl Fn(&str, Option<&str>) -> bool,
    ) {
        let (run, swept) = {
            let mut runs = lock(&self.runs);
            let Some(live) = runs.get_mut(&pane) else {
                return;
            };
            live.run.set_roster(roster);
            for text in live.run.role_notes() {
                self.send(pane, OrchestraEvent::Notice { text });
            }
            // The engine and model of each worker's own spec, as the save
            // judges them: a retry of one resolves again, a live one stops.
            let mut stale = Vec::new();
            for n in 1.. {
                let id = WorkerId(n);
                let Some(status) = live.run.status(id) else {
                    break;
                };
                let barred = live
                    .run
                    .spec(id)
                    .is_some_and(|spec| refused(&spec.engine, spec.model.as_deref()));
                if barred {
                    live.run.bar(id);
                    if matches!(status, WorkerStatus::Queued | WorkerStatus::Running) {
                        stale.push((id, status == WorkerStatus::Running));
                    }
                }
            }
            // Queued ones first: ending a running worker promotes the next
            // queued one, which must not be a worker about to be cancelled.
            stale.sort_by_key(|&(_, running)| running);
            let mut swept = false;
            for (id, _) in stale {
                if self.cancel_in(pane, live, id) == CancelOutcome::Cancelled {
                    let text = format!("worker {}: stopped: {}", id.0, by.worker());
                    self.send(pane, OrchestraEvent::Notice { text });
                    swept = true;
                }
            }
            (live.run.id(), swept)
        };
        // The lock is free: a run whose turn is over and whose last worker was
        // swept ends here, with a line, instead of staying open.
        self.settle(pane, run);
        if swept && !self.is_live(pane, run) {
            let text = format!("run ended: {} stopped its last worker", by.run());
            self.send(pane, OrchestraEvent::Notice { text });
        }
    }

    /// Brings the app and the processes in line with the run after a change:
    /// a row (and a log line) for each worker whose status moved, a turn for
    /// each worker that now runs, the alert of a new failure, and a wake-up
    /// for the waits.
    fn sync(self: &Arc<Self>, pane: PaneId, live: &mut Live) {
        let run = live.run.id();
        for n in 1.. {
            let id = WorkerId(n);
            let Some(status) = live.run.status(id) else {
                break;
            };
            if live.shown.insert(id, status) != Some(status) {
                self.announce(pane, live, id, status);
            }
            if status == WorkerStatus::Running && !live.tasks.contains_key(&id) {
                self.tell_shared(pane, live, id);
                self.launch(pane, live, id);
            }
        }
        match live.run.state() {
            RunState::Halted {
                worker,
                class,
                text,
            } if live.alerted != Some(*worker) => {
                let halted = OrchestraEvent::Halted {
                    run,
                    worker: *worker,
                    class: *class,
                    text: text.clone(),
                };
                live.alerted = Some(*worker);
                self.send(pane, halted);
            }
            RunState::Halted { .. } => {}
            _ => live.alerted = None,
        }
        self.changed.notify_waiters();
    }

    /// Tells the pane, once per run and engine, that the worker about to start
    /// shares a local server with a running one (owner decision 5): the
    /// server may queue them, and `max_parallel` is the user's own ceiling.
    fn tell_shared(&self, pane: PaneId, live: &mut Live, id: WorkerId) {
        let (Some(other), Some(spec)) = (live.run.shares_engine(id), live.run.spec(id)) else {
            return;
        };
        if !live.told_shared.insert(spec.engine.clone()) {
            return;
        }
        let (first, second) = if other.0 < id.0 {
            (other, id)
        } else {
            (id, other)
        };
        let text = shared_engine_notice(first, second, &spec.engine);
        self.send(pane, OrchestraEvent::Notice { text });
    }

    fn announce(&self, pane: PaneId, live: &Live, id: WorkerId, status: WorkerStatus) {
        let (Some(spec), result) = (live.run.spec(id), live.run.result(id)) else {
            return;
        };
        let run = live.run.id();
        if let Some(log) = &self.log {
            log(LogLine {
                run,
                worker: id,
                kind: spec.task,
                status,
                class: result
                    .and_then(|r| r.error.as_ref())
                    .map(|(class, _)| *class),
            });
        }
        let row = WorkerRow {
            run,
            id,
            kind: spec.task,
            row: spec.row,
            engine: spec.engine.clone(),
            model: spec.model.clone(),
            status,
            elapsed: result.map(|r| r.elapsed),
            usage: live.run.usage(id),
            partial: live.run.usage_partial(id),
            overridden: false,
            inherited: false,
            clarifying: live.run.clarify_round(id),
            split: live.run.split_chosen(id),
        };
        self.send(pane, OrchestraEvent::Worker(row));
    }

    fn send(&self, pane: PaneId, event: OrchestraEvent) {
        // Nobody listens once the app is gone.
        let _ = self.events.send((pane, event));
    }

    /// Starts the turn of worker `id`, which the run has just set running:
    /// a chat request on its spec's engine and model, with the system prompt
    /// of its kind and the worker prompt as the one message.
    fn launch(self: &Arc<Self>, pane: PaneId, live: &mut Live, id: WorkerId) {
        let Some(spec) = live.run.spec(id).cloned() else {
            return;
        };
        let mut prompt = spec.prompt.clone();
        // Wrapped when the retry was decided: an error text never reaches a
        // model bare.
        if let Some(wrapped) = live.retry.remove(&id) {
            prompt = format!("{prompt}\n\n{wrapped}");
        }
        let mut request = ChatRequest {
            local_only: None,
            connectors: None,
            drive_grant: None,
            cache: Default::default(),
            engine: spec.engine.clone(),
            model: spec.model.clone(),
            // A review worker has the prompt of its lens, not of its kind.
            system: match live.review.system(id) {
                Some(system) => system.to_owned(),
                None => load_prompt(self.prompts.as_deref(), live.profile, spec.task).text,
            },
            memory: None,
            messages: vec![ChatMessage {
                role: Role::User,
                content: prompt,
            }],
            tools: tools_for(&spec.engine, true, Some(live.origin.clone()), MCP_VERIFIED),
            families: spec.families,
            ollama: Default::default(),
            github_read: false,
            shell_blocked: false,
            typed: Vec::new(),
            cloud: None,
        };
        // Judged once for this worker turn: the session and the runner use it.
        if let Some(live) = &self.live {
            live.cloud_of(&mut request);
        }
        let key = WorkerKey {
            run: live.run.id(),
            worker: id,
        };
        let approver = live.approver.for_worker(key);
        let trace = Tracer::new(self.events.clone(), pane, key);
        let route = Route::new(
            key,
            trace.clone(),
            live.events.clone(),
            approver.unwrap_or_else(|| live.approver.clone()),
        );
        let own = route.own.clone();
        live.routes.insert(id, route.clone());
        let proposer = live.review.proposer(id);
        trace.send(TraceItem::Begin);
        // A turn without tools still runs, as text, and the pane is told why.
        let session = match self.open_session(
            pane,
            key,
            &spec,
            proposer,
            &mut request,
            (route.clone(), live.guard.clone()),
        ) {
            Ok(dispatch) => Some((own.clone(), dispatch)),
            Err(why) => {
                live.run.ran_without_tools(id);
                self.send(
                    pane,
                    OrchestraEvent::Degraded {
                        run: key.run,
                        worker: id,
                        workers: live.run.worker_count(),
                        kind: spec.task,
                        engine: spec.engine.clone(),
                        model: spec.model.clone(),
                        why,
                    },
                );
                None
            }
        };
        // Only a writer whose session opened with tools is told to use them.
        // Not a review worker (its lens prompt), not the correction (it may
        // not propose the batch) and not a degraded turn (it has no tools).
        // Known gap: a CLI or Ollama/llama.cpp retry without tools keeps this
        // text, because those paths derive their plain prompt from `system`.
        if session.is_some()
            && spec.writes()
            && live.review.system(id).is_none()
            && !live.review.corrects(id)
        {
            request.system = worker_system(&request.system);
        } else if session.is_some()
            && spec.task == Task::Simple
            && !spec.writes()
            && live.review.system(id).is_none()
            && !live.review.corrects(id)
        {
            // Its Write was removed (a read-only goal): `simple.md` still asks
            // for the write tools, so say they are not there.
            request.system = read_only_worker_system(&request.system);
        }
        // A worker with tools hears what git it has and that git write and
        // GitHub are chat-only (#973), so it says so instead of trying. Not a
        // review lens or judge (their answer has a fixed shape) and not the
        // correction.
        if session.is_some() && live.review.system(id).is_none() && !live.review.corrects(id) {
            request.system = worker_git_note(&request.system, request.families);
        }
        // The one message goes whole and Ollama cuts what passes its window
        // without saying so: the trace says it (#557). The runner stamps the
        // same window again, from the same state.
        if let Some(servers) = &self.live {
            servers.stamp(&mut request);
        }
        if let Some((tokens, window)) = crate::core::ai::chat::budget::over_window(&request) {
            trace.send(TraceItem::Notice(
                crate::core::ai::chat::worker_over_window(tokens, window),
            ));
        }
        let turn = Turn {
            runner: self.runner.clone(),
            request,
            session,
            own,
            deadline: spec.deadline,
            trace,
            route,
            guard: live.guard.clone(),
        };
        let manager = Arc::downgrade(self);
        let task = tokio::spawn(async move {
            let events = turn.run().await;
            if let Some(manager) = manager.upgrade() {
                manager.finish(pane, key, events);
            }
        });
        live.tasks.insert(id, task);
    }

    /// The tool session of a worker turn, opened as a chat turn opens one
    /// (`Chats::open_session`) but keyed by worker and offering its toolset
    /// only: a server engine gets the dispatch of its tool loop, a CLI a
    /// socket of the worker hub, wired into `request`. `Err` says why the turn
    /// runs as text.
    fn open_session(
        self: &Arc<Self>,
        pane: PaneId,
        key: WorkerKey,
        spec: &WorkerSpec,
        proposer: Option<WorkerId>,
        request: &mut ChatRequest,
        (route, guard): (Arc<Route>, SessionGuard),
    ) -> Result<Option<Arc<dyn Dispatch>>, Degrade> {
        let tooling = self.tooling.as_ref().ok_or(Degrade::NoTooling)?;
        let Tools::On { origin, mcp, .. } = &mut request.tools else {
            return Err(Degrade::ToolsOff);
        };
        // Defensive: every `MCP_VERIFIED` engine is in `CATALOG` today, so
        // this exit is not reached; it stays so it is never silent.
        let locality = locality(&request.engine).ok_or(Degrade::NoLocality)?;
        // A worker with a proposer (a reader or the correction) works on a
        // batch that is still staging, where every git read would answer
        // "propose them first": it is offered no git (#973), nor the branch
        // delete (#979), nor add and commit (#986).
        let families = if proposer.is_some() {
            spec.families
                .without(Family::Git)
                .without(Family::GitBranch)
                .without(Family::GitStage)
        } else {
            spec.families
        };
        request.families = families;
        // Only a chat pane may type into the user's session, and only a
        // chat or the coordinator reads the panes.
        debug_assert!(!families.contains(Family::Pane));
        debug_assert!(!families.contains(Family::PaneRead));
        let model = spec.model.as_deref().unwrap_or("default");
        // The same answer the runner gives the request of this turn.
        let cloud = request.cloud.unwrap_or_else(|| {
            crate::core::ai::guard::is_cloud(&request.engine, request.model.as_deref(), None)
        });
        let scope = TurnScope {
            events: Route::forward(&route),
            locality,
            origin: origin.clone().unwrap_or_else(|| PathBuf::from("/")),
            approver: Arc::new(Rerouted(route)),
            external: Slot::default(),
            families,
            // A writer stages in a batch of its own (W10, D7); the batch
            // review, its badge and its orphan are the pane's. A review
            // worker reads the batch of the worker it reviews, and the
            // correction stages into it (S7b): both name their proposer. A
            // worker with Exec has one too: its command is judged by it (D19).
            stage_key: (spec.keys_a_batch() || proposer.is_some())
                .then(|| review::batch_of(pane, key.run, proposer.unwrap_or(key.worker))),
            // A worker that reads git and stages nothing runs git under its
            // own key, which never makes its reads see a stage (#973).
            git_key: families
                .contains(Family::Git)
                .then(|| review::batch_of(pane, key.run, key.worker)),
            // A worker never writes on a Windows drive: the grant is the
            // chat's, for its own turns (openspec `wsl-drive-access`).
            drive_grant: None,
            allowed: Default::default(),
            orchestra: None,
            read_scope: Some(WorkerScope {
                handle: self.handle(pane, key.run),
                run: key.run,
                worker: key.worker,
                label: worker_label(spec.task, &spec.engine, model),
            }),
            cli: is_cli_engine(&request.engine),
            ollama_cloud: cloud && locality == crate::core::ai::tools::Locality::Local,
            github_read: Default::default(),
            guard,
            typed: Vec::new(),
            shell_blocked: Default::default(),
            fetched: Default::default(),
        };
        let dispatch = tooling.host.dispatch(scope);
        if matches!(
            adapter_for(&request.engine),
            Some(Adapter::Ollama | Adapter::Llamacpp)
        ) {
            return Ok(Some(dispatch));
        }
        let mut hub = lock(&tooling.hub);
        if hub.is_none() {
            *hub = Hub::new(&tooling.dirs).ok();
        }
        // The toolset's families, never `FamilySet::LEGACY`; a worker key
        // gets no user servers whatever the slot holds.
        let started = hub
            .as_mut()
            .and_then(|hub| hub.open(key, dispatch, Slot::default(), families).ok())
            .ok_or(Degrade::NoHub)?;
        *mcp = Some(Box::new(McpWire {
            socket: started.socket.clone(),
            token: Secret::new(started.token.reveal()),
            unwire: started.end.clone(),
            coordinator: false,
        }));
        Ok(None)
    }

    /// Closes the tool session of a worker that is over and denies the asks
    /// it still has waiting, its own and no other worker's.
    fn close_session(&self, approver: &Arc<dyn Approver>, key: WorkerKey) {
        approver.end_worker(key);
        if let Some(tooling) = &self.tooling
            && let Some(hub) = lock(&tooling.hub).as_mut()
        {
            hub.close(key);
        }
    }

    /// Applies how a worker turn ended; `None` means its deadline passed. A
    /// run that ended or was replaced meanwhile ignores it.
    fn finish(self: &Arc<Self>, pane: PaneId, key: WorkerKey, events: Option<Vec<WorkerEvent>>) {
        self.on_run(pane, key.run, |live| {
            self.close_session(&live.approver, key);
            live.tasks.remove(&key.worker);
            live.routes.remove(&key.worker);
            match events {
                Some(events) => {
                    for event in events {
                        live.run.on_event(now(), key.worker, event);
                    }
                }
                // Its own clock passed, and only its own: a sibling that
                // waits for the user or its review has stopped its clock,
                // which the wall time since it started cannot tell (D6).
                None => live.run.time_out(now(), key.worker),
            }
            self.sync(pane, live);
            self.disclose(pane, live, key.worker);
        });
        self.settle(pane, key.run);
    }

    /// Tells the pane what the worker that just ended left unsaid: a `code`
    /// worker that changed nothing, or a batch it staged and never proposed
    /// (each writer has its own batch, so its own state answers).
    fn disclose(&self, pane: PaneId, live: &Live, id: WorkerId) {
        let host = self.tooling.as_ref().map(|tooling| &tooling.host);
        let batch = review::batch_of(pane, live.run.id(), id);
        let unproposed = || host.is_some_and(|host| host.unproposed(batch));
        let Some(spec) = live.run.spec(id) else {
            return;
        };
        for what in live.run.disclosures(id, unproposed) {
            self.send(
                pane,
                OrchestraEvent::Disclosed {
                    run: live.run.id(),
                    worker: id,
                    workers: live.run.worker_count(),
                    kind: spec.task,
                    engine: spec.engine.clone(),
                    model: spec.model.clone(),
                    what,
                },
            );
        }
    }
}

/// The run of one orchestrator turn, as its host and its workers' hosts see
/// it.
struct Bound {
    manager: Weak<RunManager>,
    pane: PaneId,
    run: RunId,
}

impl Orchestra for Bound {
    fn call(&self, call: OrchCall) -> BoxFuture<'static, Outcome> {
        match self.manager.upgrade() {
            Some(manager) => manager.call(self.pane, self.run, call),
            None => async { error(ENDED) }.boxed(),
        }
    }

    fn allows(
        &self,
        run: RunId,
        worker: WorkerId,
        secrets: &SecretRoots,
        origin: &Path,
        input: &str,
    ) -> Option<PathBuf> {
        // Only this handle's run has a scope here: a run of an earlier
        // process, resumed, asks the user again.
        if run != self.run {
            return None;
        }
        let manager = self.manager.upgrade()?;
        let allowed = manager.on_run(self.pane, run, |live| {
            // The grant is the worker's own: it lasts while that worker runs.
            (live.run.status(worker) == Some(WorkerStatus::Running))
                .then(|| live.scope.allows(&live.run, secrets, origin, input))
                .flatten()
        });
        allowed.flatten()
    }

    fn allows_write(&self, run: RunId, worker: WorkerId, real: &Path) -> bool {
        // As `allows`: only this handle's run has a scope here.
        if run != self.run {
            return false;
        }
        let Some(manager) = self.manager.upgrade() else {
            return false;
        };
        let allowed = manager.on_run(self.pane, run, |live| {
            live.run.status(worker) == Some(WorkerStatus::Running)
                && live.scope.allows_write(&live.run, real)
        });
        allowed.unwrap_or(false)
    }

    fn assess(&self, run: RunId, changes: &[Change]) -> Assessment {
        match self.manager.upgrade() {
            Some(manager) if run == self.run => manager.assessment(self.pane, run, changes),
            _ => review::gone(),
        }
    }

    fn review(
        &self,
        run: RunId,
        worker: WorkerId,
        changes: Vec<Change>,
        assessment: Assessment,
        answered: Answered,
    ) -> BoxFuture<'static, Result<Vec<Change>, String>> {
        match self.manager.upgrade() {
            Some(manager) if run == self.run => manager
                .review(self.pane, run, worker, changes, assessment, answered)
                .boxed(),
            Some(_) => async { Err(ENDED.to_owned()) }.boxed(),
            None => async { Err("lazarobox is closing".to_owned()) }.boxed(),
        }
    }

    fn late(
        &self,
        run: RunId,
        worker: WorkerId,
        changes: Vec<Change>,
        assessment: Assessment,
        reviewed: bool,
        kind: Late,
    ) {
        if let Some(manager) = self.manager.upgrade()
            && run == self.run
        {
            manager.late(self.pane, run, worker, changes, assessment, reviewed, kind);
        }
    }

    fn unread(&self, run: RunId, worker: WorkerId, path: &str) {
        if let Some(manager) = self.manager.upgrade()
            && run == self.run
        {
            manager.unread(self.pane, run, worker, path);
        }
    }

    fn judge_level(&self, run: RunId, changes: &[Change], assessment: &Assessment) -> JudgeLevel {
        let manager = self.manager.upgrade().filter(|_| run == self.run);
        manager.map_or(JudgeLevel::None, |manager| {
            manager.judge_level(self.pane, run, changes, assessment)
        })
    }

    fn judges(&self, run: RunId) -> Judges {
        let manager = self.manager.upgrade().filter(|_| run == self.run);
        manager.map_or(Judges::Declined, |manager| manager.judges(self.pane, run))
    }

    fn judges_answered(&self, run: RunId, granted: bool) {
        if let Some(manager) = self.manager.upgrade()
            && run == self.run
        {
            manager.judges_answered(self.pane, run, granted);
        }
    }

    fn cheap(&self, run: RunId, worker: WorkerId) -> bool {
        let manager = self.manager.upgrade();
        run == self.run
            && manager.is_some_and(|manager| {
                manager
                    .on_run(self.pane, run, |live| live.run.cheap(worker))
                    .unwrap_or(false)
            })
    }

    /// `None` is never a missed pause: a worker holds a route from its launch
    /// (when it starts running; a queued one has none, and no clock) until it ends (`finish`, a cancel, or a new turn dropping the ones that
    /// are over), and only a worker that runs has a clock to stop. Every
    /// `None` is therefore a run or worker that is gone (the app closing, a
    /// replaced run, an ended or cancelled worker), whose deadline cannot fire
    /// any more, so nothing is shown.
    fn pause(&self, run: RunId, worker: WorkerId) -> Option<pending::Waiting> {
        // The route the worker's approver already counts its asks on: a CLI
        // worker's tool call is served on the hub's task, where the turn's
        // task-local count is not seen.
        let manager = self.manager.upgrade().filter(|_| run == self.run)?;
        let own = manager.on_run(self.pane, run, |live| {
            live.routes.get(&worker).map(|route| route.own.clone())
        });
        own.flatten().map(|own| own.enter())
    }

    fn live(&self, run: RunId) -> bool {
        run == self.run
            && (self.manager.upgrade()).is_some_and(|manager| manager.is_live(self.pane, run))
    }

    fn corrects(&self, run: RunId, worker: WorkerId) -> bool {
        let manager = self.manager.upgrade();
        run == self.run
            && manager.is_some_and(|manager| manager.is_correction(self.pane, run, worker))
    }

    fn workers(&self, run: RunId) -> usize {
        let counted = self
            .manager
            .upgrade()
            .and_then(|manager| manager.on_run(self.pane, run, |live| live.run.worker_count()));
        counted.unwrap_or(0)
    }

    fn staged(&self, run: RunId, worker: WorkerId, change: Change) {
        if let Some(manager) = self.manager.upgrade() {
            manager.on_run(self.pane, run, |live| live.run.staged(worker, change));
        }
    }

    fn ran(&self, run: RunId, worker: WorkerId, ran: Ran) {
        if let Some(manager) = self.manager.upgrade() {
            manager.on_run(self.pane, run, |live| live.run.ran(worker, ran));
        }
    }

    fn clarify(&self, run: RunId, worker: WorkerId, what: &str) -> bool {
        // Redacted and masked like a refusal's reason before the run keeps it.
        let what = refusal_reason(what);
        let manager = self.manager.upgrade();
        manager
            .and_then(|manager| {
                manager.on_run(self.pane, run, |live| live.run.clarify(worker, &what))
            })
            .unwrap_or(false)
    }

    fn clarifying(&self, run: RunId, worker: WorkerId) -> bool {
        let manager = self.manager.upgrade();
        manager
            .and_then(|manager| manager.on_run(self.pane, run, |live| live.run.clarifying(worker)))
            .unwrap_or(false)
    }

    fn receipt_line(&self, run: RunId, worker: WorkerId, current: &[Change]) -> Option<String> {
        let manager = self.manager.upgrade()?;
        (run == self.run)
            .then(|| manager.receipt_line(self.pane, run, worker, current))
            .flatten()
    }

    fn applied(&self, run: RunId, worker: WorkerId, paths: &[String]) {
        if let Some(manager) = self.manager.upgrade() {
            manager.on_run(self.pane, run, |live| {
                live.run.applied(worker, paths);
                // The batch landed: the next one starts its corrections again.
                live.review.corrections.remove(&worker);
            });
        }
    }

    fn over_limit(
        &self,
        run: RunId,
        worker: WorkerId,
        counts: Vec<(String, Count)>,
    ) -> Option<Vec<(String, Count)>> {
        let manager = self.manager.upgrade().filter(|_| run == self.run)?;
        manager.on_run(self.pane, run, |live| live.run.over_limit(worker, &counts))
    }

    fn outside_brief(
        &self,
        run: RunId,
        worker: WorkerId,
        paths: Vec<String>,
    ) -> Option<Vec<String>> {
        let manager = self.manager.upgrade().filter(|_| run == self.run)?;
        manager.on_run(self.pane, run, |live| {
            live.run.outside_brief(worker, &paths)
        })
    }

    fn split_chosen(&self, run: RunId, worker: WorkerId) -> bool {
        let manager = self.manager.upgrade();
        manager
            .and_then(|manager| {
                manager.on_run(self.pane, run, |live| live.run.split_chosen(worker))
            })
            .unwrap_or(false)
    }

    fn split(&self, run: RunId, worker: WorkerId, files: Vec<String>) {
        if let Some(manager) = self.manager.upgrade().filter(|_| run == self.run) {
            manager.on_run(self.pane, run, |live| live.run.split(worker, &files));
        }
    }
}

/// One worker turn: the adapter inside its session's task-locals, read
/// through a fresh pipe and cut at the deadline, which stops while the worker
/// waits for the user (`own`, D5).
struct Turn {
    runner: Runner,
    request: ChatRequest,
    session: Option<(Pending, Option<Arc<dyn Dispatch>>)>,
    /// The worker's own count of asks (`Route.own`).
    own: Pending,
    deadline: Duration,
    trace: Tracer,
    /// Where the worker's events reach the chat: the request's mask count
    /// goes there like its tool results' (S1b).
    route: Arc<Route>,
    /// The coordinator pane's vault, for the guard of the turn and for I2.
    guard: SessionGuard,
}

impl Turn {
    /// What the turn reported and how it ended, in order; `None` when the
    /// deadline passed (a worker cut off then reports no usage). The adapter
    /// is dropped then, which kills its process group.
    async fn run(self) -> Option<Vec<WorkerEvent>> {
        let Turn {
            runner,
            request,
            session,
            own,
            deadline,
            trace,
            route,
            guard,
        } = self;
        let engine = request.engine.clone();
        let model = request.model.clone();
        // The answer the worker's tools were given (see `TurnScope` above).
        let cloud = request.cloud.unwrap_or_else(|| {
            crate::core::ai::guard::is_cloud(&request.engine, request.model.as_deref(), None)
        });
        let (tx, rx) = mpsc::channel(TURN_CHANNEL);
        let (pending, dispatch) = session.map_or((None, None), |(p, d)| (Some(p), d));
        // The call sits inside the guarded future, as in a chat turn.
        let adapter: BoxFuture<'static, ()> = Box::pin(async move { runner(request, tx).await });
        #[cfg(test)]
        let adapter: BoxFuture<'static, ()> = match &dispatch {
            Some(tools) => Box::pin(TEST_DISPATCH.scope(tools.clone(), adapter)),
            None => adapter,
        };
        let adapter = chat::in_session(adapter, pending, dispatch, guard.clone());
        // Its total limits pause too, at the three sites a chat's never do.
        let adapter = Box::pin(pending::worker_turn(adapter));
        let ended = pending::pausing_timeout(
            deadline,
            &own,
            drive(
                adapter,
                rx,
                (&engine, model.as_deref()),
                (&trace, &route, &guard),
                cloud,
            ),
        )
        .await
        .ok();
        // Whatever the turn ended by, its last words reach the transcript.
        trace.flush();
        ended
    }
}

/// Runs the adapter to its final event and keeps the answer: `run_turn`
/// with the run instead of the app at the end.
async fn drive(
    adapter: BoxFuture<'static, ()>,
    mut rx: mpsc::Receiver<StreamEvent>,
    (engine, model): (&str, Option<&str>),
    (trace, route, guard): (&Tracer, &Route, &SessionGuard),
    cloud: bool,
) -> Vec<WorkerEvent> {
    let mut held = Held::new(trace, engine, model);
    let run = AssertUnwindSafe(chat::scoped(adapter))
        .catch_unwind()
        .fuse();
    tokio::pin!(run);
    let (mut pipe, mut text, mut running) = (Pipe::new(), String::new(), true);
    let mut ingress = Ingress::new(cloud);
    // The usage of every round the engine reported, then the end.
    let mut events = Vec::new();
    loop {
        let event = tokio::select! {
            _ = &mut run, if running => {
                // What is buffered still comes, then `None`.
                running = false;
                rx.close();
                continue;
            }
            event = rx.recv() => event,
        };
        let out = match event {
            Some(event) => pipe.event(event),
            None => pipe.end_without_final(),
        };
        // I2: the transcript, the ledger and the report get the real values.
        let out: Vec<_> = {
            let vault = guard::open(guard);
            out.into_iter()
                .flat_map(|event| ingress.event(&vault, event))
                .collect()
        };
        for event in out {
            match event {
                StreamEvent::Delta(delta) => {
                    trace.text(delta.clone());
                    text.push_str(&delta);
                }
                StreamEvent::Usage(usage) => {
                    held.add(usage.as_ref().clone());
                    // A worker row needs both counts; one the engine did not
                    // report reads `n/a`, never a partial figure.
                    if let Some(used) = Usage::from_turn(&usage) {
                        events.push(WorkerEvent::Usage(used));
                        // A cut or failed turn must not show a figure that
                        // looks whole.
                        if usage.partial {
                            events.push(WorkerEvent::UsageGap);
                        }
                    }
                }
                // What the guard masked in the request reaches the chat's
                // notice, as what it masked in a tool result does.
                masked @ StreamEvent::Masked { .. } => route.deliver(masked).await,
                // A capped answer still ends the worker: `collect` caps it
                // again.
                StreamEvent::Done(_) => {
                    held.send(false);
                    events.push(WorkerEvent::Done { text });
                    return events;
                }
                // The answer was cut: what the engine reported is a floor.
                StreamEvent::Error(ChatError::Truncated) => {
                    held.send(true);
                    events.push(WorkerEvent::UsageGap);
                    events.push(WorkerEvent::Done { text });
                    return events;
                }
                StreamEvent::Error(error) => {
                    held.send(true);
                    events.push(failed(engine, error));
                    return events;
                }
                _ => {}
            }
        }
    }
}

/// The usage a worker turn reported, held until the turn ends so its rounds
/// leave as one record. A turn that is dropped before its end (the deadline,
/// a cancel, a panic) sends what it held as partial: the engine reported
/// less than the turn used, never more.
struct Held<'a> {
    trace: &'a Tracer,
    run: Option<SideRun>,
    /// When the turn began: a retry is a new `Held`, so its own row.
    born: tokio::time::Instant,
}

impl<'a> Held<'a> {
    fn new(trace: &'a Tracer, engine: &str, model: Option<&str>) -> Self {
        Self {
            trace,
            run: Some(SideRun::new("worker", engine, model)),
            born: tokio::time::Instant::now(),
        }
    }

    fn add(&mut self, usage: TurnUsage) {
        if let Some(run) = self.run.as_mut() {
            run.add(usage);
        }
    }

    /// Sends the record, if the engine reported any: no data, no record.
    fn send(&mut self, cut: bool) {
        if let Some(mut pending) = self.run.take().and_then(|run| run.end(cut)) {
            pending.usage.wall_ms = u64::try_from(self.born.elapsed().as_millis()).ok();
            self.trace.usage(pending.engine, pending.usage);
        }
    }
}

impl Drop for Held<'_> {
    fn drop(&mut self) {
        self.send(true);
    }
}

/// The failure a worker turn ended with: the adapters' classifier gives the
/// class and the redacted provider text. A jail refusal keeps its own text.
fn failed(engine: &str, error: ChatError) -> WorkerEvent {
    let classified = classify(engine, &error);
    let text = match error {
        ChatError::Jail(_) => jail_error(&classified.message),
        ChatError::Interrupted | ChatError::Truncated => INTERRUPTED.to_owned(),
        ChatError::Failed(_) => classified.message,
    };
    WorkerEvent::Failed {
        class: classified.class,
        text,
    }
}

/// Eight bytes from the OS CSPRNG, read anew for every call; `None` when they
/// cannot be read.
fn nonce_bytes() -> Option<[u8; 8]> {
    let mut bytes = [0u8; 8];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut bytes))
        .ok()?;
    Some(bytes)
}

/// The refusal of a `simple` brief whose outputs overlap a live worker's.
fn overlap_text(worker: WorkerId, path: &str, held: &str) -> String {
    let which = if path == held {
        format!("{path} is already its output")
    } else if path.len() > held.len() {
        format!("{path} is under its output {held}")
    } else {
        format!("{path} holds its output {held}")
    };
    format!(
        "outputs overlap worker {}: {which}; wait for it or pick other files",
        worker.0
    )
}

/// A refusal's reason as the coordinator gets it: one line, sanitized, with
/// any token redacted, paths masked and at most `ERROR_CAP` characters.
fn refusal_reason(reason: &str) -> String {
    let flat = clean(reason)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    mask_paths(&redact_tokens(&flat))
        .chars()
        .take(ERROR_CAP)
        .collect()
}

/// `text` with every absolute or home path (from a `/` or `~/` that starts a
/// word, or follows an opening bracket, quote or `=`, up to the next space)
/// replaced by `<path>`: the coordinator learns nothing of the install layout.
fn mask_paths(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut before = ' ';
    while let Some(c) = chars.next() {
        let opens = before.is_whitespace() || matches!(before, '(' | '"' | '\'' | '=');
        let home = c == '~' && chars.peek() == Some(&'/');
        if opens && (c == '/' || home) {
            while chars.next_if(|n| !n.is_whitespace()).is_some() {}
            out.push_str("<path>");
            before = '>';
        } else {
            out.push(c);
            before = c;
        }
    }
    out
}

fn ids_text(ids: &[WorkerId]) -> String {
    let ids: Vec<_> = ids.iter().map(|id| id.0.to_string()).collect();
    ids.join(", ")
}

/// The run's clock: tokio's, so a paused test clock moves the deadlines.
fn now() -> std::time::Instant {
    Instant::now().into_std()
}

fn fine(text: impl Into<String>) -> Outcome {
    Outcome {
        text: text.into(),
        is_error: false,
    }
}

/// The model-facing reason a step or document change was refused.
fn step_refusal(refused: StepError) -> Outcome {
    match refused {
        StepError::Ended => error(ENDED),
        StepError::Order { step, open } => error(format!(
            "step {} needs {} closed first",
            step.label(),
            open.label()
        )),
        StepError::NotLarge => error("track is for a large goal only"),
        StepError::NoHandoff(step) => error(format!("step {} has no handoff", step.label())),
        StepError::CodeRunning(worker) => error(format!(
            "cancel code worker {} first: the goal is read-only",
            worker.0
        )),
        // `handoff_step` intercepts it: it needs the run to show the notice.
        StepError::Gate => error(Gate::Finish.refusal(Step::Implement, &[])),
        StepError::NoReason => error("classify needs a reason"),
        StepError::Widen => error("the goal is read-only: it cannot be widened"),
        StepError::Locked { step, later } => error(format!(
            "step {} cannot change: {} is closed",
            step.label(),
            later.label()
        )),
        StepError::Doc(why) => error(match why {
            FeatureError::NoDocument => "track needs the feature document: specs and tasks",
            FeatureError::Exists => "the feature document exists: send a correction",
            FeatureError::NoSpecs => "the feature document needs at least one spec",
            FeatureError::TooMany => "too many specs or tasks",
            FeatureError::TooBig => {
                "the specs and tasks alone exceed the size of the feature document"
            }
            FeatureError::MalformedTask(n) => {
                return error(format!("task {n} must be `S1,S2: title`"));
            }
            FeatureError::UnknownRef { task, spec } => {
                return error(format!(
                    "task {task} names spec S{spec}, which does not exist"
                ));
            }
            FeatureError::EmptySpec(n) => return error(format!("spec S{n} is empty")),
            FeatureError::EmptyText => "a correction needs the new text",
            FeatureError::EmptyTitle(n) => return error(format!("task {n} has no title")),
            FeatureError::UnknownSpec => "no such spec in the document",
        }),
    }
}

fn error(text: impl Into<String>) -> Outcome {
    Outcome {
        text: text.into(),
        is_error: true,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
