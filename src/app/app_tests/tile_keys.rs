//! With a tile picked, a key about a task is about that agent's task.

use super::board_chat::board_on;
use super::chat_live::{chat_id, ready_app};
use super::tasks::{selected, store};
use super::tile_input::{notice, prompt, tap};
use super::*;
use crate::core::tasks::{TaskId, launch::Link};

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
