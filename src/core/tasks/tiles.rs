//! The board's geometry, scroll and order. Pure: the screen asks, the app and
//! the widget answer from it.

use std::time::{Duration, Instant};

use super::{
    Task, TaskId,
    launch::{End, Term},
    usage::Usage,
};
use crate::core::{
    ai::{
        agents::{AgentKey, AgentRow, AgentState, elapsed_text, fits_in},
        chat::{
            tool_use::ToolUse,
            wrap::{text_width, wrap_words},
        },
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
/// A tile that reads well: the grid scrolls by rows before it uses less, and
/// shows this many agents at once when they fit.
const GOOD_W: u16 = 34;
const GOOD_H: u16 = 8;
const IN_VIEW: usize = 10;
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
    /// The row under a chat in the whole body that says who needs the user; with
    /// no height when it is not there.
    pub attention: Rect,
    pub separator: Option<Separator>,
}

/// Splits `body` with a chat open. In order: one side at a time, with the keys
/// deciding which, when it is too narrow for both, and the chat alone also when
/// it is `zoomed`, with a row for who needs the user; the chat under the list, which takes `rows` rows up to half
/// of its column; at the side when the column is too low. The footer row always
/// stays.
pub fn beside(body: Rect, chat_has_keys: bool, zoomed: bool, rows: usize) -> Beside {
    let fits = body.width > COLUMN_MIN + TILE_W + CHAT_MIN;
    if !fits || chat_has_keys && zoomed {
        let footer = areas(body).footer;
        let height = body.height - footer.height;
        // It is there with nobody to name too: the chat keeps its size.
        let row = u16::from(chat_has_keys && height >= CHAT_H + 2);
        let height = height - row;
        let panel = chat_has_keys.then(|| headed(Rect { height, ..body }));
        let board = if chat_has_keys { footer } else { body };
        return Beside {
            board,
            parts: areas(board),
            chat: panel.map(|p| p.1),
            head: panel.map_or(Rect::default(), |p| p.0),
            attention: rows_of(body, body.y + height, row),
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
        attention: Rect::default(),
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
        attention: Rect::default(),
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

/// The header of the panel, `━━ #1 Blog models · my-site · ! waiting 12s ━━━`,
/// as wide as the panel: the line parts the chat from the list over it. The
/// title is cut to 12 columns, then the project goes (an empty one is not
/// named), then the title. The state loses its time and the number the project
/// of another repository before the line goes; they are never cut themselves.
pub fn panel_head(name: &Name, project: &str, states: [&str; 2], width: usize) -> String {
    let (who, number, [state, short]) = (name.who(), name.number.clone(), states);
    let kept = [(&who, state), (&who, short), (&number, short)];
    let mut found = ["━━ ", ""]
        .into_iter()
        .flat_map(|lead| kept.map(|(who, state)| (lead, format!("{who} "), format!(" · {state}"))));
    let size = |(lead, who, tail): &(&str, String, String)| {
        text_width(lead) + text_width(who.trim_start()) + text_width(tail)
    };
    let Some((lead, who, mut tail)) = found.find(|row| size(row) <= width) else {
        return cut_graphemes(&format!("{number} {short}"), width);
    };
    let spare = width - size(&(lead, who.clone(), tail.clone()));
    let wide = text_width(project) + 3;
    let mut title = cut_graphemes(&name.title, spare);
    if !project.is_empty() && spare >= wide + text_width(&name.title).min(12) {
        tail = format!(" · {project}{tail}");
        title = cut_graphemes(&name.title, spare - wide);
    }
    let text = format!("{lead}{}{title}", who.trim_start());
    let text = format!("{}{tail}", text.trim_end());
    let spare = width.saturating_sub(text_width(&text));
    let line = "━".repeat(spare.saturating_sub(1));
    format!("{text}{}{line}", " ".repeat(spare.min(1)))
}

/// The tiles in view and where each one goes.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct View {
    /// The first row in view, and the first tile.
    pub top: usize,
    pub first: usize,
    /// How many rows are in view, and the `top` that shows the end.
    pub rows: usize,
    pub last: usize,
    pub cells: Vec<Rect>,
    /// The rows that count the agents out of view; with no height when all are
    /// in view or there is no row to spare.
    pub above: Rect,
    pub below: Rect,
}

/// `height` rows of `area` from row `y`.
fn rows_of(area: Rect, y: u16, height: u16) -> Rect {
    Rect { y, height, ..area }
}

/// The columns and rows for `count` tiles in `area`; none when not even the
/// smallest tile fits.
fn shape(count: usize, area: Rect) -> (usize, usize) {
    let good = area.width >= GOOD_W && area.height >= GOOD_H;
    let (w, h) = [(TILE_W, TILE_H), (GOOD_W, GOOD_H)][usize::from(good)];
    let (cols, rows) = (usize::from(area.width / w), usize::from(area.height / h));
    let count = count.min(IN_VIEW).min(cols * rows);
    if count == 0 {
        return (0, 0);
    }
    let side = (1..=count).find(|n| n * n >= count).unwrap_or(1);
    let cols = side.max(count.div_ceil(rows)).min(cols);
    (cols, count.div_ceil(cols))
}

impl Areas {
    /// The grid of `count` tiles from row `top` on, moved the least that shows
    /// the tile `keep` whole. All the tiles have the same size, wherever the
    /// grid is: with agents out of view both rows that count them are taken.
    pub fn view(&self, count: usize, top: usize, keep: Option<usize>) -> View {
        let mut area = self.grid;
        let (mut above, mut below) = (rows_of(area, area.y, 0), rows_of(area, area.y, 0));
        let (mut cols, mut rows) = shape(count, area);
        if cols * rows < count && area.height >= TILE_H + 2 {
            above = rows_of(area, area.y, 1);
            below = rows_of(area, area.y + area.height - 1, 1);
            area = rows_of(area, area.y + 1, area.height - 2);
            (cols, rows) = shape(count, area);
        }
        if cols == 0 {
            return View::default();
        }
        let last = count.div_ceil(cols).saturating_sub(rows);
        let least = |row: usize| top.clamp((row + 1).saturating_sub(rows), row);
        let top = keep.map_or(top, |at| least(at / cols)).min(last);
        // `n` of `parts` equal slices of `total`: where slice `i` starts.
        let at = |total: u16, parts: usize, i: usize| {
            u16::try_from(usize::from(total) * i / parts).unwrap_or(total)
        };
        let cell = |n: usize| {
            let (row, col) = (n / cols, n % cols);
            let (x, y) = (at(area.width, cols, col), at(area.height, rows, row));
            Rect {
                x: area.x + x,
                y: area.y + y,
                width: at(area.width, cols, col + 1) - x,
                height: at(area.height, rows, row + 1) - y,
            }
        };
        let first = top * cols;
        let cells = (0..(cols * rows).min(count - first)).map(cell).collect();
        View {
            top,
            first,
            rows,
            last,
            cells,
            above,
            below,
        }
    }
}

/// `↓ 3 more · 1 waiting · 1 failed` for what is out of view to one side:
/// `more` and the `chips` of its agents, with the one that gives the colour.
/// `None` when nothing is there.
pub fn out_of_view(
    arrow: char,
    more: usize,
    chips: impl Iterator<Item = Chip>,
) -> Option<(String, Chip)> {
    let chips: Vec<Chip> = chips.collect();
    let count = |chip| chips.iter().filter(|c| **c == chip).count();
    let needs = Chip::NEEDS.map(|chip| (count(chip), chip.label()));
    let counts = [(more, "more")].into_iter().chain(needs);
    let parts = counts.filter(|(n, _)| *n > 0);
    let parts: Vec<String> = parts.map(|(n, what)| format!("{n} {what}")).collect();
    let color = Chip::need(&chips).unwrap_or(Chip::Idle);
    (!parts.is_empty()).then(|| (format!("{arrow} {}", parts.join(" · ")), color))
}

/// What a tile says of its agent.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Waiting,
    Running,
    /// Its turn ended and the user has not opened it since.
    Finished,
    /// The text of its task was never sent.
    NotStarted,
    Idle,
    Failed,
    Done,
    Cancelled,
}

impl Chip {
    /// The states that need the user, from the most urgent.
    const NEEDS: [Chip; 4] = [
        Chip::Waiting,
        Chip::Failed,
        Chip::Finished,
        Chip::NotStarted,
    ];

    /// The most urgent need there is among `chips`.
    pub fn need(chips: &[Chip]) -> Option<Chip> {
        Chip::NEEDS.into_iter().find(|chip| chips.contains(chip))
    }

    /// The mark of a state that needs the user, the same wherever it shows.
    pub fn mark(self) -> Option<char> {
        match self {
            Chip::Waiting => Some('!'),
            Chip::Failed => Some('✗'),
            Chip::Finished => Some('●'),
            Chip::NotStarted => Some('○'),
            _ => None,
        }
    }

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
            Chip::Finished => "finished",
            Chip::NotStarted => "not started",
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
            Chip::Idle | Chip::Finished | Chip::NotStarted => 2,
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
    /// Whose it is, on what model, and what it used.
    pub usage: Usage,
    /// What it called; `None` for an agent that tells nothing of it.
    pub tools: Option<Vec<ToolUse>>,
    /// The call it runs now, cleaned for the screen, and for how long.
    pub using: Option<(String, Duration)>,
    /// The state and its time: `running 1m12s`, `idle · 3m ago`, `failed · 2m`.
    pub status: String,
    /// The task the agent was launched for.
    pub task: Option<TaskId>,
    /// The program of a terminal agent; `None` for a lazarobox chat.
    pub term: Option<&'static str>,
    /// The user started that program in a shell: lazarobox only sees it run.
    pub hand: bool,
    /// The approval the agent waits on, as the agents panel knows it.
    pub ask: Option<TileAsk>,
    /// The loadout chip of a task's agent: `ro · +1 mcp`; `None` with none.
    pub loadout: Option<String>,
    /// Its turn ended and the user has not opened it since.
    pub unseen: bool,
    /// It blinks, and this half of the cycle is the lit one.
    pub lit: bool,
}

impl Tile {
    /// The tile says `chip`, since `elapsed`.
    pub fn set_chip(&mut self, chip: Chip, elapsed: Duration) {
        (self.chip, self.status) = (chip, status_text(chip, elapsed));
    }

    /// What a line to the agent is sent to: `#1`, `#1 claude`, `the chat`;
    /// the name of a hand-started one has its program already.
    pub fn called(&self) -> String {
        let name = self.name.short();
        let program = self.term.filter(|_| !self.hand);
        program.map_or(name.clone(), |program| format!("{name} {program}"))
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

/// Before the name of the call a tile runs, the fewest columns that name is
/// cut to, and the seconds from which its time shows.
const USING: &str = " · using ";
const USING_MIN: usize = 8;
const USING_SECS: u64 = 2;

/// What a waiting tile says when its ask is not shown whole.
pub const ANSWER: &str = " · answer in the chat";

/// Whether a hand-started agent waits for the user is not known.
const WAITING_UNKNOWN: &str = " · waiting: no data";

/// What the agent of a waiting tile asks, in at most `max` rows of `width`
/// columns, and whether they show it whole: `y` and `n` answer only then. A
/// worker is answered in its chat.
pub fn ask_rows(tile: &Tile, width: usize, max: usize) -> (Vec<String>, bool) {
    let ask = tile.ask.as_ref().filter(|_| tile.chip == Chip::Waiting);
    let Some((ask, text)) = ask.and_then(|ask| Some((ask, ask.summary.as_deref()?))) else {
        return (Vec::new(), false);
    };
    let mut rows = wrap_words(text, width);
    let own = matches!(tile.key, AgentKey::Chat(_)) && !ask.full_view;
    let whole = own && rows.len() <= max && fits_in(usize::MAX, 0, text) && unbroken(text, &rows);
    if rows.len() > max {
        rows.truncate(max);
        if let Some(last) = rows.last_mut() {
            *last = cut_graphemes(&format!("{last} …"), width);
        }
    }
    (rows, whole)
}

/// Whether `rows` read as `text` and as nothing else: a new row takes the place
/// of one space, and only the last word, a path, goes on in the next one.
fn unbroken(text: &str, rows: &[String]) -> bool {
    let mut rest = text;
    for row in rows {
        let Some(after) = rest.strip_prefix(row.as_str()) else {
            return false;
        };
        rest = after.strip_prefix(' ').unwrap_or(after);
        if rest.len() == after.len() && rest.contains(' ') {
            return false;
        }
    }
    rest.is_empty()
}

/// The bottom row of a tile; `whole` is what [`ask_rows`] said of its ask.
pub fn status_row(tile: &Tile, whole: bool) -> String {
    if tile.hand {
        return format!("{}{WAITING_UNKNOWN}", tile.status);
    }
    let away = tile.chip == Chip::Waiting && !whole;
    format!("{}{}", tile.status, if away { ANSWER } else { "" })
}

/// `row`, which ends with the state of `tile`, and the call it runs when that
/// fits in `width`: `running 44s · using MCP github search_issues 3s`. Only
/// the name is cut.
pub fn with_using(row: String, tile: &Tile, width: usize) -> String {
    let runs = tile.using.as_ref().filter(|_| tile.chip == Chip::Running);
    let Some((name, time)) = runs else {
        return row;
    };
    let time = match time.as_secs() {
        0..USING_SECS => String::new(),
        _ => format!(" {}", elapsed_text(*time)),
    };
    let room = width.saturating_sub(text_width(&row) + text_width(USING) + text_width(&time));
    if room < text_width(name).min(USING_MIN) {
        return row;
    }
    format!("{row}{USING}{}{time}", cut_graphemes(name, room))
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
    let model = row.snap.model.as_deref().unwrap_or_default();
    let chip = Chip::of(row.snap.state);
    Tile {
        key: row.snap.key,
        chip,
        name: Name::default(),
        place,
        usage: Usage::of(&row.snap.engine, model),
        tools: None,
        using: None,
        status: status_text(chip, row.elapsed(now)),
        task: row.task,
        term: None,
        hand: false,
        ask: row.snap.ask.map(|ask| TileAsk {
            id: ask.id,
            full_view: ask.full_view,
            summary: row.summary.clone(),
        }),
        loadout: None,
        lit: false,
        unseen: false,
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
        usage: Usage::of(term.program, "terminal"),
        tools: None,
        using: None,
        status: status_text(chip, to.saturating_duration_since(from)),
        task: Some(task),
        term: Some(term.program),
        hand: false,
        ask: None,
        loadout: None,
        lit: false,
        unseen: false,
    }
}

/// The tile of a terminal agent the user started by hand: running for as
/// long as it is seen, since `elapsed`. Nothing else is known of it.
pub fn hand_tile(
    program: &'static str,
    pane: PaneId,
    tab: Option<usize>,
    elapsed: Duration,
) -> Tile {
    Tile {
        key: AgentKey::Chat(pane),
        chip: Chip::Running,
        name: Name::default(),
        place: place_of(tab, pane),
        usage: Usage::of(program, "terminal"),
        tools: None,
        using: None,
        status: status_text(Chip::Running, elapsed),
        task: None,
        term: Some(program),
        hand: true,
        ask: None,
        loadout: None,
        lit: false,
        unseen: false,
    }
}

/// `claude t1 p2 my-site`: with no task, its program, its place and its folder.
pub fn hand_name(program: &str, pane: PaneId, tab: Option<usize>, folder: &str) -> Name {
    Name {
        project: String::new(),
        number: format!("{program} {}", place_of(tab, pane)),
        title: folder.to_owned(),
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
        Chip::Finished => format!("{label} · {} ago · your turn", ago_text(elapsed)),
        Chip::NotStarted => label.to_owned(),
        Chip::Failed | Chip::Done | Chip::Cancelled => {
            format!("{label} · {}", ago_text(elapsed))
        }
    }
}

/// Which chat to go to next: those that wait, then those whose turn ended, the
/// longest first. The ones the user `looked` at since then go after the rest,
/// so that going on reaches them all. A chat is one, with its workers, and the
/// one that is `here` is none.
pub fn next_in_need(
    waits: impl Iterator<Item = (PaneId, Instant)>,
    ended: impl Iterator<Item = (PaneId, Instant)>,
    looked: impl Fn(PaneId) -> Option<Instant>,
    here: Option<PaneId>,
) -> Option<PaneId> {
    let all = (waits.map(|w| (false, w))).chain(ended.map(|e| (true, e)));
    let others = all.filter(|(_, (pane, _))| Some(*pane) != here);
    let turn = others.map(|(ended, (pane, since))| {
        let passed = looked(pane).filter(|at| *at >= since);
        (passed, ended, since, pane)
    });
    Some(turn.min()?.3)
}

/// Who needs the user besides the agent `open`: those that wait, failed,
/// finished and were not started, each with its mark, and `+3` for the ones with no room.
pub fn attention(tiles: &[Tile], open: Option<AgentKey>, width: usize) -> Vec<(String, Chip)> {
    let of = |chip| tiles.iter().filter(move |t| t.chip == chip);
    let others = Chip::NEEDS.into_iter().flat_map(of);
    let all: Vec<(String, Chip)> = others
        .filter(|t| Some(t.key) != open)
        .filter_map(|t| Some((format!("{} {}", t.chip.mark()?, t.name.short()), t.chip)))
        .collect();
    let first = |kept: usize| {
        let more = all.get(kept).map(|(_, chip)| (all.len() - kept, *chip));
        let more = more.map(|(n, chip)| (format!("+{n}"), chip));
        all[..kept].iter().cloned().chain(more).collect::<Vec<_>>()
    };
    let size = |row: &Vec<(String, Chip)>| row.iter().map(|r| text_width(&r.0) + 3).sum::<usize>();
    let mut rows = (0..=all.len()).rev().map(first);
    rows.find(|row| size(row) <= width + 3).unwrap_or_default()
}

/// The tiles by chip, for the header and the footer.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Totals {
    pub waiting: usize,
    pub running: usize,
    /// With the ones that finished and were not seen, or not started.
    pub idle: usize,
    /// The ones `p` goes to: failed, or finished, and not seen.
    pub failed: usize,
    pub finished: usize,
    pub unsent: usize,
    pub ended: usize,
}

impl Totals {
    pub fn of(tiles: &[Tile]) -> Totals {
        let mut totals = Totals::default();
        for tile in tiles {
            totals.failed += usize::from(tile.chip == Chip::Failed && tile.unseen);
            totals.finished += usize::from(tile.chip == Chip::Finished);
            totals.unsent += usize::from(tile.chip == Chip::NotStarted);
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

    /// What `p` goes to first, and how many: `2 waiting`, else the ones that
    /// ended and were not seen, `1 failed · 1 finished`.
    pub fn need(&self) -> Option<String> {
        if self.waiting > 0 {
            return Some(format!("{} waiting", self.waiting));
        }
        let ended = [(self.failed, "failed"), (self.finished, "finished")];
        let ended = ended.into_iter().filter(|(n, _)| *n > 0);
        let ended: Vec<String> = ended.map(|(n, what)| format!("{n} {what}")).collect();
        (!ended.is_empty()).then(|| ended.join(" · "))
    }

    /// The agents that have not ended.
    pub fn live(&self) -> usize {
        self.waiting + self.running + self.idle
    }
}

/// The tasks in column order: by number, so no row moves while agents work.
pub fn ordered(tasks: &[Task]) -> Vec<&Task> {
    let mut rows: Vec<&Task> = tasks.iter().collect();
    rows.sort_by_key(|t| t.id);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        ai::chat::{provider::Provider, wrap::text_width},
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
        assert_eq!(a.view(9, 0, None).cells.len(), 2);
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
            assert_eq!(b.parts.view(6, 0, None).cells[0].width, 34, "three a row");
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
                assert_eq!(b.chat.map(shape), Some((0, 1, w, h - 3)));
                assert_eq!(shape(b.attention), (0, h - 2, w, 1));
                assert_eq!(shape(b.board), (0, h - 1, w, 1));
                assert_eq!((b.parts.footer, b.separator), (b.board, None));
            }
        }
        // A chat with no rows to spare keeps them.
        let low = split(80, 16, true, false);
        assert_eq!((low.chat.unwrap().height, low.attention.height), (14, 0));
        assert_eq!(split(80, 17, true, false).chat.unwrap().height, 14);
    }

    #[test]
    fn attention_names_who_waits_and_then_who_failed() {
        let tile = |n: u32, state| {
            let mut tile = tile_of(&row(n, state), Instant::now());
            tile.name.number = format!("#{n}");
            tile
        };
        use AgentState::{Failed, Idle, Waiting, Working};
        let tiles = [
            tile(1, Working),
            tile(2, Waiting),
            tile(3, Failed),
            tile(4, Idle),
            tile(5, Waiting),
        ];
        let said = |open: Option<usize>, width| {
            let row = attention(&tiles, open.map(|n| tiles[n].key), width);
            let row: Vec<String> = row.into_iter().map(|r| r.0).collect();
            row.join(" · ")
        };
        assert_eq!(said(None, 80), "! #2 · ! #5 · ✗ #3");
        assert_eq!(said(Some(1), 80), "! #5 · ✗ #3");
        assert_eq!(said(None, 18), "! #2 · ! #5 · ✗ #3");
        assert_eq!(said(None, 17), "! #2 · ! #5 · +1");
        assert_eq!(said(None, 15), "! #2 · +2");
        assert_eq!(said(None, 2), "+3");
        assert_eq!(said(None, 1), "");
        assert!(attention(&tiles[..1], None, 80).is_empty());
    }

    #[test]
    fn attention_names_who_finished_and_who_was_not_started_last() {
        let chips = [
            Chip::NotStarted,
            Chip::Finished,
            Chip::Idle,
            Chip::Failed,
            Chip::Waiting,
        ];
        let tiles: Vec<Tile> = (1..)
            .zip(chips)
            .map(|(n, chip)| {
                let mut tile = tile_of(&row(n, AgentState::Idle), Instant::now());
                tile.name.number = format!("#{n}");
                tile.set_chip(chip, Duration::from_secs(5));
                tile
            })
            .collect();
        let row = attention(&tiles, None, 80);
        let row: Vec<String> = row.into_iter().map(|r| r.0).collect();
        assert_eq!(row, ["! #5", "✗ #4", "● #2", "○ #1"]);
        assert_eq!(tiles[1].status, "finished · 5s ago · your turn");
        assert_eq!(tiles[0].status, "not started");
        let said = |chips: &[Chip]| out_of_view('↑', 2, chips.iter().copied()).unwrap();
        let (text, color) = said(&[Chip::NotStarted, Chip::Finished, Chip::Finished]);
        assert_eq!(text, "↑ 2 more · 2 finished · 1 not started");
        assert_eq!(color, Chip::Finished);
        let totals = Totals::of(&tiles);
        assert_eq!((totals.live(), totals.agents()), (4, 5));
        assert_eq!(totals.need().as_deref(), Some("1 waiting"));
        let totals = Totals::of(&tiles[..3]);
        assert_eq!(totals.need().as_deref(), Some("1 finished"));
        assert_eq!(Totals::of(&tiles[..1]).need(), None);
    }

    #[test]
    fn the_next_agent_waits_first_then_finished_and_the_ones_looked_at_last() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let pane = PaneId::for_test;
        let list = |of: &[(u32, u64)]| -> Vec<_> {
            of.iter().map(|(n, secs)| (pane(*n), at(*secs))).collect()
        };
        let next = |waits: &[(u32, u64)], ended: &[(u32, u64)], looked: &[(u32, u64)], here| {
            let looked = list(looked);
            let seen = |id| looked.iter().find(|l| l.0 == id).map(|l| l.1);
            let (waits, ended) = (list(waits), list(ended));
            let here: Option<u32> = here;
            let to = next_in_need(
                waits.into_iter(),
                ended.into_iter(),
                seen,
                here.map(PaneId::for_test),
            );
            to.map(|id| id.number())
        };
        assert_eq!(next(&[], &[], &[], None), None);
        // The longest wait, also against one that finished before it.
        assert_eq!(next(&[(1, 9), (2, 5)], &[(3, 1)], &[], None), Some(2));
        assert_eq!(next(&[(2, 5), (1, 5)], &[], &[], None), Some(1), "a tie");
        assert_eq!(next(&[], &[(3, 8), (4, 2)], &[], None), Some(4));
        // Not the one with the keys, and nobody else is nobody.
        assert_eq!(next(&[(1, 5), (2, 9)], &[], &[], Some(1)), Some(2));
        assert_eq!(next(&[(1, 5)], &[], &[], Some(1)), None);
        // One that was looked at and still waits goes after the rest, and
        // then in the order they were looked at.
        assert_eq!(next(&[(1, 5), (2, 9)], &[], &[(1, 10)], None), Some(2));
        assert_eq!(next(&[(1, 5)], &[(3, 8)], &[(1, 10)], None), Some(3));
        let both = [(1, 12), (2, 11)];
        assert_eq!(next(&[(1, 5), (2, 9)], &[], &both, None), Some(2));
        // Looked at before it asked is not looked at.
        assert_eq!(next(&[(1, 5), (2, 9)], &[], &[(1, 4)], None), Some(1));
        // A worker that asks counts for its chat, once.
        assert_eq!(next(&[(1, 5), (1, 8)], &[], &[], Some(1)), None);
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
                        let all = [p.header, p.column, p.grid, p.footer, b.head, b.attention];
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
        let seen = |count| a.view(count, 0, None).cells.len();
        assert_eq!((seen(6), seen(99)), (6, 6));
    }

    /// The tiles of `count` agents in a body with a chat open or not: columns,
    /// rows, the size of the first tile and whether the counts have a row.
    fn shown(size: (u16, u16), chat: bool, count: usize) -> (usize, usize, (u16, u16), bool) {
        let body = body(size.0, size.1);
        let parts = match chat {
            true => beside(body, false, false, 28).parts,
            false => areas(body),
        };
        let view = parts.view(count, 0, None);
        let cells = &view.cells;
        let cols = cells.iter().filter(|c| c.y == cells[0].y).count();
        let first = (cells[0].width, cells[0].height);
        (cols, view.rows, first, view.above.height == 1)
    }

    #[test]
    fn up_to_ten_agents_are_in_view_at_a_size_that_reads_well() {
        assert_eq!(shown((165, 40), true, 10), (3, 4, (34, 9), false));
        assert_eq!(shown((165, 40), true, 12), (3, 4, (34, 9), false));
        assert_eq!(shown((165, 40), true, 13), (3, 4, (34, 9), true));
        assert_eq!(shown((120, 38), true, 10), (2, 4, (35, 8), true));
        assert_eq!(shown((194, 33), true, 14), (3, 3, (40, 9), true));
        assert_eq!(shown((194, 33), false, 14), (4, 3, (38, 9), true));
        assert_eq!(shown((80, 24), false, 14), (1, 2, (54, 10), true));
        assert_eq!(shown((80, 24), false, 2), (1, 2, (54, 11), false));
    }

    #[test]
    fn a_low_grid_uses_the_smallest_tile_before_none() {
        assert_eq!(shown((60, 10), false, 1), (1, 1, (36, 8), false));
        assert_eq!(shown((60, 9), false, 1), (1, 1, (36, 7), false));
        assert_eq!(shown((60, 10), false, 5), (1, 1, (36, 6), true));
        assert_eq!(shown((60, 9), false, 5), (1, 1, (36, 7), false));
        assert_eq!(areas(body(60, 7)).view(5, 0, None), View::default());
    }

    #[test]
    fn the_first_row_moves_the_least_that_shows_the_tile_whole() {
        // 14 agents in three columns and three rows: five rows in all.
        let parts = beside(body(194, 33), false, false, 28).parts;
        let view = |top, keep| {
            let view = parts.view(14, top, keep);
            (view.top, view.first, view.cells.len())
        };
        assert_eq!(view(0, None), (0, 0, 9));
        assert_eq!(view(2, None), (2, 6, 8), "the last row is not full");
        assert_eq!(view(9, None), (2, 6, 8), "never past the end");
        assert_eq!(view(0, Some(8)), (0, 0, 9), "it is in view");
        assert_eq!(view(0, Some(9)), (1, 3, 9));
        assert_eq!(view(0, Some(13)), (2, 6, 8));
        assert_eq!(view(2, Some(4)), (1, 3, 9));
        assert_eq!(view(2, Some(0)), (0, 0, 9));
        // Every tile has the same size wherever the grid is.
        let sizes = |top| parts.view(14, top, None).cells[0];
        assert_eq!(sizes(0), sizes(1));
        assert_eq!(sizes(1), sizes(2));
    }

    #[test]
    fn what_is_out_of_view_is_counted_with_who_needs_the_user() {
        use Chip::{Failed, Idle, Waiting};
        let said = |more, chips: &[Chip]| out_of_view('↓', more, chips.iter().copied());
        assert_eq!(said(0, &[]), None);
        assert_eq!(said(3, &[Idle]), Some(("↓ 3 more".into(), Idle)));
        assert_eq!(
            said(3, &[Waiting, Idle, Failed]),
            Some(("↓ 3 more · 1 waiting · 1 failed".into(), Waiting))
        );
        assert_eq!(said(1, &[Failed]).unwrap().1, Failed);
        assert_eq!(said(0, &[Waiting]).unwrap().0, "↓ 1 waiting");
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
            (tile.place.as_str(), tile.usage),
            ("t1 p1", Usage::of("claude", "opus"))
        );
        let tile = tile_of(&row(1, AgentState::Idle), Instant::now());
        assert_eq!(tile.usage, Usage::of("claude", ""));
    }

    #[test]
    fn tile_holds_no_secrets() {
        let mut dirty = row(1, AgentState::Working);
        dirty.snap.engine = "claude\u{1b}[2J\u{7}".into();
        dirty.folder = Some("/srv/secret-token".into());
        let tile = tile_of(&dirty, Instant::now());
        assert_eq!(tile.usage.provider, Some(Provider::Anthropic));
        assert!(!format!("{tile:?}").contains("secret-token"));
    }

    #[test]
    fn cells_fill_the_grid_without_overlap() {
        for (w, h, shown, count) in [
            (80, 24, 9, 2),
            (140, 30, 99, 6),
            (80, 8, 5, 1),
            (27, 24, 4, 0),
            (10, 2, 4, 0),
        ] {
            let a = areas(body(w, h));
            let cells = a.view(shown, 0, None).cells;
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
    fn the_state_names_the_call_that_runs_and_stays_whole() {
        let now = Instant::now();
        let mut tile = tile_of(&row(1, AgentState::Working), now);
        tile.set_chip(Chip::Running, Duration::from_secs(44));
        let said = |tile: &Tile, width| with_using(status_row(tile, true), tile, width);
        assert_eq!(said(&tile, 80), "running 44s");
        let name = "MCP github search_issues".to_owned();
        for (secs, width, want) in [
            (3, 80, "running 44s · using MCP github search_issues 3s"),
            (3, 47, "running 44s · using MCP github search_issues 3s"),
            (3, 38, "running 44s · using MCP github sea… 3s"),
            (3, 31, "running 44s · using MCP git… 3s"),
            (3, 30, "running 44s"),
            (3, 5, "running 44s"),
            (1, 80, "running 44s · using MCP github search_issues"),
            (2, 80, "running 44s · using MCP github search_issues 2s"),
            (75, 80, "running 44s · using MCP github search_issues 1m15s"),
        ] {
            tile.using = Some((name.clone(), Duration::from_secs(secs)));
            assert_eq!(said(&tile, width), want, "{secs} {width}");
        }
        // While the user is waited for, only that is said.
        tile.set_chip(Chip::Waiting, Duration::from_secs(1));
        assert_eq!(said(&tile, 80), "waiting 1s");
    }

    #[test]
    fn cells_are_equal_and_share_the_whole_area() {
        let a = areas(body(165, 24));
        for (count, shape) in [(1, (1, 1)), (2, (2, 1)), (3, (2, 2)), (4, (2, 2))] {
            let cells = a.view(count, 0, None).cells;
            assert_eq!(cells.len(), count);
            assert_eq!(span(&cells).0, a.grid.width, "{count} tiles: width");
            let cols = cells.iter().filter(|c| c.y == cells[0].y).count();
            assert_eq!(cols, shape.0, "{count} tiles: columns");
            assert_eq!(span(&cells).1, a.grid.height, "{count} tiles: height");
            let widths = cells.iter().map(|c| c.width);
            assert!(widths.clone().max().unwrap() - widths.min().unwrap() <= 1);
        }
        let two = a.view(2, 0, None).cells;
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
            let _ = a.view(9, 4, Some(8));
        }
        assert_eq!(areas(body(1, 1)).view(9, 0, None), View::default());
    }

    fn waiting_tile(summary: Option<&str>, full_view: bool) -> Tile {
        let mut waiting = row(1, AgentState::Waiting);
        waiting.snap.ask = Some(crate::core::ai::agents::AskRef { id: 7, full_view });
        waiting.summary = summary.map(str::to_owned);
        tile_of(&waiting, Instant::now())
    }

    #[test]
    fn an_ask_is_whole_in_the_rows_that_show_all_of_it() {
        let text = "run in pane 1 \u{b7} cargo test";
        let tile = waiting_tile(Some(text), false);
        let width = text_width(text);
        assert_eq!(ask_rows(&tile, width, 3), (vec![text.to_owned()], true));
        assert_eq!(status_row(&tile, true), "waiting 0s");
        let (rows, whole) = ask_rows(&tile, width - 1, 3);
        assert_eq!((rows.len(), whole), (2, true));
        assert_eq!(status_row(&tile, false), format!("waiting 0s{ANSWER}"));
        assert_eq!(ask_rows(&tile, width, 0), (Vec::new(), false));
        let (rows, whole) = ask_rows(&tile, 10, 1);
        assert_eq!((rows, whole), (vec!["run in …".to_owned()], false));
    }

    #[test]
    fn rows_that_hide_a_space_or_break_a_word_are_not_whole() {
        let whole = |text: &str, width: usize| {
            let (rows, whole) = ask_rows(&waiting_tile(Some(text), false), width, 4);
            assert!(rows.len() > 1, "{rows:?}");
            whole
        };
        assert!(whole("git status \u{b7} run in pane 3 (/a/b)", 12));
        // The folder is the last word and goes on in the next row.
        assert!(whole(
            "ls \u{b7} run in pane 3 (/a/very/long/folder/of/a/task)",
            16
        ));
        // Two spaces at the end of a row would look like one.
        assert!(!whole("rm a  b \u{b7} run in pane 3", 4));
        // A name cut in two reads as two names.
        assert!(!whole("rm averylongnameofafile b", 12));
    }

    #[test]
    fn a_worker_is_answered_in_its_chat() {
        use crate::core::ai::orchestra::{RunId, WorkerId, WorkerKey};
        let mut tile = waiting_tile(Some("ls"), false);
        assert!(ask_rows(&tile, 80, 4).1);
        let (run, worker) = (RunId(1), WorkerId(1));
        tile.key = AgentKey::Worker(tile.key.pane(), WorkerKey { run, worker });
        assert!(!ask_rows(&tile, 80, 4).1);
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
    fn the_column_goes_by_number() {
        let tasks = [
            task(2, TaskState::Done, 9),
            task(1, TaskState::Todo, 5),
            task(3, TaskState::Doing, 1),
            task(4, TaskState::Review, 1),
            task(5, TaskState::Doing, 7),
            task(6, TaskState::Doing, 7),
        ];
        let ids: Vec<u32> = ordered(&tasks).iter().map(|t| t.id.0).collect();
        assert_eq!(ids, [1, 2, 3, 4, 5, 6]);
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
