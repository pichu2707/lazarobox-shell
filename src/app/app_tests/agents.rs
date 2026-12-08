//! The agent overview in the app (agent-overview S1): `/agents` and
//! `Ctrl+Space A` open it, rows come from every tab, the keys select and
//! jump, and no key does nothing without saying so.

use super::chat_live::{chat_id, chat_of, composer, finish, ready_app, repeat, type_text};
use super::orchestra_run::{RUN, event, row, running};
use super::tool_approval::{announce, live, read};
use super::*;
use crate::core::ai::{
    agents::{AgentKey, AgentState},
    orchestra::{WorkerId, WorkerKey, worker::WorkerStatus},
};

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. }))
        .count()
}

fn writes(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::WritePty(..)))
        .count()
}

fn tap(a: &mut App, code: KeyCode) -> Vec<Effect> {
    let_go();
    a.update(AppEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn tap_char(a: &mut App, c: char) -> Vec<Effect> {
    tap(a, KeyCode::Char(c))
}

fn notice(a: &App) -> String {
    a.notice().unwrap_or_default().to_owned()
}

/// Opens the panel from the prefix, after a pause so no key is a hold.
fn open(a: &mut App) -> Vec<Effect> {
    let_go();
    press(a, "A")
}

fn selected(a: &App) -> Option<usize> {
    a.agents_selected()
}

fn worker(n: u32) -> AgentKey {
    AgentKey::Worker(
        chat_id(),
        WorkerKey {
            run: RUN,
            worker: WorkerId(n),
        },
    )
}

/// The orchestrating chat of pane 2 with workers 1 and 2 running, and a
/// second tab holding a chat of its own (pane 4). Tab 2 is active.
fn two_tabs() -> App {
    let (mut a, _) = running();
    for id in [1, 2] {
        a.update(event(row(RUN, id, WorkerStatus::Running)));
    }
    press(&mut a, "tn");
    press(&mut a, "c");
    assert_eq!(a.active, 1);
    assert!(a.focused_is_chat(), "a chat in tab 2");
    a
}

fn other_chat(a: &App) -> PaneId {
    a.tabs[1].focus
}

// ---- opening ---------------------------------------------------------------

#[test]
fn open_from_composer_no_message_no_chatsend() {
    let mut a = ready_app();
    type_text(&mut a, "/agents");
    let before = chat_of(&a).entries().len();
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.input(), InputMode::Agents);
    assert_eq!(composer(&a), "");
    assert_eq!(chat_of(&a).entries().len(), before);
}

#[test]
fn agents_with_arguments_is_refused_and_keeps_the_composer() {
    let mut a = ready_app();
    type_text(&mut a, "/agents now");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(sends(&effects), 0);
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!(composer(&a), "/agents now");
    assert!(
        format!("{:?}", chat_of(&a).entries()).contains("/agents takes no arguments"),
        "the system line"
    );
}

#[test]
fn open_during_stream_and_pending_approval() {
    let (mut a, turn) = live();
    assert!(chat_of(&a).stream_phase().is_some(), "a stream runs");
    type_text(&mut a, "/agents");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.input(), InputMode::Agents);
    assert!(chat_of(&a).stream_phase().is_some(), "the stream goes on");
    tap(&mut a, KeyCode::Esc);
    announce(&mut a, turn, 1, read("a.txt"));
    assert!(chat_of(&a).approvals().pending().is_some());
    let pane = a.panes.get_mut(&chat_id()).and_then(PaneState::chat_mut);
    pane.unwrap().composer_mut().paste("/agents");
    a.chat_submit(chat_id());
    assert_eq!(a.input(), InputMode::Agents);
    assert!(chat_of(&a).approvals().pending().is_some(), "still pending");
}

#[test]
fn open_from_prefix_no_writepty() {
    for shift in [KeyModifiers::NONE, KeyModifiers::SHIFT] {
        let mut a = launched(80, 25);
        a.update(ctrl_space());
        let effects = a.update(AppEvent::Key(KeyEvent::new(KeyCode::Char('A'), shift)));
        assert_eq!(a.input(), InputMode::Agents);
        assert_eq!(writes(&effects), 0, "{effects:?}");
    }
}

#[test]
fn a_in_group_copy_resize_does_nothing() {
    for prefix in ["w", "[", "wr"] {
        let mut a = launched(80, 25);
        press(&mut a, prefix);
        a.update(key('A'));
        assert_ne!(a.input(), InputMode::Agents, "after {prefix}");
    }
}

#[test]
fn lowercase_a_never_opens_the_panel() {
    let mut a = ready_app();
    press(&mut a, "a");
    assert_ne!(a.input(), InputMode::Agents);
}

#[test]
fn close_restores_focus() {
    let mut a = two_tabs();
    let (tab, focus) = (a.active, a.focused());
    open(&mut a);
    assert_eq!(a.input(), InputMode::Agents);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!((a.active, a.focused()), (tab, focus));
    open(&mut a);
    let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    let_go();
    a.update(AppEvent::Key(ctrl_c));
    assert_eq!(a.input(), InputMode::Terminal);
}

// ---- rows ------------------------------------------------------------------

#[test]
fn rows_across_tabs_and_workers() {
    let mut a = two_tabs();
    open(&mut a);
    let rows = a.agent_rows();
    let keys: Vec<(AgentKey, usize)> = rows.iter().map(|r| (r.snap.key, r.tab)).collect();
    assert_eq!(
        keys,
        [
            (AgentKey::Chat(chat_id()), 0),
            (worker(1), 0),
            (worker(2), 0),
            (AgentKey::Chat(other_chat(&a)), 1),
        ]
    );
    assert!(
        rows.iter()
            .take(3)
            .all(|r| r.snap.state == AgentState::Working)
    );
    assert_eq!(rows[3].snap.state, AgentState::Idle);
    assert_eq!(rows[0].folder.as_deref(), Some("/launch"));
}

#[test]
fn only_lazarobox_agents() {
    let mut a = launched(80, 25);
    press(&mut a, "c");
    open(&mut a);
    let keys: Vec<AgentKey> = a.agent_rows().iter().map(|r| r.snap.key).collect();
    assert_eq!(keys, [AgentKey::Chat(chat_id())], "the shell has no row");
}

#[test]
fn rows_hold_no_content() {
    let mut a = ready_app();
    type_text(&mut a, "secret-token please");
    tap(&mut a, KeyCode::Enter);
    type_text(&mut a, "draft");
    open(&mut a);
    let now = a.now();
    for row in a.agent_rows() {
        let shown = format!(
            "{row:?} {}",
            crate::core::ai::agents::fit_line(&row, now, 140)
        );
        assert!(!shown.contains("secret-token"), "{shown}");
        assert!(!shown.contains("draft"), "{shown}");
    }
    assert_eq!(a.agent_rows().len(), 1);
}

#[test]
fn empty_panel_line() {
    let mut a = launched(80, 25);
    open(&mut a);
    assert_eq!(a.input(), InputMode::Agents);
    assert!(a.agent_rows().is_empty());
    let shown = super::orchestra_toggle::screen(&a);
    assert!(shown.contains("No agents"), "{shown}");
    assert!(shown.contains("Esc"), "{shown}");
}

#[test]
fn row_disappears_on_pane_close() {
    let mut a = two_tabs();
    open(&mut a);
    let gone = other_chat(&a);
    for _ in 0..3 {
        tap(&mut a, KeyCode::Down);
    }
    assert_eq!(selected(&a), Some(3));
    a.remove_pane(gone);
    assert!(a.agent_rows().iter().all(|r| r.snap.key.pane() != gone));
    assert_eq!(a.agent_rows().len(), 3);
    assert!(selected(&a).is_some_and(|at| at < 3), "{:?}", selected(&a));
    assert_eq!(a.input(), InputMode::Agents);
}

// ---- keys ------------------------------------------------------------------

#[test]
fn up_down_clamp_no_wrap() {
    let mut a = two_tabs();
    open(&mut a);
    assert_eq!(selected(&a), Some(0));
    tap(&mut a, KeyCode::Up);
    assert_eq!(selected(&a), Some(0));
    assert!(!notice(&a).is_empty(), "the edge is said");
    for _ in 0..5 {
        tap(&mut a, KeyCode::Down);
    }
    assert_eq!(selected(&a), Some(3));
    assert!(!notice(&a).is_empty(), "the edge is said");
    tap(&mut a, KeyCode::Up);
    assert_eq!(selected(&a), Some(2));
}

#[test]
fn jk_act_like_arrows() {
    let mut a = two_tabs();
    open(&mut a);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    assert_eq!(selected(&a), Some(2));
    tap_char(&mut a, 'k');
    assert_eq!(selected(&a), Some(1));
    assert_eq!(a.input(), InputMode::Agents);
}

#[test]
fn enter_jumps_chat_other_tab() {
    let mut a = two_tabs();
    // Back on tab 1's shell so the jump has to cross tabs.
    a.activate(0);
    a.set_focus_in(0, PaneId::FIRST);
    open(&mut a);
    for _ in 0..3 {
        tap(&mut a, KeyCode::Down);
    }
    let target = other_chat(&a);
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(writes(&effects), 0, "{effects:?}");
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!((a.active, a.focused()), (1, target));
}

#[test]
fn enter_jumps_worker_opens_transcript() {
    let mut a = two_tabs();
    open(&mut a);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    assert_eq!(a.agent_rows()[2].snap.key, worker(2));
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!((a.active, a.focused()), (0, chat_id()));
    let view = chat_of(&a).run_view().expect("the transcript is open");
    assert_eq!((view.run, view.worker), (RUN, WorkerId(2)));
    assert_eq!(chat_of(&a).selected_worker(), Some(WorkerId(2)));
}

#[test]
fn enter_vanished_target_notice() {
    let mut a = two_tabs();
    open(&mut a);
    for _ in 0..3 {
        tap(&mut a, KeyCode::Down);
    }
    a.remove_pane(other_chat(&a));
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(effects, vec![]);
    assert_eq!(a.input(), InputMode::Agents, "the panel stays open");
    assert!(notice(&a).contains("gone"), "{}", notice(&a));
}

#[test]
fn held_enter_jumps_once() {
    let mut a = two_tabs();
    open(&mut a);
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.active, 0);
    // Presses 50 ms apart are the rest of the hold: nothing is typed.
    let before = composer(&a);
    for _ in 0..3 {
        NOW_MS.with(|n| n.set(n.get() + 50));
        let effects = a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )));
        assert_eq!(effects, vec![]);
    }
    assert_eq!(composer(&a), before);
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn unbound_key_notice_lists_keys() {
    let mut a = two_tabs();
    open(&mut a);
    for code in [KeyCode::Char('x'), KeyCode::Tab, KeyCode::Backspace] {
        let effects = tap(&mut a, code);
        assert_eq!(writes(&effects), 0, "{effects:?}");
        let said = notice(&a);
        assert!(said.contains("Enter") && said.contains("Esc"), "{said}");
        assert_eq!(a.input(), InputMode::Agents);
    }
    let_go();
    a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Char('x'),
        KeyModifiers::CONTROL,
    )));
    assert!(!notice(&a).is_empty());
}

#[test]
fn y_and_n_say_to_answer_in_the_chat() {
    let mut a = two_tabs();
    open(&mut a);
    for c in ['y', 'n'] {
        tap_char(&mut a, c);
        assert!(notice(&a).contains("in its chat"), "{}", notice(&a));
    }
    assert_eq!(a.input(), InputMode::Agents);
}

#[test]
fn empty_panel_keys_notice() {
    let mut a = launched(80, 25);
    open(&mut a);
    let mut said = Vec::new();
    for code in [KeyCode::Down, KeyCode::Enter, KeyCode::Char('y')] {
        tap(&mut a, code);
        assert!(!notice(&a).is_empty(), "{code:?}");
        said.push(notice(&a));
    }
    assert_eq!(a.input(), InputMode::Agents);
    assert!(said.iter().all(|s| s.contains("No agents")), "{said:?}");
}

#[test]
fn ctrl_space_notice_no_prefix() {
    let mut a = two_tabs();
    open(&mut a);
    let_go();
    a.update(ctrl_space());
    assert_eq!(a.input(), InputMode::Agents);
    assert_eq!(notice(&a), "Esc closes the agents panel");
}

#[test]
fn paste_dropped() {
    let mut a = ready_app();
    type_text(&mut a, "keep");
    open(&mut a);
    let effects = a.update(AppEvent::Paste("pasted".into()));
    assert_eq!(effects, vec![]);
    assert_eq!(composer(&a), "keep");
    assert_eq!(a.input(), InputMode::Agents);
}

#[test]
fn wheel_ignored() {
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    let mut a = two_tabs();
    open(&mut a);
    let at = selected(&a);
    let effects = a.update(AppEvent::Mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 5,
        row: 5,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(effects, vec![]);
    assert_eq!((a.input(), selected(&a)), (InputMode::Agents, at));
}

#[test]
fn repeat_rules() {
    let mut a = two_tabs();
    open(&mut a);
    a.update(repeat(KeyCode::Down, KeyModifiers::NONE));
    assert_eq!(selected(&a), Some(1), "Down repeats");
    for code in [
        KeyCode::Enter,
        KeyCode::Char('y'),
        KeyCode::Char('n'),
        KeyCode::Esc,
    ] {
        let effects = a.update(repeat(code, KeyModifiers::NONE));
        assert_eq!(effects, vec![], "{code:?}");
    }
    assert_eq!(a.input(), InputMode::Agents);
    assert_eq!((a.active, selected(&a)), (1, Some(1)));
}

#[test]
fn esc_no_leak_to_terminal() {
    let mut a = launched(80, 25);
    open(&mut a);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Terminal);
    let effects = a.update(repeat(KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(writes(&effects), 0, "{effects:?}");
    let_go();
    let effects = a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    assert_eq!(writes(&effects), 1, "a deliberate press goes through");
}

#[test]
fn no_config_or_store_change() {
    let mut a = two_tabs();
    let config = a.config;
    let ai = format!("{:?}", a.ai);
    open(&mut a);
    let mut effects = tap(&mut a, KeyCode::Down);
    effects.extend(tap_char(&mut a, 'x'));
    effects.extend(tap(&mut a, KeyCode::Enter));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::Store(_) | Effect::SaveConfig(_))),
        "{effects:?}"
    );
    assert_eq!(a.config, config);
    assert_eq!(format!("{:?}", a.ai), ai);
}

#[test]
fn the_clock_counts_from_the_update_that_saw_the_state() {
    let mut a = ready_app();
    let seen = a.now();
    let row = &a.agent_rows()[0];
    assert_eq!(row.since, Some(seen), "stamped by the update that built it");
    NOW_MS.with(|n| n.set(n.get() + 75_000));
    a.update(AppEvent::WindowFocus(true));
    let row = &a.agent_rows()[0];
    assert_eq!(row.since, Some(seen), "an unchanged state keeps its stamp");
    assert_eq!(
        crate::core::ai::agents::elapsed_text(row.elapsed(a.now())),
        "1m15s"
    );
}

#[test]
fn the_lean_states_are_those_of_the_rows() {
    let mut a = two_tabs();
    a.update(event(row(RUN, 1, WorkerStatus::Done)));
    let mut lean = a.agent_states();
    let mut full: Vec<_> = (a.agent_rows().iter())
        .map(|r| (r.snap.key, r.snap.state))
        .collect();
    lean.sort_by_key(|(key, _)| format!("{key:?}"));
    full.sort_by_key(|(key, _)| format!("{key:?}"));
    assert_eq!(lean, full);
    assert_eq!(lean.len(), 4);
}

#[test]
fn a_refused_open_keeps_the_panel_and_the_selection() {
    let mut a = two_tabs();
    open(&mut a);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    let pane = chat_id();
    a.panes
        .get_mut(&pane)
        .and_then(PaneState::chat_mut)
        .unwrap()
        .open_list();
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Agents, "the panel stays open");
    assert_eq!(a.active, 1, "no tab switch");
    assert_eq!(chat_of(&a).selected_worker(), None);
    assert!(notice(&a).contains("Close this view"), "{}", notice(&a));
}

// ---- the board's spinner ---------------------------------------------------

#[test]
fn board_animates_while_a_worker_runs_and_no_chat_streams() {
    let (mut a, turn) = running();
    for id in [1, 2] {
        a.update(event(row(RUN, id, WorkerStatus::Running)));
    }
    a.update(finish(turn));
    assert!(!a.animating(), "no chat streams: {:?}", a.streams());
    press(&mut a, "B");
    assert!(a.board().is_some());
    assert!(a.animating(), "a running tile needs the tick");
    let frame = a.anim_frame();
    a.update(AppEvent::AnimTick);
    assert_ne!(a.anim_frame(), frame, "the spinner advances");
    tap(&mut a, KeyCode::Esc);
    assert!(!a.animating(), "closed board, nothing animates");
}
