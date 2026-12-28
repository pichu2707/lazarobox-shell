//! Run auto-apply (chat-write-grant D2, D4, D7, D8): the state of one pane,
//! how it ends, which batches it covers and the chat line of an applied one.

use std::path::Path;
use std::sync::Arc;

use super::{
    approval::{ApprovalAsk, Origin},
    auto_apply::{AutoApply, applied_line},
    engine::{CallId, ToolStatus},
    review::{BatchReview, ReviewDoc},
    review_view::testing::{coarse_of, numbered, review_of},
    state_tests::{chat, sent, systems},
    *,
};
use crate::core::ai::config::ApprovalMode;
use crate::core::ai::orchestra::{RunId, WorkerKey};

const ON: &str = "Auto-apply is on for this conversation";

/// A chat in `run` mode holding auto-apply, given by call 1 of `turn`.
pub(super) fn holding(turn: u64) -> ChatState {
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(turn, CallId(1));
    c.auto_apply_over(turn, CallId(1), ToolStatus::Ok, "applied");
    c
}

fn offs(c: &ChatState) -> Vec<String> {
    let all = systems(c);
    all.iter()
        .filter(|l| l.starts_with("Auto-apply is "))
        .map(|l| (*l).to_owned())
        .collect()
}

fn plain() -> Arc<BatchReview> {
    review_of(&[("a.txt", "x\n", false)])
}

// D7: only an `Ok` result of the call that was answered gives the grant.
#[test]
fn only_an_ok_result_of_the_given_call_turns_it_on() {
    let mut c = chat();
    assert_eq!(c.auto_apply(), AutoApply::Off);
    c.give_auto_apply(4, CallId(2));
    assert_eq!(
        c.auto_apply(),
        AutoApply::Given {
            turn: 4,
            call: CallId(2)
        }
    );
    // Another call, or another turn, says nothing about this one.
    c.auto_apply_over(4, CallId(3), ToolStatus::Ok, "applied");
    c.auto_apply_over(5, CallId(2), ToolStatus::Ok, "applied");
    assert_eq!(
        c.auto_apply(),
        AutoApply::Given {
            turn: 4,
            call: CallId(2)
        }
    );
    c.auto_apply_over(4, CallId(2), ToolStatus::Ok, "applied");
    assert_eq!(c.auto_apply(), AutoApply::On);
    assert_eq!(offs(&c), [ON]);
}

#[test]
fn a_result_that_is_not_ok_gives_nothing_and_says_nothing() {
    for status in [ToolStatus::Error, ToolStatus::Denied] {
        let mut c = chat();
        c.give_auto_apply(1, CallId(1));
        c.auto_apply_over(1, CallId(1), status, "drifted");
        assert_eq!(c.auto_apply(), AutoApply::Off, "{status:?}");
        assert!(offs(&c).is_empty(), "{status:?}");
    }
}

// The state machine: every end gives its own line, and only when it held it.
#[test]
fn an_end_says_why_once_and_only_when_it_was_not_off() {
    let mut c = holding(1);
    c.end_auto_apply("the folder changed");
    assert_eq!(c.auto_apply(), AutoApply::Off);
    c.end_auto_apply("tools were turned off");
    assert_eq!(
        offs(&c),
        [ON, "Auto-apply is off because the folder changed"]
    );
}

#[test]
fn a_mode_change_ends_it_with_its_own_line() {
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let mut c = holding(1);
        c.set_approval_mode(mode);
        assert_eq!(c.auto_apply(), AutoApply::Off, "{mode:?}");
        assert_eq!(
            offs(&c).last().map(String::as_str),
            Some("Auto-apply is off because the approval mode changed"),
            "{mode:?}"
        );
    }
    // Given, not yet on: the same end, and the late `Ok` gives nothing.
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(1, CallId(1));
    c.set_approval_mode(ApprovalMode::Run);
    c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    assert_eq!(c.auto_apply(), AutoApply::Off);
}

// D6: what auto-apply covers, one row per condition.
#[test]
fn a_plain_reviewable_batch_is_covered_and_each_exception_is_not() {
    let c = holding(1);
    assert!(c.auto_applies(&plain()));
    let long = "x\n".repeat(3000);
    let worker = {
        let doc = ReviewDoc::build(&{
            use crate::core::ai::tools::stage::{Batch, BatchId, StageKey};
            Batch::new(BatchId {
                key: StageKey::Pane(crate::core::layout::PaneId::for_test(3)),
                generation: 1,
            })
        });
        Arc::new(BatchReview::labelled(
            doc,
            "1/1 review".into(),
            WorkerKey::for_test(1, 1),
        ))
    };
    for (what, review) in [
        ("build row", review_of(&[("build.rs", "x\n", true)])),
        (
            "env template",
            review_of(&[(".env.example", "K=\n", false)]),
        ),
        ("coarse row", coarse_of()),
        ("not reviewable", review_of(&[("long.txt", &long, false)])),
        ("worker", worker),
    ] {
        assert!(!c.auto_applies(&review), "{what}");
    }
}

#[test]
fn the_state_of_the_pane_decides_too() {
    let review = plain();
    // Not held, only given, or the mode is not `run`.
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    assert!(!c.auto_applies(&review), "off");
    c.give_auto_apply(1, CallId(1));
    assert!(!c.auto_applies(&review), "given");
    c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    assert!(c.auto_applies(&review));
    c.set_orch_run(Some(RunId(1)));
    assert!(!c.auto_applies(&review), "orchestration run");
    c.set_orch_run(None);
    assert!(c.auto_applies(&review));
    c.set_drive_grant(Some("/mnt/c/Users/x/app".into()));
    assert!(!c.auto_applies(&review), "drive grant");
    c.set_drive_grant(None);
    c.note_github_read();
    assert!(!c.auto_applies(&review), "GitHub text read");
}

#[test]
fn a_pending_approval_or_a_batch_in_flight_is_not_covered() {
    let mut c = holding(1);
    c.start_auto_apply(1, CallId(5), plain());
    assert!(!c.auto_applies(&plain()), "a batch in flight");
    c.auto_apply_over(1, CallId(5), ToolStatus::Ok, "applied");
    assert!(c.auto_applies(&plain()));
    let ask = ApprovalAsk::read("a.txt");
    c.approvals_mut().request(ask, Origin::Tool).unwrap();
    assert!(!c.auto_applies(&plain()), "a pending approval");
}

// D7: the applied batch.
#[test]
fn an_applied_batch_adds_its_line_and_a_failed_one_ends_the_grant() {
    let mut c = holding(1);
    c.start_auto_apply(1, CallId(5), review_of(&[("src/a.rs", "x\n", false)]));
    assert_eq!(c.inflight().map(|f| f.call), Some(CallId(5)));
    c.auto_apply_over(1, CallId(5), ToolStatus::Ok, "applied 1 path");
    assert_eq!(c.auto_apply(), AutoApply::On);
    assert!(c.inflight().is_none());
    assert_eq!(offs(&c), [ON], "the applied line is no state line");
    assert!(
        systems(&c).contains(&"applied without review: /home/u/proj/src/a.rs (create +1 -0)"),
        "{:?}",
        systems(&c)
    );
    c.start_auto_apply(1, CallId(6), plain());
    c.auto_apply_over(1, CallId(6), ToolStatus::Error, "drifted: a.txt changed");
    assert_eq!(c.auto_apply(), AutoApply::Off);
    assert_eq!(
        offs(&c).last().map(String::as_str),
        Some("Auto-apply is off because the batch did not apply: drifted: a.txt changed")
    );
    assert!(c.inflight().is_none());
}

// D8: fails closed when the turn ends before the result.
#[test]
fn a_turn_that_ends_without_the_result_of_its_batch_ends_the_grant() {
    let over = "Auto-apply is off because the turn ended before the batch's result";
    // An answer that was sent and never reported.
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(3, CallId(1));
    c.auto_apply_turn_over(3);
    assert_eq!(c.auto_apply(), AutoApply::Off);
    assert_eq!(offs(&c), [over]);
    // A batch applied under the grant with no result.
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3);
    assert_eq!(c.auto_apply(), AutoApply::Off);
    assert!(c.inflight().is_some_and(|sent| sent.earlier), "unknown");
    assert_eq!(offs(&c).last().map(String::as_str), Some(over));
}

#[test]
fn a_turn_that_ends_cleanly_or_another_turn_leaves_the_grant_alone() {
    let mut c = holding(3);
    c.auto_apply_turn_over(3);
    assert_eq!(c.auto_apply(), AutoApply::On, "nothing was in flight");
    c.start_auto_apply(4, CallId(2), plain());
    c.auto_apply_turn_over(3);
    assert_eq!(c.auto_apply(), AutoApply::On, "another turn's batch");
    assert!(c.inflight().is_some());
}

// Cancel is a turn end too (D8): the state ends before the turn counter moves.
#[test]
fn cancelling_the_turn_ends_a_grant_without_a_result() {
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    let (turn, _) = sent(&mut c, "write it");
    c.give_auto_apply(turn, CallId(1));
    c.cancel();
    assert_eq!(c.auto_apply(), AutoApply::Off);
    assert_eq!(
        offs(&c),
        ["Auto-apply is off because the turn ended before the batch's result"]
    );
}

// 1.13 (D8, a late result): the apply of a batch cannot be stopped, so one
// whose turn ended stays "result unknown" and says what it did when it ends.
const EARLIER: &str = "A batch of an earlier turn";

#[test]
fn a_cancel_with_a_batch_in_flight_still_reports_its_late_result() {
    let mut c = holding(1);
    let (turn, _) = sent(&mut c, "write it");
    c.start_auto_apply(turn, CallId(7), review_of(&[("src/a.rs", "x\n", false)]));
    c.cancel();
    assert_eq!(c.auto_apply(), AutoApply::Off, "fail closed");
    assert!(c.inflight().is_some(), "the result is unknown, not dropped");
    c.auto_apply_over(turn, CallId(7), ToolStatus::Ok, "applied 1 path");
    assert!(c.inflight().is_none());
    assert!(
        systems(&c)
            .iter()
            .any(|l| l.starts_with(EARLIER) && l.contains("src/a.rs") && l.contains("applied")),
        "{:?}",
        systems(&c)
    );
    assert_eq!(
        c.auto_apply(),
        AutoApply::Off,
        "a late result gives nothing"
    );
}

#[test]
fn a_turn_end_with_a_batch_in_flight_still_reports_a_late_failure() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3);
    assert!(c.inflight().is_some());
    c.auto_apply_over(3, CallId(2), ToolStatus::Error, "drifted: a.txt changed");
    assert!(c.inflight().is_none());
    assert!(
        systems(&c)
            .iter()
            .any(|l| l.starts_with(EARLIER) && l.contains("drifted: a.txt changed")),
        "{:?}",
        systems(&c)
    );
}

#[test]
fn a_new_conversation_with_a_batch_unknown_says_so_and_is_not_stuck() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3);
    c.end_auto_apply_for_conversation("a new conversation was started");
    assert!(
        systems(&c)
            .iter()
            .any(|l| l.contains("may have been applied")),
        "{:?}",
        systems(&c)
    );
    // The next batch opens the review, and a new grant covers batches again
    // whatever the old call does.
    assert!(!c.auto_applies(&plain()));
    c.set_approval_mode(ApprovalMode::Run);
    c.give_auto_apply(1, CallId(1));
    c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    assert!(c.auto_applies(&plain()), "a stale call does not block");
    // The old call's late result says it is from before.
    c.auto_apply_over(3, CallId(2), ToolStatus::Ok, "applied");
    assert!(systems(&c).iter().any(|l| l.starts_with(EARLIER)));
    assert_eq!(c.auto_apply(), AutoApply::On, "the new grant is untouched");
}

// D6, the approval mode: the grant alone is not enough outside `run`.
#[test]
fn the_grant_does_not_cover_a_batch_outside_the_run_mode() {
    let mut c = chat();
    c.set_approval_mode(ApprovalMode::Run);
    c.auto_apply = AutoApply::On;
    assert!(c.auto_applies(&plain()));
    c.approval_mode = ApprovalMode::Ask;
    assert!(!c.auto_applies(&plain()));
}

// Defence in depth: the coordinator never auto-applies.
#[test]
fn a_coordinator_turn_in_flight_is_not_covered() {
    let mut c = holding(1);
    let (turn, _) = sent(&mut c, "plan it");
    c.set_orch_turn(turn);
    assert!(c.orch_turn_in_flight());
    assert!(!c.auto_applies(&plain()));
}

// 1.12: the chat line names ten paths, then how many more.
#[test]
fn the_applied_line_names_ten_paths_then_the_rest() {
    let files = |n: usize| -> Arc<BatchReview> {
        let owned: Vec<(String, &str, bool)> = (0..n)
            .map(|i| (format!("f{i}.txt"), "x\n", false))
            .collect();
        let rows: Vec<(&str, &str, bool)> =
            owned.iter().map(|(p, t, b)| (p.as_str(), *t, *b)).collect();
        review_of(&rows)
    };
    let origin = Path::new("/home/u/proj");
    let line = |n: usize| applied_line(files(n).doc().entries(), Some(origin));
    let ten: Vec<String> = (0..10)
        .map(|i| format!("f{i}.txt (create +1 -0)"))
        .collect();
    assert_eq!(
        line(10),
        format!("applied without review: {}", ten.join(", "))
    );
    assert_eq!(
        line(11),
        format!("applied without review: {}, +1 more", ten.join(", "))
    );
    assert!(line(50).ends_with(", +40 more"), "{}", line(50));
    assert_eq!(line(50).matches("(create").count(), 10);
    // The kept document still holds every entry.
    let mut c = holding(1);
    c.start_auto_apply(1, CallId(9), files(50));
    assert_eq!(
        c.inflight().map(|f| f.review.doc().entries().len()),
        Some(50)
    );
}

#[test]
fn the_line_shows_a_path_below_the_folder_without_it_and_others_whole() {
    let doc = review_of(&[("a.txt", "x\n", false)]);
    let entries = doc.doc().entries();
    assert_eq!(
        applied_line(entries, Some(Path::new("/home/u/proj"))),
        "applied without review: a.txt (create +1 -0)"
    );
    assert_eq!(
        applied_line(entries, Some(Path::new("/home/u/other"))),
        "applied without review: /home/u/proj/a.txt (create +1 -0)"
    );
    assert_eq!(
        applied_line(numbered(2).doc().entries(), None),
        "applied without review: /home/u/proj/a.txt (create +2 -0)"
    );
}

// 1.13 (review): a call that is already `earlier` never ends a grant again.
#[test]
fn a_stale_turn_end_never_ends_a_later_grant() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3); // the cancel: the call is earlier now
    c.give_auto_apply(4, CallId(1));
    c.auto_apply_over(4, CallId(1), ToolStatus::Ok, "applied");
    assert_eq!(c.auto_apply(), AutoApply::On);
    let before = systems(&c).len();
    c.auto_apply_turn_over(3); // the stale `finished` of the old turn
    assert_eq!(c.auto_apply(), AutoApply::On, "the new grant stays");
    assert_eq!(systems(&c).len(), before, "no extra line");
}

// 1.13 (review): the "may have been applied" line is said once per call.
const MAYBE: &str = "A batch sent before may have been applied";

fn maybes(c: &ChatState) -> usize {
    systems(c).iter().filter(|l| l.starts_with(MAYBE)).count()
}

#[test]
fn a_cancelled_call_is_announced_once_by_a_conversation_then_a_new_batch() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3); // cancel: earlier, not announced
    assert_eq!(maybes(&c), 0);
    c.end_auto_apply_for_conversation("a new conversation was started");
    assert_eq!(maybes(&c), 1);
    c.start_auto_apply(1, CallId(1), plain());
    assert_eq!(maybes(&c), 1, "already announced");
}

#[test]
fn two_conversations_in_a_row_announce_an_unknown_call_once() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.end_auto_apply_for_conversation("a new conversation was started");
    c.end_auto_apply_for_conversation("a new conversation was started");
    assert_eq!(maybes(&c), 1);
}

#[test]
fn a_cancelled_call_replaced_by_a_new_batch_is_announced_once() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3);
    c.start_auto_apply(4, CallId(1), plain());
    assert_eq!(maybes(&c), 1);
}

// ---- D4: the offer of `a` ---------------------------------------------------

/// A chat in `run` mode with the tools on and `review` pending as call 1.
fn offering(review: Arc<BatchReview>) -> ChatState {
    let mut c = chat();
    c.set_run_hint(true);
    c.set_approval_mode(ApprovalMode::Run);
    c.approvals_mut()
        .request_call(ApprovalAsk::Batch(review), 1, CallId(1), None)
        .unwrap();
    c
}

#[test]
fn a_is_offered_only_for_the_chats_own_batch_in_run_mode() {
    assert!(offering(plain()).offers_auto_apply());
    assert!(offering(plain()).reviews_batch());
    assert!(!chat().offers_auto_apply(), "nothing pending");
    type Setup = fn(&mut ChatState);
    let rows: [(&str, Setup); 7] = [
        ("ask mode", |c| c.set_approval_mode(ApprovalMode::Ask)),
        ("tools off", |c| c.set_run_hint(false)),
        ("drive grant", |c| {
            c.set_drive_grant(Some("/mnt/c/Users/ana/app".into()));
        }),
        ("GitHub text", |c| {
            c.note_github_read();
        }),
        ("orchestration run", |c| c.set_orch_run(Some(RunId(1)))),
        ("coordinator turn", |c| {
            let (turn, _) = sent(c, "go");
            c.set_orch_turn(turn);
        }),
        ("orphan", |c| {
            c.set_orphan(Some(crate::core::ai::tools::stage::BatchId {
                key: crate::core::ai::tools::stage::StageKey::Pane(
                    crate::core::layout::PaneId::for_test(3),
                ),
                generation: 1,
            }));
        }),
    ];
    for (what, setup) in rows {
        let mut c = offering(plain());
        setup(&mut c);
        assert!(!c.offers_auto_apply(), "{what}");
    }
    let worker = Arc::new(BatchReview::labelled(
        plain().doc().clone(),
        "1/1 review".into(),
        WorkerKey::for_test(1, 1),
    ));
    assert!(!offering(worker).offers_auto_apply(), "worker batch");
}

// A batch that always opens the review (build file, env template, coarse
// diff) still offers `a`; one that cannot be reviewed cannot be approved.
#[test]
fn a_is_offered_on_a_build_template_or_coarse_batch() {
    for (what, review) in [
        ("build row", review_of(&[("build.rs", "x\n", true)])),
        (
            "env template",
            review_of(&[(".env.example", "K=\n", false)]),
        ),
        ("coarse row", coarse_of()),
    ] {
        assert!(offering(review).offers_auto_apply(), "{what}");
    }
}

#[test]
fn a_commit_or_a_screen_is_not_a_batch_and_never_offers_a() {
    let mut c = chat();
    c.set_run_hint(true);
    c.set_approval_mode(ApprovalMode::Run);
    let ask = ApprovalAsk::GitAdd {
        paths: "a.txt".into(),
        files: Some(1),
        worker: None,
        listing: None,
        folder: None,
    };
    c.approvals_mut()
        .request_call(ask, 1, CallId(1), None)
        .unwrap();
    assert!(!c.offers_auto_apply());
    assert!(!c.reviews_batch());
}

// D11: `[ai.tools] review_always` keeps a matching batch under review.
fn always(patterns: &[&str]) -> crate::core::ai::config::ReviewAlways {
    let list: Vec<String> = patterns.iter().map(|p| format!("{p:?}")).collect();
    let text = format!("[ai.tools]\nreview_always = [{}]\n", list.join(", "));
    let mut problems = Vec::new();
    let table: toml::Table = text.parse().unwrap();
    let config = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    assert!(problems.is_empty(), "{problems:?}");
    config.review_always().clone()
}

#[test]
fn a_row_matching_a_user_pattern_asks_and_the_others_do_not() {
    let c = holding(1);
    let mut c = c;
    c.origin_cwd = Some("/home/u/proj".into());
    let batch = review_of(&[("docs/a.md", "x\n", false), ("src/b.rs", "x\n", false)]);
    assert!(
        c.asks_always(&batch, &always(&["DOCS/*"])),
        "one row is enough, case ignored"
    );
    assert!(!c.asks_always(&batch, &always(&["lib/*", "*.sql"])));
    assert!(!c.asks_always(&batch, &always(&[])));
    // Relative to the chat folder: the absolute text is not what is matched.
    assert!(!c.asks_always(&batch, &always(&["home/**"])));
    assert!(c.asks_always(&batch, &always(&["**/b.rs"])));
}

#[test]
fn a_row_outside_the_folder_asks_when_any_pattern_is_set() {
    let mut c = holding(1);
    c.origin_cwd = Some("/home/u/other".into());
    let batch = review_of(&[("a.txt", "x\n", false)]);
    assert!(
        c.asks_always(&batch, &always(&["nope"])),
        "no relative path: ask"
    );
    assert!(
        !c.asks_always(&batch, &always(&[])),
        "no pattern: as before"
    );
}
