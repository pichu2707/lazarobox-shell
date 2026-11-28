//! Where run auto-apply of a chat pane ends in the app (chat-write-grant D2).
//! One hook, [`App::end_auto_apply`], and it is never called from
//! `end_grants`: that function is keyed by a `/write` or `/exec` toggle and
//! returns early when none is held, so it would never reach this flag, and
//! ending a grant must not end auto-apply by accident.

use super::*;

impl App {
    /// Chat `id` ends auto-apply, with its own line when it held it.
    pub(super) fn end_auto_apply(&mut self, id: PaneId, why: &str) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.end_auto_apply(why);
            self.dirty = true;
        }
    }

    /// Auto-apply ends in every chat (tools off, or the saved Write toggle).
    pub(super) fn end_all_auto_apply(&mut self, why: &str) {
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        ids.into_iter().for_each(|id| self.end_auto_apply(id, why));
    }
}
