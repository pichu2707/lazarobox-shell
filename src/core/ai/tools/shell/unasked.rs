//! The only work that needs no `y` in `run` mode: an allow list, so what is
//! not on it asks.

use crate::core::ai::tools::allow::Program;

/// Package scripts named for building or checking. Any other may publish,
/// deploy or delete.
const SCRIPTS: [&str; 9] = [
    "test",
    "build",
    "lint",
    "check",
    "typecheck",
    "type-check",
    "format:check",
    "fmt:check",
    "format-check",
];
/// pytest's own flags can delete or overwrite (`--basetemp`, `--junitxml`).
const PYTEST_FLAGS: [&str; 9] = ["-q", "-v", "-vv", "-x", "-s", "-ra", "-k", "-m", "--lf"];
/// Go's can write files or change `go.mod` (`-o`, `-mod`).
const GO_FLAGS: [&str; 4] = ["-v", "-race", "-short", "-cover"];
/// Cargo's, before `--`. An open list let a test run name any file to write
/// (`--logfile`, `--emit`, `--out-dir`), so it is a closed one.
const CARGO_FLAGS: [&str; 11] = [
    "--release",
    "--workspace",
    "--all-targets",
    "--all-features",
    "--locked",
    "--offline",
    "-v",
    "-q",
    "--lib",
    "--bins",
    "--tests",
];
/// What the test binary takes after `--`.
const TEST_FLAGS: [&str; 3] = ["--nocapture", "--ignored", "--exact"];
/// Of an install: none lets more run or changes the lockfile.
const INSTALL_FLAGS: [&str; 4] = [
    "--frozen-lockfile",
    "--ignore-scripts",
    "--prefer-offline",
    "--offline",
];

/// Whether a command that `run_command`'s table accepts only builds, tests,
/// lints, checks the format or installs what the project declares.
pub(super) fn declared_work(program: Program, args: &[String]) -> bool {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let script = |name: &str| SCRIPTS.contains(&name);
    let installs = |flags: &[&str]| flags.iter().all(|flag| INSTALL_FLAGS.contains(flag));
    match (program, words.as_slice()) {
        (Program::Cargo, [verb @ ("build" | "test" | "check" | "clippy"), rest @ ..]) => {
            cargo(verb, rest)
        }
        // Without `--check` it rewrites the sources.
        (Program::Cargo, ["fmt", rest @ ..]) => {
            rest.contains(&"--check")
                && rest
                    .iter()
                    .all(|w| matches!(*w, "--check" | "--all" | "--"))
        }
        // No words after a script: they reach whatever it runs.
        (Program::Npm | Program::Pnpm | Program::Yarn, ["test"]) => true,
        (Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun, ["run", name]) => {
            script(name)
        }
        (Program::Npm | Program::Pnpm | Program::Yarn, ["install" | "ci", flags @ ..])
        | (Program::Bun, ["install", flags @ ..]) => installs(flags),
        // `-u` rewrites the snapshots.
        (Program::Bun, ["test"]) => true,
        (Program::Pytest, rest) => pytest(rest),
        (Program::Python3, [_, _, rest @ ..]) => pytest(rest),
        (Program::Go, ["build" | "test" | "vet", rest @ ..]) => rest.iter().all(|w| {
            let flag = GO_FLAGS.contains(w) || w.starts_with("-run=") || w.starts_with("-count=");
            let local = *w == "." || w.starts_with("./");
            (flag || local) && !w.contains('@')
        }),
        _ => false,
    }
}

/// The words of a cargo `verb` that write only where cargo itself does.
fn cargo(verb: &str, args: &[&str]) -> bool {
    let (own, passed) = match args.iter().position(|word| *word == "--") {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[..0]),
    };
    let name = |word: &&str| {
        !word.starts_with('-')
            && word
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "_-,/:".contains(c))
    };
    let mut words = own.iter();
    let mut filters = 0;
    while let Some(&word) = words.next() {
        let accepted = match word {
            "-p" | "--features" => words.next().is_some_and(name),
            _ if CARGO_FLAGS.contains(&word) => true,
            // One test name, for `test` only.
            _ => {
                filters += 1;
                verb == "test" && filters == 1 && name(&word)
            }
        };
        if !accepted {
            return false;
        }
    }
    match verb {
        "test" => passed.iter().all(|word| {
            TEST_FLAGS.contains(word)
                || word
                    .strip_prefix("--test-threads=")
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        }),
        "clippy" => passed.chunks(2).all(|pair| pair == ["-D", "warnings"]),
        _ => passed.is_empty(),
    }
}

fn pytest(args: &[&str]) -> bool {
    let mut words = args.iter();
    while let Some(&word) = words.next() {
        let accepted = match word {
            // Their value names tests and marks, not a file.
            "-k" | "-m" => words
                .next()
                .is_none_or(|value| !value.starts_with(['-', '@'])),
            _ if word.starts_with('-') => {
                PYTEST_FLAGS.contains(&word)
                    || word.starts_with("--tb=")
                    || word.starts_with("--maxfail=")
            }
            _ => collected(word),
        };
        if !accepted {
            return false;
        }
    }
    true
}

/// Whether pytest, given this path, runs nothing it would not collect by
/// itself: a file named by hand is imported whatever it is called, and
/// `@file` reads more arguments from it.
fn collected(word: &str) -> bool {
    let path = word.split('[').next().unwrap_or(word);
    let path = path.split("::").next().unwrap_or(path);
    let name = path.rsplit('/').next().unwrap_or(path);
    !word.starts_with('@')
        && (!name.ends_with(".py") || name.starts_with("test_") || name.ends_with("_test.py"))
}
