//! `run_shell` may run a package change without asking when the user asked
//! for it in words they typed by key: only those reach the turn.

use super::chat_live::plain;
use super::github_grant::tools_app;
use super::*;
use crate::core::ai::chat::engine::{Finish, StreamEvent};

/// Presses `text` key by key, `gap` ms apart, from the time `ms`.
fn keys(a: &mut App, ms: &mut u64, gap: u64, text: &str) {
    for c in text.chars() {
        *ms += gap;
        at(a, *ms, key(c));
    }
}

/// The turn and its typed messages after an Enter `gap` ms later.
fn enter(a: &mut App, ms: &mut u64, gap: u64) -> (u64, Vec<String>) {
    *ms += gap;
    let effects = at(a, *ms, plain(KeyCode::Enter));
    let [.., Effect::ChatSend { turn, request, .. }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    (*turn, request.typed.clone())
}

fn end(a: &mut App, turn: u64) {
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
}

fn paste(a: &mut App, text: &str) {
    a.update(AppEvent::Paste(text.into()));
}

#[test]
fn a_message_typed_key_by_key_is_the_turn_s_typed_text() {
    let mut a = tools_app();
    let mut ms = 1000;
    keys(&mut a, &mut ms, 100, "npm install lodash");
    let (turn, typed) = enter(&mut a, &mut ms, 100);
    assert_eq!(typed, ["npm install lodash"]);
    // The next turn starts from nothing.
    end(&mut a, turn);
    paste(&mut a, "rm a");
    assert_eq!(enter(&mut a, &mut ms, 100).1, Vec::<String>::new());
}

#[test]
fn pasted_text_is_not_typed_even_beside_typed_text() {
    let mut a = tools_app();
    let mut ms = 1000;
    keys(&mut a, &mut ms, 100, "rm ");
    paste(&mut a, "a.txt");
    let (turn, typed) = enter(&mut a, &mut ms, 100);
    assert_eq!(typed, Vec::<String>::new());
    end(&mut a, turn);
    // An emptied message box starts over.
    paste(&mut a, "xy");
    for _ in 0..2 {
        ms += 100;
        at(&mut a, ms, plain(KeyCode::Backspace));
    }
    keys(&mut a, &mut ms, 100, "rm a.txt");
    assert_eq!(enter(&mut a, &mut ms, 100).1, ["rm a.txt"]);
}

// A terminal that does not mark a paste sends it as keys, all at once.
#[test]
fn keys_that_arrive_faster_than_a_hand_are_not_typed() {
    for (in_text, at_enter) in [(1, 100), (100, 1)] {
        NOW_MS.with(|n| n.set(0));
        let mut a = tools_app();
        let mut ms = 1000;
        keys(&mut a, &mut ms, in_text, "rm a.txt");
        let typed = enter(&mut a, &mut ms, at_enter).1;
        assert_eq!(typed, Vec::<String>::new(), "{in_text} {at_enter}");
    }
}

#[test]
fn a_queued_message_and_a_blocked_chat_carry_nothing_typed() {
    let mut a = tools_app();
    let mut ms = 1000;
    keys(&mut a, &mut ms, 100, "hi");
    let turn = enter(&mut a, &mut ms, 100).0;
    keys(&mut a, &mut ms, 100, "rm a.txt");
    ms += 100;
    at(&mut a, ms, plain(KeyCode::Enter));
    let effects = a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    let sent = effects.iter().find_map(|effect| match effect {
        Effect::ChatSend { turn, request, .. } => Some((*turn, request.typed.clone())),
        _ => None,
    });
    let (turn, typed) = sent.expect("the queued message goes");
    assert_eq!(typed, Vec::<String>::new());
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::GithubStarted));
    end(&mut a, turn);
    keys(&mut a, &mut ms, 100, "rm a.txt");
    assert_eq!(enter(&mut a, &mut ms, 100).1, Vec::<String>::new());
}

// What `run_shell` goes by in the next turn: the block, until the user lifts it.
#[test]
fn a_turn_is_told_whether_the_block_still_holds() {
    let mut a = tools_app();
    let mut ms = 1000;
    let mut next = |a: &mut App| {
        keys(a, &mut ms, 100, "hi");
        ms += 100;
        let effects = at(a, ms, plain(KeyCode::Enter));
        let [.., Effect::ChatSend { turn, request, .. }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        (*turn, request.shell_blocked)
    };
    let (turn, blocked) = next(&mut a);
    assert!(!blocked);
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::GithubStarted));
    end(&mut a, turn);
    let (turn, blocked) = next(&mut a);
    assert!(blocked);
    end(&mut a, turn);
    let chat = a
        .panes
        .get_mut(&id2())
        .and_then(PaneState::chat_mut)
        .unwrap();
    chat.set_approval_mode(crate::core::ai::config::ApprovalMode::Run);
    chat.lift_block();
    assert!(chat.block_lifted());
    assert!(!next(&mut a).1);
}

// `run_shell` is offered to a chat with Exec on where the jail runs commands,
// and to nobody else.
#[test]
fn a_chat_with_exec_on_and_a_jail_is_offered_the_shell_family() {
    use crate::core::ai::jail::{JailOff, JailSupport};
    use crate::core::ai::tools::registry::Family;

    let offered = |jail: JailSupport, exec: bool| {
        let mut a = tools_app().with_jail(jail);
        if exec {
            super::exec_grant::hold(&mut a);
        }
        let mut ms = 100_000;
        keys(&mut a, &mut ms, 100, "go");
        ms += 100;
        let effects = at(&mut a, ms, plain(KeyCode::Enter));
        let [.., Effect::ChatSend { request, .. }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        request.families.contains(Family::Shell)
    };
    assert!(offered(super::chat_live::working_jail(), true));
    assert!(!offered(super::chat_live::working_jail(), false));
    assert!(!offered(JailSupport::Unavailable(JailOff::NotProbed), true));
}
