//! The chat tool `run_shell`: one whole shell command line, run in the
//! background. Pure: no IO. Nothing offers or runs the tool yet.

mod lex;

use super::allow::TIMEOUT_MAX;
use super::command::{MAX_COMMAND_BYTES, UNBALANCED, is_invisible};
use super::registry::{ArgDef, ArgKind};
use crate::core::ai::sanitize::is_format;

/// Why a command is refused before any prompt. The text is fixed and never
/// echoes the command, so it may go back to a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Empty,
    TooLong,
    Newline,
    Control,
    Invisible,
    Heredoc,
    Quotes,
    Sudo,
    LoneCd,
}

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Refusal::Empty => "the command is empty",
            Refusal::TooLong => {
                "the command is longer than 4096 bytes: write a script with write_file and run it"
            }
            Refusal::Newline => {
                "the command has a line break: send one line, or write a script with write_file"
            }
            Refusal::Control => "the command has a control character (a tab counts)",
            Refusal::Invisible => "the command has an invisible or text-direction character",
            Refusal::Heredoc => "the command uses a heredoc: write the file with write_file",
            Refusal::Quotes => UNBALANCED,
            Refusal::Sudo => {
                "sudo cannot work here: call run_in_pane, where the user can type the password"
            }
            Refusal::LoneCd => {
                "a folder change does not last between calls: pass `cwd` with the command, or call \
                 run_in_pane to move the user's pane"
            }
        }
    }
}

/// Accepts one line that the user can read whole, as bash will, and that can
/// work in the background. It never rewrites: the text that passes is the text
/// to show and to run.
pub fn check_text(command: &str) -> Result<(), Refusal> {
    read(command).map(|_| ())
}

fn read(command: &str) -> Result<lex::Line, Refusal> {
    if command.len() > MAX_COMMAND_BYTES {
        return Err(Refusal::TooLong);
    }
    for c in command.chars() {
        match c {
            '\n' | '\r' => return Err(Refusal::Newline),
            c if c.is_control() => return Err(Refusal::Control),
            c if is_format(c) || is_invisible(c) => return Err(Refusal::Invisible),
            _ => {}
        }
    }
    if command.trim().is_empty() {
        return Err(Refusal::Empty);
    }
    let line = lex::lex(command)?;
    if line.commands.iter().any(|words| runs_sudo(words)) {
        return Err(Refusal::Sudo);
    }
    let first = line.commands.first().and_then(|words| words.first());
    if !line.compound && first.is_some_and(|word| word == "cd") {
        return Err(Refusal::LoneCd);
    }
    Ok(line)
}

/// The arguments of `run_shell`. The `command` cap here only bounds what is
/// read: the text check refuses a long command with its own words.
pub const SHELL_ARGS: &[ArgDef] = &[
    ArgDef {
        name: "command",
        kind: ArgKind::Str { max: 64 * 1024 },
        required: true,
        gate: None,
    },
    ArgDef {
        name: "cwd",
        kind: ArgKind::Str { max: 512 },
        required: false,
        gate: None,
    },
    ArgDef {
        name: "timeout_secs",
        kind: ArgKind::Int {
            min: 1,
            max: TIMEOUT_MAX,
        },
        required: false,
        gate: None,
    },
];

/// Words that may stand before the program of a command.
const BEFORE_PROGRAM: [&str; 12] = [
    "!", "{", "if", "then", "else", "elif", "do", "while", "until", "time", "env", "nohup",
];

fn runs_sudo(words: &[String]) -> bool {
    let assignment = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    };
    words
        .iter()
        .find(|w| !assignment(w) && !BEFORE_PROGRAM.contains(&w.as_str()))
        .is_some_and(|word| lex::base_name(word) == "sudo")
}

#[cfg(test)]
mod tests;
