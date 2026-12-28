//! `git_fetch` in the host (#973). A call is judged here BEFORE the user is
//! asked (a detached HEAD, no `origin`, a URL the policy refuses, a host that
//! leads to a local address) and again after the `y`, because the repo may
//! have changed while the prompt was open. Everything that touches the user's
//! repo runs in the jail; the one unjailed git runs only in the store
//! (`runtime/tools/git/net`). The lock order is always `git_net`, then
//! `git_write`.

use std::{
    collections::HashMap,
    fmt,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use tokio::sync::MutexGuard;

use super::{
    Outcome, ToolHost, ToolStatus, TurnScope, ended,
    exec::{IN_REVIEW, NO_JAIL, PROPOSE_FIRST, find},
    git::{
        COULD_NOT, FAILED, NO_GIT, NOT_A_REPO, NOT_A_REPO_INIT, Opened, REPO_REFUSED, TOO_OLD,
        exec, executable, finish, open, or_init, ready, text_of, worker_of,
    },
};
use crate::{
    core::ai::{
        chat::{approval::ApprovalAsk, remote_ask::RemoteAsk},
        toolchain::{Layout, SYSTEM_RX, Vars, env::scrub, toolchain_spec_listed},
        tools::{
            ToolError,
            allow::Program,
            git::{
                Current, base_branch_argv, check_branch, current_branch_argv, default_branch_argv,
                parse_base, parse_count, parse_current,
                remote::{
                    PushBranch, RemoteOp, check_push_branch, check_sha, count_dirty, dirty_argv,
                    head_commit_argv, is_ancestor_argv, merge_argv,
                    notice::{
                        NO_SSH_CONFIG, PushEnd, host_key_alias_note, judge_push, push_unclear,
                        shown, tidy_remote,
                    },
                    object_format_argv, origin_urls_argv, outgoing_count_argv, outgoing_list_argv,
                    outgoing_log_argv, parse_tips, remote_branch_argv, remote_default, remote_tip,
                    resolve::{Resolver, SystemResolver},
                    url::{RemoteUrl, UrlError, check_url},
                },
            },
            hint::{Cond, Fix, Hint, REFUSED},
            mcp::refusal_text,
            paths::REFUSED as PATH_REFUSED,
        },
    },
    runtime::tools::{
        git::net::{
            self as remote_net, DATA_LIMIT, NetCtx, NetFault, NetSetup, NetStore, STORE_MAX,
            Vetted, guard::passwd_home, store_parent,
        },
        git::{Output, Ran, status_output},
        integrity::Change,
        new_nonce,
    },
};

/// How long one network step may take, and the biggest file it may write.
const NET_TIMEOUT: Duration = Duration::from_secs(120);
const FSIZE: u64 = 1024 * 1024 * 1024;

const TIMED_OUT: &str = "git timed out";
const NO_SSH: &str = "ssh was not found in a place lazarobox may run it from (such as /usr/bin)";
const NO_UPDATE: &str =
    "the fetch ended well but refs/remotes/origin did not move to it; nothing else was changed";
const NOT_PACKED: &str = "the local copy of origin's history could not be packed";
const NOT_SET_UP: &str = "remote git could not be set up for this repo";
const OUTGOING_SHOWN: usize = 10;
/// The most outgoing commits a push may carry (see [`Net::outgoing_limit`]).
pub(super) const OUTGOING_LIMIT: usize = 500;
// The list of 500 full shas (sha256: 65 bytes a line) must fit what a git
// step keeps of its output, or a cut list would read as a failure.
const _: () = assert!(
    OUTGOING_LIMIT * 65 < crate::core::ai::tools::run::HEAD + crate::core::ai::tools::run::TAIL
);
const NOT_AT_SHA: &str = "the merge ended well but HEAD is not the fetched commit; check the repo";
/// How long the fast-forward may take: a `post-merge` hook runs in the jail.
const MERGE_TIMEOUT: Duration = Duration::from_secs(120);

/// What the host knows about the network step, and what a test replaces.
pub(super) struct Net {
    /// The ssh program; `None` looks for one in the system places.
    pub(super) ssh: Option<PathBuf>,
    pub(super) resolver: Arc<dyn Resolver>,
    /// Where the stores live; `None` is the XDG state folder.
    pub(super) store_parent: Option<PathBuf>,
    /// The home of the password database; `None` asks the system.
    pub(super) passwd_home: Option<PathBuf>,
    pub(super) timeout: Duration,
    /// Another limit for the push step alone.
    #[cfg(test)]
    pub(super) push_timeout: Option<Duration>,
    /// The origin URL the user approved last, per repo (its common git dir):
    /// kept only to flag a URL that changed since, never to skip a question.
    pub(super) approved: Mutex<HashMap<String, String>>,
    /// The most outgoing commits a push may carry: the full list is kept to
    /// check the push after the `y`, and git's captured output is bounded.
    pub(super) outgoing_limit: usize,
}

impl Net {
    pub(super) fn system() -> Self {
        Self {
            ssh: None,
            resolver: Arc::new(SystemResolver),
            store_parent: None,
            passwd_home: None,
            timeout: NET_TIMEOUT,
            #[cfg(test)]
            push_timeout: None,
            approved: Mutex::default(),
            outgoing_limit: OUTGOING_LIMIT,
        }
    }

    fn last_approved(&self, repo: &str) -> Option<String> {
        let map = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        map.get(repo).cloned()
    }

    fn approve(&self, repo: &str, url: &str) {
        let mut map = self.approved.lock().unwrap_or_else(PoisonError::into_inner);
        map.insert(repo.to_owned(), url.to_owned());
    }
}

/// Everything one remote step holds: the opened repo, the vetted store and the
/// ask built from them. The caller holds `git_net` while this lives.
struct Step {
    opened: Opened,
    ctx: NetCtx,
    store: NetStore,
    vetted: Vetted,
    url: RemoteUrl,
    op: RemoteOp,
    /// A push: the branch that passed the protected-branch rule.
    allowed: Option<PushBranch>,
    branch: String,
    old: Option<String>,
    ask: RemoteAsk,
    /// The store holds no fetched commit yet: this is its first use.
    first: Option<String>,
}

/// Why a step that did not end well is told as it is: a step that ran out of
/// time is not "git failed" (#973, 3.16).
pub(super) fn unfinished(timed_out: bool) -> &'static str {
    if timed_out { TIMED_OUT } else { FAILED }
}

fn tool(op: RemoteOp) -> &'static str {
    match op {
        RemoteOp::Fetch => "git_fetch",
        RemoteOp::Pull => "git_pull",
        RemoteOp::Push => "git_push",
    }
}

fn model(cond: Cond, why: impl Into<String>, fix: impl Into<String>) -> Hint {
    Hint::new(cond, why, Fix::Model(fix.into()))
}

fn user(cond: Cond, why: impl Into<String>, fix: impl Into<String>) -> Hint {
    Hint::new(cond, why, Fix::User(fix.into()))
}

/// `ready` or `open` refused: today's cause. Only a batch that is staged is
/// the model's to clear; the rest (a folder, a drive, the sandbox, a tool this
/// chat lacks) is the user's, and no fix sends the model to call again.
pub(super) fn not_ready(why: &str, tool: &str) -> Hint {
    let why = why.trim_start_matches(REFUSED);
    if why == PROPOSE_FIRST {
        let fix = format!("propose them with propose_batch, then call {tool} again");
        return model(Cond::GitReady, why, fix);
    }
    // A reason that names `/cd <project folder>` already says what to do.
    let fix = match why {
        NO_GIT | TOO_OLD => "install git 2.32 or newer in a system place, then ask again",
        NOT_A_REPO => "use a folder that is a git repository (/cd), then ask again",
        NOT_A_REPO_INIT => {
            "create one with git_init, or use a folder that is a git repository (/cd), then ask again"
        }
        REPO_REFUSED => {
            "use a project folder with an ordinary git repository (not under /tmp, not your home, no .git file that points elsewhere), with /cd, then ask again"
        }
        COULD_NOT => "check that git and its sandbox helper can run here, then ask again",
        NO_JAIL => {
            "run lazarobox on a system whose kernel has Landlock ABI 3 or newer, then ask again"
        }
        IN_REVIEW => "apply or reject the batch under review, then ask again",
        PATH_REFUSED => "set the chat's folder with /cd <project folder>, then ask again",
        _ if why == refusal_text(ToolError::UnknownTool) => {
            "use a chat that offers the git tools, then ask again"
        }
        _ => "clear that cause, then ask again",
    };
    user(Cond::GitReady, why, fix)
}

/// Git failed or timed out while it read the repository.
pub(super) fn readable(why: &str) -> Hint {
    let fix = "run git_status to look; if it fails too, tell the user";
    let why = format!("{why} while reading the repository");
    model(Cond::GitReadable, why, fix)
}

pub(super) fn not_plain(why: &str) -> Hint {
    user(Cond::NamesPlain, why, "use a plain, shorter name")
}

pub(super) fn one_origin(why: &str) -> Hint {
    let fix = "leave one remote named origin with one URL";
    user(Cond::OneOrigin, why, fix)
}

/// A pull cannot start without a commit; a push can commit first.
pub(super) fn no_commit(op: RemoteOp) -> Hint {
    let why = "the repository has no commit yet";
    if op == RemoteOp::Push {
        let fix = "commit with git_add and git_commit first, then call git_push again";
        return model(Cond::HasCommit, why, fix);
    }
    let fix = "make the first commit or clone the repository";
    user(Cond::HasCommit, why, fix)
}

pub(super) fn dirty(why: &str) -> Hint {
    let fix = "ask the user what to do with them (a commit made now can make the branches diverge), then call git_pull again once the tree is clean";
    model(Cond::TreeClean, why, fix)
}

pub(super) fn protected(why: String) -> Hint {
    let fix = "check out a feature branch and ask for the push again from there";
    user(Cond::BranchNotProtected, why, fix)
}

/// Origin, the branch or HEAD is not what the user was asked about.
pub(super) fn moved(why: &str, op: RemoteOp) -> Hint {
    let fix = format!(
        "call {} again, so the user is asked about the current state",
        tool(op)
    );
    model(Cond::SameAsApproved, why, fix)
}

pub(super) fn detached() -> Hint {
    let why = "HEAD is detached, and remote git works on the current branch of origin";
    user(Cond::OnBranch, why, "check out a branch, then ask again")
}

/// The remote did not name its default branch, so a push cannot be checked.
pub(super) fn no_default() -> Hint {
    let why = "the remote did not say which branch is its default, so this push cannot be checked against it; nothing was sent";
    let fix = "set the default branch on the remote";
    user(Cond::DefaultBranchKnown, why, fix)
}

/// The push would send commits the question did not show. A branch the remote
/// has is fixed by a fetch; for a new one only the user can fix its base.
pub(super) fn unshown_commits(branch: &str, count: usize, known: bool) -> Hint {
    let why = format!(
        "the push to origin/{} would send more than the question showed ({count} commits that were not shown); nothing was sent and the remote branch is unchanged",
        shown(branch),
    );
    if known {
        return model(
            Cond::OnlyShownCommits,
            why,
            "run git_fetch, then call git_push again",
        );
    }
    let fix = "the branch is new on the remote and its base is not in the copy lazarobox keeps: check out the base branch, run git_fetch there, then come back and ask again";
    user(Cond::OnlyShownCommits, why, fix)
}

/// The pull was fetched and kept, and cannot fast-forward: HEAD did not move.
pub(super) fn diverged(branch: &str, sha: &str) -> Hint {
    let why = format!(
        "cannot fast-forward: your branch and origin/{branch} have diverged; origin/{branch} was fetched and kept at {sha}, HEAD did not move"
    );
    user(
        Cond::CanFastForward,
        why,
        format!("merge or rebase origin/{branch} into your branch"),
    )
}

/// The remote took `sha` and the store could not record it.
pub(super) fn tip_not_kept(branch: &str, sha: &str) -> Hint {
    remote_net::tip_hint(&shown(branch), short(sha))
}

fn text(ran: &crate::runtime::tools::git::Ran) -> String {
    remote_net::raw(&ran.done)
}

/// The first `ssh` on `path` whose real path is in a system place.
fn find_ssh(path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let system = |real: &PathBuf| SYSTEM_RX.iter().any(|place| real.starts_with(place));
    let search = |path: &std::ffi::OsStr| {
        std::env::split_paths(path)
            .filter_map(|dir| executable(&dir.join("ssh")))
            .find(system)
    };
    path.and_then(search)
        .or_else(|| search(std::ffi::OsStr::new("/usr/bin:/bin:/usr/local/bin")))
}

/// Every place a worker can write, as the jails grant them: the root, the git
/// dirs, the run folders and the shared caches of every toolchain that is
/// installed (a contained run writes the project's own instead of those).
/// No config file, socket or program of the network step may lie in one.
fn writable_places(opened: &Opened) -> Vec<PathBuf> {
    let (ctx, read) = (&opened.ctx, &*opened.read);
    let mut places = vec![ctx.root.clone(), ctx.scratch_parent.clone()];
    places.extend(opened.repo.dirs.rw.clone());
    let scrubbed = scrub(read, &ctx.root, &ctx.scratch_parent);
    let path = scrubbed.iter().find(|(name, _)| name == "PATH");
    let var = |name: &str| read(name).and_then(|v| std::fs::canonicalize(v).ok());
    for tool in [
        Program::Cargo,
        Program::Npm,
        Program::Pnpm,
        Program::Yarn,
        Program::Bun,
        Program::Pytest,
        Program::Go,
        Program::Python3,
    ] {
        let Some(program) = find(tool, &ctx.root, path.map(|(_, v)| v.as_os_str())) else {
            continue;
        };
        let layout = Layout {
            tool,
            home: ctx.home.clone(),
            root: ctx.root.clone(),
            program,
            tmp: ctx.scratch_parent.join("net"),
            vars: Vars {
                cargo_home: var("CARGO_HOME"),
                rustup_home: var("RUSTUP_HOME"),
                goroot: var("GOROOT"),
            },
            started: Vec::new(),
        };
        let resolve = |p: &std::path::Path| crate::runtime::jail::resolve(p);
        if let Ok(spec) = toolchain_spec_listed(&layout, &resolve, &crate::runtime::jail::list) {
            places.extend(spec.rwx.into_iter().chain(spec.rw).chain(spec.rw_files));
        }
    }
    places.sort();
    places.dedup();
    places
}

/// The checked setup of the network step for this repo: the passwd home, the
/// ssh config of that home when it exists (else the user is told), and the
/// `KnownHostsCommand` probe of ssh.
async fn net_ctx(host: &ToolHost, opened: &Opened) -> Result<(NetCtx, Option<&'static str>), Hint> {
    let unset = || user(Cond::NetSetupSafe, NOT_SET_UP, remote_net::REPORT);
    let seam = &host.exec.net;
    let read = &*opened.read;
    let path = read("PATH");
    let ssh = seam
        .ssh
        .clone()
        .or_else(|| find_ssh(path.as_deref()))
        .ok_or_else(|| {
            let fix = "install OpenSSH in a system place such as /usr/bin, then ask again";
            user(Cond::NetSetupSafe, NO_SSH, fix)
        })?;
    let parent = seam
        .store_parent
        .clone()
        .or_else(|| store_parent(read))
        .ok_or_else(|| {
            let why = "remote git has no folder for its copy of origin's history: neither XDG_STATE_HOME nor HOME is set";
            let fix = "start lazarobox with HOME set (or XDG_STATE_HOME set to a private absolute path), then ask again";
            user(Cond::NetSetupSafe, why, fix)
        })?;
    let passwd = seam.passwd_home.clone().or_else(passwd_home);
    let config = passwd
        .as_ref()
        .map(|home| home.join(".ssh/config"))
        .filter(|file| file.is_file());
    let note = config.is_none().then_some(NO_SSH_CONFIG);
    let mut setup = NetSetup {
        git: opened.ctx.git.clone(),
        ssh,
        known_hosts_command: false,
        ssh_config: config,
        store_parent: parent,
        timeout: seam.timeout,
        fsize: FSIZE,
        data_limit: DATA_LIMIT,
        store_max: STORE_MAX,
        writable: writable_places(opened),
        passwd_home: passwd,
        resolver: Arc::clone(&seam.resolver),
    };
    let probe = NetCtx::new(setup.clone()).map_err(|_| unset())?;
    setup.known_hosts_command = remote_net::ssh_known_hosts_command(&probe, read).await;
    #[allow(unused_mut)]
    let mut ctx = NetCtx::new(setup).map_err(|_| unset())?;
    #[cfg(test)]
    {
        ctx.push_timeout = seam.push_timeout;
    }
    Ok((ctx, note))
}

/// The one raw `remote.origin.url` of the repo, read in the jail from its own
/// config file.
async fn origin_of(opened: &Opened) -> Result<RemoteUrl, Hint> {
    let ran = read(opened, origin_urls_argv(&opened.repo.dir)).await?;
    let ended = &ran.done.ended;
    let none = || one_origin("this repo has no remote named origin, and remote git reads no other");
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {}
        (Some(1), false) => return Err(none()),
        _ => return Err(readable(unfinished(ended.timed_out))),
    }
    let raw = text(&ran);
    let mut values = raw.lines().filter(|line| !line.is_empty());
    match (values.next(), values.next()) {
        (Some(one), None) => check_url(one.trim()).map_err(UrlError::hint),
        (None, _) => Err(none()),
        _ => Err(one_origin(
            "origin has more than one URL in the repo config",
        )),
    }
}

/// Runs a read verb in the repo: a git that cannot run is `git_readable`.
async fn read(opened: &Opened, argv: Vec<String>) -> Result<Ran, Hint> {
    exec(opened, argv, true).await.map_err(readable)
}

/// The current branch, a plain name; a detached HEAD is refused.
async fn current_branch(opened: &Opened) -> Result<String, Hint> {
    let ran = read(opened, current_branch_argv(&opened.repo.dir)).await?;
    let ended = &ran.done.ended;
    match parse_current(ended.exit, ended.timed_out, &text(&ran)) {
        Current::Branch(name) => {
            check_branch(&name).map_err(|why| not_plain(why.reason()))?;
            Ok(name)
        }
        Current::Detached => Err(detached()),
        Current::Unknown => Err(readable(unfinished(ended.timed_out))),
    }
}

/// The local `refs/remotes/origin/<branch>` commit, `None` when there is none.
async fn local_tip(opened: &Opened, branch: &str) -> Result<Option<String>, Hint> {
    let argv =
        remote_branch_argv(&opened.repo.dir, branch).map_err(|why| not_plain(why.reason()))?;
    let ran = read(opened, argv).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {
            let sha = text(&ran).trim().to_owned();
            check_sha(&sha).map_err(|_| readable(FAILED))?;
            Ok(Some(sha))
        }
        (Some(1), false) => Ok(None),
        _ => Err(readable(unfinished(ended.timed_out))),
    }
}

/// The commit HEAD points at.
async fn head_of(opened: &Opened, op: RemoteOp) -> Result<String, Hint> {
    let ran = read(opened, head_commit_argv(&opened.repo.dir)).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {
            let sha = text(&ran).trim().to_owned();
            check_sha(&sha).map_err(|_| readable(FAILED))?;
            Ok(sha)
        }
        (Some(1), false) => Err(no_commit(op)),
        _ => Err(readable(unfinished(ended.timed_out))),
    }
}

/// Refuses a working tree with a change a fast-forward could trip over:
/// tracked (staged or not) or untracked files.
async fn check_clean(opened: &Opened) -> Result<(), Hint> {
    let ran = read(opened, dirty_argv(&opened.repo.dir)).await?;
    match status_output(&ran.done) {
        Output::Text(raw) => match count_dirty(&raw) {
            (0, 0) => Ok(()),
            (0, _) => Err(dirty("the working tree has untracked files")),
            _ => Err(dirty("tracked files have changes (staged or not)")),
        },
        Output::Truncated => Err(dirty("too many changes in the working tree to check")),
        Output::Failed => Err(readable(unfinished(ran.done.ended.timed_out))),
    }
}

/// The branch a push may send: not a protected one, by the fixed rule and by
/// what the repo says (`origin/HEAD`, `init.defaultBranch`).
async fn push_allowed(opened: &Opened, branch: &str) -> Result<PushBranch, Hint> {
    let dir = &opened.repo.dir;
    let origin = text_of(opened, base_branch_argv(dir), true).await;
    let default = text_of(opened, default_branch_argv(dir), true).await;
    let origin = origin.as_deref().and_then(parse_base);
    let default = default.map(|t| t.trim().to_owned());
    let known: Vec<&str> = [origin.as_deref(), default.as_deref()]
        .into_iter()
        .flatten()
        .filter(|name| !name.is_empty())
        .collect();
    check_push_branch(branch, &known).map_err(|_| {
        protected(format!(
            "{} is a protected branch (main, master, develop, trunk, prod, production, stable, staging, gh-pages, the default branch of origin and init.defaultBranch)",
            shown(branch)
        ))
    })
}

/// The newest outgoing subjects (at most [`OUTGOING_SHOWN`], each one clean
/// line) and how many more there are. Counted against the local
/// `refs/remotes/origin/<branch>` when it exists, else against every local
/// `refs/remotes/origin/*` ref.
async fn outgoing(
    opened: &Opened,
    branch: &str,
    sha: &str,
    have: bool,
    limit: usize,
) -> Result<(Vec<String>, usize, Vec<String>), Hint> {
    let dir = &opened.repo.dir;
    let bad = || readable(FAILED);
    // Asked first: a push too big to list is refused with its own notice.
    let count = outgoing_count_argv(dir, branch, sha, have).map_err(|_| bad())?;
    let count = text_of(opened, count, true).await;
    let count = count.as_deref().and_then(parse_count).ok_or_else(bad)?;
    if count > limit {
        return Err(too_many(count, limit, ""));
    }
    let log = outgoing_log_argv(dir, branch, sha, have, OUTGOING_SHOWN).map_err(|_| bad())?;
    let list = outgoing_list_argv(dir, branch, sha, have, limit + 1).map_err(|_| bad())?;
    let log = text_of(opened, log, true).await.ok_or_else(bad)?;
    let list = text_of(opened, list, true).await.ok_or_else(bad)?;
    let mut all = parse_tips(&list).map_err(|_| bad())?;
    all.sort();
    // The list is cut one past the limit: a push that grew since the count is
    // still refused, never a cut list.
    if all.len() > limit {
        return Err(too_many(all.len(), limit, ""));
    }
    let subjects: Vec<String> = (log.split('\0'))
        .map(|subject| subject.trim_matches('\n'))
        .filter(|subject| !subject.is_empty())
        .map(shown)
        .collect();
    let total = all.len().max(subjects.len());
    Ok((subjects.clone(), total - subjects.len(), all))
}

/// The refusal of a push with more outgoing commits than can be verified.
pub(super) fn too_many(count: usize, limit: usize, tail: &str) -> Hint {
    let why = format!("too many outgoing commits to verify ({count}, at most {limit}){tail}");
    user(
        Cond::OutgoingFits,
        why,
        "split the branch or push it by hand",
    )
}

/// Whether the repo keeps its objects as sha256.
async fn is_sha256(opened: &Opened) -> bool {
    match exec(opened, object_format_argv(&opened.repo.dir), true).await {
        Ok(ran) => text(&ran).trim() == "sha256",
        Err(_) => false,
    }
}

/// Judges the repo and builds the ask; nothing is sent to the remote. The
/// caller holds `git_net`.
async fn prepare(host: &ToolHost, scope: &TurnScope, op: RemoteOp) -> Result<Step, Hint> {
    ready(host, scope)
        .await
        .map_err(|why| not_ready(&why, tool(op)))?;
    let opened = open(host, scope)
        .await
        .map_err(|why| not_ready(or_init(host, scope, why), tool(op)))?;
    let branch = current_branch(&opened).await?;
    // A pull judges the working tree before anything else: no question, no
    // network step for a tree it would refuse anyway.
    let (head, allowed) = match op {
        RemoteOp::Pull => {
            check_clean(&opened).await?;
            (Some(head_of(&opened, op).await?), None)
        }
        // A protected branch ends here, before the question and the network.
        RemoteOp::Push => {
            let allowed = push_allowed(&opened, &branch).await?;
            (Some(head_of(&opened, op).await?), Some(allowed))
        }
        RemoteOp::Fetch => (None, None),
    };
    let url = origin_of(&opened).await?;
    let sha256 = is_sha256(&opened).await;
    let old = local_tip(&opened, &branch).await?;
    let (ctx, note) = net_ctx(host, &opened).await?;
    let timeout = ctx.timeout;
    let told = |fault: NetFault| fault.unsent_hint(&url, op, &branch, timeout);
    let common = opened.repo.dir.common().to_owned();
    let open_store = {
        let (parent, writable) = (ctx.store_parent.clone(), ctx.writable.clone());
        let (common, url) = (PathBuf::from(&common), url.clone());
        move || NetStore::open(&parent, &writable, &common, sha256, &url, None)
    };
    let store = tokio::task::spawn_blocking(open_store)
        .await
        .map_err(|_| readable(COULD_NOT))?
        .map_err(told)?;
    let read = &*opened.read;
    let vetted = remote_net::vet(&ctx, read, &store, op)
        .await
        .map_err(told)?;
    let first = remote_net::tips(&ctx, read, &store)
        .await
        .map_err(told)?
        .is_empty()
        .then(|| {
            format!(
                "remote git keeps a copy of origin's history for this repo in {}",
                shown(&store.path().to_string_lossy())
            )
        });
    // A push shows the URL it sends to (`pushInsteadOf` may differ).
    let shown_url = vetted.push_url().unwrap_or_else(|| vetted.fetch_url());
    let mut ask = RemoteAsk::new(op, shown_url, &branch).ok_or_else(|| {
        not_plain("the origin URL or the branch name has text a question cannot show whole")
    })?;
    ask.old.clone_from(&old);
    if let (RemoteOp::Push, Some(sha)) = (op, head.as_deref()) {
        let limit = host.exec.net.outgoing_limit;
        (ask.commits, ask.more, ask.outgoing) =
            outgoing(&opened, &branch, sha, old.is_some(), limit).await?;
        if shown_url != vetted.fetch_url() {
            ask.notes.push(format!(
                "the push goes to {}; origin's history is read from {}",
                shown(shown_url.as_str()),
                shown(vetted.fetch_url().as_str())
            ));
        }
    }
    ask.head = head;
    ask.changed = host
        .exec
        .net
        .last_approved(&common)
        .is_some_and(|last| last != ask.url);
    ask.notes.extend(first.clone());
    ask.notes.extend(store.evicted_note());
    ask.notes.extend(note.map(str::to_owned));
    ask.notes
        .extend(vetted.host_key_alias().map(host_key_alias_note));
    ask.worker = worker_of(scope);
    Ok(Step {
        opened,
        ctx,
        store,
        vetted,
        url,
        op,
        allowed,
        branch,
        old,
        ask,
        first,
    })
}

/// The ask of a remote verb: every check passed and nothing was sent. The
/// store is left unlocked again when this returns.
pub(super) async fn plan_remote(
    host: &ToolHost,
    scope: &TurnScope,
    op: RemoteOp,
) -> Result<ApprovalAsk, String> {
    let _net = host.git_net.lock().await;
    let step = prepare(host, scope, op)
        .await
        .map_err(|hint| hint.to_string())?;
    Ok(ApprovalAsk::GitRemote(Arc::new(step.ask)))
}

type Reply = (Outcome, ToolStatus, String);

fn fail(why: impl fmt::Display) -> Reply {
    let why = why.to_string();
    ended(ToolStatus::Error, why.clone(), &why)
}

/// The checks after the `y`: the same ones as before the question, and the
/// URL, the branch, the host and (pull) HEAD must be the ones the user read.
/// The caller holds `git_net`.
async fn approved(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
    op: RemoteOp,
) -> Result<Step, Reply> {
    let Some(ApprovalAsk::GitRemote(asked)) = reviewed else {
        return Err(fail(COULD_NOT));
    };
    if asked.op != op {
        return Err(fail(COULD_NOT));
    }
    let mut step = prepare(host, scope, op).await.map_err(fail)?;
    // The push is judged against what the user read, not a recount.
    step.ask.commits.clone_from(&asked.commits);
    step.ask.more = asked.more;
    step.ask.outgoing.clone_from(&asked.outgoing);
    let now = (&step.ask.url, &step.ask.branch, &step.ask.host);
    if now != (&asked.url, &asked.branch, &asked.host) {
        return Err(fail(moved(
            "origin or the branch changed after the question",
            op,
        )));
    }
    if step.ask.head != asked.head {
        return Err(fail(moved("HEAD moved after the question", op)));
    }
    host.exec
        .net
        .approve(step.opened.repo.dir.common(), &step.ask.url);
    Ok(step)
}

/// The approved fetch: the same checks again, then the network step, the tip,
/// the jailed import and the repack, in that order.
pub(super) async fn fetch(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
    // `git_net`, held by the caller until this returns.
    _net: MutexGuard<'_, ()>,
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let step = match approved(host, scope, reviewed, RemoteOp::Fetch).await {
        Ok(step) => step,
        Err(done) => return done,
    };
    go(host, step, &nonce).await
}

/// A fault of a network step of a fetch or a pull as the reply: the unmarked
/// notice, or the hint of a step that runs before anything is sent.
fn fault_of(step: &Step, f: &NetFault) -> Reply {
    let (url, branch, limit) = (&step.url, &step.branch, step.ctx.timeout);
    match f {
        NetFault::Unsent(_) => fail(f.hint(url, step.op, branch, limit)),
        _ => fail(f.notice(url, step.op, branch, limit)),
    }
}

/// A fault of a step that runs before anything is sent: a hint that says so.
fn early_fault_of(step: &Step, f: &NetFault) -> Reply {
    fail(f.unsent_hint(&step.url, step.op, &step.branch, step.ctx.timeout))
}

fn net_failed(step: &Step, done: &crate::runtime::tools::runner::Done, nonce: &str) -> Reply {
    let failure = remote_net::failure_of(done);
    let notice = failure.notice(&step.url, step.op, &step.branch, step.ctx.timeout);
    net_failure(notice, done, nonce)
}

/// The failed step as the reply: the notice, then the remote's own words.
fn net_failure(notice: String, done: &crate::runtime::tools::runner::Done, nonce: &str) -> Reply {
    let body = format!("{notice}\n{}", tidy_remote(nonce, &remote_net::raw(done)));
    ended(ToolStatus::Error, body, &notice)
}

/// The network step: the fetch into the store, the commit it brought and its
/// tip. Returns that commit, the one a pull merges.
async fn bring(step: &Step, nonce: &str) -> Result<String, Reply> {
    let read = &*step.opened.read;
    let (ctx, store, vetted) = (&step.ctx, &step.store, &step.vetted);
    let branch = step.branch.as_str();
    let done = (remote_net::fetch(ctx, read, store, vetted, branch).await)
        .map_err(|f| fault_of(step, &f))?;
    if done.ended.exit != Some(0) || done.ended.timed_out {
        return Err(net_failed(step, &done, nonce));
    }
    let sha = match remote_net::fetched_sha(ctx, read, store, vetted).await {
        Ok(done) if done.ended.exit == Some(0) => remote_net::raw(&done).trim().to_owned(),
        Ok(done) => return Err(fail(unfinished(done.ended.timed_out))),
        Err(f) => return Err(fault_of(step, &f)),
    };
    check_sha(&sha).map_err(|_| fail(FAILED))?;
    (remote_net::set_tip(ctx, read, store, vetted, branch, &sha).await)
        .map_err(|f| fault_of(step, &f))?;
    Ok(sha)
}

/// The jailed import into `refs/remotes/origin/<b>`. The caller holds
/// `git_write`.
async fn bring_in(step: &Step, nonce: &str) -> Result<Vec<Change>, Reply> {
    let read = &*step.opened.read;
    let ran = (remote_net::import(
        &step.opened.ctx,
        &step.opened.repo,
        &step.store,
        &step.branch,
        read,
    )
    .await)
        .map_err(|f| fault_of(step, &f))?;
    if ran.done.ended.exit == Some(0) && !ran.done.ended.timed_out {
        return Ok(ran.changes);
    }
    let reason = format!(
        "{}: the import into your repo did not finish",
        unfinished(ran.done.ended.timed_out)
    );
    let raw = remote_net::raw(&ran.done);
    let body = format!("{reason}\n{}", tidy_remote(nonce, &raw));
    Err(finish(
        &step.opened,
        ran.changes,
        (ToolStatus::Error, &reason),
        body,
        nonce,
    ))
}

/// The network step and what follows it, under the store lock of `step`.
async fn go(host: &ToolHost, step: Step, nonce: &str) -> Reply {
    let sha = match bring(&step, nonce).await {
        Ok(sha) => sha,
        Err(done) => return done,
    };
    // The jailed import writes the user's repo: under `git_write`.
    let changes = {
        let _writing = host.git_write.lock().await;
        bring_in(&step, nonce).await
    };
    let changes = match changes {
        Ok(changes) => changes,
        Err(done) => return done,
    };
    let branch = step.branch.as_str();
    // Packing runs once nothing reads the store any more.
    let packed = remote_net::repack(&step.ctx, &*step.opened.read, &step.store).await;
    let landed = local_tip(&step.opened, branch).await;
    let (status, head) = match landed {
        Ok(Some(tip)) if tip == sha => (
            ToolStatus::Ok,
            match &step.old {
                Some(old) if *old == sha => {
                    format!("origin/{branch} is up to date at {}", short(&sha))
                }
                Some(old) => format!("fetched origin/{branch}: {}..{}", short(old), short(&sha)),
                None => format!("fetched origin/{branch} (new): {}", short(&sha)),
            },
        ),
        _ => (ToolStatus::Error, NO_UPDATE.to_owned()),
    };
    let mut lines = vec![head.clone()];
    lines.extend(step.first.clone());
    if packed.is_err() {
        lines.push(NOT_PACKED.to_owned());
    }
    finish(
        &step.opened,
        changes,
        (status, &head),
        lines.join("\n"),
        nonce,
    )
}

/// The approved pull: the fetch as `git_fetch` does it, then, under
/// `git_write`, the import, a second look at HEAD and the tree, and a
/// fast-forward to the commit the fetch returned (never a re-read ref).
pub(super) async fn pull(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
    // `git_net`, held by the caller until this returns.
    _net: MutexGuard<'_, ()>,
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let mut step = match approved(host, scope, reviewed, RemoteOp::Pull).await {
        Ok(step) => step,
        Err(done) => return done,
    };
    let sha = match bring(&step, &nonce).await {
        Ok(sha) => sha,
        Err(done) => return done,
    };
    let merged = {
        let _writing = host.git_write.lock().await;
        match bring_in(&step, &nonce).await {
            Ok(changes) => fast_forward(&mut step, &sha, &nonce, changes).await,
            Err(done) => Err(done),
        }
    };
    let (head, changes) = match merged {
        Ok(ok) => ok,
        Err(done) => return done,
    };
    let packed = remote_net::repack(&step.ctx, &*step.opened.read, &step.store).await;
    let mut lines = vec![head.clone()];
    lines.extend(step.first.clone());
    if packed.is_err() {
        lines.push(NOT_PACKED.to_owned());
    }
    finish(
        &step.opened,
        changes,
        (ToolStatus::Ok, &head),
        lines.join("\n"),
        &nonce,
    )
}

/// Whether `ancestor` is reachable from `of`.
async fn is_ancestor(opened: &Opened, ancestor: &str, of: &str) -> Result<bool, Hint> {
    let argv = is_ancestor_argv(&opened.repo.dir, ancestor, of).map_err(|_| readable(FAILED))?;
    let ran = read(opened, argv).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => Ok(true),
        (Some(1), false) => Ok(false),
        _ => Err(readable(unfinished(ended.timed_out))),
    }
}

/// A refusal that still tells what the import changed in hooks and config.
fn refuse(
    opened: &Opened,
    changes: &mut Vec<Change>,
    why: impl fmt::Display,
    nonce: &str,
) -> Reply {
    let why = why.to_string();
    let changes = std::mem::take(changes);
    finish(
        opened,
        changes,
        (ToolStatus::Error, &why),
        why.clone(),
        nonce,
    )
}

/// The last checks and the merge, under `git_write`: the branch and HEAD are
/// still the ones the user read, the tree is still clean, and `sha` is ahead
/// of HEAD. `changes` is what the import changed: every way out carries it.
/// The result line and everything the import and the merge changed.
async fn fast_forward(
    step: &mut Step,
    sha: &str,
    nonce: &str,
    mut changes: Vec<Change>,
) -> Result<(String, Vec<Change>), Reply> {
    let branch = step.branch.clone();
    let opened = &mut step.opened;
    let shown_branch = shown(&branch);
    // The import already kept `origin/<b>`: a refusal here says so.
    let kept = |what: &str| {
        moved(
            &format!("{what}; origin/{shown_branch} was fetched and kept"),
            RemoteOp::Pull,
        )
    };
    let head = head_of(opened, RemoteOp::Pull)
        .await
        .map_err(|why| refuse(opened, &mut changes, why, nonce))?;
    if step.ask.head.as_deref() != Some(head.as_str()) {
        let why = kept("HEAD moved after the question");
        return Err(refuse(opened, &mut changes, why, nonce));
    }
    // `merge --ff-only` moves whatever branch is current: the name is checked
    // as well as the commit.
    if current_branch(opened).await.ok().as_deref() != Some(branch.as_str()) {
        let why = kept("the current branch changed after the question");
        return Err(refuse(opened, &mut changes, why, nonce));
    }
    check_clean(opened)
        .await
        .map_err(|why| refuse(opened, &mut changes, why, nonce))?;
    if head == sha {
        let line = format!(
            "origin/{shown_branch} is up to date: HEAD is at {}",
            short(sha)
        );
        return Ok((line, changes));
    }
    if !is_ancestor(opened, &head, sha)
        .await
        .map_err(|why| refuse(opened, &mut changes, why, nonce))?
    {
        // Ahead of origin is not a failure: there is nothing to merge.
        if is_ancestor(opened, sha, &head)
            .await
            .map_err(|why| refuse(opened, &mut changes, why, nonce))?
        {
            let line = format!(
                "already up to date: your branch is ahead of origin/{shown_branch} ({})",
                short(sha)
            );
            return Ok((line, changes));
        }
        let why = diverged(&shown_branch, short(sha));
        return Err(refuse(opened, &mut changes, why, nonce));
    }
    let argv = merge_argv(&opened.repo.dir, sha)
        .map_err(|_| refuse(opened, &mut changes, FAILED, nonce))?;
    opened.ctx.timeout = MERGE_TIMEOUT;
    let ran = exec(opened, argv, false)
        .await
        .map_err(|why| refuse(opened, &mut changes, why, nonce))?;
    let ended = &ran.done.ended;
    let body = tidy_remote(nonce, &ran.done.capture.text());
    changes.extend(ran.changes);
    if ended.exit != Some(0) || ended.timed_out {
        let reason = format!(
            "{}: the fast-forward did not finish; HEAD may not have moved",
            unfinished(ended.timed_out)
        );
        let text = format!("{reason}\n{body}");
        return Err(finish(
            opened,
            changes,
            (ToolStatus::Error, &reason),
            text,
            nonce,
        ));
    }
    match head_of(opened, RemoteOp::Pull).await {
        Ok(now) if now == sha => {
            let line = format!(
                "pulled origin/{shown_branch}: {}..{}",
                short(&head),
                short(sha)
            );
            Ok((line, changes))
        }
        _ => Err(finish(
            opened,
            changes,
            (ToolStatus::Error, NOT_AT_SHA),
            format!("{NOT_AT_SHA}\n{body}"),
            nonce,
        )),
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

/// The approved push: the remote's own default branch is refused, the store
/// holds the remote's tip, the jailed export of the pinned commit is verified,
/// and only that commit goes to that branch.
pub(super) async fn push(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
    // `git_net`, held by the caller until this returns.
    _net: MutexGuard<'_, ()>,
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let step = match approved(host, scope, reviewed, RemoteOp::Push).await {
        Ok(step) => step,
        Err(done) => return done,
    };
    match send(host, &step, &nonce).await {
        Ok(reply) | Err(reply) => reply,
    }
}

async fn send(host: &ToolHost, step: &Step, nonce: &str) -> Result<Reply, Reply> {
    let (Some(sha), Some(allowed)) = (step.ask.head.as_deref(), step.allowed.as_ref()) else {
        return Err(fail(COULD_NOT));
    };
    let read = &*step.opened.read;
    let (ctx, store, vetted) = (&step.ctx, &step.store, &step.vetted);
    let branch = step.branch.as_str();
    // Until the push itself runs nothing has been sent: a timeout says so.
    let early = |f: NetFault| early_fault_of(step, &f);
    let listed = (remote_net::ls_remote(ctx, read, store, vetted, branch).await).map_err(early)?;
    if listed.ended.exit != Some(0) || listed.ended.timed_out {
        let failure = remote_net::failure_of(&listed);
        let hint = failure.unsent_hint(&step.url, step.op, branch, ctx.timeout);
        return Err(net_failure(hint.to_string(), &listed, nonce));
    }
    let listing = remote_net::raw(&listed);
    // The server's own answer decides the default branch: a worker can
    // rewrite the local `origin/HEAD`.
    match remote_default(&listing) {
        Some(name) if name.eq_ignore_ascii_case(branch) => {
            return Err(fail(protected(format!(
                "{} is the default branch of the remote (origin says so); nothing was sent",
                shown(branch)
            ))));
        }
        Some(_) => {}
        // No answer: only a remote with no branch at all has no default to
        // protect. Anything else is refused, never assumed safe.
        None => {
            let empty = remote_net::is_empty(ctx, read, store, vetted).await;
            if !empty.map_err(early)? {
                return Err(fail(no_default()));
            }
        }
    }
    (remote_net::ensure_tip(ctx, read, store, vetted, branch, &listing).await).map_err(early)?;
    let remote = remote_tip(&listing, branch);
    if remote.is_none() {
        // A new branch is counted and exported above the remote's default tip.
        (remote_net::ensure_default_tip(ctx, read, store, vetted, &listing).await)
            .map_err(early)?;
    }
    // The jailed export reads the real repo: under `git_write`, HEAD once more.
    let incoming = {
        let _writing = host.git_write.lock().await;
        let head = head_of(&step.opened, RemoteOp::Push).await.map_err(fail)?;
        if head != sha {
            return Err(fail(moved("HEAD moved after the question", RemoteOp::Push)));
        }
        let export = remote_net::export(ctx, &step.opened.ctx, &step.opened.repo, store, sha, read);
        export.await.map_err(early)?
    };
    (remote_net::install_export(ctx, read, store, incoming, sha).await).map_err(early)?;
    // The question counted against local refs a worker can rewrite. The real
    // set is counted in the store against what the remote reported: a push
    // that would send more than the question showed ends here, unsent.
    let limit = host.exec.net.outgoing_limit;
    let count =
        (remote_net::outgoing_count_in_store(ctx, read, store, branch, sha, remote.as_deref())
            .await)
            .map_err(early)?;
    if count > limit {
        return Err(fail(too_many(count, limit, "; nothing was sent")));
    }
    let real = (remote_net::outgoing_in_store(ctx, read, store, branch, sha, remote.as_deref())
        .await)
        .map_err(early)?;
    // The user answered for exactly these commits: anything else that would go
    // out, whatever the count, ends the push here.
    let unshown = real
        .iter()
        .filter(|commit| step.ask.outgoing.binary_search(commit).is_err())
        .count();
    if unshown > 0 {
        return Err(fail(unshown_commits(branch, unshown, remote.is_some())));
    }
    let done = remote_net::push(ctx, read, store, vetted, sha, allowed)
        .await
        .map_err(|f| match f {
            NetFault::TipNotKept => fail(tip_not_kept(branch, sha)),
            // The step itself failed: git may have run and sent it.
            NetFault::Io(_) => fail(push_unclear(&shown(branch), sha)),
            f => early(f),
        })?;
    let raw = remote_net::raw(&done);
    let how = &done.ended;
    let end = judge_push(&raw, how.exit, how.signal, how.timed_out);
    if let Some(hint) = end.hint(&step.url, branch, sha, ctx.push_limit()) {
        return Err(net_failure(hint.to_string(), &done, nonce));
    }
    let line = match end {
        PushEnd::UpToDate => format!(
            "origin/{} already has {}: nothing to push",
            shown(branch),
            short(sha)
        ),
        _ => format!("pushed {} to origin/{}", short(sha), shown(branch)),
    };
    let text = if raw.trim().is_empty() {
        line.clone()
    } else {
        format!("{line}\n{}", tidy_remote(nonce, &raw))
    };
    Ok(ended(ToolStatus::Ok, text, &line))
}
