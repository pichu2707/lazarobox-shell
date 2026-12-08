//! Puts the real values back into text that comes from an engine. Streamed
//! text can cut a placeholder anywhere, so a [`Restorer`] holds back a tail
//! that may still become one.

use super::Vault;
use crate::core::ai::memory::local::pii::PiiKind;

/// The most digits a placeholder number has.
const DIGITS: usize = 6;

/// What `[...` at the start of a text is.
enum Scan {
    /// A whole placeholder: its length, kind and number.
    Whole(usize, PiiKind, usize),
    /// The start of one: more text could complete it.
    Part,
    Not,
}

fn scan(text: &str) -> Scan {
    let rest = &text[1..];
    let Some(kind) = PiiKind::ALL
        .into_iter()
        .find(|k| rest.starts_with(k.tag()) || k.tag().starts_with(rest))
    else {
        return Scan::Not;
    };
    let Some(after) = rest.strip_prefix(kind.tag()) else {
        return Scan::Part;
    };
    let Some(digits) = after.strip_prefix('_') else {
        return if after.is_empty() {
            Scan::Part
        } else {
            Scan::Not
        };
    };
    let n = digits.bytes().take_while(u8::is_ascii_digit).count();
    match digits.as_bytes().get(n) {
        _ if n > DIGITS => Scan::Not,
        None => Scan::Part,
        Some(b']') if n > 0 => {
            let number = digits[..n].parse().unwrap_or(0);
            Scan::Whole(1 + kind.tag().len() + 1 + n + 1, kind, number)
        }
        Some(_) => Scan::Not,
    }
}

/// Restores one stream (the answer or the reasoning of a turn).
#[derive(Default)]
pub struct Restorer {
    held: String,
}

impl Restorer {
    /// `chunk` with the placeholders it completes replaced by their values.
    /// A tail that could still become a placeholder is held for the next call.
    pub fn push(&mut self, vault: &Vault, chunk: &str) -> String {
        let text = std::mem::take(&mut self.held) + chunk;
        let mut out = String::with_capacity(text.len());
        let mut at = 0;
        while let Some(off) = text[at..].find('[') {
            out.push_str(&text[at..at + off]);
            at += off;
            match scan(&text[at..]) {
                Scan::Whole(len, kind, n) => {
                    let literal = &text[at..at + len];
                    out.push_str(vault.value(kind, n).unwrap_or(literal));
                    at += len;
                }
                Scan::Part => {
                    self.held = text[at..].to_owned();
                    return out;
                }
                Scan::Not => {
                    out.push('[');
                    at += 1;
                }
            }
        }
        out.push_str(&text[at..]);
        out
    }

    /// What is still held, as literal text: call it before a non-text event
    /// and at the end of the stream.
    pub fn flush(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> Vault {
        let mut v = Vault::default();
        v.placeholder(PiiKind::Email, "ana@example.com");
        v.placeholder(PiiKind::Phone, "+34 600 123 456");
        v
    }

    fn run(chunks: &[&str]) -> String {
        let v = vault();
        let mut r = Restorer::default();
        let mut out: String = chunks.iter().map(|c| r.push(&v, c)).collect();
        out.push_str(&r.flush());
        out
    }

    #[test]
    fn a_placeholder_split_at_every_byte_offset_is_restored() {
        let text = "mail [EMAIL_1] or [PHONE_1], not [EMAIL_9] nor [REDACTED].";
        let want = "mail ana@example.com or +34 600 123 456, not [EMAIL_9] nor [REDACTED].";
        for at in 0..=text.len() {
            assert_eq!(run(&[&text[..at], &text[at..]]), want, "split at {at}");
        }
        let bytes: Vec<String> = text.chars().map(String::from).collect();
        let parts: Vec<&str> = bytes.iter().map(String::as_str).collect();
        assert_eq!(run(&parts), want);
    }

    #[test]
    fn it_holds_back_at_most_14_bytes_and_only_a_possible_placeholder() {
        let v = vault();
        let mut r = Restorer::default();
        assert_eq!(r.push(&v, "see [PHONE_12345"), "see ");
        assert!(r.held.len() <= 14);
        assert_eq!(r.push(&v, "6"), "");
        assert_eq!(r.push(&v, "7"), "[PHONE_1234567");
        assert_eq!(r.push(&v, "x [EM"), "x ");
        assert_eq!(r.push(&v, "AIL_1] [a"), "ana@example.com [a");
        assert_eq!(r.flush(), "");
    }

    #[test]
    fn a_placeholder_cut_by_the_end_of_the_stream_stays_literal() {
        assert_eq!(run(&["write to [EMAIL_"]), "write to [EMAIL_");
        assert_eq!(run(&["a [", "EMAIL"]), "a [EMAIL");
        assert_eq!(run(&["[EMAIL]"]), "[EMAIL]");
    }

    #[test]
    fn flush_gives_the_held_text_once() {
        let v = vault();
        let mut r = Restorer::default();
        assert_eq!(r.push(&v, "x [EMAIL_"), "x ");
        assert_eq!(r.flush(), "[EMAIL_");
        assert_eq!(r.flush(), "");
    }

    #[test]
    fn answer_and_reasoning_are_separate_streams() {
        let v = vault();
        let (mut answer, mut thinking) = (Restorer::default(), Restorer::default());
        assert_eq!(answer.push(&v, "a [EMAIL_"), "a ");
        assert_eq!(thinking.push(&v, "b [EMAIL_1]"), "b ana@example.com");
        assert_eq!(answer.push(&v, "1]"), "ana@example.com");
    }
}
