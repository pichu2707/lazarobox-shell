//! The handoff of a worker, the orchestrator's verdict on it and the run
//! ledger a continuation turn is built from (agent-orchestrator S4, D8,
//! D17). Pure: the run fills the metadata, the orchestrator only writes the
//! judgement.

use super::changes::ChangeLedger;
use super::claims::Audit;
use super::steps::Step;
use super::worker::WorkerStatus;
use super::{RunId, WorkerId};
use crate::core::ai::config::Task;
use crate::core::ai::sanitize::{is_filler, is_format};

/// What an empty `done`, `left` or `decisions` reads.
pub const NONE: &str = "none";

/// The reason of a handoff lazarobox built itself.
pub const NO_HANDOFF: &str = "no handoff from the orchestrator";

/// The longest `reason`, in bytes: one line.
pub const REASON_BYTES: usize = 200;

/// The longest `done`, `left` or `decisions`, in bytes.
pub const FIELD_BYTES: usize = 2 * 1024;

/// The most a rendered ledger takes, in bytes, the goal included. The goal
/// is the user's own message and is never cut, so only a goal of that size
/// alone can pass it.
pub const LEDGER_BYTES: usize = 8 * 1024;

/// The longest summary of a failed worker's row.
const FAILED_BYTES: usize = 200;

/// The longest flag line under a row.
const FLAG_BYTES: usize = 200;

/// What a summary is shortened to when the ledger is over its bound.
const SHORT_BYTES: usize = 24;

/// The orchestrator's judgement of a handoff against the run goal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    OnCourse,
    OffCourse,
    Blocked,
    /// Absent or not one of the three values.
    Unknown,
}

impl Verdict {
    /// The spec's id of the verdict.
    pub fn label(self) -> &'static str {
        match self {
            Self::OnCourse => "on_course",
            Self::OffCourse => "off_course",
            Self::Blocked => "blocked",
            Self::Unknown => "unknown",
        }
    }

    /// The verdict a model's text names; anything else is `Unknown`.
    pub fn parse(text: &str) -> Self {
        [Self::OnCourse, Self::OffCourse, Self::Blocked]
            .into_iter()
            .find(|verdict| verdict.label() == text)
            .unwrap_or(Self::Unknown)
    }
}

/// What a handoff is about: a worker, an ODD step or the receipt of a review.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Worker(WorkerId),
    /// An ODD step (S5, D15).
    Step(Step),
    /// The `n`th receipt-driven review of a worker's change (S7b, D16).
    Receipt(WorkerId, u32),
}

/// The part of a handoff the orchestrator writes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Judgement {
    pub verdict: Verdict,
    pub reason: String,
    pub done: String,
    pub left: String,
    pub decisions: String,
}

impl Judgement {
    /// The judgement with `f` applied to its texts.
    pub fn map_text(self, f: &mut dyn FnMut(String) -> String) -> Self {
        Self {
            reason: f(self.reason),
            done: f(self.done),
            left: f(self.left),
            decisions: f(self.decisions),
            ..self
        }
    }

    /// The judgement as it is stored: a one-line reason, blank fields as
    /// `none`, everything capped.
    fn normalised(self) -> Self {
        Self {
            verdict: self.verdict,
            reason: field(&one_line(&self.reason), REASON_BYTES),
            done: field(&self.done, FIELD_BYTES),
            left: field(&self.left, FIELD_BYTES),
            decisions: field(&self.decisions, FIELD_BYTES),
        }
    }

    /// What lazarobox writes when the orchestrator did not: no worker text.
    fn missing(verdict: Verdict) -> Self {
        Self {
            verdict,
            reason: NO_HANDOFF.to_owned(),
            done: NONE.to_owned(),
            left: NONE.to_owned(),
            decisions: NONE.to_owned(),
        }
    }
}

/// One handoff: the run's facts and the orchestrator's judgement.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Handoff {
    pub run: RunId,
    pub unit: Unit,
    pub kind: Task,
    pub engine: String,
    pub model: Option<String>,
    pub status: WorkerStatus,
    pub verdict: Verdict,
    pub reason: String,
    pub done: String,
    pub left: String,
    pub decisions: String,
    /// The check of the claimed files against the worker's ledger (W4); only
    /// a worker's handoff holds one.
    pub audit: Option<Audit>,
    /// The names of the extra fields of a `simple` worker's brief, comma
    /// separated; empty when it had none (W8b). Names lazarobox validated,
    /// not worker text.
    pub extra: String,
    /// What a `simple` worker asked through `needs_specification`, one clean
    /// line; empty when it did not (W8c). The worker's text, so inert data.
    pub clarification: String,
    /// The brief's clarification rounds and the split of its worker (W8c).
    pub trail: Trail,
}

/// What a `simple` worker's handoff keeps of its brief's rounds (W8c, 20.7):
/// the brief it belongs to (its first worker), the clarification rounds that
/// brief has had up to and including this worker's, and the files of a split.
/// Lazarobox's own counts; `split` holds worker-named paths, one line.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Trail {
    /// The id of the brief's first worker; 0 for a worker with no brief.
    pub brief: u32,
    pub rounds: u32,
    pub split: String,
    /// The brief asked a third time: `rounds` stops at the limit.
    pub limit: bool,
}

impl Handoff {
    /// The handoff `facts` describes. `blocked` forces the verdict.
    pub(super) fn of(facts: Facts, judgement: Judgement, blocked: bool) -> Self {
        let judgement = judgement.normalised();
        let verdict = if blocked {
            Verdict::Blocked
        } else {
            judgement.verdict
        };
        // Only a worker's handoff names files its ledger can answer for.
        let audit = matches!(facts.unit, Unit::Worker(_)).then(|| {
            Audit::new(
                facts.prior.as_ref(),
                &judgement.done,
                facts.ledger.as_ref(),
                verdict,
            )
        });
        Self {
            run: facts.run,
            unit: facts.unit,
            kind: facts.kind,
            engine: facts.engine,
            model: facts.model,
            status: facts.status,
            verdict,
            reason: judgement.reason,
            done: judgement.done,
            left: judgement.left,
            decisions: judgement.decisions,
            audit,
            extra: facts.extra,
            clarification: facts.clarification,
            trail: facts.trail,
        }
    }

    /// The handoff lazarobox builds for a worker whose handoff is missing.
    pub(super) fn fallback(facts: Facts, blocked: bool) -> Self {
        Self::of(facts, Judgement::missing(Verdict::Unknown), blocked)
    }

    /// `engine>model`, or the engine alone.
    pub fn engine_model(&self) -> String {
        match &self.model {
            Some(model) => format!("{}>{model}", self.engine),
            None => self.engine.clone(),
        }
    }

    /// The first line of `done`: what the ledger row says.
    fn summary(&self) -> String {
        plain(self.done.lines().next().unwrap_or(NONE))
    }
}

/// What the run knows about a worker, for its handoff.
pub(super) struct Facts {
    pub run: RunId,
    pub unit: Unit,
    pub kind: Task,
    pub engine: String,
    pub model: Option<String>,
    pub status: WorkerStatus,
    /// The ledger of a worker that can write, for the claim check (W4).
    pub ledger: Option<ChangeLedger>,
    /// The check of the worker's earlier handoff, whose claims stay.
    pub prior: Option<Audit>,
    /// The extra fields of the worker's brief, by name.
    pub extra: String,
    /// The worker's recorded question (W8c); empty for none.
    pub clarification: String,
    pub trail: Trail,
}

/// Why a handoff was not stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HandoffError {
    Unknown,
    NotFinished,
    /// The run is over: its record is closed.
    Ended,
}

/// Why `finish` did not end the run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FinishError {
    Ended,
    /// A failure waits for the user.
    Paused,
    /// These workers are still queued or running.
    Live(Vec<WorkerId>),
    /// These ended with no handoff; a second `finish` builds them.
    Missing(Vec<WorkerId>),
    /// The run was granted `implement` and no code worker ever ran (W3).
    Gate,
    /// A batch was applied and no test passed after it: the close waits for
    /// the user. Holds the line to show (S4, J13).
    Evidence(String),
}

/// One worker of the ledger.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Row {
    pub id: WorkerId,
    pub kind: Task,
    pub status: WorkerStatus,
    summary: String,
    /// The worker ended and no handoff was written for it.
    pending: bool,
    /// What the claim check of its handoff raises (W4), one line each.
    flags: Vec<String>,
}

impl Row {
    pub(super) fn new(
        id: WorkerId,
        kind: Task,
        status: WorkerStatus,
        handoff: Option<&Handoff>,
    ) -> Self {
        let terminal = !matches!(status, WorkerStatus::Queued | WorkerStatus::Running);
        let summary = match (handoff, terminal) {
            (Some(handoff), _) => handoff.summary(),
            (None, true) => "handoff pending".to_owned(),
            (None, false) => "in progress".to_owned(),
        };
        Self {
            id,
            kind,
            status,
            summary,
            pending: terminal && handoff.is_none(),
            flags: Vec::new(),
        }
    }

    /// The row of a worker lazarobox started itself (D22): it has no handoff
    /// to wait for, so an ended one is never pending.
    pub(super) fn internal(mut self) -> Self {
        if self.pending {
            self.pending = false;
            self.summary = "internal, no handoff".to_owned();
        }
        self
    }

    /// The row with the flags its handoff's check raised.
    pub(super) fn flagged(mut self, flags: Vec<String>) -> Self {
        self.flags = flags;
        self
    }

    /// A failure: the row is never hidden, its summary is capped.
    fn failed(&self) -> bool {
        matches!(
            self.status,
            WorkerStatus::Failed | WorkerStatus::TimedOut | WorkerStatus::Refused
        )
    }

    fn line(&self, summary_max: usize) -> String {
        let summary = cut(&self.summary, summary_max);
        let ellipsis = if summary.len() < self.summary.len() {
            "\u{2026}"
        } else {
            ""
        };
        format!(
            "{} {} {}: {summary}{ellipsis}",
            self.id.0,
            self.kind.id(),
            self.status.label()
        )
    }
}

/// The compact record a continuation turn is built from: the goal, as the
/// user wrote it, and a row per worker. Never a worker's transcript.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ledger {
    goal: String,
    rows: Vec<Row>,
    /// The closed ODD steps, one line (S5); empty before the first.
    steps: String,
    /// The same line without the detail, for a ledger at its bound.
    steps_short: String,
    /// The feature document of a large goal (S5), empty before `track`, and
    /// its count line for a ledger at its bound.
    feature: String,
    feature_short: String,
    /// The receipts of the run's reviews (S7b): one count line, and a shorter
    /// one for a ledger at its bound.
    reviews: String,
    reviews_short: String,
}

impl Ledger {
    pub(super) fn new(goal: &str, rows: Vec<Row>) -> Self {
        Self {
            goal: goal.to_owned(),
            rows,
            steps: String::new(),
            steps_short: String::new(),
            feature: String::new(),
            feature_short: String::new(),
            reviews: String::new(),
            reviews_short: String::new(),
        }
    }

    /// The ledger with the line of the receipts the run's reviews left.
    pub(super) fn with_reviews(mut self, line: String, short: String) -> Self {
        self.reviews = line;
        self.reviews_short = short;
        self
    }

    /// The ledger with the feature document the continuation turn needs.
    pub(super) fn with_feature(mut self, doc: String, short: String) -> Self {
        self.feature = doc;
        self.feature_short = short;
        self
    }

    /// The ledger with the line of the steps the run closed.
    pub(super) fn with_steps(mut self, line: String, short: String) -> Self {
        self.steps = line;
        self.steps_short = short;
        self
    }

    /// The workers that ended with no handoff yet.
    pub fn pending(&self) -> Vec<WorkerId> {
        self.rows
            .iter()
            .filter(|row| row.pending)
            .map(|row| row.id)
            .collect()
    }

    pub fn render(&self) -> String {
        self.render_within(LEDGER_BYTES)
    }

    /// The ledger within `budget` bytes. The goal and the id and status of
    /// every failure are kept; a failure's summary is capped, the oldest
    /// summaries are shortened first, then the oldest resolved rows collapse
    /// into a count.
    pub(super) fn render_within(&self, budget: usize) -> String {
        // The steps line counts inside the bound: when the rows cannot make
        // room, it shrinks to a count.
        // The feature document counts inside the bound too: it shrinks to
        // its count line after the steps line did.
        // The receipts line counts inside the bound as well, and shrinks last.
        let tries = [
            (&self.steps, &self.feature, &self.reviews),
            (&self.steps_short, &self.feature, &self.reviews),
            (&self.steps_short, &self.feature_short, &self.reviews),
            (&self.steps_short, &self.feature_short, &self.reviews_short),
        ];
        let mut last = String::new();
        for (steps, feature, reviews) in tries {
            last = self.fit(budget, [steps, feature, reviews]);
            if last.len() <= budget {
                break;
            }
        }
        last
    }

    fn fit(&self, budget: usize, notes: [&str; 3]) -> String {
        let mut lens: Vec<usize> = self
            .rows
            .iter()
            .map(|row| {
                if row.failed() {
                    FAILED_BYTES
                } else {
                    usize::MAX
                }
            })
            .collect();
        let mut hidden = vec![false; self.rows.len()];
        // Shorten, oldest first.
        for at in 0..self.rows.len() {
            if self.draw(&lens, &hidden, notes).len() <= budget {
                break;
            }
            lens[at] = SHORT_BYTES;
        }
        // Then drop the oldest resolved rows into a count, passing over the
        // failures.
        while self.draw(&lens, &hidden, notes).len() > budget {
            let Some(at) = (0..self.rows.len()).find(|&at| !hidden[at] && !self.rows[at].failed())
            else {
                break;
            };
            hidden[at] = true;
        }
        self.draw(&lens, &hidden, notes)
    }

    fn draw(&self, lens: &[usize], hidden: &[bool], notes: [&str; 3]) -> String {
        let mut out = format!("Goal: {}\n", super::feature::indent(&self.goal));
        for note in notes.into_iter().filter(|note| !note.is_empty()) {
            out.push_str(note);
            out.push('\n');
        }
        out.push_str("Workers:");
        let count = hidden.iter().filter(|hidden| **hidden).count();
        if count > 0 {
            out.push_str(&format!("\n{count} earlier workers, resolved"));
        }
        let shown = self.rows.iter().zip(lens).zip(hidden);
        for ((row, max), _) in shown.filter(|(_, hidden)| !**hidden) {
            out.push('\n');
            out.push_str(&row.line(*max));
            // A shortened row drops its flag lines; the count below stays.
            if *max > SHORT_BYTES {
                for flag in &row.flags {
                    let head = cut(flag, FLAG_BYTES);
                    let dots = if head.len() < flag.len() { "..." } else { "" };
                    out.push_str(&format!("\n  {head}{dots}"));
                }
            }
        }
        let flagged = self.rows.iter().filter(|row| !row.flags.is_empty()).count();
        if flagged > 0 {
            out.push_str(&format!("\nFlags: {flagged}"));
        }
        let pending = self.pending();
        if !pending.is_empty() {
            let ids: Vec<_> = pending.iter().map(|id| id.0.to_string()).collect();
            out.push_str(&format!("\nHandoffs pending: {}", ids.join(", ")));
        }
        out
    }
}

/// `text` without its control characters (ESC, a lone `\r`...): it may go to
/// the transcript and to a model.
fn plain(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The first line of untrusted `text` as one plain line: tabs become spaces,
/// control characters, line and paragraph separators, bidirectional
/// controls and invisible characters (zero-width, word joiner, BOM, hangul
/// and braille fillers) are dropped, the ends trimmed. Shared by every
/// one-line field a model or a worker can fill (handoff reason, raise reason).
pub(super) fn one_line(text: &str) -> String {
    let first = text.trim().lines().next().unwrap_or("");
    let clean: String = first
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control() && !invisible(*c))
        .collect();
    clean.trim().to_owned()
}

/// The shared format set and the shared filler set, see
/// [`crate::core::ai::sanitize`], except U+FE0E and U+FE0F: a reason may
/// hold an emoji such as a heart or a keycap, and those need them. The other
/// selectors carry one hidden byte each and go.
fn invisible(c: char) -> bool {
    is_format(c) || (is_filler(c) && c != '\u{fe0e}' && c != '\u{fe0f}')
}

/// `text` trimmed, as `none` when blank, cut to `max` bytes.
fn field(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.is_empty() {
        NONE.to_owned()
    } else {
        cut(text, max).to_owned()
    }
}

/// The longest prefix of `text` of at most `max` bytes, on a char boundary.
pub(super) fn cut(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}
