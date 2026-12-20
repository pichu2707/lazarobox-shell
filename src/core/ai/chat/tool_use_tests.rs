//! What a chat and its workers called, as the host tells it.

use super::approval::ApprovalAsk;
use super::engine::{CallId, ChatError, Finish, StreamEvent, ToolStatus};
use super::state_tests::{chat, sent};
use super::tool_use::ToolUse;
use super::{ChatState, Entry, Msg};
use crate::core::ai::orchestra::{RunId, WorkerId, WorkerKey, event::TraceItem};

fn call(id: u64, name: &str, approval: Option<ApprovalAsk>) -> StreamEvent {
    StreamEvent::ToolCall {
        id: CallId(id),
        name: name.into(),
        summary: "x".into(),
        approval: approval.map(Box::new),
        restored: Vec::new(),
    }
}

fn over(id: u64, status: ToolStatus) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status,
        summary: String::new(),
    }
}

fn github() -> Option<ApprovalAsk> {
    Some(ApprovalAsk::External {
        server: "github".into(),
        tool: "search".into(),
        args: String::new(),
        unasked: None,
    })
}

/// `name done/failed`, with `*` for one that runs and `MCP` for a server.
fn said(uses: &[ToolUse]) -> Vec<String> {
    let one = |u: &ToolUse| {
        let (kind, runs) = (
            ["", "MCP "][usize::from(u.server)],
            ["", "*"][usize::from(u.running)],
        );
        format!("{kind}{} {}/{}{runs}", u.name, u.done, u.failed)
    };
    uses.iter().map(one).collect()
}

fn all(state: &ChatState) -> Vec<String> {
    said(&state.tool_uses(None))
}

#[test]
fn a_call_runs_then_counts_as_done_or_as_failed() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    assert_eq!(all(&state), [""; 0]);
    state.apply(turn, call(1, "read_file", None));
    assert_eq!(all(&state), ["read_file 0/0*"]);
    state.apply(turn, over(1, ToolStatus::Ok));
    state.apply(turn, call(2, "read_file", None));
    state.apply(turn, over(2, ToolStatus::Error));
    state.apply(turn, call(3, "run_in_pane", None));
    state.apply(turn, over(3, ToolStatus::Denied));
    assert_eq!(all(&state), ["read_file 1/1", "run_in_pane 0/1"]);
    // The questions of the host are calls that no agent made.
    for (id, name) in [(4, "review"), (5, "limit")] {
        state.apply(turn, call(id, name, None));
    }
    assert_eq!(all(&state).len(), 2);
}

#[test]
fn a_call_whose_turn_ended_first_did_no_work() {
    for end in [
        StreamEvent::Done(Finish::Stop),
        StreamEvent::Error(ChatError::Interrupted),
    ] {
        let mut state = chat();
        let (turn, _) = sent(&mut state, "hi");
        state.apply(turn, call(1, "grep", None));
        state.apply(turn, end);
        assert_eq!(all(&state), ["grep 0/1"]);
        // Nor does it run again with the next turn, or with its late result.
        sent(&mut state, "more");
        state.apply(turn, over(1, ToolStatus::Ok));
        assert_eq!(all(&state), ["grep 0/1"]);
    }
}

#[test]
fn a_server_is_one_entry_and_is_there_before_it_is_called() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let up = |names: &[&str]| {
        let names = names.iter().map(|n| (*n).to_owned()).collect();
        StreamEvent::ExternalTools(10, names)
    };
    state.apply(turn, up(&["github", "docs"]));
    assert_eq!(all(&state), ["MCP github 0/0", "MCP docs 0/0"]);
    for (id, name) in [(1, "github__search"), (2, "github__issue")] {
        state.apply(turn, call(id, name, github()));
        state.apply(turn, over(id, ToolStatus::Ok));
    }
    assert_eq!(all(&state), ["MCP github 2/0", "MCP docs 0/0"]);
    // The next turn says again which ones it has: the calls stay.
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let (turn, _) = sent(&mut state, "more");
    assert_eq!(all(&state), ["MCP github 2/0"]);
    state.apply(turn, up(&["docs"]));
    assert_eq!(all(&state), ["MCP github 2/0", "MCP docs 0/0"]);
}

#[test]
fn a_call_that_waits_for_the_user_does_not_run() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let ask = ApprovalAsk::Run {
        command: "ls".into(),
    };
    state.apply(turn, call(1, "run_in_pane", Some(ask.clone())));
    let asked = (state.approvals_mut()).request_call(ask, turn, CallId(1), None);
    assert_eq!(all(&state), [""; 0]);
    state.approvals_mut().withdraw(asked.unwrap());
    assert_eq!(all(&state), ["run_in_pane 0/0*"]);
}

#[test]
fn a_call_of_a_worker_counts_once_in_its_chat_and_in_its_own() {
    let key = |run, worker| WorkerKey {
        run: RunId(run),
        worker: WorkerId(worker),
    };
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.set_orch_run(Some(RunId(1)));
    let step = TraceItem::Call {
        id: CallId(7),
        name: "grep".into(),
        summary: String::new(),
    };
    // The host tells it in the chat and in the transcript, in any order.
    state.apply(turn, call(7, "grep", None));
    assert!(state.note_worker_step(key(1, 1), &step));
    state.apply(turn, call(8, "read_file", None));
    state.apply(turn, over(8, ToolStatus::Ok));
    // It outlives the turn of the coordinator.
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    assert_eq!(all(&state), ["grep 0/0*", "read_file 1/0"]);
    let worker = |state: &ChatState, n| said(&state.tool_uses(Some(key(1, n))));
    assert_eq!(worker(&state, 1), ["grep 0/0*"]);
    assert_eq!(worker(&state, 2), [""; 0]);
    let result = TraceItem::Result {
        id: CallId(7),
        status: ToolStatus::Ok,
        summary: String::new(),
    };
    assert!(state.note_worker_step(key(1, 1), &result));
    assert!(!state.note_worker_step(key(1, 1), &TraceItem::Text("x".into())));
    assert!(!state.note_worker_step(key(9, 1), &step), "another run");
    assert_eq!(all(&state), ["grep 1/0", "read_file 1/0"]);
}

#[test]
fn the_run_that_ends_leaves_no_call_running() {
    let key = WorkerKey {
        run: RunId(1),
        worker: WorkerId(1),
    };
    let mut state = chat();
    state.set_orch_run(Some(RunId(1)));
    let step = TraceItem::Call {
        id: CallId(1),
        name: "grep".into(),
        summary: String::new(),
    };
    state.note_worker_step(key, &step);
    assert_eq!(all(&state), ["grep 0/0*"]);
    state.set_orch_run(None);
    assert_eq!(all(&state), ["grep 0/1"]);
}

#[test]
fn a_conversation_resumed_in_the_pane_keeps_what_the_chat_called() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, call(1, "read_file", None));
    state.apply(turn, over(1, ToolStatus::Ok));
    state.apply(turn, StreamEvent::Done(Finish::Stop));
    let none: Vec<Msg> = Vec::new();
    state.resume_into(7, Default::default(), Default::default(), none);
    let rows = state.entries().iter();
    assert_eq!(rows.filter(|e| matches!(e, Entry::Tool(_))).count(), 0);
    assert_eq!(all(&state), ["read_file 1/0"]);
}
