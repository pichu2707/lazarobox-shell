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

/// The keys line (40 columns, so nothing is cut on the narrowest pane).
const HINT: &str = "↑↓ · Enter open · p pin · d delete · Esc";
/// The keys line while a note is expanded.
const HINT_OPEN: &str = "↑↓ · PgUp/PgDn · p pin · d delete · Esc";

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
        let window = usize::from(area.height.saturating_sub(2));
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
        let prompt = view.confirm_prompt(usize::from(area.width));
        let (keys, style) = match (prompt.as_deref(), view.note()) {
            (Some(ask), _) => (ask, base.fg(theme.warning_orange)),
            (None, Some(note)) => (note, base.fg(theme.warning_orange)),
            (None, None) if view.is_expanded() => (HINT_OPEN, base.fg(theme.text_muted)),
            (None, None) => (HINT, base.fg(theme.text_muted)),
        };
        put(buf, area.height.saturating_sub(1).max(1), keys, style);
    }
}
