//! A turn that offers tools gets a session; the calls that wait for the user
//! are answered by (pane, turn, call). Real unix sockets and the real clock,
//! every wait bounded; nothing sleeps.

// What only the file-tool tests use is dead code on other systems.
#![cfg_attr(
    not(any(target_os = "linux", target_os = "macos")),
    allow(dead_code, unused_imports)
)]

use std::{path::PathBuf, sync::Mutex, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::{Notify, oneshot},
    time::timeout,
};

use super::{
    tests::{done, request, scripted},
    *,
};
use crate::{
    core::ai::chat::{
        approval::{ApprovalAsk, Reach},
        engine::{CallId, Decision, Finish, ToolStatus, Tools},
    },
    runtime::tools::{Limits, ToolHost, pending},
};

fn pane(n: u32) -> PaneId {
    PaneId::for_test(n)
}

struct Lab {
    dir: tempfile::TempDir,
    home: PathBuf,
    host: Arc<ToolHost>,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("note.txt"), "hello from the note").unwrap();
    let host = ToolHost::new(Some(home.clone().into()), None, None, Limits::default());
    Lab { dir, home, host }
}

/// A runner that never ends the turn by itself.
fn idle() -> Runner {
    Arc::new(|_request, _tx| Box::pin(std::future::pending()))
}

fn tooled(lab: &Lab, runner: Runner) -> (Chats, mpsc::Receiver<Tagged>) {
    let (tx, rx) = mpsc::channel(APP_CHANNEL);
    let dirs = vec![lab.dir.path().join("run")];
    (
        Chats::new(runner, tx).with_tools(lab.host.clone(), dirs),
        rx,
    )
}

/// A cloud engine with tools on, so a read asks.
fn with_tools(lab: &Lab) -> ChatRequest {
    let mut req = request("");
    req.engine = "claude".into();
    req.tools = Tools::On {
        origin: Some(lab.home.clone()),
        external: Default::default(),
        mcp: None,
    };
    req
}

struct Client {
    reader: BufReader<tokio::net::unix::OwnedReadHalf>,
    writer: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    /// Connects to the session of `pane` and initializes MCP.
    async fn open(chats: &Chats, pane: PaneId) -> Client {
        let started = chats.session(pane).expect("a session");
        let (reader, writer) = UnixStream::connect(&started.socket)
            .await
            .unwrap()
            .into_split();
        let mut client = Client {
            reader: BufReader::new(reader),
            writer,
        };
        let hello = json!({"lazarobox": 1, "token": started.token.reveal()});
        client.send(&hello).await;
        assert_eq!(client.reply().await, Some(json!({"ok": true})));
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}});
        client.send(&init).await;
        assert!(client.reply().await.unwrap()["result"].is_object());
        client
    }

    async fn send(&mut self, value: &Value) {
        self.writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    }

    async fn call(&mut self, id: u64, name: &str, arguments: Value) {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}}))
            .await;
    }

    /// The next line, or `None` at the end of the connection.
    async fn reply(&mut self) -> Option<Value> {
        let mut text = String::new();
        let read = timeout(Duration::from_secs(5), self.reader.read_line(&mut text))
            .await
            .expect("no reply");
        match read {
            Ok(0) | Err(_) => None,
            Ok(_) => Some(serde_json::from_str(&text).unwrap()),
        }
    }
}

async fn next(rx: &mut mpsc::Receiver<Tagged>) -> Tagged {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("an event within 5 s")
        .expect("the channel is open")
}

/// The next announced call: (pane, turn, id, what it asks).
async fn next_call(rx: &mut mpsc::Receiver<Tagged>) -> (PaneId, u64, CallId, Option<ApprovalAsk>) {
    loop {
        if let (pane, turn, StreamEvent::ToolCall { id, approval, .. }) = next(rx).await {
            return (pane, turn, id, approval.map(|ask| *ask));
        }
    }
}

async fn next_result(rx: &mut mpsc::Receiver<Tagged>) -> (PaneId, u64, CallId, ToolStatus) {
    loop {
        if let (pane, turn, StreamEvent::ToolResult { id, status, .. }) = next(rx).await {
            return (pane, turn, id, status);
        }
    }
}

/// The ask of a cloud read of `~/note.txt`. The chat's root is HOME, too
/// broad to keep a read in.
fn note(lab: &Lab) -> Option<ApprovalAsk> {
    Some(ApprovalAsk::Read {
        path: lab.home.join("note.txt").to_str().unwrap().into(),
        reach: Reach::Broad,
        cloud: true,
    })
}

// A cloud read: the app hears the ask under its pane and turn, the answer
// reaches the call, and only then the file is read.
// Needs the file tools: they open files below HOME with no symlink (Linux and macOS).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_call_waits_for_the_answer_of_its_pane_and_turn() {
    let lab = lab();
    let (mut chats, mut rx) = tooled(&lab, idle());
    chats.send(pane(1), 7, with_tools(&lab));
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (p, t, id, ask) = next_call(&mut rx).await;
    assert_eq!((p, t, ask), (pane(1), 7, note(&lab)));
    // Answers for another pane, turn or call find nothing and change nothing.
    assert!(!chats.decide(pane(2), 7, id, Decision::Sent));
    assert!(!chats.decide(pane(1), 6, id, Decision::Sent));
    assert!(!chats.decide(pane(1), 7, CallId(id.0 + 1), Decision::Sent));
    assert!(chats.decide(pane(1), 7, id, Decision::Sent));
    // A second answer for the same call is stale.
    assert!(!chats.decide(pane(1), 7, id, Decision::Denied("late")));
    let reply = client.reply().await.unwrap();
    assert_eq!(reply["id"], 5);
    assert_eq!(reply["result"]["isError"], false);
    assert!(
        reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("hello from the note")
    );
    assert_eq!(next_result(&mut rx).await, (pane(1), 7, id, ToolStatus::Ok));
}

// P0b.3: `ChatRequest::families` reaches the turn's session, for what it lists
// and for what it accepts. The default request still lists the four.
#[tokio::test]
async fn the_request_families_decide_what_the_session_lists_and_accepts() {
    use crate::core::ai::tools::registry::{Family, FamilySet};
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    let tools = |reply: Value| -> Vec<String> {
        reply["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});

    chats.send(pane(1), 1, with_tools(&lab));
    let mut client = Client::open(&chats, pane(1)).await;
    client.send(&list).await;
    assert_eq!(
        tools(client.reply().await.unwrap()),
        [
            "find_dir",
            "list_dir",
            "read_file",
            "run_in_pane",
            "list_panes",
            "read_pane"
        ]
    );

    let mut read_only = with_tools(&lab);
    read_only.families = FamilySet::EMPTY.with(Family::Read);
    chats.send(pane(2), 1, read_only);
    let mut client = Client::open(&chats, pane(2)).await;
    client.send(&list).await;
    assert_eq!(
        tools(client.reply().await.unwrap()),
        ["find_dir", "list_dir", "read_file"]
    );
    client
        .call(2, "run_in_pane", json!({"command": "ls"}))
        .await;
    let refused = client.reply().await.unwrap();
    assert_eq!(refused["result"]["isError"], true);
    assert_eq!(refused["result"]["content"][0]["text"], "unknown tool");
}

#[tokio::test]
async fn a_denied_call_never_opens_the_file() {
    let lab = lab();
    let (mut chats, mut rx) = tooled(&lab, idle());
    chats.send(pane(1), 1, with_tools(&lab));
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, id, _) = next_call(&mut rx).await;
    assert!(chats.decide(pane(1), 1, id, Decision::Denied("the user declined")));
    let reply = client.reply().await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(
        text.contains("declined") && !text.contains("hello"),
        "{text}"
    );
    assert_eq!(
        next_result(&mut rx).await,
        (pane(1), 1, id, ToolStatus::Denied)
    );
}

// Two chats: closing one ends only its calls.
// Needs the file tools: they open files below HOME with no symlink (Linux and macOS).
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn closing_one_chat_ends_only_its_own_calls() {
    let lab = lab();
    let (mut chats, mut rx) = tooled(&lab, idle());
    chats.send(pane(1), 1, with_tools(&lab));
    chats.send(pane(2), 1, with_tools(&lab));
    let mut one = Client::open(&chats, pane(1)).await;
    let mut two = Client::open(&chats, pane(2)).await;
    one.call(1, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, first, _) = next_call(&mut rx).await;
    two.call(1, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, second, _) = next_call(&mut rx).await;

    chats.end_session(pane(1));
    assert_eq!(
        next_result(&mut rx).await,
        (pane(1), 1, first, ToolStatus::Denied)
    );
    assert!(chats.session(pane(1)).is_none());
    assert!(!chats.decide(pane(1), 1, first, Decision::Sent));
    // Its client is told or sees the connection end; it is never served.
    assert!(
        one.reply()
            .await
            .is_none_or(|r| r["result"]["isError"] == true)
    );

    // The other chat still waits, and its answer still works.
    assert!(chats.session(pane(2)).is_some());
    assert!(chats.decide(pane(2), 1, second, Decision::Sent));
    assert_eq!(
        two.reply().await.unwrap()["result"]["isError"],
        false,
        "the other chat's call is served"
    );
    assert_eq!(
        next_result(&mut rx).await,
        (pane(2), 1, second, ToolStatus::Ok)
    );
}

// The turn ends (here by finishing; a timeout or a cancel end it the same
// way) while the user has not answered: the call is denied, never approved.
#[tokio::test]
async fn a_turn_that_ends_denies_the_calls_still_waiting() {
    let lab = lab();
    let gate = Arc::new(Notify::new());
    let runner: Runner = {
        let gate = gate.clone();
        Arc::new(move |_request, tx| {
            let gate = gate.clone();
            Box::pin(async move {
                gate.notified().await;
                let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
            })
        })
    };
    let (mut chats, mut rx) = tooled(&lab, runner);
    chats.send(pane(1), 1, with_tools(&lab));
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, id, _) = next_call(&mut rx).await;
    gate.notify_one();
    let reply = client.reply().await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
    let text = reply["result"]["content"][0]["text"].as_str().unwrap();
    assert!(!text.contains("hello"), "{text}");
    assert!(!chats.decide(pane(1), 1, id, Decision::Sent));
}

#[tokio::test]
async fn cancelling_the_turn_denies_its_waiting_calls() {
    let lab = lab();
    let (mut chats, mut rx) = tooled(&lab, idle());
    chats.send(pane(1), 3, with_tools(&lab));
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, id, _) = next_call(&mut rx).await;
    chats.cancel(pane(1));
    assert!(!chats.decide(pane(1), 3, id, Decision::Sent));
    let reply = client.reply().await.unwrap();
    assert_eq!(reply["result"]["isError"], true);
}

#[tokio::test]
async fn a_newer_turn_replaces_the_session_and_ends_the_old_calls() {
    let lab = lab();
    let (mut chats, mut rx) = tooled(&lab, idle());
    chats.send(pane(1), 1, with_tools(&lab));
    let old_token = chats.session(pane(1)).unwrap().token.reveal().to_owned();
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, id, _) = next_call(&mut rx).await;

    chats.send(pane(1), 2, with_tools(&lab));
    assert_ne!(chats.session(pane(1)).unwrap().token.reveal(), old_token);
    assert!(!chats.decide(pane(1), 1, id, Decision::Sent));
    let ended = client.reply().await;
    assert!(ended.is_none_or(|r| r["result"]["isError"] == true));
}

// An adapter that finds its engine cannot be wired (no jail, a layout the jail
// refuses) says so through the wire it was given, and the session goes then,
// not at the next send.
#[tokio::test]
async fn a_turn_that_falls_back_to_text_closes_its_session() {
    let lab = lab();
    let runner: Runner = Arc::new(|request, tx| {
        Box::pin(async move {
            let Tools::On {
                mcp: Some(wire), ..
            } = &request.tools
            else {
                panic!("the turn must carry the session: {:?}", request.tools);
            };
            wire.unwire.call();
            let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
        })
    });
    let (mut chats, mut rx) = tooled(&lab, runner);
    chats.send(pane(1), 1, with_tools(&lab));
    let socket = chats.session(pane(1)).unwrap().socket.clone();
    loop {
        if matches!(next(&mut rx).await.2, StreamEvent::Done(_)) {
            break;
        }
    }
    assert!(!socket.exists(), "the socket goes with the fallback");
    assert!(UnixStream::connect(&socket).await.is_err());
}

#[tokio::test]
async fn a_turn_without_tools_has_no_session_and_closes_the_old_one() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    chats.send(pane(1), 1, request(""));
    assert!(chats.session(pane(1)).is_none());
    chats.send(pane(1), 2, with_tools(&lab));
    let socket = chats.session(pane(1)).unwrap().socket.clone();
    assert!(socket.exists());
    chats.send(pane(1), 3, request(""));
    assert!(chats.session(pane(1)).is_none());
    assert!(!socket.exists(), "the socket of the old session is gone");
}

#[tokio::test]
async fn tools_without_tooling_or_for_an_unknown_engine_run_as_text() {
    let lab = lab();
    let (tx, mut rx) = mpsc::channel(APP_CHANNEL);
    let mut bare = Chats::new(scripted(vec![done()]), tx);
    bare.send(pane(1), 1, with_tools(&lab));
    assert!(bare.session(pane(1)).is_none());
    assert_eq!(next(&mut rx).await.2, done());

    let (mut chats, _rx) = tooled(&lab, idle());
    let mut unknown = with_tools(&lab);
    unknown.engine = "no-such-engine".into();
    chats.send(pane(1), 1, unknown);
    assert!(chats.session(pane(1)).is_none());
}

// The adapter's timers read the turn's pending count: it is set only for a
// turn with tools, and a call that waits for the user is in it.
#[tokio::test]
async fn a_waiting_call_is_counted_for_the_timers_of_its_turn() {
    let lab = lab();
    let (seen_tx, seen_rx) = oneshot::channel();
    let seen = Mutex::new(Some(seen_tx));
    let runner: Runner = Arc::new(move |_request, _tx| {
        let current = pending::current();
        if let Some(tx) = seen.lock().unwrap().take() {
            let _ = tx.send(current);
        }
        Box::pin(std::future::pending())
    });
    let (mut chats, mut rx) = tooled(&lab, runner);
    chats.send(pane(1), 1, with_tools(&lab));
    let count = timeout(Duration::from_secs(5), seen_rx)
        .await
        .unwrap()
        .unwrap()
        .expect("a turn with tools has a pending count");
    assert_eq!(count.count(), 0);
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(5, "read_file", json!({"path": "~/note.txt"}))
        .await;
    let (_, _, id, _) = next_call(&mut rx).await;
    assert_eq!(count.count(), 1);
    assert!(chats.decide(pane(1), 1, id, Decision::Sent));
    client.reply().await.unwrap();
    assert_eq!(count.count(), 0);

    // A turn without tools has none.
    let (none_tx, none_rx) = oneshot::channel();
    let none = Mutex::new(Some(none_tx));
    let (mut plain, _rx) = tooled(
        &lab,
        Arc::new(move |_request, _tx| {
            if let Some(tx) = none.lock().unwrap().take() {
                let _ = tx.send(pending::current().is_some());
            }
            Box::pin(std::future::pending())
        }),
    );
    plain.send(pane(1), 1, request(""));
    assert!(
        !timeout(Duration::from_secs(5), none_rx)
            .await
            .unwrap()
            .unwrap()
    );
}

/// A runner that hands the request it got to the test, then ends the turn.
fn capturing(seen: Arc<Mutex<Vec<ChatRequest>>>) -> Runner {
    Arc::new(move |request, tx| {
        let seen = seen.clone();
        Box::pin(async move {
            seen.lock().unwrap().push(request);
            let _ = tx.send(done()).await;
        })
    })
}

#[tokio::test]
async fn the_runner_gets_the_session_of_the_turn_in_the_request() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = tooled(&lab, capturing(seen.clone()));
    chats.send(pane(1), 1, with_tools(&lab));
    next(&mut rx).await;
    let started = chats.session(pane(1)).expect("a session");
    let seen = seen.lock().unwrap();
    let Tools::On {
        mcp: Some(wire), ..
    } = &seen[0].tools
    else {
        panic!("a wire expected: {:?}", seen[0].tools);
    };
    assert_eq!(wire.socket, started.socket);
    assert_eq!(wire.token.reveal(), started.token.reveal());
}

#[tokio::test]
async fn a_turn_without_tools_gets_no_wire_and_no_session() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = tooled(&lab, capturing(seen.clone()));
    chats.send(pane(1), 1, request(""));
    next(&mut rx).await;
    assert!(chats.session(pane(1)).is_none());
    assert_eq!(seen.lock().unwrap()[0].tools, Tools::Off);
}

fn chat_prompt() -> String {
    use crate::core::ai::{
        chat::prompts::builtin,
        config::{Profile, Task},
    };
    builtin(Profile::Programmer, Task::Chat)
        .trim_end()
        .to_owned()
}

/// What the runner got for a turn sent to `chats` with `req`.
async fn sent(
    chats: &mut Chats,
    rx: &mut mpsc::Receiver<Tagged>,
    seen: &Arc<Mutex<Vec<ChatRequest>>>,
    req: ChatRequest,
) -> ChatRequest {
    let before = seen.lock().unwrap().len();
    chats.send(pane(1), 1, req);
    next(rx).await;
    seen.lock().unwrap()[before].clone()
}

// The tools prompt is not decided here. A session only means the engine MAY be
// wired: `plan` can still fall back to text (no jail, no shim, a refused
// layout), so the adapter hands the runtime both texts and `plan` picks the
// wired one (see the `real_turn` tests in `cli/tests.rs`). Whatever happens
// here, the system prompt of the request is the one the app built.
#[tokio::test]
async fn the_chats_never_rewrite_the_system_prompt() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = tooled(&lab, capturing(seen.clone()));
    let mut req = with_tools(&lab);
    req.system = chat_prompt();
    let got = sent(&mut chats, &mut rx, &seen, req.clone()).await;
    assert!(
        matches!(got.tools, Tools::On { mcp: Some(_), .. }),
        "a session"
    );
    assert_eq!(got.system, chat_prompt());

    // Tools off.
    let mut off = request("");
    off.system = chat_prompt();
    let got = sent(&mut chats, &mut rx, &seen, off).await;
    assert_eq!(got.tools, Tools::Off);
    assert_eq!(got.system, chat_prompt());

    // Tools on for a server engine: its adapter builds an HTTP request and never
    // reads the wire.
    let mut server = req.clone();
    server.engine = "ollama".into();
    let got = sent(&mut chats, &mut rx, &seen, server).await;
    assert_eq!(got.system, chat_prompt());

    // No tooling at all.
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, mut rx) = mpsc::channel(APP_CHANNEL);
    let mut bare = Chats::new(capturing(seen.clone()), tx);
    let got = sent(&mut bare, &mut rx, &seen, req.clone()).await;
    assert!(matches!(got.tools, Tools::On { mcp: None, .. }));
    assert_eq!(got.system, chat_prompt());
}

// The hub cannot open (its folder cannot be made): no session, no wire, and the
// prompt untouched.
#[tokio::test]
async fn a_hub_that_cannot_open_leaves_the_turn_text_with_its_prompt() {
    let lab = lab();
    let blocker = lab.dir.path().join("file");
    std::fs::write(&blocker, "").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, mut rx) = mpsc::channel(APP_CHANNEL);
    let mut chats = Chats::new(capturing(seen.clone()), tx)
        .with_tools(lab.host.clone(), vec![blocker.join("run")]);
    let mut req = with_tools(&lab);
    req.system = chat_prompt();
    let got = sent(&mut chats, &mut rx, &seen, req).await;
    assert!(chats.session(pane(1)).is_none());
    assert!(
        matches!(got.tools, Tools::On { mcp: None, .. }),
        "{:?}",
        got.tools
    );
    assert_eq!(got.system, chat_prompt());
}

// A pane that moves from a CLI engine to Ollama must not keep the socket of
// the CLI session: Ollama opens none of its own.
#[tokio::test]
async fn a_turn_on_ollama_closes_the_cli_session_the_pane_had() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    chats.send(pane(1), 1, with_tools(&lab));
    let socket = chats.session(pane(1)).expect("a session").socket.clone();
    assert!(socket.exists());
    let mut req = with_tools(&lab);
    req.engine = "ollama".into();
    chats.send(pane(1), 2, req);
    assert!(chats.session(pane(1)).is_none());
    assert!(!socket.exists(), "the old socket is still there");
}

// Spec (chat-pane, Closing discards a batch): a closed chat loses its staged
// batch and says how many entries; the disk is untouched and other chats keep
// theirs.
fn stager(lab: &Lab, pane: PaneId) -> Arc<dyn Dispatch> {
    stager_of(lab, StageKey::Pane(pane))
}

fn stager_of(lab: &Lab, key: StageKey) -> Arc<dyn Dispatch> {
    let (tx, rx) = mpsc::channel(64);
    // Nothing reads the events of a staging call: the channel only has to stay open.
    std::mem::forget(rx);
    let proj = lab.home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let mut scope = TurnScope::new(tx, crate::core::ai::tools::Locality::Local, proj);
    scope.families = crate::core::ai::tools::registry::FamilySet::LEGACY
        .with(crate::core::ai::tools::registry::Family::Write);
    scope.stage_key = Some(key);
    lab.host.dispatch(scope)
}

async fn stage(dispatch: &Arc<dyn Dispatch>, path: &str, content: &str) {
    let call = crate::core::ai::tools::Call::WriteFile {
        path: path.into(),
        content: content.into(),
    };
    let out = dispatch.call(call).await;
    assert!(!out.is_error, "{out:?}");
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn closing_a_chat_discards_its_batch_and_counts_the_entries() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    let one = stager(&lab, pane(1));
    stage(&one, "a.txt", "x").await;
    stage(&one, "b.txt", "y").await;
    let two = stager(&lab, pane(2));
    stage(&two, "c.txt", "z").await;
    assert_eq!(chats.close_batch(pane(1)), Some(2));
    assert_eq!(chats.close_batch(pane(1)), None, "nothing left to discard");
    assert!(
        !lab.home.join("proj/a.txt").exists(),
        "the close writes nothing"
    );
    assert_eq!(
        chats.close_batch(pane(2)),
        Some(1),
        "the other chat kept its batch"
    );
    assert_eq!(chats.close_batch(pane(3)), None);
}

// A pane that started a run holds one batch per writer: close, review, apply
// and the badge all go by the pane, whichever key holds the batch.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_chats_serve_every_key_of_a_pane() {
    use crate::core::ai::{chat::review::Badge, orchestra::WorkerKey};
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    let proj = lab.home.join("proj");
    let worker = |n| StageKey::Worker(pane(1), WorkerKey::for_test(1, n));
    let (late, early) = (stager_of(&lab, worker(2)), stager_of(&lab, worker(1)));
    stage(&late, "late.txt", "l").await;
    stage(&early, "early.txt", "e").await;
    stage(&stager(&lab, pane(2)), "other.txt", "o").await;

    // One badge per pane, summed over its keys.
    assert_eq!(chats.batch_badges().unwrap()[&pane(1)], Badge::Orphan(2));
    // Arrival order, not worker number: `late` staged first.
    let Some(BatchEvent::Review(id, _)) = chats.review_batch(pane(1)) else {
        panic!("an orphan of the pane");
    };
    assert_eq!(id.key, worker(2));
    // A turn of the pane owns every key of it, also at the apply.
    chats.send(pane(1), 1, request(""));
    assert_eq!(chats.review_batch(pane(1)), None);
    let live = chats.apply_batch(id, None);
    assert!(
        matches!(live, Some(BatchEvent::Done { ref shown, .. }) if shown == "a turn of this chat is still running"),
        "{live:?}"
    );
    assert!(!proj.join("late.txt").exists());
    chats.cancel(pane(1));
    chats.apply_batch(id, None);
    assert_eq!(std::fs::read_to_string(proj.join("late.txt")).unwrap(), "l");
    let Some(BatchEvent::Review(next, _)) = chats.review_batch(pane(1)) else {
        panic!("the other batch is next");
    };
    assert_eq!(next.key, worker(1));
    // A close drops what is left of every key and spares the other pane.
    assert_eq!(chats.close_batch(pane(1)), Some(1));
    assert_eq!(chats.close_batch(pane(1)), None);
    assert_eq!(chats.close_batch(pane(2)), Some(1));
}

// A worker's batch that was put before the user is only theirs to apply while
// its run lives: through the chats (no run manager here, so no run is live)
// the apply says the run ended and writes nothing.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_chats_refuse_to_apply_a_worker_batch_of_a_run_that_is_not_live() {
    use crate::core::ai::{chat::review::RUN_ENDED, orchestra::WorkerKey};
    let lab = lab();
    let (chats, _rx) = tooled(&lab, idle());
    let key = StageKey::Worker(pane(1), WorkerKey::for_test(1, 1));
    stage(&stager_of(&lab, key), "w.txt", "w").await;
    let id = lab.host.asked_id_for_test(key).unwrap();
    assert_eq!(
        chats.apply_batch(id, None),
        Some(BatchEvent::Done {
            shown: RUN_ENDED.into(),
            told: None,
        })
    );
    assert!(!lab.home.join("proj/w.txt").exists(), "nothing was written");
}

// Spec (code-write, Orphan, close and quit): the user reviews, applies or
// discards what a turn left behind, through the chats. While a turn runs the
// batch is the model's, not an orphan.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn an_orphan_is_reviewed_applied_or_discarded_through_the_chats() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    let proj = lab.home.join("proj");
    let one = stager(&lab, pane(1));
    stage(&one, "a.txt", "x").await;
    let two = stager(&lab, pane(2));
    stage(&two, "b.txt", "y").await;

    chats.send(pane(1), 1, request(""));
    assert_eq!(chats.review_batch(pane(1)), None, "a running turn owns it");
    chats.cancel(pane(1));
    let Some(BatchEvent::Review(id, review)) = chats.review_batch(pane(1)) else {
        panic!("a cancelled turn leaves an orphan");
    };
    assert_eq!(review.counts(), "1 file, +1 -0");
    assert_eq!(
        chats.apply_batch(id, None),
        Some(BatchEvent::Done {
            shown: "applied 1 paths".into(),
            told: Some("The user applied the batch you left staged: applied 1 paths.".into()),
        })
    );
    assert_eq!(std::fs::read_to_string(proj.join("a.txt")).unwrap(), "x");

    let Some(BatchEvent::Review(id, _)) = chats.review_batch(pane(2)) else {
        panic!("an orphan");
    };
    let done = chats.discard_batch(id);
    let told = "The user discarded the batch you left staged (1 entry).";
    assert_eq!(
        done,
        Some(BatchEvent::Done {
            shown: "discarded 1 staged entry".into(),
            told: Some(told.into()),
        })
    );
    assert!(!proj.join("b.txt").exists());
    assert_eq!(chats.close_batch(pane(2)), None);
    assert_eq!(chats.review_batch(pane(3)), None);
}

// GUARD (W10b, the plain chat): a chat turn is not a worker. What it stages
// through its own session stays under the pane's key, so the writer flip of
// the workers does not move it and the orphan review finds it there.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_plain_chat_turn_stages_under_its_pane_key() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    let proj = lab.home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let mut req = with_tools(&lab);
    if let Tools::On { origin, .. } = &mut req.tools {
        *origin = Some(proj);
    }
    req.families = crate::core::ai::tools::registry::FamilySet::LEGACY
        .with(crate::core::ai::tools::registry::Family::Write);
    chats.send(pane(1), 1, req);
    let mut client = Client::open(&chats, pane(1)).await;
    client
        .call(1, "write_file", json!({"path": "a.txt", "content": "x"}))
        .await;
    let staged = client.reply().await.expect("a reply");
    assert!(staged.to_string().contains("staged a.txt"), "{staged}");
    chats.cancel(pane(1));
    let Some(BatchEvent::Review(id, _)) = chats.review_batch(pane(1)) else {
        panic!("a cancelled turn leaves an orphan");
    };
    assert_eq!(id.key, StageKey::Pane(pane(1)));
}

// The pane badge (chat-pane, "Staged batch indicator") is polled from the
// store: a batch is staged while a turn of its pane runs and an orphan once
// no turn does; closing the chat clears it.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_badges_follow_the_batches_and_the_turns_of_the_panes() {
    use crate::core::ai::chat::review::Badge;
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, idle());
    assert!(chats.batch_badges().unwrap().is_empty());
    let (bare, _rx) = (Chats::new(idle(), mpsc::channel(APP_CHANNEL).0), ());
    assert_eq!(bare.batch_badges(), None, "no tooling, nothing to poll");
    let one = stager(&lab, pane(1));
    stage(&one, "a.txt", "x").await;
    stage(&one, "b.txt", "y").await;
    let two = stager(&lab, pane(2));
    stage(&two, "c.txt", "z").await;

    chats.send(pane(1), 1, request(""));
    let badges = chats.batch_badges().unwrap();
    assert_eq!(badges[&pane(1)], Badge::Staged(2), "its turn runs");
    assert_eq!(badges[&pane(2)], Badge::Orphan(1), "no turn runs");
    chats.cancel(pane(1));
    assert_eq!(chats.batch_badges().unwrap()[&pane(1)], Badge::Orphan(2));
    chats.close_batch(pane(1));
    let badges = chats.batch_badges().unwrap();
    assert!(!badges.contains_key(&pane(1)), "{badges:?}");
    assert_eq!(badges.len(), 1);
}

// agent-orchestrator / Unusable orchestrator engine: the run does not start,
// so the turn ends at once with the engine guidance and no engine is
// contacted.
#[tokio::test]
async fn an_orchestrator_turn_whose_run_cannot_start_ends_with_the_reason() {
    use crate::core::ai::{
        chat::engine::{Availability, ChatError, OrchSend, StreamEvent},
        config::{Profile, Task},
        orchestra::run::Roster,
    };
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (chats, mut rx) = tooled(&lab, capturing(seen.clone()));
    let manager = RunManager::new(idle(), None, tokio::sync::mpsc::unbounded_channel().0);
    let mut chats = chats.with_orchestra(Arc::new(manager));
    let unusable = Availability::Undetected {
        engine: "codex".into(),
        status: "not installed".into(),
    };
    let orch = OrchSend {
        roster: Roster::new(vec![(Task::Orchestrate, unusable)]),
        profile: Profile::default(),
        deadline: Duration::from_secs(30),
        limits: crate::core::ai::orchestra::run::RunLimits::default(),
        ceiling: crate::core::ai::tools::registry::FamilySet::ALL,
        goal: String::new(),
        attach: None,
    };
    chats.send_orchestrated(pane(1), 1, with_tools(&lab), orch);
    let (at, turn, event) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the turn ends at once")
        .expect("an event");
    assert_eq!((at, turn), (pane(1), 1));
    match event {
        StreamEvent::Error(ChatError::Failed(reason)) => {
            assert!(reason.contains("codex"), "the guidance: {reason}");
        }
        other => panic!("the run's refusal: {other:?}"),
    }
    assert!(seen.lock().unwrap().is_empty(), "no engine is contacted");
}

// An orchestrator turn whose tool session cannot open could not orchestrate:
// its run ends with it and the turn ends with the reason, untouched by any
// engine.
#[tokio::test]
async fn an_orchestrator_turn_without_a_session_ends_its_run() {
    use crate::{
        core::ai::{
            chat::engine::{Availability, ChatError, OrchSend, StreamEvent},
            config::{Profile, Task},
            orchestra::run::Roster,
        },
        runtime::orchestra::OrchestraEvent,
    };
    let lab = lab();
    // A plain file where the socket folder should be: no hub can start.
    let blocked = lab.dir.path().join("blocked");
    std::fs::write(&blocked, "").unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, mut rx) = mpsc::channel(APP_CHANNEL);
    let (events, mut ended) = tokio::sync::mpsc::unbounded_channel();
    let manager = Arc::new(RunManager::new(idle(), None, events));
    let mut chats = Chats::new(capturing(seen.clone()), tx)
        .with_tools(lab.host.clone(), vec![blocked])
        .with_orchestra(manager);
    let ready = Availability::Ready {
        engine: "claude".into(),
        model: None,
    };
    let orch = OrchSend {
        roster: Roster::new(vec![(Task::Orchestrate, ready)]),
        profile: Profile::default(),
        deadline: Duration::from_secs(30),
        limits: crate::core::ai::orchestra::run::RunLimits::default(),
        ceiling: crate::core::ai::tools::registry::FamilySet::ALL,
        goal: String::new(),
        attach: None,
    };
    chats.send_orchestrated(pane(1), 1, with_tools(&lab), orch);
    let (at, turn, event) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the turn ends at once")
        .expect("an event");
    assert_eq!((at, turn), (pane(1), 1));
    assert_eq!(
        event,
        StreamEvent::Error(ChatError::Failed(NO_SESSION.into()))
    );
    let ended = std::iter::from_fn(|| ended.try_recv().ok())
        .any(|(at, event)| at == pane(1) && matches!(event, OrchestraEvent::Ended { .. }));
    assert!(ended, "the run ends with the turn");
    assert!(seen.lock().unwrap().is_empty(), "no engine is contacted");
}

// An orchestrator turn that ended in `Done` with `authorize` open reaches its
// run as an answered end: the answer gate re-asks instead of ending the run.
#[tokio::test]
async fn the_end_of_an_answered_orchestrator_turn_reaches_the_answer_gate() {
    use crate::{
        core::ai::{
            chat::engine::{Availability, OrchSend},
            config::{Profile, Task},
            orchestra::run::Roster,
        },
        runtime::orchestra::OrchestraEvent,
    };
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (chats, mut rx) = tooled(&lab, capturing(seen.clone()));
    let (events, mut ended) = tokio::sync::mpsc::unbounded_channel();
    let manager = Arc::new(RunManager::new(idle(), None, events));
    let mut chats = chats.with_orchestra(manager.clone());
    let orch = OrchSend {
        roster: Roster::new(vec![(
            Task::Orchestrate,
            Availability::Ready {
                engine: "claude".into(),
                model: None,
            },
        )]),
        profile: Profile::default(),
        deadline: Duration::from_secs(30),
        limits: crate::core::ai::orchestra::run::RunLimits::default(),
        ceiling: crate::core::ai::tools::registry::FamilySet::ALL,
        goal: String::new(),
        attach: None,
    };
    chats.send_orchestrated(pane(1), 1, with_tools(&lab), orch);
    assert!(manager.scope(pane(1)).is_some(), "the run started");
    let (at, turn, event) = timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("the turn ends")
        .expect("an event");
    assert_eq!((at, turn, event), (pane(1), 1, done()));
    // The turn ended in `Done` with `authorize` open: the answer gate re-asks
    // once (the pane's line, then the continuation) and the run stays open.
    let (at, event) = timeout(Duration::from_secs(5), ended.recv())
        .await
        .expect("the gate line")
        .expect("an event");
    assert_eq!(at, pane(1));
    assert!(
        matches!(
            event,
            OrchestraEvent::GateRefused {
                gate: crate::core::ai::orchestra::steps::Gate::Answer,
                ..
            }
        ),
        "{event:?}"
    );
    let (_, event) = timeout(Duration::from_secs(5), ended.recv())
        .await
        .expect("the re-ask")
        .expect("an event");
    assert!(matches!(event, OrchestraEvent::Continue(_)), "{event:?}");
    assert!(manager.scope(pane(1)).is_some(), "the run stays open");
}

// agent-orchestrator / No prompt at run start, Refused origin gives no root:
// an orchestrator turn starts its run at once with the chat origin as the
// run's read-scope root; a refused origin (here `$HOME`) gives no root and
// its reason is kept.
#[tokio::test]
async fn an_orchestrator_run_scopes_its_reads_to_the_chat_origin() {
    use crate::core::ai::{
        chat::engine::{Availability, OrchSend},
        config::{Profile, Task},
        orchestra::{
            run::Roster,
            scope::{Dropped, TOO_BROAD},
        },
    };
    let lab = lab();
    let app = lab.home.join("app");
    std::fs::create_dir_all(&app).unwrap();
    for (origin, roots, dropped) in [
        (app.clone(), vec![app.clone()], vec![]),
        (
            lab.home.clone(),
            vec![],
            vec![Dropped {
                root: lab.home.display().to_string(),
                reason: TOO_BROAD,
            }],
        ),
    ] {
        let (chats, _rx) = tooled(&lab, idle());
        let events = tokio::sync::mpsc::unbounded_channel().0;
        let manager = Arc::new(
            RunManager::new(idle(), None, events)
                .with_tools(lab.host.clone(), vec![lab.dir.path().join("wrun")])
                // The lab lives under `/tmp`, a scratch folder of the jail.
                .with_scratch(|_| false),
        );
        let mut chats = chats.with_orchestra(manager.clone());
        let orch = OrchSend {
            roster: Roster::new(vec![(
                Task::Orchestrate,
                Availability::Ready {
                    engine: "claude".into(),
                    model: None,
                },
            )]),
            profile: Profile::default(),
            deadline: Duration::from_secs(30),
            limits: crate::core::ai::orchestra::run::RunLimits::default(),
            ceiling: crate::core::ai::tools::registry::FamilySet::ALL,
            goal: String::new(),
            attach: None,
        };
        let mut req = with_tools(&lab);
        if let Tools::On { origin: o, .. } = &mut req.tools {
            *o = Some(origin.clone());
        }
        chats.send_orchestrated(pane(1), 1, req, orch);
        let got = manager.scope(pane(1)).expect("the run started at once");
        assert_eq!(got, (roots, dropped), "{origin:?}");
        manager.cancel(pane(1));
    }
}

// Chat guardrails S1b (C1): one source of truth for "this turn is cloud". A
// model the daemon lists as remote under a local name is masked in the request
// (`LiveServers::is_cloud`), so its tool results are masked too.
fn remote_under_a_local_name(name: &str) -> crate::core::ai::Detection {
    use crate::core::ai::{Detection, ModelFacts, marks::Tools as Marks};
    Detection {
        model_facts: vec![ModelFacts {
            engine: "ollama",
            name: name.into(),
            params: None,
            digest: None,
            tools: Marks::Unknown,
            window: None,
            cloud: true,
        }],
        ..Detection::default()
    }
}

async fn cloud_of(model: &str, remote: Option<&str>) -> bool {
    let lab = lab();
    let live = LiveServers::default();
    if let Some(name) = remote {
        live.set_ollama_remote(&remote_under_a_local_name(name));
    }
    let (chats, _rx) = tooled(&lab, idle());
    let mut chats = chats.with_live(live);
    let mut req = with_tools(&lab);
    req.engine = "ollama".into();
    req.model = Some(model.into());
    let (tx, _events) = mpsc::channel(TURN_CHANNEL);
    let Ok(Some((_, Some(dispatch), _, _))) = chats.open_session(pane(1), 1, &req, &tx, None)
    else {
        panic!("a server engine gets a dispatch");
    };
    dispatch.cloud()
}

#[tokio::test]
async fn a_remote_model_under_a_local_name_is_cloud_for_its_dispatch() {
    assert!(cloud_of("mine:7b", Some("mine:7b")).await);
}

#[tokio::test]
async fn a_cloud_named_model_and_a_local_one_keep_their_dispatch_locality() {
    assert!(cloud_of("gpt-oss:120b-cloud", None).await);
    assert!(!cloud_of("mine:7b", None).await);
}

// Chat guardrails S1b (W-A): "is this turn cloud" is asked once, when the turn
// starts, and its request and its dispatch both use that answer. A detection
// that lands after the start (the daemon lists the model as remote) changes the
// next turn, never half of this one.
#[tokio::test]
async fn a_detection_landing_mid_turn_does_not_split_the_request_from_the_dispatch() {
    let lab = lab();
    let live = LiveServers::default();
    let (seen_tx, seen_rx) = oneshot::channel();
    let seen_tx = Arc::new(Mutex::new(Some(seen_tx)));
    let late = live.clone();
    let runner: Runner = Arc::new(move |request, _tx| {
        let (late, seen_tx) = (late.clone(), seen_tx.clone());
        Box::pin(async move {
            late.set_ollama_remote(&remote_under_a_local_name("mine:7b"));
            let dispatch = ollama::current().expect("a server engine has a dispatch");
            if let Some(tx) = seen_tx.lock().unwrap().take() {
                let _ = tx.send((request.cloud, dispatch.cloud()));
            }
            std::future::pending::<()>().await;
        })
    });
    let (chats, _rx) = tooled(&lab, runner);
    let mut chats = chats.with_live(live);
    let mut req = with_tools(&lab);
    req.engine = "ollama".into();
    req.model = Some("mine:7b".into());
    chats.send(pane(1), 1, req);
    let (request, dispatch) = timeout(Duration::from_secs(5), seen_rx)
        .await
        .expect("the runner ran")
        .unwrap();
    assert_eq!(request, Some(false));
    assert!(!dispatch);
}

// The chain, not each half: the detection says remote, the session opens, and
// a tool result of that session comes back masked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_remote_model_under_a_local_name_gets_a_masked_tool_result_end_to_end() {
    let lab = lab();
    std::fs::write(lab.home.join("note.txt"), "password: hunter2xyz").unwrap();
    let live = LiveServers::default();
    live.set_ollama_remote(&remote_under_a_local_name("mine:7b"));
    let (chats, _rx) = tooled(&lab, idle());
    let mut chats = chats.with_live(live);
    let mut req = with_tools(&lab);
    req.engine = "ollama".into();
    req.model = Some("mine:7b".into());
    let (tx, _events) = mpsc::channel(TURN_CHANNEL);
    let Ok(Some((_, Some(dispatch), _, _))) = chats.open_session(pane(1), 1, &req, &tx, None)
    else {
        panic!("a server engine gets a dispatch");
    };
    let out = dispatch
        .call(crate::core::ai::tools::Call::ReadFile {
            path: "~/note.txt".into(),
            lines: None,
        })
        .await;
    assert!(!out.is_error, "{out:?}");
    assert!(!out.text.contains("hunter2xyz"), "{}", out.text);
}

// Chat guardrails S1b (W-B): the cloud verdict also drives the GitHub cloud
// consent, so a read of the user's files asks, once the chat read GitHub text,
// for an Ollama model the daemon lists as remote, as for a `*-cloud` name.
async fn read_asks_with(model: &str, remote: bool) -> bool {
    let lab = lab();
    let live = LiveServers::default();
    if remote {
        live.set_ollama_remote(&remote_under_a_local_name(model));
    }
    let (chats, _rx) = tooled(&lab, idle());
    let mut chats = chats.with_live(live);
    let mut req = with_tools(&lab);
    req.engine = "ollama".into();
    req.model = Some(model.into());
    req.github_read = true;
    let (tx, mut events) = mpsc::channel(TURN_CHANNEL);
    let Ok(Some((_, Some(dispatch), _, _))) = chats.open_session(pane(1), 1, &req, &tx, None)
    else {
        panic!("a server engine gets a dispatch");
    };
    let call = tokio::spawn(dispatch.call(crate::core::ai::tools::Call::ReadFile {
        path: "~/note.txt".into(),
        lines: None,
    }));
    let asked = loop {
        let event = timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("an event")
            .expect("open channel");
        if let StreamEvent::ToolCall { approval, .. } = event {
            break approval.is_some();
        }
    };
    call.abort();
    asked
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn the_github_cloud_consent_covers_a_remote_listed_model_and_not_a_local_one() {
    assert!(
        read_asks_with("mine:7b", true).await,
        "remote under a local name"
    );
    assert!(
        read_asks_with("gpt-oss:120b-cloud", false).await,
        "cloud name"
    );
    assert!(!read_asks_with("mine:7b", false).await, "local stays free");
}

// A closed pane leaves no conversation behind in the host: a late run of its
// own tells nothing to the next one.
#[tokio::test]
async fn closing_a_pane_forgets_its_conversation_in_the_host() {
    let lab = lab();
    let (mut chats, _rx) = tooled(&lab, scripted(vec![]));
    assert!(!chats.files_stale(pane(1), 0));
    chats.drop_guard(pane(1));
    assert!(chats.files_stale(pane(1), 0));
}
