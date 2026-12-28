//! What a running command printed last, ready to be shown while it runs.
//! Pure: the runner feeds bytes in and takes lines out.
//!
//! A carriage return, or an escape sequence that goes to the first column,
//! redraws a line, as progress bars do: what stands after the last one is
//! shown. The result of the run reads the line with all its
//! redraws glued, so secrets are looked for in the glued line and in what is
//! shown. An unfinished line is given as it stands, without a last word that
//! could still grow into a secret. Each line passes the same cleaning as the result of the run and
//! is judged twice, with the same scanner: as the result reads it, and without
//! the invisible fillers, which are never shown. What either reading hides is
//! hidden, so a row shows nothing the result hides. A private key or
//! `<private>` region that spans lines is remembered between them. Memory is
//! bounded whatever the command prints.

use std::collections::VecDeque;

use crate::core::ai::memory::redact::{MASK, growing_secret, spans};
use crate::core::ai::sanitize::{StreamSanitizer, Utf8Stream, is_filler};

/// What stands for a line too long to be judged.
pub const LONG_LINE: &str = "[long line not shown]";

/// Lines kept to be shown.
pub const LINES: usize = 5;

/// Most bytes of an unfinished line: a longer one cannot be judged whole.
const LINE_CAP: usize = 8 * 1024;
/// Bytes of a long line kept so a marker cut in two is still seen.
const CARRY: usize = 16;
/// Text kept before the last redraw of a line too long to be kept whole.
const CONTEXT: usize = 1024;
/// What may still arrive after a line, to see what the scanner waits for: the
/// value of a name with its separator (`Password:`) or of a scheme (`Bearer`),
/// and the separator itself. Both waits last over any run of blanks. What
/// else can wait is an open secret, which already reaches the end of the
/// line, or a last word, which [`growing_secret`] sees.
const NEXT: [&str; 3] = ["", "Aa1.aaaa9", ":Aa1.aaaa9"];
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

impl Default for LiveTail {
    fn default() -> Self {
        Self {
            utf8: Utf8Stream::default(),
            sanitizer: StreamSanitizer::keeping_returns(),
            escaped: false,
            partial: String::new(),
            long: false,
            regions: Regions::default(),
            lines: VecDeque::new(),
        }
    }
}

impl LiveTail {
    /// Adds the next bytes the command printed, in order.
    pub fn push(&mut self, bytes: &[u8]) {
        let text = self.utf8.push(bytes);
        // Plain ASCII is what cleaning would give back: a flood costs little.
        let plain = text
            .bytes()
            .all(|b| matches!(b, b'\n' | b'\r' | b'\t' | 0x20..=0x7e));
        if plain && !self.escaped {
            self.feed(&text);
        } else {
            self.escaped |= text.contains('\u{1b}');
            let clean = self.sanitizer.push(&text);
            self.feed(&clean);
        }
    }

    /// The last lines, oldest first, the unfinished one too.
    pub fn lines(&self) -> Vec<String> {
        let mut lines: Vec<String> = self.lines.iter().cloned().collect();
        if !self.long && !self.partial.is_empty() {
            // The line goes on: the regions it opens are not noted yet.
            let mut regions = self.regions;
            let row = row(&mut regions, &self.partial, false);
            if let Some(row) = shown(row) {
                lines.push(row);
                lines.drain(..lines.len().saturating_sub(LINES));
            }
        }
        lines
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
            let mut bare = without_fillers(others);
            bare.retain(|c| c != '\r');
            let marked =
                bare.contains(PEM_BEGIN) || bare.contains('<') && find_ci(&bare, PRIVATE).is_some();
            let quiet = !(self.regions.any() || marked);
            if quiet {
                let shown = (others.rsplit('\n'))
                    .filter(|l| !last_draw(l.trim_end_matches('\r')).trim().is_empty());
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
        let mut line = std::mem::take(&mut self.partial);
        if !self.long
            && let Some(short) = shorten(&self.regions, &line)
        {
            self.partial = short;
            return;
        }
        line.retain(|c| c != '\r');
        judge(&mut self.regions, &line);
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
        let short = (line.len() > LINE_CAP && !cut)
            .then(|| shorten(&self.regions, line))
            .flatten();
        let line = short.as_deref().unwrap_or(line);
        if cut || line.len() > LINE_CAP {
            let mut glued = line.to_owned();
            glued.retain(|c| c != '\r');
            judge(&mut self.regions, &glued);
            if !self.regions.any() {
                self.keep(LONG_LINE.to_owned());
            }
            return;
        }
        let row = row(&mut self.regions, line, true);
        self.keep(row);
    }

    fn keep(&mut self, line: String) {
        let Some(line) = shown(line) else {
            return;
        };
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

/// What the last redraw of a line shows, its closing returns already gone.
fn last_draw(line: &str) -> &str {
    line.rsplit('\r').next().unwrap_or(line)
}

/// A row as it is kept: none when it is blank, cut at [`SHOWN`].
fn shown(mut line: String) -> Option<String> {
    if line.trim().is_empty() {
        return None;
    }
    if let Some((end, _)) = line.char_indices().nth(SHOWN) {
        line.truncate(end);
    }
    Some(line)
}

/// What is shown of `line`, the regions before it in `regions`: what stands
/// after its last redraw, judged with all of it. `finished` is false while
/// more of the line may arrive.
fn row(regions: &mut Regions, line: &str, finished: bool) -> String {
    let body = line.trim_end_matches('\r');
    let draw = last_draw(body);
    let mut line = body.to_owned();
    line.retain(|c| c != '\r');
    let drawn = line.len() - draw.len();
    let (result, seen) = judge(regions, &line);
    let from = result.from.max(seen.from).max(drawn);
    let mut secrets = [result.secrets, seen.secrets].concat();
    // What is drawn is also read alone, as the screen has it.
    if drawn > 0 {
        secrets.extend(spans(&line[drawn..]).into_iter().map(at(drawn)));
        let (bare, origin) = bared(&line[drawn..]);
        let back = |(a, b): (usize, usize)| (origin.start(a), origin.end(b));
        secrets.extend(spans(&bare).into_iter().map(back).map(at(drawn)));
    }
    secrets.sort_unstable();
    // Where the row stops: before a word that could still grow into a secret.
    let mut stop = line.len();
    if !finished {
        let (bare, origin) = bared(&line);
        if let Some(word) = growing_secret(&bare) {
            let word = origin.start(word);
            let masked = (secrets.iter()).any(|&(a, b)| a <= word && b == line.len());
            if !masked {
                stop = word;
            }
        }
    }
    let mut text = String::new();
    let (mut copied, mut masked) = (from, None);
    for (start, end) in secrets {
        if end <= copied || start >= stop {
            continue;
        }
        // Overlapping secrets are one mask.
        if masked.is_none_or(|last| start > last) {
            text.push_str(&without_fillers(&line[copied..start.max(copied)]));
            text.push_str(MASK);
        }
        (copied, masked) = (end, Some(end));
    }
    if copied < stop {
        text.push_str(&without_fillers(&line[copied..stop]));
    }
    text
}

/// A range moved `by` bytes on.
fn at(by: usize) -> impl Fn((usize, usize)) -> (usize, usize) {
    move |(a, b)| (a + by, b + by)
}

/// Where each byte of a text without its fillers comes from.
struct Origin {
    at: Vec<usize>,
    len: usize,
}

impl Origin {
    /// The start of a range.
    fn start(&self, from: usize) -> usize {
        self.at.get(from).copied().unwrap_or(self.len)
    }

    /// The end of a range: after the character of its last byte.
    fn end(&self, to: usize) -> usize {
        match to {
            0 => 0,
            to if to == self.at.len() => self.len,
            to => self.at[to - 1] + 1,
        }
    }
}

/// `text` without its fillers, and the way back to its offsets.
fn bared(text: &str) -> (String, Origin) {
    let mut bare = String::new();
    let mut at = Vec::new();
    for (i, c) in text.char_indices().filter(|&(_, c)| !is_filler(c)) {
        at.extend(i..i + c.len_utf8());
        bare.push(c);
    }
    (
        bare,
        Origin {
            at,
            len: text.len(),
        },
    )
}

/// Both readings of `line`, in its own offsets.
fn judge(regions: &mut Regions, line: &str) -> (Hidden, Hidden) {
    let result = read_all(&mut regions.result, line);
    let (bare, origin) = bared(line);
    let shown = read_all(&mut regions.shown, &bare);
    let shown = Hidden {
        from: origin.end(shown.from),
        secrets: (shown.secrets.into_iter())
            .map(|(from, to)| (origin.start(from), origin.end(to)))
            .collect(),
    };
    (result, shown)
}

/// A line of many redraws without most of those before the last one: what it
/// shows and [`CONTEXT`] bytes before. None when that could show something the
/// whole line hides, or is no shorter than [`LINE_CAP`].
fn shorten(regions: &Regions, line: &str) -> Option<String> {
    let body = line.trim_end_matches('\r');
    let returns = if body.len() < line.len() { "\r" } else { "" };
    if body.len() < LINE_CAP {
        return Some(format!("{body}{returns}"));
    }
    let draw = last_draw(body).len();
    let mut glued = body.to_owned();
    glued.retain(|c| c != '\r');
    let drawn = glued.len() - draw;
    let mut cut = drawn.saturating_sub(CONTEXT);
    while !glued.is_char_boundary(cut) {
        cut -= 1;
    }
    if cut == 0 || glued.len() - cut >= LINE_CAP || regions.any() {
        return None;
    }
    // Nothing of what is dropped, nor across the cut, opens a region.
    let mut past = cut + CARRY.min(glued.len() - cut);
    while !glued.is_char_boundary(past) {
        past += 1;
    }
    let dropped = without_fillers(&glued[..past]);
    if dropped.contains(PEM_BEGIN) || find_ci(&dropped, PRIVATE).is_some() {
        return None;
    }
    let (bare, kept) = (without_fillers(&glued), without_fillers(&glued[cut..]));
    let bare_cut = bare.len() - kept.len();
    // A word that could still grow into a secret is seen as one without what
    // is dropped too.
    let growing = growing_secret(&bare);
    if growing.is_some() && growing != growing_secret(&kept).map(|at| at + bare_cut) {
        return None;
    }
    // Every secret that reaches past the cut is found without what is dropped,
    // and so is one that is only complete with what comes next.
    let kept_alone = |text: &str, cut: usize| {
        let alone: Vec<_> = spans(&text[cut..]).into_iter().map(at(cut)).collect();
        (spans(text).into_iter())
            .filter(|&(_, end)| end > cut)
            .all(|span| alone.contains(&span))
    };
    let alike = |next: &str| {
        kept_alone(&format!("{glued}{next}"), cut) && kept_alone(&format!("{bare}{next}"), bare_cut)
    };
    if !NEXT.into_iter().all(alike) {
        return None;
    }
    let (context, draw) = (&glued[cut..drawn], &glued[drawn..]);
    Some(format!("{context}\r{draw}{returns}"))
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

    const PEM: &str = concat!("-----BEGIN ", "PRIVATE KEY-----");
    const PEM_END: &str = concat!("-----END ", "PRIVATE KEY-----");

    /// `text` with its marks replaced: the names, openings and values of fake
    /// secrets are put together here, so that no literal holds a whole one.
    fn made(text: &str) -> String {
        const MARKS: [(&str, &str); 10] = [
            ("§p", concat!("pass", "word")),
            ("§t", concat!("to", "ken")),
            ("§b", "Bearer"),
            ("§g", "ghp_"),
            ("§s", "sk-"),
            ("§i", "AKIA"),
            ("§e", "eyJ"),
            ("§/", "//"),
            ("§B", PEM),
            ("§c", "AAAAZZZZ"),
        ];
        let marks = MARKS.iter();
        let made = marks.fold(text.to_owned(), |text, (mark, is)| text.replace(mark, is));
        assert!(!made.contains('§'), "an unknown mark in {text}");
        made
    }

    fn fed(chunks: &[&[u8]]) -> Vec<String> {
        let mut tail = LiveTail::default();
        for chunk in chunks {
            tail.push(chunk);
        }
        tail.lines()
    }

    /// `shown` is in `result`, but for the public start of a region or a
    /// token that is still arriving at its end.
    fn hidden_by(result: &str, shown: &str) -> bool {
        const OPENINGS: [&str; 7] = [
            "ghp_",
            "sk-",
            "AKIA",
            "eyJ",
            "://",
            "<private>",
            "-----BEGIN ",
        ];
        (shown.char_indices().map(|(at, _)| at))
            .chain([shown.len()])
            .any(|at| {
                let rest = &shown[at..];
                result.contains(&shown[..at]) && OPENINGS.iter().any(|o| o.starts_with(rest))
            })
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
    fn an_unfinished_line_is_shown_as_it_stands() {
        assert_eq!(fed(&[b"one\ntw"]), ["one", "tw"]);
        assert_eq!(fed(&[b"one\ntw", b"o\n"]), ["one", "two"]);
        assert_eq!(fed(&[b"Password: "]), ["Password: "]);
        assert_eq!(fed(&[b"1\n2\n3\n4\n5\n6"]), ["2", "3", "4", "5", "6"]);
    }

    #[test]
    fn a_carriage_return_replaces_the_line() {
        assert_eq!(fed(&[b"10%\r99%\r"]), ["99%"]);
        assert_eq!(fed(&[b"10%\r", b"99%"]), ["99%"]);
        assert_eq!(fed(&[b"\r 10%\r 99%\ndone\n"]), [" 99%", "done"]);
        assert_eq!(fed(&[b"one\r\ntwo\r\r\n"]), ["one", "two"]);
        assert_eq!(fed(&[b"one\r", b"\ntwo\n"]), ["one", "two"]);
        assert_eq!(fed(&[b"100%\r    \r\nnext\n"]), ["next"]);
        // Also when the text has escape sequences.
        assert_eq!(fed(&[b"\x1b[32m10%\r\x1b[K99%\x1b[0m\n"]), ["99%"]);
    }

    #[test]
    fn a_long_bar_shows_its_latest_state() {
        let mut tail = LiveTail::default();
        for percent in 0..3000 {
            tail.push(format!("\rGET https://a.test/b [####] {percent} KiB").as_bytes());
            assert!(tail.held() < 32 * 1024, "{}", tail.held());
        }
        assert_eq!(tail.lines(), ["GET https://a.test/b [####] 2999 KiB"]);
        tail.push(b"\n");
        assert_eq!(tail.lines(), ["GET https://a.test/b [####] 2999 KiB"]);
        // The whole bar in one read, and a bar with no blank in it.
        let bar: String = (0..5000).map(|n| format!("{n}%\r")).collect();
        assert_eq!(fed(&[bar.as_bytes()]), ["4999%"]);
        assert_eq!(fed(&[bar.as_bytes(), b"\n"]), ["4999%"]);
    }

    // Wherever a long bar is cut, a finished word in it is no reason to hide.
    #[test]
    fn a_bar_with_addresses_and_hyphens_never_becomes_a_long_line() {
        const DRAW: &str = "disk-usage https://registry.example.test:443/task-a";
        for pad in (0..80).step_by(7) {
            let mut tail = LiveTail::default();
            for n in 0..400 {
                tail.push(format!("\r{DRAW} {}{n}", "#".repeat(pad)).as_bytes());
                let shown = tail.lines().join("\n");
                assert!(shown.starts_with("disk-usage"), "{pad} {n}: {shown}");
            }
        }
    }

    #[test]
    fn a_secret_is_judged_across_carriage_returns_and_while_unfinished() {
        for data in [
            "§p=\r§c\n",
            "§p=\r\x1b[K§c",
            "ghp_\r§c§c\n",
            "gh\rp_§c§c\n",
            "x\r§g§c§c\n",
            "§b \r§c\n",
            "§t §c§c",
            "basic §c§c",
            "§gAAAAZZZ",
            "§sAAAAZZZ\r",
            "§i§c",
            "§eAAAA.§eZZZZ",
            "see https:§/user:§c",
            "§B\r§c",
        ] {
            never_shows(made(data).as_bytes(), "AAAA");
        }
        assert_eq!(fed(&[made("key §gAAAA").as_bytes()]), ["key "]);
        assert_eq!(fed(&[made("key §g§c").as_bytes()]), ["key [REDACTED]"]);
        assert_eq!(fed(&[b"at https://a.test/b"]), ["at https://a.test/b"]);
    }

    // A long bar never loses what made the scanner hide what follows.
    #[test]
    fn a_secret_name_far_back_in_a_bar_still_hides() {
        for opening in [
            concat!("token", "="),
            concat!("password", "=\""),
            "Bearer ",
            "ghp_",
            "://u:",
            "<private>",
        ] {
            let mut tail = LiveTail::default();
            tail.push(opening.as_bytes());
            for _ in 0..3000 {
                tail.push(b"\rAAAAZZZZ");
                let shown = tail.lines().join("\n");
                assert!(!shown.contains("AAAA"), "{opening}: {shown}");
            }
        }
    }

    // Clears of the line, all blanks, push the name of a secret far back.
    #[test]
    fn a_secret_name_before_many_blank_redraws_still_hides() {
        for name in [
            "Password:",
            "password",
            "\"password\"",
            "password-",
            "api_key = ",
            "Authorization: Bearer",
            "token",
            "Basic ",
            "pass\u{3164}word:",
        ] {
            for (bars, clears, width) in [(0, 110, 80), (60, 40, 120), (60, 40, 200), (0, 1, 9000)]
            {
                for value in ["hunter2x", "AAAA1.ZZZZ", ":hunter2x", "= 'hunter2x"] {
                    let mut text = "\rget [####] 10%".repeat(bars) + "\r" + name;
                    for _ in 0..clears {
                        text += "\r";
                        text += &" ".repeat(width);
                    }
                    text += "\r";
                    text += value;
                    let result = redact(&clean(&text)).text;
                    for size in [text.len(), 997, 80] {
                        let mut tail = LiveTail::default();
                        text.as_bytes().chunks(size).for_each(|c| tail.push(c));
                        for end in ["", "\n"] {
                            tail.push(end.as_bytes());
                            let shown = tail.lines().join("\n");
                            let open = result.contains(value) || !shown.contains(value);
                            assert!(open, "{name:?} {bars} {clears} {width}: {shown}");
                        }
                    }
                }
            }
        }
    }

    // A bar that clears its line with blanks still shows, a prompt after it too.
    #[test]
    fn a_long_bar_that_clears_with_blanks_shows_its_latest_state() {
        let mut tail = LiveTail::default();
        for n in 0..400 {
            tail.push(format!("\r{}\rfetch {n} of 400", " ".repeat(200)).as_bytes());
            assert_eq!(tail.lines(), [format!("fetch {n} of 400")]);
        }
        tail.push(format!("\r{}\rPassword: ", " ".repeat(200)).as_bytes());
        assert_eq!(tail.lines(), ["Password: "]);
    }

    // Runs of blanks of every size between names, values and bars.
    #[test]
    fn runs_of_blanks_show_nothing_the_result_hides() {
        const PARTS: [&str; 22] = [
            "Password:",
            "password",
            "token",
            "Bearer",
            "basic",
            "x-api-key",
            "_",
            "-",
            "=",
            ":",
            "\"",
            "'",
            "\\",
            "hunter2x",
            "AAAA1.ZZZZ",
            "10%",
            "://u:",
            "@h",
            "ghp_",
            "eyJ",
            ".",
            "\u{3164}",
        ];
        let mut next = seeded(0x51_7cc1_b727_220a);
        let strip = |text: &str| text.chars().filter(|&c| !is_filler(c)).collect::<String>();
        for round in 0..1000 {
            let mut text = String::new();
            // Half of them end as the leak does: a name, blanks, a value.
            let ends = ["Password:", "Bearer", "x-api-key", "= ", "hunter2x"];
            for part in 0..1 + next(12) {
                if part == 0 && round % 2 == 0 {
                    text += &"10%\r".repeat(next(3000));
                    text += ends[next(4)];
                    text += &["\r ", " "][next(2)].repeat(500 + next(9000));
                    text += "\r";
                    text += ends[3 + next(2)];
                }
                if next(2) == 0 {
                    text.push('\r');
                }
                text += PARTS[next(PARTS.len())];
                let blank = [" ", "\t", "\r ", "\r"][next(4)];
                text += &blank.repeat([0, 1, next(200), next(3000), next(12_000)][next(5)]);
            }
            let result = strip(&redact(&clean(&text)).text);
            let mut tail = LiveTail::default();
            let size = 300 + next(3000);
            for chunk in text.as_bytes().chunks(size) {
                tail.push(chunk);
                for row in tail.lines().iter().filter(|row| *row != LONG_LINE) {
                    for shown in row.split(MASK) {
                        assert!(hidden_by(&result, shown), "round {round}: {shown:?}");
                    }
                }
            }
        }
    }

    // A region open before a long bar is closed by a marker far back in it.
    #[test]
    fn a_long_bar_inside_an_open_region_closes_it() {
        for (open, close) in [("<private>", "</private>"), (PEM, PEM_END)] {
            let bar = "\rAAAA 10%".repeat(2000);
            let mut tail = LiveTail::default();
            tail.push(format!("{open}\n{bar}").as_bytes());
            assert_eq!(tail.lines(), [MASK]);
            tail.push(b"\n");
            tail.push(format!("{close}{bar}\n").as_bytes());
            assert!(!tail.lines().join("\n").contains("AAAA"));
            tail.push(b"after\n");
            assert_eq!(tail.lines().last().unwrap(), "after", "{open}");
        }
    }

    // npm draws its frames from the first column, with no carriage return.
    #[test]
    fn a_jump_to_the_first_column_redraws_the_line() {
        for jump in [
            "\x1b[1G",
            "\x1b[G",
            "\x1b[0G",
            "\x1b[2K\x1b[1G",
            "\x1b[2K\r",
        ] {
            let frames = format!("⠙{jump}\x1b[0K⠹{jump}\x1b[0K⠸");
            for cut in 0..=frames.len() {
                let (a, b) = frames.as_bytes().split_at(cut);
                assert_eq!(fed(&[a, b]), ["⠸"], "{jump:?} {cut}");
            }
            never_shows(made(&format!("§p={jump}§c\n")).as_bytes(), "AAAA");
        }
        for other in [
            "\x1b[2G",
            "\x1b[10G",
            "\x1b[11G",
            "\x1b[1;1G",
            "\x1b[1m",
            "\x1b[?1G",
        ] {
            let data = format!("a{other}b");
            assert_eq!(fed(&[data.as_bytes()]), ["ab"], "{other:?}");
        }
    }

    // Redraws, prompts and half tokens at random splits: nothing the result
    // hides is shown, but for the public start of an opening still arriving.
    #[test]
    fn redraws_show_nothing_the_result_hides() {
        const PARTS: [&str; 24] = [
            "abc",
            " ",
            "x",
            "é",
            "\"",
            "=",
            "\n",
            "\r",
            "\r\n",
            "\u{3164}",
            "Bearer ",
            "token ",
            "ghp_",
            "sk-",
            "AKIA",
            "eyJ",
            ".",
            "AAAAZZZZ",
            "password",
            "://u:",
            "@h",
            PEM,
            "<private>",
            "</private>",
        ];
        let mut next = seeded(0x9e37_79b9_7f4a_7c15);
        let strip = |text: &str| text.chars().filter(|&c| !is_filler(c)).collect::<String>();
        for round in 0..20_000 {
            let text: String = (0..next(30)).map(|_| PARTS[next(PARTS.len())]).collect();
            let mut capture = Capture::new();
            capture.push(text.as_bytes());
            let result = strip(&capture.text());
            let mut tail = LiveTail::default();
            let mut rest = text.as_bytes();
            while !rest.is_empty() {
                let (chunk, more) = rest.split_at(1 + next(rest.len().min(9)));
                tail.push(chunk);
                rest = more;
                for row in tail.lines() {
                    for shown in row.split(MASK) {
                        assert!(
                            hidden_by(&result, shown),
                            "round {round}: {shown:?} of {text:?}; result {result:?}"
                        );
                    }
                }
            }
        }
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
                            hidden_by(&result, shown),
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
                    // Under the limit it is shown, over it is not.
                    let shown = usize::from(line.len() <= LINE_CAP) + 1;
                    assert_eq!(tail.lines().len(), shown, "{unit:?} {pad} {size}");
                    assert!(tail.held() < 32 * 1024);
                }
            }
        }
    }

    // The same, over generated text with lines past the limit and outputs past
    // what the result keeps.
    #[test]
    fn long_and_unfinished_lines_show_nothing_the_result_hides() {
        const PARTS: [&str; 16] = [
            "\n",
            "\r",
            "10%\r",
            "=",
            "ghp_",
            "password",
            "://u:",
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
        for round in 0..600 {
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
                        assert!(hidden_by(&result, shown), "round {round}: {shown:?}");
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
