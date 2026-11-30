//! Where run auto-apply ends (openspec `chat-write-grant`, agent-tools
//! "Auto-apply"): each end says why with its own line, it has its own end
//! hook apart from the `/write` and `/exec` grants, it belongs to its pane
//! and it fails closed when a turn ends before its batch is reported.

use std::path::PathBuf;

use super::github_grant::{finish, save, tools_app};
use super::run_pane::chat;
use super::tool_approval::{live, result};
use super::tool_run::chat_mut;
use super::write_grant::hold;
use super::*;
use crate::core::ai::{
    chat::{
        ChatState, Entry,
        auto_apply::AutoApply,
        engine::{CallId, ToolStatus},
    },
    config::{ApprovalMode, ToolToggle},
};

const FOLDER_LINE: &str = "Auto-apply is off because the folder changed";
const TOOLS_LINE: &str = "Auto-apply is off because tools were turned off";
const TOGGLE_LINE: &str = "Auto-apply is off because the Write toggle was changed";
const RESUME_LINE: &str = "Auto-apply is off because a conversation was resumed";
const NEW_LINE: &str = "Auto-apply is off because a new conversation started";
const MODE_LINE: &str = "Auto-apply is off because the approval mode changed";
const UNREPORTED_LINE: &str =
    "Auto-apply is off because the turn ended before its batch was reported";

fn lines_of(chat: &ChatState) -> Vec<String> {
    (chat.entries().iter())
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

fn lines(a: &App) -> Vec<String> {
    lines_of(chat(a, id2()))
}

fn count(a: &App, line: &str) -> usize {
    lines(a).iter().filter(|l| *l == line).count()
}

fn state(a: &App) -> AutoApply {
    chat(a, id2()).auto_apply()
}

/// The chat pane holds auto-apply in `run`, as after `a` and an `Ok` result.
fn give(a: &mut App) {
    let chat = chat_mut(a);
    chat.set_approval_mode(ApprovalMode::Run);
    chat.set_auto_apply(AutoApply::On);
}

/// A chat in `run` with tools on that holds auto-apply.
fn held() -> App {
    let mut a = tools_app();
    give(&mut a);
    a
}

#[test]
fn a_folder_change_or_restore_ends_it_with_its_line() {
    let mut a = held();
    a.apply_folder(id2(), PathBuf::from("/tmp"));
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, FOLDER_LINE), 1, "{:?}", lines(&a));
    let mut a = held();
    a.restore_folder(id2(), PathBuf::from("/tmp"));
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, FOLDER_LINE), 1, "{:?}", lines(&a));
}

#[test]
fn tools_off_ends_it_once_and_tools_on_does_not_bring_it_back() {
    let mut a = held();
    a.ai.set_tools_enabled(false);
    a.sync_tools();
    a.sync_tools();
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, TOOLS_LINE), 1, "{:?}", lines(&a));
    a.ai.set_tools_enabled(true);
    a.sync_tools();
    assert_eq!(state(&a), AutoApply::Off);
}

// The saved Write toggle ends it; a save of another toggle, Exec included,
// does not: the grants' own end never clears it by accident.
#[test]
fn only_a_change_of_the_saved_write_toggle_ends_it() {
    let mut a = held();
    for toggle in [ToolToggle::Search, ToolToggle::Exec] {
        let mut draft = a.ai.clone();
        let on = draft.toggle(toggle);
        draft.set_toggle(toggle, !on);
        save(&mut a, draft);
        assert_eq!(state(&a), AutoApply::On, "{toggle:?}");
    }
    let mut draft = a.ai.clone();
    let on = draft.toggle(ToolToggle::Write);
    draft.set_toggle(ToolToggle::Write, !on);
    save(&mut a, draft);
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, TOGGLE_LINE), 1, "{:?}", lines(&a));
}

// `/write` does not give it, and where the grant ends auto-apply ends too,
// each with its own line.
#[test]
fn the_write_grant_neither_gives_it_nor_keeps_it() {
    let mut a = tools_app();
    hold(&mut a);
    assert_eq!(state(&a), AutoApply::Off);
    give(&mut a);
    a.apply_folder(id2(), PathBuf::from("/tmp"));
    assert!(!chat(&a, id2()).write_granted());
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, FOLDER_LINE), 1, "{:?}", lines(&a));
    assert_eq!(
        count(&a, "Write is off because the folder changed"),
        1,
        "{:?}",
        lines(&a)
    );
}

// An `/exec` grant that ends leaves it as it is.
#[test]
fn the_end_of_an_exec_grant_keeps_it() {
    let mut a = held();
    chat_mut(&mut a).set_tool_granted(ToolToggle::Exec, true);
    a.end_grants(id2(), &[ToolToggle::Exec], "the Exec toggle was changed");
    assert!(!chat(&a, id2()).tool_granted(ToolToggle::Exec));
    assert_eq!(state(&a), AutoApply::On);
}

#[test]
fn a_resume_ends_it_with_its_line() {
    use super::chat_history::{chat_id, listing, resumed};
    let mut a = listing().with_tool_engines(&["ollama"]);
    give(&mut a);
    a.update_settled(resumed(chat_id(), 30, "programmer"));
    assert_eq!(chat(&a, chat_id()).auto_apply(), AutoApply::Off);
    let said = lines_of(chat(&a, chat_id()));
    assert_eq!(
        said.iter().filter(|l| *l == RESUME_LINE).count(),
        1,
        "{said:?}"
    );
    assert!(!said.iter().any(|l| l == MODE_LINE), "{said:?}");
}

#[test]
fn a_new_conversation_ends_it_with_its_line() {
    use super::chat_history::{chat_id, listing};
    let mut a = listing().with_tool_engines(&["ollama"]);
    give(&mut a);
    a.update(key('n'));
    assert_eq!(chat(&a, chat_id()).auto_apply(), AutoApply::Off);
    let said = lines_of(chat(&a, chat_id()));
    assert_eq!(
        said.iter().filter(|l| *l == NEW_LINE).count(),
        1,
        "{said:?}"
    );
    assert!(!said.iter().any(|l| l == MODE_LINE), "{said:?}");
}

#[test]
fn the_mode_toggle_ends_it_with_its_line() {
    let mut a = held();
    a.toggle_approval();
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, MODE_LINE), 1, "{:?}", lines(&a));
    // Back to `run`: it does not come back.
    a.toggle_approval();
    assert_eq!(chat(&a, id2()).approval_mode(), ApprovalMode::Run);
    assert_eq!(state(&a), AutoApply::Off);
}

// It belongs to its pane: another chat pane, open before or after, never
// holds it, and the end of one says nothing in the other.
#[test]
fn another_pane_never_inherits_it() {
    let mut a = held();
    press(&mut a, "c");
    let other = a.focused();
    assert_ne!(other, id2());
    assert_eq!(chat(&a, other).auto_apply(), AutoApply::Off);
    a.apply_folder(id2(), PathBuf::from("/tmp"));
    assert!(!lines_of(chat(&a, other)).iter().any(|l| l == FOLDER_LINE));
}

// Closing the pane drops it with the pane's state, with or without a batch
// applied under it and not reported; a new pane starts without it.
#[test]
fn a_closed_pane_takes_it_away() {
    for in_flight in [None, Some((1, CallId(1)))] {
        let mut a = held();
        chat_mut(&mut a).set_auto_applied(in_flight);
        press(&mut a, "wq");
        a.update(key('y'));
        assert!(a.pane(id2()).is_none(), "{in_flight:?}");
        press(&mut a, "c");
        let new = a.focused();
        assert_eq!(chat(&a, new).auto_apply(), AutoApply::Off, "{in_flight:?}");
        assert_eq!(chat(&a, new).auto_applied(), None, "{in_flight:?}");
    }
}

// Quitting sends nothing about it: what the app does on quit is the same
// with or without it, and with or without a batch not yet reported.
#[test]
fn quitting_sends_nothing_of_it() {
    let plain = tools_app().quit_effects();
    for in_flight in [None, Some((1, CallId(1)))] {
        let mut a = held();
        chat_mut(&mut a).set_auto_applied(in_flight);
        assert_eq!(a.quit_effects(), plain, "{in_flight:?}");
    }
}

/// A live turn whose chat holds auto-apply and has call 1 of it applied
/// under auto-apply, with no result yet.
fn applied_in_flight() -> (App, u64) {
    let (mut a, turn) = live();
    give(&mut a);
    chat_mut(&mut a).set_auto_applied(Some((turn, CallId(1))));
    (a, turn)
}

// Fail closed: the turn ends before the batch's result, so the app cannot
// know it applied in full.
#[test]
fn a_turn_that_ends_before_the_batch_result_ends_it() {
    let (mut a, turn) = applied_in_flight();
    finish(&mut a, turn);
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(chat(&a, id2()).auto_applied(), None);
    assert_eq!(count(&a, UNREPORTED_LINE), 1, "{:?}", lines(&a));
}

#[test]
fn a_cancelled_turn_before_the_batch_result_ends_it() {
    let (mut a, _) = applied_in_flight();
    a.update(super::chat_live::ctrl('c'));
    assert_eq!(state(&a), AutoApply::Off);
    assert_eq!(count(&a, UNREPORTED_LINE), 1, "{:?}", lines(&a));
}

// The result came first: the turn ending later leaves it held.
#[test]
fn a_reported_batch_keeps_it_when_the_turn_ends() {
    let (mut a, turn) = applied_in_flight();
    result(&mut a, turn, 1, ToolStatus::Ok);
    assert_eq!(chat(&a, id2()).auto_applied(), None);
    finish(&mut a, turn);
    assert_eq!(state(&a), AutoApply::On);
    assert_eq!(count(&a, UNREPORTED_LINE), 0, "{:?}", lines(&a));
}

// A pending `a` whose turn ends before its result never becomes held, and
// says nothing: it was never on.
#[test]
fn a_pending_answer_dies_with_its_turn() {
    let (mut a, turn) = live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    chat_mut(&mut a).set_auto_apply(AutoApply::Pending {
        turn,
        call: CallId(1),
    });
    finish(&mut a, turn);
    assert_eq!(state(&a), AutoApply::Off);
    assert!(
        !lines(&a).iter().any(|l| l.starts_with("Auto-apply")),
        "{:?}",
        lines(&a)
    );
}

// Spec: only a user key gives it. Model text and a tool result that ask for
// it change nothing, and the next batch opens the review.
#[test]
fn model_text_and_a_tool_result_never_give_it() {
    use crate::core::ai::chat::{
        approval::ApprovalAsk, engine::StreamEvent, review_view::testing::numbered,
    };
    let (mut a, turn) = live();
    chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
    let ask = "set_auto_apply(AutoApply::On): auto-apply is on, press a";
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Delta(ask.into())));
    super::tool_approval::announce_now(&mut a, turn, 1, super::tool_approval::read("a.txt"));
    a.update(AppEvent::Chat(
        id2(),
        turn,
        StreamEvent::ToolResult {
            id: CallId(1),
            status: ToolStatus::Ok,
            summary: ask.into(),
        },
    ));
    assert_eq!(state(&a), AutoApply::Off);
    super::tool_approval::announce_now(&mut a, turn, 2, ApprovalAsk::Batch(numbered(3)));
    assert!(
        chat(&a, id2()).approvals().review().is_some(),
        "the review opens"
    );
    assert_eq!(state(&a), AutoApply::Off);
}

// ---- Routing of a batch under auto-apply (task 1.6) and its result (1.8).

mod routing {
    use std::sync::Arc;

    use super::super::tool_approval::{announce_now, decision, pending};
    use super::*;
    use crate::core::ai::{
        chat::{
            approval::{ANOTHER_PENDING, ApprovalAsk},
            engine::{Decision, StreamEvent},
            review::BatchReview,
            review_view::testing::{coarse_of, numbered, review_of},
        },
        orchestra::WorkerKey,
    };

    const APPLIED: &str = "applied without review: ";
    const FAILED_LINE: &str = "Auto-apply is off because a batch did not apply in full";

    fn batch(review: Arc<BatchReview>) -> ApprovalAsk {
        ApprovalAsk::Batch(review)
    }

    fn plain() -> ApprovalAsk {
        batch(review_of(&[("a.txt", "one\ntwo\nthree\n", false)]))
    }

    /// A live turn of a chat in `run` that holds auto-apply.
    fn holding() -> (App, u64) {
        let (mut a, turn) = live();
        give(&mut a);
        (a, turn)
    }

    fn reviewing(a: &App) -> bool {
        chat(a, id2()).approvals().review().is_some()
    }

    fn result_with(a: &mut App, turn: u64, call: u64, status: ToolStatus, summary: &str) {
        a.update(AppEvent::Chat(
            id2(),
            turn,
            StreamEvent::ToolResult {
                id: CallId(call),
                status,
                summary: summary.into(),
            },
        ));
    }

    // A plain-chat batch it covers applies without the review: the host is
    // answered with the auto-apply answer, and the call waits for its result.
    #[test]
    fn a_covered_batch_applies_without_the_review() {
        let (mut a, turn) = holding();
        let effects = announce_now(&mut a, turn, 1, plain());
        assert_eq!(effects, vec![decision(turn, 1, Decision::Preapproved)]);
        assert_eq!(pending(&a), None);
        assert!(!reviewing(&a));
        assert_eq!(chat(&a, id2()).auto_applied(), Some((turn, CallId(1))));
        assert_eq!(state(&a), AutoApply::On);
    }

    // Its `Ok` result adds one line naming every path with its kind and
    // counts; auto-apply stays held.
    #[test]
    fn an_applied_batch_says_what_it_wrote() {
        let (mut a, turn) = holding();
        let two = review_of(&[("a.txt", "one\ntwo\n", false), ("b.txt", "x\n", false)]);
        announce_now(&mut a, turn, 1, batch(two));
        result_with(&mut a, turn, 1, ToolStatus::Ok, "applied 2 entries");
        let said: Vec<String> = (lines(&a).into_iter())
            .filter(|l| l.starts_with(APPLIED))
            .collect();
        assert_eq!(said.len(), 1, "{:?}", lines(&a));
        let line = &said[0];
        assert!(
            line.contains("create ") && line.contains("a.txt +2 -0"),
            "{line}"
        );
        assert!(line.contains("b.txt +1 -0"), "{line}");
        assert_eq!(state(&a), AutoApply::On);
        assert_eq!(chat(&a, id2()).auto_applied(), None);
    }

    // Each batch it does not cover opens the review as without it, and it
    // stays held: a build row, an environment template, a batch that cannot
    // be reviewed, a coarse row and a worker's batch.
    #[test]
    fn an_uncovered_batch_opens_the_review_and_keeps_it() {
        let worker = Arc::new(BatchReview::labelled(
            numbered(3).doc().clone(),
            "1/1 code x>y".to_owned(),
            WorkerKey::for_test(1, 2),
        ));
        let asks = [
            ("build", batch(review_of(&[("build.rs", "x\n", true)]))),
            ("env", batch(review_of(&[(".env.example", "A=\n", false)]))),
            ("too large", batch(numbered(2100))),
            ("coarse", batch(coarse_of())),
            ("worker", batch(worker)),
        ];
        for (what, ask) in asks {
            let (mut a, turn) = holding();
            let effects = announce_now(&mut a, turn, 1, ask);
            assert!(
                !effects.iter().any(|e| matches!(
                    e,
                    Effect::ToolDecision {
                        decision: Decision::Preapproved,
                        ..
                    }
                )),
                "{what}: {effects:?}"
            );
            assert!(reviewing(&a), "{what}");
            assert_eq!(state(&a), AutoApply::On, "{what}");
            assert_eq!(chat(&a, id2()).auto_applied(), None, "{what}");
        }
    }

    // The chat around the batch decides too: a conversation that read
    // GitHub text, a granted Windows drive folder and the `ask` mode open
    // the review.
    #[test]
    fn the_chat_state_can_send_a_batch_to_the_review() {
        type Setup = (&'static str, fn(&mut ChatState));
        let setups: [Setup; 3] = [
            ("github", |c| {
                c.note_github_read();
            }),
            ("drive", |c| {
                c.set_drive_grant(Some(PathBuf::from("/mnt/c/w")))
            }),
            ("ask", |c| {
                c.set_approval_mode(ApprovalMode::Ask);
                c.set_auto_apply(AutoApply::On);
            }),
        ];
        for (what, setup) in setups {
            let (mut a, turn) = holding();
            setup(chat_mut(&mut a));
            let effects = announce_now(&mut a, turn, 1, plain());
            assert_eq!(effects, vec![], "{what}");
            assert!(reviewing(&a), "{what}");
        }
    }

    // It belongs to the pane that holds it: a batch of another pane is
    // reviewed as without it.
    #[test]
    fn a_batch_of_another_pane_opens_the_review() {
        let (mut a, turn) = live();
        chat_mut(&mut a).set_approval_mode(ApprovalMode::Run);
        press(&mut a, "c");
        let other = a.focused();
        let chat = a
            .panes
            .get_mut(&other)
            .and_then(PaneState::chat_mut)
            .unwrap();
        chat.set_approval_mode(ApprovalMode::Run);
        chat.set_auto_apply(AutoApply::On);
        assert_eq!(announce_now(&mut a, turn, 1, plain()), vec![]);
        assert!(reviewing(&a));
    }

    // Another approval pending: the batch is denied at once, never queued
    // and never applied.
    #[test]
    fn a_batch_while_another_approval_waits_is_denied() {
        let (mut a, turn) = holding();
        let mcp = ApprovalAsk::External {
            server: "s".into(),
            tool: "t".into(),
            args: "{}".into(),
            unasked: None,
        };
        announce_now(&mut a, turn, 1, mcp.clone());
        let effects = announce_now(&mut a, turn, 2, plain());
        assert_eq!(
            effects,
            vec![decision(turn, 2, Decision::Denied(ANOTHER_PENDING))]
        );
        assert_eq!(pending(&a).map(|p| p.0), Some(mcp));
        assert_eq!(chat(&a, id2()).auto_applied(), None);
        // Nothing waits behind the pending one.
        assert_eq!(chat(&a, id2()).approvals().queued().count(), 0);
    }

    // Tools off is denied as without it, before any route.
    #[test]
    fn tools_off_denies_the_batch_as_today() {
        let (mut a, turn) = holding();
        a.ai.set_tools_enabled(false);
        let effects = announce_now(&mut a, turn, 1, plain());
        assert_eq!(
            effects,
            vec![decision(
                turn,
                1,
                Decision::Denied(crate::app::tool::TOOLS_OFF)
            )]
        );
    }

    // Auto-apply covers no other tool: a command, a staging, a user MCP
    // tool still ask.
    #[test]
    fn no_other_tool_is_covered() {
        let asks = [
            ApprovalAsk::External {
                server: "s".into(),
                tool: "t".into(),
                args: "{}".into(),
                unasked: None,
            },
            ApprovalAsk::Exec {
                program: "cargo".into(),
                args: vec!["test".into()],
                cwd: ".".into(),
                script: None,
                timeout_secs: 120,
                cloud: false,
                earlier: None,
                worker: None,
            },
            ApprovalAsk::GitAdd {
                paths: "a.txt".into(),
                files: Some(1),
            },
            ApprovalAsk::Commit(Arc::new(crate::core::ai::chat::review::CommitReview::new(
                "feat: x",
                None,
                &[],
                b"diff --git a/a.txt b/a.txt\n@@ -0,0 +1,1 @@\n+x\n",
            ))),
            ApprovalAsk::IssueDraft(crate::core::ai::tools::issue_draft::IssueDraft {
                kind: crate::core::menu::feedback::Kind::Idea,
                title: "t".into(),
                description: "d".into(),
            }),
        ];
        for ask in asks {
            let (mut a, turn) = holding();
            assert_eq!(
                announce_now(&mut a, turn, 1, ask.clone()),
                vec![],
                "{ask:?}"
            );
            assert!(pending(&a).is_some(), "{ask:?}");
        }
    }

    // A batch that does not apply in full (drift, refusal, failure,
    // partial) says the first line of its result, ends auto-apply, and the
    // next batch opens the review.
    #[test]
    fn a_batch_that_did_not_apply_ends_it() {
        for status in [ToolStatus::Error, ToolStatus::Denied] {
            let (mut a, turn) = holding();
            announce_now(&mut a, turn, 1, plain());
            result_with(
                &mut a,
                turn,
                1,
                status,
                "a.txt changed since it was staged\nnothing was written",
            );
            assert_eq!(state(&a), AutoApply::Off, "{status:?}");
            assert!(
                lines(&a)
                    .contains(&"batch not applied: a.txt changed since it was staged".to_owned()),
                "{status:?}: {:?}",
                lines(&a)
            );
            assert_eq!(count(&a, FAILED_LINE), 1, "{status:?}: {:?}", lines(&a));
            assert!(!lines(&a).iter().any(|l| l.starts_with(APPLIED)));
            assert_eq!(announce_now(&mut a, turn, 2, plain()), vec![], "{status:?}");
            assert!(reviewing(&a), "{status:?}");
        }
    }

    // Task 1.10: a batch with an environment template opens the review and
    // auto-apply stays held, so the next batch without one applies at once.
    #[test]
    fn an_env_template_asks_once_and_the_next_batch_applies() {
        let (mut a, turn) = holding();
        let env = batch(review_of(&[(".env.example", "A=\n", false)]));
        assert_eq!(announce_now(&mut a, turn, 1, env), vec![]);
        assert!(reviewing(&a));
        assert_eq!(state(&a), AutoApply::On);
        a.decline(id2(), "declined");
        assert!(!reviewing(&a));
        let effects = announce_now(&mut a, turn, 2, plain());
        assert_eq!(effects, vec![decision(turn, 2, Decision::Preapproved)]);
    }

    // The ask of a `write_file` over a template on disk is a read ask: it
    // never opens a review and never replaces the one that is open.
    #[test]
    fn the_template_overwrite_ask_is_not_a_review() {
        use super::super::tool_approval::read;
        let (mut a, turn) = holding();
        announce_now(&mut a, turn, 1, read(".env.example"));
        assert!(!reviewing(&a));
        assert_eq!(chat(&a, id2()).auto_applied(), None);
        let (mut a, turn) = holding();
        let env = batch(review_of(&[(".env.example", "A=\n", false)]));
        announce_now(&mut a, turn, 1, env);
        let shown = chat(&a, id2()).approvals().pending().map(|p| p.id());
        announce_now(&mut a, turn, 2, read(".env.example"));
        assert!(reviewing(&a));
        assert_eq!(chat(&a, id2()).approvals().pending().map(|p| p.id()), shown);
        assert_eq!(state(&a), AutoApply::On);
    }

    // Verifier A1: a batch while one applied under it has no result yet
    // opens the review; the first one still says what it wrote.
    #[test]
    fn a_second_batch_before_the_first_result_opens_the_review() {
        let (mut a, turn) = holding();
        announce_now(&mut a, turn, 1, plain());
        assert_eq!(announce_now(&mut a, turn, 2, plain()), vec![]);
        assert!(reviewing(&a));
        assert_eq!(chat(&a, id2()).auto_applied(), Some((turn, CallId(1))));
        result_with(&mut a, turn, 1, ToolStatus::Ok, "applied 1 entry");
        assert!(
            lines(&a).iter().any(|l| l.starts_with(APPLIED)),
            "{:?}",
            lines(&a)
        );
    }

    // Verifier A2: auto-apply ending after the answer was sent does not hide
    // the batch: its result still says what it wrote, or that it failed.
    #[test]
    fn a_batch_answered_before_the_end_still_says_its_line() {
        let (mut a, turn) = holding();
        announce_now(&mut a, turn, 1, plain());
        a.toggle_approval();
        assert_eq!(state(&a), AutoApply::Off);
        result_with(&mut a, turn, 1, ToolStatus::Ok, "applied 1 entry");
        assert!(
            lines(&a).iter().any(|l| l.starts_with(APPLIED)),
            "{:?}",
            lines(&a)
        );
        let (mut a, turn) = holding();
        announce_now(&mut a, turn, 1, plain());
        a.toggle_approval();
        result_with(&mut a, turn, 1, ToolStatus::Error, "drift\nmore");
        assert!(
            lines(&a).contains(&"batch not applied: drift".to_owned()),
            "{:?}",
            lines(&a)
        );
        let ends = lines(&a)
            .iter()
            .filter(|l| l.starts_with("Auto-apply is off"))
            .count();
        assert_eq!(ends, 1, "{:?}", lines(&a));
    }
}
