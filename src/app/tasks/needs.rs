//! Which agents need the user: the turns that ended and were not seen, the
//! notice of one, and the key that goes from one agent to the next.

use super::*;
use crate::core::ai::{
    agents::{AgentKey, AgentState},
    chat::{Entry, engine::Role},
};
use crate::core::tasks::launch::End;

const NOBODY: &str = "tasks: no agent waits or has finished";
const NOBODY_ELSE: &str = "tasks: no other agent waits or has finished";
pub(in crate::app) const NO_BOARD: &str =
    "Ctrl+Space p goes to the next agent that needs you; open the board first (Ctrl+Space B)";

/// Half a cycle of what blinks.
const HALF: u128 = 500;
/// How long an agent that finished or failed blinks.
const MOMENT: Duration = Duration::from_secs(3);

/// Who the user has looked at, in memory only.
#[derive(Default)]
pub(in crate::app) struct Attention {
    /// The chats whose last turn ended, and when, until the keys are in them.
    ended: HashMap<PaneId, Instant>,
    /// When the keys were last in each chat.
    looked: HashMap<PaneId, Instant>,
    /// When the cycle began, until a tick finds nobody to blink for, and
    /// whether this half of it is lit.
    cycle: Option<Instant>,
    lit: bool,
}

impl App {
    /// What an idle chat is: one that finished and was not seen, or an agent
    /// of a task whose text still waits in its input line.
    pub(super) fn idle_chip(&self, pane: PaneId) -> Chip {
        if self.attention.ended.contains_key(&pane) {
            return Chip::Finished;
        }
        let chat = self.panes.get(&pane).and_then(PaneState::chat_state);
        let sent = |e: &Entry| matches!(e, Entry::Message(m) if m.role == Role::User);
        let waits = chat
            .is_some_and(|chat| !chat.composer().is_empty() && !chat.entries().iter().any(sent));
        [Chip::Idle, Chip::NotStarted][usize::from(waits && self.task_key_of(pane).is_some())]
    }

    /// Whether the turn of this chat ended and the user has not opened it.
    pub(super) fn unseen(&self, key: AgentKey) -> bool {
        matches!(key, AgentKey::Chat(id) if self.attention.ended.contains_key(&id))
    }

    /// A turn of chat `id` ended by itself: it is the user's turn, unless the
    /// user is in that chat, or it goes on with a message or a worker.
    pub(in crate::app) fn turn_ended(&mut self, id: PaneId) {
        let Some(chat) = self.panes.get(&id).and_then(PaneState::chat_state) else {
            return;
        };
        let failed = chat.turn_failure().is_some();
        let in_hand = self.input != InputMode::Tasks && self.tab().focus == id;
        let goes_on = |(key, state): &(AgentKey, AgentState)| {
            key.pane() == id && matches!(state, AgentState::Working | AgentState::Waiting)
        };
        if in_hand || self.agent_states().iter().any(goes_on) {
            return;
        }
        self.attention.ended.insert(id, (self.clock)());
        self.say_turn_ended(id, failed);
    }

    /// Names the agent on the open board, after what the notice says already.
    /// The ones that end before the next key share one line.
    fn say_turn_ended(&mut self, id: PaneId, failed: bool) {
        let who = self.whose(id);
        let shown = self.notice.clone().unwrap_or_default();
        let Some(board) = self.tasks.as_mut() else {
            return;
        };
        let (old, mut names) = (board.turns_said.take())
            .filter(|(line, _)| shown.contains(line.as_str()))
            .unwrap_or_default();
        let how = ["finished", "failed"][usize::from(failed)];
        let mut line = format!("{who} {how}; your turn");
        if !names.contains(&who) {
            names.push(who);
        }
        if names.len() > 1 {
            let short = names.iter().map(|n| n.trim_end_matches("'s agent"));
            let short: Vec<&str> = short.collect();
            line = format!("{} ended their turn; your turn", short.join(", "));
        }
        board.turns_said = Some((line.clone(), names));
        match old.is_empty() {
            true => self.say_too(format!("tasks: {line}")),
            false => self.notice = Some(shown.replace(&old, &line)),
        }
    }

    /// The end of every update: the chat with the keys is seen.
    pub(super) fn settle_attention(&mut self) {
        let here = (self.input != InputMode::Tasks).then(|| self.tab().focus);
        let (now, panes, seen) = ((self.clock)(), &self.panes, &mut self.attention);
        seen.looked.extend(here.map(|id| (id, now)));
        seen.looked.retain(|id, _| panes.contains_key(id));
        let idle = |id: &PaneId| {
            let chat = panes.get(id).and_then(PaneState::chat_state);
            chat.is_some_and(|chat| chat.phase() == Phase::Idle)
        };
        (seen.ended).retain(|id, _| Some(*id) != here && idle(id));
    }

    /// The agents that blink where the board shows its list or its tiles: one
    /// that waits, until it is answered, and one that just finished or failed.
    fn blinking(&self) -> Vec<AgentKey> {
        if self.tasks.is_none() || !self.config.blink {
            return Vec::new();
        }
        let parts = self.board_parts(self.board_area());
        let empty = |r: &Rect| r.width.min(r.height) == 0;
        if empty(&parts.column) && empty(&parts.grid) {
            return Vec::new();
        }
        let now = self.now();
        let just = |at: Instant| now.saturating_duration_since(at) < MOMENT;
        let ended = |key: &AgentKey| self.attention.ended.contains_key(&key.pane());
        let chats = self.agent_states().into_iter().filter(|(key, state)| {
            let recent = self.agent_clock.since(*key).is_some_and(just);
            match state {
                AgentState::Waiting => true,
                AgentState::Failed => recent,
                AgentState::Idle => recent && ended(key),
                _ => false,
            }
        });
        let terms = self.task_links.values().flatten();
        let terms = terms.filter_map(|link| match link {
            Link::Term(term) => matches!(term.end, Some((End::Failed, at)) if just(at))
                .then_some(AgentKey::Chat(term.pane)),
            Link::Chat(_) => None,
        });
        chats.map(|(key, _)| key).chain(terms).collect()
    }

    /// Whether the clock of what blinks runs: also to put out the last one.
    pub(in crate::app) fn blinks(&self) -> bool {
        self.attention.cycle.is_some() || !self.blinking().is_empty()
    }

    /// The agents that are lit now.
    pub(super) fn lit(&self) -> Vec<AgentKey> {
        match self.attention.lit {
            true => self.blinking(),
            false => Vec::new(),
        }
    }

    /// Whether this step changes what is lit.
    pub(in crate::app) fn step_blink(&mut self) -> bool {
        let (now, any) = (self.now(), !self.blinking().is_empty());
        let from = self.attention.cycle.filter(|_| any).or(any.then_some(now));
        let half = |from| now.saturating_duration_since(from).as_millis() / HALF;
        let lit = from.is_some_and(|from| half(from).is_multiple_of(2));
        self.attention.cycle = from;
        std::mem::replace(&mut self.attention.lit, lit) != lit
    }

    /// `p`, also after the prefix: the next agent that needs the user, beside
    /// the board with the keys.
    pub(super) fn go_to_next(&mut self) {
        // The rest of its hold is not typed into the chat that arrives.
        self.held_exit = Some(KeyCode::Char('p'));
        let here = self.chat_has_keys().then(|| self.tab().focus);
        let (now, rows) = ((self.clock)(), self.agent_rows());
        let waits = rows.iter().filter(|r| r.snap.state == AgentState::Waiting);
        let waits = waits.map(|r| (r.snap.key.pane(), r.since.unwrap_or(now)));
        let ended = self.attention.ended.iter().map(|(id, at)| (*id, *at));
        let looked = |id| self.attention.looked.get(&id).copied();
        match tiles::next_in_need(waits, ended, looked, here) {
            Some(pane) => self.show_beside(pane),
            None => {
                let why = [NOBODY, NOBODY_ELSE][usize::from(here.is_some())];
                self.notice = Some(why.to_owned());
            }
        }
    }
}
