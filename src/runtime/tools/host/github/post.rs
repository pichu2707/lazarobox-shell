//! The writes to GitHub in the host (#543). The text is judged and the
//! repository read before the question; after the user's `y` only the frozen
//! write of the review is sent, once, with the text on stdin. Every ending
//! says whether something was sent, was not, or may have been: a write is
//! never tried again by lazarobox.

use std::{io, sync::Arc, time::Duration};

use serde_json::Value;

use super::{
    LOGGED_OUT, Planned, START_FAILED, TIMED_OUT, auth_failure, gh, gh_fed, plan, stderr_notice,
    why_failed,
};
use crate::{
    core::ai::{
        chat::{
            engine::{CallId, StreamEvent},
            review::{GithubWriteReview, WriteFacts},
        },
        tools::{
            diff::escape,
            git::{
                check_branch,
                remote::{check_push_branch, check_sha},
            },
            github_write::{
                GhWrite, Left, Pull, RepoFacts, SUBJECTS_MAX, Target, Visibility, ahead_argv,
                branch_argv, left, open_argv, open_link, read_repo, read_target, repo_argv,
                target_argv,
            },
        },
    },
    runtime::tools::{
        git::{branch_and_commit, origin_count},
        host::{Outcome, ToolHost, ToolStatus, TurnScope, ended, git::locate_git},
        runner::Split,
    },
};

const MOVED: &str = "not sent: the branch, its commits or the repository changed while the question was open; ask again";

/// A write whose question was built: what runs it, and what the user reads.
pub(in crate::runtime::tools::host) struct Ready {
    planned: Planned,
    pub(in crate::runtime::tools::host) review: Arc<GithubWriteReview>,
}

/// Judges a write before it asks. A refusal opens no question, sends nothing
/// and says why; a secret is named by its kind and never repeated.
pub(in crate::runtime::tools::host) async fn prepare(
    host: &ToolHost,
    scope: &TurnScope,
    write: &GhWrite,
    restored: &[String],
) -> Result<Ready, String> {
    if let Some(kind) = write.secret() {
        return Err(format!(
            "not sent: the text holds {kind}; take it out and try again"
        ));
    }
    let planned = plan(host, scope).await?;
    one_origin(host, scope).await?;
    let repo = repo_facts(host, &planned).await?;
    let (target, pull) = match write {
        GhWrite::Comment { number, .. } => (Some(target(host, &planned, *number).await?), None),
        GhWrite::PrCreate { .. } => {
            let base = repo.default_branch.as_deref();
            (None, Some(pull(host, scope, &planned, base).await?))
        }
    };
    let facts = WriteFacts {
        slug: planned.slug.clone(),
        visibility: repo.visibility,
        target,
        pull,
        github_read: scope.github_read.load(std::sync::atomic::Ordering::Relaxed),
        restored: restored.to_vec(),
    };
    let review = Arc::new(GithubWriteReview::new(write.clone(), facts));
    Ok(Ready { planned, review })
}

/// What the comment `number` lands on. Without it there is no question: the
/// user would not know whom the text answers.
async fn target(host: &ToolHost, planned: &Planned, number: u32) -> Result<Target, String> {
    let slug = &planned.slug;
    match read(host, planned, target_argv(slug, number)).await {
        Ok(json) => read_target(&json, slug, number).ok_or_else(|| {
            format!("not sent: #{number} is not an issue or pull request of {slug} now")
        }),
        Err(NoRead::Login(why)) => Err(format!("not sent: {why}")),
        Err(NoRead::Missing) => Err(format!(
            "not sent: {slug} has no issue or pull request #{number}, or your account cannot see it"
        )),
        Err(NoRead::Failed) => Err(format!(
            "not sent: could not read what #{number} is; try again"
        )),
    }
}

/// Whether `origin` has one url. With more, `git push` and the GitHub tools
/// do not agree on which repository it is.
async fn one_origin(host: &ToolHost, scope: &TurnScope) -> Result<(), String> {
    let git = locate_git(&host.gh.path());
    let count = match &git {
        Some(git) => origin_count(git, &scope.origin, host.home.as_deref()).await,
        None => return Ok(()),
    };
    match count {
        Ok(0 | 1) => Ok(()),
        Ok(n) => Err(format!(
            "not sent: origin has {n} urls, so its repository is not certain; leave one"
        )),
        Err(_) => Err("not sent: could not read the urls of origin".to_owned()),
    }
}

/// The branches and commits of a new pull request, or why there can be none.
/// The base is what GitHub says is the default branch; the head is the
/// current branch, only when GitHub has it at the same commit.
async fn pull(
    host: &ToolHost,
    scope: &TurnScope,
    planned: &Planned,
    base: Option<&str>,
) -> Result<Pull, String> {
    let slug = &planned.slug;
    let base = base.filter(|b| check_branch(b).is_ok()).ok_or_else(|| {
        format!("not sent: could not read the default branch of {slug}; try again")
    })?;
    let (head, sha) = head(host, scope).await?;
    if check_push_branch(&head, &[base]).is_err() || check_sha(&sha).is_err() {
        return Err(format!(
            "not sent: {} is the default branch or a protected one; change to a branch of its own first",
            escape(&head)
        ));
    }
    let (pushed, open, ahead) = tokio::join!(
        read(host, planned, branch_argv(slug, &head)),
        read(host, planned, open_argv(slug, &head)),
        read(host, planned, ahead_argv(slug, base, &sha)),
    );
    let pushed = match pushed {
        Err(NoRead::Missing) => {
            return Err(format!(
                "not sent: {head} is not on GitHub yet; push it with git_push first"
            ));
        }
        other => other?,
    };
    if pushed["sha"].as_str() != Some(sha.as_str()) {
        return Err(format!(
            "not sent: {head} on GitHub is not at your last commit; bring them together with git_push (or git_pull) first"
        ));
    }
    if pushed["protected"] != false {
        return Err(format!("not sent: {head} is a protected branch on GitHub"));
    }
    if let Some(url) = open_link(&open?) {
        // The link goes to the model: only one of this repository does.
        let any = GhWrite::PrCreate {
            title: String::new(),
            body: String::new(),
            draft: false,
        };
        let url = any.link(url, slug).unwrap_or_else(|| any.check_at(slug));
        return Err(format!(
            "not sent: {head} already has an open pull request: {url}"
        ));
    }
    let ahead = ahead?;
    let commits = ahead["ahead"].as_u64().ok_or(NoRead::Failed)?;
    if commits == 0 {
        return Err(format!("not sent: {head} has no commits that {base} lacks"));
    }
    let subjects = ahead["subjects"].as_array().into_iter().flatten();
    let subjects = subjects.filter_map(|s| s.as_str().map(str::to_owned));
    Ok(Pull {
        subjects: subjects.take(SUBJECTS_MAX).collect(),
        base: base.to_owned(),
        head,
        sha,
        commits,
    })
}

/// The current branch of the chat's folder and its commit.
async fn head(host: &ToolHost, scope: &TurnScope) -> Result<(String, String), String> {
    let git = locate_git(&host.gh.path()).ok_or("could not read the current branch")?;
    match branch_and_commit(&git, &scope.origin, host.home.as_deref()).await {
        Ok(Some(found)) => Ok(found),
        Ok(None) => Err("not sent: the folder is on no branch (detached HEAD) or has no commit; change to a branch first".to_owned()),
        Err(_) => Err("not sent: could not read the current branch".to_owned()),
    }
}

/// Why a read before the question gave nothing.
enum NoRead {
    /// GitHub does not have it, or the account cannot see it.
    Missing,
    Login(String),
    Failed,
}

impl From<NoRead> for String {
    fn from(why: NoRead) -> String {
        match why {
            NoRead::Login(why) => format!("not sent: {why}"),
            NoRead::Missing | NoRead::Failed => {
                "not sent: GitHub did not tell what the pull request would hold; try again"
                    .to_owned()
            }
        }
    }
}

/// One read of `gh` that answers with JSON.
async fn read(host: &ToolHost, planned: &Planned, argv: Vec<String>) -> Result<Value, NoRead> {
    let split = gh(host, planned, argv, host.gh.probe_bound, false).await;
    let split = split.map_err(|_| NoRead::Login(START_FAILED.to_owned()))?;
    if split.ended.timed_out || split.over {
        return Err(NoRead::Failed);
    }
    if split.ended.exit != Some(0) {
        let stderr = String::from_utf8_lossy(&split.stderr);
        return Err(match (no_login(&split, &stderr), why_failed(&stderr)) {
            (Some(why), _) => NoRead::Login(why),
            (None, Some("not found or no access")) => NoRead::Missing,
            _ => NoRead::Failed,
        });
    }
    serde_json::from_slice(&split.stdout).map_err(|_| NoRead::Failed)
}

/// Who can read the repository. An answer that rules the write out refuses
/// it; any other failure only leaves the question without the fact.
async fn repo_facts(host: &ToolHost, planned: &Planned) -> Result<RepoFacts, String> {
    let slug = &planned.slug;
    match read(host, planned, repo_argv(slug)).await {
        Ok(json) => read_repo(&json, slug),
        Err(NoRead::Login(why)) => Err(format!("not sent: {why}")),
        Err(NoRead::Missing) => Err(format!(
            "not sent: {slug} was not found on GitHub, or your account cannot see it"
        )),
        Err(NoRead::Failed) => Ok(RepoFacts {
            visibility: Visibility::Unknown,
            default_branch: None,
        }),
    }
}

/// Why `gh` has no login that can do it, when that is the failure.
fn no_login(split: &Split, stderr: &str) -> Option<String> {
    if split.ended.exit == Some(4) {
        return Some(LOGGED_OUT.to_owned());
    }
    auth_failure(stderr, false)
        .or_else(|| (stderr.contains("gh auth login")).then(|| LOGGED_OUT.to_owned()))
}

/// Whether the write still goes where, and with the commits, the user read.
fn same(now: &WriteFacts, shown: &WriteFacts) -> bool {
    (&now.slug, now.visibility, &now.pull) == (&shown.slug, shown.visibility, &shown.pull)
}

/// Why the comment must not go out now: more people than the question said may
/// read the repository, or it cannot be told any more.
async fn reopened(host: &ToolHost, ready: &Ready) -> Option<String> {
    let facts = ready.review.facts();
    if facts.visibility == Visibility::Public {
        return None;
    }
    let now = repo_facts(host, &ready.planned).await;
    match now.map(|repo| repo.visibility) {
        Ok(now) if now == facts.visibility || now == Visibility::Private => None,
        Ok(_) => Some(format!(
            "not sent: who can read {} changed while the question was open, or cannot be told now; ask again",
            facts.slug
        )),
        Err(why) => Some(why),
    }
}

/// Sends the write the user read. Called only after their `y`.
pub(in crate::runtime::tools::host) async fn send(
    host: &ToolHost,
    scope: &TurnScope,
    ready: Ready,
    id: CallId,
) -> (Outcome, ToolStatus, String) {
    let (write, facts) = (ready.review.write(), ready.review.facts());
    let (what, slug) = (write.what(), &facts.slug);
    // The branches are read again: the user said yes to these commits.
    let moved = if facts.pull.is_some() {
        match prepare(host, scope, write, &facts.restored).await {
            Ok(now) if same(now.review.facts(), facts) => None,
            Ok(_) => Some(MOVED.to_owned()),
            Err(why) => Some(why),
        }
    } else {
        reopened(host, &ready).await
    };
    if let Some(why) = moved {
        return ended(ToolStatus::Error, why.clone(), &why);
    }
    let Some((argv, stdin)) = write.request(slug, facts.pull.as_ref()) else {
        return ended(ToolStatus::Error, MOVED.to_owned(), MOVED);
    };
    // The row says it runs: a turn that ends from here on tells the user that
    // the write may have gone out.
    let live = StreamEvent::ToolLive {
        id,
        lines: Vec::new(),
    };
    let _ = scope.events.send(live).await;
    let bound: Duration = host.gh.bound;
    let sent = gh_fed(host, &ready.planned, argv, stdin, bound).await;
    let unknown = |why: &str| {
        format!(
            "{why}: the {what} may have been sent; check {} before it is sent again",
            write.check_at(slug)
        )
    };
    let (split, why) = match sent {
        // Only a start that failed proves that nothing ran.
        Err(e) if e.kind() == io::ErrorKind::Other => (None, unknown("gh did not end well")),
        Err(_) => (None, format!("not sent: {START_FAILED}")),
        Ok(split) => {
            let stdout = String::from_utf8_lossy(&split.stdout).into_owned();
            if let Some(url) = write.link(&stdout, slug) {
                return ended(ToolStatus::Ok, format!("{what} sent: {url}"), &url);
            }
            let stderr = String::from_utf8_lossy(&split.stderr).into_owned();
            let why = if split.ended.timed_out {
                unknown(TIMED_OUT)
            } else if split.ended.exit == Some(0) {
                unknown("gh reported no link")
            } else if let Some(why) = no_login(&split, &stderr) {
                format!("not sent: {why}")
            } else {
                match left(&stderr) {
                    Left::Refused(why) => format!("not sent: {why}"),
                    Left::Unknown => unknown("gh failed"),
                }
            };
            (Some((split, stderr)), why)
        }
    };
    // What `gh` said is for the user only; the model gets our sentence.
    let said = split
        .and_then(|(split, stderr)| Some((split.ended.exit.filter(|code| *code != 0)?, stderr)));
    let notices = [
        said.map(|(code, stderr)| stderr_notice(code, &stderr)),
        why.contains("may have been sent").then(|| why.clone()),
    ];
    for line in notices.into_iter().flatten() {
        let _ = scope.events.send(StreamEvent::Notice(line)).await;
    }
    ended(ToolStatus::Error, why.clone(), &why)
}
