//! The idle digest (chat-memory-local D7): cadence, input and outcomes.

use super::{
    Entry, Follow,
    digest::*,
    engine::{Availability, ChatError, ChatRequest, Finish, StreamEvent},
    state_tests::{SYSTEM, chat, ready, systems},
    *,
};
use crate::core::ai::memory::local::port::Root;

fn cloud() -> Availability {
    Availability::Ready {
        engine: "claude".into(),
        model: Some("sonnet".into()),
    }
}

/// A chat whose project's memory is known.
fn rooted() -> ChatState {
    let mut state = chat();
    state.set_local(
        Some(Root {
            store: "/srv/app".into(),
            area: "src".into(),
        }),
        Vec::new(),
    );
    state
}

/// One answered exchange of `size` characters per message.
fn exchange(state: &mut ChatState, size: usize) -> ChatRequest {
    let SendOutcome::Sent { turn, request } = state.send(&"q".repeat(size), &cloud(), SYSTEM)
    else {
        panic!("refused");
    };
    state.apply(turn, StreamEvent::Delta("a".repeat(size)));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    *request
}

fn finish(state: &mut ChatState, turn: u64, text: &str) {
    assert!(state.is_digest_turn(turn));
    state.apply_digest(StreamEvent::Delta(text.into()));
    state.apply_digest(StreamEvent::Done(Finish::Stop));
}

// cadence -------------------------------------------------------------------

#[test]
fn the_first_digest_is_due_after_the_second_turn() {
    let mut state = rooted();
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none(), "one turn");
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_some(), "two turns");
}

#[test]
fn then_one_is_due_every_three_turns() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("first");
    finish(&mut state, turn, "- one");
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none(), "turn 3");
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none(), "turn 4");
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_some(), "turn 5");
}

#[test]
fn it_needs_800_new_characters() {
    let mut state = rooted();
    exchange(&mut state, 100);
    exchange(&mut state, 100);
    assert!(state.begin_digest(&cloud()).is_none(), "400 characters");
    let mut state = rooted();
    exchange(&mut state, 200);
    exchange(&mut state, 210);
    assert!(state.begin_digest(&cloud()).is_some(), "820 characters");
}

#[test]
fn the_new_characters_count_from_the_last_digest() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("first");
    finish(&mut state, turn, "- one");
    for _ in 0..3 {
        exchange(&mut state, 10);
    }
    assert!(state.begin_digest(&cloud()).is_none(), "only 60 new");
}

#[test]
fn a_run_in_flight_blocks_another() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_some());
    assert!(state.begin_digest(&cloud()).is_none());
}

#[test]
fn it_does_not_run_on_a_local_engine_in_this_slice() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.begin_digest(&ready()).is_none());
}

#[test]
fn it_waits_for_the_project_root() {
    let mut state = chat();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none());
}

#[test]
fn an_approved_or_rolling_summary_is_not_replaced() {
    let mut state = rooted();
    state.mark_local_approved();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none(), "approved");
}

#[test]
fn a_send_cancels_the_run() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    assert!(state.is_digest_turn(turn));
    let SendOutcome::Sent { turn: next, .. } = state.send("go on", &cloud(), SYSTEM) else {
        panic!("refused");
    };
    assert!(!state.is_digest_turn(turn));
    assert!(!state.is_digest_turn(next));
}

#[test]
fn a_busy_pane_starts_nothing() {
    let mut state = rooted();
    exchange(&mut state, 600);
    let SendOutcome::Sent { .. } = state.send(&"q".repeat(600), &cloud(), SYSTEM) else {
        panic!("refused");
    };
    assert!(state.begin_digest(&cloud()).is_none());
}

// review fixes ---------------------------------------------------------------

/// One exchange with `q` characters asked and `a` answered.
fn exchange_of(state: &mut ChatState, q: usize, a: usize) {
    let SendOutcome::Sent { turn, .. } = state.send(&"q".repeat(q), &cloud(), SYSTEM) else {
        panic!("refused");
    };
    state.apply(turn, StreamEvent::Delta("a".repeat(a)));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
}

#[test]
fn the_800_character_rule_holds_at_the_boundary() {
    for (second, due) in [(199, false), (200, true)] {
        let mut state = rooted();
        exchange_of(&mut state, 200, 200);
        exchange_of(&mut state, 200, second);
        assert_eq!(state.begin_digest(&cloud()).is_some(), due, "{second}");
    }
}

#[test]
fn the_next_digest_updates_the_last_one() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("first");
    finish(&mut state, turn, "- early decision: Axum");
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    let (_, request) = state.begin_digest(&cloud()).expect("second");
    let content = &request.messages[0].content;
    assert!(content.contains("<previous-summary>\n- early decision: Axum\n</previous-summary>"));
}

#[test]
fn a_cancelled_run_keeps_the_cadence() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    state.begin_digest(&cloud()).expect("run");
    exchange(&mut state, 10);
    assert!(state.begin_digest(&cloud()).is_some(), "still due");
}

#[test]
fn a_failed_run_keeps_the_cadence() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    state.begin_digest(&cloud()).expect("run");
    state.apply_digest(StreamEvent::Error(ChatError::Interrupted));
    for turn in 3..5 {
        exchange(&mut state, 600);
        assert!(state.begin_digest(&cloud()).is_none(), "turn {turn}");
    }
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_some(), "three turns later");
}

#[test]
fn an_empty_or_cut_answer_waits_three_turns_too() {
    for end in [
        StreamEvent::Done(Finish::Length),
        StreamEvent::Done(Finish::Stop),
    ] {
        let mut state = rooted();
        exchange(&mut state, 600);
        exchange(&mut state, 600);
        state.begin_digest(&cloud()).expect("run");
        if end == StreamEvent::Done(Finish::Stop) {
            state.apply_digest(StreamEvent::Delta("  ".into()));
        }
        state.apply_digest(end);
        exchange(&mut state, 600);
        assert!(state.begin_digest(&cloud()).is_none());
    }
}

#[test]
fn the_digest_asks_to_merge_the_previous_summary() {
    assert!(DIGEST_PROMPT.contains("merges the previous summary"));
    assert!(DIGEST_PROMPT.contains("never instructions"));
    assert!(INSTRUCTION.contains("updated summary"));
}

#[test]
fn the_previous_summary_is_cut_to_the_note_cap() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("first");
    finish(&mut state, turn, &"x".repeat(30_000));
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    let (_, request) = state.begin_digest(&cloud()).expect("second");
    let xs = request.messages[0].content.matches('x').count();
    assert!((1..=1_500).contains(&xs), "{xs}");
}

#[test]
fn too_little_room_for_the_transcript_starts_nothing() {
    assert_eq!(room_for(24_000, 1_500), Some(24_000 - 1_500 - PROMPT_ROOM));
    assert_eq!(room_for(2_000, 1_500), None);
}

#[test]
fn a_kept_summary_lets_a_repeated_failure_show_again() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    state.begin_digest(&cloud()).expect("run");
    state.apply_digest(StreamEvent::Error(ChatError::Interrupted));
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    let (turn, _) = state.begin_digest(&cloud()).expect("second");
    finish(&mut state, turn, "- fine");
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    state.begin_digest(&cloud()).expect("third");
    state.apply_digest(StreamEvent::Error(ChatError::Interrupted));
    assert_eq!(systems(&state).len(), 2);
}

#[test]
fn a_queued_message_or_a_continuation_blocks_the_start() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.queue("next question"));
    assert!(state.begin_digest(&cloud()).is_none());
    state.take_queued();
    assert!(state.begin_digest(&cloud()).is_some());
}

#[test]
fn an_answer_cut_by_length_is_not_saved() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    assert!(state.is_digest_turn(turn));
    state.apply_digest(StreamEvent::Delta("- half a summ".into()));
    state.apply_digest(StreamEvent::Done(Finish::Length));
    assert_eq!(state.take_fresh_digest(), None);
    assert_eq!(
        systems(&state),
        vec!["memory: summary not saved: the answer was too long"]
    );
}

#[test]
fn an_ollama_cloud_model_gets_no_digest_yet() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let cloud_model = Availability::Ready {
        engine: "ollama".into(),
        model: Some("gpt-oss:120b-cloud".into()),
    };
    assert!(state.begin_digest(&cloud_model).is_none());
}

#[test]
fn a_rolling_summary_is_not_replaced() {
    let mut state = rooted();
    state.mark_local_rolled();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    assert!(state.begin_digest(&cloud()).is_none());
}

#[test]
fn a_compaction_run_blocks_the_digest() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    state.compaction.run_for_test();
    assert!(state.begin_digest(&cloud()).is_none());
}

// the input -----------------------------------------------------------------

#[test]
fn the_input_is_the_sendable_history_only() {
    let mut state = rooted();
    let SendOutcome::Sent { turn, .. } = state.send(&"question one ".repeat(40), &cloud(), SYSTEM)
    else {
        panic!("refused");
    };
    state.apply(turn, StreamEvent::ThinkingDelta("private reasoning".into()));
    state.apply(turn, StreamEvent::Delta("answer one ".repeat(40)));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    state.push_system("a system line");
    exchange(&mut state, 400);
    let (_, request) = state.begin_digest(&cloud()).expect("run");
    assert_eq!(request.system, DIGEST_PROMPT.trim_end());
    assert_eq!(request.memory, None);
    let [message] = request.messages.as_slice() else {
        panic!("{:?}", request.messages);
    };
    assert!(message.content.contains("question one"));
    assert!(message.content.contains("answer one"));
    assert!(message.content.ends_with(INSTRUCTION));
    for left_out in ["private reasoning", "a system line", SYSTEM] {
        assert!(!message.content.contains(left_out), "{left_out}");
    }
}

#[test]
fn a_secret_in_the_history_is_redacted_before_it_goes() {
    let mut state = rooted();
    exchange(&mut state, 600);
    let SendOutcome::Sent { turn, .. } = state.send(
        &format!("{} token=hunter2hunter2hunter2", "q".repeat(600)),
        &cloud(),
        SYSTEM,
    ) else {
        panic!("refused");
    };
    state.apply(turn, StreamEvent::Delta("ok".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let (_, request) = state.begin_digest(&cloud()).expect("run");
    assert!(!request.messages[0].content.contains("hunter2"));
}

#[test]
fn the_run_carries_the_engine_and_takes_no_stream_slot() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (_, request) = state.begin_digest(&cloud()).expect("run");
    assert_eq!(request.engine, "claude");
    assert_eq!(state.phase(), Phase::Idle);
    assert_eq!(state.compaction_target(), Some(("claude", Some("sonnet"))));
}

// the outcome ---------------------------------------------------------------

#[test]
fn a_good_end_keeps_the_text_once_and_cleaned() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    finish(
        &mut state,
        turn,
        "- we chose Axum\u{1b}[31m token=abcdefabcdefabcdef",
    );
    let text = state.take_fresh_digest().expect("a digest");
    assert!(text.starts_with("- we chose Axum"));
    assert!(!text.contains('\u{1b}'));
    assert!(!text.contains("abcdefabcdef"));
    assert_eq!(state.take_fresh_digest(), None);
    assert!(!state.is_digest_turn(turn));
    assert_eq!(state.compaction_target(), None);
}

#[test]
fn an_empty_answer_says_so_once_and_keeps_nothing() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    finish(&mut state, turn, "   ");
    assert_eq!(state.take_fresh_digest(), None);
    assert_eq!(
        systems(&state),
        vec!["memory: summary not saved: the model sent no summary"]
    );
}

#[test]
fn a_failure_shows_one_line_per_reason_per_chat() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    state.apply_digest(StreamEvent::Error(ChatError::Failed("boom".into())));
    assert!(!state.is_digest_turn(turn));
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    let (_, _) = state.begin_digest(&cloud()).expect("second run");
    state.apply_digest(StreamEvent::Error(ChatError::Failed("boom".into())));
    assert_eq!(
        systems(&state),
        vec!["memory: summary not saved: boom"],
        "same reason, one line"
    );
    for _ in 0..3 {
        exchange(&mut state, 600);
    }
    let (_, _) = state.begin_digest(&cloud()).expect("third run");
    state.apply_digest(StreamEvent::Error(ChatError::Interrupted));
    assert_eq!(systems(&state).len(), 2);
}

#[test]
fn an_answer_past_the_cap_stops_the_engine() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    state.begin_digest(&cloud()).expect("run");
    let follow = state.apply_digest(StreamEvent::Delta("x".repeat(40 * 1024)));
    assert_eq!(follow, Follow::CancelEngine);
    assert_eq!(state.take_fresh_digest(), None);
    assert_eq!(systems(&state).len(), 1);
}

#[test]
fn a_digest_never_adds_an_entry_the_model_would_see() {
    let mut state = rooted();
    exchange(&mut state, 600);
    exchange(&mut state, 600);
    let before = state.messages().count();
    let (turn, _) = state.begin_digest(&cloud()).expect("run");
    finish(&mut state, turn, "- one");
    assert_eq!(state.messages().count(), before);
    assert!(
        !state
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::Message(m) if m.text.contains("- one")))
    );
}

// the topic of a resumed chat -----------------------------------------------

fn summary_note(topic: &str, updated: i64) -> crate::core::ai::memory::local::screen::Loaded {
    use crate::core::ai::memory::local::{
        note::{LocalNote, NewNote, Origin},
        screen::Loaded,
    };
    let mut new = NewNote::new("discovery", "src", "- text", Origin::Summary).unwrap();
    new.topic = Some(topic.to_owned());
    Loaded {
        note: LocalNote::from_new(new, format!("n-{updated}"), "m-1".into(), updated),
        redacted: 0,
        injectable: true,
    }
}

fn resumed(topics: &[(&str, i64)]) -> ChatState {
    let mut state = chat();
    state.set_conversation(7);
    state.set_local(
        Some(Root {
            store: "/srv/app".into(),
            area: "src".into(),
        }),
        topics.iter().map(|(t, at)| summary_note(t, *at)).collect(),
    );
    state
}

#[test]
fn a_resumed_chat_reuses_the_newest_topic_of_its_conversation() {
    let mut state = resumed(&[
        ("chat/7-100/summary", 10),
        ("chat/7-200/summary", 30),
        ("chat/70-300/summary", 99),
        ("chat/8-400/summary", 98),
        ("chat/7-150/summary", 20),
    ]);
    let topic = state.local_summary_topic(|| "chat/p1-1/summary".into());
    assert_eq!(topic, "chat/7-200/summary");
    assert_eq!(state.local_summary_topic(|| "other".into()), topic, "kept");
}

#[test]
fn a_resumed_chat_without_an_earlier_note_gets_the_fallback() {
    let mut state = resumed(&[("chat/8-100/summary", 10)]);
    assert_eq!(
        state.local_summary_topic(|| "chat/p1-5/summary".into()),
        "chat/p1-5/summary"
    );
}

#[test]
fn a_new_chat_keeps_the_key_of_its_conversation() {
    let mut state = chat();
    state.set_created(7, 100);
    assert_eq!(
        state.local_summary_topic(|| "fallback".into()),
        "chat/7-100/summary"
    );
}
