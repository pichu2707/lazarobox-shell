//! The `/applied` view drawn over a chat pane: the batches applied without
//! review, newest first, or the document of one. Read-only: the last row
//! names the keys, and none of them approves anything.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
};

use super::{ChatView, fill};
use crate::core::ai::chat::applied::AppliedView;
use crate::ui::components::review::style_of;

const LIST_KEYS: &str = "↑↓ pick · Enter open · Esc close";
const DOC_KEYS: &str = "↑↓ PgUp PgDn scroll · Esc back · read-only";

impl ChatView<'_> {
    /// Draws the view over `area`: a header, the body and the keys row.
    pub(super) fn render_applied(&self, view: &AppliedView, area: Rect, buf: &mut Buffer) {
        let theme = self.theme;
        let base = Style::default().bg(theme.bg_base);
        fill(buf, area, base);
        let width = usize::from(area.width);
        let put = |buf: &mut Buffer, y: usize, text: &str, style: Style| {
            if let Ok(y) = u16::try_from(y)
                && y < area.height
            {
                buf.set_stringn(area.x, area.y + y, text, width, style);
            }
        };
        let rows = usize::from(area.height);
        let head = base.fg(theme.primary_cyan).add_modifier(Modifier::BOLD);
        let last = rows.saturating_sub(1);
        if let Some(doc) = view.doc() {
            let counts = doc.review().counts();
            put(
                buf,
                0,
                &format!("applied without review · {counts} · read-only"),
                head,
            );
            for (n, row) in doc.visible(rows).iter().enumerate() {
                if row.fits(width) {
                    put(
                        buf,
                        n + 1,
                        row.text_for_review_renderer_only(),
                        style_of(row.kind, theme),
                    );
                }
            }
            put(buf, last, DOC_KEYS, base.fg(theme.text_muted));
            return;
        }
        put(buf, 0, "applied without review · newest first", head);
        let lines: Vec<&str> = self.chat.applied_lines().collect();
        let body = rows.saturating_sub(2).max(1);
        let from = (view.selected() + 1).saturating_sub(body);
        for (n, line) in lines.iter().enumerate().skip(from).take(body) {
            let picked = n == view.selected();
            let style = if picked {
                base.fg(theme.bg_base).bg(theme.primary_cyan)
            } else {
                base
            };
            put(buf, n - from + 1, line, style);
        }
        put(buf, last, LIST_KEYS, base.fg(theme.text_muted));
    }
}
