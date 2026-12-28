//! The pure core of the GitHub read tools: the validated call, the repository
//! slug read from `origin`, and the fixed `gh` argument vectors. No IO. The
//! model reaches `gh` only through the values checked here.

use std::fmt;

use serde_json::Value;

use super::{
    MAX_ARG_BYTES, ToolError,
    registry::{ArgDef, ArgKind, ArgValue, Parsed},
};

pub mod render;
#[cfg(test)]
mod tests;

/// The most issues one `gh_issue_list` returns, and its default.
pub const LIST_MAX: i64 = 50;
const LIST_DEFAULT: u8 = 20;

const fn arg(name: &'static str, kind: ArgKind, required: bool) -> ArgDef {
    ArgDef {
        name,
        kind,
        required,
        gate: None,
    }
}

const NUMBER: ArgDef = arg(
    "number",
    ArgKind::Int {
        min: 1,
        max: u32::MAX as i64,
    },
    true,
);

/// Another repository than `origin`, only for the reads of issues.
const REPO: ArgDef = arg("repo", ArgKind::Str { max: 140 }, false);

pub const LIST_ARGS: &[ArgDef] = &[
    arg("state", ArgKind::Str { max: MAX_ARG_BYTES }, false),
    arg(
        "limit",
        ArgKind::Int {
            min: 1,
            max: LIST_MAX,
        },
        false,
    ),
    REPO,
];
pub const ISSUE_ARGS: &[ArgDef] = &[NUMBER, arg("comments", ArgKind::Bool, false), REPO];
pub const PR_ARGS: &[ArgDef] = &[NUMBER];
pub const PROJECT_LIST_ARGS: &[ArgDef] = &[arg("owner", ArgKind::Str { max: 64 }, false)];

pub const PROJECT_ITEM_ARGS: &[ArgDef] = &[
    NUMBER,
    arg("owner", ArgKind::Str { max: 64 }, false),
    arg(
        "limit",
        ArgKind::Int {
            min: 1,
            max: ITEMS_MAX,
        },
        false,
    ),
];

/// The most items one `gh_project_item_list` returns (one page of the API),
/// and its default.
const ITEMS_MAX: i64 = 100;
const ITEMS_DEFAULT: u8 = 30;

/// The most projects one `gh_project_list` shows; the read asks for one more.
pub const PROJECT_LIST_MAX: usize = 30;

/// A checked name of at most `N` ASCII characters. It lives in a fixed
/// buffer, so a call stays `Copy`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Name<const N: usize> {
    buf: [u8; N],
    len: u8,
}

/// The login of a GitHub user or organization, checked character by
/// character: ASCII letters, digits and hyphens, at most 39, no leading
/// hyphen, so it cannot be taken for an option.
pub type Owner = Name<39>;

impl Owner {
    pub fn new(login: &str) -> Option<Self> {
        Self::checked(login, false)
    }
}

impl<const N: usize> Name<N> {
    fn checked(name: &str, dots: bool) -> Option<Self> {
        if !valid(name, N, dots) {
            return None;
        }
        let mut buf = [0; N];
        buf[..name.len()].copy_from_slice(name.as_bytes());
        Some(Self {
            buf,
            len: name.len() as u8,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..usize::from(self.len)]).unwrap_or_default()
    }
}

impl<const N: usize> fmt::Display for Name<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<const N: usize> fmt::Debug for Name<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.as_str())
    }
}

/// A repository the model named: `owner/name` and no host, path or option.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Repo {
    owner: Owner,
    name: Name<100>,
}

impl Repo {
    pub fn new(text: &str) -> Option<Self> {
        let (owner, name) = text.split_once('/')?;
        // `gh` drops a final `.git`: it would read another name than the shown.
        if name.to_ascii_lowercase().ends_with(".git") {
            return None;
        }
        Some(Self {
            owner: Owner::new(owner)?,
            name: Name::checked(name, true)?,
        })
    }
}

impl fmt::Display for Repo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

/// Which issues a list asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum State {
    Open,
    Closed,
    All,
}

impl State {
    pub(super) fn word(self) -> &'static str {
        match self {
            State::Open => "open",
            State::Closed => "closed",
            State::All => "all",
        }
    }
}

/// A validated GitHub read. It holds only numbers, booleans, a closed set and
/// checked names. `repo` is another repository than `origin`; `None` is
/// `origin`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GhCall {
    IssueList {
        state: State,
        limit: u8,
        repo: Option<Repo>,
    },
    IssueView {
        number: u32,
        comments: bool,
        repo: Option<Repo>,
    },
    PrView {
        number: u32,
    },
    /// The Projects (v2) of an owner; `None` is the owner of `origin`.
    ProjectList {
        owner: Option<Owner>,
    },
    /// The items of one project of an owner, as in `ProjectList`.
    ProjectItems {
        number: u32,
        owner: Option<Owner>,
        limit: u8,
    },
}

/// The owner of a project as a row shows it.
fn owner_word(owner: Option<Owner>) -> String {
    owner.map_or_else(|| "origin owner".to_owned(), |o| o.to_string())
}

impl GhCall {
    pub fn name(&self) -> &'static str {
        match self {
            GhCall::IssueList { .. } => "gh_issue_list",
            GhCall::IssueView { .. } => "gh_issue_view",
            GhCall::PrView { .. } => "gh_pr_view",
            GhCall::ProjectList { .. } => "gh_project_list",
            GhCall::ProjectItems { .. } => "gh_project_item_list",
        }
    }

    /// What the call row shows. `comments` is visible, so the option is too.
    pub fn argument(&self) -> String {
        let place = |repo: Option<Repo>| repo.map_or_else(String::new, |r| format!(" in {r}"));
        match *self {
            GhCall::IssueList { state, limit, repo } => {
                format!("{} (max {limit}){}", state.word(), place(repo))
            }
            GhCall::IssueView {
                number,
                comments,
                repo,
            } => {
                let comments = if comments { " comments" } else { "" };
                format!("#{number}{comments}{}", place(repo))
            }
            GhCall::PrView { number } => format!("#{number}"),
            GhCall::ProjectList { owner } => owner_word(owner),
            GhCall::ProjectItems {
                number,
                owner,
                limit,
            } => format!("#{number} of {} (max {limit})", owner_word(owner)),
        }
    }
}

/// Reads the values the table accepted. The table clamps an integer, so the
/// raw `number` is checked again: `0` must never read issue #1.
pub fn parse(name: &str, args: &Value, parsed: &Parsed) -> Result<GhCall, ToolError> {
    let number = || match args["number"].as_u64() {
        Some(n @ 1..=0xFFFF_FFFF) => Ok(n as u32),
        _ => Err(ToolError::WrongType),
    };
    let limit = |default| match parsed.get("limit") {
        Some(ArgValue::Int(n)) => u8::try_from(*n).unwrap_or(default),
        _ => default,
    };
    let owner = || match parsed.get("owner") {
        None => Ok(None),
        Some(ArgValue::Str(s)) => Owner::new(s).map(Some).ok_or(ToolError::WrongType),
        Some(_) => Err(ToolError::WrongType),
    };
    let repo = || match parsed.get("repo") {
        None => Ok(None),
        Some(ArgValue::Str(s)) => Repo::new(s).map(Some).ok_or(ToolError::WrongType),
        Some(_) => Err(ToolError::WrongType),
    };
    match name {
        "gh_issue_list" => Ok(GhCall::IssueList {
            state: match parsed.get("state") {
                None => State::Open,
                Some(ArgValue::Str(s)) => match s.as_str() {
                    "open" => State::Open,
                    "closed" => State::Closed,
                    "all" => State::All,
                    _ => return Err(ToolError::WrongType),
                },
                Some(_) => return Err(ToolError::WrongType),
            },
            limit: limit(LIST_DEFAULT),
            repo: repo()?,
        }),
        "gh_issue_view" => Ok(GhCall::IssueView {
            number: number()?,
            comments: matches!(parsed.get("comments"), Some(ArgValue::Bool(true))),
            repo: repo()?,
        }),
        "gh_pr_view" => Ok(GhCall::PrView { number: number()? }),
        "gh_project_list" => Ok(GhCall::ProjectList { owner: owner()? }),
        "gh_project_item_list" => Ok(GhCall::ProjectItems {
            number: number()?,
            owner: owner()?,
            limit: limit(ITEMS_DEFAULT),
        }),
        _ => Err(ToolError::UnknownTool),
    }
}

/// `owner/name` of a GitHub repository, checked character by character.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Slug {
    owner: String,
    repo: String,
}

impl Slug {
    /// The owner part, already validated.
    pub fn owner(&self) -> Option<Owner> {
        Owner::new(&self.owner)
    }
}

impl GhCall {
    /// The repository the call reads: the one it names, else `origin`. The
    /// origin named in another case is still `origin`.
    pub fn repository(&self, origin: &Slug) -> Slug {
        let repo = match self {
            GhCall::IssueList { repo, .. } | GhCall::IssueView { repo, .. } => *repo,
            _ => None,
        };
        match repo {
            Some(r) if !r.to_string().eq_ignore_ascii_case(&origin.to_string()) => Slug {
                owner: r.owner.to_string(),
                repo: r.name.to_string(),
            },
            _ => origin.clone(),
        }
    }

    /// The owner a project read targets: the one asked, else the one of
    /// `origin`. `None` for the repository reads.
    pub fn project_owner(&self, slug: &Slug) -> Option<Owner> {
        match *self {
            GhCall::ProjectList { owner } | GhCall::ProjectItems { owner, .. } => {
                owner.or_else(|| slug.owner())
            }
            _ => None,
        }
    }

    /// Whether it reads Projects: it names an owner, not a repository.
    pub fn is_project(&self) -> bool {
        matches!(
            self,
            GhCall::ProjectList { .. } | GhCall::ProjectItems { .. }
        )
    }
}

impl fmt::Display for Slug {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.repo)
    }
}

fn valid(part: &str, max: usize, dots: bool) -> bool {
    !part.is_empty()
        && part.len() <= max
        && !part.starts_with('-')
        && !matches!(part, "." | "..")
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || (dots && matches!(b, b'.' | b'_')))
}

/// What the `origin` of a folder says about GitHub, read by lazarobox and
/// never by the model. Every refusal has one fixed sentence.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GhRepo {
    Found(Slug),
    /// A repository without a remote named `origin`.
    NoOrigin,
    /// Not inside a repository, or one git refuses (ownership, broken config).
    NoRepo,
    /// `origin` is not on `github.com`.
    NotGithub,
    /// git could not be run or read.
    Unreadable,
}

impl GhRepo {
    /// The sentence that says why there is no repository; `None` for a found
    /// one.
    pub fn refusal(&self) -> Option<&'static str> {
        Some(match self {
            Self::Found(_) => return None,
            Self::NoOrigin => "this folder has no origin remote",
            Self::NoRepo => {
                "the folder has no repository, or git refused it (ownership or a broken config)"
            }
            Self::NotGithub => "origin is not on GitHub (only github.com is supported)",
            Self::Unreadable => "could not read origin",
        })
    }
}

impl fmt::Display for GhRepo {
    /// The `owner/name`, or the sentence that says why there is none.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Found(slug) => slug.fmt(f),
            other => f.write_str(other.refusal().unwrap_or_default()),
        }
    }
}

/// The repository of an `origin` URL, only when the host is exactly
/// `github.com`: https, `ssh://`, `git://` and the `git@host:path` form. A
/// user or token in the URL is dropped, never kept.
pub fn slug_of(url: &str) -> Option<Slug> {
    let url = url.trim();
    // A backslash or a blank can make a parser read another host than ours.
    if url.contains(|c: char| c == '\\' || c.is_whitespace()) {
        return None;
    }
    let (authority, path) = match ["https://", "ssh://", "git://"]
        .iter()
        .find_map(|scheme| url.strip_prefix(scheme))
    {
        Some(rest) => rest.split_once('/')?,
        None if url.contains("://") => return None,
        None => url.split_once(':')?,
    };
    if path.contains('@') {
        return None;
    }
    let host = authority.rsplit('@').next()?;
    if !host.eq_ignore_ascii_case("github.com") {
        return None;
    }
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/')?;
    (valid(owner, 39, false) && valid(repo, 100, true)).then(|| Slug {
        owner: owner.to_owned(),
        repo: repo.to_owned(),
    })
}

pub use crate::core::ai::cloud::forwards_off_machine;

const ISSUE_FIELDS: &str = "number,title,state,author,labels,body,url";
const PR_FIELDS: &str = "number,title,state,isDraft,author,labels,body,baseRefName,headRefName,files,changedFiles,additions,deletions,statusCheckRollup";

/// The exact `gh` argument vector of a call on `slug`, the one of
/// [`GhCall::repository`]. `--repo` carries the host, so a
/// user logged in elsewhere cannot redirect it. The list asks for one more
/// than `limit`, so "more exist" is a fact.
pub fn argv(call: &GhCall, slug: &Slug) -> Vec<String> {
    let repo = format!("github.com/{slug}");
    match *call {
        GhCall::IssueList { state, limit, .. } => vec![
            "issue".into(),
            "list".into(),
            "--repo".into(),
            repo,
            "--state".into(),
            state.word().into(),
            "--limit".into(),
            (u16::from(limit) + 1).to_string(),
            "--json".into(),
            "number,title,state,author,labels,updatedAt,url".into(),
        ],
        GhCall::IssueView {
            number, comments, ..
        } => {
            let fields = if comments {
                format!("{ISSUE_FIELDS},comments")
            } else {
                ISSUE_FIELDS.to_owned()
            };
            view("issue", number, repo, fields)
        }
        GhCall::PrView { number } => view("pr", number, repo, PR_FIELDS.to_owned()),
        // No owner at all builds nothing: the caller refuses an empty vector.
        GhCall::ProjectList { .. } => {
            let limit = PROJECT_LIST_MAX + 1;
            project(vec!["list".into()], call.project_owner(slug), limit)
        }
        // The reply tells how many items the project has: no need of one more.
        GhCall::ProjectItems { number, limit, .. } => project(
            vec!["item-list".into(), number.to_string()],
            call.project_owner(slug),
            limit.into(),
        ),
    }
}

fn project(verb: Vec<String>, owner: Option<Owner>, limit: usize) -> Vec<String> {
    let Some(owner) = owner else {
        return Vec::new();
    };
    let (owner, limit) = (owner.to_string(), limit.to_string());
    let rest = ["--owner", &owner, "--format", "json", "--limit", &limit];
    let mut argv = vec!["project".to_owned()];
    argv.extend(verb);
    argv.extend(rest.map(String::from));
    argv
}

fn view(kind: &str, number: u32, repo: String, fields: String) -> Vec<String> {
    [
        kind,
        "view",
        &number.to_string(),
        "--repo",
        &repo,
        "--json",
        &fields,
    ]
    .map(String::from)
    .to_vec()
}

/// The fork probe: names only.
pub fn fork_argv(slug: &Slug) -> Vec<String> {
    [
        "repo",
        "view",
        &format!("github.com/{slug}"),
        "--json",
        "isFork,parent",
    ]
    .map(String::from)
    .to_vec()
}
