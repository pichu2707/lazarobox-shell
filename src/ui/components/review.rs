//! The review view drawn over the whole chat pane: a counter on top, the rows
//! of the batch below it and the keys on the last row.
//!
//! The rows are the only place the text of a diff is drawn. They are taken
//! from `ReviewView::visible`, the rows the coverage counts, and each one
//! comes from `text_for_review_renderer_only`: already escaped, so no control,
//! bidi or invisible character reaches the terminal.

use std::time::{Duration, Instant};

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};

use super::{chat::fill, tab_bar::cells};
use crate::{
    core::ai::chat::{
        review::{LineKind, WARN_TRUNCATED},
        review_view::ReviewView,
    },
    ui::theme::LazaroboxTheme,
};

// The way out first: a narrow pane cuts the row from the right, so `n` is the
// last key to go, then `y`, then the scroll hints, then Esc and Ctrl+C.
const KEYS_READY: &str = "n reject · y approve";
const KEYS_LOCKED: &str = "n reject · y after scrolling";
// Where `y after scrolling` no longer fits, `y locked` still says what it is.
const KEYS_LOCKED_NARROW: &str = "n reject · y locked";
const KEYS_DISCARD: &str = "n discard";
const KEYS_SCROLL: &str = "↑↓ PgUp PgDn scroll";

/// The optional keys the row names: they depend on the pending ask.
#[derive(Clone, Copy, Default)]
pub struct Keys {
    /// `a` approves and gives run auto-apply (`ChatState::offers_auto_apply`).
    pub auto_apply: bool,
    /// Enter approves like `y` (a batch review only).
    pub enter: bool,
}

/// The last row: the keys the review answers to now.
fn keys_row(view: &ReviewView, now: Instant, width: usize, keys: Keys) -> String {
    let ready = view.reviewable() && view.can_approve(now);
    let (head, esc) = if !view.reviewable() {
        (KEYS_DISCARD, "Esc discard")
    } else if ready {
        (KEYS_READY, "Esc reject")
    } else if width >= KEYS_LOCKED.chars().count() {
        (KEYS_LOCKED, "Esc reject")
    } else {
        (KEYS_LOCKED_NARROW, "Esc reject")
    };
    let auto = if ready && keys.auto_apply {
        " · a approve+auto-apply"
    } else {
        ""
    };
    let enter = if ready && keys.enter {
        " · Enter approve"
    } else {
        ""
    };
    format!("{head}{auto} · {KEYS_SCROLL} · {esc} · Ctrl+C cancel{enter}")
}

/// `0.4s`, rounded up to a tenth.
fn seconds(left: Duration) -> String {
    let tenths = left.as_millis().div_ceil(100);
    format!("{}.{}s", tenths / 10, tenths % 10)
}

/// The fewest cells a cut folder is worth showing in.
const FOLDER_MIN: usize = 8;
/// What `headed` adds around the folder: the ` · ` after it.
const FOLDER_SEP: usize = 3;

/// `path` cut from the front to `room` cells: the end is where the project is.
fn tail(path: &str, room: usize) -> String {
    if cells(path) <= room {
        return path.to_owned();
    }
    let (mut kept, mut used) = (Vec::new(), 1);
    for c in path.chars().rev() {
        let width = cells(c.encode_utf8(&mut [0; 4]));
        if used + width > room {
            break;
        }
        kept.push(c);
        used += width;
    }
    kept.reverse();
    format!("…{}", kept.into_iter().collect::<String>())
}

/// `text` headed by the folder the batch lands in, so the destination is read
/// before `y`. The folder gets only the room the counter and the gate leave
/// and keeps its end; with less than [`FOLDER_MIN`] cells left it is left out,
/// so the gate is never pushed off the row.
fn headed(folder: Option<&str>, text: String, width: usize) -> String {
    let room = width.saturating_sub(cells(&text) + FOLDER_SEP);
    match folder {
        Some(folder) if room >= FOLDER_MIN => format!("{} · {text}", tail(folder, room)),
        _ => text,
    }
}

/// The counter row, and whether it is a warning.
fn header(view: &ReviewView, now: Instant, width: usize) -> (String, bool) {
    // A worker's batch names the worker first; a chat's batch is unchanged.
    // The line of its review's receipt (S7b: a note, never a gate) goes last,
    // so a narrow pane cuts it before the gate or the refusal.
    let review = view.review();
    let by = (review.label()).map_or_else(String::new, |label| format!("{label} · "));
    let note = (review.receipt()).map_or_else(String::new, |line| format!(" · {line}"));
    if !view.reviewable() {
        let text = if view.refused_hint(now) {
            "y can't approve this batch · press n"
        } else if view.review().doc().files() == 0 {
            "empty batch: nothing to approve · press n"
        } else {
            WARN_TRUNCATED
        };
        return (format!("{by}{text}{note}"), true);
    }
    let (total, remaining) = (view.total(), view.remaining());
    let left = view.arm_left(now);
    if let Some(left) = view.locked_hint(now) {
        // The action first: a narrow pane cuts the row from the right.
        let full = format!("scroll ↓ · {left} lines unseen · y needs all");
        let text = if full.chars().count() <= width {
            full
        } else {
            format!("scroll ↓ · {left} unseen")
        };
        return (text, false);
    }
    let gate = if remaining > 0 {
        format!("{remaining} remaining · ↓ to unlock y")
    } else if left > Duration::ZERO {
        format!("y in {}", seconds(left))
    } else {
        "y ready".to_owned()
    };
    let counts = view.review().counts();
    let body = format!("{counts} · seen {}/{total} · {gate}", total - remaining);
    let by = fitted_label(review.label(), by, cells(&body) + cells(&note), width);
    (format!("{by}{body}{note}"), false)
}

/// The label of a worker's batch that lets the whole row fit in `width`: in
/// full when it fits, else without the engine and model (its first two words,
/// such as `1/3 code`), else left out. The marks of the receipt (`not judged`,
/// `not reviewed`, the outcome) matter more than which engine ran the worker.
/// When even that does not fit, the full label stays and the row is cut from
/// the right, as before.
fn fitted_label(label: Option<&str>, full: String, rest: usize, width: usize) -> String {
    let Some(label) = label else { return full };
    let short = label
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    for by in [full.clone(), format!("{short} · "), String::new()] {
        if cells(&by) + rest <= width {
            return by;
        }
    }
    full
}

pub(in crate::ui::components) fn style_of(kind: LineKind, theme: &LazaroboxTheme) -> Style {
    let base = Style::default().bg(theme.bg_base);
    match kind {
        LineKind::Summary => base.fg(theme.primary_cyan).add_modifier(Modifier::BOLD),
        LineKind::File => base.add_modifier(Modifier::BOLD),
        LineKind::Warning => base.fg(theme.warning_orange).add_modifier(Modifier::BOLD),
        LineKind::Hunk => base.fg(theme.info_blue),
        LineKind::Added => base.fg(theme.success_green),
        LineKind::Removed => base.fg(theme.error_red),
        LineKind::Context => base,
        LineKind::Note => base.fg(theme.text_muted),
    }
}

/// Draws the view in `area`. A pane of one row shows the keys only, of two
/// rows the counter (headed by `folder`, when known) and the keys: the way out
/// is the last to go.
pub fn render(
    view: &ReviewView,
    keys: Keys,
    now: Instant,
    folder: Option<&str>,
    theme: &LazaroboxTheme,
    area: Rect,
    buf: &mut Buffer,
) {
    let base = Style::default().bg(theme.bg_base);
    fill(buf, area, base);
    view.note_drawn(now, (usize::from(area.width), usize::from(area.height)));
    let width = usize::from(area.width);
    let put = |buf: &mut Buffer, row: u16, text: &str, style: Style| {
        buf.set_stringn(area.x, area.y + row, text, width, style);
    };
    if area.height >= 2 {
        let (text, warn) = header(view, now, width);
        let text = headed(folder, text, width);
        let colour = if warn {
            theme.warning_orange
        } else {
            theme.primary_cyan
        };
        put(buf, 0, &text, base.fg(colour).add_modifier(Modifier::BOLD));
    }
    for (n, row) in view.visible(usize::from(area.height)).iter().enumerate() {
        if row.fits(width) {
            let y = u16::try_from(n + 1).unwrap_or(u16::MAX);
            put(
                buf,
                y,
                row.text_for_review_renderer_only(),
                style_of(row.kind, theme),
            );
        }
    }
    let keys = keys_row(view, now, width, keys);
    put(buf, area.height - 1, &keys, base.fg(theme.text_muted));
}

#[cfg(test)]
mod label_tests {
    use std::sync::Arc;

    use super::*;
    use crate::core::ai::chat::{review::BatchReview, review_view::testing::review_of};

    fn header_of(review: Arc<BatchReview>) -> String {
        let view = ReviewView::new(review, (80, 20));
        // Long after the arm delay, so the gate reads the same each time.
        header(&view, Instant::now() + Duration::from_secs(3600), 80).0
    }

    // Spec (agent-orchestrator, Writes wait for the batch review [S7]): a
    // worker's batch is labelled with the worker in the review header, and
    // a chat's own batch keeps its header as it was.
    #[test]
    fn a_worker_batch_names_the_worker_and_a_chat_batch_is_unchanged() {
        let plain = review_of(&[("a.txt", "one\n", false)]);
        let chat = header_of(plain.clone());
        assert!(chat.starts_with(&plain.counts()), "{chat}");
        let doc = plain.doc().clone();
        let worker = Arc::new(BatchReview::labelled(
            doc,
            "code codex>default".into(),
            crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        ));
        let shown = header_of(worker);
        assert_eq!(shown, format!("code codex>default · {chat}"));
    }

    // Spec (agent-orchestrator, A receipt never approves [S7b]): the receipt's
    // line sits in a worker's header and nothing more; the gate, the keys and
    // the answer at any moment are those of a batch with no receipt.
    #[test]
    fn a_receipt_line_heads_a_worker_batch_and_never_changes_what_y_does() {
        let plain = review_of(&[("a.txt", "one\n", false)]);
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
        let line = "review: high \u{b7} consent granted \u{b7} clean";
        let doc = plain.doc().clone();
        let bare = Arc::new(BatchReview::labelled(doc.clone(), "code x".into(), key));
        let with = Arc::new(
            BatchReview::labelled(doc, "code x".into(), key).with_receipt(Some(line.into())),
        );
        let counts = header_of(plain.clone());
        assert_eq!(
            header_of(with.clone()),
            format!("code x \u{b7} {counts} \u{b7} {line}")
        );
        // A chat's batch ignores a receipt: its header is as it was.
        let chat = Arc::new(BatchReview::new(plain.doc().clone()).with_receipt(Some(line.into())));
        assert_eq!(header_of(chat), counts);
        // The gate is the same: `y` is locked until the lines are seen and
        // the delay is over, whatever the receipt says.
        let (mut a, mut b) = (
            ReviewView::new(bare, (80, 20)),
            ReviewView::new(with, (80, 20)),
        );
        let now = Instant::now();
        assert!(!b.can_approve(now) && !b.answerable(now));
        assert_eq!(a.y_pressed(now), b.y_pressed(now));
        assert_eq!(a.can_approve(now), b.can_approve(now));
        assert_eq!(a.remaining(), b.remaining());
        assert_eq!(a.arm_left(now), b.arm_left(now));
    }

    /// The first row of `view` drawn in a pane `width` wide.
    fn first_row(view: &ReviewView, width: u16) -> String {
        let area = Rect::new(0, 0, width, 6);
        let mut buf = Buffer::empty(area);
        let later = Instant::now() + Duration::from_secs(3600);
        render(
            view,
            Keys::default(),
            later,
            None,
            &LazaroboxTheme::default(),
            area,
            &mut buf,
        );
        (0..width)
            .map(|x| buf[(x, 0)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    /// The first row of `view` drawn `width` wide for a chat in `folder`.
    fn first_row_in(view: &ReviewView, width: u16, folder: &str) -> String {
        let area = Rect::new(0, 0, width, 6);
        let mut buf = Buffer::empty(area);
        let later = Instant::now() + Duration::from_secs(3600);
        let theme = LazaroboxTheme::default();
        render(
            view,
            Keys::default(),
            later,
            Some(folder),
            &theme,
            area,
            &mut buf,
        );
        (0..width)
            .map(|x| buf[(x, 0)].symbol().to_owned())
            .collect::<String>()
            .trim_end()
            .to_owned()
    }

    fn batch_view() -> ReviewView {
        ReviewView::new(review_of(&[("a.txt", "one\n", false)]), (80, 20))
    }

    // The destination is read before `y`: the folder heads the counter row,
    // and the row says everything it said before.
    #[test]
    fn the_folder_heads_the_counter_row() {
        let view = batch_view();
        let plain = first_row(&view, 80);
        let shown = first_row_in(&view, 80, "~/code/app");
        assert_eq!(shown, format!("~/code/app · {plain}"));
    }

    // The folder only gets the room the counter and the gate leave: at any
    // width the row ends with the same gate text it had without the folder,
    // or the folder is left out. It is never the gate that gives way.
    #[test]
    fn the_folder_never_displaces_the_gate() {
        let long = "/home/ana/work/clients/acme/services/billing/app";
        let plain_batch = review_of(&[("a.txt", "one\n", false)]);
        let worker = Arc::new(
            BatchReview::labelled(
                plain_batch.doc().clone(),
                "code codex>default".into(),
                crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
            )
            .with_receipt(Some("review: high \u{b7} clean".into())),
        );
        for review in [plain_batch, worker] {
            let view = ReviewView::new(review, (80, 20));
            for width in [120_u16, 90, 80, 60, 50, 30, 24] {
                let plain = first_row(&view, width);
                for folder in ["~/app", long] {
                    let shown = first_row_in(&view, width, folder);
                    assert!(shown.chars().count() <= usize::from(width), "{shown}");
                    assert!(
                        shown == plain || shown.ends_with(&plain),
                        "{width}: {shown:?} vs {plain:?}"
                    );
                }
            }
        }
    }

    // A wide pane shows the folder, and a long one keeps its end.
    #[test]
    fn a_wide_pane_shows_the_folder_and_a_long_one_keeps_its_end() {
        let view = batch_view();
        let long = "/home/ana/work/clients/acme/services/billing/app";
        let plain = first_row(&view, 120);
        assert_eq!(
            first_row_in(&view, 120, "~/code/app"),
            format!("~/code/app \u{b7} {plain}")
        );
        let wide = u16::try_from(plain.chars().count()).unwrap() + 3 + 20;
        let cut = first_row_in(&view, wide, long);
        let head = cut.split(" \u{b7} ").next().unwrap();
        assert!(
            head.starts_with('\u{2026}') && head.ends_with("billing/app"),
            "{cut}"
        );
        assert!(head.chars().count() <= 20, "{cut}");
    }

    // Too little room for a useful folder: the counter alone.
    #[test]
    fn a_row_with_no_room_left_shows_the_counter_alone() {
        let view = batch_view();
        let plain = first_row(&view, 120);
        let tight = u16::try_from(plain.chars().count()).unwrap() + 5;
        assert_eq!(
            first_row_in(&view, tight, "~/code/app"),
            first_row(&view, tight)
        );
    }

    // The refusal row (`y can't approve`, empty batch) names the folder too.
    #[test]
    fn the_folder_also_heads_the_refusal_row() {
        let view = ReviewView::new(review_of(&[]), (80, 20));
        let shown = first_row_in(&view, 80, "~/app");
        assert!(shown.starts_with("~/app · empty batch"), "{shown}");
    }

    // The receipt goes after the gate and the refusal text: a narrow pane cuts
    // it first, and never the words the user needs to answer.
    #[test]
    fn a_narrow_pane_cuts_the_receipt_before_the_gate_or_the_refusal() {
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
        let line = "review: high \u{b7} consent granted \u{b7} blockers open: 2 \u{b7} not reviewed: 3 paths";
        let worker = |plain: &Arc<BatchReview>, receipt: Option<&str>| {
            let doc = plain.doc().clone();
            let review = BatchReview::labelled(doc, "code x".into(), key)
                .with_receipt(receipt.map(str::to_owned));
            ReviewView::new(Arc::new(review), (80, 20))
        };
        let full = review_of(&[("a.txt", "one\n", false)]);
        for width in [80_u16, 50] {
            let bare = first_row(&worker(&full, None), width);
            let with = first_row(&worker(&full, Some(line)), width);
            assert!(bare.contains("remaining"), "{width}: {bare}");
            assert!(with.starts_with(&bare), "{width}: {with}");
            if width == 50 {
                assert_eq!(with, bare, "the receipt takes no room from the gate");
            }
        }
        let empty = review_of(&[]);
        for width in [80_u16, 50] {
            let bare = first_row(&worker(&empty, None), width);
            let with = first_row(&worker(&empty, Some(line)), width);
            assert!(bare.contains("empty batch"), "{width}: {bare}");
            assert!(with.starts_with(&bare), "{width}: {with}");
        }
    }

    // Spec (acceptance-judges, Declined leaves changes not judged): the batch
    // review shows `not judged`. A normal-width pane must not cut it off
    // behind the engine and model of the worker.
    #[test]
    fn a_normal_pane_keeps_the_receipt_marks_and_gives_up_the_engine_label() {
        let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
        let line = "review: passive \u{b7} consent declined \u{b7} not reviewed \u{b7} not judged";
        let plain = review_of(&[("a.txt", "one\n", false)]);
        let review = BatchReview::labelled(
            plain.doc().clone(),
            "1/3 code gemini>gemini-3.5-flash-lite".into(),
            key,
        )
        .with_receipt(Some(line.into()));
        let mut view = ReviewView::new(Arc::new(review), (120, 6));
        // Everything drawn and credited as seen, the delay long over.
        let theme = LazaroboxTheme::default();
        let t0 = Instant::now();
        let draw = |view: &ReviewView, width: u16, now: Instant| {
            let area = Rect::new(0, 0, width, 6);
            let mut buf = Buffer::empty(area);
            render(view, Keys::default(), now, None, &theme, area, &mut buf);
            (0..width)
                .map(|x| buf[(x, 0)].symbol().to_owned())
                .collect::<String>()
                .trim_end()
                .to_owned()
        };
        draw(&view, 120, t0);
        view.credit_drawn();
        let later = t0 + Duration::from_secs(3600);
        for width in [120_u16, 110, 100] {
            let row = draw(&view, width, later);
            assert!(row.ends_with("not judged"), "{width}: {row}");
            assert!(row.contains("y ready"), "{width}: {row}");
        }
        // With room, the label is whole.
        assert!(draw(&view, 200, later).starts_with("1/3 code gemini>gemini-3.5-flash-lite"));
    }
}

#[cfg(test)]
mod width_golden {
    //! Golden output of the front-cutting `tail` in this file.
    use super::*;

    const CASES: &[(&str, usize, &str)] = &[
        ("hello world", 0, "…"),
        ("hello world", 1, "…"),
        ("hello world", 2, "…d"),
        ("hello world", 3, "…ld"),
        ("hello world", 5, "…orld"),
        ("hello world", 7, "… world"),
        ("hello world", 20, "hello world"),
        ("日本語テキスト", 0, "…"),
        ("日本語テキスト", 1, "…"),
        ("日本語テキスト", 2, "…"),
        ("日本語テキスト", 3, "…ト"),
        ("日本語テキスト", 5, "…スト"),
        ("日本語テキスト", 7, "…キスト"),
        ("日本語テキスト", 20, "日本語テキスト"),
        ("a日本b", 0, "…"),
        ("a日本b", 1, "…"),
        ("a日本b", 2, "…b"),
        ("a日本b", 3, "…b"),
        ("a日本b", 5, "…本b"),
        ("a日本b", 7, "a日本b"),
        ("a日本b", 20, "a日本b"),
        ("abcde", 0, "…"),
        ("abcde", 1, "…"),
        ("abcde", 2, "…e"),
        ("abcde", 3, "…de"),
        ("abcde", 5, "abcde"),
        ("abcde", 7, "abcde"),
        ("abcde", 20, "abcde"),
        ("👨\u{200d}👩\u{200d}👧 x", 0, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 1, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 2, "…x"),
        ("👨\u{200d}👩\u{200d}👧 x", 3, "… x"),
        ("👨\u{200d}👩\u{200d}👧 x", 5, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 7, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 20, "👨\u{200d}👩\u{200d}👧 x"),
        ("❤\u{fe0f} ab", 0, "…"),
        ("❤\u{fe0f} ab", 1, "…"),
        ("❤\u{fe0f} ab", 2, "…b"),
        ("❤\u{fe0f} ab", 3, "…ab"),
        ("❤\u{fe0f} ab", 5, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 7, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 20, "❤\u{fe0f} ab"),
        ("e\u{301}cole", 0, "…"),
        ("e\u{301}cole", 1, "…"),
        ("e\u{301}cole", 2, "…e"),
        ("e\u{301}cole", 3, "…le"),
        ("e\u{301}cole", 5, "e\u{301}cole"),
        ("e\u{301}cole", 7, "e\u{301}cole"),
        ("e\u{301}cole", 20, "e\u{301}cole"),
        ("a\u{1}b\tc", 0, "…"),
        ("a\u{1}b\tc", 1, "…"),
        ("a\u{1}b\tc", 2, "…c"),
        ("a\u{1}b\tc", 3, "…\tc"),
        ("a\u{1}b\tc", 5, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 7, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 20, "a\u{1}b\tc"),
    ];

    #[test]
    fn output_is_pinned() {
        for (text, room, want) in CASES {
            assert_eq!(tail(text, *room), *want, "{text:?} in {room}");
        }
    }
}
