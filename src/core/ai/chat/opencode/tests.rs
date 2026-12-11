use super::super::engine::{ChatError, Finish};
use super::super::stream::{CLI_LINE_CAP, ERROR_CAP};
use super::*;

const PLAIN: &str = include_str!("../../../../../tests/fixtures/opencode/plain.jsonl");
const TWO_TEXTS: &str = include_str!("../../../../../tests/fixtures/opencode/two-texts.jsonl");
const ERROR: &str = include_str!("../../../../../tests/fixtures/opencode/error.jsonl");
const TOOL_USE: &str = include_str!("../../../../../tests/fixtures/opencode/tool-use.jsonl");

fn delta(text: &str) -> StreamEvent {
    StreamEvent::Delta(text.into())
}

fn done() -> StreamEvent {
    StreamEvent::Done(Finish::Stop)
}

fn failed(text: &str) -> StreamEvent {
    StreamEvent::Error(ChatError::Failed(text.into()))
}

/// Feeds `chunks` in order, then ends the stream.
fn run(chunks: &[&[u8]]) -> Vec<StreamEvent> {
    let mut decoder = OpencodeDecoder::new();
    let mut events: Vec<StreamEvent> = chunks.iter().flat_map(|c| decoder.feed(c)).collect();
    events.extend(decoder.finish());
    events
}

fn whole(text: &str) -> Vec<StreamEvent> {
    run(&[text.as_bytes()])
}

#[test]
fn a_plain_answer_is_one_delta_and_a_stop_at_the_end_of_the_stream() {
    assert_eq!(whole(PLAIN), [delta("ok"), done()]);
}

#[test]
fn no_event_ends_the_turn_before_the_stream_does() {
    let mut decoder = OpencodeDecoder::new();
    assert_eq!(decoder.feed(PLAIN.as_bytes()), [delta("ok")]);
    assert_eq!(decoder.finish(), [done()]);
}

#[test]
fn a_second_text_part_starts_a_new_paragraph() {
    assert_eq!(
        whole(TWO_TEXTS),
        [delta("Hello"), delta("\n\nThere"), done()]
    );
}

#[test]
fn the_chunking_does_not_change_the_events() {
    let bytes = PLAIN.as_bytes();
    let chunks: Vec<&[u8]> = bytes.chunks(7).collect();
    assert_eq!(run(&chunks), whole(PLAIN));
}

#[test]
fn an_error_event_fails_the_turn_with_its_message() {
    assert_eq!(
        whole(ERROR),
        [failed("Model unavailable: ollama/nonexist:1b")]
    );
}

#[test]
fn an_error_after_some_text_keeps_the_text_and_fails() {
    let text = format!("{PLAIN}{ERROR}");
    assert_eq!(
        whole(&text),
        [delta("ok"), failed("Model unavailable: ollama/nonexist:1b")]
    );
}

#[test]
fn an_error_without_a_message_still_says_something() {
    let events = whole("{\"type\":\"error\",\"error\":{}}\n");
    assert_eq!(events, [failed("engine error")]);
}

#[test]
fn a_long_error_message_is_capped() {
    let long = "x".repeat(ERROR_CAP * 2);
    let line = format!("{{\"type\":\"error\",\"error\":{{\"message\":\"{long}\"}}}}\n");
    let events = whole(&line);
    let [StreamEvent::Error(ChatError::Failed(text))] = events.as_slice() else {
        panic!("one failure expected");
    };
    assert_eq!(text.chars().count(), ERROR_CAP);
}

#[test]
fn a_tool_event_ends_the_turn_with_a_refusal() {
    assert_eq!(whole(TOOL_USE), [failed(TOOL_REFUSED)]);
}

#[test]
fn an_event_kind_it_does_not_know_fails_closed() {
    for kind in ["permission", "patch", "agent", "something_new"] {
        let line = format!("{{\"type\":\"{kind}\"}}\n");
        assert_eq!(whole(&line), [failed(UNKNOWN_EVENT)], "{kind}");
    }
}

#[test]
fn a_known_harmless_event_is_skipped() {
    let line = "{\"type\":\"step_finish\"}\n";
    assert_eq!(whole(&format!("{line}{PLAIN}")), [delta("ok"), done()]);
}

#[test]
fn noise_that_is_not_json_is_ignored_and_broken_json_fails() {
    assert_eq!(
        whole(&format!("warning: x\n{PLAIN}")),
        [delta("ok"), done()]
    );
    assert_eq!(whole("{\"type\":\n"), [failed("malformed stream data")]);
}

#[test]
fn a_stream_with_no_text_and_no_error_was_interrupted() {
    assert_eq!(whole(""), [StreamEvent::Error(ChatError::Interrupted)]);
    let start = "{\"type\":\"step_start\"}\n";
    assert_eq!(whole(start), [StreamEvent::Error(ChatError::Interrupted)]);
}

#[test]
fn nothing_follows_the_end_of_the_turn() {
    let mut decoder = OpencodeDecoder::new();
    decoder.feed(ERROR.as_bytes());
    assert_eq!(decoder.feed(PLAIN.as_bytes()), []);
    assert_eq!(decoder.finish(), []);
}

#[test]
fn a_line_over_the_cap_fails_the_turn() {
    let long = "a".repeat(CLI_LINE_CAP + 1);
    assert_eq!(
        whole(&format!("{long}\n")),
        [failed("stream line over the size limit")]
    );
}

#[test]
fn the_config_denies_every_action_and_has_no_other_permission() {
    let config: serde_json::Value = serde_json::from_str(CONFIG).unwrap();
    assert_eq!(
        config["permissions"],
        serde_json::json!([{"action": "*", "resource": "*", "effect": "deny"}])
    );
}

#[test]
fn the_pinned_variables_turn_off_project_config_and_autoupdate() {
    let names: Vec<&str> = ENV.iter().map(|(name, _)| *name).collect();
    for name in [
        "OPENCODE_DISABLE_PROJECT_CONFIG",
        "OPENCODE_CONFIG_PROJECT_DISABLE",
        "OPENCODE_DISABLE_AUTOUPDATE",
    ] {
        assert!(names.contains(&name), "{name}");
    }
    assert!(ENV.iter().all(|(name, _)| name.starts_with("OPENCODE_")));
}

#[test]
fn the_version_gate_accepts_only_major_two() {
    assert_eq!(unsupported_version(Some("opencode v2.2.2")), None);
    assert_eq!(unsupported_version(Some("2.0.0")), None);
    assert_eq!(
        unsupported_version(Some("1.17.13")).as_deref(),
        Some("1.17.13")
    );
    assert_eq!(
        unsupported_version(Some("v3.0.1")).as_deref(),
        Some("3.0.1")
    );
    // An unknown version is refused too: the pinned flags are v2's.
    assert_eq!(unsupported_version(None).as_deref(), Some("unknown"));
    assert_eq!(
        unsupported_version(Some("garbage")).as_deref(),
        Some("unknown")
    );
}
