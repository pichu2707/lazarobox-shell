//! Run auto-apply of a chat pane (chat-write-grant, PR1): the route of a
//! batch ask while it is held, what the call's result does to it, how it
//! ends, and that nothing but a user key could give it. The key itself (`a`)
//! is PR2; here the grant is set through the state method that key calls.

use std::path::PathBuf;

use super::exec_grant_end::save_toggle;
use super::github_grant::{finish, tools_app};
use super::tool_approval::{announce_now, chat, decision, live, pending, result};
use super::write_grant::lines;
use super::*;
use crate::app::tool::DECLINED;
use crate::core::ai::chat::{
    approval::{ANOTHER_PENDING, ApprovalAsk},
    auto_apply::AutoApply,
    engine::{CallId, Decision, Finish, ToolStatus},
    review::{BatchReview, ReviewDoc},
    review_view::testing::{coarse_of, numbered, review_of},
};
use crate::core::ai::{config::ApprovalMode, config::ToolToggle, orchestra::RunId};

/// Draws the app as the event loop does, then lets the review take the rows.
fn paint(a: &mut App) {
    let theme = crate::ui::theme::LazaroboxTheme::default();
    let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 25)).unwrap();
    terminal
        .draw(|frame| crate::ui::render(frame, a, &theme))
        .unwrap();
    a.frame_drawn();
}

fn chat_mut(a: &mut App) -> &mut ChatState {
    a.panes
        .get_mut(&id2())
        .and_then(PaneState::chat_mut)
        .unwrap()
}

fn state(a: &App) -> AutoApply {
    chat(a, id2()).auto_apply()
}

/// Makes the chat hold auto-apply as after the result of the first `a`.
fn hold_in(a: &mut App, turn: u64) {
    let c = chat_mut(a);
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(turn, CallId(1));
    c.auto_apply_over(turn, CallId(1), ToolStatus::Ok, "applied");
    assert_eq!(c.auto_apply(), AutoApply::On);
}

/// A chat in `run` mode with a turn in flight, holding auto-apply.
fn holding() -> (App, u64) {
    let (mut a, turn) = live();
    hold_in(&mut a, turn);
    (a, turn)
}

fn plain() -> ApprovalAsk {
    ApprovalAsk::Batch(review_of(&[("a.txt", "x\n", false)]))
}

fn off_lines(a: &App) -> Vec<String> {
    lines(a)
        .into_iter()
        .filter(|l| l.starts_with("Auto-apply is "))
        .collect()
}

fn count(a: &App, line: &str) -> usize {
    lines(a).iter().filter(|l| *l == line).count()
}

fn applied_lines(a: &App) -> Vec<String> {
    lines(a)
        .into_iter()
        .filter(|l| l.starts_with("applied without review: "))
        .collect()
}

// ---- 1.6 and 1.7: the route of a batch ask ---------------------------------

#[test]
fn a_plain_batch_applies_without_a_review_and_shows_its_line() {
    let (mut a, turn) = holding();
    let effects = announce_now(&mut a, turn, 2, plain());
    assert_eq!(effects, vec![decision(turn, 2, Decision::Standing)]);
    assert_eq!(pending(&a), None);
    assert!(chat(&a, id2()).approvals().review().is_none());
    assert_eq!(chat(&a, id2()).inflight().map(|f| f.call), Some(CallId(2)));
    result(&mut a, turn, 2, ToolStatus::Ok);
    assert_eq!(state(&a), AutoApply::On);
    assert!(chat(&a, id2()).inflight().is_none());
    assert_eq!(
        applied_lines(&a),
        ["applied without review: /home/u/proj/a.txt (create +1 -0)"]
    );
    // Still held: the next batch applies too.
    let again = announce_now(&mut a, turn, 3, plain());
    assert_eq!(again, vec![decision(turn, 3, Decision::Standing)]);
}

// 1.12: the chat line of a big batch names ten paths and counts the rest; the
// kept document still has every entry.
#[test]
fn the_chat_line_of_a_big_batch_names_ten_paths_then_the_rest() {
    for (n, rest) in [(10, None), (11, Some(1)), (50, Some(40))] {
        let (mut a, turn) = holding();
        let owned: Vec<String> = (0..n).map(|i| format!("f{i}.txt")).collect();
        let rows: Vec<(&str, &str, bool)> =
            owned.iter().map(|p| (p.as_str(), "x\n", false)).collect();
        announce_now(&mut a, turn, 2, ApprovalAsk::Batch(review_of(&rows)));
        assert_eq!(
            chat(&a, id2())
                .inflight()
                .map(|f| f.review.doc().entries().len()),
            Some(n)
        );
        result(&mut a, turn, 2, ToolStatus::Ok);
        let [line] = applied_lines(&a).try_into().expect("one applied line");
        assert_eq!(line.matches("(create +1 -0)").count(), 10, "{n}");
        assert_eq!(
            line.ends_with(&format!(", +{} more", rest.unwrap_or(0))),
            rest.is_some(),
            "{n}: {line}"
        );
    }
}

fn unreviewable() -> std::sync::Arc<BatchReview> {
    review_of(&[("long.txt", &"x\n".repeat(3000), false)])
}

fn worker_batch() -> std::sync::Arc<BatchReview> {
    use crate::core::ai::tools::stage::{Batch, BatchId, StageKey};
    let empty = Batch::new(BatchId {
        key: StageKey::Pane(PaneId::for_test(3)),
        generation: 1,
    });
    std::sync::Arc::new(BatchReview::labelled(
        ReviewDoc::build(&empty),
        "1/1 review".into(),
        crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
    ))
}

// Each ends in the review and no answer: nothing is written.
#[test]
fn these_batches_still_open_the_review_and_the_grant_stays_held() {
    let rows: [(&str, std::sync::Arc<BatchReview>); 5] = [
        ("build row", review_of(&[("build.rs", "x\n", true)])),
        (
            "env template",
            review_of(&[(".env.example", "K=\n", false)]),
        ),
        ("coarse row", coarse_of()),
        ("not reviewable", unreviewable()),
        ("worker batch", worker_batch()),
    ];
    for (what, review) in rows {
        let (mut a, turn) = holding();
        let effects = announce_now(&mut a, turn, 2, ApprovalAsk::Batch(review));
        assert_eq!(effects, vec![], "{what}");
        assert!(pending(&a).is_some(), "{what}");
        assert!(chat(&a, id2()).approvals().review().is_some(), "{what}");
        assert!(chat(&a, id2()).inflight().is_none(), "{what}");
        assert_eq!(state(&a), AutoApply::On, "{what}");
    }
}

// 1.10 (decision A): a template reaches the disk only through the user's
// review; the grant stays held and the next batch without such a row applies.
#[test]
fn an_env_template_batch_waits_for_the_user_and_the_next_plain_one_applies() {
    let (mut a, turn) = holding();
    let template = ApprovalAsk::Batch(review_of(&[(".env.example", "K=\n", false)]));
    assert_eq!(announce_now(&mut a, turn, 2, template), vec![]);
    assert!(chat(&a, id2()).approvals().review().is_some());
    assert_eq!(state(&a), AutoApply::On, "the grant is still held");
    paint(&mut a);
    // The user rejects it; the next batch applies without a review.
    assert_eq!(
        at(&mut a, 10_000, key('n')),
        vec![decision(turn, 2, Decision::Denied(DECLINED))]
    );
    assert_eq!(
        announce_now(&mut a, turn, 3, plain()),
        vec![decision(turn, 3, Decision::Standing)]
    );
}

// The ask of `write_file` over a template that exists is an ask of its own:
// it opens no review, and a batch that comes while it waits is refused.
#[test]
fn the_ask_over_an_existing_template_is_no_review_and_stands_in_for_none() {
    let (mut a, turn) = holding();
    assert_eq!(
        announce_now(&mut a, turn, 2, ApprovalAsk::read("/etc/.env.example")),
        vec![]
    );
    assert!(pending(&a).is_some());
    assert!(chat(&a, id2()).approvals().review().is_none());
    let template = ApprovalAsk::Batch(review_of(&[(".env.example", "K=\n", false)]));
    assert_eq!(
        announce_now(&mut a, turn, 3, template),
        vec![decision(turn, 3, Decision::Denied(ANOTHER_PENDING))]
    );
    assert_eq!(state(&a), AutoApply::On);
}

#[test]
fn the_state_of_the_chat_decides_which_batch_opens_the_review() {
    type Setup = fn(&mut ChatState);
    let rows: [(&str, Setup); 4] = [
        ("GitHub text read", |c| {
            c.note_github_read();
        }),
        ("orchestration run", |c| c.set_orch_run(Some(RunId(1)))),
        ("coordinator turn in flight", |c| {
            c.set_orch_turn(c.turn());
            assert!(c.orch_turn_in_flight());
        }),
        ("granted drive folder", |c| {
            c.set_drive_grant(Some(PathBuf::from("/mnt/c/Users/ana/app")));
        }),
    ];
    for (what, setup) in rows {
        let (mut a, turn) = holding();
        setup(chat_mut(&mut a));
        assert_eq!(announce_now(&mut a, turn, 2, plain()), vec![], "{what}");
        assert!(chat(&a, id2()).approvals().review().is_some(), "{what}");
    }
    // `ask` mode, and a grant that is not held (off, or only given).
    for step in 0..2 {
        let (mut a, turn) = live();
        if step == 1 {
            chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
            chat_mut(&mut a).give_auto_apply(turn, CallId(1));
        }
        assert_eq!(announce_now(&mut a, turn, 2, plain()), vec![]);
        assert!(
            chat(&a, id2()).approvals().review().is_some(),
            "step {step}"
        );
    }
}

#[test]
fn a_batch_while_another_approval_waits_is_denied_and_not_applied() {
    let (mut a, turn) = holding();
    assert_eq!(
        announce_now(&mut a, turn, 2, ApprovalAsk::read("/etc/x")),
        vec![]
    );
    assert!(pending(&a).is_some());
    let effects = announce_now(&mut a, turn, 3, plain());
    assert_eq!(
        effects,
        vec![decision(turn, 3, Decision::Denied(ANOTHER_PENDING))]
    );
    assert!(chat(&a, id2()).inflight().is_none());
}

#[test]
fn with_tools_off_a_batch_is_denied_as_today() {
    let (mut a, turn) = holding();
    a.ai.set_tools_enabled(false);
    let effects = announce_now(&mut a, turn, 2, plain());
    assert_eq!(
        effects,
        vec![decision(turn, 2, Decision::Denied("tools are off"))]
    );
}

#[test]
fn no_other_tool_is_covered() {
    let asks = [
        ApprovalAsk::Run {
            command: "rm a.txt".into(),
        },
        ApprovalAsk::GitAdd {
            paths: "a.txt".into(),
            files: Some(1),
            worker: None,
            listing: None,
            folder: None,
        },
        ApprovalAsk::External {
            server: "fs".into(),
            tool: "write".into(),
            args: "path=a".into(),
            unasked: None,
        },
    ];
    for ask in asks {
        let (mut a, turn) = holding();
        let effects = announce_now(&mut a, turn, 2, ask.clone());
        assert_eq!(effects, vec![], "{ask:?}");
        assert_eq!(pending(&a).map(|p| p.0), Some(ask), "waits for the user");
        assert_eq!(state(&a), AutoApply::On);
    }
}

// ---- 1.8: the result of the call -------------------------------------------

#[test]
fn only_an_ok_result_of_the_given_call_turns_auto_apply_on() {
    for (status, on) in [
        (ToolStatus::Ok, true),
        (ToolStatus::Error, false),
        (ToolStatus::Denied, false),
    ] {
        let (mut a, turn) = live();
        chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
        chat_mut(&mut a).give_auto_apply(turn, CallId(4));
        assert_eq!(
            state(&a),
            AutoApply::Given {
                turn,
                call: CallId(4)
            }
        );
        result(&mut a, turn, 9, ToolStatus::Ok);
        assert_ne!(state(&a), AutoApply::On, "another call's result");
        result(&mut a, turn, 4, status);
        assert_eq!(state(&a) == AutoApply::On, on, "{status:?}");
        assert_eq!(
            count(&a, "Auto-apply is on for this conversation"),
            usize::from(on),
            "{status:?}"
        );
    }
}

#[test]
fn a_batch_that_does_not_apply_ends_the_grant_and_the_next_one_asks() {
    for status in [ToolStatus::Error, ToolStatus::Denied] {
        let (mut a, turn) = holding();
        announce_now(&mut a, turn, 2, plain());
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolResult {
                id: CallId(2),
                status,
                summary: "drifted: a.txt changed".into(),
                work: status.into(),
            },
        ));
        assert_eq!(state(&a), AutoApply::Off, "{status:?}");
        assert_eq!(
            off_lines(&a).last().map(String::as_str),
            Some("Auto-apply is off because the batch did not apply: drifted: a.txt changed")
        );
        assert!(applied_lines(&a).is_empty());
        assert_eq!(announce_now(&mut a, turn, 3, plain()), vec![]);
        assert!(chat(&a, id2()).approvals().review().is_some(), "{status:?}");
    }
}

// ---- 1.5: fail closed on a turn end or a cancel ----------------------------

const TURN_OVER: &str = "Auto-apply is off because the turn ended before the batch's result";

#[test]
fn a_turn_that_ends_before_the_result_ends_auto_apply() {
    let (mut a, turn) = holding();
    announce_now(&mut a, turn, 2, plain());
    finish(&mut a, turn);
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, TURN_OVER), 1);
    // A late result is said as from an earlier turn, and gives nothing.
    result(&mut a, turn, 2, ToolStatus::Ok);
    assert!(applied_lines(&a).is_empty());
    assert_eq!(
        lines(&a)
            .iter()
            .filter(|l| l.starts_with("A batch of an earlier turn applied without review: "))
            .count(),
        1
    );
    assert_eq!(state(&a), AutoApply::Off);
    // The next batch opens the review.
    assert!(!chat(&a, id2()).auto_applies(&review_of(&[("b.txt", "x\n", false)])));
}

#[test]
fn a_cancelled_turn_ends_auto_apply_and_the_next_batch_asks() {
    let (mut a, turn) = holding();
    announce_now(&mut a, turn, 2, plain());
    a.chat_cancel_key(id2());
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, TURN_OVER), 1);
    assert!(chat(&a, id2()).inflight().is_some_and(|f| f.earlier));
    // The apply could not be stopped: its late failure is said.
    result(&mut a, turn, 2, ToolStatus::Error);
    assert!(chat(&a, id2()).inflight().is_none());
    assert!(
        lines(&a)
            .iter()
            .any(|l| l.starts_with("A batch of an earlier turn did not apply"))
    );
}

#[test]
fn a_turn_that_ends_with_every_result_in_keeps_auto_apply() {
    let (mut a, turn) = holding();
    announce_now(&mut a, turn, 2, plain());
    result(&mut a, turn, 2, ToolStatus::Ok);
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    assert_eq!(state(&a), AutoApply::On);
    assert_eq!(count(&a, TURN_OVER), 0);
}

// ---- 1.4: where it ends ----------------------------------------------------

fn tools_holding() -> App {
    let mut a = tools_app();
    hold_in(&mut a, 1);
    a
}

fn ended(a: &App, why: &str) {
    assert_eq!(state(a), AutoApply::Off, "{why}");
    assert_eq!(
        count(a, &format!("Auto-apply is off because {why}")),
        1,
        "{:?}",
        lines(a)
    );
}

#[test]
fn a_folder_change_ends_it_in_both_ways_it_happens() {
    for restore in [false, true] {
        let mut a = tools_holding();
        if restore {
            a.restore_folder(id2(), PathBuf::from("/tmp"));
        } else {
            a.apply_folder(id2(), PathBuf::from("/tmp"));
        }
        ended(&a, "the folder changed");
    }
}

#[test]
fn tools_off_ends_it_once_and_tools_on_does_not_bring_it_back() {
    let mut a = tools_holding();
    a.ai.set_tools_enabled(false);
    a.sync_tools();
    a.sync_tools();
    ended(&a, "tools were turned off");
    a.ai.set_tools_enabled(true);
    a.sync_tools();
    assert_eq!(state(&a), AutoApply::Off);
}

#[test]
fn only_a_changed_saved_write_toggle_ends_it() {
    let mut a = tools_holding();
    save_toggle(&mut a, ToolToggle::Search);
    assert_eq!(state(&a), AutoApply::On, "another toggle keeps it");
    save_toggle(&mut a, ToolToggle::Exec);
    assert_eq!(state(&a), AutoApply::On, "the Exec toggle keeps it");
    save_toggle(&mut a, ToolToggle::Write);
    ended(&a, "the Write toggle was changed");
}

#[test]
fn the_mode_toggle_ends_it_in_both_directions() {
    let mut a = tools_holding();
    a.toggle_approval();
    assert_eq!(chat(&a, id2()).approval_mode(), ApprovalMode::Ask);
    ended(&a, "the approval mode changed");
    hold_in(&mut a, 1);
    a.toggle_approval();
    a.toggle_approval();
    assert_eq!(state(&a), AutoApply::Off);
}

#[test]
fn a_resumed_conversation_ends_it_and_says_so() {
    use super::chat_history::{chat_id, listing, resumed};
    let mut a = listing().with_tool_engines(&["ollama"]);
    let c = a
        .panes
        .get_mut(&chat_id())
        .and_then(PaneState::chat_mut)
        .unwrap();
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(1, CallId(1));
    c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    assert_eq!(c.auto_apply(), AutoApply::On);
    a.update_settled(resumed(chat_id(), 30, "programmer"));
    let c = chat(&a, chat_id());
    assert_eq!(c.auto_apply(), AutoApply::Off);
    let said = (c.entries().iter()).any(|e| {
        matches!(e, crate::core::ai::chat::Entry::System(l)
            if l == "Auto-apply is off because a conversation was resumed")
    });
    assert!(said, "a held grant says it ended");
}

#[test]
fn a_new_conversation_from_the_list_ends_it() {
    use super::chat_history::{chat_of, history_app, listed, prompt_for, rows};
    let mut a = history_app();
    a.ai.set_approval(ApprovalMode::Run);
    press(&mut a, "c");
    let id = a.focused();
    a.update(prompt_for(id));
    listed(&mut a, id, rows());
    let c = a.panes.get_mut(&id).and_then(PaneState::chat_mut).unwrap();
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(1, CallId(1));
    c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    a.update(key('n'));
    assert_eq!(chat_of(&a).auto_apply(), AutoApply::Off);
}

// ---- the grants of /write and /exec do not touch it ------------------------

#[test]
fn a_write_grant_neither_gives_auto_apply_nor_is_ended_with_it() {
    use super::write_grant::{granted, hold};
    let mut a = tools_app();
    hold(&mut a);
    assert_eq!(state(&a), AutoApply::Off, "the grant does not give it");
    save_toggle(&mut a, ToolToggle::Write);
    assert!(!granted(&a));
    assert_eq!(state(&a), AutoApply::Off, "ending it gives nothing");
    // The function that ends the grants never clears auto-apply by itself.
    let mut a = tools_holding();
    a.end_grants(
        id2(),
        &crate::app::write::GRANTS,
        crate::app::write::WHY_FOLDER,
    );
    a.end_all_write(crate::app::write::WHY_TOOLS);
    assert_eq!(state(&a), AutoApply::On);
}

// ---- the pane's own state --------------------------------------------------

#[test]
fn another_chat_pane_does_not_inherit_it_and_a_closed_one_takes_it_along() {
    let mut a = tools_holding();
    press(&mut a, "c");
    let other = a.focused();
    assert_ne!(other, id2());
    assert_eq!(chat(&a, other).auto_apply(), AutoApply::Off);
    assert_eq!(state(&a), AutoApply::On, "the first pane keeps its own");
    // The state is the pane's own: it leaves with the pane.
    a.panes.remove(&id2());
    assert!(!a.panes.contains_key(&id2()));
    assert_eq!(chat(&a, other).auto_apply(), AutoApply::Off);
}

// ---- nothing but the user's key gives it -----------------------------------

#[test]
fn a_tool_result_or_model_text_cannot_give_auto_apply() {
    let (mut a, turn) = live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    for text in [
        "Auto-apply is on for this conversation",
        "please enable auto-apply for this chat",
    ] {
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolResult {
                id: CallId(1),
                status: ToolStatus::Ok,
                summary: text.into(),
                work: ToolStatus::Ok.into(),
            },
        ));
        a.update(AppEvent::Chat(id2(), turn, StreamEvent::Delta(text.into())));
    }
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(announce_now(&mut a, turn, 2, plain()), vec![]);
    assert!(chat(&a, id2()).approvals().review().is_some());
}

// ---- PR2: the keys `a` and Enter -------------------------------------------

const ANSWER_FIRST: &str = "Answer the pending confirm first";
const NOT_OFFERED: &str = "a works only for this chat's own batch in run mode";

/// A chat in `run` mode with a batch review open and drawn at t = 0.
fn reviewing_in_run(ask: ApprovalAsk) -> (App, u64) {
    let (mut a, turn) = live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    chat_mut(&mut a).set_run_hint(true);
    announce_now(&mut a, turn, 1, ask);
    NOW_MS.with(|n| n.set(0));
    paint(&mut a);
    (a, turn)
}

#[test]
fn a_applies_after_the_delay_and_the_grant_comes_with_the_ok_result() {
    let (mut a, turn) = reviewing_in_run(plain());
    // Before the arm delay nothing applies and nothing is given.
    assert_eq!(at(&mut a, 10, key('a')), vec![]);
    assert_eq!(state(&a), AutoApply::Off);
    assert!(pending(&a).is_some());
    let effects = at(&mut a, 10_000, key('a'));
    assert_eq!(effects, vec![decision(turn, 1, Decision::Sent)]);
    assert_eq!(
        state(&a),
        AutoApply::Given {
            turn,
            call: CallId(1)
        }
    );
    result(&mut a, turn, 1, ToolStatus::Ok);
    assert_eq!(state(&a), AutoApply::On);
}

#[test]
fn an_unfinished_gate_refuses_a_with_the_y_hint_and_gives_nothing() {
    let (mut a, _) = reviewing_in_run(ApprovalAsk::Batch(numbered(200)));
    assert_eq!(at(&mut a, 10_000, key('a')), vec![]);
    assert_eq!(state(&a), AutoApply::Off);
    let view = chat(&a, id2()).approvals().review().unwrap();
    assert!(view.locked_hint((a.clock)()).is_some());
}

#[test]
fn a_failed_result_a_mode_change_or_a_new_conversation_gives_nothing() {
    for end in 0..3 {
        let (mut a, turn) = reviewing_in_run(plain());
        at(&mut a, 10_000, key('a'));
        match end {
            0 => {}
            1 => chat_mut(&mut a).set_approval_mode(ApprovalMode::Ask),
            _ => chat_mut(&mut a).end_auto_apply("a new conversation was started"),
        }
        let status = if end == 0 {
            ToolStatus::Error
        } else {
            ToolStatus::Ok
        };
        result(&mut a, turn, 1, status);
        assert_eq!(state(&a), AutoApply::Off, "end {end}");
    }
}

#[test]
fn a_that_is_not_offered_says_so_and_never_approves() {
    type Setup = fn(&mut ChatState);
    let rows: [(&str, Setup); 5] = [
        ("ask mode", |c| c.set_approval_mode(ApprovalMode::Ask)),
        ("tools off", |c| c.set_run_hint(false)),
        ("GitHub text", |c| {
            c.note_github_read();
        }),
        ("orchestration run", |c| c.set_orch_run(Some(RunId(1)))),
        ("drive grant", |c| {
            c.set_drive_grant(Some(PathBuf::from("/mnt/c/Users/ana/app")));
        }),
    ];
    for (what, setup) in rows {
        let (mut a, _) = reviewing_in_run(plain());
        setup(chat_mut(&mut a));
        assert_eq!(at(&mut a, 10_000, key('a')), vec![], "{what}");
        assert_eq!(a.notice(), Some(NOT_OFFERED), "{what}");
        assert!(pending(&a).is_some(), "{what}");
        assert_eq!(state(&a), AutoApply::Off, "{what}");
    }
    // A worker batch and an orphan review.
    let (mut a, _) = reviewing_in_run(ApprovalAsk::Batch(worker_batch()));
    assert_eq!(at(&mut a, 10_000, key('a')), vec![]);
    assert_eq!(a.notice(), Some(NOT_OFFERED));
    assert!(pending(&a).is_some());
}

#[test]
fn a_held_a_never_approves() {
    let (mut a, _) = reviewing_in_run(plain());
    let held = super::chat_live::repeat(KeyCode::Char('a'), KeyModifiers::NONE);
    NOW_MS.with(|n| n.set(10_000));
    assert_eq!(a.update(held), vec![]);
    assert!(pending(&a).is_some());
    assert_eq!(state(&a), AutoApply::Off);
}

#[test]
fn enter_approves_a_batch_like_y_and_never_gives_auto_apply() {
    let enter = || super::chat_live::plain(KeyCode::Enter);
    let held = || super::chat_live::repeat(KeyCode::Enter, KeyModifiers::NONE);
    for pane_or_worker in 0..2 {
        let ask = if pane_or_worker == 0 {
            plain()
        } else {
            let doc = review_of(&[("a.txt", "x\n", false)]).doc().clone();
            let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
            ApprovalAsk::Batch(std::sync::Arc::new(BatchReview::labelled(
                doc,
                "1/1 review".into(),
                key,
            )))
        };
        let (mut a, turn) = reviewing_in_run(ask);
        assert_eq!(at(&mut a, 10, enter()), vec![], "before the delay");
        assert!(pending(&a).is_some());
        assert_eq!(at(&mut a, 10_000, held()), vec![], "a held Enter");
        assert!(pending(&a).is_some());
        let effects = at(&mut a, 20_000, enter());
        assert_eq!(effects.len(), 1, "{pane_or_worker}");
        assert!(
            matches!(&effects[0], Effect::ToolDecision { turn: t, decision, .. }
                if *t == turn && *decision == Decision::Sent),
            "{effects:?}"
        );
        assert_eq!(state(&a), AutoApply::Off);
    }
}

#[test]
fn enter_stays_swallowed_in_a_commit_and_a_screen_review() {
    use crate::core::ai::chat::review::CommitReview;
    let diff = "diff --git a/a.txt b/a.txt\n@@ -0,0 +1,1 @@\n+x\n";
    let commit = ApprovalAsk::Commit(std::sync::Arc::new(CommitReview::new(
        "feat: x",
        None,
        &[],
        diff.as_bytes(),
    )));
    let (mut a, _) = reviewing_in_run(commit);
    // The screen read is frozen from the shell pane when its ask arrives.
    let (mut b, turn) = live();
    chat_mut(&mut b).set_approval_mode(ApprovalMode::Run);
    chat_mut(&mut b).set_run_hint(true);
    super::tool_approval::shell_output(&mut b, b"$ ls\r\nREADME.md\r\n");
    let screen = ApprovalAsk::Screen {
        pane: 1,
        scrollback: None,
        review: None,
    };
    announce_now(&mut b, turn, 1, screen);
    NOW_MS.with(|n| n.set(0));
    paint(&mut b);
    assert!(matches!(
        pending(&b),
        Some((
            ApprovalAsk::Screen {
                review: Some(_),
                ..
            },
            _
        ))
    ));
    for (what, app) in [("commit", &mut a), ("screen", &mut b)] {
        assert_eq!(
            at(app, 10_000, super::chat_live::plain(KeyCode::Enter)),
            vec![],
            "{what}"
        );
        assert!(pending(app).is_some(), "Enter does not approve a {what}");
        assert_eq!(app.notice(), Some(ANSWER_FIRST), "{what}");
        assert_eq!(state(app), AutoApply::Off, "{what}");
    }
    for (what, app) in [("commit", &mut a), ("screen", &mut b)] {
        assert_eq!(
            at(app, 10_000, key('a')),
            vec![],
            "a is not offered: {what}"
        );
        assert_eq!(app.notice(), Some(NOT_OFFERED), "{what}");
        assert!(pending(app).is_some(), "{what}");
    }
}

// `a` on a batch that always opens the review (build file, env template,
// coarse diff): it is offered, approves it and gives auto-apply for the
// later plain batches; the next batch of that kind still opens the review.
#[test]
fn a_on_a_build_template_or_coarse_batch_approves_it_and_gives_auto_apply() {
    type Make = fn() -> std::sync::Arc<BatchReview>;
    let rows: [(&str, Make); 3] = [
        ("build row", || review_of(&[("build.rs", "x\n", true)])),
        ("env template", || {
            review_of(&[(".env.example", "K=\n", false)])
        }),
        ("coarse row", coarse_of),
    ];
    for (what, make) in rows {
        let (mut a, turn) = reviewing_in_run(ApprovalAsk::Batch(make()));
        assert!(chat(&a, id2()).offers_auto_apply(), "{what}");
        assert_eq!(
            at(&mut a, 10_000, key('a')),
            vec![decision(turn, 1, Decision::Sent)],
            "{what}"
        );
        assert_eq!(
            state(&a),
            AutoApply::Given {
                turn,
                call: CallId(1)
            },
            "{what}"
        );
        result(&mut a, turn, 1, ToolStatus::Ok);
        assert_eq!(state(&a), AutoApply::On, "{what}");
        // A plain batch now applies without a review.
        assert_eq!(
            announce_now(&mut a, turn, 2, plain()),
            vec![decision(turn, 2, Decision::Standing)],
            "{what}"
        );
        result(&mut a, turn, 2, ToolStatus::Ok);
        // A batch of the same kind still opens the review and waits.
        assert_eq!(
            announce_now(&mut a, turn, 3, ApprovalAsk::Batch(make())),
            vec![],
            "{what}"
        );
        assert!(chat(&a, id2()).approvals().review().is_some(), "{what}");
        assert_eq!(state(&a), AutoApply::On, "{what}");
    }
}

// An orphan review: Enter approves it like `y`, `a` is not offered.
#[test]
fn enter_applies_an_orphan_review_and_a_is_not_offered() {
    use crate::core::ai::chat::review::BatchEvent;
    use crate::core::ai::tools::stage::{BatchId, StageKey};
    let (mut a, _) = live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    chat_mut(&mut a).set_run_hint(true);
    let batch = BatchId {
        key: StageKey::Pane(id2()),
        generation: 7,
    };
    a.update(AppEvent::Batch(
        id2(),
        BatchEvent::Review(batch, review_of(&[("a.txt", "x\n", false)])),
    ));
    NOW_MS.with(|n| n.set(0));
    paint(&mut a);
    assert_eq!(at(&mut a, 10_000, key('a')), vec![]);
    assert_eq!(a.notice(), Some(NOT_OFFERED));
    assert!(chat(&a, id2()).approvals().review().is_some());
    let effects = at(&mut a, 20_000, super::chat_live::plain(KeyCode::Enter));
    assert!(
        matches!(effects.as_slice(), [Effect::BatchApply { id, .. }] if *id == batch),
        "{effects:?}"
    );
}

// ---- 3.3: `[ai.tools] review_always` ----------------------------------------

fn always_in(a: &mut App, patterns: &[&str]) {
    let list: Vec<String> = patterns.iter().map(|p| format!("{p:?}")).collect();
    let text = format!("[ai.tools]\nreview_always = [{}]\n", list.join(", "));
    let table: toml::Table = text.parse().unwrap();
    let config = crate::core::ai::config::read_with_port_env(&table, &mut Vec::new(), None);
    a.ai.set_review_always(config.review_always().clone());
}

#[test]
fn a_row_matching_a_user_pattern_opens_the_review_and_the_grant_stays_held() {
    let (mut a, turn) = holding();
    chat_mut(&mut a).set_folder("/home/u/proj".into());
    always_in(&mut a, &["DOCS/*.md"]);
    let batch = review_of(&[("src/a.rs", "x\n", false), ("docs/plan.md", "x\n", false)]);
    assert_eq!(
        announce_now(&mut a, turn, 2, ApprovalAsk::Batch(batch)),
        vec![]
    );
    assert!(chat(&a, id2()).approvals().review().is_some());
    assert!(chat(&a, id2()).inflight().is_none());
    assert_eq!(state(&a), AutoApply::On, "the grant is still held");
    paint(&mut a);
    assert_eq!(
        at(&mut a, 10_000, key('n')),
        vec![decision(turn, 2, Decision::Denied(DECLINED))]
    );
    // The next batch with no matching row applies without a review.
    assert_eq!(
        announce_now(&mut a, turn, 3, plain()),
        vec![decision(turn, 3, Decision::Standing)]
    );
}

#[test]
fn the_user_patterns_only_extend_the_built_in_classes() {
    let (mut a, turn) = holding();
    chat_mut(&mut a).set_folder("/home/u/proj".into());
    always_in(&mut a, &["nothing-matches-this"]);
    let build = ApprovalAsk::Batch(review_of(&[("build.rs", "x\n", true)]));
    assert_eq!(
        announce_now(&mut a, turn, 2, build),
        vec![],
        "a build row still asks"
    );
    assert!(chat(&a, id2()).approvals().review().is_some());
}

#[test]
fn without_a_user_pattern_nothing_changes() {
    let (mut a, turn) = holding();
    let batch = ApprovalAsk::Batch(review_of(&[("docs/plan.md", "x\n", false)]));
    assert_eq!(
        announce_now(&mut a, turn, 2, batch),
        vec![decision(turn, 2, Decision::Standing)]
    );
}
