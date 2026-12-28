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

/// Whether a command that `run_command`'s table accepts only builds, tests,
/// lints, checks the format or installs what the project declares.
pub(super) fn declared_work(program: Program, args: &[String]) -> bool {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let script = |name: &str| SCRIPTS.contains(&name);
    match (program, words.as_slice()) {
        (Program::Cargo, ["build" | "test" | "check" | "clippy", ..]) => true,
        (Program::Cargo, ["fmt", rest @ ..]) => rest
            .iter()
            .all(|w| matches!(*w, "--check" | "--all" | "--")),
        // No words after a script: they reach whatever it runs.
        (Program::Npm | Program::Pnpm | Program::Yarn, ["test"]) => true,
        (Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun, ["run", name]) => {
            script(name)
        }
        // The table lets these take flags only, so they name no package.
        (Program::Npm | Program::Pnpm | Program::Yarn, ["install" | "ci", ..]) => true,
        (Program::Bun, ["test" | "install", ..]) => true,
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

fn pytest(args: &[&str]) -> bool {
    args.iter().all(|w| {
        !w.starts_with('-')
            || PYTEST_FLAGS.contains(w)
            || w.starts_with("--tb=")
            || w.starts_with("--maxfail=")
    })
}
