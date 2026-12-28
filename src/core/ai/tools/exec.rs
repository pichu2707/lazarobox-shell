//! The grammar of the commands that `run` mode may type AND execute.
//!
//! Allow-list, no deny-list: navigation (`cd`, `pwd`, `ls`, `tree`) and
//! search (`grep`, `rg`, `find`), each with only the flags of `SPECS`, and
//! at most [`MAX_WORDS`] words. These seven are the base tier. The Extended
//! tier (`cat`, `head`, `tail`, `wc`, the git rows and `<program> --version` for a fixed
//! list of nine) is for cloud engines only: [`parse_for`] with `local` set
//! refuses it with [`LOCAL_ASKS`]. No verb writes, and no allowed flag runs
//! another program or writes a file (`find -exec`/`-delete`/`-fprint` and
//! `rg --pre`/`-z` are not in the lists). `git` is not a safe command (L32:
//! its repository can make it run a program): only `git status`,
//! `git --no-pager log -n N` and `git --no-pager diff` with a summary flag
//! run, and the check refuses them when the repository's config can run one.
//! A word is unquoted
//! (ASCII letters and digits, Latin letters U+00C0..=U+024F without the
//! multiplication and division signs, and ``. _ / @ % + : , = ~ -``; a `~`
//! only leads a word) or a whole
//! single-quoted `'...'` or double-quoted `"..."` word holding only those
//! characters and the space, so a quoted word is inert even when the shell is
//! inside an open quote or `$(` (a continuation prompt); words are separated by exactly one ASCII space.
//! Anything else, shell metacharacters, controls, format characters, other
//! whitespace and combining marks included, is a [`Fallback`] to the prompt.
//!
//! Invariant: checked bytes == written bytes. [`parse_for`] never rewrites, it
//! borrows slices of its input, and every accepted text is a fixed point of
//! [`validate`](super::command::validate). The decision is pure: it reads no
//! environment, and the parser allocates nothing.

use std::ops::Range;

mod specs;
#[cfg(test)]
use specs::BASE;
use specs::{SHELL_SPECS, SPECS, Spec, Tier, Value};

use super::command::{MAX_COMMAND_BYTES, is_invisible};
use super::paths::Want;
use crate::core::ai::sanitize::is_format;

/// The most words (the verb included) in a runnable command.
pub const MAX_WORDS: usize = 8;

/// Bit set in [`CLASS`] for a byte allowed in an unquoted word.
const WORD: u8 = 1;
/// Bit set in [`CLASS`] for a byte allowed inside single or double quotes.
const QUOTED: u8 = 2;

/// Classifies the ASCII bytes. Non-ASCII bytes never index it: they start a
/// UTF-8 decode that accepts only Latin letters, so no mark, joiner, filler,
/// other script or symbol can reach a shell.
const CLASS: [u8; 128] = {
    let mut table = [0; 128];
    let mut b = 0;
    while b < 128 {
        let c = b as u8;
        if c.is_ascii_alphanumeric()
            || matches!(c, b'.' | b'_' | b'/' | b'@' | b'%' | b'+')
            || matches!(c, b':' | b',' | b'=' | b'~' | b'-')
        {
            table[b] |= WORD | QUOTED;
        }
        // The space is the only extra byte a quote holds: a quoted word is
        // inert text, even inside an open quote, `$(` or heredoc.
        if c == b' ' {
            table[b] |= QUOTED;
        }
        b += 1;
    }
    table
};

/// Whether every byte of `word` is one a shell passes through as it is in an
/// unquoted word: the grammar's own set, without `~`.
pub(super) fn is_plain_word(word: &str) -> bool {
    let plain = |b: u8| b < 0x80 && CLASS[usize::from(b)] & WORD != 0 && b != b'~';
    !word.is_empty() && word.bytes().all(plain)
}

/// The verbs of the safe list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    Cd,
    Pwd,
    Ls,
    Tree,
    Grep,
    Rg,
    Find,
    Cat,
    Head,
    Tail,
    Wc,
    /// `git status`, `git --no-pager log -n N`, `git --no-pager diff --stat`.
    GitStatus,
    GitLog,
    GitDiff,
    /// `<program> --version`.
    Version,
}

/// What a word of an accepted command is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Verb,
    Flag,
    /// The word after a valued flag.
    Value,
    Pattern,
    Path,
    /// A revision or a range of them.
    Rev,
}

/// Why a command is not run directly: the byte span of the offending token
/// and a short reason. The reason never carries the text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Fallback {
    pub at: Range<usize>,
    pub why: &'static str,
}

/// A command that passed the grammar: the exact text to show and to write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SafeCommand<'a> {
    text: &'a str,
    verb: Verb,
    /// Every word; a quoted one is held without its quotes.
    words: [&'a str; MAX_WORDS],
    roles: [Role; MAX_WORDS],
    len: usize,
    /// It reads the output of the command before it in a pipe.
    stdin: bool,
}

impl<'a> SafeCommand<'a> {
    pub fn as_str(&self) -> &'a str {
        self.text
    }

    pub fn verb(&self) -> Verb {
        self.verb
    }

    /// Only grep reads `-r` (walk the folders): other verbs give the letter
    /// another meaning (`ls -r` reverses, `jq -r` prints raw), and rg always
    /// walks.
    fn recursive(&self) -> bool {
        self.words[0] == "grep"
            && (1..self.len).any(|k| {
                self.roles[k] == Role::Flag
                    && !self.words[k].starts_with("--")
                    && self.words[k].contains('r')
            })
    }

    /// The flags the grammar took as flags, so never a word of a quote.
    pub fn flags(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        let (roles, words) = (self.roles, self.words);
        (0..self.len)
            .filter(move |&k| roles[k] == Role::Flag)
            .map(move |k| words[k])
    }

    /// What each revision names, `HEAD` apart: only a ref may be one.
    pub fn rev_names(&self) -> impl Iterator<Item = &'a str> + use<'a> {
        let (roles, words) = (self.roles, self.words);
        (0..self.len)
            .filter(move |&k| roles[k] == Role::Rev)
            .flat_map(move |k| words[k].split(".."))
            .filter_map(|end| end.trim_start_matches('.').split(['^', '~']).next())
            .filter(|name| !name.is_empty() && *name != "HEAD")
    }

    /// Every path the command touches and how: the shell's cwd first (every
    /// verb but `cd` resolves against it), then the path arguments, or `~`
    /// for a bare `cd`. The pattern of a search and the values of flags are
    /// no paths.
    pub fn targets(&self) -> impl Iterator<Item = Target<'a>> + use<'a> {
        let (roles, words) = (self.roles, self.words);
        let paths = (0..self.len).filter(move |&k| roles[k] == Role::Path);
        let none = paths.clone().next().is_none();
        let recursive = self.recursive();
        // What the arguments are for: names only, or the text of files. find
        // walks too: it lists the names below what it is given.
        let (want, searched) = match self.verb {
            Verb::Cd | Verb::Pwd | Verb::Ls | Verb::Version => (Want::Existing, false),
            Verb::Find => (Want::Existing, true),
            Verb::Tree
            | Verb::Cat
            | Verb::Head
            | Verb::Tail
            | Verb::Wc
            | Verb::GitStatus
            | Verb::GitLog
            | Verb::GitDiff => (Want::Home, false),
            Verb::Grep => (Want::Home, recursive),
            Verb::Rg => (Want::Home, true),
        };
        // The pane's directory: what a command with no path acts on. `pwd`
        // reads no file and goes nowhere, so it runs wherever the pane is.
        let acts = none && self.verb != Verb::Pwd && !self.stdin;
        let cwd = match (self.verb, none) {
            (Verb::Cd, true) => Some(Target::new("~", want, true, false)),
            (Verb::Cd, false) => None,
            (Verb::Tree, _) => Some(Target::new(".", want, none, false)),
            _ if acts => Some(Target::new(".", want, true, none && searched)),
            _ => Some(Target::new(".", Want::Existing, false, false)),
        };
        cwd.into_iter()
            .chain(paths.map(move |k| Target::new(words[k], want, true, searched)))
    }
}

/// One path a [`SafeCommand`] touches.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Target<'a> {
    /// As written, without quotes.
    pub input: &'a str,
    pub want: Want,
    /// The command acts on it: it must stay in the chat's root.
    pub confined: bool,
    /// A folder is walked: a search reads the files below it, `find` lists
    /// their names.
    pub searched: bool,
}

impl<'a> Target<'a> {
    fn new(input: &'a str, want: Want, confined: bool, searched: bool) -> Self {
        Self {
            input,
            want,
            confined,
            searched,
        }
    }
}

/// Decides whether `text` may run without a prompt on a cloud engine (every
/// tier). Tests only: a production caller says what the engine is with
/// [`parse_for`], so none accepts a command of a tier the engine may not run.
#[cfg(test)]
pub fn parse(text: &str) -> Result<SafeCommand<'_>, Fallback> {
    parse_for(text, false)
}

/// Decides in one pass whether `text` may run without a prompt on an engine
/// that is `local` or not: a local engine runs only the `Tier::Base`
/// entries, and every other command is a [`Fallback`].
pub fn parse_for(text: &str, local: bool) -> Result<SafeCommand<'_>, Fallback> {
    parse_in(text, &SPECS, local, false)
}

/// One command of a line of `run_shell`: the table of every engine and the
/// rows of its own. `piped` is one that reads the command before it, which
/// needs no path.
pub fn parse_shell(text: &str, piped: bool) -> Result<SafeCommand<'_>, Fallback> {
    let mut all = [&SPECS[..], &SHELL_SPECS].concat();
    if piped {
        for spec in &mut all {
            spec.paths.start = 0;
        }
    }
    let mut safe = parse_in(text, &all, false, true)?;
    // The others read the disk whatever is piped into them, `grep -r` too.
    let filter = matches!(
        safe.verb,
        Verb::Cat | Verb::Head | Verb::Tail | Verb::Wc | Verb::Grep | Verb::Rg
    );
    safe.stdin = piped && filter && !safe.recursive();
    Ok(safe)
}

/// `shell` is a line of `run_shell`, which also takes the characters of a
/// revision and a `|` in a quoted filter: bash does nothing with them there.
fn parse_in<'a>(
    text: &'a str,
    specs: &[Spec],
    local: bool,
    shell: bool,
) -> Result<SafeCommand<'a>, Fallback> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_COMMAND_BYTES {
        return Err(fallback(MAX_COMMAND_BYTES..bytes.len(), "command too long"));
    }
    let mut words = [""; MAX_WORDS];
    let (mut len, mut i) = (0, 0);
    // Bit `k` is set when word `k` was quoted.
    let mut quotes = 0u8;
    loop {
        let start = i;
        match bytes.get(i) {
            None if i == 0 => return Err(fallback(0..0, "empty command")),
            None => return Err(fallback(i - 1..i, "trailing space")),
            Some(b' ') => return Err(fallback(i..i + 1, "extra space")),
            _ => {}
        }
        let quote = if matches!(bytes[i], b'\'' | b'"') {
            bytes[i]
        } else {
            0
        };
        let quoted = quote != 0;
        if len == MAX_WORDS || (quoted && len == 0) {
            let why = if len == MAX_WORDS {
                "too many words"
            } else {
                "the command is quoted"
            };
            return Err(fallback(i..token_end(bytes, i), why));
        }
        i += usize::from(quoted);
        while let Some(&c) = bytes.get(i) {
            if c == if quoted { quote } else { b' ' } {
                break;
            }
            // Judged whole below, or inert inside single quotes.
            let inert = shell
                && (c == b'^' && !quoted && words[0] == "git"
                    || c == b'|' && quote == b'\'' && words[0] == "jq");
            if inert {
                i += 1;
                continue;
            }
            i += step(text, i, quoted)
                .map_err(|why| fallback(start..token_end(bytes, start), why))?;
        }
        words[len] = &text[start + usize::from(quoted)..i];
        let why = if quoted {
            let closed = bytes.get(i) == Some(&quote);
            i += 1;
            check_quoted(words[len], closed).or_else(|| {
                let after = bytes.get(i).filter(|&&c| c != b' ');
                after.map(|_| "text after a quote")
            })
        } else {
            let word = words[len];
            let marked = word.contains('^') || word.get(1..).is_some_and(|w| w.contains('~'));
            match shell && marked && words[0] == "git" {
                true if is_rev(word) => None,
                true => Some("not a revision"),
                false => check_word(word),
            }
        };
        if let Some(why) = why {
            let end = if quoted {
                token_end(bytes, start)
            } else {
                i.min(bytes.len())
            };
            return Err(fallback(start..end, why));
        }
        quotes |= u8::from(quoted) << len;
        len += 1;
        if i >= bytes.len() {
            return finish(text, words, len, (specs, local, quotes));
        }
        i += 1;
    }
}

/// The reason of a first word that is not the head of any entry.
pub const NOT_SAFE: &str = "not a safe command";

/// Whether `program` heads at least one row of the run list, so a command of
/// it that the grammar refuses is off the list, not the whole program.
pub fn has_rows(program: &str) -> bool {
    SPECS
        .iter()
        .any(|spec| spec.name.split(' ').next() == Some(program))
}

/// The reason of a quoted word that would complete the head of a command: the
/// quotes are stripped, so `git "status"` would otherwise read as `git status`.
pub const QUOTED_HEAD: &str = "a quoted word cannot be part of a command's head";

/// The reason of a command that lacks every flag its entry requires.
pub const NEEDS_ONE: &str = "a required flag is missing";

/// The reason of a command that only a cloud engine runs without a prompt.
pub const LOCAL_ASKS: &str = "not run alone on a local engine";

/// How many leading words of `words` are the head of `spec`; `None` when they
/// are not all there.
fn head_words(spec: &Spec, words: &[&str]) -> Option<usize> {
    let mut n = 0;
    for head in spec.name.split(' ') {
        (words.get(n) == Some(&head)).then_some(())?;
        n += 1;
    }
    Some(n)
}

fn fallback(at: Range<usize>, why: &'static str) -> Fallback {
    Fallback { at, why }
}

/// The end of the token that starts at `from`: a quoted word through its
/// closing quote and any text stuck to it, else up to the next ASCII space,
/// or the end of the text.
fn token_end(bytes: &[u8], from: usize) -> usize {
    let quote = bytes[from];
    let skip = usize::from(matches!(quote, b'\'' | b'"'));
    let mut at = from + skip;
    if skip == 1 {
        match bytes[at..].iter().position(|&b| b == quote) {
            Some(n) => at += n + 1,
            None => return bytes.len(),
        }
    }
    bytes[at..]
        .iter()
        .position(|&b| b == b' ')
        .map_or(bytes.len(), |n| at + n)
}

/// The byte length of the character at `i` if it may be part of a word.
fn step(text: &str, i: usize, quoted: bool) -> Result<usize, &'static str> {
    let c = text.as_bytes()[i];
    if c < 0x80 {
        let allowed = CLASS[usize::from(c)] & if quoted { QUOTED } else { WORD } != 0;
        return if allowed { Ok(1) } else { Err(why_ascii(c)) };
    }
    let ch = text[i..].chars().next().ok_or("character not allowed")?;
    if ('\u{c0}'..='\u{24f}').contains(&ch) && ch != '\u{d7}' && ch != '\u{f7}' {
        return Ok(ch.len_utf8());
    }
    Err(if ch.is_control() {
        "control character"
    } else if is_format(ch) || is_invisible(ch) {
        "invisible or non-ASCII space character"
    } else {
        "character not allowed"
    })
}

fn why_ascii(c: u8) -> &'static str {
    match c {
        0..=0x1f | 0x7f => "control character",
        b'"' => "double quote",
        b'\'' => "quote inside a word",
        b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')' | b'{' | b'}' | b'$' | b'`' | b'\\'
        | b'!' | b'*' | b'?' | b'[' | b']' | b'#' => "shell metacharacter",
        _ => "character not allowed",
    }
}

/// Word rules that look at the whole unquoted word.
fn check_word(word: &str) -> Option<&'static str> {
    match word.as_bytes()[0] {
        b'=' | b'+' | b'%' => Some("word starts with a shell-special character"),
        b'~' if word != "~" && !word.starts_with("~/") => Some("~user is not supported"),
        _ if word.bytes().skip(1).any(|b| b == b'~') => Some("~ only starts a word"),
        b'-' if word == "-" || word == "--" => Some("a bare dash is not a path"),
        _ => None,
    }
}

/// Rules for the content of a quoted word; `closed` says the closing
/// quote was found.
fn check_quoted(content: &str, closed: bool) -> Option<&'static str> {
    match content.as_bytes().first() {
        _ if !closed => Some("unterminated quote"),
        None => Some("empty quoted word"),
        Some(b'~') => Some("quoted word starts with ~"),
        Some(b'-') => Some("quoted word starts with a dash"),
        _ => None,
    }
}

/// Checks the verb, its flags and their values, the pattern and the number
/// of paths.
fn finish<'a>(
    text: &'a str,
    words: [&'a str; MAX_WORDS],
    len: usize,
    (specs, local, quotes): (&[Spec], bool, u8),
) -> Result<SafeCommand<'a>, Fallback> {
    let at = |w: &str| {
        let start = w.as_ptr() as usize - text.as_ptr() as usize;
        start..start + w.len()
    };
    let mut roles = [Role::Verb; MAX_WORDS];
    // The longest head wins: `git status` over `git`.
    let found = (specs.iter())
        .filter_map(|spec| Some((spec, head_words(spec, &words[..len])?)))
        .max_by_key(|&(_, n)| n);
    let Some((spec, heads)) = found else {
        let why = if words[0].contains('=') {
            "environment assignment"
        } else {
            NOT_SAFE
        };
        return Err(fallback(at(words[0]), why));
    };
    if let Some(k) = (1..heads).find(|k| (quotes >> k) & 1 == 1) {
        return Err(fallback(at(words[k]), QUOTED_HEAD));
    }
    if local && spec.tier != Tier::Base {
        return Err(fallback(at(words[0]), LOCAL_ASKS));
    }
    let mut k = heads;
    let (mut paths, mut pattern) = (0, false);
    while k < len {
        let word = words[k];
        roles[k] = Role::Flag;
        k += 1;
        if let Some(&(_, value)) = spec.valued.iter().find(|(flag, _)| *flag == word) {
            let next = words[..len].get(k).copied();
            if let Some(why) = bad_value(value, next) {
                return Err(fallback(at(word), why));
            }
            roles[k] = Role::Value;
            k += 1;
        } else if word.starts_with("--") {
            if !spec.long.contains(&word) {
                return Err(fallback(at(word), "flag not allowed"));
            }
        } else if let Some(flags) = word.strip_prefix('-') {
            // A lone `-` is stdin for grep and rg, never an empty bundle of
            // flags (`check_word` refuses it first; this keeps it refused).
            if flags.is_empty() {
                return Err(fallback(at(word), "a bare dash is not a path"));
            }
            let count = spec.count && flags.bytes().all(|b| b.is_ascii_digit());
            if count && flags.len() > 4 {
                return Err(fallback(at(word), "the flag needs a number"));
            }
            if !count && !flags.bytes().all(|b| spec.flags.contains(&b)) {
                return Err(fallback(at(word), "flag not allowed"));
            }
        } else if spec.revs && is_rev(word) {
            roles[k - 1] = Role::Rev;
        } else if spec.pattern && !pattern {
            roles[k - 1] = Role::Pattern;
            pattern = true;
        } else {
            roles[k - 1] = Role::Path;
            paths += 1;
        }
    }
    let given = |flag: &&str| words[heads..len].contains(flag);
    if !spec.needs_one_of.is_empty() && !spec.needs_one_of.iter().any(given) {
        return Err(fallback(at(words[0]), NEEDS_ONE));
    }
    match paths {
        _ if spec.pattern && !pattern => Err(fallback(at(words[0]), "missing argument")),
        n if n < spec.paths.start => Err(fallback(at(words[0]), "missing argument")),
        n if !spec.paths.contains(&n) => Err(fallback(at(words[0]), "too many arguments")),
        _ => Ok(SafeCommand {
            text,
            verb: spec.verb,
            words,
            roles,
            len,
            stdin: false,
        }),
    }
}

/// A revision or a range of two that cannot be taken for a path or for shell
/// syntax: `HEAD`, a commit's id, or a name with `..`, `^` or `~` after it.
fn is_rev(word: &str) -> bool {
    let marked = word.contains("..") || word.contains(['^', '~']);
    let (ends, range) = match word.split_once("...") {
        Some((from, to)) => (vec![from, to], true),
        None => match word.split_once("..") {
            Some((from, to)) => (vec![from, to], true),
            None => (vec![word], false),
        },
    };
    ends.iter().all(|end| {
        let mut parts = end.split(['^', '~']);
        let name = parts.next().unwrap_or_default();
        let id = (4..=40).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_hexdigit());
        // After each mark, a count or nothing.
        let counts = parts.all(|n| n.bytes().all(|b| b.is_ascii_digit()));
        let plain = |b: u8| b.is_ascii_alphanumeric() || b"_./-".contains(&b);
        let named = !name.starts_with(['-', '.', '/'])
            && !name.ends_with(['.', '/'])
            && !name.contains("..")
            && !name.is_empty()
            && name.bytes().all(plain);
        named && counts && (name == "HEAD" || id || range || marked)
    })
}

/// Why the word after a valued flag is not what it takes; `None` when it is.
/// A value never starts with a dash, so no flag hides behind one.
fn bad_value(value: Value, next: Option<&str>) -> Option<&'static str> {
    let digits =
        |n: &str, most| (1..=most).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
    let next = next.unwrap_or("");
    match value {
        Value::Depth if !digits(next, 2) => Some("-L needs a depth of 1 or 2 digits"),
        Value::Number if !digits(next, 3) => Some("the flag needs a number"),
        Value::Lines if !digits(next, 4) => Some("the flag needs a number"),
        Value::Name if next.is_empty() || next.starts_with('-') => Some("the flag needs a value"),
        Value::Kind if !matches!(next, "f" | "d" | "l") => Some("-type needs f, d or l"),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
