//! The CPU-run hint of an Ollama turn: a fake loopback Ollama that answers
//! `/api/chat` and `/api/ps` by path and records the paths it was asked.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

use super::{ollama_tests::finish, tests::request, *};
use crate::core::ai::{ServerPorts, chat::engine::Finish, cpu_run::notice, speed::Machine};

const GB: u64 = 1_000_000_000;
const PS: &str = include_str!("../../../tests/fixtures/ollama/api-ps.json");
const CHAT: &str = "{\"message\":{\"role\":\"assistant\",\"content\":\"hi\"},\"done\":false}\n{\"message\":{\"role\":\"assistant\",\"content\":\"\"},\"done\":true,\"done_reason\":\"stop\"}\n";

/// A fake Ollama: `ps` is the status and body of `/api/ps`.
async fn ollama(ps: (u16, &'static str)) -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let paths: Arc<Mutex<Vec<String>>> = Arc::default();
    let seen = paths.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let seen = seen.clone();
            tokio::spawn(async move {
                let mut raw = Vec::new();
                let mut buf = [0u8; 8192];
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => raw.extend_from_slice(&buf[..n]),
                    }
                }
                let head = String::from_utf8_lossy(&raw).into_owned();
                let target = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_owned();
                seen.lock().unwrap().push(target.clone());
                let (status, body) = if target == "/api/ps" {
                    if ps.1 == "slow" {
                        tokio::time::sleep(Duration::from_millis(600)).await;
                        (200, PS)
                    } else {
                        ps
                    }
                } else {
                    (200, CHAT)
                };
                let reply = format!(
                    "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    (port, paths)
}

fn chats(port: u16, vram: Option<u64>) -> (Chats, mpsc::Receiver<Tagged>) {
    let live = LiveServers::new(ServerPorts::every(port), None);
    live.set_machine(Machine {
        ram: Some(32 * GB),
        vram: vram.map(|v| v * GB),
        gpu_note: None,
    });
    let (tx, rx) = mpsc::channel(64);
    let chats = Chats::new(adapter_runner_at(Some(port)), tx).with_live(live);
    (chats, rx)
}

fn turn(model: &str) -> ChatRequest {
    let mut req = request("be brief");
    req.model = Some(model.into());
    req
}

fn pane(n: u32) -> PaneId {
    PaneId::for_test(n)
}

fn gets(paths: &Arc<Mutex<Vec<String>>>) -> usize {
    let paths = paths.lock().unwrap();
    paths.iter().filter(|p| *p == "/api/ps").count()
}

/// Lets a spawned check finish: it answers within its own 2 s limit.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

fn notices(events: &[StreamEvent]) -> Vec<&str> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Notice(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_fast_model_loaded_on_the_cpu_gets_one_notice_per_session() {
    let (port, paths) = ollama((200, PS)).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    chats.send(pane(1), 1, turn("qwen3:14b"));
    let events = finish(&mut rx).await;
    settle().await;
    let mut all = events;
    while let Ok(tagged) = rx.try_recv() {
        all.push(tagged.2);
    }
    assert_eq!(notices(&all), [notice("qwen3:14b", 0)]);
    chats.send(pane(1), 2, turn("qwen3:14b"));
    finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 1, "checked once for the model");
}

#[tokio::test]
async fn a_cloud_model_is_never_checked() {
    let (port, paths) = ollama((200, PS)).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    chats.send(pane(1), 1, turn("qwen3:14b-cloud"));
    finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 0);
}

#[tokio::test]
async fn without_a_gpu_nothing_is_checked() {
    let (port, paths) = ollama((200, PS)).await;
    let (mut chats, mut rx) = chats(port, None);
    chats.send(pane(1), 1, turn("qwen3:14b"));
    finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 0);
}

#[tokio::test]
async fn an_unreadable_ps_leaves_the_turn_and_the_chat_untouched() {
    let (port, paths) = ollama((500, "boom")).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    chats.send(pane(1), 1, turn("qwen3:14b"));
    let events = finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 1);
    assert!(notices(&events).is_empty());
    assert!(rx.try_recv().is_err());
    assert!(matches!(events.last(), Some(StreamEvent::Done(_))));
}

#[tokio::test]
async fn an_unreadable_ps_is_tried_again_on_the_next_turn() {
    let (port, paths) = ollama((500, "boom")).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    chats.send(pane(1), 1, turn("qwen3:14b"));
    finish(&mut rx).await;
    settle().await;
    chats.send(pane(1), 2, turn("qwen3:14b"));
    finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 2, "a failed read does not count as checked");
}

#[tokio::test]
async fn a_parsed_ps_that_does_not_list_the_model_is_never_asked_again() {
    let (port, paths) = ollama((200, "{\"models\":[]}")).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    for n in 1..=2 {
        chats.send(pane(1), n, turn("qwen3:14b"));
        finish(&mut rx).await;
        settle().await;
    }
    assert_eq!(gets(&paths), 1);
}

#[tokio::test]
async fn a_turn_that_never_answered_does_not_use_up_the_check() {
    let (port, paths) = ollama((200, PS)).await;
    let live = LiveServers::new(ServerPorts::every(port), None);
    live.set_machine(Machine {
        ram: Some(32 * GB),
        vram: Some(16 * GB),
        gpu_note: None,
    });
    let silent: Runner = Arc::new(|_, tx| {
        Box::pin(async move {
            let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
        })
    });
    let (tx, mut rx) = mpsc::channel(64);
    let mut chats = Chats::new(silent, tx).with_live(live.clone());
    chats.send(pane(1), 1, turn("qwen3:14b"));
    finish(&mut rx).await;
    settle().await;
    assert_eq!(gets(&paths), 0, "no reply byte, no check");
    assert!(live.cpu_check(&turn("qwen3:14b")).is_some());
}

#[tokio::test]
async fn a_model_on_the_gpu_gets_no_notice() {
    let (port, _) = ollama((200, PS)).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    chats.send(pane(1), 1, turn("llama3.2:3b"));
    let events = finish(&mut rx).await;
    settle().await;
    assert!(notices(&events).is_empty());
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn a_slow_ps_does_not_hold_the_end_of_the_turn_and_frees_the_check() {
    let (port, _) = ollama((200, "slow")).await;
    let (mut chats, mut rx) = chats(port, Some(16));
    let started = std::time::Instant::now();
    chats.send(pane(1), 1, turn("qwen3:14b"));
    let events = finish(&mut rx).await;
    assert!(started.elapsed() < Duration::from_millis(500));
    settle().await;
    assert!(notices(&events).is_empty());
    assert!(rx.try_recv().is_err(), "a late result is dropped");
    assert!(chats.live.cpu_check(&turn("qwen3:14b")).is_some());
}

#[tokio::test]
async fn the_hint_before_done_keeps_the_answer_and_its_written_call() {
    let (port, _) = ollama((200, PS)).await;
    let (chats, mut rx) = chats(port, Some(16));
    let call = r#"{"name": "spawn_agent", "arguments": {"kind": "code"}}"#;
    let runner: Runner = Arc::new(move |_, tx| {
        Box::pin(async move {
            let _ = tx.send(StreamEvent::Delta("I will ".into())).await;
            let _ = tx.send(StreamEvent::Delta(call.into())).await;
            // Let the check answer before the turn ends.
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
        })
    });
    let request = turn("qwen3:14b");
    let cpu = chats.live.cpu_check(&request);
    assert!(cpu.is_some());
    let end = run_turn(
        runner,
        chats.tx.clone(),
        Turn {
            pane: pane(1),
            turn: 1,
            waits: chats.waits.clone(),
            external: None,
            notes: None,
            guard: SessionGuard::default(),
            cpu,
        },
        request,
        mpsc::channel(8),
        None,
        None,
    )
    .await;
    let mut all = Vec::new();
    while let Ok(tagged) = rx.try_recv() {
        all.push(tagged.2);
    }
    assert_eq!(notices(&all).len(), 1, "{all:?}");
    assert!(matches!(all.last(), Some(StreamEvent::Done(_))));
    assert_eq!(end.written, Some("spawn_agent"));
    assert!(end.answered);
}
