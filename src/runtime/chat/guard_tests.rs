//! Chat guardrails (#911, S2): the session guard of a pane, restore on the
//! way to the app (I1) and the reset of a conversation.

use super::tests::{done, request, scripted};
use super::*;
use crate::core::ai::guard::{Vault, open};
use crate::core::ai::memory::local::pii::PiiKind;
use std::sync::Mutex;
use tokio::time::timeout;

fn pane(n: u32) -> PaneId {
    PaneId::for_test(n)
}

fn chats(runner: Runner) -> (Chats, mpsc::Receiver<Tagged>) {
    let (tx, rx) = mpsc::channel(APP_CHANNEL);
    (Chats::new(runner, tx), rx)
}

/// Every event of the turn up to its final one, as the app gets them.
async fn turn(rx: &mut mpsc::Receiver<Tagged>) -> Vec<StreamEvent> {
    let mut out = Vec::new();
    loop {
        let (_, _, event) = timeout(Duration::from_secs(5), rx.recv())
            .await
            .expect("an event within 5 s")
            .expect("open");
        if event == StreamEvent::Reading {
            continue;
        }
        let last = matches!(event, StreamEvent::Done(_) | StreamEvent::Error(_));
        out.push(event);
        if last {
            return out;
        }
    }
}

/// A turn on a cloud engine: the only kind whose requests were masked.
fn cloud_request() -> ChatRequest {
    ChatRequest {
        engine: "claude".into(),
        model: None,
        ..request("")
    }
}

fn fill(chats: &mut Chats, pane: PaneId) {
    let guard = chats.guard_of(pane);
    let mut vault = guard.lock().unwrap();
    vault.placeholder(PiiKind::Email, "ana@example.com");
    vault.placeholder(PiiKind::Phone, "+34 600 123 456");
}

fn events() -> Vec<StreamEvent> {
    vec![
        StreamEvent::ThinkingDelta("call [PHONE".into()),
        StreamEvent::ThinkingDelta("_1] first".into()),
        StreamEvent::Delta("write to [EMAIL_".into()),
        StreamEvent::Delta("1] now".into()),
        StreamEvent::NoteTaken("note [EMAIL_1]".into()),
        StreamEvent::Notice("notice [PHONE_1]".into()),
        done(),
    ]
}

fn restored() -> Vec<StreamEvent> {
    vec![
        StreamEvent::ThinkingDelta("call ".into()),
        StreamEvent::ThinkingDelta("+34 600 123 456 first".into()),
        StreamEvent::Delta("write to ".into()),
        StreamEvent::Delta("ana@example.com now".into()),
        StreamEvent::NoteTaken("note ana@example.com".into()),
        StreamEvent::Notice("notice +34 600 123 456".into()),
        done(),
    ]
}

// I1: a placeholder split across deltas reaches the app as the real value.
#[tokio::test(start_paused = true)]
async fn a_turn_reaches_the_app_with_the_placeholders_restored() {
    let (mut chats, mut rx) = chats(scripted(events()));
    fill(&mut chats, pane(1));
    chats.send(pane(1), 1, cloud_request());
    assert_eq!(turn(&mut rx).await, restored());
}

// The summary is a plain `ChatSend` and the compaction a background run: both
// go through `run_turn`, so both come back restored.
#[tokio::test(start_paused = true)]
async fn a_background_run_is_restored_too() {
    let (mut chats, mut rx) = chats(scripted(events()));
    fill(&mut chats, pane(1));
    chats.send_background(pane(1), 1, cloud_request());
    assert_eq!(turn(&mut rx).await, restored());
}

// W2: the pane switched from a cloud engine to a local one; its vault still
// holds entries, but this turn was never masked, so its text is untouched.
#[tokio::test(start_paused = true)]
async fn a_local_turn_in_a_pane_with_a_full_vault_is_not_restored() {
    let (mut chats, mut rx) = chats(scripted(events()));
    fill(&mut chats, pane(1));
    chats.send(pane(1), 1, request(""));
    assert_eq!(turn(&mut rx).await, events());
    chats.send_background(pane(1), 2, request(""));
    assert_eq!(turn(&mut rx).await, events());
}

#[tokio::test(start_paused = true)]
async fn another_pane_never_sees_the_values_of_this_one() {
    let (mut chats, mut rx) = chats(scripted(events()));
    fill(&mut chats, pane(1));
    chats.send(pane(2), 1, cloud_request());
    let text: String = turn(&mut rx)
        .await
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Delta(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "write to [EMAIL_1] now");
}

#[tokio::test(start_paused = true)]
async fn an_empty_vault_changes_nothing() {
    let (mut chats, mut rx) = chats(scripted(events()));
    chats.send(pane(1), 1, request(""));
    assert_eq!(turn(&mut rx).await, events());
}

// The turn's runner finds the pane's guard in its task-local.
#[tokio::test(start_paused = true)]
async fn the_runner_of_a_turn_finds_the_guard_of_its_pane() {
    let seen: Arc<Mutex<Option<bool>>> = Arc::default();
    let probe = seen.clone();
    let runner: Runner = Arc::new(move |_request, tx| {
        let probe = probe.clone();
        Box::pin(async move {
            let same = GUARD.try_with(|g| g.lock().unwrap().len() == 2).ok();
            *probe.lock().unwrap() = same;
            let _ = tx.send(done()).await;
        })
    });
    let (mut chats, mut rx) = chats(runner);
    fill(&mut chats, pane(1));
    chats.send(pane(1), 1, request(""));
    turn(&mut rx).await;
    assert_eq!(*seen.lock().unwrap(), Some(true));
}

// A cloud turn with no guard still masks (the vault is a throwaway), and the
// debug build says so.
#[tokio::test]
async fn a_turn_without_a_guard_gets_a_throwaway_vault_and_a_local_one_is_silent() {
    let local = turn_guard(false);
    assert!(local.lock().unwrap().is_empty());
    let scoped = Arc::<Mutex<Vault>>::default();
    let found = GUARD
        .scope(scoped.clone(), async { turn_guard(true) })
        .await;
    assert!(Arc::ptr_eq(&found, &scoped));
}

#[test]
#[should_panic(expected = "without a session guard")]
fn a_cloud_turn_without_a_guard_trips_the_debug_assert() {
    turn_guard(true);
}

// A queued note is masked with the guard of the running turn: one outside any
// turn would get a vault nobody can restore from, so debug builds say so.
#[test]
#[should_panic(expected = "without a session guard")]
fn a_cloud_note_outside_a_turn_trips_the_debug_assert() {
    note_guard(true);
}

#[test]
fn a_local_note_outside_a_turn_gets_a_throwaway_vault() {
    assert!(open(&note_guard(false)).is_empty());
}

#[tokio::test]
async fn a_note_inside_a_turn_gets_the_guard_of_the_turn() {
    let guard = SessionGuard::default();
    let found = GUARD.scope(guard.clone(), async { note_guard(true) }).await;
    assert!(Arc::ptr_eq(&found, &guard));
}

#[tokio::test]
async fn the_reset_of_a_guard_says_how_many_values_it_held_and_numbering_restarts() {
    let (mut chats, _rx) = chats(scripted(vec![]));
    assert_eq!(chats.reset_guard(pane(1)), None, "no guard yet");
    chats.guard_of(pane(1));
    assert_eq!(chats.reset_guard(pane(1)), None, "an empty one");
    fill(&mut chats, pane(1));
    fill(&mut chats, pane(2));
    assert_eq!(chats.reset_guard(pane(1)), Some(2));
    assert_eq!(chats.reset_guard(pane(1)), None, "cleared");
    let again = chats.guard_of(pane(1));
    let first = again.lock().unwrap().placeholder(PiiKind::Email, "b@x.com");
    assert_eq!(first, "[EMAIL_1]");
    assert_eq!(
        chats.guard_of(pane(2)).lock().unwrap().len(),
        2,
        "pane 2 kept"
    );
}

// A worker that holds the old guard keeps the old numbering: the reset gives
// the pane a new vault instead of emptying the shared one.
#[test]
fn a_reset_gives_the_pane_a_new_vault_and_old_holders_keep_theirs() {
    let (tx, _rx) = mpsc::channel(APP_CHANNEL);
    let mut chats = Chats::new(scripted(vec![]), tx);
    let old = chats.guard_of(pane(1));
    let first = old.lock().unwrap().placeholder(PiiKind::Email, "a@x.com");
    assert_eq!(first, "[EMAIL_1]");
    assert_eq!(chats.reset_guard(pane(1)), Some(1));
    let new = chats.guard_of(pane(1));
    assert!(!Arc::ptr_eq(&old, &new));
    assert_eq!(new.lock().unwrap().len(), 0);
    assert_eq!(
        old.lock().unwrap().value(PiiKind::Email, 1),
        Some("a@x.com")
    );
    assert_eq!(
        new.lock().unwrap().placeholder(PiiKind::Email, "b@x.com"),
        "[EMAIL_1]"
    );
    assert_eq!(old.lock().unwrap().len(), 1);
}

#[test]
fn closing_a_pane_drops_its_guard() {
    let (tx, _rx) = mpsc::channel(APP_CHANNEL);
    let mut chats = Chats::new(scripted(vec![]), tx);
    let held = chats.guard_of(pane(1));
    chats.guard_of(pane(2));
    chats.drop_guard(pane(1));
    assert!(!Arc::ptr_eq(&held, &chats.guard_of(pane(1))));
    assert_eq!(chats.guards.len(), 2);
    chats.drop_guard(pane(1));
    chats.drop_guard(pane(2));
    assert!(chats.guards.is_empty());
}

// The map of values lives in RAM only: nothing printed, logged or sent holds it.
#[test]
fn nothing_a_guard_prints_or_sends_holds_a_value() {
    let guard = Arc::<Mutex<Vault>>::default();
    guard
        .lock()
        .unwrap()
        .placeholder(PiiKind::Email, "ana@example.com");
    let printed = format!("{guard:?}");
    assert!(!printed.contains("ana"), "{printed}");
    let mut req = request("system");
    req.memory = Some("memory".into());
    let (guarded, _) = guard::egress(req, &mut guard.lock().unwrap(), true);
    assert!(!format!("{guarded:?}").contains("ana@example.com"));
}
