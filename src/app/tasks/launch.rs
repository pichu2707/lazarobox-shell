//! Launching a chat for a task from the board (task-board S3a): the picker,
//! the worktree it needs first, the chat in its own tab, the in-memory link
//! and the jump back to it. A refusal is always a notice.

use super::*;
use crate::core::ai::chat::folder::{Probed, Refusal, Verdict};
use crate::core::tasks::{
    Launch,
    launch::{Link, TERMINAL_AGENTS, beside},
};

pub(super) const LAUNCHING: &str = "tasks: an agent is launching; wait for it";
const PICK_KEYS: &str = "tasks: Up/Down choose, Enter launches, Esc cancels";
const LATER: &str =
    "tasks: terminal agents arrive in a later release; the lazarobox chat launches now";
const NO_AGENT: &str = "tasks: no live agent for this task; a launches one, Esc closes";
const NO_ROOM: &str = "tasks: no room to open the agent here";

/// A chat opening for a task, with what marking the task needs once its
/// folder is probed: the board may be closed by then.
pub(crate) struct Opening {
    task: TaskId,
    path: PathBuf,
    cwd: String,
    store: Store,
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
    /// Why the probe of the folder does not accept it for this task's chat.
    fn refusal(&self, result: &Result<Probed, Refusal>) -> Option<String> {
        let why = match result {
            Ok(p) => match p.verdict {
                Verdict::Concrete if p.path == self.path => return None,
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

impl App {
    /// The task an agent pane was launched for.
    pub(crate) fn task_of(&self, pane: PaneId) -> Option<TaskId> {
        let linked = |links: &Vec<Link>| links.iter().any(|l| l.pane() == pane);
        (self.task_links.iter())
            .find(|(_, links)| linked(links))
            .map(|(id, _)| *id)
    }

    /// The first pane of `id` that is still open.
    fn live_pane(&self, id: TaskId) -> Option<PaneId> {
        let links = self.task_links.get(&id)?;
        (links.iter().map(|l| l.pane())).find(|p| self.panes.contains_key(p))
    }

    pub(super) fn on_pick_key(
        &mut self,
        id: TaskId,
        at: usize,
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        match key.code {
            _ if ctrl_c => Vec::new(),
            KeyCode::Esc if plain => Vec::new(),
            KeyCode::Up | KeyCode::Char('k') if plain => {
                self.keep(Mode::Pick(id, at.saturating_sub(1)))
            }
            KeyCode::Down | KeyCode::Char('j') if plain => {
                self.keep(Mode::Pick(id, (at + 1).min(ROWS - 1)))
            }
            KeyCode::Enter if plain && held => self.keep(Mode::Pick(id, at)),
            KeyCode::Enter if plain => self.choose(id, at),
            _ => {
                self.notice = (!held).then(|| PICK_KEYS.to_owned());
                self.keep(Mode::Pick(id, at))
            }
        }
    }

    /// Enter on a picker row: the chat launches (after its worktree exists);
    /// a terminal agent says why it does not yet.
    fn choose(&mut self, id: TaskId, at: usize) -> Vec<Effect> {
        if at > 0 {
            let program = TERMINAL_AGENTS[at - 1];
            let found =
                (self.tasks.as_ref()).is_some_and(|b| b.detected.iter().any(|f| f == program));
            self.notice = Some(if found {
                LATER.to_owned()
            } else {
                format!("tasks: {program} is not on PATH")
            });
            return self.keep(Mode::Pick(id, at));
        }
        match self.worktree_of(id) {
            None => {
                self.notice = Some(GONE.to_owned());
                Vec::new()
            }
            Some(Some(path)) => self.launch(id, path),
            Some(None) => {
                if let Some(board) = self.tasks.as_mut() {
                    board.after = Some(id);
                }
                self.keep(Mode::Start(id))
            }
        }
    }

    /// The worktree of task `id`; `None` when the task is not on the board.
    fn worktree_of(&self, id: TaskId) -> Option<Option<String>> {
        let task = (self.tasks.as_ref()?.store()?.tasks.iter()).find(|t| t.id == id)?;
        Some(task.worktree.clone())
    }

    /// The worktree was recorded: launch the chat that waited for it.
    pub(super) fn launch_after_save(&mut self, id: TaskId) -> Vec<Effect> {
        match self.worktree_of(id).flatten() {
            Some(path) => self.launch(id, path),
            None => Vec::new(),
        }
    }

    /// Opens a chat in `path` for `id`: a tab of its own the first time, a
    /// split of that tab after. The task is marked when its folder is probed,
    /// whether the board is still open or not.
    fn launch(&mut self, id: TaskId, path: String) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let (cwd, store) = (board.map(|b| b.cwd.clone()), board.and_then(|b| b.store()));
        let (Some(cwd), Some(store)) = (cwd, store.cloned()) else {
            return Vec::new();
        };
        if beside(Path::new(&cwd), id, Path::new(&path)).is_err() {
            self.notice = Some(not_beside(id, &path));
            return Vec::new();
        }
        let before = self.panes.len();
        let live = self.live_pane(id);
        if let Some(pane) = live {
            self.show_pane_quietly(pane);
        }
        let path = PathBuf::from(path);
        let effects = self.open_chat_in(Some(path.clone()), live.is_none());
        if self.panes.len() == before {
            self.notice = Some(NO_ROOM.to_owned());
            return effects;
        }
        if live.is_some() {
            self.notice = Some(format!(
                "tasks: #{} already has a live chat; opening another",
                id.0
            ));
        }
        let pane = self.tab().focus;
        (self.task_links.entry(id).or_default()).push(Link::Chat(pane));
        self.task_opening.insert(
            pane,
            Opening {
                task: id,
                path,
                cwd,
                store,
            },
        );
        if let Some(board) = self.tasks.as_mut() {
            board.launching = Some(id);
        }
        effects
    }

    /// The folder was accepted: the task goes to `doing` (a `review` or
    /// `done` task keeps its state) and records the launch.
    pub(crate) fn task_launched(&mut self, open: Opening, pane: PaneId) -> Vec<Effect> {
        let now = (self.wall)();
        self.gone_trees.remove(&*open.path.to_string_lossy());
        let id = open.task;
        let edit = Self::task_edit(id, move |task| {
            if task.state == TaskState::Todo {
                task.state = TaskState::Doing;
            }
            let extra = serde_json::Map::new();
            let kind = "chat".to_owned();
            task.launches.push(Launch {
                kind,
                launched: now,
                extra,
            });
            Ok(())
        });
        let effects = self.save_in(open.cwd, open.store, edit);
        self.marking = (!effects.is_empty()).then_some(id);
        match self.tasks.as_mut() {
            Some(board) if !effects.is_empty() => board.landing = Some(pane),
            Some(board) => board.launching = None,
            None => {}
        }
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
        if let Some(board) = self.tasks.as_mut() {
            board.launching = None;
        }
        let effects = self.remove_pane(pane);
        self.notice = Some(line);
        Some(effects)
    }

    /// A pane closed: its link, and the launch that waited for its folder.
    pub(crate) fn drop_task_pane(&mut self, pane: PaneId) {
        self.task_links
            .values_mut()
            .for_each(|l| l.retain(|l| l.pane() != pane));
        self.task_links.retain(|_, links| !links.is_empty());
        let task = self.task_opening.remove(&pane).map(|o| o.task);
        if let Some(board) = self
            .tasks
            .as_mut()
            .filter(|b| task.is_some() && b.launching == task)
        {
            board.launching = None;
        }
    }

    /// Enter on a task: the tab of its agent, or why there is none.
    pub(super) fn jump_to_task(&mut self) {
        let Some(id) = self.tasks.as_ref().and_then(Board::selected_id) else {
            self.notice = Some(NONE_SELECTED.to_owned());
            return;
        };
        if self.tasks.as_ref().is_some_and(|b| b.launching.is_some()) {
            self.notice = Some(LAUNCHING.to_owned());
            return;
        }
        match self.live_pane(id) {
            Some(pane) => self.show_pane(pane),
            None => self.notice = Some(NO_AGENT.to_owned()),
        }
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
    pub(super) fn show_pane(&mut self, pane: PaneId) {
        if !self.panes.contains_key(&pane) {
            self.notice = Some(GONE.to_owned());
            return;
        }
        self.close_board();
        self.show_pane_quietly(pane);
    }
}
