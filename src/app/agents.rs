//! The agent overview (agent-overview S1): one read-only panel with the chats
//! and workers of every tab. `Ctrl+Space A` and `/agents` open it, the keys
//! select a row and jump to it, and no key does nothing without saying so.
//! The rows are rebuilt on every read, so a closed pane leaves no stale row.

use super::{run_view::VIEW_OPEN, *};
use crate::core::ai::agents::{self, AgentRow, AgentState};

/// Said by a key of the panel while there is nothing to pick.
const EMPTY: &str = "No agents to pick. Esc closes the panel";
/// Said at either end of the list.
const EDGE: &str = "That is the end of the list";
/// Said by a key the panel does not use.
const UNBOUND: &str = "That key does nothing here. Up/Down select, Enter goes there, Esc closes";
/// Said by the prefix key.
const CLOSE_HINT: &str = "Esc closes the agents panel";
/// Said when the agent of the row is no longer there.
const GONE: &str = "That agent is gone";
/// Said by `y` and `n`: answering from the panel is not here yet.
const ANSWER_IN_CHAT: &str = "Answer it in its chat: Enter goes there";
/// The system line of `/agents` followed by text.
const NO_ARGUMENTS: &str = "/agents takes no arguments";

/// The open panel: the agent selected, and where it was, so a row that
/// leaves moves the selection to a neighbour.
pub(super) struct AgentPanel {
    selected: Option<AgentKey>,
    at: usize,
}

impl AgentPanel {
    /// The selected row among `rows`; `None` with no rows.
    fn index(&self, rows: &[AgentRow]) -> Option<usize> {
        let last = rows.len().checked_sub(1)?;
        Some(self.find(rows).unwrap_or(self.at.min(last)))
    }

    fn find(&self, rows: &[AgentRow]) -> Option<usize> {
        let key = self.selected?;
        rows.iter().position(|row| row.snap.key == key)
    }

    /// Remembers where the selected row is, so that if it leaves, the
    /// selection falls back to where it was last seen.
    fn sync(&mut self, rows: &[AgentRow]) {
        self.at = self.find(rows).unwrap_or(self.at);
    }

    fn select(&mut self, rows: &[AgentRow], at: usize) {
        self.selected = Some(rows[at].snap.key);
        self.at = at;
    }
}

impl App {
    /// Every agent of every tab, as its chat reports it, with no clock.
    fn agent_rows_raw(&self) -> Vec<AgentRow> {
        let mut rows = Vec::new();
        for (tab, shown) in self.tabs.iter().enumerate() {
            for pane in shown.tree.leaves() {
                let Some(state) = self.panes.get(&pane) else {
                    continue;
                };
                let Some(chat) = state.chat_state() else {
                    continue;
                };
                let folder = (state.effective_cwd()).map(|p| p.to_string_lossy().into_owned());
                rows.extend(chat.agent_snapshot(pane).into_iter().map(|snap| AgentRow {
                    snap,
                    tab,
                    folder: folder.clone(),
                    since: None,
                }));
            }
        }
        rows
    }

    /// The rows of the overview, in order, since when each is in its state.
    pub fn agent_rows(&self) -> Vec<AgentRow> {
        let mut rows = self.agent_rows_raw();
        for row in &mut rows {
            row.since = self.agent_clock.since(row.snap.key);
        }
        agents::order(&mut rows);
        rows
    }

    /// The state of every agent and nothing else: the lean read of the clock.
    pub(super) fn agent_states(&self) -> Vec<(AgentKey, AgentState)> {
        let mut states = Vec::new();
        for (&pane, state) in &self.panes {
            if let Some(chat) = state.chat_state() {
                chat.agent_states(pane, &mut states);
            }
        }
        states
    }

    /// Stamps the state of every agent: called at the end of an update. The
    /// open panel also notes where its selected row is now.
    pub(super) fn observe_agents(&mut self) {
        let states = self.agent_states();
        let now = self.now();
        self.agent_clock.observe(&states, now);
        if self.agents.is_some() {
            let rows = self.agent_rows();
            if let Some(panel) = self.agents.as_mut() {
                panel.sync(&rows);
            }
        }
    }

    /// The rows and the selected one while the panel is open, for the renderer.
    pub fn agents_view(&self) -> Option<(Vec<AgentRow>, Option<usize>)> {
        let panel = self
            .agents
            .as_ref()
            .filter(|_| self.input == InputMode::Agents)?;
        let rows = self.agent_rows();
        let at = panel.index(&rows);
        Some((rows, at))
    }

    /// The selected row of the open panel.
    #[cfg(test)]
    pub(super) fn agents_selected(&self) -> Option<usize> {
        self.agents_view()?.1
    }

    /// Opens the panel with the first row selected.
    pub(super) fn open_agents(&mut self) -> Vec<Effect> {
        let first = self.agent_rows().first().map(|row| row.snap.key);
        self.agents = Some(AgentPanel {
            selected: first,
            at: 0,
        });
        self.input = InputMode::Agents;
        self.dirty = true;
        Vec::new()
    }

    /// `/agents`: clears the composer and opens the panel.
    pub(super) fn agents_submit(&mut self, id: PaneId) -> Vec<Effect> {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().clear();
        }
        self.open_agents()
    }

    /// `/agents` followed by text: a line in the chat, the composer is kept.
    pub(super) fn agents_refused(&mut self, id: PaneId) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.push_system_line(NO_ARGUMENTS.to_owned());
            self.dirty = true;
        }
    }

    fn close_agents(&mut self) {
        self.agents = None;
        self.input = InputMode::Terminal;
    }

    /// A key while the panel is open. `held` is a key kept down: it moves
    /// the selection, and it never jumps or closes a second time.
    pub(super) fn on_agents_key(&mut self, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if self.agents.is_none() {
            self.input = InputMode::Terminal;
            return Vec::new();
        }
        let rows = self.agent_rows();
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        if prefix::is_prefix(key) {
            self.notice = Some(CLOSE_HINT.to_owned());
        } else if ctrl_c || plain && key.code == KeyCode::Esc {
            // A held Esc or Enter is ignored by design: it never acts twice.
            if !held {
                self.close_agents();
            }
        } else if !plain {
            self.notice = Some(UNBOUND.to_owned());
        } else {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.agents_step(&rows, false),
                KeyCode::Down | KeyCode::Char('j') => self.agents_step(&rows, true),
                _ if rows.is_empty() => self.notice = Some(EMPTY.to_owned()),
                KeyCode::Enter if held => {}
                KeyCode::Enter => return self.agents_jump(&rows),
                KeyCode::Char('y' | 'n') => self.notice = Some(ANSWER_IN_CHAT.to_owned()),
                _ => self.notice = Some(UNBOUND.to_owned()),
            }
        }
        Vec::new()
    }

    fn agents_step(&mut self, rows: &[AgentRow], down: bool) {
        let Some(panel) = self.agents.as_mut() else {
            return;
        };
        let Some(at) = panel.index(rows) else {
            self.notice = Some(EMPTY.to_owned());
            return;
        };
        let next = if down {
            (at + 1).min(rows.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        panel.select(rows, next);
        if next == at {
            self.notice = Some(EDGE.to_owned());
        }
    }

    /// Enter: goes to the selected agent and closes the panel. A worker also
    /// opens its transcript. A target that is gone is said and the panel stays.
    fn agents_jump(&mut self, rows: &[AgentRow]) -> Vec<Effect> {
        let Some(panel) = self.agents.as_mut() else {
            return Vec::new();
        };
        let Some(at) = panel.index(rows) else {
            return Vec::new();
        };
        let key = match panel.selected {
            Some(key) if rows.iter().all(|row| row.snap.key != key) => {
                panel.select(rows, at);
                self.notice = Some(GONE.to_owned());
                return Vec::new();
            }
            Some(key) => key,
            None => rows[at].snap.key,
        };
        let pane = key.pane();
        let Some(tab) = (self.tabs.iter()).position(|tab| tab.tree.leaves().contains(&pane)) else {
            self.notice = Some(GONE.to_owned());
            return Vec::new();
        };
        if let AgentKey::Worker(_, worker) = key
            && let Some(said) = self.open_worker_transcript(pane, worker.worker)
        {
            self.notice = Some(said.to_owned());
            return Vec::new();
        }
        self.close_agents();
        self.activate(tab);
        if self.tabs[tab].focus != pane {
            self.tabs[tab].zoom = false;
        }
        self.set_focus_in(tab, pane);
        self.relayout()
    }

    /// Opens the transcript of `worker` and selects it; says why when it
    /// cannot, and then changes nothing.
    fn open_worker_transcript(
        &mut self,
        pane: PaneId,
        worker: crate::core::ai::orchestra::WorkerId,
    ) -> Option<&'static str> {
        let chat = self.panes.get_mut(&pane).and_then(PaneState::chat_mut)?;
        if !chat.conversation_shown() {
            return Some(VIEW_OPEN);
        }
        if !chat.open_run_view(worker) {
            return Some(GONE);
        }
        chat.select_worker(Some(worker));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pane: u32) -> AgentRow {
        AgentRow {
            snap: crate::core::ai::agents::AgentSnap {
                key: AgentKey::Chat(PaneId::for_test(pane)),
                state: crate::core::ai::agents::AgentState::Idle,
                engine: String::new(),
                model: None,
                ended_after: None,
            },
            tab: 0,
            folder: None,
            since: None,
        }
    }

    #[test]
    fn the_fallback_uses_the_last_seen_position() {
        let rows: Vec<_> = (1..=4).map(row).collect();
        let mut panel = AgentPanel {
            selected: Some(rows[3].snap.key),
            at: 3,
        };
        let moved = [
            rows[3].clone(),
            rows[0].clone(),
            rows[1].clone(),
            rows[2].clone(),
        ];
        panel.sync(&moved);
        let left = &moved[1..];
        assert_eq!(panel.index(left), Some(0));
    }
}
