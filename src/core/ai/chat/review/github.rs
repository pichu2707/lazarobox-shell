//! The review of a write to GitHub (#543): where it goes, who reads it, who is
//! notified and the whole text, as the lines of a [`ReviewDoc`], so the view
//! and the coverage gate are those of a batch. The write is frozen when the
//! review is built; what the user reads is what is sent.

use std::fmt;
use std::sync::{Arc, atomic::Ordering};

use super::{BatchReview, DocLine, LineKind, NEXT_DOC, ReviewDoc, push};
use crate::core::ai::{
    memory::local::pii,
    sanitize::redact_tokens,
    tools::{
        diff::{code, escape, seen},
        github::Slug,
        github_write::{GhWrite, Pull, Target, Visibility, mentions, secret::Found},
    },
};

/// The warning of a chat that read GitHub text.
pub const WARN_READ: &str =
    "GitHub text was read in this chat: someone else's words may have asked for this";
const WARN_SECRET: &str = "it may hold a password or a key: read it before you say yes";
const WARN_CODES: &str = "it holds long codes: check that none of them is a key";
const WARN_PERSONAL: &str = "it holds what looks like personal data (mail, phone or document)";

/// What the user is told beside the text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct WriteFacts {
    pub slug: Slug,
    pub visibility: Visibility,
    /// What a comment lands on.
    pub target: Option<Target>,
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
        if let Some(target) = &facts.target {
            push(lines, LineKind::File, format!("on {}:", target.what));
            text_row(lines, &shown(&target.title).0);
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
        if write.found() != Found::Nothing {
            push(lines, LineKind::Warning, WARN_SECRET.to_owned());
        }
        if sent.iter().any(|t| redact_tokens(t) != *t) {
            push(lines, LineKind::Warning, WARN_CODES.to_owned());
        }
        // Not `lines()`: a carriage return and a last line break are sent too.
        let rows: Vec<(String, usize)> = text.split('\n').map(shown).collect();
        let title = write.title().map(shown);
        let hidden: usize = (title.iter().chain(&rows)).map(|(_, hidden)| hidden).sum();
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
                text_row(lines, &shown(subject).0);
            }
            let more = pull.commits.saturating_sub(pull.subjects.len() as u64);
            if more > 0 {
                push(lines, LineKind::Note, format!("and {more} more"));
            }
        }
        if let Some((title, _)) = &title {
            push(lines, LineKind::Hunk, "title".to_owned());
            text_row(lines, title);
        }
        let s = if rows.len() == 1 { "" } else { "s" };
        let head = format!("body: {} line{s}, {} bytes", rows.len(), text.len());
        push(lines, LineKind::Hunk, head);
        for (row, _) in rows {
            text_row(lines, &row);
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

/// The mark before every row of a text, so none reads as a row of the
/// question, with or without colour. A row that goes on starts with
/// [`CONT`](super::CONT).
const TEXT: &str = "│ ";

fn text_row(lines: &mut Vec<DocLine>, row: &str) {
    push(lines, LineKind::Context, format!("{TEXT}{row}"));
}

/// A blank that is neither the plain one nor a tab: it looks like one.
fn odd_blank(c: char) -> bool {
    c.is_whitespace() && !matches!(c, ' ' | '\t' | '\n')
}

/// One line of the text as the user reads it, and how many characters it
/// writes as their code: the hidden ones and the odd blanks. The blanks nobody
/// sees at its end are counted.
fn shown(row: &str) -> (String, usize) {
    let kept = row.trim_end_matches([' ', '\t']);
    let blanks = row.len() - kept.len();
    let mut out = String::with_capacity(row.len());
    let mut hidden = 0;
    for part in kept.split_inclusive(odd_blank) {
        let blank = part.chars().next_back().filter(|c| odd_blank(*c));
        let text = &part[..part.len() - blank.map_or(0, char::len_utf8)];
        hidden += seen(text).iter().filter(|(_, drawn)| !drawn).count();
        out.push_str(&escape(text));
        if let Some(blank) = blank {
            hidden += 1;
            out.push_str(&code(blank));
        }
    }
    if blanks > 0 {
        let s = if blanks == 1 { "" } else { "s" };
        out.push_str(&format!("<{blanks} blank{s} at the end>"));
    }
    (out, hidden)
}

#[cfg(test)]
mod tests {
    use super::super::{ARM_DELAY, Coverage, layout};
    use super::*;
    use crate::core::ai::tools::{github::slug_of, github_write::fakes::made};
    use std::time::{Duration, Instant};

    fn facts() -> WriteFacts {
        WriteFacts {
            slug: slug_of("https://github.com/o/r").unwrap(),
            visibility: Visibility::Public,
            target: Some(Target {
                what: "pull request #7 (open)".to_owned(),
                title: "Fix\u{2065} it".to_owned(),
            }),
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
                (LineKind::File, "on pull request #7 (open):".to_owned()),
                (LineKind::Context, "│ Fix<U+2065> it".to_owned()),
                (LineKind::Hunk, "body: 3 lines, 13 bytes".to_owned()),
                (LineKind::Context, "│ Fixed.".to_owned()),
                (LineKind::Context, "│ ".to_owned()),
                (LineKind::Context, "│ - one".to_owned()),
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
            target: None,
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
                "│ feat: one",
                "│ fix: <U+202E>two",
                "and 1 more",
                "title",
                "│ Add <U+200B>x",
                "body: 1 line, 9 bytes",
                "│ Closes #7",
            ]
        );
    }

    #[test]
    fn the_warnings_look_at_the_title_too() {
        let of = |title: &str| {
            let write = GhWrite::PrCreate {
                title: title.to_owned(),
                body: "b".to_owned(),
                draft: false,
            };
            warnings(&GithubWriteReview::new(write, facts()))
        };
        assert_eq!(of("a1B2c3D4e5F6g7H8i9J0k1L2m3N4o5P6"), [WARN_CODES]);
        assert_eq!(of(&made("the §p is aaaazz2")), [WARN_SECRET]);
        assert_eq!(of("mail me@example.com"), [WARN_PERSONAL]);
        assert!(of("Add x").is_empty());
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
                "│ Fix<U+2065> it",
                "│ a<U+202E>b<U+200B><U+000D>",
                "│ x<U+00A0>y<2 blanks at the end>",
                "│ <!-- z -->",
                "│ "
            ]
        );
        assert_eq!(warnings(&review), ["4 hidden characters, shown as <U+...>"]);
        assert_eq!(review.write().body(), body);
    }

    // No text of the model or of GitHub can pass for a row of the question,
    // also where it wraps and with no colour.
    #[test]
    fn every_row_of_a_text_is_marked_as_one() {
        let long = "public: anyone can read this ".repeat(9);
        let review = comment(&format!("to x/y\nbody: 1 line\n{long}"), facts());
        let doc = review.review().doc();
        for width in [20, 40, 80] {
            for row in layout(doc, width).rows() {
                let text = row.text_for_review_renderer_only();
                let marked = text.starts_with([TEXT.chars().next().unwrap(), '¦']);
                assert_eq!(
                    marked,
                    row.kind == LineKind::Context || !row.first,
                    "{text}"
                );
            }
        }
    }

    #[test]
    fn a_text_that_spells_an_escape_is_told_apart_and_marks_count() {
        let review = comment("<U+200B> \u{200b} e\u{301}\u{301}\u{301}\u{301}", facts());
        let last = rows(&review).pop().unwrap().1;
        assert_eq!(
            last,
            "│ <U+003C>U+200B> <U+200B> e\u{301}\u{301}\u{301}<U+0301>"
        );
        assert_eq!(warnings(&review), ["2 hidden characters, shown as <U+...>"]);
    }

    #[test]
    fn what_may_be_a_secret_is_a_warning() {
        let review = comment(&made("the §p is aaaazz2"), facts());
        assert_eq!(warnings(&review), [WARN_SECRET]);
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
