//! The `/memory` panel state of a chat pane (chat-memory-local, S2a): the
//! notes of the project as rows, the selection and one expanded note. Pure:
//! the pane draws it.

use std::cell::Cell;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{composer::Composer, cost_view::CLOSE_FIRST, wrap::wrap_words};
use crate::core::ai::memory::local::{
    note::TEXT_CAP,
    screen::{FLAG_INSTRUCTION, Loaded},
    why::age,
};

/// Shown on an empty store.
pub const NO_NOTES: &str = "no notes yet";
/// Shown while the load of the project notes has not answered.
pub const LOADING: &str = "loading the project memory…";
/// Shown when the chat folder is not in a git repository.
pub const NO_PROJECT: &str = "no project: this folder is not in a git repository";
/// Shown when the memory thread could not load the notes.
pub const UNAVAILABLE: &str = "the project memory is unavailable (see the memory line above)";
/// What `p` says with no note to act on.
pub const NOTHING_SELECTED: &str = "no note to pin";
/// What `d` says on a note whose delete is already on its way.
pub const ALREADY_DELETING: &str = "this note is already being deleted";
/// What `d` says with no note to act on.
pub const NOTHING_TO_DELETE: &str = "no note to delete";
/// What Enter says on an empty note.
pub const EMPTY_NOTE: &str = "write the note first";
/// The most characters the editor holds: past the note cap, so a long paste is
/// cut to the cap with its visible line instead of being dropped silently.
const DRAFT_CAP: usize = 2 * TEXT_CAP;
/// The least columns of a note's head the delete prompt keeps before it drops
/// the short id.
const MIN_HEAD: usize = 8;
/// Lines of an expanded text a page key scrolls.
const PAGE: usize = 3;
/// Below this many columns a row drops its age and machine.
const NARROW: usize = 60;
/// Where an own note was made.
const MACHINE: &str = "this machine";
/// Where a trusted note from others was made.
const OTHER: &str = "other";
/// Where a note from others that is not used was made.
const UNUSED: &str = "other, not used";
/// What `p` and `d` say on a note from others: it is the repository's, not
/// this machine's.
pub const OTHERS_NOTE: &str = "a note from others cannot be pinned or deleted here";
/// What `t` says when no note from others exists.
pub const NO_OTHERS: &str = "no notes from others";

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NoteRow {
    pub id: String,
    pinned: bool,
    flagged: bool,
    kind: &'static str,
    area: String,
    head: String,
    text: String,
    refs: Vec<String>,
    age: String,
    /// A trusted note from others.
    other: bool,
    /// A note from others that is listed but not used.
    unused: bool,
}

/// What a rebuilt panel takes over from the one it replaces: the note being
/// written and the questions waiting for a key.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Carry {
    draft: Option<Composer>,
    confirm: Option<String>,
    confirm_clean: bool,
    confirm_trust: Option<TrustAsk>,
}

/// The question `t` asked: whether it offers to trust (and which notes, as
/// shown) or to stop using the trusted ones.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TrustAsk {
    trusting: bool,
    /// `(id, text)` of the notes listed when `t` was pressed.
    shown: Vec<(String, String)>,
}

/// What a key asks of the app.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MemoryKey {
    Handled,
    Close,
    /// Pin (`pinned`) or unpin the note with this id.
    Pin {
        id: String,
        pinned: bool,
    },
    /// Delete the note with this id: the user confirmed.
    Delete(String),
    /// The user declined to delete: the note stays.
    Kept,
    /// The user wrote a note and pressed Enter: its text, still to be checked.
    Create(String),
    /// The user left the editor without a note.
    Dropped,
    /// Remove the duplicate and stale notes: the user confirmed.
    Cleanup,
    /// The user declined the cleanup.
    CleanupDeclined,
    /// The user answered the question about notes from others.
    /// `ids` are the notes shown when the question was asked (none for a no).
    Trust {
        answer: bool,
        ids: Vec<String>,
    },
    /// The user left the question about notes from others unanswered.
    TrustKept,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MemoryView {
    rows: Vec<NoteRow>,
    selected: usize,
    expanded: Option<usize>,
    /// Lines of the expanded text scrolled off; a draw brings it back within
    /// the text.
    detail_scroll: Cell<usize>,
    note: Option<&'static str>,
    /// The note a `d` asked about, until the next key answers.
    confirm: Option<String>,
    /// A cleanup was asked and waits for its `y`.
    confirm_clean: bool,
    /// How many notes from others are not used.
    strangers: usize,
    /// `t` asked: `true` to trust the notes not used, `false` to stop using
    /// the trusted ones.
    confirm_trust: Option<TrustAsk>,
    /// Notes whose delete was sent and has not been answered.
    deleting: Vec<String>,
    /// What the list says when it has no row.
    empty: &'static str,
    /// The note being written, while the editor is open.
    draft: Option<Composer>,
}

/// `text` cut to `room` columns of display width, ending in `…` when cut.
fn cut(text: &str, room: usize) -> String {
    if text.width() <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > room {
            break;
        }
        out.push(c);
        used += w;
    }
    if room > 0 {
        out.push('…');
    }
    out
}

impl MemoryView {
    /// The panel of `notes`: those of the chat folder `cwd_area` first, then
    /// the pinned, then the newest.
    pub fn new(notes: &[Loaded], cwd_area: Option<&str>, now: i64) -> Self {
        let mut sorted: Vec<&Loaded> = notes.iter().collect();
        sorted.sort_by(|a, b| {
            let here = |l: &Loaded| Some(l.note.area.as_str()) == cwd_area;
            (here(b), b.note.pinned, b.note.updated)
                .cmp(&(here(a), a.note.pinned, a.note.updated))
                .then_with(|| a.note.id.cmp(&b.note.id))
        });
        let rows = sorted
            .into_iter()
            .map(|l| NoteRow {
                id: l.note.id.clone(),
                pinned: l.note.pinned,
                flagged: l.note.flags.iter().any(|f| f == FLAG_INSTRUCTION),
                kind: l.note.kind.as_str(),
                area: l.note.area.clone(),
                head: l.note.text.lines().next().unwrap_or("").trim().to_owned(),
                text: l.note.text.clone(),
                refs: l.note.refs.clone(),
                age: age(l.note.updated, now),
                other: l.other,
                unused: false,
            })
            .collect();
        Self {
            rows,
            selected: 0,
            expanded: None,
            detail_scroll: Cell::new(0),
            note: None,
            confirm: None,
            deleting: Vec::new(),
            empty: NO_NOTES,
            draft: None,
            confirm_clean: false,
            strangers: 0,
            confirm_trust: None,
        }
    }

    /// The id of the selected note.
    pub fn selected_id(&self) -> Option<&str> {
        self.rows.get(self.selected).map(|r| r.id.as_str())
    }

    /// What a rebuilt panel keeps of this one.
    pub fn carry(&self) -> Carry {
        Carry {
            draft: self.draft.clone(),
            confirm: self.confirm.clone(),
            confirm_clean: self.confirm_clean,
            confirm_trust: self.confirm_trust.clone(),
        }
    }

    /// The notes whose delete has not been answered.
    pub fn deleting(&self) -> &[String] {
        &self.deleting
    }

    /// Puts a rebuilt panel back where it was: on the note `id` when it is
    /// still listed, else on the row at `index` (the neighbour of a deleted
    /// note), kept inside the list.
    /// Returns whether an open question about trusting was dropped because
    /// the notes it was asked about are no longer the ones listed.
    pub fn restore(
        &mut self,
        id: Option<&str>,
        index: usize,
        deleting: Vec<String>,
        carry: Carry,
    ) -> bool {
        self.selected = id
            .and_then(|id| self.rows.iter().position(|r| r.id == id))
            .unwrap_or_else(|| index.min(self.rows.len().saturating_sub(1)));
        self.deleting = deleting;
        self.draft = carry.draft;
        self.confirm_clean = carry.confirm_clean;
        // A question to trust is about the notes that were listed when it was
        // asked: if they are not the ones listed now, it is dropped.
        let stale = (carry.confirm_trust.as_ref())
            .is_some_and(|ask| ask.trusting && ask.shown != self.unused_set());
        self.confirm_trust = carry.confirm_trust.filter(|_| !stale);
        // A question about a note that is gone has nothing to ask.
        self.confirm = carry
            .confirm
            .filter(|id| self.rows.iter().any(|r| r.id == *id));
        stale
    }

    /// `(id, text)` of the notes listed as not used.
    fn unused_set(&self) -> Vec<(String, String)> {
        (self.rows.iter().filter(|r| r.unused))
            .map(|r| (r.id.clone(), r.text.clone()))
            .collect()
    }

    /// No delete is on its way any more (the thread failed as a whole).
    pub fn clear_deleting(&mut self) {
        self.deleting.clear();
    }

    /// The delete of `id` was answered with a failure: it can be asked again.
    pub fn forget_deleting(&mut self, id: &str) {
        self.deleting.retain(|d| d != id);
    }

    /// The question of a pending delete in at most `width` columns, naming
    /// the note by the head of its text.
    pub fn confirm_prompt(&self, width: usize) -> Option<String> {
        match &self.confirm_trust {
            Some(TrustAsk {
                trusting: true,
                shown,
            }) => {
                return Some(format!(
                    "trust {} from others? y trusts, n declines, any other key leaves it",
                    if shown.len() == 1 {
                        "this note".to_owned()
                    } else {
                        format!("these {} notes", shown.len())
                    }
                ));
            }
            Some(_) => {
                return Some(
                    "stop using notes from others? y stops, any other key keeps".to_owned(),
                );
            }
            None => {}
        }
        if self.confirm_clean {
            return Some("clean up duplicates and stale notes? y cleans, any key keeps".to_owned());
        }
        let id = self.confirm.as_deref()?;
        let row = self.rows.iter().find(|r| r.id == id)?;
        let (front, tail) = ("delete \"", "\"? y deletes, any key keeps");
        // The short id tells apart notes that start the same; it goes in only
        // when the head still has room, and the head is what gets cut.
        let short: String = row.id.chars().take(6).collect();
        let tag = format!("\" ({short})? y deletes, any key keeps");
        let room_with_tag = width.saturating_sub(front.width() + tag.width());
        let (tail, room) = if room_with_tag >= MIN_HEAD.min(row.head.width()) {
            (tag.as_str(), room_with_tag)
        } else {
            (tail, width.saturating_sub(front.width() + tail.width()))
        };
        Some(format!("{front}{}{tail}", cut(&row.head, room)))
    }

    /// Lists the notes from others that are not used, read-only, under the
    /// others.
    pub fn with_unused(mut self, notes: &[Loaded], now: i64) -> Self {
        let rows = Self::new(notes, None, now).rows;
        self.strangers = rows.len();
        self.rows.extend(rows.into_iter().map(|row| NoteRow {
            unused: true,
            ..row
        }));
        self
    }

    /// Says `empty` instead of `no notes yet` while the list has no row.
    pub fn with_empty(mut self, empty: &'static str) -> Self {
        self.empty = empty;
        self
    }

    /// Whether a note shows its text under its row.
    pub fn is_expanded(&self) -> bool {
        self.expanded.is_some()
    }

    /// Pasted text goes into the editor, when it is open.
    pub fn paste(&mut self, text: &str) {
        if let Some(draft) = self.draft.as_mut() {
            draft.paste(text);
            self.note = None;
        }
    }

    /// The note being written, while the editor is open.
    pub fn draft(&self) -> Option<&Composer> {
        self.draft.as_ref()
    }

    pub fn rows(&self) -> &[NoteRow] {
        &self.rows
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    /// A one-key note (the last key could not act), shown instead of the keys.
    pub fn note(&self) -> Option<&'static str> {
        self.note
    }

    pub fn title(&self) -> String {
        if self.draft.is_some() {
            return "New note · Enter saves · Esc cancels".to_owned();
        }
        match self.rows.len() {
            0 => "Project memory".to_owned(),
            1 => "Project memory · 1 note".to_owned(),
            n => format!("Project memory · {n} notes"),
        }
    }

    /// Row `i` in at most `width` columns: marks (`★` pinned, `⚑`
    /// instruction-like), kind, area, the head of the text and, from 60
    /// columns, the age and where it was made.
    pub fn row_text(&self, i: usize, width: usize) -> String {
        let Some(row) = self.rows.get(i) else {
            return String::new();
        };
        let marks = format!(
            "{}{} ",
            if row.pinned { '★' } else { ' ' },
            if row.flagged { '⚑' } else { ' ' }
        );
        let front = format!("{marks}{} · {}  ", row.kind, row.area);
        let tail = if width >= NARROW {
            format!(
                "  ({}, {})",
                row.age,
                match (row.unused, row.other) {
                    (true, _) => UNUSED,
                    (_, true) => OTHER,
                    _ => MACHINE,
                }
            )
        } else {
            String::new()
        };
        let room = width.saturating_sub(front.width() + tail.width());
        let line = format!("{front}{}{tail}", cut(&row.head, room));
        let mut used = 0;
        line.chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0);
                used <= width
            })
            .collect()
    }

    /// The lines of the list at `width` columns, each with whether it is the
    /// selected row. The expanded note adds its text and refs below its row.
    pub fn body(&self, width: usize) -> Vec<(String, bool)> {
        if self.rows.is_empty() {
            return vec![(self.empty.to_owned(), false)];
        }
        let mut lines = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            lines.push((self.row_text(i, width), i == self.selected));
            if self.expanded == Some(i) {
                let room = width.saturating_sub(2).max(1);
                let mut detail: Vec<String> = row
                    .text
                    .lines()
                    .flat_map(|line| wrap_words(line, room))
                    .collect();
                if !row.refs.is_empty() {
                    detail.extend(wrap_words(&format!("refs: {}", row.refs.join(", ")), room));
                }
                let skip = self.detail_scroll.get().min(detail.len().saturating_sub(1));
                self.detail_scroll.set(skip);
                lines.extend(
                    detail
                        .into_iter()
                        .skip(skip)
                        .map(|d| (format!("  {d}"), false)),
                );
            }
        }
        lines
    }

    /// The body line of the selected row at `width` columns.
    pub fn selected_line(&self, width: usize) -> usize {
        self.body(width)
            .iter()
            .position(|(_, selected)| *selected)
            .unwrap_or(0)
    }

    /// A key on the panel.
    pub fn on_key(&mut self, key: &KeyEvent) -> MemoryKey {
        self.note = None;
        if self.draft.is_some() {
            return self.on_draft_key(key);
        }
        if self.confirm_clean {
            self.confirm_clean = false;
            let yes =
                key.code == KeyCode::Char('y') && !key.modifiers.contains(KeyModifiers::CONTROL);
            return if yes {
                MemoryKey::Cleanup
            } else {
                MemoryKey::CleanupDeclined
            };
        }
        if let Some(TrustAsk { trusting, shown }) = self.confirm_trust.take() {
            let plain = !key.modifiers.contains(KeyModifiers::CONTROL);
            return match key.code {
                KeyCode::Char('y') if plain => MemoryKey::Trust {
                    answer: trusting,
                    ids: shown.into_iter().map(|(id, _)| id).collect(),
                },
                KeyCode::Char('n') if plain && trusting => MemoryKey::Trust {
                    answer: false,
                    ids: Vec::new(),
                },
                _ => MemoryKey::TrustKept,
            };
        }
        if let Some(id) = self.confirm.take() {
            // Only a plain `y` deletes; anything else, even Esc, keeps the
            // note and does nothing more.
            let yes =
                key.code == KeyCode::Char('y') && !key.modifiers.contains(KeyModifiers::CONTROL);
            if !yes {
                return MemoryKey::Kept;
            }
            self.deleting.push(id.clone());
            return MemoryKey::Delete(id);
        }
        match key.code {
            KeyCode::Esc => return MemoryKey::Close,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.note = Some(CLOSE_FIRST);
            }
            KeyCode::Up | KeyCode::Char('k') => self.go(self.selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.go(self.selected + 1),
            KeyCode::PageDown if self.expanded.is_some() => {
                self.detail_scroll.set(self.detail_scroll.get() + PAGE);
            }
            KeyCode::PageUp if self.expanded.is_some() => {
                self.detail_scroll
                    .set(self.detail_scroll.get().saturating_sub(PAGE));
            }
            KeyCode::Enter if !self.rows.is_empty() => {
                self.detail_scroll.set(0);
                self.expanded = match self.expanded {
                    Some(_) => None,
                    None => Some(self.selected),
                };
            }
            KeyCode::Char('c') => self.draft = Some(Composer::with_cap(DRAFT_CAP)),
            KeyCode::Char('x') => self.confirm_clean = true,
            KeyCode::Char('t') if self.strangers > 0 => {
                self.confirm_trust = Some(TrustAsk {
                    trusting: true,
                    shown: self.unused_set(),
                });
            }
            KeyCode::Char('t') if self.rows.iter().any(|r| r.other) => {
                self.confirm_trust = Some(TrustAsk {
                    trusting: false,
                    shown: Vec::new(),
                });
            }
            KeyCode::Char('t') => self.note = Some(NO_OTHERS),
            KeyCode::Char('p' | 'd')
                if self
                    .rows
                    .get(self.selected)
                    .is_some_and(|r| r.other || r.unused) =>
            {
                self.note = Some(OTHERS_NOTE);
            }
            KeyCode::Char('p') => match self.rows.get(self.selected) {
                Some(row) => {
                    return MemoryKey::Pin {
                        id: row.id.clone(),
                        pinned: !row.pinned,
                    };
                }
                None => self.note = Some(NOTHING_SELECTED),
            },
            KeyCode::Char('d') => match self.rows.get(self.selected) {
                Some(row) if self.deleting.contains(&row.id) => self.note = Some(ALREADY_DELETING),
                Some(row) => {
                    self.confirm = Some(row.id.clone());
                }
                None => self.note = Some(NOTHING_TO_DELETE),
            },
            _ => {}
        }
        MemoryKey::Handled
    }

    /// A key in the editor: letters are text, Enter creates, Esc drops.
    fn on_draft_key(&mut self, key: &KeyEvent) -> MemoryKey {
        let Some(draft) = self.draft.as_mut() else {
            return MemoryKey::Handled;
        };
        // AltGr arrives as Ctrl+Alt: that is a typed character, not a chord.
        let mods = key.modifiers;
        let plain = mods.contains(KeyModifiers::CONTROL) == mods.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Esc => {
                self.draft = None;
                return MemoryKey::Dropped;
            }
            KeyCode::Enter if draft.text().trim().is_empty() => self.note = Some(EMPTY_NOTE),
            KeyCode::Enter => {
                let text = draft.take();
                self.draft = None;
                return MemoryKey::Create(text);
            }
            KeyCode::Char('c') if mods.contains(KeyModifiers::CONTROL) && !plain => {
                self.note = Some(CLOSE_FIRST);
            }
            KeyCode::Char(c) if plain => draft.insert(c),
            KeyCode::Backspace => draft.backspace(),
            KeyCode::Delete => draft.delete(),
            KeyCode::Left => draft.left(),
            KeyCode::Right => draft.right(),
            KeyCode::Home => draft.home(),
            KeyCode::End => draft.end(),
            _ => {}
        }
        MemoryKey::Handled
    }

    /// Moves the selection (kept inside the list) and folds the open note.
    fn go(&mut self, to: usize) {
        let to = to.min(self.rows.len().saturating_sub(1));
        if to != self.selected {
            self.expanded = None;
            self.detail_scroll.set(0);
        }
        self.selected = to;
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod width_golden {
    //! Golden output of the width-aware `cut` in this file, before it was shared.
    use super::*;

    const CASES: &[(&str, usize, &str)] = &[
        ("hello world", 0, ""),
        ("hello world", 1, "…"),
        ("hello world", 2, "h…"),
        ("hello world", 3, "he…"),
        ("hello world", 5, "hell…"),
        ("hello world", 7, "hello …"),
        ("hello world", 20, "hello world"),
        ("日本語テキスト", 0, ""),
        ("日本語テキスト", 1, "…"),
        ("日本語テキスト", 2, "…"),
        ("日本語テキスト", 3, "日…"),
        ("日本語テキスト", 5, "日本…"),
        ("日本語テキスト", 7, "日本語…"),
        ("日本語テキスト", 20, "日本語テキスト"),
        ("a日本b", 0, ""),
        ("a日本b", 1, "…"),
        ("a日本b", 2, "a…"),
        ("a日本b", 3, "a…"),
        ("a日本b", 5, "a日…"),
        ("a日本b", 7, "a日本b"),
        ("a日本b", 20, "a日本b"),
        ("abcde", 0, ""),
        ("abcde", 1, "…"),
        ("abcde", 2, "a…"),
        ("abcde", 3, "ab…"),
        ("abcde", 5, "abcde"),
        ("abcde", 7, "abcde"),
        ("abcde", 20, "abcde"),
        ("👨\u{200d}👩\u{200d}👧 x", 0, ""),
        ("👨\u{200d}👩\u{200d}👧 x", 1, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 2, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 3, "👨\u{200d}…"),
        ("👨\u{200d}👩\u{200d}👧 x", 5, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 7, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 20, "👨\u{200d}👩\u{200d}👧 x"),
        ("❤\u{fe0f} ab", 0, ""),
        ("❤\u{fe0f} ab", 1, "…"),
        ("❤\u{fe0f} ab", 2, "❤\u{fe0f}…"),
        ("❤\u{fe0f} ab", 3, "❤\u{fe0f} …"),
        ("❤\u{fe0f} ab", 5, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 7, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 20, "❤\u{fe0f} ab"),
        ("e\u{301}cole", 0, ""),
        ("e\u{301}cole", 1, "…"),
        ("e\u{301}cole", 2, "e\u{301}…"),
        ("e\u{301}cole", 3, "e\u{301}c…"),
        ("e\u{301}cole", 5, "e\u{301}cole"),
        ("e\u{301}cole", 7, "e\u{301}cole"),
        ("e\u{301}cole", 20, "e\u{301}cole"),
        ("a\u{1}b\tc", 0, ""),
        ("a\u{1}b\tc", 1, "…"),
        ("a\u{1}b\tc", 2, "a\u{1}…"),
        ("a\u{1}b\tc", 3, "a\u{1}b\t…"),
        ("a\u{1}b\tc", 5, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 7, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 20, "a\u{1}b\tc"),
    ];

    #[test]
    fn output_is_pinned() {
        for (text, room, want) in CASES {
            assert_eq!(cut(text, *room), *want, "{text:?} in {room}");
        }
    }
}
