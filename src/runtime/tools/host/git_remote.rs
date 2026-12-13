//! `git_fetch` in the host (#973). A call is judged here BEFORE the user is
//! asked (a detached HEAD, no `origin`, a URL the policy refuses, a host that
//! leads to a local address) and again after the `y`, because the repo may
//! have changed while the prompt was open. Everything that touches the user's
//! repo runs in the jail; the one unjailed git runs only in the store
//! (`runtime/tools/git/net`). The lock order is always `git_net`, then
//! `git_write`.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use super::{
    Outcome, ToolHost, ToolStatus, TurnScope, ended,
    exec::find,
    git::{COULD_NOT, FAILED, Opened, exec, executable, finish, open, ready, text_of, worker_of},
};
use crate::{
    core::ai::{
        chat::{approval::ApprovalAsk, remote_ask::RemoteAsk},
        toolchain::{Layout, SYSTEM_RX, Vars, env::scrub, toolchain_spec},
        tools::{
            allow::Program,
            git::{
                Current, base_branch_argv, check_branch, current_branch_argv, default_branch_argv,
                parse_base, parse_count, parse_current,
                remote::{
                    PushBranch, RemoteOp, check_push_branch, check_sha, count_dirty, dirty_argv,
                    head_commit_argv, is_ancestor_argv, merge_argv,
                    notice::{
                        NO_SSH_CONFIG, NetFailure, PushResult, host_key_alias_note,
                        parse_push_porcelain, shown, tidy_remote,
                    },
                    object_format_argv, origin_urls_argv, outgoing_count_argv, outgoing_list_argv,
                    outgoing_log_argv, parse_tips, remote_branch_argv, remote_default, remote_tip,
                    resolve::{Resolver, SystemResolver},
                    url::{RemoteUrl, check_url},
                },
            },
        },
    },
    runtime::tools::{
        git::net::{
            self as remote_net, DATA_LIMIT, NetCtx, NetFault, NetSetup, NetStore, STORE_MAX,
            Vetted, guard::passwd_home, store_parent,
        },
        git::{Output, status_output},
        integrity::Change,
        new_nonce,
    },
};

/// How long one network step may take, and the biggest file it may write.
const NET_TIMEOUT: Duration = Duration::from_secs(120);
const FSIZE: u64 = 1024 * 1024 * 1024;

const DETACHED: &str =
    "HEAD is detached: check out a branch first, remote git works on the current branch of origin";
const TIMED_OUT: &str = "git timed out";
const NO_ORIGIN: &str =
    "this repo has no remote named origin: git_fetch uses only origin (no other remote is read)";
const MANY_ORIGINS: &str =
    "origin has more than one URL in the repo config: remote git needs exactly one";
const NOT_SHOWN: &str = "the origin URL or the branch name has text a question cannot show whole: remote git refuses it";
const NO_SSH: &str = "ssh was not found in a place lazarobox may run it from (such as /usr/bin)";
const CHANGED: &str = "origin or the branch changed after the question; ask again";
const NO_UPDATE: &str =
    "the fetch ended well but refs/remotes/origin did not move to it; nothing else was changed";
const NOT_PACKED: &str = "the local copy of origin's history could not be packed";
const NOT_SET_UP: &str = "remote git could not be set up for this repo";
const DIRTY_TRACKED: &str = "refused: tracked files have changes (staged or not); commit or discard them first, git_pull needs a clean working tree";
const DIRTY_UNTRACKED: &str = "refused: the working tree has untracked files; commit, move or remove them first, git_pull needs a clean working tree";
const TOO_DIRTY: &str =
    "refused: too many changes in the working tree to check; git_pull needs a clean working tree";
const NO_HEAD: &str = "the repository has no commit yet: git_pull needs one to fast-forward";
const HEAD_MOVED: &str = "HEAD moved after the question; ask again";
const OUTGOING_SHOWN: usize = 10;
/// The most outgoing commits a push may carry (see [`Net::outgoing_limit`]).
pub(super) const OUTGOING_LIMIT: usize = 500;
// The list of 500 full shas (sha256: 65 bytes a line) must fit what a git
// step keeps of its output, or a cut list would read as a failure.
const _: () = assert!(
    OUTGOING_LIMIT * 65 < crate::core::ai::tools::run::HEAD + crate::core::ai::tools::run::TAIL
);
const NO_DEFAULT: &str = "refused: the remote did not say which branch is its default, so this push cannot be checked against it; nothing was sent. Push this branch yourself";
const BRANCH_MOVED: &str = "the current branch changed after the question; ask again";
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

fn told(
    fault: &NetFault,
    url: &RemoteUrl,
    (op, branch): (RemoteOp, &str),
    limit: Duration,
) -> String {
    fault.notice(url, op, branch, limit)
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
/// dirs, the run folders and the caches of every toolchain that is installed.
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
        };
        if let Ok(spec) = toolchain_spec(&layout, &|p| crate::runtime::jail::resolve(p)) {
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
async fn net_ctx(
    host: &ToolHost,
    opened: &Opened,
) -> Result<(NetCtx, Option<&'static str>), String> {
    let seam = &host.exec.net;
    let read = &*opened.read;
    let path = read("PATH");
    let ssh = seam
        .ssh
        .clone()
        .or_else(|| find_ssh(path.as_deref()))
        .ok_or(NO_SSH)?;
    let parent = seam
        .store_parent
        .clone()
        .or_else(|| store_parent(read))
        .ok_or(COULD_NOT)?;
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
    let probe = NetCtx::new(setup.clone()).map_err(|_| NOT_SET_UP)?;
    setup.known_hosts_command = remote_net::ssh_known_hosts_command(&probe, read).await;
    Ok((NetCtx::new(setup).map_err(|_| NOT_SET_UP)?, note))
}

/// The one raw `remote.origin.url` of the repo, read in the jail from its own
/// config file.
async fn origin_of(opened: &Opened) -> Result<RemoteUrl, String> {
    let ran = exec(opened, origin_urls_argv(&opened.repo.dir), true).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {}
        (Some(1), false) => return Err(NO_ORIGIN.to_owned()),
        _ => return Err(unfinished(ended.timed_out).to_owned()),
    }
    let raw = text(&ran);
    let mut values = raw.lines().filter(|line| !line.is_empty());
    match (values.next(), values.next()) {
        (Some(one), None) => check_url(one.trim()).map_err(|why| why.reason().to_owned()),
        (None, _) => Err(NO_ORIGIN.to_owned()),
        _ => Err(MANY_ORIGINS.to_owned()),
    }
}

/// The current branch, a plain name; a detached HEAD is refused.
async fn current_branch(opened: &Opened) -> Result<String, String> {
    let ran = exec(opened, current_branch_argv(&opened.repo.dir), true).await?;
    let ended = &ran.done.ended;
    match parse_current(ended.exit, ended.timed_out, &text(&ran)) {
        Current::Branch(name) => {
            check_branch(&name).map_err(|why| why.reason().to_owned())?;
            Ok(name)
        }
        Current::Detached => Err(DETACHED.to_owned()),
        Current::Unknown => Err(unfinished(ended.timed_out).to_owned()),
    }
}

/// The local `refs/remotes/origin/<branch>` commit, `None` when there is none.
async fn local_tip(opened: &Opened, branch: &str) -> Result<Option<String>, String> {
    let argv = remote_branch_argv(&opened.repo.dir, branch).map_err(|why| why.reason())?;
    let ran = exec(opened, argv, true).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {
            let sha = text(&ran).trim().to_owned();
            check_sha(&sha).map_err(|_| FAILED.to_owned())?;
            Ok(Some(sha))
        }
        (Some(1), false) => Ok(None),
        _ => Err(unfinished(ended.timed_out).to_owned()),
    }
}

/// The commit HEAD points at.
async fn head_of(opened: &Opened) -> Result<String, String> {
    let ran = exec(opened, head_commit_argv(&opened.repo.dir), true).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => {
            let sha = text(&ran).trim().to_owned();
            check_sha(&sha).map_err(|_| FAILED.to_owned())?;
            Ok(sha)
        }
        (Some(1), false) => Err(NO_HEAD.to_owned()),
        _ => Err(unfinished(ended.timed_out).to_owned()),
    }
}

/// Refuses a working tree with a change a fast-forward could trip over:
/// tracked (staged or not) or untracked files.
async fn check_clean(opened: &Opened) -> Result<(), String> {
    let ran = exec(opened, dirty_argv(&opened.repo.dir), true).await?;
    match status_output(&ran.done) {
        Output::Text(raw) => match count_dirty(&raw) {
            (0, 0) => Ok(()),
            (0, _) => Err(DIRTY_UNTRACKED.to_owned()),
            _ => Err(DIRTY_TRACKED.to_owned()),
        },
        Output::Truncated => Err(TOO_DIRTY.to_owned()),
        Output::Failed => Err(unfinished(ran.done.ended.timed_out).to_owned()),
    }
}

/// The branch a push may send: not a protected one, by the fixed rule and by
/// what the repo says (`origin/HEAD`, `init.defaultBranch`).
async fn push_allowed(opened: &Opened, branch: &str) -> Result<PushBranch, String> {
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
        format!(
            "refused: {} is a protected branch (main, master, develop, trunk, prod, production, stable, staging, gh-pages, the default branch of origin and init.defaultBranch); push from another branch",
            shown(branch)
        )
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
) -> Result<(Vec<String>, usize, Vec<String>), String> {
    let dir = &opened.repo.dir;
    // Asked first: a push too big to list is refused with its own notice.
    let count = outgoing_count_argv(dir, branch, sha, have).map_err(|_| FAILED)?;
    let count = text_of(opened, count, true).await;
    let count = count.as_deref().and_then(parse_count).ok_or(FAILED)?;
    if count > limit {
        return Err(too_many(count, limit));
    }
    let log = outgoing_log_argv(dir, branch, sha, have, OUTGOING_SHOWN).map_err(|_| FAILED)?;
    let list = outgoing_list_argv(dir, branch, sha, have, limit + 1).map_err(|_| FAILED)?;
    let log = text_of(opened, log, true).await.ok_or(FAILED)?;
    let list = text_of(opened, list, true).await.ok_or(FAILED)?;
    let mut all = parse_tips(&list).map_err(|_| FAILED)?;
    all.sort();
    // The list is cut one past the limit: a push that grew since the count is
    // still refused, never a cut list.
    if all.len() > limit {
        return Err(too_many(all.len(), limit));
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
fn too_many(count: usize, limit: usize) -> String {
    format!(
        "refused: too many outgoing commits to verify ({count}, at most {limit}); push it yourself or split the branch"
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
async fn prepare(host: &ToolHost, scope: &TurnScope, op: RemoteOp) -> Result<Step, String> {
    ready(host, scope).await.map_err(|why| why.into_owned())?;
    let opened = open(host, scope).await?;
    let branch = current_branch(&opened).await?;
    // A pull judges the working tree before anything else: no question, no
    // network step for a tree it would refuse anyway.
    let (head, allowed) = match op {
        RemoteOp::Pull => {
            check_clean(&opened).await?;
            (Some(head_of(&opened).await?), None)
        }
        // A protected branch ends here, before the question and the network.
        RemoteOp::Push => {
            let allowed = push_allowed(&opened, &branch).await?;
            (Some(head_of(&opened).await?), Some(allowed))
        }
        RemoteOp::Fetch => (None, None),
    };
    let url = origin_of(&opened).await?;
    let sha256 = is_sha256(&opened).await;
    let old = local_tip(&opened, &branch).await?;
    let (ctx, note) = net_ctx(host, &opened).await?;
    let timeout = ctx.timeout;
    let told = |fault: NetFault| told(&fault, &url, (op, &branch), timeout);
    let common = opened.repo.dir.common().to_owned();
    let open_store = {
        let (parent, writable) = (ctx.store_parent.clone(), ctx.writable.clone());
        let (common, url) = (PathBuf::from(&common), url.clone());
        move || NetStore::open(&parent, &writable, &common, sha256, &url, None)
    };
    let store = tokio::task::spawn_blocking(open_store)
        .await
        .map_err(|_| COULD_NOT)?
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
    let mut ask = RemoteAsk::new(op, shown_url, &branch).ok_or(NOT_SHOWN)?;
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
    let step = prepare(host, scope, op).await?;
    Ok(ApprovalAsk::GitRemote(Arc::new(step.ask)))
}

type Reply = (Outcome, ToolStatus, String);

fn fail(why: &str) -> Reply {
    ended(ToolStatus::Error, why.to_owned(), why)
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
    let mut step = prepare(host, scope, op).await.map_err(|why| fail(&why))?;
    // The push is judged against what the user read, not a recount.
    step.ask.commits.clone_from(&asked.commits);
    step.ask.more = asked.more;
    step.ask.outgoing.clone_from(&asked.outgoing);
    let now = (&step.ask.url, &step.ask.branch, &step.ask.host);
    if now != (&asked.url, &asked.branch, &asked.host) {
        return Err(fail(CHANGED));
    }
    if step.ask.head != asked.head {
        return Err(fail(HEAD_MOVED));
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
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let _net = host.git_net.lock().await;
    let step = match approved(host, scope, reviewed, RemoteOp::Fetch).await {
        Ok(step) => step,
        Err(done) => return done,
    };
    go(host, step, &nonce).await
}

fn fault_of(step: &Step, f: &NetFault) -> Reply {
    fail(&told(
        f,
        &step.url,
        (step.op, &step.branch),
        step.ctx.timeout,
    ))
}

/// A network step that ended badly: the notice names the cause, the remote's
/// own words follow as data.
/// Like [`fault_of`] for a step that runs before anything is sent: a timeout
/// there says nothing reached the remote.
fn early_fault_of(step: &Step, f: &NetFault) -> Reply {
    match f {
        NetFault::Failed(failure) => {
            let early = NetFault::Failed(failure.clone().before_send());
            fault_of(step, &early)
        }
        other => fault_of(step, other),
    }
}

fn net_failed(step: &Step, done: &crate::runtime::tools::runner::Done, nonce: &str) -> Reply {
    net_failure(step, remote_net::failure_of(done), done, nonce)
}

/// The failed step as the reply: the notice, then the remote's own words.
fn net_failure(
    step: &Step,
    failure: NetFailure,
    done: &crate::runtime::tools::runner::Done,
    nonce: &str,
) -> Reply {
    let notice = failure.notice(&step.url, step.op, &step.branch, step.ctx.timeout);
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
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let _net = host.git_net.lock().await;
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
async fn is_ancestor(opened: &Opened, ancestor: &str, of: &str) -> Result<bool, String> {
    let argv = is_ancestor_argv(&opened.repo.dir, ancestor, of).map_err(|_| FAILED)?;
    let ran = exec(opened, argv, true).await?;
    let ended = &ran.done.ended;
    match (ended.exit, ended.timed_out) {
        (Some(0), false) => Ok(true),
        (Some(1), false) => Ok(false),
        _ => Err(unfinished(ended.timed_out).to_owned()),
    }
}

/// A refusal that still tells what the import changed in hooks and config.
fn refuse(opened: &Opened, changes: &mut Vec<Change>, why: &str, nonce: &str) -> Reply {
    finish(
        opened,
        std::mem::take(changes),
        (ToolStatus::Error, why),
        why.to_owned(),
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
    let head = head_of(opened)
        .await
        .map_err(|why| refuse(opened, &mut changes, &why, nonce))?;
    if step.ask.head.as_deref() != Some(head.as_str()) {
        return Err(refuse(opened, &mut changes, HEAD_MOVED, nonce));
    }
    // `merge --ff-only` moves whatever branch is current: the name is checked
    // as well as the commit.
    if current_branch(opened).await.ok().as_deref() != Some(branch.as_str()) {
        return Err(refuse(opened, &mut changes, BRANCH_MOVED, nonce));
    }
    check_clean(opened)
        .await
        .map_err(|why| refuse(opened, &mut changes, &why, nonce))?;
    let shown_branch = shown(&branch);
    if head == sha {
        let line = format!(
            "origin/{shown_branch} is up to date: HEAD is at {}",
            short(sha)
        );
        return Ok((line, changes));
    }
    if !is_ancestor(opened, &head, sha)
        .await
        .map_err(|why| refuse(opened, &mut changes, &why, nonce))?
    {
        // Ahead of origin is not a failure: there is nothing to merge.
        if is_ancestor(opened, sha, &head)
            .await
            .map_err(|why| refuse(opened, &mut changes, &why, nonce))?
        {
            let line = format!(
                "already up to date: your branch is ahead of origin/{shown_branch} ({})",
                short(sha)
            );
            return Ok((line, changes));
        }
        let why = format!(
            "cannot fast-forward: your branch and origin/{shown_branch} have diverged. origin/{shown_branch} was fetched and kept at {}; HEAD did not move. Merge or rebase it yourself",
            short(sha)
        );
        return Err(refuse(opened, &mut changes, &why, nonce));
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
    match head_of(opened).await {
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
) -> Reply {
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let _net = host.git_net.lock().await;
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
    let fault = |f: NetFault| fault_of(step, &f);
    // Until the push itself runs nothing has been sent: a timeout says so.
    let early = |f: NetFault| early_fault_of(step, &f);
    let listed = (remote_net::ls_remote(ctx, read, store, vetted, branch).await).map_err(early)?;
    if listed.ended.exit != Some(0) || listed.ended.timed_out {
        let failure = remote_net::failure_of(&listed).before_send();
        return Err(net_failure(step, failure, &listed, nonce));
    }
    let listing = remote_net::raw(&listed);
    // The server's own answer decides the default branch: a worker can
    // rewrite the local `origin/HEAD`.
    match remote_default(&listing) {
        Some(name) if name.eq_ignore_ascii_case(branch) => {
            return Err(fail(&format!(
                "refused: {} is the default branch of the remote (origin says so); nothing was sent. Push from another branch",
                shown(branch)
            )));
        }
        Some(_) => {}
        // No answer: only a remote with no branch at all has no default to
        // protect. Anything else is refused, never assumed safe.
        None => {
            let empty = remote_net::is_empty(ctx, read, store, vetted).await;
            if !empty.map_err(early)? {
                return Err(fail(NO_DEFAULT));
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
        let head = head_of(&step.opened).await.map_err(|why| fail(&why))?;
        if head != sha {
            return Err(fail(HEAD_MOVED));
        }
        let export = remote_net::export(ctx, &step.opened.ctx, &step.opened.repo, store, sha, read);
        export.await.map_err(fault)?
    };
    (remote_net::install_export(ctx, read, store, incoming, sha).await).map_err(fault)?;
    // The question counted against local refs a worker can rewrite. The real
    // set is counted in the store against what the remote reported: a push
    // that would send more than the question showed ends here, unsent.
    let limit = host.exec.net.outgoing_limit;
    let count =
        (remote_net::outgoing_count_in_store(ctx, read, store, branch, sha, remote.as_deref())
            .await)
            .map_err(early)?;
    if count > limit {
        return Err(fail(&format!(
            "{}; nothing was sent",
            too_many(count, limit)
        )));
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
        let how = if remote.is_some() {
            "Run git_fetch and ask again."
        } else {
            "The branch is new on the remote and its base is not in the copy lazarobox keeps: check out the base branch, run git_fetch there, then come back and ask again."
        };
        return Err(fail(&format!(
            "refused: the push to origin/{} would send more than the question showed ({unshown} commits that were not shown); nothing was sent. {how}",
            shown(branch),
        )));
    }
    let done = (remote_net::push(ctx, read, store, vetted, sha, allowed).await).map_err(fault)?;
    let raw = remote_net::raw(&done);
    let data = tidy_remote(nonce, &raw);
    let sent = done.ended.exit == Some(0) && !done.ended.timed_out;
    let rejected = match parse_push_porcelain(&raw) {
        Some(PushResult::Rejected(failure)) => Some(failure),
        _ => None,
    };
    if let Some(failure) = rejected.filter(|_| !sent || done.ended.exit != Some(0)) {
        let notice = failure.notice(&step.url, step.op, branch, ctx.timeout);
        return Err(ended(
            ToolStatus::Error,
            format!("{notice}\n{data}"),
            &notice,
        ));
    }
    if !sent {
        return Err(net_failed(step, &done, nonce));
    }
    let line = match parse_push_porcelain(&raw) {
        Some(PushResult::Pushed) => format!("pushed {} to origin/{}", short(sha), shown(branch)),
        Some(PushResult::UpToDate) => {
            format!(
                "origin/{} already has {}: nothing to push",
                shown(branch),
                short(sha)
            )
        }
        _ => {
            return Err(fail(
                "the push ended well but said nothing about the branch; run git_fetch to check",
            ));
        }
    };
    let text = if raw.trim().is_empty() {
        line.clone()
    } else {
        format!("{line}\n{data}")
    };
    Ok(ended(ToolStatus::Ok, text, &line))
}
