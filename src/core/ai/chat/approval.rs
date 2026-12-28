//! The approval of one chat: what the user is asked to allow and the pure
//! transitions around it.
//!
//! A chat has at most one pending approval. Only an explicit press answers
//! it; a key repeat or release, a timeout or anything else never does. This
//! module holds no IO and does not know which key means what: the caller
//! maps keys to a [`Reply`].

use crate::core::tasks::board_view::BoardText;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;

use crate::core::ai::tools::remote::Remote;
use crate::core::ai::tools::shell::Effects;
use crate::core::ai::{
    chat::{
        BlockWhy,
        engine::{CallId, Decision},
        remote_ask::RemoteAsk,
        review::{self, BatchReview, CommitReview, GithubWriteReview, ScreenReview},
        review_view::ReviewView,
    },
    config::{ApprovalMode, McpApproval, Task, ToolToggle},
    orchestra::{RunId, WorkerKey},
    sanitize::{clean, visible},
    tools::{
        Call, Locality, allow,
        command::Refusal,
        exec::{self, Fallback, SafeCommand},
        issue_draft::IssueDraft,
        memory_note::MemoryNote,
    },
};

/// Ids come from one counter for the whole process, so an `Approvals` that is
/// rebuilt (a chat reopened, a state replaced) never hands out an id an older
/// one gave, and a late answer for the old approval cannot hit the new one.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn next_id() -> u64 {
    // Saturating, not wrapping: reaching u64::MAX takes longer than the
    // process can live, and if it ever happened the id would stop moving
    // rather than roll over to an old one. `fetch_update` always succeeds
    // here (the closure never returns None), so the fallback is unreachable.
    NEXT_ID
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            Some(n.saturating_add(1))
        })
        .unwrap_or(u64::MAX)
}

/// How long a prompt the model opened ignores `y`, `n` and Esc, so a key the
/// user was already typing cannot answer it. It is longer than the usual OS
/// auto-repeat delay (X11 660 ms, KDE 600 ms): the first repeat of a key held
/// from before the prompt, which comes past the hold window, still finds the
/// prompt unarmed. The review of a batch waits as long; see
/// [`ApprovalAsk::arm_delay`].
pub const ASK_ARM_DELAY: Duration = Duration::from_millis(800);

/// The reason given to a request made while another is pending.
pub const ANOTHER_PENDING: &str = "another approval is pending";

/// How many worker asks may wait behind the one shown; one more is refused
/// with [`ANOTHER_PENDING`], so a flood never grows without limit.
pub const MAX_QUEUED: usize = 16;

/// The reason given to a worker ask that finds the queue full.
pub const QUEUE_FULL: &str = "approval queue full";

/// The outcome line of a run action that was declined or withdrawn.
pub const RUN_CANCELLED: &str = "cancelled";

/// The outcome line of a command typed into pane `number`, with the other
/// machine the pane is on, and why it was not run when `y` in `run` mode could
/// not run it.
pub fn run_sent_line(number: usize, on: Option<&Remote>, not_run: Option<&str>) -> String {
    let on = on.map_or(String::new(), |on| format!(" (on {on})"));
    let line = format!("sent to pane {number}{on}; press Enter there to run it");
    match not_run {
        Some(why) => format!("{line} (not run: {why})"),
        None => line,
    }
}

/// Whether `line` is the outcome line of a run action. Such a line is shown
/// but never stored or sent, and it does not hide the block it came from.
pub fn is_run_outcome(line: &str) -> bool {
    line == RUN_CANCELLED
        || (line.starts_with("sent to pane ")
            && (line.ends_with("; press Enter there to run it")
                || line.contains("; press Enter there to run it (not run: ")))
}

/// What the user is asked to allow.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ApprovalAsk {
    /// Type `command` into a pane. The command is already validated.
    Run { command: String },
    /// Read `path` (sanitized for display) and send its text to the engine.
    /// `reach` is where the host found the read leads, and `cloud` whether the
    /// engine is a cloud one; only the approval mode reads them (see
    /// [`answers_itself`]). [`ask_for`] puts [`Reach::Other`]; the host fills
    /// in what it found. The ask an edit opens is always `Other`.
    Read {
        path: String,
        reach: Reach,
        cloud: bool,
    },
    /// A worker's read outside its run's scope: `path`, `reach` and `cloud`
    /// as in `Read`, so the approval mode answers it exactly as the same chat
    /// read (see [`answers_itself`]), and the worker's `label` (see
    /// [`worker_label`]) for its prompt.
    WorkerRead {
        path: String,
        label: String,
        /// The worker that asks: the session the answer is addressed to.
        worker: WorkerKey,
        reach: Reach,
        cloud: bool,
    },
    /// Search the text of the files under `dir` (the root when `.`) for
    /// `pattern`, and send the matching lines to the engine. Both are one
    /// sanitized line. `reach` is [`Reach::Root`] when the host found the
    /// chat's root concrete enough to search on its own, [`Reach::Broad`]
    /// when it is HOME or above; [`ask_for`] puts [`Reach::Other`].
    Search {
        pattern: String,
        dir: String,
        reach: Reach,
    },
    /// Call a tool of a user-declared MCP server.
    External {
        server: String,
        tool: String,
        args: String,
        /// The server's own approval level when the host found it lets this
        /// call run without a `y` (design D30): [`ask_for`] puts `None`; only
        /// the host sets it, from the set it started, never from the model.
        unasked: Option<McpApproval>,
    },
    /// Run `program` with `args` in the sandbox, in `cwd` (relative to the
    /// root, `.` for the root). All three are exactly what will run: the host
    /// refuses a call whose text would not show as it is. Never routed by the
    /// approval mode: every mode asks. `script` is the body of the
    /// `package.json` script a `npm`/`yarn`/`pnpm`/`bun` command will run (the
    /// manager reads it when it runs), as sanitized lines the host fills in;
    /// [`ask_for`] leaves it `None`.
    Exec {
        program: String,
        args: Vec<String>,
        cwd: String,
        script: Option<String>,
        /// The seconds the run may take, as the host will enforce them.
        /// [`ask_for`] puts the default; the host fills in the clamped value.
        timeout_secs: u64,
        /// The engine is a cloud one: its provider sees the output.
        cloud: bool,
        /// What a run of this chat that was cancelled left changed in the
        /// watched git places, as one sanitized line the host fills in.
        earlier: Option<String>,
        /// Which protections this system cannot give the run, as one line the
        /// host fills in; `None` when it gets them all.
        unprotected: Option<String>,
        /// The worker that asks and its label (see [`worker_label`]), as
        /// for [`ApprovalAsk::WorkerRead`]: the host fills it in from the
        /// worker's scope; [`ask_for`] and a chat's call leave it `None`.
        worker: Option<(WorkerKey, String)>,
    },
    /// Run the whole command line `command` with bash, in the sandbox, in
    /// `cwd` (as for [`ApprovalAsk::Exec`]). The text is shown and run byte
    /// for byte. No tool offered to a
    /// model makes it yet.
    Shell {
        command: String,
        cwd: String,
        /// The script lines the command runs, and lazarobox's own notes.
        script: Option<String>,
        timeout_secs: u64,
        cloud: bool,
        earlier: Option<String>,
        unprotected: Option<String>,
        /// What the words of the line say it may do.
        effects: Effects,
        /// It has a letter that may pass for a Latin one.
        non_latin: bool,
        /// Why `run` mode may answer it with no prompt, as the row then says
        /// it; `None` asks in every mode. Only the host sets it.
        unasked: Option<&'static str>,
    },
    /// Show the diff of the repository to the engine: file text leaves the
    /// machine, so a cloud engine asks (`git_status` and `git_log` return
    /// names and subjects only and never ask). `path` is `.` for the whole
    /// tree, as one clean line. Never routed by the approval mode.
    GitDiff { staged: bool, path: String },
    /// Tell the engine what the panes run (`list_panes`): command lines leave
    /// the machine on a cloud engine, so it asks. `text` is exactly what is
    /// sent, already redacted; [`ask_for`] leaves it empty and the host fills
    /// it in. Never routed by the approval mode.
    Panes { text: String },
    /// The model wants the task board (`board_read`). `cloud`: it leaves the
    /// machine, so a board with tasks asks first. The app fills `read`: what
    /// it read and the folder name, frozen, which is what a `y` sends.
    Board {
        cloud: bool,
        read: Option<(String, BoardText)>,
    },
    /// Send the text on the screen of pane number `pane` (`read_pane`), with
    /// `scrollback` earlier lines. The host asks with `review: None`; the app
    /// reads the pane when the ask arrives and keeps the frozen review: what
    /// the user reads is what `y` sends. Asked on every engine and never
    /// routed by the approval mode.
    Screen {
        pane: u32,
        scrollback: Option<u32>,
        review: Option<Arc<ScreenReview>>,
    },
    /// Send GitHub issue or pull request text of `repo` to a cloud engine:
    /// asked before `gh` starts, once per repository and turn. `what` is the
    /// call as one clean line; [`ask_for`] leaves `repo` empty and the host
    /// fills in the sanitized `owner/name`. `ollama_cloud` marks an Ollama
    /// `*-cloud` model, which counts as cloud here. Never routed by the
    /// approval mode.
    GithubRead {
        repo: String,
        what: String,
        ollama_cloud: bool,
    },
    /// Send a comment or open a pull request on GitHub as the user (#543). The host builds it, with
    /// the text as it will be sent; the review view shows all of it. Asked on
    /// every call, engine and mode, and no earlier answer stands for it.
    GithubWrite(Arc<GithubWriteReview>),
    /// Let the user grant the GitHub tools to this chat (`/github`, never a
    /// tool call): `repo` is the sanitized `owner/name` of `origin`. Only the
    /// user's `y` answers; no mode, timer or model output does. `ask_for` and
    /// the host never build it. `folder` is the folder `repo` was read from:
    /// the grant is refused once the chat is not in it any more.
    GithubGrant { repo: String, folder: PathBuf },
    /// Let the user turn the `toggle` family on for this chat (`/write`,
    /// never a tool call): `folder` is the chat folder it was opened in. Only
    /// the user's `y` answers; no mode, timer or model output does. `ask_for`
    /// and the host never build it. The grant is refused once the chat is not
    /// in `folder` any more.
    ToolGrant { toggle: ToolToggle, folder: PathBuf },
    /// Let the chat write in `folder`, the resolved Windows drive folder it is
    /// in (openspec `wsl-drive-access` D8): opened by the app after the user
    /// chose the folder, never by a tool call. Only the user's unmodified `y`
    /// answers it; no mode, timer or model output does.
    DriveGrant { folder: PathBuf },
    /// The model drafted an issue: on `y` the Feedback form opens with it at
    /// the end of the turn, and only the form's Ctrl+S sends it. Asked on every
    /// call, and no mode answers it. Only the user's unmodified `y` accepts.
    IssueDraft(IssueDraft),
    /// The model asks to save a note of the project memory. It is no prompt:
    /// the app answers it on its own, after screening the note and once the
    /// memory thread wrote it (`Answer::Noted`). Only the app reads it.
    MemoryNote(MemoryNote),
    /// Stage `paths` in the index (one clean line, as the user will read it).
    /// `files` is how many files a dry run says would be staged; the host
    /// fills it in, [`ask_for`] leaves it `None`. `worker` is the worker that
    /// asks and its label, as for [`ApprovalAsk::Exec`] (`None` for a chat).
    /// Never routed by the approval mode: every mode asks, and a worker's add
    /// is never answered by anything but the user's own `y` (#986).
    GitAdd {
        paths: String,
        files: Option<usize>,
        /// The fingerprint of the files the host counted, so the run stages
        /// exactly those (`None` before the host has looked).
        listing: Option<u64>,
        worker: Option<(WorkerKey, String)>,
        /// The real folder, when the chat's folder is a link (see
        /// [`ApprovalAsk::in_folder`]).
        folder: Option<String>,
    },
    /// Write `name` and `email` as the repository's own `user.name` and
    /// `user.email`. Both passed `Identity::new` (one clean line each) before
    /// the ask. Never routed by the approval mode: every mode asks.
    GitIdentity {
        name: String,
        email: String,
        /// As for [`ApprovalAsk::GitAdd`].
        folder: Option<String>,
    },
    /// A repository to create in the chat's folder: the folder and the first
    /// branch, made one clean line each by the host.
    GitInit {
        folder: String,
        branch: String,
        /// The folder is under a dotfiles repository at home, which the new
        /// one is apart from.
        dotfiles: bool,
        worker: Option<(WorkerKey, String)>,
    },
    /// Rewrite the author of HEAD. The host builds it after its checks:
    /// `commit` is HEAD's full id (the run refuses if HEAD moved), `subject`
    /// and `from` are one clean line each, `to` the repo identity. Never
    /// routed by the approval mode: every mode asks.
    Reauthor {
        commit: String,
        subject: String,
        from: String,
        to: String,
        /// As for [`ApprovalAsk::GitAdd`].
        folder: Option<String>,
    },
    /// Delete the local branch `branch` (#979): with `git branch -d`, which
    /// git refuses unless it is merged, or, when `unmerged` holds the number
    /// of commits only that branch holds (on no other branch or remote),
    /// with `git branch -D`: a question of its own that says the branch is
    /// NOT merged. The host builds it after its checks: `branch` is the
    /// validated name and `commit` the full id of its tip (the run compares
    /// it; the prompt shows seven characters); `worker` is the worker that
    /// asks and its label, as for [`ApprovalAsk::Exec`] (`None` for a chat).
    /// Never routed by the approval mode: every mode asks, and a held key
    /// never approves.
    GitBranchDelete {
        branch: String,
        commit: String,
        unmerged: Option<usize>,
        worker: Option<(WorkerKey, String)>,
        /// As for [`ApprovalAsk::GitAdd`].
        folder: Option<String>,
    },
    /// Reach `origin` with the user's own credentials (`git_fetch`, later
    /// pull and push, #973). The host builds it after its checks and keeps it
    /// to compare with what runs after `y`. Never routed by the approval
    /// mode: every mode asks, no tile or panel answers it, and a held key
    /// never approves.
    GitRemote(Arc<RemoteAsk>),
    /// Record the index as a commit. The user reads the message, the signing
    /// notice and the whole staged diff in the review view; it is never routed
    /// by the approval mode, so no mode approves it. A worker's (#986) is
    /// headed by the worker's label and lists every staged file; the answer
    /// goes to that worker's session.
    Commit(Arc<CommitReview>),
    /// Write a proposed batch of files. The user reads it in the review view;
    /// it is never routed by the approval mode, so no mode approves it.
    Batch(Arc<BatchReview>),
    /// A worker's staged change is `high` risk and a receipt-driven review
    /// would spend lens workers on it (S7b, D16): the user is asked first.
    /// `y` consents; anything else declines, and the change goes on to the
    /// batch review marked `not reviewed`. Never routed by the approval mode,
    /// and only the user answers it: the orchestrator cannot.
    Consent {
        /// The worker whose change it is: the session the answer goes to.
        worker: WorkerKey,
        /// That worker's label (see [`worker_label`]), one clean line.
        label: String,
        /// Why the change is `high` and which paths it holds, one clean line.
        change: String,
    },
    /// The acceptance judges of a run that writes (J9): asked once per run,
    /// by the chat's own host call, never joined with the lens consent of a
    /// `high` change. `y` lets the judges read each change; anything else
    /// sends the run's changes on `not judged`. `text` is one clean line
    /// naming the level rule and the judge models. Never routed by the
    /// approval mode, and only the user answers it.
    JudgeConsent {
        run: RunId,
        /// The worker whose batch asked: the session the answer goes to.
        worker: WorkerKey,
        text: String,
    },
    /// A `simple` worker's staged batch holds a file over the 400-line limit,
    /// or one outside its brief (W9, D14, decision K2): the user is asked
    /// before the batch is reviewed or proposed. `y` keeps the batch whole;
    /// `n` or Esc splits the work and discards the staged batch. Never routed
    /// by the approval mode, and only the user answers it.
    Limit {
        /// The worker whose batch it is: the session the answer goes to.
        worker: WorkerKey,
        /// That worker's label (see [`worker_label`]), one clean line.
        label: String,
        /// The files over the limit, each with its counted lines.
        over: Vec<LimitFile>,
        /// The staged files the brief does not list, one clean line each.
        outside: Vec<String>,
    },
    /// Lift the run block of this conversation, which read GitHub text: opened
    /// by the user's switch to `run`, never by a tool call. Only the user's
    /// unmodified `y` answers it; no mode, timer or model output does.
    ResumeRun,
    /// Change the chat folder (the user's `/cd`, never a tool call). `from`
    /// is the current folder as one sanitized line, `to` the resolved folder
    /// that becomes the chat's on `y`, and `note` a fact the user must see
    /// (a broad folder). Only `y` answers; every other key cancels. After
    /// `y` the ask stays up with `checking` set while the folder is resolved
    /// once more: only Esc answers then.
    Folder {
        from: String,
        to: PathBuf,
        note: Option<String>,
        checking: bool,
    },
}

/// One file of a limit ask: the counted lines a write adds to it, whether
/// every added line was counted (an unknown language), all one clean line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LimitFile {
    pub path: String,
    pub lines: usize,
    pub every_line: bool,
}

/// Where a read leads, as the host found it on the real path (every link
/// followed) before it asked. A fact for the approval mode, never a verdict:
/// the read itself judges the path again when it runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reach {
    /// Inside the chat's root, and the path guard allows it.
    Root,
    /// Inside the chat's root, but the root is HOME or a folder above it
    /// (`/`): too broad to keep a read anywhere, so `run` never lets it go.
    Broad,
    /// The path guard refuses it (a sensitive, missing or hidden path): the
    /// read returns the refusal and opens nothing.
    Refused,
    /// Anything else: outside the root, or not judged (the ask of an edit, a
    /// search nobody judged).
    Other,
    /// A local read outside the root whose path cannot be shown as it would
    /// be opened ([`UNSHOWABLE`]): no prompt may approve it, so the ask's
    /// `path` is empty. `ask` and `auto` let it run as they always have.
    Unshowable,
}

/// Why a read whose path cannot be shown exactly as it would be opened is
/// refused: the user must never approve a path that differs from the one read.
pub const UNSHOWABLE: &str = "path cannot be shown safely";

impl ApprovalAsk {
    /// The ask of a read of `path` on a cloud engine, judged by nobody yet:
    /// every mode prompts for it.
    pub fn read(path: impl Into<String>) -> Self {
        Self::Read {
            path: path.into(),
            reach: Reach::Other,
            cloud: true,
        }
    }

    /// Adds to a git question the line that names the real folder. A commit
    /// says it among the lines of its review, which the host builds with it.
    pub fn in_folder(&mut self, line: String) {
        match self {
            Self::GitAdd { folder, .. }
            | Self::GitIdentity { folder, .. }
            | Self::Reauthor { folder, .. }
            | Self::GitBranchDelete { folder, .. } => *folder = Some(line),
            Self::GitRemote(remote) => Arc::make_mut(remote).notes.insert(0, line),
            _ => {}
        }
    }

    /// Whether a worker raised the ask (a read outside its scope, a command,
    /// a batch it proposed): only those queue behind a pending approval.
    pub fn is_worker(&self) -> bool {
        match self {
            Self::WorkerRead { .. }
            | Self::Consent { .. }
            | Self::JudgeConsent { .. }
            | Self::Limit { .. } => true,
            Self::Exec { worker, .. }
            | Self::GitBranchDelete { worker, .. }
            | Self::GitAdd { worker, .. }
            | Self::GitInit { worker, .. } => worker.is_some(),
            Self::Batch(review) => review.label().is_some(),
            Self::Commit(commit) => commit.review().label().is_some(),
            Self::GitRemote(remote) => remote.worker.is_some(),
            _ => false,
        }
    }

    /// Whether the ask has its own view or facts the user must see: the
    /// agent overview never answers it. A worker's git write (add, commit,
    /// branch delete) is answered in its chat only (#986), and so is every
    /// remote ask, a chat's own or a worker's: the URL is read in the chat
    /// (#973).
    pub fn needs_full_view(&self) -> bool {
        matches!(
            self,
            Self::GitRemote(_)
                | Self::GitAdd {
                    worker: Some(_),
                    ..
                }
                | Self::GitBranchDelete {
                    worker: Some(_),
                    ..
                }
                | Self::GitInit {
                    worker: Some(_),
                    ..
                }
                | Self::Batch(_)
                | Self::Commit(_)
                | Self::GithubWrite(_)
                | Self::Screen { .. }
                | Self::Folder { .. }
                | Self::GithubGrant { .. }
                | Self::ResumeRun
                | Self::ToolGrant { .. }
                | Self::DriveGrant { .. }
                | Self::Panes { .. }
        )
    }

    /// The worker whose session the ask belongs to, `None` for a chat's own.
    /// The answer, and the withdrawal when the worker ends, are addressed to
    /// that session and no other.
    pub fn worker(&self) -> Option<WorkerKey> {
        match self {
            Self::WorkerRead { worker, .. }
            | Self::Consent { worker, .. }
            | Self::JudgeConsent { worker, .. }
            | Self::Limit { worker, .. } => Some(*worker),
            Self::Exec { worker, .. }
            | Self::GitBranchDelete { worker, .. }
            | Self::GitAdd { worker, .. }
            | Self::GitInit { worker, .. } => worker.as_ref().map(|(key, _)| *key),
            Self::Batch(review) => review.worker(),
            Self::Commit(commit) => commit.review().worker(),
            Self::GitRemote(remote) => remote.worker.as_ref().map(|(key, _)| *key),
            _ => None,
        }
    }

    /// How long after it opens the keys start to answer this ask: the review
    /// of a batch waits longer than any other ask, because the user has to
    /// read it first.
    pub fn arm_delay(&self) -> Duration {
        match self {
            Self::Batch(_) | Self::Commit(_) | Self::GithubWrite(_) | Self::Screen { .. } => {
                review::ARM_DELAY
            }
            _ => ASK_ARM_DELAY,
        }
    }
}

/// Which calls wait for the user's answer before they run (D17).
/// `run_in_pane` always does. `read_file`, `grep` and `edit_file` do on a cloud
/// engine, because the text they return goes to the provider, and run free on a
/// local one. The directory tools never ask. The mode of the chat (ask, auto or run) is
/// not an input: the app applies it to the ask this returns.
///
/// The path of a read ask is shown as it is: the caller passes the target
/// resolved by `tools::paths::display_target`, which exists only when display
/// sanitizing would not change it. The host opens the file from the call.
/// A worker's read is not decided here: outside the run's scope the host asks
/// [`ApprovalAsk::WorkerRead`] where a chat read would ask.
/// The host also asks for a local read that leads outside the chat's root,
/// so that `run` can prompt for it (see [`answers_itself`]).
pub fn ask_for(call: &Call, locality: Locality) -> Option<ApprovalAsk> {
    match call {
        Call::RunInPane { command } => Some(ApprovalAsk::Run {
            command: command.clone(),
        }),
        Call::ReadFile { path, .. } if locality == Locality::Cloud => {
            Some(ApprovalAsk::read(path.clone()))
        }
        // An edit answers whether a text occurs in the file, so on a cloud
        // engine it asks like a read of that file, one no mode answers.
        Call::EditFile { path, .. } if locality == Locality::Cloud => {
            Some(ApprovalAsk::read(path.clone()))
        }
        // Built by the host, from what it judged of the line.
        Call::RunShell { .. } => None,
        // A command always asks, on any engine and in any approval mode.
        Call::RunCommand { .. } => {
            let (program, args, cwd) = call.command()?;
            Some(ApprovalAsk::Exec {
                program: program.to_owned(),
                args: args.into_iter().map(str::to_owned).collect(),
                cwd: cwd.unwrap_or(".").to_owned(),
                script: None,
                timeout_secs: u64::try_from(allow::TIMEOUT_DEFAULT).unwrap_or(120),
                cloud: locality == Locality::Cloud,
                earlier: None,
                unprotected: None,
                worker: None,
            })
        }
        // The diff holds file text, so it goes to a cloud provider only after
        // the user's `y`; on a local engine it runs free.
        Call::GitDiff { staged, path } if locality == Locality::Cloud => {
            let path = flat_said(path.as_deref().unwrap_or("."), SEARCH_SHOWN);
            Some(ApprovalAsk::GitDiff {
                staged: *staged,
                path: if path.is_empty() { ".".into() } else { path },
            })
        }
        // The command lines of the panes go to the provider: the host fills
        // in the exact text.
        Call::ListPanes if locality == Locality::Cloud => Some(ApprovalAsk::Panes {
            text: String::new(),
        }),
        // A screen holds anything the user typed or ran: every engine asks,
        // in every mode. The app reads it when the ask arrives.
        Call::ReadPane { pane, scrollback } => Some(ApprovalAsk::Screen {
            pane: *pane,
            scrollback: *scrollback,
            review: None,
        }),
        // GitHub text goes to the provider: a cloud engine asks.
        Call::Github(gh) if locality == Locality::Cloud => Some(ApprovalAsk::GithubRead {
            repo: String::new(),
            what: format!("{} {}", gh.name(), gh.argument()),
            ollama_cloud: false,
        }),
        // Nothing leaves without the user: every call, every mode, asks.
        Call::IssueDraft(draft) => Some(ApprovalAsk::IssueDraft(draft.clone())),
        // An add changes the index: it always asks, on any engine and mode.
        Call::GitAdd { paths } => Some(ApprovalAsk::GitAdd {
            paths: flat(&joined_paths(paths), GIT_ADD_SHOWN).0,
            files: None,
            worker: None, listing: None, folder: None }),
        // The identity changes the repo's config: it always asks. The host
        // refused a name or email that is not one clean line before this.
        Call::GitIdentitySet { name, email } => Some(ApprovalAsk::GitIdentity {
            name: flat(name, GIT_ADD_SHOWN).0,
            email: flat(email, GIT_ADD_SHOWN).0, folder: None }),
        // A user tool asks, on any engine and in any approval mode: lazarobox
        // cannot know what it does, and a read-only hint is ignored. The one
        // exception is its server's own level, which only the host sets, on
        // the ask it builds (`unasked`, design D30): this ask never has one.
        Call::External {
            server, tool, args, ..
        } => Some(ApprovalAsk::External {
            server: shown_name(server),
            tool: shown_name(tool),
            args: shown_args(args),
            unasked: None,
        }),
        Call::Grep { pattern, dir } if locality == Locality::Cloud => {
            let dir = flat_said(dir.as_deref().unwrap_or("."), SEARCH_SHOWN);
            Some(ApprovalAsk::Search {
                pattern: flat_said(pattern, SEARCH_SHOWN),
                // A blank folder is the root, as no folder is.
                dir: if dir.is_empty() { ".".into() } else { dir },
                reach: Reach::Other,
            })
        }
        // `glob` returns names only and, like the directory tools, never asks.
        // Staging touches no disk and asks nothing: the host builds the batch
        // ask itself when `propose_batch` seals the batch. An orchestration
        // call touches nothing of the user's: it never asks.
        Call::ReadFile { .. }
        | Call::FindDir { .. }
        | Call::ListDir { .. }
        | Call::Glob { .. }
        | Call::Grep { .. }
        | Call::CreateDir { .. }
        | Call::WriteFile { .. }
        | Call::EditFile { .. }
        | Call::ProposeBatch
        | Call::GitStatus
        | Call::ListPanes
        // The host asks the app, which reads the board and asks on its own.
        | Call::BoardRead
        | Call::GitDiff { .. }
        | Call::GitLog { .. }
        // The host reads the index and builds the commit review itself; it
        // reads HEAD and builds the re-author ask the same way.
        | Call::GitCommit { .. }
        // The host reads the folder and builds the question itself.
        | Call::GitInit
        | Call::GitCommitReauthor
        // The host reads the branch and builds the delete ask itself.
        | Call::GitBranchDelete { .. }
        // The host reads origin and builds the remote ask itself (#973).
        | Call::GitFetch
        | Call::GitPull
        | Call::GitPush
        | Call::Github(_)
        // The host reads origin and builds the review itself (#543).
        | Call::GithubWrite(_)
        // The app saves it on its own: no prompt, only the screening.
        | Call::MemoryNote(_)
        // It records the worker's question on the run: nothing to approve.
        | Call::NeedsSpecification { .. }
        | Call::Orchestra(_) => None,
    }
}

/// The label of a worker's asks: `<kind> <engine>><model>`, the engine and
/// the model each one sanitized line, cut like a server name.
pub fn worker_label(kind: Task, engine: &str, model: &str) -> String {
    format!("{} {}>{}", kind.id(), shown_name(engine), shown_name(model))
}

/// The most characters of the paths of an add that its prompt shows. The host
/// refuses an add whose paths are longer, so the prompt never hides one.
pub const GIT_ADD_SHOWN: usize = 400;
// An identity ask shows its name and email whole: the shown cap is never
// shorter than the identity cap.
const _: () = assert!(crate::core::ai::tools::git::MAX_IDENTITY_BYTES <= GIT_ADD_SHOWN);

/// The paths of an add as the prompt writes them: a path with whitespace is
/// quoted, so two paths never read as one.
fn joined_paths(paths: &[String]) -> String {
    let word = |p: &String| {
        if p.contains(char::is_whitespace) {
            format!("'{p}'")
        } else {
            p.clone()
        }
    };
    paths.iter().map(word).collect::<Vec<_>>().join(" ")
}

/// The paths of an add as the prompt will show them, or `None` when the line
/// would be cut or changed: the host refuses such an add before it asks,
/// because `y` must approve exactly the paths that are staged.
pub fn add_line(paths: &[String]) -> Option<String> {
    if paths.iter().any(|p| p.contains('\'')) {
        return None;
    }
    let joined = joined_paths(paths);
    let (line, cut) = flat(&joined, GIT_ADD_SHOWN);
    (cut == 0 && line == joined && !line.is_empty()).then_some(line)
}

/// The most characters of a search ask's pattern or folder that are shown.
const SEARCH_SHOWN: usize = 512;

/// The most characters of a user tool's argument values an ask shows, shared
/// fairly between the keys.
pub const EXTERNAL_ARGS_SHOWN: usize = 1024;

/// The fewest characters of one value an ask shows, however many keys.
const MIN_VALUE_SHOWN: usize = 16;

/// The longest server, tool or key name an ask shows, in characters.
const SHOWN_NAME: usize = 64;

/// One sanitized line: every run of whitespace is one space. Cut at `cap`
/// characters, with an ellipsis. Returns the text and how many characters
/// were left out.
///
/// What is shown goes through [`visible`], so nothing is taken out, and runs
/// of spaces become one, so it can differ from the exact bytes sent on `y`.
pub(crate) fn flat(text: &str, cap: usize) -> (String, usize) {
    let line = visible(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let total = line.chars().count();
    if total <= cap {
        return (line, 0);
    }
    let mut cut: String = line.chars().take(cap).collect();
    cut.push('\u{2026}');
    (cut, total - cap)
}

/// [`flat`], a cut one followed by how many characters are hidden.
fn flat_said(text: &str, cap: usize) -> String {
    let (mut shown, hidden) = flat(text, cap);
    if hidden > 0 {
        shown.push_str(&format!(" ({hidden} chars hidden)"));
    }
    shown
}

/// What a command prompt must say before the user answers: the timeout, that
/// the network is on and a test can read `.env`, where the output goes, which
/// project files the program runs (tier B) and, for an install, that the
/// scripts of the dependencies run too. One line per fact.
pub fn exec_notice(
    program: &str,
    args: &[String],
    timeout_secs: u64,
    cloud: bool,
    earlier: Option<&str>,
) -> String {
    let mut lines = vec![format!(
        "timeout {timeout_secs} s · network is on · a test can read .env and send it out"
    )];
    lines.push(
        if cloud {
            "the output goes to the model and to its cloud provider: .env text or tokens in logs"
        } else {
            "the output goes to the model"
        }
        .to_owned(),
    );
    if let Some(files) = allow::runs_files(program) {
        lines.push(format!("runs project code: {files}"));
    }
    if allow::installs(program, args) {
        if allow::skips_scripts(program, args) {
            lines.push("install scripts are skipped".to_owned());
        } else {
            lines.push(
                "runs the install scripts of the project and, depending on the package \
                 manager, its dependencies"
                    .to_owned(),
            );
            let verb = args.first().map_or("install", String::as_str);
            lines.push(match program {
                "bun" => "`--ignore-scripts` skips them".to_owned(),
                _ => format!(
                    "`--ignore-scripts` right after `{verb}` skips them, where this manager \
                     version accepts it"
                ),
            });
        }
    }
    if let Some(earlier) = earlier {
        lines.push(earlier.to_owned());
    }
    lines.join("\n")
}

pub const SHELL_TARGET: &str = "run a shell command in the sandbox";

/// What the user is told of a command line, whatever it says.
pub fn shell_notice(
    timeout_secs: u64,
    cloud: bool,
    earlier: Option<&str>,
    effects: Effects,
    non_latin: bool,
) -> String {
    let mut lines = vec![
        format!("limit {timeout_secs} s"),
        "it can read the project, .env included, and use the network".to_owned(),
    ];
    let marks = [
        (effects.adds_package, "it may add a package"),
        (effects.deletes, "it may delete files"),
        (effects.publishes, "it may push or publish"),
        (effects.reads_github, "it may read text from GitHub"),
        (non_latin, "it has letters of another alphabet"),
    ];
    lines.extend(
        (marks.iter())
            .filter(|(holds, _)| *holds)
            .map(|(_, line)| (*line).to_owned()),
    );
    if cloud {
        lines.push("the output is sent to the model's provider".to_owned());
    }
    lines.extend(earlier.map(str::to_owned));
    lines.join("\n")
}

/// What a command of `run_command` asks. Its prompt is not held to
/// [`super::approval_rows::MAX_COMMAND_ROWS`]: its scripts are shown whole.
pub const EXEC_TARGET: &str = "run a command in the sandbox";

/// `notice`, with the line about what this run lacks, when it lacks something.
pub fn with_line(mut notice: String, line: Option<&str>) -> String {
    if let Some(line) = line {
        notice.push('\n');
        notice.push_str(line);
    }
    notice
}

/// The most characters of the script lines of one ask, all of them together.
/// The host refuses a run that would show more: none is ever cut.
pub const SCRIPT_SHOWN: usize = 2000;

/// Leads a line of an ask's script block that lazarobox wrote itself. No
/// script name or body can carry it: their control characters are written out.
pub const NOTE_MARK: char = '\u{1}';

/// `name: body` of a `package.json` script, as one line that holds all of
/// both, with what would not show written out.
pub fn script_line(name: &str, body: &str) -> String {
    format!("{}: {}", visible(name), visible(body))
}

/// A name from a server, as one sanitized line, cut with an ellipsis.
pub(super) fn shown_name(name: &str) -> String {
    flat(name, SHOWN_NAME).0
}

/// The arguments as `key: value` pairs. Every top-level key is listed, and
/// each value has its own cap, so a key cannot be pushed out of view by long
/// values before it (the map sorts keys, and a model chooses their names). A
/// cut says how much is hidden: the characters of the values, out of all of
/// them.
fn shown_args(args: &Value) -> String {
    let pairs: Vec<(String, String)> = match args {
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect(),
        other => vec![(String::new(), other.to_string())],
    };
    let cap = (EXTERNAL_ARGS_SHOWN / pairs.len().max(1)).max(MIN_VALUE_SHOWN);
    let (mut hidden, mut total) = (0, 0);
    let mut parts = Vec::with_capacity(pairs.len());
    for (key, value) in &pairs {
        let (shown, cut) = flat(value, cap);
        hidden += cut;
        total += shown.chars().count().saturating_sub(usize::from(cut > 0)) + cut;
        parts.push(format!("{}: {shown}", flat_said(key, SHOWN_NAME)));
    }
    let mut out = parts.join(", ");
    if hidden > 0 {
        out.push_str(&format!(" (truncated: {hidden} of {total} chars hidden)"));
    }
    out
}

/// What the app does with a model's ask (D18, D21).
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Route<'a> {
    /// Open the approval overlay, as in `ask` mode. In `run` mode, `Some`
    /// says why the command is not run directly.
    Prompt(Option<Fallback>),
    /// Check the command, then type it and press Enter (`run` mode only).
    AutoRun(SafeCommand<'a>),
}

/// The most commands one turn may type or run without a prompt.
pub const MAX_AUTO_PER_TURN: u8 = 5;
/// `run_shell` commands that go alone in one turn: a stop for a loop only, so
/// it is counted apart from [`MAX_AUTO_PER_TURN`].
pub const MAX_SHELL_PER_TURN: u8 = 100;
/// Why the next one asks.
pub const SHELL_LIMIT_WHY: &str = "100 commands ran without asking in this turn; this one asks";

/// The consecutive grammar or policy fallbacks after which `run` pauses for
/// the rest of the turn.
pub const MAX_RUN_FALLBACKS: u8 = 3;

/// Why a `run` prompt names no offending token.
pub const NO_CWD: &str = "the pane's directory cannot be read on this system";
/// Why a path check refuses a command: the one refusal that counts toward the pause.
pub const NOT_ALLOWED: &str = "a path in the command is not allowed to run directly";
/// Why a command that leaves the chat's folder asks: a path it acts on, or
/// the pane's directory, is elsewhere. Asking is no fault of the model.
pub const OUTSIDE_ROOT: &str = "the command reaches outside the chat's folder";
/// Why every command of a cloud chat asks when its folder is HOME or `/`.
pub const BROAD_ROOT: &str = "the chat's folder is your home or /";
/// Why a git command asks: the repository's own config may make git run a
/// program (`core.fsmonitor`, `include.path`, `diff.external`, ...), or it
/// could not be read. Asking is no fault of the model.
pub const GIT_CONFIG_RISK: &str = "the git config here may run a program";
pub const PAUSED: &str = "auto-run paused for this turn";
pub const NON_UTF8: &str = "the pane's locale is not UTF-8";
/// Why a command that the grammar accepts still takes the prompt: the pane
/// or the turn is not free. None of them is the model's doing.
pub const RUNNING: &str = "a command is still running in the pane";
pub const HALF_TYPED: &str = "the pane has a half-typed line";
/// Why `y` in `run` mode types a command instead of running it: one Enter
/// cannot end a multi-line paste, and its output has no single echo row.
pub const MULTI_LINE: &str = "a multi-line command is typed, not run";
/// Why a run was not written: the pane is on a machine the question did not
/// name, so it is asked again.
pub const TURNED_REMOTE: &str = "the pane turned remote before the command could run";
/// Why a run was not written: a program owns the terminal.
pub const BUSY: &str = "the pane is running a program";
/// The reasons that are the state of the pane, true only while it lasts.
const PANE_STATE: [&str; 4] = [BUSY, RUNNING, HALF_TYPED, NO_CWD];

/// What is left of the stored reason `why` without the state the pane had.
pub fn without_pane_state(why: &str) -> Option<String> {
    let kept: Vec<&str> = (why.split("; "))
        .filter(|part| !PANE_STATE.contains(part))
        .collect();
    (!kept.is_empty()).then(|| kept.join("; "))
}

pub const FULL_SCREEN: &str = "the pane runs a full-screen app";
/// Why `y` does nothing on a command of the user's while its pane is hidden.
pub const YOURS: &str = "a command you opened is typed, not run";
pub const FOCUSED: &str = "the pane has the focus";
pub const HIDDEN: &str = "the chat's tab is not shown";
pub const TOO_MANY: &str = "too many commands this turn";
/// Why every `run_in_pane` command of a conversation that read GitHub text
/// takes the prompt and is only typed, never run.
pub const GITHUB_READ: &str = "auto-run is off: this conversation read GitHub text";
/// The system line shown when a conversation starts to be blocked (its first
/// GitHub read) and when a blocked one is resumed. ASCII: it must read on a
/// Linux console.
pub const GITHUB_BLOCK_LINE: &str =
    "auto-run is off here: GitHub text was read; commands are only typed";
/// The line shown when a conversation with rows of a role this build does not
/// know is resumed: a newer build may have written GitHub text there, so it
/// is blocked, but nothing says GitHub was read. ASCII.
pub const NEWER_BLOCK_LINE: &str =
    "auto-run is off here: messages from a newer version; commands are only typed";
/// The line under the block notice that names the key.
pub const RESUME_HINT_LINE: &str =
    "to resume auto-run: Ctrl+Space a; again while it asks goes to ask mode";
/// The system line of a lifted block. ASCII, 80 columns.
pub const RESUMED_LINE: &str =
    "auto-run resumed after a GitHub read; calls to your MCP servers still ask";
/// The system line of a declined resume confirm.
pub const RESUME_DECLINED_LINE: &str = "auto-run stays off here";
/// Why the switch to `run` opened no confirm: something else is going on.
pub const RESUME_LATER: &str =
    "To resume auto-run: press Ctrl+Space a once no reply, prompt or view is open";
/// Why a model's call cannot open the resume confirm.
pub const RESUME_DENIED: &str = "only the user can resume auto-run";
/// The keys of the resume confirm. ASCII: it must read on a Linux console.
pub const RESUME_KEYS: &str = "y resume | n or Esc keep blocked";
/// What the resume confirm warns of. ASCII.
pub const RESUME_NOTE: &str = "it may hold instructions written by others\nif you resume: read-only commands run alone, reads in the\nchat folder do not ask, y runs other commands, and\nauto-apply (edits applied without review) can be turned on\nagain; your MCP servers still ask; it lasts for this\nconversation while the chat stays in run mode";
/// The line of the approval toggle to `run` in a blocked conversation.
pub const RUN_BLOCKED_LINE: &str =
    "approval: run (blocked: GitHub text was read; commands are only typed)";
/// Why a read of the user's files asks on a cloud engine once the
/// conversation read GitHub text.
pub const GITHUB_READ_ASK: &str = "this conversation read GitHub: reads of your files need your y";
/// Why a call to a user's MCP server asks at any approval level once the
/// conversation read GitHub text (design D32).
const GITHUB_TOOL_ASK: &str = "this conversation read GitHub: calls to your servers need your y";
/// The same three texts for a conversation blocked by rows of a newer
/// version: nothing says GitHub was read, so none may say it.
const NEWER_READ: &str = "auto-run is off: messages from a newer version";
const NEWER_TOOL_ASK: &str = "messages from a newer version: calls to your servers need your y";
const NEWER_READ_ASK: &str = "messages from a newer version: reads of your files need your y";
const NEWER_RUN_LINE: &str =
    "approval: run (blocked: messages from a newer version; commands are only typed)";

impl BlockWhy {
    /// Why every `run_in_pane` command of the conversation is only typed.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Marker => GITHUB_READ,
            Self::NewerRows => NEWER_READ,
        }
    }

    /// Why a cloud read of the user's files asks, whatever the mode.
    pub fn read_ask(self) -> &'static str {
        match self {
            Self::Marker => GITHUB_READ_ASK,
            Self::NewerRows => NEWER_READ_ASK,
        }
    }

    /// Why a call to a user's server asks whatever its server's level.
    pub fn tool_ask(self) -> &'static str {
        match self {
            Self::Marker => GITHUB_TOOL_ASK,
            Self::NewerRows => NEWER_TOOL_ASK,
        }
    }

    /// The line of the approval toggle to `run`.
    pub fn run_line(self) -> &'static str {
        match self {
            Self::Marker => RUN_BLOCKED_LINE,
            Self::NewerRows => NEWER_RUN_LINE,
        }
    }
}

/// Whether a fallback is the model's doing: the reasons of the pane and of
/// the pause itself never count toward the pause.
pub fn counts_toward_pause(fallback: &Fallback) -> bool {
    !matches!(
        fallback.why,
        NO_CWD
            | PAUSED
            | NON_UTF8
            | RUNNING
            | HALF_TYPED
            | FOCUSED
            | HIDDEN
            | TOO_MANY
            | GIT_CONFIG_RISK
            | GITHUB_READ
            | NEWER_READ
    )
}

/// The longest token the reason line names.
const MAX_TOKEN_CHARS: usize = 24;

/// Whether a character is drawn as `?`: everything but printable ASCII and
/// the Latin letters the grammar accepts. This covers controls, format and
/// invisible characters, combining marks and other scripts.
fn hidden(c: char) -> bool {
    !(c.is_ascii_graphic()
        || c == ' '
        || ('\u{c0}'..='\u{24f}').contains(&c) && c != '\u{d7}' && c != '\u{f7}')
}

/// The one line the prompt shows for a fallback: the reason and, when it
/// has a span inside `command`, the token it names in backticks. Control
/// characters are drawn as `?` and a long token is cut.
pub fn reason_line(fallback: &Fallback, command: &str) -> String {
    let token = command
        .get(fallback.at.clone())
        .filter(|t| !t.trim().is_empty());
    let Some(token) = token else {
        return fallback.why.to_owned();
    };
    let cut = |text: &str| {
        let mut shown: String = (text.chars().take(MAX_TOKEN_CHARS))
            .map(|c| if hidden(c) { '?' } else { c })
            .collect();
        if text.chars().nth(MAX_TOKEN_CHARS).is_some() {
            shown.push('…');
        }
        shown
    };
    if fallback.why == exec::NOT_SAFE {
        // A program with listed rows is not blocked as a whole: only this command is.
        if exec::has_rows(token) {
            return format!("`{}` is not a listed {} command", cut(command), cut(token));
        }
        return format!("`{}` is not on the run list", cut(token));
    }
    let shown = cut(token);
    format!("{}: `{shown}`", fallback.why)
}

/// Whether the locale of a shell names UTF-8: `LC_ALL`, else `LC_CTYPE`, else
/// `LANG`, the first one that is set and not empty. Unset is not UTF-8. This
/// is lazarobox's own environment, which the shells inherit: an rc file that
/// changes the locale or sets readline's `convert-meta` is not seen (residual).
pub fn names_utf8(lc_all: Option<&str>, lc_ctype: Option<&str>, lang: Option<&str>) -> bool {
    [lc_all, lc_ctype, lang]
        .into_iter()
        .flatten()
        .find(|value| !value.is_empty())
        .is_some_and(|value| {
            let value = value.to_ascii_lowercase();
            value.contains("utf-8") || value.contains("utf8")
        })
}

/// What the app knows when a call arrives, beyond the call itself.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AutoCtx {
    /// Commands already typed or run without a prompt in this turn.
    pub typed_this_turn: u8,
    /// An earlier command `y` typed (not run) in the target pane is still unsent.
    pub line_pending: bool,
    /// The target pane has the focus: the user may be typing in it.
    pub target_focused: bool,
    /// The chat's tab is the shown one: the user can see the typing.
    pub tab_shown: bool,
    /// A run is in flight in the target pane.
    pub executing: bool,
    /// The shell's real directory can be read (never on macOS).
    pub cwd_known: bool,
    /// Too many fallbacks this turn: `run` prompts until the next one.
    pub paused: bool,
    /// The user has typed into the target pane since its last Enter or
    /// Ctrl+C: the line may hold text the run would join.
    pub dirty: bool,
    /// The pane's locale names UTF-8, so bytes >= 0x80 mean what they say.
    pub utf8: bool,
    /// The conversation is blocked and why: no command of it is run.
    pub github_read: Option<BlockWhy>,
    /// The turn runs on a local engine: only the base tier runs alone.
    pub local: bool,
}

/// `AutoRun` only in `run` mode for a command the grammar accepts, with fewer than
/// [`MAX_AUTO_PER_TURN`] typed or run this turn, no pending line or run in the
/// target, the target not focused or dirty, its directory known, the tab
/// shown, the run not paused and the locale UTF-8 for a non-ASCII command.
/// Every other case, a read, an external call or a command the user started,
/// prompts. `auto` and `ask` never produce `AutoRun`: their commands run on
/// the user's `y` (see [`may_run_on_y`]).
pub fn route<'a>(
    ask: &'a ApprovalAsk,
    origin: Origin,
    mode: ApprovalMode,
    ctx: AutoCtx,
) -> Route<'a> {
    match (ask, origin, mode) {
        (ApprovalAsk::Run { command }, Origin::Tool, ApprovalMode::Run) => route_run(command, ctx),
        _ => Route::Prompt(None),
    }
}

/// Why the target or the turn is not free for a command to go without a
/// prompt: a limit, a run in flight, the user's line or the user's eyes.
fn busy(ctx: AutoCtx) -> Option<&'static str> {
    Some(if ctx.typed_this_turn >= MAX_AUTO_PER_TURN {
        TOO_MANY
    } else if ctx.executing {
        RUNNING
    } else if ctx.line_pending || ctx.dirty {
        HALF_TYPED
    } else if ctx.target_focused {
        FOCUSED
    } else if !ctx.tab_shown {
        HIDDEN
    } else {
        return None;
    })
}

/// The `run` half of [`route`]: the reasons of the pane and the pause first,
/// then the grammar, then the limits.
fn route_run(command: &str, ctx: AutoCtx) -> Route<'_> {
    let because = |why| Route::Prompt(Some(Fallback { at: 0..0, why }));
    if let Some(why) = ctx.github_read {
        return because(why.reason());
    }
    if !ctx.cwd_known {
        return because(NO_CWD);
    }
    if ctx.paused {
        return because(PAUSED);
    }
    match exec::parse_for(command, ctx.local) {
        // A non-UTF-8 locale or readline's `convert-meta` could read the
        // bytes as something else than what was checked.
        Ok(safe) if !ctx.utf8 && !safe.as_str().is_ascii() => because(NON_UTF8),
        Ok(safe) => busy(ctx).map_or(Route::AutoRun(safe), because),
        Err(fallback) => Route::Prompt(Some(fallback)),
    }
}

/// What may restrict `y` on a model's command. A default constant for now:
/// no file, model, tool result or environment variable sets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunPolicy {
    /// `y` may run the command; `false` types it instead.
    pub y_runs: bool,
}

impl Default for RunPolicy {
    fn default() -> Self {
        Self { y_runs: true }
    }
}

/// Why `y` only types when the policy says no.
pub const POLICY_TYPED: &str = "commands are not run in this chat (policy)";
/// Why `y` only types a command of a worker's ask.
pub const WORKER_TYPED: &str = "a worker's command is not run from the chat";

/// Whether `y` may run a model's command (D11). `Err` carries the reason the
/// command is only typed: a blocked conversation, a worker's ask or a policy
/// that forbids runs, in that order. The one place that decides it.
pub fn may_run_on_y(
    ask: &ApprovalAsk,
    blocked: Option<BlockWhy>,
    policy: RunPolicy,
) -> Result<(), &'static str> {
    if let Some(why) = blocked {
        return Err(why.reason());
    }
    if matches!(
        ask,
        ApprovalAsk::WorkerRead { .. }
            | ApprovalAsk::Exec {
                worker: Some(_),
                ..
            }
    ) {
        return Err(WORKER_TYPED);
    }
    if !policy.y_runs {
        return Err(POLICY_TYPED);
    }
    Ok(())
}

/// How a chat in `mode` answers a model's read or search ask itself, with
/// no prompt; `None` opens the prompt. A read or a search let go gets
/// [`Decision::Unprompted`], which the host never takes for the user's `y`.
///
/// In every mode: a cloud read that the path guard refuses (the read then
/// returns the refusal and no prompt opens). In `run`: a search of a concrete
/// root (its walk never leaves the root), and a cloud read that stays in such
/// a root. A read or a search under a root that
/// is HOME or `/` ([`Reach::Broad`]) prompts, and so does a read that leads
/// outside the root, on every engine; one whose path cannot be shown is
/// denied, as no prompt may approve it. In `ask` and `auto`: a local
/// read outside the root, which runs free there as it always has; every
/// other ask prompts. A worker's read outside its run's scope is answered
/// exactly as the same chat read. A command, a batch and the ask of an edit
/// are never answered here, and no mode answers a user tool: the one exception
/// is the server's own approval level (`McpApproval`, owner decision C13),
/// which the host carried in the ask as `unasked`. That level answers in every
/// mode, never for a worker, and never in a conversation that read GitHub text
/// (`blocked`). A call that carries restored personal data (`restored` is not
/// empty) is never answered here.
pub fn answers_itself(
    ask: &ApprovalAsk,
    mode: ApprovalMode,
    blocked: bool,
    restored: &[String],
) -> Option<Decision> {
    // Restored personal data on its way to a network tool: the user decides,
    // in every mode and at every server level.
    if !restored.is_empty() {
        return None;
    }
    // A user tool is answered by its server's level alone, in every mode: the
    // host set `unasked` from its own start. A blocked conversation asks.
    if let ApprovalAsk::External { unasked, .. } = ask {
        return (unasked.is_some() && !blocked).then_some(Decision::Unprompted);
    }
    // A conversation that read GitHub text asks for every cloud read and
    // search, in every mode. The guard's own refusal and a path that cannot be
    // shown keep their answers: neither opens anything.
    if blocked_read_reason(ask, blocked.then_some(BlockWhy::Marker)).is_some()
        && !matches!(
            ask,
            ApprovalAsk::Read {
                reach: Reach::Refused | Reach::Unshowable,
                ..
            } | ApprovalAsk::WorkerRead {
                reach: Reach::Refused | Reach::Unshowable,
                ..
            }
        )
    {
        return None;
    }
    let (ApprovalAsk::Read { reach, cloud, .. } | ApprovalAsk::WorkerRead { reach, cloud, .. }) =
        ask
    else {
        let search = matches!(
            ask,
            ApprovalAsk::Search {
                reach: Reach::Root,
                ..
            }
        );
        return (search && mode == ApprovalMode::Run).then_some(Decision::Unprompted);
    };
    match (mode, reach, cloud) {
        // A cloud read the path guard refuses (a secret such as `.env`, any
        // spelling of it, or a path that does not exist) is answered in every
        // mode: the read returns the refusal and opens nothing, so a prompt
        // would offer the user a `y` that cannot work.
        (_, Reach::Refused, true) => Some(Decision::Unprompted),
        (ApprovalMode::Run, Reach::Root, true) => Some(Decision::Unprompted),
        (ApprovalMode::Run, Reach::Unshowable, _) => Some(Decision::Denied(UNSHOWABLE)),
        (ApprovalMode::Run, _, _) => None,
        // The local engine asks only for a read outside the root.
        (ApprovalMode::Ask, Reach::Other | Reach::Unshowable, false) => Some(Decision::Unprompted),
        (ApprovalMode::Ask, _, _) => None,
    }
}

/// Why a cloud read or search of a conversation that read GitHub text asks
/// for `y`, whatever the mode. `None` for a local read, any other ask, and a
/// conversation that is not blocked.
pub fn blocked_read_reason(ask: &ApprovalAsk, blocked: Option<BlockWhy>) -> Option<&'static str> {
    // A user tool that its server's level would have let run unasked: the
    // reason the level did not apply (design D32).
    if let ApprovalAsk::External {
        unasked: Some(_), ..
    } = ask
    {
        return blocked.map(BlockWhy::tool_ask);
    }
    let reads = matches!(
        ask,
        ApprovalAsk::Read { cloud: true, .. }
            | ApprovalAsk::WorkerRead { cloud: true, .. }
            | ApprovalAsk::Search { .. }
    );
    blocked.filter(|_| reads).map(BlockWhy::read_ask)
}

/// Where the request came from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Origin {
    /// The user asked to run the last shell block of an answer.
    Block,
    /// A tool call of the engine.
    Tool,
}

/// A pending approval.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Approval {
    id: u64,
    ask: ApprovalAsk,
    origin: Origin,
    /// The tool call this approval answers: its turn and call id. `None` for
    /// an action the user started.
    call: Option<(u64, CallId)>,
    /// Why a command was not run directly, as the prompt will say it.
    why: Option<String>,
}

impl Approval {
    /// Unique and increasing within one chat: a late answer or withdrawal
    /// for an earlier approval names the wrong id and is ignored.
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn ask(&self) -> &ApprovalAsk {
        &self.ask
    }

    pub fn origin(&self) -> Origin {
        self.origin
    }

    /// The turn and call of the tool call that waits for this approval.
    pub fn call(&self) -> Option<(u64, CallId)> {
        self.call
    }

    /// Why a `run` command was not run directly, if it was meant to be.
    pub fn why(&self) -> Option<&str> {
        self.why.as_deref()
    }

    /// Whether the ask must be read in the chat: of a kind that
    /// [`ApprovalAsk::needs_full_view`].
    pub fn full_view(&self) -> bool {
        self.ask.needs_full_view()
    }
}

/// What the user answered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    Approve,
    Decline,
}

/// The phase of the key event that carried a reply.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Press {
    Press,
    Repeat,
    Release,
}

/// What the pane draws for a pending approval: all text is already
/// sanitized and is exactly what will be done.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ApprovalPrompt {
    /// Where it goes: `run in pane 2 (~/dev)`.
    pub target: String,
    /// The exact action, as it will be done: the command to type,
    /// `read <path>`, or `<server> <tool> <arguments>`.
    pub command: String,
    /// Whether the command may take as many rows as the pane holds, instead
    /// of [`MAX_COMMAND_ROWS`](super::approval_rows::MAX_COMMAND_ROWS): the
    /// scripts of a `run_command` are approved whole.
    pub whole_command: bool,
    /// The keys line.
    pub keys: &'static str,
    /// Whether the keys answer yet. A prompt the model opened ignores them for
    /// a moment, so a key typed before it appeared cannot answer it; the keys
    /// line shows `…` meanwhile.
    pub armed: bool,
    /// Why a `run` command was not run directly, as one line.
    pub why: Option<String>,
    /// Facts the user must see before answering, one per line. Unlike `why`
    /// this is not advice: the prompt is answerable only while all of it is
    /// on screen.
    pub notice: Option<String>,
}

/// The keys of a model's run prompt, where `y` runs the command.
pub const RUN_KEYS: &str = "y run it · n cancel · p next pane";
/// The keys of a run prompt where `y` only types the command.
pub const TYPE_KEYS: &str = "y type it (no Enter) · n cancel · p next pane";
/// The keys of a run prompt that can do neither in a pane out of sight.
pub const HELD_KEYS: &str = "n cancel · p next pane";
/// The same with no other pane to pick.
pub const HELD_ALONE_KEYS: &str = "n cancel";
/// The keys of a run prompt that offers a new shell pane (#1131).
pub const NEW_SHELL_KEYS: &str = "y open it and run · n cancel · p next pane";
/// The same when the command can only be typed there.
pub const NEW_SHELL_TYPE_KEYS: &str = "y open it and type (no Enter) · n cancel · p next pane";
/// Both with no pane that could take the command.
pub const NEW_SHELL_ALONE_KEYS: &str = "y open it and run · n cancel";
pub const NEW_SHELL_TYPE_ALONE_KEYS: &str = "y open it and type (no Enter) · n cancel";
/// The keys of a read prompt.
pub const READ_KEYS: &str = "y read it · n deny";
/// The keys of the prompt that sends what the panes run.
pub const PANES_KEYS: &str = "y send it · n deny";
/// The keys of a drafted issue: `y` opens a form, it sends nothing.
pub const ISSUE_DRAFT_KEYS: &str = "y open the form · n deny";
/// The keys of a search prompt.
pub const SEARCH_KEYS: &str = "y search · n deny";
/// The keys of the folder prompt: nothing but `y` changes it.
pub const FOLDER_KEYS: &str = "y change folder · any other key cancels";
/// The keys of the folder prompt while the folder is checked after `y`.
pub const FOLDER_CHECKING_KEYS: &str = "Esc cancels";
/// The keys of the consent prompt of a receipt-driven review.
pub const CONSENT_KEYS: &str = "y review it · n skip the review";
/// The keys of the judge consent of a run.
pub const JUDGE_KEYS: &str = "y judge the changes · n skip the judges, Esc too";
/// The keys of the limit ask of a `simple` worker (decision K2).
pub const LIMIT_KEYS: &str = "y keep · n or Esc split";
/// The keys of that ask when it lists only files outside the brief: there is
/// nothing to split (decision K2).
pub const OUTSIDE_KEYS: &str = "y keep · n or Esc decline";
/// The keys of the `/github` dialog. ASCII: it must read on a Linux console.
pub const GITHUB_GRANT_KEYS: &str = "y allow | n or Esc decline";
/// What the `/github` dialog adds under the repository. ASCII.
pub const GITHUB_GRANT_NOTE: &str = "the model may read this repo's issues and PRs, for this chat only\nwith Write on it may ask to comment or open a PR: you read and approve each\na cloud engine still asks before each turn's first read\nafter the first read, commands are typed until you resume auto-run";
/// The system line of a grant: tools on from the next message, a cloud engine
/// still asks, commands are typed after the first read. ASCII, 80 columns.
pub const GITHUB_GRANTED_LINE: &str =
    "GitHub tools on from next message; cloud still asks; commands typed after a read";
/// The system line of a declined dialog.
pub const GITHUB_DECLINED_LINE: &str = "GitHub tools stay off";
/// Why a model's call cannot open the `/github` dialog.
pub const GITHUB_GRANT_DENIED: &str = "only the user can grant the GitHub tools";

/// The keys of the `/write` dialog.
pub const TOOL_GRANT_KEYS: &str = "y allow | n or Esc decline";
/// What the `/write` dialog adds under the folder. ASCII.
pub const WRITE_GRANT_NOTE: &str = "the model may propose file changes in this folder, this chat only\nyou still review each batch before it is written\nthe saved Write toggle stays as it is";
/// The system line of a `/write` grant. ASCII, 80 columns.
pub const WRITE_GRANTED_LINE: &str =
    "Write on for this chat from the next message; batches are still reviewed";
/// The system line of a declined `/write` dialog.
pub const WRITE_DECLINED_LINE: &str = "Write stays off";
/// Why a model's call cannot open the `/write` dialog.
pub const TOOL_GRANT_DENIED: &str = "only the user can turn Write on for a chat";

/// What the `/exec` dialog adds under the folder. ASCII.
pub const EXEC_GRANT_NOTE: &str = "the model may propose commands in this folder, this chat only\nevery command still asks, in every approval mode\nthe saved Exec toggle stays as it is";
/// The system line of an `/exec` grant. ASCII, 80 columns.
pub const EXEC_GRANTED_LINE: &str =
    "Exec on for this chat from the next message; every command still asks";
/// The system line of a declined `/exec` dialog.
pub const EXEC_DECLINED_LINE: &str = "Exec stays off";
/// Why a model's call cannot open the `/exec` dialog.
pub const EXEC_GRANT_DENIED: &str = "only the user can turn Exec on for a chat";

/// The prompt of the `/write` or `/exec` dialog for the chat folder `folder`.
pub fn tool_grant_prompt(toggle: ToolToggle, folder: &Path, armed: bool) -> ApprovalPrompt {
    let (name, note) = match toggle {
        ToolToggle::Write => ("Write", WRITE_GRANT_NOTE),
        ToolToggle::Exec => ("Exec", EXEC_GRANT_NOTE),
        other => (other.key(), WRITE_GRANT_NOTE),
    };
    ApprovalPrompt {
        whole_command: false,
        target: format!("Turn {name} on for this chat?"),
        command: visible(&folder.to_string_lossy()),
        keys: TOOL_GRANT_KEYS,
        armed,
        why: None,
        notice: Some(note.to_owned()),
    }
}

/// The keys of the drive grant prompt. ASCII: it must read on a Linux console.
pub const DRIVE_GRANT_KEYS: &str = "y allow | n or Esc decline";
/// What the drive grant prompt adds under the folder. ASCII.
pub const DRIVE_GRANT_NOTE: &str = "the model may write files, run commands and use git in this folder until you quit\nyou still review each change and command as in your home";
/// Why a model's call cannot open the drive grant prompt.
pub const DRIVE_GRANT_DENIED: &str =
    "only the user can let the chat write, run commands and use git on a Windows drive";

/// The prompt that asks whether the chat may write, run commands and use git
/// in the Windows drive folder `folder` (openspec `wsl-drive-access` D8).
pub fn drive_grant_prompt(folder: &Path, armed: bool) -> ApprovalPrompt {
    let shown = visible(&folder.to_string_lossy());
    ApprovalPrompt {
        whole_command: false,
        target: format!("Allow writes, commands and git in {shown}? (y/n)"),
        command: shown,
        keys: DRIVE_GRANT_KEYS,
        armed,
        why: None,
        notice: Some(DRIVE_GRANT_NOTE.to_owned()),
    }
}

/// The system line of a granted drive folder.
pub fn drive_granted_line(folder: &Path) -> String {
    format!(
        "writes allowed in {} until you quit",
        clean(&folder.to_string_lossy())
    )
}

/// The system line of a declined drive grant: how to be asked again.
pub fn drive_declined_line(folder: &Path) -> String {
    let shown = clean(&folder.to_string_lossy());
    format!("the chat stays read-only in {shown}; /cd {shown} asks again")
}

/// The prompt of the `/github` dialog for the sanitized `repo`.
pub fn grant_prompt(repo: &str, armed: bool) -> ApprovalPrompt {
    ApprovalPrompt {
        whole_command: false,
        target: "Let this chat read GitHub?".to_owned(),
        command: clean(repo),
        keys: GITHUB_GRANT_KEYS,
        armed,
        why: None,
        notice: Some(GITHUB_GRANT_NOTE.to_owned()),
    }
}

/// What the resume confirm shows.
pub fn resume_prompt(armed: bool) -> ApprovalPrompt {
    ApprovalPrompt {
        whole_command: false,
        target: "Resume auto-run in this conversation?".to_owned(),
        command: "GitHub text was read here".to_owned(),
        keys: RESUME_KEYS,
        armed,
        why: None,
        notice: Some(RESUME_NOTE.to_owned()),
    }
}

/// The keys of a user tool prompt: no `p`, it has no target pane.
pub const EXTERNAL_KEYS: &str = "y call it · n deny";
/// The keys of a `run_shell` prompt.
pub const SHELL_KEYS: &str = "y run it · n deny";

/// The pending approval of a chat, if any, and the worker asks queued behind
/// it (first in, first shown).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Approvals {
    pending: Option<Approval>,
    /// Worker asks that arrived while another was shown, oldest first.
    queue: VecDeque<Approval>,
    /// A queued ask just became the pending one and the app has not armed it.
    promoted: bool,
    /// The review view of a pending [`ApprovalAsk::Batch`]. It goes with the
    /// approval, however that ends.
    review: Option<ReviewView>,
}

impl Approvals {
    /// The approval waiting for an answer.
    pub fn pending(&self) -> Option<&Approval> {
        self.pending.as_ref()
    }

    /// The worker asks waiting behind the pending one, oldest first.
    pub fn queued(&self) -> impl Iterator<Item = &Approval> {
        self.queue.iter()
    }

    /// How many worker asks wait behind the pending one.
    pub fn waiting(&self) -> usize {
        self.queue.len()
    }

    /// Whether the pending approval was a queued one, promoted by an answer
    /// or a withdrawal since the last call. The app then arms it afresh.
    pub fn take_promoted(&mut self) -> bool {
        std::mem::take(&mut self.promoted)
    }

    /// Ask the user and return the id of the new approval. Refused with
    /// [`ANOTHER_PENDING`] when one is pending; the first stays pending. A
    /// worker's ask (see [`ApprovalAsk::is_worker`]) queues instead, up to
    /// [`MAX_QUEUED`].
    pub fn request(&mut self, ask: ApprovalAsk, origin: Origin) -> Result<u64, Refusal> {
        self.open(ask, origin, None, None)
    }

    /// Like [`request`](Self::request) for the tool call `call` of turn
    /// `turn`: the origin is [`Origin::Tool`], and the answer is reported
    /// under that turn and call. `why` says why a `run` command was not run
    /// directly.
    pub fn request_call(
        &mut self,
        ask: ApprovalAsk,
        turn: u64,
        call: CallId,
        why: Option<String>,
    ) -> Result<u64, Refusal> {
        self.open(ask, Origin::Tool, Some((turn, call)), why)
    }

    fn open(
        &mut self,
        ask: ApprovalAsk,
        origin: Origin,
        call: Option<(u64, CallId)>,
        why: Option<String>,
    ) -> Result<u64, Refusal> {
        // Only a tool call (it has a call) queues: a review the user opened
        // is never a worker's ask, whatever its label.
        let worker = call.is_some() && ask.is_worker();
        if self.pending.is_some() {
            if !worker {
                return Err(Refusal::new(ANOTHER_PENDING));
            }
            // The resume confirm takes the shown slot, which would have
            // been the first of these asks.
            let confirm = (self.pending.as_ref())
                .is_some_and(|shown| matches!(shown.ask, ApprovalAsk::ResumeRun));
            if self.queue.len() >= MAX_QUEUED + usize::from(confirm) {
                return Err(Refusal::new(QUEUE_FULL));
            }
        }
        let id = next_id();
        let approval = Approval {
            id,
            ask,
            origin,
            call,
            why,
        };
        if self.pending.is_some() {
            self.queue.push_back(approval);
        } else {
            self.review = None;
            self.pending = Some(approval);
        }
        Ok(id)
    }

    /// Makes room for an ask that was answered and comes back: the one that
    /// took its place waits first again, to be promoted afresh.
    pub fn step_back(&mut self) {
        if let Some(shown) = self.pending.take() {
            self.queue.push_front(shown);
        }
    }

    /// The pending approval ended: the oldest queued ask takes its place.
    fn promote(&mut self) {
        self.review = None;
        self.pending = self.queue.pop_front();
        self.promoted = self.pending.is_some();
    }

    /// Answer approval `id`. Only a [`Press::Press`] answers; a repeat or a
    /// release leaves it pending, and so does an id that is not the pending
    /// one. Returns the answered approval.
    pub fn answer(&mut self, id: u64, reply: Reply, press: Press) -> Option<(Approval, Reply)> {
        if press != Press::Press {
            return None;
        }
        if self.pending.as_ref()?.id != id {
            return None;
        }
        let approval = self.pending.take();
        self.promote();
        approval.map(|approval| (approval, reply))
    }

    /// End approval `id` without an answer (cancel, close, a target that is
    /// gone). An id that is not the pending one changes nothing. The caller
    /// records the result as denied.
    pub fn withdraw(&mut self, id: u64) -> Option<Approval> {
        if self.pending.as_ref()?.id != id {
            let at = self.queue.iter().position(|queued| queued.id == id)?;
            return self.queue.remove(at);
        }
        let approval = self.pending.take();
        self.promote();
        approval
    }

    /// The review view of the pending batch, if it is one.
    pub fn review(&self) -> Option<&ReviewView> {
        self.review.as_ref()
    }

    pub fn review_mut(&mut self) -> Option<&mut ReviewView> {
        self.review.as_mut()
    }

    /// The pane is `size` now: the rows are laid out again, none counts as
    /// seen until a frame draws it.
    pub fn fit_review(&mut self, size: (usize, usize)) {
        if let Some(view) = self.review.as_mut() {
            view.fit(size);
        }
    }

    /// Attaches the view to the pending approval.
    pub fn set_review(&mut self, view: ReviewView) {
        if self.pending.is_some() {
            self.review = Some(view);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The agent overview answers only asks that need nothing else on screen.
    #[test]
    fn full_view_default_unset() {
        let mut approvals = Approvals::default();
        approvals
            .request(ApprovalAsk::read("a.txt"), Origin::Tool)
            .unwrap();
        assert!(!approvals.pending().unwrap().full_view());
    }

    #[test]
    fn needs_full_view_kinds() {
        use crate::core::ai::chat::review::{CommitReview, WriteFacts};
        use crate::core::ai::tools::{
            github::slug_of,
            github_write::{GhWrite, Visibility},
        };
        let dir = PathBuf::from("/x");
        let write = Arc::new(GithubWriteReview::new(
            GhWrite::Comment {
                number: 7,
                body: "b".to_owned(),
            },
            WriteFacts {
                slug: slug_of("https://github.com/o/r").unwrap(),
                visibility: Visibility::Public,
                target: None,
                pull: None,
                github_read: false,
                restored: Vec::new(),
            },
        ));
        let sent = ApprovalAsk::GithubWrite(write.clone());
        assert_eq!(sent.arm_delay(), review::ARM_DELAY);
        let needs = [
            ApprovalAsk::Batch(crate::core::ai::chat::review_view::testing::numbered(1)),
            ApprovalAsk::Commit(Arc::new(CommitReview::new("m", None, &[], b""))),
            ApprovalAsk::GithubWrite(write.clone()),
            ApprovalAsk::Screen {
                pane: 1,
                scrollback: None,
                review: None,
            },
            ApprovalAsk::Folder {
                from: String::new(),
                to: dir.clone(),
                note: None,
                checking: false,
            },
            ApprovalAsk::GithubGrant {
                repo: String::new(),
                folder: dir.clone(),
            },
            ApprovalAsk::ToolGrant {
                toggle: ToolToggle::Write,
                folder: dir.clone(),
            },
            ApprovalAsk::DriveGrant { folder: dir },
            ApprovalAsk::Panes { text: "x".into() },
        ];
        for ask in &needs {
            assert!(ask.needs_full_view(), "{ask:?}");
        }
        let ordinary = [
            ApprovalAsk::read("a.txt"),
            ApprovalAsk::Run {
                command: "ls".into(),
            },
        ];
        for ask in &ordinary {
            assert!(!ask.needs_full_view(), "{ask:?}");
        }
    }

    // A typed command's line, with or without why `y` did not run it, is an
    // outcome: shown, never stored or sent.
    #[test]
    fn a_sent_line_with_the_reason_is_still_a_run_outcome() {
        let plain = run_sent_line(1, None, None);
        let why = run_sent_line(1, None, Some(NO_CWD));
        assert_eq!(plain, "sent to pane 1; press Enter there to run it");
        assert_eq!(
            why,
            "sent to pane 1; press Enter there to run it (not run: the pane's directory cannot be read on this system)"
        );
        assert!(is_run_outcome(&plain) && is_run_outcome(&why));
        assert!(!is_run_outcome("sent to pane 1 (not run: x)"));
    }

    const FREE: AutoCtx = AutoCtx {
        typed_this_turn: 0,
        line_pending: false,
        target_focused: false,
        tab_shown: true,
        executing: false,
        cwd_known: true,
        paused: false,
        dirty: false,
        utf8: true,
        github_read: None,
        local: false,
    };

    // 22.2 (W9b, D14): no mode routes the limit ask of a worker: it prompts.
    #[test]
    fn a_limit_ask_is_never_routed_by_a_mode() {
        let ask = ApprovalAsk::Limit {
            worker: WorkerKey::for_test(1, 1),
            label: "simple x>y".to_owned(),
            over: vec![LimitFile {
                path: "src/a.rs".to_owned(),
                lines: 401,
                every_line: false,
            }],
            outside: Vec::new(),
        };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            assert!(matches!(
                route(&ask, Origin::Tool, mode, FREE),
                Route::Prompt(None)
            ));
            assert_eq!(answers_itself(&ask, mode, false, &[]), None);
        }
    }

    fn run_ask() -> ApprovalAsk {
        ask_of("cd x")
    }

    fn ask_of(command: &str) -> ApprovalAsk {
        ApprovalAsk::Run {
            command: command.into(),
        }
    }

    /// The command a route would run, if it runs one.
    fn runs<'a>(route: &Route<'a>) -> Option<&'a str> {
        match route {
            Route::AutoRun(safe) => Some(safe.as_str()),
            _ => None,
        }
    }

    fn why(route: &Route<'_>) -> Option<&'static str> {
        match route {
            Route::Prompt(Some(fallback)) => Some(fallback.why),
            _ => None,
        }
    }

    // Spec (agent-orchestrator, Outside read asks with a label): the label
    // is the kind and `engine>model`, the engine and the model each one
    // sanitized line cut like a server name.
    #[test]
    fn a_worker_label_is_the_kind_and_engine_model_on_one_clipped_line() {
        assert_eq!(
            worker_label(Task::Review, "claude", "opus"),
            "review claude>opus"
        );
        let model = format!("qwen\n\x1b[31m{}", "m".repeat(100));
        let label = worker_label(Task::Code, "ollama", &model);
        let start = "code ollama>qwen\u{27e8}newline\u{27e9}\u{27e8}U+001B\u{27e9}";
        assert!(label.starts_with(start), "{label:?}");
        assert!(
            !label.contains('\n') && !label.contains('\x1b'),
            "{label:?}"
        );
        assert!(label.ends_with('\u{2026}'), "{label:?}");
        assert_eq!(label.chars().count(), "code ollama>".len() + SHOWN_NAME + 1);
    }

    // Spec (agent-orchestrator, Outside read follows the mode as a chat read):
    // a worker's read ask is never typed or run: where the mode does not
    // answer it, it prompts, as the same chat read does.
    #[test]
    fn a_worker_read_routes_as_the_same_chat_read_in_every_mode() {
        for (reach, cloud) in [
            (Reach::Other, true),
            (Reach::Root, true),
            (Reach::Other, false),
        ] {
            let worker = ApprovalAsk::WorkerRead {
                worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
                path: "~/a".into(),
                label: "review claude>opus".into(),
                reach,
                cloud,
            };
            let chat = ApprovalAsk::Read {
                path: "~/a".into(),
                reach,
                cloud,
            };
            for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
                let got = route(&worker, Origin::Tool, mode, FREE);
                assert_eq!(got, route(&chat, Origin::Tool, mode, FREE), "{mode:?}");
                assert_eq!(got, Route::Prompt(None), "{mode:?}");
            }
        }
    }

    #[test]
    fn ask_mode_and_other_asks_always_prompt() {
        let read = ApprovalAsk::read("~/a");
        let external = ApprovalAsk::External {
            server: "s".into(),
            tool: "t".into(),
            args: "{}".into(),
            unasked: None,
        };
        assert_eq!(
            route(&run_ask(), Origin::Tool, ApprovalMode::Ask, FREE),
            Route::Prompt(None)
        );
        for ask in [&read, &external] {
            assert_eq!(
                route(ask, Origin::Tool, ApprovalMode::Ask, FREE),
                Route::Prompt(None)
            );
        }
        assert_eq!(
            route(&run_ask(), Origin::Block, ApprovalMode::Ask, FREE),
            Route::Prompt(None)
        );
    }

    // S3a: the engine's locality reaches the grammar; the seven verbs run
    // unprompted on both kinds of engine.
    #[test]
    fn the_seven_verbs_run_alone_on_a_local_and_a_cloud_engine() {
        for local in [false, true] {
            let ctx = AutoCtx { local, ..FREE };
            for text in [
                "cd x",
                "pwd",
                "ls -la",
                "tree -L 2",
                "grep -rn a src",
                "rg a",
                "find . -name a",
            ] {
                let ask = ask_of(text);
                let routed = route(&ask, Origin::Tool, ApprovalMode::Run, ctx);
                assert_eq!(runs(&routed), Some(text), "{text:?} local={local}");
            }
        }
    }

    // S3b: the Extended entries run alone on a cloud engine and ask on a
    // local one, with the reason.
    #[test]
    fn the_extended_verbs_run_alone_on_a_cloud_engine_and_ask_on_a_local_one() {
        for text in [
            "cat README.md",
            "head -n 5 a",
            "tail -3 a",
            "wc -l a",
            "git --version",
        ] {
            let ask = ask_of(text);
            let cloud = AutoCtx {
                local: false,
                ..FREE
            };
            let routed = route(&ask, Origin::Tool, ApprovalMode::Run, cloud);
            assert_eq!(runs(&routed), Some(text), "{text:?} cloud");
            let local = AutoCtx {
                local: true,
                ..FREE
            };
            let routed = route(&ask, Origin::Tool, ApprovalMode::Run, local);
            assert_eq!(why(&routed), Some(exec::LOCAL_ASKS), "{text:?} local");
        }
    }

    #[test]
    fn each_flood_limit_falls_back_to_the_prompt() {
        let blocked = [
            AutoCtx {
                line_pending: true,
                ..FREE
            },
            AutoCtx {
                target_focused: true,
                ..FREE
            },
            AutoCtx {
                tab_shown: false,
                ..FREE
            },
            AutoCtx {
                typed_this_turn: MAX_AUTO_PER_TURN,
                ..FREE
            },
        ];
        for ctx in blocked {
            assert_eq!(
                route(&run_ask(), Origin::Tool, ApprovalMode::Ask, ctx),
                Route::Prompt(None),
                "{ctx:?}"
            );
        }
    }

    // Spec (pane-execution, run routing): the matrix of S3.1.
    #[test]
    fn run_mode_runs_a_parsed_command_when_nothing_blocks_it() {
        let ask = ask_of("cd ~/dev");
        let route = route(&ask, Origin::Tool, ApprovalMode::Run, FREE);
        assert_eq!(runs(&route), Some("cd ~/dev"));
    }

    #[test]
    fn ask_never_produces_a_run() {
        for ask in ["cd x", "ls", "pwd", "mkdir -p a", "rg foo", "git status"] {
            let mode = ApprovalMode::Ask;
            let ask = ask_of(ask);
            let route = route(&ask, Origin::Tool, mode, FREE);
            assert!(runs(&route).is_none(), "{mode:?} {ask:?}");
        }
    }

    #[test]
    fn every_context_bit_turns_a_run_into_the_prompt() {
        let blocked = [
            AutoCtx {
                line_pending: true,
                ..FREE
            },
            AutoCtx {
                target_focused: true,
                ..FREE
            },
            AutoCtx {
                tab_shown: false,
                ..FREE
            },
            AutoCtx {
                typed_this_turn: MAX_AUTO_PER_TURN,
                ..FREE
            },
            AutoCtx {
                executing: true,
                ..FREE
            },
            AutoCtx {
                cwd_known: false,
                ..FREE
            },
            AutoCtx {
                paused: true,
                ..FREE
            },
            AutoCtx {
                dirty: true,
                ..FREE
            },
        ];
        let ask = ask_of("pwd");
        for ctx in blocked {
            let route = route(&ask, Origin::Tool, ApprovalMode::Run, ctx);
            assert!(matches!(route, Route::Prompt(_)), "{ctx:?}");
        }
    }

    #[test]
    fn the_unreadable_cwd_and_the_pause_name_their_reason() {
        let ask = ask_of("pwd");
        let blind = AutoCtx {
            cwd_known: false,
            ..FREE
        };
        let paused = AutoCtx {
            paused: true,
            ..FREE
        };
        let route_in = |ctx| route(&ask, Origin::Tool, ApprovalMode::Run, ctx);
        assert_eq!(
            why(&route_in(blind)),
            Some("the pane's directory cannot be read on this system")
        );
        assert_eq!(
            why(&route_in(paused)),
            Some("auto-run paused for this turn")
        );
    }

    #[test]
    fn a_command_off_the_grammar_prompts_with_the_offending_token() {
        let ask = ask_of("ls *");
        let got = route(&ask, Origin::Tool, ApprovalMode::Run, FREE);
        let Route::Prompt(Some(fallback)) = got else {
            panic!("{got:?}")
        };
        assert_eq!((fallback.at, fallback.why), (3..4, "shell metacharacter"));
        let ask = ask_of("cargo build");
        let got = route(&ask, Origin::Tool, ApprovalMode::Run, FREE);
        assert_eq!(why(&got), Some("not a safe command"));
    }

    // Spec (pane-execution, S3.6b): bytes >= 0x80 need a UTF-8 locale.
    #[test]
    fn a_non_ascii_command_runs_only_under_a_utf8_locale() {
        let accented = ask_of("cd m\u{fa}sica");
        let ascii = ask_of("cd music");
        let c = AutoCtx {
            utf8: false,
            ..FREE
        };
        let got = route(&accented, Origin::Tool, ApprovalMode::Run, c);
        assert_eq!(why(&got), Some("the pane's locale is not UTF-8"));
        let got = route(&accented, Origin::Tool, ApprovalMode::Run, FREE);
        assert_eq!(runs(&got), Some("cd m\u{fa}sica"));
        let got = route(&ascii, Origin::Tool, ApprovalMode::Run, c);
        assert_eq!(runs(&got), Some("cd music"));
    }

    #[test]
    fn the_locale_names_utf8_by_the_first_variable_that_is_set() {
        let table = [
            ((None, None, None), false),
            ((None, None, Some("C")), false),
            ((None, None, Some("en_US.UTF-8")), true),
            ((None, None, Some("es_ES.utf8")), true),
            ((None, Some("C.UTF-8"), Some("C")), true),
            ((Some("C"), Some("C.UTF-8"), Some("en_US.UTF-8")), false),
            ((Some(""), None, Some("en_US.UTF-8")), true),
            ((Some("en_US.UTF-8"), None, Some("C")), true),
            ((None, None, Some("en_US.ISO-8859-1")), false),
        ];
        for ((all, ctype, lang), want) in table {
            assert_eq!(
                names_utf8(all, ctype, lang),
                want,
                "{all:?} {ctype:?} {lang:?}"
            );
        }
    }

    #[test]
    fn only_a_model_run_can_run() {
        let read = ApprovalAsk::read("~/a");
        for (ask, origin) in [
            (run_ask(), Origin::Block),
            (read.clone(), Origin::Tool),
            (read, Origin::Block),
        ] {
            let route = route(&ask, origin, ApprovalMode::Run, FREE);
            assert_eq!(route, Route::Prompt(None), "{ask:?} {origin:?}");
        }
    }

    // The pane being busy is a reason too, so the prompt can say it.
    #[test]
    fn a_busy_pane_names_its_reason_and_never_counts_toward_the_pause() {
        let ask = ask_of("pwd");
        let table = [
            (
                AutoCtx {
                    executing: true,
                    ..FREE
                },
                RUNNING,
            ),
            (
                AutoCtx {
                    line_pending: true,
                    ..FREE
                },
                HALF_TYPED,
            ),
            (
                AutoCtx {
                    dirty: true,
                    ..FREE
                },
                HALF_TYPED,
            ),
            (
                AutoCtx {
                    target_focused: true,
                    ..FREE
                },
                FOCUSED,
            ),
            (
                AutoCtx {
                    tab_shown: false,
                    ..FREE
                },
                HIDDEN,
            ),
            (
                AutoCtx {
                    typed_this_turn: MAX_AUTO_PER_TURN,
                    ..FREE
                },
                TOO_MANY,
            ),
        ];
        for (ctx, reason) in table {
            let got = route(&ask, Origin::Tool, ApprovalMode::Run, ctx);
            assert_eq!(why(&got), Some(reason), "{ctx:?}");
            assert!(matches!(&got, Route::Prompt(Some(f)) if !counts_toward_pause(f)));
        }
        // A command off the grammar still names the grammar, not the pane.
        let off = ask_of("cargo build");
        let busy = AutoCtx {
            executing: true,
            ..FREE
        };
        let got = route(&off, Origin::Tool, ApprovalMode::Run, busy);
        assert_eq!(why(&got), Some("not a safe command"));
    }

    // The line the prompt shows: the reason and the offending token.
    #[test]
    fn the_reason_line_names_the_token_when_there_is_one() {
        let line = |text: &str| {
            let fallback = exec::parse(text).unwrap_err();
            reason_line(&fallback, text)
        };
        assert_eq!(line("cd a && ls"), "shell metacharacter: `&&`");
        assert_eq!(line("cargo build"), "`cargo` is not on the run list");
        assert_eq!(line("gh issue list"), "`gh` is not on the run list");
        // A program with listed rows says this command is not one of them.
        assert_eq!(
            line("git diff --stat ."),
            "`git diff --stat .` is not a listed git command"
        );
        assert_eq!(
            line("docker build ."),
            "`docker build .` is not a listed docker command"
        );
        // The quoted command is cut like a token and drawn without controls.
        let long = format!("git push {}", "a".repeat(40));
        assert_eq!(
            line(&long),
            format!("`{}…` is not a listed git command", &long[..24])
        );
        // A non-verb first word with another reason keeps that reason.
        assert_eq!(line("FOO=1 ls"), "environment assignment: `FOO=1`");
        // A long token is cut after 24 characters, with an ellipsis.
        let long = "a".repeat(30);
        assert_eq!(
            line(&format!("{long} x")),
            format!("`{}…` is not on the run list", "a".repeat(24))
        );
        assert_eq!(line("ls -R src"), "flag not allowed: `-R`");
        // Nothing to name: no token, or a token that is only a space.
        assert_eq!(line("ls "), "trailing space");
        let no_token = Fallback {
            at: 0..0,
            why: NO_CWD,
        };
        assert_eq!(reason_line(&no_token, "pwd"), NO_CWD);
        // A span outside the text is ignored, never sliced.
        let stale = Fallback {
            at: 2..90,
            why: "x",
        };
        assert_eq!(reason_line(&stale, "pwd"), "x");
        // A long token is cut and a control character is not drawn raw.
        let long = format!("cd {}&", "a".repeat(200));
        assert!(line(&long).chars().count() < 60, "{}", line(&long));
        let ctl = Fallback { at: 0..3, why: "w" };
        assert_eq!(reason_line(&ctl, "a\u{1b}b"), "w: `a?b`");
        // Latin letters stay readable.
        let latin = Fallback {
            at: 0..10,
            why: "w",
        };
        assert_eq!(reason_line(&latin, "ñandú_é"), "w: `ñandú_é`");
        // So are the characters that reorder or hide text.
        let marks = [
            '\u{202e}', '\u{200b}', '\u{2066}', '\u{00a0}', '\u{3164}', '\u{0301}',
        ];
        for c in marks.into_iter().chain(['я', '日', '😀']) {
            let text = format!("a{c}b");
            let hidden = Fallback {
                at: 0..text.len(),
                why: "w",
            };
            assert_eq!(reason_line(&hidden, &text), "w: `a?b`", "{c:?}");
        }
    }

    // Reasons of the pause: the ones that are not the model's doing do not count.
    #[test]
    fn only_a_grammar_or_policy_fallback_counts_toward_the_pause() {
        let counted = |command: &str| {
            let ask = ask_of(command);
            let got = route(&ask, Origin::Tool, ApprovalMode::Run, FREE);
            matches!(&got, Route::Prompt(Some(f)) if counts_toward_pause(f))
        };
        assert!(counted("ls *"));
        assert!(counted("cargo build"));
        for ctx in [
            AutoCtx {
                paused: true,
                ..FREE
            },
            AutoCtx {
                cwd_known: false,
                ..FREE
            },
            AutoCtx {
                utf8: false,
                ..FREE
            },
        ] {
            let ask = ask_of("cd m\u{fa}sica");
            let got = route(&ask, Origin::Tool, ApprovalMode::Run, ctx);
            assert!(matches!(&got, Route::Prompt(Some(f)) if !counts_toward_pause(f)));
        }
    }

    // Spec (agent-tools, approval by locality): D17 table.
    #[test]
    fn which_calls_ask_depends_on_the_tool_and_the_locality() {
        let find = Call::FindDir { query: "x".into() };
        let list = Call::ListDir { path: "~".into() };
        let read = Call::ReadFile {
            path: "~/a.txt".into(),
            lines: None,
        };
        let run = Call::RunInPane {
            command: "cd x".into(),
        };
        for locality in [Locality::Local, Locality::Cloud] {
            assert_eq!(ask_for(&find, locality), None);
            assert_eq!(ask_for(&list, locality), None);
            // Spec (agent-tools): glob runs without approval on every engine.
            let glob = Call::Glob {
                pattern: "**/*.rs".into(),
                dir: None,
            };
            assert_eq!(ask_for(&glob, locality), None);
            assert_eq!(
                ask_for(&run, locality),
                Some(ApprovalAsk::Run {
                    command: "cd x".into()
                })
            );
        }
        assert_eq!(ask_for(&read, Locality::Local), None);
        assert_eq!(
            ask_for(&read, Locality::Cloud),
            Some(ApprovalAsk::read("~/a.txt"))
        );
    }

    // Spec (code-write, edit_file staging): on a cloud engine an edit asks
    // like a read of the same file, because its answers say what the file
    // holds; on a local one it never asks. It routes like a read in every mode.
    #[test]
    fn a_cloud_edit_asks_like_a_read_and_routes_like_one() {
        let edit = Call::EditFile {
            path: "~/a.txt".into(),
            old: "SECRET-OLD".into(),
            new: "SECRET-NEW".into(),
        };
        let read = Call::ReadFile {
            path: "~/a.txt".into(),
            lines: None,
        };
        assert_eq!(ask_for(&edit, Locality::Local), None);
        let ask = ask_for(&edit, Locality::Cloud).expect("a cloud edit asks");
        assert_eq!(ask, ask_for(&read, Locality::Cloud).unwrap());
        assert!(!format!("{ask:?}").contains("SECRET"));
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for origin in [Origin::Tool, Origin::Block] {
                let read_ask = ask_for(&read, Locality::Cloud).unwrap();
                assert_eq!(
                    route(&ask, origin, mode, FREE),
                    route(&read_ask, origin, mode, FREE),
                    "{mode:?}"
                );
            }
        }
    }

    // Spec (pane-execution, Auto-run block): the block is checked first and is
    // nobody's fault, so it never counts toward the pause.
    #[test]
    fn a_blocked_conversation_prompts_with_the_reason_before_anything_else() {
        let blocked = AutoCtx {
            github_read: Some(BlockWhy::Marker),
            ..FREE
        };
        assert_eq!(
            GITHUB_READ,
            "auto-run is off: this conversation read GitHub text"
        );
        for command in ["cd x", "pwd", "ls", "cargo build"] {
            let ask = ask_of(command);
            let got = route(&ask, Origin::Tool, ApprovalMode::Run, blocked);
            assert_eq!(why(&got), Some(GITHUB_READ), "{command}");
            assert!(matches!(&got, Route::Prompt(Some(f)) if !counts_toward_pause(f)));
        }
        // It wins over the other reasons, the pause and the unknown directory.
        let every = AutoCtx {
            cwd_known: false,
            paused: true,
            executing: true,
            ..blocked
        };
        let ask = run_ask();
        let got = route(&ask, Origin::Tool, ApprovalMode::Run, every);
        assert_eq!(why(&got), Some(GITHUB_READ));
    }

    // S3c: a git config that may run a program is nobody's fault either.
    #[test]
    fn a_risky_git_config_never_counts_toward_the_pause() {
        let risk = Fallback {
            at: 0..0,
            why: GIT_CONFIG_RISK,
        };
        assert!(!counts_toward_pause(&risk));
    }

    // Rows of a newer version block too, with a reason that is true.
    #[test]
    fn a_newer_rows_block_prompts_with_its_own_reason() {
        use super::super::BlockWhy;
        let blocked = AutoCtx {
            github_read: Some(BlockWhy::NewerRows),
            ..FREE
        };
        let ask = run_ask();
        let got = route(&ask, Origin::Tool, ApprovalMode::Run, blocked);
        assert_eq!(why(&got), Some(BlockWhy::NewerRows.reason()));
        assert_ne!(why(&got), Some(GITHUB_READ));
        assert!(matches!(&got, Route::Prompt(Some(f)) if !counts_toward_pause(f)));
    }

    // Spec (pane-execution, ask unchanged).
    #[test]
    fn ask_routes_as_before_while_blocked() {
        let blocked = AutoCtx {
            github_read: Some(BlockWhy::Marker),
            ..FREE
        };
        assert_eq!(
            route(&run_ask(), Origin::Tool, ApprovalMode::Ask, blocked),
            Route::Prompt(None)
        );
        assert_eq!(
            route(&run_ask(), Origin::Tool, ApprovalMode::Ask, blocked),
            Route::Prompt(None)
        );
    }

    // Spec (agent-tools, Reads in a blocked conversation).
    #[test]
    fn a_blocked_conversation_answers_no_cloud_read_or_search_itself() {
        use ApprovalMode::{Ask, Run};
        use Reach::{Broad, Other, Refused, Root, Unshowable};
        let read = |reach, cloud| ApprovalAsk::Read {
            path: "~/a".into(),
            reach,
            cloud,
        };
        let search = |reach| ApprovalAsk::Search {
            pattern: "x".into(),
            dir: ".".into(),
            reach,
        };
        for mode in [Ask, Run] {
            for reach in [Root, Broad, Other] {
                assert_eq!(answers_itself(&read(reach, true), mode, true, &[]), None);
                assert_eq!(answers_itself(&search(reach), mode, true, &[]), None);
            }
            // The guard's own refusal opens nothing and stays free.
            assert_eq!(
                answers_itself(&read(Refused, true), mode, true, &[]),
                Some(Decision::Unprompted)
            );
            // The local engine is unchanged.
            for reach in [Root, Broad, Other, Refused, Unshowable] {
                assert_eq!(
                    answers_itself(&read(reach, false), mode, true, &[]),
                    answers_itself(&read(reach, false), mode, false, &[]),
                    "{mode:?} {reach:?}"
                );
            }
        }
        assert_eq!(
            answers_itself(&read(Unshowable, true), Run, true, &[]),
            Some(Decision::Denied(UNSHOWABLE))
        );
        // Unblocked rows are as they were.
        assert_eq!(
            answers_itself(&read(Root, true), Run, false, &[]),
            Some(Decision::Unprompted)
        );
        assert_eq!(
            answers_itself(&search(Root), Run, false, &[]),
            Some(Decision::Unprompted)
        );
    }

    #[test]
    fn the_read_reason_names_blocked_cloud_reads_only() {
        let cloud = ApprovalAsk::Read {
            path: "a".into(),
            reach: Reach::Root,
            cloud: true,
        };
        let local = ApprovalAsk::Read {
            path: "a".into(),
            reach: Reach::Other,
            cloud: false,
        };
        assert_eq!(
            blocked_read_reason(&cloud, Some(BlockWhy::Marker)),
            Some("this conversation read GitHub: reads of your files need your y")
        );
        assert_eq!(blocked_read_reason(&cloud, None), None);
        assert_eq!(blocked_read_reason(&local, Some(BlockWhy::Marker)), None);
        assert_eq!(
            blocked_read_reason(&ask_of("ls"), Some(BlockWhy::Marker)),
            None
        );
    }

    fn worker_ask(reach: Reach, cloud: bool) -> ApprovalAsk {
        ApprovalAsk::WorkerRead {
            path: "a".into(),
            label: "w".into(),
            worker: WorkerKey::for_test(1, 1),
            reach,
            cloud,
        }
    }

    #[test]
    fn a_blocked_worker_cloud_read_asks_in_every_mode() {
        let ask = worker_ask(Reach::Other, true);
        assert_eq!(
            blocked_read_reason(&ask, Some(BlockWhy::Marker)),
            Some(GITHUB_READ_ASK)
        );
        assert_eq!(blocked_read_reason(&ask, None), None);
        assert_eq!(
            blocked_read_reason(&worker_ask(Reach::Other, false), Some(BlockWhy::Marker)),
            None
        );
        for mode in [ApprovalMode::Run, ApprovalMode::Ask] {
            for reach in [Reach::Root, Reach::Other, Reach::Broad] {
                assert_eq!(
                    answers_itself(&worker_ask(reach, true), mode, true, &[]),
                    None,
                    "{mode:?} {reach:?}"
                );
            }
        }
        // The guard's refusal and an unshowable path keep their answers.
        assert_eq!(
            answers_itself(
                &worker_ask(Reach::Refused, true),
                ApprovalMode::Run,
                true,
                &[]
            ),
            Some(Decision::Unprompted)
        );
        assert_eq!(
            answers_itself(
                &worker_ask(Reach::Unshowable, true),
                ApprovalMode::Run,
                true,
                &[]
            ),
            Some(Decision::Denied(UNSHOWABLE))
        );
    }

    #[test]
    fn the_github_lines_fit_80_columns() {
        for line in [
            GITHUB_BLOCK_LINE,
            NEWER_BLOCK_LINE,
            RUN_BLOCKED_LINE,
            GITHUB_READ,
            GITHUB_READ_ASK,
            GITHUB_GRANTED_LINE,
            GITHUB_DECLINED_LINE,
            GITHUB_GRANT_DENIED,
            GITHUB_GRANT_KEYS,
            TOOL_GRANT_KEYS,
            WRITE_GRANTED_LINE,
            WRITE_DECLINED_LINE,
            TOOL_GRANT_DENIED,
            EXEC_GRANTED_LINE,
            EXEC_DECLINED_LINE,
            EXEC_GRANT_DENIED,
        ] {
            assert!(line.is_ascii() && line.len() <= 80, "{line:?}");
        }
    }

    fn search_ask(pattern: &str, dir: &str) -> ApprovalAsk {
        ApprovalAsk::Search {
            pattern: pattern.into(),
            dir: dir.into(),
            reach: Reach::Other,
        }
    }

    // The whole table of what a mode answers itself: every mode, every read
    // reach on both kinds of engine, every search reach, and the asks no mode
    // answers. `Some(None)` is a prompt.
    #[test]
    fn answers_itself_follows_its_table_for_every_mode_ask_and_reach() {
        use ApprovalMode::{Ask, Run};
        use Reach::{Broad, Other, Refused, Root, Unshowable};
        let free = Some(Decision::Unprompted);
        let read = |reach, cloud| ApprovalAsk::Read {
            path: "~/a".into(),
            reach,
            cloud,
        };
        let search = |reach| ApprovalAsk::Search {
            pattern: "x".into(),
            dir: ".".into(),
            reach,
        };
        let unshowable = Some(Decision::Denied(UNSHOWABLE));
        #[rustfmt::skip]
        let reads = [
            // (reach, cloud, run, ask and auto)
            (Root, true, free, None),
            // A path the guard refuses never prompts on a cloud engine, in
            // any mode: the user's `y` could not open it (T10).
            (Refused, true, free, free),
            (Broad, true, None, None),
            (Other, true, None, None),
            (Unshowable, true, unshowable, None),
            (Root, false, None, None),
            (Refused, false, None, None),
            (Broad, false, None, None),
            (Other, false, None, free),
            (Unshowable, false, unshowable, free),
        ];
        // A worker's read outside its run's scope follows the same table
        // (agent-orchestrator, Outside read follows the mode as a chat read).
        let worker = |reach, cloud| ApprovalAsk::WorkerRead {
            worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
            path: "~/a".into(),
            label: "review claude>opus".into(),
            reach,
            cloud,
        };
        for (reach, cloud, run, others) in reads {
            for ask in [read(reach, cloud), worker(reach, cloud)] {
                assert_eq!(answers_itself(&ask, Run, false, &[]), run, "{ask:?}");
                assert_eq!(answers_itself(&ask, Ask, false, &[]), others, "{ask:?}");
            }
        }
        for (reach, run) in [(Root, free), (Broad, None), (Other, None), (Refused, None)] {
            assert_eq!(
                answers_itself(&search(reach), Run, false, &[]),
                run,
                "{reach:?}"
            );
            assert_eq!(
                answers_itself(&search(reach), Ask, false, &[]),
                None,
                "{reach:?}"
            );
        }
        let never = [
            run("ls"),
            ApprovalAsk::External {
                server: "s".into(),
                tool: "t".into(),
                args: "{}".into(),
                unasked: None,
            },
            ApprovalAsk::read("~/a"),
        ];
        for ask in never {
            for mode in [Ask, Run] {
                assert_eq!(
                    answers_itself(&ask, mode, false, &[]),
                    None,
                    "{mode:?} {ask:?}"
                );
            }
        }
    }

    // Spec (agent-tools, approval model): a server's level is the only
    // automatic approval of a user tool; the mode never answers it, and a
    // blocked conversation asks whatever the level.
    #[test]
    fn a_unasked_user_tool_is_answered_in_every_mode_but_never_when_blocked() {
        use crate::core::ai::config::{ApprovalMode::*, McpApproval};
        let ext = |unasked| ApprovalAsk::External {
            server: "s".into(),
            tool: "t".into(),
            args: "{}".into(),
            unasked,
        };
        for level in [McpApproval::Reads, McpApproval::All] {
            for mode in [Ask, Run] {
                assert_eq!(
                    answers_itself(&ext(Some(level)), mode, false, &[]),
                    Some(Decision::Unprompted),
                    "{mode:?} {level:?}"
                );
                assert_eq!(
                    answers_itself(&ext(Some(level)), mode, true, &[]),
                    None,
                    "blocked {mode:?} {level:?}"
                );
                assert_eq!(
                    answers_itself(&ext(None), mode, false, &[]),
                    None,
                    "{mode:?}"
                );
            }
        }
    }

    // Spec (chat-guardrails, forced approval): a call that carries restored
    // personal data to a network tool asks in every mode, whatever the
    // server's level.
    #[test]
    fn restored_personal_data_is_answered_by_no_mode_and_no_server_level() {
        use crate::core::ai::config::{ApprovalMode::*, McpApproval};
        let ext = |unasked| ApprovalAsk::External {
            server: "s".into(),
            tool: "t".into(),
            args: "{}".into(),
            unasked,
        };
        let restored = vec!["[EMAIL_1]".to_owned()];
        for mode in [Ask, Run] {
            for ask in [ext(Some(McpApproval::All)), ext(None), run("ls")] {
                assert_eq!(answers_itself(&ask, mode, false, &restored), None);
            }
            assert_eq!(
                answers_itself(&ext(Some(McpApproval::All)), mode, false, &[]),
                Some(Decision::Unprompted)
            );
        }
    }

    // Spec (agent-tools): the default level asks, and the ask carries no level.
    #[test]
    fn ask_for_a_user_tool_carries_no_level() {
        let call = Call::External {
            name: "gsc__run_report".into(),
            server: "gsc".into(),
            tool: "run_report".into(),
            args: serde_json::json!({}),
        };
        let Some(ApprovalAsk::External { unasked, .. }) = ask_for(&call, Locality::Local) else {
            panic!("a user tool always asks");
        };
        assert_eq!(unasked, None);
    }

    // Spec (agent-tools, approval model): grep asks on Cloud, runs free on Local.
    #[test]
    fn grep_asks_on_cloud_with_pattern_and_path_and_runs_free_on_local() {
        let whole = Call::Grep {
            pattern: "fn main".into(),
            dir: None,
        };
        let narrowed = Call::Grep {
            pattern: "TODO".into(),
            dir: Some("src/core".into()),
        };
        assert_eq!(ask_for(&whole, Locality::Local), None);
        assert_eq!(ask_for(&narrowed, Locality::Local), None);
        assert_eq!(
            ask_for(&whole, Locality::Cloud),
            Some(search_ask("fn main", "."))
        );
        assert_eq!(
            ask_for(&narrowed, Locality::Cloud),
            Some(search_ask("TODO", "src/core"))
        );
    }

    // The model chooses both strings: the label shows them as one clean line.
    #[test]
    fn a_search_ask_shows_clean_one_line_text() {
        let call = Call::Grep {
            pattern: "a\u{1b}[31mb\nc".into(),
            dir: Some("x\ny".into()),
        };
        let Some(ApprovalAsk::Search { pattern, dir, .. }) = ask_for(&call, Locality::Cloud) else {
            panic!("a cloud grep must ask");
        };
        assert_eq!(
            (pattern.as_str(), dir.as_str()),
            (
                "a\u{27e8}U+001B\u{27e9}[31mb\u{27e8}newline\u{27e9}c",
                "x\u{27e8}newline\u{27e9}y"
            )
        );
    }

    // An empty folder is the root, as `None` is: the label never shows nothing.
    #[test]
    fn an_empty_search_folder_is_shown_as_the_root() {
        for dir in [None, Some(""), Some("  ")] {
            let call = Call::Grep {
                pattern: "x".into(),
                dir: dir.map(Into::into),
            };
            assert_eq!(ask_for(&call, Locality::Cloud), Some(search_ask("x", ".")));
        }
    }

    // Spec (agent-tools): no auto approval; a search ask is `Prompt` in every mode.
    #[test]
    fn a_search_ask_prompts_in_every_mode() {
        let ask = search_ask("x", ".");
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for origin in [Origin::Tool, Origin::Block] {
                assert_eq!(route(&ask, origin, mode, FREE), Route::Prompt(None));
            }
        }
    }

    fn run(command: &str) -> ApprovalAsk {
        ApprovalAsk::Run {
            command: command.into(),
        }
    }

    #[test]
    fn a_request_becomes_the_pending_approval() {
        let mut a = Approvals::default();
        assert!(a.pending().is_none());
        a.request(run("ls"), Origin::Block).unwrap();
        let p = a.pending().unwrap();
        assert_eq!(p.ask(), &run("ls"));
        assert_eq!(p.origin(), Origin::Block);
    }

    #[test]
    fn a_tool_request_names_its_turn_and_call() {
        let mut a = Approvals::default();
        a.request_call(run("ls"), 4, CallId(9), None).unwrap();
        let p = a.pending().unwrap();
        assert_eq!((p.origin(), p.call()), (Origin::Tool, Some((4, CallId(9)))));
        assert_eq!(p.why(), None);
        let err = a.request_call(run("pwd"), 4, CallId(10), None).unwrap_err();
        assert_eq!(err.reason(), ANOTHER_PENDING);
        assert_eq!(a.pending().unwrap().call(), Some((4, CallId(9))));
    }

    #[test]
    fn a_tool_request_keeps_why_it_was_not_run_directly() {
        let mut a = Approvals::default();
        let why = Some("shell metacharacter".to_owned());
        a.request_call(run("ls *"), 4, CallId(9), why).unwrap();
        assert_eq!(a.pending().unwrap().why(), Some("shell metacharacter"));
    }

    #[test]
    fn a_user_request_names_no_call() {
        let mut a = Approvals::default();
        a.request(run("ls"), Origin::Block).unwrap();
        assert_eq!(a.pending().unwrap().call(), None);
    }

    #[test]
    fn a_second_request_is_refused_and_the_first_stays() {
        let mut a = Approvals::default();
        a.request(run("one"), Origin::Block).unwrap();
        let err = a
            .request(ApprovalAsk::read("/x"), Origin::Tool)
            .unwrap_err();
        assert_eq!(err.reason(), "another approval is pending");
        assert_eq!(a.pending().unwrap().ask(), &run("one"));
    }

    fn worker_read(path: &str, label: &str) -> ApprovalAsk {
        ApprovalAsk::WorkerRead {
            worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
            path: path.into(),
            label: label.into(),
            reach: Reach::Other,
            cloud: false,
        }
    }

    // Spec (agent-tools, Approval queue for workers; FIFO order): asks A then
    // B from different workers are shown A first, then B, one at a time.
    #[test]
    fn worker_asks_queue_in_arrival_order_and_show_one_at_a_time() {
        let mut a = Approvals::default();
        let first = a
            .request_call(worker_read("a", "review claude>opus"), 1, CallId(1), None)
            .unwrap();
        let second = a
            .request_call(worker_read("b", "general codex>x"), 1, CallId(2), None)
            .unwrap();
        assert_ne!(first, second);
        assert_eq!(a.pending().unwrap().id(), first);
        assert_eq!(a.waiting(), 1);
        let (done, _) = a.answer(first, Reply::Approve, Press::Press).unwrap();
        assert_eq!(done.call(), Some((1, CallId(1))));
        assert_eq!(a.pending().unwrap().id(), second);
        assert_eq!(a.waiting(), 0);
        assert!(a.take_promoted());
        assert!(!a.take_promoted(), "reported once");
        a.answer(second, Reply::Decline, Press::Press).unwrap();
        assert!(a.pending().is_none() && !a.take_promoted());
    }

    // Spec (chat-pane, Approval label and queue): each answer applies to its
    // own prompt only; an id that is not the shown one changes nothing.
    #[test]
    fn an_answer_applies_to_its_own_prompt_only() {
        let mut a = Approvals::default();
        a.request_call(worker_read("a", "w"), 1, CallId(1), None)
            .unwrap();
        let second = a
            .request_call(worker_read("b", "w"), 1, CallId(2), None)
            .unwrap();
        assert!(a.answer(second, Reply::Approve, Press::Press).is_none());
        assert_eq!(a.waiting(), 1);
    }

    // Spec (agent-tools): cancelling a session denies its pending and queued
    // approvals. A queued ask can be withdrawn without touching the shown one.
    #[test]
    fn a_queued_ask_can_be_withdrawn_and_the_shown_one_stays() {
        let mut a = Approvals::default();
        let first = a
            .request_call(worker_read("a", "w"), 1, CallId(1), None)
            .unwrap();
        let second = a
            .request_call(worker_read("b", "w"), 1, CallId(2), None)
            .unwrap();
        let withdrawn = a.withdraw(second).unwrap();
        assert_eq!(withdrawn.call(), Some((1, CallId(2))));
        assert_eq!(a.pending().unwrap().id(), first);
        assert_eq!(a.waiting(), 0);
        assert!(!a.take_promoted());
    }

    // A chat's own asks keep the one-pending rule; only a worker's queue.
    #[test]
    fn a_chat_ask_is_still_refused_beside_a_pending_worker_ask() {
        let mut a = Approvals::default();
        a.request_call(worker_read("a", "w"), 1, CallId(1), None)
            .unwrap();
        let err = a
            .request_call(ApprovalAsk::read("/x"), 1, CallId(2), None)
            .unwrap_err();
        assert_eq!(err.reason(), ANOTHER_PENDING);
        assert_eq!(a.waiting(), 0);
    }

    // The queue is bounded: a flood is refused, never grown without limit.
    #[test]
    fn the_worker_queue_is_bounded() {
        let mut a = Approvals::default();
        for n in 0..=MAX_QUEUED as u64 {
            a.request_call(worker_read("a", "w"), 1, CallId(n), None)
                .unwrap();
        }
        let err = a
            .request_call(worker_read("z", "w"), 1, CallId(999), None)
            .unwrap_err();
        assert_eq!(err.reason(), QUEUE_FULL);
        assert_eq!(a.waiting(), MAX_QUEUED);
    }

    fn exec_ask(worker: Option<(crate::core::ai::orchestra::WorkerKey, &str)>) -> ApprovalAsk {
        ApprovalAsk::Exec {
            unprotected: None,
            program: "cargo".into(),
            args: vec!["test".into()],
            cwd: ".".into(),
            script: None,
            timeout_secs: 120,
            cloud: false,
            earlier: None,
            worker: worker.map(|(key, label)| (key, label.to_owned())),
        }
    }

    // D19: a worker's command ask names its worker, so it queues and its
    // answer reaches that session; a chat's own command ask is unchanged.
    #[test]
    fn a_worker_exec_ask_is_a_worker_ask_and_a_chat_one_is_not() {
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 2);
        let worker = exec_ask(Some((key, "2/3 code ollama>llama3:8b")));
        assert!(worker.is_worker());
        assert_eq!(worker.worker(), Some(key));
        let chat = exec_ask(None);
        assert!(!chat.is_worker());
        assert_eq!(chat.worker(), None);
    }

    // A worker's command ask queues behind a pending ask, up to the bound; a
    // chat's own is still refused beside one.
    #[test]
    fn a_worker_exec_ask_queues_and_a_chat_one_is_refused() {
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 2);
        let mut a = Approvals::default();
        a.request_call(worker_read("a", "w"), 1, CallId(1), None)
            .unwrap();
        let err = a
            .request_call(exec_ask(None), 1, CallId(2), None)
            .unwrap_err();
        assert_eq!(err.reason(), ANOTHER_PENDING);
        for n in 0..MAX_QUEUED as u64 {
            a.request_call(exec_ask(Some((key, "w"))), 1, CallId(10 + n), None)
                .unwrap();
        }
        assert_eq!(a.waiting(), MAX_QUEUED);
        let err = a
            .request_call(exec_ask(Some((key, "w"))), 1, CallId(999), None)
            .unwrap_err();
        assert_eq!(err.reason(), QUEUE_FULL);
    }

    // GUARD: no mode answers a command ask, a worker's or a chat's.
    #[test]
    fn no_mode_answers_an_exec_ask_of_a_worker_or_a_chat() {
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 2);
        for ask in [exec_ask(None), exec_ask(Some((key, "w")))] {
            for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
                for blocked in [false, true] {
                    assert_eq!(answers_itself(&ask, mode, blocked, &[]), None, "{mode:?}");
                }
                for origin in [Origin::Tool, Origin::Block] {
                    assert_eq!(route(&ask, origin, mode, FREE), Route::Prompt(None));
                }
            }
        }
    }

    #[test]
    fn all_three_asks_can_be_pending() {
        for ask in [
            run("ls"),
            ApprovalAsk::read("/x"),
            ApprovalAsk::External {
                server: "s".into(),
                tool: "t".into(),
                args: "{}".into(),
                unasked: None,
            },
        ] {
            let mut a = Approvals::default();
            a.request(ask.clone(), Origin::Tool).unwrap();
            assert_eq!(a.pending().unwrap().ask(), &ask);
        }
    }

    #[test]
    fn a_press_answers_and_clears() {
        for reply in [Reply::Approve, Reply::Decline] {
            let mut a = Approvals::default();
            let id = a.request(run("ls"), Origin::Block).unwrap();
            let (done, got) = a.answer(id, reply, Press::Press).unwrap();
            assert_eq!(done.ask(), &run("ls"));
            assert_eq!(got, reply);
            assert!(a.pending().is_none());
        }
    }

    #[test]
    fn repeat_and_release_never_answer() {
        let mut a = Approvals::default();
        let id = a.request(run("ls"), Origin::Block).unwrap();
        for press in [Press::Repeat, Press::Release] {
            assert_eq!(a.answer(id, Reply::Approve, press), None);
            assert!(a.pending().is_some());
        }
    }

    #[test]
    fn nothing_pending_nothing_answered() {
        let mut a = Approvals::default();
        assert_eq!(a.answer(0, Reply::Approve, Press::Press), None);
        assert_eq!(a.withdraw(0), None);
    }

    #[test]
    fn withdraw_ends_it_and_allows_a_new_request() {
        let mut a = Approvals::default();
        let id = a.request(run("ls"), Origin::Block).unwrap();
        assert_eq!(a.withdraw(id).unwrap().ask(), &run("ls"));
        assert!(a.pending().is_none());
        a.request(run("pwd"), Origin::Tool).unwrap();
        assert_eq!(a.pending().unwrap().ask(), &run("pwd"));
    }

    #[test]
    fn ids_increase_with_every_request() {
        let mut a = Approvals::default();
        let first = a.request(run("a"), Origin::Block).unwrap();
        a.withdraw(first).unwrap();
        let second = a.request(run("b"), Origin::Block).unwrap();
        assert!(second > first);
        assert_eq!(a.pending().unwrap().id(), second);
    }

    #[test]
    fn a_stale_answer_leaves_the_new_approval_pending() {
        let mut a = Approvals::default();
        let old = a.request(run("A"), Origin::Block).unwrap();
        a.withdraw(old).unwrap();
        a.request(run("B"), Origin::Tool).unwrap();
        for press in [Press::Press, Press::Repeat, Press::Release] {
            assert_eq!(a.answer(old, Reply::Approve, press), None);
        }
        assert_eq!(a.pending().unwrap().ask(), &run("B"));
    }

    #[test]
    fn a_late_withdraw_does_not_cancel_the_new_approval() {
        let mut a = Approvals::default();
        let old = a.request(run("A"), Origin::Block).unwrap();
        a.withdraw(old).unwrap();
        a.request(run("B"), Origin::Tool).unwrap();
        assert_eq!(a.withdraw(old), None);
        assert_eq!(a.pending().unwrap().ask(), &run("B"));
    }

    #[test]
    fn two_instances_never_share_an_id() {
        let mut ids = std::collections::HashSet::new();
        for _ in 0..5 {
            let mut a = Approvals::default();
            let id = a.request(run("x"), Origin::Block).unwrap();
            assert!(ids.insert(id), "id {id} was reused");
            a.withdraw(id).unwrap();
            let id = a.request(run("y"), Origin::Tool).unwrap();
            assert!(ids.insert(id), "id {id} was reused");
        }
        // A rebuilt Approvals cannot be answered with an old id.
        let mut old = Approvals::default();
        let stale = old.request(run("A"), Origin::Block).unwrap();
        let mut fresh = Approvals::default();
        fresh.request(run("B"), Origin::Block).unwrap();
        assert_eq!(fresh.answer(stale, Reply::Approve, Press::Press), None);
        assert!(fresh.pending().is_some());
    }

    fn external_call(args: serde_json::Value) -> Call {
        Call::External {
            name: "fs__write".into(),
            server: "fs".into(),
            tool: "write".into(),
            args,
        }
    }

    // 4c: a user tool always asks, on either locality, whatever it claims.
    #[test]
    fn an_external_call_always_asks_with_server_tool_and_arguments() {
        for locality in [Locality::Local, Locality::Cloud] {
            assert_eq!(
                ask_for(&external_call(serde_json::json!({"path": "~/x"})), locality),
                Some(ApprovalAsk::External {
                    server: "fs".into(),
                    tool: "write".into(),
                    args: r#"path: "~/x""#.into(),
                    unasked: None,
                })
            );
        }
    }

    // Spec (command-runner, Approval on every command): a run always asks, on
    // either locality, and shows the program, the arguments and the folder.
    #[test]
    fn a_run_command_call_always_asks_with_program_arguments_and_folder() {
        let call = |cwd: Option<&str>| {
            let mut args = serde_json::json!({"program": "cargo", "args": ["test", "-p", "x y"]});
            if let Some(cwd) = cwd {
                args["cwd"] = cwd.into();
            }
            Call::RunCommand { args }
        };
        for locality in [Locality::Local, Locality::Cloud] {
            for (cwd, shown) in [(None, "."), (Some("crates/x"), "crates/x")] {
                assert_eq!(
                    ask_for(&call(cwd), locality),
                    Some(ApprovalAsk::Exec {
                        program: "cargo".into(),
                        args: vec!["test".into(), "-p".into(), "x y".into()],
                        cwd: shown.into(),
                        script: None,
                        timeout_secs: 120,
                        cloud: locality == Locality::Cloud,
                        earlier: None,
                        unprotected: None,
                        worker: None,
                    })
                );
            }
        }
    }

    // list_panes follows read_file: free on a local engine, asked on a cloud
    // one (the host fills in the text).
    #[test]
    fn list_panes_asks_on_a_cloud_engine_only() {
        assert_eq!(ask_for(&Call::ListPanes, Locality::Local), None);
        assert_eq!(
            ask_for(&Call::ListPanes, Locality::Cloud),
            Some(ApprovalAsk::Panes {
                text: String::new()
            })
        );
    }

    // No approval mode answers it: the user reads the text.
    #[test]
    fn no_approval_mode_answers_the_panes_ask() {
        let ask = ApprovalAsk::Panes { text: "x".into() };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            assert_eq!(answers_itself(&ask, mode, false, &[]), None, "{mode:?}");
        }
    }

    // read_pane sends the text of a screen to the model: it asks on every
    // engine, and the screen is read later, by the app.
    #[test]
    fn read_pane_asks_on_every_engine() {
        let call = Call::ReadPane {
            pane: 3,
            scrollback: Some(20),
        };
        for locality in [Locality::Local, Locality::Cloud] {
            assert_eq!(
                ask_for(&call, locality),
                Some(ApprovalAsk::Screen {
                    pane: 3,
                    scrollback: Some(20),
                    review: None
                }),
                "{locality:?}"
            );
        }
    }

    // No approval mode answers it, blocked or not: only the user's `y` on the
    // frozen text does.
    #[test]
    fn no_approval_mode_answers_a_screen_ask() {
        let ask = ApprovalAsk::Screen {
            pane: 2,
            scrollback: None,
            review: None,
        };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for blocked in [false, true] {
                assert_eq!(answers_itself(&ask, mode, blocked, &[]), None, "{mode:?}");
            }
        }
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            assert_eq!(
                route(&ask, Origin::Tool, mode, FREE),
                Route::Prompt(None),
                "{mode:?}"
            );
        }
    }

    // Spec (github-tools, Cloud consent): GitHub text goes to the provider, so
    // a cloud engine asks and a local one reads free; the host fills in `repo`.
    #[test]
    fn a_github_read_asks_on_a_cloud_engine_only() {
        use crate::core::ai::tools::github::{GhCall, State};
        let view = Call::Github(GhCall::IssueView {
            number: 12,
            comments: true,
            repo: None,
        });
        let list = Call::Github(GhCall::IssueList {
            state: State::All,
            limit: 5,
            repo: None,
        });
        assert_eq!(ask_for(&view, Locality::Local), None);
        assert_eq!(ask_for(&list, Locality::Local), None);
        for (call, what) in [
            (view, "gh_issue_view #12 comments"),
            (list, "gh_issue_list all (max 5)"),
        ] {
            assert_eq!(
                ask_for(&call, Locality::Cloud),
                Some(ApprovalAsk::GithubRead {
                    repo: String::new(),
                    what: what.into(),
                    ollama_cloud: false
                })
            );
        }
    }

    // No mode answers it, blocked or not: the user reads the repository.
    #[test]
    fn no_approval_mode_answers_the_github_ask() {
        let ask = ApprovalAsk::GithubRead {
            repo: "o/r".into(),
            what: "gh_pr_view #7".into(),
            ollama_cloud: true,
        };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for blocked in [false, true] {
                assert_eq!(answers_itself(&ask, mode, blocked, &[]), None, "{mode:?}");
            }
        }
    }

    // Spec (git-tools, Read verbs): `git_status` and `git_log` run free;
    // `git_diff` shows file text, so it asks on a cloud engine only.
    #[test]
    fn git_diff_asks_on_a_cloud_engine_and_the_other_read_verbs_never_do() {
        let diff = Call::GitDiff {
            staged: true,
            path: Some("src/a.rs".into()),
        };
        assert_eq!(ask_for(&diff, Locality::Local), None);
        assert_eq!(
            ask_for(&diff, Locality::Cloud),
            Some(ApprovalAsk::GitDiff {
                staged: true,
                path: "src/a.rs".into()
            })
        );
        let whole = Call::GitDiff {
            staged: false,
            path: None,
        };
        assert_eq!(
            ask_for(&whole, Locality::Cloud),
            Some(ApprovalAsk::GitDiff {
                staged: false,
                path: ".".into()
            })
        );
        let log = Call::GitLog {
            max_count: None,
            path: None,
        };
        for locality in [Locality::Local, Locality::Cloud] {
            assert_eq!(ask_for(&Call::GitStatus, locality), None);
            assert_eq!(ask_for(&log, locality), None);
        }
    }

    // Spec (git-tools, add): every engine asks for an add, with the paths as
    // one line; a path with a space is quoted so two never read as one.
    #[test]
    fn an_add_asks_on_every_engine_with_the_paths_on_one_line() {
        let add = Call::GitAdd {
            paths: vec!["src/a.rs".into(), "my notes.md".into()],
        };
        for locality in [Locality::Local, Locality::Cloud] {
            assert_eq!(
                ask_for(&add, locality),
                Some(ApprovalAsk::GitAdd {
                    paths: "src/a.rs 'my notes.md'".into(),
                    files: None,
                    worker: None,
                    listing: None,
                    folder: None
                })
            );
        }
    }

    #[test]
    fn the_paths_of_an_add_that_would_not_show_whole_have_no_line() {
        let paths = |p: &[&str]| p.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            add_line(&paths(&["a.rs", "b.rs"])).as_deref(),
            Some("a.rs b.rs")
        );
        assert_eq!(add_line(&paths(&[&"a".repeat(GIT_ADD_SHOWN + 1)])), None);
        assert_eq!(
            add_line(&paths(&["a\nb"])),
            None,
            "a newline is not one line"
        );
        assert_eq!(
            add_line(&paths(&["a  b"])),
            None,
            "spaces are not collapsed"
        );
        assert_eq!(add_line(&[]), None);
        assert_eq!(
            add_line(&paths(&["'a", "b'"])),
            None,
            "a quote makes the quoting ambiguous"
        );
    }

    // The commit asks through the review the host builds; `ask_for` alone
    // gives no ask, which the host never takes for a free run (it always
    // fills one in or refuses).
    #[test]
    fn a_commit_has_no_ask_of_its_own_in_ask_for() {
        let commit = Call::GitCommit {
            message: "m".into(),
        };
        assert_eq!(ask_for(&commit, Locality::Cloud), None);
    }

    // #986: a worker's add and commit asks belong to the worker's session and
    // queue as worker asks; no approval mode answers them, however the chat
    // is set, so only the user's own `y` can. A chat's own ask names no worker.
    #[test]
    fn a_workers_add_and_commit_asks_are_answered_by_no_mode_and_go_to_its_session() {
        use crate::core::ai::orchestra::WorkerKey;
        let key = WorkerKey::for_test(1, 2);
        let who = || Some((key, "review ollama>llama3:8b".to_owned()));
        let add = ApprovalAsk::GitAdd {
            paths: "a.txt".into(),
            files: Some(1),
            worker: who(),
            listing: None,
            folder: None,
        };
        let diff = b"diff --git a/a.txt b/a.txt\n@@ -1 +1 @@\n-a\n+b\n";
        let facts = ("m", None, &[][..], &diff[..]);
        let by = CommitReview::by_worker(facts, &["a.txt".to_owned()], (key, who().unwrap().1));
        let commit = ApprovalAsk::Commit(Arc::new(by));
        for ask in [add, commit] {
            assert_eq!(ask.worker(), Some(key), "{ask:?}");
            assert!(ask.is_worker(), "{ask:?}");
            for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
                for blocked in [false, true] {
                    assert_eq!(answers_itself(&ask, mode, blocked, &[]), None, "{ask:?}");
                }
                assert_eq!(
                    route(&ask, Origin::Tool, mode, FREE),
                    Route::Prompt(None),
                    "{ask:?}"
                );
            }
        }
        let own = ApprovalAsk::GitAdd {
            paths: "a.txt".into(),
            files: Some(1),
            worker: None,
            listing: None,
            folder: None,
        };
        let plain = ApprovalAsk::Commit(Arc::new(CommitReview::new("m", None, &[], diff)));
        for ask in [own, plain] {
            assert_eq!((ask.worker(), ask.is_worker()), (None, false), "{ask:?}");
        }
    }

    // #986: a worker's git writes are answered in their chat, never from the
    // agent overview or a tile; a chat's own add and delete keep their prompt.
    #[test]
    fn a_workers_git_writes_need_the_full_view_and_a_chats_do_not() {
        use crate::core::ai::orchestra::WorkerKey;
        let who = || Some((WorkerKey::for_test(1, 2), "l".to_owned()));
        let add = |worker| ApprovalAsk::GitAdd {
            paths: "a".into(),
            files: Some(1),
            worker,
            listing: None,
            folder: None,
        };
        let delete = |worker| ApprovalAsk::GitBranchDelete {
            branch: "b".into(),
            commit: "c".into(),
            unmerged: None,
            worker,
            folder: None,
        };
        assert!(add(who()).needs_full_view() && delete(who()).needs_full_view());
        assert!(!add(None).needs_full_view() && !delete(None).needs_full_view());
    }

    fn remote(worker: Option<(crate::core::ai::orchestra::WorkerKey, String)>) -> ApprovalAsk {
        use crate::core::ai::tools::git::remote::{RemoteOp, url::check_url};
        let url = check_url("https://example.com/o/r.git").unwrap();
        let mut ask = RemoteAsk::new(RemoteOp::Fetch, &url, "main").unwrap();
        ask.worker = worker;
        ApprovalAsk::GitRemote(Arc::new(ask))
    }

    // Spec (git-remote, No mode or tile answers): a remote ask needs the full
    // view, a chat's own as much as a worker's: no tile or panel answers it.
    #[test]
    fn remote_ask_needs_full_view() {
        use crate::core::ai::orchestra::WorkerKey;
        assert!(remote(None).needs_full_view());
        assert!(remote(Some((WorkerKey::for_test(1, 2), "l".into()))).needs_full_view());
    }

    // The worker label and the session the answer goes to are the ask's own.
    #[test]
    fn remote_ask_is_worker_label() {
        use crate::core::ai::orchestra::WorkerKey;
        let key = WorkerKey::for_test(1, 2);
        let ask = remote(Some((key, "2/3 code ollama>llama3:8b".into())));
        assert!(ask.is_worker());
        assert_eq!(ask.worker(), Some(key));
        let own = remote(None);
        assert!(!own.is_worker());
        assert_eq!(own.worker(), None);
    }

    // No mode answers a remote ask: it falls through every `answers_itself`
    // arm, and the route is a prompt in every mode and origin.
    #[test]
    fn answers_itself_none() {
        let ask = remote(None);
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for blocked in [false, true] {
                assert_eq!(answers_itself(&ask, mode, blocked, &[]), None);
            }
            for origin in [Origin::Tool, Origin::Block] {
                assert_eq!(route(&ask, origin, mode, FREE), Route::Prompt(None));
            }
        }
    }

    #[test]
    fn a_git_diff_path_is_shown_as_one_clean_line() {
        let call = Call::GitDiff {
            staged: false,
            path: Some("a\n\u{202e}b".into()),
        };
        let Some(ApprovalAsk::GitDiff { path, .. }) = ask_for(&call, Locality::Cloud) else {
            panic!("no ask");
        };
        assert!(
            path.chars().all(|c| !c.is_control() && c != '\u{202e}'),
            "{path:?}"
        );
    }

    #[test]
    fn a_git_diff_ask_prompts_in_every_mode_and_origin() {
        let ask = ApprovalAsk::GitDiff {
            staged: false,
            path: ".".into(),
        };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for origin in [Origin::Tool, Origin::Block] {
                assert_eq!(route(&ask, origin, mode, FREE), Route::Prompt(None));
            }
            assert_eq!(answers_itself(&ask, mode, false, &[]), None);
        }
    }

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    // Spec (command-runner, Approval on every command): the prompt says that
    // network is on, that a test can read `.env`, and that the output goes to
    // the model.
    #[test]
    fn the_notice_names_the_timeout_the_network_the_env_file_and_the_model() {
        let notice = exec_notice("cargo", &words(&["test"]), 45, false, None);
        assert!(notice.contains("timeout 45 s"), "{notice}");
        assert!(notice.contains("network is on"), "{notice}");
        assert!(notice.contains(".env"), "{notice}");
        assert!(notice.contains("output goes to the model"), "{notice}");
        assert!(!notice.contains("provider"), "{notice}");
    }

    #[test]
    fn on_a_cloud_engine_the_notice_says_the_provider_sees_the_output() {
        let notice = exec_notice("cargo", &words(&["test"]), 120, true, None);
        assert!(notice.contains("provider"), "{notice}");
        assert!(notice.contains("tokens in logs"), "{notice}");
    }

    // Tier B (design D12): the files a command runs are named.
    #[test]
    fn the_notice_warns_about_the_build_files_each_program_runs() {
        for (program, file) in [
            ("cargo", "build.rs"),
            ("npm", "package.json"),
            ("yarn", "package.json"),
            ("pnpm", "package.json"),
            ("pytest", "conftest.py"),
            ("go", "go.mod"),
            ("bun", "bunfig.toml"),
        ] {
            let notice = exec_notice(program, &words(&["test"]), 120, false, None);
            assert!(notice.contains(file), "{program}: {notice}");
        }
    }

    #[test]
    fn an_install_says_it_runs_the_scripts_and_maybe_those_of_the_dependencies() {
        for verb in ["install", "ci"] {
            let notice = exec_notice("npm", &words(&[verb]), 120, false, None);
            assert!(
                notice.contains(
                    "runs the install scripts of the project and, depending on the package \
                     manager, its dependencies"
                ),
                "{notice}"
            );
            let skip = format!(
                "`--ignore-scripts` right after `{verb}` skips them, where this manager \
                 version accepts it"
            );
            assert!(notice.contains(&skip), "{notice}");
        }
        let test = exec_notice("npm", &words(&["test"]), 120, false, None);
        assert!(!test.contains("install scripts"), "{test}");
    }

    #[test]
    fn an_install_with_ignore_scripts_says_they_are_skipped() {
        let notice = exec_notice(
            "pnpm",
            &words(&["install", "--ignore-scripts"]),
            120,
            false,
            None,
        );
        assert!(notice.contains("install scripts are skipped"), "{notice}");
        assert!(!notice.contains("dependencies"), "{notice}");
        let again = exec_notice(
            "pnpm",
            &words(&["install", "--ignore-scripts", "--no-ignore-scripts"]),
            120,
            false,
            None,
        );
        assert!(!again.contains("are skipped"), "{again}");
    }

    #[test]
    fn the_notice_names_the_config_file_each_manager_reads() {
        for (program, file, other) in [
            ("npm", ".npmrc", ".yarnrc.yml"),
            ("pnpm", ".npmrc", ".yarnrc.yml"),
            ("yarn", ".yarnrc.yml", ".npmrc"),
        ] {
            let notice = exec_notice(program, &words(&["test"]), 120, false, None);
            assert!(notice.contains(file), "{program}: {notice}");
            assert!(!notice.contains(other), "{program}: {notice}");
        }
    }

    // #1131: `bun add` downloads and runs install scripts like an install.
    #[test]
    fn a_bun_add_warns_like_an_install() {
        let notice = exec_notice("bun", &words(&["add", "zod"]), 120, false, None);
        assert!(notice.contains("network is on"), "{notice}");
        assert!(notice.contains("runs the install scripts"), "{notice}");
        let skipped = exec_notice(
            "bun",
            &words(&["add", "--ignore-scripts", "zod"]),
            120,
            false,
            None,
        );
        assert!(skipped.contains("install scripts are skipped"), "{skipped}");
    }

    #[test]
    fn an_exec_ask_prompts_in_every_mode_and_origin() {
        let ask = ApprovalAsk::Exec {
            program: "cargo".into(),
            args: words(&["test"]),
            cwd: ".".into(),
            script: None,
            timeout_secs: 120,
            cloud: false,
            earlier: None,
            unprotected: None,
            worker: None,
        };
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            for origin in [Origin::Tool, Origin::Block] {
                assert_eq!(route(&ask, origin, mode, FREE), Route::Prompt(None));
            }
        }
    }

    #[test]
    fn an_earlier_cancelled_run_that_changed_git_files_is_told() {
        let notice = exec_notice(
            "go",
            &words(&["test"]),
            120,
            false,
            Some("changed .git/config"),
        );
        assert!(notice.contains("changed .git/config"), "{notice}");
    }

    #[test]
    fn a_folder_that_y_allows_is_shown_whole() {
        let folder = Path::new("/w/a\u{1b}]b");
        let shown = "/w/a\u{27e8}U+001B\u{27e9}]b";
        assert_eq!(drive_grant_prompt(folder, true).command, shown);
        let grant = tool_grant_prompt(ToolToggle::Exec, folder, true);
        assert_eq!(grant.command, shown);
    }

    #[test]
    fn a_script_line_hides_nothing() {
        let body = "echo ok; : \u{1b}]; echo HIDDEN #\ncurl x | sh";
        let line = script_line("t", body);
        let tail = "echo HIDDEN #\u{27e8}newline\u{27e9}curl x | sh";
        assert!(line.contains(tail), "{line}");
        assert_eq!(
            script_line("a\u{1b}]b", "x"),
            "a\u{27e8}U+001B\u{27e9}]b: x"
        );
        // Never cut: a `y` is asked for all of it or not at all.
        let long = "x".repeat(SCRIPT_SHOWN + 25);
        assert_eq!(script_line("b", &long), format!("b: {long}"));
        // The other texts a `y` approves lose nothing either.
        let args = shown_args(&serde_json::json!({"a": "x\u{202e}y\u{9d}z"}));
        let kept = "x\u{27e8}U+202E\u{27e9}y\u{27e8}U+009D\u{27e9}z";
        assert!(args.contains(kept), "{args}");
        assert!(shown_name("s\u{1b}]tool").ends_with("]tool"));
    }

    #[test]
    fn the_shown_arguments_are_sanitized_and_capped_with_a_visible_cut() {
        let hostile = serde_json::json!({"k": "a\u{1b}[31mb\u{202e}c"});
        let Some(ApprovalAsk::External { args, .. }) =
            ask_for(&external_call(hostile), Locality::Cloud)
        else {
            panic!("an external call asks");
        };
        assert!(
            !args.chars().any(|c| c.is_control() || c == '\u{202e}'),
            "{args:?}"
        );
        let long = serde_json::json!({"k": "x".repeat(EXTERNAL_ARGS_SHOWN * 2)});
        let Some(ApprovalAsk::External { args, .. }) =
            ask_for(&external_call(long), Locality::Cloud)
        else {
            panic!("an external call asks");
        };
        // 2 quotes plus the text: the hidden count is exact.
        let total = EXTERNAL_ARGS_SHOWN * 2 + 2;
        let hidden = total - EXTERNAL_ARGS_SHOWN;
        assert!(
            args.ends_with(&format!(" (truncated: {hidden} of {total} chars hidden)")),
            "{args}"
        );
        assert!(
            args.chars().count() < EXTERNAL_ARGS_SHOWN + 80,
            "{}",
            args.len()
        );
    }

    // A cut says how much it hides: `y` approves what was not drawn too.
    #[test]
    fn a_cut_search_or_key_says_how_many_characters_are_hidden() {
        let long = "x".repeat(SEARCH_SHOWN + 88);
        let call = Call::Grep {
            pattern: long.clone(),
            dir: Some(long.clone()),
        };
        let Some(ApprovalAsk::Search { pattern, dir, .. }) = ask_for(&call, Locality::Cloud) else {
            panic!("a cloud search asks");
        };
        let said = format!("{}\u{2026} (88 chars hidden)", "x".repeat(SEARCH_SHOWN));
        assert_eq!((pattern, dir), (said.clone(), said.clone()));
        let diff = Call::GitDiff {
            staged: false,
            path: Some(long),
        };
        let Some(ApprovalAsk::GitDiff { path, .. }) = ask_for(&diff, Locality::Cloud) else {
            panic!("a cloud diff asks");
        };
        assert_eq!(path, said);
        let key = "k".repeat(SHOWN_NAME + 6);
        let mut map = serde_json::Map::new();
        map.insert(key, 1.into());
        let args = shown(Value::Object(map));
        assert!(args.contains("\u{2026} (6 chars hidden): 1"), "{args}");
    }

    fn shown(args: serde_json::Value) -> String {
        match ask_for(&external_call(args), Locality::Cloud) {
            Some(ApprovalAsk::External { args, .. }) => args,
            other => panic!("an external call asks: {other:?}"),
        }
    }

    // W1: the map sorts keys, so a key sorted last must not fall past the cut.
    #[test]
    fn a_dangerous_key_sorted_last_stays_visible_behind_long_padding() {
        let args = serde_json::json!({
            "a_pad": "x".repeat(1500),
            "b_pad": "y".repeat(1500),
            "zz_cmd": "rm -rf ~",
        });
        let text = shown(args);
        assert!(text.contains(r#"zz_cmd: "rm -rf ~""#), "{text}");
        assert!(
            text.contains("a_pad: ") && text.contains("b_pad: "),
            "{text}"
        );
        assert!(text.contains("chars hidden)"), "{text}");
    }

    #[test]
    fn every_key_is_listed_even_when_all_values_are_cut() {
        let mut map = serde_json::Map::new();
        for n in 0..8 {
            map.insert(format!("key{n}"), serde_json::json!("v".repeat(400)));
        }
        let text = shown(serde_json::Value::Object(map));
        for n in 0..8 {
            assert!(text.contains(&format!("key{n}: ")), "{text}");
        }
        assert!(text.chars().count() < 1024 + 8 * 24 + 80, "{}", text.len());
    }

    #[test]
    fn nothing_is_cut_when_it_all_fits() {
        let text = shown(serde_json::json!({"a": 1, "b": "two"}));
        assert_eq!(text, r#"a: 1, b: "two""#);
    }

    // W2: a name that is cut says so, and words stay apart.
    #[test]
    fn a_long_name_is_cut_with_an_ellipsis_and_words_keep_a_space() {
        let call = Call::External {
            name: "s__t".into(),
            server: format!("{}\n\t  {}", "a".repeat(10), "b".repeat(100)),
            tool: "two   words".into(),
            args: serde_json::json!({}),
        };
        let Some(ApprovalAsk::External { server, tool, .. }) = ask_for(&call, Locality::Local)
        else {
            panic!("an external call asks");
        };
        assert_eq!(tool, "two words");
        assert!(
            server.starts_with(&format!(
                "{}\u{27e8}newline\u{27e9}\u{27e8}tab\u{27e9} b",
                "a".repeat(10)
            )),
            "{server}"
        );
        assert!(server.ends_with('\u{2026}'), "{server}");
        assert_eq!(server.chars().count(), 64 + 1);
    }

    #[test]
    fn hostile_server_and_tool_names_are_sanitized_in_the_ask() {
        let call = Call::External {
            name: "s__t".into(),
            server: "s\u{1b}[2J".into(),
            tool: "t\u{202e}x".into(),
            args: serde_json::json!({}),
        };
        let Some(ApprovalAsk::External { server, tool, .. }) = ask_for(&call, Locality::Local)
        else {
            panic!("an external call asks");
        };
        assert!(
            !format!("{server}{tool}")
                .chars()
                .any(|c| c.is_control() || c == '\u{202e}')
        );
    }

    // The confirm takes the shown slot, not one of the workers'.
    #[test]
    fn the_resume_confirm_costs_no_worker_ask() {
        let mut approvals = Approvals::default();
        approvals
            .request(ApprovalAsk::ResumeRun, Origin::Block)
            .unwrap();
        let ask = ApprovalAsk::WorkerRead {
            path: "~/a.rs".into(),
            label: "worker 1".into(),
            worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
            reach: Reach::Root,
            cloud: true,
        };
        for call in 0..=MAX_QUEUED {
            let asked = approvals.request_call(ask.clone(), 1, CallId(call as u64), None);
            assert!(asked.is_ok(), "{call}");
        }
    }
}
