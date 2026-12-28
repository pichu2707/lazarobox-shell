//! The runtime of a receipt-driven review (agent-orchestrator S7b, D16): the
//! lens workers, the refuter and the one correction, all ordinary workers of
//! the run, so the S3 limits (`max_parallel`, `max_workers`, the wall clock),
//! the routes of S4b and the worker rows apply to them as to any other.
//!
//! The worker whose change is under review is waiting in `propose_batch`: it
//! is parked, so its slot goes to the review workers. A lens and the refuter
//! are read-only workers that see the staged view; the correction is a `code`
//! worker that stages its fixes in the same batch and may not propose it.
//! Nothing here approves a batch: the user's batch review still decides.
//!
//! Seams for 7b.3: [`RunManager::reviews`] holds each finished [`Review`]
//! with its outcome, from which the receipt handoff is built.
//!
//! Every worker a review starts ends when the review does: a [`Guard`]
//! cancels what is still queued or running when the review ends or is
//! dropped (the proposer's deadline, an aborted turn), and gives the waiting
//! worker its slot back. A review cannot hold the proposer for ever: a run
//! that halts, a proposer that is cancelled or ended, or a run that is gone
//! ends it, said in the transcript, and the batch goes on to the user.
//!
//! Limits, on purpose: the lenses are a default pair (`risk`, `reliability`),
//! because the orchestrator has no tool to pick them yet (`Review::pick`
//! accepts any); the review workers are visible to the orchestrator like any
//! worker (a handoff is asked of them, or filled in `unknown`); the review
//! time counts against the waiting worker's own deadline.

use std::collections::{HashMap, HashSet};

use super::*;
use crate::core::ai::{
    chat::prompts::{judge_builtin, lens_builtin, refuter_builtin, validator_builtin},
    orchestra::{
        changes::StagedDiff,
        judge::{
            self, JudgeLevel, Judging, Ruling, agreement_line, changes_line, judge_lines,
            judge_prompt,
        },
        rdd::{
            Consent, Finding, Lens, Outcome as Ended, Prompt, Refutation, Review, ReviewError,
            correction_prompt, lens_prompt, parse_verdicts, refuter_prompt, says_unseen,
            validation_prompt,
        },
        receipt::{self, Evidence},
        review::{Assessment, DIFF_GOES_TO, Raise, Tier, assess},
    },
};

/// A judge worker (`None` when it never started) and why it was refused.
type Started = (Option<WorkerId>, Option<String>);

/// The lenses every review runs until the orchestrator can pick them.
const DEFAULT_LENSES: [Lens; 2] = [Lens::Risk, Lens::Reliability];

/// Why the default lenses are picked.
const DEFAULT_WHY: &str = "default lens for a high-risk change";

/// Corrections a worker's proposals share until one of its batches is applied. Each proposal
/// is a review of its own with its one correction; a small model that keeps
/// re-proposing the same batch, with trivial blockers each time, would get
/// one correction per proposal for ever. Past this many the review still
/// looks and reports, but the batch goes to the user with its blockers open.
pub(super) const MAX_CORRECTIONS: u32 = 3;

/// A finished review, kept for the receipt (7b.3).
#[derive(Clone, Debug)]
pub struct Reviewed {
    /// The code worker whose change was reviewed.
    pub worker: WorkerId,
    pub review: Review,
    /// `None` when the review stopped before it could conclude.
    pub outcome: Option<Ended>,
    /// Paths staged after the set that was assessed or consented to: they
    /// were not reviewed.
    pub unreviewed: Vec<String>,
    /// Nobody answered the consent (cancelled, expired), and why: not a decline.
    pub unanswered: Option<String>,
    /// Staged paths a review worker could not read (outside the run's scope).
    pub unread: Vec<String>,
    /// The staged paths the review was about, for the receipt.
    pub paths: Vec<String>,
    /// The set as last reviewed, as (path, hash): what the receipt describes.
    pub set: Vec<(String, String)>,
}

impl Reviewed {
    fn new(worker: WorkerId, review: Review, outcome: Option<Ended>) -> Self {
        Self {
            worker,
            review,
            outcome,
            unreviewed: Vec::new(),
            unanswered: None,
            unread: Vec::new(),
            paths: Vec::new(),
            set: Vec::new(),
        }
    }

    /// Whether the receipt of this review describes `current`, the change set
    /// being sealed: each of its paths was reviewed as it is now, or is listed
    /// as not reviewed. A review that never ran (only a late path was found)
    /// describes a set that holds one of those paths.
    fn describes(&self, current: &[Change]) -> bool {
        if current.is_empty() {
            return false;
        }
        let listed = |change: &Change| self.unreviewed.contains(&change.path);
        if self.review.consent_answer().is_none() {
            return current.iter().any(listed);
        }
        let seen = |change: &Change| {
            (self.set.iter()).any(|(path, hash)| *path == change.path && *hash == change.hash)
        };
        current.iter().all(|change| listed(change) || seen(change))
    }

    /// What the receipt is built from; `n` is the review's number among the
    /// worker's.
    fn evidence(&self, n: u32) -> Evidence<'_> {
        Evidence {
            worker: self.worker,
            n,
            paths: &self.paths,
            review: &self.review,
            outcome: self.outcome,
            unreviewed: &self.unreviewed,
            unanswered: self.unanswered.as_deref(),
            unread: &self.unread,
        }
    }
}

/// What a run keeps for its reviews.
#[derive(Default)]
pub(super) struct State {
    /// The highest raise of the orchestrator for this run.
    pub(super) raise: Option<Raise>,
    pub(super) reviews: Vec<Reviewed>,
    /// The system prompt of a review worker, instead of its kind's.
    pub(super) systems: HashMap<WorkerId, &'static str>,
    /// Review workers: read-only, with their proposer's batch to look at.
    pub(super) viewers: HashSet<WorkerId>,
    /// The correction worker of a review: it may not propose the batch. Kept
    /// for the life of the run, so a retry or a relaunch of it is no
    /// proposer and no second correction.
    pub(super) correcting: HashSet<WorkerId>,
    /// The worker whose batch each review worker reads (a lens, the refuter)
    /// or stages into (the correction): its proposer. A reader's entry goes
    /// with its review; a correction's stays, like `correcting`.
    pub(super) proposers: HashMap<WorkerId, WorkerId>,
    /// The engines each proposer's diff was said to go to.
    pub(super) told_diff: HashSet<(WorkerId, String)>,
    /// Corrections started for each proposer's batch since it last landed
    /// (an apply); bounded by [`MAX_CORRECTIONS`].
    pub(super) corrections: HashMap<WorkerId, u32>,
    /// What review workers could not read, by worker.
    pub(super) unread: HashMap<WorkerId, Vec<String>>,
    /// The repo norms the judges rule against, read once per run.
    pub(super) norms: Option<norms::Read>,
}

impl State {
    pub(super) fn system(&self, id: WorkerId) -> Option<&'static str> {
        self.systems.get(&id).copied()
    }

    /// The proposer whose batch worker `id` works on, when `id` is a lens, a
    /// refuter or the correction of a review (S7b, D7).
    pub(super) fn proposer(&self, id: WorkerId) -> Option<WorkerId> {
        self.proposers.get(&id).copied()
    }

    pub(super) fn corrects(&self, id: WorkerId) -> bool {
        self.correcting.contains(&id)
    }
}

pub(super) fn reviews(manager: &RunManager, pane: PaneId, run: RunId) -> Vec<Reviewed> {
    let kept = manager.on_run(pane, run, |live| live.review.reviews.clone());
    kept.unwrap_or_default()
}

/// The batch of `proposer`: a review reads and a correction stages into it.
pub(super) fn batch_of(pane: PaneId, run: RunId, proposer: WorkerId) -> StageKey {
    StageKey::Worker(
        pane,
        WorkerKey {
            run,
            worker: proposer,
        },
    )
}

/// What kind of review worker to start.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Reader,
    Correction,
}

/// Why a review stopped before it concluded.
enum Stop {
    /// No worker could start.
    Start(String),
    /// The run halted (a lens failed): the review is incomplete.
    Halted(String),
    /// Anything else, said as it is.
    Other(String),
}

/// How the wait for review workers ended.
enum Waited {
    Texts(Vec<Option<String>>),
    Halted(String),
    /// The waiting worker is no longer running.
    ProposerOver,
    Gone,
}

/// The workers a review started: when it ends, or is dropped, whatever of
/// them still runs is cancelled and the waiting worker gets its slot back.
struct Guard {
    manager: Arc<RunManager>,
    pane: PaneId,
    run: RunId,
    worker: WorkerId,
    spawned: Vec<WorkerId>,
    /// Why the workers did not see the whole change; the review notes them.
    gaps: Vec<String>,
    /// Bytes of diff the most-cut prompt left out.
    cut_bytes: usize,
    armed: bool,
}

impl Guard {
    /// What `prompt` could not show its worker.
    fn note(&mut self, prompt: &Prompt) {
        self.gaps.extend(prompt.gaps.iter().cloned());
        self.cut_bytes = self.cut_bytes.max(prompt.cut_bytes);
    }

    fn release(&mut self) {
        if std::mem::take(&mut self.armed) {
            self.manager
                .release(self.pane, self.run, self.worker, &self.spawned);
        }
    }
}

impl Drop for Guard {
    /// A review dropped midway. The drop may run while the manager's lock is
    /// held (an abort inside it), so the release is deferred to a task.
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let (manager, pane, run, worker) = (self.manager.clone(), self.pane, self.run, self.worker);
        let spawned = std::mem::take(&mut self.spawned);
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => {
                runtime.spawn(async move { manager.release(pane, run, worker, &spawned) });
            }
            // Nothing can cancel them here: say so, never fail silently.
            Err(_) => manager.say(
                pane,
                run,
                format!(
                    "review of worker {}: its workers could not be cancelled (no runtime)",
                    worker.0
                ),
            ),
        }
    }
}

/// The paths of `changes` as one short line.
fn paths_line(changes: &[Change]) -> String {
    let mut shown: Vec<String> = changes.iter().take(5).map(|c| c.path.clone()).collect();
    if changes.len() > 5 {
        shown.push(format!("+{} more", changes.len() - 5));
    }
    shown.join(", ")
}

impl RunManager {
    /// The orchestrator's `raise`: kept if it is above what it raised before.
    pub(super) fn raise(&self, pane: PaneId, run: RunId, tier: &str, reason: &str) -> Outcome {
        let raised = match Raise::new(tier, reason) {
            Ok(raised) => raised,
            Err(why) => return error(why.to_string()),
        };
        let kept = self.on_run(pane, run, |live| {
            let keep = (live.review.raise.as_ref()).is_some_and(|old| old.tier() >= raised.tier());
            if !keep {
                live.review.raise = Some(raised);
            }
            live.review.raise.as_ref().map(|now| now.tier().as_str())
        });
        match kept.flatten() {
            Some(tier) => fine(format!(
                "staged changes of this run are reviewed at least at {tier}"
            )),
            None => error(ENDED),
        }
    }

    /// The tier of `changes` with the run's raise. A run that is gone cannot
    /// say what was raised, so the answer is `High`, not the rules alone.
    pub(super) fn assessment(&self, pane: PaneId, run: RunId, changes: &[Change]) -> Assessment {
        match self.on_run(pane, run, |live| live.review.raise.clone()) {
            Some(raise) => assess(changes, raise.as_ref()),
            None => gone(),
        }
    }

    pub(super) fn is_correction(&self, pane: PaneId, run: RunId, worker: WorkerId) -> bool {
        let found = self.on_run(pane, run, |live| live.review.corrects(worker));
        found.unwrap_or(false)
    }

    /// A review worker could not read `path`: its review cannot be clean.
    pub(super) fn unread(&self, pane: PaneId, run: RunId, worker: WorkerId, path: &str) {
        let path: String = path.chars().filter(|c| !c.is_control()).take(120).collect();
        self.on_run(pane, run, |live| {
            let seen = live.review.unread.entry(worker).or_default();
            if seen.len() < 8 {
                seen.push(path);
            }
        });
    }

    /// Paths staged after the set that was assessed or consented to.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn late(
        &self,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        changes: Vec<Change>,
        assessment: Assessment,
        reviewed: bool,
        kind: Late,
    ) {
        let after = if reviewed {
            "consent"
        } else {
            "the assessment"
        };
        let what = match kind {
            Late::Staged => format!("staged after {after}"),
            Late::Changed => "changed after review".to_owned(),
        };
        let line = format!(
            "review of worker {}: {what}, not reviewed: {}",
            worker.0,
            paths_line(&changes)
        );
        let paths: Vec<String> = changes.iter().map(|c| c.path.clone()).collect();
        self.on_run(pane, run, |live| {
            let kept = live.review.reviews.iter_mut().rev();
            match kept.into_iter().find(|kept| kept.worker == worker) {
                Some(kept) => {
                    for path in paths {
                        if !kept.unreviewed.contains(&path) {
                            kept.unreviewed.push(path);
                        }
                    }
                }
                None => {
                    let mut kept = Reviewed::new(worker, Review::new(assessment), None);
                    let mut once: Vec<String> = Vec::new();
                    for path in paths {
                        if !once.contains(&path) {
                            once.push(path);
                        }
                    }
                    kept.paths = once.clone();
                    kept.unreviewed = once;
                    live.review.reviews.push(kept);
                }
            }
        });
        self.say(pane, run, line);
        self.receipt(pane, run, worker);
    }

    /// How many judges `changes` get: none for a read-only goal.
    pub(super) fn judge_level(
        &self,
        pane: PaneId,
        run: RunId,
        changes: &[Change],
        assessment: &Assessment,
    ) -> JudgeLevel {
        let level = self.on_run(pane, run, |live| {
            let steps = live.run.steps();
            judge::level(steps.read_only(), steps.size(), changes, assessment.tier)
        });
        level.unwrap_or(JudgeLevel::None)
    }

    /// Where the judge consent stands, and what to ask the user with.
    pub(super) fn judges(&self, pane: PaneId, run: RunId) -> Judges {
        let kept = self.on_run(pane, run, |live| {
            let mut models: Vec<String> = Vec::new();
            for task in Task::JUDGES {
                let model = live
                    .run
                    .judge_model(task)
                    .unwrap_or_else(|| format!("{} unavailable", task.id()));
                if !models.contains(&model) {
                    models.push(model);
                }
            }
            (live.judges, models)
        });
        match kept {
            Some((Some(true), _)) => Judges::Granted,
            Some((None, models)) => Judges::Ask(judge::consent_text(&models)),
            _ => Judges::Declined,
        }
    }

    /// The user answered the judge consent: kept for the run; a decline is
    /// said once, here.
    pub(super) fn judges_answered(&self, pane: PaneId, run: RunId, granted: bool) {
        self.on_run(pane, run, |live| live.judges = Some(granted));
        if !granted {
            let line = "judges: declined; this run's changes go on not judged".to_owned();
            self.say(pane, run, line);
        }
    }

    /// What the judges of a batch are set up with; `None` when it gets none
    /// or the user has not answered the consent.
    fn judging(
        &self,
        pane: PaneId,
        run: RunId,
        changes: &[Change],
        assessment: &Assessment,
        norms: Vec<judge::Norm>,
    ) -> Option<Judging> {
        let set = self.on_run(pane, run, |live| {
            let steps = live.run.steps();
            let (size, tier) = (steps.size(), assessment.tier);
            let level = judge::level(steps.read_only(), size, changes, tier);
            let granted = live.judges?;
            let count = if level == JudgeLevel::Two { 2 } else { 1 };
            let models = Task::JUDGES[..count]
                .iter()
                .map(|task| live.run.judge_model(*task))
                .map(|model| model.unwrap_or_else(|| "unavailable".to_owned()))
                .collect();
            Some(Judging {
                granted,
                level: judge::level_line(level, size, changes, tier)?,
                models,
                standard: live.run.judge_standard(&live.goal, norms),
                independent: count == 1 || !live.run.judges_share_a_model(),
            })
        });
        set.flatten()
    }

    /// The repo norms of the run: read once on the blocking pool, kept in the
    /// run, their lines said once. Empty until the judges are consented to.
    async fn norms(&self, pane: PaneId, run: RunId) -> Vec<judge::Norm> {
        let kept = self.on_run(pane, run, |live| match (live.judges, &live.review.norms) {
            (Some(true), None) => Err(live.origin.clone()),
            (Some(true), Some(read)) => Ok(read.norms.clone()),
            _ => Ok(Vec::new()),
        });
        let origin = match kept {
            Some(Ok(norms)) => return norms,
            Some(Err(origin)) => origin,
            None => return Vec::new(),
        };
        let read = tokio::task::spawn_blocking(move || norms::read(&origin)).await;
        let read = read.unwrap_or_else(|_| norms::Read {
            norms: Vec::new(),
            said: vec!["judge: the norms could not be read".to_owned()],
        });
        let first = self.on_run(pane, run, |live| live.review.norms.replace(read.clone()));
        if first.is_some_and(|before| before.is_none()) {
            for line in read.said {
                self.say(pane, run, line);
            }
        }
        read.norms
    }

    fn say(&self, pane: PaneId, run: RunId, text: String) {
        self.send(pane, OrchestraEvent::Review { run, text });
    }

    /// A judge's step for the run trail: fixed text only (D14).
    fn trail(
        &self,
        pane: PaneId,
        run: RunId,
        (at, of): (usize, usize),
        (word, why): (&str, String),
    ) {
        let who = format!("judge {}/{of}", at + 1);
        let (verdict, reason) = (word.to_owned(), why);
        self.send(
            pane,
            OrchestraEvent::Judge {
                run,
                who,
                verdict,
                reason,
            },
        );
    }

    /// Ends the workers of a review and unparks its proposer.
    pub(super) fn release(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        spawned: &[WorkerId],
    ) {
        for id in spawned {
            // One that already ended answers "already ended".
            self.cancel_worker(pane, run, *id);
        }
        self.on_run(pane, run, |live| {
            live.run.unpark(worker);
            // It holds its slot again: a worker that started while it was
            // parked may now share its server.
            self.tell_shared(pane, live, worker);
            for id in spawned {
                if live.review.viewers.remove(id) {
                    live.review.proposers.remove(id);
                }
                live.review.systems.remove(id);
                live.review.unread.remove(id);
            }
        });
    }

    /// Reviews `changes` of `worker`'s `propose_batch`, whose consent was
    /// answered `answered`. Returns when it ended, whatever it found; the
    /// result is kept for the receipt and said in the transcript. `Err` is a
    /// review that could not even begin (its run is gone).
    pub(super) async fn review(
        self: Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        changes: Vec<Change>,
        assessment: Assessment,
        answered: Answered,
    ) -> Result<Vec<Change>, String> {
        let of = format!("review of worker {}", worker.0);
        let norms = self.norms(pane, run).await;
        let judging = self.judging(pane, run, &changes, &assessment, norms);
        let mut review = Review::new(assessment);
        judging
            .iter()
            .for_each(|set| review.set_judging(set.clone()));
        let judging = judging.filter(|judging| judging.granted);
        let unanswered = match &answered {
            Answered::Granted | Answered::Mandatory => None,
            Answered::Declined | Answered::Judges if judging.is_none() => {
                let _ = review.consent(Consent::Declined);
                let text = match answered {
                    Answered::Judges => "the change was not judged",
                    _ => "the change was not reviewed (declined)",
                };
                self.say(
                    pane,
                    run,
                    format!("{of}: {text}; your batch review follows"),
                );
                let kept = Reviewed::new(worker, review, Some(Ended::NotReviewed));
                self.keep(pane, run, kept, &changes, &changes);
                return Ok(changes);
            }
            Answered::Unanswered(why) if judging.is_none() => Some(why.clone()),
            // The lens review is not due or was not agreed to; the judges
            // still run (their consent is their own).
            _ => None,
        };
        if let Some(why) = unanswered {
            let _ = review.consent(Consent::Declined);
            self.say(
                pane,
                run,
                format!(
                    "{of}: consent not answered ({why}); the change was not reviewed, your batch review follows"
                ),
            );
            let mut kept = Reviewed::new(worker, review, Some(Ended::NotReviewed));
            kept.unanswered = Some(why);
            self.keep(pane, run, kept, &changes, &changes);
            return Ok(changes);
        }
        let given = if answered == Answered::Mandatory {
            Consent::Mandatory
        } else {
            Consent::Granted
        };
        let _ = review.consent(given);
        let lenses = matches!(answered, Answered::Granted | Answered::Mandatory);
        if !lenses {
            let _ = review.no_lenses_needed();
            if answered != Answered::Judges {
                let why = match &answered {
                    Answered::Unanswered(_) => "was not answered",
                    _ => "was declined",
                };
                let line = format!("{of}: the lens review {why}; the judges still run");
                review.note_gap(&format!("the lens review {why}"));
                self.say(pane, run, line);
            }
        }
        let mut guard = Guard {
            manager: self.clone(),
            pane,
            run,
            worker,
            spawned: Vec::new(),
            gaps: Vec::new(),
            cut_bytes: 0,
            armed: true,
        };
        let parked = self.on_run(pane, run, |live| {
            let parked = live.run.park(now(), worker);
            self.sync(pane, live);
            parked
        });
        let parked = parked.ok_or_else(|| ENDED.to_owned())?;
        // The set as last reviewed: a corrected and checked file moves to its
        // post-correction hash.
        let mut reviewed = changes.clone();
        let stopped = if parked {
            self.conduct(
                pane,
                run,
                worker,
                &changes,
                &mut reviewed,
                &mut review,
                &mut guard,
                (lenses, judging.as_ref()),
            )
            .await
            .err()
        } else {
            Some(Stop::Start(format!("worker {} is not running", worker.0)))
        };
        let unread = self.take_unread(pane, run, &guard.spawned);
        for gap in std::mem::take(&mut guard.gaps) {
            review.note_gap(&gap);
        }
        review.note_cut(guard.cut_bytes);
        guard.release();
        // The receipt says why a review that never concluded did not.
        if let Some(Stop::Start(why) | Stop::Other(why)) = &stopped {
            review.note_stop(why);
        }
        let (outcome, line) = match stopped {
            Some(Stop::Start(why)) => (
                None,
                format!(
                    "{of} could not start: {why}; the change goes to your batch review unreviewed"
                ),
            ),
            Some(Stop::Halted(why)) => (
                Some(Ended::Incomplete),
                format!("{of} is incomplete: {why}; your batch review follows"),
            ),
            Some(Stop::Other(why)) => (
                None,
                format!("{of} stopped: {why}; the change goes to your batch review unreviewed"),
            ),
            None => self.verdict(&of, &review, &unread),
        };
        self.say(pane, run, line);
        let mut kept = Reviewed::new(worker, review, outcome);
        kept.unread = unread;
        self.keep(pane, run, kept, &changes, &reviewed);
        Ok(reviewed)
    }

    /// What the review concluded and the line that says it. A staged file a
    /// reader could not read keeps a clean review from being clean.
    fn verdict(&self, of: &str, review: &Review, unread: &[String]) -> (Option<Ended>, String) {
        let outcome = review.conclude().ok();
        let outcome = match outcome {
            Some(Ended::Clean | Ended::Corrected) if !unread.is_empty() => Some(Ended::Incomplete),
            other => other,
        };
        let note = if unread.is_empty() {
            String::new()
        } else {
            format!(" ({} staged file(s) could not be read)", unread.len())
        };
        let line = match outcome {
            Some(Ended::Clean) => format!("{of}: clean, no blockers"),
            Some(Ended::Corrected) => {
                format!("{of}: corrected, one correction cleared the blockers")
            }
            Some(Ended::Incomplete) => {
                let why = review.reasons();
                let why = if why.is_empty() {
                    String::new()
                } else {
                    format!(" [{}]", why.join("; "))
                };
                format!(
                    "{of}: incomplete, findings were omitted or malformed, claims went unanswered or files could not be read{note}{why}"
                )
            }
            Some(Ended::BlockersOpen) => {
                let open = review.open();
                let first = open
                    .first()
                    .and_then(|&at| review.findings().get(at))
                    .map_or("", |found| found.text.as_str());
                // The text is a lens worker's, clipped; the receipt (7b.3)
                // names every open blocker whole.
                let first: String = first.chars().take(120).collect();
                let place = (open.first())
                    .and_then(|&at| review.findings().get(at))
                    .and_then(|found| found.at.as_deref())
                    .map_or_else(String::new, |at| format!(" \u{b7} at: {at}"));
                format!(
                    "{of}: {} blocker(s) open for your decision: {first}{place}",
                    open.len()
                )
            }
            Some(Ended::NotReviewed) | None => format!("{of}: the change was not reviewed"),
        };
        (outcome, line)
    }

    fn take_unread(&self, pane: PaneId, run: RunId, ids: &[WorkerId]) -> Vec<String> {
        let taken = self.on_run(pane, run, |live| {
            let mut all = Vec::new();
            for id in ids {
                all.extend(live.review.unread.remove(id).unwrap_or_default());
            }
            all
        });
        taken.unwrap_or_default()
    }

    fn keep(
        &self,
        pane: PaneId,
        run: RunId,
        mut kept: Reviewed,
        changes: &[Change],
        set: &[Change],
    ) {
        kept.paths = changes.iter().map(|change| change.path.clone()).collect();
        kept.set = set
            .iter()
            .map(|c| (c.path.clone(), c.hash.clone()))
            .collect();
        let worker = kept.worker;
        self.on_run(pane, run, |live| live.review.reviews.push(kept));
        self.receipt(pane, run, worker);
    }

    /// Builds the receipt of the worker's last review, stores it in the run's
    /// ledger and tells the app, which saves it under its stable key (the
    /// same key again updates the note). A receipt that cannot be stored is
    /// said, never dropped.
    pub(super) fn receipt(&self, pane: PaneId, run: RunId, worker: WorkerId) {
        let built = self.on_run(pane, run, |live| {
            let reviews = &live.review.reviews;
            let at = reviews.iter().rposition(|kept| kept.worker == worker)?;
            let n = reviews[..=at].iter().filter(|r| r.worker == worker).count();
            Some(live.run.receipt(&reviews[at].evidence(n as u32)))
        });
        let Some(built) = built else {
            let of = format!("review of worker {}", worker.0);
            self.say(
                pane,
                run,
                format!("{of}: its receipt was not stored (the run is gone)"),
            );
            return;
        };
        match built {
            Some(Ok(handoff)) => self.announce_handoff(pane, run, handoff),
            Some(Err(why)) => self.say(
                pane,
                run,
                format!(
                    "review of worker {}: its receipt could not be stored ({why:?})",
                    worker.0
                ),
            ),
            None => {}
        }
    }

    /// The line the batch review shows about the review of `worker` that
    /// covers `current`, the set being sealed. `None` when no review does: a
    /// later batch must not wear the receipt of an earlier one.
    pub(super) fn receipt_line(
        &self,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        current: &[Change],
    ) -> Option<String> {
        let line = self.on_run(pane, run, |live| {
            let reviews = &live.review.reviews;
            let at = reviews
                .iter()
                .rposition(|kept| kept.worker == worker && kept.describes(current))?;
            let n = reviews[..=at].iter().filter(|r| r.worker == worker).count();
            Some(receipt::line(&reviews[at].evidence(n as u32)))
        });
        if line.is_none() {
            let of = format!("review of worker {}", worker.0);
            self.say(
                pane,
                run,
                format!("{of}: no receipt line for the batch (the run is gone)"),
            );
        }
        line.flatten()
    }

    /// The lenses, the refuter and the one correction, in that order. A
    /// `Stop` is why the review ended early; what was learned stays in
    /// `review`.
    #[allow(clippy::too_many_arguments)]
    async fn conduct(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        changes: &[Change],
        reviewed: &mut [Change],
        review: &mut Review,
        guard: &mut Guard,
        (lenses_due, judging): (bool, Option<&Judging>),
    ) -> Result<(), Stop> {
        let other = |why: String| Stop::Other(why);
        let wrap = || {
            (self.nonce)().ok_or_else(|| Stop::Start("a prompt cannot be wrapped now".to_owned()))
        };
        // The lenses, the refuter and the correction are internal workers
        // (D22): `max_workers` bounds the coordinator's, not these.
        // The review row, then each judge row (one line said once even when
        // two rows resolve to the same model).
        let judge_rows = judging.map_or(0, |j| j.models.len());
        let (profile, notices) = self
            .on_run(pane, run, |live| {
                // The row of each due lens, `review` when none is, then
                // each judge row.
                let mut rows: Vec<Task> = DEFAULT_LENSES.map(Lens::role).into();
                if !lenses_due {
                    rows = vec![Task::Review];
                }
                rows.extend(&Task::JUDGES[..judge_rows]);
                let mut notices: Vec<String> = Vec::new();
                for task in &rows {
                    if let Some((engine, _)) = live.run.diff_line(worker, *task) {
                        live.review.told_diff.insert((worker, engine));
                    }
                    for notice in live.run.review_notices(worker, *task) {
                        if !notices.contains(&notice) {
                            notices.push(notice);
                        }
                    }
                }
                (live.profile, notices)
            })
            .ok_or_else(|| Stop::Start(ENDED.to_owned()))?;
        for notice in notices {
            self.say(pane, run, notice);
        }
        for note in judging.map(Judging::notes).unwrap_or_default() {
            self.say(pane, run, note);
        }
        let diff = self.diff_text(pane, run, worker).await;
        let mut lenses = Vec::new();
        let due: &[Lens] = if lenses_due { &DEFAULT_LENSES } else { &[] };
        for &lens in due {
            review
                .pick(lens.id(), DEFAULT_WHY)
                .map_err(|e| other(refused(e)))?;
            let prompt = lens_prompt(wrap()?, lens, DEFAULT_WHY, changes, &diff);
            guard.note(&prompt);
            let system = Some(lens_builtin(profile, lens));
            let id = self
                .start_review_as(
                    lens.role(),
                    pane,
                    run,
                    (Role::Reader, worker),
                    prompt.text,
                    system,
                )
                .map_err(Stop::Start)?;
            guard.spawned.push(id);
            // A reviewer whose engine cannot run is refused at once and
            // halts the run; the review says so, never another engine (D21).
            if let Some(why) = self.refused_at_start(pane, run, id) {
                return Err(Stop::Start(lens_refused(lens.id(), id.0, &why)));
            }
            lenses.push((lens, id));
        }
        // The judges start with the lenses; a refused one gave no verdict and
        // does not halt the review (D8).
        let labels: Vec<usize> = (0..judging.map_or(0, |j| j.models.len())).collect();
        let judges = match judging {
            Some(judging) => {
                self.start_judges(pane, run, worker, guard, judging, &labels, changes, &diff)?
            }
            None => Vec::new(),
        };
        let live = judges
            .iter()
            .filter_map(|(id, why)| id.filter(|_| why.is_none()));
        let ids: Vec<_> = lenses.iter().map(|(_, id)| *id).chain(live).collect();
        let mut texts = self.finished(pane, run, worker, &ids).await?.into_iter();
        for ((lens, id), text) in lenses.iter().zip(texts.by_ref()) {
            let text = text.ok_or_else(|| {
                other(format!(
                    "lens {} (worker {}) did not finish",
                    lens.id(),
                    id.0
                ))
            })?;
            review.report(*lens, &text).map_err(|e| other(refused(e)))?;
        }
        if let Some(judging) = judging {
            let rulings = self.ruled(pane, run, judging, &judges, texts.collect(), &labels);
            let agreement = judge::agree(&rulings);
            if rulings.len() > 1 {
                self.say(pane, run, agreement_line(&agreement, &rulings));
            }
            review
                .judged(&agreement, &rulings)
                .map_err(|e| other(refused(e)))?;
        }
        let asked = review.to_refute();
        if !asked.is_empty() {
            let text = self
                .refute(
                    pane,
                    run,
                    worker,
                    guard,
                    changes,
                    review,
                    &asked,
                    Check::Refute,
                )
                .await?;
            let verdicts = parse_verdicts(&text.unwrap_or_default(), asked.len());
            for (at, answer) in asked.iter().zip(verdicts.answers) {
                if let Some(answer) = answer {
                    review.refute(*at, answer).map_err(|e| other(refused(e)))?;
                }
            }
        }
        review.settle_unanswered().map_err(|e| other(refused(e)))?;
        let spent = self
            .on_run(pane, run, |live| {
                live.review.corrections.get(&worker).copied().unwrap_or(0)
            })
            .ok_or_else(|| Stop::Start(ENDED.to_owned()))?;
        if spent >= MAX_CORRECTIONS && !review.blockers().is_empty() {
            review.note_limit(spent);
            self.say(
                pane,
                run,
                format!(
                    "review of worker {}: correction limit reached ({spent} correction rounds ran for this worker's proposals); no more corrections, your batch review follows with the blockers open",
                    worker.0
                ),
            );
            if let Some(line) = review.exhausted_line(spent) {
                self.say(pane, run, line);
            }
            return Ok(());
        }
        let targets = match review.begin_correction() {
            Ok(targets) => targets,
            Err(ReviewError::NoBlockers) => return Ok(()),
            Err(e) => return Err(other(refused(e))),
        };
        let round = self.on_run(pane, run, |live| {
            let rounds = live.review.corrections.entry(worker).or_default();
            *rounds += 1;
            *rounds
        });
        let round = round.unwrap_or(1);
        for &at in &targets {
            self.say(pane, run, review.fix_line(at, round, MAX_CORRECTIONS));
        }
        let open = self
            .correct(
                pane,
                run,
                worker,
                guard,
                (changes, reviewed),
                review,
                (&targets, round, judging),
            )
            .await?;
        review
            .finish_correction(&open)
            .map_err(|e| other(refused(e)))?;
        // The last round just ran: nobody reviews this batch again, so say now
        // what is still open.
        if round >= MAX_CORRECTIONS
            && let Some(line) = review.exhausted_line(round)
        {
            self.say(pane, run, line);
        }
        Ok(())
    }

    /// Starts the refuter (or the correction check) over `asked` and waits
    /// for its text.
    #[allow(clippy::too_many_arguments)]
    async fn refute(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        guard: &mut Guard,
        changes: &[Change],
        review: &Review,
        asked: &[usize],
        check: Check,
    ) -> Result<Option<String>, Stop> {
        let nonce = (self.nonce)()
            .ok_or_else(|| Stop::Start("a prompt cannot be wrapped now".to_owned()))?;
        let profile = self
            .on_run(pane, run, |live| live.profile)
            .ok_or(Stop::Start(ENDED.to_owned()))?;
        let diff = self.diff_text(pane, run, worker).await;
        let claims: Vec<&Finding> = asked
            .iter()
            .filter_map(|&at| review.findings().get(at))
            .collect();
        let (prompt, system) = match check {
            Check::Refute => (
                refuter_prompt(nonce, changes, &claims, &diff),
                refuter_builtin(profile),
            ),
            Check::Validate => (
                validation_prompt(nonce, changes, &claims, &diff),
                validator_builtin(profile),
            ),
        };
        guard.note(&prompt);
        let id = self
            .start_review_as(
                Task::Refuter,
                pane,
                run,
                (Role::Reader, worker),
                prompt.text,
                Some(system),
            )
            .map_err(Stop::Start)?;
        guard.spawned.push(id);
        let texts = self.finished(pane, run, worker, &[id]).await?;
        let text = texts.into_iter().next().flatten();
        if text.as_deref().is_some_and(says_unseen) {
            guard.gaps.push(CHECKER_UNSEEN.to_owned());
        }
        Ok(text)
    }

    /// The one correction and its check. Returns the targets that are still
    /// open: all of them when the correction staged nothing new, or when it
    /// or its check could not run or could not settle a claim.
    #[allow(clippy::too_many_arguments)]
    async fn correct(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        guard: &mut Guard,
        (changes, reviewed): (&[Change], &mut [Change]),
        review: &mut Review,
        (targets, round, judging): (&[usize], u32, Option<&Judging>),
    ) -> Result<Vec<usize>, Stop> {
        let nonce = (self.nonce)()
            .ok_or_else(|| Stop::Start("a prompt cannot be wrapped now".to_owned()))?;
        let blockers: Vec<&Finding> = targets
            .iter()
            .filter_map(|&at| review.findings().get(at))
            .collect();
        let diff = self.diff_text(pane, run, worker).await;
        let prompt = correction_prompt(nonce, changes, &blockers, &diff);
        guard.note(&prompt);
        let role = (Role::Correction, worker);
        let started = self.start_review_as(Task::Corrector, pane, run, role, prompt.text, None);
        let id = match started {
            Ok(id) => id,
            Err(why) => {
                self.say(pane, run, format!("the correction could not start: {why}"));
                return Ok(targets.to_vec());
            }
        };
        guard.spawned.push(id);
        let texts = self.finished(pane, run, worker, &[id]).await?;
        let fixed = texts.into_iter().next().flatten();
        if fixed.as_deref().is_some_and(says_unseen) {
            guard.gaps.push(CHECKER_UNSEEN.to_owned());
        }
        if fixed.is_none() {
            self.say(pane, run, "the correction did not finish".to_owned());
            return Ok(targets.to_vec());
        }
        // What changed is lazarobox's reading of the staged text, never the
        // worker's account (D12).
        let after = self.diff_text(pane, run, worker).await;
        let made = judge::changed(&diff, &after);
        self.say(pane, run, changes_line(round, MAX_CORRECTIONS, &made));
        // The check reads what is staged now, not the listing of before; a
        // correction that staged nothing new fixed nothing.
        let Some(fresh) = self.restaged(pane, run, worker, changes).await else {
            self.say(
                pane,
                run,
                "the staged changes could not be re-read: the correction is not checked".to_owned(),
            );
            return Ok(targets.to_vec());
        };
        // The reviewed files themselves must have changed: a new unrelated
        // path fixes nothing.
        let moved = changes.iter().any(|was| {
            fresh
                .iter()
                .any(|now| now.path == was.path && now.hash != was.hash)
        });
        if !moved {
            self.say(
                pane,
                run,
                "the correction did not change the reviewed files".to_owned(),
            );
            return Ok(targets.to_vec());
        }
        // Lens targets go to the validator; judge targets to the judges that
        // failed, who rule again (D8 step 9).
        let (judged, lensed): (Vec<usize>, Vec<usize>) =
            (targets.iter()).partition(|&&at| review.findings()[at].lens == Lens::Judge);
        let checked = if lensed.is_empty() {
            Ok(None)
        } else {
            let check = Check::Validate;
            let args = (pane, run, worker);
            let asked = self.refute(
                args.0, args.1, args.2, guard, &fresh, review, &lensed, check,
            );
            asked.await
        };
        let text = match checked {
            Ok(text) => text,
            Err(Stop::Start(why)) => {
                self.say(
                    pane,
                    run,
                    format!("the correction could not be checked: {why}; the blockers stay open"),
                );
                return Ok(targets.to_vec());
            }
            Err(other) => return Err(other),
        };
        let mut open_judges = Vec::new();
        if let (Some(judging), false) = (judging, judged.is_empty()) {
            let again = self
                .rejudge(pane, run, worker, guard, judging, &fresh, &after, review)
                .await;
            open_judges = match again {
                Ok(open) => open,
                Err(Stop::Start(why)) => {
                    self.say(pane, run, format!("the judges could not rule again: {why}"));
                    judged
                }
                Err(other) => return Err(other),
            };
        }
        // What the check looked at is what was last reviewed.
        for kept in reviewed.iter_mut() {
            if let Some(now) = fresh.iter().find(|now| now.path == kept.path) {
                kept.hash.clone_from(&now.hash);
            }
        }
        let verdicts = parse_verdicts(&text.unwrap_or_default(), lensed.len());
        // Only an explicit "refuted" clears a lens blocker: upheld and
        // unsettled (or no answer) leave it open.
        let open = lensed.iter().zip(verdicts.answers);
        let mut open: Vec<usize> = open
            .filter(|(_, answer)| *answer != Some(Refutation::Refuted))
            .map(|(at, _)| *at)
            .collect();
        open.extend(open_judges);
        Ok(open)
    }

    /// Starts `count` judges over `diff`; a refused one is `(.., Some(why))`
    /// and gives no verdict.
    #[allow(clippy::too_many_arguments)]
    fn start_judges(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        guard: &mut Guard,
        judging: &Judging,
        labels: &[usize],
        changes: &[Change],
        diff: &StagedDiff,
    ) -> Result<Vec<Started>, Stop> {
        let profile = self
            .on_run(pane, run, |live| live.profile)
            .ok_or(Stop::Start(ENDED.to_owned()))?;
        let mut started = Vec::new();
        for _ in labels {
            let nonce = (self.nonce)()
                .ok_or_else(|| Stop::Start("a prompt cannot be wrapped now".to_owned()))?;
            let prompt = judge_prompt(nonce, &judging.standard, changes, diff);
            guard.note(&prompt);
            let system = Some(judge_builtin(profile));
            let task = Task::JUDGES[labels[started.len()]];
            // A judge row that cannot run gives no verdict, with its reason,
            // and no worker: nothing halts the review (D8).
            if let Some(why) = self
                .on_run(pane, run, |live| live.run.judge_refusal(task))
                .flatten()
            {
                started.push((None, Some(why)));
                continue;
            }
            let id =
                self.start_review_as(task, pane, run, (Role::Reader, worker), prompt.text, system);
            started.push(match id {
                Ok(id) => {
                    let place = (labels[started.len()], judging.models.len());
                    let what = "read-only, over the staged change".to_owned();
                    self.trail(pane, run, place, ("started", what));
                    guard.spawned.push(id);
                    (Some(id), self.refused_at_start(pane, run, id))
                }
                Err(why) => (None, Some(why)),
            });
        }
        Ok(started)
    }

    /// Says what each judge ruled (`labels` are their numbers from 0) and
    /// returns the rulings.
    fn ruled(
        &self,
        pane: PaneId,
        run: RunId,
        judging: &Judging,
        judges: &[Started],
        texts: Vec<Option<String>>,
        labels: &[usize],
    ) -> Vec<Ruling> {
        let count = judging.standard.criteria.len();
        let refusals: Vec<_> = judges.iter().map(|(_, why)| why.clone()).collect();
        let given = judge::rulings(&refusals, texts, count);
        let of = judging.models.len();
        let mut rulings = Vec::new();
        for (&at, (ruling, note)) in labels.iter().zip(given) {
            let note = note.map(|why| refusal_reason(&why));
            self.trail(pane, run, (at, of), ruling.step());
            for line in judge_lines(at + 1, of, &ruling, note.as_deref()) {
                self.say(pane, run, line);
            }
            rulings.push(ruling);
        }
        rulings
    }

    /// The judges that failed rule again over the corrected change, each
    /// with its own lines; returns the judge targets still open.
    #[allow(clippy::too_many_arguments)]
    async fn rejudge(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        worker: WorkerId,
        guard: &mut Guard,
        judging: &Judging,
        fresh: &[Change],
        after: &StagedDiff,
        review: &mut Review,
    ) -> Result<Vec<usize>, Stop> {
        // The first round is the one that failed: a review has one correction
        // (`CorrectionUsed`), so there is no later round to prefer.
        let rulings = review.rounds().first().map(|round| &round.rulings);
        let failed: Vec<usize> = (rulings.into_iter().flatten().enumerate())
            .filter(|(_, ruling)| ruling.verdict == Ok(judge::Verdict::Fail))
            .map(|(at, _)| at)
            .collect();
        let judges = self.start_judges(pane, run, worker, guard, judging, &failed, fresh, after)?;
        let live = (judges.iter()).filter_map(|(id, why)| id.filter(|_| why.is_none()));
        let ids: Vec<_> = live.collect();
        let texts = self.finished(pane, run, worker, &ids).await?;
        let rulings = self.ruled(pane, run, judging, &judges, texts, &failed);
        review
            .rejudged(&rulings)
            .map_err(|e| Stop::Other(refused(e)))
    }

    /// The staged change set now; `None` when it cannot be read.
    pub(super) async fn restaged(
        &self,
        pane: PaneId,
        run: RunId,
        proposer: WorkerId,
        _before: &[Change],
    ) -> Option<Vec<Change>> {
        #[cfg(test)]
        if let Some(restage) = self.restage {
            return restage(_before);
        }
        let origin = self.on_run(pane, run, |live| live.origin.clone())?;
        let tooling = self.tooling.as_ref()?;
        tooling
            .host
            .staged_changes(batch_of(pane, run, proposer), &origin)
            .await
    }

    /// What a review may be shown of the staged batch: its files within the
    /// run's scope, the other paths named. When the batch cannot be read the
    /// prompt says so and the review is incomplete.
    pub(super) async fn diff_text(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        proposer: WorkerId,
    ) -> StagedDiff {
        #[cfg(test)]
        if let Some(diff) = self.diff {
            return diff();
        }
        let origin = self.on_run(pane, run, |live| live.origin.clone());
        let (Some(origin), Some(tooling)) = (origin, self.tooling.as_ref()) else {
            return StagedDiff::unavailable();
        };
        let me = self.clone();
        let allow = move |real: &Path| {
            me.on_run(pane, run, |live| live.scope.allows_write(&live.run, real))
                .unwrap_or(false)
        };
        tooling
            .host
            .staged_diff(batch_of(pane, run, proposer), &origin, allow)
            .await
            .unwrap_or_else(StagedDiff::unavailable)
    }

    /// Why review worker `id` was refused as it started, if it was.
    fn refused_at_start(&self, pane: PaneId, run: RunId, id: WorkerId) -> Option<String> {
        let why = self.on_run(pane, run, |live| {
            let result = live.run.result(id)?;
            (result.status == WorkerStatus::Refused).then(|| {
                result
                    .error
                    .as_ref()
                    .map_or_else(String::new, |(_, text)| text.clone())
            })
        });
        why.flatten()
    }

    /// [`Self::start_review_as`] on `review`, or on `code` for a correction.
    #[cfg(test)]
    pub(super) fn start_review(
        self: &Arc<Self>,
        pane: PaneId,
        run: RunId,
        role: Role,
        proposer: WorkerId,
        prompt: String,
        system: Option<&'static str>,
    ) -> Result<WorkerId, String> {
        let task = if role == Role::Correction {
            Task::Code
        } else {
            Task::Review
        };
        self.start_review_as(task, pane, run, (role, proposer), prompt, system)
    }

    /// Starts one review worker in `role`, or a judge on its row, as a worker
    /// of the run.
    fn start_review_as(
        self: &Arc<Self>,
        task: Task,
        pane: PaneId,
        run: RunId,
        (role, proposer): (Role, WorkerId),
        prompt: String,
        system: Option<&'static str>,
    ) -> Result<WorkerId, String> {
        let kind = match task.parent() {
            Some(parent) => parent,
            None => task,
        };
        let mut said = Vec::new();
        let started = self.on_run(pane, run, |live| {
            let id = live
                .run
                .spawn_role(now(), kind, task, &prompt)
                .map_err(|why| match why {
                    Refusal::Paused => "the run is paused".to_owned(),
                    Refusal::Ended => ENDED.to_owned(),
                    Refusal::ReadOnly => READ_ONLY.to_owned(),
                    // Nobody can spawn a correction: the review goes on at the
                    // next propose_batch, so the step is the menu's alone.
                    Refusal::WriteOff => WRITE_OFF_CORRECTION.to_owned(),
                    // Internal workers are outside the cap: never refused.
                    Refusal::WorkerCap(cap) => format!("max_workers is {cap}"),
                    Refusal::Brief(error) => error.text(),
                    Refusal::Round(error) => error.text(),
                    Refusal::Overlap { worker, path, held } => overlap_text(worker, &path, &held),
                    Refusal::Gate(_) => "a step gate refused an internal worker".to_owned(),
                })?;
            if let Some(system) = system {
                live.review.systems.insert(id, system);
            }
            live.review.proposers.insert(id, proposer);
            said.extend(live.run.role_note(id));
            // The refuter and the corrector say where the diff goes, once per
            // engine; the rest of their notices only on a row of their own.
            if matches!(task, Task::Refuter | Task::Corrector) {
                let diff = live.run.diff_line(proposer, task);
                let new = diff.filter(|(engine, _)| {
                    let key = (proposer, engine.clone());
                    live.review.told_diff.insert(key)
                });
                if live.run.spec(id).is_some_and(|spec| spec.row == task) {
                    let notices = live.run.review_notices(proposer, task);
                    let rest = |line: &String| !line.contains(DIFF_GOES_TO);
                    said.extend(notices.into_iter().filter(rest));
                }
                said.extend(new.map(|(_, line)| line));
            }
            match role {
                Role::Reader => live.review.viewers.insert(id),
                Role::Correction => live.review.correcting.insert(id),
            };
            self.sync(pane, live);
            Ok(id)
        });
        for line in said {
            self.say(pane, run, line);
        }
        started.unwrap_or_else(|| Err(ENDED.to_owned()))
    }

    /// The text of each worker once none of them is queued or running (`None`
    /// for one that did not end `done`). Ends early, as a `Stop`, when the
    /// run halts, the waiting worker is no longer running or the run is gone.
    async fn finished(
        &self,
        pane: PaneId,
        run: RunId,
        proposer: WorkerId,
        ids: &[WorkerId],
    ) -> Result<Vec<Option<String>>, Stop> {
        let waited = loop {
            let changed = self.changed.notified();
            let settled = self.on_run(pane, run, |live| {
                let over = |id: &WorkerId| {
                    !matches!(
                        live.run.status(*id),
                        Some(WorkerStatus::Queued | WorkerStatus::Running) | None
                    )
                };
                if live.run.status(proposer) != Some(WorkerStatus::Running) {
                    return Some(Waited::ProposerOver);
                }
                if ids.iter().all(over) {
                    let text = |id: &WorkerId| live.run.collect(*id).ok().map(str::to_owned);
                    return Some(Waited::Texts(ids.iter().map(text).collect()));
                }
                match live.run.state() {
                    RunState::Halted { worker, class, .. } => Some(Waited::Halted(format!(
                        "the run halted: worker {} failed ({})",
                        worker.0,
                        class.id()
                    ))),
                    _ => None,
                }
            });
            match settled {
                None => break Waited::Gone,
                Some(Some(waited)) => break waited,
                Some(None) => changed.await,
            }
        };
        match waited {
            Waited::Texts(texts) => Ok(texts),
            Waited::Halted(why) => Err(Stop::Halted(why)),
            Waited::ProposerOver => Err(Stop::Other(format!(
                "worker {} is no longer waiting",
                proposer.0
            ))),
            Waited::Gone => Err(Stop::Other(ENDED.to_owned())),
        }
    }
}

/// Why a review is incomplete when a refuter, checker or corrector said it
/// could not see the change.
const CHECKER_UNSEEN: &str = "a checker could not see the change";

/// Which prompt a refuter-shaped worker gets.
#[derive(Clone, Copy)]
enum Check {
    /// The first pass over inferred blockers.
    Refute,
    /// The check of a correction.
    Validate,
}

/// The assessment of a run that cannot be asked: `High`, never the rules
/// alone, because a raise may have been lost with it.
pub(super) fn gone() -> Assessment {
    Assessment {
        tier: Tier::High,
        source: crate::core::ai::orchestra::review::Source::Failed(
            "the run is not available, so its raise is unknown".to_owned(),
        ),
    }
}

fn refused(why: ReviewError) -> String {
    format!("the review state refused a step ({why:?})")
}

#[cfg(test)]
mod guard_tests {
    use super::*;

    // A review dropped where no runtime can cancel its workers says so.
    #[test]
    fn a_guard_dropped_without_a_runtime_says_it_could_not_cancel() {
        let (tx, mut events) = mpsc::unbounded_channel();
        let runner: Runner = Arc::new(|_, _| Box::pin(async {}));
        let manager = Arc::new(RunManager::new(runner, None, tx));
        let guard = Guard {
            manager,
            pane: PaneId::for_test(1),
            run: RunId(1),
            worker: WorkerId(1),
            spawned: vec![WorkerId(2)],
            gaps: Vec::new(),
            cut_bytes: 0,
            armed: true,
        };
        drop(guard);
        let (_, event) = events.try_recv().expect("a line");
        let OrchestraEvent::Review { text, .. } = event else {
            panic!("{event:?}");
        };
        assert!(text.contains("could not be cancelled"), "{text}");
    }
}

/// The line saying a lens' worker was refused at start. The reason can carry
/// an absolute path (a served model file), so it goes through the same
/// sanitizing and path masking as any refusal and is stored without them.
fn lens_refused(lens: &str, worker: impl std::fmt::Display, why: &str) -> String {
    format!(
        "lens {lens} (worker {worker}) was refused: {}",
        super::refusal_reason(why)
    )
}

#[cfg(test)]
mod lens_refused_tests {
    use super::*;

    #[test]
    fn a_refused_lens_line_hides_the_home_path_of_a_served_model() {
        let line = lens_refused(
            "security",
            3,
            "llamacpp: the server at 127.0.0.1:8080 does not serve \"qwen\": start llama-server \
             with --alias qwen; it serves \"/home/ana/models/qwen.gguf\"",
        );
        assert!(!line.contains("/home/ana"), "{line}");
        assert!(
            line.contains("lens security (worker 3) was refused"),
            "{line}"
        );
        assert!(line.contains("--alias qwen"), "{line}");
    }
}
