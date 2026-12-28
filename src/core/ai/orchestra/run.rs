//! The run: its workers, limits and the failure pause. Pure; time comes in as
//! explicit `Instant`s and nothing here starts a process.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::brief::{Brief, BriefError};
use super::changes::{Change, ChangeLedger, Disclosure};
use super::claims::Audit;
use super::commands::{Commands, Ran};
use super::evidence::{CLOSE_KEYS, Evidence as Tests, evidence as tests_of, is_test};
use super::feature::{FeatureDoc, FeatureError};
use super::judge::{self, Standard, standard};
use super::ledger::{
    Facts, FinishError, Handoff, HandoffError, Judgement, Ledger, Row, Trail, Unit,
};
use super::limit::{Count, Written};
use super::receipt::{self, Evidence};
use super::review;
use super::rounds::{ROUNDS, RoundError};
use super::steps::{
    Gate, Grant, Mark, READ_ONLY, Step, StepError, Steps, WRITE_OFF, answer_line, answer_text,
};
use super::textcall;
use super::worker::{CLARIFY_MAX, Closing, ErrorClass, WorkerResult, WorkerSpec, WorkerStatus};
use super::{RunId, Toolset, WorkerId};
use crate::core::ai::Detection;
use crate::core::ai::chat::engine::{
    Availability, RoleChoice, Usage, availability_under, locality, role_choice,
};
use crate::core::ai::chat::guidance::guidance;
use crate::core::ai::cloud::is_ollama_cloud_model;
use crate::core::ai::config::{AiConfig, LocalRule, Task};
use crate::core::ai::jail::JailSupport;
use crate::core::ai::sanitize::clean;
use crate::core::ai::tools::Locality;
use crate::core::ai::tools::github::forwards_off_machine;
use crate::core::ai::tools::label;
use crate::core::ai::tools::registry::{Family, FamilySet};

/// Whether a worker on `engine` and `model` is a cheap author (design D20):
/// a local server that keeps the model on the machine. An Ollama `*-cloud`
/// model is not, nor is a CLI engine, an unknown engine or an empty one.
pub fn cheap(engine: &str, model: Option<&str>) -> bool {
    locality(engine) == Some(Locality::Local) && !forwards_off_machine(engine, model)
}

/// [`cheap`] with the daemon's listing, which also knows a cloud model copied
/// to another name. Without a listing the name is all there is: no Ollama turn
/// starts before one, so a plain local model is never held up by that.
pub fn cheap_listed(detection: Option<&Detection>, engine: &str, model: Option<&str>) -> bool {
    let remote = engine == "ollama" && model.is_some_and(|m| is_ollama_cloud_model(detection, m));
    cheap(engine, model) && !remote
}

/// What bounds a run: the workers that run at once, the workers it may spawn
/// in all and its wall clock (`max_parallel`, `max_workers`,
/// `run_timeout_mins`) and the orchestrator turns it may take, the first
/// included (`max_turns`, S4). A run without limits set runs one worker at a
/// time, with no cap, no wall clock and no turn cap.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunLimits {
    pub parallel: usize,
    pub workers: usize,
    pub wall: Duration,
    pub turns: usize,
}

impl Default for RunLimits {
    fn default() -> Self {
        Self {
            parallel: 1,
            workers: usize::MAX,
            wall: Duration::MAX,
            turns: usize::MAX,
        }
    }
}

/// The availability of every task, as the app resolved it from the menu (and
/// the run's override) for this request. A role (#765) has an entry only when
/// it runs on a row of its own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Roster {
    entries: Vec<(Task, Availability)>,
    /// The roles whose own model cannot run, each with the line that says so.
    notes: Vec<(Task, String)>,
    /// What was detected when the roster was resolved.
    detection: Option<Arc<Detection>>,
}

impl Roster {
    pub fn new(entries: Vec<(Task, Availability)>) -> Self {
        Self {
            entries,
            notes: Vec::new(),
            detection: None,
        }
    }

    /// Every task and role of `cfg` under the chat's `rule`: the one place the
    /// app's roster is resolved.
    pub fn build(
        cfg: &AiConfig,
        rule: &LocalRule,
        detection: Option<&Detection>,
        jail: JailSupport,
    ) -> Self {
        let mut roster = Self::new(Vec::new());
        roster.detection = detection.cloned().map(Arc::new);
        for task in Task::ALL {
            if task.parent().is_none() {
                let ready = availability_under(task, cfg, rule, detection, jail);
                roster.entries.push((task, ready));
                continue;
            }
            // Only the coordinator's turn is sent by the user.
            let adopts = task == Task::Coordinator;
            match role_choice(task, cfg, rule, detection, jail, adopts) {
                RoleChoice::Unset => {}
                RoleChoice::Own(ready) => roster.entries.push((task, ready)),
                RoleChoice::Fallback(note) => roster.notes.push((task, note)),
            }
        }
        roster
    }

    /// The availability of `task`: a role without an entry is its task's.
    /// Unassigned when the roster lacks both.
    pub fn get(&self, task: Task) -> &Availability {
        const NONE: &Availability = &Availability::Unassigned;
        let entry = |task: Task| self.entries.iter().find(|(known, _)| *known == task);
        let found = entry(task).or_else(|| task.parent().and_then(entry));
        found.map_or(NONE, |(_, availability)| availability)
    }

    /// Whether `engine` and `model` keep the content on this machine.
    pub fn cheap(&self, engine: &str, model: Option<&str>) -> bool {
        cheap_listed(self.detection.as_deref(), engine, model)
    }

    /// Whether `role` runs on a row of its own.
    pub fn owns(&self, role: Task) -> bool {
        self.entries.iter().any(|(known, _)| *known == role)
    }

    /// The line that says `role` runs on its task's model instead of its own.
    pub fn note(&self, role: Task) -> Option<&str> {
        let found = self.notes.iter().find(|(known, _)| *known == role);
        found.map(|(_, note)| note.as_str())
    }

    /// The row whose value a worker of `kind` in `role` runs on: the role's
    /// when it has its own, else the kind's.
    fn row(&self, kind: Task, role: Task) -> Task {
        if self.owns(role) { role } else { kind }
    }
}

/// A step that closed: its handoff and the `code` workers the grant ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct StepDone {
    pub handoff: Handoff,
    /// Queued `code` workers refused because the goal became read-only.
    pub refused: Vec<WorkerId>,
}

/// What follows an orchestrator turn that ended (S4, D8).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum NextTurn {
    /// Nothing is pending (or the run waits for the user, or is over): the
    /// run settles as before.
    Settle,
    /// Turn `n` (counting the first) continues the run from its ledger.
    Continue(usize),
    /// Work is pending but `max_turns` turns were taken: the run ends.
    Capped(usize),
    /// A brief asked a third time: the run ends, naming the brief by its
    /// first worker (W8c, D4).
    Limit(WorkerId),
    /// Nothing is pending but a spawn refusal of a step gate stands, naming
    /// this step: the run stays open for the user's reply, who may lift the
    /// gates (W3, option B). The reply turn is counted here.
    Wait(Step),
    /// The turn ended with no tool call while `step` is open (or a call was
    /// written as text): the next turn opens with a re-ask, once per step.
    Reask {
        step: Step,
        written: Option<&'static str>,
    },
    /// Nothing is pending but the run applied a change and no test passed
    /// after it: the run stays open for the user's Enter or Esc (J13). It
    /// spends no turn; [`Run::hold_line`] says why.
    Hold,
}

/// What the runtime knows about how an orchestrator turn ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct TurnEnd {
    /// The turn ended in `Done`, not in an error or an interrupt.
    pub answered: bool,
    /// The coordinator tool whose call the final text wrote as JSON.
    pub written: Option<&'static str>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RunState {
    Open,
    /// A worker failed: nothing new starts until the user decides.
    Halted {
        worker: WorkerId,
        class: ErrorClass,
        text: String,
    },
    Finished,
    Cancelled,
}

/// The user's answer to a failure.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum UserChoice {
    Retry,
    /// The roster already carries the run override.
    Relaunch(Roster),
    Cancel,
}

/// Why a spawn did not create a worker.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// The brief of a `simple` worker is incomplete or names a bad path
    /// (W8b).
    Brief(BriefError),
    /// `answers` of a `simple` spawn is missing, or names what cannot be
    /// answered (W8c, D4).
    Round(RoundError),
    /// The outputs of a `simple` brief overlap a live worker's: two workers
    /// would write the same file (D10). `path` is the path as the new brief
    /// wrote it.
    Overlap {
        worker: WorkerId,
        path: String,
        /// The live worker's output that covers or is covered by `path`.
        held: String,
    },
    /// `run paused`: a failure is unresolved.
    Paused,
    Ended,
    /// The run already spawned as many workers as `max_workers` allows.
    WorkerCap(usize),
    /// `authorize` made the goal read-only: no `code` worker (S5, D15).
    ReadOnly,
    /// The menu has Write off: no `code` worker (D18). The text is
    /// [`WRITE_OFF`].
    WriteOff,
    /// A write-capable worker needs the steps before `implement` closed; the
    /// step is the first one still open (W3, D23).
    Gate(Step),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CollectError {
    Unknown,
    NotFinished,
    /// The worker ended without a result to hand over.
    Ended(WorkerStatus),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CancelOutcome {
    Cancelled,
    AlreadyEnded,
    Unknown,
}

/// What the runtime saw a running worker do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum WorkerEvent {
    /// What one turn of the worker used. Any number may come before the end;
    /// they add up.
    Usage(Usage),
    /// The last report covers only part of its turn (the engine marked it
    /// partial): the worker's usage is a floor, not a whole.
    UsageGap,
    Done {
        text: String,
    },
    Failed {
        class: ErrorClass,
        text: String,
    },
}

/// `decide` was called while no failure was pending.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct NotHalted;

/// Told to the coordinator ahead of the answer of a worker that changed no
/// file and whose reply holds tool calls written as text: ASCII and neutral,
/// and true whatever the cause. It stands outside the worker's wrapper.
const CALLS_AS_TEXT: &str = "lazarobox: this worker changed no file, and its reply holds tool calls written as text. Do not report its files as created.";

/// What lazarobox says before the result of a worker whose brief held fields
/// it does not know (W8b), outside the wrapper.
pub const EXTRA_PREFIX: &str = "lazarobox: brief extra fields: ";

/// What lazarobox says before the check of a handoff, outside the wrapper.
/// Most test commands the run keeps.
const MAX_TESTS: usize = 8;

const CHECK_PREFIX: &str = "lazarobox: handoff check: ";

/// What lazarobox says before the result of a worker that called
/// `needs_specification` (W8c), outside the wrapper: text that only says the
/// phrase does not get it.
const CLARIFIED: &str =
    "lazarobox: this worker called needs_specification; its question is in its data below.";

/// A receipt and the counts the ledger line is made of.
#[derive(Clone, Debug)]
struct Stored {
    handoff: Handoff,
    summary: receipt::Summary,
}

#[derive(Clone, Debug)]
struct Slot {
    spec: WorkerSpec,
    /// Local only refused the engine and model of `spec` (see [`Run::bar`]):
    /// a retry resolves the task again instead of running the same spec.
    barred: bool,
    status: WorkerStatus,
    started: Option<Instant>,
    result: Option<WorkerResult>,
    /// What the worker staged (S7). Kept across a retry: the staged files
    /// stay in the writer's own batch whatever the attempt.
    ledger: ChangeLedger,
    /// The commands it called that reached the user's ask (W6), kept
    /// across a retry like the ledger.
    commands: Commands,
    /// What the worker's engine reported so far, over every attempt: a failed
    /// attempt spent its tokens too.
    usage: Option<Usage>,
    /// The current attempt reported usage.
    reported: bool,
    /// Some attempt that ran ended without reporting: the sum is partial.
    gap: bool,
    /// The orchestrator's handoff for the worker, or the fallback lazarobox
    /// built (S4, D17).
    handoff: Option<Handoff>,
    /// Waiting on its own review (see [`Run::park`]): not counted as running
    /// for `max_parallel`.
    parked: bool,
    /// The current turn runs without tools: no write tool was offered to it.
    no_tools: bool,
    /// The call the worker's attempt ended on (W8c); dropped by a retry.
    closing: Option<Closing>,
    /// The clarification rounds the worker's brief had before it (W8c, D4):
    /// 0 for a fresh brief, its parent's plus one when it carried `answers`.
    /// Kept across a retry; in memory only (D26).
    round: u32,
    /// The first worker of the worker's brief, 0 for a worker with no brief.
    brief: u32,
    /// A later spawn answered this worker's clarification.
    answered: bool,
    /// The counted lines of the batches the worker's brief applied (W9, B).
    written: Written,
    /// The counts of the batch the worker proposed last, until it is applied.
    counted: Vec<(String, Count)>,
    /// The worker whose clarification this one answers: it is reopened when
    /// this one ends without completing, so the round count goes on.
    parent: Option<WorkerId>,
    /// Started by lazarobox itself (a review lens, the refuter, a
    /// correction): outside `max_workers` and with no handoff to wait for
    /// (D22), still shown with its row.
    internal: bool,
}

#[derive(Clone, Debug)]
pub struct Run {
    id: RunId,
    state: RunState,
    roster: Roster,
    /// The role notes (#765) already said in this run.
    told: Vec<String>,
    deadline: Duration,
    limits: RunLimits,
    /// What the AI menu allows the workers spawned from now on (D17): Write
    /// and Exec, everything else is the role's own.
    ceiling: FamilySet,
    /// Worker `n` is `slots[n - 1]`.
    slots: Vec<Slot>,
    /// Queued workers, in the order they started waiting.
    queue: VecDeque<WorkerId>,
    /// Failures that ended while the run was already halted, in order. Each
    /// halts the run in turn once the one before is decided.
    pending: VecDeque<WorkerId>,
    /// The workers a refused `finish` named as missing a handoff: the next
    /// one builds theirs, unless another worker ended since (D17).
    finish_warned: Vec<WorkerId>,
    /// The run was cancelled while a failure waited: the handoffs built
    /// after that are `blocked` too (D17).
    halted_at_cancel: bool,
    /// What the orchestrator said when it finished the run.
    summary: Option<String>,
    /// The orchestrator turns taken so far, the first included.
    turns: usize,
    /// The ODD steps and their handoffs (S5).
    steps: Steps,
    /// The receipts of the run's reviews, one per review (S7b, D16).
    receipts: Vec<Stored>,
    /// The feature document of a large goal, once `track` built it (S5).
    feature: Option<FeatureDoc>,
    /// The user lifted the step gates for this run (W3, D24).
    gates_lifted: bool,
    /// The last gate that refused and the step it saw; cleared when that gate
    /// passes, so the turn cap names only a gate that still stands.
    last_gate: Option<(Gate, Step)>,
    /// The step a refused spawn was waiting on: `implement` for a writer,
    /// `explore` for every other worker.
    spawn_target: Step,
    /// The steps already re-asked once (the answer gate): a user reply never
    /// clears it, so a spent step waits instead of looping.
    reasked: Vec<Step>,
    /// Counts the commands run and the batches applied, so their order is
    /// known (S4, D15).
    seq: u64,
    /// The `seq` of the last batch the user applied.
    last_apply: Option<u64>,
    /// The test commands of the run, newest last, apart from each worker's
    /// own `Commands` so a busy worker cannot push a test out.
    tests: VecDeque<(u64, Ran)>,
    /// Every path the user applied, once each.
    applied_paths: Vec<String>,
    /// The summary of a `finish` the tests gap refused, kept for the user's Enter.
    pending_summary: Option<String>,
    /// The user chose to finish with the tests gap standing.
    confirmed: bool,
}

impl Run {
    pub fn new(id: RunId, roster: Roster, deadline: Duration) -> Self {
        Self {
            id,
            state: RunState::Open,
            roster,
            told: Vec::new(),
            deadline,
            limits: RunLimits::default(),
            ceiling: FamilySet::ALL,
            slots: Vec::new(),
            queue: VecDeque::new(),
            pending: VecDeque::new(),
            finish_warned: Vec::new(),
            halted_at_cancel: false,
            summary: None,
            turns: 1,
            steps: Steps::default(),
            receipts: Vec::new(),
            feature: None,
            gates_lifted: false,
            last_gate: None,
            spawn_target: Step::Implement,
            reasked: Vec::new(),
            seq: 0,
            last_apply: None,
            tests: VecDeque::new(),
            applied_paths: Vec::new(),
            pending_summary: None,
            confirmed: false,
        }
    }

    /// Test fixture (W3): closes the steps a `code` spawn needs, granting
    /// `implement` for a small goal, so tests of workers need not hand off.
    #[cfg(test)]
    pub(crate) fn close_steps_for_tests(&mut self) {
        if self.steps.is_closed(Step::Classify) {
            return;
        }
        for step in [
            Step::Authorize,
            Step::Explore,
            Step::Resolve,
            Step::Classify,
        ] {
            let mark = match step {
                Step::Authorize => Mark::Grant(Grant::Implement),
                Step::Classify => Mark::Size(super::steps::Size::Small),
                _ => Mark::None,
            };
            let note = Judgement {
                verdict: super::ledger::Verdict::OnCourse,
                reason: "fixture".to_owned(),
                done: "fixture".to_owned(),
                left: String::new(),
                decisions: String::new(),
            };
            self.handoff_step(step, mark, note).expect("fixture step");
        }
    }

    /// Test fixture: closes `authorize` with a `read_only` grant, so a read
    /// worker may spawn and `finish` is not gated.
    #[cfg(test)]
    pub(crate) fn read_only_for_tests(&mut self) {
        let note = Judgement {
            verdict: super::ledger::Verdict::OnCourse,
            reason: "fixture".to_owned(),
            done: "fixture".to_owned(),
            left: String::new(),
            decisions: String::new(),
        };
        let grant = Mark::Grant(Grant::ReadOnly);
        self.handoff_step(Step::Authorize, grant, note)
            .expect("fixture step");
    }

    /// The user lifts both step gates for this run, all or nothing (W3, D24).
    pub fn lift_gates(&mut self) {
        self.gates_lifted = true;
        self.last_gate = None;
    }

    /// Whether the user lifted the step gates of this run.
    pub fn gates_lifted(&self) -> bool {
        self.gates_lifted
    }

    /// The orchestrator turns taken so far, the first included.
    pub fn turns(&self) -> usize {
        self.turns
    }

    /// Forgets the standing refusal: the reply turn starts clean, and a new
    /// refusal sets it again.
    pub fn forget_gate(&mut self) {
        self.last_gate = None;
    }

    /// The gate that last refused and has not passed since.
    pub fn last_gate(&self) -> Option<(Gate, Step)> {
        self.last_gate
    }

    /// Bounds the run by `limits` (at least one worker runs at a time).
    pub fn with_limits(mut self, limits: RunLimits) -> Self {
        self.limits = RunLimits {
            parallel: limits.parallel.max(1),
            ..limits
        };
        self
    }

    /// Bounds the workers spawned from now on by what the menu allows.
    pub fn with_ceiling(mut self, ceiling: FamilySet) -> Self {
        self.ceiling = ceiling;
        self
    }

    /// Takes the menu of a new request. Workers already started keep their
    /// spec (D17: running workers keep what they started with); later
    /// spawns use this one.
    pub fn set_ceiling(&mut self, ceiling: FamilySet) {
        self.ceiling = ceiling;
    }

    pub fn limits(&self) -> RunLimits {
        self.limits
    }

    pub fn id(&self) -> RunId {
        self.id
    }

    pub fn state(&self) -> &RunState {
        &self.state
    }

    /// Takes the roster of a new request. Workers already started keep their
    /// spec; later spawns use this one.
    pub fn set_roster(&mut self, roster: Roster) {
        self.roster = roster;
    }

    /// How many workers the run has spawned so far.
    pub fn worker_count(&self) -> usize {
        self.slots.len()
    }

    /// How many workers the coordinator spawned: what `max_workers` bounds.
    /// Internal workers (D22) are not counted.
    fn public_count(&self) -> usize {
        self.slots.iter().filter(|slot| !slot.internal).count()
    }

    /// Whether lazarobox started the worker itself (a review lens, the
    /// refuter, a correction).
    pub fn is_internal(&self, id: WorkerId) -> bool {
        self.slots.get(index(id)).is_some_and(|slot| slot.internal)
    }

    /// Whether the run made no worker and was not cancelled: an orchestrator
    /// turn that ends now answered in text alone (agent-orchestrator [W1]).
    pub fn undelegated(&self) -> bool {
        self.slots.is_empty()
            && self.state != RunState::Cancelled
            && self.steps.grant() != Some(Grant::ReadOnly)
    }

    /// The finish gate stands: `implement` was granted, no worker that writes
    /// was spawned and the user did not lift the gates (W3, D4).
    fn finish_gated(&self) -> bool {
        !self.gates_lifted && self.steps.grant() == Some(Grant::Implement) && !self.wrote()
    }

    /// Whether a worker that writes was ever spawned. A refused one never
    /// ran; an ended one did.
    fn wrote(&self) -> bool {
        (self.slots.iter()).any(|slot| {
            slot.status != WorkerStatus::Refused
                && slot.spec.toolset.families().contains(Family::Write)
        })
    }

    pub fn status(&self, id: WorkerId) -> Option<WorkerStatus> {
        self.slot(id).map(|slot| slot.status)
    }

    /// Local only refused the engine of worker `id`'s spec: a retry of it is
    /// resolved again on the roster, so it runs on no refused engine.
    pub fn bar(&mut self, id: WorkerId) {
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.barred = true;
        }
    }

    pub fn spec(&self, id: WorkerId) -> Option<&WorkerSpec> {
        self.slot(id).map(|slot| &slot.spec)
    }

    /// Another worker whose turn is in flight on the same local server as
    /// worker `id` (owner decision 5, design D11): the server may queue their
    /// requests. A worker counts only while it runs and is not parked, and an
    /// engine only when it is a local server that does not forward the model
    /// off the machine (an Ollama `*-cloud` model is not).
    pub fn shares_engine(&self, id: WorkerId) -> Option<WorkerId> {
        let local = |slot: &Slot| {
            slot.status == WorkerStatus::Running
                && !slot.parked
                && self
                    .roster
                    .cheap(&slot.spec.engine, slot.spec.model.as_deref())
        };
        let mine = self.slot(id).filter(|slot| local(slot))?;
        let other = |(n, slot): &(usize, &Slot)| {
            WorkerId(*n as u32 + 1) != id && local(slot) && slot.spec.engine == mine.spec.engine
        };
        let found = self.slots.iter().enumerate().find(other)?;
        Some(WorkerId(found.0 as u32 + 1))
    }

    /// Whether worker `id` is a cheap author (design D20), by the engine and
    /// model it was spawned with (or relaunched on), never the menu now: its
    /// staged change is always reviewed, with no consent ask (D21).
    pub fn cheap(&self, id: WorkerId) -> bool {
        self.spec(id)
            .is_some_and(|spec| self.roster.cheap(&spec.engine, spec.model.as_deref()))
    }

    /// The notices a review of worker `id`'s change says as it starts (D22):
    /// the row of `task` (`review`, or a judge row) as the roster resolved it
    /// against the author's spec. Empty when the row cannot run (the worker
    /// is refused, and that says so).
    pub fn review_notices(&self, id: WorkerId, task: Task) -> Vec<String> {
        let (Some(author), Availability::Ready { engine, model }) =
            (self.spec(id), self.roster.get(task))
        else {
            return Vec::new();
        };
        let author = (author.engine.as_str(), author.model.as_deref());
        let row = (engine.as_str(), model.as_deref());
        let cheap = |engine: &str, model: Option<&str>| self.roster.cheap(engine, model);
        match task {
            Task::JudgeA | Task::JudgeB => review::judge_notices(id, author, row, &cheap),
            _ => review::notices(id, author, row, &cheap),
        }
    }

    /// The engine `task` sends the diff of worker `id` to and the line that
    /// says so; `None` when the diff stays with its author.
    pub fn diff_line(&self, id: WorkerId, task: Task) -> Option<(String, String)> {
        let Availability::Ready { engine, .. } = self.roster.get(task) else {
            return None;
        };
        let line = (self.review_notices(id, task).into_iter())
            .find(|line| line.contains(review::DIFF_GOES_TO))?;
        Some((engine.clone(), line))
    }

    /// The `engine \u{203a} model` the judge of `task` (`judge-a` or `judge-b`)
    /// runs on, as the roster resolved it. `None` when it cannot run.
    pub fn judge_model(&self, task: Task) -> Option<String> {
        let Availability::Ready { engine, model } = self.roster.get(task) else {
            return None;
        };
        Some(format!(
            "{engine} \u{203a} {}",
            model.as_deref().unwrap_or("default")
        ))
    }

    /// Whether the two judges run on one model: both rows must be ready and
    /// equal. An unusable row says nothing here; its refusal line speaks. The
    /// roster holds the fallback of each row already
    /// (`AiConfig::resolve_judges`).
    pub fn judges_share_a_model(&self) -> bool {
        let (a, b) = (self.roster.get(Task::JudgeA), self.roster.get(Task::JudgeB));
        matches!(a, Availability::Ready { .. }) && a == b
    }

    /// Why the judge row of `task` cannot run; `None` when it can. A judge
    /// that cannot run is no verdict, never a worker that halts the run.
    pub fn judge_refusal(&self, task: Task) -> Option<String> {
        match self.roster.get(task) {
            Availability::Ready { .. } => None,
            Availability::Unassigned => Some(format!("no engine assigned to {}", task.id())),
            other => guidance(other),
        }
    }

    /// What the judges rule against: the goal, the closed handoffs, for a
    /// Large goal the specs of its feature document, and the repo `norms`.
    pub fn judge_standard(&self, goal: &str, norms: Vec<judge::Norm>) -> Standard {
        let specs = self.feature.as_ref().map_or(&[][..], FeatureDoc::specs);
        standard(goal, &judge::handoff_notes(&self.steps), specs, norms)
    }

    /// What worker `id` reported using so far; `None` when its engine
    /// reported nothing (shown as `n/a`, never as zero).
    pub fn usage(&self, id: WorkerId) -> Option<Usage> {
        let slot = self.slot(id)?;
        slot.usage.map(|usage| shown(usage, slot.gap))
    }

    /// Whether an attempt of worker `id` ended without reporting, so its
    /// usage covers only the attempts that did. A refused worker never ran
    /// and misses nothing; a cancelled or timed-out one does.
    pub fn usage_partial(&self, id: WorkerId) -> bool {
        self.slot(id).is_some_and(|slot| slot.gap)
    }

    /// The sum over the workers that reported; `None` when none did.
    /// The cost is left out when the sum is partial.
    pub fn total_usage(&self) -> Option<Usage> {
        let sum = self
            .slots
            .iter()
            .filter_map(|slot| slot.usage)
            .reduce(Usage::plus)?;
        Some(shown(sum, self.total_partial()))
    }

    /// Whether the run's sum misses something: a worker that has not ended,
    /// or a worker with an attempt that reported nothing.
    pub fn total_partial(&self) -> bool {
        self.slots.iter().any(|slot| {
            slot.gap || matches!(slot.status, WorkerStatus::Queued | WorkerStatus::Running)
        })
    }

    pub fn result(&self, id: WorkerId) -> Option<&WorkerResult> {
        self.slot(id)?.result.as_ref()
    }

    /// What worker `id` staged.
    pub fn ledger(&self, id: WorkerId) -> Option<&ChangeLedger> {
        self.slot(id).map(|slot| &slot.ledger)
    }

    /// What the user should be told about how worker `id` ended, when nothing
    /// else shows it (agent-orchestrator [W1]): a `code` worker that ended
    /// `done` and staged nothing, or a worker with staged paths whose batch
    /// is still unproposed. `unproposed` asks the worker's own batch and runs only
    /// when the worker has paths staged and not on disk.
    pub fn disclosure(
        &self,
        id: WorkerId,
        unproposed: impl FnOnce() -> bool,
    ) -> Option<Disclosure> {
        self.disclosures(id, unproposed).into_iter().next()
    }

    /// Every fact [`Self::disclosure`] could say: a worker that asked for a
    /// clearer brief (W8c) says so, and an unproposed batch it staged is
    /// still said beside it. An empty ledger is expected of it and silent.
    pub fn disclosures(&self, id: WorkerId, unproposed: impl FnOnce() -> bool) -> Vec<Disclosure> {
        let Some(slot) = self.slot(id) else {
            return Vec::new();
        };
        let clarified = matches!(slot.closing, Some(Closing::Clarify(_)));
        let asked = slot.status == WorkerStatus::Done && clarified;
        let mut said = Vec::new();
        if asked {
            said.push(Disclosure::NeedsSpecification { brief: slot.brief });
        }
        said.extend(
            self.silent(id, unproposed)
                .filter(|what| !asked || matches!(what, Disclosure::StagedNotProposed { .. })),
        );
        said
    }

    fn silent(&self, id: WorkerId, unproposed: impl FnOnce() -> bool) -> Option<Disclosure> {
        let slot = self.slot(id)?;
        if matches!(slot.status, WorkerStatus::Queued | WorkerStatus::Running) {
            return None;
        }
        let files = slot.ledger.pending();
        if slot.ledger.changes().is_empty() {
            let silent = slot.status == WorkerStatus::Done && slot.spec.writes();
            if !silent {
                return None;
            }
            return Some(if slot.said_calls_as_text() {
                Disclosure::ToolCallAsText
            } else {
                Disclosure::EmptyLedger
            });
        }
        (files > 0 && unproposed()).then_some(Disclosure::StagedNotProposed { files })
    }

    /// The turn of worker `id` runs without tools (agent-orchestrator,
    /// degraded turn).
    pub fn ran_without_tools(&mut self, id: WorkerId) {
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.no_tools = true;
        }
    }

    /// The host staged `change` for worker `id`.
    pub fn staged(&mut self, id: WorkerId, change: Change) {
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.ledger.staged(change);
        }
    }

    /// Worker `id` called a command that reached the user's ask, and it
    /// ended as `ran` says (W6).
    pub fn ran(&mut self, id: WorkerId, ran: Ran) {
        self.seq += 1;
        if is_test(&ran.command) {
            self.tests.push_back((self.seq, ran.clone()));
            if self.tests.len() > MAX_TESTS {
                self.tests.pop_front();
            }
        }
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.commands.ran(ran);
        }
    }

    /// Worker `id` called `needs_specification` (D3): its closing is recorded,
    /// the question cleaned to one line and capped. `false` when nothing was
    /// recorded: the worker is not running, was not offered the tool or had
    /// already closed (the first question stands).
    pub fn clarify(&mut self, id: WorkerId, what: &str) -> bool {
        let Some(slot) = self.slots.get_mut(index(id)) else {
            return false;
        };
        let offered = slot.spec.families.contains(Family::Clarify);
        if slot.status != WorkerStatus::Running || !offered || slot.closing.is_some() {
            return false;
        }
        let flat = clean(what).split_whitespace().collect::<Vec<_>>().join(" ");
        slot.closing = Some(Closing::Clarify(flat.chars().take(CLARIFY_MAX).collect()));
        true
    }

    /// The round of worker `id`'s clarification, 1 for the first of its brief
    /// (W8c), once it called `needs_specification` in this attempt.
    pub fn clarify_round(&self, id: WorkerId) -> Option<u32> {
        let slot = self.slot(id)?;
        matches!(slot.closing, Some(Closing::Clarify(_))).then_some(slot.round + 1)
    }

    /// What the handoff of worker `id` keeps of its brief's rounds (20.7).
    fn trail(&self, id: WorkerId) -> Trail {
        let Some(slot) = self.slot(id) else {
            return Trail::default();
        };
        let asked = u32::from(matches!(slot.closing, Some(Closing::Clarify(_))));
        let split = match &slot.closing {
            Some(Closing::Split(files)) => {
                let line = clean(&files.join(", "));
                line.split_whitespace().collect::<Vec<_>>().join(" ")
            }
            _ => String::new(),
        };
        Trail {
            brief: slot.brief,
            rounds: (slot.round + asked).min(ROUNDS),
            split,
            limit: asked == 1 && slot.round >= ROUNDS,
        }
    }

    /// What the turn cap adds to its line while a clarification is open:
    /// the brief and its round, or nothing.
    pub fn open_note(&self) -> String {
        let Some(id) = self.open_clarifications().into_iter().next() else {
            return String::new();
        };
        let slot = &self.slots[index(id)];
        format!(
            "; brief {} still waits for an answer (round {} of {ROUNDS})",
            slot.brief,
            (slot.round + 1).min(ROUNDS)
        )
    }

    /// The files of worker `id`'s proposed batch (`counts`, per project
    /// path) that go over the limit with what the worker already applied (W9,
    /// B), with the counted lines they would hold. Only a `simple` worker has
    /// a cap (assumption D). The counts are kept until the batch is applied.
    pub fn over_limit(&mut self, id: WorkerId, counts: &[(String, Count)]) -> Vec<(String, Count)> {
        let Some(slot) = self.slots.get_mut(index(id)) else {
            return Vec::new();
        };
        if slot.spec.task != Task::Simple {
            return Vec::new();
        }
        slot.counted = counts.to_vec();
        let each = counts.iter();
        let total = each.map(|(path, count)| (path.clone(), slot.written.with(path, *count)));
        total.filter(|(_, count)| count.over()).collect()
    }

    /// The staged `paths` that worker `id`'s brief does not list among its
    /// outputs (W9b, C). Only a `simple` worker has a brief to leave.
    pub fn outside_brief(&self, id: WorkerId, paths: &[String]) -> Vec<String> {
        let Some(slot) = self.slot(id).filter(|s| s.spec.task == Task::Simple) else {
            return Vec::new();
        };
        let listed = slot.spec.outputs().unwrap_or_default();
        let outside = paths
            .iter()
            .filter(|p| !listed.iter().any(|o| inside(p, o)));
        outside.cloned().collect()
    }

    /// Whether worker `id` ended its attempt by choosing to split.
    pub fn split_chosen(&self, id: WorkerId) -> bool {
        matches!(self.closing(id), Some(Closing::Split(_)))
    }

    /// Worker `id` chose to split its brief (W9b): `files` are the files over
    /// the limit, cleaned to one line each and capped like a clarification
    /// question. It ends the worker's writes and opens no clarification.
    /// `false` when nothing was recorded: it is not running or had closed.
    pub fn split(&mut self, id: WorkerId, files: &[String]) -> bool {
        let Some(slot) = self.slots.get_mut(index(id)) else {
            return false;
        };
        if slot.status != WorkerStatus::Running || slot.closing.is_some() {
            return false;
        }
        let one_line = |file: &String| {
            let flat = clean(file).split_whitespace().collect::<Vec<_>>().join(" ");
            flat.chars().take(CLARIFY_MAX).collect::<String>()
        };
        slot.closing = Some(Closing::Split(files.iter().map(one_line).collect()));
        slot.ledger.discard_pending();
        true
    }

    /// Whether worker `id` has called `needs_specification` in this attempt.
    pub fn clarifying(&self, id: WorkerId) -> bool {
        self.closing(id).is_some()
    }

    /// The call worker `id`'s attempt ended on, if any.
    pub fn closing(&self, id: WorkerId) -> Option<&Closing> {
        self.slot(id)?.closing.as_ref()
    }

    /// The user's batch review applied a batch holding `paths` that worker
    /// `id` proposed.
    pub fn applied(&mut self, id: WorkerId, paths: &[String]) {
        if !paths.is_empty() {
            self.seq += 1;
            self.last_apply = Some(self.seq);
            // The user's choice covered the batches before this one.
            self.confirmed = false;
            for path in paths {
                if !self.applied_paths.contains(path) {
                    self.applied_paths.push(path.clone());
                }
            }
        }
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.ledger.applied(paths);
            for (path, count) in std::mem::take(&mut slot.counted) {
                if paths.contains(&path) {
                    slot.written.add(&path, count);
                }
            }
        }
    }

    /// A running worker waits on work of its own run (its change's review):
    /// its slot goes to the next queued worker meanwhile, or that work would
    /// queue behind it for ever. `false` for a worker that is not running.
    pub fn park(&mut self, now: Instant, id: WorkerId) -> bool {
        if self.status(id) != Some(WorkerStatus::Running) {
            return false;
        }
        self.slots[index(id)].parked = true;
        self.promote(now);
        true
    }

    /// The worker is back: it holds its slot again, never queued, so the run
    /// may briefly run one over `max_parallel` until another worker ends.
    pub fn unpark(&mut self, id: WorkerId) {
        if let Some(slot) = self.slots.get_mut(index(id)) {
            slot.parked = false;
        }
    }

    /// Creates a worker. An unavailable engine still creates it, as `Refused`
    /// with the reason, and halts the run like any failure: no other engine
    /// is tried. Only a paused or ended run refuses outright.
    pub fn spawn(&mut self, now: Instant, task: Task, prompt: &str) -> Result<WorkerId, Refusal> {
        self.spawn_as(now, task, Task::role_of(task), prompt, None, true)
    }

    /// Creates a `simple` worker from its brief (W8b). A brief that is
    /// incomplete or names a bad path creates no worker and changes nothing:
    /// the run stays as it was. The worker's one message is built from the
    /// brief.
    pub fn spawn_simple(
        &mut self,
        now: Instant,
        brief: Brief,
        origin: &Path,
    ) -> Result<WorkerId, Refusal> {
        self.check_open()?;
        let brief = brief.validate(origin).map_err(Refusal::Brief)?;
        let brief = brief.relative_to(origin);
        let parent = self.check_answers(brief.answers).map_err(Refusal::Round)?;
        let prompt = brief.prompt();
        let role = Task::ImplementSimple;
        let id = self.spawn_as(now, Task::Simple, role, &prompt, Some(brief), true)?;
        // The parent's clarification is answered and the chain goes on; a
        // spawn with no `answers` starts a brief of its own.
        let (round, first) = match parent {
            Some(parent) => {
                self.slots[index(parent)].answered = true;
                (
                    self.slots[index(parent)].round + 1,
                    self.slots[index(parent)].brief,
                )
            }
            None => (0, id.0),
        };
        let slot = &mut self.slots[index(id)];
        slot.round = round;
        slot.brief = first;
        slot.parent = parent;
        // A child refused at once never ran: its parent stays open.
        if let Some(parent) = parent
            && self.slots[index(id)].status == WorkerStatus::Refused
        {
            self.slots[index(parent)].answered = false;
        }
        Ok(id)
    }

    /// The workers whose clarification is open: they ended done on a call of
    /// `needs_specification` and no spawn answered them (D4). A run that
    /// ended holds none.
    fn open_clarifications(&self) -> Vec<WorkerId> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Vec::new();
        }
        let open = |slot: &Slot| {
            let asked = matches!(slot.closing, Some(Closing::Clarify(_)));
            asked && slot.status == WorkerStatus::Done && !slot.answered
        };
        let numbered = self.slots.iter().enumerate();
        numbered
            .filter(|(_, slot)| open(slot))
            .map(|(i, _)| WorkerId(i as u32 + 1))
            .collect()
    }

    /// Checks the `answers` of a `simple` spawn against the open
    /// clarifications (D4): the worker it answers, or why it is refused.
    fn check_answers(&self, answers: Option<u32>) -> Result<Option<WorkerId>, RoundError> {
        let open = self.open_clarifications();
        let Some(n) = answers else {
            return open.first().map_or(Ok(None), |w| Err(RoundError::Open(*w)));
        };
        let id = WorkerId(n);
        let Some(slot) = self.slot(id) else {
            return Err(RoundError::Unknown(n));
        };
        if !open.contains(&id) {
            return Err(RoundError::NotAsked(n));
        }
        if slot.round >= ROUNDS {
            return Err(RoundError::Over(WorkerId(slot.brief)));
        }
        Ok(Some(id))
    }

    /// [`Self::spawn_role`] for a worker with no role but its kind.
    #[cfg(test)]
    pub fn spawn_internal(
        &mut self,
        now: Instant,
        task: Task,
        prompt: &str,
    ) -> Result<WorkerId, Refusal> {
        self.spawn_as(now, task, task, prompt, None, false)
    }

    /// A worker lazarobox starts itself (a review lens, a correction) in
    /// `role` (#765): the step gates are the coordinator's, so they do not
    /// apply (W3).
    pub fn spawn_role(
        &mut self,
        now: Instant,
        task: Task,
        role: Task,
        prompt: &str,
    ) -> Result<WorkerId, Refusal> {
        self.spawn_as(now, task, role, prompt, None, false)
    }

    /// The line that says the role of worker `id` could not run on its own
    /// model, once per line in a run.
    pub fn role_note(&mut self, id: WorkerId) -> Option<String> {
        let role = self.spec(id)?.role;
        let note = self.roster.note(role)?.to_owned();
        self.said_once(note)
    }

    /// The role notes of the roster not said yet, the coordinator's apart:
    /// the app says that one with its turn.
    pub fn role_notes(&mut self) -> Vec<String> {
        let notes: Vec<String> = (Task::ROLES.into_iter())
            .filter(|role| *role != Task::Coordinator)
            .filter_map(|role| self.roster.note(role).map(str::to_owned))
            .collect();
        notes
            .into_iter()
            .filter_map(|n| self.said_once(n))
            .collect()
    }

    fn said_once(&mut self, note: String) -> Option<String> {
        if self.told.contains(&note) {
            return None;
        }
        self.told.push(note.clone());
        Some(note)
    }

    /// A paused or ended run takes no worker.
    fn check_open(&self) -> Result<(), Refusal> {
        match self.state {
            RunState::Halted { .. } => Err(Refusal::Paused),
            RunState::Finished | RunState::Cancelled => Err(Refusal::Ended),
            RunState::Open => Ok(()),
        }
    }

    fn spawn_as(
        &mut self,
        now: Instant,
        task: Task,
        role: Task,
        prompt: &str,
        brief: Option<Brief>,
        gated: bool,
    ) -> Result<WorkerId, Refusal> {
        self.check_open()?;
        let (spec, refusal) = self.resolve(task, role, prompt, brief);
        // A read-only goal is judged by the role, before the menu: turning
        // Write on would not help. A `simple` worker with no `outputs` is no
        // writer: `resolve` already took its Write away (one rule, W8b).
        let writer = spec.toolset.families().contains(Family::Write)
            && !self.strips_tools(task, spec.outputs());
        if self.steps.read_only() && writer {
            return Err(Refusal::ReadOnly);
        }
        if gated && self.public_count() >= self.limits.workers {
            return Err(Refusal::WorkerCap(self.limits.workers));
        }
        if gated && !self.gates_lifted {
            // A writer needs every step before `implement`; any other worker
            // only needs `authorize`. Neither target has a `Locked` or
            // `NotLarge` case: only an open step in front can refuse.
            let target = if writer {
                Step::Implement
            } else {
                Step::Explore
            };
            if let Err(StepError::Order { open, .. }) = self.steps.check(target) {
                self.last_gate = Some((Gate::Spawn, open));
                self.spawn_target = target;
                return Err(Refusal::Gate(open));
            }
        }
        if writer && !spec.writes() {
            return Err(Refusal::WriteOff);
        }
        if let Some((worker, path, held)) = self.overlap(spec.outputs().unwrap_or_default()) {
            return Err(Refusal::Overlap { worker, path, held });
        }
        self.slots.push(Slot {
            spec,
            status: WorkerStatus::Queued,
            started: None,
            result: None,
            ledger: ChangeLedger::default(),
            commands: Commands::default(),
            usage: None,
            reported: false,
            gap: false,
            handoff: None,
            parked: false,
            no_tools: false,
            closing: None,
            round: 0,
            brief: 0,
            answered: false,
            parent: None,
            written: Written::default(),
            counted: Vec::new(),
            internal: !gated,
            barred: false,
        });
        let id = WorkerId(self.slots.len() as u32);
        let read_gate = self.spawn_target == Step::Explore;
        if writer || (read_gate && matches!(self.last_gate, Some((Gate::Spawn, _)))) {
            // A code worker exists, or a read worker started past a gate that
            // only waited on `authorize`: that gate stands no more.
            self.last_gate = None;
        }
        self.enqueue(now, id, refusal, false);
        self.promote(now);
        Ok(id)
    }

    /// The first live (queued or running) worker whose brief outputs overlap
    /// `outputs`, the path of `outputs` that does and the output it meets
    /// (D10). A directory covers the files under it. An ended worker blocks
    /// nothing. Paths are origin-relative (`spawn_simple` made them so). Names
    /// compare ignoring ASCII case, as on macOS and Windows: two names that
    /// differ only in case are refused on Linux too, which is accepted.
    fn overlap(&self, outputs: &[String]) -> Option<(WorkerId, String, String)> {
        let live = |s: &&Slot| matches!(s.status, WorkerStatus::Queued | WorkerStatus::Running);
        let mut held = self.slots.iter().enumerate().filter(|(_, s)| live(s));
        held.find_map(|(i, s)| {
            let mine = s.spec.outputs().unwrap_or_default();
            outputs.iter().find_map(|path| {
                let met = mine.iter().find(|m| covers(m, path))?;
                Some((WorkerId(i as u32 + 1), path.clone(), met.clone()))
            })
        })
    }

    /// A worker waits in the queue, at the back for a new one and at the
    /// front for a retried one; a refusal ends it at once.
    fn enqueue(&mut self, now: Instant, id: WorkerId, refusal: Option<String>, front: bool) {
        // A new attempt starts the clock over, so a refusal reports no time.
        self.slots[index(id)].started = None;
        // A retried child answers its parent again.
        if let Some(parent) = self.slots[index(id)].parent {
            self.slots[index(parent)].answered = true;
        }
        // A new attempt starts over, even one refused at once: the closing of
        // the last attempt must not show in `collect`.
        self.slots[index(id)].closing = None;
        // A read-only goal starts no code worker, however it got here (a
        // retry, a relaunch).
        let code = self.refuses_on_read_only(&self.slots[index(id)].spec);
        // An engine that cannot run is a setup problem; a read-only goal is not.
        let refusal = refusal
            .map(|reason| (ErrorClass::Setup, reason))
            .or_else(|| {
                (code && self.steps.read_only()).then(|| (ErrorClass::Other, READ_ONLY.to_owned()))
            });
        if let Some(error) = refusal {
            return self.end(now, id, WorkerStatus::Refused, "", Some(error));
        }
        let slot = &mut self.slots[index(id)];
        slot.result = None;
        slot.reported = false;
        slot.parked = false;
        slot.status = WorkerStatus::Queued;
        if front {
            self.queue.push_front(id);
        } else {
            self.queue.push_back(id);
        }
    }

    /// Starts queued workers, oldest first, while the run is open and a slot
    /// is free.
    fn promote(&mut self, now: Instant) {
        while self.state == RunState::Open
            && self
                .slots
                .iter()
                .filter(|s| s.status == WorkerStatus::Running && !s.parked)
                .count()
                < self.limits.parallel
        {
            let Some(next) = self.queue.pop_front() else {
                return;
            };
            // Starting is a new process: the menu is read again now, and a
            // writer that lost Write meanwhile is refused, not run bare.
            let strip = self.strips(&self.slots[index(next)].spec);
            let (ceiling, read_only) = (self.ceiling, self.steps.read_only());
            let spec = &mut self.slots[index(next)].spec;
            spec.families = Self::capped_families(spec.toolset, ceiling, (strip, read_only));
            if !strip && spec.toolset.families().contains(Family::Write) && !spec.writes() {
                let error = (ErrorClass::Setup, WRITE_OFF.to_owned());
                self.end(now, next, WorkerStatus::Refused, "", Some(error));
                continue;
            }
            let slot = &mut self.slots[index(next)];
            (slot.status, slot.started) = (WorkerStatus::Running, Some(now));
            slot.no_tools = false;
        }
    }

    /// Whether a worker of `task` starts with Write and Exec taken away
    /// instead of being refused: only a `simple` worker (owner decision
    /// 2026-11-11, option B: it keeps Read only). With a brief, it is when
    /// the brief lists no `outputs` (W8b: a writing `simple` on a read-only
    /// goal is refused instead); without one, when the goal is read-only (the
    /// W8a rule for a worker spawned from free text).
    fn strips_tools(&self, task: Task, outputs: Option<&[String]>) -> bool {
        task == Task::Simple && outputs.map_or(self.steps.read_only(), <[String]>::is_empty)
    }

    fn strips(&self, spec: &WorkerSpec) -> bool {
        self.strips_tools(spec.task, spec.outputs())
    }

    /// A toolset under the menu's ceiling, without Write and Exec when
    /// `strip`. Without the git writes (add, commit, branch delete) too when
    /// `strip` or `read_only` (#986, #973): a worker that may not write files gets
    /// no way to change the repository.
    fn capped_families(
        toolset: Toolset,
        ceiling: FamilySet,
        (strip, read_only): (bool, bool),
    ) -> FamilySet {
        let mut capped = toolset.capped(ceiling);
        if strip {
            capped = capped.without(Family::Write).without(Family::Exec);
        }
        if strip || read_only {
            capped = capped
                .without(Family::GitStage)
                .without(Family::GitBranch)
                .without(Family::GitRemote);
        }
        capped
    }

    /// Whether a read-only goal refuses the worker: it writes and its tools
    /// are not taken away. A `simple` worker queued before the goal turned
    /// read-only still holds Write until `promote` strips it, so it is
    /// exempt through [`Self::strips_tools`], the one rule.
    fn refuses_on_read_only(&self, spec: &WorkerSpec) -> bool {
        spec.writes() && !self.strips(spec)
    }

    fn resolve(
        &self,
        task: Task,
        role: Task,
        prompt: &str,
        brief: Option<Brief>,
    ) -> (WorkerSpec, Option<String>) {
        let row = self.roster.row(task, role);
        let (engine, model, refusal) = match self.roster.get(role) {
            Availability::Ready { engine, model } => (engine.clone(), model.clone(), None),
            Availability::Unassigned => (
                String::new(),
                None,
                Some(format!("no engine assigned to {}", row.id())),
            ),
            other => (String::new(), None, guidance(other)),
        };
        let strip = self.strips_tools(task, brief.as_ref().map(Brief::outputs));
        let spec = WorkerSpec {
            task,
            role,
            row,
            prompt: prompt.to_owned(),
            engine,
            model,
            toolset: Toolset::for_kind(task),
            families: Self::capped_families(
                Toolset::for_kind(task),
                self.ceiling,
                (strip, self.steps.read_only()),
            ),
            deadline: self.deadline,
            brief,
        };
        // A role that writes, under a menu that no longer allows it, is
        // refused and never run read-only without a word. `spawn` refuses it
        // first; this covers the re-resolves of a retry and a relaunch.
        let refusal = refusal.or_else(|| {
            (spec.toolset.families().contains(Family::Write) && !spec.writes() && !strip)
                .then(|| WRITE_OFF.to_owned())
        });
        (spec, refusal)
    }

    /// Applies what the runtime saw. Late events for a worker that is no
    /// longer running (cancelled, timed out) are ignored.
    pub fn on_event(&mut self, now: Instant, id: WorkerId, event: WorkerEvent) {
        if self.status(id) != Some(WorkerStatus::Running) {
            return;
        }
        match event {
            WorkerEvent::Usage(report) => {
                let slot = &mut self.slots[index(id)];
                slot.reported = true;
                slot.usage = Some(slot.usage.map_or(report, |sum| sum.plus(report)));
            }
            WorkerEvent::UsageGap => self.slots[index(id)].gap = true,
            WorkerEvent::Done { text } => self.end(now, id, WorkerStatus::Done, &text, None),
            WorkerEvent::Failed { class, text } => {
                self.end(now, id, WorkerStatus::Failed, "", Some((class, text)));
            }
        }
    }

    /// Worker `id`'s own deadline passed: its turn's clock, which stops while
    /// it waits for the user or its review (D5, D6), is the judge, never the
    /// wall time since it started. Ends it `timed_out` if it still runs.
    pub fn time_out(&mut self, now: Instant, id: WorkerId) {
        if self.status(id) == Some(WorkerStatus::Running) {
            let error = (ErrorClass::Timeout, "deadline passed".to_owned());
            self.end(now, id, WorkerStatus::TimedOut, "", Some(error));
        }
    }

    /// The status of each id. While a failure is unresolved every id answers
    /// `awaiting_user`, without the error text.
    pub fn wait_report(&self, ids: &[WorkerId]) -> Vec<(WorkerId, &'static str)> {
        let halted = matches!(self.state, RunState::Halted { .. });
        ids.iter()
            .map(|&id| {
                let label = match (halted, self.status(id)) {
                    (true, _) => "awaiting_user",
                    (false, Some(status)) => status.label(),
                    (false, None) => "unknown",
                };
                (id, label)
            })
            .collect()
    }

    /// The final text of a finished worker.
    pub fn collect(&self, id: WorkerId) -> Result<&str, CollectError> {
        let slot = self.slot(id).ok_or(CollectError::Unknown)?;
        let result = slot.result.as_ref().ok_or(CollectError::NotFinished)?;
        match result.status {
            WorkerStatus::Done => Ok(&result.text),
            status => Err(CollectError::Ended(status)),
        }
    }

    /// [`collect`](Self::collect) as the orchestrator receives it: cleaned,
    /// capped and wrapped as untrusted data under a nonce derived from
    /// `nonce_bytes`. The bytes MUST come from the OS CSPRNG on every call and
    /// never be reused or shown to the worker, or its text could forge the
    /// closing tag. A worker that staged files has its `files changed`
    /// ledger first, inside the wrapper: its paths are the worker's names.
    /// Anything before the wrapper is lazarobox's own word, never the
    /// worker's.
    pub fn collect_wrapped(
        &self,
        nonce_bytes: [u8; 8],
        id: WorkerId,
    ) -> Result<String, CollectError> {
        let nonce = label::nonce_from(nonce_bytes);
        let text = self.collect(id)?;
        // The ledger comes first, so the cap on a long answer never hides
        // it, then the commands the worker ran (W6), then its text.
        let ledger = self.ledger(id).and_then(ChangeLedger::render);
        let commands = self.slot(id).and_then(|slot| slot.commands.render());
        let asked = self.slot(id).and_then(|slot| match slot.closing.as_ref() {
            Some(Closing::Clarify(what)) => Some(format!("needs specification: {what}")),
            Some(Closing::Split(files)) => {
                Some(format!("split chosen: {} (discarded)", files.join(", ")))
            }
            _ => None,
        });
        let called = asked.is_some();
        let body: Vec<&str> = [
            asked.as_deref(),
            ledger.as_deref(),
            commands.as_deref(),
            Some(text),
        ]
        .into_iter()
        .flatten()
        .collect();
        let wrapped = label::wrap(&nonce, &body.join("\n\n"));
        // How its commands ended is lazarobox's own word, outside the
        // wrapper, so the worker's text cannot pass for it (W6).
        let record = self.slot(id).and_then(|slot| slot.commands.attested());
        let wrapped = match record {
            Some(record) => format!("{record}\n\n{wrapped}"),
            None => wrapped,
        };
        // lazarobox's own word, outside the worker's wrapper: the worker
        // cannot forge it, and the coordinator must not claim files exist.
        let wrapped = match self.brief_extra(id) {
            Some(names) => format!("{EXTRA_PREFIX}{names}\n\n{wrapped}"),
            None => wrapped,
        };
        let wrapped = if called {
            format!("{CLARIFIED}\n\n{wrapped}")
        } else {
            wrapped
        };
        let said = self.slot(id).is_some_and(Slot::said_calls_as_text);
        let wrapped = if said {
            format!("{CALLS_AS_TEXT}\n\n{wrapped}")
        } else {
            wrapped
        };
        // The same for the check of its handoff (W4): app evidence, built
        // from the stored claims and the ledger, never from the worker's text.
        let lines = self
            .audit(id)
            .map(|audit| audit.lines())
            .unwrap_or_default();
        Ok(if lines.is_empty() {
            wrapped
        } else {
            format!("{CHECK_PREFIX}{}\n\n{wrapped}", lines.join("; "))
        })
    }

    /// The names of the extra fields of worker `id`'s brief, `None` when it
    /// had none (W8b).
    pub fn brief_extra(&self, id: WorkerId) -> Option<String> {
        let brief = self.slot(id)?.spec.brief.as_ref()?;
        (!brief.extra.is_empty()).then(|| brief.extra_names())
    }

    /// The claim check of worker `id`'s stored handoff, against its ledger as
    /// it is now.
    pub fn audit(&self, id: WorkerId) -> Option<Audit> {
        let slot = self.slot(id)?;
        let handoff = slot.handoff.as_ref()?;
        let audit = handoff.audit.as_ref()?;
        Some(audit.recheck(slot.writer_ledger(), handoff.verdict))
    }

    /// The handoff stored for worker `id`, the orchestrator's or a fallback.
    pub fn stored_handoff(&self, id: WorkerId) -> Option<&Handoff> {
        self.slot(id)?.handoff.as_ref()
    }

    /// The worker whose unresolved failure forces every verdict to
    /// `blocked`; `None` when the run is not halted.
    pub fn forced_by(&self) -> Option<WorkerId> {
        match &self.state {
            RunState::Halted { worker, .. } => Some(*worker),
            _ => None,
        }
    }

    /// Stores the orchestrator's handoff for the ended worker `id`, replacing
    /// an earlier one. The facts come from the run; the verdict is `blocked`
    /// while a failure is unresolved (D17).
    pub fn handoff(&mut self, id: WorkerId, note: Judgement) -> Result<Handoff, HandoffError> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Err(HandoffError::Ended);
        }
        let slot = self.slot(id).ok_or(HandoffError::Unknown)?;
        if matches!(slot.status, WorkerStatus::Queued | WorkerStatus::Running) {
            return Err(HandoffError::NotFinished);
        }
        let handoff = Handoff::of(self.facts(id), note, self.forced_by().is_some());
        self.slots[index(id)].handoff = Some(handoff.clone());
        Ok(handoff)
    }

    /// Stores the receipt of a review of worker `ev.worker`'s change: built
    /// from the review, never from the model; the same review again (a path
    /// found late) replaces it. The facts are the reviewed worker's.
    pub fn receipt(&mut self, ev: &Evidence) -> Result<Handoff, HandoffError> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Err(HandoffError::Ended);
        }
        self.slot(ev.worker).ok_or(HandoffError::Unknown)?;
        let facts = Facts {
            unit: Unit::Receipt(ev.worker, ev.n),
            ..self.facts(ev.worker)
        };
        let handoff = Handoff::of(facts, receipt::judgement(ev), self.forced_by().is_some());
        let stored = Stored {
            handoff: handoff.clone(),
            summary: receipt::summary(ev),
        };
        match self
            .receipts
            .iter_mut()
            .find(|s| s.handoff.unit == handoff.unit)
        {
            Some(known) => *known = stored,
            None => self.receipts.push(stored),
        }
        Ok(handoff)
    }

    /// The receipt line of a ledger: the reviews, those not reviewed and the
    /// blockers open, and the shorter count for a ledger at its bound.
    fn reviews_lines(&self) -> (String, String) {
        let count = self.receipts.len();
        if count == 0 {
            return (String::new(), String::new());
        }
        let unreviewed = self.receipts.iter().filter(|s| !s.summary.reviewed).count();
        let open: usize = self.receipts.iter().map(|s| s.summary.open).sum();
        (
            format!("Reviews: {count} ({unreviewed} not reviewed, {open} blockers open)"),
            format!("Reviews: {count}"),
        )
    }

    fn facts(&self, id: WorkerId) -> Facts {
        let slot = &self.slots[index(id)];
        Facts {
            run: self.id,
            unit: Unit::Worker(id),
            kind: slot.spec.task,
            engine: slot.spec.engine.clone(),
            model: slot.spec.model.clone(),
            status: slot.status,
            ledger: slot.writer_ledger().cloned(),
            prior: slot.handoff.as_ref().and_then(|h| h.audit.clone()),
            extra: slot
                .spec
                .brief
                .as_ref()
                .map(Brief::extra_names)
                .unwrap_or_default(),
            clarification: match &slot.closing {
                Some(Closing::Clarify(what)) => what.clone(),
                _ => String::new(),
            },
            trail: self.trail(id),
        }
    }

    pub fn steps(&self) -> &Steps {
        &self.steps
    }

    #[cfg(test)]
    pub(super) fn steps_mut(&mut self) -> &mut Steps {
        &mut self.steps
    }

    /// Stores the orchestrator's handoff for `step` and closes it. Refused
    /// out of order, or once the run is over; nothing is stored then. A
    /// closed step may be handed off again: the record is replaced. The
    /// orchestrator that writes it is the run's `orchestrate` engine.
    pub fn handoff_step(
        &mut self,
        step: Step,
        mark: Mark,
        note: Judgement,
    ) -> Result<StepDone, StepError> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Err(StepError::Ended);
        }
        self.steps.check(step)?;
        self.steps.check_mark(step, mark)?;
        if matches!(step, Step::Implement | Step::Close) && self.finish_gated() {
            self.last_gate = Some((Gate::Finish, Step::Implement));
            return Err(StepError::Gate);
        }
        if step == Step::Classify && note.reason.trim().is_empty() {
            return Err(StepError::NoReason);
        }
        let narrows = mark == Mark::Grant(Grant::ReadOnly) && !self.steps.read_only();
        if narrows {
            // A code worker that runs would keep writing: cancel it first.
            if let Some(id) = self.ids(WorkerStatus::Running, |s| s.spec.writes()).first() {
                return Err(StepError::CodeRunning(*id));
            }
        }
        if step == Step::Track && self.feature.is_none() {
            return Err(StepError::Doc(FeatureError::NoDocument));
        }
        Ok(self.close_step(step, mark, note, narrows))
    }

    /// Records and closes a step already checked. `narrows`: the goal just
    /// became read-only, so the queued `code` workers end refused.
    fn close_step(&mut self, step: Step, mark: Mark, note: Judgement, narrows: bool) -> StepDone {
        let (engine, model) = match self.roster.get(Task::Coordinator) {
            Availability::Ready { engine, model } => (engine.clone(), model.clone()),
            _ => (String::new(), None),
        };
        let facts = Facts {
            run: self.id,
            unit: Unit::Step(step),
            kind: Task::Orchestrate,
            engine,
            model,
            status: WorkerStatus::Done,
            ledger: None,
            prior: None,
            extra: String::new(),
            clarification: String::new(),
            trail: Trail::default(),
        };
        // A step closes even while the run is halted, its verdict forced to
        // `blocked`: the same rule as a worker's handoff (D17).
        let handoff = Handoff::of(facts, note, self.forced_by().is_some());
        self.steps.record(step, handoff.clone());
        // Checked and recorded just above: closing cannot be refused.
        let _ = self.steps.close(step, mark);
        let refused = if narrows {
            self.refuse_queued_code()
        } else {
            Vec::new()
        };
        // The spawn gate that last refused now stands at the next open step,
        // or no longer stands: the turn cap names only what is true.
        if matches!(self.last_gate, Some((Gate::Spawn, _))) {
            self.last_gate = match self.steps.check(self.spawn_target) {
                Err(StepError::Order { open, .. }) => Some((Gate::Spawn, open)),
                _ => None,
            };
        }
        StepDone { handoff, refused }
    }

    /// Builds the feature document of `goal` and closes `track` with it: the
    /// handoff of the step and the document, which the app stores under its
    /// own key. One per run; later changes are corrections. It takes the same
    /// checks as any step handoff: the run is open and `track` is next.
    pub fn feature_build(
        &mut self,
        goal: &str,
        specs: &[String],
        tasks: &[String],
        note: Judgement,
    ) -> Result<(Handoff, FeatureDoc), StepError> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Err(StepError::Ended);
        }
        if self.feature.is_some() {
            return Err(StepError::Doc(FeatureError::Exists));
        }
        self.steps.check(Step::Track)?;
        let doc = FeatureDoc::build(self.id, goal, specs, tasks).map_err(StepError::Doc)?;
        let done = self.close_step(Step::Track, Mark::None, note, false);
        self.feature = Some(doc.clone());
        Ok((done.handoff, doc))
    }

    /// A user correction of the feature document (S5): the log gains it and
    /// one requirement is rewritten.
    pub fn feature_correct(
        &mut self,
        spec: &str,
        text: &str,
        correction: &str,
    ) -> Result<FeatureDoc, StepError> {
        if matches!(self.state, RunState::Finished | RunState::Cancelled) {
            return Err(StepError::Ended);
        }
        let doc = self
            .feature
            .as_mut()
            .ok_or(StepError::Doc(FeatureError::NoDocument))?;
        doc.correct(spec, text, correction)
            .map_err(StepError::Doc)?;
        Ok(doc.clone())
    }

    /// Ends the queued `code` workers as refused (the goal became read-only).
    /// No halt: nothing failed, and the user has nothing to decide.
    fn refuse_queued_code(&mut self) -> Vec<WorkerId> {
        let queued: Vec<_> = self.queue.iter().copied().collect();
        let code: Vec<_> = queued
            .into_iter()
            .filter(|id| self.refuses_on_read_only(&self.slots[index(*id)].spec))
            .collect();
        for id in &code {
            let slot = &mut self.slots[index(*id)];
            slot.status = WorkerStatus::Refused;
            slot.result = Some(WorkerResult {
                status: WorkerStatus::Refused,
                text: String::new(),
                elapsed: Duration::ZERO,
                error: Some((ErrorClass::Other, READ_ONLY.to_owned())),
                engine: slot.spec.engine.clone(),
                model: slot.spec.model.clone(),
                usage: slot.usage.map(|usage| shown(usage, slot.gap)),
            });
        }
        self.queue.retain(|queued| !code.contains(queued));
        code
    }

    /// The workers that ended and have no handoff, oldest first.
    fn without_handoff(&self) -> Vec<WorkerId> {
        let numbered = self.slots.iter().enumerate();
        numbered
            .filter(|(_, slot)| {
                slot.handoff.is_none()
                    && !slot.internal
                    && !matches!(slot.status, WorkerStatus::Queued | WorkerStatus::Running)
            })
            .map(|(i, _)| WorkerId(i as u32 + 1))
            .collect()
    }

    /// Builds and stores the handoff of every ended worker that has none
    /// (`unknown`, or `blocked` while halted; never worker text) and returns
    /// them. For `finish`, the turn cap, a cancel and an expiry.
    pub fn fallbacks(&mut self) -> Vec<Handoff> {
        let blocked = self.forced_by().is_some() || self.halted_at_cancel;
        let built: Vec<_> = self
            .without_handoff()
            .into_iter()
            .map(|id| (id, Handoff::fallback(self.facts(id), blocked)))
            .collect();
        for (id, handoff) in &built {
            self.slots[index(*id)].handoff = Some(handoff.clone());
        }
        built.into_iter().map(|(_, handoff)| handoff).collect()
    }

    /// The orchestrator is done. Refused while a failure waits for the user
    /// or a worker is queued or running; the first time handoffs are
    /// missing it is refused naming them, and the next one builds them,
    /// keeps `summary` and finishes the run. Returns the handoffs it built.
    pub fn finish(&mut self, summary: &str) -> Result<Vec<Handoff>, FinishError> {
        match self.state {
            RunState::Finished | RunState::Cancelled => return Err(FinishError::Ended),
            RunState::Halted { .. } => return Err(FinishError::Paused),
            RunState::Open => {}
        }
        // A run granted `implement` is not done before a code worker ran. A
        // spawn that was refused made no slot, so it does not count (W3).
        if self.finish_gated() {
            self.last_gate = Some((Gate::Finish, Step::Implement));
            return Err(FinishError::Gate);
        }
        let live = self.ids(WorkerStatus::Queued, |_| true);
        let live = [live, self.ids(WorkerStatus::Running, |_| true)].concat();
        if !live.is_empty() {
            return Err(FinishError::Live(live));
        }
        let missing = self.without_handoff();
        if missing.iter().any(|id| !self.finish_warned.contains(id)) {
            self.finish_warned.extend(missing.iter().copied());
            return Err(FinishError::Missing(missing));
        }
        if let Some(line) = self.hold_line() {
            self.pending_summary = Some(summary.to_owned());
            return Err(FinishError::Evidence(line));
        }
        let built = self.fallbacks();
        self.summary = Some(summary.to_owned());
        self.state = RunState::Finished;
        Ok(built)
    }

    fn tests_evidence(&self) -> Tests {
        tests_of(self.last_apply, &self.tests, &self.applied_paths)
    }

    /// The line that holds the close while a batch was applied and no test
    /// passed after it, with the two keys; `None` when nothing holds it or the
    /// user finished anyway (J13, J15).
    pub fn hold_line(&self) -> Option<String> {
        let hold = self.tests_evidence().hold().filter(|_| !self.confirmed)?;
        Some(format!("{hold} \u{b7} {CLOSE_KEYS}"))
    }

    /// The user pressed Enter on the held close: the run finishes anyway.
    /// Returns the summary the refused `finish` kept.
    pub fn confirm_close(&mut self) -> Option<String> {
        self.confirmed = true;
        self.pending_summary.take()
    }

    /// The close the user confirmed did not finish the run: it holds again.
    pub fn unconfirm_close(&mut self) {
        self.confirmed = false;
    }

    /// The tests line of the close report: a pass, the docs-only exemption,
    /// or what the user finished without. `None` when nothing was applied.
    pub fn tests_note(&self) -> Option<String> {
        self.tests_evidence().note(self.confirmed)
    }

    /// The orchestrator turn ended. A run still `Open` with a worker queued or
    /// running, or a finished worker with no handoff, continues in a new turn
    /// until `max_turns` turns were taken (D8); the turn is counted here.
    #[cfg(test)]
    pub fn next_turn(&mut self) -> NextTurn {
        self.next_turn_after(TurnEnd::default())
    }

    /// [`Run::next_turn`] with how the turn ended, for the answer gate.
    pub fn next_turn_after(&mut self, end: TurnEnd) -> NextTurn {
        // The answer gate is recomputed at every turn end: it stands only
        // while a gap does.
        if matches!(self.last_gate, Some((Gate::Answer, _))) {
            self.last_gate = None;
        }
        // A brief that asked a third time ends the run (D4).
        let third = self.slots.iter().find(|slot| {
            let asked = matches!(slot.closing, Some(Closing::Clarify(_)));
            asked && slot.status == WorkerStatus::Done && slot.round >= ROUNDS
        });
        if self.state == RunState::Open
            && let Some(slot) = third
        {
            return NextTurn::Limit(WorkerId(slot.brief));
        }
        let live = [WorkerStatus::Queued, WorkerStatus::Running]
            .iter()
            .any(|status| !self.ids(*status, |_| true).is_empty());
        let pending = live || !self.without_handoff().is_empty();
        if self.state == RunState::Open
            && !pending
            && let Some((Gate::Spawn, step)) = self.last_gate
        {
            if self.turns >= self.limits.turns {
                return NextTurn::Capped(self.turns);
            }
            self.turns += 1;
            return NextTurn::Wait(step);
        }
        if self.state == RunState::Open
            && !pending
            && !self.gates_lifted
            && end.answered
            && let Some(step) = self.answer_gap(end.written)
        {
            self.last_gate = Some((Gate::Answer, step));
            if self.turns >= self.limits.turns {
                return NextTurn::Capped(self.turns);
            }
            self.turns += 1;
            if self.reasked.contains(&step) {
                return NextTurn::Wait(step);
            }
            self.reasked.push(step);
            return NextTurn::Reask {
                step,
                written: end.written,
            };
        }
        if self.state == RunState::Open && !pending && self.hold_line().is_some() {
            return NextTurn::Hold;
        }
        if self.state != RunState::Open || !pending {
            return NextTurn::Settle;
        }
        if self.turns >= self.limits.turns {
            return NextTurn::Capped(self.turns);
        }
        self.turns += 1;
        NextTurn::Continue(self.turns)
    }

    /// The step a turn that ended with no tool call stopped before: none
    /// when the answer is allowed. A written call is never an answer.
    fn answer_gap(&self, written: Option<&str>) -> Option<Step> {
        let open = self.steps.next_open();
        match self.steps.grant() {
            None => Some(Step::Authorize),
            Some(Grant::Implement) if !self.wrote() && open.is_some() => open,
            _ => written.map(|_| open.unwrap_or(Step::Close)),
        }
    }

    /// The text the next turn opens with and the pane's line for a re-ask of
    /// `step`. The step sentence is left out when only a written call stops
    /// the turn.
    pub fn reask_texts(&self, step: Step, written: Option<&str>) -> (String, String) {
        let gap = (self.answer_gap(None) == Some(step)).then_some(step);
        let text = answer_text(gap, &self.steps.closed_steps(), written);
        (text, answer_line(gap, written))
    }

    /// What the orchestrator said when it finished the run.
    pub fn summary(&self) -> Option<&str> {
        self.summary.as_deref()
    }

    /// The ledger of the run under `goal`: a row per worker.
    pub fn run_ledger(&self, goal: &str) -> Ledger {
        let rows = self.slots.iter().enumerate().map(|(i, slot)| {
            let id = WorkerId(i as u32 + 1);
            let row = Row::new(id, slot.spec.task, slot.status, slot.handoff.as_ref());
            let row = if slot.internal { row.internal() } else { row };
            row.flagged(self.audit(id).map(|a| a.flags()).unwrap_or_default())
        });
        let feature = self.feature.as_ref();
        let (reviews, reviews_short) = self.reviews_lines();
        Ledger::new(goal, rows.collect())
            .with_reviews(reviews, reviews_short)
            .with_steps(self.steps.line(), self.steps.short_line())
            .with_feature(
                feature
                    .map(FeatureDoc::render_for_ledger)
                    .unwrap_or_default(),
                feature.map(FeatureDoc::short_line).unwrap_or_default(),
            )
    }

    /// Cancels one worker. Its slot goes to the next queued worker.
    pub fn cancel(&mut self, now: Instant, id: WorkerId) -> CancelOutcome {
        match self.status(id) {
            None => CancelOutcome::Unknown,
            Some(WorkerStatus::Queued | WorkerStatus::Running) => {
                self.end(now, id, WorkerStatus::Cancelled, "", None);
                CancelOutcome::Cancelled
            }
            Some(_) => CancelOutcome::AlreadyEnded,
        }
    }

    /// Applies the user's answer to a failure. Returns the workers the
    /// runtime must kill (`Cancel` only); after a retry it reads `status`.
    pub fn decide(&mut self, now: Instant, choice: UserChoice) -> Result<Vec<WorkerId>, NotHalted> {
        let RunState::Halted { worker, .. } = self.state else {
            return Err(NotHalted);
        };
        // A retry or relaunch only runs while the run is halted, and a halted
        // run takes no new worker (`check_open`), so nothing can have taken
        // this worker's outputs meanwhile: overlap is not re-checked.
        let reresolve = match choice {
            UserChoice::Cancel => return Ok(self.cancel_run(now)),
            UserChoice::Retry => false,
            UserChoice::Relaunch(roster) => {
                self.roster = roster;
                true
            }
        };
        let others = if reresolve {
            self.reresolve_queued(now, worker)
        } else {
            0
        };
        let slot = &self.slots[index(worker)];
        // A refused worker has no engine to reuse: it is resolved again.
        let barred = slot.barred;
        let refusal = if reresolve || barred || slot.status == WorkerStatus::Refused {
            let (task, role) = (slot.spec.task, slot.spec.role);
            let prompt = slot.spec.prompt.clone();
            let (spec, refusal) = self.resolve(task, role, &prompt, slot.spec.brief.clone());
            self.slots[index(worker)].spec = spec;
            self.slots[index(worker)].barred = false;
            // The queued workers refused with it are one failure, said once.
            refusal.map(|reason| match others {
                0 => reason,
                n => format!("{} workers refused: {reason}", n + 1),
            })
        } else {
            // A retry is a new process: the spec is capped by the menu as it
            // is now, and a writer that lost Write is refused, not run bare.
            let strip = self.strips(&self.slots[index(worker)].spec);
            let (ceiling, read_only) = (self.ceiling, self.steps.read_only());
            let spec = &mut self.slots[index(worker)].spec;
            spec.families = Self::capped_families(spec.toolset, ceiling, (strip, read_only));
            (!strip && spec.toolset.families().contains(Family::Write) && !spec.writes())
                .then(|| WRITE_OFF.to_owned())
        };
        // The run stays halted while the worker is queued again, so a refusal
        // lands in `pending` like any other late failure.
        self.enqueue(now, worker, refusal, true);
        self.reopen(now);
        Ok(Vec::new())
    }

    /// The queued workers of `failed`'s task take the roster of a relaunch,
    /// so a run override reaches workers spawned before it; an engine that
    /// cannot run refuses them like the relaunched worker, and they add no
    /// halt of their own: the caller reports the group once, with the count
    /// this returns. Only `Queued` workers of that task: one that is already
    /// `Refused` or in the `pending` list keeps the spec it was spawned with
    /// (a `Running` worker of the task keeps the spec it started with).
    /// `decide` replaces the whole roster: queued workers of OTHER tasks keep
    /// the spec they were spawned with, while later spawns use the new roster.
    fn reresolve_queued(&mut self, now: Instant, failed: WorkerId) -> usize {
        let row = self.slots[index(failed)].spec.row;
        let queued: Vec<WorkerId> = self.queue.iter().copied().collect();
        let mut refused = Vec::new();
        for id in queued {
            let slot = &self.slots[index(id)];
            if slot.spec.row != row {
                continue;
            }
            let spec = &slot.spec;
            let (spec, refusal) = self.resolve(
                spec.task,
                spec.role,
                &spec.prompt.clone(),
                spec.brief.clone(),
            );
            self.slots[index(id)].spec = spec;
            if let Some(reason) = refusal {
                self.enqueue(now, id, Some(reason), false);
                refused.push(id);
            }
        }
        self.pending.retain(|id| !refused.contains(id));
        refused.len()
    }

    /// After a decision: halts again on the oldest unresolved failure, else
    /// opens the run and hands out the free slots.
    fn reopen(&mut self, now: Instant) {
        if let Some(next) = self.pending.pop_front() {
            let (class, text) = self.slots[index(next)]
                .result
                .as_ref()
                .and_then(|result| result.error.clone())
                .unwrap_or((ErrorClass::Other, String::new()));
            self.state = RunState::Halted {
                worker: next,
                class,
                text,
            };
        } else {
            self.state = RunState::Open;
            self.promote(now);
        }
    }

    /// Cancels the whole run (Ctrl+C, the user's cancel, a replaced or
    /// quitting run): its running and queued workers end `cancelled`. Returns
    /// the running ones, whose processes the runtime must kill.
    pub fn cancel_run(&mut self, now: Instant) -> Vec<WorkerId> {
        let running = self.ids(WorkerStatus::Running, |_| true);
        self.halted_at_cancel |= self.forced_by().is_some();
        self.state = RunState::Cancelled;
        self.pending.clear();
        for id in running
            .iter()
            .chain(&self.ids(WorkerStatus::Queued, |_| true))
        {
            self.end(now, *id, WorkerStatus::Cancelled, "", None);
        }
        running
    }

    /// Ends a worker. An error halts an open run (the siblings carry on) or,
    /// when already halted, waits its turn in `pending`; otherwise an open
    /// run hands the free slot on.
    fn end(
        &mut self,
        now: Instant,
        id: WorkerId,
        status: WorkerStatus,
        text: &str,
        error: Option<(ErrorClass, String)>,
    ) {
        let slot = &mut self.slots[index(id)];
        slot.gap |= status != WorkerStatus::Refused && !slot.reported;
        slot.status = status;
        slot.result = Some(WorkerResult {
            status,
            text: text.to_owned(),
            elapsed: slot
                .started
                .map_or(Duration::ZERO, |at| now.saturating_duration_since(at)),
            error: error.clone(),
            engine: slot.spec.engine.clone(),
            model: slot.spec.model.clone(),
            usage: slot.usage.map(|usage| shown(usage, slot.gap)),
        });
        self.queue.retain(|queued| *queued != id);
        // An answering child that did not complete leaves its parent's
        // question open: the next spawn must answer it again (D4).
        if status != WorkerStatus::Done
            && let Some(parent) = self.slots[index(id)].parent
        {
            self.slots[index(parent)].answered = false;
        }
        match (&self.state, error) {
            (RunState::Open, Some((class, text))) => {
                self.state = RunState::Halted {
                    worker: id,
                    class,
                    text,
                };
            }
            (RunState::Halted { .. }, Some(_)) => self.pending.push_back(id),
            _ => self.promote(now),
        }
    }

    fn slot(&self, id: WorkerId) -> Option<&Slot> {
        self.slots.get(index(id))
    }

    fn ids(&self, status: WorkerStatus, keep: impl Fn(&Slot) -> bool) -> Vec<WorkerId> {
        let numbered = self.slots.iter().enumerate();
        numbered
            .filter(|(_, slot)| slot.status == status && keep(slot))
            .map(|(i, _)| WorkerId(i as u32 + 1))
            .collect()
    }
}

impl Slot {
    /// The ledger of a worker whose role can write; the claim check needs it.
    fn writer_ledger(&self) -> Option<&ChangeLedger> {
        (self.spec.toolset.families().contains(Family::Write)).then_some(&self.ledger)
    }

    /// The worker ended `done` with a write tool offered and nothing staged,
    /// and its answer holds a call to a write tool written as text.
    fn said_calls_as_text(&self) -> bool {
        self.status == WorkerStatus::Done
            && !self.no_tools
            && self.spec.writes()
            && self.ledger.changes().is_empty()
            && self.result.as_ref().is_some_and(|result| {
                textcall::mentions_call(&result.text, &textcall::write_tool_names())
            })
    }
}

/// A sum as it is shown: with no cost when it is partial, because a total
/// that misses a report must not read as the whole.
fn shown(usage: Usage, partial: bool) -> Usage {
    Usage {
        cost_micros: usage.cost_micros.filter(|_| !partial),
        ..usage
    }
}

/// The components of a path, without empty ones or `.`.
fn parts(path: &str) -> Vec<String> {
    let parts = path.split('/').filter(|c| !c.is_empty() && *c != ".");
    parts.map(str::to_owned).collect()
}

/// Whether `path` is `output` or lies under it, comparing components
/// ignoring ASCII case. `.` (the project root) holds every path.
fn inside(path: &str, output: &str) -> bool {
    let (long, short) = (parts(path), parts(output));
    long.len() >= short.len() && (long.iter().zip(&short)).all(|(x, y)| x.eq_ignore_ascii_case(y))
}

/// Whether one of two output paths is the other or a directory above it.
fn covers(a: &str, b: &str) -> bool {
    inside(a, b) || inside(b, a)
}

/// Worker ids start at 1; id 0 maps to no slot.
fn index(id: WorkerId) -> usize {
    (id.0 as usize).wrapping_sub(1)
}
