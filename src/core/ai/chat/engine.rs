//! The contract between the chat core and an engine adapter: what a turn
//! sends and what a stream may say back, and whether an engine can be used.
//! Pure data and functions, no IO.

use crate::core::tasks::board_view::BoardText;
use std::{path::PathBuf, time::Duration};

use super::guidance::guidance;
use super::{
    adapters::{self, adapter_for},
    approval::ApprovalAsk,
    budget, opencode,
    usage::TurnUsage,
};
use crate::core::ai::orchestra::run::cheap_listed;
use crate::core::ai::{
    CATALOG, Detection, Kind, Status,
    cloud::is_ollama_cloud_model,
    config::{AiConfig, Assignment, LocalOnlySource, LocalRule, Profile, Task, local_rule},
    gguf,
    jail::JailSupport,
    orchestra::{
        RunId,
        run::{Roster, RunLimits},
    },
    status_text,
    tools::{
        Locality, registry::FamilySet, report::RunReport, servers::Qualified, wiring::McpWire,
    },
};

/// Who wrote a message.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    User,
    Assistant,
}

/// One message as it is sent to an engine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
}

/// Everything one turn sends to an engine.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChatRequest {
    pub engine: String,
    pub model: Option<String>,
    pub system: String,
    /// The project-memory block (data, already sanitized and delimited), when
    /// one arrived for the conversation. Apart from `system` and from the
    /// history: the adapter puts it after the system prompt (servers) or
    /// first on stdin (CLIs, never argv).
    pub memory: Option<String>,
    pub messages: Vec<ChatMessage>,
    /// Whether the turn offers the engine tools. Off unless the app asked for
    /// them for an engine that passed its check ([`tools_for`]). No adapter
    /// reads it yet: only the runtime does, to open the turn's tool session,
    /// so the bytes an engine receives do not depend on it.
    pub tools: Tools,
    /// Which tool families the turn offers, and so which built-in names a call
    /// may use. [`FamilySet::LEGACY`] until a toggle turns more on.
    pub families: FamilySet,
    /// The conversation read GitHub text: set by the app for every turn that
    /// offers tools. Only the runtime reads it, to make an Ollama `*-cloud`
    /// model ask for a file read; no adapter does, so the bytes an engine
    /// receives do not depend on it.
    pub github_read: bool,
    /// The GitHub block still holds: read and not lifted. `run_shell` goes by
    /// it.
    pub shell_blocked: bool,
    /// The messages of this turn that the user typed by key, for `run_shell`:
    /// nothing pasted, queued, restored or written by a model, and nothing
    /// while the block holds. No adapter reads it.
    pub typed: Vec<String>,
    /// Local-only mode was on when the app built the turn. Only the runtime
    /// reads it, to start just the `local = true` MCP servers; no adapter
    /// does, so the bytes an engine receives do not depend on it.
    pub local_only: Option<LocalOnlySource>,
    /// The connector names the chat's loadout allows (agent-profiles P3):
    /// `None` narrows nothing. Only the runtime reads it, to start no server
    /// outside the list; no adapter does. It can only narrow: a name that is
    /// not a configured, enabled, active server starts nothing.
    pub connectors: Option<Vec<String>>,
    /// The Windows drive folder the user let this chat write in (openspec
    /// `wsl-drive-access`, D7): set by the app for every turn that offers
    /// tools, from the chat's grant. Only the runtime reads it, for the
    /// turn's tool host; no adapter does.
    pub drive_grant: Option<std::path::PathBuf>,
    /// What only Ollama's chat API reads. Empty unless the runtime stamps it
    /// on an Ollama turn, so no other engine's bytes depend on it.
    pub ollama: OllamaWire,
    /// The prompt-cache options of the local servers, set by the runtime
    /// from the config when the turn starts. Ollama's `keep_alive` is sent
    /// unset too, as [`DEFAULT_KEEP_ALIVE`](crate::core::ai::DEFAULT_KEEP_ALIVE).
    pub cache: crate::core::ai::CacheOptions,
    /// Whether the turn leaves the machine, judged once when the turn starts
    /// (`LiveServers::cloud_of`) and used by the request mask, the tool
    /// results and the notes alike. `None` until the runtime stamps it; no
    /// adapter reads it, so the bytes an engine receives do not depend on it.
    pub cloud: Option<bool>,
}

/// The per-turn options Ollama takes beside the messages. Every turn of a
/// model carries the same value, so Ollama never reloads it because of it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct OllamaWire {
    /// `options.num_ctx`: the context window to load the model with.
    pub num_ctx: Option<usize>,
}

/// What an orchestrator turn hands the runtime beside its request (D5): the
/// availability of every task as the app resolved it from the menu, and what
/// the run's workers need. The runtime never reads the configuration.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct OrchSend {
    pub roster: Roster,
    /// The conversation's profile: the workers' prompts come from it.
    pub profile: Profile,
    /// Each worker's deadline (`worker_timeout_secs`).
    pub deadline: Duration,
    /// How many workers run at once, how many a run may spawn and how long it
    /// may last.
    pub limits: RunLimits,
    /// What the AI menu allows the workers this turn spawns (D17).
    pub ceiling: FamilySet,
    /// What the user asked, verbatim: kept for the run's ledger (S4).
    pub goal: String,
    /// The open run this turn continues (S4, D8) instead of starting one.
    pub attach: Option<RunId>,
}

/// Whether a turn offers tools.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub enum Tools {
    #[default]
    Off,
    On {
        /// The cwd the chat was opened from: what a relative path is read
        /// against.
        origin: Option<PathBuf>,
        /// The session the engine connects to, set by the runtime once it
        /// has opened the turn's socket. The app never sets it. Boxed so the
        /// request stays small (`SendOutcome` carries one).
        mcp: Option<Box<McpWire>>,
        /// The tools of the user MCP servers of this chat, qualified. Empty
        /// until the runtime has started the servers for the turn.
        /// Boxed like `mcp`, so the request stays small.
        external: Box<Qualified>,
    },
}

/// The CLIs whose manual MCP check passed (D12). An engine joins in the commit
/// that follows its check; one outside the set carries `Tools::Off` and stays
/// byte-identical to a build without tools. The check passed for the first four
/// on 2026-10-17 and for llamacpp on 2026-11-07 (Qwen2.5-7B-Instruct Q4_K_M on
/// llama-server b11935 with `--jinja`).
pub const MCP_VERIFIED: &[&str] = &["claude", "codex", "gemini", "ollama", "llamacpp"];

/// The tools of a turn on `engine`: on only when the user has tools enabled
/// and the engine is in `verified`.
pub fn tools_for(engine: &str, enabled: bool, origin: Option<PathBuf>, verified: &[&str]) -> Tools {
    if enabled && verified.contains(&engine) {
        Tools::On {
            origin,
            mcp: None,
            external: Box::default(),
        }
    } else {
        Tools::Off
    }
}

/// Why a stream finished normally.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Finish {
    Stop,
    Length,
}

/// Why a stream failed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ChatError {
    /// The stream ended without a final event.
    Interrupted,
    /// The answer grew past the cap.
    Truncated,
    /// The engine or the transport reported a problem.
    Failed(String),
    /// The jail helper could not enforce the rules, so the CLI never ran. The
    /// text is why (sanitized, may be empty).
    Jail(String),
}

/// Identifies one tool call within a turn. The host that runs the call hands
/// them out, so a `ToolResult` can only name a call the host announced.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct CallId(pub u64);

/// How a tool call ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolStatus {
    Ok,
    Error,
    /// Not run: refused or not approved. A timer never approves.
    Denied,
}

/// Whether a call did its work, apart from [`ToolStatus`]: a command that
/// failed, or that was only typed, still has a result to tell.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Work {
    Done,
    Failed,
    /// Nobody knows: a command in the user's pane tells no exit status.
    Unknown,
}

impl From<ToolStatus> for Work {
    fn from(status: ToolStatus) -> Self {
        match status {
            ToolStatus::Ok => Self::Done,
            ToolStatus::Error | ToolStatus::Denied => Self::Failed,
        }
    }
}

impl ToolStatus {
    /// The word a result row shows.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Error => "error",
            Self::Denied => "denied",
        }
    }
}

/// The user's answer to an approval, as the host receives it. The wording
/// follows the write action: `Sent` also means "allowed" for a read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Decision {
    /// Allowed. For `run_in_pane` it means the command was typed (`y` on a
    /// command that did not run, or the user's own send): the app
    /// answers it only once every accept-time check passed and the write was
    /// handed to the pane, so the result row and the model's text may say so.
    /// A check that fails (a full-screen app, a shell that cannot take a
    /// multi-line paste) is a `Denied` with the reason instead.
    Sent,
    /// `Sent` for a command typed, not run, with the reason `y` in `run` mode
    /// did not run it (a half-typed line, a program in the pane...); the model
    /// is told it has not run and why.
    SentNotRun(&'static str),
    /// `Sent` for a command typed into the pane the user knows as number
    /// `.0`; the result row names it. No mode types without a prompt now.
    Typed(usize),
    /// Nothing was typed: pane number `.0` has a program in the foreground
    /// (or the runtime cannot tell). Carries the number so the reason can name
    /// the pane; the host words it as `pane N is running a program`.
    Busy(usize),
    /// Why nothing was done; short, and it goes back to the model.
    Denied(&'static str),
    /// Allowed with no prompt: by the chat's approval mode, a read or a search
    /// that `run` lets go, or by a user server's own level, a call the host
    /// marked `unasked` (`approval::answers_itself`). Never the user's `y`:
    /// it allows nothing else in the turn, and the host takes it only where
    /// its own ask allowed it, keeping a read in the root as it opens the file.
    Unprompted,
    /// The app's answer for a pane's own batch while the user holds
    /// auto-apply: the standing consent of an earlier `a`. The host takes it
    /// for a reviewable batch of a chat pane that is not on a Windows drive
    /// folder, and nowhere else; every other call denies it.
    Standing,
}

/// What a waiting call is finally told: the user's `Decision`, or, for a
/// command the app ran, the report of the run. `Decision` stays `Copy`; the
/// report travels boxed so the channel stays small.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Answer {
    Decided(Decision),
    Ran(Box<RunReport>),
    /// The user approved the frozen text of a pane's screen (`read_pane`):
    /// the only answer that releases it.
    Screen(ScreenText),
    /// The app's answer to `board_read`: the only answer that releases it.
    Board(BoardText),
    /// The app's answer to `memory_note`, once the note was written or
    /// refused. Fixed text only: no answer carries the note.
    Noted(NoteAnswer),
}

/// What `memory_note` is told. The texts are the app's own, never the note's.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NoteAnswer {
    /// The note was written, under this id.
    Saved(String),
    /// A rule refused it (memory off, no project, a limit, the screen).
    Refused(&'static str),
    /// The write failed.
    Failed(&'static str),
}

/// The text of a screen the user approved. Its `Debug` shows the size only:
/// a screen never reaches a log.
#[derive(Clone, PartialEq, Eq)]
pub struct ScreenText(pub String);

impl std::fmt::Debug for ScreenText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ScreenText({} bytes)", self.0.len())
    }
}

impl From<Decision> for Answer {
    fn from(decision: Decision) -> Self {
        Self::Decided(decision)
    }
}

/// Whether the adapter of `engine` keeps what a tool returns on this machine.
/// `None` for an engine that is not in the catalog.
pub fn locality(engine: &str) -> Option<Locality> {
    CATALOG
        .iter()
        .find(|e| e.id == engine)
        .map(|e| e.kind.locality())
}

/// A token count as a row shows it: exact below a thousand, then `12.3k`,
/// then `1.2M` (where `k` would round up to `1000.0k`).
fn tokens(count: u64) -> String {
    match count {
        0..1000 => count.to_string(),
        1000..999_950 => format!("{:.1}k", count as f64 / 1000.0),
        _ => format!("{:.1}M", count as f64 / 1e6),
    }
}

/// What a turn used, as the CLI or server reported it. Never estimated: an
/// engine that reports nothing emits no `Usage` at all.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Usage {
    /// Prompt tokens, cached ones included.
    pub input: u64,
    pub output: u64,
    /// The cost in millionths of a US dollar, when the CLI reports one.
    pub cost_micros: Option<u64>,
}

impl Usage {
    /// The worker-row figure of a turn's report: the prompt count adds the
    /// cache reads and writes to the fresh tokens, so it means the same for
    /// every engine. `None` unless both the input and output counts were
    /// reported: a missing one is not zero.
    pub fn from_turn(turn: &TurnUsage) -> Option<Self> {
        let (input, output) = turn.input.zip(turn.output)?;
        let cached = [turn.cache_read, turn.cache_write]
            .into_iter()
            .flatten()
            .fold(0u64, u64::saturating_add);
        Some(Self {
            input: input.saturating_add(cached),
            output,
            cost_micros: turn.cost_micros,
        })
    }

    /// The sum of two reports. The cost is known only when both reports
    /// carry one: a missing cost is never counted as zero, and a partial sum
    /// would read as the whole.
    pub fn plus(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            cost_micros: self
                .cost_micros
                .zip(other.cost_micros)
                .map(|(a, b)| a.saturating_add(b)),
        }
    }

    /// The report as a row shows it: `12.3k in 450 out $0.0049`. The cost is
    /// left out when the engine did not report one.
    pub fn label(&self) -> String {
        let mut text = format!("{} in {} out", tokens(self.input), tokens(self.output));
        if let Some(micros) = self.cost_micros {
            // Under half a unit of the fourth decimal it would read `$0.0000`.
            if (1..50).contains(&micros) {
                text.push_str(" <$0.0001");
            } else {
                text.push_str(&format!(" ${:.4}", micros as f64 / 1e6));
            }
        }
        text
    }

    /// `cost_micros` of a cost in dollars, when it is a usable number.
    pub fn micros(dollars: f64) -> Option<u64> {
        (dollars.is_finite() && dollars >= 0.0).then(|| (dollars * 1e6).round() as u64)
    }
}

/// What an adapter task reports about one turn.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum StreamEvent {
    /// No byte arrived yet and the wait is getting long.
    Slow,
    /// The runtime read part of a server reply, so its idle clock restarted
    /// now. Sent for any read, at most once per second and best effort, for
    /// the whole reply, whatever the app does with its content. It is not a
    /// byte of the answer.
    Reading,
    Delta(String),
    /// Something the user should know about how this turn runs, as one line
    /// (a CLI that runs without its jail). Shown once per pane.
    Notice(String),
    /// A piece of the engine's reasoning, kept apart from the answer.
    ThinkingDelta(String),
    /// What the external MCP tools the runtime handed this turn weigh, in
    /// estimated tokens (#556); 0 when none apply any more. Sent once the
    /// runtime resolved them, before the engine runs, so the app can count
    /// them in the fill and reserve them for the next turn. With them, the
    /// servers that run and offer them, by name.
    ExternalTools(usize, Vec<String>),
    /// What the guard masked in what this turn sends to a cloud engine: new
    /// secrets (one-way `[REDACTED]`) and new personal data items. Sent once,
    /// before the engine runs, only when a count is not zero. Unlike `Notice`
    /// it is never deduplicated: each turn that masks something says so.
    Masked {
        secrets: usize,
        personal: usize,
    },
    /// A tool call the host is about to run. Produced by the host that
    /// executes it, never decoded from answer text. `approval` is set when the
    /// call waits for the user. It is boxed so the event stays small: every
    /// adapter result carries one.
    ToolCall {
        id: CallId,
        name: String,
        summary: String,
        approval: Option<Box<ApprovalAsk>>,
        /// The placeholders (`[EMAIL_1]`) the host replaced by their real
        /// values in a call that can reach the network: no mode answers such
        /// an ask by itself. Empty for any other call.
        restored: Vec<String>,
        /// The MCP server of the user the tool belongs to and its own name
        /// there, also when the call is refused and asks nothing. Boxed as
        /// `approval` is.
        server: Option<Box<(String, String)>>,
    },
    /// The command of the call `id` runs: its last lines, cleaned and
    /// redacted. The first one comes as it starts. It is shown, never stored
    /// and never sent to a model.
    ToolLive {
        id: CallId,
        lines: Vec<String>,
    },
    /// The program of the call `id` is over, its result not there yet: what it
    /// changed is being looked at. Nothing is left to stop.
    ToolEnded {
        id: CallId,
    },
    /// The end of the call `id`, exactly one per `ToolCall`.
    ToolResult {
        id: CallId,
        status: ToolStatus,
        summary: String,
        work: Work,
    },
    /// `gh` is about to be started for a GitHub tool call. Produced by the
    /// host just before the spawn, so it comes before any result of the call
    /// and starts the conversation's auto-run block, whatever `gh` then does.
    GithubStarted,
    /// The runtime handed the model, between two tool rounds, this text the
    /// user queued while the turn ran (chat-turn-input): it went as a user
    /// message after the round's tool results. It is the user's own text.
    NoteTaken(String),
    /// What the requests of the turn that ended so far used, all together:
    /// each one replaces the last and [`Self::Usage`] replaces them all. Only
    /// to show while the turn runs; a turn that is cut keeps the last one.
    UsageSoFar(Box<TurnUsage>),
    /// What the turn used, as the engine reported it. Sent before the final
    /// event: nothing after `Done` or `Error` is delivered.
    Usage(Box<TurnUsage>),
    Done(Finish),
    Error(ChatError),
}

/// The System lines that tell what the guard masked this turn: one per kind
/// with a count above zero, singular for one.
pub fn masked_lines(secrets: usize, personal: usize) -> Vec<String> {
    let mut lines = Vec::new();
    match secrets {
        0 => {}
        1 => lines.push("1 secret masked before sending".to_owned()),
        n => lines.push(format!("{n} secrets masked before sending")),
    }
    match personal {
        0 => {}
        1 => lines.push("1 personal data item replaced before sending".to_owned()),
        n => lines.push(format!("{n} personal data items replaced before sending")),
    }
    lines
}

impl StreamEvent {
    /// The usage event of a turn. Boxed so the event stays small: every
    /// adapter result carries one.
    pub fn usage(usage: TurnUsage) -> Self {
        Self::Usage(Box::new(usage))
    }
}

/// What the chat pane may do with the engine assigned to the `chat` task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Availability {
    Ready {
        engine: String,
        model: Option<String>,
    },
    Unassigned,
    /// Local-only mode is on and the engine is a cloud engine: it is not
    /// used, and nothing replaces it. `model` is set only when a model, not
    /// the engine, is the cloud part.
    LocalOnly {
        engine: String,
        model: Option<String>,
        /// What requires local only: the global switch or a project entry.
        by: LocalOnlySource,
    },
    /// No detection result has arrived yet.
    Checking,
    /// The engine is not available; carries its id and status text.
    Undetected {
        engine: String,
        status: String,
    },
    Unsupported {
        engine: String,
    },
    NoJail {
        engine: String,
        /// Why this system cannot jail it, with what to do.
        reason: String,
    },
    /// The system can jail, but the jail refuses this CLI's layout.
    Refused {
        engine: String,
        /// Which layout and what to do about it.
        reason: String,
    },
    GatedOff {
        engine: String,
    },
    /// The CLI is older than the argv chat runs it with needs (claude today):
    /// the turn never starts. `version` is the detected `x.y.z`.
    Outdated {
        engine: String,
        version: String,
    },
    /// The CLI is not a version lazarobox drives (opencode needs major 2): the
    /// turn never starts. `version` is the detected `x.y.z`, or `unknown`.
    UnsupportedVersion {
        engine: String,
        version: String,
    },
    NoModel {
        engine: String,
    },
    ModelMissing {
        engine: String,
        model: String,
    },
    /// A role's own model cannot run and its task's would expose the content
    /// more (#765): a cloud engine for a local model, or another cloud
    /// provider. Nothing replaces it; `reason` names both models.
    NoFallback {
        reason: String,
    },
    /// A llama.cpp server is up but serves other ids than the configured
    /// model (its `--alias` differs). Nothing is missing: llama.cpp cannot
    /// download, so this is a naming mismatch. `served` may be empty.
    ModelNotServed {
        engine: String,
        model: String,
        served: Vec<String>,
        port: u16,
    },
    /// An unmanaged llamacpp whose selected model names exactly one local
    /// GGUF, with the server stopped: not ready until a user action adopts
    /// `file` as the managed server (`App::adopt_for`), which makes it
    /// `Ready`. Only a send, a summary the user asks for or a model picked
    /// for a failed worker adopts; background work (compaction, digest) and a
    /// worker task never do, and treat it as not ready.
    Adoptable {
        engine: String,
        model: String,
        file: PathBuf,
    },
    /// A managed llama-server serves one model, and this task's model names
    /// another local GGUF: it would silently run on `serving` (its file
    /// name), so it is not ready.
    OtherModel {
        engine: String,
        model: String,
        serving: String,
    },
    /// llama-server is installed but not running, and no single local GGUF
    /// can be started for the selected model. `local_models`: whether the
    /// machine has any GGUF file at all; `port` is where it is looked for.
    Stopped {
        engine: String,
        port: u16,
        local_models: bool,
    },
}

impl Availability {
    /// What the availability is once an adoptable model is adopted: `Ready`.
    /// Read-only gates ask this ("can a turn go?"); only a path that also
    /// adopts (`App::adopt_for`) may then run on it.
    pub fn adopted(&self) -> Self {
        match self {
            Self::Adoptable { engine, model, .. } => Self::Ready {
                engine: engine.clone(),
                model: Some(model.clone()),
            },
            other => other.clone(),
        }
    }
}

/// Resolves the engine of the `chat` task. Pure, never changes the
/// assignment and never picks another engine.
pub fn availability(
    cfg: &AiConfig,
    detection: Option<&Detection>,
    jail: JailSupport,
) -> Availability {
    availability_for(Task::Chat, cfg, detection, jail)
}

/// Resolves the engine of any task through its effective assignment (its
/// own, else `general`). Same rules as chat, and still pure: an unusable
/// engine is reported, never replaced by another.
pub fn availability_for(
    task: Task,
    cfg: &AiConfig,
    detection: Option<&Detection>,
    jail: JailSupport,
) -> Availability {
    availability_under(task, cfg, &global_rule(cfg), detection, jail)
}

/// `availability_for` under the local-only rule of one chat (its project as
/// well as the global switch).
pub fn availability_under(
    task: Task,
    cfg: &AiConfig,
    rule: &LocalRule,
    detection: Option<&Detection>,
    jail: JailSupport,
) -> Availability {
    availability_for_with(task, cfg, rule, detection, jail, GATED_OFF, &has_adapter)
}

/// What a role (#765) with a row of its own runs on.
pub enum RoleChoice {
    /// The role has no row: it runs as its task, as before roles.
    Unset,
    /// Its own model.
    Own(Availability),
    /// Its model cannot run here, so its task's does; the line that says so.
    Fallback(String),
}

/// Resolves the row of `role` under the chat's `rule`. `adopts` is true for a
/// turn the user sends, which may start the llama-server the row names; a
/// worker never does.
pub fn role_choice(
    role: Task,
    cfg: &AiConfig,
    rule: &LocalRule,
    detection: Option<&Detection>,
    jail: JailSupport,
    adopts: bool,
) -> RoleChoice {
    let Some(parent) = role.parent() else {
        return RoleChoice::Unset;
    };
    if cfg.get(role).engine.is_none() {
        return RoleChoice::Unset;
    }
    let own = availability_under(role, cfg, rule, detection, jail);
    match own {
        Availability::Ready { .. } | Availability::Checking => RoleChoice::Own(own),
        Availability::Adoptable { .. } if adopts => RoleChoice::Own(own),
        other => {
            let why = guidance(&other).unwrap_or_default();
            let (used, _) = cfg.resolve(parent);
            let mine = cfg.resolve(role).0;
            let task = availability_under(parent, cfg, rule, detection, jail).adopted();
            let way = match &other {
                Availability::ModelMissing { engine, model } if engine == "ollama" => {
                    format!("download it (ollama pull {model})")
                }
                Availability::ModelMissing { model, .. } => format!("download {model}"),
                _ => format!("start {}", mine.engine.as_deref().unwrap_or_default()),
            };
            if let Some(reason) = no_fallback(role, parent, &mine, &task, detection, (&way, &why)) {
                return RoleChoice::Own(Availability::NoFallback { reason });
            }
            let model = match used.engine {
                Some(engine) => format!(
                    " ({engine} \u{203a} {})",
                    used.model.as_deref().unwrap_or("default")
                ),
                None => String::new(),
            };
            RoleChoice::Fallback(format!(
                "{}: {why}; using {} instead{model}",
                role.id(),
                parent.id()
            ))
        }
    }
}

/// Why `role` may not run on its task's model: a fallback never goes from a
/// local model to a cloud engine, nor from one cloud provider to another.
/// `None` when it may, or when the task cannot run either.
fn no_fallback(
    role: Task,
    parent: Task,
    mine: &Assignment,
    task: &Availability,
    detection: Option<&Detection>,
    (way, why): (&str, &str),
) -> Option<String> {
    let Availability::Ready { engine, model } = task else {
        return None;
    };
    let own = mine.engine.as_deref()?;
    let local = cheap_listed(detection, own, mine.model.as_deref());
    if cheap_listed(detection, engine, model.as_deref()) || (!local && own == engine) {
        return None;
    }
    let other = format!(
        "{engine} \u{203a} {}",
        model.as_deref().unwrap_or("default")
    );
    let never = if local {
        "a local model never falls back to a cloud one"
    } else {
        "a cloud model never falls back to another provider"
    };
    Some(format!(
        "{}: {way} or pick {other} for it (Ctrl+Space m). Not moved from \
         {own} \u{203a} {} to {}: {never}. {why}",
        role.id(),
        mine.model.as_deref().unwrap_or("default"),
        parent.id(),
    ))
}

/// The rule the global switch alone gives: what a caller with no chat uses.
pub fn global_rule(cfg: &AiConfig) -> LocalRule {
    local_rule(cfg.local_only().then(|| cfg.local_only_source()), None)
}

/// The CLIs whose manual check failed. None yet: the checks run in C13-C15.
const GATED_OFF: &[&str] = &[];

/// CLIs that must never start without a working jail.
pub(crate) const JAIL_REQUIRED: &[&str] = &["codex", "gemini", "opencode"];

/// `availability` with an explicit list of CLIs whose manual check failed and
/// the test that says which engines have an adapter (so the jail and gate
/// rules stay testable for engines whose adapter has not landed).
pub fn availability_with(
    cfg: &AiConfig,
    detection: Option<&Detection>,
    jail: JailSupport,
    gated_off: &[&str],
    adapter_exists: &dyn Fn(&str) -> bool,
) -> Availability {
    availability_for_with(
        Task::Chat,
        cfg,
        &global_rule(cfg),
        detection,
        jail,
        gated_off,
        adapter_exists,
    )
}

/// Whether local-only mode refuses `engine` with `model`: a cloud CLI, or an
/// Ollama model served by Ollama's cloud. The one check of availability and of
/// the work in flight when the mode is turned on.
pub fn refused_by_local_only(
    cfg: &AiConfig,
    detection: Option<&Detection>,
    engine: &str,
    model: Option<&str>,
) -> bool {
    refused_by_rule(&global_rule(cfg), detection, engine, model)
}

/// [`refused_by_local_only`] under a given rule.
pub fn refused_by_rule(
    rule: &LocalRule,
    detection: Option<&Detection>,
    engine: &str,
    model: Option<&str>,
) -> bool {
    rule.required()
        && (CATALOG
            .iter()
            .any(|e| e.id == engine && matches!(e.kind, Kind::Cli))
            || engine == "ollama"
                && model
                    .filter(|m| !m.is_empty())
                    .is_some_and(|m| is_ollama_cloud_model(detection, m)))
}

/// The one local GGUF a turn on an unmanaged, installed but stopped
/// llama-server adopts as the managed model: the file `model` names (full
/// path, or file stem) when exactly one local file matches. `None` when
/// managed already, not installed or running, or none or several match.
pub fn adoptable_gguf(cfg: &AiConfig, detection: &Detection, model: &str) -> Option<PathBuf> {
    let stopped = detection
        .engines
        .iter()
        .any(|s| s.id == "llamacpp" && s.status == Status::NotRunning);
    if cfg.managed().is_some() || !stopped || model.is_empty() {
        return None;
    }
    match gguf::matching(&detection.local_models, &detection.local_real, model).as_slice() {
        [one] => Some(one.to_path_buf()),
        _ => None,
    }
}

/// `availability_for` with the explicit gate list and adapter test.
pub fn availability_for_with(
    task: Task,
    cfg: &AiConfig,
    rule: &LocalRule,
    detection: Option<&Detection>,
    jail: JailSupport,
    gated_off: &[&str],
    adapter_exists: &dyn Fn(&str) -> bool,
) -> Availability {
    let (assignment, _) = cfg.resolve(task);
    let Some(engine) = assignment.engine else {
        return Availability::Unassigned;
    };
    if let Some(by) = rule.by()
        && refused_by_rule(rule, detection, &engine, assignment.model.as_deref())
    {
        let model = assignment
            .model
            .filter(|m| !m.is_empty() && engine == "ollama");
        return Availability::LocalOnly {
            engine,
            model,
            by: by.clone(),
        };
    }
    if !adapter_exists(&engine) {
        return Availability::Unsupported { engine };
    }
    let Some(detection) = detection else {
        return Availability::Checking;
    };
    // A llama-server that lazarobox starts itself only needs its binary: the
    // turn starts it. It ignores the model name, so none is looked up. It
    // returns before the jail and gated-off checks, which never apply to
    // llamacpp (pinned by a test).
    if engine == "llamacpp"
        && let Some(server) = cfg.managed()
        && detection
            .engines
            .iter()
            .any(|s| s.id == engine && matches!(s.status, Status::Available | Status::NotRunning))
    {
        let model = assignment
            .model
            .filter(|m| !m.is_empty())
            .unwrap_or_else(|| server.model.display().to_string());
        let named = gguf::matching(&detection.local_models, &detection.local_real, &model);
        if let [one] = named.as_slice()
            && *one != server.model
        {
            return Availability::OtherModel {
                engine,
                model,
                serving: gguf::label(&server.model),
            };
        }
        return Availability::Ready {
            engine,
            model: Some(model),
        };
    }
    // A selected model that names exactly one local GGUF: not ready until a
    // user action adopts it as the managed server (see `adoptable_gguf`).
    if engine == "llamacpp"
        && let Some(model) = assignment.model.as_deref()
        && let Some(file) = adoptable_gguf(cfg, detection, model)
    {
        return Availability::Adoptable {
            engine,
            model: model.to_owned(),
            file,
        };
    }
    // Installed but stopped, and nothing to start by itself.
    if engine == "llamacpp"
        && detection
            .engines
            .iter()
            .any(|s| s.id == engine && s.status == Status::NotRunning)
    {
        return Availability::Stopped {
            engine,
            port: cfg.servers().port("llamacpp").unwrap_or_default(),
            local_models: !detection.local_models.is_empty(),
        };
    }
    let available = detection
        .engines
        .iter()
        .find(|s| s.id == engine)
        .filter(|s| s.status == Status::Available);
    let Some(state) = available else {
        let status = status_text(Some(detection), &engine);
        return Availability::Undetected { engine, status };
    };
    if engine == "claude"
        && let Some(version) = adapters::claude_old_version(state.version.as_deref())
    {
        return Availability::Outdated { engine, version };
    }
    if engine == "opencode"
        && let Some(version) = opencode::unsupported_version(state.version.as_deref())
    {
        return Availability::UnsupportedVersion { engine, version };
    }
    if let JailSupport::Unavailable(off) = jail
        && JAIL_REQUIRED.contains(&engine.as_str())
    {
        return Availability::NoJail {
            engine,
            reason: off.text_required(),
        };
    }
    // The system can jail, but this CLI's layout is refused: it would not
    // start. The reason names the layout and what to do.
    if JAIL_REQUIRED.contains(&engine.as_str())
        && let Some(reason) = &state.diagnostics.jail
    {
        return Availability::Refused {
            engine,
            reason: state
                .diagnostics
                .jail_full
                .clone()
                .unwrap_or_else(|| reason.clone()),
        };
    }
    if gated_off.contains(&engine.as_str()) {
        return Availability::GatedOff { engine };
    }
    let is_server = CATALOG
        .iter()
        .any(|e| e.id == engine && matches!(e.kind, Kind::Server { .. }));
    let model = assignment.model.filter(|m| !m.is_empty());
    if is_server {
        let Some(model) = model else {
            return Availability::NoModel { engine };
        };
        if !state.models.iter().any(|m| same_model(m, &model)) {
            if engine == "llamacpp" {
                let port = cfg.servers().port(&engine).unwrap_or_default();
                return Availability::ModelNotServed {
                    engine,
                    model,
                    served: state.models.clone(),
                    port,
                };
            }
            return Availability::ModelMissing { engine, model };
        }
        return Availability::Ready {
            engine,
            model: Some(model),
        };
    }
    Availability::Ready { engine, model }
}

/// A bare model name and the same name tagged `:latest` are one model.
fn same_model(a: &str, b: &str) -> bool {
    let bare = |m: &str| m.strip_suffix(":latest").unwrap_or(m).to_owned();
    bare(a) == bare(b)
}

/// Whether an adapter exists for the engine. Only the engines whose adapter
/// has landed can chat; the others (opencode) are unsupported.
pub fn has_adapter(id: &str) -> bool {
    adapter_for(id).is_some()
}

/// The most messages one turn sends.
pub const MAX_HISTORY_MESSAGES: usize = 40;
/// Character cap of the history for a local server (small default context).
pub const SERVER_HISTORY_CHARS: usize = 12_000;
/// Character cap of the history for a CLI.
pub const CLI_HISTORY_CHARS: usize = 100_000;

/// The history cap in characters for an engine: CLIs get the large one.
pub fn history_chars(engine: &str) -> usize {
    match CATALOG.iter().find(|e| e.id == engine).map(|e| e.kind) {
        Some(Kind::Cli) => CLI_HISTORY_CHARS,
        _ => SERVER_HISTORY_CHARS,
    }
}

/// The messages of one turn and whether older ones were left out.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Context {
    pub messages: Vec<ChatMessage>,
    pub omitted: bool,
}

/// The most recent messages that fit `MAX_HISTORY_MESSAGES` and `max_chars`,
/// oldest dropped first. The newest message is always kept whole. The window
/// starts on a user message, because chat APIs reject a leading assistant one;
/// any assistant messages that would lead it count as omitted.
pub fn build_context(history: &[ChatMessage], max_chars: usize) -> Context {
    fit(history, max_chars, |m| m.content.chars().count())
}

/// [`build_context`] counting estimated tokens instead of characters.
pub fn build_context_tokens(history: &[ChatMessage], max_tokens: usize) -> Context {
    fit(history, max_tokens, |m| budget::estimate_tokens(&m.content))
}

/// The window of [`build_context`], with each message weighed by `cost`.
fn fit(history: &[ChatMessage], max: usize, cost: impl Fn(&ChatMessage) -> usize) -> Context {
    let mut used = 0;
    let mut start = history.len();
    for (i, message) in history.iter().enumerate().rev() {
        let size = cost(message);
        let newest = i + 1 == history.len();
        let fits = history.len() - i <= MAX_HISTORY_MESSAGES && used + size <= max;
        if !newest && !fits {
            break;
        }
        used += size;
        start = i;
    }
    while start + 1 < history.len() && history[start].role == Role::Assistant {
        start += 1;
    }
    Context {
        messages: history[start..].to_vec(),
        omitted: start > 0,
    }
}

#[cfg(test)]
mod availability_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod tools_tests;
#[cfg(test)]
mod usage_tests;
