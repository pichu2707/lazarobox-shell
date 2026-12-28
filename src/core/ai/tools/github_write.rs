//! The writes to GitHub (#543), pure: the validated call, what is told about
//! its text before the user answers, the fixed `gh` argument vector and the
//! link it answers with. No IO.
//!
//! Anyone can write an issue, and the model that reads one also reads the
//! user's files: a write is a way out for them. The defence is that the user
//! reads the whole text, so nothing here cuts, cleans or masks it. A text
//! that does not fit, or that holds a secret, is refused.

use std::fmt;

use serde_json::{Value, json};

use super::{
    ToolError,
    content::is_hidden,
    github::Slug,
    registry::{ArgDef, ArgKind, ArgValue, Parsed},
};
use crate::core::ai::memory::redact;

#[cfg(test)]
mod tests;

/// The most bytes of a body: well under GitHub's 65,536 characters, and still
/// a text a person can read before saying yes.
pub const BODY_MAX: usize = 16 * 1024;

pub const COMMENT_DESCRIPTION: &str = "Comment on one issue or pull request of this folder's GitHub repository (its origin remote), as the user. The user reads the whole text and must accept with y, every time. number is the issue or pull request, body the exact Markdown text, at most 16384 bytes. The repository cannot be chosen. A body with a secret in it is refused. If the result says it may have been sent, do not call this again: tell the user to check.";

/// The most characters of a pull request's title, as on GitHub.
pub const TITLE_MAX: usize = 256;

pub const PR_DESCRIPTION: &str = "Open a pull request in this folder's GitHub repository (its origin remote), as the user, from the current branch into the default branch. The user reads the whole title and body, the commits and the branches, and must accept with y, every time. title is one line of at most 256 characters, body the exact Markdown text, at most 16384 bytes, draft (optional) opens it as a draft. Neither the branches nor the repository can be chosen. The current branch must be pushed and up to date (git_push), and must not be a protected one. A text with a secret in it is refused. If the result says it may have been sent, do not call this again: tell the user to check.";

/// The tools that write to GitHub.
pub const NAMES: [&str; 2] = ["gh_issue_comment", "gh_pr_create"];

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

pub const PR_ARGS: &[ArgDef] = &[
    ArgDef {
        name: "title",
        kind: TEXT,
        required: true,
        gate: None,
    },
    ArgDef {
        name: "body",
        kind: TEXT,
        required: true,
        gate: None,
    },
    ArgDef {
        name: "draft",
        kind: ArgKind::Bool,
        required: false,
        gate: None,
    },
];

/// A write the model asks for. The texts are kept byte for byte.
#[derive(Clone, PartialEq, Eq)]
pub enum GhWrite {
    /// A comment on the issue or the pull request `number`.
    Comment { number: u32, body: String },
    /// A pull request from the current branch into the default one; the host
    /// finds both ([`Pull`]).
    PrCreate {
        title: String,
        body: String,
        draft: bool,
    },
}

/// The branches and the commits of a new pull request, as GitHub has them.
/// None of it comes from the model.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pull {
    pub head: String,
    /// The commit both the local and the pushed branch are at.
    pub sha: String,
    /// The default branch of the repository.
    pub base: String,
    /// The commits ahead of `base`.
    pub commits: u64,
    /// Their subjects, oldest first, at most [`SUBJECTS_MAX`].
    pub subjects: Vec<String>,
}

/// The most commit subjects a question shows.
pub const SUBJECTS_MAX: usize = 50;

impl fmt::Debug for GhWrite {
    /// Lengths only: the text never reaches a log.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Comment { number, body } => f
                .debug_struct("Comment")
                .field("number", number)
                .field("body_len", &body.len())
                .finish(),
            Self::PrCreate { title, body, draft } => f
                .debug_struct("PrCreate")
                .field("title_len", &title.len())
                .field("body_len", &body.len())
                .field("draft", draft)
                .finish(),
        }
    }
}

impl GhWrite {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Comment { .. } => NAMES[0],
            Self::PrCreate { .. } => NAMES[1],
        }
    }

    /// What the call row shows: never the text.
    pub fn argument(&self) -> String {
        match self {
            Self::Comment { number, .. } => format!("#{number}"),
            Self::PrCreate { draft: true, .. } => "draft".to_owned(),
            Self::PrCreate { .. } => String::new(),
        }
    }

    /// The write in a few words: the head of its question.
    pub fn what(&self) -> String {
        match self {
            Self::Comment { number, .. } => format!("comment on #{number}"),
            Self::PrCreate { draft: true, .. } => "new draft pull request".to_owned(),
            Self::PrCreate { .. } => "new pull request".to_owned(),
        }
    }

    pub fn title(&self) -> Option<&str> {
        match self {
            Self::Comment { .. } => None,
            Self::PrCreate { title, .. } => Some(title),
        }
    }

    pub fn body(&self) -> &str {
        match self {
            Self::Comment { body, .. } | Self::PrCreate { body, .. } => body,
        }
    }

    pub fn map_text(self, f: &mut dyn FnMut(String) -> String) -> Self {
        match self {
            Self::Comment { number, body } => Self::Comment {
                number,
                body: f(body),
            },
            Self::PrCreate { title, body, draft } => Self::PrCreate {
                title: f(title),
                body: f(body),
                draft,
            },
        }
    }

    /// The `gh` arguments of the write to `slug`, and its stdin. The text goes
    /// on stdin, so nothing of the model is ever an argument that could be an
    /// option. `None` for a pull request whose branches are not known.
    ///
    /// The pull request goes through the API: `gh pr create` would look at the
    /// folder it runs in, and could push or ask.
    pub fn request(&self, slug: &Slug, pull: Option<&Pull>) -> Option<(Vec<String>, Vec<u8>)> {
        Some(match self {
            Self::Comment { number, body } => (
                [
                    "issue",
                    "comment",
                    &number.to_string(),
                    "--repo",
                    &format!("github.com/{slug}"),
                    "--body-file",
                    "-",
                ]
                .map(String::from)
                .to_vec(),
                body.as_bytes().to_vec(),
            ),
            Self::PrCreate { title, body, draft } => {
                let Pull { head, base, .. } = pull?;
                let fields = json!({
                    "title": title, "body": body, "draft": draft, "head": head, "base": base,
                });
                let mut argv = api("POST", format!("repos/{slug}/pulls"), ".html_url");
                argv.extend(["--input", "-"].map(String::from));
                (argv, fields.to_string().into_bytes())
            }
        })
    }

    /// Where the user looks for what was, or may have been, sent.
    pub fn check_at(&self, slug: &Slug) -> String {
        match self {
            Self::Comment { number, .. } => format!("https://github.com/{slug}/issues/{number}"),
            Self::PrCreate { .. } => format!("https://github.com/{slug}/pulls"),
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
            Self::PrCreate { .. } => rest.strip_prefix("pull/").is_some_and(digits),
        };
        ok.then(|| line.to_owned())
    }

    /// The kind of secret the text holds, if any: such a write is refused.
    pub fn secret(&self) -> Option<&'static str> {
        (self.title().and_then(secret_kind)).or_else(|| secret_kind(self.body()))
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
        "gh_pr_create" => {
            let title = text("title")?;
            if blank(title) {
                return Err(ToolError::PostEmpty);
            }
            if title.chars().count() > TITLE_MAX {
                return Err(ToolError::PostTitleLong);
            }
            if title.contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
                return Err(ToolError::PostTitleLines);
            }
            Ok(GhWrite::PrCreate {
                title: title.to_owned(),
                body: body(text("body")?)?,
                draft: matches!(parsed.get("draft"), Some(ArgValue::Bool(true))),
            })
        }
        _ => Err(ToolError::UnknownTool),
    }
}

/// Whether a reader would see nothing.
fn blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || is_hidden(c))
}

/// `text` as it is, or why it is no body.
fn body(text: &str) -> Result<String, ToolError> {
    if blank(text) {
        return Err(ToolError::PostEmpty);
    }
    if text.len() > BODY_MAX {
        return Err(ToolError::PostLong);
    }
    Ok(text.to_owned())
}

/// The kind of the first secret in `text`, found by the detector that guards
/// the project memory. Hidden characters are looked through, so none can
/// split a token. The secret itself is never repeated.
pub fn secret_kind(text: &str) -> Option<&'static str> {
    let kind = |text: &str| {
        let (start, end) = *redact::spans(text).first()?;
        Some(kind_of(&text[..start], &text[start..end]))
    };
    kind(text).or_else(|| {
        let plain: String = text.chars().filter(|c| !is_hidden(*c)).collect();
        (plain.len() != text.len()).then(|| kind(&plain)).flatten()
    })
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
        return "a password in a URL";
    }
    KINDS
        .iter()
        .find(|(prefix, _)| secret.starts_with(prefix))
        .map_or("the value of a password, token or key", |(_, kind)| kind)
}

/// The people and teams a text notifies: `@login` and `@org/team`, once each,
/// in order. GitHub leaves out those inside code; they are listed too, so the
/// list may name too many but never too few.
pub fn mentions(text: &str) -> Vec<String> {
    // Markdown turns these into an `@` before GitHub looks for mentions.
    let mut plain = text.to_owned();
    for at in ["&#64;", "&#x40;", "&#X40;", "&commat;"] {
        plain = plain.replace(at, "@");
    }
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
        "nameWithOwner,visibility,defaultBranchRef",
    ]
    .map(String::from)
    .to_vec()
}

/// What the probe said of a repository.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RepoFacts {
    pub visibility: Visibility,
    pub default_branch: Option<String>,
}

/// What the probe said of `slug`, or the name the repository
/// has now when `origin` still holds an old one. GitHub would follow the old
/// name, and the question would show a repository the text does not go to.
pub fn read_repo(json: &Value, slug: &Slug) -> Result<RepoFacts, String> {
    let now = json["nameWithOwner"].as_str();
    if let Some(now) = now.filter(|now| !now.eq_ignore_ascii_case(&slug.to_string())) {
        let now = super::github::slug_of(&format!("https://github.com/{now}"))
            .map_or_else(|| "another name".to_owned(), |slug| slug.to_string());
        return Err(format!(
            "origin names {slug}, but the repository is now {now}: update origin and try again"
        ));
    }
    let branch = json["defaultBranchRef"]["name"].as_str();
    Ok(RepoFacts {
        visibility: match json["visibility"].as_str() {
            Some("PUBLIC") => Visibility::Public,
            Some("PRIVATE") => Visibility::Private,
            Some("INTERNAL") => Visibility::Internal,
            _ => Visibility::Unknown,
        },
        default_branch: branch.map(str::to_owned),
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

/// A branch name inside an API path: everything but the plain characters and
/// the slash as `%XX`, so none is read as a query or a `gh` placeholder.
fn in_path(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Reads the pushed branch: its commit and whether GitHub protects it.
pub fn branch_argv(slug: &Slug, branch: &str) -> Vec<String> {
    let path = format!("repos/{slug}/branches/{}", in_path(branch));
    api("GET", path, "{sha: .commit.sha, protected}")
}

/// Reads the commits `sha` is ahead of `base`.
pub fn ahead_argv(slug: &Slug, base: &str, sha: &str) -> Vec<String> {
    let path = format!(
        "repos/{slug}/compare/{}...{sha}?per_page={SUBJECTS_MAX}",
        in_path(base)
    );
    let jq = "{ahead: .ahead_by, subjects: [.commits[].commit.message | split(\"\\n\")[0]]}";
    api("GET", path, jq)
}

/// Looks for the open pull requests of the branch.
pub fn open_argv(slug: &Slug, branch: &str) -> Vec<String> {
    [
        "pr",
        "list",
        "--repo",
        &format!("github.com/{slug}"),
        &format!("--head={branch}"),
        "--state",
        "open",
        "--json",
        "url,isCrossRepository",
    ]
    .map(String::from)
    .to_vec()
}

/// The link of an open pull request of the branch itself: one from a fork may
/// have a branch of the same name.
pub fn open_link(json: &Value) -> Option<&str> {
    json.as_array()?
        .iter()
        .find(|pr| pr["isCrossRepository"] == false)
        .and_then(|pr| pr["url"].as_str())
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
