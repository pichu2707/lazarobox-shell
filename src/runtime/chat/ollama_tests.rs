//! The Ollama tool loop against a scripted fake server: real sockets, the
//! real clock, every wait bounded. The n-th connection gets the n-th step (the
//! last one repeats), and the bodies the loop sent are recorded.

// What only the Linux-only tests use is dead code elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::Notify,
    time::timeout,
};

use super::{ollama::OLLAMA_NO_TOOLS_NOTICE, tests::done, *};
use crate::core::ai::guard::Guarded;
use crate::{
    core::ai::{
        chat::{
            ANSWER_CAP, ChatState, Entry, REASONING_CAP, SendOutcome,
            approval::ApprovalAsk,
            engine::{Availability, ChatMessage, Decision, Role, ToolStatus, Tools},
        },
        tools::Locality,
    },
    runtime::{
        loopback::{NO_ANSWER, TOO_LONG, Timeouts},
        tools::{Limits, ToolHost, TurnScope},
    },
};

pub(super) const OK_HEAD: &str = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";

pub(super) fn pane(n: u32) -> PaneId {
    PaneId::for_test(n)
}

#[derive(Clone)]
pub(super) enum Step {
    Reply(Vec<u8>),
    /// Reads the request, then answers nothing and keeps the connection.
    Hang,
    /// Answers after a pause.
    Delay(u64, Vec<u8>),
}

pub(super) fn lines(values: &[Value]) -> Step {
    let body: String = values.iter().map(|v| format!("{v}\n")).collect();
    Step::Reply(format!("{OK_HEAD}{body}").into_bytes())
}

pub(super) fn end_line() -> Value {
    json!({"message": {"content": ""}, "done": true, "done_reason": "stop"})
}

/// A reply that calls one tool.
pub(super) fn calls(name: &str, arguments: Value) -> Step {
    lines(&[
        json!({"message": {"content": "", "tool_calls": [
            {"function": {"name": name, "arguments": arguments}}
        ]}, "done": false}),
        end_line(),
    ])
}

/// A reply that calls several tools.
fn calls_many(list: &[(&str, Value)]) -> Step {
    let entries: Vec<Value> = list
        .iter()
        .map(|(name, arguments)| json!({"function": {"name": name, "arguments": arguments}}))
        .collect();
    lines(&[
        json!({"message": {"content": "", "tool_calls": entries}, "done": false}),
        end_line(),
    ])
}

/// A reply with plain text.
pub(super) fn text(content: &str) -> Step {
    lines(&[
        json!({"message": {"content": content}, "done": false}),
        end_line(),
    ])
}

/// The 400 of a model without tool support (inferred, see the fixture).
const NO_TOOLS_400: &str = include_str!("../../../tests/fixtures/ollama/400-no-tools.txt");

pub(super) fn status(code: u16, body: &str) -> Step {
    Step::Reply(
        format!(
            "HTTP/1.1 {code} X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .into_bytes(),
    )
}

pub(super) struct Fake {
    pub(super) port: u16,
    pub(super) bodies: Arc<Mutex<Vec<Value>>>,
    /// The request target of each request, in order.
    pub(super) paths: Arc<Mutex<Vec<String>>>,
    pub(super) connections: Arc<AtomicUsize>,
    /// A `Hang` step read its request.
    pub(super) hung: Arc<Notify>,
    /// The client closed a hung connection.
    pub(super) closed: Arc<Notify>,
}

impl Fake {
    pub(super) fn bodies(&self) -> Vec<Value> {
        self.bodies.lock().unwrap().clone()
    }

    pub(super) fn paths(&self) -> Vec<String> {
        self.paths.lock().unwrap().clone()
    }
}

pub(super) async fn fake(steps: Vec<Step>) -> Fake {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fake = Fake {
        port: listener.local_addr().unwrap().port(),
        bodies: Arc::default(),
        paths: Arc::default(),
        connections: Arc::default(),
        hung: Arc::default(),
        closed: Arc::default(),
    };
    let (bodies, connections) = (fake.bodies.clone(), fake.connections.clone());
    let paths = fake.paths.clone();
    let (hung, closed) = (fake.hung.clone(), fake.closed.clone());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let n = connections.fetch_add(1, Ordering::SeqCst);
            let step = steps[n.min(steps.len() - 1)].clone();
            let (bodies, hung, closed) = (bodies.clone(), hung.clone(), closed.clone());
            let (paths, connections) = (paths.clone(), connections.clone());
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                let end = loop {
                    if let Some(end) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        break end + 4;
                    }
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&raw[..end]).to_lowercase();
                // A probe of the server (`GET /props`): no step, not counted.
                if head.starts_with("get ") {
                    connections.fetch_sub(1, Ordering::SeqCst);
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 X\r\nContent-Length: 0\r\n\r\n")
                        .await;
                    return;
                }
                let length: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                while raw.len() < end + length {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                    }
                }
                let target = head.split_whitespace().nth(1).unwrap_or_default();
                paths.lock().unwrap().push(target.to_owned());
                bodies
                    .lock()
                    .unwrap()
                    .push(serde_json::from_slice(&raw[end..end + length]).unwrap());
                match step {
                    Step::Reply(bytes) => {
                        let _ = stream.write_all(&bytes).await;
                        let _ = stream.shutdown().await;
                    }
                    Step::Delay(ms, bytes) => {
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                        let _ = stream.write_all(&bytes).await;
                        let _ = stream.shutdown().await;
                    }
                    Step::Hang => {
                        hung.notify_one();
                        while matches!(stream.read(&mut buf).await, Ok(n) if n > 0) {}
                        closed.notify_one();
                    }
                }
            });
        }
    });
    fake
}

pub(super) struct Lab {
    pub(super) _dir: tempfile::TempDir,
    pub(super) home: PathBuf,
    pub(super) host: Arc<ToolHost>,
    pub(super) chats: Chats,
    pub(super) rx: mpsc::Receiver<Tagged>,
}

pub(super) fn lab(port: u16) -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    std::fs::create_dir_all(home.join("dev/curso-rust")).unwrap();
    std::fs::write(home.join("note.txt"), "hello from the note").unwrap();
    let host = ToolHost::new(Some(home.clone().into()), None, None, Limits::default());
    let (tx, rx) = mpsc::channel(APP_CHANNEL);
    let chats = Chats::new(adapter_runner_at(Some(port)), tx)
        .with_tools(host.clone(), vec![dir.path().join("run")]);
    Lab {
        _dir: dir,
        home,
        host,
        chats,
        rx,
    }
}

pub(super) fn ask(lab: &Lab, tools: bool) -> ChatRequest {
    let mut req = tests::request("be brief");
    req.messages = vec![ChatMessage {
        role: Role::User,
        content: "find the rust course".into(),
    }];
    if tools {
        req.tools = Tools::On {
            origin: Some(lab.home.clone()),
            external: Default::default(),
            mcp: None,
        };
    }
    req
}

pub(super) async fn next(rx: &mut mpsc::Receiver<Tagged>) -> Tagged {
    loop {
        let tagged = timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("an event within 10 s")
            .expect("the channel is open");
        // The read reports are timing, not content.
        if tagged.2 != StreamEvent::Reading {
            return tagged;
        }
    }
}

/// Events up to and including the final one.
pub(super) async fn finish(rx: &mut mpsc::Receiver<Tagged>) -> Vec<StreamEvent> {
    let mut events = Vec::new();
    loop {
        let (_, _, event) = next(rx).await;
        let last = matches!(event, StreamEvent::Done(_) | StreamEvent::Error(_));
        events.push(event);
        if last {
            return events;
        }
    }
}

pub(super) async fn next_call(
    rx: &mut mpsc::Receiver<Tagged>,
) -> (u64, CallId, Option<ApprovalAsk>) {
    loop {
        if let (_, turn, StreamEvent::ToolCall { id, approval, .. }) = next(rx).await {
            return (turn, id, approval.map(|ask| *ask));
        }
    }
}

pub(super) fn tool_calls(events: &[StreamEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, StreamEvent::ToolCall { .. }))
        .count()
}

// One round ------------------------------------------------------------------

// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn one_round_gives_one_call_and_result_and_the_second_request_carries_them() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(events.len(), 4, "{events:?}");
    assert!(
        matches!(&events[0], StreamEvent::ToolCall { name, approval: None, .. } if name == "find_dir"),
        "{events:?}"
    );
    assert!(matches!(
        &events[1],
        StreamEvent::ToolResult {
            status: ToolStatus::Ok,
            ..
        }
    ));
    assert_eq!(events[2], StreamEvent::Delta("Found it".into()));
    assert_eq!(events[3], done());

    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(
        bodies[0]["tools"].is_array(),
        "the first request offers tools"
    );
    let system = bodies[0]["messages"][0]["content"].as_str().unwrap();
    assert!(system.starts_with("be brief"), "{system}");
    assert!(system.len() > "be brief".len(), "the tools prompt is added");
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "assistant");
    assert_eq!(
        messages[n - 2]["tool_calls"][0]["function"]["name"],
        "find_dir"
    );
    assert_eq!(messages[n - 1]["role"], "tool");
    assert_eq!(messages[n - 1]["tool_name"], "find_dir");
    assert!(
        messages[n - 1]["content"]
            .as_str()
            .unwrap()
            .contains("curso-rust"),
        "{}",
        messages[n - 1]
    );
    // Ollama goes through no MCP socket.
    assert!(lab.chats.session(pane(1)).is_none());
}

#[tokio::test]
async fn a_turn_without_tools_is_one_plain_request() {
    let fake = fake(vec![text("hi")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, false));
    let events = finish(&mut lab.rx).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 1);
    assert!(bodies[0].get("tools").is_none());
    // The adapter adds the default keep-alive; no window is known to this
    // lab, so no `num_ctx`.
    let sent = ask(&lab, false);
    let Invocation::Http { body, .. } = Adapter::Ollama.build(&Guarded::raw(&sent)) else {
        panic!("ollama is an http engine");
    };
    assert_eq!(bodies[0], serde_json::from_slice::<Value>(&body).unwrap());
}

// Tools on, but the app has no tool host: a plain text turn.
#[tokio::test]
async fn tools_on_without_a_host_is_a_plain_turn() {
    let fake = fake(vec![text("hi")]).await;
    let (tx, mut rx) = mpsc::channel(APP_CHANNEL);
    let mut chats = Chats::new(adapter_runner_at(Some(fake.port)), tx);
    let lab = lab(fake.port);
    chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut rx).await;
    assert_eq!(events, [StreamEvent::Delta("hi".into()), done()]);
    assert!(fake.bodies()[0].get("tools").is_none());
}

#[tokio::test]
async fn a_call_the_registry_refuses_still_gets_a_tool_message() {
    let fake = fake(vec![calls("rm_rf", json!({})), text("ok")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(tool_calls(&events), 0, "{events:?}");
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    let tool = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(tool["role"], "tool");
    assert_eq!(tool["content"], "unknown tool");
}

// P0b.2: the set the request offered also gates the parse. A model that names
// a tool it was not offered gets the unknown-tool message and nothing runs.
#[tokio::test]
async fn a_tool_outside_the_offered_families_is_refused_and_not_run() {
    use crate::core::ai::tools::registry::{Family, FamilySet};
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        text("ok"),
    ])
    .await;
    let mut lab = lab(fake.port);
    let mut req = ask(&lab, true);
    req.families = FamilySet::EMPTY.with(Family::Read);
    lab.chats.send(pane(1), 1, req);
    let events = finish(&mut lab.rx).await;
    assert_eq!(tool_calls(&events), 0, "{events:?}");
    let bodies = fake.bodies();
    let offered: Vec<&str> = bodies[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["function"]["name"].as_str().unwrap())
        .collect();
    assert_eq!(offered, ["find_dir", "list_dir", "read_file"]);
    let tool = bodies[1]["messages"].as_array().unwrap().last().unwrap();
    assert_eq!(tool["role"], "tool");
    assert_eq!(tool["content"], "unknown tool");
}

// The cap ----------------------------------------------------------------------

#[tokio::test]
async fn the_round_cap_ends_the_turn_with_a_system_line_and_idle() {
    let fake = fake(vec![calls("find_dir", json!({"query": "curso"}))]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), ollama::MAX_ROUNDS);
    // The calls of the last reply are not run: nobody could use the result.
    assert_eq!(tool_calls(&events), ollama::MAX_ROUNDS - 1);
    let n = events.len();
    assert_eq!(
        events[n - 2],
        StreamEvent::Notice(ollama::CAP_NOTICE.into())
    );
    assert_eq!(events[n - 1], done());
}

// Spec (chat-engines): the cap is 8 rounds, and 24 once a coding family is on.
#[test]
fn the_round_limit_follows_the_coding_families() {
    use crate::core::ai::tools::registry::{Family, FamilySet};
    assert_eq!(ollama::max_rounds(FamilySet::LEGACY, None), 8);
    assert_eq!(ollama::max_rounds(FamilySet::EMPTY, None), 8);
    for family in [
        Family::Search,
        Family::Write,
        Family::Exec,
        Family::Git,
        Family::GitWrite,
    ] {
        assert_eq!(
            ollama::max_rounds(FamilySet::LEGACY.with(family), None),
            24,
            "{family:?}"
        );
    }
}

#[tokio::test]
async fn a_coding_family_raises_the_round_cap_of_a_turn() {
    use crate::core::ai::tools::registry::{Family, FamilySet};
    let fake = fake(vec![calls("find_dir", json!({"query": "curso"}))]).await;
    let mut lab = lab(fake.port);
    let mut request = ask(&lab, true);
    request.families = FamilySet::LEGACY.with(Family::Search);
    lab.chats.send(pane(1), 1, request);
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 24);
    assert_eq!(tool_calls(&events), 23);
}

// Cancel -----------------------------------------------------------------------

#[tokio::test]
async fn cancel_inside_the_loop_closes_the_socket_and_sends_nothing_more() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        Step::Hang,
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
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

// Rejection --------------------------------------------------------------------

#[tokio::test]
async fn a_400_on_a_request_with_tools_retries_once_without_tools() {
    let fake = fake(vec![
        status(400, "{\"error\":\"this model does not support tools\"}"),
        text("plain answer"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(
        events,
        [
            StreamEvent::Notice(OLLAMA_NO_TOOLS_NOTICE.into()),
            StreamEvent::Delta("plain answer".into()),
            done()
        ]
    );
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    assert!(bodies[0]["tools"].is_array());
    assert!(bodies[1].get("tools").is_none());
    assert_eq!(
        bodies[0]["model"], bodies[1]["model"],
        "the model is unchanged"
    );
    // The fallback must not advertise tools the request no longer offers.
    assert_eq!(bodies[1]["messages"][0]["content"], "be brief");
    assert_ne!(bodies[0]["messages"][0]["content"], "be brief");
}

// A retried reply is plain text: whatever calls it carries are not run.
#[tokio::test]
async fn calls_in_the_reply_to_the_retry_are_not_run() {
    let fake = fake(vec![
        status(400, NO_TOOLS_400),
        calls_many(&[
            ("run_in_pane", json!({"command": "ls"})),
            ("read_file", json!({"path": "~/note.txt"})),
        ]),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(
        events,
        [StreamEvent::Notice(OLLAMA_NO_TOOLS_NOTICE.into()), done()]
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.bodies().len(), 2, "no request follows");
}

// After a round a 400 is an ordinary error: the model did take tools.
#[tokio::test]
async fn a_400_after_a_round_is_an_error_not_a_retry() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        status(400, "context too long"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 400")),
        "{events:?}"
    );
    assert_eq!(fake.bodies().len(), 2);
}

#[tokio::test]
async fn the_retry_is_made_once_and_only_for_a_400() {
    let both = fake(vec![status(400, NO_TOOLS_400)]).await;
    let mut lab_a = lab(both.port);
    lab_a.chats.send(pane(1), 1, ask(&lab_a, true));
    let events = finish(&mut lab_a.rx).await;
    assert_eq!(both.bodies().len(), 2, "one retry, not a loop");
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 400"))
    );

    let server_error = fake(vec![status(500, "boom")]).await;
    let mut lab_b = lab(server_error.port);
    lab_b.chats.send(pane(1), 1, ask(&lab_b, true));
    let events = finish(&mut lab_b.rx).await;
    assert_eq!(server_error.bodies().len(), 1, "a 500 is not a rejection");
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 500"))
    );
}

// The fallback of Ollama stays a plain 400 and says so once: a 5xx that names
// tools or jinja is an ordinary error there, with no notice.
#[tokio::test]
async fn ollama_does_not_retry_a_5xx_that_mentions_tools_and_adds_no_notice_for_it() {
    let server_error = fake(vec![status(500, "tools param requires --jinja flag")]).await;
    let mut lab_a = lab(server_error.port);
    lab_a.chats.send(pane(1), 1, ask(&lab_a, true));
    let events = finish(&mut lab_a.rx).await;
    assert_eq!(server_error.bodies().len(), 1, "no retry");
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 500"))
    );
    assert!(!events.iter().any(|e| matches!(e, StreamEvent::Notice(_))));

    let rejected = fake(vec![status(400, NO_TOOLS_400), text("plain")]).await;
    let mut lab_b = lab(rejected.port);
    lab_b.chats.send(pane(1), 1, ask(&lab_b, true));
    let events = finish(&mut lab_b.rx).await;
    assert_eq!(
        events,
        [
            StreamEvent::Notice(OLLAMA_NO_TOOLS_NOTICE.into()),
            StreamEvent::Delta("plain".into()),
            done()
        ]
    );
}

// C6: only a 400 that says the model has no tools falls back to text.
#[tokio::test]
async fn another_400_is_an_error_and_is_not_retried() {
    for body in [
        "{\"error\":\"invalid option\"}",
        "{\"error\":\"\\\"m\\\" does not support chat\"}",
        "",
        "not json",
        "{\"error\":\"does not support tools",
        "{\"error\":{\"x\":\"does not support tools\"}}",
    ] {
        let server = fake(vec![status(400, body), text("plain")]).await;
        let mut lab = lab(server.port);
        lab.chats.send(pane(1), 1, ask(&lab, true));
        let events = finish(&mut lab.rx).await;
        assert_eq!(server.bodies().len(), 1, "{body}: no retry");
        assert!(
            matches!(events.last(), Some(StreamEvent::Error(ChatError::Failed(t))) if t.starts_with("HTTP 400")),
            "{body}: {events:?}"
        );
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Notice(_))));
    }
}

#[tokio::test]
async fn a_long_400_body_is_capped_at_200() {
    let body = format!("{{\"error\":\"{}\"}}", "x".repeat(1000));
    let server = fake(vec![status(400, &body)]).await;
    let mut lab = lab(server.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    match events.last() {
        Some(StreamEvent::Error(ChatError::Failed(t))) => assert!(t.chars().count() <= 200),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn the_tools_notice_does_not_echo_the_server_message() {
    let body = "{\"error\":\"SECRET-TOKEN-123 does not support tools\"}";
    let server = fake(vec![status(400, body), text("plain")]).await;
    let mut lab = lab(server.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert!(
        events.iter().any(|e| matches!(e, StreamEvent::Notice(_))),
        "{events:?}"
    );
    assert!(!format!("{events:?}").contains("SECRET-TOKEN-123"));
}

// Approvals --------------------------------------------------------------------

// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_local_read_runs_without_asking() {
    let fake = fake(vec![
        calls("read_file", json!({"path": "~/note.txt"})),
        text("read it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert!(
        matches!(&events[0], StreamEvent::ToolCall { approval: None, .. }),
        "{events:?}"
    );
    let bodies = fake.bodies();
    let tool = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert!(
        tool["content"]
            .as_str()
            .unwrap()
            .contains("hello from the note")
    );
}

#[tokio::test]
async fn run_in_pane_waits_for_the_user_then_continues_with_the_answer() {
    for (decision, expected) in [
        (Decision::Sent, "typed into the user's pane"),
        (
            Decision::Denied("the user declined"),
            "denied: the user declined",
        ),
    ] {
        let fake = fake(vec![
            calls("run_in_pane", json!({"command": "cd ~/dev/curso-rust"})),
            text("done"),
        ])
        .await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 4, ask(&lab, true));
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
        let content = tool["content"].as_str().unwrap();
        assert!(content.contains(expected), "{content}");
    }
}

// History ----------------------------------------------------------------------

#[tokio::test]
async fn tool_messages_are_not_part_of_the_next_turns_history() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text("Found it"),
        text("again"),
    ])
    .await;
    let mut lab = lab(fake.port);
    let ready = Availability::Ready {
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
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
    // The transcript still shows the tool row.
    assert!(state.entries().iter().any(|e| matches!(e, Entry::Tool(_))));
}

// Limits -----------------------------------------------------------------------

#[tokio::test]
async fn the_sanitizer_cleans_the_text_of_every_round() {
    let fake = fake(vec![
        lines(&[
            json!({"message": {"content": "\u{1b}[31mone ", "tool_calls": [
                {"function": {"name": "find_dir", "arguments": {"query": "curso"}}}
            ]}, "done": false}),
            end_line(),
        ]),
        text("two\u{1b}]0;title\u{7}"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let answer: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Delta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(answer, "one \ntwo", "rounds are told apart");
}

// Reasoning leaked into the answer after a tool round (qwen3 on Ollama): the
// text before a bare `</think>` goes out as reasoning, the rest as the
// answer, and only the answer is echoed back.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn reasoning_leaked_after_a_tool_round_is_shown_as_reasoning() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text("So the path is curso.\n</think>\n\nFound it"),
        text("next turn"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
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
}

// The first round of a turn still streams its text as it comes.
#[tokio::test]
async fn the_first_round_passes_a_close_tag_through_as_text() {
    let fake = fake(vec![text("a</think>b")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(events, [StreamEvent::Delta("a</think>b".into()), done()]);
}

#[tokio::test]
async fn the_answer_cap_covers_the_whole_turn_and_stops_the_loop() {
    let block = "a".repeat(64 * 1024);
    let mut values: Vec<Value> = (0..(ANSWER_CAP / block.len() + 1))
        .map(|_| json!({"message": {"content": block}, "done": false}))
        .collect();
    values.push(json!({"message": {"content": "", "tool_calls": [
        {"function": {"name": "find_dir", "arguments": {"query": "curso"}}}
    ]}, "done": false}));
    values.push(end_line());
    let fake = fake(vec![lines(&values), text("never")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(
        events.last(),
        Some(&StreamEvent::Error(ChatError::Truncated))
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.bodies().len(), 1, "no follow-up after the cap");
    assert_eq!(tool_calls(&events), 0);
}

pub(super) fn direct(
    lab: &Lab,
) -> (
    mpsc::Sender<StreamEvent>,
    mpsc::Receiver<StreamEvent>,
    Arc<dyn crate::runtime::mcp::Dispatch>,
) {
    let (tx, rx) = mpsc::channel(TURN_CHANNEL);
    let dispatch = lab.host.dispatch(TurnScope::new(
        tx.clone(),
        Locality::Local,
        lab.home.clone(),
    ));
    (tx, rx, dispatch)
}

#[tokio::test]
async fn a_follow_up_that_never_answers_ends_under_the_first_byte_limit() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        Step::Hang,
    ])
    .await;
    let lab = lab(fake.port);
    let (tx, mut rx, dispatch) = direct(&lab);
    let timeouts = Timeouts {
        first_byte: Duration::from_millis(300),
        ..Timeouts::SERVER
    };
    ollama::tool_turn(&ask(&lab, true), fake.port, dispatch, &timeouts, &tx).await;
    drop(tx);
    let mut last = None;
    while let Some(event) = rx.recv().await {
        last = Some(event);
    }
    assert_eq!(
        last,
        Some(StreamEvent::Error(ChatError::Failed(NO_ANSWER.into())))
    );
}

#[tokio::test]
async fn the_total_limit_covers_all_rounds() {
    // Each round answers in 150 ms, under the total of 500 ms: only the sum
    // runs it out.
    let Step::Reply(call) = calls("find_dir", json!({"query": "curso"})) else {
        unreachable!()
    };
    let fake = fake(vec![Step::Delay(150, call)]).await;
    let lab = lab(fake.port);
    let (tx, mut rx, dispatch) = direct(&lab);
    let timeouts = Timeouts {
        total: Duration::from_millis(500),
        ..Timeouts::SERVER
    };
    ollama::tool_turn(&ask(&lab, true), fake.port, dispatch, &timeouts, &tx).await;
    drop(tx);
    let mut last = None;
    while let Some(event) = rx.recv().await {
        last = Some(event);
    }
    assert_eq!(
        last,
        Some(StreamEvent::Error(ChatError::Failed(TOO_LONG.into())))
    );
    assert!(fake.bodies().len() >= 2, "{} rounds", fake.bodies().len());
}

/// The last event of a tool turn whose server answers after 900 ms under a
/// 300 ms total, while a call of the turn waits for the user all along;
/// `worker` runs it as a worker turn.
async fn last_while_the_user_decides(worker: bool) -> Option<StreamEvent> {
    use crate::runtime::tools::{Pending, pending};
    let fake = fake(vec![Step::Delay(900, {
        let Step::Reply(body) = text("done") else {
            unreachable!()
        };
        body
    })])
    .await;
    let lab = lab(fake.port);
    let (tx, mut rx, dispatch) = direct(&lab);
    let timeouts = Timeouts {
        total: Duration::from_millis(300),
        ..Timeouts::SERVER
    };
    let pending = Pending::new();
    let _wait = pending.enter();
    let request = ask(&lab, true);
    let port = fake.port;
    let turn = async move {
        let turn = ollama::tool_turn(&request, port, dispatch, &timeouts, &tx);
        if worker {
            pending::TURN
                .scope(pending, pending::worker_turn(turn))
                .await;
        } else {
            pending::TURN.scope(pending, turn).await;
        }
        drop(tx);
    };
    let collect = async {
        let mut last = None;
        while let Some(event) = rx.recv().await {
            last = Some(event);
        }
        last
    };
    let both = async { tokio::join!(turn, collect).1 };
    tokio::time::timeout(Duration::from_secs(10), both)
        .await
        .expect("the turn ends within 10 s")
}

// Spec (agent-orchestrator, Waiting on the user stops the worker clock, D5):
// a worker turn on the Ollama tool loop does not fail `TOO_LONG` for the time
// it waited for the user.
#[tokio::test]
async fn a_worker_turns_total_limit_stops_while_the_user_decides() {
    let last = last_while_the_user_decides(true).await;
    assert!(matches!(last, Some(StreamEvent::Done(_))), "{last:?}");
}

// GUARD: a chat turn keeps today's total limit, wait or no wait.
#[tokio::test]
async fn a_chat_turns_total_limit_runs_while_the_user_decides() {
    assert_eq!(
        last_while_the_user_decides(false).await,
        Some(StreamEvent::Error(ChatError::Failed(TOO_LONG.into())))
    );
}

// Cancel while the user decides: the call is denied and nothing else is sent.
#[tokio::test]
async fn cancel_while_an_approval_waits_denies_it_and_sends_nothing() {
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        text("no"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 3, ask(&lab, true));
    let (turn, id, approval) = next_call(&mut lab.rx).await;
    assert!(approval.is_some());
    lab.chats.cancel(pane(1));
    assert!(
        !lab.chats.decide(pane(1), turn, id, Decision::Sent),
        "the wait is gone"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(fake.bodies().len(), 1);
}

// Buffers ---------------------------------------------------------------------

#[tokio::test]
async fn the_echoed_reasoning_and_text_are_capped() {
    let block = "a".repeat(64 * 1024);
    let mut values: Vec<Value> = Vec::new();
    for _ in 0..(REASONING_CAP / block.len() + 2) {
        values.push(json!({"message": {"content": "", "thinking": block}, "done": false}));
    }
    for _ in 0..(ANSWER_CAP / block.len() + 2) {
        values.push(json!({"message": {"content": block}, "done": false}));
    }
    values.push(json!({"message": {"content": "", "tool_calls": [
        {"function": {"name": "find_dir", "arguments": {"query": "curso"}}}
    ]}, "done": false}));
    values.push(end_line());
    let fake = fake(vec![lines(&values), text("end")]).await;
    let lab = lab(fake.port);
    let (tx, mut rx, dispatch) = direct(&lab);
    // Drain like the turn task does, so the relay never blocks.
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    ollama::tool_turn(
        &ask(&lab, true),
        fake.port,
        dispatch,
        &Timeouts::SERVER,
        &tx,
    )
    .await;
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    let assistant = &bodies[1]["messages"][2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["thinking"].as_str().unwrap().len(), REASONING_CAP);
    assert_eq!(assistant["content"].as_str().unwrap().len(), ANSWER_CAP);
}

// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn tool_results_stop_being_echoed_past_the_cumulative_cap() {
    // A read result is cut at 32 KiB: two reads per reply reach the cap sooner.
    let read = ("read_file", json!({"path": "~/big.txt"}));
    let fake = fake(vec![calls_many(&[read.clone(), read])]).await;
    let mut lab = lab(fake.port);
    std::fs::write(lab.home.join("big.txt"), "x".repeat(60_000)).unwrap();
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    let last = bodies.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .clone();
    let results: Vec<&str> = last
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert!(results.len() >= 8, "{} results", results.len());
    let kept: usize = results
        .iter()
        .filter(|r| **r != ollama::DROPPED)
        .map(|r| r.len())
        .sum();
    assert!(kept <= ollama::RESULTS_CAP, "{kept} bytes kept");
    assert_eq!(results.last(), Some(&ollama::DROPPED));
    assert!(
        results.first().unwrap().contains("xxxx"),
        "early results are kept"
    );
}

// A dispatch that panics answers that one call with an error, once.
struct Panics;

impl crate::runtime::mcp::Dispatch for Panics {
    fn cloud(&self) -> bool {
        false
    }

    fn call(
        &self,
        _call: crate::core::ai::tools::Call,
    ) -> futures::future::BoxFuture<'static, crate::runtime::mcp::Outcome> {
        panic!("boom")
    }
}

#[tokio::test]
async fn a_panicking_call_gets_an_error_result_and_the_loop_goes_on() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text("after"),
    ])
    .await;
    let lab = lab(fake.port);
    let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    ollama::tool_turn(
        &ask(&lab, true),
        fake.port,
        Arc::new(Panics),
        &Timeouts::SERVER,
        &tx,
    )
    .await;
    std::panic::set_hook(hook);
    drop(tx);
    let mut last = None;
    while let Some(event) = rx.recv().await {
        last = Some(event);
    }
    assert_eq!(last, Some(done()));
    let bodies = fake.bodies();
    let tool = bodies[1]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(tool["content"], ollama::FAILED);
}

// A tool call written as text (local-model-writes D3) ------------------------

pub(super) fn written(name: &str) -> String {
    format!("```json\n{{\"name\": \"{name}\", \"arguments\": {{\"query\": \"curso\"}}}}\n```")
}

pub(super) fn reminders(events: &[StreamEvent]) -> usize {
    let line = StreamEvent::Notice(crate::core::ai::chat::text_call::TEXT_CALL_NOTICE.into());
    events.iter().filter(|e| **e == line).count()
}

// D3: one more request in the same turn, with the answer and the reminder;
// the text itself is never run.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_tool_call_written_as_text_gets_one_reminder_in_the_same_turn() {
    let fake = fake(vec![
        text(&written("find_dir")),
        calls("find_dir", json!({"query": "curso"})),
        text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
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
    assert!(
        bodies[1]["tools"].is_array(),
        "the reminder still offers tools"
    );
}

// D3: at most one reminder a turn: a second text call ends the turn.
#[tokio::test]
async fn a_second_tool_call_written_as_text_ends_the_turn() {
    let fake = fake(vec![text(&written("find_dir"))]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 2);
    assert_eq!(reminders(&events), 1);
    assert_eq!(tool_calls(&events), 0);
    assert_eq!(events.last(), Some(&done()));
}

// D3: an answer that only names a tool, a tool not offered, or a turn
// without tools ends the turn as before.
#[tokio::test]
async fn an_answer_that_is_not_a_call_to_an_offered_tool_ends_the_turn() {
    for (answer, tools) in [
        ("Use find_dir to look for it.".to_owned(), true),
        (r#"{"name": "find_dir"}"#.to_owned(), true),
        (written("rm_rf"), true),
        (written("find_dir"), false),
    ] {
        let fake = fake(vec![text(&answer)]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, ask(&lab, tools));
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), 1, "{answer}");
        assert_eq!(reminders(&events), 0, "{answer}");
    }
}

// D3: the reminder counts toward the turn's request cap: a text call in the
// last allowed reply ends the turn.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_text_call_in_the_last_allowed_reply_gets_no_reminder() {
    let mut steps = vec![calls("find_dir", json!({"query": "curso"})); ollama::MAX_ROUNDS - 1];
    steps.push(text(&written("find_dir")));
    let fake = fake(steps).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), ollama::MAX_ROUNDS);
    assert_eq!(reminders(&events), 0);
    assert_eq!(events.last(), Some(&done()));
}

// D3: the retry without tools offers nothing to call, so a text call in its
// answer gets no reminder.
#[tokio::test]
async fn a_text_call_in_the_retry_without_tools_gets_no_reminder() {
    let fake = fake(vec![
        status(400, "{\"error\":\"this model does not support tools\"}"),
        text(&written("find_dir")),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 2);
    assert_eq!(reminders(&events), 0);
    assert_eq!(events.last(), Some(&done()));
}

// A next step announced in prose (#439) --------------------------------------

const ANNOUNCED: &str =
    "The tests haven't been created yet. I'll need to create a `test_fibonacci.py` file next.";

fn next_step_reminders(events: &[StreamEvent]) -> usize {
    let line = StreamEvent::Notice(crate::core::ai::chat::next_step::NEXT_STEP_NOTICE.into());
    events.iter().filter(|e| **e == line).count()
}

// #439: one more request in the same turn, with the answer and the reminder.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_announced_next_step_gets_one_reminder_in_the_same_turn() {
    let fake = fake(vec![
        text(ANNOUNCED),
        calls("find_dir", json!({"query": "curso"})),
        text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(next_step_reminders(&events), 1, "{events:?}");
    assert_eq!(tool_calls(&events), 1);
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 3);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "assistant");
    assert_eq!(messages[n - 2]["content"], ANNOUNCED);
    assert_eq!(messages[n - 1]["role"], "user");
    assert_eq!(
        messages[n - 1]["content"],
        crate::core::ai::chat::next_step::NEXT_STEP_REMINDER
    );
    assert!(bodies[1]["tools"].is_array());
}

// #439: at most one reminder a turn; a question, an offer or a turn without
// tools ends the turn as before.
#[tokio::test]
async fn a_second_announcement_a_question_or_no_tools_ends_the_turn() {
    for (answer, tools, requests, reminded) in [
        (ANNOUNCED, true, 2, 1),
        ("Shall I commit it?", true, 1, 0),
        ("If you want, I'll add more tests.", true, 1, 0),
        (ANNOUNCED, false, 1, 0),
    ] {
        let fake = fake(vec![text(answer)]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, ask(&lab, tools));
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), requests, "{answer}");
        assert_eq!(next_step_reminders(&events), reminded, "{answer}");
        assert_eq!(events.last(), Some(&done()), "{answer}");
    }
}

// Courtesy closings and an emoji tail around the answer (#442): the loop, with
// real answers, reminds or ends the turn as the rules say.
#[tokio::test]
async fn a_closing_or_an_emoji_after_an_announced_step_still_gets_one_reminder() {
    for answer in [
        "I'll run pytest next. Let me know if you need anything else.",
        "I'll run pytest next. Let me know if you need anything else \u{1F60A}",
        "I'll run pytest next. Hope this helps! \u{1F60A}",
    ] {
        let fake = fake(vec![text(answer), text("Done")]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, ask(&lab, true));
        let events = finish(&mut lab.rx).await;
        assert_eq!(next_step_reminders(&events), 1, "{answer}: {events:?}");
        assert_eq!(events.last(), Some(&done()), "{answer}");
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), 2, "{answer}");
        let messages = bodies[1]["messages"].as_array().unwrap();
        let n = messages.len();
        assert_eq!(messages[n - 2]["content"], answer);
        assert_eq!(
            messages[n - 1]["content"],
            crate::core::ai::chat::next_step::NEXT_STEP_REMINDER
        );
    }
}

// A question or an open request that holds a step phrase ends the turn with no
// reminder, also behind an emoji. Each case flips if its rule breaks: with no
// emoji strip the first one is read whole, step included, as an announcement
// ("?" is not followed by a space); with no offer rule the others are too.
#[tokio::test]
async fn a_question_or_an_open_request_with_a_step_ends_the_turn() {
    for answer in [
        "I'll commit it now, okay?\u{1F60A}",
        "Let me know which file to edit and I'll run pytest. \u{1F60A}",
        "If you want, I'll run pytest.\u{1F60A}",
    ] {
        ends_with_no_reminder(answer).await;
    }
}

// Plain answers that end the turn as before; they hold no step phrase, so they
// pin the end-to-end behaviour and do not prove the closing or tail rules.
#[tokio::test]
async fn a_plain_sign_off_or_open_request_ends_the_turn() {
    for answer in [
        "Done, the test passes. Hope this helps! \u{1F60A}",
        "Shall I commit it? \u{1F60A}",
        "Let me know which file to edit.",
    ] {
        ends_with_no_reminder(answer).await;
    }
}

/// One request, no reminder of any kind, and the turn is done.
async fn ends_with_no_reminder(answer: &str) {
    {
        let fake = fake(vec![text(answer), text("never asked")]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, ask(&lab, true));
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), 1, "{answer}");
        assert_eq!(next_step_reminders(&events), 0, "{answer}");
        assert_eq!(
            notices(&events, crate::core::ai::chat::next_step::STOPPED_NOTICE),
            0,
            "{answer}"
        );
        assert_eq!(events.last(), Some(&done()), "{answer}");
    }
}

// #441: finished work handed over costs no second request.
#[tokio::test]
async fn a_hand_over_of_finished_work_ends_the_turn() {
    for answer in [
        "All tests pass. Ready for review.",
        "Todo hecho: tests en verde. Listo para revisar.",
    ] {
        ends_with_no_reminder(answer).await;
    }
}

// A "ready for" sign-off hides behind a closing and an emoji no more than a
// step does: it gets the "stopped before finishing" reminder.
#[tokio::test]
async fn a_ready_sign_off_behind_a_closing_and_an_emoji_gets_one_reminder() {
    let answer = "Ready for next steps. Let me know if you need anything else \u{1F60A}";
    let fake = fake(vec![text(answer), text("Done")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let stopped = crate::core::ai::chat::next_step::STOPPED_NOTICE;
    assert_eq!(notices(&events, stopped), 1, "{events:?}");
    assert_eq!(next_step_reminders(&events), 0, "{events:?}");
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    assert_eq!(events.last(), Some(&done()));
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["content"], answer);
    assert_eq!(
        messages[n - 1]["content"],
        crate::core::ai::chat::next_step::STOPPED_REMINDER
    );
}

// #439: a turn that offers the write, exec or git write tools tells the model
// it can change files and must finish every step; any other keeps the
// "cannot change files" sentence.
#[tokio::test]
async fn the_system_prompt_follows_the_families_of_the_turn() {
    use crate::core::ai::chat::prompts::with_tools;
    use crate::core::ai::tools::registry::{Family, FamilySet};
    for families in [
        FamilySet::LEGACY,
        FamilySet::LEGACY.with(Family::Write),
        FamilySet::LEGACY.with(Family::Exec),
        FamilySet::LEGACY.with(Family::GitWrite),
    ] {
        let fake = fake(vec![text("ok")]).await;
        let mut lab = lab(fake.port);
        let mut request = ask(&lab, true);
        request.families = families;
        lab.chats.send(pane(1), 1, request);
        finish(&mut lab.rx).await;
        let system = &fake.bodies()[0]["messages"][0];
        assert_eq!(system["role"], "system");
        assert_eq!(
            system["content"],
            with_tools("be brief", families),
            "{families:?}"
        );
    }
}

// #439: an empty answer with tools on gets one reminder in the same turn; it
// shares the turn's one "go on" reminder with an announced step.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_empty_answer_after_a_tool_round_gets_one_reminder() {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text(""),
        calls("find_dir", json!({"query": "curso"})),
        text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let line = StreamEvent::Notice(crate::core::ai::chat::next_step::EMPTY_NOTICE.into());
    assert_eq!(
        events.iter().filter(|e| **e == line).count(),
        1,
        "{events:?}"
    );
    assert_eq!(tool_calls(&events), 2);
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 4);
    let messages = bodies[2]["messages"].as_array().unwrap();
    assert_eq!(
        messages.last().unwrap()["content"],
        crate::core::ai::chat::next_step::EMPTY_REMINDER
    );
}

#[tokio::test]
async fn an_announcement_after_an_empty_answer_ends_the_turn() {
    let fake = fake(vec![text(""), text(ANNOUNCED)]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 2);
    assert_eq!(next_step_reminders(&events), 0);
    assert_eq!(events.last(), Some(&done()));
}

// The end-of-turn step check (local-multistep S4) -----------------------------

const CLAIM: &str = "Done, I committed the change.";

/// A coding turn: the write, exec and git families are offered.
fn coding(lab: &Lab, content: &str) -> ChatRequest {
    use crate::core::ai::tools::registry::{Family, FamilySet};
    let mut request = ask(lab, true);
    request.families = FamilySet::LEGACY
        .with(Family::Write)
        .with(Family::Exec)
        .with(Family::Git)
        .with(Family::GitWrite);
    request.messages[0].content = content.into();
    request
}

fn step_check_reminders(events: &[StreamEvent]) -> usize {
    let missing = crate::core::ai::chat::step_check::Missing {
        step: crate::core::ai::chat::step_check::Step::Commit,
        why: crate::core::ai::chat::step_check::Why::Claimed,
    };
    let line = StreamEvent::Notice(missing.notice().into());
    events.iter().filter(|e| **e == line).count()
}

// A claimed commit no exchange shows: one more request in the same turn, with
// the answer and the reminder, tools still offered.
#[tokio::test]
async fn a_claimed_commit_no_exchange_shows_gets_one_reminder() {
    let fake = fake(vec![text(CLAIM), text("I did not commit anything.")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, coding(&lab, "hello"));
    let events = finish(&mut lab.rx).await;
    assert_eq!(step_check_reminders(&events), 1, "{events:?}");
    assert_eq!(events.last(), Some(&done()));
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["content"], CLAIM);
    let reminder = messages[n - 1]["content"].as_str().unwrap();
    assert!(reminder.contains("making the commit"), "{reminder}");
    assert!(bodies[1]["tools"].is_array());
}

// The check shares the one reminder of the turn with the announced step, in
// both orders.
#[tokio::test]
async fn the_step_check_shares_the_single_reminder() {
    for (first, second, check, next) in [(ANNOUNCED, CLAIM, 0, 1), (CLAIM, ANNOUNCED, 1, 0)] {
        let fake = fake(vec![text(first), text(second)]).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, coding(&lab, "hello"));
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), 2, "{first}");
        assert_eq!(step_check_reminders(&events), check, "{first}");
        assert_eq!(next_step_reminders(&events), next, "{first}");
        assert_eq!(events.last(), Some(&done()), "{first}");
    }
}

// No tools, a question (answer or request), a tool that is not offered, an
// earlier-turn claim and a negated one get no reminder.
#[tokio::test]
async fn the_step_check_stays_quiet_where_it_must() {
    let default = |lab: &Lab| ask(lab, true);
    let cases: [(&str, &str, bool, bool); 7] = [
        (CLAIM, "hello", false, true),
        ("Did I commit it?", "hello", true, true),
        ("Done.", "Can you run pytest and commit it?", true, true),
        // Exec and Git are off: their steps are not on the table.
        (CLAIM, "hello", true, false),
        ("Done.", "Fix it, then run the tests.", true, false),
        ("As before, I committed the change.", "hello", true, true),
        ("I haven't committed anything.", "hello", true, true),
    ];
    for (answer, request, tools, with_git) in cases {
        let fake = fake(vec![text(answer)]).await;
        let mut lab = lab(fake.port);
        let mut req = if with_git {
            coding(&lab, request)
        } else {
            default(&lab)
        };
        req.messages[0].content = request.into();
        if !tools {
            req.tools = Tools::Off;
        }
        lab.chats.send(pane(1), 1, req);
        let events = finish(&mut lab.rx).await;
        assert_eq!(fake.bodies().len(), 1, "{answer} / {request}");
        assert_eq!(events.last(), Some(&done()), "{answer}");
    }
}

// A step an earlier exchange of the turn shows is not reminded.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_claim_after_a_shown_step_gets_no_reminder() {
    let fake = fake(vec![
        calls("write_file", json!({"path": "a.txt", "content": "x"})),
        text("I created a.txt."),
    ])
    .await;
    let mut lab = lab(fake.port);
    let proj = lab.home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let mut request = coding(&lab, "hello");
    if let Tools::On { origin, .. } = &mut request.tools {
        *origin = Some(proj);
    }
    lab.chats.send(pane(1), 1, request);
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 2, "{events:?}");
    assert_eq!(events.last(), Some(&done()));
    assert!(
        !events.iter().any(|e| matches!(
            e,
            StreamEvent::Notice(n) if n.contains("no tool result shows")
        )),
        "{events:?}"
    );
}

// The text call reminder has its own flag: it and the step check can both
// happen in one turn, and the text of the call is never run.
#[tokio::test]
async fn a_text_call_and_a_step_check_can_share_a_turn() {
    let fake = fake(vec![
        text(&written("find_dir")),
        text(CLAIM),
        text("I did not commit anything."),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, coding(&lab, "hello"));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 3, "{events:?}");
    assert_eq!(reminders(&events), 1);
    assert_eq!(step_check_reminders(&events), 1);
    assert_eq!(tool_calls(&events), 0);
}

// A call to the commit tool written as text, with a claim: no tool runs from
// the text, and one reminder (the text call one) is sent.
#[tokio::test]
async fn the_step_check_never_turns_text_into_a_call() {
    let call = format!(
        "{}\n{CLAIM}",
        "{\"name\": \"git_commit\", \"arguments\": {\"message\": \"x\"}}"
    );
    let fake = fake(vec![text(&call), text("Nothing was run.")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, coding(&lab, "hello"));
    let events = finish(&mut lab.rx).await;
    assert_eq!(tool_calls(&events), 0, "{events:?}");
    assert_eq!(fake.bodies().len(), 2);
    assert_eq!(reminders(&events), 1);
    assert_eq!(step_check_reminders(&events), 0);
}

// The reminder is a request: it is sent while the cap has room and not at the
// last request. Both sides pin the check: it must run to remind at all.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_step_check_counts_toward_the_request_cap() {
    let limit = crate::runtime::chat::ollama::CODING_ROUNDS;
    for (rounds, reminded) in [(limit - 2, 1), (limit - 1, 0)] {
        let mut steps: Vec<Step> = (0..rounds)
            .map(|_| calls("find_dir", json!({"query": "curso"})))
            .collect();
        steps.push(text(CLAIM));
        steps.push(text("I did not commit anything."));
        let fake = fake(steps).await;
        let mut lab = lab(fake.port);
        lab.chats.send(pane(1), 1, coding(&lab, "hello"));
        let events = finish(&mut lab.rx).await;
        assert_eq!(step_check_reminders(&events), reminded, "{rounds}");
        assert_eq!(fake.bodies().len(), rounds + 1 + reminded, "{rounds}");
        assert_eq!(events.last(), Some(&done()));
    }
}

// Usage ------------------------------------------------------------------------

fn end_with(extra: Value) -> Value {
    let mut end = end_line();
    end.as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    end
}

/// A reply that calls one tool and reports `extra` on its final line.
fn calls_with(extra: Value) -> Step {
    lines(&[
        json!({"message": {"content": "", "tool_calls": [
            {"function": {"name": "find_dir", "arguments": {"query": "curso"}}}
        ]}, "done": false}),
        end_with(extra),
    ])
}

fn text_with(content: &str, extra: Value) -> Step {
    lines(&[
        json!({"message": {"content": content}, "done": false}),
        end_with(extra),
    ])
}

fn usages(events: &[StreamEvent]) -> Vec<crate::core::ai::chat::usage::TurnUsage> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Usage(u) => Some(crate::core::ai::chat::usage::TurnUsage::clone(u)),
            _ => None,
        })
        .collect()
}

// Needs the file tools: Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn two_rounds_give_one_summed_usage_before_the_final_event() {
    let fake = fake(vec![
        calls_with(json!({"prompt_eval_count": 100, "eval_count": 20})),
        text_with(
            "Found it",
            json!({"prompt_eval_count": 150, "eval_count": 30}),
        ),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let got = usages(&events);
    assert_eq!(got.len(), 1, "{events:?}");
    assert_eq!(
        (got[0].input, got[0].output, got[0].partial),
        (Some(250), Some(50), false)
    );
    let n = events.len();
    assert!(matches!(events[n - 2], StreamEvent::Usage(_)), "{events:?}");
    assert_eq!(events[n - 1], done());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn each_round_before_the_last_says_what_the_turn_used_so_far() {
    let fake = fake(vec![
        calls_with(json!({"prompt_eval_count": 100, "eval_count": 20})),
        calls_with(json!({"prompt_eval_count": 110, "eval_count": 5})),
        text_with(
            "Found it",
            json!({"prompt_eval_count": 150, "eval_count": 30}),
        ),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let told: Vec<_> = (events.iter().enumerate())
        .filter_map(|(n, e)| match e {
            StreamEvent::UsageSoFar(u) => Some((n, u.total().unwrap())),
            _ => None,
        })
        .collect();
    let totals: Vec<u64> = told.iter().map(|(_, total)| *total).collect();
    assert_eq!(totals, [120, 235], "{events:?}");
    // The first is out before the tool of that round gives its result.
    let result = |e: &StreamEvent| matches!(e, StreamEvent::ToolResult { .. });
    assert!(told[0].0 < events.iter().position(result).unwrap());
    assert_eq!(usages(&events).len(), 1);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_round_without_usage_makes_the_turn_partial() {
    let fake = fake(vec![
        calls_with(json!({"prompt_eval_count": 100, "eval_count": 20})),
        text("Found it"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let got = usages(&finish(&mut lab.rx).await);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].input, got[0].output, got[0].partial),
        (Some(100), Some(20), true)
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_missing_prompt_count_stays_none_and_marks_partial() {
    let fake = fake(vec![
        calls_with(json!({"eval_count": 20})),
        text_with("Found it", json!({"eval_count": 30})),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let got = usages(&finish(&mut lab.rx).await);
    assert_eq!((got[0].input, got[0].output), (None, Some(50)));
    assert!(!got[0].partial);
}

#[tokio::test]
async fn a_turn_whose_engine_reports_nothing_has_no_usage_event() {
    let fake = fake(vec![text("hi")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(usages(&events), []);
    assert_eq!(events.last(), Some(&done()));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_cap_reports_the_usage_of_every_round_as_partial_before_done() {
    let fake = fake(vec![calls_with(
        json!({"prompt_eval_count": 10, "eval_count": 2}),
    )])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let got = usages(&events);
    let rounds = ollama::MAX_ROUNDS as u64;
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].input, got[0].output),
        (Some(10 * rounds), Some(2 * rounds))
    );
    assert!(got[0].partial);
    let n = events.len();
    assert!(matches!(events[n - 3], StreamEvent::Usage(_)), "{events:?}");
    assert_eq!(events[n - 1], done());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_error_after_a_round_reports_the_usage_before_the_error() {
    let fake = fake(vec![
        calls_with(json!({"prompt_eval_count": 100, "eval_count": 20})),
        status(400, "context too long"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let got = usages(&events);
    assert_eq!(got.len(), 1, "{events:?}");
    assert_eq!((got[0].input, got[0].partial), (Some(100), true));
    let n = events.len();
    assert!(matches!(events[n - 2], StreamEvent::Usage(_)), "{events:?}");
    assert!(matches!(events[n - 1], StreamEvent::Error(_)));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_round_that_omits_the_prompt_count_is_a_field_gap_not_a_partial_turn() {
    // Ollama leaves `prompt_eval_count` out when the prompt was cached.
    let fake = fake(vec![
        calls_with(json!({"prompt_eval_count": 100, "eval_count": 20})),
        text_with("Found it", json!({"eval_count": 30})),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let got = usages(&finish(&mut lab.rx).await);
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].input, got[0].output, got[0].partial),
        (Some(100), Some(50), false)
    );
}

#[tokio::test]
async fn the_request_the_server_rejected_is_not_a_round_of_the_usage() {
    let fake = fake(vec![
        status(400, "{\"error\":\"this model does not support tools\"}"),
        text_with(
            "plain answer",
            json!({"prompt_eval_count": 12, "eval_count": 34}),
        ),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    let got = usages(&events);
    assert_eq!(got.len(), 1, "{events:?}");
    assert_eq!(
        (got[0].input, got[0].output, got[0].partial),
        (Some(12), Some(34), false)
    );
}

// Profiles (S3) ------------------------------------------------------------------

mod profile_loop {
    use super::*;
    use crate::core::ai::chat::model_profiles::{Key, ModelProfile};

    const ROW: ModelProfile = ModelProfile {
        key: Key::Family("llama3"),
        think: None,
        rounds: None,
        addendum: None,
        reminders: true,
    };

    /// Runs one turn of `request` with `table` and returns every event.
    async fn turn(
        table: &[ModelProfile],
        lab: &Lab,
        port: u16,
        request: ChatRequest,
    ) -> Vec<StreamEvent> {
        turn_on(ollama::Profile::Ollama, table, lab, port, request).await
    }

    /// `turn` on the wire of `profile`.
    async fn turn_on(
        profile: ollama::Profile,
        table: &[ModelProfile],
        lab: &Lab,
        port: u16,
        request: ChatRequest,
    ) -> Vec<StreamEvent> {
        let (tx, mut rx, dispatch) = direct(lab);
        let run = async {
            ollama::tool_turn_in(
                table,
                profile,
                &request,
                port,
                dispatch,
                &Timeouts::SERVER,
                &tx,
                None,
            )
            .await;
            drop(tx);
        };
        let drain = async {
            let mut events = Vec::new();
            while let Some(event) = rx.recv().await {
                if event != StreamEvent::Reading {
                    events.push(event);
                }
            }
            events
        };
        tokio::join!(run, drain).1
    }

    #[tokio::test]
    async fn a_profile_limit_applies_only_to_its_family() {
        let table = [ModelProfile {
            rounds: Some(3),
            ..ROW
        }];
        for (model, requests) in [("llama3:8b", 3), ("qwen2.5:7b", ollama::MAX_ROUNDS)] {
            let fake = fake(vec![calls("find_dir", json!({"query": "curso"}))]).await;
            let lab = lab(fake.port);
            let mut request = ask(&lab, true);
            request.model = Some(model.into());
            turn(&table, &lab, fake.port, request).await;
            assert_eq!(fake.bodies().len(), requests, "{model}");
        }
    }

    #[tokio::test]
    async fn a_row_with_reminders_off_ends_an_announcing_turn_at_once() {
        for (reminders, requests) in [(false, 1), (true, 2)] {
            let table = [ModelProfile { reminders, ..ROW }];
            let fake = fake(vec![text(ANNOUNCED), text("ok")]).await;
            let lab = lab(fake.port);
            let events = turn(&table, &lab, fake.port, ask(&lab, true)).await;
            assert_eq!(fake.bodies().len(), requests, "{reminders}");
            assert_eq!(events.last(), Some(&done()));
        }
    }

    #[tokio::test]
    async fn a_row_with_reminders_off_also_silences_the_step_check() {
        let table = [ModelProfile {
            reminders: false,
            ..ROW
        }];
        let fake = fake(vec![text(CLAIM), text("I did not commit anything.")]).await;
        let lab = lab(fake.port);
        turn(&table, &lab, fake.port, coding(&lab, "hello")).await;
        assert_eq!(fake.bodies().len(), 1);
    }

    #[tokio::test]
    async fn a_row_with_reminders_off_still_reminds_after_an_empty_answer() {
        let table = [ModelProfile {
            reminders: false,
            ..ROW
        }];
        let fake = fake(vec![text(""), text("ok")]).await;
        let lab = lab(fake.port);
        let events = turn(&table, &lab, fake.port, ask(&lab, true)).await;
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), 2, "{events:?}");
        let messages = bodies[1]["messages"].as_array().unwrap();
        assert_eq!(
            messages.last().unwrap()["content"],
            crate::core::ai::chat::next_step::EMPTY_REMINDER
        );
        assert_eq!(events.last(), Some(&done()));
    }

    #[tokio::test]
    async fn a_row_with_reminders_off_still_reminds_for_a_call_written_as_text() {
        let table = [ModelProfile {
            reminders: false,
            ..ROW
        }];
        let fake = fake(vec![text(&written("find_dir")), text("ok")]).await;
        let lab = lab(fake.port);
        let events = turn(&table, &lab, fake.port, ask(&lab, true)).await;
        assert_eq!(fake.bodies().len(), 2, "{events:?}");
        assert_eq!(reminders(&events), 1, "{events:?}");
    }

    #[tokio::test]
    async fn the_openai_wire_sends_no_think_whatever_the_row() {
        let table = [ModelProfile {
            think: Some(false),
            ..ROW
        }];
        let fake = fake(vec![text("ok")]).await;
        let lab = lab(fake.port);
        let events = turn_on(
            ollama::Profile::OpenAi,
            &table,
            &lab,
            fake.port,
            ask(&lab, true),
        )
        .await;
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), 1, "{events:?}");
        assert!(bodies[0].get("think").is_none(), "{}", bodies[0]);
    }

    #[tokio::test]
    async fn think_rides_the_request_and_a_rejection_is_visible_without_retry() {
        let table = [ModelProfile {
            think: Some(false),
            ..ROW
        }];
        let refusal = r#"{"error":"think value is not supported for this model"}"#;
        let fake = fake(vec![status(400, refusal)]).await;
        let lab = lab(fake.port);
        let events = turn(&table, &lab, fake.port, ask(&lab, true)).await;
        let bodies = fake.bodies();
        assert_eq!(bodies.len(), 1, "no retry without think or tools");
        assert_eq!(bodies[0]["think"], json!(false));
        assert!(
            matches!(events.last(), Some(StreamEvent::Error(_))),
            "{events:?}"
        );
        assert!(!events.iter().any(|e| matches!(e, StreamEvent::Notice(_))));
    }
}

// An answer cut at the output limit (`done_reason: "length"`) ---------------

/// A reply with plain text that the model cut at its output limit.
fn cut(content: &str) -> Step {
    lines(&[
        json!({"message": {"content": content}, "done": false}),
        json!({"message": {"content": ""}, "done": true, "done_reason": "length"}),
    ])
}

fn notices(events: &[StreamEvent], line: &str) -> usize {
    let line = StreamEvent::Notice(line.into());
    events.iter().filter(|e| **e == line).count()
}

// One automatic continuation, in the same turn, with the cut text kept.
#[tokio::test]
async fn a_cut_answer_gets_one_continuation_in_the_same_turn() {
    let fake = fake(vec![cut("The first half, and"), text(" the second half.")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(notices(&events, ollama::CONTINUE_NOTICE), 1, "{events:?}");
    assert_eq!(notices(&events, ollama::LENGTH_NOTICE), 0, "{events:?}");
    assert_eq!(events.last(), Some(&done()), "{events:?}");
    // The continuation joins the cut text: no line break in mid-sentence.
    let shown: String = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Delta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, "The first half, and the second half.");
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2);
    let messages = bodies[1]["messages"].as_array().unwrap();
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "assistant");
    assert_eq!(messages[n - 2]["content"], "The first half, and");
    assert_eq!(messages[n - 1]["role"], "user");
    assert_eq!(messages[n - 1]["content"], ollama::CONTINUE_PROMPT);
}

// A second cut stops with a visible line; the same step is never asked again.
#[tokio::test]
async fn a_second_cut_stops_with_a_notice_and_no_third_request() {
    let fake = fake(vec![cut("one"), cut(" two"), text("never asked")]).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), 2, "{events:?}");
    assert_eq!(notices(&events, ollama::CONTINUE_NOTICE), 1, "{events:?}");
    assert_eq!(notices(&events, ollama::LENGTH_NOTICE), 1, "{events:?}");
    let [.., notice, last] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(*notice, StreamEvent::Notice(ollama::LENGTH_NOTICE.into()));
    assert_eq!(
        *last,
        StreamEvent::Done(crate::core::ai::chat::engine::Finish::Length),
        "{events:?}"
    );
}

// Without a request left in the turn there is no continuation, only the line.
#[tokio::test]
async fn a_cut_answer_at_the_last_request_of_the_turn_gets_the_notice() {
    let limit = ollama::max_rounds(ask(&lab(1), true).families, None);
    let mut steps = vec![];
    for _ in 1..limit {
        steps.push(calls("find_dir", json!({"query": "curso"})));
    }
    steps.push(cut("cut"));
    let fake = fake(steps).await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(fake.bodies().len(), limit, "{events:?}");
    assert_eq!(notices(&events, ollama::CONTINUE_NOTICE), 0, "{events:?}");
    assert_eq!(notices(&events, ollama::LENGTH_NOTICE), 1, "{events:?}");
}

// The continuation of a cut answer is judged as any answer: a closing after
// its announced step still gets the turn's one reminder, and no more.
#[tokio::test]
async fn a_cut_answer_continued_with_a_closing_shares_the_single_reminder() {
    let fake = fake(vec![
        cut("Created the file."),
        text(" I'll run pytest next. Let me know if you need anything else \u{1F60A}"),
        text("I'll run pytest next. Hope this helps! \u{1F60A}"),
        text("never asked"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 1, ask(&lab, true));
    let events = finish(&mut lab.rx).await;
    assert_eq!(notices(&events, ollama::CONTINUE_NOTICE), 1, "{events:?}");
    assert_eq!(next_step_reminders(&events), 1, "{events:?}");
    assert_eq!(fake.bodies().len(), 3, "{events:?}");
    assert_eq!(events.last(), Some(&done()), "{events:?}");
}

// A queued note between tool rounds (chat-turn-input, PR2) -------------------

/// The messages of the request after the tool round of a turn whose call
/// waited for the user while the app sent `snapshot` for turn `turn_of`, and
/// the turn's events.
async fn round_with_snapshot(turn_of: u64, snapshot: &str) -> (Vec<Value>, Vec<StreamEvent>) {
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        text("done"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 4, ask(&lab, true));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    lab.chats.notes(pane(1), turn_of, Some(snapshot.into()), 0);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    let events = finish(&mut lab.rx).await;
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2, "one request after the round");
    // The first request never carries it.
    assert!(!bodies[0].to_string().contains(snapshot));
    let messages = bodies[1]["messages"].as_array().unwrap().clone();
    (messages, events)
}

fn notes_taken(events: &[StreamEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::NoteTaken(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

// Spec (chat-pane delta, Delivered between tool rounds).
#[tokio::test]
async fn a_note_queued_during_a_round_goes_as_a_user_message_after_its_tool_results() {
    let (messages, events) = round_with_snapshot(4, "use the staging db").await;
    let n = messages.len();
    assert_eq!(messages[n - 2]["role"], "tool");
    assert_eq!(
        messages[n - 1],
        json!({"role": "user", "content": "use the staging db"})
    );
    assert_eq!(notes_taken(&events), ["use the staging db"]);
    // Said after the round's result and before the answer.
    let taken = events
        .iter()
        .position(|e| matches!(e, StreamEvent::NoteTaken(_)))
        .unwrap();
    let result = events
        .iter()
        .position(|e| matches!(e, StreamEvent::ToolResult { .. }))
        .unwrap();
    let answer = events
        .iter()
        .position(|e| *e == StreamEvent::Delta("done".into()))
        .unwrap();
    // Said once the request that carries it was answered.
    assert!(result < taken && answer < taken, "{events:?}");
}

// Review finding R4: a note whose request fails was never seen by the model,
// so it is not reported taken: the app keeps it and sends it at turn end.
#[tokio::test]
async fn a_note_whose_request_fails_is_not_reported_taken() {
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        status(500, "boom"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 4, ask(&lab, true));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    lab.chats
        .notes(pane(1), 4, Some("use the staging db".into()), 0);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    let events = finish(&mut lab.rx).await;
    assert!(notes_taken(&events).is_empty(), "{events:?}");
    assert!(
        matches!(events.last(), Some(StreamEvent::Error(_))),
        "{events:?}"
    );
}

// Review finding R4-001: the same text queued again on purpose, after the
// app handled the first NoteTaken, reaches the model again.
#[tokio::test]
async fn the_same_text_queued_again_after_the_app_saw_it_taken_goes_again() {
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        calls("run_in_pane", json!({"command": "pwd"})),
        text("done"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 4, ask(&lab, true));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    lab.chats.notes(pane(1), 4, Some("yes".into()), 0);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    // The app handled the first NoteTaken (one acked) and the user queued
    // `yes` again.
    lab.chats.notes(pane(1), 4, Some("yes".into()), 1);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    finish(&mut lab.rx).await;
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 3);
    let yes = bodies[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user" && m["content"] == "yes")
        .count();
    assert_eq!(yes, 2, "{}", bodies[2]);
}

// A snapshot that still starts with a note the turn already delivered (the
// app has not seen its NoteTaken yet) gives the model only the new text.
#[tokio::test]
async fn a_snapshot_with_a_delivered_note_in_front_sends_only_the_new_text() {
    let fake = fake(vec![
        calls("run_in_pane", json!({"command": "ls"})),
        calls("run_in_pane", json!({"command": "pwd"})),
        text("done"),
    ])
    .await;
    let mut lab = lab(fake.port);
    lab.chats.send(pane(1), 4, ask(&lab, true));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    lab.chats.notes(pane(1), 4, Some("a".into()), 0);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    let (turn, id, _) = next_call(&mut lab.rx).await;
    // The app queued `b` before it handled the NoteTaken of `a`.
    lab.chats.notes(pane(1), 4, Some("a\n\nb".into()), 0);
    assert!(lab.chats.decide(pane(1), turn, id, Decision::Sent));
    finish(&mut lab.rx).await;
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 3);
    let users: Vec<String> = bodies[2]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "user")
        .map(|m| m["content"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(users.iter().filter(|u| *u == "a").count(), 1, "{users:?}");
    assert_eq!(users.last().map(String::as_str), Some("b"), "{users:?}");
}

// Without a note (here a stale snapshot) the request is as before.
#[tokio::test]
async fn a_stale_snapshot_leaves_the_request_after_the_round_unchanged() {
    let (messages, events) = round_with_snapshot(3, "stale").await;
    assert_eq!(messages.last().unwrap()["role"], "tool");
    assert!(!Value::Array(messages).to_string().contains("stale"));
    assert!(notes_taken(&events).is_empty());
}

// A turn that ends without another request leaves the note to the app.
#[tokio::test]
async fn a_turn_with_no_further_round_never_takes_the_note() {
    let fake = fake(vec![text("hi")]).await;
    let lab = lab(fake.port);
    let (tx, mut rx, dispatch) = direct(&lab);
    let notes = ollama::Notes::default();
    notes.set(Some("later".into()));
    let request = ask(&lab, true);
    let turn = ollama::tool_turn(&request, fake.port, dispatch, &Timeouts::SERVER, &tx);
    ollama::NOTES.scope(notes.clone(), turn).await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    assert!(notes_taken(&events).is_empty(), "{events:?}");
    assert_eq!(notes.take().as_deref(), Some("later"));
}

// Chat guardrails (#911, S1b) -------------------------------------------------

/// Answers every ask with `y`.
struct Yes;

impl crate::runtime::tools::Approver for Yes {
    fn ask(
        &self,
        _: crate::core::ai::chat::engine::CallId,
        _: &ApprovalAsk,
    ) -> futures::future::BoxFuture<'static, crate::core::ai::chat::engine::Answer> {
        use futures::FutureExt;
        async { Decision::Sent.into() }.boxed()
    }
}

fn masked_counts(events: &[StreamEvent]) -> Vec<(usize, usize)> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Masked { secrets, personal } => Some((*secrets, *personal)),
            _ => None,
        })
        .collect()
}

// E2: a tool result with a secret never reaches the next request of a cloud
// model, whatever tool produced it (here a user MCP server).
#[tokio::test]
async fn a_cloud_models_tool_result_with_a_secret_is_masked_in_the_next_request() {
    let (second, events) = mcp_round(&format!(
        "clave: hunter2 and {}",
        "sk-ant-api03-AAAAAAAAAAAAAAAAAAAA"
    ))
    .await;
    assert!(second.contains("[REDACTED]"), "{second}");
    assert!(!second.contains("hunter2"), "{second}");
    assert!(!second.contains("AAAAAAAA"), "{second}");
    assert_eq!(masked_counts(&events), [(2, 0)], "{events:?}");
}

// E2 with personal data: the email goes back as a numbered placeholder.
#[tokio::test]
async fn a_cloud_models_tool_result_with_an_email_comes_back_as_a_placeholder() {
    let (second, events) = mcp_round("mail ana@example.com, clave: hunter2").await;
    assert!(
        second.contains("mail [EMAIL_1], clave: [REDACTED]"),
        "{second}"
    );
    assert!(!second.contains("example.com"), "{second}");
    assert_eq!(masked_counts(&events), [(1, 1)], "{events:?}");
}

/// A cloud model's one round with a user MCP server that answers `result`:
/// the next request's body and the app's events.
async fn mcp_round(result: &str) -> (String, Vec<StreamEvent>) {
    use crate::runtime::mcp::external::{
        ExternalSet,
        fake::{host_env, lab as mcp_lab, timeouts},
    };
    let mcp = mcp_lab();
    let server = mcp.server("fake", "echo", result);
    let set = Arc::new(
        ExternalSet::start(
            &[&server],
            &mcp.home,
            host_env,
            timeouts(Duration::from_secs(10)),
        )
        .await,
    );
    let fake = fake(vec![calls("fake__echo", json!({"q": "hi"})), text("done")]).await;
    let lab = lab(fake.port);
    let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
    let mut scope = TurnScope::new(tx.clone(), Locality::Local, lab.home.clone());
    scope.ollama_cloud = true;
    scope.approver = Arc::new(Yes);
    assert!(scope.external.set(set.clone()).is_ok());
    let dispatch = lab.host.dispatch(scope);
    let mut request = ask(&lab, true);
    request.model = Some("gpt-oss:120b-cloud".into());
    if let Tools::On { external, .. } = &mut request.tools {
        **external = set.qualified().clone();
    }
    ollama::tool_turn(&request, fake.port, dispatch, &Timeouts::SERVER, &tx).await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    let bodies = fake.bodies();
    assert_eq!(bodies.len(), 2, "{events:?}");
    (bodies[1].to_string(), events)
}

/// The tool loop for one round of `find_dir` with the user's note queued, on
/// a turn whose host scope says cloud or not.
async fn round_with_a_secret_note(cloud: bool) -> (Value, Vec<StreamEvent>) {
    round_with_a_note(cloud, "use clave: hunter2 here").await
}

async fn round_with_a_note(cloud: bool, note: &str) -> (Value, Vec<StreamEvent>) {
    let fake = fake(vec![
        calls("find_dir", json!({"query": "curso"})),
        text("done"),
    ])
    .await;
    let lab = lab(fake.port);
    let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
    let mut scope = TurnScope::new(tx.clone(), Locality::Local, lab.home.clone());
    scope.ollama_cloud = cloud;
    let dispatch = lab.host.dispatch(scope);
    let notes = ollama::Notes::default();
    notes.set(Some(note.into()));
    let request = ask(&lab, true);
    let turn = ollama::tool_turn(&request, fake.port, dispatch, &Timeouts::SERVER, &tx);
    super::with_fresh_guard(ollama::NOTES.scope(notes, turn)).await;
    drop(tx);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    (fake.bodies()[1].clone(), events)
}

// E3: a note queued during a cloud turn is masked in the request, but the app
// still hears the note as the user wrote it, so it matches its queue.
#[tokio::test]
async fn a_note_queued_during_a_cloud_turn_is_masked_and_counted() {
    let (body, events) = round_with_a_secret_note(true).await;
    let body = body.to_string();
    assert!(body.contains("use clave: [REDACTED] here"), "{body}");
    assert!(!body.contains("hunter2"), "{body}");
    assert_eq!(notes_taken(&events), ["use clave: hunter2 here"]);
    assert_eq!(masked_counts(&events), [(1, 0)]);
}

// E3 with personal data: the note goes as a placeholder, counted once.
#[tokio::test]
async fn an_email_in_a_note_queued_during_a_cloud_turn_goes_as_a_placeholder() {
    let (body, events) = round_with_a_note(true, "mail ana@example.com").await;
    let body = body.to_string();
    assert!(body.contains("mail [EMAIL_1]"), "{body}");
    assert!(!body.contains("example.com"), "{body}");
    assert_eq!(notes_taken(&events), ["mail ana@example.com"]);
    assert_eq!(masked_counts(&events), [(0, 1)]);
}

#[tokio::test]
async fn a_note_queued_during_a_local_turn_goes_as_written() {
    let (body, events) = round_with_a_secret_note(false).await;
    assert!(
        body.to_string().contains("use clave: hunter2 here"),
        "{body}"
    );
    assert!(masked_counts(&events).is_empty());
}
