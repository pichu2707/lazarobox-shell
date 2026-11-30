//! Where run auto-apply of a chat pane ends (openspec `chat-write-grant`).
//! Its own hook, apart from the `/write` and `/exec` grants: `end_grants`
//! is keyed by toggle and never touches it.

use std::sync::Arc;

use super::*;
use crate::core::ai::{
    chat::{
        approval::ANOTHER_PENDING,
        auto_apply::AutoApply,
        engine::{CallId, Decision},
        review::BatchReview,
    },
    config::ApprovalMode,
};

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

    /// Turn `turn` of chat `id` ended: a batch applied under auto-apply
    /// with no result yet ends auto-apply (fail closed).
    pub(super) fn auto_apply_turn_ended(&mut self, id: PaneId, turn: u64) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.auto_apply_turn_ended(turn);
            self.dirty = true;
        }
    }

    /// A batch `call` of turn `turn` asks chat `id`, tools on. Under
    /// auto-apply a batch it covers is answered with the auto-apply answer
    /// (no review), and one that comes while another approval waits is
    /// denied, never queued. `None`: the review opens as without it, and
    /// auto-apply stays held.
    pub(super) fn auto_apply_batch(
        &mut self,
        id: PaneId,
        turn: u64,
        call: CallId,
        review: &Arc<BatchReview>,
    ) -> Option<Vec<Effect>> {
        let chat = self.panes.get_mut(&id)?.chat_mut()?;
        if chat.auto_apply() != AutoApply::On || chat.approval_mode() != ApprovalMode::Run {
            return None;
        }
        let doc = review.doc();
        let covered = review.worker().is_none()
            && doc.reviewable()
            && !doc.has_build_row()
            && !doc.has_env_template_row()
            && !doc.has_coarse_row()
            && chat.block_why().is_none()
            && chat.drive_grant().is_none();
        // One batch at a time: a batch still waiting for its result keeps
        // the next one in the review, so no result is lost.
        if !covered || chat.auto_applied().is_some() {
            return None;
        }
        if chat.approvals().pending().is_some() {
            return Some(Self::deny(id, turn, call, ANOTHER_PENDING));
        }
        chat.note_auto_applied(turn, call, Arc::clone(review));
        self.dirty = true;
        Some(vec![Effect::ToolDecision {
            pane: id,
            worker: None,
            turn,
            call,
            decision: Decision::Preapproved,
        }])
    }
}
