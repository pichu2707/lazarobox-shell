//! Text sent while a turn runs waits in a queue (chat-turn-input, PR1): it is
//! drawn as `queued`, Up takes it back, Esc returns it to the composer and the
//! turn end sends it.

use super::{
    chat_live::{
        ask, chat_id, chat_of, composer, ctrl, delta, finish, plain, ready_app, type_text,
    },
    *,
};
use crate::app::chat::{QUEUE_FULL, QUEUE_KEPT};
use crate::core::ai::chat::{
    ChatState,
    engine::{ChatError, StreamEvent},
    transcript::LineKind,
};

/// A chat whose first message `hi` is in flight.
fn streaming() -> (App, u64) {
    let mut a = ready_app();
    let turn = match ask(&mut a, "hi").as_slice() {
        [Effect::ChatSend { turn, .. }] => *turn,
        other => panic!("expected one ChatSend, got {other:?}"),
    };
    (a, turn)
}

fn queued(a: &App) -> Vec<String> {
    chat_of(a).queued().to_vec()
}

/// The user texts the engine gets in a ChatSend, in order.
fn sent_user_texts(effects: &[Effect]) -> Vec<String> {
    let sends: Vec<_> = effects
        .iter()
        .filter_map(|e| match e {
            Effect::ChatSend { request, .. } => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(sends.len(), 1, "one ChatSend: {effects:?}");
    sends[0]
        .messages
        .iter()
        .filter(|m| m.role == crate::core::ai::chat::engine::Role::User)
        .map(|m| m.content.clone())
        .collect()
}

fn no_send(effects: &[Effect]) -> bool {
    !effects
        .iter()
        .any(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }))
}

// Spec (chat-pane delta, Send while streaming is queued).
#[test]
fn a_send_while_streaming_is_queued() {
    let (mut a, _) = streaming();
    type_text(&mut a, "next");
    let effects = a.update(plain(KeyCode::Enter));
    assert!(no_send(&effects), "{effects:?}");
    assert_eq!(composer(&a), "");
    assert_eq!(queued(&a), vec!["next".to_owned()]);
    // Not a user message yet: only `hi` is in the conversation.
    let users: Vec<_> = chat_of(&a)
        .messages()
        .filter(|m| m.role == crate::core::ai::chat::engine::Role::User)
        .map(|m| m.text.clone())
        .collect();
    assert_eq!(users, vec!["hi".to_owned()]);
    // No refusal line either.
    assert!(
        !format!("{:?}", chat_of(&a).entries()).contains("still answering"),
        "{:?}",
        chat_of(&a).entries()
    );
}

#[test]
fn a_blank_send_while_streaming_queues_nothing() {
    let (mut a, _) = streaming();
    type_text(&mut a, "   ");
    a.update(plain(KeyCode::Enter));
    assert!(queued(&a).is_empty());
}

// Spec (chat-pane delta): the queued text is drawn as a `queued` line after
// the entries.
#[test]
fn a_queued_text_is_drawn_as_a_queued_line_after_the_entries() {
    let (mut a, _) = streaming();
    type_text(&mut a, "next");
    a.update(plain(KeyCode::Enter));
    let lines = chat_of(&a).lines(60);
    let last = lines
        .iter()
        .rposition(|l| l.kind == LineKind::Queued)
        .expect("a queued line");
    assert!(lines[last].text.contains("queued"), "{:?}", lines[last]);
    assert!(lines[last].text.contains("next"), "{:?}", lines[last]);
    let user = lines
        .iter()
        .position(|l| l.kind == LineKind::User)
        .expect("the user line");
    assert!(user < last);
}

// Spec (chat-pane delta, Delivered at turn end).
#[test]
fn the_turn_end_sends_the_queued_text_as_the_next_turn() {
    let (mut a, turn) = streaming();
    type_text(&mut a, "and in Spanish");
    a.update(plain(KeyCode::Enter));
    a.update(delta(turn, "Hello"));
    let effects = a.update(finish(turn));
    assert_eq!(
        sent_user_texts(&effects),
        vec!["hi".to_owned(), "and in Spanish".to_owned()]
    );
    assert!(queued(&a).is_empty());
    assert_eq!(
        chat_of(&a).messages().last().map(|m| m.text.as_str()),
        Some("and in Spanish")
    );
}

// Spec (chat-pane delta, Two queued texts go as one message).
#[test]
fn two_queued_texts_go_as_one_message() {
    let (mut a, turn) = streaming();
    for text in ["a", "b"] {
        type_text(&mut a, text);
        a.update(plain(KeyCode::Enter));
    }
    a.update(delta(turn, "x"));
    let effects = a.update(finish(turn));
    assert_eq!(
        sent_user_texts(&effects).last().map(String::as_str),
        Some("a\n\nb")
    );
}

#[test]
fn a_turn_that_failed_still_sends_the_queued_text() {
    let (mut a, turn) = streaming();
    type_text(&mut a, "retry");
    a.update(plain(KeyCode::Enter));
    let effects = a.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Error(ChatError::Failed("boom".into())),
    ));
    assert_eq!(
        sent_user_texts(&effects).last().map(String::as_str),
        Some("retry")
    );
}

#[test]
fn a_draft_typed_after_queueing_survives_the_delivery() {
    let (mut a, turn) = streaming();
    type_text(&mut a, "first");
    a.update(plain(KeyCode::Enter));
    type_text(&mut a, "draft");
    a.update(delta(turn, "x"));
    let effects = a.update(finish(turn));
    assert_eq!(
        sent_user_texts(&effects).last().map(String::as_str),
        Some("first")
    );
    assert_eq!(composer(&a), "draft");
}

// Spec (chat-pane delta, Up takes the newest queued text back).
#[test]
fn up_takes_the_newest_queued_text_back_into_an_empty_composer() {
    let (mut a, _) = streaming();
    for text in ["a", "b"] {
        type_text(&mut a, text);
        a.update(plain(KeyCode::Enter));
    }
    let effects = a.update(plain(KeyCode::Up));
    assert!(no_send(&effects), "{effects:?}");
    assert_eq!(composer(&a), "b");
    assert_eq!(queued(&a), vec!["a".to_owned()]);
    // The composer is not empty now: Up does nothing more.
    a.update(plain(KeyCode::Up));
    assert_eq!(composer(&a), "b");
    assert_eq!(queued(&a), vec!["a".to_owned()]);
}

#[test]
fn a_taken_back_text_cleared_from_the_composer_is_dropped() {
    let (mut a, turn) = streaming();
    type_text(&mut a, "oops");
    a.update(plain(KeyCode::Enter));
    a.update(plain(KeyCode::Up));
    a.update(ctrl('u'));
    assert!(queued(&a).is_empty());
    a.update(delta(turn, "x"));
    let effects = a.update(finish(turn));
    assert!(no_send(&effects), "{effects:?}");
}

#[test]
fn up_on_an_idle_chat_changes_nothing() {
    let mut a = ready_app();
    assert_eq!(a.update(plain(KeyCode::Up)), vec![]);
    assert_eq!(composer(&a), "");
    type_text(&mut a, "draft");
    a.update(plain(KeyCode::Up));
    assert_eq!(composer(&a), "draft");
}

// Spec (chat-pane delta, Esc returns the queue to the composer).
#[test]
fn esc_and_ctrl_c_return_the_queue_to_the_composer() {
    for cancel in [plain(KeyCode::Esc), ctrl('c')] {
        let (mut a, _) = streaming();
        type_text(&mut a, "later");
        a.update(plain(KeyCode::Enter));
        let effects = a.update(cancel.clone());
        assert_eq!(effects, vec![Effect::ChatCancel(chat_id())], "{cancel:?}");
        assert_eq!(composer(&a), "later", "{cancel:?}");
        assert!(queued(&a).is_empty(), "{cancel:?}");
    }
}

#[test]
fn esc_puts_the_queue_before_a_draft_in_the_composer() {
    let (mut a, _) = streaming();
    for text in ["a", "b"] {
        type_text(&mut a, text);
        a.update(plain(KeyCode::Enter));
    }
    type_text(&mut a, "c");
    a.update(plain(KeyCode::Esc));
    assert_eq!(composer(&a), "a\n\nb\n\nc");
}

// Existing behaviour the change shares code with: an idle send still goes at
// once and clears the composer.
#[test]
fn an_idle_send_still_goes_at_once() {
    let mut a = ready_app();
    let effects = ask(&mut a, "hello");
    assert_eq!(sent_user_texts(&effects), vec!["hello".to_owned()]);
    assert_eq!(composer(&a), "");
    assert!(queued(&a).is_empty());
}

// Existing behaviour: the state's own send still refuses while a turn runs,
// so internal senders (delegate ask, resume, typed run notes) never queue.
#[test]
fn the_state_send_still_refuses_while_streaming() {
    let (a, _) = streaming();
    let mut chat: ChatState = chat_of(&a).clone();
    let ready = crate::core::ai::chat::engine::Availability::Ready {
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
    };
    assert!(matches!(
        chat.send("internal", &ready, ""),
        crate::core::ai::chat::SendOutcome::Refused
    ));
    assert!(chat.queued().is_empty());
}

// Verifier B1: the queue never holds more than the composer can take back,
// so returning it never drops a character.
#[test]
fn a_queue_that_would_not_fit_the_message_box_refuses_and_keeps_the_text() {
    let (mut a, _) = streaming();
    a.update(AppEvent::Paste("a".repeat(5000)));
    a.update(plain(KeyCode::Enter));
    a.update(AppEvent::Paste("b".repeat(5000)));
    let effects = a.update(plain(KeyCode::Enter));
    assert!(no_send(&effects), "{effects:?}");
    assert_eq!(queued(&a), vec!["a".repeat(5000)]);
    assert_eq!(composer(&a), "b".repeat(5000), "the text stays");
    assert!(
        format!("{:?}", chat_of(&a).entries()).contains(QUEUE_FULL),
        "{:?}",
        chat_of(&a).entries()
    );
}

#[test]
fn esc_keeps_a_queue_that_does_not_fit_beside_the_draft() {
    let (mut a, _) = streaming();
    a.update(AppEvent::Paste("a".repeat(5000)));
    a.update(plain(KeyCode::Enter));
    a.update(AppEvent::Paste("d".repeat(5000)));
    a.update(plain(KeyCode::Esc));
    // Nothing is lost: the draft stays, the queue stays queued.
    assert_eq!(composer(&a), "d".repeat(5000));
    assert_eq!(queued(&a), vec!["a".repeat(5000)]);
    assert!(
        format!("{:?}", chat_of(&a).entries()).contains(QUEUE_KEPT),
        "{:?}",
        chat_of(&a).entries()
    );
    // Up with an empty box takes it back.
    a.update(ctrl('u'));
    a.update(plain(KeyCode::Up));
    assert_eq!(composer(&a), "a".repeat(5000));
    assert!(queued(&a).is_empty());
}

#[test]
fn esc_returns_a_queue_that_exactly_fits() {
    let (mut a, _) = streaming();
    for c in ["a", "b"] {
        a.update(AppEvent::Paste(c.repeat(3999)));
        a.update(plain(KeyCode::Enter));
    }
    a.update(plain(KeyCode::Esc));
    assert_eq!(composer(&a).chars().count(), 8000);
    assert!(queued(&a).is_empty());
}

// Delivery inside the turn, between tool rounds (chat-turn-input, PR2) -------

/// The queue snapshots in `effects`, as (turn, text).
fn snapshots(effects: &[Effect]) -> Vec<(u64, Option<String>)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::ChatNotes {
                pane, turn, text, ..
            } => {
                assert_eq!(*pane, chat_id());
                Some((*turn, text.clone()))
            }
            _ => None,
        })
        .collect()
}

fn note_taken(turn: u64, text: &str) -> AppEvent {
    AppEvent::Chat(chat_id(), turn, StreamEvent::NoteTaken(text.into()))
}

#[test]
fn queueing_while_a_turn_runs_hands_the_turn_the_whole_queue() {
    let (mut a, turn) = streaming();
    let effects = ask(&mut a, "a");
    assert_eq!(snapshots(&effects), [(turn, Some("a".into()))]);
    let effects = ask(&mut a, "b");
    assert_eq!(snapshots(&effects), [(turn, Some("a\n\nb".into()))]);
    // A refused or blank send changes nothing: no snapshot.
    assert!(snapshots(&ask(&mut a, "  ")).is_empty());
}

#[test]
fn up_hands_the_turn_what_is_left_of_the_queue() {
    let (mut a, turn) = streaming();
    ask(&mut a, "a");
    ask(&mut a, "b");
    let effects = a.update(plain(KeyCode::Up));
    assert_eq!(snapshots(&effects), [(turn, Some("a".into()))]);
    a.update(ctrl('u'));
    let effects = a.update(plain(KeyCode::Up));
    assert_eq!(snapshots(&effects), [(turn, None)]);
    // Up with nothing queued sends nothing.
    a.update(ctrl('u'));
    assert!(snapshots(&a.update(plain(KeyCode::Up))).is_empty());
}

// Spec (chat-pane delta, Delivered between tool rounds).
#[test]
fn a_taken_note_leaves_the_queue_and_shows_as_a_user_message_before_the_answer() {
    let (mut a, turn) = streaming();
    a.update(delta(turn, "Let me look. "));
    ask(&mut a, "use the staging db");
    let effects = a.update(note_taken(turn, "use the staging db"));
    assert!(queued(&a).is_empty());
    // The turn hears the queue is empty now.
    assert_eq!(snapshots(&effects), [(turn, None)]);
    let messages: Vec<_> = chat_of(&a)
        .messages()
        .map(|m| (m.role, m.text.clone(), m.status))
        .collect();
    use crate::core::ai::chat::{MsgStatus, engine::Role};
    assert_eq!(
        messages,
        [
            (Role::User, "hi".to_owned(), MsgStatus::Complete),
            (Role::User, "use the staging db".to_owned(), MsgStatus::Note),
            (
                Role::Assistant,
                "Let me look. ".to_owned(),
                MsgStatus::Complete
            ),
        ]
    );
    let lines = chat_of(&a).lines(60);
    assert!(!lines.iter().any(|l| l.kind == LineKind::Queued));
    let note = lines
        .iter()
        .position(|l| l.kind == LineKind::User && l.text.contains("use the staging db"))
        .expect("a user line");
    let answer = lines
        .iter()
        .position(|l| l.text.contains("Let me look"))
        .unwrap();
    assert!(note < answer);
    // The turn end sends nothing more: it was delivered once.
    let effects = a.update(finish(turn));
    assert!(no_send(&effects), "{effects:?}");
    assert!(snapshots(&effects).is_empty(), "{effects:?}");
}

#[test]
fn a_note_taken_from_part_of_the_queue_leaves_the_rest_for_the_turn_end() {
    let (mut a, turn) = streaming();
    ask(&mut a, "a");
    ask(&mut a, "b");
    let effects = a.update(note_taken(turn, "a"));
    assert_eq!(queued(&a), ["b".to_owned()]);
    assert_eq!(snapshots(&effects), [(turn, Some("b".into()))]);
    a.update(delta(turn, "ok"));
    let effects = a.update(finish(turn));
    assert_eq!(
        sent_user_texts(&effects),
        ["hi\n\na".to_owned(), "b".to_owned()]
    );
}

#[test]
fn a_taken_note_is_stored_before_the_answer() {
    use super::chat_history::{conversation, created, sent_turn, stores};
    use crate::core::ai::chat::store::StoreCmd;
    let mut a = conversation();
    let turn = sent_turn(&ask(&mut a, "q"));
    let mut effects = a.update(created(chat_id(), 7));
    effects.extend(a.update(delta(turn, "Hel")));
    ask(&mut a, "x");
    effects.extend(a.update(note_taken(turn, "x")));
    effects.extend(a.update(delta(turn, "lo")));
    effects.extend(a.update(finish(turn)));
    let saved: Vec<_> = stores(&effects)
        .into_iter()
        .filter_map(|c| match c {
            StoreCmd::Append { message, .. } => Some((message.text, message.status)),
            _ => None,
        })
        .collect();
    use crate::core::ai::chat::MsgStatus;
    assert_eq!(
        saved,
        [
            ("x".to_owned(), MsgStatus::Note),
            ("Hello".to_owned(), MsgStatus::Complete),
        ]
    );
}
