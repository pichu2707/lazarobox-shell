//! A turn with tools on starts the user's MCP servers, tells the chat, and
//! gives the engine their tools; nothing starts with tools off. Real unix
//! sockets, real fake-server processes and the real clock, every wait bounded.

use std::{sync::Mutex, time::Duration};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::Notify,
    time::{sleep, timeout},
};

use super::{
    tests::{done, request},
    *,
};
use crate::{
    core::ai::{
        chat::engine::{Availability, OrchSend},
        chat::{
            approval::ApprovalAsk,
            engine::{Decision, Tools},
        },
        config::{LocalOnlySource, McpServer, Profile, Task},
        jail::{JailOff, JailSupport},
        orchestra::{
            Toolset,
            run::{Roster, RunLimits},
        },
    },
    runtime::{
        mcp::external::fake::{Lab as Fake, lab as fake_lab},
        orchestra::RunManager,
        tools::{Limits, ToolHost},
    },
};

fn pane(n: u32) -> PaneId {
    PaneId::for_test(n)
}

struct Lab {
    dir: tempfile::TempDir,
    host: Arc<ToolHost>,
    fake: Fake,
}

fn lab() -> Lab {
    let dir = tempfile::tempdir().unwrap();
    let host = ToolHost::new(None, None, None, Limits::default());
    Lab {
        dir,
        host,
        fake: fake_lab(),
    }
}

fn open_chats(
    lab: &Lab,
    runner: Runner,
    servers: Vec<McpServer>,
) -> (Chats, mpsc::Receiver<Tagged>) {
    open_chats_with(lab, runner, servers, Arc::new(|_| true))
}

fn open_chats_with(
    lab: &Lab,
    runner: Runner,
    servers: Vec<McpServer>,
    wires: Wires,
) -> (Chats, mpsc::Receiver<Tagged>) {
    let (tx, rx) = mpsc::channel(APP_CHANNEL);
    let dirs = vec![lab.dir.path().join("run")];
    let chats = Chats::new(runner, tx)
        .with_tools(lab.host.clone(), dirs)
        .with_servers(servers, lab.fake.home.clone(), wires);
    (chats, rx)
}

fn turn_on(engine: &str) -> ChatRequest {
    let mut req = request("");
    req.engine = engine.into();
    req.tools = Tools::On {
        origin: None,
        external: Default::default(),
        mcp: None,
    };
    req
}

/// A runner that records the tools it was given, ends the turn, and says it ran.
fn recording(seen: &Arc<Mutex<Vec<Tools>>>) -> Runner {
    let seen = seen.clone();
    Arc::new(move |request, tx| {
        seen.lock().unwrap().push(request.tools);
        Box::pin(async move {
            let _ = tx.send(done()).await;
        })
    })
}

/// The lines of the notices of the turn, up to its end.
async fn notices(rx: &mut mpsc::Receiver<Tagged>) -> Vec<String> {
    let mut lines = Vec::new();
    loop {
        let (_, _, event) = timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("an event within 10 s")
            .expect("the channel is open");
        match event {
            StreamEvent::Notice(line) => lines.push(line),
            StreamEvent::Done(_) | StreamEvent::Error(_) => return lines,
            _ => {}
        }
    }
}

fn external_names(tools: &Tools) -> Vec<String> {
    match tools {
        Tools::On { external, .. } => external.external().into_iter().map(|t| t.name).collect(),
        Tools::Off => Vec::new(),
    }
}

fn server_pid(lab: &Lab, name: &str) -> Option<libc::pid_t> {
    let path = format!("{}.pid", lab.fake.calls(name).display());
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

async fn gone(pid: libc::pid_t) -> bool {
    crate::runtime::proc::wait_gone(pid).await
}

/// Whether `pid` still runs after a few seconds: for a server that must not
/// be stopped (a pass has to wait to be sure, so the wait is short).
async fn outlives(pid: libc::pid_t) -> bool {
    for _ in 0..100 {
        if crate::runtime::proc::stopped(pid) {
            return false;
        }
        sleep(Duration::from_millis(50)).await;
    }
    true
}

#[tokio::test]
async fn a_turn_with_tools_starts_the_servers_says_so_and_hands_their_tools_to_the_engine() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    assert_eq!(notices(&mut rx).await, ["mcp: started fs"]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["fs__search"]);
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn one_server_that_cannot_start_is_a_notice_and_the_others_and_the_turn_go_on() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut broken = lab.fake.server("broken", "x", "never");
    broken.command = "/nonexistent/lazarobox-fake".to_owned();
    let servers = vec![broken, lab.fake.server("fine", "ping", "pong")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    let lines = notices(&mut rx).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(lines[0], "mcp: started fine");
    assert!(
        lines[1].starts_with("mcp: broken unavailable: "),
        "{lines:?}"
    );
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["fine__ping"]);
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn tools_off_or_no_servers_start_nothing() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    let mut off = request("");
    off.tools = Tools::Off;
    chats.send(pane(1), 1, off);
    assert!(notices(&mut rx).await.is_empty());
    assert_eq!(server_pid(&lab, "fs"), None);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), [] as [String; 0]);
    // Tools on but nothing configured: nothing to start either.
    let (mut none, mut rx) = open_chats(&lab, recording(&seen), Vec::new());
    none.send(pane(1), 1, turn_on("ollama"));
    assert!(notices(&mut rx).await.is_empty());
    assert_eq!(server_pid(&lab, "fs"), None);
}

#[tokio::test]
async fn a_second_turn_of_the_chat_reuses_the_servers_and_closing_the_chat_stops_them() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    assert_eq!(notices(&mut rx).await, ["mcp: started fs"]);
    let pid = server_pid(&lab, "fs").expect("started");
    chats.send(pane(1), 2, turn_on("ollama"));
    assert!(notices(&mut rx).await.is_empty(), "started once per chat");
    assert_eq!(server_pid(&lab, "fs"), Some(pid));
    assert_eq!(external_names(&seen.lock().unwrap()[1]), ["fs__search"]);
    chats.end_session(pane(1));
    assert!(gone(pid).await, "the server of a closed chat is stopped");
}

/// A turn with tools on while local only is on (or off).
fn turn_local(local_only: bool) -> ChatRequest {
    turn_by(local_only.then_some(LocalOnlySource::User))
}

/// A turn with tools on and local only required by `by`.
fn turn_by(by: Option<LocalOnlySource>) -> ChatRequest {
    let mut req = turn_on("ollama");
    req.local_only = by;
    req
}

fn refusal(name: &str) -> String {
    format!(
        "{name}: MCP server not started: local only is on \
         (set local = true on its entry if it never calls out)"
    )
}

// Spec (local-only-mode, MCP servers stay off unless declared local).
#[tokio::test]
async fn local_only_starts_the_local_server_and_names_the_other_once() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut fs = lab.fake.server("fs", "search", "found");
    fs.local = true;
    let servers = vec![fs, lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(true));
    assert_eq!(notices(&mut rx).await, ["mcp: started fs", &refusal("ga4")]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["fs__search"]);
    assert_eq!(server_pid(&lab, "ga4"), None, "the other was not spawned");
    chats.send(pane(1), 2, turn_local(true));
    assert!(notices(&mut rx).await.is_empty(), "once per set");
    chats.shutdown(Duration::from_secs(5)).await;
}

/// What a refused server says when a project requires local only.
pub(super) fn project_refusal(name: &str, source: &str) -> String {
    format!(
        "{name}: MCP server not started: local only in this project, \
         set local = true on its entry if it never calls out (local only by {source})"
    )
}

// Spec (project-engine-policy, Per-chat model calls follow the chat's rule).
#[tokio::test]
async fn a_project_rule_starts_only_the_local_server_and_names_the_source() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut fs = lab.fake.server("fs", "search", "found");
    fs.local = true;
    let servers = vec![fs, lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    let by = LocalOnlySource::Project {
        root: "/w/acme".into(),
    };
    chats.send(pane(1), 1, turn_by(Some(by)));
    assert_eq!(
        notices(&mut rx).await,
        [
            "mcp: started fs",
            &project_refusal("ga4", "ai.projects root /w/acme")
        ]
    );
    assert_eq!(external_names(&seen.lock().unwrap()[0]), ["fs__search"]);
    assert_eq!(server_pid(&lab, "ga4"), None, "the other was not spawned");
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn local_only_with_no_local_server_starts_none_and_says_so_once() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
    assert_eq!(external_names(&seen.lock().unwrap()[0]), [] as [String; 0]);
    assert_eq!(server_pid(&lab, "ga4"), None);
    chats.send(pane(1), 2, turn_local(true));
    assert!(notices(&mut rx).await.is_empty(), "once per set");
    // A turn without tools stops the servers but not what the chat was told:
    // the next turn with tools does not say it again.
    let mut off = request("");
    off.local_only = Some(crate::core::ai::config::LocalOnlySource::User);
    chats.send(pane(1), 3, off);
    notices(&mut rx).await;
    chats.send(pane(1), 4, turn_local(true));
    assert!(
        notices(&mut rx).await.is_empty(),
        "not after a tools-off turn"
    );
    // Closing the chat forgets it.
    chats.end_session(pane(1));
    chats.send(pane(1), 5, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
    // So does a turn while the mode is off.
    chats.send(pane(1), 6, turn_local(false));
    notices(&mut rx).await;
    chats.send(pane(1), 7, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
}

#[tokio::test]
async fn turning_local_only_on_restarts_the_local_server_and_announces_it() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut fs = lab.fake.server("fs", "search", "found");
    fs.local = true;
    let servers = vec![fs, lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(false));
    notices(&mut rx).await;
    let fs_pid = server_pid(&lab, "fs").expect("fs started");
    let ga4_pid = server_pid(&lab, "ga4").expect("ga4 started");
    chats.send(pane(1), 2, turn_local(true));
    assert_eq!(
        notices(&mut rx).await,
        ["mcp: started fs", &refusal("ga4")],
        "the set is started again for the mode"
    );
    assert!(gone(ga4_pid).await, "the cloud server stops");
    assert!(gone(fs_pid).await, "the old local process stops");
    assert_ne!(server_pid(&lab, "fs"), Some(fs_pid), "fs was restarted");
    assert_eq!(external_names(&seen.lock().unwrap()[1]), ["fs__search"]);
    chats.end_session(pane(1));
}

// Turning the mode off forgets what the chats were told, even when the next
// turn has no tools.
#[tokio::test]
async fn the_refusal_comes_again_after_the_mode_was_turned_off() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
    chats.local_only_off();
    chats.send(pane(1), 2, request(""));
    notices(&mut rx).await;
    chats.send(pane(1), 3, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
}

#[tokio::test]
async fn a_duplicate_server_name_is_refused_in_one_notice() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![
        lab.fake.server("ga4", "report", "rows"),
        lab.fake.server("ga4", "report", "rows"),
    ];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
}

#[tokio::test]
async fn a_notice_that_was_not_delivered_is_not_marked_as_told() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("ga4", "report", "rows")];
    let (chats, _rx) = open_chats(&lab, recording(&seen), servers);
    let mut req = turn_local(true);
    let start = chats.externals.start_for(Default::default(), &req).unwrap();
    let (tx, rx) = mpsc::channel(8);
    drop(rx);
    start.run(pane(1), &mut req.tools, &tx).await;
    let (tx, mut rx) = mpsc::channel(8);
    start.run(pane(1), &mut req.tools, &tx).await;
    drop(tx);
    let mut lines = Vec::new();
    while let Some(event) = rx.recv().await {
        if let StreamEvent::Notice(line) = event {
            lines.push(line);
        }
    }
    assert_eq!(lines, [refusal("ga4")], "the lost notice is sent again");
}

#[tokio::test]
async fn local_only_off_starts_both_whatever_local_says() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut fs = lab.fake.server("fs", "search", "found");
    fs.local = true;
    let servers = vec![fs, lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(false));
    let lines = notices(&mut rx).await;
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines.iter().all(|l| l.starts_with("mcp: started ")));
    let mut names = external_names(&seen.lock().unwrap()[0]);
    names.sort();
    assert_eq!(names, ["fs__search", "ga4__report"]);
    chats.shutdown(Duration::from_secs(5)).await;
}

#[tokio::test]
async fn turning_local_only_on_between_turns_stops_the_cloud_server() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("ga4", "report", "rows")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_local(false));
    notices(&mut rx).await;
    let pid = server_pid(&lab, "ga4").expect("started");
    chats.send(pane(1), 2, turn_local(true));
    assert_eq!(notices(&mut rx).await, [refusal("ga4")]);
    assert!(gone(pid).await, "the mode stops what it refuses");
}

#[tokio::test]
async fn a_turn_without_tools_after_one_with_them_stops_the_servers() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    notices(&mut rx).await;
    let pid = server_pid(&lab, "fs").expect("started");
    chats.send(pane(1), 2, request(""));
    notices(&mut rx).await;
    assert!(gone(pid).await, "no open chat uses it any more");
}

#[tokio::test]
async fn a_background_run_leaves_the_servers_of_the_pane_running() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    notices(&mut rx).await;
    let pid = server_pid(&lab, "fs").expect("started");
    chats.send_background(pane(1), 2, request(""));
    notices(&mut rx).await;
    assert!(
        outlives(pid).await,
        "a compaction run is not a tool-less turn"
    );
}

#[tokio::test]
async fn quitting_stops_every_server() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![
        lab.fake.server("fs", "search", "found"),
        lab.fake.server("docs", "look", "seen"),
    ];
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    notices(&mut rx).await;
    let pids = [
        server_pid(&lab, "fs").unwrap(),
        server_pid(&lab, "docs").unwrap(),
    ];
    chats.shutdown(Duration::from_secs(3)).await;
    for pid in pids {
        assert!(gone(pid).await, "{pid} still runs after the quit");
    }
}

// The CLI engines reach a user tool only through the session's socket: the
// shim lists it, a call asks `y`, and only then the server is contacted.
#[tokio::test]
async fn a_cli_engine_lists_the_user_tool_and_a_call_waits_for_y() {
    user_tool_listed_and_asked(false).await;
}

// Spec (agent-tools, Toolsets by session role; user decision 2026-10-29):
// an orchestrator turn offers the user's server tools beside its own, and a
// call asks `y` exactly as in a chat turn.
#[tokio::test]
async fn an_orchestrator_turn_lists_the_user_tool_and_a_call_waits_for_y() {
    user_tool_listed_and_asked(true).await;
}

/// A turn on `claude` with the fake `fs` server: its `search` tool is listed
/// (with `spawn_agent` in an orchestrator turn, never otherwise), a call asks
/// `y`, and the server is contacted only after it.
async fn user_tool_listed_and_asked(orchestrated: bool) {
    let lab = lab();
    let started = Arc::new(Notify::new());
    let runner: Runner = {
        let started = started.clone();
        Arc::new(move |_request, _tx| {
            let started = started.clone();
            Box::pin(async move {
                started.notify_one();
                std::future::pending::<()>().await;
            })
        })
    };
    let servers = vec![lab.fake.server("fs", "search", "found it")];
    let (mut chats, mut rx) = open_chats(&lab, runner.clone(), servers);
    if orchestrated {
        let (events, _) = mpsc::unbounded_channel();
        let manager = Arc::new(RunManager::new(runner, None, events));
        chats = chats.with_orchestra(manager);
        let mut request = turn_on("claude");
        request.families = Toolset::Orchestrator.families();
        let ready = Availability::Ready {
            engine: "claude".into(),
            model: Some("opus".into()),
        };
        let orch = OrchSend {
            roster: Roster::new(vec![(Task::Orchestrate, ready)]),
            profile: Profile::default(),
            deadline: Duration::from_secs(60),
            limits: RunLimits::default(),
            ceiling: crate::core::ai::tools::registry::FamilySet::ALL,
            goal: String::new(),
            attach: None,
        };
        chats.send_orchestrated(pane(1), 4, request, orch);
    } else {
        chats.send(pane(1), 4, turn_on("claude"));
    }
    timeout(Duration::from_secs(10), started.notified())
        .await
        .expect("the engine starts after the servers");
    let session = chats.session(pane(1)).expect("a session");
    let (reader, mut writer) = UnixStream::connect(&session.socket)
        .await
        .unwrap()
        .into_split();
    let mut reader = BufReader::new(reader);
    let mut send = async |value: Value| {
        writer
            .write_all(format!("{value}\n").as_bytes())
            .await
            .unwrap();
    };
    send(json!({"lazarobox": 1, "token": session.token.reveal()})).await;
    send(json!({"jsonrpc": "2.0", "id": 0, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18"}}))
    .await;
    send(json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).await;
    send(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call",
        "params": {"name": "fs__search", "arguments": {"q": "cats"}}}))
    .await;
    let mut listed = false;
    let mut orchestration = None;
    let mut line = String::new();
    // The call is announced with its ask, and nothing reached the server.
    let (_, turn, id, ask) = loop {
        if let (pane_id, turn, StreamEvent::ToolCall { id, approval, .. }) =
            timeout(Duration::from_secs(10), rx.recv())
                .await
                .unwrap()
                .unwrap()
        {
            assert_eq!(pane_id, pane(1));
            break (pane_id, turn, id, approval.map(|ask| *ask));
        }
    };
    let Some(ApprovalAsk::External { server, tool, .. }) = ask else {
        panic!("expected a user tool ask, got {ask:?}");
    };
    assert_eq!((server.as_str(), tool.as_str()), ("fs", "search"));
    assert_eq!(
        lab.fake.received("fs"),
        "",
        "the server saw nothing before y"
    );
    assert!(chats.decide(pane(1), turn, id, Decision::Sent));
    while let Ok(Ok(n)) = timeout(Duration::from_secs(10), reader.read_line(&mut line)).await {
        if n == 0 {
            break;
        }
        let reply: Value = serde_json::from_str(line.trim()).unwrap();
        line.clear();
        if reply["id"] == 1 {
            let names = reply["result"]["tools"].as_array().unwrap();
            listed = names.iter().any(|t| t["name"] == "fs__search");
            orchestration = Some(names.iter().any(|t| t["name"] == "spawn_agent"));
        }
        if reply["id"] == 5 {
            let text = reply["result"]["content"][0]["text"].as_str().unwrap();
            assert!(text.contains("<untrusted-tool-output"), "{text}");
            assert!(text.contains("found it"), "{text}");
            break;
        }
    }
    assert!(listed, "tools/list did not offer fs__search");
    assert_eq!(orchestration, Some(orchestrated), "spawn_agent offered");
    assert!(lab.fake.received("fs").contains("\"q\":\"cats\""));
    chats.shutdown(Duration::from_secs(5)).await;
}

/// `server`, but it takes `secs` seconds to start (before its first answer).
fn slow_start(server: McpServer, secs: u32) -> McpServer {
    let mut args = vec![
        "-c".to_owned(),
        format!("sleep {secs}; exec \"$@\""),
        "sh".to_owned(),
        server.command.clone(),
    ];
    args.extend(server.args.clone());
    McpServer {
        command: "/bin/sh".to_owned(),
        args,
        ..server
    }
}

// W1: the chat closes while its servers are still starting. The set that
// comes up afterwards belongs to nobody and is stopped at once.
#[tokio::test]
async fn closing_the_chat_during_a_start_leaves_no_server_behind() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![slow_start(lab.fake.server("fs", "search", "found"), 1)];
    let (mut chats, _rx) = open_chats(&lab, recording(&seen), servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    sleep(Duration::from_millis(300)).await;
    assert_eq!(server_pid(&lab, "fs"), None, "still starting");
    chats.end_session(pane(1));
    let mut pid = None;
    for _ in 0..100 {
        pid = server_pid(&lab, "fs");
        if pid.is_some() {
            break;
        }
        sleep(Duration::from_millis(50)).await;
    }
    let pid = pid.expect("the start finished");
    assert!(gone(pid).await, "the server of a closed chat outlived it");
    chats.shutdown(Duration::from_secs(3)).await;
}

// W2: a later turn whose active list is empty stops the old servers.
#[tokio::test]
async fn a_turn_whose_list_became_empty_stops_the_old_servers() {
    let lab = lab();
    let repo = lab.dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let mut server = lab.fake.server("fs", "search", "found");
    server.project = Some(repo.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), vec![server]);
    let mut inside = turn_on("ollama");
    if let Tools::On { origin, .. } = &mut inside.tools {
        *origin = Some(repo);
    }
    chats.send(pane(1), 1, inside);
    assert_eq!(notices(&mut rx).await, ["mcp: started fs"]);
    let pid = server_pid(&lab, "fs").expect("started");
    // Origin unknown: no git root, so the project server is not active.
    chats.send(pane(1), 2, turn_on("ollama"));
    notices(&mut rx).await;
    assert!(gone(pid).await, "a stale set kept running");
    assert_eq!(external_names(&seen.lock().unwrap()[1]), [] as [String; 0]);
}

// W3: a CLI that will run bare drops the tools, so nothing is started for it.
#[tokio::test]
async fn an_engine_that_will_not_be_wired_starts_no_server() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.server("fs", "search", "found")];
    let only_ollama: Wires = Arc::new(|request| request.engine == "ollama");
    let (mut chats, mut rx) = open_chats_with(&lab, recording(&seen), servers, only_ollama);
    chats.send(pane(1), 1, turn_on("claude"));
    assert!(notices(&mut rx).await.is_empty());
    assert_eq!(server_pid(&lab, "fs"), None);
    chats.send(pane(2), 1, turn_on("ollama"));
    assert_eq!(notices(&mut rx).await, ["mcp: started fs"]);
    chats.shutdown(Duration::from_secs(3)).await;
}

fn jail(on: bool) -> JailSupport {
    if on {
        JailSupport::Available {
            backend: crate::core::ai::jail::Backend::Landlock,
            abi: 6,
        }
    } else {
        JailSupport::Unavailable(JailOff::NotProbed)
    }
}

// The real check: Ollama runs in-process; a CLI only when its launch is jailed
// and there is a shim to wire.
#[test]
fn tools_are_wired_for_ollama_and_for_a_jailed_cli_only() {
    let mut env = CliEnv::from_env(jail(true));
    env.shim = Some("/usr/bin/lazarobox-shell".into());
    assert!(wires_tools(&env, &turn_on("ollama")));
    // claude is exempt on macOS: bare there, so never wired.
    assert_eq!(
        wires_tools(&env, &turn_on("claude")),
        crate::core::ai::jail::Os::CURRENT != crate::core::ai::jail::Os::Macos
    );
    assert!(wires_tools(&env, &turn_on("codex")));
    assert!(wires_tools(&env, &turn_on("gemini")));
    let mut no_shim = env.clone();
    no_shim.shim = None;
    assert!(!wires_tools(&no_shim, &turn_on("claude")));
    let mut bare = env.clone();
    bare.jail = jail(false);
    assert!(!wires_tools(&bare, &turn_on("claude")));
    assert!(wires_tools(&bare, &turn_on("ollama")));
}

/// What the turn reported its external tools weigh, with the servers that
/// offer them, up to its end.
async fn weights(rx: &mut mpsc::Receiver<Tagged>) -> Vec<(usize, Vec<String>)> {
    let mut seen = Vec::new();
    loop {
        let (_, _, event) = timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("an event within 10 s")
            .expect("the channel is open");
        match event {
            StreamEvent::ExternalTools(tokens, servers) => seen.push((tokens, servers)),
            StreamEvent::Done(_) | StreamEvent::Error(_) => return seen,
            _ => {}
        }
    }
}

// #556: a turn tells the app what the external tools it hands the engine
// weigh, and a later turn whose list became empty tells it they weigh nothing.
#[tokio::test]
async fn a_turn_tells_the_app_what_its_external_tools_weigh() {
    use crate::core::ai::chat::adapters::external_tools_tokens;
    let lab = lab();
    let repo = lab.dir.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let mut server = lab.fake.server("fs", "search", "found");
    server.project = Some(repo.clone());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (mut chats, mut rx) = open_chats(&lab, recording(&seen), vec![server]);
    let mut inside = turn_on("ollama");
    if let Tools::On { origin, .. } = &mut inside.tools {
        *origin = Some(repo);
    }
    chats.send(pane(1), 1, inside);
    let first = weights(&mut rx).await;
    // Cloned out: a guard bound here would hold the lock past the next turn.
    let first_tools = seen.lock().unwrap()[0].clone();
    let Tools::On { external, .. } = &first_tools else {
        panic!("tools off");
    };
    let expected = external_tools_tokens(&external.external());
    assert!(expected > 0);
    assert_eq!(first, [(expected, vec!["fs".to_owned()])]);
    chats.send(pane(1), 2, turn_on("ollama"));
    assert_eq!(weights(&mut rx).await, [(0, Vec::new())]);
    chats.shutdown(Duration::from_secs(3)).await;
}

/// Chats over `servers` that read `secrets.toml` in a config folder of the
/// lab (never the user's own), and the path of that file.
fn open_chats_with_secrets(
    lab: &Lab,
    seen: &Arc<Mutex<Vec<Tools>>>,
    servers: Vec<McpServer>,
) -> (Chats, mpsc::Receiver<Tagged>, std::path::PathBuf) {
    let dir = lab.dir.path().join("config/lazarobox");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("secrets.toml");
    let (chats, rx) = open_chats(lab, recording(seen), servers);
    (chats.with_secrets(Some(path.clone())), rx, path)
}

fn write_secrets(path: &std::path::Path, text: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

// Spec mcp-secrets, Location and ownership: missing file.
#[tokio::test]
async fn with_no_secrets_file_the_servers_start_and_nothing_mentions_it() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.recorder("fs", &["PATH"])];
    let (mut chats, mut rx, path) = open_chats_with_secrets(&lab, &seen, servers);
    chats.send(pane(1), 1, turn_on("ollama"));
    assert_eq!(notices(&mut rx).await, ["mcp: started fs"]);
    assert!(!path.exists(), "nothing creates it");
    chats.shutdown(Duration::from_secs(5)).await;
    assert!(!path.exists(), "nothing creates it");
}

// Spec mcp-secrets, Read on each start (an edit applies on the next start),
// Problems without values (a problem does not stop the start, shown once)
// and Location and ownership (never written).
#[tokio::test]
async fn the_file_is_read_at_each_start_its_problems_shown_once_and_it_is_never_written() {
    use std::os::unix::fs::MetadataExt;
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.recorder("clarity", &["CLARITY_API_TOKEN"])];
    let (mut chats, mut rx, path) = open_chats_with_secrets(&lab, &seen, servers);
    write_secrets(
        &path,
        "[clarity]\nCLARITY_API_TOKEN = \"sk-first\"\nBAD = 5\n",
        0o600,
    );
    chats.send(pane(1), 1, turn_on("ollama"));
    let lines = notices(&mut rx).await;
    assert_eq!(
        lines,
        [
            "mcp: secrets.toml: clarity.BAD: expected a string",
            "mcp: started clarity"
        ]
    );
    let env = lab.fake.env_of("clarity");
    assert!(
        env.iter().any(|l| l == "CLARITY_API_TOKEN=sk-first"),
        "{env:?}"
    );
    // The running set is reused: no second read, no second notice.
    chats.send(pane(1), 2, turn_on("ollama"));
    assert!(notices(&mut rx).await.is_empty());
    // A turn without tools stops it; the next start reads the edit.
    chats.send(pane(1), 3, request(""));
    notices(&mut rx).await;
    let text = "[clarity]\nCLARITY_API_TOKEN = \"sk-second\"\n";
    write_secrets(&path, text, 0o600);
    let before = std::fs::metadata(&path).unwrap();
    chats.send(pane(1), 4, turn_on("ollama"));
    let lines = notices(&mut rx).await;
    assert_eq!(lines, ["mcp: started clarity"]);
    let env = lab.fake.env_of("clarity");
    assert!(
        env.iter().any(|l| l == "CLARITY_API_TOKEN=sk-second"),
        "{env:?}"
    );
    chats.shutdown(Duration::from_secs(5)).await;
    let after = std::fs::metadata(&path).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    assert_eq!(
        (after.mode(), after.ino(), after.mtime()),
        (before.mode(), before.ino(), before.mtime())
    );
}

// Spec mcp-secrets, Mode 0600: readable by others is not used.
#[tokio::test]
async fn a_file_others_may_read_is_not_used_and_says_how_to_fix_it() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.recorder("clarity", &["CLARITY_API_TOKEN"])];
    let (mut chats, mut rx, path) = open_chats_with_secrets(&lab, &seen, servers);
    write_secrets(&path, "[clarity]\nCLARITY_API_TOKEN = \"tok\"\n", 0o644);
    chats.send(pane(1), 1, turn_on("ollama"));
    let lines = notices(&mut rx).await;
    let mode = format!(
        "mcp: secrets.toml: mode must be 0600 (chmod 600 {})",
        path.display()
    );
    assert_eq!(lines, [mode.as_str(), "mcp: started clarity"]);
    let env = lab.fake.env_of("clarity");
    assert!(
        !env.iter().any(|l| l.starts_with("CLARITY_API_TOKEN=")),
        "{env:?}"
    );
    chats.shutdown(Duration::from_secs(5)).await;
}

// Spec mcp-secrets, Problems without values: syntax error hides the line;
// spec mcp-servers, Secrets and privacy: file values appear nowhere else.
#[tokio::test]
async fn a_syntax_error_is_shown_by_line_and_its_value_appears_in_no_notice() {
    let lab = lab();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let servers = vec![lab.fake.recorder("clarity", &["CLARITY_API_TOKEN"])];
    let (mut chats, mut rx, path) = open_chats_with_secrets(&lab, &seen, servers);
    write_secrets(
        &path,
        "# values\n[clarity]\nCLARITY_API_TOKEN = \"sk-123\n",
        0o600,
    );
    chats.send(pane(1), 1, turn_on("ollama"));
    let lines = notices(&mut rx).await;
    assert_eq!(
        lines,
        [
            "mcp: secrets.toml: not valid TOML (line 3)",
            "mcp: started clarity"
        ]
    );
    assert!(lines.iter().all(|l| !l.contains("sk-123")));
    let env = lab.fake.env_of("clarity");
    assert!(!env.iter().any(|l| l.contains("sk-123")), "{env:?}");
    chats.shutdown(Duration::from_secs(5)).await;
}

mod connectors;
