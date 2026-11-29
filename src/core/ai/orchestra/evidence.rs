//! Tests evidence before a run closes (acceptance-judges S4, D15, D16, J13,
//! J15): a pure read of the commands the run recorded. Nothing runs here.

use std::collections::VecDeque;

use super::commands::{Ran, RanEnd};
use super::ledger::one_line;

/// What follows the closing words of a held run's line: the two keys.
pub const CLOSE_KEYS: &str = "Enter to finish anyway \u{b7} Esc to keep working";
/// How a command that exited 0 starts its facts line (`RunOutcome::facts`).
const PASSED: &str = "exit code 0 ";
/// Most characters of a test command shown in a line.
const COMMAND_SHOWN: usize = 120;

/// Where the run stands on tests, after its last applied batch.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Evidence {
    /// No batch was applied: nothing to test, never held.
    NothingApplied,
    /// Every applied file is documentation and no test ran (J15).
    DocsOnly,
    /// The last test command after the last apply exited 0.
    Passed(String),
    /// No test command ran after the last apply.
    NoTests,
    /// The last test command after the last apply failed: command and why.
    Failed(String, String),
}

/// Whether `command` runs a project's tests, by its program and first
/// arguments (D16). A miss is harmless: the user sees `no tests ran`.
pub fn is_test(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let program = first.rsplit('/').next().unwrap_or(first);
    let rest: Vec<&str> = words.collect();
    let arg = rest.first().copied().unwrap_or("");
    match program {
        "pytest" | "py.test" | "jest" | "vitest" | "mocha" | "rspec" | "phpunit" | "ctest"
        | "tox" | "nox" => true,
        "cargo" => matches!(arg, "test" | "nextest"),
        "go" | "dotnet" | "swift" | "mix" | "deno" | "bun" => arg == "test",
        "npm" | "pnpm" | "yarn" => {
            arg == "test" || (arg == "run" && rest.get(1).is_some_and(|t| t.starts_with("test")))
        }
        "python" | "python3" | "uv" => rest
            .windows(2)
            .any(|pair| matches!(pair, ["-m" | "run", "pytest"])),
        "make" | "just" => matches!(arg, "test" | "tests" | "check"),
        "mvn" | "gradle" | "gradlew" => matches!(arg, "test" | "verify" | "check"),
        _ => program.contains("test"),
    }
}

/// Whether every applied path is documentation: Markdown, text, reStructured
/// text, AsciiDoc, or anything under a `docs/` or `doc/` folder (J15). No
/// path at all is not documentation.
pub fn docs_only(paths: &[String]) -> bool {
    let doc = |path: &String| {
        let lower = path.to_ascii_lowercase();
        let mut parts = lower.rsplit('/');
        let ext = parts.next().and_then(|name| name.rsplit_once('.'));
        let folder = parts.any(|dir| dir == "docs" || dir == "doc");
        folder || ext.is_some_and(|(_, e)| matches!(e, "md" | "markdown" | "txt" | "rst" | "adoc"))
    };
    !paths.is_empty() && paths.iter().all(doc)
}

/// The tests evidence of a run (D15): `last_apply` is the sequence number of
/// its last applied batch, `tests` the test commands recorded with theirs,
/// `applied` every path it applied. A test before the last apply does not
/// count; the last one after it decides; a denied one did not run.
pub fn evidence(
    last_apply: Option<u64>,
    tests: &VecDeque<(u64, Ran)>,
    applied: &[String],
) -> Evidence {
    let Some(last) = last_apply else {
        return Evidence::NothingApplied;
    };
    let ran = (tests.iter().rev())
        .take_while(|(seq, _)| *seq > last)
        .map(|(_, ran)| ran)
        .find(|ran| ran.end != RanEnd::Denied);
    let Some(ran) = ran else {
        return match docs_only(applied) {
            true => Evidence::DocsOnly,
            false => Evidence::NoTests,
        };
    };
    let command: String = one_line(&ran.command).chars().take(COMMAND_SHOWN).collect();
    match &ran.end {
        RanEnd::Ended { facts, .. } if facts.starts_with(PASSED) => Evidence::Passed(command),
        RanEnd::Ended { facts, .. } => {
            let head = facts.split(" after ").next().unwrap_or("");
            Evidence::Failed(command, head.replacen("exit code ", "exit ", 1))
        }
        RanEnd::Error(_) | RanEnd::Denied => Evidence::Failed(command, "could not run".to_owned()),
    }
}

impl Evidence {
    /// What holds the run, in words, when it does (J13).
    pub fn hold(&self) -> Option<String> {
        match self {
            Self::NoTests => Some("no tests ran".to_owned()),
            Self::Failed(command, why) => {
                Some(format!("tests failed \u{b7} {command} \u{b7} {why}"))
            }
            Self::NothingApplied | Self::DocsOnly | Self::Passed(_) => None,
        }
    }

    /// The line the close report and the pane keep: a pass, the docs-only
    /// exemption, or (once the user finished anyway) what was missing.
    pub fn note(&self, confirmed: bool) -> Option<String> {
        match self {
            Self::NothingApplied => None,
            Self::DocsOnly => Some("tests: no tests needed (docs only)".to_owned()),
            Self::Passed(command) => Some(format!("tests: {command} passed")),
            Self::NoTests => confirmed.then(|| "tests: none ran, finished by the user".to_owned()),
            Self::Failed(..) => confirmed.then(|| "tests: failed, finished by the user".to_owned()),
        }
    }
}

#[cfg(test)]
mod tests;
