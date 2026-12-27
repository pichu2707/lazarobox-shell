//! Closing the task board takes two deliberate steps, a held key never closes
//! it, and reopening it returns to where the user was.

use super::chat_live::{chat_id, ready_app};
use super::tasks::{
    answer, close_board as close, merged_reply, open_merge, own, settled, store, the_save,
};
use super::tile_input::{tap, tap_char};
use super::*;
use crate::core::{
    ai::{
        agents::AgentKey,
        memory::local::port::{LocalReply, TasksReply},
    },
    tasks::{TaskId, launch::Link, store::ReadOnly},
};

const HINT: &str = "Esc again closes the board";

fn open(titles: &[&str]) -> App {
    let mut a = launched(140, 30);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(store(titles)),
    ));
    a
}

fn ctrl_c() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL))
}

fn kind(code: KeyCode, kind: KeyEventKind) -> AppEvent {
    let mut key = KeyEvent::new(code, KeyModifiers::NONE);
    key.kind = kind;
    AppEvent::Key(key)
}

fn selected_of(a: &App) -> Option<TaskId> {
    super::tasks::selected(a)
}

/// A chat tile picked on a board that lists three tasks.
fn on_tile() -> App {
    let mut a = ready_app();
    a.update(AppEvent::Resize {
        cols: 140,
        rows: 30,
    });
    a.task_links
        .insert(task_key(900), vec![Link::Chat(chat_id())]);
    a.open_board();
    let seq = own(&a);
    a.update(answer(
        seq,
        chat_id(),
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    tap(&mut a, KeyCode::Tab);
    assert!(a.board().is_some_and(|b| b.tiles_focused()));
    a
}

#[test]
fn one_esc_keeps_the_board_and_says_how_to_close_it() {
    let mut a = open(&["a"]);
    assert_eq!(tap(&mut a, KeyCode::Esc), vec![]);
    assert_eq!(a.input(), InputMode::Tasks);
    assert_eq!(a.notice(), Some(HINT));
}

#[test]
fn two_esc_close_the_board() {
    let mut a = open(&["a"]);
    close(&mut a);
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.board().is_none());
}

#[test]
fn another_key_between_two_esc_disarms_the_close() {
    let mut a = open(&["a", "b"]);
    tap(&mut a, KeyCode::Esc);
    tap_char(&mut a, 'j');
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Tasks);
    assert_eq!(a.notice(), Some(HINT), "armed again, not closed");
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn ctrl_c_arms_and_either_key_confirms() {
    let mut a = open(&["a"]);
    let_go();
    a.update(ctrl_c());
    assert_eq!(a.input(), InputMode::Tasks);
    assert_eq!(a.notice(), Some(HINT));
    let_go();
    a.update(ctrl_c());
    assert_eq!(a.input(), InputMode::Terminal);

    let mut a = open(&["a"]);
    tap(&mut a, KeyCode::Esc);
    let_go();
    a.update(ctrl_c());
    assert_eq!(a.input(), InputMode::Terminal, "Esc then Ctrl+C closes");

    let mut a = open(&["a"]);
    let_go();
    a.update(ctrl_c());
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Terminal, "Ctrl+C then Esc closes");
}

#[test]
fn esc_on_the_tiles_goes_back_to_the_column() {
    let mut a = on_tile();
    assert_eq!(tap(&mut a, KeyCode::Esc), vec![]);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
    assert_ne!(a.notice(), Some(HINT), "nothing is armed yet");
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.notice(), Some(HINT));
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn ctrl_c_on_the_tiles_acts_like_esc() {
    let mut a = on_tile();
    let_go();
    a.update(ctrl_c());
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
}

#[test]
fn the_hold_that_cancelled_a_dialog_does_not_arm_or_close() {
    let mut a = open(&["a"]);
    tap_char(&mut a, '+');
    assert!(a.board().is_some_and(|b| b.prompt(1000).is_some()));
    // One Esc cancels the field; its repeats come as fast Presses.
    at(&mut a, 5_000, esc());
    assert!(a.board().is_some_and(|b| b.prompt(1000).is_none()));
    for ms in [5_030, 5_060, 5_090, 5_120, 5_150] {
        at(&mut a, ms, esc());
        assert_eq!(a.input(), InputMode::Tasks, "{ms}");
        assert_ne!(a.notice(), Some(HINT), "{ms}");
    }
    // The same hold as repeat events.
    let mut a = open(&["a"]);
    tap_char(&mut a, '+');
    at(&mut a, 5_000, esc());
    for ms in [5_500, 5_530, 5_560] {
        at(&mut a, ms, kind(KeyCode::Esc, KeyEventKind::Repeat));
        assert_eq!(a.input(), InputMode::Tasks, "{ms}");
        assert_ne!(a.notice(), Some(HINT), "{ms}");
    }
    // A new press after the hold arms; it does not close.
    at(&mut a, 6_000, esc());
    assert_eq!(a.notice(), Some(HINT));
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn a_hold_in_the_column_arms_once_and_never_closes() {
    for repeats in [KeyEventKind::Repeat, KeyEventKind::Press] {
        let mut a = open(&["a"]);
        at(&mut a, 5_000, esc());
        assert_eq!(a.notice(), Some(HINT));
        for ms in [5_030, 5_060, 5_090, 5_120] {
            at(&mut a, ms, kind(KeyCode::Esc, repeats));
            assert_eq!(a.input(), InputMode::Tasks, "{repeats:?} {ms}");
            assert_eq!(a.notice(), Some(HINT), "the hint stays on screen");
        }
        // Let go, press again: that is the confirmation.
        at(&mut a, 6_000, esc());
        assert_eq!(a.input(), InputMode::Terminal, "{repeats:?}");
    }
}

#[test]
fn a_hold_of_ctrl_c_never_closes() {
    let mut a = open(&["a"]);
    at(&mut a, 5_000, ctrl_c());
    at(&mut a, 5_030, ctrl_c());
    at(&mut a, 5_060, ctrl_c());
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn a_tap_after_the_hold_window_confirms() {
    let mut a = open(&["a"]);
    at(&mut a, 5_000, esc());
    // 150 ms later is a second tap, not a hold.
    at(&mut a, 5_150, esc());
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn an_answer_that_replaces_the_notice_disarms_the_close() {
    let mut a = open(&["a"]);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.notice(), Some(HINT));
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Conflict(store(&["a", "b"])),
    ));
    assert_ne!(a.notice(), Some(HINT));
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Tasks, "the screen did not say so");
    assert_eq!(a.notice(), Some(HINT));
}

#[test]
fn a_paste_disarms_the_close() {
    let mut a = open(&["a"]);
    tap(&mut a, KeyCode::Esc);
    a.update(AppEvent::Paste("x".into()));
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn a_board_with_no_repo_stays_open_and_closes_in_two_steps() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(seq, PaneId::FIRST, super::tasks::refused()));
    assert_eq!(a.input(), InputMode::Tasks);
    close(&mut a);
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn reopening_returns_to_the_selected_task() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    assert_eq!(selected_of(&a), Some(TaskId(3)));
    close(&mut a);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert_eq!(selected_of(&a), Some(TaskId(3)));
    // Nothing armed comes back with it.
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn a_selection_moved_after_the_restore_is_left_alone() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    close(&mut a);
    press(&mut a, "B");
    let seq = own(&a);
    let load = || TasksReply::Loaded(store(&["a", "b", "c"]));
    a.update(answer(seq, PaneId::FIRST, load()));
    tap_char(&mut a, 'k');
    a.update(answer(seq, PaneId::FIRST, load()));
    assert_eq!(selected_of(&a), Some(TaskId(2)));
}

#[test]
fn a_task_that_is_gone_falls_back_to_the_first() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    close(&mut a);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["a", "b"])),
    ));
    assert_eq!(selected_of(&a), Some(TaskId(1)));
}

#[test]
fn another_repository_gets_the_default() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    close(&mut a);
    a.update(AppEvent::Cwd(PaneId::FIRST, "/other".into()));
    press(&mut a, "B");
    let seq = own(&a);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo: Some("/other".into()),
        reply: TasksReply::Loaded(store(&["a", "b", "c"])),
    }));
    assert_eq!(selected_of(&a), Some(TaskId(1)));
}

#[test]
fn a_board_left_from_its_tiles_opens_on_the_column_with_the_task() {
    let mut a = on_tile();
    let key = AgentKey::Chat(chat_id());
    assert_eq!(a.board().and_then(|b| b.selected_tile()), Some(key));
    // Esc to the column, down to task 2, Tab to the tiles again.
    tap(&mut a, KeyCode::Esc);
    tap_char(&mut a, 'j');
    tap(&mut a, KeyCode::Tab);
    close_from_tiles(&mut a);
    a.open_board();
    let seq = own(&a);
    a.update(answer(
        seq,
        chat_id(),
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert!(!a.board().expect("open").tiles_focused());
    assert_eq!(selected_of(&a), Some(TaskId(2)));
}

/// Leaves the board with the tiles still focused: `g` on the tile jumps.
fn close_from_tiles(a: &mut App) {
    tap_char(a, 'g');
    assert!(a.board().is_none(), "the jump closes the board");
}

#[test]
fn a_tile_that_is_gone_keeps_only_the_task() {
    let mut a = on_tile();
    tap(&mut a, KeyCode::Esc);
    tap_char(&mut a, 'j');
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_none());
    a.task_links.clear();
    a.open_board();
    let seq = own(&a);
    a.update(answer(
        seq,
        chat_id(),
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert_eq!(selected_of(&a), Some(TaskId(2)));
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
}

#[test]
fn another_folder_of_the_same_repository_restores_too() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'j');
    close(&mut a);
    a.update(AppEvent::Cwd(PaneId::FIRST, "/repo/sub".into()));
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert_eq!(selected_of(&a), Some(TaskId(3)));
}

#[test]
fn a_board_that_could_not_read_keeps_the_earlier_position() {
    let mut a = open(&["a", "b", "c"]);
    tap_char(&mut a, 'j');
    close(&mut a);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::ReadOnly(ReadOnly::Unreadable),
    ));
    assert!(a.board().is_some_and(|b| b.blocked().is_some()));
    close(&mut a);
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert_eq!(selected_of(&a), Some(TaskId(2)));
}

#[test]
fn a_tile_focus_chosen_while_loading_is_not_overridden() {
    let mut a = on_tile();
    close_from_tiles(&mut a);
    a.open_board();
    let seq = own(&a);
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
    a.update(answer(
        seq,
        chat_id(),
        TasksReply::Loaded(store(&["a", "b", "c"])),
    ));
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
}

#[test]
fn a_dialog_opened_by_an_answer_disarms_the_close() {
    let (mut a, effects) = open_merge();
    let (seq, _) = super::tasks::merges(&effects).remove(0);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.notice(), Some(HINT));
    let sent = the_save(&a.update(merged_reply(seq, super::tasks::pr_merged())));
    settled(&mut a, sent);
    assert!(a.board().is_some_and(|b| b.prompt(1000).is_some()));
    assert!(
        !a.notice().is_some_and(|n| n.contains(HINT)),
        "{:?}",
        a.notice()
    );
}
