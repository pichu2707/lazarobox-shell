//! Spec (project-memory-store, model saves): the host gates `memory_note` by
//! family, and until the app can save a note it answers a parsed call with a
//! fixed, honest refusal that never echoes the note.

use super::{
    files::gate,
    tests::{Scripted, events, fixture, scope},
    *,
};
use crate::core::ai::{
    chat::engine::{Decision, StreamEvent, ToolStatus},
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

// Until the save pipeline exists the call is answered, visibly, with a fixed
// text: no prompt, no silent drop, and the note text is never echoed.
#[tokio::test]
async fn a_parsed_note_is_answered_with_a_fixed_text_that_does_not_echo_it() {
    let (_dir, home, host) = fixture();
    let approver = Scripted::new(Decision::Sent);
    let (mut scope, mut rx) = scope(Locality::Cloud, &home);
    scope.approver = approver.clone();
    scope.families = FamilySet::LEGACY.with(Family::Memory);
    let out = host.dispatch(scope).call(note()).await;
    assert!(out.is_error);
    assert_eq!(out.text, NOTE_UNAVAILABLE);
    assert_eq!(
        out.text,
        "note not saved: saving notes is not available yet"
    );
    assert!(approver.asked.lock().unwrap().is_empty(), "no prompt");
    let seen = events(&mut rx);
    let rows: Vec<String> = seen
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolCall { summary, .. } => Some(summary.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(rows, ["bugfix · backend"]);
    let statuses: Vec<ToolStatus> = seen
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolResult { status, .. } => Some(*status),
            _ => None,
        })
        .collect();
    assert_eq!(statuses, [ToolStatus::Error]);
}
