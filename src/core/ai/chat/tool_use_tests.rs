//! What a chat and its workers called, as the host tells it.

use std::time::{Duration, Instant};

use super::approval::ApprovalAsk;
use super::engine::{CallId, ChatError, Finish, StreamEvent, ToolStatus, Work};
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
        server: None,
    }
}

fn over(id: u64, status: ToolStatus) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status,
        summary: String::new(),
        work: status.into(),
    }
}

/// A call to a tool of the server `github`, which asks or is refused.
fn github(id: u64, name: &str) -> StreamEvent {
    let StreamEvent::ToolCall {
        id,
        name,
        summary,
        approval,
        restored,
        ..
    } = call(id, name, None)
    else {
        unreachable!()
    };
    StreamEvent::ToolCall {
        id,
        name,
        summary,
        approval,
        restored,
        server: Some(Box::new(("github".into(), "search".into()))),
    }
}

/// An ok result whose command did `work`.
fn ended(id: u64, work: Work) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status: ToolStatus::Ok,
        summary: String::new(),
        work,
    }
}

fn now() -> Instant {
    Instant::now()
}

/// `name done/failed`, with `*` for one that runs and `MCP` for a server.
fn said(uses: &[ToolUse]) -> Vec<String> {
    let one = |u: &ToolUse| {
        let (kind, runs) = (
            ["", "MCP "][usize::from(u.server)],
            ["", "*"][usize::from(u.running)],
        );
        let unknown = match u.unknown {
            0 => String::new(),
            n => format!("?{n}"),
        };
        format!("{kind}{} {}/{}{unknown}{runs}", u.name, u.done, u.failed)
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
        state.apply(turn, github(id, name));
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
        asks: false,
    };
    // The host tells it in the chat and in the transcript, in any order.
    state.apply(turn, call(7, "grep", None));
    assert!(state.note_worker_step(key(1, 1), &step, now()));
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
        work: ToolStatus::Ok.into(),
    };
    assert!(state.note_worker_step(key(1, 1), &result, now()));
    // What the chat told already changes no figure.
    assert!(!state.note_worker_step(key(1, 1), &result, now()));
    assert!(!state.note_worker_step(key(1, 1), &step, now()));
    let review = TraceItem::Call {
        id: CallId(9),
        name: "review".into(),
        summary: String::new(),
        asks: false,
    };
    assert!(!state.note_worker_step(key(1, 1), &review, now()));
    assert!(!state.note_worker_step(key(1, 1), &TraceItem::Text("x".into()), now()));
    assert!(
        !state.note_worker_step(key(9, 1), &step, now()),
        "another run"
    );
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
        asks: false,
    };
    state.note_worker_step(key, &step, now());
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

#[test]
fn a_command_counts_by_its_end_and_not_by_its_answer() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let ends = [
        ("run_command", Work::Done),
        ("run_command", Work::Failed),
        ("run_in_pane", Work::Unknown),
        ("run_in_pane", Work::Unknown),
    ];
    for (id, (name, work)) in (1..).zip(ends) {
        state.apply(turn, call(id, name, None));
        state.apply(turn, ended(id, work));
    }
    assert_eq!(all(&state), ["run_command 1/1", "run_in_pane 0/0?2"]);
}

#[test]
fn a_refused_call_to_a_server_counts_in_its_entry() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.apply(turn, github(1, "github__search"));
    state.apply(turn, over(1, ToolStatus::Error));
    assert_eq!(all(&state), ["MCP github 0/1"]);
}

#[test]
fn the_call_that_runs_is_told_with_its_start() {
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    let at = now();
    let later = at + Duration::from_secs(3);
    assert_eq!(state.in_use(None), None);
    state.apply_at(turn, call(1, "read_file", None), at);
    let read = Some(("read_file".to_owned(), None, at));
    assert_eq!(state.in_use(None), read);
    // Of two at once, the last one.
    state.apply_at(turn, github(2, "github__search"), later);
    let search = Some(("github".to_owned(), Some("search".to_owned()), later));
    assert_eq!(state.in_use(None), search);
    state.apply(turn, over(2, ToolStatus::Ok));
    assert_eq!(state.in_use(None), read);
    // One that waits for the user is not in use.
    let ask = ApprovalAsk::Run {
        command: "ls".into(),
    };
    state.apply(turn, call(3, "run_in_pane", Some(ask.clone())));
    let asked = (state.approvals_mut()).request_call(ask, turn, CallId(3), None);
    assert!(asked.is_ok());
    assert_eq!(state.in_use(None), read);
    state.apply(turn, over(1, ToolStatus::Ok));
    assert_eq!(state.in_use(None), None);
}

#[test]
fn a_call_of_a_worker_that_asks_waits_for_the_event_of_the_chat() {
    let key = WorkerKey {
        run: RunId(1),
        worker: WorkerId(1),
    };
    let step = |id| TraceItem::Call {
        id: CallId(id),
        name: "grep".into(),
        summary: String::new(),
        asks: true,
    };
    let mut state = chat();
    let (turn, _) = sent(&mut state, "hi");
    state.set_orch_run(Some(key.run));
    assert!(
        !state.note_worker_step(key, &step(1), now()),
        "no figure yet"
    );
    assert_eq!((all(&state), state.in_use(None)), (Vec::new(), None));
    state.apply(turn, call(1, "grep", None));
    assert_eq!(all(&state), ["grep 0/0*"]);
    // One nobody could be asked about ends with no event in the chat.
    state.note_worker_step(key, &step(2), now());
    let denied = TraceItem::Result {
        id: CallId(2),
        status: ToolStatus::Denied,
        summary: String::new(),
        work: ToolStatus::Denied.into(),
    };
    assert!(state.note_worker_step(key, &denied, now()));
    assert_eq!(all(&state), ["grep 0/1*"]);
}
