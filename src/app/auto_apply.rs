//! Where run auto-apply of a chat pane ends (openspec `chat-write-grant`).
//! Its own hook, apart from the `/write` and `/exec` grants: `end_grants`
//! is keyed by toggle and never touches it.

use super::*;
use crate::core::ai::chat::engine::CallId;

/// Why it ended when the user started another conversation in the pane.
pub(super) const WHY_NEW: &str = "a new conversation started";

impl App {
    /// Ends the auto-apply of chat `id`, saying `why` when it was held.
    pub(super) fn end_auto_apply(&mut self, id: PaneId, why: &str) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
            && chat.end_auto_apply(why)
        {
            self.dirty = true;
        }
    }

    /// Ends it in every chat (tools off, the saved Write toggle changed).
    pub(super) fn end_all_auto_apply(&mut self, why: &str) {
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for id in ids {
            self.end_auto_apply(id, why);
        }
    }

    /// A tool event of turn `turn` of chat `id`: the result of a batch
    /// applied under auto-apply reports it, and a turn that ends first ends
    /// auto-apply (fail closed).
    pub(super) fn track_auto_applied(
        &mut self,
        id: PaneId,
        turn: u64,
        finished: bool,
        over: Option<CallId>,
    ) {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        if let Some(call) = over {
            chat.auto_apply_reported(turn, call);
        }
        if finished {
            chat.auto_apply_turn_ended(turn);
            self.dirty = true;
        }
    }
}
