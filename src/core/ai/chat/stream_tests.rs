use super::engine::{ChatError, Finish};
use super::state_tests::{SYSTEM, chat, ready, sent, systems, texts};
use super::*;

fn delta(text: &str) -> StreamEvent {
    StreamEvent::Delta(text.into())
}

#[test]
fn a_send_while_streaming_is_refused_with_a_system_line() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    assert_eq!(state.send("two", &ready(), SYSTEM), SendOutcome::Refused);
    assert_eq!(systems(&state), [BUSY]);
    assert_eq!(state.turn(), turn);
    state.apply(turn, delta("Hel"));
    assert_eq!(state.send("two", &ready(), SYSTEM), SendOutcome::Refused);
    assert_eq!(state.messages().count(), 2);
    assert_eq!(state.phase(), Phase::Streaming);
}
#[test]
fn waiting_text_follows_the_first_byte_and_the_slow_event() {
    let mut state = chat();
    assert_eq!(state.waiting_text().as_deref(), None);
    let (turn, _) = sent(&mut state, "hi");
    assert_eq!(
        state.waiting_text().as_deref(),
        Some("waiting for the model…")
    );
    state.apply(turn, StreamEvent::Slow);
    assert_eq!(
        state.waiting_text().as_deref(),
        Some("still waiting for the model…")
    );
    state.apply(turn, delta("a"));
    assert_eq!(state.waiting_text().as_deref(), None);
}
#[test]
fn slow_after_the_first_byte_or_when_idle_is_ignored() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("a"));
    state.apply(turn, StreamEvent::Slow);
    assert_eq!(state.phase(), Phase::Streaming);
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    state.apply(turn, StreamEvent::Slow);
    assert_eq!(state.phase(), Phase::Idle);
}
#[test]
fn deltas_build_the_answer_in_order_and_done_finishes_it() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    assert_eq!(state.apply(turn, delta("Hel")), Follow::Nothing);
    assert_eq!(state.apply(turn, delta("lo")), Follow::Nothing);
    assert_eq!(state.phase(), Phase::Streaming);
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert_eq!(
        texts(&state)[1],
        (Role::Assistant, "Hello".into(), MsgStatus::Complete)
    );
    assert_eq!(state.phase(), Phase::Idle);
    assert_eq!(state.waiting_text().as_deref(), None);
    assert!(systems(&state).is_empty());
}
#[test]
fn a_length_finish_is_still_complete() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("abc"));
    state.apply(turn, StreamEvent::Done(Finish::Length));
    assert_eq!(texts(&state)[1].2, MsgStatus::Complete);
}
#[test]
fn an_error_keeps_the_partial_text_and_adds_a_system_line() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("Hel"));
    let error = StreamEvent::Error(ChatError::Failed("connection reset".into()));
    assert_eq!(state.apply(turn, error), Follow::Nothing);
    assert_eq!(
        texts(&state)[1],
        (Role::Assistant, "Hel".into(), MsgStatus::Error)
    );
    assert_eq!(systems(&state), ["connection reset"]);
    assert_eq!(state.phase(), Phase::Idle);
    assert!(matches!(
        state.send("again", &ready(), SYSTEM),
        SendOutcome::Sent { .. }
    ));
}
#[test]
fn an_error_before_any_text_leaves_no_empty_message() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, StreamEvent::Error(ChatError::Failed("boom".into())));
    assert_eq!(texts(&state).len(), 1);
    assert_eq!(systems(&state), ["boom"]);
    assert_eq!(state.phase(), Phase::Idle);
}
#[test]
fn a_jail_error_says_the_cli_never_ran() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, StreamEvent::Error(ChatError::Jail(String::new())));
    assert_eq!(texts(&state).len(), 1, "no empty assistant message");
    assert_eq!(systems(&state), [JAIL_ERROR]);
    assert_eq!(state.phase(), Phase::Idle);

    // Same line after text, which stays and is marked as an error.
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("part"));
    state.apply(turn, StreamEvent::Error(ChatError::Jail(String::new())));
    assert_eq!(
        texts(&state)[1],
        (Role::Assistant, "part".into(), MsgStatus::Error)
    );
    assert_eq!(systems(&state), [JAIL_ERROR]);
}
#[test]
fn a_jail_error_appends_its_reason() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let reason = "/usr/local is too broad to share with the CLI";
    state.apply(turn, StreamEvent::Error(ChatError::Jail(reason.into())));
    assert_eq!(systems(&state), [format!("{JAIL_ERROR}: {reason}")]);
}
#[test]
fn a_cut_stream_keeps_the_text_and_says_interrupted() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("Hel"));
    state.apply(turn, StreamEvent::Error(ChatError::Interrupted));
    assert_eq!(
        texts(&state)[1],
        (Role::Assistant, "Hel".into(), MsgStatus::Interrupted)
    );
    assert_eq!(systems(&state), ["stream interrupted"]);
    assert_eq!(state.phase(), Phase::Idle);
}
#[test]
fn late_events_of_a_finished_turn_are_dropped() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("ok"));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let before = state.clone();
    for event in [
        delta("late"),
        StreamEvent::Done(Finish::Stop),
        StreamEvent::Error(ChatError::Failed("late".into())),
    ] {
        assert_eq!(state.apply(turn, event), Follow::Nothing);
    }
    assert_eq!(state, before);
}
#[test]
fn events_of_another_turn_are_dropped() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let before = state.clone();
    state.apply(turn + 1, delta("x"));
    state.apply(turn.wrapping_sub(1), delta("x"));
    assert_eq!(state, before);
}
#[test]
fn cancel_keeps_the_partial_answer_as_cancelled() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("Hel"));
    assert_eq!(state.cancel(), Follow::CancelEngine);
    assert_eq!(
        texts(&state)[1],
        (Role::Assistant, "Hel".into(), MsgStatus::Cancelled)
    );
    assert_eq!(state.phase(), Phase::Idle);
    assert!(state.turn() > turn);
}
#[test]
fn late_events_of_a_cancelled_turn_are_dropped() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("Hel"));
    state.cancel();
    let before = state.clone();
    for event in [
        delta("lo"),
        StreamEvent::Done(Finish::Stop),
        StreamEvent::Error(ChatError::Failed("x".into())),
    ] {
        assert_eq!(state.apply(turn, event), Follow::Nothing);
    }
    assert_eq!(state, before);
}
#[test]
fn cancel_while_waiting_leaves_no_empty_message() {
    let mut state = chat();
    sent(&mut state, "hi");
    assert_eq!(state.cancel(), Follow::CancelEngine);
    assert_eq!(texts(&state).len(), 1);
    assert_eq!(state.phase(), Phase::Idle);
    assert_eq!(state.waiting_text().as_deref(), None);
}
#[test]
fn cancel_when_idle_is_a_no_op() {
    let mut state = chat();
    let before = state.clone();
    assert_eq!(state.cancel(), Follow::Nothing);
    assert_eq!(state, before);
}
#[test]
fn the_answer_is_cut_at_one_mib_and_stored_truncated() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let chunk = "a".repeat(ANSWER_CAP - 10);
    assert_eq!(state.apply(turn, delta(&chunk)), Follow::Nothing);
    assert_eq!(
        state.apply(turn, delta(&"b".repeat(100))),
        Follow::CancelEngine
    );
    let answer = &texts(&state)[1];
    assert_eq!(answer.1.len(), ANSWER_CAP);
    assert!(answer.1.ends_with("bbbbbbbbbb"));
    assert_eq!(answer.2, MsgStatus::Truncated);
    assert_eq!(systems(&state), [TOO_LONG]);
    assert_eq!(state.phase(), Phase::Idle);
    let before = state.clone();
    state.apply(turn, delta("more"));
    assert_eq!(state, before);
}
#[test]
fn the_cap_never_splits_a_character() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta(&"a".repeat(ANSWER_CAP - 1)));
    assert_eq!(state.apply(turn, delta("é")), Follow::CancelEngine);
    let answer = &texts(&state)[1];
    assert_eq!(answer.1.len(), ANSWER_CAP - 1);
    assert_eq!(answer.2, MsgStatus::Truncated);
}
#[test]
fn a_truncated_error_from_the_adapter_is_stored_truncated() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, delta("abc"));
    state.apply(turn, StreamEvent::Error(ChatError::Truncated));
    assert_eq!(texts(&state)[1].2, MsgStatus::Truncated);
    assert_eq!(systems(&state), [TOO_LONG]);
}
#[test]
fn system_lines_never_reach_the_history() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    state.apply(turn, delta("partial"));
    state.apply(turn, StreamEvent::Error(ChatError::Failed("boom".into())));
    let (_, request) = sent(&mut state, "two");
    let roles: Vec<_> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(roles, ["one", "partial", "two"]);
}
#[test]
fn a_done_with_no_text_says_the_model_sent_no_answer() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    assert_eq!(
        state.apply(turn, StreamEvent::Done(Finish::Stop)),
        Follow::Nothing
    );
    assert_eq!(texts(&state).len(), 1, "no empty assistant message");
    assert_eq!(systems(&state), ["the model sent no answer"]);
    assert_eq!(state.phase(), Phase::Idle);
}
#[test]
fn a_user_message_that_got_an_error_before_any_text_is_not_sent_again() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "first");
    state.apply(turn, StreamEvent::Error(ChatError::Failed("boom".into())));
    let (_, request) = sent(&mut state, "second");
    let sent_texts: Vec<_> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent_texts, ["second"]);
    assert_eq!(state.messages().count(), 2);
}
#[test]
fn a_partial_answer_still_counts_as_an_answer() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "first");
    state.apply(turn, delta("par"));
    state.cancel();
    let (_, request) = sent(&mut state, "second");
    let sent_texts: Vec<_> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent_texts, ["first", "par", "second"]);
}

/// Streams "one ", has a second send refused (BUSY lands after the answer)
/// and returns the turn.
fn streaming_with_a_refused_send(state: &mut ChatState) -> u64 {
    let (turn, _) = sent(state, "q");
    state.apply(turn, delta("one "));
    assert_eq!(state.send("again", &ready(), SYSTEM), SendOutcome::Refused);
    assert_eq!(systems(state), [BUSY]);
    turn
}

fn answer(state: &ChatState) -> (String, MsgStatus) {
    let (role, text, status) = texts(state).pop().expect("messages");
    assert_eq!(role, Role::Assistant);
    (text, status)
}

#[test]
fn deltas_after_a_refused_send_still_reach_the_answer() {
    let mut state = chat();
    let turn = streaming_with_a_refused_send(&mut state);
    state.apply(turn, delta("two"));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert_eq!(answer(&state), ("one two".into(), MsgStatus::Complete));
    assert_eq!(systems(&state), [BUSY], "the BUSY line stays visible");
}

#[test]
fn cancel_after_a_refused_send_marks_the_answer_cancelled() {
    let mut state = chat();
    streaming_with_a_refused_send(&mut state);
    assert_eq!(state.cancel(), Follow::CancelEngine);
    assert_eq!(answer(&state), ("one ".into(), MsgStatus::Cancelled));
}

#[test]
fn an_error_after_a_refused_send_keeps_the_partial_text_as_error() {
    let mut state = chat();
    let turn = streaming_with_a_refused_send(&mut state);
    state.apply(turn, StreamEvent::Error(ChatError::Failed("boom".into())));
    assert_eq!(answer(&state), ("one ".into(), MsgStatus::Error));
    assert!(systems(&state).contains(&"boom"));
}

#[test]
fn the_cap_after_a_refused_send_marks_the_answer_truncated() {
    let mut state = chat();
    let turn = streaming_with_a_refused_send(&mut state);
    let follow = state.apply(turn, delta(&"a".repeat(ANSWER_CAP)));
    assert_eq!(follow, Follow::CancelEngine);
    let (text, status) = answer(&state);
    assert_eq!(status, MsgStatus::Truncated);
    assert_eq!(text.len(), ANSWER_CAP);
    assert!(text.starts_with("one "));
}

// A note the turn took between tool rounds (chat-turn-input, PR2) ------------

fn note(text: &str) -> StreamEvent {
    StreamEvent::NoteTaken(text.into())
}

/// The role, text and status of each stored message, in store order.
fn stored(state: &ChatState) -> Vec<(Role, String, MsgStatus)> {
    state
        .outbox
        .iter()
        .map(|m| (m.role, m.text.clone(), m.status))
        .collect()
}

// Spec (chat-pane delta, Delivered between tool rounds).
#[test]
fn a_note_taken_while_streaming_goes_before_the_answer_and_leaves_the_queue() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "q");
    state.apply(turn, delta("Let me look. "));
    assert!(state.queue("use the staging db"));
    state.apply(turn, note("use the staging db"));
    assert!(state.queued().is_empty());
    // The answer goes on in the same entry, after the note.
    state.apply(turn, delta("Done."));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let user = |text: &str, status| (Role::User, text.to_owned(), status);
    let expected = [
        user("q", MsgStatus::Complete),
        user("use the staging db", MsgStatus::Note),
        (
            Role::Assistant,
            "Let me look. Done.".to_owned(),
            MsgStatus::Complete,
        ),
    ];
    assert_eq!(texts(&state), expected);
    // Stored before the answer.
    assert_eq!(stored(&state), expected);
}

#[test]
fn a_note_taken_before_any_answer_text_goes_last() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "q");
    state.queue("x");
    state.apply(turn, note("x"));
    assert_eq!(state.phase(), Phase::Waiting { slow: false });
    state.apply(turn, delta("ok"));
    assert_eq!(
        texts(&state),
        [
            (Role::User, "q".to_owned(), MsgStatus::Complete),
            (Role::User, "x".to_owned(), MsgStatus::Note),
            (Role::Assistant, "ok".to_owned(), MsgStatus::Complete),
        ]
    );
}

#[test]
fn a_note_removes_the_queued_texts_it_joins_and_nothing_else() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "q");
    for text in ["a", "b", "c"] {
        state.queue(text);
    }
    state.apply(turn, note("a\n\nb"));
    assert_eq!(state.queued(), ["c"]);
    // A text that is no prefix of the queue removes nothing.
    state.apply(turn, note("zzz"));
    assert_eq!(state.queued(), ["c"]);
}

// The snapshot of the queue the running turn may take: it changes only when
// the queue does, and is never for an idle pane.
#[test]
fn the_queue_snapshot_changes_with_the_queue_of_the_running_turn() {
    let mut state = chat();
    state.queue("early");
    assert_eq!(state.notes_changed(), None, "idle: no turn to take it");
    state.take_queued();
    let (turn, _) = sent(&mut state, "q");
    assert_eq!(state.notes_changed(), None);
    state.queue("a");
    assert_eq!(state.notes_changed(), Some((turn, Some("a".into()), 0)));
    assert_eq!(state.notes_changed(), None, "unchanged");
    state.queue("b");
    assert_eq!(
        state.notes_changed(),
        Some((turn, Some("a\n\nb".into()), 0))
    );
    state.pop_queued();
    assert_eq!(state.notes_changed(), Some((turn, Some("a".into()), 0)));
    state.pop_queued();
    assert_eq!(state.notes_changed(), Some((turn, None, 0)));
    assert_eq!(state.notes_changed(), None);
}

// Review finding R4-001: the snapshot says how many notes of the turn the app
// saw taken, so the loop strips only those it has not yet, never a text the
// user queued again on purpose.
#[test]
fn the_snapshot_counts_the_notes_the_app_saw_taken() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "q");
    state.queue("a");
    state.queue("b");
    assert_eq!(
        state.notes_changed(),
        Some((turn, Some("a\n\nb".into()), 0))
    );
    state.apply(turn, note("a"));
    assert_eq!(state.notes_changed(), Some((turn, Some("b".into()), 1)));
    // A note that matches no prefix still counts: the turn did take it.
    state.apply(turn, note("x"));
    assert_eq!(state.notes_changed(), Some((turn, Some("b".into()), 2)));
}
