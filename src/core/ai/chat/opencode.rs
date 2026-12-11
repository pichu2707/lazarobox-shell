//! The decoder of `opencode run --format json` output: one JSON event per
//! line. Pure: bytes in, `StreamEvent`s out, whatever the chunking.
//!
//! What the CLI prints (opencode 2.2.2, `tests/fixtures/opencode/`):
//!
//! - `step_start` opens a model step; nothing we show. `step_finish` (seen in
//!   opencode 1.x, not in a 2.2.2 text run) is known and skipped too.
//! - a `text` event holds one text part of the answer in `part.text`. A second
//!   part starts a new paragraph.
//! - **no end event**: a clean turn is a process that exits 0 after its text,
//!   so the stream's end is the stop ([`finish`](StreamDecoder::finish)). A
//!   stream that ends with no text and no error was interrupted.
//! - an `error` event (`error.message`) fails the turn; the process then exits
//!   with 1.
//! - **no reasoning**: the run is started without `--thinking`.
//! - a `tool_use` event means the permissions that deny every action did not
//!   hold (see [`CONFIG`]): the turn ends with an error and the runtime stops
//!   the process. The jail is what actually stops the tool. That event kind is
//!   from opencode's docs and 1.x, not yet seen from 2.2.2.
//! - any other kind of event ends the turn with an error: an allowlist, so a
//!   newer opencode that adds a kind fails closed.
//! - a line that does not start with `{` is ignored.

use serde_json::Value;

use super::engine::{ChatError, Finish, StreamEvent};
use super::stream::{
    CLI_LINE_CAP, Lines, StreamDecoder, TooLong, emit, error_message, finish_with, malformed,
    too_long,
};
use crate::core::ai::parse;

/// The failure of a turn in which opencode started a tool.
pub const TOOL_REFUSED: &str = "opencode tried to use a tool";

/// The failure of a turn in which opencode sent an event kind we do not know.
pub const UNKNOWN_EVENT: &str =
    "opencode sent an event this version of lazarobox does not know; update lazarobox";

/// The config every turn runs with (`OPENCODE_CONFIG_CONTENT`): one rule that
/// denies every action. `opencode debug config` shows opencode 2.2.2 reads it.
/// That deny-all removes every built-in tool is NOT yet proven (the docs do
/// not say it does): the decoder, which ends the turn on any tool event, and
/// the jail are the backstops. No `ask` can happen: nothing is allowed.
pub const CONFIG: &str = r#"{"permissions":[{"action":"*","resource":"*","effect":"deny"}]}"#;

/// The variables every turn runs with, next to [`CONFIG`]. Project config is
/// not read (the folder is the private one anyway), no update check runs and
/// the user's Claude Code files are not read. The names come from the opencode
/// binary; `opencode debug config` only proves `OPENCODE_CONFIG_CONTENT`.
pub const ENV: [(&str, &str); 5] = [
    ("OPENCODE_DISABLE_PROJECT_CONFIG", "1"),
    ("OPENCODE_CONFIG_PROJECT_DISABLE", "1"),
    ("OPENCODE_DISABLE_AUTOUPDATE", "1"),
    ("OPENCODE_DISABLE_CLAUDE_CODE", "1"),
    ("OPENCODE_DISABLE_CLAUDE_CODE_SKILLS", "1"),
];

/// The version text of an opencode that lazarobox does not drive, or `None`
/// when `version` (the `--version` line) says major 2. The pinned flags and
/// permission names are v2's; v1 names them differently. An unknown version
/// is refused too, as `"unknown"`.
pub fn unsupported_version(version: Option<&str>) -> Option<String> {
    match version.and_then(parse::version_triplet) {
        Some((2, _, _)) => None,
        Some((major, minor, patch)) => Some(format!("{major}.{minor}.{patch}")),
        None => Some("unknown".to_owned()),
    }
}

/// Decodes the JSON output of `opencode run --format json`.
pub struct OpencodeDecoder {
    lines: Lines,
    ended: bool,
    /// A text part went out: the next one starts a new paragraph.
    answered: bool,
}

impl OpencodeDecoder {
    pub fn new() -> Self {
        Self {
            lines: Lines::new(CLI_LINE_CAP),
            ended: false,
            answered: false,
        }
    }

    /// Events of one line.
    fn line(&mut self, line: &[u8]) -> Vec<StreamEvent> {
        if line.trim_ascii_start().first() != Some(&b'{') {
            return vec![];
        }
        let Ok(value) = serde_json::from_str::<Value>(&String::from_utf8_lossy(line)) else {
            return vec![malformed()];
        };
        match value["type"].as_str() {
            Some("text") => self.text(&value),
            Some("error") => {
                let text = value["error"]["message"].as_str().unwrap_or("");
                vec![StreamEvent::Error(ChatError::Failed(error_message(text)))]
            }
            Some("tool_use") => vec![StreamEvent::Error(ChatError::Failed(TOOL_REFUSED.into()))],
            Some("step_start" | "step_finish") => vec![],
            _ => vec![StreamEvent::Error(ChatError::Failed(UNKNOWN_EVENT.into()))],
        }
    }

    fn text(&mut self, value: &Value) -> Vec<StreamEvent> {
        let Some(text) = value["part"]["text"].as_str().filter(|t| !t.is_empty()) else {
            return vec![];
        };
        let sep = if self.answered { "\n\n" } else { "" };
        self.answered = true;
        vec![StreamEvent::Delta(format!("{sep}{text}"))]
    }

    fn lines_events(&mut self, lines: Vec<Result<Vec<u8>, TooLong>>) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        for line in lines {
            if self.ended {
                break;
            }
            let events = line.map_or_else(|TooLong| vec![too_long()], |l| self.line(&l));
            emit(&mut self.ended, &mut out, events);
        }
        out
    }
}

impl Default for OpencodeDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamDecoder for OpencodeDecoder {
    fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        if self.ended {
            return Vec::new();
        }
        let lines = self.lines.feed(bytes);
        self.lines_events(lines)
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.ended {
            let rest = self.lines.rest();
            out = self.lines_events(vec![rest]);
        }
        // The stream's end is the stop, once there is an answer.
        if !self.ended && self.answered {
            emit(
                &mut self.ended,
                &mut out,
                vec![StreamEvent::Done(Finish::Stop)],
            );
        }
        finish_with(&mut self.ended, out)
    }
}

#[cfg(test)]
mod tests;
