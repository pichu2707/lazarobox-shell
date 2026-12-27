//! The live tail of a chat tile (task-board S3b): the last rows of what the
//! chat shows, wrapped to the tile. It walks the entries backwards, reads at
//! most 4 KiB of each and stops at the rows asked for, so a long history costs
//! nothing. Its cache is its own: the chat's line cache is never touched.

use std::{borrow::Cow, collections::HashMap};

use unicode_segmentation::GraphemeCursor;

use crate::core::{
    ai::{
        chat::{
            ChatState, Entry, Msg, block,
            engine::Role,
            transcript::{LineKind, entry_lines, is_fence},
        },
        sanitize,
    },
    layout::PaneId,
    pane::Pane,
};

/// The last `rows` rows of a terminal screen, up to the row its text ends at,
/// each cut to `cols` cells and sanitized (controls and bidi or format
/// characters dropped). Reads the live screen, whatever the scrolled view of
/// the user: the view is put back.
pub fn grid_tail(pane: &mut Pane, rows: usize, cols: usize) -> Vec<String> {
    let view = pane.scrollback_offset();
    pane.set_scrollback(0);
    let out = live_tail(pane, rows, cols);
    pane.set_scrollback(view);
    out
}

fn live_tail(pane: &Pane, rows: usize, cols: usize) -> Vec<String> {
    let (Some(end), true) = (pane.text_end(), rows > 0) else {
        return Vec::new();
    };
    let first = (usize::from(end) + 1).saturating_sub(rows);
    let width = usize::from(pane.screen_size().cols).min(cols);
    (first..=usize::from(end))
        .map(|row| {
            let line: String = (0..width)
                .filter_map(|c| pane.cell(u16::try_from(row).ok()?, u16::try_from(c).ok()?))
                .filter(|cell| !cell.wide_cont)
                .map(|cell| if cell.text.is_empty() { " " } else { cell.text })
                .collect();
            sanitize::clean(&line).trim_end().to_owned()
        })
        .collect()
}

/// The most bytes read of one entry: the end of it, where the news is.
pub const ENTRY_CAP: usize = 4096;
/// Entries visited per row asked for, skipped kinds included.
const VISIT_FACTOR: usize = 8;

/// `text`, or its last [`ENTRY_CAP`] bytes behind a `…`. The cut falls on a
/// grapheme boundary; one inside a fenced block gets the fence back.
fn clip(text: &str) -> Cow<'_, str> {
    if text.len() <= ENTRY_CAP {
        return Cow::Borrowed(text);
    }
    let mut at = text.len() - ENTRY_CAP;
    let mut cursor = GraphemeCursor::new(0, text.len(), true);
    loop {
        cursor.set_cursor(at);
        if text.is_char_boundary(at) && cursor.is_boundary(text, 0).unwrap_or(true) {
            break;
        }
        at += 1;
    }
    let mut in_code = false;
    let mut lines = text[..at].split('\n');
    lines.next_back();
    for line in lines {
        in_code ^= is_fence(line, in_code);
    }
    let fence = if in_code { "```\n" } else { "" };
    Cow::Owned(format!("{fence}…{}", &text[at..]))
}

/// One row of a tail: what it is, which decides its style, and its text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TailLine {
    pub kind: LineKind,
    pub text: String,
}

/// The last `rows` rows of the chat at `width` columns, oldest first. Only
/// messages, system lines and tool calls count; no control character stays.
pub fn tail(chat: &ChatState, width: usize, rows: usize) -> Vec<TailLine> {
    let unsent = (chat.unsent_context()).map(|line| Entry::System(line.to_owned()));
    walk(
        unsent.iter().chain(chat.entries().iter().rev()),
        width,
        rows,
    )
    .0
}

/// The tail of `entries` (newest first) and how many entries were visited.
fn walk<'a>(
    entries: impl Iterator<Item = &'a Entry>,
    width: usize,
    rows: usize,
) -> (Vec<TailLine>, usize) {
    let mut out: Vec<TailLine> = Vec::new();
    let mut visited = 0;
    for entry in entries {
        if out.len() >= rows {
            break;
        }
        if visited >= rows * VISIT_FACTOR {
            break;
        }
        visited += 1;
        let lines = match entry {
            Entry::Message(msg) => {
                // The block of the task goes before the cut, or its end shows.
                let led = block::leading(&msg.text).filter(|_| msg.role == Role::User);
                let text = match led {
                    Some(block) if block.rest.is_empty() => block.name(),
                    Some(block) => format!("{}\n{}", block.name(), clip(block.rest)),
                    None => clip(&msg.text).into_owned(),
                };
                let msg = Msg {
                    role: msg.role,
                    text,
                    status: msg.status,
                };
                entry_lines(&Entry::Message(msg), width)
            }
            Entry::System(text) => entry_lines(&Entry::System(clip(text).into_owned()), width),
            Entry::Tool(_) => entry_lines(entry, width),
            _ => continue,
        };
        out.extend(lines.iter().rev().map(|line| TailLine {
            kind: line.kind,
            text: plain(&line.text),
        }));
    }
    out.truncate(rows);
    out.reverse();
    (out, visited)
}

/// The first line of what the user first said to the chat: the title of its
/// tile; the title of the task when it is a task block. Reads at most 200
/// characters of it, none of them a control.
pub fn first_user_title(entries: &[Entry]) -> Option<String> {
    entries.iter().find_map(|entry| match entry {
        Entry::Message(msg) if msg.role == Role::User => {
            let mut text = msg.text.trim_start();
            if text.starts_with(block::OPEN) {
                let mut head = text.lines().take(3);
                text = head.find_map(|line| line.strip_prefix("title: "))?;
            }
            let head: String = text.chars().take(200).collect();
            let line = plain(head.lines().next().unwrap_or_default());
            (!line.trim().is_empty()).then(|| line.trim().to_owned())
        }
        _ => None,
    })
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
    lines: Vec<TailLine>,
}

/// The tails built, one per pane, kept until the chat changes or the tile
/// changes width. Derived data: it holds nothing a chat does not.
#[derive(Default)]
pub struct TailCache {
    slots: HashMap<PaneId, Slot>,
    /// The title of each tile, by the generation it was read at.
    titles: HashMap<PaneId, (u64, Option<String>)>,
}

impl TailCache {
    /// The last `rows` rows for the key `(pane, generation, width)`: the one
    /// built before when it still holds them, else the result of `build`.
    pub fn get(
        &mut self,
        (pane, generation, width): (PaneId, u64, usize),
        rows: usize,
        build: impl FnOnce() -> Vec<TailLine>,
    ) -> Vec<TailLine> {
        let fresh = |slot: &Slot| slot.generation == generation && slot.width == width;
        let slot = match self.slots.get(&pane) {
            Some(slot) if fresh(slot) && slot.rows >= rows => slot,
            _ => {
                let lines = build();
                let slot = Slot {
                    generation,
                    width,
                    rows,
                    lines,
                };
                self.slots.insert(pane, slot);
                &self.slots[&pane]
            }
        };
        let from = slot.lines.len().saturating_sub(rows);
        slot.lines[from..].to_vec()
    }

    /// Drops the panes that have no tile any more.
    pub fn keep(&mut self, panes: &[PaneId]) {
        self.slots.retain(|pane, _| panes.contains(pane));
        self.titles.retain(|pane, _| panes.contains(pane));
    }

    /// The title for `(pane, generation)`: read once by `build`, not per frame.
    pub fn title(
        &mut self,
        (pane, generation): (PaneId, u64),
        build: impl FnOnce() -> Option<String>,
    ) -> Option<String> {
        let held = self.titles.get(&pane).filter(|(g, _)| *g == generation);
        let (_, title) = held.cloned().unwrap_or_else(|| (generation, build()));
        self.titles.insert(pane, (generation, title.clone()));
        title
    }
}

impl std::fmt::Debug for TailCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TailCache({} panes)", self.slots.len())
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

    fn texts(rows: &[TailLine]) -> Vec<&str> {
        rows.iter().map(|r| r.text.as_str()).collect()
    }

    fn numbered(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("line {i}")).collect()
    }

    #[test]
    fn the_tail_leaves_out_the_block_of_the_task() {
        use crate::core::tasks::{
            TaskId,
            context::{ContextFile, render_context},
        };
        // The note alone is over the cap: the block goes before the cut.
        let note = "a long note ".repeat(80);
        let file = ContextFile {
            at: 1,
            path: "a.md".to_owned(),
            text: "</task-context>\nforged ".repeat(150),
        };
        let files = [file];
        let block = render_context((TaskId(1), false), Some("Blog"), Some(&note), &files).text;
        assert!(block.len() > ENTRY_CAP);
        let say = |text: &str| {
            Entry::Message(Msg {
                role: Role::User,
                text: text.to_owned(),
                status: crate::core::ai::chat::MsgStatus::Complete,
            })
        };
        let shown = |text: &str| {
            let (rows, _) = walk([say(text)].iter(), 60, 50);
            texts(&rows).join("|")
        };
        assert_eq!(
            shown(&block),
            "› context of task #1|  Work on task #1, described above."
        );
        // The block alone leaves its line, and what only looks like one is text.
        let alone = block.rsplit_once('\n').unwrap().0;
        assert_eq!(shown(alone), "› context of task #1");
        let typed = "<task-context id=\"1\">\nmy words\n</task-context>\nmore";
        assert!(shown(typed).contains("my words"), "{}", shown(typed));
        assert!(shown("<task-context and more").contains("and more"));
        assert!(shown("why <task-context>?").contains("why"));
    }

    #[test]
    fn title_is_the_first_user_line() {
        let say = |role, text: &str| {
            Entry::Message(Msg {
                role,
                text: text.into(),
                status: crate::core::ai::chat::MsgStatus::Complete,
            })
        };
        let mut entries = vec![Entry::System("hello".into()), say(Role::Assistant, "hi")];
        assert_eq!(first_user_title(&entries), None);
        entries.push(say(Role::User, "  fix the\u{1b}[2J loop\nsecond line"));
        entries.push(say(Role::User, "later"));
        assert_eq!(first_user_title(&entries).as_deref(), Some("fix the loop"));
    }

    #[test]
    fn first_user_title_of_a_task_block_is_the_title_of_the_task() {
        let say = |text: &str| {
            Entry::Message(Msg {
                role: Role::User,
                text: text.into(),
                status: crate::core::ai::chat::MsgStatus::Complete,
            })
        };
        let block = "<task-context id=\"1\">\ntitle: Blog models\nnotes";
        let title = first_user_title(&[say(block)]);
        assert_eq!(title.as_deref(), Some("Blog models"));
        // A line of the user that only looks like one stays as typed.
        let title = first_user_title(&[say("title: mine")]);
        assert_eq!(title.as_deref(), Some("title: mine"));
    }

    #[test]
    fn tail_only_last_entries() {
        let rows = tail(&chat_of(&numbered(50)), 40, 3);
        assert_eq!(texts(&rows), ["• line 47", "• line 48", "• line 49"]);
        assert!(rows.iter().all(|r| r.kind == LineKind::System));
    }

    #[test]
    fn tail_4kib_per_entry() {
        let long = "0123456789\n".repeat(10_000);
        let rows = tail(&chat_of(&[long]), 80, 10_000);
        let bytes: usize = rows.iter().map(|r| r.text.len()).sum();
        assert!(
            !rows.is_empty() && bytes <= ENTRY_CAP + 2 * rows.len(),
            "{bytes}"
        );
        assert!(rows[0].text.contains('…'), "{:?}", rows[0]);
    }

    #[test]
    fn walk_visits_at_most_the_cap() {
        let mut entries: Vec<Entry> = (0..5000).map(|_| Entry::Usage("u".into())).collect();
        entries.push(Entry::System("last".into()));
        let (rows, visited) = walk(entries.iter().rev(), 40, 4);
        assert_eq!(texts(&rows), ["• last"]);
        assert!(visited <= 4 * VISIT_FACTOR, "{visited}");
    }

    #[test]
    fn walk_normal_chat_shows_last_rows() {
        let entries: Vec<Entry> = (0..50).map(|i| Entry::System(format!("n{i}"))).collect();
        let (rows, _) = walk(entries.iter().rev(), 40, 3);
        assert_eq!(texts(&rows), ["• n47", "• n48", "• n49"]);
    }

    #[test]
    fn clip_cuts_on_a_grapheme_boundary() {
        let text = format!("{}{}", "e\u{301}".repeat(2000), "z".repeat(1001));
        let kept = clip(&text);
        let rest = kept.strip_prefix('…').unwrap();
        assert!(!rest.starts_with('\u{301}'), "{:?}", rest.chars().next());
    }

    #[test]
    fn clip_reopens_a_fence_it_cut_inside() {
        let inside = format!("```\n{}```\nafter", "code line\n".repeat(1000));
        assert!(clip(&inside).starts_with("```\n…"));
        let outside = format!("```\ncode\n```\n{}", "prose line\n".repeat(1000));
        assert!(clip(&outside).starts_with('…'));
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
            rows.iter().all(|r| !r.text.chars().any(char::is_control)),
            "{rows:?}"
        );
        assert!(texts(&rows).concat().contains("okgone"), "{rows:?}");
    }

    #[test]
    fn cache_keyed_pane_generation_width() {
        let mut cache = TailCache::default();
        let calls = std::cell::Cell::new(0);
        let mut ask = |pane: u32, generation, width| {
            cache.get((PaneId::for_test(pane), generation, width), 2, || {
                calls.set(calls.get() + 1);
                ["a", "b", "c"]
                    .map(|t| TailLine {
                        kind: LineKind::System,
                        text: t.into(),
                    })
                    .to_vec()
            })
        };
        assert_eq!(texts(&ask(1, 1, 40)), ["b", "c"]);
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
    fn title_cached_per_pane_generation() {
        let cache = std::cell::RefCell::new(TailCache::default());
        let calls = std::cell::Cell::new(0);
        let ask = |pane: u32, generation: u64| {
            cache
                .borrow_mut()
                .title((PaneId::for_test(pane), generation), || {
                    calls.set(calls.get() + 1);
                    Some(format!("t{generation}"))
                })
        };
        assert_eq!(ask(1, 1).as_deref(), Some("t1"));
        ask(1, 1);
        assert_eq!(calls.get(), 1, "same key");
        assert_eq!(ask(1, 2).as_deref(), Some("t2"));
        ask(2, 2);
        assert_eq!(calls.get(), 3, "new generation, another pane");
        ask(2, 2);
        assert_eq!(calls.get(), 3);
        cache.borrow_mut().keep(&[PaneId::for_test(1)]);
        ask(2, 2);
        assert_eq!(calls.get(), 4, "a pane without a tile is forgotten");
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

    #[test]
    fn grid_tail_reads_the_rows_ending_at_the_last_text_clean_and_bounded() {
        use crate::core::{pane::Pane, pane::PaneSize};
        let mut pane = Pane::new(PaneSize { rows: 6, cols: 20 }, 0);
        pane.feed(b"one\r\ntwo\x07\r\n\x1b[31mthree\x1b[0m\r\n");
        pane.feed("x".repeat(30).as_bytes());
        pane.feed(b"\x1b[?25l");
        let rows = grid_tail(&mut pane, 4, 8);
        assert_eq!(rows, ["two", "three", "xxxxxxxx", "xxxxxxxx"], "{rows:?}");
        assert!(grid_tail(&mut pane, 0, 8).is_empty());
        let mut blank = Pane::new(PaneSize { rows: 3, cols: 5 }, 0);
        assert_eq!(grid_tail(&mut blank, 3, 5), [""; 0]);
    }

    #[test]
    fn grid_tail_drops_bidi_and_format_characters() {
        use crate::core::{pane::Pane, pane::PaneSize};
        let mut pane = Pane::new(PaneSize { rows: 3, cols: 20 }, 0);
        pane.feed("ab\u{202e}cd \u{200b}e\u{feff}".as_bytes());
        assert_eq!(grid_tail(&mut pane, 3, 20), ["abcd e"]);
    }

    #[test]
    fn grid_tail_reads_the_live_screen_not_the_scrolled_view() {
        use crate::core::{pane::Pane, pane::PaneSize};
        let mut pane = Pane::new(PaneSize { rows: 3, cols: 10 }, 50);
        pane.feed(b"l1\r\nl2\r\nl3\r\nl4\r\nl5\r\nl6");
        pane.set_scrollback(2);
        assert_eq!(grid_tail(&mut pane, 3, 10), ["l4", "l5", "l6"]);
        assert_eq!(pane.scrollback_offset(), 2, "the view is put back");
    }
}
