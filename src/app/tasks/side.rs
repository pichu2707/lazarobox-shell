//! The chat beside the board: which side has the keys, where each one goes,
//! and what keeps a key out of a pane the board hides. The board has the keys
//! in `InputMode::Tasks`; in any other mode, with the board open, its chat has.

use super::*;
use crate::core::layout::Tiling;
use crate::core::prefix::{PrefixAction, Step};

const ONLY_BOARD: &str = "tasks: only the board is beside this chat; Ctrl+Space h goes there";
const CLOSE_FIRST: &str = "tasks: close the board first (Ctrl+Space h, then Esc)";
const BOARD_CLOSED: &str = "tasks: the board closed; Ctrl+Space B opens it again";
const CHAT_CLOSED: &str = "tasks: the board chat closed; o opens another";
const NO_TOOLS_YET: &str = "This chat cannot read or change the tasks yet;";
const STILL_OPENING: &str = "tasks: the chat is still opening; type again in a moment";

/// The board and the chat that is open beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub(super) chat: PaneId,
    has_keys: bool,
    at: tiles::Beside,
}

impl App {
    /// Whether the board is open and the keys go to the chat beside it.
    pub fn chat_has_keys(&self) -> bool {
        self.tasks.is_some() && self.input != InputMode::Tasks
    }

    /// The live chat of the board's repository, beside it or not.
    fn board_chat(&self) -> Option<PaneId> {
        let repo = self.tasks.as_ref()?.repo.as_ref()?;
        let chat = *self.board_chats.get(repo)?;
        self.panes.contains_key(&chat).then_some(chat)
    }

    /// The chat is beside the board while it has the focus of its tab.
    pub(crate) fn board_split(&self) -> Option<Split> {
        let chat = self.board_chat().filter(|id| *id == self.tab().focus)?;
        let has_keys = self.chat_has_keys();
        Some(Split {
            chat,
            has_keys,
            at: tiles::beside(self.screen.body, has_keys, self.tab().zoom),
        })
    }

    /// The part of the body the board is drawn in.
    pub fn board_area(&self) -> Rect {
        self.board_split().map_or(self.screen.body, |s| s.at.board)
    }

    /// The chat that is drawn beside the board, and where.
    pub(crate) fn drawn_chat(&self) -> Option<(PaneId, Rect)> {
        let split = self.board_split()?;
        Some((split.chat, split.at.chat?))
    }

    /// What is drawn over the body with the board open: its chat, if any.
    pub(crate) fn board_tiling(&self) -> Tiling {
        let line = self.board_split().and_then(|s| s.at.separator);
        Tiling {
            panes: self.drawn_chat().into_iter().collect(),
            separators: line.into_iter().collect(),
        }
    }

    /// `o`: the chat of this repository takes the keys, opened when there is
    /// none. It is ready to type: an empty conversation and not the list.
    pub(super) fn open_beside(&mut self) -> Vec<Effect> {
        let board = self.tasks.as_ref();
        let Some(repo) = board.and_then(|b| b.repo.clone()) else {
            let why = board.and_then(Board::blocked).unwrap_or(READING);
            self.notice = Some(why.to_owned());
            return Vec::new();
        };
        let mut effects = Vec::new();
        if let Some(chat) = self.board_chat() {
            self.bring(chat);
        } else {
            effects = self.open_chat_in(Some(repo.clone()), true);
            self.board_chats.insert(repo, self.tab().focus);
            if let Some(chat) = self.focused_state_mut().chat_mut() {
                chat.close_list();
            }
        }
        self.input = InputMode::Terminal;
        self.rearm_github_dialog(self.tab().focus);
        effects
    }

    /// The open board gets the keys back, as it was left.
    pub(super) fn board_takes_keys(&mut self) -> Vec<Effect> {
        self.tab_mut().zoom = false;
        self.input = InputMode::Tasks;
        self.offer_next()
    }

    /// A key after the prefix while the chat has the keys; `None` when it does
    /// the same as anywhere else. Nothing here acts on a pane the board hides.
    pub(crate) fn step_beside(&mut self, step: Step) -> Option<Vec<Effect>> {
        let (Step::Run(action), true) = (step, self.chat_has_keys()) else {
            return None;
        };
        let said = match action {
            PrefixAction::Focus(Direction::Left) => return Some(self.board_takes_keys()),
            PrefixAction::Focus(_) => ONLY_BOARD,
            PrefixAction::SplitRight
            | PrefixAction::SplitBelow
            | PrefixAction::EnterResize
            | PrefixAction::OpenChat
            | PrefixAction::CloseTab => CLOSE_FIRST,
            _ => return None,
        };
        self.input = InputMode::Terminal;
        self.notice = Some(said.to_owned());
        Some(Vec::new())
    }

    /// The user closes the board: back to the pane it was opened over, with
    /// the chat left running in its tab.
    pub(super) fn leave_board(&mut self) {
        let chat = self.board_split().map(|s| s.chat);
        let over = self.tasks.as_ref().and_then(|b| b.over);
        self.close_board();
        if let (Some(_), Some(over)) = (chat, over) {
            self.bring(over);
        }
        self.say_chat_stays(chat);
    }

    /// The tab of the `chat` that was beside a board that closed.
    pub(super) fn say_chat_stays(&mut self, chat: Option<PaneId>) {
        let chat = chat.filter(|id| *id != self.tab().focus);
        if let Some(tab) = chat.and_then(|id| self.tab_index(id)) {
            let tab = tab + 1;
            self.say_too(format!("tasks: the board chat stays open in tab {tab}"));
        }
    }

    /// The agent of a saved launch, when the chat keeps the keys.
    pub(super) fn say_landed(&mut self, pane: PaneId) {
        if let (Some(id), Some(tab)) = (self.task_of(pane), self.tab_index(pane)) {
            let line = format!("tasks: #{}'s agent is open in tab {}", id.0, tab + 1);
            self.say_too(line);
        }
    }

    /// The board chat takes no text until its folder is checked: it says so.
    pub(crate) fn say_opening(&mut self, id: PaneId) {
        if self.chat_has_keys() && self.tab().focus == id {
            self.notice = Some(STILL_OPENING.to_owned());
        }
    }

    fn tab_index(&self, pane: PaneId) -> Option<usize> {
        (self.tabs.iter()).position(|t| t.tree.leaves().contains(&pane))
    }

    /// Makes `pane` the focused one of the active tab, with its zoom as it is.
    pub(super) fn bring(&mut self, pane: PaneId) {
        if let Some(tab) = self.tab_index(pane) {
            self.activate(tab);
            self.set_focus_in(tab, pane);
        }
    }

    /// The end of every update: with the board open the keys go to it or to
    /// its chat, never to a pane under them. `before` is how the two were,
    /// `by_key` whether the user pressed a key.
    pub(crate) fn settle_board_chat(&mut self, before: Option<Split>, by_key: bool) -> Vec<Effect> {
        // Only a key typed in the chat leaves it: a launch that ends late does
        // not, and neither does one made on the board.
        if let Some(was) = before
            && self.tasks.is_some()
            && !(by_key && was.has_keys)
        {
            self.bring(was.chat);
        }
        let mut effects = Vec::new();
        if self.chat_has_keys() && self.board_split().is_none() {
            let moved = before.is_some_and(|was| was.chat == self.tab().focus);
            if moved || self.board_chat().is_some() {
                self.close_board();
                self.say_too(BOARD_CLOSED.to_owned());
            } else if self.input == InputMode::Terminal {
                effects = self.board_takes_keys();
                self.say_too(CHAT_CLOSED.to_owned());
            }
        }
        // A new tab lays the chat out as if it were hidden.
        let stale =
            (self.drawn_chat()).is_some_and(|(id, rect)| self.panes[&id].size != body_size(rect));
        if stale || self.board_split() != before {
            effects.extend(self.relayout());
            self.dirty = true;
        }
        effects
    }

    /// What the board chat says until it has tools for the tasks.
    pub(crate) fn board_chat_line(&self, id: PaneId) -> Option<String> {
        self.board_chats.values().find(|chat| **chat == id)?;
        let way = match self.board_split().is_some_and(|s| s.chat == id) {
            true => "h goes to",
            false => "B opens",
        };
        Some(format!("{NO_TOOLS_YET} Ctrl+Space {way} the board"))
    }
}
