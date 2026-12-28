//! The `[ai]` and `[ai.tasks.*]` sections of `config.toml`: the saved engine
//! and model id of each AI task.

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use super::loadout::Loadout;
use super::marks::GlyphMode;
use super::tools::glob::Glob;
use super::tools::registry::{Family, FamilySet};
use super::{CATALOG, CacheOptions, KeepAlive, Kind, ServerPorts};
use crate::core::config::note_unknown_keys;

mod kits;
mod projects;
mod repo_policy;
mod usage;

pub use kits::{AgentKit, name_problem};
pub use projects::{LocalRule, ProjectEntry, local_rule, project_source};
pub use repo_policy::{POLICY_CAP, RepoPolicy, parse_policy};
pub use usage::UsageConfig;

/// The fixed set of AI tasks, in display order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Task {
    General,
    Code,
    Chat,
    Review,
    Summarize,
    /// The orchestrator role. Appended last so the slot indices of the five
    /// original tasks hold.
    Orchestrate,
    /// The worker role for direct, fully specified tasks. Appended after
    /// `Orchestrate` so earlier slot indices hold; never part of `SET_ALL`.
    Simple,
    /// The first acceptance judge; a role of the `ODD + RDD roles` section,
    /// never part of `SET_ALL`.
    JudgeA,
    /// The second acceptance judge.
    JudgeB,
    /// A role of the orchestrator flow (#765). Each role from here on has an
    /// optional row of its own and, without it, runs as its [`Task::parent`].
    Coordinator,
    ImplementCode,
    ImplementSimple,
    RiskLens,
    ResilienceLens,
    ReadabilityLens,
    ReliabilityLens,
    Refuter,
    Corrector,
}

impl Task {
    pub const ALL: [Self; 18] = [
        Self::General,
        Self::Code,
        Self::Chat,
        Self::Review,
        Self::Summarize,
        Self::Orchestrate,
        Self::Simple,
        Self::JudgeA,
        Self::JudgeB,
        Self::Coordinator,
        Self::ImplementCode,
        Self::ImplementSimple,
        Self::RiskLens,
        Self::ResilienceLens,
        Self::ReadabilityLens,
        Self::ReliabilityLens,
        Self::Refuter,
        Self::Corrector,
    ];

    /// Whether a cleared slot is absent from the file, not written empty.
    pub fn removable(self) -> bool {
        matches!(
            self,
            Self::Orchestrate | Self::Simple | Self::JudgeA | Self::JudgeB
        ) || self.parent().is_some()
    }

    /// The task a role runs as while it has no model of its own, or an
    /// unusable one. `None` for a task and for the judges, which have their
    /// own rule ([`AiConfig::resolve_judges`]).
    pub fn parent(self) -> Option<Self> {
        match self {
            Self::Coordinator => Some(Self::Orchestrate),
            Self::ImplementCode | Self::Corrector => Some(Self::Code),
            Self::ImplementSimple => Some(Self::Simple),
            Self::RiskLens
            | Self::ResilienceLens
            | Self::ReadabilityLens
            | Self::ReliabilityLens
            | Self::Refuter => Some(Self::Review),
            _ => None,
        }
    }

    /// The role of a worker the coordinator spawns as `kind`.
    pub fn role_of(kind: Self) -> Self {
        match kind {
            Self::Code => Self::ImplementCode,
            Self::Simple => Self::ImplementSimple,
            other => other,
        }
    }

    /// The roles `Set all ODD + RDD roles` and its aggregate cover.
    pub const ROLES: [Self; 11] = [
        Self::Coordinator,
        Self::ImplementCode,
        Self::ImplementSimple,
        Self::RiskLens,
        Self::ResilienceLens,
        Self::ReadabilityLens,
        Self::ReliabilityLens,
        Self::Refuter,
        Self::Corrector,
        Self::JudgeA,
        Self::JudgeB,
    ];

    /// The two acceptance judges, in order.
    pub const JUDGES: [Self; 2] = [Self::JudgeA, Self::JudgeB];

    /// The five tasks `Set all tasks` and its aggregate cover: `Orchestrate`
    /// is a role with its own row, never part of the sweep.
    pub const SET_ALL: [Self; 5] = [
        Self::General,
        Self::Code,
        Self::Chat,
        Self::Review,
        Self::Summarize,
    ];

    /// The lowercase task id.
    pub fn id(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Code => "code",
            Self::Chat => "chat",
            Self::Review => "review",
            Self::Summarize => "summarize",
            Self::Orchestrate => "orchestrate",
            Self::Simple => "simple",
            Self::JudgeA => "judge-a",
            Self::JudgeB => "judge-b",
            Self::Coordinator => "coordinator",
            Self::ImplementCode => "implement-code",
            Self::ImplementSimple => "implement-simple",
            Self::RiskLens => "risk-lens",
            Self::ResilienceLens => "resilience-lens",
            Self::ReadabilityLens => "readability-lens",
            Self::ReliabilityLens => "reliability-lens",
            Self::Refuter => "refuter",
            Self::Corrector => "corrector",
        }
    }

    /// The `config.toml` table of the task: `ai` for general, else
    /// `ai.tasks.<id>`.
    pub fn table(self) -> &'static str {
        match self {
            Self::General => "ai",
            Self::Code => "ai.tasks.code",
            Self::Chat => "ai.tasks.chat",
            Self::Review => "ai.tasks.review",
            Self::Summarize => "ai.tasks.summarize",
            Self::Orchestrate => "ai.tasks.orchestrate",
            Self::Simple => "ai.tasks.simple",
            Self::JudgeA => "ai.tasks.judge-a",
            Self::JudgeB => "ai.tasks.judge-b",
            Self::Coordinator => "ai.tasks.coordinator",
            Self::ImplementCode => "ai.tasks.implement-code",
            Self::ImplementSimple => "ai.tasks.implement-simple",
            Self::RiskLens => "ai.tasks.risk-lens",
            Self::ResilienceLens => "ai.tasks.resilience-lens",
            Self::ReadabilityLens => "ai.tasks.readability-lens",
            Self::ReliabilityLens => "ai.tasks.reliability-lens",
            Self::Refuter => "ai.tasks.refuter",
            Self::Corrector => "ai.tasks.corrector",
        }
    }
}

/// The persona given to the model. It changes only the prompts.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Profile {
    Analyst,
    #[default]
    Programmer,
}

impl Profile {
    pub const ALL: [Self; 2] = [Self::Analyst, Self::Programmer];

    /// The lowercase id: the value of `[ai] profile`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Analyst => "analyst",
            Self::Programmer => "programmer",
        }
    }

    /// The profile of an id; case-sensitive, no trimming.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// The next profile, wrapping.
    pub fn cycled(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        let step = if forward { 1 } else { len - 1 };
        Self::ALL[(self as usize + step) % len]
    }
}

/// How a finished chat turn reaches a user who is not looking
/// (`[ai] notify`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum NotifyMode {
    /// The bell always, plus a desktop notification when one is available.
    Auto,
    /// A desktop notification; the bell only when that is unavailable or
    /// fails.
    Desktop,
    /// The terminal bell alone.
    Bell,
    /// Nothing. The default.
    #[default]
    Off,
}

/// The exact problem of an unreadable `ai.notify`.
pub const NOTIFY_PROBLEM: &str =
    "ai.notify: expected true, false, \"auto\", \"desktop\", \"bell\" or \"off\"";

impl NotifyMode {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Desktop, Self::Bell, Self::Off];

    /// The lowercase id: the value of `[ai] notify`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Desktop => "desktop",
            Self::Bell => "bell",
            Self::Off => "off",
        }
    }

    /// The mode of an id; case-sensitive, no trimming.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// The next mode, wrapping.
    pub fn cycled(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        let step = if forward { 1 } else { len - 1 };
        Self::ALL[(self as usize + step) % len]
    }
}

/// What a model's `run_in_pane` does in a chat (`[ai.tools] approval`, design
/// D18 and D19). Only the user switches it: the model can never reach it, so
/// no tool call, request or runtime event carries a mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ApprovalMode {
    /// The user confirms each command with `y`. The default.
    #[default]
    Ask,
    /// Reads, searches and the navigation commands of the safe list run at
    /// once inside the chat's folder and their output goes to the model;
    /// every other command, and any path outside the folder, asks.
    Run,
}

/// Whether the chat compacts its history with a model call (`[ai.chat]
/// compaction`). `Off` never starts a run: the truncation marker stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CompactionMode {
    /// Compact when enough history has left the window. The default.
    #[default]
    Auto,
    /// Never compact.
    Off,
}

/// The exact problem of an unreadable `ai.chat.compaction`.
pub const COMPACTION_PROBLEM: &str = "ai.chat.compaction: expected \"auto\" or \"off\"";

impl CompactionMode {
    /// The mode of an id; case-sensitive, no trimming.
    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "auto" => Some(Self::Auto),
            "off" => Some(Self::Off),
            _ => None,
        }
    }
}

/// A coding-tools family switch: one boolean under `[ai.tools]`, off by
/// default except where [`ToolToggle::default_on`] says. `Read` and `Pane`
/// have none: they are the 0.18.0 tools.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToolToggle {
    Search,
    Write,
    Exec,
    Git,
    GitWrite,
    Github,
    IssueDraft,
    Board,
}

impl ToolToggle {
    pub const ALL: [Self; 8] = [
        Self::Search,
        Self::Write,
        Self::Exec,
        Self::Git,
        Self::GitWrite,
        Self::Github,
        Self::IssueDraft,
        Self::Board,
    ];

    /// The value of the switch when the config says nothing: off, but for
    /// the draft of an issue, which reaches nothing without a `y` and a
    /// Ctrl+S (D1).
    pub fn default_on(self) -> bool {
        matches!(self, Self::IssueDraft)
    }

    /// The key under `[ai.tools]`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Search => "search",
            Self::Write => "write",
            Self::Exec => "exec",
            Self::Git => "git",
            Self::GitWrite => "git_write",
            Self::Github => "github",
            Self::IssueDraft => "issue_draft",
            Self::Board => "board",
        }
    }

    /// The family this switch turns on.
    pub fn family(self) -> Family {
        match self {
            Self::Search => Family::Search,
            Self::Write => Family::Write,
            Self::Exec => Family::Exec,
            Self::Git => Family::Git,
            Self::GitWrite => Family::GitWrite,
            Self::Github => Family::Github,
            Self::IssueDraft => Family::IssueDraft,
            Self::Board => Family::Board,
        }
    }
}

/// What `/github` and the GitHub row say while local-only mode is on: the
/// read tools are not offered, and the saved toggle is kept.
pub const GITHUB_OFF_LOCAL_ONLY: &str = "GitHub tools are off while local only is on";

/// The notice of an MCP server that local-only mode does not start (or call).
pub fn mcp_refused_local_only(name: &str) -> String {
    format!(
        "{name}: MCP server not started: local only is on \
         (set local = true on its entry if it never calls out)"
    )
}

/// The notice of an MCP server that local-only mode does not start, as `by`
/// requires it.
pub fn mcp_refused_by(name: &str, by: &LocalOnlySource) -> String {
    match by {
        LocalOnlySource::User => mcp_refused_local_only(name),
        _ => format!(
            "{name}: MCP server not started: local only in this project, \
             set local = true on its entry if it never calls out (local only by {})",
            by.label()
        ),
    }
}

/// What `/github` and the GitHub row say while `by` requires local only.
pub fn github_off_by(by: &LocalOnlySource) -> String {
    match by {
        LocalOnlySource::User => GITHUB_OFF_LOCAL_ONLY.to_owned(),
        _ => format!(
            "GitHub tools are off in this project (local only by {})",
            by.label()
        ),
    }
}

/// The notice of a server a loadout names that is not in the user's config.
pub fn mcp_not_configured(name: &str) -> String {
    format!("{name}: MCP server not started: it is not in your config ([[ai.mcp.servers]])")
}

/// The notice of a server a loadout names that is turned off in the config.
pub fn mcp_disabled(name: &str) -> String {
    format!("{name}: MCP server not started: it is disabled in your config (enabled = false)")
}

/// The notice of a server a loadout names that its own entries do not enable
/// for the chat's folder.
pub fn mcp_not_for_folder(name: &str) -> String {
    format!("{name}: MCP server not started: it is not enabled for this folder")
}

/// The exact problem of an unreadable `ai.tools.approval`.
pub const APPROVAL_PROBLEM: &str = "ai.tools.approval: expected \"ask\" or \"run\"";

/// The problem of a file that still holds `approval = "auto"`: the mode was
/// removed and reads as `ask`. The parser only reports it; the start-up load
/// rewrites the file (design D13).
pub const AUTO_REMOVED_PROBLEM: &str = "ai.tools.approval: \"auto\" was removed; using \"ask\"";

impl ApprovalMode {
    pub const ALL: [Self; 2] = [Self::Ask, Self::Run];

    /// The lowercase id: the value of `[ai.tools] approval`.
    pub fn id(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Run => "run",
        }
    }

    /// The mode of an id; case-sensitive, no trimming.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }

    /// The next mode, wrapping.
    pub fn cycled(self, forward: bool) -> Self {
        let len = Self::ALL.len();
        let step = if forward { 1 } else { len - 1 };
        Self::ALL[(self as usize + step) % len]
    }
}

/// An engine id plus a model name; either may be unset.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Assignment {
    pub engine: Option<String>,
    pub model: Option<String>,
}

/// The resolved assignment of each judge.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct JudgeModels {
    pub a: Assignment,
    pub b: Assignment,
}

/// The default engram port, used when neither the file nor `ENGRAM_PORT`
/// gives a valid one.
pub const DEFAULT_ENGRAM_PORT: u16 = 7437;

/// The startup notice for a file that enables memory without the
/// acknowledgement of the privacy note.
pub const UNACKNOWLEDGED_NOTICE: &str =
    "memory: turn it on from the menu to review the privacy note";

/// The `[ai.memory]` table. The menu edits `enabled` and `acknowledged`; the
/// `port` is owned too but only ever hand-edited, so a save never touches it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MemoryConfig {
    /// The raw key. A hand-edited file can hold `enabled = true` without the
    /// acknowledgement, so consumers MUST ask [`MemoryConfig::active`], never
    /// read this flag to decide whether memory works or what to show.
    pub enabled: bool,
    pub acknowledged: bool,
    pub port: u16,
    /// `save_summaries`: the rolling summary of a long chat is written to
    /// engram, one note per conversation. Off by default (opt-in); only
    /// meaningful while memory is [`active`](MemoryConfig::active).
    pub save_summaries: bool,
    /// `local`: the project memory in `.lzr/` at the repository root. On by
    /// default and independent of the engram opt-in; `false` reads and
    /// writes nothing there.
    pub local: bool,
    /// `mirror_acknowledged`: the user accepted the notice that says their
    /// local project notes are copied to engram. An `acknowledged` given
    /// before that notice covered saved notes only, so it does not count.
    pub mirror_acknowledged: bool,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            acknowledged: false,
            port: DEFAULT_ENGRAM_PORT,
            save_summaries: false,
            local: true,
            mirror_acknowledged: false,
        }
    }
}

impl MemoryConfig {
    /// Memory works only when it is on AND the privacy note was accepted.
    pub fn active(&self) -> bool {
        self.enabled && self.acknowledged
    }
}

/// The default worker deadline, in seconds.
pub const DEFAULT_WORKER_TIMEOUT_SECS: u32 = 600;
/// The valid range of `worker_timeout_secs`.
const WORKER_TIMEOUT_RANGE: std::ops::RangeInclusive<i64> = 30..=3600;
/// The defaults and valid ranges of the S3 run limits.
pub const DEFAULT_MAX_PARALLEL: u8 = 2;
const MAX_PARALLEL_RANGE: std::ops::RangeInclusive<i64> = 1..=4;
pub const DEFAULT_MAX_WORKERS: u8 = 8;
const MAX_WORKERS_RANGE: std::ops::RangeInclusive<i64> = 1..=32;
pub const DEFAULT_RUN_TIMEOUT_MINS: u16 = 60;
const RUN_TIMEOUT_RANGE: std::ops::RangeInclusive<i64> = 1..=480;
/// S4: the orchestrator turns one run may take, the first included.
pub const DEFAULT_MAX_TURNS: u8 = 6;
const MAX_TURNS_RANGE: std::ops::RangeInclusive<i64> = 1..=24;

/// The `[ai.orchestrator]` table. `enabled` is the global gate (the menu row
/// `Orchestrator`); each chat pane still opts in on its own. Both flags are
/// menu-owned; the timeout and the run limits are only ever hand-edited, so a
/// save never touches them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OrchestratorConfig {
    pub enabled: bool,
    /// The one-time provider notice was accepted.
    pub acknowledged: bool,
    pub worker_timeout_secs: u32,
    /// Workers running at once; further spawns queue.
    pub max_parallel: u8,
    /// Workers one run may spawn.
    pub max_workers: u8,
    /// The wall clock of a run, in minutes.
    pub run_timeout_mins: u16,
    /// Orchestrator turns one run may take, the first included.
    pub max_turns: u8,
}

impl Default for OrchestratorConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            acknowledged: false,
            worker_timeout_secs: DEFAULT_WORKER_TIMEOUT_SECS,
            max_parallel: DEFAULT_MAX_PARALLEL,
            max_workers: DEFAULT_MAX_WORKERS,
            run_timeout_mins: DEFAULT_RUN_TIMEOUT_MINS,
            max_turns: DEFAULT_MAX_TURNS,
        }
    }
}

/// How much of a user MCP server runs without a `y` in a chat (design D28,
/// owner decision C13): `Ask` (the default) asks on every call, `Reads` runs
/// the tools the catalog classes as read unasked (only for the catalog's own
/// command), `All` runs every tool unasked. Never applies to workers.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum McpApproval {
    #[default]
    Ask,
    Reads,
    All,
}

impl McpApproval {
    /// The value written in `config.toml`.
    pub fn key(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Reads => "reads",
            Self::All => "all",
        }
    }
}

/// One user MCP server from `[[ai.mcp.servers]]` (design D16). `env` holds
/// variable NAMES only: when the server starts, each takes its value from the
/// server's table in `secrets.toml`, else from lazarobox's own environment
/// (see [`super::mcp_secrets`]). `project` is the absolute git root the
/// entry is limited to; `None` is a global server.
#[derive(Clone, PartialEq, Eq)]
pub struct McpServer {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<String>,
    pub project: Option<PathBuf>,
    pub enabled: bool,
    pub approval: McpApproval,
    /// The user's statement that the server never calls out (`local = true`).
    /// It matters only while local-only mode is on: the others are not
    /// started then. Never checked by lazarobox.
    pub local: bool,
}

/// Prints the name, the project, the flag and the counts, never the command,
/// the arguments or the variable names: a `{:?}` of the config cannot leak them.
impl std::fmt::Debug for McpServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("McpServer")
            .field("name", &self.name)
            .field("project", &self.project)
            .field("enabled", &self.enabled)
            .field("approval", &self.approval)
            .field("local", &self.local)
            .field("args", &self.args.len())
            .field("env", &self.env.len())
            .finish_non_exhaustive()
    }
}

/// The longest server name, in characters. It is also a part of a qualified
/// tool name, which is capped at the same length.
const MCP_NAME_MAX: usize = 24;
/// The longest environment variable name, in bytes.
const MCP_ENV_NAME_MAX: usize = 64;

/// `[ai.tools] review_always` (chat-write-grant D11): globs, relative to the
/// chat folder, of the rows that keep a batch under review even while the
/// user's auto-apply is on. Each is compiled once, ignoring case; a bad one
/// was reported when read and is not here.
#[derive(Clone, Default, Debug)]
pub struct ReviewAlways {
    patterns: Vec<String>,
    globs: Vec<Glob>,
}

impl PartialEq for ReviewAlways {
    fn eq(&self, other: &Self) -> bool {
        self.patterns == other.patterns
    }
}

impl Eq for ReviewAlways {}

impl ReviewAlways {
    pub fn is_empty(&self) -> bool {
        self.globs.is_empty()
    }

    /// Whether the folder-relative `path` matches any pattern.
    pub fn matches(&self, path: &str) -> bool {
        self.globs.iter().any(|glob| glob.is_match(path))
    }
}

/// Who decides the value of `local_only`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LocalOnlySource {
    User,
    /// An `[[ai.projects]]` entry; `root` is as the user wrote it.
    Project {
        root: String,
    },
    /// The chat's folder could not be resolved while entries exist.
    Unresolved,
    /// The repository file `.lzr/policy.toml`, by its absolute path.
    RepoFile {
        path: String,
    },
}

impl LocalOnlySource {
    /// How a notice names the source.
    pub fn label(&self) -> String {
        match self {
            Self::User => "the global switch".to_owned(),
            Self::Project { root } => format!("ai.projects root {root}"),
            Self::Unresolved => "ai.projects (the folder could not be resolved)".to_owned(),
            Self::RepoFile { path } => path.clone(),
        }
    }
}

/// The saved AI choice of every task. `None` means unset (a missing key or
/// `""`). The profile, the context flag and the memory table ride along:
/// they live under `[ai]` too.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AiConfig {
    slots: [Assignment; 18],
    profile: Profile,
    context: bool,
    notify: NotifyMode,
    notify_sound: bool,
    local_only: bool,
    tool_mark: GlyphMode,
    usage: UsageConfig,
    tools: bool,
    approval: ApprovalMode,
    review_always: ReviewAlways,
    compaction: CompactionMode,
    toggles: [bool; 8],
    mcp_servers: Vec<McpServer>,
    projects: Vec<ProjectEntry>,
    agent_kits: Vec<AgentKit>,
    servers: ServerPorts,
    managed: Option<ManagedServer>,
    managed_options: ManagedOptions,
    ollama: OllamaOptions,
    cache: CacheOptions,
    pub memory: MemoryConfig,
    pub orchestrator: OrchestratorConfig,
}

/// What lazarobox asks of Ollama on each turn, from `[ai.servers.ollama]`.
/// The menu does not write `num_ctx_cap`. The keep-alive is not here: it is
/// `keep_alive` of [`CacheOptions`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct OllamaOptions {
    /// The most tokens of context to ask for (`num_ctx` is the smaller of this
    /// and the model's own window).
    pub num_ctx_cap: usize,
}

/// The `num_ctx` cap of Ollama unless `num_ctx_cap` is set.
pub const DEFAULT_NUM_CTX_CAP: usize = 16_384;

/// The `num_ctx_cap` values taken: below 1024 a chat has no room, above a
/// million tokens the number is a typo.
const NUM_CTX_CAP_RANGE: std::ops::RangeInclusive<i64> = 1_024..=1_048_576;

impl Default for OllamaOptions {
    fn default() -> Self {
        Self {
            num_ctx_cap: DEFAULT_NUM_CTX_CAP,
        }
    }
}

/// The port of a llama-server that lazarobox starts itself, unless
/// `[ai.servers.llamacpp] port` says otherwise. Uncommon on purpose, so it
/// does not meet another server's default.
pub const MANAGED_PORT: u16 = 39281;

/// A llama-server lazarobox starts itself (`[ai.servers.llamacpp]` with
/// `managed = true`), with the model file it loads.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ManagedServer {
    pub model: PathBuf,
}

/// How lazarobox runs its llama-server, from `[ai.servers.llamacpp]`. Read
/// whether it is on or not, so turning it on from the menu keeps them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ManagedOptions {
    /// Extra arguments, each one argv element, after the ones lazarobox sets.
    pub args: Vec<String>,
    /// Minutes without a turn after which it stops; the next turn starts it
    /// again. 0 never stops it.
    pub idle_minutes: u32,
}

/// The idle stop of the managed llama-server unless `idle_minutes` is set.
pub const DEFAULT_IDLE_MINUTES: u32 = 15;

impl Default for ManagedOptions {
    fn default() -> Self {
        Self {
            args: Vec::new(),
            idle_minutes: DEFAULT_IDLE_MINUTES,
        }
    }
}

/// The idle times the menu steps through, in order; 0 is never.
const IDLE_STEPS: [u32; 4] = [5, 15, 30, 0];

/// The idle time after `minutes` in the menu's steps (`forward`), or before
/// it. Never (0) comes after the longest step; a value of the config between
/// steps moves to the next step each way.
pub fn cycled_idle(minutes: u32, forward: bool) -> u32 {
    // Never counts as the longest time.
    let key = |m: u32| if m == 0 { u32::MAX } else { m };
    let mut steps = IDLE_STEPS;
    if !forward {
        steps.reverse();
    }
    let after = |step: &&u32| {
        if forward {
            key(**step) > key(minutes)
        } else {
            key(**step) < key(minutes)
        }
    };
    steps.iter().find(after).copied().unwrap_or(steps[0])
}

impl ManagedOptions {
    /// How long it may sit unused, `None` when it never stops for that.
    pub fn idle(&self) -> Option<std::time::Duration> {
        (self.idle_minutes > 0)
            .then(|| std::time::Duration::from_secs(u64::from(self.idle_minutes) * 60))
    }
}

/// The llama-server options lazarobox sets itself; `args` cannot hold them.
const MANAGED_ARGS: &[&str] = &["--host", "--port", "-m", "--model"];

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| Assignment::default()),
            profile: Profile::default(),
            context: true,
            notify: NotifyMode::Off,
            notify_sound: true,
            local_only: false,
            tool_mark: GlyphMode::Auto,
            usage: UsageConfig::default(),
            tools: true,
            approval: ApprovalMode::Ask,
            review_always: ReviewAlways::default(),
            compaction: CompactionMode::Auto,
            toggles: ToolToggle::ALL.map(ToolToggle::default_on),
            mcp_servers: Vec::new(),
            projects: Vec::new(),
            agent_kits: Vec::new(),
            servers: ServerPorts::default(),
            managed: None,
            managed_options: ManagedOptions::default(),
            ollama: OllamaOptions::default(),
            cache: CacheOptions::default(),
            memory: MemoryConfig::default(),
            orchestrator: OrchestratorConfig::default(),
        }
    }
}

impl AiConfig {
    pub fn get(&self, task: Task) -> &Assignment {
        &self.slots[task as usize]
    }

    pub fn set(&mut self, task: Task, assignment: Assignment) {
        self.slots[task as usize] = assignment;
    }

    pub fn profile(&self) -> Profile {
        self.profile
    }

    pub fn set_profile(&mut self, profile: Profile) {
        self.profile = profile;
    }

    /// Whether the workspace context block is appended to the system prompt.
    pub fn context(&self) -> bool {
        self.context
    }

    pub fn set_context(&mut self, context: bool) {
        self.context = context;
    }

    /// How a chat answer that finishes while the user is not looking is
    /// announced.
    pub fn notify(&self) -> NotifyMode {
        self.notify
    }

    pub fn set_notify(&mut self, notify: NotifyMode) {
        self.notify = notify;
    }

    /// `[ai] tool_mark`: how the tool badge is drawn.
    pub fn tool_mark(&self) -> GlyphMode {
        self.tool_mark
    }

    /// Whether lazarobox plays its own sound with the desktop notification
    /// (`auto` and `desktop` modes).
    pub fn notify_sound(&self) -> bool {
        self.notify_sound
    }

    pub fn set_notify_sound(&mut self, sound: bool) {
        self.notify_sound = sound;
    }

    /// Whether local-only mode is on (`[ai] local_only`): no cloud engine is
    /// used for any task. The one place the rest of the code reads the mode,
    /// so a later system policy can decide its value.
    pub fn local_only(&self) -> bool {
        self.local_only
    }

    /// Where the value of [`Self::local_only`] comes from. Always the user
    /// today; a system policy adds a second source.
    pub fn local_only_source(&self) -> LocalOnlySource {
        LocalOnlySource::User
    }

    pub fn set_local_only(&mut self, on: bool) {
        self.local_only = on;
    }

    /// What is shown about token use and how dollars are labelled
    /// (`[ai.usage]`).
    pub fn usage(&self) -> &UsageConfig {
        &self.usage
    }

    pub fn set_usage(&mut self, usage: UsageConfig) {
        self.usage = usage;
    }

    pub fn usage_mut(&mut self) -> &mut UsageConfig {
        &mut self.usage
    }

    /// Whether the chat may act in the user's panes (`[ai.tools] enabled`).
    /// On by default: nothing is written without the user's `y` anyway.
    pub fn tools_enabled(&self) -> bool {
        self.tools
    }

    pub fn set_tools_enabled(&mut self, on: bool) {
        self.tools = on;
    }

    /// What a model's `run_in_pane` does in a chat opened now
    /// (`[ai.tools] approval`).
    pub fn approval(&self) -> ApprovalMode {
        self.approval
    }

    /// Whether a coding-tools family switch (`[ai.tools] <key>`) is on. Off
    /// by default; a family is active only while the master switch is on too.
    pub fn toggle(&self, toggle: ToolToggle) -> bool {
        self.toggles[toggle as usize]
    }

    pub fn set_toggle(&mut self, toggle: ToolToggle, on: bool) {
        self.toggles[toggle as usize] = on;
    }

    /// The families a chat opened now offers: the 0.18.0 set plus every
    /// switched-on family. With the master switch off, only the 0.18.0 set.
    /// With local-only mode on, never the GitHub family: a model would start
    /// those calls.
    pub fn families(&self) -> FamilySet {
        ToolToggle::ALL
            .into_iter()
            .filter(|t| self.tools && self.toggle(*t))
            .filter(|t| !(self.local_only && *t == ToolToggle::Github))
            .fold(FamilySet::LEGACY, |set, t| set.with(t.family()))
    }

    /// Whether a chat may be offered `memory_note`: tools on and the local
    /// project memory on (`[ai.memory] local`). Never a worker or the
    /// coordinator: those toolsets have no memory family.
    pub fn memory_note_on(&self) -> bool {
        self.tools && self.memory.local
    }

    /// The user MCP servers as declared, global and per-project, in file
    /// order. Read once at startup; the menu never writes them.
    pub fn mcp_servers(&self) -> &[McpServer] {
        &self.mcp_servers
    }

    /// The named loadouts of `[[ai.agent_kits]]`, in file order. Read from the
    /// user's file only.
    pub fn agent_kits(&self) -> &[AgentKit] {
        &self.agent_kits
    }

    /// Adds `kit`, unless one has its name.
    pub fn push_kit(&mut self, kit: AgentKit) {
        if self.kit(&kit.name).is_none() {
            self.agent_kits.push(kit);
        }
    }

    /// Replaces the user servers (tests).
    #[cfg(test)]
    pub fn set_mcp_servers(&mut self, servers: Vec<McpServer>) {
        self.mcp_servers = servers;
    }

    /// Replaces the kits (tests).
    #[cfg(test)]
    pub fn set_kits(&mut self, kits: Vec<AgentKit>) {
        self.agent_kits = kits;
    }

    /// The loadout of the kit called `name`.
    pub fn kit(&self, name: &str) -> Option<&Loadout> {
        let kit = self.agent_kits.iter().find(|k| k.name == name);
        kit.map(|k| &k.loadout)
    }

    /// The loopback port of each server engine (`[ai.servers.<id>] port`).
    pub fn servers(&self) -> &ServerPorts {
        &self.servers
    }

    /// The llama-server lazarobox starts itself, when it is turned on.
    pub fn managed(&self) -> Option<&ManagedServer> {
        self.managed.as_ref()
    }

    /// The prompt-cache options of the local servers.
    pub fn cache_options(&self) -> &CacheOptions {
        &self.cache
    }

    /// How lazarobox runs its llama-server.
    pub fn managed_options(&self) -> &ManagedOptions {
        &self.managed_options
    }

    /// This config with the Ollama options `ollama`.
    #[cfg(test)]
    pub fn with_ollama(mut self, ollama: OllamaOptions) -> Self {
        self.ollama = ollama;
        self
    }

    /// What lazarobox asks of Ollama on each turn.
    pub fn ollama_options(&self) -> OllamaOptions {
        self.ollama
    }

    /// Sets the idle time of the managed llama-server; 0 never stops it.
    pub fn set_idle_minutes(&mut self, minutes: u32) {
        self.managed_options.idle_minutes = minutes;
    }

    /// Turns lazarobox's own llama-server on with `model`, as `managed = true`
    /// and `model` in the config would: llamacpp moves to [`MANAGED_PORT`]
    /// unless it already has a port of its own.
    pub fn manage(&mut self, model: PathBuf) {
        if self.managed.is_none() && !self.servers.is_set("llamacpp") {
            self.servers = self.servers.clone().with("llamacpp", MANAGED_PORT);
        }
        self.managed = Some(ManagedServer { model });
    }

    /// The managed llama-server and the ports of `other`, as they were before
    /// [`AiConfig::manage`].
    pub fn keep_servers_of(&mut self, other: &AiConfig) {
        self.managed = other.managed.clone();
        self.servers = other.servers.clone();
    }

    /// Whether a task, its own or through general, uses the managed
    /// llama-server's model.
    pub fn uses_managed(&self) -> bool {
        let Some(server) = &self.managed else {
            return false;
        };
        Task::ALL.into_iter().any(|task| {
            let (a, _) = self.resolve(task);
            a.engine.as_deref() == Some("llamacpp")
                && a.model.as_deref().map(Path::new) == Some(server.model.as_path())
        })
    }

    #[cfg(test)]
    pub fn with_managed(mut self, managed: ManagedServer) -> Self {
        self.managed = Some(managed);
        self
    }

    #[cfg(test)]
    pub fn with_servers(mut self, servers: ServerPorts) -> Self {
        self.servers = servers;
        self
    }

    /// Whether the chat compacts its history (`[ai.chat] compaction`).
    pub fn compaction(&self) -> CompactionMode {
        self.compaction
    }

    pub fn set_compaction(&mut self, mode: CompactionMode) {
        self.compaction = mode;
    }

    /// The patterns that keep a batch under review under auto-apply.
    pub fn review_always(&self) -> &ReviewAlways {
        &self.review_always
    }

    #[cfg(test)]
    pub fn set_review_always(&mut self, patterns: ReviewAlways) {
        self.review_always = patterns;
    }

    pub fn set_approval(&mut self, mode: ApprovalMode) {
        self.approval = mode;
    }

    /// The effective assignment of a task and whether it was inherited from
    /// general.
    pub fn resolve(&self, task: Task) -> (Assignment, bool) {
        let own = self.get(task);
        if matches!(task, Task::JudgeA | Task::JudgeB) {
            let judges = self.resolve_judges();
            let chosen = if task == Task::JudgeA {
                judges.a
            } else {
                judges.b
            };
            return (chosen, own.engine.is_none());
        }
        if let Some(parent) = task.parent()
            && own.engine.is_none()
        {
            return (self.resolve(parent).0, true);
        }
        if task != Task::General && own.engine.is_none() {
            (self.get(Task::General).clone(), true)
        } else {
            (own.clone(), false)
        }
    }

    /// The row label of a task.
    pub fn label(&self, task: Task) -> String {
        let own = self.get(task);
        match (&own.engine, &own.model) {
            (None, _) if task == Task::General => "(not set)".to_owned(),
            (None, _) => "(default)".to_owned(),
            (Some(engine), Some(model)) => format!("{engine} › {model}"),
            (Some(engine), None) => engine.clone(),
        }
    }

    /// The label of the effective (resolved) assignment of a task.
    fn effective_label(&self, task: Task) -> String {
        let (assignment, _) = self.resolve(task);
        match (assignment.engine, assignment.model) {
            (None, _) => "(not set)".to_owned(),
            (Some(engine), Some(model)) => format!("{engine} › {model}"),
            (Some(engine), None) => engine,
        }
    }

    /// The `Set all tasks` value: the shared effective label or `(mixed)`.
    pub fn aggregate(&self) -> String {
        let first = self.effective_label(Task::General);
        if Task::SET_ALL
            .iter()
            .all(|t| self.effective_label(*t) == first)
        {
            first
        } else {
            "(mixed)".to_owned()
        }
    }

    /// The models of the two judges (acceptance-judges J10, J11). `a` is its
    /// own assignment, else `review`, else the run default (`general`). `b` is
    /// its own, else `review` when assigned and different from `a`, else `a`.
    pub fn resolve_judges(&self) -> JudgeModels {
        let a = match self.get(Task::JudgeA) {
            own if own.engine.is_some() => own.clone(),
            _ => self.resolve(Task::Review).0,
        };
        let review = self.get(Task::Review);
        let b = match self.get(Task::JudgeB) {
            own if own.engine.is_some() => own.clone(),
            _ if review.engine.is_some() && *review != a => review.clone(),
            _ => a.clone(),
        };
        JudgeModels { a, b }
    }

    /// The `Set all ODD + RDD roles` value: `(not set)` when no role is
    /// assigned, the shared assignment, else `(mixed)`.
    pub fn roles_aggregate(&self) -> String {
        let [first, rest @ ..] = Task::ROLES;
        if rest.iter().all(|task| self.get(*task) == self.get(first)) {
            match self.get(first).engine {
                None => "(not set)".to_owned(),
                Some(_) => self.label(first),
            }
        } else {
            "(mixed)".to_owned()
        }
    }

    /// Test helper: only the general task assigned.
    #[cfg(test)]
    pub fn general(engine: Option<&str>, model: Option<&str>) -> Self {
        let mut config = Self::default();
        config.set(
            Task::General,
            Assignment {
                engine: engine.map(str::to_owned),
                model: model.map(str::to_owned),
            },
        );
        config
    }
}

/// Reads one table's `engine` and `model`. A key of the wrong type falls
/// back to unset on its own and notes a problem under `path`; ids are kept
/// verbatim, known or not.
fn read_assignment(section: &Table, path: &str, problems: &mut Vec<String>) -> Assignment {
    let mut key = |name: &str| match section.get(name) {
        None => None,
        Some(Value::String(id)) => Some(id.clone()).filter(|id| !id.is_empty()),
        Some(_) => {
            problems.push(format!("{path}.{name}: expected a string"));
            None
        }
    };
    let engine = key("engine");
    let model = key("model");
    Assignment { engine, model }
}

/// Reads `profile`: a missing key and an empty string are the default; any
/// other value that is not a profile id falls back to it with a problem.
fn read_profile(section: &Table, problems: &mut Vec<String>) -> Profile {
    match section.get("profile") {
        None => Profile::default(),
        Some(Value::String(id)) if id.is_empty() => Profile::default(),
        Some(Value::String(id)) => Profile::from_id(id).unwrap_or_else(|| {
            problems.push("ai.profile: expected \"analyst\" or \"programmer\"".to_owned());
            Profile::default()
        }),
        Some(_) => {
            problems.push("ai.profile: expected a string".to_owned());
            Profile::default()
        }
    }
}

/// Reads `context`: a missing key is `true`; a value that is not a boolean
/// falls back to `true` with a problem.
fn read_context(section: &Table, problems: &mut Vec<String>) -> bool {
    match section.get("context") {
        None => true,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push("ai.context: expected a boolean".to_owned());
            true
        }
    }
}

/// Reads `notify`: a missing key is `off`; the old booleans stay valid
/// (`true` is `auto`, `false` is `off`); anything else falls back to `off`
/// with a problem.
fn read_notify(section: &Table, problems: &mut Vec<String>) -> NotifyMode {
    match section.get("notify") {
        None => NotifyMode::Off,
        Some(Value::Boolean(true)) => NotifyMode::Auto,
        Some(Value::Boolean(false)) => NotifyMode::Off,
        Some(Value::String(id)) if NotifyMode::from_id(id).is_some() => {
            NotifyMode::from_id(id).unwrap_or_default()
        }
        Some(_) => {
            problems.push(NOTIFY_PROBLEM.to_owned());
            NotifyMode::Off
        }
    }
}

/// Reads `notify_sound`: a missing key is `true`; a value that is not a
/// boolean falls back to `true` with a problem.
fn read_notify_sound(section: &Table, problems: &mut Vec<String>) -> bool {
    match section.get("notify_sound") {
        None => true,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push("ai.notify_sound: expected a boolean".to_owned());
            true
        }
    }
}

/// Reads `local_only`: a missing key is `false`; a value that is not a
/// boolean fails closed to `true` with a problem.
fn read_local_only(section: &Table, problems: &mut Vec<String>) -> bool {
    match section.get("local_only") {
        None => false,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push(
                "ai.local_only: expected true or false (local only is on until this is fixed)"
                    .to_owned(),
            );
            true
        }
    }
}

/// Reads `tool_mark`: a missing key is `auto`; anything that is not an exact
/// id falls back to `auto` with a problem.
fn read_tool_mark(section: &Table, problems: &mut Vec<String>) -> GlyphMode {
    match section.get("tool_mark") {
        None => GlyphMode::Auto,
        Some(Value::String(id)) if GlyphMode::from_id(id).is_some() => {
            GlyphMode::from_id(id).unwrap_or_default()
        }
        Some(_) => {
            problems.push("ai.tool_mark: expected \"auto\", \"emoji\" or \"text\"".to_owned());
            GlyphMode::Auto
        }
    }
}

/// Reads `[ai]` (the general task, the profile and the context flag and the notify settings) and `[ai.tasks.<id>]`
/// (the others). Each key falls back to unset on its own; `general` and
/// unknown names under `ai.tasks` are ignored.
fn read_tasks(table: &Table, problems: &mut Vec<String>) -> AiConfig {
    let mut config = AiConfig::default();
    let section = match table.get("ai") {
        None => return config,
        Some(Value::Table(section)) => section,
        Some(_) => {
            problems.push("ai: expected a table".to_owned());
            return config;
        }
    };
    config.set(Task::General, read_assignment(section, "ai", problems));
    config.profile = read_profile(section, problems);
    config.context = read_context(section, problems);
    config.notify = read_notify(section, problems);
    config.notify_sound = read_notify_sound(section, problems);
    config.local_only = read_local_only(section, problems);
    config.tool_mark = read_tool_mark(section, problems);
    config.usage = usage::read(section, problems);
    let tasks = match section.get("tasks") {
        None => return config,
        Some(Value::Table(tasks)) => tasks,
        Some(_) => {
            problems.push("ai.tasks: expected a table".to_owned());
            return config;
        }
    };
    for task in &Task::ALL[1..] {
        let path = task.table();
        match tasks.get(task.id()) {
            None => {}
            Some(Value::Table(section)) => {
                config.set(*task, read_assignment(section, path, problems));
            }
            Some(_) => problems.push(format!("{path}: expected a table")),
        }
    }
    config
}

/// Reads the whole `[ai]` tree, the memory table included. `port_env` is the
/// value of `ENGRAM_PORT`, read once by the caller: a valid one is the
/// default memory port.
pub fn read_with_port_env(
    table: &Table,
    problems: &mut Vec<String>,
    port_env: Option<&str>,
) -> AiConfig {
    let mut config = read_tasks(table, problems);
    config.tools = read_tools(table, problems);
    config.approval = read_approval(table, problems);
    config.review_always = read_review_always(table, problems);
    config.compaction = read_compaction(table, problems);
    config.toggles = read_toggles(table, problems);
    config.mcp_servers = read_mcp_servers(table, problems);
    config.projects = projects::read(table, problems);
    config.agent_kits = table
        .get("ai")
        .and_then(Value::as_table)
        .map(|ai| kits::read(ai, problems))
        .unwrap_or_default();
    (
        config.servers,
        config.managed,
        config.managed_options,
        config.cache,
    ) = read_servers(table, problems);
    config.ollama = read_ollama_options(table, problems);
    config.memory = read_memory(table, problems, port_env);
    config.orchestrator = read_orchestrator(table, problems);
    config
}

/// Reads `[ai.orchestrator]`. Each key falls back to its default on its own
/// with a problem; unknown keys are ignored.
fn read_orchestrator(table: &Table, problems: &mut Vec<String>) -> OrchestratorConfig {
    let mut orch = OrchestratorConfig::default();
    let section = match table.get("ai").and_then(Value::as_table) {
        None => return orch,
        Some(ai) => match ai.get("orchestrator") {
            None => return orch,
            Some(Value::Table(section)) => section,
            Some(_) => {
                problems.push("ai.orchestrator: expected a table".to_owned());
                return orch;
            }
        },
    };
    let mut flag = |name: &str, slot: &mut bool| match section.get(name) {
        None => {}
        Some(Value::Boolean(on)) => *slot = *on,
        Some(_) => problems.push(format!("ai.orchestrator.{name}: expected a boolean")),
    };
    flag("enabled", &mut orch.enabled);
    flag("acknowledged", &mut orch.acknowledged);
    match section.get("worker_timeout_secs") {
        None => {}
        Some(Value::Integer(n)) if WORKER_TIMEOUT_RANGE.contains(n) => {
            orch.worker_timeout_secs = *n as u32;
        }
        Some(_) => problems.push(
            "ai.orchestrator.worker_timeout_secs: expected an integer from 30 to 3600".to_owned(),
        ),
    }
    let mut limit = |name: &str, range: &std::ops::RangeInclusive<i64>| match section.get(name) {
        None => None,
        Some(Value::Integer(n)) if range.contains(n) => Some(*n),
        Some(_) => {
            let (low, high) = (range.start(), range.end());
            problems.push(format!(
                "ai.orchestrator.{name}: expected an integer from {low} to {high}"
            ));
            None
        }
    };
    // The ranges fit each field, so the casts cannot truncate.
    if let Some(n) = limit("max_parallel", &MAX_PARALLEL_RANGE) {
        orch.max_parallel = n as u8;
    }
    if let Some(n) = limit("max_workers", &MAX_WORKERS_RANGE) {
        orch.max_workers = n as u8;
    }
    if let Some(n) = limit("run_timeout_mins", &RUN_TIMEOUT_RANGE) {
        orch.run_timeout_mins = n as u16;
    }
    if let Some(n) = limit("max_turns", &MAX_TURNS_RANGE) {
        orch.max_turns = n as u8;
    }
    orch
}

/// Reads `[ai.tools] enabled`: a missing table or key is `true`; a value of
/// the wrong type falls back to `true` with a problem. Unknown keys are
/// ignored. The menu row (`Tools`) edits the same key.
fn read_tools(table: &Table, problems: &mut Vec<String>) -> bool {
    let Some(ai) = table.get("ai").and_then(Value::as_table) else {
        return true;
    };
    let section = match ai.get("tools") {
        None => return true,
        Some(Value::Table(section)) => section,
        Some(_) => {
            problems.push("ai.tools: expected a table".to_owned());
            return true;
        }
    };
    match section.get("enabled") {
        None => true,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push("ai.tools.enabled: expected a boolean".to_owned());
            true
        }
    }
}

/// Reads `[ai.tools] approval`. A missing table or key is `ask`; a value that
/// is not exactly `"ask"` or `"run"` falls back to `ask` with a problem (the
/// removed `"auto"` has its own, [`AUTO_REMOVED_PROBLEM`]). A table that is not a table was already reported by `read_tools`.
fn read_approval(table: &Table, problems: &mut Vec<String>) -> ApprovalMode {
    let section = table
        .get("ai")
        .and_then(Value::as_table)
        .and_then(|ai| ai.get("tools"))
        .and_then(Value::as_table);
    match section.and_then(|section| section.get("approval")) {
        None => ApprovalMode::Ask,
        Some(Value::String(id)) if ApprovalMode::from_id(id).is_some() => {
            ApprovalMode::from_id(id).unwrap_or_default()
        }
        Some(Value::String(id)) if id == "auto" => {
            problems.push(AUTO_REMOVED_PROBLEM.to_owned());
            ApprovalMode::Ask
        }
        Some(_) => {
            problems.push(APPROVAL_PROBLEM.to_owned());
            ApprovalMode::Ask
        }
    }
}

/// Reads `[ai.tools] review_always`: a list of globs. A missing key is empty;
/// a value that is not a list of strings is one problem (the strings in it
/// still count); a pattern the glob parser refuses is reported with its own
/// message and skipped. A table that is not a table was reported by
/// `read_tools`.
fn read_review_always(table: &Table, problems: &mut Vec<String>) -> ReviewAlways {
    let mut always = ReviewAlways::default();
    let section = table
        .get("ai")
        .and_then(Value::as_table)
        .and_then(|ai| ai.get("tools"))
        .and_then(Value::as_table);
    let items = match section.and_then(|section| section.get("review_always")) {
        None => return always,
        Some(Value::Array(items)) => items.as_slice(),
        Some(_) => &[],
    };
    let list = section.is_some_and(|s| matches!(s.get("review_always"), Some(Value::Array(_))));
    if !list || items.iter().any(|item| !item.is_str()) {
        problems.push("ai.tools.review_always: expected a list of strings".to_owned());
    }
    for pattern in items.iter().filter_map(Value::as_str) {
        match Glob::new_insensitive(pattern) {
            Ok(glob) => {
                always.patterns.push(pattern.to_owned());
                always.globs.push(glob);
            }
            Err(why) => problems.push(format!(
                "ai.tools.review_always: \"{pattern}\": {}",
                why.message()
            )),
        }
    }
    always
}

/// Reads `[ai.chat] compaction`. A missing table or key is `auto`; anything
/// but `"auto"` or `"off"` falls back to `auto` with a problem.
fn read_compaction(table: &Table, problems: &mut Vec<String>) -> CompactionMode {
    let section = match table
        .get("ai")
        .and_then(Value::as_table)
        .and_then(|ai| ai.get("chat"))
    {
        None => return CompactionMode::Auto,
        Some(Value::Table(section)) => section,
        Some(_) => {
            problems.push("ai.chat: expected a table".to_owned());
            return CompactionMode::Auto;
        }
    };
    match section.get("compaction") {
        None => CompactionMode::Auto,
        Some(Value::String(id)) if CompactionMode::from_id(id).is_some() => {
            CompactionMode::from_id(id).unwrap_or_default()
        }
        Some(_) => {
            problems.push(COMPACTION_PROBLEM.to_owned());
            CompactionMode::Auto
        }
    }
}

/// Reads the six `[ai.tools]` family switches. A missing key is off; a
/// value of the wrong type is off with a problem for that key only. A
/// non-table `ai.tools` was already reported by `read_tools`.
fn read_toggles(table: &Table, problems: &mut Vec<String>) -> [bool; 8] {
    let section = table
        .get("ai")
        .and_then(Value::as_table)
        .and_then(|ai| ai.get("tools"))
        .and_then(Value::as_table);
    ToolToggle::ALL.map(|toggle| match section.and_then(|s| s.get(toggle.key())) {
        None => toggle.default_on(),
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push(format!("ai.tools.{}: expected a boolean", toggle.key()));
            toggle.default_on()
        }
    })
}

/// Reads `[[ai.mcp.servers]]`. An invalid entry is skipped whole and each of
/// its problems is reported; the others are kept. A wrong `enabled` falls
/// back to `true` on its own. A name is unique per scope (the global list, or
/// one project root), so a project entry may reuse a global name: it wins at
/// resolution.
fn read_mcp_servers(table: &Table, problems: &mut Vec<String>) -> Vec<McpServer> {
    let Some(ai) = table.get("ai").and_then(Value::as_table) else {
        return Vec::new();
    };
    let mcp = match ai.get("mcp") {
        None => return Vec::new(),
        Some(Value::Table(mcp)) => mcp,
        Some(_) => {
            problems.push("ai.mcp: expected a table".to_owned());
            return Vec::new();
        }
    };
    let entries = match mcp.get("servers") {
        None => return Vec::new(),
        Some(Value::Array(entries)) => entries,
        Some(_) => {
            problems.push("ai.mcp.servers: expected an array of tables".to_owned());
            return Vec::new();
        }
    };
    let mut servers: Vec<McpServer> = Vec::new();
    let mut shape_reported = false;
    for (index, entry) in entries.iter().enumerate() {
        let Value::Table(entry) = entry else {
            if !shape_reported {
                problems.push("ai.mcp.servers: expected an array of tables".to_owned());
                shape_reported = true;
            }
            continue;
        };
        let Some(server) = read_mcp_entry(entry, &format!("ai.mcp.servers[{index}]"), problems)
        else {
            continue;
        };
        if servers
            .iter()
            .any(|kept| kept.name == server.name && kept.project == server.project)
        {
            problems.push(format!("ai.mcp.servers[{index}].name: duplicate name"));
            continue;
        }
        servers.push(server);
    }
    servers
}

/// One entry, or `None` after reporting every field problem it has.
fn read_mcp_entry(entry: &Table, path: &str, problems: &mut Vec<String>) -> Option<McpServer> {
    let mut valid = true;
    let name = match entry.get("name") {
        Some(Value::String(name)) if valid_mcp_name(name) => name.clone(),
        _ => {
            valid = false;
            problems.push(format!(
                "{path}.name: expected a name of lowercase letters, digits and - (1 to 24 characters)"
            ));
            String::new()
        }
    };
    let command = match entry.get("command") {
        Some(Value::String(command)) if !command.trim().is_empty() => command.clone(),
        _ => {
            valid = false;
            problems.push(format!("{path}.command: expected a non-empty string"));
            String::new()
        }
    };
    let args = match string_list(entry.get("args"), |_| true) {
        Some(args) => args,
        None => {
            valid = false;
            problems.push(format!("{path}.args: expected an array of strings"));
            Vec::new()
        }
    };
    // A variable NAME only: `NAME=value` and anything else that is not an
    // identifier is refused, so a secret pasted here is never kept or echoed.
    let env = match string_list(entry.get("env"), valid_env_name) {
        Some(env) => env,
        None => {
            valid = false;
            problems.push(format!("{path}.env: expected an array of variable names"));
            Vec::new()
        }
    };
    let enabled = match entry.get("enabled") {
        None => true,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push(format!("{path}.enabled: expected a boolean"));
            true
        }
    };
    // A wrong value is "not local": the server is not started in the mode,
    // and the entry is kept like a wrong `enabled`.
    let local = match entry.get("local") {
        None => false,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push(format!("{path}.local: expected a boolean"));
            false
        }
    };
    // A bad level asks and keeps the entry: dropping it would lose a working
    // server (design D28).
    let approval = match entry.get("approval") {
        None => McpApproval::Ask,
        Some(Value::String(level)) if level == "ask" => McpApproval::Ask,
        Some(Value::String(level)) if level == "reads" => McpApproval::Reads,
        Some(Value::String(level)) if level == "all" => McpApproval::All,
        Some(_) => {
            problems.push(format!(
                "{path}.approval: expected \"ask\", \"reads\" or \"all\""
            ));
            McpApproval::Ask
        }
    };
    // An unreadable project must skip the entry: reading it as global would
    // widen where the server runs.
    let project = match entry.get("project") {
        None => None,
        Some(Value::String(root)) if PathBuf::from(root).is_absolute() => Some(PathBuf::from(root)),
        Some(_) => {
            valid = false;
            problems.push(format!("{path}.project: expected an absolute path"));
            None
        }
    };
    valid.then_some(McpServer {
        name,
        command,
        args,
        env,
        project,
        enabled,
        approval,
        local,
    })
}

pub(crate) fn valid_mcp_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MCP_NAME_MAX
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

pub(crate) fn valid_env_name(name: &str) -> bool {
    if name.len() > MCP_ENV_NAME_MAX {
        return false;
    }
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// An optional array whose elements are all strings accepted by `keep`.
/// Absent is empty; any other shape is `None`.
fn string_list(value: Option<&Value>, keep: fn(&str) -> bool) -> Option<Vec<String>> {
    match value {
        None => Some(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().filter(|text| keep(text)).map(str::to_owned))
            .collect(),
        Some(_) => None,
    }
}

/// Reads `[ai.servers.<id>] port` for the server engines, `keep_alive` for
/// ollama, and `managed`, `model`, `args`, `idle_minutes` and `cache_prompt`
/// for llamacpp. A wrong port falls back on its own, with a problem:
/// to the catalog port, or to [`MANAGED_PORT`] for a managed llama-server. A
/// wrong `managed` or `model` leaves it unmanaged. Unknown ids and keys are
/// ignored, like unknown names under `ai.tasks`. The menu writes only
/// `managed` and `model` of llamacpp, when a local model is chosen.
fn read_servers(
    table: &Table,
    problems: &mut Vec<String>,
) -> (
    ServerPorts,
    Option<ManagedServer>,
    ManagedOptions,
    CacheOptions,
) {
    let mut ports = ServerPorts::default();
    let mut managed = None;
    let mut options = ManagedOptions::default();
    let mut cache = CacheOptions::default();
    let section = match table.get("ai").and_then(Value::as_table) {
        None => return (ports, managed, options, cache),
        Some(ai) => match ai.get("servers") {
            None => return (ports, managed, options, cache),
            Some(Value::Table(section)) => section,
            Some(_) => {
                problems.push("ai.servers: expected a table".to_owned());
                return (ports, managed, options, cache);
            }
        },
    };
    for engine in CATALOG {
        if !matches!(engine.kind, Kind::Server { .. }) {
            continue;
        }
        let id = engine.id;
        let server = match section.get(id) {
            None => continue,
            Some(Value::Table(server)) => server,
            Some(_) => {
                problems.push(format!("ai.servers.{id}: expected a table"));
                continue;
            }
        };
        let port = match server.get("port") {
            None => None,
            Some(Value::Integer(n)) if (1..=65535).contains(n) => Some(*n as u16),
            Some(_) => {
                problems.push(format!(
                    "ai.servers.{id}.port: expected an integer from 1 to 65535"
                ));
                None
            }
        };
        // Only llamacpp's own port defaults to the managed one.
        let mut fallback = None;
        if id == "llamacpp" {
            managed = read_managed(server, problems);
            fallback = managed.as_ref().map(|_| MANAGED_PORT);
            options.args = read_managed_args(server, problems);
            options.idle_minutes = read_idle_minutes(server, problems);
            cache.cache_prompt = read_cache_prompt(server, problems);
        }
        if id == "ollama" {
            cache.keep_alive = read_keep_alive(server, problems);
        }
        if let Some(port) = port.or(fallback) {
            ports = ports.with(id, port);
        }
    }
    (ports, managed, options, cache)
}

/// `keep_alive` of `[ai.servers.ollama]`: a duration as Ollama reads it
/// (`"30m"`, `"1h30m"`, `"-1m"`), or a whole number of seconds. Anything else
/// is left out, with a problem, so the server default applies.
fn read_keep_alive(server: &Table, problems: &mut Vec<String>) -> Option<KeepAlive> {
    match server.get("keep_alive") {
        None => None,
        Some(Value::Integer(seconds)) => Some(KeepAlive::from(format!("{seconds}s").as_str())),
        Some(Value::String(text)) if is_duration(text) => Some(KeepAlive::from(text.as_str())),
        Some(_) => {
            problems.push(
                "ai.servers.ollama.keep_alive: expected a duration such as \"30m\" or a whole number of seconds"
                    .to_owned(),
            );
            None
        }
    }
}

/// Whether `text` is a Go duration, the form Ollama parses: an optional
/// sign, then numbers each followed by a unit (`ns`, `us`, `µs`, `ms`, `s`,
/// `m`, `h`), or a bare `0`.
fn is_duration(text: &str) -> bool {
    let mut rest = text.strip_prefix(['-', '+']).unwrap_or(text);
    if rest == "0" {
        return true;
    }
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let number = &rest[..end];
        if number.is_empty() || number == "." || number.matches('.').count() > 1 {
            return false;
        }
        rest = &rest[end..];
        let Some(unit) = ["ns", "us", "µs", "ms", "h", "m", "s"]
            .into_iter()
            .find(|unit| rest.starts_with(unit))
        else {
            return false;
        };
        rest = &rest[unit.len()..];
    }
    true
}

/// `cache_prompt` of `[ai.servers.llamacpp]`: a boolean; anything else is
/// left out, with a problem.
fn read_cache_prompt(server: &Table, problems: &mut Vec<String>) -> Option<bool> {
    match server.get("cache_prompt") {
        None => None,
        Some(Value::Boolean(on)) => Some(*on),
        Some(_) => {
            problems.push("ai.servers.llamacpp.cache_prompt: expected true or false".to_owned());
            None
        }
    }
}

/// `num_ctx_cap` of `[ai.servers.ollama]`, with its fallback and problem. A broken `ai.servers` table is reported by
/// [`read_servers`].
fn read_ollama_options(table: &Table, problems: &mut Vec<String>) -> OllamaOptions {
    let mut options = OllamaOptions::default();
    let Some(server) = table
        .get("ai")
        .and_then(Value::as_table)
        .and_then(|ai| ai.get("servers"))
        .and_then(Value::as_table)
        .and_then(|servers| servers.get("ollama"))
        .and_then(Value::as_table)
    else {
        return options;
    };
    match server.get("num_ctx_cap") {
        None => {}
        Some(Value::Integer(n)) if NUM_CTX_CAP_RANGE.contains(n) => {
            options.num_ctx_cap = *n as usize;
        }
        Some(_) => problems.push(
            "ai.servers.ollama.num_ctx_cap: expected a whole number of tokens from 1024 to 1048576"
                .to_owned(),
        ),
    }
    options
}

/// `idle_minutes` of `[ai.servers.llamacpp]`: a whole number of minutes, 0
/// for never; anything else falls back to [`DEFAULT_IDLE_MINUTES`].
fn read_idle_minutes(server: &Table, problems: &mut Vec<String>) -> u32 {
    match server.get("idle_minutes") {
        None => DEFAULT_IDLE_MINUTES,
        Some(Value::Integer(n)) if u32::try_from(*n).is_ok() => *n as u32,
        Some(_) => {
            problems.push(
                "ai.servers.llamacpp.idle_minutes: expected a whole number of minutes (0 = never)"
                    .to_owned(),
            );
            DEFAULT_IDLE_MINUTES
        }
    }
}

/// `args` of `[ai.servers.llamacpp]`: a list of strings, none of them an
/// option lazarobox sets itself (also as `--port=<n>`). A wrong list is
/// ignored whole, with a problem: dropping one entry would leave its value
/// behind as an argument of its own.
fn read_managed_args(server: &Table, problems: &mut Vec<String>) -> Vec<String> {
    let args: Option<Vec<String>> = match server.get("args") {
        None => return Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Some(_) => None,
    };
    let Some(args) = args else {
        problems.push("ai.servers.llamacpp.args: expected a list of strings".to_owned());
        return Vec::new();
    };
    let clash = args.iter().find(|arg| {
        let name = arg.split_once('=').map_or(arg.as_str(), |(name, _)| name);
        MANAGED_ARGS.contains(&name)
    });
    if let Some(clash) = clash {
        problems.push(format!(
            "ai.servers.llamacpp.args: \"{clash}\" is set by lazarobox"
        ));
        return Vec::new();
    }
    args
}

/// `managed` and `model` of `[ai.servers.llamacpp]`: `Some` only with
/// `managed = true` and a model path.
fn read_managed(server: &Table, problems: &mut Vec<String>) -> Option<ManagedServer> {
    let on = match server.get("managed") {
        None => false,
        Some(Value::Boolean(on)) => *on,
        Some(_) => {
            problems.push("ai.servers.llamacpp.managed: expected true or false".to_owned());
            false
        }
    };
    let model = match server.get("model") {
        None => None,
        Some(Value::String(model)) => (!model.is_empty()).then(|| PathBuf::from(model)),
        Some(_) => {
            problems.push("ai.servers.llamacpp.model: expected a path to a model file".to_owned());
            return None;
        }
    };
    match (on, model) {
        (false, _) => None,
        (true, Some(model)) => Some(ManagedServer { model }),
        (true, None) => {
            problems.push("ai.servers.llamacpp.model: required when managed = true".to_owned());
            None
        }
    }
}

/// Notes every unknown key under `[ai]`, a table lazarobox owns whole (see
/// [`note_unknown_keys`]). Only tables of the right shape are walked: a
/// wrong shape was already reported by its reader. The names here are the
/// keys the readers above read; a key added to a reader is added here too.
pub fn note_unknown_ai_keys(table: &Table, problems: &mut Vec<String>) {
    let Some(Value::Table(ai)) = table.get("ai") else {
        return;
    };
    fn child<'a>(parent: &'a Table, name: &str) -> Option<&'a Table> {
        match parent.get(name) {
            Some(Value::Table(child)) => Some(child),
            _ => None,
        }
    }
    note_unknown_keys(
        ai,
        "ai",
        &[
            "engine",
            "model",
            "profile",
            "context",
            "notify",
            "notify_sound",
            "local_only",
            "tool_mark",
            "tasks",
            "usage",
            "tools",
            "chat",
            "mcp",
            "servers",
            "memory",
            "orchestrator",
            "agent_kits",
            "projects",
        ],
        problems,
    );
    projects::note_unknown(ai, problems);
    if let Some(tasks) = child(ai, "tasks") {
        let ids: Vec<&str> = Task::ALL[1..].iter().map(|task| task.id()).collect();
        note_unknown_keys(tasks, "ai.tasks", &ids, problems);
        for task in &Task::ALL[1..] {
            if let Some(section) = child(tasks, task.id()) {
                note_unknown_keys(section, task.table(), &["engine", "model"], problems);
            }
        }
    }
    if let Some(usage) = child(ai, "usage") {
        let known = [
            "line",
            "statusline",
            "turn_tokens",
            "day_tokens",
            "day_usd",
            "billing",
        ];
        note_unknown_keys(usage, "ai.usage", &known, problems);
        if let Some(billing) = child(usage, "billing") {
            note_unknown_keys(billing, "ai.usage.billing", &usage::BILLED, problems);
        }
    }
    if let Some(tools) = child(ai, "tools") {
        let mut known = vec!["enabled", "approval", "review_always"];
        known.extend(ToolToggle::ALL.map(ToolToggle::key));
        note_unknown_keys(tools, "ai.tools", &known, problems);
    }
    if let Some(chat) = child(ai, "chat") {
        note_unknown_keys(chat, "ai.chat", &["compaction"], problems);
    }
    if let Some(mcp) = child(ai, "mcp") {
        note_unknown_keys(mcp, "ai.mcp", &["servers"], problems);
        if let Some(Value::Array(entries)) = mcp.get("servers") {
            let known = [
                "name", "command", "args", "env", "enabled", "project", "approval", "local",
            ];
            for (index, entry) in entries.iter().enumerate() {
                if let Value::Table(entry) = entry {
                    let path = format!("ai.mcp.servers[{index}]");
                    note_unknown_keys(entry, &path, &known, problems);
                }
            }
        }
    }
    if let Some(servers) = child(ai, "servers") {
        let ids: Vec<&str> = CATALOG
            .iter()
            .filter(|engine| matches!(engine.kind, Kind::Server { .. }))
            .map(|engine| engine.id)
            .collect();
        note_unknown_keys(servers, "ai.servers", &ids, problems);
        for id in ids {
            let Some(server) = child(servers, id) else {
                continue;
            };
            let own: &[&str] = match id {
                "ollama" => &["keep_alive", "num_ctx_cap"],
                "llamacpp" => &["managed", "model", "args", "idle_minutes", "cache_prompt"],
                _ => &[],
            };
            let known: Vec<&str> = ["port"].into_iter().chain(own.iter().copied()).collect();
            note_unknown_keys(server, &format!("ai.servers.{id}"), &known, problems);
        }
    }
    if let Some(memory) = child(ai, "memory") {
        let known = [
            "enabled",
            "acknowledged",
            "mirror_acknowledged",
            "save_summaries",
            "port",
            "local",
        ];
        note_unknown_keys(memory, "ai.memory", &known, problems);
    }
    if let Some(orchestrator) = child(ai, "orchestrator") {
        let known = [
            "enabled",
            "acknowledged",
            "worker_timeout_secs",
            "max_parallel",
            "max_workers",
            "run_timeout_mins",
            "max_turns",
        ];
        note_unknown_keys(orchestrator, "ai.orchestrator", &known, problems);
    }
}

/// A valid port in the text of `ENGRAM_PORT`: an integer from 1 to 65535.
fn env_port(text: Option<&str>) -> Option<u16> {
    text?.trim().parse::<u16>().ok().filter(|port| *port != 0)
}

/// Reads `[ai.memory]`. Each key falls back to its default on its own; the
/// port default is a valid `ENGRAM_PORT`, else 7437. Unknown keys are
/// ignored.
fn read_memory(table: &Table, problems: &mut Vec<String>, port_env: Option<&str>) -> MemoryConfig {
    let mut memory = MemoryConfig {
        port: env_port(port_env).unwrap_or(DEFAULT_ENGRAM_PORT),
        ..MemoryConfig::default()
    };
    let section = match table.get("ai").and_then(Value::as_table) {
        None => return memory,
        Some(ai) => match ai.get("memory") {
            None => return memory,
            Some(Value::Table(section)) => section,
            Some(_) => {
                problems.push("ai.memory: expected a table".to_owned());
                return memory;
            }
        },
    };
    let mut flag = |name: &str, slot: &mut bool| match section.get(name) {
        None => {}
        Some(Value::Boolean(on)) => *slot = *on,
        Some(_) => problems.push(format!("ai.memory.{name}: expected a boolean")),
    };
    flag("enabled", &mut memory.enabled);
    flag("acknowledged", &mut memory.acknowledged);
    flag("mirror_acknowledged", &mut memory.mirror_acknowledged);
    flag("save_summaries", &mut memory.save_summaries);
    flag("local", &mut memory.local);
    match section.get("port") {
        None => {}
        Some(Value::Integer(n)) if (1..=65535).contains(n) => memory.port = *n as u16,
        Some(_) => {
            problems.push("ai.memory.port: expected an integer from 1 to 65535".to_owned());
        }
    }
    memory
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_text(text: &str) -> (AiConfig, Vec<String>) {
        let table: Table = text.parse().unwrap();
        let mut problems = Vec::new();
        let ai = read_with_port_env(&table, &mut problems, None);
        (ai, problems)
    }

    /// The problems and the startup notice of the full loader, which also
    /// reports unknown keys (`read_with_port_env` alone does not).
    fn full_load(text: &str) -> (Vec<String>, Option<String>) {
        let problems = crate::core::config::Config::parse(text).unwrap().problems;
        let (_, notice) = crate::core::config::Config::load(Ok(text.to_owned()));
        (problems, notice)
    }

    fn ports_of(text: &str) -> (Vec<Option<u16>>, Vec<String>) {
        let (ai, problems) = read_text(text);
        let ports = ["ollama", "lmstudio", "llamacpp", "vllm", "claude", "nope"]
            .iter()
            .map(|id| ai.servers().port(id))
            .collect();
        (ports, problems)
    }

    // Spec: Server ports default to the catalog.
    #[test]
    fn server_ports_default_to_the_catalog_ports() {
        let want = vec![Some(11434), Some(1234), Some(8080), Some(8000), None, None];
        assert_eq!(ports_of(""), (want.clone(), vec![]));
        assert_eq!(ports_of("[ai]\n"), (want.clone(), vec![]));
        assert_eq!(ports_of("[ai.servers]\n"), (want, vec![]));
    }

    // Spec: Server ports are read.
    #[test]
    fn a_server_port_overrides_its_catalog_port_only() {
        let text = "[ai.servers.llamacpp]\nport = 39080\n\n[ai.servers.ollama]\nport = 11500\n";
        assert_eq!(
            ports_of(text),
            (
                vec![Some(11500), Some(1234), Some(39080), Some(8000), None, None],
                vec![]
            )
        );
    }

    // Spec: Unknown servers and keys are ignored.
    #[test]
    fn unknown_servers_and_keys_are_ignored() {
        let text = "[ai.servers.claude]\nport = 9\n\n[ai.servers.nope]\nport = 9\n\n[ai.servers.vllm]\nport = 8001\nhost = \"0.0.0.0\"\n";
        assert_eq!(
            ports_of(text),
            (
                vec![Some(11434), Some(1234), Some(8080), Some(8001), None, None],
                vec![]
            )
        );
        // Spec (config-unknown-keys): the full load reports each unknown id
        // and key by its full path.
        assert_eq!(
            full_load(text),
            (
                vec![
                    "unknown key: ai.servers.claude".to_owned(),
                    "unknown key: ai.servers.nope".to_owned(),
                    "unknown key: ai.servers.vllm.host".to_owned(),
                ],
                Some("config (3 problems): unknown key: ai.servers.claude".to_owned())
            )
        );
    }

    // Spec: A wrong server value falls back alone.
    #[test]
    fn a_wrong_server_value_falls_back_alone_with_its_problem() {
        let defaults = vec![Some(11434), Some(1234), Some(8080), Some(8000), None, None];
        for (text, problem) in [
            ("[ai]\nservers = 1\n", "ai.servers: expected a table"),
            (
                "[ai.servers]\nllamacpp = 39080\n",
                "ai.servers.llamacpp: expected a table",
            ),
            (
                "[ai.servers.llamacpp]\nport = 0\n",
                "ai.servers.llamacpp.port: expected an integer from 1 to 65535",
            ),
            (
                "[ai.servers.llamacpp]\nport = 70000\n",
                "ai.servers.llamacpp.port: expected an integer from 1 to 65535",
            ),
            (
                "[ai.servers.llamacpp]\nport = \"39080\"\n",
                "ai.servers.llamacpp.port: expected an integer from 1 to 65535",
            ),
        ] {
            assert_eq!(
                ports_of(text),
                (defaults.clone(), vec![problem.to_owned()]),
                "{text}"
            );
        }
        let mixed = "[ai.servers.lmstudio]\nport = -1\n\n[ai.servers.vllm]\nport = 8001\n";
        assert_eq!(
            ports_of(mixed),
            (
                vec![Some(11434), Some(1234), Some(8080), Some(8001), None, None],
                vec!["ai.servers.lmstudio.port: expected an integer from 1 to 65535".to_owned()]
            )
        );
    }

    /// The managed llama-server, llamacpp's port and the problems of `text`.
    fn managed_of(text: &str) -> (Option<ManagedServer>, Option<u16>, Vec<String>) {
        let (ai, problems) = read_text(text);
        (
            ai.managed().cloned(),
            ai.servers().port("llamacpp"),
            problems,
        )
    }

    fn managed(model: &str) -> Option<ManagedServer> {
        Some(ManagedServer {
            model: PathBuf::from(model),
        })
    }

    /// The extra llama-server arguments and the problems of `text`.
    fn args_of(text: &str) -> (Vec<String>, Vec<String>) {
        let (ai, problems) = read_text(text);
        (ai.managed_options().args.clone(), problems)
    }

    // Spec S9: extra llama-server arguments, one argv element each.
    #[test]
    fn the_managed_llama_server_reads_its_extra_args() {
        let text = "[ai.servers.llamacpp]\nmanaged = true\nmodel = \"/m/q.gguf\"\n\
                    args = [\"-ngl\", \"99\", \"-c\", \"16384\", \"--jinja\"]\n";
        assert_eq!(
            args_of(text),
            (
                vec!["-ngl", "99", "-c", "16384", "--jinja"]
                    .into_iter()
                    .map(String::from)
                    .collect(),
                vec![]
            )
        );
        // Kept while it is off, so turning it on from the menu uses them.
        let off = "[ai.servers.llamacpp]\nargs = [\"-ngl\", \"99\"]\n";
        assert_eq!(args_of(off).0, ["-ngl", "99"]);
        assert_eq!(args_of(""), (vec![], vec![]));
    }

    // Spec S9: entries that clash with what lazarobox sets are refused.
    #[test]
    fn extra_args_that_set_the_host_port_or_model_are_refused_whole() {
        for clash in ["--host", "--port", "-m", "--model", "--port=8080"] {
            let text = format!("[ai.servers.llamacpp]\nargs = [\"-ngl\", \"99\", \"{clash}\"]\n");
            assert_eq!(
                args_of(&text),
                (
                    vec![],
                    vec![format!(
                        "ai.servers.llamacpp.args: \"{clash}\" is set by lazarobox"
                    )]
                ),
                "{clash}"
            );
        }
    }

    #[test]
    fn extra_args_that_are_not_a_list_of_strings_are_ignored_with_a_problem() {
        for value in ["\"-ngl 99\"", "[\"-ngl\", 99]"] {
            let text = format!("[ai.servers.llamacpp]\nargs = {value}\n");
            assert_eq!(
                args_of(&text),
                (
                    vec![],
                    vec!["ai.servers.llamacpp.args: expected a list of strings".to_owned()]
                ),
                "{value}"
            );
        }
    }

    /// The Ollama cap and problems of `text`.
    fn ollama_of(text: &str) -> (usize, Vec<String>) {
        let (ai, problems) = read_text(text);
        (ai.ollama_options().num_ctx_cap, problems)
    }

    const CAP_PROBLEM: &str =
        "ai.servers.ollama.num_ctx_cap: expected a whole number of tokens from 1024 to 1048576";

    #[test]
    fn ollama_options_default_to_a_16384_cap() {
        assert_eq!(ollama_of(""), (16_384, vec![]));
        assert_eq!(
            ollama_of("[ai.servers.ollama]\nport = 11500\n"),
            (16_384, vec![])
        );
    }

    #[test]
    fn ollama_options_accept_a_valid_cap() {
        let text = "[ai.servers.ollama]\nnum_ctx_cap = 8192\n";
        assert_eq!(ollama_of(text), (8192, vec![]));
    }

    #[test]
    fn the_ollama_limits_are_inclusive() {
        let low = "[ai.servers.ollama]\nnum_ctx_cap = 1024\n";
        assert_eq!(ollama_of(low), (1_024, vec![]));
        let top = "[ai.servers.ollama]\nnum_ctx_cap = 1048576\n";
        assert_eq!(ollama_of(top), (1_048_576, vec![]));
    }

    #[test]
    fn a_bad_ollama_cap_falls_back_with_the_exact_problem() {
        for value in ["\"big\"", "0", "-1", "1.5", "1023", "1048577"] {
            let text = format!("[ai.servers.ollama]\nnum_ctx_cap = {value}\n");
            assert_eq!(
                ollama_of(&text),
                (16_384, vec![CAP_PROBLEM.to_owned()]),
                "{value}"
            );
        }
    }

    /// The idle stop minutes and the problems of `text`.
    fn idle_of(text: &str) -> (u32, Vec<String>) {
        let (ai, problems) = read_text(text);
        (ai.managed_options().idle_minutes, problems)
    }

    // Spec S8: the managed llama-server stops after 15 idle minutes unless
    // `idle_minutes` says otherwise; 0 never stops it.
    #[test]
    fn the_idle_stop_is_15_minutes_unless_set() {
        assert_eq!(idle_of(""), (15, vec![]));
        assert_eq!(DEFAULT_IDLE_MINUTES, 15);
        let set = |n: &str| format!("[ai.servers.llamacpp]\nidle_minutes = {n}\n");
        assert_eq!(idle_of(&set("45")), (45, vec![]));
        assert_eq!(idle_of(&set("0")), (0, vec![]));
        let idle = |minutes| ManagedOptions {
            idle_minutes: minutes,
            ..ManagedOptions::default()
        };
        assert_eq!(idle(0).idle(), None);
        assert_eq!(idle(5).idle(), Some(std::time::Duration::from_secs(300)));
    }

    /// The prompt-cache options and the problems of `text`.
    fn cache_of(text: &str) -> (CacheOptions, Vec<String>) {
        let (ai, problems) = read_text(text);
        (ai.cache_options().clone(), problems)
    }

    // Issue #515: unset, nothing is sent and the servers keep their defaults.
    #[test]
    fn the_cache_options_are_unset_by_default() {
        assert_eq!(cache_of(""), (CacheOptions::default(), vec![]));
        let other_keys =
            "[ai.servers.ollama]\nport = 11500\n[ai.servers.llamacpp]\nidle_minutes = 5\n";
        assert_eq!(cache_of(other_keys), (CacheOptions::default(), vec![]));
    }

    // Issue #515.
    #[test]
    fn keep_alive_is_a_duration_or_a_number_of_seconds() {
        let set = |v: &str| cache_of(&format!("[ai.servers.ollama]\nkeep_alive = {v}\n"));
        let keep = |k| CacheOptions {
            keep_alive: Some(k),
            ..CacheOptions::default()
        };
        for text in ["30m", "1h30m", "-1m", "45s", "0", "2.5h"] {
            assert_eq!(
                set(&format!("\"{text}\"")),
                (keep(KeepAlive::from(text)), vec![]),
                "{text}"
            );
        }
        assert_eq!(set("-1"), (keep(KeepAlive::from("-1s")), vec![]));
        assert_eq!(set("600"), (keep(KeepAlive::from("600s")), vec![]));
    }

    // Issue #515: a wrong value is left out, so the server default applies.
    #[test]
    fn a_wrong_keep_alive_is_left_out_with_a_problem() {
        let problem = "ai.servers.ollama.keep_alive: expected a duration such as \"30m\" or a whole number of seconds".to_owned();
        for value in [
            "\"30 minutes\"",
            "\"m\"",
            "\"\"",
            "\"-1\"",
            "1.5",
            "true",
            "[1]",
        ] {
            assert_eq!(
                cache_of(&format!("[ai.servers.ollama]\nkeep_alive = {value}\n")),
                (CacheOptions::default(), vec![problem.clone()]),
                "{value}"
            );
        }
    }

    // Issue #515.
    #[test]
    fn cache_prompt_is_a_boolean() {
        let set = |v: &str| cache_of(&format!("[ai.servers.llamacpp]\ncache_prompt = {v}\n"));
        let cache = |on| CacheOptions {
            cache_prompt: Some(on),
            ..CacheOptions::default()
        };
        assert_eq!(set("true"), (cache(true), vec![]));
        assert_eq!(set("false"), (cache(false), vec![]));
        assert_eq!(
            set("\"yes\""),
            (
                CacheOptions::default(),
                vec!["ai.servers.llamacpp.cache_prompt: expected true or false".to_owned()]
            )
        );
    }

    // Issue #515: each key belongs to its own server.
    #[test]
    fn each_cache_option_is_read_only_under_its_server() {
        let swapped = "[ai.servers.llamacpp]\nkeep_alive = \"30m\"\n[ai.servers.ollama]\ncache_prompt = true\n";
        assert_eq!(cache_of(swapped), (CacheOptions::default(), vec![]));
    }

    // Spec S8: the menu steps through 5, 15, 30 minutes and never; a value
    // of the config between steps moves to the next one each way.
    #[test]
    fn the_idle_time_cycles_through_its_steps() {
        let forward: Vec<u32> = [5, 15, 30, 0].map(|m| cycled_idle(m, true)).to_vec();
        assert_eq!(forward, [15, 30, 0, 5]);
        let back: Vec<u32> = [5, 15, 30, 0].map(|m| cycled_idle(m, false)).to_vec();
        assert_eq!(back, [0, 5, 15, 30]);
        assert_eq!((cycled_idle(45, true), cycled_idle(45, false)), (0, 30));
        assert_eq!((cycled_idle(10, true), cycled_idle(10, false)), (15, 5));
        assert_eq!((cycled_idle(3, true), cycled_idle(3, false)), (5, 0));
    }

    #[test]
    fn a_wrong_idle_stop_falls_back_to_15_minutes_with_a_problem() {
        for value in ["-1", "\"15\"", "1.5", "99999999999"] {
            let text = format!("[ai.servers.llamacpp]\nidle_minutes = {value}\n");
            assert_eq!(
                idle_of(&text),
                (
                    15,
                    vec![
                        "ai.servers.llamacpp.idle_minutes: expected a whole number of minutes \
                         (0 = never)"
                            .to_owned()
                    ]
                ),
                "{value}"
            );
        }
    }

    // Spec: A managed llama-server is opt-in.
    #[test]
    fn no_llama_server_is_managed_unless_it_is_turned_on() {
        for text in [
            "",
            "[ai.servers.llamacpp]\nport = 39080\n",
            "[ai.servers.llamacpp]\nmodel = \"/m/q.gguf\"\n",
            "[ai.servers.llamacpp]\nmanaged = false\nmodel = \"/m/q.gguf\"\n",
        ] {
            let port = if text.contains("39080") { 39080 } else { 8080 };
            assert_eq!(managed_of(text), (None, Some(port), vec![]), "{text}");
        }
    }

    // Spec: A managed llama-server has its own port.
    #[test]
    fn a_managed_llama_server_reads_its_model_and_takes_the_managed_port() {
        let text = "[ai.servers.llamacpp]\nmanaged = true\nmodel = \"/m/q.gguf\"\n";
        assert_eq!(
            managed_of(text),
            (managed("/m/q.gguf"), Some(MANAGED_PORT), vec![])
        );
        assert_eq!(MANAGED_PORT, 39281);
        let with_port = format!("{text}port = 39080\n");
        assert_eq!(
            managed_of(&with_port),
            (managed("/m/q.gguf"), Some(39080), vec![])
        );
    }

    // Spec S3: choosing a local model turns the managed server on, on the
    // managed port unless the config names one.
    #[test]
    fn managing_a_model_takes_the_managed_port_like_the_config_does() {
        let mut config = read_text("").0;
        config.manage(PathBuf::from("/m/q.gguf"));
        assert_eq!(config.managed(), managed("/m/q.gguf").as_ref());
        assert_eq!(config.servers().port("llamacpp"), Some(MANAGED_PORT));
        let mut config = read_text("[ai.servers.llamacpp]\nport = 39080\n").0;
        config.manage(PathBuf::from("/m/q.gguf"));
        assert_eq!(config.servers().port("llamacpp"), Some(39080));
        // Another model of a server already managed keeps its port.
        let mut config = read_text(
            "[ai.servers.llamacpp]\nmanaged = true\nmodel = \"/m/a.gguf\"\nport = 39090\n",
        )
        .0;
        config.manage(PathBuf::from("/m/b.gguf"));
        assert_eq!(config.managed(), managed("/m/b.gguf").as_ref());
        assert_eq!(config.servers().port("llamacpp"), Some(39090));
        // The other servers never move.
        assert_eq!(config.servers().port("vllm"), Some(8000));
    }

    // Spec: A managed llama-server is opt-in (other servers).
    #[test]
    fn managed_under_another_server_is_ignored() {
        let text = "[ai.servers.vllm]\nmanaged = true\nmodel = \"m\"\n";
        assert_eq!(managed_of(text), (None, Some(8080), vec![]));
        assert_eq!(ports_of(text).0[3], Some(8000));
    }

    // Spec: A managed llama-server has its own port (only llamacpp's).
    #[test]
    fn a_managed_llama_server_never_moves_another_server() {
        let managed = "[ai.servers.llamacpp]\nmanaged = true\nmodel = \"/m/q.gguf\"\n\n";
        for (vllm, problems) in [
            ("[ai.servers.vllm]\n# port = 8001\n", vec![]),
            ("[ai.servers.vllm]\nmodel = \"x\"\n", vec![]),
            (
                "[ai.servers.vllm]\nport = \"8001\"\n",
                vec!["ai.servers.vllm.port: expected an integer from 1 to 65535".to_owned()],
            ),
        ] {
            let text = format!("{managed}{vllm}");
            let (ports, got) = ports_of(&text);
            assert_eq!(
                (ports[2], ports[3], got),
                (Some(MANAGED_PORT), Some(8000), problems),
                "{text}"
            );
        }
    }

    // Spec: A wrong managed value turns it off with its problem.
    #[test]
    fn a_wrong_managed_value_turns_it_off_with_its_problem() {
        for (text, problem) in [
            (
                "[ai.servers.llamacpp]\nmanaged = \"yes\"\nmodel = \"/m/q.gguf\"\n",
                "ai.servers.llamacpp.managed: expected true or false",
            ),
            (
                "[ai.servers.llamacpp]\nmanaged = true\n",
                "ai.servers.llamacpp.model: required when managed = true",
            ),
            (
                "[ai.servers.llamacpp]\nmanaged = true\nmodel = \"\"\n",
                "ai.servers.llamacpp.model: required when managed = true",
            ),
            (
                "[ai.servers.llamacpp]\nmanaged = true\nmodel = 1\n",
                "ai.servers.llamacpp.model: expected a path to a model file",
            ),
        ] {
            assert_eq!(
                managed_of(text),
                (None, Some(8080), vec![problem.to_owned()]),
                "{text}"
            );
        }
        // A wrong model is a problem even while managed is off.
        assert_eq!(
            managed_of("[ai.servers.llamacpp]\nmodel = 1\n"),
            (
                None,
                Some(8080),
                vec!["ai.servers.llamacpp.model: expected a path to a model file".to_owned()]
            )
        );
    }

    fn memory_of(text: &str, env: Option<&str>) -> (MemoryConfig, Vec<String>) {
        let table: Table = text.parse().unwrap();
        let mut problems = Vec::new();
        let ai = read_with_port_env(&table, &mut problems, env);
        (ai.memory, problems)
    }

    fn mem(enabled: bool, acknowledged: bool, port: u16) -> MemoryConfig {
        MemoryConfig {
            enabled,
            acknowledged,
            port,
            save_summaries: false,
            local: true,
            mirror_acknowledged: false,
        }
    }

    fn ai(engine: Option<&str>, model: Option<&str>) -> AiConfig {
        AiConfig::general(engine, model)
    }

    /// A config with the given (task, engine, model) slots assigned.
    fn cfg(slots: &[(Task, Option<&str>, Option<&str>)]) -> AiConfig {
        let mut config = AiConfig::default();
        for (task, engine, model) in slots {
            config.set(
                *task,
                Assignment {
                    engine: engine.map(str::to_owned),
                    model: model.map(str::to_owned),
                },
            );
        }
        config
    }

    fn asg(engine: &str, model: &str) -> Assignment {
        Assignment {
            engine: Some(engine.to_owned()),
            model: Some(model.to_owned()),
        }
    }

    // Characterization: slots are indexed by discriminant, so `ALL` must
    // list the variants in declaration order.
    #[test]
    fn the_discriminants_follow_the_order_of_all() {
        for (i, task) in Task::ALL.iter().enumerate() {
            assert_eq!(*task as usize, i, "{}", task.id());
        }
    }

    // Spec: Task set integrity.
    #[test]
    fn the_task_set_is_fixed_ordered_and_unique() {
        let ids: Vec<&str> = Task::ALL.iter().map(|t| t.id()).collect();
        assert_eq!(
            ids,
            [
                "general",
                "code",
                "chat",
                "review",
                "summarize",
                "orchestrate",
                "simple",
                "judge-a",
                "judge-b",
                "coordinator",
                "implement-code",
                "implement-simple",
                "risk-lens",
                "resilience-lens",
                "readability-lens",
                "reliability-lens",
                "refuter",
                "corrector",
            ]
        );
        let tables: Vec<&str> = Task::ALL.iter().map(|t| t.table()).collect();
        assert_eq!(
            tables,
            [
                "ai",
                "ai.tasks.code",
                "ai.tasks.chat",
                "ai.tasks.review",
                "ai.tasks.summarize",
                "ai.tasks.orchestrate",
                "ai.tasks.simple",
                "ai.tasks.judge-a",
                "ai.tasks.judge-b",
                "ai.tasks.coordinator",
                "ai.tasks.implement-code",
                "ai.tasks.implement-simple",
                "ai.tasks.risk-lens",
                "ai.tasks.resilience-lens",
                "ai.tasks.readability-lens",
                "ai.tasks.reliability-lens",
                "ai.tasks.refuter",
                "ai.tasks.corrector",
            ]
        );
    }

    // Spec: Effective assignment.
    #[test]
    fn an_unassigned_task_inherits_general() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("sonnet")),
            (Task::Code, Some("ollama"), Some("llama3:8b")),
        ]);
        assert_eq!(
            config.resolve(Task::Code),
            (asg("ollama", "llama3:8b"), false)
        );
        assert_eq!(config.resolve(Task::Chat), (asg("claude", "sonnet"), true));
        assert_eq!(
            config.resolve(Task::General),
            (asg("claude", "sonnet"), false)
        );
    }

    // Spec: Nothing assigned.
    #[test]
    fn nothing_assigned_resolves_to_nothing_with_default_labels() {
        let config = AiConfig::default();
        for task in Task::ALL {
            assert_eq!(config.resolve(task).0, Assignment::default());
        }
        assert_eq!(config.label(Task::General), "(not set)");
        for task in &Task::ALL[1..] {
            assert_eq!(config.label(*task), "(default)");
        }
    }

    // Spec: Model without engine is unassigned.
    #[test]
    fn a_model_without_an_engine_is_unassigned() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("opus")),
            (Task::Code, None, Some("x")),
        ]);
        assert_eq!(config.label(Task::Code), "(default)");
        assert_eq!(config.resolve(Task::Code), (asg("claude", "opus"), true));
        assert_eq!(
            cfg(&[(Task::General, None, Some("x"))]).label(Task::General),
            "(not set)"
        );
    }

    // Spec: Row labels.
    #[test]
    fn an_assigned_task_shows_engine_and_model() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("opus")),
            (Task::Code, Some("ollama"), Some("llama3:8b")),
            (Task::Chat, Some("codex"), None),
        ]);
        assert_eq!(config.label(Task::General), "claude › opus");
        assert_eq!(config.label(Task::Code), "ollama › llama3:8b");
        assert_eq!(config.label(Task::Chat), "codex");
        assert_eq!(config.label(Task::Review), "(default)");
    }

    // Spec: Aggregate values.
    #[test]
    fn the_aggregate_is_the_shared_effective_value_or_mixed() {
        let all = |engine, model| {
            let slots: Vec<_> = Task::ALL.iter().map(|t| (*t, engine, model)).collect();
            cfg(&slots)
        };
        assert_eq!(
            all(Some("claude"), Some("opus")).aggregate(),
            "claude › opus"
        );
        assert_eq!(AiConfig::default().aggregate(), "(not set)");
        assert_eq!(
            cfg(&[(Task::General, Some("claude"), Some("opus"))]).aggregate(),
            "claude › opus"
        );
        assert_eq!(
            cfg(&[
                (Task::General, Some("claude"), Some("opus")),
                (Task::Code, Some("ollama"), Some("llama3:8b")),
            ])
            .aggregate(),
            "(mixed)"
        );
    }

    // Spec: AI keys parsed.
    #[test]
    fn engine_and_model_are_read() {
        assert_eq!(
            read_text("[ai]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n"),
            (ai(Some("ollama"), Some("llama3:8b")), vec![])
        );
    }

    #[test]
    fn missing_section_and_keys_are_unset() {
        assert_eq!(read_text(""), (AiConfig::default(), vec![]));
        assert_eq!(read_text("[ai]\n"), (AiConfig::default(), vec![]));
        assert_eq!(
            read_text("[ai]\nmodel = \"m\"\n"),
            (ai(None, Some("m")), vec![])
        );
    }

    // Spec: Unknown engine id kept.
    #[test]
    fn an_unknown_engine_id_is_kept_verbatim() {
        assert_eq!(
            read_text("[ai]\nengine = \"future-engine\"\n"),
            (ai(Some("future-engine"), None), vec![])
        );
    }

    // Spec: Empty string is unset.
    #[test]
    fn an_empty_string_is_unset() {
        assert_eq!(
            read_text("[ai]\nengine = \"\"\nmodel = \"\"\n"),
            (AiConfig::default(), vec![])
        );
    }

    // Spec: Invalid AI types fall back per key.
    #[test]
    fn a_non_string_key_falls_back_alone() {
        assert_eq!(
            read_text("[ai]\nengine = 3\nmodel = \"m\"\n"),
            (
                ai(None, Some("m")),
                vec!["ai.engine: expected a string".to_owned()]
            )
        );
        assert_eq!(
            read_text("[ai]\nengine = \"claude\"\nmodel = true\n"),
            (
                ai(Some("claude"), None),
                vec!["ai.model: expected a string".to_owned()]
            )
        );
    }

    // Spec: Non-table ai.
    #[test]
    fn a_non_table_ai_is_one_problem() {
        assert_eq!(
            read_text("ai = 3\n"),
            (AiConfig::default(), vec!["ai: expected a table".to_owned()])
        );
    }

    // Spec: Task tables parsed.
    #[test]
    fn task_tables_are_read_next_to_general() {
        let text = "[ai]\nengine = \"claude\"\nmodel = \"sonnet\"\n\
                    [ai.tasks.code]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n";
        assert_eq!(
            read_text(text),
            (
                cfg(&[
                    (Task::General, Some("claude"), Some("sonnet")),
                    (Task::Code, Some("ollama"), Some("llama3:8b")),
                ]),
                vec![]
            )
        );
    }

    #[test]
    fn task_tables_work_without_an_ai_engine() {
        assert_eq!(
            read_text("[ai.tasks.summarize]\nmodel = \"m\"\nengine = \"codex\"\n"),
            (cfg(&[(Task::Summarize, Some("codex"), Some("m"))]), vec![])
        );
    }

    // Spec: Empty task string is unset.
    #[test]
    fn an_empty_task_string_is_unset() {
        assert_eq!(
            read_text("[ai.tasks.chat]\nengine = \"\"\nmodel = \"\"\n"),
            (AiConfig::default(), vec![])
        );
    }

    // Spec: General task table and unknown tasks ignored.
    #[test]
    fn the_general_task_table_and_unknown_tasks_are_ignored() {
        let text = "[ai.tasks.general]\nengine = \"codex\"\n\
                    [ai.tasks.poetry]\nengine = \"claude\"\nmodel = 4\n\
                    [ai]\nengine = \"ollama\"\n";
        assert_eq!(read_text(text), (ai(Some("ollama"), None), vec![]));
        // Spec (config-unknown-keys): both tables are reported as unknown keys.
        let (_, ai, notice) = crate::core::config::Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(ai.get(Task::General).engine.as_deref(), Some("ollama"));
        assert_eq!(
            notice.as_deref(),
            Some("config (2 problems): unknown key: ai.tasks.general")
        );
    }

    // Spec: Unknown task engine kept.
    #[test]
    fn an_unknown_task_engine_is_kept() {
        assert_eq!(
            read_text("[ai.tasks.review]\nengine = \"future-engine\"\n"),
            (cfg(&[(Task::Review, Some("future-engine"), None)]), vec![])
        );
    }

    // Spec: Invalid task key type falls back per key.
    #[test]
    fn a_non_string_task_key_falls_back_alone() {
        assert_eq!(
            read_text("[ai.tasks.code]\nengine = 5\nmodel = \"opus\"\n"),
            (
                cfg(&[(Task::Code, None, Some("opus"))]),
                vec!["ai.tasks.code.engine: expected a string".to_owned()]
            )
        );
        assert_eq!(
            read_text("[ai.tasks.code]\nengine = \"claude\"\nmodel = false\n"),
            (
                cfg(&[(Task::Code, Some("claude"), None)]),
                vec!["ai.tasks.code.model: expected a string".to_owned()]
            )
        );
    }

    // Spec: Non-table ai.tasks.
    #[test]
    fn a_non_table_tasks_key_leaves_general_and_unsets_the_tasks() {
        assert_eq!(
            read_text("[ai]\nengine = \"claude\"\ntasks = 3\n"),
            (
                ai(Some("claude"), None),
                vec!["ai.tasks: expected a table".to_owned()]
            )
        );
    }

    // Spec: Non-table task.
    #[test]
    fn a_non_table_task_is_unset_and_the_others_survive() {
        assert_eq!(
            read_text("[ai.tasks]\ncode = 3\n[ai.tasks.chat]\nengine = \"codex\"\n"),
            (
                cfg(&[(Task::Chat, Some("codex"), None)]),
                vec!["ai.tasks.code: expected a table".to_owned()]
            )
        );
    }

    // Spec: Several task problems counted (order: general, then Task::ALL).
    #[test]
    fn problems_come_general_first_then_tasks_in_task_order() {
        let text = "[ai.tasks.chat]\nmodel = 6\n[ai.tasks.code]\nengine = 5\n\
                    [ai]\nmodel = 1\n";
        assert_eq!(
            read_text(text),
            (
                AiConfig::default(),
                vec![
                    "ai.model: expected a string".to_owned(),
                    "ai.tasks.code.engine: expected a string".to_owned(),
                    "ai.tasks.chat.model: expected a string".to_owned(),
                ]
            )
        );
    }

    // Spec (prompt-profiles): Profile set integrity.
    #[test]
    fn the_profile_set_is_fixed_ordered_and_unique() {
        let ids: Vec<&str> = Profile::ALL.iter().map(|p| p.id()).collect();
        assert_eq!(ids, ["analyst", "programmer"]);
        for (i, profile) in Profile::ALL.iter().enumerate() {
            assert_eq!(*profile as usize, i, "{}", profile.id());
        }
    }

    // Spec (prompt-profiles): Default.
    #[test]
    fn the_profile_defaults_to_programmer() {
        assert_eq!(Profile::default(), Profile::Programmer);
        assert_eq!(AiConfig::default().profile(), Profile::Programmer);
        for text in ["", "[ai]\n", "[ai]\nprofile = \"\"\n", "ai = 3\n"] {
            assert_eq!(read_text(text).0.profile(), Profile::Programmer, "{text:?}");
        }
    }

    // Spec (configuration): Profile parsed.
    #[test]
    fn both_profile_ids_are_read_without_a_problem() {
        for profile in Profile::ALL {
            let text = format!("[ai]\nprofile = \"{}\"\n", profile.id());
            let (config, problems) = read_text(&text);
            assert_eq!(config.profile(), profile);
            assert_eq!(problems, Vec::<String>::new());
        }
    }

    // Spec (configuration): Unknown profile value, case and spaces.
    #[test]
    fn an_unknown_profile_falls_back_alone_with_the_exact_problem() {
        for value in ["wizard", "Analyst", " analyst", "analyst ", "PROGRAMMER"] {
            let text = format!("[ai]\nprofile = \"{value}\"\nengine = \"ollama\"\n");
            let (config, problems) = read_text(&text);
            assert_eq!(config.profile(), Profile::Programmer, "{value:?}");
            assert_eq!(config.get(Task::General).engine.as_deref(), Some("ollama"));
            assert_eq!(
                problems,
                vec!["ai.profile: expected \"analyst\" or \"programmer\"".to_owned()],
                "{value:?}"
            );
        }
    }

    // Spec (configuration): Non-string profile.
    #[test]
    fn a_non_string_profile_falls_back_with_the_exact_problem() {
        for value in ["3", "true", "[\"analyst\"]", "{ a = 1 }"] {
            let (config, problems) = read_text(&format!("[ai]\nprofile = {value}\n"));
            assert_eq!(config.profile(), Profile::Programmer, "{value}");
            assert_eq!(
                problems,
                vec!["ai.profile: expected a string".to_owned()],
                "{value}"
            );
        }
    }

    // Spec (configuration): problems are counted with the others, general
    // keys first, then the profile, then the tasks.
    #[test]
    fn the_profile_problem_comes_after_the_general_keys_and_before_the_tasks() {
        let text = "[ai.tasks.code]\nengine = 5\n[ai]\nprofile = 1\nmodel = 2\n";
        assert_eq!(
            read_text(text).1,
            vec![
                "ai.model: expected a string".to_owned(),
                "ai.profile: expected a string".to_owned(),
                "ai.tasks.code.engine: expected a string".to_owned(),
            ]
        );
    }

    // The profile is not an assignment: it never touches the tasks.
    #[test]
    fn the_profile_is_independent_of_the_assignments() {
        let (config, _) = read_text("[ai]\nprofile = \"analyst\"\n");
        assert_eq!(config.get(Task::General), &Assignment::default());
        let mut want = AiConfig::default();
        want.set_profile(Profile::Analyst);
        assert_eq!(config, want);
        assert_ne!(config, AiConfig::default());
    }

    #[test]
    fn a_non_table_ai_reports_no_task_problems() {
        assert_eq!(
            read_text("ai = 3\n"),
            (AiConfig::default(), vec!["ai: expected a table".to_owned()])
        );
    }

    // Spec (configuration): Memory keys, Defaults.
    #[test]
    fn an_absent_memory_table_gives_the_defaults() {
        assert_eq!(memory_of("", None), (mem(false, false, 7437), vec![]));
        assert_eq!(memory_of("[ai]\n", None), (mem(false, false, 7437), vec![]));
        assert!(!MemoryConfig::default().active());
    }

    // Spec: Values parsed.
    #[test]
    fn memory_values_are_read() {
        let text = "[ai.memory]\nenabled = true\nacknowledged = true\nport = 8123\n";
        let (memory, problems) = memory_of(text, None);
        assert_eq!(memory, mem(true, true, 8123));
        assert!(memory.active());
        assert!(problems.is_empty());
    }

    // Spec: Enabled without acknowledgement is inactive.
    #[test]
    fn enabled_without_the_acknowledgement_is_not_active() {
        let (memory, problems) = memory_of("[ai.memory]\nenabled = true\n", None);
        assert_eq!(memory, mem(true, false, 7437));
        assert!(!memory.active());
        assert!(problems.is_empty());
    }

    // Spec: Port default from the environment.
    #[test]
    fn the_port_defaults_to_a_valid_engram_port_variable() {
        assert_eq!(memory_of("", Some("8123")).0.port, 8123);
        for bad in ["abc", "0", "70000", "", "-1", "80 80"] {
            assert_eq!(memory_of("", Some(bad)).0.port, 7437, "{bad:?}");
        }
        let with_key = "[ai.memory]\nport = 9000\n";
        assert_eq!(memory_of(with_key, Some("8123")).0.port, 9000);
    }

    // The mirror asks for its own consent: an old `acknowledged` is not it.
    #[test]
    fn mirror_acknowledged_defaults_to_off_and_reads_a_boolean() {
        let old = "[ai.memory]\nenabled = true\nacknowledged = true\n";
        assert!(!memory_of(old, None).0.mirror_acknowledged);
        let new = "[ai.memory]\nmirror_acknowledged = true\n";
        let (memory, problems) = memory_of(new, None);
        assert!(memory.mirror_acknowledged);
        assert_eq!(problems, Vec::<String>::new());
    }

    #[test]
    fn save_summaries_defaults_to_off_and_reads_a_boolean() {
        for text in ["", "[ai.memory]\nenabled = true\n"] {
            assert!(!memory_of(text, None).0.save_summaries, "{text:?}");
        }
        let (memory, problems) = memory_of("[ai.memory]\nsave_summaries = true\n", None);
        assert!(memory.save_summaries);
        assert!(problems.is_empty());
    }

    #[test]
    fn local_memory_defaults_on_and_reads_a_boolean() {
        for text in ["", "[ai.memory]\nenabled = true\n"] {
            assert!(memory_of(text, None).0.local, "{text:?}");
        }
        let (memory, problems) = memory_of("[ai.memory]\nlocal = false\n", None);
        assert!(!memory.local);
        assert!(problems.is_empty(), "{problems:?}");
        // The engram opt-in is a separate switch.
        let both = "[ai.memory]\nlocal = false\nenabled = true\nacknowledged = true\n";
        let (memory, _) = memory_of(both, None);
        assert!(memory.active() && !memory.local);
    }

    #[test]
    fn a_wrong_local_stays_on_with_its_problem() {
        let (memory, problems) = memory_of("[ai.memory]\nlocal = \"no\"\n", None);
        assert!(memory.local);
        assert_eq!(problems, ["ai.memory.local: expected a boolean"]);
    }

    #[test]
    fn a_wrong_save_summaries_stays_off_with_its_problem() {
        let (memory, problems) = memory_of("[ai.memory]\nsave_summaries = \"yes\"\n", None);
        assert!(!memory.save_summaries);
        assert_eq!(problems, ["ai.memory.save_summaries: expected a boolean"]);
    }

    // Spec: Wrong types and range.
    #[test]
    fn a_wrong_memory_value_falls_back_alone_with_its_problem() {
        let cases = [
            (
                "[ai.memory]\nenabled = \"yes\"\nacknowledged = true\n",
                mem(false, true, 7437),
                "ai.memory.enabled: expected a boolean",
            ),
            (
                "[ai.memory]\nacknowledged = 1\nenabled = true\n",
                mem(true, false, 7437),
                "ai.memory.acknowledged: expected a boolean",
            ),
            (
                "[ai.memory]\nport = 0\n",
                mem(false, false, 7437),
                "ai.memory.port: expected an integer from 1 to 65535",
            ),
            (
                "[ai.memory]\nport = 70000\n",
                mem(false, false, 7437),
                "ai.memory.port: expected an integer from 1 to 65535",
            ),
            (
                "[ai.memory]\nport = \"7437\"\n",
                mem(false, false, 7437),
                "ai.memory.port: expected an integer from 1 to 65535",
            ),
        ];
        for (text, memory, problem) in cases {
            assert_eq!(memory_of(text, None), (memory, vec![problem.to_owned()]));
        }
    }

    #[test]
    fn a_bad_port_falls_back_to_the_environment_default() {
        let (memory, problems) = memory_of("[ai.memory]\nport = 0\n", Some("8123"));
        assert_eq!(memory.port, 8123);
        assert_eq!(problems.len(), 1);
    }

    // Spec: Non-table ai.memory.
    #[test]
    fn a_non_table_memory_is_one_problem_with_the_defaults() {
        assert_eq!(
            memory_of("[ai]\nmemory = 3\n", None),
            (
                mem(false, false, 7437),
                vec!["ai.memory: expected a table".to_owned()]
            )
        );
    }

    // Spec: Unknown keys ignored.
    #[test]
    fn unknown_memory_keys_are_ignored() {
        let text = "[ai.memory]\nendpoint = \"http://x\"\nenabled = true\n";
        assert_eq!(memory_of(text, None), (mem(true, false, 7437), vec![]));
        // Spec (config-unknown-keys): the full load reports the unknown key.
        assert_eq!(
            full_load(text),
            (
                vec!["unknown key: ai.memory.endpoint".to_owned()],
                Some("config: unknown key: ai.memory.endpoint".to_owned())
            )
        );
    }

    // Tasks and memory are independent.
    #[test]
    fn memory_problems_follow_the_task_problems() {
        let table: Table = "[ai]\nmodel = 1\n[ai.memory]\nport = 0\n".parse().unwrap();
        let mut problems = Vec::new();
        read_with_port_env(&table, &mut problems, None);
        assert_eq!(
            problems,
            [
                "ai.model: expected a string",
                "ai.memory.port: expected an integer from 1 to 65535"
            ]
        );
    }

    // Spec (prompt-profiles): Context toggle, default and parse.
    #[test]
    fn the_context_defaults_to_true() {
        assert!(AiConfig::default().context());
        for text in ["", "[ai]\n", "ai = 3\n"] {
            assert!(read_text(text).0.context(), "{text:?}");
        }
    }

    #[test]
    fn a_boolean_context_is_read_without_a_problem() {
        for (value, want) in [("true", true), ("false", false)] {
            let (config, problems) = read_text(&format!("[ai]\ncontext = {value}\n"));
            assert_eq!(config.context(), want, "{value}");
            assert_eq!(problems, Vec::<String>::new());
        }
    }

    #[test]
    fn a_non_boolean_context_falls_back_to_true_with_the_exact_problem() {
        for value in ["\"no\"", "0", "[true]", "{ a = 1 }"] {
            let (config, problems) = read_text(&format!("[ai]\ncontext = {value}\n"));
            assert!(config.context(), "{value}");
            assert_eq!(
                problems,
                vec!["ai.context: expected a boolean".to_owned()],
                "{value}"
            );
        }
    }

    // The context is not an assignment and not the profile.
    #[test]
    fn the_context_is_independent_of_the_profile_and_the_assignments() {
        let (config, _) = read_text("[ai]\ncontext = false\nprofile = \"analyst\"\n");
        let mut want = AiConfig::default();
        want.set_context(false);
        want.set_profile(Profile::Analyst);
        assert_eq!(config, want);
        assert_ne!(config, AiConfig::default());
    }

    #[test]
    fn the_context_problem_comes_after_the_profile_problem() {
        let text = "[ai.tasks.code]\nengine = 5\n[ai]\ncontext = 1\nprofile = 1\n";
        assert_eq!(
            read_text(text).1,
            vec![
                "ai.profile: expected a string".to_owned(),
                "ai.context: expected a boolean".to_owned(),
                "ai.tasks.code.engine: expected a string".to_owned(),
            ]
        );
    }

    // Spec (chat-notify, configuration): the notify mode, default and parse.
    #[test]
    fn the_notify_mode_defaults_to_off_like_the_old_false() {
        assert_eq!(AiConfig::default().notify(), NotifyMode::Off);
        for text in ["", "[ai]\n", "ai = 3\n"] {
            assert_eq!(read_text(text).0.notify(), NotifyMode::Off, "{text:?}");
        }
    }

    #[test]
    fn a_legacy_boolean_maps_true_to_auto_and_false_to_off() {
        for (value, want) in [("true", NotifyMode::Auto), ("false", NotifyMode::Off)] {
            let (config, problems) = read_text(&format!("[ai]\nnotify = {value}\n"));
            assert_eq!(config.notify(), want, "{value}");
            assert_eq!(problems, Vec::<String>::new());
        }
    }

    #[test]
    fn the_four_mode_strings_are_read_without_a_problem() {
        for mode in NotifyMode::ALL {
            let (config, problems) = read_text(&format!("[ai]\nnotify = \"{}\"\n", mode.id()));
            assert_eq!(config.notify(), mode);
            assert_eq!(problems, Vec::<String>::new());
        }
    }

    #[test]
    fn an_unknown_notify_falls_back_to_off_with_the_exact_problem() {
        for value in ["\"yes\"", "\"Auto\"", "\"\"", "1", "[true]", "{ a = 1 }"] {
            let (config, problems) = read_text(&format!("[ai]\nnotify = {value}\n"));
            assert_eq!(config.notify(), NotifyMode::Off, "{value}");
            assert_eq!(problems, vec![NOTIFY_PROBLEM.to_owned()], "{value}");
        }
    }

    #[test]
    fn tool_mark_defaults_to_automatic_and_reads_each_value() {
        assert_eq!(AiConfig::default().tool_mark(), GlyphMode::Auto);
        for (value, want) in [
            ("auto", GlyphMode::Auto),
            ("emoji", GlyphMode::Emoji),
            ("text", GlyphMode::Text),
        ] {
            let (config, problems) = read_text(&format!("[ai]\ntool_mark = \"{value}\"\n"));
            assert_eq!(config.tool_mark(), want, "{value}");
            assert_eq!(problems, Vec::<String>::new(), "{value}");
        }
        let (config, problems) = read_text("[ai]\ncontext = true\n");
        assert_eq!(config.tool_mark(), GlyphMode::Auto);
        assert!(problems.is_empty());
    }

    #[test]
    fn a_bad_tool_mark_falls_back_to_automatic_with_the_exact_problem() {
        for value in [
            "\"Text\"",
            "\"\"",
            "\"tools\"",
            "true",
            "1",
            "[1]",
            "{ a = 1 }",
        ] {
            let (config, problems) = read_text(&format!("[ai]\ntool_mark = {value}\n"));
            assert_eq!(config.tool_mark(), GlyphMode::Auto, "{value}");
            assert_eq!(
                problems,
                vec!["ai.tool_mark: expected \"auto\", \"emoji\" or \"text\"".to_owned()],
                "{value}"
            );
        }
    }

    #[test]
    fn notify_sound_defaults_to_true_and_reads_a_boolean() {
        assert!(AiConfig::default().notify_sound());
        for (text, want) in [
            ("", true),
            ("[ai]\nnotify_sound = false\n", false),
            ("[ai]\nnotify_sound = true\n", true),
        ] {
            let (config, problems) = read_text(text);
            assert_eq!(config.notify_sound(), want, "{text:?}");
            assert_eq!(problems, Vec::<String>::new());
        }
    }

    #[test]
    fn a_non_boolean_notify_sound_falls_back_to_true_with_the_exact_problem() {
        for value in ["\"no\"", "0", "[false]"] {
            let (config, problems) = read_text(&format!("[ai]\nnotify_sound = {value}\n"));
            assert!(config.notify_sound(), "{value}");
            assert_eq!(
                problems,
                vec!["ai.notify_sound: expected a boolean".to_owned()],
                "{value}"
            );
        }
    }

    // Spec (configuration): The local-only key.
    #[test]
    fn local_only_is_off_by_default_and_reads_a_boolean() {
        assert!(!AiConfig::default().local_only());
        for (text, want) in [
            ("", false),
            ("[ai]\n", false),
            ("[ai]\nlocal_only = true\n", true),
            ("[ai]\nlocal_only = false\n", false),
        ] {
            let (config, problems) = read_text(text);
            assert_eq!(config.local_only(), want, "{text:?}");
            assert_eq!(problems, Vec::<String>::new(), "{text:?}");
        }
    }

    #[test]
    fn a_wrong_local_only_fails_closed_with_the_exact_problem() {
        for value in ["\"yes\"", "1", "0", "[false]", "{ a = 1 }"] {
            let (config, problems) = read_text(&format!("[ai]\nlocal_only = {value}\n"));
            assert!(config.local_only(), "{value}");
            assert_eq!(
                problems,
                vec![
                    "ai.local_only: expected true or false (local only is on until this is fixed)"
                        .to_owned()
                ],
                "{value}"
            );
        }
    }

    #[test]
    fn local_only_is_a_known_key_and_its_source_is_the_user() {
        let (config, problems) = read_text("[ai]\nlocal_only = true\n");
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.local_only_source(), LocalOnlySource::User);
        let mut table = Table::new();
        let mut ai = Table::new();
        ai.insert("local_only".to_owned(), Value::Boolean(true));
        table.insert("ai".to_owned(), Value::Table(ai));
        let mut problems = Vec::new();
        note_unknown_ai_keys(&table, &mut problems);
        assert_eq!(problems, Vec::<String>::new());
    }

    // Spec (configuration): `[ai.tools] enabled`, default and parse.
    #[test]
    fn tools_default_to_enabled() {
        assert!(AiConfig::default().tools_enabled());
        for text in ["", "[ai]\n", "[ai.tools]\n", "[ai.tools]\nother = 1\n"] {
            let (config, problems) = read_text(text);
            assert!(config.tools_enabled(), "{text:?}");
            assert!(problems.is_empty(), "{text:?}");
        }
    }

    // Spec (configuration, Tools key): Unknown keys ignored. `enabled`
    // applies, and the full load reports the unknown key.
    #[test]
    fn unknown_tools_keys_are_ignored() {
        let text = "[ai.tools]\nmode = \"fast\"\nenabled = true\n";
        let (config, problems) = read_text(text);
        assert!(config.tools_enabled());
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(
            full_load(text),
            (
                vec!["unknown key: ai.tools.mode".to_owned()],
                Some("config: unknown key: ai.tools.mode".to_owned())
            )
        );
    }

    #[test]
    fn a_boolean_tools_flag_is_read_without_a_problem() {
        for (value, want) in [("true", true), ("false", false)] {
            let (config, problems) = read_text(&format!("[ai.tools]\nenabled = {value}\n"));
            assert_eq!(config.tools_enabled(), want, "{value}");
            assert!(problems.is_empty(), "{value}");
        }
    }

    #[test]
    fn a_bad_tools_value_falls_back_to_enabled_with_the_exact_problem() {
        for value in ["1", "\"no\"", "[]"] {
            let (config, problems) = read_text(&format!("[ai.tools]\nenabled = {value}\n"));
            assert!(config.tools_enabled(), "{value}");
            assert_eq!(
                problems,
                vec!["ai.tools.enabled: expected a boolean".to_owned()],
                "{value}"
            );
        }
        let (config, problems) = read_text("[ai]\ntools = 3\n");
        assert!(config.tools_enabled());
        assert_eq!(problems, vec!["ai.tools: expected a table".to_owned()]);
    }

    #[test]
    fn the_tools_problem_follows_the_task_ones() {
        let (_, problems) = read_text("[ai]\nnotify = 1\n[ai.tools]\nenabled = 1\n");
        assert_eq!(
            problems,
            vec![
                NOTIFY_PROBLEM.to_owned(),
                "ai.tools.enabled: expected a boolean".to_owned(),
            ]
        );
    }

    #[test]
    fn compaction_defaults_to_auto_and_reads_off() {
        for text in [
            "",
            "[ai]\n",
            "[ai.chat]\n",
            "[ai.chat]\ncompaction = \"auto\"\n",
        ] {
            let (config, problems) = read_text(text);
            assert_eq!(config.compaction(), CompactionMode::Auto, "{text:?}");
            assert!(problems.is_empty(), "{text:?}");
        }
        let (config, problems) = read_text("[ai.chat]\ncompaction = \"off\"\n");
        assert_eq!(config.compaction(), CompactionMode::Off);
        assert!(problems.is_empty());
    }

    #[test]
    fn a_bad_compaction_falls_back_to_auto_with_the_exact_problem() {
        for value in ["\"OFF\"", "\"no\"", "false", "1", "\" off\""] {
            let (config, problems) = read_text(&format!("[ai.chat]\ncompaction = {value}\n"));
            assert_eq!(config.compaction(), CompactionMode::Auto, "{value}");
            assert_eq!(problems, vec![COMPACTION_PROBLEM.to_owned()], "{value}");
        }
        let (config, problems) = read_text("[ai]\nchat = 1\n");
        assert_eq!(config.compaction(), CompactionMode::Auto);
        assert_eq!(problems, vec!["ai.chat: expected a table".to_owned()]);
    }

    // Spec (configuration): `[ai.tools] review_always` (chat-write-grant D11).
    #[test]
    fn review_always_is_optional_and_empty_by_default() {
        for text in ["", "[ai.tools]\n", "[ai.tools]\napproval = \"run\"\n"] {
            let (config, problems) = read_text(text);
            assert!(!config.review_always().matches("a.txt"), "{text:?}");
            assert!(problems.is_empty(), "{text:?}: {problems:?}");
        }
    }

    #[test]
    fn review_always_reads_a_list_of_globs_and_ignores_case() {
        let (config, problems) =
            read_text("[ai.tools]\nreview_always = [\"docs/**\", \"*.SQL\"]\n");
        assert!(problems.is_empty(), "{problems:?}");
        let always = config.review_always();
        assert!(always.matches("Docs/a/b.md"));
        assert!(always.matches("dump.sql"));
        assert!(!always.matches("src/dump.sql"), "`*` stays in one folder");
        assert!(!always.matches("src/a.rs"));
    }

    #[test]
    fn a_bad_review_always_pattern_is_reported_once_and_skipped() {
        let (config, problems) =
            read_text("[ai.tools]\nreview_always = [\"/abs\", \"ok/*\", \"../x\", \"a{b,c}\"]\n");
        assert_eq!(
            problems,
            vec![
                "ai.tools.review_always: \"/abs\": the pattern must be relative to the root"
                    .to_owned(),
                "ai.tools.review_always: \"../x\": the pattern must stay inside the root"
                    .to_owned(),
                "ai.tools.review_always: \"a{b,c}\": braces and backslashes are not supported in a pattern"
                    .to_owned(),
            ]
        );
        assert!(config.review_always().matches("ok/a"), "the good one stays");
        assert!(!config.review_always().matches("/abs"));
    }

    #[test]
    fn a_review_always_that_is_not_a_list_of_strings_is_a_problem() {
        let (config, problems) = read_text("[ai.tools]\nreview_always = \"docs/**\"\n");
        assert_eq!(
            problems,
            vec!["ai.tools.review_always: expected a list of strings".to_owned()]
        );
        assert!(!config.review_always().matches("docs/a"));
        let (config, problems) = read_text("[ai.tools]\nreview_always = [1, \"a/*\"]\n");
        assert_eq!(
            problems,
            vec!["ai.tools.review_always: expected a list of strings".to_owned()]
        );
        assert!(config.review_always().matches("a/x"));
    }

    #[test]
    fn review_always_is_a_known_key() {
        let (problems, _) = full_load("[ai.tools]\nreview_always = [\"a/*\"]\n");
        assert!(problems.is_empty(), "{problems:?}");
    }

    // Spec (configuration): `[ai.tools] approval`, default and parse (D18).
    #[test]
    fn approval_defaults_to_ask() {
        assert_eq!(AiConfig::default().approval(), ApprovalMode::Ask);
        for text in [
            "",
            "[ai]\n",
            "[ai.tools]\n",
            "[ai.tools]\nenabled = false\n",
        ] {
            let (config, problems) = read_text(text);
            assert_eq!(config.approval(), ApprovalMode::Ask, "{text:?}");
            assert!(problems.is_empty(), "{text:?}");
        }
    }

    #[test]
    fn approval_reads_its_two_ids() {
        for (id, want) in [("ask", ApprovalMode::Ask), ("run", ApprovalMode::Run)] {
            let (config, problems) = read_text(&format!("[ai.tools]\napproval = \"{id}\"\n"));
            assert_eq!(config.approval(), want, "{id}");
            assert!(problems.is_empty(), "{id}");
        }
    }

    // Spec (configuration): `auto` was removed; the parser maps it to `ask`
    // with its own problem and never writes.
    #[test]
    fn auto_reads_as_ask_with_the_removed_problem() {
        let (config, problems) = read_text("[ai.tools]\napproval = \"auto\"\n");
        assert_eq!(config.approval(), ApprovalMode::Ask);
        assert_eq!(
            problems,
            vec!["ai.tools.approval: \"auto\" was removed; using \"ask\"".to_owned()]
        );
        assert_eq!(problems, vec![AUTO_REMOVED_PROBLEM.to_owned()]);
    }

    #[test]
    fn a_bad_approval_falls_back_to_ask_with_the_exact_problem() {
        for value in [
            "\"AUTO\"",
            "\"RUN\"",
            "\"Run\"",
            "\"yes\"",
            "true",
            "1",
            "\" auto\"",
        ] {
            let (config, problems) = read_text(&format!("[ai.tools]\napproval = {value}\n"));
            assert_eq!(config.approval(), ApprovalMode::Ask, "{value}");
            assert_eq!(problems, vec![APPROVAL_PROBLEM.to_owned()], "{value}");
        }
    }

    #[test]
    fn the_approval_problem_follows_the_enabled_one() {
        let (_, problems) = read_text("[ai.tools]\napproval = 1\nenabled = 1\n");
        assert_eq!(
            problems,
            vec![
                "ai.tools.enabled: expected a boolean".to_owned(),
                APPROVAL_PROBLEM.to_owned(),
            ]
        );
    }

    // Spec (configuration): the family toggles, default and parse: off, but
    // for the draft of an issue (D1).
    #[test]
    fn family_toggles_default_to_off_without_a_notice() {
        for text in ["", "[ai]\n", "[ai.tools]\n", "[ai.tools]\nother = 1\n"] {
            let (config, problems) = read_text(text);
            for toggle in ToolToggle::ALL {
                let on = toggle == ToolToggle::IssueDraft;
                assert_eq!(config.toggle(toggle), on, "{text:?} {toggle:?}");
            }
            assert!(problems.is_empty(), "{text:?}");
        }
    }

    // Spec (configuration, issue_draft): on by default; the key turns it off;
    // a wrong type falls back to the default with the usual notice.
    #[test]
    fn the_issue_draft_toggle_is_on_until_the_file_says_off() {
        assert!(AiConfig::default().toggle(ToolToggle::IssueDraft));
        let (config, problems) = read_text("[ai.tools]\nissue_draft = false\n");
        assert!(problems.is_empty());
        assert!(!config.toggle(ToolToggle::IssueDraft));
        assert_eq!(config.families(), FamilySet::LEGACY, "off is the old list");
        let (config, problems) = read_text("[ai.tools]\nissue_draft = \"no\"\n");
        assert!(config.toggle(ToolToggle::IssueDraft));
        assert_eq!(
            problems,
            vec!["ai.tools.issue_draft: expected a boolean".to_owned()]
        );
    }

    // Spec (configuration, D1): the master switch off offers no draft tool.
    #[test]
    fn the_master_switch_off_offers_no_issue_draft() {
        let (mut config, _) = read_text("[ai.tools]\nenabled = false\n");
        assert!(config.toggle(ToolToggle::IssueDraft), "the key is kept");
        assert_eq!(config.families(), FamilySet::LEGACY);
        config.set_tools_enabled(true);
        assert_eq!(
            config.families(),
            FamilySet::LEGACY.with(Family::IssueDraft)
        );
    }

    // Spec (project-memory-store, model saves): `memory_note` is offered only
    // with tools on and `[ai.memory] local` on, and it is no menu family.
    #[test]
    fn the_memory_note_needs_tools_and_local_memory_on() {
        let on = |text| read_text(text).0.memory_note_on();
        assert!(on(""), "both are on by default");
        assert!(!on("[ai.tools]\nenabled = false\n"));
        assert!(!on("[ai.memory]\nlocal = false\n"));
        let (config, _) = read_text("");
        assert!(!config.families().contains(Family::Memory));
        assert!(!FamilySet::ALL.contains(Family::Memory));
    }

    #[test]
    fn family_toggles_read_their_own_keys() {
        let (config, problems) = read_text("[ai.tools]\nwrite = true\nexec = true\n");
        let on: Vec<_> = ToolToggle::ALL
            .into_iter()
            .filter(|t| config.toggle(*t))
            .collect();
        assert_eq!(
            on,
            vec![ToolToggle::Write, ToolToggle::Exec, ToolToggle::IssueDraft]
        );
        assert!(problems.is_empty());
        let keys: Vec<_> = ToolToggle::ALL.into_iter().map(ToolToggle::key).collect();
        assert_eq!(
            keys,
            [
                "search",
                "write",
                "exec",
                "git",
                "git_write",
                "github",
                "issue_draft",
                "board"
            ]
        );
    }

    // Spec (configuration, GitHub on): the key turns on its own toggle only,
    // and a wrong type reports the key like the others.
    #[test]
    fn the_github_toggle_is_its_own_key() {
        let (config, problems) = read_text("[ai.tools]\ngithub = true\n");
        let on: Vec<_> = ToolToggle::ALL
            .into_iter()
            .filter(|t| config.toggle(*t))
            .collect();
        assert_eq!(on, vec![ToolToggle::Github, ToolToggle::IssueDraft]);
        assert!(problems.is_empty());
        assert_eq!(
            config.families(),
            FamilySet::LEGACY
                .with(Family::Github)
                .with(Family::IssueDraft),
            "only the GitHub family is added"
        );
        let (config, problems) = read_text("[ai.tools]\ngithub = \"yes\"\nwrite = true\n");
        assert!(!config.toggle(ToolToggle::Github) && config.toggle(ToolToggle::Write));
        assert_eq!(
            problems,
            vec!["ai.tools.github: expected a boolean".to_owned()]
        );
    }

    // Spec (configuration, Old file with no key): a file written before the
    // GitHub toggle existed reads it as off, with no problem, and the other
    // keys keep their values.
    #[test]
    fn an_old_file_with_no_github_key_reads_it_as_off() {
        let (config, problems) =
            read_text("[ai.tools]\nenabled = true\nsearch = true\ngit_write = true\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!config.toggle(ToolToggle::Github));
        assert!(config.toggle(ToolToggle::Search) && config.toggle(ToolToggle::GitWrite));
        assert!(!config.families().contains(Family::Github));
        // Triangulation: the same file with the key offers it.
        let (config, _) = read_text("[ai.tools]\nenabled = true\nsearch = true\ngithub = true\n");
        assert!(config.families().contains(Family::Github));
    }

    // Spec (configuration, enabled=false with github=true): the master switch
    // wins; the saved key is kept for when tools come back on.
    #[test]
    fn the_master_switch_off_offers_nothing_even_with_github_on() {
        let (mut config, problems) = read_text("[ai.tools]\nenabled = false\ngithub = true\n");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(!config.tools_enabled());
        assert!(config.toggle(ToolToggle::Github), "the key is kept");
        assert_eq!(config.families(), FamilySet::LEGACY);
        config.set_tools_enabled(true);
        assert_eq!(
            config.families(),
            FamilySet::LEGACY
                .with(Family::Github)
                .with(Family::IssueDraft)
        );
    }

    #[test]
    fn the_git_toggles_are_independent() {
        let (config, _) = read_text("[ai.tools]\ngit = false\ngit_write = true\n");
        assert!(!config.toggle(ToolToggle::Git));
        assert!(config.toggle(ToolToggle::GitWrite));
    }

    #[test]
    fn a_wrong_typed_toggle_falls_back_to_off_for_that_key_only() {
        let (config, problems) = read_text("[ai.tools]\ngit = \"yes\"\nsearch = true\n");
        assert!(!config.toggle(ToolToggle::Git));
        assert!(config.toggle(ToolToggle::Search));
        assert_eq!(
            problems,
            vec!["ai.tools.git: expected a boolean".to_owned()]
        );
    }

    #[test]
    fn the_toggle_problems_follow_the_approval_one() {
        let (_, problems) = read_text("[ai.tools]\nexec = 1\napproval = 2\nenabled = 3\n");
        assert_eq!(
            problems,
            vec![
                "ai.tools.enabled: expected a boolean".to_owned(),
                APPROVAL_PROBLEM.to_owned(),
                "ai.tools.exec: expected a boolean".to_owned(),
            ]
        );
    }

    #[test]
    fn a_non_table_tools_reports_no_toggle_problem() {
        let (config, problems) = read_text("[ai]\ntools = 3\n");
        assert!(!config.toggle(ToolToggle::Write));
        assert_eq!(problems, vec!["ai.tools: expected a table".to_owned()]);
    }

    #[test]
    fn set_toggle_changes_one_toggle_only() {
        let mut config = AiConfig::default();
        config.set_toggle(ToolToggle::GitWrite, true);
        assert!(config.toggle(ToolToggle::GitWrite));
        assert!(!config.toggle(ToolToggle::Git));
    }

    #[test]
    fn the_default_family_set_is_the_legacy_one_plus_the_issue_draft() {
        assert_eq!(
            AiConfig::default().families(),
            FamilySet::LEGACY.with(Family::IssueDraft)
        );
    }

    #[test]
    fn no_toggle_on_is_the_legacy_family_set() {
        let mut config = AiConfig::default();
        config.set_toggle(ToolToggle::IssueDraft, false);
        assert_eq!(config.families(), FamilySet::LEGACY);
    }

    #[test]
    fn each_toggle_adds_exactly_its_family_to_the_legacy_set() {
        for toggle in ToolToggle::ALL {
            let mut config = AiConfig::default();
            config.set_toggle(ToolToggle::IssueDraft, false);
            config.set_toggle(toggle, true);
            let set = config.families();
            assert_eq!(set, FamilySet::LEGACY.with(toggle.family()), "{toggle:?}");
            assert!(set.contains(Family::Read) && set.contains(Family::Pane));
        }
    }

    #[test]
    fn the_master_switch_off_leaves_only_the_legacy_set() {
        let (mut config, _) = read_text("[ai.tools]\nwrite = true\nexec = true\n");
        assert!(config.families().contains(Family::Exec));
        config.set_tools_enabled(false);
        assert_eq!(config.families(), FamilySet::LEGACY);
    }

    #[test]
    fn a_non_table_tools_reports_only_the_table_problem() {
        let (config, problems) = read_text("[ai]\ntools = \"auto\"\n");
        assert_eq!(config.approval(), ApprovalMode::Ask);
        assert_eq!(problems, vec!["ai.tools: expected a table".to_owned()]);
    }

    #[test]
    fn the_approval_problem_names_both_values() {
        assert_eq!(
            APPROVAL_PROBLEM,
            "ai.tools.approval: expected \"ask\" or \"run\""
        );
    }

    #[test]
    fn the_approval_mode_names_itself_and_round_trips() {
        assert_eq!(ApprovalMode::ALL, [ApprovalMode::Ask, ApprovalMode::Run]);
        for mode in ApprovalMode::ALL {
            assert_eq!(ApprovalMode::from_id(mode.id()), Some(mode));
        }
        assert_eq!(ApprovalMode::from_id("auto"), None);
        assert_eq!(ApprovalMode::from_id("Auto"), None);
        assert_eq!(ApprovalMode::from_id("RUN"), None);
        assert_eq!(ApprovalMode::from_id(" run"), None);
    }

    #[test]
    fn the_approval_mode_cycles_ask_run_both_ways() {
        let mut mode = ApprovalMode::Ask;
        for want in [ApprovalMode::Run, ApprovalMode::Ask] {
            mode = mode.cycled(true);
            assert_eq!(mode, want);
        }
        for want in [ApprovalMode::Run, ApprovalMode::Ask] {
            mode = mode.cycled(false);
            assert_eq!(mode, want);
        }
    }

    #[test]
    fn the_mode_cycles_through_the_four_values_both_ways() {
        let mut mode = NotifyMode::Auto;
        let mut seen = vec![mode];
        for _ in 0..4 {
            mode = mode.cycled(true);
            seen.push(mode);
        }
        assert_eq!(
            seen,
            [
                NotifyMode::Auto,
                NotifyMode::Desktop,
                NotifyMode::Bell,
                NotifyMode::Off,
                NotifyMode::Auto
            ]
        );
        assert_eq!(NotifyMode::Auto.cycled(false), NotifyMode::Off);
    }

    #[test]
    fn the_notify_flag_is_independent_and_its_problem_follows_the_context_one() {
        let (config, _) = read_text("[ai]\nnotify = true\ncontext = false\n");
        let mut want = AiConfig::default();
        want.set_context(false);
        want.set_notify(NotifyMode::Auto);
        assert_eq!(config, want);
        let text = "[ai.tasks.code]\nengine = 5\n[ai]\nnotify = 1\ncontext = 1\n";
        assert_eq!(
            read_text(text).1,
            vec![
                "ai.context: expected a boolean".to_owned(),
                NOTIFY_PROBLEM.to_owned(),
                "ai.tasks.code.engine: expected a string".to_owned(),
            ]
        );
    }

    // Spec (configuration, MCP server lists): the `[[ai.mcp.servers]]` parse.
    fn mcp_of(text: &str) -> (Vec<McpServer>, Vec<String>) {
        let (config, problems) = read_text(text);
        (config.mcp_servers().to_vec(), problems)
    }

    fn server(name: &str, command: &str) -> McpServer {
        McpServer {
            name: name.to_owned(),
            command: command.to_owned(),
            args: Vec::new(),
            env: Vec::new(),
            project: None,
            enabled: true,
            approval: McpApproval::Ask,
            local: false,
        }
    }

    #[test]
    fn no_mcp_table_gives_no_servers_and_no_notice() {
        assert_eq!(mcp_of(""), (Vec::new(), Vec::new()));
        assert_eq!(mcp_of("[ai]\nnotify = true\n").0, Vec::new());
    }

    #[test]
    fn an_entry_is_read_with_its_args_env_and_project() {
        let text = "[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"mcp-fs\"\n\
            args = [\"--root\", \"/home/u/dev\"]\nenv = [\"GITHUB_TOKEN\"]\n\n\
            [[ai.mcp.servers]]\nname = \"docs\"\ncommand = \"mcp-docs\"\n\
            project = \"/home/u/p\"\nenabled = false\ntimeout = 5\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(problems, Vec::<String>::new());
        let mut fs = server("fs", "mcp-fs");
        fs.args = vec!["--root".into(), "/home/u/dev".into()];
        fs.env = vec!["GITHUB_TOKEN".into()];
        let mut docs = server("docs", "mcp-docs");
        docs.project = Some("/home/u/p".into());
        docs.enabled = false;
        assert_eq!(servers, vec![fs, docs]);
        // Spec (config-unknown-keys): the full load reports the entry's
        // unknown key.
        assert_eq!(
            full_load(text).0,
            ["unknown key: ai.mcp.servers[1].timeout"]
        );
    }

    // Spec (configuration, MCP server lists): Unknown keys ignored. The
    // valid keys apply, the entry is kept, and the full load reports the
    // unknown key.
    #[test]
    fn unknown_mcp_entry_keys_are_ignored() {
        let text = "[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"mcp-fs\"\ntimeout = 5\n";
        assert_eq!(mcp_of(text), (vec![server("fs", "mcp-fs")], Vec::new()));
        assert_eq!(
            full_load(text),
            (
                vec!["unknown key: ai.mcp.servers[0].timeout".to_owned()],
                Some("config: unknown key: ai.mcp.servers[0].timeout".to_owned())
            )
        );
    }

    // Spec (configuration, The local key of an MCP server): read, default
    // false, a known key.
    #[test]
    fn local_is_read_per_entry_and_defaults_to_false() {
        let text = "[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"mcp-fs\"\nlocal = true\n\n\
            [[ai.mcp.servers]]\nname = \"ga4\"\ncommand = \"mcp-ga4\"\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(
            servers.iter().map(|s| s.local).collect::<Vec<_>>(),
            [true, false]
        );
        assert_eq!(full_load(text).0, Vec::<String>::new());
    }

    #[test]
    fn a_wrong_local_keeps_the_entry_as_not_local_and_says_so() {
        let text = "[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"mcp-fs\"\nlocal = \"yes\"\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(servers, vec![server("fs", "mcp-fs")]);
        assert_eq!(
            problems,
            ["ai.mcp.servers[0].local: expected a boolean".to_owned()]
        );
    }

    #[test]
    fn an_invalid_entry_is_skipped_whole_and_the_others_are_kept() {
        let text = "[[ai.mcp.servers]]\nname = \"a\"\ncommand = 5\n\n\
            [[ai.mcp.servers]]\nname = \"b\"\ncommand = \"mcp-b\"\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(servers, vec![server("b", "mcp-b")]);
        assert_eq!(
            problems,
            vec!["ai.mcp.servers[0].command: expected a non-empty string".to_owned()]
        );
    }

    #[test]
    fn each_field_has_its_own_exact_problem() {
        let cases = [
            (
                "name = \"a b\"\ncommand = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "name = \"\"\ncommand = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "command = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "name = \"Fs\"\ncommand = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "name = \"a_b\"\ncommand = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "name = \"aaaaaaaaaaaaaaaaaaaaaaaaa\"\ncommand = \"x\"",
                "name: expected a name of lowercase letters, digits and - (1 to 24 characters)",
            ),
            (
                "name = \"a\"\ncommand = \"  \"",
                "command: expected a non-empty string",
            ),
            (
                "name = \"a\"\ncommand = \"x\"\nargs = \"--x\"",
                "args: expected an array of strings",
            ),
            (
                "name = \"a\"\ncommand = \"x\"\nargs = [1]",
                "args: expected an array of strings",
            ),
            (
                "name = \"a\"\ncommand = \"x\"\nenv = [1]",
                "env: expected an array of variable names",
            ),
            (
                "name = \"a\"\ncommand = \"x\"\nproject = \"rel/p\"",
                "project: expected an absolute path",
            ),
            (
                "name = \"a\"\ncommand = \"x\"\nproject = 3",
                "project: expected an absolute path",
            ),
        ];
        for (body, want) in cases {
            let (servers, problems) = mcp_of(&format!("[[ai.mcp.servers]]\n{body}\n"));
            assert_eq!(servers, Vec::new(), "{body}");
            assert_eq!(
                problems,
                vec![format!("ai.mcp.servers[0].{want}")],
                "{body}"
            );
        }
    }

    #[test]
    fn a_secret_value_in_env_is_refused_and_never_echoed() {
        for env in [
            "[\"\u{ff27}\u{ff29}\u{ff34}\"]",
            "[\"\u{410}BC\"]",
            "[\"A\u{200b}B\"]",
            "[\"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"]",
            "{ GITHUB_TOKEN = \"abc\" }",
            "[\"GITHUB_TOKEN=abc\"]",
            "[\"a b\"]",
            "[\"\"]",
        ] {
            let text = format!("[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\nenv = {env}\n");
            let (servers, problems) = mcp_of(&text);
            assert_eq!(servers, Vec::new(), "{env}");
            assert_eq!(
                problems,
                vec!["ai.mcp.servers[0].env: expected an array of variable names".to_owned()],
                "{env}"
            );
            assert!(!problems.concat().contains("abc"), "{env}");
        }
    }

    #[test]
    fn a_wrong_enabled_falls_back_alone_and_keeps_the_entry() {
        let text = "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\nenabled = \"no\"\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(servers, vec![server("a", "x")]);
        assert_eq!(
            problems,
            vec!["ai.mcp.servers[0].enabled: expected a boolean".to_owned()]
        );
    }

    // Spec (configuration, MCP server lists): approval missing means ask,
    // each valid level parses.
    #[test]
    fn approval_missing_means_ask_and_each_valid_level_parses() {
        let (servers, problems) = mcp_of("[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\n");
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(servers[0].approval, McpApproval::Ask);
        for (value, level) in [
            ("ask", McpApproval::Ask),
            ("reads", McpApproval::Reads),
            ("all", McpApproval::All),
        ] {
            let text = format!(
                "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\napproval = \"{value}\"\n"
            );
            let (servers, problems) = mcp_of(&text);
            assert_eq!(problems, Vec::<String>::new(), "{value}");
            assert_eq!(servers[0].approval, level, "{value}");
            assert_eq!(level.key(), value);
        }
    }

    // Spec (configuration): an invalid approval value gives a notice and
    // asks; a bad approval does not drop the entry or its siblings.
    #[test]
    fn an_invalid_approval_asks_with_a_notice_and_keeps_the_entry_and_its_siblings() {
        for bad in ["\"sometimes\"", "\"ALL\"", "\"\"", "true", "3", "[\"all\"]"] {
            let text = format!(
                "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\napproval = {bad}\n\n\
                [[ai.mcp.servers]]\nname = \"b\"\ncommand = \"y\"\napproval = \"all\"\n"
            );
            let (servers, problems) = mcp_of(&text);
            assert_eq!(
                problems,
                vec![
                    "ai.mcp.servers[0].approval: expected \"ask\", \"reads\" or \"all\"".to_owned()
                ],
                "{bad}"
            );
            assert_eq!(servers.len(), 2, "{bad}");
            assert_eq!(servers[0].approval, McpApproval::Ask, "{bad}");
            assert_eq!(servers[1].approval, McpApproval::All, "{bad}");
        }
    }

    // Spec (configuration): `approval` is a known key, so the full load adds
    // no unknown-key notice; a bad value reaches the load notice with the
    // server index.
    #[test]
    fn approval_is_a_known_key_and_its_problem_reaches_the_load_notice() {
        let ok = "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\napproval = \"reads\"\n";
        assert_eq!(full_load(ok), (Vec::new(), None));
        let bad = "[[ai.mcp.servers]]\nname = \"a\"\ncommand = \"x\"\n\n\
            [[ai.mcp.servers]]\nname = \"b\"\ncommand = \"y\"\napproval = 1\n";
        let (problems, notice) = full_load(bad);
        assert_eq!(
            problems,
            ["ai.mcp.servers[1].approval: expected \"ask\", \"reads\" or \"all\""]
        );
        assert_eq!(
            notice.as_deref(),
            Some("config: ai.mcp.servers[1].approval: expected \"ask\", \"reads\" or \"all\"")
        );
    }

    #[test]
    fn the_debug_of_a_server_prints_its_approval_and_still_no_command() {
        let mut one = server("a", "secret-cmd");
        one.approval = McpApproval::All;
        let text = format!("{one:?}");
        assert!(text.contains("approval: All"), "{text}");
        assert!(!text.contains("secret-cmd"), "{text}");
    }

    #[test]
    fn a_duplicate_name_skips_the_later_entry_but_a_project_may_reuse_a_global_name() {
        let text = "[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"one\"\n\n\
            [[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"two\"\n";
        let (servers, problems) = mcp_of(text);
        assert_eq!(servers, vec![server("fs", "one")]);
        assert_eq!(
            problems,
            vec!["ai.mcp.servers[1].name: duplicate name".to_owned()]
        );
        let text = format!(
            "{text}\n[[ai.mcp.servers]]\nname = \"fs\"\ncommand = \"three\"\nproject = \"/p\"\n"
        );
        let (servers, problems) = mcp_of(&text);
        assert_eq!(servers.len(), 2);
        assert_eq!(problems.len(), 1, "{problems:?}");
    }

    #[test]
    fn wrong_container_types_are_one_problem_each() {
        assert_eq!(
            mcp_of("[ai]\nmcp = 3\n"),
            (Vec::new(), vec!["ai.mcp: expected a table".to_owned()])
        );
        assert_eq!(
            mcp_of("[ai.mcp]\nservers = 3\n"),
            (
                Vec::new(),
                vec!["ai.mcp.servers: expected an array of tables".to_owned()]
            )
        );
        assert_eq!(
            mcp_of("[ai.mcp]\nservers = [1]\n"),
            (
                Vec::new(),
                vec!["ai.mcp.servers: expected an array of tables".to_owned()]
            )
        );
    }

    #[test]
    fn mcp_problems_follow_the_tools_problems_in_the_notice_order() {
        let text = "[ai.tools]\nenabled = 1\napproval = 2\n\n\
            [[ai.mcp.servers]]\nname = \"a\"\ncommand = 5\n";
        assert_eq!(
            read_text(text).1,
            vec![
                "ai.tools.enabled: expected a boolean".to_owned(),
                APPROVAL_PROBLEM.to_owned(),
                "ai.mcp.servers[0].command: expected a non-empty string".to_owned(),
            ]
        );
        let (_, _, notice) = crate::core::config::Config::load_with_ai(Ok(text.to_owned()), None);
        assert_eq!(
            notice.as_deref(),
            Some("config (3 problems): ai.tools.enabled: expected a boolean")
        );
    }

    #[test]
    fn a_name_of_24_characters_and_a_variable_of_64_bytes_are_the_limits() {
        let name = format!("{}-9", "a".repeat(22));
        let var = "V".repeat(64);
        let text =
            format!("[[ai.mcp.servers]]\nname = \"{name}\"\ncommand = \"x\"\nenv = [\"{var}\"]\n");
        let (servers, problems) = mcp_of(&text);
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(servers[0].name, name);
        assert_eq!(servers[0].env, vec![var]);
    }

    #[test]
    fn debug_never_prints_the_command_args_or_env() {
        let mut one = server("fs", "/secret/bin/mcp");
        one.args = vec!["--token=hunter2".into()];
        one.env = vec!["GITHUB_TOKEN".into(), "OTHER".into()];
        one.project = Some("/home/u/p".into());
        let text = format!("{one:?}");
        for hidden in ["secret", "hunter2", "GITHUB_TOKEN", "OTHER"] {
            assert!(!text.contains(hidden), "{text}");
        }
        for shown in ["fs", "/home/u/p", "enabled: true", "args: 1", "env: 2"] {
            assert!(text.contains(shown), "{text}");
        }
    }

    // Spec (ai-task-models): Task set integrity; Set all covers five tasks.
    #[test]
    fn orchestrate_is_the_sixth_task_and_set_all_stays_at_five() {
        assert_eq!(Task::Orchestrate as usize, 5);
        assert_eq!(Task::Orchestrate.table(), "ai.tasks.orchestrate");
        assert_eq!(Task::SET_ALL, Task::ALL[..5]);
    }

    // Spec (ai-task-models): Task set integrity [W8]; Set all excludes Simple.
    #[test]
    fn simple_is_the_seventh_task_and_set_all_is_unchanged() {
        assert_eq!(Task::ALL.len(), 18);
        assert_eq!(Task::Simple as usize, 6);
        assert_eq!(Task::Simple.id(), "simple");
        assert_eq!(Task::Simple.table(), "ai.tasks.simple");
        assert_eq!(Task::ALL[6], Task::Simple);
        assert_eq!(Task::SET_ALL, Task::ALL[..5]);
    }

    // Spec (configuration): Simple slot [W8].
    #[test]
    fn the_simple_slot_is_parsed_falls_back_to_general_and_flags_a_wrong_type() {
        let (config, problems) =
            read_text("[ai.tasks.simple]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n");
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.get(Task::Simple), &asg("ollama", "llama3:8b"));
        let (config, _) = read_text("[ai]\nengine = \"codex\"\nmodel = \"default\"\n");
        assert_eq!(config.get(Task::Simple), &Assignment::default());
        assert_eq!(
            config.resolve(Task::Simple),
            (asg("codex", "default"), true)
        );
        assert_eq!(config.label(Task::Simple), "(default)");
        let (config, problems) = read_text("[ai.tasks.simple]\nengine = 3\n");
        assert_eq!(problems, vec!["ai.tasks.simple.engine: expected a string"]);
        assert_eq!(config.get(Task::Simple), &Assignment::default());
        let (_, problems) = read_text("[ai.tasks]\nsimple = 1\n");
        assert_eq!(problems, vec!["ai.tasks.simple: expected a table"]);
    }

    // Spec (configuration): an older build ignores the table and keeps every
    // other slot.
    #[test]
    fn a_simple_table_leaves_every_other_slot_as_written() {
        let (config, problems) = read_text(
            "[ai]\nengine = \"claude\"\nmodel = \"opus\"\n[ai.tasks.code]\nengine = \"codex\"\nmodel = \"default\"\n[ai.tasks.orchestrate]\nengine = \"claude\"\nmodel = \"sonnet\"\n[ai.tasks.simple]\nengine = \"ollama\"\nmodel = \"llama3:8b\"\n",
        );
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.get(Task::General), &asg("claude", "opus"));
        assert_eq!(config.get(Task::Code), &asg("codex", "default"));
        assert_eq!(config.get(Task::Orchestrate), &asg("claude", "sonnet"));
        assert_eq!(config.get(Task::Simple), &asg("ollama", "llama3:8b"));
    }

    // Spec (ai-task-models, S3): the judge rows are the eighth and ninth task.
    #[test]
    fn the_judges_are_the_last_two_tasks_and_set_all_stays_at_five() {
        assert_eq!(Task::JudgeA as usize, 7);
        assert_eq!(Task::JudgeB as usize, 8);
        assert_eq!(Task::Orchestrate as usize, 5);
        assert_eq!(Task::JudgeA.id(), "judge-a");
        assert_eq!(Task::JudgeB.id(), "judge-b");
        assert_eq!(Task::JudgeA.table(), "ai.tasks.judge-a");
        assert_eq!(Task::JudgeB.table(), "ai.tasks.judge-b");
        assert_eq!(Task::JUDGES, [Task::JudgeA, Task::JudgeB]);
        assert_eq!(Task::SET_ALL, Task::ALL[..5]);
    }

    // Spec (configuration, S3): both judge tables are parsed, absent means
    // unassigned, a wrong type is flagged by its key.
    #[test]
    fn the_judge_slots_are_parsed_and_flag_a_wrong_type() {
        let (config, problems) = read_text(
            "[ai.tasks.judge-a]\nengine = \"claude\"\nmodel = \"opus\"\n[ai.tasks.judge-b]\nengine = \"codex\"\nmodel = \"default\"\n",
        );
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.get(Task::JudgeA), &asg("claude", "opus"));
        assert_eq!(config.get(Task::JudgeB), &asg("codex", "default"));
        let (config, _) = read_text("[ai]\nengine = \"codex\"\nmodel = \"default\"\n");
        assert_eq!(config.get(Task::JudgeA), &Assignment::default());
        assert_eq!(config.label(Task::JudgeB), "(default)");
        let (_, problems) = read_text("[ai.tasks.judge-a]\nengine = 3\n");
        assert_eq!(problems, vec!["ai.tasks.judge-a.engine: expected a string"]);
        let (_, problems) = read_text("[ai.tasks]\njudge-b = 1\n");
        assert_eq!(problems, vec!["ai.tasks.judge-b: expected a table"]);
    }

    // Spec (configuration, S3): the ids are known keys now, so the table is
    // no unknown-key note.
    #[test]
    fn a_judge_table_is_a_known_key() {
        let text = "[ai.tasks.judge-a]\nengine = \"claude\"\nmodel = \"opus\"\n";
        let (_, _, notice) = crate::core::config::Config::load_with_ai(Ok(text.into()), None);
        assert_eq!(notice, None);
    }

    // Spec (ai-task-models, S3): judge-a own, else review, else general.
    #[test]
    fn judge_a_is_its_own_then_review_then_general() {
        let general = (Task::General, Some("claude"), Some("opus"));
        let review = (Task::Review, Some("codex"), Some("default"));
        let own = (Task::JudgeA, Some("gemini"), Some("pro"));
        assert_eq!(
            cfg(&[general, review, own]).resolve_judges().a,
            asg("gemini", "pro")
        );
        assert_eq!(
            cfg(&[general, review]).resolve_judges().a,
            asg("codex", "default")
        );
        assert_eq!(cfg(&[general]).resolve_judges().a, asg("claude", "opus"));
    }

    // Spec (ai-task-models, S3): judge-b own, else review when it differs
    // from a, else a (not independent).
    #[test]
    fn judge_b_is_its_own_then_a_different_review_then_a() {
        let general = (Task::General, Some("claude"), Some("opus"));
        let review = (Task::Review, Some("codex"), Some("default"));
        let b = (Task::JudgeB, Some("gemini"), Some("pro"));
        let both = cfg(&[general, review, b]).resolve_judges();
        assert_eq!(
            (both.b.clone(), both.b != both.a),
            (asg("gemini", "pro"), true)
        );
        let by_review = cfg(&[general, review]).resolve_judges();
        assert_eq!(by_review.a, asg("codex", "default"));
        // Review is `a`, so b falls to `a` and they are not independent.
        assert_eq!(
            (by_review.b.clone(), by_review.b != by_review.a),
            (asg("codex", "default"), false)
        );
        let own_a = (Task::JudgeA, Some("gemini"), Some("pro"));
        let split = cfg(&[general, review, own_a]).resolve_judges();
        assert_eq!(
            (split.b.clone(), split.b != split.a),
            (asg("codex", "default"), true)
        );
        let one = cfg(&[general]).resolve_judges();
        assert_eq!(
            (one.b.clone(), one.b != one.a),
            (asg("claude", "opus"), false)
        );
    }

    // Spec (ai-task-models, S3): an own judge-b equal to a is not independent.
    #[test]
    fn an_own_judge_b_equal_to_a_is_not_independent() {
        let a = (Task::JudgeA, Some("claude"), Some("opus"));
        let b = (Task::JudgeB, Some("claude"), Some("opus"));
        let set = cfg(&[a, b]).resolve_judges();
        assert_eq!(
            (set.b.clone(), set.b != set.a),
            (asg("claude", "opus"), false)
        );
    }

    // The effective assignment of a judge task is its fallback chain, so the
    // roster of a run needs no special case.
    #[test]
    fn resolving_a_judge_task_follows_the_judge_chain() {
        let review = (Task::Review, Some("codex"), Some("default"));
        let config = cfg(&[review]);
        assert_eq!(config.resolve(Task::JudgeA).0, asg("codex", "default"));
        assert_eq!(config.resolve(Task::JudgeB).0, asg("codex", "default"));
    }

    // Review m7: a cleared slot of these is absent from the file.
    #[test]
    fn only_the_role_tasks_are_removable() {
        let removable: Vec<_> = Task::ALL.into_iter().filter(|t| t.removable()).collect();
        assert_eq!(
            removable,
            [
                [Task::Orchestrate, Task::Simple].as_slice(),
                Task::ROLES[9..].as_ref(),
                Task::ROLES[..9].as_ref(),
            ]
            .concat()
        );
    }

    // Spec (ai-task-models, S3): the roles aggregate.
    #[test]
    fn the_roles_aggregate_is_not_set_shared_or_mixed() {
        assert_eq!(cfg(&[]).roles_aggregate(), "(not set)");
        let mut all = Task::ROLES.map(|task| (task, Some("claude"), Some("opus")));
        assert_eq!(cfg(&all).roles_aggregate(), "claude › opus");
        assert_eq!(cfg(&all[1..]).roles_aggregate(), "(mixed)");
        all[10] = (Task::JudgeB, Some("codex"), Some("default"));
        assert_eq!(cfg(&all).roles_aggregate(), "(mixed)");
    }

    // Spec (ai-task-models, S3): an untouched file gains no judge table.
    #[test]
    fn the_aggregate_ignores_the_judges() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("opus")),
            (Task::JudgeA, Some("ollama"), Some("llama3:8b")),
        ]);
        assert_eq!(config.aggregate(), "claude › opus");
    }

    // Spec (ai-task-models): the aggregate ignores `simple`.
    #[test]
    fn the_aggregate_ignores_simple() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("opus")),
            (Task::Simple, Some("ollama"), Some("llama3:8b")),
        ]);
        assert_eq!(config.aggregate(), "claude › opus");
    }

    // Spec (configuration): Slot parsed, Absent means unassigned.
    #[test]
    fn the_orchestrate_slot_is_parsed_and_absent_means_unassigned() {
        let (config, problems) =
            read_text("[ai.tasks.orchestrate]\nengine = \"claude\"\nmodel = \"opus\"\n");
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.get(Task::Orchestrate), &asg("claude", "opus"),);
        assert_eq!(config.get(Task::Code), &Assignment::default());
        let (config, _) = read_text("[ai]\nengine = \"codex\"\nmodel = \"default\"\n");
        assert_eq!(config.get(Task::Orchestrate), &Assignment::default());
        assert_eq!(
            config.resolve(Task::Orchestrate),
            (asg("codex", "default"), true)
        );
        assert_eq!(config.label(Task::Orchestrate), "(default)");
    }

    // Spec (ai-task-models): the aggregate ignores `orchestrate`.
    #[test]
    fn the_aggregate_ignores_orchestrate() {
        let config = cfg(&[
            (Task::General, Some("claude"), Some("opus")),
            (Task::Orchestrate, Some("codex"), Some("default")),
        ]);
        assert_eq!(config.aggregate(), "claude › opus");
    }

    // Spec (configuration): Defaults.
    #[test]
    fn the_orchestrator_defaults() {
        for text in ["", "[ai]\n", "[ai.orchestrator]\n"] {
            let (config, problems) = read_text(text);
            assert_eq!(
                config.orchestrator,
                OrchestratorConfig::default(),
                "{text:?}"
            );
            assert_eq!(problems, Vec::<String>::new(), "{text:?}");
        }
        let defaults = OrchestratorConfig::default();
        assert!(!defaults.enabled);
        assert!(!defaults.acknowledged);
        assert_eq!(defaults.worker_timeout_secs, 600);
    }

    #[test]
    fn the_orchestrator_keys_are_read() {
        let (config, problems) = read_text(
            "[ai.orchestrator]\nenabled = true\nacknowledged = true\nworker_timeout_secs = 30\n",
        );
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(
            config.orchestrator,
            OrchestratorConfig {
                enabled: true,
                acknowledged: true,
                worker_timeout_secs: 30,
                ..OrchestratorConfig::default()
            }
        );
        let (config, _) = read_text("[ai.orchestrator]\nworker_timeout_secs = 3600\n");
        assert_eq!(config.orchestrator.worker_timeout_secs, 3600);
    }

    // Spec (configuration): the S3 run limits, their defaults and ranges.
    #[test]
    fn the_run_limits_are_read_with_their_ranges() {
        let defaults = OrchestratorConfig::default();
        assert_eq!(
            (
                defaults.max_parallel,
                defaults.max_workers,
                defaults.run_timeout_mins
            ),
            (2, 8, 60)
        );
        let (config, problems) = read_text(
            "[ai.orchestrator]\nmax_parallel = 4\nmax_workers = 32\nrun_timeout_mins = 480\n",
        );
        assert_eq!(problems, Vec::<String>::new());
        let orch = config.orchestrator;
        assert_eq!(
            (orch.max_parallel, orch.max_workers, orch.run_timeout_mins),
            (4, 32, 480)
        );
        let bad = [
            ("max_parallel", "0", "1 to 4"),
            ("max_parallel", "5", "1 to 4"),
            ("max_workers", "33", "1 to 32"),
            ("run_timeout_mins", "481", "1 to 480"),
            ("run_timeout_mins", "\"60\"", "1 to 480"),
            ("max_turns", "0", "1 to 24"),
            ("max_turns", "25", "1 to 24"),
            ("max_turns", "\"6\"", "1 to 24"),
        ];
        for (key, value, range) in bad {
            let text = format!("[ai.orchestrator]\nenabled = true\n{key} = {value}\n");
            let (config, problems) = read_text(&text);
            assert_eq!(
                config.orchestrator,
                OrchestratorConfig {
                    enabled: true,
                    ..OrchestratorConfig::default()
                },
                "{key}"
            );
            assert_eq!(
                problems,
                [format!(
                    "ai.orchestrator.{key}: expected an integer from {range}"
                )],
                "{key} = {value}"
            );
        }
    }

    // Spec (configuration): S4 `max_turns`, default 6, range 1 to 24.
    #[test]
    fn max_turns_is_read_with_its_range() {
        assert_eq!(OrchestratorConfig::default().max_turns, 6);
        let (config, problems) = read_text("[ai.orchestrator]\nmax_turns = 24\n");
        assert_eq!(problems, Vec::<String>::new());
        assert_eq!(config.orchestrator.max_turns, 24);
    }

    // S5 (config freeze, 2026-10-29): the key is `acknowledged`, as in
    // `[ai.memory]`; the chain-only `notice_accepted` never shipped and is not
    // read (an unknown key, ignored).
    #[test]
    fn the_old_notice_key_is_not_an_alias() {
        let (config, problems) = read_text("[ai.orchestrator]\nnotice_accepted = true\n");
        assert_eq!(config.orchestrator, OrchestratorConfig::default());
        assert_eq!(problems, Vec::<String>::new());
    }

    // Spec (configuration): Bad value falls back, other keys stay.
    #[test]
    fn a_bad_orchestrator_value_falls_back_on_its_own() {
        for bad in ["29", "3601", "0", "-5", "\"600\"", "true", "1.5"] {
            let text = format!("[ai.orchestrator]\nenabled = true\nworker_timeout_secs = {bad}\n");
            let (config, problems) = read_text(&text);
            assert!(config.orchestrator.enabled, "{bad}");
            assert_eq!(config.orchestrator.worker_timeout_secs, 600, "{bad}");
            assert_eq!(
                problems,
                ["ai.orchestrator.worker_timeout_secs: expected an integer from 30 to 3600"],
                "{bad}"
            );
        }
        let (config, problems) =
            read_text("[ai.orchestrator]\nenabled = \"yes\"\nacknowledged = 1\n");
        assert_eq!(config.orchestrator, OrchestratorConfig::default());
        assert_eq!(
            problems,
            [
                "ai.orchestrator.enabled: expected a boolean",
                "ai.orchestrator.acknowledged: expected a boolean"
            ]
        );
        let (config, problems) = read_text("[ai]\norchestrator = 3\n");
        assert_eq!(config.orchestrator, OrchestratorConfig::default());
        assert_eq!(problems, ["ai.orchestrator: expected a table"]);
    }

    // Spec (configuration): Older build ignores keys; unknown keys ignored.
    #[test]
    fn unknown_orchestrator_keys_are_ignored() {
        let (config, problems) = read_text("[ai.orchestrator]\nmax_helpers = 3\nfuture = 1\n");
        assert_eq!(config.orchestrator, OrchestratorConfig::default());
        assert_eq!(problems, Vec::<String>::new());
    }
}
