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

use super::{
    ChatState,
    engine::{CallId, ToolStatus},
    review::{BatchReview, DocEntry},
};
use crate::core::ai::{config::ApprovalMode, sanitize::clean, tools::diff::escape};

/// How many paths the chat line of an applied batch names.
const LINE_PATHS: usize = 10;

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
}

/// The chat line of an applied batch: its first ten paths relative to the
/// chat's folder `origin` (a path elsewhere stays whole), then `+N more`.
pub fn applied_line(entries: &[DocEntry], origin: Option<&Path>) -> String {
    let base = (origin.and_then(Path::to_str))
        .map(|folder| format!("{}/", escape(folder.trim_end_matches('/'))));
    let mut parts: Vec<String> = (entries.iter().take(LINE_PATHS))
        .map(|e| {
            let path = (base.as_deref().and_then(|b| e.path.strip_prefix(b))).unwrap_or(&e.path);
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

    /// The batch answered `Standing` that has no result yet.
    pub fn inflight(&self) -> Option<&Inflight> {
        self.inflight.as_ref()
    }

    /// Only the user's `a` in the review of the pane's own batch calls this,
    /// as it answers call `call` of `turn` `Sent`.
    pub fn give_auto_apply(&mut self, turn: u64, call: CallId) {
        self.auto_apply = AutoApply::Given { turn, call };
    }

    /// Auto-apply ends, with its own line when it was not off.
    pub fn end_auto_apply(&mut self, why: &str) {
        if std::mem::take(&mut self.auto_apply) != AutoApply::Off {
            self.push_system_line(format!("Auto-apply is off because {why}"));
        }
    }

    /// Whether the app answers `review` itself (D6). A batch that fails any
    /// condition opens the review as without auto-apply.
    pub fn auto_applies(&self, review: &BatchReview) -> bool {
        let doc = review.doc();
        self.auto_apply == AutoApply::On
            && self.approval_mode == ApprovalMode::Run
            && self.inflight.is_none()
            && self.approvals().pending().is_none()
            && self.drive_grant().is_none()
            && self.block_why().is_none()
            && self.orch_run().is_none()
            && review.worker().is_none()
            && doc.reviewable()
            && !(doc.has_build_row() || doc.has_env_template_row() || doc.has_coarse_row())
    }

    /// `review` was answered `Standing` as call `call` of `turn`.
    pub fn start_auto_apply(&mut self, turn: u64, call: CallId, review: Arc<BatchReview>) {
        self.inflight = Some(Inflight { turn, call, review });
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
        if let Some(sent) = self
            .inflight
            .take_if(|sent| (sent.turn, sent.call) == (turn, call))
        {
            if ok {
                let origin = self.origin_cwd.clone();
                let line = applied_line(sent.review.doc().entries(), origin.as_deref());
                self.push_system_line(line);
            } else {
                let why = format!("the batch did not apply: {}", clean(summary));
                self.end_auto_apply(&why);
            }
        }
    }

    /// Turn `turn` ended or was cancelled (D8): a batch of it with no result
    /// cannot be known to have applied, so the grant ends.
    pub fn auto_apply_turn_over(&mut self, turn: u64) {
        let given = matches!(self.auto_apply, AutoApply::Given { turn: t, .. } if t == turn);
        let sent = self.inflight.take_if(|sent| sent.turn == turn).is_some();
        if given || sent {
            self.end_auto_apply("the turn ended before the batch's result");
        }
    }
}
