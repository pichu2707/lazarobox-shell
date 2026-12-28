//! The step before a `code` worker's batch review (agent-orchestrator S7b,
//! D16): assess the staged change set and, for a `high` one, ask the user for
//! consent on a wait of its own, then hand the answer to the run manager,
//! which runs the review. A cheap author's set is reviewed at every tier with
//! no ask (W7, D21). The ask is built here from the assessment and the
//! staged ledger, never from text the worker supplied. Nothing in this step
//! approves the batch, and no answer to the consent reaches the worker's own
//! tool call: the consent is announced as a call of its own, with its own id,
//! before `propose_batch` is announced.
//!
//! Never silent: a set that cannot be read, a review that cannot start and a
//! path staged after the review each show a row of their own, and the batch
//! still goes to the user's review.

use std::future::Future;
use std::sync::atomic::Ordering;

use super::{Owed, ToolHost, ToolStatus, TurnScope};
use crate::{
    core::ai::{
        chat::{
            approval::ApprovalAsk,
            engine::{Answer, CallId, Decision, StreamEvent},
        },
        orchestra::{
            changes::Change,
            judge::JudgeLevel,
            rdd::consent_ask,
            review::{Assessment, Tier},
        },
        tools::summary::clip,
    },
    runtime::tools::{Answered, Judges, Late, WorkerScope},
};

/// The row of the consent, a call of its own.
const ROW: &str = "review";

/// What the model is told when the user declined the review of a batch.
pub(super) const NOT_REVIEWED: &str = "not reviewed";
/// What the user's `n` to the judge consent denies with.
const NOT_JUDGED: &str = "not judged";
/// What the user's `n` to the consent denies with.
const USER_DECLINED: &str = "the user declined";

/// A staged set read on the blocking pool: `None` when the read failed, which
/// is never an empty (and so passive) set.
pub(super) fn joined(taken: Result<Vec<Change>, tokio::task::JoinError>) -> Option<Vec<Change>> {
    taken.ok()
}

/// Reviews the staged change set of `scope`'s worker when it is `high`, or
/// whatever its tier when the worker is a cheap author (D21).
/// Returns when the review ended or was skipped; the caller then seals the
/// batch for the user's review whatever happened here.
pub(super) async fn before_batch(host: &ToolHost, scope: &TurnScope) {
    let Some(key) = scope.stage_key else { return };
    before_batch_with(host, scope, host.staged_changes(key, &scope.origin)).await;
}

/// [`before_batch`] with the first read of the staged set given.
pub(super) async fn before_batch_with(
    host: &ToolHost,
    scope: &TurnScope,
    read: impl Future<Output = Option<Vec<Change>>>,
) {
    let (Some(worker), Some(key)) = (&scope.read_scope, scope.stage_key) else {
        return;
    };
    let Some(changes) = read.await else {
        let why = "could not read the staged changes: they are not reviewed";
        note(host, scope, ToolStatus::Error, why).await;
        return;
    };
    if changes.is_empty() {
        return;
    }
    let assessment = worker.handle.assess(worker.run, &changes);
    let level = worker.handle.judge_level(worker.run, &changes, &assessment);
    let mut reviewed = false;
    // The set as last reviewed: the review hands it back with the hashes of
    // the files it corrected and checked.
    let mut base = changes.clone();
    // A cheap author is told by its spec as spawned, before the tier: its
    // change is reviewed with no ask, whatever the tier (D21).
    let cheap = worker.handle.cheap(worker.run, worker.worker);
    let lenses = cheap || assessment.tier >= Tier::High;
    if lenses || level != JudgeLevel::None {
        // The consent and the review are not the worker's own work: its
        // deadline stops until the review returns (D6, owner item 3).
        let _paused = worker.handle.pause(worker.run, worker.worker);
        let answered = if cheap {
            Answered::Mandatory
        } else if lenses {
            let Some(answered) = consent(host, scope, worker, &assessment, &changes).await else {
                return;
            };
            answered
        } else {
            Answered::Judges
        };
        // The judges' consent is its own ask, once per run: neither answer
        // stands for the other (J9).
        if level != JudgeLevel::None && judge_consent(host, scope, worker).await.is_none() {
            return;
        }
        let granted = matches!(answered, Answered::Granted | Answered::Mandatory);
        let started = worker
            .handle
            .review(
                worker.run,
                worker.worker,
                changes.clone(),
                assessment,
                answered,
            )
            .await;
        match started {
            Ok(set) => {
                reviewed = granted;
                base = set;
            }
            Err(why) => {
                let why = format!("review could not start: {why}; the change is not reviewed");
                note(host, scope, ToolStatus::Error, &why).await;
            }
        }
    }
    // What the review looked at is the set it was given: a path that got in
    // since (a sibling worker, a correction past its blockers) was not.
    let Some(now) = host.staged_changes(key, &scope.origin).await else {
        let why = "could not re-read the staged changes: later paths are not reviewed";
        note(host, scope, ToolStatus::Error, why).await;
        return;
    };
    let late: Vec<Change> = now
        .iter()
        .filter(|change| !base.iter().any(|seen| seen.path == change.path))
        .cloned()
        .collect();
    if !late.is_empty() {
        let assessment = worker.handle.assess(worker.run, &late);
        if reviewed || assessment.tier >= Tier::High {
            worker.handle.late(
                worker.run,
                worker.worker,
                late,
                assessment,
                reviewed,
                Late::Staged,
            );
        }
    }
    // A reviewed file staged again with other content was not reviewed in
    // that form.
    let changed: Vec<Change> = now
        .into_iter()
        .filter(|change| {
            base.iter()
                .any(|seen| seen.path == change.path && seen.hash != change.hash)
        })
        .collect();
    if reviewed && !changed.is_empty() {
        let assessment = worker.handle.assess(worker.run, &changed);
        worker.handle.late(
            worker.run,
            worker.worker,
            changed,
            assessment,
            reviewed,
            Late::Changed,
        );
    }
}

/// Asks the user, on a call of its own. `None` when nobody can be asked.
async fn consent(
    host: &ToolHost,
    scope: &TurnScope,
    worker: &WorkerScope,
    assessment: &Assessment,
    changes: &[Change],
) -> Option<Answered> {
    let ask = consent_ask(worker.key(), &worker.ask_label(), assessment, changes);
    ask_user(host, scope, ask, "review a high-risk change?", NOT_REVIEWED).await
}

/// The run's judge consent: asked at the first judged batch, on a call of its
/// own, and kept by the run manager. `None` when nobody can be asked; `Some`
/// otherwise, with whether an answer is recorded (a cancelled ask is said and
/// not recorded, and the next judged batch asks again).
async fn judge_consent(host: &ToolHost, scope: &TurnScope, worker: &WorkerScope) -> Option<bool> {
    // One ask per run, whichever worker proposes first.
    let _one = host.judge_ask.lock().await;
    let Judges::Ask(text) = worker.handle.judges(worker.run) else {
        return Some(true);
    };
    let ask = ApprovalAsk::JudgeConsent {
        run: worker.run,
        worker: worker.key(),
        text,
    };
    let answered = ask_user(host, scope, ask, "judge this run's changes?", NOT_JUDGED).await?;
    match answered {
        Answered::Granted | Answered::Mandatory | Answered::Judges => {
            worker.handle.judges_answered(worker.run, true);
        }
        Answered::Declined => worker.handle.judges_answered(worker.run, false),
        Answered::Unanswered(_) => return Some(false),
    }
    Some(true)
}

/// Announces `ask` on a call of its own and waits for the user.
async fn ask_user(
    host: &ToolHost,
    scope: &TurnScope,
    ask: ApprovalAsk,
    question: &str,
    declined: &str,
) -> Option<Answered> {
    let id = CallId(host.next.fetch_add(1, Ordering::Relaxed));
    let pending = scope.approver.ask(id, &ask);
    let slot = scope.events.clone().reserve_owned().await.ok()?;
    if scope.approver.is_over() {
        return None;
    }
    let announce = StreamEvent::ToolCall {
        id,
        name: ROW.to_owned(),
        summary: clip(question),
        approval: Some(Box::new(ask)),
        restored: Vec::new(),
        server: None,
    };
    scope.events.send(announce).await.ok()?;
    let owed = Owed {
        id,
        slot: Some(slot),
        work: None,
    };
    let answered = match pending.await {
        Answer::Decided(Decision::Sent) => Answered::Granted,
        Answer::Decided(Decision::Denied(USER_DECLINED)) => Answered::Declined,
        // Cancelled or expired: nobody declined, and it is not recorded so.
        Answer::Decided(Decision::Denied(reason)) => Answered::Unanswered(reason.to_owned()),
        Answer::Decided(Decision::Busy(_)) => Answered::Unanswered("busy".to_owned()),
        Answer::Decided(
            Decision::Standing
            | Decision::Typed(_)
            | Decision::SentNotRun(_)
            | Decision::Unprompted,
        )
        | Answer::Ran(_)
        | Answer::Screen(_)
        | Answer::Noted(_)
        | Answer::Board(_) => Answered::Unanswered("no user answer".to_owned()),
    };
    match &answered {
        Answered::Granted | Answered::Mandatory | Answered::Judges => {
            owed.answer(ToolStatus::Ok, "started");
        }
        Answered::Declined => owed.answer(ToolStatus::Denied, declined),
        Answered::Unanswered(why) => {
            owed.answer(
                ToolStatus::Denied,
                &clip(&format!("consent not answered ({why})")),
            );
        }
    }
    Some(answered)
}

/// A row of its own that says `summary`, for what the user must see.
async fn note(host: &ToolHost, scope: &TurnScope, status: ToolStatus, summary: &str) {
    let id = CallId(host.next.fetch_add(1, Ordering::Relaxed));
    let Ok(slot) = scope.events.clone().reserve_owned().await else {
        return;
    };
    let announce = StreamEvent::ToolCall {
        id,
        name: ROW.to_owned(),
        summary: clip(summary),
        approval: None,
        restored: Vec::new(),
        server: None,
    };
    if scope.events.send(announce).await.is_err() {
        return;
    }
    let owed = Owed {
        id,
        slot: Some(slot),
        work: None,
    };
    owed.answer(status, &clip(summary));
}
