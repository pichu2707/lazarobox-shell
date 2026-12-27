//! Lifting the run block of a conversation that read GitHub text: the confirm
//! the switch to `run` opens, and its keys (pane-execution, Resuming a blocked
//! conversation). Only the user's `y` here lifts it.

use super::*;
use crate::core::ai::chat::{
    Phase,
    approval::{ApprovalAsk, Origin, RESUME_DECLINED_LINE, RESUME_LATER, Reply},
};

impl App {
    /// Chat `id` was just switched to `run`: in a conversation whose block can
    /// be lifted, asks whether to, or says when it can be asked.
    pub(super) fn offer_resume(&mut self, id: PaneId) {
        let liftable =
            (self.panes.get(&id).and_then(PaneState::chat_state)).is_some_and(ChatState::can_lift);
        if liftable && !self.open_resume_confirm(id) {
            self.notice = Some(RESUME_LATER.to_owned());
        }
    }

    /// Opens the confirm of chat `id` when its block can be lifted and the
    /// prompt would be seen now; whether it opened. A reply in flight, an open
    /// prompt or a view that draws over it opens nothing, so no call is refused
    /// for this question and it is never armed out of sight.
    pub(super) fn open_resume_confirm(&mut self, id: PaneId) -> bool {
        let hidden = self.chat_enter_taken(id)
            || self.memory_view_open(id)
            || self.tag_editor_open(id)
            || self.list_open(id)
            || self.cost_open(id)
            || self.applied_open(id);
        let armed = (self.clock)() + ApprovalAsk::ResumeRun.arm_delay();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return false;
        };
        let idle = chat.phase() == Phase::Idle && chat.approvals().pending().is_none();
        let opened = !hidden
            && idle
            && chat.can_lift()
            && (chat.approvals_mut())
                .request(ApprovalAsk::ResumeRun, Origin::Block)
                .is_ok();
        if opened {
            chat.set_armed_at(Some(armed));
            self.dirty = true;
        }
        opened
    }

    /// Whether what would start a turn of chat `id` by itself has to wait for
    /// the confirm. It is remembered, and goes when the confirm is gone.
    pub(super) fn hold_for_confirm(&mut self, id: PaneId) -> bool {
        let pending = self.resume_confirm_pending(id);
        if pending && !self.held_for_confirm.contains(&id) {
            self.held_for_confirm.push(id);
        }
        pending
    }

    /// Starts what the confirm held in the chats where it is gone, however it
    /// ended: the outputs of typed commands first, then a continuation of a
    /// run, then the parked sends.
    pub(super) fn release_confirm_holds(&mut self) -> Vec<Effect> {
        let (held, freed): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held_for_confirm)
            .into_iter()
            .partition(|id| self.resume_confirm_pending(*id));
        self.held_for_confirm = held;
        if freed.is_empty() {
            return Vec::new();
        }
        let mut effects = Vec::new();
        for id in freed {
            effects.extend(self.flush_resumes(id));
            let next = (self.panes.get_mut(&id).and_then(PaneState::chat_mut))
                .filter(|chat| chat.phase() == Phase::Idle)
                .and_then(ChatState::take_continue);
            if let Some(next) = next {
                effects.extend(self.start_continuation(id, next));
            }
        }
        effects.extend(self.run_waiting_sends());
        effects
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
