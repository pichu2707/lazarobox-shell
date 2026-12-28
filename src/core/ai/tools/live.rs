//! What a running command printed last, ready to be shown while it runs.
//! Pure: the runner feeds bytes in and takes lines out.
//!
//! Only whole lines are given: an unfinished one may hold half a secret, so
//! it waits. Each line passes the same cleaning and redaction as the result
//! of the run, and a private key or `<private>` region that spans lines is
//! remembered between them. Memory is bounded whatever the command prints.

use std::collections::VecDeque;

use crate::core::ai::memory::redact::{MASK, redact};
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
    /// The region still open after the last line read.
    region: Option<Region>,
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
            self.escaped |= text.contains(|c: char| c == '\u{1b}');
            let mut clean = self.sanitizer.push(&text);
            clean.retain(|c| !is_filler(c));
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
        if std::mem::take(&mut self.long) {
            self.track(&line);
            if self.region.is_none() {
                self.keep(LONG_LINE.to_owned());
            }
        } else {
            self.add(&line);
        }
        if let Some(others) = others {
            // Lines that will be pushed out at once need no judging, unless
            // one of them could open a region.
            let quiet = self.region.is_none()
                && !others.contains(PEM_BEGIN)
                && !(others.contains('<') && find_ci(others, PRIVATE).is_some());
            if quiet {
                let shown = others.rsplit('\n').filter(|l| !l.trim().is_empty());
                let mut last: Vec<&str> = shown.take(LINES).collect();
                last.reverse();
                last.into_iter().for_each(|line| self.add(line));
            } else {
                others.split('\n').for_each(|line| self.add(line));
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
        self.track(&line);
        let mut from = line.len() - CARRY;
        while !line.is_char_boundary(from) {
            from += 1;
        }
        self.partial = line[from..].to_owned();
        self.long = true;
    }

    /// One whole line.
    fn add(&mut self, line: &str) {
        if let Some(region) = self.region {
            let Some(end) = close(region, line) else {
                return;
            };
            // What follows the end of the region is a line of its own.
            self.region = None;
            return self.add(&line[end..]);
        }
        let shown = match self.track(line) {
            // Nothing after the opening of a region that stays open.
            Some(at) => format!("{}{MASK}", redact(&line[..at]).text),
            None => redact(line).text,
        };
        self.keep(shown);
    }

    /// Follows the regions of `line`; where the one it leaves open starts.
    fn track(&mut self, line: &str) -> Option<usize> {
        let mut at = 0;
        loop {
            if let Some(region) = self.region {
                at += close(region, &line[at..])?;
                self.region = None;
            }
            let key = line[at..].find(PEM_BEGIN).map(|i| (at + i, Region::Key));
            let private = find_ci(&line[at..], PRIVATE).map(|i| (at + i, Region::Private));
            let (start, region) = [key, private].into_iter().flatten().min_by_key(|o| o.0)?;
            let inside = start
                + match region {
                    Region::Key => PEM_BEGIN.len(),
                    Region::Private => PRIVATE.len(),
                };
            match close(region, &line[inside..]) {
                Some(end) => at = inside + end,
                None => {
                    self.region = Some(region);
                    return Some(start);
                }
            }
        }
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
}
