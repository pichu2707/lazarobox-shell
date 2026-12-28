//! The task board screen (task-board S1b, S1c): opening it, reading it,
//! closing it, and creating, renaming, moving and deleting tasks.

use super::chat_history::{ask, chat_of, conversation};
use super::chat_notes::systems;
use super::*;
use crate::core::{
    ai::memory::local::{
        gitignore::GitignoreOutcome,
        port::{Failure, LocalCmd, LocalReply, TasksReply},
    },
    tasks::{
        Task, TaskId, TaskState,
        launch::{Size, TaskGitCmd, TaskGitReply},
        store::{ReadOnly, Store},
    },
};

pub(super) fn loads(effects: &[Effect]) -> Vec<LocalCmd> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LocalMemory(cmd @ LocalCmd::TasksLoad { .. }) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

/// The number of the open board: the answers of its own saves carry it.
pub(super) fn own(a: &App) -> u64 {
    a.board().map_or(0, |b| b.own_seq())
}

/// Why a folder takes no tasks, as the runtime says it.
pub(super) const TOO_BROAD: &str = "~ is too broad for tasks; open the board from a project folder";

pub(super) fn refused() -> TasksReply {
    TasksReply::Refused(TOO_BROAD.to_owned())
}

pub(super) fn reply(pane: PaneId, reply: TasksReply) -> AppEvent {
    answer(1, pane, reply)
}

pub(super) fn answer(seq: u64, pane: PaneId, reply: TasksReply) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane,
        seq,
        repo: Some(REPO.into()),
        reply,
    })
}

pub(super) fn store(titles: &[&str]) -> Store {
    let mut store = Store::empty();
    for (n, title) in titles.iter().enumerate() {
        let id = TaskId(u32::try_from(n + 1).unwrap());
        store.tasks.push(Task::new(id, title, 10).unwrap());
    }
    store.rev = 7;
    store.next_id = u32::try_from(titles.len() + 1).unwrap();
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

pub(super) fn selected(a: &App) -> Option<TaskId> {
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
    assert_eq!(
        a.notice(),
        Some("tasks: there is no folder to open the board in")
    );
}

#[test]
fn a_folder_refused_under_a_loaded_board_closes_it_with_a_notice() {
    let mut a = open(&["a"]);
    a.update(reply(PaneId::FIRST, refused()));
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.board().is_none());
    assert_eq!(a.notice(), Some(TOO_BROAD));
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
                gitignore: Some(GitignoreOutcome::ExcludeFailed("denied".into())),
            },
            "denied",
        ),
        (
            TasksReply::Saved {
                store: store(&[]),
                gitignore: Some(GitignoreOutcome::Excluded),
            },
            "info/exclude",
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
    close_board(&mut a);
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
    let effects = a.update(key('w'));
    assert!(effects.is_empty(), "{effects:?}");
    assert!(
        a.notice().is_some_and(|n| n.contains("Esc")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn g_on_a_task_with_no_agent_names_the_keys() {
    let mut a = open(&["a"]);
    assert!(a.update(key('g')).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("Esc")));
}

#[test]
fn page_keys_clamp_with_a_notice() {
    let mut a = open(&["a"]);
    a.update(key(']'));
    assert!(
        a.notice().is_some_and(|n| n.contains("agents below")),
        "{:?}",
        a.notice()
    );
    let_go();
    a.update(key('['));
    assert!(
        a.notice().is_some_and(|n| n.contains("agents above")),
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
fn paste_dropped_with_a_notice_outside_the_field() {
    let mut a = open(&["a"]);
    assert_eq!(a.update(AppEvent::Paste("rm -rf /\n".into())), vec![]);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(
        a.notice().is_some_and(|n| n.contains("paste")),
        "{:?}",
        a.notice()
    );
    for c in ['m', 'd'] {
        super::board_attention::wait(1_000);
        a.update(key(c));
        a.update(AppEvent::Paste("x".into()));
        assert!(a.notice().is_some_and(|n| n.contains("paste")), "{c}");
        assert!(prompt(&a).is_some(), "the {c} prompt stays");
        let_go();
        a.update(esc());
    }
}

#[test]
fn paste_in_the_field_is_text_sanitized() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    let effects = a.update(AppEvent::Paste(
        "one\r\ntwo\n\u{1b}[31mthree\u{202e}\tx".into(),
    ));
    assert!(effects.is_empty(), "{effects:?}");
    assert!(
        prompt(&a).is_some_and(|p| p.ends_with("one two [31mthree x")),
        "{:?}",
        prompt(&a)
    );
    assert_eq!(a.notice(), None);
}

#[test]
fn paste_in_the_field_is_cut_at_the_cap_with_a_notice() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    a.update(AppEvent::Paste("x".repeat(600)));
    assert!(
        a.notice().is_some_and(|n| n.contains("512")),
        "{:?}",
        a.notice()
    );
    let board = a.board().unwrap();
    let (text, _) = board.prompt(2_000).unwrap();
    assert_eq!(text.chars().filter(|&c| c == 'x').count(), 512);
}

#[test]
fn field_keys_that_do_nothing_name_the_field_keys() {
    let mods = |c, m| AppEvent::Key(KeyEvent::new(c, m));
    let events = [
        mods(KeyCode::Up, KeyModifiers::NONE),
        mods(KeyCode::Down, KeyModifiers::NONE),
        mods(KeyCode::Tab, KeyModifiers::NONE),
        mods(KeyCode::PageUp, KeyModifiers::NONE),
        mods(KeyCode::F(5), KeyModifiers::NONE),
        mods(KeyCode::Char('x'), KeyModifiers::ALT),
        mods(KeyCode::Char('x'), KeyModifiers::CONTROL),
    ];
    for event in events {
        let mut a = open(&["a"]);
        a.update_settled(key('+'));
        let_go();
        a.update(event.clone());
        assert!(
            a.notice()
                .is_some_and(|n| n.contains("Enter saves") && n.contains("Esc cancels")),
            "{event:?}: {:?}",
            a.notice()
        );
        assert!(prompt(&a).is_some(), "{event:?}: the field stays");
    }
}

#[test]
fn typing_past_the_cap_says_so() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    a.update(AppEvent::Paste("x".repeat(512)));
    assert!(
        a.notice().is_none_or(|n| !n.contains("512")),
        "exactly the cap is no cut"
    );
    let_go();
    a.update(key('y'));
    assert!(
        a.notice().is_some_and(|n| n.contains("512")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn crossing_80_characters_says_so_once() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, &"x".repeat(80));
    assert_eq!(a.notice(), None, "80 is allowed");
    a.update(key('y'));
    assert!(
        a.notice().is_some_and(|n| n.contains("80")),
        "{:?}",
        a.notice()
    );
    a.update(key('z'));
    assert_eq!(a.notice(), None, "said once, on the crossing");
}

#[test]
fn a_deliberate_second_press_types_and_a_held_stream_does_not() {
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('+'));
    at(&mut a, 1_150, key('+'));
    assert!(prompt(&a).is_some_and(|p| p.ends_with("new task: +")));
    // A held `r` opens the rename and types nothing.
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('r'));
    for ms in [1_030, 1_060, 1_090] {
        at(&mut a, ms, key('r'));
    }
    assert!(prompt(&a).is_some_and(|p| p.starts_with("rename #1: a")));
    assert!(
        prompt(&a).is_some_and(|p| p.ends_with(": a")),
        "{:?}",
        prompt(&a)
    );
    // Auto-repeat reported as such is never typed either.
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('+'));
    for ms in [1_600, 1_630] {
        at(&mut a, ms, repeat('+'));
    }
    assert!(prompt(&a).is_some_and(|p| p.ends_with("new task: ")));
}

#[test]
fn a_deliberate_y_after_a_pause_deletes_and_a_held_y_never_does() {
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('d'));
    assert!(at(&mut a, 1_100, repeat('y')).is_empty());
    assert!(at(&mut a, 1_130, key('y')).is_empty(), "part of the hold");
    assert!(prompt(&a).is_some(), "the confirmation waits");
    let sent = the_save(&at(&mut a, 1_400, key('y')));
    assert!(sent.tasks.is_empty());
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('d'));
    the_save(&at(&mut a, 1_150, key('y')));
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
    let_go();
    let mut effects = a.update(esc());
    let_go();
    effects.extend(a.update(esc()));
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
    assert!(a.update(ctrl_c.clone()).is_empty());
    let_go();
    assert!(a.update(ctrl_c).is_empty());
    assert_eq!(a.input(), InputMode::Terminal);
    // The rest of a held Esc is not typed into the pane under the board.
    let mut a = open(&["a"]);
    at(&mut a, 1_000, esc());
    at(&mut a, 1_200, esc());
    assert_eq!(a.input(), InputMode::Terminal);
    let held = at(&mut a, 1_210, esc());
    assert!(held.is_empty(), "{held:?}");
}

#[test]
fn no_config_change() {
    let mut a = launched(80, 25);
    let before = *a.config();
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    a.update(key('j'));
    close_board(&mut a);
    assert_eq!(*a.config(), before);
}

#[test]
fn a_late_refusal_leaves_another_modal_alone() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    close_board(&mut a);
    press(&mut a, "m");
    assert_eq!(a.input(), InputMode::Menu);
    a.update(reply(PaneId::FIRST, refused()));
    assert!(a.menu().is_some());
    assert_eq!(a.input(), InputMode::Menu);
    assert_eq!(a.notice(), Some(TOO_BROAD));
}

#[test]
fn a_stale_load_does_not_fill_the_newer_board() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    close_board(&mut a);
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
    close_board(&mut a);
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["old"]))));
    assert!(a.board().is_none());
    assert_eq!(a.notice(), None);
}

#[test]
fn a_stale_failure_stays_visible_but_does_not_block_the_newer_board() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    close_board(&mut a);
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    assert!(a.board().is_some_and(|b| b.loading_now()));
    assert!(a.notice().is_some_and(|n| n.contains("disk full")));
}

pub(super) fn enter() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

fn typed(a: &mut App, text: &str) {
    for c in text.chars() {
        a.update_settled(key(c));
    }
}

pub(super) fn saves(effects: &[Effect]) -> Vec<Store> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LocalMemory(LocalCmd::TasksSave { store, .. }) => Some(store.clone()),
            _ => None,
        })
        .collect()
}

/// What the `.lzr` thread answers to a save: the store with the next `rev`.
fn settle(a: &mut App, mut store: Store) {
    store.rev += 1;
    let saved = TasksReply::Saved {
        store,
        gitignore: None,
    };
    a.update(answer(own(a), PaneId::FIRST, saved));
}

pub(super) fn the_save(effects: &[Effect]) -> Store {
    let mut all = saves(effects);
    assert_eq!(all.len(), 1, "{effects:?}");
    all.remove(0)
}

pub(super) fn prompt(a: &App) -> Option<String> {
    Some(a.board()?.prompt_with(80, &|id| a.task_runs(id))?.0)
}

#[test]
fn create_saves_with_rev() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    typed(&mut a, "Fix login");
    let effects = a.update_settled(enter());
    assert!(!effects.iter().any(|e| matches!(e, Effect::WritePty(..))));
    let sent = the_save(&effects);
    assert_eq!((sent.rev, sent.next_id, sent.tasks.len()), (7, 3, 2));
    let new = &sent.tasks[1];
    assert_eq!(
        (new.id, new.title.as_str(), new.state),
        (TaskId(2), "Fix login", TaskState::Todo)
    );
    assert_eq!(prompt(&a), None, "the field closed");
    settle(&mut a, sent);
    assert_eq!(a.board().map(|b| b.tasks().len()), Some(2));
    assert_eq!(selected(&a), Some(TaskId(2)), "the new task is selected");
}

#[test]
fn rename_saves() {
    let mut a = open(&["a", "b"]);
    a.update_settled(key('r'));
    assert!(prompt(&a).is_some_and(|p| p.contains('a')));
    typed(&mut a, "x");
    let sent = the_save(&a.update_settled(enter()));
    let task = &sent.tasks[0];
    assert_eq!((task.id, task.title.as_str()), (TaskId(1), "ax"));
    assert_ne!(task.updated, 10);
    settle(&mut a, sent);
    assert_eq!(
        selected(&a),
        Some(TaskId(1)),
        "the renamed task stays selected"
    );
}

#[test]
fn move_state_saves() {
    let mut a = open(&["a"]);
    a.update_settled(key('m'));
    assert!(prompt(&a).is_some_and(|p| p.contains("review")));
    let sent = the_save(&a.update_settled(key('2')));
    assert_eq!(sent.tasks[0].state, TaskState::Review);
    assert_ne!(sent.tasks[0].updated, 10);
}

#[test]
fn move_chooser_keeps_open_on_other_keys_and_esc_cancels() {
    let mut a = open(&["a"]);
    a.update_settled(key('m'));
    assert!(a.update_settled(key('x')).is_empty());
    assert!(a.notice().is_some());
    assert!(prompt(&a).is_some());
    let_go();
    assert!(a.update_settled(key('3')).is_empty(), "todo is where it is");
    assert!(a.notice().is_some_and(|n| n.contains("already")));
    a.update_settled(key('m'));
    assert!(a.update_settled(esc()).is_empty());
    assert_eq!(prompt(&a), None);
    assert_eq!(a.input(), InputMode::Tasks, "Esc closes the chooser only");
}

#[test]
fn delete_confirm_then_saves() {
    let mut a = open(&["a", "b"]);
    a.update_settled(key('d'));
    assert!(prompt(&a).is_some_and(|p| p.contains("delete")));
    let sent = the_save(&a.update_settled(key('y')));
    assert_eq!(sent.tasks.len(), 1);
    assert_eq!(sent.tasks[0].id, TaskId(2));
    assert_eq!(sent.next_id, 3, "ids are never handed out again");
    settle(&mut a, sent);
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn delete_declined_noop() {
    let mut a = open(&["a"]);
    a.update_settled(key('d'));
    assert!(a.update_settled(key('x')).is_empty());
    assert!(a.notice().is_some());
    assert_eq!(prompt(&a), None);
    assert_eq!(a.board().map(|b| b.tasks().len()), Some(1));
    a.update_settled(key('y'));
    assert_eq!(
        a.board().map(|b| b.tasks().len()),
        Some(1),
        "y alone deletes nothing"
    );
}

#[test]
fn delete_refused_with_a_worktree() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let mut tasks = store(&["a"]);
    tasks.tasks[0].worktree = Some("../app-task-1".into());
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(tasks)));
    assert!(a.update_settled(key('d')).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("worktree")));
    assert_eq!(prompt(&a), None);
}

#[test]
fn save_conflict_notice_reloads() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, "b");
    a.update_settled(enter());
    let mut disk = store(&["z", "y", "x"]);
    disk.rev = 9;
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert_eq!(a.board().map(|b| b.tasks().len()), Some(3));
    assert!(a.notice().is_some_and(|n| n.contains("changed")));
    a.update_settled(key('+'));
    assert!(
        prompt(&a).is_some(),
        "a new edit is possible after the reload"
    );
}

#[test]
fn a_failed_save_says_so_and_unblocks() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, "b");
    a.update_settled(enter());
    let failed = TasksReply::Failed(Failure::Io("disk full".into()));
    a.update(answer(own(&a), PaneId::FIRST, failed));
    assert!(a.notice().is_some_and(|n| n.contains("disk full")));
    assert_eq!(
        a.board().map(|b| b.tasks().len()),
        Some(1),
        "nothing was applied"
    );
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some());
}

#[test]
fn a_second_edit_waits_for_the_save() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, "b");
    a.update_settled(enter());
    assert!(a.update_settled(key('+')).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("saving")));
    assert_eq!(prompt(&a), None);
}

#[test]
fn readonly_refuses_with_notice() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    for _ in 0..2 {
        assert!(a.update_settled(key('+')).is_empty());
        assert!(a.notice().is_some(), "still reading");
        let_go();
        a.update(reply(PaneId::FIRST, TasksReply::ReadOnly(ReadOnly::Newer)));
    }
    let effects = a.update_settled(key('+'));
    assert!(saves(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("read-only")));
    assert_eq!(prompt(&a), None);
}

#[test]
fn empty_title_notice() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, "   ");
    let effects = a.update_settled(enter());
    assert!(saves(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("empty")));
    assert!(prompt(&a).is_some(), "the field stays for a fix");
    for _ in 0..81 {
        a.update_settled(key('x'));
    }
    let effects = a.update_settled(enter());
    assert!(saves(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("80")));
    assert!(prompt(&a).is_some());
}

#[test]
fn edit_keys_on_an_empty_board_say_so() {
    let mut a = open(&[]);
    for c in ['r', 'm', 'd'] {
        assert!(a.update_settled(key(c)).is_empty());
        assert!(a.notice().is_some_and(|n| n.contains("no task")), "{c}");
        assert_eq!(prompt(&a), None);
    }
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some(), "create works on an empty board");
}

#[test]
fn the_field_takes_keys_and_the_closing_keys_only_close_it() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    // `j`, `d` and `q` are text here, not board keys.
    typed(&mut a, "jdq");
    assert!(prompt(&a).is_some_and(|p| p.contains("jdq")));
    let ctrl_c = AppEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(a.update_settled(ctrl_c).is_empty());
    assert_eq!(prompt(&a), None);
    assert_eq!(a.input(), InputMode::Tasks, "the board stays open");
    a.update_settled(key('+'));
    assert!(a.update_settled(esc()).is_empty());
    assert_eq!((prompt(&a), a.input()), (None, InputMode::Tasks));
}

#[test]
fn held_create_key_opens_the_field_once_and_types_nothing() {
    let mut a = open(&["a"]);
    at(&mut a, 1_000, key('+'));
    at(&mut a, 1_010, key('+'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    assert_eq!(
        a.board().and_then(|b| b.prompt(80)).map(|p| p.1),
        Some(Some(10))
    );
}

fn save_cwd(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LocalMemory(LocalCmd::TasksSave { cwd, .. }) => Some(cwd.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_save_goes_to_the_repo_the_board_was_opened_on() {
    let mut a = open(&["a"]);
    a.update(AppEvent::Cwd(PaneId::FIRST, "/elsewhere".into()));
    a.update_settled(key('+'));
    typed(&mut a, "b");
    let effects = a.update_settled(enter());
    assert_eq!(save_cwd(&effects), ["/launch"]);
}

#[test]
fn a_conflict_after_the_board_closed_still_makes_sense() {
    let mut a = open(&["a"]);
    a.update_settled(key('+'));
    typed(&mut a, "b");
    a.update_settled(enter());
    close_board(&mut a);
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Conflict(store(&["z"])),
    ));
    assert!(
        a.notice().is_some_and(|n| n.contains("open /tasks")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_conflict_keeps_the_selected_task_by_id() {
    let mut a = open(&["a", "b", "c"]);
    a.update_settled(key('j'));
    assert_eq!(selected(&a), Some(TaskId(2)));
    a.update_settled(key('+'));
    typed(&mut a, "d");
    a.update_settled(enter());
    let mut disk = store(&["a", "b", "c"]);
    disk.tasks.remove(0);
    disk.rev = 9;
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn renaming_to_the_same_title_saves_nothing() {
    let mut a = open(&["a"]);
    a.update_settled(key('r'));
    let effects = a.update_settled(enter());
    assert!(saves(&effects).is_empty());
    assert_eq!(a.notice(), Some("tasks: title unchanged"));
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some(), "not stuck waiting for a save");
}

const GB: u64 = 1 << 30;

/// The request of the sizes asked when a board with worktrees is loaded: the
/// board took the first number and the request the second.
const FIRST_SIZES: u64 = 2;

/// A board on tasks `a`, `b`, `c`; the first two have a worktree. Returns the
/// effects the load caused.
fn open_trees() -> (App, Vec<Effect>) {
    let mut store = store(&["a", "b", "c"]);
    for (n, task) in store.tasks.iter_mut().take(2).enumerate() {
        task.worktree = Some(format!("/srv/app-task-{}", n + 1));
    }
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    (a, effects)
}

pub(super) fn git_cmds(effects: &[Effect]) -> Vec<TaskGitCmd> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::TaskGit(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn sizes(seq: u64, list: &[(&str, Size)]) -> AppEvent {
    let sizes = list.iter().map(|(p, s)| ((*p).to_owned(), *s)).collect();
    AppEvent::TaskGit(TaskGitReply::Sizes { seq, sizes })
}

/// The board with `c` (no worktree) selected and its start confirmation open.
fn confirming() -> App {
    let (mut a, _) = open_trees();
    a.update_settled(key('j'));
    a.update_settled(key('j'));
    a.update_settled(key('s'));
    a
}

#[test]
fn opening_measures_the_task_worktrees_once() {
    let (_, effects) = open_trees();
    let want = TaskGitCmd::Sizes {
        seq: FIRST_SIZES,
        paths: vec!["/srv/app-task-1".to_owned(), "/srv/app-task-2".to_owned()],
    };
    assert_eq!(git_cmds(&effects), vec![want]);
    let mut none = launched(80, 25);
    press(&mut none, "B");
    let effects = none.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    assert!(git_cmds(&effects).is_empty(), "no worktree, no size job");
}

#[test]
fn confirm_shows_count_and_total() {
    let mut a = confirming();
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("2 task worktrees") && line.contains("calculating…"),
        "{line}"
    );
    let both = [
        ("/srv/app-task-1", Size::Bytes(10 * GB)),
        ("/srv/app-task-2", Size::Bytes(15 * GB)),
    ];
    a.update(sizes(FIRST_SIZES, &both));
    let line = prompt(&a).unwrap();
    assert!(line.contains("2 task worktrees · 25 GB"), "{line}");
    let one_lost = [
        ("/srv/app-task-1", Size::Bytes(10 * GB)),
        ("/srv/app-task-2", Size::Unknown),
    ];
    a.update(sizes(FIRST_SIZES, &one_lost));
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("2 task worktrees · 10 GB + 1 unreadable"),
        "{line}"
    );
    a.update(sizes(9, &both));
    assert!(
        prompt(&a).unwrap().contains("10 GB"),
        "a stale answer changes nothing"
    );
}

#[test]
fn confirm_with_no_worktree_says_zero() {
    let mut a = open(&["a"]);
    a.update_settled(key('s'));
    assert!(prompt(&a).is_some_and(|p| p.contains("0 task worktrees")));
}

#[test]
fn y_starts_the_creation_and_the_board_stays_live() {
    let mut a = confirming();
    let effects = a.update_settled(key('y'));
    let want = TaskGitCmd::Add {
        seq: 1,
        cwd: "/launch".to_owned(),
        id: TaskId(3),
        title: "c".to_owned(),
        from: None,
    };
    assert_eq!(git_cmds(&effects), vec![want], "{effects:?}");
    assert_eq!(prompt(&a), None);
    a.update_settled(key('k'));
    assert_eq!(selected(&a), Some(TaskId(2)), "keys still act");
    for c in ['+', 'd', 's'] {
        assert!(a.update_settled(key(c)).is_empty());
        assert!(
            a.notice().is_some_and(|n| n.contains("being created")),
            "{c}"
        );
    }
    close_board(&mut a);
    assert_eq!(a.input(), InputMode::Terminal, "Esc closes while git runs");
}

#[test]
fn declined_creates_nothing() {
    for decline in [key('n'), key('Y'), esc(), enter()] {
        let mut a = confirming();
        let effects = a.update_settled(decline);
        assert!(git_cmds(&effects).is_empty(), "{effects:?}");
        assert_eq!(prompt(&a), None);
        assert!(
            a.notice().is_some_and(|n| n.contains("not created")),
            "{:?}",
            a.notice()
        );
    }
}

#[test]
fn a_held_key_never_decides_the_confirmation() {
    let (mut a, _) = open_trees();
    at(&mut a, 1_000, key('j'));
    at(&mut a, 1_100, key('j'));
    let_go();
    at(&mut a, 5_000, key('s'));
    let held = at(&mut a, 5_010, key('s'));
    assert!(
        held.is_empty() && prompt(&a).is_some(),
        "the hold of s decides nothing"
    );
    let_go();
    let first = at(&mut a, 9_000, key('y'));
    assert_eq!(git_cmds(&first).len(), 1);
    let held = at(&mut a, 9_010, key('y'));
    assert!(git_cmds(&held).is_empty(), "a held y acts once: {held:?}");
}

#[test]
fn a_task_with_a_worktree_is_not_started_again() {
    let (mut a, _) = open_trees();
    assert!(a.update_settled(key('s')).is_empty());
    assert_eq!(prompt(&a), None);
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("already has a worktree"))
    );
}

fn added() -> AppEvent {
    AppEvent::TaskGit(TaskGitReply::Added {
        seq: 1,
        id: TaskId(3),
        branch: "task/3-c".to_owned(),
        path: "/srv/app-task-3-c".to_owned(),
        base: "origin/main".to_owned(),
        start: "abc123".to_owned(),
        stacked_on: None,
    })
}

#[test]
fn an_added_worktree_is_recorded_once_and_measured() {
    let mut a = confirming();
    a.update_settled(key('y'));
    let effects = a.update(added());
    let sent = the_save(&effects);
    let task = sent.tasks.iter().find(|t| t.id == TaskId(3)).unwrap();
    assert_eq!(task.branch.as_deref(), Some("task/3-c"));
    assert_eq!(task.worktree.as_deref(), Some("/srv/app-task-3-c"));
    assert_eq!(task.base.as_deref(), Some("origin/main"));
    assert_eq!(
        task.extra.get("start").and_then(|v| v.as_str()),
        Some("abc123")
    );
    let Some(TaskGitCmd::Sizes { paths, .. }) = git_cmds(&effects).pop() else {
        panic!("no size job after a creation");
    };
    assert_eq!(paths.len(), 3, "the new one is measured too");
    close_board(&mut a);
    assert_eq!(
        a.input(),
        InputMode::Terminal,
        "free to close once it is recorded"
    );
}

#[test]
fn failure_notice_task_unchanged() {
    let mut a = confirming();
    a.update_settled(key('y'));
    let failed = TaskGitReply::Failed {
        seq: 1,
        reason: "tasks: that branch already exists".to_owned(),
    };
    let effects = a.update(AppEvent::TaskGit(failed));
    assert!(effects.is_empty(), "nothing is saved");
    assert_eq!(a.notice(), Some("tasks: that branch already exists"));
    assert!(
        a.board()
            .unwrap()
            .tasks()
            .iter()
            .all(|t| t.id != TaskId(3) || t.worktree.is_none())
    );
    a.update_settled(key('s'));
    assert!(prompt(&a).is_some(), "it can be asked again");
}

#[test]
fn size_shown_on_column() {
    let (mut a, _) = open_trees();
    let board = a.board().unwrap();
    assert_eq!(board.worktree_mark(board.tasks()[0]), " ⎇");
    a.update(sizes(
        FIRST_SIZES,
        &[
            ("/srv/app-task-1", Size::Bytes(12 * GB)),
            ("/srv/app-task-2", Size::Unknown),
        ],
    ));
    let board = a.board().unwrap();
    assert_eq!(board.worktree_mark(board.tasks()[0]), " ⎇ 12 GB");
    assert_eq!(board.worktree_mark(board.tasks()[1]), " ⎇ unknown");
    assert_eq!(board.worktree_mark(board.tasks()[2]), "");
}

fn sizes_seq(effects: &[Effect]) -> u64 {
    let Some(TaskGitCmd::Sizes { seq, .. }) = git_cmds(effects).pop() else {
        panic!("no size job: {effects:?}");
    };
    seq
}

fn load_seq(effects: &[Effect]) -> u64 {
    let Some(LocalCmd::TasksLoad { seq, .. }) = loads(effects).pop() else {
        panic!("no load: {effects:?}");
    };
    seq
}

/// The board closed while git creates the worktree of `c`, then opened again
/// and loaded with the same tasks.
fn reopened_while_creating() -> App {
    let mut a = confirming();
    a.update_settled(key('y'));
    close_board(&mut a);
    let seq = load_seq(&press(&mut a, "B"));
    let mut store = store(&["a", "b", "c"]);
    store.tasks[0].worktree = Some("/srv/app-task-1".to_owned());
    store.tasks[1].worktree = Some("/srv/app-task-2".to_owned());
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(store)));
    a
}

#[test]
fn replies_older_than_the_newest_size_request_are_ignored() {
    let (mut a, loaded) = open_trees();
    let first = sizes_seq(&loaded);
    for c in ['j', 'j', 's', 'y'] {
        a.update_settled(key(c));
    }
    let second = sizes_seq(&a.update(added()));
    assert_ne!(first, second);
    let one = |gb| [("/srv/app-task-1", Size::Bytes(gb * GB))];
    a.update(sizes(second, &one(5)));
    a.update(sizes(first, &one(12)));
    let board = a.board().unwrap();
    assert_eq!(board.worktree_mark(board.tasks()[0]), " ⎇ 5 GB");
}

#[test]
fn esc_closes_the_board_while_git_creates() {
    let mut a = confirming();
    a.update_settled(key('y'));
    close_board(&mut a);
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(
        a.notice().is_some_and(|n| n.contains("keeps creating")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_late_added_after_reopening_is_recorded_when_the_task_has_none() {
    let mut a = reopened_while_creating();
    let effects = a.update(added());
    let task = the_save(&effects);
    let task = task.tasks.iter().find(|t| t.id == TaskId(3)).unwrap();
    assert_eq!(task.worktree.as_deref(), Some("/srv/app-task-3-c"));
}

#[test]
fn a_late_added_for_a_task_with_a_worktree_is_ignored_with_a_notice() {
    let mut a = reopened_while_creating();
    let sent = the_save(&a.update(added()));
    let saved = TasksReply::Saved {
        store: sent,
        gitignore: None,
    };
    a.update(answer(own(&a), PaneId::FIRST, saved));
    let again = a.update(added());
    assert!(saves(&again).is_empty(), "{again:?}");
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("already has a worktree")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_stale_failure_leaves_the_pending_creation_alone() {
    let mut a = reopened_while_creating();
    a.update_settled(key('j'));
    a.update_settled(key('j'));
    a.update_settled(key('s'));
    a.update_settled(key('y'));
    let stale = TaskGitReply::Failed {
        seq: 1,
        reason: "tasks: old failure".to_owned(),
    };
    a.update(AppEvent::TaskGit(stale));
    let board = a.board().unwrap();
    assert_eq!(board.worktree_mark(board.tasks()[2]), " ⎇…");
}

const UNRECORDED: &str = "tasks: worktree /srv/app-task-3-c (branch task/3-c) was created but \
                          not recorded; press s on the task to record it";

#[test]
fn a_worktree_that_cannot_be_recorded_is_named() {
    // The board is closed.
    let mut a = confirming();
    a.update_settled(key('y'));
    close_board(&mut a);
    a.update(added());
    assert_eq!(a.notice(), Some(UNRECORDED));
    // The task is gone.
    let mut a = confirming();
    a.update_settled(key('y'));
    let gone = TaskGitReply::Added {
        seq: 1,
        id: TaskId(9),
        branch: "task/3-c".to_owned(),
        path: "/srv/app-task-3-c".to_owned(),
        base: "main".to_owned(),
        start: "abc".to_owned(),
        stacked_on: None,
    };
    a.update(AppEvent::TaskGit(gone));
    assert_eq!(a.notice(), Some(UNRECORDED));
    // The save conflicts or fails.
    for lost in [
        TasksReply::Conflict(store(&["z"])),
        TasksReply::Failed(Failure::Io("disk full".to_owned())),
    ] {
        let mut a = confirming();
        a.update_settled(key('y'));
        a.update(added());
        a.update(answer(own(&a), PaneId::FIRST, lost));
        assert_eq!(a.notice(), Some(UNRECORDED));
    }
}

// ---- S3a: launch a chat for a task ----

use crate::core::ai::chat::folder::{Probed, Purpose, Refusal, Verdict};

pub(super) const TREE: &str = "/launch-task-1-a";

/// A board of two tasks: #1 has a worktree, #2 none; `claude` and `codex` are
/// on the PATH.
pub(super) fn launchable() -> App {
    let mut store = store(&["a", "b"]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    found(launchable_with(store), &["claude", "codex"])
}

/// What the git thread answers to the detection of the terminal agents.
pub(super) fn found(mut a: App, names: &[&str]) -> App {
    let found = names.iter().map(|n| (*n).to_owned()).collect();
    let seq = own(&a);
    a.update(AppEvent::TaskGit(TaskGitReply::Agents { seq, found }));
    a
}

fn probe_effects(effects: &[Effect]) -> Vec<(PathBuf, Purpose)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::ProbeFolder { path, purpose, .. } => Some((path.clone(), *purpose)),
            _ => None,
        })
        .collect()
}

pub(super) fn probed(a: &mut App, pane: PaneId, verdict: Verdict) -> Vec<Effect> {
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: Purpose::Open,
        result: Ok(Probed {
            path: TREE.into(),
            verdict,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }),
    })
}

/// `a` then Enter on the chat of the selected task, never as part of a hold.
pub(super) fn choose_chat(a: &mut App) -> Vec<Effect> {
    choose_chat_at(a, 1_000)
}

fn choose_chat_at(a: &mut App, ms: u64) -> Vec<Effect> {
    at(a, ms, key('a'));
    at(a, ms + 400, enter())
}

/// Sends `ev` `ms` after t0; a launch's read of the file is answered.
pub(super) fn at(a: &mut App, ms: u64, ev: AppEvent) -> Vec<Effect> {
    NOW_MS.with(|n| n.set(ms));
    let effects = a.update(ev);
    reread(a, effects)
}

/// A launch reads the tasks file again first: this answers that read with the
/// board's own store (the file did not change) and returns what follows.
pub(super) fn reread(a: &mut App, effects: Vec<Effect>) -> Vec<Effect> {
    for (seq, token) in commit_checks(&effects) {
        a.update(commits(seq, token, false));
    }
    let Some(LocalCmd::TasksLoad { seq, .. }) = loads(&effects).into_iter().next() else {
        return effects;
    };
    let board = a.board().expect("a board");
    let store = board.store().cloned().expect("a store");
    let repo = Some(board.own_repo());
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo,
        reply: TasksReply::Loaded(store),
    }))
}

/// The save of a launch, answered as the disk would.
pub(super) fn land(a: &mut App, effects: &[Effect]) {
    settle(a, the_save(effects));
}

#[test]
fn picker_every_launch() {
    let mut a = launchable();
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    assert!(prompt(&a).is_some_and(|p| p.contains("[claude]")));
    a.update_settled(esc());
    a.update_settled(key('a'));
    assert!(
        prompt(&a).is_some_and(|p| p.contains("[lazarobox chat]")),
        "no earlier choice is kept: {:?}",
        prompt(&a)
    );
}

#[test]
fn picker_lists_chat_and_detected() {
    let mut a = launchable();
    a.update_settled(key('a'));
    let line = prompt(&a).unwrap();
    assert!(line.starts_with("agent for #1: [lazarobox chat]"), "{line}");
    assert!(line.contains("external: claude · codex"), "{line}");
    // Down shows the rest, the mark once.
    for _ in 0..3 {
        a.update_settled(key('j'));
    }
    let line = prompt(&a).unwrap();
    assert!(line.contains("external: [gemini ✗]"), "{line}");
    assert_eq!(line.matches("external:").count(), 1, "{line}");
    // Down stops at the last row.
    for _ in 0..9 {
        a.update_settled(key('j'));
    }
    assert!(prompt(&a).is_some_and(|p| p.contains("[opencode ✗]")));
}

#[test]
fn a_terminal_agent_that_is_not_on_the_path_says_so_and_keeps_the_picker() {
    let mut a = launchable();
    a.update_settled(key('a'));
    for _ in 0..4 {
        a.update_settled(key('j'));
    }
    assert!(a.update_settled(enter()).is_empty());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("opencode is not on PATH"))
    );
    assert!(prompt(&a).is_some());
}

#[test]
fn picker_cancel_launches_nothing() {
    for cancel in [
        esc(),
        AppEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    ] {
        let mut a = launchable();
        a.update_settled(key('a'));
        assert!(a.update_settled(cancel).is_empty());
        assert_eq!(prompt(&a), None);
        assert_eq!(a.tab_count(), 1);
        assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Todo);
    }
}

#[test]
fn picker_held_enter_once() {
    let mut a = launchable();
    at(&mut a, 1_000, key('a'));
    let first = at(&mut a, 1_400, enter());
    assert_eq!(probe_effects(&first).len(), 1, "{first:?}");
    assert!(at(&mut a, 1_430, enter()).is_empty(), "part of the hold");
    assert!(at(&mut a, 1_460, repeat('\n')).is_empty());
    assert_eq!(a.tab_count(), 2, "one launch");
}

#[test]
fn picker_unbound_key_notice() {
    let mut a = launchable();
    a.update_settled(key('a'));
    a.update_settled(key('x'));
    assert!(
        a.notice().is_some_and(|n| n.contains("Enter")),
        "{:?}",
        a.notice()
    );
    assert!(prompt(&a).is_some(), "the picker stays");
}

#[test]
fn the_picker_does_not_open_on_an_empty_board() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&[]))));
    a.update_settled(key('a'));
    assert_eq!(prompt(&a), None);
    assert!(a.notice().is_some_and(|n| n.contains("no task selected")));
}

#[test]
fn first_launch_creates_worktree_and_tab() {
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    assert!(
        a.update_settled(enter()).is_empty(),
        "the disk warning first"
    );
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
    let effects = a.update_settled(key('y'));
    assert!(matches!(
        git_cmds(&effects).as_slice(),
        [TaskGitCmd::Add { .. }]
    ));
    let made = TaskGitReply::Added {
        seq: 1,
        id: TaskId(2),
        branch: "task/2-b".to_owned(),
        path: "/launch-task-2-b".to_owned(),
        base: "origin/main".to_owned(),
        start: "abc".to_owned(),
        stacked_on: None,
    };
    let recorded = the_save(&a.update(AppEvent::TaskGit(made)));
    let mut disk = recorded;
    disk.rev += 1;
    let effects = a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Saved {
            store: disk,
            gitignore: None,
        },
    ));
    assert_eq!(a.tab_count(), 2, "a tab for the task");
    assert_eq!(
        probe_effects(&effects).first().map(|p| p.0.clone()),
        Some(PathBuf::from("/launch-task-2-b"))
    );
}

#[test]
fn declined_creation_launches_nothing() {
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    a.update_settled(enter());
    assert!(a.update_settled(key('n')).is_empty());
    assert_eq!(a.tab_count(), 1);
    assert!(a.board().is_some_and(|b| b.tasks()[1].worktree.is_none()));
}

#[test]
fn chat_root_is_worktree_jail() {
    let mut a = launchable();
    let effects = choose_chat(&mut a);
    assert_eq!(
        probe_effects(&effects),
        vec![(PathBuf::from(TREE), Purpose::Open)]
    );
    let pane = a.focused();
    assert_eq!(
        a.chat_folder_label(pane).as_deref(),
        Some(TREE),
        "the chat starts in the worktree"
    );
}

#[test]
fn a_refused_folder_opens_nothing_and_falls_back_nowhere() {
    for verdict in [Verdict::Outside, Verdict::Home] {
        let mut a = launchable();
        choose_chat(&mut a);
        let pane = a.focused();
        let effects = probed(&mut a, pane, verdict);
        assert!(saves(&effects).is_empty(), "the task is left as it was");
        assert!(a.pane(pane).is_none());
        assert_eq!(a.tab_count(), 1);
        assert!(a.notice().is_some_and(|n| n.contains("refused")));
        assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Todo);
    }
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let gone = Err(Refusal::NotFound);
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: Purpose::Open,
        result: gone,
    });
    assert!(a.pane(pane).is_none());
    assert!(a.notice().is_some_and(|n| n.contains("refused")));
}

#[test]
fn doing_set_on_launch_and_review_kept() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    let task = &sent.tasks[0];
    assert_eq!(task.state, TaskState::Doing);
    assert_eq!(task.launches.len(), 1);
    assert_eq!(task.launches[0].kind, "chat");
    // A task in review keeps its state.
    let mut store = store(&["a"]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    store.tasks[0].state = TaskState::Review;
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].state, TaskState::Review);
    assert_eq!(sent.tasks[0].launches.len(), 1);
}

#[test]
fn link_holds_no_paneid_on_disk() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    let task = &sent.tasks[0];
    assert!(task.extra.is_empty(), "{:?}", task.extra);
    assert!(task.launches[0].extra.is_empty());
    let text = crate::core::tasks::store::encode(&sent);
    assert!(!text.to_lowercase().contains("pane"), "{text}");
}

#[test]
fn later_agent_splits_into_task_tab() {
    let mut a = launchable();
    choose_chat(&mut a);
    let first = a.focused();
    let effects = probed(&mut a, first, Verdict::Concrete);
    land(&mut a, &effects);
    assert_eq!(a.input(), InputMode::Tasks, "the board stays");
    let tab = a.active_tab();
    reopen(&mut a);
    choose_chat_at(&mut a, 9_000);
    at(&mut a, 12_000, key('y'));
    assert_eq!(a.tab_count(), 2, "no second tab");
    assert_eq!(a.active_tab(), tab);
    assert_eq!(a.tabs[tab].tree.leaves().len(), 2);
    assert_ne!(a.focused(), first);
}

/// The store a restarted board would read after one launch of #1.
fn launched_store() -> Store {
    let mut store = store(&["a", "b"]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    store.tasks[0].state = TaskState::Doing;
    store
}

#[test]
fn jump_activates_task_tab() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let effects = probed(&mut a, pane, Verdict::Concrete);
    land(&mut a, &effects);
    reopen(&mut a);
    assert_eq!(a.active_tab(), 0);
    at(&mut a, 9_000, key('g'));
    assert_eq!(
        (a.active_tab(), a.focused(), a.input()),
        (1, pane, InputMode::Terminal)
    );
    assert!(a.board().is_none());
}

#[test]
fn jump_no_live_agent_notice() {
    let mut a = launchable();
    a.update_settled(key('g'));
    assert!(
        a.notice().is_some_and(|n| n.contains("no live agent")),
        "{:?}",
        a.notice()
    );
    assert_eq!(a.input(), InputMode::Tasks);
    // After a restart no agent is linked either.
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('g'));
    assert!(a.notice().is_some_and(|n| n.contains("no live agent")));
}

#[test]
fn agent_row_carries_task() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let rows = a.agent_rows();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].snap.key.pane(), rows[0].task),
        (pane, Some(TaskId(1)))
    );
    assert_eq!(a.board_tiles().len(), 1);
    // A chat opened by hand has a tile too, with no task.
    a.open_chat(None);
    assert_eq!(a.agent_rows().len(), 2);
    let tiles = a.board_tiles();
    assert_eq!(tiles.len(), 2);
    assert_eq!(tiles.iter().filter(|t| t.task.is_none()).count(), 1);
}

#[test]
fn a_closed_pane_drops_its_link() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    a.remove_pane(pane);
    assert!(a.agent_rows().is_empty());
    at(&mut a, 9_000, key('g'));
    assert!(a.notice().is_some_and(|n| n.contains("no live agent")));
}

#[test]
fn edits_wait_while_a_launch_lands() {
    let mut a = launchable();
    choose_chat(&mut a);
    a.update_settled(key('+'));
    assert_eq!(prompt(&a), None);
    assert!(
        a.notice().is_some_and(|n| n.contains("launch")),
        "{:?}",
        a.notice()
    );
}

// ---- S3a review fixes ----

/// A board of `store`, with `claude` on the PATH.
pub(super) fn launchable_with(store: Store) -> App {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    a.take_dirty();
    found(a, &["claude"])
}

/// A board whose task #1 records `path` as its worktree.
fn recorded(path: &str) -> App {
    let mut store = store(&["a"]);
    store.tasks[0].worktree = Some(path.to_owned());
    launchable_with(store)
}

fn probe_result(a: &mut App, pane: PaneId, result: Result<Probed, Refusal>) -> Vec<Effect> {
    let purpose = Purpose::Open;
    a.update(AppEvent::FolderProbed {
        pane,
        purpose,
        result,
    })
}

fn probed_at(path: &str) -> Result<Probed, Refusal> {
    Ok(Probed {
        path: path.into(),
        verdict: Verdict::Concrete,
        drive: false,
        main_repo: None,
        project_root: None,
        policy: None,
    })
}

#[test]
fn a_recorded_path_outside_the_repo_row_never_opens_a_chat() {
    for path in [
        "/home/me/other",
        "/launch-task-9-x",
        "/launch-task-1-a/../x",
        "/launch",
        "relative-task-1",
    ] {
        let mut a = recorded(path);
        let effects = choose_chat(&mut a);
        assert!(probe_effects(&effects).is_empty(), "{path}: {effects:?}");
        assert_eq!(a.tab_count(), 1, "{path}");
        let notice = a.notice().unwrap_or_default();
        assert!(
            notice.contains("#1's worktree") && notice.contains("is not beside this repo"),
            "{path}: {notice}"
        );
        assert!(notice.contains(".lzr/tasks.json"), "{notice}");
    }
}

#[test]
fn a_symlinked_worktree_is_refused_when_the_probe_resolves_elsewhere() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let effects = probe_result(&mut a, pane, probed_at("/home/me/elsewhere"));
    assert!(saves(&effects).is_empty());
    assert!(a.pane(pane).is_none());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("is not beside this repo")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn the_picker_line_fits_and_shows_the_selected_option() {
    let mut big = store(&["a"]);
    big.tasks[0].id = TaskId(123);
    for width in [40, 80] {
        let mut a = launchable_with(big.clone());
        a.update_settled(key('a'));
        for row in 0..5 {
            let (line, _) = a.board().unwrap().prompt(width).unwrap();
            assert!(line.chars().count() <= width, "{width}: {line}");
            let names = ["lazarobox chat", "claude", "codex", "gemini", "opencode"];
            assert!(
                line.contains(&format!("[{}", names[row])),
                "{width} row {row}: {line}"
            );
            assert!(line.contains(']'), "{line}");
            a.update_settled(key('j'));
        }
        let (line, _) = a.board().unwrap().prompt(width).unwrap();
        // The long head only where the row, its marker and the notice start fit.
        let head = if width == 80 {
            "agent for #123: "
        } else {
            "#123: "
        };
        assert!(line.starts_with(head), "{line}");
    }
    let mut a = launchable_with(big);
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    let (line, _) = a.board().unwrap().prompt(30).unwrap();
    assert!(line.contains('…'), "a cut side shows a mark: {line}");
    assert!(!line.contains("(n/a)"), "{line}");
}

#[test]
fn jump_is_refused_while_a_launch_lands() {
    let mut a = launchable();
    choose_chat(&mut a);
    at(&mut a, 9_000, enter());
    assert!(
        a.notice().is_some_and(|n| n.contains("launching")),
        "{:?}",
        a.notice()
    );
    assert_eq!(a.input(), InputMode::Tasks);
}

#[test]
fn closing_the_board_while_launching_still_marks_the_task_doing() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    close_board(&mut a);
    assert!(a.board().is_none());
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].state, TaskState::Doing);
    assert_eq!(sent.tasks[0].launches.len(), 1);
    assert_eq!(sent.rev, 7, "the CAS rev the launch started from");
}

// A late answer of another board's save is not the answer of this board's
// mark: the mark stays in flight, and its own failure still says so.
#[test]
fn a_foreign_conflict_leaves_a_mark_in_flight_alone() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    let mut other = sent;
    other.rev += 3;
    other.tasks[0].launches.clear();
    let foreign = a.update(answer(
        own(&a) + 40,
        PaneId::FIRST,
        TasksReply::Conflict(other),
    ));
    assert!(
        saves(&foreign).is_empty(),
        "no retry on A's disk: {foreign:?}"
    );
    let failed = TasksReply::Failed(Failure::Io("disk full".into()));
    a.update(answer(own(&a), PaneId::FIRST, failed));
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(notice.contains("#1 was not marked doing"), "{notice}");
}

// The folder takes no tasks any more when the mark is saved: the board closes,
// and the notice says the task was not marked, and why.
#[test]
fn a_mark_that_is_refused_is_said_with_its_reason() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    the_save(&probed(&mut a, pane, Verdict::Concrete));
    a.update(answer(own(&a), PaneId::FIRST, refused()));
    let line = format!("tasks: the agent opened but #1 was not marked doing \u{b7} {TOO_BROAD}");
    assert!(
        a.notice().is_some_and(|n| n.starts_with(&line)),
        "{:?}",
        a.notice()
    );
    assert!(a.board().is_none());
}

// The file cannot be read or written when the mark is saved: said the same way.
#[test]
fn a_mark_that_met_a_read_only_file_is_said_with_its_reason() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    the_save(&probed(&mut a, pane, Verdict::Concrete));
    let why = ReadOnly::Newer;
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::ReadOnly(why)));
    let line = format!(
        "tasks: the agent opened but #1 was not marked doing \u{b7} {}",
        why.line()
    );
    assert!(
        a.notice().is_some_and(|n| n.starts_with(&line)),
        "{:?}",
        a.notice()
    );
}

// A foreign Conflict does not touch the open board, but the board is read
// again so what it shows is not stale; nothing is saved on the stale store.
#[test]
fn a_foreign_conflict_makes_the_open_board_read_again() {
    let (mut a, _sent) = facts_out();
    let disk = done(&branched(), &[1]);
    let foreign = a.update(answer(
        own(&a) + 40,
        PaneId::FIRST,
        TasksReply::Conflict(disk.clone()),
    ));
    let reads = loads(&foreign);
    let [LocalCmd::TasksLoad { seq, .. }] = reads.as_slice() else {
        panic!("one read expected: {foreign:?}");
    };
    assert_eq!(*seq, own(&a));
    assert!(saves(&foreign).is_empty(), "{foreign:?}");
    // The board's own conflict still saves the facts again, without a read.
    let own_one = a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert!(loads(&own_one).is_empty(), "{own_one:?}");
    assert_eq!(saves(&own_one).len(), 1, "{own_one:?}");
}

// A foreign failure says its word but blocks nothing and ends no wait.
#[test]
fn a_foreign_failure_leaves_the_open_board_alone() {
    let (mut a, sent) = facts_out();
    let failed = TasksReply::Failed(Failure::Io("other disk".into()));
    let effects = a.update(answer(own(&a) + 40, PaneId::FIRST, failed));
    assert!(
        saves(&effects).is_empty() && loads(&effects).is_empty(),
        "{effects:?}"
    );
    assert!(a.board().is_some_and(|b| b.store().is_some()));
    // Its own save is still out: when it goes through, the facts are not
    // held again and saved a second time.
    let next = settled(&mut a, sent);
    assert!(saves(&next).is_empty(), "{next:?}");
}

// A read of the closed board's number is not the answer of its save.
#[test]
fn a_load_does_not_consume_the_ids_of_a_closed_boards_save() {
    let (mut a, _sent) = facts_out();
    let closed = own(&a);
    close_board(&mut a);
    a.update(answer(
        closed,
        PaneId::FIRST,
        TasksReply::Loaded(branched()),
    ));
    let failed = TasksReply::Failed(Failure::Io("disk full".into()));
    a.update(answer(closed, PaneId::FIRST, failed));
    let said = a.notice().unwrap_or_default().to_owned();
    assert!(
        said.ends_with("#1 has no result yet; v then u reads it"),
        "{said}"
    );
}

#[test]
fn a_conflict_on_the_marking_save_says_the_task_is_unmarked() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    let mut disk = sent;
    disk.rev += 3;
    disk.tasks[0].launches.clear();
    disk.tasks[0].state = TaskState::Todo;
    // The mark is retried once on what the disk has, then given up.
    let retry = a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Conflict(disk.clone()),
    ));
    assert_eq!(saves(&retry).len(), 1, "{retry:?}");
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("the agent opened but #1 was not marked doing")
            && notice.contains("the file changed on disk"),
        "{notice}"
    );
    // The board shows the file again; another launch is allowed once the
    // task's live chat is confirmed shared.
    reopen(&mut a);
    let asked = choose_chat_at(&mut a, 20_000);
    assert!(probe_effects(&asked).is_empty(), "{asked:?}");
    let effects = at(&mut a, 23_000, key('y'));
    assert_eq!(probe_effects(&effects).len(), 1, "{effects:?}");
}

/// A board where `a`, Enter, `y` waits on git for task #2's worktree.
fn creating_for_two() -> App {
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    a.update_settled(enter());
    a.update_settled(key('y'));
    a
}

fn two_added() -> AppEvent {
    AppEvent::TaskGit(TaskGitReply::Added {
        seq: 1,
        id: TaskId(2),
        branch: "task/2-b".to_owned(),
        path: "/launch-task-2-b".to_owned(),
        base: "origin/main".to_owned(),
        start: "abc".to_owned(),
        stacked_on: None,
    })
}

fn saved_with_tree_for_two(own: u64) -> AppEvent {
    let mut disk = store(&["a", "b"]);
    disk.tasks[1].worktree = Some("/launch-task-2-b".to_owned());
    disk.rev = 9;
    answer(
        own,
        PaneId::FIRST,
        TasksReply::Saved {
            store: disk,
            gitignore: None,
        },
    )
}

#[test]
fn an_added_that_is_not_recorded_forgets_the_launch_that_waited() {
    // The task already has a worktree when git answers.
    let mut a = creating_for_two();
    let mut has = store(&["a", "b"]);
    has.tasks[1].worktree = Some("/launch-task-2-b".to_owned());
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(has)));
    a.update(two_added());
    let effects = a.update(saved_with_tree_for_two(own(&a)));
    assert!(probe_effects(&effects).is_empty(), "{effects:?}");
    assert_eq!(a.tab_count(), 1);
    // The task is gone when git answers: nothing can be recorded.
    let mut a = creating_for_two();
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    a.update(two_added());
    let effects = a.update(saved_with_tree_for_two(own(&a)));
    assert!(probe_effects(&effects).is_empty(), "{effects:?}");
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn a_refused_folder_names_the_reason() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    probe_result(&mut a, pane, Err(Refusal::NotFound));
    assert!(
        a.notice().is_some_and(|n| n.contains("folder not found")),
        "{:?}",
        a.notice()
    );
}

/// A board whose task #1 has a worktree its chat found gone.
fn with_gone_tree() -> App {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    probe_result(&mut a, pane, Err(Refusal::NotFound));
    a
}

#[test]
fn a_gone_worktree_can_be_forgotten_with_y_only() {
    let mut a = with_gone_tree();
    a.update_settled(key('s'));
    assert_eq!(
        prompt(&a).as_deref(),
        Some("#1's worktree /launch-task-1-a is gone; y forgets it")
    );
    assert!(
        a.update_settled(key('n')).is_empty(),
        "any other key keeps it"
    );
    super::board_attention::wait(1_000);
    a.update_settled(key('s'));
    let sent = the_save(&a.update_settled(key('y')));
    let task = &sent.tasks[0];
    assert_eq!(
        (&task.worktree, &task.branch, &task.base),
        (&None, &None, &None)
    );
    assert!(!task.extra.contains_key("start"));
}

#[test]
fn a_task_whose_worktree_folder_is_gone_can_be_deleted() {
    let mut a = with_gone_tree();
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    assert_eq!(sent.tasks.len(), 1);
}

#[test]
fn an_existing_worktree_keeps_s_and_d_refused() {
    let mut a = launchable();
    a.update_settled(key('s'));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("already has a worktree"))
    );
    a.update_settled(key('d'));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("still has a worktree"))
    );
    assert_eq!(prompt(&a), None);
}

#[test]
fn a_closed_pane_drops_its_link_and_a_pending_launch() {
    let mut a = launchable();
    choose_chat(&mut a);
    let pane = a.focused();
    a.remove_pane(pane);
    assert!(a.task_of(pane).is_none());
    assert!(a.task_opening.is_empty());
    assert!(a.task_links.is_empty());
    // The probe never answers: the board is not stuck launching.
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
}

#[test]
fn opening_the_picker_detects_the_agents_off_the_ui_thread() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    let effects = a.update_settled(key('a'));
    let seq = own(&a);
    assert_eq!(git_cmds(&effects), vec![TaskGitCmd::Agents { seq }]);
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("claude ✗"),
        "none are known before the answer: {line}"
    );
    let found = vec!["claude".to_owned()];
    let seq = own(&a);
    a.update(AppEvent::TaskGit(TaskGitReply::Agents { seq, found }));
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("claude") && !line.contains("claude ✗"),
        "{line}"
    );
    assert!(line.contains("codex ✗"), "{line}");
    // A refused `a` detects nothing.
    a.update_settled(esc());
    a.update_settled(esc());
    let mut a = launched(80, 25);
    press(&mut a, "B");
    assert!(a.update_settled(key('a')).is_empty());
}

// ---- S4: terminal agents ----

use crate::core::{
    pty::{PtyEvent, SpawnSpec},
    tasks::launch::{EXIT_COLS, EXIT_ROWS, End, Link},
};

pub(super) fn spawns(effects: &[Effect]) -> Vec<(PaneId, SpawnSpec)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::SpawnPane(id, spec) => Some((*id, spec.clone())),
            _ => None,
        })
        .collect()
}

/// `a`, Down `row` times, Enter: the choice of the picker row of task #1.
pub(super) fn choose_row(a: &mut App, row: usize, ms: u64) -> Vec<Effect> {
    at(a, ms, key('a'));
    for n in 0..row {
        at(a, ms + 50 * (n as u64 + 1), key('j'));
    }
    at(a, ms + 500, enter())
}

/// The first output of the process: what marks the task.
pub(super) fn first_output(a: &mut App, pane: PaneId) -> Vec<Effect> {
    a.update(AppEvent::Pty(pane, PtyEvent::Output(b"hello\r\n".to_vec())))
}

/// The board opened again after a launch, with `claude` and `codex` found.
pub(super) fn reopen(a: &mut App) {
    close_board_if_open(a);
    let seq = load_seq(&press(a, "B"));
    a.update(answer(
        seq,
        PaneId::FIRST,
        TasksReply::Loaded(launched_store()),
    ));
    let found = vec!["claude".to_owned(), "codex".to_owned()];
    let seq = own(a);
    a.update(AppEvent::TaskGit(TaskGitReply::Agents { seq, found }));
}

pub(super) fn term_of(a: &App, id: u32) -> crate::core::tasks::launch::Term {
    match a.task_links[&task_key(id)].last() {
        Some(Link::Term(term)) => term.clone(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn terminal_agent_spawns_in_the_worktree() {
    let mut a = launchable();
    let effects = choose_row(&mut a, 1, 1_000);
    let [(pane, spec)] = spawns(&effects).try_into().unwrap();
    assert_eq!(spec.program, PathBuf::from("claude"));
    assert!(spec.args.is_empty() && spec.report_status);
    assert_eq!(spec.cwd, PathBuf::from(TREE));
    assert!(probe_effects(&effects).is_empty(), "no chat folder probe");
    assert_eq!(a.tab_count(), 2, "a tab of its own for the task");
    assert_eq!(a.focused(), pane);
    assert!(saves(&effects).is_empty(), "marked once the process runs");
    assert_eq!(term_of(&a, 1).program, "claude");
}

/// #1 waits on #2, which is done with a result whose every text holds
/// `MARKER`, and `claude` is on the PATH.
const MARKER: &str = "HANDOFF-MARKER-7431";

fn blocked_on_a_result() -> App {
    let mut store = store(&["Use the login", &format!("Fix {MARKER}")]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    store.tasks[0].blocked_by = vec![TaskId(2)];
    store.tasks[0].note = format!("note {MARKER}");
    store.tasks[1].state = TaskState::Done;
    store.tasks[1].branch = Some(format!("task/2-{MARKER}"));
    let result = TaskResult {
        branch: Some(format!("task/2-{MARKER}")),
        pr: Some(88),
        files: vec![format!("src/{MARKER}.rs")],
        files_total: 1,
        commits: vec![format!("commit {MARKER}")],
        commits_total: 1,
        note: format!("note {MARKER}"),
        captured: 99,
        ..TaskResult::default()
    };
    result.write(&mut store.tasks[1]);
    found(launchable_with(store), &["claude", "codex"])
}

// Spec (agent-launch, terminal agents get no task text at spawn; scenario
// "Spawn carries nothing"): a task with a blocker that has a result spawns
// the very process a task with none does, and nothing is written to its PTY
// at spawn or when it first speaks.
#[test]
fn spawn_carries_nothing() {
    let mut a = blocked_on_a_result();
    let effects = choose_row(&mut a, 1, 1_000);
    let [(pane, spec)] = spawns(&effects).try_into().unwrap();
    assert!(spec.args.is_empty(), "{:?}", spec.args);
    assert!(
        !format!("{spec:?}").contains(MARKER),
        "no text of the blocker in the spawn: {spec:?}"
    );
    // The same launch of a task with no blocker: the same spec, byte for byte.
    let [(_, plain)] = spawns(&choose_row(&mut launchable(), 1, 1_000))
        .try_into()
        .unwrap();
    assert_eq!(spec, plain);
    // Not one byte reaches the PTY, nor a chat, at spawn or at first output.
    let later = first_output(&mut a, pane);
    for effect in effects.iter().chain(&later) {
        assert!(
            !matches!(effect, Effect::WritePty(..) | Effect::ChatSend { .. }),
            "{effect:?}"
        );
        // The save of the task file holds the store, as it should: only what
        // reaches the process counts.
        if matches!(effect, Effect::SpawnPane(..)) {
            assert!(!format!("{effect:?}").contains(MARKER), "{effect:?}");
        }
    }
}

#[test]
fn the_task_is_marked_when_the_process_first_speaks() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let sent = the_save(&first_output(&mut a, pane));
    assert_eq!(sent.tasks[0].state, TaskState::Doing);
    assert_eq!(sent.tasks[0].launches[0].kind, "claude");
    assert!(sent.tasks[0].launches[0].extra.is_empty());
    assert!(
        saves(&first_output(&mut a, pane)).is_empty(),
        "once per launch"
    );
}

#[test]
fn a_failed_spawn_leaves_the_task() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = a.update(AppEvent::SpawnFailed(pane, "no such file".into()));
    assert!(saves(&effects).is_empty());
    assert!(a.pane(pane).is_none() && a.task_links.is_empty());
    assert_eq!(a.tab_count(), 1);
    assert!(
        a.notice().is_some_and(|n| n.contains("tasks:")),
        "{:?}",
        a.notice()
    );
    assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Todo);
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some(), "the board is free again");
}

#[test]
fn masking_notice_not_masked() {
    let mut a = launchable();
    a.update_settled(key('a'));
    assert!(!prompt(&a).unwrap().contains("masked"), "not for the chat");
    a.update_settled(key('j'));
    assert!(prompt(&a).is_some_and(|p| p.contains("not masked")));
    a.update_settled(esc());
    // Every launch says it again, with the program named.
    let said = |a: &App| {
        a.notice()
            .is_some_and(|n| n.contains("cannot mask") && n.contains("claude"))
    };
    let pane = spawns(&choose_row(&mut a, 1, 5_000))[0].0;
    assert!(said(&a), "{:?}", a.notice());
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    reopen(&mut a);
    let again = choose_row(&mut a, 1, 20_000);
    assert_eq!(spawns(&again).len(), 1);
    assert!(said(&a), "{:?}", a.notice());
}

#[test]
fn second_agent_needs_confirm() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    reopen(&mut a);
    let second = choose_row(&mut a, 2, 9_000);
    assert!(spawns(&second).is_empty(), "nothing before the y");
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("share") && line.contains("overwrite"),
        "{line}"
    );
    assert!(line.contains("y "), "{line}");
    let yes = at(&mut a, 12_000, key('y'));
    let [(_, spec)] = spawns(&yes).try_into().unwrap();
    assert_eq!(spec.program, PathBuf::from("codex"));
    assert_eq!(spec.cwd, PathBuf::from(TREE), "the same worktree");
    let adds = git_cmds(&yes);
    assert!(
        adds.iter().all(|c| !matches!(c, TaskGitCmd::Add { .. })),
        "no second worktree: {adds:?}"
    );
    assert_eq!(a.tab_count(), 2, "split into the task tab");
}

#[test]
fn second_agent_declined_noop() {
    for other in [key('n'), esc(), enter()] {
        let mut a = launchable();
        let first = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
        let effects = first_output(&mut a, first);
        land(&mut a, &effects);
        reopen(&mut a);
        choose_row(&mut a, 2, 9_000);
        let effects = at(&mut a, 12_000, other);
        assert!(spawns(&effects).is_empty() && probe_effects(&effects).is_empty());
        assert_eq!(prompt(&a), None);
        assert!(
            a.notice().is_some_and(|n| n.contains("cancelled")),
            "{:?}",
            a.notice()
        );
        assert_eq!(a.tabs[a.active_tab()].tree.leaves().len(), 1);
    }
}

#[test]
fn a_held_y_does_not_confirm_the_second_agent() {
    let mut a = launchable();
    let first = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, first);
    land(&mut a, &effects);
    reopen(&mut a);
    choose_row(&mut a, 2, 9_000);
    at(&mut a, 9_600, key('y'));
    // The y that confirmed was a press; its repeats do nothing more.
    assert!(at(&mut a, 9_630, repeat('y')).is_empty());
    assert_eq!(a.tabs[a.active_tab()].tree.leaves().len(), 2, "one launch");
}

#[test]
fn a_chat_after_a_chat_also_asks() {
    let mut a = launchable();
    choose_chat(&mut a);
    let first = a.focused();
    let effects = probed(&mut a, first, Verdict::Concrete);
    land(&mut a, &effects);
    reopen(&mut a);
    let effects = choose_chat_at(&mut a, 9_000);
    assert!(probe_effects(&effects).is_empty());
    assert!(prompt(&a).is_some_and(|p| p.contains("share")));
}

#[test]
fn no_confirmation_once_the_earlier_agent_ended() {
    let mut a = launchable();
    let first = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, first);
    land(&mut a, &effects);
    a.update(AppEvent::Pty(first, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(first, PtyEvent::Exited));
    reopen(&mut a);
    let effects = choose_row(&mut a, 2, 9_000);
    assert_eq!(spawns(&effects).len(), 1, "{effects:?}");
}

fn ended_with(status: Option<u32>, stopped: bool) -> End {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    if stopped
        && let Some(Link::Term(t)) = a
            .task_links
            .get_mut(&task_key(1))
            .and_then(|l| l.last_mut())
    {
        t.stopped = true;
    }
    if let Some(code) = status {
        a.update(AppEvent::Pty(pane, PtyEvent::Status(code)));
    }
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    term_of(&a, 1).end.expect("ended").0
}

#[test]
fn exit0_done() {
    assert_eq!(ended_with(Some(0), false), End::Done);
}

#[test]
fn exit_nonzero_failed() {
    assert_eq!(ended_with(Some(2), false), End::Failed);
    assert_eq!(
        ended_with(None, false),
        End::Failed,
        "gone without a status"
    );
}

#[test]
fn stopped_is_cancelled() {
    assert_eq!(ended_with(Some(130), true), End::Cancelled);
}

#[test]
fn status_hook_before_remove_pane() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    a.update(AppEvent::Pty(pane, PtyEvent::Status(3)));
    assert!(a.pane(pane).is_some(), "still there until it exits");
    assert_eq!(term_of(&a, 1).status, Some(3));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert!(a.pane(pane).is_some(), "the pane stays, marked");
    assert_eq!(
        term_of(&a, 1).end.map(|e| e.0),
        Some(End::Failed),
        "the link stays"
    );
}

#[test]
fn a_closed_running_agent_is_recorded_as_cancelled_with_its_tail() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    a.remove_pane(pane);
    let term = term_of(&a, 1);
    assert_eq!(term.end.map(|e| e.0), Some(End::Cancelled));
    assert_eq!(term.tail, ["hello"]);
    // One that never spoke leaves nothing behind.
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    a.remove_pane(pane);
    assert!(a.task_links.is_empty());
}

#[test]
fn terminal_tiles_say_what_they_are() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    let tiles = a.board_tiles();
    let [tile] = tiles.as_slice() else {
        panic!("{tiles:?}")
    };
    assert_eq!(tile.chip.label(), "running");
    assert_eq!(tile.term, Some("claude"));
    let mine = crate::core::tasks::usage::Usage::of("claude", "terminal");
    assert_eq!((&tile.usage, &tile.loadout), (&mine, &None), "no data");
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    let tiles = a.board_tiles();
    assert_eq!(tiles.len(), 1, "an ended agent keeps its tile");
    assert_eq!(tiles[0].chip.label(), "done");
}

#[test]
fn pty_size_unchanged_by_board() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    let effects = press(&mut a, "B");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::ResizePty(..))),
        "{effects:?}"
    );
}

/// A task #1 with a live `claude`, the board open on it again.
fn running_claude() -> (App, PaneId) {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    reopen(&mut a);
    (a, pane)
}

#[test]
fn exit_copies_tail_once_bounded() {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    for n in 0..60 {
        let line = format!("line {n} {}\x07\r\n", "y".repeat(300));
        a.update(AppEvent::Pty(pane, PtyEvent::Output(line.into_bytes())));
    }
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    let tail = term_of(&a, 1).tail;
    assert!(
        !tail.is_empty() && tail.len() <= EXIT_ROWS,
        "{}",
        tail.len()
    );
    assert!(tail.iter().all(|l| l.chars().count() <= EXIT_COLS));
    assert!(tail.iter().all(|l| !l.contains('\u{7}')));
    // Once: a second exit event copies nothing again.
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert_eq!(term_of(&a, 1).tail, tail);
}

#[test]
fn stop_asks_then_ends_the_agent_as_cancelled() {
    let (mut a, pane) = running_claude();
    a.update_settled(key('x'));
    let line = prompt(&a).unwrap();
    assert!(line.contains("stop") && line.contains("claude"), "{line}");
    assert!(a.pane(pane).is_some(), "nothing before the y");
    let effects = at(&mut a, 30_000, key('y'));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ClosePane(p) if *p == pane))
    );
    assert!(a.pane(pane).is_some(), "the pane stays, marked");
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Cancelled));
    // The process still reports its exit: it changes nothing.
    a.update(AppEvent::Pty(pane, PtyEvent::Status(137)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Cancelled));
    assert_eq!(a.board_tiles()[0].chip.label(), "cancelled");
    // An ended agent cannot be stopped again.
    a.update_settled(key('x'));
    assert_eq!(prompt(&a), None);
    assert!(
        a.notice().is_some_and(|n| n.contains("no live agent")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn stop_declined_noop() {
    for other in [key('n'), esc(), enter()] {
        let (mut a, pane) = running_claude();
        a.update_settled(key('x'));
        let effects = at(&mut a, 30_000, other);
        assert!(effects.is_empty());
        assert!(a.pane(pane).is_some());
        assert!(term_of(&a, 1).end.is_none());
        assert!(
            a.notice().is_some_and(|n| n.contains("not stopped")),
            "{:?}",
            a.notice()
        );
    }
    // A held y confirms nothing.
    let (mut a, pane) = running_claude();
    a.update_settled(key('x'));
    assert!(at(&mut a, 30_000, repeat('y')).is_empty());
    assert!(a.pane(pane).is_some());
}

#[test]
fn stop_says_why_when_there_is_nothing_to_stop() {
    let mut a = launchable();
    a.update_settled(key('x'));
    assert_eq!(prompt(&a), None);
    assert!(a.notice().is_some_and(|n| n.contains("no live agent")));
    // A chat is stopped from its own pane: the board says where.
    let mut a = launchable();
    choose_chat(&mut a);
    let chat = a.focused();
    let effects = probed(&mut a, chat, Verdict::Concrete);
    land(&mut a, &effects);
    reopen(&mut a);
    a.update_settled(key('x'));
    assert_eq!(prompt(&a), None);
    assert!(
        a.notice().is_some_and(|n| n.contains("Enter opens it")),
        "{:?}",
        a.notice()
    );
}

// ---- S4b: review fixes ----

/// Task #1 launched with `claude`, whose process has not spoken yet.
fn launching_claude() -> (App, PaneId) {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    (a, pane)
}

fn ended_link(a: &App) -> Link {
    Link::Term(crate::core::tasks::launch::Term {
        pane: PaneId::FIRST,
        program: "claude",
        since: a.now(),
        status: Some(0),
        stopped: false,
        end: Some((End::Done, a.now())),
        tail: Vec::new(),
    })
}

#[test]
fn a_refused_spawn_names_why_and_a_gone_worktree_can_be_forgotten() {
    let (mut a, pane) = launching_claude();
    a.dir_exists = |_| false;
    let why = "the worktree /launch-task-1-a is gone\u{202e}\x1b[31m";
    a.update(AppEvent::SpawnFailed(pane, why.into()));
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(notice.contains("is gone"), "{notice}");
    assert!(
        !notice.contains('\u{202e}') && !notice.contains('\x1b'),
        "{notice}"
    );
    a.update_settled(key('s'));
    let line = prompt(&a).unwrap_or_default();
    assert!(line.contains("is gone; y forgets it"), "{line}");
}

#[test]
fn x_stops_an_agent_that_has_not_spoken_yet() {
    let (mut a, pane) = launching_claude();
    at(&mut a, 2_500, key('x'));
    let line = prompt(&a).unwrap_or_default();
    assert!(line.contains("stop #1's claude"), "{line} {:?}", a.notice());
    at(&mut a, 5_000, key('y'));
    assert!(a.pane(pane).is_some(), "the pane stays, marked");
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Cancelled));
    a.update_settled(key('+'));
    assert!(prompt(&a).is_some(), "the board is free again");
}

#[test]
fn a_launch_that_prints_nothing_stops_waiting_after_a_while() {
    let (mut a, _) = launching_claude();
    assert!(a.memory_waiting(), "the timer must run while it waits");
    at(&mut a, 5_000, AppEvent::MemoryTick);
    at(&mut a, 5_500, key('+'));
    assert!(
        a.notice().is_some_and(|n| n.contains("launching")),
        "not yet"
    );
    at(&mut a, 40_000, AppEvent::MemoryTick);
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("#1's agent has not printed anything yet"),
        "{notice}"
    );
    at(&mut a, 41_000, key('+'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    assert!(!a.memory_waiting());
}

#[test]
fn the_mark_is_saved_at_the_rev_the_board_has_now_and_retried_once() {
    let (mut a, pane) = launching_claude();
    let mut newer = store(&["a", "b"]);
    newer.tasks[0].worktree = Some(TREE.to_owned());
    newer.rev = 9;
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Saved {
            store: newer,
            gitignore: None,
        },
    ));
    let sent = the_save(&first_output(&mut a, pane));
    assert_eq!(sent.rev, 9, "not the rev the launch started from");
    let mut disk = sent.clone();
    disk.rev += 3;
    disk.tasks[0].launches.clear();
    disk.tasks[0].state = TaskState::Todo;
    let retry = a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Conflict(disk.clone()),
    ));
    let again = the_save(&retry);
    assert_eq!(again.rev, disk.rev);
    assert_eq!(again.tasks[0].state, TaskState::Doing);
    assert_eq!(again.tasks[0].launches.len(), 1);
    assert!(!a.notice().unwrap_or_default().contains("not marked"));
    let last = a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert!(saves(&last).is_empty(), "once");
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("#1 was not marked doing"))
    );
}

#[test]
fn a_late_mark_never_pulls_the_user_out_of_an_edit() {
    let (mut a, pane) = launching_claude();
    at(&mut a, 40_000, AppEvent::MemoryTick);
    at(&mut a, 40_500, key('+'));
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
}

#[test]
fn an_agent_that_exits_as_the_last_pane_keeps_its_pane() {
    let (mut a, pane) = launching_claude();
    first_output(&mut a, pane);
    a.remove_pane(PaneId::FIRST);
    assert_eq!(a.tab_count(), 1);
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    let effects = a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Quit)),
        "{effects:?}"
    );
    assert!(a.pane(pane).is_some(), "its ended state stays on screen");
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Done));
}

#[test]
fn the_stop_confirmation_never_stops_another_agent() {
    let mut a = launchable();
    let first = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, first);
    land(&mut a, &effects);
    reopen(&mut a);
    choose_row(&mut a, 2, 9_000);
    let second = spawns(&at(&mut a, 12_000, key('y')))[0].0;
    at(&mut a, 13_000, key('x'));
    assert!(
        prompt(&a).is_some_and(|p| p.contains("codex")),
        "{:?}",
        prompt(&a)
    );
    // It ends while the question is open.
    a.update(AppEvent::Pty(second, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(second, PtyEvent::Exited));
    let effects = at(&mut a, 30_000, key('y'));
    assert!(effects.is_empty(), "{effects:?}");
    assert!(a.pane(first).is_some(), "the claude is not the codex");
    assert!(term_of_pane(&a, first).end.is_none());
    assert!(a.notice().is_some_and(|n| n.contains("no live agent")));
}

fn term_of_pane(a: &App, pane: PaneId) -> crate::core::tasks::launch::Term {
    a.task_links
        .values()
        .flatten()
        .find_map(|l| match l {
            Link::Term(t) if t.pane == pane => Some(t.clone()),
            _ => None,
        })
        .expect("a link")
}

#[test]
fn ended_links_are_capped_and_a_deleted_tasks_links_go() {
    let (mut a, pane) = launching_claude();
    first_output(&mut a, pane);
    let old: Vec<Link> = (0..10).map(|_| ended_link(&a)).collect();
    a.task_links
        .get_mut(&task_key(1))
        .unwrap()
        .splice(0..0, old);
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    let links = &a.task_links[&task_key(1)];
    let ended = links
        .iter()
        .filter(|l| matches!(l, Link::Term(t) if t.end.is_some()));
    assert_eq!(ended.count(), 8, "{}", links.len());
    assert_eq!(links.last().map(Link::pane), Some(pane), "the newest stays");
    let mut a = open(&["a", "b"]);
    let link = ended_link(&a);
    a.task_links.insert(task_key(1), vec![link]);
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    settle(&mut a, sent);
    assert!(!a.task_links.contains_key(&task_key(1)));
}

// ---- S4b: re-review fixes ----

/// The disk after another writer changed it: task #1 is still `todo`.
fn changed_disk(sent: &Store) -> Store {
    let mut disk = sent.clone();
    disk.rev += 3;
    disk.tasks[0].launches.clear();
    disk.tasks[0].state = TaskState::Todo;
    disk
}

#[test]
fn a_conflict_while_the_mark_is_retried_says_it_is_marking_again() {
    let (mut a, pane) = launching_claude();
    let sent = the_save(&first_output(&mut a, pane));
    let disk = changed_disk(&sent);
    let retry = a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert_eq!(saves(&retry).len(), 1, "{retry:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: #1 changed on disk; marking it doing again")
    );
    // The launch still waits for the retry to end.
    assert!(a.launch_waiting());
}

#[test]
fn a_retry_that_cannot_be_built_says_the_task_is_gone_and_ends_the_wait() {
    let (mut a, pane) = launching_claude();
    let sent = the_save(&first_output(&mut a, pane));
    let mut disk = changed_disk(&sent);
    disk.tasks.clear();
    let retry = a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert!(saves(&retry).is_empty(), "{retry:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: the agent opened but #1 was not marked doing (it is gone)")
    );
    assert!(!a.launch_waiting(), "nothing is left to wait for");
}

#[test]
fn the_wait_of_a_launch_ends_when_the_retried_mark_ends() {
    let (mut a, pane) = launching_claude();
    let sent = the_save(&first_output(&mut a, pane));
    let disk = changed_disk(&sent);
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Conflict(disk.clone()),
    ));
    assert!(a.launch_waiting());
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert!(!a.launch_waiting());
}

// Merge check (task-board S6).

use crate::core::tasks::{
    launch::Probe,
    merge::{Found, Pr, PrState},
};

/// A board on tasks `a` (doing, with a branch) and `b` (no branch).
pub(super) fn merge_store() -> Store {
    let mut store = store(&["a", "b"]);
    let task = &mut store.tasks[0];
    task.state = TaskState::Doing;
    task.branch = Some("task/1-a".to_owned());
    task.base = Some("origin/main".to_owned());
    task.worktree = Some("/srv/app-task-1-a".to_owned());
    task.extra.insert("start".to_owned(), "abc".into());
    store
}

pub(super) fn open_merge() -> (App, Vec<Effect>) {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(merge_store())));
    (a, effects)
}

pub(super) fn merges(effects: &[Effect]) -> Vec<(u64, Vec<Probe>)> {
    let mut found = Vec::new();
    for cmd in git_cmds(effects) {
        if let TaskGitCmd::Merge { seq, probes, .. } = cmd {
            found.push((seq, probes));
        }
    }
    found
}

pub(super) fn merged_reply(seq: u64, found: Found) -> AppEvent {
    let found = vec![(TaskId(1), found)];
    AppEvent::TaskGit(TaskGitReply::Merged { seq, found })
}

/// A merged pull request, as the check found it for #1.
pub(super) fn pr_merged() -> Found {
    pr(4, PrState::Merged)
}

fn pr(number: u64, state: PrState) -> Found {
    Found::Gh(Some(Pr { number, state }))
}

fn task_one(store: &Store) -> &Task {
    store.tasks.iter().find(|t| t.id == TaskId(1)).unwrap()
}

#[test]
fn open_triggers_check() {
    let (_a, effects) = open_merge();
    let found = merges(&effects);
    assert_eq!(found.len(), 1, "{effects:?}");
    let probes = &found[0].1;
    let want = Probe {
        id: TaskId(1),
        branch: "task/1-a".to_owned(),
        base: Some("origin/main".to_owned()),
        start: Some("abc".to_owned()),
    };
    assert_eq!(probes, &vec![want], "only tasks with a branch");
    // A board with no branch asks nothing.
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    assert!(merges(&effects).is_empty(), "{effects:?}");
}

#[test]
fn r_rechecks() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    // A check is running: a second one is not started, and it says so.
    let again = a.update_settled(key('R'));
    assert!(merges(&again).is_empty(), "{again:?}");
    assert!(a.notice().is_some_and(|n| n.contains("already running")));
    a.update(merged_reply(seq, Found::Gh(None)));
    let_go();
    let again = a.update_settled(key('R'));
    assert_eq!(merges(&again).len(), 1, "{again:?}");
    // `r` is still the rename key.
    a.update(merged_reply(merges(&again)[0].0, Found::Gh(None)));
    a.update_settled(key('r'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("rename")));
}

#[test]
fn r_with_nothing_to_check_says_so() {
    let mut a = open(&["a"]);
    let effects = a.update_settled(key('R'));
    assert!(merges(&effects).is_empty());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("no task has a branch"))
    );
}

#[test]
fn save_after_move_uses_rev() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let effects = a.update(merged_reply(seq, pr(4, PrState::Merged)));
    let sent = the_save(&effects);
    assert_eq!(sent.rev, 7, "the rev the board read");
    let task = task_one(&sent);
    assert_eq!((task.state, task.pr), (TaskState::Done, Some(4)));
    assert_ne!(task.updated, 10, "touched");
    // The board shows it when the save comes back.
    assert_eq!(a.board().unwrap().tasks().len(), 2);
    let shown = a.board().unwrap().tasks();
    assert!(
        shown
            .iter()
            .any(|t| t.id == TaskId(1) && t.state == TaskState::Doing)
    );
    settle(&mut a, sent);
    let shown = a.board().unwrap().tasks();
    assert!(
        shown
            .iter()
            .any(|t| t.id == TaskId(1) && t.state == TaskState::Done)
    );
    assert!(
        a.notice().is_some_and(|n| n.contains("#1")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn open_pr_moves_to_review_and_records_it() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let sent = the_save(&a.update(merged_reply(seq, pr(9, PrState::Open))));
    assert_eq!(
        (task_one(&sent).state, task_one(&sent).pr),
        (TaskState::Review, Some(9))
    );
}

#[test]
fn gh_absent_falls_back() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let found = Found::Local {
        tip: "def".to_owned(),
        start: Some("abc".to_owned()),
        ancestor: true,
        here: None,
    };
    let sent = the_save(&a.update(merged_reply(seq, found)));
    assert_eq!(task_one(&sent).state, TaskState::Done);
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("as of the last fetch")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn closed_unmerged_says_so_and_moves_nothing() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let effects = a.update(merged_reply(seq, pr(4, PrState::Closed)));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("closed without merging"))
    );
    for sent in saves(&effects) {
        assert_eq!(task_one(&sent).state, TaskState::Doing);
    }
}

#[test]
fn check_failure_says_so_and_changes_nothing() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let effects = a.update(merged_reply(seq, Found::Unread));
    assert!(saves(&effects).is_empty());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("could not read the merge state"))
    );
    // A failed command ends the check too: R works again.
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let failed = TaskGitReply::Failed {
        seq,
        reason: "tasks: git is not installed or not on PATH".to_owned(),
    };
    a.update(AppEvent::TaskGit(failed));
    assert_eq!(merges(&a.update_settled(key('R'))).len(), 1);
}

#[test]
fn a_manual_check_with_nothing_to_move_says_so() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    a.update(merged_reply(seq, Found::Gh(None)));
    assert!(
        a.notice().is_none_or(|n| !n.contains("nothing")),
        "open is quiet"
    );
    let again = a.update_settled(key('R'));
    let (seq, _) = merges(&again).remove(0);
    a.update(merged_reply(seq, Found::Gh(None)));
    assert!(a.notice().is_some_and(|n| n.contains("nothing to move")));
}

#[test]
fn a_late_or_stale_answer_changes_nothing() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let stale = a.update(merged_reply(seq + 5, pr(4, PrState::Merged)));
    assert!(saves(&stale).is_empty());
    close_board(&mut a);
    let closed = a.update(merged_reply(seq, pr(4, PrState::Merged)));
    assert!(saves(&closed).is_empty());
    assert_eq!(a.input(), InputMode::Terminal);
}

#[test]
fn an_answer_during_a_save_is_not_applied_and_says_so() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    a.update_settled(key('m'));
    let moving = a.update_settled(key('4'));
    assert_eq!(saves(&moving).len(), 1, "a save is out");
    let effects = a.update(merged_reply(seq, pr(4, PrState::Merged)));
    assert!(saves(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("press R again")));
}

#[test]
fn the_keys_line_lists_refresh() {
    let mut a = open(&["a"]);
    a.update(key('w'));
    assert!(a.notice().is_some_and(|n| n.contains("R checks merges")));
}

#[test]
fn a_squash_merge_without_gh_moves_nothing_and_claims_nothing() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let found = Found::Local {
        tip: "def".to_owned(),
        start: Some("abc".to_owned()),
        ancestor: false,
        here: None,
    };
    let effects = a.update(merged_reply(seq, found.clone()));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_none_or(|n| !n.contains("merged")));
    let_go();
    let again = a.update_settled(key('R'));
    let (seq, _) = merges(&again).remove(0);
    a.update(merged_reply(seq, found));
    let line = a.notice().unwrap_or_default();
    assert!(
        line.contains("nothing to move") && !line.contains("merged"),
        "{line}"
    );
}

#[test]
fn unread_branches_are_counted_on_a_manual_check() {
    let mut store = merge_store();
    let mut second = Task::new(TaskId(3), "c", 10).unwrap();
    second.branch = Some("task/3-c".to_owned());
    store.tasks.push(second);
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, probes) = merges(&effects).remove(0);
    assert_eq!(probes.len(), 2);
    let both = |seq| {
        AppEvent::TaskGit(TaskGitReply::Merged {
            seq,
            found: vec![(TaskId(1), Found::Gh(None)), (TaskId(3), Found::Unread)],
        })
    };
    a.update(both(seq));
    assert!(
        a.notice().is_none_or(|n| !n.contains("could not be read")),
        "open is quiet"
    );
    let_go();
    let again = a.update_settled(key('R'));
    a.update(both(merges(&again).remove(0).0));
    let line = a.notice().unwrap_or_default();
    assert!(line.contains("1 could not be read"), "{line}");
}

#[test]
fn the_quiet_check_keeps_the_notice_on_screen() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.notice = Some("tasks: something earlier".to_owned());
    // Loaded with no branch: the open check has nothing to ask and stays quiet.
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store(&["a"]))));
    assert_eq!(a.notice(), Some("tasks: something earlier"));
}

// Cleanup of a done task's worktree (task-board S7).

use crate::core::tasks::cleanup::{Clean, Done, Reason, Verdict as Clearance};

/// What the `.lzr` thread answers to a save, with the effects it causes.
pub(super) fn settled(a: &mut App, mut store: Store) -> Vec<Effect> {
    store.rev += 1;
    let saved = TasksReply::Saved {
        store,
        gitignore: None,
    };
    a.update(answer(own(a), PaneId::FIRST, saved))
}

/// The cleanup commands: request, what, whether a pane is there, and whether
/// it removes.
pub(super) fn cleanups(effects: &[Effect]) -> Vec<(u64, Clean, bool, bool)> {
    let mut found = Vec::new();
    for cmd in git_cmds(effects) {
        if let TaskGitCmd::Cleanup {
            seq,
            task,
            live,
            remove,
            ..
        } = cmd
        {
            found.push((seq, task, live, remove));
        }
    }
    found
}

pub(super) fn cleaned(seq: u64, id: u32, verdict: Clearance, done: Option<Done>) -> AppEvent {
    let id = TaskId(id);
    AppEvent::TaskGit(TaskGitReply::Cleaned {
        seq,
        id,
        verdict,
        done,
    })
}

/// Two done tasks, each with a worktree and a branch.
fn done_store() -> Store {
    let mut store = store(&["a", "b"]);
    for (n, task) in store.tasks.iter_mut().enumerate() {
        task.state = TaskState::Done;
        task.branch = Some(format!("task/{}-x", n + 1));
        task.base = Some("main".to_owned());
        task.worktree = Some(format!("/w/app-task-{}-x", n + 1));
        task.extra.insert("start".to_owned(), "abc".into());
    }
    store
}

/// The board of [`done_store`] with `c` pressed on #1: the look is out.
fn asking_open() -> (App, u64) {
    let mut a = launchable_with(done_store());
    let effects = a.update_settled(key('c'));
    let (seq, ..) = cleanups(&effects).remove(0);
    (a, seq)
}

/// [`asking_open`] after the look came back: everything is allowed.
fn asking() -> (App, u64) {
    let (mut a, seq) = asking_open();
    a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, None));
    (a, seq)
}

/// Time passes: a prompt that just opened is armed.
pub(super) fn arm() {
    NOW_MS.with(|n| n.set(n.get() + 900));
}

#[test]
fn done_offers_cleanup() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let sent = the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    assert!(
        prompt(&a).is_none(),
        "nothing is asked before the save is in"
    );
    let asks = cleanups(&settled(&mut a, sent));
    assert_eq!(asks.len(), 1, "{asks:?}");
    let (_, clean, live, remove) = &asks[0];
    assert_eq!(
        (clean.id, clean.path.as_str()),
        (TaskId(1), "/srv/app-task-1-a")
    );
    assert_eq!(
        (clean.branch.as_deref(), clean.base.as_deref()),
        (Some("task/1-a"), Some("origin/main"))
    );
    assert_eq!((live, remove), (&false, &false), "a look, nothing removed");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #1?")));
}

#[test]
fn moving_to_done_by_hand_offers_cleanup() {
    let mut a = launchable();
    a.update_settled(key('m'));
    let sent = the_save(&a.update_settled(key('4')));
    let asks = cleanups(&settled(&mut a, sent));
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #1?")));
    // A task with no worktree is not offered anything.
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('m'));
    let sent = the_save(&a.update_settled(key('4')));
    assert!(cleanups(&settled(&mut a, sent)).is_empty());
    assert_eq!(prompt(&a), None);
}

#[test]
fn confirm_shows_size_and_state() {
    let (mut a, seq) = asking_open();
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("calculating…") && line.contains("checking…") && line.contains("task/1-x"),
        "{line}"
    );
    // Until the look is back, nothing is promised.
    assert!(
        !line.contains("y removes") && !line.contains("cancels"),
        "{line}"
    );
    a.update(sizes(
        FIRST_SIZES,
        &[("/w/app-task-1-x", Size::Bytes(14 * GB))],
    ));
    a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, None));
    let line = prompt(&a).unwrap();
    for part in ["14 GB", "task/1-x", "clean", "merged", "y removes"] {
        assert!(line.contains(part), "{part}: {line}");
    }
    // The keys come first: a footer that cuts the line loses the detail.
    assert!(line.starts_with("clean #1? y removes, n cancels"), "{line}");
}

#[test]
fn a_refused_look_names_why_in_the_confirmation() {
    let (mut a, seq) = asking_open();
    let why = vec![Reason::Locked, Reason::Untracked];
    a.update(cleaned(seq, 1, Clearance::Refuse(why), None));
    let line = prompt(&a).unwrap();
    // The reason comes first, and `y removes` is not said: it cannot.
    assert!(
        line.starts_with("#1 cannot be removed: locked, untracked files · n dismisses this"),
        "{line}"
    );
    assert!(!line.contains("y removes"), "{line}");
}

// The screen said it cannot be removed: a `y` then removes nothing, also when
// that has stopped being true since the look.
#[test]
fn a_y_on_a_worktree_shown_as_not_removable_asks_for_no_removal() {
    let (mut a, seq) = asking_open();
    let why = vec![Reason::Live];
    a.update(cleaned(seq, 1, Clearance::Refuse(why), None));
    arm();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: not removed: a pane is open there; close it first")
    );
    assert_eq!(prompt(&a), None);
}

#[test]
fn declined_noop() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('n'));
    assert!(cleanups(&effects).is_empty() && saves(&effects).is_empty());
    assert!(a.notice().is_some_and(|n| n.contains("cleanup cancelled")));
    assert_eq!(prompt(&a), None);
    assert_eq!(a.board().unwrap().tasks().len(), 2);
    // The answer of the look that was out changes nothing.
    let (mut a, seq) = asking_open();
    a.update_settled(key('x'));
    a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, None));
    assert_eq!(prompt(&a), None);
}

#[test]
fn only_an_unmodified_y_that_is_not_held_removes() {
    let (mut a, _) = asking();
    // The key that opened it, held, decides nothing.
    let held = a.update_settled(key('c'));
    assert!(held.is_empty() && prompt(&a).is_some(), "{held:?}");
    let ctrl_y = KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL);
    let effects = a.update_settled(AppEvent::Key(ctrl_y));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a), None);
    let (mut a, _) = asking();
    let_go();
    let effects = a.update_settled(key('y'));
    let asks = cleanups(&effects);
    assert_eq!(asks.len(), 1, "{effects:?}");
    assert!(asks[0].3, "y removes");
}

#[test]
fn y_removes_and_clears_the_record() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, clean, ..) = cleanups(&effects).remove(0);
    assert_eq!(clean.id, TaskId(1));
    let effects = a.update(cleaned(
        seq,
        1,
        Clearance::Remove { unread: false },
        Some(Done::Removed),
    ));
    let sent = the_save(&effects);
    let task = task_one(&sent);
    assert_eq!(
        (&task.worktree, &task.branch, &task.base, task.state),
        (&None, &None, &None, TaskState::Done)
    );
    assert!(!task.extra.contains_key("start"));
    assert!(a.notice().is_some_and(|n| n.contains("removed")));
    // Only a task that becomes done is offered; the other is left for `c`.
    let after = settled(&mut a, sent);
    assert!(
        cleanups(&after).is_empty() && prompt(&a).is_none(),
        "{after:?}"
    );
}

#[test]
fn a_branch_git_keeps_stays_in_the_record_with_a_notice() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let kept = Done::BranchKept("git branch -d refused it, not fully merged".to_owned());
    let sent = the_save(&a.update(cleaned(
        seq,
        1,
        Clearance::Remove { unread: false },
        Some(kept),
    )));
    let task = task_one(&sent);
    assert_eq!(
        (&task.worktree, task.branch.as_deref()),
        (&None, Some("task/1-x"))
    );
    let line = a.notice().unwrap();
    assert!(line.contains("task/1-x") && line.contains("kept"), "{line}");
}

#[test]
fn a_refusal_lists_every_reason_and_saves_nothing() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let why = vec![Reason::Untracked, Reason::NotMerged];
    let effects = a.update(cleaned(seq, 1, Clearance::Refuse(why), None));
    assert!(saves(&effects).is_empty());
    assert_eq!(
        a.notice(),
        Some("tasks: not removed: untracked files, commits not in the base branch")
    );
    assert_eq!(prompt(&a), None, "the board is free again");
}

#[test]
fn a_gone_folder_clears_the_record() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let sent = the_save(&a.update(cleaned(seq, 1, Clearance::Gone, None)));
    let task = task_one(&sent);
    assert_eq!((&task.worktree, &task.branch), (&None, &None));
    assert!(a.notice().is_some_and(|n| n.contains("already gone")));
}

#[test]
fn a_failed_cleanup_says_why_and_frees_the_board() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let line = "tasks: git could not remove the worktree: busy";
    let failed = TaskGitReply::Failed {
        seq,
        reason: line.to_owned(),
    };
    a.update(AppEvent::TaskGit(failed));
    assert_eq!(a.notice(), Some(line));
    a.update_settled(key('d'));
    assert!(
        a.notice()
            .is_some_and(|n| !n.contains("cleanup is running"))
    );
}

#[test]
fn nothing_is_edited_while_a_cleanup_runs() {
    let (mut a, _) = asking();
    a.update_settled(key('y'));
    let effects = a.update_settled(key('r'));
    assert!(effects.is_empty() && prompt(&a).is_none());
    assert!(a.notice().is_some_and(|n| n.contains("cleanup is running")));
}

#[test]
fn the_answer_after_the_board_closed_is_a_notice_and_no_save() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    close_board(&mut a);
    let effects = a.update(cleaned(
        seq,
        1,
        Clearance::Remove { unread: false },
        Some(Done::Removed),
    ));
    assert!(saves(&effects).is_empty());
    assert!(
        a.notice().is_some_and(|n| n.contains("#1")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn the_key_is_only_for_done_tasks_with_a_worktree() {
    let mut a = launchable();
    let effects = a.update_settled(key('c'));
    assert!(cleanups(&effects).is_empty() && prompt(&a).is_none());
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("only for done tasks"))
    );
    let mut store = done_store();
    store.tasks[0].worktree = None;
    let mut a = launchable_with(store);
    let effects = a.update_settled(key('c'));
    assert!(cleanups(&effects).is_empty() && prompt(&a).is_none());
    assert!(a.notice().is_some_and(|n| n.contains("no worktree")));
}

#[test]
fn a_live_agent_of_the_task_is_passed_to_the_check() {
    let mut a = launchable_with(done_store());
    let link = crate::core::tasks::launch::Link::Chat(PaneId::FIRST);
    a.task_links.insert(task_key(1), vec![link]);
    let effects = a.update_settled(key('c'));
    assert!(cleanups(&effects)[0].2, "{effects:?}");
}

#[test]
fn several_done_at_once_are_asked_one_at_a_time() {
    let mut store = merge_store();
    let mut second = store.tasks[0].clone();
    second.id = TaskId(2);
    second.branch = Some("task/2-b".to_owned());
    second.worktree = Some("/srv/app-task-2-b".to_owned());
    store.tasks[1] = second;
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let found = vec![
        (TaskId(1), pr(4, PrState::Merged)),
        (TaskId(2), pr(5, PrState::Merged)),
    ];
    let reply = TaskGitReply::Merged { seq, found };
    let sent = the_save(&a.update(AppEvent::TaskGit(reply)));
    let asks = cleanups(&settled(&mut a, sent));
    assert_eq!(asks.len(), 1, "only the first: {asks:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #1?")));
    arm();
    let effects = a.update_settled(key('n'));
    assert_eq!(cleanups(&effects).len(), 1, "{effects:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #2?")));
}

#[test]
fn delete_task_with_worktree_asks_cleanup() {
    let mut a = launchable_with(done_store());
    let effects = a.update_settled(key('d'));
    assert!(saves(&effects).is_empty() && prompt(&a).is_none());
    let line = a.notice().unwrap();
    assert!(
        line.contains("still has a worktree") && line.contains("press c"),
        "{line}"
    );
    // After the cleanup the delete works.
    let looked = a.update_settled(key('c'));
    let (look, ..) = cleanups(&looked).remove(0);
    a.update(cleaned(look, 1, Clearance::Remove { unread: false }, None));
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let sent = the_save(&a.update(cleaned(
        seq,
        1,
        Clearance::Remove { unread: false },
        Some(Done::Removed),
    )));
    settled(&mut a, sent);
    let_go();
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    assert_eq!(sent.tasks.len(), 1);
}

#[test]
fn moving_a_done_task_to_done_again_offers_nothing() {
    let mut a = launchable_with(done_store());
    a.update_settled(key('m'));
    let effects = a.update_settled(key('4'));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("already in that state"))
    );
    assert_eq!(prompt(&a), None, "no confirmation opened");
    // Nothing is queued for later either.
    let effects = a.update_settled(key('x'));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a), None);
}

#[test]
fn y_does_not_remove_while_the_look_is_out() {
    let (mut a, seq) = asking_open();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_some_and(|n| n.contains("still checking")));
    assert!(prompt(&a).is_some(), "the question stays");
    a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, None));
    let_go();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects)[0].3, "{effects:?}");
}

#[test]
fn a_look_that_failed_closes_the_question() {
    let (mut a, seq) = asking_open();
    let failed = TaskGitReply::Failed {
        seq,
        reason: "tasks: git did not finish in 10 s".to_owned(),
    };
    a.update(AppEvent::TaskGit(failed));
    assert_eq!(prompt(&a), None);
    assert_eq!(a.notice(), Some("tasks: git did not finish in 10 s"));
}

#[test]
fn an_offer_takes_no_key_until_it_is_armed() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let sent = the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    let effects = settled(&mut a, sent);
    let asks = cleanups(&effects);
    facts_unread(&mut a, &effects);
    let (look, ..) = asks[0];
    a.update(cleaned(look, 1, Clearance::Remove { unread: false }, None));
    // A key meant for something else: the question stays, and it says why.
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #1?")));
    assert!(a.notice().is_some_and(|n| n.contains("just opened")));
    arm();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects)[0].3, "armed: y removes");
}

#[test]
fn a_removal_answer_after_reopening_still_clears_the_record() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    close_board(&mut a);
    let opened = press(&mut a, "B");
    let load = loads(&opened).remove(0);
    let LocalCmd::TasksLoad { seq: board, .. } = load else {
        panic!("not a load");
    };
    a.update(answer(
        board,
        PaneId::FIRST,
        TasksReply::Loaded(done_store()),
    ));
    let done = Some(Done::Removed);
    let effects = a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, done));
    let sent = the_save(&effects);
    assert_eq!(task_one(&sent).worktree, None);
    assert!(
        a.notice().is_some_and(|n| n.contains("removed #1")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_late_removal_answer_for_a_task_that_records_another_worktree_clears_nothing() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    close_board(&mut a);
    let opened = press(&mut a, "B");
    let LocalCmd::TasksLoad { seq: board, .. } = loads(&opened).remove(0) else {
        panic!("not a load");
    };
    let mut other = done_store();
    other.tasks[0].worktree = Some("/w/app-task-1-new".to_owned());
    a.update(answer(board, PaneId::FIRST, TasksReply::Loaded(other)));
    let done = Some(Done::Removed);
    let effects = a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, done));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(
        a.notice().is_some_and(|n| n.contains("removed")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_late_refusal_of_a_removal_is_still_said() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    close_board(&mut a);
    a.update(cleaned(
        seq,
        1,
        Clearance::Refuse(vec![Reason::Locked]),
        None,
    ));
    assert_eq!(a.notice(), Some("tasks: not removed: locked"));
}

#[test]
fn a_look_answer_with_no_board_says_nothing() {
    let (mut a, seq) = asking_open();
    // The first Esc cancels the question, the next two close the board.
    a.update_settled(esc());
    close_board(&mut a);
    assert!(a.board().is_none());
    let before = a.notice().map(str::to_owned);
    a.update(cleaned(
        seq,
        1,
        Clearance::Refuse(vec![Reason::Locked]),
        None,
    ));
    assert_eq!(a.notice().map(str::to_owned), before);
}

#[test]
fn a_removal_that_ends_with_nothing_says_so_and_keeps_the_record() {
    let (mut a, _) = asking();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let effects = a.update(cleaned(seq, 1, Clearance::Remove { unread: false }, None));
    assert!(saves(&effects).is_empty());
    assert!(
        a.notice().is_some_and(|n| n.contains("ended without")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_refusal_stays_on_screen_until_the_next_key_opens_the_next_offer() {
    let mut store = merge_store();
    let mut second = store.tasks[0].clone();
    second.id = TaskId(2);
    second.branch = Some("task/2-b".to_owned());
    second.worktree = Some("/srv/app-task-2-b".to_owned());
    store.tasks[1] = second;
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let found = vec![
        (TaskId(1), pr(4, PrState::Merged)),
        (TaskId(2), pr(5, PrState::Merged)),
    ];
    let sent = the_save(&a.update(AppEvent::TaskGit(TaskGitReply::Merged { seq, found })));
    let effects = settled(&mut a, sent);
    let asks = cleanups(&effects);
    facts_unread(&mut a, &effects);
    a.update(cleaned(
        asks[0].0,
        1,
        Clearance::Remove { unread: false },
        None,
    ));
    arm();
    let effects = a.update_settled(key('y'));
    let (seq, ..) = cleanups(&effects).remove(0);
    let why = vec![Reason::Untracked];
    let effects = a.update(cleaned(seq, 1, Clearance::Refuse(why), None));
    assert!(
        cleanups(&effects).is_empty() && prompt(&a).is_none(),
        "{effects:?}"
    );
    assert_eq!(a.notice(), Some("tasks: not removed: untracked files"));
    let effects = a.update_settled(key('j'));
    assert_eq!(cleanups(&effects).len(), 1, "{effects:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #2?")));
}

// Two tasks done at once: the answer to the first question does not leave its
// `cleanup cancelled` beside the question of the second.
#[test]
fn a_cancelled_offer_does_not_leave_its_notice_on_the_next_question() {
    let mut store = merge_store();
    let mut second = store.tasks[0].clone();
    second.id = TaskId(2);
    second.branch = Some("task/2-b".to_owned());
    second.worktree = Some("/srv/app-task-2-b".to_owned());
    store.tasks[1] = second;
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let found = vec![
        (TaskId(1), pr(4, PrState::Merged)),
        (TaskId(2), pr(5, PrState::Merged)),
    ];
    let sent = the_save(&a.update(AppEvent::TaskGit(TaskGitReply::Merged { seq, found })));
    let effects = settled(&mut a, sent);
    let asks = cleanups(&effects);
    facts_unread(&mut a, &effects);
    a.update(cleaned(
        asks[0].0,
        1,
        Clearance::Remove { unread: false },
        None,
    ));
    arm();
    a.update_settled(key('n'));
    assert!(
        prompt(&a).is_some_and(|p| p.contains("#2?")),
        "{:?}",
        prompt(&a)
    );
    assert!(
        !a.notice().is_some_and(|n| n.contains("cancelled")),
        "{:?}",
        a.notice()
    );
}

// Dependencies (task-deps D2): the picker.

/// A board of `titles` where each `(task, blocker)` is an edge.
fn linked(titles: &[&str], edges: &[(u32, u32)]) -> Store {
    let mut store = store(titles);
    for (task, blocker) in edges {
        let at = store.tasks.iter().position(|t| t.id.0 == *task).unwrap();
        store.tasks[at].blocked_by.push(TaskId(*blocker));
    }
    store
}

fn open_with(store: Store) -> App {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    a.take_dirty();
    a
}

fn space() -> AppEvent {
    key(' ')
}

fn picker_open(titles: &[&str], edges: &[(u32, u32)]) -> App {
    let mut a = open_with(linked(titles, edges));
    a.update_settled(key('b'));
    a
}

fn kinded_key(code: KeyCode, kind: KeyEventKind) -> AppEvent {
    AppEvent::Key(KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind))
}

#[test]
fn b_opens_picker() {
    let mut a = open(&["a", "b"]);
    let effects = a.update_settled(key('b'));
    assert!(effects.is_empty(), "{effects:?}");
    let line = prompt(&a).unwrap();
    assert!(line.starts_with("#1 waits on: "), "{line}");
    assert!(
        line.contains("[#2 todo]"),
        "the cursor starts on another task: {line}"
    );
}

#[test]
fn b_refused_saving_readonly_none_selected() {
    let mut a = open(&[]);
    a.update_settled(key('b'));
    assert!(a.notice().is_some_and(|n| n.contains("no task selected")));
    assert_eq!(prompt(&a), None);

    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::ReadOnly(ReadOnly::Newer)));
    a.update_settled(key('b'));
    assert!(a.notice().is_some_and(|n| n.contains("read-only")));
    assert_eq!(prompt(&a), None);

    let mut a = open(&["a", "b"]);
    a.update_settled(key('d'));
    a.update_settled(key('y'));
    a.update_settled(key('b'));
    assert!(
        a.notice().is_some_and(|n| n.contains("saving")),
        "{:?}",
        a.notice()
    );
    assert_eq!(prompt(&a), None);
}

#[test]
fn picker_space_toggles() {
    let mut a = picker_open(&["a", "b", "c"], &[]);
    assert!(
        at(&mut a, 1_000, space()).is_empty(),
        "a toggle saves nothing"
    );
    let line = prompt(&a).unwrap();
    assert!(line.contains("[x #2 todo]"), "{line}");
    at(&mut a, 2_000, key('j'));
    at(&mut a, 3_000, space());
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("x #2 todo") && line.contains("[x #3 todo]"),
        "{line}"
    );
    at(&mut a, 5_000, space());
    let line = prompt(&a).unwrap();
    assert!(
        line.contains("[#3 todo]") && line.contains("x #2 todo"),
        "{line}"
    );
}

#[test]
fn picker_enter_saves_once() {
    let mut a = picker_open(&["a", "b", "c"], &[]);
    a.update_settled(space());
    a.update_settled(key('j'));
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    assert_eq!(sent.tasks[0].blocked_by, [TaskId(2), TaskId(3)]);
    assert_ne!(sent.tasks[0].updated, 10, "an edge change bumps updated");
    assert_eq!(sent.tasks[1].updated, 10);
    assert_eq!(prompt(&a), None);
    assert_eq!(a.notice(), Some("tasks: #1 now waits on #2, #3"));
    assert!(
        a.update_settled(enter())
            .iter()
            .all(|e| !matches!(e, Effect::LocalMemory(_)))
    );
    settle(&mut a, sent);
    assert_eq!(selected(&a), Some(TaskId(1)));
}

#[test]
fn picker_enter_removes_the_last_edge() {
    let mut a = picker_open(&["a", "b"], &[(1, 2)]);
    assert!(prompt(&a).is_some_and(|p| p.contains("[x #2 todo]")));
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    assert!(sent.tasks[0].blocked_by.is_empty());
    assert_eq!(a.notice(), Some("tasks: #1 now waits on no task"));
}

#[test]
fn picker_esc_ctrl_c_cancel() {
    for close in [
        esc(),
        AppEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
    ] {
        let mut a = picker_open(&["a", "b"], &[]);
        a.update_settled(space());
        let effects = a.update_settled(close);
        assert!(effects.is_empty(), "{effects:?}");
        assert_eq!(prompt(&a), None);
        assert_eq!(a.input(), InputMode::Tasks, "the board stays open");
        assert!(a.board().unwrap().tasks()[0].blocked_by.is_empty());
    }
}

#[test]
fn picker_held_space_enter_ignored() {
    let mut a = picker_open(&["a", "b"], &[]);
    at(&mut a, 1_000, space());
    at(&mut a, 1_030, space());
    assert!(
        prompt(&a).is_some_and(|p| p.contains("[x #2 todo]")),
        "the hold is one press"
    );
    at(
        &mut a,
        1_040,
        kinded_key(KeyCode::Char(' '), KeyEventKind::Repeat),
    );
    assert!(prompt(&a).is_some_and(|p| p.contains("[x #2 todo]")));
    let held = kinded_key(KeyCode::Enter, KeyEventKind::Repeat);
    assert!(at(&mut a, 2_000, held).is_empty());
    assert!(prompt(&a).is_some(), "a held Enter never saves");
    let sent = the_save(&at(&mut a, 3_000, enter()));
    assert_eq!(sent.tasks[0].blocked_by, [TaskId(2)]);
}

#[test]
fn picker_unbound_key_notice_not_held() {
    let mut a = picker_open(&["a", "b"], &[]);
    at(&mut a, 1_000, key('x'));
    assert_eq!(
        a.notice(),
        Some("tasks: Space toggles, Enter saves, Esc cancels")
    );
    assert!(prompt(&a).is_some());
    at(&mut a, 1_010, key('x'));
    assert_eq!(a.notice(), None, "the hold says it once");
}

#[test]
fn picker_no_other_task_notice() {
    let mut a = open(&["a"]);
    a.update_settled(key('b'));
    assert_eq!(a.notice(), Some("tasks: no other task to wait on"));
    assert_eq!(prompt(&a), None);
}

#[test]
fn picker_cap_32_notice() {
    let titles: Vec<String> = (1..=34).map(|n| format!("t{n}")).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    let edges: Vec<(u32, u32)> = (2..=33).map(|n| (1, n)).collect();
    let mut a = picker_open(&titles, &edges);
    for _ in 0..40 {
        a.update_settled(key('j'));
    }
    a.update_settled(space());
    assert_eq!(a.notice(), Some("tasks: a task waits on at most 32 tasks"));
    assert!(prompt(&a).is_some_and(|p| !p.contains("x #34")));
}

#[test]
fn picker_cycle_refused_notice() {
    let mut a = picker_open(&["a", "b"], &[(2, 1)]);
    a.update_settled(space());
    assert_eq!(
        a.notice(),
        Some("tasks: #2 already depends on #1 (through other tasks); that would be a cycle")
    );
    assert!(prompt(&a).is_some_and(|p| !p.contains("x #2")));
}

#[test]
fn picker_self_edge_notice() {
    let mut a = picker_open(&["a", "b"], &[]);
    a.update_settled(key('k'));
    assert!(prompt(&a).is_some_and(|p| p.contains("[#1 (this task)]")));
    a.update_settled(space());
    assert_eq!(a.notice(), Some("tasks: a task cannot wait on itself"));
    assert!(prompt(&a).is_some_and(|p| !p.contains("x #1")));
}

#[test]
fn picker_cycle_rechecked_on_changed_store() {
    let mut a = picker_open(&["a", "b"], &[]);
    a.update_settled(space());
    let mut disk = linked(&["a", "b"], &[(2, 1)]);
    disk.rev = 8;
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(disk)));
    let effects = a.update_settled(enter());
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: #2 already depends on #1 (through other tasks); that would be a cycle")
    );
    assert!(prompt(&a).is_some(), "the picker stays open");
}

#[test]
fn picker_lists_deleted_edge_for_removal() {
    let mut a = picker_open(&["a"], &[(1, 9)]);
    let line = prompt(&a).unwrap();
    assert!(line.contains("[x #9 (deleted)]"), "{line}");
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    assert!(sent.tasks[0].blocked_by.is_empty());
}

#[test]
fn picker_diamond_is_accepted() {
    let mut a = open_with(linked(&["a", "b", "c", "d"], &[(2, 1), (3, 1)]));
    for _ in 0..3 {
        a.update_settled(key('j'));
    }
    a.update_settled(key('b'));
    a.update_settled(key('j'));
    a.update_settled(space());
    a.update_settled(key('j'));
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    let task = sent.tasks.iter().find(|t| t.id == TaskId(4)).unwrap();
    assert_eq!(task.blocked_by, [TaskId(2), TaskId(3)]);
}

#[test]
fn picker_save_meeting_a_changed_file_says_so_and_applies_nothing() {
    let mut a = picker_open(&["a", "b", "c"], &[]);
    a.update_settled(space());
    the_save(&a.update_settled(enter()));
    let mut disk = linked(&["a", "b", "c"], &[(1, 3)]);
    disk.rev = 9;
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    assert!(a.notice().is_some_and(|n| n.contains("changed on disk")));
    let board = a.board().unwrap();
    assert_eq!(
        board.tasks()[0].blocked_by,
        [TaskId(3)],
        "the file as it is"
    );
}

// Dependencies (task-deps D2): the unblock notice.

/// Moves task 1 of `a` to done and answers the save.
fn finish_one(a: &mut App) -> Vec<Effect> {
    a.update_settled(key('m'));
    let sent = the_save(&a.update_settled(key('4')));
    let mut saved = sent;
    saved.rev += 1;
    let saved = TasksReply::Saved {
        store: saved,
        gitignore: None,
    };
    a.update(answer(own(a), PaneId::FIRST, saved))
}

#[test]
fn unblock_notice_one() {
    let mut a = open_with(linked(&["a", "b", "c"], &[(2, 1)]));
    let effects = finish_one(&mut a);
    assert_eq!(a.notice(), Some("tasks: #2 is unblocked"));
    assert_eq!(selected(&a), Some(TaskId(2)));
    assert!(
        effects
            .iter()
            .all(|e| matches!(e, Effect::LocalMemory(_) | Effect::TaskGit(_))),
        "nothing starts: {effects:?}"
    );
    let board = a.board().unwrap();
    assert!(
        board
            .tasks()
            .iter()
            .any(|t| t.id == TaskId(2) && t.state == TaskState::Todo)
    );
}

#[test]
fn unblock_notice_many() {
    let mut a = open_with(linked(&["a", "b", "c"], &[(2, 1), (3, 1)]));
    finish_one(&mut a);
    assert_eq!(a.notice(), Some("tasks: #2, #3 are unblocked"));
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn unblock_selects_first_in_column_order() {
    let mut store = linked(&["a", "b", "c"], &[(2, 1), (3, 1)]);
    store.tasks[2].updated = 20;
    let mut a = open_with(store);
    finish_one(&mut a);
    assert_eq!(a.notice(), Some("tasks: #2, #3 are unblocked"));
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn unblock_says_nothing_while_another_blocker_waits() {
    let mut a = open_with(linked(&["a", "b", "c"], &[(3, 1), (3, 2)]));
    finish_one(&mut a);
    assert!(
        a.notice().is_none_or(|n| !n.contains("unblocked")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn loaded_or_conflict_reload_says_nothing() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    let mut done = linked(&["a", "b"], &[(2, 1)]);
    done.tasks[0].state = TaskState::Done;
    done.rev = 8;
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(done.clone())));
    assert_eq!(a.notice(), None);
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(done)));
    assert!(a.notice().is_some_and(|n| n.contains("changed on disk")));
}

#[test]
fn removing_an_edge_does_not_announce_an_unblock() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    a.update_settled(key('j'));
    a.update_settled(key('b'));
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    settle(&mut a, sent);
    assert_eq!(a.notice(), Some("tasks: #2 now waits on no task"));
}

#[test]
fn unblock_joins_merge_summary_one_line() {
    let mut store = merge_store();
    store.tasks[1].blocked_by.push(TaskId(1));
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let sent = the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    assert_eq!(a.notice(), Some("tasks: moving #1 to done"));
    settle(&mut a, sent);
    assert_eq!(
        a.notice(),
        Some("tasks: moving #1 to done \u{b7} #2 is unblocked")
    );
}

#[test]
fn unblock_alone_when_no_merge_summary() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    finish_one(&mut a);
    assert_eq!(a.notice(), Some("tasks: #2 is unblocked"));
}

#[test]
fn a_cycle_in_the_file_is_said_when_the_board_opens() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(linked(&["a", "b"], &[(1, 2), (2, 1)])),
    ));
    assert_eq!(
        a.notice(),
        Some("tasks: dependency cycle found; remove an edge with b")
    );
}

#[test]
fn no_cycle_no_notice_and_a_done_blocker_is_no_cycle() {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(linked(&["a", "b"], &[(2, 1)])),
    ));
    assert_eq!(a.notice(), None);
    let mut done = linked(&["a", "b"], &[(1, 2), (2, 1)]);
    done.tasks[1].state = TaskState::Done;
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(done)));
    assert_eq!(a.notice(), None);
}

#[test]
fn the_cycle_notice_follows_the_unreadable_records_one() {
    let text = r#"{"version":1,"rev":7,"next_id":4,"tasks":[
        {"id":1,"title":"a","note":"","state":"todo","created":1,"updated":1,"blocked_by":[2]},
        {"id":2,"title":"b","note":"","state":"todo","created":1,"updated":1,"blocked_by":[1]},
        {"id":"bad"}]}"#;
    let store = crate::core::tasks::store::decode(text.as_bytes()).unwrap();
    let mut a = launched(80, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    assert_eq!(
        a.notice(),
        Some(
            "tasks: 1 unreadable record(s) left as they are \u{b7} dependency cycle found; remove an edge with b"
        )
    );
}

// Dependencies (task-deps D2): review fixes.

#[test]
fn notices_and_prompts_hold_no_titles() {
    let secret = "secret-token AAAABBBBCCCCDDDD";
    let mut store = linked(&[secret, secret, secret], &[(2, 1)]);
    store.tasks[2].blocked_by = vec![TaskId(2)];
    let mut a = open_with(store.clone());
    let mut seen = Vec::new();
    let mut look = |a: &App| {
        seen.extend(a.notice().map(str::to_owned));
        seen.extend(prompt(a));
    };
    for (n, c) in "jbkjk".chars().enumerate() {
        at(&mut a, 1_000 + 500 * n as u64, key(c));
        look(&a);
    }
    at(&mut a, 9_000, space());
    look(&a);
    at(&mut a, 10_000, enter());
    look(&a);
    let mut b = open_with(store);
    b.update_settled(key('d'));
    look(&b);
    let mut c = open_with(linked(&[secret, secret], &[(2, 1)]));
    finish_one(&mut c);
    look(&c);
    assert!(seen.len() > 5, "{seen:?}");
    for line in &seen {
        assert!(!line.contains("secret") && !line.contains("AAAA"), "{line}");
    }
}

#[test]
fn picker_selection_clamps() {
    let mut a = picker_open(&["a", "b", "c"], &[]);
    // Rows: #1 (this task), #2, #3; the cursor starts on #2.
    at(&mut a, 1_000, key('k'));
    assert!(prompt(&a).is_some_and(|p| p.contains("[#1 (this task)]")));
    at(&mut a, 1_500, key('k'));
    assert!(
        prompt(&a).is_some_and(|p| p.contains("[#1 (this task)]")),
        "clamps at the top"
    );
    for n in 0..4 {
        at(&mut a, 2_000 + 500 * n, key('j'));
    }
    assert!(
        prompt(&a).is_some_and(|p| p.contains("[#3 todo]")),
        "clamps at the end"
    );
}

#[test]
fn a_blocked_task_moves_by_hand_with_no_question() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    a.update_settled(key('j'));
    assert_eq!(selected(&a), Some(TaskId(2)));
    let mut ms = 1_000;
    for digit in ['1', '4', '2'] {
        at(&mut a, ms, key('m'));
        let sent = the_save(&at(&mut a, ms + 300, key(digit)));
        let task = sent.tasks.iter().find(|t| t.id == TaskId(2)).unwrap();
        assert_ne!(task.updated, 10);
        assert_eq!(prompt(&a), None, "no confirmation for a blocker");
        settle(&mut a, sent);
        ms += 5_000;
    }
}

#[test]
fn nothing_starts_after_an_unblock() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    let panes = a.panes.len();
    let effects = finish_one(&mut a);
    assert_eq!(a.notice(), Some("tasks: #2 is unblocked"));
    assert_eq!(a.panes.len(), panes);
    assert!(prompt(&a).is_none_or(|p| !p.contains("agent for")));
    for effect in &effects {
        assert!(
            !matches!(
                effect,
                Effect::ChatSend { .. } | Effect::WritePty(..) | Effect::ProbeFolder { .. }
            ),
            "{effect:?}"
        );
    }
    let board = a.board().unwrap();
    assert!(
        board
            .tasks()
            .iter()
            .any(|t| t.id == TaskId(2) && t.state == TaskState::Todo)
    );
}

#[test]
fn a_cycle_is_repairable_from_the_picker() {
    let mut a = open_with(linked(&["a", "b"], &[(1, 2), (2, 1)]));
    assert!(a.notice().is_some_and(|n| n.contains("dependency cycle")));
    a.update_settled(key('b'));
    assert!(prompt(&a).is_some_and(|p| p.contains("[x #2 todo]")));
    a.update_settled(space());
    let sent = the_save(&a.update_settled(enter()));
    settle(&mut a, sent);
    let board = a.board().unwrap();
    let graph = board.graph().unwrap();
    use crate::core::tasks::deps::Wait;
    assert_eq!(graph.wait_of(TaskId(1)), Wait::Free);
    assert!(
        matches!(graph.wait_of(TaskId(2)), Wait::Waiting(_)),
        "#2 still waits on #1"
    );
}

#[test]
fn saving_while_another_save_runs_says_so_and_keeps_the_picker() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    at(&mut a, 1_000, key('j'));
    at(&mut a, 1_500, key('b'));
    assert!(prompt(&a).is_some());
    at(&mut a, 2_000, space());
    // A merge check that found a move sends its own save.
    the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    let effects = at(&mut a, 3_000, enter());
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert_eq!(a.notice(), Some("tasks: saving; try again in a moment"));
    assert!(prompt(&a).is_some(), "the picker keeps the choice");
}

#[test]
fn gitignore_merge_and_unblock_lines_are_all_kept() {
    let mut store = merge_store();
    store.tasks[1].blocked_by.push(TaskId(1));
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let mut sent = the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    sent.rev += 1;
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Saved {
            store: sent,
            gitignore: Some(GitignoreOutcome::Excluded),
        },
    ));
    let line = a.notice().unwrap_or_default();
    assert!(line.contains("moving #1 to done"), "{line}");
    assert!(line.contains("#2 is unblocked"), "{line}");
    assert!(line.contains("info/exclude"), "{line}");
}

#[test]
fn the_merge_line_survives_a_gitignore_line_alone() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    let mut sent = the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    sent.rev += 1;
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Saved {
            store: sent,
            gitignore: Some(GitignoreOutcome::Excluded),
        },
    ));
    let line = a.notice().unwrap_or_default();
    assert!(
        line.contains("moving #1 to done") && line.contains("info/exclude"),
        "{line}"
    );
}

// Dependencies (task-deps D2): the soft block on `a`.

const EARLY_KEYS: &str = "launch anyway? y launches, other keys cancel";

/// A board where #1 (with a worktree) waits on #2, `claude` on the PATH.
fn blocked_launch(edges: &[(u32, u32)]) -> App {
    let mut store = linked(&["a", "b"], edges);
    store.tasks[0].worktree = Some(TREE.to_owned());
    launchable_with(store)
}

#[test]
fn blocked_a_opens_early() {
    let mut a = blocked_launch(&[(1, 2)]);
    let effects = choose_chat(&mut a);
    assert!(probe_effects(&effects).is_empty(), "{effects:?}");
    assert_eq!(a.tab_count(), 1);
    assert_eq!(prompt(&a), Some(format!("#1 waits on #2; {EARLY_KEYS}")));
}

#[test]
fn early_names_a_deleted_blocker() {
    let mut a = blocked_launch(&[(1, 2), (1, 9)]);
    choose_chat(&mut a);
    assert_eq!(
        prompt(&a),
        Some(format!("#1 waits on #2, #9 (deleted); {EARLY_KEYS}"))
    );
}

#[test]
fn early_y_launches() {
    let mut a = blocked_launch(&[(1, 2)]);
    choose_chat(&mut a);
    let effects = at(&mut a, 3_000, key('y'));
    assert_eq!(probe_effects(&effects).len(), 1, "{effects:?}");
    assert_eq!(prompt(&a), None);
}

#[test]
fn early_other_key_cancels() {
    let mut a = blocked_launch(&[(1, 2)]);
    choose_chat(&mut a);
    let effects = at(&mut a, 3_000, key('x'));
    assert!(probe_effects(&effects).is_empty());
    assert_eq!(
        a.notice(),
        Some("tasks: launch cancelled; nothing was started")
    );
    assert_eq!(prompt(&a), None);
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn early_held_y_noop() {
    let mut a = blocked_launch(&[(1, 2)]);
    choose_chat(&mut a);
    let held = kinded_key(KeyCode::Char('y'), KeyEventKind::Repeat);
    let effects = at(&mut a, 3_000, held);
    assert!(probe_effects(&effects).is_empty());
    assert!(
        prompt(&a).is_some_and(|p| p.ends_with(EARLY_KEYS)),
        "the question waits"
    );
}

#[test]
fn early_cycle_text() {
    let mut a = blocked_launch(&[(1, 2), (2, 1)]);
    choose_chat(&mut a);
    assert_eq!(
        prompt(&a),
        Some(format!("#1 is in a dependency cycle; {EARLY_KEYS}"))
    );
}

#[test]
fn early_then_shared_and_start_paths() {
    // #2 has no worktree: after y comes the worktree confirmation.
    let mut a = blocked_launch(&[(2, 1), (1, 2)]);
    at(&mut a, 500, key('j'));
    choose_chat_at(&mut a, 1_000);
    assert!(prompt(&a).is_some_and(|p| p.starts_with("#2 is in a dependency cycle")));
    at(&mut a, 3_000, key('y'));
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")),
        "{:?}",
        prompt(&a)
    );
}

#[test]
fn free_task_skips_early() {
    let mut a = blocked_launch(&[(2, 1)]);
    let effects = choose_chat(&mut a);
    assert_eq!(probe_effects(&effects).len(), 1, "{effects:?}");
    assert_eq!(prompt(&a), None);
}

#[test]
fn a_terminal_agent_that_is_not_installed_is_said_before_the_early_question() {
    let mut a = blocked_launch(&[(1, 2)]);
    at(&mut a, 1_000, key('a'));
    at(&mut a, 1_100, key('j'));
    at(&mut a, 1_500, key('j'));
    at(&mut a, 2_000, enter());
    assert!(prompt(&a).is_some_and(|p| p.starts_with("agent for #1")));
    assert!(
        a.notice().is_some_and(|n| n.contains("is not on PATH")),
        "{:?}",
        a.notice()
    );
}

// Dependencies (task-deps D2): deleting a blocker.

#[test]
fn delete_prompt_counts_waiting_dependents() {
    let mut a = open_with(linked(&["a", "b", "c"], &[(2, 1), (3, 1)]));
    a.update_settled(key('d'));
    let line = prompt(&a).unwrap();
    assert!(
        line.ends_with("\u{b7} 2 tasks wait on it and stay blocked"),
        "{line}"
    );
    let mut a = open_with(linked(&["a", "b", "c"], &[(2, 1)]));
    a.update_settled(key('d'));
    let line = prompt(&a).unwrap();
    assert!(
        line.ends_with("\u{b7} 1 task waits on it and stays blocked"),
        "{line}"
    );
    let mut a = open_with(linked(&["a", "b"], &[]));
    a.update_settled(key('d'));
    assert_eq!(
        prompt(&a),
        Some("delete #1? y deletes, any other key cancels".to_owned())
    );
}

#[test]
fn delete_prompt_counts_only_tasks_blocked_because_of_it() {
    let mut store = linked(&["a", "b", "c"], &[(2, 1), (3, 1)]);
    store.tasks[1].state = TaskState::Doing;
    let mut a = open_with(store);
    a.update_settled(key('d'));
    let line = prompt(&a).unwrap();
    assert!(line.contains("1 task waits on it"), "{line}");
}

#[test]
fn delete_keeps_edges_dependents_stay_blocked() {
    let mut a = open_with(linked(&["a", "b"], &[(2, 1)]));
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    assert_eq!(sent.tasks.len(), 1);
    assert_eq!(sent.tasks[0].blocked_by, [TaskId(1)], "the edge stays");
    assert_eq!(
        a.notice(),
        Some("tasks: #2 stays blocked on #1 (deleted); b removes the edge")
    );
    settle(&mut a, sent);
    let board = a.board().unwrap();
    let wait = board.graph().unwrap().wait_of(TaskId(2));
    assert_eq!(
        crate::core::tasks::deps::names(match &wait {
            crate::core::tasks::deps::Wait::Waiting(list) => list,
            other => panic!("{other:?}"),
        }),
        ["#1 (deleted)"]
    );
}

#[test]
fn deleting_a_done_blocker_removes_its_edges() {
    let mut store = linked(&["a", "b"], &[(2, 1)]);
    store.tasks[0].state = TaskState::Done;
    let mut a = open_with(store);
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    assert!(sent.tasks[0].blocked_by.is_empty());
    assert_ne!(sent.tasks[0].updated, 10);
    assert_eq!(
        a.notice(),
        Some("tasks: #1 removed from the waiting list of #2")
    );
}

// Dependencies (task-deps D2b): review fixes.

#[test]
fn a_terminal_agent_is_asked_about_early_then_launches() {
    let mut store = linked(&["a", "b"], &[(1, 2)]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    let mut a = found(launchable_with(store), &["claude", "codex"]);
    let effects = choose_row(&mut a, 1, 1_000);
    assert!(spawns(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a), Some(format!("#1 waits on #2; {EARLY_KEYS}")));
    let yes = at(&mut a, 4_000, key('y'));
    let [(_, spec)] = spawns(&yes).try_into().unwrap();
    assert_eq!(spec.program, PathBuf::from("claude"));
}

#[test]
fn early_comes_before_the_second_agent_confirmation() {
    let mut store = linked(&["a", "b"], &[]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    let mut a = found(launchable_with(store), &["claude", "codex"]);
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    // The task goes back to todo by hand, and waits on #2.
    let mut again = launched_store();
    again.tasks[0].state = TaskState::Todo;
    again.tasks[0].blocked_by = vec![TaskId(2)];
    let seq = load_seq(&press(&mut a, "B"));
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(again)));
    let seq = own(&a);
    a.update(AppEvent::TaskGit(TaskGitReply::Agents {
        seq,
        found: vec!["claude".to_owned(), "codex".to_owned()],
    }));
    let first = choose_row(&mut a, 2, 9_000);
    assert!(spawns(&first).is_empty());
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("#1 waits on #2")),
        "{:?}",
        prompt(&a)
    );
    let second = at(&mut a, 12_000, key('y'));
    assert!(
        spawns(&second).is_empty(),
        "the second-agent question comes next"
    );
    assert!(prompt(&a).is_some_and(|p| p.contains("share") && p.contains("overwrite")));
    let third = at(&mut a, 15_000, key('y'));
    assert_eq!(spawns(&third).len(), 1);
}

#[test]
fn a_held_enter_then_a_held_y_launch_nothing() {
    let mut a = blocked_launch(&[(1, 2)]);
    at(&mut a, 1_000, key('a'));
    at(&mut a, 1_500, enter());
    assert!(prompt(&a).is_some_and(|p| p.starts_with("#1 waits on")));
    let held_enter = kinded_key(KeyCode::Enter, KeyEventKind::Repeat);
    let held_y = kinded_key(KeyCode::Char('y'), KeyEventKind::Repeat);
    assert!(at(&mut a, 1_530, held_enter).is_empty());
    let effects = at(&mut a, 1_560, held_y);
    assert!(probe_effects(&effects).is_empty() && spawns(&effects).is_empty());
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("#1 waits on")),
        "the question waits"
    );
}

#[test]
fn a_delete_confirmed_while_a_save_runs_says_so_and_waits() {
    let (mut a, effects) = open_merge();
    let (seq, _) = merges(&effects).remove(0);
    at(&mut a, 1_000, key('j'));
    at(&mut a, 1_300, key('d'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("delete #")));
    the_save(&a.update(merged_reply(seq, pr(4, PrState::Merged))));
    let sent = at(&mut a, 3_000, key('y'));
    assert!(saves(&sent).is_empty(), "{sent:?}");
    assert_eq!(a.notice(), Some("tasks: saving; try again in a moment"));
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("delete #")),
        "the question stays"
    );
}

// Task results (task-deps D3): facts read when a task is done, `v`, `u`, `e`.
use crate::core::tasks::{
    launch::{FactsOutcome, Probe as FactsProbe},
    result::{ResultFacts, TaskResult},
};

/// Two tasks with a branch, a base and a start; #1 is doing.
fn branched() -> Store {
    let mut store = store(&["a", "b"]);
    for (n, task) in store.tasks.iter_mut().enumerate() {
        task.branch = Some(format!("task/{}-x", n + 1));
        task.base = Some("main".to_owned());
        task.extra.insert("start".to_owned(), "abc".into());
    }
    store.tasks[0].state = TaskState::Doing;
    store
}

fn with_result(mut store: Store) -> Store {
    let result = TaskResult {
        pr: Some(88),
        files: vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()],
        files_total: 2,
        commits: vec!["subject".to_owned()],
        commits_total: 1,
        note: "use the v2 api".to_owned(),
        ..TaskResult::default()
    };
    result.write(&mut store.tasks[0]);
    store
}

fn facts_cmds(effects: &[Effect]) -> Vec<(u64, Vec<FactsProbe>)> {
    git_cmds(effects)
        .into_iter()
        .filter_map(|cmd| match cmd {
            TaskGitCmd::Facts { seq, probes, .. } => Some((seq, probes)),
            _ => None,
        })
        .collect()
}

/// The git thread could not read any of the branches the board asked about.
fn facts_unread(a: &mut App, effects: &[Effect]) {
    for (seq, probes) in facts_cmds(effects) {
        let found = probes.iter().map(|p| (p.id.0, None)).collect();
        a.update(facts_reply(seq, found));
    }
}

fn read_facts(files: &[&str]) -> ResultFacts {
    ResultFacts {
        files: files.iter().map(|f| (*f).to_owned()).collect(),
        files_total: files.len() as u64,
        commits: vec!["subject".to_owned()],
        commits_total: 1,
    }
}

fn facts_reply(seq: u64, found: Vec<(u32, Option<ResultFacts>)>) -> AppEvent {
    let outcome = |f: Option<ResultFacts>| f.map_or(FactsOutcome::Unread, FactsOutcome::Read);
    let found = found
        .into_iter()
        .map(|(id, f)| (TaskId(id), outcome(f)))
        .collect();
    AppEvent::TaskGit(TaskGitReply::Facts { seq, found })
}

fn done(store: &Store, ids: &[u32]) -> Store {
    let mut store = store.clone();
    for task in store.tasks.iter_mut().filter(|t| ids.contains(&t.id.0)) {
        task.state = TaskState::Done;
    }
    store
}

/// The board of `store`, and what opening it asked.
fn opened(store: Store) -> (App, Vec<Effect>) {
    let mut a = launched(80, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    (a, effects)
}

/// `v` then `u` on #1 of a board that just read: the facts request of #1.
fn reading(store: Store) -> (App, u64) {
    let (mut a, _) = opened(store);
    a.update_settled(key('v'));
    let effects = a.update_settled(key('u'));
    let (seq, _) = facts_cmds(&effects).remove(0);
    (a, seq)
}

#[test]
fn done_with_branch_reads_facts_once_batched() {
    let (mut a, opening) = opened(branched());
    assert!(
        facts_cmds(&opening).is_empty(),
        "no read at open: no polling"
    );
    let sent = settled(&mut a, done(&branched(), &[1, 2]));
    let asks = facts_cmds(&sent);
    assert_eq!(asks.len(), 1, "one batched command: {sent:?}");
    let probes = &asks[0].1;
    assert_eq!(probes.iter().map(|p| p.id.0).collect::<Vec<_>>(), [1, 2]);
    assert_eq!(probes[0].start.as_deref(), Some("abc"));
    // The same state again moves nothing, so reads nothing.
    let again = settled(&mut a, done(&branched(), &[1, 2]));
    assert!(facts_cmds(&again).is_empty(), "{again:?}");
}

#[test]
fn a_task_without_a_branch_is_not_read() {
    let mut plain = store(&["a"]);
    plain.tasks[0].state = TaskState::Doing;
    let (mut a, _) = opened(plain.clone());
    let sent = settled(&mut a, done(&plain, &[1]));
    assert!(facts_cmds(&sent).is_empty(), "{sent:?}");
}

#[test]
fn facts_reply_saves_keeping_note() {
    let mut store = with_result(branched());
    store.tasks[0].pr = Some(88);
    let (mut a, _) = opened(store.clone());
    let sent = settled(&mut a, done(&store, &[1]));
    let (seq, _) = facts_cmds(&sent).remove(0);
    let before = a.board().unwrap().tasks()[0].updated;
    let saved = the_save(&a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))])));
    let task = saved.tasks.iter().find(|t| t.id == TaskId(1)).unwrap();
    let result = TaskResult::read(task).unwrap();
    assert_eq!(result.files, ["z.rs"]);
    assert_eq!(
        (result.note.as_str(), result.pr),
        ("use the v2 api", Some(88))
    );
    assert_eq!(result.branch.as_deref(), Some("task/1-x"));
    assert_eq!(task.updated, before, "a read does not reorder the column");
}

#[test]
fn facts_during_a_save_wait_and_two_quick_dones_both_end_with_a_result() {
    let (mut a, _) = opened(branched());
    let sent = settled(&mut a, done(&branched(), &[1]));
    let (seq1, _) = facts_cmds(&sent).remove(0);
    // A save is out when the first read comes back: it is held, not lost.
    a.update_settled(key('m'));
    let moving = the_save(&a.update_settled(key('2')));
    let effects = a.update(facts_reply(seq1, vec![(1, Some(read_facts(&["one.rs"])))]));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_none_or(|n| !n.contains("save ran")));
    // The second task reaches done in the answer of that save.
    let mut store = done(&moving, &[2]);
    store.tasks[1].state = TaskState::Done;
    let effects = settled(&mut a, store);
    let (seq2, _) = facts_cmds(&effects).remove(0);
    let first = the_save(&effects);
    let has = |s: &Store, id: u32| {
        let task = s.tasks.iter().find(|t| t.id == TaskId(id)).unwrap();
        TaskResult::read(task).map(|r| r.files)
    };
    assert_eq!(has(&first, 1), Some(vec!["one.rs".to_owned()]));
    let held = a.update(facts_reply(seq2, vec![(2, Some(read_facts(&["two.rs"])))]));
    assert!(
        saves(&held).is_empty(),
        "the first result is still being saved"
    );
    let second = the_save(&settled(&mut a, first));
    assert_eq!(has(&second, 2), Some(vec!["two.rs".to_owned()]));
    assert_eq!(has(&second, 1), Some(vec!["one.rs".to_owned()]));
}

#[test]
fn a_slow_read_has_its_own_notice() {
    let (mut a, seq) = reading(branched());
    let late = TaskGitReply::Facts {
        seq,
        found: vec![(TaskId(1), FactsOutcome::Late)],
    };
    let effects = a.update(AppEvent::TaskGit(late));
    assert!(saves(&effects).is_empty());
    assert_eq!(a.notice(), Some("tasks: reading #1's branch took too long"));
}

#[test]
fn a_result_the_file_cannot_hold_is_left_alone() {
    let mut store = branched();
    store.tasks[0]
        .extra
        .insert("result".to_owned(), "garbage".into());
    let (mut a, seq) = reading(store);
    let effects = a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))]));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_some_and(|n| n.contains("cannot be read")));
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    typed(&mut a, "x");
    let effects = a.update_settled(enter());
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_some_and(|n| n.contains("cannot be read")));
}

#[test]
fn a_done_task_with_the_board_closed_reads_nothing() {
    let (mut a, _) = opened(branched());
    a.update_settled(key('m'));
    let sent = the_save(&a.update_settled(key('4')));
    close_board(&mut a);
    assert!(a.board().is_none());
    let effects = settled(&mut a, sent);
    assert!(facts_cmds(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_done_task_without_a_result_is_not_read_when_the_board_opens_or_over_time() {
    let mut store = branched();
    store.tasks[0].state = TaskState::Done;
    let (mut a, opening) = opened(store);
    assert!(facts_cmds(&opening).is_empty());
    for _ in 0..600 {
        let effects = a.update(AppEvent::AnimTick);
        assert!(facts_cmds(&effects).is_empty());
    }
    assert_eq!(a.notice(), None, "nothing is said about it either");
}

// Spec (task-results, no polling): a board that stays open for ten minutes
// with no key runs no git command and no read of any kind, on any timer.
#[test]
fn no_polling() {
    let mut store = branched();
    store.tasks[0].state = TaskState::Done;
    store.tasks[1].state = TaskState::Done;
    let (mut a, opening) = opened(store);
    // Opening may check merges once; it reads no facts.
    assert!(facts_cmds(&opening).is_empty(), "{opening:?}");
    // Ten minutes in half-second steps; every kind of tick the app has.
    for ms in (0..600_000).step_by(500) {
        for tick in [
            AppEvent::AnimTick,
            AppEvent::MemoryTick,
            AppEvent::ProbeTick,
        ] {
            let effects = at(&mut a, ms, tick);
            assert!(git_cmds(&effects).is_empty(), "at {ms} ms: {effects:?}");
            assert!(
                !effects.iter().any(|e| matches!(e, Effect::TaskGit(_))),
                "at {ms} ms: {effects:?}"
            );
        }
    }
    assert_eq!(a.notice(), None);
    // The read the user asks for is still there to be asked for.
    a.update_settled(key('v'));
    let effects = a.update_settled(key('u'));
    assert_eq!(facts_cmds(&effects).len(), 1, "{effects:?}");
}

/// Every effect of `effects` that is a write to the memory of the project (a
/// note) rather than to the task file.
fn note_writes(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|e| match e {
            Effect::LocalMemory(cmd) => {
                !matches!(cmd, LocalCmd::TasksSave { .. } | LocalCmd::TasksLoad { .. })
            }
            Effect::ChatNotes { .. } => true,
            _ => false,
        })
        .collect()
}

// Spec (task-results, not in engram): reading the facts, setting the note and
// every save of them write to the task file and to nothing else: no note of
// the project's memory is saved, and no effect but the save of the task file
// holds the text.
#[test]
fn result_text_is_not_in_engram() {
    let secret = "secret-token";
    let (mut a, opening) = opened(branched());
    let mut every = opening;
    // The facts: a subject and a file that hold the text.
    a.update_settled(key('v'));
    let effects = a.update_settled(key('u'));
    let (seq, _) = facts_cmds(&effects).remove(0);
    every.extend(effects);
    let facts = ResultFacts {
        files: vec![format!("src/{secret}.rs")],
        files_total: 1,
        commits: vec![format!("rotate {secret}")],
        commits_total: 1,
    };
    let saved = a.update(facts_reply(seq, vec![(1, Some(facts))]));
    let store = the_save(&saved);
    every.extend(saved);
    // The note, typed.
    a.update_settled(key('e'));
    typed(&mut a, secret);
    let effects = a.update_settled(enter());
    assert!(
        !saves(&effects).is_empty(),
        "the note is saved: {effects:?}"
    );
    every.extend(effects);
    every.extend(settled(&mut a, store));
    // The text did reach the task file, so the saves above are real...
    let in_task_file = every.iter().any(|e| match e {
        Effect::LocalMemory(LocalCmd::TasksSave { store, .. }) => {
            format!("{store:?}").contains(secret)
        }
        _ => false,
    });
    assert!(in_task_file, "the task file holds the result");
    // ...and nothing else holds it: no note, no other effect.
    assert!(note_writes(&every).is_empty(), "{:?}", note_writes(&every));
    for effect in &every {
        if !matches!(effect, Effect::LocalMemory(LocalCmd::TasksSave { .. })) {
            assert!(!format!("{effect:?}").contains(secret), "{effect:?}");
        }
    }
}

/// What of `path` comes before its test module.
fn production_of(path: &str) -> String {
    let text = std::fs::read_to_string(format!("{}/{path}", env!("CARGO_MANIFEST_DIR")))
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    let lines: Vec<&str> = text.lines().collect();
    // The first `#[cfg(test)]` that sits on a module (`mod tests {` or
    // `mod tests;`, public or not): from there on it is test code. A
    // `#[cfg(test)]` on an item is not a boundary.
    let boundary = lines.windows(2).position(|w| {
        let module = w[1].trim_start();
        let module = module
            .strip_prefix("pub(crate) ")
            .or_else(|| module.strip_prefix("pub "))
            .unwrap_or(module);
        w[0].trim() == "#[cfg(test)]" && module.starts_with("mod ")
    });
    match boundary {
        Some(at) => lines[..at].join("\n"),
        None => {
            // No test module: it must really have none, or the cut is lost.
            assert!(
                !text.contains("mod tests"),
                "{path}: cannot find where the test module starts"
            );
            text
        }
    }
}

// Spec (task-results, not in logs): result text is never logged. The program
// has no logging facility to capture (no log or tracing crate), so the seams
// of the results are guarded as they stand: no code that writes to a stream,
// no log call, and no logging crate to call.
#[test]
fn result_text_is_not_logged() {
    let manifest = std::fs::read_to_string(format!("{}/Cargo.toml", env!("CARGO_MANIFEST_DIR")));
    let manifest = manifest.expect("Cargo.toml");
    let loggers = ["log", "tracing", "env_logger", "slog", "fern", "syslog"];
    let mut section = String::new();
    for line in manifest.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.to_owned();
            // `[dependencies.log]` and `[target.x.dependencies.tracing]`.
            for logger in loggers {
                let table = format!("dependencies.{logger}]");
                assert!(
                    !section.contains(&table) || section.contains("dev-dependencies"),
                    "{logger} is a dependency: capture the log in the result tests"
                );
            }
        } else if section.ends_with("dependencies]") && !section.contains("dev-") {
            let name = line.split(['=', ' ']).next().unwrap_or_default();
            assert!(
                !loggers.contains(&name),
                "{name} is a dependency: capture the log in the result tests"
            );
        }
    }
    let banned = [
        "println!",
        "print!",
        "eprintln!",
        "eprint!",
        "dbg!",
        "log::",
        "tracing::",
        "stderr()",
        "stdout()",
    ];
    for path in [
        "src/core/tasks/result.rs",
        "src/app/tasks/result.rs",
        "src/runtime/task_git.rs",
    ] {
        let code = production_of(path);
        for word in banned {
            let found = code.lines().find(|l| {
                let code = l.trim_start();
                !code.starts_with("//") && l.contains(word)
            });
            assert!(found.is_none(), "{path} has {word}: {found:?}");
        }
    }
}

#[test]
fn a_task_being_cleaned_is_not_read() {
    let (mut a, _) = opened(done_store());
    a.update_settled(key('c'));
    let mut back = done_store();
    back.tasks[0].state = TaskState::Todo;
    settled(&mut a, back);
    let effects = settled(&mut a, done_store());
    assert!(facts_cmds(&effects).is_empty(), "{effects:?}");
    let notice = a.notice().unwrap_or_default();
    assert!(notice.contains("#1 is being cleaned up"), "{notice}");
}

#[test]
fn an_unreadable_branch_says_so_and_keeps_the_result() {
    let (mut a, seq) = reading(with_result(branched()));
    let effects = a.update(facts_reply(seq, vec![(1, None)]));
    assert!(saves(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: could not read the branch of #1; its result is unchanged")
    );
    assert!(prompt(&a).is_some_and(|p| p.contains("2 files")));
}

#[test]
fn a_stale_or_unknown_facts_reply_changes_nothing() {
    let (mut a, seq) = reading(branched());
    let effects = a.update(facts_reply(
        seq + 50,
        vec![(1, Some(read_facts(&["z.rs"])))],
    ));
    assert!(saves(&effects).is_empty() && a.notice().is_none_or(|n| !n.contains("read")));
    // The real one still lands afterwards.
    let sent = a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))]));
    assert_eq!(saves(&sent).len(), 1);
}

#[test]
fn a_failed_read_ends_the_wait() {
    let (mut a, seq) = reading(branched());
    let failed = TaskGitReply::Failed {
        seq,
        reason: "tasks: git is not installed or not on PATH".to_owned(),
    };
    a.update(AppEvent::TaskGit(failed));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("git is not installed"))
    );
    let_go();
    let effects = a.update_settled(key('u'));
    assert_eq!(
        facts_cmds(&effects).len(),
        1,
        "not still reading: {effects:?}"
    );
}

#[test]
fn v_shows_counts_only() {
    let (mut a, _) = opened(with_result(branched()));
    a.update_settled(key('v'));
    assert_eq!(
        prompt(&a).as_deref(),
        Some(
            "result #1: PR #88 · 2 files · 1 commit · note · u reads git again, e edits the note, Esc closes"
        )
    );
    let line = prompt(&a).unwrap();
    assert!(!line.contains("src/a.rs") && !line.contains("subject") && !line.contains("v2 api"));
    a.update_settled(key('x'));
    assert!(
        a.notice().is_some_and(|n| n.contains("u reads git again")),
        "{:?}",
        a.notice()
    );
    assert!(prompt(&a).is_some(), "an unbound key keeps the line");
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    assert_eq!(prompt(&a), None);
}

#[test]
fn v_with_no_result_says_so() {
    let (mut a, _) = opened(branched());
    a.update_settled(key('v'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("result #1: none yet")));
}

#[test]
fn u_reads_again_and_shows_it_is_reading() {
    let (mut a, seq) = reading(with_result(branched()));
    assert!(
        prompt(&a).is_some_and(|p| p.contains("reading")),
        "{:?}",
        prompt(&a)
    );
    let_go();
    let again = a.update_settled(key('u'));
    assert!(facts_cmds(&again).is_empty(), "one read at a time");
    assert!(a.notice().is_some_and(|n| n.contains("still reading #1")));
    let sent = a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))]));
    assert_eq!(saves(&sent).len(), 1);
    assert!(prompt(&a).is_some_and(|p| !p.contains("reading")));
}

#[test]
fn u_without_a_branch_says_so() {
    let mut plain = store(&["a"]);
    TaskResult::set_note(&mut plain.tasks[0], "keep");
    let (mut a, _) = opened(plain);
    a.update_settled(key('v'));
    let effects = a.update_settled(key('u'));
    assert!(facts_cmds(&effects).is_empty(), "{effects:?}");
    assert_eq!(
        a.notice(),
        Some("tasks: #1 has no branch; its result is unchanged")
    );
}

#[test]
fn e_edits_note_cap_500() {
    let (mut a, _) = opened(branched());
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("note for #1: ")));
    typed(&mut a, "use the v2 api");
    let saved = the_save(&a.update_settled(enter()));
    let task = &saved.tasks[0];
    assert_eq!(TaskResult::read(task).unwrap().note, "use the v2 api");
    settled(&mut a, saved);
    // The note of 600 characters is cut to 500 and says so.
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    typed(&mut a, &"n".repeat(510));
    let saved = the_save(&a.update_settled(enter()));
    assert_eq!(
        TaskResult::read(&saved.tasks[0])
            .unwrap()
            .note
            .chars()
            .count(),
        500
    );
    assert_eq!(a.notice(), Some("tasks: result note cut to 500 characters"));
}

#[test]
fn an_empty_note_clears_it() {
    let (mut a, _) = opened(with_result(branched()));
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    for _ in 0..14 {
        a.update_settled(AppEvent::Key(KeyEvent::new(
            KeyCode::Backspace,
            KeyModifiers::NONE,
        )));
    }
    let saved = the_save(&a.update_settled(enter()));
    let result = TaskResult::read(&saved.tasks[0]).unwrap();
    assert_eq!((result.note.as_str(), result.files_total), ("", 2));
}

#[test]
fn held_u_and_e_never_decide() {
    let (mut a, _) = opened(branched());
    a.update_settled(key('v'));
    let held = |c| kinded_key(KeyCode::Char(c), KeyEventKind::Repeat);
    assert!(facts_cmds(&a.update_settled(held('u'))).is_empty());
    a.update_settled(held('e'));
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("result #1")),
        "{:?}",
        prompt(&a)
    );
}

#[test]
fn v_on_an_empty_board_and_while_saving_still_shows() {
    let (mut a, _) = opened(Store::empty());
    a.update_settled(key('v'));
    assert_eq!(a.notice(), Some("tasks: no task selected; + creates one"));
    assert_eq!(prompt(&a), None);
}

#[test]
fn no_notice_holds_result_text() {
    let secret = "secret-token ghp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let mut store = branched();
    store.tasks[0].title = format!("fix {secret}");
    let mut facts = read_facts(&["secret-token.rs"]);
    facts.commits = vec![format!("subject {secret}")];
    let (mut a, _) = opened(store.clone());
    let mut seen = Vec::new();
    let mut look = |a: &App| seen.push(a.notice().unwrap_or_default().to_owned());
    let sent = settled(&mut a, done(&store, &[1]));
    look(&a);
    let (seq, _) = facts_cmds(&sent).remove(0);
    let saved = the_save(&a.update(facts_reply(seq, vec![(1, Some(facts))])));
    look(&a);
    settled(&mut a, saved);
    look(&a);
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    typed(&mut a, "secret-token");
    let saved = the_save(&a.update_settled(enter()));
    look(&a);
    settled(&mut a, saved);
    look(&a);
    a.update_settled(key('x'));
    look(&a);
    let line = prompt(&a).unwrap_or_default();
    seen.push(line);
    assert!(
        seen.iter()
            .all(|n| !n.contains("secret-token") && !n.contains("AAAA")),
        "{seen:?}"
    );
}

#[test]
fn cleanup_y_still_checking_while_reading() {
    let (mut a, seq) = reading(done_store());
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    let look = cleanups(&a.update_settled(key('c'))).remove(0).0;
    a.update(cleaned(look, 1, Clearance::Remove { unread: false }, None));
    let_go();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects).is_empty(), "{effects:?}");
    assert!(a.notice().is_some_and(|n| n.contains("still checking")));
    assert!(
        prompt(&a).is_some_and(|p| p.starts_with("clean #1?")),
        "the question stays"
    );
    assert!(seq > 0);
}

#[test]
fn cleanup_y_ok_after_facts_reply() {
    let (mut a, seq) = reading(done_store());
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    let look = cleanups(&a.update_settled(key('c'))).remove(0).0;
    a.update(cleaned(look, 1, Clearance::Remove { unread: false }, None));
    a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))]));
    let_go();
    let effects = a.update_settled(key('y'));
    assert!(cleanups(&effects)[0].3, "{effects:?}");
}

fn esc() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
}

/// Closes the board: the two Esc it takes, each a new press.
pub(super) fn close_board_if_open(a: &mut App) {
    if a.board().is_some() {
        close_board(a);
    }
}

pub(super) fn close_board(a: &mut App) {
    for _ in 0..2 {
        let_go();
        a.update_settled(esc());
    }
}

/// A save of the facts of #1 that is out: the board, and what it sent.
fn facts_out() -> (App, Store) {
    let (mut a, _) = opened(branched());
    let sent = settled(&mut a, done(&branched(), &[1]));
    let (seq, _) = facts_cmds(&sent).remove(0);
    let sent = a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))]));
    (a, the_save(&sent))
}

fn files_of(store: &Store, id: u32) -> Option<Vec<String>> {
    let task = store.tasks.iter().find(|t| t.id == TaskId(id))?;
    TaskResult::read(task).map(|r| r.files)
}

#[test]
fn facts_whose_save_met_a_changed_file_are_saved_again() {
    let (mut a, _sent) = facts_out();
    let disk = done(&branched(), &[1]);
    let again = a.update(answer(own(&a), PaneId::FIRST, TasksReply::Conflict(disk)));
    let second = the_save(&again);
    assert_eq!(files_of(&second, 1), Some(vec!["z.rs".to_owned()]));
}

#[test]
fn facts_whose_save_failed_wait_for_the_next_save_and_are_not_lost() {
    let (mut a, _sent) = facts_out();
    let failed = a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    assert!(saves(&failed).is_empty(), "{failed:?}");
    let next = settled(&mut a, done(&branched(), &[1]));
    assert_eq!(files_of(&the_save(&next), 1), Some(vec!["z.rs".to_owned()]));
}

#[test]
fn facts_whose_save_was_answered_saved_are_not_saved_twice() {
    let (mut a, sent) = facts_out();
    let next = settled(&mut a, sent);
    assert!(saves(&next).is_empty(), "{next:?}");
}

#[test]
fn closing_the_board_with_facts_unsaved_or_unread_names_the_tasks() {
    // A read still in flight.
    let (mut a, _seq) = reading(branched());
    // The first Esc leaves the view of the result.
    a.update_settled(esc());
    close_board(&mut a);
    assert!(a.board().is_none());
    assert_eq!(
        a.notice(),
        Some("tasks: #1 has no result yet; v then u reads it")
    );
    // Facts whose save failed, and a read of another task still out.
    let (mut a, _sent) = facts_out();
    a.update(answer(
        own(&a),
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    close_board(&mut a);
    assert!(a.board().is_none());
    assert_eq!(
        a.notice(),
        Some("tasks: #1 has no result yet; v then u reads it")
    );
    // Two tasks.
    let (mut a, _) = opened(branched());
    let sent = settled(&mut a, done(&branched(), &[1, 2]));
    assert_eq!(facts_cmds(&sent).len(), 1);
    close_board(&mut a);
    assert_eq!(
        a.notice(),
        Some("tasks: #1, #2 have no result yet; v then u reads it")
    );
    // Nothing unsaved: nothing said.
    let (mut a, _) = opened(branched());
    close_board(&mut a);
    assert_eq!(a.notice(), None);
}

#[test]
fn closing_the_board_while_the_save_with_the_facts_runs_says_nothing() {
    // The save is out and goes on without the board: the facts are not lost.
    let (mut a, _sent) = facts_out();
    close_board(&mut a);
    assert!(a.board().is_none());
    assert_eq!(a.notice(), None);
}

#[test]
fn a_save_that_fails_after_the_board_closed_names_the_tasks_it_did_not_save() {
    let said = |reply: TasksReply| {
        let (mut a, _sent) = facts_out();
        let closed = own(&a);
        close_board(&mut a);
        assert_eq!(a.notice(), None);
        // The answer of something else (another board's load) names nothing
        // and leaves the save's ids for its own answer.
        a.update(answer(
            99,
            PaneId::FIRST,
            TasksReply::Failed(Failure::Io("other".into())),
        ));
        let other = a.notice().unwrap_or_default().to_owned();
        assert!(!other.contains("no result"), "{other}");
        a.update(answer(closed, PaneId::FIRST, reply));
        a.notice().map(str::to_owned).unwrap_or_default()
    };
    let failed = said(TasksReply::Failed(Failure::Io("disk full".into())));
    assert!(failed.contains("disk full"), "{failed}");
    assert!(
        failed.ends_with("#1 has no result yet; v then u reads it"),
        "{failed}"
    );
    let conflict = said(TasksReply::Conflict(done(&branched(), &[1])));
    assert!(conflict.contains("the file changed on disk"), "{conflict}");
    assert!(
        conflict.ends_with("#1 has no result yet; v then u reads it"),
        "{conflict}"
    );
    // A save that went through says nothing of the kind.
    let (mut a, sent) = facts_out();
    let closed = own(&a);
    close_board(&mut a);
    a.update(answer(
        closed,
        PaneId::FIRST,
        TasksReply::Saved {
            store: sent,
            gitignore: None,
        },
    ));
    assert!(!a.notice().unwrap_or_default().contains("no result"));
}

#[test]
fn closing_again_before_the_save_answers_keeps_the_tasks_to_name() {
    let (mut a, _sent) = facts_out();
    let closed = own(&a);
    close_board(&mut a);
    // Reopened and closed again while the first save is still out.
    press(&mut a, "B");
    close_board(&mut a);
    a.update(answer(
        closed,
        PaneId::FIRST,
        TasksReply::Failed(Failure::Io("disk full".into())),
    ));
    let said = a.notice().unwrap_or_default().to_owned();
    assert!(
        said.ends_with("#1 has no result yet; v then u reads it"),
        "{said}"
    );
}

// Board 1 closes with #1 writing; board 2's own failed save names nothing of
// it, and only the answer of board 1's save names #1.
#[test]
fn a_failed_save_of_another_board_does_not_name_the_closed_boards_tasks() {
    let (mut a, _sent) = facts_out();
    let closed = own(&a);
    close_board(&mut a);
    let seq = load_seq(&press(&mut a, "B"));
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(branched())));
    assert_ne!(seq, closed);
    let failed = TasksReply::Failed(Failure::Io("other disk".into()));
    a.update(answer(seq, PaneId::FIRST, failed));
    let other = a.notice().unwrap_or_default().to_owned();
    assert!(other.contains("other disk"), "{other}");
    assert!(!other.contains("no result"), "{other}");
    let failed = TasksReply::Failed(Failure::Io("disk full".into()));
    a.update(answer(closed, PaneId::FIRST, failed));
    let said = a.notice().unwrap_or_default().to_owned();
    assert!(
        said.ends_with("#1 has no result yet; v then u reads it"),
        "{said}"
    );
}

#[test]
fn unknown_keys_that_do_not_fit_are_dropped_and_the_notice_has_the_id_only() {
    let mut store = branched();
    let raw = serde_json::json!({"big_secret_key": "x".repeat(70_000), "note": "keep me"});
    store.tasks[0].extra.insert("result".to_owned(), raw);
    let (mut a, _) = opened(store.clone());
    let sent = settled(&mut a, done(&store, &[1]));
    let (seq, _) = facts_cmds(&sent).remove(0);
    let saved = the_save(&a.update(facts_reply(seq, vec![(1, Some(read_facts(&["z.rs"])))])));
    let result = &saved.tasks[0].extra["result"];
    assert!(result.get("big_secret_key").is_none());
    assert_eq!(result["note"], "keep me");
    let notice = a.notice().unwrap();
    assert!(
        notice.contains("#1") && notice.contains("dropped"),
        "{notice}"
    );
    assert!(
        !notice.contains("big_secret_key") && !notice.contains("xxx"),
        "{notice}"
    );
}

#[test]
fn a_note_on_a_result_with_a_key_too_big_says_so_with_the_id_only() {
    let mut store = branched();
    let raw = serde_json::json!({"big_secret_key": "x".repeat(70_000)});
    store.tasks[0].extra.insert("result".to_owned(), raw);
    let (mut a, _) = opened(store);
    a.update_settled(key('v'));
    a.update_settled(key('e'));
    typed(&mut a, "n");
    let saved = the_save(&a.update_settled(enter()));
    assert!(
        saved.tasks[0].extra["result"]
            .get("big_secret_key")
            .is_none()
    );
    let notice = a.notice().unwrap();
    assert!(
        notice.contains("#1") && notice.contains("dropped"),
        "{notice}"
    );
    assert!(!notice.contains("big_secret_key"), "{notice}");
}

#[test]
fn a_read_that_found_nothing_shows_when_it_was_read() {
    let (mut a, _) = opened(branched());
    let sent = settled(&mut a, done(&branched(), &[1]));
    let (seq, _) = facts_cmds(&sent).remove(0);
    let saved = the_save(&a.update(facts_reply(seq, vec![(1, Some(ResultFacts::default()))])));
    settled(&mut a, saved);
    a.update_settled(key('v'));
    let line = prompt(&a).unwrap();
    assert!(line.contains("nothing changed (read "), "{line}");
    assert!(!line.contains("empty"), "{line}");
}

#[test]
fn what_a_read_says_is_joined_not_replaced() {
    let mut store = branched();
    store.tasks[1]
        .extra
        .insert("result".to_owned(), "garbage".into());
    let (mut a, _) = opened(store.clone());
    let sent = settled(&mut a, done(&store, &[1, 2]));
    let (seq, _) = facts_cmds(&sent).remove(0);
    let found = vec![
        (TaskId(1), FactsOutcome::Late),
        (TaskId(2), FactsOutcome::Read(read_facts(&["z.rs"]))),
    ];
    a.update(AppEvent::TaskGit(TaskGitReply::Facts { seq, found }));
    let notice = a.notice().unwrap();
    assert!(notice.contains("#1's branch took too long"), "{notice}");
    assert!(
        notice.contains("#2's result in the file cannot be read"),
        "{notice}"
    );
    assert!(notice.contains(" \u{b7} "), "{notice}");
}

/// Every word of `text` shows on `screen`: nothing was cut.
fn shows_whole(screen: &str, text: &str) {
    let words: std::collections::HashSet<&str> = screen.split_whitespace().collect();
    for word in text.split_whitespace() {
        assert!(words.contains(word), "`{word}` cut off:\n{screen}");
    }
}

#[test]
fn a_refused_folder_says_why_on_the_bar() {
    // The bar of a real session: an update mark and a long folder on it.
    let mut a = launched(80, 25)
        .with_update(Some("1.63.0".to_owned()))
        .with_env(
            Some("/bin/zsh"),
            None,
            "/home/someone/projects/a-long-folder".into(),
        );
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, refused()));
    let text = a.notice().unwrap().to_owned();
    assert_eq!(text, TOO_BROAD);
    let bar = |a: &App, cols| {
        let shown = super::orchestra_toggle::screen_at(a, cols, 25);
        shown.lines().last().unwrap().to_owned()
    };
    let wide = bar(&a, 80);
    assert!(
        wide.contains("~ is too broad for tasks; open the board"),
        "{wide}"
    );
    // What the bar has no room for is in the column, whole.
    let column = super::orchestra_toggle::screen_at(&a, 80, 25);
    shows_whole(&column, TOO_BROAD);
    let mut b = launched(40, 25);
    press(&mut b, "B");
    b.update(reply(PaneId::FIRST, refused()));
    let narrow = bar(&b, 40);
    assert!(narrow.contains("~ is too broad"), "{narrow}");
}

/// The board after a merge check found `branch` with commits the base lacks
/// and no pull request (the local refs said so), shown on `cols` columns.
/// `edit` changes the task and the answer before the check is answered.
fn unmerged_with(
    branch: &str,
    cols: u16,
    edit: impl FnOnce(&mut Task, &mut Found),
) -> (App, String) {
    let mut store = merge_store();
    store.tasks[0].branch = Some(branch.to_owned());
    let mut found = Found::Local {
        tip: "def".to_owned(),
        start: Some("abc".to_owned()),
        ancestor: false,
        here: Some("/srv/app".to_owned()),
    };
    edit(&mut store.tasks[0], &mut found);
    let mut a = launched(cols, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    a.update(merged_reply(seq, found));
    let shown = super::orchestra_toggle::screen_at(&a, cols, 25);
    (a, shown)
}

fn unmerged_screen(branch: &str, cols: u16) -> String {
    unmerged_with(branch, cols, |_, _| {}).1
}

#[test]
fn an_unmerged_task_without_a_pr_says_how_to_finish_it() {
    for cols in [80, 40] {
        let shown = unmerged_screen("task/1-a", cols);
        shows_whole(&shown, "git -C /srv/app merge task/1-a then R close then c");
        assert!(shown.contains("panes"), "{shown}");
    }
}

#[test]
fn the_finish_command_quotes_the_branch_and_wraps_on_a_narrow_board() {
    let shown = unmerged_screen("task/1-a;x", 80);
    shows_whole(&shown, "git -C /srv/app merge 'task/1-a;x'");
    let wrapped = "task/1-a-title-that-wraps-12";
    let shown = unmerged_screen(wrapped, 40);
    shows_whole(&shown, &format!("git -C /srv/app \\ merge {wrapped}"));
    // A branch that fits no row is not shown cut: there is no help at all.
    let long = "task/1-a-very-long-title-that-goes-on-and-on-1";
    let shown = unmerged_screen(long, 40);
    assert!(!shown.contains("git -C"), "{shown}");
}

#[test]
fn no_finish_help_when_a_merge_would_not_land_on_the_base() {
    // The base is a remote-tracking ref, or the checkout is on another branch.
    let none = |_: &mut Task, found: &mut Found| {
        if let Found::Local { here, .. } = found {
            *here = None;
        }
    };
    assert!(!unmerged_with("task/1-a", 80, none).1.contains("git -C"));
    // A stacked task would bring its parent's commits along.
    let stacked = |task: &mut Task, _: &mut Found| {
        task.extra.insert("stacked_on".to_owned(), 2.into());
    };
    assert!(!unmerged_with("task/1-a", 80, stacked).1.contains("git -C"));
}

#[test]
fn the_finish_help_goes_when_the_next_check_reads_nothing() {
    let (mut a, shown) = unmerged_with("task/1-a", 80, |_, _| {});
    assert!(shown.contains("git -C"), "{shown}");
    let effects = press(&mut a, "R");
    let (seq, _) = merges(&effects).remove(0);
    a.update(merged_reply(seq, Found::Unread));
    let shown = super::orchestra_toggle::screen_at(&a, 80, 25);
    assert!(!shown.contains("git -C"), "{shown}");
}

#[test]
fn a_merged_or_unchanged_branch_gets_no_finish_help() {
    let same = |_: &mut Task, found: &mut Found| {
        if let Found::Local { tip, .. } = found {
            *tip = "abc".to_owned();
        }
    };
    assert!(!unmerged_with("task/1-a", 80, same).1.contains("git -C"));
}

/// The board of a project at `path` (the home is `/home/user`) after a merge
/// check, drawn on `cols` x `rows`.
fn board_of_project(path: &str, branch: &str, cols: u16, rows: u16) -> String {
    let mut store = merge_store();
    store.tasks[0].branch = Some(branch.to_owned());
    let mut a = launched(cols, rows).with_env(
        Some("/bin/zsh"),
        Some("/home/user".into()),
        "/home/user".into(),
    );
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    let (seq, _) = merges(&effects).remove(0);
    let found = Found::Local {
        tip: "def".to_owned(),
        start: Some("abc".to_owned()),
        ancestor: false,
        here: Some(path.to_owned()),
    };
    a.update(merged_reply(seq, found));
    super::orchestra_toggle::screen_at(&a, cols, rows)
}

#[test]
fn the_finish_help_never_vanishes_on_a_real_screen() {
    let long = format!("task/1-{}", "b".repeat(43));
    let deep = format!("/home/user/Documents/{}", "p".repeat(60));
    for (cols, rows) in [(80, 24), (120, 30)] {
        for path in [deep.as_str(), "/srv/work/site", "/home/user/my site/it's"] {
            for branch in ["task/1-a", long.as_str()] {
                let shown = board_of_project(path, branch, cols, rows);
                let said = shown.split_whitespace().collect::<Vec<_>>().join(" ");
                assert!(
                    said.contains("git -C") || said.contains("git merge with this task's branch"),
                    "{cols} {path} {branch}\n{shown}"
                );
                assert!(said.contains("then R"), "{shown}");
            }
        }
    }
    // The home is a tilde, outside the quotes, so the shell expands it.
    let shown = board_of_project("/home/user/Documents/site", "task/1-a", 120, 30);
    assert!(shown.contains("~/Documents/site"), "{shown}");
    let shown = board_of_project("/home/user/my site", "task/1-a", 120, 30);
    assert!(shown.contains("~/'my site'"), "{shown}");
}

// The repo is asked for a first commit, off the UI thread, each time a
// worktree question would open (a launch that needs one, or `s`).

/// The `(seq, token)` of the commit checks among `effects`.
pub(super) fn commit_checks(effects: &[Effect]) -> Vec<(u64, u64)> {
    let checks = git_cmds(effects).into_iter();
    checks
        .filter_map(|c| match c {
            TaskGitCmd::Commits { seq, token, .. } => Some((seq, token)),
            _ => None,
        })
        .collect()
}

pub(super) fn commits(seq: u64, token: u64, unborn: bool) -> AppEvent {
    AppEvent::TaskGit(TaskGitReply::Commits { seq, token, unborn })
}

const CHECKING: &str = "tasks: checking the repo for a first commit";
const NO_COMMITS: &str = "tasks: the repo has no commits yet; make a first commit";

/// The board of `launchable`, with the chat row of #2's picker chosen: the
/// worktree question waits for the check. Returns its `(seq, token)`.
fn asked_to_launch_two() -> (App, (u64, u64)) {
    let mut a = launchable();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    let effects = a.update(enter());
    let check = commit_checks(&effects);
    assert_eq!(check.len(), 1, "{effects:?}");
    (a, check[0])
}

#[test]
fn a_launch_that_needs_a_worktree_checks_for_commits_before_asking() {
    let (mut a, (seq, token)) = asked_to_launch_two();
    assert_eq!(prompt(&a), None, "no worktree question yet");
    assert_eq!(a.notice(), Some(CHECKING), "Enter is never ignored");
    assert_eq!(seq, own(&a));
    a.update(commits(seq, token, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
    assert_eq!(a.notice(), None, "the checking line is gone");
}

#[test]
fn a_repo_with_no_commits_asks_for_one_and_no_worktree_question_opens() {
    let (mut a, (seq, token)) = asked_to_launch_two();
    let effects = a.update(commits(seq, token, true));
    assert!(effects.is_empty(), "{effects:?}");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("the repo has no commits yet")));
    NOW_MS.with(|n| n.set(n.get() + 2_000));
    a.update(esc());
    assert_eq!(
        (prompt(&a), a.notice()),
        (None, Some("tasks: nothing was made"))
    );
    // A first commit later: the next launch checks again, nothing is stale.
    a.update_settled(key('a'));
    let again = commit_checks(&a.update(enter()));
    assert_eq!(again.len(), 1);
    a.update(commits(again[0].0, again[0].1, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
}

#[test]
fn an_old_answer_never_decides_a_newer_check() {
    let (mut a, (seq, old)) = asked_to_launch_two();
    // The user presses Esc-less keys: a second launch asks again.
    a.update_settled(key('a'));
    let (_, new) = commit_checks(&a.update(enter()))[0];
    assert_ne!(old, new);
    a.update(commits(seq, old, true));
    assert_eq!(prompt(&a), None);
    assert_ne!(a.notice(), Some(NO_COMMITS), "the old answer is dropped");
    a.update(commits(seq, new, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
}

#[test]
fn an_answer_for_another_board_is_dropped() {
    let (mut a, (seq, token)) = asked_to_launch_two();
    a.update(commits(seq + 1, token, true));
    assert_eq!(a.notice(), Some(CHECKING));
    assert_eq!(prompt(&a), None);
}

#[test]
fn an_answer_that_finds_the_user_busy_does_not_open_a_question() {
    let (mut a, (seq, token)) = asked_to_launch_two();
    a.update_settled(key('+'));
    a.update(commits(seq, token, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    assert!(
        a.notice().is_some_and(|n| n.contains("try again")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn s_checks_for_commits_before_the_worktree_question() {
    let mut a = launchable();
    a.update_settled(key('j'));
    NOW_MS.with(|n| n.set(5_000));
    let effects = a.update(key('s'));
    let check = commit_checks(&effects);
    assert_eq!(check.len(), 1, "{effects:?}");
    assert_eq!((prompt(&a), a.notice()), (None, Some(CHECKING)));
    a.update(commits(check[0].0, check[0].1, true));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("the repo has no commits yet")));
    NOW_MS.with(|n| n.set(8_000));
    a.update(esc());
    assert_eq!(prompt(&a), None);
    NOW_MS.with(|n| n.set(9_000));
    let check = commit_checks(&a.update(key('s')));
    a.update(commits(check[0].0, check[0].1, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
}

#[test]
fn a_task_with_a_worktree_is_not_checked_and_says_nothing() {
    let mut a = launchable();
    a.update_settled(key('a'));
    let effects = a.update_settled(enter());
    assert!(commit_checks(&effects).is_empty());
    assert!(!loads(&effects).is_empty() || !probe_effects(&effects).is_empty());
    assert_eq!(a.notice(), None);
}

#[test]
fn a_late_detection_of_another_board_is_not_applied() {
    let mut a = launchable();
    let seq = own(&a);
    a.update(AppEvent::TaskGit(TaskGitReply::Agents {
        seq: seq + 1,
        found: vec!["gemini".to_owned()],
    }));
    assert!(a.board().unwrap().detected().iter().all(|n| n != "gemini"));
}

/// The chat of #2, which waits on #1 and has no worktree: `y` pressed at the
/// early question, and the check of its commits answered 20 ms later.
fn early_y_to_the_worktree_question() -> App {
    let mut a = blocked_launch(&[(2, 1)]);
    at(&mut a, 500, key('j'));
    choose_chat_at(&mut a, 1_000);
    assert!(prompt(&a).is_some_and(|p| p.contains(EARLY_KEYS)));
    NOW_MS.with(|n| n.set(3_000));
    let check = commit_checks(&a.update(key('y')));
    NOW_MS.with(|n| n.set(3_020));
    a.update(commits(check[0].0, check[0].1, false));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
    a
}

fn creates(effects: &[Effect]) -> usize {
    let cmds = git_cmds(effects).into_iter();
    cmds.filter(|c| matches!(c, TaskGitCmd::Add { .. })).count()
}

#[test]
fn a_held_early_y_never_answers_the_worktree_question() {
    for (first, every) in [(250, 33), (400, 33), (600, 33), (600, 150)] {
        let mut a = early_y_to_the_worktree_question();
        let mut ms = 3_000 + first;
        for _ in 0..60 {
            let effects = at(&mut a, ms, key('y'));
            assert_eq!(creates(&effects), 0, "{first} {every} at {ms}");
            ms += every;
        }
        assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2?")));
        assert_eq!(a.notice(), Some(crate::app::run::JUST_OPENED));
        // Let go: one deliberate press answers.
        assert_eq!(creates(&at(&mut a, ms + 1_000, key('y'))), 1);
    }
}

#[test]
fn a_deliberate_y_or_esc_answers_the_worktree_question_after_the_early_one() {
    let mut a = early_y_to_the_worktree_question();
    assert_eq!(creates(&at(&mut a, 3_819, key('y'))), 0, "too soon");
    let mut a = early_y_to_the_worktree_question();
    assert_eq!(creates(&at(&mut a, 3_820, key('y'))), 1);
    let mut a = early_y_to_the_worktree_question();
    at(&mut a, 3_100, esc());
    assert_eq!(prompt(&a), None);
}

#[test]
fn a_worktree_question_opened_directly_takes_its_key_at_once() {
    let (mut a, (seq, token)) = asked_to_launch_two();
    a.update(commits(seq, token, false));
    assert_eq!(creates(&a.update(key('y'))), 1);
}

/// A held `y` or Enter that launched a terminal agent goes on as its tab opens:
/// it could answer what the program asks first.
#[test]
fn a_held_key_that_launched_types_nothing_in_the_terminal_agent() {
    // (first repeat, between repeats, when the tab opens), in ms after the key.
    for (first, every, lands) in [
        (250, 33, 100),
        (400, 33, 100),
        (250, 33, 900),
        (600, 33, 900),
        (600, 150, 900),
    ] {
        for early in [true, false] {
            let edges: &[(u32, u32)] = if early { &[(1, 2)] } else { &[] };
            let mut a = blocked_launch(edges);
            choose_row(&mut a, 1, 1_000);
            let (from, last) = match early {
                true => (4_000, key('y')),
                false => (NOW_MS.with(|n| n.get()), enter()),
            };
            if early {
                at(&mut a, from, last.clone());
            }
            let pane = a.focused();
            let mut landed = false;
            let mut typed = Vec::new();
            for ms in (0..60).map(|n| first + n * every) {
                if ms > lands && !landed {
                    let line = PtyEvent::Output(b"trust this folder?".to_vec());
                    let effects = at(&mut a, from + lands, AppEvent::Pty(pane, line));
                    land(&mut a, &effects);
                    assert!(a.board().is_none(), "its tab has the keys");
                    landed = true;
                }
                typed.extend(at(&mut a, from + ms, last.clone()));
            }
            let wrote = |e: &Effect| matches!(e, Effect::WritePty(..));
            let label = format!("{first} {every} {lands} {early}");
            assert!(!typed.iter().any(wrote), "{label}: {typed:?}");
            // Let go: the same key is typed.
            let ms = from + first + 60 * every + 1_000;
            assert!(at(&mut a, ms, last).iter().any(wrote), "{label}");
        }
    }
}

/// A key pressed on the board, past the delay of the hold.
pub(super) fn press_key(a: &mut App, c: char) -> Vec<Effect> {
    a.update_settled(key(c))
}
