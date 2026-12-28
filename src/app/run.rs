//! Run in pane: the confirm that types a command of a chat into a shell pane.
//! The confirm types; Enter is sent only by a run (see `auto_run`), which `y`
//! starts for a model's command in `run` mode.

use super::{
    tool::{CANCELLED, DECLINED, RESTORED_LINE},
    *,
};
use crate::core::ai::chat::Phase;
use crate::core::ai::chat::approval::ASK_ARM_DELAY;
use crate::core::ai::tools::remote::Remote;
use crate::core::ai::{
    chat::{
        approval::{
            Approval, ApprovalAsk, ApprovalPrompt, BUSY, CONSENT_KEYS, EXEC_TARGET, EXTERNAL_KEYS,
            FOLDER_CHECKING_KEYS, FOLDER_KEYS, FULL_SCREEN, HALF_TYPED, HELD_ALONE_KEYS, HELD_KEYS,
            ISSUE_DRAFT_KEYS, JUDGE_KEYS, LIMIT_KEYS, LimitFile, MAX_SHELL_PER_TURN, MULTI_LINE,
            NO_CWD, NON_UTF8, NOTE_MARK, OUTSIDE_KEYS, Origin, PANES_KEYS, Press, READ_KEYS,
            RUN_CANCELLED, RUN_KEYS, RUNNING, Reply, SEARCH_KEYS, SHELL_KEYS, SHELL_LIMIT_WHY,
            SHELL_TARGET, TYPE_KEYS, YOURS, drive_grant_prompt, exec_notice, grant_prompt,
            may_run_on_y, resume_prompt, run_sent_line, shell_notice, tool_grant_prompt, with_line,
            without_pane_state,
        },
        approval_rows::fits,
        engine::{CallId, Decision},
        yank,
    },
    sanitize,
    tools::command::{CONTINUATION, Command, validate},
};
use crate::core::pane::TermModes;

/// Notices for the refusals of `Prefix e`.
const CHAT_ONLY: &str = "Run in pane works from a chat";
const CONVERSATION_ONLY: &str = "Run in pane works in the conversation view";
const TOOLS_OFF: &str = "Tools are off: nothing can run from the chat";
const NO_COMMAND: &str = "No runnable command in the last answer";
const NO_SHELL: &str = "No shell pane in this tab";
const TARGET_GONE: &str = "That pane is gone: press p to pick another";
const ONLY_SHELL: &str = "No other shell pane in this tab";
const NO_OTHER_TAKES: &str = "No other shell pane can take this command";
/// Why the board holds a question that offers a new shell.
const NEW_SHELL_HELD: &str = "open the chat to open a new shell";
/// What a shell with no bracketed paste cannot take, and why.
const NO_PASTE: [(char, &str); 2] = [
    ('\n', "the shell cannot take a multi-line command safely"),
    ('\t', "the shell cannot take a command with a tab safely"),
];
pub(super) const ANSWER_FIRST: &str = "Answer the pending confirm first";
/// An answer key that came before the prompt could take it.
pub(super) const JUST_OPENED: &str = "Prompt just opened: answer again in a moment";
const ALREADY_OPEN: &str = "A confirm is already open: answer it first";
const TOOLS_OFF_REASON: &str = "tools are off";
pub(super) const PROMPT_TOO_SMALL: &str = "Pane too small to show it all: enlarge it or press n";

/// The mark of a line typed from a block (`Prefix e`): no tool call made it.
const BLOCK_LINE: CallId = CallId(u64::MAX);

/// A command that was not typed: what the user sees, and why, in the short
/// words that go back to the model when a tool call asked for it.
pub(super) struct Refused {
    pub(super) notice: String,
    pub(super) reason: &'static str,
}

/// A chat, the question of its command and why that cannot run.
pub(super) type Held = (PaneId, u64, &'static str);

impl App {
    /// Brings the chats in line with `[ai.tools]`: tools off ends every
    /// pending confirm (nothing is written) and hides the hint under shell
    /// blocks; tools on shows it again.
    pub(super) fn sync_tools(&mut self) -> Vec<Effect> {
        let on = self.ai.tools_enabled();
        let mut effects = Vec::new();
        if !on {
            self.end_all_grants(github::TOOLS_ENDED);
            effects.extend(self.end_all_write(write::WHY_TOOLS));
            self.end_all_auto_apply(write::WHY_TOOLS);
            // A dialog of `/github` or `/write` goes with them, and says so.
            let ids: Vec<PaneId> = self.panes.keys().copied().collect();
            for id in ids {
                self.withdraw_github_dialog(id, github::R_TOOLS_OFF);
                self.withdraw_write_dialog(id, github::R_TOOLS_OFF);
            }
        }
        for (&id, state) in &mut self.panes {
            let Some(chat) = state.chat_mut() else {
                continue;
            };
            chat.set_run_hint(on);
            // Every one waiting: a withdrawal promotes the next queued ask.
            while !on && let Some(approval) = chat.approvals().pending().cloned() {
                chat.approvals_mut().withdraw(approval.id());
                chat.set_run_target(None);
                chat.approvals_mut().take_promoted();
                // A tool call that waited for it is told, so it ends now.
                effects.extend(Self::answer(
                    id,
                    &approval,
                    Decision::Denied(TOOLS_OFF_REASON),
                ));
            }
            // The session goes too, so free tools stop at once and the socket
            // closes; the turn itself keeps running as text.
            if !on && chat.take_tool_session() {
                effects.push(Effect::EndToolSession(id));
            }
        }
        if !on {
            // The session ends and answers its calls: no run is left to wait for.
            self.drop_run_slots(|_| true);
        }
        self.dirty = true;
        effects
    }

    /// Whether chat `id` has an approval waiting for an answer.
    pub(super) fn approval_pending(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .is_some_and(|chat| chat.approvals().pending().is_some())
    }

    /// Whether the approval of chat `id` takes the keys: it is pending and
    /// the conversation view, the one that draws the prompt, is the one
    /// shown. Under the list, an editor or a draft the keys belong to that
    /// view, so a hidden prompt is never answered blind.
    pub(super) fn has_approval(&self, id: PaneId) -> bool {
        self.approval_pending(id)
            && !(self.list_open(id)
                || self.cost_open(id)
                || self.applied_open(id)
                || self.memory_view_open(id)
                || self.tag_editor_open(id))
    }

    /// `Prefix T`, `n` or `s` on a chat whose confirm waits: they would
    /// replace the conversation and hide the prompt, so they refuse.
    pub(super) fn refuse_over_approval(&mut self) -> bool {
        let pending = self.focused_is_chat() && self.approval_pending(self.tab().focus);
        if pending {
            self.notice = Some(ANSWER_FIRST.to_owned());
        }
        pending
    }

    /// A key in a chat with a pending approval. It is routed before the chat
    /// key table: `y` approves, `n` and Esc decline, `p` cycles the target,
    /// Ctrl+C cancels the stream and denies, and every other key is swallowed
    /// (no composer edit, no write, no quit). Only a Press answers.
    pub(super) fn on_approval_key(
        &mut self,
        id: PaneId,
        key: KeyEvent,
        repeat: bool,
    ) -> Vec<Effect> {
        if self.batch_pending(id) {
            return self.on_review_key(id, key, repeat);
        }
        if self.folder_ask_pending(id) {
            return self.on_folder_key(id, key, repeat);
        }
        if self.github_ask_pending(id) {
            return self.on_github_key(id, key, repeat);
        }
        if self.resume_confirm_pending(id) {
            return self.on_resume_key(id, key, repeat);
        }
        if self.write_ask_pending(id) {
            return self.on_write_key(id, key, repeat);
        }
        if self.drive_ask_pending(id) {
            return self.on_drive_key(id, key, repeat);
        }
        if repeat {
            return Vec::new();
        }
        // A prompt the model just opened takes no answer yet: the key may have
        // been typed for the composer. Ctrl+C always works.
        let answers = matches!(
            (key.code, key.modifiers),
            (
                KeyCode::Char('y' | 'n' | 'p') | KeyCode::Esc,
                KeyModifiers::NONE
            )
        );
        let early = key.code == KeyCode::Char('y') && self.y_waits(id);
        if answers && (early || !self.approval_armed_at(id)) {
            self.ignored_key(&key, JUST_OPENED);
            return Vec::new();
        }
        match (key.code, key.modifiers) {
            (KeyCode::Char('y'), KeyModifiers::NONE) => self.approve(id),
            (KeyCode::Char('n') | KeyCode::Esc, KeyModifiers::NONE) => self.decline(id, DECLINED),
            (KeyCode::Char('p'), KeyModifiers::NONE) => {
                self.cycle_run_target(id);
                Vec::new()
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => {
                let mut effects = self.decline(id, CANCELLED);
                effects.extend(self.chat_cancel_key(id));
                effects
            }
            _ => {
                self.ignored_key(&key, ANSWER_FIRST);
                Vec::new()
            }
        }
    }

    /// A key a prompt swallows says so, so it is never a silent failure. A
    /// modifier alone is no key, and a reason already on the line stays.
    pub(super) fn ignored_key(&mut self, key: &KeyEvent, text: &str) {
        let alone = matches!(
            key.code,
            KeyCode::Modifier(_) | KeyCode::CapsLock | KeyCode::ScrollLock | KeyCode::NumLock
        );
        self.notify_unless_busy(!alone, text);
    }

    /// Shows `text` when `wanted` and the footer says nothing else.
    pub(super) fn notify_unless_busy(&mut self, wanted: bool, text: &str) {
        if wanted && self.notice.is_none() {
            self.notice = Some(text.to_owned());
            self.dirty = true;
        }
    }

    /// Ends the pending approval of chat `id` with `reply`, writing nothing.
    pub(super) fn close_approval(&mut self, id: PaneId, reply: Reply) -> Option<Approval> {
        let now = self.now();
        let chat = self.panes.get_mut(&id)?.chat_mut()?;
        let approval_id = chat.approvals().pending()?.id();
        let (approval, _) = chat
            .approvals_mut()
            .answer(approval_id, reply, Press::Press)?;
        if let Some((_, call)) = approval.call() {
            chat.start_call(call, now);
        }
        chat.set_run_target(None);
        chat.set_orphan(None);
        chat.set_armed_at(None);
        // A tool call has its own result row, and a batch review its notice;
        // only the user's own action leaves a line behind.
        let batch = matches!(
            approval.ask(),
            ApprovalAsk::Batch(_)
                | ApprovalAsk::Commit(_)
                | ApprovalAsk::GithubWrite(_)
                | ApprovalAsk::Folder { .. }
                | ApprovalAsk::GithubGrant { .. }
                | ApprovalAsk::ResumeRun
                | ApprovalAsk::ToolGrant { .. }
                | ApprovalAsk::DriveGrant { .. }
        );
        if reply == Reply::Decline && approval.call().is_none() && !batch {
            chat.push_system_line(RUN_CANCELLED.to_owned());
        }
        self.arm_promoted(id);
        Some(approval)
    }

    /// `n`, Esc and Ctrl+C: ends the approval and, for a tool call, tells it
    /// why nothing was done.
    pub(super) fn decline(&mut self, id: PaneId, reason: &'static str) -> Vec<Effect> {
        let closed = self.close_approval(id, Reply::Decline);
        if let Some(approval) = &closed {
            self.note_ask_denied(id, approval.ask());
        }
        closed
            .and_then(|approval| Self::answer(id, &approval, Decision::Denied(reason)))
            .into_iter()
            .collect()
    }

    /// Whether the prompt of chat `id` shows all of what `y` would approve in
    /// the pane as it is now: the same rows the renderer draws. With the keys on
    /// the board it is its card that showed it, whatever the size of the chat.
    pub(super) fn prompt_fits(&self, id: PaneId) -> bool {
        let Some(prompt) = self.approval_prompt(id) else {
            return true;
        };
        let size = self.panes.get(&id).map(|state| state.size);
        self.input == InputMode::Tasks
            || size.is_none_or(|size| fits(&prompt, usize::from(size.cols), usize::from(size.rows)))
    }

    /// `y`: a run types the command; a read (or another tool) is allowed. Only
    /// when the prompt shows the whole path or command: a partly hidden text
    /// is never approved. The prompt stays, and `n` still denies.
    pub(super) fn approve(&mut self, id: PaneId) -> Vec<Effect> {
        let is_batch = (self.panes.get(&id))
            .and_then(PaneState::chat_state)
            .and_then(|chat| chat.approvals().pending())
            .is_some_and(|approval| {
                matches!(
                    approval.ask(),
                    ApprovalAsk::Batch(_)
                        | ApprovalAsk::Commit(_)
                        | ApprovalAsk::GithubWrite(_)
                        | ApprovalAsk::Screen { .. }
                )
            });
        // Defence in depth: a batch is answered only by its review, behind the
        // coverage gate.
        if is_batch {
            return Vec::new();
        }
        if !self.prompt_fits(id) {
            self.notice = Some(PROMPT_TOO_SMALL.to_owned());
            return Vec::new();
        }
        let is_run = (self.panes.get(&id))
            .and_then(PaneState::chat_state)
            .and_then(|chat| chat.approvals().pending())
            .is_some_and(|approval| matches!(approval.ask(), ApprovalAsk::Run { .. }));
        if is_run {
            return self.approve_run(id);
        }
        let approval = self.close_approval(id, Reply::Approve);
        if let Some(approval) = &approval {
            self.hold_issue_draft(id, approval);
        }
        approval
            .and_then(|approval| Self::answer(id, &approval, Decision::Sent))
            .into_iter()
            .collect()
    }

    /// `y` on a run. A model's command is run, with one Enter, in every mode,
    /// unless [`may_run_on_y`] or [`y_run_blocker`](Self::y_run_blocker) says
    /// why not; then, and for a command the user opened, it is typed into the
    /// target pane when that pane is in sight, and stays asked when it is not.
    fn approve_run(&mut self, id: PaneId) -> Vec<Effect> {
        if self.offers_shell(id) {
            return self.open_shell_for_run(id);
        }
        let Some(target) = self.own_target(id) else {
            // The target is gone: the confirm stays so `p` can pick another.
            let gone = [TARGET_GONE, NO_SHELL][usize::from(self.own_shells(id).is_empty())];
            self.notice = Some(gone.to_owned());
            return Vec::new();
        };
        if let Some(notice) = self.moved_held(id, target) {
            self.notice = Some(notice);
            return Vec::new();
        }
        let blocker = self.run_blocker(id, target);
        if let (Some(why), true) = (blocker, self.tasks.is_some()) {
            self.say_held(id, target, why);
            return Vec::new();
        }
        let Some(approval) = self.close_approval(id, Reply::Approve) else {
            return Vec::new();
        };
        let ApprovalAsk::Run { command } = approval.ask() else {
            return Vec::new();
        };
        match (approval.call(), blocker) {
            (Some(call), None) => self.run_approved(id, call, target, (command, approval.why())),
            (call, why) => self.type_run(id, call, target, command, why),
        }
    }

    /// Why `y` does not run the command chat `chat` asks for. With the board
    /// open its pane is out of sight, so there a command that `y` would type,
    /// or that the checks of the write would refuse, stays asked.
    fn run_blocker(&self, chat: PaneId, target: PaneId) -> Option<&'static str> {
        let approval = self.panes.get(&chat)?.chat_state()?.approvals().pending()?;
        let ApprovalAsk::Run { command } = approval.ask() else {
            return None;
        };
        let pty = self.panes.get(&target).and_then(PaneState::pty);
        let hidden = self.tasks.is_some();
        if let (true, Err(refused)) = (hidden, self.writable(target, command)) {
            return Some(refused.reason);
        }
        let busy = hidden && pty.is_some_and(|pty| pty.busy);
        match approval.call() {
            Some(_) => (self.y_run_blocker(chat, Some(target), approval.ask(), command))
                .or(busy.then_some(BUSY)),
            None => hidden.then_some(YOURS),
        }
    }

    /// Why `y` cannot run `command` in `target` and types it instead: the
    /// policy hook, what the write step or the settle could not handle, and
    /// the user's own line, which the Enter would run with it. The turn's
    /// limit, the focus and the shown tab are for runs nobody approved. With
    /// no `target`, a shell that is not open yet: what holds for any shell.
    pub(super) fn y_run_blocker(
        &self,
        chat: PaneId,
        target: Option<PaneId>,
        ask: &ApprovalAsk,
        command: &str,
    ) -> Option<&'static str> {
        let pty = (target.and_then(|id| self.panes.get(&id))).and_then(PaneState::pty);
        let blocked =
            (self.panes.get(&chat).and_then(PaneState::chat_state)).and_then(ChatState::run_block);
        if let Err(why) = may_run_on_y(ask, blocked, self.run_policy) {
            return Some(why);
        }
        let no_cwd = target.is_some() && pty.is_none_or(|pty| pty.proc_cwd.is_none());
        Some(if command.contains('\n') {
            MULTI_LINE
        } else if !self.cwd_readable || no_cwd {
            NO_CWD
        } else if pty.is_some_and(|pty| pty.run.is_some()) {
            RUNNING
        } else if pty.is_some_and(|pty| pty.line_pending.is_some() || pty.user_dirty) {
            HALF_TYPED
        } else if !self.utf8_locale && !command.is_ascii() {
            NON_UTF8
        } else {
            return None;
        })
    }

    /// Types `command` into `target`. The target is rechecked now, not when
    /// the confirm opened: it must still be a shell pane of this tab and not
    /// run a full-screen app, and the paste framing follows its present state.
    /// One write, with no Enter. A tool `call` is answered `Sent` only when the
    /// command was written, a check that fails answers it `Denied` with the
    /// reason; `not_run` says why `y` in `run` mode did not run it.
    pub(super) fn type_run(
        &mut self,
        id: PaneId,
        call: Option<(u64, CallId)>,
        target: PaneId,
        command: &str,
        not_run: Option<&'static str>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        let decision = match self.typed_bytes(target, command) {
            Ok(bytes) => {
                let number = self.pane_number(target);
                let on = self.remote_of_pane(target).cloned();
                if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                    chat.push_system_line(run_sent_line(number, on.as_ref(), not_run));
                    if call.is_some() {
                        chat.note_typed_not_run(number);
                    }
                }
                if let Some(call) = call {
                    self.track_typed(id, target, call, command);
                }
                // The line stays unsent, and an auto call must not land on it.
                if let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) {
                    pty.line_pending = Some(call.map_or(BLOCK_LINE, |(_, call)| call));
                }
                effects.push(Effect::WritePty(target, bytes));
                // A run being settled in this pane is no longer the only thing
                // in it.
                self.note_typed(target);
                self.say_needs_you(id, target);
                not_run.map_or(Decision::Sent, Decision::SentNotRun)
            }
            Err(refused) => {
                self.notice = Some(refused.notice);
                Decision::Denied(refused.reason)
            }
        };
        if let Some((turn, call)) = call {
            effects.push(Effect::ToolDecision {
                pane: id,
                worker: None,
                turn,
                call,
                decision,
            });
        }
        effects
    }

    /// The accept-time checks of a command bound for `target`, and the bytes
    /// to write when they pass. Shared by every way a command gets typed.
    pub(super) fn typed_bytes(
        &mut self,
        target: PaneId,
        command: &str,
    ) -> Result<Vec<u8>, Refused> {
        let command = self.writable(target, command)?;
        self.frame_bytes(target, command.as_str())
    }

    /// Every check of [`typed_bytes`](Self::typed_bytes), which writes nothing:
    /// a prompt asks it too, so what it offers is never refused after `y`.
    pub(super) fn writable(&self, target: PaneId, command: &str) -> Result<Command, Refused> {
        let command = validate(command).map_err(|refusal| Refused {
            notice: format!("Command refused: {}", refusal.reason()),
            reason: if CONTINUATION.contains(&refusal.reason()) {
                refusal.reason()
            } else {
                "the command was refused"
            },
        })?;
        self.check_pane(target, command.as_str())?;
        Ok(command)
    }

    /// The post-validation half of [`typed_bytes`](Self::typed_bytes): the
    /// pane checks and the bytes for `text`, already validated, framed by the
    /// state of the pane now. A run appends its `\r` to these.
    pub(super) fn frame_bytes(&mut self, target: PaneId, text: &str) -> Result<Vec<u8>, Refused> {
        let modes = self.check_pane(target, text)?;
        if let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) {
            pty.emu.set_scrollback(0);
        }
        Ok(match modes.bracketed_paste {
            true => encode_paste(text, modes),
            false => text.as_bytes().to_vec(),
        })
    }

    /// The pane checks of [`frame_bytes`](Self::frame_bytes).
    fn check_pane(&self, target: PaneId, text: &str) -> Result<TermModes, Refused> {
        let number = self.pane_number(target);
        let Some(pty) = self.panes.get(&target).and_then(PaneState::pty) else {
            return Err(Refused {
                notice: TARGET_GONE.to_owned(),
                reason: "the pane is gone",
            });
        };
        if pty.ended.is_some() {
            return Err(Refused {
                notice: format!("Pane {number} has ended; nothing was written"),
                reason: "the pane has ended",
            });
        }
        if pty.emu.mouse_facts().alt_screen {
            return Err(Refused {
                notice: format!("Pane {number} runs a full-screen app"),
                reason: FULL_SCREEN,
            });
        }
        let modes = pty.emu.modes();
        let unsafe_raw = NO_PASTE.iter().find(|(c, _)| text.contains(*c));
        match unsafe_raw.filter(|_| !modes.bracketed_paste) {
            Some((_, reason)) => Err(Refused {
                notice: reason.replacen('t', "T", 1),
                reason,
            }),
            None => Ok(modes),
        }
    }

    /// The shell panes of the tab of chat `id` that can take `command` now.
    pub(super) fn takers(&self, id: PaneId, command: &str) -> Vec<PaneId> {
        let mut shells = self.own_shells(id);
        shells.retain(|pane| self.writable(*pane, command).is_ok());
        shells
    }

    /// `p`: the next stop becomes the target, with wrap: the shell panes of
    /// the tab that can take the command, and the offer of a new shell where
    /// the question has one.
    fn cycle_run_target(&mut self, id: PaneId) {
        let Some(chat) = self.panes.get(&id).and_then(PaneState::chat_state) else {
            return;
        };
        // Only a command has a target pane to pick.
        let Some(approval) = chat.approvals().pending() else {
            return;
        };
        let ApprovalAsk::Run { command } = approval.ask() else {
            return;
        };
        let offer = chat.run_offer() == Some(approval.id());
        let current = chat.run_target();
        let shells = self.own_shells(id);
        let takers = self.takers(id, command);
        // Every stop in order, `None` for the offer.
        let mut stops: Vec<Option<PaneId>> = shells.iter().copied().map(Some).collect();
        stops.extend(offer.then_some(None));
        if let Some(at) = stops.iter().position(|stop| *stop == current) {
            stops.rotate_left(at + 1);
        }
        let next = (stops.into_iter())
            .filter(|stop| *stop != current)
            .find(|stop| stop.is_none_or(|pane| takers.contains(&pane)));
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        match next {
            Some(next) => chat.set_run_target(next),
            None => {
                let why = match shells.len() {
                    0 if !offer => NO_SHELL,
                    1 if current == shells.first().copied() => ONLY_SHELL,
                    _ => NO_OTHER_TAKES,
                };
                self.notice = Some(why.to_owned());
            }
        }
    }

    /// The number `list_panes` and `read_pane` give `pane`: app-wide, stable
    /// and never reused, so a label and a tool result name the same pane.
    pub(super) fn pane_number(&self, pane: PaneId) -> usize {
        pane.number() as usize
    }

    /// `Prefix e`: opens the confirm for the last shell block of the focused
    /// chat's last answer. Nothing is written; only the confirm can.
    pub(super) fn run_in_pane(&mut self) -> Vec<Effect> {
        let id = self.tab().focus;
        if !self.focused_is_chat() {
            self.notice = Some(CHAT_ONLY.to_owned());
            return Vec::new();
        }
        if self.list_open(id)
            || self.cost_open(id)
            || self.applied_open(id)
            || self.memory_view_open(id)
            || self.tag_editor_open(id)
        {
            self.notice = Some(CONVERSATION_ONLY.to_owned());
            return Vec::new();
        }
        if !self.ai.tools_enabled() {
            self.notice = Some(TOOLS_OFF.to_owned());
            return Vec::new();
        }
        let Some(block) = self
            .focused_state()
            .chat_state()
            .and_then(yank::last_shell_block)
        else {
            self.notice = Some(NO_COMMAND.to_owned());
            return Vec::new();
        };
        let command = match validate(&block) {
            Ok(command) => command,
            Err(refusal) => {
                self.notice = Some(format!("Command refused: {}", refusal.reason()));
                return Vec::new();
            }
        };
        let Some(target) = self.default_run_target() else {
            self.notice = Some(NO_SHELL.to_owned());
            return Vec::new();
        };
        let Some(chat) = self.focused_state_mut().chat_mut() else {
            return Vec::new();
        };
        let ask = ApprovalAsk::Run {
            command: command.as_str().to_owned(),
        };
        match chat.approvals_mut().request(ask, Origin::Block) {
            Ok(_) => chat.set_run_target(Some(target)),
            Err(_) => self.notice = Some(ALREADY_OPEN.to_owned()),
        }
        Vec::new()
    }

    /// With the board open, the chats that ask to run a command, and the
    /// question of each.
    pub(super) fn asked_runs(&self) -> impl Iterator<Item = (PaneId, u64)> + '_ {
        let panes = self.panes.iter().filter(|_| self.tasks.is_some());
        panes.filter_map(|(id, state)| {
            let asks = state.chat_state()?.approvals().pending()?;
            matches!(asks.ask(), ApprovalAsk::Run { .. }).then(|| (*id, asks.id()))
        })
    }

    /// Those that cannot run now.
    pub(super) fn held_runs(&self) -> Vec<Held> {
        let held = |(id, ask)| {
            let blocker = |target| self.run_blocker(id, target);
            let gone = [TARGET_GONE, NEW_SHELL_HELD][usize::from(self.offers_shell(id))];
            let why = (self.own_target(id)).map_or(Some(gone), blocker)?;
            Some((id, ask, why))
        };
        self.asked_runs().filter_map(held).collect()
    }

    /// The shell panes of the tab of chat `id` that may take a command, in
    /// layout order.
    fn own_shells(&self, id: PaneId) -> Vec<PaneId> {
        (self.tab_of(id)).map_or_else(Vec::new, |tab| self.command_panes_in(tab))
    }

    /// [`shell_panes_in`](Self::shell_panes_in) without the terminal agents:
    /// a command typed into one would reach the agent, with no prompt.
    pub(super) fn command_panes_in(&self, tab: &Tab) -> Vec<PaneId> {
        let agent = |pane: &PaneId| {
            (self.panes.get(pane).and_then(PaneState::pty)).is_some_and(|pty| pty.agent.is_some())
        };
        let mut shells = self.shell_panes_in(tab);
        shells.retain(|pane| !agent(pane));
        shells
    }

    /// Where the pending command of chat `id` runs: a shell of its own tab,
    /// shown or not, and no other.
    pub(super) fn own_target(&self, id: PaneId) -> Option<PaneId> {
        let target = self.panes.get(&id)?.chat_state()?.run_target()?;
        self.own_shells(id).contains(&target).then_some(target)
    }

    /// Whether the program of `pane` is gone and the pane only stays.
    fn is_ended(&self, pane: PaneId) -> bool {
        self.panes.get(&pane).is_some_and(PaneState::is_ended)
    }

    /// Whether `pane` runs the `cargo install` of an update: a PTY, but its
    /// stdin is cargo's, never a place for a command.
    fn is_update(&self, pane: PaneId) -> bool {
        (self.panes.get(&pane).and_then(PaneState::pty)).is_some_and(|pty| pty.update.is_some())
    }

    pub(super) fn shell_panes_in(&self, tab: &Tab) -> Vec<PaneId> {
        tab.tree
            .leaves()
            .into_iter()
            .filter(|pane| self.is_shell(*pane) && !self.is_update(*pane) && !self.is_ended(*pane))
            .collect()
    }

    /// Where a command goes unless the user cycles: the last shell that had
    /// the focus in this tab, else the first shell of the tab. A chat or a
    /// pane of another tab is never chosen.
    fn default_run_target(&self) -> Option<PaneId> {
        self.default_run_target_in(self.tab())
    }

    /// `default_run_target` for any tab: a chat that is not on screen types
    /// into the shells of its own tab.
    pub(super) fn default_run_target_in(&self, tab: &Tab) -> Option<PaneId> {
        // A new shell that never showed a prompt is not where a command goes by
        // itself (it may hold a question), unless it is the only one.
        let shells = self.command_panes_in(tab);
        let ready = |pane: &PaneId| shells.contains(pane) && !self.is_unready(*pane);
        tab.last_shell
            .filter(|pane| ready(pane))
            .or_else(|| shells.iter().copied().find(|pane| ready(pane)))
            .or_else(|| shells.first().copied())
    }

    /// What chat `id` shows for its pending run-in-pane confirm: the target
    /// pane by its number in the tab and its cwd, and the exact command.
    pub fn approval_prompt(&self, id: PaneId) -> Option<ApprovalPrompt> {
        let mut prompt = self.pending_prompt(id)?;
        let waiting = self.panes.get(&id)?.chat_state()?.approvals().waiting();
        if waiting > 0 {
            prompt.target = format!("{} ({waiting} waiting)", prompt.target);
        }
        Some(prompt)
    }

    fn pending_prompt(&self, id: PaneId) -> Option<ApprovalPrompt> {
        let chat = self.panes.get(&id)?.chat_state()?;
        let armed = self.approval_armed_at(id);
        let approval = chat.approvals().pending()?;
        let mut why = approval.why().map(str::to_owned);
        match approval.ask() {
            ApprovalAsk::Run { command } if self.offers_shell(id) => {
                self.offer_prompt(id, command, why, armed)
            }
            ApprovalAsk::Run { command } => {
                // Only a model's command runs on `y`, and only when nothing
                // would make `y` type it instead; the reason is on screen
                // before the key. A prompt opened before the GitHub read
                // follows the block, which comes before any other reason.
                let live_target = self.own_target(id);
                // With the board open the pane is read as it is now.
                if self.tasks.is_some() {
                    why = why.as_deref().and_then(without_pane_state);
                }
                let others = (self.own_shells(id).iter()).any(|pane| Some(*pane) != live_target);
                let blocker = live_target.and_then(|pane| self.run_blocker(id, pane));
                // `y` only shows TARGET_GONE when the target is gone: no run.
                let full = live_target.is_some_and(|pane| self.moved_on_full_screen(id, pane));
                let runs = approval.call().is_some() && blocker.is_none() && live_target.is_some();
                if let Some(block) = chat.run_block().filter(|_| approval.call().is_some()) {
                    // The restored-data line is last in `why`: it stays.
                    let restored = why
                        .as_deref()
                        .and_then(|text| text.find(RESTORED_LINE).map(|at| &text[at..]));
                    why = Some(match restored {
                        Some(line) => format!("{}; {line}", block.reason()),
                        None => block.reason().to_owned(),
                    });
                } else if let Some(blocker) = blocker {
                    // The risk reason stays; the blocker says why `y` types,
                    // or does nothing.
                    why = Some(match why {
                        Some(risk) if risk.contains(blocker) => risk,
                        Some(risk) => format!("{blocker}; {risk}"),
                        None => blocker.to_owned(),
                    });
                }
                let held = self.tasks.is_some() || full;
                let (verb, keys) = match (runs && !full, held) {
                    (true, _) => ("run", RUN_KEYS),
                    (_, true) if others => ("cannot run", HELD_KEYS),
                    (_, true) => ("cannot run", HELD_ALONE_KEYS),
                    _ => ("type", TYPE_KEYS),
                };
                let target = live_target.and_then(|pane| self.pane_label(pane, verb));
                let notice = (live_target.and_then(|pane| self.remote_of_pane(pane)))
                    .map(|remote| format!("The command runs on {}", remote.place()));
                Some(ApprovalPrompt {
                    whole_command: false,
                    target: target.unwrap_or_else(|| "target pane is gone".to_owned()),
                    command: command.clone(),
                    keys,
                    armed: armed && !self.y_waits(id),
                    why,
                    notice,
                })
            }
            // The path was resolved and made safe to show before it was asked.
            ApprovalAsk::Read { path, .. } => Some(ApprovalPrompt {
                whole_command: false,
                target: "send a file's text to the engine".to_owned(),
                command: format!("read {path}"),
                keys: READ_KEYS,
                armed,
                why,
                notice: None,
            }),
            // A worker's read outside its scope: the label names the worker,
            // its kind and `engine>model`, already sanitized.
            ApprovalAsk::WorkerRead { path, label, .. } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(Some(label), "send a file's text to the engine"),
                command: format!("read {path}"),
                keys: READ_KEYS,
                armed,
                why,
                notice: None,
            }),
            // The pattern and the folder were made one clean line when asked.
            ApprovalAsk::Search { pattern, dir, .. } => Some(ApprovalPrompt {
                whole_command: false,
                target: "send matching lines of your files to the engine".to_owned(),
                command: format!("search {pattern} in {dir}"),
                keys: SEARCH_KEYS,
                armed,
                why,
                notice: None,
            }),
            // The path was made one clean line when asked.
            ApprovalAsk::GitDiff { staged, path } => Some(ApprovalPrompt {
                whole_command: false,
                target: "send a diff of your repository to the engine".to_owned(),
                command: format!("git diff{} {path}", if *staged { " --staged" } else { "" }),
                keys: READ_KEYS,
                armed,
                why: None,
                notice: None,
            }),
            // The text is exactly what is sent, already redacted by the host.
            ApprovalAsk::Panes { text } => Some(ApprovalPrompt {
                whole_command: false,
                target: "send what your panes run to the engine".to_owned(),
                command: text.clone(),
                keys: PANES_KEYS,
                armed,
                why: None,
                notice: None,
            }),
            ApprovalAsk::Board { read, .. } => read.as_ref().map(|(name, board)| {
                let plural = if board.tasks == 1 { "" } else { "s" };
                let count = if board.shown < board.tasks {
                    format!("{} of {} tasks", board.shown, board.tasks)
                } else {
                    format!("{} task{plural}", board.tasks)
                };
                ApprovalPrompt {
                    whole_command: false,
                    target: "send the task board to the engine".to_owned(),
                    command: format!(
                        "{name}: {count}: titles, notes, states, branches, \
                         PR numbers, dependencies, live agents"
                    ),
                    keys: PANES_KEYS,
                    armed,
                    why: None,
                    notice: None,
                }
            }),
            // The repository was read from `origin` and checked by the host.
            ApprovalAsk::GithubRead {
                repo,
                what,
                ollama_cloud,
            } => {
                debug_assert!(!repo.is_empty(), "the host names the repository");
                Some(ApprovalPrompt {
                    whole_command: false,
                    target: format!(
                        // The engine first: a long name is cut, never it.
                        "send to {}: GitHub text of {repo}",
                        if *ollama_cloud {
                            "an Ollama cloud model"
                        } else {
                            "the engine"
                        }
                    ),
                    command: what.clone(),
                    keys: PANES_KEYS,
                    armed,
                    why: None,
                    notice: None,
                })
            }
            // The form holds the draft whole; the title is what is named here.
            ApprovalAsk::IssueDraft(draft) => Some(ApprovalPrompt {
                whole_command: false,
                target: format!("draft issue: {}", draft.kind.label()),
                command: draft.title.clone(),
                keys: ISSUE_DRAFT_KEYS,
                armed,
                why,
                notice: None,
            }),
            ApprovalAsk::GithubGrant { repo, .. } => Some(grant_prompt(repo, armed)),
            ApprovalAsk::ResumeRun => Some(resume_prompt(armed)),
            ApprovalAsk::ToolGrant { toggle, folder } => {
                Some(tool_grant_prompt(*toggle, folder, armed))
            }
            ApprovalAsk::DriveGrant { folder } => Some(drive_grant_prompt(folder, armed)),
            // The paths were made one clean line when asked, and the host
            // refused an add whose paths would not show whole.
            ApprovalAsk::GitAdd {
                paths,
                files,
                worker,
                folder,
                ..
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(
                    worker.as_ref().map(|(_, label)| label.as_str()),
                    "stage files in your repository's index",
                ),
                command: match files {
                    Some(n) => format!(
                        "git add {paths} ({n} file{})",
                        if *n == 1 { "" } else { "s" }
                    ),
                    None => format!("git add {paths}"),
                },
                keys: EXTERNAL_KEYS,
                armed,
                why: None,
                notice: folder.clone(),
            }),
            // The host made the folder and the branch one clean line each.
            ApprovalAsk::GitInit {
                folder,
                branch,
                worker,
                dotfiles,
                ..
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(
                    worker.as_ref().map(|(_, label)| label.as_str()),
                    "create a git repository (no hooks)",
                ),
                command: format!(
                    "git init {folder} (branch {branch}{})",
                    if *dotfiles {
                        "; apart from the dotfiles repository in your home"
                    } else {
                        ""
                    }
                ),
                keys: EXTERNAL_KEYS,
                armed,
                why: None,
                notice: None,
            }),
            // Name and email are one clean line each (checked before the ask), shown
            // as labelled values: two `git config --local` writes run, no shell.
            ApprovalAsk::GitIdentity {
                name,
                email,
                folder,
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: "set the commit author in your repository's .git/config".to_owned(),
                command: format!("user.name: {name} | user.email: {email}"),
                keys: EXTERNAL_KEYS,
                armed,
                why: None,
                notice: folder.clone(),
            }),
            // The host made subject and authors one clean line each.
            ApprovalAsk::Reauthor {
                commit,
                subject,
                from,
                to,
                folder,
            } => Some(ApprovalPrompt {
                whole_command: false,
                target:
                    "rewrite the author of your last commit (HEAD; no remote branch here holds it)"
                        .to_owned(),
                command: format!(
                    "{} {subject} | author: {from} -> {to}",
                    commit.get(..7).unwrap_or(commit)
                ),
                keys: EXTERNAL_KEYS,
                armed,
                why: None,
                notice: folder.clone(),
            }),
            // The host made the name and the short commit one clean line each,
            // and a worker's label names the worker first, as for a command.
            ApprovalAsk::GitBranchDelete {
                branch,
                commit,
                unmerged,
                worker,
                folder,
            } => {
                let label = worker.as_ref().map(|(_, label)| label.as_str());
                let (target, notice) = match unmerged {
                    None => (
                        "delete a local branch (git branch -d; git keeps it unless it is merged)",
                        None,
                    ),
                    Some(n) => (
                        "FORCE-delete a local branch that is NOT merged (git branch -D)",
                        Some(format!(
                            "{n} commit{} on it {} on no other branch or remote and can be lost",
                            if *n == 1 { "" } else { "s" },
                            if *n == 1 { "is" } else { "are" }
                        )),
                    ),
                };
                Some(ApprovalPrompt {
                    whole_command: false,
                    target: worker_target(label, target),
                    command: format!("{branch} ({})", commit.get(..7).unwrap_or(commit)),
                    keys: EXTERNAL_KEYS,
                    armed,
                    why: None,
                    notice: match (folder, notice) {
                        (Some(folder), Some(lost)) => Some(with_line(folder.clone(), Some(&lost))),
                        (folder, lost) => folder.clone().or(lost),
                    },
                })
            }
            // The host built the ask from validated parts, and `RemoteAsk::new`
            // refused any text that would not show whole. A worker's label
            // names the worker first, as for a command.
            ApprovalAsk::GitRemote(remote) => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(
                    remote.worker.as_ref().map(|(_, label)| label.as_str()),
                    &remote.target(),
                ),
                command: remote.command(),
                keys: EXTERNAL_KEYS,
                armed,
                why: None,
                notice: remote.notice(),
            }),
            // The program, arguments and folder are what will run, and the host
            // refused text that would not show as it is. The notice is part of
            // what is approved, so the pane must fit it (it is not `why`).
            ApprovalAsk::Exec {
                program,
                args,
                cwd,
                script,
                timeout_secs,
                cloud,
                earlier,
                unprotected,
                worker,
            } => {
                // One logical line per fact, so the folder and the script are
                // rows `fits` checks, not a clipped head. Arguments are quoted
                // where the text alone would read as another argv.
                let words: Vec<String> = std::iter::once(program.as_str())
                    .chain(args.iter().map(String::as_str))
                    .map(display_word)
                    .collect();
                let command = format!("{}\nin {}", words.join(" "), display_word(cwd));
                let command = script_block(command, script.as_deref());
                Some(ApprovalPrompt {
                    whole_command: true,
                    // A worker's names the worker first (D19); a chat's is as it was.
                    target: worker_target(
                        worker.as_ref().map(|(_, label)| label.as_str()),
                        EXEC_TARGET,
                    ),
                    command,
                    keys: EXTERNAL_KEYS,
                    armed,
                    why,
                    notice: Some(with_line(
                        exec_notice(program, args, *timeout_secs, *cloud, earlier.as_deref()),
                        unprotected.as_deref(),
                    )),
                })
            }
            // The line is shown as it is, never quoted or cut: the host
            // refused one with anything that would not show.
            ApprovalAsk::Shell {
                command,
                cwd,
                script,
                timeout_secs,
                cloud,
                earlier,
                unprotected,
                effects,
                non_latin,
                unasked,
            } => {
                // It would have gone alone but for the limit of the turn.
                if unasked.is_some()
                    && chat.approval_mode() == crate::core::ai::config::ApprovalMode::Run
                    && chat.auto_shelled() >= MAX_SHELL_PER_TURN
                {
                    why = Some(SHELL_LIMIT_WHY.to_owned());
                }
                let folder = display_word(cwd);
                Some(ApprovalPrompt {
                    whole_command: true,
                    target: SHELL_TARGET.to_owned(),
                    command: script_block(format!("{command}\nin {folder}"), script.as_deref()),
                    keys: SHELL_KEYS,
                    armed,
                    why,
                    notice: Some(with_line(
                        shell_notice(
                            *timeout_secs,
                            *cloud,
                            earlier.as_deref(),
                            *effects,
                            *non_latin,
                        ),
                        unprotected.as_deref(),
                    )),
                })
            }
            // The review view draws a batch; it has no overlay.
            ApprovalAsk::Batch(_)
            | ApprovalAsk::Commit(_)
            | ApprovalAsk::GithubWrite(_)
            | ApprovalAsk::Screen { .. } => None,
            // The app answers a note on its own: no overlay.
            ApprovalAsk::MemoryNote(_) => None,
            // The label and the change were made one clean line when asked.
            ApprovalAsk::Consent { label, change, .. } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(Some(label), "review this high-risk change first?"),
                command: change.clone(),
                keys: CONSENT_KEYS,
                armed,
                why: None,
                notice: None,
            }),
            // The text was made one clean line when asked.
            ApprovalAsk::JudgeConsent { text, .. } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(None, "judge this run's changes?"),
                command: text.clone(),
                keys: JUDGE_KEYS,
                armed,
                why: None,
                notice: Some("judges read the staged change; none approves it".to_owned()),
            }),
            // Paths and label were made one clean line when asked.
            ApprovalAsk::Limit {
                label,
                over,
                outside,
                ..
            } if over.is_empty() => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(Some(label), "write files outside the brief?"),
                command: limit_text(over, outside),
                keys: OUTSIDE_KEYS,
                armed,
                why: None,
                notice: Some("declining discards the staged batch".to_owned()),
            }),
            ApprovalAsk::Limit {
                label,
                over,
                outside,
                ..
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: worker_target(Some(label), "line limit?"),
                command: limit_text(over, outside),
                keys: LIMIT_KEYS,
                armed,
                why: None,
                notice: Some(format!(
                    "the limit is {} counted lines in one file; split discards the staged batch",
                    crate::core::ai::orchestra::limit::LIMIT
                )),
            }),
            ApprovalAsk::Folder {
                from,
                to,
                note,
                checking,
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: "Change folder?".to_owned(),
                command: if *checking {
                    format!("checking {}…", sanitize::visible(&to.to_string_lossy()))
                } else {
                    format!("{from} -> {}", sanitize::visible(&to.to_string_lossy()))
                },
                keys: if *checking {
                    FOLDER_CHECKING_KEYS
                } else {
                    FOLDER_KEYS
                },
                armed,
                why: None,
                notice: note.clone(),
            }),
            // Server, tool and arguments are sanitized and capped when the ask
            // is made; `y` approves exactly this.
            ApprovalAsk::External {
                server, tool, args, ..
            } => Some(ApprovalPrompt {
                whole_command: false,
                target: format!("call a tool of the MCP server {server}"),
                command: format!("{server} {tool} {args}"),
                keys: EXTERNAL_KEYS,
                armed,
                // Set only for a blocked conversation (design D32).
                why,
                notice: None,
            }),
        }
    }

    /// Whether a chat could ask for a command or has one waiting, so where
    /// the panes are must be read before the next event.
    pub fn watches_remotes(&self) -> bool {
        (self.panes.values().filter_map(PaneState::chat_state))
            .any(|chat| chat.phase() != Phase::Idle || chat.approvals().pending().is_some())
    }

    /// The other machine `pane` is on, if any.
    pub(super) fn remote_of_pane(&self, pane: PaneId) -> Option<&Remote> {
        self.panes.get(&pane)?.pty()?.remote.as_ref()
    }

    /// Keeps where `pane` is. A question of a command aimed at it arms again,
    /// so a `y` meant for what it said before is not taken.
    pub(super) fn on_remote(&mut self, pane: PaneId, remote: Option<Remote>) -> Vec<Effect> {
        let Some(pty) = self.panes.get_mut(&pane).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        if pty.remote == remote {
            return Vec::new();
        }
        pty.remote = remote;
        let armed = (self.clock)() + ASK_ARM_DELAY;
        for state in self.panes.values_mut() {
            let Some(chat) = state.chat_mut() else {
                continue;
            };
            let asks_run = chat.run_target() == Some(pane)
                && (chat.approvals().pending())
                    .is_some_and(|p| matches!(p.ask(), ApprovalAsk::Run { .. }));
            if asks_run {
                chat.set_armed_at(Some(armed));
            }
        }
        self.dirty = true;
        Vec::new()
    }

    /// `<verb> in pane N (<cwd>)` for a shell pane, with `run` when `y`
    /// presses Enter, `type` when it only types and else `cannot run`; `None`
    /// when it is not one. The cwd is cleaned: it is text from the shell. A
    /// pane on another machine names it instead of a cwd of this one.
    fn pane_label(&self, pane: PaneId, verb: &str) -> Option<String> {
        let number = self.pane_number(pane);
        let state = self.panes.get(&pane).filter(|s| s.pty().is_some())?;
        if let Some(remote) = self.remote_of_pane(pane) {
            return Some(format!("{verb} in pane {number} (on {remote})"));
        }
        Some(match state.effective_cwd() {
            Some(cwd) => format!(
                "{verb} in pane {number} ({})",
                sanitize::visible(&self.home_label(cwd))
            ),
            None => format!("{verb} in pane {number}"),
        })
    }
}

/// What a limit ask lists: each file with its counted lines, then the files
/// outside the brief.
fn limit_text(over: &[LimitFile], outside: &[String]) -> String {
    let mut parts: Vec<String> = over
        .iter()
        .map(|file| {
            if file.every_line {
                format!("{}: {} lines, every line counted", file.path, file.lines)
            } else {
                format!("{}: {} counted lines", file.path, file.lines)
            }
        })
        .collect();
    if !outside.is_empty() {
        parts.push(format!("outside the brief: {}", outside.join(", ")));
    }
    parts.join("; ")
}

/// `head` with the script lines of a command below it.
fn script_block(mut head: String, script: Option<&str>) -> String {
    for line in script.iter().flat_map(|text| text.split('\n')) {
        // A line lazarobox wrote itself is not one of the project's scripts.
        match line.strip_prefix(NOTE_MARK) {
            Some(note) => {
                head.push('\n');
                head.push_str(note);
            }
            None => {
                head.push_str("\nscript ");
                head.push_str(line);
            }
        }
    }
    head
}

/// The first line of an ask's prompt: `what`, after `worker <label>: ` when a
/// worker asks. The label is already one clean line.
fn worker_target(label: Option<&str>, what: &str) -> String {
    match label {
        Some(label) => format!("worker {label}: {what}"),
        None => what.to_owned(),
    }
}

/// `word` as a shell would need it written to be one word, for display only:
/// quoted when it is empty or has a space, a quote or another character a
/// shell reads. Nothing is run through a shell.
fn display_word(word: &str) -> String {
    let plain = !word.is_empty()
        && !word
            .chars()
            .any(|c| c.is_whitespace() || "'\"\\$`;|&<>()*?#~{}![]^".contains(c));
    if plain {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}
