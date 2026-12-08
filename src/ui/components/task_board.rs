//! The supervise screen of the task board (task-board S1b): the task column on
//! the left, the grid of agent tiles on the right, the totals at the bottom.
//! It covers the tab body; nothing here writes anything.

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Clear, Widget},
};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::{
    app::{App, Board, PaneView},
    core::{
        ai::agents::AgentKey,
        ai::chat::wrap::text_width,
        tasks::{
            TaskState,
            tiles::{self, Chip, Pager, Tile, Totals},
        },
    },
    ui::theme::LazaroboxTheme,
};

const KEYS: &str = "n new · r ren · m move · d del · s wt · Esc close";
const NO_TASKS: &str = "no tasks · n creates one";
const NO_AGENTS: &str = "no agents";
const TOO_SMALL: &str = "too small for the tiles";
const LOADING: &str = "reading tasks…";
/// The task column's second line for a task nothing runs for.
const NO_AGENT: &str = "  no live agent";

pub struct TaskBoard<'a> {
    app: &'a App,
    board: &'a Board,
    theme: &'a LazaroboxTheme,
}

impl<'a> TaskBoard<'a> {
    pub fn new(app: &'a App, board: &'a Board, theme: &'a LazaroboxTheme) -> Self {
        Self { app, board, theme }
    }

    fn chip_color(&self, chip: Chip) -> Color {
        match chip {
            Chip::Waiting => self.theme.warning_orange,
            Chip::Running => self.theme.primary_cyan,
            Chip::Idle | Chip::Cancelled => self.theme.text_muted,
            Chip::Failed => self.theme.error_red,
            Chip::Done => self.theme.success_green,
        }
    }

    /// The tiles of one page, each in its cell: the chip and title on the
    /// border, the tail of the chat inside. Reads state only.
    fn tiles(
        &self,
        cells: &[crate::core::layout::Rect],
        page: &[Tile],
        buf: &mut Buffer,
        base: Style,
    ) {
        for (cell, tile) in cells.iter().zip(page) {
            let area: Rect = (*cell).into();
            let color = self.chip_color(tile.chip);
            let head = Line::styled(
                format!(" {} · {} ", tile.chip.label(), tile.title),
                base.fg(color),
            );
            let block = Block::bordered().border_style(base.fg(color)).title(head);
            let inner = block.inner(area);
            block.render(area, buf);
            let AgentKey::Chat(pane) = tile.key else {
                let room = usize::from(inner.width);
                let status = cut(&tile.status, room);
                buf.set_stringn(inner.x, inner.y, status, room, base);
                continue;
            };
            let Some(PaneView::Chat(chat)) = self.app.pane_view(pane) else {
                continue;
            };
            let rows = usize::from(inner.height);
            let width = usize::from(inner.width);
            let lines = self.board.tail(pane, chat, width, rows);
            for (n, line) in lines.iter().enumerate() {
                let y = inner.y + u16::try_from(n).unwrap_or(0);
                buf.set_stringn(inner.x, y, line, width, base);
            }
        }
    }

    fn state_color(&self, state: TaskState) -> Color {
        match state {
            TaskState::Doing => self.theme.primary_cyan,
            TaskState::Review => self.theme.ai_purple,
            TaskState::Todo => self.theme.warning_orange,
            TaskState::Done => self.theme.success_green,
        }
    }

    /// The task rows, two lines each, with the selected one in view.
    fn column(&self, area: Rect, buf: &mut Buffer, base: Style) {
        let width = usize::from(area.width);
        let tasks = self.board.tasks();
        let Some(selected) = self.board.selected() else {
            let (text, color) = match self.board.blocked() {
                Some(why) => (why, self.theme.error_red),
                None if self.board.loading_now() => (LOADING, self.theme.text_muted),
                None => (NO_TASKS, self.theme.text_muted),
            };
            buf.set_stringn(area.x, area.y, text, width, base.fg(color));
            return;
        };
        let rows = usize::from(area.height / 2);
        let first = (selected + 1).saturating_sub(rows);
        for (n, task) in tasks.iter().enumerate().skip(first).take(rows) {
            let y = u16::try_from((n - first) * 2).unwrap_or(0);
            let mark = self.board.worktree_mark(task);
            let head = format!("#{} {}{mark} ", task.id.0, task.state.label());
            let room = width.saturating_sub(text_width(&head));
            let title = cut(&task.title, room);
            let style = match n == selected {
                true => base.add_modifier(Modifier::REVERSED),
                false => base,
            };
            buf.set_stringn(area.x, area.y + y, format!("{head}{title}"), width, style);
            let tint = style.fg(self.state_color(task.state));
            buf.set_stringn(area.x, area.y + y, &head, width, tint);
            if y + 1 < area.height {
                let muted = base.fg(self.theme.text_muted);
                buf.set_stringn(area.x, area.y + y + 1, NO_AGENT, width, muted);
            }
        }
    }

    fn footer(&self, area: Rect, buf: &mut Buffer, base: Style, totals: (Totals, String)) {
        let width = usize::from(area.width);
        // A key that waits for more takes the whole row.
        if let Some((line, cursor)) = self.board.prompt(width) {
            buf.set_stringn(
                area.x,
                area.y,
                &line,
                width,
                base.fg(self.theme.primary_cyan),
            );
            let cell = cursor
                .and_then(|c| u16::try_from(c).ok())
                .filter(|c| *c < area.width);
            if let Some(c) = cell {
                buf[(area.x + c, area.y)].set_style(base.add_modifier(Modifier::REVERSED));
            }
            return;
        }
        let count = self.board.tasks().len();
        let s = if count == 1 { "" } else { "s" };
        // The keys come last: a narrow footer cuts them before the totals.
        let (totals, page) = totals;
        let waiting = match totals.waiting {
            0 => String::new(),
            n => format!(" · {n} waiting"),
        };
        let (agents, live) = (totals.agents(), totals.live());
        let text =
            format!("{count} task{s} · {agents} agents · {live} live{waiting}{page}   {KEYS}");
        buf.set_stringn(area.x, area.y, text, width, base.fg(self.theme.text_muted));
    }
}

/// `text` cut to `room` display columns, with `…` where it was cut.
fn cut(text: &str, room: usize) -> String {
    if text_width(text) <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for g in text.graphemes(true) {
        used += UnicodeWidthStr::width(g);
        if used >= room {
            break;
        }
        out.push_str(g);
    }
    if room > 0 {
        out.push('…');
    }
    out
}

impl Widget for TaskBoard<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let base = Style::default().bg(self.theme.bg_base);
        Clear.render(area, buf);
        buf.set_style(area, base);
        let parts = tiles::areas(area.into());
        let (column, grid, footer): (Rect, Rect, Rect) =
            (parts.column.into(), parts.grid.into(), parts.footer.into());
        self.column(column, buf, base);
        let tiles = self.app.board_tiles();
        let per_page = parts.per_page();
        let pages = Pager::pages(tiles.len(), per_page);
        let page = self.board.page(pages);
        let shown: Vec<Tile> = tiles
            .iter()
            .skip(page * per_page)
            .take(per_page)
            .cloned()
            .collect();
        let cells = parts.cells(shown.len());
        let note = match (tiles.is_empty(), cells.is_empty()) {
            (true, _) => Some(NO_AGENTS),
            (false, true) => Some(TOO_SMALL),
            _ => None,
        };
        if let (Some(note), false) = (note, grid.is_empty()) {
            let room = usize::from(grid.width - 1);
            buf.set_stringn(
                grid.x + 1,
                grid.y,
                note,
                room,
                base.fg(self.theme.text_muted),
            );
        }
        let live: Vec<_> = tiles.iter().map(|t| t.key.pane()).collect();
        self.board.keep_tails(&live);
        self.tiles(&cells, &shown, buf, base);
        let label = match pages > 1 {
            true => format!(" · page {}/{pages}", page + 1),
            false => String::new(),
        };
        self.footer(footer, buf, base, (Totals::of(&tiles), label));
    }
}

#[cfg(test)]
mod tests {
    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    };

    use super::*;
    use crate::{
        app::{App, AppEvent},
        core::{
            ai::memory::local::port::{LocalReply, TasksReply},
            layout::PaneId,
            tasks::{Task, TaskId, store::Store},
        },
        ui::render,
    };

    fn store(tasks: &[(&str, TaskState, bool)]) -> Store {
        let mut store = Store::empty();
        for (n, (title, state, worktree)) in tasks.iter().enumerate() {
            let mut task = Task::new(TaskId(u32::try_from(n + 1).unwrap()), title, 1).unwrap();
            task.state = *state;
            task.worktree = worktree.then(|| "/srv/app-task-1".to_owned());
            store.tasks.push(task);
        }
        store
    }

    /// The screen of an app of `(w, h)` with the board open on `tasks`.
    fn screen(size: (u16, u16), tasks: Option<Store>) -> Vec<String> {
        screen_after(size, tasks, "")
    }

    /// The same, after `keys` were pressed on the board.
    fn screen_after(size: (u16, u16), tasks: Option<Store>, keys: &str) -> Vec<String> {
        let mut app = App::new(size.0, size.1).with_env(Some("/bin/zsh"), None, "/srv/app".into());
        let key = |c, mods| AppEvent::Key(KeyEvent::new(KeyCode::Char(c), mods));
        app.update(key(' ', KeyModifiers::CONTROL));
        app.update(key('B', KeyModifiers::NONE));
        if let Some(store) = tasks {
            let reply = TasksReply::Loaded(store);
            app.update(AppEvent::LocalMemory(LocalReply::Tasks {
                pane: PaneId::FIRST,
                seq: 1,
                reply,
            }));
        }
        for c in keys.chars() {
            app.update_settled(AppEvent::Key(KeyEvent::new(
                KeyCode::Char(c),
                KeyModifiers::NONE,
            )));
        }
        let mut terminal = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        terminal
            .draw(|f| render(f, &app, &LazaroboxTheme::default()))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..size.1)
            .map(|y| {
                (0..size.0)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn sample() -> Store {
        store(&[
            (
                "Fix login redirect loop on the staging environment",
                TaskState::Todo,
                false,
            ),
            ("Move the cache behind a trait", TaskState::Doing, true),
            ("Write the release notes", TaskState::Done, false),
            ("Review the parser change", TaskState::Review, true),
        ])
    }

    #[test]
    fn board_80x24() {
        let rows = screen((80, 24), Some(sample()));
        assert!(rows.iter().all(|r| r.chars().count() <= 80));
        insta::assert_snapshot!(rows.join("\n"));
    }

    #[test]
    fn board_140x30() {
        insta::assert_snapshot!(screen((140, 30), Some(sample())).join("\n"));
    }

    #[test]
    fn worker_tile_shows_its_status() {
        use crate::core::ai::orchestra::{RunId, WorkerId, WorkerKey};
        let app = App::new(80, 24);
        let board = Board::loading(1, "/srv/app".into());
        let theme = LazaroboxTheme::default();
        let key = WorkerKey {
            run: RunId(1),
            worker: WorkerId(2),
        };
        let tile = Tile {
            key: AgentKey::Worker(PaneId::FIRST, key),
            chip: Chip::Running,
            title: "t1 p1 w2 claude".into(),
            status: "working 1m15s".into(),
        };
        let area = Rect::new(0, 0, 30, 6);
        let mut buf = Buffer::empty(area);
        let cell = crate::core::layout::Rect {
            x: 0,
            y: 0,
            width: 30,
            height: 6,
        };
        TaskBoard::new(&app, &board, &theme).tiles(&[cell], &[tile], &mut buf, Style::default());
        let row: String = (0..30).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(row.contains("working 1m15s"), "{row:?}");
    }

    #[test]
    fn footer_visible_at_165x25() {
        let rows = screen((165, 25), Some(sample()));
        assert!(
            rows.iter().any(|r| r.starts_with("4 tasks · 0 agents")),
            "{rows:#?}"
        );
    }

    #[test]
    fn board_empty() {
        insta::assert_snapshot!(screen((80, 24), Some(store(&[]))).join("\n"));
    }

    #[test]
    fn board_tiny_1x1_no_panic() {
        for size in [(1, 1), (2, 1), (1, 2), (10, 2), (30, 3), (47, 5), (60, 1)] {
            for tasks in [None, Some(store(&[])), Some(sample())] {
                screen(size, tasks);
            }
        }
    }

    #[test]
    fn footer_totals() {
        let rows = screen((80, 24), Some(sample()));
        assert!(
            rows[22].starts_with("4 tasks · 0 agents · 0 live"),
            "{:?}",
            rows[22]
        );
        let rows = screen((20, 24), Some(store(&[("a", TaskState::Todo, false)])));
        assert!(rows[22].starts_with("1 task · 0 agents"), "{:?}", rows[22]);
    }

    #[test]
    fn column_keeps_id_and_state_when_the_title_is_cut() {
        let rows = screen((80, 24), Some(sample()));
        assert!(
            rows[0].starts_with("#2 doing ⎇ Move the cache"),
            "{:?}",
            rows[0]
        );
        assert!(
            rows.iter()
                .any(|r| r.starts_with("#1 todo Fix login") && r.contains('…'))
        );
        assert_eq!(rows[1].trim(), "no live agent");
    }

    #[test]
    fn wide_titles_are_cut_by_display_width() {
        let title = "日本語のタイトルですよ";
        let room = 24 - "#1 todo ".len();
        let cut = cut(title, room);
        assert!(text_width(&cut) <= room, "{cut:?}");
        assert!(cut.ends_with('…'), "{cut:?}");
        assert_eq!(super::cut("short", room), "short");
        let rows = screen((24, 6), Some(store(&[(title, TaskState::Todo, false)])));
        assert!(rows[0].contains('…'), "{:?}", rows[0]);
    }

    #[test]
    fn field_open() {
        let rows = screen_after((80, 24), Some(sample()), "nFix it");
        assert_eq!(rows[22].trim_end(), "new task: Fix it");
        insta::assert_snapshot!(rows.join("\n"));
    }

    #[test]
    fn delete_confirm() {
        let rows = screen_after((80, 24), Some(sample()), "jjd");
        assert!(rows[22].starts_with("delete #1?"), "{:?}", rows[22]);
        insta::assert_snapshot!(rows.join("\n"));
    }

    #[test]
    fn worktree_confirm_footer() {
        let rows = screen_after((80, 24), Some(sample()), "jjs");
        let want =
            "worktree for #1? 2 task worktrees · calculating… · y creates, other keys cancel";
        assert_eq!(rows[22], want);
    }

    #[test]
    fn empty_board_names_the_create_key() {
        let rows = screen((80, 24), Some(store(&[])));
        assert!(
            rows[0].starts_with("no tasks · n creates one"),
            "{:?}",
            rows[0]
        );
    }

    #[test]
    fn footer_keys_name_the_edit_keys() {
        let rows = screen((80, 24), Some(sample()));
        assert!(
            rows[22].contains("n new")
                && rows[22].contains("s wt")
                && rows[22].ends_with("Esc close"),
            "{:?}",
            rows[22]
        );
        assert!(rows.iter().all(|r| r.chars().count() <= 80));
    }

    #[test]
    fn prompts_never_panic_down_to_1x1() {
        for size in [
            (1, 1),
            (2, 1),
            (1, 2),
            (10, 2),
            (30, 3),
            (47, 5),
            (60, 1),
            (80, 24),
        ] {
            for keys in ["n", "nabc", "r", "m", "d", "nあいう"] {
                for tasks in [Some(store(&[])), Some(sample())] {
                    screen_after(size, tasks, keys);
                }
            }
        }
    }
}
