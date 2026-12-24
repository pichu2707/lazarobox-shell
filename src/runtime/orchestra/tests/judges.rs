//! The acceptance judges inside the review (acceptance-judges S2a): the level
//! of a batch, the judge workers, the consent once per run and the lines.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::*;
use crate::core::ai::{chat::prompts::judge_builtin, orchestra::judge::JudgeLevel};
use crate::runtime::tools::Judges;

fn is_judge(request: &ChatRequest) -> bool {
    user_of(request).starts_with("Acceptance judge:")
}

/// How many criteria the judge's prompt names.
fn criteria_of(request: &ChatRequest) -> usize {
    let text = user_of(request);
    let word = text.split("against these ").nth(1).unwrap_or("1");
    word.split(' ')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1)
}

/// A judge text over `count` criteria: every one `met`, or `C1` not met at
/// `src/a.rs:4-6`, or the unverified one.
fn text_of(count: usize, how: &str) -> &'static str {
    let rows: String = (1..=count)
        .map(|n| match (how, n) {
            ("fail", 1) => "CRITERION C1 not met | the pin is missing\n".to_owned(),
            ("unverified", 1) => "CRITERION C1 unknown | tests not seen\n".to_owned(),
            _ => format!("CRITERION C{n} met | seen in the diff\n"),
        })
        .collect();
    let tail = match how {
        "fail" => "FINDING C1 | at: src/a.rs:4-6 | the pin is missing\nVERDICT fail",
        _ => "VERDICT pass",
    };
    Box::leak(format!("{rows}{tail}").into_boxed_str())
}

fn passes(request: &ChatRequest) -> Option<&'static str> {
    if is_judge(request) {
        Some(text_of(criteria_of(request), "pass"))
    } else {
        quiet(request)
    }
}

fn fails(request: &ChatRequest) -> Option<&'static str> {
    if is_judge(request) {
        Some(text_of(criteria_of(request), "fail"))
    } else if is_correction(request) {
        Some("staged the fix")
    } else if is_refuter(request) {
        Some("CLAIM 1 refuted: fixed")
    } else {
        quiet(request)
    }
}

fn unverified(request: &ChatRequest) -> Option<&'static str> {
    if is_judge(request) {
        Some(text_of(criteria_of(request), "unverified"))
    } else {
        quiet(request)
    }
}

static SPLIT: AtomicUsize = AtomicUsize::new(0);

/// The first judge to ask passes, the second fails.
fn split(request: &ChatRequest) -> Option<&'static str> {
    if is_judge(request) {
        let how = if SPLIT.fetch_add(1, Ordering::SeqCst) == 0 {
            "pass"
        } else {
            "fail"
        };
        Some(text_of(criteria_of(request), how))
    } else {
        quiet(request)
    }
}

fn small_change() -> Vec<Change> {
    vec![Change {
        path: "src/a.rs".to_owned(),
        size: Some(1),
        hash: "h".to_owned(),
        applied: false,
    }]
}

/// What a judged batch runs with: the changes, the lens answer, the run's
/// judge consent (`None`: not answered) and what is staged after a correction.
struct Batch {
    changes: Vec<Change>,
    answered: Answered,
    consent: Option<bool>,
    restage: Option<Restage>,
    roster: Roster,
    /// The roster of a menu save made once the code worker is running.
    saved: Option<Roster>,
    diff: fn() -> StagedDiff,
    /// Corrections the worker already spent.
    spent: u32,
    /// Norm files written in the run's origin before it starts.
    norms: Vec<(&'static str, String)>,
    /// Folders made in place of a norm file.
    folders: Vec<&'static str>,
}

impl Batch {
    fn one(consent: Option<bool>) -> Self {
        Self {
            changes: small_change(),
            answered: Answered::Judges,
            consent,
            restage: None,
            roster: codex_both(),
            saved: None,
            diff: staged_text,
            spent: 0,
            norms: Vec::new(),
            folders: Vec::new(),
        }
    }

    fn high(answered: Answered, consent: Option<bool>) -> Self {
        Self {
            changes: lock_change(),
            answered,
            consent,
            restage: Some(restaged_differently),
            roster: codex_both(),
            saved: None,
            diff: staged_text,
            spent: 0,
            norms: Vec::new(),
            folders: Vec::new(),
        }
    }

    async fn run(self, by: fn(&ChatRequest) -> Option<&'static str>) -> (Lab, RunId, OrchHandle) {
        let lab = lab_with(Script::By(by), |m, home| {
            for (name, text) in &self.norms {
                std::fs::write(home.join(name), text).unwrap();
            }
            for name in &self.folders {
                std::fs::create_dir(home.join(name)).unwrap();
            }
            RunManager {
                scratch: |_| false,
                restage: self.restage,
                diff: Some(self.diff),
                ..tooled(m, home)
            }
        });
        let (run, handle) = lab.begin(lab.scope(self.roster, &[])).unwrap();
        handle.call(spawn(Task::Code, "write a")).await;
        lab.seen.first().await;
        if let Some(granted) = self.consent {
            handle.judges_answered(run, granted);
        }
        if let Some(saved) = self.saved {
            lab.manager.local_only_on(pane(), saved, |_, _| false);
        }
        let worker = WorkerId(1);
        lab.manager.on_run(pane(), run, |live| {
            live.review.corrections.insert(worker, self.spent);
        });
        let assessment = handle.assess(run, &self.changes);
        let done = handle.review(run, WorkerId(1), self.changes, assessment, self.answered);
        let ended = timeout(Duration::from_secs(10), done).await;
        assert!(ended.expect("the review ended").is_ok());
        (lab, run, handle)
    }
}

fn judge_requests(lab: &Lab) -> Vec<ChatRequest> {
    let all = lab.seen.requests();
    all.into_iter().filter(is_judge).collect()
}

fn said(lab: &mut Lab) -> Vec<String> {
    review_lines(lab)
}

// Spec (The gate is wider than before; Read-only goal gets none): the level
// of a low-tier one-file batch is one judge, and a read-only goal gets none.
#[tokio::test]
async fn the_run_manager_gives_a_low_tier_batch_one_judge_and_a_read_only_goal_none() {
    let lab = lab(Script::Hang);
    let (run, handle) = lab.begin(lab.scope(codex_both(), &[])).unwrap();
    let changes = small_change();
    let assessment = handle.assess(run, &changes);
    assert_eq!(assessment.tier, Tier::Passive);
    assert_eq!(
        handle.judge_level(run, &changes, &assessment),
        JudgeLevel::One
    );
    let two = lock_change();
    let high = handle.assess(run, &two);
    assert_eq!(handle.judge_level(run, &two, &high), JudgeLevel::Two);
    lab.manager
        .on_run(pane(), run, |live| live.run.read_only_for_tests())
        .unwrap();
    assert_eq!(
        handle.judge_level(run, &changes, &assessment),
        JudgeLevel::None
    );
}

// Spec (Consent once per run): the answer is kept for the run; an unanswered
// run says what to ask with; a decline is said once.
#[tokio::test]
async fn the_run_keeps_the_judge_consent_and_says_the_decline_once() {
    let mut lab = lab(Script::Hang);
    let (run, handle) = lab.begin(lab.scope(codex_both(), &[])).unwrap();
    let Judges::Ask(text) = handle.judges(run) else {
        panic!("nothing was answered yet");
    };
    assert!(
        text.contains("codex") && text.contains("one judge"),
        "{text}"
    );
    handle.judges_answered(run, true);
    assert_eq!(handle.judges(run), Judges::Granted);
    handle.judges_answered(run, false);
    assert_eq!(handle.judges(run), Judges::Declined);
    let declined: Vec<_> = said(&mut lab)
        .into_iter()
        .filter(|line| line.contains("declined"))
        .collect();
    assert_eq!(declined.len(), 1, "{declined:?}");
}

// Spec (Judge workers are read-only; Which model judges): one judge on the
// review assignment, no lens, the level line before its verdict, and the pass
// line.
#[tokio::test]
async fn level_one_runs_one_read_only_judge_and_says_what_it_did() {
    let (mut lab, run, _h) = Batch::one(Some(true)).run(passes).await;
    let judges = judge_requests(&lab);
    assert_eq!(judges.len(), 1);
    assert_eq!(lab.seen.requests().iter().filter(|r| is_lens(r)).count(), 0);
    // A judge has a proposer: no git (#973).
    assert_eq!(
        judges[0].families,
        Toolset::ReadOnly
            .families()
            .without(Family::Git)
            .without(Family::GitBranch)
            .without(Family::GitStage)
    );
    assert_eq!(judges[0].system, judge_builtin(Profile::Programmer));
    assert!(user_of(&judges[0]).contains("<untrusted"), "wrapped");
    let lines = said(&mut lab);
    let at = |needle: &str| lines.iter().position(|l| l.contains(needle));
    let level = at("judge: one judge");
    let verdict = at("judge 1/1: pass \u{b7} 5 criteria met");
    assert!(level < verdict && verdict.is_some(), "{lines:?}");
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::Clean));
    assert_eq!(kept[0].review.rounds().len(), 1);
    assert!(kept[0].review.judging().is_some_and(|j| j.granted));
}

// J14: a pass that could not verify a criterion says so, and still waits.
#[tokio::test]
async fn a_pass_with_an_unverified_criterion_names_it_in_its_line() {
    let (mut lab, _run, _h) = Batch::one(Some(true)).run(unverified).await;
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l == "judge 1/1: pass \u{b7} 4 met, 1 unverified (C1: tests not seen)"),
        "{lines:?}"
    );
}

// Spec (High tier runs both, one correction): lenses and judges start
// together, one correction covers a failed criterion, two judges on one model
// say they are not independent.
#[tokio::test]
async fn on_a_high_change_lenses_and_two_judges_run_and_one_correction_covers_both() {
    let (mut lab, run, _h) = Batch::high(Answered::Granted, Some(true)).run(fails).await;
    let requests = lab.seen.requests();
    assert_eq!(requests.iter().filter(|r| is_lens(r)).count(), 2);
    // Both failed, so both rule again over the corrected change.
    assert_eq!(judge_requests(&lab).len(), 4);
    assert_eq!(requests.iter().filter(|r| is_correction(r)).count(), 1);
    let lines = said(&mut lab);
    for want in [
        "judge: judges are not independent \u{b7} both on codex \u{203a} default",
        "judge 1/2: fail \u{b7} 1 of 5 criteria not met",
        "judge 1/2 \u{b7} C1 not met \u{b7} at: src/a.rs:4-6 \u{b7} the pin is missing",
        "judges agree: fail \u{b7} 1 criteria not met",
    ] {
        assert!(lines.iter().any(|l| l.contains(want)), "{want}: {lines:?}");
    }
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].review.rounds().len(), 2);
}

// Spec (Disagreement is visible and does not correct).
#[tokio::test]
async fn judges_that_disagree_start_no_correction_and_say_what_is_missing() {
    SPLIT.store(0, Ordering::SeqCst);
    let (mut lab, run, _h) = Batch::high(Answered::Granted, Some(true)).run(split).await;
    let requests = lab.seen.requests();
    assert_eq!(requests.iter().filter(|r| is_correction(r)).count(), 0);
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("judges disagree \u{b7} judge 1") && l.contains("missing:")),
        "{lines:?}"
    );
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::BlockersOpen));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("blocker(s) open") && l.contains("at: src/a.rs:4-6")),
        "{lines:?}"
    );
}

// Spec (Unavailable judge engine is visible): a refused judge is no verdict
// with its reason, and the review still ends.
#[tokio::test]
async fn a_refused_judge_is_no_verdict_with_its_reason_and_does_not_halt_the_review() {
    let assigned = [
        (Task::Orchestrate, "claude", "opus"),
        (Task::Code, "codex", "default"),
        (Task::Review, "gemini", "default"),
    ];
    let mut batch = Batch::one(Some(true));
    batch.roster = roster(
        &assigned,
        vec![found("claude", &[]), found("codex", &[])],
        JAIL,
    );
    let (mut lab, run, _h) = batch.run(passes).await;
    assert!(judge_requests(&lab).is_empty(), "nothing ran");
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("judge 1/1: no verdict \u{b7} refused (")),
        "{lines:?}"
    );
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::Incomplete));
}

// local-only-mode [S4], C1: a judge started after the save uses its roster:
// a cloud judge is no verdict with the engine guidance, and nothing runs.
#[tokio::test]
async fn a_judge_started_after_the_save_on_a_cloud_engine_is_refused() {
    let mut batch = Batch::one(Some(true));
    batch.saved = Some(local_only_roster());
    let (mut lab, _run, _h) = batch.run(passes).await;
    assert!(judge_requests(&lab).is_empty(), "nothing ran");
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l.starts_with("judge 1/1: no verdict \u{b7} refused (")
                && l.contains("local only")),
        "{lines:?}"
    );
}

// Spec (Declined leaves changes not judged): no judge runs, the batch is
// `not judged` and the receipt holds the decline.
#[tokio::test]
async fn a_declined_judge_consent_runs_no_judge_and_marks_the_batch_not_judged() {
    let (mut lab, run, _h) = Batch::one(Some(false)).run(passes).await;
    assert_eq!(lab.seen.requests().len(), 1, "only the code worker");
    let lines = said(&mut lab);
    assert!(lines.iter().any(|l| l.contains("not judged")), "{lines:?}");
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::NotReviewed));
    assert!(kept[0].review.judging().is_some_and(|j| !j.granted));
}

// Spec (Declining the lens consent does not cancel the judges).
#[tokio::test]
async fn a_declined_lens_consent_still_runs_the_judges() {
    let (mut lab, _run, _h) = Batch::high(Answered::Declined, Some(true))
        .run(passes)
        .await;
    let requests = lab.seen.requests();
    assert_eq!(requests.iter().filter(|r| is_lens(r)).count(), 0);
    assert_eq!(judge_requests(&lab).len(), 2);
    let lines = said(&mut lab);
    assert!(
        lines.iter().any(|l| l.contains("judges agree: pass")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.contains("lens review was declined")),
        "{lines:?}"
    );
}

// Spec (Mode inside the S7b review): a review with no judge consent and no
// lens consent runs nothing, as before this change.
#[tokio::test]
async fn a_lens_review_with_no_judge_answer_runs_no_judge() {
    let (mut lab, _run, _h) = Batch::high(Answered::Granted, None).run(passes).await;
    assert!(judge_requests(&lab).is_empty());
    let lines = said(&mut lab);
    assert!(!lines.iter().any(|l| l.contains("judge")), "{lines:?}");
}

// Spec (Judge mode): the orchestrator cannot spawn a judge by kind.
#[test]
fn the_orchestrator_cannot_spawn_a_judge_by_kind() {
    use crate::core::ai::orchestra::tools::{BadArg, OrchError, parse};
    let args = serde_json::json!({"kind": "judge", "prompt": "rule it"});
    assert_eq!(
        parse("spawn_agent", &args),
        Err(OrchError::Arg(BadArg::Kind))
    );
}

// Only `a_correction_says_what_it_fixes...` uses this flag, so no other test
// reads it while it changes.
static FIXED: AtomicBool = AtomicBool::new(false);

/// The judge fails until the correction ran, then passes.
fn fails_until_fixed(request: &ChatRequest) -> Option<&'static str> {
    if is_correction(request) {
        FIXED.store(true, Ordering::SeqCst);
        return Some("staged the fix in src/b.rs");
    }
    if is_judge(request) && FIXED.load(Ordering::SeqCst) {
        return Some(text_of(criteria_of(request), "pass"));
    }
    fails(request)
}

/// What is staged: one line before the correction, another after it.
fn staged_after_fix() -> StagedDiff {
    let mut diff = staged_text();
    if FIXED.load(Ordering::SeqCst) {
        diff.files[0].text = "yanked = 2\n".to_owned();
    }
    diff
}

fn at_of(lines: &[String], needle: &str) -> Option<usize> {
    lines.iter().position(|l| l.contains(needle))
}

// Spec (Corrections say what they change; Worker claim is not trusted): the
// target before, lazarobox's own `changes:` after (never the worker's `src/b.rs`),
// and the judge that failed rules again with its own lines.
#[tokio::test]
async fn a_correction_says_what_it_fixes_what_it_changed_and_the_judge_rules_again() {
    FIXED.store(false, Ordering::SeqCst);
    let mut batch = Batch::one(Some(true));
    batch.restage = Some(restaged_differently);
    batch.diff = staged_after_fix;
    let (mut lab, run, _h) = batch.run(fails_until_fixed).await;
    let lines = said(&mut lab);
    let before = at_of(
        &lines,
        "correction 1/3 \u{b7} fixes C1 \u{b7} at: src/a.rs:4-6",
    );
    let after = at_of(&lines, "correction 1/3 done \u{b7} changes: Cargo.lock 1-1");
    let again = at_of(&lines, "judge 1/1: pass");
    assert!(
        before < after && after < again && before.is_some(),
        "{lines:?}"
    );
    assert!(!lines.iter().any(|l| l.contains("src/b.rs")), "{lines:?}");
    assert_eq!(judge_requests(&lab).len(), 2);
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].review.rounds().len(), 2);
    assert_eq!(kept[0].outcome, Some(Ended::Corrected));
}

// Spec (a correction that changed nothing says so): and the failing judge
// still rules again; its fail keeps the criterion open.
#[tokio::test]
async fn a_correction_that_changed_nothing_says_none_and_a_failing_rejudge_keeps_it_open() {
    let mut batch = Batch::one(Some(true));
    batch.restage = Some(restaged_differently);
    let (mut lab, run, _h) = batch.run(fails).await;
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l == "correction 1/3 done \u{b7} changes: none"),
        "{lines:?}"
    );
    assert_eq!(judge_requests(&lab).len(), 2);
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::BlockersOpen));
}

// Spec (Exhausted rounds say what is missing): no correction starts, the
// line names the open criterion and what is missing.
#[tokio::test]
async fn exhausted_rounds_name_the_open_criterion_and_the_batch_reaches_the_user() {
    let mut batch = Batch::one(Some(true));
    batch.restage = Some(restaged_differently);
    batch.spent = 3;
    let (mut lab, run, _h) = batch.run(fails).await;
    assert!(lab.seen.requests().iter().all(|r| !is_correction(r)));
    let lines = said(&mut lab);
    let want = "judge: rounds exhausted (3) \u{b7} open: C1 \u{b7} missing: the pin is missing";
    assert!(lines.iter().any(|l| l == want), "{lines:?}");
    let kept = lab.manager.reviews(pane(), run);
    assert_eq!(kept[0].outcome, Some(Ended::BlockersOpen));
    assert_eq!(kept[0].review.limit(), Some(3));
}

// Run step trail (7.8c): a judge's start and verdict are events for the trail
// with fixed text only, before and after its lines.
#[tokio::test]
async fn each_judge_start_and_verdict_is_sent_for_the_step_trail() {
    let (mut lab, _run, _h) = Batch::one(Some(true)).run(fails).await;
    let steps: Vec<_> = lab
        .sent()
        .into_iter()
        .filter_map(|event| match event {
            OrchestraEvent::Judge {
                who,
                verdict,
                reason,
                ..
            } => Some((who, verdict, reason)),
            _ => None,
        })
        .collect();
    let want = |who: &str, verdict: &str, reason: &str| {
        (who.to_owned(), verdict.to_owned(), reason.to_owned())
    };
    assert_eq!(
        steps,
        [
            want("judge 1/1", "started", "read-only, over the staged change"),
            want("judge 1/1", "fail", "1 of 5 criteria not met"),
        ]
    );
}

// Review fix: the round that uses the last correction says the rounds are
// exhausted at once; no later review has to run for the user to see it.
#[tokio::test]
async fn the_last_correction_round_says_the_rounds_are_exhausted_when_it_fails() {
    let mut batch = Batch::one(Some(true));
    batch.restage = Some(restaged_differently);
    batch.spent = 2;
    let (mut lab, _run, _h) = batch.run(fails).await;
    let lines = said(&mut lab);
    let said_it: Vec<_> = lines
        .iter()
        .filter(|l| l.starts_with("judge: rounds exhausted (3)"))
        .collect();
    assert_eq!(said_it.len(), 1, "{lines:?}");
    assert!(said_it[0].contains("open: C1"), "{said_it:?}");
}

/// A roster with the `assigned` rows over claude, codex and a local ollama.
fn judge_roster(assigned: &[(Task, &str, &str)]) -> Roster {
    let engines = vec![
        found("claude", &[]),
        found("codex", &[]),
        found("ollama", &["llama3:8b"]),
    ];
    roster(assigned, engines, JAIL)
}

const BASE: [(Task, &str, &str); 3] = [
    (Task::Orchestrate, "claude", "opus"),
    (Task::Code, "codex", "default"),
    (Task::Review, "codex", "default"),
];

/// (task, engine, model) of worker `n` of the run.
fn spec_of(lab: &Lab, run: RunId, n: u32) -> (Task, String, Option<String>) {
    let found = lab.manager.on_run(pane(), run, |live| {
        let spec = live.run.spec(WorkerId(n)).unwrap();
        (spec.task, spec.engine.clone(), spec.model.clone())
    });
    found.unwrap()
}

// Spec (Which model judges, S3): judge 1 runs on `judge-a`, judge 2 on
// `judge-b`; on different models nothing is said about independence.
#[tokio::test]
async fn the_two_judges_run_on_their_own_rows() {
    let mut batch = Batch::high(Answered::Judges, Some(true));
    let own = [
        (Task::JudgeA, "claude", "sonnet"),
        (Task::JudgeB, "codex", "default"),
    ];
    batch.roster = judge_roster(&[BASE.as_slice(), own.as_slice()].concat());
    let (mut lab, run, _h) = batch.run(passes).await;
    let (a, b) = (spec_of(&lab, run, 2), spec_of(&lab, run, 3));
    assert_eq!(a, (Task::JudgeA, "claude".into(), Some("sonnet".into())));
    assert_eq!(b, (Task::JudgeB, "codex".into(), Some("default".into())));
    let lines = said(&mut lab);
    assert!(
        !lines.iter().any(|l| l.contains("not independent")),
        "{lines:?}"
    );
}

// Spec (Which model judges, S3): an own `judge-b` equal to `judge-a` is not
// independent either.
#[tokio::test]
async fn two_judge_rows_on_one_model_say_they_are_not_independent() {
    let mut batch = Batch::high(Answered::Judges, Some(true));
    let own = [
        (Task::JudgeA, "claude", "opus"),
        (Task::JudgeB, "claude", "opus"),
    ];
    batch.roster = judge_roster(&[BASE.as_slice(), own.as_slice()].concat());
    let (mut lab, _run, _h) = batch.run(passes).await;
    let want = "judge: judges are not independent \u{b7} both on claude \u{203a} opus";
    let lines = said(&mut lab);
    assert!(lines.iter().any(|l| l == want), "{lines:?}");
}

// Spec (Reviewer notices cover the judges): each judge's own model is
// checked: a local judge states its limits, the author's own model warns.
#[tokio::test]
async fn the_notices_are_evaluated_for_each_judge_model() {
    let mut batch = Batch::high(Answered::Judges, Some(true));
    let own = [
        (Task::JudgeA, "ollama", "llama3:8b"),
        (Task::JudgeB, "codex", "default"),
    ];
    batch.roster = judge_roster(&[BASE.as_slice(), own.as_slice()].concat());
    let (mut lab, _run, _h) = batch.run(passes).await;
    let lines = said(&mut lab);
    for want in [
        "judge of worker 1: the judge is a local model (ollama>llama3:8b); local models are unreliable as judges",
        "judge of worker 1: author and judge are the same model (codex>default)",
    ] {
        assert!(
            lines.iter().any(|l| l.starts_with(want)),
            "{want}: {lines:?}"
        );
    }
}

// Spec (Unavailable judge engine is visible; D8): a `judge-b` that cannot run
// is judge 2 with no verdict and its reason; the review does not halt, judge
// 1 keeps its ruling and a level-two review reads a disagreement.
#[tokio::test]
async fn an_unusable_judge_b_has_no_verdict_and_does_not_halt_the_review() {
    let mut batch = Batch::high(Answered::Judges, Some(true));
    let own = [(Task::JudgeB, "gemini", "pro")];
    batch.roster = judge_roster(&[BASE.as_slice(), own.as_slice()].concat());
    let (mut lab, run, _h) = batch.run(passes).await;
    assert_eq!(judge_requests(&lab).len(), 1, "only judge 1 ran");
    let lines = said(&mut lab);
    let has = |start: &str| lines.iter().any(|l| l.starts_with(start));
    assert!(has("judge 1/2: pass"), "{lines:?}");
    assert!(has("judge 2/2: no verdict \u{b7} refused ("), "{lines:?}");
    assert!(has("judges disagree"), "{lines:?}");
    assert!(
        !has("review of worker 1 is incomplete: the run halted"),
        "{lines:?}"
    );
    let made = lab
        .manager
        .on_run(pane(), run, |live| live.run.status(WorkerId(3)));
    assert_eq!(made, Some(None), "no worker was made for judge 2");
}

// A secret in a norm never reaches the judge, and the transcript counts it.
#[tokio::test]
async fn a_secret_in_a_norm_is_redacted_before_the_judge_and_said() {
    let mut batch = Batch::one(Some(true));
    batch.norms = vec![(
        "AGENTS.md",
        "rules\ntoken = ghp_abcdefgh12345678\n".to_owned(),
    )];
    let (mut lab, _run, _h) = batch.run(passes).await;
    let requests = judge_requests(&lab);
    let prompt = user_of(&requests[0]);
    assert!(prompt.contains("norms from AGENTS.md"), "{prompt}");
    assert!(!prompt.contains("ghp_abcdefgh12345678"), "{prompt}");
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l == "judge: AGENTS.md had 1 secret(s) redacted"),
        "{lines:?}"
    );
}

// Spec (Long norms are cut with a notice): the judge gets the first 8 KB and
// the transcript says so once; the norms are kept for the run, so a second
// review reads nothing and says nothing more.
#[tokio::test]
async fn long_norms_reach_the_judge_cut_with_one_line_across_two_reviews() {
    let mut batch = Batch::one(Some(true));
    batch.norms = vec![("AGENTS.md", "n".repeat(12 * 1024))];
    let (mut lab, run, handle) = batch.run(passes).await;
    let requests = judge_requests(&lab);
    let prompt = user_of(&requests[0]);
    assert!(
        prompt.contains("norms from AGENTS.md (cut at 8 KB, file is 12 KB)"),
        "the norms are in the prompt"
    );
    let changes = small_change();
    let assessment = handle.assess(run, &changes);
    let done = handle.review(run, WorkerId(1), changes, assessment, Answered::Judges);
    assert!(
        timeout(Duration::from_secs(10), done)
            .await
            .unwrap()
            .is_ok()
    );
    let cut = "judge: norms cut at 8 KB \u{b7} AGENTS.md is 12 KB";
    let lines = said(&mut lab);
    assert_eq!(lines.iter().filter(|l| *l == cut).count(), 1, "{lines:?}");
    assert_eq!(judge_requests(&lab).len(), 2, "both reviews judged");
    let kept = lab
        .manager
        .on_run(pane(), run, |live| live.review.norms.clone());
    assert!(kept.unwrap().is_some_and(|read| read.norms.len() == 1));
}

// S1a verify W3: an import-only CLAUDE.md is said, and the AGENTS.md reaches
// the judge whole with no cut line.
#[tokio::test]
async fn an_import_only_norm_file_is_said_and_the_other_reaches_the_judge() {
    let mut batch = Batch::one(Some(true));
    batch.norms = vec![
        ("AGENTS.md", "rules\n".to_owned()),
        ("CLAUDE.md", "@AGENTS.md\n".to_owned()),
    ];
    let (mut lab, _run, _h) = batch.run(passes).await;
    assert!(user_of(&judge_requests(&lab)[0]).contains("norms from AGENTS.md:\nrules"));
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l == "judge: CLAUDE.md has no norms of its own")
    );
    assert!(!lines.iter().any(|l| l.contains("norms cut")), "{lines:?}");
}

// Spec (Consent once per run): a declined run reads no norms.
#[tokio::test]
async fn a_declined_run_reads_no_norms() {
    let mut batch = Batch::one(Some(false));
    batch.norms = vec![("AGENTS.md", "n".repeat(12 * 1024))];
    let (mut lab, run, _h) = batch.run(passes).await;
    assert!(!said(&mut lab).iter().any(|l| l.contains("norms")));
    let kept = lab
        .manager
        .on_run(pane(), run, |live| live.review.norms.is_none());
    assert_eq!(kept, Some(true));
}

// A norm file that cannot be read says so; the other still reaches the judge.
#[tokio::test]
async fn an_unreadable_norm_file_shows_its_line() {
    let mut batch = Batch::one(Some(true));
    batch.folders = vec!["AGENTS.md"];
    batch.norms = vec![("CLAUDE.md", "claude rules\n".to_owned())];
    let (mut lab, _run, _h) = batch.run(passes).await;
    let lines = said(&mut lab);
    assert!(
        lines
            .iter()
            .any(|l| l == "judge: AGENTS.md is not a regular file and was not read"),
        "{lines:?}"
    );
    assert!(user_of(&judge_requests(&lab)[0]).contains("norms from CLAUDE.md"));
}

// Review M1: only two ready rows on one model share it; an unusable row says
// nothing about independence (its refusal line speaks).
#[tokio::test]
async fn the_judges_share_a_model_only_when_both_rows_are_ready_and_equal() {
    let lab = lab(Script::Hang);
    let ask = |extra: &[(Task, &str, &str)]| {
        let (run, _h) = lab
            .begin(lab.scope(judge_roster(&[BASE.as_slice(), extra].concat()), &[]))
            .unwrap();
        lab.manager
            .on_run(pane(), run, |live| live.run.judges_share_a_model())
            .unwrap()
    };
    let a = (Task::JudgeA, "claude", "sonnet");
    assert!(!ask(&[a, (Task::JudgeB, "codex", "default")]));
    assert!(ask(&[a, (Task::JudgeB, "claude", "sonnet")]));
    assert!(
        !ask(&[a, (Task::JudgeB, "gemini", "pro")]),
        "an unusable row"
    );
    assert!(ask(&[]), "both fall back to review");
}

// Review m6: the consent names every judge row once, and one that cannot run
// as unavailable, never dropped.
#[tokio::test]
async fn the_consent_lists_each_model_once_and_names_an_unavailable_row() {
    let lab = lab(Script::Hang);
    let text_of = |extra: &[(Task, &str, &str)]| {
        let (run, h) = lab
            .begin(lab.scope(judge_roster(&[BASE.as_slice(), extra].concat()), &[]))
            .unwrap();
        let Judges::Ask(text) = h.judges(run) else {
            panic!("not answered yet");
        };
        text
    };
    let same = text_of(&[]);
    assert_eq!(same.matches("codex").count(), 1, "{same}");
    let split = text_of(&[
        (Task::JudgeA, "claude", "sonnet"),
        (Task::JudgeB, "gemini", "pro"),
    ]);
    assert!(
        split.contains("claude") && split.contains("judge-b unavailable"),
        "{split}"
    );
}

// Review: one judge is independent by itself, even when both rows fall back
// to the same Review model: no line, and the receipt says independent.
#[tokio::test]
async fn one_judge_on_the_fallback_model_is_never_not_independent() {
    let (mut lab, run, _h) = Batch::one(Some(true)).run(passes).await;
    let lines = said(&mut lab);
    assert!(
        !lines.iter().any(|l| l.contains("not independent")),
        "{lines:?}"
    );
    let kept = lab.manager.reviews(pane(), run);
    assert!(kept[0].review.judging().is_some_and(|j| j.independent));
}

// Review: two identical unusable rows are not "the same model".
#[tokio::test]
async fn two_identical_unusable_rows_do_not_say_not_independent() {
    let mut batch = Batch::high(Answered::Judges, Some(true));
    let own = [
        (Task::JudgeA, "gemini", "pro"),
        (Task::JudgeB, "gemini", "pro"),
    ];
    batch.roster = judge_roster(&[BASE.as_slice(), own.as_slice()].concat());
    let (mut lab, run, _h) = batch.run(passes).await;
    let lines = said(&mut lab);
    assert!(
        !lines.iter().any(|l| l.contains("not independent")),
        "{lines:?}"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("judge 2/2: no verdict")),
        "{lines:?}"
    );
    let kept = lab.manager.reviews(pane(), run);
    assert!(kept[0].review.judging().is_some_and(|j| j.independent));
}
