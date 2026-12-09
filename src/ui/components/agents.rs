//! The popup of `Ctrl+Space A` and `/agents`: one line per agent of every tab,
//! cut by [`fit_line`] to the width of the panel.

use std::time::Instant;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    widgets::{Block, Borders, Clear, Widget},
};

use crate::core::ai::agents::{AgentRow, POPUP_MAX_WIDTH, ask_fits, ask_room, fit_line};
use crate::ui::theme::LazaroboxTheme;

const MAX_WIDTH: u16 = POPUP_MAX_WIDTH;
const EMPTY: &str = "No agents yet. Esc closes this panel";
const HINT: &str = "Up/Down or j/k select · Enter go there · Esc close";
const HINT_ANSWER: &str = "Up/Down select · y approve · n deny · Enter go there · Esc close";
const HINT_FULL: &str = "Up/Down select · Enter go there: answer in its chat · Esc close";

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
        let chosen = self.selected.and_then(|at| self.rows.get(at));
        let ask_line = chosen.and_then(|row| row.summary.as_deref());
        let lines = u16::try_from(self.rows.len().max(1) + usize::from(ask_line.is_some()))
            .unwrap_or(u16::MAX);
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
        // The ask line takes a line under the selected row when there is room.
        let room_for_ask = ask_room(area.width, area.height, self.rows.len()).is_some();
        let extra = usize::from(ask_line.is_some() && room_for_ask);
        let selected = self.selected.unwrap_or(0);
        let rows_room = body - extra;
        let first = (selected + 1).saturating_sub(rows_room);
        for (y, (index, row)) in
            (inner.y..).zip(self.rows.iter().enumerate().skip(first).take(rows_room))
        {
            let selected_row = Some(index) == self.selected;
            let style = match selected_row {
                true => base.add_modifier(Modifier::REVERSED),
                false => base,
            };
            // Rows under the selected one move down by the ask line.
            let shift = u16::from(extra == 1 && self.selected.is_some_and(|at| index > at));
            let line = fit_line(row, self.now, room);
            buf.set_stringn(inner.x, y + shift, format!("{line:<room$}"), room, style);
            if let Some(ask) = ask_line.filter(|_| selected_row && extra == 1) {
                let text = format!("  {ask}");
                buf.set_stringn(inner.x, y + 1, text, room, base.fg(theme.text_muted));
            }
        }
        if hint == 1 {
            let y = inner.y + inner.height - 1;
            let whole =
                ask_line.is_some_and(|ask| ask_fits(area.width, area.height, self.rows.len(), ask));
            let text = match chosen.and_then(|row| row.snap.ask) {
                Some(ask) if ask.full_view || !whole => HINT_FULL,
                Some(_) => HINT_ANSWER,
                None => HINT,
            };
            buf.set_stringn(inner.x, y, text, room, base.fg(theme.text_muted));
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
            agents::{AgentKey, AgentRow, AgentSnap, AgentState, AskRef},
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
                task: None,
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

    fn asking(full_view: bool) -> Vec<AgentRow> {
        let mut rows = rows(Instant::now());
        let row = &mut rows[0];
        row.snap.state = AgentState::Waiting;
        row.snap.ask = Some(AskRef { id: 5, full_view });
        row.summary = Some("run in pane 1 (~/dev) \u{b7} cargo test".to_owned());
        rows
    }

    #[test]
    fn ask_line_under_selected_waiting() {
        let shown = drawn(&asking(false), Some(0), (80, 24));
        let lines: Vec<&str> = shown.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("[!]") || l.contains("waiting"));
        let at = at.expect("the waiting row");
        assert!(lines[at + 1].contains("cargo test"), "{shown}");
        assert!(shown.contains("y approve"), "{shown}");
        insta::assert_snapshot!(shown);
        // Not selected: no ask line.
        let other = drawn(&asking(false), Some(1), (80, 24));
        assert!(!other.contains("cargo test"), "{other}");
        assert!(!other.contains("y approve"), "{other}");
    }

    #[test]
    fn no_yn_hint_for_full_view() {
        let shown = drawn(&asking(true), Some(0), (80, 24));
        assert!(shown.contains("cargo test"), "{shown}");
        assert!(!shown.contains("y approve"), "{shown}");
        assert!(shown.contains("answer in its chat"), "{shown}");
        insta::assert_snapshot!(shown);
    }

    #[test]
    fn y_approve_is_never_hinted_when_the_ask_line_is_not_shown() {
        for height in [2, 3, 4] {
            let shown = drawn(&asking(false), Some(0), (80, height));
            assert!(!shown.contains("y approve"), "{height}:\n{shown}");
        }
        let mut long = asking(false);
        long[0].summary = Some("x".repeat(90));
        let shown = drawn(&long, Some(0), (80, 24));
        assert!(!shown.contains("y approve"), "{shown}");
        assert!(shown.contains("answer in its chat"), "{shown}");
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
                task: None,
            })
            .collect();
        let shown = drawn(&many, Some(19), (80, 6));
        assert!(shown.contains("t20 "), "{shown}");
    }
}
