//! The live chat pane: opening it, its key table, yank, scrolling and the
//! engine check before a send.

use super::run_view::CLOSE_FIRST;
use super::*;
use crate::core::ai::chat::{
    SendOutcome,
    adapters::tools_reserve_tokens,
    composer::COMPOSER_CAP,
    engine::{Availability, Tools, availability_under, tools_for},
    folder::{Command, Purpose, parse_command},
    guidance::guidance,
    memory::MemBadge,
    prompts::Resolved,
    streams::StreamInfo,
    usage_view::{Billing, today_segment},
    yank,
};
use crate::core::ai::{
    agents::AgentState, config::ToolToggle, orchestra::event::Continuation, window::ollama_num_ctx,
};
use crate::core::menu::managed_edits;

/// What the last store answer said about the local day: the status segment's
/// figures. They come from the store thread, so drawing never reads SQLite.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct UsageToday {
    pub(super) tokens: Option<u64>,
    /// Dollars the engines reported today, per engine.
    pub(super) cost: Vec<(String, u64)>,
    /// The wall-clock second they stop being today's (the next local midnight).
    pub(super) until: i64,
}

/// The day thresholds that show a note (usage limits).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum DayNote {
    Tokens,
    Spend,
}

/// Millionths of a dollar the engines in `per-token` mode reported; none for
/// subscription and local engines, which never count toward a limit.
pub(super) fn per_token_spend(
    usage: &crate::core::ai::config::UsageConfig,
    cost: &[(String, u64)],
) -> Option<u64> {
    cost.iter()
        .filter(|(engine, _)| usage.billing(engine) == Some(Billing::PerToken))
        .map(|(_, micros)| *micros)
        .reduce(u64::saturating_add)
        .filter(|micros| *micros > 0)
}

/// A read in flight that nobody answers is given up on after this long.
const READ_TIMEOUT_SECS: i64 = 30;
/// A failed read, or an answer already out of date, waits this long.
const READ_RETRY_SECS: i64 = 60;
/// A wall clock that moves by more than this between two events was set.
const CLOCK_JUMP_SECS: i64 = 3600;

/// The bookkeeping of the reads of today's figures, in wall-clock seconds.
#[derive(Default)]
pub(super) struct UsageRead {
    /// When the read in flight was asked.
    pending_since: Option<i64>,
    /// No new read is asked before this second.
    next: i64,
    /// The wall clock at the last event, to notice a jump.
    seen: Option<i64>,
    /// The last read failed.
    failed: bool,
    /// The `Usage not read` notice was shown since the last good read.
    told: bool,
}

impl UsageRead {
    /// An answer to a read arrived: `until` is the end of the day it read.
    pub(super) fn answered(&mut self, now: i64, until: Option<i64>, failed: bool) {
        self.pending_since = None;
        self.failed = failed;
        if failed {
            self.next = now.saturating_add(READ_RETRY_SECS);
        } else if let Some(until) = until {
            self.told = false;
            // An end already past (a zone with no midnight that day) is not
            // read again at once.
            self.next = if until > now {
                until
            } else {
                now.saturating_add(READ_RETRY_SECS)
            };
        }
    }

    /// Whether the notice is still to be told, marking it told.
    pub(super) fn tell(&mut self) -> bool {
        !std::mem::replace(&mut self.told, true)
    }

    /// Whether a read is due at `now` (and `wanted`), marking it asked. The
    /// clock is watched either way.
    fn due(&mut self, now: i64, wanted: bool) -> bool {
        let jumped = self.seen.is_some_and(|s| (now - s).abs() > CLOCK_JUMP_SECS);
        self.seen = Some(now);
        if jumped {
            self.next = 0;
        }
        if let Some(since) = self.pending_since {
            if (now - since).abs() < READ_TIMEOUT_SECS {
                return false;
            }
            self.pending_since = None;
        }
        if !wanted || now < self.next {
            return false;
        }
        self.pending_since = Some(now);
        true
    }
}
/// Alt and Ctrl together.
const ALT_CONTROL: KeyModifiers = KeyModifiers::ALT.union(KeyModifiers::CONTROL);

/// Two keys closer together than this were not both pressed by hand.
const PASTE_GAP: std::time::Duration = std::time::Duration::from_millis(10);

impl App {
    /// `Prefix c`: a chat pane as a right split of the focused pane, opened
    /// from that pane's cwd. A split the layout refuses opens nothing. An
    /// opened chat asks for one engine detection (single flight).
    pub(super) fn open_chat_pane(&mut self) -> Vec<Effect> {
        let origin = self.focused_state().effective_cwd().map(Path::to_path_buf);
        self.open_chat_in(origin, false)
    }

    /// A chat whose folder is `origin`, as a right split or, with `new_tab`,
    /// as a tab of its own. The folder is probed before anything else starts.
    pub(super) fn open_chat_in(&mut self, origin: Option<PathBuf>, new_tab: bool) -> Vec<Effect> {
        let before = self.panes.len();
        let chat = Box::new(self.new_chat_state(origin.clone()));
        let mut effects = match new_tab {
            true => self.new_tab_with(NewPane::Chat(chat)),
            false => self.split_with(Axis::X, NewPane::Chat(chat)),
        };
        if self.panes.len() > before {
            effects.extend(self.request_detection());
            // Detection needs no folder. The rest waits until the folder is
            // settled: a broad or unknown one asks the user first.
            let pane = self.tab().focus;
            self.opening.insert(pane);
            match origin {
                Some(path) => effects.push(Effect::ProbeFolder {
                    pane,
                    path,
                    purpose: Purpose::Open,
                }),
                None => effects.extend(self.open_folder_picker(pane, None)),
            }
        }
        effects
    }

    /// Whether the focused pane is a chat.
    pub fn focused_is_chat(&self) -> bool {
        self.focused_state().chat_state().is_some()
    }

    /// Whether any chat pane, in any tab, has a stream running. The runtime
    /// keeps the animation tick armed exactly while this holds. An open task
    /// board also animates while any agent works, for the spinner of its tile,
    /// while a number typed on it waits for its next digit, and while an agent
    /// blinks.
    pub fn animating(&self) -> bool {
        self.working() || self.blinks()
    }

    /// Whether something moves at every step.
    fn working(&self) -> bool {
        let streams = self
            .panes
            .values()
            .filter_map(PaneState::chat_state)
            .any(|chat| chat.stream_phase().is_some());
        streams
            || self.board().is_some_and(Board::typing_number)
            || (self.tasks.is_some()
                && self
                    .agent_states()
                    .iter()
                    .any(|(_, state)| *state == AgentState::Working))
    }

    /// The running streams of every chat pane in every tab.
    pub fn streams(&self) -> Vec<StreamInfo> {
        self.panes
            .iter()
            .filter_map(|(&pane, state)| {
                let chat = state.chat_state()?;
                Some(StreamInfo {
                    pane,
                    started: chat.stream_started()?,
                    phase: chat.stream_phase()?,
                    model: chat.stream_model().to_owned(),
                })
            })
            .collect()
    }

    /// The memory badge for the statusline: only over a focused chat with
    /// memory active.
    pub fn status_memory(&self) -> Option<MemBadge> {
        if !self.ai.memory.active() {
            return None;
        }
        self.focused_state().chat_state().map(ChatState::mem_badge)
    }

    /// The usage segment for the statusline (` · today: 1234 tok`): only over
    /// a focused chat, with the setting on, and once the store has answered.
    /// Dollars are the spend of the engines in `per-token` mode.
    pub fn status_usage(&self) -> Option<String> {
        let usage = self.ai.usage();
        if !usage.statusline() {
            return None;
        }
        self.focused_state().chat_state()?;
        // Yesterday's figure is never shown; when the read that would replace
        // it failed, the segment says it does not know.
        let Some(today) = self
            .usage_today
            .as_ref()
            .filter(|today| (self.wall)() < today.until)
        else {
            return self.usage_read.failed.then(|| "today: ?".to_owned());
        };
        Some(today_segment(
            today.tokens,
            per_token_spend(usage, &today.cost),
        ))
    }

    /// Asks the store thread for today's figures when they are missing or no
    /// longer today's: the first time a chat is focused with history on, and
    /// again after the local midnight. One read at a time, and a failed one
    /// waits a minute. Nothing here touches SQLite.
    pub(super) fn usage_read_effects(&mut self) -> Vec<Effect> {
        let now = (self.wall)();
        let focus = self.tab().focus;
        let wanted = self.history
            && self.ai.usage().statusline()
            && self
                .panes
                .get(&focus)
                .and_then(PaneState::chat_state)
                .is_some();
        if !self.usage_read.due(now, wanted) {
            return Vec::new();
        }
        vec![Effect::Store(StoreCmd::UsageToday { pane: focus })]
    }

    /// How full the focused chat's context was at its last send, in percent.
    pub fn status_context(&self) -> Option<u8> {
        let focus = self.tab().focus;
        let Availability::Ready { engine, model } = self.chat_availability(focus).adopted() else {
            return None;
        };
        self.focused_state()
            .chat_state()
            .and_then(|chat| chat.context_percent(&engine, model.as_deref()))
    }

    /// The animation frame the indicator is drawn at.
    pub fn anim_frame(&self) -> usize {
        self.anim_frame
    }

    /// The injected clock, for the indicator's elapsed time.
    pub fn now(&self) -> Instant {
        (self.clock)()
    }

    /// An animation step: the frame advances and the screen is redrawn, but
    /// only while a stream runs (a late tick after the last one ended is
    /// dropped). What blinks is redrawn twice a second.
    pub(super) fn on_anim_tick(&mut self) -> Vec<Effect> {
        self.dirty |= self.step_blink();
        if self.working() {
            self.anim_frame = self.anim_frame.wrapping_add(1);
            self.dirty = true;
        }
        match self.expire_number() {
            true => self.offer_next(),
            false => Vec::new(),
        }
    }

    /// Whether chat `id` gives its keys, Enter included, to the folder or a
    /// worker's transcript instead of the composer: the cases `on_chat_key`
    /// answers before it reaches the composer, but for an approval. A send
    /// from the task board must wait for them too, so it asks this.
    pub(super) fn chat_enter_taken(&self, id: PaneId) -> bool {
        self.picker_open(id)
            || self.folder_pending(id)
            || self.run_view_open(id)
            || (self.panes.get(&id).and_then(PaneState::chat_state))
                .is_some_and(|chat| chat.orch_picker().is_some())
    }

    /// A key in TERMINAL with a chat pane focused. Nothing here reaches a
    /// PTY, and a key the table does not list is swallowed. `repeat` marks a
    /// held key, a Repeat or the same key again within the hold window (see
    /// `Hold`): it keeps editing and scrolling but never sends, cancels,
    /// yanks, toggles, saves or answers. Ctrl+H is Backspace in every field.
    pub(super) fn on_chat_key(&mut self, key: KeyEvent, repeat: bool) -> Vec<Effect> {
        let key = backspace_alias(key);
        let id = self.tab().focus;
        // A pending approval takes every key first.
        if self.has_approval(id) {
            return self.on_approval_key(id, key, repeat);
        }
        // A key typed for another agent may still be on its way.
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self.just_opened() && self.offers_something(id) && !ctrl {
            self.ignored_key(&key, super::run::JUST_OPENED);
            return Vec::new();
        }
        // The folder comes first: the picker takes every key, and a chat
        // still probing its folder takes none.
        if self.picker_open(id) {
            return self.on_picker_key(id, &key, repeat);
        }
        if self.folder_pending(id) {
            self.say_opening(id);
            return Vec::new();
        }
        // A worker's transcript is the whole conversation view: it takes the
        // keys the offer, the notice and the alert would (they are hidden).
        if self.run_view_open(id) {
            return self.on_run_view_key(id, &key, repeat);
        }
        // The `engram serve` question, when it is on screen, takes the key. It
        // is drawn in the conversation view only, so a list does not give up
        // its keys to a question it hides. A held key never answers it.
        let offered = if repeat {
            KeyEvent {
                kind: KeyEventKind::Repeat,
                ..key
            }
        } else {
            key
        };
        if !self.memory_view_open(id)
            && !self.tag_editor_open(id)
            && !self.list_open(id)
            && !self.cost_open(id)
            && !self.applied_open(id)
            && let Some(effects) = self
                .answer_note_question(id, offered)
                .or_else(|| self.answer_server_offer(offered))
        {
            return effects;
        }
        // The provider notice of the orchestrator, likewise, and only while
        // the composer is empty: a key typed into a message never answers it.
        if !self.memory_view_open(id)
            && !self.tag_editor_open(id)
            && !self.list_open(id)
            && let Some(effects) = self.answer_orch_notice(id, &key, repeat)
        {
            return effects;
        }
        let mods = key.modifiers;
        let plain = mods - KeyModifiers::SHIFT == KeyModifiers::NONE;
        // The failure alert of the pane's run, in the conversation view only:
        // after the debounce, so a held Esc answers it once.
        if !self.memory_view_open(id)
            && !self.tag_editor_open(id)
            && !self.note_editor_open(id)
            && !self.summary_draft_open(id)
            && !self.list_open(id)
            && let Some(effects) = self.answer_orch_alert(id, &key, repeat)
        {
            return effects;
        }
        // The gates line, then the delegate line, in the conversation view
        // only, after the notice and the alert (D24): one meaning for Enter at
        // a time. A pending override hides the delegate line.
        if !self.memory_view_open(id)
            && !self.tag_editor_open(id)
            && !self.note_editor_open(id)
            && !self.summary_draft_open(id)
            && !self.list_open(id)
            && !self.cost_open(id)
            && !self.applied_open(id)
            && let Some(effects) = self
                .answer_close(id, &key, repeat)
                .or_else(|| self.answer_gates_off(id, &key, repeat))
        {
            return effects;
        }
        if !self.memory_view_open(id)
            && !self.tag_editor_open(id)
            && !self.note_editor_open(id)
            && !self.summary_draft_open(id)
            && !self.list_open(id)
            && !self.cost_open(id)
            && !self.applied_open(id)
            && let Some(effects) = self.answer_delegate(id, &key, repeat)
        {
            return effects;
        }
        // The tag editor is drawn first, so it takes the keys first.
        if self.tag_editor_open(id) {
            return self.on_tag_key(id, &key, repeat);
        }
        if self.note_editor_open(id) {
            let effects = self.on_note_key(id, &key, repeat);
            return self.with_waiting_sends(effects);
        }
        if self.summary_draft_open(id) {
            let effects = self.on_summary_key(id, &key, repeat);
            return self.with_waiting_sends(effects);
        }
        if self.list_open(id) {
            return self.on_list_key(id, &key, repeat);
        }
        if self.cost_open(id) {
            return self.on_cost_key(id, &key);
        }
        if self.memory_panel_open(id) {
            return self.on_memory_key(id, &key);
        }
        if self.applied_open(id) {
            return self.on_applied_key(id, &key, repeat);
        }
        let one_shot = |effects: fn(&mut App, PaneId) -> Vec<Effect>, app: &mut App| {
            if repeat { Vec::new() } else { effects(app, id) }
        };
        match (key.code, mods) {
            (KeyCode::Enter, KeyModifiers::NONE) => {
                let rushed = self.key_rushed();
                if rushed && let Some(chat) = self.focused_state_mut().chat_mut() {
                    chat.composer_mut().taint();
                }
                one_shot(App::chat_submit, self)
            }
            (KeyCode::Char('c'), KeyModifiers::CONTROL) => one_shot(App::chat_ctrl_c, self),
            (KeyCode::Esc, KeyModifiers::NONE) => one_shot(App::chat_cancel_key, self),
            (KeyCode::Down, KeyModifiers::ALT) => {
                one_shot(|app, id| app.select_worker(id, true), self)
            }
            (KeyCode::Up, KeyModifiers::ALT) => {
                one_shot(|app, id| app.select_worker(id, false), self)
            }
            (KeyCode::Up, KeyModifiers::NONE) => one_shot(App::chat_unqueue, self),
            (KeyCode::Char('y'), KeyModifiers::CONTROL) => {
                one_shot(|app, _| app.chat_yank(false), self)
            }
            (KeyCode::Char('b'), KeyModifiers::CONTROL) => {
                one_shot(|app, _| app.chat_yank(true), self)
            }
            (KeyCode::Char('r'), KeyModifiers::CONTROL) => {
                one_shot(|app, _| app.chat_toggle_reasoning(), self)
            }
            (KeyCode::Char('g'), KeyModifiers::CONTROL) => one_shot(App::chat_review_orphan, self),
            (KeyCode::Char('o'), KeyModifiers::CONTROL) => one_shot(App::chat_toggle_orch, self),
            (KeyCode::PageUp, KeyModifiers::NONE) => self.chat_page(true),
            (KeyCode::PageDown, KeyModifiers::NONE) => self.chat_page(false),
            // Alt+Ctrl+J is what crossterm reports for ESC LF, how zutty sends
            // Alt+Enter once modifyOtherKeys is off.
            (KeyCode::Enter, KeyModifiers::ALT)
            | (KeyCode::Char('j'), KeyModifiers::CONTROL)
            | (KeyCode::Char('j'), ALT_CONTROL) => {
                let rushed = self.key_rushed();
                self.edit_composer(|c| {
                    c.newline();
                    if rushed {
                        c.taint();
                    }
                })
            }
            (KeyCode::Tab, KeyModifiers::NONE) => one_shot(App::cd_complete, self),
            (KeyCode::Char('u'), KeyModifiers::CONTROL) => self.edit_composer(|c| c.clear()),
            (KeyCode::Char(ch), _) if plain => {
                let rushed = self.key_rushed();
                self.edit_composer(|c| {
                    c.insert(ch);
                    if rushed {
                        c.taint();
                    }
                })
            }
            (KeyCode::Backspace, _) if plain => self.edit_composer(|c| c.backspace()),
            (KeyCode::Delete, _) if plain => self.edit_composer(|c| c.delete()),
            (KeyCode::Left, _) if plain => self.edit_composer(|c| c.left()),
            (KeyCode::Right, _) if plain => self.edit_composer(|c| c.right()),
            (KeyCode::Home, _) if plain => self.edit_composer(|c| c.home()),
            (KeyCode::End, _) if plain => self.edit_composer(|c| c.end()),
            _ => Vec::new(),
        }
    }

    /// A paste into the focused chat's composer.
    pub(super) fn chat_paste(&mut self, text: &str) {
        let id = self.tab().focus;
        // A paste never answers an approval and never lands in the composer
        // while one waits.
        if self.has_approval(id) {
            self.notify_unless_busy(true, super::run::ANSWER_FIRST);
            return;
        }
        if self.picker_open(id) {
            self.picker_paste(id, text);
            return;
        }
        // The composer is hidden under a worker's transcript.
        if self.run_view_open(id) {
            self.notice = Some(CLOSE_FIRST.to_owned());
            return;
        }
        // A chat that waits for its folder takes no text either.
        if self.folder_pending(id) {
            self.say_opening(id);
            return;
        }
        if self.tag_editor_open(id) {
            self.tag_paste(id, text);
            return;
        }
        // The list and the cost view take keys only: a paste is not one.
        if self.memory_panel_open(id) {
            self.memory_paste(id, text);
            return;
        }
        if self.list_open(id) || self.cost_open(id) || self.applied_open(id) {
            return;
        }
        if self.note_editor_open(id) {
            self.note_paste(id, text);
            return;
        }
        if self.summary_draft_open(id) {
            self.summary_paste(id, text);
            return;
        }
        if let Some(chat) = self.focused_state_mut().chat_mut() {
            chat.composer_mut().paste(text);
            self.dirty = true;
            self.drop_parked_send(id);
        }
    }

    /// A parked send is the text as it was at Enter: editing the composer
    /// afterwards, or cancelling, drops it. The text stays in the composer.
    pub(super) fn drop_parked_send(&mut self, id: PaneId) {
        self.waiting_sends.retain(|(pane, _)| *pane != id);
    }

    /// Whether this key came too soon after the one before to be a hand's:
    /// a terminal that does not mark a paste sends it as keys.
    pub(super) fn key_rushed(&mut self) -> bool {
        let now = (self.clock)();
        let last = self.last_text_key.replace(now);
        last.is_some_and(|last| now.duration_since(last) < PASTE_GAP)
    }

    fn edit_composer(
        &mut self,
        edit: impl FnOnce(&mut crate::core::ai::chat::composer::Composer),
    ) -> Vec<Effect> {
        let id = self.tab().focus;
        if let Some(chat) = self.focused_state_mut().chat_mut() {
            let before = chat.composer().text();
            edit(chat.composer_mut());
            if chat.composer().text() != before {
                self.drop_parked_send(id);
            }
        }
        Vec::new()
    }

    /// The engine the `chat` task resolves to right now.
    pub(super) fn chat_availability(&self, id: PaneId) -> Availability {
        availability_under(
            Task::Chat,
            &self.ai,
            &self.run_rule(id),
            self.engines.as_ref(),
            self.jail,
        )
    }

    /// What a chat pane shows instead of a ready composer, when the engine
    /// cannot be used. `None` while it is ready or the pane is busy.
    pub fn chat_guidance(&self, id: PaneId) -> Option<String> {
        let chat = self.panes.get(&id)?.chat_state()?;
        // Everything a key would answer is on screen, in the order the keys
        // answer: the `engram serve` offer, then the run's notice and alert,
        // whatever the phase.
        // The model waits for this one: it comes before everything else.
        if let Some(question) = self.note_question_prompt(id) {
            return Some(question);
        }
        match (self.server_offer_prompt(id), self.orch_guidance(id)) {
            (Some(offer), Some(orch)) => return Some(format!("{offer} | {orch}")),
            (Some(text), None) | (None, Some(text)) => return Some(text),
            (None, None) => {}
        }
        if chat.phase() != Phase::Idle {
            return None;
        }
        if let Some(star) = self.star_prompt(id) {
            return Some(star.to_owned());
        }
        self.orch_refusal(id)
            .or_else(|| guidance(&self.turn_availability(id).adopted()))
            .or_else(|| self.trust_prompt(id))
            .or_else(|| self.delegate_line(id))
            .or_else(|| self.board_chat_line(id))
            .or_else(|| self.toggle_hint(id))
    }

    /// `/feedback`: clears the composer and opens the Feedback form with
    /// `words`. Nothing leaves before the Ctrl+S of the form.
    fn feedback_submit(&mut self, id: PaneId, words: &str) -> Vec<Effect> {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().clear();
        }
        let effects = self.open_menu();
        if let Some(menu) = self.menu.as_mut() {
            menu.open_feedback(words);
        }
        self.dirty = true;
        effects
    }

    /// Enter: sends the composer text to the engine, checked again now. With
    /// the first detection still running the send waits for its result.
    pub(super) fn chat_submit(&mut self, id: PaneId) -> Vec<Effect> {
        let availability = self.turn_availability(id);
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let mut text = chat.composer().text();
        // `/cd` is the user's own command: it never reaches the engine, and
        // works whatever the engine state.
        match parse_command(&text) {
            Command::Cd(arg) => return self.cd_submit(id, &arg),
            Command::Agents => return self.agents_submit(id),
            Command::AgentsArgs => {
                self.agents_refused(id);
                return Vec::new();
            }
            Command::Tasks => return self.tasks_submit(id),
            Command::TasksArgs => {
                self.tasks_refused(id);
                return Vec::new();
            }
            Command::Cost => return self.cost_submit(id),
            Command::CostArgs => {
                self.cost_refused(id);
                return Vec::new();
            }
            Command::Applied => return self.applied_submit(id),
            Command::AppliedArgs => {
                self.applied_refused(id);
                return Vec::new();
            }
            Command::Github => return self.github_submit(id),
            Command::GithubArgs => {
                self.github_refused(id);
                return Vec::new();
            }
            Command::Write => return self.write_submit(id),
            Command::WriteArgs => {
                self.grant_refused(id, ToolToggle::Write);
                return Vec::new();
            }
            Command::Exec => return self.exec_submit(id),
            Command::ExecArgs => {
                self.grant_refused(id, ToolToggle::Exec);
                return Vec::new();
            }
            Command::Memory(arg) => return self.memory_submit(id, arg),
            Command::Feedback(words) => return self.feedback_submit(id, &words),
            Command::Escaped(unescaped) => text = unescaped,
            Command::Plain => {}
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // While a turn runs the text waits in the queue and goes when the
        // turn ends (chat-turn-input). A summary that holds the stream slot
        // is not a turn of the conversation: the send is refused as before.
        if chat.phase() != Phase::Idle && !chat.summarizing() {
            // The queue never holds more than the message box can take back.
            if !text.trim().is_empty() && chat.queued_chars_with(text.trim_end()) > COMPOSER_CAP {
                chat.push_system_once(QUEUE_FULL);
                self.dirty = true;
                return Vec::new();
            }
            if chat.queue(&text) {
                chat.composer_mut().clear();
                self.dirty = true;
            }
            return self.queue_notes(id).into_iter().collect();
        }
        if availability == Availability::Checking || chat.prompt().is_none() || chat.repo_gate() {
            if !text.trim().is_empty() {
                self.drop_parked_send(id);
                self.waiting_sends.push((id, text));
            }
            return Vec::new();
        }
        // A folder that had no repository may have one now: the send waits
        // for the look, off the UI thread (#1085).
        if let Some(look) = self.check_repo_before_send(id, &text) {
            return vec![look];
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // A live run's hint covers the engine guidance on screen: a refusal by
        // local only says so in the transcript, the composer keeps its text.
        if chat.orch_run().is_some()
            && let Availability::LocalOnly { .. } = &availability
            && let Some(line) = guidance(&availability)
        {
            chat.push_system_once(&line);
            self.dirty = true;
            return Vec::new();
        }
        self.send_text(id, &text, &availability)
    }

    /// Sends `text` from pane `id` and clears its composer when it went.
    /// Nothing goes before the conversation's prompt is prepared.
    pub(super) fn send_text(
        &mut self,
        id: PaneId,
        text: &str,
        availability: &Availability,
    ) -> Vec<Effect> {
        // A run that waits for the user's reply takes it as its next turn (W3,
        // option B): the reply attaches to it instead of starting a new run.
        let waiting = (self.orchestrating(id))
            .then(|| self.panes.get(&id)?.chat_state()?.waiting_run())
            .flatten();
        let effects = self.send_with(id, text, availability, waiting);
        if waiting.is_some()
            && !effects.is_empty()
            && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
        {
            chat.composer_mut().clear();
            chat.set_waiting_run(None);
        }
        effects
    }

    /// Tells on the status line, once per model, that `model` has no known
    /// window and characters rule its turns. The model counts as told only
    /// when the line is really set, and a notice already showing is never
    /// replaced: the next send tries again.
    pub(super) fn announce_unknown_window(&mut self, model: String) {
        if self.notice.is_none() && self.unknown_windows.insert(model.clone()) {
            self.notice = Some(format!("window unknown for {model}: 12k chars"));
        }
    }

    /// `send_text`, or with `attach` the continuation turn of that open run
    /// (S4): the composer holds the user's own draft, so it is left alone.
    pub(super) fn send_with(
        &mut self,
        id: PaneId,
        text: &str,
        availability: &Availability,
        attach: Option<RunId>,
    ) -> Vec<Effect> {
        // An adoptable model counts as ready for the turn; it is adopted below,
        // once the turn is accepted.
        let asked = availability;
        let adopted_view = asked.adopted();
        let availability = &adopted_view;
        // An orchestrator turn that could not offer its tools does not go;
        // the pane shows why.
        if self.orch_refusal(id).is_some() {
            return Vec::new();
        }
        // A named loadout that is gone: the turn does not go, and the pane
        // says why.
        if let Some(line) = self.loadout_refusal(id) {
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.push_system_line(line);
            }
            self.dirty = true;
            return Vec::new();
        }
        // Memory off means no engram text leaves, whatever the chat holds.
        if !self.ai.memory.active() {
            self.forget_memory(id);
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // Local memory off means no note leaves either.
        if !self.ai.memory.local {
            chat.set_local(None, Vec::new());
        }
        let Some(system) = chat.prompt().map(str::to_owned) else {
            return Vec::new();
        };
        // The engine's own window sizes the turn; unknown keeps the char caps.
        // For Ollama it is the `num_ctx` the request carries: the model's
        // window held to the user's cap, through the function the runtime
        // stamps the body with.
        let cap = self.ai.ollama_options().num_ctx_cap;
        let mut unknown = None;
        let window = match availability {
            Availability::Ready { engine, model } if engine == "ollama" => {
                let max = model
                    .as_deref()
                    .and_then(|m| self.engines.as_ref()?.model_window(engine, m));
                if max.is_none() {
                    unknown = model.clone();
                }
                ollama_num_ctx(max, cap)
            }
            Availability::Ready { engine, .. } => {
                self.engines.as_ref().and_then(|d| d.window(engine))
            }
            _ => None,
        };
        // A coordinator is sent its own toolset: the budget pays for that one.
        let families = if self.orchestrating(id) {
            self.coordinator_families(id)
        } else {
            self.offered_families(id)
        };
        let now = self.now();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        chat.set_window(window);
        // The tool block and schemas weigh on the budget only when the turn
        // offers them, for the families it offers.
        let tools = match availability {
            Availability::Ready { engine, .. } => {
                tools_for(engine, self.ai.tools_enabled(), None, self.tool_engines) != Tools::Off
            }
            _ => false,
        };
        // The external tools weigh what the runtime reported for the last
        // turn (#556); a turn without tools stops their servers.
        if tools {
            let external = chat.external_tools_tokens();
            chat.set_tools_reserve(tools_reserve_tokens(families) + external);
        } else {
            chat.forget_external_tools();
            chat.set_tools_reserve(0);
        }
        // Read before the box is cleared: what was queued or restored is not
        // the box's own text, or was put back there.
        let by_key = chat.composer().typed() && chat.composer().text() == text;
        match chat.send_at(text, availability, &system, now) {
            SendOutcome::Sent { turn, mut request } => {
                // Whatever started this turn, no `y` lifts the block in it.
                self.withdraw_resume_confirm(id);
                let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
                    return Vec::new();
                };
                if attach.is_none() {
                    chat.composer_mut().clear();
                }
                if !self.resume_sending {
                    self.stop_following(id, true);
                }
                if let Some(model) = unknown {
                    self.announce_unknown_window(model);
                }
                self.offer_tools(id, &mut request);
                // Never a coordinator's, nor while the block holds.
                if by_key && !request.shell_blocked && !self.orchestrating(id) {
                    request.typed = vec![text.to_owned()];
                }
                self.hide_server_offer(id);
                // A selected model that names one local GGUF: the config
                // keeps it and the server starts, before the engine is asked.
                // Only the engine that answers this send: the orchestrator
                // starts it for a llamacpp coordinator, never for a worker.
                let mut effects = self.adopt_for(asked);
                // The conversation is saved before the engine starts.
                effects.extend(self.store_effects(id));
                effects.extend(self.stop_digests_on(id, &request.engine));
                let effect = self.turn_effect(id, turn, *request, attach);
                self.arm_feedback_hint(id, turn, &effect);
                effects.push(effect);
                effects
            }
            SendOutcome::Refused => Vec::new(),
        }
    }

    /// The shared adoption step. A run a user starts on an unmanaged llamacpp
    /// whose selected model names exactly one local GGUF
    /// ([`Availability::Adoptable`]) adopts it as a menu pick would: the
    /// config keeps `managed = true` and the model, the server starts and the
    /// notice says so. The effects go before the run's own. Nothing for any
    /// other availability, nor when a server is already managed (it serves
    /// one model).
    pub(super) fn adopt_for(&mut self, availability: &Availability) -> Vec<Effect> {
        let Availability::Adoptable { file, .. } = availability else {
            return Vec::new();
        };
        if self.ai.managed().is_some() {
            return Vec::new();
        }
        self.ai.manage(file.clone());
        let Some(server) = self.ai.managed().cloned() else {
            return Vec::new();
        };
        self.saves.push_back(SaveFor::Adopt);
        let mut effects = vec![Effect::SaveConfig(managed_edits(&server).into())];
        effects.extend(self.start_managed(None));
        effects
    }

    /// The first detection or a conversation's prompt arrived: the sends that
    /// waited for them go now, those still missing one of them keep waiting.
    pub(super) fn run_waiting_sends(&mut self) -> Vec<Effect> {
        // A send whose pane is gone is dropped here, not kept.
        let (ready, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.waiting_sends)
            .into_iter()
            .filter(|(id, _)| self.panes.contains_key(id))
            .partition(|(id, _)| {
                self.turn_availability(*id) != Availability::Checking
                    && !self.resume_confirm_pending(*id)
                    // A note editor or summary draft owns the conversation
                    // until it closes: the send goes then.
                    && !self.memory_view_open(*id)
                    && self
                        .panes
                        .get(id)
                        .and_then(PaneState::chat_state)
                        .is_some_and(|chat| chat.prompt().is_some() && !chat.repo_gate())
            });
        for (id, _) in &waiting {
            self.hold_for_confirm(*id);
        }
        self.waiting_sends = waiting;
        ready
            .into_iter()
            .flat_map(|(id, text)| {
                let availability = self.turn_availability(id);
                self.send_text(id, &text, &availability)
            })
            .collect()
    }

    /// `effects` followed by the parked sends that were only waiting for a
    /// memory view to close.
    pub(super) fn with_waiting_sends(&mut self, mut effects: Vec<Effect>) -> Vec<Effect> {
        effects.extend(self.run_waiting_sends());
        effects
    }

    /// The runtime prepared the system prompt of chat `id`. A pane that is
    /// gone in the meantime drops it.
    pub(super) fn on_prompt_ready(&mut self, id: PaneId, resolved: Resolved) -> Vec<Effect> {
        self.on_prompt_for(id, resolved)
    }

    /// Esc and Ctrl+C: stop the stream and drop a parked send, and end the
    /// pane's orchestrator run; do nothing when idle with no run.
    pub(super) fn chat_cancel_key(&mut self, id: PaneId) -> Vec<Effect> {
        self.drop_parked_send(id);
        let (mut effects, turn, engine_cancelled) = self.cancel_turn_and_run(id, true);
        if engine_cancelled {
            effects.extend(self.open_issue_draft(id, turn));
        }
        effects
    }

    /// What Esc and Ctrl+C do to the turn and the run, without the drop of a
    /// parked send and the issue draft: the effects, the turn that was
    /// cancelled, and whether its engine has to be stopped.
    /// `say_waiting`: a run that waited for the reply says it no longer does.
    pub(super) fn cancel_turn_and_run(
        &mut self,
        id: PaneId,
        say_waiting: bool,
    ) -> (Vec<Effect>, u64, bool) {
        self.stop_following(id, false);
        // A model note waiting for the user's answer ends with its turn.
        let live = self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .map(ChatState::turn);
        if let Some(live) = live {
            self.close_note_questions(id, |call| call.turn == live);
        }
        let now = self.now();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return (Vec::new(), 0, false);
        };
        // The line of a cancelled turn follows the settings of now: a menu
        // save may have changed them since the last event of the turn.
        chat.set_usage_config(self.ai.usage().clone());
        let turn = chat.turn();
        let follow = chat.cancel_at(now);
        // A run outlives its turn: Ctrl+C ends it too, which answers its
        // failure alert.
        let run = chat.orch_run().is_some();
        if say_waiting && chat.waiting_run().is_some() {
            chat.push_system_line(
                "run no longer waits for your reply: the run was cancelled".to_owned(),
            );
        }
        if let Some(live) = chat.orch_run() {
            chat.cancel_run(live);
        }
        // A cancel ends the turn and its run: so it does the refusal of a
        // gate. An idle pane with no run keeps its offer.
        if run || follow == Follow::CancelEngine {
            chat.drop_gate_offer();
        }
        chat.drop_orch_alert();
        // The partial answer is saved as cancelled.
        let mut effects = self.store_effects(id);
        let engine = follow == Follow::CancelEngine;
        if engine {
            effects.extend(self.cancel_chat(id));
        } else if run {
            effects.push(Effect::ChatCancel(id));
        }
        // Nothing typed is lost and nothing goes unasked: the queue comes
        // back to the composer.
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            return_queue(chat);
        }
        (effects, turn, engine)
    }

    /// Up with an empty composer takes the newest queued text back to edit:
    /// Enter queues it again, clearing it drops it.
    pub(super) fn chat_unqueue(&mut self, id: PaneId) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        if !chat.composer().text().is_empty() {
            return Vec::new();
        }
        if let Some(text) = chat.pop_queued() {
            set_composer(chat, &text);
            self.dirty = true;
        }
        self.queue_notes(id).into_iter().collect()
    }

    /// The queue of pane `id` for its running turn, when it changed since the
    /// turn last heard it: a local tool loop takes it between two tool rounds
    /// (chat-turn-input). A cancel needs none: the runtime drops the turn's
    /// slot with the turn.
    pub(super) fn queue_notes(&mut self, id: PaneId) -> Option<Effect> {
        let chat = self.panes.get_mut(&id).and_then(PaneState::chat_mut)?;
        let (turn, text, seen) = chat.notes_changed()?;
        Some(Effect::ChatNotes {
            pane: id,
            turn,
            text,
            seen,
        })
    }

    /// The turn of pane `id` ended: its queued text goes as the next turn. A
    /// continuation of the run that was due gives way to it: the run's next
    /// turn carries the user's words instead of the ledger text. Without a
    /// queue the continuation starts as before. A draft in the composer is
    /// kept; a queued text that could not go comes back in front of it.
    pub(super) fn send_queued_or_continue(&mut self, id: PaneId) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let next = chat.take_continue();
        let Some(text) = chat.take_queued() else {
            return next.map_or_else(Vec::new, |next| self.start_continuation(id, next));
        };
        let draft = chat.composer().text();
        let effects = match next {
            Some(next) => self.start_continuation(
                id,
                Continuation {
                    text: text.clone(),
                    ..next
                },
            ),
            None => {
                let availability = self.turn_availability(id);
                self.send_text(id, &text, &availability)
            }
        };
        let went = effects
            .iter()
            .any(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }));
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            set_composer(chat, &draft);
            if !went {
                chat.queue(&text);
                if return_queue(chat) {
                    chat.push_system_line(QUEUE_RETURNED.to_owned());
                }
            }
        }
        self.dirty = true;
        effects
    }

    /// Ctrl+Y (the last answer) and Ctrl+B (its last code block), from the
    /// composer or chat COPY.
    pub(super) fn chat_yank(&mut self, code_block: bool) -> Vec<Effect> {
        let Some(chat) = self.focused_state().chat_state() else {
            return Vec::new();
        };
        let text = if code_block {
            yank::last_code_block(chat)
        } else {
            yank::last_answer(chat)
        };
        let Some(text) = text else {
            self.notice = Some("Nothing to copy".to_string());
            return Vec::new();
        };
        self.copy_to_clipboard(&text)
    }

    /// The transcript rows really drawn in chat `id`: the pane less its
    /// composer and its guidance. Paging and anchoring use this height.
    pub(super) fn chat_viewport(&self, id: PaneId) -> usize {
        let guidance = self.chat_guidance(id);
        self.panes
            .get(&id)
            .and_then(|state| {
                let size = state.size;
                let chat = state.chat_state()?;
                Some(usize::from(chat.viewport_rows(
                    size.cols,
                    size.rows,
                    guidance.as_deref(),
                )))
            })
            .unwrap_or(0)
    }

    /// PageUp and PageDown: one page of the transcript.
    fn chat_page(&mut self, up: bool) -> Vec<Effect> {
        let size = self.focused_state().size;
        let rows = self.chat_viewport(self.tab().focus);
        if let Some(chat) = self.focused_state_mut().chat_mut() {
            let total = chat.lines(usize::from(size.cols)).len();
            let next = if up {
                chat.scroll().page_up(total, rows)
            } else {
                chat.scroll().page_down(total, rows)
            };
            chat.set_scroll(next);
        }
        Vec::new()
    }

    /// `Prefix o`: unfolds or folds the memory line, keeping a scrolled view on
    /// the same content. With no memory line nothing happens and nothing is
    /// emitted.
    pub(super) fn chat_toggle_memory(&mut self) -> Vec<Effect> {
        let size = self.focused_state().size;
        let rows = self.chat_viewport(self.tab().focus);
        if let Some(chat) = self.focused_state_mut().chat_mut() {
            chat.toggle_memory_at(usize::from(size.cols), rows);
        }
        Vec::new()
    }

    /// Ctrl+R: expands or collapses the latest reasoning block, keeping a
    /// scrolled view on the same content.
    fn chat_toggle_reasoning(&mut self) -> Vec<Effect> {
        let size = self.focused_state().size;
        let rows = self.chat_viewport(self.tab().focus);
        if let Some(chat) = self.focused_state_mut().chat_mut() {
            chat.toggle_reasoning_at(usize::from(size.cols), rows);
        }
        Vec::new()
    }
}

/// A send while a turn runs that would make the queue larger than the
/// message box can take back.
pub(crate) const QUEUE_FULL: &str = "queue full: wait for the answer or press Esc";
/// The queue did not fit in the message box beside the draft: it stays.
pub(crate) const QUEUE_KEPT: &str =
    "queued messages kept: they do not fit beside your draft; clear it and press Up";
/// A queued message whose send at the turn end was refused.
pub(crate) const QUEUE_RETURNED: &str = "queued message not sent: it is back in the message box";

/// Moves the queue of `chat` into its composer, in front of the draft, when
/// both fit; otherwise the queue stays queued and a line says so. Whether it
/// moved.
fn return_queue(chat: &mut ChatState) -> bool {
    if chat.queued().is_empty() {
        return false;
    }
    let draft = chat.composer().text();
    if chat.queued_chars_with(&draft) > COMPOSER_CAP {
        chat.push_system_once(QUEUE_KEPT);
        return false;
    }
    if let Some(queued) = chat.take_queued() {
        set_composer(chat, &join_texts(&queued, &draft));
    }
    true
}

/// `first` then `second`, a blank line between them when both have text.
fn join_texts(first: &str, second: &str) -> String {
    match (first.is_empty(), second.is_empty()) {
        (_, true) => first.to_owned(),
        (true, false) => second.to_owned(),
        (false, false) => format!("{first}\n\n{second}"),
    }
}

/// Replaces the composer text of `chat` with `text`.
fn set_composer(chat: &mut ChatState, text: &str) {
    let composer = chat.composer_mut();
    composer.clear();
    composer.paste(text);
}
