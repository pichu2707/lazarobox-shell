//! The way to an agent with more of them than fit: the scroll of the tiles,
//! the number of a task typed on the board and the size of its chat.

use super::{super::scroll::rect_has, *};
use crate::core::ai::chat::approval::ASK_ARM_DELAY;

/// A number typed on the board is over this long after its last digit.
const NUMBER_WAIT: Duration = Duration::from_secs(1);

const STAYS: &str = "tasks: the tile you write to stays in view";
const NO_CHAT: &str = "tasks: no chat is open here; Enter opens one";

pub(super) const TITLE_KEYS: &str =
    "tasks: keys of a title do nothing here; pause a moment, then + creates a task";
/// The same in a question of the board, where `+` creates nothing.
const TITLE_IN_QUESTION: &str =
    "tasks: keys of a title do nothing here; pause a moment, then answer, or press Esc";

/// A text whose keys are no commands of the board until a pause.
pub(super) struct Cut {
    /// When it was cut, or its last key came.
    at: Instant,
    line: String,
    /// For a title typed after `n`, or pasted: whether it has begun.
    title: Option<bool>,
}

/// The card of a task: the agent `Enter` opens.
#[derive(Clone, Copy)]
pub(super) struct Card {
    pub(super) task: TaskId,
    pub(super) key: AgentKey,
    /// The chat that was open and how many agents the task had.
    of: (Option<PaneId>, usize),
}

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

    /// The tile to keep in view: the one of the chat with the keys, else the
    /// card they act on.
    pub(super) fn sought(&self) -> Option<AgentKey> {
        match self.chat_has_keys() {
            true => self.drawn_chat().map(|(chat, _)| AgentKey::Chat(chat)),
            false => self.board_target(),
        }
    }

    /// The end of every update: the selected task has its card. It is another
    /// agent only when the selection, the open chat or its agents change: one
    /// that starts to wait does not take the place of the one on screen.
    pub(super) fn settle_card(&mut self) {
        let task = self.tasks.as_ref().and_then(Board::selected_id);
        let links = task.and_then(|id| self.links_of(id));
        let of = (self.beside(), links.map_or(0, Vec::len));
        let same =
            |c: &Card| (Some(c.task), c.of) == (task, of) && self.panes.contains_key(&c.key.pane());
        let card = self.tasks.as_ref().and_then(|b| b.card).filter(same);
        let card = card.or_else(|| {
            let (pane, _) = self.agent_of(task?)?;
            let key = AgentKey::Chat(pane);
            Some(Card {
                task: task?,
                key,
                of,
            })
        });
        if let Some(board) = self.tasks.as_mut() {
            board.card = card;
        }
    }

    /// The line of an agent that ended closes: it goes to nobody else.
    fn settle_line(&mut self, tiles: &[Tile]) {
        let Some(Mode::Input(aim, field, _)) = self.tasks.as_ref().map(|b| &b.mode) else {
            return;
        };
        let takes = |t: &Tile| t.key == aim.key && refuses_text(t).is_none();
        if tiles.iter().any(takes) {
            return;
        }
        let lost = ["; the text was not sent", ""][usize::from(field.char_count() == 0)];
        let line = format!("tasks: {} ended and its line closed{lost}", aim.title);
        if let Some(board) = self.tasks.as_mut() {
            board.mode = Mode::Nav;
        }
        self.cut(&line, None);
        self.say_too(line);
        self.dirty = true;
    }

    /// Whether a key is still of the text whose line closed, or of a title
    /// typed after `n`: it is no key of the board until the user stops for a
    /// moment.
    pub(super) fn typed_for_cut_line(&mut self, key: &KeyEvent, held: bool) -> bool {
        let now = self.now();
        let cut = self.tasks.as_mut().and_then(|b| b.cut_off.take());
        let typing = |cut: &Cut| now.duration_since(cut.at) < ASK_ARM_DELAY;
        let Some(mut cut) = cut.filter(typing) else {
            return false;
        };
        cut.at = now;
        // A question takes none of them: its digits and its Enter act.
        let list = (self.tasks.as_ref()).is_some_and(|b| matches!(b.mode, Mode::Nav));
        let mut takes = true;
        if let Some(begun) = cut.title {
            let plain = matches!(key.modifiers, KeyModifiers::NONE | KeyModifiers::SHIFT);
            let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
            match key.code {
                // Shift on its own, and the rest of the hold of `n`.
                KeyCode::Modifier(_) | KeyCode::CapsLock => {}
                KeyCode::Char('n') if held && !begun => {}
                KeyCode::Esc | KeyCode::Up | KeyCode::Down => return false,
                KeyCode::PageUp | KeyCode::PageDown => return false,
                _ if ctrl_c || prefix::is_prefix(key) => return false,
                // Once it has begun these write in it, or edit it.
                KeyCode::Char('+') | KeyCode::Left | KeyCode::Right if !begun => return false,
                _ if !plain && !begun => return false,
                // With no letter yet they go on to the next agent.
                KeyCode::Char('0'..='9') | KeyCode::Tab if list && !begun => takes = false,
                KeyCode::Enter if list && !begun => (takes, cut.title) = (false, Some(true)),
                _ => cut.title = Some(true),
            }
        }
        if takes && cut.title != Some(false) {
            let asked = !list && cut.title.is_some();
            self.notice = Some([&*cut.line, TITLE_IN_QUESTION][usize::from(asked)].to_owned());
        }
        if let Some(board) = self.tasks.as_mut() {
            // A number the title began with is no number.
            board.number.take_if(|_| cut.title == Some(true) && takes);
            board.cut_off = Some(cut);
        }
        takes
    }

    /// The keys that come next are of a text, not of the board, and `line`
    /// says it. `n` was the key of a new task: a `title` typed after it, out of
    /// habit, is no command, whatever `n` did. One that is pasted has begun.
    pub(super) fn cut(&mut self, line: &str, title: Option<bool>) {
        let (at, line) = (self.now(), line.to_owned());
        if let Some(board) = self.tasks.as_mut() {
            board.cut_off = Some(Cut { at, line, title });
        }
    }

    /// Whether the card of `key` is in the rows of the grid on screen.
    pub(super) fn in_view(&self, key: AgentKey) -> bool {
        let tiles = self.board_tiles();
        let view = self.tiles_view(tiles.len());
        let mut shown = tiles.iter().skip(view.first).take(view.cells.len());
        shown.any(|tile| tile.key == key)
    }

    /// `pane N, in tab M`.
    pub(super) fn place_of(&self, shell: PaneId) -> String {
        let tab = self.tab_index(shell).map_or(0, |tab| tab + 1);
        format!("pane {}, in tab {tab}", self.pane_number(shell))
    }

    /// What `y` on the card of `who` says before the command is written.
    pub(super) fn sending_line(&mut self, who: &str, shell: PaneId) -> String {
        let line = format!(
            "tasks: {who}: sending its command to {}",
            self.place_of(shell)
        );
        if let Some(board) = self.tasks.as_mut() {
            board.sending = Some((shell, line.clone()));
        }
        line
    }

    /// `line` takes the place of the one that said a command was being sent.
    fn say_sent(&mut self, line: &str) {
        let sent = self.tasks.as_mut().and_then(|b| b.sending.take());
        self.dirty = true;
        match (self.notice.as_mut(), sent) {
            (Some(said), Some((_, old))) if said.contains(&old) => *said = said.replace(&old, line),
            _ => self.say_too(line.to_owned()),
        }
    }

    /// The command approved on the board was written, or was not and why. That
    /// it runs is said for a card only: the chat that is open shows its own.
    pub(crate) fn say_card_run(&mut self, chat: PaneId, shell: PaneId, not: Option<&str>) {
        let silent = |b: &Board| not.is_none() && b.sending.is_none();
        if self.tasks.as_ref().is_none_or(silent) {
            return;
        }
        let who = self.agent_name(AgentKey::Chat(chat)).short();
        let place = self.place_of(shell);
        self.say_sent(&match not {
            Some(why) if self.chat_has_keys() => {
                format!("tasks: {who}'s command did not run: {why}; see {place}")
            }
            Some(why) => format!("tasks: {who}'s command did not run: {why}; Enter opens its chat"),
            None => format!("tasks: {who}'s command runs in {place}"),
        });
    }

    /// The end of every update: a command nobody waits for any more (its turn,
    /// its chat or its pane ended) is not said to be on its way. A refusal
    /// comes before any of them, so this one was written.
    pub(super) fn settle_sending(&mut self) {
        let Some((shell, line)) = self.tasks.as_ref().and_then(|b| b.sending.clone()) else {
            return;
        };
        let pty = self.panes.get(&shell).and_then(PaneState::pty);
        let waits = pty.is_some_and(|pty| pty.run.as_ref().is_some_and(|run| run.unseen));
        let said = (self.notice.as_ref()).is_some_and(|said| said.contains(&line));
        if said && !waits {
            let ended = "'s call ended; its command went";
            self.say_sent(&line.replace(": sending its command", ended));
        }
    }

    /// The end of every update: the tile to keep is in view, unless the user
    /// scrolled away and neither it nor the grid changed and no agent went.
    pub(super) fn settle_tiles(&mut self) {
        let Some((grid, was, count, _)) = self.board().map(|b| b.seen) else {
            return;
        };
        let tiles = self.board_tiles();
        self.settle_line(&tiles);
        let parts = self.board_parts(self.board_area());
        let key = self.sought();
        let at = tiles.iter().position(|t| Some(t.key) == key);
        let Some(board) = self.tasks.as_mut().filter(|_| parts.grid.height > 0) else {
            return;
        };
        board.away &= (grid, was) == (parts.grid, key) && tiles.len() >= count;
        let keep = at.filter(|_| !board.away);
        let top = parts.view(tiles.len(), board.top, keep).top;
        let seen = (parts.grid, key, tiles.len(), (at, top));
        // What was drawn is not what the next key answers when the card moved
        // or the key goes to a question of the board: its delay starts again.
        let moved = seen != board.seen;
        self.dirty |= top != board.top || was.is_some_and(|was| Some(was) != key);
        if moved || !matches!(board.mode, Mode::Nav) {
            self.dirty |= board.drawn.clear();
        }
        (board.top, board.seen) = (top, seen);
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
