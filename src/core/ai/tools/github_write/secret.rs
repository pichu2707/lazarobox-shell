//! What of a text looks like a secret, before it goes to GitHub. It starts
//! from the detector that guards the project memory and adds the forms a
//! person writes in Markdown. Two answers: a text with a secret is refused,
//! and one that may hold one asks with a warning. No detector finds every
//! secret: the user reads the whole text anyway.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use super::decoded;
use crate::core::ai::{memory::redact, tools::diff::visible_only};

/// What was found.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Found {
    Nothing,
    /// It may be one: the question warns.
    Maybe,
    /// It is one, of this kind: refused.
    Secret(&'static str),
}

const VALUE: &str = "the value of a password, token or key";
const IN_URL: &str = "a password in a URL";

/// Judges `text` as it is and as a reader or GitHub would see it: with its
/// entities decoded and nothing hidden left to split a token.
pub fn find(text: &str) -> Found {
    let plain = visible_only(&decoded(text)).replace("\\_", "_");
    // "`password =` alone": the code ends there, and a plain word after it is
    // no value for sure. The mark keeps it a doubt.
    static ENDS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)=`([ \t]+[a-z]+(?:[\s.,;:)]|$))").expect("valid"));
    let bare = ENDS.replace_all(&plain, "=%%$1");
    let bare: String = bare.replace("__", "").replace(['*', '`'], "");
    let known = [text, &plain, &bare].into_iter().find_map(known);
    known.map_or_else(
        || {
            let found = [forms(&bare), keys(&bare), tables(&bare), urls(&plain)];
            found.into_iter().max().unwrap_or(Found::Nothing)
        },
        Found::Secret,
    )
}

/// A pattern whose `\b` is an edge of ASCII words: a token may follow a letter
/// of another script.
fn shape(pattern: &str) -> Regex {
    Regex::new(&pattern.replace(r"\b", r"(?-u:\b)")).expect("valid")
}

/// Shapes that are a secret whatever is around them.
fn known(text: &str) -> Option<&'static str> {
    static SHAPES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
        [
            (r"\bGOCSPX-[\w-]{12,}", "a Google client secret"),
            (r"\bya29\.[\w.-]{12,}", "a Google access token"),
            (r"\bSG\.[\w-]{8,}\.[\w-]{8,}", "a SendGrid key"),
            (r"\bshp(?:at|ca|pa|ss)_\w{12,}", "a Shopify token"),
            (r"\bdo[opr]_v1_\w{12,}", "a DigitalOcean token"),
            (r"\bpypi-\w{16,}", "a PyPI token"),
            (r"\bxapp-[\w-]{12,}", "a Slack token"),
            (r"\bAGE-SECRET-KEY-[\w-]{12,}", "an age key"),
            (
                r"\bhooks\.slack\.com/(?:services|workflows|triggers)/[\w/-]{12,}",
                "a Slack webhook",
            ),
            (
                r"\bdiscord(?:app)?\.com/api/(?:v\d+/)?webhooks/\d+/[\w-]{12,}",
                "a Discord webhook",
            ),
            (r"\b(?:bot)?\d{8,10}:[\w-]{30,}", "a Telegram bot token"),
            (r"\b(?:Account|SharedAccess)Key=[\w+/]{12,}", "an Azure key"),
            (r"(?i)\bmachine\s+\S+\s+login\s+\S+\s+password\s+\S+", VALUE),
        ]
        .map(|(pattern, kind)| (shape(pattern), kind))
        .into()
    });
    let shaped = SHAPES.iter().find(|(shape, _)| shape.is_match(text));
    shaped.map(|(_, kind)| *kind).or_else(|| {
        (redact::spans(text).into_iter())
            .find(|&span| !worded(text, span))
            .map(|(start, end)| kind_of(&text[..start], &text[start..end]))
    })
}

/// Whether what the shared detector took for the value of a name is no sure
/// secret: plain words (`password: must be long`), a number, a place for a
/// value (`token: ${{ secrets.X }}`), a call or a piece of code. Such a value
/// still warns ([`forms`]) unless it is [`harmless`].
fn worded(text: &str, (start, end): (usize, usize)) -> bool {
    let value = &text[start..end];
    // The shape of a service stays a secret inside `{...}` or a call too.
    let service = |&(from, to): &(usize, usize)| kind_of(&value[..from], &value[from..to]) != VALUE;
    if kind_of(&text[..start], value) != VALUE || redact::spans(value).iter().any(service) {
        return false;
    }
    let value = value.trim_end_matches(TRAILS);
    let word = |s: &str| !s.is_empty() && s.chars().skip(1).all(|c| c.is_ascii_lowercase());
    let next = text[end..].strip_prefix(' ').unwrap_or("");
    let more = next.starts_with(|c: char| c.is_alphabetic());
    let before = text[..start].trim_end();
    let scheme = !before.ends_with([':', '=', '"', '\'']);
    // A value in a sentence (`... in the fixture`): too short to be the one of a service.
    let short = counts(before) && value.len() < 8 && more;
    harmless(text, (start, end))
        || value.bytes().all(|b| b.is_ascii_digit())
        || !value.contains(char::is_alphanumeric)
        || value.starts_with(OPENERS)
        || call(value)
        || short
        || (word(value) && value.starts_with(|c: char| c.is_alphabetic()) && (more || scheme))
}

/// What may follow a value and is not part of it.
const TRAILS: [char; 8] = ['.', ',', ';', ':', ')', '`', '"', '\''];
/// How a variable or a piece of code starts, and also some passwords.
const OPENERS: [char; 5] = ['<', '$', '{', '%', '['];

/// `lexer.next_token()?`, `bcrypt.hash(password`: the value is computed.
fn call(value: &str) -> bool {
    static CALL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?:[A-Za-z_]\w*(?:\.|::))*[a-z_]+!?\(").expect("valid"));
    CALL.is_match(value)
}

/// Whether `before` ends with a name that also counts (`tokens: 1200`).
fn counts(before: &str) -> bool {
    let name = before.trim_end_matches([' ', '\t', ':', '=', '"', '\'']);
    let name = name.to_ascii_lowercase();
    name.ends_with("token") || name.ends_with("tokens")
}

/// A value that says nothing: a whole placeholder, the word of a type, or a
/// small count.
fn harmless(text: &str, (start, end): (usize, usize)) -> bool {
    let value = text[start..end].trim_end_matches(TRAILS);
    let count = value.len() < 8 && value.bytes().all(|b| b.is_ascii_digit());
    placeholder(&text[start..]) || plain(value) || (count && counts(text[..start].trim_end()))
}

/// The word of a type or a schema.
fn plain(value: &str) -> bool {
    const TYPES: [&str; 12] = [
        "string", "str", "text", "bytes", "bool", "number", "required", "optional", "true",
        "false", "none", "null",
    ];
    TYPES.contains(&value.to_ascii_lowercase().as_str())
}

/// Whether `rest` starts with a whole placeholder and nothing glued to it:
/// `<...>`, `${...}`, `{{...}}`, a row of stars or dots, or our own mask.
fn placeholder(rest: &str) -> bool {
    static WHOLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"^(?:<[^<>\n]+>|\$?\{\{[\w. -]+\}\}|\$\{[\w.-]+\}|\[REDACTED\])(?:[\s"'’”`|,;:.)\]]|$)|^[*.…•]+(?:[\s"'’”`|,;:)\]]|$)"#,
        )
        .expect("valid")
    });
    WHOLE.is_match(rest)
}

/// The words that name a secret in a sentence or in a table.
const NAMES: &str = r"(?:password|passwd|passphrase|pwd|pass|contrase[ñÑ]a|clave|secret|token|api[ _-]?key|access[ _-]?key|credential)s?";

/// `the password is X`, `password X`, `password -> X`, and what the shared
/// detector took for a value but reads as words.
fn forms(text: &str) -> Found {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        shape(&format!(
            r#"(?i)\b({NAMES})\b[ \t]*(is\b|was\b|es\b|=>|->|→|[:=–—-])?[ \t]*(["'“‘])?"#
        ))
    });
    let mut spans = redact::spans(text).into_iter();
    let doubt = spans.any(|span| !harmless(text, span));
    let judged = NAMED.captures_iter(text).map(|c| {
        let rest = &text[c.get(0).map_or(0, |m| m.end())..];
        let value = first_word(rest);
        let linked = c.get(2).is_some() && !placeholder(rest);
        // `the password is "x"`: words, but quoted as a value.
        let quoted = c.get(3).is_some() && value.len() >= 6;
        let digits = value.trim_end_matches(TRAILS);
        let number = digits.len() >= 6
            && digits.bytes().all(|b| b.is_ascii_digit())
            && !c.get(1).is_some_and(|name| counts(name.as_str()));
        strength(rest).max(match linked && (quoted || number || loud(value)) {
            true => Found::Maybe,
            false => Found::Nothing,
        })
    });
    let start = if doubt { Found::Maybe } else { Found::Nothing };
    judged.fold(start, Found::max)
}

fn first_word(text: &str) -> &str {
    let stop = |c: char| c.is_whitespace() || "\"'”’|,;".contains(c);
    &text[..text.find(stop).unwrap_or(text.len())]
}

/// A word all in capitals, long enough to be a value: `AAAAZZZZ`.
fn loud(word: &str) -> bool {
    let word = word.trim_end_matches(TRAILS);
    let capital = |b: u8| b.is_ascii_uppercase() || b.is_ascii_digit();
    word.len() >= 8 && word.bytes().all(capital) && !plain(word)
}

/// How much the word `rest` starts with, beside the name of a secret, looks
/// like its value. Names of
/// algorithms, versions, paths and calls are words of ordinary prose.
fn strength(rest: &str) -> Found {
    let word = first_word(rest).trim_end_matches(TRAILS);
    let has = |f: fn(char) -> bool| word.chars().any(f);
    let digits = word.chars().filter(char::is_ascii_digit).count();
    let symbol = has(|c| "!@#$%^&*~+=?".contains(c));
    let (lower, upper) = (has(|c| c.is_lowercase()), has(|c| c.is_uppercase()));
    if placeholder(rest) || word.contains(['/', '(', '.', '\\']) || !(lower || upper) {
        return Found::Nothing;
    }
    let low = word.to_ascii_lowercase();
    const ALGORITHMS: [&str; 9] = [
        "sha", "hmac", "pbkdf", "bcrypt", "argon", "oauth", "base64", "aes", "utf",
    ];
    let prose = ALGORITHMS.iter().any(|a| low.contains(a));
    let dash = word.contains('-');
    let strong = (digits >= 1 && symbol && word.len() >= 8)
        || (digits >= 2 && lower && upper && !dash && word.len() >= 10)
        || (digits >= 4 && !dash && word.len() >= 14);
    if strong && !prose {
        Found::Secret(VALUE)
    } else if (digits >= 1 || symbol) && !dash && !prose && word.len() >= 6 {
        Found::Maybe
    } else {
        Found::Nothing
    }
}

/// `KEY=x`, `AUTH=x` and `signingKey: x`: names that also hold plain values,
/// so only one that looks random counts.
fn keys(text: &str) -> Found {
    static KEYS: LazyLock<Regex> = LazyLock::new(|| {
        shape(
            r#"\b(?:(?:[A-Z0-9]+_)*(?:KEY|AUTH|PASS|PWD)|[a-z][A-Za-z0-9]*(?:Key|Auth|Pass|Pwd))["']?\s*[:=]\s*["']?([\w+/=-]{8,})"#,
        )
    });
    let judge = |c: Captures| {
        let value = c.get(1).map_or("", |m| m.as_str());
        let digits = value.bytes().filter(u8::is_ascii_digit).count();
        let letters = value.bytes().any(|b| b.is_ascii_alphabetic());
        let mixed = value.bytes().any(|b| b.is_ascii_lowercase())
            && value.bytes().any(|b| b.is_ascii_uppercase());
        let joined = value.contains(['-', '_', '/']) && !mixed;
        if value.starts_with('/') || !letters || joined {
            Found::Nothing
        } else if value.len() >= 16 && digits >= 2 {
            Found::Secret(VALUE)
        } else if digits >= 1 || value.len() >= 16 || loud(value) {
            Found::Maybe
        } else {
            Found::Nothing
        }
    };
    KEYS.captures_iter(text)
        .map(judge)
        .max()
        .unwrap_or(Found::Nothing)
}

/// A Markdown table: the value beside the name, or under it.
fn tables(text: &str) -> Found {
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"(?i)^(?:[\w-]+[ _-])?({NAMES})$")).expect("valid"));
    let cells = |line: &str| -> Vec<String> {
        let line = line.trim().trim_matches('|');
        line.split('|').map(|c| c.trim().to_owned()).collect()
    };
    let rule =
        |line: &str| line.contains('-') && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '));
    let mut found = Found::Nothing;
    let mut under: Vec<(usize, bool)> = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if !line.contains('|') {
            under.clear();
            continue;
        }
        let cells = cells(line);
        // Only the name of a password makes a short mix of letters and digits
        // one: a `token` column also counts words.
        let named = cells.iter().enumerate().filter_map(|(i, cell)| {
            let name = NAME.captures(cell)?.get(1)?.as_str().to_lowercase();
            Some((i, name.contains("pass") || name.starts_with(['p', 'c'])))
        });
        let named: Vec<(usize, bool)> = named.collect();
        if lines.peek().is_some_and(|next| rule(next)) {
            under = named;
            continue;
        }
        let beside = named.iter().map(|(i, password)| (i + 1, *password));
        for (i, password) in under.iter().copied().chain(beside) {
            let Some(cell) = cells.get(i) else { continue };
            let word = strength(cell);
            let short = password && word == Found::Maybe && !cell.contains(' ');
            let word = if short { Found::Secret(VALUE) } else { word };
            let loud = loud(cell).then_some(Found::Maybe);
            found = found.max(word).max(loud.unwrap_or(Found::Nothing));
        }
    }
    found
}

/// `https://X@host`: a user name is ordinary, a token is not. A password with
/// a slash in it is no valid URL, and people write it.
fn urls(text: &str) -> Found {
    static USER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"\w://([^\s/?#@"'<>\[\]\\:]+)@"#).expect("valid"));
    let judge = |c: Captures| {
        let user = c.get(1).map_or("", |m| m.as_str());
        let digit = user.bytes().any(|b| b.is_ascii_digit());
        match user.len() {
            20.. if !user.contains('.') => Found::Secret(IN_URL),
            8.. if digit => Found::Maybe,
            _ => Found::Nothing,
        }
    };
    static SLASHED: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"\w://[^\s/?\#@:"'<>]*:([^\s/@"'<>]*)/[^\s@"'<>]*@"#).expect("valid")
    });
    // `h:8080/a@b` has a port there.
    let slashed = SLASHED.captures_iter(text).any(|c| {
        let first = c.get(1).map_or("", |m| m.as_str());
        !first.bytes().all(|b| b.is_ascii_digit())
    });
    let slashed = [Found::Nothing, Found::Maybe][usize::from(slashed)];
    USER.captures_iter(text)
        .map(judge)
        .chain([slashed])
        .max()
        .unwrap_or(Found::Nothing)
}

fn kind_of(before: &str, secret: &str) -> &'static str {
    const KINDS: [(&str, &str); 21] = [
        ("-----BEGIN ", "a private key or certificate"),
        ("<private>", "a <private> block"),
        ("ghp_", "a GitHub token"),
        ("gho_", "a GitHub token"),
        ("ghs_", "a GitHub token"),
        ("ghu_", "a GitHub token"),
        ("ghr_", "a GitHub token"),
        ("github_pat_", "a GitHub token"),
        ("glpat-", "a GitLab token"),
        ("xox", "a Slack token"),
        ("npm_", "an npm token"),
        ("hf_", "a Hugging Face token"),
        ("AKIA", "an AWS access key"),
        ("ASIA", "an AWS access key"),
        ("AIza", "a Google API key"),
        ("whsec_", "a Stripe key"),
        ("sk_", "a Stripe key"),
        ("rk_", "a Stripe key"),
        ("sk-", "an API key"),
        ("eyJ", "a JSON web token"),
        ("<PRIVATE>", "a <private> block"),
    ];
    if before.ends_with("://") {
        return IN_URL;
    }
    KINDS
        .iter()
        .find(|(prefix, _)| secret.starts_with(prefix))
        .map_or(VALUE, |(_, kind)| kind)
}
