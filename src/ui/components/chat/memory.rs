//! The `/memory` panel drawn over a chat pane: a title, the notes of the
//! project (the selected one in cyan, its text under it when expanded) and a
//! last row with the keys. Rows are clipped to the pane, never wrapped.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};

use super::{ChatView, fill};
use crate::core::ai::chat::memory_view::MemoryView;

/// The keys line, in full from `WIDE` columns.
const HINT: &str = "↑↓ · Enter open · p pin · c new · d delete · x clean · Esc";
/// The keys line while a note is expanded.
const HINT_OPEN: &str = "↑↓ · PgUp/PgDn · p pin · c new · d delete · x clean · Esc";
/// The keys line of 40 columns, so nothing is cut on the narrowest pane.
const HINT_NARROW: &str = "p pin · c new · d del · x clean · Esc";
/// The keys line of 40 columns while a note is expanded.
const HINT_OPEN_NARROW: &str = "↑↓ · PgUp/PgDn · p pin · d delete · Esc";
/// From this many columns the full keys line fits.
const WIDE: usize = 57;

impl ChatView<'_> {
    /// Draws the memory panel over `area`.
    pub(super) fn render_memory_panel(&self, view: &MemoryView, area: Rect, buf: &mut Buffer) {
        let theme = self.theme;
        let base = Style::default().bg(theme.bg_base);
        fill(buf, area, base);
        let put = |buf: &mut Buffer, y: u16, text: &str, style: Style| {
            if y < area.height {
                buf.set_stringn(area.x, area.y + y, text, usize::from(area.width), style);
            }
        };
        put(
            buf,
            0,
            &view.title(),
            base.fg(theme.primary_cyan).add_modifier(Modifier::BOLD),
        );
        // Row 0 is the title and the last row the keys; the rows between are
        // the window on the list, centred on the selected note.
        // While editing, a message takes the row above the editor when there is
        // one to spare (title, a list row, the message, the editor).
        let message = view.draft().and(view.note()).filter(|_| area.height >= 4);
        let window = usize::from(area.height.saturating_sub(2 + u16::from(message.is_some())));
        let lines = view.body(usize::from(area.width));
        // An expanded note starts at the top, so its text is what is read.
        let at = view.selected_line(usize::from(area.width));
        let from = if view.is_expanded() {
            at
        } else {
            at.saturating_sub(window / 2)
                .min(lines.len().saturating_sub(window))
        };
        for (n, (line, selected)) in lines.iter().skip(from).take(window).enumerate() {
            let style = if *selected {
                base.fg(theme.primary_cyan)
            } else {
                base
            };
            put(buf, 1 + u16::try_from(n).unwrap_or(0), line, style);
        }
        let last = area.height.saturating_sub(1).max(1);
        if let Some(draft) = view.draft() {
            // What the last key could not do shows just above the editor.
            if let Some(note) = message {
                put(
                    buf,
                    last.saturating_sub(1),
                    note,
                    base.fg(theme.warning_orange),
                );
            }
            let room = usize::from(area.width).saturating_sub(2);
            let (shown, col) = draft.window(room);
            put(
                buf,
                last,
                &format!("> {shown}"),
                base.fg(theme.primary_cyan),
            );
            let at = u16::try_from(2 + col).unwrap_or(u16::MAX);
            if at < area.width && last < area.height {
                buf[(area.x + at, area.y + last)].set_style(base.add_modifier(Modifier::REVERSED));
            }
            return;
        }
        let wide = usize::from(area.width) >= WIDE;
        let prompt = view.confirm_prompt(usize::from(area.width));
        let (keys, style) = match (prompt.as_deref(), view.note()) {
            (Some(ask), _) => (ask, base.fg(theme.warning_orange)),
            (None, Some(note)) => (note, base.fg(theme.warning_orange)),
            (None, None) => (
                match (view.is_expanded(), wide) {
                    (true, true) => HINT_OPEN,
                    (true, false) => HINT_OPEN_NARROW,
                    (false, true) => HINT,
                    (false, false) => HINT_NARROW,
                },
                base.fg(theme.text_muted),
            ),
        };
        put(buf, last, keys, style);
    }
}
