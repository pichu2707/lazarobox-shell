//! Chat guardrails (#911, S2): a conversation that starts over also starts its
//! vault of personal data placeholders over.

use super::chat_history::{
    ask, chat_id, chat_of, conversation, created, delta, detection, finish, listed, listing,
    opened, prompt_for, resumed, rows, sent_turn, stores, systems,
};
use super::*;
use crate::core::ai::{
    chat::{engine::Role, store::StoreCmd},
    config::{Assignment, Task},
};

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

// S1: the app hands the store what the user typed and the restored answer; the
// masking happens only on the way to a cloud engine, so a row never holds a
// placeholder. (Passes at once: a regression guard over the write path.)
#[test]
fn a_cloud_conversation_stores_the_original_text_and_the_restored_answer() {
    let mut ai = AiConfig::default();
    ai.set(
        Task::Chat,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("gpt-oss:120b-cloud".into()),
        },
    );
    let mut det = detection();
    det.engines[0].models = vec!["gpt-oss:120b-cloud".to_owned()];
    let mut a = launched(120, 30).with_ai(ai).with_chat_history();
    a.update(AppEvent::EnginesDetected(det));
    press(&mut a, "c");
    a.update(prompt_for(chat_id()));
    listed(&mut a, chat_id(), rows());
    a.update(key('n'));
    let sent = ask(&mut a, "mail ana@example.com");
    let turn = sent_turn(&sent);
    let cmds = stores(&sent);
    let [StoreCmd::Create { first, .. }] = cmds.as_slice() else {
        panic!("expected one Create, got {sent:?}");
    };
    assert_eq!(
        (first.role, first.text.as_str()),
        (Role::User, "mail ana@example.com")
    );
    a.update(created(chat_id(), 5));
    // The runtime restored the answer before it reached the app.
    a.update(delta(chat_id(), turn, "done: ana@example.com"));
    let saved = stores(&a.update(finish(chat_id(), turn)));
    let [StoreCmd::Append { message, .. }] = saved.as_slice() else {
        panic!("expected one Append, got {saved:?}");
    };
    assert_eq!(message.text, "done: ana@example.com");
    assert!(!first.text.contains("[EMAIL_") && !message.text.contains("[EMAIL_"));
}
