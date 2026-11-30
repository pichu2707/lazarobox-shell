//! Run auto-apply of a chat pane (openspec `chat-write-grant`): while the
//! pane holds it, a batch it covers applies without the review. Only the
//! user's `a` in a review gives it (the app's key handler); it lives in the
//! pane's own chat state, in memory only, and runtime code never names it.

use super::{
    engine::CallId,
    review::{DocEntry, EntryKind},
};

/// Where the auto-apply of a chat pane stands.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum AutoApply {
    /// Every batch opens the review.
    #[default]
    Off,
    /// The user pressed `a` in the review of `call` of `turn`: auto-apply is
    /// held only once that call's result says it applied in full.
    Pending { turn: u64, call: CallId },
    /// Held: the batches it covers apply without the review.
    On,
}

/// Why auto-apply ended when the approval mode of the pane was set.
pub const WHY_MODE: &str = "the approval mode changed";

/// Why it ended when the turn ended with a batch applied under it and no
/// result: the app cannot know the batch applied in full.
pub const WHY_UNREPORTED: &str = "the turn ended before its batch was reported";

/// Why it ended when a batch applied under it did not apply in full.
pub const WHY_FAILED: &str = "a batch did not apply in full";

/// The line of a batch applied under auto-apply: every path with its kind
/// and counts, never the text of a row.
pub fn applied_line(entries: &[DocEntry]) -> String {
    let each: Vec<String> = (entries.iter())
        .map(|e| match e.kind {
            EntryKind::Dir => format!("{} {}", e.kind.verb(), e.path),
            _ => format!("{} {} +{} -{}", e.kind.verb(), e.path, e.added, e.removed),
        })
        .collect();
    format!("applied without review: {}", each.join(", "))
}

/// The line of a batch that did not apply in full: the first line of its
/// result.
pub fn not_applied_line(result: &str) -> String {
    let first = result.lines().next().unwrap_or_default().trim();
    format!("batch not applied: {first}")
}

/// The system line of an auto-apply that ended for `why`.
pub fn ended_line(why: &str) -> String {
    format!("Auto-apply is off because {why}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::{
        chat::{ChatState, Entry},
        config::ApprovalMode,
    };

    fn lines(chat: &ChatState) -> Vec<String> {
        (chat.entries().iter())
            .filter_map(|e| match e {
                Entry::System(line) => Some(line.clone()),
                _ => None,
            })
            .collect()
    }

    fn held() -> ChatState {
        let mut chat = ChatState::new(None);
        chat.set_approval_mode(ApprovalMode::Run);
        chat.set_auto_apply(AutoApply::On);
        chat
    }

    #[test]
    fn a_new_chat_does_not_hold_it() {
        assert_eq!(ChatState::new(None).auto_apply(), AutoApply::Off);
    }

    // Spec: any change of the pane's approval mode ends it, with its line.
    #[test]
    fn setting_the_approval_mode_ends_it_with_its_line() {
        for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
            let mut chat = held();
            chat.set_approval_mode(mode);
            assert_eq!(chat.auto_apply(), AutoApply::Off, "{mode:?}");
            assert_eq!(
                lines(&chat),
                vec!["Auto-apply is off because the approval mode changed"],
                "{mode:?}"
            );
        }
    }

    // A mode set while it is not held says nothing.
    #[test]
    fn setting_the_mode_without_it_says_nothing() {
        let mut chat = ChatState::new(None);
        chat.set_approval_mode(ApprovalMode::Run);
        chat.set_approval_mode(ApprovalMode::Ask);
        assert!(lines(&chat).is_empty(), "{:?}", lines(&chat));
    }

    // A pending `a` was never held: it ends without a line.
    #[test]
    fn a_pending_answer_ends_silently() {
        let mut chat = ChatState::new(None);
        chat.set_auto_apply(AutoApply::Pending {
            turn: 3,
            call: CallId(1),
        });
        assert!(!chat.end_auto_apply("the folder changed"));
        assert_eq!(chat.auto_apply(), AutoApply::Off);
        assert!(lines(&chat).is_empty());
    }

    #[test]
    fn ending_it_says_why_once() {
        let mut chat = held();
        assert!(chat.end_auto_apply("the folder changed"));
        assert!(!chat.end_auto_apply("the folder changed"));
        assert_eq!(
            lines(&chat),
            vec!["Auto-apply is off because the folder changed"]
        );
    }

    // A batch already answered still applies: its call stays in flight so
    // its result can say what it wrote.
    #[test]
    fn ending_it_keeps_the_call_in_flight() {
        let mut chat = held();
        chat.set_auto_applied(Some((3, CallId(1))));
        chat.end_auto_apply("the folder changed");
        assert_eq!(chat.auto_applied(), Some((3, CallId(1))));
        chat.auto_apply_turn_ended(3);
        assert_eq!(chat.auto_applied(), None);
        assert_eq!(
            lines(&chat),
            vec!["Auto-apply is off because the folder changed"]
        );
    }

    // The `/write` grant and auto-apply are apart: one never moves the other.
    #[test]
    fn the_write_grant_neither_gives_nor_ends_it() {
        let mut chat = ChatState::new(None);
        chat.set_write_granted(true);
        assert_eq!(chat.auto_apply(), AutoApply::Off);
        let mut chat = held();
        chat.set_write_granted(true);
        chat.set_write_granted(false);
        assert_eq!(chat.auto_apply(), AutoApply::On);
    }
}
