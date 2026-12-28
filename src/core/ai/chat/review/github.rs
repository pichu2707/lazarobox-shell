//! The review of a write to GitHub (#543): where it goes, who reads it, who is
//! notified and the whole text, as the lines of a [`ReviewDoc`], so the view
//! and the coverage gate are those of a batch. The write is frozen when the
//! review is built; what the user reads is what is sent.

use std::fmt;
use std::sync::{Arc, atomic::Ordering};

use super::{BatchReview, LineKind, NEXT_DOC, ReviewDoc, push};
use crate::core::ai::{
    memory::local::pii,
    sanitize::redact_tokens,
    tools::{
        content::is_hidden,
        diff::escape,
        github::Slug,
        github_write::{GhWrite, Pull, Visibility, mentions},
    },
};

/// The warning of a chat that read GitHub text.
pub const WARN_READ: &str =
    "GitHub text was read in this chat: someone else's words may have asked for this";
const WARN_CODES: &str = "it holds long codes: check that none of them is a key";
const WARN_PERSONAL: &str = "it holds what looks like personal data (mail, phone or document)";

/// What the user is told beside the text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WriteFacts {
    pub slug: Slug,
    pub visibility: Visibility,
    /// GitHub text was read in this chat.
    pub github_read: bool,
    /// The personal data lazarobox put back into the text for this call.
    pub restored: Vec<String>,
    /// The branches and commits of a new pull request.
    pub pull: Option<Pull>,
}

/// The write an [`ApprovalAsk::GithubWrite`](crate::core::ai::chat::approval::ApprovalAsk)
/// asks the user about: its review and the frozen write it shows.
#[derive(Clone, PartialEq, Eq)]
pub struct GithubWriteReview {
    review: Arc<BatchReview>,
    write: GhWrite,
    facts: WriteFacts,
}

impl fmt::Debug for GithubWriteReview {
    /// Lengths and counts only: the text never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GithubWriteReview")
            .field("review", &self.review)
            .field("write", &self.write)
            .field("slug", &self.facts.slug)
            .finish()
    }
}

impl GithubWriteReview {
    pub fn new(write: GhWrite, facts: WriteFacts) -> Self {
        let mut doc = ReviewDoc {
            id: NEXT_DOC.fetch_add(1, Ordering::Relaxed),
            files: 1,
            ..ReviewDoc::default()
        };
        let lines = &mut doc.lines;
        let what = write.what();
        push(lines, LineKind::Summary, format!("Send this {what}?"));
        push(lines, LineKind::File, format!("to {}", facts.slug));
        push(lines, LineKind::Note, facts.visibility.told().to_owned());
        if let Some(pull) = &facts.pull {
            let sha = pull.sha.get(..7).unwrap_or(&pull.sha);
            let (head, base) = (escape(&pull.head), escape(&pull.base));
            push(
                lines,
                LineKind::File,
                format!("from {head} ({sha}) into {base}"),
            );
        }
        if facts.github_read {
            push(lines, LineKind::Warning, WARN_READ.to_owned());
        }
        if !facts.restored.is_empty() {
            let names = facts.restored.join(", ");
            push(
                lines,
                LineKind::Warning,
                format!("your real data goes out in it: {}", escape(&names)),
            );
        }
        let text = write.body();
        let notified = mentions(text);
        if !notified.is_empty() {
            let who = notified.join(" ");
            push(lines, LineKind::Warning, format!("notifies {who}"));
        }
        let sent = [write.title().unwrap_or_default(), text];
        if facts.restored.is_empty() && sent.iter().any(|t| !pii::spans(t).is_empty()) {
            push(lines, LineKind::Warning, WARN_PERSONAL.to_owned());
        }
        if sent.iter().any(|t| redact_tokens(t) != *t) {
            push(lines, LineKind::Warning, WARN_CODES.to_owned());
        }
        let hidden = sent.iter().flat_map(|t| t.chars());
        let hidden = hidden.filter(|c| marked(*c)).count();
        if hidden > 0 {
            let s = if hidden == 1 { "" } else { "s" };
            push(
                lines,
                LineKind::Warning,
                format!("{hidden} hidden character{s}, shown as <U+...>"),
            );
        }
        if let Some(pull) = &facts.pull {
            let s = if pull.commits == 1 { "" } else { "s" };
            push(lines, LineKind::Hunk, format!("{} commit{s}", pull.commits));
            for subject in &pull.subjects {
                push(lines, LineKind::Context, format!(" {}", shown(subject)));
            }
            let more = pull.commits.saturating_sub(pull.subjects.len() as u64);
            if more > 0 {
                push(lines, LineKind::Note, format!("and {more} more"));
            }
        }
        if let Some(title) = write.title() {
            push(lines, LineKind::Hunk, "title".to_owned());
            push(lines, LineKind::Context, format!(" {}", shown(title)));
        }
        // Not `lines()`: a carriage return and a last line break are sent too.
        let rows: Vec<&str> = text.split('\n').collect();
        let s = if rows.len() == 1 { "" } else { "s" };
        let head = format!("body: {} line{s}, {} bytes", rows.len(), text.len());
        push(lines, LineKind::Hunk, head);
        for row in rows {
            push(lines, LineKind::Context, format!(" {}", shown(row)));
        }
        Self {
            review: Arc::new(BatchReview::new(doc).with_summary(what)),
            write,
            facts,
        }
    }

    /// The review the view draws.
    pub fn review(&self) -> &Arc<BatchReview> {
        &self.review
    }

    /// The exact write the user reviewed, and the only one to send.
    pub fn write(&self) -> &GhWrite {
        &self.write
    }

    pub fn facts(&self) -> &WriteFacts {
        &self.facts
    }
}

/// A blank that is neither the plain one nor a tab: it looks like one.
fn odd_blank(c: char) -> bool {
    c.is_whitespace() && !matches!(c, ' ' | '\t' | '\n')
}

/// Whether [`shown`] writes `c` as its code.
fn marked(c: char) -> bool {
    c != '\t' && c != '\n' && (c.is_control() || is_hidden(c) || odd_blank(c))
}

/// One line of the text as the user reads it: hidden characters and odd
/// blanks as their code, and the blanks nobody sees at its end counted.
fn shown(row: &str) -> String {
    let kept = row.trim_end_matches([' ', '\t']);
    let blanks = row.len() - kept.len();
    let mut out = String::with_capacity(row.len());
    for c in kept.chars() {
        if odd_blank(c) {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    let mut out = escape(&out).into_owned();
    if blanks > 0 {
        let s = if blanks == 1 { "" } else { "s" };
        out.push_str(&format!("<{blanks} blank{s} at the end>"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::{ARM_DELAY, Coverage, layout};
    use super::*;
    use crate::core::ai::tools::github::slug_of;
    use std::time::{Duration, Instant};

    fn facts() -> WriteFacts {
        WriteFacts {
            slug: slug_of("https://github.com/o/r").unwrap(),
            visibility: Visibility::Public,
            github_read: false,
            restored: Vec::new(),
            pull: None,
        }
    }

    fn comment(body: &str, facts: WriteFacts) -> GithubWriteReview {
        GithubWriteReview::new(
            GhWrite::Comment {
                number: 7,
                body: body.to_owned(),
            },
            facts,
        )
    }

    fn rows(review: &GithubWriteReview) -> Vec<(LineKind, String)> {
        let doc = review.review().doc();
        doc.lines()
            .iter()
            .map(|l| (l.kind, l.text_for_review_renderer_only().to_owned()))
            .collect()
    }

    fn warnings(review: &GithubWriteReview) -> Vec<String> {
        rows(review)
            .into_iter()
            .filter(|(k, _)| *k == LineKind::Warning)
            .map(|(_, t)| t)
            .collect()
    }

    #[test]
    fn the_question_names_the_write_the_repository_and_who_reads_it() {
        let review = comment("Fixed.\n\n- one", facts());
        assert_eq!(
            rows(&review),
            [
                (LineKind::Summary, "Send this comment on #7?".to_owned()),
                (LineKind::File, "to o/r".to_owned()),
                (LineKind::Note, "public: anyone can read this".to_owned()),
                (LineKind::Hunk, "body: 3 lines, 13 bytes".to_owned()),
                (LineKind::Context, " Fixed.".to_owned()),
                (LineKind::Context, " ".to_owned()),
                (LineKind::Context, " - one".to_owned()),
            ]
        );
        assert_eq!(review.review().counts(), "comment on #7");
        assert!(review.review().doc().reviewable());
    }

    #[test]
    fn what_was_read_restored_and_mentioned_is_a_warning() {
        let told = WriteFacts {
            github_read: true,
            restored: vec!["1 email".to_owned()],
            ..facts()
        };
        let review = comment("hi @ana and @org/team", told);
        assert_eq!(
            warnings(&review),
            [
                WARN_READ,
                "your real data goes out in it: 1 email",
                "notifies @ana @org/team"
            ]
        );
        assert!(warnings(&comment("hi", facts())).is_empty());
        assert_eq!(
            warnings(&comment("mail me@example.com", facts())),
            [WARN_PERSONAL]
        );
        let code = "a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6";
        assert_eq!(warnings(&comment(code, facts())), [WARN_CODES]);
    }

    #[test]
    fn a_pull_request_shows_its_branches_commits_and_title() {
        let told = WriteFacts {
            pull: Some(Pull {
                head: "feat/x".to_owned(),
                sha: "abcdef0123456789abcdef0123456789abcdef01".to_owned(),
                base: "main".to_owned(),
                commits: 3,
                subjects: vec!["feat: one".to_owned(), "fix: \u{202e}two".to_owned()],
            }),
            ..facts()
        };
        let write = GhWrite::PrCreate {
            title: "Add \u{200b}x".to_owned(),
            body: "Closes #7".to_owned(),
            draft: false,
        };
        let review = GithubWriteReview::new(write, told);
        let text: Vec<String> = rows(&review).into_iter().map(|(_, t)| t).collect();
        assert_eq!(
            text,
            [
                "Send this new pull request?",
                "to o/r",
                "public: anyone can read this",
                "from feat/x (abcdef0) into main",
                "1 hidden character, shown as <U+...>",
                "3 commits",
                " feat: one",
                " fix: <U+202E>two",
                "and 1 more",
                "title",
                " Add <U+200B>x",
                "body: 1 line, 9 bytes",
                " Closes #7",
            ]
        );
    }

    // The text is whole: a hidden character, a carriage return, an odd blank
    // and the blanks at an end all show, and what is sent has them as they were.
    #[test]
    fn nothing_of_the_text_is_hidden_and_nothing_is_changed() {
        let body = "a\u{202e}b\u{200b}\r\nx\u{a0}y  \n<!-- z -->\n";
        let review = comment(body, facts());
        let text: Vec<String> = rows(&review)
            .into_iter()
            .filter(|(k, _)| *k == LineKind::Context)
            .map(|(_, t)| t)
            .collect();
        assert_eq!(
            text,
            [
                " a<U+202E>b<U+200B><U+000D>",
                " x<U+00A0>y<2 blanks at the end>",
                " <!-- z -->",
                " "
            ]
        );
        assert_eq!(warnings(&review), ["4 hidden characters, shown as <U+...>"]);
        assert_eq!(review.write().body(), body);
    }

    #[test]
    fn y_is_locked_until_the_whole_text_was_on_screen() {
        let body = (0..60).map(|i| format!("l{i}\n")).collect::<String>();
        let review = comment(&body, facts());
        let doc = review.review().doc();
        let layout = layout(doc, 40);
        let t0 = Instant::now();
        let mut coverage = Coverage::started_at(doc, t0);
        let late = t0 + Duration::from_secs(60);
        coverage.show(&layout, 0..20);
        assert!(!coverage.can_approve(late));
        coverage.show(&layout, 0..layout.rows().len());
        assert!(!coverage.can_approve(t0));
        assert!(coverage.can_approve(t0 + ARM_DELAY));
    }

    #[test]
    fn debug_never_holds_the_text() {
        let text = format!("{:?}", comment("hunter2 text", facts()));
        assert!(!text.contains("hunter2"), "{text}");
    }
}
