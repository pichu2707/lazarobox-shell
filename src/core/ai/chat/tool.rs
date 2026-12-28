//! Tool rows: what the transcript shows of a tool call. A row is made only
//! from the `ToolCall` and `ToolResult` events of the host that ran the call;
//! answer text is never read for them. Rows are shown, never stored and never
//! sent to the engine (like reasoning).

use std::time::Instant;

use super::{
    ChatState, Entry, Phase,
    engine::{CallId, ToolStatus},
    transcript::{self, Scroll},
};

/// What a result row shows for a call whose turn ended before its result.
pub const NO_RESULT: &str = "the turn ended first";
/// The same for a command that was running: the end of its turn kills it.
pub const STOPPED: &str = "the turn ended first; the command was stopped";

/// The same for a write to GitHub that had started: nobody knows if it went.
pub const MAYBE_SENT: &str =
    "the turn ended first; it may have been sent: check GitHub before you ask again";

/// A command that runs: since when, and the last lines it printed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Live {
    pub since: Instant,
    pub lines: Vec<String>,
}

/// One tool call as the transcript shows it: the call and, once the host
/// reports it, its result.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ToolRow {
    id: CallId,
    name: String,
    summary: String,
    result: Option<(ToolStatus, String)>,
    live: Option<Live>,
}

impl ToolRow {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The short, sanitized argument summary.
    pub fn summary(&self) -> &str {
        &self.summary
    }

    /// The command of this call, while it runs.
    pub fn live(&self) -> Option<&Live> {
        self.live.as_ref()
    }

    /// The status and the short summary of the result, once it arrived.
    pub fn result(&self) -> Option<(ToolStatus, &str)> {
        self.result
            .as_ref()
            .map(|(status, text)| (*status, &**text))
    }
}

/// Whether the tool `name` writes to GitHub.
fn is_github_write(name: &str) -> bool {
    crate::core::ai::tools::github_write::NAMES.contains(&name)
}

impl ChatState {
    /// A call was announced: its row appears, above the answer being written
    /// (a row is part of how the answer came to be, like reasoning). Ignored
    /// when the id already has a row, so a call is shown once. A tool event
    /// is stream activity, so the "still waiting" text goes.
    pub(super) fn tool_call(&mut self, id: CallId, name: String, summary: String) {
        if self.tool_row(id).is_some() {
            return;
        }
        self.text_since_tool = false;
        self.notice_since_tool = false;
        if let Phase::Waiting { slow } = &mut self.phase {
            *slow = false;
            self.clock_reset();
        }
        let row = Entry::Tool(ToolRow {
            id,
            name,
            summary,
            result: None,
            live: None,
        });
        let live_answer = (self.phase == Phase::Streaming)
            .then(|| {
                self.entries
                    .iter()
                    .rposition(|e| matches!(e, Entry::Message(_)))
            })
            .flatten();
        match live_answer {
            Some(at) => self.entries.insert(at, row),
            None => self.entries.push(row),
        }
    }

    /// The result of a call: completes its row. A result for an id with no
    /// row, or whose row already has one, is ignored: a call is paired once.
    pub(super) fn tool_result(&mut self, id: CallId, status: ToolStatus, summary: String) {
        let done = self.keeping_view(|chat| {
            let row = chat.tool_row(id).filter(|row| row.result.is_none());
            row.map(|row| {
                row.result = Some((status, summary));
                row.live = None;
            })
        });
        if done.is_some()
            && let Some((_, number)) = self.expected_typed.take_if(|(call, _)| *call == id)
            && status == ToolStatus::Ok
        {
            self.typed_not_run = Some(number);
        }
    }

    /// The command of call `id` runs and printed `lines` last.
    pub(super) fn tool_live(&mut self, id: CallId, lines: Vec<String>, now: Instant) {
        self.keeping_view(|chat| {
            if let Some(row) = chat.tool_row(id)
                && row.result.is_none()
            {
                let since = row.live.as_ref().map_or(now, |live| live.since);
                row.live = Some(Live { since, lines });
            }
        });
    }

    /// The program of call `id` is over: nothing of it is running.
    pub(super) fn tool_ended(&mut self, id: CallId) {
        self.keeping_view(|chat| {
            if let Some(row) = chat.tool_row(id) {
                row.live = None;
            }
        });
    }

    /// Since when the running command of the chat runs.
    pub fn live_since(&self) -> Option<Instant> {
        Some(self.running_row()?.live.as_ref()?.since)
    }

    /// The line of the command the chat runs now.
    pub fn running_command(&self) -> Option<&str> {
        let row = self.running_row()?;
        // The row of a GitHub write is only its number.
        Some(if is_github_write(row.name()) {
            row.name()
        } else {
            row.summary()
        })
    }

    /// Whether that command is one whose changed files are listed after it.
    pub fn runs_shell_line(&self) -> bool {
        self.running_row()
            .is_some_and(|row| row.name() == "run_shell")
    }

    fn running_row(&self) -> Option<&ToolRow> {
        self.entries.iter().rev().find_map(|e| match e {
            Entry::Tool(row) if row.live.is_some() => Some(row),
            _ => None,
        })
    }

    /// Runs `change` on the rows without moving what a scrolled user reads:
    /// rows that grow or shrink above the first visible line move it along.
    fn keeping_view<T>(&mut self, change: impl FnOnce(&mut Self) -> T) -> T {
        let pinned = match (self.scroll, self.cache.shown()) {
            (Scroll::Pinned(top), Some(shown)) => Some((top, shown)),
            _ => None,
        };
        let out = change(self);
        if let Some((top, (width, before))) = pinned {
            let after = transcript::build(self, width);
            let same = before
                .iter()
                .zip(&after)
                .take_while(|(a, b)| a == b)
                .count();
            if top > same {
                let top = (top + after.len()).saturating_sub(before.len()).max(same);
                self.scroll = Scroll::Pinned(top);
            }
        }
        out
    }

    /// The turn is over: a call that never got its result ends as an error
    /// row, so no row stays pending.
    pub(super) fn settle_tool_rows(&mut self) {
        for entry in &mut self.entries {
            if let Entry::Tool(row) = entry
                && row.result.is_none()
            {
                let why = match row.live.take() {
                    Some(_) if is_github_write(&row.name) => MAYBE_SENT,
                    Some(_) => STOPPED,
                    None => NO_RESULT,
                };
                row.result = Some((ToolStatus::Error, why.to_owned()));
            }
        }
    }

    fn tool_row(&mut self, id: CallId) -> Option<&mut ToolRow> {
        self.entries.iter_mut().find_map(|e| match e {
            Entry::Tool(row) if row.id == id => Some(row),
            _ => None,
        })
    }
}
