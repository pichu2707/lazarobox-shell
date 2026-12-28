//! The review view drawn over a chat pane (chat-pane: "Batch review view";
//! code-write: "Batch review and coverage gate"). The clock is a fake one:
//! the view takes `now` as an argument.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ratatui::{
    Terminal,
    backend::TestBackend,
    buffer::{Buffer, CellWidth},
    layout::Rect,
    widgets::Widget,
};

use super::chat::ChatView;
use crate::core::ai::chat::{
    ChatState,
    approval::ApprovalAsk,
    engine::CallId,
    review::{ARM_DELAY, BatchReview, CommitReview, layout},
    review_view::{
        Move, ReviewView,
        testing::{coarse_of, edit_of, numbered, review_of},
    },
};
use crate::core::ai::tools::diff::escape;
use crate::ui::theme::LazaroboxTheme;

fn t0() -> Instant {
    use std::sync::OnceLock;
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn at(ms: u64) -> Instant {
    t0() + Duration::from_millis(ms)
}

/// A chat whose pending approval is `review`, open in a `w` x `h` pane.
fn reviewing(review: Arc<BatchReview>, w: usize, h: usize) -> ChatState {
    let mut chat = ChatState::new(None);
    let ask = ApprovalAsk::Batch(review.clone());
    chat.approvals_mut()
        .request_call(ask, 1, CallId(1), None)
        .unwrap();
    chat.approvals_mut()
        .set_review(ReviewView::new(review, (w, h)));
    chat
}

fn page_to_the_end(chat: &mut ChatState, size: (usize, usize)) {
    let (w, h) = (
        u16::try_from(size.0).unwrap(),
        u16::try_from(size.1).unwrap(),
    );
    draw(chat, at(0), w, h);
    let total = chat.approvals().review().unwrap().total();
    for _ in 0..total {
        chat.approvals_mut()
            .review_mut()
            .unwrap()
            .scroll(Move::PageDown, size);
        draw(chat, at(0), w, h);
    }
}

/// Draws the chat as the event loop does: a frame, then the rows it showed
/// count as seen, and another frame while the counter on screen is stale.
fn draw(chat: &mut ChatState, now: Instant, w: u16, h: u16) -> TestBackend {
    loop {
        let shown = frame(chat, now, w, h);
        let again = chat
            .approvals_mut()
            .review_mut()
            .is_some_and(ReviewView::credit_drawn);
        if !again {
            return shown;
        }
    }
}

fn frame(chat: &ChatState, now: Instant, w: u16, h: u16) -> TestBackend {
    let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            frame.render_widget(
                ChatView::new(chat, &LazaroboxTheme::default()).now(now),
                area,
            );
        })
        .unwrap();
    terminal.backend().clone()
}

fn rows(backend: &TestBackend) -> Vec<String> {
    let buf = backend.buffer();
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

fn flat(backend: &TestBackend) -> String {
    rows(backend).join("\n")
}

#[test]
fn a_fresh_review_counts_what_remains_and_y_reads_as_locked() {
    let mut chat = reviewing(numbered(30), 60, 14);
    insta::assert_snapshot!("review_fresh_60x14", flat(&draw(&mut chat, at(0), 60, 14)));
}

#[test]
fn a_y_on_a_locked_gate_says_what_is_missing_for_two_seconds() {
    let mut chat = reviewing(numbered(30), 60, 14);
    draw(&mut chat, at(0), 60, 14);
    let view = chat.approvals_mut().review_mut().unwrap();
    let left = view.remaining();
    view.y_pressed(at(900));
    let hint = format!("scroll ↓ · {left} lines unseen · y needs all");
    let shown = draw(&mut chat, at(2_899), 60, 14);
    assert_eq!(rows(&shown)[0].trim_end(), hint);
    let later = draw(&mut chat, at(2_900), 60, 14);
    assert!(
        rows(&later)[0].ends_with("↓ to unlock y"),
        "{:?}",
        rows(&later)
    );
}

#[test]
fn a_narrow_pane_keeps_the_action_of_the_hint_visible() {
    let mut chat = reviewing(numbered(30), 24, 10);
    draw(&mut chat, at(0), 24, 10);
    let view = chat.approvals_mut().review_mut().unwrap();
    let left = view.remaining();
    view.y_pressed(at(100));
    let shown = draw(&mut chat, at(200), 24, 10);
    assert_eq!(
        rows(&shown)[0].trim_end(),
        format!("scroll ↓ · {left} unseen")
    );
    insta::assert_snapshot!("review_locked_hint_24x10", flat(&shown));
    // Even a few columns less keep the action first.
    let mut tiny = reviewing(numbered(30), 12, 10);
    draw(&mut tiny, at(0), 12, 10);
    tiny.approvals_mut()
        .review_mut()
        .unwrap()
        .y_pressed(at(100));
    let shown = draw(&mut tiny, at(200), 12, 10);
    assert!(
        rows(&shown)[0].starts_with("scroll ↓ · "),
        "{:?}",
        rows(&shown)
    );
}

#[test]
fn a_y_on_a_batch_that_cannot_be_approved_says_so() {
    for (review, wanted) in [
        (numbered(2100), "y can't approve this batch · press n"),
        (review_of(&[]), "y can't approve this batch · press n"),
    ] {
        let mut chat = reviewing(review, 70, 8);
        draw(&mut chat, at(0), 70, 8);
        chat.approvals_mut()
            .review_mut()
            .unwrap()
            .y_pressed(at(100));
        let shown = draw(&mut chat, at(200), 70, 8);
        assert_eq!(rows(&shown)[0].trim_end(), wanted);
        let later = draw(&mut chat, at(2_100), 70, 8);
        assert!(
            !rows(&later)[0].contains("can't approve"),
            "{:?}",
            rows(&later)
        );
    }
}

#[test]
fn a_y_with_every_line_seen_shows_no_hint() {
    let mut chat = reviewing(numbered(30), 60, 14);
    page_to_the_end(&mut chat, (60, 14));
    chat.approvals_mut()
        .review_mut()
        .unwrap()
        .y_pressed(at(100));
    let shown = draw(&mut chat, at(200), 60, 14);
    assert!(rows(&shown)[0].contains("y in 0.6s"), "{:?}", rows(&shown));
}

#[test]
fn everything_seen_but_the_delay_not_over_counts_down() {
    let mut chat = reviewing(numbered(30), 60, 14);
    page_to_the_end(&mut chat, (60, 14));
    insta::assert_snapshot!(
        "review_countdown_60x14",
        flat(&draw(&mut chat, at(400), 60, 14))
    );
}

#[test]
fn everything_seen_and_the_delay_over_enables_y() {
    let mut chat = reviewing(numbered(30), 60, 14);
    page_to_the_end(&mut chat, (60, 14));
    let shown = draw(&mut chat, at(800), 60, 14);
    assert!(rows(&shown)[0].contains("y ready"), "{:?}", rows(&shown));
    assert!(
        rows(&shown)[13].starts_with("n reject · y approve"),
        "{:?}",
        rows(&shown)
    );
    insta::assert_snapshot!("review_ready_60x14", flat(&shown));
}

#[test]
fn the_countdown_follows_the_clock_it_is_given() {
    let mut chat = reviewing(numbered(3), 60, 14);
    page_to_the_end(&mut chat, (60, 14));
    for (ms, wanted) in [
        (0, "y in 0.8s"),
        (50, "y in 0.8s"),
        (300, "y in 0.5s"),
        (700, "y in 0.1s"),
    ] {
        let first = rows(&draw(&mut chat, at(ms), 60, 14)).remove(0);
        assert!(first.contains(wanted), "{ms}: {first}");
    }
    assert!(ARM_DELAY.as_millis() == 800);
}

#[test]
fn a_scrolled_view_shows_the_rows_it_scrolled_to() {
    let mut chat = reviewing(numbered(30), 60, 14);
    draw(&mut chat, at(0), 60, 14);
    let view = chat.approvals_mut().review_mut().unwrap();
    view.scroll(Move::PageDown, (60, 14));
    insta::assert_snapshot!(
        "review_scrolled_60x14",
        flat(&draw(&mut chat, at(0), 60, 14))
    );
}

#[test]
fn a_build_file_carries_its_warning() {
    let mut chat = reviewing(review_of(&[("Makefile", "all:\n\tcc x.c\n", true)]), 70, 12);
    insta::assert_snapshot!(
        "review_build_file_70x12",
        flat(&draw(&mut chat, at(0), 70, 12))
    );
}

#[test]
fn a_coarse_diff_carries_its_warning() {
    let mut chat = reviewing(coarse_of(), 70, 12);
    let text = rows(&draw(&mut chat, at(0), 70, 12)).join("\n");
    assert!(text.contains("warning: coarse diff"), "{text}");
    insta::assert_snapshot!("review_coarse_70x12", flat(&draw(&mut chat, at(0), 70, 12)));
}

#[test]
fn a_batch_too_large_offers_only_to_discard_and_says_why() {
    let mut chat = reviewing(numbered(2100), 70, 12);
    page_to_the_end(&mut chat, (70, 12));
    let shown = draw(&mut chat, at(60_000), 70, 12);
    let r = rows(&shown);
    assert!(r[0].contains("too large to review"), "{r:?}");
    assert!(!r.iter().any(|l| l.contains("y approve")), "{r:?}");
    assert!(r[11].starts_with("n discard"), "{r:?}");
    insta::assert_snapshot!("review_too_large_70x12", flat(&shown));
}

#[test]
fn an_empty_batch_is_the_same_view() {
    let mut chat = reviewing(review_of(&[]), 70, 8);
    let r = rows(&draw(&mut chat, at(60_000), 70, 8));
    assert_eq!(r[0].trim_end(), "empty batch: nothing to approve · press n");
    assert!(r[7].starts_with("n discard"), "{r:?}");
}

#[test]
fn a_long_line_wraps_with_the_continuation_marker() {
    let long = "x".repeat(50);
    let mut chat = reviewing(review_of(&[("a.txt", &format!("{long}\n"), false)]), 24, 10);
    insta::assert_snapshot!(
        "review_wrapped_24x10",
        flat(&draw(&mut chat, at(0), 24, 10))
    );
}

#[test]
fn hidden_characters_are_drawn_as_escapes_never_raw() {
    let mut chat = reviewing(
        edit_of(
            "a.txt",
            "ok\nold\u{202E}y\n\u{1b}[31m\n",
            "old\u{202E}y",
            "new",
        ),
        60,
        14,
    );
    let shown = draw(&mut chat, at(0), 60, 14);
    let text = rows(&shown).join("\n");
    assert!(text.contains("-old<U+202E>y"), "{text}");
    assert!(
        !text.chars().any(|c| c.is_control() && c != '\n'),
        "{text:?}"
    );
    assert!(!text.contains('\u{202E}') && !text.contains('\u{1b}'));
}

#[test]
fn the_secret_a_diff_holds_is_shown_to_the_user() {
    // The renderer is the one place the rows go: the user must see what
    // `y` would write and what it replaces.
    let mut chat = reviewing(
        edit_of(
            "a.txt",
            "token=hunter2\nkeep\n",
            "token=hunter2",
            "token=next",
        ),
        60,
        14,
    );
    let text = rows(&draw(&mut chat, at(0), 60, 14)).join("\n");
    assert!(
        text.contains("-token=hunter2") && text.contains("+token=next"),
        "{text}"
    );
}

#[test]
fn a_small_pane_sheds_the_body_first_and_keeps_the_way_out() {
    let mut chat = reviewing(numbered(5), 30, 2);
    insta::assert_snapshot!("review_2_rows", flat(&draw(&mut chat, at(0), 30, 2)));
    let mut chat = reviewing(numbered(5), 30, 1);
    insta::assert_snapshot!("review_1_row", flat(&draw(&mut chat, at(0), 30, 1)));
}

#[test]
fn no_size_draws_outside_its_area_or_panics() {
    for review in [numbered(40), numbered(2100), review_of(&[])] {
        for h in 0..=25u16 {
            for w in [0u16, 1, 2, 3, 10, 24, 80] {
                let mut chat = reviewing(review.clone(), usize::from(w), usize::from(h));
                if h > 0 && w > 0 {
                    page_to_the_end(&mut chat, (usize::from(w), usize::from(h)));
                }
                let area = Rect::new(0, 0, w, h);
                let mut buf = Buffer::empty(area);
                ChatView::new(&chat, &LazaroboxTheme::default())
                    .now(at(0))
                    .render(area, &mut buf);
                let _ = ChatView::new(&chat, &LazaroboxTheme::default()).cursor(area);
            }
        }
    }
}

#[test]
fn the_review_takes_the_real_cursor() {
    let chat = reviewing(numbered(5), 60, 14);
    let theme = LazaroboxTheme::default();
    let view = ChatView::new(&chat, &theme);
    assert_eq!(view.cursor(Rect::new(0, 0, 60, 14)), None);
}

#[test]
fn the_keys_row_keeps_n_first_then_y_then_the_scroll_hints() {
    for (w, ready, wanted) in [
        (10u16, true, "n reject ·"),
        (19, true, "n reject · y approv"),
        (24, true, "n reject · y approve · ↑"),
        (10, false, "n reject ·"),
        (19, false, "n reject · y locked"),
        (24, false, "n reject · y locked · ↑↓"),
        (28, false, "n reject · y after scrolling"),
    ] {
        let mut chat = reviewing(numbered(3), usize::from(w), 6);
        if ready {
            page_to_the_end(&mut chat, (usize::from(w), 6));
        }
        let now = if ready {
            at(ARM_DELAY.as_millis() as u64)
        } else {
            at(0)
        };
        let last = rows(&draw(&mut chat, now, w, 6)).remove(5);
        assert_eq!(last, wanted, "width {w}, ready {ready}");
    }
}

#[test]
fn the_mode_badge_does_not_cover_the_counter_in_auto_mode() {
    use crate::core::ai::config::ApprovalMode;
    let mut chat = reviewing(numbered(3), 36, 6);
    chat.set_approval_mode(ApprovalMode::Run);
    chat.set_run_hint(true);
    assert!(chat.mode_badge().is_some());
    page_to_the_end(&mut chat, (36, 6));
    let first = rows(&draw(&mut chat, at(ARM_DELAY.as_millis() as u64), 36, 6)).remove(0);
    assert!(first.ends_with("y ready"), "{first:?}");
    assert!(!first.contains("AUTO"), "{first:?}");
}

// Spec (git-tools, commit: Review shows message and diff): the commit review
// is the batch view with the signing notice and the message above the diff.
#[test]
fn a_commit_review_shows_the_notice_the_message_and_the_staged_diff() {
    use crate::core::ai::chat::review::CommitReview;
    let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 111..222 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-old\n+new\n";
    let commit = Arc::new(CommitReview::new(
        "feat: new\n\nWhy it changes.",
        None,
        &[],
        diff.as_bytes(),
    ));
    let mut chat = ChatState::new(None);
    chat.approvals_mut()
        .request_call(ApprovalAsk::Commit(commit.clone()), 1, CallId(1), None)
        .unwrap();
    chat.approvals_mut()
        .set_review(ReviewView::new(commit.review().clone(), (60, 20)));
    let shown = draw(&mut chat, at(0), 60, 20);
    let text = flat(&shown);
    for needle in [
        "signing disabled for this commit",
        "feat: new",
        "Why it changes.",
        "+new",
        "-old",
    ] {
        assert!(text.contains(needle), "{needle}: {text}");
    }
    insta::assert_snapshot!("commit_review_60x20", text);
}

// The chat view hands the folder it was given to the review, and only there:
// a view built without one draws the header as it always did.
#[test]
fn the_chat_view_passes_its_folder_to_the_review_header() {
    let chat = reviewing(numbered(30), 60, 14);
    let theme = LazaroboxTheme::default();
    let draw_with = |folder: Option<&str>| {
        let mut terminal = Terminal::new(TestBackend::new(100, 14)).unwrap();
        terminal
            .draw(|frame| {
                let view = ChatView::new(&chat, &theme).now(at(0)).folder(folder);
                frame.render_widget(view, frame.area());
            })
            .unwrap();
        rows(terminal.backend())[0].clone()
    };
    let plain = draw_with(None);
    assert!(!plain.contains("~/app"), "{plain}");
    assert_eq!(draw_with(Some("~/app")), format!("~/app · {plain}"));
}

// ---- chat-write-grant: the keys row names a, Enter, Esc and Ctrl+C ----------

/// The keys row of a review that is ready to answer, in a pane `w` wide.
fn ready_keys(mut chat: ChatState, w: u16, name: &str) -> String {
    let size = (usize::from(w), 8);
    page_to_the_end(&mut chat, size);
    let now = at(ARM_DELAY.as_millis() as u64 + 1);
    let shown = draw(&mut chat, now, w, 8);
    insta::assert_snapshot!(format!("review_keys_{name}_{w}"), flat(&shown));
    rows(&shown).remove(7)
}

#[test]
fn a_batch_review_names_enter_esc_and_ctrl_c() {
    let keys = ready_keys(reviewing(numbered(3), 120, 8), 120, "batch");
    assert_eq!(
        keys,
        "n reject · y approve · ↑↓ PgUp PgDn scroll · Esc reject · Ctrl+C cancel · Enter approve"
    );
}

#[test]
fn a_is_in_the_footer_only_while_it_is_offered() {
    use crate::core::ai::config::ApprovalMode;
    let mut run = reviewing(numbered(3), 140, 8);
    run.set_run_hint(true);
    run.set_approval_mode(ApprovalMode::Run);
    assert!(run.offers_auto_apply());
    let keys = ready_keys(run, 140, "run");
    assert_eq!(
        keys,
        "n reject · y approve · a approve+auto-apply · ↑↓ PgUp PgDn scroll · Esc reject · Ctrl+C cancel · Enter approve"
    );
    // The mode changed under an open review: the same chat stops offering it.
    let mut ask = reviewing(numbered(3), 140, 8);
    ask.set_run_hint(true);
    assert!(!ask.offers_auto_apply());
    assert!(!ready_keys(ask, 140, "ask").contains("a approve"));
}

#[test]
fn a_commit_review_has_no_enter_in_its_footer() {
    use crate::core::ai::chat::review::CommitReview;
    let review = review_of(&[("a.txt", "one\n", false)]);
    let diff = "diff --git a/a.txt b/a.txt\n@@ -0,0 +1,1 @@\n+x\n";
    let commit = CommitReview::new("feat: x", None, &[], diff.as_bytes());
    let mut chat = ChatState::new(None);
    chat.approvals_mut()
        .request_call(ApprovalAsk::Commit(Arc::new(commit)), 1, CallId(1), None)
        .unwrap();
    chat.approvals_mut()
        .set_review(ReviewView::new(review, (120, 8)));
    let keys = ready_keys(chat, 120, "commit");
    assert_eq!(
        keys,
        "n reject · y approve · ↑↓ PgUp PgDn scroll · Esc reject · Ctrl+C cancel"
    );
}

#[test]
fn a_locked_gate_and_a_discard_name_esc_and_ctrl_c_too() {
    let mut locked = reviewing(numbered(30), 120, 8);
    let last = rows(&draw(&mut locked, at(0), 120, 8)).remove(7);
    assert_eq!(
        last,
        "n reject · y after scrolling · ↑↓ PgUp PgDn scroll · Esc reject · Ctrl+C cancel"
    );
    let mut big = reviewing(numbered(2100), 120, 8);
    let last = rows(&draw(&mut big, at(0), 120, 8)).remove(7);
    assert_eq!(
        last,
        "n discard · ↑↓ PgUp PgDn scroll · Esc discard · Ctrl+C cancel"
    );
}

/// The rows of a review of `lines`, drawn by the real view.
fn drawn(lines: &[String], width: u16) -> Vec<String> {
    let review = CommitReview::new(&lines.join("\n"), None, &[], b"");
    let height = u16::try_from(lines.len() + 20).unwrap();
    let mut view = ReviewView::new(review.review().clone(), (width.into(), height.into()));
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    view.scroll(Move::Top, (width.into(), height.into()));
    let keys = super::review::Keys::default();
    super::review::render(
        &view,
        keys,
        at(0),
        None,
        &LazaroboxTheme::default(),
        area,
        &mut buf,
    );
    (0..height)
        .map(|y| (0..width).map(|x| buf[(x, y)].symbol()).collect::<String>())
        .collect()
}

// The terminal draws nothing for a character with no width, and ratatui drops
// it: each one must be written out. The table of invisible characters here is
// the one of Unicode, not ours.
#[test]
fn every_character_is_drawn_or_written_out_as_its_code() {
    use unicode_width::UnicodeWidthChar;
    let ignorable = regex::Regex::new(r"^\p{Default_Ignorable_Code_Point}$").unwrap();
    let all: Vec<char> = ('\0'..=char::MAX)
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .collect();
    for chunk in all.chunks(8 * 1000) {
        let lines: Vec<String> = chunk
            .chunks(8)
            .map(|cs| cs.iter().fold("a".to_owned(), |s, c| format!("{s}{c}a")))
            .collect();
        let rows = drawn(&lines, 120);
        let first = rows
            .iter()
            .position(|r| r.contains("commit message"))
            .unwrap()
            + 1;
        for (cs, row) in chunk.chunks(8).zip(&rows[first..]) {
            for c in cs {
                let code = format!("<U+{:04X}>", u32::from(*c));
                if row.contains(&code) {
                    continue;
                }
                let mut buf = [0; 4];
                assert!(row.contains(*c), "{code} is not on screen: {row:?}");
                assert!(!ignorable.is_match(c.encode_utf8(&mut buf)), "{code}");
                assert!(!c.is_control(), "{code}");
                // A mark sits on the letter before it.
                assert!(
                    c.width() != Some(0) || row.contains(&format!("a{c}")),
                    "{code}"
                );
            }
        }
    }
}

#[test]
fn a_letter_takes_three_marks_and_the_rest_are_written_out() {
    let pile = format!("a{}b", "\u{301}".repeat(100));
    assert_eq!(escape(&pile).matches("<U+0301>").count(), 97);
    let rows = drawn(&[pile], 100);
    let text = rows.concat();
    assert!(text.contains(&format!("a{}<U+0301>", "\u{301}".repeat(3))));
}

#[test]
fn ordinary_scripts_and_emoji_stay_as_they_are() {
    for text in [
        "cafe\u{301} \u{1f44d}\u{1f3fd} \u{1f1ea}\u{1f1f8} \u{1f980}",
        // Arabic with its vowel marks, Devanagari, Hangul as syllables and as
        // the separate letters macOS writes, Thai.
        "\u{645}\u{64f}\u{62d}\u{64e}\u{645}\u{651}\u{64e}\u{62f}",
        "\u{915}\u{94d}\u{937}\u{947}\u{924}\u{94d}\u{930}",
        "\u{d55c}\u{ae00} \u{1112}\u{1161}\u{11ab}",
        "\u{e17}\u{e35}\u{e48}",
    ] {
        assert_eq!(escape(text), text);
    }
    // Joined emoji are drawn with the join written out.
    assert_eq!(
        escape("\u{1f468}\u{200d}\u{1f469} \u{2764}\u{fe0f}!"),
        "\u{1f468}<U+200D>\u{1f469} \u{2764}<U+FE0F>!"
    );
}

// A text that spells an escape cannot pass for one.
#[test]
fn a_literal_escape_is_told_from_a_real_one() {
    assert_eq!(escape("<U+200B>\u{200b}"), "<U+003C>U+200B><U+200B>");
    assert_eq!(escape("a < b <u+1> <U"), "a < b <u+1> <U");
}

#[test]
fn a_mark_with_no_letter_before_it_is_written_out() {
    assert_eq!(escape("\u{301}"), "<U+0301>");
    assert_eq!(escape(" \u{301}"), " <U+0301>");
    assert_eq!(escape("a\u{200b}\u{301}"), "a<U+200B><U+0301>");
    assert_eq!(escape("a\u{200d}\u{301}"), "a<U+200D><U+0301>");
    assert_eq!(escape("a\u{1161}"), "a<U+1161>");
    assert_eq!(escape("a\u{180b}"), "a<U+180B>");
}

/// Draws every row of a review of `lines` as the real view does and compares
/// the cells with the row: a cell the terminal does not show, or a text cut
/// at the edge, makes them differ.
fn assert_rows_are_drawn_whole(lines: &[String], width: u16) {
    let review = CommitReview::new(&lines.join("\n"), None, &[], b"");
    let rows = layout(review.review().doc(), width.into());
    let height = u16::try_from(rows.rows().len() + 2).unwrap();
    let size = (width.into(), height.into());
    let view = ReviewView::new(review.review().clone(), size);
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    let keys = super::review::Keys::default();
    let theme = LazaroboxTheme::default();
    super::review::render(&view, keys, at(0), None, &theme, area, &mut buf);
    for (y, row) in rows.rows().iter().enumerate() {
        if !row.fits(width.into()) {
            continue;
        }
        let (mut shown, mut x) = (String::new(), 0);
        while x < width {
            let cell = &buf[(x, u16::try_from(y).unwrap() + 1)];
            shown.push_str(cell.symbol());
            x += cell.cell_width().max(1);
        }
        let text = row.text_for_review_renderer_only();
        assert_eq!(shown.trim_end(), text.trim_end(), "{width}: {text:?}");
    }
}

// What counts as seen is what is on screen: the width a row is measured with
// is the width ratatui draws it with, for every character and any mix.
#[test]
fn every_row_is_drawn_whole_for_every_character_and_any_mix() {
    let all: Vec<char> = ('\0'..=char::MAX)
        .filter(|c| !matches!(c, '\n' | '\r' | '\t'))
        .collect();
    for chunk in all.chunks(8000) {
        let line = |cs: &[char]| cs.iter().fold("a".to_owned(), |s, c| format!("{s}{c}{c}b"));
        let lines: Vec<String> = chunk.chunks(40).map(line).collect();
        assert_rows_are_drawn_whole(&lines, 23);
    }
    // A fixed sequence of mixes, with more of the characters that join.
    let joins: Vec<char> = "\u{ff9e}\u{ff9f}\u{ff76}\u{ff8a}\u{301}\u{3099}\u{200d}\u{fe0f}\u{1f468}\u{1f3fd}\u{1f1ea}\u{1100}\u{1161}\u{11a8}\u{915}\u{94d}\u{93f}\u{e33}\u{600}日a "
        .chars()
        .collect();
    let mut seed = 1_u64;
    let mut next = |n: usize| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        usize::try_from(seed >> 33).unwrap() % n
    };
    for width in [1, 2, 3, 7, 40, 80] {
        let lines: Vec<String> = (0..200)
            .map(|_| {
                (0..60)
                    .map(|_| match next(4) {
                        0 => all[next(all.len())],
                        _ => joins[next(joins.len())],
                    })
                    .collect()
            })
            .collect();
        assert_rows_are_drawn_whole(&lines, width);
    }
}
