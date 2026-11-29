//! The held close of a run (acceptance-judges S4, J13): the pane says why,
//! Enter finishes anyway, Esc keeps the run open, and neither is mistaken for
//! the cancel.

use super::chat_live::{ask, chat_id, chat_of, ctrl, finish, plain, type_text};
use super::orchestra_run::{RUN, event, running};
use super::*;
use crate::core::ai::{chat::Entry, orchestra::event::OrchestraEvent};

const LINE: &str = "no tests ran \u{b7} Enter to finish anyway \u{b7} Esc to keep working";
const HINT: &str = "Enter finish anyway | Esc keep working";

/// A run whose turn ended and which the tests gap holds.
fn held() -> App {
    let (mut a, turn) = running();
    a.panes.get_mut(&chat_id()).unwrap().size.cols = 80;
    a.update(event(OrchestraEvent::CloseWait {
        run: RUN,
        text: LINE.to_owned(),
    }));
    a.update(finish(turn));
    a
}

/// `code` pressed a second after the last key, so it is never taken for a hold.
fn press(a: &mut App, code: KeyCode) -> Vec<Effect> {
    let later = NOW_MS.with(|n| n.get()) + 1000;
    NOW_MS.with(|n| n.set(later));
    a.update(plain(code))
}

fn systems(a: &App) -> Vec<String> {
    let lines = chat_of(a).entries().iter();
    lines
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

fn closes(effects: &[Effect]) -> bool {
    effects.contains(&Effect::OrchClose {
        pane: chat_id(),
        run: RUN,
    })
}

// The line is in the transcript as lazarobox wrote it, the run waits for the
// reply, and the footer names the two keys in ASCII.
#[test]
fn the_pane_shows_the_line_and_names_the_keys() {
    let a = held();
    assert!(systems(&a).iter().any(|l| l == LINE), "{:?}", systems(&a));
    assert_eq!(chat_of(&a).waiting_run(), Some(RUN));
    assert!(chat_of(&a).close_offer().is_some());
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(HINT));
    assert!(HINT.is_ascii());
}

#[test]
fn enter_asks_the_runtime_to_finish_and_spends_the_offer() {
    let mut a = held();
    let before = systems(&a).len();
    let effects = press(&mut a, KeyCode::Enter);
    assert_eq!(effects.len(), 1, "{effects:?}");
    assert!(closes(&effects), "{effects:?}");
    assert_eq!(systems(&a).len(), before, "no line of the app's own");
    assert!(chat_of(&a).close_offer().is_none());
    // A second Enter closes nothing twice.
    assert!(!closes(&press(&mut a, KeyCode::Enter)));
}

// Esc keeps the run: no cancel, no effect, the run still waits for the reply.
#[test]
fn esc_keeps_the_run_open_and_says_so_without_cancelling() {
    let mut a = held();
    let effects = press(&mut a, KeyCode::Esc);
    assert!(effects.is_empty(), "{effects:?}");
    assert!(chat_of(&a).close_offer().is_none());
    assert_eq!(chat_of(&a).orch_run(), Some(RUN));
    assert_eq!(chat_of(&a).waiting_run(), Some(RUN));
    let last = systems(&a).pop().unwrap_or_default();
    assert_eq!(
        last,
        "run kept open: the tests check runs again at the next close"
    );
    assert!(a.chat_guidance(chat_id()).is_none_or(|g| g != HINT));
}

// Only a fresh press on an empty composer answers it: a message being typed
// keeps its Enter.
#[test]
fn a_typed_message_keeps_its_enter() {
    let mut a = held();
    type_text(&mut a, "run the tests");
    let effects = press(&mut a, KeyCode::Enter);
    assert!(!closes(&effects), "{effects:?}");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::OrchestrateSend { .. })),
        "the reply attaches to the run: {effects:?}"
    );
    assert!(
        chat_of(&a).close_offer().is_none(),
        "the reply ends the offer"
    );
}

#[test]
fn a_held_key_does_not_answer() {
    let mut a = held();
    let held_enter = super::chat_live::repeat(KeyCode::Enter, KeyModifiers::NONE);
    assert!(!closes(&a.update(held_enter)));
    assert!(chat_of(&a).close_offer().is_some());
}

// The offer belongs to its run and ends with it: ended, closed, cancelled.
#[test]
fn the_offer_ends_with_its_run() {
    let mut ended = held();
    ended.update(event(OrchestraEvent::Ended { run: RUN }));
    assert!(chat_of(&ended).close_offer().is_none());
    assert!(!closes(&press(&mut ended, KeyCode::Enter)));

    let mut cancelled = held();
    let effects = cancelled.update(ctrl('c'));
    assert!(
        effects.contains(&Effect::ChatCancel(chat_id())),
        "{effects:?}"
    );
    assert!(chat_of(&cancelled).close_offer().is_none());

    let mut other = held();
    other.update(event(OrchestraEvent::CloseWait {
        run: crate::core::ai::orchestra::RunId(RUN.0 + 1),
        text: LINE.to_owned(),
    }));
    assert_eq!(chat_of(&other).close_offer().map(|o| o.run), Some(RUN));
}

// A new run does not inherit the old offer, and a plain message still starts one.
#[test]
fn without_an_offer_enter_and_esc_are_the_chats() {
    let (mut a, turn) = running();
    a.update(finish(turn));
    a.update(event(OrchestraEvent::Ended { run: RUN }));
    let effects = ask(&mut a, "again");
    assert!(!closes(&effects), "{effects:?}");
}
