//! `memory_note`: the model's note for the project memory. Pure: the
//! arguments are checked here and nothing is written. A text that would not
//! fit is refused, never cut, and no refusal echoes the note (D4, D10).

use super::{
    ToolError,
    registry::{ArgDef, ArgKind, ArgValue, Parsed},
};
use crate::core::ai::memory::{kind::MemKind, local::screen::masked};

pub const DESCRIPTION: &str = "Save one small note of this project's memory after a decision, a fix or a discovery worth keeping for later chats. kind is required: decision, architecture, bugfix, discovery, pattern, config or preference. area is a short folder of the repository such as src/app, at most 80 characters (optional). text is at most 600 characters and 6 lines, written from your answer, never from your reasoning. refs are at most 5 paths relative to the repository (optional). Never put secrets or personal data in a note.";

/// What the model is told when its note was not saved. Fixed texts: none
/// echoes the note, and none carries a path of the machine.
pub const OFF: &str = "note not saved: project memory is off";
pub const NO_PROJECT: &str = "note not saved: this chat has no project folder";
pub const TURN_LIMIT: &str = "note not saved: 5 notes were already saved in this turn";
pub const CHAT_LIMIT: &str = "note not saved: 20 notes were already saved in this chat";
pub const READ_ONLY: &str = "note not saved: the memory folder is read-only";
pub const DUPLICATE: &str = "note not saved: the project already has this note";
pub const KEPT: &str = "note not saved: the user kept the existing note";
pub const REPLACED: &str = "note not saved: the note it would replace was replaced by another note";
pub const WRITE_FAILED: &str = "note not saved: the memory could not be written";
pub const UNAVAILABLE: &str = "note not saved: the memory is not available";

const TEXT_CAP: usize = 600;
const MAX_LINES: usize = 6;
const MAX_REFS: usize = 5;
const AREA_CAP: usize = 80;

/// Byte bounds well above the limits, so an over-long field reaches the
/// check that names what to shorten.
const BYTES: ArgKind = ArgKind::Str { max: 64 * 1024 };

const fn arg(name: &'static str, required: bool) -> ArgDef {
    ArgDef {
        name,
        kind: BYTES,
        required,
        gate: None,
    }
}

/// `kind` is optional in the table so a missing one has its own refusal.
pub const ARGS: &[ArgDef] = &[
    arg("kind", false),
    arg("area", false),
    arg("text", true),
    ArgDef {
        name: "refs",
        kind: ArgKind::StrList {
            items: 64,
            each: 1024,
        },
        required: false,
        gate: None,
    },
];

/// A note the model asked to save, checked but not yet screened.
#[derive(Clone, PartialEq, Eq)]
pub struct MemoryNote {
    pub kind: MemKind,
    pub area: String,
    pub text: String,
    pub refs: Vec<String>,
}

/// Never prints the text: only its length, so no `{:?}` leaks a note.
impl std::fmt::Debug for MemoryNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MemoryNote")
            .field("kind", &self.kind)
            .field("area", &masked(&self.area))
            .field("text_len", &self.text.len())
            .field("refs", &self.refs.len())
            .finish()
    }
}

impl MemoryNote {
    /// The line of the call in the transcript: the kind and the area (masked)
    /// only, never the text, which is not screened yet.
    pub fn argument(&self) -> String {
        match masked(&self.area).as_str() {
            "" => self.kind.as_str().to_owned(),
            area => format!("{} · {area}", self.kind.as_str()),
        }
    }
}

/// The note the arguments describe, or why the model must rewrite it.
pub fn parse(parsed: &Parsed) -> Result<MemoryNote, ToolError> {
    let text = |name| match parsed.get(name) {
        Some(ArgValue::Str(text)) => Some(text.as_str()),
        _ => None,
    };
    let kind = MemKind::parse(text("kind").ok_or(ToolError::NoteKindMissing)?)
        .ok_or(ToolError::NoteKind)?;
    let body = text("text").ok_or(ToolError::MissingArgument)?.trim();
    if body.is_empty() {
        return Err(ToolError::NoteEmpty);
    }
    if body.chars().count() > TEXT_CAP {
        return Err(ToolError::NoteTooLong);
    }
    if line_count(body) > MAX_LINES {
        return Err(ToolError::NoteLines);
    }
    let refs = match parsed.get("refs") {
        Some(ArgValue::List(refs)) => refs.clone(),
        _ => Vec::new(),
    };
    if refs.len() > MAX_REFS || !refs.iter().all(|r| repo_relative(r)) {
        return Err(ToolError::NoteRefs);
    }
    let area = text("area").unwrap_or_default();
    if !area.is_empty() && (area.chars().count() > AREA_CAP || !repo_relative(area)) {
        return Err(ToolError::NoteArea);
    }
    Ok(MemoryNote {
        kind,
        area: area.to_owned(),
        text: body.to_owned(),
        refs,
    })
}

/// Lines of a text, breaking on `\n`, `\r\n`, a lone `\r`, U+2028 and U+2029.
fn line_count(body: &str) -> usize {
    let mut count = 1;
    let mut chars = body.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        if matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            count += 1;
        }
    }
    count
}

/// A path inside the repository: not absolute, not a drive, not the home, no
/// `..` step on either separator, no control character, no space at the
/// ends.
fn repo_relative(path: &str) -> bool {
    !path.is_empty()
        && path.trim() == path
        && !path.starts_with(['/', '\\', '~'])
        && path.as_bytes().get(1) != Some(&b':')
        && !path.chars().any(char::is_control)
        && !path.split(['/', '\\']).any(|step| step == "..")
}

#[cfg(test)]
mod tests;
