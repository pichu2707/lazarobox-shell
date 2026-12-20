//! What each agent of the board used.

use super::*;
use crate::core::ai::chat::usage_view::Spent;

impl App {
    /// What agent `key` used since it opened. Every figure of the board comes
    /// from here, so another source of them (for the agents whose engine tells
    /// lazarobox nothing, such as a terminal one) goes in this function.
    pub(in crate::app) fn agent_spent(&self, key: AgentKey) -> Spent {
        let chat = self.panes.get(&key.pane()).and_then(PaneState::chat_state);
        let spent = chat.map(|chat| match key {
            AgentKey::Chat(_) => chat.spent(),
            AgentKey::Worker(_, worker) => chat.worker_spent(worker),
        });
        spent.unwrap_or_default()
    }
}
