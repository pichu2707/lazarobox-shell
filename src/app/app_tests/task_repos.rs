//! Two repositories in one session: a task number is only unique within one,
//! so the agents of #1 of a repository are never those of #1 of another.

use super::tasks::{
    TREE, choose_chat, choose_row, cleanups, close_board, enter, first_output, found, own, probed,
    prompt, saves, store, the_save,
};
use super::*;
use crate::core::{
    ai::{
        chat::folder::Verdict,
        memory::local::port::{LocalCmd, LocalReply, TasksReply},
    },
    tasks::{
        TaskId, TaskState,
        store::Store,
        tiles::{Chip, Tile},
    },
};

const OTHER: &str = "/other";
const OTHER_TREE: &str = "/other-task-1-b";

fn loaded(a: &mut App, repo: &str, store: Store) {
    let seq = own(a);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo: Some(repo.into()),
        reply: TasksReply::Loaded(store),
    }));
}

fn saved(a: &mut App, seq: u64, repo: &str, mut store: Store) -> Vec<Effect> {
    store.rev += 1;
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo: Some(repo.into()),
        reply: TasksReply::Saved {
            store,
            gitignore: None,
        },
    }))
}

/// A store whose #1 has `tree` as its worktree.
fn with_tree(titles: &[&str], tree: &str) -> Store {
    let mut store = store(titles);
    store.tasks[0].worktree = Some(tree.to_owned());
    store
}

/// The board opened on `cwd`, of `repo`, with `store`.
fn board_on(a: &mut App, cwd: &str, repo: &str, store: Store) {
    if a.board().is_some() {
        close_board(a);
    }
    a.activate(0);
    a.update(AppEvent::Cwd(PaneId::FIRST, cwd.into()));
    press(a, "B");
    loaded(a, repo, store);
}

fn first_board() -> App {
    let mut a = launched(120, 30);
    board_on(&mut a, LAUNCH, REPO, with_tree(&["a", "b"], TREE));
    found(a, &["claude", "codex"])
}

/// `claude` runs on #1 of the first repository, marked `doing`; no board.
fn one_agent() -> (App, PaneId) {
    let mut a = first_board();
    choose_row(&mut a, 1, 1_000);
    let pane = a.focused();
    let sent = the_save(&first_output(&mut a, pane));
    let seq = own(&a);
    saved(&mut a, seq, REPO, sent);
    assert!(a.board().is_none() && a.pane(pane).is_some());
    (a, pane)
}

/// The same, with the board of the other repository open.
fn other_board(titles: &[&str]) -> (App, PaneId) {
    let (mut a, pane) = one_agent();
    board_on(&mut a, OTHER, OTHER, with_tree(titles, OTHER_TREE));
    let a = found(a, &["claude", "codex"]);
    (a, pane)
}

fn tile(a: &App, pane: PaneId) -> Tile {
    let mut tiles = a.board_tiles().into_iter();
    tiles.find(|t| t.key.pane() == pane).expect("a tile")
}

fn titles(a: &App) -> Vec<String> {
    let store = a.board().and_then(|b| b.store()).expect("a store");
    store.tasks.iter().map(|t| t.title.clone()).collect()
}

fn notice(a: &App) -> &str {
    a.notice().unwrap_or_default()
}

#[test]
fn a_launch_is_not_shared_with_the_agent_of_another_repository() {
    let (mut a, pane) = other_board(&["x"]);
    let (tabs, seen) = (
        a.tabs.len(),
        a.tabs.iter().position(|t| t.tree.leaves().contains(&pane)),
    );
    let effects = choose_row(&mut a, 1, 60_000);
    let spawned = effects.iter().find_map(|e| match e {
        Effect::SpawnPane(id, spec) => Some((*id, spec.cwd.clone())),
        _ => None,
    });
    let (new, cwd) = spawned.expect("no question about sharing the worktree");
    assert_eq!(cwd, PathBuf::from(OTHER_TREE));
    assert_eq!(a.tabs.len(), tabs + 1, "a tab of its own");
    assert!(!a.tabs[seen.unwrap()].tree.leaves().contains(&new));
}

#[test]
fn a_second_agent_of_the_same_task_is_still_asked_and_opens_beside_the_first() {
    let (mut a, pane) = one_agent();
    board_on(&mut a, LAUNCH, REPO, with_tree(&["a", "b"], TREE));
    let mut a = found(a, &["claude", "codex"]);
    assert!(choose_row(&mut a, 1, 60_000).is_empty(), "asked first");
    super::tasks::at(&mut a, 62_000, key('y'));
    assert!(a.tab().tree.leaves().contains(&pane));
    assert_eq!(a.tab().tree.leaves().len(), 2);
}

#[test]
fn enter_and_x_do_not_reach_the_agent_of_another_repository() {
    let (mut a, pane) = other_board(&["x"]);
    a.update_settled(key('x'));
    assert!(notice(&a).contains("no live agent"), "{}", notice(&a));
    a.update_settled(enter());
    assert_ne!(a.focused(), pane);
    assert!(a.board().is_some(), "nothing to jump to");
}

#[test]
fn the_agent_of_another_repository_does_not_hold_back_a_cleanup() {
    let (mut a, _) = one_agent();
    let mut done = with_tree(&["x"], OTHER_TREE);
    done.tasks[0].state = TaskState::Done;
    board_on(&mut a, OTHER, OTHER, done);
    let effects = a.update_settled(key('c'));
    assert!(!cleanups(&effects)[0].2, "{effects:?}");
}

#[test]
fn a_tile_names_a_task_only_on_the_board_of_its_repository() {
    let (mut a, pane) = other_board(&["x"]);
    let seen = tile(&a, pane);
    assert_eq!((seen.task, seen.chip), (None, Chip::Running));
    close_board(&mut a);
    board_on(&mut a, LAUNCH, REPO, with_tree(&["a", "b"], TREE));
    assert_eq!(tile(&a, pane).task, Some(TaskId(1)));
}

#[test]
fn a_chat_tile_names_a_task_only_on_the_board_of_its_repository() {
    let mut a = launched(120, 30);
    let mut held = with_tree(&["a", "b"], TREE);
    let caps = super::loadout::caps(serde_json::json!({"families": ["read"]}));
    held.tasks[0].loadout = Some(crate::core::ai::loadout::Saved::Ref(caps));
    board_on(&mut a, LAUNCH, REPO, held);
    let mut a = found(a, &["claude", "codex"]);
    choose_chat(&mut a);
    let chat = a.focused();
    let effects = probed(&mut a, chat, Verdict::Concrete);
    let seq = own(&a);
    saved(&mut a, seq, REPO, the_save(&effects));
    let chip = |a: &App| tile(a, chat).loadout;
    board_on(&mut a, LAUNCH, REPO, with_tree(&["a", "b"], TREE));
    assert_eq!(tile(&a, chat).task, Some(TaskId(1)));
    let own_chip = chip(&a);
    assert!(own_chip.is_some());
    close_board(&mut a);
    board_on(&mut a, OTHER, OTHER, with_tree(&["x"], OTHER_TREE));
    assert_eq!(tile(&a, chat).task, None);
    assert_eq!(chip(&a), own_chip, "what it was launched with stays told");
}

#[test]
fn the_keys_of_a_picked_tile_say_that_its_task_is_elsewhere() {
    let (mut a, pane) = other_board(&["x", "y"]);
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Tab,
        KeyModifiers::NONE,
    )));
    for _ in 0..8 {
        if a.board().unwrap().selected_tile().map(|k| k.pane()) == Some(pane) {
            break;
        }
        a.update_settled(key('j'));
    }
    for c in ['h', 'b', 'v'] {
        a.notice = None;
        a.update_settled(key(c));
        assert!(
            notice(&a).contains("another repository"),
            "{c}: {}",
            notice(&a)
        );
    }
}

#[test]
fn a_save_in_one_repository_keeps_the_agents_of_another() {
    // #1 of the first has an agent; the other repository deletes its own #1.
    let (mut a, pane) = one_agent();
    board_on(&mut a, OTHER, OTHER, store(&["x", "y"]));
    a.update_settled(key('d'));
    let sent = the_save(&a.update_settled(key('y')));
    assert!(sent.tasks.iter().all(|t| t.id != TaskId(1)));
    let seq = own(&a);
    saved(&mut a, seq, OTHER, sent);
    assert!(tile(&a, pane).term.is_some());
    close_board(&mut a);
    board_on(&mut a, LAUNCH, REPO, with_tree(&["a", "b"], TREE));
    assert_eq!(tile(&a, pane).task, Some(TaskId(1)));
    a.update_settled(enter());
    assert_eq!(a.focused(), pane);
}

#[test]
fn the_board_opened_on_another_folder_of_the_repository_sees_its_agents() {
    let (mut a, pane) = one_agent();
    board_on(&mut a, "/launch/src", REPO, with_tree(&["a", "b"], TREE));
    assert_eq!(tile(&a, pane).task, Some(TaskId(1)));
    a.update_settled(enter());
    assert_eq!(a.focused(), pane);
}

/// `claude` was started on #1 of the first repository and has not spoken yet;
/// the board of the other one is open, with `titles`.
fn silent_agent(titles: &[&str]) -> (App, PaneId) {
    let mut a = first_board();
    choose_row(&mut a, 1, 1_000);
    let pane = a.focused();
    close_board(&mut a);
    board_on(&mut a, OTHER, OTHER, with_tree(titles, OTHER_TREE));
    (a, pane)
}

#[test]
fn marking_a_task_of_one_repository_never_shows_its_tasks_on_the_board_of_another() {
    let (mut a, pane) = silent_agent(&["x"]);
    let effects = first_output(&mut a, pane);
    let Some(LocalCmd::TasksSave {
        cwd, store, seq, ..
    }) = effects.iter().find_map(|e| match e {
        Effect::LocalMemory(cmd @ LocalCmd::TasksSave { .. }) => Some(cmd.clone()),
        _ => None,
    })
    else {
        panic!("{effects:?}")
    };
    assert_eq!((cwd.as_str(), store.tasks.len()), (LAUNCH, 2));
    assert_eq!(store.tasks[0].state, TaskState::Doing);
    saved(&mut a, seq, REPO, store);
    assert_eq!(titles(&a), ["x"]);
    // The board waits for nothing: its next edit goes out, with its own tasks.
    a.update_settled(key('+'));
    for c in "fix".chars() {
        a.update_settled(key(c));
    }
    let sent = saves(&a.update_settled(enter()));
    assert_eq!(sent.len(), 1, "{}", notice(&a));
    let names: Vec<_> = sent[0].tasks.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(names, ["x", "fix"]);
}

#[test]
fn a_mark_that_meets_a_changed_file_is_retried_without_touching_the_other_board() {
    let (mut a, pane) = silent_agent(&["x"]);
    first_output(&mut a, pane);
    let seq = a.marking.as_ref().expect("a mark").seq;
    let mut disk = with_tree(&["a", "b"], TREE);
    disk.rev += 5;
    let effects = a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo: Some(REPO.into()),
        reply: TasksReply::Conflict(disk),
    }));
    assert_eq!(saves(&effects).len(), 1, "tried once more: {effects:?}");
    assert_eq!(titles(&a), ["x"]);
}

#[test]
fn closing_an_opening_agent_ends_no_launch_of_another_repository() {
    let (a, first) = silent_agent(&["x"]);
    let mut a = found(a, &["claude", "codex"]);
    choose_row(&mut a, 1, 60_000);
    assert!(a.board().unwrap().launching.is_some());
    a.remove_pane(first);
    assert!(a.board().unwrap().launching.is_some(), "still opening");
}

// Deleting a task whose agent runs: the question says the agent stays.

const PLAIN: &str = "delete #1? y deletes, any other key cancels";

/// The question as drawn on a row of `width` cells.
fn row(a: &App, width: usize) -> String {
    let (line, _) = a
        .board()
        .unwrap()
        .prompt_with(width, &|id| a.task_runs(id))
        .unwrap();
    line.chars().take(width).collect()
}

#[test]
fn deleting_a_task_with_a_running_agent_says_the_agent_keeps_running() {
    let (mut a, pane) = one_agent();
    board_on(&mut a, LAUNCH, REPO, store(&["a", "b"]));
    a.update_settled(key('d'));
    assert_eq!(
        prompt(&a).as_deref(),
        Some("#1? agent keeps running \u{b7} y deletes \u{b7} other keys cancel")
    );
    // Deleting still works and never touches the pane.
    let sent = the_save(&a.update_settled(key('y')));
    assert_eq!(sent.tasks.len(), 1);
    assert!(a.panes.get(&pane).is_some_and(|s| !s.is_ended()));
}

#[test]
fn the_agent_of_another_repository_or_an_ended_one_is_not_said() {
    let (mut a, _) = one_agent();
    board_on(&mut a, OTHER, OTHER, store(&["x"]));
    a.update_settled(key('d'));
    assert_eq!(prompt(&a).as_deref(), Some(PLAIN), "another repository");
    let (mut a, pane) = one_agent();
    a.update(AppEvent::Pty(pane, crate::core::pty::PtyEvent::Exited));
    board_on(&mut a, LAUNCH, REPO, store(&["a", "b"]));
    a.update_settled(key('d'));
    assert_eq!(prompt(&a).as_deref(), Some(PLAIN), "its program ended");
}

#[test]
fn the_question_follows_the_agent_while_it_is_open() {
    let (mut a, pane) = one_agent();
    board_on(&mut a, LAUNCH, REPO, store(&["a", "b"]));
    a.update_settled(key('d'));
    assert!(row(&a, 80).contains("agent keeps running"));
    a.update(AppEvent::Pty(pane, crate::core::pty::PtyEvent::Exited));
    assert_eq!(row(&a, 80), PLAIN, "it ended while the question was open");
}

#[test]
fn the_important_words_of_the_question_survive_80_and_40_columns() {
    // Two-digit number, and a dozen tasks waiting on it.
    let titles: Vec<String> = (0..13).map(|n| format!("t{n}")).collect();
    let names: Vec<&str> = titles.iter().map(String::as_str).collect();
    let mut store = store(&names);
    for (n, task) in store.tasks.iter_mut().enumerate() {
        task.id = TaskId(11 + n as u32);
        task.blocked_by = if n == 0 { vec![] } else { vec![TaskId(11)] };
    }
    let (mut a, pane) = one_agent();
    let link = crate::core::tasks::launch::Link::Chat(pane);
    a.task_links.insert(task_key(11), vec![link]);
    board_on(&mut a, LAUNCH, REPO, store);
    a.update_settled(key('d'));
    let wide = row(&a, 80);
    for part in [
        "#11?",
        "agent keeps running",
        "y deletes",
        "12 tasks stay blocked",
    ] {
        assert!(wide.contains(part), "{part}: {wide}");
    }
    let narrow = row(&a, 40);
    assert!(
        narrow.contains("agent keeps running") && narrow.contains("y delete"),
        "{narrow}"
    );
}
