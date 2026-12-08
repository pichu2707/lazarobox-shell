//! Chat guardrails (#911, S2): a conversation that starts over also starts its
//! vault of personal data placeholders over.

use super::chat_history::{chat_id, chat_of, conversation, listing, resumed, systems};
use super::*;

const CLEARED: &str = "personal data placeholders cleared for this conversation";

fn resets(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| **e == Effect::ResetGuard(chat_id()))
        .count()
}

#[test]
fn a_new_conversation_resets_the_guard_of_its_pane() {
    let mut a = listing();
    let effects = a.update(key('n'));
    assert_eq!(resets(&effects), 1, "{effects:?}");
}

#[test]
fn a_resumed_conversation_resets_the_guard_of_its_pane() {
    let mut a = listing();
    let effects = a.update_settled(resumed(chat_id(), 30, "programmer"));
    assert_eq!(resets(&effects), 1, "{effects:?}");
}

#[test]
fn a_resume_that_is_refused_resets_nothing() {
    let mut a = listing();
    // The pane no longer shows its list: the reply is stale.
    a.update(key('n'));
    let effects = a.update_settled(resumed(chat_id(), 30, "programmer"));
    assert_eq!(resets(&effects), 0, "{effects:?}");
}

#[test]
fn closing_a_chat_pane_drops_its_guard() {
    let a = conversation();
    let effects = a.stop_effect(chat_id());
    assert!(
        effects.contains(&Effect::DropGuard(chat_id())),
        "{effects:?}"
    );
    assert_eq!(resets(&effects), 0);
}

#[test]
fn the_pane_says_so_only_when_the_vault_held_values() {
    let mut a = conversation();
    a.update(AppEvent::GuardReset(chat_id()));
    assert_eq!(
        systems(chat_of(&a))
            .iter()
            .filter(|l| *l == CLEARED)
            .count(),
        1
    );
    // A pane that is gone (closed) has nothing to tell.
    let effects = a.update(AppEvent::GuardReset(PaneId::for_test(9)));
    assert!(effects.is_empty());
}
