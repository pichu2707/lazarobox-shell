//! The idle digest in the app (chat-memory-local D7): after a turn that
//! ended well a side run may write the summary note of the conversation, with
//! the engine of the other side runs. The text goes through the same save
//! pipeline as every summary.

use super::*;

impl App {
    /// A turn of chat `id` ended well: asks for a digest run when one is due.
    /// Nothing happens with the local switch off.
    pub(super) fn start_digest(&mut self, id: PaneId) -> Vec<Effect> {
        if !self.ai.memory.local {
            return Vec::new();
        }
        let availability = self.side_availability();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        match chat.begin_digest(&availability) {
            Some((turn, request)) => vec![Effect::ChatCompact {
                pane: id,
                turn,
                request,
            }],
            None => Vec::new(),
        }
    }

    /// One event of a digest run of chat `id`. A kept text is saved as the
    /// summary note; a run that outgrows its cap stops its engine.
    pub(super) fn on_digest(&mut self, id: PaneId, event: StreamEvent) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let before = chat.generation();
        let follow = chat.apply_digest(event);
        self.dirty |= chat.generation() != before;
        if follow == Follow::CancelEngine {
            return vec![Effect::ChatCompactCancel(id)];
        }
        match chat.take_fresh_digest() {
            Some(text) => self.save_local_summary(id, &text, false),
            None => Vec::new(),
        }
    }
}
