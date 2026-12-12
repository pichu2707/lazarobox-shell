//! The agent overview's pure core: one row per lazarobox agent (a built-in
//! chat pane or an orchestra worker), its state, the order the rows come in,
//! the clock that says since when an agent is in its state and the cut of a
//! row to the width of the panel. No IO, no ratatui. A row never holds
//! message content: only the state, where the agent runs and what it runs on.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use unicode_segmentation::UnicodeSegmentation;

use super::{chat::wrap::text_width, orchestra::WorkerKey, sanitize};
use crate::core::{layout::PaneId, tasks::TaskId};

/// Who an agent is: a chat pane, or one worker of a run that a chat pane
/// started.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum AgentKey {
    Chat(PaneId),
    Worker(PaneId, WorkerKey),
}

impl AgentKey {
    /// The chat pane the agent is, or belongs to.
    pub fn pane(self) -> PaneId {
        match self {
            Self::Chat(pane) | Self::Worker(pane, _) => pane,
        }
    }

    /// Position among the agents of one pane: the chat, then its workers.
    fn rank(self) -> Option<(u64, u32)> {
        match self {
            Self::Chat(_) => None,
            Self::Worker(_, key) => Some((key.run.0, key.worker.0)),
        }
    }
}

/// What an agent is doing, as the overview names it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AgentState {
    /// A pending approval: it cannot go on without the user.
    Waiting,
    Working,
    Idle,
    Done,
    Failed,
    Cancelled,
    TimedOut,
}

impl AgentState {
    /// The text a row shows for the state.
    pub fn label(self) -> &'static str {
        match self {
            Self::Waiting => "waiting",
            Self::Working => "working",
            Self::Idle => "idle",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed out",
        }
    }

    /// Whether a row carries the mark that asks for the user.
    pub fn has_mark(self) -> bool {
        self == Self::Waiting
    }

    /// Waiting first, then working, then the rest.
    fn group(self) -> u8 {
        match self {
            Self::Waiting => 0,
            Self::Working => 1,
            _ => 2,
        }
    }
}

/// What one chat pane knows of one agent: no tab, no folder, no clock, and
/// never a message.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentSnap {
    pub key: AgentKey,
    pub state: AgentState,
    /// Empty when the agent has no engine yet.
    pub engine: String,
    pub model: Option<String>,
    /// How long a worker ran, once it ended; the clock stops there.
    pub ended_after: Option<Duration>,
    /// The approval the agent waits on, if it has one.
    pub ask: Option<AskRef>,
}

/// Which approval an agent waits on, and whether it must be read in full in
/// the chat: never its text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AskRef {
    pub id: u64,
    pub full_view: bool,
}

/// The widest the panel is drawn.
pub const POPUP_MAX_WIDTH: u16 = 160;
/// The columns the ask line is indented by.
pub const ASK_INDENT: usize = 2;

/// The columns of the ask line under the selected row, when the panel over an
/// area of `width` by `height` with `rows` rows draws it at all: not in a
/// panel too small, nor with a single body line. One place, for the renderer
/// and for the key.
pub fn ask_room(width: u16, height: u16, rows: usize) -> Option<usize> {
    let lines = u16::try_from(rows.max(1) + 1).unwrap_or(u16::MAX);
    let (width, height) = (
        width.min(POPUP_MAX_WIDTH),
        height.min(lines.saturating_add(3)),
    );
    if width < 3 || height < 3 {
        return None;
    }
    let inner = height - 2;
    let body = inner - u16::from(inner > 1);
    (body > 1).then(|| usize::from(width - 2))
}

/// `raw` on one line, and whether that line stands for what the chat shows:
/// false when a line break or a tab was turned into a space, or a control
/// character is left (the chat draws those differently).
pub fn summary_line(raw: &str) -> (String, bool) {
    let line = raw.replace(['\n', '\r', '\t'], " ");
    let same = !raw.contains(['\n', '\r', '\t']) && !line.chars().any(char::is_control);
    (line, same)
}

/// Whether the ask line shows all of `summary` in that panel. Measured per
/// grapheme cluster as ratatui draws it, which also drops a cluster of no
/// width: a summary with one is never whole.
pub fn ask_fits(width: u16, height: u16, rows: usize, summary: &str) -> bool {
    ask_room(width, height, rows).is_some_and(|room| fits_in(room, ASK_INDENT, summary))
}

/// Whether `text`, after `indent` columns, is drawn whole in `room` columns:
/// per grapheme cluster, and a cluster of no width is dropped by the drawing,
/// so a text with one is never whole. One rule, for every place that asks.
pub fn fits_in(room: usize, indent: usize, text: &str) -> bool {
    let drops = text.graphemes(true).any(|g| UnicodeWidthStr::width(g) == 0);
    !drops && indent + text_width(text) <= room
}

/// One line of the overview.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentRow {
    pub snap: AgentSnap,
    pub tab: usize,
    pub folder: Option<String>,
    /// When the agent entered its state, from [`AgentClock`].
    pub since: Option<Instant>,
    /// What the pending ask would do, as the chat shows it: one sanitized line.
    pub summary: Option<String>,
    /// The task the agent was launched for, if any.
    pub task: Option<TaskId>,
}

impl AgentRow {
    /// How long the agent is in its state: a worker that ended says how long
    /// it ran; any other counts from `since` and never reads below zero.
    pub fn elapsed(&self, now: Instant) -> Duration {
        self.snap
            .ended_after
            .or_else(|| self.since.map(|since| now.saturating_duration_since(since)))
            .unwrap_or_default()
    }
}

/// `Ns` below a minute, `MmSSs` from a minute.
pub fn elapsed_text(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m{:02}s", secs / 60, secs % 60)
    }
}

/// Sorts the rows: waiting, working, the rest; inside a group by tab, pane
/// and worker, so no clock moves a row.
pub fn order(rows: &mut [AgentRow]) {
    rows.sort_by_key(|row| {
        (
            row.snap.state.group(),
            row.tab,
            row.snap.key.pane(),
            row.snap.key.rank(),
        )
    });
}

/// Text of a row as one clean line: escapes gone, controls turned to spaces.
fn plain(text: &str) -> String {
    let clean = sanitize::clean(text);
    let line: String = clean
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line.trim().to_owned()
}

fn cols(text: &str) -> usize {
    text.chars().filter_map(UnicodeWidthChar::width).sum()
}

/// `text` in at most `room` columns; a cut ends with `…`.
fn cut(text: &str, room: usize) -> String {
    if cols(text) <= room {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > room {
            break;
        }
        used += w;
        out.push(c);
    }
    if room > 0 {
        out.push('…');
    }
    out
}

/// The row as one line of at most `width` columns. What does not fit goes in
/// a fixed order: the folder, then the model, then the engine; the mark, the
/// state, the tab and pane and the elapsed time stay. A cut piece ends with
/// `…`, and so does the line if even the kept part is too long.
pub fn fit_line(row: &AgentRow, now: Instant, width: usize) -> String {
    let snap = &row.snap;
    let mark = if snap.state.has_mark() { '!' } else { ' ' };
    let place = match snap.key {
        AgentKey::Chat(pane) => format!("t{} p{}", row.tab + 1, pane.number()),
        AgentKey::Worker(pane, key) => {
            format!("t{} p{} w{}", row.tab + 1, pane.number(), key.worker.0)
        }
    };
    let head = format!(
        "{mark} {:<9} {place} {}",
        snap.state.label(),
        elapsed_text(row.elapsed(now))
    );
    // Display order: engine, model, folder; cut order is the reverse.
    let mut parts = [
        plain(&snap.engine),
        plain(snap.model.as_deref().unwrap_or_default()),
        plain(row.folder.as_deref().unwrap_or_default()),
    ];
    let mut over = (cols(&head)
        + parts
            .iter()
            .filter(|p| !p.is_empty())
            .map(|p| cols(p) + 1)
            .sum::<usize>())
    .saturating_sub(width);
    for part in parts.iter_mut().rev() {
        let have = cols(part);
        if over == 0 || have <= 1 {
            continue;
        }
        let keep = have.saturating_sub(over).max(1);
        *part = cut(part, keep);
        over = over.saturating_sub(have.saturating_sub(cols(part)));
    }
    let mut line = head;
    for part in parts.iter().filter(|p| !p.is_empty()) {
        line.push(' ');
        line.push_str(part);
    }
    cut(&line, width)
}

/// An agent entered a state: `from` is `None` the first time it is seen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Transition {
    pub key: AgentKey,
    pub from: Option<AgentState>,
    pub to: AgentState,
}

/// Since when each agent is in its state. It is fed the states of every
/// agent after each update, so the chats and the approvals need no clock of
/// their own, and what it reports changing is what the alerts react to.
#[derive(Default, Debug)]
pub struct AgentClock {
    seen: HashMap<AgentKey, (AgentState, Instant)>,
}

impl AgentClock {
    /// Takes the states as they are `now`: a new key or a changed state is
    /// stamped and reported once, an unchanged one keeps its stamp, a key
    /// that is no longer listed is forgotten. A changed state is stamped `now`, or keeps
    /// the previous stamp when `now` is earlier than it.
    pub fn observe(&mut self, states: &[(AgentKey, AgentState)], now: Instant) -> Vec<Transition> {
        let listed: HashSet<AgentKey> = states.iter().map(|&(key, _)| key).collect();
        self.seen.retain(|key, _| listed.contains(key));
        let mut changes = Vec::new();
        for &(key, to) in states {
            let from = self.seen.get(&key).copied();
            if from.is_some_and(|(state, _)| state == to) {
                continue;
            }
            let at = from.map_or(now, |(_, at)| at.max(now));
            self.seen.insert(key, (to, at));
            changes.push(Transition {
                key,
                from: from.map(|(state, _)| state),
                to,
            });
        }
        changes
    }

    /// When the agent entered its current state, if it is listed.
    pub fn since(&self, key: AgentKey) -> Option<Instant> {
        self.seen.get(&key).map(|&(_, at)| at)
    }
}

#[cfg(test)]
mod tests;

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
        ("👨\u{200d}👩\u{200d}👧 x", 3, "👨\u{200d}…"),
        ("👨\u{200d}👩\u{200d}👧 x", 5, "👨\u{200d}👩\u{200d}…"),
        ("👨\u{200d}👩\u{200d}👧 x", 7, "👨\u{200d}👩\u{200d}👧…"),
        ("👨\u{200d}👩\u{200d}👧 x", 20, "👨\u{200d}👩\u{200d}👧 x"),
        ("❤\u{fe0f} ab", 0, ""),
        ("❤\u{fe0f} ab", 1, "…"),
        ("❤\u{fe0f} ab", 2, "❤\u{fe0f}…"),
        ("❤\u{fe0f} ab", 3, "❤\u{fe0f} …"),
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
        ("a\u{1}b\tc", 2, "a\u{1}…"),
        ("a\u{1}b\tc", 3, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 5, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 7, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 20, "a\u{1}b\tc"),
    ];

    #[test]
    fn output_is_pinned() {
        for (text, room, want) in CASES {
            assert_eq!(cut(text, *room), *want, "{text:?} in {room}");
        }
    }
}
