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

/// Flags that make a test command list or build its tests and exit 0 without
/// running one (D16).
const NO_RUN: [&str; 6] = [
    "--no-run",
    "--collect-only",
    "--co",
    "--list",
    "--listtests",
    "--dry-run",
];

/// Whether `command` runs a project's tests, by its program and first
/// arguments (D16). A command that only lists or builds them is not a run. A
/// miss is harmless: the user sees `no tests ran`. `make check` and `just
/// check` count, as D16 lists them, though they may only lint.
pub fn is_test(command: &str) -> bool {
    let mut words = command.split_whitespace();
    let Some(first) = words.next() else {
        return false;
    };
    let program = first.rsplit('/').next().unwrap_or(first);
    let rest: Vec<&str> = words.collect();
    let listing = rest.windows(2).any(|pair| match pair {
        ["nextest", "list"] => true,
        ["-run", pattern] => pattern.trim_matches(['\'', '"']) == "^$",
        _ => false,
    });
    if listing
        || rest
            .iter()
            .any(|a| NO_RUN.contains(&a.to_ascii_lowercase().as_str()))
    {
        return false;
    }
    let arg = rest.first().copied().unwrap_or("");
    match program {
        "pytest" | "py.test" | "jest" | "vitest" | "mocha" | "rspec" | "phpunit" | "ctest"
        | "tox" | "nox" | "unittest" => true,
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
        _ => test_script(program),
    }
}

/// A script named for running tests: `test.sh`, `run-tests`, `test_all.py`.
/// `test` or `tests` must be a whole word of the name, so `testdisk`,
/// `latest`, `attest` and `contest` are not.
fn test_script(program: &str) -> bool {
    let name = program.to_ascii_lowercase();
    let stem = name.split_once('.').map_or(name.as_str(), |(stem, _)| stem);
    stem.split(['-', '_']).any(|w| w == "test" || w == "tests")
}

/// Extensions of documentation and images that count under a `docs/` or
/// `doc/` folder.
const DOC_FILES: [&str; 11] = [
    "md", "markdown", "rst", "adoc", "txt", "png", "jpg", "jpeg", "gif", "svg", "html",
];

/// Whether every applied path is documentation: Markdown, reStructured text,
/// AsciiDoc, or text that is not a build or dependency list, and the same
/// kinds (plus images and HTML) under a `docs/` or `doc/` folder. Code and
/// build files never count, wherever they are (J15). No path at all is not
/// documentation.
pub fn docs_only(paths: &[String]) -> bool {
    let doc = |path: &String| {
        let lower = path.to_ascii_lowercase();
        let mut parts = lower.rsplit('/');
        let ext = parts
            .next()
            .and_then(|name| name.rsplit_once('.'))
            .map(|(_, e)| e);
        let folder = parts.any(|dir| dir == "docs" || dir == "doc");
        let build = ["requirements", "constraints", "cmakelists", "robots"]
            .iter()
            .any(|word| lower.contains(word));
        match ext {
            Some("md" | "markdown" | "rst" | "adoc") => true,
            Some("txt") => !build,
            Some(e) => folder && DOC_FILES.contains(&e),
            None => false,
        }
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
