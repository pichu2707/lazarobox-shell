//! The task board in the app (task-board S1b, S1c): the screen over the tab,
//! read from the `.lzr` thread when it opens. Tasks are created, renamed,
//! moved and deleted here, each as one save of the whole store at the `rev` it
//! was read at. No key reaches a pane while the board is open.

use serde_json::Value;

use super::{agents::DrawnAsk, run::Held, *};
use crate::core::ai::chat::{Phase, approval::ASK_ARM_DELAY, composer::COMPOSER_CAP};
use crate::core::ai::{
    config::AgentKit,
    memory::local::port::{Failure, LocalCmd, TasksReply},
};
use crate::core::config_append::shown;
use crate::core::keys::encode_paste;
use crate::core::tasks::{
    TITLE_MAX, Task, TaskId, TaskState, TitleError, clean_title, deps as graph,
    field::{Field, Outcome},
    launch::{
        Choice, Link, Size, TaskGitCmd, TaskGitReply, TaskKey, pick_line, pick_segment, total_label,
    },
    stack,
    store::Store,
    tail::{self, TailCache, TailLine, first_user_title},
    tiles::{self, Chip, Tile},
};
use std::{cell::RefCell, collections::VecDeque};
use unicode_width::UnicodeWidthStr;

mod bring;
mod chat_read;
mod cleanup;
mod deps;
mod launch;
mod merge;
pub(in crate::app) mod needs;
mod plain;
mod prepare;
mod reach;
mod result;
mod side;
mod usage;

pub(crate) use chat_read::ChatRead;
pub(crate) use launch::{Mark, Opening};

/// What a refused or unbound key says.
const KEYS_LINE: &str = "tasks: + new, r rename, m move, d delete, b waits on, s worktree, a agent, x stop, M merges a finished branch, c cleans up, v result, h hands a result over, R checks merges, Tab tiles, o chat, z its size, i type, y/n answer, p goes to the next agent that needs you, a number goes to its task, Enter opens the agent, g goes to its tab, Up/Down select, Esc Esc closes";
const CYCLE_FOUND: &str = "dependency cycle found; remove an edge with b";
const SAVING: &str = "tasks: saving; try again in a moment";
const READING: &str = "tasks: still reading the tasks";
const READ_ONLY: &str = "tasks: read-only, nothing can be changed";
const NONE_SELECTED: &str = "tasks: no task selected; + creates one";
const HAS_WORKTREE: &str =
    "tasks: this task still has a worktree; clean it up first (press c on it when it is done)";
const CREATING: &str = "tasks: a worktree is being created; wait for it";
/// The notice that says the next Esc or Ctrl+C closes the board.
const CLOSE_HINT: &str = "Esc again closes the board";
const KEEPS_CREATING: &str =
    "tasks: git keeps creating the worktree; it is recorded if the board is open when it ends";
const HAS_ONE: &str = "tasks: this task already has a worktree";
const NOT_CREATED: &str = "tasks: worktree not created";
const GONE: &str = "tasks: that task is gone";
const NO_FOLDER: &str = "tasks: there is no folder to open the board in";
const NO_IDS: &str = "tasks: no task ids are left in this repo";
const KEPT: &str = "tasks: not deleted";
const SAME_STATE: &str = "tasks: the task is already in that state";
const MOVE_KEYS: &str = "tasks: 1-4 choose a state, Esc cancels";
const NO_ARGUMENTS: &str = "/tasks takes no arguments";
const CONFLICT: &str = "tasks: the file changed on disk; showing it again";
const CONFLICT_CLOSED: &str = "tasks: the file changed on disk; open /tasks to see it";
const UNCHANGED: &str = "tasks: title unchanged";
const FIELD_KEYS: &str = "tasks: Enter saves, Esc cancels";
const FIELD_FULL: &str = "tasks: a title field holds at most 512 characters";
const PASTE_CUT: &str = "tasks: the pasted text was cut at 512 characters";
const PASTE_DROPPED: &str =
    "tasks: no field is open for that paste; pause a moment, then + or r opens one";
const PASTE_IN_QUESTION: &str =
    "tasks: no field is open for that paste; pause a moment, then answer, or press Esc";
/// The footer while the effective-set view is open.
const LOADOUT_FOOTER: &str = "effective set of this chat; read-only, any key closes it";

const NO_CHAT_FOR_VIEW: &str = "tasks: no chat to show; Tab picks a chat tile";
const NO_TILES: &str = "tasks: no agent has a tile yet; a launches one";
const PICK_A_TILE: &str = "tasks: Tab picks a tile first";
const NO_TILE: &str = "tasks: that tile is gone; Tab picks another";
const TILE_OPEN: &str = "tasks: that chat is open; Enter goes to it";
/// What `n` adds when there is nothing to deny: it was the key of `+`.
const PLUS_CREATES: &str = "+ creates a task";
const ENDED: &str = "tasks: that agent has ended";
const OUT_OF_VIEW: &str = "tasks: that card is out of view; PageUp and PageDown move the cards";
const WORKER_ASKS: &str = "tasks: a worker of that chat asks; its own card has the question";
const NO_ROOM: &str = "tasks: there is no room to show that agent; make the terminal larger";
/// `b` on the tile of a chat opened by hand.
const NO_TASK: &str = "tasks: that chat has no task";
const ELSEWHERE: &str = "tasks: that agent's task is in another repository";
const WORKER: &str = "tasks: a worker takes no text; Enter opens its chat";
const INPUT_KEYS: &str = "tasks: Enter sends, Esc cancels";
const INPUT_FULL: &str = "tasks: a line holds at most 512 characters";
const NOTHING: &str = "tasks: nothing to send";
const NO_SLASH: &str = "tasks: a line starting with / is not sent from here";
const DRAFT: &str = "tasks: that chat has a draft in its composer; clear it first";
const NOT_SHOWN: &str = "tasks: that chat is not showing its conversation; Enter opens it";
const QUEUE_FULL: &str = "tasks: that chat's queue is full; wait for the answer or press Esc there";
const NOT_SENT: &str = "tasks: not sent; the chat could not take it now";
const CHAT_BUSY: &str = "tasks: that chat is waiting for an answer or a folder; Enter opens it";
const TERM_NO_ASK: &str =
    "tasks: terminal agents have no approvals here; type into the input line with i";

/// What the board has to show.
enum View {
    Loading,
    Ready(Store),
    /// The tasks cannot be shown: the line says why.
    Blocked(String),
    /// The folder takes no tasks: the line says why, and so does every key.
    Refused(String),
}

/// A check for a first commit that a worktree question waits for.
pub(super) struct Committing {
    pub(super) token: u64,
    pub(super) id: TaskId,
    /// The launch the worktree is for, when it is for one.
    pub(super) after: Option<(TaskId, Choice)>,
    /// Whether the `y` of the early question asked for it.
    pub(super) after_y: bool,
}

/// What the keys do now.
enum Mode {
    Nav,
    /// A title being typed for a new task or a rename. `fresh` until a key
    /// that is not the hold of the one that opened it arrives.
    Field(Edit, Field, bool),
    /// The chooser of a state for this task.
    Move(TaskId),
    /// The confirmation of the delete of this task.
    Delete(TaskId),
    /// The confirmation of a worktree for this task, with the disk it adds to.
    Start(TaskId),
    /// The confirmation of forgetting the recorded worktree of this task, whose
    /// folder is gone.
    Forget(TaskId),
    /// The picker of the agent to launch for this task, and the row it is on.
    Pick(TaskId, Choice),
    /// The confirmation of a second agent on this task, for picker row `usize`.
    /// A time: another question's `y` opened it, and it takes no key until then.
    Shared(TaskId, Choice, String, Option<Instant>),
    /// The question about a folder wider than the opened one, before this
    /// launch or, with none, before the board's chat; the time as in `Shared`.
    Wide(Option<(TaskId, Choice)>, Option<Instant>),
    /// The confirmation of stopping the live terminal agent of this task.
    /// It names the pane it asked about: only that one is stopped.
    Stop(TaskId, &'static str, PaneId),
    /// A line being typed to the agent of a tile; `fresh` as in `Field`.
    Input(Aim, Field, bool),
    /// The confirmation of removing the worktree of this done task.
    /// With the time before which it takes no key, for one the board opened.
    Clean(TaskId, Option<Instant>),
    /// The merge of this task's branch, from its look to its answer.
    Bring(TaskId, bring::Step),
    /// The picker of what this task waits on: its row, and the blockers chosen.
    Deps(TaskId, usize, Vec<TaskId>),
    /// The confirmation of launching an agent on a task that still waits, for
    /// the picker choice it carries on.
    Early(TaskId, Choice),
    /// The line of the result of this task: counts, and the keys of `u`, `e`.
    Result(TaskId),
    /// The effective-set view of a chat, read-only: any key closes it.
    Loadout(Vec<String>),
    /// The confirmation of appending this kit to `[[ai.agent_kits]]` of the
    /// user's config, for this task's picker, and how many context files it
    /// leaves out.
    Kit(TaskId, AgentKit, usize),
    /// The confirmation of the first commit of a launch; with the time before
    /// which it takes no key, as it opened by itself.
    Prepare(prepare::Resume, Instant),
}

/// Why the agent of `tile` takes no text, when it does not.
fn refuses_text(tile: &Tile) -> Option<&'static str> {
    match tile.chip {
        _ if matches!(tile.key, AgentKey::Worker(..)) => Some(WORKER),
        // A chat whose turn failed goes on with another message.
        Chip::Done | Chip::Failed | Chip::Cancelled if tile.term.is_some() => Some(ENDED),
        _ => None,
    }
}

/// The tile a line goes to, and how the footer names it.
struct Aim {
    key: AgentKey,
    label: String,
    /// What a notice calls it: `#1`, never its title.
    title: String,
}

#[derive(Clone, Copy)]
enum Edit {
    Create,
    Rename(TaskId),
    /// The note of this task's result.
    Note(TaskId),
    /// The name of a kit to save the loadout of this task as, with the picker
    /// choice that showed the loadout.
    KitName(TaskId, Choice),
}

/// A launch that waits for its read of the tasks file: its task, its worktree
/// and its picker row, the token of that read and when it was asked.
struct Relaunch {
    id: TaskId,
    path: String,
    choice: Choice,
    token: u64,
    at: Instant,
}

/// The open board: the tasks as read, the selection and the scroll.
pub struct Board {
    /// The folder the board was opened on: every save goes to its repo, wherever
    /// the focused pane is by then.
    cwd: String,
    /// The repository whose tasks file the board shows; `None` until an answer
    /// names it. Two folders of one repository are the same board.
    repo: Option<PathBuf>,
    /// The tasks are of a folder with no repository: its agents work in the
    /// folder itself, and nothing here is asked of git.
    plain: bool,
    /// The path of that folder when it is above the opened one, and whether
    /// the user said that its agents may work in all of it.
    wide: Option<(String, bool)>,
    /// Which load this board waits for.
    seq: u64,
    view: View,
    selected: usize,
    /// The first row of tiles in view.
    pub(crate) top: usize,
    /// Whether the user scrolled away from the tile that is picked.
    pub(super) away: bool,
    /// The grid, the tile to keep in view, how many there are, its place and
    /// `top`, as they were at the end of the last update.
    pub(super) seen: (Rect, Option<AgentKey>, usize, (Option<usize>, usize)),
    mode: Mode,
    /// A save is out: another edit would carry a `rev` that is about to pass.
    saving: bool,
    /// The task to select when the save comes back.
    focus: Option<TaskId>,
    /// The sizes of the task worktrees; `None` while they are counted.
    sizes: Option<Vec<(String, Size)>>,
    /// The task whose worktree git is creating: nothing else is edited and the
    /// board stays open until it is recorded.
    creating: Option<TaskId>,
    /// The request of the sizes that count: older answers are dropped.
    measured: u64,
    /// What to say if the save that records a new worktree does not happen.
    recording: Option<String>,
    /// The tails of the chat tiles, apart from every chat's own line cache.
    tails: RefCell<TailCache>,
    /// The terminal agents the picker lists as found.
    detected: Vec<String>,
    /// The check for a first commit that a worktree question waits for: its
    /// token, the task, and the launch the worktree is for.
    committing: Option<Committing>,
    /// The kits of the config, as the picker opened with them.
    kits: Vec<AgentKit>,
    /// The launch that goes on once the first commit is made.
    preparing: Option<prepare::Resume>,
    /// Until when the worktree question that opened by itself takes no key, and
    /// whether each key it did not take starts that wait again.
    start_armed: Option<(Instant, bool)>,
    /// The task a chat is being opened for once its worktree exists.
    after: Option<(TaskId, Choice)>,
    /// A launch that waits for the tasks file to be read again: its task, its
    /// worktree and its picker row. The file decides what the agent gets.
    relaunch: Option<Relaunch>,
    /// The last results `h` sent to a chat tile, and whether a repeat was
    /// already warned about. In memory only.
    handed: Option<(AgentKey, String, bool)>,
    /// The task whose chat is opening: nothing else is edited meanwhile.
    pub(super) launching: Option<(TaskId, Instant)>,
    /// The chat to show when the save that marks its task comes back.
    landing: Option<PaneId>,
    /// Whether the arrows pick tiles, and the tile picked.
    tiles_focus: bool,
    pub(super) tile: Option<AgentKey>,
    /// The card of the selected task.
    card: Option<reach::Card>,
    /// The ask the last frame showed on the card the keys act on.
    drawn: DrawnAsk,
    /// The merge check that runs: its request, and whether `R` asked for it.
    checking: Option<(u64, bool)>,
    /// The cleanup that runs: its request, its task, and whether it removes
    /// (`false` is the look that fills the confirmation).
    cleaning: Option<(u64, TaskId, bool)>,
    /// What the last look found, for the task it was about.
    inspected: Option<(TaskId, crate::core::tasks::cleanup::Verdict)>,
    /// The done tasks whose cleanup is still to be offered.
    offers: VecDeque<TaskId>,
    /// What the merge check said of the save it sent, to join with the notice
    /// of the tasks that save frees.
    merge_line: Option<String>,
    /// The tasks the last merge check found with unmerged commits and no
    /// pull request, with their branch: the board says how to finish them.
    finish: Vec<(TaskId, (String, String))>,
    /// The fact reads that run: their request and the tasks they cover. A
    /// cleanup of a covered task waits, as the read needs its branch.
    reading: Vec<(u64, Vec<TaskId>)>,
    /// Facts read while a save ran: saved on the next answer of the file.
    held: Vec<(TaskId, crate::core::tasks::result::ResultFacts)>,
    /// The facts the save that runs carries: gone once it is answered `Saved`,
    /// back in `held` for any other answer.
    writing: Vec<(TaskId, crate::core::tasks::result::ResultFacts)>,
    /// Whether the notice says that the next Esc or Ctrl+C closes the board.
    armed: bool,
    /// Where the last board of this folder was left, until its tasks load.
    restore: Option<Memory>,
    /// The pane the board was opened over.
    over: Option<PaneId>,
    /// The chat in the panel beside the board: an agent's or the board's own.
    beside: Option<PaneId>,
    /// The rows the list needs, counted at the end of each update.
    list_rows: usize,
    /// Whether the panel takes the whole body while it has the keys.
    pub(crate) zoom: bool,
    /// When `Enter` opened a chat or the picker: for a moment the next key
    /// may be one typed before they were there.
    opened: Option<Instant>,
    /// The text the user may still be typing, whose keys are none of the board.
    cut_off: Option<reach::Cut>,
    /// The pane of the command a card sent, and the notice of it.
    sending: Option<(PaneId, String)>,
    /// The commands that could not run at the last update (see
    /// [`App::held_runs`]), and what `y` said of one of them.
    held_runs: Vec<Held>,
    held_said: Option<(PaneId, &'static str, String)>,
    /// Until when `y` waits on the commands that can run again.
    y_waits: Vec<(PaneId, u64, Instant)>,
    /// The number that is being typed, and when its last digit was.
    number: Option<(String, Instant)>,
    /// What the notice says of the turns that ended, and whose they were.
    turns_said: Option<(String, Vec<String>)>,
}

/// Where a closed board was left: kept in memory only, for the next one.
#[derive(Clone)]
pub(super) struct Memory {
    repo: PathBuf,
    task: Option<TaskId>,
}

impl Board {
    #[cfg(test)]
    pub(super) fn set_saving(&mut self) {
        self.saving = true;
    }

    pub(crate) fn loading(seq: u64, cwd: String) -> Board {
        Board {
            cwd,
            repo: None,
            plain: false,
            wide: None,
            seq,
            view: View::Loading,
            selected: 0,
            top: 0,
            away: false,
            seen: (Rect::default(), None, 0, (None, 0)),
            mode: Mode::Nav,
            saving: false,
            focus: None,
            sizes: None,
            creating: None,
            measured: 0,
            recording: None,
            tails: RefCell::default(),
            detected: Vec::new(),
            committing: None,
            kits: Vec::new(),
            preparing: None,
            start_armed: None,
            after: None,
            relaunch: None,
            handed: None,
            launching: None,
            landing: None,
            tiles_focus: false,
            tile: None,
            card: None,
            drawn: DrawnAsk::default(),
            checking: None,
            cleaning: None,
            inspected: None,
            offers: VecDeque::new(),
            merge_line: None,
            finish: Vec::new(),
            reading: Vec::new(),
            held: Vec::new(),
            writing: Vec::new(),
            armed: false,
            restore: None,
            over: None,
            beside: None,
            list_rows: 0,
            zoom: false,
            opened: None,
            cut_off: None,
            sending: None,
            held_runs: Vec::new(),
            held_said: None,
            y_waits: Vec::new(),
            number: None,
            turns_said: None,
        }
    }

    /// Where the board stands, once its repository is known.
    fn memory(&self) -> Option<Memory> {
        // A board that could not read its tasks leaves the last position alone.
        self.store()?;
        Some(Memory {
            repo: self.repo.clone()?,
            task: self.selected_id(),
        })
    }

    /// The repository of the board's tasks: the folder it was opened on until
    /// an answer names it.
    pub(super) fn repo(&self) -> &Path {
        self.repo.as_deref().unwrap_or(Path::new(&self.cwd))
    }

    /// Whether the board shows the tasks of `repo`; by the folder `cwd` while
    /// its repository is not known.
    fn is_of(&self, repo: &Path, cwd: &str) -> bool {
        (self.repo.as_deref()).map_or(self.cwd == cwd, |own| own == repo)
    }

    /// The branch of task `id` that the last merge check found unmerged.
    pub(crate) fn finish_of(&self, id: TaskId) -> Option<(&str, &str)> {
        let (_, (branch, project)) = self.finish.iter().find(|(task, _)| *task == id)?;
        Some((branch, project))
    }

    /// The tasks whose facts the save that runs carries.
    fn writing_ids(&self) -> Vec<TaskId> {
        self.writing.iter().map(|f| f.0).collect()
    }

    /// The tasks whose facts are being read or waiting to be saved: ids, once
    /// each, in order. The facts of a save that is out are not among them: it
    /// goes on without the board and any failure of it is told by itself.
    fn unsaved(&self) -> Vec<TaskId> {
        let reads = self.reading.iter().flat_map(|r| r.1.iter().copied());
        let facts = self.held.iter().map(|f| f.0);
        let mut ids: Vec<TaskId> = reads.chain(facts).collect();
        ids.sort_by_key(|id| id.0);
        ids.dedup();
        ids
    }

    /// Puts facts that were not saved back among the held, unless newer facts
    /// of the same task are there.
    fn hold_again(&mut self, facts: Vec<(TaskId, crate::core::tasks::result::ResultFacts)>) {
        for (id, f) in facts {
            if !self.held.iter().any(|h| h.0 == id) {
                self.held.push((id, f));
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn detected(&self) -> &[String] {
        &self.detected
    }

    /// The number of this board.
    #[cfg(test)]
    pub(crate) fn own_seq(&self) -> u64 {
        self.seq
    }

    /// The repository the answers of this board name.
    #[cfg(test)]
    pub(crate) fn own_repo(&self) -> PathBuf {
        self.repo().to_path_buf()
    }

    /// The token of the read a launch waits for.
    #[cfg(test)]
    pub(crate) fn read_token(&self) -> Option<u64> {
        self.relaunch.as_ref().map(|r| r.token)
    }

    /// Whether the arrows pick tiles instead of tasks.
    pub fn tiles_focused(&self) -> bool {
        self.tiles_focus
    }

    /// The lines of the effective-set view while it is open.
    pub fn loadout_view(&self) -> Option<&[String]> {
        match &self.mode {
            Mode::Loadout(lines) => Some(lines),
            _ => None,
        }
    }

    /// The tile picked with Tab.
    pub fn selected_tile(&self) -> Option<AgentKey> {
        self.tile
    }

    /// Whether `key` is the picked tile and the tiles have the focus.
    pub fn marks(&self, key: AgentKey) -> bool {
        self.tiles_focus && self.tile == Some(key)
    }

    /// The agent the line is typed to, while one is open.
    pub fn typing_to(&self) -> Option<AgentKey> {
        match &self.mode {
            Mode::Input(aim, ..) => Some(aim.key),
            _ => None,
        }
    }

    /// A frame is about to be drawn: no ask is on screen until it shows one.
    pub fn forget_ask(&self) {
        self.drawn.age();
    }

    /// The last `rows` rows of the chat of `pane` at `width`, from the board's
    /// own cache: drawing a tile never rebuilds the chat's lines.
    pub fn tail(&self, pane: PaneId, chat: &ChatState, width: usize, rows: usize) -> Vec<TailLine> {
        let key = (pane, chat.generation(), width);
        let mut cache = self.tails.borrow_mut();
        cache.get(key, rows, || tail::tail(chat, width, rows))
    }

    /// The title of the tile of `pane`, read once per generation of its chat.
    pub fn title(&self, pane: PaneId, chat: &ChatState) -> Option<String> {
        let key = (pane, chat.generation());
        let mut cache = self.tails.borrow_mut();
        cache.title(key, || first_user_title(chat.entries()))
    }

    /// Forgets the tails of the panes that have no tile.
    pub fn keep_tails(&self, panes: &[PaneId]) {
        self.tails.borrow_mut().keep(panes);
    }

    /// The dependency graph of the tasks, to ask what each one waits on.
    pub fn graph(&self) -> Option<graph::Graph<'_>> {
        self.store().map(graph::Graph::new)
    }

    pub(crate) fn store(&self) -> Option<&Store> {
        match &self.view {
            View::Ready(store) => Some(store),
            _ => None,
        }
    }

    /// The line that replaces the footer while a key waits for more, and the
    /// column of the cursor in it when there is one. Never holds a title but
    /// the one being typed.
    pub fn prompt(&self, width: usize) -> Option<(String, Option<usize>)> {
        self.prompt_with(width, &|_| false)
    }

    /// Whether the board has a question that its chat keeps from showing.
    pub fn question_waits(&self) -> bool {
        let due = |t: &&Task| t.state == TaskState::Done && t.worktree.is_some();
        let mut due = self.tasks().into_iter().filter(due);
        !matches!(self.mode, Mode::Nav) || due.any(|t| self.offers.contains(&t.id))
    }

    /// [`Self::prompt`], with `running` telling whether a task has an agent
    /// whose program runs: asked when the line is drawn, so it is never old.
    pub fn prompt_with(
        &self,
        width: usize,
        running: &dyn Fn(TaskId) -> bool,
    ) -> Option<(String, Option<usize>)> {
        let (label, field) = match &self.mode {
            Mode::Nav => {
                let (text, _) = self.number.as_ref()?;
                return Some((format!("go to #{text}"), None));
            }
            Mode::Input(aim, field, _) => (aim.label.clone(), field),
            Mode::Field(edit, field, _) => match edit {
                Edit::Create => ("new task: ".to_owned(), field),
                Edit::Rename(id) => (format!("rename #{}: ", id.0), field),
                Edit::Note(id) => (format!("note for #{}: ", id.0), field),
                Edit::KitName(id, _) => (format!("save the loadout of #{} as: ", id.0), field),
            },
            Mode::Move(id) => {
                let states = TaskState::ALL.iter().enumerate();
                let list: Vec<_> = states
                    .map(|(n, s)| format!("{} {}", n + 1, s.label()))
                    .collect();
                return Some((
                    format!("move #{} to: {} · Esc cancels", id.0, list.join(" · ")),
                    None,
                ));
            }
            Mode::Delete(id) => {
                let waiting = (self.store()).map_or(0, |store| graph::dependents(store, *id).len());
                let waits = match waiting {
                    0 => String::new(),
                    1 => " \u{b7} 1 task waits on it and stays blocked".to_owned(),
                    n => format!(" \u{b7} {n} tasks wait on it and stay blocked"),
                };
                // A running agent is the news: it leads, with the key, and the
                // rest is shortened so that a narrow row still shows them.
                let line = if running(*id) {
                    let stay = match waiting {
                        0 => String::new(),
                        1 => " \u{b7} 1 task stays blocked".to_owned(),
                        n => format!(" \u{b7} {n} tasks stay blocked"),
                    };
                    format!(
                        "#{}? agent keeps running \u{b7} y deletes{stay} \u{b7} other keys cancel",
                        id.0
                    )
                } else {
                    format!("delete #{}? y deletes, any other key cancels{waits}", id.0)
                };
                return Some((line, None));
            }
            Mode::Start(id) => {
                let from = (self.store())
                    .and_then(|store| stack::stackable(store, *id))
                    .map(|s| format!(", f creates it from #{}'s branch", s.id.0));
                let line = format!(
                    "worktree for #{}? {} · y creates{}, other keys cancel",
                    id.0,
                    self.disk(),
                    from.unwrap_or_default()
                );
                return Some((line, None));
            }
            Mode::Pick(id, choice) => {
                let task = self
                    .store()
                    .and_then(|s| s.tasks.iter().find(|t| t.id == *id));
                let segment = pick_segment(task, *choice, &self.kits);
                let place = self.pick_place(width);
                let width = width.saturating_sub(UnicodeWidthStr::width(&*place));
                let line = pick_line(*id, *choice, &self.detected, width, &segment);
                return Some((format!("{place}{line}"), None));
            }
            Mode::Shared(_, _, line, _) => return Some((line.clone(), None)),
            Mode::Wide(launch, _) => {
                return Some((self.ask_wide(launch.is_some(), width)?.0, None));
            }
            Mode::Stop(id, program, _) => {
                let line = format!("stop #{}'s {program}? y stops, any other key cancels", id.0);
                return Some((line, None));
            }
            Mode::Clean(id, _) => return Some((self.clean_prompt(*id), None)),
            Mode::Bring(id, step) => return Some((self.bring_prompt(*id, step), None)),
            Mode::Prepare(..) => return Some((prepare::PROMPT.to_owned(), None)),
            Mode::Early(id, _) => return Some((self.early_prompt(*id), None)),
            Mode::Result(id) => return Some((self.result_prompt(*id), None)),
            Mode::Deps(id, at, chosen) => {
                let rows = self.store().map(|store| graph::items(store, *id));
                let line = graph::picker_line(*id, &rows.unwrap_or_default(), *at, chosen, width);
                return Some((line, None));
            }
            Mode::Loadout(_) => return Some((LOADOUT_FOOTER.to_owned(), None)),
            Mode::Kit(_, kit, left_out) => {
                let mut caps = shown(&kit.loadout);
                if *left_out > 0 {
                    let files = if *left_out == 1 { "file" } else { "files" };
                    caps += &format!(" \u{b7} context not saved ({left_out} {files})");
                }
                let line = format!(
                    "add loadout {} ({caps}) to [[ai.agent_kits]] of config.toml? y saves, any other key cancels",
                    kit.name
                );
                return Some((line, None));
            }
            Mode::Forget(id) => {
                let tree = self
                    .store()
                    .and_then(|s| s.tasks.iter().find(|t| t.id == *id));
                let tree = tree.and_then(|t| t.worktree.as_deref()).unwrap_or_default();
                return Some((
                    format!("#{}'s worktree {tree} is gone; y forgets it", id.0),
                    None,
                ));
            }
        };
        let room = width.saturating_sub(label.chars().count());
        let (text, cursor) = field.window(room);
        let at = label.chars().count() + cursor;
        Some((label + &text, Some(at)))
    }

    /// The task worktrees there are and the disk they take.
    fn disk(&self) -> String {
        let trees = self.store().map_or_else(Vec::new, |store| {
            store
                .tasks
                .iter()
                .filter_map(|t| t.worktree.as_deref())
                .collect()
        });
        let s = if trees.len() == 1 { "" } else { "s" };
        let count = format!("{} task worktree{s}", trees.len());
        match (&self.sizes, trees.is_empty()) {
            (_, true) => count,
            (None, _) => format!("{count} · calculating…"),
            (Some(list), _) => {
                let known: Vec<_> = list
                    .iter()
                    .filter(|(p, _)| trees.contains(&p.as_str()))
                    .map(|(_, s)| *s)
                    .collect();
                format!("{count} · {}", total_label(&known))
            }
        }
    }

    /// What follows a task's title on the board for its worktree: the mark and
    /// its size once known, a pending mark while git creates it.
    pub fn worktree_mark(&self, task: &Task) -> String {
        if self.plain {
            return String::new();
        }
        match (&task.worktree, self.creating == Some(task.id)) {
            (Some(path), _) => {
                let size = self.sizes.iter().flatten().find(|(p, _)| p == path);
                size.map_or(" ⎇".to_owned(), |(_, s)| format!(" ⎇ {}", s.label()))
            }
            (None, true) => " ⎇…".to_owned(),
            (None, false) => String::new(),
        }
    }

    pub(crate) fn selected_id(&self) -> Option<TaskId> {
        Some(self.tasks()[self.selected()?].id)
    }

    pub(super) fn select(&mut self, id: TaskId) {
        if let Some(at) = self.tasks().iter().position(|t| t.id == id) {
            self.selected = at;
        }
    }

    /// Shows `store` with `focus` selected, else the task that was.
    fn show(&mut self, store: &Store, focus: Option<TaskId>) {
        let focus = focus.or_else(|| self.selected_id());
        self.view = View::Ready(store.clone());
        if let Some(id) = focus {
            self.select(id);
        }
    }

    /// The tasks in column order; none until they are read.
    pub fn tasks(&self) -> Vec<&Task> {
        self.store()
            .map_or_else(Vec::new, |store| tiles::ordered(&store.tasks))
    }

    pub fn loading_now(&self) -> bool {
        matches!(self.view, View::Loading)
    }

    /// Whether the board has not shown tasks: loading, or refused.
    fn bare(&self) -> bool {
        matches!(self.view, View::Loading | View::Refused(_))
    }

    /// Why there is nothing to show, when there is a reason.
    pub fn blocked(&self) -> Option<&str> {
        match &self.view {
            View::Blocked(line) | View::Refused(line) => Some(line),
            _ => None,
        }
    }

    /// The selected row, `None` on an empty board.
    pub fn selected(&self) -> Option<usize> {
        let last = self.tasks().len().checked_sub(1)?;
        Some(self.selected.min(last))
    }
}

/// `a · b`, without the `tasks: ` that starts `b`.
fn join_notices(a: &str, b: &str) -> String {
    format!("{a} \u{b7} {}", b.strip_prefix("tasks: ").unwrap_or(b))
}

/// The two lines as one, when both have something to say.
fn join_lines(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(a), Some(b)) => Some(format!("{a} \u{b7} {b}")),
        (a, b) => a.or(b),
    }
}

/// Why a title was refused.
fn title_line(why: TitleError) -> &'static str {
    match why {
        TitleError::Empty => "tasks: a title cannot be empty",
        TitleError::TooLong => "tasks: a title is at most 80 characters",
    }
}

/// The line for a failed read or write.
fn failure_line(failure: &Failure) -> String {
    match failure {
        Failure::ReadOnly(folder) => format!("tasks: {folder} cannot be written"),
        Failure::Io(why) | Failure::Unavailable(why) => format!("tasks: {why}"),
        Failure::AfterExclude(_, cause) => failure_line(cause),
    }
}

impl App {
    /// The open board, for the renderer.
    pub fn board(&self) -> Option<&Board> {
        self.tasks.as_ref()
    }

    /// The agent whose card `y`, `n` and `i` act on while the board has the
    /// keys: the one typed to, the tile picked with `Tab`, or the one of the
    /// selected task.
    pub fn board_target(&self) -> Option<AgentKey> {
        let board = self.tasks.as_ref().filter(|_| !self.chat_has_keys())?;
        let picked = match board.tiles_focus {
            true => board.tile,
            false => board.card.map(|card| card.key),
        };
        board.typing_to().or(picked)
    }

    /// Whether `tile` is of the chat drawn beside the board.
    pub fn drawn_beside(&self, tile: &Tile) -> bool {
        (self.drawn_chat()).is_some_and(|(chat, _)| tile.key == AgentKey::Chat(chat))
    }

    /// The agents of the board, waiting first: one per chat agent of any tab,
    /// launched for a task or opened by hand, and one per terminal agent of a
    /// task. A chat with no task has a tile with no task, and so has an agent
    /// of another repository: the board cannot show its task.
    pub fn board_tiles(&self) -> Vec<Tile> {
        let now = self.now();
        let mut mcp = loadout::McpCache::default();
        let repo = self.tasks.as_ref().map(Board::repo);
        let own = |key: &TaskKey| (repo == Some(&*key.repo)).then_some(key.id);
        let mut tiles: Vec<Tile> = self
            .agent_rows()
            .iter()
            .map(|row| {
                let mut tile = tiles::tile_of(row, now);
                tile.tools = self.agent_tools(tile.key, &row.snap.engine);
                tile.using = self.agent_using(tile.key);
                if tile.chip == Chip::Idle {
                    tile.set_chip(self.idle_chip(tile.key.pane()), row.elapsed(now));
                }
                tile.loadout = (tile.task.is_some() && matches!(tile.key, AgentKey::Chat(_)))
                    .then(|| self.loadout_chip(tile.key.pane(), &mut mcp))
                    .flatten();
                tile.task = self.task_key_of(tile.key.pane()).and_then(own);
                tile.name = self.agent_name(tile.key);
                tile
            })
            .collect();
        let terms = self.task_links.iter().flat_map(|(key, links)| {
            links.iter().filter_map(move |link| match link {
                Link::Term(term) => {
                    let tab = self
                        .tabs
                        .iter()
                        .position(|t| t.tree.leaves().contains(&term.pane));
                    let mut tile = tiles::term_tile(term, key.id, tab, now);
                    tile.task = own(key);
                    tile.name = self.agent_name(tile.key);
                    Some(tile)
                }
                Link::Chat(_) => None,
            })
        });
        tiles.extend(terms);
        let lit = self.lit();
        for tile in &mut tiles {
            tile.lit = lit.contains(&tile.key);
            tile.usage.spent = self.agent_spent(tile.key);
            tile.unseen = tile.term.is_none() && self.unseen(tile.key);
        }
        // By task, then by launch, so that nothing an agent does moves a tile:
        // the tasks of this board, those of other projects, chats with no task.
        tiles.sort_by_cached_key(|tile| {
            let pane = tile.key.pane();
            let task = (self.task_key_of(pane)).map(|key| (own(key).is_none(), &key.repo, key.id));
            (task.is_none(), task, pane, tile.key.rank())
        });
        tiles
    }

    /// Opens the board over the tab and asks the `.lzr` thread for the tasks.
    /// The focus and every pane stay as they are. A board that is open beside
    /// its chat only gets the keys back.
    pub(super) fn open_board(&mut self) -> Vec<Effect> {
        if self.chat_has_keys() {
            return self.board_takes_keys();
        }
        let Some(cwd) = self.inherited_cwd() else {
            self.notice = Some(NO_FOLDER.to_owned());
            return Vec::new();
        };
        self.board_seq += 1;
        let cwd = cwd.to_string_lossy().into_owned();
        let mut board = Board::loading(self.board_seq, cwd.clone());
        board.restore = self.board_memory.clone();
        board.over = Some(self.tab().focus);
        self.tasks = Some(board);
        self.input = InputMode::Tasks;
        self.dirty = true;
        vec![Effect::LocalMemory(LocalCmd::TasksLoad {
            pane: self.tab().focus,
            cwd,
            root: None,
            seq: self.board_seq,
        })]
    }

    /// `/tasks`: clears the composer and opens the board; nothing is sent.
    pub(super) fn tasks_submit(&mut self, id: PaneId) -> Vec<Effect> {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().clear();
        }
        self.open_board()
    }

    /// `/tasks` followed by text: says so and keeps the composer text.
    pub(super) fn tasks_refused(&mut self, id: PaneId) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.push_system_line(NO_ARGUMENTS.to_owned());
            self.dirty = true;
        }
    }

    pub(super) fn close_board(&mut self) {
        if self.tasks.as_ref().is_some_and(|b| b.creating.is_some()) {
            self.say_too(KEEPS_CREATING.to_owned());
        }
        // A launch that still waits for the file has nobody to open it for.
        let dropped = (self.tasks.as_mut().and_then(|b| b.relaunch.take())).map(|r| r.id);
        if let Some(id) = dropped {
            self.say_too(format!(
                "tasks: the launch of #{} was dropped; the board closed",
                id.0
            ));
        }
        // Facts still being read or waiting to be saved are lost with the board.
        let unsaved = self.tasks.as_ref().map(Board::unsaved).unwrap_or_default();
        if !unsaved.is_empty() {
            self.say_too(result::no_result_line(&unsaved));
        }
        // A save in flight goes on without the board; if it fails, these are
        // told then.
        let carried = (self.tasks.as_ref()).map_or_else(Vec::new, Board::writing_ids);
        let board_seq = self.tasks.as_ref().map_or(0, |b| b.seq);
        if !carried.is_empty() {
            let at = self
                .closed_writing
                .iter()
                .position(|(s, _)| *s == board_seq);
            let (_, ids) = match at {
                Some(at) => &mut self.closed_writing[at],
                None => {
                    self.closed_writing.push((board_seq, Vec::new()));
                    self.closed_writing.last_mut().expect("just pushed")
                }
            };
            for id in carried {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        // A board closed before its tasks came leaves what the last one kept.
        let left = self.tasks.as_ref().and_then(Board::memory);
        self.board_memory = left.or_else(|| self.board_memory.take());
        if self.input == InputMode::Tasks {
            self.input = InputMode::Terminal;
        }
        self.tasks = None;
    }

    /// Puts a reopened board back on its task, once its tasks are there and
    /// only if the user has not moved yet.
    fn restore_board(&mut self) {
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        let Some(was) = board.restore.take() else {
            return;
        };
        if board.repo.as_deref() != Some(was.repo.as_path()) || board.selected != 0 {
            return;
        }
        if let Some(id) = was.task {
            board.select(id);
        }
    }

    /// The notice without the close hint, for a dialog that opens by itself.
    pub(super) fn disarm_close(&mut self) {
        if let Some(board) = self.tasks.as_mut() {
            board.armed = false;
        }
        let Some(line) = self.notice.take() else {
            return;
        };
        let rest: Vec<&str> = line
            .split(" \u{b7} ")
            .filter(|p| *p != CLOSE_HINT)
            .collect();
        self.notice = (!rest.is_empty()).then(|| rest.join(" \u{b7} "));
    }

    /// Before a key: the close stays armed only while the notice still says so.
    pub(super) fn sync_armed(&mut self) {
        let shown = self
            .notice
            .as_deref()
            .is_some_and(|n| n.contains(CLOSE_HINT));
        if let Some(board) = self.tasks.as_mut() {
            board.armed &= shown;
        }
    }

    /// Esc or Ctrl+C in the column or on the tiles. A held key takes no step:
    /// it only keeps the hint it found on the screen.
    fn step_out(&mut self, armed: bool, held: bool) {
        if held {
            return self.arm(armed);
        }
        if self.tiles_focused() {
            return self.toggle_tiles();
        }
        match armed {
            true => self.leave_board(),
            false => self.arm(true),
        }
    }

    fn arm(&mut self, on: bool) {
        if let (true, Some(board)) = (on, self.tasks.as_mut()) {
            board.armed = !board.tiles_focus;
            self.notice = board.armed.then(|| CLOSE_HINT.to_owned());
        }
    }

    /// An answer of the `.lzr` thread about the tasks. Every outcome that
    /// needs a word is a notice; none is dropped.
    pub(super) fn on_tasks_reply(
        &mut self,
        seq: u64,
        (repo, plain, other): (Option<&Path>, bool, Option<&Path>),
        reply: &TasksReply,
    ) -> Vec<Effect> {
        self.dirty = true;
        // A chat's own read of its board is no board's and no launch's.
        if seq & chat_read::CHAT_READ != 0 && self.board_reads.contains_key(&seq) {
            return self.on_board_read(seq, repo, reply);
        }
        // The read of a launch is told apart by its token; an answer to any
        // other read, an older board's included, leaves the launch waiting.
        let own = (self.tasks.as_ref())
            .and_then(|b| b.relaunch.as_ref())
            .is_some_and(|r| r.token == seq);
        // An answer belongs to the board that asked: what an older board
        // saved or read ends no wait of this one and shows no tasks on it.
        let mine = own || self.tasks.as_ref().is_some_and(|b| b.seq == seq);
        let first = mine && self.tasks.as_ref().is_some_and(|b| b.repo.is_none());
        let above = repo.zip(other).filter(|_| mine);
        let wide = above
            .filter(|_| plain)
            .map(|(root, _)| self.whole_path(root));
        // Also when a repository that was there on open is gone.
        let asked = self.tasks.as_ref().and_then(|b| b.wide.clone());
        let known = asked.filter(|(path, _)| wide.as_ref() == Some(path));
        let opened = (above.filter(|_| first || wide.is_some() && known.is_none()))
            .map(|(root, other)| self.opened_line(root, plain, other));
        if let (true, Some(board), Some(repo)) = (mine, self.tasks.as_mut(), repo) {
            (board.repo, board.plain) = (Some(repo.to_path_buf()), plain);
            board.wide = known.or(wide.map(|path| (path, false)));
        }
        // Any answer but a load ends the save that waited for it.
        let ends_wait = mine && !matches!(reply, TasksReply::Loaded(_));
        let (focus, unrecorded, summary) = ends_wait
            .then_some(self.tasks.as_mut())
            .flatten()
            .map(|board| {
                board.saving = false;
                // Only a save that went through has put the facts in the file.
                let written = std::mem::take(&mut board.writing);
                if !matches!(reply, TasksReply::Saved { .. }) {
                    board.hold_again(written);
                }
                let (focus, recording) = (board.focus.take(), board.recording.take());
                (focus, recording, board.merge_line.take())
            })
            .unwrap_or_default();
        let after = ends_wait
            .then(|| self.tasks.as_mut().and_then(|b| b.after.take()))
            .flatten();
        // A read that did not come back refuses the launch that waited for it.
        let dropped = (own
            && matches!(
                reply,
                TasksReply::Failed(_) | TasksReply::Refused(_) | TasksReply::ReadOnly(_)
            ))
        .then(|| self.tasks.as_mut().and_then(|b| b.relaunch.take()))
        .flatten()
        .map(|r| format!("tasks: the launch of #{} was dropped", r.id.0));
        // Only the answer that carries the mark's own number is the mark's.
        let unmarked = (!matches!(reply, TasksReply::Loaded(_)))
            .then(|| self.marking.take_if(|m| m.seq == seq))
            .flatten();
        let mut effects = Vec::new();
        // A mark that met a changed file is tried once more on what is there.
        let (unmarked, retry) = match (unmarked, reply) {
            (Some(mark), TasksReply::Conflict(disk)) if !mark.retried => (
                None,
                Some((
                    Mark {
                        retried: true,
                        ..mark
                    },
                    disk,
                )),
            ),
            (mark, _) => (mark, None),
        };
        // The launch waits while its mark is retried; any other end lands it.
        let mut landed = (ends_wait && retry.is_none())
            .then(|| self.tasks.as_mut().and_then(Board::land))
            .flatten();
        let line = match reply {
            // A board that never had tasks stays open and says why.
            TasksReply::Refused(why) => {
                match self.tasks.as_mut().filter(|_| mine) {
                    Some(board) if !own && board.bare() => {
                        board.view = View::Refused(why.clone());
                    }
                    Some(_) => self.close_board(),
                    None => {}
                }
                Some(why.clone())
            }
            TasksReply::Loaded(store) => {
                let Some(board) = self.tasks.as_mut().filter(|_| mine) else {
                    return Vec::new();
                };
                board.show(store, None);
                // Only the read a launch asked for decides that launch.
                let mut refused = None;
                if let Some(r) = board.relaunch.take_if(|r| r.token == seq) {
                    (effects, refused) = self.noting(|app| app.launch_with(r.id, r.path, r.choice));
                }
                self.restore_board();
                effects.extend(self.measure(None));
                effects.extend(self.check_merge(false));
                let skipped = store.skipped();
                let skipped = (skipped > 0)
                    .then(|| format!("tasks: {skipped} unreadable record(s) left as they are"));
                let graph = graph::Graph::new(store);
                let cycle = (store.tasks.iter())
                    .any(|t| graph.wait_of(t.id) == graph::Wait::Cycle)
                    .then_some(CYCLE_FOUND);
                let rest = match (skipped, cycle) {
                    (Some(skipped), Some(cycle)) => Some(format!("{skipped} \u{b7} {cycle}")),
                    (skipped, cycle) => skipped.or_else(|| cycle.map(|c| format!("tasks: {c}"))),
                };
                join_lines(refused, rest)
            }
            TasksReply::ReadOnly(why) => {
                if let Some(board) = self.tasks.as_mut().filter(|_| mine) {
                    board.view = View::Blocked(why.line().to_owned());
                }
                Some(why.line().to_owned())
            }
            TasksReply::Conflict(disk) => {
                let keep = self.tasks.as_ref().and_then(Board::selected_id);
                let mut said = None;
                if mine {
                    self.reload(disk, keep);
                    (effects, said) = self.said_by(Self::apply_held);
                } else if let Some(board) = self.tasks.as_ref() {
                    // Another board's save met the file: this board reads it
                    // again, and nothing is saved on what it shows meanwhile.
                    effects = vec![Effect::LocalMemory(LocalCmd::TasksLoad {
                        pane: self.tab().focus,
                        cwd: board.cwd.clone(),
                        root: board.repo.clone(),
                        seq: board.seq,
                    })];
                }
                // With the board closed, there is no "again" to show.
                let open = self.tasks.is_some();
                let line = [CONFLICT_CLOSED, CONFLICT][usize::from(open)].to_owned();
                Some(said.map_or(line.clone(), |said| join_notices(&line, &said)))
            }
            // Another board's save shows no tasks here; only its warning stays.
            TasksReply::Saved { gitignore, .. } if !mine => {
                gitignore.as_ref().and_then(|g| g.line())
            }
            TasksReply::Saved { store, gitignore } => {
                let before = self.tasks.as_ref().and_then(|b| b.store().cloned());
                let kept = self.tasks.as_ref().and_then(Board::selected_id);
                self.reload(store, focus.or(kept));
                let freed =
                    (before.as_ref()).map_or_else(Vec::new, |b| graph::freed_by_done(b, store));
                // In a plain folder no branch has anything to read.
                let before = before.filter(|_| !self.on_plain());
                let finished = before.map_or_else(Vec::new, |b| result::newly_done(&b, store));
                let unblocked = self.announce_unblocked(store, &freed, summary);
                // A squash merge of a blocker leaves what is built on it behind.
                let squash = stack::squash_line(store, &finished).map(|l| format!("tasks: {l}"));
                let unblocked = match (unblocked, squash) {
                    (Some(first), Some(then)) => Some(join_notices(&first, &then)),
                    (first, then) => first.or(then),
                };
                // A deleted task keeps no agent link; the tasks of another
                // repository are not in this store.
                if let Some(board) = self.tasks.as_ref() {
                    (self.task_links).retain(|key, _| {
                        key.repo != board.repo() || store.tasks.iter().any(|t| t.id == key.id)
                    });
                }
                let launched;
                (effects, launched) = match after {
                    Some(at) => self.noting(|app| app.launch_after_save(at)),
                    None => (Vec::new(), None),
                };
                let (facts, said) = self.said_by(|app| {
                    let mut effects = app.read_facts(&finished);
                    effects.extend(app.apply_held());
                    effects
                });
                effects.extend(facts);
                effects.extend(self.offer_next());
                let line = join_lines(
                    join_lines(launched, unblocked),
                    gitignore.as_ref().and_then(|g| g.line()),
                );
                match (line, said) {
                    (Some(line), Some(said)) => Some(join_notices(&line, &said)),
                    (line, said) => line.or(said),
                }
            }
            TasksReply::Failed(failure) => {
                let line = failure_line(failure);
                if let Some(board) = self.tasks.as_mut().filter(|b| mine && b.loading_now()) {
                    board.view = View::Blocked(line.clone());
                }
                Some(line)
            }
        };
        let mut line = line;
        // The answer of the save a closed board did not wait for: it carries
        // that board's number. Said when it did not go through, forgotten
        // when it did.
        let answers_a_save = !matches!(reply, TasksReply::Loaded(_));
        // A save that did not happen leaves a worktree nobody recorded.
        let lost = answers_a_save && !matches!(reply, TasksReply::Saved { .. });
        if let Some(at) =
            (self.closed_writing.iter().position(|(s, _)| *s == seq)).filter(|_| answers_a_save)
        {
            let (_, ids) = self.closed_writing.remove(at);
            if !ids.is_empty() && lost {
                let said = result::no_result_line(&ids);
                line = Some(line.map_or(said.clone(), |l| join_notices(&l, &said)));
            }
        }
        let mut retried_gone = None;
        if let Some((mark, disk)) = retry {
            let id = mark.id;
            let sent = self.mark_doing(mark, disk.clone());
            if sent.is_empty() {
                // Nothing to wait for: the launch lands now.
                landed = (mine.then(|| self.tasks.as_mut().and_then(Board::land))).flatten();
                retried_gone = Some(id);
            } else {
                line = Some(format!(
                    "tasks: #{} changed on disk; marking it doing again",
                    id.0
                ));
            }
            effects.extend(sent);
        }
        let disk = if matches!(reply, TasksReply::Conflict(_)) {
            " (the file changed on disk)"
        } else {
            ""
        };
        let unmarked = unmarked.map(|mark| {
            format!(
                "tasks: the agent opened but #{} was not marked doing{disk}",
                mark.id.0
            )
        });
        let unmarked = unmarked.or_else(|| {
            retried_gone.map(|id| {
                format!(
                    "tasks: the agent opened but #{} was not marked doing (it is gone)",
                    id.0
                )
            })
        });
        let line = if let TasksReply::Refused(_) | TasksReply::ReadOnly(_) = reply {
            join_lines(unrecorded.or(unmarked), line)
        } else if lost {
            unrecorded.or(unmarked).or(line)
        } else {
            line
        };
        let line = join_lines(opened, join_lines(line, dropped));
        if line.is_some() {
            self.notice = line;
        }
        if let Some(pane) = landed {
            self.show_landed(pane);
        }
        effects
    }

    /// Runs `f` and gives back what it said, leaving the notice as it was.
    fn said_by<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> (T, Option<String>) {
        let shown = self.notice.take();
        let out = f(self);
        let said = std::mem::replace(&mut self.notice, shown);
        (out, said)
    }

    /// Adds `line` after the notice that shows, as `a · b`, instead of
    /// replacing it.
    pub(super) fn say_too(&mut self, line: String) {
        self.notice = Some(match self.notice.take() {
            Some(old) => join_notices(&old, &line),
            None => line,
        });
    }

    /// Selects the first of the `freed` tasks in column order and says which
    /// are free, after `summary` when the merge check had one. Starts nothing.
    /// With nobody freed it gives the summary back, so no line is lost.
    fn announce_unblocked(
        &mut self,
        store: &Store,
        freed: &[TaskId],
        summary: Option<String>,
    ) -> Option<String> {
        let listed: Vec<TaskId> = (tiles::ordered(&store.tasks).into_iter())
            .map(|t| t.id)
            .filter(|id| freed.contains(id))
            .collect();
        let Some(first) = listed.first().copied() else {
            return summary;
        };
        if let Some(board) = self.tasks.as_mut() {
            board.select(first);
        }
        let names: Vec<String> = listed.iter().map(|id| format!("#{}", id.0)).collect();
        let verb = if names.len() == 1 { "is" } else { "are" };
        let text = format!("{} {verb} unblocked", names.join(", "));
        Some(match summary {
            Some(done) => format!("{done} \u{b7} {text}"),
            None => format!("tasks: {text}"),
        })
    }

    /// Runs `f` and returns what it did and the notice it set, if any; the
    /// notice that was shown before stays as it was.
    fn noting(
        &mut self,
        f: impl FnOnce(&mut Self) -> Vec<Effect>,
    ) -> (Vec<Effect>, Option<String>) {
        let before = self.notice.take();
        let effects = f(self);
        let set = std::mem::replace(&mut self.notice, before);
        (effects, set)
    }

    /// Asks the git thread for the sizes of the task worktrees, and `extra`.
    fn measure(&mut self, extra: Option<String>) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let trees = (board.store().filter(|_| !board.plain)).map_or_else(Vec::new, |store| {
            store
                .tasks
                .iter()
                .filter_map(|t| t.worktree.clone())
                .collect()
        });
        let paths: Vec<String> = trees.into_iter().chain(extra).collect();
        board.sizes = paths.is_empty().then(Vec::new);
        if board.sizes.is_some() {
            return Vec::new();
        }
        self.board_seq += 1;
        board.measured = self.board_seq;
        let seq = self.board_seq;
        vec![Effect::TaskGit(TaskGitCmd::Sizes { seq, paths })]
    }

    /// An answer of the git thread: sizes for the board, a worktree to record,
    /// or why there is none. Every failure is a notice.
    pub(super) fn on_task_git(&mut self, reply: &TaskGitReply) -> Vec<Effect> {
        self.dirty = true;
        match reply {
            TaskGitReply::Sizes { seq, sizes } => {
                if let Some(board) = self.tasks.as_mut().filter(|b| b.measured == *seq) {
                    board.sizes = Some(sizes.clone());
                }
                Vec::new()
            }
            TaskGitReply::Agents { seq, found } => {
                if let Some(board) = self.tasks.as_mut().filter(|b| b.seq == *seq) {
                    board.detected.clone_from(found);
                }
                Vec::new()
            }
            TaskGitReply::Commits { seq, token, unborn } => {
                self.on_commits((*seq, *token), *unborn);
                Vec::new()
            }
            TaskGitReply::Prepared { seq, made } => {
                self.on_prepared(*seq, made);
                Vec::new()
            }
            TaskGitReply::Merged { seq, found } => self.on_merged(*seq, found),
            TaskGitReply::Brought { seq, id, outcome } => self.on_brought(*seq, *id, outcome),
            TaskGitReply::Facts { seq, found } => self.on_facts(*seq, found),
            TaskGitReply::Context {
                pane,
                id,
                token,
                made,
            } => self.on_task_context(*pane, (*id, *token), made.as_ref()),
            TaskGitReply::Cleaned {
                seq,
                id,
                verdict,
                done,
            } => self.on_cleaned(*seq, *id, verdict, done),
            TaskGitReply::Failed { seq, reason } => {
                // Only the failure of the creation this board waits for ends it.
                if let Some(board) = self.tasks.as_mut().filter(|b| b.seq == *seq) {
                    board.creating = None;
                    board.after = None;
                    board.preparing = None;
                }
                let checking = |b: &&mut Board| b.checking.map(|c| c.0) == Some(*seq);
                if let Some(board) = self.tasks.as_mut().filter(checking) {
                    board.checking = None;
                }
                if let Some(board) = self.tasks.as_mut()
                    && matches!(&board.mode, Mode::Bring(_, step) if step.waits_for(*seq))
                {
                    board.mode = Mode::Nav;
                }
                let cleaning = |b: &&mut Board| b.cleaning.map(|c| c.0) == Some(*seq);
                self.removals.remove(seq);
                if let Some(board) = self.tasks.as_mut() {
                    board.reading.retain(|r| r.0 != *seq);
                }
                if let Some(board) = self.tasks.as_mut().filter(cleaning) {
                    // A look that failed leaves no question to answer.
                    if matches!(board.mode, Mode::Clean(..)) {
                        board.mode = Mode::Nav;
                    }
                    board.cleaning = None;
                }
                self.notice = Some(reason.clone());
                Vec::new()
            }
            TaskGitReply::Added {
                seq,
                id,
                branch,
                path,
                base,
                start,
                stacked_on,
            } => {
                let board = self.tasks.as_mut().filter(|b| b.seq == *seq);
                let after = board.and_then(|b| {
                    b.creating = None;
                    b.after.take()
                });
                let (b, p) = (branch.clone(), path.clone());
                let (base, start, stacked_on) = (base.clone(), start.clone(), *stacked_on);
                let has = self.tasks.as_ref().is_some_and(|board| {
                    board
                        .tasks()
                        .iter()
                        .any(|t| t.id == *id && t.worktree.is_some())
                });
                self.gone_trees.remove(path);
                if has {
                    self.notice = Some(format!(
                        "tasks: #{} already has a worktree; {path} was not recorded",
                        id.0
                    ));
                    return Vec::new();
                }
                let task_id = *id;
                let mut effects = self.save_with(move |store, now| {
                    let task = store.tasks.iter_mut().find(|t| t.id == task_id);
                    let task = task.ok_or(GONE)?;
                    (task.branch, task.worktree, task.base) = (Some(b), Some(p), Some(base));
                    task.extra.insert("start".to_owned(), Value::String(start));
                    // The reply says what was asked for, even if the blocker is
                    // gone by now: ids are never reused.
                    if let Some(blocker) = stacked_on {
                        let key = stack::STACKED_ON.to_owned();
                        task.extra.insert(key, Value::from(blocker.0));
                    }
                    task.updated = now;
                    Ok(None)
                });
                let lost = format!(
                    "tasks: worktree {path} (branch {branch}) was created but not recorded; press s on the task to record it"
                );
                if effects.is_empty() {
                    self.notice = Some(lost);
                } else {
                    self.notice = Some(format!("tasks: created {branch}"));
                    if let Some(board) = self.tasks.as_mut() {
                        board.recording = Some(lost);
                        board.after = after;
                    }
                    effects.extend(self.measure(Some(path.clone())));
                }
                effects
            }
        }
    }

    /// Shows `store` on the open board, with `focus` selected when it is there.
    fn reload(&mut self, store: &Store, focus: Option<TaskId>) {
        if let Some(board) = self.tasks.as_mut().filter(|b| !b.loading_now()) {
            board.show(store, focus);
        }
    }

    /// A key on the board. Nothing here reaches a pane; a key that does
    /// nothing says so, once for a held one.
    pub(super) fn on_board_key(&mut self, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if self.typed_for_cut_line(key, held) {
            return Vec::new();
        }
        let no = key.code == KeyCode::Char('n') && key.modifiers.is_empty() && !held;
        let texts = |b: &Board| matches!(b.mode, Mode::Field(..) | Mode::Input(..));
        let after_n = no && !self.tasks.as_ref().is_some_and(texts);
        if self.takes_number(key, held) {
            return self.offer_next();
        }
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let armed = std::mem::take(&mut board.armed);
        let mut effects = match std::mem::replace(&mut board.mode, Mode::Nav) {
            Mode::Nav => self.on_nav_key(key, held, armed),
            Mode::Field(edit, field, fresh) => self.on_field_key((edit, field, fresh), key, held),
            Mode::Move(id) => self.on_move_key(id, key, held),
            Mode::Delete(id) => self.on_delete_key(id, key, held),
            Mode::Start(id) => self.on_start_key(id, key, held),
            Mode::Forget(id) => self.on_forget_key(id, key, held),
            Mode::Pick(id, choice) => self.on_pick_key(id, choice, key, held),
            Mode::Shared(id, choice, line, armed) => {
                self.on_shared_key((id, choice, line, armed), key, held)
            }
            Mode::Wide(launch, armed) => self.on_wide_key((launch, armed), key, held),
            Mode::Stop(id, program, pane) => self.on_stop_key((id, program, pane), key, held),
            Mode::Input(aim, field, fresh) => self.on_input_key((aim, field, fresh), key, held),
            Mode::Clean(id, armed) => self.on_clean_key((id, armed), key, held),
            Mode::Bring(id, step) => self.on_bring_key((id, step), key, held),
            Mode::Deps(id, at, chosen) => self.on_deps_key((id, at, chosen), key, held),
            Mode::Early(id, choice) => self.on_early_key(id, choice, key, held),
            Mode::Result(id) => self.on_result_key(id, key, held),
            Mode::Loadout(lines) => self.on_loadout_key(lines, held),
            Mode::Kit(id, kit, left) => self.on_kit_key((id, kit, left), key, held),
            Mode::Prepare(resume, at) => self.on_prepare_key((resume, at), key, held),
        };
        if after_n {
            self.cut(reach::TITLE_KEYS, Some(false));
        }
        effects.extend(self.offer_next());
        effects
    }

    fn on_nav_key(&mut self, key: &KeyEvent, held: bool, armed: bool) -> Vec<Effect> {
        let plain = matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT);
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        // The `y` after a command may be for the question it was to open: the
        // one on the card starts its delay again.
        if let (KeyCode::Char(c), Some(board)) = (key.code, self.tasks.as_ref())
            && !matches!(c, 'y' | 'n')
        {
            board.drawn.clear();
        }
        match key.code {
            _ if ctrl_c => self.step_out(armed, held),
            KeyCode::Esc if plain => self.step_out(armed, held),
            KeyCode::Up | KeyCode::Char('k') if plain => self.move_selection(false),
            KeyCode::Down | KeyCode::Char('j') if plain => self.move_selection(true),
            KeyCode::Tab if plain && !held => self.toggle_tiles(),
            KeyCode::Char('l' | 'v' | 'h' | 'R') if plain && !held && self.refuses_keys() => {}
            KeyCode::Char('l') if plain && !held => self.open_loadout_view(),
            KeyCode::Char('i') if plain && !held => self.begin_input(),
            KeyCode::Char('o') if plain && !held => return self.open_beside(),
            KeyCode::Char('z') if plain && !held => self.enlarge_chat(),
            KeyCode::Char('p') if plain && !held => self.go_to_next(),
            KeyCode::Char('y' | 'n') if key.modifiers.is_empty() && held => {}
            KeyCode::Char(c @ ('y' | 'n')) if key.modifiers.is_empty() => {
                return self.answer_on_card(c == 'y');
            }
            KeyCode::Char('R') if plain && !held => return self.check_merge(true),
            KeyCode::Char('v') if plain && !held => self.open_result(),
            KeyCode::Char('h') if plain && !held => return self.hand_over(),
            KeyCode::PageDown | KeyCode::Char(']') if plain => self.scroll_tiles(true, None),
            KeyCode::PageUp | KeyCode::Char('[') if plain => self.scroll_tiles(false, None),
            // A held key opens nothing: its repeats would be typed into it.
            KeyCode::Char(c @ ('+' | 'r' | 'm' | 'M' | 'd' | 'b' | 's' | 'a' | 'x' | 'c'))
                if plain && !held =>
            {
                return self.begin(c);
            }
            KeyCode::Enter if plain && !held => return self.go_to_picked(false),
            KeyCode::Char('g') if plain && !held => return self.go_to_picked(true),
            KeyCode::Enter if plain => {}
            _ if !held => self.notice = Some(self.keys_line()),
            _ => {}
        }
        Vec::new()
    }
    /// `+`, `r`, `m`, `d` or `s`: opens the field, chooser or confirmation, or says
    /// why it cannot.
    fn begin(&mut self, key: char) -> Vec<Effect> {
        // With a tile picked, `b` and `M` are about that agent's task.
        if matches!(key, 'b' | 'M') && self.tiles_focused() {
            let Some(tile) = self.picked_tile() else {
                return Vec::new();
            };
            let Some(owner) = tile.task else {
                self.notice = Some(self.no_task_line(tile.key.pane(), NO_TASK).to_owned());
                return Vec::new();
            };
            if let Some(board) = self.tasks.as_mut() {
                board.select(owner);
            }
        }
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let gone = |t: &Task| {
            t.worktree
                .as_ref()
                .is_some_and(|w| self.gone_trees.contains(w))
        };
        if let Some(why) = board.not_here(key) {
            self.notice = Some(why);
            return Vec::new();
        }
        let task = board.selected().map(|n| board.tasks()[n]);
        let refusal = match (board.store(), task) {
            _ if board.creating.is_some() => Some(CREATING),
            _ if board.cleaning.is_some_and(|c| c.2) => Some(cleanup::CLEANING),
            _ if board.launching.is_some() && key != 'x' => Some(launch::LAUNCHING),
            _ if board.saving => Some(SAVING),
            (None, _) if board.blocked().is_some() => Some(READ_ONLY),
            (None, _) => Some(READING),
            (_, None) if key != '+' => Some(NONE_SELECTED),
            (Some(store), Some(t)) if key == 'b' && graph::items(store, t.id).len() < 2 => {
                Some(deps::NO_OTHER)
            }
            (_, Some(t)) if key == 'd' && board.tree_of(t).is_some() && !gone(t) => {
                Some(HAS_WORKTREE)
            }
            (_, Some(t)) if key == 's' && t.worktree.is_some() && !gone(t) => Some(HAS_ONE),
            (_, Some(t)) if key == 'x' && self.live_term(t.id).is_none() => {
                Some(if self.running_pane(t.id).is_some() {
                    launch::STOP_CHAT
                } else {
                    launch::NO_LIVE
                })
            }
            _ => None,
        };
        if key == 'M' && refusal.is_none() {
            let id = task.map(|t| t.id);
            return id.map_or_else(Vec::new, |id| self.begin_bring(id));
        }
        if key == 'c' && refusal.is_none() {
            let id = task.map(|t| t.id);
            return id.map_or_else(Vec::new, |id| self.begin_clean(id));
        }
        if let ('s', Some(t), None) = (key, task, refusal)
            && !gone(t)
        {
            let id = t.id;
            return self.ask_commits(id, None);
        }
        let mode = match (key, task) {
            ('b', Some(t)) => board
                .store()
                .map_or(Mode::Nav, |store| deps::open(store, t)),
            ('r', Some(t)) => Mode::Field(Edit::Rename(t.id), Field::new(&t.title), true),
            ('m', Some(t)) => Mode::Move(t.id),
            ('d', Some(t)) => Mode::Delete(t.id),
            ('s', Some(t)) if gone(t) => Mode::Forget(t.id),
            ('s', Some(t)) => Mode::Start(t.id),
            ('a', Some(t)) => Mode::Pick(t.id, Choice::first(Some(t))),
            ('x', Some(t)) => {
                let (pane, program) = self.live_term(t.id).unwrap_or((PaneId::FIRST, "agent"));
                Mode::Stop(t.id, program, pane)
            }
            _ => Mode::Field(Edit::Create, Field::new(""), true),
        };
        let mut effects = Vec::new();
        if matches!(mode, Mode::Pick(..)) {
            effects.push(Effect::TaskGit(TaskGitCmd::Agents { seq: board.seq }));
        }
        let kits = (key == 'a').then(|| self.ai.agent_kits().to_vec());
        match (refusal, self.tasks.as_mut()) {
            (Some(line), _) => self.notice = Some(line.to_owned()),
            (None, Some(board)) => {
                (board.mode, board.opened) = (mode, None);
                if let Some(kits) = kits {
                    board.kits = kits;
                }
            }
            _ => {}
        }
        if refusal.is_some() {
            Vec::new()
        } else {
            effects
        }
    }

    /// Puts `mode` back after a key that left it open.
    fn keep(&mut self, mode: Mode) -> Vec<Effect> {
        if let Some(board) = self.tasks.as_mut() {
            board.mode = mode;
        }
        Vec::new()
    }

    fn on_field_key(
        &mut self,
        (edit, mut field, fresh): (Edit, Field, bool),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        // The repeats of the key that opened the field are not typed into it.
        if held && fresh {
            return self.keep(Mode::Field(edit, field, true));
        }
        let before = field.char_count();
        let text = match field.on_key(key, held) {
            Outcome::Cancel => return Vec::new(),
            Outcome::Typing => {
                // Said once, on the character that crosses the limit.
                let title = !matches!(edit, Edit::Note(_) | Edit::KitName(..));
                let crossed = title && before <= TITLE_MAX && field.char_count() > TITLE_MAX;
                self.notice = crossed.then(|| title_line(TitleError::TooLong).to_owned());
                return self.keep(Mode::Field(edit, field, false));
            }
            Outcome::Unbound => {
                self.notice = (!held).then(|| FIELD_KEYS.to_owned());
                return self.keep(Mode::Field(edit, field, fresh));
            }
            Outcome::Full => {
                self.notice = Some(FIELD_FULL.to_owned());
                return self.keep(Mode::Field(edit, field, false));
            }
            Outcome::Submit(text) => text,
        };
        let rename = match edit {
            Edit::Note(id) => return self.save_note(id, &text),
            Edit::KitName(id, choice) => return self.name_kit(id, choice, (edit, field), &text),
            Edit::Create => None,
            Edit::Rename(id) => Some(id),
        };
        let title = match clean_title(&text) {
            Ok(title) => title,
            Err(why) => {
                self.notice = Some(title_line(why).to_owned());
                return self.keep(Mode::Field(edit, field, false));
            }
        };
        let no_ids = [NO_IDS, plain::NO_IDS][usize::from(self.on_plain())];
        match rename {
            None => self.save_with(|store, now| {
                let id = TaskId::take(&mut store.next_id).map_err(|_| no_ids)?;
                store
                    .tasks
                    .push(Task::new(id, &title, now).map_err(title_line)?);
                Ok(Some(id))
            }),
            Some(id) => self.change(id, |task| {
                if task.title == title {
                    return Err(UNCHANGED);
                }
                task.title = title;
                Ok(())
            }),
        }
    }

    fn on_move_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        let state = match key.code {
            KeyCode::Char(c) if plain => c
                .to_digit(10)
                .and_then(|n| TaskState::ALL.get(usize::try_from(n).ok()?.checked_sub(1)?)),
            _ => None,
        };
        match (state, key.code) {
            (Some(&state), _) if !held => {
                if state == TaskState::Done {
                    self.offer(id);
                }
                self.change(id, move |task| {
                    if task.state == state {
                        return Err(SAME_STATE);
                    }
                    task.state = state;
                    Ok(())
                })
            }
            (None, KeyCode::Esc) if plain => Vec::new(),
            _ if ctrl_c => Vec::new(),
            _ => {
                self.notice = (!held).then(|| MOVE_KEYS.to_owned());
                self.keep(Mode::Move(id))
            }
        }
    }

    /// Only `y` deletes; any other key keeps the task.
    fn on_delete_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Delete(id));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(KEPT.to_owned());
            return Vec::new();
        }
        if self.tasks.as_ref().is_some_and(|b| b.saving) {
            self.notice = Some(SAVING.to_owned());
            return self.keep(Mode::Delete(id));
        }
        let gone = self.gone_trees.clone();
        let plain = self.on_plain();
        self.delete_notice(id);
        self.save_with(move |store, now| {
            let at = store.tasks.iter().position(|t| t.id == id).ok_or(GONE)?;
            let tree = store.tasks[at].worktree.as_ref().filter(|_| !plain);
            if tree.is_some_and(|w| !gone.contains(w)) {
                return Err(HAS_WORKTREE);
            }
            let done = store.tasks.remove(at).state == TaskState::Done;
            // Nobody waits on a done task: its edges go. A task that is not
            // done keeps them, so its dependents stay blocked.
            for task in store
                .tasks
                .iter_mut()
                .filter(|t| done && t.blocked_by.contains(&id))
            {
                task.blocked_by.retain(|b| *b != id);
                task.updated = now;
            }
            Ok(None)
        })
    }

    /// What a delete leaves behind for the tasks that wait on `id`.
    fn delete_notice(&mut self, id: TaskId) {
        let Some(store) = self.tasks.as_ref().and_then(Board::store) else {
            return;
        };
        let ids = |list: Vec<TaskId>| {
            let names: Vec<String> = list.iter().map(|t| format!("#{}", t.0)).collect();
            (!list.is_empty()).then(|| (names.join(", "), list.len()))
        };
        let done = store
            .tasks
            .iter()
            .any(|t| t.id == id && t.state == TaskState::Done);
        let edges: Vec<TaskId> = (store.tasks.iter())
            .filter(|t| t.blocked_by.contains(&id))
            .map(|t| t.id)
            .collect();
        self.notice = if done {
            ids(edges).map(|(names, n)| {
                let s = if n == 1 { "" } else { "s" };
                format!(
                    "tasks: #{} removed from the waiting list{s} of {names}",
                    id.0
                )
            })
        } else {
            let waiting = graph::dependents(store, id);
            ids(waiting).map(|(names, n)| {
                let stays = if n == 1 { "stays" } else { "stay" };
                format!(
                    "tasks: {names} {stays} blocked on #{} (deleted); b removes the edge",
                    id.0
                )
            })
        };
    }

    /// Only `y` forgets the record of a worktree whose folder is gone.
    fn on_forget_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Forget(id));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(KEPT.to_owned());
            return Vec::new();
        }
        self.change(id, |task| {
            (task.branch, task.worktree, task.base) = (None, None, None);
            task.extra.remove("start");
            task.extra.remove(stack::STACKED_ON);
            Ok(())
        })
    }

    /// Only an unmodified `y` that is not a held key asks git for the worktree.
    fn on_start_key(&mut self, id: TaskId, key: &KeyEvent, held: bool) -> Vec<Effect> {
        let armed = self.tasks.as_ref().and_then(|b| b.start_armed);
        let again = Some((self.now() + ASK_ARM_DELAY, true));
        if prepare::too_soon(self.now(), armed.map(|(at, _)| at), key, held) {
            let after_y = armed.is_some_and(|(_, after_y)| after_y);
            if let Some(board) = self.tasks.as_mut().filter(|_| after_y) {
                board.start_armed = again;
            }
            if !held || after_y {
                self.notice = Some(crate::app::run::JUST_OPENED.to_owned());
            }
            return self.keep(Mode::Start(id));
        }
        if let Some(board) = self.tasks.as_mut() {
            board.start_armed = None;
        }
        let launch = self.tasks.as_mut().and_then(|b| b.after.take());
        let task = self.tasks.as_ref().and_then(|b| {
            let store = b.store()?;
            let task = store.tasks.iter().find(|t| t.id == id)?;
            // Only what the prompt offered: `f` is any other key without it.
            let from = stack::stackable(store, id);
            Some((
                (b.seq, b.cwd.clone(), task.title.clone()),
                task.worktree.is_some(),
                from,
            ))
        });
        let plain = |c| (key.code, key.modifiers) == (KeyCode::Char(c), KeyModifiers::NONE);
        let ((seq, cwd, title), has, from) = match task {
            Some((found, has, _)) if plain('y') => (found, has, None),
            Some((found, has, from @ Some(_))) if plain('f') => (found, has, from),
            Some(_) => {
                self.notice = Some(NOT_CREATED.to_owned());
                return Vec::new();
            }
            None => {
                self.notice = Some(GONE.to_owned());
                return Vec::new();
            }
        };
        if has {
            self.notice = Some(HAS_ONE.to_owned());
            return Vec::new();
        }
        if let Some(board) = self.tasks.as_mut() {
            board.creating = Some(id);
            board.after = launch;
        }
        vec![Effect::TaskGit(TaskGitCmd::Add {
            seq,
            cwd,
            id,
            title,
            from,
        })]
    }

    /// Edits the task `id` and saves.
    fn change(
        &mut self,
        id: TaskId,
        edit: impl FnOnce(&mut Task) -> Result<(), &'static str>,
    ) -> Vec<Effect> {
        self.save_with(Self::task_edit(id, edit))
    }

    /// The store edit that changes task `id`.
    fn task_edit(
        id: TaskId,
        edit: impl FnOnce(&mut Task) -> Result<(), &'static str>,
    ) -> impl FnOnce(&mut Store, i64) -> Result<Option<TaskId>, &'static str> {
        move |store, now| {
            let task = store.tasks.iter_mut().find(|t| t.id == id).ok_or(GONE)?;
            edit(task)?;
            task.updated = now;
            Ok(Some(id))
        }
    }

    /// Applies `edit` to a copy of the store and sends it to be saved at the
    /// `rev` it was read at. The board changes when the save comes back, so a
    /// conflict or a failure leaves it as the disk is. `edit` returns the task
    /// to select afterwards, or the line that says why it cannot.
    fn save_with(
        &mut self,
        edit: impl FnOnce(&mut Store, i64) -> Result<Option<TaskId>, &'static str>,
    ) -> Vec<Effect> {
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let (repo, cwd) = (board.repo().to_path_buf(), board.cwd.clone());
        let Some(store) = board.store().cloned() else {
            self.notice = Some(READING.to_owned());
            return Vec::new();
        };
        self.save_in((&repo, cwd), store, edit)
    }

    /// Sends `store` edited by `edit` to be saved in `repo`, the one of `cwd`,
    /// at the `rev` it was read at; the board waits for the answer when it is
    /// open on that repository. The board of another one does not: the answer
    /// would put these tasks on it.
    fn save_in(
        &mut self,
        (repo, cwd): (&Path, String),
        mut store: Store,
        edit: impl FnOnce(&mut Store, i64) -> Result<Option<TaskId>, &'static str>,
    ) -> Vec<Effect> {
        let (now, pane) = ((self.wall)(), self.tab().focus);
        match edit(&mut store, now) {
            Ok(focus) => {
                let mut seq = 0;
                if let Some(board) = self.tasks.as_mut().filter(|b| b.is_of(repo, &cwd)) {
                    (board.saving, board.focus, seq) = (true, focus, board.seq);
                }
                vec![Effect::LocalMemory(LocalCmd::TasksSave {
                    pane,
                    cwd,
                    root: repo.to_path_buf(),
                    store,
                    seq,
                })]
            }
            Err(line) => {
                self.notice = Some(line.to_owned());
                Vec::new()
            }
        }
    }

    /// A paste: text in the title field, a notice anywhere else.
    pub(super) fn on_board_paste(&mut self, text: &str) -> Vec<Effect> {
        self.dirty = true;
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        board.armed = false;
        let (field, fresh, title) = match &mut board.mode {
            Mode::Field(_, field, fresh) => (field, fresh, true),
            Mode::Input(_, field, fresh) => (field, fresh, false),
            mode => {
                let said = match mode {
                    Mode::Nav => PASTE_DROPPED,
                    _ => PASTE_IN_QUESTION,
                };
                self.cut(reach::TITLE_KEYS, Some(true));
                self.notice = Some(said.to_owned());
                return Vec::new();
            }
        };
        let before = field.char_count();
        let cut = field.paste(text);
        *fresh = false;
        let crossed = title && before <= TITLE_MAX && field.char_count() > TITLE_MAX;
        self.notice = if cut {
            Some(PASTE_CUT.to_owned())
        } else {
            crossed.then(|| title_line(TitleError::TooLong).to_owned())
        };
        Vec::new()
    }

    fn move_selection(&mut self, down: bool) {
        if self.tiles_focused() {
            return self.move_tile(down);
        }
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        board.away = false;
        if let Some(at) = board.selected() {
            let last = board.tasks().len() - 1;
            board.selected = if down {
                (at + 1).min(last)
            } else {
                at.saturating_sub(1)
            };
        }
    }
}

impl App {
    /// Tab: the arrows pick tiles, or tasks again.
    fn toggle_tiles(&mut self) {
        let tiles = self.board_tiles();
        let first = self.tiles_view(tiles.len()).first;
        let mine = self.sought();
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        board.away = false;
        if board.tiles_focus {
            board.tiles_focus = false;
        } else if tiles.is_empty() {
            self.notice = Some(NO_TILES.to_owned());
        } else {
            // A tile of the selected task, the one picked before if it is one.
            // With no agent there, the tile picked before, else the first in
            // view.
            let task = board.selected_id();
            let kept = |t: &&Tile| Some(t.key) == board.tile && (mine.is_none() || t.task == task);
            let kept = tiles.iter().find(kept).map(|t| t.key).or(mine);
            board.tile = kept.or(tiles.get(first).map(|t| t.key));
            board.tiles_focus = true;
        }
    }

    fn tiles_focused(&self) -> bool {
        self.tasks.as_ref().is_some_and(|b| b.tiles_focus)
    }

    /// Enter and `g` (`tab`): the agent of the picked tile or of the task.
    fn go_to_picked(&mut self, tab: bool) -> Vec<Effect> {
        if !self.tiles_focused() {
            return self.go_to_task(tab);
        }
        if let Some(tile) = self.picked_tile() {
            self.go_to_agent(tile.key.pane(), tab);
        }
        Vec::new()
    }

    /// Up and Down with the tiles in focus: the next or previous tile.
    fn move_tile(&mut self, down: bool) {
        let tiles = self.board_tiles();
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        board.away = false;
        let at = board
            .tile
            .and_then(|k| tiles.iter().position(|t| t.key == k));
        let next = match at {
            Some(at) if down => (at + 1).min(tiles.len().saturating_sub(1)),
            Some(at) => at.saturating_sub(1),
            None => 0,
        };
        if let Some(tile) = tiles.get(next) {
            board.tile = Some(tile.key);
        }
    }

    /// The tile `i`, `y` and `n` act on, or why there is none.
    fn picked_tile(&mut self) -> Option<Tile> {
        let Some(key) = self.board_target() else {
            let why = match self.tasks.as_ref()? {
                board if board.tiles_focus => PICK_A_TILE,
                board if board.selected().is_none() => NONE_SELECTED,
                _ => launch::NO_AGENT,
            };
            self.notice = Some(why.to_owned());
            return None;
        };
        let tile = self.board_tiles().into_iter().find(|t| t.key == key);
        if tile.is_none() {
            self.notice = Some(NO_TILE.to_owned());
        }
        tile
    }

    /// Why the tile of `pane` has no task on this board: `none` when its agent
    /// works for no task at all.
    fn no_task_line(&self, pane: PaneId, none: &'static str) -> &'static str {
        let known = self.tasks.as_ref().is_some_and(|b| b.repo.is_some());
        match (self.task_of(pane), known) {
            (None, _) => none,
            (Some(_), true) if self.on_plain() => plain::ELSEWHERE,
            (Some(_), true) => ELSEWHERE,
            (Some(_), false) => READING,
        }
    }

    /// `l`: the effective-set view of the picked chat tile, or of the selected
    /// task's live chat; a notice says why when there is none.
    fn open_loadout_view(&mut self) {
        let picked = self
            .tasks
            .as_ref()
            .filter(|b| b.tiles_focus)
            .and_then(|b| b.tile);
        let pane = match picked {
            Some(AgentKey::Chat(pane)) => Some(pane),
            Some(AgentKey::Worker(..)) => None,
            None => self
                .tasks
                .as_ref()
                .and_then(|b| b.selected().map(|n| b.tasks()[n].id))
                .and_then(|id| self.live_chat(id)),
        };
        let chat = pane.filter(|p| self.panes.get(p).and_then(PaneState::chat_state).is_some());
        let Some(pane) = chat else {
            self.notice = Some(NO_CHAT_FOR_VIEW.to_owned());
            return;
        };
        let lines = self.loadout_view_lines(pane);
        if let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Loadout(lines);
        }
    }

    /// Any key closes the view; a held one is ignored.
    fn on_loadout_key(&mut self, lines: Vec<String>, held: bool) -> Vec<Effect> {
        if held && let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Loadout(lines);
        }
        Vec::new()
    }

    /// `i`: opens the line of the card. A text that waits in the chat is said
    /// before anything is typed.
    fn begin_input(&mut self) {
        let Some(tile) = self.tile_to_write() else {
            return;
        };
        let chat = self.panes.get(&tile.key.pane());
        let chat = chat.and_then(PaneState::chat_state);
        let draft = chat.is_some_and(|chat| !chat.composer().is_empty());
        let open = !self.tiles_focused() && self.drawn_beside(&tile);
        let refused = refuses_text(&tile).or(open.then_some(TILE_OPEN));
        let refused = refused.map(str::to_owned).or(draft.then(|| {
            let who = tile.called();
            format!("tasks: {who} has a draft in its chat; Enter opens it")
        }));
        match (refused, self.tasks.as_mut()) {
            (Some(line), _) => self.notice = Some(line),
            (None, Some(board)) => {
                let aim = Aim {
                    key: tile.key,
                    label: format!("to {}: ", tile.called()),
                    title: tile.called(),
                };
                board.mode = Mode::Input(aim, Field::new(""), true);
            }
            _ => {}
        }
    }

    /// A key in the line of a tile. Enter sends it; a held key edits but
    /// never sends.
    fn on_input_key(
        &mut self,
        (aim, mut field, fresh): (Aim, Field, bool),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if held && fresh {
            return self.keep(Mode::Input(aim, field, true));
        }
        match field.on_key(key, held) {
            Outcome::Cancel => Vec::new(),
            Outcome::Typing => self.keep(Mode::Input(aim, field, false)),
            Outcome::Unbound => {
                self.notice = (!held).then(|| INPUT_KEYS.to_owned());
                self.keep(Mode::Input(aim, field, fresh))
            }
            Outcome::Full => self.refused_input(aim, field, INPUT_FULL),
            Outcome::Submit(text) => self.send_to_tile(aim, field, &text),
        }
    }

    /// Says why the line was not sent and keeps it open with its text.
    fn refused_input(&mut self, aim: Aim, field: Field, line: &str) -> Vec<Effect> {
        self.notice = Some(line.to_owned());
        self.keep(Mode::Input(aim, field, false))
    }

    /// Sends `text` to the agent of the tile, as typing in its own pane would.
    fn send_to_tile(&mut self, aim: Aim, field: Field, text: &str) -> Vec<Effect> {
        let pane = aim.key.pane();
        let sent = match self.panes.get(&pane) {
            _ if text.trim().is_empty() => Err(NOTHING),
            _ if text.trim_start().starts_with('/') => Err(NO_SLASH),
            Some(_) if !self.has_room() => Err(NO_ROOM),
            Some(state) if state.chat_state().is_some() => {
                self.send_to_chat(pane, &aim.title, text)
            }
            Some(_) => self.send_to_term(pane, text),
            None => Err(ENDED),
        };
        sent.unwrap_or_else(|line| self.refused_input(aim, field, line))
    }

    /// The chat takes the text through its composer and its send, and only
    /// when the composer holds nothing of the user's own.
    fn send_to_chat(
        &mut self,
        pane: PaneId,
        place: &str,
        text: &str,
    ) -> Result<Vec<Effect>, &'static str> {
        // With a turn that asks, the text waits for its end and answers nothing.
        let asks = self.approval_pending(pane);
        let taken = self.chat_enter_taken(pane);
        let chat = self.panes.get_mut(&pane).and_then(PaneState::chat_mut);
        let chat = chat.ok_or(ENDED)?;
        if taken || asks && chat.phase() == Phase::Idle {
            return Err(CHAT_BUSY);
        }
        if !chat.composer().is_empty() {
            return Err(DRAFT);
        }
        if !chat.conversation_shown() {
            return Err(NOT_SHOWN);
        }
        // The chat refuses a text its queue cannot hold with a line in its own
        // pane: here the board says it.
        let running = chat.phase() != Phase::Idle && !chat.summarizing();
        if running && chat.queued_chars_with(text.trim_end()) > COMPOSER_CAP {
            return Err(QUEUE_FULL);
        }
        let waiting = chat.queued().len();
        chat.composer_mut().paste(text);
        let effects = self.chat_submit(pane);
        let queued = (self.panes.get(&pane).and_then(PaneState::chat_state))
            .is_some_and(|chat| chat.queued().len() > waiting);
        if queued {
            self.notice = Some(format!(
                "tasks: queued for {place}; it is sent when the turn ends"
            ));
        }
        // What the send left in the composer is ours: it goes, and a send
        // that did not happen is said.
        let chat = self.panes.get_mut(&pane).and_then(PaneState::chat_mut);
        let kept = chat.is_some_and(|chat| {
            let kept = !chat.composer().is_empty();
            chat.composer_mut().clear();
            kept
        });
        if kept && effects.is_empty() {
            self.drop_parked_send(pane);
            return Err(NOT_SENT);
        }
        Ok(effects)
    }

    /// The text and a Return, framed as a paste when the program asked for it.
    fn send_to_term(&mut self, pane: PaneId, text: &str) -> Result<Vec<Effect>, &'static str> {
        let live = (self.task_links.values().flatten())
            .any(|l| matches!(l, Link::Term(t) if t.pane == pane && t.end.is_none()));
        let pty = self.panes.get_mut(&pane).and_then(PaneState::pty_mut);
        let pty = pty.filter(|_| live).ok_or(ENDED)?;
        let bytes = encode_paste(text, pty.emu.modes());
        pty.emu.set_scrollback(0);
        // The Return is its own write, so a program that reads the paste and
        // the key apart sees a key, not the last byte of the paste.
        Ok(vec![
            Effect::WritePty(pane, bytes),
            Effect::WritePty(pane, b"\r".to_vec()),
        ])
    }

    /// `y` and `n`: the chat's own approval key for the agent of the card,
    /// after the checks that make sure the user saw this very ask whole. With
    /// nothing to deny, `n` names the key that creates a task.
    fn answer_on_card(&mut self, approve: bool) -> Vec<Effect> {
        let tile = self.picked_tile();
        let refusal = match &tile {
            Some(tile) => self.card_refusal(tile).map(str::to_owned),
            None => self.notice.take(),
        };
        let (Some(tile), None) = (&tile, &refusal) else {
            self.notice = refusal;
            let waits = tile.is_some_and(|tile| tile.chip == Chip::Waiting);
            let named = (self.notice.as_ref()).is_some_and(|said| said.contains("+ creates"));
            if !approve && !waits && !named {
                self.say_too(PLUS_CREATES.to_owned());
            }
            return Vec::new();
        };
        let (pane, who) = (tile.key.pane(), tile.name.short());
        let code = KeyCode::Char(if approve { 'y' } else { 'n' });
        let key = KeyEvent::new(code, KeyModifiers::NONE);
        let (effects, said) = self.noting(|app| app.on_approval_key(pane, key, false));
        let ran = effects.iter().find_map(|effect| match effect {
            Effect::AutoRun { target, .. } => Some(*target),
            _ => None,
        });
        let done = match ran {
            Some(shell) => self.sending_line(&who, shell),
            None if approve => format!("tasks: {who}: approved"),
            None => format!("tasks: {who}: denied"),
        };
        self.notice = said.or(Some(done));
        effects
    }

    /// Why `y` and `n` do not answer the ask of `tile`, if they do not.
    fn card_refusal(&self, tile: &Tile) -> Option<&'static str> {
        if tile.term.is_some() {
            return Some(TERM_NO_ASK);
        }
        if self.drawn_beside(tile) {
            return Some(TILE_OPEN);
        }
        let rows = self.agent_rows();
        let row = rows.iter().find(|row| row.snap.key == tile.key);
        let (Some(row), Some(board)) = (row, self.tasks.as_ref()) else {
            return Some(NO_TILE);
        };
        let early = || (!board.drawn.settled(self.now())).then_some(super::run::JUST_OPENED);
        let refusal = self.answer_refusal(row, &board.drawn).or_else(early);
        let asks = |row: &crate::core::ai::agents::AgentRow| {
            let worker = matches!(row.snap.key, AgentKey::Worker(..));
            worker && row.snap.key.pane() == tile.key.pane() && row.snap.ask.is_some()
        };
        match refusal {
            Some(super::agents::CHANGED) if !self.in_view(tile.key) => Some(OUT_OF_VIEW),
            Some(super::agents::NOT_WAITING) if rows.iter().any(asks) => Some(WORKER_ASKS),
            refusal => refusal,
        }
    }

    /// The ask that the card of the keys drew this frame, whole or not.
    pub fn note_ask(&self, tile: &Tile, whole: bool) {
        let free = |board: &&Board| matches!(board.mode, Mode::Nav);
        if let (Some(board), Some(ask)) = (self.tasks.as_ref().filter(free), tile.ask.as_ref()) {
            let (summary, at) = (ask.summary.as_deref(), (tile.key.pane(), ask.id));
            let now = (self.term, self.now());
            (board.drawn).note(at, summary, ask.full_view, now, |_| whole);
        }
    }
}
