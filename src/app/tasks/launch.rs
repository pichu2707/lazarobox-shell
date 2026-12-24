//! Launching a chat for a task from the board (task-board S3a): the picker,
//! the worktree it needs first, the chat in its own tab, the in-memory link
//! and the jump back to it. A refusal is always a notice.

use super::*;
use crate::core::ai::chat::approval::ASK_ARM_DELAY;
use crate::core::ai::chat::folder::{Probed, Refusal, Verdict};
use crate::core::ai::loadout::context::ContextReport;
use crate::core::ai::{
    agents::AgentState,
    config::{AgentKit, name_problem},
    loadout::{Loadout, LoadoutRef, Saved, view::NOT_APPLIED},
    sanitize,
};
use crate::core::{
    ai::memory::local::port::LocalCmd,
    config_append::written,
    pty::PtyEvent,
    tasks::{
        Launch,
        launch::{
            Choice, EXIT_COLS, EXIT_ROWS, Kit, Link, NO_COMMITS, TERMINAL_AGENTS, TaskKey, Term,
            beside, end_of, fingerprint, launch_notice,
        },
        tail,
    },
};

pub(super) const LAUNCHING: &str = "tasks: an agent is launching; wait for it";
const PICK_KEYS: &str =
    "tasks: Up/Down choose, p loadout, s saves it as a kit, Enter launches, Esc cancels";
const SAVE_KIT_KEYS: &str =
    "tasks: s saves the task's own caps as a kit: choose the lazarobox chat row and p: saved first";
pub(super) const CANCELLED: &str = "tasks: launch cancelled; nothing was started";
pub(super) const NO_LIVE: &str = "tasks: no live agent to stop";
pub(super) const STOP_CHAT: &str = "tasks: stop a chat in its own pane; Enter opens it";
const COULD_NOT_START: &str = "tasks: the agent could not start; the task is unchanged";
const MOVED: &str = "tasks: this folder is not where it was; no agent opened";
const ASKING: &str = "tasks: checking the repo for a first commit";
pub(super) const NO_AGENT: &str =
    "tasks: no live agent for this task; a launches one, Esc Esc closes";
/// How long a launch waits for the first sign of life of its process.
const LAUNCH_WAIT: Duration = Duration::from_secs(30);
/// The high bit of the token of a launch's read: board numbers never reach it,
/// so no answer to a board's own read can be taken for a launch's.
const READ_TOKEN: u64 = 1 << 63;
/// The ended terminal agents of a task whose links are kept.
const KEEP_ENDED: usize = 8;
const AGENT_GONE: &str = "tasks: that agent is gone";
const NO_ROOM: &str = "tasks: no room to open the agent here";
const NO_SHELL_ROOM: &str = "tasks: no room for a shell beside the chat; it opened alone";

/// The columns a tab needs for a shell beside its chat: below them the chat
/// would be left under 49 and the question of a command would be cut.
const SHELL_MIN_COLS: u16 = 100;

/// A chat opening for a task, with what marking the task needs once its
/// folder is probed: the board may be closed by then.
pub(crate) struct Opening {
    task: TaskId,
    path: PathBuf,
    /// The repository of the task, and the folder its board was opened on.
    repo: PathBuf,
    cwd: String,
    store: Store,
    /// What the task records: `chat` or the program.
    kind: &'static str,
    /// The loadout a chat launched with; none for a terminal agent.
    loadout: Option<LoadoutRef>,
    /// The shell opened beside the chat; it goes with the chat if the folder
    /// is refused.
    shell: Option<PaneId>,
    /// The chat opened without a shell because the tab had no room for one.
    alone: bool,
}

/// The task a launch marks `doing`, and what it needs to try again: the mark
/// is made on the board as it is when the process speaks, not as it was when
/// the launch began.
pub(crate) struct Mark {
    pub(super) id: TaskId,
    pub(super) kind: &'static str,
    pub(super) loadout: Option<LoadoutRef>,
    pub(super) at: i64,
    pub(super) repo: PathBuf,
    pub(super) cwd: String,
    pub(super) retried: bool,
    /// The board number its save carried: only that answer is the mark's.
    pub(in crate::app) seq: u64,
}

fn not_beside(id: TaskId, path: &str) -> String {
    format!(
        "tasks: #{}'s worktree {path} is not beside this repo; fix it in .lzr/tasks.json",
        id.0
    )
}

/// The rows of the picker: the chat, then the terminal agents.
const ROWS: usize = TERMINAL_AGENTS.len() + 1;

impl Opening {
    /// Whether the agent works in the folder of the board itself.
    fn in_folder(&self) -> bool {
        self.path == self.repo
    }

    /// Why the probe of the folder does not accept it for this task's chat.
    fn refusal(&self, result: &Result<Probed, Refusal>) -> Option<String> {
        let why = match result {
            Ok(p) => match p.verdict {
                Verdict::Concrete if p.path == self.path => return None,
                Verdict::Concrete if self.in_folder() => return Some(MOVED.to_owned()),
                Verdict::Concrete => {
                    return Some(not_beside(self.task, &self.path.to_string_lossy()));
                }
                Verdict::Home => "your home folder",
                Verdict::AboveHome => "a folder above your home",
                Verdict::Outside => "outside your home folder",
                Verdict::BroadDrive => "a whole drive",
            },
            Err(refusal) => refusal.text(),
        };
        Some(format!(
            "tasks: the task folder was refused ({why}); no agent opened"
        ))
    }
}

impl Board {
    /// Ends the wait of a launch: the chat to show once its task is saved.
    pub(super) fn land(&mut self) -> Option<PaneId> {
        self.launching = None;
        self.landing.take()
    }
}

impl Board {
    /// The question of launching on a task that still waits.
    pub(super) fn early_prompt(&self, id: TaskId) -> String {
        let wait = self.graph().map(|g| g.wait_of(id));
        let why = match wait {
            Some(graph::Wait::Waiting(blockers)) => {
                format!("waits on {}", graph::names(&blockers).join(", "))
            }
            Some(graph::Wait::Cycle) => "is in a dependency cycle".to_owned(),
            _ => "no longer waits".to_owned(),
        };
        format!(
            "#{} {why}; launch anyway? y launches, other keys cancel",
            id.0
        )
    }
}

impl App {
    /// Whether a launch waits for its process to speak.
    pub(crate) fn launch_waiting(&self) -> bool {
        let waits = |b: &Board| b.launching.is_some() || b.relaunch.is_some();
        self.tasks.as_ref().is_some_and(waits)
    }

    /// A launch that printed nothing for [`LAUNCH_WAIT`] stops blocking the
    /// board; the agent keeps running and marks its task when it speaks.
    pub(crate) fn expire_launch(&mut self, now: Instant) {
        let due = |at: Instant| now.duration_since(at) >= LAUNCH_WAIT;
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        // The read has its own clock: another answer may end the board's wait
        // while the read of the file never comes back.
        let unread = board.relaunch.take_if(|r| due(r.at));
        let late = board.launching.take_if(|(_, at)| due(*at));
        let line = match (unread, late) {
            (Some(r), _) => format!(
                "tasks: reading the file for #{} timed out; no agent opened",
                r.id.0
            ),
            (None, Some((id, _))) => {
                format!("tasks: #{}'s agent has not printed anything yet", id.0)
            }
            (None, None) => return,
        };
        self.notice = Some(line);
        self.dirty = true;
    }
}

impl App {
    /// The shell lazarobox opened in `path` for task `id`, while it is a live pane. An
    /// ended pane is only kept for its mark, and a shell the user opened is
    /// theirs: neither is adopted.
    fn shell_of(&self, path: &Path, id: TaskId) -> Option<PaneId> {
        let pane = *self.task_shells.get(&(path.to_path_buf(), id))?;
        let live = self.panes.get(&pane).is_some_and(|s| !s.is_ended());
        live.then_some(pane)
    }

    /// The task an agent pane was launched for, of any repository.
    pub(crate) fn task_of(&self, pane: PaneId) -> Option<TaskId> {
        self.task_key_of(pane).map(|key| key.id)
    }

    /// [`Self::task_of`] with the repository of the task.
    pub(super) fn task_key_of(&self, pane: PaneId) -> Option<&TaskKey> {
        let linked = |links: &Vec<Link>| links.iter().any(|l| l.pane() == pane);
        (self.task_links.iter())
            .find(|(_, links)| linked(links))
            .map(|(key, _)| key)
    }

    /// The agents of task `id` of the open board, never those of the task
    /// with the same number in another repository.
    pub(super) fn links_of(&self, id: TaskId) -> Option<&Vec<Link>> {
        let repo = self.tasks.as_ref()?.repo().to_path_buf();
        self.task_links.get(&TaskKey { repo, id })
    }

    /// The read of the context a chat launched for `open` asks for: the files
    /// its loadout names and, when it says so, the task note. A chat with no
    /// loadout asks for the task's title and note instead (its brief). `None`
    /// for a terminal agent and for a loadout with neither.
    fn context_command(&mut self, open: &Opening, pane: PaneId) -> Option<Effect> {
        let brief = open.loadout.is_none() && open.kind == "chat";
        let loadout = match open.loadout.as_ref() {
            Some(LoadoutRef::Inline(l)) => l.clone(),
            Some(LoadoutRef::Named(name)) => self.kit(name)?,
            None if brief => Loadout {
                note: true,
                ..Loadout::default()
            },
            None => return None,
        };
        if loadout.context.is_empty() && !loadout.note {
            return None;
        }
        let task = open.store.tasks.iter().find(|t| t.id == open.task);
        let root = open.path.to_string_lossy().into_owned();
        self.board_seq += 1;
        let token = self.board_seq;
        self.context_asked
            .insert(pane, (open.task, token, root.clone(), open.alone));
        Some(Effect::TaskGit(TaskGitCmd::Context {
            pane,
            id: open.task,
            token,
            root,
            folder: open.in_folder(),
            paths: loadout.context,
            title: task.filter(|_| brief).map(|t| t.title.clone()),
            note: task.filter(|_| loadout.note).map(|t| t.note.clone()),
        }))
    }

    /// The context of chat `pane` was read: the block goes into its empty
    /// input line, never sent, and the notice and the chat's own line say
    /// what became of each file. A draft in the line is never touched. Every
    /// end of the read is said, and none holds a path or a byte of a file.
    pub(super) fn on_task_context(
        &mut self,
        pane: PaneId,
        (id, token): (TaskId, u64),
        made: Option<&(Option<String>, ContextReport)>,
    ) -> Vec<Effect> {
        let Some((text, report)) = made else {
            let line = "the context files were not read; the git thread is not running";
            let line = self.plain_words(format!("tasks: #{}: {line}", id.0));
            self.notice = Some(line);
            return Vec::new();
        };
        if self
            .panes
            .get(&pane)
            .and_then(PaneState::chat_state)
            .is_none()
        {
            self.notice = Some(format!(
                "tasks: #{}: the chat closed before its context was ready",
                id.0
            ));
            return Vec::new();
        }
        // The answer is for the chat it was asked for, in the folder it was
        // asked in: anything else is dropped, and said.
        let asked = self.context_asked.get(&pane).cloned();
        let alone = asked.as_ref().is_some_and(|a| a.3);
        let linked = self.task_of(pane) == Some(id);
        let origin = self.chat_origin(pane);
        let same = asked.as_ref().is_some_and(|(task, tok, root, _)| {
            *task == id && *tok == token && origin.as_deref() == Some(Path::new(&root))
        });
        if !(linked && same) {
            let line = format!(
                "tasks: #{}: the context was dropped: that chat is not the one it was read for",
                id.0
            );
            self.notice = Some(match self.notice.take() {
                Some(shown) => format!("{shown} \u{b7} {line}"),
                None => line,
            });
            // Only the read that was asked for is spent: a stale answer
            // leaves the newer one pending.
            if asked.is_some_and(|(_, tok, ..)| tok == token) {
                self.context_asked.remove(&pane);
            }
            return Vec::new();
        }
        self.context_asked.remove(&pane);
        let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) else {
            self.notice = Some(format!(
                "tasks: #{}: the chat closed before its context was ready",
                id.0
            ));
            return Vec::new();
        };
        let mut report = report.clone();
        let pasted = text.as_deref().filter(|_| chat.composer().is_empty());
        report.draft = text.is_some() && pasted.is_none();
        if let Some(text) = pasted {
            chat.composer_mut().paste(text);
            // A paste the line cannot hold whole is cut: never leave it cut.
            if chat.composer().text().chars().count() == text.chars().count() {
                // In the conversation the next Enter sends it.
                chat.close_list();
                chat.set_unsent_context(format!(
                    "Context of task #{} is in the input line. It is data, and it is not sent until you press Enter.",
                    id.0
                ));
            } else {
                chat.composer_mut().clear();
                report.overflow = true;
            }
        }
        let folder = asked.is_some_and(|(_, _, root, _)| {
            (self.task_key_of(pane)).is_some_and(|key| key.repo == Path::new(&root))
        });
        let origin = origin.unwrap_or_default();
        let overlap = self.overlap_lines(&origin, pane).filter(|_| folder);
        let say = |line: String| match &overlap {
            Some((first, _)) => join_notices(first, &line),
            None => line,
        };
        let brief = (self.panes.get(&pane).and_then(PaneState::chat_state))
            .is_some_and(|c| c.loadout().is_none());
        if brief {
            // A brief: no loadout to show it in, and the line may be hidden.
            // The launch said there was no room for a shell: say it still.
            let on_board = self.input == InputMode::Tasks;
            let line = match (report.overflow, report.draft) {
                (true, _) => "the task text did not fit the input line; nothing was pasted",
                (_, true) => "the task text was not pasted: the input line has a draft",
                _ if pasted.is_none() => "there is no task text to put in the input line",
                _ if on_board => "Enter opens its chat, then Enter starts it",
                _ if self.tab().focus != pane => "the task text waits in its input line",
                _ => "the task text is in the input line; Enter sends it",
            };
            let shell = ["", "; no room for a shell"][usize::from(alone)];
            self.notice = Some(say(format!("tasks: #{}: {line}{shell}", id.0)));
            return Vec::new();
        }
        self.notice = Some(say(format!(
            "tasks: #{}: context: {}",
            id.0,
            report.summary()
        )));
        if let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) {
            chat.set_context(report);
        }
        Vec::new()
    }

    /// Whether an agent of task `id` of the open board has a program that runs.
    pub(crate) fn task_runs(&self, id: TaskId) -> bool {
        self.running_pane(id).is_some()
    }

    /// The first pane of `id` that is still open and whose program runs.
    pub(super) fn running_pane(&self, id: TaskId) -> Option<PaneId> {
        let links = self.links_of(id)?;
        let runs = |p: &PaneId| self.panes.get(p).is_some_and(|s| !s.is_ended());
        (links.iter().map(|l| l.pane())).find(runs)
    }

    /// The pane to jump to for `id`: one that runs, else the last that is
    /// open, an ended agent's.
    pub(super) fn live_pane(&self, id: TaskId) -> Option<PaneId> {
        let links = self.links_of(id)?;
        let open = links
            .iter()
            .map(|l| l.pane())
            .rfind(|p| self.panes.contains_key(p));
        self.running_pane(id).or(open)
    }

    /// The agent `Enter` and `g` go to for `id`, and how many are open: the
    /// chat beside, else the one that has waited longest, else the last one
    /// launched; a terminal agent only when there is no chat.
    pub(super) fn agent_of(&self, id: TaskId) -> Option<(PaneId, usize)> {
        let open = |l: &&Link| self.panes.contains_key(&l.pane());
        let links: Vec<&Link> = self.links_of(id)?.iter().filter(open).collect();
        let chats = links.iter().filter(|l| matches!(l, Link::Chat(_)));
        let chats: Vec<PaneId> = chats.map(|l| l.pane()).collect();
        let waits = (self.agent_rows().iter())
            .filter(|r| r.snap.state == AgentState::Waiting && chats.contains(&r.snap.key.pane()))
            .min_by_key(|r| r.since)
            .map(|r| r.snap.key.pane());
        let chat = (self.beside().filter(|p| chats.contains(p)))
            .or(waits)
            .or(chats.last().copied());
        Some((chat.or_else(|| self.live_pane(id))?, links.len()))
    }

    /// The first chat of `id` that is still open: `l` shows its loadout, not
    /// that of a terminal agent that happens to come first.
    pub(super) fn live_chat(&self, id: TaskId) -> Option<PaneId> {
        let links = self.links_of(id)?;
        let chats = links.iter().filter_map(|l| match l {
            Link::Chat(pane) => Some(*pane),
            Link::Term(_) => None,
        });
        let mut open =
            chats.filter(|p| self.panes.get(p).and_then(PaneState::chat_state).is_some());
        open.next()
    }

    pub(super) fn on_pick_key(
        &mut self,
        id: TaskId,
        choice: Choice,
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        match key.code {
            _ if ctrl_c => Vec::new(),
            KeyCode::Esc if plain => Vec::new(),
            KeyCode::Up | KeyCode::Char('k') if plain => {
                let at = choice.at.saturating_sub(1);
                self.keep(Mode::Pick(id, Choice { at, ..choice }))
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                let at = (choice.at + 1).min(ROWS - 1);
                self.keep(Mode::Pick(id, Choice { at, ..choice }))
            }
            KeyCode::Char('p') if plain && !held => self.cycle_loadout(id, choice),
            KeyCode::Char('s') if plain && !held => self.begin_save_as(id, choice),
            KeyCode::Enter if plain && (held || self.just_opened()) => {
                self.notice = (!held).then(|| PICK_KEYS.to_owned());
                self.keep(Mode::Pick(id, choice))
            }
            KeyCode::Enter if plain => self.choose(id, choice),
            _ => {
                self.notice = (!held).then(|| PICK_KEYS.to_owned());
                self.keep(Mode::Pick(id, choice))
            }
        }
    }

    /// `p`: the next loadout of the chat row. A terminal agent is not narrowed,
    /// and a task with nothing else to pick says so.
    fn cycle_loadout(&mut self, id: TaskId, choice: Choice) -> Vec<Effect> {
        let has_saved = self.task_has_loadout(id);
        if choice.at > 0 {
            self.notice = Some(NOT_APPLIED.to_owned());
            return self.keep(Mode::Pick(id, choice));
        }
        let kits = self
            .tasks
            .as_ref()
            .map(|b| b.kits.clone())
            .unwrap_or_default();
        let next = choice.cycled(has_saved, &kits);
        if !has_saved && kits.is_empty() {
            self.notice = Some(format!("tasks: #{} has no other loadout to pick", id.0));
        } else if next.kit == Kit::NoneChosen {
            self.notice = Some(format!(
                "tasks: #{} will launch with the full menu; the task keeps its loadout",
                id.0
            ));
        }
        self.keep(Mode::Pick(id, next))
    }

    /// `s`: asks for the name to save the task's own caps as a kit, when the
    /// picker is on the chat row with that loadout; says why not otherwise.
    fn begin_save_as(&mut self, id: TaskId, choice: Choice) -> Vec<Effect> {
        let on_saved = choice.at == 0 && matches!(choice.kit, Kit::Default | Kit::Saved);
        if on_saved && self.own_caps(id).is_some() {
            return self.keep(Mode::Field(Edit::KitName(id, choice), Field::new(""), true));
        }
        self.notice = Some(SAVE_KIT_KEYS.to_owned());
        self.keep(Mode::Pick(id, choice))
    }

    /// The caps task `id` holds written inline, as the board has them.
    fn own_caps(&self, id: TaskId) -> Option<Loadout> {
        let store = self.tasks.as_ref().and_then(Board::store)?;
        match store.tasks.iter().find(|t| t.id == id)?.loadout.as_ref()? {
            Saved::Ref(LoadoutRef::Inline(loadout)) => Some(loadout.clone()),
            _ => None,
        }
    }

    /// The name typed: checked, then the user is asked before the file is
    /// written. A name that does not fit keeps the field open and says why.
    pub(super) fn name_kit(
        &mut self,
        id: TaskId,
        choice: Choice,
        (edit, field): (Edit, Field),
        name: &str,
    ) -> Vec<Effect> {
        let problem = name_problem(name).or_else(|| {
            self.ai
                .kit(name)
                .map(|_| format!("{name} is already a loadout in your config"))
        });
        if let Some(why) = problem {
            self.notice = Some(format!("tasks: loadout name: {why}"));
            return self.keep(Mode::Field(edit, field, false));
        }
        // What is saved is what the picker showed.
        let task = self.tasks.as_ref().and_then(Board::store);
        let shown = fingerprint(task.and_then(|s| s.tasks.iter().find(|t| t.id == id)));
        let Some(loadout) = self.own_caps(id).filter(|_| shown == choice.seen) else {
            self.notice = Some(format!("tasks: task #{} changed; reopen the picker", id.0));
            return Vec::new();
        };
        // The user's file takes names and caps, not the repo's context paths.
        let left_out = loadout.context.len();
        let kit = AgentKit {
            name: name.to_owned(),
            loadout: written(&loadout),
        };
        self.keep(Mode::Kit(id, kit, left_out))
    }

    /// Only `y` writes the kit; a held key keeps the question.
    pub(super) fn on_kit_key(
        &mut self,
        (id, kit, left_out): (TaskId, AgentKit, usize),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Kit(id, kit, left_out));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some("tasks: loadout not saved; nothing was written".to_owned());
            return Vec::new();
        }
        vec![Effect::SaveKit(kit)]
    }

    /// The write of a kit ended: the kit joins the config the app holds, so
    /// the picker offers it at once, or the notice says why it did not.
    pub(crate) fn on_kit_saved(&mut self, kit: AgentKit, reply: Result<String, String>) {
        self.dirty = true;
        self.notice = Some(match reply {
            Ok(line) => {
                self.ai.push_kit(kit);
                line
            }
            Err(line) => line,
        });
    }

    /// Whether task `id` holds a loadout, readable or not.
    fn task_has_loadout(&self, id: TaskId) -> bool {
        let store = self.tasks.as_ref().and_then(Board::store);
        store.is_some_and(|s| s.tasks.iter().any(|t| t.id == id && t.loadout.is_some()))
    }

    /// Enter on a picker row: the agent launches once its worktree exists,
    /// and after a confirmation when the task already has a live one.
    fn choose(&mut self, id: TaskId, choice: Choice) -> Vec<Effect> {
        let at = choice.at;
        if let Some(program) = at.checked_sub(1).map(|n| TERMINAL_AGENTS[n]) {
            let found =
                (self.tasks.as_ref()).is_some_and(|b| b.detected.iter().any(|f| f == program));
            if !found {
                self.notice = Some(format!("tasks: {program} is not on PATH"));
                return self.keep(Mode::Pick(id, choice));
            }
        }
        let graph = self.tasks.as_ref().and_then(Board::graph);
        if graph.is_some_and(|g| g.wait_of(id) != graph::Wait::Free) {
            return self.keep(Mode::Early(id, choice));
        }
        self.choose_ready(id, choice, false)
    }

    /// Only `y` launches on a task that still waits; a held key keeps the
    /// question. After it the launch goes on as for a free task.
    pub(super) fn on_early_key(
        &mut self,
        id: TaskId,
        choice: Choice,
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Early(id, choice));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(CANCELLED.to_owned());
            return Vec::new();
        }
        let effects = self.choose_ready(id, choice, true);
        if let Some(check) = self.tasks.as_mut().and_then(|b| b.committing.as_mut()) {
            check.after_y = true;
        }
        effects
    }

    /// The launch of picker row `at` once the questions about the task's
    /// waiting are answered: the worktree and a second agent come next. With
    /// `after_y` the next question takes no key for a moment.
    pub(super) fn choose_ready(
        &mut self,
        id: TaskId,
        choice: Choice,
        after_y: bool,
    ) -> Vec<Effect> {
        let armed = after_y.then(|| self.now() + ASK_ARM_DELAY);
        match self.worktree_of(id) {
            None => {
                self.notice = Some(GONE.to_owned());
                Vec::new()
            }
            Some(Some(_)) if self.tasks.as_ref().is_some_and(Board::asks_wide) => {
                self.keep(Mode::Wide(Some((id, choice)), armed))
            }
            Some(Some(path)) => match self.shared_prompt(id, choice) {
                Some(line) => self.keep(Mode::Shared(id, choice, line, armed)),
                None => self.launch(id, path, choice),
            },
            Some(None) => self.ask_commits(id, Some((id, choice))),
        }
    }

    /// The question of a launch where another agent works on the same files.
    fn shared_prompt(&self, id: TaskId, choice: Choice) -> Option<String> {
        if self.on_plain() {
            return self.ask_overlap(choice);
        }
        self.running_pane(id).map(|_| {
            format!(
                "#{} has a live agent; both share its branch and files and can overwrite each other \u{b7} y launches, other keys cancel",
                id.0
            )
        })
    }

    /// Before a worktree is asked for: git is asked, off the UI thread,
    /// whether the repo has a commit. The question opens when the answer says
    /// so or cannot tell, and `after` is the launch it is for.
    pub(super) fn ask_commits(
        &mut self,
        id: TaskId,
        after: Option<(TaskId, Choice)>,
    ) -> Vec<Effect> {
        let Some(board) = self.tasks.as_ref() else {
            return Vec::new();
        };
        let (seq, cwd) = (board.seq, board.cwd.clone());
        self.board_seq += 1;
        let token = self.board_seq;
        if let Some(board) = self.tasks.as_mut() {
            board.committing = Some(Committing {
                token,
                id,
                after,
                after_y: false,
            });
        }
        self.notice = Some(ASKING.to_owned());
        vec![Effect::TaskGit(TaskGitCmd::Commits { seq, token, cwd })]
    }

    /// The answer of a commit check. Only the last ask of this board counts:
    /// an older one or another board's is dropped. A repo with no commit is
    /// said and nothing opens; the creation checks again as a safety net.
    pub(super) fn on_commits(&mut self, (seq, token): (u64, u64), unborn: bool) {
        let board = self.tasks.as_mut().filter(|b| b.seq == seq);
        let Some(Committing {
            id, after, after_y, ..
        }) = board.and_then(|b| b.committing.take_if(|c| c.token == token))
        else {
            return;
        };
        if self.notice.as_deref() == Some(ASKING) {
            self.notice = None;
        }
        if unborn {
            // The question opens only on a board that waits for nothing else.
            match self
                .tasks
                .as_ref()
                .is_some_and(|b| matches!(b.mode, Mode::Nav))
            {
                true => self.ask_prepare((id, after)),
                false => self.notice = Some(format!("tasks: {NO_COMMITS}")),
            }
            return;
        }
        // Nor does the rest of a held `y` answer the question it led to.
        let armed = after_y.then(|| (self.now() + ASK_ARM_DELAY, true));
        match self.tasks.as_mut().filter(|b| matches!(b.mode, Mode::Nav)) {
            Some(board) => {
                (board.after, board.mode) = (after, Mode::Start(id));
                board.start_armed = armed;
            }
            None => {
                let line = format!("tasks: #{}: the repo check ended; try again", id.0);
                self.notice = Some(line);
            }
        }
    }

    /// Only `y` starts a second agent on a task that has a live one.
    pub(super) fn on_shared_key(
        &mut self,
        (id, choice, line, armed): (TaskId, Choice, String, Option<Instant>),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if let Some(armed) = self.waits(armed, key, held) {
            return self.keep(Mode::Shared(id, choice, line, armed));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(CANCELLED.to_owned());
            return Vec::new();
        }
        match self.worktree_of(id).flatten() {
            Some(path) => self.launch(id, path, choice),
            None => {
                self.notice = Some(GONE.to_owned());
                Vec::new()
            }
        }
    }

    /// Where the agents of task `id` work: its worktree, or in a folder with no
    /// repository the folder itself as the runtime named it, whatever the file
    /// records; `None` when the task is not on the board.
    fn worktree_of(&self, id: TaskId) -> Option<Option<String>> {
        let board = self.tasks.as_ref()?;
        let task = board.store()?.tasks.iter().find(|t| t.id == id)?;
        if board.plain {
            return Some(Some(board.repo().to_string_lossy().into_owned()));
        }
        Some(task.worktree.clone())
    }

    /// The worktree was recorded: launch the chat that waited for it.
    pub(super) fn launch_after_save(&mut self, (id, choice): (TaskId, Choice)) -> Vec<Effect> {
        match self.worktree_of(id).flatten() {
            Some(path) => self.launch_with(id, path, choice),
            None => Vec::new(),
        }
    }

    /// Opens the agent of picker row `at` in `path` for `id`: a tab of its own
    /// the first time, a split of that tab after. The task is marked when a
    /// chat's folder is probed, or a terminal agent first speaks, whether the
    /// board is still open or not.
    pub(in crate::app) fn launch(
        &mut self,
        id: TaskId,
        path: String,
        choice: Choice,
    ) -> Vec<Effect> {
        let pane = self.tab().focus;
        let now = self.now();
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        if board.relaunch.is_some() {
            self.notice = Some(
                "tasks: a launch is already waiting for the file; try again in a moment".to_owned(),
            );
            return Vec::new();
        }
        // The file is read again first: a hand edit made while the board is
        // open decides what the agent gets.
        let (cwd, root) = (board.cwd.clone(), board.repo.clone());
        self.launch_reads += 1;
        let token = READ_TOKEN | self.launch_reads;
        board.relaunch = Some(Relaunch {
            id,
            path,
            choice,
            token,
            at: now,
        });
        board.launching = Some((id, now));
        vec![Effect::LocalMemory(LocalCmd::TasksLoad {
            pane,
            cwd,
            root,
            seq: token,
        })]
    }

    /// [`Self::launch`] on the tasks as the file has them now.
    /// While the user types in the board chat, the agent opens behind it and
    /// the mode of the chat is not touched.
    pub(super) fn launch_with(&mut self, id: TaskId, path: String, choice: Choice) -> Vec<Effect> {
        let typing = (self.chat_has_keys()).then(|| {
            let mode = std::mem::replace(&mut self.input, InputMode::Terminal);
            (self.tab().focus, mode)
        });
        let effects = self.open_agent(id, path, choice);
        if let Some((chat, mode)) = typing {
            self.bring(chat);
            self.input = mode;
        }
        effects
    }

    fn open_agent(&mut self, id: TaskId, path: String, choice: Choice) -> Vec<Effect> {
        let at = choice.at;
        if let Some(board) = self.tasks.as_mut() {
            board.launching = None;
        }
        let board = self.tasks.as_ref();
        let at_board = board.map(|b| (b.repo().to_path_buf(), b.cwd.clone()));
        let store = board.and_then(|b| b.store());
        let (Some((repo, cwd)), Some(store)) = (at_board, store.cloned()) else {
            return Vec::new();
        };
        // The file may have changed since the picker: the task must still be
        // there and the worktree still its own.
        let plain = self.on_plain();
        let Some(tree) = self.worktree_of(id) else {
            self.notice = Some(format!("tasks: #{} is gone; no agent opened", id.0));
            return Vec::new();
        };
        let unasked = self.tasks.as_ref().is_some_and(Board::asks_wide);
        if unasked || tree.as_deref() != Some(path.as_str()) {
            // Picked in the folder itself, which may be a repository by now, or
            // in a repository that is now a wider folder nobody was asked about.
            self.notice = Some(match plain || Path::new(&path) == repo {
                true => MOVED.to_owned(),
                false => format!("tasks: #{}'s worktree changed; no agent opened", id.0),
            });
            return Vec::new();
        }
        if !plain && beside(Path::new(&cwd), id, Path::new(&path)).is_err() {
            self.notice = Some(not_beside(id, &path));
            return Vec::new();
        }
        // A chat takes the task's saved loadout; one that cannot be applied
        // refuses the launch before anything opens.
        let loadout = match at {
            0 => match self.launch_loadout(&store, id, choice) {
                Ok(loadout) => loadout,
                Err(line) => {
                    self.notice = Some(line);
                    return Vec::new();
                }
            },
            _ => None,
        };
        let before = self.panes.len();
        let path = PathBuf::from(path);
        // A running agent, or else the shell lazarobox opened for it, is where
        // the new one opens.
        let live = (self.running_pane(id)).or_else(|| self.shell_of(&path, id));
        if let Some(pane) = live {
            self.show_pane_quietly(pane);
        }
        let program = at.checked_sub(1).map(|n| TERMINAL_AGENTS[n]);
        let effects = match program {
            None => self.open_chat_in(Some(path.clone()), live.is_none()),
            Some(program) => {
                let kind = NewPane::Agent {
                    program,
                    repo: PathBuf::from(if plain { &path } else { Path::new(&cwd) }),
                    cwd: path.clone(),
                };
                match live {
                    None => self.new_tab_with(kind),
                    Some(_) => self.split_with(Axis::X, kind),
                }
            }
        };
        if self.panes.len() == before {
            self.notice = Some(NO_ROOM.to_owned());
            return effects;
        }
        let pane = self.tab().focus;
        let mut effects = effects;
        let room = self.screen.body.width >= SHELL_MIN_COLS;
        let shell = (program.is_none() && live.is_none()).then(|| {
            if room {
                effects.extend(self.split_with(Axis::X, NewPane::Shell));
            }
            let shell = self.tab().focus;
            self.set_focus(pane);
            (room && shell != pane).then_some(shell)
        });
        match shell {
            Some(Some(shell)) => drop(self.task_shells.insert((path.clone(), id), shell)),
            // Said first, so that a notice of the launch itself can follow.
            Some(None) => self.notice = Some(NO_SHELL_ROOM.to_owned()),
            None => {}
        }
        if let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) {
            chat.set_loadout(loadout.clone());
        }
        let link = match program {
            None => {
                if let Some(line) = self.connectors_notice(id, loadout.as_ref(), &path) {
                    self.notice = Some(line);
                }
                if let Some((notice, line)) = self.overlap_lines(&path, pane).filter(|_| plain) {
                    // First: the rest of the launch's notice may be cut.
                    self.notice = Some(match self.notice.take() {
                        Some(rest) => join_notices(&notice, &rest),
                        None => notice,
                    });
                    if let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) {
                        chat.push_system_line(line);
                    }
                }
                Link::Chat(pane)
            }
            Some(program) => {
                let tree = store.tasks.iter().find(|t| t.id == id);
                self.notice = Some(launch_notice(
                    program,
                    tree.is_some_and(|t| t.loadout.is_some()),
                ));
                Link::Term(Term {
                    pane,
                    program,
                    since: self.now(),
                    status: None,
                    stopped: false,
                    end: None,
                    tail: Vec::new(),
                })
            }
        };
        let key = TaskKey {
            repo: repo.clone(),
            id,
        };
        (self.task_links.entry(key).or_default()).push(link);
        if let (Some(program), Some(pty)) = (
            program,
            self.panes.get_mut(&pane).and_then(PaneState::pty_mut),
        ) {
            pty.agent = Some(crate::app::ended::Ran::Agent {
                program,
                status: None,
                signal: None,
                stopped: false,
                task: id,
            });
        }
        let kind = program.unwrap_or("chat");
        let open = Opening {
            task: id,
            path,
            repo,
            cwd,
            store,
            kind,
            loadout,
            shell: shell.flatten(),
            alone: matches!(shell, Some(None)),
        };
        self.task_opening.insert(pane, open);
        let now = self.now();
        if let Some(board) = self.tasks.as_mut() {
            board.launching = Some((id, now));
        }
        effects
    }

    /// The folder was accepted: the task goes to `doing` (a `review` or
    /// `done` task keeps its state) and records the launch.
    pub(crate) fn task_launched(&mut self, open: Opening, pane: PaneId) -> Vec<Effect> {
        self.gone_trees.remove(&*open.path.to_string_lossy());
        let ask = self.context_command(&open, pane);
        let mark = Mark {
            id: open.task,
            kind: open.kind,
            loadout: open.loadout,
            at: (self.wall)(),
            repo: open.repo,
            cwd: open.cwd,
            retried: false,
            seq: 0,
        };
        // The board as it is now, when it is the one that launched.
        let (repo, cwd) = (mark.repo.clone(), mark.cwd.clone());
        let board = self.tasks.as_ref().filter(|b| b.is_of(&repo, &cwd));
        let store = board.and_then(|b| b.store().cloned()).unwrap_or(open.store);
        let mut effects = self.mark_doing(mark, store);
        match self.tasks.as_mut().filter(|b| b.is_of(&repo, &cwd)) {
            Some(board) if !effects.is_empty() => board.landing = Some(pane),
            Some(board) => board.launching = None,
            None => {}
        }
        effects.extend(ask);
        effects
    }

    /// Saves `mark` on `store`: the task goes to `doing`, and the launch is
    /// recorded.
    pub(super) fn mark_doing(&mut self, mut mark: Mark, store: Store) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let board = board.filter(|b| b.is_of(&mark.repo, &mark.cwd));
        mark.seq = board.map_or(0, |b| b.seq);
        let (id, kind, at) = (mark.id, mark.kind, mark.at);
        let loadout = mark.loadout.clone();
        let edit = Self::task_edit(id, move |task| {
            if task.state == TaskState::Todo {
                task.state = TaskState::Doing;
            }
            task.launches.push(Launch {
                kind: kind.to_owned(),
                launched: at,
                loadout: loadout.clone(),
                extra: serde_json::Map::new(),
            });
            Ok(())
        });
        // The user may have gone on to another task: it stays selected.
        let edit = move |store: &mut Store, now| edit(store, now).map(|_| None);
        let effects = self.save_in((&mark.repo, mark.cwd.clone()), store, edit);
        self.marking = (!effects.is_empty()).then_some(mark);
        effects
    }

    /// The probe of a task chat's folder refused it, when it did: the pane
    /// closes and the task is left as it was. `None` when the folder is fine.
    pub(crate) fn refuse_task_chat(
        &mut self,
        pane: PaneId,
        open: &Opening,
        result: &Result<Probed, Refusal>,
    ) -> Option<Vec<Effect>> {
        let line = open.refusal(result)?;
        if matches!(result, Err(Refusal::NotFound)) {
            self.gone_trees
                .insert(open.path.to_string_lossy().into_owned());
        }
        let board = self.tasks.as_mut();
        if let Some(board) = board.filter(|b| b.is_of(&open.repo, &open.cwd)) {
            board.launching = None;
        }
        let mut effects = (open.shell.into_iter())
            .flat_map(|s| self.remove_pane(s))
            .collect::<Vec<_>>();
        effects.extend(self.remove_pane(pane));
        self.notice = Some(line);
        Some(effects)
    }

    /// A pane closed: its link, and the launch that waited for its folder.
    pub(crate) fn drop_task_pane(&mut self, pane: PaneId) {
        self.task_links.values_mut().for_each(|l| {
            l.retain(|l| l.pane() != pane || matches!(l, Link::Term(t) if t.end.is_some()))
        });
        self.task_links.retain(|_, links| !links.is_empty());
        let Some(open) = self.task_opening.remove(&pane) else {
            return;
        };
        let board = self.tasks.as_mut();
        if let Some(board) = board.filter(|b| {
            b.is_of(&open.repo, &open.cwd) && b.launching.is_some_and(|l| l.0 == open.task)
        }) {
            board.launching = None;
        }
    }

    fn term_mut(&mut self, pane: PaneId) -> Option<&mut Term> {
        let mut links = self.task_links.values_mut().flatten();
        links.find_map(|l| match l {
            Link::Term(t) if t.pane == pane => Some(t),
            _ => None,
        })
    }

    /// What the terminal agent of `pane` was and how it ended so far, or
    /// `None` when `pane` is not the agent of a task. Read from the pane, so
    /// it holds when the task or its link is gone.
    pub(crate) fn agent_ran(
        &mut self,
        pane: PaneId,
        stopped: bool,
    ) -> Option<crate::app::ended::Ran> {
        let pty = self.panes.get_mut(&pane)?.pty_mut()?;
        if let Some(crate::app::ended::Ran::Agent { stopped: s, .. }) = pty.agent.as_mut() {
            *s |= stopped;
        }
        pty.agent.clone()
    }

    /// What a terminal agent's process did: its first sign of life marks the
    /// task, its exit code is kept and its exit ends the link before the pane
    /// closes.
    pub(crate) fn term_event(&mut self, pane: PaneId, event: &PtyEvent) -> Vec<Effect> {
        if self.term_mut(pane).is_none() {
            return Vec::new();
        }
        match event {
            PtyEvent::Status(code) => {
                if let Some(term) = self.term_mut(pane).filter(|t| t.end.is_none()) {
                    term.status = Some(*code);
                }
            }
            PtyEvent::Exited => self.end_term(pane, false),
            PtyEvent::Output(_) | PtyEvent::Signal(_) => {}
        }
        match self.task_opening.remove(&pane) {
            Some(open) => self.task_launched(open, pane),
            None => Vec::new(),
        }
    }

    /// Ends the link of a terminal agent, once: how it ended and the last rows
    /// of its screen, copied before the pane goes.
    fn end_term(&mut self, pane: PaneId, stopped: bool) {
        let now = self.now();
        let tail = match self.panes.get_mut(&pane).and_then(PaneState::pty_mut) {
            Some(pty) => tail::grid_tail(&mut pty.emu, EXIT_ROWS, EXIT_COLS),
            None => Vec::new(),
        };
        if let Some(term) = self.term_mut(pane).filter(|t| t.end.is_none()) {
            term.stopped |= stopped;
            term.end = Some((end_of(term.status, term.stopped), now));
            term.tail = tail;
        }
        // Only the last ended agents of a task keep their link.
        let key = self.task_key_of(pane).cloned();
        if let Some(links) = key.and_then(|key| self.task_links.get_mut(&key)) {
            let ended = |l: &Link| matches!(l, Link::Term(t) if t.end.is_some());
            let mut extra = links
                .iter()
                .filter(|l| ended(l))
                .count()
                .saturating_sub(KEEP_ENDED);
            links.retain(|l| {
                let old = extra > 0 && ended(l);
                extra -= usize::from(old);
                !old
            });
        }
    }

    /// Panes about to close: a terminal agent still running is recorded as
    /// cancelled, with its tail, before its screen goes. One that never spoke
    /// is not: its task was never marked.
    pub(crate) fn end_closing(&mut self, panes: &[PaneId]) {
        for &pane in panes {
            let running = self.term_mut(pane).is_some_and(|t| t.end.is_none());
            if running && !self.task_opening.contains_key(&pane) {
                self.end_term(pane, true);
            }
        }
    }

    /// The rows copied from the screen of the ended terminal agent of `pane`.
    pub fn term_copy(&self, pane: PaneId) -> &[String] {
        let mut links = self.task_links.values().flatten();
        links
            .find_map(|l| match l {
                Link::Term(t) if t.pane == pane => Some(t.tail.as_slice()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// The pane of the last terminal agent of `id` that is still open.
    pub(super) fn live_term(&self, id: TaskId) -> Option<(PaneId, &'static str)> {
        let links = self.links_of(id)?;
        links.iter().rev().find_map(|l| match l {
            Link::Term(t) if t.end.is_none() && self.panes.contains_key(&t.pane) => {
                Some((t.pane, t.program))
            }
            _ => None,
        })
    }

    /// Only `y` stops the agent: its link ends as cancelled and its pane
    /// closes as a user closing it would close it.
    pub(super) fn on_stop_key(
        &mut self,
        (id, program, asked): (TaskId, &'static str, PaneId),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Stop(id, program, asked));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some("tasks: not stopped".to_owned());
            return Vec::new();
        }
        // The agent the question named, and no other one.
        let Some((pane, _)) = self.live_term(id).filter(|(pane, _)| *pane == asked) else {
            self.notice = Some(NO_LIVE.to_owned());
            return Vec::new();
        };
        // The process is killed; the pane stays, marked, for the user to close.
        let mut effects = self.stop_effect(pane);
        self.end_term(pane, true);
        // A launch that waited for this process waits no more.
        self.drop_task_pane(pane);
        let ran = self.agent_ran(pane, true);
        effects.extend(self.end_pane(pane, ran));
        effects
    }

    /// The process of a task's terminal agent did not start: the pane closes
    /// and the task is left as it was.
    pub(crate) fn task_spawn_failed(&mut self, pane: PaneId, error: &str) -> Vec<Effect> {
        // A worktree that is not there is offered to be forgotten (`s`).
        if let Some(open) = self.task_opening.get(&pane)
            && !(self.dir_exists)(&open.path)
        {
            let path = open.path.to_string_lossy().into_owned();
            self.gone_trees.insert(path);
        }
        let effects = self.remove_pane(pane);
        let why = sanitize::clean(error);
        let why: String = why
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(160)
            .collect();
        self.notice = Some(format!("{COULD_NOT_START} ({why})"));
        effects
    }

    /// Enter on a task opens its agent beside the board, `g` (`tab`) goes to
    /// the agent's own tab. With no agent, Enter is `a` unless the task is
    /// done, and the notice says the rest.
    pub(super) fn go_to_task(&mut self, tab: bool) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let Some(id) = board.and_then(Board::selected_id) else {
            self.notice = Some(NONE_SELECTED.to_owned());
            return Vec::new();
        };
        let task = board.and_then(|b| b.tasks().into_iter().find(|t| t.id == id));
        let done = task.is_some_and(|t| t.state == TaskState::Done);
        let launching = self.tasks.as_ref().and_then(|b| b.launching);
        if launching.is_some_and(|(task, _)| task == id) {
            self.notice = Some(LAUNCHING.to_owned());
            return Vec::new();
        }
        let Some((pane, agents)) = self.agent_of(id) else {
            if tab || done {
                self.notice = Some(NO_AGENT.to_owned());
                return Vec::new();
            }
            let effects = self.begin('a');
            self.opens_now();
            return effects;
        };
        // The question on its card is the one to open, with several.
        let card = self.tasks.as_ref().and_then(|b| b.card);
        let card = card.filter(|c| c.task == id && self.approval_pending(c.key.pane()));
        let pane = card.map_or(pane, |c| c.key.pane());
        self.go_to_agent(pane, tab);
        if agents > 1 && self.chat_has_keys() {
            self.say_too(format!(
                "tasks: #{} has {agents} agents; Tab picks another",
                id.0
            ));
        }
        Vec::new()
    }

    /// The chat of `pane` beside the board; its own tab for a terminal agent
    /// or when `tab` asks for it.
    pub(super) fn go_to_agent(&mut self, pane: PaneId, tab: bool) {
        let chat = self.panes.get(&pane).and_then(PaneState::chat_state);
        if chat.is_some() && !tab {
            return self.show_beside(pane);
        }
        if let (false, Some(term)) = (tab, self.term_mut(pane)) {
            let program = term.program;
            self.notice = Some(format!(
                "tasks: {program} is a terminal agent: it opens in its own tab"
            ));
        }
        self.show_pane(pane);
    }

    /// Activates the tab of `pane` and focuses it.
    fn show_pane_quietly(&mut self, pane: PaneId) {
        let Some(tab) = (self.tabs.iter()).position(|t| t.tree.leaves().contains(&pane)) else {
            return;
        };
        self.activate(tab);
        self.tabs[tab].zoom = false;
        self.set_focus_in(tab, pane);
    }

    /// Closes the board and shows `pane` in its tab.
    pub(in crate::app) fn show_pane(&mut self, pane: PaneId) {
        if !self.panes.contains_key(&pane) {
            self.notice = Some(AGENT_GONE.to_owned());
            return;
        }
        let chat = self.named_beside();
        self.close_board();
        self.show_pane_quietly(pane);
        self.say_chat_stays(chat);
    }
}
