//! The task board screen (task-board S1b): opening it, reading it, closing
//! it. Nothing here writes a task.

use super::chat_history::{ask, chat_of, conversation};
use super::chat_notes::systems;
use super::*;
use crate::core::{
    ai::memory::local::{
        gitignore::GitignoreOutcome,
        port::{Failure, LocalCmd, LocalReply, TasksReply},
    },
    tasks::{
        Task, TaskId,
        store::{ReadOnly, Store},
    },
};

fn loads(effects: &[Effect]) -> Vec<LocalCmd> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LocalMemory(cmd @ LocalCmd::TasksLoad { .. }) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn reply(pane: PaneId, reply: TasksReply) -> AppEvent {
    answer(1, pane, reply)
}

fn answer(seq: u64, pane: PaneId, reply: TasksReply) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Tasks { pane, seq, reply })
}

fn store(titles: &[&str]) -> Store {
    let mut store = Store::empty();
    for (n, title) in titles.iter().enumerate() {
        let id = TaskId(u32::try_from(n + 1).unwrap());
        store.tasks.push(Task::new(id, title, 10).unwrap());
    }
    store
}

/// A board opened from the prefix on the first pane, with `titles` loaded.
fn open(titles: &[&str]) -> App {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(titles))));
    a.take_dirty();
    a
}

fn selected(a: &App) -> Option<TaskId> {
    let board = a.board()?;
    Some(board.tasks()[board.selected()?].id)
}

#[test]
fn open_from_prefix_no_writepty() {
    let mut a = launched(80, 25);
    let effects = press(&mut a, "B");
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.board().is_some());
    assert!(!effects.iter().any(|e| matches!(e, Effect::WritePty(..))));
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
}

#[test]
fn open_from_composer_no_chatsend() {
    let mut a = conversation();
    let before = chat_of(&a).messages().count();
    let effects = ask(&mut a, "/tasks");
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(!effects.iter().any(|e| matches!(e, Effect::ChatSend { .. })));
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    assert_eq!(chat_of(&a).messages().count(), before, "no user message");
    assert_eq!(chat_of(&a).composer().text(), "");
}

#[test]
fn composer_with_arguments_is_refused_with_a_line() {
    let mut a = conversation();
    ask(&mut a, "/tasks now");
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.board().is_none());
    assert!(
        systems(&a)
            .iter()
            .any(|l| l.contains("/tasks takes no arguments"))
    );
}

#[test]
fn no_folder_no_board() {
    let mut a = launched(80, 25).with_dir_check(|_| false);
    let effects = press(&mut a, "B");
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(loads(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("git repo")));
}

#[test]
fn not_a_repo_closes_the_board_with_a_notice() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::NoRepo));
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.board().is_none());
    assert!(a.notice().is_some_and(|n| n.contains("git repo")));
}

#[test]
fn load_failure_notice() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    assert!(
        a.notice().is_some_and(|n| n.contains("disk full")),
        "{:?}",
        a.notice()
    );
    assert_eq!(a.input(), InputMode::Tasks, "the board stays, empty");
}

#[test]
fn readonly_notice_newer_file() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::ReadOnly(ReadOnly::Newer)));
    assert_eq!(a.notice(), Some(ReadOnly::Newer.line()));
    assert_eq!(a.board().unwrap().blocked(), Some(ReadOnly::Newer.line()));
}

#[test]
fn replies_that_need_a_word_are_never_dropped() {
    let cases = [
        (TasksReply::Conflict(store(&[])), "changed"),
        (
            TasksReply::Saved {
                store: store(&[]),
                gitignore: Some(GitignoreOutcome::Failed("denied".into())),
            },
            "denied",
        ),
        (
            TasksReply::Saved {
                store: store(&[]),
                gitignore: Some(GitignoreOutcome::Added),
            },
            ".gitignore",
        ),
        (
            TasksReply::Failed(Failure::Unavailable("gone".into())),
            "gone",
        ),
        (TasksReply::Failed(Failure::ReadOnly("/srv".into())), "/srv"),
    ];
    for (tasks, word) in cases {
        let mut a = open(&[]);
        a.update(reply(PaneId::FIRST, tasks.clone()));
        assert!(
            a.notice().is_some_and(|n| n.contains(word)),
            "{tasks:?}: {:?}",
            a.notice()
        );
    }
}

#[test]
fn a_reply_after_close_opens_nothing() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(esc());
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    assert!(a.board().is_none());
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn first_task_is_selected_and_selection_clamps() {
    let mut a = open(&["a", "b", "c"]);
    assert_eq!(selected(&a), Some(TaskId(1)));
    let up = AppEvent::Key(KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
    let down = AppEvent::Key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
    a.update(up.clone());
    assert_eq!(selected(&a), Some(TaskId(1)));
    for _ in 0..4 {
        a.update(down.clone());
        let_go();
    }
    assert_eq!(selected(&a), Some(TaskId(3)));
    a.update(key('k'));
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn empty_board_has_no_selection_and_keys_do_not_panic() {
    let mut a = open(&[]);
    for ev in [key('j'), key('k'), key('G')] {
        a.update(ev);
        let_go();
    }
    assert_eq!(selected(&a), None);
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn unbound_key_notice() {
    let mut a = open(&["a"]);
    let effects = a.update(key('x'));
    assert!(effects.is_empty(), "{effects:?}");
    assert!(
        a.notice().is_some_and(|n| n.contains("Esc")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn enter_on_a_task_names_the_keys() {
    let mut a = open(&["a"]);
    let enter = AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    assert!(a.update(enter).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("Esc")));
}

#[test]
fn page_keys_clamp_with_a_notice() {
    let mut a = open(&["a"]);
    a.update(key(']'));
    assert!(
        a.notice().is_some_and(|n| n.contains("last page")),
        "{:?}",
        a.notice()
    );
    let_go();
    a.update(key('['));
    assert!(
        a.notice().is_some_and(|n| n.contains("first page")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn held_key_once() {
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('x'));
    assert!(a.notice().is_some());
    at(&mut a, 1_010, key('x'));
    assert_eq!(a.notice(), None, "the hold says it once");
}

#[test]
fn paste_dropped() {
    let mut a = open(&["a"]);
    assert_eq!(a.update(AppEvent::Paste("rm -rf /\n".into())), vec![]);
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn wheel_ignored() {
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    let mut a = open(&["a", "b"]);
    for kind in [MouseEventKind::ScrollDown, MouseEventKind::ScrollUp] {
        let wheel = MouseEvent {
            kind,
            column: 3,
            row: 3,
            modifiers: KeyModifiers::NONE,
        };
        assert_eq!(a.update(AppEvent::Mouse(wheel)), vec![]);
    }
    assert_eq!(selected(&a), Some(TaskId(1)));
}

#[test]
fn esc_closes_restores_focus() {
    let mut a = launched(80, 25);
    press(&mut a, "wv");
    let focus = a.focused();
    press(&mut a, "B");
    let effects = a.update(esc());
    assert!(
        effects.iter().all(|e| !matches!(e, Effect::WritePty(..))),
        "{effects:?}"
    );
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!(a.focused(), focus);
    assert!(a.board().is_none());
}

#[test]
fn ctrl_c_closes_and_the_closing_key_never_reaches_the_pty() {
    let mut a = open(&["a"]);
    let ctrl_c = AppEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(a.update(ctrl_c).is_empty());
    assert_eq!(a.input(), InputMode::Terminal);
    // The rest of a held Esc is not typed into the pane under the board.
    let mut a = open(&["a"]);
    at(&mut a, 1_000, esc());
    let held = at(&mut a, 1_010, esc());
    assert!(held.is_empty(), "{held:?}");
}

#[test]
fn no_config_change() {
    let mut a = launched(80, 25);
    let before = *a.config();
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    a.update(key('j'));
    a.update(esc());
    assert_eq!(*a.config(), before);
}

#[test]
fn a_late_no_repo_reply_leaves_another_modal_alone() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(esc());
    press(&mut a, "m");
    assert_eq!(a.input(), InputMode::Menu);
    a.update(reply(PaneId::FIRST, TasksReply::NoRepo));
    assert!(a.menu().is_some());
    assert_eq!(a.input(), InputMode::Menu);
    assert!(a.notice().is_some_and(|n| n.contains("git repo")));
}

#[test]
fn a_stale_load_does_not_fill_the_newer_board() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(esc());
    press(&mut a, "B");
    a.update(answer(
        1,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["old"])),
    ));
    assert!(a.board().is_some_and(|b| b.loading_now()));
    a.update(answer(
        2,
        PaneId::FIRST,
        TasksReply::Loaded(store(&["new"])),
    ));
    assert_eq!(selected(&a), Some(TaskId(1)));
    assert_eq!(a.board().map(|b| b.tasks().len()), Some(1));
}

#[test]
fn a_stale_load_after_close_sets_no_notice() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(esc());
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["old"]))));
    assert!(a.board().is_none());
    assert_eq!(a.notice(), None);
}

#[test]
fn a_stale_failure_stays_visible_but_does_not_block_the_newer_board() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(esc());
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    assert!(a.board().is_some_and(|b| b.loading_now()));
    assert!(a.notice().is_some_and(|n| n.contains("disk full")));
}
