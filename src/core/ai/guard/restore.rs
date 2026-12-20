//! Puts the real values back into text that comes from an engine. Streamed
//! text can cut a placeholder anywhere, so a [`Restorer`] holds back a tail
//! that may still become one.

use super::Vault;
use crate::core::ai::chat::engine::StreamEvent;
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

/// `text` with every placeholder the vault knows replaced by its value; the
/// placeholders replaced are added to `names`, once each. For a text that is
/// whole, such as the argument of a tool call.
pub fn restore_text(vault: &Vault, text: &str, names: &mut Vec<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(off) = text[at..].find('[') {
        out.push_str(&text[at..at + off]);
        at += off;
        let Scan::Whole(len, kind, n) = scan(&text[at..]) else {
            out.push('[');
            at += 1;
            continue;
        };
        let literal = &text[at..at + len];
        match vault.value(kind, n) {
            Some(value) => {
                out.push_str(value);
                if !names.iter().any(|name| name == literal) {
                    names.push(literal.to_owned());
                }
            }
            None => out.push_str(literal),
        }
        at += len;
    }
    out.push_str(&text[at..]);
    out
}

/// Restores the events of one turn on their way to the app (and to the
/// ledger of a worker): the answer and the reasoning are two streams.
pub struct Ingress {
    /// Only a cloud turn was masked, so only its text has anything to restore.
    cloud: bool,
    answer: Restorer,
    thinking: Restorer,
}

impl Ingress {
    pub fn new(cloud: bool) -> Self {
        Self {
            cloud,
            answer: Restorer::default(),
            thinking: Restorer::default(),
        }
    }

    /// `event` as it should reach the app, with the text a held tail
    /// released before it. An empty vault and a local turn change nothing.
    pub fn event(&mut self, vault: &Vault, event: StreamEvent) -> Vec<StreamEvent> {
        if !self.cloud
            || (vault.is_empty() && self.answer.held.is_empty() && self.thinking.held.is_empty())
        {
            return vec![event];
        }
        let whole = |text: &str| {
            let mut one = Restorer::default();
            one.push(vault, text) + &one.flush()
        };
        let mut out = Vec::new();
        let event = match event {
            StreamEvent::Delta(text) => match self.answer.push(vault, &text) {
                text if text.is_empty() => return out,
                text => StreamEvent::Delta(text),
            },
            StreamEvent::ThinkingDelta(text) => match self.thinking.push(vault, &text) {
                text if text.is_empty() => return out,
                text => StreamEvent::ThinkingDelta(text),
            },
            // Not text of the turn: its idle clock and its slow warning.
            StreamEvent::Slow | StreamEvent::Reading => event,
            other => {
                let (answer, thinking) = (self.answer.flush(), self.thinking.flush());
                out.extend((!answer.is_empty()).then_some(StreamEvent::Delta(answer)));
                out.extend((!thinking.is_empty()).then_some(StreamEvent::ThinkingDelta(thinking)));
                match other {
                    StreamEvent::NoteTaken(text) => StreamEvent::NoteTaken(whole(&text)),
                    StreamEvent::Notice(text) => StreamEvent::Notice(whole(&text)),
                    StreamEvent::ToolCall {
                        id,
                        name,
                        summary,
                        approval,
                        restored,
                        server,
                    } => StreamEvent::ToolCall {
                        id,
                        name,
                        summary: whole(&summary),
                        approval,
                        restored,
                        server,
                    },
                    StreamEvent::ToolResult {
                        id,
                        status,
                        summary,
                        work,
                    } => StreamEvent::ToolResult {
                        id,
                        status,
                        summary: whole(&summary),
                        work,
                    },
                    other => other,
                }
            }
        };
        out.push(event);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::chat::engine::Finish;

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

    fn deltas(events: Vec<StreamEvent>) -> String {
        events
            .into_iter()
            .map(|e| match e {
                StreamEvent::Delta(t) => format!("D({t})"),
                StreamEvent::ThinkingDelta(t) => format!("T({t})"),
                StreamEvent::NoteTaken(t) => format!("N({t})"),
                StreamEvent::Notice(t) => format!("I({t})"),
                StreamEvent::Done(_) => "Done".into(),
                StreamEvent::Reading => "Reading".into(),
                other => format!("{other:?}"),
            })
            .collect()
    }

    #[test]
    fn events_are_restored_and_the_held_tail_goes_out_before_a_non_text_event() {
        let v = vault();
        let mut i = Ingress::new(true);
        let mut out = String::new();
        for e in [
            StreamEvent::Delta("hi [EMAIL_".into()),
            StreamEvent::Reading,
            StreamEvent::Delta("1] ok [PH".into()),
            StreamEvent::ThinkingDelta("think [PHONE_1]".into()),
            StreamEvent::NoteTaken("note [EMAIL_1]".into()),
            StreamEvent::Notice("notice [EMAIL_1]".into()),
            StreamEvent::Done(Finish::Stop),
        ] {
            out += &deltas(i.event(&v, e));
        }
        assert_eq!(
            out,
            "D(hi )ReadingD(ana@example.com ok )T(think +34 600 123 456)D([PH)\
             N(note ana@example.com)I(notice ana@example.com)Done"
        );
    }

    #[test]
    fn a_whole_text_event_never_loses_a_possible_placeholder_prefix() {
        let v = vault();
        let mut i = Ingress::new(true);
        for text in ["see arr[", "check [ID", "[PHONE_1"] {
            let out = deltas(i.event(&v, StreamEvent::NoteTaken(text.into())));
            assert_eq!(out, format!("N({text})"));
            let out = deltas(i.event(&v, StreamEvent::Notice(text.into())));
            assert_eq!(out, format!("I({text})"));
        }
        let out = deltas(i.event(&v, StreamEvent::NoteTaken("a [EMAIL_1]".into())));
        assert_eq!(out, "N(a ana@example.com)");
    }

    // Spec (chat-guardrails, tool events): the summaries of a call and of its
    // result are restored; the ask and the restored names are the host's own.
    #[test]
    fn tool_event_summaries_are_restored_and_the_rest_is_untouched() {
        use crate::core::ai::chat::engine::{CallId, ToolStatus};
        let v = vault();
        let mut i = Ingress::new(true);
        let call = StreamEvent::ToolCall {
            id: CallId(1),
            name: "tool [EMAIL_1]".into(),
            summary: "mail [EMAIL_1] and [EMAIL_9]".into(),
            approval: None,
            restored: vec!["[EMAIL_1]".into()],
            server: None,
        };
        let want = StreamEvent::ToolCall {
            id: CallId(1),
            name: "tool [EMAIL_1]".into(),
            summary: "mail ana@example.com and [EMAIL_9]".into(),
            approval: None,
            restored: vec!["[EMAIL_1]".into()],
            server: None,
        };
        assert_eq!(i.event(&v, call), vec![want]);
        let result = StreamEvent::ToolResult {
            id: CallId(1),
            status: ToolStatus::Ok,
            summary: "sent to [EMAIL_1]".into(),
            work: ToolStatus::Ok.into(),
        };
        let want = StreamEvent::ToolResult {
            id: CallId(1),
            status: ToolStatus::Ok,
            summary: "sent to ana@example.com".into(),
            work: ToolStatus::Ok.into(),
        };
        assert_eq!(i.event(&v, result), vec![want]);
    }

    // W2: only a cloud turn was masked; a local turn in a pane whose vault
    // holds entries (an engine switch) reaches the app byte-identical.
    #[test]
    fn a_local_turn_passes_every_event_through_even_with_a_full_vault() {
        let v = vault();
        let mut i = Ingress::new(false);
        for e in [
            StreamEvent::Delta("see [EMAIL_".into()),
            StreamEvent::Delta("1]".into()),
            StreamEvent::ThinkingDelta("[PHONE_1]".into()),
            StreamEvent::NoteTaken("note [EMAIL_1]".into()),
            StreamEvent::Notice("notice [EMAIL_1]".into()),
            StreamEvent::Done(Finish::Stop),
        ] {
            assert_eq!(i.event(&v, e.clone()), vec![e]);
        }
    }

    #[test]
    fn an_empty_vault_passes_every_event_through_untouched() {
        let empty = Vault::default();
        let mut i = Ingress::new(true);
        let e = StreamEvent::Delta("see [EMAIL_".into());
        assert_eq!(i.event(&empty, e.clone()), vec![e]);
        let done = StreamEvent::Done(Finish::Stop);
        assert_eq!(i.event(&empty, done.clone()), vec![done]);
    }
}
