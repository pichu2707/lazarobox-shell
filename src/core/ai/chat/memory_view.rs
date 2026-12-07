//! The `/memory` panel state of a chat pane (chat-memory-local, S2a): the
//! notes of the project as rows, the selection and one expanded note. Pure:
//! the pane draws it.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{cost_view::CLOSE_FIRST, wrap::wrap_words};
use crate::core::ai::memory::local::{
    screen::{FLAG_INSTRUCTION, Loaded},
    why::age,
};

/// Shown on an empty store.
pub const NO_NOTES: &str = "no notes yet";
/// What `p` says with no note to act on.
pub const NOTHING_SELECTED: &str = "no note to pin";
/// Below this many columns a row drops its age and machine.
const NARROW: usize = 60;
/// Every note the panel lists was made on this machine and kept by the
/// ledger: the load drops the others.
const MACHINE: &str = "this machine";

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
}

/// What a key asks of the app.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum MemoryKey {
    Handled,
    Close,
    /// Pin the note with this id.
    Pin(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MemoryView {
    rows: Vec<NoteRow>,
    selected: usize,
    expanded: Option<usize>,
    note: Option<&'static str>,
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
            })
            .collect();
        Self {
            rows,
            selected: 0,
            expanded: None,
            note: None,
        }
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
            format!("  ({}, {MACHINE})", row.age)
        } else {
            String::new()
        };
        let room = width.saturating_sub(front.chars().count() + tail.chars().count());
        let head = if row.head.chars().count() > room {
            let kept: String = row.head.chars().take(room.saturating_sub(1)).collect();
            if room == 0 {
                kept
            } else {
                format!("{kept}…")
            }
        } else {
            row.head.clone()
        };
        format!("{front}{head}{tail}").chars().take(width).collect()
    }

    /// The lines of the list at `width` columns, each with whether it is the
    /// selected row. The expanded note adds its text and refs below its row.
    pub fn body(&self, width: usize) -> Vec<(String, bool)> {
        if self.rows.is_empty() {
            return vec![(NO_NOTES.to_owned(), false)];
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
                lines.extend(detail.into_iter().map(|d| (format!("  {d}"), false)));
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
        match key.code {
            KeyCode::Esc => return MemoryKey::Close,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.note = Some(CLOSE_FIRST);
            }
            KeyCode::Up | KeyCode::Char('k') => self.go(self.selected.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.go(self.selected + 1),
            KeyCode::Enter if !self.rows.is_empty() => {
                self.expanded = match self.expanded {
                    Some(_) => None,
                    None => Some(self.selected),
                };
            }
            KeyCode::Char('p') => match self.rows.get(self.selected) {
                Some(row) => return MemoryKey::Pin(row.id.clone()),
                None => self.note = Some(NOTHING_SELECTED),
            },
            _ => {}
        }
        MemoryKey::Handled
    }

    /// Moves the selection (kept inside the list) and folds the open note.
    fn go(&mut self, to: usize) {
        let to = to.min(self.rows.len().saturating_sub(1));
        if to != self.selected {
            self.expanded = None;
        }
        self.selected = to;
    }
}

#[cfg(test)]
mod tests;
