//! What each agent of the board used: tokens and tools.

use super::*;
use crate::core::{
    ai::{
        chat::{tool_use::ToolUse, usage_view::Spent},
        orchestra::WorkerKey,
    },
    tasks::tools,
};

fn worker_of(key: AgentKey) -> Option<WorkerKey> {
    match key {
        AgentKey::Chat(_) => None,
        AgentKey::Worker(_, worker) => Some(worker),
    }
}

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

    /// What agent `key` called since its chat was opened, with the span of
    /// [`Self::agent_spent`]. `None` when nobody knows: no chat stands behind
    /// it, or `engine`, the one it asked last, is given no lazarobox tools and
    /// none was called before. A chat that asked nobody called nothing.
    pub(in crate::app) fn agent_tools(&self, key: AgentKey, engine: &str) -> Option<Vec<ToolUse>> {
        let chat = (self.panes.get(&key.pane())).and_then(PaneState::chat_state)?;
        let uses = chat.tool_uses(worker_of(key));
        let told = engine.is_empty() || self.tool_engines.contains(&engine);
        (told || !uses.is_empty()).then_some(uses)
    }

    /// The call agent `key` runs and for how long. It may have waited for the
    /// user first: its time starts no sooner than `since`, when the agent went
    /// on working.
    pub(in crate::app) fn agent_using(
        &self,
        key: AgentKey,
        since: Option<Instant>,
    ) -> Option<(String, Duration)> {
        let chat = (self.panes.get(&key.pane())).and_then(PaneState::chat_state)?;
        let (name, tool, at) = chat.in_use(worker_of(key))?;
        let from = since.map_or(at, |since| since.max(at));
        let time = self.now().saturating_duration_since(from);
        Some((tools::in_use(&name, tool.as_deref()), time))
    }
}
