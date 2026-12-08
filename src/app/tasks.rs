//! The task board in the app (task-board S1b): the screen over the tab, read
//! from the `.lzr` thread when it opens. Read-only: it never writes a task and
//! no key reaches a pane while it is open.

use super::*;
use crate::core::ai::memory::local::port::{Failure, LocalCmd, TasksReply};
use crate::core::tasks::{
    Task, TaskId,
    store::Store,
    tiles::{self, Pager},
};

/// What a refused or unbound key says.
const KEYS_LINE: &str = "tasks: Up/Down select, [ ] page, Esc closes";
const NO_REPO: &str = "tasks need a git repo";
const NO_ARGUMENTS: &str = "/tasks takes no arguments";
const CONFLICT: &str = "tasks: the file changed on disk; showing it again";

/// What the board has to show.
enum View {
    Loading,
    Ready(Store),
    /// The tasks cannot be shown: the line says why.
    Blocked(String),
}

/// The open board: the tasks as read, the selection and the page.
pub struct Board {
    /// Which load this board waits for.
    seq: u64,
    view: View,
    selected: usize,
    pager: Pager,
}

impl Board {
    fn loading(seq: u64) -> Board {
        Board {
            seq,
            view: View::Loading,
            selected: 0,
            pager: Pager::default(),
        }
    }

    /// The tasks in column order; none until they are read.
    pub fn tasks(&self) -> Vec<&Task> {
        match &self.view {
            View::Ready(store) => tiles::ordered(&store.tasks),
            _ => Vec::new(),
        }
    }

    pub fn loading_now(&self) -> bool {
        matches!(self.view, View::Loading)
    }

    /// Why there is nothing to show, when there is a reason.
    pub fn blocked(&self) -> Option<&str> {
        match &self.view {
            View::Blocked(line) => Some(line),
            _ => None,
        }
    }

    /// The selected row, `None` on an empty board.
    pub fn selected(&self) -> Option<usize> {
        let last = self.tasks().len().checked_sub(1)?;
        Some(self.selected.min(last))
    }

    pub fn selected_id(&self) -> Option<TaskId> {
        let at = self.selected()?;
        Some(self.tasks()[at].id)
    }
}

/// The line for a failed read or write.
fn failure_line(failure: &Failure) -> String {
    match failure {
        Failure::ReadOnly(folder) => format!("tasks: {folder} cannot be written"),
        Failure::Io(why) | Failure::Unavailable(why) => format!("tasks: {why}"),
    }
}

impl App {
    /// The open board, for the renderer.
    pub fn board(&self) -> Option<&Board> {
        self.tasks.as_ref()
    }

    /// Opens the board over the tab and asks the `.lzr` thread for the tasks.
    /// The focus and every pane stay as they are.
    pub(super) fn open_board(&mut self) -> Vec<Effect> {
        let Some(cwd) = self.inherited_cwd() else {
            self.notice = Some(NO_REPO.to_owned());
            return Vec::new();
        };
        self.board_seq += 1;
        self.tasks = Some(Board::loading(self.board_seq));
        self.input = InputMode::Tasks;
        self.dirty = true;
        vec![Effect::LocalMemory(LocalCmd::TasksLoad {
            pane: self.tab().focus,
            cwd: cwd.to_string_lossy().into_owned(),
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

    fn close_board(&mut self) {
        self.tasks = None;
        self.input = InputMode::Terminal;
    }

    /// An answer of the `.lzr` thread about the tasks. Every outcome that
    /// needs a word is a notice; none is dropped.
    pub(super) fn on_tasks_reply(&mut self, seq: u64, reply: &TasksReply) -> Vec<Effect> {
        self.dirty = true;
        // A load answers the board that asked; a late one changes nothing.
        let mine = self.tasks.as_ref().is_some_and(|b| b.seq == seq);
        let line = match reply {
            TasksReply::NoRepo => {
                if mine {
                    self.close_board();
                }
                Some(NO_REPO.to_owned())
            }
            TasksReply::Loaded(store) => {
                let Some(board) = self.tasks.as_mut().filter(|_| mine) else {
                    return Vec::new();
                };
                board.view = View::Ready(store.clone());
                let skipped = store.skipped();
                (skipped > 0)
                    .then(|| format!("tasks: {skipped} unreadable record(s) left as they are"))
            }
            TasksReply::ReadOnly(why) => {
                if let Some(board) = self.tasks.as_mut().filter(|_| mine) {
                    board.view = View::Blocked(why.line().to_owned());
                }
                Some(why.line().to_owned())
            }
            TasksReply::Conflict(_) => Some(CONFLICT.to_owned()),
            TasksReply::Saved { gitignore, .. } => gitignore.as_ref().and_then(|g| g.line()),
            TasksReply::Failed(failure) => {
                let line = failure_line(failure);
                if let Some(board) = self.tasks.as_mut().filter(|b| mine && b.loading_now()) {
                    board.view = View::Blocked(line.clone());
                }
                Some(line)
            }
        };
        if line.is_some() {
            self.notice = line;
        }
        Vec::new()
    }

    /// A key on the board. Nothing here reaches a pane; a key that does
    /// nothing says so, once for a held one.
    pub(super) fn on_board_key(&mut self, key: &KeyEvent, held: bool) -> Vec<Effect> {
        let plain = matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT);
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        match key.code {
            _ if ctrl_c => self.close_board(),
            KeyCode::Esc if plain => self.close_board(),
            KeyCode::Up | KeyCode::Char('k') if plain => self.move_selection(false),
            KeyCode::Down | KeyCode::Char('j') if plain => self.move_selection(true),
            KeyCode::PageDown | KeyCode::Char(']') if plain => self.turn_page(true),
            KeyCode::PageUp | KeyCode::Char('[') if plain => self.turn_page(false),
            _ if !held => self.notice = Some(KEYS_LINE.to_owned()),
            _ => {}
        }
        Vec::new()
    }

    fn move_selection(&mut self, down: bool) {
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        if let Some(at) = board.selected() {
            let last = board.tasks().len() - 1;
            board.selected = if down {
                (at + 1).min(last)
            } else {
                at.saturating_sub(1)
            };
        }
    }

    fn turn_page(&mut self, forward: bool) {
        let per_page = tiles::areas(self.screen().body).per_page();
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        // No agent tiles yet: one page, so a page key only says where it is.
        if !board.pager.step(forward, Pager::pages(0, per_page)) {
            let end = if forward { "last" } else { "first" };
            self.notice = Some(format!("tasks: this is the {end} page"));
        }
    }
}
