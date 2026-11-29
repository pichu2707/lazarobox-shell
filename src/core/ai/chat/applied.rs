//! `/applied` (chat-write-grant D13): the read-only view over the batches
//! applied without review in this conversation. A list, newest first, and the
//! document of the one picked. It has no gate and no answer: every key that
//! would approve gives a notice, and nothing here reaches the model or the
//! disk. Memory only, dropped with the conversation.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    ChatState,
    review_view::{Move, ReviewView},
};

/// What `/applied` says when nothing was applied without review.
pub const NONE_APPLIED: &str = "no batch was applied without review in this conversation";
/// The notice of a key that would approve or write.
pub const READ_ONLY: &str = "applied batches are read-only: Esc goes back";
/// How many applied batches are kept; the oldest go first.
pub const MAX_APPLIED: usize = 50;
/// The line said once when the first batch is dropped for the cap.
pub const APPLIED_CAPPED: &str =
    "only the last 50 batches applied without review are kept for /applied";
/// The notice for `/applied` followed by text.
pub const NO_ARGUMENTS: &str = "/applied takes no arguments";

/// The open `/applied` view: the list, or the document of one batch.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct AppliedView {
    /// The row of the list, newest first (0 is the last applied).
    selected: usize,
    doc: Option<ReviewView>,
}

/// What a key did to the view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AppliedKey {
    Handled,
    Close,
    /// A key that would approve or write: it only says so.
    ReadOnly,
}

impl AppliedView {
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The document being read, when one is open.
    pub fn doc(&self) -> Option<&ReviewView> {
        self.doc.as_ref()
    }

    pub(crate) fn fit(&mut self, size: (usize, usize)) {
        if let Some(doc) = self.doc.as_mut() {
            doc.fit(size);
        }
    }
}

impl ChatState {
    pub fn applied_view(&self) -> Option<&AppliedView> {
        self.applied_view.as_ref()
    }

    /// The chat lines of the applied batches, newest first.
    pub fn applied_lines(&self) -> impl Iterator<Item = &str> {
        self.applied.iter().rev().map(|a| a.line.as_str())
    }

    /// Opens the list. False (and nothing opens) when nothing was applied.
    pub fn open_applied(&mut self) -> bool {
        let any = !self.applied.is_empty();
        if any {
            self.applied_view = Some(AppliedView::default());
        }
        any
    }

    pub fn close_applied(&mut self) {
        self.applied_view = None;
    }

    pub fn fit_applied(&mut self, size: (usize, usize)) {
        if let Some(view) = self.applied_view.as_mut() {
            view.fit(size);
        }
    }

    /// A key while the view is open, in a pane of `size` (columns, rows).
    pub fn applied_key(&mut self, key: &KeyEvent, size: (usize, usize)) -> AppliedKey {
        let count = self.applied.len();
        let Some(view) = self.applied_view.as_mut() else {
            return AppliedKey::Handled;
        };
        let plain = key.modifiers == KeyModifiers::NONE;
        match (&mut view.doc, key.code) {
            (None, KeyCode::Esc) if plain => return AppliedKey::Close,
            (Some(_), KeyCode::Esc) if plain => view.doc = None,
            (None, KeyCode::Up | KeyCode::Char('k')) if plain => {
                view.selected = view.selected.saturating_sub(1);
            }
            (None, KeyCode::Down | KeyCode::Char('j')) if plain => {
                view.selected = (view.selected + 1).min(count.saturating_sub(1));
            }
            (None, KeyCode::Enter) if plain => {
                let kept = count
                    .checked_sub(view.selected + 1)
                    .and_then(|at| self.applied.get(at));
                view.doc = kept.map(|kept| {
                    let mut doc = ReviewView::new(kept.review.clone(), size);
                    doc.fit(size);
                    doc
                });
            }
            (Some(doc), code) if plain => {
                let by = match code {
                    KeyCode::Up | KeyCode::Char('k') => Move::Up,
                    KeyCode::Down | KeyCode::Char('j') => Move::Down,
                    KeyCode::PageUp => Move::PageUp,
                    KeyCode::PageDown => Move::PageDown,
                    KeyCode::Home => Move::Top,
                    KeyCode::End => Move::Bottom,
                    _ => return AppliedKey::ReadOnly,
                };
                doc.scroll(by, size);
            }
            _ => return AppliedKey::ReadOnly,
        }
        AppliedKey::Handled
    }
}
