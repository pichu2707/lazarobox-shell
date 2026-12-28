//! A model's tool call that needs the user reaches the same approval overlay
//! as `Prefix e` (agent-tools, pane-commands): the keys answer the call under
//! its pane, turn and call, a refused write is a denial and never "typed", and
//! a prompt whose call is over goes away.

use super::chat_live::{ollama, plain};
use super::run_pane::{enter_turn, one_shell_and_a_chat};
use super::*;
use crate::core::ai::chat::{
    BlockWhy,
    approval::{ANOTHER_PENDING, ApprovalAsk, Origin, POLICY_TYPED, RunPolicy},
    engine::{CallId, Decision, Finish, StreamEvent, ToolStatus, Tools},
};
use crate::core::ai::{
    config::ToolToggle,
    tools::registry::{Family, FamilySet},
};

pub(super) fn chat(a: &App, id: PaneId) -> &ChatState {
    super::run_pane::chat(a, id)
}

pub(super) fn run(command: &str) -> ApprovalAsk {
    ApprovalAsk::Run {
        command: command.to_owned(),
    }
}

pub(super) fn read(path: &str) -> ApprovalAsk {
    ApprovalAsk::read(path)
}

/// A shell (pane 1), a focused chat (pane 2) and a turn in flight.
pub(super) fn live() -> (App, u64) {
    NOW_MS.with(|n| n.set(0));
    let mut a = one_shell_and_a_chat("hello").with_clock(mock_now);
    // The tests model a platform that tells the pane's cwd (`/proc`); the
    // default is false elsewhere, so macOS would route no run at all.
    a.cwd_readable = true;
    a.update(key('q'));
    let turn = enter_turn(&mut a);
    (a, turn)
}

/// The ask arrives and the prompt's delay passes (see `guard` for the delay).
pub(super) fn announce(a: &mut App, turn: u64, call: u64, ask: ApprovalAsk) -> Vec<Effect> {
    let effects = announce_now(a, turn, call, ask);
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    effects
}

pub(super) fn announce_now(a: &mut App, turn: u64, call: u64, ask: ApprovalAsk) -> Vec<Effect> {
    announce_restored(a, (turn, call), ask, Vec::new())
}

/// [`announce_now`] of a call whose placeholders the host restored.
pub(super) fn announce_restored(
    a: &mut App,
    (turn, call): (u64, u64),
    ask: ApprovalAsk,
    restored: Vec<String>,
) -> Vec<Effect> {
    a.update(AppEvent::Chat(
        id2(),
        turn,
        StreamEvent::ToolCall {
            id: CallId(call),
            name: "tool".into(),
            summary: "args".into(),
            approval: Some(Box::new(ask)),
            restored,
            server: None,
        },
    ))
}

pub(super) fn result(a: &mut App, turn: u64, call: u64, status: ToolStatus) -> Vec<Effect> {
    a.update(AppEvent::Chat(
        id2(),
        turn,
        StreamEvent::ToolResult {
            id: CallId(call),
            status,
            summary: "done".into(),
            work: status.into(),
        },
    ))
}

pub(super) fn decision(turn: u64, call: u64, decision: Decision) -> Effect {
    Effect::ToolDecision {
        pane: id2(),
        worker: None,
        turn,
        call: CallId(call),
        decision,
    }
}

/// The answer to a worker's call: addressed to the worker's session.
pub(super) fn worker_decision(turn: u64, call: u64, decision: Decision) -> Effect {
    Effect::ToolDecision {
        pane: id2(),
        worker: Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 1)),
        turn,
        call: CallId(call),
        decision,
    }
}

pub(super) fn pending(a: &App) -> Option<(ApprovalAsk, Option<(u64, CallId)>)> {
    chat(a, id2())
        .approvals()
        .pending()
        .map(|p| (p.ask().clone(), p.call()))
}

pub(super) fn shell_output(a: &mut App, bytes: &[u8]) {
    a.update(AppEvent::Pty(
        PaneId::FIRST,
        PtyEvent::Output(bytes.to_vec()),
    ));
}

// 2e.3 / 2e.4: the ask opens the overlay -------------------------------------

#[test]
fn a_run_ask_opens_the_overlay_aimed_at_the_last_shell() {
    let (mut a, turn) = live();
    assert_eq!(announce(&mut a, turn, 1, run("cd x")), vec![]);
    assert_eq!(pending(&a), Some((run("cd x"), Some((turn, CallId(1))))));
    let approval = chat(&a, id2()).approvals().pending().unwrap();
    assert_eq!(approval.origin(), Origin::Tool);
    assert_eq!(chat(&a, id2()).run_target(), Some(PaneId::FIRST));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.starts_with("run in pane 1"), "{prompt:?}");
    assert_eq!(prompt.command, "cd x");
}

// A model that asks for something destructive gets no shortcut: the prompt
// shows the exact command, and nothing is written until `y`.
#[test]
fn a_destructive_command_is_shown_exactly_and_waits_for_y() {
    let (mut a, turn) = live();
    a.run_policy = RunPolicy { y_runs: false };
    assert_eq!(announce(&mut a, turn, 1, run("rm -rf ~")), vec![]);
    assert_eq!(a.approval_prompt(id2()).unwrap().command, "rm -rf ~");
    for other in [key('Y'), plain(KeyCode::Enter), key(' '), key('a')] {
        assert_eq!(a.update(other), vec![], "only y approves");
        assert!(pending(&a).is_some());
    }
    assert_eq!(
        a.update(key('y')),
        vec![
            Effect::WritePty(PaneId::FIRST, b"rm -rf ~".to_vec()),
            decision(turn, 1, Decision::SentNotRun(POLICY_TYPED))
        ]
    );
}

#[test]
fn a_read_ask_shows_read_and_the_path() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, read("/home/u/note.txt"));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.command, "read /home/u/note.txt");
    assert!(prompt.keys.contains("y read it"), "{prompt:?}");
}

// Spec (lazarobox-mcp-server, Label travels; agent-orchestrator, Outside
// read asks with a label): a worker's read ask reaches the app with its kind
// and `engine>model`, and the prompt shows them with the path.
#[test]
fn a_worker_read_ask_shows_the_label_and_the_path() {
    let (mut a, turn) = live();
    let ask = ApprovalAsk::WorkerRead {
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        path: "/home/u/dev/other/a.rs".to_owned(),
        label: "review claude>opus".to_owned(),
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: true,
    };
    announce(&mut a, turn, 1, ask.clone());
    assert_eq!(pending(&a).map(|(got, _)| got), Some(ask));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.command, "read /home/u/dev/other/a.rs");
    assert!(prompt.target.contains("review claude>opus"), "{prompt:?}");
    assert!(prompt.keys.contains("y read it"), "{prompt:?}");
}

// Spec (chat-pane, Label shown): the screen shows the worker's prompt with
// its label (kind and `engine>model`; the `n/m` count of the queue is S3) and
// the sanitized path.
#[test]
fn the_screen_shows_a_worker_read_prompt_with_its_label() {
    use ratatui::{Terminal, backend::TestBackend};
    let (mut a, turn) = live();
    let ask = ApprovalAsk::WorkerRead {
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        path: "~/dev/other/a.rs".to_owned(),
        label: "review claude>opus".to_owned(),
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: true,
    };
    announce(&mut a, turn, 1, ask);
    let theme = crate::ui::theme::LazaroboxTheme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, &a, &theme))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let screen = (0..buf.area.height)
        .map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(screen.contains("worker review claude>opus"), "{screen}");
    assert!(screen.contains("read ~/dev/other/a.rs"), "{screen}");
    assert!(screen.contains("y read it"), "{screen}");
    insta::assert_snapshot!("worker_read_prompt_80x25", screen);
}

// y on a run: one write, then the answer that says it was typed.
#[test]
fn y_types_the_command_and_answers_sent() {
    let (mut a, turn) = live();
    a.run_policy = RunPolicy { y_runs: false };
    announce(&mut a, turn, 1, run("cd x"));
    assert_eq!(
        a.update(key('y')),
        vec![
            Effect::WritePty(PaneId::FIRST, b"cd x".to_vec()),
            decision(turn, 1, Decision::SentNotRun(POLICY_TYPED))
        ]
    );
    assert_eq!(pending(&a), None);
    // A second y has nothing to answer.
    assert_eq!(a.update(key('y')), vec![]);
}

// The required follow-up: `Sent` means typed. A check that fails when `y`
// comes is a denial with the reason, and nothing is written.
#[test]
fn a_full_screen_app_denies_the_call_with_the_reason_and_writes_nothing() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    shell_output(&mut a, b"\x1b[?1049h");
    assert_eq!(
        a.update(key('y')),
        vec![decision(
            turn,
            1,
            Decision::Denied("the pane runs a full-screen app")
        )]
    );
    assert_eq!(a.notice(), Some("Pane 1 runs a full-screen app"));
    assert_eq!(pending(&a), None);
}

#[test]
fn a_multi_line_command_without_paste_mode_is_denied_with_the_reason() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("echo a\necho b"));
    assert_eq!(
        a.update(key('y')),
        vec![decision(
            turn,
            1,
            Decision::Denied("the shell cannot take a multi-line command safely")
        )]
    );
}

#[test]
fn with_paste_mode_a_multi_line_command_is_typed_framed_and_sent() {
    let (mut a, turn) = live();
    a.run_policy = RunPolicy { y_runs: false };
    announce(&mut a, turn, 1, run("echo a\necho b"));
    shell_output(&mut a, b"\x1b[?2004h");
    let effects = a.update(key('y'));
    let [Effect::WritePty(PaneId::FIRST, bytes), sent] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert!(bytes.starts_with(b"\x1b[200~") && bytes.ends_with(b"\x1b[201~"));
    assert!(!bytes.contains(&b'\r'));
    assert_eq!(sent, &decision(turn, 1, Decision::SentNotRun(POLICY_TYPED)));
}

// The target is checked when y comes: a pane that is gone keeps the prompt so
// `p` can pick another, and no answer is given meanwhile.
#[test]
fn a_gone_target_keeps_the_prompt_and_answers_nothing() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
}

#[test]
fn n_and_esc_deny_the_call_and_write_nothing() {
    for decline in [key('n'), plain(KeyCode::Esc)] {
        let (mut a, turn) = live();
        announce(&mut a, turn, 1, run("cd x"));
        assert_eq!(
            a.update(decline),
            vec![decision(turn, 1, Decision::Denied("the user declined"))]
        );
        assert_eq!(pending(&a), None);
    }
}

#[test]
fn ctrl_c_denies_the_call_and_cancels_the_turn_never_quitting() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    let effects = a.update(super::chat_live::ctrl('c'));
    assert_eq!(
        effects,
        vec![
            decision(turn, 1, Decision::Denied("cancelled")),
            Effect::ChatCancel(id2())
        ]
    );
    assert_eq!(pending(&a), None);
}

#[test]
fn y_on_a_read_allows_it_without_touching_a_pty() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, read("/home/u/note.txt"));
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    announce(&mut a, turn, 2, read("/home/u/other.txt"));
    assert_eq!(
        a.update(key('n')),
        vec![decision(turn, 2, Decision::Denied("the user declined"))]
    );
}

// One pending approval per chat: the second is denied at once, and the first
// is still the one on screen.
#[test]
fn a_second_ask_is_denied_at_once_and_the_first_stays() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("one"));
    assert_eq!(
        announce(&mut a, turn, 2, read("/home/u/x")),
        vec![decision(turn, 2, Decision::Denied(ANOTHER_PENDING))]
    );
    assert_eq!(pending(&a), Some((run("one"), Some((turn, CallId(1))))));
}

fn worker_read(path: &str, label: &str) -> ApprovalAsk {
    ApprovalAsk::WorkerRead {
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        path: path.to_owned(),
        label: label.to_owned(),
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: true,
    }
}

fn worker_read_of(worker: u32, path: &str) -> ApprovalAsk {
    let ApprovalAsk::WorkerRead {
        path, reach, cloud, ..
    } = worker_read(path, &format!("{worker}/3 review claude>opus"))
    else {
        unreachable!()
    };
    ApprovalAsk::WorkerRead {
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, worker),
        label: format!("{worker}/3 review claude>opus"),
        path,
        reach,
        cloud,
    }
}

pub(super) fn worker_over(
    a: &mut App,
    worker: u32,
    status: crate::core::ai::orchestra::worker::WorkerStatus,
) {
    use crate::core::ai::{
        config::Task,
        orchestra::{
            RunId, WorkerId,
            event::{OrchestraEvent, WorkerRow},
        },
    };
    a.update(AppEvent::Orchestra(
        id2(),
        OrchestraEvent::Worker(WorkerRow {
            run: RunId(1),
            id: WorkerId(worker),
            kind: Task::Review,
            row: Task::Review,
            engine: "claude".into(),
            model: Some("opus".into()),
            status,
            elapsed: None,
            usage: None,
            partial: false,
            overridden: false,
            inherited: false,
            clarifying: None,
            split: false,
        }),
    ));
}

// Spec (agent-orchestrator, Cancel denies pending asks; chat-pane, Approval
// label and queue): worker 2 has the shown ask and a queued one, worker 1 one
// in between. Worker 2 ending takes both of its asks and nothing of worker
// 1's, which is promoted and armed afresh.
#[test]
fn a_worker_ending_withdraws_its_own_asks_and_promotes_the_next_worker() {
    use crate::core::ai::orchestra::worker::WorkerStatus;
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_read_of(2, "/a"));
    announce(&mut a, turn, 2, worker_read_of(1, "/b"));
    announce(&mut a, turn, 3, worker_read_of(2, "/c"));
    let shown = a.approval_prompt(id2()).unwrap();
    assert!(shown.target.contains("worker 2/3 review"), "{shown:?}");
    worker_over(&mut a, 2, WorkerStatus::Cancelled);
    let now = a.approval_prompt(id2()).unwrap();
    assert!(now.target.contains("worker 1/3 review"), "{now:?}");
    assert!(
        !now.target.contains("waiting"),
        "worker 2's queued ask went: {now:?}"
    );
    assert!(!now.armed, "the promoted ask is armed afresh");
    assert_eq!(chat(&a, id2()).approvals().waiting(), 0);
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert_eq!(
        a.update(key('y')),
        vec![Effect::ToolDecision {
            pane: id2(),
            worker: Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 1)),
            turn,
            call: CallId(2),
            decision: Decision::Sent,
        }]
    );
}

// The review the user opened on an orphan (no call) is the user's: a worker
// ending, the one whose label heads it included, must not take it away.
#[test]
fn a_worker_ending_does_not_withdraw_a_review_the_user_opened() {
    use crate::core::ai::{
        chat::{review::BatchReview, review_view::testing::numbered},
        orchestra::{WorkerKey, worker::WorkerStatus},
        tools::stage::{BatchId, StageKey},
    };
    let (mut a, _turn) = live();
    let doc = numbered(3).doc().clone();
    let review = std::sync::Arc::new(BatchReview::labelled(
        doc,
        "1/1 code x>y".to_owned(),
        WorkerKey::for_test(1, 2),
    ));
    let id = BatchId {
        key: StageKey::Pane(id2()),
        generation: 7,
    };
    a.update(AppEvent::Batch(id2(), BatchEvent::Review(id, review)));
    assert!(chat(&a, id2()).approvals().pending().is_some());
    worker_over(&mut a, 2, WorkerStatus::Cancelled);
    assert!(
        chat(&a, id2()).approvals().pending().is_some(),
        "the user's review stays"
    );
    assert_eq!(chat(&a, id2()).orphan(), Some(id));
}

// A worker's ask that reaches the app after the worker's terminal row (it
// was announced just as the worker was cancelled) is refused, never shown; a
// retry of the worker (running again) asks normally.
#[test]
fn an_ask_that_arrives_after_its_worker_ended_is_refused_unseen() {
    use crate::core::ai::orchestra::worker::WorkerStatus;
    let (mut a, turn) = live();
    worker_over(&mut a, 2, WorkerStatus::Cancelled);
    let effects = announce(&mut a, turn, 1, worker_read_of(2, "/a"));
    assert_eq!(
        effects,
        vec![Effect::ToolDecision {
            pane: id2(),
            worker: Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 2)),
            turn,
            call: CallId(1),
            decision: Decision::Denied("the worker already ended"),
        }]
    );
    assert_eq!(pending(&a), None);
    worker_over(&mut a, 2, WorkerStatus::Running);
    assert!(announce(&mut a, turn, 2, worker_read_of(2, "/b")).is_empty());
    assert!(pending(&a).is_some());
}

// Another worker ending leaves the shown prompt and the queue as they are.
#[test]
fn another_worker_ending_leaves_the_shown_ask_and_the_queue_alone() {
    use crate::core::ai::orchestra::worker::WorkerStatus;
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_read_of(1, "/a"));
    announce(&mut a, turn, 2, worker_read_of(2, "/b"));
    announce(&mut a, turn, 3, worker_read_of(3, "/c"));
    let armed = chat(&a, id2()).armed_at();
    worker_over(&mut a, 2, WorkerStatus::Cancelled);
    let shown = a.approval_prompt(id2()).unwrap();
    assert!(shown.target.contains("worker 1/3 review"), "{shown:?}");
    assert!(shown.target.contains("1 waiting"), "{shown:?}");
    assert_eq!(chat(&a, id2()).armed_at(), armed);
    // A running or queued row of any worker withdraws nothing.
    worker_over(&mut a, 3, WorkerStatus::Running);
    assert_eq!(chat(&a, id2()).approvals().waiting(), 1);
}

// Spec (agent-tools, FIFO order; chat-pane, Approval label and queue): worker
// asks queue behind the one shown, which says how many wait; each answer
// applies to its own prompt, and the next one is shown unarmed so a key
// still in flight cannot answer it.
#[test]
fn worker_asks_queue_fifo_and_each_answer_is_its_own() {
    let (mut a, turn) = live();
    assert!(announce(&mut a, turn, 1, worker_read("/a", "review claude>opus")).is_empty());
    assert!(announce(&mut a, turn, 2, worker_read("/b", "general codex>x")).is_empty());
    let first = a.approval_prompt(id2()).unwrap();
    assert!(first.target.contains("review claude>opus"), "{first:?}");
    assert!(first.target.contains("1 waiting"), "{first:?}");
    assert_eq!(
        a.update(key('y')),
        vec![worker_decision(turn, 1, Decision::Sent)]
    );
    let second = a.approval_prompt(id2()).unwrap();
    assert!(second.target.contains("general codex>x"), "{second:?}");
    assert!(!second.target.contains("waiting"), "{second:?}");
    assert!(!second.armed, "a promoted ask is armed afresh");
    assert!(
        a.update(key('y')).is_empty(),
        "a key in flight answers nothing"
    );
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert_eq!(
        a.update(key('n')),
        vec![worker_decision(
            turn,
            2,
            Decision::Denied("the user declined")
        )]
    );
    assert_eq!(pending(&a), None);
}

// The result of a queued call (its worker was cancelled, its turn ended)
// takes it out of the queue; the one shown stays.
#[test]
fn a_queued_ask_whose_call_is_over_leaves_the_queue() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_read("/a", "w"));
    announce(&mut a, turn, 2, worker_read("/b", "w"));
    result(&mut a, turn, 2, ToolStatus::Denied);
    assert_eq!(chat(&a, id2()).approvals().waiting(), 0);
    assert_eq!(
        pending(&a).and_then(|(_, call)| call),
        Some((turn, CallId(1)))
    );
}

#[test]
fn a_confirm_the_user_opened_also_blocks_a_tool_ask() {
    let (mut a, turn) = live();
    let chat = a.focused_state_mut().chat_mut().unwrap();
    chat.approvals_mut()
        .request(run("mine"), Origin::Block)
        .unwrap();
    assert_eq!(
        announce(&mut a, turn, 1, run("x")),
        vec![decision(turn, 1, Decision::Denied(ANOTHER_PENDING))]
    );
    assert_eq!(pending(&a), Some((run("mine"), None)));
}

// Free tools run around a pending one: their results are rows, they never
// touch the overlay.
#[test]
fn rows_of_free_calls_do_not_disturb_a_pending_prompt() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    for (call, status) in [(2, ToolStatus::Ok), (3, ToolStatus::Error)] {
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolCall {
                id: CallId(call),
                name: "find_dir".into(),
                summary: "q".into(),
                approval: None,
                restored: Vec::new(),
                server: None,
            },
        ));
        result(&mut a, turn, call, status);
    }
    assert_eq!(pending(&a), Some((run("cd x"), Some((turn, CallId(1))))));
}

// 2e.4: a stale prompt goes away ---------------------------------------------

#[test]
fn the_result_of_the_call_withdraws_its_prompt() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    // The client cancelled the call, or the engine gave up on it.
    assert_eq!(result(&mut a, turn, 1, ToolStatus::Denied), vec![]);
    assert_eq!(pending(&a), None);
    assert_eq!(chat(&a, id2()).run_target(), None);
    assert_eq!(a.update(key('y')), vec![], "a late y answers nothing");
}

#[test]
fn the_result_of_another_call_leaves_the_prompt() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    result(&mut a, turn, 9, ToolStatus::Ok);
    assert!(pending(&a).is_some());
}

#[test]
fn a_turn_that_ends_withdraws_the_prompt() {
    for end in [
        StreamEvent::Done(Finish::Stop),
        StreamEvent::Error(crate::core::ai::chat::engine::ChatError::Interrupted),
    ] {
        let (mut a, turn) = live();
        announce(&mut a, turn, 1, run("cd x"));
        a.update(AppEvent::Chat(id2(), turn, end));
        assert_eq!(pending(&a), None);
        assert_eq!(chat(&a, id2()).run_target(), None);
    }
}

#[test]
fn an_ask_from_a_turn_that_is_over_is_denied_not_shown() {
    let (mut a, turn) = live();
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    assert_eq!(
        announce(&mut a, turn, 1, run("x")),
        vec![decision(turn, 1, Decision::Denied("the turn is over"))]
    );
    assert_eq!(pending(&a), None);
}

// 2e.4: tools off, no shell, user tools ---------------------------------------

#[test]
fn an_ask_with_tools_off_is_denied() {
    let mut ai = ollama();
    ai.set_tools_enabled(false);
    let mut a = launched(80, 25).with_ai(ai);
    press(&mut a, "c");
    super::run_pane::answer(&mut a, id2(), "hello");
    a.update(key('q'));
    let turn = enter_turn(&mut a);
    assert_eq!(
        announce(&mut a, turn, 1, run("x")),
        vec![decision(turn, 1, Decision::Denied("tools are off"))]
    );
}

#[test]
fn turning_tools_off_denies_the_call_that_waits() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, run("cd x"));
    a.ai.set_tools_enabled(false);
    let effects = a.sync_tools();
    assert!(
        effects.contains(&decision(turn, 1, Decision::Denied("tools are off"))),
        "{effects:?}"
    );
    assert_eq!(pending(&a), None);
}

// Tools off denies every waiting call, the queued ones included: none is
// promoted into a prompt that could run a tool.
#[test]
fn turning_tools_off_denies_the_queued_worker_asks_too() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_read("/a", "w"));
    announce(&mut a, turn, 2, worker_read("/b", "w"));
    a.ai.set_tools_enabled(false);
    let effects = a.sync_tools();
    for call in [1, 2] {
        let denied = worker_decision(turn, call, Decision::Denied("tools are off"));
        assert!(effects.contains(&denied), "{call}: {effects:?}");
    }
    assert_eq!(pending(&a), None);
    assert_eq!(chat(&a, id2()).approvals().waiting(), 0);
}

fn external(server: &str, tool: &str, args: &str) -> ApprovalAsk {
    ApprovalAsk::External {
        server: server.into(),
        tool: tool.into(),
        args: args.into(),
        unasked: None,
    }
}

fn unasked_external() -> ApprovalAsk {
    ApprovalAsk::External {
        server: "fs".into(),
        tool: "read".into(),
        args: "path=~/x".into(),
        unasked: Some(crate::core::ai::config::McpApproval::All),
    }
}

fn tool_rows(a: &App) -> usize {
    use crate::core::ai::chat::Entry;
    let entries = chat(a, id2()).entries();
    entries
        .iter()
        .filter(|e| matches!(e, Entry::Tool(row) if row.name() == "tool"))
        .count()
}

// Spec (mcp-servers, A pending approval does not block an unasked call, A call
// that runs unasked is still visible): the server's level answers the ask with
// no prompt, whatever waits, and the call keeps its transcript row.
#[test]
fn an_unasked_user_tool_runs_with_no_prompt_and_keeps_its_row() {
    let (mut a, turn) = live();
    assert_eq!(announce(&mut a, turn, 1, run("cd x")), Vec::new());
    let shown = pending(&a);
    assert!(shown.is_some());
    assert_eq!(
        announce(&mut a, turn, 2, unasked_external()),
        vec![decision(turn, 2, Decision::Unprompted)]
    );
    assert_eq!(pending(&a), shown, "the waiting ask is untouched");
    assert_eq!(tool_rows(&a), 2, "both calls have a row");
}

// Spec (chat-guardrails, forced approval): restored personal data in a call
// for a network tool opens the prompt even where a server's level would let
// the call run, and the prompt says why.
#[test]
fn restored_data_makes_an_unasked_user_tool_prompt_and_says_so() {
    let (mut a, turn) = live();
    let restored = vec!["[EMAIL_1]".to_owned()];
    let effects = announce_restored(&mut a, (turn, 1), unasked_external(), restored);
    assert_eq!(effects, Vec::new());
    assert!(pending(&a).is_some());
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(
        prompt.why.as_deref(),
        Some("contains restored personal data: [EMAIL_1]")
    );
}

// The same for a command in a pane: no safe-command route runs it by itself.
#[test]
fn restored_data_keeps_a_command_in_a_pane_from_running_by_itself() {
    let (mut a, turn) = live();
    let restored = vec!["[EMAIL_1]".to_owned(), "[PHONE_1]".to_owned()];
    announce_restored(&mut a, (turn, 1), run("ls"), restored);
    assert!(pending(&a).is_some());
    let why = a.approval_prompt(id2()).unwrap().why.unwrap();
    assert!(
        why.contains("contains restored personal data: [EMAIL_1], [PHONE_1]"),
        "{why}"
    );
}

// Every network ask kind shows the restored names in its prompt (W1).
#[test]
fn every_network_ask_kind_shows_the_restored_line() {
    use crate::core::ai::tools::issue_draft::IssueDraft;
    use crate::core::menu::feedback::Kind;
    let exec = ApprovalAsk::Exec {
        program: "curl".into(),
        args: vec!["example.invalid".into()],
        cwd: ".".into(),
        script: None,
        timeout_secs: 60,
        cloud: false,
        earlier: None,
        unprotected: None,
        worker: None,
    };
    let draft = ApprovalAsk::IssueDraft(IssueDraft {
        kind: Kind::Idea,
        title: "a title".into(),
        description: "a body".into(),
    });
    for ask in [run("ls"), exec, unasked_external(), draft] {
        let (mut a, turn) = live();
        let restored = vec!["[EMAIL_1]".to_owned()];
        announce_restored(&mut a, (turn, 1), ask.clone(), restored);
        let why = a.approval_prompt(id2()).unwrap().why.unwrap_or_default();
        assert!(
            why.contains("contains restored personal data: [EMAIL_1]"),
            "{ask:?}: {why}"
        );
    }
}

// A GitHub block reason does not drop the restored line (W2).
#[test]
fn a_github_block_reason_keeps_the_restored_line() {
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).adopt_github_read(BlockWhy::Marker);
    announce_restored(&mut a, (turn, 1), run("ls"), vec!["[EMAIL_1]".to_owned()]);
    let why = a.approval_prompt(id2()).unwrap().why.unwrap();
    assert!(
        why.contains("contains restored personal data: [EMAIL_1]"),
        "{why}"
    );
}

// Spec (mcp-servers): tools turned off mid-turn deny before the level is
// read, and the call is still recorded.
#[test]
fn tools_turned_off_deny_an_unasked_call_before_its_level_is_read() {
    let (mut a, turn) = live();
    a.ai.set_tools_enabled(false);
    assert_eq!(
        announce(&mut a, turn, 1, unasked_external()),
        vec![decision(turn, 1, Decision::Denied("tools are off"))]
    );
    assert_eq!(pending(&a), None);
    assert_eq!(tool_rows(&a), 1);
}

// Spec (mcp-servers): a call of a turn that is over is denied the same way.
#[test]
fn a_finished_turn_denies_an_unasked_call_before_its_level_is_read() {
    let (mut a, turn) = live();
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    assert_eq!(
        announce(&mut a, turn, 1, unasked_external()),
        vec![decision(turn, 1, Decision::Denied("the turn is over"))]
    );
}

#[test]
fn a_user_tool_ask_shows_the_server_the_tool_and_the_arguments() {
    let (mut a, turn) = live();
    assert_eq!(
        announce(&mut a, turn, 1, external("fs", "write", "path=~/x")),
        Vec::new()
    );
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.contains("fs"), "{prompt:?}");
    assert_eq!(prompt.command, "fs write path=~/x");
    assert!(prompt.keys.contains("y call it"), "{prompt:?}");
    // A second server and tool give a different prompt.
    let (mut b, turn) = live();
    announce(&mut b, turn, 1, external("docs", "search", "q=cats"));
    assert_eq!(
        b.approval_prompt(id2()).unwrap().command,
        "docs search q=cats"
    );
}

#[test]
fn y_on_a_user_tool_answers_sent_and_n_denies_without_a_pty() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, external("fs", "write", "{}"));
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    announce(&mut a, turn, 2, external("fs", "write", "{}"));
    assert_eq!(
        a.update(key('n')),
        vec![decision(turn, 2, Decision::Denied("the user declined"))]
    );
}

fn search(pattern: &str, dir: &str) -> ApprovalAsk {
    ApprovalAsk::Search {
        pattern: pattern.into(),
        dir: dir.into(),
        reach: crate::core::ai::chat::approval::Reach::Other,
    }
}

// Spec (code-search, grep): the prompt shows the pattern and where it looks.
#[test]
fn a_search_ask_shows_the_pattern_and_the_path() {
    let (mut a, turn) = live();
    assert_eq!(
        announce(&mut a, turn, 1, search("fn main", ".")),
        Vec::new()
    );
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.command, "search fn main in .");
    assert!(prompt.keys.contains("y search"), "{prompt:?}");
    let (mut b, turn) = live();
    announce(&mut b, turn, 1, search("TODO", "src/core"));
    assert_eq!(
        b.approval_prompt(id2()).unwrap().command,
        "search TODO in src/core"
    );
}

#[test]
fn y_on_a_search_answers_sent_and_n_denies_and_auto_mode_still_asks() {
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(crate::core::ai::config::ApprovalMode::Ask);
    assert_eq!(announce(&mut a, turn, 1, search("x", ".")), Vec::new());
    assert_eq!(pending(&a).map(|(ask, _)| ask), Some(search("x", ".")));
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    announce(&mut a, turn, 2, search("y", "."));
    assert_eq!(
        a.update(key('n')),
        vec![decision(turn, 2, Decision::Denied("the user declined"))]
    );
}

// D18: the approval mode is for `run_in_pane` only; a user tool never types
// or approves by itself.
#[test]
fn a_user_tool_asks_for_y_even_in_auto_mode() {
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(crate::core::ai::config::ApprovalMode::Ask);
    assert_eq!(
        announce(&mut a, turn, 1, external("fs", "write", "{}")),
        Vec::new()
    );
    assert_eq!(
        pending(&a).map(|(ask, _)| ask),
        Some(external("fs", "write", "{}"))
    );
    assert_eq!(
        a.update(super::chat_live::ctrl('c')).first(),
        Some(&decision(turn, 1, Decision::Denied("cancelled")))
    );
}

// The chat's own tab decides the target, not the tab on screen.
#[test]
fn the_target_is_a_shell_of_the_chats_tab_not_the_active_one() {
    let mut a = launched(80, 25).with_ai(ollama());
    press(&mut a, "tn");
    let second_shell = a.focused();
    press(&mut a, "c");
    let chat_pane = a.focused();
    super::run_pane::answer(&mut a, chat_pane, "hello");
    a.update(key('q'));
    let turn = enter_turn(&mut a);
    press(&mut a, "gB");
    assert_ne!(a.focused(), chat_pane, "the other tab is on screen");
    a.update(AppEvent::Chat(
        chat_pane,
        turn,
        StreamEvent::ToolCall {
            id: CallId(1),
            name: "run_in_pane".into(),
            summary: "cd x".into(),
            approval: Some(Box::new(run("cd x"))),
            restored: Vec::new(),
            server: None,
        },
    ));
    let state = super::run_pane::chat(&a, chat_pane);
    assert!(state.approvals().pending().is_some());
    assert_eq!(state.run_target(), Some(second_shell));
}

#[test]
fn a_chat_whose_tab_has_no_shell_denies_a_run() {
    let mut a = launched(80, 25).with_ai(ollama());
    a.open_chat_tab(None);
    let chat_pane = a.focused();
    super::run_pane::answer(&mut a, chat_pane, "hello");
    a.update(key('q'));
    let turn = enter_turn(&mut a);
    let effects = a.update(AppEvent::Chat(
        chat_pane,
        turn,
        StreamEvent::ToolCall {
            id: CallId(1),
            name: "run_in_pane".into(),
            summary: "x".into(),
            approval: Some(Box::new(run("x"))),
            restored: Vec::new(),
            server: None,
        },
    ));
    assert_eq!(
        effects,
        vec![Effect::ToolDecision {
            pane: chat_pane,
            worker: None,
            turn,
            call: CallId(1),
            decision: Decision::Denied("there is no shell pane in this tab"),
        }]
    );
}

// 2e.4: the end of the session ------------------------------------------------

/// Like `live` for an app whose engine offers tools.
fn live_with_session() -> (App, u64) {
    NOW_MS.with(|n| n.set(0));
    let mut a = one_shell_and_a_chat("hello")
        .with_clock(mock_now)
        .with_tool_engines(&["ollama"]);
    a.cwd_readable = true;
    a.update(key('q'));
    let turn = enter_turn(&mut a);
    (a, turn)
}

#[test]
fn a_turn_of_a_verified_engine_carries_tools_and_the_origin() {
    let mut a = launched(80, 25)
        .with_ai(ollama())
        .with_tool_engines(&["ollama"]);
    press(&mut a, "c");
    super::run_pane::answer(&mut a, id2(), "hi");
    a.update(key('q'));
    let effects = a.update(plain(KeyCode::Enter));
    let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(
        request.tools,
        Tools::On {
            origin: chat(&a, id2()).origin_cwd().map(Path::to_path_buf),
            external: Default::default(),
            mcp: None,
        }
    );
}

/// Sends one turn from a chat whose engine offers tools, with `ai`.
fn families_of_a_turn(ai: AiConfig) -> FamilySet {
    families_of_a_turn_on(ai, &["ollama"])
}

/// Sends one turn from a chat, with `ai` and the engines verified for tools.
fn families_of_a_turn_on(ai: AiConfig, engines: &'static [&'static str]) -> FamilySet {
    let mut a = launched(80, 25).with_ai(ai).with_tool_engines(engines);
    press(&mut a, "c");
    super::run_pane::answer(&mut a, id2(), "hi");
    a.update(key('q'));
    let effects = a.update(plain(KeyCode::Enter));
    let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    request.families
}

#[test]
fn a_turn_offers_the_families_of_the_toggles() {
    let default = FamilySet::LEGACY.with(Family::IssueDraft);
    assert_eq!(families_of_a_turn(ollama()), default);
    let mut ai = ollama();
    ai.set_toggle(ToolToggle::Search, true);
    ai.set_toggle(ToolToggle::GitWrite, true);
    assert_eq!(
        families_of_a_turn(ai),
        default.with(Family::Search).with(Family::GitWrite)
    );
}

// Spec (config-menu, Toggle is saved): with the toggle on the next turn offers
// the GitHub family, and with it off again the set is the legacy one.
#[test]
fn the_github_toggle_adds_its_family_and_turning_it_off_removes_it() {
    let mut ai = ollama();
    ai.set_toggle(ToolToggle::Github, true);
    assert_eq!(
        families_of_a_turn(ai),
        FamilySet::LEGACY
            .with(Family::Github)
            .with(Family::IssueDraft)
    );
    let mut ai = ollama();
    ai.set_toggle(ToolToggle::Github, true);
    ai.set_toggle(ToolToggle::Github, false);
    assert_eq!(
        families_of_a_turn(ai),
        FamilySet::LEGACY.with(Family::IssueDraft)
    );
    // The master switch wins: no tools, no GitHub family.
    let mut ai = ollama();
    ai.set_toggle(ToolToggle::Github, true);
    assert_eq!(families_of_a_turn_on(ai, &[]), FamilySet::LEGACY);
}

#[test]
fn a_turn_without_tools_offers_no_coding_family() {
    let mut ai = ollama();
    ai.set_toggle(ToolToggle::Exec, true);
    assert_eq!(families_of_a_turn_on(ai, &[]), FamilySet::LEGACY);
}

#[test]
fn an_unverified_engine_or_tools_off_send_tools_off() {
    let (mut a, _) = live();
    a.update(AppEvent::Chat(id2(), 2, StreamEvent::Done(Finish::Stop)));
    a.update(key('q'));
    let effects = a.update(plain(KeyCode::Enter));
    let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(request.tools, Tools::Off);
}

// The runtime asks for reads of a blocked conversation on an Ollama `*-cloud`
// model from this bit; it is set only for a turn that offers tools.
#[test]
fn a_turn_tells_the_runtime_whether_the_conversation_read_github() {
    for (blocked, want) in [(false, false), (true, true)] {
        let mut a = launched(80, 25)
            .with_ai(ollama())
            .with_tool_engines(&["ollama"]);
        press(&mut a, "c");
        super::run_pane::answer(&mut a, id2(), "hi");
        if blocked {
            super::tool_run::chat_mut(&mut a).adopt_github_read(BlockWhy::Marker);
        }
        a.update(key('q'));
        let effects = a.update(plain(KeyCode::Enter));
        let [Effect::ChatSend { request, .. }] = effects.as_slice() else {
            panic!("{effects:?}")
        };
        assert_ne!(request.tools, Tools::Off);
        assert_eq!(request.github_read, want, "blocked {blocked}");
    }
}

#[test]
fn cancelling_a_turn_with_a_session_ends_the_session_too() {
    let (mut a, _turn) = live_with_session();
    assert_eq!(
        a.update(plain(KeyCode::Esc)),
        vec![Effect::ChatCancel(id2()), Effect::EndToolSession(id2())]
    );
    // Once ended, a second cancel has no session left to end.
    assert_eq!(a.update(plain(KeyCode::Esc)), vec![]);
}

#[test]
fn closing_a_chat_with_a_session_ends_it_with_the_cancel() {
    let (mut a, _turn) = live_with_session();
    press(&mut a, "wq");
    // The close is confirmed with `y`.
    let effects = a.update(key('y'));
    assert!(
        effects.contains(&Effect::ChatCancel(id2()))
            && effects.contains(&Effect::EndToolSession(id2())),
        "{effects:?}"
    );
}

#[test]
fn a_chat_that_never_had_a_session_emits_no_end() {
    let (mut a, _turn) = live();
    assert_eq!(
        a.update(plain(KeyCode::Esc)),
        vec![Effect::ChatCancel(id2())]
    );
}

// The two halves together: the host announces a call, the app shows it and
// answers on `y`, the answer reaches the call. What the model is told follows
// what really happened to the pane.
#[tokio::test]
async fn what_the_model_is_told_follows_what_happened_to_the_pane() {
    use crate::{
        core::ai::tools::{Call, Locality},
        runtime::tools::{Limits, Pending, ToolHost, TurnScope, Waits},
    };
    for full_screen in [false, true] {
        let (mut a, turn) = live();
        // The policy hook says no: `y` types, and the typed command answers.
        a.run_policy = RunPolicy { y_runs: false };
        let waits = Waits::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        let mut scope = TurnScope::new(tx, Locality::Cloud, PathBuf::from("/"));
        scope.approver = waits.approver(id2(), turn, Pending::new());
        let host = ToolHost::new(None, None, None, Limits::default());
        let call = tokio::spawn(host.dispatch(scope).call(Call::RunInPane {
            command: "cd x".into(),
        }));
        a.update(AppEvent::Chat(id2(), turn, rx.recv().await.unwrap()));
        // The app takes the pane while the question waits: one already there
        // at the ask moves the command elsewhere (#1131).
        if full_screen {
            shell_output(&mut a, b"\x1b[?1049h");
        }
        NOW_MS.with(|n| n.set(1_000));
        let effects = a.update(key('y'));
        let wrote = effects.iter().any(|e| matches!(e, Effect::WritePty(..)));
        for effect in effects {
            if let Effect::ToolDecision {
                pane,
                worker: None,
                turn,
                call,
                decision,
            } = effect
            {
                assert!(waits.decide(pane, turn, call, decision));
            }
        }
        let out = call.await.unwrap();
        let StreamEvent::ToolResult {
            status, summary, ..
        } = rx.recv().await.unwrap()
        else {
            panic!("no result row")
        };
        if full_screen {
            assert!(!wrote && out.is_error);
            assert_eq!(out.text, "denied: the pane runs a full-screen app");
            assert_eq!(
                (status, summary.as_str()),
                (ToolStatus::Denied, "the pane runs a full-screen app")
            );
        } else {
            assert!(wrote && !out.is_error && out.text.contains("typed"));
            assert_eq!(status, ToolStatus::Ok);
        }
    }
}

// -- the prompt must show everything `y` would approve ------------------------

const TOO_SMALL: &str = "Pane too small to show it all: enlarge it or press n";

fn resize(a: &mut App, cols: u16, rows: u16) {
    a.update(AppEvent::Resize { cols, rows });
}

/// About 190 characters: six rows in the chat pane at 80 columns split in two,
/// so the prompt needs eight rows and a short pane cannot show it.
fn long_path() -> String {
    format!("/home/u/{}", "d".repeat(180))
}

#[test]
fn y_is_ignored_when_the_path_cannot_be_shown_in_full_and_n_still_denies() {
    for deny in [key('n'), plain(KeyCode::Esc), super::chat_live::ctrl('c')] {
        let (mut a, turn) = live();
        // More than six rows of text: no pane is tall enough.
        announce(&mut a, turn, 1, read(&format!("/{}", "d".repeat(500))));
        assert_eq!(a.update(key('y')), vec![], "y approves nothing");
        assert_eq!(a.notice(), Some(TOO_SMALL));
        assert!(pending(&a).is_some(), "the prompt stays");
        let effects = a.update(deny);
        assert!(
            matches!(
                effects.first(),
                Some(Effect::ToolDecision {
                    decision: Decision::Denied(_),
                    ..
                })
            ),
            "{effects:?}"
        );
        assert_eq!(pending(&a), None);
    }
}

#[test]
fn a_short_pane_ignores_y_and_enlarging_it_enables_y_again() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, read(&long_path()));
    resize(&mut a, 80, 8);
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
    resize(&mut a, 80, 30);
    let_go();
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

#[test]
fn a_narrow_pane_with_a_path_of_100_characters_needs_height_for_it() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, read(&format!("/{}", "d".repeat(99))));
    resize(&mut a, 40, 6);
    assert_eq!(a.update(key('y')), vec![]);
    resize(&mut a, 40, 25);
    let_go();
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

#[test]
fn a_very_short_pane_never_approves() {
    for rows in [3, 4, 5] {
        let (mut a, turn) = live();
        announce(&mut a, turn, 1, run("echo a\necho b\necho c"));
        resize(&mut a, 80, rows);
        let effects = a.update(key('y'));
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::WritePty(..))),
            "{rows}: {effects:?}"
        );
        assert!(pending(&a).is_some(), "{rows}");
    }
}

#[test]
fn a_model_command_over_the_row_budget_is_never_typed() {
    let (mut a, turn) = live();
    let command = (1..=8)
        .map(|n| format!("echo {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    announce(&mut a, turn, 1, run(&command));
    shell_output(&mut a, b"\x1b[?2004h");
    assert_eq!(a.update(key('y')), vec![]);
    assert_eq!(a.notice(), Some(TOO_SMALL));
    assert!(pending(&a).is_some());
}

// Turning tools off mid-turn stops the tools at once: the session closes, so
// free tools stop too, not only the call that waits.
#[test]
fn turning_tools_off_ends_the_tool_session_once() {
    let (mut a, _turn) = live_with_session();
    a.ai.set_tools_enabled(false);
    assert_eq!(a.sync_tools(), vec![Effect::EndToolSession(id2())]);
    assert!(!chat(&a, id2()).tool_session());
    assert_eq!(a.sync_tools(), vec![], "nothing left to end");
}

#[test]
fn turning_tools_off_ends_the_session_after_denying_the_waiting_call() {
    let (mut a, turn) = live_with_session();
    announce(&mut a, turn, 1, run("cd x"));
    a.ai.set_tools_enabled(false);
    assert_eq!(
        a.sync_tools(),
        vec![
            decision(turn, 1, Decision::Denied("tools are off")),
            Effect::EndToolSession(id2())
        ]
    );
}

#[test]
fn turning_tools_on_or_a_chat_without_a_session_ends_nothing() {
    let (mut a, _) = live_with_session();
    assert_eq!(a.sync_tools(), vec![]);
    let (mut b, _) = live();
    b.ai.set_tools_enabled(false);
    assert_eq!(b.sync_tools(), vec![]);
}

// -- a key typed before the prompt appeared cannot answer it -------------------

mod guard {
    use super::*;
    use crate::core::ai::chat::approval::ASK_ARM_DELAY as ARM_DELAY;

    fn ms(d: std::time::Duration) -> u64 {
        u64::try_from(d.as_millis()).unwrap()
    }

    /// `live` with the injected clock at t = 0; the ask arrives at t = 0.
    fn asked(ask: ApprovalAsk) -> (App, u64) {
        NOW_MS.with(|n| n.set(0));
        let mut a = one_shell_and_a_chat("hello").with_clock(mock_now);
        a.update(key('q'));
        let turn = enter_turn(&mut a);
        announce_now(&mut a, turn, 1, ask);
        (a, turn)
    }

    #[test]
    fn keys_that_answer_do_nothing_until_the_prompt_is_armed() {
        for answer in [key('y'), key('n'), plain(KeyCode::Esc)] {
            let (mut a, _) = asked(run("cd x"));
            assert_eq!(at(&mut a, 0, answer.clone()), vec![]);
            assert_eq!(at(&mut a, ms(ARM_DELAY) - 1, answer), vec![]);
            assert!(pending(&a).is_some(), "still waiting");
        }
    }

    // A key held from before the prompt opened, sent as Presses, never
    // answers it once it arms.
    #[test]
    fn a_held_answer_key_never_answers_the_prompt() {
        for answer in [key('y'), key('n'), plain(KeyCode::Esc)] {
            let (mut a, _) = asked(run("cd x"));
            for ms in (0..=1_000).step_by(50) {
                assert_eq!(at(&mut a, ms, answer.clone()), vec![], "{answer:?} at {ms}");
            }
            assert!(pending(&a).is_some(), "still waiting");
        }
    }

    // Real OS auto-repeat: the first repeat comes after the initial delay
    // (X11 660 ms, KDE 600 ms), past the hold window, so it reads as a new
    // press; the prompt must not be armed by then (modal-input).
    #[test]
    fn a_key_held_with_the_os_repeat_delay_never_answers_the_prompt() {
        for (first, delay) in [(100, 660), (0, 600), (100, 501)] {
            for answer in [key('y'), key('n'), plain(KeyCode::Esc)] {
                let (mut a, _) = asked(run("cd x"));
                assert_eq!(at(&mut a, first, answer.clone()), vec![]);
                for ms in (first + delay..=1_500).step_by(25) {
                    let got = at(&mut a, ms, answer.clone());
                    assert_eq!(got, vec![], "{answer:?} at {ms} (delay {delay})");
                }
                assert!(pending(&a).is_some(), "still waiting");
            }
        }
    }

    #[test]
    fn a_held_p_cycles_the_target_once() {
        NOW_MS.with(|n| n.set(0));
        let mut a = launched(80, 25).with_ai(ollama()).with_clock(mock_now);
        press(&mut a, "wv");
        press(&mut a, "wh");
        press(&mut a, "c");
        let chat_id = a.focused();
        super::super::run_pane::answer(&mut a, chat_id, super::super::run_pane::BLOCK);
        press(&mut a, "e");
        let target = |a: &App| super::super::run_pane::chat(a, chat_id).run_target();
        let first = target(&a);
        at(&mut a, 0, key('p'));
        let cycled = target(&a);
        assert_ne!(cycled, first);
        for ms in [100, 200] {
            at(&mut a, ms, key('p'));
            assert_eq!(target(&a), cycled, "p at {ms}");
        }
    }

    #[test]
    fn a_y_after_the_delay_approves() {
        let sent = |turn| {
            vec![
                Effect::WritePty(PaneId::FIRST, b"cd x".to_vec()),
                decision(turn, 1, Decision::SentNotRun(POLICY_TYPED)),
            ]
        };
        let (mut a, turn) = asked(run("cd x"));
        a.run_policy = RunPolicy { y_runs: false };
        assert_eq!(at(&mut a, 10, key('y')), vec![]);
        // The same `y` held until the delay is still the hold: it never answers.
        for t in (260..ms(ARM_DELAY)).step_by(250).chain([ms(ARM_DELAY)]) {
            assert_eq!(at(&mut a, t, key('y')), vec![], "held at {t}");
        }
        assert_eq!(
            at(&mut a, ms(ARM_DELAY) + hold_ms() + 1, key('y')),
            sent(turn)
        );
        // A first press at exactly the delay approves.
        let (mut b, turn) = asked(run("cd x"));
        b.run_policy = RunPolicy { y_runs: false };
        assert_eq!(at(&mut b, ms(ARM_DELAY), key('y')), sent(turn));
    }

    #[test]
    fn a_read_is_guarded_the_same_way() {
        let (mut a, turn) = asked(read("/home/u/a.txt"));
        assert_eq!(at(&mut a, 5, key('y')), vec![]);
        for t in (255..ms(ARM_DELAY)).step_by(250).chain([ms(ARM_DELAY)]) {
            assert_eq!(at(&mut a, t, key('y')), vec![], "held at {t}");
        }
        assert_eq!(
            at(&mut a, ms(ARM_DELAY) + hold_ms() + 1, key('y')),
            vec![decision(turn, 1, Decision::Sent)]
        );
        let (mut b, turn) = asked(read("/home/u/a.txt"));
        assert_eq!(
            at(&mut b, ms(ARM_DELAY), key('y')),
            vec![decision(turn, 1, Decision::Sent)]
        );
    }

    #[test]
    fn ctrl_c_cancels_at_once() {
        let (mut a, turn) = asked(run("cd x"));
        let effects = at(&mut a, 0, super::super::chat_live::ctrl('c'));
        assert_eq!(
            effects,
            vec![
                decision(turn, 1, Decision::Denied("cancelled")),
                Effect::ChatCancel(id2())
            ]
        );
    }

    #[test]
    fn the_keys_line_is_dots_until_armed() {
        let (a, _) = asked(run("cd x"));
        assert!(!a.approval_prompt(id2()).unwrap().armed);
        NOW_MS.with(|n| n.set(ms(ARM_DELAY)));
        assert!(a.approval_prompt(id2()).unwrap().armed);
    }

    // A key the prompt does not take is never silent (visible-failure-notices).
    const ANSWER_FIRST: &str = "Answer the pending confirm first";
    const JUST_OPENED: &str = "Prompt just opened: answer again in a moment";

    #[test]
    fn an_answer_in_the_unarmed_window_is_ignored_with_a_notice_and_never_approves() {
        for answer in [key('y'), key('n'), plain(KeyCode::Esc)] {
            let (mut a, _) = asked(run("cd x"));
            assert_eq!(at(&mut a, 10, answer.clone()), vec![], "{answer:?}");
            assert_eq!(a.notice(), Some(JUST_OPENED), "{answer:?}");
            assert!(pending(&a).is_some(), "{answer:?} must not answer");
        }
    }

    #[test]
    fn a_key_the_prompt_does_not_take_says_to_answer_first_and_keeps_the_composer() {
        let (mut a, _) = asked(run("cd x"));
        at(&mut a, ms(ARM_DELAY), key('q'));
        for event in [
            key('a'),
            plain(KeyCode::Enter),
            plain(KeyCode::F(5)),
            AppEvent::Key(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL)),
        ] {
            assert_eq!(
                at(&mut a, ms(ARM_DELAY), event.clone()),
                vec![],
                "{event:?}"
            );
            assert_eq!(a.notice(), Some(ANSWER_FIRST), "{event:?}");
        }
        assert!(pending(&a).is_some());
        assert_eq!(chat(&a, id2()).composer().text(), "");
    }

    #[test]
    fn a_modifier_alone_and_a_repeat_stay_quiet() {
        use ratatui::crossterm::event::ModifierKeyCode;
        let (mut a, _) = asked(run("cd x"));
        let alone = plain(KeyCode::Modifier(ModifierKeyCode::LeftShift));
        assert_eq!(at(&mut a, ms(ARM_DELAY), alone), vec![]);
        assert_eq!(a.notice(), None);
        let held = super::super::chat_live::repeat(KeyCode::Char('a'), KeyModifiers::NONE);
        assert_eq!(at(&mut a, ms(ARM_DELAY), held), vec![]);
        assert_eq!(a.notice(), None);
    }

    #[test]
    fn the_keys_that_answer_still_answer_without_a_notice() {
        for (answer, text) in [
            (key('n'), "n"),
            (plain(KeyCode::Esc), "esc"),
            (key('y'), "y"),
        ] {
            let (mut a, _) = asked(run("cd x"));
            let effects = at(&mut a, ms(ARM_DELAY), answer);
            assert!(!effects.is_empty(), "{text}");
            assert_eq!(a.notice(), None, "{text}");
            assert!(pending(&a).is_none(), "{text}");
        }
    }

    #[test]
    fn a_paste_under_the_prompt_is_dropped_with_a_notice() {
        let (mut a, _) = asked(run("cd x"));
        assert_eq!(at(&mut a, 10, AppEvent::Paste("rm -rf".into())), vec![]);
        assert_eq!(a.notice(), Some(ANSWER_FIRST));
        assert!(pending(&a).is_some());
        assert_eq!(chat(&a, id2()).composer().text(), "");
    }

    #[test]
    fn a_paste_never_covers_a_notice_already_showing() {
        let (mut a, _) = asked(run("cd x"));
        a = a.with_notice(Some("llama-server ready".into()));
        at(&mut a, 10, AppEvent::Paste("x".into()));
        assert_eq!(a.notice(), Some("llama-server ready"));
    }

    // A call that waits for the user, a worker's too, is announced on the
    // turn's channel: the announcement stops the clock of the request, so no
    // time spent answering is ever on the wait line.
    #[test]
    fn the_announced_ask_stops_the_clock_of_the_wait_line() {
        use std::time::Duration;
        NOW_MS.with(|n| n.set(0));
        let mut a = one_shell_and_a_chat("hello").with_clock(mock_now);
        a.update(key('q'));
        let turn = enter_turn(&mut a);
        // The chat applies stream events on its own clock: hand it the mock's.
        NOW_MS.with(|n| n.set(10_000));
        let said = mock_now();
        a.focused_state_mut()
            .chat_mut()
            .unwrap()
            .apply_at(turn, StreamEvent::Slow, said);
        let waits = |a: &mut App, ms: u64| {
            NOW_MS.with(|n| n.set(ms));
            let now = mock_now();
            a.focused_state_mut().chat_mut().unwrap().wait_elapsed(now)
        };
        assert_eq!(waits(&mut a, 12_000), Some(Duration::from_secs(5)));
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolCall {
                id: CallId(9),
                name: "run_in_pane".into(),
                summary: "cd x".into(),
                approval: Some(Box::new(run("cd x"))),
                restored: Vec::new(),
                server: None,
            },
        ));
        assert!(pending(&a).is_some(), "the ask is shown");
        assert_eq!(waits(&mut a, 20_000), None, "no seconds under a prompt");
        at(&mut a, 30_000, AppEvent::AnimTick);
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolResult {
                id: CallId(9),
                status: ToolStatus::Ok,
                summary: "ok".into(),
                work: ToolStatus::Ok.into(),
            },
        ));
        assert_eq!(waits(&mut a, 50_000), None, "the old clock is gone");
    }

    // The confirm the user opens with `Prefix e` is theirs: no delay.
    #[test]
    fn the_users_own_confirm_answers_at_once() {
        NOW_MS.with(|n| n.set(0));
        let mut a = one_shell_and_a_chat(super::super::run_pane::BLOCK).with_clock(mock_now);
        at(
            &mut a,
            0,
            AppEvent::Key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL)),
        );
        at(&mut a, 0, key('e'));
        assert!(pending(&a).is_some());
        assert!(a.approval_prompt(id2()).unwrap().armed);
        let effects = at(&mut a, 0, key('y'));
        assert!(
            matches!(effects.as_slice(), [Effect::WritePty(..)]),
            "{effects:?}"
        );
    }
}

fn exec(program: &str, args: &[&str], cwd: &str) -> ApprovalAsk {
    ApprovalAsk::Exec {
        program: program.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.into(),
        script: None,
        timeout_secs: 120,
        cloud: false,
        earlier: None,
        unprotected: None,
        worker: None,
    }
}

// A line of the script block that lazarobox wrote is told apart from a script
// of the project, which cannot forge one.
#[test]
fn a_note_in_the_script_block_is_not_a_script_line() {
    use crate::core::ai::chat::approval::{NOTE_MARK, script_line};
    let (mut a, turn) = live();
    let mut ask = exec("npm", &["install"], ".");
    let forged = script_line(&format!("{NOTE_MARK}workspace"), "x");
    if let ApprovalAsk::Exec { script, .. } = &mut ask {
        *script = Some(format!("{NOTE_MARK}workspace: more runs\n{forged}"));
    }
    announce(&mut a, turn, 1, ask);
    let command = a.approval_prompt(id2()).unwrap().command;
    let lines: Vec<&str> = command.lines().skip(2).collect();
    assert_eq!(lines[0], "workspace: more runs");
    assert!(lines[1].starts_with("script "), "{}", lines[1]);
    assert!(!command.contains(NOTE_MARK));
}

// `y` answers a command only with all of its scripts on screen, and says what
// to do when they are not.
#[test]
fn y_waits_for_a_pane_that_holds_every_script() {
    let scripted = |cols, rows| {
        let (mut a, turn) = live();
        let mut ask = exec("npm", &["run", "build"], ".");
        if let ApprovalAsk::Exec { script, .. } = &mut ask {
            *script = Some(format!("build: {}", "x".repeat(2000)));
        }
        announce(&mut a, turn, 1, ask);
        for state in a.panes.values_mut() {
            state.size = PaneSize { cols, rows };
        }
        (a, turn)
    };
    let (mut a, _) = scripted(80, 24);
    assert_eq!(a.update(key('y')), Vec::new());
    assert_eq!(
        a.notice(),
        Some("Pane too small to show it all: enlarge it or press n")
    );
    let (mut a, turn) = scripted(120, 50);
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

// The line about what the system cannot protect is part of what `y` approves:
// with scripts shown whole, it too must be on screen.
#[test]
fn y_waits_for_a_pane_that_holds_the_scripts_and_the_containment_line() {
    let pressed = |unprotected_line: Option<String>, rows| {
        let (mut a, turn) = live();
        let mut ask = exec("npm", &["run", "build"], ".");
        if let ApprovalAsk::Exec {
            script,
            unprotected,
            ..
        } = &mut ask
        {
            *script = Some(format!("build: {}", "x".repeat(1500)));
            *unprotected = unprotected_line;
        }
        announce(&mut a, turn, 1, ask);
        for state in a.panes.values_mut() {
            state.size = PaneSize { cols: 80, rows };
        }
        a.update(key('y'))
            .contains(&decision(turn, 1, Decision::Sent))
    };
    let line = "this system does not allow the extra protections".repeat(20);
    let least = |unprotected: Option<String>| {
        (10..200)
            .find(|&rows| pressed(unprotected.clone(), rows))
            .expect("approvable")
    };
    // 20 copies of 48 characters are 12 more rows of 80 columns.
    assert!(least(Some(line)) >= least(None) + 12);
}

// The target of a prompt with a request queued behind it ends in the count, so
// it must not be what says that the scripts may take the whole pane.
#[test]
fn a_queued_command_does_not_cap_the_scripts_of_the_one_shown() {
    let scripted = |cols, rows| {
        let (mut a, turn) = live();
        let mut ask = exec("npm", &["run", "build"], ".");
        if let ApprovalAsk::Exec { script, .. } = &mut ask {
            *script = Some(format!("build: {}", "x".repeat(2000)));
        }
        announce(&mut a, turn, 1, ask);
        let mut queued = exec("npm", &["test"], ".");
        if let ApprovalAsk::Exec { worker, .. } = &mut queued {
            let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
            *worker = Some((key, "worker".into()));
        }
        super::tool_run::chat_mut(&mut a)
            .approvals_mut()
            .request_call(queued, turn, CallId(2), None)
            .unwrap();
        for state in a.panes.values_mut() {
            state.size = PaneSize { cols, rows };
        }
        let target = a.approval_prompt(id2()).unwrap().target;
        assert!(target.ends_with("(1 waiting)"), "{target}");
        (a, turn)
    };
    let (mut a, _) = scripted(80, 24);
    assert_eq!(a.update(key('y')), Vec::new());
    let (mut a, turn) = scripted(120, 50);
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

// Spec (command-runner, Approval on every command): a command asks for `y` in
// every mode, shows what will run and where, and nothing is typed.
#[test]
fn a_command_asks_for_y_in_auto_mode_and_shows_the_program_the_arguments_and_the_folder() {
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(crate::core::ai::config::ApprovalMode::Ask);
    let ask = exec("cargo", &["test", "-p", "x"], "crates/x");
    assert_eq!(announce(&mut a, turn, 1, ask.clone()), Vec::new());
    assert_eq!(pending(&a).map(|(ask, _)| ask), Some(ask));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.command, "cargo test -p x\nin crates/x");
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    announce(&mut a, turn, 2, exec("go", &["test"], "."));
    assert_eq!(
        a.update(key('n')),
        vec![decision(turn, 2, Decision::Denied("the user declined"))]
    );
}

fn shown(ask: ApprovalAsk) -> crate::core::ai::chat::approval::ApprovalPrompt {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, ask);
    a.approval_prompt(id2()).unwrap()
}

// A command line is shown byte for byte, never quoted, and it asks in every
// mode.
#[test]
fn a_shell_command_is_shown_as_it_is_with_its_folder_scripts_and_notices() {
    let line = "echo  'two  spaces' | wc -c && npm test";
    let ask = ApprovalAsk::Shell {
        command: line.into(),
        cwd: "my dir".into(),
        script: Some("test: vitest\n\u{1}package caches are this project's own".into()),
        timeout_secs: 30,
        cloud: true,
        earlier: None,
        unprotected: Some("sockets stay reachable".into()),
        effects: crate::core::ai::tools::shell::Effects {
            publishes: true,
            ..Default::default()
        },
        non_latin: true,
        unasked: None,
    };
    let prompt = shown(ask);
    assert_eq!(prompt.keys, "y run it · n deny");
    assert_eq!(
        prompt.command,
        format!("{line}\nin 'my dir'\nscript test: vitest\npackage caches are this project's own")
    );
    assert!(prompt.whole_command);
    let notice = prompt.notice.unwrap();
    for part in [
        "limit 30 s",
        "use the network",
        "provider",
        "sockets stay reachable",
    ] {
        assert!(notice.contains(part), "{part}: {notice}");
    }
}

// Spec (background-commands 6.1, 6.2): a command the host marked goes by
// itself in `run` only, and not once the conversation is blocked.
#[test]
fn a_marked_shell_command_is_answered_alone_in_run_mode_only() {
    use crate::core::ai::config::ApprovalMode;
    let marked = |unasked| ApprovalAsk::Shell {
        command: "cargo test".into(),
        cwd: ".".into(),
        script: None,
        timeout_secs: 30,
        cloud: false,
        earlier: None,
        unprotected: None,
        effects: Default::default(),
        non_latin: false,
        unasked,
    };
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    assert_eq!(
        announce(&mut a, turn, 1, marked(Some("it only reads"))),
        vec![decision(turn, 1, Decision::Unprompted)]
    );

    for (mode, unasked) in [
        (ApprovalMode::Ask, Some("it only reads")),
        (ApprovalMode::Run, None),
    ] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        assert_eq!(announce(&mut a, turn, 1, marked(unasked)), Vec::new());
        assert!(pending(&a).is_some(), "{mode:?} {unasked:?}");
    }
    let (mut a, turn) = live();
    let chat = super::tool_run::chat_mut(&mut a);
    chat.set_approval_mode(ApprovalMode::Run);
    chat.note_github_read();
    let asked = announce(&mut a, turn, 1, marked(Some("it only reads")));
    assert_eq!(asked, Vec::new());
    assert!(pending(&a).is_some(), "a block asks");
}

// `run_shell` has a limit of its own, a stop for a loop, and says so.
#[test]
fn shell_commands_go_alone_a_hundred_times_a_turn_and_then_ask_why() {
    use crate::core::ai::config::ApprovalMode;
    let free = || ApprovalAsk::Shell {
        command: "ls".into(),
        cwd: ".".into(),
        script: None,
        timeout_secs: 30,
        cloud: false,
        earlier: None,
        unprotected: None,
        effects: Default::default(),
        non_latin: false,
        unasked: Some("it only reads"),
    };
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    for call in 1..=100 {
        assert_eq!(
            announce(&mut a, turn, call, free()),
            vec![decision(turn, call, Decision::Unprompted)],
            "{call}"
        );
    }
    // None of them used up what `run_command` and the pane may do alone.
    assert_eq!(super::tool_run::chat_mut(&mut a).auto_typed(), 0);
    assert_eq!(announce(&mut a, turn, 101, free()), Vec::new());
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(
        prompt.why.as_deref(),
        Some("100 commands ran without asking in this turn; this one asks")
    );
    // The next turn counts from nothing.
    a.update(key('n'));
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    a.update(key('q'));
    let next = super::run_pane::enter_turn(&mut a);
    assert_eq!(
        announce(&mut a, next, 1, free()),
        vec![decision(next, 1, Decision::Unprompted)]
    );
}

// What is shown is what the program receives: an argument that is empty or has
// a space or a quote shows quoted, so two arguments never read as one.
#[test]
fn an_argument_with_a_space_a_quote_or_nothing_is_shown_quoted() {
    let ask = exec(
        "cargo",
        &["test", "--", "x y", "", "it's", "a\"b", "plain-1"],
        ".",
    );
    assert_eq!(
        shown(ask).command,
        "cargo test -- 'x y' '' 'it'\\''s' 'a\"b' plain-1\nin ."
    );
}

#[test]
fn a_folder_with_a_space_is_shown_quoted_too() {
    assert_eq!(
        shown(exec("go", &["test"], "my dir")).command,
        "go test\nin 'my dir'"
    );
}

#[test]
fn the_script_a_package_manager_will_run_is_shown_under_the_command() {
    let ask = ApprovalAsk::Exec {
        program: "npm".into(),
        args: vec!["run".into(), "build".into()],
        cwd: ".".into(),
        script: Some("prebuild: rm -rf dist\nbuild: tsc".into()),
        timeout_secs: 120,
        cloud: false,
        earlier: None,
        unprotected: None,
        worker: None,
    };
    assert_eq!(
        shown(ask).command,
        "npm run build\nin .\nscript prebuild: rm -rf dist\nscript build: tsc"
    );
}

// The folder is part of the text `fits` checks, so a pane too small to show it
// all does not let `y` through (it used to sit in a clipped head row).
#[test]
fn a_long_folder_is_checked_by_fits_and_not_clipped() {
    use crate::core::ai::chat::approval_rows::{Part, fits, parts};
    let cwd = format!("{}/deep", "d".repeat(150));
    let prompt = shown(exec("cargo", &["test"], &cwd));
    assert!(!fits(&prompt, 20, 12));
    assert!(fits(&prompt, 80, 12));
    let rows = parts(&prompt, 80, 12);
    assert!(
        rows.iter()
            .any(|row| matches!(row, Part::Command(t) if t.contains("deep"))),
        "{rows:?}"
    );
}

// Spec (command-runner, Approval on every command): the prompt shows the
// network and `.env` notice, whatever the approval mode.
#[test]
fn the_prompt_carries_the_notice_and_nothing_hides_it_from_fits() {
    use crate::core::ai::chat::approval_rows::{Part, fits, parts};
    let prompt = shown(exec("cargo", &["test"], "."));
    let notice = prompt
        .notice
        .clone()
        .expect("a command prompt has a notice");
    assert!(
        notice.contains(".env") && notice.contains("network is on"),
        "{notice}"
    );
    assert!(fits(&prompt, 100, 20));
    // A pane too short for the command AND the notice does not let `y` through.
    assert!(!fits(&prompt, 100, 5));
    let rows = parts(&prompt, 100, 20);
    assert!(
        rows.iter()
            .any(|row| matches!(row, Part::Notice(t) if t.contains(".env"))),
        "{rows:?}"
    );
}

// The notice is on screen whatever the approval mode: every mode asks.
#[test]
fn a_command_prompts_with_the_notice_in_every_approval_mode() {
    use crate::core::ai::config::ApprovalMode;
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        assert_eq!(
            announce(&mut a, turn, 1, exec("cargo", &["test"], ".")),
            Vec::new()
        );
        let prompt = a.approval_prompt(id2()).unwrap();
        let notice = prompt.notice.expect("a notice");
        assert!(notice.contains("network is on"), "{mode:?}: {notice}");
        assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    }
}

// The host caps the earlier-run line at 240 columns whatever the paths are
// (see `exec_tests`); a line of that size must leave the prompt answerable in
// a normal pane.
#[test]
fn a_prompt_with_a_capped_earlier_run_line_still_fits_a_normal_pane() {
    use crate::core::ai::chat::approval_rows::fits;
    let mut ask = exec("npm", &["install"], ".");
    if let ApprovalAsk::Exec { earlier, .. } = &mut ask {
        *earlier = Some("p".repeat(240));
    }
    let prompt = shown(ask);
    assert!(fits(&prompt, 100, 30), "{:?}", prompt.notice);
    assert!(fits(&prompt, 80, 30), "{:?}", prompt.notice);
}

#[test]
fn a_cloud_command_prompt_names_the_provider() {
    let mut ask = exec("cargo", &["test"], ".");
    if let ApprovalAsk::Exec { cloud, .. } = &mut ask {
        *cloud = true;
    }
    let notice = shown(ask).notice.unwrap();
    assert!(notice.contains("provider"), "{notice}");
}

#[test]
fn the_prompt_shows_the_timeout_of_the_run() {
    let mut ask = exec("go", &["test"], ".");
    if let ApprovalAsk::Exec { timeout_secs, .. } = &mut ask {
        *timeout_secs = 600;
    }
    assert!(shown(ask).notice.unwrap().contains("timeout 600 s"));
}

#[test]
fn an_argument_a_shell_would_read_is_shown_quoted() {
    for arg in [
        ";", "a|b", "a&b", "<x", "(x)", "*", "a?", "#c", "~", "{a,b}", "!x", "[a]", "a]", "^x",
    ] {
        let shown = shown(exec("cargo", &["test", arg], ".")).command;
        assert!(
            shown.starts_with(&format!("cargo test '{arg}'")),
            "{arg}: {shown}"
        );
    }
}

fn exec_row(a: &App) -> Option<String> {
    use crate::core::menu::Row;
    a.menu
        .as_ref()?
        .all_rows(&a.config)
        .into_iter()
        .find_map(|row| match row {
            Row::Item {
                label: "Exec",
                value: Some(value),
                ..
            } => Some(value.into_owned()),
            _ => None,
        })
}

fn menu_with_exec_on(jail: crate::core::ai::jail::JailSupport) -> App {
    use crate::core::ai::config::ToolToggle;
    let mut ai = crate::core::ai::config::AiConfig::default();
    ai.set_toggle(ToolToggle::Exec, true);
    let mut a = App::new(80, 25).with_ai(ai).with_jail(jail);
    a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Char(' '),
        KeyModifiers::CONTROL,
    )));
    a.update(key('m'));
    a
}

// Design D18: the menu row says what the refusal will say.
#[test]
fn the_exec_row_says_why_when_the_system_has_no_landlock_jail() {
    use crate::core::ai::jail::{Backend, JailOff, JailSupport};
    let landlock = JailSupport::Available {
        backend: Backend::Landlock,
        abi: 4,
    };
    assert_eq!(
        exec_row(&menu_with_exec_on(landlock)).as_deref(),
        Some("on")
    );
    for off in [
        JailSupport::Unavailable(JailOff::NoLandlock(2)),
        JailSupport::Unavailable(JailOff::NoBackend),
        JailSupport::Unavailable(JailOff::NotProbed),
    ] {
        assert_eq!(
            exec_row(&menu_with_exec_on(off)).as_deref(),
            Some("on · needs Linux sandbox"),
            "{off:?}"
        );
    }
}

// -- `run` mode: reads in the chat's root and searches go without a prompt ----

/// The two halves of a read or search together: a real host whose chat root
/// is `proj` under a temp HOME, and the app of `live`.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod root_reads {
    use super::*;
    use crate::core::ai::{
        chat::approval::UNSHOWABLE,
        config::ApprovalMode,
        tools::{
            Call, Locality,
            paths::REFUSED,
            registry::{Family, FamilySet},
            stage::StageKey,
        },
    };
    use crate::runtime::{
        mcp::Outcome,
        tools::{Limits, Pending, ToolHost, TurnScope, Waits},
    };

    /// A HOME with the chat's root `proj` in it: a file inside the root, one
    /// outside it, a link in the root that leads outside it, and two
    /// sensitive files (one in the root, one under `~/.ssh`).
    fn home() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        let root = home.join("proj");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        std::fs::write(root.join("src/notes.txt"), "inside the root\n").unwrap();
        std::fs::write(home.join("outside.txt"), "outside the root\n").unwrap();
        std::fs::write(root.join(".env"), "TOKEN=inside-secret\n").unwrap();
        std::fs::write(home.join(".ssh/id_rsa"), "ssh-secret\n").unwrap();
        std::os::unix::fs::symlink(home.join("outside.txt"), root.join("link.txt")).unwrap();
        (dir, home, root)
    }

    fn read(path: &str) -> Call {
        Call::ReadFile {
            path: path.into(),
            lines: None,
        }
    }

    fn grep(pattern: &str) -> Call {
        Call::Grep {
            pattern: pattern.into(),
            dir: None,
        }
    }

    /// One turn of a `locality` engine in a chat in `mode`, against a real
    /// host whose chat root is `proj`, with the write family on so an edit
    /// can stage.
    struct Lab {
        _dir: tempfile::TempDir,
        home: PathBuf,
        a: App,
        turn: u64,
        waits: std::sync::Arc<Waits>,
        rx: tokio::sync::mpsc::Receiver<StreamEvent>,
        dispatch: std::sync::Arc<dyn crate::runtime::mcp::Dispatch>,
    }

    fn lab(mode: ApprovalMode, locality: Locality) -> Lab {
        lab_in(mode, locality, |_, root| root.to_path_buf())
    }

    /// [`lab`] with the chat's root chosen from HOME and `proj`.
    fn lab_in(mode: ApprovalMode, locality: Locality, at: fn(&Path, &Path) -> PathBuf) -> Lab {
        let (dir, home, root) = home();
        let root = at(&home, &root);
        let (mut a, turn) = live();
        super::super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        let waits = Waits::new();
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        let mut scope = TurnScope::new(tx, locality, root);
        scope.approver = waits.approver(id2(), turn, Pending::new());
        scope.families = FamilySet::LEGACY.with(Family::Write);
        scope.stage_key = Some(StageKey::Pane(id2()));
        let host = ToolHost::new(Some(home.clone().into()), None, None, Limits::default());
        Lab {
            _dir: dir,
            home,
            a,
            turn,
            waits,
            rx,
            dispatch: host.dispatch(scope),
        }
    }

    impl Lab {
        /// Runs `call`: the host announces it, `between` runs, the app routes
        /// it, and a prompt the app opens is answered with `answer`. Returns
        /// the ask the prompt showed, if one opened, and what the model was
        /// told.
        async fn call(
            &mut self,
            call: Call,
            answer: char,
            between: impl FnOnce(&Path),
        ) -> (Option<ApprovalAsk>, Outcome) {
            let (a, turn) = (&mut self.a, self.turn);
            let task = tokio::spawn(self.dispatch.call(call));
            let announced = self.rx.recv().await.unwrap();
            assert!(matches!(announced, StreamEvent::ToolCall { .. }));
            between(&self.home);
            let mut effects = a.update(AppEvent::Chat(id2(), turn, announced));
            let prompted = pending(a).map(|(ask, _)| ask);
            if prompted.is_some() {
                assert!(!task.is_finished(), "nothing runs before the answer");
                NOW_MS.with(|n| n.set(n.get() + 1_000));
                effects.extend(a.update(key(answer)));
            }
            for effect in effects {
                if let Effect::ToolDecision {
                    pane,
                    worker: None,
                    turn,
                    call,
                    decision,
                } = effect
                {
                    assert!(self.waits.decide(pane, turn, call, decision));
                }
            }
            let out = task.await.unwrap();
            let result = self.rx.recv().await.unwrap();
            assert!(matches!(result, StreamEvent::ToolResult { .. }));
            a.update(AppEvent::Chat(id2(), turn, result));
            assert!(pending(a).is_none());
            (prompted, out)
        }
    }

    /// One call in a fresh turn, a prompt answered `n`.
    async fn drive(
        mode: ApprovalMode,
        locality: Locality,
        call: Call,
    ) -> (Option<ApprovalAsk>, Outcome) {
        lab(mode, locality).call(call, 'n', |_| {}).await
    }

    fn edit(path: &str) -> Call {
        Call::EditFile {
            path: path.into(),
            old: "inside".into(),
            new: "changed".into(),
        }
    }

    // S4 (a write asks): a read that `run` let go is not the user's `y`, so a
    // later edit of the same file still asks; in `ask`, the user's `y` on the
    // read still lets the edit go, as before.
    #[tokio::test]
    async fn a_read_run_mode_let_go_does_not_allow_a_later_edit() {
        let mut run = lab(ApprovalMode::Run, Locality::Cloud);
        let (prompted, out) = run.call(read("src/notes.txt"), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        assert!(out.text.contains("inside the root"), "{out:?}");
        let (prompted, out) = run.call(edit("src/notes.txt"), 'n', |_| {}).await;
        assert!(
            matches!(prompted, Some(ApprovalAsk::Read { .. })),
            "{prompted:?}"
        );
        assert_eq!(out.text, "denied: the user declined");

        let mut ask = lab(ApprovalMode::Ask, Locality::Cloud);
        let (prompted, out) = ask.call(read("src/notes.txt"), 'y', |_| {}).await;
        assert!(prompted.is_some());
        assert!(out.text.contains("inside the root"), "{out:?}");
        let (prompted, out) = ask.call(edit("src/notes.txt"), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        // Staging reads the disk through the safe write primitives, which
        // exist on Linux only (macOS refuses by design), so only Linux can
        // stage the edit once no prompt stands in the way.
        if cfg!(target_os = "linux") {
            assert!(!out.is_error, "{out:?}");
        }
    }

    // `ask` is unchanged for a local read outside the root whose path is too
    // long to show: it still runs free, with no prompt.
    #[tokio::test]
    async fn ask_mode_still_runs_a_local_read_outside_the_root_that_cannot_be_shown() {
        let name = format!("{}.txt", "a".repeat(130));
        let mut ask = lab(ApprovalMode::Ask, Locality::Local);
        std::fs::write(ask.home.join(&name), "a long name outside").unwrap();
        let (prompted, out) = ask.call(read(&format!("~/{name}")), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        assert!(!out.is_error, "{out:?}");
        assert!(out.text.contains("a long name outside"), "{out:?}");
    }

    // A file in the root swapped for a link to outside it between the ask and
    // the answer: the read `run` let go is judged again and reads nothing.
    #[tokio::test]
    async fn a_read_swapped_for_a_link_outside_the_root_after_the_ask_reads_nothing() {
        let mut run = lab(ApprovalMode::Run, Locality::Cloud);
        let (prompted, out) = run
            .call(read("src/notes.txt"), 'n', |home| {
                let file = home.join("proj/src/notes.txt");
                std::fs::remove_file(&file).unwrap();
                std::os::unix::fs::symlink(home.join("outside.txt"), &file).unwrap();
            })
            .await;
        assert_eq!(prompted, None);
        assert!(out.is_error, "{out:?}");
        assert_eq!(out.text, REFUSED);
    }

    // S2: a non-sensitive read inside the chat's root runs unasked in `run`,
    // on a cloud engine too, and its text reaches the model.
    #[tokio::test]
    async fn run_mode_reads_a_file_in_the_root_without_a_prompt() {
        for locality in [Locality::Cloud, Locality::Local] {
            for path in ["src/notes.txt", "~/proj/src/notes.txt"] {
                let (prompted, out) = drive(ApprovalMode::Run, locality, read(path)).await;
                assert_eq!(prompted, None, "{locality:?} {path}");
                assert!(!out.is_error, "{out:?}");
                assert!(out.text.contains("inside the root"), "{out:?}");
            }
        }
    }

    // S1 (grep tool): a search of the root runs unasked in `run`, on a cloud
    // engine too, and the matching lines reach the model.
    #[tokio::test]
    async fn run_mode_greps_the_root_without_a_prompt() {
        for locality in [Locality::Cloud, Locality::Local] {
            let (prompted, out) = drive(ApprovalMode::Run, locality, grep("inside the")).await;
            assert_eq!(prompted, None, "{locality:?}");
            assert!(!out.is_error, "{out:?}");
            assert!(
                out.text.contains("src/notes.txt:1:inside the root"),
                "{out:?}"
            );
        }
    }

    // S2: a non-sensitive read outside the root asks in `run`, on every
    // engine, and a link in the root that leads outside it is judged by where
    // it leads. Nothing is read before the answer, and `n` reads nothing.
    #[tokio::test]
    async fn run_mode_asks_before_a_read_outside_the_root() {
        for locality in [Locality::Cloud, Locality::Local] {
            for path in ["~/outside.txt", "../outside.txt", "link.txt"] {
                let (prompted, out) = drive(ApprovalMode::Run, locality, read(path)).await;
                assert!(
                    matches!(prompted, Some(ApprovalAsk::Read { .. })),
                    "{locality:?} {path}: {prompted:?}"
                );
                assert!(out.is_error, "{out:?}");
                assert_eq!(out.text, "denied: the user declined");
            }
        }
    }

    // S2 (Q2): a sensitive path is refused as before, in the root or not: no
    // prompt, nothing read, the same refusal text as any hidden path.
    #[tokio::test]
    async fn run_mode_refuses_a_sensitive_path_without_a_prompt() {
        for locality in [Locality::Cloud, Locality::Local] {
            for path in [".env", "~/.ssh/id_rsa"] {
                let (prompted, out) = drive(ApprovalMode::Run, locality, read(path)).await;
                assert_eq!(prompted, None, "{locality:?} {path}");
                assert!(out.is_error, "{out:?}");
                assert_eq!(out.text, REFUSED);
                assert!(!out.text.contains("secret"));
            }
        }
    }

    /// The two roots too broad to keep a read in: HOME and `/`.
    const BROAD: [fn(&Path, &Path) -> PathBuf; 2] =
        [|home, _| home.to_path_buf(), |_, _| PathBuf::from("/")];

    // S2 (L14): a chat whose root is HOME or `/` reads nothing on its own in
    // `run`: a non-sensitive read asks, and `n` reads nothing. A sensitive
    // path is still refused with no prompt. A local engine reads as in every
    // mode, with no prompt: nothing leaves the machine.
    #[tokio::test]
    async fn run_mode_asks_before_every_read_under_a_broad_root() {
        for at in BROAD {
            let mut lab = lab_in(ApprovalMode::Run, Locality::Cloud, at);
            let (prompted, out) = lab.call(read("~/proj/src/notes.txt"), 'n', |_| {}).await;
            assert!(
                matches!(prompted, Some(ApprovalAsk::Read { .. })),
                "{prompted:?}"
            );
            assert_eq!(out.text, "denied: the user declined");
            let (prompted, out) = lab.call(read("~/.ssh/id_rsa"), 'n', |_| {}).await;
            assert_eq!(prompted, None);
            assert_eq!(out.text, REFUSED);
            let mut local = lab_in(ApprovalMode::Run, Locality::Local, at);
            let (prompted, out) = local.call(read("~/proj/src/notes.txt"), 'n', |_| {}).await;
            assert_eq!(prompted, None);
            assert!(out.text.contains("inside the root"), "{out:?}");
        }
    }

    // S2 (L14): a search of a root that is HOME or `/` asks in `run`.
    #[tokio::test]
    async fn run_mode_asks_before_a_grep_under_a_broad_root() {
        for at in BROAD {
            let mut lab = lab_in(ApprovalMode::Run, Locality::Cloud, at);
            let (prompted, out) = lab.call(grep("inside the"), 'n', |_| {}).await;
            assert!(
                matches!(prompted, Some(ApprovalAsk::Search { .. })),
                "{prompted:?}"
            );
            assert_eq!(out.text, "denied: the user declined");
        }
    }

    // S2 (L14): a read the mode answers because its path was refused opens
    // nothing, even when the file appears before the read: under a root of
    // HOME it would otherwise read any file in HOME with no prompt.
    #[tokio::test]
    async fn run_mode_reads_nothing_of_a_refused_path_that_appears_before_the_read() {
        let mut lab = lab_in(ApprovalMode::Run, Locality::Cloud, |home, _| {
            home.to_path_buf()
        });
        let home = lab.home.clone();
        let late = home.join("late.txt");
        crate::runtime::tools::fs::hooks::before_read(&home, move || {
            std::fs::write(&late, "late content\n").unwrap();
        });
        let (prompted, out) = lab.call(read("~/late.txt"), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        assert!(out.is_error, "{out:?}");
        assert_eq!(out.text, REFUSED);
    }

    // A file in the root swapped for a link to outside it after every check
    // the host makes before the read, just before the read judges its path:
    // the read `run` let go is kept in the root by the read itself.
    #[tokio::test]
    async fn a_read_swapped_for_a_link_just_before_it_opens_reads_nothing() {
        let mut run = lab(ApprovalMode::Run, Locality::Cloud);
        let home = run.home.clone();
        crate::runtime::tools::fs::hooks::before_read(&home.join("proj"), move || {
            let file = home.join("proj/src/notes.txt");
            std::fs::remove_file(&file).unwrap();
            std::os::unix::fs::symlink(home.join("outside.txt"), &file).unwrap();
        });
        let (prompted, out) = run.call(read("src/notes.txt"), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        assert!(!out.text.contains("outside the root"), "{out:?}");
        assert_eq!(out.text, REFUSED);
    }

    // `run` denies a local read outside the root whose path cannot be shown:
    // no prompt may approve it, and nothing is read.
    #[tokio::test]
    async fn run_mode_denies_a_local_read_outside_the_root_that_cannot_be_shown() {
        let name = format!("{}.txt", "a".repeat(130));
        let mut run = lab(ApprovalMode::Run, Locality::Local);
        std::fs::write(run.home.join(&name), "a long name outside").unwrap();
        let (prompted, out) = run.call(read(&format!("~/{name}")), 'n', |_| {}).await;
        assert_eq!(prompted, None);
        assert!(out.is_error, "{out:?}");
        assert_eq!(out.text, format!("denied: {UNSHOWABLE}"));
    }

    // `ask` and `auto` are unchanged: a cloud read in the root and a cloud
    // search still prompt, and a local read outside the root still runs.
    #[tokio::test]
    async fn ask_and_auto_modes_keep_the_read_and_search_prompts() {
        let mode = ApprovalMode::Ask;
        let (prompted, _) = drive(mode, Locality::Cloud, read("src/notes.txt")).await;
        assert!(
            matches!(prompted, Some(ApprovalAsk::Read { .. })),
            "{mode:?}: {prompted:?}"
        );
        let (prompted, _) = drive(mode, Locality::Cloud, grep("inside the")).await;
        assert!(
            matches!(prompted, Some(ApprovalAsk::Search { .. })),
            "{mode:?}: {prompted:?}"
        );
        let (prompted, out) = drive(mode, Locality::Local, read("~/outside.txt")).await;
        assert_eq!(prompted, None, "{mode:?}");
        assert!(out.text.contains("outside the root"), "{out:?}");
    }
}

// Spec (git-tools, Read verbs): a git diff on a cloud engine waits for `y` in
// every mode and the prompt says what is sent.
#[test]
fn a_git_diff_prompts_in_every_approval_mode_and_shows_what_is_sent() {
    use crate::core::ai::config::ApprovalMode;
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        let ask = ApprovalAsk::GitDiff {
            staged: true,
            path: "src/a.rs".into(),
        };
        assert_eq!(announce(&mut a, turn, 1, ask.clone()), Vec::new());
        assert_eq!(pending(&a).map(|(ask, _)| ask), Some(ask));
        let prompt = a.approval_prompt(id2()).unwrap();
        assert_eq!(prompt.command, "git diff --staged src/a.rs", "{mode:?}");
        assert!(prompt.target.contains("engine"), "{mode:?}");
        assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    }
}

// Spec (git-tools, add): a one-line prompt with the paths, in every mode; `y`
// answers it once the prompt fits.
#[test]
fn a_git_add_prompts_in_every_approval_mode_with_the_paths_and_the_count() {
    use crate::core::ai::config::ApprovalMode;
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        let ask = ApprovalAsk::GitAdd {
            paths: "src/a.rs b.rs".into(),
            files: Some(2),
            worker: None,
            listing: None,
            folder: None,
        };
        assert_eq!(announce(&mut a, turn, 1, ask.clone()), Vec::new());
        assert_eq!(pending(&a).map(|(ask, _)| ask), Some(ask));
        let prompt = a.approval_prompt(id2()).unwrap();
        assert_eq!(
            prompt.command, "git add src/a.rs b.rs (2 files)",
            "{mode:?}"
        );
        assert!(prompt.target.contains("index"), "{mode:?}");
        assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    }
}

// #986: a worker's add names the worker above the paths, in every approval
// mode, and its `y` is addressed to that worker's session.
#[test]
fn a_workers_git_add_names_the_worker_and_its_y_goes_to_its_session() {
    use crate::core::ai::config::ApprovalMode;
    let ask = ApprovalAsk::GitAdd {
        paths: "src/a.rs".into(),
        files: Some(1),
        worker: Some((
            crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
            "2/3 review ollama>llama3:8b".into(),
        )),
        listing: None,
        folder: None,
    };
    let chat_prompt = shown(ApprovalAsk::GitAdd {
        paths: "src/a.rs".into(),
        files: Some(1),
        worker: None,
        listing: None,
        folder: None,
    });
    assert_eq!(chat_prompt.target, "stage files in your repository's index");
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        assert_eq!(announce(&mut a, turn, 1, ask.clone()), Vec::new());
        assert_eq!(pending(&a).map(|(ask, _)| ask), Some(ask.clone()));
        let prompt = a.approval_prompt(id2()).unwrap();
        assert_eq!(
            prompt.target,
            "worker 2/3 review ollama>llama3:8b: stage files in your repository's index"
        );
        assert_eq!(prompt.command, chat_prompt.command);
        assert_eq!(
            a.update(key('y')),
            vec![worker_decision(turn, 1, Decision::Sent)]
        );
    }
}

/// The ask of `git_fetch` of `main` from a public host (#973).
pub(super) fn remote_ask(
    worker: Option<(crate::core::ai::orchestra::WorkerKey, String)>,
) -> ApprovalAsk {
    remote_ask_of(crate::core::ai::tools::git::remote::RemoteOp::Fetch, worker)
}

/// The ask of a remote verb of `op` on `main`; a push carries its commit.
pub(super) fn remote_ask_of(
    op: crate::core::ai::tools::git::remote::RemoteOp,
    worker: Option<(crate::core::ai::orchestra::WorkerKey, String)>,
) -> ApprovalAsk {
    use crate::core::ai::{chat::remote_ask::RemoteAsk, tools::git::remote::url::check_url};
    let url = check_url("https://github.com/o/r.git").unwrap();
    let mut ask = RemoteAsk::new(op, &url, "main").unwrap();
    ask.worker = worker;
    ApprovalAsk::GitRemote(std::sync::Arc::new(ask))
}

// #973 (git-remote, Ask every time): every fetch asks again, in every approval
// mode, with the host first and the whole URL; only `y` answers, once.
#[test]
fn each_fetch_asks_again_in_run_mode() {
    use crate::core::ai::config::ApprovalMode;
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        for call in [1, 2] {
            assert_eq!(announce(&mut a, turn, call, remote_ask(None)), Vec::new());
            assert_eq!(pending(&a).map(|(ask, _)| ask), Some(remote_ask(None)));
            let prompt = a.approval_prompt(id2()).unwrap();
            assert!(
                prompt
                    .target
                    .starts_with("fetch origin/main from github.com")
            );
            assert_eq!(prompt.command, "https://github.com/o/r.git", "{mode:?}");
            assert_eq!(
                a.update(key('y')),
                vec![decision(turn, call, Decision::Sent)],
                "{mode:?} call {call}"
            );
        }
    }
}

// #973: `n` and Esc deny and nothing else runs.
#[test]
fn denied_paths_run_nothing() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, remote_ask(None));
    assert_eq!(
        a.update(key('n')),
        vec![decision(turn, 1, Decision::Denied("the user declined"))]
    );
    announce(&mut a, turn, 2, remote_ask(None));
    assert_eq!(
        a.update(super::chat_live::ctrl('c')).first(),
        Some(&decision(turn, 2, Decision::Denied("cancelled")))
    );
}

// #973: a key that is not an unmodified `y` never approves, and changing the
// approval mode with the question open leaves it pending.
#[test]
fn mode_toggle_does_not_answer() {
    use crate::core::ai::config::ApprovalMode;
    let (mut a, turn) = live();
    super::tool_run::chat_mut(&mut a).set_approval_mode(ApprovalMode::Ask);
    announce(&mut a, turn, 1, remote_ask(None));
    super::tool_run::chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    assert_eq!(pending(&a).map(|(ask, _)| ask), Some(remote_ask(None)));
    assert_eq!(a.update(super::chat_live::ctrl('y')), Vec::new());
    assert_eq!(pending(&a).map(|(ask, _)| ask), Some(remote_ask(None)));
}

// #973: only an unmodified lowercase `y` approves a remote ask.
#[test]
fn only_plain_y_approves() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, remote_ask(None));
    for other in [
        key('Y'),
        key(' '),
        key('a'),
        plain(KeyCode::Enter),
        super::chat_live::ctrl('y'),
    ] {
        assert_eq!(a.update(other.clone()), Vec::new(), "{other:?}");
        assert_eq!(pending(&a).map(|(ask, _)| ask), Some(remote_ask(None)));
    }
    assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
}

// #973: a `y` that is held (auto-repeat) never approves a remote ask.
#[test]
fn held_y_never() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, remote_ask(None));
    let held = super::chat_live::repeat(KeyCode::Char('y'), KeyModifiers::NONE);
    for _ in 0..5 {
        assert_eq!(a.update(held.clone()), Vec::new());
    }
    assert_eq!(pending(&a).map(|(ask, _)| ask), Some(remote_ask(None)));
}

fn github_ask(ollama_cloud: bool) -> ApprovalAsk {
    ApprovalAsk::GithubRead {
        repo: "o/r".into(),
        what: "gh_pr_view #7".into(),
        ollama_cloud,
    }
}

// Spec (github-tools, Cloud consent, Auto and run do not answer): every mode
// prompts, the prompt names the repository and the engine, and only an
// unmodified lowercase `y` accepts.
#[test]
fn a_github_read_prompts_in_every_mode_and_only_a_lowercase_y_accepts() {
    use crate::core::ai::config::ApprovalMode;
    for (mode, ollama_cloud, engine) in [
        (ApprovalMode::Ask, false, "the engine"),
        (ApprovalMode::Run, true, "an Ollama cloud model"),
    ] {
        let (mut a, turn) = live();
        super::tool_run::chat_mut(&mut a).set_approval_mode(mode);
        let ask = github_ask(ollama_cloud);
        assert_eq!(announce(&mut a, turn, 1, ask.clone()), Vec::new());
        assert_eq!(pending(&a).map(|(ask, _)| ask), Some(ask));
        let prompt = a.approval_prompt(id2()).unwrap();
        assert_eq!(
            prompt.target,
            format!("send to {engine}: GitHub text of o/r")
        );
        assert_eq!(prompt.command, "gh_pr_view #7");
        // The text is sent to the provider: the wording says "send".
        assert_eq!(prompt.keys, crate::core::ai::chat::approval::PANES_KEYS);
        for other in [key('Y'), plain(KeyCode::Enter), key(' '), key('a')] {
            assert_eq!(a.update(other), vec![], "{mode:?}: only y accepts");
            assert!(pending(&a).is_some());
        }
        assert_eq!(a.update(key('y')), vec![decision(turn, 1, Decision::Sent)]);
    }
}

// The host fills the repository in before the prompt is drawn; an empty one
// would show "GitHub text of " and no name. Debug builds refuse it.
#[test]
#[cfg(debug_assertions)]
#[should_panic(expected = "repository")]
fn a_github_prompt_with_an_empty_repository_is_refused_in_debug() {
    let (mut a, turn) = live();
    let ask = ApprovalAsk::GithubRead {
        repo: String::new(),
        what: "gh_pr_view #7".into(),
        ollama_cloud: false,
    };
    announce(&mut a, turn, 1, ask);
    let _ = a.approval_prompt(id2());
}

// Spec (Declined consent): `n`, Esc, a cancel and the end of the call all end
// as denied or gone, and the next ask is not blocked by the old one.
#[test]
fn a_declined_github_read_is_denied_and_frees_the_chat() {
    for decline in [key('n'), plain(KeyCode::Esc)] {
        let (mut a, turn) = live();
        announce(&mut a, turn, 1, github_ask(false));
        assert_eq!(
            a.update(decline),
            vec![decision(turn, 1, Decision::Denied("the user declined"))]
        );
        assert_eq!(pending(&a), None);
    }
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, github_ask(false));
    let effects = a.update(super::chat_live::ctrl('c'));
    assert_eq!(
        effects,
        vec![
            decision(turn, 1, Decision::Denied("cancelled")),
            Effect::ChatCancel(id2())
        ]
    );
    assert_eq!(pending(&a), None);
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, github_ask(false));
    result(&mut a, turn, 1, ToolStatus::Denied);
    assert_eq!(pending(&a), None);
}

// One pending approval per chat: no mode answers the consent, and a second
// ask is refused while it waits.
#[test]
fn a_pending_github_consent_refuses_a_second_ask() {
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, github_ask(false));
    assert_eq!(
        announce(&mut a, turn, 2, read("/home/u/x")),
        vec![decision(turn, 2, Decision::Denied(ANOTHER_PENDING))]
    );
    assert!(matches!(
        pending(&a).map(|(ask, _)| ask),
        Some(ApprovalAsk::GithubRead { .. })
    ));
}

/// `cargo test` asked by `worker` of run 1, one of three `code` workers on
/// `ollama>llama3:8b`. The scenario names the `simple` kind, which comes
/// with W8a: `code` stands in for it until then.
fn worker_exec(worker: u32) -> ApprovalAsk {
    let ApprovalAsk::Exec {
        program,
        args,
        cwd,
        script,
        timeout_secs,
        cloud,
        earlier,
        ..
    } = exec("cargo", &["test"], ".")
    else {
        unreachable!()
    };
    ApprovalAsk::Exec {
        unprotected: None,
        program,
        args,
        cwd,
        script,
        timeout_secs,
        cloud,
        earlier,
        worker: Some((
            crate::core::ai::orchestra::WorkerKey::for_test(1, worker),
            format!("{worker}/3 code ollama>llama3:8b"),
        )),
    }
}

// Spec (agent-orchestrator, "Command asks with the worker label [W6]"): no
// approval mode answers a worker's command ask, `run` included: the user does.
#[test]
fn no_approval_mode_answers_a_workers_command_ask() {
    use crate::core::ai::{chat::approval::answers_itself, config::ApprovalMode};
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        for blocked in [false, true] {
            assert_eq!(
                answers_itself(&worker_exec(2), mode, blocked, &[]),
                None,
                "{mode:?} {blocked}"
            );
        }
    }
}

// GUARD (D19): a chat's own command ask is drawn exactly as before.
#[test]
fn a_chat_command_ask_has_no_worker_line() {
    let prompt = shown(exec("cargo", &["test"], "."));
    assert_eq!(prompt.target, "run a command in the sandbox");
    assert_eq!(prompt.command, "cargo test\nin .");
    assert_eq!(
        prompt.notice.as_deref(),
        Some(
            crate::core::ai::chat::approval::exec_notice(
                "cargo",
                &["test".into()],
                120,
                false,
                None
            )
            .as_str()
        )
    );
}

// Spec (chat-pane, Ask shows the label; command-runner, Worker command
// carries the label): the prompt of a worker's command names the worker above
// the program, the arguments and the folder, and keeps the notice.
#[test]
fn a_worker_command_ask_shows_its_label_above_the_command() {
    use ratatui::{Terminal, backend::TestBackend};
    let chat = shown(exec("cargo", &["test"], "."));
    let prompt = shown(worker_exec(2));
    assert_eq!(
        prompt.target,
        "worker 2/3 code ollama>llama3:8b: run a command in the sandbox"
    );
    assert_eq!(prompt.command, chat.command);
    assert_eq!(prompt.notice, chat.notice);
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_exec(2));
    let theme = crate::ui::theme::LazaroboxTheme::default();
    let mut terminal = Terminal::new(TestBackend::new(80, 25)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, &a, &theme))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    let screen = (0..buf.area.height)
        .map(|y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        screen.contains("worker 2/3 code ollama>llama3:8b"),
        "{screen}"
    );
    assert!(screen.contains("network is on"), "{screen}");
    insta::assert_snapshot!("worker_exec_prompt_80x25", screen);
}

// Spec (chat-pane, Command ask reaches its own worker; command-runner, Worker
// answer stays with the worker): `y` on worker 1's command and `n` on worker
// 2's each reach only their own worker's session.
#[test]
fn two_workers_command_asks_are_answered_each_in_its_own_session() {
    let (mut a, turn) = live();
    assert!(announce(&mut a, turn, 1, worker_exec(1)).is_empty());
    assert!(announce(&mut a, turn, 2, worker_exec(2)).is_empty());
    let first = a.approval_prompt(id2()).unwrap();
    assert!(first.target.contains("worker 1/3 code"), "{first:?}");
    assert!(first.target.contains("1 waiting"), "{first:?}");
    assert_eq!(
        a.update(key('y')),
        vec![Effect::ToolDecision {
            pane: id2(),
            worker: Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 1)),
            turn,
            call: CallId(1),
            decision: Decision::Sent,
        }]
    );
    let second = a.approval_prompt(id2()).unwrap();
    assert!(second.target.contains("worker 2/3 code"), "{second:?}");
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert_eq!(
        a.update(key('n')),
        vec![Effect::ToolDecision {
            pane: id2(),
            worker: Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 2)),
            turn,
            call: CallId(2),
            decision: Decision::Denied("the user declined"),
        }]
    );
    assert_eq!(pending(&a), None);
}

// Spec (chat-pane, Worker asks are labelled and queued): cancelling a worker
// withdraws its queued command ask; the other worker's shown ask stays.
#[test]
fn cancelling_a_worker_withdraws_its_queued_command_ask_only() {
    use crate::core::ai::orchestra::worker::WorkerStatus;
    let (mut a, turn) = live();
    announce(&mut a, turn, 1, worker_exec(1));
    announce(&mut a, turn, 2, worker_exec(2));
    let armed = chat(&a, id2()).armed_at();
    worker_over(&mut a, 2, WorkerStatus::Cancelled);
    assert_eq!(chat(&a, id2()).approvals().waiting(), 0);
    let shown = a.approval_prompt(id2()).unwrap();
    assert!(shown.target.contains("worker 1/3 code"), "{shown:?}");
    assert_eq!(chat(&a, id2()).armed_at(), armed);
    worker_over(&mut a, 1, WorkerStatus::Cancelled);
    assert_eq!(pending(&a), None);
}
