//! The agent overview in the app (agent-overview S1): `/agents` and
//! `Ctrl+Space A` open it, rows come from every tab, the keys select and
//! jump, and no key does nothing without saying so.

use super::chat_history::{conversation, listing, stores};
use super::chat_live::{chat_id, chat_of, composer, ready_app, repeat, type_text};
use super::orchestra_run::{RUN, event, halted, row, running};
use super::tool_approval::{announce, announce_now, decision, live, pending, read};
use super::*;
use crate::core::ai::{
    agents::{AgentKey, AgentState, Transition},
    chat::{
        approval::{ApprovalAsk, Origin, Reply},
        engine::{CallId, Decision},
    },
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
fn a_double_slash_agents_sends_the_message_not_the_panel() {
    let mut a = ready_app();
    type_text(&mut a, "//agents");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Terminal);
    let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
        panic!("one ChatSend: {effects:?}");
    };
    let last = request.messages.last().expect("the message");
    assert_eq!(last.content, "/agents");
}

#[test]
fn the_opening_is_not_stored_and_not_in_later_request_history() {
    let mut a = conversation();
    type_text(&mut a, "/agents");
    let opened = tap(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Agents);
    assert_eq!(sends(&opened), 0);
    assert!(stores(&opened).is_empty(), "{opened:?}");
    tap(&mut a, KeyCode::Esc);
    type_text(&mut a, "hello");
    let effects = tap(&mut a, KeyCode::Enter);
    let [Effect::ChatSend { request, .. }] = effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. }))
        .collect::<Vec<_>>()[..]
    else {
        panic!("one ChatSend: {effects:?}");
    };
    let contents: Vec<&str> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(contents, ["hello"], "no trace of the panel in the history");
    for cmd in stores(&effects) {
        assert!(!format!("{cmd:?}").contains("/agents"), "{cmd:?}");
    }
    assert_eq!(chat_of(&a).messages().count(), 1);
}

#[test]
fn ctrl_space_a_opens_the_overview_from_a_chat_showing_the_conversation_list() {
    let mut a = listing();
    assert!(chat_of(&a).list().is_some(), "the list is shown");
    let effects = open(&mut a);
    assert_eq!(a.input(), InputMode::Agents);
    assert_eq!(sends(&effects) + writes(&effects), 0, "{effects:?}");
    assert_eq!(a.agent_rows().len(), 1, "the chat itself is a row");
    tap(&mut a, KeyCode::Esc);
    assert!(chat_of(&a).list().is_some(), "closing leaves the list");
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

// ---- S2: answering from the panel -------------------------------------------

const IN_CHAT: &str = "Answer it in its chat: Enter goes there";
const JUST_OPENED: &str = "Prompt just opened: answer again in a moment";

fn chat_mut(a: &mut App) -> &mut ChatState {
    (a.panes.get_mut(&chat_id()))
        .and_then(PaneState::chat_mut)
        .expect("the chat")
}

/// What the renderer does before a key: it reads the rows and notes the ask.
fn draw(a: &App) {
    draw_in(a, 80, 25);
}

/// The same, on a terminal of `cols` by `rows`.
fn draw_in(a: &App, cols: u16, rows: u16) {
    let area = ratatui::layout::Rect::new(0, 0, cols, rows);
    assert!(a.agents_view(area).is_some(), "the panel is open");
}

/// A live chat with `ask` announced and armed, the panel open and drawn.
fn waiting(ask: ApprovalAsk) -> (App, u64) {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, ask);
    a.open_agents();
    draw(&a);
    (a, turn)
}

fn exec_ask() -> ApprovalAsk {
    ApprovalAsk::Exec {
        program: "cargo".into(),
        args: vec!["test".into()],
        cwd: ".".into(),
        script: None,
        timeout_secs: 120,
        cloud: false,
        earlier: None,
        unprotected: None,
        worker: None,
    }
}

#[test]
fn y_approves_ordinary_armed() {
    let (mut a, turn) = waiting(read("note.txt"));
    assert_eq!(a.agents_selected(), Some(0));
    assert_eq!(a.agent_rows()[0].snap.state, AgentState::Waiting);
    let effects = tap_char(&mut a, 'y');
    assert_eq!(effects, vec![decision(turn, 1, Decision::Sent)]);
    assert_eq!(writes(&effects), 0);
    assert_eq!(pending(&a), None);
    assert_eq!(a.input(), InputMode::Agents);
    assert_ne!(a.agent_rows()[0].snap.state, AgentState::Waiting);
}

#[test]
fn n_denies() {
    let (mut a, turn) = waiting(read("note.txt"));
    let effects = tap_char(&mut a, 'n');
    assert_eq!(
        effects,
        vec![decision(turn, 1, Decision::Denied("the user declined"))]
    );
    assert_eq!(pending(&a), None);
}

#[test]
fn not_armed_notice() {
    for c in ['y', 'n'] {
        let (mut a, turn) = live();
        announce_now(&mut a, turn, 1, read("note.txt"));
        a.open_agents();
        draw(&a);
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), JUST_OPENED);
        assert!(pending(&a).is_some(), "{c} leaves it pending");
    }
}

#[test]
fn y_on_non_waiting_notice() {
    let (mut a, _) = live();
    a.open_agents();
    draw(&a);
    assert_eq!(a.agent_rows()[0].snap.state, AgentState::Working);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert!(notice(&a).contains("not waiting"), "{}", notice(&a));
    }
    assert_eq!(pending(&a), None);
}

#[test]
fn full_view_refuses_y_and_n() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Panes {
        text: "pane 1: sh".into(),
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Tool)
        .unwrap();
    a.open_agents();
    draw(&a);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
        assert!(pending(&a).is_some(), "{c} leaves it pending");
    }
    // A kind that needs the full view is refused without any flag.
    let (mut b, _) = live();
    let ask = ApprovalAsk::DriveGrant {
        folder: "/mnt/c/x".into(),
    };
    chat_mut(&mut b)
        .approvals_mut()
        .request(ask, Origin::Block)
        .unwrap();
    b.open_agents();
    draw(&b);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut b, c), vec![], "{c}");
        assert_eq!(notice(&b), IN_CHAT);
        assert!(chat_mut(&mut b).approvals().pending().is_some());
    }
}

// Spec (Full-view asks): the kind decides, and the chat prompt is the same
// with the panel closed, open and drawn, and closed again.
#[test]
fn a_full_view_kind_keeps_its_chat_prompt_unchanged() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Panes {
        text: "pane 1: sh".into(),
    };
    assert!(ask.needs_full_view());
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Tool)
        .unwrap();
    let before = a.approval_prompt(chat_id()).expect("a prompt");
    a.open_agents();
    draw(&a);
    assert_eq!(a.approval_prompt(chat_id()), Some(before.clone()));
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.approval_prompt(chat_id()), Some(before));
    assert!(pending(&a).is_some());
}

#[test]
fn prompt_notice_refuses() {
    let (mut a, _) = live();
    chat_mut(&mut a)
        .approvals_mut()
        .request(exec_ask(), Origin::Block)
        .unwrap();
    assert!(a.approval_prompt(chat_id()).unwrap().notice.is_some());
    a.open_agents();
    draw(&a);
    assert!(a.agent_rows()[0].snap.ask.unwrap().full_view);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
    }
    assert!(chat_mut(&mut a).approvals().pending().is_some());
}

#[test]
fn queued_behind_other_ask_notice() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let own = chat_mut(&mut a)
        .approvals_mut()
        .request(read("a.txt"), Origin::Block)
        .unwrap();
    let ask = ApprovalAsk::WorkerRead {
        path: "b.txt".into(),
        label: "worker".into(),
        worker: WorkerKey {
            run: RUN,
            worker: WorkerId(1),
        },
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: false,
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request_call(ask, 1, crate::core::ai::chat::engine::CallId(2), None)
        .unwrap();
    a.open_agents();
    tap(&mut a, KeyCode::Down);
    draw(&a);
    assert_eq!(a.agent_rows()[1].snap.key, worker(1));
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert!(notice(&a).contains("behind"), "{}", notice(&a));
    assert_eq!(chat_mut(&mut a).approvals().pending().unwrap().id(), own);
}

#[test]
fn stale_ask_changed_notice() {
    let (mut a, turn) = waiting(read("a.txt"));
    // The ask is answered in the chat and another one opens before the key.
    a.close_approval(chat_id(), Reply::Decline);
    announce(&mut a, turn, 2, read("b.txt"));
    let fresh = chat_mut(&mut a).approvals().pending().unwrap().id();
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert!(notice(&a).contains("changed"), "{}", notice(&a));
    assert_eq!(chat_mut(&mut a).approvals().pending().unwrap().id(), fresh);
    // Drawn again, the new ask can be answered.
    draw(&a);
    assert_eq!(
        tap_char(&mut a, 'y'),
        vec![decision(turn, 2, Decision::Sent)]
    );
}

#[test]
fn held_y_answers_once() {
    let (mut a, turn) = waiting(read("a.txt"));
    assert_eq!(
        a.update(repeat(KeyCode::Char('y'), KeyModifiers::NONE)),
        vec![]
    );
    assert!(pending(&a).is_some(), "a repeat never answers");
    assert_eq!(
        tap_char(&mut a, 'y'),
        vec![decision(turn, 1, Decision::Sent)]
    );
    announce(&mut a, turn, 2, read("b.txt"));
    draw(&a);
    assert_eq!(
        a.update(repeat(KeyCode::Char('y'), KeyModifiers::NONE)),
        vec![]
    );
    assert!(pending(&a).is_some(), "the hold never reaches the next ask");
}

#[test]
fn capital_y_never_approves() {
    let (mut a, _) = waiting(read("a.txt"));
    let_go();
    let effects = a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Char('Y'),
        KeyModifiers::SHIFT,
    )));
    assert_eq!(effects, vec![]);
    assert!(pending(&a).is_some());
    assert!(!notice(&a).is_empty());
    let_go();
    let effects = a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Char('y'),
        KeyModifiers::SHIFT,
    )));
    assert_eq!(effects, vec![]);
    assert!(pending(&a).is_some(), "a shifted y is no y");
}

#[test]
fn s1_y_notice_answer_in_chat() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    chat_mut(&mut a).set_orch_alert(Some(crate::core::ai::chat::OrchAlert {
        run: RUN,
        worker: WorkerId(1),
        class: crate::core::ai::orchestra::worker::ErrorClass::RateLimit,
        text: String::new(),
    }));
    a.open_agents();
    draw(&a);
    assert_eq!(a.agent_rows()[0].snap.state, AgentState::Waiting);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
    }
}

#[test]
fn jump_then_answer_in_chat() {
    let (mut a, turn) = waiting(read("a.txt"));
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

#[test]
fn notices_hold_no_content() {
    let (mut a, turn) = live();
    let why = Some("contains restored personal data".to_owned());
    chat_mut(&mut a)
        .approvals_mut()
        .request_call(read("secret-token.txt"), turn, CallId(1), why)
        .unwrap();
    a.open_agents();
    draw(&a);
    tap_char(&mut a, 'y');
    assert!(!notice(&a).contains("secret-token"));
    assert!(!format!("{:?}", a.agent_rows()[0].snap).contains("secret-token"));
}

#[test]
fn the_ask_summary_is_the_chat_prompt_on_one_line() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, read("note.txt"));
    let prompt = a.approval_prompt(chat_id()).unwrap();
    a.open_agents();
    let summary = a.agent_rows()[0].summary.clone().expect("a summary");
    assert_eq!(
        summary,
        format!("{} \u{b7} {}", prompt.target, prompt.command)
    );
    assert!(!summary.contains('\n'));
}

fn long_read() -> ApprovalAsk {
    read(&format!("{}/note.txt", "a-long-folder/".repeat(4)))
}

#[test]
fn a_command_longer_than_the_ask_line_is_refused() {
    let (mut a, _) = live();
    chat_mut(&mut a)
        .approvals_mut()
        .request(long_read(), Origin::Block)
        .unwrap();
    a.open_agents();
    draw(&a);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
        assert!(pending(&a).is_some(), "{c} leaves it pending");
    }
    // The same ask on a wide terminal fits the line and is answered.
    draw_in(&a, 200, 25);
    tap_char(&mut a, 'n');
    assert_eq!(pending(&a), None, "it was answered");
}

#[test]
fn the_summary_of_a_row_that_does_not_fit_marks_it_full_view() {
    let (mut a, _) = live();
    chat_mut(&mut a)
        .approvals_mut()
        .request(long_read(), Origin::Block)
        .unwrap();
    a.open_agents();
    let area = ratatui::layout::Rect::new(0, 0, 80, 25);
    let (rows, at) = a.agents_view(area).unwrap();
    assert!(rows[at.unwrap()].snap.ask.unwrap().full_view);
}

#[test]
fn a_panes_ask_is_refused() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Panes { text: "x".into() };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Tool)
        .unwrap();
    a.open_agents();
    draw(&a);
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert_eq!(notice(&a), IN_CHAT);
    assert!(pending(&a).is_some());
}

#[test]
fn y_is_refused_when_the_ask_line_is_not_drawn() {
    for rows in [2, 3, 4] {
        let (mut a, _) = live();
        chat_mut(&mut a)
            .approvals_mut()
            .request(read("note.txt"), Origin::Block)
            .unwrap();
        a.open_agents();
        draw_in(&a, 80, rows);
        assert_eq!(tap_char(&mut a, 'y'), vec![], "{rows} rows");
        assert_eq!(notice(&a), IN_CHAT, "{rows} rows");
        assert!(pending(&a).is_some(), "{rows} rows");
    }
}

#[test]
fn no_summary_is_a_blind_answer() {
    let (mut a, _) = live();
    chat_mut(&mut a)
        .approvals_mut()
        .request(read("note.txt"), Origin::Block)
        .unwrap();
    a.open_agents();
    draw(&a);
    let mut row = a.agent_rows()[0].clone();
    row.summary = None;
    assert!(!row.snap.ask.unwrap().full_view);
    assert_eq!(
        a.answer_refusal(&row, &a.agents.as_ref().unwrap().drawn),
        Some(IN_CHAT)
    );
}

#[test]
fn a_prompt_with_a_reason_is_refused() {
    let (mut a, turn) = live();
    let why = Some("contains restored personal data".to_owned());
    chat_mut(&mut a)
        .approvals_mut()
        .request_call(read("note.txt"), turn, CallId(1), why)
        .unwrap();
    a.open_agents();
    draw(&a);
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert_eq!(notice(&a), IN_CHAT);
}

#[test]
fn an_ask_that_changed_after_the_draw_is_refused() {
    let (mut a, _) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let own = chat_mut(&mut a)
        .approvals_mut()
        .request(read("a.txt"), Origin::Block)
        .unwrap();
    a.open_agents();
    draw(&a);
    // A worker ask queues behind it: the prompt now says "(1 waiting)".
    let ask = ApprovalAsk::WorkerRead {
        path: "b.txt".into(),
        label: "worker".into(),
        worker: WorkerKey {
            run: RUN,
            worker: WorkerId(1),
        },
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: false,
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request_call(ask, 1, CallId(2), None)
        .unwrap();
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert!(notice(&a).contains("changed"), "{}", notice(&a));
    assert_eq!(chat_mut(&mut a).approvals().pending().unwrap().id(), own);
}

#[test]
fn a_run_ask_of_a_chat_in_another_tab_is_refused() {
    let mut a = two_tabs();
    let ask = ApprovalAsk::Run {
        command: "ls".into(),
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Block)
        .unwrap();
    a.open_agents();
    draw(&a);
    assert_eq!(a.agent_rows()[0].snap.key, AgentKey::Chat(chat_id()));
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert_eq!(notice(&a), IN_CHAT);
    assert!(chat_mut(&mut a).approvals().pending().is_some());
}

#[test]
fn a_tab_in_the_summary_is_a_space() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Run {
        command: "a\tb".into(),
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Block)
        .unwrap();
    a.open_agents();
    let summary = a.agent_rows()[0].summary.clone().expect("a summary");
    assert!(summary.starts_with("a b · "), "{summary:?}");
}

#[test]
fn a_multi_line_summary_is_full_view() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Run {
        command: "a\nb".into(),
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Block)
        .unwrap();
    a.open_agents();
    assert!(a.agent_rows()[0].snap.ask.unwrap().full_view);
}

#[test]
fn a_tab_in_the_summary_is_full_view() {
    let (mut a, _) = live();
    let ask = ApprovalAsk::Run {
        command: "a\tb".into(),
    };
    chat_mut(&mut a)
        .approvals_mut()
        .request(ask, Origin::Block)
        .unwrap();
    a.open_agents();
    draw(&a);
    assert!(a.agent_rows()[0].snap.ask.unwrap().full_view);
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert_eq!(notice(&a), IN_CHAT);
    assert!(pending(&a).is_some());
}

#[test]
fn a_resize_after_the_draw_refuses_y_until_the_next_draw() {
    let (mut a, _) = waiting(read("note.txt"));
    a.update(AppEvent::Resize {
        cols: 100,
        rows: 30,
    });
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert_eq!(notice(&a), "That ask changed: check it and answer again");
    assert!(pending(&a).is_some());
}

// ---- S3: alerts -------------------------------------------------------------

use crate::core::ai::config::NotifyMode;

fn advance(ms: u64) {
    NOW_MS.with(|n| n.set(n.get() + ms));
}

/// The notices among `effects`: body and whether they ring the bell.
fn notices(effects: &[Effect]) -> Vec<(String, bool)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Notify { body, bell, .. } => Some((body.clone(), *bell)),
            _ => None,
        })
        .collect()
}

/// Only the alert effects (`Notify`, `Bell`) of `effects`.
fn only_alerts(effects: Vec<Effect>) -> Vec<Effect> {
    effects
        .into_iter()
        .filter(|e| matches!(e, Effect::Notify { .. } | Effect::Bell))
        .collect()
}

fn bells(effects: &[Effect]) -> usize {
    effects.iter().filter(|e| **e == Effect::Bell).count()
}

/// An orchestra run of workers 1..=3 in the chat of pane 2, the user looking
/// at the shell, with `mode` as `[ai] notify`.
fn alerting(mode: NotifyMode) -> (App, u64) {
    let (mut a, turn) = running();
    a.ai.set_notify(mode);
    for id in [1, 2, 3] {
        a.update(event(row(RUN, id, WorkerStatus::Running)));
    }
    a.set_focus(PaneId::FIRST);
    (a, turn)
}

fn finish(a: &mut App, id: u32, status: WorkerStatus) -> Vec<Effect> {
    a.update(event(row(RUN, id, status)))
}

#[test]
fn three_finishes_one_notice_after_the_window() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    for id in [1, 2, 3] {
        assert_eq!(
            only_alerts(finish(&mut a, id, WorkerStatus::Done)),
            vec![],
            "{id}"
        );
        advance(1_000);
    }
    assert!(
        a.memory_waiting(),
        "the tick is armed while the window is open"
    );
    assert_eq!(
        only_alerts(a.update(AppEvent::MemoryTick)),
        vec![],
        "still open"
    );
    advance(3_000);
    assert_eq!(
        notices(&a.update(AppEvent::MemoryTick)),
        vec![("3 workers finished".to_owned(), false)]
    );
    assert!(!a.memory_waiting());
    advance(10_000);
    assert_eq!(only_alerts(a.update(AppEvent::MemoryTick)), vec![], "once");
}

#[test]
fn a_worker_failure_alerts_at_once_without_bell() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    let effects = finish(&mut a, 1, WorkerStatus::Failed);
    assert_eq!(
        notices(&effects),
        vec![("Agent failed in pane 2".to_owned(), false)]
    );
    assert_eq!(bells(&effects), 0);
}

#[test]
fn cancelled_and_timed_out_workers_never_alert() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    assert_eq!(
        only_alerts(finish(&mut a, 1, WorkerStatus::Cancelled)),
        vec![]
    );
    assert_eq!(
        only_alerts(finish(&mut a, 2, WorkerStatus::TimedOut)),
        vec![]
    );
    assert!(!a.memory_waiting());
}

#[test]
fn a_watched_chat_never_alerts() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    a.set_focus(chat_id());
    assert_eq!(only_alerts(finish(&mut a, 1, WorkerStatus::Failed)), vec![]);
    finish(&mut a, 2, WorkerStatus::Done);
    assert!(!a.memory_waiting(), "a watched finish opens no window");
}

#[test]
fn an_approval_in_an_unwatched_chat_alerts_once() {
    let (mut a, turn) = live();
    a.ai.set_notify(NotifyMode::Auto);
    a.set_focus(PaneId::FIRST);
    let effects = announce(&mut a, turn, 1, read("note.txt"));
    assert_eq!(
        notices(&effects),
        vec![("Agent waiting for you in pane 2".to_owned(), false)]
    );
    assert_eq!(bells(&effects), 0);
}

#[test]
fn several_alerts_one_tick_none_lost() {
    let (mut a, turn) = alerting(NotifyMode::Auto);
    finish(&mut a, 1, WorkerStatus::Done);
    advance(5_000);
    // The window is over; the same update brings an approval wait.
    let effects = announce_now(&mut a, turn, 1, read("note.txt"));
    let got = notices(&effects);
    assert_eq!(got.len(), 2, "{effects:?}");
    assert!(got.contains(&("Worker finished in pane 2".to_owned(), false)));
    assert!(got.contains(&("Agent waiting for you in pane 2".to_owned(), false)));
}

// One update raising several urgent alerts folds them into one notice that
// counts each distinct (pane, kind): none is lost inside the count.
#[test]
fn urgent_alerts_of_one_update_fold_with_none_lost() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    let waiting = Transition {
        key: AgentKey::Chat(chat_id()),
        from: Some(AgentState::Working),
        to: AgentState::Waiting,
    };
    let now = a.now();
    // A wait and a failure of the same pane are two alerts; a repeat of the
    // failure is not a third.
    let changes = [waiting, failed(worker(1)), failed(worker(2))];
    assert_eq!(
        notices(&a.agent_alerts(&changes, now)),
        vec![("2 agents need you".to_owned(), false)]
    );
    let more = [
        waiting,
        failed(worker(1)),
        failed(AgentKey::Worker(
            PaneId::for_test(10),
            WorkerKey {
                run: RUN,
                worker: WorkerId(1),
            },
        )),
    ];
    assert_eq!(
        notices(&a.agent_alerts(&more, now)),
        vec![("3 agents need you".to_owned(), false)]
    );
}

#[test]
fn redraw_open_overview_no_realert() {
    let (mut a, turn) = live();
    a.ai.set_notify(NotifyMode::Auto);
    a.set_focus(PaneId::FIRST);
    assert_eq!(
        notices(&announce(&mut a, turn, 1, read("note.txt"))).len(),
        1
    );
    let resized = a.update(AppEvent::Resize {
        cols: 100,
        rows: 30,
    });
    assert_eq!(only_alerts(resized), vec![]);
    assert_eq!(notices(&open(&mut a)), vec![]);
    draw(&a);
    assert_eq!(only_alerts(a.update(AppEvent::MemoryTick)), vec![]);
    assert_eq!(only_alerts(a.update(AppEvent::AnimTick)), vec![]);
}

#[test]
fn alert_then_overview_agrees() {
    let (mut a, turn) = live();
    a.ai.set_notify(NotifyMode::Auto);
    a.set_focus(PaneId::FIRST);
    announce(&mut a, turn, 1, read("note.txt"));
    let effects = a.open_agents();
    assert_eq!(notices(&effects), vec![]);
    let rows = a.agent_rows();
    assert_eq!(rows[0].snap.key, AgentKey::Chat(chat_id()));
    assert_eq!(rows[0].snap.state, AgentState::Waiting);
    assert!(rows[0].snap.ask.is_some(), "marked");
}

#[test]
fn bell_mode_agent_alert_rings() {
    let (mut a, turn) = live();
    a.ai.set_notify(NotifyMode::Bell);
    a.set_focus(PaneId::FIRST);
    assert_eq!(
        only_alerts(announce(&mut a, turn, 1, read("note.txt"))),
        [Effect::Bell]
    );
}

#[test]
fn bell_mode_grouped_one_bell() {
    let (mut a, _) = alerting(NotifyMode::Bell);
    for id in [1, 2, 3] {
        assert_eq!(only_alerts(finish(&mut a, id, WorkerStatus::Done)), vec![]);
    }
    advance(5_000);
    let effects = only_alerts(a.update(AppEvent::MemoryTick));
    assert_eq!(effects, [Effect::Bell]);
}

#[test]
fn off_mode_silent() {
    let (mut a, turn) = alerting(NotifyMode::Off);
    assert_eq!(only_alerts(finish(&mut a, 1, WorkerStatus::Failed)), vec![]);
    finish(&mut a, 2, WorkerStatus::Done);
    advance(5_000);
    assert_eq!(only_alerts(a.update(AppEvent::MemoryTick)), vec![]);
    assert_eq!(
        only_alerts(announce_now(&mut a, turn, 1, read("note.txt"))),
        vec![]
    );
}

// ---- S3: review fixes ---------------------------------------------------------

#[test]
fn one_halt_in_an_unwatched_pane_alerts_once() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    let effects = a.update(event(halted(RUN, "boom")));
    assert_eq!(
        notices(&effects),
        vec![("Agent waiting for you in pane 2".to_owned(), false)]
    );
}

#[test]
fn many_failures_of_one_pane_in_one_update_are_one_plain_notice() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    let changes: Vec<_> = (1..=8).map(|n| failed(worker(n))).collect();
    let now = a.now();
    assert_eq!(
        notices(&a.agent_alerts(&changes, now)),
        vec![("Agent failed in pane 2".to_owned(), false)]
    );
}

#[test]
fn a_storm_across_panes_in_one_update_is_one_notice_with_a_count() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    let changes: Vec<_> = (10..18)
        .map(|n| {
            let key = WorkerKey {
                run: RUN,
                worker: WorkerId(1),
            };
            failed(AgentKey::Worker(PaneId::for_test(n), key))
        })
        .collect();
    let now = a.now();
    assert_eq!(
        notices(&a.agent_alerts(&changes, now)),
        vec![("8 agents need you".to_owned(), false)]
    );
}

fn failed(key: AgentKey) -> Transition {
    Transition {
        key,
        from: Some(AgentState::Working),
        to: AgentState::Failed,
    }
}

#[test]
fn a_lost_alert_says_so_once_then_shows_the_alert() {
    let (mut a, _) = alerting(NotifyMode::Auto);
    a.update(AppEvent::AlertUnshown("Agent failed in pane 2".to_owned()));
    let first = notice(&a);
    assert!(first.contains("Desktop notices unavailable"), "{first}");
    assert!(first.contains("Agent failed in pane 2"), "{first}");
    a.update(AppEvent::AlertUnshown("Agent failed in pane 3".to_owned()));
    assert_eq!(notice(&a), "Agent failed in pane 3");
}

// ---- the board's spinner ---------------------------------------------------

#[test]
fn board_animates_while_a_worker_runs_and_no_chat_streams() {
    let (mut a, turn) = running();
    for id in [1, 2] {
        a.update(event(row(RUN, id, WorkerStatus::Running)));
    }
    a.update(super::chat_live::finish(turn));
    assert!(!a.animating(), "no chat streams: {:?}", a.streams());
    press(&mut a, "B");
    assert!(a.board().is_some());
    assert!(a.animating(), "a running tile needs the tick");
    let frame = a.anim_frame();
    a.update(AppEvent::AnimTick);
    assert_ne!(a.anim_frame(), frame, "the spinner advances");
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    assert!(!a.animating(), "closed board, nothing animates");
}

/// The git asks a worker raises (#986, #979): add, commit and branch delete.
pub(super) fn worker_git_asks() -> Vec<ApprovalAsk> {
    use crate::core::ai::chat::review::CommitReview;
    let key = WorkerKey::for_test(7, 1);
    let who = || (key, "2/3 code ollama>llama3:8b".to_owned());
    let facts = (
        "m",
        None,
        &[][..],
        &b"diff --git a/a b/a\n@@ -1 +1 @@\n-a\n+b\n"[..],
    );
    vec![
        ApprovalAsk::GitAdd {
            paths: "a.rs".into(),
            files: Some(1),
            worker: Some(who()),
            listing: None,
            folder: None,
        },
        ApprovalAsk::Commit(std::sync::Arc::new(CommitReview::by_worker(
            facts,
            &["a".to_owned()],
            (who().0, who().1),
        ))),
        ApprovalAsk::GitBranchDelete {
            branch: "feat/x".into(),
            commit: "0123456789abcdef".into(),
            unmerged: None,
            worker: Some(who()),
            folder: None,
        },
        super::tool_approval::remote_ask(Some(who())),
        // #973 S4: the push of a worker is answered in the chat only, too.
        super::tool_approval::remote_ask_of(
            crate::core::ai::tools::git::remote::RemoteOp::Push,
            Some(who()),
        ),
    ]
}

/// A running worker of the orchestrated chat with `ask` pending, the panel
/// open, drawn and on the worker's row.
pub(super) fn waiting_worker(ask: ApprovalAsk) -> (App, u64) {
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    announce(&mut a, turn, 1, ask);
    a.open_agents();
    draw_in(&a, 220, 25);
    let at = (a.agent_rows().iter())
        .position(|r| {
            r.snap.state == AgentState::Waiting && matches!(r.snap.key, AgentKey::Worker(..))
        })
        .expect("the worker row waits");
    for _ in 0..at {
        tap(&mut a, KeyCode::Down);
    }
    draw_in(&a, 220, 25);
    (a, turn)
}

// #986: a worker's git ask is answered in its chat only: `y` and `n` from the
// agents panel leave it pending and say so.
#[test]
fn a_workers_git_asks_are_not_answered_from_the_panel() {
    for ask in worker_git_asks() {
        let (mut a, _) = waiting_worker(ask.clone());
        for c in ['y', 'n'] {
            assert_eq!(tap_char(&mut a, c), vec![], "{ask:?} {c}");
            assert_eq!(notice(&a), IN_CHAT, "{ask:?} {c}");
        }
        assert_eq!(pending(&a).map(|p| p.0), Some(ask));
    }
}
