//! The board with a chat open: the chat under the list, every agent with its
//! tile, and one name for an agent wherever it shows.

use super::board_agent::{
    agents, asking, assert_beside, beside_one, joined, launch, open, pick, prompt_ready,
};
use super::board_chat::{ask_drive, asks, board_on, chat_mut, drawn, go, prefixed, ready};
use super::run_pane::enter_turn;
use super::tasks::{selected, store};
use super::tile_input::{notice, tap, tap_char};
use super::tiles::screen;
use super::*;
use crate::core::{
    ai::{agents::AgentKey, memory::local::port::TasksReply},
    tasks::{TaskId, TaskState, store::Store, tiles::Tile},
};

const TITLES: [&str; 6] = [
    "Create the project",
    "Blog models",
    "Page templates with a header, a menu and a footer",
    "Contact form",
    "Send the form by mail",
    "Legal texts",
];

/// Six tasks with an agent each: #2 and #5 wait and #1 works.
fn six(cols: u16, rows: u16) -> (App, Vec<PaneId>) {
    let mut store = store(&TITLES);
    for (n, task) in (1..).zip(&mut store.tasks) {
        task.worktree = Some(super::board_agent::tree_of(n).to_owned());
    }
    let mut a = board_on(ready(165, 42), store);
    let panes: Vec<PaneId> = (1..=6).map(|id| launch(&mut a, id)).collect();
    for (n, pane) in (1..).zip(&panes) {
        let chat = chat_mut(&mut a, *pane);
        chat.composer_mut().clear();
        chat.push_system_line(format!("report of {n}"));
    }
    open(&mut a, 1);
    super::board_chat::typed(&mut a, "start");
    let chat = a.focused();
    prompt_ready(&mut a, chat);
    let_go();
    enter_turn(&mut a);
    for at in [1, 4] {
        ask_drive(&mut a, panes[at]);
    }
    prefixed(&mut a, "h");
    a.update(AppEvent::Resize { cols, rows });
    (a, panes)
}

fn keys(a: &App) -> Vec<AgentKey> {
    a.board_tiles().iter().map(|tile| tile.key).collect()
}

fn tile(a: &App, pane: PaneId) -> Tile {
    let tiles = a.board_tiles().into_iter();
    (tiles.into_iter().find(|t| t.key == AgentKey::Chat(pane))).expect("a tile")
}

// ---- where things go ---------------------------------------------------------

#[test]
fn the_chat_goes_under_the_list_and_the_tiles_take_the_rest() {
    let (mut a, panes) = six(165, 42);
    open(&mut a, 2);
    assert_beside(&a, panes[1]);
    let rows = screen(&a, (165, 42));
    let (_, chat) = a.tiling().panes[0];
    assert_eq!((chat.x, chat.width), (0, 60));
    // The list, the row that names the chat and the chat fill the column.
    let body = a.screen().body;
    let end = body.y + body.height - 1;
    assert_eq!(chat.y + chat.height, end, "down to the footer");
    let head = &rows[usize::from(chat.y) - 1];
    assert!(
        head.starts_with("━━ #2 Blog models · repo · ! waiting"),
        "{head}"
    );
    let last = &rows[usize::from(chat.y) - 2];
    assert!(last.contains(" chat ") && last.starts_with("  t"), "{last}");
    // Six tiles in two rows of three, from the header to the footer.
    let tops = |y: u16| {
        let row = &rows[usize::from(y)];
        row.matches(['┌', '┏']).count()
    };
    let found: Vec<u16> = (body.y..end).filter(|y| tops(*y) > 0).collect();
    assert_eq!(found, [body.y + 1, body.y + 1 + (body.height - 2) / 2]);
    assert!(found.iter().all(|y| tops(*y) == 3), "{rows:#?}");
    assert!(
        rows[usize::from(end) - 1].ends_with(['┘', '┛']),
        "{rows:#?}"
    );
}

#[test]
fn the_list_takes_the_rows_its_tasks_need_up_to_half() {
    let (mut a, _, _) = beside_one(165, 42);
    // Three tasks of two rows each.
    let top = |a: &App| a.tiling().panes[0].1.y - a.screen().body.y - 2;
    assert_eq!(top(&a), 6);
    // Another agent of #2, launched from the board, is one row more.
    prefixed(&mut a, "h");
    launch(&mut a, 2);
    assert_eq!(top(&a), 7);
    let (id, rect) = a.tiling().panes[0];
    let size = a.panes[&id].size;
    assert_eq!((size.cols, size.rows), (rect.width, rect.height));
    // A list that does not fit scrolls and keeps the selected task in view.
    let (mut a, _) = six(120, 24);
    open(&mut a, 1);
    prefixed(&mut a, "h");
    assert_eq!(top(&a), 5);
    for _ in 0..6 {
        tap_char(&mut a, 'j');
        let at = selected(&a).unwrap();
        let rows = screen(&a, (120, 24));
        let seen = rows[2..7]
            .iter()
            .any(|r| r.starts_with(&format!("#{} ", at.0)));
        assert!(seen, "{at:?}: {rows:#?}");
    }
}

#[test]
fn a_low_body_keeps_the_chat_at_the_side_and_a_narrow_one_alternates() {
    let at = |cols, rows| {
        let (a, _, _) = beside_one(cols, rows);
        (a.tiling().panes[0].1.x, a.tiling().panes[0].1.width)
    };
    assert_eq!(at(165, 24), (0, 60));
    assert_eq!(at(165, 23), (99, 66));
    assert_eq!(at(102, 24), (0, 49));
    assert_eq!(at(101, 24), (0, 101));
}

#[test]
fn ctrl_space_k_goes_back_to_the_list_like_h() {
    for (cols, rows) in [(165, 42), (165, 20), (80, 24)] {
        let (mut a, one, _) = beside_one(cols, rows);
        prefixed(&mut a, "k");
        assert_eq!(a.input(), InputMode::Tasks, "{cols}x{rows}");
        assert_eq!(selected(&a), Some(TaskId(1)));
        assert!(a.panes.contains_key(&one) && a.notice().is_none());
    }
}

#[test]
fn a_command_is_answered_under_the_list_only_when_it_is_whole() {
    for rows in (4..44).rev() {
        let (mut a, one, _) = asking("cargo build");
        a.update(AppEvent::Resize { cols: 165, rows });
        let whole = joined(&a, 165, rows).contains("cargo build");
        assert!(whole || rows < 24, "{rows} rows hold the question");
        tap_char(&mut a, 'y');
        assert_eq!(asks(&a, one), !whole, "{rows} rows");
    }
}

/// The block of a task as it is sent, six rows and the line after it.
fn sent_block(a: &mut App) -> String {
    use crate::core::tasks::context::render_context;
    let text = render_context((TaskId(1), false), Some("Blog models"), Some("a note"), &[]).text;
    let one = a.focused();
    chat_mut(a, one).composer_mut().paste(&text);
    text
}

#[test]
fn the_context_of_the_task_takes_one_line_under_the_list() {
    let (mut a, one, _) = beside_one(194, 35);
    chat_mut(&mut a, one).composer_mut().clear();
    let text = sent_block(&mut a);
    // Not sent yet: the input line holds it whole.
    assert_eq!(super::board_chat::composer(&a, one), text);
    let chat = a.focused();
    prompt_ready(&mut a, chat);
    let_go();
    enter_turn(&mut a);
    let chat = |a: &App| {
        let rows = screen(a, (194, 35));
        let (_, at) = a.tiling().panes[0];
        let rows = rows[usize::from(at.y)..].iter();
        let rows = rows.map(|r| r.chars().take(at.width.into()).collect::<String>());
        rows.collect::<Vec<_>>().join("\n")
    };
    let folded = "› context of task #1 · 6 lines · Ctrl+Space z: all";
    let shown = chat(&a);
    assert!(shown.contains(folded), "{shown}");
    assert!(
        shown.contains("Work on task #1, described above."),
        "{shown}"
    );
    assert!(!shown.contains("<task-context"), "{shown}");
    // What was sent is kept, and the zoom and its own tab show it.
    let kept = &super::run_pane::chat(&a, one).entries()[0];
    assert!(matches!(kept, crate::core::ai::chat::Entry::Message(m) if m.text == text));
    prefixed(&mut a, "wz");
    assert!(chat(&a).contains("<task-context"), "{}", chat(&a));
    prefixed(&mut a, "wz");
    assert!(chat(&a).contains(folded));
    prefixed(&mut a, "h");
    assert!(chat(&a).contains(folded));
    tap_char(&mut a, 'g');
    assert!(a.board().is_none());
    assert!(chat(&a).contains("<task-context"), "{}", chat(&a));
}

/// COPY on a folded message gives what was sent, not the line it takes.
#[test]
fn copy_in_the_chat_under_the_list_has_the_whole_context() {
    let (mut a, one, _) = beside_one(194, 35);
    chat_mut(&mut a, one).composer_mut().clear();
    sent_block(&mut a);
    prompt_ready(&mut a, one);
    let_go();
    enter_turn(&mut a);
    let has = |a: &App, what: &str| {
        let cols = usize::from(a.panes[&one].size.cols);
        let lines = super::run_pane::chat(a, one).lines(cols);
        lines.iter().any(|l| l.text.contains(what))
    };
    assert!(has(&a, "context of task #1 ·"));
    prefixed(&mut a, "[");
    assert!(
        matches!(a.input(), InputMode::ChatCopy(_)),
        "{:?}",
        a.input()
    );
    assert!(has(&a, "title: Blog models") && !has(&a, "context of task #1 ·"));
    // The cursor is on the last row of what is on screen now.
    let total = super::run_pane::chat(&a, one)
        .lines(usize::from(a.panes[&one].size.cols))
        .len();
    assert_eq!(a.chat_copy_marks().unwrap().cursor.line, total - 1);
    for c in ['V', 'g', 'g'] {
        tap_char(&mut a, c);
    }
    assert!(!tap_char(&mut a, 'y').is_empty(), "{}", notice(&a));
    assert!(has(&a, "context of task #1 ·"), "folded again after it");
}

#[test]
fn the_line_of_a_context_not_sent_goes_once_it_is_sent() {
    use crate::core::tasks::context::render_context;
    use crate::core::tasks::launch::TaskGitReply;
    let (mut a, one, _) = super::board_agent::agents(194, 35);
    chat_mut(&mut a, one).composer_mut().clear();
    let origin = a.chat_origin(one).unwrap().to_string_lossy().into_owned();
    a.context_asked.insert(one, (TaskId(1), 7, origin, false));
    let text = render_context((TaskId(1), false), Some("Blog models"), None, &[]).text;
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane: one,
        id: TaskId(1),
        token: 7,
        made: Some((Some(text), Default::default())),
    }));
    let said = "Context of task #1 is in the input";
    let tile = |a: &App| {
        let chat = super::run_pane::chat(a, one);
        a.board()
            .unwrap()
            .tail(one, chat, 60, 20)
            .iter()
            .any(|l| l.text.contains(said))
    };
    let lines = |a: &App| {
        let lines = super::run_pane::chat(a, one).lines(90);
        lines.iter().any(|l| l.text.contains(said))
    };
    assert!(tile(&a) && lines(&a), "not sent yet");
    open(&mut a, 1);
    prompt_ready(&mut a, one);
    let_go();
    enter_turn(&mut a);
    assert!(!tile(&a) && !lines(&a), "sent");
}

#[test]
fn the_list_has_its_rows_from_the_moment_a_chat_opens() {
    let (mut a, one, _) = super::board_agent::agents(194, 35);
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_none());
    let mut a = board_on(a, store(&["a", "b", "c"]));
    a.show_beside(one);
    assert_eq!(a.board_split().unwrap().at.parts.column.height, 6);
}

// ---- the tile of the open agent ----------------------------------------------

#[test]
fn opening_and_closing_a_chat_moves_no_tile() {
    let (mut a, panes) = six(165, 42);
    let before = keys(&a);
    assert_eq!(before.len(), 6);
    for id in [3, 1, 6] {
        open(&mut a, id);
        assert_eq!(keys(&a), before, "#{id} open");
        let text = joined(&a, 165, 42);
        let title: String = TITLES[id as usize - 1].chars().take(9).collect();
        assert!(text.contains(&format!("▸ #{id} {title}")), "{text}");
        assert_eq!(text.matches("▸ #").count(), 1, "{text}");
        prefixed(&mut a, "h");
        assert_eq!(keys(&a), before, "#{id} left");
    }
    a.remove_pane(panes[5]);
    a.update(AppEvent::AnimTick);
    assert_eq!(keys(&a).len(), 5);
    go(&mut a);
    let board_chat = a.focused();
    assert_eq!(tile(&a, board_chat).name.full(), "board chat");
}

#[test]
fn the_tile_of_the_open_chat_answers_nothing() {
    let (mut a, one, _) = beside_one(165, 42);
    ask_drive(&mut a, one);
    prefixed(&mut a, "h");
    pick(&mut a, one);
    screen(&a, (165, 42));
    for c in ['y', 'n'] {
        assert_eq!(tap_char(&mut a, c), vec![]);
        assert!(asks(&a, one), "{c}");
        assert_eq!(notice(&a), "tasks: that chat is open; Enter goes to it");
    }
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
}

// ---- names -------------------------------------------------------------------

#[test]
fn an_agent_has_the_name_of_its_task_everywhere() {
    let (mut a, one, two) = agents(165, 42);
    assert_eq!(tile(&a, one).name.full(), "#1 Blog models");
    let text = joined(&a, 165, 42);
    assert!(text.contains("┌ #1 Blog models  · idle"), "{text}");
    assert!(text.contains("┌▸ #2 Page templates  · idle"), "{text}");
    open(&mut a, 1);
    let text = joined(&a, 165, 42);
    assert!(text.contains("\n━━ #1 Blog models · repo · idle"), "{text}");
    assert!(text.contains("keys go to #1 Blog models"), "{text}");
    prefixed(&mut a, "h");
    pick(&mut a, two);
    tap_char(&mut a, 'i');
    let text = joined(&a, 165, 42);
    assert!(text.contains("│to #2:"), "{text}");
}

#[test]
fn another_repository_puts_its_project_before_the_number() {
    let (mut a, one, _) = agents(165, 42);
    let links = a.task_links.remove(&task_key(1)).unwrap();
    let other = TaskKey {
        repo: "/work/a-project-with-a-long-name".into(),
        id: TaskId(123),
    };
    a.task_links.insert(other, links);
    let name = tile(&a, one).name;
    assert_eq!(name.who(), "a-project-w… #123");
    assert_eq!(tile(&a, one).task, None, "not a task of this board");
}

#[test]
fn a_chat_with_no_task_has_its_title_and_no_number() {
    let mut a = ready(165, 42);
    press(&mut a, "c");
    let by_hand = a.focused();
    let mut a = board_on(a, super::board_agent::tasks());
    assert_eq!(tile(&a, by_hand).name.full(), "new chat");
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Enter);
    super::board_chat::typed(&mut a, "explain the build");
    let chat = a.focused();
    prompt_ready(&mut a, chat);
    let_go();
    enter_turn(&mut a);
    assert_eq!(tile(&a, by_hand).name.full(), "explain the build");
    let text = joined(&a, 165, 42);
    assert!(text.contains("▸ explain the build  "), "{text}");
    assert!(!text.contains("t1 p"), "{text}");
}

// ---- how it looks ------------------------------------------------------------

/// The time a turn shows is the app's, not the machine's: on a slow one the
/// snapshots below would be a second behind.
#[test]
fn a_turn_starts_on_the_clock_of_the_app() {
    let (mut a, panes) = six(165, 42);
    let started = chat_mut(&mut a, panes[0]).stream_started().unwrap();
    // The test clock moves by whole milliseconds; the machine's does not.
    let gone = super::mock_now().duration_since(started);
    assert_eq!(gone.subsec_nanos() % 1_000_000, 0, "{gone:?}");
}

#[test]
fn six_agents_and_a_chat_at_every_size() {
    for (cols, rows) in [(194, 35), (165, 42), (120, 40), (80, 24), (40, 12)] {
        let (mut a, _) = six(cols, rows);
        open(&mut a, 1);
        let (lines, _) = drawn(&a, (cols, rows));
        insta::assert_snapshot!(format!("six_keys_{cols}x{rows}"), lines.join("\n"));
        prefixed(&mut a, "h");
        let (lines, _) = drawn(&a, (cols, rows));
        insta::assert_snapshot!(format!("six_board_{cols}x{rows}"), lines.join("\n"));
    }
}

#[test]
fn no_size_panics_with_six_agents() {
    let (mut a, _) = six(165, 42);
    open(&mut a, 2);
    for cols in [1, 28, 49, 101, 102, 130, 200] {
        for rows in [1, 2, 3, 5, 12, 23, 24, 25] {
            a.update(AppEvent::Resize { cols, rows });
            screen(&a, (cols, rows));
            // A frame smaller than the size the app knows.
            screen(&a, (cols.div_ceil(2), rows.div_ceil(2)));
            prefixed(&mut a, "k");
            screen(&a, (cols, rows));
            tap(&mut a, KeyCode::Enter);
        }
    }
}

/// The shell of the chat is in its tab, which the board hides: the pane is
/// not gone, and the command is what matters.
#[test]
fn a_command_of_another_tab_is_shown_first_and_not_as_a_gone_pane() {
    let (mut a, one, shell) = asking("git status");
    let ask = |a: &App| tile(a, one).ask.unwrap();
    let beside = format!("git status \u{b7} run in pane {}", shell.number());
    let shown = ask(&a).summary.unwrap();
    assert!(shown.starts_with(&beside), "{shown}");
    prefixed(&mut a, "h");
    open(&mut a, 2);
    assert_eq!(ask(&a).summary.as_deref(), Some(shown.as_str()));
    assert!(!ask(&a).full_view, "its card answers it");
    let text = joined(&a, 140, 30);
    assert!(text.contains("┃git status · run in pane"), "{text}");
    assert!(!text.contains("target pane is gone"), "{text}");
}

// ---- an order that does not move ---------------------------------------------

/// The numbers of the list, from top to bottom.
fn listed(a: &App) -> Vec<u32> {
    let tasks = a.board().unwrap().tasks();
    tasks.iter().map(|t| t.id.0).collect()
}

#[test]
fn the_list_and_the_tiles_keep_the_order_of_the_numbers() {
    let (mut a, panes) = six(194, 35);
    let by_number: Vec<AgentKey> = panes.iter().copied().map(AgentKey::Chat).collect();
    // #1 works, #2 and #5 wait and the others are idle.
    assert_eq!(listed(&a), [1, 2, 3, 4, 5, 6]);
    assert_eq!(keys(&a), by_number);
    // An agent that starts to wait moves nothing, and neither does its tab.
    ask_drive(&mut a, panes[5]);
    a.tabs.swap(1, 4);
    assert_eq!(keys(&a), by_number);
    // A second agent of #2 goes after the first one.
    let second = launch(&mut a, 2);
    let mut with_second = by_number.clone();
    with_second.insert(2, AgentKey::Chat(second));
    assert_eq!(keys(&a), with_second);
}

#[test]
fn a_task_that_changes_state_stays_in_its_row_and_selected() {
    let (mut a, _) = six(194, 35);
    let mut store = a.board().unwrap().store().unwrap().clone();
    let at = |a: &App| (selected(a), a.board().unwrap().selected());
    super::board_agent::select(&mut a, 3);
    assert_eq!(at(&a), (Some(TaskId(3)), Some(2)));
    // #3 is done and #6 is the newest to change: no row moves.
    store.tasks[2].state = TaskState::Done;
    (store.tasks[5].state, store.tasks[5].updated) = (TaskState::Review, 900);
    store.rev += 1;
    let loaded =
        |store: &Store| super::tasks::reply(PaneId::FIRST, TasksReply::Loaded(store.clone()));
    a.update(loaded(&store));
    assert_eq!(listed(&a), [1, 2, 3, 4, 5, 6]);
    assert_eq!(at(&a), (Some(TaskId(3)), Some(2)));
    // A task above goes: the selection is on the same task, one row up.
    store.tasks.remove(0);
    store.rev += 1;
    a.update(loaded(&store));
    assert_eq!(at(&a), (Some(TaskId(3)), Some(1)));
}

#[test]
fn agents_of_other_projects_go_after_and_chats_with_no_task_last() {
    let (mut a, one, two) = super::board_agent::agents(194, 35);
    // #1 of another repository, and a board chat opened after it.
    let links = a.task_links.remove(&task_key(1)).unwrap();
    let repo = "/work/my-api".into();
    a.task_links.insert(
        TaskKey {
            repo,
            id: TaskId(1),
        },
        links,
    );
    assert_eq!(keys(&a), [two, one].map(AgentKey::Chat));
    let second = launch(&mut a, 2);
    go(&mut a);
    let board_chat = a.focused();
    prefixed(&mut a, "h");
    assert_eq!(keys(&a), [two, second, one, board_chat].map(AgentKey::Chat));
}
