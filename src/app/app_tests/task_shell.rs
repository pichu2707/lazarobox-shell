//! A shell beside the first chat of a task, in its worktree: the focus stays
//! on the chat, the shell is no agent, and a worktree is not removed from
//! under it.

use super::loadout::task_store;
use super::tasks::{
    TREE, answer, at, choose_chat, cleanups, enter, found, own, probed, reply, settled, the_save,
};
use super::*;
use crate::core::{
    ai::{
        chat::folder::{Refusal, Verdict},
        memory::local::port::TasksReply,
    },
    tasks::{
        TaskId, TaskState,
        launch::{Link, TaskGitReply},
    },
};

/// The panes of the active tab, in layout order.
fn leaves(a: &App) -> Vec<PaneId> {
    a.tab().tree.leaves()
}

fn is_shell(a: &App, pane: PaneId) -> bool {
    matches!(
        a.panes.get(&pane).map(|p| &p.content),
        Some(PaneContent::Pty(_))
    )
}

fn spawns(effects: &[Effect]) -> Vec<(PaneId, PathBuf)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::SpawnPane(id, spec) => Some((*id, spec.cwd.clone())),
            _ => None,
        })
        .collect()
}

/// A board of `cols` columns with task #1 holding a worktree.
fn sized(cols: u16) -> App {
    let mut a = launched(cols, 25);
    press(&mut a, "B");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(task_store("a", None)),
    ));
    a.take_dirty();
    found(a, &["claude"])
}

#[test]
fn the_first_chat_of_a_task_gets_a_shell_beside_it_in_the_worktree() {
    let mut a = sized(120);
    let effects = choose_chat(&mut a);
    let chat = a.focused();
    let [first, second] = leaves(&a)[..] else {
        panic!("{:?}", leaves(&a))
    };
    let shell = if first == chat { second } else { first };
    assert!(is_shell(&a, shell) && !is_shell(&a, chat));
    assert_eq!(spawns(&effects), vec![(shell, PathBuf::from(TREE))]);
    // The focus stays on the chat, and the shell is no agent of the task.
    assert_eq!(a.tab().focus, chat);
    assert_eq!(a.task_links[&task_key(1)].len(), 1);
    assert!(matches!(a.task_links[&task_key(1)][0], Link::Chat(p) if p == chat));
    // The chat has a pane to run in now.
    assert_eq!(a.default_run_target_in(a.tab()), Some(shell));
}

#[test]
fn it_opens_from_100_columns_and_not_below() {
    let mut a = sized(100);
    choose_chat(&mut a);
    assert_eq!(leaves(&a).len(), 2, "{:?}", a.notice());
    // The chat would be left under 50 columns: the approval question of a
    // command would be cut. It opens alone, and the notice says so.
    for cols in [99, 60, 40, 15] {
        let mut a = sized(cols);
        let effects = choose_chat(&mut a);
        assert_eq!(leaves(&a).len(), 1, "{cols}");
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::ProbeFolder { .. }))
        );
        assert_eq!(
            a.notice(),
            Some("tasks: no room for a shell beside the chat; it opened alone"),
            "{cols}"
        );
    }
}

#[test]
fn closing_the_chat_and_launching_again_reuses_the_shell() {
    let mut a = sized(120);
    choose_chat(&mut a);
    let chat = a.focused();
    let saved = probed(&mut a, chat, Verdict::Concrete);
    let mut st = settled_store(&mut a, &saved);
    let shell = leaves(&a).into_iter().find(|p| is_shell(&a, *p)).unwrap();
    a.remove_pane(chat);
    press(&mut a, "B");
    st.rev += 10;
    let (seq, pane) = (own(&a), a.focused());
    a.update(answer(seq, pane, TasksReply::Loaded(st)));
    at(&mut a, 5_000, key('a'));
    at(&mut a, 5_400, enter());
    let shells = a.panes.keys().filter(|p| is_shell(&a, **p)).count();
    // The first pane of the app, and the one shell of the task.
    assert_eq!(shells, 2, "{:?}", a.notice());
    assert!(a.panes.contains_key(&shell));
    // The new chat sits beside that shell, where it can run commands.
    assert!(leaves(&a).contains(&shell) && leaves(&a).len() == 2);
    assert_eq!(a.default_run_target_in(a.tab()), Some(shell));
}

#[test]
fn a_terminal_agent_gets_no_shell() {
    let mut a = sized(120);
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    let effects = a.update_settled(enter());
    super::tasks::reread(&mut a, effects);
    assert_eq!(leaves(&a).len(), 1);
}

#[test]
fn a_second_agent_of_the_task_gets_no_second_shell() {
    let mut a = sized(120);
    choose_chat(&mut a);
    let chat = a.focused();
    let saved = probed(&mut a, chat, Verdict::Concrete);
    let mut store = the_save(&saved);
    settled(&mut a, store.clone());
    assert_eq!(leaves(&a).len(), 2);
    // The board again: a second chat for the same task.
    press(&mut a, "B");
    store.rev += 1;
    let (seq, pane) = (own(&a), a.focused());
    a.update(answer(seq, pane, TasksReply::Loaded(store)));
    at(&mut a, 5_000, key('a'));
    at(&mut a, 5_400, enter());
    // A second agent on a live task asks for a `y` first.
    at(&mut a, 5_800, key('y'));
    let shells = leaves(&a).into_iter().filter(|p| is_shell(&a, *p)).count();
    assert_eq!((leaves(&a).len(), shells), (3, 1), "{:?}", a.notice());
}

#[test]
fn a_refused_folder_takes_the_shell_with_the_chat() {
    let mut a = sized(120);
    choose_chat(&mut a);
    let chat = a.focused();
    a.update(AppEvent::FolderProbed {
        pane: chat,
        purpose: crate::core::ai::chat::folder::Purpose::Open,
        result: Err(Refusal::NotFound),
    });
    assert!(!a.panes.contains_key(&chat));
    assert_eq!(a.panes.len(), 1, "only the first pane of the app is left");
}

fn settled_store(a: &mut App, effects: &[Effect]) -> crate::core::tasks::store::Store {
    let store = the_save(effects);
    settled(a, store.clone());
    store
}

#[test]
fn a_worktree_with_only_its_shell_open_counts_as_live() {
    let mut a = sized(120);
    choose_chat(&mut a);
    let chat = a.focused();
    let saved = probed(&mut a, chat, Verdict::Concrete);
    let mut st = settled_store(&mut a, &saved);
    // The shell reports where it is, as a real one does.
    let shell = leaves(&a).into_iter().find(|p| is_shell(&a, *p)).unwrap();
    let osc = format!("\x1b]7;file://{TREE}\x07").into_bytes();
    a.update(AppEvent::Pty(
        shell,
        crate::core::pty::PtyEvent::Output(osc),
    ));
    a.remove_pane(chat);
    assert_eq!(leaves(&a), vec![shell], "the shell is left");
    // The task is done by now.
    st.rev += 10;
    st.tasks[1].state = TaskState::Done;
    st.tasks[0].state = TaskState::Done;
    st.tasks[0].branch = Some("task/1-x".to_owned());
    st.tasks[0].base = Some("main".to_owned());
    st.tasks[0].extra.insert("start".to_owned(), "abc".into());
    press(&mut a, "B");
    let (seq, pane) = (own(&a), a.focused());
    a.update(answer(seq, pane, TasksReply::Loaded(st)));
    let effects = a.update_settled(key('c'));
    let asks = cleanups(&effects);
    assert!(asks.first().is_some_and(|ask| ask.2), "{effects:?}");
}

/// Launches a chat for task #1 and lands it: the app, the chat, the shell
/// (told its folder, as a real one does) and the store as saved.
fn landed() -> (App, PaneId, PaneId, crate::core::tasks::store::Store) {
    let mut a = sized(120);
    choose_chat(&mut a);
    let chat = a.focused();
    let saved = probed(&mut a, chat, Verdict::Concrete);
    let st = settled_store(&mut a, &saved);
    let shell = leaves(&a).into_iter().find(|p| is_shell(&a, *p)).unwrap();
    let osc = format!("\x1b]7;file://{TREE}\x07").into_bytes();
    a.update(AppEvent::Pty(
        shell,
        crate::core::pty::PtyEvent::Output(osc),
    ));
    super::tasks::close_board(&mut a);
    a.show_pane(chat);
    (a, chat, shell, st)
}

/// The board again, and a chat launched on task #1.
fn relaunch(a: &mut App, mut st: crate::core::tasks::store::Store) {
    press(a, "B");
    st.rev += 10;
    let (seq, pane) = (own(a), a.focused());
    a.update(answer(seq, pane, TasksReply::Loaded(st)));
    at(a, 5_000, key('a'));
    at(a, 5_400, enter());
}

#[test]
fn an_ended_shell_is_not_the_tasks_shell() {
    let (mut a, chat, shell, st) = landed();
    a.end_pane(shell, None);
    a.remove_pane(chat);
    relaunch(&mut a, st);
    // A new tab with its own live shell: the ended one is only kept.
    let tab = leaves(&a);
    assert_eq!(tab.len(), 2, "{:?}", a.notice());
    assert!(!tab.contains(&shell));
    assert!(a.default_run_target_in(a.tab()).is_some_and(|p| p != shell));
}

#[test]
fn an_ended_agent_pane_in_the_worktree_is_not_taken_as_the_shell() {
    let mut a = sized(120);
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    let effects = a.update_settled(enter());
    super::tasks::reread(&mut a, effects);
    let agent = a.focused();
    let output = AppEvent::Pty(agent, crate::core::pty::PtyEvent::Output(b"$ ".to_vec()));
    let landed = a.update(output);
    settled(&mut a, the_save(&landed));
    let osc = format!("\x1b]7;file://{TREE}\x07").into_bytes();
    a.update(AppEvent::Pty(
        agent,
        crate::core::pty::PtyEvent::Output(osc),
    ));
    a.end_pane(agent, None);
    let mut st = the_save(&landed);
    st.rev += 10;
    relaunch(&mut a, st);
    let chat = a.focused();
    assert!(!is_shell(&a, chat), "a chat has the focus");
    let tab = leaves(&a);
    assert!(!tab.contains(&agent), "the chat did not open beside it");
    assert_eq!(tab.len(), 2, "{:?}", a.notice());
}

#[test]
fn a_kept_agent_pane_in_the_tab_does_not_stop_the_shell_being_reused() {
    let (mut a, chat, shell, mut st) = landed();
    // A terminal agent beside them, then ended and kept.
    press(&mut a, "B");
    st.rev += 10;
    let (seq, pane) = (own(&a), a.focused());
    a.update(answer(seq, pane, TasksReply::Loaded(st.clone())));
    a = found(a, &["claude"]);
    at(&mut a, 3_000, key('a'));
    at(&mut a, 3_500, key('j'));
    at(&mut a, 4_000, enter());
    at(&mut a, 4_500, key('y'));
    let agent = a.focused();
    assert!(
        !matches!(a.panes[&agent].content, PaneContent::Chat(_)),
        "{:?} {:?}",
        a.notice(),
        leaves(&a)
    );
    let output = AppEvent::Pty(agent, crate::core::pty::PtyEvent::Output(b"$ ".to_vec()));
    let effects = a.update(output);
    st = the_save(&effects);
    settled(&mut a, st.clone());
    a.end_pane(agent, None);
    a.remove_pane(chat);
    let before: Vec<PaneId> = leaves(&a);
    relaunch(&mut a, st);
    let after = leaves(&a);
    assert_eq!(after.len(), before.len() + 1, "{:?}", a.notice());
    assert!(after.contains(&shell) && after.contains(&agent));
    let shells = a.panes.keys().filter(|p| is_shell(&a, **p)).count();
    assert_eq!(
        shells, 3,
        "the first pane, the one shell and the kept agent"
    );
}

#[test]
fn a_shell_that_exits_still_closes() {
    let (mut a, _chat, shell, _) = landed();
    a.update(AppEvent::Pty(shell, crate::core::pty::PtyEvent::Exited));
    assert!(!a.panes.contains_key(&shell));
    assert_eq!(leaves(&a).len(), 1);
}

#[test]
fn the_task_text_notice_keeps_saying_there_is_no_shell() {
    let mut a = sized(80);
    a.history = true;
    choose_chat(&mut a);
    let chat = a.focused();
    probed(&mut a, chat, Verdict::Concrete);
    let token = a.context_asked.get(&chat).map_or(0, |asked| asked.1);
    let text = "<task-context id=\"1\">\nWork on task #1, described above.";
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane: chat,
        id: TaskId(1),
        token,
        made: Some((Some(text.to_owned()), Default::default())),
    }));
    let line = a.notice().unwrap_or_default().to_owned();
    // What to press comes first: a narrow bar cuts the end.
    assert_eq!(
        line,
        "tasks: #1: Enter opens its chat, then Enter starts it; no room for a shell"
    );
    a.update(AppEvent::Resize { cols: 80, rows: 24 });
    let rows = super::tiles::screen(&a, (80, 24));
    let bar = rows.last().cloned().unwrap_or_default();
    assert!(
        bar.contains("Enter opens its chat, then Enter starts it"),
        "{bar}"
    );
}

#[test]
fn a_shell_the_user_opened_in_the_worktree_is_not_adopted() {
    let (mut a, chat, shell, st) = landed();
    // Not the task's: forget that lazarobox opened it.
    a.task_shells.clear();
    a.remove_pane(chat);
    let tabs = a.tab_count();
    relaunch(&mut a, st);
    assert_eq!(a.tab_count(), tabs + 1, "the agent has a tab of its own");
    assert!(!leaves(&a).contains(&shell));
    assert_eq!(leaves(&a).len(), 2, "its own chat and its own shell");
}

#[test]
fn a_task_id_in_another_worktree_does_not_reuse_the_shell() {
    let (mut a, chat, shell, mut st) = landed();
    a.remove_pane(chat);
    // The same task number, as in another repository: another worktree.
    st.tasks[0].worktree = Some("/launch-task-1-b".to_owned());
    relaunch(&mut a, st);
    assert!(a.panes.contains_key(&shell));
    assert!(!leaves(&a).contains(&shell), "{:?}", a.notice());
    assert_eq!(leaves(&a).len(), 2, "its own chat and its own shell");
    let shells = a.panes.keys().filter(|p| is_shell(&a, **p)).count();
    assert_eq!(shells, 3, "the first pane, the old shell and the new one");
}

/// Launches a chat at `cols` and answers its context read with `made`.
fn context_answer(a: &mut App, made: Option<String>) {
    choose_chat(a);
    let chat = a.focused();
    probed(a, chat, Verdict::Concrete);
    context_answer_for(a, chat, made);
}

fn context_answer_for(a: &mut App, chat: PaneId, made: Option<String>) {
    let token = a.context_asked.get(&chat).map_or(0, |asked| asked.1);
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane: chat,
        id: TaskId(1),
        token,
        made: Some((made, Default::default())),
    }));
}

#[test]
fn a_replaced_notice_does_not_lose_the_missing_shell() {
    let mut a = sized(80);
    a.history = true;
    choose_chat(&mut a);
    let chat = a.focused();
    probed(&mut a, chat, Verdict::Concrete);
    a.notice = Some("tasks: something else happened".to_owned());
    context_answer_for(
        &mut a,
        chat,
        Some("<task-context id=\"1\">\nText.".to_owned()),
    );
    assert!(
        a.notice()
            .is_some_and(|n| n.ends_with("no room for a shell")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_stale_no_room_notice_of_another_task_adds_nothing() {
    let mut a = sized(120);
    a.history = true;
    choose_chat(&mut a);
    let chat = a.focused();
    probed(&mut a, chat, Verdict::Concrete);
    a.notice = Some("tasks: no room for a shell beside the chat; it opened alone".to_owned());
    context_answer_for(
        &mut a,
        chat,
        Some("<task-context id=\"1\">\nText.".to_owned()),
    );
    assert!(
        a.notice()
            .is_some_and(|n| !n.contains("no room for a shell")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn no_task_text_is_never_said_to_be_in_the_input_line() {
    let mut a = sized(120);
    a.history = true;
    context_answer(&mut a, None);
    let line = a.notice().unwrap_or_default().to_owned();
    assert!(!line.contains("is in the input line"), "{line}");
    assert!(line.contains("no task text"), "{line}");
}
