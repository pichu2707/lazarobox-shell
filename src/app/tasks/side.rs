//! The chat beside the board: which side has the keys, where each one goes,
//! and what keeps a key out of a pane the board hides. The board has the keys
//! in `InputMode::Tasks`; in any other mode, with the board open, its chat has.

use super::*;
use crate::core::ai::tools::registry::Family;
use crate::core::ai::{agents::AgentKey, chat::approval::ASK_ARM_DELAY, sanitize};
use crate::core::layout::Tiling;
use crate::core::prefix::{PrefixAction, Step};
use crate::core::width::cut_graphemes;

const ONLY_BOARD: &str = "tasks: only the board is beside this chat; Ctrl+Space h goes there";
const ALONE: &str = "tasks: the chat is already alone; there is no room for both";
const CLOSE_FIRST: &str = "tasks: close the board first (Ctrl+Space h, then Esc)";
const BOARD_CLOSED: &str = "tasks: the board closed; Ctrl+Space B opens it again";
const CHAT_CLOSED: &str = "tasks: the chat beside the board closed";
const NO_TOOLS_YET: &str = "This chat cannot read or change the tasks yet;";
const READS_ONLY: &str = "This chat can read the tasks but cannot change them yet;";
const STILL_OPENING: &str = "tasks: the chat is still opening; type again in a moment";

/// The columns the project of another repository takes in a name.
const PROJECT_MAX: usize = 12;

/// The board and the chat that is open beside it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub(super) chat: PaneId,
    has_keys: bool,
    pub(crate) at: tiles::Beside,
}

impl App {
    /// Whether the board is open and the keys go to the chat beside it.
    pub fn chat_has_keys(&self) -> bool {
        self.tasks.is_some() && self.input != InputMode::Tasks
    }

    /// The chat the panel holds, while its pane is open.
    pub(super) fn beside(&self) -> Option<PaneId> {
        let chat = self.tasks.as_ref()?.beside?;
        self.panes.contains_key(&chat).then_some(chat)
    }

    /// The live chat of the board's repository, beside it or not.
    fn board_chat(&self) -> Option<PaneId> {
        let repo = self.tasks.as_ref()?.repo.as_ref()?;
        let chat = *self.board_chats.get(repo)?;
        self.panes.contains_key(&chat).then_some(chat)
    }

    /// The chat is beside the board while it has the focus of its tab.
    pub(crate) fn board_split(&self) -> Option<Split> {
        let board = self.tasks.as_ref()?;
        let chat = self.beside().filter(|id| *id == self.tab().focus)?;
        let has_keys = self.chat_has_keys();
        Some(Split {
            chat,
            has_keys,
            at: tiles::beside(self.screen.body, has_keys, board.zoom, board.list_rows),
        })
    }

    /// The part of the body the board is drawn in.
    pub fn board_area(&self) -> Rect {
        self.board_split().map_or(self.screen.body, |s| s.at.board)
    }

    /// Where the board, drawn in `area`, puts its parts.
    pub fn board_parts(&self, area: Rect) -> tiles::Areas {
        self.board_split()
            .map_or_else(|| tiles::areas(area), |s| s.at.parts)
    }

    /// The rows the list needs to show every task with its agents.
    fn list_rows(&self) -> Option<usize> {
        let board = self.tasks.as_ref().filter(|b| b.beside.is_some())?;
        let graph = board.graph()?;
        let terms = (self.task_links.iter())
            .flat_map(|(key, links)| links.iter().map(move |link| (key, link)))
            .filter(|(_, link)| matches!(link, Link::Term(_)))
            .map(|(key, _)| key);
        let chats = self.agent_rows();
        let chats = (chats.iter()).filter_map(|row| self.task_key_of(row.snap.key.pane()));
        let own = |key: &&TaskKey| key.repo == board.repo();
        let agents: Vec<TaskId> = chats.chain(terms).filter(own).map(|key| key.id).collect();
        let rows = |task: &Task| {
            let waits = usize::from(graph.wait_of(task.id) != graph::Wait::Free);
            let mine = agents.iter().filter(|id| **id == task.id).count();
            1 + (waits + mine).max(1)
        };
        Some(board.tasks().into_iter().map(rows).sum())
    }

    fn count_list_rows(&mut self) {
        let rows = self.list_rows().unwrap_or_default();
        if let Some(board) = self.tasks.as_mut() {
            board.list_rows = rows;
        }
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
        if self.board_chat().is_none() && board.is_some_and(Board::asks_wide) {
            return self.keep(Mode::Wide(None, None));
        }
        let mut effects = Vec::new();
        let chat = self.board_chat().unwrap_or_else(|| {
            effects = self.open_chat_in(Some(repo.clone()), true);
            let chat = self.tab().focus;
            self.board_chats.insert(repo, chat);
            if let Some(chat) = self.focused_state_mut().chat_mut() {
                chat.close_list();
            }
            chat
        });
        self.show_beside(chat);
        effects
    }

    /// The chat of `pane` goes beside the board with the keys, its task
    /// selected. A key typed for another agent may still be on its way: the
    /// question it has waits its delay again.
    pub(crate) fn show_beside(&mut self, pane: PaneId) {
        let key = self.task_key_of(pane).cloned();
        if let Some(board) = self.tasks.as_mut() {
            if let Some(key) = key.filter(|key| key.repo == board.repo()) {
                board.select(key.id);
            }
            (board.beside, board.tiles_focus) = (Some(pane), false);
        }
        self.count_list_rows();
        self.bring(pane);
        self.input = InputMode::Terminal;
        self.rearm_question(pane);
        self.opens_now();
    }

    /// What `Enter` opened takes no answer for a moment.
    pub(super) fn opens_now(&mut self) {
        let now = (self.clock)();
        if let Some(board) = self.tasks.as_mut() {
            board.opened = Some(now);
        }
    }

    /// Whether that moment is not over yet.
    pub(crate) fn just_opened(&self) -> bool {
        let opened = self.tasks.as_ref().and_then(|b| b.opened);
        opened.is_some_and(|at| (self.clock)().duration_since(at) < ASK_ARM_DELAY)
    }

    /// The open board gets the keys back, as it was left.
    pub(super) fn board_takes_keys(&mut self) -> Vec<Effect> {
        self.input = InputMode::Tasks;
        self.offer_next()
    }

    /// Whether `key`, right after the prefix, is the size of the board's chat.
    pub(crate) fn sizes_chat(&self, key: &KeyEvent) -> bool {
        let plain = key.modifiers.is_empty() && key.code == KeyCode::Char('z');
        plain && self.input == InputMode::Prefix && self.chat_has_keys()
    }

    /// A key after the prefix while the chat has the keys; `None` when it does
    /// the same as anywhere else. Nothing here acts on a pane the board hides.
    pub(crate) fn step_beside(&mut self, step: Step) -> Option<Vec<Effect>> {
        let (Step::Run(action), true) = (step, self.chat_has_keys()) else {
            return None;
        };
        let said = match action {
            PrefixAction::Focus(Direction::Left | Direction::Up) => {
                return Some(self.board_takes_keys());
            }
            PrefixAction::Focus(_) => ONLY_BOARD,
            PrefixAction::ToggleZoom => {
                let before = self.board_split();
                self.tasks.as_mut()?.zoom ^= true;
                if self.board_split() == before {
                    self.tasks.as_mut()?.zoom ^= true;
                    self.notice = Some(ALONE.to_owned());
                }
                self.input = InputMode::Terminal;
                return Some(Vec::new());
            }
            PrefixAction::NextAgent => {
                self.input = InputMode::Terminal;
                self.go_to_next();
                return Some(Vec::new());
            }
            // The tab of the chat itself: no focus moves, so it closes here.
            PrefixAction::GotoTab(n) if usize::from(n) == self.active + 1 => {
                self.close_board();
                BOARD_CLOSED
            }
            PrefixAction::SplitRight
            | PrefixAction::SplitBelow
            | PrefixAction::EnterResize
            | PrefixAction::OpenChat
            | PrefixAction::CloseTab => CLOSE_FIRST,
            _ => return None,
        };
        self.input = InputMode::Terminal;
        self.say_too(said.to_owned());
        Some(Vec::new())
    }

    /// The user closes the board: back to the pane it was opened over, with
    /// the chat left running in its tab.
    pub(super) fn leave_board(&mut self) {
        let chat = self.named_beside();
        let over = self.tasks.as_ref().and_then(|b| b.over);
        self.close_board();
        if let (Some(_), Some(over)) = (&chat, over) {
            self.bring(over);
        }
        self.say_chat_stays(chat);
    }

    /// The tab of the `chat` that was beside a board that closed.
    pub(super) fn say_chat_stays(&mut self, chat: Option<(PaneId, String)>) {
        let chat = chat.filter(|(id, _)| *id != self.tab().focus);
        if let Some((tab, who)) = chat.and_then(|(id, who)| Some((self.tab_index(id)?, who))) {
            self.say_too(format!("tasks: {who} stays open in tab {}", tab + 1));
        }
    }

    /// The chat beside and what to call it once the board is closed.
    pub(super) fn named_beside(&self) -> Option<(PaneId, String)> {
        let chat = self.board_split()?.chat;
        Some((chat, self.whose(chat)))
    }

    /// `#1's agent`, or what a chat with no task is called in a notice.
    pub(super) fn whose(&self, chat: PaneId) -> String {
        let name = self.agent_name(AgentKey::Chat(chat));
        match name.number.is_empty() {
            false => format!("{}'s agent", name.who()),
            _ => ["the chat", "the board chat"][usize::from(self.is_board_chat(Some(chat)))].into(),
        }
    }

    /// What the board calls an agent, the same in every place: the number and
    /// title of its task, after its project for a task of another repository;
    /// the title of its chat with no task.
    pub fn agent_name(&self, agent: AgentKey) -> tiles::Name {
        let pane = agent.pane();
        let (key, board) = (self.task_key_of(pane), self.tasks.as_ref());
        let own = board.filter(|b| key.is_some_and(|key| b.repo() == key.repo));
        let project = match (key, own) {
            (Some(_), None) => cut_graphemes(&self.agent_project(pane), PROJECT_MAX),
            _ => String::new(),
        };
        let worker = match agent {
            AgentKey::Worker(_, key) => format!("w{}", key.worker.0),
            AgentKey::Chat(_) => String::new(),
        };
        let number = key.map_or(String::new(), |key| format!("#{}", key.id.0));
        let chat = self.panes.get(&pane).and_then(PaneState::chat_state);
        let title = match own
            .zip(key)
            .and_then(|(b, key)| b.store()?.tasks.iter().find(|t| t.id == key.id))
        {
            Some(task) => Some(task.title.clone()),
            None if self.is_board_chat(Some(pane)) => Some("board chat".to_owned()),
            None => board.zip(chat).and_then(|(b, chat)| b.title(pane, chat)),
        };
        tiles::Name {
            project,
            number: format!("{number} {worker}").trim().to_owned(),
            title: title.unwrap_or_else(|| {
                ["terminal agent", "new chat"][usize::from(chat.is_some())].into()
            }),
        }
    }

    /// Whether `chat` is one that `o` opened.
    pub fn is_board_chat(&self, chat: Option<PaneId>) -> bool {
        self.board_chats.values().any(|id| Some(*id) == chat)
    }

    /// The project the chat of `pane` works in: the folder name of its task's
    /// repository, or of its own folder.
    pub fn agent_project(&self, pane: PaneId) -> String {
        let repo = self.task_key_of(pane).map(|key| key.repo.clone());
        let folder = repo.or_else(|| self.chat_origin(pane));
        let name = folder.as_deref().and_then(Path::file_name);
        sanitize::clean(&name.unwrap_or_default().to_string_lossy())
    }

    /// The agent of a saved launch: a chat goes beside the board, with the keys
    /// left where they are, and a terminal agent is shown in its tab. While a
    /// chat has the keys, or the board a question or a field, nothing moves.
    pub(super) fn show_landed(&mut self, pane: PaneId) {
        let free = |b: &Board| matches!(b.mode, Mode::Nav);
        if self.chat_has_keys() || !self.tasks.as_ref().is_some_and(free) {
            return self.say_landed(pane);
        }
        let chat = self.panes.get(&pane).and_then(PaneState::chat_state);
        let Some(board) = self.tasks.as_mut().filter(|_| chat.is_some()) else {
            // The rest of a hold on the board does not answer what it asks.
            self.held_exit = self.hold.code();
            return self.show_pane(pane);
        };
        board.beside = Some(pane);
        self.count_list_rows();
        self.bring(pane);
        if let (None, Some(id)) = (self.drawn_chat(), self.task_of(pane)) {
            self.say_too(format!(
                "tasks: #{}'s agent is open; Enter goes to it",
                id.0
            ));
        }
    }

    /// The tab of the agent of a saved launch.
    fn say_landed(&mut self, pane: PaneId) {
        if let (Some(id), Some(tab)) = (self.task_of(pane), self.tab_index(pane)) {
            let line = format!("tasks: #{}'s agent is open in tab {}", id.0, tab + 1);
            self.say_too(line);
        }
    }

    /// Pane `target` needs the user for `chat`. Beside the board that pane is
    /// hidden: the notice says the way to it.
    pub(crate) fn say_needs_you(&mut self, chat: PaneId, target: PaneId) {
        let number = self.pane_number(target);
        let Some(split) = self.board_split().filter(|s| s.chat == chat) else {
            if let (true, Some(tab)) = (self.tasks.is_some(), self.tab_index(target)) {
                let who = self.agent_name(AgentKey::Chat(chat)).short();
                self.say_too(format!(
                    "tasks: pane {number} needs you for {who}; it is in tab {}",
                    tab + 1
                ));
            }
            return;
        };
        let way = match self.g_goes_to(chat) {
            true if split.has_keys => "Ctrl+Space h, then g goes to its tab".to_owned(),
            true => "g goes to its tab".to_owned(),
            false => format!("it is in tab {}", self.active + 1),
        };
        self.say_too(format!("tasks: pane {number} needs you; {way}"));
    }

    /// Whether `chat` is of the selected task, so `g` goes to its tab.
    fn g_goes_to(&self, chat: PaneId) -> bool {
        let selected = self.tasks.as_ref().and_then(Board::selected_id);
        let links = selected.and_then(|id| self.links_of(id));
        links.is_some_and(|links| links.iter().any(|l| l.pane() == chat))
    }

    /// `y` did nothing: why the command of `chat` cannot run in `shell`, which
    /// is out of sight. The way there comes first: a narrow status line cuts
    /// the end, and the prompt shows the reason.
    pub(crate) fn say_held(&mut self, chat: PaneId, shell: PaneId, why: &'static str) {
        let way = ["go to", "Ctrl+Space h, g:"][usize::from(self.g_goes_to(chat))];
        let tab = self.tab_index(shell).map_or(0, |tab| tab + 1);
        let pane = self.pane_number(shell);
        let line = format!("{way} pane {pane}, tab {tab}; n cancels; not run: {why}");
        if let Some(board) = self.tasks.as_mut() {
            board.held_said = Some((chat, why, line.clone()));
        }
        self.notice = Some(line);
        self.dirty = true;
    }

    /// The end of every update: a command that could not run and now can is
    /// another question, so `y` waits again (the keys that end it do not), and
    /// what `y` said of a reason goes with that reason.
    fn settle_held(&mut self) {
        let held = self.held_runs();
        let (asked, now): (Vec<_>, _) = (self.asked_runs().collect(), self.now());
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        let was = std::mem::replace(&mut board.held_runs, held.clone());
        let stays = |(chat, why, _): &_| held.iter().any(|h| (h.0, h.2) == (*chat, *why));
        let over = board.held_said.take_if(|said| !stays(said));
        if over.is_some_and(|(.., line)| self.notice.take_if(|said| *said == line).is_some()) {
            self.dirty = true;
        }
        board.y_waits.retain(|(.., until)| *until > now);
        for (chat, ask, _) in was {
            if asked.contains(&(chat, ask)) && held.iter().all(|now| now.0 != chat) {
                board.y_waits.push((chat, ask, now + ASK_ARM_DELAY));
                self.dirty = true;
            }
        }
    }

    /// Whether the command of `chat` could not run until a moment ago.
    pub(crate) fn y_waits(&self, chat: PaneId) -> bool {
        let state = self.panes.get(&chat).and_then(PaneState::chat_state);
        let ask = state
            .and_then(|chat| chat.approvals().pending())
            .map(|ask| ask.id());
        let mut waits = self.tasks.iter().flat_map(|board| &board.y_waits);
        waits.any(|(id, asked, until)| (*id, Some(*asked)) == (chat, ask) && *until > self.now())
    }

    /// The board chat takes no text until its folder is checked: it says so.
    pub(crate) fn say_opening(&mut self, id: PaneId) {
        if self.chat_has_keys() && self.tab().focus == id {
            self.notice = Some(STILL_OPENING.to_owned());
        }
    }

    pub(super) fn tab_index(&self, pane: PaneId) -> Option<usize> {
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
    /// the chat beside it, never to a pane under them. `before` is how the two
    /// were, `by_key` whether the user pressed a key.
    pub(crate) fn settle_board_chat(&mut self, before: Option<Split>, by_key: bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        let gone = |id: &mut PaneId| !self.panes.contains_key(id);
        let left = (self.tasks.as_mut()).and_then(|b| b.beside.take_if(gone));
        if left.is_some() {
            self.say_too(CHAT_CLOSED.to_owned());
        }
        if let Some(chat) = self.beside().filter(|id| *id != self.tab().focus) {
            // Only a key typed in the chat leaves it: a launch that ends late
            // does not, and neither does one made on the board.
            if by_key && before.is_some_and(|was| was.has_keys) {
                self.close_board();
                self.say_too(BOARD_CLOSED.to_owned());
            } else {
                self.bring(chat);
            }
        }
        // A view open over the panel keeps the keys until it closes; a mode of
        // the pane that was there does not outlive it.
        let adrift = self.chat_has_keys() && self.board_split().is_none();
        let of_pane = !matches!(
            self.input,
            InputMode::Menu | InputMode::Links | InputMode::Agents | InputMode::Confirm(_)
        );
        if adrift && (self.input == InputMode::Terminal || before.is_some() && of_pane) {
            effects = self.board_takes_keys();
        }
        self.count_list_rows();
        self.settle_sending();
        // With the list in sight the chat has few rows: its context takes one,
        // but for COPY, which gives the text it shows.
        let copies = matches!(self.input, InputMode::ChatCopy(_));
        let split = (self.board_split()).filter(|s| s.at.parts.column.height > 0 && !copies);
        let folded = split.and_then(|s| s.at.chat.map(|_| s.chat));
        for (id, pane) in &mut self.panes {
            if let Some(chat) = pane.chat_mut() {
                chat.fold_context(folded == Some(*id));
                chat.drop_sent_context();
            }
        }
        // A new tab lays the chat out as if it were hidden.
        let stale =
            (self.drawn_chat()).is_some_and(|(id, rect)| self.panes[&id].size != body_size(rect));
        if stale || self.board_split() != before {
            effects.extend(self.relayout());
            self.dirty = true;
        }
        self.settle_held();
        self.settle_attention();
        self.settle_card();
        self.settle_tiles();
        effects
    }

    /// What the board chat says until it has tools for the tasks.
    pub(crate) fn board_chat_line(&self, id: PaneId) -> Option<String> {
        self.is_board_chat(Some(id)).then_some(())?;
        let way = match self.board_split().is_some_and(|s| s.chat == id) {
            true => "h goes to",
            false => "B opens",
        };
        let reads = self.ai.tools_enabled()
            && !self.orchestrating(id)
            && self.offers_tools(id)
            && self.offered_families(id).contains(Family::Board);
        let said = [NO_TOOLS_YET, READS_ONLY][usize::from(reads)];
        Some(format!("{said} Ctrl+Space {way} the board"))
    }
}
