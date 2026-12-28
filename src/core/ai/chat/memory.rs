//! What a chat knows about engram: whether its project is known, the note
//! editor, the session of the conversation and the notes it saved. Pure.
//!
//! The app asks the memory worker and the store thread; the answers are
//! recorded here so that every decision (what to link, what to end) is a
//! plain function of this state.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use super::{
    ChatState, Entry, Phase,
    note::{NOTHING_TO_SAVE, NoteEditor},
    yank,
};
use crate::core::ai::memory::{
    context::ContextBlock,
    local::{
        note::Origin,
        port::{Others, Root},
        screen::Loaded,
    },
    port::{Reason, SaveId},
    reply::ProjectError,
};

/// The longest end-of-session summary, in characters.
pub const END_SUMMARY_CAP: usize = 1000;
/// How long a view waits for a memory reply (project, context or a save)
/// before it gives up. The worker can lose a reply when its reply channel is
/// full, so no wait is unbounded: a health probe (300 ms) and a read (800 ms)
/// behind a few 2 s writes fit in it.
pub const MEMORY_WAIT: Duration = Duration::from_secs(5);
/// Text of `Memory is not ready` when the project reply was not understood.
const UNEXPECTED_REPLY: &str = "engram sent an unexpected reply";

/// The memory line at the top of the transcript: how many notes the model was
/// given, and the text it was given (shown when the line is unfolded).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MemoryLine {
    pub(super) text: String,
    pub(super) notes: usize,
    pub(super) expanded: bool,
}

impl MemoryLine {
    /// The injected block, as sent.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The notes the block holds.
    pub fn notes(&self) -> usize {
        self.notes
    }

    pub fn expanded(&self) -> bool {
        self.expanded
    }

    /// The folded or unfolded head: `▸ memory (3 notes)` / `▾ memory (1 note)`.
    pub fn head(&self) -> String {
        let glyph = if self.expanded { '▾' } else { '▸' };
        let noun = if self.notes == 1 { "note" } else { "notes" };
        format!("{glyph} memory ({} {noun})", self.notes)
    }
}

/// The system line for a project that cannot be used. A directory that is not
/// a git project has none: it is not a failure, and the memory keys say it
/// when asked.
pub fn project_error_line(error: &ProjectError) -> Option<String> {
    match error {
        ProjectError::NotGit => None,
        ProjectError::Invalid => Some(format!("memory unavailable: {UNEXPECTED_REPLY}")),
        ProjectError::Status(status) => {
            Some(format!("memory unavailable: {}", error_status(*status)))
        }
    }
}

/// The reason of an error status, the same words a failed call gets.
fn error_status(status: u16) -> String {
    format!("engram error (HTTP {status})")
}

/// What the statusline says about memory over a focused chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemBadge {
    /// The project is known.
    Ready,
    /// The project is being asked for, or not asked yet.
    Checking,
    /// Memory cannot be used for this chat.
    Unavailable,
}

/// Where the one context request of a view is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fetch {
    /// Not asked yet.
    Idle,
    /// Asked, no answer yet.
    Pending,
    /// Answered, or given up on.
    Done,
}

/// Whether the chat's engram project is known.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Readiness {
    /// Nothing asked yet.
    Unknown,
    /// The project was asked; `want_note` opens the note editor when it comes.
    Resolving { want_note: bool },
    /// The project of the chat's directory.
    Ready(String),
    /// Memory cannot be used; the reason is already shown text.
    Unavailable(String),
}

/// The engram session of a conversation and the project it was registered
/// with (engram rejects a save under another project).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SessionRef {
    pub id: String,
    pub project: String,
}

/// A note this conversation saved.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SavedNote {
    pub project: String,
    pub topic_key: String,
    pub observation_id: i64,
    pub title: String,
    /// Whether its link row was handed to the store.
    linked: bool,
}

/// A save sent to the worker whose answer has not come. A reply names its
/// save by `id`: matching by queue order would hand the answer of one save to
/// another when a later save is refused at once (queue full) while an earlier
/// one is still queued.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PendingSave {
    /// The token the save carries and its reply echoes.
    pub id: SaveId,
    /// The project the save was sent under: the note is recorded and linked
    /// under exactly this one.
    pub project: String,
    /// Which editor sent it (see `ChatMemory::editors`).
    editor: u64,
    /// When it was sent: the answer is awaited for `MEMORY_WAIT`.
    since: Instant,
    /// Sent by the app, not by the user (the rolling summary): its answer
    /// adds no transcript line and a failure says nothing.
    pub quiet: bool,
}

/// The waits that ran out (see `ChatState::expire_waits`).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Expired {
    /// The project request, with whether a note editor was waiting on it.
    pub resolve: Option<bool>,
    /// The context request.
    pub context: bool,
    /// The saves that got no answer.
    pub saves: Vec<PendingSave>,
    /// The notes a send waited for after a repository was found.
    pub notes: bool,
}

/// The memory slot of a chat.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ChatMemory {
    readiness: Readiness,
    session: Option<SessionRef>,
    /// Whether the session link was handed to the store (or came from it).
    session_linked: bool,
    notes: Vec<SavedNote>,
    /// The database id of the conversation, once the store created it.
    conversation: Option<i64>,
    /// When the store created that conversation in this run. `None` for one
    /// resumed: it names no lifetime this run knows from message 0.
    born: Option<i64>,
    link_warned: bool,
    ended: bool,
    pending_saves: Vec<PendingSave>,
    /// The last save token handed out.
    saves_sent: u64,
    /// How many note editors this chat opened: the number of the open one.
    editors: u64,
    /// The block the next turns carry, once the context reply arrived.
    pub(super) injected: Option<ContextBlock>,
    context: Fetch,
    /// When the project request was sent, while it awaits its answer.
    resolving_since: Option<Instant>,
    /// When the context request was sent, while it awaits its answer.
    context_since: Option<Instant>,
    /// The `memory unavailable` line was shown for this view.
    degraded: bool,
    /// Bumped when the chat folder changes: a project or context reply from
    /// an older epoch belongs to the old folder and is ignored.
    pub(super) epoch: u32,
    /// Save tokens up to this one were sent under an older folder: their
    /// answers are ignored.
    save_floor: u64,
    /// The next session link replaces the stored one: the project changed.
    relink: bool,
    /// Where the local notes of this chat's project are, once the load
    /// answered; `None` outside a git repository or before the answer.
    pub(super) local_root: Option<Root>,
    /// The notes of the project after the load screen.
    pub(super) local_notes: Vec<Loaded>,
    /// The load of the project notes answered (or needs no answer).
    pub(super) local_loaded: bool,
    /// The load failed: the thread could not read the notes.
    pub(super) local_failed: bool,
    /// The notes made elsewhere: the answer about them, the ones trusted and
    /// the ones still unused, as read from disk.
    pub(super) local_others: Others,
    /// The nonce of the load and the last turn's injection.
    pub(super) local: super::local_memory::LocalMemory,
    /// How many notes the model asked to save: in the latest turn and in the
    /// chat. Kept across a change of folder.
    pub(super) model_notes: super::local_memory::ModelNotes,
    /// Model notes that may contradict a saved one, each waiting for the
    /// user's answer; the first is the one asked.
    pub(super) note_questions: std::collections::VecDeque<super::local_memory::NoteQuestion>,
    /// The topic the local summary note of this chat is upserted under.
    local_topic: Option<String>,
    /// An approved summary was sent to the local store: a rolling one must
    /// not replace it.
    local_approved: bool,
    /// A rolling compaction summary was sent to the local store: the digest
    /// never replaces it (D7).
    local_rolled: bool,
    /// The latest summary that found no root yet, and whether it was approved.
    local_pending: Option<(String, bool)>,
    /// Lines about a save in flight, shown when its answer arrives.
    local_lines: Vec<String>,
    /// What the looks at the folder said about a repository (#1085), never
    /// the memory.
    repo: RepoWatch,
}

/// What a chat knows about a repository in its folder.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
enum RepoWatch {
    /// Nothing to look for: a repository was found, or no look answered yet.
    #[default]
    Unknown,
    /// The look made when the prompt was prepared could not tell: the next
    /// send looks again, as for `Absent`.
    Maybe,
    /// A look found no repository in the folder.
    Absent,
    /// A send waits for the look at this folder.
    Checking(PathBuf),
    /// A repository appeared: a send waits for the notes of the new load,
    /// asked at this instant.
    Refreshing(Instant),
}

/// What the answer of a look at the folder means for the chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RepoAnswer {
    /// Nobody waits for it, or it only told what the folder holds.
    Ignored,
    /// The send waited and the folder is not in a repository, or nothing
    /// could be told: it goes as the chat had it.
    NotFound,
    /// The send waited, the chat is idle and a repository exists now.
    Found,
}

impl ChatMemory {
    pub(super) fn new() -> Self {
        Self {
            readiness: Readiness::Unknown,
            session: None,
            session_linked: false,
            notes: Vec::new(),
            conversation: None,
            born: None,
            link_warned: false,
            ended: false,
            pending_saves: Vec::new(),
            saves_sent: 0,
            editors: 0,
            injected: None,
            context: Fetch::Idle,
            resolving_since: None,
            context_since: None,
            degraded: false,
            epoch: 0,
            relink: false,
            save_floor: 0,
            repo: RepoWatch::Unknown,
            local_root: None,
            local_notes: Vec::new(),
            local_loaded: false,
            local_failed: false,
            local_others: Others::default(),
            local: Default::default(),
            model_notes: Default::default(),
            note_questions: Default::default(),
            local_topic: None,
            local_approved: false,
            local_rolled: false,
            local_pending: None,
            local_lines: Vec::new(),
        }
    }

    pub(super) fn injected(&self) -> Option<&ContextBlock> {
        self.injected.as_ref()
    }
}

impl ChatState {
    /// Keeps what the load of the local memory found.
    pub fn set_local(&mut self, root: Option<Root>, notes: Vec<Loaded>) {
        self.end_notes_wait();
        self.memory.local.forget_refs();
        self.memory.local_root = root;
        self.memory.local_notes = notes;
    }

    /// A chat whose folder had no repository looks, before a send, whether
    /// one exists now: the folder to look at, and the send waits for it.
    pub fn begin_repo_check(&mut self) -> Option<PathBuf> {
        let cwd = self.origin_cwd()?.to_path_buf();
        matches!(self.memory.repo, RepoWatch::Absent | RepoWatch::Maybe).then(|| {
            self.memory.repo = RepoWatch::Checking(cwd.clone());
            cwd
        })
    }

    /// A repository was made in the folder: the next send looks for it, as
    /// for one made by hand.
    pub fn repo_created(&mut self) {
        if matches!(self.memory.repo, RepoWatch::Unknown | RepoWatch::Maybe) {
            self.memory.repo = RepoWatch::Absent;
        }
    }

    /// Whether a send waits for the look at the folder or for the new notes.
    pub fn repo_gate(&self) -> bool {
        matches!(
            self.memory.repo,
            RepoWatch::Checking(_) | RepoWatch::Refreshing(_)
        )
    }

    /// The look at `cwd` answered (`None`: it could not tell). It means
    /// something only for the folder the chat has. While a send waits for it,
    /// a repository found with the chat idle is `Found`; otherwise the send
    /// goes as it was and the look is left for the next one. Without a send
    /// waiting it only tells whether the folder has a repository.
    pub fn repo_answer(&mut self, cwd: &Path, found: Option<bool>) -> RepoAnswer {
        if self.origin_cwd() != Some(cwd) {
            return RepoAnswer::Ignored;
        }
        match &self.memory.repo {
            RepoWatch::Checking(asked) if asked == cwd => {
                let idle = self.phase() == Phase::Idle;
                self.memory.repo = RepoWatch::Absent;
                match found {
                    Some(true) if idle => RepoAnswer::Found,
                    _ => RepoAnswer::NotFound,
                }
            }
            RepoWatch::Unknown | RepoWatch::Maybe | RepoWatch::Absent => {
                // A look that could not tell changes nothing a chat knew.
                self.memory.repo = match (found, &self.memory.repo) {
                    (Some(false), _) | (None, RepoWatch::Absent) => RepoWatch::Absent,
                    (Some(true), _) => RepoWatch::Unknown,
                    (None, _) => RepoWatch::Maybe,
                };
                RepoAnswer::Ignored
            }
            _ => RepoAnswer::Ignored,
        }
    }

    /// A repository appeared in the folder: forgets what memory knew (as a
    /// change of folder does, the folder itself untouched) and drops the
    /// pinned prompt. Returns whether the prompt must be prepared now.
    pub fn refresh_for_repo(&mut self) -> bool {
        self.reset_memory_for_folder();
        self.invalidate_prompt()
    }

    /// The new load of the notes was asked at `now`: a send waits for its
    /// answer, up to `MEMORY_WAIT`.
    pub fn wait_for_notes(&mut self, now: Instant) {
        self.memory.repo = RepoWatch::Refreshing(now);
    }

    fn end_notes_wait(&mut self) {
        if matches!(self.memory.repo, RepoWatch::Refreshing(_)) {
            self.memory.repo = RepoWatch::Unknown;
        }
    }

    /// Says whether the load of the notes has answered: asking again clears it.
    pub fn set_local_loaded(&mut self, loaded: bool) {
        self.memory.local_loaded = loaded;
        self.memory.local_failed = false;
    }

    pub fn local_loaded(&self) -> bool {
        self.memory.local_loaded
    }

    /// The load that was waiting failed: the panel says so instead of loading.
    pub fn set_local_failed(&mut self) {
        self.end_notes_wait();
        self.memory.local_loaded = true;
        self.memory.local_failed = true;
    }

    pub fn local_approved(&self) -> bool {
        self.memory.local_approved
    }

    pub fn local_rolled(&self) -> bool {
        self.memory.local_rolled
    }

    pub fn mark_local_rolled(&mut self) {
        self.memory.local_rolled = true;
    }

    /// Whether the load of the local memory has not told its root yet.
    pub(super) fn memory_local_root_missing(&self) -> bool {
        self.memory.local_root.is_none()
    }

    pub fn mark_local_approved(&mut self) {
        self.memory.local_approved = true;
    }

    /// Keeps the summary that has nowhere to go yet; the latest wins, except
    /// that a rolling one never replaces an approved one.
    pub fn hold_local_summary(&mut self, text: &str, approved: bool) {
        let held_approved = self.memory.local_pending.as_ref().is_some_and(|p| p.1);
        if approved || !held_approved {
            self.memory.local_pending = Some((text.to_owned(), approved));
        }
    }

    /// A summary waits for the load of the local memory.
    pub fn local_summary_held(&self) -> bool {
        self.memory.local_pending.is_some()
    }

    pub fn take_local_summary(&mut self) -> Option<(String, bool)> {
        self.memory.local_pending.take()
    }

    pub fn queue_local_line(&mut self, line: String) {
        self.memory.local_lines.push(line);
    }

    pub fn take_local_lines(&mut self) -> Vec<String> {
        std::mem::take(&mut self.memory.local_lines)
    }

    pub fn local_root(&self) -> Option<&Root> {
        self.memory.local_root.as_ref()
    }

    pub fn local_notes(&self) -> &[Loaded] {
        &self.memory.local_notes
    }

    /// The topic of the local summary note: the conversation's key when it has
    /// one, otherwise one made from `fallback` and kept for the chat.
    pub fn local_summary_topic(&mut self, fallback: impl FnOnce() -> String) -> String {
        if let Some(key) = self.summary_key() {
            return key;
        }
        // A resumed chat has no key: it takes the newest summary topic of its
        // own conversation (`chat/<id>-`) among the notes loaded, so its
        // digest updates that note instead of adding another.
        let prefix = self.memory.conversation.map(|id| format!("chat/{id}-"));
        let reused = prefix.and_then(|prefix| {
            self.memory
                .local_notes
                .iter()
                .filter(|l| l.note.origin == Origin::Summary && !l.other)
                .filter(|l| {
                    l.note
                        .topic
                        .as_deref()
                        .is_some_and(|t| t.starts_with(&prefix))
                })
                .max_by_key(|l| l.note.updated)
                .and_then(|l| l.note.topic.clone())
        });
        self.memory
            .local_topic
            .get_or_insert_with(|| reused.unwrap_or_else(fallback))
            .clone()
    }

    pub fn readiness(&self) -> &Readiness {
        &self.memory.readiness
    }

    /// The statusline badge for this chat's memory.
    pub fn mem_badge(&self) -> MemBadge {
        match self.memory.readiness {
            Readiness::Ready(_) => MemBadge::Ready,
            Readiness::Unknown | Readiness::Resolving { .. } => MemBadge::Checking,
            Readiness::Unavailable(_) => MemBadge::Unavailable,
        }
    }

    /// The engram project, once it is known.
    pub fn project(&self) -> Option<&str> {
        match &self.memory.readiness {
            Readiness::Ready(project) => Some(project),
            _ => None,
        }
    }

    /// The project was asked for; `want_note` opens the editor on the answer.
    pub fn start_resolving(&mut self, want_note: bool) {
        self.start_resolving_at(want_note, Instant::now());
    }

    /// `start_resolving` with the clock injected: `now` starts the wait. Asking
    /// again while a request is out keeps the first start, so the wait never
    /// grows.
    pub fn start_resolving_at(&mut self, want_note: bool, now: Instant) {
        if !matches!(self.memory.readiness, Readiness::Resolving { .. }) {
            self.memory.resolving_since = Some(now);
        }
        self.memory.readiness = Readiness::Resolving { want_note };
    }

    /// Memory cannot be used for this chat, whatever it was waiting for.
    pub fn set_unavailable(&mut self, reason: &str) {
        self.memory.resolving_since = None;
        self.memory.readiness = Readiness::Unavailable(reason.to_owned());
    }

    /// The project reply. Returns whether the note editor was wanted.
    pub fn project_resolved(&mut self, result: Result<String, ProjectError>) -> bool {
        let want = self.take_want_note();
        self.memory.resolving_since = None;
        self.memory.readiness = match result {
            Ok(project) => Readiness::Ready(project),
            Err(ProjectError::NotGit) => Readiness::Unavailable(Reason::NotGit.text()),
            Err(ProjectError::Invalid) => Readiness::Unavailable(UNEXPECTED_REPLY.to_owned()),
            Err(ProjectError::Status(status)) => Readiness::Unavailable(error_status(status)),
        };
        want
    }

    /// Memory said it is unavailable while the project was asked. Returns
    /// whether the note editor was wanted. Ignored in any other state.
    pub fn memory_unavailable(&mut self, reason: &str) -> bool {
        if !matches!(self.memory.readiness, Readiness::Resolving { .. }) {
            return false;
        }
        let want = self.take_want_note();
        self.memory.resolving_since = None;
        self.memory.readiness = Readiness::Unavailable(reason.to_owned());
        want
    }

    fn take_want_note(&mut self) -> bool {
        matches!(
            self.memory.readiness,
            Readiness::Resolving { want_note: true }
        )
    }

    /// The context reply of the view: the block the turns sent from now on
    /// carry in their request. A turn already in flight keeps what it was
    /// sent with, and the block is never part of the history.
    pub fn inject_memory(&mut self, block: ContextBlock) {
        self.entries.retain(|e| !matches!(e, Entry::Memory(_)));
        // A block with no note (sessions only) is still sent, but there is
        // nothing to announce.
        if block.notes > 0 {
            self.entries.insert(
                0,
                Entry::Memory(MemoryLine {
                    text: block.text.clone(),
                    notes: block.notes,
                    expanded: false,
                }),
            );
        }
        self.memory.injected = Some(block);
        self.generation += 1;
    }

    /// `inject_memory` that keeps a scrolled view on the same content: the
    /// line appears above everything, and `width` and `height` are the
    /// transcript's.
    pub fn inject_memory_at(&mut self, block: ContextBlock, width: usize, height: usize) {
        let had = self.has_memory_line();
        let anchor = self.anchor(width, height);
        self.inject_memory(block);
        let has = self.has_memory_line();
        let anchor =
            anchor.map(|(entry, row)| ((entry + usize::from(has)) - usize::from(had), row));
        self.restore(anchor, width, height);
    }

    /// The chat became local only: what engram said goes to no turn.
    pub fn drop_engram_block(&mut self) {
        if self.memory.injected.take().is_some() {
            self.entries.retain(|e| !matches!(e, Entry::Memory(_)));
            self.generation += 1;
        }
    }

    /// Memory was turned off: the chat forgets its block and drops the line,
    /// and a context request still out is given up on (its late reply finds
    /// nobody waiting). `width` and `height` are the transcript's, to keep a
    /// scrolled view on the same content.
    pub fn clear_memory_at(&mut self, width: usize, height: usize) {
        // Memory off: what the user approved for engram goes too.
        self.approved_summary = None;
        if self.memory.injected.is_none()
            && !self.has_memory_line()
            && self.memory.context != Fetch::Pending
        {
            return;
        }
        let had = self.has_memory_line();
        let anchor = self.anchor(width, height);
        self.entries.retain(|e| !matches!(e, Entry::Memory(_)));
        self.memory.injected = None;
        if self.memory.context == Fetch::Pending {
            self.memory.context = Fetch::Done;
            self.memory.context_since = None;
        }
        self.generation += 1;
        let anchor = anchor.map(|(entry, row)| (entry.saturating_sub(usize::from(had)), row));
        self.restore(anchor, width, height);
    }

    /// Shows or hides the memory line for the block the chat holds, keeping a
    /// scrolled view on the same content: the line is shown only while the
    /// engine can carry the block. Nothing changes without a block or when the
    /// line is already as asked.
    pub fn show_memory_line_at(&mut self, show: bool, width: usize, height: usize) {
        let had = self.has_memory_line();
        if had == show {
            return;
        }
        let anchor = self.anchor(width, height);
        if show {
            let Some(block) = self.memory.injected.clone().filter(|b| b.notes > 0) else {
                return;
            };
            self.entries.insert(
                0,
                Entry::Memory(MemoryLine {
                    text: block.text,
                    notes: block.notes,
                    expanded: false,
                }),
            );
        } else {
            self.entries.retain(|e| !matches!(e, Entry::Memory(_)));
        }
        self.generation += 1;
        let has = self.has_memory_line();
        let anchor = anchor.map(|(entry, row)| {
            (
                (entry + usize::from(has)).saturating_sub(usize::from(had)),
                row,
            )
        });
        self.restore(anchor, width, height);
    }

    fn has_memory_line(&self) -> bool {
        self.entries.iter().any(|e| matches!(e, Entry::Memory(_)))
    }

    /// Unfolds or folds the memory line. False when there is none.
    pub fn toggle_memory(&mut self) -> bool {
        let line = self.entries.iter_mut().find_map(|e| match e {
            Entry::Memory(line) => Some(line),
            _ => None,
        });
        let Some(line) = line else {
            return false;
        };
        line.expanded = !line.expanded;
        self.generation += 1;
        true
    }

    /// `toggle_memory` that keeps a scrolled view on the same content.
    pub fn toggle_memory_at(&mut self, width: usize, height: usize) -> bool {
        let anchor = self.anchor(width, height);
        let changed = self.toggle_memory();
        if changed {
            self.restore(anchor, width, height);
        }
        changed
    }

    /// The view is about to ask for its context. True the first time only: a
    /// view makes one context request.
    pub fn start_context(&mut self) -> bool {
        self.start_context_at(Instant::now())
    }

    /// `start_context` with the clock injected: `now` starts the wait.
    pub fn start_context_at(&mut self, now: Instant) -> bool {
        if self.memory.context != Fetch::Idle {
            return false;
        }
        self.memory.context = Fetch::Pending;
        self.memory.context_since = Some(now);
        true
    }

    /// The context request was answered, or given up on. False when none was
    /// pending: a reply nobody awaits is to be ignored.
    pub fn finish_context(&mut self) -> bool {
        if self.memory.context != Fetch::Pending {
            return false;
        }
        self.memory.context = Fetch::Done;
        self.memory.context_since = None;
        true
    }

    /// Whether the context request has no answer yet.
    pub fn context_pending(&self) -> bool {
        self.memory.context == Fetch::Pending
    }

    /// Shows the `memory unavailable` system line, once per view. Returns
    /// whether it was added.
    pub fn degrade_once(&mut self, line: String) -> bool {
        if std::mem::replace(&mut self.memory.degraded, true) {
            return false;
        }
        self.push_system(line);
        true
    }

    /// The note editor, while it is open.
    pub fn note_editor(&self) -> Option<&NoteEditor> {
        self.editor.as_ref()
    }

    pub fn note_editor_mut(&mut self) -> Option<&mut NoteEditor> {
        self.editor.as_mut()
    }

    /// Opens the note editor on the last finished or cancelled answer (never
    /// the reasoning). An editor already open stays as it is. `Err` holds the
    /// notice when there is no answer.
    pub fn open_note_editor(&mut self) -> Result<(), String> {
        // One memory view at a time.
        if self.editor.is_some()
            || self.draft.is_some()
            || self.summarizing.is_some()
            || self.tag_editor.is_some()
        {
            return Ok(());
        }
        let answer = yank::last_answer(self).ok_or_else(|| NOTHING_TO_SAVE.to_owned())?;
        self.editor = Some(NoteEditor::seeded(&answer));
        self.memory.editors += 1;
        Ok(())
    }

    pub fn close_note_editor(&mut self) {
        self.editor = None;
    }

    /// Adds a system line to the transcript.
    pub fn push_system(&mut self, line: impl Into<String>) {
        self.entries.push(Entry::System(line.into()));
        self.generation += 1;
    }

    /// The engram session of the conversation, once a note was written.
    pub fn session(&self) -> Option<&SessionRef> {
        self.memory.session.as_ref()
    }

    /// Records the session a first save created. Returns whether it was set
    /// (a conversation keeps the first session it had).
    pub fn adopt_session(&mut self, id: &str, project: &str) -> bool {
        if self.memory.session.is_some() {
            return false;
        }
        self.memory.session = Some(SessionRef {
            id: id.to_owned(),
            project: project.to_owned(),
        });
        true
    }

    /// The store knew another pair for this conversation (a resume): it wins,
    /// and it is already linked.
    pub fn replace_session(&mut self, id: &str, project: &str) {
        self.memory.session = Some(SessionRef {
            id: id.to_owned(),
            project: project.to_owned(),
        });
        self.memory.session_linked = true;
    }

    /// The session that still has to be linked, once. `None` when there is
    /// none or it was handed to the store already.
    /// The flag says the stored link is replaced (the folder, so the project,
    /// changed since the conversation had one).
    pub fn take_session_link(&mut self) -> Option<(SessionRef, bool)> {
        if self.memory.session_linked {
            return None;
        }
        let session = self.memory.session.clone()?;
        self.memory.session_linked = true;
        Some((session, std::mem::take(&mut self.memory.relink)))
    }

    /// Whether the save with token `id` was sent before the folder changed.
    pub fn save_is_stale(&self, id: SaveId) -> bool {
        id.0 <= self.memory.save_floor
    }

    /// The epoch the memory requests of this view carry.
    pub fn memory_epoch(&self) -> u32 {
        self.memory.epoch
    }

    /// The folder changed, so the project did: forget what memory knew (the
    /// project, the block and its line, the degraded mark, the session and
    /// its notes) and make every reply still on its way stale. The caller
    /// takes the end of the old session first (`take_end`).
    pub fn reset_memory_for_folder(&mut self) {
        let memory = &mut self.memory;
        memory.epoch = memory.epoch.wrapping_add(1);
        memory.readiness = Readiness::Unknown;
        memory.resolving_since = None;
        memory.injected = None;
        memory.context = Fetch::Idle;
        memory.context_since = None;
        memory.degraded = false;
        memory.session = None;
        memory.session_linked = false;
        memory.relink = true;
        memory.save_floor = memory.saves_sent;
        memory.pending_saves.clear();
        // A note whose link row waits for the conversation id keeps its own
        // project and is still linked when the id arrives.
        memory.notes.retain(|note| !note.linked);
        memory.ended = false;
        memory.local_root = None;
        memory.local_notes.clear();
        memory.local_loaded = false;
        memory.local_failed = false;
        memory.repo = RepoWatch::Unknown;
        memory.local = Default::default();
        memory.local_others = Others::default();
        memory.local_topic = None;
        memory.local_approved = false;
        memory.local_rolled = false;
        memory.local_pending = None;
        memory.local_lines.clear();
        self.approved_summary = None;
        self.entries.retain(|e| !matches!(e, Entry::Memory(_)));
        self.generation += 1;
    }

    /// The stored folder of a resumed conversation was put back. When the
    /// project the chat resolved is the one its session was made under,
    /// nothing changes. Otherwise memory is asked again for the new folder,
    /// and the resumed session is kept: its notes stay in it (engram
    /// rejects a session under another project).
    ///
    /// Two projects can coexist afterwards: the one resolved from the folder
    /// (`readiness`) is only what the chat READS (the context block and the
    /// badge), while a save WRITES under the session's own project.
    pub fn restore_memory_for_folder(&mut self) {
        let kept = self.memory.session.clone();
        if let (Some(session), Some(project)) = (&kept, self.project())
            && session.project == project
        {
            return;
        }
        let linked = self.memory.session_linked;
        self.reset_memory_for_folder();
        self.memory.session = kept;
        self.memory.session_linked = linked;
        self.memory.relink = false;
    }

    /// A save is about to be sent under `project`: its token, to put on the
    /// command. Its answer is awaited.
    pub fn save_sent(&mut self, project: &str) -> SaveId {
        self.save_sent_at(project, Instant::now())
    }

    /// `save_sent` with the clock injected: `now` starts the wait for its
    /// answer.
    pub fn save_sent_at(&mut self, project: &str, now: Instant) -> SaveId {
        self.memory.saves_sent += 1;
        let id = SaveId(self.memory.saves_sent);
        self.memory.pending_saves.push(PendingSave {
            id,
            project: project.to_owned(),
            editor: self.memory.editors,
            since: now,
            quiet: false,
        });
        id
    }

    /// `save_sent_at` for a save the app sends on its own. It belongs to no
    /// note editor, so its answer never closes or fails one.
    pub fn quiet_save_sent_at(&mut self, project: &str, now: Instant) -> SaveId {
        let id = self.save_sent_at(project, now);
        if let Some(save) = self.memory.pending_saves.last_mut() {
            save.editor = 0;
            save.quiet = true;
        }
        id
    }

    /// The save with token `id`, now answered. `None` for a token this chat
    /// does not await (already answered, or never sent).
    pub fn save_answered(&mut self, id: SaveId) -> Option<PendingSave> {
        let at = self.memory.pending_saves.iter().position(|s| s.id == id)?;
        Some(self.memory.pending_saves.remove(at))
    }

    /// The save with token `id`, while it awaits its answer.
    pub fn pending_save(&self, id: SaveId) -> Option<PendingSave> {
        self.memory
            .pending_saves
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    /// The tokens of the saves still awaiting their answer, oldest first.
    pub fn pending_save_ids(&self) -> Vec<SaveId> {
        self.memory.pending_saves.iter().map(|s| s.id).collect()
    }

    /// Whether any memory reply is awaited: the project, the context or a
    /// save. The runtime keeps a timer armed exactly while this holds.
    pub fn memory_waiting(&self) -> bool {
        self.memory.resolving_since.is_some()
            || self.memory.context_since.is_some()
            || !self.memory.pending_saves.is_empty()
            || matches!(self.memory.repo, RepoWatch::Refreshing(_))
    }

    /// Gives up on every wait older than `MEMORY_WAIT` at `now`. A project
    /// request that runs out leaves memory unavailable (`engram did not
    /// answer`); a context request is done; a save is no longer pending, so
    /// its late answer is not tied to an editor. What it returns says what
    /// was given up on, for the lines and notices.
    pub fn expire_waits(&mut self, now: Instant) -> Expired {
        let ran_out = |since: Instant| now.saturating_duration_since(since) >= MEMORY_WAIT;
        let mut expired = Expired::default();
        if let (Readiness::Resolving { want_note }, Some(since)) =
            (&self.memory.readiness, self.memory.resolving_since)
            && ran_out(since)
        {
            expired.resolve = Some(*want_note);
            self.set_unavailable(&Reason::NoAnswer.text());
        }
        if self.memory.context == Fetch::Pending && self.memory.context_since.is_some_and(ran_out) {
            expired.context = true;
            self.memory.context = Fetch::Done;
            self.memory.context_since = None;
        }
        if let RepoWatch::Refreshing(since) = self.memory.repo
            && ran_out(since)
        {
            expired.notes = true;
            self.memory.repo = RepoWatch::Unknown;
        }
        let (late, waiting) = std::mem::take(&mut self.memory.pending_saves)
            .into_iter()
            .partition(|save| ran_out(save.since));
        self.memory.pending_saves = waiting;
        expired.saves = late;
        expired
    }

    /// The editor that sent `save`, while it is open and waiting. Without a
    /// record of the save, none: an answer nobody awaits touches no editor.
    fn editor_waiting_for(&mut self, save: Option<&PendingSave>) -> Option<&mut NoteEditor> {
        let current = self.memory.editors;
        self.editor
            .as_mut()
            .filter(|e| e.is_saving() && save.is_some_and(|s| s.editor == current))
    }

    /// The save failed: the editor that sent it shows `reason` and keeps its
    /// text. Returns false when that editor is gone (or is another one).
    pub fn fail_save(&mut self, save: Option<&PendingSave>, reason: &str) -> bool {
        match self.editor_waiting_for(save) {
            Some(editor) => {
                editor.save_failed(reason);
                true
            }
            None => false,
        }
    }

    /// The save went through: the editor that sent it closes; one the user
    /// opened since stays.
    pub fn close_saved_editor(&mut self, save: Option<&PendingSave>) {
        if self.editor_waiting_for(save).is_some() {
            self.editor = None;
        }
    }

    /// The database id of the conversation, if the store created it.
    pub fn conversation(&self) -> Option<i64> {
        self.memory.conversation
    }

    /// A conversation the store has not created in this run (a resume).
    pub fn set_conversation(&mut self, conversation: i64) {
        self.memory.conversation = Some(conversation);
        self.memory.born = None;
    }

    /// The store just created the conversation, at `created_at` seconds.
    pub fn set_created(&mut self, conversation: i64, created_at: i64) {
        self.memory.conversation = Some(conversation);
        self.memory.born = Some(created_at);
    }

    /// The engram key of the rolling summary of this conversation, unique for
    /// its lifetime: the id alone is reused once the conversation is deleted,
    /// so the creation time joins it. `None` for a resumed conversation: its
    /// rolling summary is not persisted, so after a resume it covers only the
    /// later messages and must not replace the fuller one already saved.
    pub fn summary_key(&self) -> Option<String> {
        let id = self.memory.conversation?;
        let born = self.memory.born?;
        Some(format!("chat/{id}-{born}/summary"))
    }

    /// Records a note this conversation saved. The same `topic_key` is an
    /// upsert: one entry, the latest title, its link written again.
    pub fn record_note(
        &mut self,
        project: &str,
        topic_key: &str,
        observation_id: i64,
        title: &str,
    ) {
        let note = SavedNote {
            project: project.to_owned(),
            topic_key: topic_key.to_owned(),
            observation_id,
            title: title.to_owned(),
            linked: false,
        };
        match self
            .memory
            .notes
            .iter_mut()
            .find(|n| n.project == project && n.topic_key == topic_key)
        {
            Some(known) => *known = note,
            None => self.memory.notes.push(note),
        }
    }

    /// The notes whose link was not handed to the store yet.
    pub fn unlinked_notes(&self) -> Vec<&SavedNote> {
        self.memory.notes.iter().filter(|n| !n.linked).collect()
    }

    /// The notes whose link was not handed to the store yet, marking them
    /// handed.
    pub fn take_unlinked_notes(&mut self) -> Vec<SavedNote> {
        self.memory
            .notes
            .iter_mut()
            .filter(|n| !n.linked)
            .map(|n| {
                n.linked = true;
                n.clone()
            })
            .collect()
    }

    /// True the first time only: the line `note saved but not linked` shows
    /// once per conversation.
    pub fn warn_not_linked_once(&mut self) -> bool {
        !std::mem::replace(&mut self.memory.link_warned, true)
    }

    /// What ends the engram session: its id, project and the summary
    /// `Notes: A; B` (at most 1,000 characters). Once; `None` when the
    /// conversation never wrote a note, or the end was taken already.
    pub fn take_end(&mut self) -> Option<(String, String, String)> {
        if self.memory.ended {
            return None;
        }
        // A session adopted from the store (a resume) that this view never
        // wrote to has nothing to end.
        if self.memory.notes.is_empty() && self.approved_summary.is_none() {
            return None;
        }
        let session = self.memory.session.clone()?;
        self.memory.ended = true;
        let titles: Vec<&str> = self.memory.notes.iter().map(|n| n.title.as_str()).collect();
        // The approved summary wins over the note titles.
        let summary: String = match &self.approved_summary {
            Some(approved) => approved.clone(),
            None => format!("Notes: {}", titles.join("; "))
                .chars()
                .take(END_SUMMARY_CAP)
                .collect(),
        };
        Some((session.id, session.project, summary))
    }
}
