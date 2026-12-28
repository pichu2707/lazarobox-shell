//! The app's side of a model's tool calls that need the user: a call arrives
//! as a `ToolCall` event with an ask, the approval overlay of the chat shows
//! it, and the user's answer leaves as `Effect::ToolDecision` under the call's
//! pane, turn and id.
//!
//! `on_tool_ask` is the single place an ask enters the app. It always opens
//! the overlay, unless `approval::answers_itself` lets a read or a search go
//! (`run`: in the chat's root), or `approval::route` says the command can be
//! typed at once (`auto`, D18) or run after a check (`run`, D21). A user tool
//! and the other commands always wait for `y`.

use super::auto_run::local_tier;
use super::*;
use crate::core::ai::chat::{
    approval::MAX_SHELL_PER_TURN,
    approval::{
        Approval, ApprovalAsk, AutoCtx, DRIVE_GRANT_DENIED, EXEC_GRANT_DENIED, GITHUB_GRANT_DENIED,
        Origin, QUEUE_FULL, RESUME_DENIED, RESUME_LATER, Route, TOOL_GRANT_DENIED, answers_itself,
        blocked_read_reason, counts_toward_pause, reason_line, route,
    },
    engine::{CallId, Decision, ToolStatus, Tools, tools_for},
    review::RUN_ENDED,
};
use crate::core::ai::{
    config::{ApprovalMode, ToolToggle},
    orchestra::RunId,
    sanitize::clean,
    tools::{
        exec::Fallback,
        registry::{Family, FamilySet},
        stage::StageKey,
    },
};

/// Why a call is denied without the user being asked, or when a refusal has no
/// other reason to give. Short, and it goes back to the model.
pub const DECLINED: &str = "the user declined";
pub const CANCELLED: &str = "cancelled";
pub(super) const TOOLS_OFF: &str = "tools are off";
pub(super) const WORKER_OVER: &str = "the worker already ended";
const APPROVAL_CHAT_ONLY: &str = "The approval mode is for chat panes; open one with Ctrl+Space c";
const QUEUE_FULL_NOTICE: &str = "Too many worker approvals are waiting; the last one was denied";
/// The system line of a switch to `ask`.
const APPROVAL_ASK_LINE: &str =
    "approval: ask (every command asks for y; y runs it and the chat reads the output)";
/// The system line of a switch to `run`.
const APPROVAL_RUN_LINE: &str = "approval: run (read-only commands run at once; every other command asks for y; y runs it and the chat reads the output)";
const APPROVAL_TOOLS_OFF: &str = "Tools are off: there is no approval mode to change";
pub(super) const TURN_OVER: &str = "the turn is over";
const NO_SHELL: &str = "there is no shell pane in this tab";
const CHAT_GONE: &str = "the chat is gone";
/// Why a draft is refused while a Feedback form holds the user's own text.
const FORM_OPEN: &str = "a feedback form is already open";
/// The chat line of a draft the user did not accept.
pub(super) const NO_DRAFT: &str = "no draft issue was opened";

/// The chat line that suggests `/feedback` when the turn's draft tool is not
/// offered: after a failed turn or a tool `Error`, once per turn (D6).
pub(super) const FEEDBACK_HINT: &str =
    "If this looks like a lazarobox problem, type /feedback to report it";

/// The prompt line of a call that carries restored personal data.
pub(super) const RESTORED_LINE: &str = "contains restored personal data";

/// What a tool event says about a call that may wait for the user.
pub(super) enum ToolEvent {
    /// The call is announced and needs the user.
    Ask(CallId, ApprovalAsk, Vec<String>),
    /// The call ended: whatever waited for it is stale.
    Over(CallId, ToolStatus, String),
}

impl ToolEvent {
    pub(super) fn of(event: &StreamEvent) -> Option<Self> {
        match event {
            StreamEvent::ToolCall {
                id,
                approval: Some(ask),
                restored,
                ..
            } => Some(Self::Ask(*id, (**ask).clone(), restored.clone())),
            StreamEvent::ToolResult {
                id,
                status,
                summary,
                ..
            } => Some(Self::Over(*id, *status, summary.clone())),
            _ => None,
        }
    }
}

/// The line after a turn ended with a note question open.
pub(super) const NOTE_QUESTION_CLOSED: &str =
    "memory: question about a note closed with the turn; nothing changed";

impl App {
    /// The answer to the call an approval waits for, if it waits for one.
    pub(super) fn answer(pane: PaneId, approval: &Approval, decision: Decision) -> Option<Effect> {
        let (turn, call) = approval.call()?;
        // The board the user was asked about is the board that goes.
        if let (
            ApprovalAsk::Board {
                read: Some((_, board)),
                ..
            },
            Decision::Sent,
        ) = (approval.ask(), decision)
        {
            let board = board.clone();
            return Some(Effect::ToolBoard {
                pane,
                turn,
                call,
                board,
            });
        }
        Some(Effect::ToolDecision {
            pane,
            worker: approval.ask().worker(),
            turn,
            call,
            decision,
        })
    }

    pub(super) fn deny(pane: PaneId, turn: u64, call: CallId, reason: &'static str) -> Vec<Effect> {
        Self::deny_for(pane, None, turn, call, reason)
    }

    /// [`App::deny`] for a call of `worker`'s session.
    pub(super) fn deny_for(
        pane: PaneId,
        worker: Option<WorkerKey>,
        turn: u64,
        call: CallId,
        reason: &'static str,
    ) -> Vec<Effect> {
        vec![Effect::ToolDecision {
            pane,
            worker,
            turn,
            call,
            decision: Decision::Denied(reason),
        }]
    }

    /// What a tool event of turn `turn` does to the approvals of chat `id`.
    /// `live` is whether the turn is the one in flight; `finished` whether this
    /// event ended it.
    pub(super) fn on_tool_event(
        &mut self,
        id: PaneId,
        turn: u64,
        (live, finished): (bool, bool),
        event: Option<ToolEvent>,
    ) -> Vec<Effect> {
        // The turn is over: the runtime denies what still waits, so the prompt
        // has nothing left to answer.
        if finished {
            // A prompt the end of the turn takes away (a timeout, an engine
            // failure) said nothing to the user otherwise.
            if let Some(ask) = (self.panes.get(&id).and_then(PaneState::chat_state))
                .and_then(|chat| chat.approvals().pending())
                .filter(|approval| {
                    matches!(approval.ask(), ApprovalAsk::IssueDraft(_))
                        && approval.call().is_some_and(|(t, _)| t == turn)
                })
                .map(|approval| approval.ask().clone())
            {
                self.note_ask_denied(id, &ask);
            }
            self.withdraw_tool_approval(id, |(t, _)| t == turn);
            self.drop_run_slots(|slot| slot.chat == id && slot.turn == turn);
            // A model note still waiting for the user's answer is dropped: the
            // host denied its call, and nothing was written.
            self.close_note_questions(id, |call| call.turn == turn);
        }
        let effects = match event {
            Some(ToolEvent::Over(call, status, summary)) => {
                // The result of the batch the app answered itself, or the one
                // the user's `a` answered: auto-apply follows it (D7).
                if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                    chat.auto_apply_over(turn, call, status, &summary);
                    self.dirty = true;
                }
                // A screen the turn gave up on (a timeout, a cancel) was not
                // released: said, not dropped.
                let waiting = (self.panes.get(&id).and_then(PaneState::chat_state))
                    .and_then(|chat| chat.approvals().pending())
                    .filter(|approval| approval.call() == Some((turn, call)))
                    .map(|approval| approval.ask().clone());
                if let Some(ask) = waiting.filter(|_| status != ToolStatus::Ok) {
                    self.note_ask_denied(id, &ask);
                }
                // The host denied a call the user had accepted: nothing opens.
                if status != ToolStatus::Ok
                    && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
                    && chat.drop_issue_draft(turn, call)
                {
                    chat.push_system_line(NO_DRAFT.to_owned());
                }
                self.withdraw_tool_approval(id, |key| key == (turn, call));
                self.drop_board_read(id, turn, call);
                self.close_note_questions(id, |c| (c.turn, c.call) == (turn, call));
                let ran = self
                    .drop_run_slots(|slot| (slot.chat, slot.turn, slot.call) == (id, turn, call));
                if ran
                    && status == ToolStatus::Ok
                    && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
                {
                    chat.clear_run_fallbacks();
                }
                // A refused write left nothing on the line.
                if status == ToolStatus::Denied {
                    self.clear_line_pending(id, turn, call);
                }
                Vec::new()
            }
            Some(ToolEvent::Ask(call, ask, restored)) if live => {
                self.on_tool_ask(id, turn, call, (ask, &restored))
            }
            Some(ToolEvent::Ask(call, ask, _)) => {
                Self::deny_for(id, ask.worker(), turn, call, TURN_OVER)
            }
            None => Vec::new(),
        };
        // After the event: a batch of this turn with no result is unknown (D8).
        if finished && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.auto_apply_turn_over(turn);
        }
        effects
    }

    /// A tool call needs the user: opens the approval overlay for it, or
    /// denies it at once (tools off, another approval pending, nowhere to type
    /// a command).
    pub(super) fn on_tool_ask(
        &mut self,
        id: PaneId,
        turn: u64,
        call: CallId,
        (ask, restored): (ApprovalAsk, &[String]),
    ) -> Vec<Effect> {
        let worker = ask.worker();
        // The app reads the board on its own and asks, if it must, with it.
        if let ApprovalAsk::Board { cloud, .. } = ask {
            return match self.ai.tools_enabled() {
                true => self.on_board_read_ask(id, (turn, call), cloud),
                false => Self::deny_for(id, worker, turn, call, TOOLS_OFF),
            };
        }
        // The app answers a model's note on its own: no prompt, no overlay.
        let ask = match ask {
            ApprovalAsk::MemoryNote(note) => {
                return self.on_note_ask(id, (turn, call), note);
            }
            other => other,
        };
        // Only the user's `/github` opens the grant dialog, never a tool call.
        if matches!(ask, ApprovalAsk::GithubGrant { .. }) {
            return Self::deny_for(id, worker, turn, call, GITHUB_GRANT_DENIED);
        }
        // Only the user's switch to `run` opens the resume confirm.
        if matches!(ask, ApprovalAsk::ResumeRun) {
            return Self::deny_for(id, worker, turn, call, RESUME_DENIED);
        }
        // Only the user's `/write` or `/exec` opens a grant dialog, never a tool call.
        if let ApprovalAsk::ToolGrant { toggle, .. } = &ask {
            let why = match toggle {
                ToolToggle::Exec => EXEC_GRANT_DENIED,
                _ => TOOL_GRANT_DENIED,
            };
            return Self::deny_for(id, worker, turn, call, why);
        }
        // Only the user's choice of a Windows drive folder opens its grant.
        if matches!(ask, ApprovalAsk::DriveGrant { .. }) {
            return Self::deny_for(id, worker, turn, call, DRIVE_GRANT_DENIED);
        }
        if !self.ai.tools_enabled() {
            return Self::deny_for(id, worker, turn, call, TOOLS_OFF);
        }
        // A form with the user's own text is never replaced, not even asked
        // about: the model is told and the user keeps typing.
        if matches!(ask, ApprovalAsk::IssueDraft(_))
            && self.menu.as_ref().is_some_and(MenuState::feedback_open)
        {
            return Self::deny_for(id, worker, turn, call, FORM_OPEN);
        }
        // The screen is read now and frozen: the mode never answers it.
        if let ApprovalAsk::Screen {
            pane, scrollback, ..
        } = ask
        {
            return self.on_screen_ask(id, (turn, call), pane, scrollback);
        }
        // Announced just as its worker was cancelled: nobody could answer it.
        let over = worker.is_some_and(|key| {
            (self.panes.get(&id).and_then(PaneState::chat_state))
                .is_some_and(|c| c.worker_is_over(key))
        });
        if over {
            return Self::deny_for(id, worker, turn, call, WORKER_OVER);
        }
        // A read or a search the mode answers needs no overlay, so a pending
        // approval does not stand in its way. A reply that lets it go is not
        // the user's `y`.
        let chat = self.panes.get(&id).and_then(PaneState::chat_state);
        let mode = chat.map(ChatState::approval_mode);
        // A lift of the block never covers the user's servers or a worker.
        let strict = worker.is_some() || matches!(ask, ApprovalAsk::External { .. });
        let blocked = chat.and_then(|chat| {
            if strict {
                chat.block_why()
            } else {
                chat.run_block()
            }
        });
        if let Some(decision) =
            mode.and_then(|mode| answers_itself(&ask, mode, blocked.is_some(), restored))
        {
            return vec![Effect::ToolDecision {
                pane: id,
                worker,
                turn,
                call,
                decision,
            }];
        }
        // The user's standing consent: a pane's own batch that auto-apply
        // covers is answered here and never opens the review (D6). Anything
        // else falls through and asks as without it.
        if let ApprovalAsk::Batch(review) = &ask
            && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
            && chat.auto_applies(review)
            && !chat.asks_always(review, self.ai.review_always())
        {
            chat.start_auto_apply(turn, call, review.clone());
            self.dirty = true;
            return vec![Effect::ToolDecision {
                pane: id,
                worker: None,
                turn,
                call,
                decision: Decision::Standing,
            }];
        }
        if let Some(effects) = self.answer_unasked(id, turn, call, &ask) {
            return effects;
        }
        let target = match &ask {
            ApprovalAsk::Run { .. } => {
                let target = self
                    .tab_of(id)
                    .and_then(|tab| self.default_run_target_in(tab));
                if target.is_none() {
                    return Self::deny(id, turn, call, NO_SHELL);
                }
                target
            }
            // A user tool and a command are never routed by the approval mode (D18): only a
            // `run` can be typed or run by itself. A read or a search the mode
            // did not let go above opens the prompt.
            ApprovalAsk::Read { .. }
            | ApprovalAsk::WorkerRead { .. }
            | ApprovalAsk::Search { .. }
            | ApprovalAsk::External { .. }
            | ApprovalAsk::Exec { .. }
            | ApprovalAsk::Shell { .. }
            | ApprovalAsk::GitDiff { .. }
            | ApprovalAsk::Panes { .. }
            | ApprovalAsk::Board { .. }
            | ApprovalAsk::GithubRead { .. }
            | ApprovalAsk::GithubGrant { .. }
            | ApprovalAsk::ResumeRun
            | ApprovalAsk::ToolGrant { .. }
            | ApprovalAsk::DriveGrant { .. }
            | ApprovalAsk::GitAdd { .. }
            | ApprovalAsk::GitInit { .. }
            | ApprovalAsk::GitIdentity { .. }
            | ApprovalAsk::Reauthor { .. }
            | ApprovalAsk::GitBranchDelete { .. }
            | ApprovalAsk::GitRemote(_)
            | ApprovalAsk::Commit(_)
            | ApprovalAsk::GithubWrite(_)
            | ApprovalAsk::Batch(_)
            | ApprovalAsk::Screen { .. }
            | ApprovalAsk::Consent { .. }
            | ApprovalAsk::JudgeConsent { .. }
            | ApprovalAsk::Limit { .. }
            | ApprovalAsk::IssueDraft(_)
            | ApprovalAsk::MemoryNote(_)
            | ApprovalAsk::Folder { .. } => None,
        };
        let mut why = blocked_read_reason(&ask, blocked).map(str::to_owned);
        // Personal data the host put back: the user sees it, and no route
        // runs the command by itself.
        if !restored.is_empty() {
            let line = format!("{RESTORED_LINE}: {}", restored.join(", "));
            why = Some(why.map_or(line.clone(), |first| format!("{first}; {line}")));
        }
        // A full-screen app has the pane: another shell, or a new one (#1131).
        if let (ApprovalAsk::Run { command }, Some(target)) = (&ask, target)
            && let Some(effects) = self.move_run(id, (turn, call), target, command, restored)
        {
            return effects;
        }
        if let (ApprovalAsk::Run { command }, Some(target)) = (&ask, target)
            && restored.is_empty()
        {
            match self.auto_route(id, target, &ask, false) {
                Route::AutoRun(safe) => {
                    return self.check_run(id, (turn, call), target, safe.as_str());
                }
                Route::Prompt(fallback) => why = self.fallback_why(id, fallback, command),
            }
        }
        self.open_prompt(id, (turn, call), target, ask, why)
    }

    /// The user's `y` on a drafted issue: the draft waits for the turn's end.
    pub(super) fn hold_issue_draft(&mut self, id: PaneId, approval: &Approval) {
        if let (ApprovalAsk::IssueDraft(draft), Some((turn, call)), Some(chat)) = (
            approval.ask(),
            approval.call(),
            self.panes.get_mut(&id).and_then(PaneState::chat_mut),
        ) {
            chat.hold_issue_draft(turn, call, draft.clone());
        }
    }

    /// Turn `turn` of chat `id` was just sent as `effect`: a plain chat turn
    /// that does not offer the draft tool (no tools for its engine, the
    /// master switch or the toggle off) may suggest `/feedback` (D6). An
    /// orchestrated turn is out of the feature's scope and never does.
    pub(super) fn arm_feedback_hint(&mut self, id: PaneId, turn: u64, effect: &Effect) {
        let armed = matches!(effect, Effect::ChatSend { request, .. }
            if request.tools == Tools::Off || !request.families.contains(Family::IssueDraft));
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.arm_feedback_hint(turn, armed);
        }
    }

    /// Turn `turn` of chat `id` failed, or a tool of it ended in `Error`: a
    /// turn armed for it suggests `/feedback`, once. A denied call is a
    /// choice, not a failure, and never gets here.
    pub(super) fn suggest_feedback(&mut self, id: PaneId, turn: u64) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
            && chat.take_feedback_hint(turn)
        {
            chat.push_system_line(FEEDBACK_HINT.to_owned());
            self.dirty = true;
        }
    }

    /// Turn `turn` of chat `id` ended, however it ended: the draft the user
    /// accepted in it opens in the Feedback form (D3). A form with the user's
    /// text is never replaced (nor is a mode the user is in): the chat says
    /// so, the draft goes, and the model's `ok` stands.
    pub(super) fn open_issue_draft(&mut self, id: PaneId, turn: u64) -> Vec<Effect> {
        let Some(draft) = self
            .panes
            .get_mut(&id)
            .and_then(PaneState::chat_mut)
            .and_then(|chat| chat.take_issue_draft(turn))
        else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if self.menu.is_none() && self.input == InputMode::Terminal {
            effects = self.open_menu();
        }
        // A view the user is in (the warning, whose answer reads the selected
        // row, a picker, a field, the form) keeps the menu: the form would
        // move the selection under it.
        match self.menu.as_mut().filter(|menu| !menu.holds_a_view()) {
            Some(menu) => {
                menu.open_feedback_draft(draft.kind, &draft.title, &draft.description);
                self.dirty = true;
            }
            None => {
                if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                    chat.push_system_line(format!(
                        "draft issue not opened (a form or another view is open): {}",
                        clean(&draft.title)
                    ));
                }
            }
        }
        effects
    }

    /// Opens the approval overlay of the call for `ask`, aimed at `target`.
    /// `why` says why a `run` command was not run directly. A request refused
    /// (another approval pending) denies the call.
    pub(super) fn open_prompt(
        &mut self,
        id: PaneId,
        (turn, call): (u64, CallId),
        target: Option<PaneId>,
        ask: ApprovalAsk,
        why: Option<String>,
    ) -> Vec<Effect> {
        let armed_at = (self.clock)() + ask.arm_delay();
        let worker = ask.worker();
        let screen_pane = match &ask {
            ApprovalAsk::Screen { pane, .. } => Some(*pane),
            _ => None,
        };
        let batch = match &ask {
            ApprovalAsk::Batch(review) => Some(review.clone()),
            ApprovalAsk::Commit(commit) => Some(commit.review().clone()),
            ApprovalAsk::GithubWrite(write) => Some(write.review().clone()),
            ApprovalAsk::Screen {
                review: Some(screen),
                ..
            } => Some(screen.review().clone()),
            _ => None,
        };
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Self::deny_for(id, worker, turn, call, CHAT_GONE);
        };
        match chat.approvals_mut().request_call(ask, turn, call, why) {
            // A queued ask touches nothing of the chat: its target, delay and
            // review belong to the shown one until it is promoted.
            Ok(ask_id) if chat.approvals().pending().map(Approval::id) != Some(ask_id) => {
                self.dirty = true;
                Vec::new()
            }
            Ok(_) => {
                chat.set_run_target(target);
                chat.set_armed_at(Some(armed_at));
                if let Some(review) = batch {
                    self.open_review(id, review);
                }
                self.dirty = true;
                Vec::new()
            }
            Err(refusal) => {
                if refusal.reason() == QUEUE_FULL {
                    self.notice = Some(QUEUE_FULL_NOTICE.to_owned());
                }
                // A screen read refused here never reaches the user's review:
                // say so in the chat instead of failing silently.
                if let Some(pane) = screen_pane {
                    chat.push_system_line(format!(
                        "screen read denied: pane {pane} ({})",
                        refusal.reason()
                    ));
                }
                Self::deny_for(id, worker, turn, call, refusal.reason())
            }
        }
    }

    /// The reason a `run` command takes the prompt, and the pause count: a
    /// fallback that is the model's doing brings the pause one step closer.
    pub(super) fn fallback_why(
        &mut self,
        id: PaneId,
        fallback: Option<Fallback>,
        command: &str,
    ) -> Option<String> {
        let fallback = fallback?;
        if counts_toward_pause(&fallback)
            && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
        {
            chat.note_run_fallback();
        }
        Some(reason_line(&fallback, command))
    }

    /// In `run` mode, a command line the host found needs no prompt is
    /// answered here, within the turn's limit of commands typed or run alone,
    /// which it shares with the pane. A block or a pause prompts.
    fn answer_unasked(
        &mut self,
        id: PaneId,
        turn: u64,
        call: CallId,
        ask: &ApprovalAsk,
    ) -> Option<Vec<Effect>> {
        let ApprovalAsk::Shell {
            unasked: Some(_), ..
        } = ask
        else {
            return None;
        };
        let chat = self.panes.get_mut(&id).and_then(PaneState::chat_mut)?;
        if chat.approval_mode() != ApprovalMode::Run
            || chat.approvals().pending().is_some()
            || chat.run_block().is_some()
            || chat.run_paused()
            || chat.auto_shelled() >= MAX_SHELL_PER_TURN
        {
            return None;
        }
        chat.note_auto_shelled();
        self.dirty = true;
        Some(vec![Effect::ToolDecision {
            pane: id,
            worker: None,
            turn,
            call,
            decision: Decision::Unprompted,
        }])
    }

    /// What chat `id` does with a model's `ask` for `target`: the mode and the
    /// flood limits decide (see `approval::route`). A pending approval is not
    /// the mode's to answer, so it prompts, and the request is then refused.
    /// `rechecking` is the route after the check of a run, whose own count is
    /// already taken.
    pub(super) fn auto_route<'a>(
        &self,
        id: PaneId,
        target: PaneId,
        ask: &'a ApprovalAsk,
        rechecking: bool,
    ) -> Route<'a> {
        let Some(chat) = self.panes.get(&id).and_then(PaneState::chat_state) else {
            return Route::Prompt(None);
        };
        // Nothing goes to another machine without the user's `y`, whatever
        // the pane's shell is.
        if chat.approvals().pending().is_some() || self.remote_of_pane(target).is_some() {
            return Route::Prompt(None);
        }
        let pty = self.panes.get(&target).and_then(PaneState::pty);
        let ctx = AutoCtx {
            typed_this_turn: chat.auto_typed().saturating_sub(u8::from(rechecking)),
            line_pending: pty.is_some_and(|pty| pty.line_pending.is_some()),
            target_focused: self.tab().focus == target,
            // A zoomed tab draws only the focused pane, never the target.
            tab_shown: !self.tab().zoom
                && self.board_split().is_none()
                && self.tab().tree.leaves().contains(&id),
            executing: pty.is_some_and(|pty| pty.run.is_some()),
            cwd_known: self.cwd_readable && pty.is_some_and(|pty| pty.proc_cwd.is_some()),
            paused: chat.run_paused(),
            dirty: pty.is_some_and(|pty| pty.user_dirty),
            utf8: self.utf8_locale,
            github_read: chat.run_block(),
            local: local_tier(chat.stream_engine()),
        };
        route(ask, Origin::Tool, chat.approval_mode(), ctx)
    }

    /// `Prefix a`: cycles the focused chat through `ask`, `auto` and `run`.
    /// Works in any chat view and with an approval pending (which it leaves
    /// alone); a shell pane, or tools off, only gets a notice.
    pub(super) fn toggle_approval(&mut self) -> Vec<Effect> {
        if !self.focused_is_chat() {
            self.notice = Some(APPROVAL_CHAT_ONLY.to_owned());
            return Vec::new();
        }
        if !self.ai.tools_enabled() {
            self.notice = Some(APPROVAL_TOOLS_OFF.to_owned());
            return Vec::new();
        }
        let Some(chat) = self.focused_state_mut().chat_mut() else {
            return Vec::new();
        };
        let before = chat.approval_mode();
        let mode = before.cycled(true);
        let id = self.tab().focus;
        // Already in `run` and blocked, one press asks whether to resume; the
        // next one withdraws the question and leaves `run`.
        let confirm = self.resume_confirm_pending(id);
        if before == ApprovalMode::Run && self.open_resume_confirm(id) {
            return Vec::new();
        }
        let waits = before == ApprovalMode::Run
            && !confirm
            && (self.panes.get(&id).and_then(PaneState::chat_state))
                .is_some_and(ChatState::can_lift);
        // The resume confirm belongs to `run`: it goes when the mode does.
        self.withdraw_resume_confirm(id);
        let Some(chat) = self.focused_state_mut().chat_mut() else {
            return Vec::new();
        };
        chat.set_approval_mode(mode);
        let blocked = chat.block_why();
        chat.push_system_line(match (mode, blocked) {
            (ApprovalMode::Run, Some(why)) => why.run_line().to_owned(),
            (ApprovalMode::Run, None) => APPROVAL_RUN_LINE.to_owned(),
            (ApprovalMode::Ask, _) => APPROVAL_ASK_LINE.to_owned(),
        });
        if waits {
            self.notice = Some(RESUME_LATER.to_owned());
        }
        self.offer_resume(id);
        self.dirty = true;
        Vec::new()
    }

    /// Clears the line-pending mark of every shell pane whose marked call is
    /// `call` of `turn` in chat `chat`. A pane that tracks its typed line
    /// answers to the whole triple, never to the call id alone.
    pub(super) fn clear_line_pending(&mut self, chat: PaneId, turn: u64, call: CallId) {
        for pty in self.panes.values_mut().filter_map(PaneState::pty_mut) {
            let mine = pty
                .typed
                .as_ref()
                .is_none_or(|t| (t.chat, t.turn, t.call) == (chat, turn, call));
            if mine && pty.line_pending == Some(call) {
                pty.line_pending = None;
                pty.typed = None;
            }
        }
    }

    /// The user sends a key to the focused pane. Enter, Ctrl+C and Ctrl+U end
    /// the line a `y`-typed command waited on. Every key marks the pane
    /// dirty; only Enter and Ctrl+C clear it. Ctrl+U does not: a shell may kill
    /// only the text left of the cursor (design D21).
    pub(super) fn note_user_key(&mut self, key: &KeyEvent) {
        let ctrl =
            |c| key.code == KeyCode::Char(c) && key.modifiers.contains(KeyModifiers::CONTROL);
        // Exact modifiers: Alt+Enter, Shift+Enter and Ctrl+Alt+C end no line.
        let enter = key.code == KeyCode::Enter && key.modifiers.is_empty();
        let menu = matches!(
            key.code,
            KeyCode::Tab
                | KeyCode::BackTab
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Left
                | KeyCode::Right
        );
        let mut followed = None;
        if let Some(pty) = self.focused_state_mut().pty_mut() {
            // Whatever it asked, the user has seen it now.
            pty.unready = false;
            // The typed line is followed only when this Enter is the first key
            // of the pane since the typing (#819).
            let exact = enter && !pty.after_menu && !pty.user_dirty;
            if enter {
                followed = pty.typed.take().map(|typed| (typed, exact));
            } else if ctrl('c') {
                pty.typed = None;
            } else if let Some(typed) = pty.typed.as_mut() {
                typed.edited = true;
            }
            // After Tab or an arrow, Enter may only accept a menu entry and
            // leave the line in place: stay dirty until the next bare Enter.
            let ends_line = (enter && !pty.after_menu)
                || (key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL);
            pty.after_menu = menu;
            if key.code == KeyCode::Enter || ctrl('c') || ctrl('u') {
                pty.line_pending = None;
            }
            pty.user_dirty = !ends_line;
        }
        let focus = self.tab().focus;
        let interrupt = (ctrl('c') || ctrl('d')) && key.modifiers == KeyModifiers::CONTROL;
        self.note_key(focus, enter, interrupt);
        if let Some((typed, exact)) = followed {
            self.follow_enter(focus, typed, exact);
        }
    }

    /// Marks pane `id` dirty: the user's paste, wheel or prefix literal
    /// reached its line.
    pub(super) fn mark_dirty(&mut self, id: PaneId) {
        if let Some(pty) = self.panes.get_mut(&id).and_then(PaneState::pty_mut) {
            pty.user_dirty = true;
            pty.unready = false;
            if let Some(slot) = pty.run.as_mut() {
                slot.touched();
            }
        }
    }

    /// Ends the pending approval of chat `id` when it belongs to a tool call
    /// that `stale` names. A confirm the user opened is never touched.
    fn withdraw_tool_approval(&mut self, id: PaneId, stale: impl Fn((u64, CallId)) -> bool) {
        self.withdraw_where(id, |approval| approval.call().is_some_and(&stale));
    }

    /// Ends every approval of worker `key` of chat `id`, the shown one and the
    /// queued ones: the worker was cancelled or is over. The other workers'
    /// asks stay in their order; when the shown ask was the worker's, the
    /// oldest one left is promoted and armed afresh. The runtime has denied
    /// the calls under the worker's session already (`Waits::end_worker`), so
    /// no answer is sent. The one door for a per-worker cancel (S3c). A
    /// review the user opened on an orphan has no call and is not the
    /// worker's: it stays.
    pub(super) fn withdraw_worker(&mut self, id: PaneId, key: WorkerKey) {
        self.withdraw_where(id, |approval| {
            approval.call().is_some() && approval.ask().worker() == Some(key)
        });
    }

    /// Run `run` of chat `id` ended: every ask of its workers goes, the
    /// shown one and the queued ones, and so does the orphan review of one of
    /// its workers' batches. The run denied them, so nothing waits for an
    /// answer and none is sent; a `y` found no batch to write. Always said,
    /// never a silent close.
    pub(super) fn withdraw_run(&mut self, id: PaneId, run: RunId) {
        let ours = |approval: &Approval| match approval.ask() {
            ApprovalAsk::Batch(review) => review.worker().is_some_and(|key| key.run == run),
            ask => approval.call().is_some() && ask.worker().is_some_and(|key| key.run == run),
        };
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        let held: Vec<&Approval> = (chat.approvals().pending().into_iter())
            .chain(chat.approvals().queued())
            .filter(|approval| ours(approval))
            .collect();
        let reviews = held
            .iter()
            .filter(|approval| matches!(approval.ask(), ApprovalAsk::Batch(_)))
            .count();
        let asks = held.len() - reviews;
        if chat
            .orphan()
            .is_some_and(|batch| matches!(batch.key, StageKey::Worker(_, key) if key.run == run))
        {
            chat.set_orphan(None);
        }
        if reviews > 0 {
            chat.push_system_line(RUN_ENDED.to_owned());
        }
        if asks > 0 {
            chat.push_system_line("ask closed: the run ended".to_owned());
        }
        self.withdraw_where(id, ours);
    }

    fn withdraw_where(&mut self, id: PaneId, stale: impl Fn(&Approval) -> bool) {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        // The asks queued behind the shown one go first: its removal would
        // promote one of them.
        let queued: Vec<u64> = (chat.approvals().queued())
            .filter(|approval| stale(approval))
            .map(Approval::id)
            .collect();
        for approval_id in queued {
            chat.approvals_mut().withdraw(approval_id);
            self.dirty = true;
        }
        let Some(approval) = chat.approvals().pending() else {
            return;
        };
        if stale(approval) {
            let approval_id = approval.id();
            chat.approvals_mut().withdraw(approval_id);
            chat.set_run_target(None);
            self.dirty = true;
            self.arm_promoted(id);
        }
    }

    /// A queued worker ask just became the shown one: its keys start to
    /// answer after its own delay, as for any ask the model opens, and the
    /// review of a batch opens for it.
    pub(super) fn arm_promoted(&mut self, id: PaneId) {
        let clock = (self.clock)();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        if !chat.approvals_mut().take_promoted() {
            return;
        }
        let Some(approval) = chat.approvals().pending() else {
            return;
        };
        let batch = match approval.ask() {
            ApprovalAsk::Batch(review) => Some(review.clone()),
            ApprovalAsk::Commit(commit) => Some(commit.review().clone()),
            ApprovalAsk::GithubWrite(write) => Some(write.review().clone()),
            _ => None,
        };
        chat.set_armed_at(Some(clock + approval.ask().arm_delay()));
        chat.set_run_target(None);
        if let Some(review) = batch {
            self.open_review(id, review);
        }
        self.dirty = true;
    }

    /// The request of a turn just sent from chat `id` gets the tools its
    /// engine is verified for and, when it offers tools, the families of the
    /// saved toggles, and the chat remembers that it may hold a tool session
    /// to end.
    pub(super) fn offer_tools(&mut self, id: PaneId, request: &mut ChatRequest) {
        let families = self.offered_families(id);
        let connectors = self.chat_connectors(id);
        // The run's rule (never looser than the chat's) sources the MCP set; the families use the chat's.
        let rule = self.run_rule(id);
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        request.tools = tools_for(
            &request.engine,
            self.ai.tools_enabled(),
            chat.origin_cwd().map(Path::to_path_buf),
            self.tool_engines,
        );
        request.families = if request.tools == Tools::Off {
            FamilySet::LEGACY
        } else {
            families
        };
        // Read on every send, like the families: the loadout (or the config
        // it names) may have changed since the last turn.
        request.connectors = connectors.filter(|_| request.tools != Tools::Off);
        debug_assert!(request.tools != Tools::Off || request.connectors.is_none());
        request.github_read = request.tools != Tools::Off && chat.github_read();
        // What `run_shell` goes by: the user's lift counts.
        request.shell_blocked = request.tools != Tools::Off && chat.run_block().is_some();
        // Read on every send, so a change of the mode applies to the next turn.
        request.local_only = (request.tools != Tools::Off)
            .then(|| rule.by().cloned())
            .flatten();
        request.drive_grant = (request.tools != Tools::Off)
            .then(|| chat.drive_grant().map(Path::to_path_buf))
            .flatten();
        chat.set_tool_session(request.tools != Tools::Off);
    }

    /// Stops the turn of chat `id`, and ends its tool session when its last
    /// turn offered tools.
    pub(super) fn cancel_chat(&mut self, id: PaneId) -> Vec<Effect> {
        // A model note waiting for the user's answer ends with the turn.
        self.close_note_questions(id, |_| true);
        self.drop_run_slots(|slot| slot.chat == id);
        // A turn cancelled before any run began leaves no goal behind.
        if self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .is_some_and(|chat| chat.orch_run().is_none())
        {
            self.forget_goal(id);
        }
        let session = self
            .panes
            .get_mut(&id)
            .and_then(PaneState::chat_mut)
            .is_some_and(ChatState::take_tool_session);
        Self::stop_chat(id, session)
    }

    pub(super) fn stop_chat(id: PaneId, session: bool) -> Vec<Effect> {
        let mut effects = vec![Effect::ChatCancel(id)];
        if session {
            effects.push(Effect::EndToolSession(id));
        }
        effects
    }

    /// Closes the model-note questions of chat `id` whose call `stale` names:
    /// nothing is written, and the chat says so.
    pub(super) fn close_note_questions(
        &mut self,
        id: PaneId,
        stale: impl Fn(&crate::core::ai::memory::local::port::ModelCall) -> bool,
    ) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
            && chat.drop_note_questions(stale) > 0
        {
            chat.push_system(NOTE_QUESTION_CLOSED);
            self.dirty = true;
        }
    }

    /// The tab that holds pane `id`.
    pub(super) fn tab_of(&self, id: PaneId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.tree.leaves().contains(&id))
    }
}
