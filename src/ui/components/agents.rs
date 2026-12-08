//! The popup of `Ctrl+Space A` and `/agents`: one line per agent of every tab,
//! cut by [`fit_line`] to the width of the panel.

use std::time::Instant;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use crate::core::ai::agents::{AgentRow, fit_line};
use crate::ui::theme::LazaroboxTheme;

const MAX_WIDTH: u16 = 160;
const EMPTY: &str = "No agents yet. Esc closes this panel";
const HINT: &str = "Up/Down or j/k select · Enter go there · Esc close";

pub struct AgentsPopup<'a> {
    rows: &'a [AgentRow],
    selected: Option<usize>,
    now: Instant,
    theme: &'a LazaroboxTheme,
}

impl<'a> AgentsPopup<'a> {
    pub fn new(
        rows: &'a [AgentRow],
        selected: Option<usize>,
        now: Instant,
        theme: &'a LazaroboxTheme,
    ) -> Self {
        Self {
            rows,
            selected,
            now,
            theme,
        }
    }
}

impl Widget for AgentsPopup<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let lines = u16::try_from(self.rows.len().max(1)).unwrap_or(u16::MAX);
        let (width, height) = (
            area.width.min(MAX_WIDTH),
            area.height.min(lines.saturating_add(3)),
        );
        if width < 3 || height < 3 {
            return;
        }
        let popup = Rect::new(
            area.x + (area.width - width) / 2,
            area.y + (area.height - height) / 2,
            width,
            height,
        );
        let theme = self.theme;
        let base = Style::default().bg(theme.bg_base);
        Clear.render(popup, buf);
        let block = Block::default()
            .borders(Borders::ALL)
            .title(" Agents ")
            .style(base)
            .border_style(base.fg(theme.info_blue));
        let inner = block.inner(popup);
        block.render(popup, buf);
        let room = usize::from(inner.width);
        let hint = u16::from(inner.height > 1);
        let body = usize::from(inner.height - hint);
        if self.rows.is_empty() {
            buf.set_stringn(inner.x, inner.y, EMPTY, room, base);
        }
        let selected = self.selected.unwrap_or(0);
        let first = (selected + 1).saturating_sub(body);
        for (y, (index, row)) in
            (inner.y..).zip(self.rows.iter().enumerate().skip(first).take(body))
        {
            let style = match Some(index) == self.selected {
                true => base.add_modifier(Modifier::REVERSED),
                false => base,
            };
            let line = fit_line(row, self.now, room);
            buf.set_stringn(inner.x, y, format!("{line:<room$}"), room, style);
        }
        if hint == 1 {
            let y = inner.y + inner.height - 1;
            buf.set_stringn(inner.x, y, HINT, room, base.fg(theme.text_muted));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};

    use super::*;
    use crate::core::{
        ai::{
            agents::{AgentKey, AgentRow, AgentSnap, AgentState},
            orchestra::{RunId, WorkerId, WorkerKey},
        },
        layout::PaneId,
    };
    use crate::ui::theme::LazaroboxTheme;

    const FOLDER: &str = "/home/someone/projects/a-rather-long-folder-name/with/many/levels/inside";

    fn snap(key: AgentKey, state: AgentState) -> AgentSnap {
        AgentSnap {
            key,
            state,
            engine: "ollama".to_owned(),
            model: Some("llama3.1:70b-instruct-q4_K_M".to_owned()),
            ended_after: None,
            ask: None,
        }
    }

    fn rows(since: Instant) -> Vec<AgentRow> {
        let worker = WorkerKey {
            run: RunId(7),
            worker: WorkerId(2),
        };
        let chat = AgentKey::Chat(PaneId::for_test(2));
        let states = [
            (chat, 0, AgentState::Waiting),
            (
                AgentKey::Worker(PaneId::for_test(2), worker),
                0,
                AgentState::Working,
            ),
            (AgentKey::Chat(PaneId::for_test(4)), 1, AgentState::Idle),
        ];
        states
            .into_iter()
            .map(|(key, tab, state)| AgentRow {
                snap: snap(key, state),
                tab,
                folder: Some(FOLDER.to_owned()),
                since: Some(since),
                summary: None,
            })
            .collect()
    }

    fn drawn(rows: &[AgentRow], selected: Option<usize>, (width, height): (u16, u16)) -> String {
        let base = Instant::now();
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let theme = LazaroboxTheme::default();
        let now = base + Duration::from_secs(75);
        let rows: Vec<AgentRow> = rows
            .iter()
            .cloned()
            .map(|mut row| {
                row.since = row.since.map(|_| base);
                row
            })
            .collect();
        AgentsPopup::new(&rows, selected, now, &theme).render(area, &mut buf);
        (0..height)
            .map(|y| {
                let line: String = (0..width).map(|x| buf[(x, y)].symbol()).collect();
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn agents_80x24() {
        let rows = rows(Instant::now());
        let shown = drawn(&rows, Some(1), (80, 24));
        assert!(shown.lines().all(|l| l.chars().count() <= 80), "{shown}");
        insta::assert_snapshot!(shown);
    }

    #[test]
    fn agents_140x30() {
        let rows = rows(Instant::now());
        let shown = drawn(&rows, Some(0), (140, 30));
        assert!(shown.contains(FOLDER), "nothing is cut:\n{shown}");
        insta::assert_snapshot!(shown);
    }

    #[test]
    fn agents_empty() {
        let shown = drawn(&[], None, (80, 24));
        assert!(shown.contains("No agents"), "{shown}");
        assert!(shown.contains("Esc"), "{shown}");
        insta::assert_snapshot!(shown);
    }

    #[test]
    fn agents_tiny_1x1_to_10x2_no_panic() {
        let full = rows(Instant::now());
        for width in 1..=10 {
            for height in 1..=2 {
                drawn(&full, Some(0), (width, height));
                drawn(&[], None, (width, height));
            }
        }
    }

    #[test]
    fn the_selected_row_stays_in_view_on_a_short_terminal() {
        let many: Vec<AgentRow> = (0..20)
            .map(|n| AgentRow {
                snap: snap(AgentKey::Chat(PaneId::for_test(n + 2)), AgentState::Idle),
                tab: usize::try_from(n).unwrap(),
                folder: None,
                since: None,
                summary: None,
            })
            .collect();
        let shown = drawn(&many, Some(19), (80, 6));
        assert!(shown.contains("t20 "), "{shown}");
    }
}
