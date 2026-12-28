//! Typing to a tile and answering from it (task-board S5): a tile is picked
//! with Tab, `i` opens its input line, Enter sends the line to that agent
//! alone, and `y` / `n` answer an ask the tile showed whole.

use ratatui::{Terminal, backend::TestBackend, style::Modifier};

use super::chat_live::{chat_id, chat_of, composer, detection, ollama, ready_app, repeat};
use super::github_grant::tools_app;
use super::tiles::{screen, term_app};
use super::tool_approval::{announce, announce_now, decision, live, pending, read};
use super::*;
use crate::core::ai::orchestra::WorkerId;
use crate::core::{
    ai::{
        agents::{AgentKey, AgentState},
        chat::{
            approval::{ApprovalAsk, Origin, Reply},
            engine::Decision,
        },
        memory::local::port::{LocalReply, TasksReply},
    },
    pty::PtyEvent,
    tasks::{TaskId, launch::Link, store::Store},
};

const IN_CHAT: &str = "Answer it in its chat: Enter goes there";
const JUST_OPENED: &str = "Prompt just opened: answer again in a moment";

pub(super) fn tap(a: &mut App, code: KeyCode) -> Vec<Effect> {
    let_go();
    a.update(AppEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

pub(super) fn tap_char(a: &mut App, c: char) -> Vec<Effect> {
    tap(a, KeyCode::Char(c))
}

fn type_in(a: &mut App, text: &str) {
    for c in text.chars() {
        tap_char(a, c);
    }
}

pub(super) fn writes(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::WritePty(..)))
        .count()
}

pub(super) fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { pane, .. } if *pane == chat_id()))
        .count()
}

pub(super) fn notice(a: &App) -> String {
    a.notice().unwrap_or_default().to_owned()
}

pub(super) fn prompt(a: &App) -> Option<String> {
    Some(a.board()?.prompt(1000)?.0)
}

fn chat_mut(a: &mut App) -> &mut ChatState {
    (a.panes.get_mut(&chat_id()))
        .and_then(PaneState::chat_mut)
        .expect("the chat")
}

/// Opens the board on `a`, with no task, and loads it.
fn open_board(a: &mut App) {
    a.open_board();
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: chat_id(),
        seq: 1,
        repo: Some(REPO.into()),
        reply: TasksReply::Loaded(Store::empty()),
    }));
}

/// The chat of pane 2 launched for a task, the board open on its tile, on a
/// terminal wide enough for a short ask to be shown whole.
fn on_chat(a: App) -> App {
    on_chat_sized(a, (140, 30))
}

pub(super) fn on_chat_sized(mut a: App, (cols, rows): (u16, u16)) -> App {
    a.update(AppEvent::Resize { cols, rows });
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    open_board(&mut a);
    tap(&mut a, KeyCode::Tab);
    screen(&a, (cols, rows));
    seen_for_a_while();
    a
}

/// The user looks at the tile for longer than the delay of a question.
fn seen_for_a_while() {
    NOW_MS.with(|n| n.set(n.get() + 1_000));
}

/// A waiting chat tile, drawn and picked.
fn waiting(ask: ApprovalAsk) -> (App, u64) {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, ask);
    (on_chat(a), turn)
}

fn exec_cargo() -> ApprovalAsk {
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

fn long_read() -> ApprovalAsk {
    read(&format!("{}/note.txt", "a-long-folder/".repeat(24)))
}

/// How many cells of the screen are reversed: the picked tile's title.
fn reversed(a: &App) -> usize {
    let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
    let theme = crate::ui::theme::LazaroboxTheme::default();
    terminal.draw(|f| crate::ui::render(f, a, &theme)).unwrap();
    let buf = terminal.backend().buffer().clone();
    (buf.content.iter())
        .filter(|cell| cell.modifier.contains(Modifier::REVERSED))
        .count()
}

// ---- picking a tile ----------------------------------------------------------

#[test]
fn tab_moves_between_the_column_and_the_tiles() {
    let mut a = ready_app();
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    open_board(&mut a);
    assert!(!a.board().unwrap().tiles_focused());
    assert_eq!(reversed(&a), 0);
    assert_eq!(tap(&mut a, KeyCode::Tab), vec![]);
    let board = a.board().unwrap();
    assert!(board.tiles_focused());
    assert_eq!(board.selected_tile(), Some(AgentKey::Chat(chat_id())));
    assert!(reversed(&a) > 0, "the picked tile is marked");
    tap(&mut a, KeyCode::Tab);
    assert!(!a.board().unwrap().tiles_focused());
    assert_eq!(reversed(&a), 0);
}

#[test]
fn tab_with_no_tile_says_so() {
    // No chat at all: a chat opened by hand would have a tile.
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq: 1,
        repo: Some(REPO.into()),
        reply: TasksReply::Loaded(Store::empty()),
    }));
    assert!(a.board().is_some() && a.board_tiles().is_empty());
    tap(&mut a, KeyCode::Tab);
    assert!(!a.board().unwrap().tiles_focused());
    assert!(notice(&a).contains("no agent"), "{}", notice(&a));
}

#[test]
fn arrows_walk_the_tiles_and_stop_at_the_ends() {
    let mut a = ready_app();
    press(&mut a, "tn");
    press(&mut a, "c");
    let (first, second) = (chat_id(), a.focused());
    assert_ne!(first, second);
    a.task_links
        .insert(task_key(900), vec![Link::Chat(first), Link::Chat(second)]);
    open_board(&mut a);
    tap(&mut a, KeyCode::Tab);
    let picked = |a: &App| a.board().unwrap().selected_tile();
    assert_eq!(picked(&a), Some(AgentKey::Chat(first)));
    tap(&mut a, KeyCode::Down);
    assert_eq!(picked(&a), Some(AgentKey::Chat(second)));
    tap_char(&mut a, 'j');
    assert_eq!(picked(&a), Some(AgentKey::Chat(second)), "the last stays");
    tap_char(&mut a, 'k');
    assert_eq!(picked(&a), Some(AgentKey::Chat(first)));
    // In the column the arrows pick tasks again, not tiles.
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Down);
    assert_eq!(picked(&a), Some(AgentKey::Chat(first)));
}

#[test]
fn g_on_a_picked_tile_jumps_to_its_chat() {
    let mut a = ready_app();
    press(&mut a, "tn");
    assert_ne!(a.focused(), chat_id());
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    open_board(&mut a);
    tap(&mut a, KeyCode::Tab);
    assert_eq!(tap_char(&mut a, 'g'), vec![]);
    assert_eq!((a.focused(), a.input()), (chat_id(), InputMode::Terminal));
    assert!(a.board().is_none());
}

#[test]
fn with_no_task_i_y_and_n_do_nothing_and_plus_creates_one() {
    let mut a = ready_app();
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    open_board(&mut a);
    for c in ['i', 'y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert!(notice(&a).contains("+ creates"), "{c}: {}", notice(&a));
        assert_eq!(prompt(&a), None, "{c}");
    }
    tap_char(&mut a, '+');
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
}

// ---- the input line ----------------------------------------------------------

#[test]
fn i_opens_the_line_and_esc_leaves_it_with_nothing_kept() {
    let mut a = on_chat(ready_app());
    assert_eq!(tap_char(&mut a, 'i'), vec![]);
    let open = prompt(&a).expect("the line is open");
    assert!(open.starts_with("to "), "{open}");
    type_in(&mut a, "abc");
    assert_eq!(prompt(&a), Some(format!("{open}abc")));
    assert_eq!(tap(&mut a, KeyCode::Esc), vec![]);
    assert_eq!(prompt(&a), None);
    assert_eq!(a.input(), InputMode::Tasks, "the board stays open");
    tap_char(&mut a, 'i');
    assert_eq!(prompt(&a), Some(open), "unsent text is not kept");
}

#[test]
fn a_held_i_opens_the_line_once_and_types_nothing() {
    let mut a = on_chat(ready_app());
    let_go();
    a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Char('i'),
        KeyModifiers::NONE,
    )));
    let open = prompt(&a).expect("open");
    a.update(repeat(KeyCode::Char('i'), KeyModifiers::NONE));
    a.update(repeat(KeyCode::Char('i'), KeyModifiers::NONE));
    assert_eq!(prompt(&a), Some(open));
}

#[test]
fn enter_chat_sets_composer_then_chat_submit() {
    let mut a = on_chat(ready_app());
    tap_char(&mut a, 'i');
    type_in(&mut a, "fix the test");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(sends(&effects), 1, "{effects:?}");
    assert_eq!(writes(&effects), 0);
    assert_eq!(composer(&a), "", "the composer is the chat's again");
    assert_eq!(prompt(&a), None, "the line closed");
    assert!(a.board().is_some());
    assert!(format!("{:?}", chat_of(&a).entries()).contains("fix the test"));
}

#[test]
fn enter_refused_composer_nonempty() {
    let mut a = on_chat(ready_app());
    tap_char(&mut a, 'i');
    type_in(&mut a, "hello");
    chat_mut(&mut a).composer_mut().paste("my draft");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(effects, vec![]);
    assert_eq!(composer(&a), "my draft", "the draft is untouched");
    assert!(notice(&a).contains("draft"), "{}", notice(&a));
    assert!(prompt(&a).is_some_and(|p| p.ends_with("hello")), "kept");
}

#[test]
fn a_chat_that_cannot_take_the_text_now_keeps_it_in_the_line() {
    // Its prompt is not ready: the composer would park the text for later.
    let mut a = launched(80, 25).with_ai(ollama());
    a.update(AppEvent::EnginesDetected(detection(&["llama3:8b"])));
    press(&mut a, "c");
    assert_eq!(a.focused(), chat_id());
    let mut a = on_chat(a);
    tap_char(&mut a, 'i');
    type_in(&mut a, "hello");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(effects, vec![]);
    assert_eq!(composer(&a), "", "the composer is left as it was");
    assert!(a.waiting_sends.is_empty(), "nothing is parked");
    assert!(notice(&a).contains("not sent"), "{}", notice(&a));
    assert!(prompt(&a).is_some_and(|p| p.ends_with("hello")), "kept");
}

#[test]
fn text_waits_in_the_queue_of_a_chat_that_streams() {
    let (a, _) = live();
    let mut a = on_chat(a);
    tap_char(&mut a, 'i');
    type_in(&mut a, "next");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(sends(&effects), 0, "queued, not sent: {effects:?}");
    assert_eq!(composer(&a), "");
    assert_eq!(prompt(&a), None);
}

/// The line typed and sent from the board: the effects and the board.
fn send_line(a: &mut App, text: &str) -> Vec<Effect> {
    tap_char(a, 'i');
    type_in(a, text);
    tap(a, KeyCode::Enter)
}

fn refused_and_kept(a: &App, effects: &[Effect], text: &str) {
    assert_eq!(effects, vec![], "nothing sent");
    assert_eq!(composer(a), "", "the composer is untouched");
    assert!(!notice(a).is_empty(), "never silent");
    assert!(prompt(a).is_some_and(|p| p.ends_with(text)), "kept");
}

#[test]
fn a_chat_with_a_pending_grant_dialog_is_not_sent_to() {
    let mut a = tools_app();
    press(&mut a, "x");
    assert!(pending(&a).is_some(), "the dialog is open");
    let mut a = on_chat(a);
    let effects = send_line(&mut a, "go");
    refused_and_kept(&a, &effects, "go");
    assert!(pending(&a).is_some(), "the dialog is still there");
}

#[test]
fn a_chat_with_a_run_view_open_is_not_sent_to() {
    let mut a = on_chat(ready_app());
    let chat = chat_mut(&mut a);
    chat.set_orch_run(Some(RunId(1)));
    assert!(chat.open_run_view(WorkerId(1)));
    let effects = send_line(&mut a, "go");
    refused_and_kept(&a, &effects, "go");
}

#[test]
fn a_chat_with_the_failure_picker_open_is_not_sent_to() {
    let (mut a, _) = super::orchestra_run::alerted();
    a.update(key('p'));
    assert!(chat_mut(&mut a).orch_picker().is_some());
    let mut a = on_chat(a);
    let effects = send_line(&mut a, "go");
    refused_and_kept(&a, &effects, "go");
    assert!(chat_mut(&mut a).orch_picker().is_some());
}

#[test]
fn a_queued_line_names_the_task_of_the_tile() {
    let (a, _) = live();
    let mut a = on_chat(a);
    send_line(&mut a, "next");
    assert!(notice(&a).contains("queued for #900"), "{}", notice(&a));
    assert!(!notice(&a).contains("p0"), "{}", notice(&a));
}

#[test]
fn a_queued_line_for_a_tile_in_another_tab_never_says_pane_0() {
    let (a, _) = live();
    let mut a = on_chat(a);
    a.new_tab();
    assert!(
        !a.tab().tree.leaves().contains(&chat_id()),
        "the chat is in tab 1"
    );
    // The board is still on the chat's tile: send from it.
    let effects = send_line(&mut a, "next");
    let _ = effects;
    assert!(notice(&a).contains("queued for #900"), "{}", notice(&a));
    assert!(!notice(&a).contains("pane 0"), "{}", notice(&a));
}

#[test]
fn a_chat_waiting_for_its_folder_is_not_sent_to() {
    let mut a = on_chat(ready_app());
    a.opening.insert(chat_id());
    let effects = send_line(&mut a, "go");
    refused_and_kept(&a, &effects, "go");
}

#[test]
fn a_queued_line_says_it_waits_for_the_turn_to_end() {
    let (a, _) = live();
    let mut a = on_chat(a);
    let effects = send_line(&mut a, "next");
    assert_eq!(sends(&effects), 0);
    assert!(notice(&a).contains("queued for #900"), "{}", notice(&a));
    assert!(
        notice(&a).contains("sent when the turn ends"),
        "{}",
        notice(&a)
    );
}

#[test]
fn enter_terminal_writes_text_cr() {
    let (mut a, pane) = term_app("$ ");
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    type_in(&mut a, "yes");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(
        effects,
        vec![
            Effect::WritePty(pane, b"yes".to_vec()),
            Effect::WritePty(pane, b"\r".to_vec()),
        ]
    );
    assert_eq!(prompt(&a), None);
}

#[test]
fn enter_terminal_bracketed_paste() {
    let (mut a, pane) = term_app("$ ");
    a.update(AppEvent::Pty(
        pane,
        PtyEvent::Output(b"\x1b[?2004h".to_vec()),
    ));
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    type_in(&mut a, "yes");
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(
        effects,
        vec![
            Effect::WritePty(pane, b"\x1b[200~yes\x1b[201~".to_vec()),
            Effect::WritePty(pane, b"\r".to_vec()),
        ]
    );
}

#[test]
fn leading_slash_refused_notice() {
    let mut a = on_chat(ready_app());
    tap_char(&mut a, 'i');
    type_in(&mut a, "/agents");
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert!(notice(&a).contains('/'), "{}", notice(&a));
    assert_eq!(composer(&a), "");
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.agents.is_none(), "no command ran");
    assert!(prompt(&a).is_some_and(|p| p.ends_with("/agents")), "kept");
    // Not to a terminal either.
    let (mut a, _) = term_app("$ ");
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    type_in(&mut a, "  /quit");
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert!(notice(&a).contains('/'), "{}", notice(&a));
}

#[test]
fn empty_enter_noop() {
    let mut a = on_chat(ready_app());
    tap_char(&mut a, 'i');
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert!(!notice(&a).is_empty(), "never silent");
    assert!(prompt(&a).is_some(), "the line stays");
    type_in(&mut a, "   ");
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert_eq!(composer(&a), "");
}

#[test]
fn field_cap_512() {
    let mut a = on_chat(ready_app());
    tap_char(&mut a, 'i');
    let open = prompt(&a).unwrap().chars().count();
    a.update(AppEvent::Paste("a".repeat(600)));
    assert_eq!(prompt(&a).unwrap().chars().count(), open + 512);
    assert!(notice(&a).contains("512"), "{}", notice(&a));
    a.notice = None;
    tap_char(&mut a, 'b');
    assert_eq!(prompt(&a).unwrap().chars().count(), open + 512);
    assert!(notice(&a).contains("512"), "{}", notice(&a));
}

#[test]
fn a_paste_in_the_line_is_one_clean_line_and_reaches_no_pane() {
    let (mut a, _) = term_app("$ ");
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    let open = prompt(&a).unwrap();
    let effects = a.update(AppEvent::Paste("ls\nrm\x1b[2J".into()));
    assert_eq!(effects, vec![]);
    assert_eq!(prompt(&a), Some(format!("{open}ls rm[2J")));
}

#[test]
fn no_raw_passthrough() {
    let (mut a, pane) = term_app("$ ");
    // In navigation mode no key reaches the pane.
    for c in ['q', 'z', 'h'] {
        assert_eq!(writes(&tap_char(&mut a, c)), 0, "{c}");
    }
    tap(&mut a, KeyCode::Tab);
    for c in ['q', 'z', 'h'] {
        assert_eq!(writes(&tap_char(&mut a, c)), 0, "{c}");
    }
    // Typing in the line writes nothing until Enter.
    tap_char(&mut a, 'i');
    for c in "ls -la".chars() {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
    }
    tap(&mut a, KeyCode::Backspace);
    for code in [KeyCode::Left, KeyCode::Home, KeyCode::Tab, KeyCode::Up] {
        assert_eq!(writes(&tap(&mut a, code)), 0, "{code:?}");
    }
    let effects = tap(&mut a, KeyCode::Enter);
    assert_eq!(
        effects,
        vec![
            Effect::WritePty(pane, b"ls -l".to_vec()),
            Effect::WritePty(pane, b"\r".to_vec()),
        ]
    );
}

#[test]
fn input_mode_keeps_text_off_other_chats() {
    let mut a = ready_app();
    press(&mut a, "tn");
    press(&mut a, "c");
    let (first, second) = (chat_id(), a.focused());
    a.task_links
        .insert(task_key(900), vec![Link::Chat(first), Link::Chat(second)]);
    open_board(&mut a);
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    chat_mut(&mut a).composer_mut().paste("draft");
    let kept = chat_of(&a).composer().text();
    type_in(&mut a, "hello");
    assert_eq!(chat_of(&a).composer().text(), kept);
    assert!(prompt(&a).is_some_and(|p| p.ends_with("hello")));
}

#[test]
fn a_tile_that_ended_takes_no_text() {
    let (mut a, pane) = term_app("done\r\n");
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    tap(&mut a, KeyCode::Tab);
    assert_eq!(tap_char(&mut a, 'i'), vec![]);
    assert_eq!(prompt(&a), None);
    assert!(notice(&a).contains("ended"), "{}", notice(&a));
}

#[test]
fn letters_are_text_in_the_line_not_answers() {
    let (mut a, _) = waiting(read("note.txt"));
    tap_char(&mut a, 'i');
    let open = prompt(&a).unwrap();
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
    }
    assert_eq!(prompt(&a), Some(format!("{open}yn")));
    assert!(pending(&a).is_some(), "nothing was answered");
}

#[test]
fn tile_input_open() {
    let mut a = on_chat_sized(ready_app(), (80, 25));
    tap_char(&mut a, 'i');
    type_in(&mut a, "fix the failing test");
    insta::assert_snapshot!(screen(&a, (80, 25)).join("\n"));
}

// ---- answering ---------------------------------------------------------------

#[test]
fn y_approves_whole_view_only() {
    let (mut a, turn) = waiting(read("note.txt"));
    assert_eq!(a.agent_rows()[0].snap.state, AgentState::Waiting);
    let effects = tap_char(&mut a, 'y');
    assert_eq!(
        effects,
        vec![decision(turn, 1, Decision::Sent)],
        "{}",
        notice(&a)
    );
    assert_eq!(writes(&effects), 0);
    assert_eq!(pending(&a), None);
    assert_eq!(a.input(), InputMode::Tasks, "the board stays open");
}

#[test]
fn an_ask_wider_than_the_tile_is_refused_until_it_fits() {
    let (mut a, _) = waiting(long_read());
    let text = screen(&a, (140, 30)).join("\n");
    assert!(text.contains("answer in the chat"), "{text}");
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
        assert!(pending(&a).is_some(), "{c} leaves it pending");
    }
    // Drawn on a terminal wide enough to hold it, it is answered.
    a.update(AppEvent::Resize {
        cols: 200,
        rows: 25,
    });
    screen(&a, (200, 25));
    seen_for_a_while();
    tap_char(&mut a, 'n');
    assert_eq!(pending(&a), None);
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
fn full_view_refuses_y_and_n() {
    for ask in [
        ApprovalAsk::Panes {
            text: "pane 1: sh".into(),
        },
        ApprovalAsk::DriveGrant {
            folder: "/mnt/c/x".into(),
        },
    ] {
        let (mut a, _) = live();
        chat_mut(&mut a)
            .approvals_mut()
            .request(ask, Origin::Tool)
            .unwrap();
        let mut a = on_chat(a);
        for c in ['y', 'n'] {
            assert_eq!(tap_char(&mut a, c), vec![], "{c}");
            assert_eq!(notice(&a), IN_CHAT);
            assert!(chat_mut(&mut a).approvals().pending().is_some(), "{c}");
        }
    }
}

#[test]
fn an_ask_with_a_reason_or_a_notice_is_refused() {
    let (mut a, _) = live();
    chat_mut(&mut a)
        .approvals_mut()
        .request(exec_cargo(), Origin::Block)
        .unwrap();
    assert!(a.approval_prompt(chat_id()).unwrap().notice.is_some());
    let mut a = on_chat(a);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert_eq!(notice(&a), IN_CHAT);
    }
    assert!(chat_mut(&mut a).approvals().pending().is_some());
}

#[test]
fn stale_ask_notice() {
    let (mut a, turn) = waiting(read("a.txt"));
    // The ask is answered in the chat and another opens before the key.
    a.close_approval(chat_id(), Reply::Decline);
    announce(&mut a, turn, 2, read("b.txt"));
    let fresh = chat_mut(&mut a).approvals().pending().unwrap().id();
    assert_eq!(tap_char(&mut a, 'y'), vec![]);
    assert!(notice(&a).contains("changed"), "{}", notice(&a));
    assert_eq!(chat_mut(&mut a).approvals().pending().unwrap().id(), fresh);
    // Drawn again, the new ask can be answered.
    screen(&a, (140, 30));
    seen_for_a_while();
    assert_eq!(
        tap_char(&mut a, 'y'),
        vec![decision(turn, 2, Decision::Sent)]
    );
}

#[test]
fn not_armed_notice() {
    for c in ['y', 'n'] {
        let (mut a, turn) = live();
        announce_now(&mut a, turn, 1, read("note.txt"));
        // No pause before the key: the prompt is just open.
        a.update(AppEvent::Resize {
            cols: 140,
            rows: 30,
        });
        a.task_links
            .insert(task_key(900), vec![Link::Chat(chat_id())]);
        open_board(&mut a);
        a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Tab,
            KeyModifiers::NONE,
        )));
        screen(&a, (140, 30));
        let effects = a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Char(c),
            KeyModifiers::NONE,
        )));
        assert_eq!(effects, vec![], "{c}");
        assert_eq!(notice(&a), JUST_OPENED);
        assert!(pending(&a).is_some(), "{c} leaves it pending");
    }
}

#[test]
fn held_y_once() {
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
    screen(&a, (140, 30));
    assert_eq!(
        a.update(repeat(KeyCode::Char('y'), KeyModifiers::NONE)),
        vec![]
    );
    assert!(pending(&a).is_some(), "the hold never reaches the next ask");
}

#[test]
fn capital_y_never() {
    let (mut a, _) = waiting(read("a.txt"));
    for code in [KeyCode::Char('Y'), KeyCode::Char('y')] {
        let_go();
        a.notice = None;
        let effects = a.update(AppEvent::Key(KeyEvent::new(code, KeyModifiers::SHIFT)));
        assert_eq!(effects, vec![], "{code:?}");
        assert!(pending(&a).is_some(), "{code:?}");
        assert!(!notice(&a).is_empty(), "{code:?}");
    }
}

#[test]
fn y_on_terminal_tile_notice() {
    let (mut a, _) = term_app("$ ");
    tap(&mut a, KeyCode::Tab);
    for c in ['y', 'n'] {
        let effects = tap_char(&mut a, c);
        assert_eq!(effects, vec![], "{c}");
        assert!(
            notice(&a).contains("terminal agents have no approvals"),
            "{}",
            notice(&a)
        );
    }
}

#[test]
fn y_on_a_tile_that_is_not_waiting_says_so() {
    let (a, _) = live();
    let mut a = on_chat(a);
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![], "{c}");
        assert!(notice(&a).contains("not waiting"), "{}", notice(&a));
    }
}

#[test]
fn tile_ask_line() {
    let (a, _) = waiting(read("note.txt"));
    let text = screen(&a, (140, 30)).join("\n");
    assert!(!text.contains("answer in the chat"), "{text}");
    assert!(
        text.contains("┃send a file's text to the engine \u{b7} read note.txt"),
        "{text}"
    );
    insta::assert_snapshot!(text);
}

// #986: a worker's git ask is answered in its chat only: `y` and `n` on its
// task tile leave it pending and say so.
#[test]
fn a_workers_git_asks_are_not_answered_from_a_tile() {
    use super::orchestra_run::{RUN, event, row, running};
    for ask in super::agents::worker_git_asks() {
        let (mut a, turn) = running();
        a.update(event(row(
            RUN,
            1,
            crate::core::ai::orchestra::worker::WorkerStatus::Running,
        )));
        announce(&mut a, turn, 1, ask.clone());
        let mut a = on_chat_sized(a, (240, 30));
        for _ in 0..3 {
            if matches!(
                a.tasks.as_ref().and_then(|b| b.tile),
                Some(AgentKey::Worker(..))
            ) {
                break;
            }
            let on_tiles = usize::from(a.board().unwrap().tiles_focused());
            tap(&mut a, [KeyCode::Tab, KeyCode::Down][on_tiles]);
            screen(&a, (240, 30));
        }
        assert!(matches!(
            a.tasks.as_ref().and_then(|b| b.tile),
            Some(AgentKey::Worker(..))
        ));
        for c in ['y', 'n'] {
            assert_eq!(tap_char(&mut a, c), vec![], "{ask:?} {c}");
            assert_eq!(notice(&a), IN_CHAT, "{ask:?} {c}");
        }
        assert_eq!(pending(&a).map(|p| p.0), Some(ask));
    }
}

#[test]
fn b_on_a_picked_tile_opens_the_picker_of_its_task() {
    let mut a = ready_app();
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    open_board(&mut a);
    let mut store = Store::empty();
    for id in [5, 900] {
        store
            .tasks
            .push(crate::core::tasks::Task::new(TaskId(id), "t", 10).unwrap());
    }
    store.next_id = 901;
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: chat_id(),
        seq: 1,
        repo: Some(REPO.into()),
        reply: TasksReply::Loaded(store),
    }));
    tap(&mut a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused());
    tap_char(&mut a, 'b');
    let line = prompt(&a).unwrap_or_default();
    assert!(line.starts_with("#900 waits on: "), "{line}");
    assert!(line.contains("[#5 todo]"), "{line}");
}
