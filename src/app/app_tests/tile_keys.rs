//! With a tile picked, a key about a task is about that agent's task.

use super::board_chat::board_on;
use super::chat_live::{chat_id, ready_app};
use super::tasks::{
    choose_chat, choose_row, close_board, first_output, land, launchable, probed, reopen, selected,
    spawns, store,
};
use super::tile_input::{notice, prompt, tap, tap_char};
use super::tiles::screen;
use super::*;
use crate::core::{
    ai::chat::folder::Verdict,
    tasks::{TaskId, launch::Link},
};

const TASK_KEYS: [char; 7] = ['d', 'r', 'm', 's', 'a', 'x', 'c'];
const NO_TASK: &str = "tasks: that chat has no task";

/// A board with tasks #1 and #2, the chat linked to `task` if any, its tile
/// picked with `Tab` and #1 selected in the list.
fn picked(task: Option<u32>) -> App {
    let mut a = ready_app();
    if let Some(id) = task {
        a.task_links
            .insert(task_key(id), vec![Link::Chat(chat_id())]);
    }
    let mut a = board_on(a, store(&["a", "b"]));
    tap(&mut a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused());
    assert_eq!(selected(&a), Some(TaskId(1)));
    a
}

fn press_key(a: &mut App, c: char) -> Vec<Effect> {
    a.notice = None;
    a.update_settled(key(c))
}

#[test]
fn a_task_key_on_a_tile_with_no_task_changes_nothing() {
    for c in TASK_KEYS.into_iter().chain(['b', 'h']) {
        let mut a = picked(None);
        let effects = press_key(&mut a, c);
        assert_eq!(effects, vec![], "{c}");
        assert_eq!(prompt(&a), None, "{c}");
        assert_eq!(selected(&a), Some(TaskId(1)), "{c}");
        let said = match c {
            'h' => "tasks: that agent was not launched for a task",
            _ => NO_TASK,
        };
        assert_eq!(notice(&a), said, "{c}");
    }
}

#[test]
fn a_task_key_on_a_tile_acts_on_the_task_of_its_agent() {
    for c in TASK_KEYS.into_iter().chain(['b']) {
        let mut a = picked(Some(2));
        press_key(&mut a, c);
        assert_eq!(selected(&a), Some(TaskId(2)), "{c}");
    }
    for (c, start) in [('d', "delete #2"), ('b', "#2 waits on"), ('r', "rename #2")] {
        let mut a = picked(Some(2));
        press_key(&mut a, c);
        let line = prompt(&a).unwrap_or_default();
        assert!(line.starts_with(start), "{c}: {line}");
    }
}

#[test]
fn a_task_key_on_a_tile_whose_task_was_deleted_changes_nothing() {
    for c in TASK_KEYS.into_iter().chain(['b', 'v']) {
        let mut a = picked(Some(900));
        let effects = press_key(&mut a, c);
        assert_eq!(effects, vec![], "{c}");
        assert_eq!(prompt(&a), None, "{c}");
        assert_eq!(notice(&a), "tasks: that task is gone", "{c}");
    }
}

#[test]
fn plus_still_creates_a_task_from_a_tile_with_no_task() {
    let mut a = picked(None);
    press_key(&mut a, '+');
    assert!(prompt(&a).is_some(), "{}", notice(&a));
}

/// A `claude` started on #1 that has spoken; the board is open again after.
fn claude(a: &mut App, ms: u64) -> PaneId {
    let mut effects = choose_row(a, 1, ms);
    if spawns(&effects).is_empty() {
        // The question about sharing the worktree with the one that runs.
        effects = super::tasks::at(a, ms + 3_000, key('y'));
    }
    let spawned = spawns(&effects);
    assert!(!spawned.is_empty(), "{:?} {:?}", prompt(a), notice(a));
    let pane = spawned[0].0;
    let effects = first_output(a, pane);
    land(a, &effects);
    // The board is opened from the first pane again, as the helpers answer it.
    if a.board().is_some() {
        close_board(a);
    }
    a.show_pane(PaneId::FIRST);
    reopen(a);
    pane
}

/// Two `claude` running on #1.
fn two_claudes() -> (App, PaneId, PaneId) {
    let mut a = launchable();
    let first = claude(&mut a, 1_000);
    let second = claude(&mut a, 20_000);
    (a, first, second)
}

fn pick(a: &mut App, pane: PaneId) {
    tap(a, KeyCode::Tab);
    for code in [KeyCode::Up, KeyCode::Down] {
        for _ in 0..4 {
            if a.board().unwrap().selected_tile().map(|k| k.pane()) == Some(pane) {
                return;
            }
            tap(a, code);
        }
    }
    panic!("no tile of {pane:?}");
}

fn closed(effects: &[Effect]) -> Vec<PaneId> {
    let pane = |e: &Effect| match e {
        Effect::ClosePane(pane) => Some(*pane),
        _ => None,
    };
    effects.iter().filter_map(pane).collect()
}

fn running(a: &App, pane: PaneId) -> bool {
    let links = a.task_links[&task_key(1)].iter();
    links
        .filter(|l| l.pane() == pane)
        .any(|l| matches!(l, Link::Term(t) if t.end.is_none()))
}

/// The tab and pane of `pane`, as its tile says it.
fn place(a: &App, pane: PaneId) -> String {
    let tiles = a.board_tiles();
    let tile = tiles.iter().find(|t| t.key.pane() == pane);
    tile.expect("a tile").place.clone()
}

fn question(a: &App, pane: PaneId) -> String {
    let at = place(a, pane);
    format!("stop #1's claude at {at}? y stops, any other key cancels")
}

#[test]
fn x_on_a_picked_tile_stops_that_agent_and_no_other() {
    for newest in [false, true] {
        let (mut a, first, second) = two_claudes();
        let (mine, other) = match newest {
            true => (second, first),
            false => (first, second),
        };
        pick(&mut a, mine);
        tap_char(&mut a, 'x');
        assert_eq!(prompt(&a), Some(question(&a, mine)));
        let effects = tap_char(&mut a, 'y');
        assert_eq!(closed(&effects), vec![mine]);
        assert!(!running(&a, mine) && running(&a, other));
    }
}

#[test]
fn x_from_the_list_names_the_newest_of_several() {
    let (mut a, first, second) = two_claudes();
    let asked = question(&a, second);
    tap_char(&mut a, 'x');
    assert_eq!(prompt(&a), Some(asked));
    assert_eq!(closed(&tap_char(&mut a, 'y')), vec![second]);
    assert!(running(&a, first));
}

#[test]
fn x_from_the_list_with_one_agent_asks_as_before() {
    let mut a = launchable();
    claude(&mut a, 1_000);
    tap_char(&mut a, 'x');
    let line = "stop #1's claude? y stops, any other key cancels";
    assert_eq!(prompt(&a).as_deref(), Some(line));
}

#[test]
fn x_on_a_chat_tile_leaves_the_terminal_agent_of_the_task() {
    let mut a = launchable();
    choose_chat(&mut a);
    let chat = a.focused();
    let effects = probed(&mut a, chat, Verdict::Concrete);
    land(&mut a, &effects);
    reopen(&mut a);
    let term = claude(&mut a, 20_000);
    pick(&mut a, chat);
    a.notice = None;
    tap_char(&mut a, 'x');
    assert_eq!(prompt(&a), None);
    assert_eq!(
        notice(&a),
        "tasks: stop a chat in its own pane; Enter opens it"
    );
    assert!(running(&a, term));
}

#[test]
fn x_on_the_tile_of_an_ended_agent_stops_no_other() {
    let (mut a, first, second) = two_claudes();
    a.update(AppEvent::Pty(first, PtyEvent::Exited));
    pick(&mut a, first);
    a.notice = None;
    tap_char(&mut a, 'x');
    assert_eq!(prompt(&a), None);
    assert_eq!(notice(&a), "tasks: no live agent to stop");
    assert!(running(&a, second));
}

#[test]
fn an_agent_that_goes_while_asked_about_closes_nothing() {
    let (mut a, first, second) = two_claudes();
    pick(&mut a, first);
    tap_char(&mut a, 'x');
    a.update(AppEvent::Pty(first, PtyEvent::Exited));
    let effects = tap_char(&mut a, 'y');
    assert_eq!(closed(&effects), vec![]);
    assert_eq!(
        notice(&a),
        "tasks: that agent has gone; nothing was stopped"
    );
    assert!(running(&a, second));
    assert!(a.pane(first).is_some());
}

/// The tile of a chat picked and then gone: with a `claude` left, or nothing.
fn gone_pick(another: bool) -> App {
    let (mut a, chat) = match another {
        false => (picked(None), chat_id()),
        true => {
            let mut a = launchable();
            choose_chat(&mut a);
            let chat = a.focused();
            let effects = probed(&mut a, chat, Verdict::Concrete);
            land(&mut a, &effects);
            reopen(&mut a);
            claude(&mut a, 20_000);
            pick(&mut a, chat);
            (a, chat)
        }
    };
    a.remove_pane(chat);
    a.notice = None;
    assert!(a.board().unwrap().tiles_focused());
    assert_eq!(a.board_tiles().len(), usize::from(another));
    a
}

#[test]
fn the_footer_of_a_gone_tile_offers_only_the_way_back() {
    for another in [true, false] {
        let a = gone_pick(another);
        let rows = screen(&a, (140, 30));
        let n = usize::from(another);
        let footer = format!("that tile is gone · {n} agents · {n} live · Tab tasks · Esc back");
        let same = |r: &String| r.trim_end_matches("supervise").trim() == footer;
        assert!(rows.iter().any(same), "{rows:#?}");
    }
}

#[test]
fn the_loadout_key_on_a_gone_tile_says_that_it_is_gone() {
    for another in [true, false] {
        let mut a = gone_pick(another);
        tap_char(&mut a, 'l');
        let said = notice(&a);
        assert!(said.starts_with("tasks: that tile is gone"), "{said}");
    }
}
