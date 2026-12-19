//! The board's geometry, paging and order. Pure: the screen asks, the app and
//! the widget answer from it.

use std::{
    cmp::Reverse,
    time::{Duration, Instant},
};

use super::{
    Task, TaskId, TaskState,
    launch::{End, Term},
};
use crate::core::ai::loadout::view::TILE_NOT_APPLIED;
use crate::core::{
    ai::{
        agents::{AgentKey, AgentRow, AgentState, elapsed_text, fits_in},
        chat::wrap::{text_width, wrap_words},
        sanitize,
    },
    layout::{Axis, PaneId, Rect, Separator},
    width::cut_graphemes,
};

/// The narrowest task column; below twice this the column takes the width.
const COLUMN_MIN: u16 = 24;
const COLUMN_MAX: u16 = 40;
/// The smallest tile: fewer columns or rows are used before a smaller one.
const TILE_W: u16 = 28;
const TILE_H: u16 = 6;
/// The narrowest chat beside the board: less cuts a command question.
const CHAT_MIN: u16 = 49;

/// The rows of the list and of the chat under it: with fewer the chat goes to
/// the side. The chat holds a command question and its input line in these.
const LIST_MIN: u16 = 5;
const CHAT_H: u16 = 14;

/// Where the parts of the board go inside the tab body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Areas {
    pub header: Rect,
    pub column: Rect,
    pub grid: Rect,
    pub footer: Rect,
}

/// Splits `body`: the header is its first row, the footer its last, the
/// column its left third.
pub fn areas(body: Rect) -> Areas {
    let footer = body.height.min(1);
    let header = (body.height - footer).min(1);
    let height = body.height - footer - header;
    let column = match body.width < 2 * COLUMN_MIN {
        true => body.width,
        false => (body.width / 3).clamp(COLUMN_MIN, COLUMN_MAX),
    };
    let part = |x: u16, width: u16, y: u16, height: u16| Rect {
        x: body.x + x,
        y: body.y + y,
        width,
        height,
    };
    Areas {
        header: part(0, body.width, 0, header),
        column: part(0, column, header, height),
        grid: part(column, body.width - column, header, height),
        footer: part(0, body.width, header + height, footer),
    }
}

/// Where the board and the chat beside it go inside the tab body.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Beside {
    /// Down to its footer row while the chat takes the body.
    pub board: Rect,
    /// Where the board puts its own parts.
    pub parts: Areas,
    /// `None` while there is only room for the board.
    pub chat: Option<Rect>,
    /// The row over the chat that names it; with no height when there is none.
    pub head: Rect,
    pub separator: Option<Separator>,
}

/// Splits `body` with a chat open. In order: one side at a time, with the keys
/// deciding which, when it is too narrow for both, and the chat alone also when
/// it is `zoomed`; the chat under the list, which takes `rows` rows up to half
/// of its column; at the side when the column is too low. The footer row always
/// stays.
pub fn beside(body: Rect, chat_has_keys: bool, zoomed: bool, rows: usize) -> Beside {
    let fits = body.width > COLUMN_MIN + TILE_W + CHAT_MIN;
    if !fits || chat_has_keys && zoomed {
        let footer = areas(body).footer;
        let height = body.height - footer.height;
        let panel = chat_has_keys.then(|| headed(Rect { height, ..body }));
        let board = if chat_has_keys { footer } else { body };
        return Beside {
            board,
            parts: areas(board),
            chat: panel.map(|p| p.1),
            head: panel.map_or(Rect::default(), |p| p.0),
            separator: None,
        };
    }
    if areas(body).column.height > LIST_MIN + CHAT_H {
        return stacked(body, rows);
    }
    let width = (body.width * 2 / 5).max(CHAT_MIN);
    let left = body.width - width - 1;
    let x = body.x + left;
    let line = Separator {
        axis: Axis::X,
        x,
        y: body.y,
        len: body.height,
    };
    let part = |(x, width)| Rect { x, width, ..body };
    let (head, chat) = headed(part((x + 1, width)));
    let board = part((body.x, left));
    Beside {
        board,
        parts: areas(board),
        chat: Some(chat),
        head,
        separator: Some(line),
    }
}

/// The list over the chat, in a column with an empty one after it, and the
/// tiles in the rest.
fn stacked(body: Rect, rows: usize) -> Beside {
    let mut parts = areas(body);
    let left = (body.width / 8 * 3 + body.width % 8 * 3 / 8).max(CHAT_MIN + 1);
    let all = parts.column;
    let most = (all.height / 2).min(all.height - 1 - CHAT_H);
    let height = u16::try_from(rows).unwrap_or(most).clamp(1, most);
    let width = left - 1;
    parts.column = Rect {
        width,
        height,
        ..all
    };
    parts.grid.x = body.x + left;
    parts.grid.width = body.width - left;
    let (head, chat) = headed(Rect {
        y: all.y + height,
        width,
        height: all.height - height,
        ..all
    });
    Beside {
        board: body,
        parts,
        chat: Some(chat),
        head,
        separator: None,
    }
}

/// The header row of `panel`, unless it is too short, and the rest of it.
fn headed(panel: Rect) -> (Rect, Rect) {
    let row = u16::from(panel.height >= TILE_H);
    let (y, height) = (panel.y + row, panel.height - row);
    (
        Rect {
            height: row,
            ..panel
        },
        Rect { y, height, ..panel },
    )
}

/// The header of the panel, `#1 Blog models · my-site · ! waiting 12s`, from
/// `who` (`#1 ` or nothing), the title, the project and the state. The title
/// is cut to 12 columns, then the project goes; the rest stays whole. With no
/// project there is none to name.
pub fn panel_head([who, title, project, state]: [&str; 4], width: usize) -> String {
    let room = |tail: &str| width.saturating_sub(text_width(who) + text_width(tail));
    let mut tail = format!(" · {project} · {state}");
    if project.is_empty() || room(&tail) < text_width(title).min(12) {
        tail = format!(" · {state}");
    }
    format!("{who}{}{tail}", cut_graphemes(title, room(&tail)))
}

impl Areas {
    /// How many tiles fit at once.
    pub fn per_page(&self) -> usize {
        usize::from(self.grid.width / TILE_W) * usize::from(self.grid.height / TILE_H)
    }
}

impl Areas {
    /// The rectangle of each of the `count` tiles of a page, row by row. The
    /// columns and rows are chosen for `count` (never more than fit at the
    /// minimum tile size) and share the whole grid; a last row that is not
    /// full leaves its end empty. Empty when not even one tile fits.
    pub fn cells(&self, count: usize) -> Vec<Rect> {
        let (max_cols, max_rows) = (self.grid.width / TILE_W, self.grid.height / TILE_H);
        let count = count.min(usize::from(max_cols) * usize::from(max_rows));
        if count == 0 {
            return Vec::new();
        }
        let (max_cols, max_rows) = (usize::from(max_cols), usize::from(max_rows));
        let side = (1..=count).find(|n| n * n >= count).unwrap_or(1);
        let cols = side.max(count.div_ceil(max_rows)).min(max_cols);
        let rows = count.div_ceil(cols);
        // `n` of `parts` equal slices of `total`: where slice `i` starts.
        let at = |total: u16, parts: usize, i: usize| {
            u16::try_from(usize::from(total) * i / parts).unwrap_or(total)
        };
        (0..count)
            .map(|n| {
                let (row, col) = (n / cols, n % cols);
                let (x0, x1) = (
                    at(self.grid.width, cols, col),
                    at(self.grid.width, cols, col + 1),
                );
                let (y0, y1) = (
                    at(self.grid.height, rows, row),
                    at(self.grid.height, rows, row + 1),
                );
                Rect {
                    x: self.grid.x + x0,
                    y: self.grid.y + y0,
                    width: x1 - x0,
                    height: y1 - y0,
                }
            })
            .collect()
    }
}

/// What a tile says of its agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Waiting,
    Running,
    Idle,
    Failed,
    Done,
    Cancelled,
}

impl Chip {
    pub fn of(state: AgentState) -> Chip {
        match state {
            AgentState::Waiting => Chip::Waiting,
            AgentState::Working => Chip::Running,
            AgentState::Idle => Chip::Idle,
            AgentState::Done => Chip::Done,
            AgentState::Cancelled => Chip::Cancelled,
            AgentState::Failed | AgentState::TimedOut => Chip::Failed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Chip::Waiting => "waiting",
            Chip::Running => "running",
            Chip::Idle => "idle",
            Chip::Failed => "failed",
            Chip::Done => "done",
            Chip::Cancelled => "cancelled",
        }
    }

    /// Waiting, running, idle, then every ended state.
    fn rank(self) -> u8 {
        match self {
            Chip::Waiting => 0,
            Chip::Running => 1,
            Chip::Idle => 2,
            Chip::Failed | Chip::Done | Chip::Cancelled => 3,
        }
    }
}

/// What an agent is called wherever it shows: its task, `#1 Blog models`, or
/// the title of its chat when it has none.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Name {
    /// The project of a task of another repository; empty for this board's.
    pub project: String,
    /// `#1`, with the worker after it: `#1 w2`. Empty for a chat of no task.
    pub number: String,
    pub title: String,
}

impl Name {
    /// `#1`, or `my-api #3` for a task of another repository.
    pub fn who(&self) -> String {
        format!("{} {}", self.project, self.number)
            .trim()
            .to_owned()
    }

    /// [`Self::who`], or `the chat` with no task: for notices, which never
    /// hold a title.
    pub fn short(&self) -> String {
        match self.who() {
            who if who.is_empty() => "the chat".to_owned(),
            who => who,
        }
    }

    /// `#1 Blog models`.
    pub fn full(&self) -> String {
        format!("{} {}", self.who(), self.title).trim().to_owned()
    }
}

/// One agent of the grid. It holds who the agent is and its chip, never a line
/// of what it said: the tail is read at draw time and kept by no one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Tile {
    pub key: AgentKey,
    pub chip: Chip,
    /// What the agent is called: the app knows its task and its chat.
    pub name: Name,
    /// Where the agent is: `t1 p2`, `t1 p2 w3`; `p2` for a pane no tab holds.
    /// The task column shows it under the task.
    pub place: String,
    /// `engine · model`, as the agents panel has them.
    pub meta: String,
    /// The state and its time: `running 1m12s`, `idle · 3m ago`, `failed · 2m`.
    pub status: String,
    /// The task the agent was launched for.
    pub task: Option<TaskId>,
    /// The program of a terminal agent; `None` for a lazarobox chat.
    pub term: Option<&'static str>,
    /// The approval the agent waits on, as the agents panel knows it.
    pub ask: Option<TileAsk>,
    /// The loadout chip of a task's agent: `ro · +1 mcp`, `no loadout`, or the
    /// terminal notice; `None` for an agent of no task.
    pub loadout: Option<String>,
}

impl Tile {
    /// What a line to the agent is sent to: `#1`, `#1 claude`, `the chat`.
    pub fn called(&self) -> String {
        let name = self.name.short();
        (self.term).map_or(name.clone(), |program| format!("{name} {program}"))
    }
}

/// The ask of a waiting tile: which one, whether it needs the chat's full
/// view, and the one line the chat shows for it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TileAsk {
    pub id: u64,
    pub full_view: bool,
    pub summary: Option<String>,
}

/// What a waiting tile says when its ask is not shown whole.
pub const ANSWER: &str = " · answer in the chat";

/// What the agent of a waiting tile asks, in at most `max` rows of `width`
/// columns, and whether one row shows it whole: `y` and `n` answer only then.
pub fn ask_rows(tile: &Tile, width: usize, max: usize) -> (Vec<String>, bool) {
    let ask = tile.ask.as_ref().filter(|_| tile.chip == Chip::Waiting);
    let Some((ask, text)) = ask.and_then(|ask| Some((ask, ask.summary.as_deref()?))) else {
        return (Vec::new(), false);
    };
    let mut rows = wrap_words(text, width);
    let whole = !ask.full_view && rows.len() <= max.min(1) && fits_in(width, 0, text);
    if rows.len() > max {
        rows.truncate(max);
        if let Some(last) = rows.last_mut() {
            *last = cut_graphemes(&format!("{last} …"), width);
        }
    }
    (rows, whole)
}

/// The bottom row of a tile; `whole` is what [`ask_rows`] said of its ask.
pub fn status_row(tile: &Tile, whole: bool) -> String {
    let away = tile.chip == Chip::Waiting && !whole;
    format!("{}{}", tile.status, if away { ANSWER } else { "" })
}

/// Where a pane is: `t2 p4`, or `p4` when no tab holds it.
fn place_of(tab: Option<usize>, pane: PaneId) -> String {
    match tab {
        Some(tab) => format!("t{} p{}", tab + 1, pane.number()),
        None => format!("p{}", pane.number()),
    }
}

/// The tile of a row of the agents panel.
pub fn tile_of(row: &AgentRow, now: Instant) -> Tile {
    let place = place_of(Some(row.tab), row.snap.key.pane());
    let place = match row.snap.key {
        AgentKey::Chat(_) => place,
        AgentKey::Worker(_, key) => format!("{place} w{}", key.worker.0),
    };
    let engine = sanitize::clean(&row.snap.engine);
    let model = sanitize::clean(row.snap.model.as_deref().unwrap_or_default());
    let meta = [engine, model]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let chip = Chip::of(row.snap.state);
    Tile {
        key: row.snap.key,
        chip,
        name: Name::default(),
        place,
        meta: meta.replace(|c: char| c.is_control(), " "),
        status: status_text(chip, row.elapsed(now)),
        task: row.task,
        term: None,
        ask: row.snap.ask.map(|ask| TileAsk {
            id: ask.id,
            full_view: ask.full_view,
            summary: row.summary.clone(),
        }),
        loadout: None,
    }
}

/// The tile of a terminal agent of task `task`: running while its process
/// lives, then `done`, `failed` or `cancelled`. It is labelled as a terminal
/// agent, and its `key` only names the pane: no chat stands behind it.
pub fn term_tile(term: &Term, task: TaskId, tab: Option<usize>, now: Instant) -> Tile {
    let (chip, from, to) = match term.end {
        None => (Chip::Running, term.since, now),
        Some((End::Done, at)) => (Chip::Done, at, now),
        Some((End::Failed, at)) => (Chip::Failed, at, now),
        Some((End::Cancelled, at)) => (Chip::Cancelled, at, now),
    };
    Tile {
        key: AgentKey::Chat(term.pane),
        chip,
        name: Name::default(),
        place: place_of(tab, term.pane),
        meta: format!("{} · terminal agent", term.program),
        status: status_text(chip, to.saturating_duration_since(from)),
        task: Some(task),
        term: Some(term.program),
        ask: None,
        loadout: Some(TILE_NOT_APPLIED.to_owned()),
    }
}

/// The time of a status line: `5s`, `3m`, `2h`.
fn ago_text(elapsed: Duration) -> String {
    match elapsed.as_secs() {
        s if s < 60 => format!("{s}s"),
        s if s < 3600 => format!("{}m", s / 60),
        s => format!("{}h", s / 3600),
    }
}

/// What the bottom row of a tile says of its state.
fn status_text(chip: Chip, elapsed: Duration) -> String {
    let label = chip.label();
    match chip {
        Chip::Running | Chip::Waiting => format!("{label} {}", elapsed_text(elapsed)),
        Chip::Idle => format!("{label} · {} ago", ago_text(elapsed)),
        Chip::Failed | Chip::Done | Chip::Cancelled => {
            format!("{label} · {}", ago_text(elapsed))
        }
    }
}

/// The label of each page of `count` tiles at `per_page` a page: `1–6`, `7`.
pub fn page_labels(count: usize, per_page: usize) -> Vec<String> {
    if per_page == 0 {
        return Vec::new();
    }
    (0..count.div_ceil(per_page))
        .map(|p| {
            let (first, last) = (p * per_page + 1, ((p + 1) * per_page).min(count));
            match first == last {
                true => first.to_string(),
                false => format!("{first}–{last}"),
            }
        })
        .collect()
}

/// For each page, whether a tile of it waits for the user.
pub fn waiting_pages(tiles: &[Tile], per_page: usize) -> Vec<bool> {
    if per_page == 0 {
        return Vec::new();
    }
    let waits = |page: &[Tile]| page.iter().any(|t| t.chip == Chip::Waiting);
    tiles.chunks(per_page).map(waits).collect()
}

/// Waiting first, then running, idle and ended; each group keeps the order
/// the rows came in (tab, pane, worker), so no clock moves a tile.
pub fn order(tiles: &mut [Tile]) {
    tiles.sort_by_key(|tile| tile.chip.rank());
}

/// The tiles by chip, for the footer.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Totals {
    pub waiting: usize,
    pub running: usize,
    pub idle: usize,
    pub ended: usize,
}

impl Totals {
    pub fn of(tiles: &[Tile]) -> Totals {
        let mut totals = Totals::default();
        for tile in tiles {
            match tile.chip.rank() {
                0 => totals.waiting += 1,
                1 => totals.running += 1,
                2 => totals.idle += 1,
                _ => totals.ended += 1,
            }
        }
        totals
    }

    pub fn agents(&self) -> usize {
        self.live() + self.ended
    }

    /// The agents that have not ended.
    pub fn live(&self) -> usize {
        self.waiting + self.running + self.idle
    }
}

/// The page the grid shows; it stops at both ends.
#[derive(Clone, Copy, Default, Debug)]
pub struct Pager {
    page: usize,
}

impl Pager {
    /// How many pages `count` tiles take; one at least, and one when not
    /// even a tile fits.
    pub fn pages(count: usize, per_page: usize) -> usize {
        count
            .checked_div(per_page)
            .map_or(1, |_| count.div_ceil(per_page).max(1))
    }

    /// The page shown, kept inside `pages` (a resize may have cut them).
    pub fn page(&self, pages: usize) -> usize {
        self.page.min(pages.saturating_sub(1))
    }

    /// Shows `page`, which the next draw keeps inside the pages there are.
    pub fn show(&mut self, page: usize) {
        self.page = page;
    }

    /// Moves one page; `false` when it is already the first or the last.
    pub fn step(&mut self, forward: bool, pages: usize) -> bool {
        let now = self.page(pages);
        let to = [now.saturating_sub(1), now + 1][usize::from(forward)];
        self.page = to.min(pages.saturating_sub(1));
        self.page != now
    }
}

/// The tasks in column order: by state, then newest update, then id, so the
/// order never depends on redraw timing.
pub fn ordered(tasks: &[Task]) -> Vec<&Task> {
    let rank = |state: TaskState| TaskState::ALL.iter().position(|s| *s == state);
    let mut rows: Vec<&Task> = tasks.iter().collect();
    rows.sort_by_key(|t| (rank(t.state), Reverse(t.updated), t.id));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        ai::chat::wrap::text_width,
        tasks::{Task, TaskState},
    };

    fn body(width: u16, height: u16) -> Rect {
        Rect {
            x: 0,
            y: 0,
            width,
            height,
        }
    }

    fn task(id: u32, state: TaskState, updated: i64) -> Task {
        let mut task = Task::new(TaskId(id), "t", 0).unwrap();
        (task.state, task.updated) = (state, updated);
        task
    }

    #[test]
    fn grid_80x24() {
        let a = areas(body(80, 24));
        assert_eq!((a.column.width, a.grid.width), (26, 54));
        assert_eq!(
            (a.column.height, a.grid.height, a.footer.height),
            (22, 22, 1)
        );
        assert_eq!((a.header.y, a.header.height, a.header.width), (0, 1, 80));
        assert_eq!((a.column.y, a.grid.y), (1, 1));
        assert_eq!(a.footer.y, 23);
        assert_eq!(a.per_page(), 3);
    }

    /// The layout of a body with a chat open and 6 rows of tasks.
    fn split(width: u16, height: u16, keys: bool, zoomed: bool) -> Beside {
        beside(body(width, height), keys, zoomed, 6)
    }

    fn shape(r: Rect) -> (u16, u16, u16, u16) {
        (r.x, r.y, r.width, r.height)
    }

    #[test]
    fn the_chat_goes_under_the_list_from_102_by_22() {
        for keys in [false, true] {
            let b = split(165, 40, keys, false);
            assert_eq!(shape(b.parts.header), (0, 0, 165, 1));
            assert_eq!(shape(b.parts.column), (0, 1, 60, 6));
            assert_eq!(shape(b.head), (0, 7, 60, 1));
            assert_eq!(b.chat.map(shape), Some((0, 8, 60, 31)));
            assert_eq!(shape(b.parts.grid), (61, 1, 104, 38));
            assert_eq!(shape(b.parts.footer), (0, 39, 165, 1));
            assert_eq!((b.board, b.separator), (body(165, 40), None));
            assert_eq!(b.parts.cells(6)[0].width, 34, "three a row");
        }
        let widths = |w| {
            let b = split(w, 40, true, false);
            (b.parts.column.width, b.parts.grid.width)
        };
        assert_eq!(widths(120), (49, 70));
        assert_eq!(widths(102), (49, 52));
        assert_eq!(widths(200), (74, 125));
    }

    #[test]
    fn the_list_grows_to_half_of_the_column_and_leaves_14_rows() {
        let list = |height, rows| {
            let b = beside(body(165, height), true, false, rows);
            (b.parts.column.height, b.chat.unwrap().height)
        };
        assert_eq!(list(40, 0), (1, 36));
        assert_eq!(list(40, 12), (12, 25));
        assert_eq!(list(40, 99), (19, 18));
        assert_eq!(list(22, 99), (5, 14));
        assert_eq!(list(30, 99), (13, 14));
    }

    #[test]
    fn a_low_body_puts_the_chat_at_the_side() {
        let at = |w, keys, zoom| {
            let b = split(w, 20, keys, zoom);
            (b.board.width, b.chat.map(|c| (c.x, c.width, c.height)))
        };
        for keys in [false, true] {
            assert_eq!(at(102, keys, false), (52, Some((53, 49, 19))));
            assert_eq!(at(140, keys, false), (83, Some((84, 56, 19))));
            assert_eq!(at(200, keys, false), (119, Some((120, 80, 19))));
        }
        let side = split(140, 21, true, false);
        assert_eq!(side.parts, areas(side.board));
        let line = side.separator.unwrap();
        assert_eq!((line.x, line.y, line.len), (83, 0, 21));
        assert!(split(140, 22, true, false).separator.is_none());
        assert_eq!(at(140, false, true).1, Some((84, 56, 19)), "board's keys");
    }

    #[test]
    fn a_narrow_body_or_a_zoom_shows_one_side_and_the_footer() {
        for h in [20, 40] {
            assert_eq!(split(101, h, false, false).chat, None);
            for (w, zoom) in [(101, false), (140, true)] {
                let b = split(w, h, true, zoom);
                assert_eq!(b.chat.map(shape), Some((0, 1, w, h - 2)));
                assert_eq!(shape(b.board), (0, h - 1, w, 1));
                assert_eq!((b.parts.footer, b.separator), (b.board, None));
            }
        }
    }

    #[test]
    fn beside_never_overlaps_nor_leaves_the_body() {
        for w in 1..=210 {
            for h in [1, 2, 3, 20, 21, 22, 24, 40] {
                for (chat, zoom) in [(false, false), (true, false), (true, true)] {
                    for rows in [0, 3, 50] {
                        let area = Rect {
                            x: 3,
                            y: 1,
                            width: w,
                            height: h,
                        };
                        let b = beside(area, chat, zoom, rows);
                        let p = b.parts;
                        let line = b.separator.map(|s| Rect {
                            x: s.x,
                            y: s.y,
                            width: 1,
                            height: s.len,
                        });
                        let all = [p.header, p.column, p.grid, p.footer, b.head];
                        let mut seen = std::collections::HashSet::new();
                        for r in all.into_iter().chain(b.chat).chain(line) {
                            for x in r.x..r.x + r.width {
                                for y in r.y..r.y + r.height {
                                    assert!((3..3 + w).contains(&x), "{w}x{h}");
                                    assert!((1..=h).contains(&y), "{w}x{h}");
                                    assert!(seen.insert((x, y)), "{w}x{h} at {x},{y}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn grid_140x30() {
        let a = areas(body(140, 30));
        assert_eq!((a.column.width, a.grid.width), (40, 100));
        assert_eq!(a.per_page(), 12);
    }

    fn row(pane: u32, state: AgentState) -> AgentRow {
        use crate::core::{ai::agents::AgentSnap, layout::PaneId};
        AgentRow {
            snap: AgentSnap {
                key: AgentKey::Chat(PaneId::for_test(pane)),
                state,
                engine: "claude".into(),
                model: None,
                ended_after: None,
                ask: None,
            },
            tab: 0,
            folder: None,
            since: None,
            summary: None,
            task: None,
        }
    }

    #[test]
    fn chips_waiting_running_idle_failed() {
        let label = |state| tile_of(&row(1, state), Instant::now()).chip.label();
        assert_eq!(label(AgentState::Waiting), "waiting");
        assert_eq!(label(AgentState::Working), "running");
        assert_eq!(label(AgentState::Idle), "idle");
        assert_eq!(label(AgentState::Failed), "failed");
        assert_eq!(label(AgentState::TimedOut), "failed");
        assert_eq!(label(AgentState::Done), "done");
        assert_eq!(label(AgentState::Cancelled), "cancelled");
    }

    #[test]
    fn tile_order_waiting_running_idle_ended() {
        let states = [
            AgentState::Done,
            AgentState::Idle,
            AgentState::Working,
            AgentState::Failed,
            AgentState::Waiting,
            AgentState::Working,
        ];
        let mut tiles: Vec<Tile> = (1..)
            .zip(states)
            .map(|(n, s)| tile_of(&row(n, s), Instant::now()))
            .collect();
        order(&mut tiles);
        let chips: Vec<_> = tiles.iter().map(|t| t.chip.label()).collect();
        assert_eq!(
            chips,
            ["waiting", "running", "running", "idle", "done", "failed"]
        );
        // Stable inside a group: pane 3 came before pane 6.
        assert!(tiles[1].place.starts_with("t1 p3") && tiles[2].place.starts_with("t1 p6"));
    }

    #[test]
    fn totals_count_chips() {
        let states = [
            AgentState::Idle,
            AgentState::Working,
            AgentState::Waiting,
            AgentState::Done,
            AgentState::Failed,
        ];
        let tiles: Vec<Tile> = (1..)
            .zip(states)
            .map(|(n, s)| tile_of(&row(n, s), Instant::now()))
            .collect();
        let totals = Totals::of(&tiles);
        assert_eq!(
            (totals.waiting, totals.running, totals.idle, totals.ended),
            (1, 1, 1, 2)
        );
        assert_eq!((totals.agents(), totals.live()), (5, 3));
        assert_eq!(Totals::of(&[]), Totals::default());
    }

    #[test]
    fn worker_tile_status_line() {
        use crate::core::ai::orchestra::{RunId, WorkerId, WorkerKey};
        use std::time::Duration;
        let key = WorkerKey {
            run: RunId(1),
            worker: WorkerId(2),
        };
        let mut worker = row(1, AgentState::Working);
        worker.snap.key = AgentKey::Worker(worker.snap.key.pane(), key);
        let now = Instant::now();
        worker.since = Some(now);
        let tile = tile_of(&worker, now + Duration::from_secs(75));
        assert_eq!(tile.status, "running 1m15s");
        worker.snap.state = AgentState::Done;
        worker.snap.ended_after = Some(Duration::from_secs(9));
        assert_eq!(tile_of(&worker, now).status, "done · 9s");
    }

    #[test]
    fn status_line_per_chip() {
        use std::time::Duration;
        let now = Instant::now();
        let at = |state, secs| {
            let mut r = row(1, state);
            r.since = Some(now);
            tile_of(&r, now + Duration::from_secs(secs)).status
        };
        assert_eq!(at(AgentState::Working, 72), "running 1m12s");
        assert_eq!(at(AgentState::Idle, 190), "idle · 3m ago");
        assert_eq!(at(AgentState::Failed, 125), "failed · 2m");
        assert_eq!(at(AgentState::Done, 23 * 60), "done · 23m");
        assert_eq!(at(AgentState::Cancelled, 7200), "cancelled · 2h");
        assert_eq!(at(AgentState::Idle, 5), "idle · 5s ago");
    }

    #[test]
    fn tile_names_engine_and_model() {
        let mut r = row(1, AgentState::Idle);
        r.snap.model = Some("opus".into());
        let tile = tile_of(&r, Instant::now());
        assert_eq!(
            (tile.place.as_str(), tile.meta.as_str()),
            ("t1 p1", "claude · opus")
        );
        assert_eq!(
            tile_of(&row(1, AgentState::Idle), Instant::now()).meta,
            "claude"
        );
    }

    #[test]
    fn page_labels_and_waiting_pages() {
        assert_eq!(page_labels(0, 6), Vec::<String>::new());
        assert_eq!(page_labels(5, 6), ["1–5"]);
        assert_eq!(page_labels(13, 6), ["1–6", "7–12", "13"]);
        assert!(page_labels(4, 0).is_empty());
        let states = [AgentState::Idle; 4];
        let mut tiles: Vec<Tile> = (1..)
            .zip(states)
            .map(|(n, s)| tile_of(&row(n, s), Instant::now()))
            .collect();
        tiles[3].chip = Chip::Waiting;
        assert_eq!(waiting_pages(&tiles, 3), [false, true]);
        assert!(waiting_pages(&tiles, 0).is_empty());
    }

    #[test]
    fn tile_holds_no_secrets() {
        let mut dirty = row(1, AgentState::Working);
        dirty.snap.engine = "claude\u{1b}[2J\u{7}".into();
        dirty.folder = Some("/srv/secret-token".into());
        let tile = tile_of(&dirty, Instant::now());
        assert!(!tile.meta.chars().any(char::is_control), "{tile:?}");
        assert!(!format!("{tile:?}").contains("secret-token"));
    }

    #[test]
    fn cells_fill_the_grid_without_overlap() {
        for (w, h, shown, count) in [
            (80, 24, 9, 3),
            (140, 30, 99, 12),
            (80, 8, 5, 1),
            (27, 24, 4, 0),
            (10, 2, 4, 0),
        ] {
            let a = areas(body(w, h));
            let cells = a.cells(shown.min(a.per_page()));
            assert_eq!(cells.len(), count, "{w}x{h}");
            for (n, c) in cells.iter().enumerate() {
                assert!(c.x + c.width <= a.grid.x + a.grid.width, "{w}x{h}");
                assert!(c.y + c.height <= a.grid.y + a.grid.height, "{w}x{h}");
                assert!(c.width >= TILE_W && c.height >= TILE_H);
                assert!(cells[..n].iter().all(|o| o.x != c.x || o.y != c.y));
            }
        }
    }

    /// The area covered by `cells`, as (width of the first row, height of the
    /// first column).
    fn span(cells: &[Rect]) -> (u16, u16) {
        let right = cells.iter().map(|c| c.x + c.width).max().unwrap_or(0);
        let low = cells.iter().map(|c| c.y + c.height).max().unwrap_or(0);
        let (x, y) = (cells[0].x, cells[0].y);
        (right - x, low - y)
    }

    #[test]
    fn cells_are_equal_and_share_the_whole_area() {
        let a = areas(body(165, 24));
        for (count, shape) in [(1, (1, 1)), (2, (2, 1)), (3, (2, 2)), (4, (2, 2))] {
            let cells = a.cells(count);
            assert_eq!(cells.len(), count);
            assert_eq!(span(&cells).0, a.grid.width, "{count} tiles: width");
            let cols = cells.iter().filter(|c| c.y == cells[0].y).count();
            assert_eq!(cols, shape.0, "{count} tiles: columns");
            assert_eq!(span(&cells).1, a.grid.height, "{count} tiles: height");
            let widths = cells.iter().map(|c| c.width);
            assert!(widths.clone().max().unwrap() - widths.min().unwrap() <= 1);
        }
        let two = a.cells(2);
        assert_eq!(
            (two[0].height, two[1].height),
            (a.grid.height, a.grid.height)
        );
    }

    #[test]
    fn grid_1x1_no_panic() {
        for (w, h) in [(0, 0), (1, 1), (1, 0), (0, 1), (10, 2), (47, 3)] {
            let a = areas(body(w, h));
            assert!(a.column.width + a.grid.width <= w, "{w}x{h}");
            assert!(a.column.height + a.footer.height <= h.max(a.footer.height));
            let _ = a.per_page();
        }
        assert_eq!(areas(body(1, 1)).per_page(), 0);
    }

    #[test]
    fn paging_clamps() {
        assert_eq!(Pager::pages(0, 4), 1);
        assert_eq!(Pager::pages(7, 4), 2);
        assert_eq!(Pager::pages(7, 0), 1);
        let mut pager = Pager::default();
        assert!(!pager.step(false, 2), "first page is the end");
        assert!(pager.step(true, 2));
        assert!(!pager.step(true, 2), "last page is the end");
        assert_eq!(pager.page(2), 1);
        assert_eq!(pager.page(1), 0, "fewer pages pull it back");
    }

    fn waiting_tile(summary: Option<&str>, full_view: bool) -> Tile {
        let mut waiting = row(1, AgentState::Waiting);
        waiting.snap.ask = Some(crate::core::ai::agents::AskRef { id: 7, full_view });
        waiting.summary = summary.map(str::to_owned);
        tile_of(&waiting, Instant::now())
    }

    #[test]
    fn an_ask_is_whole_only_on_one_row() {
        let text = "run in pane 1 \u{b7} cargo test";
        let tile = waiting_tile(Some(text), false);
        let width = text_width(text);
        assert_eq!(ask_rows(&tile, width, 3), (vec![text.to_owned()], true));
        assert_eq!(status_row(&tile, true), "waiting 0s");
        // One column short it takes two rows: it is not whole.
        let (rows, whole) = ask_rows(&tile, width - 1, 3);
        assert_eq!((rows.len(), whole), (2, false));
        assert_eq!(status_row(&tile, false), format!("waiting 0s{ANSWER}"));
        assert_eq!(ask_rows(&tile, width, 0), (Vec::new(), false));
        let (rows, whole) = ask_rows(&tile, 10, 1);
        assert_eq!((rows, whole), (vec!["run in …".to_owned()], false));
    }

    #[test]
    fn an_ask_that_needs_the_chat_is_never_whole() {
        for tile in [
            waiting_tile(Some("run ls"), true),
            waiting_tile(None, false),
            waiting_tile(Some("a\u{200b}b"), false),
        ] {
            assert!(!ask_rows(&tile, 80, 3).1);
        }
    }

    #[test]
    fn a_tile_that_does_not_wait_asks_nothing() {
        let mut idle = waiting_tile(Some("run ls"), false);
        idle.chip = Chip::Idle;
        assert_eq!(ask_rows(&idle, 80, 3), (Vec::new(), false));
        assert_eq!(status_row(&idle, false), idle.status);
    }

    #[test]
    fn column_order_by_state() {
        let tasks = [
            task(1, TaskState::Todo, 5),
            task(2, TaskState::Done, 9),
            task(3, TaskState::Doing, 1),
            task(4, TaskState::Review, 1),
            task(5, TaskState::Doing, 7),
            task(6, TaskState::Doing, 7),
        ];
        let ids: Vec<u32> = ordered(&tasks).iter().map(|t| t.id.0).collect();
        assert_eq!(ids, [5, 6, 3, 4, 1, 2]);
    }

    #[test]
    fn a_terminal_tile_says_where_it_is_like_a_chat_tile() {
        use crate::core::tasks::launch::Term;
        let now = Instant::now();
        let term = Term {
            pane: PaneId::for_test(4),
            program: "claude",
            since: now,
            status: None,
            stopped: false,
            end: None,
            tail: Vec::new(),
        };
        assert_eq!(term_tile(&term, TaskId(1), Some(1), now).place, "t2 p4");
        assert_eq!(term_tile(&term, TaskId(1), None, now).place, "p4");
    }
}
