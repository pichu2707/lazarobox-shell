//! The tables of the grammar of [`super::parse`]: one [`Spec`] per head.

use std::ops::Range;

use super::{MAX_WORDS, Verb};

/// Which engines run a command with no prompt. The wide list is for engines
/// that are not local: a local one keeps today's seven verbs and asks for the
/// rest (design D3); `y` runs it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Tier {
    /// Every engine runs it: `cd pwd ls tree grep rg find`.
    Base,
    /// Cloud engines only: `cat head tail wc` and `<program> --version`.
    Extended,
}

/// What the word after a flag of [`Spec::valued`] must be.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Value {
    /// One or two digits (`tree -L`).
    Depth,
    /// One to three digits.
    Number,
    /// One to four digits (`head -n`).
    Lines,
    /// Any word that does not start with a dash.
    Name,
    /// `f`, `d` or `l` (`find -type`).
    Kind,
}

/// What a verb accepts.
#[derive(Clone)]
pub(super) struct Spec {
    /// The head: the leading words of the command, separated by one space
    /// (`cd`, later `git status`). The longest matching head wins.
    pub(super) name: &'static str,
    /// Who may run it with no prompt.
    pub(super) tier: Tier,
    pub(super) verb: Verb,
    /// Short flags that may be bundled (`-la`).
    pub(super) flags: &'static [u8],
    /// Whole flag words (`--line-number`).
    pub(super) long: &'static [&'static str],
    /// Flags that take the next word as their value.
    pub(super) valued: &'static [(&'static str, Value)],
    /// The first word that is not a flag is a pattern, not a path.
    pub(super) pattern: bool,
    /// A flag of one to four digits is a count (`head -20`).
    pub(super) count: bool,
    /// When not empty, at least one of these flags must be given
    /// (`git --no-pager diff` needs a summary flag).
    pub(super) needs_one_of: &'static [&'static str],
    /// A revision (`HEAD`, a commit's id) is not a path.
    pub(super) revs: bool,
    /// How many path arguments.
    pub(super) paths: Range<usize>,
}

/// The defaults every spec in [`SPECS`] starts from and overrides: no flag,
/// no pattern, and up to [`MAX_WORDS`] paths. `name` and `verb` are
/// placeholders; every spec sets its own.
pub(super) const BASE: Spec = Spec {
    name: "",
    tier: Tier::Base,
    verb: Verb::Pwd,
    flags: b"",
    long: &[],
    valued: &[],
    pattern: false,
    count: false,
    needs_one_of: &[],
    revs: false,
    paths: 0..MAX_WORDS,
};

/// The context flags of `grep` and `rg`, and the match cap.
pub(super) const CONTEXT: [(&str, Value); 4] = [
    ("-A", Value::Number),
    ("-B", Value::Number),
    ("-C", Value::Number),
    ("-m", Value::Number),
];

pub(super) const SPECS: [Spec; 23] = [
    Spec {
        name: "cd",
        verb: Verb::Cd,
        paths: 0..2,
        ..BASE
    },
    Spec {
        name: "pwd",
        verb: Verb::Pwd,
        paths: 0..1,
        ..BASE
    },
    Spec {
        name: "ls",
        verb: Verb::Ls,
        flags: b"lahtr1",
        paths: 0..5,
        ..BASE
    },
    Spec {
        name: "tree",
        verb: Verb::Tree,
        flags: b"d",
        valued: &[("-L", Value::Depth)],
        paths: 0..2,
        ..BASE
    },
    // No `-R` (it follows links below) and no `-f` (patterns from a file).
    // A path is required: without one, grep reads the terminal and waits.
    Spec {
        name: "grep",
        verb: Verb::Grep,
        flags: b"inlcwvFEHhsoxr",
        valued: &CONTEXT,
        pattern: true,
        paths: 1..MAX_WORDS,
        ..BASE
    },
    // No `--pre`, `-z` (both run programs), `-L`, `-u`, `--hidden` or
    // `--no-ignore` (they widen what is read), `-f` or `-r`.
    Spec {
        name: "rg",
        verb: Verb::Rg,
        flags: b"isSnNlcwvFxHo",
        long: &[
            "--ignore-case",
            "--smart-case",
            "--line-number",
            "--count",
            "--files-with-matches",
            "--fixed-strings",
            "--word-regexp",
            "--no-heading",
        ],
        valued: &[
            CONTEXT[0],
            CONTEXT[1],
            CONTEXT[2],
            CONTEXT[3],
            ("-t", Value::Name),
            ("-T", Value::Name),
            ("--max-depth", Value::Number),
        ],
        pattern: true,
        paths: 0..MAX_WORDS,
        ..BASE
    },
    // Tests and depth only: no action (`-exec`, `-delete`, `-fprint`, `-ok`)
    // and no `-L`.
    Spec {
        name: "find",
        verb: Verb::Find,
        valued: &[
            ("-name", Value::Name),
            ("-iname", Value::Name),
            ("-type", Value::Kind),
            ("-maxdepth", Value::Number),
            ("-mindepth", Value::Number),
        ],
        paths: 0..MAX_WORDS,
        ..BASE
    },
    // The files they read are judged like a search reads them. No `-` (stdin)
    // and at least one path: without one they read the terminal and wait.
    Spec {
        name: "cat",
        tier: Tier::Extended,
        verb: Verb::Cat,
        flags: b"n",
        paths: 1..5,
        ..BASE
    },
    // Never `-f`, `-F` or `--follow`: they never end.
    Spec {
        name: "head",
        tier: Tier::Extended,
        verb: Verb::Head,
        valued: &[("-n", Value::Lines)],
        count: true,
        paths: 1..5,
        ..BASE
    },
    Spec {
        name: "tail",
        tier: Tier::Extended,
        verb: Verb::Tail,
        valued: &[("-n", Value::Lines)],
        count: true,
        paths: 1..5,
        ..BASE
    },
    Spec {
        name: "wc",
        tier: Tier::Extended,
        verb: Verb::Wc,
        flags: b"lwc",
        paths: 1..5,
        ..BASE
    },
    // git (design D4): only the three read rows. `--no-pager` is part of the
    // head, so no other global option reaches the subcommand. Content diffs,
    // `log -p` and `show` can print tracked secrets and ask.
    Spec {
        name: "git status",
        tier: Tier::Extended,
        verb: Verb::GitStatus,
        flags: b"sb",
        long: &["--short", "--branch"],
        paths: 0..5,
        ..BASE
    },
    Spec {
        name: "git --no-pager log",
        tier: Tier::Extended,
        verb: Verb::GitLog,
        long: &["--oneline", "--stat"],
        valued: &[("-n", Value::Lines)],
        needs_one_of: &["-n"],
        paths: 0..5,
        ..BASE
    },
    Spec {
        name: "git --no-pager diff",
        tier: Tier::Extended,
        verb: Verb::GitDiff,
        long: &[
            "--stat",
            "--name-only",
            "--name-status",
            "--cached",
            "--staged",
        ],
        needs_one_of: &["--stat", "--name-only", "--name-status"],
        paths: 0..5,
        ..BASE
    },
    // Only the programs of the list (design D6): `node`, `python3`, `cargo`,
    // `rustc`, `go` and `npm` are often shims that a project file can point
    // at a binary of its own. The head is the whole command: no path, no flag.
    version("git --version"),
    version("rg --version"),
    version("fd --version"),
    version("bat --version"),
    version("jq --version"),
    version("docker --version"),
    version("make --version"),
    version("tmux --version"),
    version("curl --version"),
];

/// `<program> --version`: the head is the whole command.
const fn version(name: &'static str) -> Spec {
    Spec {
        name,
        tier: Tier::Extended,
        verb: Verb::Version,
        paths: 0..1,
        ..BASE
    }
}

const fn row(name: &'static str, verb: Verb) -> Spec {
    Spec {
        name,
        verb,
        paths: 0..5,
        ..BASE
    }
}

const LOG: Spec = Spec {
    flags: b"p",
    long: &[
        "--oneline",
        "--stat",
        "--graph",
        "--all",
        "--name-only",
        "--name-status",
        "--decorate",
        "--no-decorate",
        "--patch",
    ],
    valued: &[("-n", Value::Number)],
    count: true,
    revs: true,
    ..row("git log", Verb::GitLog)
};

/// What `run_shell` reads alone besides [`SPECS`], or with more flags than
/// there: a jail holds it, and it shows only what `read_file` would.
pub(super) const SHELL_SPECS: [Spec; 13] = [
    // Only of a pipe in practice: no path, and no `-o`.
    Spec {
        flags: b"rnu",
        paths: 0..1,
        ..row("sort", Verb::Cat)
    },
    Spec {
        flags: b"la1h",
        long: &["--all", "--long", "--oneline", "--git-ignore"],
        ..row("eza", Verb::Ls)
    },
    Spec {
        flags: b"np",
        long: &["--number", "--plain", "--paging=never"],
        valued: &[
            ("-r", Value::Name),
            ("-l", Value::Name),
            ("--line-range", Value::Name),
        ],
        paths: 1..6,
        ..row("bat", Verb::Cat)
    },
    Spec {
        flags: b"NSF",
        paths: 1..3,
        ..row("less", Verb::Cat)
    },
    Spec {
        flags: b"uqwbiN",
        paths: 2..3,
        ..row("diff", Verb::Cat)
    },
    Spec {
        flags: b"rceSnM",
        pattern: true,
        paths: 1..4,
        ..row("jq", Verb::Grep)
    },
    // No `-x` or `-X`: they run a program.
    Spec {
        flags: b"HIis",
        valued: &[
            ("-e", Value::Name),
            ("-t", Value::Kind),
            ("-d", Value::Depth),
        ],
        pattern: true,
        ..row("fd", Verb::Find)
    },
    Spec {
        flags: b"sb",
        long: &["--short", "--branch", "--porcelain"],
        ..row("git status", Verb::GitStatus)
    },
    LOG,
    Spec {
        name: "git --no-pager log",
        ..LOG
    },
    Spec {
        long: &[
            "--stat",
            "--name-only",
            "--name-status",
            "--cached",
            "--staged",
        ],
        revs: true,
        ..row("git diff", Verb::GitDiff)
    },
    Spec {
        flags: b"s",
        long: &[
            "--stat",
            "--name-only",
            "--name-status",
            "--oneline",
            "--no-patch",
        ],
        revs: true,
        ..row("git show", Verb::GitLog)
    },
    // Listing only: a name would make a branch.
    Spec {
        flags: b"arv",
        long: &[
            "--all",
            "--remotes",
            "--verbose",
            "--list",
            "--show-current",
        ],
        paths: 0..1,
        ..row("git branch", Verb::GitLog)
    },
];
