//! The writes to GitHub (#543), pure: the validated call, what is told about
//! its text before the user answers, the fixed `gh` argument vector and the
//! link it answers with. No IO.
//!
//! Anyone can write an issue, and the model that reads one also reads the
//! user's files: a write is a way out for them. The defence is that the user
//! reads the whole text, so nothing here cuts, cleans or masks it. A text
//! that does not fit, or that holds a secret, is refused.

use std::{borrow::Cow, fmt, sync::LazyLock};

use regex::{Captures, Regex};
use serde_json::Value;

use super::{
    ToolError,
    content::is_hidden,
    github::Slug,
    registry::{ArgDef, ArgKind, ArgValue, Parsed},
};
use secret::Found;

#[cfg(test)]
pub(crate) mod fakes;
pub mod secret;
#[cfg(test)]
mod tests;

/// The most bytes of a body: well under GitHub's 65,536 characters, and still
/// a text a person can read before saying yes.
pub const BODY_MAX: usize = 16 * 1024;

pub const COMMENT_DESCRIPTION: &str = "Comment on one issue or pull request of this folder's GitHub repository (its origin remote), as the user. The user reads the whole text and must accept with y, every time. number is the issue or pull request, body the exact Markdown text, at most 16384 bytes. The repository cannot be chosen. A body with a secret in it is refused. If the result says it may have been sent, do not call this again: tell the user to check.";

/// A bound above [`BODY_MAX`], so a long body gets the message that names it.
const TEXT: ArgKind = ArgKind::Str { max: 256 * 1024 };

pub const COMMENT_ARGS: &[ArgDef] = &[
    ArgDef {
        name: "number",
        kind: ArgKind::Int {
            min: 1,
            max: u32::MAX as i64,
        },
        required: true,
        gate: None,
    },
    ArgDef {
        name: "body",
        kind: TEXT,
        required: true,
        gate: None,
    },
];

/// A write the model asks for. The texts are kept byte for byte.
#[derive(Clone, PartialEq, Eq)]
pub enum GhWrite {
    /// A comment on the issue or the pull request `number`.
    Comment { number: u32, body: String },
}

impl fmt::Debug for GhWrite {
    /// Lengths only: the text never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Comment { number, body } => f
                .debug_struct("Comment")
                .field("number", number)
                .field("body_len", &body.len())
                .finish(),
        }
    }
}

impl GhWrite {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Comment { .. } => "gh_issue_comment",
        }
    }

    /// What the call row shows: never the text.
    pub fn argument(&self) -> String {
        match self {
            Self::Comment { number, .. } => format!("#{number}"),
        }
    }

    /// The write in a few words: the head of its question.
    pub fn what(&self) -> String {
        match self {
            Self::Comment { number, .. } => format!("comment on #{number}"),
        }
    }

    pub fn body(&self) -> &str {
        match self {
            Self::Comment { body, .. } => body,
        }
    }

    pub fn map_text(self, f: &mut dyn FnMut(String) -> String) -> Self {
        match self {
            Self::Comment { number, body } => Self::Comment {
                number,
                body: f(body),
            },
        }
    }

    /// The `gh` arguments of the write to `slug`. The body goes on stdin, so
    /// no text of the model is ever an argument that could be an option.
    pub fn argv(&self, slug: &Slug) -> Vec<String> {
        let repo = format!("github.com/{slug}");
        match self {
            Self::Comment { number, .. } => [
                "issue",
                "comment",
                &number.to_string(),
                "--repo",
                &repo,
                "--body-file",
                "-",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    /// Where the user looks for what was, or may have been, sent.
    pub fn check_at(&self, slug: &Slug) -> String {
        match self {
            Self::Comment { number, .. } => format!("https://github.com/{slug}/issues/{number}"),
        }
    }

    /// The link `gh` printed for the write: one line, of this repository and
    /// this number. A pull request's comment is linked under `/pull/`.
    pub fn link(&self, stdout: &str, slug: &Slug) -> Option<String> {
        let line = stdout.strip_suffix('\n').unwrap_or(stdout);
        let base = format!("https://github.com/{slug}/");
        let head = line.get(..base.len())?;
        if !head.eq_ignore_ascii_case(&base) {
            return None;
        }
        let rest = &line[base.len()..];
        let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
        let ok = match self {
            Self::Comment { number, .. } => ["issues", "pull"].iter().any(|kind| {
                rest.strip_prefix(&format!("{kind}/{number}#issuecomment-"))
                    .is_some_and(digits)
            }),
        };
        ok.then(|| line.to_owned())
    }

    /// The kind of secret the text holds, if any: such a write is refused.
    pub fn secret(&self) -> Option<&'static str> {
        match self.found() {
            Found::Secret(kind) => Some(kind),
            Found::Maybe | Found::Nothing => None,
        }
    }

    /// What in the text looks like a secret.
    pub fn found(&self) -> Found {
        secret::find(self.body())
    }
}

/// Reads the values the table accepted. The table clamps an integer, so the
/// raw `number` is checked again.
pub fn parse(name: &str, args: &Value, parsed: &Parsed) -> Result<GhWrite, ToolError> {
    let text = |name| match parsed.get(name) {
        Some(ArgValue::Str(text)) => Ok(text.as_str()),
        _ => Err(ToolError::MissingArgument),
    };
    match name {
        "gh_issue_comment" => {
            let number = match args["number"].as_u64() {
                Some(n @ 1..=0xFFFF_FFFF) => n as u32,
                _ => return Err(ToolError::PostNumber),
            };
            Ok(GhWrite::Comment {
                number,
                body: body(text("body")?)?,
            })
        }
        _ => Err(ToolError::UnknownTool),
    }
}

/// `text` as it is, or why it is no body.
fn body(text: &str) -> Result<String, ToolError> {
    if text.chars().all(|c| c.is_whitespace() || is_hidden(c)) {
        return Err(ToolError::PostEmpty);
    }
    if text.len() > BODY_MAX {
        return Err(ToolError::PostLong);
    }
    Ok(text.to_owned())
}

/// `text` with its character references decoded, as GitHub reads them: every
/// number, with any zeros before it, and the names of the signs that build a
/// mention or an assignment.
fn decoded(text: &str) -> Cow<'_, str> {
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"&(?:#0*([0-9]{1,7})|#[xX]0*([0-9a-fA-F]{1,6})|(commat|colon|equals|lowbar|period|sol));")
            .expect("valid")
    });
    REFERENCE.replace_all(text, |c: &Captures| {
        let number = |i, radix| u32::from_str_radix(c.get(i)?.as_str(), radix).ok();
        let named = c.get(3).map(|name| match name.as_str() {
            "commat" => '@',
            "colon" => ':',
            "equals" => '=',
            "lowbar" => '_',
            "period" => '.',
            _ => '/',
        });
        let found = named.or_else(|| {
            let code = number(1, 10).or_else(|| number(2, 16))?;
            char::from_u32(code).filter(|c| *c != '\0')
        });
        found.map_or_else(|| c[0].to_owned(), String::from)
    })
}

/// The people and teams a text notifies: `@login` and `@org/team`, once each,
/// in order. GitHub leaves out those inside code; they are listed too, so the
/// list may name too many but never too few.
pub fn mentions(text: &str) -> Vec<String> {
    // Markdown decodes these before GitHub looks for mentions.
    let plain = decoded(text);
    let mut found: Vec<String> = Vec::new();
    let mut before = None;
    for (i, c) in plain.char_indices() {
        let starts = c == '@' && !before.is_some_and(|b: char| b.is_ascii_alphanumeric());
        before = Some(c);
        if !starts {
            continue;
        }
        let word = |s: &str| {
            s.find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_')))
                .unwrap_or(s.len())
        };
        let rest = &plain[i + 1..];
        let mut end = word(rest);
        if end == 0 {
            continue;
        }
        if let Some(team) = rest[end..].strip_prefix('/') {
            match word(team) {
                0 => {}
                n => end += 1 + n,
            }
        }
        let name = format!("@{}", &rest[..end]);
        if !found.iter().any(|f| f.eq_ignore_ascii_case(&name)) {
            found.push(name);
        }
    }
    found
}

/// Who can read the repository, as far as GitHub told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Visibility {
    Public,
    Private,
    Internal,
    Unknown,
}

impl Visibility {
    /// The words of the question.
    pub fn told(self) -> &'static str {
        match self {
            Self::Public => "public: anyone can read this",
            Self::Private => "private",
            Self::Internal => "internal: everyone in the enterprise can read this",
            Self::Unknown => "could not tell whether it is public",
        }
    }
}

/// The probe of a repository before the question.
pub fn repo_argv(slug: &Slug) -> Vec<String> {
    [
        "repo",
        "view",
        &format!("github.com/{slug}"),
        "--json",
        "nameWithOwner,visibility",
    ]
    .map(String::from)
    .to_vec()
}

/// What the probe said of `slug`: who can read it, or the name the repository
/// has now when `origin` still holds an old one. GitHub would follow the old
/// name, and the question would show a repository the text does not go to.
pub fn read_repo(json: &Value, slug: &Slug) -> Result<Visibility, String> {
    let now = json["nameWithOwner"].as_str();
    if let Some(now) = now.filter(|now| !now.eq_ignore_ascii_case(&slug.to_string())) {
        let now = super::github::slug_of(&format!("https://github.com/{now}"))
            .map_or_else(|| "another name".to_owned(), |slug| slug.to_string());
        return Err(format!(
            "origin names {slug}, but the repository is now {now}: update origin and try again"
        ));
    }
    Ok(match json["visibility"].as_str() {
        Some("PUBLIC") => Visibility::Public,
        Some("PRIVATE") => Visibility::Private,
        Some("INTERNAL") => Visibility::Internal,
        _ => Visibility::Unknown,
    })
}

/// The arguments of a `gh api` call pinned to github.com, with the reply cut
/// down to `jq`.
fn api(method: &str, path: String, jq: &str) -> Vec<String> {
    [
        "api",
        "--hostname",
        "github.com",
        "--method",
        method,
        &path,
        "--jq",
        jq,
    ]
    .map(String::from)
    .to_vec()
}

/// Reads what the issue or pull request `number` is. The issues of the API
/// hold both.
pub fn target_argv(slug: &Slug, number: u32) -> Vec<String> {
    let jq = "{url: .html_url, title, state, pull: (.pull_request != null), merged: (.pull_request.merged_at != null)}";
    api("GET", format!("repos/{slug}/issues/{number}"), jq)
}

/// What a comment lands on, as GitHub has it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target {
    /// `issue #7 (open)` or `pull request #7 (merged)`.
    pub what: String,
    /// Someone else's words: only for the user, and escaped.
    pub title: String,
}

/// Reads the answer of [`target_argv`]. `None` when it is not `number` of
/// `slug`: GitHub follows an issue that moved to another repository.
pub fn read_target(json: &Value, slug: &Slug, number: u32) -> Option<Target> {
    let url = json["url"].as_str()?.to_ascii_lowercase();
    let base = format!("https://github.com/{slug}/").to_ascii_lowercase();
    let place = url.strip_prefix(&base)?;
    let pull = json["pull"].as_bool()?;
    let (path, kind) = if pull {
        ("pull", "pull request")
    } else {
        ("issues", "issue")
    };
    if place != format!("{path}/{number}") {
        return None;
    }
    let state = match json["state"].as_str()? {
        _ if json["merged"] == true => "merged",
        "open" => "open",
        "closed" => "closed",
        _ => return None,
    };
    Some(Target {
        what: format!("{kind} #{number} ({state})"),
        title: json["title"].as_str()?.to_owned(),
    })
}

/// How a `gh` that did not succeed left the write.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Left {
    /// GitHub, or `gh` before it, refused it: nothing was sent.
    Refused(&'static str),
    /// Nobody knows: it may have been sent.
    Unknown,
}

/// Reads the stderr of a `gh` that exited badly. Only an answer that proves
/// the write did not happen counts as refused; every other one is unknown.
pub fn left(stderr: &str) -> Left {
    let low = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| low.contains(n));
    if has(&["something went wrong", "http 5", "timeout", "timed out"]) {
        return Left::Unknown;
    }
    if has(&["rate limit", "http 429", "submitted too quickly"]) {
        return Left::Refused("rate limit reached, try again later");
    }
    if has(&["with the number of"]) {
        return Left::Refused("no issue or pull request has that number");
    }
    if has(&["locked"]) {
        return Left::Refused("the conversation is locked");
    }
    if has(&[
        "http 403",
        "http 404",
        "resource not accessible",
        "must have",
        "does not have",
        "could not resolve to a",
        "permission",
    ]) {
        return Left::Refused("not found, or your account may not write there");
    }
    if has(&["http 4", "graphql:"]) {
        return Left::Refused("GitHub refused it");
    }
    if has(&[
        "no such host",
        "connection refused",
        "network is unreachable",
    ]) {
        return Left::Refused("GitHub could not be reached");
    }
    // `gh` says this for a name that does not resolve, and for nothing else.
    if has(&["error connecting to"]) {
        return Left::Refused("GitHub could not be reached");
    }
    Left::Unknown
}
