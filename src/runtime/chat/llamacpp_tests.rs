//! The tool loop on the OpenAI wire (llama.cpp) against a scripted fake
//! server, reusing the fake of `ollama_tests`. These drive `tool_turn_with`
//! directly; llamacpp is in `MCP_VERIFIED`, so the dispatch tests cover the live path too.

// What only the Linux-only tests use is dead code elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use serde_json::{Value, json};

use super::{
    ollama::{NO_TOOLS_NOTICE, OLLAMA_NO_TOOLS_NOTICE, Profile, tool_turn, tool_turn_with},
    ollama_tests::{Lab, OK_HEAD, Step, ask, direct, fake, lab, text},
    tests::done,
    *,
};
use crate::core::ai::chat::engine::ToolStatus;
use crate::core::ai::chat::leaked_thinking::HOLD_CAP;

/// An SSE reply made of `chunks`, then `[DONE]`.
pub(super) fn sse(chunks: &[Value]) -> Step {
    let body: String = chunks.iter().map(|c| format!("data: {c}\n\n")).collect();
    Step::Reply(format!("{OK_HEAD}{body}data: [DONE]\n\n").into_bytes())
}

pub(super) fn chunk(delta: Value, finish: Option<&str>) -> Value {
    json!({"choices": [{"index": 0, "delta": delta, "finish_reason": finish}]})
}

/// A reply with plain text.
pub(super) fn sse_text(content: &str) -> Step {
    sse(&[
        chunk(json!({"content": content}), None),
        chunk(json!({}), Some("stop")),
    ])
}

/// A reply that calls one tool, with the arguments as a JSON string and `id`
/// as the call id (none when `None`).
pub(super) fn sse_call(name: &str, arguments: &str, id: Option<&str>) -> Step {
    let mut call = json!({"index": 0, "type": "function",
        "function": {"name": name, "arguments": arguments}});
    if let Some(id) = id {
        call["id"] = json!(id);
    }
    sse(&[
        chunk(json!({"tool_calls": [call]}), None),
        chunk(json!({}), Some("tool_calls")),
    ])
}

/// Runs one turn on `profile` and returns every event.
async fn turn(lab: &Lab, port: u16, profile: Profile, tools: bool) -> Vec<StreamEvent> {
    let (tx, mut rx, dispatch) = direct(lab);
    let request = ask(lab, tools);
    // Drained while the turn runs: a long reply fills the channel.
    let run = async {
        tool_turn_with(profile, &request, port, dispatch, &Timeouts::SERVER, &tx).await;
        drop(tx);
    };
    let drain = async {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            // The read reports are timing, not content.
            if event != StreamEvent::Reading {
                events.push(event);
            }
        }
        events
    };
    tokio::join!(run, drain).1
}

// Wires are not mixed ---------------------------------------------------------

#[tokio::test]
async fn the_ollama_profile_posts_to_api_chat_and_tool_turn_delegates_to_it() {
    let fake = fake(vec![text("hi")]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::Ollama, true).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);

    let (tx, mut rx, dispatch) = direct(&lab);
    tool_turn(
        &ask(&lab, true),
        fake.port,
        dispatch,
        &Timeouts::SERVER,
        &tx,
    )
    .await;
    drop(tx);
    assert!(rx.recv().await.is_some());
    assert_eq!(fake.paths(), ["/api/chat", "/api/chat"]);
    let bodies = fake.bodies();
    assert_eq!(bodies[0], bodies[1], "tool_turn is tool_turn_with(Ollama)");
}

#[tokio::test]
async fn the_openai_profile_posts_to_chat_completions_with_the_openai_body() {
    let fake = fake(vec![sse_text("hi")]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);
    assert_eq!(fake.paths(), ["/v1/chat/completions"]);
    let body = &fake.bodies()[0];
    assert_eq!(body["stream"], true);
    assert!(body["tools"].is_array(), "tools are offered");
    assert!(body.get("think").is_none());
}

// One round -------------------------------------------------------------------

#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_openai_round_runs_the_call_and_echoes_the_server_id() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc123")),
        sse_text("Found it"),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(events.len(), 4, "{events:?}");
    assert!(matches!(&events[0], StreamEvent::ToolCall { name, .. } if name == "find_dir"));
    assert!(matches!(
        &events[1],
        StreamEvent::ToolResult {
            status: ToolStatus::Ok,
            ..
        }
    ));
    assert_eq!(events[2], StreamEvent::Delta("Found it".into()));
    assert_eq!(fake.paths(), ["/v1/chat/completions"; 2]);
    let messages = fake.bodies()[1]["messages"].as_array().unwrap().clone();
    let n = messages.len();
    assert_eq!(messages[n - 2]["tool_calls"][0]["id"], "abc123");
    assert_eq!(
        messages[n - 2]["tool_calls"][0]["function"]["arguments"],
        "{\"query\":\"curso\"}"
    );
    assert_eq!(messages[n - 1]["role"], "tool");
    assert_eq!(messages[n - 1]["tool_call_id"], "abc123");
    assert!(
        messages[n - 1]["content"]
            .as_str()
            .unwrap()
            .contains("curso-rust")
    );
}

// A tool call written as text gets one reminder on this wire too (#427): one
// more request in the same turn, and the text itself is never run.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_tool_call_written_as_text_gets_one_reminder_on_the_openai_wire() {
    let fake = fake(vec![
        sse_text(&written("find_dir")),
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc")),
        sse_text("Found it"),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(reminders(&events), 1, "{events:?}");
    assert_eq!(tool_calls(&events), 1, "only the real call runs");
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 3);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "assistant");
    assert_eq!(messages[n - 2]["content"], written("find_dir"));
    assert!(messages[n - 2].get("tool_calls").is_none());
    assert_eq!(messages[n - 1]["role"], "user");
    assert_eq!(
        messages[n - 1]["content"],
        crate::core::ai::chat::text_call::reminder("find_dir")
    );
    assert!(bodies[1]["tools"].is_array(), "the reminder offers tools");
}

// Reasoning leaked into the answer after a tool round (#428): the text before
// a bare `</think>` goes out as reasoning, the rest as the answer.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn reasoning_leaked_after_a_tool_round_is_split_on_the_openai_wire() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc")),
        sse_text("So the path is curso.\n</think>\n\nFound it"),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let n = events.len();
    assert_eq!(
        events[n - 3..],
        [
            StreamEvent::ThinkingDelta("So the path is curso.".into()),
            StreamEvent::Delta("Found it".into()),
            done(),
        ],
        "{events:?}"
    );
    assert_eq!(fake.bodies().len(), 2);
}

// Past `HOLD_CAP` held bytes a post-tool answer streams (#438): the hold ends,
// so a `</think>` the answer writes later stays in it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_long_post_tool_answer_streams_past_the_hold_cap_and_keeps_a_later_close_tag() {
    let long = "a".repeat(HOLD_CAP + 1);
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc")),
        sse(&[
            chunk(json!({"content": long}), None),
            chunk(json!({"content": "Close it with </think>."}), None),
            chunk(json!({}), Some("stop")),
        ]),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let n = events.len();
    assert_eq!(
        events[n - 3..],
        [
            StreamEvent::Delta(long),
            StreamEvent::Delta("Close it with </think>.".into()),
            done(),
        ],
        "{:?}",
        &events[n - 2..]
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, StreamEvent::ThinkingDelta(_))),
        "nothing moves to reasoning"
    );
}

// Rejected tools --------------------------------------------------------------

fn notices(events: &[StreamEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Notice(line) => Some(line.as_str()),
            _ => None,
        })
        .collect()
}

/// The recorded reply of a server started with `--no-jinja` (F3).
fn no_jinja() -> Step {
    Step::Reply(include_bytes!("../../../tests/fixtures/llamacpp/no-jinja-tools.http").to_vec())
}

#[test]
fn the_openai_profile_rejects_only_4xx_and_5xx_that_name_the_jinja_flag() {
    for text in [
        "HTTP 400: tools param requires --jinja flag",
        "HTTP 422: start it with --JINJA",
        "HTTP 500: {\"error\":{\"message\":\"tools param requires --jinja flag\"}}",
    ] {
        assert!(Profile::OpenAi.rejected(text), "{text}");
    }
    for text in [
        "HTTP 500: boom",
        "HTTP 400: tools are not supported",
        "HTTP 422: unprocessable, Jinja template",
        "HTTP 500: Jinja Exception: Conversation roles must alternate user/assistant",
        "HTTP 404: model not found",
        "HTTP 200: tools",
        "the stream broke: tools",
        "stream error: jinja",
    ] {
        assert!(!Profile::OpenAi.rejected(text), "{text}");
    }
}

#[test]
fn the_ollama_profile_takes_only_the_no_tools_400_and_has_its_own_notice() {
    assert!(
        Profile::Ollama
            .rejected("HTTP 400: {\"error\":\"\\\"gemma2:2b\\\" does not support tools\"}")
    );
    assert!(Profile::Ollama.rejected("HTTP 400: {\"error\":\"Does Not Support TOOLS\"}"));
    assert!(!Profile::Ollama.rejected("HTTP 400: nope"));
    // Several missing capabilities come joined by a newline (Ollama
    // images.go): tools first still falls back; a model that cannot chat
    // at all does not.
    assert!(
        Profile::Ollama.rejected(r#"HTTP 400: {"error":"m does not support tools\nthinking"}"#)
    );
    assert!(
        !Profile::Ollama.rejected(r#"HTTP 400: {"error":"m does not support completion\ntools"}"#)
    );
    assert!(Profile::Ollama.rejected(r#"HTTP 400: {"x":1,"error":"m does not support tools"}"#));
    assert!(!Profile::Ollama.rejected("HTTP 400"));
    assert!(!Profile::Ollama.rejected("HTTP 400: {\"error\":\"does not support chat\"}"));
    assert!(!Profile::Ollama.rejected("HTTP 500: {\"error\":\"does not support tools\"}"));
    assert!(!Profile::Ollama.rejected("HTTP 500: tools param requires --jinja flag"));
    assert!(!Profile::Ollama.rejected("HTTP 422: tools"));
    assert_eq!(Profile::Ollama.notice(), Some(OLLAMA_NO_TOOLS_NOTICE));
    assert_eq!(Profile::OpenAi.notice(), Some(NO_TOOLS_NOTICE));
    assert_eq!(
        OLLAMA_NO_TOOLS_NOTICE,
        "Ollama says this model does not support tools: answering as plain text"
    );
}

#[tokio::test]
async fn the_recorded_no_jinja_reply_retries_once_as_text_with_one_notice() {
    let fake = fake(vec![no_jinja(), sse_text("plain answer")]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(
        events,
        [
            StreamEvent::Notice(NO_TOOLS_NOTICE.into()),
            StreamEvent::Delta("plain answer".into()),
            done()
        ]
    );
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0]["tools"].is_array());
    assert!(bodies[1].get("tools").is_none());
    assert_eq!(bodies[1]["messages"][0]["content"], "be brief");
    assert_eq!(fake.paths(), ["/v1/chat/completions"; 2]);
}

#[tokio::test]
async fn a_4xx_or_5xx_naming_the_jinja_flag_retries() {
    for (code, body) in [
        (400, "tools param requires --jinja flag"),
        (422, "needs --jinja"),
        (500, "tools param requires --jinja flag"),
    ] {
        let fake = fake(vec![
            super::ollama_tests::status(code, body),
            sse_text("ok"),
        ])
        .await;
        let lab = lab(fake.port);
        let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
        assert_eq!(notices(&events), [NO_TOOLS_NOTICE], "{code}");
        assert_eq!(fake.bodies().len(), 2, "{code}");
    }
}

#[tokio::test]
async fn a_template_exception_or_a_tools_400_is_the_real_error_with_no_retry() {
    for (code, body) in [
        (500, "Jinja Exception: Conversation roles must alternate"),
        (400, "tools[0].function.parameters is invalid"),
    ] {
        let fake = fake(vec![super::ollama_tests::status(code, body)]).await;
        let lab = lab(fake.port);
        let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
        assert!(
            matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.contains(body)),
            "{code}: {events:?}"
        );
        assert!(notices(&events).is_empty(), "{code}");
        assert_eq!(fake.bodies().len(), 1, "{code}");
    }
}

#[tokio::test]
async fn an_unrelated_500_is_an_error_with_no_retry_and_no_notice() {
    let fake = fake(vec![super::ollama_tests::status(500, "out of memory")]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 500")),
        "{events:?}"
    );
    assert!(notices(&events).is_empty());
    assert_eq!(fake.bodies().len(), 1);
}

#[tokio::test]
async fn the_retry_is_made_once() {
    let fake = fake(vec![no_jinja()]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(fake.bodies().len(), 2, "one retry, not a loop");
    assert!(matches!(events.last(), Some(StreamEvent::Error(_))));
    assert_eq!(notices(&events).len(), 1);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_rejection_after_a_round_is_an_error_without_retry_or_notice() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("a")),
        no_jinja(),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 500")),
        "{events:?}"
    );
    assert!(notices(&events).is_empty());
    assert_eq!(fake.bodies().len(), 2);
}

#[tokio::test]
async fn an_in_stream_error_never_matches() {
    let step = Step::Reply(
        format!(
            "{OK_HEAD}data: {}\n\n",
            json!({"error": {"message": "tools exploded"}})
        )
        .into_bytes(),
    );
    let fake = fake(vec![step]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(_))),
        "{events:?}"
    );
    assert_eq!(fake.bodies().len(), 1);
    assert!(notices(&events).is_empty());
}

// Routing ---------------------------------------------------------------------

use super::ollama_tests::{finish, next_call, pane, reminders, tool_calls, written};
use crate::core::ai::jail::{JailOff, JailSupport};

/// The request of `ask` for another engine.
fn ask_engine(lab: &Lab, engine: &str, tools: bool) -> ChatRequest {
    let mut req = ask(lab, tools);
    req.engine = engine.into();
    req.model = Some("qwen2.5-7b-instruct".into());
    req
}

#[test]
fn only_ollama_and_llamacpp_get_in_process_tools() {
    let env = CliEnv::from_env(JailSupport::Unavailable(JailOff::NotProbed));
    let lab_request = |engine: &str| {
        let mut req = super::tests::request("");
        req.engine = engine.into();
        req.tools = Tools::On {
            origin: None,
            external: Default::default(),
            mcp: None,
        };
        req
    };
    assert!(wires_tools(&env, &lab_request("ollama")));
    assert!(wires_tools(&env, &lab_request("llamacpp")));
    assert!(!wires_tools(&env, &lab_request("lmstudio")));
    assert!(!wires_tools(&env, &lab_request("vllm")));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_llamacpp_turn_with_tools_runs_the_loop_on_the_openai_wire() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc")),
        sse_text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats
        .send(pane(1), 1, ask_engine(&lab, "llamacpp", true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(tool_calls(&events), 1, "{events:?}");
    assert_eq!(events.last(), Some(&done()));
    assert_eq!(fake.paths(), ["/v1/chat/completions"; 2]);
    assert!(fake.bodies()[0]["tools"].is_array());
    // The tools run in-process: there is no MCP session for the pane.
    assert!(lab.chats.session(pane(1)).is_none());
}

#[tokio::test]
async fn llamacpp_with_tools_off_stays_a_plain_text_turn() {
    let fake = fake(vec![sse_text("hi")]).await;
    let mut lab = lab(fake.port);
    lab.chats
        .send(pane(1), 1, ask_engine(&lab, "llamacpp", false));
    let events = finish(&mut lab.rx).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);
    assert!(fake.bodies()[0].get("tools").is_none());
}

#[tokio::test]
async fn lmstudio_and_vllm_stay_text_only_even_with_tools_on() {
    for engine in ["lmstudio", "vllm"] {
        let fake = fake(vec![sse_text("hi")]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, ask_engine(&lab, engine, true));
        let events = finish(&mut lab.rx).await;
        assert_eq!(
            events,
            [StreamEvent::Delta("hi".into()), done()],
            "{engine}"
        );
        assert!(fake.bodies()[0].get("tools").is_none(), "{engine}");
        assert_eq!(fake.paths(), ["/v1/chat/completions"], "{engine}");
    }
}

// The loop on the OpenAI wire -------------------------------------------------

use std::{sync::atomic::Ordering, time::Duration};

use tokio::time::timeout;

use crate::core::ai::{
    chat::{
        ChatState, Entry, SendOutcome,
        approval::ApprovalAsk,
        engine::{Availability, Decision, Role},
    },
    tools::registry::{Family, FamilySet},
};

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_write_tool_waits_for_the_user_then_continues_with_the_answer() {
    for (decision, expected) in [
        (Decision::Sent, "typed into the user's pane"),
        (
            Decision::Denied("the user declined"),
            "denied: the user declined",
        ),
    ] {
        let fake = fake(vec![
            sse_call(
                "run_in_pane",
                "{\"command\":\"cd ~/dev/curso-rust\"}",
                Some("w1"),
            ),
            sse_text("done"),
        ])
        .await;
        let mut lab = lab(fake.port);
        lab.chats
            .send(pane(1), 4, ask_engine(&lab, "llamacpp", true));
        let (turn, id, approval) = next_call(&mut lab.rx).await;
        assert_eq!(
            approval,
            Some(ApprovalAsk::Run {
                command: "cd ~/dev/curso-rust".into()
            })
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            fake.bodies().len(),
            1,
            "no follow-up while the user decides"
        );
        assert!(lab.chats.decide(pane(1), turn, id, decision));
        let events = finish(&mut lab.rx).await;
        assert_eq!(events.last(), Some(&done()));
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), 2);
        let tool = bodies[1]["messages"]
            .as_array()
            .unwrap()
            .last()
            .unwrap()
            .clone();
        assert_eq!(tool["tool_call_id"], "w1");
        assert!(
            tool["content"].as_str().unwrap().contains(expected),
            "{tool}"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_round_cap_is_8_and_24_with_a_coding_family() {
    for (families, rounds) in [
        (FamilySet::LEGACY, 8),
        (FamilySet::LEGACY.with(Family::Search), 24),
    ] {
        let fake = fake(vec![sse_call(
            "find_dir",
            "{\"query\":\"curso\"}",
            Some("c"),
        )])
        .await;
        let mut lab = lab(fake.port);
        let mut request = ask_engine(&lab, "llamacpp", true);
        request.families = families;
        lab.chats.send(pane(1), 1, request);
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), rounds);
        assert_eq!(
            tool_calls(&events),
            rounds - 1,
            "the last reply's calls do not run"
        );
        let n = events.len();
        assert_eq!(
            events[n - 2],
            StreamEvent::Notice(ollama::CAP_NOTICE.into())
        );
        assert_eq!(events[n - 1], done());
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn tool_messages_are_not_kept_for_the_next_llamacpp_turn() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("h1")),
        sse_text("Found it"),
        sse_text("again"),
    ])
    .await;
    let mut lab = lab(fake.port);
    let ready = Availability::Ready {
        engine: "llamacpp".into(),
        model: Some("qwen2.5-7b-instruct".into()),
    };
    let mut state = ChatState::new(None);
    let SendOutcome::Sent { turn, mut request } = state.send("find the rust course", &ready, "")
    else {
        panic!("send refused");
    };
    request.tools = Tools::On {
        origin: Some(lab.home.clone()),
        external: Default::default(),
        mcp: None,
    };
    lab.chats.send(pane(1), turn, *request);
    for event in finish(&mut lab.rx).await {
        state.apply(turn, event);
    }
    let SendOutcome::Sent { request, .. } = state.send("and now?", &ready, "") else {
        panic!("send refused");
    };
    let texts: Vec<_> = request
        .messages
        .iter()
        .map(|m| (m.role, m.content.as_str()))
        .collect();
    assert_eq!(
        texts,
        [
            (Role::User, "find the rust course"),
            (Role::Assistant, "Found it"),
            (Role::User, "and now?"),
        ]
    );
    assert!(state.entries().iter().any(|e| matches!(e, Entry::Tool(_))));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn cancel_while_the_follow_up_waits_closes_the_socket_and_runs_nothing_more() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("k")),
        Step::Hang,
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats
        .send(pane(1), 1, ask_engine(&lab, "llamacpp", true));
    timeout(Duration::from_secs(10), fake.hung.notified())
        .await
        .expect("the follow-up request arrived");
    lab.chats.cancel(pane(1));
    timeout(Duration::from_secs(10), fake.closed.notified())
        .await
        .expect("the socket closed");
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.connections.load(Ordering::SeqCst), 2);
}

// Recorded b11935 replies -----------------------------------------------------

/// A recorded SSE body served as a 200 reply.
fn recorded(sse: &[u8]) -> Step {
    let mut bytes = OK_HEAD.as_bytes().to_vec();
    bytes.extend_from_slice(sse);
    Step::Reply(bytes)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_recorded_call_and_result_replies_drive_one_full_round() {
    const ID: &str = "JEDIAQavkL8v8oW7odZMfLsZ7CM6ZgAq";
    let fake = fake(vec![
        recorded(include_bytes!(
            "../../../tests/fixtures/llamacpp/qwen2.5-7b-tool-call.sse"
        )),
        recorded(include_bytes!(
            "../../../tests/fixtures/llamacpp/qwen2.5-7b-tool-result.sse"
        )),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let calls: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, StreamEvent::ToolCall { name, .. } if name == "find_dir"))
        .collect();
    let results = events
        .iter()
        .filter(|e| matches!(e, StreamEvent::ToolResult { .. }))
        .count();
    assert_eq!((calls.len(), results), (1, 1), "{events:?}");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::Delta(t) if !t.is_empty()))
    );
    assert_eq!(events.last(), Some(&done()));

    let messages = fake.bodies()[1]["messages"].as_array().unwrap().clone();
    let n = messages.len();
    let call = &messages[n - 2]["tool_calls"][0];
    assert_eq!(call["id"], ID);
    assert_eq!(
        call["function"]["arguments"], "{\"query\":\"src\"}",
        "a JSON string"
    );
    assert_eq!(messages[n - 1]["tool_call_id"], ID);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_call_without_an_id_gets_one_synthesized_for_both_messages() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", None),
        sse_text("ok"),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(events.last(), Some(&done()));
    let messages = fake.bodies()[1]["messages"].as_array().unwrap().clone();
    let n = messages.len();
    assert_eq!(messages[n - 2]["tool_calls"][0]["id"], "call_0_0");
    assert_eq!(messages[n - 1]["tool_call_id"], "call_0_0");
}

// One notice per pane ---------------------------------------------------------

fn system_lines(state: &ChatState) -> usize {
    state
        .entries()
        .iter()
        .filter(|e| matches!(e, Entry::System(line) if line == NO_TOOLS_NOTICE))
        .count()
}

/// Sends one turn on `state` and feeds it the events of the turn.
async fn llamacpp_turn(lab: &mut Lab, state: &mut ChatState, text: &str) {
    let ready = Availability::Ready {
        engine: "llamacpp".into(),
        model: Some("qwen2.5-7b-instruct".into()),
    };
    let SendOutcome::Sent { turn, mut request } = state.send(text, &ready, "") else {
        panic!("send refused");
    };
    request.tools = Tools::On {
        origin: Some(lab.home.clone()),
        external: Default::default(),
        mcp: None,
    };
    lab.chats.send(pane(1), turn, *request);
    for event in finish(&mut lab.rx).await {
        state.apply(turn, event);
    }
}

#[tokio::test]
async fn the_notice_shows_once_per_pane_across_turns() {
    // Every turn is refused once, then answered as text.
    let steps = ["one", "two", "three"]
        .into_iter()
        .flat_map(|answer| [no_jinja(), sse_text(answer)])
        .collect();
    let fake = fake(steps).await;
    let mut lab = lab(fake.port);
    let mut first = ChatState::new(None);
    llamacpp_turn(&mut lab, &mut first, "hello").await;
    llamacpp_turn(&mut lab, &mut first, "again").await;
    assert_eq!(system_lines(&first), 1, "one line in the pane");

    let mut other = ChatState::new(None);
    llamacpp_turn(&mut lab, &mut other, "hello").await;
    assert_eq!(system_lines(&other), 1, "another pane shows its own");
}

// Usage -------------------------------------------------------------------------

#[tokio::test]
async fn the_timings_of_the_finish_chunk_become_one_usage_before_done() {
    let mut finish = chunk(json!({}), Some("stop"));
    finish["timings"] = json!({"prompt_n": 10, "cache_n": 4, "predicted_n": 20});
    let fake = fake(vec![sse(&[chunk(json!({"content": "hi"}), None), finish])]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let [StreamEvent::Delta(_), StreamEvent::Usage(usage), end] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(
        (usage.input, usage.cache_read, usage.output, usage.partial),
        (Some(10), Some(4), Some(20), false)
    );
    assert_eq!((usage.cost_micros, usage.cost_source), (None, None));
    assert_eq!(end, &done());
}

#[tokio::test]
async fn a_server_without_timings_or_usage_gives_no_usage_event() {
    let fake = fake(vec![sse_text("hi")]).await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);
}

pub(super) fn sse_call_with(finish_extra: Value) -> Step {
    let call = json!({"index": 0, "id": "c1", "type": "function",
        "function": {"name": "find_dir", "arguments": "{\"query\":\"curso\"}"}});
    let mut finish = chunk(json!({}), Some("tool_calls"));
    finish
        .as_object_mut()
        .unwrap()
        .extend(finish_extra.as_object().unwrap().clone());
    sse(&[chunk(json!({"tool_calls": [call]}), None), finish])
}

pub(super) fn sse_text_with(finish_extra: Value) -> Step {
    let mut finish = chunk(json!({}), Some("stop"));
    finish
        .as_object_mut()
        .unwrap()
        .extend(finish_extra.as_object().unwrap().clone());
    sse(&[chunk(json!({"content": "Found it"}), None), finish])
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn timings_of_one_round_and_a_usage_object_of_the_next_are_summed() {
    let fake = fake(vec![
        sse_call_with(json!({"timings": {"prompt_n": 10, "cache_n": 4, "predicted_n": 20}})),
        sse_text_with(json!({"usage": {"prompt_tokens": 5, "completion_tokens": 6}})),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let usage = events
        .iter()
        .find_map(|e| match e {
            StreamEvent::Usage(u) => Some((**u).clone()),
            _ => None,
        })
        .expect("a usage event");
    assert_eq!(
        (usage.input, usage.output, usage.cache_read),
        (Some(15), Some(26), Some(4))
    );
    assert!(!usage.partial);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_round_with_neither_timings_nor_usage_makes_the_turn_partial() {
    let fake = fake(vec![
        sse_call_with(json!({"timings": {"prompt_n": 10, "predicted_n": 20}})),
        sse_text("Found it"),
    ])
    .await;
    let lab = lab(fake.port);
    let events = turn(&lab, fake.port, Profile::OpenAi, true).await;
    let partial = events.iter().find_map(|e| match e {
        StreamEvent::Usage(u) => Some(u.partial),
        _ => None,
    });
    assert_eq!(partial, Some(true), "{events:?}");
}

// A queued note between tool rounds (chat-turn-input, PR2) -------------------

// The OpenAI wire takes the note like the Ollama one: a user message after
// the round's tool message, and one `NoteTaken`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_queued_note_follows_the_tool_message_on_the_openai_wire() {
    let fake = fake(vec![
        sse_call("find_dir", "{\"query\":\"curso\"}", Some("abc")),
        sse_text("Found it"),
    ])
    .await;
    let lab = lab(fake.port);
    let notes = super::ollama::Notes::default();
    notes.set(Some("use the staging db".into()));
    let events = super::ollama::NOTES
        .scope(notes.clone(), turn(&lab, fake.port, Profile::OpenAi, true))
        .await;
    let taken: Vec<_> = events
        .iter()
        .filter(|e| matches!(e, StreamEvent::NoteTaken(_)))
        .collect();
    assert_eq!(
        taken,
        [&StreamEvent::NoteTaken("use the staging db".into())]
    );
    assert!(!fake.bodies()[0].to_string().contains("staging"));
    let messages = fake.bodies()[1]["messages"].as_array().unwrap().clone();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "tool");
    assert_eq!(messages[n - 2]["tool_call_id"], "abc");
    assert_eq!(
        messages[n - 1],
        json!({"role": "user", "content": "use the staging db"})
    );
    assert_eq!(notes.take(), None, "taken once");
}
