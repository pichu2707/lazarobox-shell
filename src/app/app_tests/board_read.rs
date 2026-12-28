//! `board_read` (chat-board-tools slice 1): the app reads the board of the
//! chat's folder through the `.lzr` thread, with or without the panel open,
//! and on a cloud engine sends it only after the user's `y`.

use super::tasks::{answer, store};
use super::tool_approval::{announce, chat, live, result};
use super::*;
use crate::core::{
    ai::{
        chat::{
            approval::ApprovalAsk,
            engine::{CallId, Decision, ToolStatus},
        },
        memory::local::port::{LocalCmd, TasksReply},
    },
    tasks::{
        TaskId,
        board_view::{BoardText, EMPTY},
        launch::{Link, TaskKey},
        store::ReadOnly,
    },
};

fn ask(cloud: bool) -> ApprovalAsk {
    ApprovalAsk::Board { cloud, read: None }
}

/// The turn's `board_read` call 1, and the number its load carries.
fn asked(a: &mut App, turn: u64, cloud: bool) -> u64 {
    let effects = announce(a, turn, 1, ask(cloud));
    let [
        Effect::LocalMemory(LocalCmd::TasksLoad {
            pane, root, seq, ..
        }),
    ] = &effects[..]
    else {
        panic!("a load of the board: {effects:?}");
    };
    assert_eq!((*pane, root), (id2(), &None));
    *seq
}

fn loaded(a: &mut App, seq: u64, reply: TasksReply) -> Vec<Effect> {
    let effects = a.update(answer(seq, id2(), reply));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    effects
}

fn sent(effects: &[Effect]) -> BoardText {
    match effects {
        [
            Effect::ToolBoard {
                pane,
                turn: _,
                call,
                board,
            },
        ] => {
            assert_eq!((*pane, *call), (id2(), CallId(1)));
            board.clone()
        }
        other => panic!("the board for the model: {other:?}"),
    }
}

#[test]
fn a_local_engine_gets_the_board_with_no_prompt_and_the_panel_closed() {
    let (mut a, turn) = live();
    let seq = asked(&mut a, turn, false);
    let mut tasks = store(&["Create the project"]);
    tasks.tasks[0].branch = Some("feat/site".into());
    a.task_links.insert(
        TaskKey {
            repo: REPO.into(),
            id: TaskId(1),
        },
        vec![Link::Chat(id2())],
    );
    let board = sent(&loaded(&mut a, seq, TasksReply::Loaded(tasks)));
    assert_eq!(board.tasks, 1);
    assert!(
        board
            .text
            .contains("#1 [todo, can start] Create the project"),
        "{}",
        board.text
    );
    assert!(board.text.contains("branch: feat/site"), "{}", board.text);
    assert!(
        board.text.contains("agents: lazarobox chat "),
        "{}",
        board.text
    );
    assert!(a.board().is_none());
    assert_eq!(chat(&a, id2()).approvals().pending(), None);
    // No block, and no line that announces one.
    assert_eq!(chat(&a, id2()).run_block(), None);
    let lines = super::chat_history::systems(chat(&a, id2()));
    assert!(!lines.iter().any(|l| l.contains("GitHub")), "{lines:?}");
}

#[test]
fn agents_of_another_repository_are_not_listed() {
    let (mut a, turn) = live();
    let seq = asked(&mut a, turn, false);
    a.task_links.insert(
        TaskKey {
            repo: "/elsewhere".into(),
            id: TaskId(1),
        },
        vec![Link::Chat(id2())],
    );
    let board = sent(&loaded(&mut a, seq, TasksReply::Loaded(store(&["a"]))));
    assert!(!board.text.contains("agents:"), "{}", board.text);
}

#[test]
fn a_cloud_engine_gets_the_board_only_after_y() {
    let (mut a, turn) = live();
    let seq = asked(&mut a, turn, true);
    let effects = loaded(&mut a, seq, TasksReply::Loaded(store(&["a", "b"])));
    assert!(effects.is_empty(), "nothing leaves unasked: {effects:?}");
    let shown = a.approval_prompt(id2()).expect("a prompt");
    assert!(shown.target.contains("task board"), "{}", shown.target);
    assert!(shown.command.contains("2 tasks"), "{}", shown.command);
    let_go();
    let board = sent(&a.update_settled(key('y')));
    assert!(
        board.text.contains("#2 [todo, can start] b"),
        "{}",
        board.text
    );
}

#[test]
fn a_refused_cloud_read_sends_nothing() {
    let (mut a, turn) = live();
    let seq = asked(&mut a, turn, true);
    loaded(&mut a, seq, TasksReply::Loaded(store(&["a"])));
    let_go();
    let effects = a.update_settled(key('n'));
    assert!(
        matches!(
            &effects[..],
            [Effect::ToolDecision {
                decision: Decision::Denied(_),
                ..
            }]
        ),
        "{effects:?}"
    );
}

#[test]
fn an_empty_or_unreadable_board_is_answered_at_once_with_a_next_step() {
    for reply in [
        TasksReply::Loaded(store(&[])),
        TasksReply::ReadOnly(ReadOnly::Unreadable),
        TasksReply::Refused("/home/u is too broad for tasks".into()),
        TasksReply::Failed(crate::core::ai::memory::local::port::Failure::Io(
            "boom".into(),
        )),
    ] {
        let (mut a, turn) = live();
        let seq = asked(&mut a, turn, true);
        let empty = matches!(&reply, TasksReply::Loaded(_));
        let board = sent(&loaded(&mut a, seq, reply));
        assert_eq!(board.tasks, 0);
        assert!(!board.text.contains("/home/u"), "no path: {}", board.text);
        match empty {
            true => assert_eq!(board.text, EMPTY),
            false => assert!(board.text.contains("Ctrl+Space B"), "{}", board.text),
        }
        assert_eq!(chat(&a, id2()).approvals().pending(), None);
    }
}

#[test]
fn a_call_that_is_over_opens_no_prompt() {
    let (mut a, turn) = live();
    let seq = asked(&mut a, turn, true);
    result(&mut a, turn, 1, ToolStatus::Error);
    assert!(loaded(&mut a, seq, TasksReply::Loaded(store(&["a"]))).is_empty());
    assert_eq!(chat(&a, id2()).approvals().pending(), None);
}
