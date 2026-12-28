//! Tool rows in the chat state (spec chat-pane "Tool rows", chat-engines
//! "Tool events"): paired once, made only from host events, never stored or
//! sent.

use super::engine::{CallId, Finish, ToolStatus};
use super::state_tests::{SYSTEM, chat, ready, sent};
use super::transcript::{self, LineKind};
use super::*;

fn call(id: u64, name: &str, summary: &str) -> StreamEvent {
    StreamEvent::ToolCall {
        id: CallId(id),
        name: name.into(),
        summary: summary.into(),
        approval: None,
        restored: Vec::new(),
        server: None,
    }
}

fn result(id: u64, status: ToolStatus, summary: &str) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status,
        summary: summary.into(),
        work: status.into(),
    }
}

fn rows(state: &ChatState) -> Vec<&tool::ToolRow> {
    state
        .entries()
        .iter()
        .filter_map(|e| match e {
            Entry::Tool(row) => Some(row),
            _ => None,
        })
        .collect()
}

fn delta(text: &str) -> StreamEvent {
    StreamEvent::Delta(text.into())
}

#[test]
fn a_call_and_its_result_make_one_paired_row() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "find it");
    state.apply(turn, call(1, "find_dir", "curso-rust"));
    let pending = rows(&state);
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].name(), pending[0].summary()),
        ("find_dir", "curso-rust")
    );
    assert_eq!(pending[0].result(), None);
    state.apply(turn, result(1, ToolStatus::Ok, "1 result"));
    let done = rows(&state);
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].result(), Some((ToolStatus::Ok, "1 result")));
}

#[test]
fn a_result_is_paired_once_and_only_with_a_known_call() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "list_dir", "~"));
    state.apply(turn, result(2, ToolStatus::Ok, "stranger"));
    assert_eq!(rows(&state)[0].result(), None);
    state.apply(turn, result(1, ToolStatus::Denied, "first"));
    state.apply(turn, result(1, ToolStatus::Ok, "second"));
    assert_eq!(
        rows(&state)[0].result(),
        Some((ToolStatus::Denied, "first"))
    );
    assert_eq!(rows(&state).len(), 1);
}

#[test]
fn a_call_announced_twice_is_one_row() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(7, "find_dir", "a"));
    state.apply(turn, call(7, "find_dir", "b"));
    let all = rows(&state);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].summary(), "a");
}

#[test]
fn a_tool_event_counts_as_activity_and_a_row_does_not_start_the_answer() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, StreamEvent::Slow);
    assert!(state.waiting_text().is_some());
    state.apply(turn, call(1, "find_dir", "x"));
    assert_eq!(state.phase(), Phase::Waiting { slow: false });
    assert_eq!(state.messages().count(), 1);
}

#[test]
fn a_row_sits_before_the_answer_it_belongs_to() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "find_dir", "x"));
    state.apply(turn, result(1, ToolStatus::Ok, "ok"));
    state.apply(turn, delta("Found"));
    // A second call in the middle of the answer is still shown above it, and
    // the answer stays one message.
    state.apply(turn, call(2, "list_dir", "~"));
    state.apply(turn, delta(" it."));
    state.apply(turn, result(2, ToolStatus::Ok, "ok"));
    state.set_usage_config(crate::core::ai::config::UsageConfig::without_line());
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let kinds: Vec<&str> = state
        .entries()
        .iter()
        .map(|e| match e {
            Entry::Message(m) if m.role == Role::User => "user",
            Entry::Message(_) => "assistant",
            Entry::Tool(_) => "tool",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["user", "tool", "tool", "assistant"]);
    let answer = state.messages().last().unwrap();
    assert_eq!(answer.text, "Found it.");
}

#[test]
fn a_call_that_never_got_its_result_ends_as_an_error_row() {
    for end in [
        StreamEvent::Done(Finish::Stop),
        StreamEvent::Error(ChatError::Interrupted),
    ] {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "go");
        state.apply(turn, call(1, "find_dir", "x"));
        state.apply(turn, end);
        assert_eq!(
            rows(&state)[0].result(),
            Some((ToolStatus::Error, tool::NO_RESULT))
        );
    }
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "find_dir", "x"));
    state.cancel();
    assert_eq!(
        rows(&state)[0].result(),
        Some((ToolStatus::Error, tool::NO_RESULT))
    );
}

#[test]
fn tool_events_of_another_turn_or_after_the_end_change_nothing() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "find_dir", "x"));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let before = state.entries().to_vec();
    state.apply(turn, result(1, ToolStatus::Ok, "late"));
    state.apply(turn, call(2, "find_dir", "late"));
    state.apply(turn + 1, call(3, "find_dir", "other"));
    assert_eq!(state.entries(), before);
}

#[test]
fn rows_are_not_stored_not_sent_and_not_counted() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "first");
    state.apply(turn, call(1, "find_dir", "x"));
    state.apply(turn, result(1, ToolStatus::Ok, "ok"));
    state.apply(turn, delta("answer"));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let stored = std::mem::take(&mut state.outbox);
    let saved: Vec<_> = stored.iter().map(|m| (m.role, &*m.text)).collect();
    assert_eq!(saved, [(Role::User, "first"), (Role::Assistant, "answer")]);
    assert_eq!(state.messages().count(), 2);
    let (_, request) = sent(&mut state, "second");
    let roles: Vec<_> = request
        .messages
        .iter()
        .map(|m| (m.role, &*m.content))
        .collect();
    assert_eq!(
        roles,
        [
            (Role::User, "first"),
            (Role::Assistant, "answer"),
            (Role::User, "second")
        ]
    );
}

#[test]
fn text_that_imitates_a_row_is_plain_answer_text() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    let fake = "» find_dir curso-rust\n  ok: 1 result";
    state.apply(turn, delta(fake));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert!(rows(&state).is_empty());
    let lines = transcript::build(&state, 60);
    let imitation: Vec<_> = lines
        .iter()
        .filter(|l| l.text.contains("find_dir"))
        .collect();
    assert_eq!(imitation.len(), 1);
    assert_eq!(imitation[0].kind, LineKind::Assistant);
    assert!(
        lines
            .iter()
            .all(|l| !matches!(l.kind, LineKind::Tool | LineKind::ToolAlert))
    );
}

fn texts_of(state: &ChatState, width: usize) -> Vec<(LineKind, String)> {
    transcript::build(state, width)
        .into_iter()
        .filter(|l| {
            matches!(
                l.kind,
                LineKind::Tool | LineKind::ToolAlert | LineKind::Running | LineKind::Live
            )
        })
        .map(|l| (l.kind, l.text))
        .collect()
}

#[test]
fn a_call_row_and_a_result_row_read_as_a_pair() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "find_dir", "curso-rust"));
    assert_eq!(
        texts_of(&state, 40),
        [(LineKind::Tool, "» find_dir curso-rust".to_owned())]
    );
    state.apply(turn, result(1, ToolStatus::Ok, "1 result"));
    assert_eq!(
        texts_of(&state, 40),
        [
            (LineKind::Tool, "» find_dir curso-rust".to_owned()),
            (LineKind::Tool, "  ok: 1 result".to_owned()),
        ]
    );
}

#[test]
fn error_and_denied_results_draw_as_alerts() {
    for (status, word) in [(ToolStatus::Error, "error"), (ToolStatus::Denied, "denied")] {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "go");
        state.apply(turn, call(1, "run_in_pane", "ls"));
        state.apply(turn, result(1, status, ""));
        assert_eq!(
            texts_of(&state, 40)[1],
            (LineKind::ToolAlert, format!("  {word}"))
        );
    }
}

#[test]
fn row_text_is_literal_wrapped_and_never_code() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, call(1, "read_file", "```\n# x"));
    state.apply(turn, result(1, ToolStatus::Ok, "```"));
    let lines = transcript::build(&state, 12);
    assert!(lines.iter().all(|l| l.kind != LineKind::Code));
    let rows = texts_of(&state, 12);
    assert!(
        rows.iter().all(|(_, t)| t.chars().count() <= 12),
        "{rows:?}"
    );
    assert!(rows[0].1.starts_with("» read_file"));
}

#[test]
fn the_locality_of_an_engine_comes_from_its_adapter_kind() {
    use crate::core::ai::tools::Locality;
    assert_eq!(engine::locality("ollama"), Some(Locality::Local));
    for cli in ["claude", "codex", "gemini", "opencode"] {
        assert_eq!(engine::locality(cli), Some(Locality::Cloud), "{cli}");
    }
    assert_eq!(engine::locality("nothing"), None);
    // The model name is not an input: a request for ollama with a cloud-like
    // model, or a CLI with a local-like one, keeps its engine's locality.
    let request = |engine: &str, model: &str| ChatRequest {
        local_only: None,
        connectors: None,
        drive_grant: None,
        cache: Default::default(),
        families: crate::core::ai::tools::registry::FamilySet::LEGACY,
        engine: engine.into(),
        model: Some(model.into()),
        system: SYSTEM.into(),
        memory: None,
        tools: Tools::Off,
        messages: Vec::new(),
        ollama: Default::default(),
        github_read: false,
        shell_blocked: false,
        typed: Vec::new(),
        cloud: None,
    };
    for (req, want) in [
        (request("ollama", "claude-sonnet"), Locality::Local),
        (request("claude", "llama3:8b"), Locality::Cloud),
    ] {
        assert_eq!(engine::locality(&req.engine), Some(want));
    }
    let _ = ready();
}

fn live(id: u64, lines: &[&str]) -> StreamEvent {
    StreamEvent::ToolLive {
        id: CallId(id),
        lines: lines.iter().map(|&line| line.to_owned()).collect(),
    }
}

/// A turn whose `run_command` runs, started at the instant given back.
fn running(state: &mut ChatState) -> (u64, std::time::Instant) {
    let (turn, _) = sent(state, "test it");
    state.apply(turn, call(1, "run_command", "cargo test"));
    let start = std::time::Instant::now();
    state.apply_at(turn, live(1, &[]), start);
    (turn, start)
}

#[test]
fn a_running_command_shows_its_last_lines_until_its_result() {
    let mut state = chat();
    let (turn, start) = running(&mut state);
    state.apply_at(turn, live(1, &["one", "two"]), start + secs(3));
    let shown = texts_of(&state, 60);
    let at = shown.iter().position(|(_, t)| t == "  running").unwrap();
    assert_eq!(shown[at].0, LineKind::Running);
    assert_eq!(shown[at - 1].1, "» run_command cargo test");
    assert_eq!(shown[at + 1], (LineKind::Live, "  ┊ one".to_owned()));
    assert_eq!(shown[at + 2], (LineKind::Live, "  ┊ two".to_owned()));
    // The time counts from the start, not from the latest lines.
    assert_eq!(state.live_since(), Some(start));
    assert_eq!(state.running_command(), Some("cargo test"));
    state.apply(turn, result(1, ToolStatus::Ok, "exit code 0 after 3.0s"));
    let done = texts_of(&state, 60);
    assert!(
        !done
            .iter()
            .any(|(k, _)| matches!(k, LineKind::Running | LineKind::Live))
    );
    assert!(
        done.iter()
            .any(|(_, t)| t == "  ok: exit code 0 after 3.0s")
    );
    assert_eq!((state.live_since(), state.running_command()), (None, None));
}

#[test]
fn a_live_line_is_cut_to_a_narrow_pane_with_wide_characters() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    state.apply(turn, live(1, &["漢字漢字漢字漢字", "a\tb"]));
    for width in [1, 5, 9, 14] {
        for (kind, text) in texts_of(&state, width) {
            if kind == LineKind::Live {
                assert!(wrap::text_width(&text) <= width.max(5), "{width}: {text:?}");
                assert!(!text.contains('\t'));
            }
        }
    }
    let shown = texts_of(&state, 9);
    assert_eq!(
        shown.iter().filter(|(k, _)| *k == LineKind::Live).count(),
        2
    );
}

#[test]
fn a_command_that_is_cancelled_or_cut_by_the_turn_says_it_was_stopped() {
    for cancels in [true, false] {
        let mut state = chat();
        let (turn, _) = running(&mut state);
        if cancels {
            state.cancel();
        } else {
            state.apply(turn, StreamEvent::Error(ChatError::Interrupted));
        }
        assert_eq!(
            rows(&state)[0].result(),
            Some((ToolStatus::Error, tool::STOPPED))
        );
        assert_eq!(state.live_since(), None);
    }
}

#[test]
fn live_lines_do_not_move_a_scrolled_transcript() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "go");
    state.apply(turn, delta("alpha\nbravo\ncharlie"));
    state.apply(turn, call(1, "run_command", "cargo test"));
    state.apply(turn, live(1, &[]));
    // The user reads the answer, which stands under the running row.
    let lines = state.lines(60);
    let top = lines.iter().position(|l| l.text == "bravo").unwrap();
    state.set_scroll(transcript::Scroll::Pinned(top));
    let at = |state: &ChatState| {
        let transcript::Scroll::Pinned(top) = state.scroll() else {
            panic!("it follows");
        };
        state.lines(60)[top].text.clone()
    };
    state.apply(turn, live(1, &["one", "two", "three"]));
    assert_eq!(at(&state), "bravo");
    state.apply(turn, result(1, ToolStatus::Ok, "exit code 0"));
    assert_eq!(at(&state), "bravo");
    // Above the row nothing moves either.
    state.set_scroll(transcript::Scroll::Pinned(0));
    let first = at(&state);
    state.apply(turn, call(2, "run_command", "ls"));
    state.apply(turn, live(2, &["x"]));
    assert_eq!(at(&state), first);
}

#[test]
fn live_lines_after_the_result_change_nothing() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    state.apply(turn, result(1, ToolStatus::Ok, "done"));
    state.apply(turn, live(1, &["late"]));
    assert!(!texts_of(&state, 60).iter().any(|(_, t)| t.contains("late")));
    assert_eq!(state.live_since(), None);
}

fn secs(n: u64) -> std::time::Duration {
    std::time::Duration::from_secs(n)
}

// Two runs that change the same files say the same words, and both are said.
#[test]
fn the_files_of_a_command_are_told_each_time() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    let line = format!("{FILES_NOTICE}changed a");
    for _ in 0..2 {
        state.apply(turn, StreamEvent::Notice(line.clone()));
        state.apply(turn, StreamEvent::Notice("other".to_owned()));
    }
    let shown = transcript::build(&state, 60);
    let said = |part: &str| shown.iter().filter(|row| row.text.contains(part)).count();
    assert_eq!((said("changed a"), said("other")), (2, 1));
}

// Every command says why it ran without a prompt, the same words or not.
#[test]
fn why_a_command_ran_without_asking_is_said_each_time() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    for _ in 0..2 {
        let why = "ran without asking: you asked for it".to_owned();
        state.apply(turn, StreamEvent::Notice(why));
        state.apply(turn, StreamEvent::Notice("other".to_owned()));
    }
    let shown = transcript::build(&state, 60);
    let said = |part: &str| shown.iter().filter(|row| row.text.contains(part)).count();
    assert_eq!((said("you asked for it"), said("other")), (2, 1));
}

// The program ended and its files are being looked at: a cancel stops nothing.
#[test]
fn a_cancel_after_the_program_ended_does_not_say_it_was_stopped() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    state.apply(turn, StreamEvent::ToolEnded { id: CallId(1) });
    assert_eq!(state.running_command(), None);
    state.cancel();
    assert_eq!(
        rows(&state)[0].result(),
        Some((ToolStatus::Error, tool::NO_RESULT))
    );
}

// A folder left out is there run after run: the user is told of it once, and
// again only when another appears. What could not be looked into is said
// every time.
#[test]
fn a_folder_left_out_is_told_once_a_conversation() {
    let mut state = chat();
    let (turn, _) = running(&mut state);
    let skipped = |names: &str| format!("{FILES_SKIPPED}{names}");
    let unread = skipped("could not look inside \"x\"");
    let still = skipped("could still not look inside \"y, z\"");
    for line in [
        still.clone(),
        still.clone(),
        skipped("target"),
        skipped("target"),
        unread.clone(),
        unread.clone(),
        skipped(".venv, target"),
        skipped(".venv"),
        skipped("target"),
    ] {
        state.apply(turn, StreamEvent::Notice(line));
    }
    let said: Vec<&str> = (state.entries().iter())
        .filter_map(|entry| match entry {
            Entry::System(line) => line.strip_prefix(FILES_SKIPPED),
            _ => None,
        })
        .collect();
    let unread = "could not look inside \"x\"";
    let still = "could still not look inside \"y, z\"";
    assert_eq!(said, [still, "target", unread, unread, ".venv, target"]);
}
