//! The agent overview (agent-overview S1): one read-only panel with the chats
//! and workers of every tab. `Ctrl+Space A` and `/agents` open it, the keys
//! select a row and jump to it, and no key does nothing without saying so.
//! The rows are rebuilt on every read, so a closed pane leaves no stale row.

use super::{run_view::VIEW_OPEN, *};
use crate::core::ai::{
    agents::{self, AgentRow, AgentState, Transition},
    chat::{
        approval::{ASK_ARM_DELAY, Approval, ApprovalAsk},
        notify::{Alert, AlertKind, alert_body, alert_for, plays_sound},
    },
    config::NotifyMode,
};

/// Said by a key of the panel while there is nothing to pick.
const EMPTY: &str = "No agents to pick. Esc closes the panel";
/// Said at either end of the list.
const EDGE: &str = "That is the end of the list";
/// Said by a key the panel does not use.
const UNBOUND: &str = "That key does nothing here. Up/Down select, Enter goes there, Esc closes";
/// Said by the prefix key.
const CLOSE_HINT: &str = "Esc closes the agents panel";
/// Said when the agent of the row is no longer there.
const GONE: &str = "That agent is gone";
/// Said by `y` and `n` on an agent that waits for something the panel cannot
/// show in full or does not answer: its ask needs the chat.
const ANSWER_IN_CHAT: &str = "Answer it in its chat: Enter goes there";
/// Said by `y` and `n` on an agent that has no ask to answer.
pub(super) const NOT_WAITING: &str = "That agent is not waiting for you";
/// Said by `y` and `n` on an ask that waits behind another one.
const QUEUED: &str = "That ask waits behind another one: answer it in its chat";
/// Said by `y` and `n` when the ask is not the one that was on screen.
pub(super) const CHANGED: &str = "That ask changed: check it and answer again";
/// Said once, when the desktop did not show an agent alert.
const DESKTOP_LOST: &str = "Desktop notices unavailable: agent alerts show here only";
/// The system line of `/agents` followed by text.
const NO_ARGUMENTS: &str = "/agents takes no arguments";

/// The open panel: the agent selected, and where it was, so a row that
/// leaves moves the selection to a neighbour.
pub(super) struct AgentPanel {
    selected: Option<AgentKey>,
    at: usize,
    /// The ask the last frame showed for the selected row: `y` and `n` act
    /// only on that one.
    pub(super) drawn: DrawnAsk,
}

/// The ask a frame showed under the selected row or tile, held by the panel
/// and by the task board alike: a key answers only the ask it names, drawn
/// whole, for this terminal.
#[derive(Default)]
pub(super) struct DrawnAsk(std::cell::RefCell<Option<Drawn>>);

struct Drawn {
    pane: PaneId,
    id: u64,
    /// The line as it was drawn: a key answers only the same text.
    summary: String,
    /// Whether the whole line was on screen.
    whole: bool,
    /// The terminal it was drawn for: a resize since makes it stale.
    term: (u16, u16),
    /// Since when every frame drew it so, and whether the last one did.
    since: Instant,
    live: bool,
}

impl DrawnAsk {
    /// Notes the ask of `pane` a frame drew; `fits` says whether its line was
    /// whole. An ask flagged for the full view or with no line never is.
    pub(super) fn note(
        &self,
        (pane, id): (PaneId, u64),
        summary: Option<&str>,
        full_view: bool,
        (term, now): ((u16, u16), Instant),
        fits: impl FnOnce(&str) -> bool,
    ) -> bool {
        let line = summary.unwrap_or_default();
        let whole = !full_view && summary.is_some() && fits(line);
        let mut drawn = self.0.borrow_mut();
        let same = drawn.take().filter(|d| {
            (d.pane, d.id, d.term, d.whole) == (pane, id, term, whole) && d.summary == line
        });
        *drawn = Some(Drawn {
            pane,
            id,
            summary: line.to_owned(),
            whole,
            term,
            since: same.map_or(now, |d| d.since),
            live: true,
        });
        whole
    }

    /// A frame that drew no ask: whether there was one.
    pub(super) fn clear(&self) -> bool {
        self.0.take().is_some()
    }

    /// A frame begins: what the last one drew is kept for its time only.
    pub(super) fn age(&self) {
        let last = self.0.take().filter(|d| d.live);
        *self.0.borrow_mut() = last.map(|d| Drawn { live: false, ..d });
    }

    /// Whether the ask is on screen for as long as a key needs.
    pub(super) fn settled(&self, now: Instant) -> bool {
        let drawn = self.0.borrow();
        (drawn.as_ref()).is_some_and(|d| now.duration_since(d.since) >= ASK_ARM_DELAY)
    }

    /// Whether the last frame drew this very ask whole: `None` when it drew
    /// something else (another ask, another text, another terminal).
    pub(super) fn shown(
        &self,
        (pane, id): (PaneId, u64),
        summary: &str,
        term: (u16, u16),
    ) -> Option<bool> {
        let drawn = self.0.borrow();
        let drawn = drawn
            .as_ref()
            .filter(|d| d.live && d.pane == pane && d.id == id)
            .filter(|d| d.summary == summary && d.term == term);
        drawn.map(|d| d.whole)
    }
}

impl AgentPanel {
    /// The selected row among `rows`; `None` with no rows.
    fn index(&self, rows: &[AgentRow]) -> Option<usize> {
        let last = rows.len().checked_sub(1)?;
        Some(self.find(rows).unwrap_or(self.at.min(last)))
    }

    fn find(&self, rows: &[AgentRow]) -> Option<usize> {
        let key = self.selected?;
        rows.iter().position(|row| row.snap.key == key)
    }

    /// Remembers where the selected row is, so that if it leaves, the
    /// selection falls back to where it was last seen.
    fn sync(&mut self, rows: &[AgentRow]) {
        self.at = self.find(rows).unwrap_or(self.at);
    }

    fn select(&mut self, rows: &[AgentRow], at: usize) {
        self.selected = Some(rows[at].snap.key);
        self.at = at;
    }
}

impl App {
    /// The rows of the overview, in order, since when each is in its state.
    pub fn agent_rows(&self) -> Vec<AgentRow> {
        let mut rows = Vec::new();
        for (tab, shown) in self.tabs.iter().enumerate() {
            for pane in shown.tree.leaves() {
                let Some(state) = self.panes.get(&pane) else {
                    continue;
                };
                let Some(chat) = state.chat_state() else {
                    continue;
                };
                let folder = (state.effective_cwd()).map(|p| p.to_string_lossy().into_owned());
                let pending = chat.approvals().pending().map(Approval::id);
                let prompt = pending.and_then(|_| self.approval_prompt(pane));
                for mut snap in chat.agent_snapshot(pane) {
                    // The prompt describes the pending ask only; one that
                    // asks for more than a key (a notice, a reason) is read
                    // in the chat.
                    let mut summary = None;
                    if let (Some(ask), Some(prompt)) = (snap.ask.as_mut(), &prompt)
                        && Some(ask.id) == pending
                    {
                        // A command comes first, then where it runs.
                        let run = matches!(
                            chat.approvals().pending().map(Approval::ask),
                            Some(ApprovalAsk::Run { .. })
                        );
                        // With the board open nobody sees that shell: one that
                        // `y` would only type there is answered in the chat.
                        let call = chat.approvals().pending().and_then(Approval::call);
                        let shell = self.own_target(pane).and_then(|id| self.panes.get(&id));
                        let full = |pty: &super::PtyPane| pty.emu.mouse_facts().alt_screen;
                        let types =
                            call.is_none() || shell.and_then(PaneState::pty).is_some_and(full);
                        let (target, what) = (&prompt.target, &prompt.command);
                        let raw = match run {
                            true => format!("{what} \u{b7} {target}"),
                            false => format!("{target} \u{b7} {what}"),
                        };
                        let (line, same) = agents::summary_line(&raw);
                        ask.full_view |= prompt.notice.is_some()
                            || prompt.why.is_some()
                            || !same
                            || run && (shell.is_none() || types && self.tasks.is_some());
                        summary = Some(line);
                    }
                    rows.push(AgentRow {
                        since: self.agent_clock.since(snap.key),
                        summary,
                        snap,
                        tab,
                        folder: folder.clone(),
                        task: self.task_of(pane),
                    });
                }
            }
        }
        agents::order(&mut rows);
        rows
    }

    /// The state of every agent and nothing else: the lean read of the clock.
    pub(super) fn agent_states(&self) -> Vec<(AgentKey, AgentState)> {
        let mut states = Vec::new();
        for (&pane, state) in &self.panes {
            if let Some(chat) = state.chat_state() {
                chat.agent_states(pane, &mut states);
            }
        }
        states
    }

    /// Stamps the state of every agent: called at the end of an update. The
    /// open panel also notes where its selected row is now.
    pub(super) fn observe_agents(&mut self) -> Vec<Effect> {
        let states = self.agent_states();
        let now = self.now();
        let changes = self.agent_clock.observe(&states, now);
        if let Some(mut panel) = self.agents.take() {
            panel.sync(&self.agent_rows());
            self.agents = Some(panel);
        }
        self.agent_alerts(&changes, now)
    }

    /// The alerts of the changes just seen (agent-overview S3): a wait or a
    /// failure at once, a worker finish into the open window, and the notice
    /// of a window that has closed. Under `[ai] notify = "bell"` they ring.
    pub(super) fn agent_alerts(&mut self, changes: &[Transition], now: Instant) -> Vec<Effect> {
        let mode = self.ai.notify();
        let mut effects: Vec<Effect> = self
            .alerts
            .due(now)
            .filter(|_| mode != NotifyMode::Off)
            .map(|body| self.alert_effect(mode, body))
            .into_iter()
            .collect();
        let focus = self.tab().focus;
        // One notice per update at most: an agent and its pane raise one
        // alert, and a storm is folded into a count.
        let mut urgent: Vec<Alert> = Vec::new();
        for change in changes {
            let Some(alert) = alert_for(change, focus, self.window_focused, mode) else {
                continue;
            };
            if alert.kind == AlertKind::Finished {
                self.alerts.add(alert.pane, now);
            } else if !urgent.contains(&alert) {
                urgent.push(alert);
            }
        }
        let body = match urgent.as_slice() {
            [] => None,
            [one] => Some(alert_body(*one)),
            many => Some(format!("{} agents need you", many.len())),
        };
        effects.extend(body.map(|body| self.alert_effect(mode, body)));
        effects
    }

    /// An alert the desktop did not show: it goes to the status line, with
    /// the reason the first time.
    pub(super) fn alert_unshown(&mut self, body: String) {
        self.notice = Some(if std::mem::replace(&mut self.desktop_lost_said, true) {
            body
        } else {
            format!("{DESKTOP_LOST}. {body}")
        });
        self.dirty = true;
    }

    /// One alert as an effect: a bell in `bell` mode, otherwise a desktop
    /// notice that never rings the terminal bell.
    fn alert_effect(&self, mode: NotifyMode, body: String) -> Effect {
        match mode {
            NotifyMode::Bell => Effect::Bell,
            _ => Effect::Notify {
                mode,
                body,
                sound: plays_sound(mode, self.ai.notify_sound()),
                bell: false,
            },
        }
    }

    /// The rows and the selected one while the panel is open, for the renderer.
    /// `area` is what the popup is drawn in: the ask is noted as answerable
    /// only if its whole line is drawn there.
    pub fn agents_view(
        &self,
        area: ratatui::layout::Rect,
    ) -> Option<(Vec<AgentRow>, Option<usize>)> {
        let panel = self
            .agents
            .as_ref()
            .filter(|_| self.input == InputMode::Agents)?;
        let mut rows = self.agent_rows();
        let at = panel.index(&rows);
        let count = rows.len();
        let drawn = at.and_then(|at| {
            let row = &mut rows[at];
            let ask = row.snap.ask.as_mut()?;
            let (pane, term) = (row.snap.key.pane(), (self.term, self.now()));
            // A command of a tab that is not shown is answered in its chat.
            ask.full_view |= row.tab != self.active && self.own_target(pane).is_some();
            let fits = |line: &str| agents::ask_fits(area.width, area.height, count, line);
            let whole = panel.drawn.note(
                (pane, ask.id),
                row.summary.as_deref(),
                ask.full_view,
                term,
                fits,
            );
            ask.full_view |= !whole;
            Some(())
        });
        if drawn.is_none() {
            panel.drawn.clear();
        }
        Some((rows, at))
    }

    /// The selected row of the open panel.
    #[cfg(test)]
    pub(super) fn agents_selected(&self) -> Option<usize> {
        self.agents_view(ratatui::layout::Rect::new(0, 0, 80, 25))?
            .1
    }

    /// Opens the panel with the first row selected.
    pub(super) fn open_agents(&mut self) -> Vec<Effect> {
        let first = self.agent_rows().first().map(|row| row.snap.key);
        self.agents = Some(AgentPanel {
            selected: first,
            at: 0,
            drawn: DrawnAsk::default(),
        });
        self.input = InputMode::Agents;
        self.dirty = true;
        Vec::new()
    }

    /// `/agents`: clears the composer and opens the panel.
    pub(super) fn agents_submit(&mut self, id: PaneId) -> Vec<Effect> {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.composer_mut().clear();
        }
        self.open_agents()
    }

    /// `/agents` followed by text: a line in the chat, the composer is kept.
    pub(super) fn agents_refused(&mut self, id: PaneId) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.push_system_line(NO_ARGUMENTS.to_owned());
            self.dirty = true;
        }
    }

    fn close_agents(&mut self) {
        self.agents = None;
        self.input = InputMode::Terminal;
    }

    /// A key while the panel is open. `held` is a key kept down: it moves
    /// the selection, and it never jumps or closes a second time.
    pub(super) fn on_agents_key(&mut self, key: &KeyEvent, held: bool) -> Vec<Effect> {
        if self.agents.is_none() {
            self.input = InputMode::Terminal;
            return Vec::new();
        }
        let rows = self.agent_rows();
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        if prefix::is_prefix(key) {
            self.notice = Some(CLOSE_HINT.to_owned());
        } else if ctrl_c || plain && key.code == KeyCode::Esc {
            // A held Esc or Enter is ignored by design: it never acts twice.
            if !held {
                self.close_agents();
            }
        } else if !plain {
            self.notice = Some(UNBOUND.to_owned());
        } else {
            match key.code {
                KeyCode::Up | KeyCode::Char('k') => self.agents_step(&rows, false),
                KeyCode::Down | KeyCode::Char('j') => self.agents_step(&rows, true),
                _ if rows.is_empty() => self.notice = Some(EMPTY.to_owned()),
                KeyCode::Enter if held => {}
                KeyCode::Enter => return self.agents_jump(&rows),
                KeyCode::Char('y' | 'n') if key.modifiers.is_empty() && held => {}
                KeyCode::Char(c @ ('y' | 'n')) if key.modifiers.is_empty() => {
                    return self.agents_answer(&rows, c == 'y');
                }
                _ => self.notice = Some(UNBOUND.to_owned()),
            }
        }
        Vec::new()
    }

    /// `y` and `n` on the selected row: the chat's own approval key, after
    /// the checks that make sure the user saw this very ask.
    fn agents_answer(&mut self, rows: &[AgentRow], approve: bool) -> Vec<Effect> {
        let Some(at) = self.agents.as_ref().and_then(|panel| panel.index(rows)) else {
            return Vec::new();
        };
        let pane = rows[at].snap.key.pane();
        let refusal = (self.agents.as_ref()).and_then(|p| self.answer_refusal(&rows[at], &p.drawn));
        if let Some(said) = refusal {
            self.notice = Some(said.to_owned());
            return Vec::new();
        }
        let key = KeyEvent::new(
            KeyCode::Char(if approve { 'y' } else { 'n' }),
            KeyModifiers::NONE,
        );
        self.on_approval_key(pane, key, false)
    }

    /// Why the panel does not answer for `row`, or `None` when it may.
    pub(super) fn answer_refusal(&self, row: &AgentRow, drawn: &DrawnAsk) -> Option<&'static str> {
        let pane = row.snap.key.pane();
        if row.snap.state != AgentState::Waiting {
            return Some(NOT_WAITING);
        }
        let ask = match row.snap.ask {
            Some(ask) if !ask.full_view => ask,
            _ => return Some(ANSWER_IN_CHAT),
        };
        let Some(chat) = self.panes.get(&pane).and_then(PaneState::chat_state) else {
            return Some(GONE);
        };
        let approvals = chat.approvals();
        if approvals.pending().map(Approval::id) != Some(ask.id) {
            let queued = approvals.queued().any(|queued| queued.id() == ask.id);
            return Some(if queued { QUEUED } else { CHANGED });
        }
        // Never a blind answer, whatever kind of ask it is.
        let Some(summary) = row.summary.as_deref() else {
            return Some(ANSWER_IN_CHAT);
        };
        match drawn.shown((pane, ask.id), summary, self.term) {
            None => return Some(CHANGED),
            Some(false) => return Some(ANSWER_IN_CHAT),
            Some(true) => {}
        }
        (!self.approval_armed_at(pane)).then_some(super::run::JUST_OPENED)
    }

    fn agents_step(&mut self, rows: &[AgentRow], down: bool) {
        let Some(panel) = self.agents.as_mut() else {
            return;
        };
        let Some(at) = panel.index(rows) else {
            self.notice = Some(EMPTY.to_owned());
            return;
        };
        let next = if down {
            (at + 1).min(rows.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        panel.select(rows, next);
        if next == at {
            self.notice = Some(EDGE.to_owned());
        }
    }

    /// Enter: goes to the selected agent and closes the panel. A worker also
    /// opens its transcript. A target that is gone is said and the panel stays.
    fn agents_jump(&mut self, rows: &[AgentRow]) -> Vec<Effect> {
        let Some(panel) = self.agents.as_mut() else {
            return Vec::new();
        };
        let Some(at) = panel.index(rows) else {
            return Vec::new();
        };
        let key = match panel.selected {
            Some(key) if rows.iter().all(|row| row.snap.key != key) => {
                panel.select(rows, at);
                self.notice = Some(GONE.to_owned());
                return Vec::new();
            }
            Some(key) => key,
            None => rows[at].snap.key,
        };
        let pane = key.pane();
        let Some(tab) = (self.tabs.iter()).position(|tab| tab.tree.leaves().contains(&pane)) else {
            self.notice = Some(GONE.to_owned());
            return Vec::new();
        };
        if let AgentKey::Worker(_, worker) = key
            && let Some(said) = self.open_worker_transcript(pane, worker.worker)
        {
            self.notice = Some(said.to_owned());
            return Vec::new();
        }
        self.close_agents();
        self.activate(tab);
        if self.tabs[tab].focus != pane {
            self.tabs[tab].zoom = false;
        }
        self.set_focus_in(tab, pane);
        self.relayout()
    }

    /// Opens the transcript of `worker` and selects it; says why when it
    /// cannot, and then changes nothing.
    fn open_worker_transcript(
        &mut self,
        pane: PaneId,
        worker: crate::core::ai::orchestra::WorkerId,
    ) -> Option<&'static str> {
        let chat = self.panes.get_mut(&pane).and_then(PaneState::chat_mut)?;
        if !chat.conversation_shown() {
            return Some(VIEW_OPEN);
        }
        if !chat.open_run_view(worker) {
            return Some(GONE);
        }
        chat.select_worker(Some(worker));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pane: u32) -> AgentRow {
        AgentRow {
            snap: crate::core::ai::agents::AgentSnap {
                key: AgentKey::Chat(PaneId::for_test(pane)),
                state: crate::core::ai::agents::AgentState::Idle,
                engine: String::new(),
                model: None,
                ended_after: None,
                ask: None,
            },
            tab: 0,
            folder: None,
            since: None,
            summary: None,
            task: None,
        }
    }

    #[test]
    fn the_fallback_uses_the_last_seen_position() {
        let rows: Vec<_> = (1..=4).map(row).collect();
        let mut panel = AgentPanel {
            selected: Some(rows[3].snap.key),
            at: 3,
            drawn: DrawnAsk::default(),
        };
        let moved = [
            rows[3].clone(),
            rows[0].clone(),
            rows[1].clone(),
            rows[2].clone(),
        ];
        panel.sync(&moved);
        let left = &moved[1..];
        assert_eq!(panel.index(left), Some(0));
    }

    #[test]
    fn drawn_ask_shared_by_panel_and_board() {
        let drawn = DrawnAsk::default();
        let (pane, term) = (PaneId::for_test(2), (80, 25));
        let at = (term, Instant::now());
        assert_eq!(drawn.shown((pane, 1), "run", term), None, "nothing drawn");
        assert!(drawn.note((pane, 1), Some("run"), false, at, |_| true));
        assert_eq!(drawn.shown((pane, 1), "run", term), Some(true));
        // Another ask, another text or another terminal is not what was drawn.
        assert_eq!(drawn.shown((pane, 2), "run", term), None);
        assert_eq!(drawn.shown((pane, 1), "walk", term), None);
        assert_eq!(drawn.shown((PaneId::for_test(3), 1), "run", term), None);
        assert_eq!(drawn.shown((pane, 1), "run", (100, 25)), None);
        // A line that did not fit, a flagged ask and a missing line are never whole.
        assert!(!drawn.note((pane, 1), Some("run"), false, at, |_| false));
        assert_eq!(drawn.shown((pane, 1), "run", term), Some(false));
        assert!(!drawn.note((pane, 1), Some("run"), true, at, |_| true));
        assert_eq!(drawn.shown((pane, 1), "run", term), Some(false));
        assert!(!drawn.note((pane, 1), None, false, at, |_| true));
        assert_eq!(drawn.shown((pane, 1), "", term), Some(false));
        drawn.clear();
        assert_eq!(drawn.shown((pane, 1), "", term), None);
    }

    #[test]
    fn a_drawn_ask_is_settled_only_after_frames_that_all_show_it() {
        let drawn = DrawnAsk::default();
        let (pane, term, t0) = (PaneId::for_test(2), (80, 25), Instant::now());
        let note = |ms: u64| {
            let at = t0 + std::time::Duration::from_millis(ms);
            drawn.note((pane, 1), Some("run"), false, (term, at), |_| true);
        };
        let settled = |ms: u64| drawn.settled(t0 + std::time::Duration::from_millis(ms));
        note(0);
        assert!(!settled(799) && settled(800));
        drawn.age();
        assert_eq!(drawn.shown((pane, 1), "run", term), None, "not yet drawn");
        note(500);
        assert!(settled(800), "the next frame goes on from the first");
        // A frame without it starts again.
        drawn.age();
        drawn.age();
        note(900);
        assert_eq!(drawn.shown((pane, 1), "run", term), Some(true));
        assert!(!settled(1_699) && settled(1_700));
    }

    /// A frame that drew other words, part of them or another terminal in
    /// between starts the delay again, also when it was one frame.
    #[test]
    fn each_thing_that_changes_in_a_frame_starts_the_delay_again() {
        type Frame = (&'static str, (u16, u16), bool);
        const SAME: Frame = ("run", (80, 25), true);
        let others: [Frame; 3] = [
            ("walk", (80, 25), true),
            ("run", (100, 25), true),
            ("run", (80, 25), false),
        ];
        for other in others {
            let drawn = DrawnAsk::default();
            let (pane, t0) = (PaneId::for_test(2), Instant::now());
            let ms = std::time::Duration::from_millis;
            for (at, (line, term, fits)) in [(0, SAME), (300, other), (600, SAME)] {
                drawn.age();
                drawn.note((pane, 1), Some(line), false, (term, t0 + ms(at)), |_| fits);
            }
            assert_eq!(drawn.shown((pane, 1), "run", (80, 25)), Some(true));
            let settled = |at| drawn.settled(t0 + ms(at));
            assert!(!settled(1_399) && settled(1_400), "{other:?}");
        }
    }
}
