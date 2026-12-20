//! The board with more agents than fit: what is in view, the size of the chat
//! and the way to a task by its number.

use super::board_agent::{agents, assert_beside, beside_one, joined, launch, open, pick, select};
use super::board_chat::{ask_drive, asks, board_on, chat_mut, composer, go, prefixed, ready};
use super::tasks::{prompt, selected, store};
use super::tile_input::{notice, tap, tap_char};
use super::tiles::screen;
use super::*;
use crate::core::ai::chat::approval::ASK_ARM_DELAY;
use crate::core::{ai::agents::AgentKey, tasks::TaskId};
use crate::ui::theme::LazaroboxTheme;
use ratatui::{Terminal, backend::TestBackend, style::Modifier};

const BIG: (u16, u16) = (194, 35);

/// Fourteen tasks with an agent each, #1 selected and no chat drawn: #11 waits.
fn fourteen((cols, rows): (u16, u16)) -> (App, Vec<PaneId>) {
    let mut store = store(&["a task"; 14]);
    for (n, task) in (1..).zip(&mut store.tasks) {
        task.worktree = Some(super::board_agent::tree_of(n).to_owned());
    }
    let mut a = board_on(ready(cols, rows), store);
    let panes: Vec<PaneId> = (1..=14).map(|id| launch(&mut a, id)).collect();
    for pane in &panes {
        chat_mut(&mut a, *pane).composer_mut().clear();
    }
    ask_drive(&mut a, panes[10]);
    select(&mut a, 1);
    (a, panes)
}

/// The numbers of the tiles that are drawn, from their top borders.
fn in_view(a: &App, size: (u16, u16)) -> Vec<u32> {
    let text = screen(a, size).join("\n");
    let mut found = Vec::new();
    for part in text.split(['┌', '┏']).skip(1) {
        let number = part.trim_start_matches(['▸', ' ']).strip_prefix('#');
        let digits = number.map(|n| n.chars().take_while(char::is_ascii_digit));
        found.extend(digits.and_then(|d| d.collect::<String>().parse::<u32>().ok()));
    }
    found.sort_unstable();
    found
}

fn type_in(a: &mut App, text: &str) {
    for c in text.chars() {
        tap_char(a, c);
    }
}

fn wheel(a: &mut App, down: bool, (column, row): (u16, u16)) -> Vec<Effect> {
    use ratatui::crossterm::event::{MouseEvent, MouseEventKind};
    let kinds = [MouseEventKind::ScrollUp, MouseEventKind::ScrollDown];
    a.update(AppEvent::Mouse(MouseEvent {
        kind: kinds[usize::from(down)],
        column,
        row,
        modifiers: KeyModifiers::NONE,
    }))
}

fn wait(ms: u64) {
    NOW_MS.with(|n| n.set(n.get() + ms));
}

// ---- what is in view ---------------------------------------------------------

#[test]
fn the_grid_follows_the_selected_task_by_whole_rows() {
    let (mut a, _) = fourteen(BIG);
    assert_eq!(in_view(&a, BIG), (1..=9).collect::<Vec<_>>());
    let text = joined(&a, BIG.0, BIG.1);
    assert!(text.contains("↓ 5 more · 1 waiting"), "{text}");
    select(&mut a, 9);
    assert_eq!(in_view(&a, BIG)[0], 1);
    tap_char(&mut a, 'j');
    assert_eq!(in_view(&a, BIG), (4..=12).collect::<Vec<_>>());
    let text = joined(&a, BIG.0, BIG.1);
    assert!(text.contains("↑ 3 more") && text.contains("↓ 2 more"));
    select(&mut a, 14);
    assert_eq!(in_view(&a, BIG), (7..=14).collect::<Vec<_>>());
    select(&mut a, 7);
    assert_eq!(in_view(&a, BIG)[0], 7, "it moves the least");
}

#[test]
fn a_tile_picked_or_open_is_in_view_also_after_a_resize() {
    let (mut a, panes) = fourteen(BIG);
    pick_last(&mut a);
    for size in [(80, 24), (120, 40), (165, 42), (102, 24), BIG] {
        a.update(AppEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
        assert!(in_view(&a, size).contains(&14), "{size:?}");
    }
    // The chat that opens, from a grid that is somewhere else.
    for _ in 0..3 {
        tap(&mut a, KeyCode::PageUp);
    }
    assert_eq!(in_view(&a, BIG)[0], 1);
    a.show_beside(panes[12]);
    a.update(AppEvent::AnimTick);
    assert!(in_view(&a, BIG).contains(&13));
    // Agents that go leave no hole under the last one.
    for pane in &panes[..8] {
        a.remove_pane(*pane);
    }
    a.update(AppEvent::AnimTick);
    assert_eq!(in_view(&a, BIG), (9..=14).collect::<Vec<_>>());
}

/// `Tab` and the arrows to the tile of #14.
fn pick_last(a: &mut App) {
    tap(a, KeyCode::Tab);
    for _ in 0..14 {
        tap(a, KeyCode::Down);
    }
}

#[test]
fn the_page_keys_and_the_wheel_move_only_the_grid() {
    let (mut a, _) = fourteen(BIG);
    tap(&mut a, KeyCode::PageUp);
    assert_eq!(notice(&a), "tasks: no more agents above");
    tap(&mut a, KeyCode::PageDown);
    assert_eq!(in_view(&a, BIG)[0], 7);
    assert_eq!(selected(&a), Some(TaskId(1)), "the selection stays");
    // Nothing that happens on its own takes the grid back.
    a.update(AppEvent::AnimTick);
    assert_eq!(in_view(&a, BIG)[0], 7);
    tap(&mut a, KeyCode::PageDown);
    assert_eq!(notice(&a), "tasks: no more agents below");
    tap_char(&mut a, 'j');
    assert_eq!(in_view(&a, BIG)[0], 1, "an arrow brings it back");
    // The wheel is one row, over the tiles only, with the chat's keys too.
    open(&mut a, 1);
    for (down, first) in [(true, 4), (true, 7), (false, 4)] {
        assert_eq!(wheel(&mut a, down, (150, 10)), vec![]);
        assert_eq!(in_view(&a, BIG)[0], first);
    }
    wheel(&mut a, true, (10, 3));
    assert_eq!(in_view(&a, BIG)[0], 4, "over the list");
    for _ in 0..2 {
        wheel(&mut a, true, (150, 10));
    }
    assert_eq!(notice(&a), "tasks: no more agents below");
    assert_eq!(a.input(), InputMode::Terminal, "the chat keeps the keys");
}

#[test]
fn a_tile_out_of_view_takes_no_answer() {
    let (mut a, panes) = fourteen(BIG);
    tap(&mut a, KeyCode::Tab);
    for _ in 0..13 {
        if a.board().unwrap().selected_tile() != Some(AgentKey::Chat(panes[10])) {
            tap(&mut a, KeyCode::Down);
        }
    }
    tap(&mut a, KeyCode::PageUp);
    tap(&mut a, KeyCode::PageUp);
    assert!(!in_view(&a, BIG).contains(&11));
    wait(1000);
    tap_char(&mut a, 'y');
    assert!(asks(&a, panes[10]), "{}", notice(&a));
}

#[test]
fn the_list_counts_the_tasks_out_of_view() {
    let (mut a, _) = fourteen(BIG);
    open(&mut a, 1);
    prefixed(&mut a, "h");
    let column = |a: &App| -> Vec<String> {
        let at = a.board_split().unwrap().at.parts.column;
        let rows = screen(a, BIG);
        let rows = &rows[usize::from(at.y)..usize::from(at.y + at.height)];
        rows.iter().map(|r| r.chars().take(40).collect()).collect()
    };
    let rows = column(&a);
    let last = rows.last().unwrap().trim_end();
    assert!(
        last.starts_with("↓ ") && last.ends_with(" more · 1 waiting"),
        "{rows:#?}"
    );
    let seen = |rows: &[String]| rows.iter().filter(|r| r.starts_with('#')).count();
    assert_eq!(last, format!("↓ {} more · 1 waiting", 14 - seen(&rows)));
    // The selected task and its agent are in view from one end to the other.
    for id in 1..=14 {
        select(&mut a, id);
        let rows = column(&a);
        let at = rows.iter().position(|r| r.starts_with(&format!("#{id} ")));
        let at = at.unwrap_or_else(|| panic!("#{id}: {rows:#?}"));
        assert!(rows[at + 1].contains(" chat "), "#{id}: {rows:#?}");
        assert_eq!(rows[0].starts_with('↑'), !rows[0].starts_with("#1 "));
    }
    let rows = column(&a);
    assert!(rows[0].starts_with("↑ ") && rows[0].contains(" more"));
}

// ---- the size of the chat ----------------------------------------------------

#[test]
fn z_makes_the_chat_take_the_whole_body_and_back() {
    let mut a = board_on(ready(BIG.0, BIG.1), super::board_agent::tasks());
    tap_char(&mut a, 'z');
    assert_eq!(notice(&a), "tasks: no chat is open here; Enter opens one");
    let (mut a, one, _) = agents(BIG.0, BIG.1);
    open(&mut a, 1);
    prefixed(&mut a, "h");
    let wide = |a: &App| a.tiling().panes[0].1.width == BIG.0;
    assert!(!wide(&a));
    tap_char(&mut a, 'z');
    assert_beside(&a, one);
    assert!(wide(&a));
    assert!(!composer(&a, one).contains('z'));
    assert!(joined(&a, BIG.0, BIG.1).contains("Ctrl+Space z chat size"));
    prefixed(&mut a, "z");
    assert!(!wide(&a));
    assert_beside(&a, one);
    prefixed(&mut a, "z");
    assert!(wide(&a));
    // `w z`, the zoom of any pane, is the same key here.
    prefixed(&mut a, "wz");
    assert!(!wide(&a));
}

#[test]
fn the_size_of_the_chat_stays_from_one_agent_to_another() {
    let (mut a, _, two) = beside_one(BIG.0, BIG.1);
    let width = |a: &App| a.tiling().panes[0].1.width;
    prefixed(&mut a, "z");
    prefixed(&mut a, "h");
    assert!(width(&a) < BIG.0, "the board in sight");
    open(&mut a, 2);
    assert_beside(&a, two);
    assert_eq!(width(&a), BIG.0);
    prefixed(&mut a, "h");
    go(&mut a);
    assert_eq!(width(&a), BIG.0, "the board chat too");
}

#[test]
fn a_screen_for_one_side_says_that_z_changes_nothing() {
    let (mut a, _, _) = beside_one(80, 24);
    prefixed(&mut a, "z");
    assert_eq!(
        notice(&a),
        "tasks: the chat is already alone; there is no room for both"
    );
    a.update(AppEvent::Resize {
        cols: BIG.0,
        rows: BIG.1,
    });
    assert!(a.tiling().panes[0].1.width < BIG.0, "nor later");
}

#[test]
fn the_whole_chat_keeps_a_row_for_who_needs_the_user() {
    let (mut a, panes) = fourteen(BIG);
    open(&mut a, 1);
    prefixed(&mut a, "z");
    let row = |a: &App, (cols, rows)| {
        let at = a.board_split().unwrap().at;
        let all = screen(a, (cols, rows));
        all[usize::from(at.board.y) - 1].clone()
    };
    let size = |a: &App| a.panes[&panes[0]].size;
    let before = size(&a);
    assert_eq!(row(&a, BIG), "! #11");
    ask_drive(&mut a, panes[1]);
    ask_drive(&mut a, panes[0]);
    a.update(AppEvent::AnimTick);
    assert_eq!(row(&a, BIG), "! #2 · ! #11", "not the one that is open");
    assert_eq!(size(&a), before, "the chat does not change its size");
    for pane in [1, 10] {
        let asks = chat_mut(&mut a, panes[pane]).approvals_mut();
        let id = asks.pending().unwrap().id();
        asks.withdraw(id);
    }
    assert_eq!(row(&a, BIG), "no other agent needs you");
    // On a screen for one side too, unless the chat needs the row.
    a.update(AppEvent::Resize { cols: 80, rows: 24 });
    assert_eq!(row(&a, (80, 24)), "no other agent needs you");
    a.update(AppEvent::Resize { cols: 80, rows: 12 });
    assert!(!joined(&a, 80, 12).contains("needs you"));
}

#[test]
fn only_a_change_of_chat_restarts_the_delay_of_a_question() {
    let (mut a, one, two) = beside_one(BIG.0, BIG.1);
    ask_drive(&mut a, one);
    ask_drive(&mut a, two);
    a.rearm_question(one);
    let armed = |a: &App, pane| super::run_pane::chat(a, pane).armed_at();
    let first = armed(&a, one);
    let late = u64::try_from(ASK_ARM_DELAY.as_millis()).unwrap();
    for _ in 0..4 {
        prefixed(&mut a, "z");
    }
    for size in [(165, 42), (80, 24), BIG] {
        a.update(AppEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
    }
    assert_eq!(armed(&a, one), first, "the size alone does not");
    // The keys go to another chat: its question waits the whole delay.
    prefixed(&mut a, "z");
    prefixed(&mut a, "h");
    wait(5 * late);
    open(&mut a, 2);
    assert!(armed(&a, two).unwrap() > (a.clock)());
    tap_char(&mut a, 'y');
    assert!(asks(&a, two), "too early");
    wait(late);
    prefixed(&mut a, "h");
    tap_char(&mut a, 'z');
    tap_char(&mut a, 'y');
    assert!(asks(&a, two), "`z` gave it the keys just now");
    wait(late);
    tap_char(&mut a, 'y');
    assert!(!asks(&a, two));
}

// ---- a number ----------------------------------------------------------------

#[test]
fn a_number_goes_to_its_task_its_tile_and_its_row() {
    let (mut a, panes) = fourteen(BIG);
    tap_char(&mut a, '1');
    assert_eq!(selected(&a), Some(TaskId(1)));
    assert_eq!(prompt(&a).as_deref(), Some("go to #1"));
    tap_char(&mut a, '2');
    assert_eq!(selected(&a), Some(TaskId(12)));
    assert_eq!(prompt(&a).as_deref(), Some("go to #12"));
    assert!(in_view(&a, BIG).contains(&12));
    // With the tiles in focus it picks the tile of the agent.
    wait(1000);
    tap(&mut a, KeyCode::Tab);
    type_in(&mut a, "3");
    let picked = a.board().unwrap().selected_tile();
    assert_eq!(picked, Some(AgentKey::Chat(panes[2])));
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, panes[2]);
    assert!(composer(&a, panes[2]).is_empty());
}

#[test]
fn a_number_is_over_a_second_after_its_last_digit() {
    let (mut a, _) = fourteen(BIG);
    a.config.blink = false;
    tap_char(&mut a, '1');
    assert!(a.animating(), "the clock runs while it waits");
    wait(999);
    a.update(AppEvent::AnimTick);
    assert!(prompt(&a).is_some());
    wait(1);
    a.update(AppEvent::AnimTick);
    assert_eq!((prompt(&a), notice(&a)), (None, String::new()));
    assert!(!a.animating());
    tap_char(&mut a, '2');
    assert_eq!(selected(&a), Some(TaskId(2)), "not #12");
    // Late, with no tick between them, it starts again too.
    wait(1000);
    tap_char(&mut a, '1');
    assert_eq!(selected(&a), Some(TaskId(1)));
}

#[test]
fn another_key_ends_the_number_and_does_its_work() {
    let (mut a, panes) = fourteen(BIG);
    type_in(&mut a, "1j");
    assert_eq!((selected(&a), prompt(&a)), (Some(TaskId(2)), None));
    tap_char(&mut a, '4');
    assert_eq!(selected(&a), Some(TaskId(4)));
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, panes[3]);
}

#[test]
fn a_number_with_no_task_says_so() {
    let (mut a, panes) = fourteen(BIG);
    tap_char(&mut a, '7');
    tap_char(&mut a, '7');
    assert_eq!(notice(&a), "tasks: no task #77");
    assert_eq!((selected(&a), prompt(&a)), (Some(TaskId(7)), None));
    tap_char(&mut a, '0');
    assert_eq!(notice(&a), "tasks: no task #0");
    // #1 goes: 1 is the start of others, so it says it when it is over.
    let mut store = a.board().unwrap().store().unwrap().clone();
    store.tasks.remove(0);
    store.rev += 1;
    use crate::core::ai::memory::local::port::TasksReply;
    a.update(super::tasks::reply(
        PaneId::FIRST,
        TasksReply::Loaded(store),
    ));
    tap_char(&mut a, '1');
    assert_eq!(notice(&a), "");
    tap(&mut a, KeyCode::Enter);
    assert_eq!(notice(&a), "tasks: no task #1");
    assert_eq!(a.input(), InputMode::Tasks, "Enter opened nothing");
    tap_char(&mut a, '1');
    wait(1000);
    a.update(AppEvent::AnimTick);
    assert_eq!(notice(&a), "tasks: no task #1");
    assert!(panes.iter().all(|p| composer(&a, *p).is_empty()));
}

#[test]
fn the_digits_reach_nothing_but_the_board() {
    let (mut a, panes) = fourteen(BIG);
    pick(&mut a, panes[0]);
    let mut effects = Vec::new();
    for c in "1234567890".chars() {
        effects.extend(tap_char(&mut a, c));
    }
    assert_eq!(effects, vec![]);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(panes.iter().all(|p| composer(&a, *p).is_empty()));
    // A question that is open takes the digit.
    wait(1000);
    tap(&mut a, KeyCode::Tab);
    select(&mut a, 2);
    tap_char(&mut a, 'm');
    assert!(prompt(&a).unwrap().starts_with("move #2"));
    tap_char(&mut a, '1');
    assert_eq!(prompt(&a), None);
    assert_eq!(selected(&a), Some(TaskId(2)), "not the start of a number");
    // A field takes its digits.
    tap_char(&mut a, 'r');
    tap_char(&mut a, '9');
    assert!(prompt(&a).unwrap().ends_with('9'));
    assert_eq!(selected(&a), Some(TaskId(2)));
}

#[test]
fn a_done_task_is_not_asked_about_in_the_middle_of_a_number() {
    let (mut a, _) = fourteen(BIG);
    select(&mut a, 5);
    tap_char(&mut a, 'm');
    let sent = super::tasks::the_save(&tap_char(&mut a, '4'));
    tap_char(&mut a, '1');
    super::tasks::settled(&mut a, sent);
    assert_eq!(prompt(&a).as_deref(), Some("go to #1"));
    tap_char(&mut a, '2');
    assert_eq!(prompt(&a).as_deref(), Some("go to #12"));
    wait(1000);
    a.update(AppEvent::AnimTick);
    assert!(prompt(&a).unwrap().contains("#5"), "{:?}", prompt(&a));
}

#[test]
fn no_size_changes_a_shell_nor_panics_with_fourteen_agents() {
    let (mut a, _) = fourteen(BIG);
    open(&mut a, 12);
    let shells = |effects: &[Effect]| super::board_chat::resizes(effects);
    for keys in ["z", "h", "z", "z"] {
        let effects = prefixed(&mut a, keys);
        assert_eq!(shells(&effects), 0, "{keys}");
    }
    for cols in [1, 28, 60, 101, 102, 194] {
        for rows in [1, 2, 3, 8, 11, 16, 24, 35] {
            a.update(AppEvent::Resize { cols, rows });
            screen(&a, (cols, rows));
            prefixed(&mut a, "h");
            type_in(&mut a, "14");
            tap(&mut a, KeyCode::PageUp);
            screen(&a, (cols, rows));
            tap(&mut a, KeyCode::Enter);
            prefixed(&mut a, "z");
        }
    }
}

#[test]
fn fourteen_agents_at_every_size() {
    for (cols, rows) in [BIG, (80, 24)] {
        let (mut a, _) = fourteen((cols, rows));
        let shot = |a: &App, name: &str| {
            let (lines, _) = super::board_chat::drawn(a, (cols, rows));
            insta::assert_snapshot!(format!("fourteen_{name}_{cols}x{rows}"), lines.join("\n"));
        };
        type_in(&mut a, "12");
        shot(&a, "number");
        tap(&mut a, KeyCode::Enter);
        shot(&a, "keys");
        prefixed(&mut a, "z");
        shot(&a, "whole");
    }
}

// ---- writing to a tile that was out of view -----------------------------------

/// The tiles in focus with the one of #11 picked and scrolled out of view.
fn away_from_11(size: (u16, u16)) -> (App, Vec<PaneId>) {
    let (mut a, panes) = fourteen(size);
    let asks = chat_mut(&mut a, panes[10]).approvals_mut();
    let id = asks.pending().unwrap().id();
    asks.withdraw(id);
    tap(&mut a, KeyCode::Tab);
    type_in(&mut a, "11");
    wait(1000);
    for _ in 0..2 {
        tap(&mut a, KeyCode::PageUp);
    }
    assert!(!in_view(&a, size).contains(&11));
    (a, panes)
}

#[test]
fn a_line_to_an_agent_opens_with_its_tile_in_view() {
    let (mut a, _) = away_from_11(BIG);
    tap_char(&mut a, 'i');
    assert!(prompt(&a).unwrap().starts_with("to #11: "));
    assert!(in_view(&a, BIG).contains(&11));
}

#[test]
fn a_line_to_an_agent_keeps_its_tile_in_view() {
    let (mut a, panes) = away_from_11(BIG);
    tap_char(&mut a, 'i');
    tap_char(&mut a, 'x');
    for down in [false, false, false] {
        wheel(&mut a, down, (150, 10));
        assert!(in_view(&a, BIG).contains(&11));
        assert_eq!(notice(&a), "tasks: the tile you write to stays in view");
    }
    for size in [(80, 24), (120, 40), BIG] {
        a.update(AppEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
        assert!(in_view(&a, size).contains(&11), "{size:?}");
    }
    // Agents that end above it, and one that starts.
    for pane in &panes[..4] {
        a.remove_pane(*pane);
        a.update(AppEvent::AnimTick);
        assert!(in_view(&a, BIG).contains(&11));
    }
    let late = a.task_links[&task_key(14)].clone();
    a.task_links.insert(task_key(1), late);
    a.update(AppEvent::AnimTick);
    assert!(in_view(&a, BIG).contains(&11));
    assert_eq!(prompt(&a).as_deref(), Some("to #11: x"));
    // Its own agent ends: nothing is sent to another one.
    a.remove_pane(panes[10]);
    a.update(AppEvent::AnimTick);
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert!(notice(&a).contains("ended") || notice(&a).contains("gone"));
    assert!(panes[11..].iter().all(|p| composer(&a, *p).is_empty()));
}

#[test]
fn no_line_opens_nor_is_sent_to_a_tile_there_is_no_room_for() {
    let resize = |a: &mut App, (cols, rows)| {
        a.update(AppEvent::Resize { cols, rows });
    };
    let (mut a, panes) = away_from_11(BIG);
    resize(&mut a, (40, 12));
    tap_char(&mut a, 'i');
    let no_room = "tasks: there is no room to show that agent; make the terminal larger";
    assert_eq!((prompt(&a), notice(&a).as_str()), (None, no_room));
    tap_char(&mut a, 'h');
    assert_eq!(notice(&a), no_room, "nor the line of `h`");
    // It gets small with the line open: the text waits and is not sent.
    resize(&mut a, BIG);
    tap_char(&mut a, 'i');
    type_in(&mut a, "hello");
    resize(&mut a, (40, 12));
    assert_eq!(tap(&mut a, KeyCode::Enter), vec![]);
    assert_eq!(notice(&a), no_room);
    assert!(prompt(&a).unwrap().ends_with("hello"));
    assert!(composer(&a, panes[10]).is_empty());
    resize(&mut a, BIG);
    assert!(in_view(&a, BIG).contains(&11));
    tap(&mut a, KeyCode::Enter);
    assert_ne!(notice(&a), no_room, "the chat decides again");
}

// ---- edges --------------------------------------------------------------------

#[test]
fn a_key_after_a_number_without_a_task_still_does_its_work() {
    let mut store = store(&["a", "b"]);
    store.tasks[1].id = TaskId(123);
    store.next_id = 124;
    let mut a = board_on(ready(BIG.0, BIG.1), store);
    type_in(&mut a, "12");
    assert_eq!(prompt(&a).as_deref(), Some("go to #12"));
    assert_eq!(selected(&a), Some(TaskId(1)));
    tap_char(&mut a, 'j');
    assert_eq!(selected(&a), Some(TaskId(123)), "the arrow moved");
    assert_eq!(prompt(&a), None);
    assert_eq!(notice(&a), "tasks: no task #12");
}

#[test]
fn a_held_digit_is_one_digit() {
    let (mut a, _) = fourteen(BIG);
    tap_char(&mut a, '1');
    for _ in 0..5 {
        wait(30);
        a.update(key('1'));
    }
    assert_eq!(prompt(&a).as_deref(), Some("go to #1"));
    assert_eq!(selected(&a), Some(TaskId(1)));
}

#[test]
fn the_wheel_does_nothing_with_the_mouse_off() {
    let (mut a, _) = fourteen(BIG);
    a.config.mouse = false;
    wheel(&mut a, true, (150, 10));
    assert_eq!(in_view(&a, BIG)[0], 1);
    wheel(&mut a, false, (150, 10));
    assert_eq!(notice(&a), "");
}

#[test]
fn a_scrolled_grid_comes_back_for_an_agent_that_goes_or_an_arrow_at_the_end() {
    let (mut a, panes) = fourteen(BIG);
    tap(&mut a, KeyCode::PageDown);
    assert!(!in_view(&a, BIG).contains(&1));
    // Not the one that is drawn: the grid keeps its size.
    let grid = a.board_split().unwrap().at.parts.grid;
    a.remove_pane(panes[12]);
    a.update(AppEvent::AnimTick);
    assert_eq!(a.board_split().unwrap().at.parts.grid, grid);
    assert!(in_view(&a, BIG).contains(&1), "an agent went");
    let (mut a, _) = fourteen(BIG);
    select(&mut a, 14);
    for _ in 0..2 {
        tap(&mut a, KeyCode::PageUp);
    }
    assert!(!in_view(&a, BIG).contains(&14));
    tap_char(&mut a, 'j');
    assert_eq!(selected(&a), Some(TaskId(14)));
    assert!(in_view(&a, BIG).contains(&14), "nothing below to go to");
    // The same with the tiles in focus.
    pick_last(&mut a);
    for _ in 0..2 {
        tap(&mut a, KeyCode::PageUp);
    }
    assert!(!in_view(&a, BIG).contains(&14));
    tap(&mut a, KeyCode::Down);
    assert!(in_view(&a, BIG).contains(&14), "nor below the last tile");
}

#[test]
fn a_number_or_tab_takes_a_scrolled_grid_back() {
    let (mut a, _) = fourteen(BIG);
    select(&mut a, 2);
    tap(&mut a, KeyCode::PageDown);
    assert!(!in_view(&a, BIG).contains(&2));
    tap_char(&mut a, '2');
    assert!(in_view(&a, BIG).contains(&2), "#2 was selected already");
    wait(1000);
    // The tile that Tab picks again is the one of the selected task.
    select(&mut a, 1);
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::PageDown);
    assert!(!in_view(&a, BIG).contains(&1));
    tap(&mut a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused());
    let picked = a.board().unwrap().selected_tile();
    assert_eq!(picked, Some(a.board_tiles()[0].key));
    assert!(in_view(&a, BIG).contains(&1));
}

#[test]
fn a_number_without_an_agent_gives_the_focus_to_the_list() {
    let (mut a, panes) = fourteen(BIG);
    a.remove_pane(panes[2]);
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, '3');
    assert_eq!(selected(&a), Some(TaskId(3)));
    assert!(!a.board().unwrap().tiles_focused());
    tap(&mut a, KeyCode::Enter);
    assert!(prompt(&a).unwrap().contains("#3"), "{:?}", prompt(&a));
    assert_eq!(a.input(), InputMode::Tasks, "no other agent opened");
}

#[test]
fn a_digit_between_two_esc_keeps_the_board_open() {
    let (mut a, _) = fourteen(BIG);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(notice(&a), "Esc again closes the board");
    tap_char(&mut a, '2');
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_some(), "the digit was another thing");
    assert_eq!(notice(&a), "Esc again closes the board");
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_none());
}

#[test]
fn the_row_of_who_needs_the_user_is_bold_and_its_separators_are_not() {
    let (mut a, panes) = fourteen(BIG);
    ask_drive(&mut a, panes[2]);
    open(&mut a, 1);
    prefixed(&mut a, "z");
    let mut terminal = Terminal::new(TestBackend::new(BIG.0, BIG.1)).unwrap();
    terminal
        .draw(|f| crate::ui::render(f, &a, &LazaroboxTheme::default()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let row = (0..BIG.1)
        .find(|y| {
            let text: String = (0..BIG.0).map(|x| buf[(x, *y)].symbol()).collect();
            text.contains("! #3 · ! #11")
        })
        .unwrap_or_else(|| panic!("{:#?}", screen(&a, BIG)));
    let bold = |s: &str| {
        let at = (0..BIG.0).find(|x| buf[(*x, row)].symbol() == s).unwrap();
        buf[(at, row)].modifier.contains(Modifier::BOLD)
    };
    assert!(bold("!"));
    assert!(!bold("·"));
}

#[test]
fn tab_picks_the_tile_of_the_selected_task_and_not_the_last_one() {
    let (mut a, panes) = fourteen(BIG);
    for (number, at) in [("12", 11), ("4", 3)] {
        type_in(&mut a, number);
        tap(&mut a, KeyCode::Tab);
        assert_eq!(
            a.tasks.as_ref().unwrap().tile,
            Some(AgentKey::Chat(panes[at]))
        );
        tap_char(&mut a, 'i');
        assert_eq!(prompt(&a).unwrap(), format!("to #{number}: "));
        tap(&mut a, KeyCode::Esc);
        tap(&mut a, KeyCode::Tab);
        wait(1_100);
    }
}
