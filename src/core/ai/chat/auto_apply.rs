//! Run auto-apply of a chat pane (chat-write-grant): after the user's `a` in
//! the review of the pane's own batch, the later reviewable batches of that
//! pane are answered by the app (`Decision::Standing`) instead of opening the
//! review. It lives in memory in the pane's own [`ChatState`]: never stored,
//! never sent to an engine, and the runtime cannot name it.
//!
//! The grant is only ever given by the user's key (`give_auto_apply`, called
//! by the key handler) and becomes `On` only when the call's result says the
//! batch applied in full. Every end is fail-closed and says why.

use std::path::Path;
use std::sync::Arc;

use super::applied::{APPLIED_CAPPED, MAX_APPLIED};
use super::{
    ChatState,
    approval::ApprovalAsk,
    engine::{CallId, ToolStatus},
    review::{BatchReview, DocEntry},
};
use crate::core::ai::{
    config::{ApprovalMode, ReviewAlways},
    sanitize::clean,
    tools::diff::escape,
};

/// How many paths the chat line of an applied batch names.
const LINE_PATHS: usize = 10;

const MAYBE_APPLIED: &str = "A batch sent before may have been applied: its result is not known";

/// The grant of one pane.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AutoApply {
    #[default]
    Off,
    /// The user's `a` answered call `call` of turn `turn`; the grant comes
    /// only with that call's `Ok` result.
    Given {
        turn: u64,
        call: CallId,
    },
    On,
}

/// A batch the app answered `Standing` whose result is not in yet.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Inflight {
    pub turn: u64,
    pub call: CallId,
    pub review: Arc<BatchReview>,
    /// Its turn or conversation is over: the apply cannot be stopped, so its
    /// result is unknown until it comes in (D8). It never blocks a new grant.
    pub earlier: bool,
    /// The chat already says its result is not known: said once per call. A
    /// cancel makes a call `earlier` without saying it, so it is its own flag.
    pub announced: bool,
    /// Its conversation ended: the batch is not of the one on screen, so its
    /// late result never lands in `/applied`.
    pub stale: bool,
}

/// A batch applied without review: its chat line and its review document,
/// kept in memory for `/applied` (D13).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Applied {
    pub line: String,
    pub review: Arc<BatchReview>,
}

/// `path` relative to the chat's folder `origin`, as the user reads it; a path
/// elsewhere stays whole.
fn relative<'a>(path: &'a str, origin: Option<&Path>) -> &'a str {
    below(path, origin).unwrap_or(path)
}

/// `path` below the folder `origin`, when it is.
fn below<'a>(path: &'a str, origin: Option<&Path>) -> Option<&'a str> {
    let base = (origin.and_then(Path::to_str))
        .map(|folder| format!("{}/", escape(folder.trim_end_matches('/'))))?;
    path.strip_prefix(&base)
}

/// The chat line of an applied batch: its first ten paths relative to the
/// chat's folder `origin` (a path elsewhere stays whole), then `+N more`.
pub fn applied_line(entries: &[DocEntry], origin: Option<&Path>) -> String {
    let mut parts: Vec<String> = (entries.iter().take(LINE_PATHS))
        .map(|e| {
            let path = relative(&e.path, origin);
            format!("{path} ({} +{} -{})", e.kind.as_str(), e.added, e.removed)
        })
        .collect();
    if entries.len() > LINE_PATHS {
        parts.push(format!("+{} more", entries.len() - LINE_PATHS));
    }
    format!("applied without review: {}", parts.join(", "))
}

impl ChatState {
    pub fn auto_apply(&self) -> AutoApply {
        self.auto_apply
    }

    /// Whether the pending ask is a batch review (pane, worker or orphan):
    /// the only review Enter approves.
    pub fn reviews_batch(&self) -> bool {
        (self.approvals().pending()).is_some_and(|p| matches!(p.ask(), ApprovalAsk::Batch(_)))
    }

    /// Whether `a` is offered in the review now (D4). Pure: the key and the
    /// footer both ask it, as `Prefix a` can change the mode while it is open.
    pub fn offers_auto_apply(&self) -> bool {
        let own = (self.approvals().pending()).is_some_and(
            |p| matches!(p.ask(), ApprovalAsk::Batch(review) if review.worker().is_none()),
        );
        own && self.orphan().is_none()
            && self.approval_mode == ApprovalMode::Run
            && self.run_hint
            && self.drive_grant().is_none()
            && self.block_why().is_none()
            && self.orch_run().is_none()
            && !self.orch_turn_in_flight()
    }

    /// The batches applied without review in this conversation, oldest first.
    pub fn applied(&self) -> &[Applied] {
        &self.applied
    }

    /// The batch answered `Standing` that has no result yet.
    pub fn inflight(&self) -> Option<&Inflight> {
        self.inflight.as_ref()
    }

    /// Only the user's `a` in the review of the pane's own batch calls this,
    /// as it answers call `call` of `turn` `Sent`.
    pub fn give_auto_apply(&mut self, turn: u64, call: CallId) {
        self.auto_apply = AutoApply::Given { turn, call };
    }

    /// Auto-apply ends, with its own line when it was not off. A batch still
    /// in flight stays: its result says what it did when it comes in.
    pub fn end_auto_apply(&mut self, why: &str) {
        if std::mem::take(&mut self.auto_apply) != AutoApply::Off {
            self.push_system_line(format!("Auto-apply is off because {why}"));
        }
    }

    /// A new or resumed conversation: auto-apply ends, and a batch with no
    /// result yet is said, not dropped.
    pub fn end_auto_apply_for_conversation(&mut self, why: &str) {
        self.end_auto_apply(why);
        self.applied.clear();
        self.applied_capped = false;
        self.applied_view = None;
        if let Some(sent) = self.inflight.as_mut() {
            sent.earlier = true;
            sent.stale = true;
            if !std::mem::replace(&mut sent.announced, true) {
                self.push_system_line(MAYBE_APPLIED.to_owned());
            }
        }
    }

    /// Whether the app answers `review` itself (D6). A batch that fails any
    /// condition opens the review as without auto-apply.
    pub fn auto_applies(&self, review: &BatchReview) -> bool {
        let doc = review.doc();
        self.auto_apply == AutoApply::On
            && self.approval_mode == ApprovalMode::Run
            && self.inflight.as_ref().is_none_or(|sent| sent.earlier)
            && self.approvals().pending().is_none()
            && self.drive_grant().is_none()
            && self.block_why().is_none()
            && self.orch_run().is_none()
            && !self.orch_turn_in_flight()
            && review.worker().is_none()
            && doc.reviewable()
            && !(doc.has_build_row() || doc.has_env_template_row() || doc.has_coarse_row())
    }

    /// Whether a row of `review` matches the user's `review_always` (D11): the
    /// batch opens the review whatever the grant, which stays held.
    pub fn asks_always(&self, review: &BatchReview, always: &ReviewAlways) -> bool {
        let origin = self.origin_cwd.as_deref();
        // A row the folder does not hold has no relative path to match: with
        // any pattern set it asks, never the other way round.
        (review.doc().entries().iter()).any(|e| match below(&e.path, origin) {
            Some(rel) => always.matches(rel),
            None => !always.is_empty(),
        })
    }

    /// `review` was answered `Standing` as call `call` of `turn`.
    pub fn start_auto_apply(&mut self, turn: u64, call: CallId, review: Arc<BatchReview>) {
        // One call is followed at a time: an unknown one is said, not dropped.
        if self.inflight.as_ref().is_some_and(|sent| !sent.announced) {
            self.push_system_line(MAYBE_APPLIED.to_owned());
        }
        self.inflight = Some(Inflight {
            turn,
            call,
            review,
            earlier: false,
            announced: false,
            stale: false,
        });
    }

    /// The result of call `call` of `turn` came in (D7).
    pub fn auto_apply_over(&mut self, turn: u64, call: CallId, status: ToolStatus, summary: &str) {
        let ok = status == ToolStatus::Ok;
        if self.auto_apply == (AutoApply::Given { turn, call }) {
            self.auto_apply = if ok { AutoApply::On } else { AutoApply::Off };
            if ok {
                self.push_system_line("Auto-apply is on for this conversation".to_owned());
            }
        }
        let Some(sent) = self
            .inflight
            .take_if(|sent| (sent.turn, sent.call) == (turn, call))
        else {
            return;
        };
        // A late result: the line says it is not of the turn on screen, and
        // it never ends a grant that is not its own.
        if ok {
            let origin = self.origin_cwd.clone();
            let line = applied_line(sent.review.doc().entries(), origin.as_deref());
            let said = if sent.earlier {
                format!("A batch of an earlier turn {line}")
            } else {
                line.clone()
            };
            self.push_system_line(said);
            if !sent.stale {
                self.applied.push(Applied {
                    line,
                    review: sent.review,
                });
                if self.applied.len() > MAX_APPLIED {
                    self.applied.remove(0);
                    if !std::mem::replace(&mut self.applied_capped, true) {
                        self.push_system_line(APPLIED_CAPPED.to_owned());
                    }
                }
            }
        } else if sent.earlier {
            let line = format!("did not apply: {}", clean(summary));
            self.push_system_line(format!("A batch of an earlier turn {line}"));
        } else {
            let why = format!("the batch did not apply: {}", clean(summary));
            self.end_auto_apply(&why);
        }
    }

    /// Turn `turn` ended or was cancelled (D8): a batch of it with no result
    /// cannot be known to have applied, so the grant ends.
    pub fn auto_apply_turn_over(&mut self, turn: u64) {
        let given = matches!(self.auto_apply, AutoApply::Given { turn: t, .. } if t == turn);
        let mut sent = false;
        // An already `earlier` call never ends a grant again.
        let call = (self.inflight.as_mut()).filter(|sent| sent.turn == turn && !sent.earlier);
        if let Some(inflight) = call {
            // Kept: its apply cannot be stopped, and its late result is said.
            inflight.earlier = true;
            sent = true;
        }
        if given || sent {
            self.end_auto_apply("the turn ended before the batch's result");
        }
    }
}
