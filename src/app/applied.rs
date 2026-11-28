//! `/applied` in the app (chat-write-grant D13): the user-only command and
//! its read-only view over the batches applied without review. Nothing here
//! creates a message, reaches the model or writes: a key that would approve
//! only gives a notice.

use super::*;
use crate::core::ai::chat::applied::{AppliedKey, NO_ARGUMENTS, NONE_APPLIED, READ_ONLY};

impl App {
    /// Whether chat `id` shows its `/applied` view.
    pub(super) fn applied_open(&self, id: PaneId) -> bool {
        (self.panes.get(&id).and_then(PaneState::chat_state))
            .is_some_and(|chat| chat.applied_view().is_some())
    }

    /// `/applied` followed by text: says so and keeps the composer text.
    pub(super) fn applied_refused(&mut self, id: PaneId) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.push_system_line(NO_ARGUMENTS.to_owned());
            self.dirty = true;
        }
    }

    /// `/applied`: clears the composer and opens the list, or says there is
    /// nothing to list.
    pub(super) fn applied_submit(&mut self, id: PaneId) -> Vec<Effect> {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().clear();
            if !chat.open_applied() {
                chat.push_system_line(NONE_APPLIED.to_owned());
            }
            self.dirty = true;
        }
        Vec::new()
    }

    /// A key while the view is shown. A held key never opens or goes back.
    pub(super) fn on_applied_key(
        &mut self,
        id: PaneId,
        key: &KeyEvent,
        repeat: bool,
    ) -> Vec<Effect> {
        let size = self.panes.get(&id).map_or((80, 24), |state| {
            (usize::from(state.size.cols), usize::from(state.size.rows))
        });
        let moves = matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
        ) || matches!(key.code, KeyCode::Char('j' | 'k'));
        if repeat && !moves {
            return Vec::new();
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        match chat.applied_key(key, size) {
            AppliedKey::Handled => {}
            AppliedKey::Close => chat.close_applied(),
            // A refusal replaces any notice: the key must never fail unseen.
            AppliedKey::ReadOnly => self.notice = Some(READ_ONLY.to_owned()),
        }
        self.dirty = true;
        Vec::new()
    }
}
