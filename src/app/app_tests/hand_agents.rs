//! Terminal agents started by hand in a pane have a tile on the board
//! (issue #493).

use super::board_chat::board_on;
use super::tasks::{choose_row, close_board, first_output, launchable, store};
use super::tile_input::{notice, prompt, tap, tap_char, writes};
use super::tiles::screen;
use super::*;
use crate::core::tasks::{
    detect::{Reading, Seen},
    tiles::{Chip, Tile},
};

const HAND_TASK: &str = "tasks: started by hand, so it has no task; Tab goes back to the list";
const HAND_STOP: &str = "tasks: started by hand, not stopped from here; Enter opens its tab";
const HAND_ASK: &str = "tasks: started by hand, its questions are unknown; Enter opens its tab";
const HAND_TEXT: &str = "tasks: started by hand, it may have exited; Enter opens its tab to type";

fn agent(program: &'static str, group: i32) -> Reading {
    Reading::Agent(Seen {
        program,
        group,
        cwd: Some("/srv/my-site".into()),
    })
}

fn read(a: &mut App, pane: PaneId, reading: Reading) -> Vec<Effect> {
    a.update(AppEvent::Agents(vec![(pane, reading)]))
}

/// The two readings that give `pane` its tile.
fn seen(a: &mut App, pane: PaneId, program: &'static str) {
    read(a, pane, agent(program, 7));
    read(a, pane, agent(program, 7));
}

fn wait(secs: u64) {
    NOW_MS.with(|n| n.set(n.get() + secs * 1000));
}

fn board() -> App {
    let mut a = launched(140, 30);
    a.update(AppEvent::Resize {
        cols: 140,
        rows: 30,
    });
    board_on(a, store(&["a", "b"]))
}

/// The board with `claude` in the shell and its tile picked.
fn picked() -> App {
    let mut a = board();
    seen(&mut a, PaneId::FIRST, "claude");
    tap(&mut a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused(), "{}", notice(&a));
    a.notice = None;
    a
}

fn only(a: &App) -> Tile {
    let mut tiles = a.board_tiles();
    assert_eq!(tiles.len(), 1, "{tiles:?}");
    tiles.remove(0)
}

#[test]
fn a_tile_shows_after_two_readings_of_the_same_process_group() {
    let mut a = board();
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    assert!(a.board_tiles().is_empty());
    wait(5);
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    let tile = only(&a);
    assert_eq!(
        (tile.chip, tile.task, tile.hand),
        (Chip::Running, None, true)
    );
    // Since it was first seen.
    assert_eq!(tile.status, "running 5s");
    assert_eq!(tile.term, Some("claude"));
    assert_eq!(tile.name.short(), "claude t1 p1");
    assert_eq!(tile.called(), "claude t1 p1");
    assert_eq!(tile.name.full(), "claude t1 p1 my-site");
    assert_eq!(tile.tools, None);
    assert_eq!(tile.usage.spent.tokens, None);
}

#[test]
fn an_unreadable_reading_between_the_two_is_not_consecutive() {
    let mut a = board();
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    read(&mut a, PaneId::FIRST, Reading::Unreadable);
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    assert!(a.board_tiles().is_empty());
}

#[test]
fn another_process_group_starts_the_time_again() {
    let mut a = board();
    seen(&mut a, PaneId::FIRST, "claude");
    wait(60);
    read(&mut a, PaneId::FIRST, agent("claude", 8));
    assert!(a.board_tiles().is_empty());
    wait(2);
    read(&mut a, PaneId::FIRST, agent("claude", 8));
    assert_eq!(only(&a).status, "running 2s");
}

#[test]
fn the_tile_stays_on_an_unreadable_reading_and_goes_with_another_program() {
    let mut a = board();
    seen(&mut a, PaneId::FIRST, "claude");
    read(&mut a, PaneId::FIRST, Reading::Unreadable);
    assert_eq!(a.board_tiles().len(), 1);
    read(&mut a, PaneId::FIRST, Reading::Other);
    assert!(a.board_tiles().is_empty());
}

/// A board over two shells: the first pane and one in a second tab.
fn two_shells() -> (App, PaneId) {
    let mut a = board();
    close_board(&mut a);
    press(&mut a, "tn");
    let pane = a.focused();
    press(&mut a, "tp");
    (board_on(a, store(&["a"])), pane)
}

#[test]
fn the_tile_goes_when_its_pane_ends() {
    let (mut a, pane) = two_shells();
    seen(&mut a, pane, "gemini");
    assert_eq!(only(&a).name.short(), "gemini t2 p2");
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert!(a.board_tiles().is_empty());
}

#[test]
fn the_only_tile_going_leaves_the_pick_on_it() {
    let mut a = picked();
    read(&mut a, PaneId::FIRST, Reading::Other);
    assert!(a.board().unwrap().tiles_focused());
    for c in ['d', 'r', 'x', 'y', 'i', 'h', 'l'] {
        a.notice = None;
        tap_char(&mut a, c);
        assert_eq!(prompt(&a), None, "{c}");
        let said = notice(&a);
        let gone = "tasks: that tile is gone; Tab goes back to the list";
        assert!(said.starts_with(gone), "{c}: {said}");
    }
}

#[test]
fn tab_and_the_arrows_leave_a_pick_with_no_tile_left() {
    for code in [KeyCode::Tab, KeyCode::Up, KeyCode::Down] {
        let mut a = picked();
        read(&mut a, PaneId::FIRST, Reading::Other);
        tap(&mut a, code);
        assert!(!a.board().unwrap().tiles_focused(), "{code:?}");
        tap_char(&mut a, 'd');
        assert!(prompt(&a).unwrap_or_default().starts_with("delete #1"));
    }
}

#[test]
fn the_agent_that_comes_back_to_its_pane_is_picked_again() {
    let mut a = picked();
    read(&mut a, PaneId::FIRST, Reading::Other);
    seen(&mut a, PaneId::FIRST, "claude");
    assert!(a.board().unwrap().tiles_focused());
    let picked = a.board().unwrap().selected_tile().map(|k| k.pane());
    assert_eq!(picked, Some(PaneId::FIRST));
}

#[test]
fn a_picked_tile_that_goes_with_others_left_acts_on_nothing() {
    let (mut a, pane) = two_shells();
    seen(&mut a, PaneId::FIRST, "claude");
    seen(&mut a, pane, "codex");
    tap(&mut a, KeyCode::Tab);
    read(&mut a, PaneId::FIRST, Reading::Other);
    for c in ['d', 'y', 'i'] {
        a.notice = None;
        tap_char(&mut a, c);
        assert_eq!(prompt(&a), None, "{c}");
        let said = notice(&a);
        assert!(said.starts_with("tasks: that tile is gone"), "{c}: {said}");
    }
    tap(&mut a, KeyCode::Down);
    let picked = a.board().unwrap().selected_tile().map(|k| k.pane());
    assert_eq!(picked, Some(pane));
}

#[test]
fn an_agent_launched_from_a_task_has_no_second_tile() {
    let mut a = launchable();
    choose_row(&mut a, 1, 1_000);
    let pane = a.focused();
    first_output(&mut a, pane);
    seen(&mut a, pane, "claude");
    assert!(a.hand_agent(pane).is_none(), "{pane:?}");
    assert!(a.board_tiles().iter().all(|t| !t.hand));
}

#[test]
fn every_key_on_its_tile_says_why_and_changes_nothing() {
    let table = [
        ('y', HAND_ASK),
        ('n', HAND_ASK),
        ('i', HAND_TEXT),
        ('a', HAND_TASK),
        ('d', HAND_TASK),
        ('r', HAND_TASK),
        ('m', HAND_TASK),
        ('s', HAND_TASK),
        ('c', HAND_TASK),
        ('x', HAND_STOP),
        ('b', HAND_TASK),
        ('h', HAND_TASK),
        ('v', HAND_TASK),
    ];
    for (c, said) in table {
        let mut a = picked();
        let effects = tap_char(&mut a, c);
        assert_eq!(effects, vec![], "{c}");
        assert_eq!(writes(&effects), 0, "{c}");
        assert_eq!(prompt(&a), None, "{c}");
        let want = match c {
            'n' => format!("{said} · + creates a task"),
            _ => said.to_owned(),
        };
        assert_eq!(notice(&a), want, "{c}");
    }
}

#[test]
fn enter_and_g_open_its_tab() {
    for code in [KeyCode::Enter, KeyCode::Char('g')] {
        let (mut a, pane) = two_shells();
        seen(&mut a, pane, "codex");
        tap(&mut a, KeyCode::Tab);
        let effects = tap(&mut a, code);
        assert_eq!(writes(&effects), 0);
        assert!(a.board().is_none(), "{code:?}");
        assert_eq!(a.focused(), pane, "{code:?}");
        if code == KeyCode::Enter {
            assert_eq!(
                notice(&a),
                "tasks: codex is a terminal agent: it opens in its own tab"
            );
        }
    }
}

#[test]
fn its_output_redraws_the_board_from_another_tab() {
    let (mut a, pane) = two_shells();
    seen(&mut a, pane, "claude");
    a.take_dirty();
    a.update(AppEvent::Pty(
        pane,
        PtyEvent::Output(b"working\r\n".to_vec()),
    ));
    assert!(a.take_dirty());
}

#[test]
fn p_never_stops_at_it() {
    let mut a = picked();
    tap_char(&mut a, 'p');
    assert_eq!(
        a.board().unwrap().selected_tile().map(|k| k.pane()),
        Some(PaneId::FIRST)
    );
    assert!(notice(&a).starts_with("tasks: no agent"), "{}", notice(&a));
}

#[test]
fn it_is_in_the_counts() {
    let mut a = board();
    seen(&mut a, PaneId::FIRST, "claude");
    let text = screen(&a, (140, 30)).join("\n");
    assert!(text.contains("1 agents · 1 live"), "{text}");
}

#[test]
fn it_redraws_each_reading_only_while_the_board_is_open() {
    let mut a = board();
    seen(&mut a, PaneId::FIRST, "claude");
    a.take_dirty();
    wait(1);
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    assert!(a.take_dirty());
    close_board(&mut a);
    a.take_dirty();
    wait(1);
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    assert!(!a.take_dirty());
}

#[test]
fn the_footer_of_its_tile_offers_only_the_keys_that_work() {
    let a = picked();
    let rows = screen(&a, (140, 30));
    let footer = rows
        .iter()
        .find(|r| r.starts_with("keys:"))
        .expect("a footer");
    assert!(footer.starts_with("keys: claude t1 p1 · "), "{footer}");
    assert!(
        footer.contains("Enter open · g its tab · Tab tasks"),
        "{footer}"
    );
    for no in ["i type", "approve", "deny", "hand off"] {
        assert!(!footer.contains(no), "{footer}");
    }
}

#[test]
fn a_hand_started_tile_on_screen() {
    let mut a = board();
    a.update(AppEvent::Pty(
        PaneId::FIRST,
        PtyEvent::Output(b"thinking about the page\r\n".to_vec()),
    ));
    seen(&mut a, PaneId::FIRST, "claude");
    wait(12);
    read(&mut a, PaneId::FIRST, agent("claude", 7));
    insta::assert_snapshot!(screen(&a, (140, 30)).join("\n"));
}

#[test]
fn an_entry_with_no_tile_redraws_nothing() {
    let mut a = launchable();
    let pane = super::tasks::spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    first_output(&mut a, pane);
    super::tasks::reopen(&mut a);
    seen(&mut a, pane, "claude");
    a.dirty = false;
    read(&mut a, pane, agent("claude", 7));
    assert!(!a.dirty);
}

#[test]
fn the_footer_of_a_gone_hand_tile_offers_only_the_way_back() {
    let (mut two, other) = two_shells();
    seen(&mut two, PaneId::FIRST, "claude");
    seen(&mut two, other, "codex");
    tap(&mut two, KeyCode::Tab);
    for (mut a, left) in [(two, 1), (picked(), 0)] {
        read(&mut a, PaneId::FIRST, Reading::Other);
        a.notice = None;
        let rows = screen(&a, (140, 30));
        let footer =
            format!("that tile is gone · {left} agents · {left} live · Tab tasks · Esc back");
        let same = |r: &String| r.trim_end_matches("supervise").trim() == footer;
        assert!(rows.iter().any(same), "{rows:#?}");
    }
}
