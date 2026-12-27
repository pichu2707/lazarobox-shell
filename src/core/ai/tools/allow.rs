//! What `run_command` may start (design, "Allow-list"): a fixed table of
//! programs, the verbs of each and the flags that are never accepted. Pure:
//! no IO, no shell. The table bounds the VERB, not what the program does; the
//! real controls are the per-command `y`, the jail and the review warnings.
//!
//! Flags are judged only before a bare `--` (and, for `go`, `-args`): what
//! follows belongs to the program the tool runs (`cargo test -- -Z
//! unstable-options` is libtest's flag). Paths are judged in every argument.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use super::ToolError;
use super::paths::plain_relative;
use super::registry::{ArgDef, ArgKind, ArgValue, FamilySet, parse_args};

/// A program the runner may start.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Program {
    Cargo,
    Npm,
    Pnpm,
    Yarn,
    Bun,
    Pytest,
    Go,
    /// `python3`, only as `python3 -m pytest [args]`: [`check`] refuses any
    /// other use of it, so this variant never stands for an interpreter.
    Python3,
}

impl Program {
    /// The program named exactly `name`; a path or any other spelling is `None`.
    pub fn parse(name: &str) -> Option<Program> {
        Some(match name {
            "cargo" => Program::Cargo,
            "npm" => Program::Npm,
            "pnpm" => Program::Pnpm,
            "yarn" => Program::Yarn,
            "bun" => Program::Bun,
            "pytest" => Program::Pytest,
            "go" => Program::Go,
            "python3" => Program::Python3,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Program::Cargo => "cargo",
            Program::Npm => "npm",
            Program::Pnpm => "pnpm",
            Program::Yarn => "yarn",
            Program::Bun => "bun",
            Program::Pytest => "pytest",
            Program::Go => "go",
            Program::Python3 => "python3",
        }
    }
}

/// Why a call is refused before anything starts. The text is fixed and never
/// echoes the call, so it may go back to a model. The one exception is
/// [`flag_refusal`], which names the flag, never its value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Program,
    Verb,
    Flag,
    /// An absolute path or `..` in an argument, or a `cwd` outside the root.
    Path,
    /// A `bun add` word that is not a plain registry package.
    Package,
}

impl Refusal {
    pub fn text(self) -> &'static str {
        match self {
            Refusal::Program => {
                "program not allowed: use cargo, npm, pnpm, yarn, bun, pytest, go or python3 -m pytest"
            }
            Refusal::Verb => "subcommand not allowed",
            Refusal::Flag => "flag not allowed",
            Refusal::Path => "path not available",
            Refusal::Package => {
                "package not allowed: name registry packages only (`name`, `@scope/name`, \
                 with `@version` or `@tag`)"
            }
        }
    }
}

const CARGO_VERBS: &[&str] = &["build", "check", "test", "clippy", "fmt", "run", "doc"];
const CARGO_DENIED: &[&str] = &[
    "--config",
    "--manifest-path",
    "--target-dir",
    "--fix",
    "--allow-dirty",
    "--allow-staged",
    "--allow-no-vcs",
];
/// Cargo flags that may carry their value in the same word (`-Zfoo`).
const CARGO_ATTACHED: &[&str] = &["-Z"];

/// The flags of bun that are never accepted after a declared script; its
/// other verbs take a closed list.
const BUN_DENIED: &[&str] = &[
    "-g",
    "--global",
    "--location",
    "--prefix",
    "--userconfig",
    "--globalconfig",
    "--config",
    "--registry",
    "--store-dir",
    "--global-folder",
    "--cwd",
    "--dir",
    "-C",
];
/// `-C<dir>` and `--config.<key>` carry their value in the same word.
const BUN_ATTACHED: &[&str] = &["-C", "--config."];

/// What npm, pnpm and yarn never take, by bare name: each moves the folder,
/// config, registry, store or cache, loads code, lets more code run, or picks
/// the program that runs it.
const NODE_DENIED: &[&str] = &[
    "global",
    "location",
    "prefix",
    "cwd",
    "dir",
    "config",
    "userconfig",
    "globalconfig",
    "config-dir",
    "npmrc-auth-file",
    "use-yarnrc",
    "default-rc",
    "init-module",
    "pnpmfile",
    "global-pnpmfile",
    "require",
    "registry",
    "pnpr-server",
    "proxy",
    "https-proxy",
    "http-proxy",
    "noproxy",
    "strict-ssl",
    "ca",
    "cafile",
    "cert",
    "key",
    "cache",
    "cache-dir",
    "cache-folder",
    "preferred-cache-folder",
    "store-dir",
    "state-dir",
    "lockfile-dir",
    "modules-dir",
    "virtual-store-dir",
    "modules-folder",
    "global-dir",
    "global-bin-dir",
    "global-folder",
    "link-folder",
    "logs-dir",
    "script-shell",
    "shell",
    "shell-emulator",
    "node-options",
    "node-gyp",
    "use-node-version",
    "git",
    "browser",
    "viewer",
    "allow-build",
    "allow-scripts",
    "dangerously-allow-all-scripts",
];
/// Whole flags that shorten a denied one.
const NODE_HARMLESS: &[&str] = &["all", "link", "lockfile", "no"];
/// npm's one-letter shorthands, which it takes bundled: `-gD`, `--DC`.
const NPM_SINGLES: &str = "dqsnacfgLlmpCSBDEOP?Hhvwy";

// Bun's flags are many, some reach outside the folder or load code (`--cwd`,
// `--config`, `--preload`, `--env-file`, `--eval`, `--registry`, `--cafile`,
// `--trust`, `--global`), its short ones can be bundled or glued to a value,
// and `test`, `install` and `add` read them wherever they are, also after
// `--`. So these three verbs take a closed list instead of a denied one.
const BUN_TEST_FLAGS: &[&str] = &[
    "-t",
    "--test-name-pattern",
    "--bail",
    "--timeout",
    "--rerun-each",
    "--only",
    "--only-failures",
    "--todo",
    "--coverage",
    "-u",
    "--update-snapshots",
    "--pass-with-no-tests",
];
const BUN_INSTALL_FLAGS: &[&str] = &[
    "--frozen-lockfile",
    "--production",
    "--ignore-scripts",
    "--no-save",
    "--lockfile-only",
    "--save-text-lockfile",
    "--force",
    "--dry-run",
    "--offline",
    "--prefer-offline",
    "--silent",
    "--verbose",
    "--no-progress",
    "--no-summary",
];
/// What `bun add` takes besides [`BUN_INSTALL_FLAGS`].
const BUN_ADD_FLAGS: &[&str] = &[
    "-d",
    "-D",
    "--dev",
    "--optional",
    "--peer",
    "--save-prod",
    "-E",
    "--exact",
    "--only-missing",
];

const GO_VERBS: &[&str] = &["test", "vet", "build", "run"];
/// Go flags by their bare name: `-x` and `--x` are the same flag to Go.
const GO_DENIED: &[&str] = &["modfile", "toolexec", "exec", "overlay", "vettool", "C"];

/// Checks `program` and `args` against the table. Order: program, verb,
/// flags, packages, paths. `scripts` are the keys of the project's `package.json`
/// `scripts` object: `npm run`, `yarn run`, `pnpm run` and `bun run` accept
/// only those.
pub fn check(program: &str, args: &[String], scripts: &[String]) -> Result<Program, Refusal> {
    let program = Program::parse(program).ok_or(Refusal::Program)?;
    // An interpreter runs anything: only `-m pytest` leads the argv, and the
    // words after it are pytest's own, judged like `pytest`'s.
    if program == Program::Python3
        && !matches!(args, [m, module, ..] if m == "-m" && module == "pytest")
    {
        return Err(Refusal::Program);
    }
    verb(program, args, scripts)?;
    // argparse expands `@file` in every word, also after `--`.
    if matches!(program, Program::Pytest | Program::Python3)
        && args.iter().any(|arg| arg.starts_with('@'))
    {
        return Err(Refusal::Flag);
    }
    flags(program, args)?;
    if program == Program::Bun
        && args.first().is_some_and(|verb| verb == "add")
        && !packages(args).all(registry_package)
    {
        return Err(Refusal::Package);
    }
    if args.iter().any(|arg| path_like(arg)) {
        return Err(Refusal::Path);
    }
    Ok(program)
}

/// Whether `program args` is a `npm`, `yarn` or `pnpm` install, or a `bun
/// install` or `bun add`: it runs the lifecycle scripts of the project and of
/// its dependencies.
pub fn installs(program: &str, args: &[String]) -> bool {
    let verb = args.first().map(String::as_str);
    match program {
        "npm" | "pnpm" | "yarn" => matches!(verb, Some("install" | "ci")),
        "bun" => matches!(verb, Some("install" | "add")),
        _ => false,
    }
}

/// The words of a `bun add` that name what to add.
fn packages(args: &[String]) -> impl Iterator<Item = &str> {
    args.iter()
        .skip(1)
        .map(String::as_str)
        .filter(|arg| !arg.starts_with('-'))
}

/// Whether `spec` can only mean a package of the registry: `name` or
/// `@scope/name`, with an optional `@version` or `@tag`. A URL, a git, GitHub,
/// file, link, workspace or npm-alias spec, a path and a tarball are not.
fn registry_package(spec: &str) -> bool {
    let lower = spec.to_ascii_lowercase();
    // A word that ends like an archive is read as a local or remote tarball.
    if [".tgz", ".tar.gz", ".tar"]
        .iter()
        .any(|end| lower.ends_with(end))
    {
        return false;
    }
    // The first `@` after the leading one of a scope starts the version.
    let at = spec.char_indices().skip(1).find(|(_, c)| *c == '@');
    let (name, version) = match at {
        Some((at, _)) => (&spec[..at], Some(&spec[at + 1..])),
        None => (spec, None),
    };
    let part = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-._~".contains(c))
    };
    let named = match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| part(scope) && part(name)),
        None => part(name),
    };
    named
        && version.is_none_or(|version| {
            version.starts_with(|c: char| c.is_ascii_alphanumeric() || "^~<>=*".contains(c))
                && version
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "^~<>=*.+-".contains(c))
        })
}

/// Whether the install `args` surely end up with `--ignore-scripts` on. For
/// npm, pnpm and yarn the flag counts only right after the verb: further on a
/// flag that takes a value can swallow it (`--loglevel --ignore-scripts`).
/// bun's flags take none. Nothing later may turn it off again
/// (`--ignore-scripts=false`, `--no-ignore-scripts`).
pub fn skips_scripts(program: &str, args: &[String]) -> bool {
    let flag = |arg: &String| arg == "--ignore-scripts";
    let there = match program {
        "bun" => args.iter().any(flag),
        _ => args.get(1).is_some_and(flag),
    };
    there && !args.iter().any(|arg| !flag(arg) && undoes_skip(arg))
}

/// Whether `arg` may turn `--ignore-scripts` off again. npm takes a flag with
/// one dash, shortened or behind any number of `no-` (`--no-ig`,
/// `--ignore-s=false`), so any such spelling of it counts.
fn undoes_skip(arg: &str) -> bool {
    long_name(&arg.replace('_', "-")).is_some_and(|(name, no)| {
        name.starts_with("ig")
            && "ignore-scripts".starts_with(name)
            && (no || arg.contains('=') || arg != "--ignore-scripts")
    })
}

/// Whether `arg` may select workspaces, as npm reads it: `-w`, `-ws`,
/// `--iwr`, a shortened or negated long name, or a bundle with `w`.
pub fn names_workspaces(arg: &str) -> bool {
    let Some((name, _)) = long_name(arg) else {
        return false;
    };
    (!name.is_empty() && "workspaces".starts_with(name))
        || matches!(name, "ws" | "iwr")
        || name.starts_with("include-w")
        || (name.contains('w') && name.chars().all(|c| NPM_SINGLES.contains(c)))
}

/// The project files (tier B, design D12) a run of `program` executes, as the
/// words of the prompt warning. `None` for a name outside the allow-list.
pub fn runs_files(program: &str) -> Option<&'static str> {
    Some(match Program::parse(program)? {
        Program::Cargo => "build.rs, tests, Cargo.toml and .cargo/config",
        Program::Npm => "the scripts of package.json and its tests, and .npmrc",
        Program::Pnpm => "the scripts of package.json and its tests, .npmrc and .pnpmfile.cjs",
        Program::Yarn => "the scripts of package.json and its tests, .yarnrc and .yarnrc.yml",
        Program::Bun => "the scripts of package.json and its tests, bunfig.toml and .npmrc",
        Program::Pytest | Program::Python3 => "conftest.py, tests and pyproject.toml",
        Program::Go => "tests, go.mod and go:generate directives",
    })
}

fn verb(program: Program, args: &[String], scripts: &[String]) -> Result<(), Refusal> {
    let first = args.first().map(String::as_str);
    let ok = match program {
        Program::Cargo => match first {
            Some("fmt") => fmt_only_checks(args),
            Some(verb) => CARGO_VERBS.contains(&verb),
            None => false,
        },
        Program::Go => first.is_some_and(|verb| GO_VERBS.contains(&verb)),
        Program::Pytest | Program::Python3 => true,
        Program::Npm | Program::Pnpm | Program::Yarn => match first {
            Some("test") => true,
            // yarn and pnpm fall back to running a binary of that name
            // (`yarn run bash -c x`), and the body of an npm script is read
            // when it runs: only a declared script is a script, and the
            // prompt shows its body.
            // A name led by `-` is read as a flag, and another script runs.
            Some("run") => args.get(1).is_some_and(|script| {
                !script.starts_with('-') && scripts.iter().any(|known| known == script)
            }),
            Some("install" | "ci") => args[1..].iter().all(|arg| arg.starts_with('-')),
            _ => false,
        },
        // `bun run` also executes files and binaries, even when a script has
        // that name: one led by `.` or `/` runs a file, one led by `-` is a
        // flag. Only a declared script with none of those.
        Program::Bun => match first {
            Some("test") => true,
            Some("run") => args.get(1).is_some_and(|script| {
                !script.starts_with(['-', '.', '/']) && scripts.iter().any(|known| known == script)
            }),
            Some("install") => args[1..].iter().all(|arg| arg.starts_with('-')),
            Some("add") => packages(args).next().is_some(),
            _ => false,
        },
    };
    if ok { Ok(()) } else { Err(Refusal::Verb) }
}

/// Whether this `cargo fmt` surely only checks. rustfmt gets what follows
/// `--`, where `--check` is a flag only as the first word: after a file, its
/// own `--` or an option that takes a value it is not, and the files are
/// rewritten. `--print-config` writes a file even with `--check`.
fn fmt_only_checks(args: &[String]) -> bool {
    let end = args.iter().position(|arg| arg == "--");
    let after = end.map_or(&[][..], |end| &args[end + 1..]);
    let own = &args[..end.unwrap_or(args.len())];
    let check = |arg: &String| arg == "--check";
    (own.iter().any(check) || after.first().is_some_and(check))
        && !after.iter().any(|arg| arg == "--")
        && !args.iter().any(|arg| arg.starts_with("--print-config"))
}

fn flags(program: Program, args: &[String]) -> Result<(), Refusal> {
    match denied_word(program, args) {
        Some(_) => Err(Refusal::Flag),
        None => Ok(()),
    }
}

/// The first word of `args` that `program` may not take.
fn denied_word(program: Program, args: &[String]) -> Option<&String> {
    if program == Program::Bun
        && let Some(word) = bun_refused(args)
    {
        return Some(word);
    }
    let node = matches!(program, Program::Npm | Program::Pnpm | Program::Yarn);
    // What follows `--` of an install is read as packages, and pnpm may read
    // flags there again.
    if node
        && matches!(args.first().map(String::as_str), Some("install" | "ci"))
        && let Some(word) = args[1..].iter().find(|arg| dashes(arg))
    {
        return Some(word);
    }
    let mut end = args
        .iter()
        .position(|a| a == "--" || (program == Program::Go && a == "-args"));
    // A flag before the terminator may read it as its value: nopt after a
    // `--no-` flag, go after any flag that takes one.
    if end.is_some_and(|at| {
        let before = at.checked_sub(1).map(|at| &args[at]);
        before.is_some_and(|before| match program {
            Program::Npm => negated(before),
            Program::Go => before.starts_with('-') && !before.contains('='),
            _ => false,
        })
    }) {
        end = None;
    }
    args[..end.unwrap_or(args.len())]
        .iter()
        .find(|arg| match program {
            Program::Cargo => named(arg, CARGO_DENIED, CARGO_ATTACHED),
            Program::Go => go_flag(arg).is_some_and(|flag| GO_DENIED.contains(&flag)),
            Program::Pytest | Program::Python3 => false,
            Program::Bun => named(arg, BUN_DENIED, BUN_ATTACHED) || global_bundle(arg),
            Program::Npm | Program::Pnpm | Program::Yarn => node_denied(arg),
        })
}

/// A word of dashes only.
fn dashes(arg: &str) -> bool {
    !arg.is_empty() && arg.chars().all(|c| c == '-')
}

/// The most characters of a flag that its refusal names.
const NAMED_FLAG: usize = 40;

/// The text of [`Refusal::Flag`] for this call: it names the flag, without
/// its value, in plain ASCII and cut. `None` when no flag is refused.
pub fn flag_refusal(program: &str, args: &[String]) -> Option<String> {
    let program = Program::parse(program)?;
    let word = denied_word(program, args).or_else(|| {
        matches!(program, Program::Pytest | Program::Python3)
            .then(|| args.iter().find(|arg| arg.starts_with('@')))
            .flatten()
    })?;
    let name = word.split('=').next().unwrap_or(word);
    let mut shown: String = name
        .chars()
        .take(NAMED_FLAG)
        .map(|c| if c.is_ascii_graphic() { c } else { '?' })
        .collect();
    if name.chars().count() > NAMED_FLAG {
        shown.push('\u{2026}');
    }
    let verb = args.first().map(String::as_str);
    let after = match program {
        Program::Cargo => Some("program"),
        Program::Npm | Program::Pnpm | Program::Yarn => {
            (!matches!(verb, Some("install" | "ci"))).then_some("script")
        }
        Program::Bun => (verb == Some("run")).then_some("script"),
        _ => None,
    };
    // With a `--` already there, the flag swallowed it or was refused anyway.
    let hint = after
        .filter(|_| !args.iter().any(|arg| arg == "--"))
        .map(|what| format!(" (a flag meant for the {what} goes after `--`)"))
        .unwrap_or_default();
    Some(format!("{}: `{shown}`{hint}", Refusal::Flag.text()))
}

/// The name of a flag word without its dashes, `no-` chain and value, and
/// whether it had a `no-`; `None` for a word that is not a flag.
fn long_name(arg: &str) -> Option<(&str, bool)> {
    let bare = arg.strip_prefix('-')?.trim_start_matches('-');
    let mut name = bare.split('=').next().unwrap_or(bare);
    let mut no = false;
    while name
        .get(..3)
        .is_some_and(|head| head.eq_ignore_ascii_case("no-"))
    {
        name = &name[3..];
        no = true;
    }
    Some((name, no))
}

fn negated(arg: &str) -> bool {
    long_name(arg).is_some_and(|(_, no)| no)
}

/// Whether npm, pnpm or yarn may read `arg` as a denied flag. npm expands a
/// unique prefix, so any prefix of a denied name counts; it takes one dash or
/// several and bundles its shorthands. pnpm takes `-C<dir>` in a bundle.
fn node_denied(arg: &str) -> bool {
    let Some((name, _)) = long_name(arg) else {
        return false;
    };
    // pnpm's `--config.<key>`; npm's `--@scope:registry` and `--//host/:key`.
    // pnpm's `--workspace-root`; npm's `--workspace` stays.
    if ["config.", "workspace-r", "@", "//"]
        .iter()
        .any(|start| name.starts_with(start))
    {
        return true;
    }
    let single_dash = !arg.starts_with("--");
    if single_dash
        && name
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .any(|c| c == 'C')
    {
        return true;
    }
    if !name.is_empty()
        && name.chars().all(|c| NPM_SINGLES.contains(c))
        && name.contains(['g', 'L', 'C'])
    {
        return true;
    }
    if global_bundle(arg) {
        return true;
    }
    // Of one letter only `k` is read as a longer flag (`--key`).
    if name.len() == 1 {
        return name == "k";
    }
    !name.is_empty()
        && !NODE_HARMLESS.contains(&name)
        && NODE_DENIED.iter().any(|flag| flag.starts_with(name))
}

/// The first flag of a `bun test`, `install` or `add` that is not on its list,
/// in any position. What follows the script of a `bun run` goes to the script,
/// which [`flags`] judges like the other managers'.
fn bun_refused(args: &[String]) -> Option<&String> {
    let (lists, valued): (&[&[&str]], bool) = match args.first().map(String::as_str) {
        Some("test") => (&[BUN_TEST_FLAGS], true),
        Some("install") => (&[BUN_INSTALL_FLAGS], false),
        Some("add") => (&[BUN_INSTALL_FLAGS, BUN_ADD_FLAGS], false),
        _ => return None,
    };
    args.iter()
        .skip(1)
        .filter(|arg| arg.starts_with('-'))
        .find(|arg| {
            // Only the test runner's flags take a value: `--bail=2`.
            let name = match arg.split_once('=') {
                Some((name, _)) if valued => name,
                _ => arg,
            };
            // `--` itself is harmless to the test runner: what follows it is
            // judged all the same.
            !(lists.iter().any(|list| list.contains(&name)) || valued && name == "--")
        })
}

/// `arg` is one of `denied` (alone or as `flag=value`) or starts with one of
/// `attached`.
fn named(arg: &str, denied: &[&str], attached: &[&str]) -> bool {
    denied.iter().any(|flag| {
        arg == *flag
            || arg
                .strip_prefix(flag)
                .is_some_and(|rest| rest.starts_with('='))
    }) || attached.iter().any(|flag| arg.starts_with(flag))
}

/// A bundle of short flags that includes `g` (`-gD`): a global install.
fn global_bundle(arg: &str) -> bool {
    arg.strip_prefix('-')
        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_alphabetic()) && rest.contains('g'))
}

/// The bare name of a Go flag word: `-modfile=x` and `--modfile` give `modfile`.
fn go_flag(arg: &str) -> Option<&str> {
    let bare = arg.strip_prefix("--").or_else(|| arg.strip_prefix('-'))?;
    Some(bare.split('=').next().unwrap_or(bare))
}

/// An absolute path or a `..` part in the word, in every `=`-separated tail
/// (`--flag=value`, `-ldflags=-extld=/bin/sh`) or in the value glued to a
/// short flag (`-c/etc/x`), of the word and of each tail.
fn path_like(arg: &str) -> bool {
    let tails = arg.match_indices('=').map(|(at, _)| &arg[at + 1..]);
    std::iter::once(arg).chain(tails).any(|word| {
        let glued = if word.starts_with('-') && !word.starts_with("--") {
            word.get(2..)
        } else {
            None
        };
        [Some(word), glued]
            .into_iter()
            .flatten()
            .any(|word| absolute(word) || word.split(['/', '\\']).any(|part| part == ".."))
    })
}

fn absolute(word: &str) -> bool {
    let bytes = word.as_bytes();
    word.starts_with(['/', '\\'])
        || (bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
}

/// The longest `program` word: the longest name in the table is 7.
const PROGRAM_MAX: usize = 16;
/// Arguments one call may pass, and the bytes of each.
const ARGS_MAX: usize = 64;
const ARG_MAX: usize = 512;
/// Seconds a run may last when the call names none, and the most it may ask.
pub const TIMEOUT_DEFAULT: i64 = 120;
pub const TIMEOUT_MAX: i64 = 600;

/// The arguments of `run_command`. No `shell` string exists: `args` is a list
/// and reaches the program as literal elements.
pub const RUN_ARGS: &[ArgDef] = &[
    ArgDef {
        name: "program",
        kind: ArgKind::Str { max: PROGRAM_MAX },
        required: true,
        gate: None,
    },
    ArgDef {
        name: "args",
        kind: ArgKind::StrList {
            items: ARGS_MAX,
            each: ARG_MAX,
        },
        required: true,
        gate: None,
    },
    ArgDef {
        name: "cwd",
        kind: ArgKind::Str { max: ARG_MAX },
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

/// A `run_command` call that passed the table.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunRequest {
    pub program: Program,
    pub args: Vec<String>,
    /// Relative to the root; empty is the root. Judged by text only: the
    /// runtime still resolves it against the real disk.
    pub cwd: PathBuf,
    pub timeout: Duration,
}

/// Why a call did not become a [`RunRequest`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunError {
    /// The arguments are not shaped as `RUN_ARGS` says.
    Shape(ToolError),
    Refused(Refusal),
}

/// Reads and checks the arguments of a `run_command` call. `timeout_secs`
/// defaults to 120 and is clamped into 1..=600, never refused for its size.
pub fn parse_run(args: &Value, scripts: &[String]) -> Result<RunRequest, RunError> {
    let parsed = parse_args(RUN_ARGS, args, FamilySet::LEGACY).map_err(RunError::Shape)?;
    let text = |name| match parsed.get(name) {
        Some(ArgValue::Str(text)) => Some(text.as_str()),
        _ => None,
    };
    let list = match parsed.get("args") {
        Some(ArgValue::List(list)) => list.clone(),
        _ => Vec::new(),
    };
    let program =
        check(text("program").unwrap_or_default(), &list, scripts).map_err(RunError::Refused)?;
    let cwd = match text("cwd").filter(|cwd| !cwd.is_empty()) {
        Some(cwd) => plain_relative(cwd).ok_or(RunError::Refused(Refusal::Path))?,
        None => PathBuf::new(),
    };
    let secs = match parsed.get("timeout_secs") {
        Some(ArgValue::Int(secs)) => *secs,
        _ => TIMEOUT_DEFAULT,
    };
    Ok(RunRequest {
        program,
        args: list,
        cwd,
        timeout: Duration::from_secs(secs as u64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| (*a).to_owned()).collect()
    }

    /// The `scripts` of the project's `package.json` the tests run against.
    fn scripts() -> Vec<String> {
        argv(&["build", "lint", "b", "test"])
    }

    fn pass(program: &str, args: &[&str]) {
        assert!(
            check(program, &argv(args), &scripts()).is_ok(),
            "{program} {args:?} should pass"
        );
    }

    fn refused(program: &str, args: &[&str]) -> Refusal {
        match check(program, &argv(args), &scripts()) {
            Err(why) => why,
            Ok(p) => panic!("{program} {args:?} passed as {p:?}"),
        }
    }

    // Spec (command-runner, Argv input and allow-list): the program is matched
    // by exact name, never by path.
    #[test]
    fn only_the_listed_programs_pass_and_only_by_exact_name() {
        for (program, args) in [
            ("cargo", &["test"][..]),
            ("npm", &["test"]),
            ("pnpm", &["test"]),
            ("yarn", &["test"]),
            ("pytest", &[]),
            ("go", &["test"]),
            ("bun", &["test"]),
        ] {
            pass(program, args);
        }
        for program in [
            "make",
            "python",
            "sh",
            "bash",
            "/usr/bin/cargo",
            "./cargo",
            "Cargo",
            "cargo ",
            "",
            "npx",
        ] {
            assert_eq!(refused(program, &["test"]), Refusal::Program, "{program:?}");
        }
        assert_eq!(
            check("pnpm", &argv(&["test"]), &scripts()),
            Ok(Program::Pnpm)
        );
        assert_eq!(Program::Go.name(), "go");
    }

    // #775: `python3 -m pytest` is another spelling of `pytest`, and only that.
    #[test]
    fn python3_passes_only_as_dash_m_pytest() {
        for args in [
            &["-m", "pytest"][..],
            &["-m", "pytest", "-k", "fib", "-x"],
            &["-m", "pytest", "tests/test_fib.py::test_one"],
            &["-m", "pytest", "--", "-k", "a && b"],
        ] {
            assert_eq!(
                check("python3", &argv(args), &scripts()),
                Ok(Program::Python3),
                "{args:?}"
            );
        }
        for (program, args) in [
            ("python3", &[][..]),
            ("python3", &["-m"]),
            ("python3", &["-m", "unittest"]),
            ("python3", &["-m", "pip", "install", "x"]),
            ("python3", &["-m", "pytest2"]),
            ("python3", &["-m", "Pytest"]),
            ("python3", &["-c", "print(1)"]),
            ("python3", &["x.py"]),
            ("python3", &["-I", "-m", "pytest"]),
            ("python3", &["-u", "-m", "pytest"]),
            ("python3", &["pytest"]),
            ("python3", &["pytest", "-m"]),
            ("python3", &["--", "-m", "pytest"]),
            ("python", &["-m", "pytest"]),
            ("python3.12", &["-m", "pytest"]),
            ("/usr/bin/python3", &["-m", "pytest"]),
            ("Python3", &["-m", "pytest"]),
        ] {
            assert_eq!(
                refused(program, args),
                Refusal::Program,
                "{program} {args:?}"
            );
        }
    }

    #[test]
    fn python3_dash_m_pytest_args_get_the_pytest_checks() {
        // The same words `pytest` refuses are refused after `-m pytest`.
        assert_eq!(refused("pytest", &["@args.txt"]), Refusal::Flag);
        assert_eq!(
            refused("python3", &["-m", "pytest", "@args.txt"]),
            Refusal::Flag
        );
        assert_eq!(
            refused("python3", &["-m", "pytest", "--", "@args.txt"]),
            Refusal::Flag
        );
        assert_eq!(refused("pytest", &["/etc/passwd"]), Refusal::Path);
        assert_eq!(
            refused("python3", &["-m", "pytest", "/etc/passwd"]),
            Refusal::Path
        );
        assert_eq!(refused("python3", &["-m", "pytest", "../x"]), Refusal::Path);
        assert_eq!(
            refused("python3", &["-m", "pytest", "--rootdir=/x"]),
            Refusal::Path
        );
    }

    #[test]
    fn python3_dash_m_pytest_runs_the_same_project_files_as_pytest() {
        assert_eq!(runs_files("python3"), runs_files("pytest"));
        assert!(runs_files("python3").is_some());
        assert_eq!(Program::Python3.name(), "python3");
    }

    #[test]
    fn the_program_refusal_names_what_is_allowed_including_python3_m_pytest() {
        let text = Refusal::Program.text();
        for allowed in [
            "cargo",
            "npm",
            "pnpm",
            "yarn",
            "pytest",
            "go",
            "bun",
            "python3 -m pytest",
        ] {
            assert!(text.contains(allowed), "{allowed} missing in {text:?}");
        }
        assert!(text.starts_with("program not allowed"));
    }

    // #1131: `bun` takes `test`, `run <declared script>`, `install` and `add`.
    #[test]
    fn bun_takes_test_a_declared_script_install_and_add() {
        pass("bun", &["test"]);
        pass(
            "bun",
            &["test", "math", "-t", "adds", "--bail", "--coverage"],
        );
        pass("bun", &["test", "--timeout=2000", "tests/a.test.ts", "-u"]);
        pass("bun", &["run", "build"]);
        pass("bun", &["run", "build", "--mode", "production"]);
        pass("bun", &["install"]);
        pass("bun", &["install", "--frozen-lockfile", "--production"]);
        pass("bun", &["install", "--ignore-scripts"]);
        pass("bun", &["add", "zod"]);
        pass("bun", &["add", "-d", "tailwindcss", "@tailwindcss/vite"]);
        pass("bun", &["add", "-D", "typescript@5.4.2", "--exact"]);
        pass(
            "bun",
            &["add", "react@^19.0.0", "vite@latest", "left-pad@~1.3"],
        );
        pass(
            "bun",
            &["add", "@types/node@>=20", "lodash.merge", "a@1.0.0-rc.1+b"],
        );
        assert_eq!(check("bun", &argv(&["test"]), &scripts()), Ok(Program::Bun));
        assert_eq!(Program::Bun.name(), "bun");
    }

    #[test]
    fn bun_refuses_every_other_verb_and_a_flag_before_the_verb() {
        for args in [
            &[][..],
            &["x", "cowsay"],
            &["exec", "rm x"],
            &["build", "a.ts"],
            &["create", "vite"],
            &["remove", "zod"],
            &["update"],
            &["link"],
            &["publish"],
            &["pm", "trust", "x"],
            &["ci"],
            &["i"],
            &["a", "zod"],
            &["index.ts"],
            &["./index.ts"],
            &["-e", "1"],
            &["--cwd=web", "test"],
            &["--config=x.toml", "install"],
            &["-r", "x.js", "test"],
            // `bun run` also runs files and binaries: only a declared script.
            &["run"],
            &["run", "deploy"],
            &["run", "index.ts"],
            &["run", "./index.ts"],
            &["run", "--bun", "build"],
            &["run", "-e", "1"],
            // An install that names a package is `add`.
            &["install", "zod"],
            &["install", "--", "zod"],
            &["add"],
            &["add", "--dev"],
        ] {
            assert_eq!(refused("bun", args), Refusal::Verb, "{args:?}");
        }
        // A script whose name reads as a flag is never a script.
        let dash = argv(&["-e"]);
        assert_eq!(
            check("bun", &argv(&["run", "-e"]), &dash),
            Err(Refusal::Verb)
        );
    }

    // A declared script whose name is a path runs that file, not the script
    // the prompt shows.
    #[test]
    fn bun_refuses_a_script_name_that_bun_reads_as_a_path() {
        for name in [".", "./x.js", "..", "../x.js", ".hidden", "/abs/x.js"] {
            let declared = argv(&[name]);
            assert!(
                matches!(
                    check("bun", &argv(&["run", name]), &declared),
                    Err(Refusal::Verb | Refusal::Path)
                ),
                "{name:?}"
            );
        }
        for name in ["build:web", "x.js", "sub/y.js"] {
            let declared = argv(&[name]);
            assert!(
                check("bun", &argv(&["run", name]), &declared).is_ok(),
                "{name:?}"
            );
        }
    }

    // npm takes a shortened or single-dashed flag, so any spelling of the
    // opposite cancels `--ignore-scripts`.
    #[test]
    fn a_shortened_opposite_of_ignore_scripts_cancels_it() {
        for other in [
            "--ignore-script=false",
            "--ignore-s=false",
            "-ignore-scripts=false",
            "--ignore_scripts=false",
            "--no-ignore-script",
            "--no-ig",
        ] {
            let args = argv(&["install", "--ignore-scripts", other]);
            assert!(!skips_scripts("npm", &args), "{other}");
        }
        for other in ["--ignore-scripts", "--ignore-optional", "--no-audit"] {
            let args = argv(&["install", "--ignore-scripts", other]);
            assert!(skips_scripts("npm", &args), "{other}");
        }
    }

    // `.pnpmfile.cjs` is a script of the project that pnpm runs on install.
    // npm expands a unique prefix, takes one or many dashes, `--no-` chains
    // and bundles of its one-letter shorthands.
    #[test]
    fn node_managers_refuse_every_spelling_of_a_denied_flag() {
        for program in ["npm", "pnpm", "yarn"] {
            for flag in [
                "--prefi",
                "--pref=x",
                "-prefix",
                "---prefix=x",
                "-reg",
                "--regist",
                "--userc=x",
                "--globalc=x",
                "--glob",
                "--no-global",
                "--no-no-global",
                "--NO-global",
                "--loc",
                "--gD",
                "-DC",
                "--DL",
                "-rCweb",
                "-k",
                "--cache=c",
                "--cach",
                "--script-shell=sh",
                "--script-sh",
                "--shell",
                "--shell-emulator",
                "--node-options=x",
                "-node-options",
                "--node-gyp",
                "--git=g",
                "--browser",
                "--no-browser",
                "--bro",
                "--viewer",
                "--init-module",
                "--logs-dir",
                "--ca=x",
                "--cafile",
                "--cert",
                "--key",
                "--proxy",
                "--https-proxy",
                "--noproxy",
                "--no-strict-ssl",
                "--strict-ssl=false",
                "--require",
                "--workspace-root",
                "--use-node-version=18",
                "--pnpmfile",
                "--global-pnpmfile",
                "--config-dir",
                "--config.ignore-scripts=false",
                "--npmrc-auth-file",
                "--state-dir",
                "--cache-dir",
                "--lockfile-dir",
                "--modules-dir",
                "--virtual-store-dir",
                "--modules-folder",
                "--cache-folder",
                "--preferred-cache-folder",
                "--link-folder",
                "--use-yarnrc",
                "--no-default-rc",
                "--pnpr-server",
                "--allow-build=x",
                "--allow-scripts=x",
                "--dangerously-allow-all-scripts",
                "--@acme:registry=x",
                "--//host/:_authToken=x",
            ] {
                assert_eq!(
                    refused(program, &["install", flag]),
                    Refusal::Flag,
                    "{program} {flag}"
                );
            }
        }
        // The value as the next word changes nothing.
        assert_eq!(refused("npm", &["test", "--prefi", "x"]), Refusal::Flag);
    }

    // npm reads `--` as the value of these, so it does not end the flags.
    #[test]
    fn npm_reads_past_a_terminator_that_a_flag_swallows() {
        for before in ["--no-otp", "--no-workspace", "--NO-otp", "--no-otp=--"] {
            assert_eq!(
                refused("npm", &["test", before, "--", "--prefix=x"]),
                Refusal::Flag,
                "{before}"
            );
        }
        pass("npm", &["test", "--no-color", "--", "--grep", "a"]);
    }

    #[test]
    fn node_managers_keep_their_ordinary_flags() {
        for program in ["npm", "pnpm", "yarn"] {
            for args in [
                &["test", "--", "--prefix=x", "-g", "--cache"][..],
                &["test", "--silent", "--if-present"],
                &["test", "-u", "-t", "name", "-i"],
                &["test", "--coverage", "--watch=false", "--runInBand"],
                &["run", "build", "--workspace", "web"],
                &["run", "build", "-w", "web", "--workspaces"],
                &["run", "build", "--mode", "production"],
                &["install", "--frozen-lockfile", "--ignore-scripts"],
                &["install", "--legacy-peer-deps", "--save-dev", "-D", "-E"],
                &["install", "--no-audit", "--no-fund", "--no-save"],
                &["install", "--all", "--link", "--no-lockfile"],
                &["install", "--ignore-pnpmfile", "--ignore-workspace"],
                &["install", "--production", "--offline", "--prefer-offline"],
                &["ci", "--omit=dev", "--loglevel=warn"],
            ] {
                pass(program, args);
            }
        }
    }

    // What follows a bare `--` goes to the script, not to the manager.
    #[test]
    fn ignore_scripts_counts_only_before_the_terminator() {
        assert!(!skips_scripts(
            "npm",
            &argv(&["install", "--", "--ignore-scripts"])
        ));
        assert!(skips_scripts(
            "npm",
            &argv(&["install", "--ignore-scripts", "--"])
        ));
    }

    #[test]
    fn a_shortened_workspace_flag_selects_workspaces() {
        for flag in [
            "-w",
            "-ws",
            "--workspace=web",
            "--work",
            "--iwr",
            "--include-w",
            "--no-include-workspace-root",
            "-Dw",
        ] {
            assert!(names_workspaces(flag), "{flag}");
        }
        for flag in ["--silent", "--include=dev", "-D", "web", "--watch"] {
            assert!(!names_workspaces(flag), "{flag}");
        }
    }

    #[test]
    fn yarn_says_it_runs_both_its_rc_files() {
        let files = runs_files("yarn").unwrap();
        assert!(files.contains(".yarnrc ") && files.contains(".yarnrc.yml"));
    }

    // A flag that takes a value swallows the next word, so only the word
    // right after the verb is surely the flag.
    #[test]
    fn node_managers_skip_scripts_only_right_after_the_verb() {
        for program in ["npm", "pnpm", "yarn"] {
            for args in [
                &["ci", "--loglevel", "--ignore-scripts"][..],
                &["install", "--logl", "--ignore-scripts"],
                &["install", "--no-audit", "--ignore-scripts"],
                &["install", "--ignore-scripts", "--no-no-no-ig"],
                &["install", "--ignore-scripts", "--No-ignore-scripts"],
            ] {
                assert!(!skips_scripts(program, &argv(args)), "{program} {args:?}");
            }
            for args in [
                &["install", "--ignore-scripts"][..],
                &["ci", "--ignore-scripts", "--no-audit"],
            ] {
                assert!(skips_scripts(program, &argv(args)), "{program} {args:?}");
            }
        }
        // bun's flags take no value.
        assert!(skips_scripts(
            "bun",
            &argv(&["add", "zod", "--ignore-scripts"])
        ));
    }

    // `npm run --if-present deploy` runs `deploy`, whatever key is shown.
    #[test]
    fn a_script_name_that_is_a_flag_is_refused() {
        let scripts = argv(&["--if-present", "-x", "deploy"]);
        for program in ["npm", "pnpm", "yarn"] {
            for name in ["--if-present", "-x"] {
                assert_eq!(
                    check(program, &argv(&["run", name, "deploy"]), &scripts),
                    Err(Refusal::Verb),
                    "{program} {name}"
                );
            }
        }
    }

    // What follows `--` of an install is read as packages, or as flags again.
    #[test]
    fn an_install_takes_no_terminator() {
        for program in ["npm", "pnpm", "yarn"] {
            for args in [
                &["install", "--", "-x"][..],
                &["install", "--loglevel", "--", "--dir=x"],
                &["ci", "---"],
                &["install", "-"],
            ] {
                assert_eq!(refused(program, args), Refusal::Flag, "{program} {args:?}");
            }
        }
    }

    // go reads `--` or `-args` as the value of the flag before it.
    #[test]
    fn go_reads_past_a_terminator_that_a_flag_swallows() {
        for args in [
            &["test", "-run", "--", "-exec=false"][..],
            &["test", "-run", "-args", "-toolexec=x"],
            &["build", "-o", "--", "-overlay=x"],
        ] {
            assert_eq!(refused("go", args), Refusal::Flag, "{args:?}");
        }
        pass("go", &["test", "./...", "--", "-exec"]);
        pass("go", &["test", "-args", "-exec"]);
        pass("go", &["test", "-count=1", "--", "-exec"]);
    }

    #[test]
    fn a_refused_flag_is_named_without_its_value() {
        let say = |program: &str, args: &[&str]| flag_refusal(program, &argv(args)).unwrap();
        assert_eq!(
            say("npm", &["test", "--no-cache"]),
            "flag not allowed: `--no-cache` (a flag meant for the script goes after `--`)"
        );
        let secret = say("npm", &["install", "--//h/:_authToken=AAAAZZZZ"]);
        assert!(secret.contains("`--//h/:_authToken`") && !secret.contains("AAAA"));
        let long = say("pnpm", &["test", &format!("--config.{}", "x".repeat(200))]);
        assert!(long.len() < 200 && long.contains('\u{2026}'), "{long}");
        let odd = say("cargo", &["test", "-Z\u{1b}]\u{202e}"]);
        assert!(odd.is_ascii(), "{odd}");
        // bun's test, install and add read flags after `--` too.
        assert_eq!(
            say("bun", &["test", "--", "--cwd=x"]),
            "flag not allowed: `--cwd`"
        );
        assert_eq!(flag_refusal("npm", &argv(&["test"])), None);
    }

    // rustfmt reads a `--check` after its own `--` as a file, or as the value
    // of an option, and rewrites the files.
    #[test]
    fn cargo_fmt_checks_and_never_writes() {
        for args in [
            &["fmt", "--check"][..],
            &["fmt", "--all", "--check"],
            &["fmt", "--", "--check"],
            &["fmt", "--all", "--", "--check"],
            &["fmt", "--check", "--", "--color", "never"],
        ] {
            pass("cargo", args);
        }
        for args in [
            &["fmt", "--", "--", "--check"][..],
            &["fmt", "--all", "--", "--", "--check"],
            &["fmt", "--", "src/main.rs", "--", "--check"],
            &["fmt", "--", "src/main.rs", "--check"],
            &["fmt", "--", "--color", "--check"],
            &[
                "fmt",
                "--check",
                "--",
                "--print-config",
                "default",
                "x.toml",
            ],
            &["fmt", "--check", "--", "--print-config=default", "x.rs"],
        ] {
            assert_eq!(refused("cargo", args), Refusal::Verb, "{args:?}");
        }
    }

    #[test]
    fn pnpm_says_it_runs_its_hook_file() {
        assert!(runs_files("pnpm").unwrap().contains(".pnpmfile.cjs"));
        assert!(!runs_files("npm").unwrap().contains(".pnpmfile.cjs"));
    }

    // `bun test` reads its own flags wherever they are, also after `--`, so
    // the list of accepted ones is closed.
    #[test]
    fn bun_refuses_the_flags_that_leave_the_bounds_or_load_code() {
        let flags = [
            "-r",
            "-rpre.js",
            "--preload=pre.js",
            "--require=pre.js",
            "--import=pre.js",
            "-c",
            "-cb.toml",
            "--config=b.toml",
            "--cwd=web",
            "--env-file=.env.x",
            "-e",
            "-p",
            "--eval=1",
            "--print=1",
            "--install=force",
            "-i",
            "-g",
            "--global",
            "-gd",
            "--registry=https://x",
            "--cafile=ca.pem",
            "--ca=x",
            "--trust",
            "--cache-dir=c",
            "--filter=web",
            "-F",
            "--no-verify",
            "--yarn",
        ];
        for flag in flags {
            for args in [
                &["test", flag][..],
                &["test", "--", flag],
                &["install", flag],
                &["add", "zod", flag],
                &["add", flag, "zod"],
            ] {
                assert_eq!(refused("bun", args), Refusal::Flag, "{args:?}");
            }
        }
        for args in [
            &["install", "--"][..],
            &["add", "--", "zod"],
            &["run", "build", "--cwd=web"],
            &["run", "build", "-g"],
        ] {
            assert_eq!(refused("bun", args), Refusal::Flag, "{args:?}");
        }
    }

    // `bun add` takes registry names only, with an optional scope and a
    // version or tag.
    #[test]
    fn bun_add_refuses_everything_that_is_not_a_registry_package() {
        for spec in [
            "https://x.dev/a.tgz",
            "http://x.dev/a",
            "git+https://github.com/a/b",
            "git://github.com/a/b",
            "git@github.com:a/b",
            "github:a/b",
            "a/b",
            "b@a/c",
            "file:../x",
            "link:x",
            "workspace:*",
            "catalog:",
            "npm:evil@1",
            "safe@npm:evil",
            "safe@github:a/b",
            "safe@file:x",
            "./x",
            "../x",
            "/abs/x",
            "~/x",
            ".",
            "..",
            ".hidden",
            "_x",
            "a.tgz",
            "a.tar.gz",
            "a.tar",
            "a@b.tgz",
            "a@.",
            "a@",
            "@scope",
            "@/a",
            "@scope/a/b",
            "Zod",
            "a b",
            "a;b",
        ] {
            let got = check("bun", &argv(&["add", spec]), &scripts());
            assert_eq!(got, Err(Refusal::Package), "{spec:?}");
        }
    }

    #[test]
    fn bun_installs_and_adds_run_the_install_scripts() {
        assert!(installs("bun", &argv(&["install"])));
        assert!(installs("bun", &argv(&["add", "zod"])));
        assert!(!installs("bun", &argv(&["test"])));
        // Only bun has `add`.
        assert!(!installs("npm", &argv(&["add", "zod"])));
        assert!(!installs("bun", &argv(&["ci"])));
        for program in ["npm", "pnpm", "yarn"] {
            assert_eq!(refused(program, &["add", "zod"]), Refusal::Verb);
        }
        let files = runs_files("bun").unwrap();
        assert!(
            files.contains("bunfig.toml") && files.contains(".npmrc"),
            "{files}"
        );
    }

    #[test]
    fn cargo_takes_its_seven_verbs_and_nothing_else() {
        for verb in ["build", "check", "test", "clippy", "run", "doc"] {
            pass("cargo", &[verb]);
        }
        pass("cargo", &["fmt", "--check"]);
        pass("cargo", &["test", "--lib", "--", "--nocapture"]);
        pass(
            "cargo",
            &["clippy", "--all-targets", "--", "-D", "warnings"],
        );
        for verb in [
            "install", "add", "publish", "login", "new", "fmt", "+nightly",
        ] {
            assert_eq!(refused("cargo", &[verb]), Refusal::Verb, "{verb}");
        }
        assert_eq!(refused("cargo", &[]), Refusal::Verb);
        // A global flag before the verb is not a verb.
        assert_eq!(
            refused("cargo", &["-Zunstable-options", "test"]),
            Refusal::Verb
        );
        assert_eq!(
            refused("cargo", &["--config", "x=1", "test"]),
            Refusal::Verb
        );
    }

    #[test]
    fn cargo_fmt_needs_check() {
        assert_eq!(refused("cargo", &["fmt"]), Refusal::Verb);
        assert_eq!(refused("cargo", &["fmt", "--all"]), Refusal::Verb);
        pass("cargo", &["fmt", "--all", "--check"]);
        pass("cargo", &["fmt", "--", "--check"]);
    }

    #[test]
    fn cargo_denied_flags_in_every_spelling() {
        for flag in [
            "--config",
            "--config=build.rustc='x'",
            "-Z",
            "-Zunstable-options",
            "--manifest-path",
            "--manifest-path=Cargo.toml",
            "--target-dir",
            "--target-dir=out",
            "--fix",
            "--allow-dirty",
            "--allow-staged",
            "--allow-no-vcs",
        ] {
            assert_eq!(refused("cargo", &["test", flag]), Refusal::Flag, "{flag}");
        }
        assert_eq!(refused("cargo", &["clippy", "--fix"]), Refusal::Flag);
        // Near misses are fine.
        pass("cargo", &["test", "--config-file-name-filter"]);
        pass("cargo", &["test", "--target", "x86_64-unknown-linux-gnu"]);
        pass("cargo", &["test", "-p", "lazarobox"]);
    }

    #[test]
    fn what_follows_a_double_dash_belongs_to_the_program_run() {
        // `-Z unstable-options` is libtest's here, not cargo's.
        pass("cargo", &["test", "--", "-Z", "unstable-options"]);
        pass("cargo", &["run", "--", "--config", "x"]);
        assert_eq!(refused("cargo", &["test", "-Z", "x", "--"]), Refusal::Flag);
    }

    #[test]
    fn the_node_managers_share_one_table() {
        for manager in ["npm", "pnpm", "yarn"] {
            pass(manager, &["test"]);
            pass(manager, &["test", "--watch=false"]);
            pass(manager, &["run", "build"]);
            pass(manager, &["run", "lint", "--", "--fix"]);
            pass(manager, &["install"]);
            pass(manager, &["install", "--frozen-lockfile"]);
            pass(manager, &["ci"]);
            for verb in ["exec", "dlx", "x", "publish", "add", "link", "i", "start"] {
                assert_eq!(refused(manager, &[verb]), Refusal::Verb, "{manager} {verb}");
            }
            assert_eq!(refused(manager, &[]), Refusal::Verb);
            assert_eq!(refused(manager, &["run"]), Refusal::Verb);
            assert_eq!(refused(manager, &["run", "--silent"]), Refusal::Verb);
        }
    }

    #[test]
    fn install_and_ci_take_no_package_args() {
        for verb in ["install", "ci"] {
            assert_eq!(refused("npm", &[verb, "left-pad"]), Refusal::Verb, "{verb}");
            assert_eq!(
                refused("pnpm", &[verb, "--save", "left-pad"]),
                Refusal::Verb
            );
        }
        pass("npm", &["ci", "--ignore-scripts"]);
    }

    #[test]
    fn node_denied_flags() {
        for flag in [
            "-g",
            "--global",
            "--prefix",
            "--prefix=elsewhere",
            "--userconfig=rc",
            "--globalconfig=rc",
            "--cwd",
            "--dir=x",
            "-C",
        ] {
            assert_eq!(refused("npm", &["test", flag]), Refusal::Flag, "{flag}");
            assert_eq!(
                refused("pnpm", &["run", "b", flag]),
                Refusal::Flag,
                "{flag}"
            );
            assert_eq!(refused("yarn", &["install", flag]), Refusal::Flag, "{flag}");
        }
        pass("npm", &["test", "--", "-g", "pattern"]);
    }

    #[test]
    fn pytest_takes_any_args_but_not_a_rootdir_or_config_outside() {
        pass("pytest", &[]);
        pass(
            "pytest",
            &["-x", "tests/test_a.py::test_one", "-k", "a or b"],
        );
        pass("pytest", &["-c", "pytest.ini"]);
        pass("pytest", &["--rootdir=."]);
        assert_eq!(refused("pytest", &["--rootdir", "/etc"]), Refusal::Path);
        assert_eq!(refused("pytest", &["--rootdir=/etc"]), Refusal::Path);
        assert_eq!(refused("pytest", &["-c", "../pytest.ini"]), Refusal::Path);
        assert_eq!(refused("pytest", &["-c/etc/pytest.ini"]), Refusal::Path);
    }

    // User decision: `yarn run <x>` / `pnpm run <x>` start only a script the
    // project's package.json declares; the bin fallback of those managers
    // (`yarn run bash -c x`) is never reachable.
    #[test]
    fn npm_yarn_and_pnpm_run_only_a_declared_script() {
        for manager in ["npm", "yarn", "pnpm"] {
            assert_eq!(
                refused(manager, &["run", "bash", "-c", "x"]),
                Refusal::Verb,
                "{manager}"
            );
            assert_eq!(refused(manager, &["run", "missing"]), Refusal::Verb);
            pass(manager, &["run", "test"]);
            // Without that script in the project, `test` is refused too.
            let none: Vec<String> = Vec::new();
            assert_eq!(
                check(manager, &argv(&["run", "test"]), &none),
                Err(Refusal::Verb)
            );
            let only_lint = argv(&["lint"]);
            assert_eq!(
                check(manager, &argv(&["run", "test"]), &only_lint),
                Err(Refusal::Verb)
            );
            assert!(check(manager, &argv(&["run", "lint"]), &only_lint).is_ok());
        }
        // npm reads the body of the script when it runs: an undeclared name
        // is refused here too, like yarn and pnpm.
        assert_eq!(refused("npm", &["run", "anything"]), Refusal::Verb);
        assert_eq!(refused("npm", &["run", "bash", "-c", "x"]), Refusal::Verb);
        pass("npm", &["run", "build"]);
    }

    #[test]
    fn node_config_location_and_store_flags_are_denied() {
        for flag in [
            "--location=global",
            "--location",
            "--registry=http://x",
            "--registry",
            "--config.registry=x",
            "--config.foo",
            "--config",
            "--store-dir=s",
            "--store-dir",
            "--global-folder=g",
            "--global-folder",
        ] {
            for manager in ["npm", "pnpm", "yarn"] {
                assert_eq!(refused(manager, &["test", flag]), Refusal::Flag, "{flag}");
            }
        }
        // Short bundles with `g` are global installs in disguise.
        for flag in ["-gD", "-Dg", "-gw", "-rg"] {
            assert_eq!(refused("npm", &["install", flag]), Refusal::Flag, "{flag}");
            assert_eq!(refused("pnpm", &["test", flag]), Refusal::Flag, "{flag}");
        }
        // Near misses and what follows `--` stay fine.
        pass("npm", &["install", "-D"]);
        pass("npm", &["test", "-j4"]);
        pass("npm", &["test", "--legacy-peer-deps"]);
        pass("npm", &["test", "--", "--location=x", "-gD"]);
    }

    #[test]
    fn every_equals_tail_is_judged_as_a_path() {
        for bad in [
            "-ldflags=-extld=/bin/sh",
            "--foo=-o=/etc/x",
            "a=b=../c",
            "a=b=c=/x",
            "--out=-o/etc/x",
        ] {
            assert_eq!(refused("cargo", &["test", bad]), Refusal::Path, "{bad}");
            assert_eq!(refused("go", &["build", bad]), Refusal::Path, "{bad}");
        }
        pass("cargo", &["test", "a=b=c"]);
        pass("cargo", &["test", "--features=a=b"]);
    }

    #[test]
    fn pytest_refuses_an_argsfile() {
        assert_eq!(refused("pytest", &["@args.txt"]), Refusal::Flag);
        assert_eq!(refused("pytest", &["-x", "@args.txt"]), Refusal::Flag);
        // argparse expands `@file` after `--` too.
        assert_eq!(refused("pytest", &["--", "@args.txt"]), Refusal::Flag);
        pass("pytest", &["tests/test_a.py::test[a@b]"]);
        pass("pytest", &["-k", "a@b"]);
    }

    #[test]
    fn go_takes_four_verbs() {
        for verb in ["test", "vet", "build", "run"] {
            pass("go", &[verb]);
        }
        pass("go", &["test", "./...", "-run", "TestA", "-count=1"]);
        for verb in ["mod", "install", "get", "generate", "work", "env", "tool"] {
            assert_eq!(refused("go", &[verb]), Refusal::Verb, "{verb}");
        }
        assert_eq!(refused("go", &[]), Refusal::Verb);
    }

    #[test]
    fn go_denied_flags_with_one_or_two_dashes() {
        for flag in [
            "-modfile=x.mod",
            "--modfile=x.mod",
            "-modfile",
            "-toolexec=wrap",
            "-toolexec",
            "-exec=wrap",
            "--exec",
            "-overlay=o.json",
            "-vettool=./v",
            "-C",
        ] {
            assert_eq!(refused("go", &["test", flag]), Refusal::Flag, "{flag}");
        }
        // What follows `-args` or `--` is the test binary's.
        pass("go", &["test", "-args", "-exec", "x"]);
        pass("go", &["test", "--", "-modfile=x"]);
        // `-exec` is not `-executable` and `-run` is not `-r`.
        pass("go", &["test", "-executable-name-x"]);
        pass("go", &["test", "-run", "TestExec"]);
    }

    // Spec (Argv input): the argument reaches the program as one literal
    // element; there is no shell, so `;` is data, not refused.
    #[test]
    fn shell_text_is_data() {
        pass("cargo", &["test", "x; rm -rf ~"]);
        pass("cargo", &["test", "$(id)"]);
        pass("pytest", &["-k", "a && b"]);
    }

    #[test]
    fn a_refusal_text_never_echoes_the_call() {
        for why in [
            Refusal::Program,
            Refusal::Verb,
            Refusal::Flag,
            Refusal::Path,
        ] {
            assert!(!why.text().is_empty());
        }
        assert_eq!(Refusal::Path.text(), "path not available");
        assert_ne!(Refusal::Program.text(), Refusal::Verb.text());
        assert_ne!(Refusal::Flag.text(), Refusal::Verb.text());
    }

    // Spec (Refusals before start) and design: an absolute path or `..` in
    // ANY argument is refused, whatever the program and flag.
    #[test]
    fn an_absolute_path_or_dot_dot_in_any_argument_is_refused() {
        for bad in [
            "/etc/passwd",
            "..",
            "../x",
            "a/../b",
            "a/..",
            "..\\x",
            "a\\..\\b",
            "\\\\host\\share",
            "C:\\x",
            "c:/x",
            "--out=/tmp/x",
            "--out=../x",
            "-o/tmp/x",
            "-o..",
        ] {
            assert_eq!(refused("cargo", &["test", bad]), Refusal::Path, "{bad}");
            assert_eq!(refused("pytest", &[bad]), Refusal::Path, "{bad}");
            assert_eq!(refused("go", &["build", bad]), Refusal::Path, "{bad}");
        }
        // Also after `--`, where flags are not judged.
        assert_eq!(refused("cargo", &["run", "--", "/etc/x"]), Refusal::Path);
        assert_eq!(refused("npm", &["run", "b", "--", "../x"]), Refusal::Path);
    }

    #[test]
    fn relative_paths_and_dotted_names_pass() {
        for ok in [
            "src/lib.rs",
            "./src",
            ".",
            "a..b",
            "...",
            "..x",
            "x..",
            "tests/test_a.py::test_one[..a]",
            "--features=a,b",
            "-j4",
            "-",
            "-é",
            "C:",
            "ab:/y",
        ] {
            pass("cargo", &["test", ok]);
            pass("pytest", &[ok]);
        }
    }

    fn req(json: serde_json::Value) -> Result<RunRequest, RunError> {
        parse_run(&json, &scripts())
    }

    #[test]
    fn a_python3_dash_m_pytest_call_becomes_a_request_with_its_argv_intact() {
        let ok = req(serde_json::json!({"program": "python3", "args": ["-m", "pytest", "-x"]}));
        let ok = ok.unwrap();
        assert_eq!(
            (ok.program, ok.args),
            (Program::Python3, argv(&["-m", "pytest", "-x"]))
        );
        assert_eq!(
            req(serde_json::json!({"program": "python3", "args": ["-c", "1"]})),
            Err(RunError::Refused(Refusal::Program))
        );
    }

    // Spec (Process rules): `timeout_secs` defaults to 120 and is clamped at
    // 600 (design D2 pins clamping, never refusing).
    #[test]
    fn the_timeout_defaults_to_120_and_clamps_at_600() {
        use std::time::Duration;
        let run = |extra: serde_json::Value| {
            let mut args = serde_json::json!({"program": "cargo", "args": ["test"]});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            req(args).unwrap().timeout
        };
        assert_eq!(run(serde_json::json!({})), Duration::from_secs(120));
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 600})),
            Duration::from_secs(600)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 601})),
            Duration::from_secs(600)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 900})),
            Duration::from_secs(600)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 45})),
            Duration::from_secs(45)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 0})),
            Duration::from_secs(1)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": -5})),
            Duration::from_secs(1)
        );
        assert_eq!(
            run(serde_json::json!({"timeout_secs": 18446744073709551615u64})),
            Duration::from_secs(600)
        );
    }

    #[test]
    fn a_valid_call_parses_into_a_request() {
        let run = req(serde_json::json!({
            "program": "cargo",
            "args": ["test", "--lib"],
            "cwd": "crates/core",
        }))
        .unwrap();
        assert_eq!(run.program, Program::Cargo);
        assert_eq!(run.args, argv(&["test", "--lib"]));
        assert_eq!(run.cwd, std::path::PathBuf::from("crates/core"));
        // No cwd is the root; `.` is the root too.
        let root = req(serde_json::json!({"program": "go", "args": ["vet"]})).unwrap();
        assert_eq!(root.cwd, std::path::PathBuf::new());
        let dot = req(serde_json::json!({"program": "go", "args": ["vet"], "cwd": "./"})).unwrap();
        assert_eq!(dot.cwd, std::path::PathBuf::new());
    }

    // Spec ("Empty cwd"): the empty string is no folder named, so the root.
    #[test]
    fn an_empty_cwd_is_the_root() {
        let args = serde_json::json!({"program": "cargo", "args": ["test"]});
        let mut empty = args.clone();
        empty["cwd"] = "".into();
        assert_eq!(req(empty), req(args));
    }

    // Spec (Refusals before start, "Cwd outside the root"): refused with
    // `path not available`.
    #[test]
    fn a_cwd_outside_the_root_is_path_not_available() {
        for cwd in [
            "..",
            "/tmp",
            "../x",
            "a/../..",
            "~",
            "~/x",
            "  ",
            "a\u{200b}b",
        ] {
            let why = req(serde_json::json!({"program": "cargo", "args": ["test"], "cwd": cwd}));
            assert_eq!(why, Err(RunError::Refused(Refusal::Path)), "{cwd:?}");
        }
        assert_eq!(Refusal::Path.text(), "path not available");
    }

    #[test]
    fn a_bad_call_is_refused_with_the_table_reason_or_the_shape_error() {
        use super::super::ToolError;
        assert_eq!(
            req(serde_json::json!({"program": "make", "args": []})),
            Err(RunError::Refused(Refusal::Program))
        );
        assert_eq!(
            req(serde_json::json!({"program": "cargo", "args": ["install"]})),
            Err(RunError::Refused(Refusal::Verb))
        );
        assert_eq!(
            req(serde_json::json!({"program": "cargo", "args": ["test", "/x"]})),
            Err(RunError::Refused(Refusal::Path))
        );
        // No shell string: `args` must be a list.
        assert_eq!(
            req(serde_json::json!({"program": "cargo", "args": "test"})),
            Err(RunError::Shape(ToolError::WrongType))
        );
        assert_eq!(
            req(serde_json::json!({"program": "cargo"})),
            Err(RunError::Shape(ToolError::MissingArgument))
        );
        assert_eq!(
            req(serde_json::json!({"args": []})),
            Err(RunError::Shape(ToolError::MissingArgument))
        );
        assert_eq!(
            req(serde_json::json!({"program": "cargo", "args": ["test"], "shell": true})),
            Err(RunError::Shape(ToolError::ExtraArgument))
        );
        assert_eq!(
            req(serde_json::json!(["cargo"])),
            Err(RunError::Shape(ToolError::NotAnObject))
        );
        let many: Vec<String> = (0..65).map(|n| n.to_string()).collect();
        assert_eq!(
            req(serde_json::json!({"program": "cargo", "args": many})),
            Err(RunError::Shape(ToolError::TooLong))
        );
    }
}
