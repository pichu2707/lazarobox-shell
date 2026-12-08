//! Launching a chat for a task from the board (task-board S3a): the picker,
//! the worktree it needs first, the chat in its own tab, the in-memory link
//! and the jump back to it. A refusal is always a notice.

use super::*;
use crate::core::tasks::{
    Launch,
    launch::{Link, TERMINAL_AGENTS},
};

pub(super) const LAUNCHING: &str = "tasks: an agent is launching; wait for it";
const PICK_KEYS: &str = "tasks: Up/Down choose, Enter launches, Esc cancels";
const LATER: &str =
    "tasks: terminal agents arrive in a later release; the lazarobox chat launches now";
const NO_AGENT: &str = "tasks: no live agent for this task; a launches one, Esc closes";
const NO_ROOM: &str = "tasks: no room to open the agent here";
const REFUSED: &str = "tasks: the task folder was refused; no agent opened";
const UNMARKED: &str = "tasks: the agent opened but the task was not marked doing";

/// The rows of the picker: the chat, then the terminal agents.
const ROWS: usize = TERMINAL_AGENTS.len() + 1;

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
            let found = self.terminal_agents.iter().any(|f| f == program);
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
    /// split of that tab after. The board stays until the task is marked.
    fn launch(&mut self, id: TaskId, path: String) -> Vec<Effect> {
        let before = self.panes.len();
        let live = self.live_pane(id);
        if let Some(pane) = live {
            self.show_pane_quietly(pane);
        }
        let effects = self.open_chat_in(Some(PathBuf::from(path)), live.is_none());
        if self.panes.len() == before {
            self.notice = Some(NO_ROOM.to_owned());
            return effects;
        }
        let pane = self.tab().focus;
        (self.task_links.entry(id).or_default()).push(Link::Chat(pane));
        self.task_opening.insert(pane, id);
        if let Some(board) = self.tasks.as_mut() {
            board.launching = Some(id);
        }
        effects
    }

    /// The folder was accepted: the task goes to `doing` (a `review` or
    /// `done` task keeps its state) and records the launch.
    pub(crate) fn task_launched(&mut self, id: TaskId, pane: PaneId) -> Vec<Effect> {
        let now = (self.wall)();
        let effects = self.change(id, move |task| {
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
        match self.tasks.as_mut() {
            Some(board) if !effects.is_empty() => board.landing = Some(pane),
            Some(board) => board.launching = None,
            None => self.notice = Some(UNMARKED.to_owned()),
        }
        effects
    }

    /// The folder was refused: the pane closes, the task is left as it was.
    pub(crate) fn task_chat_refused(&mut self, pane: PaneId, id: TaskId) -> Vec<Effect> {
        if let Some(links) = self.task_links.get_mut(&id) {
            links.retain(|l| l.pane() != pane);
        }
        if let Some(board) = self.tasks.as_mut() {
            board.launching = None;
        }
        let effects = self.remove_pane(pane);
        self.notice = Some(REFUSED.to_owned());
        effects
    }

    /// Enter on a task: the tab of its agent, or why there is none.
    pub(super) fn jump_to_task(&mut self) {
        let Some(id) = self.tasks.as_ref().and_then(Board::selected_id) else {
            self.notice = Some(NONE_SELECTED.to_owned());
            return;
        };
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
