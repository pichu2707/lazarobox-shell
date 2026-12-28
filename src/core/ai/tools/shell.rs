//! The chat tool `run_shell`: one whole shell command line, run in the
//! background. Pure: no IO. Nothing offers or runs the tool yet.

mod asked;
mod effects;
mod lex;
mod permit;
mod unasked;

use std::path::{Path, PathBuf};

pub use asked::{Asked, user_asked};
pub use effects::Effects;
pub use exec::Verb;
pub use permit::{DECLARED, DiskChecks, ONLY_READS, Permit, Unasked, Work, YOU_ASKED};

use super::allow::{self, Program, TIMEOUT_MAX};
use super::command::{MAX_COMMAND_BYTES, UNBALANCED, is_invisible};
use super::exec;
use super::paths::{PathVerdict, Want, check_path, is_git_secret, normalize};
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
    /// `<<` in what looks like arithmetic.
    Shift,
    Quotes,
    Sudo,
    LoneCd,
    OutsideRead,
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
            Refusal::Shift => {
                "the command has `<<` beside `((`: a bit shift reads as a heredoc and is not \
                 accepted, so compute the number another way"
            }
            Refusal::Quotes => UNBALANCED,
            Refusal::Sudo => {
                "sudo cannot work here: call run_in_pane, where the user can type the password"
            }
            Refusal::LoneCd => {
                "a folder change does not last between calls: pass `cwd` with the command, or call \
                 run_in_pane to move the user's pane"
            }
            Refusal::OutsideRead => {
                "that path is outside the project folder: read it with read_file, list_dir or \
                 find_dir"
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
const BEFORE_PROGRAM: [&str; 15] = [
    "!", "{", "if", "then", "else", "elif", "do", "while", "until", "time", "env", "nohup",
    "command", "exec", "nice",
];

/// A hint for the model, not a barrier: many ways of writing it are not seen,
/// and the sandbox is what stops `sudo`.
fn runs_sudo(words: &[String]) -> bool {
    let assignment = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    };
    let mut prefixed = false;
    for word in words {
        if BEFORE_PROGRAM.contains(&word.as_str()) {
            prefixed = true;
            continue;
        }
        // The prefix's own options and numbers; `command -v` only asks.
        let option = prefixed
            && (word.starts_with('-') && !matches!(word.as_str(), "-v" | "-V")
                || word.bytes().all(|b| b.is_ascii_digit()));
        if !option && !assignment(word) {
            return lex::base_name(word) == "sudo";
        }
    }
    false
}

/// Whether a command needs the user's `y`, and why it may not.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Class {
    /// The grammar of the commands `run` mode runs alone accepts it. Its
    /// paths are judged here by text only. Before it runs, the caller must
    /// judge every target on the disk (links), what a walk of a searched one
    /// enters (`.env`, `.git/config`, credential folders) and, for git, the
    /// repository's configuration.
    ReadOnly {
        verb: Verb,
        targets: Vec<ReadTarget>,
    },
    /// One command of plain words that `run_command` accepts.
    Listed { program: Program, args: Vec<String> },
    /// Everything else, any doubt included. It asks, unless it only joins
    /// declared work ([`Classified::may_run_unasked`]). Having no mark in
    /// [`Effects`] says nothing about what it does.
    Free,
}

/// A path a read-only command touches, as [`exec::Target`] says it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ReadTarget {
    pub input: String,
    pub want: Want,
    pub confined: bool,
    pub searched: bool,
}

/// What [`classify`] says of a command.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Classified {
    pub class: Class,
    /// Words the question to the user. Never a reason to skip it.
    pub effects: Effects,
    /// A letter of another alphabet, which may pass for a Latin one.
    pub non_latin: bool,
    unasked: Option<Unasked>,
}

impl Classified {
    /// Whether `run` mode may run the command without `y`: it only reads, or
    /// it builds, tests, lints, checks the format or installs what the
    /// project already declares. Anything else is `false`. Text cannot show
    /// what a package script, a build file or an edited manifest does: the
    /// caller still has to judge those.
    pub fn may_run_unasked(&self) -> bool {
        self.unasked.is_some()
    }

    /// The same as what there is to check on the disk before it does.
    pub fn unasked(&self) -> Option<Unasked> {
        self.unasked.clone()
    }
}

/// Where a command would run.
#[derive(Clone, Copy, Debug)]
pub struct Place<'a> {
    pub home: &'a Path,
    /// The project folder, absolute.
    pub root: &'a Path,
    /// The folder of the call, relative to `root`.
    pub cwd: &'a Path,
}

/// Checks the text of a command and classifies it. `scripts` are the names of the `package.json`
/// scripts.
pub fn classify(command: &str, place: &Place, scripts: &[String]) -> Result<Classified, Refusal> {
    let line = read(command)?;
    let read_only = read_only(command, place)?;
    let parts = read_parts(command).unwrap_or_default();
    let prints = prints_history(&parts);
    let names: Vec<String> = (parts.iter().flat_map(|part| part.rev_names()))
        .map(str::to_owned)
        .collect();
    let class = match read_only {
        Some(read) => read,
        None => listed(command, scripts).unwrap_or(Class::Free),
    };
    // Each part is one command of plain words, so nothing but `&&` joins them.
    let declared = |part: &str| match listed(part, scripts) {
        Some(Class::Listed { program, args }) if unasked::declared_work(program, &args) => {
            Some((program, args))
        }
        _ => None,
    };
    let inside = normalize(&place.root.join(place.cwd)).starts_with(normalize(place.root));
    let work = match &class {
        Class::ReadOnly { verb, targets } => Some(Work::Read {
            verb: *verb,
            targets: targets.clone(),
            prints_history: prints,
            names: names.clone(),
        }),
        _ => (command.split(" && ").map(declared))
            .collect::<Option<Vec<_>>>()
            .map(Work::Parts),
    };
    let unasked = work
        .filter(|_| inside)
        .map(|work| Unasked::new(command, work));
    let mut effects = match &class {
        Class::ReadOnly { .. } => Effects::default(),
        // The verbs of the table delete and publish nothing by themselves;
        // what a package script does is in its text, not in this line.
        Class::Listed { program, args } => Effects {
            adds_package: *program == Program::Bun && args.first().is_some_and(|a| a == "add")
                || *program == Program::Go && args.iter().any(|a| a.contains('@')),
            ..Effects::default()
        },
        Class::Free if unasked.is_some() => Effects::default(),
        Class::Free => effects::of(&line.commands),
    };
    // A redirection, which is no word of a command, opens a connection too.
    effects.network |= command.contains("/dev/tcp/") || command.contains("/dev/udp/");
    let latin = |c: char| c.is_ascii() || ('\u{c0}'..='\u{24f}').contains(&c);
    Ok(Classified {
        class,
        effects,
        non_latin: command.chars().any(|c| c.is_alphabetic() && !latin(c)),
        unasked,
    })
}

/// The commands of a line that only reads: one, or a pipe of them. `None`
/// when any part is not on the tables.
pub fn read_parts(command: &str) -> Option<Vec<exec::SafeCommand<'_>>> {
    let (mut parts, mut quote, mut from) = (Vec::new(), None, 0);
    for (at, c) in command.char_indices() {
        match (quote, c) {
            (None, '\'' | '"') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            (None, '|') => {
                parts.push(&command[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    parts.push(&command[from..]);
    let last = parts.len() - 1;
    (parts.into_iter().enumerate())
        .map(|(n, mut part)| {
            // One space beside each `|`, and no other.
            if n > 0 {
                part = part.strip_prefix(' ')?;
            }
            if n < last {
                part = part.strip_suffix(' ')?;
            }
            let safe = exec::parse_shell(part, n > 0).ok()?;
            // A filter of jq can read the environment or another file, and
            // its `@` formats rewrite a value so that it is not masked.
            let reaches = safe.as_str().starts_with("jq ")
                && ["env", "ENV", "import", "include", "@"]
                    .iter()
                    .any(|name| safe.as_str().contains(name));
            // A `cd` moves a shell that ends with the call.
            // `-o` cuts a value from the name that says it is a secret.
            let cuts = matches!(safe.verb(), Verb::Grep | Verb::Rg)
                && safe.flags().any(|flag| {
                    let short = flag.starts_with('-') && !flag.starts_with("--");
                    flag == "--only-matching" || short && flag.contains('o')
                });
            (safe.verb() != Verb::Cd && !reaches && !cuts).then_some(safe)
        })
        .collect()
}

/// Whether a part prints what files held. `diff` and `show` do unless a
/// summary flag was taken and no patch one, `log` when a patch one was.
fn prints_history(parts: &[exec::SafeCommand<'_>]) -> bool {
    parts.iter().any(|part| {
        let mut words = part.as_str().split(' ');
        if words.next() != Some("git") {
            return false;
        }
        let sub = words.find(|word| *word != "--no-pager");
        let short = |flag: &str, letter: char| {
            flag.starts_with('-') && !flag.starts_with("--") && flag.contains(letter)
        };
        let patch = (part.flags()).any(|f| f == "--patch" || short(f, 'p'));
        let summary = (part.flags()).any(|f| {
            matches!(f, "--stat" | "--name-only" | "--name-status" | "--no-patch") || short(f, 's')
        });
        match sub {
            Some("diff" | "show") => patch || !summary,
            Some("log") => patch,
            _ => false,
        }
    })
}

/// The class of a command that only reads inside the project; `None` when it
/// is not one, and an error when it would be but reads outside.
fn read_only(command: &str, place: &Place) -> Result<Option<Class>, Refusal> {
    let Some(parts) = read_parts(command) else {
        return Ok(None);
    };
    let dir = place.root.join(place.cwd);
    let root = normalize(place.root);
    let mut secret = false;
    let mut targets = Vec::new();
    for target in parts.iter().flat_map(|part| part.targets()) {
        let path = match target.input.strip_prefix('~') {
            Some(rest) => place.home.join(rest.trim_start_matches('/')),
            None => dir.join(target.input),
        };
        let real = normalize(&path);
        let Ok(inside) = real.strip_prefix(&root) else {
            // A whole line that reads outside has its own tool to use.
            return match parts.len() {
                1 => Err(Refusal::OutsideRead),
                _ => Ok(None),
            };
        };
        // What is under `.git` holds ids of commits that are gone.
        let under_git = inside.components().any(|part| part.as_os_str() == ".git");
        secret |= under_git || is_git_secret(&real) || is_secret(inside);
        targets.push(ReadTarget {
            input: target.input.to_owned(),
            want: target.want,
            confined: target.confined,
            searched: target.searched,
        });
    }
    // `rev:path`, `:0:path` and `@` name an object, not a file.
    let names_object = |part: &exec::SafeCommand| {
        part.as_str().starts_with("git ")
            && part
                .targets()
                .any(|t| t.input.contains(':') || t.input.starts_with('@'))
    };
    if parts.iter().any(names_object) {
        return Ok(None);
    }
    // The repository's settings are asked about for git, where there is one.
    let git = |verb| matches!(verb, Verb::GitStatus | Verb::GitLog | Verb::GitDiff);
    let verb = (parts.iter().map(|part| part.verb()))
        .find(|verb| git(*verb))
        .unwrap_or_else(|| parts[0].verb());
    Ok((!secret).then_some(Class::ReadOnly { verb, targets }))
}

/// [`is_secret`] for a path as git names it, from the top of the repository.
pub fn is_secret_path(path: &Path) -> bool {
    is_git_secret(path) || is_secret(path)
}

/// Whether a path inside the project names a secret: the read tools' rules,
/// applied from every folder on the way, and `secrets` folders and files.
fn is_secret(inside: &Path) -> bool {
    let base = Path::new("/project");
    let parts: Vec<_> = inside.components().collect();
    (0..parts.len()).any(|at| {
        let tail = base.join(parts[at..].iter().collect::<PathBuf>());
        let name = parts[at].as_os_str().to_string_lossy().to_ascii_lowercase();
        check_path(base, &tail) == PathVerdict::Refused
            || matches!(name.as_str(), "secrets" | ".secrets")
            || name.starts_with("secrets.")
    })
}

/// The class of one command of plain words that `run_command` accepts.
fn listed(command: &str, scripts: &[String]) -> Option<Class> {
    // Split on the single space: anything else leaves a word that is not plain.
    let mut words = command.split(' ');
    let program = words.next()?;
    let args: Vec<String> = words.map(str::to_owned).collect();
    if !exec::is_plain_word(program) || !args.iter().all(|arg| exec::is_plain_word(arg)) {
        return None;
    }
    let program = allow::check(program, &args, scripts).ok()?;
    Some(Class::Listed { program, args })
}

#[cfg(test)]
mod tests;
