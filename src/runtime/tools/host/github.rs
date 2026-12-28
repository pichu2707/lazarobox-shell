//! The GitHub read tools in the host: the repository comes from `origin`,
//! read by lazarobox, or is another one the model names and the user accepts
//! first; `gh` runs with a fixed argv, a
//! filtered environment and a capped reply, and the answer is rendered by the
//! pure core. Nothing here prints GitHub text or `gh` output anywhere but in
//! the wrapped result; every failure is a fixed sentence.

use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::{Mutex, OnceLock, atomic::Ordering},
    time::Duration,
};

use super::{
    Outcome, Owed, ToolHost, ToolStatus, TurnScope, ended, files::lock_set, git::locate_git,
};
use crate::{
    core::ai::{
        chat::{
            GH_FAILED_NOTICE,
            approval::{ApprovalAsk, ask_for},
            engine::{Answer, CallId, Decision, StreamEvent},
        },
        sanitize::{clean, redact_tokens},
        tools::{
            Call, Locality,
            github::{self as pure, GhCall, GhRepo, Slug, render},
            summary::clip,
        },
    },
    runtime::{
        desktop::which,
        tools::{
            git::repo_of,
            new_nonce,
            runner::{Run, Split, spawn_capped, spawn_capped_fed},
        },
    },
};

pub(super) mod post;

/// How long one `gh` run may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The most stdout read from `gh`; a longer reply is refused, never cut.
const STDOUT_CAP: usize = 4 * 1024 * 1024;
/// What a folder whose git cannot be found or run says.
const UNREADABLE_ORIGIN: &str = "could not read origin";
const NO_GH: &str =
    "gh is not installed: install the GitHub CLI (https://cli.github.com) and try again";
const START_FAILED: &str = "gh could not be started";
const LOGGED_OUT: &str = "gh is not logged in: run gh auth login in a shell pane and try again";
const TOKEN_REJECTED: &str =
    "gh's token was rejected: run gh auth login in a shell pane and try again";
const SCOPE_UNKNOWN: &str =
    "gh's token lacks a required scope: run gh auth refresh in a shell pane and try again";
const NOT_GITHUB: &str =
    "this folder is not a GitHub repository: it has no git repository or no github.com remote";
const TIMED_OUT: &str = "GitHub did not answer in time";
const TOO_LARGE: &str = "the reply is too large";
const TOO_LARGE_COMMENTS: &str = "the reply is too large; try without comments";
const TOO_LARGE_ITEMS: &str = "the reply is too large; try a lower limit";
const UNREADABLE: &str = "gh returned something unreadable";
const NO_NONCE: &str = "the result cannot be wrapped as data now";
const CANCELLED: &str = "cancelled";
const FORK_UNKNOWN: &str = "fork status unknown";
/// What a later call answers once the user declined this repository.
pub(super) const DECLINED: &str = "the user declined GitHub reads of this repository in this turn";

/// What the host keeps for the GitHub tools.
pub(super) struct Gh {
    /// The login PATH, set once by the runtime: where `gh` is found and what
    /// `gh` runs with.
    path: OnceLock<OsString>,
    /// The fork note of each repository read so far: successes, and a probe
    /// that timed out or found `gh` logged out (`fork status unknown`).
    forks: Mutex<HashMap<String, String>>,
    bound: Duration,
    /// The bound of the fork probe: the same as `bound` unless set apart.
    probe_bound: Duration,
}

impl Default for Gh {
    fn default() -> Self {
        Self::with_bound(TIMEOUT)
    }
}

impl Gh {
    pub(super) fn with_bound(bound: Duration) -> Self {
        Self {
            path: OnceLock::new(),
            forks: Mutex::default(),
            bound,
            probe_bound: bound,
        }
    }

    /// A bound for the fork probe apart from the one of the main read, so a
    /// test can cut the probe short without racing the read.
    #[cfg(test)]
    pub(super) fn with_bounds(bound: Duration, probe_bound: Duration) -> Self {
        Self {
            probe_bound,
            ..Self::with_bound(bound)
        }
    }

    pub(super) fn set_path(&self, path: OsString) {
        let _ = self.path.set(path);
    }

    fn path(&self) -> OsString {
        self.path
            .get()
            .cloned()
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default()
    }
}

/// What the call needs once the checks before the prompt passed.
pub(super) struct Planned {
    pub(super) slug: Slug,
    program: PathBuf,
}

/// Judges a call before it asks: the repository from `origin`, then `gh`.
/// Nothing is started and nothing is asked on a refusal.
pub(super) async fn plan(host: &ToolHost, scope: &TurnScope) -> Result<Planned, &'static str> {
    let path = host.gh.path();
    let git = locate_git(&path).ok_or(UNREADABLE_ORIGIN)?;
    let slug = match repo_of(&git, &scope.origin, host.home.as_deref()).await {
        GhRepo::Found(slug) => slug,
        refused => return Err(refused.refusal().unwrap_or(UNREADABLE_ORIGIN)),
    };
    let program = which("gh", Some(&path)).ok_or(NO_GH)?;
    Ok(Planned { slug, program })
}

/// What consent a read needs.
pub(super) enum Consent {
    Free,
    /// Ask, then remember the answer under these keys of the turn.
    /// Boxed: an ask is large beside the other variants.
    Ask(Box<ApprovalAsk>, String, String),
    /// The user declined this repository earlier in the turn.
    Declined,
    /// Refused before asking, with a fixed reason the row shows.
    Refused(&'static str),
}

/// The most project owners and repositories other than the ones of `origin`
/// that may be asked in one turn, counted together.
const FOREIGN_OWNERS_MAX: usize = 3;
/// What a call answers once the turn asked for [`FOREIGN_OWNERS_MAX`] owners.
const TOO_MANY_OWNERS: &str = "too many other owners and repositories asked this turn";
const FOREIGN_YES: &str = "github-owner:";
const FOREIGN_NO: &str = "github-owner-denied:";
const FOREIGN_ASKED: &str = "github-owner-asked:";
/// What the ask says when the owner is not the one of `origin`.
const FOREIGN_NOTE: &str = "(not this repo's owner)";
/// What the call says when it names another repository.
const OTHER_REPO_NOTE: &str = "(not this repo)";

/// Cloud consent, once per repository and turn: `github:<slug>` is an
/// accepted one, `github-denied:<slug>` a declined one. A project read of an
/// owner other than the one of `origin` asks on every engine, local included,
/// once per owner (`github-owner:<owner>`), and so does a read of another
/// repository, whoever owns it (`github-owner:<owner>/<name>`): neither
/// answer stands for the other. One decline ends every such ask of the turn,
/// and at most [`FOREIGN_OWNERS_MAX`] are asked.
pub(super) fn consent(scope: &TurnScope, call: &GhCall, slug: &Slug) -> Consent {
    let owner = call.project_owner(slug);
    // GitHub logins are case-insensitive: keys and checks use the lowercase.
    let login = owner.map(|o| o.as_str().to_ascii_lowercase());
    let repo = call.repository(slug);
    let other_repo = repo != *slug;
    let foreign = other_repo
        || login.as_deref().is_some_and(|login| {
            !slug
                .owner()
                .is_some_and(|o| o.as_str().eq_ignore_ascii_case(login))
        });
    // An Ollama `*-cloud` model counts as cloud here, and says so.
    let ollama_cloud = scope.locality != Locality::Cloud && scope.ollama_cloud;
    if !foreign && scope.locality != Locality::Cloud && !scope.ollama_cloud {
        return Consent::Free;
    }
    // A project read is keyed by its owner: it names no repository.
    let target = login.unwrap_or_else(|| match other_repo {
        true => repo.to_string().to_ascii_lowercase(),
        false => slug.to_string(),
    });
    let (yes, no) = match foreign {
        true => (
            format!("{FOREIGN_YES}{target}"),
            format!("{FOREIGN_NO}{target}"),
        ),
        false => (
            format!("github:{target}"),
            format!("github-denied:{target}"),
        ),
    };
    let asked = format!("{FOREIGN_ASKED}{target}");
    {
        let mut allowed = lock_set(&scope.allowed);
        if allowed.contains(&no) || (foreign && allowed.iter().any(|k| k.starts_with(FOREIGN_NO))) {
            return Consent::Declined;
        }
        if allowed.contains(&yes) {
            return Consent::Free;
        }
        if foreign {
            // The ask is reserved now, so parallel calls count it before it
            // is answered.
            let reserved = allowed
                .iter()
                .filter(|k| k.starts_with(FOREIGN_ASKED))
                .count();
            if !allowed.contains(&asked) && reserved >= FOREIGN_OWNERS_MAX {
                return Consent::Refused(TOO_MANY_OWNERS);
            }
            allowed.insert(asked);
        }
    }
    let shown = match (&owner, foreign) {
        (Some(owner), true) => format!("{owner} {FOREIGN_NOTE}"),
        (Some(owner), false) => owner.to_string(),
        _ => repo.to_string(),
    };
    match ask_for(&Call::Github(*call), Locality::Cloud) {
        Some(ApprovalAsk::GithubRead { what, .. }) => Consent::Ask(
            Box::new(ApprovalAsk::GithubRead {
                repo: shown,
                // The prompt never cuts this line, however long the name.
                what: match other_repo {
                    true => format!("{what} {OTHER_REPO_NOTE}"),
                    false => what,
                },
                ollama_cloud,
            }),
            yes,
            no,
        ),
        _ => Consent::Free,
    }
}

/// The answer to a foreign-owner ask, read again when it comes: a decline of
/// any owner stops the asks still open, and no more than
/// [`FOREIGN_OWNERS_MAX`] owners are ever accepted.
pub(super) fn recheck_foreign(scope: &TurnScope, yes: &str, no: &str) -> Option<&'static str> {
    if !yes.starts_with(FOREIGN_YES) {
        return None;
    }
    let allowed = lock_set(&scope.allowed);
    if allowed.contains(no) || allowed.iter().any(|k| k.starts_with(FOREIGN_NO)) {
        return Some(DECLINED);
    }
    let accepted = allowed
        .iter()
        .filter(|k| k.starts_with(FOREIGN_YES))
        .count();
    (!allowed.contains(yes) && accepted >= FOREIGN_OWNERS_MAX).then_some(TOO_MANY_OWNERS)
}

/// The row of the question about the items of a project, a call of its own.
const ITEMS_ROW: &str = "github";
/// A repository whose items were accepted with those of a project.
const PROJECT_REPO: &str = "github-project-repo:";
/// A repository the question about a project named, whatever the answer.
const PROJECT_NAMED: &str = "github-project-named:";
const HOW_TO_ASK: &str = "one question per project and turn; to ask, read the repository with gh_issue_list and its repo, or list the project in a later turn";

/// The items of a project may be of any repository, and another one than
/// `origin` always asks: before the model reads them, once per project and
/// turn, inside the limits of [`consent`]. A link of an item counts like an
/// item. A `y` covers what the question named; the rest is left out. Returns
/// the reply to show and the note that says what is not in it, and why.
async fn accepted_items(
    host: &ToolHost,
    scope: &TurnScope,
    call: &GhCall,
    origin: &Slug,
    json: String,
) -> (String, String) {
    let others = render::other_repos(&json, origin);
    let GhCall::ProjectItems { number, .. } = *call else {
        return (json, String::new());
    };
    let owner = call.project_owner(origin).map(|o| o.to_string());
    let project = format!("{}#{number}", owner.unwrap_or_default()).to_ascii_lowercase();
    let of_project = |repo: &str| format!("{PROJECT_REPO}{project}:{repo}");
    let accepted = || -> Vec<String> {
        let allowed = lock_set(&scope.allowed);
        let yes = |repo: &String| {
            allowed.contains(&of_project(repo))
                || (!repo.is_empty() && allowed.contains(&format!("{FOREIGN_YES}{repo}")))
        };
        others.iter().filter(|repo| yes(repo)).cloned().collect()
    };
    let missing = || -> Vec<String> {
        let had = accepted();
        others
            .iter()
            .filter(|r| !had.contains(r))
            .cloned()
            .collect()
    };
    // A repository with no valid name cannot be named, so it is never asked.
    let new: Vec<String> = missing().into_iter().filter(|r| !r.is_empty()).collect();
    let (names, shown) = render::named(&new);
    let named_key = |repo: &str| format!("{PROJECT_NAMED}{project}:{repo}");
    if !new.is_empty() {
        let more = new.len() - shown;
        match ask_items(host, scope, call, &project, &new[..shown], &names, more).await {
            None => {}
            Some(yes) => {
                let mut allowed = lock_set(&scope.allowed);
                allowed.extend(new[..shown].iter().map(|repo| named_key(repo)));
                if yes {
                    allowed.extend(new[..shown].iter().map(|repo| of_project(repo)));
                }
            }
        }
    }
    let (json, left) = render::keep_repos(&json, origin, &accepted());
    if left == render::Left::default() {
        return (json, String::new());
    }
    let count = |n: usize, what: &str| {
        (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
    };
    let what: Vec<String> = [count(left.items, "item"), count(left.links, "link")]
        .into_iter()
        .flatten()
        .collect();
    let missing = missing();
    let allowed = lock_set(&scope.allowed);
    let told = (missing
        .iter()
        .filter(|repo| allowed.contains(&named_key(repo))))
    .count();
    let why = if told == missing.len() {
        "the user did not accept them".to_owned()
    } else {
        let some = if told > 0 { "some " } else { "" };
        let because = if missing.iter().all(String::is_empty) {
            "GitHub gives no valid name of their repository"
        } else if allowed.iter().any(|key| key.starts_with(FOREIGN_NO)) {
            "the user declined another repository in this turn"
        } else if allowed.contains(&format!("{FOREIGN_ASKED}project:{project}")) {
            HOW_TO_ASK
        } else {
            TOO_MANY_OWNERS
        };
        format!("{some}not asked about, {because}")
    };
    let what = what.join(" and ");
    (
        json,
        format!("{what} of other repositories left out: {why}"),
    )
}

/// Asks for the items of `repos`, with their `names`, on a call of its own, and
/// says that `more` repositories stay out. `None` with no question: the project
/// was asked about in this turn, the user declined another repository, or the
/// limit is reached.
async fn ask_items(
    host: &ToolHost,
    scope: &TurnScope,
    call: &GhCall,
    project: &str,
    repos: &[String],
    names: &str,
    more: usize,
) -> Option<bool> {
    let (yes, no, asked) = (
        format!("{FOREIGN_YES}project:{project}"),
        format!("{FOREIGN_NO}project:{project}"),
        format!("{FOREIGN_ASKED}project:{project}"),
    );
    {
        let mut allowed = lock_set(&scope.allowed);
        let count = |prefix: &str| allowed.iter().filter(|k| k.starts_with(prefix)).count();
        if allowed.contains(&asked)
            || count(FOREIGN_NO) > 0
            || count(FOREIGN_ASKED) >= FOREIGN_OWNERS_MAX
        {
            return None;
        }
        allowed.insert(asked);
    }
    let ask = ApprovalAsk::GithubRead {
        repo: match repos {
            [one] => one.clone(),
            _ => format!("{} other repositories", repos.len()),
        },
        what: format!(
            "{} {}: items of {names} {OTHER_REPO_NOTE}{}",
            call.name(),
            call.argument(),
            match more {
                0 => String::new(),
                1 => "; 1 more repository stays left out".to_owned(),
                n => format!("; {n} more repositories stay left out"),
            }
        ),
        ollama_cloud: scope.locality != Locality::Cloud && scope.ollama_cloud,
    };
    let id = CallId(host.next.fetch_add(1, Ordering::Relaxed));
    let pending = scope.approver.ask(id, &ask);
    let Ok(slot) = scope.events.clone().reserve_owned().await else {
        return None;
    };
    if scope.approver.is_over() {
        return None;
    }
    let announce = StreamEvent::ToolCall {
        id,
        name: ITEMS_ROW.to_owned(),
        summary: clip("items of other repositories?"),
        approval: Some(Box::new(ask)),
        restored: Vec::new(),
        server: None,
    };
    if scope.events.send(announce).await.is_err() {
        return None;
    }
    let owed = Owed {
        id,
        slot: Some(slot),
        work: None,
    };
    let sent = matches!(pending.await, Answer::Decided(Decision::Sent))
        && recheck_foreign(scope, &yes, &no).is_none();
    lock_set(&scope.allowed).insert(if sent { yes } else { no });
    match sent {
        true => owed.answer(ToolStatus::Ok, "accepted"),
        false => owed.answer(ToolStatus::Denied, "left out"),
    }
    Some(sent)
}

/// The environment of `gh`: the inherited one without what could point it at
/// another host or repository, make it print debug text or page, and with
/// prompts, update notices and colour off. A pure filter, because `gh` keeps
/// its login in a keyring that needs the session variables.
pub(super) fn gh_env(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
    path: &OsStr,
) -> Vec<(OsString, OsString)> {
    // Messages in English, because the fixed sentences match gh's (and git's)
    // text; LC_CTYPE keeps the character set. LC_ALL would override both, so
    // its value moves to LC_CTYPE.
    const OURS: [(&str, &str); 5] = [
        ("LC_MESSAGES", "C"),
        ("LANGUAGE", "C"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("NO_COLOR", "1"),
    ];
    const DROPPED: [&str; 16] = [
        "GH_HOST",
        "GH_REPO",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GH_DEBUG",
        "DEBUG",
        "GH_PAGER",
        "PAGER",
        "GH_FORCE_TTY",
        // What changes the shape of the output: colour, widths, styles and the
        // accessible modes.
        "CLICOLOR_FORCE",
        "GH_ACCESSIBLE_PROMPTER",
        "GH_COLOR_LABELS",
        "GH_ACCESSIBLE_COLORS",
        "GH_MDWIDTH",
        "GLAMOUR_STYLE",
        "GH_SPINNER_DISABLED",
    ];
    let vars: Vec<_> = vars.into_iter().collect();
    let lc_all = vars
        .iter()
        .find(|(name, value)| name == "LC_ALL" && !value.is_empty())
        .map(|(_, value)| value.clone());
    let mut env: Vec<_> = vars
        .into_iter()
        .filter(|(name, _)| {
            let name = name.to_string_lossy();
            name != "PATH"
                && name != "LC_ALL"
                && !(lc_all.is_some() && name == "LC_CTYPE")
                && !DROPPED.contains(&&*name)
                && !OURS.iter().any(|(ours, _)| *ours == name)
        })
        .collect();
    env.extend(OURS.map(|(n, v)| (n.into(), v.into())));
    env.extend(lc_all.map(|value| ("LC_CTYPE".into(), value)));
    env.push(("PATH".into(), path.to_owned()));
    env
}

async fn gh(
    host: &ToolHost,
    planned: &Planned,
    argv: Vec<String>,
    timeout: Duration,
    pin_host: bool,
) -> std::io::Result<Split> {
    let run = gh_run(host, planned, argv, timeout, pin_host);
    spawn_capped(run, STDOUT_CAP).await
}

/// [`gh`] with `body` on its stdin: the text of a write is never an argument.
async fn gh_fed(
    host: &ToolHost,
    planned: &Planned,
    argv: Vec<String>,
    body: Vec<u8>,
    timeout: Duration,
) -> std::io::Result<Split> {
    let run = gh_run(host, planned, argv, timeout, false);
    spawn_capped_fed(run, body, STDOUT_CAP).await
}

fn gh_run(
    host: &ToolHost,
    planned: &Planned,
    argv: Vec<String>,
    timeout: Duration,
    pin_host: bool,
) -> Run {
    let path = host.gh.path();
    let mut env = gh_env(std::env::vars_os(), &path);
    // `project` takes no `--repo` to carry the host, so it is pinned here.
    if pin_host {
        env.push(("GH_HOST".into(), "github.com".into()));
    }
    Run {
        program: planned.program.clone(),
        argv: argv.into_iter().map(OsString::from).collect(),
        cwd: PathBuf::from("/"),
        env,
        timeout,
    }
}

/// The fork note of the repository: `O/R is a fork of P/Q; the parent is not
/// read`, nothing for a plain repository, `fork status unknown` when the probe
/// failed. Success, a timeout and a logged-out `gh` are cached for the run. The parent is validated as a slug
/// and never read.
async fn fork_note(host: &ToolHost, planned: &Planned) -> String {
    let key = planned.slug.to_string();
    if let Some(note) = lock_set(&host.gh.forks).get(&key) {
        return note.clone();
    }
    let Ok(split) = gh(
        host,
        planned,
        pure::fork_argv(&planned.slug),
        host.gh.probe_bound,
        false,
    )
    .await
    else {
        return FORK_UNKNOWN.to_owned();
    };
    // A timeout or a logged-out `gh` would happen again: remember it, so the
    // later calls of the run do not pay the probe (up to the bound) again.
    let stderr = String::from_utf8_lossy(&split.stderr);
    if split.ended.timed_out || split.ended.exit == Some(4) || stderr.contains("gh auth login") {
        lock_set(&host.gh.forks).insert(key, FORK_UNKNOWN.to_owned());
        return FORK_UNKNOWN.to_owned();
    }
    let json = (split.ended.exit == Some(0) && !split.over && !split.ended.timed_out)
        .then(|| serde_json::from_slice::<serde_json::Value>(&split.stdout).ok())
        .flatten()
        .filter(|v| v["isFork"].is_boolean());
    let Some(json) = json else {
        return FORK_UNKNOWN.to_owned();
    };
    let note = if json["isFork"] == true {
        let (owner, name) = (&json["parent"]["owner"]["login"], &json["parent"]["name"]);
        match (owner.as_str(), name.as_str()) {
            (Some(o), Some(n)) => match pure::slug_of(&format!("https://github.com/{o}/{n}")) {
                Some(parent) => format!("{key} is a fork of {parent}; the parent is not read"),
                None => format!("{key} is a fork; the parent is not read"),
            },
            _ => format!("{key} is a fork; the parent is not read"),
        }
    } else {
        String::new()
    };
    lock_set(&host.gh.forks).insert(key, note.clone());
    note
}

/// A fixed lazarobox sentence for a known kind of `gh` failure, picked by
/// substrings of its stderr. Never `gh`'s own text: only our constants leave
/// here, and an unknown stderr gives `None`. Rate limit goes first because it
/// rides on an `HTTP 403`.
pub(super) fn why_failed(stderr: &str) -> Option<&'static str> {
    let low = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| low.contains(n));
    if has(&["rate limit", "http 429"]) {
        Some("rate limit reached")
    } else if has(&[
        "http 404",
        "http 403",
        "could not resolve to a",
        "resource not accessible",
    ]) {
        Some("not found or no access")
    } else if has(&[
        "error connecting to",
        "no such host",
        "i/o timeout",
        "connection refused",
        "network is unreachable",
    ]) {
        Some("network error")
    } else {
        None
    }
}

/// The read-only OAuth scopes a lazarobox sentence may name. A scope is named
/// only when it is one of these and sits in the required part of the message,
/// so no text of `gh` is ever copied.
const KNOWN_SCOPES: [&str; 5] = ["read:project", "project", "read:org", "read:user", "repo"];

/// The scope `gh` says is required: the words inside the `[...]` after
/// `required scope`, else the word after `gh auth refresh -s`. `None` unless
/// every word is a known scope; the first is named.
fn required_scope(low: &str) -> Option<&'static str> {
    let words = |text: &str| -> Vec<String> {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '-')))
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let after = |marker: &str| low.find(marker).map(|i| &low[i + marker.len()..]);
    let listed = after("required scope").and_then(|rest| {
        rest.split_once('[')?
            .1
            .split_once(']')
            .map(|(inside, _)| words(inside))
    });
    let listed = listed.or_else(|| {
        after("gh auth refresh -s").map(|rest| words(rest).into_iter().take(1).collect())
    })?;
    let known = |w: &String| KNOWN_SCOPES.iter().find(|k| **k == w);
    listed
        .iter()
        .all(|w| known(w).is_some())
        .then(|| known(listed.first()?))
        .flatten()
        .copied()
}

/// The fixed sentence for an authentication, scope or repository failure of
/// `gh`, picked by substrings of its stderr: what to run, never `gh`'s text.
/// A rate limit is not one of these: it keeps its own cause. A `project` read
/// needs `read:project` and is never told to ask for the scope that writes.
fn auth_failure(stderr: &str, project: bool) -> Option<String> {
    let low = stderr.to_ascii_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| low.contains(n));
    if has(&["rate limit", "http 429"]) {
        return None;
    }
    if has(&[
        "required scope",
        "insufficient_scopes",
        "missing scope",
        "missing the scope",
    ]) {
        let scope = match required_scope(&low) {
            None | Some("project") if project => Some("read:project"),
            scope => scope,
        };
        return Some(match scope {
            Some(scope) => format!(
                "gh's token lacks the {scope} scope: run gh auth refresh -s {scope} in a shell pane and try again"
            ),
            None => SCOPE_UNKNOWN.to_owned(),
        });
    }
    if has(&[
        "http 401",
        "bad credentials",
        "authentication required",
        "token in gh_token is invalid",
        "token in github_token is invalid",
        "token is invalid",
    ]) {
        return Some(TOKEN_REJECTED.to_owned());
    }
    has(&[
        "failed to run git: fatal: not a git repository",
        "no git remotes found",
        "none of the git remotes configured for this repository point to a known github host",
    ])
    .then(|| NOT_GITHUB.to_owned())
}

/// The most characters of `gh`'s stderr the user is shown.
const STDERR_SHOWN: usize = 300;

/// `gh`'s stderr as one clean line for the user's notice: escapes and control
/// characters gone, spaces folded, cut at [`STDERR_SHOWN`] with an ellipsis.
fn shown_stderr(stderr: &str) -> String {
    let line = redact_tokens(&clean(stderr))
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    match line.char_indices().nth(STDERR_SHOWN) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line,
    }
}

/// The notice for the user about a `gh` that exited badly: its own stderr.
/// Shown in the pane only; it is never part of the result the model reads,
/// because that text can carry third-party issue text.
fn stderr_notice(code: i32, stderr: &str) -> String {
    match shown_stderr(stderr) {
        said if said.is_empty() => format!("{GH_FAILED_NOTICE}{code}) and printed nothing"),
        said => format!("{GH_FAILED_NOTICE}{code}), it said: {said}"),
    }
}

/// What `gh` prints for a project number the owner does not have.
const NO_PROJECT: &str = "Could not resolve to a ProjectV2 with the number";

/// The fixed sentence for a `gh` that ended badly, and the user's notice with
/// `gh`'s stderr when it exited badly. The sentence is never `gh`'s own text.
fn failure(split: &Split, call: &GhCall, slug: &Slug) -> Option<(String, Option<String>)> {
    let ended = &split.ended;
    let stderr = String::from_utf8_lossy(&split.stderr);
    let number = match *call {
        GhCall::IssueView { number, .. } | GhCall::PrView { number } => Some(number),
        _ => None,
    };
    let mut notice = None;
    let sentence = if ended.timed_out {
        TIMED_OUT.to_owned()
    } else if split.over {
        match call {
            GhCall::IssueView { comments: true, .. } => TOO_LARGE_COMMENTS,
            GhCall::ProjectItems { .. } => TOO_LARGE_ITEMS,
            _ => TOO_LARGE,
        }
        .to_owned()
    } else if ended.exit == Some(4) {
        LOGGED_OUT.to_owned()
    } else if let (Some(1), Some(n), true) =
        (ended.exit, number, stderr.contains("with the number of"))
    {
        format!("#{n} was not found in {slug}")
    } else if let (Some(1), GhCall::ProjectItems { number, .. }, true) =
        (ended.exit, call, stderr.contains(NO_PROJECT))
    {
        let owner = call.project_owner(slug).map(|o| o.to_string());
        format!(
            "project #{number} of {} was not found",
            owner.unwrap_or_default()
        )
    } else if let (Some(code), Some(auth)) = (
        ended.exit.filter(|code| *code != 0),
        auth_failure(&stderr, call.is_project()),
    ) {
        notice = Some(stderr_notice(code, &stderr));
        auth
    } else if stderr.contains("gh auth login") {
        LOGGED_OUT.to_owned()
    } else if ended.exit != Some(0) {
        match ended.exit {
            Some(code) => {
                notice = Some(stderr_notice(code, &stderr));
                match why_failed(&stderr) {
                    Some(why) => format!("gh failed (exit {code}): {why}"),
                    None => format!("gh failed (exit {code})"),
                }
            }
            None => "gh failed".to_owned(),
        }
    } else {
        return None;
    };
    Some((sentence, notice))
}

/// Runs the read. `GithubStarted` goes out first on the turn's ordered
/// channel, so it precedes the result and the next round's call; from there
/// every ending, a failure included, has started the conversation's block.
pub(super) async fn run(
    host: &ToolHost,
    scope: &TurnScope,
    call: &GhCall,
    mut planned: Planned,
) -> (Outcome, ToolStatus, String) {
    let repo = call.repository(&planned.slug);
    let origin = std::mem::replace(&mut planned.slug, repo);
    // With no nonce the result cannot be wrapped, so `gh` must not run.
    let Some(nonce) = new_nonce() else {
        return ended(ToolStatus::Error, NO_NONCE.to_owned(), NO_NONCE);
    };
    if scope.events.send(StreamEvent::GithubStarted).await.is_err() {
        return ended(ToolStatus::Error, CANCELLED.to_owned(), CANCELLED);
    }
    // From the next call on, the conversation's file reads ask on `*-cloud`.
    scope.github_read.store(true, Ordering::Relaxed);
    scope.shell_blocked.store(true, Ordering::Relaxed);
    // A project read names no repository: there is no fork to note.
    let mut note = match call {
        call if call.is_project() => String::new(),
        _ => fork_note(host, &planned).await,
    };
    let argv = pure::argv(call, &planned.slug);
    // An empty vector is a call that could not be built: nothing runs.
    if argv.is_empty() {
        return ended(ToolStatus::Error, START_FAILED.to_owned(), START_FAILED);
    }
    let split = match gh(host, &planned, argv, host.gh.bound, call.is_project()).await {
        Ok(split) => split,
        Err(_) => return ended(ToolStatus::Error, START_FAILED.to_owned(), START_FAILED),
    };
    if let Some((why, notice)) = failure(&split, call, &planned.slug) {
        if let Some(line) = notice {
            let _ = scope.events.send(StreamEvent::Notice(line)).await;
        }
        return ended(ToolStatus::Error, why.clone(), &why);
    }
    let mut json = String::from_utf8_lossy(&split.stdout).into_owned();
    // The user said yes to a name: GitHub may have followed it to another.
    if planned.slug != origin {
        let asked = &planned.slug;
        match render::moved(&json, asked) {
            Ok(None) => {}
            Ok(Some(now)) => {
                let why = format!(
                    "{asked} is {now} on GitHub now: nothing was read; ask for {now} by its name"
                );
                return ended(ToolStatus::Error, why.clone(), &why);
            }
            Err(_) => return ended(ToolStatus::Error, UNREADABLE.to_owned(), UNREADABLE),
        }
    }
    if matches!(call, GhCall::ProjectItems { .. }) {
        (json, note) = accepted_items(host, scope, call, &origin, json).await;
    }
    match render::render(&nonce, call, &planned.slug, &note, &json) {
        Ok(out) => ended(ToolStatus::Ok, out.text, &out.summary),
        Err(_) => ended(ToolStatus::Error, UNREADABLE.to_owned(), UNREADABLE),
    }
}
