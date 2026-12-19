//! The way to an agent with more of them than fit: the scroll of the tiles,
//! the number of a task typed on the board and the size of its chat.

use super::{super::scroll::rect_has, *};

/// A number typed on the board is over this long after its last digit.
const NUMBER_WAIT: Duration = Duration::from_secs(1);

const STAYS: &str = "tasks: the tile you write to stays in view";
const NO_CHAT: &str = "tasks: no chat is open here; Enter opens one";

impl Board {
    /// The task whose number is exactly `text`.
    fn numbered(&self, text: &str) -> Option<TaskId> {
        let mut ids = self.tasks().into_iter().map(|t| t.id);
        ids.find(|id| id.0.to_string() == text)
    }

    /// Whether a number is being typed.
    pub(crate) fn typing_number(&self) -> bool {
        self.number.is_some()
    }
}

impl App {
    /// The tiles in view, from the row the board is at.
    pub(super) fn tiles_view(&self, count: usize) -> tiles::View {
        let top = self.tasks.as_ref().map_or(0, |b| b.top);
        let parts = self.board_parts(self.board_area());
        parts.view(count, top, None)
    }

    /// Whether the grid has room for a tile.
    pub(super) fn has_room(&self) -> bool {
        self.tiles_view(1).rows > 0
    }

    /// The picked tile, in view again for a text that goes to it.
    pub(super) fn tile_to_write(&mut self) -> Option<Tile> {
        let tile = self.picked_tile()?;
        if !self.has_room() {
            self.notice = Some(NO_ROOM.to_owned());
            return None;
        }
        self.tasks.as_mut()?.away = false;
        Some(tile)
    }

    /// Moves the grid `by` rows, or by the rows in view: only the grid, so the
    /// next arrow brings the picked tile back.
    pub(super) fn scroll_tiles(&mut self, down: bool, by: Option<usize>) {
        self.dirty = true;
        if let Some(Mode::Input(..)) = self.tasks.as_ref().map(|b| &b.mode) {
            self.notice = Some(STAYS.to_owned());
            return;
        }
        let view = self.tiles_view(self.board_tiles().len());
        let by = by.unwrap_or(view.rows);
        let to = [view.top.saturating_sub(by), (view.top + by).min(view.last)][usize::from(down)];
        if to == view.top {
            let side = ["above", "below"][usize::from(down)];
            self.notice = Some(format!("tasks: no more agents {side}"));
        } else if let Some(board) = self.tasks.as_mut() {
            (board.top, board.away) = (to, true);
        }
    }

    /// A wheel tick over the tiles moves them one row, whoever has the keys,
    /// while the board shows them and a view of the app does not cover it.
    pub(crate) fn wheel_on_tiles(&mut self, mouse: &MouseEvent, down: bool) -> bool {
        use InputMode::{ChatCopy, Tasks, Terminal};
        let sight = matches!(self.input, Tasks | Terminal | ChatCopy(_));
        let shown = sight && self.board().is_some_and(|b| b.loadout_view().is_none());
        let on = |grid: &Rect| rect_has(grid, mouse.column, mouse.row);
        let over = shown && self.config.mouse && on(&self.board_parts(self.board_area()).grid);
        if over {
            self.scroll_tiles(down, Some(1));
        }
        over
    }

    /// The tile to keep in view: the picked one, the one of the chat with the
    /// keys, else the first agent of the selected task, its drawn chat before.
    pub(super) fn sought(&self, tiles: &[Tile]) -> Option<AgentKey> {
        let board = self.tasks.as_ref()?;
        let drawn = self.drawn_chat().map(|(chat, _)| AgentKey::Chat(chat));
        if board.tiles_focus || self.chat_has_keys() {
            return if board.tiles_focus { board.tile } else { drawn };
        }
        let task = Some(board.selected_id()?);
        let mine = || tiles.iter().filter(|t| t.task == task).map(|t| t.key);
        mine().find(|key| Some(*key) == drawn).or(mine().next())
    }

    /// The end of every update: the tile to keep is in view, unless the user
    /// scrolled away and neither it nor the grid changed and no agent went.
    pub(super) fn settle_tiles(&mut self) {
        let Some((grid, was, count)) = self.board().map(|b| b.seen) else {
            return;
        };
        let tiles = self.board_tiles();
        let parts = self.board_parts(self.board_area());
        let key = self.sought(&tiles);
        let at = tiles.iter().position(|t| Some(t.key) == key);
        let Some(board) = self.tasks.as_mut().filter(|_| parts.grid.height > 0) else {
            return;
        };
        board.away &= (grid, was) == (parts.grid, key) && tiles.len() >= count;
        board.seen = (parts.grid, key, tiles.len());
        let keep = at.filter(|_| !board.away);
        let top = parts.view(tiles.len(), board.top, keep).top;
        self.dirty |= top != board.top;
        board.top = top;
    }

    /// `z`: the chat that is open takes the whole body, with the keys.
    pub(super) fn enlarge_chat(&mut self) {
        match (self.beside(), self.tasks.as_mut()) {
            (Some(chat), Some(board)) => {
                board.zoom = true;
                self.show_beside(chat);
            }
            _ => self.notice = Some(NO_CHAT.to_owned()),
        }
    }

    /// A key of the board goes by the number first. `true` when it does nothing
    /// else: a digit, or the `Enter` of a number that has no task.
    pub(super) fn takes_number(&mut self, key: &KeyEvent, held: bool) -> bool {
        self.expire_number();
        // A question that opens by itself does not take the digits of a number.
        let nav = |b: &Board| b.typing_number() || matches!(b.mode, Mode::Nav);
        if !self.tasks.as_ref().is_some_and(nav) {
            return false;
        }
        match key.code {
            KeyCode::Char(c @ '0'..='9') if key.modifiers.is_empty() => {
                if !held {
                    self.type_number(c);
                }
                true
            }
            _ => self.end_number() && key.code == KeyCode::Enter,
        }
    }

    /// Adds `digit` and goes to the task that has the number so far. With none,
    /// the number goes on only while a longer one can have a task.
    fn type_number(&mut self, digit: char) {
        let now = (self.clock)();
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        if board.store().is_none() {
            self.notice = Some(board.blocked().unwrap_or(READING).to_owned());
            return;
        }
        let mut text = board.number.take().map_or(String::new(), |n| n.0);
        text.push(digit);
        let task = board.numbered(&text);
        let starts = |t: &&Task| t.id.0.to_string().starts_with(&text);
        if task.is_none() && !board.tasks().iter().any(starts) {
            self.notice = Some(format!("tasks: no task #{text}"));
            return;
        }
        board.number = Some((text, now));
        if let Some(id) = task {
            self.go_to_number(id);
        }
    }

    /// Selects task `id`; with the tiles in focus, the tile that `Enter` on it
    /// would open, or the list when it has none.
    fn go_to_number(&mut self, id: TaskId) {
        let agent = self.agent_of(id).map(|(pane, _)| AgentKey::Chat(pane));
        if let Some(board) = self.tasks.as_mut() {
            board.select(id);
            board.away = false;
            if board.tiles_focus {
                (board.tile, board.tiles_focus) = (agent, agent.is_some());
            }
        }
    }

    /// The number is over: `true`, with a notice, when no task has it.
    fn end_number(&mut self) -> bool {
        let Some((text, _)) = self.tasks.as_mut().and_then(|b| b.number.take()) else {
            return false;
        };
        let none = self.board().and_then(|b| b.numbered(&text)).is_none();
        if none {
            self.notice = Some(format!("tasks: no task #{text}"));
        }
        none
    }

    /// Ends a number whose time passed; `true` when one did.
    pub(crate) fn expire_number(&mut self) -> bool {
        let now = (self.clock)();
        let number = self.tasks.as_ref().and_then(|b| b.number.as_ref());
        let over = number.is_some_and(|(_, at)| now.duration_since(*at) >= NUMBER_WAIT);
        if over {
            self.end_number();
            self.dirty = true;
        }
        over
    }
}
