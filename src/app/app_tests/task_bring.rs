//! `M` on the board: the finished work of a task is merged into its base
//! branch after a question.

use super::orchestra_toggle::screen_at;
use super::tasks::{
    answer, git_cmds, merge_store, merged_reply, merges, own, press_key, reply, the_save,
};
use super::*;
use crate::core::{
    ai::memory::local::port::TasksReply,
    tasks::{
        Task, TaskId, TaskState,
        bring::{Ask, Outcome, Plan},
        launch::{TaskGitCmd, TaskGitReply},
        merge::Found,
        store::Store,
    },
};

/// The board on `cols` columns after a check found #1's branch unmerged.
fn finished_board(cols: u16, edit: impl FnOnce(&mut Task)) -> App {
    let mut store = merge_store();
    edit(&mut store.tasks[0]);
    let mut a = launched(cols, 25);
    press(&mut a, "B");
    let effects = a.update(reply(PaneId::FIRST, TasksReply::Loaded(store)));
    if let Some((seq, _)) = merges(&effects).first() {
        let found = Found::Local {
            tip: "def".to_owned(),
            start: Some("abc".to_owned()),
            ancestor: false,
            here: Some("/srv/app".to_owned()),
        };
        a.update(merged_reply(*seq, found));
    }
    a
}

fn asked(effects: &[Effect]) -> Vec<(u64, Ask)> {
    git_cmds(effects)
        .into_iter()
        .filter_map(|cmd| match cmd {
            TaskGitCmd::Bring { seq, ask, .. } => Some((seq, ask)),
            _ => None,
        })
        .collect()
}

fn plan() -> Plan {
    Plan {
        branch: "task/1-a".to_owned(),
        target: "main".to_owned(),
        folder: "/srv/app".to_owned(),
        commits: 2,
        tip: "def".to_owned(),
        start: "abc".to_owned(),
    }
}

fn brought(a: &mut App, seq: u64, outcome: Outcome) -> Vec<Effect> {
    let id = TaskId(1);
    a.update(AppEvent::TaskGit(TaskGitReply::Brought {
        seq,
        id,
        outcome,
    }))
}

fn shown(a: &App) -> String {
    let screen = screen_at(a, 80, 25);
    screen.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The board with the question about #1 on it.
fn questioned() -> App {
    let mut a = finished_board(80, |_| {});
    let effects = press_key(&mut a, 'M');
    brought(&mut a, asked(&effects)[0].0, Outcome::Ready(plan()));
    a
}

#[test]
fn m_looks_first_and_merges_nothing() {
    let mut a = finished_board(80, |_| {});
    let effects = press_key(&mut a, 'M');
    let sent = asked(&effects);
    assert_eq!(sent.len(), 1, "{effects:?}");
    let want = Ask {
        id: TaskId(1),
        branch: "task/1-a".to_owned(),
        worktree: Some("/srv/app-task-1-a".to_owned()),
        base: Some("origin/main".to_owned()),
        start: Some("abc".to_owned()),
        expect: None,
    };
    assert_eq!(sent[0].1, want);
    assert!(shown(&a).contains("merge #1? checking"), "{}", shown(&a));
    // A `y` before the answer merges nothing.
    assert!(asked(&press_key(&mut a, 'y')).is_empty());
    assert_eq!(
        a.notice(),
        Some("tasks: still checking; press y again when the question shows")
    );
}

#[test]
fn the_question_names_the_task_the_branches_the_folder_and_the_commits() {
    let shown = shown(&questioned());
    for part in [
        "Merge #1 a",
        "from: task/1-a",
        "into: main",
        "folder: /srv/app",
        "brings: 2 commits",
        "y merges, n or Esc cancels",
    ] {
        assert!(shown.contains(part), "{part}: {shown}");
    }
}

#[test]
fn n_and_esc_cancel_and_other_keys_keep_the_question() {
    for cancel in [key('n'), esc()] {
        let mut a = questioned();
        assert!(asked(&press_key(&mut a, 'j')).is_empty());
        assert_eq!(a.notice(), Some("tasks: y merges, n or Esc cancels"));
        let effects = a.update_settled(cancel);
        assert!(asked(&effects).is_empty());
        assert_eq!(a.notice(), Some("tasks: merge cancelled; nothing changed"));
        assert!(a.board().is_some());
        assert!(asked(&press_key(&mut a, 'y')).is_empty());
    }
}

#[test]
fn y_merges_the_commit_that_was_shown() {
    let mut a = questioned();
    let sent = asked(&press_key(&mut a, 'y'));
    assert_eq!(sent[0].1.expect.as_deref(), Some("def"));
    assert!(shown(&a).contains("merging #1"), "{}", shown(&a));
    assert!(asked(&press_key(&mut a, 'n')).is_empty());
    assert_eq!(a.notice(), Some("tasks: merging; wait for it"));
}

#[test]
fn a_moved_branch_asks_again_and_a_quick_y_does_not_answer() {
    let mut a = questioned();
    let seq = asked(&press_key(&mut a, 'y'))[0].0;
    let later = Plan {
        tip: "fed".to_owned(),
        commits: 3,
        ..plan()
    };
    brought(&mut a, seq, Outcome::Moved(later));
    let screen = shown(&a);
    assert!(screen.contains("The branch moved"), "{screen}");
    assert!(screen.contains("brings: 3 commits"), "{screen}");
    assert!(asked(&a.update(key('y'))).is_empty());
}

#[test]
fn a_merge_moves_the_task_as_r_does_and_names_c() {
    let mut a = questioned();
    let seq = asked(&press_key(&mut a, 'y'))[0].0;
    let mut store: Store = the_save(&brought(&mut a, seq, Outcome::Merged(plan())));
    assert_eq!(store.tasks[0].state, TaskState::Done);
    assert_eq!(store.tasks[1].state, TaskState::Todo);
    store.rev += 1;
    let saved = TasksReply::Saved {
        store,
        gitignore: None,
    };
    a.update(answer(own(&a), PaneId::FIRST, saved));
    let notice = a.notice().unwrap().to_owned();
    assert!(notice.contains("merged task/1-a into main"), "{notice}");
    assert!(notice.contains("c cleans up"), "{notice}");
    assert!(!shown(&a).contains("git -C"), "{}", shown(&a));
}

#[test]
fn a_refusal_and_a_conflict_are_shown_whole_until_a_key() {
    let mut a = finished_board(80, |_| {});
    let seq = asked(&press_key(&mut a, 'M'))[0].0;
    let why = "/srv/app is on other, not main: run git switch main there, then press M";
    brought(&mut a, seq, Outcome::Refused(why.to_owned()));
    let screen = shown(&a);
    assert!(screen.contains("#1 was not merged"), "{screen}");
    assert!(screen.contains("git switch main"), "{screen}");
    assert!(asked(&press_key(&mut a, 'y')).is_empty());
    assert!(!shown(&a).contains("git switch main"));

    let mut a = questioned();
    let seq = asked(&press_key(&mut a, 'y'))[0].0;
    let files = vec!["src/auth.rs".to_owned(), "README.md".to_owned()];
    brought(&mut a, seq, Outcome::Conflict(plan(), files));
    let screen = shown(&a);
    for part in ["it conflicts", "src/auth.rs", "README.md", "git merge main"] {
        assert!(screen.contains(part), "{part}: {screen}");
    }
    assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Doing);
}

#[test]
fn m_says_why_a_task_cannot_be_merged() {
    type Edit = fn(&mut Task);
    let cases: [(Edit, &str); 4] = [
        (|t| t.state = TaskState::Done, "already done"),
        (|t| t.branch = None, "no branch"),
        (|t| t.pr = Some(4), "pull request #4"),
        (
            |t| {
                t.extra.insert("stacked_on".to_owned(), 2.into());
            },
            "built on",
        ),
    ];
    for (edit, why) in cases {
        let mut a = finished_board(80, edit);
        assert!(asked(&press_key(&mut a, 'M')).is_empty(), "{why}");
        let notice = a.notice().unwrap_or_default().to_owned();
        assert!(notice.contains(why), "{why}: {notice}");
    }
}

#[test]
fn an_answer_for_a_cancelled_look_asks_nothing() {
    let mut a = finished_board(80, |_| {});
    let seq = asked(&press_key(&mut a, 'M'))[0].0;
    press_key(&mut a, 'n');
    brought(&mut a, seq, Outcome::Ready(plan()));
    assert!(!shown(&a).contains("y merges"), "{}", shown(&a));
}

#[test]
fn a_failed_git_thread_ends_the_question() {
    let mut a = finished_board(80, |_| {});
    let seq = asked(&press_key(&mut a, 'M'))[0].0;
    let reason = "tasks: git did not finish in 10 s".to_owned();
    a.update(AppEvent::TaskGit(TaskGitReply::Failed { seq, reason }));
    assert_eq!(a.notice(), Some("tasks: git did not finish in 10 s"));
    assert!(!shown(&a).contains("merge #1?"), "{}", shown(&a));
}

#[test]
fn the_footer_and_the_help_offer_m_only_for_a_branch_that_can_merge() {
    let a = finished_board(80, |_| {});
    let screen = screen_at(&a, 80, 25);
    let footer = screen
        .lines()
        .rev()
        .find(|l| l.contains("Enter open"))
        .unwrap();
    for hint in ["M merge", "+ new", "Esc Esc close"] {
        assert!(footer.contains(hint), "{hint}: {footer}");
    }
    assert!(shown(&a).contains("Press M"), "{}", shown(&a));
    let none = finished_board(80, |t| t.pr = Some(4));
    assert!(!screen_at(&none, 80, 25).contains("M merge"));
}
