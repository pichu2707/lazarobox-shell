//! `memory_note`: the model's note for the project memory. Pure: the
//! arguments are checked here and nothing is written. A text that would not
//! fit is refused, never cut, and no refusal echoes the note (D4, D10).

use super::{
    ToolError,
    registry::{ArgDef, ArgKind, ArgValue, Parsed},
};
use crate::core::ai::memory::kind::MemKind;

pub const DESCRIPTION: &str = "Save one small note of this project's memory after a decision, a fix or a discovery worth keeping for later chats. kind is required: decision, architecture, bugfix, discovery, pattern, config or preference. area is the part of the project (optional). text is at most 600 characters and 6 lines, written from your answer, never from your reasoning. refs are at most 5 paths relative to the repository (optional). Never put secrets or personal data in a note.";

const TEXT_CAP: usize = 600;
const MAX_LINES: usize = 6;
const MAX_REFS: usize = 5;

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
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct MemoryNote {
    pub kind: MemKind,
    pub area: String,
    pub text: String,
    pub refs: Vec<String>,
}

impl MemoryNote {
    /// The line of the call in the transcript: the kind and the area only,
    /// never the text, which is not screened yet.
    pub fn argument(&self) -> String {
        match self.area.as_str() {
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
    if body.lines().count() > MAX_LINES {
        return Err(ToolError::NoteLines);
    }
    let refs = match parsed.get("refs") {
        Some(ArgValue::List(refs)) => refs.clone(),
        _ => Vec::new(),
    };
    if refs.len() > MAX_REFS || !refs.iter().all(|r| repo_relative(r)) {
        return Err(ToolError::NoteRefs);
    }
    Ok(MemoryNote {
        kind,
        area: text("area").unwrap_or_default().trim().to_owned(),
        text: body.to_owned(),
        refs,
    })
}

/// A path inside the repository: not absolute, not a drive, not the home, no
/// `..` step on either separator, no control character.
fn repo_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with(['/', '\\', '~'])
        && path.as_bytes().get(1) != Some(&b':')
        && !path.chars().any(char::is_control)
        && !path.split(['/', '\\']).any(|step| step == "..")
}

#[cfg(test)]
mod tests;
