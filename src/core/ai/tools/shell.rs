//! The chat tool `run_shell`: one whole shell command line, run in the
//! background. Pure: no IO. Nothing offers or runs the tool yet.

use super::allow::TIMEOUT_MAX;
use super::registry::{ArgDef, ArgKind};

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

#[cfg(test)]
mod tests;
