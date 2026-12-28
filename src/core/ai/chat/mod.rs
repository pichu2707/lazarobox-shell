//! The AI chat core. Pure: no IO lives here.
//!
//! A `ChatState` is the conversation of one chat pane: its transcript, the
//! turn in flight and the cwd the pane was opened from.

pub mod adapters;
pub mod applied;
pub mod approval;
#[cfg(test)]
mod approval_batch_tests;
pub mod approval_rows;
#[cfg(test)]
mod approval_y_tests;
pub mod auto_apply;
pub mod block;
pub mod budget;
pub mod claude;
pub mod cli;
pub mod codex;
pub mod compact;
pub mod composer;
pub mod copy;
pub mod cost_view;
pub mod dashboard;
pub mod digest;
pub mod engine;
pub mod fit;
pub mod folder;
pub mod folder_picker;
pub mod gemini;
pub mod guidance;
pub mod history;
pub mod leaked_thinking;
pub mod list;
mod local_memory;
pub mod memory;
pub mod memory_view;
pub mod model_profiles;
pub mod next_step;
pub mod note;
pub mod notify;
pub mod opencode;
pub mod prompts;
pub mod provider;
pub mod remote_ask;
pub mod review;
pub mod review_view;
pub mod run_trace;
pub mod step_check;
pub mod store;
pub mod stream;
pub mod streams;
pub mod summary;
pub mod tag_editor;
pub mod tags;
pub mod text_call;
pub mod tool;
pub mod tool_use;
pub mod transcript;
pub mod usage;
pub mod usage_fmt;
pub mod usage_view;
pub mod wait_line;
pub mod workspace;
pub mod wrap;
pub mod yank;

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use crate::core::{
    ai::{
        agents::{AgentKey, AgentSnap, AgentState, AskRef},
        config::{ApprovalMode, Assignment, Profile, Task},
        loadout::{LoadoutRef, context::ContextReport},
        orchestra::{
            RunId, WorkerId, WorkerKey,
            event::{Continuation, WorkerRow},
            overrides::{FailurePicker, RunOverrides},
            steps::{Gate, Step},
            worker::{ErrorClass, WorkerStatus},
        },
        tools::{issue_draft::IssueDraft, stage::BatchId},
    },
    layout::PaneId,
};
/// Why a resumed conversation opens blocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockWhy {
    /// Its marker row is stored: GitHub text was read.
    Marker,
    /// Rows of a role this build does not know: nothing says what they hold.
    NewerRows,
}

use composer::Composer;
use engine::{Availability, CallId, ChatError, ChatMessage, ChatRequest, Role, StreamEvent, Tools};
use prompts::Resolved;
use transcript::{LineCache, Scroll};
use usage_fmt::grouped;

/// A worker failure that halted the pane's run, until the user answers it
/// (agent-orchestrator, Failure stops the run): the error as it came, only
/// sanitized and capped by the pipe, never replaced by a generic text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OrchAlert {
    pub run: RunId,
    pub worker: WorkerId,
    pub class: ErrorClass,
    pub text: String,
}

/// The step gate refusal the `Enter gates off` key can lift (agent-
/// orchestrator [W3], D24): the gate and the step it saw, in the run it
/// refused in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GateOffer {
    pub run: RunId,
    pub gate: Gate,
    pub step: Step,
}

/// The held close of a run the `Enter finish anyway` key can end (S4, J13).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CloseOffer {
    pub run: RunId,
}

/// Why the last answer to the alert did not go through.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OrchNote {
    /// A retry the run manager declined: the alert says `retry failed`.
    RetryFailed(String),
}

/// Columns the batch badge leaves free on the right of the pane: the widest
/// mode badge (` RUN `) and a gap.
pub const BATCH_BADGE_ROOM: usize = 8;

/// The longest answer kept, in bytes. Past it the answer is cut.
pub const ANSWER_CAP: usize = 1 << 20;
/// The most messages one conversation holds.
pub const MAX_MESSAGES: usize = 400;
/// Shown until the first byte of an answer arrives.
pub const WAITING: &str = "waiting for the model…";
/// Shown when the wait runs long: no first byte after 3 s (a cold model load),
/// or a CLI silent for 10 s after its first bytes (a slow or busy model).
pub const STILL_WAITING: &str = "still waiting for the model…";
/// System line for a stream that ended without a final event.
pub const INTERRUPTED: &str = "stream interrupted";
/// System line shown once, before the oldest message the model still sees.
pub const TRUNCATION_MARKER: &str = "earlier messages are not sent to the model";
/// System line for a send whose setup and newest message alone pass a known
/// context window: it goes whole, and the server may cut it.
pub fn over_window(tokens: usize, window: usize) -> String {
    let (tokens, window) = (grouped(tokens as u64), grouped(window as u64));
    format!(
        "this message and the setup are about {tokens} tokens, over the {window}-token window: the server may cut them"
    )
}
/// Trace line for a worker whose prompt and setup pass its Ollama window: the
/// one message goes whole, and Ollama cuts it without saying so (#557).
pub fn worker_over_window(tokens: usize, window: usize) -> String {
    let (tokens, window) = (grouped(tokens as u64), grouped(window as u64));
    format!(
        "the worker prompt and setup are about {tokens} tokens, over the {window}-token window: the server may cut them"
    )
}
/// Start of the notice a failed `gh` read shows the user (see the runtime's
/// `github` host).
pub const GH_FAILED_NOTICE: &str = "gh failed (exit ";
/// What every line about the files a command changed starts with.
pub const FILES_NOTICE: &str = "files changed while the command ran: ";
/// What a line about what was not compared starts with.
pub const FILES_SKIPPED: &str = "files not compared: ";
/// The start of the line that says why a command ran with no prompt.
pub const RAN_UNASKED: &str = "ran without asking: ";
/// System line for a send while an answer is still streaming.
pub const BUSY: &str = "still answering: wait for it or press Esc to cancel";
/// System line for a send into a full conversation.
pub const FULL: &str = "this conversation is full: start a new one";
/// System line for an answer that ended with no text at all.
pub const NO_ANSWER: &str = "the model sent no answer";
/// System line for a turn whose last round, after a tool call, had no text.
pub const AFTER_TOOL_NO_ANSWER: &str = "the model sent no answer after its last tool call";

/// System line for a turn that ended with a command typed into pane `number`
/// and not run. Display only; it never names the command.
///
/// With `followed` the app tracks the typed line and goes on after the Enter;
/// without it nothing does, and the line says the user must send a message.
pub fn waiting_for_enter(number: usize, followed: bool) -> String {
    let then = if followed {
        "; the chat goes on when it finishes"
    } else {
        ", then send a message to go on"
    };
    format!("waiting for you: press Enter in pane {number} to run it{then}")
}
/// System line for a CLI the jail refused to start.
pub const JAIL_ERROR: &str = "the CLI did not start: its jail could not be enforced";

/// [`JAIL_ERROR`] with the reason, when there is one.
pub fn jail_error(reason: &str) -> String {
    if reason.is_empty() {
        JAIL_ERROR.to_owned()
    } else {
        format!("{JAIL_ERROR}: {reason}")
    }
}
/// System line for an answer cut at `ANSWER_CAP`.
pub const TOO_LONG: &str = "answer too long: cut at 1 MiB";

/// How a message ended. Anything but `Complete` is a partial message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MsgStatus {
    Complete,
    Cancelled,
    Interrupted,
    Truncated,
    Error,
    /// A user text the turn took between its tool rounds (chat-turn-input):
    /// a whole message, sent in history with the user message before it.
    Note,
}

impl MsgStatus {
    pub fn is_partial(self) -> bool {
        matches!(
            self,
            Self::Cancelled | Self::Interrupted | Self::Truncated | Self::Error
        )
    }

    /// The status a stored name stands for.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::Complete,
            Self::Cancelled,
            Self::Interrupted,
            Self::Truncated,
            Self::Error,
            Self::Note,
        ]
        .into_iter()
        .find(|status| status.as_str() == name)
    }

    /// The name stored in the database.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Truncated => "truncated",
            Self::Error => "error",
            Self::Note => "note",
        }
    }
}

/// One message of the conversation.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Msg {
    pub role: Role,
    pub text: String,
    pub status: MsgStatus,
}

/// One line of the transcript. System lines are never sent or stored.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Entry {
    Message(Msg),
    System(String),
    /// The reasoning of one turn: shown, never stored, never sent back.
    Reasoning(Reasoning),
    /// The memory the conversation was given, first in the transcript: shown,
    /// never stored, never sent as history.
    Memory(memory::MemoryLine),
    /// A tool call and its result: shown, never stored, never sent as
    /// history.
    Tool(tool::ToolRow),
    /// The usage line under an answer: shown, never stored, never sent as
    /// history, never part of a yank.
    Usage(String),
    /// A worker of the pane's orchestrator run, updated in place as its
    /// status changes: shown, never stored, never sent as history.
    Worker(WorkerRow),
    /// What the pane's run used, summed over its workers: kept last as the
    /// rows change, shown, never stored, never sent as history.
    RunUsage(RunUsage),
}

/// The per-run usage row. `usage` is `None` when no worker reported any.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunUsage {
    pub run: RunId,
    pub usage: Option<engine::Usage>,
    /// The sum misses something: a worker still running or one that
    /// reported nothing. The cost is then left out.
    pub partial: bool,
}

/// The most reasoning text kept per turn, in bytes. Past it the rest is
/// dropped without an error.
pub const REASONING_CAP: usize = 256 * 1024;

/// Where a reasoning block is in its life.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReasoningState {
    /// Still growing: shown dimmed, line by line.
    Streaming,
    /// Folded into one line (the default once the turn moved on).
    Collapsed,
    /// Unfolded by the user.
    Expanded,
}

/// The reasoning of one turn.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Reasoning {
    text: String,
    state: ReasoningState,
    started: Instant,
    /// Tenths of a second from the first thinking delta to the collapse.
    tenths: u32,
}

impl Reasoning {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn state(&self) -> ReasoningState {
        self.state
    }

    /// The time the reasoning took, like `2.3s`. Meaningful once collapsed.
    pub fn seconds_label(&self) -> String {
        format!("{}.{}s", self.tenths / 10, self.tenths % 10)
    }
}

/// Where the turn in flight is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Idle,
    /// Sent, no byte yet; `slow` once the wait passed 3 seconds.
    Waiting {
        slow: bool,
    },
    /// The last message entry is the assistant message being written. System
    /// lines (a refused send's BUSY) may follow it, so look it up among the
    /// messages, not the entries.
    Streaming,
}

/// Where a running stream is, for the statusline.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StreamPhase {
    /// Sent, and no answer text yet (waiting or reasoning).
    Thinking,
    /// Answer text is arriving.
    Answering,
}

/// What a send did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum SendOutcome {
    /// The message was appended; the app emits `Effect::ChatSend`.
    Sent {
        turn: u64,
        request: Box<ChatRequest>,
    },
    /// Nothing was sent; the caller keeps the composer text.
    Refused,
}

/// What the app must do after an event or a cancel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Follow {
    Nothing,
    /// The turn is over here but the engine may still run: emit
    /// `Effect::ChatCancel`.
    CancelEngine,
}

/// The indices of the messages a request may carry: a user message nobody
/// answered (cancelled while waiting, or an error before any text) stays in
/// the transcript but is not sent, so the engine never gets two user messages
/// in a row. A note the turn took (chat-turn-input) goes with the user
/// message before it, so it has no index of its own and does not count as
/// the next message.
pub(crate) fn sendable_indices(all: &[&Msg]) -> Vec<usize> {
    (0..all.len())
        .filter(|&i| {
            if all[i].role != Role::User {
                return true;
            }
            if joins_previous(all, i) {
                return false;
            }
            (i + 1..all.len())
                .find(|&j| !joins_previous(all, j))
                .is_none_or(|j| all[j].role == Role::Assistant)
        })
        .collect()
}

/// Whether message `i` is a note that goes with the user message before it.
fn joins_previous(all: &[&Msg], i: usize) -> bool {
    all[i].role == Role::User
        && all[i].status == MsgStatus::Note
        && i > 0
        && all[i - 1].role == Role::User
}

/// The history a request may carry ([`sendable_indices`]) with the index of
/// each message: a user message carries the notes taken after it, joined by
/// a blank line.
pub(crate) fn sendable_history(all: &[&Msg]) -> (Vec<usize>, Vec<ChatMessage>) {
    let indices = sendable_indices(all);
    let history = indices
        .iter()
        .map(|&i| {
            let mut content = all[i].text.clone();
            for note in (i + 1..all.len()).take_while(|&j| joins_previous(all, j)) {
                content.push_str("\n\n");
                content.push_str(&all[note].text);
            }
            ChatMessage {
                role: all[i].role,
                content,
            }
        })
        .collect();
    (indices, history)
}

/// The fill of a request's context and where the request went.
#[derive(Clone, PartialEq, Eq, Debug)]
struct ContextFill {
    fill: budget::Fill,
    engine: String,
    model: Option<String>,
}

/// The state of one chat pane.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChatState {
    origin_cwd: Option<PathBuf>,
    /// The probe could not resolve the folder (no resolved path exists).
    unresolved: bool,
    entries: Vec<Entry>,
    /// How many times each collapsing system line has come in this run.
    collapsed: std::collections::HashMap<String, u32>,
    /// The collapsing lines at the very end of `entries`, as shown.
    collapse_tail: Vec<(String, String)>,
    phase: Phase,
    turn: u64,
    composer: Composer,
    /// Texts the user sent while a turn ran, oldest first (chat-turn-input).
    /// They reach no history and no store until they are sent.
    queued: Vec<String>,
    /// The queue as the running turn last heard it, with that turn's id: a
    /// change is sent again (chat-turn-input).
    notes_sent: Option<(u64, String, usize)>,
    /// How many notes the running turn took that this state saw, with the
    /// turn they belong to: the snapshot says it, so the loop strips only
    /// the notes it sent that are not seen yet.
    notes_seen: (u64, usize),
    /// When the stream in flight was sent.
    started: Option<Instant>,
    /// When the clock of the request in flight started, as its `Slow` event
    /// says; `None` before it. See [`wait_line`].
    wait_since: Option<Instant>,
    /// The last read the runtime reported while the model was silent.
    idle_from: Option<Instant>,
    /// The model of the request in flight, as sent.
    request_model: String,
    /// The engine and the model of the last request, also once it ended.
    asked: Option<(String, Option<String>)>,
    /// Moves with every change of the transcript.
    generation: u64,
    scroll: Scroll,
    cache: LineCache,
    /// Whether the transcript shows the block of the task in one line.
    folded: bool,
    /// What is said of a task's context while it waits in the input line.
    unsent_context: Option<String>,
    /// The system prompt of the conversation, resolved once when it started.
    /// `None` until the runtime has prepared it.
    prompt: Option<String>,
    /// What the chat knows about engram: project, session, saved notes.
    memory: memory::ChatMemory,
    /// The note editor, while it is open over the conversation.
    editor: Option<note::NoteEditor>,
    /// The text a summary request has collected so far; `Some` exactly while
    /// that request holds the stream slot.
    summarizing: Option<String>,
    /// The rolling summary of the history that left the window (see `compact`).
    compaction: compact::Compaction,
    digest: digest::Digest,
    /// The summary draft, while it is open over the conversation.
    draft: Option<summary::SummaryDraft>,
    /// The summary the user approved: sent once, with the session end.
    approved_summary: Option<String>,
    /// The project tag proposed for the conversation (see `history`).
    tag: Option<String>,
    /// The extra tags of the conversation.
    extras: Vec<String>,
    /// The user edited the tags: the project tag is theirs, not the origin's.
    tags_edited: bool,
    /// The tag editor, while it is open over the conversation or the list.
    tag_editor: Option<tag_editor::TagEditor>,
    /// The conversation list, while it is shown instead of the conversation.
    list: Option<list::ListView>,
    /// The folder picker, while it is shown over the pane (chat-folder).
    folder_picker: Option<folder_picker::FolderPicker>,
    /// The profile of the conversation: the current one when it is new, the
    /// stored one when it was resumed.
    profile: Profile,
    /// The pane's side of its conversation's storage.
    store: store::PaneStore,
    /// Messages to save, in order, until the app takes them.
    outbox: Vec<store::StoredMessage>,
    /// The engine's context window in tokens, when the runtime knows it.
    window: Option<usize>,
    /// How full the context of the last request was, and the engine and model
    /// it was sent to.
    fill: Option<ContextFill>,
    /// The last send went over the window and the transcript said so; kept
    /// until a send that fits, so an overflow streak is told once.
    over_window_told: bool,
    /// What the tool block and schemas of the turn about to be sent weigh, in
    /// estimated tokens; 0 when it offers none.
    tools_reserve: usize,
    /// What the external tools of the last turn weighed, as the runtime
    /// reported (#556); the app reserves it for the next turn.
    external_tools: usize,
    /// The part of `external_tools` the fill of the turn in flight counted,
    /// replaced when the runtime reports this turn's.
    fill_external: usize,
    /// Secrets the guard masked in this turn so far, and the text of the row
    /// that says so: what the tool results and notes add updates that one
    /// line, found by its text because rows can come in before it.
    masked: (usize, Option<String>),
    /// The engine of the request in flight, as sent.
    request_engine: String,
    /// What the last turn used, summed over its `Usage` events. Cleared by
    /// the next send, so it outlives the turn for whoever stores it.
    turn_usage: Option<usage::TurnUsage>,
    /// What the engine said of the turn in flight before its end: shown, and
    /// the record of a turn that is cut before it reports the whole.
    usage_so_far: Option<usage::TurnUsage>,
    /// The usage settings, handed in by the app before each event.
    usage_config: crate::core::ai::config::UsageConfig,
    /// The `/cost` overlay, while it is shown over the conversation.
    cost: Option<cost_view::CostView>,
    /// The `/memory` panel, while it is shown over the conversation.
    memory_panel: Option<memory_view::MemoryView>,
    /// What this pane used, kept in memory for the `this session` line of `/cost`.
    session_usage: usage_view::Session,
    /// What each worker of the live run used, for its own tile.
    worker_spent: std::collections::HashMap<WorkerKey, usage_view::Spent>,
    /// The calls of this chat and its workers since it was opened.
    calls: tool_use::Calls,
    /// Usage of ended runs the store has not been told about yet.
    usage_outbox: Vec<usage::Pending>,
    /// The compaction or summary run in flight, for its own usage.
    side_run: Option<usage::SideRun>,
    /// `close_stream` already queued the answer in progress.
    closing: bool,
    /// The profile changed while the first system prompt was still being
    /// prepared: that answer is dropped and the prompt prepared again.
    reprepare_prompt: bool,
    /// The approval waiting for the user, if any (see `approval`).
    approvals: approval::Approvals,
    /// The shell pane a pending run-in-pane command will be typed into.
    /// Meaningful only while a `Run` approval is pending.
    run_target: Option<PaneId>,
    /// The pending `Run` approval that can offer a new shell pane, which it
    /// does while it has no target (#1131).
    run_offer: Option<u64>,
    /// The turn and call whose command was moved off a full-screen app, and
    /// the idle shell chosen for it, if any (#1131). It holds for every
    /// question of that call, one asked again too.
    run_moved: Option<(u64, CallId, Option<PaneId>)>,
    /// Draw the `run in pane` hint under the last shell block (tools are on).
    run_hint: bool,
    /// The turn last sent offered tools, so the runtime may hold a tool
    /// session for this chat until the app ends it.
    tool_session: bool,
    /// When the keys start to answer the approval the model opened.
    armed_at: Option<Instant>,
    /// What a model's `run_in_pane` does in this chat (D18). Never stored and
    /// never sent.
    approval_mode: ApprovalMode,
    /// Commands typed or run without a prompt in the turn in flight.
    auto_typed: u8,
    /// `run_shell` commands that went alone this turn.
    auto_shelled: u8,
    /// The pane of the last command of this turn typed and not run.
    typed_not_run: Option<usize>,
    /// The pane whose typed line the app follows after the user's Enter.
    followed: Option<usize>,
    /// A command the runtime was asked to type, until its result arrives.
    expected_typed: Option<(CallId, usize)>,
    /// Text arrived since the last tool call of this turn.
    text_since_tool: bool,
    /// A notice arrived since the last tool call of this turn.
    notice_since_tool: bool,
    /// Consecutive grammar or policy fallbacks of `run` (D23).
    run_fallbacks: u8,
    /// The conversation read GitHub text: no command of it runs, for good.
    github_read: bool,
    /// Why the conversation is blocked, while `github_read` holds.
    block_why: BlockWhy,
    /// The user lifted the block of this conversation (`lift_block`). Memory
    /// only: never stored, never sent to an engine.
    block_lifted: bool,
    /// The folders left out of a file comparison that the user was told of.
    skipped_told: std::collections::BTreeSet<String>,
    /// The conversation holds rows of a newer version, so its block can never
    /// be lifted, whatever it reads later.
    unknown_rows: bool,
    /// The flag is up and its marker row was not asked of the store yet.
    github_unmarked: bool,
    /// The user granted the GitHub tools to this chat with `/github`. Never
    /// stored: it ends with the pane, a resume and the events of the spec.
    github_granted: bool,
    /// The loadout this chat was launched with: a task's caps on its tools.
    /// A reference, resolved at each turn. Kept across a resume and a folder
    /// change, never widened by a menu change.
    loadout: Option<LoadoutRef>,
    /// What became of the loadout's context files when the chat started.
    context: Option<ContextReport>,
    /// The toggles the user turned on for this chat with `/write` and
    /// `/exec`. Never stored or saved to the config: each ends with the pane,
    /// a resume, a folder change and the tools going off.
    tool_grants: Vec<crate::core::ai::config::ToolToggle>,
    /// The Windows drive folder the user let this chat write in, from the
    /// grant prompt's `y` (openspec `wsl-drive-access` D7). Never stored:
    /// cleared on every folder change and a resume, never inherited.
    drive_grant: Option<PathBuf>,
    /// The draft the user accepted in the turn in flight, with its turn and
    /// call: the Feedback form opens with it when that turn ends (D3).
    issue_draft: Option<(u64, CallId, IssueDraft)>,
    /// The turn that did not offer the draft tool and has not yet suggested
    /// `/feedback`: its first failure or tool `Error` says it, once (D6).
    feedback_hint: Option<u64>,
    /// What the model has yet to hear about a user-side answer to a batch it
    /// left behind: sent once with the next request, never stored.
    told: Vec<String>,
    /// The lines the turn in flight carries, until the engine produces its
    /// first event: a turn that ends before that puts them back in `told`.
    told_sent: Vec<String>,
    /// What the pane says of the chat's batch, from the runtime's last poll.
    batch_badge: Option<review::Badge>,
    /// The orphan whose review is open: `y` applies it, `n` discards it.
    orphan: Option<BatchId>,
    /// The pane's ORCH mode (agent-orchestrator D2): off for a new pane, kept
    /// in memory only, never saved or restored.
    orch: bool,
    /// The turn that went out as an orchestrator turn, while it is the last
    /// one sent.
    orch_turn: Option<u64>,
    /// The pane's run, from its first event until its `Ended`.
    orch_run: Option<RunId>,
    /// Run auto-apply of this pane and the batch applied under it that has
    /// no result yet (see `auto_apply`). Memory only.
    auto_apply: auto_apply::AutoApply,
    inflight: Option<auto_apply::Inflight>,
    /// The batches applied without review, for `/applied`.
    /// Memory only, dropped with the conversation.
    applied: Vec<auto_apply::Applied>,
    /// Whether the cap on `applied` was already said.
    applied_capped: bool,
    applied_view: Option<applied::AppliedView>,
    /// What the workers of the run streamed, and the view open on one (S9).
    traces: run_trace::Traces,
    run_view: Option<run_trace::RunView>,
    /// The transcript rows the last frame drew for the view: the keys and
    /// the wheel page by what is on screen.
    run_view_drawn: std::cell::Cell<Option<usize>>,
    /// A continuation turn that came before the turn it follows was over
    /// (S4): it starts when that turn ends. One slot is enough: turns are
    /// serial, so a run has at most one turn to follow at a time.
    orch_continue: Option<Continuation>,
    /// The run whose "no worker ran" notice came before the turn it follows
    /// was over: it shows when that turn ends well. Separate from
    /// `orch_continue`: it never starts a turn.
    orch_undelegated: Option<RunId>,
    /// The user's request of the last undelegated reply, while the delegate
    /// key can still act on it. A turn sent goes with it.
    delegate: Option<String>,
    /// The gate refusal the `Enter gates off` key can act on, while it can
    /// (agent-orchestrator [W3], D24). Ends with the run it was about.
    gate_offer: Option<GateOffer>,
    close_offer: Option<CloseOffer>,
    /// The run that waits for the user's reply after a spawn gate refusal; the
    /// next message of the pane attaches to it (W3, option B).
    waiting_run: Option<RunId>,
    /// The last turn ended cleanly (`Done`); false for an error, a cut-off or
    /// an interruption. True before any turn ended.
    last_turn_clean: bool,
    /// The run the user cancelled with Esc or Ctrl+C: a continuation the
    /// manager sent before it heard of the cancel must not start.
    orch_cancelled: Option<RunId>,
    /// Why the last turn ended in failure (a short line); `None` when it
    /// ended cleanly or was cut off. A failed orchestrator turn is not
    /// continued.
    turn_failure: Option<String>,
    /// Workers seen over (a terminal row) and not running again: an ask of
    /// theirs that arrives late is refused. Dropped with the run.
    ended_workers: std::collections::HashSet<WorkerKey>,
    /// The worker row the user selected (S3), of the pane's run.
    selected: Option<WorkerId>,
    /// A Ctrl+C cancelled a worker: until then a second one cancels the run.
    cancel_armed: Option<Instant>,
    /// The failure the run waits on, until the user answers it or the run
    /// ends.
    orch_alert: Option<OrchAlert>,
    /// Why the last answer to the alert did not go through.
    orch_note: Option<OrchNote>,
    /// The detached picker opened from the alert (`m`, `p`).
    orch_picker: Option<FailurePicker>,
    /// What the user picked from an alert, for the run it was picked in.
    orch_overrides: Option<(RunId, RunOverrides)>,
    /// The overrides before the last pick, until the run manager answers it.
    orch_undo: Option<Option<(RunId, RunOverrides)>>,
    /// The last turn ended with `Done`, until the poll sees the batch it left
    /// behind (local-model-writes D1). A new turn or a cancel clears it; a
    /// compaction run after the `Done` does not.
    clean_end: bool,
}

impl ChatState {
    /// A chat opened from a pane whose cwd was `origin_cwd`.
    pub fn new(origin_cwd: Option<PathBuf>) -> Self {
        Self {
            origin_cwd,
            unresolved: false,
            entries: Vec::new(),
            collapsed: std::collections::HashMap::new(),
            collapse_tail: Vec::new(),
            phase: Phase::Idle,
            turn: 0,
            composer: Composer::new(),
            queued: Vec::new(),
            notes_sent: None,
            notes_seen: (0, 0),
            started: None,
            wait_since: None,
            idle_from: None,
            request_model: String::new(),
            asked: None,
            generation: 0,
            scroll: Scroll::Follow,
            cache: LineCache::default(),
            folded: false,
            unsent_context: None,
            prompt: None,
            memory: memory::ChatMemory::new(),
            editor: None,
            summarizing: None,
            compaction: compact::Compaction::default(),
            digest: digest::Digest::default(),
            draft: None,
            approved_summary: None,
            tag: None,
            extras: Vec::new(),
            tags_edited: false,
            tag_editor: None,
            list: None,
            folder_picker: None,
            profile: Profile::default(),
            store: store::PaneStore::new(),
            outbox: Vec::new(),
            window: None,
            fill: None,
            over_window_told: false,
            tools_reserve: 0,
            external_tools: 0,
            fill_external: 0,
            masked: (0, None),
            request_engine: String::new(),
            turn_usage: None,
            usage_so_far: None,
            usage_config: crate::core::ai::config::UsageConfig::default(),
            cost: None,
            memory_panel: None,
            session_usage: usage_view::Session::default(),
            worker_spent: std::collections::HashMap::new(),
            calls: tool_use::Calls::default(),
            usage_outbox: Vec::new(),
            side_run: None,
            closing: false,
            reprepare_prompt: false,
            approvals: approval::Approvals::default(),
            run_target: None,
            run_offer: None,
            run_moved: None,
            run_hint: false,
            tool_session: false,
            armed_at: None,
            approval_mode: ApprovalMode::default(),
            auto_typed: 0,
            auto_shelled: 0,
            typed_not_run: None,
            followed: None,
            expected_typed: None,
            text_since_tool: false,
            notice_since_tool: false,
            run_fallbacks: 0,
            github_read: false,
            block_why: BlockWhy::Marker,
            block_lifted: false,
            skipped_told: Default::default(),
            unknown_rows: false,
            github_unmarked: false,
            github_granted: false,
            loadout: None,
            context: None,
            tool_grants: Vec::new(),
            drive_grant: None,
            issue_draft: None,
            feedback_hint: None,
            told: Vec::new(),
            told_sent: Vec::new(),
            batch_badge: None,
            orphan: None,
            orch: false,
            orch_turn: None,
            orch_run: None,
            auto_apply: auto_apply::AutoApply::Off,
            inflight: None,
            applied: Vec::new(),
            applied_capped: false,
            applied_view: None,
            traces: Default::default(),
            run_view: None,
            run_view_drawn: Default::default(),
            orch_continue: None,
            orch_undelegated: None,
            delegate: None,
            gate_offer: None,
            close_offer: None,
            waiting_run: None,
            last_turn_clean: true,
            orch_cancelled: None,
            turn_failure: None,
            ended_workers: Default::default(),
            selected: None,
            cancel_armed: None,
            orch_alert: None,
            orch_note: None,
            orch_picker: None,
            orch_overrides: None,
            orch_undo: None,
            clean_end: false,
        }
    }

    /// The pane's ORCH mode, whatever the global gate says.
    pub fn orch(&self) -> bool {
        self.orch
    }

    pub fn set_orch(&mut self, on: bool) {
        self.orch = on;
        // The offer belongs to the mode it was made in.
        self.drop_delegate();
    }

    /// Turn `turn`, just sent, is an orchestrator turn.
    pub fn set_orch_turn(&mut self, turn: u64) {
        self.orch_turn = Some(turn);
        // A notice parked for an earlier turn does not outlive it.
        self.orch_undelegated = None;
    }

    /// Whether an orchestrator turn of this chat is still in flight.
    pub fn orch_turn_in_flight(&self) -> bool {
        self.phase != Phase::Idle && self.orch_turn == Some(self.turn)
    }

    /// The pane's run, from its first event until its `Ended`.
    pub fn orch_run(&self) -> Option<RunId> {
        self.orch_run
    }

    pub fn set_orch_run(&mut self, run: Option<RunId>) {
        // The selection and an armed second Ctrl+C belong to the old run.
        if self.orch_run != run {
            self.selected = None;
            self.cancel_armed = None;
            self.forget_collapsed();
        }
        // A refusal belongs to its live run: another run, or none, ends it.
        if self.gate_offer.is_some_and(|offer| Some(offer.run) != run) {
            self.gate_offer = None;
        }
        if self.close_offer.is_some_and(|offer| Some(offer.run) != run) {
            self.close_offer = None;
        }
        self.orch_run = run;
        self.prune_traces();
    }

    /// The failure alert shown in the pane, until it is answered.
    pub fn orch_alert(&self) -> Option<&OrchAlert> {
        self.orch_alert.as_ref()
    }

    pub fn set_orch_alert(&mut self, alert: Option<OrchAlert>) {
        self.orch_alert = alert;
    }

    /// The alert is answered, replaced or gone: its picker and note go too.
    pub fn drop_orch_alert(&mut self) {
        self.orch_alert = None;
        self.orch_picker = None;
        self.orch_note = None;
    }

    pub fn orch_note(&self) -> Option<&OrchNote> {
        self.orch_note.as_ref()
    }

    pub fn set_orch_note(&mut self, note: Option<OrchNote>) {
        self.orch_note = note;
    }

    pub fn orch_picker(&self) -> Option<&FailurePicker> {
        self.orch_picker.as_ref()
    }

    pub fn orch_picker_mut(&mut self) -> Option<&mut FailurePicker> {
        self.orch_picker.as_mut()
    }

    pub fn set_orch_picker(&mut self, picker: Option<FailurePicker>) {
        self.orch_picker = picker;
    }

    /// The overrides of the pane's current run; none once it has ended.
    pub fn orch_overrides(&self) -> Option<&RunOverrides> {
        let (run, overrides) = self.orch_overrides.as_ref()?;
        (self.orch_run == Some(*run)).then_some(overrides)
    }

    /// Records the choice for `task` in `run`'s overrides (a new run starts
    /// from none).
    pub fn override_task(&mut self, run: RunId, task: Task, assignment: Assignment) {
        self.orch_undo = Some(self.orch_overrides.clone());
        let kept = self
            .orch_overrides
            .take()
            .filter(|(known, _)| *known == run);
        let mut overrides = kept.map_or_else(RunOverrides::default, |(_, o)| o);
        overrides.set(task, assignment);
        self.orch_overrides = Some((run, overrides));
    }

    /// The run manager answered the last pick (a row or a halt of the run).
    pub fn keep_override(&mut self) {
        self.orch_undo = None;
    }

    /// The last pick was dropped by the run manager: it never reached the
    /// run, so the overrides go back to what they were.
    pub fn undo_override(&mut self) {
        if let Some(before) = self.orch_undo.take() {
            self.orch_overrides = before;
        }
    }

    /// Holds a continuation until the turn it follows is over.
    pub fn park_continue(&mut self, next: Continuation) {
        self.orch_continue = Some(next);
    }

    /// Holds the undelegated notice of `run` until the turn it follows is over.
    pub fn park_undelegated(&mut self, run: RunId) {
        self.orch_undelegated = Some(run);
    }

    pub fn set_turn_clean(&mut self, clean: bool) {
        self.last_turn_clean = clean;
    }

    pub fn turn_clean(&self) -> bool {
        self.last_turn_clean
    }

    pub fn take_undelegated(&mut self) -> Option<RunId> {
        self.orch_undelegated.take()
    }

    /// The delegate key can act on `goal`, the request nothing was delegated for.
    pub fn offer_delegate(&mut self, goal: String) {
        self.delegate = Some(goal);
    }

    pub fn delegate_offered(&self) -> bool {
        self.delegate.is_some()
    }

    /// The offers and the notice parked for them end: the conversation, the
    /// folder or the mode they were about changed.
    pub fn drop_delegate(&mut self) {
        self.delegate = None;
        self.orch_undelegated = None;
        self.gate_offer = None;
        self.close_offer = None;
    }

    pub fn take_delegate(&mut self) -> Option<String> {
        self.delegate.take()
    }

    /// A step gate refused: the key can lift it. A later refusal replaces
    /// the offer.
    pub fn offer_gates(&mut self, offer: GateOffer) {
        self.gate_offer = Some(offer);
    }

    pub fn gate_offer(&self) -> Option<GateOffer> {
        self.gate_offer
    }

    pub fn take_gate_offer(&mut self) -> Option<GateOffer> {
        self.gate_offer.take()
    }

    /// The gate passed or the run is over: nothing is left to lift.
    pub fn waiting_run(&self) -> Option<RunId> {
        self.waiting_run
    }

    /// The run only waits for the reply: no orchestrator turn is in flight.
    pub fn only_waits(&self) -> bool {
        self.waiting_run.is_some() && !self.orch_turn_in_flight()
    }

    pub fn set_waiting_run(&mut self, run: Option<RunId>) {
        // The reply, the end or the cancel of the wait ends the close offer.
        if run.is_none() {
            self.close_offer = None;
        }
        self.waiting_run = run;
    }

    pub fn drop_gate_offer(&mut self) {
        self.gate_offer = None;
    }

    /// The run's close is held: Enter finishes it anyway, Esc keeps it open.
    pub fn offer_close(&mut self, offer: CloseOffer) {
        self.close_offer = Some(offer);
    }

    pub fn close_offer(&self) -> Option<CloseOffer> {
        self.close_offer
    }

    pub fn take_close_offer(&mut self) -> Option<CloseOffer> {
        self.close_offer.take()
    }

    /// The user's last message that is not `skip`: the request an undelegated
    /// reply answered.
    pub fn last_request(&self, skip: &str) -> Option<String> {
        (self.messages())
            .filter(|m| m.role == Role::User && m.text != skip)
            .last()
            .map(|m| m.text.clone())
    }

    pub fn set_turn_failure(&mut self, why: Option<String>) {
        self.turn_failure = why;
    }

    pub fn turn_failure(&self) -> Option<&str> {
        self.turn_failure.as_deref()
    }

    /// The user cancelled `run`: its parked continuation goes, and a later one
    /// is refused.
    pub fn cancel_run(&mut self, run: RunId) {
        self.orch_continue = None;
        self.orch_undelegated = None;
        self.delegate = None;
        self.gate_offer = None;
        self.close_offer = None;
        self.waiting_run = None;
        self.orch_cancelled = Some(run);
    }

    pub fn run_cancelled(&self, run: RunId) -> bool {
        self.orch_cancelled == Some(run)
    }

    /// A continuation turn waits for the current turn's end.
    pub fn continue_pending(&self) -> bool {
        self.orch_continue.is_some()
    }

    pub fn take_continue(&mut self) -> Option<Continuation> {
        self.orch_continue.take()
    }

    /// The user accepted `draft` in `turn`: it waits for the turn's end.
    pub fn hold_issue_draft(&mut self, turn: u64, call: CallId, draft: IssueDraft) {
        self.issue_draft = Some((turn, call, draft));
    }

    /// The host denied the call after all: its draft goes. Whether one did.
    pub fn drop_issue_draft(&mut self, turn: u64, call: CallId) -> bool {
        let held = matches!(&self.issue_draft, Some((t, c, _)) if (*t, *c) == (turn, call));
        if held {
            self.issue_draft = None;
        }
        held
    }

    /// Whether `turn`, just sent, may suggest `/feedback`: it does not offer
    /// the draft tool.
    pub fn arm_feedback_hint(&mut self, turn: u64, armed: bool) {
        self.feedback_hint = armed.then_some(turn);
    }

    /// Whether `turn` is armed for the `/feedback` hint, once: a second
    /// failure of the same turn says nothing more.
    pub fn take_feedback_hint(&mut self, turn: u64) -> bool {
        let armed = self.feedback_hint == Some(turn);
        if armed {
            self.feedback_hint = None;
        }
        armed
    }

    /// The draft held for `turn`, once. A draft of another turn is stale and
    /// is dropped rather than opened now.
    pub fn take_issue_draft(&mut self, turn: u64) -> Option<IssueDraft> {
        self.issue_draft
            .take()
            .filter(|(held, ..)| *held == turn)
            .map(|(_, _, draft)| draft)
    }

    /// `run` is over: its overrides, picker and notes go with it when it is
    /// the pane's run, whether its alert is still up or not.
    pub fn end_orch_run(&mut self, run: RunId) {
        if self.orch_continue.as_ref().is_some_and(|c| c.run == run) {
            self.orch_continue = None;
        }
        self.ended_workers.retain(|key| key.run != run);
        self.worker_spent.retain(|key, _| key.run != run);
        if self.orch_run == Some(run) {
            self.forget_collapsed();
            self.selected = None;
            self.cancel_armed = None;
        }
        self.prune_traces();
        let alerted = self.orch_alert.as_ref().is_some_and(|a| a.run == run);
        if self.orch_run != Some(run) && !alerted {
            return;
        }
        if self.orch_overrides.as_ref().is_some_and(|(r, _)| *r == run) {
            self.orch_overrides = None;
        }
        self.drop_orch_alert();
    }

    /// The agents of this pane for the overview: the chat itself, then the
    /// workers of the pane's live run, in the order of the transcript. Reads
    /// state and nothing else; a snapshot holds no message and no text of an
    /// ask, only states and where each agent runs.
    pub fn agent_snapshot(&self, pane: PaneId) -> Vec<AgentSnap> {
        let mut snaps = Vec::new();
        self.agent_walk(pane, |key, state, engine, model, ended_after, ask| {
            snaps.push(AgentSnap {
                key,
                state,
                engine: engine.to_owned(),
                model: model.map(str::to_owned),
                ended_after,
                ask,
            });
        });
        snaps
    }

    /// The same agents as [`Self::agent_snapshot`], states only: no string
    /// is copied, for the clock that runs after every update.
    pub fn agent_states(&self, pane: PaneId, out: &mut Vec<(AgentKey, AgentState)>) {
        self.agent_walk(pane, |key, state, _, _, _, _| out.push((key, state)));
    }

    fn agent_walk(
        &self,
        pane: PaneId,
        mut each: impl FnMut(
            AgentKey,
            AgentState,
            &str,
            Option<&str>,
            Option<std::time::Duration>,
            Option<AskRef>,
        ),
    ) {
        let asks = || {
            let approvals = self.approvals();
            approvals.pending().into_iter().chain(approvals.queued())
        };
        let alert = self.orch_alert.as_ref();
        let own_ask = self
            .approvals()
            .pending()
            .is_some_and(|a| a.ask().worker().is_none());
        // An alert waits the chat only while its worker, of the pane's run,
        // is still queued or running: as its worker row does.
        let alert_waits = || {
            alert.is_some_and(|a| {
                self.orch_run == Some(a.run)
                    && self.entries.iter().any(|entry| {
                        matches!(entry, Entry::Worker(row)
                        if (row.run, row.id) == (a.run, a.worker)
                            && matches!(
                                row.status,
                                WorkerStatus::Queued | WorkerStatus::Running
                            ))
                    })
            })
        };
        let chat_state = if own_ask || alert_waits() {
            AgentState::Waiting
        } else if self.phase != Phase::Idle {
            AgentState::Working
        } else if self.turn_failure.is_some() {
            AgentState::Failed
        } else {
            AgentState::Idle
        };
        // One source for the pair, never a mix: the request in flight, else the
        // last one (the engine chosen since then has not been asked).
        let (engine, model) =
            (self.asked.as_ref()).map_or(("", None), |(engine, model)| (engine, model.as_deref()));
        let ask_ref = |a: &approval::Approval| AskRef {
            id: a.id(),
            full_view: a.full_view(),
        };
        let own = self
            .approvals()
            .pending()
            .filter(|a| a.ask().worker().is_none());
        each(
            AgentKey::Chat(pane),
            chat_state,
            engine,
            model,
            None,
            own.map(ask_ref),
        );
        let Some(run) = self.orch_run else {
            return;
        };
        let rows = self.entries.iter().filter_map(|entry| match entry {
            Entry::Worker(row) if row.run == run => Some(row),
            _ => None,
        });
        for row in rows {
            let key = WorkerKey {
                run,
                worker: row.id,
            };
            let asking = asks().any(|a| a.ask().worker() == Some(key))
                || alert.is_some_and(|a| (a.run, a.worker) == (run, row.id));
            let (state, ended) = match row.status {
                WorkerStatus::Queued | WorkerStatus::Running if asking => {
                    (AgentState::Waiting, false)
                }
                WorkerStatus::Queued | WorkerStatus::Running => (AgentState::Working, false),
                WorkerStatus::Done => (AgentState::Done, true),
                WorkerStatus::Failed | WorkerStatus::Refused => (AgentState::Failed, true),
                WorkerStatus::Cancelled => (AgentState::Cancelled, true),
                WorkerStatus::TimedOut => (AgentState::TimedOut, true),
            };
            let ended_after = row.elapsed.filter(|_| ended);
            each(
                AgentKey::Worker(pane, key),
                state,
                &row.engine,
                row.model.as_deref(),
                ended_after,
                asks().find(|a| a.ask().worker() == Some(key)).map(ask_ref),
            );
        }
    }

    /// The selected worker row.
    pub fn selected_worker(&self) -> Option<WorkerId> {
        self.selected
    }

    pub fn select_worker(&mut self, worker: Option<WorkerId>) {
        if self.selected != worker {
            self.selected = worker;
            self.generation += 1;
        }
    }

    /// Whether `entry` is the selected worker row.
    pub(crate) fn is_selected(&self, entry: &Entry) -> bool {
        matches!(entry, Entry::Worker(row)
            if self.selected == Some(row.id) && self.orch_run == Some(row.run))
    }

    /// The workers of the pane's run that are queued or running, in order.
    pub fn live_workers(&self) -> Vec<WorkerId> {
        self.entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Worker(row)
                    if self.orch_run == Some(row.run)
                        && matches!(row.status, WorkerStatus::Queued | WorkerStatus::Running) =>
                {
                    Some(row.id)
                }
                _ => None,
            })
            .collect()
    }

    /// Arms the second-Ctrl+C escalation until `until`.
    pub fn arm_cancel(&mut self, until: Option<Instant>) {
        self.cancel_armed = until;
    }

    /// Whether a Ctrl+C that cancelled a worker is still recent at `now`.
    pub fn cancel_is_armed(&self, now: Instant) -> bool {
        self.cancel_armed.is_some_and(|until| now < until)
    }

    /// Notes that `worker` is over (`true`) or runs again (`false`).
    pub fn set_worker_over(&mut self, worker: WorkerKey, over: bool) {
        if over {
            self.ended_workers.insert(worker);
        } else {
            self.ended_workers.remove(&worker);
        }
    }

    /// Whether `worker` was seen over and has not run since.
    pub fn worker_is_over(&self, worker: WorkerKey) -> bool {
        self.ended_workers.contains(&worker)
    }

    /// A worker's status changed: its row, keyed by run and worker, shows the
    /// new state in place; a worker seen for the first time gets a row at
    /// the end of the transcript.
    pub fn worker_row(&mut self, row: WorkerRow) {
        let run = row.run;
        let shown = self.entries.iter_mut().find_map(|e| match e {
            Entry::Worker(shown) if (shown.run, shown.id) == (row.run, row.id) => Some(shown),
            _ => None,
        });
        match shown {
            Some(shown) => *shown = row,
            None => self.entries.push(Entry::Worker(row)),
        }
        self.run_usage(run);
        self.generation += 1;
    }

    /// Refreshes the usage row of `run`, once one of its workers is done:
    /// the sum of the workers that reported, `None` when none did. The row
    /// moves to the end, so it stays below the rows it sums.
    fn run_usage(&mut self, run: RunId) {
        let rows = || {
            self.entries.iter().filter_map(move |e| match e {
                Entry::Worker(row) if row.run == run => Some(row),
                _ => None,
            })
        };
        if !rows().any(|row| row.status == WorkerStatus::Done) {
            return;
        }
        // A worker misses a report while it runs, or when it ended having
        // reported nothing (a refused one never ran).
        let partial = rows().any(|row| match row.status {
            WorkerStatus::Queued | WorkerStatus::Running => true,
            WorkerStatus::Refused => false,
            _ => row.usage.is_none() || row.partial,
        });
        let usage = rows()
            .filter_map(|row| row.usage)
            .reduce(engine::Usage::plus)
            .map(|sum| engine::Usage {
                cost_micros: sum.cost_micros.filter(|_| !partial),
                ..sum
            });
        self.entries
            .retain(|e| !matches!(e, Entry::RunUsage(shown) if shown.run == run));
        self.entries.push(Entry::RunUsage(RunUsage {
            run,
            usage,
            partial,
        }));
    }

    /// What the external tools of the last turn weighed, in estimated tokens.
    pub fn external_tools_tokens(&self) -> usize {
        self.external_tools
    }

    /// A turn with the tools off stops the external servers: nothing of them
    /// is reserved any more.
    pub fn forget_external_tools(&mut self) {
        self.external_tools = 0;
    }

    /// The context window of the engine the next turns go to, in tokens.
    pub fn set_window(&mut self, window: Option<usize>) {
        self.window = window;
    }

    /// What the next turn's tool block and schemas weigh in tokens (0 when it
    /// offers none), which reserves room for them in the budget.
    pub fn set_tools_reserve(&mut self, tokens: usize) {
        self.tools_reserve = tokens;
    }

    /// How full the context of the last request was, in percent, when it went
    /// to `engine` and `model` (a fill of another engine means nothing now)
    /// and its window was known; `None` otherwise, and before the first send.
    pub fn context_percent(&self, engine: &str, model: Option<&str>) -> Option<u8> {
        self.fill
            .as_ref()
            .filter(|f| f.engine == engine && f.model.as_deref() == model)
            .map(|f| f.fill.percent())
    }

    /// What a model's `run_in_pane` does in this chat.
    pub fn approval_mode(&self) -> ApprovalMode {
        self.approval_mode
    }

    pub fn set_approval_mode(&mut self, mode: ApprovalMode) {
        self.end_auto_apply("the approval mode changed");
        // A lift lasts while the chat stays in `run`.
        if mode != ApprovalMode::Run {
            self.block_lifted = false;
        }
        self.approval_mode = mode;
    }

    /// The mode the pane's badge names: `auto` or `run`, and only while the
    /// tools are on (the run hint is that flag). `ask` wears none. The badge
    /// is drawn by the view and never stored or sent to the model.
    pub fn mode_badge(&self) -> Option<ApprovalMode> {
        match self.approval_mode {
            ApprovalMode::Ask => None,
            mode => self.run_hint.then_some(mode),
        }
    }

    /// Commands typed without a prompt in the turn in flight.
    pub fn auto_typed(&self) -> u8 {
        self.auto_typed
    }

    /// A command of this turn was typed into pane `number` and not run: the
    /// turn ends with a line saying the user must press Enter there.
    pub fn note_typed_not_run(&mut self, number: usize) {
        self.typed_not_run = Some(number);
    }

    /// The typed line in pane `number` is followed: the chat goes on by itself
    /// after the user's Enter there.
    pub fn note_followed(&mut self, number: usize) {
        self.followed = Some(number);
    }

    /// `call`'s command was sent to the runtime to be typed into pane
    /// `number`. It counts as typed only when the result says `Ok`: a busy or
    /// gone pane is denied and nothing is written.
    pub fn expect_typed(&mut self, call: CallId, number: usize) {
        self.expected_typed = Some((call, number));
    }

    /// One more command was typed without a prompt in this turn.
    pub fn auto_shelled(&self) -> u8 {
        self.auto_shelled
    }

    pub fn note_auto_shelled(&mut self) {
        self.auto_shelled = self.auto_shelled.saturating_add(1);
    }

    pub fn note_auto_typed(&mut self) {
        self.auto_typed = self.auto_typed.saturating_add(1);
    }

    /// Whether the conversation read GitHub text. Only the user can lift what
    /// follows from it (see [`lift_block`](Self::lift_block)).
    pub fn github_read(&self) -> bool {
        self.github_read
    }

    /// Whether the user granted the GitHub tools to this chat.
    pub fn github_granted(&self) -> bool {
        self.github_granted
    }

    pub fn set_github_granted(&mut self, granted: bool) {
        self.github_granted = granted;
    }

    pub fn loadout(&self) -> Option<&LoadoutRef> {
        self.loadout.as_ref()
    }

    pub fn set_loadout(&mut self, loadout: Option<LoadoutRef>) {
        self.loadout = loadout;
    }

    /// What became of the loadout's context files; `None` while they are read.
    pub fn context(&self) -> Option<&ContextReport> {
        self.context.as_ref()
    }

    pub fn set_context(&mut self, report: ContextReport) {
        self.context = Some(report);
    }

    /// Whether the user turned `toggle` on for this chat with `/write` or
    /// `/exec`.
    pub fn tool_granted(&self, toggle: crate::core::ai::config::ToolToggle) -> bool {
        self.tool_grants.contains(&toggle)
    }

    /// Only the dialog's `y` sets one (the app's key handler).
    pub fn set_tool_granted(&mut self, toggle: crate::core::ai::config::ToolToggle, on: bool) {
        self.tool_grants.retain(|held| *held != toggle);
        if on {
            self.tool_grants.push(toggle);
        }
    }

    /// Whether the user turned Write on for this chat with `/write`.
    pub fn write_granted(&self) -> bool {
        self.tool_granted(crate::core::ai::config::ToolToggle::Write)
    }

    /// Only the `/write` dialog's `y` sets it (the app's key handler).
    pub fn set_write_granted(&mut self, granted: bool) {
        self.set_tool_granted(crate::core::ai::config::ToolToggle::Write, granted);
    }

    /// The Windows drive folder the user let this chat write in.
    pub fn drive_grant(&self) -> Option<&Path> {
        self.drive_grant.as_deref()
    }

    /// Only the grant prompt's `y` sets it (the app's key handler).
    pub fn set_drive_grant(&mut self, folder: Option<PathBuf>) {
        self.drive_grant = folder;
    }

    /// The tokens the tool block and schemas reserve in the next turn.
    #[cfg(test)]
    pub fn tools_reserve(&self) -> usize {
        self.tools_reserve
    }

    /// Why the conversation is blocked; `None` when it is not.
    pub fn block_why(&self) -> Option<BlockWhy> {
        self.github_read.then_some(self.block_why)
    }

    /// The block that still holds commands, reads of the chat's folder and
    /// auto-apply: [`block_why`](Self::block_why) until the user lifts it.
    /// Calls to the user's servers and the asks of workers follow `block_why`.
    pub fn run_block(&self) -> Option<BlockWhy> {
        self.block_why().filter(|_| !self.block_lifted)
    }

    /// Whether the user lifted the block of this conversation.
    pub fn block_lifted(&self) -> bool {
        self.block_lifted
    }

    /// Whether the user may be asked to lift the block now: a `run` chat that
    /// GitHub text blocked, with no rows that nobody can read.
    pub fn can_lift(&self) -> bool {
        self.approval_mode == ApprovalMode::Run
            && !self.unknown_rows
            && self.run_block() == Some(BlockWhy::Marker)
    }

    /// Only the user's `y` in the resume confirm calls this. Auto-apply given
    /// before the block ends here: it is given again in a review.
    pub fn lift_block(&mut self) {
        if self.can_lift() {
            self.end_auto_apply("auto-run was resumed; give it again in a review");
            self.block_lifted = true;
            self.push_system_line(approval::RESUMED_LINE.to_owned());
        }
    }

    /// Rows of a role this build does not know came with the conversation.
    pub fn note_unknown_rows(&mut self) {
        self.unknown_rows = true;
    }

    /// Names the key that lifts the block, when it can be lifted.
    fn push_resume_hint(&mut self) {
        if !self.unknown_rows {
            self.push_system_line(approval::RESUME_HINT_LINE.to_owned());
        }
    }

    /// `gh` was started for this conversation: it is blocked from now on and
    /// says so. `true` when this call told the user something new: the start
    /// of the block, or GitHub text read in a conversation that was blocked
    /// only for rows of a newer version.
    pub fn note_github_read(&mut self) -> bool {
        if self.github_read && self.block_why == BlockWhy::Marker {
            return false;
        }
        self.github_read = true;
        self.block_why = BlockWhy::Marker;
        self.github_unmarked = true;
        self.push_system_line(approval::GITHUB_BLOCK_LINE.to_owned());
        self.push_resume_hint();
        true
    }

    /// A resumed conversation opens blocked and says why. The marker, when
    /// there is one, is stored already.
    pub fn adopt_github_read(&mut self, why: BlockWhy) {
        if !self.github_read {
            self.github_read = true;
            self.block_why = why;
            self.push_system_line(
                match why {
                    BlockWhy::Marker => approval::GITHUB_BLOCK_LINE,
                    BlockWhy::NewerRows => approval::NEWER_BLOCK_LINE,
                }
                .to_owned(),
            );
            match why {
                BlockWhy::Marker => self.push_resume_hint(),
                BlockWhy::NewerRows => self.note_unknown_rows(),
            }
        }
    }

    /// Whether `run` is paused for the rest of the turn (D23).
    pub fn run_paused(&self) -> bool {
        self.run_fallbacks >= approval::MAX_RUN_FALLBACKS
    }

    /// One more consecutive fallback of `run`.
    pub fn note_run_fallback(&mut self) {
        self.run_fallbacks = self.run_fallbacks.saturating_add(1);
    }

    /// A run was written: the fallbacks before it no longer count.
    pub fn clear_run_fallbacks(&mut self) {
        self.run_fallbacks = 0;
    }

    /// When the keys start to answer the approval the model opened; `None`
    /// when no such approval is waiting.
    pub fn armed_at(&self) -> Option<Instant> {
        self.armed_at
    }

    pub fn set_armed_at(&mut self, at: Option<Instant>) {
        self.armed_at = at;
    }

    /// Whether the runtime may hold a tool session for this chat.
    pub fn tool_session(&self) -> bool {
        self.tool_session
    }

    /// The badge for the chat's batch, counts only.
    pub fn batch_badge(&self) -> Option<review::Badge> {
        self.batch_badge
    }

    pub fn set_batch_badge(&mut self, badge: Option<review::Badge>) {
        self.batch_badge = badge;
    }

    /// The orphan whose review is open.
    pub fn orphan(&self) -> Option<BatchId> {
        self.orphan
    }

    pub fn set_orphan(&mut self, id: Option<BatchId>) {
        self.orphan = id;
    }

    /// The turn ended with `Done`: a batch it leaves is the user's to review
    /// at once.
    pub fn note_clean_end(&mut self) {
        self.clean_end = true;
    }

    /// Whether the batch the poll now sees as an orphan was left by the last
    /// turn ending with `Done`. Asked once: the mark is gone afterwards.
    pub fn take_clean_end(&mut self) -> bool {
        std::mem::take(&mut self.clean_end)
    }

    /// Queues a line for the model's next request (counts and paths only).
    pub fn tell(&mut self, line: String) {
        self.told.push(line);
    }

    pub fn set_tool_session(&mut self, on: bool) {
        self.tool_session = on;
    }

    /// Reads and clears the flag: the caller ends the session once.
    pub fn take_tool_session(&mut self) -> bool {
        std::mem::take(&mut self.tool_session)
    }

    /// Adds a transient system line: shown in the transcript, never stored
    /// and never sent to the model (like every `Entry::System`).
    /// A line about what a command changed, or about what was not compared.
    pub fn files_line(&mut self, line: String) {
        // What stays as it was is said once: the folders left out, and one that
        // was closed already. One a run closed is said each time.
        if let Some(rest) = line.strip_prefix(FILES_SKIPPED)
            && !rest.starts_with("could not")
        {
            let names: Vec<&str> = if rest.starts_with("could still not") {
                vec![rest]
            } else {
                rest.split(", ").collect()
            };
            let mut new = false;
            for name in names {
                new |= self.skipped_told.insert(name.to_owned());
            }
            if !new {
                return;
            }
        }
        self.entries.push(Entry::System(line));
    }

    pub fn push_system_line(&mut self, line: String) {
        self.entries.push(Entry::System(line));
        self.generation += 1;
    }

    /// A system line that may come again under the same `key` (a worker and a
    /// cause, say). The first is shown as it is. A repeat that comes while the
    /// line is still in the block of such lines at the bottom of the pane
    /// rewrites it to carry the count (`(N times)`); one that comes after
    /// other lines is printed again at the bottom (`(N times so far)`), never
    /// bumped out of sight. A different key is a new line, so a new cause is
    /// never hidden. The counts end with the run.
    pub fn push_collapsing_line(&mut self, key: String, line: String) {
        let total = self.collapsed.entry(key.clone()).or_insert(0);
        *total += 1;
        let times = *total;
        // The block is only trusted while it still is the end of the pane.
        let first = self.entries.len().checked_sub(self.collapse_tail.len());
        let intact = first.is_some_and(|first| {
            self.collapse_tail
                .iter()
                .zip(&self.entries[first..])
                .all(|((_, shown), entry)| matches!(entry, Entry::System(s) if s == shown))
        });
        if !intact {
            self.collapse_tail.clear();
        }
        if let (Some(first), Some(at)) = (
            first,
            self.collapse_tail.iter().position(|(k, _)| *k == key),
        ) {
            let next = format!("{line} ({times} times)");
            self.entries[first + at] = Entry::System(next.clone());
            self.collapse_tail[at].1 = next;
            self.generation += 1;
            return;
        }
        let shown = if times > 1 {
            format!("{line} ({times} times so far)")
        } else {
            line
        };
        self.collapse_tail.push((key, shown.clone()));
        self.push_system_line(shown);
    }

    /// The counts of the collapsing lines belong to a run.
    fn forget_collapsed(&mut self) {
        self.collapsed.clear();
        self.collapse_tail.clear();
    }

    /// The pending approval of this chat.
    pub fn approvals(&self) -> &approval::Approvals {
        &self.approvals
    }

    /// The wait line names an approval, so any change of it rebuilds the lines.
    pub fn approvals_mut(&mut self) -> &mut approval::Approvals {
        self.generation += 1;
        &mut self.approvals
    }

    /// The shell pane a pending run-in-pane command is aimed at.
    pub fn run_target(&self) -> Option<PaneId> {
        self.run_target
    }

    pub fn run_moved(&self) -> Option<(u64, CallId, Option<PaneId>)> {
        self.run_moved
    }

    pub fn set_run_moved(&mut self, moved: Option<(u64, CallId, Option<PaneId>)>) {
        self.run_moved = moved;
    }

    pub fn set_run_target(&mut self, target: Option<PaneId>) {
        self.run_target = target;
    }

    pub fn run_offer(&self) -> Option<u64> {
        self.run_offer
    }

    pub fn set_run_offer(&mut self, approval: Option<u64>) {
        self.run_offer = approval;
    }

    /// Whether the hint under the last shell block is drawn.
    pub fn run_hint(&self) -> bool {
        self.run_hint
    }

    /// Turns the hint on or off with the tools. Rebuilds the transcript rows
    /// only when the flag changes.
    pub fn set_run_hint(&mut self, on: bool) {
        if self.run_hint != on {
            self.run_hint = on;
            self.generation += 1;
        }
    }

    /// The message box.
    pub fn composer(&self) -> &Composer {
        &self.composer
    }

    pub fn composer_mut(&mut self) -> &mut Composer {
        &mut self.composer
    }

    /// The texts the user sent while a turn ran, oldest first.
    pub fn queued(&self) -> &[String] {
        &self.queued
    }

    /// Queues `text` (its trailing whitespace dropped) to go when it can; a
    /// blank text is not queued. Whether it was queued.
    pub fn queue(&mut self, text: &str) -> bool {
        let text = text.trim_end();
        if text.trim().is_empty() {
            return false;
        }
        self.queued.push(text.to_owned());
        self.generation += 1;
        true
    }

    /// The characters of the queue once joined with `extra` after it (a
    /// blank line between each), as the composer would hold them.
    pub fn queued_chars_with(&self, extra: &str) -> usize {
        let parts = self
            .queued
            .iter()
            .map(String::as_str)
            .chain(Some(extra).filter(|e| !e.is_empty()));
        let (count, chars) =
            parts.fold((0usize, 0usize), |(n, c), p| (n + 1, c + p.chars().count()));
        chars + 2 * count.saturating_sub(1)
    }

    /// Takes the newest queued text back out of the queue.
    pub fn pop_queued(&mut self) -> Option<String> {
        let text = self.queued.pop()?;
        self.generation += 1;
        Some(text)
    }

    /// The queue as the running turn should hear it, when that changed since
    /// it last did: the turn and the joined queue (`None` once it is empty).
    /// Never for an idle pane: no turn runs to take it.
    pub fn notes_changed(&mut self) -> Option<(u64, Option<String>, usize)> {
        let now = (self.phase != Phase::Idle && !self.queued.is_empty())
            .then(|| self.queued.join("\n\n"));
        let seen = self.notes_seen();
        let last = (self.notes_sent.as_ref())
            .filter(|(turn, _, _)| *turn == self.turn)
            .map(|(_, text, seen)| (text.clone(), *seen));
        let empty_and_was = now.is_none() && last.is_none();
        if empty_and_was || last == now.clone().map(|text| (text, seen)) {
            return None;
        }
        self.notes_sent = now.clone().map(|text| (self.turn, text, seen));
        Some((self.turn, now, seen))
    }

    /// The notes of the running turn this state saw taken.
    fn notes_seen(&self) -> usize {
        if self.notes_seen.0 == self.turn {
            self.notes_seen.1
        } else {
            0
        }
    }

    /// The running turn took `text` between its tool rounds: the queued
    /// texts it joins leave the queue (none when no prefix of the queue
    /// matches), and it becomes a user message of the turn, before the
    /// answer being written and stored before it.
    fn note_taken(&mut self, text: String) {
        self.notes_seen = (self.turn, self.notes_seen() + 1);
        let mut joined = String::new();
        let taken = self.queued.iter().enumerate().position(|(i, queued)| {
            if i > 0 {
                joined.push_str("\n\n");
            }
            joined.push_str(queued);
            joined == text
        });
        if let Some(last) = taken {
            self.queued.drain(..=last);
        }
        let at = match self.phase {
            Phase::Streaming => self
                .entries
                .iter()
                .rposition(|e| matches!(e, Entry::Message(_))),
            _ => None,
        };
        let note = Entry::Message(Msg {
            role: Role::User,
            text: text.clone(),
            status: MsgStatus::Note,
        });
        self.entries.insert(at.unwrap_or(self.entries.len()), note);
        self.outbox.push(store::StoredMessage {
            role: Role::User,
            text,
            status: MsgStatus::Note,
            engine: self.request_engine.clone(),
            model: (!self.request_model.is_empty()).then(|| self.request_model.clone()),
            github_read: false,
        });
    }

    /// Takes every queued text as one, oldest first, joined by a blank line.
    pub fn take_queued(&mut self) -> Option<String> {
        if self.queued.is_empty() {
            return None;
        }
        self.generation += 1;
        Some(std::mem::take(&mut self.queued).join("\n\n"))
    }

    /// The rows the composer takes in a pane `width` x `height`: what its text
    /// needs, up to 5, and never the last row left to the transcript (unless
    /// the pane has one row only).
    pub fn composer_rows(&self, width: u16, height: u16) -> u16 {
        if width == 0 || height == 0 {
            return 0;
        }
        Self::clamp_composer_rows(self.composer.height(usize::from(width)), height)
    }

    /// `wanted` composer rows clamped to a pane `height`: the last row stays
    /// with the transcript unless the pane has one row only. Takes the row
    /// count so that a caller holding a `ComposerPlan` need not wrap the text
    /// again.
    pub fn clamp_composer_rows(wanted: usize, height: u16) -> u16 {
        let wanted = u16::try_from(wanted).unwrap_or(u16::MAX);
        wanted.min(height.saturating_sub(1).max(1)).min(height)
    }

    /// The rows left to the transcript in a pane `width` x `height`.
    pub fn transcript_rows(&self, width: u16, height: u16) -> u16 {
        height - self.composer_rows(width, height)
    }

    /// Whether the conversation reserves its top row for the batch badge in a
    /// pane `width` columns wide whose composer leaves `transcript` rows: a
    /// badge is worn, it fits, the transcript keeps at least one row and the
    /// conversation is the view shown.
    pub fn badge_row(&self, width: u16, transcript: u16) -> bool {
        let Some(badge) = self.batch_badge else {
            return false;
        };
        let room = usize::from(width).saturating_sub(BATCH_BADGE_ROOM);
        transcript >= 2 && badge.text(room).is_some() && self.conversation_shown()
    }

    /// Whether the pane draws the conversation: no editor, list or review.
    pub fn conversation_shown(&self) -> bool {
        self.tag_editor().is_none()
            && self.folder_picker().is_none()
            && self.list().is_none()
            && self.cost().is_none()
            && self.memory_panel().is_none()
            && self.applied_view().is_none()
            && self.note_editor().is_none()
            && self.summary_draft().is_none()
            && self.approvals().review().is_none()
    }

    /// The pane row the first transcript line is drawn at: the batch badge
    /// owns the row above it.
    pub fn transcript_first_row(&self, width: u16, height: u16) -> u16 {
        u16::from(self.badge_row(width, self.transcript_rows(width, height)))
    }

    /// The rows of the transcript that are really drawn in a pane `width` x
    /// `height`: what the composer leaves, less the batch badge row and the
    /// rows `guidance` takes.
    pub fn viewport_rows(&self, width: u16, height: u16, guidance: Option<&str>) -> u16 {
        let transcript = self.transcript_rows(width, height);
        let transcript = transcript - u16::from(self.badge_row(width, transcript));
        let taken = guidance.map_or(0, |text| guidance::guidance_rows(text, width, transcript));
        transcript - taken
    }

    /// Replaces the pane's raw cwd with the folder the probe resolved (symlinks
    /// and `..` followed): what a rule is matched against. No line, no event.
    pub fn adopt_resolved(&mut self, path: PathBuf) {
        self.origin_cwd = Some(path);
        self.unresolved = false;
    }

    /// The probe of the folder failed: nothing resolved it.
    pub fn mark_unresolved(&mut self) {
        self.unresolved = true;
    }

    /// Whether the chat's folder could not be resolved.
    pub fn unresolved(&self) -> bool {
        self.unresolved
    }

    /// The cwd of the pane the chat was opened from.
    pub fn origin_cwd(&self) -> Option<&Path> {
        self.origin_cwd.as_deref()
    }

    /// The system prompt of the conversation, once it is prepared.
    pub fn prompt(&self) -> Option<&str> {
        self.prompt.as_deref()
    }

    /// Pins the system prompt of the conversation and shows the notices of
    /// the override files that were skipped as system lines. Done once: a
    /// later call is ignored, so the prompt never changes mid-conversation.
    pub fn set_prompt(&mut self, resolved: Resolved) {
        if self.prompt.is_some() {
            return;
        }
        self.prompt = Some(resolved.text);
        for notice in resolved.notices {
            self.entries.push(Entry::System(notice));
        }
        self.generation += 1;
    }

    /// The transcript, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The messages of the transcript, without system lines.
    pub fn messages(&self) -> impl Iterator<Item = &Msg> {
        self.entries.iter().filter_map(|e| match e {
            Entry::Message(m) => Some(m),
            Entry::System(_)
            | Entry::Reasoning(_)
            | Entry::Memory(_)
            | Entry::Tool(_)
            | Entry::Usage(_)
            | Entry::Worker(_)
            | Entry::RunUsage(_) => None,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Shows the block of the task in one line, or whole: what was sent and
    /// what is kept stay as they are.
    pub fn fold_context(&mut self, folded: bool) {
        self.folded = folded;
    }

    pub fn unsent_context(&self) -> Option<&str> {
        self.unsent_context.as_deref()
    }

    /// Says `line` under the transcript until the input line is empty.
    pub fn set_unsent_context(&mut self, line: String) {
        self.unsent_context = Some(line);
        self.generation += 1;
    }

    /// The end of an update: what was sent or cleared is not waiting.
    pub fn drop_sent_context(&mut self) {
        if self.composer.is_empty() && self.unsent_context.take().is_some() {
            self.generation += 1;
        }
    }

    /// The wrapped transcript at `width` columns.
    pub fn lines(&self, width: usize) -> std::sync::Arc<Vec<transcript::Line>> {
        self.cache.get(self, width)
    }

    pub fn scroll(&self) -> Scroll {
        self.scroll
    }

    pub fn set_scroll(&mut self, scroll: Scroll) {
        self.scroll = scroll;
    }

    /// What the last turn used, if its engine reported any. Stays until the
    /// next send.
    pub fn turn_usage(&self) -> Option<&usage::TurnUsage> {
        self.turn_usage.as_ref()
    }

    /// The `/cost` overlay, while it is shown.
    pub fn cost(&self) -> Option<&cost_view::CostView> {
        self.cost.as_ref()
    }

    pub fn cost_mut(&mut self) -> Option<&mut cost_view::CostView> {
        self.cost.as_mut()
    }

    /// Shows the `/cost` overlay.
    pub fn open_cost(&mut self, view: cost_view::CostView) {
        self.cost = Some(view);
    }

    pub fn close_cost(&mut self) {
        self.cost = None;
    }

    /// The usage settings the next usage line follows.
    pub fn set_usage_config(&mut self, config: crate::core::ai::config::UsageConfig) {
        self.usage_config = config;
    }

    /// What this pane used since it opened.
    pub fn session_usage(&self) -> &usage_view::Session {
        &self.session_usage
    }

    /// What this pane used since it opened, with what the engine reported of
    /// the turn in flight: each figure once.
    pub fn spent(&self) -> usage_view::Spent {
        // Only a turn in flight has an engine: an ended one is in the session.
        let turn = (self.turn_usage.iter()).chain(&self.usage_so_far);
        let turn = turn.filter(|_| !self.request_engine.is_empty());
        (turn.map(|usage| usage_view::Spent::of(&self.request_engine, usage)))
            .fold(self.session_usage.spent(), usage_view::Spent::plus)
    }

    /// What a worker of the run used: it is in [`Self::spent`] too.
    pub fn worker_spent(&self, key: WorkerKey) -> usage_view::Spent {
        self.worker_spent.get(&key).copied().unwrap_or_default()
    }

    /// Moves with every change of the transcript; the line cache keys on it.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The id events of the turn in flight must carry.
    pub fn turn(&self) -> u64 {
        self.turn
    }

    /// Where the stream is: `Thinking` from the send until the first
    /// non-empty text delta, `Answering` after, `None` when idle.
    pub fn stream_phase(&self) -> Option<StreamPhase> {
        match self.phase {
            Phase::Idle => None,
            Phase::Waiting { .. } => Some(StreamPhase::Thinking),
            Phase::Streaming => Some(StreamPhase::Answering),
        }
    }

    /// When the send of the stream in flight happened.
    pub fn stream_started(&self) -> Option<Instant> {
        self.started
    }

    /// The engine of the request as sent; empty when idle.
    pub fn stream_engine(&self) -> &str {
        &self.request_engine
    }

    /// The model of the request as sent; empty when idle or when the engine
    /// picked its own.
    pub fn stream_model(&self) -> &str {
        &self.request_model
    }

    /// Expands or collapses the most recent reasoning block. Returns whether
    /// anything changed: a block that still streams, or no block, is left
    /// alone.
    pub fn toggle_reasoning(&mut self) -> bool {
        let last = self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Reasoning(r) => Some(r),
            _ => None,
        });
        let Some(block) = last else {
            return false;
        };
        block.state = match block.state {
            ReasoningState::Streaming => return false,
            ReasoningState::Collapsed => ReasoningState::Expanded,
            ReasoningState::Expanded => ReasoningState::Collapsed,
        };
        self.generation += 1;
        true
    }

    /// `toggle_reasoning` that keeps the same content in view: a pinned view
    /// is anchored on (entry, row inside it), so rows added or removed above
    /// the viewport do not shift it. `width` and `height` are the transcript's.
    pub fn toggle_reasoning_at(&mut self, width: usize, height: usize) -> bool {
        let anchor = self.anchor(width, height);
        let changed = self.toggle_reasoning();
        if changed {
            self.restore(anchor, width, height);
        }
        changed
    }

    /// Keeps the content in view when the transcript was `old_width` wide and
    /// is now `new_width` wide (and `height` rows high).
    pub fn rewrap(&mut self, old_width: usize, new_width: usize, height: usize) {
        let anchor = self.anchor(old_width, height);
        self.restore(anchor, new_width, height);
    }

    /// The (entry, row inside it) the top of a pinned view sits on.
    fn anchor(&self, width: usize, height: usize) -> Option<(usize, usize)> {
        let Scroll::Pinned(_) = self.scroll else {
            return None;
        };
        let (lines, starts) = transcript::layout(self, width);
        let top = self.scroll.top(lines.len(), height);
        let entry = starts.iter().rposition(|&s| s <= top)?;
        Some((entry, top - starts[entry]))
    }

    /// Pins the view on `anchor` again, at the current wrapping.
    fn restore(&mut self, anchor: Option<(usize, usize)>, width: usize, height: usize) {
        let Some((entry, offset)) = anchor else {
            return;
        };
        let (lines, starts) = transcript::layout(self, width);
        let Some(&start) = starts.get(entry) else {
            return;
        };
        let end = starts.get(entry + 1).copied().unwrap_or(lines.len());
        // The entry may have lost rows (a collapsed block): stay inside it.
        let top = (start + offset).min(end.saturating_sub(1).max(start));
        let last = lines.len().saturating_sub(height);
        self.scroll = if top >= last {
            Scroll::Follow
        } else {
            Scroll::Pinned(top)
        };
    }

    /// A chat reopened from storage: the stored messages and no reasoning.
    pub fn resumed(origin_cwd: Option<PathBuf>, messages: Vec<Msg>) -> Self {
        let mut state = Self::new(origin_cwd);
        state.entries = messages.into_iter().map(Entry::Message).collect();
        state
    }

    /// Sends `text` to the engine `availability` names, with `system` as the
    /// pinned system prompt.
    pub fn send(&mut self, text: &str, availability: &Availability, system: &str) -> SendOutcome {
        self.send_at(text, availability, system, Instant::now())
    }

    /// `send` with the clock injected: `now` is when the stream starts.
    pub fn send_at(
        &mut self,
        text: &str,
        availability: &Availability,
        system: &str,
        now: Instant,
    ) -> SendOutcome {
        self.send_in(model_profiles::PROFILES, text, availability, system, now)
    }

    /// `send_at` with the profile `table` given (tests pass their own). The
    /// addendum of a row is for conversations only: workers, compaction and
    /// the summary never go through here and get none.
    fn send_in(
        &mut self,
        table: &[model_profiles::ModelProfile],
        text: &str,
        availability: &Availability,
        system: &str,
        now: Instant,
    ) -> SendOutcome {
        let Availability::Ready { engine, model } = availability else {
            return SendOutcome::Refused;
        };
        if text.trim().is_empty() {
            return SendOutcome::Refused;
        }
        if self.phase != Phase::Idle {
            self.push_system_once(BUSY);
            return SendOutcome::Refused;
        }
        // Room for this message and its answer.
        if self.messages().count() + 2 > MAX_MESSAGES {
            self.push_system_once(FULL);
            return SendOutcome::Refused;
        }
        let text = text.trim_end();
        self.entries.push(Entry::Message(Msg {
            role: Role::User,
            text: text.to_owned(),
            status: MsgStatus::Complete,
        }));
        self.outbox.push(store::StoredMessage {
            role: Role::User,
            text: text.to_owned(),
            status: MsgStatus::Complete,
            engine: engine.clone(),
            model: model.clone(),
            github_read: false,
        });
        // A user message nobody answered (cancelled while waiting, or an
        // error before any text) stays in the transcript but is not sent:
        // the engine never gets two user messages in a row.
        let all: Vec<&Msg> = self.messages().collect();
        let (sendable, history) = sendable_history(&all);
        // The memory block shares the history budget: its size comes off what
        // the history may take, and the newest message is kept whole whatever
        // is left. Only an adapter that carries it gets the block, and only
        // then does it take budget.
        let mut memory = self.turn_memory(text, engine);
        let told = std::mem::take(&mut self.told);
        let system = std::iter::once(system)
            .chain(told.iter().map(String::as_str))
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        // The profile addendum of an Ollama model is head text: the budget and
        // the fill below count it like the rest of the system prompt.
        let row = (engine == "ollama")
            .then(|| {
                model
                    .as_deref()
                    .and_then(|name| model_profiles::profile_in(table, name))
            })
            .flatten();
        let system = model_profiles::head(&system, row);
        // What left the window may ride along as a summary, counted against
        // the budget like the memory block. Only when something is omitted.
        let fit = |memory_text: &str| {
            let room = budget::budget(
                engine,
                self.window,
                &system,
                memory_text,
                self.tools_reserve,
            );
            (room, compact::context_for(&history, room))
        };
        let (mut room, mut context) = fit(memory.as_deref().unwrap_or_default());
        let mut summarized = false;
        if context.omitted
            && let Some(summary) = self.summary_block()
        {
            let joined = match memory.take() {
                Some(block) => format!("{block}\n\n{summary}"),
                None => summary,
            };
            (room, context) = fit(&joined);
            memory = Some(joined);
            summarized = true;
        }
        self.compaction.cancel();
        self.digest.cancel();
        self.end_side_run(true);
        self.compaction.sent(room);
        self.digest.sent();
        let memory_text = memory.as_deref().unwrap_or_default();
        // The app put the last reported external tools in the reserve when
        // the turn offers tools.
        self.fill_external = if self.tools_reserve > 0 {
            self.external_tools
        } else {
            0
        };
        self.fill = budget::fill(
            self.window,
            &system,
            memory_text,
            self.tools_reserve,
            &context.messages,
        )
        .map(|fill| ContextFill {
            fill,
            engine: engine.clone(),
            model: model.clone(),
        });
        let start = history.len() - context.messages.len();
        let oldest = sendable[start];
        // A summary that covers what is out replaces the marker.
        let covered = summarized && self.compaction.covers(start);
        self.place_marker(oldest, context.omitted && !covered);
        // The newest message is always sent whole: when it and the setup
        // pass the window, say so instead of cutting silently.
        if let Some(window) = self.window.filter(|&w| w > 0) {
            let newest = context
                .messages
                .last()
                .map_or(0, |m| budget::estimate_tokens(&m.content));
            let setup = budget::estimate_tokens(&system)
                + budget::estimate_tokens(memory_text)
                + self.tools_reserve;
            let over = setup + newest > window;
            // Once per overflow streak: the numbers change with every send,
            // so the kind is what is deduplicated, not the text.
            if over && !self.over_window_told {
                self.entries
                    .push(Entry::System(over_window(setup + newest, window)));
            }
            self.over_window_told = over;
        }
        self.turn += 1;
        // The key acts on the reply it was offered for, not on a later one.
        self.delegate = None;
        (self.turn_usage, self.usage_so_far) = (None, None);
        self.note_servers(&[]);
        self.clean_end = false;
        self.auto_typed = 0;
        self.auto_shelled = 0;
        self.typed_not_run = None;
        self.followed = None;
        self.expected_typed = None;
        self.text_since_tool = false;
        self.notice_since_tool = false;
        self.run_fallbacks = 0;
        self.masked = (0, None);
        self.phase = Phase::Waiting { slow: false };
        self.started = Some(now);
        self.clock_reset();
        self.request_model = model.clone().unwrap_or_default();
        self.request_engine = engine.clone();
        self.asked = Some((engine.clone(), model.clone()));
        self.turn_failure = None;
        self.generation += 1;
        self.scroll = Scroll::Follow;
        self.told_sent.clone_from(&told);
        SendOutcome::Sent {
            turn: self.turn,
            request: Box::new(ChatRequest {
                local_only: None,
                connectors: None,
                drive_grant: None,
                cache: Default::default(),
                families: crate::core::ai::tools::registry::FamilySet::LEGACY,
                engine: engine.clone(),
                model: model.clone(),
                system,
                memory,
                tools: Tools::Off,
                messages: context.messages,
                ollama: Default::default(),
                github_read: false,
                shell_blocked: false,
                typed: Vec::new(),
                cloud: None,
            }),
        }
    }

    /// Adds a system line unless the transcript already ends with it.
    pub(crate) fn push_system_once(&mut self, line: &str) {
        let entry = Entry::System(line.to_owned());
        if self.entries.last() != Some(&entry) {
            self.entries.push(entry);
        }
    }

    /// Keeps the truncation marker once, before the message at `oldest`
    /// (counting messages only), or removes it when nothing is omitted.
    fn place_marker(&mut self, oldest: usize, omitted: bool) {
        let marker = Entry::System(TRUNCATION_MARKER.to_owned());
        self.entries.retain(|e| *e != marker);
        if !omitted {
            return;
        }
        let at = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e, Entry::Message(_)))
            .nth(oldest)
            .map_or(self.entries.len(), |(i, _)| i);
        self.entries.insert(at, marker);
    }

    /// Applies one event of turn `turn`. Events of any other turn, and events
    /// while idle, are dropped.
    pub fn apply(&mut self, turn: u64, event: StreamEvent) -> Follow {
        self.apply_at(turn, event, Instant::now())
    }

    /// `apply` with the clock injected.
    pub fn apply_at(&mut self, turn: u64, event: StreamEvent, now: Instant) -> Follow {
        if turn != self.turn || self.phase == Phase::Idle {
            return Follow::Nothing;
        }
        if self.summarizing.is_some() {
            return self.apply_summary(event, now);
        }
        if !matches!(
            event,
            StreamEvent::ThinkingDelta(_)
                | StreamEvent::Usage(_)
                | StreamEvent::UsageSoFar(_)
                | StreamEvent::Reading
                | StreamEvent::ExternalTools(..)
                | StreamEvent::Masked { .. }
        ) {
            self.generation += 1;
        }
        // The engine answered: the model has heard the lines of the request.
        if !matches!(
            event,
            StreamEvent::Slow
                | StreamEvent::Reading
                | StreamEvent::Notice(_)
                | StreamEvent::Error(_)
                | StreamEvent::Usage(_)
                | StreamEvent::UsageSoFar(_)
                | StreamEvent::ExternalTools(..)
                | StreamEvent::Masked { .. }
        ) {
            self.told_sent.clear();
        }
        match event {
            StreamEvent::Slow => {
                if let Phase::Waiting { slow } = &mut self.phase {
                    *slow = true;
                    self.clock_said_slow(now);
                }
                Follow::Nothing
            }
            StreamEvent::Reading => {
                self.clock_read(now);
                Follow::Nothing
            }
            // The same `gh` failure twice is two failures: it counts instead
            // of being dropped like a repeated notice.
            StreamEvent::Notice(line) if line.starts_with(GH_FAILED_NOTICE) => {
                self.notice_since_tool = true;
                self.push_collapsing_line(line.clone(), line);
                Follow::Nothing
            }
            // The same files may change again, and the same reason apply:
            // every run says its own.
            StreamEvent::Notice(line)
                if [FILES_NOTICE, FILES_SKIPPED, RAN_UNASKED]
                    .iter()
                    .any(|start| line.starts_with(start)) =>
            {
                self.notice_since_tool = true;
                self.files_line(line);
                Follow::Nothing
            }
            StreamEvent::Notice(line) => {
                self.notice_since_tool = true;
                let entry = Entry::System(line);
                if !self.entries.contains(&entry) {
                    self.entries.push(entry);
                }
                Follow::Nothing
            }
            StreamEvent::UsageSoFar(usage) => {
                self.usage_so_far = Some(self.named(*usage));
                Follow::Nothing
            }
            StreamEvent::Usage(usage) => {
                let usage = self.named(*usage);
                self.usage_so_far = None;
                match self.turn_usage.as_mut() {
                    Some(sum) => sum.merge(&usage),
                    None => self.turn_usage = Some(usage),
                }
                Follow::Nothing
            }
            StreamEvent::ExternalTools(tokens, servers) => {
                self.note_servers(&servers);
                // This turn's report replaces what the send counted.
                if let Some(context) = self.fill.as_mut() {
                    context.fill.used =
                        context.fill.used.saturating_sub(self.fill_external) + tokens;
                }
                self.fill_external = tokens;
                self.external_tools = tokens;
                Follow::Nothing
            }
            // Told every turn that masks something, so not deduplicated.
            StreamEvent::Masked { secrets, personal } => {
                self.masked.0 += secrets;
                if secrets > 0 {
                    let text = engine::masked_lines(self.masked.0, 0).remove(0);
                    let told = self.masked.1.replace(text.clone());
                    let row = told.and_then(|told| {
                        self.entries
                            .iter_mut()
                            .rfind(|e| matches!(e, Entry::System(t) if *t == told))
                    });
                    match row {
                        Some(row) => *row = Entry::System(text),
                        None => self.entries.push(Entry::System(text)),
                    }
                }
                self.entries.extend(
                    engine::masked_lines(0, personal)
                        .into_iter()
                        .map(Entry::System),
                );
                Follow::Nothing
            }
            StreamEvent::Delta(text) => self.push_delta(&text, now),
            StreamEvent::ToolCall {
                id,
                name,
                summary,
                server,
                ..
            } => {
                self.note_call(id, &name, server.map(|of| *of), now);
                self.start_call(id, now);
                self.tool_call(id, name, summary);
                Follow::Nothing
            }
            StreamEvent::ToolLive { id, lines } => {
                self.tool_live(id, lines, now);
                Follow::Nothing
            }
            StreamEvent::ToolEnded { id } => {
                self.tool_ended(id);
                Follow::Nothing
            }
            StreamEvent::ToolResult {
                id,
                status,
                summary,
                work,
            } => {
                self.note_result(id, work);
                self.tool_result(id, status, summary);
                Follow::Nothing
            }
            // The app tracks it before `apply`, so a stale event blocks too.
            StreamEvent::GithubStarted => Follow::Nothing,
            StreamEvent::NoteTaken(text) => {
                self.note_taken(text);
                Follow::Nothing
            }
            StreamEvent::ThinkingDelta(text) => {
                if self.push_thinking(&text, now) {
                    self.generation += 1;
                }
                Follow::Nothing
            }
            StreamEvent::Done(_) => {
                // The answer now sits in the context the next turn carries.
                let answer = self
                    .answer_mut()
                    .map_or(0, |a| budget::estimate_tokens(&a.text));
                if let Some(f) = self.fill.as_mut() {
                    f.fill.used += answer;
                }
                let line = if self.phase != Phase::Streaming {
                    Some(NO_ANSWER.to_owned())
                } else {
                    // Text came before a tool call, but the last round said
                    // nothing, and no notice has said why.
                    (!self.text_since_tool && !self.notice_since_tool)
                        .then(|| AFTER_TOOL_NO_ANSWER.to_owned())
                };
                self.finish(MsgStatus::Complete, line, now);
                Follow::Nothing
            }
            StreamEvent::Error(ChatError::Interrupted) => {
                self.finish(MsgStatus::Interrupted, Some(INTERRUPTED.to_owned()), now);
                Follow::Nothing
            }
            StreamEvent::Error(ChatError::Truncated) => {
                self.finish(MsgStatus::Truncated, Some(TOO_LONG.to_owned()), now);
                Follow::Nothing
            }
            StreamEvent::Error(ChatError::Failed(message)) => {
                self.finish(MsgStatus::Error, Some(message), now);
                Follow::Nothing
            }
            StreamEvent::Error(ChatError::Jail(reason)) => {
                self.finish(MsgStatus::Error, Some(jail_error(&reason)), now);
                Follow::Nothing
            }
        }
    }

    /// The reasoning block of the turn in flight, if it has started one.
    fn live_reasoning(&self) -> Option<&Reasoning> {
        if self.phase == Phase::Idle {
            return None;
        }
        self.entries.iter().rev().find_map(|e| match e {
            Entry::Reasoning(r) if r.state == ReasoningState::Streaming => Some(r),
            _ => None,
        })
    }

    fn live_reasoning_mut(&mut self) -> Option<&mut Reasoning> {
        if self.phase == Phase::Idle {
            return None;
        }
        self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Reasoning(r) if r.state == ReasoningState::Streaming => Some(r),
            _ => None,
        })
    }

    /// Adds reasoning text to the turn's block, starting it on the first
    /// piece. Dropped once the answer has started, and past the cap. Returns
    /// whether the transcript changed.
    fn push_thinking(&mut self, text: &str, now: Instant) -> bool {
        if text.is_empty() || self.phase == Phase::Streaming {
            return false;
        }
        if self.live_reasoning().is_none() {
            self.entries.push(Entry::Reasoning(Reasoning {
                text: String::new(),
                state: ReasoningState::Streaming,
                started: now,
                tenths: 0,
            }));
        }
        let Some(block) = self.live_reasoning_mut() else {
            return false;
        };
        let room = REASONING_CAP - block.text.len();
        let mut cut = text.len().min(room);
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        block.text.push_str(&text[..cut]);
        true
    }

    /// Folds the live reasoning block into its one line, with the seconds it
    /// took.
    fn collapse_reasoning(&mut self, now: Instant) {
        if let Some(block) = self.live_reasoning_mut() {
            let ms = now.saturating_duration_since(block.started).as_millis();
            block.tenths = u32::try_from((ms + 50) / 100).unwrap_or(u32::MAX);
            block.state = ReasoningState::Collapsed;
        }
    }

    /// Appends a delta to the answer, creating it on the first one.
    fn push_delta(&mut self, text: &str, now: Instant) -> Follow {
        if text.is_empty() {
            return Follow::Nothing;
        }
        if self.phase != Phase::Streaming {
            self.collapse_reasoning(now);
            self.entries.push(Entry::Message(Msg {
                role: Role::Assistant,
                text: String::new(),
                status: MsgStatus::Complete,
            }));
            self.phase = Phase::Streaming;
        }
        self.text_since_tool = true;
        let Some(answer) = self.answer_mut() else {
            return Follow::Nothing;
        };
        let room = ANSWER_CAP - answer.text.len();
        if text.len() <= room {
            answer.text.push_str(text);
            return Follow::Nothing;
        }
        let mut cut = room;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        answer.text.push_str(&text[..cut]);
        self.finish(MsgStatus::Truncated, Some(TOO_LONG.to_owned()), now);
        // Anything the engine still sends belongs to a turn nobody awaits.
        self.turn += 1;
        Follow::CancelEngine
    }

    /// The assistant message being written: the last message entry. System
    /// lines can follow it (a refused send adds BUSY), and no user message is
    /// appended while a turn is in flight.
    fn answer_mut(&mut self) -> Option<&mut Msg> {
        if self.phase != Phase::Streaming {
            return None;
        }
        self.entries.iter_mut().rev().find_map(|e| match e {
            Entry::Message(m) => Some(m),
            Entry::System(_)
            | Entry::Reasoning(_)
            | Entry::Memory(_)
            | Entry::Tool(_)
            | Entry::Usage(_)
            | Entry::Worker(_)
            | Entry::RunUsage(_) => None,
        })
    }

    /// `usage` with the model of the request when the engine named none.
    fn named(&self, mut usage: usage::TurnUsage) -> usage::TurnUsage {
        if usage.model.is_none() && !usage.multi_model && !self.request_model.is_empty() {
            usage.model = usage::model_id(&self.request_model);
        }
        usage
    }

    /// Ends the turn: the partial answer, if any, gets `status`, and an
    /// optional system line is added.
    fn finish(&mut self, status: MsgStatus, line: Option<String>, now: Instant) {
        // Ended before any event: the lines did not get through, so the next
        // request carries them again, ahead of any newer one.
        if !self.told_sent.is_empty() {
            let mut lines = std::mem::take(&mut self.told_sent);
            lines.append(&mut self.told);
            self.told = lines;
        }
        // The engine never told the whole of what this is a part of.
        if let Some(mut so_far) = self.usage_so_far.take() {
            so_far.partial = true;
            match self.turn_usage.as_mut() {
                Some(sum) => sum.merge(&so_far),
                None => self.turn_usage = Some(so_far),
            }
        }
        // A turn that did not end well used more than the engine reported.
        if status != MsgStatus::Complete
            && let Some(usage) = self.turn_usage.as_mut()
        {
            usage.partial = true;
        }
        let wall = self.started.map(|at| {
            u64::try_from(now.saturating_duration_since(at).as_millis()).unwrap_or(u64::MAX)
        });
        if let Some(usage) = self.turn_usage.as_mut() {
            usage.wall_ms = wall;
        }
        if let Some(usage) = self.turn_usage.clone() {
            self.session_usage
                .add(&self.request_engine, usage_view::Run::Chat, &usage);
            self.usage_outbox.push(usage::Pending {
                role: "chat",
                worker: None,
                engine: self.request_engine.clone(),
                usage,
            });
        }
        // Read before the engine is handed to the saved answer below.
        let usage_line = self.usage_line_for(status);
        // A passive note, shown whether or not the usage line is on.
        let limit_note = self
            .turn_usage
            .as_ref()
            .and_then(|usage| usage::turn_note(usage, self.usage_config.turn_tokens()));
        self.collapse_reasoning(now);
        self.settle_tool_rows();
        // Only the answer text is saved: reasoning is not a message, and a
        // turn that never answered leaves no assistant message to save.
        let answer = self.answer_mut().map(|answer| {
            answer.status = status;
            answer.text.clone()
        });
        if let Some(text) = answer {
            self.outbox.push(store::StoredMessage {
                role: Role::Assistant,
                text,
                status,
                engine: std::mem::take(&mut self.request_engine),
                model: (!self.request_model.is_empty()).then(|| self.request_model.clone()),
                github_read: false,
            });
        }
        if let Some(line) = line {
            self.entries.push(Entry::System(line));
        }
        self.expected_typed = None;
        if let Some(number) = self.typed_not_run.take() {
            let followed = self.followed.take() == Some(number);
            self.entries
                .push(Entry::System(waiting_for_enter(number, followed)));
        }
        if let Some(line) = usage_line {
            self.entries.push(Entry::Usage(line));
        }
        if let Some(note) = limit_note {
            self.entries.push(Entry::System(note));
        }
        self.phase = Phase::Idle;
        self.started = None;
        self.clock_reset();
        self.request_model.clear();
        self.request_engine.clear();
    }

    /// What a worker turn of the run used, waiting for the store like a chat
    /// turn's. It counts in this session; it is not a turn and raises no
    /// per-turn note.
    pub fn record_worker_usage(&mut self, key: WorkerKey, engine: &str, usage: usage::TurnUsage) {
        self.session_usage
            .add(engine, usage_view::Run::Side, &usage);
        let spent = self.worker_spent.entry(key).or_default();
        *spent = spent.plus(usage_view::Spent::of(engine, &usage));
        self.usage_outbox.push(usage::Pending {
            role: "worker",
            worker: Some(format!("{}.{}", key.run.0, key.worker.0)),
            engine: engine.to_owned(),
            usage,
        });
    }

    /// The usage line of the turn that ends with `status`, when the setting is
    /// on: a clean end without a record reads `no data`; an unclean end gets
    /// one only if it has a record. The coordinator's turn of a run says so.
    fn usage_line_for(&self, status: MsgStatus) -> Option<String> {
        let usage = self.turn_usage.as_ref();
        if !self.usage_config.line() || (usage.is_none() && status != MsgStatus::Complete) {
            return None;
        }
        let billing = self.usage_config.billing(&self.request_engine);
        let line = usage_view::usage_line(usage, billing);
        Some(if self.orch_turn_in_flight() {
            usage_view::coordinator_line(line)
        } else {
            line
        })
    }

    /// The compaction or summary run ended: its usage, if it reported any,
    /// waits for the store. `cut` when it did not end well.
    fn end_side_run(&mut self, cut: bool) {
        if let Some(pending) = self.side_run.take().and_then(|run| run.end(cut)) {
            self.session_usage
                .add(&pending.engine, usage_view::Run::Side, &pending.usage);
            self.usage_outbox.push(pending);
        }
    }

    /// Stops the turn in flight, keeping the partial answer.
    pub fn cancel(&mut self) -> Follow {
        self.cancel_at(Instant::now())
    }

    /// `cancel` with the clock injected.
    pub fn cancel_at(&mut self, now: Instant) -> Follow {
        if self.phase == Phase::Idle {
            return Follow::Nothing;
        }
        self.clean_end = false;
        if self.summarizing.is_some() {
            return self.cancel_summary();
        }
        self.auto_apply_turn_over(self.turn);
        self.finish(MsgStatus::Cancelled, None, now);
        self.turn += 1;
        self.generation += 1;
        Follow::CancelEngine
    }
}

#[cfg(test)]
mod anchor_tests;
#[cfg(test)]
mod applied_tests;
#[cfg(test)]
mod auto_apply_tests;
#[cfg(test)]
mod compact_tests;
#[cfg(test)]
mod context_tests;
#[cfg(test)]
mod digest_tests;
#[cfg(test)]
mod end_note_tests;
#[cfg(test)]
mod folder_picker_tests;
#[cfg(test)]
mod folder_tests;
#[cfg(test)]
mod github_block_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod local_memory_tests;
#[cfg(test)]
mod memory_line_tests;
#[cfg(test)]
mod memory_tests;
#[cfg(test)]
mod model_profiles_tests;
#[cfg(test)]
mod note_tests;
#[cfg(test)]
mod reasoning_tests;
#[cfg(test)]
mod run_trace_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod step_check_tests;
#[cfg(test)]
mod stream_tests;
#[cfg(test)]
mod summary_tests;
#[cfg(test)]
mod tag_editor_tests;
#[cfg(test)]
mod tool_tests;
#[cfg(test)]
mod tool_use_tests;
#[cfg(test)]
mod wait_tests;
#[cfg(test)]
mod window_tests;
#[cfg(test)]
mod worker_row_tests;
