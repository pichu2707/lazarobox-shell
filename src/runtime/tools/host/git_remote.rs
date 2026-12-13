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
    git::{COULD_NOT, FAILED, Opened, exec, executable, finish, open, ready, worker_of},
};
use crate::{
    core::ai::{
        chat::{approval::ApprovalAsk, remote_ask::RemoteAsk},
        toolchain::{Layout, SYSTEM_RX, Vars, env::scrub, toolchain_spec},
        tools::{
            allow::Program,
            git::{
                Current, check_branch, current_branch_argv, parse_current,
                remote::{
                    RemoteOp, check_sha,
                    notice::{NO_SSH_CONFIG, host_key_alias_note, shown, tidy_remote},
                    object_format_argv, origin_urls_argv, remote_branch_argv,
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
        new_nonce,
    },
};

/// How long one network step may take, and the biggest file it may write.
const NET_TIMEOUT: Duration = Duration::from_secs(120);
const FSIZE: u64 = 1024 * 1024 * 1024;

const DETACHED: &str =
    "HEAD is detached: check out a branch first, git_fetch fetches the current branch of origin";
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

fn told(fault: &NetFault, url: &RemoteUrl, branch: &str, timeout: Duration) -> String {
    fault.notice(url, RemoteOp::Fetch, branch, timeout)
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

/// Whether the repo keeps its objects as sha256.
async fn is_sha256(opened: &Opened) -> bool {
    match exec(opened, object_format_argv(&opened.repo.dir), true).await {
        Ok(ran) => text(&ran).trim() == "sha256",
        Err(_) => false,
    }
}

/// Judges the repo and builds the ask; nothing is sent to the remote. The
/// caller holds `git_net`.
async fn prepare(host: &ToolHost, scope: &TurnScope) -> Result<Step, String> {
    ready(host, scope).await.map_err(|why| why.into_owned())?;
    let opened = open(host, scope).await?;
    let branch = current_branch(&opened).await?;
    let url = origin_of(&opened).await?;
    let sha256 = is_sha256(&opened).await;
    let old = local_tip(&opened, &branch).await?;
    let (ctx, note) = net_ctx(host, &opened).await?;
    let timeout = ctx.timeout;
    let told = |fault: NetFault| told(&fault, &url, &branch, timeout);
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
    let vetted = remote_net::vet(&ctx, read, &store, RemoteOp::Fetch)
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
    let mut ask = RemoteAsk::new(RemoteOp::Fetch, vetted.fetch_url(), &branch).ok_or(NOT_SHOWN)?;
    ask.old.clone_from(&old);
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
        branch,
        old,
        ask,
        first,
    })
}

/// The ask of a fetch: every check passed and nothing was sent. The store is
/// left unlocked again when this returns.
pub(super) async fn plan_fetch(host: &ToolHost, scope: &TurnScope) -> Result<ApprovalAsk, String> {
    let _net = host.git_net.lock().await;
    let step = prepare(host, scope).await?;
    Ok(ApprovalAsk::GitRemote(Arc::new(step.ask)))
}

fn fail(why: &str) -> (Outcome, ToolStatus, String) {
    ended(ToolStatus::Error, why.to_owned(), why)
}

/// The approved fetch: the same checks again, the URL and branch must be the
/// ones the user read, then the network step, the tip, the jailed import and
/// the repack, in that order.
pub(super) async fn fetch(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
) -> (Outcome, ToolStatus, String) {
    let Some(ApprovalAsk::GitRemote(asked)) = reviewed else {
        return fail(COULD_NOT);
    };
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let _net = host.git_net.lock().await;
    let step = match prepare(host, scope).await {
        Ok(step) => step,
        Err(why) => return fail(&why),
    };
    let now = (&step.ask.url, &step.ask.branch, &step.ask.host);
    if now != (&asked.url, &asked.branch, &asked.host) {
        return fail(CHANGED);
    }
    host.exec
        .net
        .approve(step.opened.repo.dir.common(), &step.ask.url);
    go(host, step, &nonce).await
}

/// The network step and what follows it, under the store lock of `step`.
async fn go(host: &ToolHost, step: Step, nonce: &str) -> (Outcome, ToolStatus, String) {
    let read = &*step.opened.read;
    let (ctx, store, vetted) = (&step.ctx, &step.store, &step.vetted);
    let (url, branch) = (&step.url, step.branch.as_str());
    let fault = |f: NetFault| fail(&told(&f, url, branch, ctx.timeout));
    let done = match remote_net::fetch(ctx, read, store, vetted, branch).await {
        Ok(done) => done,
        Err(f) => return fault(f),
    };
    if done.ended.exit != Some(0) || done.ended.timed_out {
        // The notice names the cause; the remote's own words follow as data.
        let notice =
            remote_net::failure_of(&done).notice(url, RemoteOp::Fetch, branch, ctx.timeout);
        let body = format!("{notice}\n{}", tidy_remote(nonce, &remote_net::raw(&done)));
        return ended(ToolStatus::Error, body, &notice);
    }
    let sha = match remote_net::fetched_sha(ctx, read, store, vetted).await {
        Ok(done) if done.ended.exit == Some(0) => remote_net::raw(&done).trim().to_owned(),
        Ok(done) => return fail(unfinished(done.ended.timed_out)),
        Err(f) => return fault(f),
    };
    if check_sha(&sha).is_err() {
        return fail(FAILED);
    }
    if let Err(f) = remote_net::set_tip(ctx, read, store, vetted, branch, &sha).await {
        return fault(f);
    }
    // The jailed import writes the user's repo: under `git_write`.
    let ran = {
        let _writing = host.git_write.lock().await;
        remote_net::import(&step.opened.ctx, &step.opened.repo, store, branch, read).await
    };
    let ran = match ran {
        Ok(ran) => ran,
        Err(f) => return fault(f),
    };
    if ran.done.ended.exit != Some(0) || ran.done.ended.timed_out {
        let reason = format!(
            "{}: the import into your repo did not finish",
            unfinished(ran.done.ended.timed_out)
        );
        let body = format!(
            "{reason}\n{}",
            tidy_remote(nonce, &remote_net::raw(&ran.done))
        );
        return finish(
            &step.opened,
            ran.changes,
            (ToolStatus::Error, &reason),
            body,
            nonce,
        );
    }
    // Packing runs once nothing reads the store any more.
    let packed = remote_net::repack(ctx, read, store).await;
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
        ran.changes,
        (status, &head),
        lines.join("\n"),
        nonce,
    )
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}
