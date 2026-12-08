//! The live tail of a chat tile (task-board S3b): the last rows of what the
//! chat shows, wrapped to the tile. It walks the entries backwards, reads at
//! most 4 KiB of each and stops at the rows asked for, so a long history costs
//! nothing. Its cache is its own: the chat's line cache is never touched.

use std::{borrow::Cow, collections::HashMap};

use crate::core::{
    ai::{
        chat::{ChatState, Entry, Msg, transcript::entry_lines},
        sanitize,
    },
    layout::PaneId,
};

/// The most bytes read of one entry: the end of it, where the news is.
pub const ENTRY_CAP: usize = 4096;

/// `text`, or its last [`ENTRY_CAP`] bytes behind a `…`.
fn clip(text: &str) -> Cow<'_, str> {
    if text.len() <= ENTRY_CAP {
        return Cow::Borrowed(text);
    }
    let mut at = text.len() - ENTRY_CAP;
    while !text.is_char_boundary(at) {
        at += 1;
    }
    Cow::Owned(format!("…{}", &text[at..]))
}

/// The last `rows` rows of the chat at `width` columns, oldest first. Only
/// messages, system lines and tool calls count; no control character stays.
pub fn tail(chat: &ChatState, width: usize, rows: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for entry in chat.entries().iter().rev() {
        if out.len() >= rows {
            break;
        }
        let lines = match entry {
            Entry::Message(msg) => entry_lines(
                &Entry::Message(Msg {
                    role: msg.role,
                    text: clip(&msg.text).into_owned(),
                    status: msg.status,
                }),
                width,
            ),
            Entry::System(text) => entry_lines(&Entry::System(clip(text).into_owned()), width),
            Entry::Tool(_) => entry_lines(entry, width),
            _ => continue,
        };
        out.extend(lines.iter().rev().map(|line| plain(&line.text)));
    }
    out.truncate(rows);
    out.reverse();
    out
}

/// One row with its escape sequences gone and its controls turned to spaces.
fn plain(text: &str) -> String {
    let clean = sanitize::clean(text);
    clean
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// What was built for one pane, and for what.
struct Slot {
    generation: u64,
    width: usize,
    rows: usize,
    lines: Vec<String>,
}

/// The tails built, one per pane, kept until the chat changes or the tile
/// changes width. Derived data: it holds nothing a chat does not.
#[derive(Default)]
pub struct TailCache(HashMap<PaneId, Slot>);

impl TailCache {
    /// The last `rows` rows for the key `(pane, generation, width)`: the one
    /// built before when it still holds them, else the result of `build`.
    pub fn get(
        &mut self,
        (pane, generation, width): (PaneId, u64, usize),
        rows: usize,
        build: impl FnOnce() -> Vec<String>,
    ) -> Vec<String> {
        let fresh = |slot: &Slot| slot.generation == generation && slot.width == width;
        let slot = match self.0.get(&pane) {
            Some(slot) if fresh(slot) && slot.rows >= rows => slot,
            _ => {
                let lines = build();
                let slot = Slot {
                    generation,
                    width,
                    rows,
                    lines,
                };
                self.0.insert(pane, slot);
                &self.0[&pane]
            }
        };
        let from = slot.lines.len().saturating_sub(rows);
        slot.lines[from..].to_vec()
    }

    /// Drops the panes that have no tile any more.
    pub fn keep(&mut self, panes: &[PaneId]) {
        self.0.retain(|pane, _| panes.contains(pane));
    }
}

impl std::fmt::Debug for TailCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TailCache({} panes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn chat_of(lines: &[String]) -> ChatState {
        let mut chat = ChatState::new(None);
        for line in lines {
            chat.push_system_line(line.clone());
        }
        chat
    }

    fn numbered(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("line {i}")).collect()
    }

    #[test]
    fn tail_only_last_entries() {
        let rows = tail(&chat_of(&numbered(50)), 40, 3);
        assert_eq!(rows, ["• line 47", "• line 48", "• line 49"]);
    }

    #[test]
    fn tail_4kib_per_entry() {
        let long = "0123456789\n".repeat(10_000);
        let rows = tail(&chat_of(&[long]), 80, 10_000);
        let bytes: usize = rows.iter().map(String::len).sum();
        assert!(
            !rows.is_empty() && bytes <= ENTRY_CAP + 2 * rows.len(),
            "{bytes}"
        );
        assert!(rows[0].contains('…'), "{:?}", rows[0]);
    }

    #[test]
    fn tail_stops_at_rows() {
        assert_eq!(tail(&chat_of(&numbered(1000)), 40, 5).len(), 5);
        assert!(tail(&chat_of(&numbered(3)), 40, 0).is_empty());
        assert_eq!(tail(&chat_of(&numbered(2)), 40, 9).len(), 2);
    }

    #[test]
    fn tail_has_no_control_characters() {
        let dirty = "ok\u{7}\u{1b}[2Jgone\ttab".to_owned();
        let rows = tail(&chat_of(&[dirty]), 40, 4);
        assert!(
            rows.iter().all(|r| !r.chars().any(char::is_control)),
            "{rows:?}"
        );
        assert!(rows.concat().contains("okgone"), "{rows:?}");
    }

    #[test]
    fn cache_keyed_pane_generation_width() {
        let mut cache = TailCache::default();
        let calls = std::cell::Cell::new(0);
        let mut ask = |pane: u32, generation, width| {
            cache.get((PaneId::for_test(pane), generation, width), 2, || {
                calls.set(calls.get() + 1);
                vec!["a".into(), "b".into(), "c".into()]
            })
        };
        assert_eq!(ask(1, 1, 40), ["b", "c"]);
        ask(1, 1, 40);
        assert_eq!(calls.get(), 1, "same key");
        ask(1, 2, 40);
        assert_eq!(calls.get(), 2, "new generation");
        ask(1, 2, 30);
        assert_eq!(calls.get(), 3, "new width");
        ask(2, 2, 30);
        assert_eq!(calls.get(), 4, "another pane has its own slot");
        ask(2, 2, 30);
        ask(1, 2, 30);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn no_chat_linecache_eviction() {
        let chat = chat_of(&numbered(20));
        let before = chat.lines(40);
        let mut cache = TailCache::default();
        for width in [20, 33, 70] {
            let key = (PaneId::FIRST, chat.generation(), width);
            cache.get(key, 4, || tail(&chat, width, 4));
        }
        assert!(Arc::ptr_eq(&before, &chat.lines(40)));
    }
}
