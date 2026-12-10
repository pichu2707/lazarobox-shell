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
    // The grid shows the agents that belong to a task.
    let links = ids.iter().map(|id| Link::Chat(*id)).collect();
    a.task_links.insert(TaskId(900), links);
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
        pane,
        seq: 1,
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
fn the_tail_shows_the_last_rows_of_the_chat_clean() {
    let a = sized(1, (140, 30));
    let rows = screen(&a, (140, 30));
    let text = rows.join("\n");
    assert!(text.contains("• tests are green"), "{text}");
    assert!(!text.contains('\u{7}'));
    assert_eq!(chat_id(), a.board_tiles()[0].key.pane());
}

#[test]
fn the_footer_counts_the_chips_and_the_page() {
    let a = sized(4, (80, 25));
    let rows = screen(&a, (80, 25));
    let footer = rows.iter().find(|r| r.contains("agents")).unwrap();
    assert!(footer.contains("4 agents · 4 live"), "{footer:?}");
    assert!(rows[1].contains("1–3 · 4"), "{:?}", rows[1]);
}

#[test]
fn page_keys_turn_the_grid_and_stop_at_both_ends() {
    let mut a = sized(4, (80, 25));
    let first = screen(&a, (80, 25)).join("\n");
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Char(']'),
        KeyModifiers::NONE,
    )));
    assert!(a.notice().is_none(), "{:?}", a.notice());
    let second = screen(&a, (80, 25));
    assert!(
        second.iter().any(|r| r.contains("t4 p")),
        "page 2 shows tile 4"
    );
    assert!(!second.iter().any(|r| r.contains("t1 p")), "and not tile 1");
    assert_ne!(second.join("\n"), first);
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::PageDown,
        KeyModifiers::NONE,
    )));
    assert_eq!(a.notice(), Some("tasks: this is the last page"));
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
    let links = a.task_links.remove(&TaskId(900)).unwrap();
    let (first, rest) = links.split_at(split);
    a.task_links.insert(TaskId(901), first.to_vec());
    a.task_links.insert(TaskId(900), rest.to_vec());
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
        pane,
        seq: 1,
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

/// The first 34 columns of every row, with whether the row is reversed.
fn column_of(a: &App, size: (u16, u16)) -> Vec<(String, bool)> {
    let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
    terminal
        .draw(|f| crate::ui::render(f, a, &LazaroboxTheme::default()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..size.1)
        .map(|y| {
            let text: String = (0..34).map(|x| buf[(x, y)].symbol()).collect();
            let rev = buf[(0, y)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
                || buf[(2, y)]
                    .modifier
                    .contains(ratatui::style::Modifier::REVERSED);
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

#[test]
fn the_column_scrolls_to_the_picked_agent_and_keeps_a_count() {
    let size = (80, 24);
    let mut a = two_tasks(26, 1, size);
    tab(&mut a);
    for _ in 0..24 {
        down(&mut a);
    }
    let rows = column_of(&a, size);
    let picked = a.board().unwrap().selected_tile().unwrap();
    let place = a
        .board_tiles()
        .iter()
        .find(|t| t.key == picked)
        .unwrap()
        .place
        .clone();
    let mark: Vec<&str> = rows
        .iter()
        .filter(|(_, r)| *r)
        .map(|(t, _)| t.as_str())
        .collect();
    assert!(
        mark.iter()
            .any(|t| t.trim().starts_with(&format!("{place} chat"))),
        "{rows:?}"
    );
    assert!(rows.iter().any(|(t, _)| t.starts_with("  +")), "{rows:?}");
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
    a.task_links.insert(TaskId(900), vec![Link::Term(term)]);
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
        text.contains("red line") && text.contains("terminal agent"),
        "{text}"
    );
    assert!(
        text.contains("claude") && !text.contains("END"),
        "clipped\n{text}"
    );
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
