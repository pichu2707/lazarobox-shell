use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::core::tasks::board_view::BoardText;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEvent};

use crate::core::ai::tools::remote::Remote;
use crate::core::{
    ai::config::{LocalRule, RepoPolicy},
    ai::{
        Detection,
        agents::{AgentClock, AgentKey},
        chat::{
            ChatState, Follow, Phase,
            copy::ChatCopy,
            engine::{
                CallId, ChatRequest, Decision, MCP_VERIFIED, OrchSend, ScreenText, StreamEvent,
            },
            folder::{Probed, Purpose as FolderPurpose, Refusal},
            folder_picker::{Completion, Source as PickerSource},
            list::fit,
            notify::{AlertGroup, Ended, body, plays_sound, should_notify},
            prompts::Resolved,
            review::BatchEvent,
            store::{StoreCmd, StoreReply},
            wrap::text_width,
        },
        config::{AiConfig, ManagedServer, NotifyMode, Profile, Task},
        gguf,
        hf::{AccountAsk, AccountReply, Answer, Ask, End, Job, TokenFacts},
        jail::{JailOff, JailSupport},
        marks::ToolGlyph,
        memory::{
            local::port::{LocalCmd, LocalReply},
            offer::ServerOffer,
            port::{MemCmd, MemReply, Reason},
        },
        ollama_lib::{self, Pull},
        orchestra::{RunId, WorkerKey, event::OrchestraEvent, run::UserChoice},
        picker::{DeleteAsk, InstallAsk, InstallReply},
        tools::{GIT_INIT_DONE, github::GhRepo, report::RunReport, stage::BatchId},
    },
    build_jobs,
    clipboard::{self, Tool},
    config::{BarPosition, BarPositions, Config, ConfigEdit},
    copy::{
        CopyCommand, CopyMotion, CopyState, Geometry, Highlight, Point, SelectionKind, TooLarge,
        join, osc52,
    },
    keys::{Hold, backspace_alias, encode_key, encode_paste},
    layout::{
        Axis, Direction, MIN_PANE, Node, PaneId, PaneIds, Rect, Removal, SplitError, Tiling,
        neighbour, pane_at, tile,
    },
    link_list::{LinkList, ListAction},
    menu::{MenuCommand, MenuState},
    pane::{CursorKind, CursorShape, Pane, PaneSize},
    prefix::{self, Binding, Group, PREFIX_TREE, PrefixAction, Step},
    probe::Probe,
    pty::{PtyEvent, SpawnSpec},
    tasks::{
        TaskId,
        launch::{Link, TaskGitCmd, TaskGitReply, TaskKey},
    },
    update::{Fallback, InstallEnv, UpdateAction},
};

mod agents;
mod applied;
mod auto_apply;
mod auto_run;
mod chat;
mod chat_copy;
mod compact;
mod connector;
mod context;
mod cost;
mod digest;
pub(crate) mod ended;
mod folder;
mod github;
mod handoff;
mod history;
mod hub;
mod install;
mod links;
mod loadout;
mod local_memory;
mod local_only;
mod model_delete;
mod notes;
mod offer;
mod orchestra;
mod picker;
mod probe;
mod project_memory;
mod resume_block;
mod review;
mod run;
mod run_move;
mod run_resume;
mod run_store;
mod run_view;
mod screen;
mod scroll;
mod star;
mod summary;
mod tags;
mod tasks;
pub use tasks::Board;
mod tool;
mod typed_run;
mod write;

use auto_run::RunSlot;
pub use auto_run::{CALL_OVER, PANE_GONE, RunEvent, RunScope};
pub use run_move::{ShellReading, ShellSearch};
use tool::ToolEvent;
pub use tool::{CANCELLED, DECLINED};

/// Rows of history kept by the emulator.
const SCROLLBACK_LINES: usize = 10_000;

/// Shown when `Prefix n` (save a note) is pressed on a pane that is not a chat.
/// The notice once the llama-server a menu save turned on answers.
const MANAGED_READY: &str = "llama-server is ready";

const NOTE_CHAT_ONLY: &str = "Save as note is for chat panes; open one with Ctrl+Space c";
/// Notice of the summary key on a pane that is not a chat.
const SUMMARY_CHAT_ONLY: &str = "The summary is for chat panes; open one with Ctrl+Space c";
/// Notice of the memory-line key on a pane that is not a chat.
const MEMORY_CHAT_ONLY: &str = "The memory line is for chat panes; open one with Ctrl+Space c";
/// Notice for the tag key on a shell pane.
const TAGS_CHAT_ONLY: &str = "Tags are for chat panes; open one with Ctrl+Space c";
/// Notice for the tag key with no conversation store.
const TAGS_NEED_HISTORY: &str = "Tags need the conversation history";

/// Byte sent to the child when the prefix is pressed twice (NUL, Ctrl+Space).
const PREFIX_LITERAL: u8 = 0x00;
const ALIAS_LITERAL: u8 = 0x1D;

/// Where the user's keys go. Independent from `AppMode`, which is what is viewed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InputMode {
    /// Keys are encoded and sent to the child.
    #[default]
    Terminal,
    /// The prefix was pressed; the next key picks an action.
    Prefix,
    /// Read-only scrollback navigation.
    Copy(CopyState),
    /// A cursor and a selection over a chat transcript; the view stays in
    /// the chat.
    ChatCopy(ChatCopy),
    /// A group is open (WINDOW, TAB, GO, BUFFER); the next key picks its binding.
    Group(&'static Group),
    /// Pane resize mode; its keys arrive with the resize slice.
    Resize,
    /// Waiting for a yes/no answer.
    Confirm(Confirm),
    /// The list of a pane's links is open; `App.link_list` holds it.
    Links,
    /// The agent overview is open; `App.agents` holds its selection.
    Agents,
    /// The task board covers the tab; `App.tasks` holds it.
    Tasks,
    /// The config menu is open; `App.menu` holds its state (invariant:
    /// `menu.is_some() == (input == Menu)`).
    Menu,
}

/// What a pending confirmation asks about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Confirm {
    /// Waiting for `y` to quit.
    Quit,
    /// Waiting for `y` to close the focused pane.
    ClosePane,
    /// Waiting for `y` to close the active tab.
    CloseTab,
    /// Waiting for `y` to close the focused pane, whose command a chat waits
    /// for (a run in flight, or one the user ran from a typed line).
    ClosePaneWaited,
    /// Waiting for `y` to close the active tab, with such a pane in it.
    CloseTabWaited,
}

impl InputMode {
    /// Text of the statusline mode block.
    pub fn label(self) -> &'static str {
        match self {
            Self::Terminal => "TERMINAL",
            Self::Prefix => "PREFIX",
            Self::Copy(_) | Self::ChatCopy(_) => "COPY",
            Self::Group(group) => group.label,
            Self::Resize => "RESIZE",
            Self::Confirm(Confirm::Quit) => "Quit? (y/n)",
            Self::Confirm(Confirm::ClosePane) => "Close pane? (y/n)",
            Self::Confirm(Confirm::CloseTab) => "Close tab? (y/n)",
            Self::Confirm(Confirm::CloseTabWaited) => {
                "Close tab? a command the chat waits for is running (y/n)"
            }
            Self::Confirm(Confirm::ClosePaneWaited) => {
                "Close pane? a command the chat waits for is running (y/n)"
            }
            Self::Menu => "MENU",
            Self::Links => "LINKS",
            Self::Agents => "AGENTS",
            Self::Tasks => "TASKS",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum AppEvent {
    Key(KeyEvent),
    /// A mouse event. Only the vertical wheel does anything.
    Mouse(MouseEvent),
    Paste(String),
    Resize {
        cols: u16,
        rows: u16,
    },
    /// Something a pane's child did.
    Pty(PaneId, PtyEvent),
    /// A pane's child working directory, as last read by the runtime.
    Cwd(PaneId, PathBuf),
    /// The program of a pane became a session on another machine, changed
    /// host, or ended (`None`).
    Remote(PaneId, Option<Remote>),
    /// Spawning the child of a pane failed; carries the error text.
    SpawnFailed(PaneId, String),
    /// The runtime wrote the menu draft to `config.toml`.
    ConfigSaved,
    /// The save was refused or failed; carries the one-line footer text.
    ConfigSaveFailed(String),
    /// One engine detection run finished. An empty `Detection` means it failed.
    EnginesDetected(Detection),
    /// An event of a chat turn: the pane, the turn id it was started with, and
    /// what the engine task reported.
    Chat(PaneId, u64, StreamEvent),
    /// The answer to `Effect::ProbeFolder`: the resolved folder and its
    /// verdict, or why it is refused.
    FolderProbed {
        pane: PaneId,
        purpose: FolderPurpose,
        result: Result<Probed, Refusal>,
    },
    /// The answer to `Effect::ResetGuard` for a vault that held values: the
    /// pane tells its conversation the placeholders are gone.
    GuardReset(PaneId),
    /// The answer to `Effect::ProbeOrigin`: what the `origin` of `folder`
    /// says about GitHub, for `/github`.
    OriginProbed {
        pane: PaneId,
        folder: PathBuf,
        repo: GhRepo,
    },
    /// The answer to `Effect::CheckRepo`: whether `cwd`, the folder the chat
    /// had when it asked, is now part of a repository.
    RepoChecked {
        pane: PaneId,
        cwd: PathBuf,
        /// `None`: the look could not tell.
        found: Option<bool>,
    },
    /// The answer to `Effect::ProbeFolders`: every candidate, judged.
    FoldersProbed {
        pane: PaneId,
        /// The picker that asked.
        id: u64,
        found: Vec<(PickerSource, Result<Probed, Refusal>)>,
        /// An earlier request was still on the disk, so none was made.
        busy: bool,
    },
    /// The answer to `Effect::CompleteFolder`: the directory names for the
    /// field text that was sent.
    FolderCompleted {
        pane: PaneId,
        id: u64,
        text: String,
        found: Completion,
    },
    /// What the memory worker answered. It may arrive after its pane is gone.
    Memory(MemReply),
    /// What the local memory thread answered (`.lzr/`). It may arrive after
    /// its pane is gone.
    LocalMemory(LocalReply),
    /// The git thread of the task board answered.
    TaskGit(TaskGitReply),
    /// The store thread answered a command of a pane.
    Store(StoreReply),
    /// The background update check answered (or the cache was read): the
    /// newer version to announce, if any. Never carries an action.
    UpdateChecked(Option<String>),
    /// What still runs in the panes (see `Effect::ListRunning`): one
    /// command per job, for the quit prompt.
    StillRunning(Vec<String>),
    /// The llama-server this lazarobox started is answering another
    /// lazarobox (see `Effect::ListRunning`): quitting cuts that reply.
    ServerAnswersOthers,
    /// The runtime prepared the system prompt of a chat pane (see
    /// `Effect::PreparePrompt`): the resolved prompt with the workspace
    /// block, and the notices of the override files it skipped.
    PromptReady(PaneId, Resolved),
    /// One step of the thinking-indicator animation. The runtime sends it
    /// only while a chat stream runs.
    AnimTick,
    /// Time passed while a chat waits for memory: the waits older than
    /// `MEMORY_WAIT` are given up. The runtime sends it only while
    /// `memory_waiting` holds.
    MemoryTick,
    /// What the runtime found out about a run in pane `.0` (design D21).
    Run(PaneId, RunEvent),
    /// The answer to `Effect::ProbeShells` (#1131).
    ShellsProbed(Box<ShellSearch>, Vec<ShellReading>),
    /// What the run manager said about the orchestrator run of chat `.0`
    /// (agent-orchestrator D1): a worker row, a failure, the run's end.
    Orchestra(PaneId, OrchestraEvent),
    /// The terminal window gained (`true`) or lost (`false`) the focus, as
    /// the terminal reports it. A terminal that does not report it never
    /// sends this, and the window counts as focused.
    WindowFocus(bool),
    /// What the notification test did (a footer line), from the runtime.
    NotifyTested(String),
    /// A desktop notice of an agent alert did not go out: the alert text.
    AlertUnshown(String),
    /// How the start of the llama-server a menu save turned on went: the
    /// error is the one reason, already safe to show.
    ManagedStarted(Result<(), String>),
    /// What happened to the batch of chat `.0` outside a model turn (close,
    /// orphan review, apply, discard).
    Batch(PaneId, BatchEvent),
    /// The runtime's poll of the batches it holds, by pane: the badges, and
    /// the review a clean end of a turn leaves to open (local-model-writes D1).
    Badges(std::collections::HashMap<PaneId, crate::core::ai::chat::review::Badge>),
    /// The Hub answered `Effect::HubAsk` (or the request failed, with its
    /// message). It names the request it answers.
    HubReply(Ask, Result<Answer, String>),
    /// The Ollama library answered `Effect::OllamaAsk` (or the request
    /// failed, with its message). It names the request it answers.
    OllamaReply(ollama_lib::Ask, Result<ollama_lib::Answer, String>),
    /// The bytes done of the running download (Hugging Face or an Ollama
    /// pull), and its total.
    DownloadProgress {
        done: u64,
        total: u64,
    },
    /// The running download (Hugging Face or an Ollama pull) ended.
    DownloadEnd(End),
    /// The bytes on disk of the llama-server archive that downloads, for the
    /// request `id`.
    InstallProgress {
        id: u64,
        done: u64,
        total: u64,
    },
    /// The result of the install step the wizard asked for; it names the
    /// request it answers.
    InstallReply(u64, Result<InstallReply, String>),
    /// The result of `Effect::DeleteModel` or `Effect::DeleteFiles`. For a
    /// file, the target's size is what the delete freed.
    DeleteReply {
        ask: DeleteAsk,
        answer: Result<(), String>,
    },
    /// The result of `Effect::MeasureModel`: the target carries the size and
    /// the parts, or the reason the file cannot be deleted.
    DeleteMeasured {
        ask: DeleteAsk,
        answer: Result<(), String>,
    },
    /// A notice about the install (an attestation that was not verified):
    /// shown, not swallowed.
    InstallWarning(String),
    /// A newer llama.cpp build exists; shown unless a notice is already up.
    InstallNewer(String),
    /// What the runtime found for `Effect::HfAccount`.
    HfAccount(AccountReply),
    /// What became of `Effect::SendIssue`.
    IssueSent(crate::core::menu::feedback::SendReply),
    /// The opener of `Effect::OpenUrl` failed on this link.
    OpenFailed(String),
    /// The start-up check of the GitHub star prompt answered (once a run).
    StarChecked(crate::core::star::Due),
    /// What became of `Effect::StarRepo`.
    Starred(crate::core::star::StarReply),
    /// The probe numbered `.0` ended (see `Effect::McpProbe`). A report whose
    /// number is not the last asked for is a superseded probe's and is dropped.
    McpProbe(u64, crate::core::ai::mcp_catalog::checks::Probed),
    /// What `Effect::LoadPresence` read.
    McpPresence(crate::core::ai::mcp_catalog::presence::Presence),
    /// What became of `Effect::SaveSecret`: the notice, saved or refused.
    SecretSaved(Result<String, String>),
    /// What became of `Effect::DeleteBackup`.
    BackupDeleted(Result<String, String>),
    /// What became of `Effect::EditApproval`: its one-line notice.
    ApprovalSet(Result<String, String>),
    /// What became of `Effect::SaveKit`: the kit asked for, and its one-line notice.
    KitSaved(crate::core::ai::config::AgentKit, Result<String, String>),
    /// What became of `Effect::ConnectGoogle`: its one-line notice, which
    /// never holds a value.
    GoogleConnected(crate::core::config_append::Connected),
    /// The Connect Google plan of `Effect::PlanGoogle`, or why there is none.
    GooglePlan(Result<Box<crate::core::ai::mcp_catalog::connect::Preview>, String>),
    /// What `Effect::LoadPresence` read of the OAuth client file, for the
    /// Connect Google screen: its id (never the secret), `None` when there
    /// is no file, or why it is refused.
    GoogleClient(Result<Option<String>, String>),
    /// The link session of `google` moved on: the link to open, or its end.
    McpLink(crate::core::ai::mcp_catalog::link::Step),
    /// The answer to `Effect::LinkGsc`: the login line to confirm, or the
    /// notice of the check that failed; and the notice that the saved copy
    /// of the lazarobox client was used because the fetch failed.
    GscLine(Result<String, String>, Option<String>),
    /// What became of the `Effect::CopyLocal` numbered `seq`: `Err` carries
    /// the short reason.
    Clipboard {
        seq: u64,
        result: Result<(), String>,
    },
    /// The prefix probe's clock: sent every second while the probe waits
    /// (see [`App::probe_waiting`]).
    ProbeTick,
    /// `Effect::SaveProbe` failed; the error is the one reason, safe to show.
    ProbeSaveFailed(String),
    /// What a dropped command of the chat of a pane changed.
    FilesLeft(PaneId, u64, Vec<String>),
}

/// How the menu closed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Outcome {
    /// The draft stays as the live config.
    Saved,
    /// The config returns to the values captured at open.
    Reverted,
}

/// Side effects requested by `App::update`, executed by the runtime.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Effect {
    /// Read which of the candidate shells has the terminal, and its folder.
    /// The runtime answers with `AppEvent::ShellsProbed` (#1131).
    ProbeShells(Box<ShellSearch>),
    /// Read off the loop whether `found`, where the new shell of pane
    /// `target` is, and `shown`, the folder the question of `call` named, are
    /// one folder. The runtime answers with `RunEvent::Folders` (#1131).
    CompareFolders {
        target: PaneId,
        call: CallId,
        found: PathBuf,
        shown: PathBuf,
    },
    WritePty(PaneId, Vec<u8>),
    ResizePty(PaneId, PaneSize),
    /// Start a child for a new pane.
    SpawnPane(PaneId, SpawnSpec),
    /// Terminate a pane's child without blocking the loop.
    ClosePane(PaneId),
    /// The program of a pane ended and the pane stays: `list_panes` says so.
    PaneEnded(PaneId),
    /// Write the menu-owned keys to `config.toml`. The runtime answers with
    /// exactly one `ConfigSaved` or `ConfigSaveFailed`.
    SaveConfig(Vec<ConfigEdit>),
    /// Hand a finished OSC 52 sequence to the host terminal.
    SetClipboard(Vec<u8>),
    /// Put `text` on the clipboard with the local tool the app was given
    /// (see [`App::with_clipboard`]). The runtime answers with one
    /// `AppEvent::Clipboard` carrying the same `seq`.
    CopyLocal {
        seq: u64,
        text: String,
    },
    /// Remember the prefix probe's result for a terminal row. The runtime
    /// writes it at once and answers only a failure, with
    /// `AppEvent::ProbeSaveFailed`.
    SaveProbe {
        key: String,
        outcome: crate::core::probe::Outcome,
    },
    /// Open this link in the browser through the host's opener. Only emitted
    /// when the runtime said it has one (see [`App::with_opener`]).
    OpenUrl(String),
    /// Send the Feedback request with the user's `gh` (open-links S4): find
    /// similar open issues (and create the issue when there are none),
    /// create it, or add it to one as a comment. Off the loop; the runtime
    /// answers with one `AppEvent::IssueSent`. Only emitted on the user's
    /// Ctrl+S or Enter, one at a time.
    SendIssue(Box<crate::core::menu::feedback::Request>),
    /// Star the repository with the user's `gh` (goal #744): only on the
    /// user's `g` on the star prompt. Off the loop; the runtime marks the
    /// prompt answered and answers with one `AppEvent::Starred`.
    StarRepo,
    /// Write the star mark: answered for good (`false`: the page was opened
    /// or named), or dismissed by the running version now (`true`).
    StarMark {
        dismissed: bool,
    },
    /// Probe this declared MCP server, after the user's `y`; the runtime
    /// answers with one `AppEvent::McpProbe`. One at a time.
    McpProbe(u64, Box<crate::core::ai::config::McpServer>),
    /// Stop the MCP probe that runs (Esc).
    CancelMcpProbe,
    /// The Connectors area opened: read `config.toml` and `secrets.toml`
    /// (read only); the runtime answers with one `AppEvent::McpPresence`.
    LoadPresence,
    /// Save one value of `secrets.toml` (mcp-secrets, Menu save): sent only by
    /// a confirmed secret field. The runtime answers with one
    /// `AppEvent::SecretSaved`.
    SaveSecret {
        server: &'static str,
        name: &'static str,
        value: crate::core::ai::mcp_secrets::SecretText,
    },
    /// Write the OAuth client file (mcp-secrets, OAuth client file): sent only
    /// by a confirmed client form. The answer is one `AppEvent::SecretSaved`.
    SaveClient {
        id: String,
        secret: crate::core::ai::mcp_secrets::SecretText,
        replace: bool,
    },
    /// Delete `secrets.toml.bak` (the user's `y`); the answer is one
    /// `AppEvent::BackupDeleted`.
    DeleteBackup,
    /// Connect Google's write after the user's `y` (openspec change
    /// `google-connect`): the values in `secrets.toml`, then the entries
    /// appended to `config.toml`. The answer is one `AppEvent::GoogleConnected`.
    ConnectGoogle(Box<crate::core::config_append::Connect>),
    /// Set the `approval` key of one declared entry after the user's `y`,
    /// while `config.toml` still has the bytes of digest `expected`. The
    /// answer is one `AppEvent::ApprovalSet`.
    EditApproval {
        name: String,
        level: crate::core::ai::config::McpApproval,
        expected: Option<[u8; 32]>,
    },
    /// Append one kit to `[[ai.agent_kits]]` of `config.toml` after the user's
    /// `y` (the picker's "save as"). The answer is one `AppEvent::KitSaved`.
    SaveKit(crate::core::ai::config::AgentKit),
    /// Read the client file, `config.toml` and `secrets.toml` with the
    /// writer's checks and plan Connect Google (nothing is written); the
    /// answer is one `AppEvent::GooglePlan`.
    PlanGoogle(crate::core::ai::mcp_catalog::connect::Ask),
    /// Check the client file and `uv` for Link with Google on `gsc` and build
    /// its login line (nothing is started); the answer is one
    /// `AppEvent::GscLine`.
    LinkGsc(crate::core::ai::mcp_catalog::gsc::Plan),
    /// Start the link session of `google` (the user's `y`): the runtime answers
    /// with `AppEvent::McpLink` steps. It takes the slot of the probe.
    LinkGoogle {
        server: Box<crate::core::ai::config::McpServer>,
        ask: crate::core::ai::mcp_catalog::link::Ask,
    },
    /// Probe the AI engines; the runtime answers with one `EnginesDetected`.
    DetectEngines,
    /// Like `DetectEngines`, but the codex model listing is read again even
    /// when a recent one is cached (the menu's `r`).
    RedetectEngines,
    /// Ask crates.io for the latest version now, whatever the cache says (the
    /// Updates row's `r`); the runtime answers with one `UpdateChecked`.
    CheckUpdate,
    /// Start one chat turn for a pane. Events of the turn come back tagged
    /// with `turn`.
    ChatSend {
        pane: PaneId,
        turn: u64,
        request: ChatRequest,
    },
    /// Start one orchestrator turn for a pane (agent-orchestrator D5): a chat
    /// turn on the `orchestrate` engine whose session offers the
    /// orchestration tools, with the run it starts. Only an orchestrating
    /// pane sends it; every other turn is a `ChatSend`.
    OrchestrateSend {
        pane: PaneId,
        turn: u64,
        request: ChatRequest,
        orch: Box<OrchSend>,
    },
    /// Start a background compaction run for a pane: not a turn of the chat,
    /// so it touches neither the pane's tool session nor its servers.
    ChatCompact {
        pane: PaneId,
        turn: u64,
        request: ChatRequest,
    },
    /// Stop the background compaction run of a pane and nothing else.
    ChatCompactCancel(PaneId),
    /// Stop a pane's turn without blocking the loop: the socket is closed or
    /// the CLI's process group is killed.
    ChatCancel(PaneId),
    /// The queue of chat `pane` changed while its turn `turn` runs
    /// (chat-turn-input): `text` is the whole queue as one message, `None`
    /// once it is empty. A local tool loop takes it between two tool rounds;
    /// the runtime drops it for a turn that no longer runs.
    ChatNotes {
        pane: PaneId,
        turn: u64,
        text: Option<String>,
        /// How many notes of the turn the app saw taken (`NoteTaken`).
        seen: usize,
    },
    /// The user's answer to the failure alert of the run of chat `pane`
    /// (agent-orchestrator, Failure stops the run), for run `run`. A run that
    /// ended, was replaced or is not halted any more drops it, and says so.
    OrchDecide {
        pane: PaneId,
        run: RunId,
        choice: UserChoice,
        /// The AI menu as it is at the answer: a retry or a relaunch starts a
        /// new process under it, whatever the menu said at the spawn.
        ceiling: crate::core::ai::tools::registry::FamilySet,
    },
    /// The effective menu of run `pane` changed under a `/write` grant (it
    /// began or ended): the spawns from now on follow `ceiling`, and the
    /// workers already running keep their spec (D17). A pane without a live
    /// run ignores it.
    OrchCeiling {
        pane: PaneId,
        ceiling: crate::core::ai::tools::registry::FamilySet,
    },
    /// `Enter gates off` (W3, D24): the user lifts the step gates of run `run`
    /// of `pane`, the one the offer named, and of no other. Returns at once.
    OrchGatesOff {
        pane: PaneId,
        run: RunId,
    },
    /// `Enter finish anyway` on a held close (S4, J13): run `run` of `pane`
    /// finishes with the tests gap standing, the choice in its report.
    OrchClose {
        pane: PaneId,
        run: RunId,
    },
    /// Ctrl+C with a worker row selected (S3): cancels that worker of run
    /// `run` and nothing else. A worker that ended meanwhile is a no-op; its
    /// row events (and `withdraw_worker`) do the rest.
    OrchCancelWorker {
        pane: PaneId,
        run: RunId,
        worker: crate::core::ai::orchestra::WorkerId,
    },
    /// Local only was turned on: the live run of `pane` takes `roster` for
    /// what it starts from now on, and its workers on an engine the policy
    /// (the config and the detection it was judged by) refuses are stopped.
    OrchLocalOnly {
        pane: PaneId,
        roster: crate::core::ai::orchestra::run::Roster,
        /// The rule the workers are judged by, and the detection.
        policy: Box<(LocalRule, Option<Detection>)>,
        /// The project rule did it (a folder change), not the global switch:
        /// the notices say so.
        project: bool,
    },
    /// The user's answer to the tool call `call` of turn `turn` of chat `pane`
    /// (the approval overlay, or a check that failed on `y`). A call that
    /// ended meanwhile ignores it.
    ToolDecision {
        pane: PaneId,
        /// The worker session the call belongs to; `None` for the chat's own.
        worker: Option<WorkerKey>,
        turn: u64,
        call: CallId,
        decision: Decision,
    },
    /// The user approved the frozen screen `text` for the `read_pane` call
    /// `call` of turn `turn` of chat `pane`: the runtime claims the wait and
    /// sends it. A call that ended meanwhile is owed nothing.
    ToolScreen {
        pane: PaneId,
        turn: u64,
        call: CallId,
        text: ScreenText,
    },
    /// The board a `board_read` call gets.
    ToolBoard {
        pane: PaneId,
        turn: u64,
        call: CallId,
        board: BoardText,
    },
    /// The answer to the `memory_note` call `call` of turn `turn` of chat
    /// `pane`, once its note was written or refused: the runtime claims the
    /// wait and sends it. A call that ended meanwhile is owed nothing.
    ToolNote {
        pane: PaneId,
        turn: u64,
        call: CallId,
        answer: crate::core::ai::chat::engine::NoteAnswer,
    },
    /// A run that passed its check (design D21): the runtime writes `bytes`,
    /// which end in the one `\r`, in ONE write, only if the pane's real
    /// directory still is `cwd` and the shell owns the terminal. It claims the
    /// answer first and parks it after the write; `RunDone` finishes it.
    /// Otherwise it sends `RunEvent::NotRun`. The only effect with an Enter.
    AutoRun {
        chat: PaneId,
        target: PaneId,
        bytes: Vec<u8>,
        turn: u64,
        call: CallId,
        cwd: PathBuf,
    },
    /// The run of call `call` ended (design D22): the runtime finishes the
    /// parked call with `report`. Emitted once per written run.
    RunDone {
        chat: PaneId,
        turn: u64,
        call: CallId,
        report: Box<RunReport>,
    },
    /// Chat `chat` routed a model's safe command for the shell pane `target`
    /// to a run (design D21): the runtime reads the pane's real directory,
    /// checks the paths of `command` off the UI thread, against the chat's
    /// root and engine in `scope`, and answers with one `AppEvent::Run`.
    /// Nothing is written.
    CheckRun {
        chat: PaneId,
        target: PaneId,
        turn: u64,
        call: CallId,
        command: String,
        scope: RunScope,
    },
    /// The command the user ran in `report`'s pane ended (#819): the runtime
    /// words the report like a run's and answers with `RunEvent::Resume`.
    ResumeNote {
        chat: PaneId,
        command: String,
        report: Box<RunReport>,
    },
    /// Close the tool session of chat `pane`: its socket goes and every call
    /// it holds is denied. Emitted with `ChatCancel` for a chat that had one.
    EndToolSession(PaneId),
    /// Chat `pane` starts a conversation over, or closes: its vault of
    /// personal data placeholders is cleared. The runtime answers with one
    /// `AppEvent::GuardReset` when the vault held values, none otherwise.
    ResetGuard(PaneId),
    /// Chat `pane` closed: its vault is dropped, with no word to the app.
    DropGuard(PaneId),
    /// Resolve and judge a folder of chat `pane` (chat-folder): the runtime
    /// answers with one `AppEvent::FolderProbed`.
    ProbeFolder {
        pane: PaneId,
        path: PathBuf,
        purpose: FolderPurpose,
    },
    /// Read the `origin` of `folder` of chat `pane` (no network): the runtime
    /// answers with one `AppEvent::OriginProbed`.
    ProbeOrigin {
        pane: PaneId,
        folder: PathBuf,
    },
    /// Look, off the UI thread, whether `cwd`, the folder of chat `pane`,
    /// is part of a repository now. Read only; answered with one
    /// `AppEvent::RepoChecked`, `found: None` when it fails or is too slow.
    /// One is also made when a prompt is prepared, to learn whether the folder
    /// has a repository.
    CheckRepo {
        pane: PaneId,
        cwd: PathBuf,
    },
    /// Judge the folder picker candidates of chat `pane`; with `git`, the pane
    /// folders move up to their git roots. Answered with one
    /// `AppEvent::FoldersProbed`.
    ProbeFolders {
        pane: PaneId,
        /// The picker that asks.
        id: u64,
        paths: Vec<(PickerSource, PathBuf)>,
        git: bool,
    },
    /// List the directories that complete the picker's field `text`: those of
    /// `dir` that start with `prefix`. Answered with one
    /// `AppEvent::FolderCompleted`.
    CompleteFolder {
        pane: PaneId,
        id: u64,
        text: String,
        dir: PathBuf,
        prefix: String,
    },
    /// Chat `.0` closed: discard its staged batch. The runtime answers with
    /// `AppEvent::Batch(.., Closed(n))` when entries were lost.
    BatchClose(PaneId),
    /// Review the batch a turn of chat `.0` left behind; the runtime answers
    /// with `AppEvent::Batch(.., Review(..))` when there is one.
    BatchReview(PaneId),
    /// Apply the orphan `id` of chat `pane` after the user's `y`, with the
    /// Windows drive folder the chat may write in at that moment.
    BatchApply {
        pane: PaneId,
        id: BatchId,
        drive_grant: Option<std::path::PathBuf>,
    },
    /// Discard the orphan `id` of chat `pane`.
    BatchDiscard {
        pane: PaneId,
        id: BatchId,
    },
    /// Ask the memory worker for something. Returns at once: the answer comes
    /// back as one `AppEvent::Memory`, or never when memory is not active.
    Memory(MemCmd),
    /// Ask the local memory thread (the `.lzr/` store) for something. Returns
    /// at once: the answer comes back as one `AppEvent::LocalMemory`.
    LocalMemory(LocalCmd),
    /// Ask the git thread of the task board for something (a worktree, the
    /// sizes). Returns at once: the answer comes back as `AppEvent::TaskGit`.
    TaskGit(TaskGitCmd),
    /// A command for the store thread. It never waits for the database.
    Store(StoreCmd),
    /// Resolve the system prompt of a conversation just started in `pane`:
    /// the override files of `profile` for the chat task, then the built-in,
    /// plus the workspace block of `origin` when `context` is set. Reads the
    /// disk off the UI thread; the runtime answers with one `PromptReady`.
    PreparePrompt {
        pane: PaneId,
        profile: Profile,
        origin: Option<PathBuf>,
        context: bool,
    },
    /// Ring the terminal bell (BEL) once the frame is drawn: a chat answer
    /// finished while the user was not looking at it (chat-notify).
    Bell,
    /// Announce a finished chat turn per `mode` (`auto` or `desktop`): the
    /// runtime picks the bell and/or a desktop notification. `body` is fixed
    /// text naming the pane, never any of the answer.
    Notify {
        mode: NotifyMode,
        body: String,
        /// Play lazarobox's own sound too.
        sound: bool,
        /// The turn-end notice rings the terminal bell as the mode says;
        /// an agent alert (agent-overview) never does.
        bell: bool,
    },
    /// The test action of the Notify row: notify now with `mode`, ignoring
    /// the focus rule. The runtime answers with `AppEvent::NotifyTested`.
    NotifyTest {
        mode: NotifyMode,
        sound: bool,
    },
    /// Start lazarobox's own llama-server with `model` on `port`, replacing
    /// the one it managed. Emitted when a menu save turns it on or changes its
    /// model; the runtime answers with `AppEvent::ManagedStarted`.
    StartManaged {
        model: PathBuf,
        port: u16,
    },
    /// Turn the host terminal's mouse capture on (`true`) or off. Emitted
    /// only when the wanted state differs from the one last asked for.
    MouseCapture(bool),
    /// The job variables of `[build] jobs` for the chats' `run_command`s.
    /// Emitted only when the count differs from the one last sent.
    BuildEnv([(String, String); 2]),
    /// How long the managed llama-server may sit unused now (a menu save
    /// changed it); `None` never stops it.
    ManagedIdle(Option<Duration>),
    /// Local-only mode as saved now (a menu save changed it): detection
    /// reads it to skip the codex and claude listings.
    LocalOnly(bool),
    /// Ask the Hub, from the picker's Hugging Face screens; the runtime
    /// answers with one `AppEvent::HubReply`.
    HubAsk(Ask),
    /// Start this Hugging Face download. Emitted only while none runs; the
    /// runtime reports `AppEvent::DownloadProgress` and one
    /// `AppEvent::DownloadEnd`.
    Download(Box<Job>),
    /// Stop the running download; a Hugging Face partial file stays, and
    /// Ollama keeps the parts it pulled.
    CancelDownload,
    /// Ask the Ollama library, from the picker's Ollama screens; the
    /// runtime answers with one `AppEvent::OllamaReply`.
    OllamaAsk(ollama_lib::Ask),
    /// Pull this model through the Ollama server on `127.0.0.1:port`.
    /// Emitted only while no download runs; the runtime reports
    /// `AppEvent::DownloadProgress` and one `AppEvent::DownloadEnd`.
    Pull {
        pull: Box<Pull>,
        port: u16,
    },
    /// Delete this model from the Ollama server on `127.0.0.1:port`; the
    /// runtime answers with one `AppEvent::DeleteReply`.
    DeleteModel {
        ask: DeleteAsk,
        port: u16,
    },
    /// Check and measure this llama.cpp file, with all its parts, in the
    /// scanned model folders; the runtime answers with one
    /// `AppEvent::DeleteMeasured`. Nothing is removed.
    MeasureModel(DeleteAsk),
    /// Check this llama.cpp file again and delete it with all its parts;
    /// the runtime answers with one `AppEvent::DeleteReply`.
    DeleteFiles(DeleteAsk),
    /// Run one step of the llama-server install wizard, or the newer build
    /// check; the runtime answers
    /// with `AppEvent::InstallReply` (and `InstallProgress` while it
    /// downloads).
    Install(InstallAsk),
    /// Connect, check or disconnect the Hugging Face account of the menu's
    /// `Hugging Face` row; the runtime answers with one
    /// `AppEvent::HfAccount`.
    HfAccount(AccountAsk),
    /// Name the jobs still running in the panes, for the quit prompt; the
    /// runtime answers with one `AppEvent::StillRunning`, and with
    /// `AppEvent::ServerAnswersOthers` when its llama-server is answering
    /// another lazarobox.
    ListRunning,
    Quit,
}

/// Display columns of one job named by the quit prompt.
const JOB_NAME_MAX: usize = 24;

/// How the quit prompt names a llama-server this lazarobox started that is
/// answering another lazarobox.
const SHARED_SERVER: &str = "llama-server (shared)";

/// Pane size for a terminal of `cols` x `rows`: the bottom row is the
/// statusline, and the pane is never smaller than 1x1.
/// A short line for why a turn failed, or `None` for a clean end or a cut-off
/// stream (the shape of a turn cap, which a continuation exists for).
fn turn_failure(event: &StreamEvent) -> Option<String> {
    use crate::core::ai::chat::engine::ChatError;
    let StreamEvent::Error(error) = event else {
        return None;
    };
    let text = match error {
        ChatError::Interrupted => return None,
        ChatError::Truncated => "the answer was too long",
        ChatError::Failed(text) | ChatError::Jail(text) => text,
    };
    let line = text.lines().next().unwrap_or_default();
    Some(line.chars().filter(|c| !c.is_control()).take(120).collect())
}

fn pane_size(cols: u16, rows: u16) -> PaneSize {
    PaneSize {
        rows: rows.saturating_sub(1).max(1),
        cols: cols.max(1),
    }
}

/// Name shown in the statusline for the shell at `path` (`sh` if unknown).
pub fn shell_basename(path: Option<&str>) -> &str {
    path.and_then(|p| Path::new(p).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("sh")
}

/// Where the parts of the screen go, computed once from the terminal size so
/// the app and the UI cannot disagree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScreenLayout {
    /// The top row, present only with more than one tab.
    pub tab_bar: Option<Rect>,
    pub body: Rect,
    pub status: Rect,
}

impl ScreenLayout {
    /// The tab bar is the outermost row of its edge and the statusline sits
    /// between it and the body. Rows beyond a tiny terminal are clipped by
    /// the UI; the body keeps at least 1x1.
    fn new(cols: u16, rows: u16, bar: bool, bars: BarPositions) -> Self {
        let size = pane_size(cols, rows);
        let bar_rows = u16::from(bar);
        let bar_top = bar && bars.tabbar == BarPosition::Top;
        let bar_bottom = bar && bars.tabbar == BarPosition::Bottom;
        let status_top = bars.statusline == BarPosition::Top;
        let top_rows = u16::from(bar_top) + u16::from(status_top);
        let from_bottom = |n: u16| rows.saturating_sub(n);
        let status_gap = u16::from(bar_bottom) + 1;
        Self {
            tab_bar: bar.then_some(Rect {
                x: 0,
                y: if bar_top { 0 } else { from_bottom(1) },
                width: size.cols,
                height: 1,
            }),
            body: Rect {
                x: 0,
                y: top_rows,
                width: size.cols,
                height: size.rows.saturating_sub(bar_rows).max(1),
            },
            status: Rect {
                x: 0,
                y: if status_top {
                    u16::from(bar_top)
                } else {
                    from_bottom(status_gap)
                },
                width: size.cols,
                height: 1,
            },
        }
    }
}

/// What a pane shows: a shell behind a PTY.
struct PtyPane {
    emu: Pane,
    /// The `/proc` poll result; the OSC 7 cwd, when seen, lives in `emu`.
    proc_cwd: Option<PathBuf>,
    /// The other machine the pane's program is a session on, if any.
    remote: Option<Remote>,
    /// Set when the pane runs `cargo install` for an update, not a shell.
    update: Option<UpdateRun>,
    /// The command a `y` typed, not run, for a chat that sits unsent on this
    /// pane's line (design D18): a later unprompted run to this pane prompts
    /// instead.
    line_pending: Option<CallId>,
    /// The run routed to this pane that is still in flight (design D21); its
    /// presence is the pane's `executing` mark.
    run: Option<RunSlot>,
    /// The user wrote to this pane since its last Enter or Ctrl+C: its line
    /// may hold text a run would join (design D21).
    user_dirty: bool,
    /// The program turned bracketed paste on at least once.
    pasted: bool,
    /// A command waited for this new shell in vain (#1131).
    unready: bool,
    /// A program had the terminal at the last reading. Read only while a run
    /// settles or a command waits for this pane behind the task board.
    busy: bool,
    /// The command a chat typed here and the user may press Enter on (#819).
    typed: Option<typed_run::Typed>,
    /// The last key forwarded here was Tab, BackTab or an arrow: a completion
    /// menu may be open, and the next Enter then only accepts an entry.
    after_menu: bool,
    /// Set at spawn when the pane is a task's terminal agent; its status is
    /// filled in as the process reports it.
    agent: Option<ended::Ran>,
    /// Set once the program of the pane is gone and the pane stays.
    ended: Option<ended::Ended>,
}

/// The install an update pane runs.
struct UpdateRun {
    /// The version being installed.
    version: String,
    state: RunState,
}

/// How an update pane's child ended.
enum UpdateEnded {
    /// Its exit code.
    Code(u32),
    /// It never started.
    NotStarted,
    /// It is gone and nothing said how it ended.
    NoStatus,
}

/// How an update pane's job stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RunState {
    Running,
    Installed,
    /// Failed or never started: the pane stays so the error can be read.
    Failed,
}

/// What a pane holds: a shell behind a PTY, or an AI chat that owns its
/// state and has no PTY.
enum PaneContent {
    Pty(Box<PtyPane>),
    Chat(Box<ChatState>),
}

/// What the UI sees of a pane.
pub enum PaneView<'a> {
    Pty(&'a Pane),
    Chat(&'a ChatState),
}

/// The kind of pane a split or a new tab creates.
enum NewPane {
    Shell,
    /// `cargo install lazarobox-shell --locked --version <version> --root
    /// <root>`, run directly (no shell).
    Update {
        program: PathBuf,
        /// The whole argv of `program`, built once by
        /// [`crate::core::update::install_args`]: what the pane shows is what
        /// runs.
        args: Vec<String>,
        /// The announced version, for the final line.
        version: String,
        path: std::ffi::OsString,
    },
    Chat(Box<ChatState>),
    /// A terminal agent of a task, run directly in the task's worktree.
    Agent {
        program: &'static str,
        /// The main checkout the worktree belongs to.
        repo: PathBuf,
        cwd: PathBuf,
    },
    /// A shell tab in `$HOME` for the install or login of a connector. What
    /// is typed into it is kept by [`App::start_connector`].
    Connector,
}

/// A pane's content and the size it was last laid out at (for a PTY pane, the
/// size its PTY was last told).
struct PaneState {
    content: PaneContent,
    size: PaneSize,
}

impl PaneState {
    fn new(size: PaneSize, host: Option<&str>) -> Self {
        Self {
            content: PaneContent::Pty(Box::new(PtyPane {
                emu: Pane::new(size, SCROLLBACK_LINES).with_host(host),
                proc_cwd: None,
                remote: None,
                update: None,
                line_pending: None,
                run: None,
                user_dirty: false,
                pasted: false,
                unready: false,
                busy: false,
                typed: None,
                after_menu: false,
                agent: None,
                ended: None,
            })),
            size,
        }
    }

    fn chat(size: PaneSize, state: ChatState) -> Self {
        Self {
            content: PaneContent::Chat(Box::new(state)),
            size,
        }
    }

    fn pty(&self) -> Option<&PtyPane> {
        match &self.content {
            PaneContent::Pty(pty) => Some(pty),
            PaneContent::Chat(_) => None,
        }
    }

    /// Whether the program of this pane is gone and the pane stays.
    fn is_ended(&self) -> bool {
        self.pty().is_some_and(|pty| pty.ended.is_some())
    }

    fn pty_mut(&mut self) -> Option<&mut PtyPane> {
        match &mut self.content {
            PaneContent::Pty(pty) => Some(pty),
            PaneContent::Chat(_) => None,
        }
    }

    fn chat_state(&self) -> Option<&ChatState> {
        match &self.content {
            PaneContent::Chat(chat) => Some(chat),
            PaneContent::Pty(_) => None,
        }
    }

    fn chat_mut(&mut self) -> Option<&mut ChatState> {
        match &mut self.content {
            PaneContent::Chat(chat) => Some(chat),
            PaneContent::Pty(_) => None,
        }
    }

    /// A shell's: OSC 7 wins once seen, and the poll fills in for shells that
    /// never report. A chat's is the cwd it was opened from.
    fn effective_cwd(&self) -> Option<&Path> {
        match &self.content {
            PaneContent::Pty(pty) => pty.emu.cwd().or(pty.proc_cwd.as_deref()),
            PaneContent::Chat(chat) => chat.origin_cwd(),
        }
    }
}

/// The layout of the panes and which one has the focus.
struct Tab {
    tree: Node,
    focus: PaneId,
    /// The focused pane fills the whole body; the others keep running hidden.
    zoom: bool,
    /// The last shell pane that had the focus in this tab: where a command
    /// from a chat is typed unless the user cycles to another.
    last_shell: Option<PaneId>,
}

impl Tab {
    /// The geometry inside `area`: the whole tree, or only the focused pane
    /// when zoomed (no separators).
    fn tiling(&self, area: Rect) -> Tiling {
        if self.zoom {
            Tiling {
                panes: vec![(self.focus, area)],
                separators: Vec::new(),
            }
        } else {
            tile(&self.tree, area)
        }
    }
}

/// Owns the panes and the input state. Pure: it never touches IO.
/// The wall clock, in seconds since the Unix epoch. A test app reads a fixed
/// second until a test injects another.
fn system_secs() -> i64 {
    if cfg!(test) {
        return 1_700_000_000;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_secs()).ok())
        .unwrap_or(0)
}

/// Who asked for a config write whose answer is still to come.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SaveFor {
    Menu,
    /// The accepted provider notice of the orchestrator.
    Notice,
    /// A send that adopted a local llama.cpp model.
    Adopt,
}

pub struct App {
    /// Every pane of every tab; ids are global and never reused.
    panes: HashMap<PaneId, PaneState>,
    tabs: Vec<Tab>,
    active: usize,
    /// Host terminal size, kept to recompute the screen when the tab bar toggles.
    term: (u16, u16),
    ids: PaneIds,
    input: InputMode,
    /// Shown in the statusline path segment until the next key press.
    notice: Option<String>,
    /// The `config.toml` a menu save writes, named in its notice.
    config_path: Option<PathBuf>,
    /// The cores and memory `[build] jobs = "auto"` is worked out from.
    /// `None` until the runtime measured them: a new shell then gets no
    /// job variables.
    build_machine: Option<build_jobs::Machine>,
    /// The job count the runtime was last told for the chats' commands.
    build_jobs_sent: Option<u16>,
    /// The privacy notice of the rolling summary was shown in this run.
    summary_notice_shown: bool,
    /// The `Usage not saved` notice was shown in this run.
    usage_notice_shown: bool,
    /// The day notes already shown this run: the note, the end of its day and the limit it was shown for.
    day_noted: Vec<(chat::DayNote, i64, u64)>,
    /// Today's figures, as the store last answered; none until it has.
    usage_today: Option<chat::UsageToday>,
    /// When and how today's figures are read.
    usage_read: chat::UsageRead,
    /// Wall clock in seconds since the Unix epoch, injected like `clock`.
    wall: fn() -> i64,
    /// A quiet save (the rolling summary) failed and the user was told.
    summary_failure_shown: bool,
    /// The saves of the live orchestrator runs' handoffs.
    run_stores: HashMap<RunId, handoff::RunStore>,
    /// Runs that ended or lost their pane: they store nothing more.
    ended_runs: HashSet<RunId>,
    /// The runs saved to the local store, and what is said about it (S9).
    run_keep: run_store::RunKeep,
    /// Chats whose turns wait for the resume confirm to be answered.
    held_for_confirm: Vec<PaneId>,
    /// Commands the user ran that wait for the others of their chat (#819):
    /// chat, pane number, the worded report (`None` until the runtime sends
    /// it) and whether the command was cut at the cut-off and followed on: such
    /// an output takes another lead line and waits for a busy chat.
    held_resumes: Vec<(PaneId, usize, Option<String>, bool)>,
    /// The send in flight is the resume of a followed command: it forgets no
    /// other typed line.
    resume_sending: bool,
    /// Run saves whose wait ran out: their late answer is dropped.
    lost_saves: HashSet<(PaneId, crate::core::ai::memory::port::SaveId)>,
    /// What still runs in the panes, named by the open quit prompt.
    still_running: Vec<String>,
    /// Whether the open quit prompt also names the llama-server, answering
    /// another lazarobox now.
    serving_others: bool,
    /// The newer released version, when the update check knows one.
    update: Option<String>,
    /// How this binary was installed, for Enter on the Updates row.
    install_env: Option<InstallEnv>,
    /// Whether the `cargo` found at start-up may still be run. Asked again at
    /// Enter, as the folders above it can change while lazarobox is open.
    /// Injected so the core does no IO; it refuses until the runtime says.
    cargo_check: fn(&Path) -> bool,
    /// The user servers a chat opened in a folder starts: the runtime's own
    /// selection (git root, real paths), injected so the app does no IO and
    /// shows what starts. Without it only the global servers apply.
    active_servers: fn(
        &[crate::core::ai::config::McpServer],
        Option<&Path>,
    ) -> Vec<crate::core::ai::config::McpServer>,
    /// The version an install in this run put on disk. The running binary is
    /// still the old one until the restart.
    installed: Option<String>,
    dirty: bool,
    screen: ScreenLayout,
    /// Whether the host terminal was last asked to capture the mouse.
    mouse_captured: bool,
    /// The live config; while the menu is open it doubles as the draft.
    config: Config,
    menu: Option<MenuState>,
    /// Where the first pane starts, and the fallback for panes with no known cwd.
    launch_cwd: Option<PathBuf>,
    home: Option<PathBuf>,
    /// The folder a resumed conversation was stored with while the runtime
    /// probes it, by chat: `(token, conversation, stored folder)`.
    resume_folders: HashMap<PaneId, (u64, i64, PathBuf)>,
    /// The `/cd` a chat waits for the probe of.
    cd_requests: HashMap<PaneId, folder::CdRequest>,
    /// The folder a model's `cd` left a chat's pane in, outside the chat's
    /// folder: asked about when the turn ends (chat-folder-follow).
    follow_folders: HashMap<PaneId, PathBuf>,
    /// Probed folders that lie in a linked git worktree, with the main
    /// repository each belongs to (project-engine-policy).
    main_repos: HashMap<PathBuf, Vec<PathBuf>>,
    /// The project root the menu's `This project` row names for a probed
    /// folder (its git root, or the main repository of a linked worktree).
    project_roots: HashMap<PathBuf, PathBuf>,
    /// What the latest probe of a folder found (`None`: no file). Only a
    /// confirmed folder set of a chat takes it into `repo_policies`.
    probed_policies: HashMap<PathBuf, Option<RepoPolicy>>,
    /// The repository file that makes a chat local only, by pane: set when
    /// the chat's own folder is set (open, `/cd`, pick, resume), so another
    /// chat's probe or a preview never changes it.
    repo_policies: HashMap<PaneId, RepoPolicy>,
    /// The rule each chat's run started with, kept while the chat's folder
    /// moves: a run is never less local than it began (design D6).
    run_rules: HashMap<PaneId, LocalRule>,
    /// The last token handed to a folder probe.
    folder_seq: u64,
    /// The chats whose open steps (memory, prompt, list) wait for the folder
    /// to be settled: the probe, or the picker.
    opening: HashSet<PaneId>,
    /// The folder of the `/github` probe in flight, one per pane.
    github_probing: HashMap<PaneId, PathBuf>,
    /// Chats opened in a folder outside HOME, until their picker closes: Esc
    /// keeps that folder and says the file tools cannot read it.
    outside_open: HashSet<PaneId>,
    /// This machine's hostname: OSC 7 reports naming it count as local.
    hostname: Option<String>,
    /// Whether a directory exists. Injected so the core does no IO; the runtime
    /// passes the real check.
    dir_exists: fn(&Path) -> bool,
    shell: Option<String>,
    /// The key whose Press left COPY, the menu, a confirm or RESIZE: while
    /// it is held (see `hold`) it is dropped in TERMINAL, until its Release
    /// or any other Press, so it never reaches the pane as typed text.
    held_exit: Option<KeyCode>,
    /// Tells a held key from a new press: a terminal without key event types
    /// delivers a held key as Presses. One-shot decisions take a held key as
    /// a repeat, so a held key acts once.
    hold: Hold,
    /// The engines whose requests carry tools (`MCP_VERIFIED`).
    tool_engines: &'static [&'static str],
    /// The Ollama models whose unknown window the status line already told.
    unknown_windows: HashSet<String>,
    /// Whether the shells' locale names UTF-8 (injected); a non-ASCII run needs it.
    utf8_locale: bool,
    /// What may restrict `y` on a model's command: a constant for now.
    run_policy: crate::core::ai::chat::approval::RunPolicy,
    /// How the tool badge of a model row is drawn (injected).
    tool_glyph: ToolGlyph,
    /// Whether `/proc/<pid>/cwd` exists; without it no run is routed.
    cwd_readable: bool,
    /// The first-run prefix probe of this terminal, when the runtime set one.
    probe: Option<Probe>,
    /// The connector lines waiting for their shell to speak (see
    /// `app/connector.rs`) and this session's MCP probe reports.
    typing: Vec<connector::Typing>,
    mcp_probes: std::collections::HashMap<String, crate::core::ai::mcp_catalog::checks::Probed>,
    /// The number of the last probe asked for.
    mcp_probe_seq: u64,
    /// Monotonic clock, injected so `update` stays deterministic.
    clock: fn() -> Instant,
    /// When the last key that writes in a message box arrived.
    last_text_key: Option<Instant>,
    /// A fresh engram session id, injected so the core does no IO: the
    /// runtime passes the random one. `None` (the default) gives no id.
    session_id: fn() -> Option<String>,
    /// Whether `ENGRAM_HTTP_TOKEN` is set and not empty, injected so the core
    /// reads no environment: the runtime passes the real check. The app only
    /// ever learns that a token is present, never its value. The default says
    /// no.
    token_check: fn() -> bool,
    /// What the runtime finds of the Hugging Face tokens (`HF_TOKEN` set, a
    /// token file saved), read when the menu opens; never a token. The
    /// default finds none.
    hf_tokens: fn() -> TokenFacts,
    /// What the Feedback form attaches about this host (the runtime probe).
    host: crate::core::menu::feedback::Facts,
    /// The host has a program that opens links in the browser.
    opener: bool,
    /// The local clipboard tool, if one fits this session.
    clipboard: Option<Tool>,
    /// Running over SSH: the notices point at the terminal's OSC 52.
    ssh: bool,
    /// Running inside tmux (`TMUX` set): the notices name its clipboard option.
    tmux: bool,
    /// The number of the last `Effect::CopyLocal`; an answer to an older
    /// one is dropped (latest copy wins).
    clip_seq: u64,
    /// OSC 52 went out with the last `CopyLocal` (false when the text was
    /// too large for it).
    clip_osc52: bool,
    /// The last copy was the link a failed browser open fell back to: the
    /// menu footer keeps that context.
    clip_link: bool,
    link_list: Option<LinkList>,
    /// The open agent overview; the clock says since when each agent is in its state.
    agents: Option<agents::AgentPanel>,
    agent_clock: AgentClock,
    /// Which agents the user has looked at.
    attention: tasks::needs::Attention,
    /// Worker finishes waiting for their one notice (agent-overview S3).
    alerts: AlertGroup,
    /// Whether the status line already said that desktop notices fail.
    desktop_lost_said: bool,
    /// The open task board; `input` is `Tasks` while it is `Some`.
    tasks: Option<tasks::Board>,
    /// Boards opened so far: tells an answer of the open board from a late one.
    board_seq: u64,
    /// Reads of the tasks file asked by launches so far: each has its own
    /// token, so only the answer to that read serves its launch.
    launch_reads: u64,
    /// The agents of each task of any repository, in memory only.
    task_links: HashMap<TaskKey, Vec<Link>>,
    /// The shell opened beside the chat of each task, by the task's worktree:
    /// a task number is only unique within one repository.
    task_shells: HashMap<(PathBuf, crate::core::tasks::TaskId), PaneId>,
    /// The chat `o` opened on the board of each repository.
    board_chats: HashMap<PathBuf, PaneId>,
    /// The `board_read` calls waiting for the `.lzr` thread, by read number.
    board_reads: HashMap<u64, tasks::ChatRead>,
    /// Task chats whose folder probe has not answered yet.
    task_opening: HashMap<PaneId, tasks::Opening>,
    /// The context read each chat waits for: its task, the token of the
    /// read, the folder it was asked in and whether it opened without a
    /// shell for lack of room.
    context_asked: HashMap<PaneId, (TaskId, u64, String, bool)>,
    /// The task whose launch is being marked `doing` by a save in flight.
    marking: Option<tasks::Mark>,
    /// The tasks whose facts a save in flight carried when its board closed,
    /// with that board's number: named when the answer that carries the same
    /// number says the save did not go through.
    closed_writing: Vec<(u64, Vec<TaskId>)>,
    /// Where the last closed board was left, for the next one; never saved.
    board_memory: Option<tasks::Memory>,
    /// Worktree folders a launch found missing, until they are used again.
    gone_trees: HashSet<String>,
    /// The cleanups that remove, by request: their task, repo and worktree,
    /// so an answer that comes after the board was closed is still told.
    removals: HashMap<u64, (TaskId, String, String)>,
    /// Where the left button went down, until it comes up.
    link_press: Option<(u16, u16)>,
    /// The link whose URL the last click showed: the next click on it
    /// opens it (#796).
    shown_link: Option<(PaneId, String)>,
    /// The Hugging Face account of the saved token, once a connect or a
    /// check found it in this session.
    hf_account: Option<String>,
    /// What each delete in flight from a conversation list does with the
    /// notes of its conversation (see `history::NoteChoice`).
    note_choices: Vec<(PaneId, i64, history::NoteChoice)>,
    /// The last finished detection; `None` until the first run ends.
    engines: Option<Detection>,
    /// A detection is in flight: further requests are dropped.
    detecting: bool,
    /// The run in flight bypasses the codex listing cache.
    detecting_forced: bool,
    /// `r` was pressed during a run that was not forced: one forced run
    /// follows it.
    pending_force: bool,
    /// The saved AI choice; the menu edits a draft of it.
    ai: AiConfig,
    /// Whether the terminal window has the focus (chat-notify). Starts
    /// `true`: without focus reporting only the pane rule applies.
    window_focused: bool,
    /// Whether this system can jail a CLI; set from the startup probe.
    jail: JailSupport,
    /// Chat panes whose send waits for the first detection result, with the
    /// text parked at Enter.
    waiting_sends: Vec<(PaneId, String)>,
    /// The frame of the thinking-indicator animation.
    anim_frame: usize,
    /// The one offer to start `engram serve` of this run, as the worker made
    /// it.
    server_offer: ServerOffer,
    /// Whether the offer is on screen (see `offer.rs`).
    offer_shown: bool,
    /// The chat the offer was shown in: the outcome of the start is told there.
    offer_pane: Option<PaneId>,
    /// The GitHub star prompt of this run (see `star.rs`).
    star: star::StarPrompt,
    /// The chat showing the provider notice of the orchestrator, until it is
    /// accepted or dismissed (agent-orchestrator D12).
    orch_notice: Option<PaneId>,
    /// A request already went through the orchestrator in this session: the
    /// `Ctrl+O: stop orchestrating` hint is not drawn again.
    orch_stop_told: bool,
    /// Config writes still unanswered, oldest first, and whose each is: the
    /// runtime answers them in the order they were asked, so each result
    /// goes to the front owner. A result with none waiting is the menu's.
    saves: std::collections::VecDeque<SaveFor>,
    engram_hold: local_only::EngramHold,
    /// Carried by every mirror pass; revoked to stop them all.
    mirror_permit: crate::core::ai::memory::port::MirrorPermit,
    /// Projects whose refused deletes had their one retry of this run.
    mirror_retried: std::collections::HashSet<String>,
    /// The refused delete was said in this run.
    mirror_stuck_said: bool,
    /// Why no server can be offered (no usable `engram` on the PATH), as the
    /// worker said once: it names the cause of every `engram is not running`.
    no_server: Option<Reason>,
    /// Whether chats keep a history: a chat opens on the conversation list and
    /// its messages are saved through `Effect::Store`. Off by default, so a
    /// build without a store thread behaves as a plain chat.
    history: bool,
    /// The Hugging Face download that runs; one at a time.
    download: Option<crate::core::ai::picker::Running>,
    /// The newer llama.cpp build check ran this run: it asks GitHub once.
    newer_checked: bool,
}

impl App {
    /// An app for a terminal of `cols` x `rows`, with one pane in the body.
    pub fn new(cols: u16, rows: u16) -> Self {
        let config = Config::default();
        let screen = ScreenLayout::new(cols, rows, false, config.bars);
        let mut ids = PaneIds::default();
        let first = ids.alloc();
        Self {
            panes: HashMap::from([(first, PaneState::new(body_size(screen.body), None))]),
            tabs: vec![Tab {
                tree: Node::Leaf(first),
                focus: first,
                zoom: false,
                last_shell: None,
            }],
            active: 0,
            term: (cols, rows),
            ids,
            input: InputMode::default(),
            notice: None,
            config_path: None,
            build_machine: None,
            build_jobs_sent: None,
            summary_notice_shown: false,
            usage_notice_shown: false,
            day_noted: Vec::new(),
            usage_today: None,
            usage_read: chat::UsageRead::default(),
            wall: system_secs,
            summary_failure_shown: false,
            run_stores: HashMap::new(),
            ended_runs: HashSet::new(),
            run_keep: run_store::RunKeep::default(),
            held_resumes: Vec::new(),
            held_for_confirm: Vec::new(),
            resume_sending: false,
            lost_saves: HashSet::new(),
            still_running: Vec::new(),
            serving_others: false,
            update: None,
            install_env: None,
            cargo_check: |_| false,
            active_servers: |list, origin| {
                let nowhere = |_: &Path| None;
                crate::core::ai::tools::servers::active_for(list, origin, &nowhere, &|p| {
                    Some(p.to_path_buf())
                })
            },
            task_links: HashMap::new(),
            task_shells: HashMap::new(),
            board_chats: HashMap::new(),
            board_reads: HashMap::new(),
            task_opening: HashMap::new(),
            context_asked: HashMap::new(),
            marking: None,
            closed_writing: Vec::new(),
            board_memory: None,
            gone_trees: HashSet::new(),
            removals: HashMap::new(),
            installed: None,
            dirty: true,
            screen,
            mouse_captured: false,
            config,
            menu: None,
            launch_cwd: None,
            home: None,
            resume_folders: HashMap::new(),
            opening: HashSet::new(),
            github_probing: HashMap::new(),
            outside_open: HashSet::new(),
            cd_requests: HashMap::new(),
            follow_folders: HashMap::new(),
            main_repos: HashMap::new(),
            project_roots: HashMap::new(),
            probed_policies: HashMap::new(),
            repo_policies: HashMap::new(),
            run_rules: HashMap::new(),
            folder_seq: 0,
            hostname: None,
            dir_exists: |_| true,
            shell: None,
            held_exit: None,
            hold: Hold::default(),
            tool_engines: MCP_VERIFIED,
            unknown_windows: HashSet::new(),
            utf8_locale: false,
            run_policy: crate::core::ai::chat::approval::RunPolicy::default(),
            tool_glyph: ToolGlyph::default(),
            cwd_readable: cfg!(target_os = "linux"),
            probe: None,
            typing: Vec::new(),
            mcp_probes: std::collections::HashMap::new(),
            mcp_probe_seq: 0,
            clock: Instant::now,
            last_text_key: None,
            session_id: || None,
            token_check: || false,
            hf_tokens: TokenFacts::default,
            host: crate::core::menu::feedback::Facts {
                version: env!("CARGO_PKG_VERSION").to_owned(),
                os: std::env::consts::OS.to_owned(),
                ..Default::default()
            },
            opener: false,
            clipboard: None,
            ssh: false,
            tmux: false,
            clip_seq: 0,
            clip_osc52: false,
            clip_link: false,
            link_list: None,
            agents: None,
            agent_clock: AgentClock::default(),
            attention: Default::default(),
            alerts: AlertGroup::default(),
            desktop_lost_said: false,
            tasks: None,
            board_seq: 0,
            launch_reads: 0,
            link_press: None,
            shown_link: None,
            hf_account: None,
            note_choices: Vec::new(),
            engines: None,
            detecting: false,
            detecting_forced: false,
            pending_force: false,
            ai: AiConfig::default(),
            window_focused: true,
            jail: JailSupport::Unavailable(JailOff::NotProbed),
            waiting_sends: Vec::new(),
            anim_frame: 0,
            server_offer: ServerOffer::new(),
            offer_shown: false,
            offer_pane: None,
            star: star::StarPrompt::default(),
            orch_notice: None,
            orch_stop_told: false,
            saves: std::collections::VecDeque::new(),
            engram_hold: Default::default(),
            mirror_permit: Default::default(),
            mirror_retried: Default::default(),
            mirror_stuck_said: false,
            no_server: None,
            history: false,
            download: None,
            newer_checked: false,
        }
    }

    /// Test-only: the engines whose requests carry tools.
    #[cfg(test)]
    fn with_tool_engines(mut self, engines: &'static [&'static str]) -> Self {
        self.tool_engines = engines;
        self
    }

    /// Starts with the AI choice saved in `config.toml`.
    pub fn with_ai(mut self, ai: AiConfig) -> Self {
        self.ai = ai;
        self
    }

    /// The saved AI choice.
    pub fn ai(&self) -> &AiConfig {
        &self.ai
    }

    /// The last finished AI engine detection, if any.
    pub fn engines(&self) -> Option<&Detection> {
        self.engines.as_ref()
    }

    /// Asks the runtime to detect the AI engines, unless a run is already
    /// in flight (single flight: that run is at most a couple of seconds old).
    pub fn request_detection(&mut self) -> Vec<Effect> {
        if self.detecting {
            return Vec::new();
        }
        self.detecting = true;
        self.detecting_forced = false;
        vec![Effect::DetectEngines]
    }

    /// Like [`Self::request_detection`], for the menu's `r`: the codex model
    /// list is read again instead of reused.
    ///
    /// A press during a run that was not forced is remembered and answered by
    /// exactly one forced run once that run ends, so `r` is never dropped.
    pub fn request_forced_detection(&mut self) -> Vec<Effect> {
        if self.detecting {
            self.pending_force |= !self.detecting_forced;
            return Vec::new();
        }
        self.detecting = true;
        self.detecting_forced = true;
        vec![Effect::RedetectEngines]
    }

    /// Whether a detection run (or a queued forced one) is in progress.
    #[cfg(test)]
    fn detecting_now(&self) -> bool {
        self.detecting
    }

    /// Sets the facts the statusline shows. They are inputs, not lookups, so
    /// `update` stays free of IO.
    pub fn with_env(mut self, shell: Option<&str>, home: Option<PathBuf>, cwd: PathBuf) -> Self {
        self.shell = shell.map(str::to_owned);
        self.home = home;
        if let Some(pty) = self.focused_state_mut().pty_mut() {
            pty.proc_cwd = Some(cwd.clone());
        }
        self.launch_cwd = Some(cwd);
        self
    }

    /// Injects the directory-existence check used when a new pane or tab picks
    /// the cwd it starts in.
    pub fn with_dir_check(mut self, dir_exists: fn(&Path) -> bool) -> Self {
        self.dir_exists = dir_exists;
        self
    }

    /// Injects the monotonic clock used to debounce a held COPY exit key.
    pub fn with_clock(mut self, clock: fn() -> Instant) -> Self {
        self.clock = clock;
        self
    }

    /// Injects the source of engram session ids, used when a summary is
    /// approved in a chat that wrote no note.
    pub fn with_session_ids(mut self, session_id: fn() -> Option<String>) -> Self {
        self.session_id = session_id;
        self
    }

    /// Injects the check for `ENGRAM_HTTP_TOKEN` (set and not empty), which
    /// decides whether the delete prompt can offer to delete notes. Without
    /// it no token counts as present.
    pub fn with_token_check(mut self, token_check: fn() -> bool) -> Self {
        self.token_check = token_check;
        self
    }

    /// Injects what the runtime found of this host, for the Feedback form.
    pub fn with_host(mut self, host: crate::core::menu::feedback::Facts) -> Self {
        self.host = host;
        self
    }

    /// Injects whether the runtime found a program that opens links in the
    /// browser; without one the menu copies its links instead.
    pub fn with_opener(mut self, opener: bool) -> Self {
        self.opener = opener;
        self
    }

    /// Injects the local clipboard tool the runtime found (none when no tool
    /// fits) and whether the session is SSH. Over SSH no tool is used.
    pub fn with_clipboard(mut self, tool: Option<Tool>, ssh: bool) -> Self {
        self.clipboard = tool.filter(|_| !ssh);
        self.ssh = ssh;
        self
    }

    /// Injects whether the session runs inside tmux (the runtime reads `TMUX`).
    pub fn with_tmux(mut self, in_tmux: bool) -> Self {
        self.tmux = in_tmux;
        self
    }

    /// Injects what the runtime finds of the Hugging Face tokens, read each
    /// time the menu opens.
    pub fn with_hf_tokens(mut self, hf_tokens: fn() -> TokenFacts) -> Self {
        self.hf_tokens = hf_tokens;
        self
    }

    /// Tells the app whether this system can jail a CLI (the startup probe).
    /// Without it every CLI counts as unjailed: codex and gemini stay
    /// unavailable, claude runs bare.
    pub fn with_jail(mut self, jail: JailSupport) -> Self {
        self.jail = jail;
        self
    }

    /// Injects the wall clock that dates today's usage figures.
    pub fn with_wall_clock(mut self, wall: fn() -> i64) -> Self {
        self.wall = wall;
        self
    }

    /// Turns the chat history on: the list, saving, resume and delete.
    pub fn with_chat_history(mut self) -> Self {
        self.history = true;
        self
    }

    pub fn with_utf8_locale(mut self, utf8: bool) -> Self {
        self.utf8_locale = utf8;
        self
    }

    pub fn with_tool_glyph(mut self, glyph: ToolGlyph) -> Self {
        self.tool_glyph = glyph;
        self
    }

    /// How the tool badge of a model row is drawn.
    pub fn tool_glyph(&self) -> ToolGlyph {
        self.tool_glyph
    }

    /// Names this machine so OSC 7 reports for it are accepted.
    pub fn with_hostname(mut self, host: Option<&str>) -> Self {
        self.hostname = host.map(str::to_owned);
        for pty in self.panes.values_mut().filter_map(PaneState::pty_mut) {
            pty.emu.set_host(host);
        }
        self
    }

    /// Places the statusline and the tab bar as the config says.
    pub fn with_config(mut self, config: &Config) -> Self {
        self.config = *config;
        self.refresh_screen();
        // Nothing runs yet, so there is no PTY to tell about the new size.
        self.relayout();
        self
    }

    /// The machine `[build] jobs` is worked out for; new pane shells then get
    /// `CARGO_BUILD_JOBS` and `CMAKE_BUILD_PARALLEL_LEVEL`.
    pub fn with_build_machine(mut self, machine: build_jobs::Machine) -> Self {
        self.build_machine = Some(machine);
        self
    }

    /// The `config.toml` menu saves write to.
    pub fn with_config_path(mut self, config_path: Option<PathBuf>) -> Self {
        self.config_path = config_path;
        self
    }

    /// Shows `notice` in the statusline path segment until the next key.
    pub fn with_notice(mut self, notice: Option<String>) -> Self {
        self.notice = notice;
        self
    }

    /// What the runtime found out about the install, for the Updates row.
    pub fn with_install_env(mut self, env: Option<InstallEnv>) -> Self {
        self.install_env = env;
        self
    }

    /// Injects the selection of the user servers a chat starts.
    pub fn with_active_servers(
        mut self,
        active_servers: fn(
            &[crate::core::ai::config::McpServer],
            Option<&Path>,
        ) -> Vec<crate::core::ai::config::McpServer>,
    ) -> Self {
        self.active_servers = active_servers;
        self
    }

    /// Injects the check that a `cargo` may be run, repeated at Enter.
    pub fn with_cargo_check(mut self, cargo_check: fn(&Path) -> bool) -> Self {
        self.cargo_check = cargo_check;
        self
    }

    /// Announces a newer released version (text only) from the start-up cache.
    pub fn with_update(mut self, update: Option<String>) -> Self {
        self.update = update;
        self
    }

    /// The newer version for the statusline mark.
    pub fn status_update(&self) -> Option<&str> {
        self.update.as_deref()
    }

    /// The spawn-failure notice, if one is showing.
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    /// What the statusline path segment shows, in order of precedence: the
    /// notice, the key hint while PREFIX, a group or COPY is active (clipped to
    /// `max_cols` cells, so possibly empty), else the cwd.
    pub fn status_path(&self, max_cols: u16) -> String {
        if let Some(notice) = &self.notice {
            return notice.clone();
        }
        match self.input {
            InputMode::Prefix => prefix::hint(PREFIX_TREE, max_cols),
            InputMode::Group(group) => prefix::hint(group.bindings, max_cols),
            InputMode::Copy(_) | InputMode::ChatCopy(_) => self.copy_hint(max_cols),
            _ => self.cwd_label(),
        }
    }

    pub fn shell_name(&self) -> &str {
        shell_basename(self.shell.as_deref())
    }

    /// What the right-hand statusline segment shows: the chat engine over a
    /// focused chat pane (the coordinator's in an orchestrating one with a
    /// `coordinator` row), the shell name otherwise.
    pub fn status_right(&self) -> String {
        if !self.focused_is_chat() {
            return self.shell_name().to_owned();
        }
        let focus = self.tab().focus;
        let (assignment, _) = self.ai.resolve(Task::Chat);
        let (mut engine, mut model) = (assignment.engine, assignment.model);
        if self.orchestrating(focus) && self.ai.get(Task::Coordinator).engine.is_some() {
            use crate::core::ai::chat::engine::Availability;
            match self.turn_availability(focus).adopted() {
                Availability::Ready {
                    engine: used,
                    model: named,
                } => (engine, model) = (Some(used), named),
                // Its role stopped: no model would answer.
                Availability::NoFallback { .. } => (engine, model) = (None, None),
                _ => {}
            }
        }
        match (engine, model) {
            (None, _) => "no engine".to_owned(),
            (Some(engine), Some(model)) if !model.is_empty() => format!("{engine} › {model}"),
            (Some(engine), _) => engine,
        }
    }

    /// The pane to start before the first event, and how to start it.
    pub fn initial_spawn(&self) -> (PaneId, SpawnSpec) {
        (
            self.tab().focus,
            self.spawn_spec(self.launch_cwd.clone(), self.focused_size()),
        )
    }

    pub fn input(&self) -> InputMode {
        self.input
    }

    /// Whether a chat waits on a command in any of the panes `ids` (a run in
    /// flight, or one the user ran from a typed line).
    fn waits_on_command(&self, ids: impl IntoIterator<Item = PaneId>) -> bool {
        ids.into_iter()
            .filter_map(|id| self.panes.get(&id).and_then(PaneState::pty))
            .any(|pty| pty.run.is_some())
    }

    /// The statusline label when it says more than [`InputMode::label`]: the
    /// quit prompt naming what still runs in the panes, in at most `room`
    /// columns. Three jobs at most, each shortened to [`JOB_NAME_MAX`]
    /// columns; fewer when they do not fit, then only how many.
    pub fn status_label(&self, room: usize) -> Option<String> {
        // Closing kills a chat's `run_shell` line before its files are told.
        let closed: Option<(&str, Vec<PaneId>)> = match self.input {
            InputMode::Confirm(Confirm::ClosePane | Confirm::ClosePaneWaited) => {
                Some(("pane", vec![self.tab().focus]))
            }
            InputMode::Confirm(Confirm::CloseTab | Confirm::CloseTabWaited) => {
                Some(("tab", self.tab().tree.leaves()))
            }
            _ => None,
        };
        if let Some((what, ids)) = closed {
            let unlisted = (ids.iter())
                .filter_map(|id| self.panes.get(id).and_then(PaneState::chat_state))
                .any(ChatState::runs_shell_line);
            let label = format!("Close {what}? what its command changed will not be listed (y/n)");
            return (unlisted && text_width(&label) <= room).then_some(label);
        }
        // The commands the chats run die with the quit, like the pane jobs.
        let commands = (self.panes.values())
            .filter_map(PaneState::chat_state)
            .filter_map(ChatState::running_command);
        let running: Vec<&str> = commands
            .chain(self.still_running.iter().map(String::as_str))
            .chain(self.serving_others.then_some(SHARED_SERVER))
            .collect();
        if self.input == InputMode::Confirm(Confirm::Quit)
            && running.is_empty()
            && self.waits_on_command(self.panes.keys().copied())
        {
            let label = "Quit? a command the chat waits for is running (y/n)";
            return (text_width(label) <= room).then(|| label.to_owned());
        }
        if self.input != InputMode::Confirm(Confirm::Quit) || running.is_empty() {
            return None;
        }
        let total = running.len();
        let named = (1..=total.min(3)).rev().map(|shown| {
            let names: Vec<String> = running[..shown]
                .iter()
                .map(|name| fit(name, JOB_NAME_MAX))
                .collect();
            let more = match total - shown {
                0 => String::new(),
                n => format!(" +{n} more"),
            };
            format!("Quit? still running: {}{more} (y/n)", names.join(", "))
        });
        // A quit leaves no time to compare what a `run_shell` line changed.
        let unlisted = (self.panes.values())
            .filter_map(PaneState::chat_state)
            .any(ChatState::runs_shell_line);
        let named: Vec<String> = named.collect();
        let warned = unlisted.then(|| {
            (named.iter())
                .map(|label| label.replace(" (y/n)", "; what it changed will not be listed (y/n)"))
                .collect::<Vec<_>>()
        });
        // The first name with the warning, before more names without it.
        (warned.into_iter().flatten())
            .chain(named)
            .chain([format!("Quit? {total} still running (y/n)")])
            .find(|label| text_width(label) <= room)
    }

    /// The open menu, if any.
    pub fn menu(&self) -> Option<&MenuState> {
        self.menu.as_ref()
    }

    /// The live config (the draft while the menu is open).
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// Whether a redraw is due. Reading it clears it.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    pub fn screen(&self) -> ScreenLayout {
        self.screen
    }

    /// Where every pane and separator of the tab goes inside the body; with
    /// the board open, only the chat drawn beside it.
    pub fn tiling(&self) -> Tiling {
        if self.tasks.is_some() {
            return self.board_tiling();
        }
        self.tab().tiling(self.screen.body)
    }

    /// Whether the focused pane is zoomed over the others; with the board
    /// open, whether its panel is.
    pub fn zoomed(&self) -> bool {
        (self.tasks.as_ref()).map_or(self.tab().zoom, |b| b.zoom && self.chat_has_keys())
    }

    /// COPY viewport position `(rows above the live bottom, history rows)`;
    /// `None` outside COPY and when the pane has no history (alternate screen).
    pub fn copy_position(&self) -> Option<(usize, usize)> {
        let InputMode::Copy(state) = &self.input else {
            return None;
        };
        let total = self.focused_pty()?.emu.scrollback_len();
        (total > 0).then_some((state.offset, total))
    }

    /// COPY cursor cell `(row, col)` inside the focused pane's viewport;
    /// `None` outside COPY and when the cursor is scrolled off screen.
    pub fn copy_cursor(&self) -> Option<(u16, u16)> {
        let InputMode::Copy(state) = &self.input else {
            return None;
        };
        let geo = self.copy_geometry();
        let top = (geo.first_line + geo.history).checked_sub(state.offset)?;
        let row = state.cursor.line.checked_sub(top)?;
        (row < usize::from(geo.rows)).then_some((row as u16, state.cursor.col))
    }

    /// The cells to paint as selected in the focused pane; `None` outside COPY
    /// and without a selection.
    pub fn copy_highlight(&self) -> Option<Highlight> {
        let InputMode::Copy(state) = &self.input else {
            return None;
        };
        let geo = self.copy_geometry();
        Some(Highlight {
            span: state.span(geo.cols)?,
            top_line: (geo.first_line + geo.history).saturating_sub(state.offset),
        })
    }

    /// The kind of the active selection, for the statusline marker.
    pub fn copy_selection_kind(&self) -> Option<SelectionKind> {
        let selection = match &self.input {
            InputMode::Copy(state) => state.selection,
            InputMode::ChatCopy(chat) => chat.state.selection,
            _ => None,
        };
        selection.map(|s| s.kind)
    }

    /// What the focused pane offers to copy mode.
    fn copy_geometry(&self) -> Geometry {
        let pane = self.copy_pane();
        let size = self.focused_size();
        Geometry {
            first_line: pane.first_line(),
            history: pane.scrollback_len(),
            rows: size.rows,
            cols: size.cols,
        }
    }

    /// Fresh COPY state. The view stays where it is (a wheel-scrolled pane is
    /// not thrown back to live); at the bottom the cursor is the live cursor,
    /// scrolled it is on the last visible row.
    fn enter_copy(&self) -> CopyState {
        let pane = self.copy_pane();
        CopyState::enter(
            self.copy_geometry(),
            pane.scrollback_offset(),
            pane.live_cursor(),
            pane.line_generation(),
        )
    }

    /// How many tabs are open.
    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    /// Index of the active tab.
    pub fn active_tab(&self) -> usize {
        self.active
    }

    /// One label per tab: `N cwd-basename`, or just `N` without a cwd.
    pub fn tab_labels(&self) -> Vec<String> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(index, tab)| {
                let number = index + 1;
                match self.panes[&tab.focus].effective_cwd() {
                    Some(cwd) => {
                        let name = cwd.file_name().map_or_else(
                            || "/".to_string(),
                            |name| name.to_string_lossy().into_owned(),
                        );
                        format!("{number} {name}")
                    }
                    None => number.to_string(),
                }
            })
            .collect()
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn focused(&self) -> PaneId {
        self.tab().focus
    }

    /// The emulator of pane `id`, if it exists.
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes
            .get(&id)
            .and_then(PaneState::pty)
            .map(|pty| &pty.emu)
    }

    /// The focused pane's PTY side, `None` when it is not a shell pane.
    fn focused_pty(&self) -> Option<&PtyPane> {
        self.focused_state().pty()
    }

    /// The emulator COPY works on. COPY is only entered on a shell pane and
    /// ends on every focus change, so the focus is always a PTY pane here.
    fn copy_pane(&self) -> &Pane {
        &self.focused_pty().expect("COPY runs on a shell pane").emu
    }

    fn copy_pane_mut(&mut self) -> &mut Pane {
        &mut self
            .focused_state_mut()
            .pty_mut()
            .expect("COPY runs on a shell pane")
            .emu
    }

    #[cfg(test)]
    fn focused_pane(&self) -> &Pane {
        self.copy_pane()
    }

    pub fn focused_size(&self) -> PaneSize {
        self.focused_state().size
    }

    // The focus always names a live pane: `split` focuses what it adds, and
    // `remove_pane` moves the focus off a pane before dropping it.
    /// Passes a window focus change to the focused pane, when its program
    /// asked for focus reports (mode 1004). The other panes keep theirs.
    fn report_window_focus(&self, focused: bool) -> Vec<Effect> {
        let asked = (self.focused_state().pty())
            .is_some_and(|pty| pty.emu.focus_reports() && pty.ended.is_none());
        if !asked {
            return Vec::new();
        }
        let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
        vec![Effect::WritePty(self.tab().focus, report.to_vec())]
    }

    fn focused_state(&self) -> &PaneState {
        &self.panes[&self.tab().focus]
    }

    fn focused_state_mut(&mut self) -> &mut PaneState {
        self.panes
            .get_mut(&self.tabs[self.active].focus)
            .expect("the focused pane exists")
    }

    /// The cwd a new pane or tab starts in: the focused pane's effective cwd,
    /// then the launch cwd, then `$HOME`, taking the first that still exists.
    /// `None` when none does (the spawn then falls back to `/`).
    fn inherited_cwd(&self) -> Option<PathBuf> {
        let focused = self.focused_state().effective_cwd();
        let home = self.home.as_deref().filter(|home| home.is_absolute());
        [focused, self.launch_cwd.as_deref(), home]
            .into_iter()
            .flatten()
            .find(|dir| (self.dir_exists)(dir))
            .map(Path::to_path_buf)
    }

    fn spawn_spec(&self, cwd: Option<PathBuf>, size: PaneSize) -> SpawnSpec {
        let cwd = cwd.unwrap_or_else(|| "/".into());
        let mut spec = SpawnSpec::new(self.shell.as_deref(), cwd, size);
        if let Some(machine) = self.build_machine {
            spec.env
                .extend(build_jobs::env(self.config.build_jobs, machine));
        }
        spec
    }

    /// The child's cwd for the statusline, with `$HOME` shown as `~`. Empty
    /// until the first cwd is known.
    pub fn cwd_label(&self) -> String {
        let Some(cwd) = self.focused_state().effective_cwd() else {
            return String::new();
        };
        self.home_label(cwd)
    }

    /// The folder of chat `id` as the user reads it: `$HOME` as `~`, with no
    /// control or bidi character. `None` for a pane that is not a chat or has
    /// no folder.
    pub fn chat_folder_label(&self, id: PaneId) -> Option<String> {
        let folder = self.panes.get(&id)?.chat_state()?.origin_cwd()?;
        Some(crate::core::ai::sanitize::clean(&self.home_label(folder)))
    }

    /// `cwd` as text, with `$HOME` shown as `~`.
    fn home_label(&self, cwd: &Path) -> String {
        let home = self.home.as_deref().filter(|home| home.parent().is_some());
        match home.and_then(|home| cwd.strip_prefix(home).ok()) {
            Some(rest) if rest.as_os_str().is_empty() => "~".into(),
            Some(rest) => format!("~/{}", rest.display()),
            None => cwd.display().to_string(),
        }
    }

    /// Test-only: opens a chat pane to the right of the focus.
    #[cfg(test)]
    pub(crate) fn open_chat(&mut self, origin: Option<PathBuf>) -> Vec<Effect> {
        self.split_with(Axis::X, NewPane::Chat(Box::new(ChatState::new(origin))))
    }

    /// Test-only: sends `text` from chat pane `id` to a ready ollama engine.
    #[cfg(test)]
    pub(crate) fn chat_send(&mut self, id: PaneId, text: &str) -> Vec<Effect> {
        use crate::core::ai::chat::{SendOutcome, engine::Availability};
        let ready = Availability::Ready {
            engine: "ollama".into(),
            model: Some("llama3:8b".into()),
        };
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        match chat.send(text, &ready, "") {
            SendOutcome::Sent { turn, request } => {
                self.dirty = true;
                vec![Effect::ChatSend {
                    pane: id,
                    turn,
                    request: *request,
                }]
            }
            SendOutcome::Refused => Vec::new(),
        }
    }

    /// Test-only: types `text` into the composer of chat pane `id`.
    #[cfg(test)]
    pub(crate) fn chat_type(&mut self, id: PaneId, text: &str) {
        // Typed text is other keys: it ends any hold, as a paste does.
        self.hold.end();
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().paste(text);
            self.dirty = true;
        }
    }

    /// Test-only: cancels the turn of chat pane `id`.
    #[cfg(test)]
    pub(crate) fn chat_cancel(&mut self, id: PaneId) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        chat.set_usage_config(self.ai.usage().clone());
        match chat.cancel() {
            Follow::CancelEngine => {
                self.dirty = true;
                vec![Effect::ChatCancel(id)]
            }
            Follow::Nothing => Vec::new(),
        }
    }

    /// Test-only: opens a chat pane as a new tab.
    #[cfg(test)]
    fn open_chat_tab(&mut self, origin: Option<PathBuf>) -> Vec<Effect> {
        self.new_tab_with(NewPane::Chat(Box::new(ChatState::new(origin))))
    }

    /// What the UI draws for pane `id`, if it exists.
    pub fn pane_view(&self, id: PaneId) -> Option<PaneView<'_>> {
        self.panes.get(&id).map(|state| match &state.content {
            PaneContent::Pty(pty) => PaneView::Pty(&pty.emu),
            PaneContent::Chat(chat) => PaneView::Chat(chat),
        })
    }

    /// COPY works on an emulator, so it must never outlive the focus on a
    /// shell pane: `copy_pane` relies on it.
    fn debug_assert_copy_on_shell(&self) {
        debug_assert!(
            !matches!(self.input, InputMode::Copy(_)) || self.focused_pty().is_some(),
            "COPY is only active while a shell pane has the focus"
        );
        debug_assert!(
            !matches!(self.input, InputMode::ChatCopy(_)) || self.focused_is_chat(),
            "chat COPY is only active while a chat pane has the focus"
        );
    }

    /// Whether `id` names a pane with a PTY behind it.
    /// The install an update pane runs, if `id` is one.
    fn update_run(&self, id: PaneId) -> Option<&UpdateRun> {
        self.panes.get(&id)?.pty()?.update.as_ref()
    }

    /// What pane `id` remembers of the program that ended in it.
    pub(crate) fn ended(&self, id: PaneId) -> Option<&ended::Ended> {
        self.panes.get(&id)?.pty()?.ended.as_ref()
    }

    /// Whether an install is running right now.
    fn update_running(&self) -> bool {
        self.panes.values().any(|state| {
            state
                .pty()
                .and_then(|pty| pty.update.as_ref())
                .is_some_and(|run| run.state == RunState::Running)
        })
    }

    /// Enter on the Updates row with a newer version known.
    fn on_update_command(&mut self) -> Vec<Effect> {
        let Some(latest) = self.update.clone() else {
            return Vec::new();
        };
        if self.update_running() {
            if let Some(menu) = self.menu.as_mut() {
                menu.set_copied("An update is already running in its own tab".to_owned());
            }
            return Vec::new();
        }
        let action = match &self.install_env {
            Some(env) => env.plan(Some(&latest)),
            None => UpdateAction::ShowCommand,
        };
        // The cargo was trusted at start-up; check it again right before it
        // runs. One that no longer passes is shown as refused.
        let refused = matches!(&action,
            UpdateAction::CargoInstall { program, .. } if !(self.cargo_check)(program));
        match action {
            UpdateAction::UpToDate => Vec::new(),
            UpdateAction::CargoInstall { .. } if refused => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.show_update_command(Fallback::UntrustedCargo);
                }
                Vec::new()
            }
            UpdateAction::ShowCommand => {
                let why = self
                    .install_env
                    .as_ref()
                    .map_or(Fallback::NotCargoInstall, InstallEnv::fallback);
                if let Some(menu) = self.menu.as_mut() {
                    menu.show_update_command(why);
                }
                Vec::new()
            }
            UpdateAction::CargoInstall {
                program,
                root,
                version,
            } => {
                // Built once: the pane shows and spawns this same argv. `plan`
                // already checked the version, so `None` is not expected; if
                // it happens, nothing runs and the command is shown.
                let Some(args) =
                    crate::core::update::install_args(root.to_str().unwrap_or_default(), &version)
                else {
                    if let Some(menu) = self.menu.as_mut() {
                        menu.show_update_command(Fallback::UnusablePath);
                    }
                    return Vec::new();
                };
                let path = self
                    .install_env
                    .as_ref()
                    .map(|env| env.path.clone())
                    .unwrap_or_default();
                let mut effects = self.new_tab_with(NewPane::Update {
                    program,
                    args,
                    version,
                    path,
                });
                // Leave the menu so focus lands on the update tab, whose first
                // lines say what is happening. Closed as Esc closes it: a
                // draft that was not saved is discarded, never saved here.
                effects.extend(self.close_menu(Outcome::Reverted));
                effects
            }
        }
    }

    /// An update pane's job ended, `ended` says how. Writes the final line into the pane (so a
    /// pane that stays shows it) and tells the user.
    fn update_ended(&mut self, id: PaneId, ended: UpdateEnded) {
        let Some(version) = self.update_run(id).map(|run| run.version.clone()) else {
            return;
        };
        let (state, text) = match ended {
            UpdateEnded::Code(0) => (
                RunState::Installed,
                crate::core::update::installed_text(&version),
            ),
            UpdateEnded::Code(code) => (RunState::Failed, crate::core::update::failed_text(code)),
            UpdateEnded::NotStarted => (RunState::Failed, crate::core::update::not_started_text()),
            UpdateEnded::NoStatus => (RunState::Failed, crate::core::update::no_status_text()),
        };
        if let Some(pty) = self.panes.get_mut(&id).and_then(PaneState::pty_mut) {
            pty.emu.feed(format!("\r\n{text}\r\n").as_bytes());
            if let Some(run) = pty.update.as_mut() {
                run.state = state;
            }
        }
        if state == RunState::Installed {
            self.installed = Some(version);
            self.update = None;
            if let Some(menu) = self.menu.as_mut() {
                menu.set_installed(self.installed.clone());
                menu.set_update(None);
            }
        }
        self.notice = Some(text);
        self.dirty = true;
    }

    /// A pty child is gone. A failed update pane stays so the error can be
    /// read, and so does a finished one that would be the last pane (closing
    /// it would quit the app); everything else closes.
    fn on_pty_exited(&mut self, id: PaneId) -> Vec<Effect> {
        // Ended already, by a stop from the board: nothing more to say.
        if self.ended(id).is_some() {
            return Vec::new();
        }
        // Gone without ever reporting a status (it was killed, or the
        // adapter lost it): a failure, and the pane stays to say so.
        if self
            .update_run(id)
            .is_some_and(|run| run.state == RunState::Running)
        {
            self.update_ended(id, UpdateEnded::NoStatus);
        }
        let last = self.tabs.len() == 1 && self.tabs[0].tree.leaves().len() == 1;
        let agent = self.agent_ran(id, false);
        let keep = match self.update_run(id).map(|run| run.state) {
            Some(RunState::Failed) => true,
            Some(RunState::Installed) => last,
            // The pane of an agent that ended stays, marked, until the user
            // closes it.
            Some(RunState::Running) | None => agent.is_some(),
        };
        if !keep {
            return self.remove_pane(id);
        }
        let ran = agent.or_else(|| {
            let run = self.update_run(id)?;
            let installed = run.state == RunState::Installed;
            Some(ended::Ran::Update {
                version: run.version.clone(),
                installed,
            })
        });
        self.end_pane(id, ran)
    }

    fn is_shell(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .is_some_and(|state| state.pty().is_some())
    }

    /// [`update`](Self::update) for tests that are not about the folder. What
    /// the update itself opens is settled as it always was: a chat that asks
    /// the runtime to probe its folder is answered "concrete", and a picker
    /// the update opened (an unknown folder, a resume without one) is closed
    /// with the held-back steps run. Pickers that were open before are left
    /// alone.
    #[cfg(test)]
    pub(crate) fn update_settled(&mut self, event: AppEvent) -> Vec<Effect> {
        let had: Vec<PaneId> = self
            .panes
            .keys()
            .copied()
            .filter(|id| self.picker_open(*id))
            .collect();
        let mut settled = Vec::new();
        for effect in self.update(event) {
            match effect {
                Effect::ProbeFolder {
                    pane,
                    path,
                    purpose: FolderPurpose::Open,
                } => settled.extend(self.update(AppEvent::FolderProbed {
                    pane,
                    purpose: FolderPurpose::Open,
                    result: Ok(Probed {
                        path,
                        verdict: crate::core::ai::chat::folder::Verdict::Concrete,
                        drive: false,
                        main_repo: None,
                        project_root: None,
                        policy: None,
                    }),
                })),
                // A repo with a commit: the worktree question opens.
                Effect::TaskGit(TaskGitCmd::Commits { seq, token, .. }) => {
                    let unborn = false;
                    let reply = TaskGitReply::Commits { seq, token, unborn };
                    settled.extend(self.update(AppEvent::TaskGit(reply)));
                }
                effect => settled.push(effect),
            }
        }
        for id in self.panes.keys().copied().collect::<Vec<_>>() {
            if had.contains(&id) || !self.picker_open(id) {
                continue;
            }
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.close_folder_picker();
            }
            // What the picker gathered is not part of the old behaviour.
            settled.retain(|effect| {
                !matches!(
                    effect,
                    Effect::ProbeFolders { pane, .. }
                        | Effect::Store(StoreCmd::RecentFolders { pane, .. })
                        if *pane == id
                )
            });
            settled.extend(self.finish_open(id));
        }
        settled
    }

    pub fn update(&mut self, event: AppEvent) -> Vec<Effect> {
        // Output, the mouse and the animation move no agent between states.
        let observes = !matches!(
            event,
            AppEvent::Pty(..) | AppEvent::Mouse(_) | AppEvent::AnimTick
        );
        let by_key = matches!(event, AppEvent::Key(_));
        let beside = self.board_split();
        // Before the event: it may close the chat or move its folder.
        if observes {
            self.note_engram_closed();
        }
        let mut effects = match event {
            AppEvent::Key(key) => {
                // Only a click right after the one that showed a URL opens it.
                self.shown_link = None;
                self.on_key(key)
            }
            AppEvent::Mouse(mouse) => self.on_mouse(mouse),
            AppEvent::Paste(text) => self.on_paste(&text),
            AppEvent::Resize { cols, rows } => self.on_resize(cols, rows),
            // Events for panes that no longer exist are dropped.
            // A chat pane has no PTY, so no PTY event is meant for it either.
            AppEvent::Pty(id, event) if self.is_shell(id) => {
                let spoke = matches!(event, PtyEvent::Output(_));
                let mut effects = self.on_pty(id, event);
                if spoke {
                    effects.extend(self.type_connector(id));
                }
                effects
            }
            AppEvent::Cwd(id, cwd) if self.is_shell(id) => self.on_cwd(id, cwd),
            AppEvent::Remote(id, remote) => self.on_remote(id, remote),
            AppEvent::Pty(..) | AppEvent::Cwd(..) => Vec::new(),
            AppEvent::Run(id, event) => self.on_run(id, event),
            AppEvent::FolderProbed {
                pane,
                purpose,
                result,
            } => self.on_folder_probed(pane, purpose, result),
            AppEvent::OriginProbed { pane, folder, repo } => {
                self.on_origin_probed(pane, &folder, repo)
            }
            AppEvent::GuardReset(id) => self.on_guard_reset(id),
            AppEvent::Orchestra(id, event) => self.on_orchestra(id, event),
            AppEvent::FoldersProbed {
                pane,
                id,
                found,
                busy,
            } => self.on_folders_probed(pane, id, found, busy),
            AppEvent::FolderCompleted {
                pane,
                id,
                text,
                found,
            } => self.on_folder_completed(pane, id, &text, &found),
            AppEvent::SpawnFailed(id, _) if self.update_run(id).is_some() => {
                self.update_ended(id, UpdateEnded::NotStarted);
                Vec::new()
            }
            AppEvent::SpawnFailed(id, error) if self.task_of(id).is_some() => {
                self.task_spawn_failed(id, &error)
            }
            AppEvent::SpawnFailed(id, error) if self.is_shell(id) => {
                let effects = self.remove_pane(id);
                self.notice = Some(format!("spawn failed: {error}"));
                effects
            }
            AppEvent::SpawnFailed(..) => Vec::new(),
            AppEvent::ConfigSaved => self.on_config_saved(None),
            AppEvent::ConfigSaveFailed(message) => self.on_config_saved(Some(message)),
            // Even an empty (failed) result ends the run, so the triggers re-arm.
            AppEvent::EnginesDetected(detection) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.set_engines(Some(detection.clone()));
                }
                self.engines = Some(detection);
                self.detecting = false;
                self.dirty = true;
                let mut effects = self.run_waiting_sends();
                if std::mem::take(&mut self.pending_force) {
                    effects.extend(self.request_forced_detection());
                    self.sync_checking();
                }
                effects
            }
            AppEvent::Chat(id, turn, event) => self.on_chat(id, turn, event),
            AppEvent::FilesLeft(pane, _, lines) => {
                let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) else {
                    return Vec::new();
                };
                for line in lines {
                    chat.files_line(line);
                }
                self.store_effects(pane)
            }
            AppEvent::Memory(reply) => self.on_memory_reply(&reply),
            AppEvent::LocalMemory(reply) => self.on_local_reply(&reply),
            AppEvent::RepoChecked { pane, cwd, found } => self.on_repo_checked(pane, &cwd, found),
            AppEvent::TaskGit(reply) => self.on_task_git(&reply),
            AppEvent::Store(reply) => {
                let mut effects = self.on_history_reply(&reply);
                effects.extend(self.on_store_reply(&reply));
                effects.extend(self.on_runs_reply(&reply));
                effects
            }
            // What was just installed is not news any more.
            AppEvent::UpdateChecked(_) if self.installed.is_some() => Vec::new(),
            AppEvent::UpdateChecked(update) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.set_update(update.clone());
                }
                self.update = update;
                self.dirty = true;
                Vec::new()
            }
            // Only the open quit prompt shows it; a late answer is dropped.
            AppEvent::StillRunning(names) if self.input == InputMode::Confirm(Confirm::Quit) => {
                self.still_running = names;
                self.dirty = true;
                Vec::new()
            }
            AppEvent::StillRunning(_) => Vec::new(),
            AppEvent::ServerAnswersOthers if self.input == InputMode::Confirm(Confirm::Quit) => {
                self.serving_others = true;
                self.dirty = true;
                Vec::new()
            }
            AppEvent::ServerAnswersOthers => Vec::new(),
            AppEvent::ShellsProbed(search, readings) => self.on_shells_probed(*search, readings),
            AppEvent::PromptReady(id, resolved) => self.on_prompt_ready(id, resolved),
            AppEvent::AnimTick => self.on_anim_tick(),
            AppEvent::MemoryTick => self.on_memory_tick(),
            AppEvent::ProbeTick => self.on_probe_tick(),
            AppEvent::ProbeSaveFailed(reason) => self.on_probe_save_failed(&reason),
            AppEvent::ManagedStarted(started) => {
                self.dirty = true;
                match started {
                    Ok(()) => {
                        self.notice = Some(MANAGED_READY.to_owned());
                        vec![Effect::RedetectEngines]
                    }
                    Err(reason) => {
                        self.notice = Some(reason);
                        Vec::new()
                    }
                }
            }
            AppEvent::HubReply(ask, answer) => self.on_hub_reply(ask, answer),
            AppEvent::OllamaReply(ask, answer) => self.on_ollama_reply(ask, answer),
            AppEvent::DownloadProgress { done, total } => self.on_download_progress(done, total),
            AppEvent::DownloadEnd(end) => self.on_download_end(end),
            AppEvent::InstallProgress { id, done, .. } => self.on_install_progress(id, done),
            AppEvent::InstallReply(id, answer) => self.on_install_reply(id, answer),
            AppEvent::DeleteReply { ask, answer } => self.on_delete_reply(ask, answer),
            AppEvent::DeleteMeasured { ask, answer } => self.on_delete_measured(ask, answer),
            AppEvent::InstallWarning(warning) => self.on_install_warning(warning),
            AppEvent::InstallNewer(notice) => self.on_install_newer(notice),
            AppEvent::HfAccount(reply) => self.on_account_reply(reply),
            AppEvent::McpProbe(id, report) => self.on_mcp_probe(id, report),
            AppEvent::McpPresence(presence) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.presence_reply(presence);
                    self.dirty = true;
                }
                Vec::new()
            }
            AppEvent::SecretSaved(reply) => self.on_secret_reply(reply, true),
            AppEvent::BackupDeleted(reply) => self.on_secret_reply(reply, false),
            AppEvent::ApprovalSet(reply) => {
                self.dirty = true;
                match self.menu.as_mut() {
                    Some(menu) => {
                        let command = menu.approval_reply(reply);
                        self.on_menu_command(command)
                    }
                    None => {
                        self.notice = Some(reply.unwrap_or_else(|notice| notice));
                        Vec::new()
                    }
                }
            }
            AppEvent::KitSaved(kit, reply) => {
                self.on_kit_saved(kit, reply);
                Vec::new()
            }
            AppEvent::GoogleConnected(done) => {
                self.dirty = true;
                match self.menu.as_mut() {
                    Some(menu) => {
                        let command = menu.google_connected(done);
                        self.on_menu_command(command)
                    }
                    None => {
                        self.notice = Some(done.notice().to_owned());
                        Vec::new()
                    }
                }
            }
            // With the menu closed nobody waits for a plan or a client line.
            AppEvent::GooglePlan(reply) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.google_plan(reply);
                    self.dirty = true;
                }
                Vec::new()
            }
            AppEvent::GoogleClient(reply) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.google_client(reply);
                    self.dirty = true;
                }
                Vec::new()
            }
            AppEvent::McpLink(step) => self.on_mcp_link(step),
            AppEvent::GscLine(reply, notice) => self.on_gsc_line(reply, notice),
            AppEvent::OpenFailed(url) => self.on_open_failed(&url),
            AppEvent::StarChecked(due) => self.on_star_checked(due),
            AppEvent::Starred(reply) => self.on_starred(&reply),
            AppEvent::Clipboard { seq, result } => self.on_clipboard(seq, result),
            AppEvent::IssueSent(reply) => match self.menu.as_mut() {
                Some(menu) => {
                    let command = menu.feedback_reply(reply);
                    self.dirty = true;
                    self.on_menu_command(command)
                }
                None => Vec::new(),
            },
            AppEvent::AlertUnshown(body) => {
                self.alert_unshown(body);
                Vec::new()
            }
            AppEvent::NotifyTested(report) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.set_test_report(report);
                    self.dirty = true;
                }
                Vec::new()
            }
            AppEvent::WindowFocus(focused) => {
                self.window_focused = focused;
                self.report_window_focus(focused)
            }
            AppEvent::Batch(pane, event) => self.on_batch_event(pane, event),
            AppEvent::Badges(badges) => self.sync_batches(&badges),
        };
        effects.extend(self.settle_board_chat(beside, by_key));
        debug_assert_eq!(
            self.menu.is_some(),
            self.input == InputMode::Menu,
            "the menu state and the MENU mode go together"
        );
        self.debug_assert_copy_on_shell();
        effects.extend(self.usage_read_effects());
        effects.extend(self.release_held());
        // The menu survives a focus move, a pane exit and a `/cd`: its mark
        // follows the chat that is focused now.
        let project_local = self.menu.is_some() && self.status_project_local_only();
        let project = self.menu.is_some().then(|| self.project_facts()).flatten();
        if let Some(menu) = self.menu.as_mut() {
            menu.set_project_local(project_local);
            menu.set_project(project);
        }
        if observes {
            effects.extend(self.observe_agents());
            self.note_engram_closed();
        }
        self.seal_engram(&mut effects);
        effects
    }

    /// Cursor shape the outer terminal should show: a steady block in COPY
    /// (the viewport may be away from the child's cursor), otherwise whatever
    /// the child last requested.
    pub fn cursor_shape(&self) -> CursorShape {
        match self.input {
            InputMode::Copy(_) => CursorShape {
                kind: CursorKind::Block,
                blinking: false,
            },
            // A chat has no child to ask: its composer is an editor, so a bar.
            _ if self.focused_state().chat_state().is_some() => CursorShape {
                kind: CursorKind::Bar,
                blinking: true,
            },
            _ => self
                .focused_pty()
                .map(|pty| pty.emu.cursor_shape())
                .unwrap_or_default(),
        }
    }

    /// Release is always ignored. Repeat acts like Press where holding a key
    /// is meaningful (TERMINAL typing, COPY scrolling) and is dropped where a
    /// held key could trigger a one-shot decision (PREFIX, GROUP, CONFIRM).
    /// A terminal without key event types sends a held key as Presses: the
    /// menu, a confirm and the chat views take those as a repeat too
    /// (`held`), so a held decision key acts once. Navigation and typing act
    /// on every one.
    fn on_key(&mut self, key: KeyEvent) -> Vec<Effect> {
        let repeat = match key.kind {
            KeyEventKind::Press => false,
            KeyEventKind::Repeat => true,
            KeyEventKind::Release => {
                if self.held_exit == Some(key.code) {
                    self.held_exit = None;
                }
                self.hold.release(key.code);
                return Vec::new();
            }
        };
        let window = match self.input {
            // The key that gave the board the keys can still be held.
            InputMode::Tasks if self.held_exit != Some(key.code) => {
                crate::core::keys::BOARD_HOLD_WINDOW
            }
            _ => crate::core::keys::HOLD_WINDOW,
        };
        let held = self.hold.track_within(&key, (self.clock)(), window);
        if let Some(code) = self.held_exit {
            // A held key that left COPY, the menu or a prompt must not reach
            // the pane as typed text.
            let takes = matches!(self.input, InputMode::Terminal | InputMode::Tasks);
            if held && code == key.code && takes {
                return Vec::new();
            }
            if !repeat {
                self.held_exit = None;
            }
        }
        self.sync_armed();
        self.dirty |= self.notice.take().is_some();
        // The probe only watches: the key below is handled as usual.
        let mut effects = self.probe_key(&key, repeat);
        if repeat && matches!(self.input, InputMode::Prefix | InputMode::Group(_))
            || held && matches!(self.input, InputMode::Confirm(_))
        {
            return effects;
        }
        self.dirty = true;
        let on_board = self.input == InputMode::Tasks;
        let modal = matches!(
            self.input,
            InputMode::Menu
                | InputMode::Confirm(_)
                | InputMode::Resize
                | InputMode::Links
                | InputMode::Agents
                | InputMode::Tasks
        );
        effects.extend(match self.input {
            InputMode::Terminal => self.on_terminal_key(key, held),
            InputMode::Prefix => self.on_pending_key(PREFIX_TREE, &key),
            InputMode::Group(group) => self.on_pending_key(group.bindings, &key),
            InputMode::Copy(state) => self.on_copy_key(state, &key, repeat),
            InputMode::ChatCopy(state) => self.on_chat_copy_key(state, &key, repeat),
            InputMode::Resize => self.on_resize_key(&key),
            InputMode::Confirm(confirm) => self.on_confirm_key(confirm, &key),
            InputMode::Menu => self.on_menu_key(&key, held),
            InputMode::Links => self.on_link_list_key(&key, held),
            InputMode::Agents => self.on_agents_key(&key, held),
            InputMode::Tasks => self.on_board_key(&key, held),
        });
        // The rest of the hold of the key that closed a modal view is not
        // typed into the pane under it, nor is that of the key that went to the
        // board a key of the board.
        if modal && self.input == InputMode::Terminal || !on_board && self.input == InputMode::Tasks
        {
            self.hold_exit(&key);
        }
        effects
    }

    /// Opens the menu: captures the live config as the original.
    /// The forced tab bar may resize the panes.
    fn open_menu(&mut self) -> Vec<Effect> {
        self.menu = Some(
            MenuState::open(&self.config)
                .with_ai(self.ai.clone(), self.engines.clone())
                .with_project_local(self.status_project_local_only())
                .with_project(self.project_facts())
                .with_update(self.update.clone())
                .with_installed(self.installed.clone())
                .with_download(self.download.clone())
                .with_hf((self.hf_tokens)(), self.hf_account.clone())
                .with_opener(self.opener)
                .with_sandbox(self.jail.runs_commands())
                .with_build_machine(self.build_machine.unwrap_or_default())
                .with_connectors(
                    self.ai.mcp_servers().to_vec(),
                    self.mcp_probes.values().cloned().collect(),
                    self.config_path.clone(),
                )
                .with_feedback(crate::core::menu::feedback::Facts {
                    engines: self
                        .engines
                        .as_ref()
                        .map(crate::core::menu::feedback::engines),
                    ..self.host.clone()
                }),
        );
        self.input = InputMode::Menu;
        let mut effects = self.apply_config();
        effects.extend(self.request_detection());
        self.sync_checking();
        effects
    }

    /// Mirrors the run in flight into the menu's `refreshing…` cue. A result
    /// clears it through `set_engines`.
    fn sync_checking(&mut self) {
        if let Some(menu) = self.menu.as_mut() {
            menu.set_checking(self.detecting);
        }
    }

    /// The only way out of MENU. `Reverted` restores the config captured at
    /// open; `Saved` keeps the draft.
    fn close_menu(&mut self, outcome: Outcome) -> Vec<Effect> {
        let mut saved_over = None;
        let mut stop_download = false;
        let mut lowered = Vec::new();
        let mut turned_on = false;
        let local_was = self.ai.memory.local;
        let mut held = None;
        if let Some(menu) = self.menu.take() {
            // The wizard goes with the menu: its download must not run on.
            stop_download = menu.install_downloading();
            match outcome {
                Outcome::Reverted => self.config = menu.original(),
                Outcome::Saved => {
                    saved_over = Some((
                        self.ai.managed().cloned(),
                        self.ai.managed_options().idle(),
                        self.ai.local_only(),
                    ));
                    let github = self.ai.toggle(crate::core::ai::config::ToolToggle::Github);
                    let was_local_only = self.ai.local_only();
                    let saved = write::GRANTS.map(|toggle| self.ai.toggle(toggle));
                    let rules = self.chat_rules();
                    let was = self.ai.clone();
                    let mut draft = menu.ai_draft();
                    // The write was answered later: a chat that became busy
                    // meanwhile keeps its rule until the next start.
                    if let Some(why) = self.project_draft_refused(&draft) {
                        draft.keep_projects_of(&self.ai);
                        held = Some(why.replace("not saved", "saved, but not applied"));
                    }
                    self.ai = draft;
                    self.engram_hold = Default::default();
                    // A saved project entry applies to every open chat now.
                    lowered.extend(self.retighten_runs(rules.clone()));
                    lowered.extend(self.mirror_after_save(&was, &rules));
                    // A saved Write or Exec toggle that changed makes its grant
                    // moot or unwanted: it ends either way.
                    for (toggle, before) in write::GRANTS.into_iter().zip(saved) {
                        if before != self.ai.toggle(toggle) {
                            let why = write::toggle_why(toggle);
                            lowered.extend(self.end_all_tool_grants(&[toggle], &why));
                            // The Write family is what auto-apply rides on.
                            if toggle == crate::core::ai::config::ToolToggle::Write {
                                self.end_all_auto_apply(&why);
                            }
                        }
                    }
                    // Turning local only on takes the GitHub tools from every chat
                    // and stops the cloud work in flight.
                    if !was_local_only && self.ai.local_only() {
                        lowered.extend(self.local_only_turned_on(github));
                        turned_on = true;
                    }
                    // Turning the saved toggle off takes the tools from every chat.
                    if github && !self.ai.toggle(crate::core::ai::config::ToolToggle::Github) {
                        self.end_all_grants(github::TOGGLE_ENDED);
                    }
                }
            }
            if !self.ai.memory.active() {
                self.memory_turned_off();
            } else {
                self.sync_memory_lines();
            }
        }
        self.input = InputMode::Terminal;
        // The forced tab bar goes away with the menu, whatever the outcome.
        let mut effects = self.apply_config();
        effects.extend(lowered);
        if turned_on {
            effects.extend(self.stop_cloud_work());
        }
        effects.extend(self.sync_tools());
        // Local memory turned on reads the notes of every chat, which opened
        // while it was off and never asked.
        if !local_was && self.ai.memory.local {
            let chats: Vec<PaneId> = self
                .panes
                .iter()
                .filter(|(_, pane)| pane.chat_state().is_some())
                .map(|(id, _)| *id)
                .collect();
            for id in chats {
                // A chat still choosing its folder loads when it is settled.
                if self.opening.contains(&id) {
                    continue;
                }
                effects.extend(self.begin_local_memory(id));
            }
        }
        if stop_download {
            effects.push(Effect::Install(InstallAsk::Cancel));
        }
        if held.is_some() {
            self.notice = held;
        }
        // Last, so its notice is the one shown.
        if let Some((before, idle, local_only)) = saved_over {
            let now = self.ai.managed_options().idle();
            if now != idle {
                effects.push(Effect::ManagedIdle(now));
            }
            if self.ai.local_only() != local_only {
                effects.push(Effect::LocalOnly(self.ai.local_only()));
                // The listings the mode hid come back.
                if !self.ai.local_only() {
                    effects.extend(self.request_detection());
                }
            }
            effects.extend(self.start_managed(before.as_ref()));
        }
        effects
    }

    /// Whether the update checks may run: `[updates] check` and not local-only
    /// mode. The saved value is never rewritten.
    pub fn update_check_on(&self) -> bool {
        self.config.update_check && !self.ai.local_only()
    }

    /// Whether the start-up star check (it runs `gh api`) may run:
    /// `[ui] star_notice` and not local-only mode.
    pub fn star_check_on(&self) -> bool {
        self.config.star_notice && !self.ai.local_only()
    }

    /// The start of the managed llama-server when the saved config turned it
    /// on or changed its model since `before`, with its notice.
    fn start_managed(&mut self, before: Option<&ManagedServer>) -> Option<Effect> {
        let server = self.ai.managed().filter(|now| Some(*now) != before)?;
        let port = self.ai.servers().port("llamacpp")?;
        self.notice = Some(format!(
            "starting llama-server with {}…",
            gguf::label(&server.model)
        ));
        Some(Effect::StartManaged {
            model: server.model.clone(),
            port,
        })
    }

    /// Brings the host mouse capture in line with `config.mouse`: one effect
    /// when it differs from the state last asked for, none otherwise.
    pub fn sync_mouse(&mut self) -> Option<Effect> {
        (self.config.mouse != self.mouse_captured).then(|| {
            self.mouse_captured = self.config.mouse;
            Effect::MouseCapture(self.mouse_captured)
        })
    }

    /// Tells the runtime the job count of the chats' commands: one effect
    /// when it differs from the one last sent, none otherwise.
    pub fn sync_build_env(&mut self) -> Option<Effect> {
        let machine = self.build_machine?;
        let jobs = machine.jobs(self.config.build_jobs);
        (self.build_jobs_sent != Some(jobs)).then(|| {
            self.build_jobs_sent = Some(jobs);
            Effect::BuildEnv(build_jobs::env(self.config.build_jobs, machine))
        })
    }

    /// Lays the screen out again for the live config, telling only the panes
    /// whose size changed, and brings the mouse capture in line with it.
    fn apply_config(&mut self) -> Vec<Effect> {
        self.refresh_screen();
        let mut effects = self.relayout();
        effects.extend(self.sync_mouse());
        effects.extend(self.sync_build_env());
        effects
    }

    fn on_menu_key(&mut self, key: &KeyEvent, repeat: bool) -> Vec<Effect> {
        // The draft is what was written: it waits for the answer of its save.
        if self.saves.contains(&SaveFor::Menu) {
            return Vec::new();
        }
        let turns = self.running_turns();
        let Some(menu) = self.menu.as_mut() else {
            debug_assert!(false, "MENU mode without menu state");
            return Vec::new();
        };
        menu.set_term(self.term.0, self.term.1);
        menu.set_turns(turns);
        let command = menu.on_key(key, repeat, &mut self.config);
        self.on_menu_command(command)
    }

    /// What the app does for a menu key or click.
    fn on_menu_command(&mut self, command: MenuCommand) -> Vec<Effect> {
        match command {
            MenuCommand::Changed => self.apply_config(),
            MenuCommand::Cancel => self.close_menu(Outcome::Reverted),
            MenuCommand::Save => self.request_save(),
            MenuCommand::Refresh => {
                let effects = self.request_forced_detection();
                self.sync_checking();
                effects
            }
            MenuCommand::Copy(text) => self.copy_from_menu(&text),
            MenuCommand::Update => self.on_update_command(),
            MenuCommand::CheckUpdate => vec![Effect::CheckUpdate],
            MenuCommand::TestNotify { mode, sound } => self.test_notify(mode, sound),
            MenuCommand::HubAsk(ask) => vec![Effect::HubAsk(ask)],
            MenuCommand::Download(job) => self.start_download(job),
            MenuCommand::CancelDownload => self.cancel_download(),
            MenuCommand::OllamaAsk(ask) => vec![Effect::OllamaAsk(ask)],
            MenuCommand::Pull(pull) => self.start_pull(pull),
            MenuCommand::Install(ask) => self.install_effects(ask),
            MenuCommand::DeleteModel(ask) => self.start_delete(ask),
            MenuCommand::MeasureModel(ask) => vec![Effect::MeasureModel(ask)],
            MenuCommand::HfAccount(ask) => vec![Effect::HfAccount(ask)],
            MenuCommand::Open(url) if !crate::core::opener::is_web_url(&url) => {
                self.on_open_failed(&url)
            }
            MenuCommand::Open(url) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.set_copied("Opened in your browser".to_owned());
                }
                vec![Effect::OpenUrl(url)]
            }
            MenuCommand::SendIssue(issue) => vec![Effect::SendIssue(issue)],
            MenuCommand::Probe(server) => self.start_mcp_probe(server),
            MenuCommand::CancelProbe => vec![Effect::CancelMcpProbe],
            MenuCommand::LoadPresence => vec![Effect::LoadPresence],
            MenuCommand::SaveSecret {
                server,
                name,
                value,
            } => vec![Effect::SaveSecret {
                server,
                name,
                value,
            }],
            MenuCommand::SaveClient {
                id,
                secret,
                replace,
            } => vec![Effect::SaveClient {
                id,
                secret,
                replace,
            }],
            MenuCommand::DeleteBackup => vec![Effect::DeleteBackup],
            MenuCommand::LinkGsc(plan) => vec![Effect::LinkGsc(plan)],
            MenuCommand::LinkGoogle { server, ask } => self.start_google_link(server, ask),
            MenuCommand::Connector(line) => self.start_connector(line),
            MenuCommand::PlanGoogle(ask) => vec![Effect::PlanGoogle(ask)],
            MenuCommand::ConnectGoogle(write) => vec![Effect::ConnectGoogle(write)],
            MenuCommand::EditApproval {
                name,
                level,
                expected,
            } => vec![Effect::EditApproval {
                name,
                level,
                expected,
            }],
            MenuCommand::None => Vec::new(),
        }
    }

    /// Puts `text` on the host clipboard (OSC 52) and says so in the menu
    /// footer and the notice. A text too large for one sequence is refused.
    /// The test action: Off has nothing to fire and says so; any other mode
    /// goes to the runtime, which reports what happened.
    fn test_notify(&mut self, mode: NotifyMode, sound: bool) -> Vec<Effect> {
        if mode == NotifyMode::Off {
            if let Some(menu) = self.menu.as_mut() {
                menu.set_test_report("notify is off".to_owned());
            }
            return Vec::new();
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.set_test_report("test running".to_owned());
        }
        vec![Effect::NotifyTest {
            mode,
            sound: plays_sound(mode, sound),
        }]
    }

    /// The answer of a save or of the backup deletion: the menu says it and
    /// reads the files again; with the menu closed the notice says it.
    fn on_secret_reply(&mut self, reply: Result<String, String>, save: bool) -> Vec<Effect> {
        let Some(menu) = self.menu.as_mut() else {
            self.notice = Some(reply.unwrap_or_else(|notice| notice));
            self.dirty = true;
            return Vec::new();
        };
        let command = if save {
            menu.secret_reply(reply)
        } else {
            menu.backup_reply(reply)
        };
        self.dirty = true;
        self.on_menu_command(command)
    }

    /// The checks of Link with Google answered: the menu prompts with the line
    /// or says why not; with the menu closed a refusal is said in the notice.
    fn on_gsc_line(&mut self, reply: Result<String, String>, said: Option<String>) -> Vec<Effect> {
        self.dirty = true;
        match (self.menu.as_mut(), reply) {
            (Some(menu), reply) => {
                let command = menu.link_reply(reply, said);
                self.on_menu_command(command)
            }
            (None, Err(notice)) => {
                self.notice = Some(notice);
                Vec::new()
            }
            (None, Ok(_)) => Vec::new(),
        }
    }

    /// The browser did not open `url`: the link is copied instead and the
    /// footer says why; links are copied from now on.
    fn on_open_failed(&mut self, url: &str) -> Vec<Effect> {
        self.opener = false;
        let Some(menu) = self.menu.as_mut() else {
            return self.copy_unopened_link(url);
        };
        menu.open_failed();
        self.dirty = true;
        let effects = self.copy_from_menu(url);
        if !effects.is_empty()
            && let Some(menu) = self.menu.as_mut()
        {
            self.clip_link = self.clipboard.is_some();
            let said = if self.clip_link {
                "copying link"
            } else {
                "link copied"
            };
            menu.set_copied(format!("The browser did not open: {said}"));
        }
        effects
    }

    /// [`App::on_open_failed`] with no menu to say so: the notice does.
    fn copy_unopened_link(&mut self, url: &str) -> Vec<Effect> {
        let effects = self.copy_to_clipboard(url);
        if effects.is_empty() {
            self.notice = Some("The browser did not open".to_owned());
            return effects;
        }
        self.clip_link = self.clipboard.is_some();
        let said = if self.clip_link {
            "copying link"
        } else {
            "link copied"
        };
        self.notice = Some(format!("The browser did not open: {said}"));
        self.dirty = true;
        effects
    }

    fn copy_from_menu(&mut self, text: &str) -> Vec<Effect> {
        if self.menu.is_none() {
            return Vec::new();
        }
        // The menu footer says why; the notice keeps what it had.
        let kept = self.notice.clone();
        let effects = self.copy_to_clipboard(text);
        let said = self.notice.clone().unwrap_or_default();
        let Some(menu) = self.menu.as_mut() else {
            return effects;
        };
        if effects.is_empty() {
            self.notice = kept;
            menu.set_error("Too large to copy".to_string());
        } else {
            menu.set_copied(said);
        }
        effects
    }

    /// Puts `text` on the host clipboard and says what happened in the
    /// notice. OSC 52 always goes out when `text` fits in one sequence; a
    /// local tool, when one fits the session, gets the text too and its
    /// outcome comes back as `AppEvent::Clipboard`. A tool is the only proof
    /// of a copy, so without one the notice says OSC 52 was only sent. A
    /// text too large for OSC 52 is refused unless a tool can take it.
    pub(super) fn copy_to_clipboard(&mut self, text: &str) -> Vec<Effect> {
        let sequence = osc52(text);
        let mut effects = Vec::new();
        match (&sequence, self.clipboard) {
            (Err(TooLarge), None) => {
                self.notice = Some("Selection too large to copy".to_string());
                return effects;
            }
            (Ok(_), None) => self.notice = Some(clipboard::osc52_only(self.ssh, self.tmux)),
            (_, Some(tool)) => {
                self.clip_seq += 1;
                self.clip_osc52 = sequence.is_ok();
                self.clip_link = false;
                self.notice = Some(clipboard::copying(tool));
            }
        }
        if let Ok(sequence) = sequence {
            effects.push(Effect::SetClipboard(sequence));
        }
        if self.clipboard.is_some() {
            effects.push(Effect::CopyLocal {
                seq: self.clip_seq,
                text: text.to_owned(),
            });
        }
        effects
    }

    /// The local tool of copy `seq` finished. An answer to an older copy is
    /// dropped. The notice and an open menu footer say how it went.
    fn on_clipboard(&mut self, seq: u64, result: Result<(), String>) -> Vec<Effect> {
        let Some(tool) = self.clipboard.filter(|_| seq == self.clip_seq) else {
            return Vec::new();
        };
        let said = match result {
            Ok(()) => clipboard::copied(tool),
            Err(reason) if self.clip_osc52 => clipboard::failed(tool, &reason),
            Err(reason) => clipboard::failed_too_large(tool, &reason),
        };
        let said = match self.clip_link {
            true => format!("The browser did not open: {said}"),
            false => said,
        };
        if let Some(menu) = self.menu.as_mut() {
            menu.set_copied(said.clone());
        }
        self.notice = Some(said);
        self.dirty = true;
        Vec::new()
    }

    /// An unchanged draft has nothing to save and closes at once. A changed
    /// one asks the runtime to write it; the menu stays open until the
    /// answer (`ConfigSaved` or `ConfigSaveFailed`) arrives.
    fn request_save(&mut self) -> Vec<Effect> {
        let edits = self
            .menu
            .as_ref()
            .map(|menu| menu.edits(&self.config))
            .unwrap_or_default();
        if let Some(why) = self.project_save_refused() {
            if let Some(menu) = self.menu.as_mut() {
                menu.set_error(why);
            }
            self.dirty = true;
            return Vec::new();
        }
        if edits.is_empty() {
            self.close_menu(Outcome::Saved)
        } else {
            self.saves.push_back(SaveFor::Menu);
            vec![Effect::SaveConfig(edits)]
        }
    }

    /// The answer to the oldest config write still unanswered goes to the one
    /// that asked for it: an accepted notice, a turn that adopted a local
    /// model, or the menu (also any answer nobody waits for).
    fn on_config_saved(&mut self, failed: Option<String>) -> Vec<Effect> {
        match (self.saves.pop_front(), failed) {
            (Some(SaveFor::Notice), failed) => self.on_notice_saved(failed),
            (Some(SaveFor::Adopt), None) => Vec::new(),
            (Some(SaveFor::Adopt), Some(message)) => {
                // The server starts all the same; only the choice is lost.
                self.notice = Some(format!(
                    "could not save the llama.cpp model: {message}; \
                     llama-server starts for this session only"
                ));
                self.dirty = true;
                Vec::new()
            }
            // Results of a save are stale when the menu is gone.
            (_, None) if self.menu.is_some() => {
                self.dirty = true;
                // Where the file is, so the user can find it; a notice from
                // the save itself (the managed start) replaces it.
                self.notice = self
                    .config_path
                    .as_deref()
                    .map(|path| format!("saved to {}", self.home_label(path)));
                self.close_menu(Outcome::Saved)
            }
            (_, None) => Vec::new(),
            (_, Some(message)) => {
                if let Some(menu) = self.menu.as_mut() {
                    menu.set_error(message);
                    self.dirty = true;
                }
                Vec::new()
            }
        }
    }

    fn on_terminal_key(&mut self, key: KeyEvent, repeat: bool) -> Vec<Effect> {
        if prefix::is_prefix(&key) {
            self.input = InputMode::Prefix;
            return Vec::new();
        }
        if self.focused_is_chat() {
            // The star prompt sees the key first: `g` answers it, any other
            // key dismisses it and still goes to the chat.
            let (mut effects, answered) = self.answer_star(self.tab().focus, &key, repeat);
            if !answered {
                effects.extend(self.on_chat_key(key, repeat));
            }
            return effects;
        }
        if self.say_ended() {
            return Vec::new();
        }
        let Some(pty) = self.focused_pty() else {
            return Vec::new();
        };
        let Some(bytes) = encode_key(key, pty.emu.modes()) else {
            return Vec::new();
        };
        self.note_user_key(&key);
        self.return_to_live();
        vec![Effect::WritePty(self.tab().focus, bytes)]
    }

    /// The byte of the prefix key just pressed, for the focused shell pane.
    /// A pane that is not a shell has no program to receive it: a notice.
    fn send_prefix_literal(&mut self, alias: bool) -> Vec<Effect> {
        if self.focused_pty().is_none() {
            self.notice = Some("The prefix key has no program to go to here".to_string());
            return Vec::new();
        }
        if self.say_ended() {
            return Vec::new();
        }
        self.return_to_live();
        self.mark_dirty(self.tab().focus);
        self.note_typed(self.tab().focus);
        let byte = if alias { ALIAS_LITERAL } else { PREFIX_LITERAL };
        vec![Effect::WritePty(self.tab().focus, vec![byte])]
    }

    /// Resolve a key against the pending table (the root or an open group).
    /// `ShowCommands` is a no-op until the command viewer lands.
    fn on_pending_key(&mut self, table: &'static [Binding], key: &KeyEvent) -> Vec<Effect> {
        let step = match prefix::lookup(table, key) {
            // `w z` in one key for the chat of the board.
            Step::Cancel if self.sizes_chat(key) => Step::Run(PrefixAction::ToggleZoom),
            step => step,
        };
        if let Some(effects) = self.step_beside(step) {
            return effects;
        }
        self.input = match step {
            Step::Enter(group) => InputMode::Group(group),
            Step::Run(PrefixAction::RequestQuit) => InputMode::Confirm(Confirm::Quit),
            Step::Run(PrefixAction::EnterCopy) if self.focused_pty().is_none() => {
                self.enter_chat_copy()
            }
            Step::Run(PrefixAction::EnterCopy) => InputMode::Copy(self.enter_copy()),
            Step::Run(PrefixAction::EnterResize) => InputMode::Resize,
            Step::Run(PrefixAction::ClosePane) if self.tabs.len() > 1 || self.tab_panes() > 1 => {
                let waited = usize::from(self.waits_on_command([self.tab().focus]));
                InputMode::Confirm([Confirm::ClosePane, Confirm::ClosePaneWaited][waited])
            }
            Step::Run(PrefixAction::CloseTab) if self.tabs.len() > 1 => {
                let waited = usize::from(self.waits_on_command(self.tab().tree.leaves()));
                InputMode::Confirm([Confirm::CloseTab, Confirm::CloseTabWaited][waited])
            }
            // Closing the last pane of the only tab quits; so does closing the only tab.
            Step::Run(PrefixAction::ClosePane | PrefixAction::CloseTab) => {
                InputMode::Confirm(Confirm::Quit)
            }
            Step::Cancel
            | Step::Run(
                PrefixAction::SendPrefixLiteral
                | PrefixAction::SendAliasLiteral
                | PrefixAction::SplitRight
                | PrefixAction::SplitBelow
                | PrefixAction::ToggleZoom
                | PrefixAction::Focus(_)
                | PrefixAction::OpenMenu
                | PrefixAction::OpenChat
                | PrefixAction::SaveNote
                | PrefixAction::ToggleMemory
                | PrefixAction::Summarize
                | PrefixAction::ViewWorker
                | PrefixAction::ResumeRun
                | PrefixAction::DiscardRun
                | PrefixAction::RunInPane
                | PrefixAction::ToggleApproval
                | PrefixAction::OpenExecGrant
                | PrefixAction::OpenWriteGrant
                | PrefixAction::EditTags,
            ) => InputMode::Terminal,
            Step::Run(
                PrefixAction::ShowCommands
                | PrefixAction::ShowLinks
                | PrefixAction::ShowAgents
                | PrefixAction::OpenTasks
                | PrefixAction::NextAgent
                | PrefixAction::NewTab
                | PrefixAction::NextTab
                | PrefixAction::PrevTab
                | PrefixAction::GotoTab(_),
            ) => InputMode::Terminal,
        };
        match step {
            // The quit prompt names what still runs in the panes.
            Step::Run(
                PrefixAction::RequestQuit | PrefixAction::ClosePane | PrefixAction::CloseTab,
            ) if self.input == InputMode::Confirm(Confirm::Quit) => {
                self.still_running.clear();
                self.serving_others = false;
                vec![Effect::ListRunning]
            }
            // The literal is a byte for a child; a chat has none, so it says so.
            Step::Run(
                action @ (PrefixAction::SendPrefixLiteral | PrefixAction::SendAliasLiteral),
            ) => self.send_prefix_literal(action == PrefixAction::SendAliasLiteral),
            Step::Run(PrefixAction::NextAgent) => {
                self.notice = Some(tasks::needs::NO_BOARD.to_owned());
                Vec::new()
            }
            Step::Run(PrefixAction::OpenMenu) => self.open_menu(),
            Step::Run(PrefixAction::ShowLinks) => self.open_link_list(),
            Step::Run(PrefixAction::ShowAgents) => self.open_agents(),
            Step::Run(PrefixAction::OpenTasks) => self.open_board(),
            Step::Run(PrefixAction::OpenChat) => self.open_chat_pane(),
            // They would open a view under the folder picker.
            Step::Run(
                PrefixAction::EditTags
                | PrefixAction::SaveNote
                | PrefixAction::Summarize
                | PrefixAction::ToggleMemory
                | PrefixAction::RunInPane
                | PrefixAction::OpenExecGrant
                | PrefixAction::OpenWriteGrant
                | PrefixAction::ToggleApproval,
            ) if self.refuse_over_folder() => Vec::new(),
            // They would replace the transcript of a worker.
            Step::Run(
                PrefixAction::EditTags
                | PrefixAction::SaveNote
                | PrefixAction::Summarize
                | PrefixAction::RunInPane
                | PrefixAction::ToggleMemory
                | PrefixAction::OpenExecGrant
                | PrefixAction::OpenWriteGrant
                | PrefixAction::ToggleApproval,
            ) if self.refuse_over_run_view() => Vec::new(),
            // They would replace the conversation and hide a waiting confirm.
            Step::Run(
                PrefixAction::EditTags | PrefixAction::SaveNote | PrefixAction::Summarize,
            ) if self.refuse_over_approval() => Vec::new(),
            Step::Run(PrefixAction::SaveNote) if self.focused_is_chat() => {
                let id = self.tab().focus;
                self.chat_note_key(id)
            }
            Step::Run(PrefixAction::SaveNote) => {
                self.notice = Some(NOTE_CHAT_ONLY.to_string());
                Vec::new()
            }
            Step::Run(PrefixAction::EditTags) if self.focused_is_chat() => {
                let id = self.tab().focus;
                self.chat_tags_key(id)
            }
            Step::Run(PrefixAction::EditTags) => {
                self.notice = Some(TAGS_CHAT_ONLY.to_string());
                Vec::new()
            }
            Step::Run(PrefixAction::Summarize) if self.focused_is_chat() => {
                let id = self.tab().focus;
                self.chat_summary_key(id)
            }
            Step::Run(PrefixAction::Summarize) => {
                self.notice = Some(SUMMARY_CHAT_ONLY.to_string());
                Vec::new()
            }
            Step::Run(PrefixAction::ToggleMemory) if self.focused_is_chat() => {
                self.chat_toggle_memory()
            }
            Step::Run(PrefixAction::ToggleMemory) => {
                self.notice = Some(MEMORY_CHAT_ONLY.to_string());
                Vec::new()
            }
            Step::Run(PrefixAction::ViewWorker) => self.view_worker(),
            Step::Run(PrefixAction::ResumeRun) => self.resume_run(),
            Step::Run(PrefixAction::DiscardRun) => self.discard_run(),
            Step::Run(PrefixAction::RunInPane) => self.run_in_pane(),
            Step::Run(PrefixAction::ToggleApproval) => self.toggle_approval(),
            Step::Run(PrefixAction::OpenExecGrant) => {
                self.grant_key(crate::core::ai::config::ToolToggle::Exec)
            }
            Step::Run(PrefixAction::OpenWriteGrant) => {
                self.grant_key(crate::core::ai::config::ToolToggle::Write)
            }
            Step::Run(PrefixAction::SplitRight) => self.split(Axis::X),
            Step::Run(PrefixAction::SplitBelow) => self.split(Axis::Y),
            Step::Run(PrefixAction::Focus(dir)) => self.move_focus(dir),
            Step::Run(PrefixAction::EnterResize) => {
                self.tab_mut().zoom = false;
                self.relayout()
            }
            Step::Run(PrefixAction::ToggleZoom) => {
                let zoom = !self.tab().zoom;
                self.tab_mut().zoom = zoom;
                self.relayout()
            }
            Step::Run(PrefixAction::NewTab) => self.new_tab(),
            Step::Run(PrefixAction::NextTab) => {
                self.activate((self.active + 1) % self.tabs.len());
                Vec::new()
            }
            Step::Run(PrefixAction::PrevTab) => {
                self.activate((self.active + self.tabs.len() - 1) % self.tabs.len());
                Vec::new()
            }
            Step::Run(PrefixAction::GotoTab(n)) => {
                self.activate(usize::from(n).wrapping_sub(1));
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// How many panes the active tab holds.
    fn tab_panes(&self) -> usize {
        self.tab().tree.leaves().len()
    }

    /// Makes tab `index` the active one; a missing tab or the active one is a
    /// no-op. Leaving a tab ends COPY (its viewport goes back to the bottom)
    /// and RESIZE.
    fn activate(&mut self, index: usize) {
        if index >= self.tabs.len() || index == self.active {
            return;
        }
        // Every pane of the tab left goes live, wheel-scrolled or not.
        for left in self.tabs[self.active].tree.leaves() {
            if let Some(pty) = self.panes.get_mut(&left).and_then(PaneState::pty_mut) {
                pty.emu.set_scrollback(0);
            }
        }
        if matches!(self.input, InputMode::Copy(_) | InputMode::Resize) {
            self.input = InputMode::Terminal;
        }
        self.active = index;
        self.debug_assert_copy_on_shell();
    }

    /// Appends a tab with one pane, activates it and spawns its shell in the
    /// focused pane's cwd. The tab bar may appear, which resizes every tab.
    fn new_tab(&mut self) -> Vec<Effect> {
        self.new_tab_with(NewPane::Shell)
    }

    /// `new_tab` for any kind of pane; a shell or an update job is spawned.
    fn new_tab_with(&mut self, kind: NewPane) -> Vec<Effect> {
        let cwd = self.inherited_cwd();
        let id = self.ids.alloc();
        self.tabs.push(Tab {
            tree: Node::Leaf(id),
            focus: id,
            zoom: false,
            last_shell: None,
        });
        self.activate(self.tabs.len() - 1);
        self.refresh_screen();
        let size = body_size(self.screen.body);
        let spec = self.spec_for(&kind, cwd, size);
        let state = self.new_state(kind, size);
        let spawn = matches!(state.content, PaneContent::Pty(_));
        self.panes.insert(id, state);
        let mut effects = self.relayout();
        if spawn {
            effects.push(Effect::SpawnPane(id, spec));
        }
        effects
    }

    /// How to start the child of a new pane of `kind`.
    fn spec_for(&self, kind: &NewPane, cwd: Option<PathBuf>, size: PaneSize) -> SpawnSpec {
        match kind {
            NewPane::Update {
                program,
                args,
                path,
                ..
            } => {
                // Home, else the root: never the cwd of a pane, where a
                // `rust-toolchain` or `.cargo/config` of a project would
                // change what gets installed.
                let home = self.home.as_deref().filter(|h| (self.dir_exists)(h));
                let cwd = home.unwrap_or(Path::new("/")).to_path_buf();
                let mut spec = SpawnSpec::new(None, cwd, size);
                spec.program = program.clone();
                spec.args = args.clone();
                spec.report_status = true;
                // Under `umask 002` cargo would leave the binary group-writable
                // and the next start would turn the tools off (issue #526).
                spec.umask = Some(0o022);
                spec.env_os.push(("PATH".into(), path.clone()));
                spec
            }
            // Home, else the root, as for an update; `~` in the line is the
            // shell's own. The environment is the shell's: no `BROWSER` is
            // set (D18).
            NewPane::Connector => {
                let home = self.home.as_deref().filter(|h| (self.dir_exists)(h));
                self.spawn_spec(Some(home.unwrap_or(Path::new("/")).to_path_buf()), size)
            }
            NewPane::Agent { program, repo, cwd } => {
                crate::core::tasks::launch::terminal_spec(program, repo.clone(), cwd.clone(), size)
            }
            NewPane::Shell | NewPane::Chat(_) => self.spawn_spec(cwd, size),
        }
    }

    /// Drops tab `index` and its panes. The tab that takes its index becomes
    /// active (the last one if it was last); closing a tab before the active
    /// one keeps the active tab. The bar may disappear, which resizes every tab.
    fn drop_tab(&mut self, index: usize) -> Vec<Effect> {
        let leaves = self.tabs[index].tree.leaves();
        self.end_closing(&leaves);
        self.tabs.remove(index);
        let mut effects = self.end_effects(&leaves);
        effects.extend(self.close_run_effects(&leaves));
        effects.extend(self.deny_closing_runs(&leaves));
        for id in leaves {
            self.panes.remove(&id);
            self.drop_pane_stores(id);
            effects.extend(self.keep_pane_closed(id));
            self.drop_parked_send(id);
            self.drop_note_choices(id);
            self.drop_folder_state(id);
            self.drop_chat_slots(id);
        }
        if index == self.active {
            self.active = index.min(self.tabs.len() - 1);
            if matches!(self.input, InputMode::Copy(_) | InputMode::Resize) {
                self.input = InputMode::Terminal;
            }
        } else if index < self.active {
            self.active -= 1;
        }
        self.refresh_screen();
        effects.extend(self.relayout());
        effects
    }

    /// Recomputes the screen rects: the tab bar exists while there is more
    /// than one tab, and while the menu is open so the preview shows the
    /// real geometry (CM-8).
    fn refresh_screen(&mut self) {
        self.screen = ScreenLayout::new(
            self.term.0,
            self.term.1,
            self.tabs.len() > 1 || self.menu.is_some(),
            self.config.bars,
        );
    }

    /// Splits the focused pane and focuses the new one. A split the layout
    /// refuses (too small) changes nothing.
    fn split(&mut self, axis: Axis) -> Vec<Effect> {
        self.split_with(axis, NewPane::Shell)
    }

    /// `split` for any kind of pane; only a shell is spawned.
    fn split_with(&mut self, axis: Axis, kind: NewPane) -> Vec<Effect> {
        self.split_in(axis, kind, None)
    }

    /// `split_with` in folder `cwd`, or in the one the new pane inherits.
    fn split_in(&mut self, axis: Axis, kind: NewPane, cwd: Option<PathBuf>) -> Vec<Effect> {
        self.tab_mut().zoom = false;
        let target = self.tab().focus;
        let new = self.ids.alloc();
        let body = self.screen.body;
        match self.tab_mut().tree.split(body, target, new, axis) {
            Ok(()) => {}
            Err(SplitError::TooSmall) => {
                self.notice = Some(self.too_small_notice(axis, &kind, target));
                return self.relayout();
            }
            Err(SplitError::NotFound) => return self.relayout(),
        }
        let cwd = cwd.or_else(|| self.inherited_cwd());
        let size = self.layout_sizes()[&new];
        let spec = self.spec_for(&kind, cwd, size);
        let state = self.new_state(kind, size);
        let spawn = matches!(state.content, PaneContent::Pty(_));
        self.panes.insert(new, state);
        self.set_focus(new);
        let mut effects = self.relayout();
        if spawn {
            effects.push(Effect::SpawnPane(new, spec));
        }
        effects
    }

    /// Why a split the layout refused did nothing: the size of the pane and the
    /// minimum the split needs (a refused key is never silent). Short, with the
    /// numbers first, so the statusline does not clip them.
    fn too_small_notice(&self, axis: Axis, kind: &NewPane, target: PaneId) -> String {
        let (word, unit, need) = match axis {
            Axis::X => ("narrow", "cols", 2 * MIN_PANE.1 + 1),
            Axis::Y => ("short", "rows", 2 * MIN_PANE.0 + 1),
        };
        let have = tile(&self.tab().tree, self.screen.body)
            .panes
            .iter()
            .find(|(id, _)| *id == target)
            .map_or(0, |(_, r)| if axis == Axis::X { r.width } else { r.height });
        let what = match kind {
            NewPane::Chat(_) => "chat",
            NewPane::Shell
            | NewPane::Update { .. }
            | NewPane::Connector
            | NewPane::Agent { .. } => "split",
        };
        format!("{what}: pane too {word} ({have} {unit}, needs {need})")
    }

    fn new_state(&self, kind: NewPane, size: PaneSize) -> PaneState {
        match kind {
            NewPane::Shell | NewPane::Connector | NewPane::Agent { .. } => {
                PaneState::new(size, self.hostname.as_deref())
            }
            NewPane::Update {
                program,
                args,
                version,
                ..
            } => {
                let mut state = PaneState::new(size, self.hostname.as_deref());
                if let Some(pty) = state.pty_mut() {
                    // What is about to run, in lazarobox's own words, before
                    // anything cargo prints.
                    let line = crate::core::update::running_text(&program, &args);
                    let plain = crate::core::update::started_text(&version);
                    pty.emu
                        .feed(format!("{plain}\r\n\r\n{line}\r\n").as_bytes());
                    pty.update = Some(UpdateRun {
                        version,
                        state: RunState::Running,
                    });
                }
                state
            }
            NewPane::Chat(chat) => PaneState::chat(size, *chat),
        }
    }

    /// Moves the focus to the neighbour in `dir`. A zoomed tab is unzoomed
    /// first, even at an edge, so the other panes come back into view.
    fn move_focus(&mut self, dir: Direction) -> Vec<Effect> {
        self.tab_mut().zoom = false;
        let tiling = tile(&self.tab().tree, self.screen.body);
        if let Some(next) = neighbour(&tiling, self.tab().focus, dir) {
            self.set_focus(next);
        }
        self.relayout()
    }

    /// Focuses `next`. Leaving a pane ends COPY (its viewport goes back to the
    /// bottom) and RESIZE.
    fn set_focus(&mut self, next: PaneId) {
        self.set_focus_in(self.active, next);
    }

    /// Focuses `next` in tab `t`. Only a change in the active tab touches the
    /// input mode.
    fn set_focus_in(&mut self, t: usize, next: PaneId) {
        let left = self.tabs[t].focus;
        if next == left {
            return;
        }
        // The last shell the user was in is where a chat types its commands.
        for pane in [left, next] {
            if self.is_shell(pane) {
                self.tabs[t].last_shell = Some(pane);
            }
        }
        if let Some(pty) = self.panes.get_mut(&left).and_then(PaneState::pty_mut) {
            pty.emu.set_scrollback(0);
        }
        if t == self.active && matches!(self.input, InputMode::Copy(_) | InputMode::Resize) {
            self.input = InputMode::Terminal;
        }
        self.tabs[t].focus = next;
        self.rearm_github_dialog(next);
        self.debug_assert_copy_on_shell();
    }

    /// Applies one event of a chat turn. Events for a pane that is gone, is a
    /// shell, or belongs to another turn change nothing and draw nothing.
    fn on_chat(&mut self, id: PaneId, turn: u64, event: StreamEvent) -> Vec<Effect> {
        let now = self.now();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // A compaction run is not a turn: the pane stays idle meanwhile.
        if chat.is_compaction_turn(turn) {
            let mut effects = self.on_compaction(id, event);
            // The run's own usage is a row of its own.
            effects.extend(self.store_effects(id));
            return effects;
        }
        // The idle digest is a side run too: its usage is a row of its own.
        if chat.is_digest_turn(turn) {
            let mut effects = self.on_digest(id, event);
            effects.extend(self.store_effects(id));
            return effects;
        }
        let live = turn == chat.turn() && chat.phase() != Phase::Idle;
        // Only a final `Done` is a clean end; an error or the answer cap
        // (a delta that ends the turn) count as `Error`.
        let how = match event {
            StreamEvent::Done(_) => Ended::Done,
            _ => Ended::Error,
        };
        let tool = ToolEvent::of(&event);
        // `gh` was started: the conversation is blocked for good, also when
        // the event comes late. Before `apply`, which drops a stale turn.
        if matches!(event, StreamEvent::GithubStarted) {
            chat.note_github_read();
        }
        // A llama-server that fails may be gone or restarted with another
        // window: detect again, so the next turn is sized by what it says now.
        let llamacpp_failed = live
            && chat.stream_engine() == "llamacpp"
            && matches!(
                event,
                StreamEvent::Error(crate::core::ai::chat::engine::ChatError::Failed(_))
            );
        // The usage line follows the settings at the moment the turn ends.
        chat.set_usage_config(self.ai.usage().clone());
        let failure = turn_failure(&event);
        let turn_failed = failure.is_some();
        // D6: what may suggest `/feedback` (a failed turn, a tool `Error`).
        let failed = turn_failed
            || matches!(
                tool,
                Some(ToolEvent::Over(
                    _,
                    crate::core::ai::chat::engine::ToolStatus::Error,
                    _
                ))
            );
        // A tool step of the live turn goes to the run's trail (#771).
        let step = (live
            && matches!(
                event,
                StreamEvent::ToolCall { .. } | StreamEvent::ToolResult { .. }
            ))
        .then(|| event.clone());
        // `git_init` made a repository: the next send looks at the folder.
        if live && matches!(&tool, Some(ToolEvent::Over(_, _, summary)) if summary == GIT_INIT_DONE)
        {
            chat.repo_created();
        }
        let follow = chat.apply_at(turn, event, now);
        let finished = live && chat.phase() == Phase::Idle;
        if finished {
            chat.set_turn_failure(failure);
            chat.set_turn_clean(how == Ended::Done);
        }
        let no_run = chat.orch_run().is_none();
        if finished {
            self.reply_ended(id, how == Ended::Done);
        }
        // A failed turn lists the steps of its run, or the ones it holds when
        // none is named; before a start that failed drops them (#771).
        if finished && turn_failed {
            let lines = self.report_failed_turn(id);
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                lines.into_iter().for_each(|l| chat.push_system_line(l));
            }
        }
        // A start that failed leaves no run to give its goal to.
        if finished && how == Ended::Error && no_run {
            self.forget_goal(id);
        } else if finished && no_run {
            // A turn that ended with no run never gave a resumed one a worker;
            // one that ended normally left the coordinator waiting for the
            // user, whose reply can still relaunch it.
            if how == Ended::Done {
                self.resume_awaits_reply(id);
            } else {
                self.resume_not_started(id);
            }
        }
        self.dirty |= live;
        // A finished answer is saved (its status says how it ended).
        let mut effects = self.store_effects(id);
        if let Some(step) = step {
            effects.extend(self.keep_step(id, turn, &step));
        }
        if follow == Follow::CancelEngine {
            // The state ended the turn itself (answer cap): stop the engine.
            effects.extend(self.cancel_chat(id));
        }
        effects.extend(self.on_tool_event(id, turn, (live, finished), tool));
        if live && failed {
            self.suggest_feedback(id, turn);
        }
        if finished {
            effects.extend(self.open_issue_draft(id, turn));
        }
        if finished && how == Ended::Done {
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.note_clean_end();
            }
            effects.extend(self.start_compaction(id));
            effects.extend(self.start_digest(id));
        }
        if llamacpp_failed {
            effects.extend(self.request_detection());
        }
        // A continuation that came before this turn's end starts now (S4),
        // unless the user queued a message: that goes instead.
        if finished {
            effects.extend(self.send_queued_or_continue(id));
            effects.extend(self.offer_follow(id));
        }
        // A note the turn took, or a queue the turn end sent, changed the
        // queue the running turn may take.
        effects.extend(self.queue_notes(id));
        if finished {
            self.flush_undelegated(id, how == Ended::Done);
        }
        if finished {
            self.turn_ended(id);
        }
        // A turn ends once: later events of it are dropped above, so a pane
        // rings at most once per answer.
        let focus = self.tab().focus;
        let mode = self.ai.notify();
        if finished && should_notify(focus, self.window_focused, id, how, mode) {
            effects.push(match mode {
                NotifyMode::Bell => Effect::Bell,
                // The runtime knows whether a desktop notification can be
                // sent; the body is fixed text, never the answer.
                _ => Effect::Notify {
                    mode,
                    body: body(id, how),
                    sound: plays_sound(mode, self.ai.notify_sound()),
                    bell: true,
                },
            });
        }
        effects
    }

    /// Drops pane `id` of whichever tab holds it and gives its space to its
    /// sibling. If it had its tab's focus, the pane now covering its old
    /// top-left cell takes it. The last pane of a tab closes the tab; the last
    /// pane of the last tab quits. Any removal cancels a pending confirmation.
    fn remove_pane(&mut self, id: PaneId) -> Vec<Effect> {
        let Some(t) = self
            .tabs
            .iter()
            .position(|tab| tab.tree.leaves().contains(&id))
        else {
            return Vec::new();
        };
        let body = self.screen.body;
        let tiling = tile(&self.tabs[t].tree, body);
        let Some(&(_, old)) = tiling.panes.iter().find(|(pane, _)| *pane == id) else {
            return Vec::new();
        };
        let removal = self.tabs[t].tree.remove(id);
        // A pane the tree did not hold is not closing: nothing is cancelled.
        if !matches!(removal, Removal::NotFound) {
            self.end_closing(&[id]);
        }
        let effects = match removal {
            Removal::NotFound => return Vec::new(),
            Removal::WasLast if self.tabs.len() == 1 => return self.quit_effects(),
            Removal::WasLast => self.drop_tab(t),
            Removal::Removed => {
                let mut ends = self.end_effects(&[id]);
                ends.extend(self.close_run_effects(&[id]));
                ends.extend(self.deny_closing_runs(&[id]));
                // The output the pane's last command left is not sent.
                self.drop_held_of_pane(self.pane_number(id));
                self.panes.remove(&id);
                self.drop_pane_stores(id);
                ends.extend(self.keep_pane_closed(id));
                self.drop_parked_send(id);
                self.drop_note_choices(id);
                self.drop_folder_state(id);
                self.drop_chat_slots(id);
                self.tabs[t].zoom = false;
                if id == self.tabs[t].focus {
                    let tiling = tile(&self.tabs[t].tree, body);
                    let next =
                        pane_at(&tiling, old.x, old.y).unwrap_or(self.tabs[t].tree.leaves()[0]);
                    self.set_focus_in(t, next);
                }
                ends.extend(self.relayout());
                ends
            }
        };
        self.dirty = true;
        if matches!(self.input, InputMode::Confirm(_)) {
            self.input = InputMode::Terminal;
        }
        effects
    }

    /// What each pane's PTY size should be, from the current layout.
    fn layout_sizes(&self) -> HashMap<PaneId, PaneSize> {
        self.tab()
            .tiling(self.screen.body)
            .panes
            .into_iter()
            .map(|(id, rect)| (id, body_size(rect)))
            .collect()
    }

    /// Brings every pane to its layout size, telling only the panes that
    /// changed. Panes new to the layout keep the size they were created with.
    fn relayout(&mut self) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut rewrapped = Vec::new();
        let beside = self.drawn_chat();
        for tab in &self.tabs {
            for (id, rect) in tab.tiling(self.screen.body).panes {
                let rect = beside.filter(|b| b.0 == id).map_or(rect, |b| b.1);
                let size = body_size(rect);
                let Some(state) = self.panes.get_mut(&id) else {
                    continue;
                };
                if state.size != size {
                    let old = state.size;
                    state.size = size;
                    if let Some(pty) = state.pty_mut() {
                        pty.emu.resize(size);
                        effects.push(Effect::ResizePty(id, size));
                    }
                    if state.chat_state().is_some() {
                        rewrapped.push((id, old.cols));
                    }
                }
            }
        }
        for (id, old_cols) in rewrapped {
            // A scrolled view stays on the same content, at the height that
            // is really drawn (composer and guidance taken off).
            let rows = self.chat_viewport(id);
            let cols = self.panes.get(&id).map_or(0, |state| state.size.cols);
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.rewrap(usize::from(old_cols), usize::from(cols), rows);
            }
            self.refit_review(id);
        }
        self.sync_copy();
        self.sync_chat_copy();
        effects
    }

    /// RESIZE is sticky: `h/j/k/l` move the focused pane's border by one cell,
    /// Esc leaves, and every other key (Ctrl+Space included) is swallowed.
    fn on_resize_key(&mut self, key: &KeyEvent) -> Vec<Effect> {
        if key.code == KeyCode::Esc {
            self.input = InputMode::Terminal;
            return Vec::new();
        }
        let dir = match (key.code, key.modifiers) {
            (KeyCode::Char('h'), KeyModifiers::NONE) => Direction::Left,
            (KeyCode::Char('j'), KeyModifiers::NONE) => Direction::Down,
            (KeyCode::Char('k'), KeyModifiers::NONE) => Direction::Up,
            (KeyCode::Char('l'), KeyModifiers::NONE) => Direction::Right,
            _ => return Vec::new(),
        };
        let (body, focus) = (self.screen.body, self.tab().focus);
        if self.tab_mut().tree.resize_step(body, focus, dir) {
            return self.relayout();
        }
        Vec::new()
    }

    fn on_confirm_key(&mut self, confirm: Confirm, key: &KeyEvent) -> Vec<Effect> {
        self.input = InputMode::Terminal;
        if key.code != KeyCode::Char('y') || key.modifiers != KeyModifiers::NONE {
            return Vec::new();
        }
        match confirm {
            Confirm::Quit => self.quit_effects(),
            Confirm::CloseTab | Confirm::CloseTabWaited => self.close_tab(),
            Confirm::ClosePane | Confirm::ClosePaneWaited => {
                let id = self.tab().focus;
                let stop = self.stop_effect(id);
                let mut effects = self.remove_pane(id);
                effects.extend(stop);
                effects
            }
        }
    }

    /// Closes the active tab with all its panes; the only tab quits instead.
    fn close_tab(&mut self) -> Vec<Effect> {
        if self.tabs.len() == 1 {
            return self.quit_effects();
        }
        let stops: Vec<_> = (self.tab().tree.leaves().into_iter())
            .flat_map(|id| self.stop_effect(id))
            .collect();
        let mut effects = self.drop_tab(self.active);
        effects.extend(stops);
        effects
    }

    /// What ends the work behind pane `id` when it closes: a shell's child is
    /// terminated, a chat's turn is cancelled. A chat has no child, so it
    /// never gets `ClosePane`.
    fn stop_effect(&self, id: PaneId) -> Vec<Effect> {
        if self.is_shell(id) {
            return vec![Effect::ClosePane(id)];
        }
        let session = (self.panes.get(&id))
            .and_then(PaneState::chat_state)
            .is_some_and(ChatState::tool_session);
        // A cancel keeps a batch as an orphan; a close discards it.
        let mut effects = Self::stop_chat(id, session);
        effects.push(Effect::BatchClose(id));
        effects.push(Effect::DropGuard(id));
        effects
    }

    fn on_copy_key(&mut self, mut state: CopyState, key: &KeyEvent, repeat: bool) -> Vec<Effect> {
        match state.on_key(key, repeat) {
            CopyCommand::Move(motion) => {
                let geo = self.copy_geometry();
                let pane = self.copy_pane_mut();
                let line_end = match motion {
                    CopyMotion::LineEnd => pane.line_end(state.cursor.line),
                    _ => 0,
                };
                state.apply_motion(motion, geo, line_end);
                pane.set_scrollback(state.offset);
                self.input = InputMode::Copy(state);
            }
            CopyCommand::Exit => {
                self.copy_pane_mut().set_scrollback(0);
                self.input = InputMode::Terminal;
                self.hold_exit(key);
            }
            CopyCommand::Yank => {
                let effects = self.yank(state);
                if self.input == InputMode::Terminal {
                    self.hold_exit(key);
                }
                return effects;
            }
            CopyCommand::Ignore => self.input = InputMode::Copy(state),
        }
        Vec::new()
    }

    fn hold_exit(&mut self, key: &KeyEvent) {
        self.held_exit = Some(key.code);
    }

    /// `y`: reads the selection, hands it to the host as OSC 52 and leaves
    /// COPY. A selection over the cap, or one with no text, sends nothing and keeps
    /// COPY open.
    fn yank(&mut self, state: CopyState) -> Vec<Effect> {
        let cols = self.copy_geometry().cols;
        let Some(span) = state.span(cols) else {
            self.input = InputMode::Copy(state);
            return Vec::new();
        };
        let text = join(&self.copy_pane_mut().read_lines(span));
        if text.is_empty() {
            // An empty OSC 52 would clobber the clipboard.
            self.notice = Some("Nothing to copy".to_string());
            self.input = InputMode::Copy(state);
            return Vec::new();
        }
        let effects = self.copy_to_clipboard(&text);
        if effects.is_empty() {
            self.input = InputMode::Copy(state);
        } else {
            self.copy_pane_mut().set_scrollback(0);
            self.input = InputMode::Terminal;
        }
        effects
    }

    fn on_paste(&mut self, text: &str) -> Vec<Effect> {
        // A paste is not part of a held key: the debounce is over.
        self.held_exit = None;
        self.hold.end();
        if self.input == InputMode::Terminal && self.focused_is_chat() {
            self.chat_paste(text);
            return Vec::new();
        }
        match self.input {
            InputMode::Terminal => {
                if self.say_ended() {
                    return Vec::new();
                }
                let Some(pty) = self.focused_pty() else {
                    return Vec::new();
                };
                let modes = pty.emu.modes();
                let bytes = encode_paste(text, modes);
                // Inside a bracketed paste a newline executes nothing; without
                // it, a newline becomes `\r` and runs the line.
                if !modes.bracketed_paste
                    && text.contains(['\r', '\n'])
                    && let Some(pty) = self.focused_state_mut().pty_mut()
                {
                    pty.line_pending = None;
                }
                self.mark_dirty(self.tab().focus);
                // Outside a bracketed paste a newline runs the line.
                let enter = !modes.bracketed_paste && text.contains(['\r', '\n']);
                self.note_key(self.tab().focus, enter, false);
                self.return_to_live();
                vec![Effect::WritePty(self.tab().focus, bytes)]
            }
            InputMode::Menu => {
                // Only the custom field takes a paste; nothing reaches a PTY.
                if let Some(menu) = self.menu.as_mut() {
                    menu.on_paste(text);
                    self.dirty = true;
                }
                Vec::new()
            }
            InputMode::Tasks => self.on_board_paste(text),
            _ => Vec::new(),
        }
    }

    fn on_resize(&mut self, cols: u16, rows: u16) -> Vec<Effect> {
        self.term = (cols, rows);
        // An open menu wraps its text to this width now, not at the next key.
        if let Some(menu) = self.menu.as_mut() {
            menu.set_term(cols, rows);
        }
        self.refresh_screen();
        let effects = self.relayout();
        self.dirty = true;
        effects
    }

    /// Revalidates COPY against its pane after output or a relayout. The pane
    /// is the source of truth for the offset (the emulator pins the viewport
    /// and clamps it at the history cap). A new line generation (screen flip,
    /// resize) makes line numbers incomparable, so COPY starts over as when
    /// entered: no selection, cursor on the live cursor, viewport at the
    /// bottom. The cursor and the anchor are clamped into the retained lines;
    /// an evicted anchor becomes `(first_line, 0)`, shrinking the selection.
    /// The anchor needs no upper clamp: `first_line + history` never shrinks
    /// and the row count only changes with a generation bump.
    fn sync_copy(&mut self) {
        let InputMode::Copy(mut state) = self.input else {
            return;
        };
        let geo = self.copy_geometry();
        if state.generation != self.copy_pane().line_generation() {
            // Line numbers are incomparable now: start over like entering COPY.
            self.copy_pane_mut().set_scrollback(0);
            state = self.enter_copy();
        }
        let pane = self.copy_pane();
        state.offset = pane.scrollback_offset();
        let last_line = geo.first_line + geo.history + usize::from(geo.rows.max(1)) - 1;
        let last_col = geo.cols.saturating_sub(1);
        state.cursor.line = state.cursor.line.clamp(geo.first_line, last_line);
        state.cursor.col = state.cursor.col.min(last_col);
        if let Some(selection) = &mut state.selection {
            let anchor = &mut selection.anchor;
            if anchor.line < geo.first_line {
                *anchor = Point {
                    line: geo.first_line,
                    col: 0,
                };
            }
            anchor.col = anchor.col.min(last_col);
        }
        self.input = InputMode::Copy(state);
    }

    fn on_cwd(&mut self, id: PaneId, cwd: PathBuf) -> Vec<Effect> {
        if let Some(state) = self.panes.get_mut(&id) {
            let before = state.effective_cwd().map(Path::to_path_buf);
            if let Some(pty) = state.pty_mut() {
                pty.proc_cwd = Some(cwd);
            }
            if state.effective_cwd() != before.as_deref() {
                self.mark_cwd_dirty(id);
            }
        }
        Vec::new()
    }

    /// Redraws when a pane's effective cwd changed and it is on screen: the
    /// statusline shows the focused pane's, and the tab bar every tab's.
    fn mark_cwd_dirty(&mut self, id: PaneId) {
        let labelled = self.tabs.len() > 1 && self.tabs.iter().any(|tab| tab.focus == id);
        self.dirty |= labelled || id == self.tab().focus;
    }

    fn on_pty(&mut self, id: PaneId, event: PtyEvent) -> Vec<Effect> {
        let mut effects = self.term_event(id, &event);
        effects.extend(self.pty_event(id, event));
        effects
    }

    fn pty_event(&mut self, id: PaneId, event: PtyEvent) -> Vec<Effect> {
        match event {
            // What the dying process still prints must not land under the mark.
            PtyEvent::Output(_) if self.panes.get(&id).is_some_and(PaneState::is_ended) => {
                Vec::new()
            }
            PtyEvent::Output(bytes) => {
                // Panes of hidden tabs are not on screen: feed them, don't redraw.
                self.dirty |= self.tab().tree.leaves().contains(&id);
                let now = (self.clock)();
                let mut cwd_changed = false;
                let reply = self
                    .panes
                    .get_mut(&id)
                    .map(|state| {
                        let before = state.effective_cwd().map(Path::to_path_buf);
                        let reply = state
                            .pty_mut()
                            .map(|pty| {
                                if let Some(slot) = pty.run.as_mut() {
                                    slot.output(now);
                                }
                                let reply = pty.emu.feed(&bytes);
                                pty.pasted |= pty.emu.modes().bracketed_paste;
                                reply
                            })
                            .unwrap_or_default();
                        cwd_changed = state.effective_cwd() != before.as_deref();
                        reply
                    })
                    .unwrap_or_default();
                if cwd_changed {
                    self.mark_cwd_dirty(id);
                }
                if id == self.tab().focus {
                    self.sync_copy();
                }
                if reply.is_empty() {
                    Vec::new()
                } else {
                    vec![Effect::WritePty(id, reply)]
                }
            }
            PtyEvent::Status(code) => {
                if let Some(ended::Ran::Agent { status, .. }) = (self.panes.get_mut(&id))
                    .and_then(PaneState::pty_mut)
                    .filter(|pty| pty.ended.is_none())
                    .and_then(|pty| pty.agent.as_mut())
                {
                    *status = Some(code);
                }
                self.update_ended(id, UpdateEnded::Code(code));
                Vec::new()
            }
            PtyEvent::Signal(name) => {
                if let Some(ended::Ran::Agent { signal, .. }) = (self.panes.get_mut(&id))
                    .and_then(PaneState::pty_mut)
                    .and_then(|pty| pty.agent.as_mut())
                {
                    *signal = Some(name);
                }
                Vec::new()
            }
            PtyEvent::Exited => self.on_pty_exited(id),
        }
    }
}

/// PTY size for a layout rect. Rects may be empty in a tiny terminal, but a
/// PTY is never smaller than 1x1.
fn body_size(rect: Rect) -> PaneSize {
    PaneSize {
        rows: rect.height.max(1),
        cols: rect.width.max(1),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AppMode {
    #[default]
    Normal,
    AiChat,
    Metrics,
    Settings,
}

impl AppMode {
    pub const ALL: [AppMode; 4] = [Self::Normal, Self::AiChat, Self::Metrics, Self::Settings];

    /// Returns the next mode, wrapping from the last back to the first.
    pub fn next(self) -> Self {
        match self {
            Self::Normal => Self::AiChat,
            Self::AiChat => Self::Metrics,
            Self::Metrics => Self::Settings,
            Self::Settings => Self::Normal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "NORMAL",
            Self::AiChat => "AI CHAT",
            Self::Metrics => "METRICS",
            Self::Settings => "SETTINGS",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_cycles_through_all_modes_and_wraps() {
        assert_eq!(AppMode::Normal.next(), AppMode::AiChat);
        assert_eq!(AppMode::AiChat.next(), AppMode::Metrics);
        assert_eq!(AppMode::Metrics.next(), AppMode::Settings);
        assert_eq!(AppMode::Settings.next(), AppMode::Normal);
    }

    #[test]
    fn labels_are_uppercase_names() {
        let labels: Vec<_> = AppMode::ALL.iter().map(|m| m.label()).collect();
        assert_eq!(labels, ["NORMAL", "AI CHAT", "METRICS", "SETTINGS"]);
    }

    #[test]
    fn default_is_normal() {
        assert_eq!(AppMode::default(), AppMode::Normal);
    }
}

#[cfg(test)]
mod app_tests {
    use super::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

    use crate::core::{
        clipboard::osc52_only,
        copy::{CopyState, Point, SelectionKind},
        menu::Row,
        pane::{CursorKind, CursorShape, PaneSize},
        pty::PtyEvent,
    };

    /// A test app reads the mock clock (`at`, `let_go`), so a key pressed
    /// twice is a hold unless the test lets time pass between the presses.
    fn app() -> App {
        timed(App::new(80, 25))
    }

    fn key(c: char) -> AppEvent {
        AppEvent::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn ctrl_space() -> AppEvent {
        AppEvent::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL))
    }

    fn esc() -> AppEvent {
        AppEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    }

    /// Every spelling of a prefix key: Ctrl+Space, Ctrl+] and Ctrl+5.
    fn prefix_keys() -> [AppEvent; 3] {
        let [bracket, five] = alias_keys();
        [ctrl_space(), bracket, five]
    }

    /// Ctrl+] as a terminal without enhancement flags reports it: 0x1D parses
    /// to Ctrl+5 (design D6), so a key test must cover both spellings.
    fn alias_keys() -> [AppEvent; 2] {
        [']', '5'].map(|c| AppEvent::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)))
    }

    /// Moves the open menu's cursor onto the row labelled `label` with the
    /// keys a user would press: `j` through the current tab, then `Tab`
    /// into the next one. Bounded: it panics with `no row {label}` instead
    /// of looping forever when the row does not exist.
    fn goto_row(a: &mut App, label: &str) {
        for _ in 0..=crate::core::menu::TAB_COUNT {
            for _ in 0..=32 {
                let on_label = a.menu().unwrap().rows(&a.config).iter().any(|row| {
                    matches!(
                        row,
                        crate::core::menu::Row::Item { label: l, selected: true, .. } if *l == label
                    )
                });
                if on_label {
                    return;
                }
                a.update(key('j'));
            }
            a.update(AppEvent::Key(KeyEvent::new(
                KeyCode::Tab,
                KeyModifiers::NONE,
            )));
        }
        panic!("no row {label}");
    }

    fn in_prefix() -> App {
        let mut a = app();
        a.update(ctrl_space());
        a
    }

    fn in_copy() -> App {
        let mut a = in_prefix();
        a.update(key('['));
        a
    }

    fn with_history(a: &mut App, lines: usize) {
        for i in 0..lines {
            a.update(AppEvent::Pty(
                PaneId::FIRST,
                PtyEvent::Output(format!("line{i}\r\n").into_bytes()),
            ));
        }
    }

    /// Presses `c` `n` times. From the bottom row of a 24-row pane, scrolling
    /// the viewport by `n` rows takes `23 + n` presses of `k`.
    fn press_n(a: &mut App, c: char, n: usize) {
        for _ in 0..n {
            a.update(key(c));
        }
    }

    fn ctrl_d() -> AppEvent {
        AppEvent::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL))
    }

    fn is_copy(a: &App) -> bool {
        matches!(a.input(), InputMode::Copy(_))
    }

    #[test]
    fn a_new_app_has_a_24_row_body_and_a_statusline_row() {
        let a = app();
        assert_eq!(
            a.screen(),
            ScreenLayout {
                tab_bar: None,
                body: Rect {
                    x: 0,
                    y: 0,
                    width: 80,
                    height: 24
                },
                status: Rect {
                    x: 0,
                    y: 24,
                    width: 80,
                    height: 1
                },
            }
        );
        assert_eq!(a.focused_size(), PaneSize { rows: 24, cols: 80 });
    }

    #[test]
    fn resize_moves_the_screen_layout() {
        let mut a = app();
        a.update(AppEvent::Resize {
            cols: 100,
            rows: 40,
        });
        let screen = a.screen();
        assert_eq!((screen.body.width, screen.body.height), (100, 39));
        assert_eq!((screen.status.y, screen.status.width), (39, 100));
    }

    #[test]
    fn a_tiny_terminal_keeps_a_1x1_body() {
        let a = App::new(0, 0);
        assert_eq!((a.screen().body.width, a.screen().body.height), (1, 1));
        assert_eq!(a.focused_size(), PaneSize { rows: 1, cols: 1 });
    }

    #[test]
    fn the_initial_spawn_describes_the_shell_in_the_focused_pane() {
        let a = app().with_env(Some("/bin/zsh"), None, "/work".into());
        let (id, spec) = a.initial_spawn();
        assert_eq!(id, a.focused());
        assert_eq!(spec.program, PathBuf::from("/bin/zsh"));
        assert_eq!(spec.cwd, PathBuf::from("/work"));
        assert_eq!(spec.size, PaneSize { rows: 24, cols: 80 });
    }

    #[test]
    fn the_initial_spawn_falls_back_to_sh_in_the_root() {
        let (_, spec) = app().initial_spawn();
        assert_eq!(spec.program, PathBuf::from("/bin/sh"));
        assert_eq!(spec.cwd, PathBuf::from("/"));
    }

    // Memory replies come from a worker the app never waits on, so a reply
    // can be stale: the pane it was for may be gone by then.
    #[test]
    fn a_memory_reply_for_a_pane_that_is_gone_is_dropped() {
        use crate::core::ai::memory::{
            port::{MemReply, Reason},
            reply::ProjectError,
        };
        let mut a = app();
        a.take_dirty();
        let gone = PaneId::for_test(99);
        let replies = [
            MemReply::Project {
                pane: gone,
                epoch: 0,
                result: Err(ProjectError::NotGit),
            },
            MemReply::Context {
                pane: gone,
                epoch: 0,
                block: None,
            },
            MemReply::Unavailable {
                epoch: None,
                pane: Some(gone),
                reason: Reason::Busy,
            },
        ];
        for reply in replies {
            assert_eq!(a.update(AppEvent::Memory(reply)), vec![]);
            assert!(!a.take_dirty(), "a stale reply changes nothing");
        }
    }

    #[test]
    fn a_global_memory_reply_asks_for_nothing() {
        use crate::core::ai::memory::{health::Health, port::MemReply};
        let mut a = app();
        let reply = MemReply::Health {
            state: Health::Down,
            offer: true,
        };
        assert_eq!(a.update(AppEvent::Memory(reply)), vec![]);
    }

    #[test]
    fn take_dirty_reports_once_until_something_changes() {
        let mut a = app();
        assert!(a.take_dirty(), "a new app needs a first draw");
        assert!(!a.take_dirty());
        a.update(key('l'));
        assert!(a.take_dirty());
        assert!(!a.take_dirty());
    }

    #[test]
    fn effects_name_the_focused_pane() {
        let mut a = app();
        let id = a.focused();
        assert_eq!(
            a.update(key('l')),
            vec![Effect::WritePty(id, b"l".to_vec())]
        );
    }

    #[test]
    fn initial_mode_is_terminal() {
        assert_eq!(app().input(), InputMode::Terminal);
    }

    #[test]
    fn terminal_passes_keys_to_the_pty() {
        let mut a = app();
        assert_eq!(
            a.update(key('l')),
            vec![Effect::WritePty(PaneId::FIRST, b"l".to_vec())]
        );
        assert_eq!(a.input(), InputMode::Terminal);
        let enter = AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(
            a.update(enter),
            vec![Effect::WritePty(PaneId::FIRST, b"\r".to_vec())]
        );
    }

    #[test]
    fn unencodable_keys_write_nothing() {
        let mut a = app();
        let f20 = AppEvent::Key(KeyEvent::new(KeyCode::F(20), KeyModifiers::NONE));
        assert_eq!(a.update(f20), vec![]);
    }

    #[test]
    fn terminal_encodes_with_the_pane_modes() {
        let mut a = app();
        let up = AppEvent::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(
            a.update(up.clone()),
            vec![Effect::WritePty(PaneId::FIRST, b"\x1b[A".to_vec())]
        );
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[?1h".to_vec()),
        ));
        assert_eq!(
            a.update(up),
            vec![Effect::WritePty(PaneId::FIRST, b"\x1bOA".to_vec())]
        );
    }

    #[test]
    fn prefix_key_enters_prefix_without_writing() {
        let mut a = app();
        assert_eq!(a.update(ctrl_space()), vec![]);
        assert_eq!(a.input(), InputMode::Prefix);
    }

    #[test]
    fn prefix_twice_sends_a_literal_nul() {
        let mut a = in_prefix();
        assert_eq!(
            a.update(ctrl_space()),
            vec![Effect::WritePty(PaneId::FIRST, vec![0x00])]
        );
        assert_eq!(a.input(), InputMode::Terminal);
    }

    #[test]
    fn alias_enters_prefix_without_writing_in_both_spellings() {
        for ev in alias_keys() {
            let mut a = app();
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Prefix, "{ev:?}");
        }
    }

    #[test]
    fn alias_twice_sends_its_own_byte_and_the_keys_mix_by_second_byte() {
        let keys = prefix_keys();
        for first in &keys {
            for second in &keys {
                let mut a = app();
                a.update(first.clone());
                let byte = if *second == ctrl_space() { 0x00 } else { 0x1D };
                assert_eq!(
                    a.update(second.clone()),
                    vec![Effect::WritePty(PaneId::FIRST, vec![byte])],
                    "{first:?} then {second:?}"
                );
                assert_eq!(a.input(), InputMode::Terminal);
            }
        }
    }

    #[test]
    fn alias_drives_the_whole_tree() {
        for ev in alias_keys() {
            let mut a = app();
            a.update(ev.clone());
            a.update(key('w'));
            a.update(key('v'));
            assert_eq!(a.tab_panes(), 2, "{ev:?}");
        }
    }

    #[test]
    fn alias_cancels_inside_a_group() {
        for ev in alias_keys() {
            let mut a = in_group('w');
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
        }
    }

    #[test]
    fn prefix_cancel_and_unmapped_keys_are_swallowed() {
        for ev in [esc(), key('z')] {
            let mut a = in_prefix();
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
        }
    }

    #[test]
    fn prefix_q_asks_for_confirmation() {
        let mut a = in_prefix();
        assert_eq!(a.update(key('q')), vec![Effect::ListRunning]);
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
    }

    fn group_label(a: &App) -> &'static str {
        match a.input() {
            InputMode::Group(group) => group.label,
            other => panic!("expected a group, got {other:?}"),
        }
    }

    fn in_group(c: char) -> App {
        let mut a = in_prefix();
        a.update(key(c));
        a
    }

    #[test]
    fn group_keys_open_their_group_without_effects() {
        for (c, label) in [('w', "WINDOW"), ('t', "TAB"), ('g', "GO"), ('b', "BUFFER")] {
            let mut a = in_prefix();
            assert_eq!(a.update(key(c)), vec![], "{c}");
            assert_eq!(group_label(&a), label, "{c}");
        }
    }

    #[test]
    fn a_binding_in_a_group_returns_to_terminal_with_no_effect_yet() {
        for (g, c) in [('w', 'z'), ('g', 'b'), ('b', '3')] {
            let mut a = in_group(g);
            assert_eq!(a.update(key(c)), vec![], "{g} {c}");
            assert_eq!(a.input(), InputMode::Terminal, "{g} {c}");
        }
    }

    #[test]
    fn group_esc_unmapped_and_prefix_key_cancel_and_are_swallowed() {
        for ev in [esc(), key('x'), ctrl_space()] {
            let mut a = in_group('w');
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
        }
    }

    #[test]
    fn question_mark_returns_to_terminal_with_no_effect() {
        let mut a = in_prefix();
        assert_eq!(a.update(key('?')), vec![]);
        assert_eq!(a.input(), InputMode::Terminal);
    }

    #[test]
    fn root_focus_keys_with_one_pane_are_no_ops() {
        for c in ['h', 'j', 'k', 'l'] {
            let mut a = in_prefix();
            assert_eq!(a.update(key(c)), vec![], "{c}");
            assert_eq!(a.input(), InputMode::Terminal, "{c}");
        }
    }

    #[test]
    fn repeat_is_ignored_in_group_and_keeps_the_group_pending() {
        let mut a = in_group('w');
        assert_eq!(a.update(repeat('v')), vec![]);
        assert_eq!(group_label(&a), "WINDOW");
        let held = kinded(
            KeyCode::Char(' '),
            KeyModifiers::CONTROL,
            KeyEventKind::Repeat,
        );
        assert_eq!(a.update(held), vec![]);
        assert_eq!(group_label(&a), "WINDOW");
    }

    #[test]
    fn release_is_ignored_in_group() {
        let mut a = in_group('w');
        let up = kinded(
            KeyCode::Char('v'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        assert_eq!(a.update(up), vec![]);
        assert_eq!(group_label(&a), "WINDOW");
    }

    #[test]
    fn input_mode_labels_cover_group_resize_and_confirm() {
        assert_eq!(in_group('t').input().label(), "TAB");
        assert_eq!(InputMode::Resize.label(), "RESIZE");
        assert_eq!(InputMode::Links.label(), "LINKS");
        assert_eq!(InputMode::Confirm(Confirm::Quit).label(), "Quit? (y/n)");
    }

    // Deliberate (design ADR 12, spec "SHIFT MUST be ignored for character
    // keys"): terminals report a char with or without SHIFT.
    #[test]
    fn shift_is_ignored_for_character_keys_in_the_prefix_flow() {
        let mut a = app();
        let ctrl_shift_space = KeyModifiers::CONTROL | KeyModifiers::SHIFT;
        a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Char(' '),
            ctrl_shift_space,
        )));
        assert_eq!(a.input(), InputMode::Prefix);

        let shift_q = AppEvent::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::SHIFT));
        assert_eq!(a.update(shift_q), vec![Effect::ListRunning]);
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
    }

    #[test]
    fn confirm_quit_y_quits() {
        let mut a = in_prefix();
        a.update(key('q'));
        assert_eq!(a.update(key('y')), vec![Effect::Quit]);
    }

    /// Room for any quit prompt label.
    const WIDE: usize = 200;

    fn names(list: &[&str]) -> AppEvent {
        AppEvent::StillRunning(list.iter().map(|n| (*n).to_owned()).collect())
    }

    // Spec S7: the quit prompt asks the runtime what still runs in the panes.
    #[test]
    fn asking_to_quit_asks_what_still_runs() {
        let mut a = in_prefix();
        assert_eq!(a.update(key('q')), vec![Effect::ListRunning]);
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
        // Nothing listed yet, or nothing runs: the plain prompt.
        assert_eq!(a.status_label(WIDE), None);
        a.update(names(&[]));
        assert_eq!(a.status_label(WIDE), None);
    }

    #[test]
    fn the_quit_prompt_names_what_still_runs() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(names(&["sleep 77", "npm run dev"]));
        assert_eq!(
            a.status_label(WIDE).as_deref(),
            Some("Quit? still running: sleep 77, npm run dev (y/n)")
        );
        assert_eq!(a.update(key('y')), vec![Effect::Quit]);
    }

    // Spec S13 (managed-llama-server-followups): "avisarle cuando vaya a
    // cerrar": the llama-server this lazarobox started, answering another
    // lazarobox, is named after the jobs, once, whatever the order.
    #[test]
    fn the_quit_prompt_names_a_shared_llama_server_that_is_answering() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(AppEvent::ServerAnswersOthers);
        a.update(names(&["sleep 77"]));
        a.update(AppEvent::ServerAnswersOthers);
        assert_eq!(
            a.status_label(WIDE).as_deref(),
            Some("Quit? still running: sleep 77, llama-server (shared) (y/n)")
        );
        assert_eq!(a.update(key('y')), vec![Effect::Quit]);
    }

    #[test]
    fn a_shared_llama_server_alone_is_named() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(names(&[]));
        a.update(AppEvent::ServerAnswersOthers);
        assert_eq!(
            a.status_label(WIDE).as_deref(),
            Some("Quit? still running: llama-server (shared) (y/n)")
        );
    }

    // Spec S13: an answer that comes after the prompt closed is dropped, and
    // the next prompt asks again.
    #[test]
    fn a_late_shared_server_answer_is_dropped() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(AppEvent::ServerAnswersOthers);
        a.update(key('n'));
        a.update(AppEvent::ServerAnswersOthers);
        a.update(ctrl_space());
        assert_eq!(a.update(key('q')), vec![Effect::ListRunning]);
        assert_eq!(a.status_label(WIDE), None);
    }

    #[test]
    fn the_quit_prompt_names_three_jobs_at_most_and_shortens_long_ones() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(names(&[
            "a",
            "python -m http.server --bind 127.0.0.1 8000",
            "c",
            "d",
            "e",
        ]));
        assert_eq!(
            a.status_label(WIDE).as_deref(),
            Some("Quit? still running: a, python -m http.server -…, c +2 more (y/n)")
        );
    }

    #[test]
    fn closing_the_last_pane_or_tab_asks_what_still_runs_too() {
        for group in ['w', 't'] {
            let mut a = launched(80, 25);
            a.update(ctrl_space());
            a.update(key(group));
            let close = if group == 'w' { 'q' } else { 'c' };
            assert_eq!(a.update(key(close)), vec![Effect::ListRunning], "{group}");
            assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
        }
    }

    #[test]
    fn a_narrow_quit_prompt_names_fewer_jobs_then_only_how_many() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(names(&["sleep 77", "npm run dev", "cargo watch"]));
        let label = |room| a.status_label(room);
        assert_eq!(
            label(60).as_deref(),
            Some("Quit? still running: sleep 77, npm run dev +1 more (y/n)")
        );
        assert_eq!(
            label(45).as_deref(),
            Some("Quit? still running: sleep 77 +2 more (y/n)")
        );
        assert_eq!(label(30).as_deref(), Some("Quit? 3 still running (y/n)"));
        assert_eq!(label(10), None);
    }

    #[test]
    fn a_list_that_comes_after_the_prompt_is_ignored() {
        let mut a = in_prefix();
        a.update(key('q'));
        a.update(key('n'));
        a.update(names(&["sleep 77"]));
        assert_eq!(a.status_label(WIDE), None);
        // A new prompt does not show the old list before its own arrives.
        a.update(ctrl_space());
        a.update(key('q'));
        assert_eq!(a.status_label(WIDE), None);
    }

    #[test]
    fn confirm_quit_declined_by_n_esc_or_other_keys() {
        for ev in [key('n'), esc(), key('x')] {
            let mut a = in_prefix();
            a.update(key('q'));
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
        }
    }

    #[test]
    fn confirm_quit_uppercase_y_declines() {
        let shift_y = AppEvent::Key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::SHIFT));
        let caps_y = AppEvent::Key(KeyEvent::new(KeyCode::Char('Y'), KeyModifiers::NONE));
        for ev in [shift_y, caps_y] {
            let mut a = in_prefix();
            a.update(key('q'));
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
        }
    }

    #[test]
    fn prefix_open_bracket_enters_copy_without_writing() {
        let mut a = in_prefix();
        assert_eq!(a.update(key('[')), vec![]);
        assert_eq!(a.input(), InputMode::Copy(CopyState::default()));
    }

    #[test]
    fn paste_goes_to_the_pty_only_in_terminal() {
        let mut a = app();
        assert_eq!(
            a.update(AppEvent::Paste("hi".into())),
            vec![Effect::WritePty(PaneId::FIRST, b"hi".to_vec())]
        );
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[?2004h".to_vec()),
        ));
        assert_eq!(
            a.update(AppEvent::Paste("hi".into())),
            vec![Effect::WritePty(
                PaneId::FIRST,
                b"\x1b[200~hi\x1b[201~".to_vec()
            )]
        );
        for mut a in [in_prefix(), in_copy()] {
            assert_eq!(a.update(AppEvent::Paste("hi".into())), vec![]);
        }
        let mut a = in_prefix();
        a.update(key('q'));
        assert_eq!(a.update(AppEvent::Paste("hi".into())), vec![]);
    }

    #[test]
    fn resize_emits_resize_pty_in_every_mode() {
        let mut confirm = in_prefix();
        confirm.update(key('q'));
        for mut a in [app(), in_prefix(), in_copy(), confirm] {
            let effects = a.update(AppEvent::Resize {
                cols: 100,
                rows: 40,
            });
            assert_eq!(
                effects,
                vec![Effect::ResizePty(
                    PaneId::FIRST,
                    PaneSize {
                        rows: 39,
                        cols: 100
                    }
                )]
            );
        }
    }

    #[test]
    fn resize_resizes_the_emulator_too() {
        let mut a = app();
        a.update(AppEvent::Resize {
            cols: 100,
            rows: 40,
        });
        assert!(a.focused_pane().cell(38, 99).is_some());
        assert!(a.focused_pane().cell(39, 0).is_none());
    }

    #[test]
    fn pane_size_reserves_the_statusline_row_with_a_1x1_minimum() {
        assert_eq!(
            pane_size(100, 40),
            PaneSize {
                rows: 39,
                cols: 100
            }
        );
        assert_eq!(pane_size(80, 2), PaneSize { rows: 1, cols: 80 });
        assert_eq!(pane_size(1, 1), PaneSize { rows: 1, cols: 1 });
        assert_eq!(pane_size(0, 0), PaneSize { rows: 1, cols: 1 });
    }

    #[test]
    fn pty_exit_quits() {
        let mut a = app();
        assert_eq!(
            a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited)),
            vec![Effect::Quit]
        );
    }

    #[test]
    fn pty_event_for_the_current_pane_is_handled() {
        let mut a = app();
        let id = a.focused();
        assert_eq!(
            a.update(AppEvent::Pty(id, PtyEvent::Output(b"x".to_vec()))),
            vec![]
        );
        assert_eq!(a.focused_pane().cell(0, 0).unwrap().text, "x");
    }

    #[test]
    fn pty_output_is_parsed_and_marks_dirty() {
        let mut a = app();
        a.take_dirty();
        assert_eq!(
            a.update(AppEvent::Pty(
                PaneId::FIRST,
                PtyEvent::Output(b"hi".to_vec())
            )),
            vec![]
        );
        assert_eq!(a.focused_pane().cell(0, 0).unwrap().text, "h");
        assert!(a.take_dirty());
    }

    #[test]
    fn pty_output_with_a_query_writes_the_reply_back() {
        let mut a = app();
        let effects = a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[5n".to_vec()),
        ));
        assert_eq!(
            effects,
            vec![Effect::WritePty(PaneId::FIRST, b"\x1b[0n".to_vec())]
        );
    }

    fn kinded(code: KeyCode, mods: KeyModifiers, kind: KeyEventKind) -> AppEvent {
        AppEvent::Key(KeyEvent::new_with_kind(code, mods, kind))
    }

    fn repeat(c: char) -> AppEvent {
        kinded(KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Repeat)
    }

    #[test]
    fn release_key_events_are_ignored_in_every_mode() {
        let release = |c| kinded(KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Release);
        let mut a = app();
        assert_eq!(a.update(release('l')), vec![]);
        let mut a = in_prefix();
        assert_eq!(a.update(release('[')), vec![]);
        assert_eq!(a.input(), InputMode::Prefix);
        let mut a = app();
        a.update(kinded(
            KeyCode::Char(' '),
            KeyModifiers::CONTROL,
            KeyEventKind::Release,
        ));
        assert_eq!(
            a.input(),
            InputMode::Terminal,
            "release must not enter PREFIX"
        );
    }

    #[test]
    fn repeat_in_terminal_writes_the_encoded_bytes() {
        let mut a = app();
        assert_eq!(
            a.update(repeat('l')),
            vec![Effect::WritePty(PaneId::FIRST, b"l".to_vec())]
        );
    }

    #[test]
    fn repeat_of_k_in_copy_moves_the_view() {
        let mut a = app();
        with_history(&mut a, 40);
        a.update(ctrl_space());
        a.update(key('['));
        for _ in 0..23 {
            a.update(repeat('k'));
        }
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        a.update(repeat('k'));
        assert_eq!(a.focused_pane().scrollback_offset(), 1);
        a.update(repeat('k'));
        assert_eq!(a.focused_pane().scrollback_offset(), 2);
    }

    #[test]
    fn repeat_in_prefix_does_nothing_and_stays_in_prefix() {
        let mut a = in_prefix();
        assert_eq!(a.update(repeat('[')), vec![]);
        assert_eq!(a.input(), InputMode::Prefix);
        let held = kinded(
            KeyCode::Char(' '),
            KeyModifiers::CONTROL,
            KeyEventKind::Repeat,
        );
        assert_eq!(a.update(held), vec![]);
        assert_eq!(a.input(), InputMode::Prefix);
    }

    #[test]
    fn held_prefix_key_enters_prefix_once_and_repeats_are_dropped() {
        let mut a = app();
        a.update(ctrl_space());
        let held = kinded(
            KeyCode::Char(' '),
            KeyModifiers::CONTROL,
            KeyEventKind::Repeat,
        );
        assert_eq!(a.update(held), vec![]);
        assert_eq!(a.input(), InputMode::Prefix);
    }

    #[test]
    fn repeat_of_y_in_confirm_quit_does_not_quit() {
        let mut a = in_prefix();
        a.update(key('q'));
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
        assert_eq!(a.update(repeat('y')), vec![]);
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
    }

    #[test]
    fn copy_swallows_keys() {
        for ev in [
            key('j'),
            key('x'),
            AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        ] {
            let mut a = in_copy();
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert!(is_copy(&a), "{ev:?}");
        }
    }

    #[test]
    fn copy_motions_scroll_the_pane() {
        let mut a = app();
        with_history(&mut a, 60);
        a.update(ctrl_space());
        a.update(key('['));
        let history = a.focused_pane().scrollback_len();
        assert!(history > 30);
        press_n(&mut a, 'k', 24);
        assert_eq!(a.focused_pane().scrollback_offset(), 1);
        a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Char('u'),
            KeyModifiers::CONTROL,
        )));
        assert_eq!(a.focused_pane().scrollback_offset(), 13, "half of 24 rows");
        a.update(key('g'));
        a.update(key('g'));
        assert_eq!(a.focused_pane().scrollback_offset(), history);
        a.update(key('G'));
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        a.update(key('j'));
        assert_eq!(
            a.focused_pane().scrollback_offset(),
            0,
            "clamped at the bottom"
        );
    }

    #[test]
    fn copy_exit_returns_to_terminal_at_the_bottom() {
        for ev in [key('q'), key('i'), esc()] {
            let mut a = in_copy();
            with_history(&mut a, 60);
            a.update(key('k'));
            a.update(key('k'));
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Terminal, "{ev:?}");
            assert_eq!(a.focused_pane().scrollback_offset(), 0, "{ev:?}");
        }
    }

    #[test]
    fn copy_on_the_alternate_screen_stays_at_zero() {
        let mut a = app();
        with_history(&mut a, 60);
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[?1049h".to_vec()),
        ));
        a.update(ctrl_space());
        a.update(key('['));
        assert!(is_copy(&a));
        for ev in [key('k'), key('j'), key('G')] {
            a.update(ev);
            assert_eq!(a.focused_pane().scrollback_offset(), 0);
        }
        a.update(key('g'));
        a.update(key('g'));
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
    }

    fn copy_state(a: &App) -> CopyState {
        match a.input() {
            InputMode::Copy(state) => state,
            other => panic!("not in COPY: {other:?}"),
        }
    }

    fn copy_offset(a: &App) -> usize {
        copy_state(a).offset
    }

    fn feed_focused(a: &mut App, bytes: &[u8]) {
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(bytes.to_vec()),
        ));
    }

    // copy-mode-scrollback: Cursor starts at the live cursor.
    #[test]
    fn entering_copy_puts_the_cursor_on_the_childs_cursor() {
        let mut a = app();
        feed_focused(&mut a, b"\r\n\r\n\r\n\r\n\r\nabc");
        a.update(ctrl_space());
        a.update(key('['));
        let state = copy_state(&a);
        assert_eq!(state.cursor, Point { line: 5, col: 3 });
        assert_eq!(state.offset, 0);
        assert_eq!(state.selection, None);
        assert_eq!(a.copy_cursor(), Some((5, 3)));
    }

    #[test]
    fn entering_copy_with_a_hidden_cursor_uses_the_bottom_row() {
        let mut a = app();
        feed_focused(&mut a, b"abc\x1b[?25l");
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(copy_state(&a).cursor, Point { line: 23, col: 0 });
        assert_eq!(a.copy_cursor(), Some((23, 0)));
    }

    fn copy_after(a: &mut App, bytes: &[u8]) {
        feed_focused(a, bytes);
        a.update(ctrl_space());
        a.update(key('['));
    }

    fn esc_kinded(kind: KeyEventKind) -> AppEvent {
        kinded(KeyCode::Esc, KeyModifiers::NONE, kind)
    }

    // copy-mode-scrollback: Horizontal motion, End of a blank row (app part).
    #[test]
    fn horizontal_keys_move_the_copy_cursor_and_dollar_uses_the_line_end() {
        let mut a = app();
        copy_after(&mut a, b"echo hi");
        assert_eq!(copy_state(&a).cursor, Point { line: 0, col: 7 });
        let mut cols = Vec::new();
        for c in ['0', '$', 'l', 'h'] {
            a.update(key(c));
            cols.push(copy_state(&a).cursor.col);
        }
        assert_eq!(cols, [0, 6, 7, 6]);
    }

    #[test]
    fn dollar_on_a_blank_row_goes_to_column_zero() {
        let mut a = app();
        copy_after(&mut a, b"echo hi\r\n");
        a.update(key('l'));
        assert_eq!(copy_state(&a).cursor, Point { line: 1, col: 1 });
        a.update(key('$'));
        assert_eq!(copy_state(&a).cursor, Point { line: 1, col: 0 });
    }

    // copy-mode-scrollback: Line motion, Cursor moves inside the viewport.
    #[test]
    fn vertical_keys_move_the_cursor_and_scroll_only_at_the_edge() {
        let mut a = app();
        let mut lines = Vec::new();
        for i in 0..40 {
            lines.extend_from_slice(format!("line{i}\r\n").as_bytes());
        }
        copy_after(&mut a, &lines);
        assert_eq!(a.focused_pane().scrollback_len(), 17);
        assert_eq!(copy_state(&a).cursor, Point { line: 40, col: 0 });
        a.update(key('k'));
        assert_eq!(copy_state(&a).cursor.line, 39);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        for _ in 0..22 {
            a.update(key('k'));
        }
        assert_eq!(copy_state(&a).cursor.line, 17);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        a.update(key('k'));
        assert_eq!(copy_state(&a).cursor.line, 16);
        assert_eq!(a.focused_pane().scrollback_offset(), 1);
        assert_eq!(copy_offset(&a), 1);
        a.update(key('j'));
        assert_eq!(copy_state(&a).cursor.line, 17);
        assert_eq!(a.focused_pane().scrollback_offset(), 1);
    }

    // copy-selection: Esc clears then exits, `q` drops the selection.
    #[test]
    fn esc_clears_the_selection_then_leaves_copy_and_q_drops_it() {
        let mut a = app();
        copy_after(&mut a, b"");
        a.update(key('v'));
        assert_eq!(
            copy_state(&a).selection.map(|s| s.anchor),
            Some(Point::default())
        );
        assert_eq!(a.update(esc()), vec![]);
        assert_eq!(copy_state(&a).selection, None);
        assert_eq!(a.update(esc()), vec![]);
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('V'));
        assert_eq!(a.update(key('q')), vec![]);
        assert_eq!(a.input(), InputMode::Terminal);
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(copy_state(&a).selection, None);
    }

    // modal-input: Repeat of selection keys / motions in COPY.
    #[test]
    fn repeat_of_one_shot_keys_changes_nothing_in_copy() {
        let mut a = app();
        copy_after(&mut a, b"abc");
        a.update(key('v'));
        let before = a.input();
        let held = [
            repeat('v'),
            repeat('V'),
            repeat('y'),
            repeat('q'),
            repeat('i'),
            esc_kinded(KeyEventKind::Repeat),
        ];
        for ev in held {
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), before, "{ev:?}");
        }
    }

    #[test]
    fn repeat_of_j_moves_the_copy_cursor_one_row() {
        let mut a = app();
        copy_after(&mut a, b"");
        assert_eq!(a.update(repeat('j')), vec![]);
        assert_eq!(copy_state(&a).cursor, Point { line: 1, col: 0 });
    }

    fn selection_of(a: &App) -> Option<(Point, SelectionKind)> {
        copy_state(a).selection.map(|s| (s.anchor, s.kind))
    }

    fn osc(text: &str) -> Vec<u8> {
        crate::core::copy::osc52(text).expect("fits")
    }

    /// 1000 rows: 999 of 74 `x` and a last one of `last` `x` (no newline).
    fn big_selection(a: &mut App, last: usize) {
        let mut data = String::new();
        for _ in 0..999 {
            data.push_str(&"x".repeat(74));
            data.push_str("\r\n");
        }
        data.push_str(&"x".repeat(last));
        feed_focused(a, data.as_bytes());
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('V'));
        a.update(key('g'));
        a.update(key('g'));
    }

    // copy-selection: Yank emits OSC 52, Character selection within a row.
    #[test]
    fn yank_emits_the_clipboard_sequence_and_leaves_copy() {
        let mut a = app();
        copy_after(&mut a, b"hello");
        a.update(key('0'));
        a.update(key('v'));
        press_n(&mut a, 'l', 4);
        assert_eq!(
            a.update(key('y')),
            vec![Effect::SetClipboard(b"\x1b]52;c;aGVsbG8=\x07".to_vec())]
        );
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
        assert_eq!(a.copy_cursor(), None);
    }

    // copy-selection: Empty extraction.
    #[test]
    fn yanking_only_blank_rows_sends_nothing_and_stays_in_copy() {
        let mut a = App::new(20, 5);
        copy_after(&mut a, b"abc");
        press_n(&mut a, 'j', 2);
        a.update(key('V'));
        assert_eq!(a.update(key('y')), vec![]);
        assert!(is_copy(&a));
        assert!(selection_of(&a).is_some());
        assert_eq!(a.notice(), Some("Nothing to copy"));
    }

    // copy-selection: Line yank drops trailing blank rows.
    #[test]
    fn a_line_yank_never_ends_in_a_newline() {
        let mut a = app();
        copy_after(&mut a, b"foo\r\n\r\nbar\r\n\r\n");
        a.update(key('V'));
        press_n(&mut a, 'k', 4);
        assert_eq!(
            a.update(key('y')),
            vec![Effect::SetClipboard(osc52("foo\n\nbar").expect("fits"))]
        );
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
    }

    // copy-selection: Multi-row line selection.
    #[test]
    fn a_line_selection_yanks_the_rows_joined_by_newline() {
        let mut a = app();
        copy_after(&mut a, b"foo\r\nbar");
        a.update(key('k'));
        a.update(key('V'));
        a.update(key('j'));
        assert_eq!(
            a.update(key('y')),
            vec![Effect::SetClipboard(osc("foo\nbar"))]
        );
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
    }

    // copy-selection: Wide character once.
    #[test]
    fn a_wide_character_is_yanked_once() {
        let mut a = app();
        copy_after(&mut a, "a漢b".as_bytes());
        a.update(key('0'));
        a.update(key('v'));
        a.update(key('$'));
        assert_eq!(a.update(key('y')), vec![Effect::SetClipboard(osc("a漢b"))]);
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
    }

    // copy-selection: Selection spans scrollback (app part: offset restored).
    #[test]
    fn yanking_from_scrollback_restores_the_bottom_viewport() {
        let mut a = app();
        with_history(&mut a, 40);
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('g'));
        a.update(key('g'));
        a.update(key('v'));
        press_n(&mut a, 'l', 4);
        assert_eq!(a.update(key('y')), vec![Effect::SetClipboard(osc("line0"))]);
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
    }

    // copy-selection: Yank without selection.
    #[test]
    fn yank_without_a_selection_changes_nothing() {
        let mut a = app();
        copy_after(&mut a, b"abc");
        assert_eq!(a.update(key('y')), vec![]);
        assert!(is_copy(&a));
        assert_eq!(a.notice(), None);
    }

    // copy-selection: At the cap.
    #[test]
    fn a_selection_of_exactly_the_cap_is_sent() {
        let mut a = app();
        big_selection(&mut a, 75);
        let text = format!(
            "{}{}",
            "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\n"
                .repeat(999),
            "x".repeat(75)
        );
        assert_eq!(text.len(), 75_000);
        assert_eq!(a.update(key('y')), vec![Effect::SetClipboard(osc(&text))]);
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // copy-selection: Over the cap.
    #[test]
    fn an_oversized_selection_sends_nothing_and_stays_in_copy() {
        let mut a = app();
        big_selection(&mut a, 76);
        let before = selection_of(&a);
        assert!(before.is_some());
        assert_eq!(a.update(key('y')), vec![]);
        assert!(is_copy(&a));
        assert_eq!(selection_of(&a), before);
        assert_eq!(a.notice(), Some("Selection too large to copy"));
    }

    /// `hello` selected in COPY mode, ready for `y`.
    fn hello_selected(a: &mut App) {
        copy_after(a, b"hello");
        a.update(key('0'));
        a.update(key('v'));
        press_n(a, 'l', 4);
    }

    // copy-selection: Local tool ran, Tool order.
    #[test]
    fn a_yank_with_a_tool_also_asks_the_runtime_to_copy_locally() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), false);
        hello_selected(&mut a);
        assert_eq!(
            a.update(key('y')),
            vec![
                Effect::SetClipboard(osc("hello")),
                Effect::CopyLocal {
                    seq: 1,
                    text: "hello".to_owned()
                }
            ]
        );
        assert_eq!(a.notice(), Some("Copying (wl-copy)"));
        let mut b = app().with_clipboard(Some(Tool::Xclip), false);
        hello_selected(&mut b);
        b.update(key('y'));
        assert_eq!(b.notice(), Some("Copying (xclip)"));
    }

    // copy-selection: Only OSC 52 sent, SSH skips local tools.
    #[test]
    fn without_a_tool_only_osc52_goes_out_and_the_notice_says_so() {
        let mut a = app().with_clipboard(None, false);
        hello_selected(&mut a);
        assert_eq!(a.update(key('y')), vec![Effect::SetClipboard(osc("hello"))]);
        assert_eq!(
            a.notice(),
            Some(clipboard::osc52_only(false, false).as_str())
        );
        assert!(
            a.notice()
                .is_some_and(|n| n.contains("Install wl-copy or xclip"))
        );
    }

    #[test]
    fn over_ssh_no_tool_runs_even_if_one_is_given() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), true);
        hello_selected(&mut a);
        assert_eq!(a.update(key('y')), vec![Effect::SetClipboard(osc("hello"))]);
        assert!(
            a.notice()
                .is_some_and(|n| n.contains("Enable OSC 52 in your terminal"))
        );
    }

    #[test]
    fn in_tmux_the_osc52_only_notice_names_the_tmux_option() {
        let mut a = app().with_clipboard(None, false).with_tmux(true);
        hello_selected(&mut a);
        a.update(key('y'));
        assert_eq!(
            a.notice(),
            Some("No paste? In tmux, set -g set-clipboard on (OSC 52 sent)")
        );
    }

    #[test]
    fn a_tool_failure_on_an_oversized_selection_does_not_claim_osc52_went_out() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), false);
        big_selection(&mut a, 76);
        a.update(key('y'));
        a.update(AppEvent::Clipboard {
            seq: 1,
            result: Err("exit code 1".to_owned()),
        });
        assert_eq!(
            a.notice(),
            Some("wl-copy failed; not copied: too large for OSC 52 (exit code 1)")
        );
    }

    // Design D5: too large for OSC 52.
    #[test]
    fn an_oversized_selection_still_reaches_a_local_tool() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), false);
        big_selection(&mut a, 76);
        let effects = a.update(key('y'));
        assert!(
            matches!(effects.as_slice(), [Effect::CopyLocal { seq: 1, text }] if text.len() == 75_001),
            "{:?}",
            effects.len()
        );
        assert_eq!(a.notice(), Some("Copying (wl-copy)"));
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // copy-selection: Local tool ran, Tool fails.
    #[test]
    fn the_runtime_answer_replaces_the_notice() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), false);
        hello_selected(&mut a);
        a.update(key('y'));
        a.update(AppEvent::Clipboard {
            seq: 1,
            result: Ok(()),
        });
        assert_eq!(a.notice(), Some("Copied (wl-copy)"));
        assert!(a.take_dirty());
        let mut b = app().with_clipboard(Some(Tool::WlCopy), false);
        hello_selected(&mut b);
        b.update(key('y'));
        b.update(AppEvent::Clipboard {
            seq: 1,
            result: Err("exit code 1".to_owned()),
        });
        assert_eq!(
            b.notice(),
            Some("wl-copy failed; sent via OSC 52 (exit code 1)")
        );
    }

    #[test]
    fn an_answer_to_an_older_copy_is_dropped() {
        let mut a = app().with_clipboard(Some(Tool::WlCopy), false);
        hello_selected(&mut a);
        a.update(key('y'));
        hello_selected(&mut a);
        a.update(key('y'));
        a.update(AppEvent::Clipboard {
            seq: 1,
            result: Ok(()),
        });
        assert_eq!(a.notice(), Some("Copying (wl-copy)"));
        a.update(AppEvent::Clipboard {
            seq: 2,
            result: Ok(()),
        });
        assert_eq!(a.notice(), Some("Copied (wl-copy)"));
    }

    // statusline: Copied notice, Singular notice, Notice cleared by next key.
    #[test]
    fn the_copy_notice_is_honest_and_clears_on_the_next_key() {
        let mut a = app();
        copy_after(&mut a, b"x");
        a.update(key('0'));
        a.update(key('v'));
        a.update(key('y'));
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
        assert_eq!(a.status_path(40), osc52_only(false, false));
        assert_eq!(a.input(), InputMode::Terminal);
        a.update(key('z'));
        assert_eq!(a.notice(), None);
    }

    // statusline: a newer notice replaces the copy notice.
    #[test]
    fn a_newer_notice_replaces_the_copied_notice() {
        let mut a = app();
        copy_after(&mut a, b"x");
        a.update(key('0'));
        a.update(key('v'));
        a.update(key('y'));
        a.update(AppEvent::SpawnFailed(PaneId::FIRST, "boom".into()));
        assert_eq!(a.notice(), Some("spawn failed: boom"));
    }

    // copy-selection: Output keeps the selection on its content
    // (characterization: stable line numbers need no adjustment).
    #[test]
    fn output_keeps_the_selection_on_its_content() {
        let mut a = app();
        with_history(&mut a, 40);
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('v'));
        let selected = selection_of(&a);
        assert_eq!(
            selected,
            Some((Point { line: 40, col: 0 }, SelectionKind::Char))
        );
        with_history(&mut a, 5);
        assert_eq!(selection_of(&a), selected);
        assert_eq!(copy_state(&a).cursor, Point { line: 40, col: 0 });
    }

    // copy-selection: Eviction of the anchor.
    #[test]
    fn eviction_clamps_the_anchor_and_keeps_the_selection() {
        let mut a = app();
        with_history(&mut a, SCROLLBACK_LINES + 100);
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('g'));
        a.update(key('g'));
        press_n(&mut a, 'l', 3);
        a.update(key('v'));
        let before = a.focused_pane().first_line();
        assert_eq!(before, 77);
        assert_eq!(
            selection_of(&a).map(|s| s.0),
            Some(Point { line: 77, col: 3 })
        );
        with_history(&mut a, 50);
        let first = a.focused_pane().first_line();
        assert_eq!(first, 127);
        assert_eq!(
            selection_of(&a),
            Some((Point { line: 127, col: 0 }, SelectionKind::Char))
        );
        assert_eq!(copy_state(&a).cursor, Point { line: 127, col: 3 });
        assert_eq!(a.copy_cursor(), Some((0, 3)));
        assert!(is_copy(&a));
    }

    fn release(c: char) -> AppEvent {
        kinded(KeyCode::Char(c), KeyModifiers::NONE, KeyEventKind::Release)
    }

    // modal-input: Held exit key does not leak into TERMINAL.
    #[test]
    fn a_held_q_or_i_does_not_leak_into_terminal_after_leaving_copy() {
        for c in ['q', 'i'] {
            let mut a = in_copy();
            a.update(key(c));
            assert_eq!(a.input(), InputMode::Terminal, "{c}");
            assert_eq!(a.update(repeat(c)), vec![], "{c}");
            assert_eq!(a.update(repeat(c)), vec![], "{c}");
        }
    }

    #[test]
    fn a_held_esc_does_not_leak_into_terminal_after_leaving_copy() {
        let mut a = in_copy();
        a.update(esc());
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.update(esc_kinded(KeyEventKind::Repeat)), vec![]);
    }

    #[test]
    fn a_held_y_does_not_leak_into_terminal_after_a_yank() {
        let mut a = app();
        copy_after(&mut a, b"abc");
        a.update(key('h'));
        a.update(key('v'));
        assert_eq!(a.update(key('y')).len(), 1);
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.update(repeat('y')), vec![]);
        // The drop must not eat the yank notice.
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
    }

    #[test]
    fn another_key_after_leaving_copy_is_passed_through() {
        let mut a = in_copy();
        a.update(key('q'));
        assert_eq!(
            a.update(repeat('x')),
            vec![Effect::WritePty(PaneId::FIRST, b"x".to_vec())]
        );
    }

    #[test]
    fn a_fresh_press_after_the_release_is_passed_through() {
        let mut a = in_copy();
        a.update(key('q'));
        assert_eq!(a.update(release('q')), vec![]);
        assert_eq!(
            a.update(repeat('q')),
            vec![Effect::WritePty(PaneId::FIRST, b"q".to_vec())]
        );
        let mut a = in_copy();
        a.update(key('q'));
        a.update(key('x'));
        assert_eq!(
            a.update(repeat('q')),
            vec![Effect::WritePty(PaneId::FIRST, b"q".to_vec())]
        );
    }

    thread_local! {
        static NOW_MS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        static BASE: Instant = Instant::now();
    }

    fn mock_now() -> Instant {
        BASE.with(|b| *b + Duration::from_millis(NOW_MS.with(|n| n.get())))
    }

    /// Sends `ev` as if it arrived `ms` after the test's t0.
    fn at(a: &mut App, ms: u64, ev: AppEvent) -> Vec<Effect> {
        NOW_MS.with(|n| n.set(ms));
        a.update(ev)
    }

    fn timed(a: App) -> App {
        a.with_clock(mock_now)
    }

    /// `HOLD_WINDOW` in ms: the same key again within it is still the hold.
    fn hold_ms() -> u64 {
        u64::try_from(crate::core::keys::HOLD_WINDOW.as_millis()).unwrap()
    }

    /// Lets the mock clock run past the hold window: the next key is a new,
    /// deliberate press and not the last one still held.
    fn let_go() {
        NOW_MS.with(|n| n.set(n.get() + hold_ms() + 1));
    }

    /// A gate that arms at `armed` ms: `answer` 1 ms before does nothing,
    /// the same key at `armed` is still that hold and does nothing either,
    /// and only a new press after the hold window may act. Returns the
    /// effects of that new press.
    fn early_held_then_new(a: &mut App, armed: u64, answer: &AppEvent) -> Vec<Effect> {
        assert_eq!(at(a, armed - 1, answer.clone()), vec![], "{answer:?} early");
        assert_eq!(at(a, armed, answer.clone()), vec![], "{answer:?} held");
        at(a, armed + hold_ms() + 1, answer.clone())
    }

    fn q_pty() -> Vec<Effect> {
        vec![Effect::WritePty(PaneId::FIRST, b"q".to_vec())]
    }

    // modal-input: Held exit key within the window (Presses only).
    #[test]
    fn a_held_exit_key_sent_as_presses_is_dropped_for_the_whole_hold() {
        for c in ['q', 'i'] {
            let mut a = timed(app());
            at(&mut a, 0, ctrl_space());
            at(&mut a, 0, key('['));
            at(&mut a, 0, key(c));
            assert_eq!(a.input(), InputMode::Terminal, "{c}");
            for ms in [400, 433, 466] {
                assert_eq!(at(&mut a, ms, key(c)), vec![], "{c} at {ms}");
            }
        }
        let mut a = timed(app());
        at(&mut a, 0, ctrl_space());
        at(&mut a, 0, key('['));
        at(&mut a, 0, esc());
        for ms in [400, 433, 466] {
            assert_eq!(at(&mut a, ms, esc()), vec![], "esc at {ms}");
        }
    }

    #[test]
    fn a_held_yank_key_sent_as_presses_is_dropped_and_keeps_the_notice() {
        let mut a = timed(app());
        copy_after(&mut a, b"abc");
        at(&mut a, 0, key('h'));
        at(&mut a, 0, key('v'));
        assert_eq!(at(&mut a, 0, key('y')).len(), 1);
        for ms in [400, 433, 466] {
            assert_eq!(at(&mut a, ms, key('y')), vec![], "y at {ms}");
        }
        assert_eq!(a.notice(), Some(osc52_only(false, false).as_str()));
    }

    #[test]
    fn a_long_hold_keeps_being_dropped_past_the_window_from_the_exit() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        for ms in [400, 800, 1200, 1600] {
            assert_eq!(at(&mut a, ms, key('q')), vec![], "q at {ms}");
        }
    }

    #[test]
    fn a_deliberate_press_after_the_window_passes_through() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        assert_eq!(at(&mut a, 600, key('q')), q_pty());
        // The debounce is over: the next one is typed text too.
        assert_eq!(at(&mut a, 650, key('q')), q_pty());
    }

    #[test]
    fn another_key_ends_the_debounce() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        assert_eq!(
            at(&mut a, 100, key('x')),
            vec![Effect::WritePty(PaneId::FIRST, b"x".to_vec())]
        );
        assert_eq!(at(&mut a, 150, key('q')), q_pty());
    }

    #[test]
    fn a_release_of_the_exit_key_ends_the_debounce() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        at(&mut a, 50, release('q'));
        assert_eq!(at(&mut a, 100, key('q')), q_pty());
    }

    #[test]
    fn the_window_boundary_is_inclusive_at_500_ms() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        assert_eq!(at(&mut a, 500, key('q')), vec![]);
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        assert_eq!(at(&mut a, 501, key('q')), q_pty());
    }

    #[test]
    fn each_dropped_press_refreshes_the_window() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        assert_eq!(at(&mut a, 499, key('q')), vec![]);
        assert_eq!(at(&mut a, 998, key('q')), vec![]);
        assert_eq!(at(&mut a, 1499, key('q')), q_pty());
    }

    #[test]
    fn a_yank_that_stays_in_copy_does_not_arm_the_debounce() {
        // Over the cap.
        let mut a = timed(app());
        big_selection(&mut a, 76);
        assert_eq!(at(&mut a, 0, key('y')), vec![]);
        assert!(is_copy(&a));
        assert!(a.held_exit.is_none());
        // Nothing to copy.
        let mut a = timed(App::new(20, 5));
        copy_after(&mut a, b"abc");
        press_n(&mut a, 'j', 2);
        a.update(key('V'));
        assert_eq!(at(&mut a, 0, key('y')), vec![]);
        assert!(is_copy(&a));
        assert!(a.held_exit.is_none());
        // Leaving COPY by another key, a `y` right after is typed text.
        at(&mut a, 10, key('q'));
        assert_eq!(
            at(&mut a, 100, key('y')),
            vec![Effect::WritePty(PaneId::FIRST, b"y".to_vec())]
        );
    }

    #[test]
    fn a_paste_ends_the_debounce() {
        let mut a = timed(in_copy());
        at(&mut a, 0, key('q'));
        at(&mut a, 100, AppEvent::Paste("p".into()));
        assert_eq!(at(&mut a, 200, key('q')), q_pty());
    }

    #[test]
    fn the_debounce_needs_the_identical_key_and_modifiers() {
        let shift_q = AppEvent::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::SHIFT));
        let ctrl_q = AppEvent::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        for ev in [shift_q, ctrl_q] {
            let mut a = timed(in_copy());
            at(&mut a, 0, key('q'));
            assert_eq!(at(&mut a, 100, ev.clone()).len(), 1, "{ev:?}");
        }
    }

    // modal-input: a held key acts once. Without key event types a held key
    // arrives as Presses, the same key again within the window.
    #[test]
    fn a_held_esc_backs_out_of_the_picker_once_and_keeps_the_menu() {
        NOW_MS.with(|n| n.set(0));
        let mut a = timed(ai_app());
        at(&mut a, 0, ctrl_space());
        at(&mut a, 0, key('m'));
        at(&mut a, 0, AppEvent::EnginesDetected(machine()));
        to_level_two(&mut a);
        for ms in [0, 100, 200, 300] {
            at(&mut a, ms, esc());
        }
        assert_eq!(a.input(), InputMode::Menu, "the draft is not discarded");
        assert!(footer_of(&a).contains("Enter choose"), "{}", footer_of(&a));
    }

    #[test]
    fn a_held_esc_that_closed_the_menu_never_reaches_the_pane() {
        NOW_MS.with(|n| n.set(0));
        let mut a = timed(launched(80, 25));
        at(&mut a, 0, ctrl_space());
        at(&mut a, 0, key('m'));
        at(&mut a, 0, esc());
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(at(&mut a, 100, esc()), vec![]);
        assert_eq!(
            at(&mut a, 700, esc()),
            vec![Effect::WritePty(PaneId::FIRST, b"\x1b".to_vec())]
        );
    }

    #[test]
    fn a_held_key_answers_a_confirm_once() {
        NOW_MS.with(|n| n.set(0));
        let mut a = timed(split_right());
        for ev in [ctrl_space(), key('w'), key('q')] {
            at(&mut a, 0, ev);
        }
        // The key that opened the prompt, still held, does not decline it.
        assert_eq!(at(&mut a, 100, key('q')), vec![]);
        assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
        assert!(!at(&mut a, 700, key('y')).is_empty());
        assert!(a.pane(id2()).is_none());
        // The `y` still held is not typed into the pane that took the focus.
        assert_eq!(at(&mut a, 800, key('y')), vec![]);
    }

    #[test]
    fn held_navigation_keys_still_move_in_the_menu() {
        NOW_MS.with(|n| n.set(0));
        let mut a = timed(menu_app());
        let selected = |a: &App| {
            a.menu()
                .unwrap()
                .rows(&a.config)
                .into_iter()
                .find_map(|row| match row {
                    crate::core::menu::Row::Item {
                        label,
                        selected: true,
                        ..
                    } => Some(label.to_string()),
                    _ => None,
                })
        };
        let mut seen = vec![selected(&a)];
        for ms in [0, 30, 60] {
            at(&mut a, ms, key('j'));
            seen.push(selected(&a));
        }
        seen.dedup();
        assert_eq!(seen.len(), 4, "every held j moves: {seen:?}");
    }

    #[test]
    fn a_repeat_event_moves_but_never_closes_the_menu() {
        let mut a = menu_app();
        a.update(kind(KeyCode::Esc, KeyEventKind::Repeat));
        assert_eq!(a.input(), InputMode::Menu);
        let before = a.menu().cloned();
        a.update(kind(KeyCode::Char('j'), KeyEventKind::Repeat));
        assert_ne!(a.menu().cloned(), before);
    }

    // Shell panes get the byte a ^H terminal sent, as before.
    #[test]
    fn ctrl_h_still_reaches_a_shell_as_the_backspace_byte() {
        let mut a = app();
        let ctrl_h = AppEvent::Key(KeyEvent::new(KeyCode::Char('h'), KeyModifiers::CONTROL));
        assert_eq!(
            a.update(ctrl_h),
            vec![Effect::WritePty(PaneId::FIRST, vec![0x08])]
        );
    }

    // copy-mode-scrollback: a horizontal motion also brings an off-screen
    // cursor back into view.
    #[test]
    fn a_horizontal_motion_brings_an_off_screen_cursor_back() {
        let mut a = app();
        copy_after(&mut a, b"abc");
        feed_focused(&mut a, "\r\n".repeat(40).as_bytes());
        assert_eq!(a.copy_cursor(), None);
        a.update(key('l'));
        assert_eq!(a.copy_cursor(), Some((0, 4)));
    }

    // copy-mode-scrollback: a screen switch resets the cursor like entering COPY.
    #[test]
    fn a_screen_round_trip_puts_the_cursor_back_on_the_live_cursor() {
        let mut a = app();
        with_history(&mut a, 30);
        feed_focused(&mut a, b"abc");
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(a.copy_cursor(), Some((23, 3)));
        press_n(&mut a, 'k', 5);
        feed_focused(&mut a, b"\x1b[?1049h");
        feed_focused(&mut a, b"\x1b[?1049l");
        assert!(is_copy(&a));
        assert_eq!(a.copy_cursor(), Some((23, 3)));
    }

    // copy-selection: Screen switch drops it.
    #[test]
    fn a_screen_switch_drops_the_selection_and_keeps_copy() {
        let mut a = app();
        copy_after(&mut a, b"abc");
        a.update(key('v'));
        feed_focused(&mut a, b"\x1b[?1049h");
        assert!(is_copy(&a));
        assert_eq!(selection_of(&a), None);
        assert_eq!(
            copy_state(&a).generation,
            a.focused_pane().line_generation()
        );
        // The new generation is adopted and the cursor sits on the alternate
        // screen's live cursor: a fresh selection survives output.
        assert_eq!(copy_state(&a).cursor, Point { line: 0, col: 0 });
        a.update(key('v'));
        feed_focused(&mut a, b"x");
        assert_eq!(
            selection_of(&a),
            Some((Point { line: 0, col: 0 }, SelectionKind::Char))
        );
    }

    // copy-selection: Resize drops it.
    #[test]
    fn a_host_resize_drops_the_selection_and_clamps_the_cursor() {
        let mut a = app();
        copy_after(&mut a, &[b'x'; 70]);
        a.update(key('v'));
        assert_eq!(copy_state(&a).cursor, Point { line: 0, col: 70 });
        a.update(AppEvent::Resize { cols: 40, rows: 25 });
        assert!(is_copy(&a));
        assert_eq!(selection_of(&a), None);
        assert_eq!(copy_state(&a).cursor, Point { line: 0, col: 39 });
    }

    #[test]
    fn a_resize_that_shortens_the_pane_clamps_the_cursor_line() {
        let mut a = app();
        copy_after(&mut a, "\r\n".repeat(23).as_bytes());
        assert_eq!(copy_state(&a).cursor, Point { line: 23, col: 0 });
        a.update(AppEvent::Resize { cols: 80, rows: 10 });
        let pane = a.focused_pane();
        let last = pane.first_line() + pane.scrollback_len() + 8;
        assert_eq!(copy_state(&a).cursor, Point { line: last, col: 0 });
        assert_eq!(copy_state(&a).offset, pane.scrollback_offset());
    }

    #[test]
    fn a_sibling_exit_that_resizes_the_focused_pane_drops_the_selection() {
        let mut a = split_right();
        a.update(ctrl_space());
        a.update(key('['));
        a.update(key('v'));
        assert!(selection_of(&a).is_some());
        let effects = a.update(exited(PaneId::FIRST));
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 80))]);
        assert!(is_copy(&a));
        assert_eq!(selection_of(&a), None);
    }

    // copy-selection: Focus change drops it.
    #[test]
    fn leaving_copy_by_a_focus_change_forgets_the_selection() {
        let mut a = scrolled_split();
        a.update(key('v'));
        a.update(exited(id2()));
        assert_eq!(a.input(), InputMode::Terminal);
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(selection_of(&a), None);
    }

    // copy-mode-scrollback: Block follows the COPY cursor (app part).
    #[test]
    fn the_copy_cursor_is_none_outside_copy_and_when_scrolled_off_screen() {
        let mut a = app();
        assert_eq!(a.copy_cursor(), None, "TERMINAL");
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(a.copy_cursor(), Some((0, 0)));
        feed_focused(&mut a, "\r\n".repeat(30).as_bytes());
        assert_eq!(
            a.copy_cursor(),
            None,
            "the cursor row scrolled into history"
        );
    }

    #[test]
    fn copy_resize_clamps_the_offset_and_keeps_it_in_sync_with_the_pane() {
        let mut a = in_copy();
        with_history(&mut a, 60);
        a.update(key('g'));
        a.update(key('g'));
        let before = copy_offset(&a);
        a.update(AppEvent::Resize { cols: 80, rows: 60 });
        let after = copy_offset(&a);
        assert!(after <= a.focused_pane().scrollback_len());
        assert_eq!(after, a.focused_pane().scrollback_offset());
        a.update(key('k'));
        assert!(copy_offset(&a) <= a.focused_pane().scrollback_len());
        assert_eq!(copy_offset(&a), a.focused_pane().scrollback_offset());
        assert!(before > 0);
    }

    #[test]
    fn copy_offset_follows_the_pane_when_output_arrives_while_scrolled() {
        let mut a = app();
        with_history(&mut a, 40);
        a.update(ctrl_space());
        a.update(key('['));
        press_n(&mut a, 'k', 23 + 10);
        assert_eq!(copy_offset(&a), 10);
        with_history(&mut a, 5);
        assert_eq!(copy_offset(&a), a.focused_pane().scrollback_offset());
        let anchored = a.focused_pane().scrollback_offset();
        assert!(anchored > 10, "the emulator pins the viewport");
        a.update(ctrl_d());
        assert_eq!(a.focused_pane().scrollback_offset(), anchored - 12);
        assert_eq!(copy_offset(&a), anchored - 12);
        press_n(&mut a, 'k', 13);
        assert_eq!(a.focused_pane().scrollback_offset(), anchored + 1);
        assert_eq!(copy_offset(&a), anchored + 1);
    }

    #[test]
    fn copy_output_past_the_scrollback_cap_does_not_panic_and_stays_in_sync() {
        let mut a = in_copy();
        with_history(&mut a, SCROLLBACK_LINES + 100);
        a.update(key('g'));
        a.update(key('g'));
        with_history(&mut a, 50);
        assert_eq!(copy_offset(&a), a.focused_pane().scrollback_offset());
        a.update(key('k'));
        a.update(key('j'));
        assert_eq!(copy_offset(&a), a.focused_pane().scrollback_offset());
        assert!(a.focused_pane().scrollback_offset() <= a.focused_pane().scrollback_len());
    }

    fn visible_text(a: &App) -> Vec<String> {
        (0..a.focused_size().rows)
            .map(|row| {
                (0..a.focused_size().cols)
                    .filter_map(|col| a.focused_pane().cell(row, col))
                    .map(|cell| cell.text)
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect()
    }

    // Spec: output during COPY keeps the same content visible. The anchoring
    // comes from the emulator pinning the viewport plus `sync_copy`.
    #[test]
    fn output_during_copy_keeps_the_same_content_visible() {
        let mut a = app();
        with_history(&mut a, 60);
        a.update(ctrl_space());
        a.update(key('['));
        press_n(&mut a, 'k', 23 + 10);
        let before = visible_text(&a);
        assert_eq!(before.first().map(String::as_str), Some("line27"));
        with_history(&mut a, 5);
        assert_eq!(visible_text(&a), before);
        assert!(is_copy(&a));
        a.update(ctrl_d());
        assert_eq!(visible_text(&a)[0], "line39");
    }

    // Spec: entering COPY on the alternate screen shows the current screen.
    #[test]
    fn entering_copy_on_the_alternate_screen_shows_the_current_screen() {
        let mut a = app();
        with_history(&mut a, 60);
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[?1049h\x1b[HALT SCREEN".to_vec()),
        ));
        a.update(ctrl_space());
        a.update(key('['));
        assert!(is_copy(&a));
        assert_eq!(visible_text(&a)[0], "ALT SCREEN");
    }

    // Spec: Position indicator follows the motions and live output.
    #[test]
    fn the_copy_position_tracks_motions_and_output_while_scrolled() {
        let mut a = app();
        with_history(&mut a, 60);
        assert_eq!(a.copy_position(), None, "outside COPY");
        a.update(ctrl_space());
        a.update(key('['));
        let total = a.focused_pane().scrollback_len();
        assert!(total > 0);
        assert_eq!(a.copy_position(), Some((0, total)));
        press_n(&mut a, 'k', 23 + 10);
        assert_eq!(a.copy_position(), Some((10, total)));
        with_history(&mut a, 5);
        let grown = a.focused_pane().scrollback_len();
        assert_eq!(a.copy_position(), Some((15, grown)));
        a.update(key('G'));
        assert_eq!(a.copy_position(), Some((0, grown)));
        a.update(key('g'));
        a.update(key('g'));
        assert_eq!(a.copy_position(), Some((grown, grown)));
    }

    // Spec: No history shows the bare label (alternate screen).
    #[test]
    fn the_copy_position_is_absent_without_history() {
        let mut a = app();
        with_history(&mut a, 60);
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[?1049h".to_vec()),
        ));
        a.update(ctrl_space());
        a.update(key('['));
        assert!(is_copy(&a));
        assert_eq!(a.copy_position(), None);
    }

    fn cwd_event(path: &str) -> AppEvent {
        AppEvent::Cwd(PaneId::FIRST, PathBuf::from(path))
    }

    // Spec: stale events dropped.
    #[test]
    fn pty_events_from_unknown_panes_are_dropped() {
        let mut a = app();
        a.take_dirty();
        let unknown = PaneId::for_test(9);
        for event in [PtyEvent::Output(b"late".to_vec()), PtyEvent::Exited] {
            assert_eq!(a.update(AppEvent::Pty(unknown, event)), vec![]);
        }
        assert!(!a.take_dirty());
    }

    #[test]
    fn cwd_event_updates_the_cwd_and_marks_dirty() {
        let mut a = app();
        a.take_dirty();
        assert_eq!(a.update(cwd_event("/tmp")), vec![]);
        assert_eq!(a.cwd_label(), "/tmp");
        assert!(a.take_dirty());
    }

    #[test]
    fn unchanged_cwd_does_not_mark_dirty() {
        let mut a = app();
        a.update(cwd_event("/tmp"));
        a.take_dirty();
        a.update(cwd_event("/tmp"));
        assert!(!a.take_dirty());
    }

    #[test]
    fn cwd_label_is_empty_until_the_first_cwd() {
        assert_eq!(app().cwd_label(), "");
    }

    // The runtime only sends `Cwd` when the lookup succeeds, so a failed
    // lookup is the absence of an event: the previous value stays.
    #[test]
    fn cwd_is_retained_when_no_new_cwd_arrives() {
        let mut a = app();
        a.update(cwd_event("/tmp"));
        a.update(key('l'));
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"x".to_vec()),
        ));
        assert_eq!(a.cwd_label(), "/tmp");
    }

    #[test]
    fn home_is_shown_as_a_tilde() {
        let mut a = app().with_env(
            Some("/bin/zsh"),
            Some("/home/ana".into()),
            "/home/ana".into(),
        );
        assert_eq!(a.cwd_label(), "~");
        a.update(cwd_event("/home/ana/src/app"));
        assert_eq!(a.cwd_label(), "~/src/app");
        a.update(cwd_event("/home/anabel"));
        assert_eq!(
            a.cwd_label(),
            "/home/anabel",
            "prefix must be a path prefix"
        );
        a.update(cwd_event("/tmp"));
        assert_eq!(a.cwd_label(), "/tmp");
    }

    #[test]
    fn a_root_or_missing_home_never_produces_a_tilde() {
        for home in [None, Some(PathBuf::from("/")), Some(PathBuf::new())] {
            let a = app().with_env(None, home, "/usr/bin".into());
            assert_eq!(a.cwd_label(), "/usr/bin");
        }
    }

    #[test]
    fn shell_name_is_the_basename_of_the_shell_with_an_sh_fallback() {
        assert_eq!(shell_basename(Some("/bin/zsh")), "zsh");
        assert_eq!(shell_basename(Some("fish")), "fish");
        assert_eq!(shell_basename(Some("/usr/bin/")), "bin");
        for shell in [None, Some(""), Some("/")] {
            assert_eq!(shell_basename(shell), "sh", "{shell:?}");
        }
        assert_eq!(app().shell_name(), "sh");
        let a = app().with_env(Some("/bin/zsh"), None, "/".into());
        assert_eq!(a.shell_name(), "zsh");
    }

    fn shape(kind: CursorKind, blinking: bool) -> CursorShape {
        CursorShape { kind, blinking }
    }

    #[test]
    fn cursor_shape_follows_the_child_in_terminal_and_prefix() {
        let mut a = app();
        assert_eq!(a.cursor_shape(), CursorShape::default());
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[6 q".to_vec()),
        ));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Bar, false));
        a.update(ctrl_space());
        assert_eq!(a.input(), InputMode::Prefix);
        assert_eq!(a.cursor_shape(), shape(CursorKind::Bar, false));
    }

    #[test]
    fn cursor_shape_follows_the_focused_pane_and_ignores_the_others() {
        let mut a = app();
        let second = PaneId::for_test(2);
        let output = |id, bytes: &[u8]| AppEvent::Pty(id, PtyEvent::Output(bytes.to_vec()));
        a.update(output(PaneId::FIRST, b"\x1b[6 q"));
        a.update(ctrl_space());
        a.update(key('w'));
        a.update(key('v'));
        assert_eq!(a.focused(), second);
        assert_eq!(a.cursor_shape(), CursorShape::default());
        a.update(output(second, b"\x1b[2 q"));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
        // The unfocused left pane changes shape: the outer shape stays.
        a.update(output(PaneId::FIRST, b"\x1b[4 q"));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
        a.update(ctrl_space());
        a.update(key('h'));
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.cursor_shape(), shape(CursorKind::Underline, false));
    }

    #[test]
    fn a_focused_chat_shows_a_blinking_bar_and_the_shell_shape_comes_back() {
        let mut a = app();
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[2 q".to_vec()),
        ));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
        a.open_chat(None);
        assert_eq!(a.cursor_shape(), shape(CursorKind::Bar, true));
        a.update(ctrl_space());
        a.update(key('h'));
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
    }

    #[test]
    fn cursor_shape_is_a_steady_block_in_copy_and_restores_on_exit() {
        let mut a = app();
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[6 q".to_vec()),
        ));
        a.update(ctrl_space());
        a.update(key('['));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
        a.update(key('q'));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Bar, false));
    }

    #[test]
    fn child_shape_requests_during_copy_do_not_leak_until_exit() {
        let mut a = in_copy();
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"\x1b[3 q".to_vec()),
        ));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Block, false));
        a.update(key('q'));
        assert_eq!(a.cursor_shape(), shape(CursorKind::Underline, true));
    }

    // --- Issue #483: focus reports reach the pane that asked for them ---

    fn window_focus(a: &mut App, focused: bool) -> Vec<Effect> {
        a.update(AppEvent::WindowFocus(focused))
    }

    fn pane_output(a: &mut App, id: PaneId, bytes: &[u8]) {
        a.update(AppEvent::Pty(id, PtyEvent::Output(bytes.to_vec())));
    }

    #[test]
    fn a_pane_with_mode_1004_gets_the_window_focus_reports() {
        let mut a = app();
        pane_output(&mut a, PaneId::FIRST, b"\x1b[?1004h");
        assert_eq!(
            window_focus(&mut a, false),
            vec![Effect::WritePty(PaneId::FIRST, b"\x1b[O".to_vec())]
        );
        assert_eq!(
            window_focus(&mut a, true),
            vec![Effect::WritePty(PaneId::FIRST, b"\x1b[I".to_vec())]
        );
    }

    #[test]
    fn a_pane_without_mode_1004_gets_no_focus_report() {
        let mut a = app();
        assert_eq!(window_focus(&mut a, false), vec![]);
        pane_output(&mut a, PaneId::FIRST, b"\x1b[?1004h\x1b[?1004l");
        assert_eq!(window_focus(&mut a, true), vec![]);
    }

    // Only the focused pane: the others did not gain or lose anything.
    #[test]
    fn an_unfocused_pane_with_mode_1004_gets_no_focus_report() {
        let mut a = split_right();
        pane_output(&mut a, PaneId::FIRST, b"\x1b[?1004h");
        assert_eq!(window_focus(&mut a, false), vec![]);
        pane_output(&mut a, id2(), b"\x1b[?1004h");
        assert_eq!(
            window_focus(&mut a, false),
            vec![Effect::WritePty(id2(), b"\x1b[O".to_vec())]
        );
    }

    // --- S5a: split and focus ---

    const LAUNCH: &str = "/launch";

    fn id2() -> PaneId {
        PaneId::for_test(2)
    }

    fn sized(rows: u16, cols: u16) -> PaneSize {
        PaneSize { rows, cols }
    }

    /// An app with no tool engine: the tests that offer tools opt in with
    /// `with_tool_engines`, so none depends on which engines are verified.
    /// The repository of the tasks file in the tests that use only one.
    const REPO: &str = "/repo";

    /// Task `id` of that repository.
    fn task_key(id: u32) -> TaskKey {
        TaskKey {
            repo: REPO.into(),
            id: TaskId(id),
        }
    }

    fn launched(cols: u16, rows: u16) -> App {
        timed(App::new(cols, rows))
            .with_env(Some("/bin/zsh"), None, LAUNCH.into())
            .with_tool_engines(&[])
    }

    #[test]
    fn a_new_app_offers_tools_to_the_verified_engines() {
        assert_eq!(App::new(80, 25).tool_engines, MCP_VERIFIED);
    }

    fn spec(cwd: &str, size: PaneSize) -> SpawnSpec {
        SpawnSpec::new(Some("/bin/zsh"), cwd.into(), size)
    }

    /// Press the prefix, then each of `keys`.
    ///
    /// A chat that opens asks the runtime to probe its folder first; these
    /// tests answer "concrete" at once, so the chat opens as it always did.
    /// The picker tests drive the open flow by hand.
    fn press(a: &mut App, keys: &str) -> Vec<Effect> {
        a.update(ctrl_space());
        keys.chars()
            .flat_map(|c| a.update_settled(key(c)))
            .collect()
    }

    fn split_right() -> App {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        a
    }

    fn split_below() -> App {
        let mut a = launched(80, 25);
        press(&mut a, "wh");
        a
    }

    // Spec: Split right; Focus follows the new pane.
    #[test]
    fn split_right_spawns_a_side_by_side_pane_and_focuses_it() {
        let mut a = launched(80, 25);
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 39)),
                Effect::SpawnPane(id2(), spec(LAUNCH, sized(24, 40))),
            ]
        );
        assert_eq!(a.focused(), id2());
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // Spec: Split below.
    #[test]
    fn split_below_stacks_the_new_pane_and_focuses_it() {
        let mut a = launched(80, 25);
        let effects = press(&mut a, "wh");
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(11, 80)),
                Effect::SpawnPane(id2(), spec(LAUNCH, sized(12, 80))),
            ]
        );
        assert_eq!(a.focused(), id2());
    }

    // Spec: Split inherits cwd.
    #[test]
    fn a_split_spawns_in_the_cwd_of_the_focused_pane() {
        let mut a = launched(80, 25);
        a.update(cwd_event("/tmp"));
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/tmp", sized(24, 40))))
        );
    }

    fn osc7(id: PaneId, uri: &str) -> AppEvent {
        AppEvent::Pty(
            id,
            PtyEvent::Output(format!("\x1b]7;{uri}\x07").into_bytes()),
        )
    }

    // Spec (terminal-session): OSC 7 wins over the poll.
    #[test]
    fn osc7_cwd_is_shown_and_survives_a_later_poll() {
        let mut a = launched(80, 25);
        a.update(osc7(PaneId::FIRST, "file:///tmp"));
        assert_eq!(a.cwd_label(), "/tmp");
        a.update(cwd_event("/var"));
        assert_eq!(a.cwd_label(), "/tmp");
    }

    // Spec (terminal-session): Fallback for plain shell.
    #[test]
    fn the_poll_fills_in_for_a_shell_that_never_reports() {
        let mut a = launched(80, 25);
        a.update(cwd_event("/var"));
        assert_eq!(a.cwd_label(), "/var");
    }

    #[test]
    fn a_rejected_osc7_leaves_the_poll_cwd_visible() {
        let mut a = launched(80, 25);
        a.update(cwd_event("/var"));
        a.update(osc7(PaneId::FIRST, "file://other.example/etc"));
        assert_eq!(a.cwd_label(), "/var");
    }

    // A hidden tab's pane output does not redraw, but its tab label may change.
    #[test]
    fn osc7_in_a_hidden_tab_redraws_only_when_its_label_changes() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        a.take_dirty();
        a.update(osc7(PaneId::FIRST, "file:///srv"));
        assert!(a.take_dirty());
        a.update(osc7(PaneId::FIRST, "file:///srv"));
        assert!(!a.take_dirty());
    }

    #[test]
    fn a_hostname_makes_matching_osc7_reports_valid() {
        let mut a = launched(80, 25).with_hostname(Some("myhost"));
        a.update(osc7(PaneId::FIRST, "file://myhost/srv"));
        assert_eq!(a.cwd_label(), "/srv");
        let mut b = launched(80, 25);
        b.update(osc7(PaneId::FIRST, "file://myhost/srv"));
        assert_eq!(b.cwd_label(), LAUNCH);
    }

    // Spec (statusline): OSC 7 cwd shown; (tabs): label follows it.
    #[test]
    fn the_tab_label_follows_the_osc7_cwd() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        a.update(osc7(PaneId::FIRST, "file:///srv/www"));
        assert_eq!(a.tab_labels(), vec!["1 www".to_string(), "2".to_string()]);
    }

    // Spec (terminal-session / tabs): new pane and tab inherit the OSC 7 cwd.
    #[test]
    fn a_split_inherits_the_osc7_cwd() {
        let mut a = launched(80, 25);
        a.update(cwd_event("/var"));
        a.update(osc7(PaneId::FIRST, "file:///srv"));
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/srv", sized(24, 40))))
        );
    }

    #[test]
    fn a_new_tab_inherits_the_osc7_cwd() {
        let mut a = launched(80, 25);
        a.update(osc7(PaneId::FIRST, "file:///srv"));
        let effects = press(&mut a, "tn");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/srv", sized(23, 80))))
        );
    }

    // Spec (terminal-session / tabs): a vanished inherited cwd falls back.
    fn exists(path: &Path) -> bool {
        path != Path::new("/gone") && path != Path::new("/launch-gone")
    }

    fn with_vanished_cwd() -> App {
        let mut a = App::new(80, 25)
            .with_env(Some("/bin/zsh"), Some("/home/ana".into()), LAUNCH.into())
            .with_dir_check(exists);
        a.update(osc7(PaneId::FIRST, "file:///gone"));
        a
    }

    #[test]
    fn a_split_from_a_vanished_cwd_uses_the_launch_cwd() {
        let mut a = with_vanished_cwd();
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec(LAUNCH, sized(24, 40))))
        );
    }

    #[test]
    fn a_new_tab_from_a_vanished_cwd_uses_the_launch_cwd() {
        let mut a = with_vanished_cwd();
        let effects = press(&mut a, "tn");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec(LAUNCH, sized(23, 80))))
        );
    }

    #[test]
    fn a_vanished_launch_cwd_falls_back_to_home() {
        let mut a = App::new(80, 25)
            .with_env(
                Some("/bin/zsh"),
                Some("/home/ana".into()),
                "/launch-gone".into(),
            )
            .with_dir_check(exists);
        a.update(osc7(PaneId::FIRST, "file:///gone"));
        let effects = press(&mut a, "tn");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/home/ana", sized(23, 80))))
        );
    }

    #[test]
    fn a_relative_home_is_never_a_spawn_fallback() {
        let mut a = App::new(80, 25)
            .with_env(
                Some("/bin/zsh"),
                Some("home/ana".into()),
                "/launch-gone".into(),
            )
            .with_dir_check(exists);
        a.update(osc7(PaneId::FIRST, "file:///gone"));
        let effects = press(&mut a, "tn");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/", sized(23, 80))))
        );
    }

    #[test]
    fn with_nothing_left_the_spawn_falls_back_to_the_root() {
        let mut a = App::new(80, 25)
            .with_env(Some("/bin/zsh"), None, "/launch-gone".into())
            .with_dir_check(exists);
        a.update(osc7(PaneId::FIRST, "file:///gone"));
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/", sized(24, 40))))
        );
    }

    #[test]
    fn an_existing_cwd_is_inherited_unchanged_with_a_dir_check() {
        let mut a = launched(80, 25).with_dir_check(exists);
        a.update(osc7(PaneId::FIRST, "file:///srv"));
        let effects = press(&mut a, "wv");
        assert_eq!(
            effects.last(),
            Some(&Effect::SpawnPane(id2(), spec("/srv", sized(24, 40))))
        );
    }

    #[test]
    fn panes_created_after_with_hostname_accept_the_hostname_too() {
        let mut a = launched(80, 25).with_hostname(Some("myhost"));
        press(&mut a, "wv");
        a.update(osc7(id2(), "file://myhost/srv"));
        assert_eq!(a.cwd_label(), "/srv");
    }

    // Spec: Unknown cwd falls back to the launch cwd.
    #[test]
    fn a_split_from_a_pane_without_a_known_cwd_uses_the_launch_cwd() {
        let mut a = split_right();
        let effects = press(&mut a, "wv");
        match effects.last() {
            Some(Effect::SpawnPane(id, spawn)) => {
                assert_eq!(*id, PaneId::for_test(3));
                assert_eq!(spawn.cwd, PathBuf::from(LAUNCH));
            }
            other => panic!("expected a spawn, got {other:?}"),
        }
    }

    // Spec: Refused below minimum.
    #[test]
    fn a_refused_split_is_a_no_op() {
        // 20 columns cannot hold two panes plus a separator; 4 rows neither.
        for (cols, rows, keys) in [(20, 25, "wv"), (80, 5, "wh")] {
            let mut a = launched(cols, rows);
            a.take_dirty();
            assert_eq!(press(&mut a, keys), vec![], "{keys}");
            assert_eq!(a.focused(), PaneId::FIRST, "{keys}");
            assert_eq!(a.input(), InputMode::Terminal, "{keys}");
        }
    }

    // Spec: Focus keys.
    #[test]
    fn focus_keys_move_to_the_geometric_neighbour() {
        let mut a = split_right();
        assert_eq!(press(&mut a, "h"), vec![]);
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.input(), InputMode::Terminal);
        press(&mut a, "l");
        assert_eq!(a.focused(), id2());
        let mut a = split_below();
        press(&mut a, "k");
        assert_eq!(a.focused(), PaneId::FIRST);
        press(&mut a, "j");
        assert_eq!(a.focused(), id2());
    }

    // Spec: Edge no-op.
    #[test]
    fn focus_at_an_edge_stays_put() {
        let mut a = split_right();
        for keys in ["l", "j", "k"] {
            assert_eq!(press(&mut a, keys), vec![], "{keys}");
            assert_eq!(a.focused(), id2(), "{keys}");
            assert_eq!(a.input(), InputMode::Terminal, "{keys}");
        }
    }

    // Spec: Input goes to the focused pane only.
    #[test]
    fn keys_and_paste_go_to_the_focused_pane_only() {
        let mut a = split_right();
        assert_eq!(
            a.update(key('x')),
            vec![Effect::WritePty(id2(), b"x".to_vec())]
        );
        assert_eq!(
            a.update(AppEvent::Paste("p".into())),
            vec![Effect::WritePty(id2(), b"p".to_vec())]
        );
        press(&mut a, "h");
        assert_eq!(
            a.update(key('x')),
            vec![Effect::WritePty(PaneId::FIRST, b"x".to_vec())]
        );
    }

    // Spec: Only changed panes resized; Unaffected pane untouched.
    #[test]
    fn a_host_resize_resizes_only_the_panes_whose_size_changed() {
        let mut a = split_below();
        let effects = a.update(AppEvent::Resize { cols: 80, rows: 26 });
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(13, 80))]);
        assert_eq!(a.update(AppEvent::Resize { cols: 80, rows: 26 }), vec![]);
    }

    #[test]
    fn a_host_resize_resizes_every_pane_that_changed() {
        let mut a = split_right();
        let effects = a.update(AppEvent::Resize {
            cols: 100,
            rows: 40,
        });
        let sizes: Vec<_> = effects
            .iter()
            .map(|e| match e {
                Effect::ResizePty(id, size) => (*id, size.rows, size.cols),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(sizes, vec![(PaneId::FIRST, 39, 48), (id2(), 39, 51)]);
    }

    // Spec: Stale events dropped; events route to their own pane.
    #[test]
    fn pty_output_is_routed_to_its_own_pane() {
        let mut a = split_right();
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"a".to_vec()),
        ));
        a.update(AppEvent::Pty(id2(), PtyEvent::Output(b"b".to_vec())));
        assert_eq!(a.pane(PaneId::FIRST).unwrap().cell(0, 0).unwrap().text, "a");
        assert_eq!(a.pane(id2()).unwrap().cell(0, 0).unwrap().text, "b");
    }

    #[test]
    fn events_for_unknown_panes_are_still_dropped_with_several_panes() {
        let mut a = split_right();
        a.take_dirty();
        let unknown = PaneId::for_test(9);
        assert_eq!(
            a.update(AppEvent::Pty(unknown, PtyEvent::Output(b"x".to_vec()))),
            vec![]
        );
        assert_eq!(a.update(AppEvent::Cwd(unknown, "/x".into())), vec![]);
        assert!(!a.take_dirty());
    }

    #[test]
    fn the_cwd_label_follows_the_focused_pane() {
        let mut a = split_right();
        a.update(AppEvent::Cwd(PaneId::FIRST, "/a".into()));
        assert_eq!(a.cwd_label(), "");
        a.update(AppEvent::Cwd(id2(), "/b".into()));
        assert_eq!(a.cwd_label(), "/b");
        press(&mut a, "h");
        assert_eq!(a.cwd_label(), "/a");
    }
    fn exited(id: PaneId) -> AppEvent {
        AppEvent::Pty(id, PtyEvent::Exited)
    }

    fn id3() -> PaneId {
        PaneId::for_test(3)
    }

    /// Left pane 1, top-right pane 2, bottom-right pane 3 (focused).
    fn three_panes() -> App {
        let mut a = split_right();
        press(&mut a, "wh");
        a
    }

    // Spec: Close pane confirmed; Last pane prompts quit.
    #[test]
    fn close_pane_asks_then_y_closes_the_focused_pane() {
        let mut a = split_right();
        press(&mut a, "wq");
        assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
        assert_eq!(a.input().label(), "Close pane? (y/n)");
        let effects = a.update(key('y'));
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 80)),
                Effect::ClosePane(id2())
            ]
        );
        assert_eq!(
            (a.focused(), a.input()),
            (PaneId::FIRST, InputMode::Terminal)
        );
        assert!(a.pane(id2()).is_none());
        let mut one = launched(80, 25);
        press(&mut one, "wq");
        assert_eq!(one.input(), InputMode::Confirm(Confirm::Quit));
        assert_eq!(one.update(key('y')), vec![Effect::Quit]);
    }

    // Spec: Close pane declined; Confirm is strict lowercase y.
    #[test]
    fn close_pane_is_declined_by_anything_but_a_plain_y() {
        for decline in [key('n'), esc(), key('x'), key('Y')] {
            let mut a = split_right();
            press(&mut a, "wq");
            assert_eq!(a.update(decline.clone()), vec![], "{decline:?}");
            assert_eq!(a.input(), InputMode::Terminal);
            assert!(a.pane(id2()).is_some());
        }
    }

    // Spec: Only tab prompts quit.
    #[test]
    fn close_tab_on_the_only_tab_asks_to_quit() {
        let mut a = launched(80, 25);
        press(&mut a, "tc");
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
    }

    // Spec: One of two shells exits; sibling expands.
    #[test]
    fn an_unfocused_shell_exit_collapses_its_pane_and_keeps_focus() {
        let mut a = split_right();
        let effects = a.update(exited(PaneId::FIRST));
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 80))]);
        assert_eq!(a.focused(), id2());
        assert!(a.pane(PaneId::FIRST).is_none());
    }

    // Spec: focus goes to the pane covering the closed pane's top-left.
    #[test]
    fn a_focused_shell_exit_focuses_the_pane_covering_its_top_left() {
        let mut a = three_panes();
        assert_eq!(
            a.update(exited(id3())),
            vec![Effect::ResizePty(id2(), sized(24, 40))]
        );
        assert_eq!(a.focused(), id2());
        press(&mut a, "h");
        let effects = a.update(exited(PaneId::FIRST));
        assert!(!effects.contains(&Effect::Quit));
        assert_eq!(a.focused(), id2());
    }

    // Spec: Last shell exits.
    #[test]
    fn the_last_shell_exiting_quits() {
        let mut a = split_right();
        a.update(exited(PaneId::FIRST));
        assert_eq!(a.update(exited(id2())), vec![Effect::Quit]);
    }

    // Spec: Removal cancels the prompt.
    #[test]
    fn any_removal_cancels_a_pending_confirmation() {
        for victim in [PaneId::FIRST, id2()] {
            let mut a = split_right();
            press(&mut a, "wq");
            a.update(exited(victim));
            assert_eq!(a.input(), InputMode::Terminal, "{victim:?}");
            let survivor = a.focused();
            assert_eq!(
                a.update(key('y')),
                vec![Effect::WritePty(survivor, b"y".to_vec())]
            );
        }
    }

    fn scrolled_split() -> App {
        let mut a = split_right();
        for id in [PaneId::FIRST, id2()] {
            for i in 0..60 {
                let line = format!("l{i}\r\n").into_bytes();
                a.update(AppEvent::Pty(id, PtyEvent::Output(line)));
            }
        }
        a.update(ctrl_space());
        a.update(key('['));
        press_n(&mut a, 'k', 24);
        a
    }

    // Spec: Focused pane exits while in COPY; Pane close in COPY.
    #[test]
    fn the_focused_pane_exiting_in_copy_returns_to_a_live_terminal() {
        let mut a = scrolled_split();
        assert!(is_copy(&a));
        a.update(exited(id2()));
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.focused_pane().scrollback_offset(), 0);
    }

    // Spec: Offsets are independent; Other panes keep running; Keys act on the focused pane.
    #[test]
    fn copy_is_per_pane_and_other_panes_keep_running() {
        let mut a = scrolled_split();
        assert_eq!(a.pane(PaneId::FIRST).unwrap().scrollback_offset(), 0);
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"live".to_vec()),
        ));
        assert_eq!(a.pane(PaneId::FIRST).unwrap().cell(0, 0).unwrap().text, "l");
        a.update(key('k'));
        assert_eq!(a.pane(PaneId::FIRST).unwrap().scrollback_offset(), 0);
        assert_eq!(a.pane(id2()).unwrap().scrollback_offset(), 2);
        // Removing another pane keeps COPY when the focus does not move.
        a.update(exited(PaneId::FIRST));
        assert!(is_copy(&a));
    }

    // Spec: Focus change / removal that keeps focus, in RESIZE.
    #[test]
    fn resize_ends_when_the_focus_moves_but_not_when_it_stays() {
        let mut a = three_panes();
        press(&mut a, "wr");
        assert_eq!(a.input(), InputMode::Resize);
        a.update(exited(PaneId::FIRST));
        assert_eq!(a.input(), InputMode::Resize);
        a.update(exited(id3()));
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // Spec: Failed split removes the pane.
    #[test]
    fn a_failed_split_removes_the_pane_and_restores_focus() {
        let mut a = split_right();
        let effects = a.update(AppEvent::SpawnFailed(id2(), "boom".into()));
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        assert_eq!(a.focused(), PaneId::FIRST);
        assert!(a.pane(id2()).is_none());
        assert_eq!(a.notice(), Some("spawn failed: boom"));
        assert_eq!(a.status_path(80), "spawn failed: boom");
        // A failed pane that is not focused leaves the focus alone.
        let mut b = three_panes();
        b.update(AppEvent::SpawnFailed(id2(), "x".into()));
        assert_eq!(b.focused(), id3());
    }

    // Spec: Notice clears on next key; a newer notice replaces an older one.
    #[test]
    fn the_notice_lasts_until_the_next_press_or_repeat() {
        let mut a = three_panes();
        a.update(AppEvent::SpawnFailed(id2(), "a".into()));
        a.update(AppEvent::SpawnFailed(id3(), "b".into()));
        assert_eq!(a.notice(), Some("spawn failed: b"));
        a.update(kinded(
            KeyCode::Char('x'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        ));
        assert_eq!(a.notice(), Some("spawn failed: b"));
        a.update(key('x'));
        assert_eq!(a.notice(), None);
        a.update(AppEvent::SpawnFailed(id2(), "c".into()));
        a.update(repeat('x'));
        assert_eq!(a.notice(), None);
    }

    #[test]
    fn a_failed_spawn_for_the_only_pane_quits() {
        let mut a = launched(80, 25);
        assert_eq!(
            a.update(AppEvent::SpawnFailed(PaneId::FIRST, "no".into())),
            vec![Effect::Quit]
        );
    }

    // A refused split must leave no trace: ids are never reused, but the
    // consumed id is the only side effect.
    #[test]
    fn a_refused_split_leaves_the_tree_and_panes_unchanged() {
        let mut a = launched(20, 25);
        press(&mut a, "wv");
        assert_eq!(a.tab().tree, Node::Leaf(PaneId::FIRST));
        assert_eq!(a.panes.len(), 1);
        a.update(AppEvent::Resize { cols: 80, rows: 25 });
        press(&mut a, "wv");
        assert_eq!(a.focused(), id3());
    }

    const ROOT_HINT: &str =
        "w window · t tab · g go · b buffer · [ copy · m menu · c chat · n note · q quit";
    const WINDOW_HINT: &str = "v split right · h split below · q close · r resize · z zoom";

    // Spec: Root hint in PREFIX; Group hint; Hint gone after the group resolves.
    #[test]
    fn the_path_segment_shows_the_root_then_the_group_hint_then_the_cwd() {
        let mut a = app().with_env(None, None, "/work".into());
        assert_eq!(a.status_path(200), "/work");
        a.update(ctrl_space());
        assert_eq!(a.status_path(200), ROOT_HINT);
        a.update(key('w'));
        assert_eq!(a.status_path(200), WINDOW_HINT);
        // A new pane has no cwd yet, so resolve with Esc to keep the focus.
        a.update(esc());
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.status_path(200), "/work");
    }

    // Spec: Root hint clipped and cleared; Hint clipped by whole entries.
    #[test]
    fn the_hint_is_clipped_by_whole_entries_to_the_budget() {
        let mut a = in_prefix().with_env(None, None, "/work".into());
        assert_eq!(a.status_path(30), "w window · t tab · g go · …");
        a.update(key('w'));
        assert_eq!(a.status_path(30), "v split right · …");
        // Not even one entry fits: just the ellipsis, then nothing; never the cwd.
        assert_eq!(a.status_path(2), "…");
        assert_eq!(a.status_path(0), "");
        a.update(esc());
        assert_eq!(a.status_path(2), "/work");
    }

    // Spec: Notice shown. ADR 30: notice > hint > cwd.
    #[test]
    fn a_notice_wins_over_the_hint() {
        let mut a = split_right();
        a.update(ctrl_space());
        a.update(AppEvent::SpawnFailed(id2(), "late".into()));
        assert_eq!(a.input(), InputMode::Prefix);
        assert_eq!(a.status_path(200), "spawn failed: late");
    }

    // Spec: COPY, RESIZE and prompts show the cwd, not a hint.
    #[test]
    fn modes_without_a_hint_show_the_cwd() {
        let mut a = split_right().with_env(None, None, "/work".into());
        a.update(ctrl_space());
        a.update(key('w'));
        a.update(key('q'));
        assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
        assert_eq!(a.status_path(200), "/work");
    }

    // --- RESIZE mode (S7) --------------------------------------------------

    fn in_resize(mut a: App) -> App {
        press(&mut a, "wr");
        a
    }

    /// Two panes, left 39 and right 40 wide; the focus is on the right one.
    fn resizing() -> App {
        in_resize(split_right())
    }

    // Spec: Sticky (entering RESIZE emits nothing).
    #[test]
    fn w_r_enters_resize_without_effects() {
        let mut a = split_right();
        assert_eq!(press(&mut a, "wr"), vec![]);
        assert_eq!(a.input(), InputMode::Resize);
    }

    // Spec: Sticky; Border moves one cell (both panes told, in tile order).
    #[test]
    fn h_and_l_move_the_border_and_tell_both_panes() {
        let mut a = resizing();
        assert_eq!(
            a.update(key('l')),
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 40)),
                Effect::ResizePty(id2(), sized(24, 39)),
            ]
        );
        assert_eq!(
            a.update(key('h')),
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 39)),
                Effect::ResizePty(id2(), sized(24, 40)),
            ]
        );
        assert_eq!(a.update(key('h')).len(), 2);
        assert_eq!(a.tiling().panes[0].1.width, 38);
    }

    #[test]
    fn j_and_k_move_a_stacked_border() {
        let mut a = in_resize(split_below());
        let before = a.tiling().panes[0].1.height;
        assert_eq!(a.update(key('k')).len(), 2);
        assert_eq!(a.tiling().panes[0].1.height, before - 1);
        assert_eq!(a.update(key('j')).len(), 2);
        assert_eq!(a.tiling().panes[0].1.height, before);
    }

    // Spec: Sticky until Esc.
    #[test]
    fn resize_stays_until_esc_across_many_steps() {
        let mut a = resizing();
        for c in "hhlkjhl".chars() {
            a.update(key(c));
            assert_eq!(a.input(), InputMode::Resize, "after {c}");
        }
    }

    // Spec: Repeat allowed.
    #[test]
    fn repeat_steps_like_press_in_resize() {
        let mut a = resizing();
        assert_eq!(a.update(repeat('l')).len(), 2);
        assert_eq!(a.update(repeat('l')).len(), 2);
        assert_eq!(a.tiling().panes[0].1.width, 41);
        assert_eq!(a.input(), InputMode::Resize);
    }

    // Spec: Esc exits.
    #[test]
    fn esc_returns_to_terminal_without_effects() {
        let mut a = resizing();
        assert_eq!(a.update(esc()), vec![]);
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // Spec: Keys swallowed (including Ctrl+Space and unknown keys).
    #[test]
    fn other_keys_and_ctrl_space_are_swallowed_and_resize_stays() {
        let mut a = resizing();
        let swallowed = [
            key('x'),
            key('H'),
            key('w'),
            key('q'),
            ctrl_space(),
            kinded(KeyCode::Enter, KeyModifiers::NONE, KeyEventKind::Press),
            kinded(
                KeyCode::Char('l'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
            ),
        ];
        for event in swallowed {
            assert_eq!(a.update(event.clone()), vec![], "{event:?}");
            assert_eq!(a.input(), InputMode::Resize, "{event:?}");
        }
        assert_eq!(a.tiling().panes[0].1.width, 39);
    }

    #[test]
    fn release_is_ignored_in_resize() {
        let mut a = resizing();
        let up = kinded(
            KeyCode::Char('l'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
        );
        assert_eq!(a.update(up), vec![]);
        assert_eq!(a.tiling().panes[0].1.width, 39);
        assert_eq!(a.input(), InputMode::Resize);
    }

    // Spec: a step with no border on that axis emits nothing.
    #[test]
    fn a_step_without_a_border_on_that_axis_emits_nothing() {
        let mut a = in_resize(split_below());
        assert_eq!(a.update(key('h')), vec![]);
        assert_eq!(a.update(key('l')), vec![]);
        assert_eq!(a.input(), InputMode::Resize);
    }

    // Spec: Single pane RESIZE.
    #[test]
    fn resize_with_a_single_pane_is_allowed_and_a_no_op() {
        let mut a = in_resize(launched(80, 25));
        assert_eq!(a.input(), InputMode::Resize);
        for c in "hjkl".chars() {
            assert_eq!(a.update(key(c)), vec![]);
        }
        assert_eq!(a.input(), InputMode::Resize);
        a.update(esc());
        assert_eq!(a.input(), InputMode::Terminal);
    }

    #[test]
    fn a_step_marks_the_screen_dirty() {
        let mut a = resizing();
        a.take_dirty();
        a.update(key('l'));
        assert!(a.take_dirty());
    }

    // --- Zoom (S7) ---------------------------------------------------------

    fn body(a: &App) -> crate::core::layout::Rect {
        a.screen().body
    }

    // Spec: Zoom and restore; Zoom resizes only the zoomed pane.
    #[test]
    fn w_z_zooms_the_focused_pane_over_the_whole_body() {
        let mut a = split_right();
        let effects = press(&mut a, "wz");
        assert!(a.zoomed());
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 80))]);
        let tiling = a.tiling();
        assert_eq!(tiling.panes, vec![(id2(), body(&a))]);
        assert_eq!(tiling.separators, vec![]);
    }

    #[test]
    fn zooming_twice_restores_the_layout_and_the_pane_size() {
        let mut a = split_right();
        let before = a.tiling();
        press(&mut a, "wz");
        let effects = press(&mut a, "wz");
        assert!(!a.zoomed());
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 40))]);
        assert_eq!(a.tiling(), before);
    }

    #[test]
    fn a_host_resize_while_zoomed_resizes_only_the_zoomed_pane_until_unzoom() {
        let mut a = split_right();
        press(&mut a, "wz");
        let effects = a.update(AppEvent::Resize { cols: 90, rows: 25 });
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 90))]);
        let effects = press(&mut a, "wz");
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 43)),
                Effect::ResizePty(id2(), sized(24, 46)),
            ]
        );
    }

    #[test]
    fn zooming_a_single_pane_changes_no_size() {
        let mut a = launched(80, 25);
        assert_eq!(press(&mut a, "wz"), vec![]);
        assert!(a.zoomed());
        assert_eq!(press(&mut a, "wz"), vec![]);
        assert!(!a.zoomed());
    }

    // Spec: Split while zoomed.
    #[test]
    fn a_split_while_zoomed_unzooms_first_and_then_splits() {
        let mut a = split_right();
        press(&mut a, "wz");
        let effects = press(&mut a, "wh");
        assert!(!a.zoomed());
        assert_eq!(a.tiling().panes.len(), 3);
        assert!(effects.iter().any(|e| matches!(e, Effect::SpawnPane(..))));
    }

    #[test]
    fn a_refused_split_while_zoomed_still_unzooms() {
        let mut a = launched(20, 25);
        press(&mut a, "wz");
        let effects = press(&mut a, "wv");
        assert!(!a.zoomed());
        assert_eq!(a.tiling().panes.len(), 1);
        assert!(!effects.iter().any(|e| matches!(e, Effect::SpawnPane(..))));
    }

    // Spec: Focus change while zoomed.
    #[test]
    fn a_focus_key_while_zoomed_unzooms_and_moves_to_the_neighbour() {
        let mut a = split_right();
        press(&mut a, "wz");
        let effects = press(&mut a, "h");
        assert!(!a.zoomed());
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 40))]);
    }

    // Spec: RESIZE while zoomed.
    #[test]
    fn entering_resize_while_zoomed_unzooms_first() {
        let mut a = split_right();
        press(&mut a, "wz");
        let effects = press(&mut a, "wr");
        assert!(!a.zoomed());
        assert_eq!(a.input(), InputMode::Resize);
        assert_eq!(effects, vec![Effect::ResizePty(id2(), sized(24, 40))]);
    }

    // Spec: any pane removal while zoomed unzooms first.
    #[test]
    fn removing_a_pane_while_zoomed_unzooms() {
        let mut a = three_panes();
        press(&mut a, "wz");
        a.update(exited(PaneId::FIRST));
        assert!(!a.zoomed());
        assert_eq!(a.tiling().panes.len(), 2);
        let mut b = three_panes();
        press(&mut b, "wz");
        press(&mut b, "wq");
        b.update(key('y'));
        assert!(!b.zoomed());
        assert_eq!(b.tiling().panes.len(), 2);
    }

    #[test]
    fn a_zoom_toggle_marks_the_screen_dirty() {
        let mut a = split_right();
        a.take_dirty();
        press(&mut a, "wz");
        assert!(a.take_dirty());
    }

    // --- S8a: tabs ---

    /// `n` tabs, the last one active; tab k holds pane k.
    fn tabs(n: usize) -> App {
        let mut a = launched(80, 25);
        for _ in 1..n {
            press(&mut a, "tn");
        }
        a
    }

    fn pid(n: u32) -> PaneId {
        PaneId::for_test(n)
    }

    // Spec: New tab; Hidden tabs stay sized.
    #[test]
    fn new_tab_is_appended_activated_and_spawns_in_the_focused_cwd() {
        let mut a = launched(80, 25);
        a.update(AppEvent::Cwd(PaneId::FIRST, "/tmp".into()));
        let effects = press(&mut a, "tn");
        assert_eq!((a.tab_count(), a.active_tab()), (2, 1));
        assert_eq!(a.focused(), id2());
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(23, 80)),
                Effect::SpawnPane(id2(), spec("/tmp", sized(23, 80))),
            ]
        );
    }

    // Spec: Unknown cwd falls back to the launch cwd.
    #[test]
    fn new_tab_falls_back_to_the_launch_cwd() {
        let mut a = tabs(1);
        let effects = press(&mut a, "tn");
        assert!(effects.contains(&Effect::SpawnPane(id2(), spec(LAUNCH, sized(23, 80)))));
    }

    // Spec: New tab is appended.
    #[test]
    fn a_new_tab_never_shifts_the_numbers() {
        let mut a = tabs(3);
        press(&mut a, "b1");
        press(&mut a, "tn");
        assert_eq!((a.tab_count(), a.active_tab()), (4, 3));
        for (keys, pane) in [("b1", 1), ("b2", 2), ("b3", 3), ("b4", 4)] {
            press(&mut a, keys);
            assert_eq!(a.focused(), pid(pane), "{keys}");
        }
    }

    // Spec: Close tab confirmed.
    #[test]
    fn close_tab_asks_then_y_closes_the_tab_and_its_panes() {
        let mut a = tabs(2);
        press(&mut a, "wv");
        press(&mut a, "tc");
        assert_eq!(a.input(), InputMode::Confirm(Confirm::CloseTab));
        let effects = a.update(key('y'));
        assert_eq!((a.tab_count(), a.active_tab()), (1, 0));
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 80)),
                Effect::ClosePane(id2()),
                Effect::ClosePane(id3()),
            ]
        );
        assert!(a.pane(id2()).is_none() && a.pane(id3()).is_none());
    }

    #[test]
    fn close_tab_prompt_reads_close_tab() {
        assert_eq!(
            InputMode::Confirm(Confirm::CloseTab).label(),
            "Close tab? (y/n)"
        );
    }

    // Spec: Next tab becomes active; closing the last tab picks the new last.
    #[test]
    fn closing_a_tab_activates_the_one_that_takes_its_index() {
        let mut a = tabs(3);
        press(&mut a, "b2");
        press(&mut a, "tc");
        a.update(key('y'));
        assert_eq!((a.tab_count(), a.active_tab()), (2, 1));
        assert_eq!(a.focused(), pid(3));
        press(&mut a, "tc");
        a.update(key('y'));
        assert_eq!((a.tab_count(), a.active_tab()), (1, 0));
        assert_eq!(a.focused(), PaneId::FIRST);
    }

    // Spec: Close tab declined.
    #[test]
    fn close_tab_is_declined_by_anything_but_a_plain_y() {
        for decline in [key('n'), esc(), key('Y')] {
            let mut a = tabs(2);
            press(&mut a, "tc");
            assert_eq!(a.update(decline.clone()), vec![], "{decline:?}");
            assert_eq!((a.tab_count(), a.input()), (2, InputMode::Terminal));
        }
    }

    // Spec: Close the only tab quits.
    #[test]
    fn closing_the_only_tab_quits() {
        let mut a = tabs(1);
        press(&mut a, "tc");
        assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
        assert_eq!(a.update(key('y')), vec![Effect::Quit]);
    }

    // Spec: Next wraps; Previous wraps.
    #[test]
    fn next_and_previous_tab_wrap_around() {
        let mut a = tabs(3);
        press(&mut a, "gb");
        assert_eq!(a.active_tab(), 0);
        press(&mut a, "gB");
        assert_eq!(a.active_tab(), 2);
        press(&mut a, "gB");
        assert_eq!(a.active_tab(), 1);
        assert_eq!(a.input(), InputMode::Terminal);
    }

    // Spec: Go to tab N; Missing tab is a no-op.
    #[test]
    fn goto_selects_the_tab_and_ignores_a_missing_one() {
        let mut a = tabs(3);
        press(&mut a, "b2");
        assert_eq!(a.active_tab(), 1);
        press(&mut a, "b9");
        assert_eq!((a.active_tab(), a.input()), (1, InputMode::Terminal));
    }

    // Spec: Single tab navigation.
    #[test]
    fn navigation_with_one_tab_changes_nothing() {
        let mut a = tabs(1);
        for keys in ["gb", "gB", "b1", "b2"] {
            assert_eq!(press(&mut a, keys), vec![], "{keys}");
            assert_eq!((a.active_tab(), a.input()), (0, InputMode::Terminal));
        }
    }

    // Spec: State preserved (layout, focus and zoom per tab).
    #[test]
    fn each_tab_keeps_its_layout_focus_and_zoom() {
        let mut a = split_right();
        press(&mut a, "wz");
        press(&mut a, "tn");
        assert!(!a.zoomed());
        assert_eq!(a.tiling().panes.len(), 1);
        press(&mut a, "b1");
        assert_eq!(a.focused(), id2());
        assert!(a.zoomed());
        press(&mut a, "wz");
        assert_eq!(a.tiling().panes.len(), 2);
    }

    // Spec: Background output.
    #[test]
    fn output_for_a_background_tab_is_parsed() {
        let mut a = tabs(2);
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"x".to_vec()),
        ));
        press(&mut a, "b1");
        assert_eq!(a.focused_pane().cell(0, 0).unwrap().text, "x");
    }

    // Spec: Inactive tab removal keeps the active tab.
    #[test]
    fn an_inactive_tab_closing_keeps_the_active_tab() {
        let mut a = tabs(3);
        a.update(exited(PaneId::FIRST));
        assert_eq!((a.tab_count(), a.active_tab()), (2, 1));
        assert_eq!(a.focused(), pid(3));
        let mut b = tabs(3);
        press(&mut b, "b1");
        b.update(exited(id2()));
        assert_eq!((b.tab_count(), b.active_tab()), (2, 0));
        assert_eq!(b.focused(), PaneId::FIRST);
    }

    // Spec: Last pane of a tab with sibling tabs; Bar disappears on close.
    #[test]
    fn the_last_pane_of_a_tab_closes_the_tab_without_quitting() {
        let mut a = tabs(2);
        let effects = a.update(exited(id2()));
        assert_eq!((a.tab_count(), a.active_tab()), (1, 0));
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(a.screen().body.height, 24);
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
    }

    // Spec: Last shell exits.
    #[test]
    fn the_last_pane_of_the_last_tab_quits() {
        let mut a = tabs(1);
        assert_eq!(a.update(exited(PaneId::FIRST)), vec![Effect::Quit]);
    }

    // Spec: Tab switch in RESIZE; Tab switch exits COPY.
    #[test]
    fn a_tab_change_exits_resize_and_copy() {
        let mut a = tabs(2);
        press(&mut a, "wr");
        assert_eq!(a.input(), InputMode::Resize);
        a.update(exited(id2()));
        assert_eq!(a.input(), InputMode::Terminal);
        let mut b = tabs(2);
        press(&mut b, "[");
        assert!(matches!(b.input(), InputMode::Copy(_)));
        b.update(exited(id2()));
        assert_eq!(b.input(), InputMode::Terminal);
    }

    // Spec: Failed new tab.
    #[test]
    fn a_failed_new_tab_is_removed_and_the_previous_tab_stays() {
        let mut a = tabs(1);
        press(&mut a, "tn");
        let effects = a.update(AppEvent::SpawnFailed(id2(), "boom".into()));
        assert_eq!((a.tab_count(), a.active_tab()), (1, 0));
        assert_eq!(a.focused(), PaneId::FIRST);
        assert_eq!(a.notice(), Some("spawn failed: boom"));
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        let mut b = tabs(3);
        b.update(AppEvent::SpawnFailed(pid(3), "x".into()));
        assert_eq!((b.tab_count(), b.active_tab()), (2, 1));
    }

    // Spec: Body math.
    #[test]
    fn the_body_starts_below_the_tab_bar_when_there_are_several_tabs() {
        let mut a = tabs(1);
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(
            a.screen().body,
            Rect {
                x: 0,
                y: 0,
                width: 80,
                height: 24
            }
        );
        press(&mut a, "tn");
        let bar = Rect {
            x: 0,
            y: 0,
            width: 80,
            height: 1,
        };
        assert_eq!(a.screen().tab_bar, Some(bar));
        assert_eq!(
            a.screen().body,
            Rect {
                x: 0,
                y: 1,
                width: 80,
                height: 23
            }
        );
    }

    // Spec: Resize touches panes of every tab.
    #[test]
    fn a_host_resize_resizes_the_panes_of_every_tab() {
        let mut a = tabs(2);
        let effects = a.update(AppEvent::Resize {
            cols: 100,
            rows: 30,
        });
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(28, 100)),
                Effect::ResizePty(id2(), sized(28, 100)),
            ]
        );
    }

    // Spec: Last pane of one of two tabs prompts close pane.
    #[test]
    fn the_last_pane_of_one_of_two_tabs_asks_to_close_the_pane() {
        let mut a = tabs(2);
        press(&mut a, "wq");
        assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
        let effects = a.update(key('y'));
        assert_eq!((a.tab_count(), a.active_tab()), (1, 0));
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 80)),
                Effect::ClosePane(id2())
            ]
        );
    }

    fn output(n: u32) -> AppEvent {
        AppEvent::Pty(pid(n), PtyEvent::Output(b"zz".to_vec()))
    }

    // Spec: Close tab confirmed; only live panes get a ClosePane.
    #[test]
    fn closing_a_tab_with_an_exited_pane_closes_only_the_live_panes() {
        let mut a = tabs(2);
        press(&mut a, "wv");
        a.update(exited(pid(2)));
        press(&mut a, "tc");
        let effects = a.update(key('y'));
        let closed: Vec<_> = effects
            .iter()
            .filter(|e| matches!(e, Effect::ClosePane(_)))
            .collect();
        assert_eq!(closed, vec![&Effect::ClosePane(id3())]);
    }

    // A prompt is cancelled by a removal, in any tab.
    #[test]
    fn a_pending_confirm_is_cancelled_when_a_pane_of_an_inactive_tab_exits() {
        for keys in ["tc", "wq"] {
            let mut a = tabs(3);
            press(&mut a, keys);
            assert!(matches!(a.input(), InputMode::Confirm(_)), "{keys}");
            a.update(exited(pid(1)));
            assert_eq!(a.input(), InputMode::Terminal, "{keys}");
            let count = a.tab_count();
            let effects = a.update(key('y'));
            assert_eq!(a.tab_count(), count, "{keys}");
            assert!(
                !effects.iter().any(|e| matches!(e, Effect::ClosePane(_))),
                "{keys}: {effects:?}"
            );
        }
    }

    // Hidden tabs are not on screen: their output must not redraw.
    #[test]
    fn output_of_a_pane_in_a_hidden_tab_does_not_mark_dirty() {
        let mut a = tabs(2);
        a.take_dirty();
        a.update(output(1));
        assert!(!a.take_dirty());
        a.update(output(2));
        assert!(a.take_dirty());
    }

    #[test]
    fn a_hidden_pane_still_receives_its_output() {
        let mut a = tabs(2);
        a.update(output(1));
        press(&mut a, "b1");
        assert_eq!(a.focused_pane().cell(0, 0).unwrap().text, "z");
    }

    // The tab label shows the focused pane's cwd, so its change redraws.
    #[test]
    fn a_cwd_change_in_a_hidden_tab_marks_dirty_while_the_bar_is_shown() {
        let mut a = tabs(2);
        a.take_dirty();
        a.update(AppEvent::Cwd(pid(1), "/tmp".into()));
        assert!(a.take_dirty());
        a.update(AppEvent::Cwd(pid(1), "/tmp".into()));
        assert!(!a.take_dirty());
    }

    // --- S8b: labels ---

    // Spec: Tab label.
    #[test]
    fn tab_labels_are_the_number_and_the_cwd_basename() {
        let mut a = tabs(2);
        a.update(AppEvent::Cwd(pid(1), "/home/u/proj".into()));
        a.update(AppEvent::Cwd(pid(2), "/tmp".into()));
        assert_eq!(a.tab_labels(), ["1 proj", "2 tmp"]);
        a.update(AppEvent::Cwd(pid(2), "/".into()));
        assert_eq!(a.tab_labels(), ["1 proj", "2 /"]);
    }

    // Spec: Label without cwd.
    #[test]
    fn a_tab_label_without_a_cwd_is_its_number() {
        let a = tabs(2);
        assert_eq!(a.tab_labels(), ["1 launch", "2"]);
    }

    #[test]
    fn a_tab_label_follows_the_focused_pane_of_that_tab() {
        let mut a = tabs(2);
        a.update(AppEvent::Cwd(pid(2), "/a".into()));
        press(&mut a, "wv");
        a.update(AppEvent::Cwd(pid(3), "/b".into()));
        assert_eq!(a.tab_labels(), ["1 launch", "2 b"]);
        press(&mut a, "h");
        assert_eq!(a.tab_labels(), ["1 launch", "2 a"]);
    }

    // Spec: Bar positions (screen geometry).
    fn configured(
        cols: u16,
        rows: u16,
        statusline: BarPosition,
        tabbar: BarPosition,
        n: usize,
    ) -> App {
        let config = Config {
            bars: BarPositions { statusline, tabbar },
            ..Config::default()
        };
        let mut a = launched(cols, rows).with_config(&config);
        for _ in 1..n {
            press(&mut a, "tn");
        }
        a
    }

    fn row_rect(y: u16) -> Rect {
        Rect {
            x: 0,
            y,
            width: 80,
            height: 1,
        }
    }

    fn body_rect(y: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y,
            width: 80,
            height,
        }
    }

    fn expect(a: &App, bar: Option<u16>, body: (u16, u16), status: u16) {
        let screen = a.screen();
        assert_eq!(screen.tab_bar, bar.map(row_rect), "tab bar");
        assert_eq!(screen.body, body_rect(body.0, body.1), "body");
        assert_eq!(screen.status, row_rect(status), "status");
    }

    #[test]
    fn one_tab_with_the_statusline_on_top_moves_the_body_down() {
        let a = configured(80, 25, BarPosition::Top, BarPosition::Top, 1);
        expect(&a, None, (1, 24), 0);
        let a = configured(80, 25, BarPosition::Bottom, BarPosition::Bottom, 1);
        expect(&a, None, (0, 24), 24);
    }

    #[test]
    fn several_tabs_in_the_four_position_combinations() {
        use BarPosition::{Bottom, Top};
        // Default: the bar on top, the statusline at the bottom.
        expect(&configured(80, 25, Bottom, Top, 2), Some(0), (1, 23), 24);
        // Both on top: the bar is outermost (row 0), the statusline next to the body.
        expect(&configured(80, 25, Top, Top, 2), Some(0), (2, 23), 1);
        // Both at the bottom: body, statusline, bar on the last row.
        expect(
            &configured(80, 25, Bottom, Bottom, 2),
            Some(24),
            (0, 23),
            23,
        );
        // One each, the other way round.
        expect(&configured(80, 25, Top, Bottom, 2), Some(24), (1, 23), 0);
    }

    #[test]
    fn closing_back_to_one_tab_drops_the_bar_in_any_position() {
        let mut a = configured(80, 25, BarPosition::Bottom, BarPosition::Bottom, 2);
        press(&mut a, "tc");
        a.update(key('y'));
        expect(&a, None, (0, 24), 24);
    }

    #[test]
    fn a_resize_keeps_the_configured_positions() {
        let mut a = configured(80, 25, BarPosition::Top, BarPosition::Bottom, 2);
        a.update(AppEvent::Resize {
            cols: 100,
            rows: 40,
        });
        let screen = a.screen();
        assert_eq!(screen.status.y, 0);
        assert_eq!(screen.tab_bar.map(|r| r.y), Some(39));
        assert_eq!((screen.body.y, screen.body.height), (1, 38));
    }

    #[test]
    fn positions_change_the_ptys_body_and_emit_no_resize_for_a_same_height_move() {
        // Statusline on top keeps the body height: the PTY size is unchanged.
        let a = configured(80, 25, BarPosition::Top, BarPosition::Top, 1);
        assert_eq!(a.focused_size(), sized(24, 80));
        // A bar on top and the statusline at the bottom shrinks the body by one.
        let b = configured(80, 25, BarPosition::Bottom, BarPosition::Top, 2);
        assert_eq!(b.focused_size(), sized(23, 80));
    }

    #[test]
    fn the_initial_spawn_uses_the_configured_body_size() {
        let a = configured(80, 25, BarPosition::Top, BarPosition::Top, 1);
        let (_, spec) = a.initial_spawn();
        assert_eq!(spec.size, sized(24, 80));
    }

    #[test]
    fn a_new_tab_under_a_configured_layout_resizes_every_pane_once() {
        let mut a = configured(80, 25, BarPosition::Bottom, BarPosition::Bottom, 1);
        let effects = press(&mut a, "tn");
        let resizes: Vec<_> = effects
            .iter()
            .filter(|e| matches!(e, Effect::ResizePty(..)))
            .collect();
        assert_eq!(resizes, [&Effect::ResizePty(PaneId::FIRST, sized(23, 80))]);
    }

    #[test]
    fn tiny_terminals_never_panic_in_any_combination() {
        use BarPosition::{Bottom, Top};
        for (s, t) in [(Top, Top), (Top, Bottom), (Bottom, Top), (Bottom, Bottom)] {
            for n in [1, 2] {
                for (cols, rows) in [(0, 0), (1, 1), (1, 2), (3, 3), (5, 4)] {
                    let a = configured(cols, rows, s, t, n);
                    let screen = a.screen();
                    assert!(screen.body.width >= 1 && screen.body.height >= 1);
                    assert!(a.focused_size().rows >= 1 && a.focused_size().cols >= 1);
                }
            }
        }
    }

    // Spec: Startup notice.
    #[test]
    fn a_startup_notice_shows_until_the_next_key() {
        let mut a = launched(80, 25).with_notice(Some("config: bad".into()));
        assert_eq!(a.notice(), Some("config: bad"));
        assert_eq!(a.status_path(80), "config: bad");
        a.update(key('x'));
        assert_eq!(a.notice(), None);
        let b = launched(80, 25).with_notice(None);
        assert_eq!(b.notice(), None);
    }

    // Spec: config-menu Open and close; modal-input MENU mode.
    fn open_menu(a: &mut App) -> Vec<Effect> {
        press(a, "m")
    }

    // Spec: modal-input `m` is in the table; Not from other modes.
    #[test]
    fn prefix_m_opens_the_menu_from_the_real_table() {
        let mut a = launched(80, 25);
        a.update(ctrl_space());
        assert_eq!(a.input(), InputMode::Prefix);
        a.update(key('m'));
        assert_eq!(a.input(), InputMode::Menu);
        assert!(a.menu().is_some());
    }

    #[test]
    fn m_does_not_open_the_menu_from_other_modes() {
        let mut modes = Vec::new();
        for keys in ["[", "wr", "q", "tx"] {
            let mut a = launched(80, 25);
            press(&mut a, "wv");
            press(&mut a, keys);
            modes.push(a);
        }
        let mut group = launched(80, 25);
        press(&mut group, "w");
        modes.push(group);
        for mut a in modes {
            let before = a.input();
            a.update(key('m'));
            assert_ne!(a.input(), InputMode::Menu, "from {before:?}");
            assert!(a.menu().is_none(), "from {before:?}");
        }
    }

    fn menu_app() -> App {
        let mut a = launched(80, 25);
        open_menu(&mut a);
        a
    }

    fn code(c: KeyCode) -> AppEvent {
        AppEvent::Key(KeyEvent::new(c, KeyModifiers::NONE))
    }

    fn kind(c: KeyCode, kind: KeyEventKind) -> AppEvent {
        let mut ev = KeyEvent::new(c, KeyModifiers::NONE);
        ev.kind = kind;
        AppEvent::Key(ev)
    }

    fn config_of(statusline: BarPosition, tabbar: BarPosition) -> Config {
        Config {
            bars: BarPositions { statusline, tabbar },
            ..Config::default()
        }
    }

    #[test]
    fn opening_the_menu_enters_menu_without_writing() {
        let mut a = launched(80, 25);
        a.sync_mouse();
        // The forced bar shrinks the body by one row: exactly one resize.
        let effects = open_menu(&mut a);
        assert_eq!(
            effects,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(23, 80)),
                Effect::DetectEngines
            ]
        );
        assert_eq!(a.input(), InputMode::Menu);
        assert!(a.menu().is_some());
    }

    #[test]
    fn esc_closes_the_menu_back_to_terminal() {
        let mut a = menu_app();
        let effects = a.update(esc());
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        assert_eq!(a.input(), InputMode::Terminal);
        assert!(a.menu().is_none());
    }

    #[test]
    fn reopening_starts_on_the_first_row_with_the_reverted_values() {
        let mut a = menu_app();
        a.update(key('j'));
        a.update(key('h'));
        a.update(esc());
        open_menu(&mut a);
        let rows = a.menu().unwrap().rows(&a.config);
        assert!(matches!(
            &rows[0],
            Row::Item {
                selected: true,
                value: Some(v),
                ..
            } if v == "bottom"
        ));
        assert!(matches!(
            &rows[1],
            Row::Item {
                selected: false,
                value: Some(v),
                ..
            } if v == "top"
        ));
    }

    // Spec: Open and close. A reopened menu starts on Settings, row 0, with
    // the tab and the per-tab cursors forgotten.
    #[test]
    fn reopening_starts_on_the_settings_tab_whatever_tab_was_left() {
        let mut a = menu_app();
        a.update(code(KeyCode::Tab));
        a.update(key('j'));
        a.update(key('j'));
        assert_eq!(a.menu().unwrap().active_tab(), 1);
        a.update(esc());
        open_menu(&mut a);
        let menu = a.menu().unwrap();
        assert_eq!(menu.active_tab(), 0);
        let rows = menu.rows(&a.config);
        assert!(matches!(
            &rows[0],
            Row::Item {
                label: "Statusline position",
                selected: true,
                ..
            }
        ));
        // The Models tab starts on its first row too: the old cursor is gone.
        a.update(code(KeyCode::Tab));
        let rows = a.menu().unwrap().rows(&a.config);
        assert!(matches!(
            &rows[0],
            Row::Item {
                label: "Set all tasks",
                selected: true,
                ..
            }
        ));
    }

    // Spec: config-menu Live preview and revert.
    fn body_y(a: &App) -> u16 {
        a.screen().body.y
    }

    #[test]
    fn cycling_the_statusline_moves_the_screen_live() {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        open_menu(&mut a);
        let panes_before = a.tiling().panes.len();
        // Same body height both ways, so no pane needs a new PTY size.
        assert_eq!(a.update(key('l')), vec![]);
        assert_eq!(a.screen().status.y, 1, "below the forced top tab bar");
        assert_eq!(body_y(&a), 2);
        assert!(a.tiling().panes.iter().all(|(_, rect)| rect.y == 2));
        assert_eq!(a.tiling().panes.len(), panes_before);
    }

    #[test]
    fn cycling_the_tab_bar_moves_it_live() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        open_menu(&mut a);
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(0));
        a.update(key('j'));
        assert_eq!(a.update(key('l')), vec![]);
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(24));
    }

    #[test]
    fn a_preview_emits_resize_only_for_panes_whose_size_changed() {
        // Every position change keeps the body height, so nothing resizes:
        // the diff in `relayout` is what keeps it that way.
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        open_menu(&mut a);
        for k in ['l', 'l', 'h'] {
            let effects = a.update(key(k));
            assert!(
                !effects.iter().any(|e| matches!(e, Effect::ResizePty(..))),
                "{effects:?}"
            );
        }
    }

    #[test]
    fn esc_restores_the_original_positions_and_relayouts() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        let before = a.screen();
        open_menu(&mut a);
        a.update(key('l'));
        a.update(key('j'));
        a.update(key('l'));
        assert_ne!(a.screen(), before);
        a.update(esc());
        assert_eq!(a.screen(), before);
        assert_eq!(a.config, Config::default());
    }

    #[test]
    fn an_external_edit_is_not_reloaded_because_the_app_never_reads_the_file() {
        // Characterization: `App` is pure, so Esc can only restore what it
        // captured at open, whatever the file says meanwhile.
        let start = config_of(BarPosition::Top, BarPosition::Bottom);
        let mut a = launched(80, 25).with_config(&start);
        open_menu(&mut a);
        a.update(key('l'));
        a.update(esc());
        assert_eq!(a.config, start);
    }

    // Spec: modal-input MENU mode; config-menu Input is swallowed.
    // Characterization: the swallow rules held from the moment the MENU
    // branch delegated to `MenuState`, so these pass at once.
    #[test]
    fn unlisted_keys_and_release_emit_nothing_and_stay_in_menu() {
        let ctrl = AppEvent::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL));
        let events = [
            key('x'),
            code(KeyCode::Tab),
            ctrl,
            kind(KeyCode::Char('l'), KeyEventKind::Release),
        ];
        for ev in events {
            let mut a = menu_app();
            assert_eq!(a.update(ev.clone()), vec![], "{ev:?}");
            assert_eq!(a.input(), InputMode::Menu, "{ev:?}");
            assert_eq!(a.config, Config::default(), "{ev:?}");
        }
    }

    #[test]
    fn paste_in_menu_writes_nothing() {
        let mut a = menu_app();
        assert_eq!(a.update(AppEvent::Paste("hi".into())), vec![]);
        assert_eq!(a.input(), InputMode::Menu);
    }

    // `repeat` comes from `key.kind` in `App::on_key` only.
    #[test]
    fn a_held_s_or_esc_does_nothing_but_a_held_j_moves() {
        for held in [KeyCode::Char('s'), KeyCode::Esc] {
            let mut a = menu_app();
            a.update(key('l'));
            assert_eq!(a.update(kind(held, KeyEventKind::Repeat)), vec![]);
            assert_eq!(a.input(), InputMode::Menu, "{held:?}");
            assert_eq!(a.config.bars.statusline, BarPosition::Top, "{held:?}");
        }
        let mut a = menu_app();
        a.update(kind(KeyCode::Char('j'), KeyEventKind::Repeat));
        a.update(key('l'));
        assert_eq!(
            a.config.bars.tabbar,
            BarPosition::Bottom,
            "j moved to row 2"
        );
    }

    // Spec: s with an unchanged draft closes without saving.
    #[test]
    fn s_with_an_unchanged_draft_closes_the_menu() {
        let mut a = menu_app();
        let effects = a.update(key('s'));
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        assert_eq!(a.input(), InputMode::Terminal);
        assert!(a.menu().is_none());
    }

    fn statusline_top_edit() -> ConfigEdit {
        ConfigEdit {
            table: "statusline",
            key: "position",
            value: "top".into(),
        }
    }

    // Spec: config-persistence Save on s.
    #[test]
    fn s_with_a_changed_draft_requests_a_save_and_keeps_the_menu_open() {
        let mut a = menu_app();
        a.update(key('l'));
        let effects = a.update(key('s'));
        assert_eq!(
            effects,
            vec![Effect::SaveConfig(vec![statusline_top_edit()])]
        );
        assert_eq!(a.input(), InputMode::Menu);
        assert!(a.menu().is_some());
        assert_eq!(a.config.bars.statusline, BarPosition::Top, "preview kept");
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(0), "forced bar kept");
    }

    #[test]
    fn a_second_s_while_the_save_is_out_is_ignored() {
        let mut a = menu_app();
        a.update(key('l'));
        let first = a.update(key('s'));
        let_go();
        let second = a.update(key('s'));
        assert_eq!(first, vec![Effect::SaveConfig(vec![statusline_top_edit()])]);
        // The draft is what was written: the menu waits for the answer.
        assert_eq!(second, vec![]);
    }

    // Spec: config-persistence Save closes.
    #[test]
    fn config_saved_closes_the_menu_and_keeps_the_draft() {
        let mut a = menu_app();
        a.update(key('l'));
        a.update(key('s'));
        let effects = a.update(AppEvent::ConfigSaved);
        assert_eq!(
            effects,
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        assert_eq!(a.input(), InputMode::Terminal);
        assert!(a.menu().is_none());
        assert_eq!(a.config.bars.statusline, BarPosition::Top, "draft kept");
        assert_eq!(a.screen().tab_bar, None, "the one-tab bar rule is back");
    }

    // Spec: config-persistence Write fails.
    #[test]
    fn config_save_failed_keeps_the_menu_the_draft_and_shows_the_error() {
        let mut a = menu_app();
        a.update(key('l'));
        a.update(key('s'));
        a.take_dirty();
        let effects = a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
        assert_eq!(effects, Vec::new());
        assert_eq!(a.input(), InputMode::Menu);
        assert_eq!(a.config.bars.statusline, BarPosition::Top, "preview kept");
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(0), "forced bar kept");
        assert_eq!(
            a.menu().and_then(MenuState::error),
            Some("save failed: disk full")
        );
        assert!(a.take_dirty(), "the footer needs a redraw");
    }

    // Spec: config-persistence Retry and cancel after failure.
    #[test]
    fn the_next_key_clears_the_error_and_a_retry_can_succeed() {
        let mut a = menu_app();
        a.update(key('l'));
        a.update(key('s'));
        a.update(AppEvent::ConfigSaveFailed("save failed: x".into()));
        let_go();
        let retry = a.update(key('s'));
        assert_eq!(a.menu().and_then(MenuState::error), None, "cleared");
        assert_eq!(retry, vec![Effect::SaveConfig(vec![statusline_top_edit()])]);
        a.update(AppEvent::ConfigSaved);
        assert_eq!(a.input(), InputMode::Terminal);
        assert_eq!(a.config.bars.statusline, BarPosition::Top);
    }

    #[test]
    fn esc_after_a_failed_save_reverts_to_the_original() {
        let mut a = menu_app();
        a.update(key('l'));
        a.update(key('s'));
        a.update(AppEvent::ConfigSaveFailed("save failed: x".into()));
        a.update(esc());
        assert_eq!(a.input(), InputMode::Terminal);
        assert!(a.menu().is_none());
        assert_eq!(a.config.bars.statusline, BarPosition::Bottom, "reverted");
    }

    // Spec: config-menu Events while open; save results with no menu are stale.
    #[test]
    fn save_results_with_no_menu_open_are_ignored() {
        for event in [
            AppEvent::ConfigSaved,
            AppEvent::ConfigSaveFailed("late".into()),
        ] {
            let mut a = launched(80, 25);
            a.take_dirty();
            let before = a.config;
            assert_eq!(a.update(event), Vec::new());
            assert_eq!(a.input(), InputMode::Terminal);
            assert!(a.menu().is_none());
            assert_eq!(a.config, before);
            assert!(!a.take_dirty());
        }
    }

    // Spec: tabs Bar forced with one tab; config-menu Esc reverts the one-tab bar.
    fn resizes(effects: &[Effect]) -> Vec<(PaneId, u16)> {
        effects
            .iter()
            .filter_map(|e| match e {
                Effect::ResizePty(id, size) => Some((*id, size.rows)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_menu_forces_a_tab_bar_with_one_tab() {
        let mut a = launched(80, 25);
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(a.screen().body.height, 24);
        let effects = open_menu(&mut a);
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(0));
        assert_eq!(a.screen().body.height, 23);
        assert_eq!(resizes(&effects), vec![(PaneId::FIRST, 23)]);
    }

    #[test]
    fn esc_and_s_hide_the_forced_bar_and_resize_back() {
        for close in [esc(), key('s')] {
            let mut a = menu_app();
            let effects = a.update(close);
            assert_eq!(a.screen().tab_bar, None);
            assert_eq!(a.screen().body.height, 24);
            assert_eq!(resizes(&effects), vec![(PaneId::FIRST, 24)]);
        }
    }

    #[test]
    fn with_two_panes_the_menu_resizes_each_pane_once_on_open_and_on_close() {
        let mut a = launched(80, 25);
        a.sync_mouse();
        press(&mut a, "wv");
        let id2 = id2();
        let opened = open_menu(&mut a);
        assert_eq!(
            opened,
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(23, 39)),
                Effect::ResizePty(id2, sized(23, 40)),
                Effect::DetectEngines,
            ]
        );
        assert_eq!(
            a.update(esc()),
            vec![
                Effect::ResizePty(PaneId::FIRST, sized(24, 39)),
                Effect::ResizePty(id2, sized(24, 40)),
            ]
        );
    }

    #[test]
    fn with_several_tabs_the_menu_never_resizes_for_the_bar() {
        let mut a = launched(80, 25);
        a.sync_mouse();
        press(&mut a, "tn");
        let bar = a.screen().tab_bar;
        assert_eq!(open_menu(&mut a), vec![Effect::DetectEngines]);
        assert_eq!(a.screen().tab_bar, bar);
        assert!(a.update(esc()).is_empty());
        assert_eq!(a.screen().tab_bar, bar);
    }

    #[test]
    fn a_preview_with_several_tabs_moves_the_bar_without_a_resize() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        open_menu(&mut a);
        a.update(key('j'));
        assert!(a.update(key('l')).is_empty());
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(24));
        assert!(a.update(esc()).is_empty());
    }

    #[test]
    fn a_preview_with_one_tab_keeps_the_forced_body_height() {
        let mut a = menu_app();
        for k in ['l', 'j', 'l', 'h'] {
            let effects = a.update(key(k));
            assert!(resizes(&effects).is_empty(), "{effects:?}");
            assert_eq!(a.screen().body.height, 23);
        }
    }

    #[test]
    fn a_host_resize_between_open_and_esc_keeps_the_forced_bar_then_reverts() {
        let mut a = menu_app();
        let effects = a.update(AppEvent::Resize {
            cols: 100,
            rows: 30,
        });
        assert_eq!(resizes(&effects), vec![(PaneId::FIRST, 28)]);
        assert_eq!(a.screen().body.height, 28);
        assert_eq!(a.input(), InputMode::Menu);
        let effects = a.update(esc());
        assert_eq!(resizes(&effects), vec![(PaneId::FIRST, 29)]);
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(a.focused_size(), sized(29, 100));
    }

    #[test]
    fn the_forced_bar_never_panics_on_tiny_terminals() {
        for cols in 0..6 {
            for rows in 0..6 {
                let mut a = launched(cols, rows);
                open_menu(&mut a);
                let body = a.screen().body;
                assert!(body.width >= 1 && body.height >= 1, "{cols}x{rows}");
                a.update(esc());
                assert!(a.screen().body.height >= 1, "{cols}x{rows}");
            }
        }
    }

    // Spec: config-menu Events while open; modal-input Focus change keeps MENU.
    fn assert_still_open(a: &App) {
        assert_eq!(a.input(), InputMode::Menu);
        assert!(a.menu().is_some());
    }

    #[test]
    fn pane_output_is_still_parsed_while_the_menu_is_open() {
        let mut a = menu_app();
        a.update(AppEvent::Pty(
            PaneId::FIRST,
            PtyEvent::Output(b"x".to_vec()),
        ));
        assert_eq!(a.focused_pane().cell(0, 0).unwrap().text, "x");
        assert_still_open(&a);
    }

    #[test]
    fn another_pane_exiting_keeps_the_menu_and_the_draft() {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        open_menu(&mut a);
        a.update(key('l'));
        a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
        assert_still_open(&a);
        assert_eq!(a.config.bars.statusline, BarPosition::Top, "draft kept");
        assert_eq!(a.focused(), id2());
        assert_eq!(a.screen().body.height, 23);
        assert_eq!(a.focused_size().rows, 23);
    }

    #[test]
    fn the_focused_pane_exiting_moves_the_focus_and_keeps_the_menu() {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        open_menu(&mut a);
        a.update(AppEvent::Pty(id2(), PtyEvent::Exited));
        assert_still_open(&a);
        assert_eq!(a.focused(), PaneId::FIRST);
    }

    #[test]
    fn a_background_tab_pane_exiting_keeps_the_menu_and_the_forced_bar() {
        let mut a = launched(80, 25);
        press(&mut a, "tn");
        open_menu(&mut a);
        // Closing the first tab leaves one tab: the bar stays because MENU is open.
        let effects = a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
        assert_still_open(&a);
        assert_eq!(a.tab_count(), 1);
        assert!(a.screen().tab_bar.is_some());
        assert_eq!(a.screen().body.height, 23);
        assert!(resizes(&effects).is_empty(), "{effects:?}");
        let effects = a.update(esc());
        assert_eq!(a.screen().tab_bar, None);
        assert_eq!(resizes(&effects), vec![(id2(), 24)]);
    }

    #[test]
    fn a_spawn_failure_keeps_the_menu_and_leaves_its_error_alone() {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        open_menu(&mut a);
        a.update(AppEvent::SpawnFailed(id2(), "boom".into()));
        assert_still_open(&a);
        assert_eq!(a.menu().unwrap().error(), None);
        assert_eq!(a.notice(), Some("spawn failed: boom"));
    }

    #[test]
    fn a_host_resize_keeps_the_menu_with_the_forced_bar_and_preview() {
        let mut a = menu_app();
        a.update(key('l'));
        a.update(AppEvent::Resize { cols: 60, rows: 20 });
        assert_still_open(&a);
        assert_eq!(a.screen().tab_bar.map(|r| r.y), Some(0));
        assert_eq!(a.screen().status.y, 1);
        assert_eq!(a.screen().body.y, 2);
        assert_eq!(a.screen().body.height, 18);
    }

    #[test]
    fn closing_the_last_pane_of_the_last_tab_quits_with_the_menu_open() {
        let mut a = menu_app();
        let effects = a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
        assert_eq!(effects, vec![Effect::Quit]);
        assert_still_open(&a);
    }

    fn detection(status: crate::core::ai::Status) -> Detection {
        use crate::core::ai::CATALOG;
        Detection {
            engines: CATALOG
                .iter()
                .map(|e| crate::core::ai::EngineState {
                    binary: None,
                    id: e.id,
                    status,
                    models: Vec::new(),
                    version: None,
                    model_labels: Vec::new(),
                    diagnostics: Default::default(),
                })
                .collect(),
            ..Default::default()
        }
    }

    fn texts(a: &App) -> Vec<String> {
        use crate::core::ai::{CATALOG, status_text};
        CATALOG
            .iter()
            .map(|e| status_text(a.engines(), e.id))
            .collect()
    }

    #[test]
    fn a_forced_detection_starts_when_idle_and_is_single_flight() {
        let mut a = app();
        assert_eq!(a.request_forced_detection(), vec![Effect::RedetectEngines]);
        assert_eq!(a.request_detection(), Vec::<Effect>::new());
    }

    #[test]
    fn a_refresh_during_a_normal_run_leads_to_exactly_one_forced_run_after_it() {
        use crate::core::ai::Status;
        let mut a = app();
        assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
        assert_eq!(a.request_forced_detection(), Vec::<Effect>::new());
        assert!(a.detecting_now(), "still refreshing while it waits");
        let first = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(first, vec![Effect::RedetectEngines]);
        assert!(a.detecting_now(), "the follow-up is in flight");
        let second = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(second, Vec::<Effect>::new(), "and no third run");
        assert!(!a.detecting_now());
    }

    #[test]
    fn pressing_refresh_twice_in_flight_gives_one_follow_up() {
        use crate::core::ai::Status;
        let mut a = app();
        a.request_detection();
        a.request_forced_detection();
        a.request_forced_detection();
        let first = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(first, vec![Effect::RedetectEngines]);
        let second = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(second, Vec::<Effect>::new());
    }

    #[test]
    fn a_normal_request_in_flight_adds_nothing() {
        use crate::core::ai::Status;
        let mut a = app();
        a.request_detection();
        assert_eq!(a.request_detection(), Vec::<Effect>::new());
        let done = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(done, Vec::<Effect>::new());
    }

    #[test]
    fn a_refresh_during_a_forced_run_needs_no_follow_up() {
        use crate::core::ai::Status;
        let mut a = app();
        a.request_forced_detection();
        assert_eq!(a.request_forced_detection(), Vec::<Effect>::new());
        let done = a.update(AppEvent::EnginesDetected(detection(Status::NotRunning)));
        assert_eq!(done, Vec::<Effect>::new());
    }

    #[test]
    fn detection_is_single_flight() {
        let mut a = app();
        assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
        assert_eq!(a.request_detection(), Vec::<Effect>::new());
    }

    #[test]
    fn a_result_stores_the_detection_and_rearms_the_trigger() {
        use crate::core::ai::Status;
        let mut a = app();
        a.request_detection();
        let found = detection(Status::NotRunning);
        assert_eq!(
            a.update(AppEvent::EnginesDetected(found.clone())),
            Vec::<Effect>::new()
        );
        assert_eq!(a.engines(), Some(&found));
        assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
    }

    #[test]
    fn engines_read_detecting_until_the_whole_result_arrives() {
        use crate::core::ai::Status;
        let mut a = app();
        a.request_detection();
        assert_eq!(texts(&a), vec!["detecting…"; 8]);
        a.update(AppEvent::EnginesDetected(detection(Status::NotInstalled)));
        assert_eq!(texts(&a), vec!["not installed"; 8]);
    }

    #[test]
    fn a_failed_run_clears_the_flag_and_reads_unknown() {
        let mut a = app();
        a.request_detection();
        a.update(AppEvent::EnginesDetected(Detection::default()));
        assert_eq!(texts(&a), vec!["unknown"; 8]);
        assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
    }

    #[test]
    fn typing_is_not_held_back_while_detecting() {
        let mut a = app();
        a.request_detection();
        assert_eq!(
            a.update(key('a')),
            vec![Effect::WritePty(PaneId::FIRST, b"a".to_vec())]
        );
    }

    // AI menu wiring (spec: config-menu AI section; ai-engine-detection triggers).
    fn machine() -> Detection {
        use crate::core::ai::{CATALOG, EngineState, Status};
        let engine = |id: &'static str| match id {
            "ollama" => (Status::Available, vec!["llama3:8b", "qwen2:7b"]),
            "claude" => (Status::Available, vec!["default"]),
            _ => (Status::NotInstalled, vec![]),
        };
        Detection {
            engines: CATALOG
                .iter()
                .map(|e| {
                    let (status, models) = engine(e.id);
                    EngineState {
                        binary: None,
                        id: e.id,
                        status,
                        models: models.into_iter().map(str::to_owned).collect(),
                        version: None,
                        model_labels: Vec::new(),
                        diagnostics: Default::default(),
                    }
                })
                .collect(),
            ..Default::default()
        }
    }

    fn ai_of(engine: &str, model: &str) -> AiConfig {
        AiConfig::general(Some(engine), Some(model))
    }

    /// Two tabs, so opening the menu never resizes; `ollama`/`qwen2:7b` saved.
    fn ai_app() -> App {
        let mut a = launched(80, 25).with_ai(ai_of("ollama", "qwen2:7b"));
        a.sync_mouse();
        press(&mut a, "tn");
        a
    }

    // Spec: Three triggers (menu); a trigger while a run is in flight is a no-op.
    #[test]
    fn opening_the_menu_requests_a_detection_unless_one_is_in_flight() {
        let mut a = ai_app();
        assert_eq!(open_menu(&mut a), vec![Effect::DetectEngines]);
        a.update(esc());
        assert_eq!(open_menu(&mut a), Vec::<Effect>::new());
    }

    // Spec: config-menu Refresh key. Only a Press of lowercase `r` on a task
    // row runs a detection, and only when none is in flight.
    #[test]
    fn r_on_a_task_row_runs_one_detection_and_nothing_else_does() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        goto_row(&mut a, "general");
        let before = a.menu().cloned();
        let upper = AppEvent::Key(KeyEvent::new(KeyCode::Char('R'), KeyModifiers::SHIFT));
        assert_eq!(a.update(upper), Vec::<Effect>::new(), "uppercase");
        assert_eq!(a.update(key('R')), Vec::<Effect>::new(), "uppercase, bare");
        let held = kind(KeyCode::Char('r'), KeyEventKind::Repeat);
        assert_eq!(a.update(held), Vec::<Effect>::new(), "repeat");
        let_go();
        assert_eq!(a.update(key('r')), vec![Effect::RedetectEngines], "press");
        let_go();
        assert_eq!(a.update(key('r')), Vec::<Effect>::new(), "in flight");
        // Only the refreshing cue differs from before the press.
        let mut expected = before.unwrap();
        expected.set_checking(true);
        assert_eq!(a.menu().cloned(), Some(expected));
    }

    // Spec: config-menu Task picker; AI actions never touch the layout or the
    // PTYs, so no key of the picker may produce an effect (no ResizePty).
    #[test]
    fn picker_keys_produce_no_effects() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        goto_row(&mut a, "code");
        let enter = || code(KeyCode::Enter);
        // Every key is a deliberate press, not the last one still held.
        let quiet = |a: &mut App, event: AppEvent| {
            let_go();
            assert_eq!(a.update(event.clone()), Vec::<Effect>::new(), "{event:?}");
        };
        // Open, move, choose an engine, move, back out, and choose again.
        quiet(&mut a, enter());
        for event in [key('j'), key('j'), enter(), key('j'), key('k'), esc()] {
            quiet(&mut a, event);
        }
        // Into the custom field of claude and type, delete, leave.
        quiet(&mut a, enter());
        for _ in 0..5 {
            quiet(&mut a, key('j'));
        }
        for event in [enter(), key('m'), key('s'), code(KeyCode::Backspace)] {
            quiet(&mut a, event);
        }
        for event in [esc(), esc(), esc()] {
            quiet(&mut a, event);
        }
        assert_eq!(a.input(), InputMode::Menu);
        assert!(a.menu().is_some());
        // Assign a model: the picker closes and the draft changes.
        for event in [enter(), key('j'), key('j'), enter(), key('j'), enter()] {
            quiet(&mut a, event);
        }
        assert_eq!(a.input(), InputMode::Menu);
        let draft = a.menu().unwrap().ai_draft();
        assert_eq!(
            draft.label(crate::core::ai::config::Task::Code),
            "claude › opus"
        );
        assert_eq!(
            a.ai(),
            &ai_of("ollama", "qwen2:7b"),
            "saved value untouched"
        );
    }

    // Spec: Unchanged AI draft.
    #[test]
    fn an_unchanged_ai_draft_closes_without_a_save() {
        let mut a = launched(80, 25).with_ai(ai_of("ollama", "qwen2:7b"));
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        assert_eq!(
            a.update(key('s')),
            vec![Effect::ResizePty(PaneId::FIRST, sized(24, 80))]
        );
        assert_eq!(a.ai(), &ai_of("ollama", "qwen2:7b"));
    }

    /// Opens the picker of `Set all tasks` on `none` and chooses it: the
    /// general assignment goes from `ollama` to unset.
    fn clear_all(a: &mut App) {
        goto_row(a, "Set all tasks");
        a.update(code(KeyCode::Enter));
        a.update(key('k'));
        a.update(code(KeyCode::Enter));
    }

    // Spec: save before the first detection result.
    #[test]
    fn s_saves_the_ai_draft_before_the_first_detection() {
        let mut a = ai_app();
        open_menu(&mut a);
        clear_all(&mut a);
        let effects = a.update(key('s'));
        let edit = |key, value: &'static str| ConfigEdit {
            table: "ai",
            key,
            value: value.into(),
        };
        assert_eq!(
            effects,
            vec![Effect::SaveConfig(vec![
                edit("engine", ""),
                edit("model", "")
            ])]
        );
        assert_eq!(a.input(), InputMode::Menu);
    }

    // Spec: Esc reverts the AI draft along with the settings.
    #[test]
    fn esc_discards_the_ai_draft_and_the_next_menu_starts_from_the_saved_value() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        clear_all(&mut a);
        assert_eq!(a.menu().unwrap().ai_draft(), AiConfig::default());
        a.update(esc());
        assert!(a.menu().is_none());
        assert_eq!(a.ai(), &ai_of("ollama", "qwen2:7b"));
        open_menu(&mut a);
        assert_eq!(a.menu().unwrap().ai_draft(), ai_of("ollama", "qwen2:7b"));
    }

    // Spec (config-menu, engram-memory): the privacy warning follows the
    // draft flow. `k` once from the first row wraps to `Memory`.
    fn memory_warning_open() -> App {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_memory_row(&mut a);
        assert!(a.update(key('l')).is_empty(), "turning on asks, no effect");
        assert!(a.menu().unwrap().in_warning());
        a
    }

    fn memory_edits() -> Vec<ConfigEdit> {
        vec![
            ConfigEdit::memory_flag("enabled", true),
            ConfigEdit::memory_flag("acknowledged", true),
            ConfigEdit::memory_flag("mirror_acknowledged", true),
        ]
    }

    #[test]
    fn accepting_the_warning_writes_nothing_until_s_and_saves_both_keys() {
        let mut a = memory_warning_open();
        assert!(a.update(key('y')).is_empty(), "y persists nothing");
        assert!(!a.ai().memory.enabled, "the live value is untouched");
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(memory_edits())]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert!(a.ai().memory.active());
    }

    // Review W2: after a resize into the one-line fallback the facts are
    // hidden, so `y` must not accept.
    #[test]
    fn y_in_the_warning_does_not_accept_after_a_resize_to_a_tiny_terminal() {
        let mut a = memory_warning_open();
        a.update(AppEvent::Resize { cols: 30, rows: 5 });
        assert!(a.update(key('y')).is_empty());
        let menu = a.menu().unwrap();
        assert!(!menu.in_warning());
        assert_eq!(menu.ai_draft().memory, Default::default());
        assert!(menu.edits(a.config()).is_empty());
    }

    #[test]
    fn esc_after_accepting_reverts_the_enabled_and_acknowledged_drafts() {
        let mut a = memory_warning_open();
        a.update(key('y'));
        a.update(esc());
        assert!(a.menu().is_none());
        assert_eq!(a.ai().memory, Default::default());
        open_menu(&mut a);
        assert_eq!(a.menu().unwrap().ai_draft().memory, Default::default());
        to_memory_row(&mut a);
        a.update(key('l'));
        assert!(
            a.menu().unwrap().in_warning(),
            "asked again, not acknowledged"
        );
    }

    #[test]
    fn esc_in_the_warning_closes_only_the_view() {
        let mut a = memory_warning_open();
        assert!(a.update(esc()).is_empty());
        let menu = a.menu().expect("the menu stays open");
        assert!(!menu.in_warning());
        assert!(!menu.ai_draft().memory.enabled);
    }

    /// Moves the menu selection to the `Context` row (before `Memory` and
    /// `Tools`, the last one).
    fn to_context_row(a: &mut App) {
        goto_row(a, "Context");
    }

    /// Moves the menu selection to the `Profile` row (before `Context`).
    fn to_profile_row(a: &mut App) {
        goto_row(a, "Profile");
    }

    /// Moves the menu selection to the `Notify` row (right after `Build jobs`).
    fn to_notify_row(a: &mut App) {
        for _ in 0..4 {
            a.update(key('j'));
        }
    }

    /// Moves the menu selection to the `Memory` row (before `Tools`, the last
    /// one).
    fn to_memory_row(a: &mut App) {
        goto_row(a, "Memory");
    }

    // Spec (config-menu): Profile row. Cycling is silent, `s` saves only the
    // profile key, and the saved value becomes the app's profile.
    #[test]
    fn the_profile_row_saves_only_the_profile_and_updates_the_app() {
        use crate::core::ai::config::Profile;
        let mut a = ai_app();
        open_menu(&mut a);
        to_profile_row(&mut a);
        assert_eq!(a.update(key('l')), Vec::<Effect>::new(), "no ResizePty");
        assert_eq!(a.update(code(KeyCode::Enter)), Vec::<Effect>::new());
        assert_eq!(a.update(key('h')), Vec::<Effect>::new());
        assert_eq!(a.menu().unwrap().ai_draft().profile(), Profile::Analyst);
        assert_eq!(a.ai().profile(), Profile::Programmer, "not saved yet");
        let edit = ConfigEdit {
            table: "ai",
            key: "profile",
            value: "analyst".into(),
        };
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(vec![edit])]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert_eq!(a.ai().profile(), Profile::Analyst);
        let general = crate::core::ai::config::Task::General;
        assert_eq!(
            a.ai().get(general),
            ai_of("ollama", "qwen2:7b").get(general)
        );
    }

    // Spec (config-menu): Esc restores the profile captured at open.
    #[test]
    fn esc_reverts_the_profile_draft() {
        use crate::core::ai::config::Profile;
        let mut a = ai_app();
        open_menu(&mut a);
        to_profile_row(&mut a);
        a.update(key('l'));
        assert_eq!(a.menu().unwrap().ai_draft().profile(), Profile::Analyst);
        a.update(esc());
        assert!(a.menu().is_none());
        assert_eq!(a.ai().profile(), Profile::Programmer);
        open_menu(&mut a);
        assert_eq!(a.menu().unwrap().ai_draft().profile(), Profile::Programmer);
    }

    // Spec (Context toggle): `s` saves only the context key and the saved
    // value becomes the app's flag.
    #[test]
    fn the_context_row_saves_only_the_flag_and_updates_the_app() {
        let mut a = ai_app();
        assert!(a.ai().context());
        open_menu(&mut a);
        to_context_row(&mut a);
        assert_eq!(a.update(key('l')), Vec::<Effect>::new(), "no ResizePty");
        assert!(!a.menu().unwrap().ai_draft().context());
        assert!(a.ai().context(), "not saved yet");
        let edit = ConfigEdit {
            table: "ai",
            key: "context",
            value: "false".into(),
        };
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(vec![edit])]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert!(!a.ai().context());
    }

    // Spec (chat-notify, Notify row): `s` saves only the notify key and the
    // saved value becomes the app's flag; Esc restores the open value.
    #[test]
    fn the_notify_row_saves_only_the_flag_and_updates_the_app() {
        let mut a = ai_app();
        assert_eq!(a.ai().notify(), NotifyMode::Off);
        open_menu(&mut a);
        to_notify_row(&mut a);
        assert_eq!(a.update(key('l')), Vec::<Effect>::new(), "no ResizePty");
        assert_eq!(a.menu().unwrap().ai_draft().notify(), NotifyMode::Auto);
        assert_eq!(a.ai().notify(), NotifyMode::Off, "not saved yet");
        let edit = ConfigEdit {
            table: "ai",
            key: "notify",
            value: "auto".into(),
        };
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(vec![edit])]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert_eq!(a.ai().notify(), NotifyMode::Auto);
        open_menu(&mut a);
        to_notify_row(&mut a);
        a.update(key('l'));
        a.update(esc());
        assert_eq!(
            a.ai().notify(),
            NotifyMode::Auto,
            "Esc keeps the saved value"
        );
    }

    // Test action: `t` on the Notify row fires the mode shown, saved or not.
    fn on_notify_row(mode_presses: usize) -> App {
        let mut a = ai_app();
        open_menu(&mut a);
        to_notify_row(&mut a);
        for _ in 0..mode_presses {
            a.update(key('l'));
        }
        a
    }

    #[test]
    fn t_on_the_notify_row_asks_the_runtime_for_one_test_with_the_draft_mode() {
        let mut a = on_notify_row(1); // off -> auto, unsaved
        assert_eq!(a.ai().notify(), NotifyMode::Off);
        assert_eq!(
            a.update(key('t')),
            vec![Effect::NotifyTest {
                mode: NotifyMode::Auto,
                sound: true
            }]
        );
        assert!(a.menu().is_some(), "the menu stays open");
        assert_eq!(a.menu().unwrap().test_report(), Some("test running"));
    }

    #[test]
    fn t_with_the_bell_mode_does_not_ask_for_a_sound() {
        let mut a = on_notify_row(3); // off -> auto -> desktop -> bell
        assert_eq!(
            a.update(key('t')),
            vec![Effect::NotifyTest {
                mode: NotifyMode::Bell,
                sound: false
            }]
        );
    }

    #[test]
    fn t_with_notify_off_says_so_in_the_footer_and_emits_nothing() {
        let mut a = on_notify_row(0);
        assert_eq!(a.update(key('t')), Vec::<Effect>::new());
        assert_eq!(
            a.menu().unwrap().footer(),
            crate::core::menu::Footer::Hint("notify is off".into())
        );
    }

    #[test]
    fn the_runtime_report_lands_in_the_menu_footer() {
        let mut a = on_notify_row(1);
        a.update(key('t'));
        a.take_dirty();
        a.update(AppEvent::NotifyTested("sent: bell + desktop".to_owned()));
        assert!(a.take_dirty());
        assert_eq!(
            a.menu().unwrap().footer(),
            crate::core::menu::Footer::Hint("sent: bell + desktop".into())
        );
        // With the menu closed the report is dropped, not a crash.
        a.update(esc());
        a.update(AppEvent::NotifyTested("late".to_owned()));
    }

    // Spec (agent-tools, config menu): `s` saves only `ai.tools.enabled` and
    // the saved value becomes the app's flag; Esc keeps the saved one.
    #[test]
    fn the_tools_row_saves_only_its_key_and_updates_the_app() {
        let mut a = ai_app();
        assert!(a.ai().tools_enabled());
        open_menu(&mut a);
        goto_row(&mut a, "Tools");
        assert_eq!(a.update(key('l')), Vec::<Effect>::new(), "no ResizePty");
        assert!(!a.menu().unwrap().ai_draft().tools_enabled());
        assert!(a.ai().tools_enabled(), "not saved yet");
        let edit = ConfigEdit {
            table: "ai.tools",
            key: "enabled",
            value: "false".into(),
        };
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(vec![edit])]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert!(!a.ai().tools_enabled());
        open_menu(&mut a);
        goto_row(&mut a, "Tools");
        a.update(key('l'));
        a.update(esc());
        assert!(!a.ai().tools_enabled(), "Esc keeps the saved value");
    }

    // Spec (agent-tools, config menu): `s` saves only `ai.tools.approval`, the
    // saved value becomes the app's mode and Esc keeps the saved one.
    #[test]
    fn the_approval_row_saves_only_its_key_and_updates_the_app() {
        use crate::core::ai::config::ApprovalMode;
        let mut a = ai_app();
        assert_eq!(a.ai().approval(), ApprovalMode::Ask);
        open_menu(&mut a);
        goto_row(&mut a, "Approval");
        assert_eq!(a.update(key('l')), Vec::<Effect>::new(), "no ResizePty");
        assert_eq!(a.menu().unwrap().ai_draft().approval(), ApprovalMode::Run);
        assert_eq!(a.ai().approval(), ApprovalMode::Ask, "not saved yet");
        let edit = ConfigEdit {
            table: "ai.tools",
            key: "approval",
            value: "run".into(),
        };
        assert_eq!(a.update(key('s')), vec![Effect::SaveConfig(vec![edit])]);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu().is_none());
        assert_eq!(a.ai().approval(), ApprovalMode::Run);
        open_menu(&mut a);
        goto_row(&mut a, "Approval");
        a.update(key('l'));
        a.update(esc());
        assert_eq!(a.ai().approval(), ApprovalMode::Run, "Esc keeps the saved");
    }

    // Spec (agent-tools, config menu): the saved mode reaches later opens, not
    // a chat that is already open.
    #[test]
    fn a_saved_approval_does_not_touch_an_open_chat() {
        use crate::core::ai::config::ApprovalMode;
        let mut a = launched(80, 25).with_ai(ai_of("ollama", "qwen2:7b"));
        press(&mut a, "c");
        let mode = |a: &mut App| a.focused_state_mut().chat_mut().unwrap().approval_mode();
        assert_eq!(mode(&mut a), ApprovalMode::Ask);
        open_menu(&mut a);
        goto_row(&mut a, "Approval");
        a.update(key('l'));
        a.update(key('s'));
        a.update(AppEvent::ConfigSaved);
        assert_eq!(a.ai().approval(), ApprovalMode::Run);
        assert_eq!(mode(&mut a), ApprovalMode::Ask, "the open chat keeps ask");
        press(&mut a, "c");
        assert_eq!(mode(&mut a), ApprovalMode::Run, "a later open takes it");
    }

    // Spec (Context toggle): Esc restores the flag captured at open.
    #[test]
    fn esc_reverts_the_context_draft() {
        let mut a = ai_app();
        open_menu(&mut a);
        to_context_row(&mut a);
        a.update(key('l'));
        a.update(esc());
        assert!(a.menu().is_none());
        assert!(a.ai().context());
        open_menu(&mut a);
        assert!(a.menu().unwrap().ai_draft().context());
    }

    // Spec (config-menu): an unchanged profile does not touch the file.
    #[test]
    fn an_untouched_profile_saves_nothing() {
        let mut a = ai_app();
        open_menu(&mut a);
        to_profile_row(&mut a);
        a.update(key('l'));
        a.update(key('l'));
        let effects = a.update(key('s'));
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::SaveConfig(_))),
            "{effects:?}"
        );
    }

    // Spec: a failed save keeps the picker where it was.
    #[test]
    fn a_failed_save_keeps_the_picker_level_and_shows_the_error() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        clear_all(&mut a);
        goto_row(&mut a, "code");
        a.update(code(KeyCode::Enter));
        a.update(key('j'));
        a.update(key('j'));
        a.update(code(KeyCode::Enter));
        let before = a.menu().unwrap().clone();
        a.update(key('s'));
        a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
        let menu = a.menu().unwrap();
        assert_eq!(menu.error(), Some("save failed: disk full"));
        assert_eq!(menu.rows(&a.config), before.rows(&a.config));
        assert_eq!(a.input(), InputMode::Menu);
    }

    fn footer_of(a: &App) -> String {
        use crate::core::menu::Footer;
        match a.menu().unwrap().footer() {
            Footer::Hint(text) => text.to_string(),
            Footer::Error(text) => format!("error: {text}"),
        }
    }

    /// Selection on the first AI task row.
    fn to_task_row(a: &mut App) {
        goto_row(a, "code");
    }

    /// The picker of the first task, on the engine two rows down, at level 2.
    fn to_level_two(a: &mut App) {
        to_task_row(a);
        for event in [
            code(KeyCode::Enter),
            key('j'),
            key('j'),
            code(KeyCode::Enter),
        ] {
            a.update(event);
        }
    }

    /// The custom field of that engine's last model row.
    fn to_custom_field(a: &mut App) {
        to_level_two(a);
        for _ in 0..5 {
            a.update(key('j'));
        }
        a.update(code(KeyCode::Enter));
    }

    // Spec: config-menu Paste. A paste lands in the custom field, never in a PTY.
    #[test]
    fn a_paste_reaches_the_custom_field_and_never_the_pty() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_custom_field(&mut a);
        assert!(footer_of(&a).starts_with("type a model"));
        assert_eq!(a.update(AppEvent::Paste("opus\nignored".into())), vec![]);
        a.update(code(KeyCode::Enter));
        let draft = a.menu().unwrap().ai_draft();
        assert_eq!(
            draft.label(crate::core::ai::config::Task::Code),
            "claude › opus"
        );
    }

    // Characterization: the picker sanitises and caps a paste; the App only forwards it.
    #[test]
    fn a_paste_with_control_characters_and_a_long_value_is_sanitised_and_capped() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_custom_field(&mut a);
        let pasted = format!("a\u{7}b\u{1b}[c d\u{200b}e{}", "z".repeat(200));
        assert_eq!(a.update(AppEvent::Paste(pasted)), vec![]);
        a.update(code(KeyCode::Enter));
        let label = a
            .menu()
            .unwrap()
            .ai_draft()
            .label(crate::core::ai::config::Task::Code);
        let model = label.strip_prefix("claude › ").expect(&label);
        assert!(model.starts_with("ab[c"), "{model}");
        assert!(model.chars().all(|c| !c.is_control() && !c.is_whitespace()));
        assert_eq!(model.chars().count(), 128);
    }

    #[test]
    fn a_paste_is_ignored_outside_the_custom_field() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        let steps: [&[AppEvent]; 4] = [
            &[],
            &[key('j'), key('j'), key('j'), key('j')],
            &[code(KeyCode::Enter)],
            &[key('j'), key('j'), code(KeyCode::Enter)],
        ];
        // Settings row, task row, picker level 1, picker level 2.
        for events in steps {
            for event in events {
                a.update(event.clone());
            }
            let before = a.menu().cloned();
            assert_eq!(a.update(AppEvent::Paste("x".into())), vec![]);
            // The Usage view says so instead of ignoring it (a limit takes
            // pasted digits while it is edited).
            let after = format!("{:?}", a.menu());
            if footer_of(&a) == "Esc first to leave Usage" {
                // Only the notice differs.
                let told = "notice: Some(\"Esc first to leave Usage\")";
                assert_eq!(after.replace(told, "notice: None"), format!("{before:?}"));
                continue;
            }
            assert_eq!(a.menu().cloned(), before);
        }
    }

    // Spec: config-menu Checking cue. The cue follows the run in flight.
    #[test]
    fn opening_the_menu_shows_checking_until_the_first_result() {
        let mut a = ai_app();
        open_menu(&mut a);
        to_task_row(&mut a);
        assert!(footer_of(&a).starts_with("checking engines…"));
        a.update(AppEvent::EnginesDetected(machine()));
        assert!(footer_of(&a).starts_with("j/k move"));
    }

    #[test]
    fn opening_the_menu_with_a_result_in_hand_shows_refreshing_until_the_new_one() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        a.update(esc());
        open_menu(&mut a);
        to_task_row(&mut a);
        assert!(
            footer_of(&a).starts_with("refreshing…"),
            "{}",
            footer_of(&a)
        );
        a.update(AppEvent::EnginesDetected(machine()));
        assert!(footer_of(&a).starts_with("j/k move"));
    }

    #[test]
    fn a_run_already_in_flight_at_open_shows_refreshing() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        a.update(esc());
        a.request_detection();
        assert_eq!(open_menu(&mut a), vec![]);
        to_task_row(&mut a);
        assert!(
            footer_of(&a).starts_with("refreshing…"),
            "{}",
            footer_of(&a)
        );
    }

    #[test]
    fn refresh_shows_refreshing_until_the_result_arrives() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_task_row(&mut a);
        assert!(footer_of(&a).starts_with("j/k move"));
        assert_eq!(a.update(key('r')), vec![Effect::RedetectEngines]);
        assert!(
            footer_of(&a).starts_with("refreshing…"),
            "{}",
            footer_of(&a)
        );
        assert_eq!(a.update(key('r')), vec![]);
        assert!(footer_of(&a).starts_with("refreshing…"));
        a.update(AppEvent::EnginesDetected(machine()));
        assert!(footer_of(&a).starts_with("j/k move"));
    }

    #[test]
    fn a_failed_run_also_clears_the_cue() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_task_row(&mut a);
        a.update(key('r'));
        a.update(AppEvent::EnginesDetected(Detection::default()));
        assert!(!footer_of(&a).starts_with("refreshing…"));
    }

    // Spec: config-menu Events while open. A pane exiting never moves the picker.
    #[test]
    fn a_pane_exiting_keeps_the_picker_at_level_two() {
        let mut a = launched(80, 25);
        press(&mut a, "wv");
        press(&mut a, "tn");
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        to_level_two(&mut a);
        let mut before = a.menu().cloned();
        a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
        a.update(AppEvent::SpawnFailed(pid(9), "boom".into()));
        a.update(AppEvent::Resize {
            cols: 100,
            rows: 30,
        });
        assert_still_open(&a);
        // Only the size the menu wraps to follows the resize.
        before.as_mut().unwrap().set_term(100, 30);
        assert_eq!(a.menu().cloned(), before);
        // One Esc goes back to level 1, not out of the picker.
        a.update(esc());
        assert!(footer_of(&a).contains("Enter choose"), "{}", footer_of(&a));
    }

    // Spec: minimal fallback. The popup may not fit, the keys still work.
    #[test]
    fn s_and_esc_work_on_a_terminal_too_small_for_the_popup() {
        let mut a = launched(20, 8);
        open_menu(&mut a);
        a.update(key('l'));
        assert!(!a.update(key('s')).is_empty());
        let mut b = launched(20, 8);
        open_menu(&mut b);
        b.update(key('l'));
        b.update(esc());
        assert_eq!(b.input(), InputMode::Terminal);
        assert_eq!(b.config, Config::default());
    }

    // Review W2: Enter on Settings never saves and never closes.
    #[test]
    fn enter_never_saves_or_closes_the_menu() {
        let mut a = ai_app();
        open_menu(&mut a);
        a.update(AppEvent::EnginesDetected(machine()));
        for _ in 0..6 {
            let effects = a.update(code(KeyCode::Enter));
            assert!(
                !effects.iter().any(|e| matches!(e, Effect::SaveConfig(_))),
                "{effects:?}"
            );
            assert_still_open(&a);
            a.update(key('j'));
        }
    }

    // Review S1: a saved engine that is not detected is never rewritten.
    #[test]
    fn an_undetected_saved_engine_survives_open_refresh_save_and_reload() {
        let saved = ai_of("codex", "default");
        let mut a = launched(80, 25).with_ai(saved.clone());
        press(&mut a, "tn");
        open_menu(&mut a);
        assert_eq!(a.menu().unwrap().ai_draft(), saved, "open");
        a.update(AppEvent::EnginesDetected(machine()));
        assert_eq!(a.menu().unwrap().ai_draft(), saved, "detected");
        to_task_row(&mut a);
        a.update(key('r'));
        a.update(AppEvent::EnginesDetected(machine()));
        assert_eq!(a.menu().unwrap().ai_draft(), saved, "refreshed");
        // Change an unrelated setting: the save carries no [ai] key.
        goto_row(&mut a, "Tab bar position");
        a.update(key('l'));
        let effects = a.update(key('s'));
        let Some(Effect::SaveConfig(edits)) = effects.first() else {
            panic!("{effects:?}");
        };
        assert!(edits.iter().all(|e| e.table != "ai"), "{edits:?}");
        a.update(AppEvent::ConfigSaved);
        assert_eq!(a.ai(), &saved, "saved");
        // Reload: the file still says codex.
        let text = "[ai]\nengine = \"codex\"\nmodel = \"default\"\n";
        let (_, ai, _) = Config::load_with_ai(Ok(text.to_owned()), None);
        assert_eq!(App::new(80, 25).with_ai(ai).ai(), &saved, "reload");
    }

    // Characterization: the file's values reach the App through `with_ai`.
    #[test]
    fn with_ai_carries_the_files_values() {
        let text = "[ai]\nengine = \"codex\"\nmodel = \"default\"\n";
        let (_, ai, notice) = Config::load_with_ai(Ok(text.to_owned()), None);
        assert_eq!(notice, None);
        assert_eq!(
            App::new(80, 25).with_ai(ai).ai(),
            &ai_of("codex", "default")
        );
        assert_eq!(App::new(80, 25).ai(), &AiConfig::default());
    }

    /// The live chat pane (ai-chat C8).
    mod chat_live;
    /// Text sent while a turn runs waits in a queue (chat-turn-input).
    mod chat_queue;

    /// Run in pane: the confirm that types a chat's shell block.
    mod run_pane;

    /// What of a turn's message counts as typed by the user.
    mod typed_turn;

    /// Tool calls that need the user, answered through the same overlay.
    mod tool_approval;

    /// Run auto-apply of a chat pane (chat-write-grant).
    mod auto_apply;
    /// A clean end of a turn opens the review of the batch it left (local-model-writes D1).
    mod batch_auto_review;
    /// The review view of a proposed write batch.
    mod batch_review;
    mod commit_review;
    mod screen_review;

    /// The chat approval mode: where it comes from, when it resets.
    mod tool_auto;
    /// The line-pending mark a `y`-typed command sets.
    mod tool_line_mark;

    /// Selecting a worker row and the escalating Ctrl+C (S3).
    mod orchestra_cancel;
    mod orchestra_close;
    mod orchestra_consent;
    /// The delegate key and Esc after an undelegated reply.
    mod orchestra_delegate;
    /// The step gates' lines and the user's override key (W3).
    mod orchestra_gate_wait;
    mod orchestra_gates;
    /// The handoffs of a run in engram, and the degraded mode.
    mod orchestra_handoffs;
    mod orchestra_limit;
    /// A worker's output never becomes a note (chat-memory-local).
    mod orchestra_memory;
    /// The one-time provider notice of an orchestrating pane.
    mod orchestra_notice;
    /// The run-scoped override picked from a failure alert.
    mod orchestra_override;
    /// The coordinator's `list_panes` and `read_pane` in the app (W11).
    mod orchestra_panes;
    /// Resuming or discarding an interrupted run (S9 9.1c).
    mod orchestra_resume;
    /// A model per orchestrator role (#765).
    mod orchestra_roles;
    /// The failure alert of a run, its keys and the run's events.
    mod orchestra_run;
    mod orchestra_send;
    /// The runs the local store keeps and shows after a restart (S9).
    mod orchestra_store;
    /// The ORCH mode of a chat pane and its Ctrl+O toggle (agent-orchestrator).
    mod orchestra_toggle;
    /// The step trail a stopped run keeps (#771).
    mod orchestra_trail;
    /// The undelegated-reply notice and when it is shown.
    mod orchestra_undelegated;
    /// The full-pane transcript of a worker (S9).
    mod orchestra_view;

    /// `/exec`, its dialog and where the grant ends.
    mod exec_grant;
    /// Where the `/exec` grant ends and what it widens.
    mod exec_grant_end;
    /// The auto-run block after a GitHub read.
    mod github_block;
    /// `/github` and its dialog.
    mod github_command;
    /// The chat grant of the GitHub tools and where it ends.
    mod github_grant;
    mod github_write;
    /// The keys that open the `/exec` and `/write` dialogs.
    mod grant_keys;
    mod issue_draft;
    /// The `/write` grant reaches the next spawn.
    mod loadout;
    /// The notes the model saves with `memory_note`.
    mod model_note;
    mod note_conflict;
    /// A pane on another machine (#654).
    mod remote_pane;
    mod resume_run;
    /// The `run` mode: routing, the check round trip and its cleanup.
    mod tool_run;
    /// A full-screen app in the target pane: another shell, or a new one.
    mod tool_run_move;
    mod tool_run_settle;
    /// A model run that waits for input, is cut off or hears the user.
    mod tool_run_wait;
    /// `y` in `run` mode runs a model's command; elsewhere it types.
    mod tool_run_y;
    /// A typed command the user ran resumes the chat (#819).
    mod typed_resume;
    mod write_ceiling;
    /// `/write`, its dialog and where the grant ends.
    mod write_grant;

    /// The keys, rechecks and lifecycle of the run-in-pane confirm.
    mod run_pane_keys;

    /// COPY on a chat pane (pane-scroll S1).
    mod chat_copy;

    /// Where a pane is scrolled (pane-scroll S1).
    mod scroll_position;

    /// The mouse wheel over a pane (pane-scroll S2).
    mod wheel;

    /// The mouse capture lifecycle (pane-scroll S3).
    mod mouse_capture;

    /// `[build] jobs` in the environment of new pane shells.
    mod build_jobs;

    /// A link that did not open, outside the menu (pane-links).
    mod links;

    /// History in the chat pane: list, saving, resume, delete (ai-chat C9).
    mod chat_guard;
    mod chat_history;

    /// The tag editor of a chat (ai-chat C9).
    mod chat_tags;

    /// Memory in a chat view (engram-memory M6).
    mod chat_memory;

    /// The local project memory in a chat view (chat-memory-local S1a).
    mod local_memory;

    /// The save pipeline of the local memory (chat-memory-local S1b).
    mod project_memory;

    /// The window an Ollama turn is budgeted against (model-context-window).
    mod ollama_window;

    /// A save that turns the managed llama-server on (llamacpp-pick-model S4).
    mod managed_start;

    /// A menu save names the file it wrote.
    mod save_notice;
    mod tool_glyph;

    /// Save as note (engram-memory M7b).
    mod chat_notes;

    /// The first-run prefix probe (terminal-agnostic S2b).
    mod probe;

    /// Summary draft and approval (engram-memory M8).
    mod chat_summary;

    /// Rolling compaction of the history (chat-memory S3, S4, S8).
    mod chat_compact;

    /// The idle digest of the local memory (chat-memory-local S1b2).
    mod chat_digest;
    mod local_only_flight;

    /// Usage rows and the notice for a lost one (ai-cost 1b).
    mod chat_usage;

    /// The `/cost` command and its overlay (ai-cost 1c).
    mod agents;
    mod chat_cost;
    mod chat_feedback;

    /// The `/applied` command and its read-only view (chat-write-grant D13).
    mod chat_applied;

    /// Worker usage records and the coordinator's usage line (ai-cost 5).
    mod orchestra_usage;

    /// The bell for an answer nobody watches (chat-notify).
    mod chat_notify;

    /// The delete offer of the conversation list (engram-memory M9).
    mod chat_delete_notes;

    /// A resumed conversation and its engram session (engram-memory 9.6).
    mod chat_resume_memory;

    /// The chat folder: busy refusals and the change (chat-folder).
    mod chat_folder;
    mod chat_folder_follow;

    /// The grant prompt of a Windows drive folder (openspec `wsl-drive-access`).
    mod drive_grant;

    /// The folder picker: open flow, keys, accept and drop (chat-folder B2).
    mod chat_picker;

    /// The update notice: statusline mark and menu note.
    mod update;

    mod agent_kept;
    mod board_agent;
    mod board_answer;
    mod board_attention;
    mod board_chat;
    mod board_close;
    mod board_layout;
    mod board_plain;
    mod board_read;
    mod board_scroll;
    mod board_usage;
    mod board_zero;
    /// The GitHub star prompt (goal #744).
    mod star;
    mod task_brief;
    mod task_handoff;
    /// Two repositories with the same task numbers in one session.
    mod task_repos;
    mod task_shell;
    mod task_stack;
    mod tasks;
    mod tile_input;
    mod tiles;

    /// Enter on the Updates row: the install pane and the copy fallback.
    mod update_install;

    /// Copying the reason behind a degraded engine from the AI picker.
    mod menu_copy;

    /// A Hugging Face download from the llamacpp picker (config-menu).
    mod hf_download;
    mod ollama_download;

    /// Install and login panes of a connector, probe replies (mcp-connect).
    mod connectors;
    mod connectors_area;

    /// The Hugging Face account row of the Models tab (config-menu).
    mod hf_account;

    /// The llama-server install wizard of the llamacpp picker
    /// (llama-server-install).
    mod install;

    /// Deleting a downloaded model from the picker (config-menu).
    mod model_delete;

    /// The manage rows of llamacpp: remove and the newer build notice.
    mod install_manage;

    /// Local only, S5: update checks, listings and GitHub tools off.
    mod local_only_calls;

    mod project_calls;
    /// The `This project` menu row (project-engine-policy, P6).
    mod project_menu;
    /// A project entry makes one chat local only (project-engine-policy).
    mod project_rule;
    mod project_run;
    mod repo_policy;

    /// The Feedback row of the Settings tab (config-menu).
    mod feedback;

    /// A left click on a link line of the open menu (open-links S2).
    mod menu_click;

    /// Pane-kind seam (ai-chat C1). Characterization of the PTY paths the seam
    /// must leave untouched, then the chat-pane behaviour.
    mod seam {
        use super::*;

        // Characterization: a hidden tab's label follows the cwd poll.
        #[test]
        fn a_hidden_tabs_label_follows_the_poll_cwd() {
            let mut a = launched(80, 25);
            press(&mut a, "tn");
            a.update(cwd_event("/srv/www"));
            assert_eq!(a.tab_labels(), vec!["1 www".to_string(), "2".to_string()]);
        }

        // Characterization: a pane that exits in a hidden tab leaves the rest alone.
        #[test]
        fn a_pane_exiting_in_a_hidden_tab_drops_only_that_pane() {
            let mut a = launched(80, 25);
            press(&mut a, "wv");
            press(&mut a, "tn");
            assert_eq!(
                a.update(exited(id2())),
                vec![Effect::ResizePty(PaneId::FIRST, sized(23, 80))]
            );
            assert!(a.pane(id2()).is_none());
            assert!(a.pane(PaneId::FIRST).is_some());
            assert_eq!(a.tab_count(), 2);
        }

        fn chat_id() -> PaneId {
            id2()
        }

        // 1.1: a chat pane is laid out like any pane but has no PTY.
        #[test]
        fn a_chat_split_spawns_nothing_and_resizes_only_the_shell() {
            let mut a = launched(80, 25);
            let effects = a.open_chat(Some("/srv".into()));
            assert_eq!(
                effects,
                vec![Effect::ResizePty(PaneId::FIRST, sized(24, 39))]
            );
            assert_eq!(a.focused(), chat_id());
            assert_eq!(a.focused_size(), sized(24, 40));
            assert!(a.pane(chat_id()).is_none(), "a chat has no emulator");
        }

        #[test]
        fn a_chat_tab_spawns_nothing() {
            let mut a = launched(80, 25);
            let effects = a.open_chat_tab(None);
            // Only the new tab bar shrinks the first shell; nothing is spawned.
            assert_eq!(
                effects,
                vec![Effect::ResizePty(PaneId::FIRST, sized(23, 80))]
            );
            assert_eq!((a.tab_count(), a.focused()), (2, chat_id()));
        }

        #[test]
        fn a_terminal_resize_keeps_the_chat_size_without_telling_a_pty() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            let effects = a.update(AppEvent::Resize {
                cols: 100,
                rows: 30,
            });
            assert_eq!(
                effects,
                vec![Effect::ResizePty(PaneId::FIRST, sized(29, 48))]
            );
            assert_eq!(a.focused_size(), sized(29, 51));
        }

        #[test]
        fn closing_a_chat_pane_emits_chat_cancel_and_never_close_pane() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            press(&mut a, "wq");
            assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
            let effects = a.update(key('y'));
            assert_eq!(
                effects,
                vec![
                    Effect::ResizePty(PaneId::FIRST, sized(24, 80)),
                    Effect::ChatCancel(chat_id()),
                    Effect::BatchClose(chat_id()),
                    Effect::DropGuard(chat_id()),
                ]
            );
            assert_eq!(a.focused(), PaneId::FIRST);
        }

        // Spec (chat-pane, Closing discards a batch): the notice names the
        // entries the close discarded.
        #[test]
        fn a_closed_chat_that_lost_a_batch_shows_a_notice_with_the_count() {
            use crate::core::ai::chat::review::BatchEvent;
            let mut a = launched(80, 25);
            a.update(AppEvent::Batch(chat_id(), BatchEvent::Closed(2)));
            assert_eq!(a.notice(), Some("discarded 2 staged entries"));
            a.update(AppEvent::Batch(chat_id(), BatchEvent::Closed(1)));
            assert_eq!(a.notice(), Some("discarded 1 staged entry"));
        }

        // Spec (code-write, Orphan): the model hears of a user-side answer on
        // its next turn, in the system text of that request.
        #[test]
        fn a_user_side_answer_to_an_orphan_is_told_to_the_model_on_its_next_turn() {
            use crate::core::ai::chat::review::BatchEvent;
            let mut a = launched(80, 25);
            a.open_chat(None);
            let told = "The user discarded the batch you left staged (2 entries).";
            a.update(AppEvent::Batch(
                chat_id(),
                BatchEvent::Done {
                    shown: "discarded 2 staged entries".into(),
                    told: Some(told.into()),
                },
            ));
            assert_eq!(a.notice(), Some("discarded 2 staged entries"));
            let effects = a.chat_send(chat_id(), "carry on");
            let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
                panic!("expected one ChatSend, got {effects:?}");
            };
            assert!(request.system.ends_with(told), "{}", request.system);
            // Once: the turn after it hears nothing more.
            a.update(AppEvent::Chat(
                chat_id(),
                1,
                StreamEvent::Done(crate::core::ai::chat::engine::Finish::Stop),
            ));
            let effects = a.chat_send(chat_id(), "and then");
            let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
                panic!("expected one ChatSend, got {effects:?}");
            };
            assert!(!request.system.contains(told));
        }

        #[test]
        fn closing_a_tab_cancels_its_chats_and_closes_only_its_shells() {
            let mut a = launched(80, 25);
            a.open_chat_tab(None);
            press(&mut a, "wv");
            let shell = id3();
            press(&mut a, "tc");
            let effects = a.update(key('y'));
            assert!(effects.contains(&Effect::ClosePane(shell)), "{effects:?}");
            assert!(
                effects.contains(&Effect::ChatCancel(chat_id())),
                "{effects:?}"
            );
            assert!(
                !effects.contains(&Effect::ClosePane(chat_id())),
                "{effects:?}"
            );
            assert_eq!(a.tab_count(), 1);
        }

        #[test]
        fn pty_and_cwd_events_for_a_chat_id_are_dropped() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            a.take_dirty();
            for event in [
                AppEvent::Pty(chat_id(), PtyEvent::Output(b"x".to_vec())),
                AppEvent::Pty(chat_id(), PtyEvent::Exited),
                AppEvent::Cwd(chat_id(), "/x".into()),
                AppEvent::SpawnFailed(chat_id(), "boom".into()),
            ] {
                assert_eq!(a.update(event.clone()), vec![], "{event:?}");
            }
            assert!(!a.take_dirty());
            assert_eq!(a.focused(), chat_id(), "the chat pane survives");
            assert_eq!(a.notice(), None);
        }

        #[test]
        fn the_ids_of_chats_and_shells_are_shared_and_never_reused() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            press(&mut a, "wv");
            assert_eq!(a.focused(), id3());
            press(&mut a, "wq");
            a.update(key('y'));
            press(&mut a, "wv");
            assert_eq!(a.focused(), PaneId::for_test(4));
        }

        // pane-scroll: COPY on a chat with nothing to scroll says so.
        #[test]
        fn copy_on_a_chat_without_a_transcript_is_refused_with_the_notice() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            let effects = press(&mut a, "[");
            assert_eq!(effects, vec![]);
            assert_eq!(a.input(), InputMode::Terminal);
            assert_eq!(a.notice(), Some("nothing to scroll here"));
            assert_eq!(a.copy_position(), None);
            assert!(a.take_dirty());
        }

        #[test]
        fn the_notice_goes_away_with_the_next_key() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            press(&mut a, "[");
            a.update(key('x'));
            assert_eq!(a.notice(), None);
        }

        #[test]
        fn a_second_prefix_on_a_chat_is_swallowed() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            a.update(ctrl_space());
            assert_eq!(a.input(), InputMode::Prefix);
            assert_eq!(a.update(ctrl_space()), vec![]);
            assert_eq!(a.input(), InputMode::Terminal);
        }

        #[test]
        fn a_second_prefix_key_on_a_chat_shows_a_notice_and_writes_nothing() {
            let keys = prefix_keys();
            for first in keys.clone() {
                for second in keys.clone() {
                    let mut a = launched(80, 25);
                    a.open_chat(None);
                    a.update(first.clone());
                    assert_eq!(a.update(second), vec![]);
                    assert_eq!(a.input(), InputMode::Terminal);
                    assert!(
                        a.notice().is_some_and(|n| n.contains("prefix")),
                        "{:?}",
                        a.notice()
                    );
                }
            }
        }

        #[test]
        fn a_second_prefix_on_a_shell_still_sends_the_literal() {
            let mut a = launched(80, 25);
            a.update(ctrl_space());
            assert_eq!(
                a.update(ctrl_space()),
                vec![Effect::WritePty(PaneId::FIRST, vec![0])]
            );
        }

        #[test]
        fn chat_keys_and_pastes_never_write_a_pty() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            let enter = AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            for event in [key('x'), enter, esc(), AppEvent::Paste("hi\nthere".into())] {
                assert_eq!(a.update(event.clone()), vec![], "{event:?}");
            }
            assert_eq!(a.input(), InputMode::Terminal);
        }

        #[test]
        fn repeat_rules_hold_on_a_chat() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            let repeat = |code, modifiers| {
                AppEvent::Key(KeyEvent::new_with_kind(
                    code,
                    modifiers,
                    KeyEventKind::Repeat,
                ))
            };
            assert_eq!(
                a.update(repeat(KeyCode::Char('x'), KeyModifiers::NONE)),
                vec![]
            );
            a.update(ctrl_space());
            // A held key must not trigger a one-shot decision in PREFIX.
            assert_eq!(
                a.update(repeat(KeyCode::Char('['), KeyModifiers::NONE)),
                vec![]
            );
            assert_eq!(a.input(), InputMode::Prefix);
            assert_eq!(a.notice(), None);
        }

        // 1.3: a chat's effective cwd is the cwd it was opened from.
        #[test]
        fn the_tab_label_comes_from_the_chat_origin_cwd() {
            let mut a = launched(80, 25);
            a.open_chat_tab(Some("/srv/www".into()));
            assert_eq!(
                a.tab_labels(),
                vec!["1 launch".to_string(), "2 www".to_string()]
            );
            assert_eq!(a.cwd_label(), "/srv/www");
        }

        #[test]
        fn a_chat_without_an_origin_cwd_has_a_bare_label() {
            let mut a = launched(80, 25);
            a.open_chat_tab(None);
            assert_eq!(
                a.tab_labels(),
                vec!["1 launch".to_string(), "2".to_string()]
            );
            assert_eq!(a.cwd_label(), "");
        }

        #[test]
        fn a_shell_split_from_a_chat_inherits_its_origin_cwd() {
            let mut a = launched(80, 25);
            a.open_chat(Some("/srv".into()));
            let effects = press(&mut a, "wv");
            assert_eq!(
                effects.last(),
                Some(&Effect::SpawnPane(id3(), spec("/srv", sized(24, 20))))
            );
        }

        #[test]
        fn a_new_tab_from_a_chat_inherits_its_origin_cwd() {
            let mut a = launched(80, 25);
            a.open_chat(Some("/srv".into()));
            let effects = press(&mut a, "tn");
            assert_eq!(
                effects.last(),
                Some(&Effect::SpawnPane(id3(), spec("/srv", sized(23, 80))))
            );
        }

        #[test]
        fn a_vanished_origin_cwd_falls_back_to_the_launch_cwd() {
            let mut a = launched(80, 25).with_dir_check(|dir| dir != Path::new("/gone"));
            a.open_chat(Some("/gone".into()));
            let effects = press(&mut a, "tn");
            assert_eq!(
                effects.last(),
                Some(&Effect::SpawnPane(id3(), spec(LAUNCH, sized(23, 80))))
            );
        }

        #[test]
        fn a_chat_can_be_the_last_pane_of_the_last_tab() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            let effects = a.update(exited(PaneId::FIRST));
            assert!(!effects.contains(&Effect::Quit), "{effects:?}");
            assert_eq!((a.tab_count(), a.focused()), (1, chat_id()));
            press(&mut a, "wq");
            assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
            assert_eq!(
                a.update(key('y')),
                vec![Effect::BatchClose(chat_id()), Effect::Quit]
            );
        }

        // 1.4: the UI asks for a view, not for an emulator.
        #[test]
        fn pane_view_names_the_kind_of_each_pane() {
            let mut a = launched(80, 25);
            a.open_chat(Some("/srv".into()));
            assert!(matches!(a.pane_view(PaneId::FIRST), Some(PaneView::Pty(_))));
            let Some(PaneView::Chat(chat)) = a.pane_view(chat_id()) else {
                panic!("a chat pane has a chat view");
            };
            assert_eq!(chat.origin_cwd(), Some(Path::new("/srv")));
            assert!(a.pane_view(PaneId::for_test(9)).is_none());
        }

        // A late poll result for a chat id must not give the chat a shell cwd.
        #[test]
        fn a_cwd_event_for_a_chat_leaves_its_cwd_alone() {
            let mut a = launched(80, 25);
            a.open_chat(Some("/srv".into()));
            a.update(AppEvent::Cwd(chat_id(), "/elsewhere".into()));
            assert_eq!(a.cwd_label(), "/srv");
            let Some(PaneView::Chat(chat)) = a.pane_view(chat_id()) else {
                panic!("a chat pane has a chat view");
            };
            assert_eq!(chat.origin_cwd(), Some(Path::new("/srv")));
        }

        // Fuzz: random input over both pane kinds never panics and never
        // sends a PTY effect for a chat. Fixed seed, so it is reproducible.
        #[test]
        fn random_events_never_reach_a_pty_through_a_chat() {
            let mut seed: u64 = 0x5eed_c0de;
            let mut next = move |n: u64| {
                seed = seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                (seed >> 33) % n
            };
            let mut a = launched(80, 25);
            let mut chats: Vec<PaneId> = Vec::new();
            for _ in 0..4000 {
                let id = PaneId::for_test(1 + next(14) as u32);
                let keys = "[wvhjklqytncns0123 xyz?\n";
                let ch = keys.chars().nth(next(keys.len() as u64) as usize).unwrap();
                let effects = match next(12) {
                    0..=2 => {
                        let seqs = ["wv", "wh", "wq", "wqy", "tn", "tc", "tcy", "[", "hl", " "];
                        press(&mut a, seqs[next(seqs.len() as u64) as usize])
                    }
                    3..=4 => a.update(key(ch)),
                    5 => a.update(esc()),
                    6 => {
                        let e = a.open_chat(Some("/srv".into()));
                        if !a.is_shell(a.focused()) {
                            chats.push(a.focused());
                        }
                        e
                    }
                    7 => {
                        let e = a.open_chat_tab(None);
                        if !a.is_shell(a.focused()) {
                            chats.push(a.focused());
                        }
                        e
                    }
                    8 => a.update(exited(id)),
                    9 => a.update(AppEvent::Resize {
                        cols: 20 + next(100) as u16,
                        rows: 5 + next(40) as u16,
                    }),
                    10 => match next(4) {
                        0 => a.update(AppEvent::Cwd(id, "/x".into())),
                        1 => a.update(AppEvent::Paste("p".into())),
                        2 => a.update(AppEvent::Pty(id, PtyEvent::Output(b"o\r\n".to_vec()))),
                        _ => a.update(AppEvent::SpawnFailed(id, "boom".into())),
                    },
                    _ => a.update(key('y')),
                };
                for effect in effects {
                    let target = match effect {
                        Effect::WritePty(id, _)
                        | Effect::ResizePty(id, _)
                        | Effect::ClosePane(id)
                        | Effect::SpawnPane(id, _) => id,
                        _ => continue,
                    };
                    assert!(!chats.contains(&target), "{effect:?} targets a chat");
                }
            }
        }
    }

    /// Chat streams (ai-chat C5): `AppEvent::Chat` routing.
    mod chat_stream {
        use super::*;
        use crate::core::ai::chat::{
            ANSWER_CAP, Entry, MsgStatus, Phase,
            engine::{ChatError, Finish},
        };

        fn chat_id() -> PaneId {
            id2()
        }

        fn delta(id: PaneId, turn: u64, text: &str) -> AppEvent {
            AppEvent::Chat(id, turn, StreamEvent::Delta(text.into()))
        }

        fn finish(id: PaneId, turn: u64) -> AppEvent {
            AppEvent::Chat(id, turn, StreamEvent::Done(Finish::Stop))
        }

        fn chat_of(a: &App, id: PaneId) -> &ChatState {
            match a.pane_view(id) {
                Some(PaneView::Chat(chat)) => chat,
                _ => panic!("pane {id:?} is not a chat"),
            }
        }

        /// The text and status of the last message of chat `id`.
        fn last(a: &App, id: PaneId) -> (String, MsgStatus) {
            let msg = chat_of(a, id).messages().last().expect("a message");
            (msg.text.clone(), msg.status)
        }

        fn turn_of(effects: &[Effect]) -> u64 {
            match effects {
                [Effect::ChatSend { turn, .. }] => *turn,
                other => panic!("expected one ChatSend, got {other:?}"),
            }
        }

        /// An app with a chat in pane 2 that has sent "hi" as turn 1.
        fn streaming() -> App {
            let mut a = launched(80, 25);
            a.open_chat(None);
            assert_eq!(turn_of(&a.chat_send(chat_id(), "hi")), 1);
            a
        }

        #[test]
        fn events_are_applied_in_order_and_the_final_one_ends_the_turn() {
            let mut a = streaming();
            a.take_dirty();
            for event in [delta(chat_id(), 1, "Hel"), delta(chat_id(), 1, "lo")] {
                assert_eq!(a.update(event), vec![]);
            }
            assert_eq!(last(&a, chat_id()), ("Hello".into(), MsgStatus::Complete));
            assert_eq!(chat_of(&a, chat_id()).phase(), Phase::Streaming);
            assert!(a.take_dirty(), "the chat is redrawn");
            assert_eq!(a.update(finish(chat_id(), 1)), vec![]);
            assert_eq!(chat_of(&a, chat_id()).phase(), Phase::Idle);
            assert_eq!(last(&a, chat_id()), ("Hello".into(), MsgStatus::Complete));
        }

        fn thinking(id: PaneId, turn: u64, text: &str) -> AppEvent {
            AppEvent::Chat(id, turn, StreamEvent::ThinkingDelta(text.into()))
        }

        #[test]
        fn a_thinking_delta_redraws_the_chat_and_emits_nothing() {
            let mut a = streaming();
            a.take_dirty();
            assert_eq!(a.update(thinking(chat_id(), 1, "Let me")), vec![]);
            assert!(a.take_dirty(), "the reasoning block is redrawn");
            // A stale turn changes and draws nothing.
            assert_eq!(a.update(thinking(chat_id(), 9, "stale")), vec![]);
            assert!(!a.take_dirty());
        }

        #[test]
        fn reasoning_never_reaches_an_effect_or_the_next_request() {
            let mut a = streaming();
            let mut effects = Vec::new();
            effects.extend(a.update(thinking(chat_id(), 1, "secret plan")));
            effects.extend(a.update(delta(chat_id(), 1, "answer")));
            effects.extend(a.update(finish(chat_id(), 1)));
            let next = a.chat_send(chat_id(), "again");
            effects.extend(next.clone());
            assert!(matches!(next.as_slice(), [Effect::ChatSend { .. }]));
            assert!(
                !format!("{effects:?}").contains("secret plan"),
                "no effect carries the reasoning: {effects:?}"
            );
            let Some(Effect::ChatSend { request, .. }) = next.first() else {
                panic!("one ChatSend");
            };
            let sent: Vec<&str> = request
                .messages
                .iter()
                .map(|m| m.content.as_str())
                .collect();
            assert_eq!(sent, ["hi", "answer", "again"]);
        }

        #[test]
        fn an_error_is_terminal_and_keeps_the_partial_answer() {
            let mut a = streaming();
            a.update(delta(chat_id(), 1, "Hel"));
            let error = AppEvent::Chat(
                chat_id(),
                1,
                StreamEvent::Error(ChatError::Failed("boom".into())),
            );
            assert_eq!(a.update(error), vec![]);
            assert_eq!(chat_of(&a, chat_id()).phase(), Phase::Idle);
            assert_eq!(last(&a, chat_id()), ("Hel".into(), MsgStatus::Error));
            assert_eq!(
                chat_of(&a, chat_id()).entries().last(),
                Some(&Entry::System("boom".into()))
            );
            // Nothing after the end of the turn changes the chat.
            a.update(delta(chat_id(), 1, "late"));
            assert_eq!(last(&a, chat_id()), ("Hel".into(), MsgStatus::Error));
        }

        #[test]
        fn cancel_keeps_the_partial_answer_and_drops_the_events_that_follow() {
            let mut a = streaming();
            a.update(delta(chat_id(), 1, "Hel"));
            assert_eq!(
                a.chat_cancel(chat_id()),
                vec![Effect::ChatCancel(chat_id())]
            );
            a.take_dirty();
            for event in [delta(chat_id(), 1, "lo"), finish(chat_id(), 1)] {
                assert_eq!(a.update(event), vec![]);
            }
            assert_eq!(last(&a, chat_id()), ("Hel".into(), MsgStatus::Cancelled));
            assert!(!a.take_dirty(), "a dropped event redraws nothing");
        }

        #[test]
        fn two_chats_stream_independently() {
            let mut a = launched(80, 25);
            a.open_chat(None);
            a.open_chat(None);
            let (one, two) = (id2(), id3());
            assert_eq!(turn_of(&a.chat_send(one, "q1")), 1);
            assert_eq!(turn_of(&a.chat_send(two, "q2")), 1);
            a.update(delta(one, 1, "A"));
            a.update(delta(two, 1, "x"));
            a.update(delta(one, 1, "B"));
            a.update(finish(two, 1));
            assert_eq!(last(&a, one), ("AB".into(), MsgStatus::Complete));
            assert_eq!(chat_of(&a, one).phase(), Phase::Streaming);
            assert_eq!(last(&a, two), ("x".into(), MsgStatus::Complete));
            assert_eq!(chat_of(&a, two).phase(), Phase::Idle);
            a.update(finish(one, 1));
            assert_eq!(chat_of(&a, one).phase(), Phase::Idle);
        }

        #[test]
        fn a_stream_continues_in_a_background_tab() {
            let mut a = launched(80, 25);
            a.open_chat_tab(None);
            let chat = a.focused();
            a.chat_send(chat, "hi");
            press(&mut a, "b1");
            assert_eq!(a.focused(), PaneId::FIRST);
            a.update(delta(chat, 1, "Hel"));
            a.update(delta(chat, 1, "lo"));
            a.update(finish(chat, 1));
            press(&mut a, "b2");
            assert_eq!(a.focused(), chat);
            assert_eq!(last(&a, chat), ("Hello".into(), MsgStatus::Complete));
            assert_eq!(chat_of(&a, chat).phase(), Phase::Idle);
        }

        #[test]
        fn a_stream_continues_during_copy_and_leaves_the_mode_alone() {
            let mut a = streaming();
            press(&mut a, "h");
            assert_eq!(a.focused(), PaneId::FIRST);
            press(&mut a, "[");
            assert!(matches!(a.input(), InputMode::Copy(_)));
            let mode = a.input();
            a.update(delta(chat_id(), 1, "Hel"));
            a.update(finish(chat_id(), 1));
            assert_eq!(a.input(), mode);
            assert_eq!(a.focused(), PaneId::FIRST);
            assert_eq!(last(&a, chat_id()), ("Hel".into(), MsgStatus::Complete));
        }

        #[test]
        fn a_stream_continues_across_zoom_and_focus_changes() {
            let mut a = streaming();
            press(&mut a, "h");
            press(&mut a, "wz");
            a.update(delta(chat_id(), 1, "Hel"));
            press(&mut a, "wz");
            press(&mut a, "l");
            a.update(delta(chat_id(), 1, "lo"));
            press(&mut a, "h");
            a.update(finish(chat_id(), 1));
            assert_eq!(last(&a, chat_id()), ("Hello".into(), MsgStatus::Complete));
            assert_eq!(chat_of(&a, chat_id()).phase(), Phase::Idle);
        }

        #[test]
        fn events_for_a_shell_or_an_unknown_pane_are_dropped() {
            let mut a = streaming();
            a.take_dirty();
            for id in [PaneId::FIRST, PaneId::for_test(99)] {
                assert_eq!(a.update(delta(id, 1, "x")), vec![]);
            }
            assert!(!a.take_dirty());
            assert_eq!(a.notice(), None);
        }

        #[test]
        fn an_event_of_another_turn_is_dropped() {
            let mut a = streaming();
            a.take_dirty();
            assert_eq!(a.update(delta(chat_id(), 7, "x")), vec![]);
            assert_eq!(
                chat_of(&a, chat_id()).phase(),
                Phase::Waiting { slow: false }
            );
            assert!(!a.take_dirty());
        }

        // The runtime stops at 1 MiB first; if the state still hits the cap it
        // asks for exactly one cancel.
        #[test]
        fn a_state_that_hits_the_cap_asks_for_exactly_one_cancel() {
            let mut a = streaming();
            let big = "a".repeat(ANSWER_CAP + 1);
            assert_eq!(
                a.update(delta(chat_id(), 1, &big)),
                vec![Effect::ChatCancel(chat_id())]
            );
            assert_eq!(a.update(delta(chat_id(), 1, "more")), vec![]);
            assert_eq!(last(&a, chat_id()).1, MsgStatus::Truncated);
        }

        // The cap reported by the runtime (Error(Truncated)) needs no cancel.
        #[test]
        fn a_truncated_error_from_the_runtime_asks_for_no_cancel() {
            let mut a = streaming();
            a.update(delta(chat_id(), 1, &"a".repeat(ANSWER_CAP)));
            let truncated = AppEvent::Chat(chat_id(), 1, StreamEvent::Error(ChatError::Truncated));
            assert_eq!(a.update(truncated), vec![]);
            assert_eq!(
                last(&a, chat_id()),
                ("a".repeat(ANSWER_CAP), MsgStatus::Truncated)
            );
        }

        // Task 5.2: closing.
        #[test]
        fn closing_a_streaming_chat_cancels_it_and_drops_its_late_events() {
            let mut a = streaming();
            a.update(delta(chat_id(), 1, "Hel"));
            press(&mut a, "wq");
            let effects = a.update(key('y'));
            assert!(
                effects.contains(&Effect::ChatCancel(chat_id())),
                "{effects:?}"
            );
            assert!(
                !effects.iter().any(|e| matches!(e, Effect::ClosePane(_))),
                "{effects:?}"
            );
            assert!(a.pane_view(chat_id()).is_none(), "the pane is gone");
            a.take_dirty();
            for event in [
                delta(chat_id(), 1, "lo"),
                finish(chat_id(), 1),
                AppEvent::Chat(chat_id(), 1, StreamEvent::Error(ChatError::Interrupted)),
            ] {
                assert_eq!(a.update(event), vec![]);
            }
            assert!(!a.take_dirty());
            assert_eq!(a.focused(), PaneId::FIRST);
        }

        #[test]
        fn closing_a_tab_cancels_every_streaming_chat_in_it() {
            let mut a = launched(80, 25);
            a.open_chat_tab(None);
            let one = a.focused();
            // A split from a chat is a shell; the second chat opens next to it.
            press(&mut a, "wv");
            let shell = a.focused();
            a.open_chat(None);
            let two = a.focused();
            for id in [one, two] {
                assert_eq!(a.chat_send(id, "hi").len(), 1);
            }
            press(&mut a, "tc");
            let effects = a.update(key('y'));
            let chats: Vec<_> = effects
                .iter()
                .filter_map(|e| match e {
                    Effect::ChatCancel(id) => Some(*id),
                    _ => None,
                })
                .collect();
            assert_eq!(chats.len(), 2, "{effects:?}");
            assert!(chats.contains(&one) && chats.contains(&two), "{effects:?}");
            let closed: Vec<_> = effects
                .iter()
                .filter_map(|e| match e {
                    Effect::ClosePane(id) => Some(*id),
                    _ => None,
                })
                .collect();
            assert_eq!(closed, vec![shell], "{effects:?}");
            assert_eq!(a.tab_count(), 1);
            a.take_dirty();
            for id in [one, two] {
                assert_eq!(a.update(delta(id, 1, "late")), vec![], "{id:?}");
            }
            assert!(!a.take_dirty());
        }

        #[test]
        fn quitting_asks_the_runtime_to_stop_and_emits_only_the_batch_close() {
            let mut a = streaming();
            press(&mut a, "q");
            assert_eq!(
                a.update(key('y')),
                vec![Effect::BatchClose(chat_id()), Effect::Quit]
            );
            // The runtime stops every turn on Quit; the state stays readable.
            assert_eq!(
                chat_of(&a, chat_id()).phase(),
                Phase::Waiting { slow: false }
            );
        }

        // Task 4.4 enforcement: a chat never schedules or blocks a detection.
        #[test]
        fn chat_traffic_neither_starts_nor_clears_a_detection() {
            let mut a = streaming();
            assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
            a.update(delta(chat_id(), 1, "x"));
            a.update(finish(chat_id(), 1));
            assert_eq!(a.request_detection(), vec![], "still in flight");
            a.update(AppEvent::EnginesDetected(Detection::default()));
            assert_eq!(a.request_detection(), vec![Effect::DetectEngines]);
            let send = a.chat_send(chat_id(), "again");
            assert!(
                matches!(send.as_slice(), [Effect::ChatSend { .. }]),
                "{send:?}"
            );
        }
    }
}
