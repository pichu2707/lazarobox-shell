//! The supervise screen of the task board: a header bar with the counts,
//! the task column on the left, the grid of agent tiles on the right and the
//! totals at the bottom. It covers the tab body; nothing here writes anything,
//! reads a file or waits.

use std::collections::HashMap;

use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    widgets::{Block, BorderType, Clear, Widget},
};

use crate::core::{ai::chat::wrap::wrap_words, width::cut_graphemes};

use crate::{
    app::{App, Board, PaneView},
    core::{
        ai::{
            agents::AgentKey,
            chat::{
                transcript::{LineKind, TOOL_PREFIX},
                usage_view::PRICED,
                wrap::text_width,
            },
            loadout::view::{self, fit},
        },
        tasks::{
            TaskId, TaskState,
            deps::waiting_text,
            groups::Groups,
            store::Store,
            tail::TailLine,
            tiles::{self, Chip, Tile, Totals, ask_rows, status_row, with_using},
            tools::{self, Ink},
            usage::Fleet,
        },
    },
    ui::{
        components::{
            chat::line_style, statusline::thinking::spinner, terminal_view::TerminalView,
        },
        theme::LazaroboxTheme,
    },
};

/// The footer's keys while the task column has the focus, `Esc Esc close` apart.
const KEYS_COLUMN: [&str; 15] = [
    "Enter open",
    "a agent",
    "o chat",
    "+ new",
    "i type",
    "Tab tiles",
    "0-9 go to #",
    "z chat size",
    "b waits on",
    "s worktree",
    "x stop",
    "g its tab",
    "r rename",
    "m move",
    "d delete",
];
/// Offered after `Enter open` while the selected task's branch can be merged.
const KEY_MERGE: &str = "M merge";
/// The same while the tiles have it.
const KEYS_TILES: [&str; 10] = [
    "i type",
    "y/n answer",
    "h hand off",
    "Enter open",
    "g its tab",
    "Tab tasks",
    "o chat",
    "0-9 go to #",
    "z chat size",
    "+ new",
];
/// The same while a line is typed in the card.
const KEYS_TYPING: &str = "Enter sends · Esc cancels";
const KEY_BOARD: &str = "Ctrl+Space h board";
/// Last on the footer of the chat, where there is room for both sides.
const KEY_SIZE: &str = " · Ctrl+Space z chat size";
const KEY_CLOSE: &str = "Esc Esc close";
/// What Esc does with the tiles focused: it goes back, it does not close.
const KEY_BACK: &str = "Esc back";
/// The screen's name, last on the footer and the first piece to go.
const MODE: &str = "supervise";
const NO_TASKS: &str = "no tasks · + creates one";
const NOBODY: &str = "no other agent needs you";
const NO_AGENTS: &str = "no chat or agent open · a launches one";
const NO_CHATS: &str = "no chat or agent open";
const TOO_SMALL: &str = "too small for the tiles";
const LOADING: &str = "reading tasks…";
/// The task column's second line for a task nothing runs for.
const NO_AGENT: &str = "  no live agent";
/// The tail's prefix for a tool row, in place of the chat's.
const TOOL_MARK: &str = "⎿ ";

/// A line of the task column.
enum Line<'a> {
    Task(usize),
    Agent(&'a Tile),
    NoAgent,
    /// What the task waits on, as the text of its line.
    Waiting(String),
    /// The agents of a task that its rows leave out, above or below.
    Folded(char, Vec<&'a Tile>),
}

pub struct TaskBoard<'a> {
    app: &'a App,
    board: &'a Board,
    theme: &'a LazaroboxTheme,
}

/// The colour of each group of the board, found once for a draw.
struct Shades(HashMap<TaskId, Color>, Groups);

impl Shades {
    fn new(theme: &LazaroboxTheme, store: Option<&Store>, tiles: &[Tile]) -> Shades {
        let groups = Groups::new(store.unwrap_or(&Store::empty()), tiles);
        let palette = theme.group_colors();
        let slots = groups.slots(palette.len());
        let color = slots.into_iter().map(|(id, n)| (id, palette[n])).collect();
        Shades(color, groups)
    }

    /// The colour of the group `task` is in; `None` when it is in none.
    fn of(&self, task: Option<TaskId>) -> Option<Color> {
        let group = self.1.of(task?)?;
        self.0.get(&group).copied()
    }
}

/// The base style and the group colours of a draw.
type Look<'a> = (Style, &'a Shades);

/// The glyph of a chip: the running one is the statusline's spinner frame.
fn glyph(chip: Chip, frame: usize) -> char {
    chip.mark().unwrap_or(match chip {
        Chip::Running => spinner(frame),
        Chip::Done => '✓',
        Chip::Cancelled => '-',
        _ => '·',
    })
}

/// The lit half of a mark: its cell the other way round.
fn blink(cell: Rect, buf: &mut Buffer) {
    for at in cell.positions() {
        buf[at].modifier.toggle(Modifier::REVERSED);
    }
}

/// The rows inside a tile from which its usage has one of its own.
const USAGE_H: u16 = 6;

/// The rows between the question of a tile and its usage from which one of them
/// is for its tools: what the agent says keeps two.
const TOOLS_H: u16 = 3;

/// The rows the question of a waiting tile takes at most.
const ASK_MAX: u16 = 4;

/// What follows `y` on the card the keys act on, the first to go last.
const KEYS_CARD: [&str; 3] = ["n deny", "i type", "Enter chat"];

/// The rows of a list that can give two to count what is out of view.
const LIST_CUT: usize = 4;

/// The columns the title keeps before the loadout chip is cut.
const MIN_TITLE: usize = 24;

impl<'a> TaskBoard<'a> {
    pub fn new(app: &'a App, board: &'a Board, theme: &'a LazaroboxTheme) -> Self {
        Self { app, board, theme }
    }

    fn chip_color(&self, chip: Chip) -> Color {
        match chip {
            Chip::Waiting => self.theme.warning_orange,
            Chip::Running => self.theme.primary_cyan,
            Chip::Idle | Chip::NotStarted | Chip::Cancelled => self.theme.text_muted,
            Chip::Failed => self.theme.error_red,
            Chip::Done | Chip::Finished => self.theme.success_green,
        }
    }

    /// The name, the state and the loadout, if there is one, on the top
    /// border. What has no room goes in this order: the loadout down to `…`,
    /// the title and the project. The number and the state stay.
    fn tile_head(&self, area: Rect, tile: &Tile, picked: bool, buf: &mut Buffer, base: Style) {
        let room = usize::from(area.width.saturating_sub(2));
        let open = self.app.drawn_beside(tile);
        let lead = [" ", "\u{25b8} "][usize::from(open)];
        let mut state = format!(
            "  {} {}",
            glyph(tile.chip, self.app.anim_frame()),
            tile.chip.label()
        );
        let tiles::Name {
            project,
            number,
            title,
        } = &tile.name;
        // One more for the space before the line of the border.
        let fixed = text_width(&format!("{lead}{number}{state} "));
        let spare = room.saturating_sub(fixed);
        if let Some(loadout) = tile.loadout.as_deref().filter(|_| spare > 3) {
            let wanted = text_width(title).min(MIN_TITLE) + 4;
            let chip = fit(loadout, spare.saturating_sub(wanted).max(1));
            state.push_str(&format!(" \u{b7} {chip}"));
        }
        let spare = room.saturating_sub(text_width(&format!("{lead}{number}{state} ")));
        let mut name = cut_graphemes(project, spare.saturating_sub(1));
        name.extend((!name.is_empty()).then_some(' '));
        name.push_str(number);
        let gap = usize::from(!number.is_empty());
        let left = (spare + text_width(number)).saturating_sub(text_width(&name) + gap);
        if left > 0 {
            name.push_str(&" ".repeat(gap));
            name.push_str(&cut_graphemes(title, left));
        }
        let mut style = base.fg(self.theme.neutral);
        if open {
            style = style.fg(self.theme.primary_cyan);
            style = style.add_modifier(Modifier::BOLD);
        }
        if picked {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let mut chip = base.fg(self.chip_color(tile.chip));
        if matches!(tile.chip, Chip::Waiting | Chip::Finished) {
            chip = chip.add_modifier(Modifier::BOLD);
        }
        let mut used = 0;
        let mut put = |text: &str, style| {
            let x = area.x + 1 + u16::try_from(used).unwrap_or(0);
            buf.set_stringn(x, area.y, text, room - used, style);
            used = (used + text_width(text)).min(room);
        };
        put(&format!("{lead}{name}"), style);
        put(&format!("{state} "), chip);
    }

    /// Whose the agent is and what it used, in one row from column `from`:
    /// after a text there, only when some of it fits.
    fn usage(&self, row: Rect, from: usize, tile: &Tile, buf: &mut Buffer, base: Style) {
        let width = usize::from(row.width);
        let lead = ["", " \u{b7} "][usize::from(from > 0)];
        let (who, rest) = tile
            .usage
            .row(width.saturating_sub(from + text_width(lead)));
        if who.is_empty() && rest.is_empty() {
            return;
        }
        let muted = base.fg(self.theme.text_muted);
        let color = (tile.usage.provider).map_or(muted, |p| base.fg(self.theme.provider_color(p)));
        let mut x = row.x + u16::try_from(from).unwrap_or(0);
        for (text, style) in [(lead, muted), (who.as_str(), color), (rest.as_str(), muted)] {
            let left = usize::from(row.right().saturating_sub(x));
            x = buf.set_stringn(x, row.y, text, left, style).0;
        }
    }

    /// The tools and the MCP servers the agent called, in `row`.
    fn tools(&self, row: Rect, tile: &Tile, buf: &mut Buffer, base: Style) {
        let mut x = row.x;
        for (text, ink) in tools::row(tile.tools.as_deref(), usize::from(row.width)) {
            let style = match ink {
                Ink::Plain => base.fg(self.theme.text_muted),
                Ink::Running => base
                    .fg(self.theme.primary_cyan)
                    .add_modifier(Modifier::BOLD),
                Ink::Used => base.fg(self.theme.neutral),
                Ink::Unused => base.fg(self.theme.text_muted).add_modifier(Modifier::DIM),
                Ink::Failed => base.fg(self.theme.error_red),
            };
            let left = usize::from(row.right().saturating_sub(x));
            x = buf.set_stringn(x, row.y, text, left, style).0;
        }
    }

    /// One tile in its cell: the head on the border, the tail inside and the
    /// status on the last row. An ended tile with nothing to tail says its
    /// status in the middle instead.
    fn tile(&self, area: Rect, tile: &Tile, tail: &[TailLine], buf: &mut Buffer, shown: Look) {
        let (base, shades) = shown;
        let picked = self.app.board_target() == Some(tile.key);
        let color = match tile.lit {
            true => self.chip_color(tile.chip),
            false => shades.of(tile.task).unwrap_or(self.theme.text_muted),
        };
        let kind = match tile.lit || tile.chip == Chip::Waiting {
            true => BorderType::Thick,
            false => BorderType::Plain,
        };
        let block = Block::bordered()
            .border_type(kind)
            .border_style(base.fg(color));
        let inner = block.inner(area);
        block.render(area, buf);
        self.tile_head(area, tile, picked, buf, base);
        if inner.is_empty() {
            return;
        }
        let width = usize::from(inner.width);
        // Whose it is has the row over the status; in a low tile, its end.
        let own = u16::from(inner.height >= USAGE_H);
        let mut body = inner.height - 1 - own;
        let mut last = Rect::new(inner.x, inner.y + body + own, inner.width, 1);
        let ended = matches!(tile.chip, Chip::Failed | Chip::Done | Chip::Cancelled);
        let typing = self.board.typing_to() == Some(tile.key);
        if ended && tail.is_empty() && body > 0 && !typing {
            let text = cut_graphemes(&tile.status, width);
            let pad = u16::try_from(width.saturating_sub(text_width(&text)) / 2).unwrap_or(0);
            let (x, y) = (inner.x + pad, inner.y + body / 2);
            buf.set_stringn(x, y, &text, width, base.fg(self.chip_color(tile.chip)));
            self.usage(last, 0, tile, buf, base);
            if own > 0 && body >= TOOLS_H {
                let over = Rect::new(last.x, last.y - 1, last.width, 1);
                self.tools(over, tile, buf, base);
            }
            return;
        }
        // The card of the keys ends with the line typed to its agent or, when
        // its question is whole, with what answers it.
        let (asks, whole) = ask_rows(tile, width, usize::from(body.div_ceil(2).min(ASK_MAX)));
        let line = match self.board.typing_to() {
            Some(key) => (key == tile.key)
                .then(|| self.board.prompt(width))
                .flatten(),
            None => (picked && whole && !self.app.drawn_beside(tile))
                .then(|| (self.answer_keys(tile, width), None)),
        };
        let under = last;
        let added = line.is_some() && usize::from(body) > asks.len();
        (body, last.y) = (body - u16::from(added), last.y - u16::from(added));
        // After the question and its keys took their rows: what changes here
        // never changes how the question is drawn.
        let free = usize::from(body).saturating_sub(asks.len());
        if own > 0 && free >= usize::from(TOOLS_H) {
            body -= 1;
            self.tools(
                Rect::new(inner.x, inner.y + body, inner.width, 1),
                tile,
                buf,
                base,
            );
        }
        // A live terminal agent shows the cells of its own screen, the rows
        // that end where its text ends, clipped to the tile.
        let live = tile.term.is_some() && !ended;
        if let (true, Some(PaneView::Pty(pane))) = (live, self.app.pane_view(tile.key.pane())) {
            let rows = usize::from(body);
            let top = pane
                .text_end()
                .map_or(0, |end| (usize::from(end) + 1).saturating_sub(rows));
            let area = Rect::new(inner.x, inner.y, inner.width, body);
            TerminalView::new(pane, self.theme)
                .from_row(u16::try_from(top).unwrap_or(0))
                .render(area, buf);
        }
        // What a waiting agent asks comes before the last it said.
        let warn = base.fg(self.theme.warning_orange);
        let warn = warn.add_modifier(Modifier::BOLD);
        for (y, row) in (inner.y..).zip(&asks) {
            buf.set_stringn(inner.x, y, row, width, warn);
        }
        let room = usize::from(body).saturating_sub(asks.len());
        let skip = tail.len().saturating_sub(room);
        let from = inner.y + body - u16::try_from(room).unwrap_or(0);
        for (y, line) in (from..).zip(tail.iter().skip(skip)) {
            let mut style = line_style(self.theme, line.kind);
            if line.kind == LineKind::Code {
                buf.set_style(Rect::new(inner.x, y, inner.width, 1), style);
            }
            let text = match line.text.strip_prefix(TOOL_PREFIX) {
                Some(rest) => format!("{TOOL_MARK}{rest}"),
                None => line.text.clone(),
            };
            if line.kind == LineKind::User {
                style = style.fg(self.theme.text_muted);
            }
            buf.set_stringn(inner.x, y, &text, width, style);
        }
        if picked {
            self.app.note_ask(tile, whole);
        }
        if let Some(line) = &line {
            self.key_line(under, line, buf, base);
            if !added {
                return;
            }
        }
        let mut text = cut_graphemes(&status_row(tile, whole), width);
        // In a low tile the usage has the rest of the row.
        if own > 0 {
            text = with_using(text, tile, width);
        }
        let style = match tile.chip {
            Chip::Waiting => warn,
            _ => base.fg(self.theme.text_muted),
        };
        buf.set_stringn(last.x, last.y, &text, width, style);
        let over = Rect::new(last.x, last.y - own, last.width, 1);
        let from = [text_width(&text), 0][usize::from(own)];
        self.usage(over, from, tile, buf, base);
    }

    /// The keys of the question on `tile`, as many as fit: `y run · n deny`.
    fn answer_keys(&self, tile: &Tile, width: usize) -> String {
        let prompt = self.app.approval_prompt(tile.key.pane());
        let yes = prompt.map_or("y", |prompt| prompt.keys);
        // `y run it · n cancel` is `y run` here.
        let yes = yes.split(['·', '|']).next().unwrap_or(yes).trim();
        let mut text = yes.split(" it").next().unwrap_or(yes).to_owned();
        for key in KEYS_CARD {
            if text_width(&text) + 3 + text_width(key) <= width {
                text.push_str(&format!(" · {key}"));
            }
        }
        cut_graphemes(&text, width)
    }

    /// A line of the keys in `row`, with its cursor when it is typed in.
    fn key_line(&self, row: Rect, line: &(String, Option<usize>), buf: &mut Buffer, base: Style) {
        let (text, cursor) = line;
        let style = base.fg(self.theme.primary_cyan);
        buf.set_stringn(row.x, row.y, text, usize::from(row.width), style);
        let cell = cursor.and_then(|c| u16::try_from(c).ok());
        if let Some(c) = cell.filter(|c| *c < row.width) {
            buf[(row.x + c, row.y)].set_style(base.add_modifier(Modifier::REVERSED));
        }
    }

    /// The tiles in view, each in its cell.
    fn grid(
        &self,
        cells: &[crate::core::layout::Rect],
        shown: &[Tile],
        buf: &mut Buffer,
        look: Look,
        source: &dyn Fn(&Tile, usize, usize) -> Vec<TailLine>,
    ) {
        for (cell, tile) in cells.iter().zip(shown) {
            let area: Rect = (*cell).into();
            let inner = Block::bordered().inner(area);
            let rows = usize::from(inner.height.saturating_sub(1));
            let tail = source(tile, usize::from(inner.width), rows);
            self.tile(area, tile, &tail, buf, look);
        }
    }

    /// `Supervise · N tasks · A agents · L live · W waiting · F finished · S not
    /// started`, then whose the agents are and what they used. When it is
    /// narrow those go first, then the first counts from the right, then the
    /// last ones; the waiting count stays.
    fn header(&self, area: Rect, buf: &mut Buffer, base: Style, tiles: &[Tile]) {
        let totals = Totals::of(tiles);
        // No row of its own: the row there is the footer's.
        let width = usize::from(area.width * area.height.min(1));
        let tasks = self.board.tasks().len();
        let s = if tasks == 1 { "" } else { "s" };
        let counts = [
            format!("{tasks} task{s}"),
            format!("{} agents", totals.agents()),
            format!("{} live", totals.live()),
        ];
        let bold = |color| base.fg(color).add_modifier(Modifier::BOLD);
        let (cyan, muted) = (
            bold(self.theme.primary_cyan),
            base.fg(self.theme.text_muted),
        );
        buf.set_stringn(area.x, area.y, "Supervise", width, cyan);
        // What needs the user is reserved first and dropped last.
        let needs = [
            (totals.waiting, Chip::Waiting),
            (totals.failed, Chip::Failed),
            (totals.finished, Chip::Finished),
            (totals.unsent, Chip::NotStarted),
        ];
        let needs = needs.into_iter().filter(|(n, _)| *n > 0);
        let mut needs: Vec<(String, Chip)> = needs
            .map(|(n, chip)| (format!(" · {n} {}", chip.label()), chip))
            .collect();
        let size = |needs: &[(String, Chip)]| needs.iter().map(|n| text_width(&n.0)).sum::<usize>();
        let mut used = text_width("Supervise");
        while needs.len() > 1 && used + size(&needs) > width {
            needs.pop();
        }
        let wait_w = size(&needs);
        let mut put = |used: usize, text: &str, style: Style| {
            let x = area.x + u16::try_from(used).unwrap_or(0);
            buf.set_stringn(x, area.y, text, width.saturating_sub(used), style);
        };
        let folder = self.board.folder().map(|name| cut_graphemes(&name, 24));
        for count in folder.iter().chain(&counts) {
            let next = used + 3 + text_width(count);
            if next + wait_w > width {
                break;
            }
            put(used, &format!(" · {count}"), muted);
            used = next;
        }
        for (text, chip) in needs {
            put(used, &text, bold(self.chip_color(chip)));
            used += text_width(&text);
        }
        let billing = self.app.ai().usage().billing(PRICED);
        for (text, provider) in Fleet::of(tiles).row(billing, width.saturating_sub(used)) {
            let color = provider.map_or(muted, |p| base.fg(self.theme.provider_color(p)));
            put(used, &text, color);
            used += text_width(&text);
        }
    }

    /// The row that counts what is out of view to one side, if anything is. The
    /// mark it starts with blinks for one of the agents there, `of`.
    fn count(&self, area: Rect, buf: &mut Buffer, out: Option<(String, Chip)>, of: &[&Tile]) {
        if let Some((text, chip)) = out.filter(|_| !area.is_empty()) {
            let text = cut_graphemes(&text, usize::from(area.width));
            let style = Style::default().bg(self.theme.bg_base);
            buf.set_string(area.x, area.y, &text, style.fg(self.chip_color(chip)));
            let pad = text.chars().take_while(|c| *c == ' ').count();
            if of.iter().any(|t| t.lit) {
                let x = area.x + u16::try_from(pad).unwrap_or(0);
                blink(Rect::new(x, area.y, 1, 1).intersection(area), buf);
            }
        }
    }

    fn state_color(&self, state: TaskState) -> Color {
        match state {
            TaskState::Todo => self.theme.text_muted,
            TaskState::Doing => self.theme.primary_cyan,
            TaskState::Review => self.theme.warning_orange,
            TaskState::Done => self.theme.success_green,
        }
    }

    /// The column: each task, then a row for each of its agents, with the
    /// picked tile's task and agent (else the selected task) in view, and a row
    /// at each end that counts what is out of it.
    fn column(&self, area: Rect, buf: &mut Buffer, shown: Look, tiles: &[Tile]) {
        let (base, shades) = shown;
        let width = usize::from(area.width);
        let tasks = self.board.tasks();
        let Some(selected) = self.board.selected() else {
            let (text, color) = match self.board.blocked() {
                Some(why) => (why, self.theme.error_red),
                None if self.board.loading_now() => (LOADING, self.theme.text_muted),
                None => (NO_TASKS, self.theme.text_muted),
            };
            // A reason gets its own rows, wrapped at words to the column.
            let rows = text.split('\n').flat_map(|line| wrap(line, width));
            for (y, row) in (area.y..area.bottom()).zip(rows) {
                buf.set_stringn(area.x, y, row, width, base.fg(color));
            }
            return;
        };
        // Nothing looks picked while the keys go to the chat.
        let lit = !self.app.chat_has_keys();
        let height = usize::from(area.height);
        let marked = self.marked(selected, tiles);
        let (mut lines, mut keep) = self.lines(marked, (width, height), tiles);
        // Two rows of a list that does not fit are for what it leaves out.
        let cut = lines.len() > height && height >= LIST_CUT;
        let room = height - if cut { 2 } else { 0 };
        if cut {
            (lines, keep) = self.lines(marked, (width, room), tiles);
        }
        let (head, focus) = keep;
        let mut top = (focus + 1).saturating_sub(room).min(head);
        // It starts at a task, not at the agent of one that is out.
        let task = |line: &Line| matches!(line, Line::Task(_));
        top += lines[top..=head].iter().position(task).unwrap_or(0);
        // At an end only the other one counts anything.
        let above = usize::from(cut && top > 0);
        let mut end = (top + height - above).min(lines.len());
        end -= usize::from(cut && end < lines.len());
        for (arrow, out, y) in [
            ('↑', &lines[..top], 0),
            ('↓', &lines[end..], area.height.saturating_sub(1)),
        ] {
            let more = out.iter().filter(|line| task(line)).count();
            let agents = out.iter().flat_map(|l| match l {
                Line::Agent(tile) => vec![*tile],
                Line::Folded(_, tiles) => tiles.clone(),
                _ => Vec::new(),
            });
            if cut {
                let row = Rect::new(area.x, area.y + y, area.width, 1);
                let agents: Vec<&Tile> = agents.collect();
                let chips = agents.iter().map(|t| t.chip);
                self.count(row, buf, tiles::out_of_view(arrow, more, chips), &agents);
            }
        }
        let rows = area.y + u16::try_from(above).unwrap_or(0)..;
        for (y, line) in rows.zip(&lines[top..end]) {
            match line {
                Line::Task(n) => {
                    let task = &tasks[*n];
                    let tree = self.board.worktree_mark(task);
                    let mine = tiles.iter().filter(|t| t.task == Some(task.id));
                    let blinks = mine.clone().any(|t| t.lit);
                    let need = Chip::need(&mine.map(|t| t.chip).collect::<Vec<_>>());
                    let mark = need
                        .and_then(Chip::mark)
                        .map_or(String::new(), |m| format!("{m} "));
                    let id = format!("#{} ", task.id.0);
                    let head = format!("{id}{mark}{}{tree} ", task.state.label());
                    let room = width.saturating_sub(text_width(&head));
                    let title = cut_graphemes(&task.title, room);
                    let style = match lit && *n == marked {
                        true => base.add_modifier(Modifier::REVERSED),
                        false => base,
                    };
                    buf.set_stringn(area.x, y, format!("{head}{title}"), width, style);
                    let tint = style.fg(self.state_color(task.state));
                    buf.set_stringn(area.x, y, &head, width, tint);
                    if let Some(color) = shades.of(Some(task.id)) {
                        buf.set_stringn(area.x, y, id.trim_end(), width, style.fg(color));
                    }
                    if let Some(chip) = need {
                        let x = area.x + u16::try_from(text_width(&id)).unwrap_or(0);
                        let room = width.saturating_sub(text_width(&id));
                        let warn = style.fg(self.chip_color(chip));
                        let warn = warn.add_modifier(Modifier::BOLD);
                        buf.set_stringn(x, y, mark.trim_end(), room, warn);
                        if blinks {
                            blink(Rect::new(x, y, 1, 1).intersection(area), buf);
                        }
                    }
                }
                Line::Agent(tile) => {
                    let kind = tile.term.unwrap_or("chat");
                    let mark = ["  ", "\u{25b8} "][usize::from(self.app.drawn_beside(tile))];
                    let text = format!("{mark}{} {kind} {}", tile.place, tile.status);
                    let text = with_using(text, tile, width);
                    let mut style = base.fg(self.theme.text_muted);
                    if lit && self.board.marks(tile.key) {
                        style = style.add_modifier(Modifier::REVERSED);
                    }
                    buf.set_stringn(area.x, y, cut_graphemes(&text, width), width, style);
                }
                Line::NoAgent => {
                    let muted = base.fg(self.theme.text_muted);
                    buf.set_stringn(area.x, y, NO_AGENT, width, muted);
                }
                Line::Waiting(text) => {
                    let muted = base.fg(self.theme.text_muted);
                    buf.set_stringn(area.x, y, text, width, muted);
                }
                Line::Folded(mark, agents) => {
                    let count = format!("  {mark}{}", agents.len());
                    let who = tiles::out_of_view('·', 0, agents.iter().map(|t| t.chip));
                    let (who, chip) = who.unwrap_or((String::new(), Chip::Idle));
                    let row = Rect::new(area.x, y, area.width, 1);
                    self.count(row, buf, Some((format!("{count} {who}"), chip)), agents);
                }
            }
        }
    }

    /// The tile that is picked while the arrows pick tiles.
    fn picked(&self) -> Option<AgentKey> {
        let focused = self.board.tiles_focused();
        self.board.selected_tile().filter(|_| focused)
    }

    /// The row of the task of the picked tile, else `selected`.
    fn marked(&self, selected: usize, tiles: &[Tile]) -> usize {
        let picked = self.picked();
        let owner = tiles.iter().find(|t| Some(t.key) == picked);
        let at = |task| self.board.tasks().iter().position(|t| Some(t.id) == task);
        owner.and_then(|t| at(t.task)).unwrap_or(selected)
    }

    /// Every line of the list, and what stays in view: the row of the task
    /// `marked` and its last one, or the one of its picked agent.
    fn lines<'t>(
        &self,
        marked: usize,
        (width, height): (usize, usize),
        tiles: &'t [Tile],
    ) -> (Vec<Line<'t>>, (usize, usize)) {
        let tasks = self.board.tasks();
        let picked = self.picked();
        let mut lines = Vec::new();
        let (mut head, mut end, mut at) = (0, 0, None);
        let graph = self.board.graph();
        for (n, task) in tasks.iter().enumerate() {
            let mine: Vec<&Tile> = tiles.iter().filter(|t| t.task == Some(task.id)).collect();
            let wait = graph.as_ref().map(|g| g.wait_of(task.id));
            let waiting = wait.and_then(|w| waiting_text(&w, width));
            // The task row and the waiting row come before the agents; a cut
            // list also needs rows for `↑N` and `+N`.
            let room = height.saturating_sub(1 + usize::from(waiting.is_some()));
            let cap = match mine.len() <= room {
                true => mine.len(),
                false => room.saturating_sub(2).max(1),
            };
            let hidden = mine.len().saturating_sub(cap);
            let hit = mine.iter().position(|t| Some(t.key) == picked);
            let from = hit
                .filter(|_| n == marked)
                .map_or(0, |p| p.saturating_sub(cap / 2).min(hidden));
            if n == marked {
                head = lines.len();
            }
            lines.push(Line::Task(n));
            match waiting {
                Some(text) => lines.push(Line::Waiting(text)),
                None if mine.is_empty() => lines.push(Line::NoAgent),
                None => {}
            }
            if n == marked
                && let Some((branch, project)) = self.board.finish_of(task.id)
            {
                let help = crate::core::tasks::merge::finish_lines(branch, project, width);
                lines.extend(help.into_iter().map(Line::Waiting));
            }
            if from > 0 {
                lines.push(Line::Folded('↑', mine[..from].to_vec()));
            }
            lines.extend(mine.iter().skip(from).take(cap).map(|t| Line::Agent(t)));
            if hidden > from {
                lines.push(Line::Folded('+', mine[from + cap..].to_vec()));
            }
            if n == marked {
                end = lines.len() - 1;
                at = lines[head..]
                    .iter()
                    .position(|l| matches!(l, Line::Agent(t) if self.board.marks(t.key)));
            }
        }
        (lines, (head, at.map_or(end, |p| head + p)))
    }

    /// The row over the chat beside the board: whose it is and how it is.
    fn panel_head(&self, buf: &mut Buffer, base: Style, agents: &[Tile]) {
        let head = self.app.board_split().map(|split| split.at.head);
        let area = Rect::from(head.unwrap_or_default()).intersection(buf.area);
        let drawn = agents.iter().find(|tile| self.app.drawn_beside(tile));
        let Some(tile) = drawn.filter(|_| !area.is_empty()) else {
            return;
        };
        let pane = tile.key.pane();
        // A task of another repository has its project in its name.
        let project = match tile.name.project.is_empty() {
            true => self.app.agent_project(pane),
            false => String::new(),
        };
        let mark = (tile.chip.mark()).map_or(String::new(), |mark| format!("{mark} "));
        let state = [&tile.status, tile.chip.label()].map(|text| format!("{mark}{text}"));
        let width = usize::from(area.width);
        let state = [state[0].as_str(), state[1].as_str()];
        let text = tiles::panel_head(&tile.name, &project, state, width);
        // In the colour of the mode while the keys go to it.
        let style = match self.app.chat_has_keys() {
            true => {
                let accent = self.theme.input_accent(self.app.input());
                base.fg(accent).add_modifier(Modifier::BOLD)
            }
            false => base.fg(self.theme.info_blue),
        };
        buf.set_stringn(area.x, area.y, text, width, style);
    }

    /// The row under a chat in the whole body: who else needs the user.
    fn attention(&self, buf: &mut Buffer, base: Style, agents: &[Tile]) {
        let split = self.app.board_split();
        let row = split.map_or_else(Default::default, |split| split.at.attention);
        let area = Rect::from(row).intersection(buf.area);
        if area.is_empty() {
            return;
        }
        Clear.render(area, buf);
        buf.set_style(area, base);
        let width = usize::from(area.width);
        let open = agents.iter().find(|tile| self.app.drawn_beside(tile));
        let names = tiles::attention(agents, open.map(|tile| tile.key), width);
        let muted = base.fg(self.theme.text_muted);
        let mut at = (area.x, area.y);
        let mut put = |text: &str, style| {
            let left = usize::from(area.right().saturating_sub(at.0));
            at = buf.set_stringn(at.0, at.1, text, left, style);
        };
        if names.is_empty() {
            put(NOBODY, muted);
        }
        for (n, (text, chip)) in names.iter().enumerate() {
            put(["", " · "][usize::from(n > 0)], muted);
            let color = base.fg(self.chip_color(*chip));
            put(text, color.add_modifier(Modifier::BOLD));
        }
    }

    /// The footer; `typing` while the card in view has the line of the keys.
    fn footer(
        &self,
        area: Rect,
        buf: &mut Buffer,
        base: Style,
        (totals, others, typing): (Totals, usize, bool),
    ) {
        let width = usize::from(area.width);
        let muted = base.fg(self.theme.text_muted);
        let name = self.app.agent_name(AgentKey::Chat(self.app.focused()));
        let who = name.short();
        if self.app.chat_has_keys() {
            let names = match name.number.is_empty() {
                true => vec![who],
                false => vec![name.full(), who],
            };
            let rest = Totals {
                waiting: others,
                ..totals
            };
            let mut text = chat_footer(rest.need(), self.board.question_waits(), &names, width);
            let both = (self.app.board_split())
                .is_some_and(|s| self.board.zoom || s.at.parts.column.height > 0);
            if both && text_width(&text) + text_width(KEY_SIZE) <= width {
                text.push_str(KEY_SIZE);
            }
            buf.set_stringn(area.x, area.y, text, width, muted);
            return;
        }
        let target = self.app.board_target();
        let to = target.map(|key| self.app.agent_name(key));
        if let (true, Some(to)) = (typing, &to) {
            let line = |to: &str| format!("keys go to {to} · {KEYS_TYPING}");
            let texts = [line(&to.full()), line(&to.short())];
            let text = texts.iter().find(|text| text_width(text) <= width);
            let text = cut_graphemes(text.unwrap_or(&texts[1]), width);
            buf.set_stringn(area.x, area.y, text, width, muted);
            return;
        }
        // A key that waits for more takes the whole row.
        if let Some(line) = self.board.prompt_with(width, &|id| self.app.task_runs(id)) {
            return self.key_line(area, &line, buf, base);
        }
        let (tasks, tiles) = (self.board.tasks().len(), self.board.tiles_focused());
        let mut hints: Vec<&str> = match tiles {
            true => KEYS_TILES.to_vec(),
            false => (KEYS_COLUMN.into_iter())
                .filter(|hint| self.board.offers(hint))
                .collect(),
        };
        let merges = !tiles
            && self
                .board
                .selected_id()
                .and_then(|id| self.board.finish_of(id))
                .is_some();
        if merges {
            // `+ new` goes before what can be done from the card too.
            hints.retain(|h| *h != "+ new");
            let at = hints.len().min(1);
            hints.splice(at..at, [KEY_MERGE, "+ new"]);
        }
        // `y` and `n` here do not answer the chat in sight, whatever it asks:
        // that comes first, and the waiting count is of the others.
        let drawn = self.app.drawn_chat().map(|(chat, _)| AgentKey::Chat(chat));
        let text = if let Some(to) = to.filter(|_| target != drawn) {
            // `+ new` still has room at 80 columns.
            let lead = ["keys go to", "keys:"][usize::from(width < 100)];
            footer_from(
                format!("{lead} {}", to.short()),
                totals,
                (tiles, &hints),
                width,
            )
        } else if totals.waiting > others {
            let chat = self.app.drawn_chat().map(|(chat, _)| chat);
            let way = ["open it", "o"][usize::from(self.app.is_board_chat(chat))];
            let rest = Totals {
                waiting: others,
                running: totals.running + totals.waiting - others,
                ..totals
            };
            footer_from(format!("{who} asks: {way}"), rest, (tiles, &hints), width)
        } else {
            footer_text(totals, tasks, (tiles, &hints), width)
        };
        buf.set_stringn(area.x, area.y, text, width, muted);
    }

    /// Draws the board in `area` with its agents: all in the column, the counts
    /// and the tiles. `source` says what each tile shows of its chat, for the
    /// width and rows it has.
    pub fn draw(
        &self,
        area: Rect,
        buf: &mut Buffer,
        tiles: &[Tile],
        source: &dyn Fn(&Tile, usize, usize) -> Vec<TailLine>,
    ) {
        let base = Style::default().bg(self.theme.bg_base);
        self.board.forget_ask();
        Clear.render(area, buf);
        buf.set_style(area, base);
        let mut parts = self.app.board_parts(area.into());
        // A frame can be smaller than the size the app has.
        let inside = |part: crate::core::layout::Rect| {
            let part = Rect::from(part).intersection(area);
            if part.is_empty() {
                Rect::new(area.x, area.y, 0, 0)
            } else {
                part
            }
        };
        let [header, column, grid, footer] =
            [parts.header, parts.column, parts.grid, parts.footer].map(inside);
        parts.grid = grid.into();
        let shades = Shades::new(self.theme, self.board.store(), tiles);
        self.panel_head(buf, base, tiles);
        self.attention(buf, base, tiles);
        self.column(column, buf, (base, &shades), tiles);
        let view = parts.view(tiles.len(), self.board.top, None);
        let (before, rest) = tiles.split_at(view.first);
        let (shown, after) = rest.split_at(view.cells.len());
        let note = match (tiles.is_empty(), view.cells.is_empty()) {
            (true, _) if !self.board.offers("a agent") => Some(NO_CHATS),
            (true, _) => Some(NO_AGENTS),
            (false, true) => Some(TOO_SMALL),
            _ => None,
        };
        if let (Some(note), false) = (note, grid.is_empty()) {
            let room = usize::from(grid.width - 1);
            let muted = base.fg(self.theme.text_muted);
            buf.set_stringn(grid.x + 1, grid.y, note, room, muted);
        }
        let live: Vec<_> = tiles.iter().map(|t| t.key.pane()).collect();
        self.board.keep_tails(&live);
        if let Some(lines) = self.board.loadout_view() {
            self.loadout_view(grid, lines, buf, base);
        } else if let Some(lines) = self.board.bring_panel() {
            // A board too narrow for tiles asks over its list.
            let area = if grid.is_empty() { column } else { grid };
            Clear.render(area, buf);
            buf.set_style(area, base);
            let room = usize::from(area.width.saturating_sub(2)).max(1);
            let rows: Vec<String> = (lines.iter())
                .flat_map(|line| wrap_words(line, room))
                .collect();
            let needed: usize = (lines.iter().take(self.board.bring_needed()))
                .map(|line| wrap_words(line, room).len())
                .sum();
            let height = usize::from(area.height);
            // A cut view keeps its last row for the count of the rest.
            self.board
                .bring_drawn(rows.len() <= height || needed < height);
            self.loadout_view(area, &rows, buf, base);
        } else {
            self.grid(&view.cells, shown, buf, (base, &shades), source);
            for (area, arrow, out) in [(view.above, '↑', before), (view.below, '↓', after)] {
                let out: Vec<&Tile> = out.iter().collect();
                let said = tiles::out_of_view(arrow, out.len(), out.iter().map(|t| t.chip));
                self.count(area.into(), buf, said, &out);
            }
        }
        let totals = Totals::of(tiles);
        let asks = |t: &&Tile| t.chip == Chip::Waiting && self.app.drawn_beside(t);
        let others = totals.waiting - tiles.iter().filter(asks).count();
        self.header(header, buf, base, tiles);
        let typing = shown.iter().any(|t| Some(t.key) == self.board.typing_to());
        self.footer(footer, buf, base, (totals, others, typing));
    }
}

impl TaskBoard<'_> {
    /// The effective-set view over the grid area: one line per row, cut at the
    /// area's width; when the height is short, the last line says how many
    /// rows are not shown. The effective column comes before the reason,
    /// so a narrow area still shows it.
    fn loadout_view(&self, grid: Rect, lines: &[String], buf: &mut Buffer, base: Style) {
        let room = usize::from(grid.width.saturating_sub(1));
        // Rows that do not fit are counted on the last line, never dropped.
        let shown = view::rows(lines, usize::from(grid.height));
        for (n, line) in shown.iter().enumerate() {
            let y = grid.y + u16::try_from(n).unwrap_or(0);
            let style = if n == 0 {
                base.fg(self.theme.text_muted)
            } else {
                base
            };
            buf.set_stringn(grid.x + 1, y, line, room, style);
        }
    }
}

/// The footer: the counts, then the keys the focus answers to, then the
/// screen's name at the right. What does not fit goes from the right: the name,
/// the keys but the last, `Esc Esc close` or `Esc back` (last to go among them), then the counts one by one.
/// In the column `live` and `agents` go before the key `+ new` does.
fn footer_text(totals: Totals, tasks: usize, keys: (bool, &[&str]), width: usize) -> String {
    let s = if tasks == 1 { "" } else { "s" };
    footer_from(format!("{tasks} task{s}"), totals, keys, width)
}

/// [`footer_text`] with `first` in the place of the number of tasks; `hints`
/// are the keys the focus, on the `tiles` or not, answers to.
fn footer_from(
    first: String,
    totals: Totals,
    (tiles, hints): (bool, &[&str]),
    width: usize,
) -> String {
    let mut parts = vec![
        ("", first),
        (" · ", format!("{} agents", totals.agents())),
        (" · ", format!("{} live", totals.live())),
    ];
    let need = totals.need();
    // The count stays where its key has no room.
    let key = [": p", ""][usize::from(width < 15)];
    parts.extend((need.iter()).map(|need| (" · ", format!("{need}{key}"))));
    let last = if tiles { KEY_BACK } else { KEY_CLOSE };
    let close_w = text_width(" · ") + text_width(last);
    let size = |(sep, part): &(&str, String)| text_width(sep) + text_width(part);
    // The header has the counts too: two of them go before this key does.
    let must = if tiles { "Enter open" } else { "+ new" };
    if let Some(at) = hints.iter().position(|h| *h == must) {
        let keys: usize = hints[..=at].iter().map(|h| text_width(h) + 3).sum();
        for n in [2, 1] {
            if parts.iter().map(size).sum::<usize>() + keys + close_w > width {
                parts.remove(n);
            }
        }
    }
    let (counts, waits) = (parts.len(), need.is_some());
    let wait_w = parts.last().filter(|_| waits).map_or(0, size);
    parts.extend(hints.iter().map(|h| (" · ", (*h).to_owned())));
    parts.push((" · ", last.to_owned()));
    let total = parts.len();
    let mut text = String::new();
    let mut kept = 0;
    let mut cut_off = false;
    for (n, (sep, part)) in parts.iter().enumerate() {
        let is_wait = waits && n + 1 == counts;
        let is_close = n == total - 1;
        // Until the count of who needs the user is in, its room is not for sale; nor is
        // the room of the closing key for the hints before it.
        let reserve = match () {
            () if waits && n + 1 < counts => wait_w,
            () if n >= counts && !is_close => close_w,
            () => 0,
        };
        let need = text_width(&text) + text_width(sep) + text_width(part) + reserve;
        if cut_off && !is_wait && !(is_close && n > counts) || need > width {
            cut_off = !is_close;
            continue;
        }
        text.push_str(sep);
        text.push_str(part);
        kept += 1;
    }
    let text = text.strip_prefix(" · ").unwrap_or(&text).to_owned();
    let room = width.saturating_sub(text_width(&text) + 2);
    if kept == total && room >= text_width(MODE) {
        let pad = width - text_width(&text);
        return format!("{text}{MODE:>pad$}");
    }
    cut_graphemes(&text, width)
}

/// The footer while a chat has the keys and others `need` the user: the first
/// of its `names` that fits, then the key to the next one goes.
fn chat_footer(need: Option<String>, question: bool, names: &[String], width: usize) -> String {
    let wait = need.map_or(String::new(), |need| format!("{need} · "));
    let next = ["Ctrl+Space p next · ", ""][usize::from(wait.is_empty())];
    let way = format!(
        "{}{KEY_BOARD}",
        ["", "a question waits · "][usize::from(question)]
    );
    let named = (names.iter()).map(|who| format!("{wait}{next}{way} · keys go to {who}"));
    let texts = named.chain([format!("{wait}{next}{way}"), format!("{wait}{way}")]);
    let fits = texts.into_iter().find(|text| text_width(text) <= width);
    fits.unwrap_or_else(|| cut_graphemes(&way, width))
}

impl Widget for TaskBoard<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if area.is_empty() {
            return;
        }
        let agents = self.app.board_tiles();
        let source = |tile: &Tile, width: usize, rows: usize| {
            let AgentKey::Chat(pane) = tile.key else {
                return Vec::new();
            };
            if tile.term.is_some() {
                let tail = self.app.term_copy(pane).iter();
                let tail = tail.map(|text| TailLine {
                    kind: LineKind::Assistant,
                    text: text.clone(),
                });
                return tail.collect();
            }
            let Some(PaneView::Chat(chat)) = self.app.pane_view(pane) else {
                return Vec::new();
            };
            self.board.tail(pane, chat, width, rows)
        };
        self.draw(area, buf, &agents, &source);
    }
}

/// `line` cut at spaces into rows of at most `width` characters; a word
/// longer than that keeps a row of its own and is cut when drawn.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for word in line.split(' ').filter(|w| !w.is_empty()) {
        match rows.last_mut() {
            Some(row) if row.chars().count() + 1 + word.chars().count() <= width => {
                row.push(' ');
                row.push_str(word);
            }
            _ => rows.push(word.to_owned()),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_reason_wraps_at_words_to_the_column() {
        let rows = super::wrap("~ is too broad for a git repo", 12);
        assert_eq!(rows, ["~ is too", "broad for a", "git repo"]);
        assert_eq!(super::wrap("short", 40), ["short"]);
        assert!(super::wrap("", 10).is_empty());
    }

    use ratatui::{
        Terminal,
        backend::TestBackend,
        crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    };

    use super::*;
    use crate::{
        app::{App, AppEvent},
        core::{
            ai::{
                chat::tool_use::ToolUse,
                memory::local::port::{LocalReply, TasksReply},
            },
            layout::PaneId,
            tasks::{Task, TaskId, store::Store, usage::Usage},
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
                plain: false,
                other: None,
                pane: PaneId::FIRST,
                seq: 1,
                repo: Some("/repo".into()),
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
    fn footer_visible_at_165x25() {
        let rows = screen((165, 25), Some(sample()));
        assert!(
            rows.iter().any(|r| r.starts_with("4 tasks · 0 agents")),
            "{rows:#?}"
        );
        assert!(rows[23].ends_with("Esc Esc close"), "{:?}", rows[23]);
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
            rows[22].starts_with("4 tasks · 0 agents · Enter open"),
            "{:?}",
            rows[22]
        );
        let rows = screen((140, 30), Some(sample()));
        assert!(rows[28].starts_with("4 tasks · 0 agents · 0 live"));
        let rows = screen((20, 24), Some(store(&[("a", TaskState::Todo, false)])));
        assert!(rows[22].starts_with("1 task"), "{:?}", rows[22]);
    }

    #[test]
    fn column_keeps_id_and_state_when_the_title_is_cut() {
        let rows = screen((80, 24), Some(sample()));
        assert!(
            rows[3].starts_with("#2 doing ⎇ Move the cache"),
            "{:?}",
            rows[3]
        );
        assert!(
            rows.iter()
                .any(|r| r.starts_with("#1 todo Fix login") && r.contains('…'))
        );
        assert_eq!(rows[4].trim(), "no live agent");
    }

    #[test]
    fn wide_titles_are_cut_by_display_width() {
        let title = "日本語のタイトルですよ";
        let room = 24 - "#1 todo ".len();
        let cut = cut_graphemes(title, room);
        assert!(text_width(&cut) <= room, "{cut:?}");
        assert!(cut.ends_with('…'), "{cut:?}");
        assert_eq!(super::cut_graphemes("short", room), "short");
        let rows = screen((24, 6), Some(store(&[(title, TaskState::Todo, false)])));
        assert!(rows[1].contains('…'), "{:?}", rows[1]);
    }

    #[test]
    fn field_open() {
        let rows = screen_after((80, 24), Some(sample()), "+Fix it");
        assert_eq!(rows[22].trim_end(), "new task: Fix it");
        insta::assert_snapshot!(rows.join("\n"));
    }

    #[test]
    fn delete_confirm() {
        let rows = screen_after((80, 24), Some(sample()), "d");
        assert!(rows[22].starts_with("delete #1?"), "{:?}", rows[22]);
        insta::assert_snapshot!(rows.join("\n"));
    }

    #[test]
    fn worktree_confirm_footer() {
        let rows = screen_after((80, 24), Some(sample()), "s");
        let want =
            "worktree for #1? 2 task worktrees · calculating… · y creates, other keys cancel";
        assert_eq!(rows[22], want);
    }

    #[test]
    fn empty_board_names_the_create_key() {
        let rows = screen((80, 24), Some(store(&[])));
        assert!(
            rows[1].starts_with("no tasks · + creates one"),
            "{:?}",
            rows[1]
        );
    }

    #[test]
    fn an_empty_grid_names_the_key_that_launches_an_agent() {
        let rows = screen((140, 30), Some(sample()));
        let want = "no chat or agent open · a launches one";
        assert!(rows.iter().any(|r| r.contains(want)), "{rows:?}");
    }

    #[test]
    fn footer_keys_name_the_edit_keys() {
        let rows = screen((80, 24), Some(sample()));
        assert!(
            rows[22].contains("Enter open")
                && rows[22].contains("a agent")
                && rows[22].contains("Esc close"),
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
            for keys in ["+", "+abc", "r", "m", "d", "+あいう"] {
                for tasks in [Some(store(&[])), Some(sample())] {
                    screen_after(size, tasks, keys);
                }
            }
        }
    }

    use crate::core::{
        ai::{agents::AgentKey, chat::transcript::LineKind},
        tasks::tail::TailLine,
    };

    fn pane(n: u32) -> AgentKey {
        AgentKey::Chat(PaneId::for_test(n))
    }

    fn mk(n: u32, chip: Chip, status: &str) -> Tile {
        Tile {
            loadout: None,
            lit: false,
            unseen: false,
            key: pane(n),
            chip,
            name: tiles::Name {
                title: match n {
                    1 => "Fix login redirect loop",
                    2 => "Add retry to the sync job",
                    _ => "new chat",
                }
                .to_owned(),
                ..Default::default()
            },
            place: format!("t1 p{n}"),
            usage: Usage::of("claude", "opus"),
            tools: None,
            using: None,
            status: status.into(),
            task: None,
            term: None,
            ask: None,
        }
    }

    fn lines(rows: &[(LineKind, &str)]) -> Vec<TailLine> {
        rows.iter()
            .map(|(kind, text)| TailLine {
                kind: *kind,
                text: (*text).to_owned(),
            })
            .collect()
    }

    /// What the tiles say, by pane number.
    fn source(tile: &Tile, _width: usize, _rows: usize) -> Vec<TailLine> {
        match tile.key.pane().number() {
            1 => lines(&[
                (LineKind::User, "› fix the redirect loop in auth"),
                (LineKind::Assistant, "I will read auth.rs first."),
                (LineKind::Tool, "» read_file src/auth.rs"),
                (LineKind::Tool, "  ok: 212 lines"),
                (LineKind::Assistant, "Found it: the cookie is set twice."),
            ]),
            2 => lines(&[
                (LineKind::User, "› add a retry with backoff"),
                (LineKind::Tool, "» run_shell cargo test"),
            ]),
            4 => lines(&[(LineKind::System, "• 3 files changed, tests green")]),
            _ => Vec::new(),
        }
    }

    fn four() -> Vec<Tile> {
        vec![
            mk(1, Chip::Running, "running 1m12s"),
            mk(2, Chip::Waiting, "waiting 8s"),
            mk(3, Chip::Failed, "failed · 23m"),
            mk(4, Chip::Idle, "idle · 3m ago"),
        ]
    }

    fn paint(size: (u16, u16), tiles: &[Tile]) -> Buffer {
        paint_store(size, tiles, sample())
    }

    fn paint_store(size: (u16, u16), tiles: &[Tile], tasks: Store) -> Buffer {
        let mut app = App::new(size.0, size.1).with_env(Some("/bin/zsh"), None, "/srv/app".into());
        let key = |c, mods| AppEvent::Key(KeyEvent::new(KeyCode::Char(c), mods));
        app.update(key(' ', KeyModifiers::CONTROL));
        app.update(key('B', KeyModifiers::NONE));
        let reply = TasksReply::Loaded(tasks);
        let pane = PaneId::FIRST;
        app.update(AppEvent::LocalMemory(LocalReply::Tasks {
            plain: false,
            other: None,
            pane,
            seq: 1,
            repo: Some("/repo".into()),
            reply,
        }));
        let board = app.board().unwrap();
        let area = Rect::new(0, 0, size.0, size.1);
        let mut buf = Buffer::empty(area);
        let theme = LazaroboxTheme::default();
        TaskBoard::new(&app, board, &theme).draw(area, &mut buf, tiles, &source);
        buf
    }

    fn rows_of(buf: &Buffer) -> Vec<String> {
        let a = buf.area;
        (0..a.height)
            .map(|y| {
                let row: String = (0..a.width).map(|x| buf[(x, y)].symbol()).collect();
                row.trim_end().to_owned()
            })
            .collect()
    }

    /// The first cell of row `y` whose symbol is `symbol`.
    fn at(buf: &Buffer, y: u16, symbol: &str) -> ratatui::buffer::Cell {
        let hit = (0..buf.area.width).find(|x| buf[(*x, y)].symbol() == symbol);
        buf[(hit.unwrap_or_else(|| panic!("no {symbol:?} in row {y}")), y)].clone()
    }

    #[test]
    fn header_bar_names_tasks_agents_live() {
        let buf = paint((140, 30), &four());
        let rows = rows_of(&buf);
        assert!(
            rows[0].starts_with("Supervise · 4 tasks · 4 agents · 3 live"),
            "{:?}",
            rows[0]
        );
        let theme = LazaroboxTheme::default();
        let title = &buf[(0, 0)];
        assert_eq!(title.fg, theme.primary_cyan);
        assert!(title.modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn header_drops_tabs_then_counts_when_narrow() {
        let tiles: Vec<Tile> = (1..=9)
            .map(|n| mk(n, Chip::Idle, "idle · 1m ago"))
            .collect();
        let wide = rows_of(&paint((80, 24), &tiles));
        assert!(wide[0].contains("9 agents"), "{:?}", wide[0]);
        let narrow = rows_of(&paint((30, 24), &tiles));
        assert!(narrow[0].starts_with("Supervise"), "{:?}", narrow[0]);
        assert!(narrow[0].chars().count() <= 30);
    }

    #[test]
    fn the_rows_out_of_view_say_who_needs_the_user() {
        // 80x24 holds two tiles: the failed one is below.
        let mut tiles = four();
        tiles.swap(1, 3);
        let buf = paint((80, 24), &tiles);
        let rows = rows_of(&buf);
        let below = rows.iter().position(|r| r.contains('↓')).unwrap();
        assert!(
            rows[below].ends_with("↓ 2 more · 1 waiting · 1 failed"),
            "{:?}",
            rows[below]
        );
        let theme = LazaroboxTheme::default();
        let arrow = at(&buf, u16::try_from(below).unwrap(), "↓");
        assert_eq!(arrow.fg, theme.warning_orange);
        assert!(!rows.iter().any(|r| r.contains('↑')), "{rows:#?}");
        // Every one in view: no row for them.
        let rows = rows_of(&paint((140, 30), &four()));
        assert!(!rows.iter().any(|r| r.contains('↓')), "{rows:#?}");
    }

    #[test]
    fn an_agent_folded_in_its_task_is_counted_in_view_and_out() {
        // Twelve agents of one task: its line `+7` folds the last ones.
        let list = |task| {
            let tiles: Vec<Tile> = (1..=12)
                .map(|n| {
                    let chip = match n {
                        11 => Chip::Waiting,
                        12 => Chip::Failed,
                        _ => Chip::Idle,
                    };
                    let mut tile = mk(n, chip, "a while");
                    tile.task = Some(TaskId(task));
                    tile
                })
                .collect();
            let rows = rows_of(&paint((140, 12), &tiles));
            let rows = rows[1..11].iter();
            let rows: Vec<String> = rows.map(|r| r.chars().take(40).collect()).collect();
            rows.iter().map(|r| r.trim_end().to_owned()).collect()
        };
        let rows: Vec<String> = list(2);
        assert_eq!(rows[8], "  +7 · 1 waiting · 1 failed", "{rows:#?}");
        let rows: Vec<String> = list(4);
        assert_eq!(rows[9], "↓ 1 waiting · 1 failed", "{rows:#?}");
    }

    #[test]
    fn the_mark_of_a_count_blinks_for_an_agent_it_folds() {
        let shown = |lit| {
            let tiles: Vec<Tile> = (1..=12)
                .map(|n| {
                    let mut tile = mk(n, [Chip::Idle, Chip::Waiting][usize::from(n == 12)], "");
                    tile.task = Some(TaskId(2));
                    tile.lit = lit && n == 12;
                    tile
                })
                .collect();
            paint((140, 12), &tiles)
        };
        let (dark, lit) = (shown(false), shown(true));
        assert_eq!(rows_of(&dark), rows_of(&lit), "the text stays");
        let row = rows_of(&lit)
            .iter()
            .position(|r| r.starts_with("  +7"))
            .unwrap();
        let cells = (0..40).map(|x| (x, u16::try_from(row).unwrap()));
        let cells: Vec<_> = cells.filter(|at| dark[*at] != lit[*at]).collect();
        assert_eq!(cells.len(), 1);
        assert_eq!(lit[cells[0]].symbol(), "+");
        assert!(lit[cells[0]].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn chips_carry_the_state_color_and_waiting_is_bold() {
        let buf = paint((140, 30), &four());
        let theme = LazaroboxTheme::default();
        // Tiles 2 x 2: running, waiting on the first row; failed, idle below.
        let cell = |y: u16, from: u16, sym: &str| {
            let hit = (from..buf.area.width).find(|x| buf[(*x, y)].symbol() == sym);
            buf[(hit.unwrap_or_else(|| panic!("no {sym:?} in {y}")), y)].clone()
        };
        let running = cell(1, 41, "⠋");
        assert_eq!(running.fg, theme.primary_cyan);
        let waiting = cell(1, 90, "!");
        assert_eq!(waiting.fg, theme.warning_orange);
        assert!(waiting.modifier.contains(Modifier::BOLD));
        assert!(!running.modifier.contains(Modifier::BOLD));
        let y = 1 + (30 - 2) / 2;
        assert_eq!(cell(y, 41, "✗").fg, theme.error_red);
        assert_eq!(cell(y, 90, "·").fg, theme.text_muted);
    }

    /// The colour and symbol of each tile's top-left corner, in tile order.
    fn corners(buf: &Buffer) -> Vec<(Color, String)> {
        let a = buf.area;
        let mut found = Vec::new();
        for y in 0..a.height {
            for x in 0..a.width {
                let cell = &buf[(x, y)];
                if matches!(cell.symbol(), "┌" | "┏") {
                    found.push((cell.fg, cell.symbol().to_owned()));
                }
            }
        }
        found
    }

    /// The colour of the `#id` of task `id` in the column.
    fn id_color(buf: &Buffer, id: u32) -> Color {
        let rows = rows_of(buf);
        let head = format!("#{id} ");
        let y = rows.iter().position(|r| r.starts_with(&head)).unwrap();
        buf[(0, u16::try_from(y).unwrap())].fg
    }

    fn muted() -> Color {
        LazaroboxTheme::default().text_muted
    }

    fn grouped(tiles: &[Tile], store: Store) -> (Vec<Color>, Buffer) {
        let buf = paint_store((140, 30), tiles, store);
        (corners(&buf).into_iter().map(|c| c.0).collect(), buf)
    }

    fn three(states: [TaskState; 3], edges: &[(u32, u32)]) -> Store {
        let named = ["one", "two", "three"];
        let tasks: Vec<_> = named.iter().zip(states).map(|(n, s)| (*n, s)).collect();
        linked(&tasks, edges)
    }

    #[test]
    fn tasks_that_wait_on_one_pending_task_share_a_colour_on_tile_and_id() {
        let tiles = [
            agent(1, 1, Chip::Running, "running 1s"),
            agent(2, 2, Chip::Idle, "idle"),
            agent(3, 3, Chip::Failed, "failed"),
        ];
        let store = three([TaskState::Todo; 3], &[(2, 1), (3, 1)]);
        let (colors, buf) = grouped(&tiles, store);
        let theme = LazaroboxTheme::default();
        assert!(theme.group_colors().contains(&colors[0]));
        assert_eq!(colors[0], colors[1]);
        assert_eq!(colors[1], colors[2]);
        for id in 1..=3 {
            assert_eq!(id_color(&buf, id), colors[0], "#{id}");
        }
    }

    #[test]
    fn a_done_blocker_splits_the_group_back_to_muted() {
        let tiles = [
            agent(2, 2, Chip::Running, "running 1s"),
            agent(3, 3, Chip::Running, "running 1s"),
        ];
        let states = [TaskState::Done, TaskState::Todo, TaskState::Todo];
        let (colors, buf) = grouped(&tiles, three(states, &[(2, 1), (3, 1)]));
        assert_eq!(colors, [muted(), muted()]);
        assert_eq!(id_color(&buf, 2), muted(), "state colour, not a group");
    }

    #[test]
    fn two_agents_on_one_task_share_a_colour_with_no_dependencies() {
        let tiles = [
            agent(1, 2, Chip::Running, "running 1s"),
            agent(2, 2, Chip::Idle, "idle"),
            agent(3, 1, Chip::Idle, "idle"),
        ];
        let (colors, buf) = grouped(&tiles, three([TaskState::Todo; 3], &[]));
        assert_eq!(colors[0], colors[1]);
        assert_ne!(colors[0], muted());
        assert_eq!(colors[2], muted());
        assert_eq!(id_color(&buf, 2), colors[0]);
    }

    #[test]
    fn unrelated_agents_chats_with_no_task_and_other_repos_keep_the_muted_border() {
        let tiles = [
            agent(1, 1, Chip::Running, "running 1s"),
            agent(2, 2, Chip::Waiting, "waiting 8s"),
            mk(3, Chip::Failed, "failed"),
        ];
        let (colors, _) = grouped(&tiles, three([TaskState::Todo; 3], &[]));
        assert_eq!(colors, [muted(); 3]);
    }

    #[test]
    fn a_cycle_and_a_deleted_blocker_draw_without_trouble() {
        let tiles = [
            agent(1, 1, Chip::Running, "running 1s"),
            agent(2, 3, Chip::Running, "running 1s"),
        ];
        let (colors, _) = grouped(
            &tiles,
            three([TaskState::Todo; 3], &[(1, 2), (2, 1), (3, 9)]),
        );
        assert_ne!(colors[0], muted(), "the cycle is a group");
        assert_eq!(colors[1], muted(), "a deleted blocker joins nothing");
    }

    #[test]
    fn the_colour_stays_when_states_and_order_change() {
        let store = || three([TaskState::Todo; 3], &[(2, 1), (3, 1)]);
        let tiles = [
            agent(1, 2, Chip::Running, "running 1s"),
            agent(2, 3, Chip::Idle, "idle"),
        ];
        let (before, _) = grouped(&tiles, store());
        let swapped = [
            agent(2, 3, Chip::Failed, "failed"),
            agent(1, 2, Chip::Waiting, "waiting 1s"),
        ];
        let (after, _) = grouped(&swapped, store());
        assert_eq!(before[0], after[0]);
        assert_eq!(before[1], after[1]);
        assert_ne!(before[0], muted());
    }

    #[test]
    fn two_groups_on_the_board_differ() {
        let tiles = [
            agent(1, 2, Chip::Running, "running 1s"),
            agent(2, 4, Chip::Running, "running 1s"),
        ];
        let tasks = [("a", TaskState::Todo); 4];
        let (colors, buf) = grouped(&tiles, linked(&tasks, &[(2, 1), (4, 3)]));
        assert_ne!(colors[0], colors[1]);
        assert_ne!(colors[0], muted());
        assert_ne!(colors[1], muted());
        assert_eq!(id_color(&buf, 3), colors[1]);
    }

    #[test]
    fn the_chip_keeps_the_state_colour_and_waiting_stays_thick() {
        let tiles = [
            agent(1, 1, Chip::Running, "running 1s"),
            agent(2, 2, Chip::Waiting, "waiting 8s"),
        ];
        let store = three([TaskState::Todo; 3], &[(2, 1)]);
        let buf = paint_store((140, 30), &tiles, store);
        let theme = LazaroboxTheme::default();
        let corner = corners(&buf);
        assert_eq!(corner[0].0, corner[1].0, "one group");
        assert_ne!(corner[1].0, theme.warning_orange);
        assert_eq!(corner[1].1, "┏", "waiting is heavy");
        assert_eq!(corner[0].1, "┌");
        let find = |sym: &str| {
            let at = (0..buf.area.width).find(|x| buf[(*x, 1)].symbol() == sym);
            buf[(at.unwrap(), 1)].clone()
        };
        assert_eq!(find("!").fg, theme.warning_orange);
        assert!(find("!").modifier.contains(Modifier::BOLD));
        assert_eq!(find("⠋").fg, theme.primary_cyan);
    }

    #[test]
    fn the_picked_task_row_and_tile_stay_marked_in_a_group() {
        let tiles = [agent(1, 1, Chip::Running, "running 1s")];
        let store = three([TaskState::Todo; 3], &[(2, 1)]);
        let buf = paint_store((140, 30), &tiles, store);
        let cell = buf[(0, 1)].clone();
        assert!(
            cell.modifier.contains(Modifier::REVERSED),
            "task 1 selected"
        );
        assert_ne!(cell.fg, muted());
    }

    #[test]
    fn tile_header_has_title_and_state() {
        let rows = rows_of(&paint((140, 30), &four()));
        let head = "┌ Fix login redirect loop  ⠋ running ─";
        assert!(rows[1].contains(head), "{:?}", rows[1]);
        assert!(!rows[1].contains("claude"), "{:?}", rows[1]);
        let narrow = rows_of(&paint((80, 24), &four()[..1]));
        assert!(narrow[1].contains("running"), "{:?}", narrow[1]);
        assert!(narrow[1].chars().count() <= 80);
    }

    #[test]
    fn the_loadout_chip_follows_the_state_when_there_is_room() {
        let mut tile = mk(1, Chip::Running, "running 1m12s");
        tile.loadout = Some("ro \u{b7} +1 mcp".to_owned());
        let wide = rows_of(&paint((140, 30), std::slice::from_ref(&tile)));
        assert!(
            wide[1].contains("running \u{b7} ro \u{b7} +1 mcp"),
            "{:?}",
            wide[1]
        );
        let narrow = rows_of(&paint((80, 24), std::slice::from_ref(&tile)));
        assert!(narrow[1].contains("running"), "{:?}", narrow[1]);
        assert!(narrow[1].chars().count() <= 80);
        let tiny = rows_of(&paint((80, 10), std::slice::from_ref(&tile)));
        assert!(tiny.iter().all(|r| r.chars().count() <= 80));
    }

    // Review S3: a chip that does not fit is cut with an ellipsis, never
    // dropped.
    #[test]
    fn a_loadout_chip_that_does_not_fit_is_cut_not_dropped() {
        let long = "rw+pane +2 mcp ctx 3";
        for size in [(140, 30), (100, 30), (80, 24), (60, 24)] {
            let mut tile = mk(1, Chip::Running, "running 1m12s");
            tile.loadout = Some(long.to_owned());
            let rows = rows_of(&paint(size, std::slice::from_ref(&tile)));
            let head = rows
                .iter()
                .find(|r| r.contains("running"))
                .unwrap_or_else(|| panic!("{size:?}: {rows:?}"));
            let after = head.split("running").nth(1).unwrap_or_default();
            // Right after the state: the chip whole, or cut with an ellipsis.
            let chip = after
                .trim_start()
                .strip_prefix('\u{b7}')
                .map(str::trim_start);
            let chip = chip
                .and_then(|c| c.split(['\u{2500}', '\u{2510}']).next())
                .map(str::trim_end);
            assert!(
                chip.is_some_and(|c| c == long
                    || (c.ends_with('\u{2026}')
                        && long.starts_with(&c[..c.len() - '\u{2026}'.len_utf8()]))),
                "{size:?}: {head:?}"
            );
            assert!(
                rows.iter()
                    .all(|r| r.chars().count() <= usize::from(size.0))
            );
        }
    }

    #[test]
    fn waiting_tile_keeps_its_wait_and_says_where_to_answer() {
        let buf = paint((140, 30), &four());
        let theme = LazaroboxTheme::default();
        let rows = rows_of(&buf);
        let y = rows
            .iter()
            .position(|r| r.contains("waiting 8s · answer in the chat"))
            .unwrap();
        assert!(!rows[y].contains("y/n"), "{:?}", rows[y]);
        let cell = at(&buf, u16::try_from(y).unwrap(), "8");
        assert_eq!(cell.fg, theme.warning_orange);
        assert!(cell.modifier.contains(Modifier::BOLD));
        let ordinary = rows
            .iter()
            .position(|r| r.contains("running 1m12s"))
            .unwrap();
        let dim = at(&buf, u16::try_from(ordinary).unwrap(), "1");
        assert_eq!(dim.fg, theme.text_muted);
    }

    /// `n` idle tiles, the last one waiting: out of view.
    fn many(n: u32) -> Vec<Tile> {
        (1..=n)
            .map(|i| match i == n {
                true => mk(i, Chip::Waiting, "waiting 8s"),
                false => mk(i, Chip::Idle, "idle · 1m ago"),
            })
            .collect()
    }

    #[test]
    fn header_never_loses_the_waiting_tile() {
        let theme = LazaroboxTheme::default();
        for width in [40, 60, 80] {
            let buf = paint((width, 24), &many(30));
            let row = rows_of(&buf)[0].clone();
            let col = row
                .find("1 waiting")
                .unwrap_or_else(|| panic!("{width}: {row:?}"));
            let cell = &buf[(u16::try_from(row[..col].chars().count()).unwrap(), 0)];
            assert_eq!(cell.fg, theme.warning_orange, "{width}");
            assert!(cell.modifier.contains(Modifier::BOLD), "{width}");
        }
    }

    #[test]
    fn code_rows_paint_their_background_across_the_tile() {
        let tile = mk(2, Chip::Running, "running 1m15s");
        let area = Rect::new(0, 0, 30, 6);
        let mut buf = Buffer::empty(area);
        let app = App::new(80, 24);
        let board = Board::loading(1, "/srv/app".into());
        let theme = LazaroboxTheme::default();
        let src = lines(&[(LineKind::Code, "let x = 1;")]);
        TaskBoard::new(&app, &board, &theme).tile(
            area,
            &tile,
            &src,
            &mut buf,
            (Style::default(), &Shades::new(&theme, None, &[])),
        );
        assert_eq!(buf[(28, 1)].bg, theme.bg_panel);
        assert_eq!(buf[(1, 1)].bg, theme.bg_panel);
    }

    #[test]
    fn cancelled_glyph_is_one_column_of_ascii() {
        assert_eq!(glyph(Chip::Cancelled, 0), '-');
    }

    #[test]
    fn ended_tile_without_a_tail_is_centered() {
        let buf = paint((140, 30), &four());
        let rows = rows_of(&buf);
        let y = rows
            .iter()
            .position(|r| r.contains("failed · 23m"))
            .unwrap();
        let row: Vec<char> = rows[y].chars().collect();
        let text: Vec<char> = "failed · 23m".chars().collect();
        let start = row.windows(text.len()).position(|w| w == text).unwrap();
        // The tile spans columns 40..90.
        let (left, right) = (start - 41, 88 - (start + text.len()));
        assert!(left.abs_diff(right) <= 1, "{left} {right}");
        assert_eq!(
            rows.iter().filter(|r| r.contains("failed · 23m")).count(),
            1
        );
        let theme = LazaroboxTheme::default();
        assert_eq!(
            buf[(u16::try_from(start).unwrap(), u16::try_from(y).unwrap())].fg,
            theme.error_red
        );
    }

    #[test]
    fn tail_is_styled_like_the_chat() {
        let buf = paint((140, 30), &four());
        let theme = LazaroboxTheme::default();
        let rows = rows_of(&buf);
        let find = |needle: &str| {
            u16::try_from(rows.iter().position(|r| r.contains(needle)).unwrap()).unwrap()
        };
        assert_eq!(at(&buf, find("fix the redirect"), "›").fg, theme.text_muted);
        assert_eq!(at(&buf, find("I will read"), "I").fg, Color::Reset);
        let tool = find("read_file");
        assert_eq!(at(&buf, tool, "⎿").fg, theme.info_blue);
        assert!(rows[usize::from(tool)].contains("⎿ read_file src/auth.rs"));
        assert_eq!(
            at(&buf, find("3 files changed"), "•").fg,
            theme.warning_orange
        );
    }

    #[test]
    fn footer_gives_up_pieces_right_to_left() {
        let totals = Totals {
            waiting: 1,
            running: 1,
            idle: 1,
            ended: 1,
            ..Totals::default()
        };
        let full = footer_text(totals, 4, (false, &KEYS_COLUMN), 260);
        assert!(
            full.starts_with("4 tasks · 4 agents · 3 live · 1 waiting: p · Enter open"),
            "{full:?}"
        );
        assert!(full.ends_with("supervise"), "{full:?}");
        let marks = ["waiting", "tasks", "Esc", "agents", "live", "supervise"];
        let mut gone = 0;
        for width in (10..=140).rev() {
            let text = footer_text(totals, 4, (false, &KEYS_COLUMN), width);
            assert!(text.chars().count() <= width, "{width}: {text:?}");
            let kept = marks.iter().take_while(|m| text.contains(**m)).count();
            assert!(marks.len() - kept >= gone, "{width}: pieces came back");
            let beyond = marks[kept..].iter().any(|m| text.contains(*m));
            assert!(
                !beyond,
                "{width}: a piece survives one dropped before it: {text:?}"
            );
            gone = marks.len() - kept;
        }
        let at80 = footer_text(totals, 4, (false, &KEYS_COLUMN), 80);
        assert!(
            at80.contains("Esc") && !at80.contains("supervise"),
            "{at80:?}"
        );
        let at60 = footer_text(totals, 4, (false, &KEYS_COLUMN), 60);
        assert_eq!(at60, "4 tasks · 1 waiting: p · Enter open · Esc Esc close");
        assert_eq!(
            footer_text(totals, 4, (false, &KEYS_COLUMN), 30),
            "4 tasks · 1 waiting: p"
        );
        assert_eq!(
            footer_text(totals, 4, (false, &KEYS_COLUMN), 15),
            "1 waiting: p"
        );
        assert_eq!(
            footer_text(totals, 4, (false, &KEYS_COLUMN), 12),
            "1 waiting"
        );
    }

    #[test]
    fn the_column_footer_keeps_new_at_80() {
        let totals = |waiting| Totals {
            waiting,
            running: 2,
            idle: 1,
            ended: 0,
            ..Totals::default()
        };
        let keys = "Enter open · a agent · o chat · + new · Esc Esc close";
        for (waiting, counts) in [(0, "12 tasks · 3 agents"), (1, "12 tasks · 1 waiting: p")] {
            assert_eq!(
                footer_text(totals(waiting), 12, (false, &KEYS_COLUMN), 80),
                format!("{counts} · {keys}")
            );
        }
    }

    #[test]
    fn footer_hints_follow_the_focus_and_drop_from_the_end() {
        let none = Totals {
            waiting: 0,
            running: 0,
            idle: 0,
            ended: 0,
            ..Totals::default()
        };
        let keys = |tiles| match tiles {
            true => (true, &KEYS_TILES[..]),
            false => (false, &KEYS_COLUMN[..]),
        };
        for (name, tiles, width) in [
            ("footer_column_140", false, 140),
            ("footer_tiles_140", true, 140),
            ("footer_column_80", false, 80),
            ("footer_tiles_80", true, 80),
            ("footer_column_60", false, 60),
        ] {
            let text = footer_text(none, 9, keys(tiles), width);
            assert!(text_width(&text) <= width, "{width}: {text:?}");
            // One Esc only goes back from the tiles; the column needs two.
            let key = if tiles { "Esc back" } else { "Esc Esc close" };
            assert!(text.contains(key), "{width}: {text:?}");
            assert!(tiles != text.contains("close"), "{width}: {text:?}");
            insta::assert_snapshot!(name, text);
        }
        // Where there is room the tiles' footer names `h`, before `Tab tasks`.
        let all = footer_text(none, 9, (true, &KEYS_TILES), 200);
        assert!(all.contains("0-9 go to # · z chat size"), "{all}");
        let wide = footer_text(none, 9, (true, &KEYS_TILES), 140);
        assert!(
            wide.contains("h hand off · Enter open · g its tab · Tab tasks"),
            "{wide}"
        );
        // Handing a result over is named on 80 columns, also with one waiting.
        let waiting = Totals { waiting: 1, ..none };
        for totals in [none, waiting] {
            let text = footer_text(totals, 12, (true, &KEYS_TILES), 80);
            assert!(text.contains("h hand off · "), "{text}");
            assert!(text.ends_with("Esc back"), "{text}");
        }
        for tiles in [false, true] {
            for width in 20..=140 {
                let text = footer_text(none, 9, keys(tiles), width);
                assert!(text_width(&text) <= width, "{width}: {text:?}");
                assert!(!text.contains('…'), "{width}: {text:?}");
                assert!(
                    !text.contains("Esc cl ") && !text.ends_with("Esc c"),
                    "{text:?}"
                );
            }
        }
    }

    #[test]
    fn running_glyph_is_the_spinner_frame() {
        use crate::ui::components::statusline::thinking::spinner;
        assert_eq!(glyph(Chip::Running, 0), spinner(0));
        assert_eq!(glyph(Chip::Running, 3), spinner(3));
        assert_eq!(glyph(Chip::Idle, 3), '·');
    }

    #[test]
    fn worker_tile_shows_its_status() {
        let tile = mk(2, Chip::Running, "running 1m15s");
        let area = Rect::new(0, 0, 30, 6);
        let mut buf = Buffer::empty(area);
        let app = App::new(80, 24);
        let board = Board::loading(1, "/srv/app".into());
        let theme = LazaroboxTheme::default();
        TaskBoard::new(&app, &board, &theme).tile(
            area,
            &tile,
            &[],
            &mut buf,
            (Style::default(), &Shades::new(&theme, None, &[])),
        );
        assert!(
            rows_of(&buf)[4].contains("running 1m15s"),
            "{:?}",
            rows_of(&buf)
        );
    }

    #[test]
    fn tiles_never_panic_down_to_1x1() {
        for size in [
            (1, 1),
            (2, 1),
            (1, 2),
            (10, 2),
            (30, 3),
            (47, 5),
            (60, 1),
            (80, 7),
            (29, 8),
        ] {
            for count in [0, 1, 4] {
                let tiles = four();
                paint(size, &tiles[..count]);
            }
        }
    }

    #[test]
    fn supervise_snapshots() {
        for (size, count) in [
            ((80, 24), 1),
            ((80, 24), 3),
            ((80, 24), 4),
            ((140, 30), 3),
            ((140, 30), 4),
            ((165, 25), 1),
            ((165, 25), 3),
            ((165, 25), 4),
        ] {
            let rows = rows_of(&paint(size, &four()[..count]));
            assert!(
                rows.iter()
                    .all(|r| r.chars().count() <= usize::from(size.0))
            );
            let name = format!("supervise_{}x{}_{count}", size.0, size.1);
            insta::assert_snapshot!(name, rows.join("\n"));
        }
    }

    #[test]
    fn task_column_colors_the_state_word() {
        let buf = paint((140, 30), &[]);
        let theme = LazaroboxTheme::default();
        let rows = rows_of(&buf);
        let state_cell = |word: &str| {
            let y = rows
                .iter()
                .position(|r| r.contains(&format!(" {word} ")))
                .unwrap();
            let x = rows[y].find(word).unwrap();
            buf[(u16::try_from(x).unwrap(), u16::try_from(y).unwrap() + 1 - 1)].fg
        };
        assert_eq!(state_cell("todo"), theme.text_muted);
        assert_eq!(state_cell("doing"), theme.primary_cyan);
        assert_eq!(state_cell("review"), theme.warning_orange);
        assert_eq!(state_cell("done"), theme.success_green);
    }

    fn agent(n: u32, task: u32, chip: Chip, status: &str) -> Tile {
        let mut tile = mk(n, chip, status);
        tile.task = Some(TaskId(task));
        tile.name.number = format!("#{task}");
        tile
    }

    /// The column rows of a 140x30 board, cut at the grid.
    fn column_rows(tiles: &[Tile]) -> Vec<String> {
        let rows = rows_of(&paint((140, 30), tiles));
        rows.iter()
            .map(|r| r.chars().take(36).collect::<String>().trim_end().to_owned())
            .collect()
    }

    #[test]
    fn the_column_has_a_row_per_agent_with_its_place_kind_and_state() {
        let mut term = agent(3, 2, Chip::Running, "running 5s");
        term.term = Some("claude");
        term.place = "t2 p3".to_owned();
        let tiles = [agent(1, 2, Chip::Running, "running 1m12s"), term];
        let rows = column_rows(&tiles);
        let at = rows.iter().position(|r| r.starts_with("#2 doing")).unwrap();
        assert_eq!(rows[at + 1], "  t1 p1 chat running 1m12s");
        assert_eq!(rows[at + 2], "  t2 p3 claude running 5s");
        assert!(!rows.iter().any(|r| r.contains('+')), "{rows:?}");
    }

    #[test]
    fn ended_agents_keep_their_row_like_their_tile() {
        let tiles = [
            agent(1, 2, Chip::Running, "running 5s"),
            agent(2, 2, Chip::Done, "done · 9s"),
            agent(3, 2, Chip::Failed, "failed · 2m"),
        ];
        let rows = column_rows(&tiles);
        let at = rows
            .iter()
            .position(|r| r.starts_with("#2 ✗ doing"))
            .unwrap();
        assert_eq!(rows[at + 2], "  t1 p2 chat done · 9s");
        assert_eq!(rows[at + 3], "  t1 p3 chat failed · 2m");
    }

    #[test]
    fn rows_that_do_not_fit_collapse_into_a_count() {
        let tiles: Vec<Tile> = (1..=40)
            .map(|n| agent(n, 1, Chip::Idle, "idle · 1m ago"))
            .collect();
        let rows = column_rows(&tiles);
        let shown = rows.iter().filter(|r| r.starts_with("  t1 p")).count();
        assert!(shown < 40, "{rows:?}");
        assert!(rows.contains(&format!("  +{}", 40 - shown)), "{rows:?}");
        let narrow = rows_of(&paint((80, 24), &tiles));
        assert!(narrow.iter().all(|r| r.chars().count() <= 80));
    }

    /// The top border of `tile` at `width` columns.
    fn border(tile: &Tile, width: u16) -> String {
        rows_of(&alone(tile, (width, 6), &[]))[0].clone()
    }

    /// `tile` by itself.
    fn alone(tile: &Tile, (width, height): (u16, u16), tail: &[TailLine]) -> Buffer {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let app = App::new(80, 24);
        let board = Board::loading(1, "/srv/app".into());
        let theme = LazaroboxTheme::default();
        let look = (Style::default(), &Shades::new(&theme, None, &[]));
        TaskBoard::new(&app, &board, &theme).tile(area, tile, tail, &mut buf, look);
        buf
    }

    fn spent(mut tile: Tile, tokens: u64) -> Tile {
        tile.usage = Usage::of("ollama", "qwen3:14b");
        tile.usage.spent.tokens = Some(tokens);
        tile
    }

    #[test]
    fn a_tile_says_whose_it_is_and_what_it_used_over_its_status() {
        let tile = spent(mk(1, Chip::Running, "running 1m12s"), 12_400);
        let tail = lines(&[(LineKind::Assistant, "word"); 5]);
        let buf = alone(&tile, (40, 8), &tail);
        let rows = rows_of(&buf);
        assert!(rows[3].starts_with("│word "), "{rows:#?}");
        assert!(rows[5].starts_with("│⬡ Local · qwen3:14b · 12.4k tok "));
        assert!(rows[6].starts_with("│running 1m12s "), "{rows:#?}");
        // The name in the colour of the provider, the rest dim.
        let theme = LazaroboxTheme::default();
        assert_eq!(at(&buf, 5, "L").fg, theme.ai_purple);
        assert_eq!(at(&buf, 5, "q").fg, theme.text_muted);
    }

    #[test]
    fn in_a_low_tile_it_goes_after_the_status_which_is_never_cut_for_it() {
        let tile = spent(mk(1, Chip::Running, "running 1m12s"), 12_400);
        let last = |tile: &Tile, width| rows_of(&alone(tile, (width, 6), &[]))[4].clone();
        for (width, want) in [
            (60, "│running 1m12s · ⬡ Local · qwen3:14b · 12.4k tok"),
            (38, "│running 1m12s · ⬡ Local · 12.4k tok "),
            (30, "│running 1m12s · ⬡ 12.4k tok "),
            (28, "│running 1m12s · ⬡ "),
        ] {
            let row = last(&tile, width);
            assert!(row.starts_with(want), "{width}: {row}");
            assert_eq!(text_width(&row), usize::from(width), "{row}");
        }
        let mut asks = spent(mk(1, Chip::Waiting, "waiting 8s"), 9);
        asks.ask = None;
        let row = last(&asks, 34);
        assert!(row.contains("waiting 8s · answer in the chat"), "{row}");
        for width in 0..40 {
            for height in 1..12 {
                alone(&tile, (width, height), &[]);
            }
        }
    }

    #[test]
    fn an_ended_tile_with_nothing_to_tail_says_it_on_its_last_row() {
        let tile = spent(mk(3, Chip::Failed, "failed · 23m"), 900);
        for height in [6, 9] {
            let rows = rows_of(&alone(&tile, (44, height), &[]));
            let last = &rows[usize::from(height) - 2];
            assert!(
                last.starts_with("│⬡ Local · qwen3:14b · 900 tok "),
                "{last}"
            );
            let status = rows.iter().filter(|r| r.contains("failed · 23m"));
            assert_eq!(status.count(), 1, "{rows:#?}");
        }
    }

    fn called(mut tile: Tile) -> Tile {
        let tool = |name: &str, server, done, running| ToolUse {
            name: name.to_owned(),
            server,
            done,
            failed: 0,
            running,
            ..ToolUse::default()
        };
        tile.tools = Some(vec![
            tool("read_file", false, 6, false),
            tool("grep", false, 1, true),
            tool("github", true, 0, false),
        ]);
        tile
    }

    #[test]
    fn a_tile_says_what_it_called_over_its_usage() {
        let tile = called(spent(mk(1, Chip::Running, "running 1m12s"), 12_400));
        let tail = lines(&[(LineKind::Assistant, "word"); 9]);
        let buf = alone(&tile, (60, 9), &tail);
        let rows = rows_of(&buf);
        assert!(rows[4].starts_with("│word "), "{rows:#?}");
        assert!(rows[5].starts_with("│⚙ ▸ grep ×1 · read_file ×6 · MCP github "));
        assert!(rows[6].starts_with("│⬡ Local "), "{rows:#?}");
        let theme = LazaroboxTheme::default();
        let (runs, unused) = (at(&buf, 5, "g"), at(&buf, 5, "M"));
        assert_eq!(runs.fg, theme.primary_cyan);
        assert!(runs.modifier.contains(Modifier::BOLD));
        assert!(unused.modifier.contains(Modifier::DIM));
        assert_eq!(at(&buf, 5, "f").modifier, Modifier::empty());
    }

    #[test]
    fn a_tile_and_its_row_in_the_list_say_the_call_that_runs() {
        let mut tile = agent(1, 1, Chip::Running, "running 44s");
        tile.using = Some(("grep".to_owned(), std::time::Duration::from_secs(3)));
        let rows = rows_of(&alone(&tile, (60, 9), &[]));
        assert!(rows[7].starts_with("│running 44s · using grep 3s "));
        let low = rows_of(&alone(&tile, (60, 4), &[]));
        assert!(!low.concat().contains("using"), "{low:#?}");
        let list = column_rows(&[tile]);
        let mine = list.iter().filter(|r| r.contains("running 44s"));
        let mine: Vec<_> = mine.collect();
        assert_eq!(mine.len(), 1, "no line more");
        assert!(mine[0].contains("running 44s · using g"), "{mine:?}");
    }

    #[test]
    fn the_tools_give_way_on_a_low_tile_and_to_the_question() {
        let has = |tile: &Tile, height| {
            let rows = rows_of(&alone(tile, (40, height), &[]));
            rows.iter().any(|r| r.contains('⚙'))
        };
        let tile = called(spent(mk(1, Chip::Running, "running 5s"), 9));
        assert!(has(&tile, 8));
        assert!(!has(&tile, 7), "its usage has no row of its own either");
        let mut asks = called(spent(mk(1, Chip::Waiting, "waiting 5s"), 9));
        asks.ask = Some(tiles::TileAsk {
            id: 1,
            full_view: false,
            summary: Some("git status · run in pane 3 (/srv/app/one/two)".to_owned()),
        });
        assert!(!has(&asks, 8), "two rows of question");
        assert!(has(&asks, 10));
    }

    #[test]
    fn the_tools_never_change_how_a_question_is_drawn() {
        let mut bare = spent(mk(1, Chip::Waiting, "waiting 5s"), 9);
        bare.ask = Some(tiles::TileAsk {
            id: 1,
            full_view: false,
            summary: Some("git log --oneline --all · run in pane 3 (/srv/app)".to_owned()),
        });
        let full = called(bare.clone());
        let asked = |tile: &Tile, size| {
            let buf = alone(tile, size, &[]);
            let orange = LazaroboxTheme::default().warning_orange;
            let mut cells = buf.area.positions().filter(|p| buf[*p].fg == orange);
            let first = cells.next();
            (
                first,
                cells
                    .map(|p| buf[p].symbol().to_owned())
                    .collect::<String>(),
            )
        };
        for width in 20..70 {
            for height in 3..16 {
                let size = (width, height);
                assert_eq!(asked(&bare, size), asked(&full, size), "{size:?}");
            }
        }
    }

    #[test]
    fn an_ended_tile_keeps_what_it_called() {
        let tile = called(spent(mk(3, Chip::Failed, "failed · 23m"), 900));
        let rows = rows_of(&alone(&tile, (60, 9), &[]));
        assert!(rows[6].starts_with("│⚙ ▸ grep "), "{rows:#?}");
        assert!(rows.iter().any(|r| r.contains("failed · 23m")), "{rows:#?}");
    }

    #[test]
    fn each_mark_of_a_provider_takes_one_cell_and_pushes_nothing() {
        use crate::core::ai::chat::provider::Provider;
        for provider in Provider::ALL {
            let mut tile = mk(1, Chip::Running, "running 5s");
            tile.usage.provider = Some(provider);
            let buf = alone(&tile, (40, 8), &[]);
            assert_eq!(buf[(1, 5)].symbol(), provider.glyph().to_string());
            assert_eq!(buf[(2, 5)].symbol(), " ", "{provider:?}");
            assert_ne!(buf[(3, 5)].symbol(), " ", "{provider:?}");
        }
    }

    #[test]
    fn the_header_says_whose_the_agents_are_after_who_needs_the_user() {
        let mut tiles = four();
        tiles[0] = spent(tiles[0].clone(), 12_400);
        let head = |width| rows_of(&paint((width, 24), &tiles))[0].clone();
        assert_eq!(
            head(140).trim_end(),
            "Supervise · 4 tasks · 4 agents · 3 live · 1 waiting · ✻ Claude 3 · ⬡ Local 1 \
             · these agents: 12.4k tok · 3 no data"
        );
        let mid = head(80);
        assert!(
            mid.trim_end()
                .ends_with(" · 1 waiting · ✻ Claude 3 · ⬡ Local 1")
        );
        assert_eq!(
            head(66).trim_end(),
            "Supervise · 4 tasks · 4 agents · 3 live · 1 waiting · ✻ 3 · ⬡ 1"
        );
    }

    #[test]
    fn the_border_gives_up_the_loadout_then_the_title() {
        let mut tile = agent(1, 12, Chip::Waiting, "waiting 8s");
        tile.loadout = Some("ro +1 mcp".to_owned());
        let at = |width| border(&tile, width);
        assert_eq!(
            at(56),
            "┏ #12 Fix login redirect loop  ! waiting · ro +1 mcp ━━┓"
        );
        assert_eq!(at(48), "┏ #12 Fix login redirect loop  ! waiting · ro… ┓");
        assert_eq!(at(40), "┏ #12 Fix login redire…  ! waiting · … ┓");
        for width in 28..80 {
            let row = at(width);
            assert!(row.starts_with("┏ #12 F"), "{width}: {row}");
            assert!(row.contains("  ! waiting "), "{width}: {row}");
            assert_eq!(text_width(&row), usize::from(width), "{row}");
        }
    }

    #[test]
    fn the_project_of_another_repository_goes_after_the_title() {
        let mut tile = agent(1, 12, Chip::Running, "running 8s");
        tile.name.project = "my-long-api…".to_owned();
        assert!(
            border(&tile, 60).starts_with("┌ my-long-api… #12 Fix login redirect loop  ⠋ running")
        );
        assert!(border(&tile, 36).starts_with("┌ my-long-api… #12 Fix…  ⠋ running"));
        for width in 28..80 {
            let row = border(&tile, width);
            assert!(row.contains("#12") && row.contains("⠋ running "), "{row}");
        }
    }

    #[test]
    fn a_waiting_tile_shows_what_it_asks_before_what_it_said() {
        let mut tile = agent(1, 1, Chip::Waiting, "waiting 1m39s");
        let ask = |summary: &str, full_view| {
            Some(tiles::TileAsk {
                id: 1,
                full_view,
                summary: Some(summary.to_owned()),
            })
        };
        tile.ask = ask(
            "run in pane 6 (~/my-site-1) · git log --oneline --all",
            true,
        );
        let rows = rows_of(&paint((80, 14), std::slice::from_ref(&tile)));
        let inner: Vec<&str> = (rows[2..12].iter())
            .map(|r| r.split('┃').nth(1).unwrap().trim_end())
            .collect();
        assert_eq!(inner[0], "run in pane 6 (~/my-site-1) · git log --oneline");
        assert_eq!(inner[1], "--all");
        assert_eq!(inner[2], "› fix the redirect loop in auth");
        assert_eq!(inner[9], "waiting 1m39s · answer in the chat");
        // Long: cut with a mark, and never the whole tile.
        tile.ask = ask(&"word ".repeat(90), false);
        let rows = rows_of(&paint((80, 14), std::slice::from_ref(&tile)));
        assert_eq!(rows.iter().filter(|r| r.contains("word")).count(), 4);
        assert!(rows[5].contains('…'), "{rows:#?}");
        assert!(rows[11].contains("answer in the chat"), "{rows:#?}");
    }

    #[test]
    fn the_column_never_panics_at_tiny_sizes_with_many_agents() {
        let tiles: Vec<Tile> = (1..=10)
            .map(|n| agent(n, 1 + n % 3, Chip::Idle, "idle · 1m ago"))
            .collect();
        for height in 1..=6 {
            for width in 0..=40 {
                let rows = rows_of(&paint((width, height), &tiles));
                assert!(rows.iter().all(|r| r.chars().count() <= usize::from(width)));
            }
        }
    }

    /// Tasks `(title, state)` with `edges` as `(task, blocker)`.
    fn linked(tasks: &[(&str, TaskState)], edges: &[(u32, u32)]) -> Store {
        let plain: Vec<(&str, TaskState, bool)> =
            tasks.iter().map(|(t, s)| (*t, *s, false)).collect();
        let mut store = store(&plain);
        for (task, blocker) in edges {
            let at = usize::try_from(task - 1).unwrap();
            store.tasks[at].blocked_by.push(TaskId(*blocker));
        }
        store
    }

    /// The row that follows the task row that starts with `head`.
    fn after_task(rows: &[String], head: &str) -> String {
        let at = rows.iter().position(|r| r.starts_with(head)).unwrap();
        rows[at + 1].clone()
    }

    #[test]
    fn waiting_80() {
        let store = linked(
            &[("a", TaskState::Doing), ("b", TaskState::Todo)],
            &[(2, 1)],
        );
        let rows = screen((80, 24), Some(store));
        assert_eq!(after_task(&rows, "#2 todo"), "  waiting on #1");
        assert!(
            !rows
                .iter()
                .any(|r| r.starts_with("  no live agent") && r.contains("#1"))
        );
        let free = screen(
            (80, 24),
            Some(linked(
                &[("a", TaskState::Doing), ("b", TaskState::Todo)],
                &[],
            )),
        );
        assert_eq!(after_task(&free, "#2 todo"), "  no live agent");
    }

    #[test]
    fn waiting_deleted() {
        let store = linked(&[("a", TaskState::Todo)], &[(1, 9)]);
        let rows = screen((80, 24), Some(store));
        assert_eq!(after_task(&rows, "#1 todo"), "  waiting on #9 (deleted)");
    }

    #[test]
    fn waiting_closed() {
        let mut store = linked(
            &[("a", TaskState::Doing), ("b", TaskState::Todo)],
            &[(2, 1)],
        );
        store.tasks[0]
            .extra
            .insert("pr_seen".to_owned(), "closed".into());
        let rows = screen((80, 24), Some(store));
        assert_eq!(after_task(&rows, "#2 todo"), "  waiting on #1 (closed)");
    }

    #[test]
    fn waiting_cycle() {
        let store = linked(
            &[("a", TaskState::Todo), ("b", TaskState::Todo)],
            &[(1, 2), (2, 1)],
        );
        let rows = screen((80, 24), Some(store));
        assert_eq!(after_task(&rows, "#1 todo"), "  blocked \u{b7} cycle");
        assert_eq!(after_task(&rows, "#2 todo"), "  blocked \u{b7} cycle");
    }

    #[test]
    fn waiting_before_agents_row_cap() {
        let tiles: Vec<Tile> = (1..=40).map(|n| agent(n, 1, Chip::Idle, "idle")).collect();
        let tasks = [("a", TaskState::Todo), ("b", TaskState::Todo)];
        let shown = |store: Store| {
            let rows = rows_of(&paint_store((140, 30), &tiles, store));
            let rows: Vec<String> = rows.iter().map(|r| r.chars().take(36).collect()).collect();
            (
                rows.iter()
                    .filter(|r| r.trim_end().starts_with("  t1 p"))
                    .count(),
                rows,
            )
        };
        let (free, _) = shown(linked(&tasks, &[]));
        let (waiting, rows) = shown(linked(&tasks, &[(1, 2)]));
        assert_eq!(waiting + 1, free, "the waiting row takes one agent row");
        assert_eq!(after_task(&rows, "#1 todo").trim_end(), "  waiting on #2");
        assert!(rows.iter().any(|r| r.trim_end().starts_with("  +")));
    }

    #[test]
    fn waiting_never_panics_at_tiny_sizes() {
        let store = linked(
            &[
                ("a", TaskState::Todo),
                ("b", TaskState::Todo),
                ("c", TaskState::Todo),
            ],
            &[(1, 2), (2, 1), (3, 9), (3, 1)],
        );
        for height in 1..=6 {
            for width in 0..=40 {
                let rows = screen((width, height), Some(store.clone()));
                assert!(rows.iter().all(|r| r.chars().count() <= usize::from(width)));
            }
        }
    }

    #[test]
    fn the_picker_never_overflows_at_any_size() {
        let store = linked(
            &[
                ("a", TaskState::Todo),
                ("b", TaskState::Doing),
                ("c", TaskState::Todo),
            ],
            &[(1, 9), (1, 2)],
        );
        let sizes = [(80, 24), (1, 1), (2, 1), (1, 2), (10, 2), (5, 2), (10, 1)];
        for size in sizes {
            let rows = screen_after(size, Some(store.clone()), "b");
            assert!(
                rows.iter()
                    .all(|r| r.chars().count() <= usize::from(size.0)),
                "{size:?}: {rows:?}"
            );
        }
        let rows = screen_after((80, 24), Some(store), "b");
        assert!(
            rows.iter().any(|r| r.starts_with("#1 waits on: ")),
            "{rows:#?}"
        );
    }

    #[test]
    fn the_waiting_row_counts_in_the_row_cap() {
        let tasks = [("a", TaskState::Todo), ("b", TaskState::Todo)];
        for count in 1..=40 {
            let tiles: Vec<Tile> = (1..=count)
                .map(|n| agent(n, 1, Chip::Idle, "idle"))
                .collect();
            let rows = rows_of(&paint_store((140, 30), &tiles, linked(&tasks, &[(1, 2)])));
            let rows: Vec<String> = rows.iter().map(|r| r.chars().take(36).collect()).collect();
            let shown = rows
                .iter()
                .filter(|r| r.trim_end().starts_with("  t1 p"))
                .count();
            let hidden: usize = rows
                .iter()
                .filter_map(|r| r.trim_end().strip_prefix("  +"))
                .filter_map(|n| n.parse::<usize>().ok())
                .sum();
            assert_eq!(shown + hidden, count as usize, "{count}: {rows:?}");
            assert_eq!(
                after_task(&rows, "#1 todo").trim_end(),
                "  waiting on #2",
                "{count}"
            );
        }
    }
}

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
        ("👨\u{200d}👩\u{200d}👧 x", 3, "👨\u{200d}👩\u{200d}👧…"),
        ("👨\u{200d}👩\u{200d}👧 x", 5, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 7, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 20, "👨\u{200d}👩\u{200d}👧 x"),
        ("❤\u{fe0f} ab", 0, ""),
        ("❤\u{fe0f} ab", 1, "…"),
        ("❤\u{fe0f} ab", 2, "…"),
        ("❤\u{fe0f} ab", 3, "❤\u{fe0f}…"),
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
        ("a\u{1}b\tc", 2, "a…"),
        ("a\u{1}b\tc", 3, "a\u{1}…"),
        ("a\u{1}b\tc", 5, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 7, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 20, "a\u{1}b\tc"),
    ];

    #[test]
    fn output_is_pinned() {
        for (text, room, want) in CASES {
            assert_eq!(cut_graphemes(text, *room), *want, "{text:?} in {room}");
        }
    }
}
