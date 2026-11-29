//! The batches applied without review are kept for `/applied` (chat-write-grant
//! D13): in memory, for this conversation only.

use super::{
    applied::{APPLIED_CAPPED, MAX_APPLIED},
    auto_apply_tests::holding,
    engine::{CallId, ToolStatus},
    review_view::testing::{numbered, review_of},
    state_tests::systems,
    *,
};

fn plain() -> std::sync::Arc<review::BatchReview> {
    review_of(&[("a.txt", "x\n", false)])
}

#[test]
fn an_applied_batch_keeps_its_line_and_every_entry() {
    let mut c = holding(1);
    assert!(c.applied().is_empty());
    let files: Vec<(String, &str, bool)> = (0..12)
        .map(|i| (format!("f{i}.txt"), "x\n", false))
        .collect();
    let refs: Vec<(&str, &str, bool)> =
        files.iter().map(|(p, t, b)| (p.as_str(), *t, *b)).collect();
    c.start_auto_apply(1, CallId(5), review_of(&refs));
    c.auto_apply_over(1, CallId(5), ToolStatus::Ok, "applied");
    let [kept] = c.applied() else {
        panic!("one batch kept: {:?}", c.applied().len());
    };
    assert!(kept.line.starts_with("applied without review: "));
    assert!(kept.line.ends_with("+2 more"), "{}", kept.line);
    assert_eq!(kept.review.doc().entries().len(), 12);
}

#[test]
fn a_batch_that_did_not_apply_is_not_kept() {
    let mut c = holding(1);
    c.start_auto_apply(1, CallId(5), plain());
    c.auto_apply_over(1, CallId(5), ToolStatus::Error, "drifted");
    assert!(c.applied().is_empty());
}

#[test]
fn a_late_result_lands_in_the_list_only_when_it_applied() {
    let mut c = holding(3);
    c.start_auto_apply(3, CallId(2), plain());
    c.auto_apply_turn_over(3);
    c.auto_apply_over(3, CallId(2), ToolStatus::Ok, "applied");
    assert_eq!(c.applied().len(), 1);
    c.start_auto_apply(3, CallId(4), numbered(3));
    c.auto_apply_turn_over(3);
    c.auto_apply_over(3, CallId(4), ToolStatus::Error, "drifted");
    assert_eq!(c.applied().len(), 1);
}

#[test]
fn a_new_or_resumed_conversation_drops_them_and_a_late_result_of_the_old_one_stays_out() {
    let mut c = holding(1);
    c.start_auto_apply(1, CallId(5), plain());
    c.auto_apply_over(1, CallId(5), ToolStatus::Ok, "applied");
    c.start_auto_apply(1, CallId(6), plain());
    c.end_auto_apply_for_conversation("a new conversation was started");
    assert!(c.applied().is_empty());
    c.auto_apply_over(1, CallId(6), ToolStatus::Ok, "applied");
    assert!(c.applied().is_empty(), "it belongs to the old conversation");
}

#[test]
fn only_the_last_fifty_are_kept_and_the_cap_is_said_once() {
    let mut c = holding(1);
    for n in 0..52u64 {
        let name = format!("f{n}.txt");
        c.start_auto_apply(
            1,
            CallId(n + 10),
            review_of(&[(name.as_str(), "x\n", false)]),
        );
        c.auto_apply_over(1, CallId(n + 10), ToolStatus::Ok, "applied");
    }
    assert_eq!(c.applied().len(), MAX_APPLIED);
    assert!(c.applied()[0].line.contains("f2.txt"), "oldest two dropped");
    assert!(c.applied()[MAX_APPLIED - 1].line.contains("f51.txt"));
    let said = systems(&c).iter().filter(|l| **l == APPLIED_CAPPED).count();
    assert_eq!(said, 1, "said once");
    c.end_auto_apply_for_conversation("a new conversation was started");
    assert_eq!(c.applied().len(), 0);
}
