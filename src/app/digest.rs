//! The idle digest in the app (chat-memory-local D7): after a turn that
//! ended well a side run may write the summary note of the conversation, with
//! the engine of the other side runs. The text goes through the same save
//! pipeline as every summary.

use super::*;
use crate::core::ai::{chat::engine::Availability, guard, window::ollama_num_ctx};

impl App {
    /// A turn of chat `id` ended well: asks for a digest run when one is due,
    /// never on an adoptable llama-server (it starts on a user action only).
    /// Nothing happens with the local switch off, nor on an adoptable
    /// llama-server: it starts on a user action only.
    pub(super) fn start_digest(&mut self, id: PaneId) -> Vec<Effect> {
        if !self.ai.memory.local || self.loadout_refusal(id).is_some() {
            return Vec::new();
        }
        let ready = self.side_availability(id);
        let window = self.side_window(&ready);
        let busy = self.server_busy(id, &ready);
        let remote = matches!(&ready, Availability::Ready { engine, model }
            if guard::is_cloud(engine, model.as_deref(), self.engines.as_ref()));
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        chat.set_digest_window(window);
        chat.set_digest_remote(remote);
        chat.set_server_busy(busy);
        let Some((turn, request)) = chat.begin_digest(&ready) else {
            return Vec::new();
        };
        vec![Effect::ChatCompact {
            pane: id,
            turn,
            request,
        }]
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

    /// The window in tokens of the engine a digest goes to, as a send reads it.
    pub(super) fn side_window(&self, availability: &Availability) -> Option<usize> {
        let Availability::Ready { engine, model } = availability else {
            return None;
        };
        if engine == "ollama" {
            let max = model
                .as_deref()
                .and_then(|m| self.engines.as_ref()?.model_window(engine, m));
            return ollama_num_ctx(max, self.ai.ollama_options().num_ctx_cap);
        }
        self.engines.as_ref().and_then(|d| d.window(engine))
    }

    /// Whether a chat other than `id` is using the engine the digest goes to.
    fn server_busy(&self, id: PaneId, availability: &Availability) -> bool {
        let Availability::Ready { engine, .. } = availability else {
            return false;
        };
        self.panes
            .iter()
            .filter(|&(&other, _)| other != id)
            .filter_map(|(_, pane)| pane.chat_state())
            .any(|chat| chat.uses_engine(engine))
    }

    /// The chats among `ids` are closing: a digest in flight is dropped, with
    /// no save and no line, so nothing waits for a model on the way out.
    pub(super) fn stop_digests(&mut self, ids: &[PaneId]) -> Vec<Effect> {
        ids.iter()
            .filter(|id| {
                self.panes
                    .get_mut(id)
                    .and_then(PaneState::chat_mut)
                    .is_some_and(ChatState::stop_digest)
            })
            .map(|&id| Effect::ChatCompactCancel(id))
            .collect()
    }

    /// A turn of chat `id` goes to `engine`: the local digests of the other
    /// chats on it stop, so the turn does not queue behind a background run.
    pub(super) fn stop_digests_on(&mut self, id: PaneId, engine: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        for (&other, pane) in &mut self.panes {
            if other != id
                && pane
                    .chat_mut()
                    .is_some_and(|c| c.stop_local_digest_on(engine))
            {
                effects.push(Effect::ChatCompactCancel(other));
            }
        }
        effects
    }
}
