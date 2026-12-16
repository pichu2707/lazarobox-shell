//! The tool loop against a window it can overflow: results are fitted to what
//! is left of the window before each request, and a server that still says the
//! request is too big gets one retry with smaller results. Real sockets, the
//! fakes of `ollama_tests`.

use std::sync::atomic::{AtomicUsize, Ordering};

use futures::{FutureExt, future::BoxFuture};
use serde_json::{Value, json};

use super::{
    llamacpp_tests::{chunk, sse, sse_call, sse_text},
    ollama::{Profile, prompt_tokens, tool_turn_with_window},
    ollama_tests::{Lab, ask, fake, lab, status},
    tests::done,
    *,
};
use crate::{
    core::ai::{
        orchestra::Toolset,
        tools::{Call, label},
    },
    runtime::mcp::{Dispatch, Outcome},
};

const NONCE: &str = "0123456789abcdef";

/// A dispatch that answers `list_panes` with two lines and any read with
/// `big`, as an error when `fail`; it counts the calls it runs.
struct Panes {
    big: String,
    fail: bool,
    runs: Arc<AtomicUsize>,
}

impl Dispatch for Panes {
    fn cloud(&self) -> bool {
        false
    }

    fn call(&self, call: Call) -> BoxFuture<'static, Outcome> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        let (text, is_error) = match call {
            Call::ListPanes => ("pane 1: shell\npane 2: build".to_owned(), false),
            _ if self.fail => (self.big.clone(), true),
            _ => (label::wrap(NONCE, &self.big), false),
        };
        async move { Outcome { text, is_error } }.boxed()
    }
}

fn pane_text() -> String {
    (0..400)
        .map(|i| format!("line {i:04} of the build\n"))
        .collect()
}

/// A coordinator turn: `list_panes`, a big `read_pane`, then an answer.
fn coordinator(lab: &Lab) -> ChatRequest {
    let mut request = ask(lab, true);
    request.families = Toolset::Orchestrator.families();
    request
}

async fn run(
    server: &super::ollama_tests::Fake,
    request: &ChatRequest,
    window: Option<usize>,
    panes: Panes,
) -> Vec<StreamEvent> {
    run_on(Profile::OpenAi, server, request, window, panes).await
}

async fn run_on(
    profile: Profile,
    server: &super::ollama_tests::Fake,
    request: &ChatRequest,
    window: Option<usize>,
    panes: Panes,
) -> Vec<StreamEvent> {
    let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
    let dispatch: Arc<dyn Dispatch> = Arc::new(panes);
    let work = async {
        let timeouts = &Timeouts::SERVER;
        tool_turn_with_window(
            profile,
            request,
            server.port,
            dispatch,
            timeouts,
            &tx,
            window,
        )
        .await;
        drop(tx);
    };
    let drain = async {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    };
    tokio::join!(work, drain).1
}

fn panes(big: String, fail: bool) -> (Panes, Arc<AtomicUsize>) {
    let runs = Arc::new(AtomicUsize::new(0));
    let panes = Panes {
        big,
        fail,
        runs: runs.clone(),
    };
    (panes, runs)
}

fn notices(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Notice(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}

fn tool_content(body: &Value, nth: usize) -> String {
    let tools: Vec<&Value> = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .collect();
    tools[nth]["content"].as_str().unwrap().to_owned()
}

fn script() -> Vec<super::ollama_tests::Step> {
    vec![
        sse_call("list_panes", "{}", Some("a")),
        sse_call("read_pane", "{\"pane\":2}", Some("b")),
        sse_text("the build is green"),
    ]
}

// The reported case: a 4096-token window, list_panes, then a big read_pane.
#[tokio::test]
async fn a_big_read_pane_is_cut_to_the_window_and_the_turn_answers() {
    let server = fake(script()).await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), Some(4_096), panes).await;
    assert_eq!(events.last(), Some(&done()), "{events:?}");
    let said = notices(&events);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(
        said[0].starts_with("tool output cut to fit the 4096-token window: read_pane "),
        "{said:?}"
    );
    let bodies = server.bodies();
    assert_eq!(bodies.len(), 3);
    let sent = tool_content(&bodies[2], 1);
    assert!(
        sent.contains("line 0399 of the build\n\n</untrusted-tool-output id=\"0123456789abcdef\">"),
        "the end is kept: {sent}"
    );
    assert!(
        sent.contains("cut here to fit the context window"),
        "{sent}"
    );
    let tokens = prompt_tokens(&serde_json::to_vec(&bodies[2]).unwrap());
    assert!(tokens <= 4_096 * 75 / 100, "{tokens} tokens");
    assert!(tool_content(&bodies[2], 0).contains("pane 1: shell\npane 2: build"));
}

#[tokio::test]
async fn a_window_with_room_cuts_nothing_and_says_nothing() {
    let server = fake(script()).await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), Some(65_536), panes).await;
    assert_eq!(events.last(), Some(&done()));
    assert!(notices(&events).is_empty());
    assert_eq!(
        tool_content(&server.bodies()[2], 1),
        label::wrap(NONCE, &pane_text())
    );
}

#[tokio::test]
async fn an_unknown_window_cuts_nothing() {
    let server = fake(script()).await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), None, panes).await;
    assert!(notices(&events).is_empty());
    assert_eq!(
        tool_content(&server.bodies()[2], 1),
        label::wrap(NONCE, &pane_text())
    );
}

#[tokio::test]
async fn an_error_result_is_never_cut() {
    let server = fake(script()).await;
    let lab = lab(server.port);
    let refusal = format!(
        "refused: {}",
        "the folder is outside the project. ".repeat(200)
    );
    let (panes, _) = panes(refusal.clone(), true);
    let events = run(&server, &coordinator(&lab), Some(4_096), panes).await;
    assert!(
        notices(&events).iter().all(|n| !n.contains("cut to fit")),
        "{events:?}"
    );
    assert_eq!(tool_content(&server.bodies()[2], 1), refusal);
}

fn exceeded(needed: usize, window: usize) -> String {
    json!({"error": {"code": 400, "message": format!("request ({needed} tokens) exceeds the available context size ({window} tokens), try increasing it"),
        "type": "exceed_context_size_error", "n_prompt_tokens": needed, "n_ctx": window}})
    .to_string()
}

// The server's own count teaches the window; the retry runs no tool again.
#[tokio::test]
async fn an_exceeded_context_is_retried_once_with_smaller_results() {
    let mut steps = script();
    steps.insert(2, status(400, &exceeded(5_658, 4_096)));
    let server = fake(steps).await;
    let lab = lab(server.port);
    let (panes, runs) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), None, panes).await;
    assert_eq!(events.last(), Some(&done()), "{events:?}");
    assert_eq!(runs.load(Ordering::SeqCst), 2, "no tool ran twice");
    let said = notices(&events);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("4096-token window"), "{said:?}");
    let bodies = server.bodies();
    assert_eq!(bodies.len(), 4);
    assert_eq!(
        tool_content(&bodies[2], 1),
        label::wrap(NONCE, &pane_text()),
        "the first try went whole"
    );
    assert!(tool_content(&bodies[3], 1).contains("cut here"));
}

#[tokio::test]
async fn a_second_exceeded_context_ends_with_one_clear_line() {
    let mut steps = script();
    steps.insert(2, status(400, &exceeded(5_658, 4_096)));
    steps.insert(3, status(400, &exceeded(4_000, 4_096)));
    let server = fake(steps).await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), None, panes).await;
    let Some(StreamEvent::Error(ChatError::Failed(line))) = events.last() else {
        panic!("{events:?}");
    };
    assert_eq!(
        line,
        "context window too small: this turn needs about 4000 tokens and the server's window is 4096; raise the context in the server args (for example -c 8192) or choose another model"
    );
    assert_eq!(server.bodies().len(), 4, "one retry, no more");
}

#[tokio::test]
async fn nothing_to_cut_ends_with_the_clear_line_at_once() {
    let server = fake(vec![status(400, &exceeded(5_658, 4_096))]).await;
    let lab = lab(server.port);
    let (panes, _) = panes(String::new(), false);
    let events = run(&server, &ask(&lab, true), None, panes).await;
    let Some(StreamEvent::Error(ChatError::Failed(line))) = events.last() else {
        panic!("{events:?}");
    };
    assert!(line.starts_with("context window too small: this turn needs about 5658 tokens and the server's window is 4096;"), "{line}");
    assert!(!line.contains("HTTP") && !line.contains("{"), "{line}");
    assert_eq!(server.bodies().len(), 1);
}

#[tokio::test]
async fn another_400_keeps_its_text() {
    let server = fake(vec![status(400, "{\"error\":\"bad thing\"}")]).await;
    let lab = lab(server.port);
    let (panes, _) = panes(String::new(), false);
    let events = run(&server, &ask(&lab, true), Some(4_096), panes).await;
    assert_eq!(
        events.last(),
        Some(&StreamEvent::Error(ChatError::Failed(
            "HTTP 400: {\"error\":\"bad thing\"}".into()
        )))
    );
}

// Plain chat on Ollama: the window is the `num_ctx` the request carries.
#[tokio::test]
async fn an_ollama_turn_is_fitted_to_its_num_ctx() {
    let server = fake(vec![
        super::ollama_tests::calls("find_dir", json!({"query": "build"})),
        super::ollama_tests::text("found it"),
    ])
    .await;
    let lab = lab(server.port);
    let mut request = ask(&lab, true);
    request.ollama.num_ctx = Some(2_048);
    let (panes, _) = panes(pane_text(), false);
    let events = run_on(Profile::Ollama, &server, &request, None, panes).await;
    assert_eq!(events.last(), Some(&done()), "{events:?}");
    assert_eq!(notices(&events).len(), 1, "{events:?}");
    let bodies = server.bodies();
    let sent = tool_content(&bodies[1], 0);
    assert!(sent.contains("cut here"), "{sent}");
}

fn tokens_of(body: &Value) -> usize {
    prompt_tokens(&serde_json::to_vec(body).unwrap())
}

fn error_script() -> Vec<super::ollama_tests::Step> {
    vec![
        super::ollama_tests::calls("find_dir", json!({"query": "build"})),
        super::ollama_tests::text("found it"),
    ]
}

// Rule: only a server that would cut in silence (Ollama) is stopped before a
// request, and only when the estimate passes the whole window. A request near
// the window (here 85 to 95%) is sent.
#[tokio::test]
async fn a_turn_near_the_window_is_sent_on_both_wires() {
    for profile in [Profile::Ollama, Profile::OpenAi] {
        let server = fake(match profile {
            Profile::Ollama => error_script(),
            Profile::OpenAi => vec![
                sse_call("find_dir", "{\"query\":\"build\"}", Some("a")),
                sse_text("found it"),
            ],
        })
        .await;
        let lab = lab(server.port);
        let mut request = ask(&lab, true);
        request.ollama.num_ctx = Some(8_192);
        // An error result is never cut: it stays and fills the window.
        let (panes, _) = panes("é".repeat(27_000), true);
        let events = run_on(profile, &server, &request, Some(8_192), panes).await;
        assert_eq!(events.last(), Some(&done()), "{profile:?}: {events:?}");
        let used = tokens_of(&server.bodies()[1]);
        assert!(
            (8_192 * 85 / 100..8_192 * 95 / 100).contains(&used),
            "{used}"
        );
    }
}

#[tokio::test]
async fn ollama_is_stopped_when_the_estimate_passes_the_whole_window() {
    let server = fake(error_script()).await;
    let lab = lab(server.port);
    let mut request = ask(&lab, true);
    request.ollama.num_ctx = Some(8_192);
    let (panes, _) = panes("é".repeat(40_000), true);
    let events = run_on(Profile::Ollama, &server, &request, None, panes).await;
    let Some(StreamEvent::Error(ChatError::Failed(line))) = events.last() else {
        panic!("{events:?}");
    };
    assert!(line.starts_with("context window too small:"), "{line}");
    assert!(
        line.contains("num_ctx_cap") && !line.contains("server args"),
        "{line}"
    );
    assert_eq!(server.bodies().len(), 1);
}

// Accented text weighs its characters, not its UTF-8 bytes.
#[tokio::test]
async fn spanish_text_is_not_cut_for_its_bytes() {
    let server = fake(error_script()).await;
    let lab = lab(server.port);
    let mut request = ask(&lab, true);
    request.ollama.num_ctx = Some(8_192);
    let spanish = "áéíóú ñ ".repeat(2_000);
    let (panes, _) = panes(spanish.clone(), false);
    let events = run_on(Profile::Ollama, &server, &request, None, panes).await;
    assert!(notices(&events).is_empty(), "{events:?}");
    assert_eq!(
        tool_content(&server.bodies()[1], 0),
        label::wrap(NONCE, &spanish)
    );
}

// Three rounds: one marker per result, true numbers, a notice only for a change.
#[tokio::test]
async fn cuts_over_three_rounds_keep_one_marker_and_say_each_change_once() {
    let call = || sse_call("read_pane", "{\"pane\":2}", None);
    let server = fake(vec![call(), call(), call(), sse_text("done")]).await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), Some(4_096), panes).await;
    assert_eq!(events.last(), Some(&done()), "{events:?}");
    let said = notices(&events);
    let unique: std::collections::HashSet<&String> = said.iter().collect();
    assert_eq!(said.len(), unique.len(), "a notice twice: {said:?}");
    let last = server.bodies().pop().unwrap();
    let body = pane_text().chars().count();
    for n in 0..3 {
        let sent = tool_content(&last, n);
        assert!(sent.matches("cut here").count() <= 1, "{sent}");
        if sent.contains("cut here") {
            assert!(sent.contains(&format!("of {body} characters")), "{sent}");
        }
    }
}

// What a run reports as unconfirmed sits before the wrapper and survives.
#[tokio::test]
async fn an_unconfirmed_run_keeps_its_status_whatever_is_cut() {
    let server = fake(vec![
        sse_call("read_pane", "{\"pane\":2}", None),
        sse_text("ok"),
    ])
    .await;
    let lab = lab(server.port);
    let status = "Ran in pane 2; could not confirm it finished after 30 s. Output so far:";
    let text = format!("{status}\n{}", label::wrap(NONCE, &pane_text()));
    let mut request = coordinator(&lab);
    request.families = request
        .families
        .with(crate::core::ai::tools::registry::Family::Exec);
    struct Run(String);
    impl Dispatch for Run {
        fn cloud(&self) -> bool {
            false
        }
        fn call(&self, _: Call) -> BoxFuture<'static, Outcome> {
            let text = self.0.clone();
            async move {
                Outcome {
                    text,
                    is_error: false,
                }
            }
            .boxed()
        }
    }
    let (tx, mut rx) = mpsc::channel(TURN_CHANNEL);
    let dispatch: Arc<dyn Dispatch> = Arc::new(Run(text.clone()));
    let timeouts = &Timeouts::SERVER;
    let window = Some(2_048);
    tool_turn_with_window(
        Profile::OpenAi,
        &request,
        server.port,
        dispatch,
        timeouts,
        &tx,
        window,
    )
    .await;
    drop(tx);
    while rx.recv().await.is_some() {}
    let sent = tool_content(&server.bodies()[1], 0);
    assert!(
        sent.starts_with(status) && sent.contains("cut here"),
        "{sent}"
    );
    assert!(sent.ends_with(label::DATA_NOTE), "{sent}");
}

// Text with no spaces between words weighs about a token a character.
#[test]
fn the_estimate_weighs_scripts_without_words_by_the_character() {
    let json = |text: &str| serde_json::to_vec(&json!({"content": text})).unwrap();
    assert_eq!(prompt_tokens(&json(&"a".repeat(400))), 100);
    assert_eq!(
        prompt_tokens(&json(&"\u{e1}\u{f1}\u{fa} ".repeat(100))),
        100
    );
    for wide in ["\u{4e2d}", "\u{3042}", "\u{d55c}", "\u{1f600}"] {
        assert_eq!(prompt_tokens(&json(&wide.repeat(400))), 400, "{wide}");
    }
}

#[tokio::test]
async fn a_cjk_result_is_cut_for_its_characters() {
    let server = fake(error_script()).await;
    let lab = lab(server.port);
    let mut request = ask(&lab, true);
    request.ollama.num_ctx = Some(8_192);
    let (panes, _) = panes("\u{4e2d}\u{6587}".repeat(3_500), false);
    let events = run_on(Profile::Ollama, &server, &request, None, panes).await;
    assert_eq!(notices(&events).len(), 1, "{events:?}");
    assert!(tokens_of(&server.bodies()[1]) <= 8_192 * 75 / 100);
}

#[tokio::test]
async fn three_big_reads_say_it_once_in_one_short_line() {
    let call = || sse_call("read_pane", "{\"pane\":2}", None);
    let server = fake(vec![
        sse(&[chunk(json!({"tool_calls": (0..3).map(|i| json!({"index": i, "type": "function", "id": format!("c{i}"), "function": {"name": "read_pane", "arguments": "{\"pane\":2}"}})).collect::<Vec<_>>()}), None), chunk(json!({}), Some("tool_calls"))]),
        call(),
        sse_text("done"),
    ])
    .await;
    let lab = lab(server.port);
    let (panes, _) = panes(pane_text(), false);
    let events = run(&server, &coordinator(&lab), Some(4_096), panes).await;
    let said = notices(&events);
    assert!(said[0].contains("(3 results)"), "{said:?}");
    assert_eq!(said[0].matches("read_pane").count(), 1, "{said:?}");
}
