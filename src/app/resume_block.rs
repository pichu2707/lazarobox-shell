//! Lifting the run block of a conversation that read GitHub text: the confirm
//! the switch to `run` opens, and its keys (pane-execution, Resuming a blocked
//! conversation). Only the user's `y` here lifts it.

use super::*;
use crate::core::ai::chat::{
    Phase,
    approval::{ApprovalAsk, Origin, RESUME_DECLINED_LINE, RESUME_LATER, Reply},
};

impl App {
    /// Chat `id` was just switched: in a conversation whose block can be
    /// lifted, asks whether to. An open prompt stays as it is, and a reply in
    /// flight opens nothing, so no call of it is refused for this question.
    pub(super) fn offer_resume(&mut self, id: PaneId) {
        let armed = (self.clock)() + ApprovalAsk::ResumeRun.arm_delay();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        if !chat.can_lift() {
            return;
        }
        let idle = chat.phase() == Phase::Idle && chat.approvals().pending().is_none();
        if idle
            && (chat.approvals_mut())
                .request(ApprovalAsk::ResumeRun, Origin::Block)
                .is_ok()
        {
            chat.set_armed_at(Some(armed));
        } else {
            self.notice = Some(RESUME_LATER.to_owned());
        }
    }

    /// Whether the approval waiting in chat `id` is the resume confirm.
    pub(super) fn resume_confirm_pending(&self, id: PaneId) -> bool {
        (self.panes.get(&id).and_then(PaneState::chat_state))
            .and_then(|chat| chat.approvals().pending())
            .is_some_and(|approval| matches!(approval.ask(), ApprovalAsk::ResumeRun))
    }

    /// Takes the confirm of chat `id` back, if it is open.
    pub(super) fn withdraw_resume_confirm(&mut self, id: PaneId) {
        if self.resume_confirm_pending(id) {
            self.close_approval(id, Reply::Decline);
        }
    }

    /// A key while the confirm waits. Same rules as the `/github` dialog: only
    /// an unmodified lowercase `y` lifts, only `n` and Esc decline, once the
    /// confirm is armed; Ctrl+C declines and cancels the stream; every other
    /// key, a held one included, is swallowed with a notice.
    pub(super) fn on_resume_key(&mut self, id: PaneId, key: KeyEvent, repeat: bool) -> Vec<Effect> {
        let plain = key.modifiers == KeyModifiers::NONE && !repeat;
        let lifts = plain && key.code == KeyCode::Char('y');
        let declines = plain && matches!(key.code, KeyCode::Char('n') | KeyCode::Esc);
        let cancels =
            !repeat && key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL;
        if !lifts && !declines && !cancels {
            self.ignored_key(&key, run::ANSWER_FIRST);
            return Vec::new();
        }
        if !cancels && !self.approval_armed_at(id) {
            self.ignored_key(&key, run::JUST_OPENED);
            return Vec::new();
        }
        if lifts && !self.prompt_fits(id) {
            self.notice = Some(run::PROMPT_TOO_SMALL.to_owned());
            return Vec::new();
        }
        let tools = self.ai.tools_enabled();
        self.close_approval(id, Reply::Decline);
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            if lifts && tools {
                chat.lift_block();
            } else {
                chat.push_system_line(RESUME_DECLINED_LINE.to_owned());
            }
        }
        self.dirty = true;
        if cancels {
            return self.chat_cancel_key(id);
        }
        Vec::new()
    }
}
