//! Display-width-aware truncation shared by the views that fit text in a row.
//!
//! The callers measure a little differently (whole string or per character,
//! chars or graphemes), and their output is pinned by golden tests, so the
//! measure is a parameter: [`cut`] is the common one and the rest keep each
//! view's old behavior.

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// What a cut text ends with.
const ELLIPSIS: char = '…';

/// `text` in at most `room` columns, ending in `…` when it was cut. `total` is
/// how wide the caller measures the whole text and `units` its pieces with
/// their widths; a piece is kept while it and the `…` still fit.
fn cut_by<'a>(
    text: &str,
    room: usize,
    total: usize,
    units: impl Iterator<Item = (&'a str, usize)>,
) -> String {
    if total <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for (piece, width) in units {
        if used + width + 1 > room {
            break;
        }
        out.push_str(piece);
        used += width;
    }
    if room > 0 {
        out.push(ELLIPSIS);
    }
    out
}

/// `text` cut to `room` columns char by char. `total` is the width of the
/// whole text and `width` that of one char, as the caller measures them.
pub fn cut_chars(text: &str, room: usize, total: usize, width: impl Fn(char) -> usize) -> String {
    let units = text
        .char_indices()
        .map(|(at, c)| (&text[at..at + c.len_utf8()], width(c)));
    cut_by(text, room, total, units)
}

/// `text` cut to `room` columns char by char, the whole text measured as a
/// string and each char alone (a control char counts 0).
pub fn cut(text: &str, room: usize) -> String {
    cut_chars(text, room, text.width(), |c| c.width().unwrap_or(0))
}

/// `text` cut to `room` columns grapheme by grapheme, so a cluster is kept or
/// dropped whole.
pub fn cut_graphemes(text: &str, room: usize) -> String {
    let units = text.graphemes(true).map(|g| (g, g.width()));
    let total = text.graphemes(true).map(UnicodeWidthStr::width).sum();
    cut_by(text, room, total, units)
}

/// The end of `text` in at most `room` columns, with `…` in front when it was
/// cut. Each char is measured as a string.
pub fn last(text: &str, room: usize) -> String {
    if text.width() <= room {
        return text.to_owned();
    }
    let (mut kept, mut used) = (Vec::new(), 1);
    for c in text.chars().rev() {
        let width = c.encode_utf8(&mut [0; 4]).width();
        if used + width > room {
            break;
        }
        kept.push(c);
        used += width;
    }
    kept.reverse();
    format!("{ELLIPSIS}{}", kept.into_iter().collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_keeps_text_that_fits_and_ends_a_cut_in_an_ellipsis() {
        assert_eq!(cut("abcde", 5), "abcde");
        assert_eq!(cut("abcdef", 5), "abcd…");
        assert_eq!(cut("abcdef", 1), "…");
        assert_eq!(cut("abcdef", 0), "");
    }

    #[test]
    fn a_wide_char_that_straddles_the_edge_is_dropped() {
        assert_eq!(cut("a日本b", 3), "a…");
        assert_eq!(cut("日本語", 4), "日…");
        assert_eq!(cut_graphemes("a日本b", 4), "a日…");
    }

    #[test]
    fn graphemes_stay_whole_where_chars_split_them() {
        // "e" + combining acute is one cell: both keep it whole here.
        assert_eq!(cut("e\u{301}cole", 3), "e\u{301}c…");
        assert_eq!(cut_graphemes("e\u{301}cole", 3), "e\u{301}c…");
        // A ZWJ cluster is one grapheme: chars cut inside it, graphemes do not.
        let family = "👨\u{200d}👩\u{200d}👧 x";
        assert_eq!(cut(family, 3), "👨\u{200d}…");
        assert_eq!(cut_graphemes(family, 3), "👨\u{200d}👩\u{200d}👧…");
    }

    #[test]
    fn cut_chars_uses_the_measure_it_is_given() {
        let text = "❤\u{fe0f} ab";
        let by_sum = |c: char| c.width().unwrap_or(0);
        // As a string the heart with U+FE0F is 2 cells; summed per char it is 1.
        assert_eq!(cut_chars(text, 4, text.width(), by_sum), "❤\u{fe0f} a…");
        let summed: usize = text.chars().map(by_sum).sum();
        assert_eq!(cut_chars(text, 4, summed, by_sum), text);
    }

    #[test]
    fn last_keeps_the_end_and_never_overflows() {
        assert_eq!(last("hello world", 11), "hello world");
        assert_eq!(last("hello world", 5), "…orld");
        assert_eq!(last("日本語テキスト", 5), "…スト");
        assert_eq!(last("abc", 0), "…");
    }
}
