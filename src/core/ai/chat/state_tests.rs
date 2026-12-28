use super::engine::{ChatMessage, Finish};
use super::*;

pub(super) const SYSTEM: &str = "You are helpful.";

pub(super) fn ready() -> Availability {
    Availability::Ready {
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
    }
}

pub(super) fn chat() -> ChatState {
    ChatState::new(None)
}

pub(super) fn sent(state: &mut ChatState, text: &str) -> (u64, ChatRequest) {
    match state.send(text, &ready(), SYSTEM) {
        SendOutcome::Sent { turn, request } => (turn, *request),
        SendOutcome::Refused => panic!("send of {text:?} was refused"),
    }
}

/// The engine answered `text` in full and the turn is over.
fn answered(state: &mut ChatState, text: &str) {
    state.entries.push(Entry::Message(Msg {
        role: Role::Assistant,
        text: text.to_owned(),
        status: MsgStatus::Complete,
    }));
    state.phase = Phase::Idle;
}

/// The turn ended before any text: nothing was stored but the user message.
fn abandon(state: &mut ChatState) {
    state.phase = Phase::Idle;
}

pub(super) fn texts(state: &ChatState) -> Vec<(Role, String, MsgStatus)> {
    state
        .messages()
        .map(|m| (m.role, m.text.clone(), m.status))
        .collect()
}

pub(super) fn systems(state: &ChatState) -> Vec<&str> {
    state
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::System(s) => Some(s.as_str()),
            Entry::Message(_)
            | Entry::Reasoning(_)
            | Entry::Memory(_)
            | Entry::Tool(_)
            | Entry::Usage(_)
            | Entry::Worker(_)
            | Entry::RunUsage(_) => None,
        })
        .collect()
}

#[test]
fn send_appends_the_user_message_and_builds_the_request() {
    let mut state = chat();
    let (turn, request) = sent(&mut state, "hello");
    assert_eq!(turn, state.turn());
    assert_eq!(
        texts(&state),
        [(Role::User, "hello".into(), MsgStatus::Complete)]
    );
    assert_eq!(request.engine, "ollama");
    assert_eq!(request.model.as_deref(), Some("llama3:8b"));
    assert_eq!(request.system, SYSTEM);
    assert_eq!(
        request.messages,
        [ChatMessage {
            role: Role::User,
            content: "hello".into()
        }]
    );
    assert_eq!(state.phase(), Phase::Waiting { slow: false });
    assert_eq!(state.waiting_text().as_deref(), Some(WAITING));
}
#[test]
fn blank_and_whitespace_sends_are_refused_silently() {
    let mut state = chat();
    for text in ["", "   ", "\n\t \n"] {
        assert_eq!(state.send(text, &ready(), SYSTEM), SendOutcome::Refused);
    }
    assert!(state.entries().is_empty());
    assert_eq!(state.phase(), Phase::Idle);
    assert_eq!(state.turn(), 0);
}
#[test]
fn a_send_that_is_not_ready_changes_nothing() {
    let mut state = chat();
    let guidance = [
        Availability::Unassigned,
        Availability::Checking,
        Availability::Unsupported {
            engine: "opencode".into(),
        },
    ];
    for availability in guidance {
        assert_eq!(
            state.send("hello", &availability, SYSTEM),
            SendOutcome::Refused
        );
    }
    assert!(state.entries().is_empty());
    assert_eq!(state.phase(), Phase::Idle);
}
#[test]
fn every_send_gets_a_new_turn() {
    let mut state = chat();
    let (first, _) = sent(&mut state, "a");
    answered(&mut state, "ok");
    let (second, _) = sent(&mut state, "b");
    assert!(second > first);
}
#[test]
fn only_complete_is_not_partial() {
    use MsgStatus::*;
    let all = [Complete, Cancelled, Interrupted, Truncated, Error];
    let partial: Vec<bool> = all.iter().map(|s| s.is_partial()).collect();
    assert_eq!(partial, [false, true, true, true, true]);
    let names: Vec<&str> = all.iter().map(|s| s.as_str()).collect();
    assert_eq!(
        names,
        ["complete", "cancelled", "interrupted", "truncated", "error"]
    );
}
#[test]
fn the_conversation_holds_at_most_400_messages() {
    let mut state = chat();
    for i in 0..(MAX_MESSAGES / 2) {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, "a");
    }
    assert_eq!(state.messages().count(), MAX_MESSAGES);
    assert_eq!(
        state.send("one more", &ready(), SYSTEM),
        SendOutcome::Refused
    );
    assert_eq!(state.messages().count(), MAX_MESSAGES);
    assert_eq!(systems(&state), [TRUNCATION_MARKER, FULL]);
}
#[test]
fn the_last_exchange_always_fits_under_the_cap() {
    let mut state = chat();
    for i in 0..(MAX_MESSAGES / 2 - 1) {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, "a");
    }
    sent(&mut state, "last");
    answered(&mut state, "a");
    assert_eq!(state.messages().count(), MAX_MESSAGES);
}
#[test]
fn the_system_prompt_travels_apart_and_stays_pinned() {
    let mut state = chat();
    for i in 0..30 {
        let (_, request) = sent(&mut state, &format!("q{i}"));
        assert_eq!(request.system, SYSTEM);
        answered(&mut state, "a");
    }
    let (_, request) = sent(&mut state, "last");
    assert_eq!(request.system, SYSTEM);
    // 61 messages: the 40-message window would start on an assistant message,
    // which is dropped, so 39 are sent and the first is a user message.
    assert_eq!(request.messages.len(), 39);
    assert_eq!(request.messages[0].role, Role::User);
    assert_eq!(
        request.messages.last().map(|m| m.content.as_str()),
        Some("last")
    );
}
#[test]
fn the_marker_is_shown_once_before_the_oldest_sent_message() {
    let mut state = chat();
    for i in 0..20 {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, &format!("a{i}"));
    }
    assert!(systems(&state).is_empty(), "40 messages fit, no marker");
    let (_, request) = sent(&mut state, "q20");
    // The window of 40 would start on a0; it starts on q1 instead.
    assert_eq!(request.messages.len(), 39);
    answered(&mut state, "a20");
    let markers = |s: &ChatState| {
        s.entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| **e == Entry::System(TRUNCATION_MARKER.into()))
            .map(|(i, _)| i)
            .collect::<Vec<_>>()
    };
    let at = markers(&state);
    assert_eq!(at.len(), 1);
    // 41 messages so far: q0 is trimmed and a0 would lead the window, so
    // neither is sent and the marker sits before q1.
    match &state.entries()[at[0] + 1] {
        Entry::Message(m) => assert_eq!(m.text, "q1"),
        other => panic!("marker not followed by a message: {other:?}"),
    }
    // The next send moves the marker; it is never duplicated.
    sent(&mut state, "q21");
    answered(&mut state, "a");
    let at = markers(&state);
    assert_eq!(at.len(), 1);
    match &state.entries()[at[0] + 1] {
        Entry::Message(m) => assert_eq!(m.text, "q2"),
        other => panic!("marker not followed by a message: {other:?}"),
    }
}
#[test]
fn a_short_conversation_has_no_marker() {
    let mut state = chat();
    sent(&mut state, "hi");
    answered(&mut state, "a");
    sent(&mut state, "again");
    assert!(systems(&state).is_empty());
}
#[test]
fn a_cli_engine_gets_the_large_character_cap() {
    let mut state = chat();
    let cli = Availability::Ready {
        engine: "claude".into(),
        model: None,
    };
    let big = "x".repeat(8_000);
    for _ in 0..3 {
        let SendOutcome::Sent { .. } = state.send(&big, &cli, SYSTEM) else {
            panic!("refused")
        };
        answered(&mut state, &big);
    }
    let SendOutcome::Sent { request, .. } = state.send("q", &cli, SYSTEM) else {
        panic!("refused")
    };
    assert_eq!(request.messages.len(), 7);
    assert!(!systems(&state).contains(&TRUNCATION_MARKER));
    assert_eq!(request.model, None);
}
#[test]
fn a_user_message_cancelled_while_waiting_is_not_sent_again() {
    let mut state = chat();
    sent(&mut state, "first");
    abandon(&mut state);
    let (_, request) = sent(&mut state, "second");
    let sent_texts: Vec<_> = request
        .messages
        .iter()
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(sent_texts, ["second"]);
    assert!(request.messages.iter().all(|m| m.role == Role::User));
    let kept: Vec<_> = state.messages().map(|m| m.text.as_str()).collect();
    assert_eq!(kept, ["first", "second"], "still in the transcript");
}
#[test]
fn the_marker_stays_right_when_an_orphan_is_left_out() {
    let mut state = chat();
    sent(&mut state, "orphan");
    abandon(&mut state);
    for i in 0..20 {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, &format!("a{i}"));
    }
    let (_, request) = sent(&mut state, "last");
    assert_eq!(request.messages.len(), 39);
    let at = state
        .entries()
        .iter()
        .position(|e| *e == Entry::System(TRUNCATION_MARKER.into()))
        .expect("marker");
    // 20 exchanges plus "last" make 41 sendable messages: q0 is left out, and
    // so is a0, which would lead the window.
    match &state.entries()[at + 1] {
        Entry::Message(m) => assert_eq!(m.text, "q1"),
        other => panic!("marker not followed by a message: {other:?}"),
    }
}
#[test]
fn repeated_refusals_do_not_stack_system_lines() {
    let mut state = chat();
    sent(&mut state, "one");
    for _ in 0..3 {
        assert_eq!(state.send("two", &ready(), SYSTEM), SendOutcome::Refused);
    }
    assert_eq!(systems(&state), [BUSY]);
}
#[test]
fn repeated_sends_into_a_full_conversation_do_not_stack_lines() {
    let mut state = chat();
    for i in 0..(MAX_MESSAGES / 2) {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, "a");
    }
    for _ in 0..3 {
        state.send("more", &ready(), SYSTEM);
    }
    assert_eq!(systems(&state), [TRUNCATION_MARKER, FULL]);
}
#[test]
fn an_odd_message_count_is_full_when_the_exchange_does_not_fit() {
    let mut state = chat();
    for i in 0..(MAX_MESSAGES / 2 - 1) {
        sent(&mut state, &format!("q{i}"));
        answered(&mut state, "a");
    }
    sent(&mut state, "cancelled");
    abandon(&mut state);
    assert_eq!(state.messages().count(), MAX_MESSAGES - 1);
    assert_eq!(state.send("more", &ready(), SYSTEM), SendOutcome::Refused);
    assert_eq!(state.messages().count(), MAX_MESSAGES - 1);
    assert_eq!(systems(&state).last(), Some(&FULL));
}
#[test]
fn a_refused_send_leaves_the_turn_message_last_among_the_messages() {
    // The in-flight message is the last `Entry::Message`, not the last entry:
    // a refused send appends a system line after it.
    let mut state = chat();
    sent(&mut state, "one");
    assert_eq!(state.send("two", &ready(), SYSTEM), SendOutcome::Refused);
    assert_eq!(state.entries().last(), Some(&Entry::System(BUSY.into())));
    assert_eq!(state.phase(), Phase::Waiting { slow: false });
    let last_message = state.messages().last().map(|m| m.text.as_str());
    assert_eq!(last_message, Some("one"));
    assert_eq!(state.messages().count(), 1);
}

#[test]
fn each_chat_owns_its_composer() {
    let mut a = chat();
    let b = chat();
    assert!(a.composer().is_empty());
    a.composer_mut().paste("draft");
    assert_eq!(a.composer().text(), "draft");
    assert!(b.composer().is_empty(), "another chat is unaffected");
}

#[test]
fn the_composer_survives_a_send_of_other_text() {
    let mut state = chat();
    state.composer_mut().paste("next");
    sent(&mut state, "hello");
    assert_eq!(
        state.composer().text(),
        "next",
        "send takes text, not the box"
    );
}

#[test]
fn a_status_name_round_trips_and_an_unknown_one_is_none() {
    for status in [
        MsgStatus::Complete,
        MsgStatus::Cancelled,
        MsgStatus::Interrupted,
        MsgStatus::Truncated,
        MsgStatus::Error,
    ] {
        assert_eq!(MsgStatus::from_name(status.as_str()), Some(status));
    }
    assert_eq!(MsgStatus::from_name("done"), None);
}

#[test]
fn a_notice_is_one_system_line_per_pane_however_many_turns_say_it() {
    let mut state = chat();
    let line = "claude runs without the jail here: no Landlock";
    let (turn, _) = sent(&mut state, "one");
    state.apply(turn, StreamEvent::Notice(line.into()));
    state.apply(turn, StreamEvent::Notice(line.into()));
    state.apply(turn, StreamEvent::Delta("a".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let (turn, _) = sent(&mut state, "two");
    state.apply(turn, StreamEvent::Notice(line.into()));
    state.apply(turn, StreamEvent::Delta("b".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert_eq!(systems(&state), [line]);
}

// Issue #795: a second identical gh failure must still leave a visible line.
#[test]
fn a_repeated_gh_failure_notice_stays_visible() {
    let mut state = chat();
    let line = "gh failed (exit 1), it said: boom";
    let (turn, _) = sent(&mut state, "one");
    state.apply(turn, StreamEvent::Notice(line.into()));
    state.apply(turn, StreamEvent::Delta("a".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let (turn, _) = sent(&mut state, "two");
    state.apply(turn, StreamEvent::Notice(line.into()));
    let shown = systems(&state);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown.iter().all(|s| s.starts_with(line)), "{shown:?}");
    assert_eq!(shown[1], format!("{line} (2 times so far)"));
}

// The notice is display only: a system line, never part of the messages.
#[test]
fn a_gh_failure_notice_is_a_system_line_and_not_a_message() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let before: Vec<String> = state.messages().map(|m| format!("{m:?}")).collect();
    state.apply(
        turn,
        StreamEvent::Notice("gh failed (exit 1), it said: SECRET-TOKEN-123".into()),
    );
    assert_eq!(
        systems(&state),
        ["gh failed (exit 1), it said: SECRET-TOKEN-123"]
    );
    let after: Vec<String> = state.messages().map(|m| format!("{m:?}")).collect();
    assert_eq!(before, after);
    assert!(
        after.iter().all(|m| !m.contains("SECRET-TOKEN-123")),
        "{after:?}"
    );
}

#[test]
fn a_notice_does_not_start_the_answer_or_end_the_turn() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, StreamEvent::Notice("x".into()));
    assert_eq!(state.phase(), Phase::Waiting { slow: false });
    assert_eq!(texts(&state).len(), 1, "only the user message");
}

// Spec (chat-pane, approval mode): the mode lives in the chat, the count per turn.
#[test]
fn a_chat_starts_in_ask_mode_with_nothing_typed() {
    let state = chat();
    assert_eq!(state.approval_mode(), ApprovalMode::Ask);
    assert_eq!(state.auto_typed(), 0);
}

#[test]
fn the_auto_typed_count_resets_when_a_turn_starts() {
    let mut state = chat();
    state.note_auto_typed();
    state.note_auto_typed();
    assert_eq!(state.auto_typed(), 2);
    sent(&mut state, "hello");
    assert_eq!(state.auto_typed(), 0);
}

// Spec (pane-execution, run routing): the refusal pause.
#[test]
fn the_run_pauses_after_three_fallbacks_and_a_turn_or_a_run_clears_it() {
    let mut state = chat();
    assert!(!state.run_paused());
    for _ in 0..approval::MAX_RUN_FALLBACKS - 1 {
        state.note_run_fallback();
    }
    assert!(!state.run_paused());
    state.note_run_fallback();
    assert!(state.run_paused());
    state.clear_run_fallbacks();
    assert!(!state.run_paused());
    for _ in 0..approval::MAX_RUN_FALLBACKS {
        state.note_run_fallback();
    }
    sent(&mut state, "hello");
    assert!(!state.run_paused(), "a new turn starts clean");
}

// The mode is not part of what leaves the chat: same request, same store commands.
#[test]
fn the_mode_changes_neither_the_request_nor_the_stored_messages() {
    let mut ask = chat();
    let mut run = chat();
    run.set_approval_mode(ApprovalMode::Run);
    let (_, ask_request) = sent(&mut ask, "hello");
    let (_, run_request) = sent(&mut run, "hello");
    assert_eq!(ask_request, run_request);
    assert_eq!(ask.outbox, run.outbox);
}

// Spec (code-write, Orphan, close and quit): the model learns of a user-side
// apply or discard on its next turn, through a line after the system prompt.
// The line is sent once, is not stored and is kept when a send is refused.
#[test]
fn a_told_line_reaches_the_next_request_once_and_is_never_stored() {
    let mut state = chat();
    state.tell("The user discarded the batch you left staged (2 entries).".to_owned());
    let refused = state.send("   ", &ready(), SYSTEM);
    assert_eq!(
        refused,
        SendOutcome::Refused,
        "a refused send keeps the line"
    );
    let (_, request) = sent(&mut state, "go on");
    assert_eq!(
        request.system,
        format!("{SYSTEM}\n\nThe user discarded the batch you left staged (2 entries).")
    );
    answered(&mut state, "ok");
    let (_, again) = sent(&mut state, "and now");
    assert_eq!(again.system, SYSTEM, "told once");
    assert!(state.outbox.iter().all(|m| !m.text.contains("discarded")));
}

// A turn that ends before the engine produced anything (a cancel, a failure at
// start) did not carry the line to the model: the next request carries it, and
// still only once. A turn that got an event heard it, so it is not repeated.
#[test]
fn a_told_line_survives_a_turn_that_ended_before_any_event() {
    let line = "The user discarded the batch you left staged (2 entries).";
    let with_line = format!("{SYSTEM}\n\n{line}");
    let mut state = chat();
    state.tell(line.to_owned());
    let (_, first) = sent(&mut state, "one");
    assert_eq!(first.system, with_line);
    state.cancel();
    let (turn, second) = sent(&mut state, "two");
    assert_eq!(second.system, with_line, "the cancelled turn lost it");
    state.apply(
        turn,
        StreamEvent::Error(ChatError::Failed("no route".to_owned())),
    );
    let (turn, third) = sent(&mut state, "three");
    assert_eq!(third.system, with_line, "a start error lost it");
    state.apply(turn, StreamEvent::Delta("hi".to_owned()));
    state.cancel();
    let (_, fourth) = sent(&mut state, "four");
    assert_eq!(fourth.system, SYSTEM, "the model heard it once");
}

mod usage_tests {
    use super::*;
    use crate::core::ai::chat::usage::TurnUsage;

    fn usage(input: u64, output: u64) -> StreamEvent {
        StreamEvent::usage(TurnUsage {
            input: Some(input),
            output: Some(output),
            ..TurnUsage::default()
        })
    }

    #[test]
    fn a_new_chat_has_no_usage() {
        assert_eq!(chat().turn_usage(), None);
    }

    #[test]
    fn usage_events_of_the_turn_are_summed() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(100, 20));
        state.apply(turn, usage(150, 30));
        state.apply(turn, StreamEvent::Done(Finish::Stop));
        let got = state.turn_usage().expect("usage");
        assert_eq!(
            (got.input, got.output, got.partial),
            (Some(250), Some(50), false)
        );
    }

    fn so_far(input: u64, output: u64) -> StreamEvent {
        StreamEvent::UsageSoFar(Box::new(TurnUsage {
            input: Some(input),
            output: Some(output),
            ..TurnUsage::default()
        }))
    }

    #[test]
    fn what_a_running_turn_used_so_far_counts_once() {
        let mut state = chat();
        assert_eq!(state.spent().tokens, None, "no data, never 0");
        let (turn, _) = sent(&mut state, "hi");
        assert_eq!(state.spent().tokens, None);
        // Each report replaces the last: it is the sum up to then.
        for (report, total) in [(so_far(100, 20), 120), (so_far(250, 50), 300)] {
            state.apply(turn, report);
            assert_eq!(state.spent().tokens, Some(total));
            assert_eq!(state.turn_usage(), None, "nothing to store yet");
        }
        // The report of the whole turn takes their place.
        state.apply(turn, usage(260, 60));
        assert_eq!(state.spent().tokens, Some(320));
        state.apply(turn, StreamEvent::Done(Finish::Stop));
        assert_eq!(state.spent().tokens, Some(320));
        assert_eq!(state.turn_usage().and_then(|u| u.input), Some(260));
        // The next turn adds to it.
        let (turn, _) = sent(&mut state, "again");
        assert_eq!(state.spent().tokens, Some(320));
        state.apply(turn, so_far(5, 5));
        assert_eq!(state.spent().tokens, Some(330));
    }

    #[test]
    fn a_turn_cut_after_a_request_keeps_what_that_request_used() {
        let ends: [fn(&mut ChatState, u64); 2] = [
            |s, t| {
                s.apply(t, StreamEvent::Error(ChatError::Failed("boom".into())));
            },
            |s, _| {
                s.cancel();
            },
        ];
        for end in ends {
            let mut state = chat();
            let (turn, _) = sent(&mut state, "hi");
            state.apply(turn, so_far(100, 20));
            end(&mut state, turn);
            let got = state.turn_usage().expect("the record of the turn");
            assert_eq!((got.input, got.partial), (Some(100), true));
            assert_eq!(got.model.as_deref(), Some("llama3:8b"));
            assert_eq!(state.spent().tokens, Some(120), "it does not fall");
        }
    }

    #[test]
    fn a_figure_with_only_one_side_is_a_floor() {
        let (one, none) = (Some(9), None);
        for (input, output) in [(one, none), (none, one)] {
            let mut state = chat();
            let (turn, _) = sent(&mut state, "hi");
            let half = Box::new(TurnUsage {
                input,
                output,
                ..TurnUsage::default()
            });
            state.apply(turn, StreamEvent::UsageSoFar(half.clone()));
            let got = state.spent();
            assert_eq!((got.tokens, got.partial), (Some(9), true), "running");
            state.apply(turn, StreamEvent::Usage(half));
            state.apply(turn, StreamEvent::Done(Finish::Stop));
            let got = state.spent();
            assert_eq!((got.tokens, got.partial), (Some(9), true), "ended");
            // A whole turn after it does not make the sum whole.
            let (turn, _) = sent(&mut state, "again");
            state.apply(turn, usage(10, 10));
            state.apply(turn, StreamEvent::Done(Finish::Stop));
            let got = state.spent();
            assert_eq!((got.tokens, got.partial), (Some(29), true));
        }
    }

    #[test]
    fn a_cut_turn_is_a_floor_and_a_whole_one_is_not() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, so_far(100, 20));
        assert!(!state.spent().partial, "what ended so far is known");
        state.apply(turn, usage(200, 20));
        state.apply(turn, StreamEvent::Done(Finish::Stop));
        assert!(!state.spent().partial);
        let (turn, _) = sent(&mut state, "again");
        state.apply(turn, so_far(5, 5));
        state.cancel();
        let got = state.spent();
        assert_eq!((got.tokens, got.partial), (Some(230), true));
    }

    #[test]
    fn a_turn_that_ends_well_without_its_last_report_is_partial() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, so_far(100, 20));
        state.apply(turn, StreamEvent::Done(Finish::Stop));
        let got = state.turn_usage().expect("the record of the turn");
        assert_eq!((got.input, got.partial), (Some(100), true));
        assert!(state.spent().partial);
    }

    #[test]
    fn what_came_after_a_report_is_not_lost_when_the_turn_is_cut() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(100, 20));
        state.apply(turn, so_far(5, 5));
        assert_eq!(state.spent().tokens, Some(130));
        state.cancel();
        assert_eq!(state.spent().tokens, Some(130), "it does not fall");
    }

    #[test]
    fn the_dollars_of_claude_are_a_floor_when_a_turn_gave_none() {
        let priced = || TurnUsage {
            input: Some(10),
            output: Some(10),
            cost_micros: Some(5_000),
            ..TurnUsage::default()
        };
        let bare = || TurnUsage {
            cost_micros: None,
            ..priced()
        };
        let key = |n| WorkerKey {
            run: RunId(1),
            worker: WorkerId(n),
        };
        let mut state = chat();
        state.record_worker_usage(key(1), "claude", priced());
        state.record_worker_usage(key(2), "codex", bare());
        assert!(!state.spent().unpriced, "codex never gives any");
        state.record_worker_usage(key(1), "claude", bare());
        let all = state.spent();
        assert_eq!((all.cost_micros, all.unpriced), (Some(5_000), true));
        assert!(!all.partial, "its tokens are whole");
        assert!(state.worker_spent(key(1)).unpriced);
        assert!(!state.worker_spent(key(2)).unpriced);
    }

    #[test]
    fn usage_survives_the_end_of_the_turn_and_is_cleared_by_the_next_send() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(1, 1));
        state.apply(turn, StreamEvent::Error(ChatError::Failed("boom".into())));
        assert!(state.turn_usage().is_some());
        sent(&mut state, "again");
        assert_eq!(state.turn_usage(), None);
    }

    #[test]
    fn usage_without_a_model_gets_the_request_model() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(1, 1));
        assert_eq!(
            state.turn_usage().and_then(|u| u.model.as_deref()),
            Some("llama3:8b")
        );
    }

    #[test]
    fn usage_of_another_turn_is_dropped() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn + 1, usage(1, 1));
        assert_eq!(state.turn_usage(), None);
    }

    #[test]
    fn usage_changes_nothing_visible() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        let before = (state.generation(), state.entries().len());
        state.apply(turn, usage(1, 1));
        assert_eq!((state.generation(), state.entries().len()), before);
    }

    fn ended_with(end: impl FnOnce(&mut ChatState, u64)) -> Option<TurnUsage> {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(1, 1));
        end(&mut state, turn);
        state.turn_usage().cloned()
    }

    #[test]
    fn a_clean_end_keeps_the_turn_whole() {
        let got = ended_with(|s, t| {
            s.apply(t, StreamEvent::Done(Finish::Stop));
        });
        assert!(!got.expect("usage").partial);
    }

    #[test]
    fn every_unclean_end_after_reported_usage_marks_it_partial() {
        let ends: [fn(&mut ChatState, u64); 5] = [
            |s, t| {
                s.apply(t, StreamEvent::Error(ChatError::Failed("boom".into())));
            },
            |s, t| {
                s.apply(t, StreamEvent::Error(ChatError::Interrupted));
            },
            |s, t| {
                s.apply(t, StreamEvent::Error(ChatError::Truncated));
            },
            |s, t| {
                s.apply(t, StreamEvent::Error(ChatError::Jail("no".into())));
            },
            |s, _| {
                s.cancel();
            },
        ];
        for (i, end) in ends.into_iter().enumerate() {
            let got = ended_with(end).unwrap_or_else(|| panic!("end {i} lost the usage"));
            assert!(got.partial, "end {i}");
        }
    }

    #[test]
    fn an_error_with_no_reported_usage_leaves_no_record() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, StreamEvent::Error(ChatError::Interrupted));
        assert_eq!(state.turn_usage(), None);
    }

    #[test]
    fn a_failed_process_exit_after_the_result_is_partial_too() {
        use crate::core::ai::chat::cli::{Exit, verdict};
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, usage(5, 5));
        let last = verdict(
            "claude",
            Some(StreamEvent::Done(Finish::Stop)),
            true,
            Some(Exit { code: Some(1) }),
            "",
        );
        assert!(matches!(last, StreamEvent::Error(_)), "{last:?}");
        state.apply(turn, last);
        assert!(state.turn_usage().expect("usage").partial);
    }

    #[test]
    fn a_mixed_model_report_is_not_labelled_with_the_request_model() {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(
            turn,
            StreamEvent::usage(TurnUsage {
                multi_model: true,
                ..TurnUsage::default()
            }),
        );
        assert_eq!(state.turn_usage().and_then(|u| u.model.as_deref()), None);
    }
}

mod usage_line_tests {
    use super::*;
    use crate::core::ai::chat::usage::TurnUsage;

    fn lines(state: &ChatState) -> Vec<&str> {
        state
            .entries()
            .iter()
            .filter_map(|e| match e {
                Entry::Usage(line) => Some(line.as_str()),
                _ => None,
            })
            .collect()
    }

    fn claude() -> Availability {
        Availability::Ready {
            engine: "claude".into(),
            model: Some("sonnet".into()),
        }
    }

    fn reported(input: u64, output: u64, cost: Option<u64>) -> StreamEvent {
        StreamEvent::usage(TurnUsage {
            input: Some(input),
            output: Some(output),
            cost_micros: cost,
            ..TurnUsage::default()
        })
    }

    fn config(text: &str) -> crate::core::ai::config::UsageConfig {
        let table: toml::Table = text.parse().unwrap();
        crate::core::ai::config::read_with_port_env(&table, &mut Vec::new(), None)
            .usage()
            .clone()
    }

    fn turn(state: &mut ChatState, engine: &Availability, events: Vec<StreamEvent>) {
        let SendOutcome::Sent { turn, .. } = state.send("hi", engine, SYSTEM) else {
            panic!("refused");
        };
        for event in events {
            state.apply(turn, event);
        }
    }

    #[test]
    fn a_subscription_turn_gets_the_list_price_label_below_the_answer() {
        let mut state = chat();
        turn(
            &mut state,
            &claude(),
            vec![
                StreamEvent::Delta("ok".into()),
                reported(2, 4, Some(4_936)),
                StreamEvent::Done(Finish::Stop),
            ],
        );
        assert_eq!(
            lines(&state),
            ["usage: in 2 · out 4 · $0.0049 list-price equivalent"]
        );
        assert!(matches!(state.entries().last(), Some(Entry::Usage(_))));
    }

    #[test]
    fn the_configured_billing_mode_labels_the_dollars() {
        let mut state = chat();
        state.set_usage_config(config("[ai.usage.billing]\nclaude = \"per-token\"\n"));
        turn(
            &mut state,
            &claude(),
            vec![reported(2, 4, Some(4_936)), StreamEvent::Done(Finish::Stop)],
        );
        assert_eq!(lines(&state), ["usage: in 2 · out 4 · $0.0049"]);
    }

    #[test]
    fn a_local_engine_never_shows_dollars() {
        let mut state = chat();
        turn(
            &mut state,
            &ready(),
            vec![reported(12, 34, Some(9)), StreamEvent::Done(Finish::Stop)],
        );
        assert_eq!(lines(&state), ["usage: in 12 · out 34"]);
    }

    #[test]
    fn a_clean_turn_with_no_record_says_no_data() {
        let mut state = chat();
        turn(&mut state, &ready(), vec![StreamEvent::Done(Finish::Stop)]);
        assert_eq!(lines(&state), ["usage: no data"]);
    }

    #[test]
    fn the_line_follows_the_error_text_of_a_turn_with_a_record() {
        let mut state = chat();
        turn(
            &mut state,
            &ready(),
            vec![
                reported(5, 5, None),
                StreamEvent::Error(ChatError::Failed("boom".into())),
            ],
        );
        assert_eq!(lines(&state), ["usage: in 5 · out 5 · partial"]);
    }

    #[test]
    fn an_unclean_end_without_a_record_has_no_line() {
        let mut state = chat();
        turn(
            &mut state,
            &ready(),
            vec![StreamEvent::Error(ChatError::Interrupted)],
        );
        assert!(lines(&state).is_empty());
        let mut state = chat();
        turn(&mut state, &ready(), vec![]);
        state.cancel();
        assert!(lines(&state).is_empty());
    }

    #[test]
    fn turned_off_adds_no_line_and_changes_nothing_else() {
        let mut state = chat();
        state.set_usage_config(config("[ai.usage]\nline = false\n"));
        turn(
            &mut state,
            &ready(),
            vec![reported(1, 1, None), StreamEvent::Done(Finish::Stop)],
        );
        assert!(lines(&state).is_empty());
        assert!(state.turn_usage().is_some(), "the record is still kept");
    }

    #[test]
    fn the_line_is_not_a_message_and_never_reaches_the_next_request() {
        let mut state = chat();
        turn(
            &mut state,
            &ready(),
            vec![
                StreamEvent::Delta("answer".into()),
                reported(1, 1, None),
                StreamEvent::Done(Finish::Stop),
            ],
        );
        let (_, request) = sent(&mut state, "next");
        assert!(
            request
                .messages
                .iter()
                .all(|m| !m.content.contains("usage:")),
            "{:?}",
            request.messages
        );
        assert_eq!(state.messages().count(), 3);
    }

    fn notes(state: &ChatState) -> Vec<&str> {
        state
            .entries()
            .iter()
            .filter_map(|e| match e {
                Entry::System(line) if line.starts_with("turn used") => Some(line.as_str()),
                _ => None,
            })
            .collect()
    }

    // Spec (chat-pane, Threshold notes): after the usage line, whether or not
    // the line is on, and the next send is accepted.
    #[test]
    fn a_turn_over_the_limit_adds_a_note_after_the_usage_line_and_never_blocks() {
        let mut state = chat();
        state.set_usage_config(config("[ai.usage]\nturn_tokens = 1000\n"));
        turn(
            &mut state,
            &ready(),
            vec![reported(900, 300, None), StreamEvent::Done(Finish::Stop)],
        );
        let tail: Vec<_> = state.entries().iter().rev().take(2).collect();
        assert!(matches!(tail[0], Entry::System(l) if l == "turn used 1,200 tokens (limit 1,000)"));
        assert!(matches!(tail[1], Entry::Usage(_)));
        assert!(matches!(
            state.send("again", &ready(), SYSTEM),
            SendOutcome::Sent { .. }
        ));
    }

    #[test]
    fn the_turn_note_shows_with_the_usage_line_off_and_repeats_every_turn() {
        let mut state = chat();
        state.set_usage_config(config("[ai.usage]\nline = false\nturn_tokens = 10\n"));
        for _ in 0..2 {
            turn(
                &mut state,
                &ready(),
                vec![reported(9, 9, None), StreamEvent::Done(Finish::Stop)],
            );
        }
        assert!(lines(&state).is_empty());
        assert_eq!(notes(&state).len(), 2);
    }

    #[test]
    fn no_note_under_the_limit_with_an_unknown_total_or_with_the_limit_off() {
        for (setting, events) in [
            (
                "[ai.usage]\nturn_tokens = 1000\n",
                vec![reported(400, 100, None)],
            ),
            (
                "[ai.usage]\nturn_tokens = 1\n",
                vec![StreamEvent::usage(TurnUsage {
                    output: Some(50),
                    ..TurnUsage::default()
                })],
            ),
            ("", vec![reported(9_000, 9_000, None)]),
        ] {
            let mut state = chat();
            state.set_usage_config(config(setting));
            let mut events = events;
            events.push(StreamEvent::Done(Finish::Stop));
            turn(&mut state, &ready(), events);
            assert!(notes(&state).is_empty(), "{setting:?}");
        }
    }
}

// The delegate offer is about one conversation in one folder: opening another
// conversation, changing the folder or leaving ORCH ends it.
fn offered() -> ChatState {
    let mut state = chat();
    state.offer_delegate("plan it".into());
    state.park_undelegated(RunId(7));
    state
}

fn nothing_offered(state: &mut ChatState) -> bool {
    !state.delegate_offered() && state.take_undelegated().is_none()
}

#[test]
fn opening_a_stored_conversation_ends_the_delegate_offer() {
    let mut state = offered();
    state.resume_into(
        7,
        Profile::Programmer,
        super::tags::Tags::default(),
        Vec::new(),
    );
    assert!(nothing_offered(&mut state));
}

#[test]
fn changing_the_folder_ends_the_delegate_offer() {
    let mut state = offered();
    state.set_folder("/w/b".into());
    assert!(nothing_offered(&mut state));
}

#[test]
fn restoring_the_folder_ends_the_delegate_offer() {
    let mut state = offered();
    state.restore_folder("/w/b".into());
    assert!(nothing_offered(&mut state));
}

#[test]
fn leaving_orch_ends_the_delegate_offer() {
    let mut state = offered();
    state.set_orch(true);
    state.set_orch(false);
    assert!(nothing_offered(&mut state));
}

// The gate offer (W3, D24) is about one run in one conversation and folder:
// the same events that end the delegate offer end it, and so does the run.
fn gated() -> ChatState {
    let mut state = chat();
    state.set_orch_run(Some(RunId(7)));
    state.offer_gates(GateOffer {
        run: RunId(7),
        gate: Gate::Spawn,
        step: Step::Explore,
    });
    state
}

#[test]
fn opening_a_stored_conversation_ends_the_gate_offer() {
    let mut state = gated();
    state.resume_into(
        7,
        Profile::Programmer,
        super::tags::Tags::default(),
        Vec::new(),
    );
    assert_eq!(state.gate_offer(), None);
}

#[test]
fn changing_or_restoring_the_folder_ends_the_gate_offer() {
    let mut state = gated();
    state.set_folder("/w/b".into());
    assert_eq!(state.gate_offer(), None);
    let mut state = gated();
    state.restore_folder("/w/b".into());
    assert_eq!(state.gate_offer(), None);
}

#[test]
fn leaving_orch_ends_the_gate_offer() {
    let mut state = gated();
    state.set_orch(true);
    state.set_orch(false);
    assert_eq!(state.gate_offer(), None);
}

#[test]
fn cancelling_the_run_ends_the_gate_offer() {
    let mut state = gated();
    state.cancel_run(RunId(7));
    assert_eq!(state.gate_offer(), None);
}

#[test]
fn the_next_run_ends_the_gate_offer_of_the_one_before() {
    let mut state = gated();
    state.set_orch_run(Some(RunId(7)));
    assert!(state.gate_offer().is_some(), "the same run");
    state.set_orch_run(Some(RunId(8)));
    assert_eq!(state.gate_offer(), None);
}

// The offer is for a live run: when the run ends nothing can take the lift.
#[test]
fn the_end_of_the_run_ends_the_gate_offer() {
    let mut state = gated();
    state.set_orch_run(None);
    assert_eq!(state.gate_offer(), None);
}

#[test]
fn a_new_refusal_replaces_the_offer() {
    let mut state = gated();
    let finish = GateOffer {
        run: RunId(7),
        gate: Gate::Finish,
        step: Step::Implement,
    };
    state.offer_gates(finish);
    assert_eq!(state.gate_offer(), Some(finish));
    assert_eq!(state.take_gate_offer(), Some(finish));
    assert_eq!(state.gate_offer(), None);
}

// A note the turn took between tool rounds (chat-turn-input, PR2) ------------

#[test]
fn a_note_status_round_trips_and_is_not_partial() {
    assert_eq!(MsgStatus::Note.as_str(), "note");
    assert_eq!(MsgStatus::from_name("note"), Some(MsgStatus::Note));
    assert!(!MsgStatus::Note.is_partial());
}

/// A turn that asked `q`, took the note `x` between its tool rounds and then
/// answered `a`.
fn noted(state: &mut ChatState) {
    let (turn, _) = sent(state, "q");
    state.queue("x");
    state.apply(turn, StreamEvent::NoteTaken("x".into()));
    state.apply(turn, StreamEvent::Delta("a".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
}

fn history(request: &ChatRequest) -> Vec<(Role, &str)> {
    request
        .messages
        .iter()
        .map(|m| (m.role, m.content.as_str()))
        .collect()
}

// Spec (chat-pane delta, A note delivered inside a turn stays in history):
// one user message, so the engine never gets two in a row.
#[test]
fn a_note_stays_in_later_history_joined_to_its_question() {
    let mut state = chat();
    noted(&mut state);
    let (_, request) = sent(&mut state, "next");
    assert_eq!(
        history(&request),
        [
            (Role::User, "q\n\nx"),
            (Role::Assistant, "a"),
            (Role::User, "next"),
        ]
    );
}

#[test]
fn a_question_with_a_note_that_nobody_answered_is_not_sent_again() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "q");
    state.queue("x");
    state.apply(turn, StreamEvent::NoteTaken("x".into()));
    abandon(&mut state);
    let (_, request) = sent(&mut state, "second");
    assert_eq!(history(&request), [(Role::User, "second")]);
}

#[test]
fn the_summary_history_joins_a_note_to_its_question() {
    let mut state = chat();
    noted(&mut state);
    let (_, request) = state.begin_summary(&ready()).expect("a summary run");
    let n = request.messages.len();
    assert_eq!(
        history(&request)[..n - 1],
        [(Role::User, "q\n\nx"), (Role::Assistant, "a")]
    );
}

// Chat guardrails (#911, S1): the one-way mask is told, once per turn.
#[test]
fn a_masked_turn_says_so_with_one_system_line_singular_or_plural() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 1,
            personal: 0,
        },
    );
    state.apply(turn, StreamEvent::Delta("a".into()));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert_eq!(systems(&state), ["1 secret masked before sending"]);
    let (turn, _) = sent(&mut state, "two");
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 3,
            personal: 0,
        },
    );
    assert_eq!(
        systems(&state),
        [
            "1 secret masked before sending",
            "3 secrets masked before sending"
        ],
        "never deduplicated like a notice"
    );
}

// S1b: what the tool results and notes add during the turn joins the one line.
#[test]
fn masks_during_the_turn_update_its_one_line_and_the_next_turn_starts_again() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    for secrets in [1, 2] {
        state.apply(
            turn,
            StreamEvent::Masked {
                secrets,
                personal: 0,
            },
        );
    }
    state.apply(turn, StreamEvent::Delta("a".into()));
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 1,
            personal: 0,
        },
    );
    assert_eq!(systems(&state), ["4 secrets masked before sending"]);
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let (turn, _) = sent(&mut state, "two");
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 1,
            personal: 0,
        },
    );
    assert_eq!(
        systems(&state),
        [
            "4 secrets masked before sending",
            "1 secret masked before sending"
        ]
    );
}

// S1b (W1): the transcript can change under the notice mid-turn (a memory
// line goes in first); the update finds its own line, never another row.
#[test]
fn a_row_inserted_before_the_notice_does_not_move_its_update_onto_another_row() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    let masked = |secrets| StreamEvent::Masked {
        secrets,
        personal: 0,
    };
    state.apply(turn, masked(1));
    state.entries.insert(
        0,
        Entry::Memory(memory::MemoryLine {
            text: "2 notes".into(),
            notes: 2,
            expanded: false,
        }),
    );
    let before = state.entries.clone();
    state.apply(turn, masked(2));
    assert_eq!(systems(&state), ["3 secrets masked before sending"]);
    let changed: Vec<_> = state
        .entries
        .iter()
        .zip(&before)
        .filter(|(now, was)| now != was)
        .collect();
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(state.entries.len(), before.len());
}

#[test]
fn a_masked_event_with_nothing_masked_shows_nothing_and_personal_data_has_its_own_line() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 0,
            personal: 0,
        },
    );
    assert!(systems(&state).is_empty());
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 0,
            personal: 2,
        },
    );
    assert_eq!(
        systems(&state),
        ["2 personal data items replaced before sending"]
    );
}

#[test]
fn a_masked_event_does_not_count_as_the_engine_answering() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "one");
    let before = state.generation;
    state.apply(
        turn,
        StreamEvent::Masked {
            secrets: 1,
            personal: 0,
        },
    );
    assert_eq!(state.generation, before);
}

mod agent_snapshot {
    use super::*;
    use crate::core::ai::{
        agents::{AgentKey, AgentState},
        chat::approval::{ApprovalAsk, Origin},
        config::Task,
    };

    const PANE: PaneId = PaneId::for_test(7);

    fn worker_row(run: u64, id: u32, status: WorkerStatus) -> WorkerRow {
        WorkerRow {
            run: RunId(run),
            id: WorkerId(id),
            kind: Task::Code,
            row: Task::Code,
            engine: "ollama".into(),
            model: Some("qwen3:8b".into()),
            status,
            elapsed: matches!(
                status,
                WorkerStatus::Done
                    | WorkerStatus::Failed
                    | WorkerStatus::Cancelled
                    | WorkerStatus::TimedOut
                    | WorkerStatus::Refused
            )
            .then(|| std::time::Duration::from_secs(9)),
            usage: None,
            partial: false,
            overridden: false,
            inherited: false,
            clarifying: None,
            split: false,
        }
    }

    fn with_run(rows: &[WorkerRow]) -> ChatState {
        let mut c = chat();
        c.set_orch_run(Some(RunId(1)));
        for row in rows {
            c.worker_row(row.clone());
        }
        c
    }

    fn state_of(c: &ChatState, key: AgentKey) -> Option<AgentState> {
        c.agent_snapshot(PANE)
            .iter()
            .find(|s| s.key == key)
            .map(|s| s.state)
    }

    fn worker_key(run: u64, id: u32) -> AgentKey {
        AgentKey::Worker(PANE, WorkerKey::for_test(run, id))
    }

    fn judge(worker: u32) -> ApprovalAsk {
        ApprovalAsk::JudgeConsent {
            run: RunId(1),
            worker: WorkerKey::for_test(1, worker),
            text: "ok?".into(),
        }
    }

    #[test]
    fn snapshot_streaming_working_no_content() {
        let mut c = chat();
        let (turn, _) = sent(&mut c, "secret-token");
        let snap = c.agent_snapshot(PANE);
        assert_eq!(snap.len(), 1);
        assert_eq!(snap[0].key, AgentKey::Chat(PANE));
        assert_eq!(snap[0].state, AgentState::Working);
        assert_eq!(snap[0].engine, "ollama");
        assert_eq!(snap[0].model.as_deref(), Some("llama3:8b"));
        c.apply(turn, StreamEvent::Delta("draft".into()));
        let snap = c.agent_snapshot(PANE);
        assert_eq!(snap[0].state, AgentState::Working);
        let shown = format!("{snap:?}");
        assert!(!shown.contains("secret-token") && !shown.contains("draft"));
        // And with nothing in flight the same chat is idle.
        assert_eq!(chat().agent_snapshot(PANE)[0].state, AgentState::Idle);
    }

    #[test]
    fn snapshot_pending_approval_waiting() {
        let mut c = chat();
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Idle));
        c.approvals_mut()
            .request(ApprovalAsk::read("a.txt"), Origin::Tool)
            .unwrap();
        assert_eq!(
            state_of(&c, AgentKey::Chat(PANE)),
            Some(AgentState::Waiting)
        );
    }

    #[test]
    fn snapshot_idle_failed_from_turn_failure() {
        let mut c = chat();
        c.set_turn_failure(Some("boom".into()));
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Failed));
        assert!(!format!("{:?}", c.agent_snapshot(PANE)).contains("boom"));
        c.set_turn_failure(None);
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Idle));
    }

    #[test]
    fn snapshot_is_pure_and_equal_twice() {
        let mut c = with_run(&[worker_row(1, 1, WorkerStatus::Running)]);
        let (_, _) = sent(&mut c, "hi");
        let before = c.clone();
        let first = c.agent_snapshot(PANE);
        let second = c.agent_snapshot(PANE);
        assert_eq!(first.len(), 2);
        assert_eq!(first, second);
        assert_eq!(c, before);
    }

    #[test]
    fn snapshot_worker_end_states() {
        let cases = [
            (WorkerStatus::Queued, AgentState::Working),
            (WorkerStatus::Running, AgentState::Working),
            (WorkerStatus::Done, AgentState::Done),
            (WorkerStatus::Failed, AgentState::Failed),
            (WorkerStatus::Cancelled, AgentState::Cancelled),
            (WorkerStatus::TimedOut, AgentState::TimedOut),
        ];
        for (status, want) in cases {
            let c = with_run(&[worker_row(1, 1, status)]);
            assert_eq!(state_of(&c, worker_key(1, 1)), Some(want), "{status:?}");
        }
        // An ended worker carries how long it ran; a running one does not.
        let c = with_run(&[
            worker_row(1, 1, WorkerStatus::Done),
            worker_row(1, 2, WorkerStatus::Running),
        ]);
        let snap = c.agent_snapshot(PANE);
        assert_eq!(snap[1].ended_after, Some(std::time::Duration::from_secs(9)));
        assert_eq!(snap[2].ended_after, None);
        assert_eq!(snap[1].engine, "ollama");
        assert_eq!(snap[1].model.as_deref(), Some("qwen3:8b"));
    }

    #[test]
    fn snapshot_only_orch_run_workers() {
        let rows = [
            worker_row(1, 1, WorkerStatus::Running),
            worker_row(2, 1, WorkerStatus::Running),
            worker_row(1, 2, WorkerStatus::Done),
        ];
        let c = with_run(&rows);
        let keys: Vec<_> = c.agent_snapshot(PANE).iter().map(|s| s.key).collect();
        assert_eq!(
            keys,
            [AgentKey::Chat(PANE), worker_key(1, 1), worker_key(1, 2)]
        );
        // No run in the pane: no worker rows, whatever the transcript holds.
        let mut c = with_run(&rows);
        c.set_orch_run(None);
        let keys: Vec<_> = c.agent_snapshot(PANE).iter().map(|s| s.key).collect();
        assert_eq!(keys, [AgentKey::Chat(PANE)]);
    }

    #[test]
    fn snapshot_refused_is_failed() {
        let c = with_run(&[worker_row(1, 1, WorkerStatus::Refused)]);
        assert_eq!(state_of(&c, worker_key(1, 1)), Some(AgentState::Failed));
    }

    #[test]
    fn snapshot_worker_ask_waits_that_worker_only() {
        let mut c = with_run(&[
            worker_row(1, 1, WorkerStatus::Running),
            worker_row(1, 2, WorkerStatus::Running),
        ]);
        c.approvals_mut()
            .request_call(judge(2), 1, CallId(1), None)
            .unwrap();
        assert_eq!(state_of(&c, worker_key(1, 2)), Some(AgentState::Waiting));
        assert_eq!(state_of(&c, worker_key(1, 1)), Some(AgentState::Working));
        // The ask is the worker's, not the chat's.
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Idle));
        // A queued ask waits its worker too.
        c.approvals_mut()
            .request_call(judge(1), 1, CallId(2), None)
            .unwrap();
        assert_eq!(state_of(&c, worker_key(1, 1)), Some(AgentState::Waiting));
    }

    fn ask_of(c: &ChatState, key: AgentKey) -> Option<crate::core::ai::agents::AskRef> {
        c.agent_snapshot(PANE)
            .iter()
            .find(|s| s.key == key)
            .and_then(|s| s.ask)
    }

    #[test]
    fn snapshot_ask_flag_reaches() {
        use crate::core::ai::agents::AskRef;
        let mut c = with_run(&[
            worker_row(1, 1, WorkerStatus::Running),
            worker_row(1, 2, WorkerStatus::Running),
        ]);
        assert_eq!(ask_of(&c, AgentKey::Chat(PANE)), None);
        let own = c
            .approvals_mut()
            .request(ApprovalAsk::read("a.txt"), Origin::Tool)
            .unwrap();
        assert_eq!(
            ask_of(&c, AgentKey::Chat(PANE)),
            Some(AskRef {
                id: own,
                full_view: false
            })
        );
        // A worker's ask queued behind it belongs to the worker.
        let queued = c
            .approvals_mut()
            .request_call(judge(2), 1, CallId(2), None)
            .unwrap();
        assert_eq!(
            ask_of(&c, worker_key(1, 2)),
            Some(AskRef {
                id: queued,
                full_view: false
            })
        );
        assert_eq!(ask_of(&c, worker_key(1, 1)), None);
    }

    #[test]
    fn snapshot_orch_alert_waiting() {
        let mut c = with_run(&[
            worker_row(1, 1, WorkerStatus::Running),
            worker_row(1, 2, WorkerStatus::Running),
        ]);
        c.set_orch_alert(Some(OrchAlert {
            run: RunId(1),
            worker: WorkerId(2),
            class: ErrorClass::RateLimit,
            text: "secret-token".into(),
        }));
        assert_eq!(
            state_of(&c, AgentKey::Chat(PANE)),
            Some(AgentState::Waiting)
        );
        assert_eq!(state_of(&c, worker_key(1, 2)), Some(AgentState::Waiting));
        assert_eq!(state_of(&c, worker_key(1, 1)), Some(AgentState::Working));
        assert!(!format!("{:?}", c.agent_snapshot(PANE)).contains("secret-token"));
    }

    #[test]
    fn snapshot_alert_of_another_run_does_not_wait_the_chat() {
        let mut c = with_run(&[worker_row(1, 1, WorkerStatus::Running)]);
        c.set_orch_alert(Some(OrchAlert {
            run: RunId(9),
            worker: WorkerId(1),
            class: ErrorClass::RateLimit,
            text: String::new(),
        }));
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Idle));
        assert_eq!(state_of(&c, worker_key(1, 1)), Some(AgentState::Working));
    }

    #[test]
    fn snapshot_alert_of_an_ended_worker_does_not_wait_the_chat() {
        let mut c = with_run(&[worker_row(1, 1, WorkerStatus::Failed)]);
        c.set_orch_alert(Some(OrchAlert {
            run: RunId(1),
            worker: WorkerId(1),
            class: ErrorClass::RateLimit,
            text: String::new(),
        }));
        assert_eq!(state_of(&c, AgentKey::Chat(PANE)), Some(AgentState::Idle));
    }

    #[test]
    fn snapshot_idle_engine_and_model_are_the_ones_of_the_last_request() {
        let mut c = chat();
        let pair = |c: &ChatState| {
            let snap = c.agent_snapshot(PANE).remove(0);
            (snap.engine, snap.model)
        };
        assert_eq!(pair(&c), (String::new(), None), "nothing was asked");
        let (turn, _) = sent(&mut c, "hi");
        let asked = ("ollama".to_owned(), Some("llama3:8b".to_owned()));
        assert_eq!(pair(&c), asked);
        c.apply(turn, StreamEvent::Done(Finish::Stop));
        assert_eq!((pair(&c), c.fill.is_none()), (asked, true));
    }

    #[test]
    fn snapshot_new_turn_clears_the_failure() {
        let mut c = chat();
        c.set_turn_failure(Some("boom".into()));
        let _ = sent(&mut c, "again");
        assert_eq!(c.turn_failure(), None);
    }
}
