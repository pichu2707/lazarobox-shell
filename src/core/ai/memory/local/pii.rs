//! Personal data masked before a note is written: emails, phone numbers,
//! IBANs, cards, Spanish DNI/NIE and US SSN numbers. A hand-written scanner
//! like `redact.rs`: linear, idempotent and total. Checksums keep ordinary
//! numbers (versions, hashes, ports, dates) out of the masks.

/// How many values of each kind were masked.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Counts {
    pub email: usize,
    pub phone: usize,
    pub iban: usize,
    pub card: usize,
    pub id: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.email + self.phone + self.iban + self.card + self.id
    }
}

/// The masked text and what was masked.
#[derive(PartialEq, Eq, Debug)]
pub struct Masked {
    pub text: String,
    pub counts: Counts,
}

/// The kind of a personal value.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PiiKind {
    Email,
    Phone,
    Iban,
    Card,
    Id,
}

impl PiiKind {
    /// Every kind, in the order of `kind as usize`.
    pub const ALL: [PiiKind; 5] = [
        PiiKind::Email,
        PiiKind::Phone,
        PiiKind::Iban,
        PiiKind::Card,
        PiiKind::Id,
    ];

    /// The name inside the label: `EMAIL` for `[EMAIL]`.
    pub fn tag(self) -> &'static str {
        let label = self.label();
        &label[1..label.len() - 1]
    }

    /// The one-way label of the kind, `[EMAIL]`.
    pub fn label(self) -> &'static str {
        match self {
            PiiKind::Email => "[EMAIL]",
            PiiKind::Phone => "[PHONE]",
            PiiKind::Iban => "[IBAN]",
            PiiKind::Card => "[CARD]",
            PiiKind::Id => "[ID]",
        }
    }
}

/// A span to mask: `(start, end, kind)`. Both ends sit next to ASCII bytes,
/// so they are character boundaries.
type Span = (usize, usize, PiiKind);

/// The most digits a run holds before it is too long for any number kind,
/// which bounds the work per start and keeps the scan linear.
const MAX_DIGITS: usize = 24;

/// Replaces every personal value in `text` with the label of its kind:
/// `[EMAIL]`, `[PHONE]`, `[IBAN]`, `[CARD]` or `[ID]` (DNI, NIE and SSN).
pub fn mask(text: &str) -> Masked {
    let mut counts = Counts::default();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (range, kind) in spans(text) {
        out.push_str(&text[copied..range.start]);
        out.push_str(kind.label());
        copied = range.end;
        *match kind {
            PiiKind::Email => &mut counts.email,
            PiiKind::Phone => &mut counts.phone,
            PiiKind::Iban => &mut counts.iban,
            PiiKind::Card => &mut counts.card,
            PiiKind::Id => &mut counts.id,
        } += 1;
    }
    out.push_str(&text[copied..]);
    Masked { text: out, counts }
}

/// Every personal value in `text`, in order and without overlap: its byte
/// range and kind.
pub fn spans(text: &str) -> Vec<(std::ops::Range<usize>, PiiKind)> {
    let b = text.as_bytes();
    let emails = emails(b);
    let mut spans = emails.clone();
    let (mut e, mut i, mut edge) = (0, 0, 0);
    while i < b.len() {
        while e < emails.len() && emails[e].1 <= i {
            e += 1;
        }
        if e < emails.len() && emails[e].0 <= i {
            (i, edge) = (emails[e].1, emails[e].1);
            continue;
        }
        let hit = if bad_before(b, i, edge) {
            None
        } else if b[i] == b'+' {
            numbers(b, i, i + 1, true)
        } else if b[i].is_ascii_digit() || b[i] == b'(' {
            dni(b, i).or_else(|| numbers(b, i, i, false))
        } else if b[i].is_ascii_alphabetic() {
            iban(b, i).or_else(|| nie(b, i))
        } else {
            None
        };
        match hit {
            Some(span) if emails.get(e).is_none_or(|m| m.0 >= span.1) => {
                spans.push(span);
                (i, edge) = (span.1, span.1);
            }
            _ => i += 1,
        }
    }
    spans.sort_by_key(|s| s.0);
    spans.into_iter().map(|(a, z, k)| (a..z, k)).collect()
}

fn word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A value does not start inside an identifier, a path, a version or an
/// address, unless it starts right at `edge`, the end of a masked span. A colon after a letter or a dot (`IBAN:`, `tel.:`) is a label, but
/// one after a digit is a time or a port.
fn bad_before(b: &[u8], i: usize, edge: usize) -> bool {
    i > edge
        && (word(b[i - 1])
            || match b[i - 1] {
                b':' => i < 2 || !(b[i - 2].is_ascii_alphabetic() || b[i - 2] == b'.'),
                c => matches!(c, b'/' | b'\\' | b'.' | b'#' | b'~' | b'@'),
            })
}

/// ... and does not end inside one either.
fn bad_after(b: &[u8], end: usize) -> bool {
    b.get(end).is_some_and(|&c| {
        word(c)
            || matches!(c, b':' | b'/')
            || (c == b'.' && b.get(end + 1).is_some_and(u8::is_ascii_digit))
    })
}

/// Addresses with a plain `local@domain.tld` shape.
fn emails(b: &[u8]) -> Vec<Span> {
    let local = |c: u8| {
        c >= 0x80 || c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-')
    };
    let mut out: Vec<Span> = Vec::new();
    for at in (0..b.len()).filter(|&i| b[i] == b'@') {
        let floor = out.last().map_or(0, |s| s.1);
        let start = (floor..at)
            .rev()
            .take_while(|&i| local(b[i]))
            .last()
            .unwrap_or(at);
        let mut end = at + 1;
        while end < b.len() && (b[end].is_ascii_alphanumeric() || matches!(b[end], b'.' | b'-')) {
            end += 1;
        }
        let end = tld_end(b, at + 1, end);
        let valid = start < at && end.is_some();
        let end = end.unwrap_or(at);
        if valid {
            out.push((start, end, PiiKind::Email));
        }
    }
    out
}

/// The end of the domain in `b[from..to]`: after the last top-level domain
/// (two or more letters after a dot that follows a label), so that
/// `example.com-2024` ends at `example.com`.
fn tld_end(b: &[u8], from: usize, to: usize) -> Option<usize> {
    let mut found = None;
    for dot in (from + 1..to).filter(|&i| b[i] == b'.') {
        let len = b[dot + 1..to]
            .iter()
            .take_while(|c| c.is_ascii_alphabetic())
            .count();
        let label = b[dot - 1].is_ascii_alphanumeric() && b[from].is_ascii_alphanumeric();
        if len >= 2 && label {
            found = Some(dot + 1 + len);
        }
    }
    found
}

/// The digit groups of a number written from `start`: the end of each group
/// with the digits so far. Groups are split by one space, dash or dot, may be
/// in parentheses, and may follow a `)` directly: `(555) 123-4567`.
fn run(b: &[u8], start: usize) -> ([(usize, usize); MAX_DIGITS], usize) {
    let mut groups = [(0, 0); MAX_DIGITS];
    let (mut n, mut i, mut digits) = (0, start, 0);
    let digit_at = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let mut open = b.get(i) == Some(&b'(') && digit_at(i + 1);
    i += usize::from(open);
    while digit_at(i) && n < MAX_DIGITS {
        while digit_at(i) && digits < MAX_DIGITS {
            digits += 1;
            i += 1;
        }
        if open && b.get(i) == Some(&b')') {
            (open, i) = (false, i + 1);
        }
        groups[n] = (i, digits);
        n += 1;
        match b.get(i) {
            Some(b' ' | b'-' | b'.') if digit_at(i + 1) => i += 1,
            Some(b' ' | b'-' | b'.') if b.get(i + 1) == Some(&b'(') && digit_at(i + 2) => {
                (open, i) = (true, i + 2)
            }
            _ => {}
        }
        if digits >= MAX_DIGITS || (!digit_at(i) && groups[n - 1].0 == i) {
            break;
        }
    }
    (groups, n)
}

/// The longest prefix of the digit groups at `from` that is a card, an SSN
/// or a phone number, so a valid number inside a longer run is still found.
/// `at` is where the span starts (the `+` when there is one).
fn numbers(b: &[u8], at: usize, from: usize, plus: bool) -> Option<Span> {
    let (groups, n) = run(b, from);
    groups[..n].iter().rev().find_map(|&(end, digits)| {
        let slice = &b[from..end];
        let kind = if digits < 9 || bad_after(b, end) {
            None
        } else if plus {
            (9..=15).contains(&digits).then_some(PiiKind::Phone)
        } else if (13..=19).contains(&digits) && luhn(slice) {
            Some(PiiKind::Card)
        } else if slice.starts_with(b"00")
            && slice.get(2).is_some_and(|&c| c != b'0')
            && (11..=15).contains(&digits)
        {
            Some(PiiKind::Phone)
        } else if slice.len() == 11 && slice[3] == b'-' && slice[6] == b'-' {
            ssn(slice).then_some(PiiKind::Id)
        } else {
            phone(slice, digits)
        };
        kind.map(|k| (at, end, k))
    })
}

/// A valid US SSN written `AAA-GG-SSSS`: no 000, 666 or 900+ area, no 00
/// group, no 0000 serial.
fn ssn(slice: &[u8]) -> bool {
    let n = |r: std::ops::Range<usize>| {
        slice[r].iter().try_fold(0, |a, c| {
            c.is_ascii_digit().then(|| a * 10 + usize::from(c - b'0'))
        })
    };
    match (n(0..3), n(4..6), n(7..11)) {
        (Some(a), Some(g), Some(s)) => !matches!(a, 0 | 666 | 900..) && g != 0 && s != 0,
        _ => false,
    }
}

/// Whether `slice` (9 to 11 digits) is a phone number without a `+`: nine
/// plain digits starting 6 to 9 (Spain), or short groups, in balanced
/// parentheses, not an ISO date, and dotted only as three groups so that an
/// address like `192.168.10.10` is not one.
fn phone(slice: &[u8], digits: usize) -> Option<PiiKind> {
    let count = |c: u8| slice.iter().filter(|&&x| x == c).count();
    let groups: Vec<&[u8]> = slice
        .split(|c| !c.is_ascii_digit())
        .filter(|g| !g.is_empty())
        .collect();
    let date = slice.len() >= 10 && slice[4] == b'-' && slice[7] == b'-';
    let ok = (9..=11).contains(&digits)
        && count(b'(') == count(b')')
        && if slice.len() == digits {
            digits == 9 && (b'6'..=b'9').contains(&slice[0])
        } else {
            groups.iter().all(|g| g.len() <= 4)
                && !date
                && (count(b'.') == 0
                    || (count(b'.') == 2 && groups.len() == 3 && slice.len() == digits + 2))
        };
    ok.then_some(PiiKind::Phone)
}

/// The Luhn checksum over the digits of `slice`.
fn luhn(slice: &[u8]) -> bool {
    let sum: u32 = slice
        .iter()
        .rev()
        .filter(|c| c.is_ascii_digit())
        .enumerate()
        .map(|(i, c)| {
            let d = u32::from(c - b'0');
            if i % 2 == 1 {
                [0, 2, 4, 6, 8, 1, 3, 5, 7, 9][d as usize]
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

/// A Spanish DNI at `i`: 8 digits and the check letter, which may follow a
/// dash.
fn dni(b: &[u8], i: usize) -> Option<Span> {
    let digits = b
        .get(i..i + 8)
        .filter(|d| d.iter().all(u8::is_ascii_digit))?;
    let n = digits.iter().fold(0, |a, c| a * 10 + usize::from(c - b'0'));
    check_letter(b, i + 8, n).map(|end| (i, end, PiiKind::Id))
}

/// A Spanish NIE at `i`: X, Y or Z, 7 digits and the check letter.
fn nie(b: &[u8], i: usize) -> Option<Span> {
    let prefix = ["X", "Y", "Z"]
        .iter()
        .position(|p| p.as_bytes() == &b[i..=i])?;
    let digits = b
        .get(i + 1..i + 8)
        .filter(|d| d.iter().all(u8::is_ascii_digit))?;
    let n = digits
        .iter()
        .fold(prefix, |a, c| a * 10 + usize::from(c - b'0'));
    check_letter(b, i + 8, n).map(|end| (i, end, PiiKind::Id))
}

/// The end of the letter at `at` (after an optional dash) when it is the
/// check letter of `n`.
fn check_letter(b: &[u8], at: usize, n: usize) -> Option<usize> {
    let at = at + usize::from(b.get(at) == Some(&b'-'));
    let letter = b.get(at)?.to_ascii_uppercase();
    let ok = letter == b"TRWAGMYFPDXBNJZSQVHLCKE"[n % 23];
    (ok && !b.get(at + 1).copied().is_some_and(word)).then_some(at + 1)
}

/// An IBAN at `i`: two letters, two digits and up to 30 more letters or
/// digits (any case), plain or, in upper case only, in groups split by single
/// spaces, with a valid
/// mod-97 check.
fn iban(b: &[u8], i: usize) -> Option<Span> {
    if !(b.get(i + 1)?.is_ascii_alphabetic()
        && b.get(i + 2)?.is_ascii_digit()
        && b.get(i + 3)?.is_ascii_digit())
    {
        return None;
    }
    let grouped = b[i].is_ascii_uppercase() && b[i + 1].is_ascii_uppercase();
    let (mut chars, mut ends, mut j) = (Vec::new(), Vec::new(), i);
    while chars.len() < 34 && j < b.len() {
        let c = b[j];
        if c.is_ascii_alphanumeric() {
            chars.push(c.to_ascii_uppercase());
            j += 1;
            ends.push(j);
        } else if grouped && c == b' ' && b.get(j + 1).is_some_and(u8::is_ascii_alphanumeric) {
            j += 1;
        } else {
            break;
        }
    }
    (15..=chars.len()).rev().find_map(|n| {
        let end = ends[n - 1];
        let closed = !b.get(end).copied().is_some_and(word);
        (closed && mod97(&chars[..n]) == 1).then_some((i, end, PiiKind::Iban))
    })
}

/// The ISO 7064 remainder of an IBAN: the first four characters move to the
/// end, letters count as 10 to 35.
fn mod97(chars: &[u8]) -> u32 {
    chars[4..].iter().chain(&chars[..4]).fold(0, |rem, &c| {
        if c.is_ascii_digit() {
            (rem * 10 + u32::from(c - b'0')) % 97
        } else {
            (rem * 100 + u32::from(c - b'A') + 10) % 97
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn masked(text: &str) -> String {
        mask(text).text
    }

    #[test]
    fn spans_give_the_kind_and_range_of_each_value() {
        let text = "a ana@example.com b +34 600 123 456 c ES9121000418450200051332 \
                    d 4111 1111 1111 1111 e 12345678Z";
        let found: Vec<(PiiKind, &str)> = spans(text)
            .into_iter()
            .map(|(range, kind)| (kind, &text[range]))
            .collect();
        assert_eq!(
            found,
            [
                (PiiKind::Email, "ana@example.com"),
                (PiiKind::Phone, "+34 600 123 456"),
                (PiiKind::Iban, "ES9121000418450200051332"),
                (PiiKind::Card, "4111 1111 1111 1111"),
                (PiiKind::Id, "12345678Z"),
            ]
        );
        assert!(spans("nothing personal here, v1.2.3").is_empty());
    }

    #[test]
    fn an_email_is_masked_and_counted() {
        let m = mask("mail ana.lopez+x@example.co.uk now, or josé@example.com");
        assert_eq!(m.text, "mail [EMAIL] now, or [EMAIL]");
        assert_eq!(m.counts.email, 2);
    }

    #[test]
    fn an_at_sign_that_is_not_an_email_stays() {
        for text in [
            "@mention",
            "user@localhost",
            "a@b.c1",
            "price @ 5",
            "x@.com",
        ] {
            assert_eq!(masked(text), text);
        }
    }

    #[test]
    fn phone_numbers_with_a_plus_or_grouped_are_masked() {
        for text in [
            "+34 600 123 456",
            "+34600123456",
            "600-123-456",
            "555 123 4567",
        ] {
            let m = mask(&format!("call {text} today"));
            assert_eq!(m.text, "call [PHONE] today", "{text}");
            assert_eq!(m.counts.phone, 1, "{text}");
        }
    }

    #[test]
    fn numbers_that_are_not_phones_stay() {
        for text in [
            "version 1.2.3 build 20241203",
            "commit deadbeef12345678",
            "on 2024-12-03 10:30",
            "ports 8080 8081 8082",
            "id_600123456 and abc123456789",
            "see /srv/600 123 456",
            "a 192.168.100.200 host",
            "0x1234567890abcdef",
            "we use a password manager",
            "123456789",
        ] {
            assert_eq!(masked(text), text, "{text}");
        }
    }

    #[test]
    fn a_valid_iban_is_masked_and_a_bad_checksum_is_not() {
        for text in ["ES91 2100 0418 4502 0005 1332", "ES9121000418450200051332"] {
            let m = mask(&format!("pay {text} please"));
            assert_eq!(m.text, "pay [IBAN] please", "{text}");
            assert_eq!(m.counts.iban, 1);
        }
        let bad = "pay ES92 2100 0418 4502 0005 1332 please";
        assert_eq!(masked(bad), bad);
    }

    #[test]
    fn a_card_needs_a_luhn_checksum() {
        let m = mask("card 4111 1111 1111 1111 ok");
        assert_eq!(m.text, "card [CARD] ok");
        assert_eq!(m.counts.card, 1);
        assert_eq!(masked("4111-1111-1111-1111"), "[CARD]");
        let bad = "card 4111 1111 1111 1112 ok";
        assert_eq!(masked(bad), bad);
    }

    #[test]
    fn dni_and_nie_need_their_check_letter() {
        let m = mask("dni 12345678Z and nie X1234567L");
        assert_eq!(m.text, "dni [ID] and nie [ID]");
        assert_eq!(m.counts.id, 2);
        let bad = "dni 12345678A and nie X1234567A";
        assert_eq!(masked(bad), bad);
    }

    #[test]
    fn a_us_ssn_is_masked_outside_the_excluded_ranges() {
        let m = mask("ssn 123-45-6789.");
        assert_eq!(m.text, "ssn [ID].");
        assert_eq!(m.counts.id, 1);
        for text in [
            "000-12-3456",
            "666-12-3456",
            "900-12-3456",
            "123-00-6789",
            "123-45-0000",
        ] {
            assert_eq!(masked(text), text, "{text}");
        }
    }

    #[test]
    fn counts_add_up_across_kinds() {
        let m = mask("a@b.com 4111 1111 1111 1111 +34 600 123 456");
        assert_eq!(m.text, "[EMAIL] [CARD] [PHONE]");
        assert_eq!(m.counts.total(), 3);
    }

    #[test]
    fn masking_twice_changes_nothing() {
        let once = masked("a@b.com ES9121000418450200051332 12345678Z 123-45-6789 +34 600 123 456");
        assert_eq!(masked(&once), once);
    }

    #[test]
    fn hostile_input_is_linear_and_never_panics() {
        let start = std::time::Instant::now();
        for unit in ["a@", "1 ", "ES", "9-", "A1", "ñ", ".", "+1", "-", "@1."] {
            let big = unit.repeat(500_000);
            let _ = mask(&big);
        }
        let _ = mask("\u{0}\u{1f600}é@é.é");
        assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
    }

    #[test]
    fn a_value_inside_a_longer_run_is_still_masked() {
        for (text, want) in [
            ("4111 1111 1111 1111 123", "[CARD] 123"),
            ("card 4111111111111111 123", "card [CARD] 123"),
            ("4111111111111111 12345678Z", "[CARD] [ID]"),
            ("ES9121000418450200051332 123", "[IBAN] 123"),
        ] {
            assert_eq!(masked(text), want, "{text}");
            assert_eq!(masked(want), want, "{text}");
        }
    }

    #[test]
    fn a_label_before_a_colon_does_not_hide_the_value() {
        for (text, want) in [
            ("IBAN:ES9121000418450200051332", "IBAN:[IBAN]"),
            ("DNI:12345678Z", "DNI:[ID]"),
            ("tel.: 612345678", "tel.: [PHONE]"),
            ("tel.:612345678", "tel.:[PHONE]"),
        ] {
            assert_eq!(masked(text), want, "{text}");
        }
        for text in ["at 10:612345678", "host:8080 8081", "ip ::612345678"] {
            assert_eq!(masked(text), text, "{text}");
        }
    }

    #[test]
    fn plain_phone_and_id_formats_are_masked() {
        for (text, want) in [
            ("612345678", "[PHONE]"),
            ("912345678", "[PHONE]"),
            ("612.345.678", "[PHONE]"),
            ("555.123.4567", "[PHONE]"),
            ("(555) 123-4567", "[PHONE]"),
            ("+1 (555) 123-4567", "[PHONE]"),
            ("+44 (0)20 7946 0958", "[PHONE]"),
            ("call (555) 123-4567.", "call [PHONE]."),
            ("es9121000418450200051332", "[IBAN]"),
            ("12345678-Z", "[ID]"),
            ("josé@example.com", "[EMAIL]"),
        ] {
            assert_eq!(masked(text), want, "{text}");
        }
    }

    #[test]
    fn versions_addresses_hashes_dates_and_counters_stay() {
        for text in [
            "192.168.100.200",
            "192.168.10.10",
            "v1.2.3 build 20241203",
            "commit 1234567 8901",
            "at 2024-12-03 10 items",
            "line 123456789",
            "f(555) 123-4567",
            "12.5 and 3.14159265",
            "see src/a.rs:123 456",
        ] {
            assert_eq!(masked(text), text, "{text}");
        }
    }

    #[test]
    fn masking_a_mixed_hostile_corpus_is_idempotent() {
        for text in [
            "4111 1111 1111 1111 123 4111111111111111 12345678Z",
            "IBAN:ES9121000418450200051332 DNI:12345678-Z tel.: 612345678",
            "+44 (0)20 7946 0958 (555) 123-4567 555.123.4567 123-45-6789",
            "josé@example.com a@b.com-612345678@x.org 600 123 456-a@b.com",
            "1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9",
            "es91 2100 0418 4502 0005 1332 4111-1111-1111-1111 X1234567L",
            "(((1))) ((555)) 123 +++34 600 +1 +2 3 4 5 6 7 8 9 0 11",
            "[PHONE] [CARD] [ID] [IBAN] [EMAIL] [REDACTED]",
            "4111111111111111+34600123456 621004567+123456781111555",
            "111155589-@12345678a9example.com--3133212345678",
            "joe@example.com-2024 0034 600 123 456 es91 2100 0418 4502 0005 1332",
        ] {
            let once = masked(text);
            assert_eq!(masked(&once), once, "{text}");
        }
    }

    #[test]
    fn an_email_ends_at_its_last_valid_top_level_domain() {
        for (text, want) in [
            ("joe@example.com-2024", "[EMAIL]-2024"),
            ("joe@example.com-based", "[EMAIL]-based"),
            ("joe@example.co.uk-x.y", "[EMAIL]-x.y"),
            ("write joe@example.com.", "write [EMAIL]."),
        ] {
            assert_eq!(masked(text), want, "{text}");
        }
        for text in ["a@b.-com", "a@-b.c", "a@b..c"] {
            assert!(!masked(text).starts_with("[EMAIL]"), "{text}");
        }
    }

    #[test]
    fn a_value_right_after_a_masked_one_is_judged_in_the_first_pass() {
        for (text, want) in [
            ("4111111111111111+34600123456", "[CARD][PHONE]"),
            ("621004567+123456781111555", "[PHONE][PHONE]"),
            ("joe@example.com+34600123456", "[EMAIL][PHONE]"),
        ] {
            assert_eq!(masked(text), want, "{text}");
        }
    }

    #[test]
    fn a_double_zero_international_prefix_is_a_phone() {
        assert_eq!(masked("call 0034 600 123 456 now"), "call [PHONE] now");
        assert_eq!(masked("0034600123456"), "[PHONE]");
        for text in ["00000012345678", "0012 345", "001234567"] {
            assert_eq!(masked(text), text, "{text}");
        }
    }

    #[test]
    fn a_lowercase_iban_must_be_contiguous() {
        assert_eq!(masked("es9121000418450200051332"), "[IBAN]");
        let spaced = "ref es91 2100 0418 4502 0005 1332 ok";
        assert_eq!(masked(spaced), spaced);
        assert_eq!(masked("ES91 2100 0418 4502 0005 1332"), "[IBAN]");
    }
}
