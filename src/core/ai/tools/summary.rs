//! The short texts a tool row shows. Pure.
//!
//! A row is a summary, never content: the argument of a call or one line
//! about its result, flattened to one line, sanitized and capped.

use crate::core::ai::sanitize::clean;
use crate::core::ai::tools::hint::is_hint;

/// The most characters of a summary. A longer text is cut and ends in `…`.
pub const SUMMARY_CAP: usize = 120;

/// The most characters of the row of a hint: its reason and its fix, whole.
/// The row wraps to the pane, so this only bounds what an input can flood.
pub const HINT_CAP: usize = 600;

/// `text` as one line: control and escape sequences are gone, every run of
/// whitespace (newlines included) is one space.
fn flat(text: &str) -> String {
    clean(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn cut(flat: String, cap: usize) -> String {
    if flat.chars().count() <= cap {
        return flat;
    }
    let mut cut: String = flat.chars().take(cap - 1).collect();
    cut.push('…');
    cut
}

/// `text` as one sanitized line of at most [`SUMMARY_CAP`] characters.
pub fn clip(text: &str) -> String {
    cut(flat(text), SUMMARY_CAP)
}

/// The row of a result: [`clip`], except a hint, which keeps its fix up to
/// [`HINT_CAP`].
pub fn clip_result(text: &str) -> String {
    let flat = flat(text);
    let cap = if is_hint(&flat) {
        HINT_CAP
    } else {
        SUMMARY_CAP
    };
    cut(flat, cap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::hint::{Cond, Hint};

    // Spec "A hint is readable whole": the row of a hint keeps its fix, the row
    // of any other result is cut at SUMMARY_CAP, and both stay one clean line.
    #[test]
    fn a_hint_row_is_kept_whole_up_to_its_own_cap() {
        let fix = "check out a branch, then ask again";
        let hint = Hint::user(
            Cond::OnBranch,
            "HEAD is detached, and remote git works on the current branch of origin",
            fix,
        )
        .to_string();
        assert!(hint.chars().count() > SUMMARY_CAP, "{hint}");
        assert_eq!(clip_result(&hint), hint);
        assert!(clip_result(&hint).ends_with(fix));
        // The same length that is not a hint is cut as before.
        let plain = format!("refused: {}", "x".repeat(300));
        assert_eq!(clip_result(&plain), clip(&plain));
        assert_eq!(clip_result(&plain).chars().count(), SUMMARY_CAP);
        // A hint is sanitized like any row, and has an upper bound.
        let messy = format!("{hint}\u{1b}[31m\n\u{7}{}", "y".repeat(HINT_CAP * 2));
        let row = clip_result(&messy);
        assert_eq!(row.chars().count(), HINT_CAP);
        assert!(
            row.ends_with('…') && !row.chars().any(char::is_control),
            "{row}"
        );
        // Every condition opens a hint row; a name that is not one does not.
        for cond in Cond::ALL {
            let text = format!("refused: {}: {}", cond.name(), "z".repeat(200));
            assert!(clip_result(&text).chars().count() > SUMMARY_CAP, "{text}");
        }
        let other = format!("refused: not_a_condition: {}", "z".repeat(200));
        assert_eq!(clip_result(&other).chars().count(), SUMMARY_CAP);
    }

    #[test]
    fn a_short_plain_text_is_kept() {
        assert_eq!(clip("curso-rust"), "curso-rust");
    }

    #[test]
    fn lines_and_runs_of_blanks_become_single_spaces() {
        assert_eq!(clip("  a\n\n b\t\tc \r\n"), "a b c");
    }

    #[test]
    fn escape_sequences_and_controls_do_not_survive() {
        let out = clip("a\u{1b}[31mred\u{1b}[0m \u{7}b\u{1b}]0;title\u{7}c");
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
        assert!(out.starts_with('a') && out.contains("red"), "{out:?}");
    }

    #[test]
    fn a_long_text_is_cut_on_a_character_boundary_with_an_ellipsis() {
        let out = clip(&"é".repeat(SUMMARY_CAP * 2));
        assert_eq!(out.chars().count(), SUMMARY_CAP);
        assert!(out.ends_with('…'));
        let exact = "x".repeat(SUMMARY_CAP);
        assert_eq!(clip(&exact), exact);
    }

    #[test]
    fn nothing_but_blanks_is_empty() {
        assert_eq!(clip(" \n\t"), "");
    }
}
