//! What a running command printed last, ready to be shown while it runs.
//! Pure: the runner feeds bytes in and takes lines out.
//!
//! Only whole lines are given: an unfinished one may hold half a secret, so
//! it waits. Each line passes the same cleaning as the result of the run and
//! is judged twice, with the same scanner: as the result reads it, and without
//! the invisible fillers, which are never shown. What either reading hides is
//! hidden, so a row shows nothing the result hides. A private key or
//! `<private>` region that spans lines is remembered between them. Memory is
//! bounded whatever the command prints.

use std::collections::VecDeque;

use crate::core::ai::memory::redact::{MASK, spans};
use crate::core::ai::sanitize::{StreamSanitizer, Utf8Stream, is_filler};

/// What stands for a line too long to be judged.
pub const LONG_LINE: &str = "[long line not shown]";

/// Lines kept to be shown.
pub const LINES: usize = 5;

/// Most bytes of an unfinished line: a longer one cannot be judged whole.
const LINE_CAP: usize = 8 * 1024;
/// Bytes of a long line kept so a marker cut in two is still seen.
const CARRY: usize = 16;
/// Most characters of a line that are kept.
const SHOWN: usize = 512;

const PEM_BEGIN: &str = "-----BEGIN ";
const PEM_END: &str = "-----END ";
const DASHES: &str = "-----";
const PRIVATE: &str = "<private>";
const PRIVATE_END: &str = "</private>";

/// A secret that goes on over lines, the two `redact` knows.
#[derive(Clone, Copy)]
enum Region {
    Key,
    Private,
}

/// Each kind is followed on its own: neither can hide the opening of the
/// other.
const KINDS: [Region; 2] = [Region::Key, Region::Private];

/// The regions each reading of the lines has open, in the order of [`KINDS`].
#[derive(Clone, Copy, Default)]
struct Regions {
    /// As the result reads them, fillers kept.
    result: [bool; 2],
    /// As they are shown, fillers dropped.
    shown: [bool; 2],
}

impl Regions {
    fn any(&self) -> bool {
        self.result.contains(&true) || self.shown.contains(&true)
    }
}

/// What one reading hides of a line: all before `from`, which went on inside
/// a region, and the secrets after it.
struct Hidden {
    from: usize,
    secrets: Vec<(usize, usize)>,
}

/// The last lines of a running command.
#[derive(Default)]
pub struct LiveTail {
    utf8: Utf8Stream,
    sanitizer: StreamSanitizer,
    /// The sanitizer may be inside an escape sequence.
    escaped: bool,
    /// The unfinished line.
    partial: String,
    /// The unfinished line passed [`LINE_CAP`] and its start is gone.
    long: bool,
    /// The regions still open after the last line read.
    regions: Regions,
    lines: VecDeque<String>,
}

impl LiveTail {
    /// Adds the next bytes the command printed, in order.
    pub fn push(&mut self, bytes: &[u8]) {
        let text = self.utf8.push(bytes);
        // Plain ASCII is what cleaning would give back: a flood costs little.
        let plain = text
            .bytes()
            .all(|b| matches!(b, b'\n' | b'\t' | 0x20..=0x7e));
        if plain && !self.escaped {
            self.feed(&text);
        } else {
            self.escaped |= text.contains('\u{1b}');
            let clean = self.sanitizer.push(&text);
            self.feed(&clean);
        }
    }

    /// The last whole lines, oldest first.
    pub fn lines(&self) -> Vec<String> {
        self.lines.iter().cloned().collect()
    }

    /// Takes cleaned text: whole lines are judged, the rest waits.
    fn feed(&mut self, text: &str) {
        let Some(last) = text.rfind('\n') else {
            self.partial.push_str(text);
            self.bound();
            return;
        };
        let (whole, rest) = (&text[..last], &text[last + 1..]);
        let (first, others) = match whole.split_once('\n') {
            Some((first, others)) => (first, Some(others)),
            None => (whole, None),
        };
        self.partial.push_str(first);
        let line = std::mem::take(&mut self.partial);
        let cut = std::mem::take(&mut self.long);
        self.add(&line, cut);
        if let Some(others) = others {
            // Lines that will be pushed out at once need no judging, unless
            // one of them could open a region.
            let bare = without_fillers(others);
            let marked =
                bare.contains(PEM_BEGIN) || bare.contains('<') && find_ci(&bare, PRIVATE).is_some();
            let quiet = !(self.regions.any() || marked);
            if quiet {
                let shown = others.rsplit('\n').filter(|l| !l.trim().is_empty());
                let mut last: Vec<&str> = shown.take(LINES).collect();
                last.reverse();
                last.into_iter().for_each(|line| self.add(line, false));
            } else {
                others.split('\n').for_each(|line| self.add(line, false));
            }
        }
        self.partial.push_str(rest);
        self.bound();
    }

    /// Drops the start of an unfinished line that grew too long.
    fn bound(&mut self) {
        if self.partial.len() <= LINE_CAP {
            return;
        }
        let line = std::mem::take(&mut self.partial);
        self.judge(&line);
        // Fillers do not count: a marker is looked for without them too.
        let seen = line.char_indices().rev().filter(|&(_, c)| !is_filler(c));
        let from = { seen }.nth(CARRY - 1).map_or(0, |(at, _)| at);
        let mut from = from.max(line.len().saturating_sub(LINE_CAP / 2));
        while !line.is_char_boundary(from) {
            from += 1;
        }
        self.partial = line[from..].to_owned();
        self.long = true;
    }

    /// One whole line, `cut` when its start was dropped.
    fn add(&mut self, line: &str, cut: bool) {
        let (result, shown) = self.judge(line);
        if cut || line.len() > LINE_CAP {
            if !self.regions.any() {
                self.keep(LONG_LINE.to_owned());
            }
            return;
        }
        let from = result.from.max(shown.from);
        let mut secrets = [result.secrets, shown.secrets].concat();
        secrets.sort_unstable();
        let mut text = String::new();
        let (mut copied, mut masked) = (from, None);
        for (start, end) in secrets {
            if end <= copied {
                continue;
            }
            // Overlapping secrets are one mask.
            if masked.is_none_or(|last| start > last) {
                text.push_str(&without_fillers(&line[copied..start.max(copied)]));
                text.push_str(MASK);
            }
            (copied, masked) = (end, Some(end));
        }
        text.push_str(&without_fillers(&line[copied..]));
        self.keep(text);
    }

    /// Both readings of `line`, in its own offsets.
    fn judge(&mut self, line: &str) -> (Hidden, Hidden) {
        let result = read_all(&mut self.regions.result, line);
        // Where each byte of the line without fillers comes from.
        let mut bare = String::new();
        let mut at = Vec::new();
        for (i, c) in line.char_indices().filter(|&(_, c)| !is_filler(c)) {
            at.extend(i..i + c.len_utf8());
            bare.push(c);
        }
        let shown = read_all(&mut self.regions.shown, &bare);
        // The end of a range: after the character of its last byte.
        let end = |to: usize| match to {
            0 => 0,
            to if to == bare.len() => line.len(),
            to => at[to - 1] + 1,
        };
        let shown = Hidden {
            from: end(shown.from),
            secrets: (shown.secrets.into_iter())
                .map(|(from, to)| (at[from], end(to)))
                .collect(),
        };
        (result, shown)
    }

    fn keep(&mut self, mut line: String) {
        if line.trim().is_empty() {
            return;
        }
        if let Some((end, _)) = line.char_indices().nth(SHOWN) {
            line.truncate(end);
        }
        if self.lines.len() == LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    /// Bytes held in memory.
    #[cfg(test)]
    fn held(&self) -> usize {
        self.partial.len() + self.lines.iter().map(String::len).sum::<usize>()
    }
}

fn without_fillers(text: &str) -> String {
    text.chars().filter(|&c| !is_filler(c)).collect()
}

/// What this reading hides of `line`: what the scanner finds in it and in
/// each kind of region.
fn read_all(open: &mut [bool; 2], line: &str) -> Hidden {
    let mut all = Hidden {
        from: 0,
        secrets: Vec::new(),
    };
    for (kind, open) in KINDS.into_iter().zip(open) {
        let one = read(open, kind, line);
        all.from = all.from.max(one.from);
        all.secrets.extend(one.secrets);
    }
    all
}

/// [`read_all`] for one kind of region.
fn read(open: &mut bool, kind: Region, line: &str) -> Hidden {
    let mut from = 0;
    if *open {
        let Some(end) = close(kind, line) else {
            return Hidden {
                from: line.len(),
                secrets: Vec::new(),
            };
        };
        *open = false;
        // The result may have ended a key at dashes of an earlier line, and
        // read this one from elsewhere: the line that closes one shows nothing.
        from = match kind {
            Region::Key => line.len(),
            Region::Private => end,
        };
    }
    // The scanner reads all that follows: cut at the opening of a region, a
    // secret that runs into it could be too short to be found.
    let mut secrets: Vec<_> = (spans(&line[from..]).into_iter())
        .map(|(a, b)| (from + a, from + b))
        .collect();
    // Nothing shows after the opening of a region that stays open. It is
    // looked for in the whole line: it may share its dashes with a closing.
    if let Some(at) = unclosed(kind, line) {
        *open = true;
        if at.max(from) < line.len() {
            secrets.push((at.max(from), line.len()));
        }
    }
    Hidden { from, secrets }
}

/// Where the first opening of a region that `line` does not close starts.
/// Every opening counts, whatever stands around it.
fn unclosed(kind: Region, line: &str) -> Option<usize> {
    let mut at = 0;
    loop {
        let rest = &line[at..];
        let (start, len) = match kind {
            Region::Key => (rest.find(PEM_BEGIN)?, PEM_BEGIN.len()),
            Region::Private => (find_ci(rest, PRIVATE)?, PRIVATE.len()),
        };
        if close(kind, &rest[start + len..]).is_none() {
            return Some(at + start);
        }
        at += start + len;
    }
}

/// Where the text after the end of `region` starts in `text`.
fn close(region: Region, text: &str) -> Option<usize> {
    match region {
        Region::Key => {
            let name = text.find(PEM_END)? + PEM_END.len();
            Some(name + text[name..].find(DASHES)? + DASHES.len())
        }
        Region::Private => Some(find_ci(text, PRIVATE_END)? + PRIVATE_END.len()),
    }
}

/// The first `pattern` (ASCII) in `text`, in any case.
fn find_ci(text: &str, pattern: &str) -> Option<usize> {
    text.as_bytes()
        .windows(pattern.len())
        .position(|w| w.eq_ignore_ascii_case(pattern.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::memory::redact::redact;
    use crate::core::ai::sanitize::clean;
    use crate::core::ai::tools::run::Capture;

    /// The same numbers on every run.
    fn seeded(mut seed: u64) -> impl FnMut(usize) -> usize {
        move |below| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        }
    }

    fn fed(chunks: &[&[u8]]) -> Vec<String> {
        let mut tail = LiveTail::default();
        for chunk in chunks {
            tail.push(chunk);
        }
        tail.lines()
    }

    /// Every way of cutting `data` in two, and byte by byte, gives lines that
    /// never hold `secret`.
    fn never_shows(data: &[u8], secret: &str) {
        for cut in 0..=data.len() {
            let mut tail = LiveTail::default();
            for chunk in [&data[..cut], &data[cut..]] {
                tail.push(chunk);
                let shown = tail.lines().join("\n");
                assert!(!shown.contains(secret), "cut {cut}: {shown}");
            }
        }
        let mut tail = LiveTail::default();
        for byte in data {
            tail.push(std::slice::from_ref(byte));
            assert!(!tail.lines().join("\n").contains(secret));
        }
    }

    #[test]
    fn an_unfinished_line_waits_for_its_end() {
        assert_eq!(fed(&[b"one\ntw"]), ["one"]);
        assert_eq!(fed(&[b"one\ntw", b"o\n"]), ["one", "two"]);
    }

    #[test]
    fn only_the_last_lines_are_kept_and_blank_ones_are_left_out() {
        assert_eq!(
            fed(&[b"1\n2\n\n3\n4\n", b"5\n6\n   \n7\n"]),
            ["3", "4", "5", "6", "7"]
        );
    }

    #[test]
    fn escapes_and_invisible_characters_are_removed_also_when_split() {
        let data = "\x1b[31mred\x1b[0m a\u{200b}b\u{3164}c\x07\r\n".as_bytes();
        for cut in 0..=data.len() {
            assert_eq!(fed(&[&data[..cut], &data[cut..]]), ["red abc"], "{cut}");
        }
        // An escape sequence may hold newlines: none of it is a line.
        assert_eq!(fed(&[b"a \x1b]0;title\n", b"more\x07b\n"]), ["a b"]);
    }

    #[test]
    fn a_secret_split_over_two_reads_never_shows() {
        never_shows(b"key ghp_AAAAAAAAAAAAZZZZZZZZZZZZ end\n", "AAAA");
        never_shows(b"password=\x1b[1mAAAAZZZZ\x1b[0m\n", "AAAA");
    }

    #[test]
    fn a_private_key_over_many_lines_never_shows() {
        let key = b"before\n-----BEGIN PRIVATE KEY-----\nAAAAAAAA\nAAAAZZZZ\n\
                    -----END PRIVATE KEY-----\nafter\n";
        never_shows(key, "AAAA");
        assert_eq!(fed(&[key]), ["before", "[REDACTED]", "after"]);
        // Its first line is long gone from what is kept: still hidden.
        let mut tail = LiveTail::default();
        tail.push(b"-----BEGIN PRIVATE KEY-----\n");
        for _ in 0..100 {
            tail.push(b"AAAAZZZZ\n");
        }
        assert_eq!(tail.lines(), ["[REDACTED]"]);
    }

    #[test]
    fn a_private_region_over_lines_never_shows() {
        let text = b"a <Private>\nAAAAZZZZ\n</private> b\n";
        never_shows(text, "AAAA");
        assert_eq!(fed(&[text]), ["a [REDACTED]", " b"]);
    }

    #[test]
    fn a_line_without_end_stays_bounded_and_is_not_shown() {
        let mut tail = LiveTail::default();
        for _ in 0..1000 {
            tail.push(&[b'y'; 1000]);
            assert!(tail.held() < 32 * 1024, "{}", tail.held());
        }
        assert!(tail.lines().is_empty());
        tail.push(b"\nnext\n");
        assert_eq!(tail.lines(), [LONG_LINE, "next"]);
    }

    #[test]
    fn a_key_that_starts_inside_a_long_line_stays_hidden() {
        for before in [0, 8 * 1024 - 5, 20_000] {
            let mut data = vec![b'x'; before];
            data.extend(b"-----BEGIN PRIVATE KEY-----");
            data.extend(vec![b'x'; 20_000]);
            data.extend(b"\nAAAAZZZZ\n");
            let mut tail = LiveTail::default();
            for chunk in data.chunks(997) {
                tail.push(chunk);
            }
            assert!(!tail.lines().join("\n").contains("AAAA"), "{before}");
        }
    }

    #[test]
    fn a_flood_keeps_little_in_memory() {
        let mut tail = LiveTail::default();
        let chunk = b"y\n".repeat(8 * 1024);
        for _ in 0..1000 {
            tail.push(&chunk);
        }
        assert_eq!(tail.lines(), ["y"; LINES]);
        assert!(tail.held() < 1024, "{}", tail.held());
    }

    // Invisible fillers are word boundaries for the result: the rows must not
    // lose them before the secret is looked for.
    #[test]
    fn a_secret_behind_an_invisible_filler_never_shows() {
        let bearer = "abc\u{3164}Bearer AAAAZZZZAAAAZZZZ\n";
        assert_eq!(fed(&[bearer.as_bytes()]), ["abcBearer [REDACTED]"]);
        let token = "x\u{2800}ghp_AAAAZZZZAAAAZZZZAAAAZZZZ\n";
        assert_eq!(fed(&[token.as_bytes()]), ["x[REDACTED]"]);
        let inside = "ghp_AAAA\u{3164}ZZZZAAAAZZZZ\n";
        assert_eq!(fed(&[inside.as_bytes()]), ["[REDACTED]"]);
        // A closing marker the result does not see closes nothing here.
        let key = "-----BEGIN PRIVATE KEY-----\n-----END\u{3164} PRIVATE KEY-----\nAAAAZZZZ\n";
        assert_eq!(fed(&[key.as_bytes()]), ["[REDACTED]"]);
    }

    // Whatever the result of the run hides, the live rows hide too.
    #[test]
    fn live_rows_show_nothing_the_result_hides() {
        const PARTS: [&str; 20] = [
            "abc",
            " ",
            "x",
            "é",
            "\"",
            "=",
            "\n",
            "\u{3164}",
            "\u{2800}",
            "\u{fe0f}",
            "Bearer ",
            "ghp_",
            "AAAAZZZZ",
            "password",
            "-----BEGIN PRIVATE KEY-----",
            "-----END PRIVATE KEY-----",
            "-----END",
            "<private>",
            "</private>",
            "://u:",
        ];
        let mut next = seeded(0x2545_f491_4f6c_dd1d);
        let strip = |text: &str| text.chars().filter(|&c| !is_filler(c)).collect::<String>();
        for round in 0..5000 {
            let mut text: String = (0..next(30)).map(|_| PARTS[next(PARTS.len())]).collect();
            text.push('\n');
            let mut capture = Capture::new();
            capture.push(text.as_bytes());
            let result = strip(&capture.text());
            let mut tail = LiveTail::default();
            let mut rest = text.as_bytes();
            while !rest.is_empty() {
                let (chunk, more) = rest.split_at(1 + next(rest.len()));
                tail.push(chunk);
                rest = more;
                for row in tail.lines() {
                    for shown in row.split(MASK) {
                        assert!(
                            result.contains(shown),
                            "round {round}: {shown:?} of {text:?}; result {result:?}"
                        );
                    }
                }
            }
        }
    }

    // An unfinished line over the limit is cut where a character starts.
    #[test]
    fn a_long_unfinished_line_of_wide_bytes_is_cut_between_characters() {
        for unit in [
            "\u{2800}",
            "\u{3164}",
            "é",
            "\u{2800}é",
            "é\u{3164}\u{3164}",
        ] {
            for pad in 0..16 {
                let line = "a".repeat(pad) + &unit.repeat(3000);
                let data = format!("working\n{line}");
                for size in [data.len(), 997, 4096] {
                    let mut tail = LiveTail::default();
                    data.as_bytes()
                        .chunks(size)
                        .for_each(|chunk| tail.push(chunk));
                    assert_eq!(tail.lines(), ["working"], "{unit:?} {pad} {size}");
                    assert!(tail.held() < 32 * 1024);
                }
            }
        }
    }

    // The same, over generated text with lines past the limit and outputs past
    // what the result keeps.
    #[test]
    fn long_and_unfinished_lines_show_nothing_the_result_hides() {
        const PARTS: [&str; 10] = [
            "\n",
            " ",
            "é",
            "\u{2800}",
            "\u{3164}",
            "token=",
            "AAAAZZZZ",
            "Bearer ",
            "-----BEGIN PRIVATE KEY-----",
            "-----END PRIVATE KEY-----",
        ];
        let mut next = seeded(0x2545_f491_4f6c_dd1d);
        let strip = |text: &str| text.chars().filter(|&c| !is_filler(c)).collect::<String>();
        for round in 0..300 {
            let mut text = String::new();
            for _ in 0..next(40) {
                let part = PARTS[next(PARTS.len())];
                let times = if next(8) == 0 { 1 + next(9000) } else { 1 };
                text.push_str(&part.repeat(times));
            }
            let mut capture = Capture::new();
            capture.push(text.as_bytes());
            capture.text();
            let result = strip(&redact(&clean(&text)).text);
            let mut tail = LiveTail::default();
            let mut rest = text.as_bytes();
            while !rest.is_empty() {
                let (chunk, more) = rest.split_at(1 + next(rest.len().min(12_000)));
                tail.push(chunk);
                rest = more;
                for row in tail.lines().iter().filter(|row| *row != LONG_LINE) {
                    for shown in row.split(MASK) {
                        assert!(result.contains(shown), "round {round}: {shown:?}");
                    }
                }
            }
        }
    }

    // The line that closes a key may open another one, in the same dashes too.
    #[test]
    fn a_key_opened_on_the_closing_line_of_another_stays_hidden() {
        for line in [
            "-----END X-----BEGIN Y",
            "-----END X----- -----BEGIN PRIVATE KEY-----",
        ] {
            let text = format!("-----BEGIN X-----\n{line}\nAAAAZZZZ\n");
            assert_eq!(fed(&[text.as_bytes()]), ["[REDACTED]"], "{line}");
        }
    }

    #[test]
    fn a_long_line_reads_the_same_however_it_arrives() {
        let mut data = vec![b'y'; LINE_CAP + 1];
        data.extend(b"\nnext\n");
        for size in [data.len(), 997] {
            let mut tail = LiveTail::default();
            data.chunks(size).for_each(|chunk| tail.push(chunk));
            assert_eq!(tail.lines(), [LONG_LINE, "next"], "{size}");
        }
    }
}
