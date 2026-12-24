//! The chat tiles of the task board (task-board S3b): one tile per chat, its
//! tail, its chip, the totals and the paging.

use ratatui::{Terminal, backend::TestBackend};

use super::chat_live::{chat_id, ready_app};
use super::*;
use crate::{
    core::{
        ai::memory::local::port::{LocalReply, TasksReply},
        tasks::{Task, TaskId, launch::Link, store::Store},
    },
    ui::theme::LazaroboxTheme,
};

/// `chats` chat panes in one tab (the first is pane 2), each with a line.
fn chats(chats: usize) -> App {
    let mut a = ready_app();
    // One chat per tab: the overview lists every tab.
    for _ in 1..chats {
        press(&mut a, "tn");
        press(&mut a, "c");
    }
    let ids: Vec<PaneId> = a
        .panes
        .iter()
        .filter(|(_, p)| p.chat_state().is_some())
        .map(|(id, _)| *id)
        .collect();
    // Linked to a task, as a chat launched from the board.
    let links = ids.iter().map(|id| Link::Chat(*id)).collect();
    a.task_links.insert(task_key(900), links);
    for id in ids {
        let chat = a.panes.get_mut(&id).and_then(PaneState::chat_mut).unwrap();
        chat.push_system_line(format!("working on pane {}", id.number()));
        chat.push_system_line("tests are green\u{7}".to_owned());
    }
    a
}

fn open(a: &mut App) {
    press(a, "B");
    let reply = TasksReply::Loaded(Store::empty());
    let pane = PaneId::FIRST;
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane,
        seq: 1,
        repo: Some(REPO.into()),
        reply,
    }));
}

pub(super) fn screen(a: &App, size: (u16, u16)) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal
        .draw(|f| crate::ui::render(f, a, &LazaroboxTheme::default()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..size.1)
        .map(|y| {
            let row: String = (0..size.0).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect()
}

fn text_of(rows: &[String]) -> String {
    rows.join("\n")
}

fn sized(chats_n: usize, size: (u16, u16)) -> App {
    let mut a = chats(chats_n);
    a.update(AppEvent::Resize {
        cols: size.0,
        rows: size.1,
    });
    open(&mut a);
    a
}

#[test]
fn one_tile_per_chat_idle_and_in_pane_order() {
    let mut a = chats(2);
    open(&mut a);
    let tiles = a.board_tiles();
    assert_eq!(tiles.len(), 2);
    assert!(tiles.iter().all(|t| t.chip.label() == "idle"), "{tiles:?}");
    assert!(tiles[0].key.pane() < tiles[1].key.pane());
}

#[test]
fn a_chat_opened_by_hand_has_a_tile_with_no_task() {
    let mut a = chats(1);
    a.task_links.clear();
    open(&mut a);
    let tiles = a.board_tiles();
    assert_eq!(tiles.len(), 1, "{tiles:?}");
    assert_eq!((tiles[0].key.pane(), tiles[0].task), (chat_id(), None));
    a.update(AppEvent::Resize {
        cols: 140,
        rows: 30,
    });
    let text = screen(&a, (140, 30)).join("\n");
    assert!(text.contains("• tests are green"), "{text}");
    // `b` is about the picked agent's task, and this one has none.
    tab(&mut a);
    a.update_settled(key('b'));
    assert_eq!(a.notice(), Some("tasks: that chat has no task"));
}

#[test]
fn the_tail_shows_the_last_rows_of_the_chat_clean() {
    let a = sized(1, (140, 30));
    let rows = screen(&a, (140, 30));
    let text = rows.join("\n");
    assert!(text.contains("• tests are green"), "{text}");
    assert!(!text.contains('\u{7}'));
    assert_eq!(chat_id(), a.board_tiles()[0].key.pane());
}

#[test]
fn the_footer_counts_the_chips_and_the_grid_the_rest() {
    let a = sized(4, (80, 25));
    let rows = screen(&a, (80, 25));
    let footer = rows.iter().find(|r| r.contains("agents")).unwrap();
    assert!(footer.contains("4 agents · 4 live"), "{footer:?}");
    assert!(text_of(&rows).contains("↓ 2 more"), "{rows:#?}");
}

#[test]
fn page_keys_move_the_grid_by_the_rows_in_view_and_stop_at_both_ends() {
    let mut a = sized(4, (80, 25));
    let first = screen(&a, (80, 25)).join("\n");
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Char(']'),
        KeyModifiers::NONE,
    )));
    assert!(a.notice().is_none(), "{:?}", a.notice());
    let second = screen(&a, (80, 25));
    assert!(
        second.iter().filter(|r| r.contains("┌ #900 ")).count() == 2,
        "tiles 3 and 4: {second:?}"
    );
    assert_ne!(second.join("\n"), first);
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::PageDown,
        KeyModifiers::NONE,
    )));
    assert_eq!(a.notice(), Some("tasks: no more agents below"));
}

#[test]
fn chat_tiles_80x24() {
    insta::assert_snapshot!(screen(&sized(3, (80, 24)), (80, 24)).join("\n"));
}

#[test]
fn chat_tiles_140x30() {
    insta::assert_snapshot!(screen(&sized(5, (140, 30)), (140, 30)).join("\n"));
}

#[test]
fn tiles_never_panic_down_to_1x1() {
    let a = sized(4, (140, 30));
    for size in [
        (1, 1),
        (2, 1),
        (1, 2),
        (10, 2),
        (30, 3),
        (56, 7),
        (60, 6),
        (80, 24),
    ] {
        screen(&a, size);
    }
}

/// The board of `chats` agents of tasks 900 and 901 (the first `split` agents
/// move to 901), at `size`.
fn two_tasks(chats_n: usize, split: usize, size: (u16, u16)) -> App {
    let mut a = chats(chats_n);
    let links = a.task_links.remove(&task_key(900)).unwrap();
    let (first, rest) = links.split_at(split);
    a.task_links.insert(task_key(901), first.to_vec());
    a.task_links.insert(task_key(900), rest.to_vec());
    a.update(AppEvent::Resize {
        cols: size.0,
        rows: size.1,
    });
    press(&mut a, "B");
    let mut store = Store::empty();
    for (id, title) in [(900, "linked"), (901, "other"), (902, "alone")] {
        store.tasks.push(Task::new(TaskId(id), title, 1).unwrap());
    }
    let pane = PaneId::FIRST;
    let reply = TasksReply::Loaded(store);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane,
        seq: 1,
        repo: Some(REPO.into()),
        reply,
    }));
    a
}

fn tab(a: &mut App) {
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Tab,
        KeyModifiers::NONE,
    )));
}

fn down(a: &mut App) {
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Down,
        KeyModifiers::NONE,
    )));
}

/// The first tile: `Tab` picks the one of the last launched agent.
fn first(a: &mut App) {
    for _ in 0..30 {
        a.update_settled(key('k'));
    }
}

/// The first 34 columns of every row, with whether the row is reversed.
fn column_of(a: &App, size: (u16, u16)) -> Vec<(String, bool)> {
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal
        .draw(|f| crate::ui::render(f, a, &LazaroboxTheme::default()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..size.1)
        .map(|y| {
            let text: String = (0..size.0.min(34)).map(|x| buf[(x, y)].symbol()).collect();
            let reversed = |x: u16| {
                let cell = &buf[(x.min(size.0 - 1), y)];
                cell.modifier.contains(ratatui::style::Modifier::REVERSED)
            };
            let rev = reversed(0) || reversed(2);
            (text.trim_end().to_owned(), rev)
        })
        .collect()
}

#[test]
fn the_task_column_lists_each_agent_in_place_of_the_first_and_a_count() {
    let a = two_tasks(2, 0, (80, 24));
    let rows = screen(&a, (80, 24));
    let at = rows.iter().position(|r| r.starts_with("#900")).unwrap();
    assert!(rows[at + 1].starts_with("  t1 p2 chat idle"), "{rows:?}");
    assert!(rows[at + 2].starts_with("  t2 p"), "{rows:?}");
    assert!(!rows.iter().any(|r| r.contains(" +1")), "{rows:?}");
    assert!(rows.iter().any(|r| r.contains("no live agent")), "{rows:?}");
}

#[test]
fn the_picked_tile_marks_its_task_and_its_agent_row() {
    let mut a = two_tasks(3, 1, (140, 30));
    tab(&mut a);
    down(&mut a);
    down(&mut a);
    let rows = column_of(&a, (140, 30));
    let reversed: Vec<&str> = rows
        .iter()
        .filter(|(_, rev)| *rev)
        .map(|(t, _)| t.as_str())
        .collect();
    let picked = a.board().unwrap().selected_tile().unwrap();
    let tile = a
        .board_tiles()
        .into_iter()
        .find(|t| t.key == picked)
        .unwrap();
    let (place, task) = (tile.place, tile.task.unwrap());
    assert_eq!(reversed.len(), 2, "{rows:?}");
    assert!(reversed[0].starts_with(&format!("#{}", task.0)), "{rows:?}");
    assert!(reversed[1].trim().starts_with(place.as_str()), "{rows:?}");
}

/// The agent rows of the column, with whether each is reversed, and the
/// text of the `↑N` and `+N` rows.
fn agent_rows_of(rows: &[(String, bool)]) -> (Vec<bool>, Option<&str>, Option<&str>) {
    let agents = rows.iter().filter(|(t, _)| t.starts_with("  t"));
    let up = rows.iter().find(|(t, _)| t.starts_with("  ↑"));
    let more = rows.iter().find(|(t, _)| t.starts_with("  +"));
    (
        agents.map(|(_, rev)| *rev).collect(),
        up.map(|(t, _)| t.trim()),
        more.map(|(t, _)| t.trim()),
    )
}

#[test]
fn the_column_centers_its_window_on_the_picked_agent() {
    let size = (80, 24);
    let mut a = two_tasks(26, 0, size);
    tab(&mut a);
    first(&mut a);
    for _ in 0..12 {
        down(&mut a);
    }
    let rows = column_of(&a, size);
    let (agents, up, more) = agent_rows_of(&rows);
    let at = agents.iter().position(|r| *r).expect("a picked row");
    let (shown, mid) = (agents.len(), agents.len() / 2);
    assert!(at.abs_diff(mid) <= 1, "row {at} of {shown}: {rows:?}");
    let hidden = |t: Option<&str>| {
        let word = t.and_then(|t| t.split_whitespace().next());
        word.map_or(0, |w| w.trim_start_matches(['↑', '+']).parse().unwrap())
    };
    assert!(hidden(up) > 0 && hidden(more) > 0, "{rows:?}");
    assert!(up.unwrap().starts_with('↑'), "{rows:?}");
    assert_eq!(hidden(up) + shown + hidden(more), 26, "{rows:?}");
}

#[test]
fn the_window_stops_at_the_ends_and_counts_only_what_is_hidden() {
    let size = (80, 24);
    let mut a = two_tasks(26, 0, size);
    tab(&mut a);
    first(&mut a);
    let rows = column_of(&a, size);
    let (agents, up, more) = agent_rows_of(&rows);
    assert_eq!(agents.iter().position(|r| *r), Some(0));
    assert!(up.is_none() && more.is_some(), "{up:?} {more:?}");
    for _ in 0..30 {
        down(&mut a);
    }
    let rows = column_of(&a, size);
    let (agents, up, more) = agent_rows_of(&rows);
    assert_eq!(agents.iter().position(|r| *r), Some(agents.len() - 1));
    assert!(up.is_some() && more.is_none(), "{up:?} {more:?}");
}

#[test]
fn a_stale_picked_tile_leaves_the_selected_task_marked_and_no_agent() {
    let mut a = two_tasks(3, 1, (140, 30));
    tab(&mut a);
    down(&mut a);
    let picked = a.board().unwrap().selected_tile().unwrap();
    for links in a.task_links.values_mut() {
        links.retain(|l| !matches!(l, Link::Chat(p) if AgentKey::Chat(*p) == picked));
    }
    let rows = column_of(&a, (140, 30));
    let marked: Vec<&str> = rows
        .iter()
        .filter(|(_, rev)| *rev)
        .map(|(t, _)| t.as_str())
        .collect();
    let selected = a.board().unwrap().selected().unwrap();
    let task = a.board().unwrap().tasks()[selected].id.0;
    assert_eq!(marked.len(), 1, "{rows:?}");
    assert!(marked[0].starts_with(&format!("#{task}")), "{rows:?}");
}

#[test]
fn a_tab_that_changes_place_changes_the_row_and_not_the_tile() {
    let mut a = two_tasks(2, 0, (140, 30));
    let text = screen(&a, (140, 30)).join("\n");
    assert!(
        text.contains("  t1 p2 chat") && text.contains("  t2 p4 chat"),
        "{text}"
    );
    a.tabs.swap(0, 1);
    let text = screen(&a, (140, 30)).join("\n");
    assert!(
        text.contains("  t1 p4 chat") && text.contains("  t2 p2 chat"),
        "{text}"
    );
    assert!(!text.contains("t1 p2") && !text.contains("t2 p4"), "{text}");
    assert_eq!(text.matches("┌ #900 linked  · idle").count(), 2, "{text}");
}

#[test]
fn the_focused_column_never_panics_at_tiny_sizes() {
    let mut a = two_tasks(10, 3, (80, 24));
    tab(&mut a);
    for _ in 0..5 {
        down(&mut a);
    }
    for height in 1..=6 {
        for width in 1..=40 {
            let rows = column_of(&a, (width, height));
            assert_eq!(rows.len(), usize::from(height));
        }
    }
}

// ---- S4: terminal agent tiles ----

use crate::core::{pty::PtyEvent, tasks::launch::Term};

/// A terminal agent of task 900 on the first pane, with `text` on its screen.
pub(super) fn term_app(text: &str) -> (App, PaneId) {
    let mut a = launched(80, 25);
    let pane = a.focused();
    let term = Term {
        pane,
        program: "claude",
        since: a.now(),
        status: None,
        stopped: false,
        end: None,
        tail: Vec::new(),
    };
    a.task_links.insert(task_key(900), vec![Link::Term(term)]);
    a.update(AppEvent::Pty(
        pane,
        PtyEvent::Output(text.as_bytes().to_vec()),
    ));
    open(&mut a);
    (a, pane)
}

fn screen_text(a: &App) -> String {
    screen(a, (80, 24)).join("\n")
}

#[test]
fn term_tiles_cells_clipped() {
    let long = format!("{}END\r\n", "w".repeat(70));
    let (a, _) = term_app(&format!("first\r\n\x1b[31mred line\x1b[0m\r\n{long}$ "));
    let rows = screen(&a, (80, 24));
    let text = rows.join("\n");
    assert!(rows.iter().all(|r| r.chars().count() <= 80), "{text}");
    assert!(
        text.contains("red line") && text.contains("✻ Claude · terminal · no data"),
        "{text}"
    );
    assert!(!text.contains("END"), "clipped\n{text}");
    insta::assert_snapshot!(text);
}

#[test]
fn term_tile_ended_copy() {
    let (mut a, pane) = term_app("building\r\nall tests passed\r\n");
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert!(a.pane(pane).is_none() || a.tab_count() == 1);
    let text = screen_text(&a);
    assert!(text.contains("all tests passed"), "{text}");
    assert!(text.contains("✓ done") && text.contains("done ·"), "{text}");
    insta::assert_snapshot!(text);
}

#[test]
fn a_terminal_tile_with_no_text_says_its_status() {
    let (a, _) = term_app("");
    let text = screen_text(&a);
    assert!(text.contains("running"), "{text}");
}
