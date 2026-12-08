//! Spec (project-memory-store, model saves): the host gates `memory_note` by
//! family, hands a parsed call to the app, and tells the model only what the
//! app answers once the note is written: fixed text that never echoes it.

use std::{sync::Mutex, time::Duration};

use futures::{FutureExt, future::BoxFuture};

use super::{
    files::gate,
    tests::{Scripted, events, fixture, scope},
    *,
};
use crate::core::ai::{
    chat::{
        approval::ApprovalAsk,
        engine::{Answer, CallId, Decision, NoteAnswer, StreamEvent, ToolStatus},
    },
    memory::kind::MemKind,
    orchestra::Toolset,
    tools::{
        Call, Locality, ToolError,
        mcp::refusal_text,
        memory_note::MemoryNote,
        registry::{Family, FamilySet},
    },
};

fn note() -> Call {
    Call::MemoryNote(MemoryNote {
        kind: MemKind::Bugfix,
        area: "backend".into(),
        text: "token=sk-live-1234567890abcdef".into(),
        refs: Vec::new(),
    })
}

// Family gate (second check after the parse): off is an unknown tool.
#[test]
fn the_gate_refuses_a_note_unless_the_family_is_offered() {
    let off = refusal_text(ToolError::UnknownTool);
    let (_dir, home, _host) = fixture();
    let (mut scope, _rx) = scope(Locality::Cloud, &home);
    assert_eq!(gate(&scope, &note()), Err(off), "default scope (LEGACY)");
    scope.families = FamilySet::ALL;
    assert_eq!(gate(&scope, &note()), Err(off), "ALL has no memory family");
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    assert_eq!(gate(&scope, &note()), Ok(()));
}

// D10: no worker and no coordinator toolset carries the family.
#[test]
fn no_toolset_offers_the_memory_family() {
    for toolset in [
        Toolset::ReadOnly,
        Toolset::Code,
        Toolset::Simple,
        Toolset::Orchestrator,
    ] {
        assert!(!toolset.families().contains(Family::Memory), "{toolset:?}");
    }
}

// A worker scope cannot name it, and nothing is asked.
#[tokio::test]
async fn a_worker_scope_cannot_call_the_note() {
    let (_dir, home, host) = fixture();
    let approver = Scripted::new(Decision::Sent);
    let (mut scope, _rx) = scope(Locality::Cloud, &home);
    scope.approver = approver.clone();
    scope.families = Toolset::Code.families();
    let out = host.dispatch(scope).call(note()).await;
    assert_eq!(out.text, refusal_text(ToolError::UnknownTool));
    assert!(approver.asked.lock().unwrap().is_empty());
}

/// Answers every ask with `answer`, as the app does once the note is written.
struct Noting {
    answer: Answer,
    asked: Mutex<Vec<ApprovalAsk>>,
}

impl Noting {
    fn new(answer: impl Into<Answer>) -> Arc<Self> {
        Arc::new(Self {
            answer: answer.into(),
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl Approver for Noting {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        let answer = self.answer.clone();
        async move { answer }.boxed()
    }
}

async fn run_with(approver: Arc<dyn Approver>) -> (Outcome, Vec<StreamEvent>) {
    let (_dir, home, host) = fixture();
    let (mut scope, mut rx) = scope(Locality::Cloud, &home);
    scope.approver = approver;
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    let out = host.dispatch(scope).call(note()).await;
    (out, events(&mut rx))
}

fn status_of(seen: &[StreamEvent]) -> Vec<ToolStatus> {
    seen.iter()
        .filter_map(|e| match e {
            StreamEvent::ToolResult { status, .. } => Some(*status),
            _ => None,
        })
        .collect()
}

// The call goes to the app as a note ask, with no prompt text of its own; the
// row of the call shows the kind and the area only.
#[tokio::test]
async fn a_parsed_note_is_handed_to_the_app_and_answered_with_its_id() {
    let approver = Noting::new(Answer::Noted(NoteAnswer::Saved("n-ab12".into())));
    let (out, seen) = run_with(approver.clone()).await;
    assert!(!out.is_error);
    assert_eq!(out.text, "saved n-ab12");
    let asked = approver.asked.lock().unwrap().clone();
    assert!(matches!(asked.as_slice(), [ApprovalAsk::MemoryNote(n)] if n.area == "backend"));
    let rows: Vec<&str> = seen
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolCall { summary, .. } => Some(summary.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["bugfix \u{b7} backend"]);
    assert_eq!(status_of(&seen), [ToolStatus::Ok]);
}

// A refusal and a failed write are fixed texts, never the note.
#[tokio::test]
async fn a_refused_or_failed_note_gets_the_fixed_text_of_the_app() {
    let refused = Noting::new(Answer::Noted(NoteAnswer::Refused(
        "note not saved: memory is off",
    )));
    let (out, seen) = run_with(refused).await;
    assert_eq!(out.text, "note not saved: memory is off");
    assert_eq!(status_of(&seen), [ToolStatus::Denied]);
    let failed = Noting::new(Answer::Noted(NoteAnswer::Failed(
        "note not saved: the write failed",
    )));
    let (out, seen) = run_with(failed).await;
    assert_eq!(out.text, "note not saved: the write failed");
    assert!(out.is_error);
    assert_eq!(status_of(&seen), [ToolStatus::Error]);
    assert!(!out.text.contains("sk-live"), "the note is never echoed");
}

// The model is answered only after the app says so: while it waits, nothing
// is claimed.
#[tokio::test]
async fn the_model_is_not_answered_before_the_app_does() {
    let (_dir, home, host) = fixture();
    let (mut scope, _rx) = scope(Locality::Cloud, &home);
    scope.approver = Arc::new(tests::Waiting);
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    let call = host.dispatch(scope).call(note());
    let waited = tokio::time::timeout(Duration::from_millis(50), call).await;
    assert!(waited.is_err(), "still waiting for the memory thread");
}

// Any other answer never reads as a save: a plain `y`, a denial of the turn.
#[tokio::test]
async fn an_answer_that_is_not_the_apps_never_claims_a_save() {
    let (out, _) = run_with(Noting::new(Decision::Sent)).await;
    assert!(out.is_error);
    assert!(out.text.starts_with("note not saved:"), "{}", out.text);
    let (out, _) = run_with(Noting::new(Decision::Denied("the turn is over"))).await;
    assert_eq!(out.text, "denied: the turn is over");
    assert!(!out.text.contains("saved n-"));
}
