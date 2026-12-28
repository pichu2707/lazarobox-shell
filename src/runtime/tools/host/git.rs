//! The git read verbs in the host: `git_status`, `git_diff` and `git_log`.
//! A call is judged here BEFORE the user is asked (no jail, a batch staged,
//! a root the path guard refuses) and again after the `y`. The jail, the
//! argv and the parse live in `runtime/tools/git` and `core/ai/tools/git`;
//! this file only wires them to a call and shapes what the model gets back.

use std::{
    borrow::Cow,
    ffi::OsString,
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use super::{
    Outcome, ToolHost, ToolStatus, TurnScope, ended,
    exec::{Folder, root_of, scratch_parent, staged},
};
use crate::{
    core::ai::{
        chat::{
            approval::{ApprovalAsk, add_line, flat},
            review::CommitReview,
        },
        memory::local::gitignore,
        memory::redact::redact,
        orchestra::WorkerKey,
        sanitize::visible,
        toolchain::{SYSTEM_RX, env::scrub},
        tools::{
            Call, GIT_INIT_DONE, ToolError,
            git::{self as pure, GitError, remote::RemoteOp},
            hint::{Cond, Hint},
            label,
            mcp::refusal_text,
            paths::REFUSED,
            registry::Family,
        },
    },
    runtime::tools::{
        git::{self as runtime, Ctx, Fault, Output, Ran},
        integrity::{Change, Kind},
        new_nonce,
    },
};

pub(super) const COULD_NOT: &str = "could not run git";
pub(super) const NOT_A_REPO: &str = "the project is not a git repository";
/// [`NOT_A_REPO`] for a turn that can create one.
pub(super) const NOT_A_REPO_INIT: &str =
    "the project is not a git repository; call git_init to create one";
/// How much of the folder and of the branch an init ask shows.
const INIT_SHOWN: usize = 200;
const INIT_NOT_ASKED: &str = "the repository was not the one the user approved; ask again";
pub(super) const NO_GIT: &str =
    "git was not found in a place the sandbox can grant (such as /usr/bin)";
pub(super) const TOO_OLD: &str = "git is too old (2.32 is needed) or its environment is not usable";
pub(super) const REPO_REFUSED: &str = "the repository location is not available";
const TOO_LARGE: &str = "the output is too large to list";
pub(super) const FAILED: &str = "git failed";
const TOO_MANY_PATHS: &str = "too many or too long paths to show in the question; add fewer";
const NO_MATCH: &str = "no file matches those paths: check the names; a file that is ignored, already staged or a secret is not staged";
const ADD_TOO_LARGE: &str = "too many files under those paths to list; add a narrower folder";
const ADD_CHANGED: &str = "the files under those paths changed after the question; nothing was staged: look again with git_status and ask again";
const ADD_NOT_ASKED: &str = "the add was not the one the user approved; ask again";
const ADD_LEAKED: &str = "path(s) that look like secrets were staged by the add and have been unstaged again; check git_status";
const ADD_UNSTAGE_FAILED: &str = "path(s) that look like secrets are staged and could not be unstaged; the user must unstage them (git reset)";
const NOTHING_STAGED: &str = "nothing is staged";
const SECRET_STAGED: &str =
    "the index holds a file that looks like a secret; the user must unstage it";
const STAGE_TOO_LARGE: &str = "the staged diff is too large to review; stage less";
const STAGED_CHANGED: &str = "the staged changes changed after the question; ask again";
const FOLDER_MOVED: &str =
    "refused: the chat's folder changed after the question; nothing was run: ask again";
/// How long one read verb may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// How long a commit may take: its hooks may run linters.
pub(super) const COMMIT_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const NOT_CHECKED: &str = "the commit could not be checked against the reviewed changes";
const NO_HEAD: &str = "the repository has no commit to re-author";
const STAGED_FOR_REAUTHOR: &str =
    "changes are staged; a re-author would fold them into the commit: commit or unstage them first";
const PUSHED: &str =
    "HEAD is already on a remote branch; rewriting it would rewrite pushed history";
const SAME_AUTHOR: &str =
    "HEAD already has that author; set another one with git_identity_set first";
const HEAD_MOVED: &str = "HEAD or the identity changed after the question; ask again";
const NO_BRANCH: &str = "refused: the branch does not exist";
const IS_CURRENT: &str = "refused: that is the current branch";
const IS_BASE: &str = "refused: that is the base branch";
const IN_WORKTREE: &str = "refused: the branch is checked out in a worktree";
const IS_MERGED: &str = "refused: no commit would be lost (every one is on another branch or remote): delete it without force";
const BRANCH_MOVED: &str = "the branch changed after the question; ask again";
const KEPT: &str = "the branch was kept";
const FORCE_HINT: &str = "if the user wants it gone anyway, call again with force true: the user is asked in a separate question";
const IDENTITY_NOT_CONFIRMED: &str =
    "the commit identity could not be confirmed after the write; check .git/config";

/// The worker that raised the call and its label, `None` for a chat.
pub(super) fn worker_of(scope: &TurnScope) -> Option<(WorkerKey, String)> {
    let worker = scope.read_scope.as_ref()?;
    Some((worker.key(), worker.ask_label()))
}

/// `FAILED` with git's own reason (its first `error:` or `fatal:` line), or
/// `empty` when git said nothing.
fn failed_with(raw: &str, empty: &str) -> String {
    match pure::reason_line(raw) {
        reason if reason.is_empty() => empty.to_owned(),
        reason => format!("{FAILED}: {}", short_paths(&reason)),
    }
}

/// `line` with every quoted absolute path cut to `...` and its last name, so
/// the reason of a lock (`'/long/path/.git/index.lock'`) still fits one row.
pub(super) fn short_paths(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(start) = rest.find("'/") {
        out.push_str(&rest[..=start]);
        let tail = &rest[start + 1..];
        let Some(end) = tail.find('\'') else {
            rest = tail;
            break;
        };
        let name = tail[..end].rsplit('/').next().unwrap_or_default();
        out.push_str(&format!("\u{2026}/{name}"));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

/// The result of a git run that failed: git's reason, then its words as data.
/// Nothing is retried.
fn git_failed(raw: &str, nonce: &str) -> (Outcome, ToolStatus, String) {
    let reason = failed_with(raw, FAILED);
    let text = format!("{reason}\n{}", label::wrap(nonce, raw));
    ended(ToolStatus::Error, text, &reason)
}

/// An opened repository: the run context and what the preflight found.
pub(super) struct Opened {
    pub(super) ctx: Ctx,
    pub(super) repo: runtime::Repo,
    pub(super) read: super::exec::Reader,
    pub(super) unreported: crate::runtime::tools::runner::Unreported,
}

/// Runs one argv in the repo's jail.
pub(super) async fn exec(
    opened: &Opened,
    argv: Vec<String>,
    read_verb: bool,
) -> Result<Ran, &'static str> {
    runtime::run(&opened.ctx, &opened.repo, argv, read_verb, &*opened.read)
        .await
        .map_err(fault_text)
}

/// What every git verb needs before it can ask: a chat that can stage or a
/// worker with git (#973), a jail, a root the path guard allows (on a Windows
/// drive, the folder the user granted) and no batch waiting.
pub(super) async fn ready(host: &ToolHost, scope: &TurnScope) -> Result<(), Cow<'static, str>> {
    let Some(key) = scope.git_key() else {
        return Err(refusal_text(ToolError::UnknownTool).into());
    };
    if !host.exec.jailed() {
        return Err(super::exec::NO_JAIL.into());
    }
    let (env, origin, stages) = (
        host.scope_env(scope),
        scope.origin.clone(),
        host.stages.clone(),
    );
    tokio::task::spawn_blocking(move || {
        root_of(&env, &origin)?;
        Ok(staged(&stages, key)?)
    })
    .await
    .map_err(|_| COULD_NOT)?
}

/// The folder a git question is about, and the repository that folder is in.
pub(super) struct GitAsked {
    folder: Folder,
    repo: Option<RepoEntry>,
}

/// The `.git` entry git finds from a folder: where it is and which file.
type RepoEntry = (PathBuf, u64, u64);

impl GitAsked {
    /// The real path of the folder.
    pub(super) fn root(&self) -> &Path {
        self.folder.root()
    }
}

/// The first `.git` at `root` or above it.
fn repo_entry(root: &Path) -> Option<RepoEntry> {
    root.ancestors().find_map(|dir| {
        let meta = fs::symlink_metadata(dir.join(".git")).ok()?;
        Some((dir.to_path_buf(), meta.dev(), meta.ino()))
    })
}

/// The folder a git question is about, held from before the call is judged
/// until it runs. Every git ask goes through it.
pub(super) async fn asked_folder(host: &ToolHost, scope: &TurnScope) -> Option<GitAsked> {
    let (env, origin) = (host.scope_env(scope), scope.origin.clone());
    tokio::task::spawn_blocking(move || {
        let folder = Folder::of_chat(&env, &origin)?;
        let repo = repo_entry(folder.root());
        Some(GitAsked { folder, repo })
    })
    .await
    .ok()
    .flatten()
}

/// The line a question adds when `origin`, the chat's folder, is not the real
/// path `root`: a link, or a path through one.
pub(super) fn folder_line(origin: &Path, root: &Path) -> Option<String> {
    (origin != root).then(|| {
        let real = visible(&root.to_string_lossy());
        format!("the chat's folder is a link: this runs in {real}")
    })
}

/// The scope an approved call runs in: the chat's folder by the real path the
/// question was about, so a link changed from here on leads nowhere else.
/// `None` once the folder is not the approved one.
pub(super) async fn held(
    host: &ToolHost,
    scope: &TurnScope,
    asked: Option<GitAsked>,
) -> Option<TurnScope> {
    let (env, origin) = (host.scope_env(scope), scope.origin.clone());
    let root = tokio::task::spawn_blocking(move || {
        let asked = asked?;
        let root = asked.folder.still_chat(&env, &origin)?;
        (repo_entry(root) == asked.repo).then(|| root.to_path_buf())
    })
    .await
    .ok()??;
    Some(scope.at(root))
}

/// Judges a call before it asks. Reads the disk (the root) and the batch
/// store. An add or a commit also looks at the repository and returns the ask
/// the user answers (`None` for a read verb: the caller asks by locality).
pub(super) async fn plan(
    host: &ToolHost,
    scope: &TurnScope,
    call: &Call,
) -> Result<Option<ApprovalAsk>, String> {
    // A path the model names is refused here, so a refusal opens no prompt.
    match call {
        Call::GitDiff { path: Some(p), .. } | Call::GitLog { path: Some(p), .. } => {
            pure::check(p).map_err(GitError::reason)?;
        }
        Call::GitAdd { paths } => {
            let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
            pure::check_add(&refs).map_err(GitError::reason)?;
        }
        Call::GitCommit { message } => pure::check_message(message).map_err(GitError::reason)?,
        Call::GitBranchDelete { branch, .. } => {
            pure::check_branch(branch).map_err(GitError::reason)?;
        }
        Call::GitIdentitySet { name, email } => {
            pure::Identity::new(name, email).map_err(GitError::reason)?;
        }
        _ => {}
    }
    if let Err(why) = ready(host, scope).await {
        return Err(match call {
            Call::GitFetch | Call::GitPull | Call::GitPush => {
                super::git_remote::not_ready(&why, call.name()).to_string()
            }
            _ => why.into_owned(),
        });
    }
    match call {
        Call::GitInit => plan_init(host, scope).await.map(Some),
        Call::GitFetch => super::git_remote::plan_remote(host, scope, RemoteOp::Fetch)
            .await
            .map(Some),
        Call::GitPull => super::git_remote::plan_remote(host, scope, RemoteOp::Pull)
            .await
            .map(Some),
        Call::GitPush => super::git_remote::plan_remote(host, scope, RemoteOp::Push)
            .await
            .map(Some),
        Call::GitAdd { paths } => (plan_add(host, scope, paths).await)
            .map(Some)
            .map_err(|why| {
                let known = [NOT_A_REPO, REPO_REFUSED].into_iter().find(|k| *k == why);
                known.map_or(why, |known| or_init(host, scope, known).to_owned())
            }),
        Call::GitCommit { message } => (plan_commit(host, scope, message).await)
            .map(Some)
            .map_err(|why| or_init(host, scope, why).to_owned()),
        Call::GitCommitReauthor => plan_reauthor(host, scope)
            .await
            .map(Some)
            .map_err(String::from),
        Call::GitBranchDelete { branch, force } => (plan_branch(host, scope, branch, *force).await)
            .map(Some)
            .map_err(String::from),
        _ => Ok(None),
    }
}

/// `why`, naming `git_init` when the chat's folder can take a repository and
/// the turn can create one.
pub(super) fn or_init(host: &ToolHost, scope: &TurnScope, why: &'static str) -> &'static str {
    // A plain folder reads as one of these two, by what git finds above it.
    let no_repo = why == NOT_A_REPO || why == REPO_REFUSED;
    if !no_repo || !scope.families.contains(Family::GitStage) {
        return why;
    }
    let env = host.scope_env(scope);
    let free =
        root_of(&env, &scope.origin).is_ok_and(|(_, root)| init_refusal(&env, &root).is_ok());
    match free {
        true => NOT_A_REPO_INIT,
        false => why,
    }
}

/// What stands in a folder where a repository would be looked for.
enum Occupant {
    Nothing,
    Repository,
    LinkedWorktree,
    Bare,
    /// Something in the way that is no repository, said as it is.
    Junk(&'static str),
}

/// What `dir` holds as a repository or in the place of one. An empty `.git`
/// folder is nothing; a `.git` link never is, as git would write wherever it
/// leads.
fn occupant(dir: &Path) -> Occupant {
    let is_bare =
        || dir.join("HEAD").is_file() && dir.join("objects").is_dir() && dir.join("refs").is_dir();
    let none = || match is_bare() {
        true => Occupant::Bare,
        false => Occupant::Nothing,
    };
    let dot_git = dir.join(".git");
    let Ok(entry) = fs::symlink_metadata(&dot_git) else {
        return none();
    };
    let Ok(meta) = fs::metadata(&dot_git) else {
        return match entry.is_symlink() {
            true => Occupant::Junk("is a link to nothing"),
            false => Occupant::Junk("is a file or folder that cannot be read"),
        };
    };
    let complete = |git: &Path| {
        git.join("HEAD").is_file() && git.join("objects").is_dir() && git.join("refs").is_dir()
    };
    if entry.is_symlink() {
        return match meta.is_dir() && complete(&dot_git) {
            true => Occupant::Repository,
            false => Occupant::Junk("is a link"),
        };
    }
    if meta.is_dir() {
        if fs::read_dir(&dot_git).is_ok_and(|mut e| e.next().is_none()) {
            return none();
        }
        return match complete(&dot_git) {
            true => Occupant::Repository,
            false => Occupant::Junk("is a folder that is not a complete git repository"),
        };
    }
    let named = meta
        .is_file()
        .then(|| crate::runtime::workspace::gitdir_at(dir))
        .flatten();
    match named.is_some_and(|git| git.join("HEAD").is_file()) {
        true if crate::runtime::workspace::verified_common(dir, 4096).is_some() => {
            Occupant::LinkedWorktree
        }
        true => Occupant::Repository,
        false => Occupant::Junk("is a file that names no repository"),
    }
}

/// The home folder, resolved.
fn real_home(env: &crate::runtime::tools::ToolEnv) -> Option<PathBuf> {
    env.home.as_ref().and_then(|h| fs::canonicalize(h).ok())
}

/// Why no repository can be created in `root`, the chat's real folder, and
/// what to do.
pub(super) fn init_refusal(
    env: &crate::runtime::tools::ToolEnv,
    root: &Path,
) -> Result<(), String> {
    let here = super::files::chat_folder(env);
    let concrete = crate::runtime::folder::probe(env, root)
        .is_ok_and(|p| p.verdict == crate::core::ai::chat::folder::Verdict::Concrete);
    if !concrete {
        return Err(format!(
            "{here} cannot take a repository made from the chat: it is too broad or outside your home folder; ask the user to run /cd <project folder>, then call git_init"
        ));
    }
    // The home folder and what is above it are never a project: a dotfiles
    // repository there does not take this folder.
    let home = real_home(env);
    let below_home = |dir: &&Path| home.as_deref() != Some(*dir);
    for dir in root.ancestors().take_while(below_home) {
        let at = dir.display();
        let is = match occupant(dir) {
            Occupant::Nothing => continue,
            Occupant::Repository => format!("is already in a git repository at {at}"),
            Occupant::LinkedWorktree => {
                format!("is a linked worktree of a repository, at {at}")
            }
            Occupant::Bare => format!("is in a bare repository at {at}"),
            Occupant::Junk(what) => {
                return Err(format!(
                    "{here} cannot take a repository: {at}/.git {what}; nothing was created: the user moves it away or removes it, then call git_init"
                ));
            }
        };
        return Err(format!(
            "{here} {is}; nothing was created: use git_add and git_commit there"
        ));
    }
    Ok(())
}

/// What to add to a failed `git_init` about the `.git` it left in `root`.
/// Nothing is deleted: a folder there may no longer be the one git made.
pub(super) fn left_behind(root: &Path) -> String {
    let dot_git = root.join(".git");
    if !fs::read_dir(&dot_git).is_ok_and(|mut entries| entries.next().is_some()) {
        return String::new();
    }
    let at = flat(&dot_git.to_string_lossy(), INIT_SHOWN).0;
    format!(
        "; {at} is left incomplete and nothing was deleted: the user can remove it, then call git_init"
    )
}

/// The run context of a `git_init`, once its folder can take a repository.
async fn init_context(host: &ToolHost, scope: &TurnScope) -> Result<Ctx, String> {
    let key = scope.git_key().ok_or(COULD_NOT)?;
    let helper = host.exec.helper.clone().ok_or(COULD_NOT)?;
    let parent = scratch_parent(host).ok_or(COULD_NOT)?;
    let read = host.exec.read.clone();
    let unreported = host.exec.sink(key);
    let (env, origin, home) = (
        host.scope_env(scope),
        scope.origin.clone(),
        host.home.clone(),
    );
    tokio::task::spawn_blocking(move || {
        let ctx = context(&*read, &env, &origin, home, parent, helper, unreported)?;
        init_refusal(&env, &ctx.root)?;
        Ok(ctx)
    })
    .await
    .map_err(|_| COULD_NOT)?
}

/// The branch a `git_init` would start on, refused when git would not take it.
async fn init_branch(host: &ToolHost, ctx: &Ctx) -> Result<String, String> {
    let read = &*host.exec.read;
    let branch = runtime::default_branch(ctx, read)
        .await
        .map_err(fault_text)?;
    if runtime::valid_branch(ctx, read, &branch)
        .await
        .map_err(fault_text)?
    {
        return Ok(branch);
    }
    Err(format!(
        "your git setting init.defaultBranch is \"{}\", which is not a valid branch name; nothing was created: the user fixes it with git config --global init.defaultBranch main, then call git_init",
        flat(&branch, INIT_SHOWN).0
    ))
}

/// The ask of a `git_init`: the folder and the branch it would start on.
async fn plan_init(host: &ToolHost, scope: &TurnScope) -> Result<ApprovalAsk, String> {
    let ctx = init_context(host, scope).await?;
    let branch = init_branch(host, &ctx).await?;
    let home = real_home(&host.scope_env(scope));
    Ok(ApprovalAsk::GitInit {
        folder: flat(&ctx.root.to_string_lossy(), INIT_SHOWN).0,
        branch: flat(&branch, INIT_SHOWN).0,
        dotfiles: home.is_some_and(|home| matches!(occupant(&home), Occupant::Repository)),
        worker: worker_of(scope),
    })
}

/// The approved `git_init`: everything is checked again, then lazarobox runs
/// it itself, and keeps its own `.lzr/` out of the new repository.
async fn init(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
) -> Result<(Outcome, ToolStatus, String), String> {
    let Some(ApprovalAsk::GitInit { branch, .. }) = reviewed else {
        return Err(INIT_NOT_ASKED.to_owned());
    };
    let ctx = init_context(host, scope).await?;
    let now = init_branch(host, &ctx).await?;
    // The folder was held by [`run`]; the branch is the one asked about, and
    // git would write the repository wherever a `.git` link made since leads.
    let linked = fs::symlink_metadata(ctx.root.join(".git")).is_ok_and(|m| m.is_symlink());
    if flat(&now, INIT_SHOWN).0 != branch || linked {
        return Err(INIT_NOT_ASKED.to_owned());
    }
    let done = runtime::init(&ctx, &*host.exec.read, &now).await;
    let failed = match &done {
        Ok(done) if done.ended.exit == Some(0) && !done.ended.timed_out => None,
        Ok(done) => Some(failed_with(&done.capture.text(), FAILED)),
        Err(_) => Some(COULD_NOT.to_owned()),
    };
    if let Some(why) = failed {
        return Err(why + &left_behind(&ctx.root));
    }
    let root = ctx.root.clone();
    let ignored = tokio::task::spawn_blocking(move || {
        (root.join(".lzr").is_dir()).then(|| gitignore::ensure(&root).line())
    })
    .await
    .map_err(|_| COULD_NOT)?;
    let mut text = format!(
        "created a git repository on branch {branch}, with no hooks; git_add and git_commit work now"
    );
    if let Some(line) = ignored.flatten() {
        text.push('\n');
        text.push_str(&line);
    }
    Ok(ended(ToolStatus::Ok, text, GIT_INIT_DONE))
}

/// The files an add of `paths` stages: modified, deleted and new files, the
/// secrets and ignored files out. The ask counts them and the run stages
/// exactly them, so the two cannot differ. Empty means nothing matches, and
/// the error says why (git's own reason for an ignored path, a lock).
async fn add_files(opened: &Opened, paths: &[String]) -> Result<Vec<String>, String> {
    let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
    let list = pure::add_list_argv(&opened.repo.dir, &refs).map_err(GitError::reason)?;
    let ran = exec(opened, list, true).await?;
    let files = match runtime::status_output(&ran.done) {
        Output::Text(_) => pure::parse_add_list(&ran.done.capture.bytes()).map_err(|name| {
            format!(
                "the file name {name} is not valid UTF-8 and cannot be staged: \
                 add the other paths by name, or rename it"
            )
        })?,
        Output::Truncated => return Err(ADD_TOO_LARGE.to_owned()),
        Output::Failed => return Err(failed_with(&ran.done.capture.text(), FAILED)),
    };
    // A folder git lists (a file that became a folder, which `git add` would
    // recurse into with no secret exclude) is never added as a path: its files
    // are listed on their own. A repository inside (a gitlink) stays.
    let files: Vec<String> = (files.into_iter())
        .filter(|file| !is_plain_dir(&opened.ctx.root.join(file)))
        .collect();
    if !files.is_empty() {
        return Ok(files);
    }
    let why = pure::add_why_argv(&opened.repo.dir, &refs).map_err(GitError::reason)?;
    let ran = exec(opened, why, true).await?;
    Err(match runtime::status_output(&ran.done) {
        Output::Failed => failed_with(&ran.done.capture.text(), NO_MATCH),
        _ => NO_MATCH.to_owned(),
    })
}

/// Whether `path` is a folder (a symlink is not) with no repository inside.
fn is_plain_dir(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir() && !path.join(".git").exists())
}

/// The ask of an add: the paths as the prompt shows them whole, and how many
/// files would be staged (the secret excludes apply).
async fn plan_add(
    host: &ToolHost,
    scope: &TurnScope,
    paths: &[String],
) -> Result<ApprovalAsk, String> {
    let shown = add_line(paths).ok_or(TOO_MANY_PATHS)?;
    let opened = open(host, scope).await?;
    let files = add_files(&opened, paths).await?;
    Ok(ApprovalAsk::GitAdd {
        paths: shown,
        files: Some(files.len()),
        worker: worker_of(scope),
        listing: Some(pure::add_digest(&files)),
        folder: None,
    })
}

/// The staged files and the staged diff, once the index passed every check
/// (something is staged, no secret path, nothing cut).
async fn staged_diff(opened: &Opened) -> Result<(Vec<String>, Vec<u8>), &'static str> {
    let names = exec(opened, pure::index_names_argv(&opened.repo.dir), true).await?;
    let files = match runtime::status_output(&names.done) {
        Output::Text(raw) if raw.is_empty() => return Err(NOTHING_STAGED),
        Output::Text(raw) if pure::staged_has_secret(&raw) => return Err(SECRET_STAGED),
        Output::Text(raw) => (raw.split('\0'))
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect(),
        Output::Truncated => return Err(STAGE_TOO_LARGE),
        Output::Failed => return Err(FAILED),
    };
    let diff = exec(opened, pure::review_diff_argv(&opened.repo.dir), true).await?;
    let ended = &diff.done.ended;
    if ended.exit != Some(0) || ended.timed_out {
        return Err(FAILED);
    }
    if diff.done.capture.truncated() {
        return Err(STAGE_TOO_LARGE);
    }
    Ok((files, diff.done.capture.bytes()))
}

/// The identity of the repo, or the text that says how to get one: the tool
/// that sets it only for a turn that holds it.
fn repo_identity(opened: &Opened, scope: &TurnScope) -> Result<pure::Identity, &'static str> {
    let can_set = scope.families.contains(Family::GitWrite);
    (opened.repo.identity.clone()).map_err(|why| why.for_commit(can_set))
}

/// The ask of a commit: the message, the signing notice and the whole staged
/// diff in the review view. Nothing is committed yet.
async fn plan_commit(
    host: &ToolHost,
    scope: &TurnScope,
    message: &str,
) -> Result<ApprovalAsk, &'static str> {
    let opened = open(host, scope).await?;
    repo_identity(&opened, scope)?;
    let (files, diff) = staged_diff(&opened).await?;
    let hooks = pure::hooks_notice(&opened.repo.dir, &opened.repo.configured_hooks);
    let linked = folder_line(&scope.origin, &opened.ctx.root);
    let hooks = match (linked, hooks) {
        (Some(linked), Some(hooks)) => Some(format!("{linked}; {hooks}")),
        (linked, hooks) => linked.or(hooks),
    };
    let hooks_dir = opened.repo.dir.hooks();
    let running = tokio::task::spawn_blocking(move || running_hooks(&hooks_dir))
        .await
        .map_err(|_| COULD_NOT)?;
    let facts = (message, hooks.as_deref(), &running[..], &diff[..]);
    // A worker's names the worker and lists every staged file, so a file
    // another worker staged is in front of the user (#986).
    let review = match worker_of(scope) {
        Some(who) => CommitReview::by_worker(facts, &files, who),
        None => CommitReview::new(message, hooks.as_deref(), &running, &diff),
    };
    Ok(ApprovalAsk::Commit(Arc::new(review)))
}

/// The commit hooks that exist and are executable in the pinned hooks folder.
fn running_hooks(dir: &str) -> Vec<&'static str> {
    (pure::COMMIT_HOOKS.into_iter())
        .filter(|name| executable(&Path::new(dir).join(name)).is_some())
        .collect()
}

/// Runs an approved (or free) verb: judged again, then the jail. `reviewed`
/// is the ask the user answered, for a commit to compare with the index, and
/// `asked` the folder it was about: nothing runs once that changed.
pub(super) async fn run(
    host: &ToolHost,
    scope: &TurnScope,
    call: &Call,
    reviewed: Option<ApprovalAsk>,
    asked: Option<GitAsked>,
) -> (Outcome, ToolStatus, String) {
    let fail = |why: &str| ended(ToolStatus::Error, why.to_owned(), why);
    // An add or a commit holds the lock from here: a commit's recheck of the
    // index and its `git commit` never interleave with an add (#986).
    let _writing = match call {
        Call::GitAdd { .. } | Call::GitCommit { .. } | Call::GitInit => {
            Some(host.git_write.lock().await)
        }
        _ => None,
    };
    // The network verbs take their own locks, in their own order (#973): the
    // first one here, so the folder is checked once it is this call's turn.
    let net = match call {
        Call::GitFetch | Call::GitPull | Call::GitPush => Some(host.git_net.lock().await),
        _ => None,
    };
    // The disk may have changed while the prompt was open.
    let Some(scope) = held(host, scope, asked).await else {
        return fail(FOLDER_MOVED);
    };
    let scope = &scope;
    if let Some(net) = net {
        use super::git_remote::{fetch, pull, push};
        return match call {
            Call::GitFetch => fetch(host, scope, reviewed, net).await,
            Call::GitPull => pull(host, scope, reviewed, net).await,
            _ => push(host, scope, reviewed, net).await,
        };
    }
    // Without a nonce the output cannot be wrapped, so nothing may start.
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    if let Err(why) = ready(host, scope).await {
        return fail(&why);
    }
    let result = match call {
        Call::GitAdd { paths } => match add(host, scope, paths, reviewed, &nonce).await {
            Ok(done) => Ok(done),
            Err(why) => Ok(fail(&why)),
        },
        Call::GitCommit { message } => commit(host, scope, message, reviewed, &nonce).await,
        Call::GitIdentitySet { name, email } => identity(host, scope, name, email, &nonce).await,
        Call::GitCommitReauthor => reauthor(host, scope, reviewed, &nonce).await,
        Call::GitBranchDelete { branch, force } => {
            branch_delete(host, scope, (branch, *force), reviewed, &nonce).await
        }
        Call::GitInit => match init(host, scope, reviewed).await {
            Ok(done) => Ok(done),
            Err(why) => Ok(fail(&why)),
        },
        _ => (go(host, scope, call, &nonce).await).map_err(|why| or_init(host, scope, why)),
    };
    result.unwrap_or_else(fail)
}

/// The names in the index, NUL separated.
async fn index_names(opened: &Opened) -> Result<String, String> {
    let ran = exec(opened, pure::index_names_argv(&opened.repo.dir), true).await?;
    match runtime::status_output(&ran.done) {
        Output::Text(raw) => Ok(raw),
        Output::Truncated => Err(STAGE_TOO_LARGE.to_owned()),
        Output::Failed => Err(FAILED.to_owned()),
    }
}

/// The approved add: lists the files again, stages exactly the ones the user
/// approved (else nothing) in literal chunks, and unstages any secret that
/// still got in.
async fn add(
    host: &ToolHost,
    scope: &TurnScope,
    paths: &[String],
    reviewed: Option<ApprovalAsk>,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), String> {
    let Some(ApprovalAsk::GitAdd {
        listing: Some(approved),
        ..
    }) = reviewed
    else {
        return Err(ADD_NOT_ASKED.to_owned());
    };
    let opened = open(host, scope).await?;
    let files = add_files(&opened, paths).await?;
    if pure::add_digest(&files) != approved {
        return Err(ADD_CHANGED.to_owned());
    }
    let before = index_names(&opened).await?;
    let mut changes = Vec::new();
    let mut staged = 0;
    let mut failure = None;
    for (argv, chunk) in pure::add_argvs(&opened.repo.dir, &files)
        .into_iter()
        .zip(files.chunks(pure::ADD_CHUNK))
    {
        let ran = exec(&opened, argv, false).await?;
        let ended = &ran.done.ended;
        let ok = ended.exit == Some(0) && !ended.timed_out;
        changes.extend(ran.changes);
        if !ok {
            failure = Some(git_failed(&ran.done.capture.text(), nonce));
            break;
        }
        staged += chunk.len();
    }
    // The last guard: nothing the secret rules refuse stays staged, even if a
    // folder grew under a path after the listing.
    let leaked = pure::leaked_secrets(&before, &index_names(&opened).await?);
    let mut lead = String::new();
    if !leaked.is_empty() {
        let unstage = exec(
            &opened,
            pure::unstage_argv(&opened.repo.dir, &leaked),
            false,
        )
        .await?;
        changes.extend(unstage.changes);
        let reset = unstage.done.ended.exit == Some(0);
        let note = if reset {
            ADD_LEAKED
        } else {
            ADD_UNSTAGE_FAILED
        };
        lead = format!("{} {note}\n", leaked.len());
    }
    let Some((outcome, status, summary)) = failure else {
        let result = match lead.is_empty() {
            true => (ToolStatus::Ok, "git add"),
            false => (ToolStatus::Error, "git add unstaged secrets"),
        };
        return Ok(finish(
            &opened,
            changes,
            result,
            format!("{lead}staged"),
            nonce,
        ));
    };
    if staged > 0 {
        lead.push_str(&format!(
            "{staged} of {} files were staged before git failed: ",
            files.len()
        ));
    }
    let summary = format!("{lead}{summary}");
    let text = format!("{lead}{}", outcome.text);
    Ok(finish(&opened, changes, (status, &summary), text, nonce))
}

/// The approved identity write: both keys with `git config --local` in the
/// jail, then the email read back. The watcher's report keeps every change
/// but the identity lines of a config file.
async fn identity(
    host: &ToolHost,
    scope: &TurnScope,
    name: &str,
    email: &str,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), &'static str> {
    let who = pure::Identity::new(name, email).map_err(GitError::reason)?;
    let opened = open(host, scope).await?;
    let mut changes = Vec::new();
    let mut written = 0;
    for argv in pure::identity_set_argvs(&opened.repo.dir, &who) {
        let ran = exec(&opened, argv, false).await?;
        let ended = &ran.done.ended;
        let ok = ended.exit == Some(0) && !ended.timed_out;
        changes.extend(ran.changes.into_iter().filter(|c| !is_identity_write(c)));
        if !ok {
            break;
        }
        written += 1;
    }
    let read = match written {
        2 => text_of(&opened, pure::identity_get_argv(&opened.repo.dir), true).await,
        _ => None,
    };
    let (status, summary, text) = identity_result(written, read.as_deref(), name, email);
    Ok(finish(&opened, changes, (status, summary), text, nonce))
}

/// The result of the identity write: how many of the two writes (name, then
/// email) ended well and the email read back after both. A name written
/// without its email is said plainly: the repo now has a mixed author.
fn identity_result(
    written: usize,
    read: Option<&str>,
    name: &str,
    email: &str,
) -> (ToolStatus, &'static str, String) {
    let error = |text: String| (ToolStatus::Error, FAILED, text);
    match (written, read) {
        (2, Some(got)) if got.trim() == email => (
            ToolStatus::Ok,
            "git config user",
            format!("commit author set to {name} <{email}> in this repository's config"),
        ),
        (2, _) => (
            ToolStatus::Error,
            IDENTITY_NOT_CONFIRMED,
            IDENTITY_NOT_CONFIRMED.to_owned(),
        ),
        (1, _) => error(format!(
            "{FAILED}: user.name was set to {name} but user.email was not written; \
             commits now get a mixed author until git_identity_set succeeds"
        )),
        _ => error(format!("{FAILED}: nothing was written")),
    }
}

/// Whether a watched change is only the identity write: a config file whose
/// text is known on both sides (or new) and differs only in its `[user]`
/// name and email. Anything the watcher could not check stays reported.
fn is_identity_write(change: &Change) -> bool {
    let config = change.path.file_name().is_some_and(|n| n == "config");
    // A changed file keeps its text and mode on record; a new one has none.
    let known = match change.kind {
        Kind::Changed => change.before.is_some() && change.mode.0 == change.mode.1,
        Kind::Added => true,
        Kind::Removed | Kind::Unchecked => false,
    };
    config
        && known
        && (change.after.as_deref())
            .is_some_and(|after| pure::only_identity_changed(change.before.as_deref(), after))
}

/// The checks before a branch delete, plan and run alike: the branch exists
/// and is neither the current one, the base, nor checked out in any worktree.
/// A forced delete passes the same checks. Returns the full id of the tip.
async fn branch_checks(opened: &Opened, name: &str) -> Result<String, &'static str> {
    let dir = &opened.repo.dir;
    let tip = exec(
        opened,
        pure::branch_tip_argv(dir, name).map_err(GitError::reason)?,
        true,
    )
    .await?;
    let tip = match (tip.done.ended.exit, tip.done.ended.timed_out) {
        (Some(0), false) => match runtime::status_output(&tip.done) {
            Output::Text(raw) if !raw.trim().is_empty() => raw.trim().to_owned(),
            _ => return Err(FAILED),
        },
        (Some(1), false) => return Err(NO_BRANCH),
        _ => return Err(FAILED),
    };
    // Only git's exit 1 is a detached HEAD: any other end is not known, and
    // the delete is refused rather than guessed.
    let head = exec(opened, pure::current_branch_argv(dir), true).await?;
    let text = head.done.capture.text();
    let (exit, timed_out) = (head.done.ended.exit, head.done.ended.timed_out);
    match pure::parse_current(exit, timed_out, &text) {
        pure::Current::Branch(current) if current == name => return Err(IS_CURRENT),
        pure::Current::Unknown => return Err(FAILED),
        _ => {}
    }
    let listing = text_of(opened, pure::worktrees_argv(dir), true).await;
    let trees = pure::parse_worktrees(&listing.ok_or(FAILED)?);
    // The base branch is never deleted: what origin/HEAD says, the repo's
    // default branch and the main checkout's branch, and the usual names.
    let origin = text_of(opened, pure::base_branch_argv(dir), true).await;
    let default = text_of(opened, pure::default_branch_argv(dir), true).await;
    let known = [
        origin.as_deref().and_then(pure::parse_base),
        default.map(|d| d.trim().to_owned()),
        trees.main.clone(),
    ];
    let known: Vec<&str> = known.iter().flatten().map(String::as_str).collect();
    if pure::is_protected(name, &known) {
        return Err(IS_BASE);
    }
    if trees.all.iter().any(|checked| checked == name) {
        return Err(IN_WORKTREE);
    }
    Ok(tip)
}

/// How many commits only `name` holds (reachable from no other branch or
/// remote branch): the ones a forced delete would lose. Needs no base.
/// Zero means the plain delete does the work.
async fn lost_commits(opened: &Opened, name: &str) -> Result<usize, &'static str> {
    let argv = pure::lost_count_argv(&opened.repo.dir, name).map_err(GitError::reason)?;
    let count = text_of(opened, argv, true).await;
    match count.as_deref().and_then(pure::parse_count) {
        Some(0) => Err(IS_MERGED),
        Some(n) => Ok(n),
        None => Err(FAILED),
    }
}

/// The ask of a branch delete: the name and the tip, and for a forced one
/// how many commits would be lost. Nothing is deleted yet.
async fn plan_branch(
    host: &ToolHost,
    scope: &TurnScope,
    name: &str,
    force: bool,
) -> Result<ApprovalAsk, &'static str> {
    let opened = open(host, scope).await?;
    let tip = branch_checks(&opened, name).await?;
    let unmerged = match force {
        true => Some(lost_commits(&opened, name).await?),
        false => None,
    };
    Ok(ApprovalAsk::GitBranchDelete {
        branch: name.to_owned(),
        commit: tip,
        unmerged,
        worker: None,
        folder: None,
    })
}

/// The approved delete: the checks again, and the branch must still be at the
/// commit the user read. Git's refusal of an unmerged branch is reported and
/// the branch kept: nothing is retried with force.
async fn branch_delete(
    host: &ToolHost,
    scope: &TurnScope,
    (name, force): (&str, bool),
    reviewed: Option<ApprovalAsk>,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), &'static str> {
    let Some(ApprovalAsk::GitBranchDelete {
        branch,
        commit,
        unmerged,
        ..
    }) = reviewed
    else {
        return Err(COULD_NOT);
    };
    // A forced delete without the count the user read, or a plain one with
    // it, is not what was asked: nothing runs.
    if force != unmerged.is_some() {
        return Err(COULD_NOT);
    }
    let opened = open(host, scope).await?;
    let tip = branch_checks(&opened, name).await?;
    if branch != name || commit != tip {
        return Err(BRANCH_MOVED);
    }
    if force && lost_commits(&opened, name).await.ok() != unmerged {
        return Err(BRANCH_MOVED);
    }
    let argv = pure::branch_delete_argv(&opened.repo.dir, name, force).map_err(GitError::reason)?;
    let ran = exec(&opened, argv, false).await?;
    let ended = &ran.done.ended;
    let ok = ended.exit == Some(0) && !ended.timed_out;
    // Git's words hold the branch name: data, wrapped like any other.
    let raw = ran.done.capture.text();
    let body = label::wrap(nonce, &raw);
    if ok {
        let summary = format!("deleted {name}");
        let text = format!("deleted {name}\n{body}");
        return Ok(finish(
            &opened,
            ran.changes,
            (ToolStatus::Ok, &summary),
            text,
            nonce,
        ));
    }
    let reason = pure::reason_line(&raw);
    let hint = if force { "" } else { FORCE_HINT };
    let text = format!("{FAILED}: {reason}\n{KEPT}; {hint}\n{body}");
    let summary = format!("not deleted: {reason}");
    Ok(finish(
        &opened,
        ran.changes,
        (ToolStatus::Error, &summary),
        text,
        nonce,
    ))
}

/// The ask of a re-author: HEAD's subject, its author and the new one, once
/// every check passed. Nothing is rewritten yet.
async fn plan_reauthor(host: &ToolHost, scope: &TurnScope) -> Result<ApprovalAsk, &'static str> {
    let opened = open(host, scope).await?;
    let who = repo_identity(&opened, scope)?;
    let head = reauthor_checks(&opened, &who).await?;
    Ok(ApprovalAsk::Reauthor {
        commit: head.id,
        subject: head.subject,
        from: head.author,
        to: pure::author_of(&who),
        folder: None,
    })
}

/// HEAD, once the checks before a re-author passed: there is a HEAD, nothing
/// is staged, no remote-tracking branch holds it and its author is not
/// already `who`.
async fn reauthor_checks(
    opened: &Opened,
    who: &pure::Identity,
) -> Result<pure::Head, &'static str> {
    let dir = &opened.repo.dir;
    // An unborn HEAD is git's fatal exit 128; any other failure is a failure,
    // not "no commit".
    let read = exec(opened, pure::head_argv(dir), true).await?;
    let head = match (read.done.ended.exit, read.done.ended.timed_out) {
        (Some(0), false) => match runtime::status_output(&read.done) {
            Output::Text(raw) => pure::parse_head(&raw).ok_or(FAILED)?,
            _ => return Err(FAILED),
        },
        (Some(128), false) => return Err(NO_HEAD),
        _ => return Err(FAILED),
    };
    let staged = exec(opened, pure::staged_argv(dir), true).await?;
    match (staged.done.ended.exit, staged.done.ended.timed_out) {
        (Some(0), false) => {}
        (Some(1), false) => return Err(STAGED_FOR_REAUTHOR),
        _ => return Err(FAILED),
    }
    let remote = pure::remote_contains_argv(dir, &head.id).ok_or(FAILED)?;
    match text_of(opened, remote, true).await {
        Some(refs) if refs.trim().is_empty() => {}
        Some(_) => return Err(PUSHED),
        None => return Err(FAILED),
    }
    if head.raw_author == pure::author_of(who) {
        return Err(SAME_AUTHOR);
    }
    Ok(head)
}

/// The approved re-author: only if HEAD and the identity are still the ones
/// the user read, then the amend in the jail and the tree compared.
async fn reauthor(
    host: &ToolHost,
    scope: &TurnScope,
    reviewed: Option<ApprovalAsk>,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), &'static str> {
    let Some(ApprovalAsk::Reauthor { commit, to, .. }) = reviewed else {
        return Err(COULD_NOT);
    };
    let mut opened = open(host, scope).await?;
    opened.ctx.timeout = COMMIT_TIMEOUT;
    let who = repo_identity(&opened, scope)?;
    let head = reauthor_checks(&opened, &who).await?;
    if head.id != commit || pure::author_of(&who) != to {
        return Err(HEAD_MOVED);
    }
    let dir = &opened.repo.dir;
    let before = text_of(&opened, pure::head_tree_argv(dir), true).await;
    let before = before.ok_or(FAILED)?.trim().to_owned();
    let ran = exec(&opened, pure::reauthor_argv(dir, &who), false).await?;
    let ended = &ran.done.ended;
    let ok = ended.exit == Some(0) && !ended.timed_out;
    // The output holds the hooks' words: data, wrapped like any other.
    let body = label::wrap(nonce, &ran.done.capture.text());
    if !ok {
        let text = format!("{FAILED}\n{body}");
        return Ok(finish(
            &opened,
            ran.changes,
            (ToolStatus::Error, FAILED),
            text,
            nonce,
        ));
    }
    let after = text_of(&opened, pure::head_argv(dir), true).await;
    let new_id = after.as_deref().and_then(pure::parse_head).map(|h| h.id);
    let short = new_id.as_deref().and_then(|id| id.get(..7)).unwrap_or("?");
    let done = format!("HEAD re-authored as {to}: {short}\n{body}");
    // Warn, never undo, as for a commit: a hook may have changed the tree.
    let Some(drift) = drift_of(&opened, &before, true).await else {
        return Ok(finish(
            &opened,
            ran.changes,
            (ToolStatus::Ok, "git commit --amend"),
            done,
            nonce,
        ));
    };
    let text = format!("{}\n{done}", redact(&drift.0).text);
    let summary = if drift.1 {
        "the re-authored commit differs from HEAD before it; a secret path was committed"
    } else {
        "the re-authored commit differs from HEAD before it"
    };
    Ok(finish(
        &opened,
        ran.changes,
        (ToolStatus::Error, summary),
        text,
        nonce,
    ))
}

/// What to make of a `git commit`, from how git ended and where HEAD is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Judged<'a> {
    /// Git ended well and HEAD moved to this commit.
    Compare(&'a str),
    /// Git ended well and HEAD is where it was.
    Unmoved,
    /// Git ended badly and HEAD moved to this commit.
    Unclean(&'a str),
    /// Git ended badly and nothing moved.
    Failed,
    /// HEAD could not be read afterwards.
    Unreadable,
}

/// Judges a commit (design section 6). `before` is the commit of HEAD, `None`
/// on an unborn branch; `after` is `None` when HEAD cannot be read.
pub(super) fn judge_commit<'a>(
    ended_well: bool,
    before: Option<&str>,
    after: Option<Option<&'a str>>,
) -> Judged<'a> {
    match after {
        None => Judged::Unreadable,
        Some(after) if after == before && ended_well => Judged::Unmoved,
        Some(after) if after == before => Judged::Failed,
        // A HEAD that had a commit and now names none is not a move.
        Some(None) => Judged::Unreadable,
        Some(Some(sha)) if ended_well => Judged::Compare(sha),
        Some(Some(sha)) => Judged::Unclean(sha),
    }
}

const LOOK: &str = "run git_log and git_status to look; do not commit again";
const LOOK_AND_TELL: &str =
    "run git_log and git_status to look, then tell the user; do not commit again";
/// Nothing of ours may have been committed, so it is not ruled out.
const LOOK_FIRST: &str = "run git_log and git_status to look, then tell the user; commit again only if the approved commit is not in the log";

pub(super) fn commit_finished(sha: &str, cause: &str, note: &str) -> Hint {
    let sha = sha.get(..7).unwrap_or(sha);
    let why = format!("the commit {sha} was made, but git did not end well ({cause}){note}");
    Hint::model(Cond::CommitFinished, why, LOOK)
}

/// HEAD moved after a bad end, to a commit that is not shown to be ours.
pub(super) fn commit_unproven(cause: &str, secret: bool) -> Hint {
    let held = if secret {
        "; a secret path differs from the reviewed changes there"
    } else {
        ""
    };
    let why = format!(
        "git did not end well ({cause}) and HEAD moved, but lazarobox cannot tell whether the commit there is the one you approved{held}"
    );
    Hint::model(Cond::CommitFinished, why, LOOK_FIRST)
}

pub(super) fn head_unmoved() -> Hint {
    let why = "git said the commit went well but HEAD did not move; the commit may exist elsewhere";
    Hint::model(Cond::HeadMoved, why, LOOK_AND_TELL)
}

pub(super) fn head_unreadable() -> Hint {
    let why = "the commit may have been made, but HEAD could not be read afterwards";
    Hint::model(Cond::HeadReadable, why, LOOK_AND_TELL)
}

/// The status, the row and the first lines of a commit that left another
/// commit at HEAD. `cause` is set when git did not end well, `proven` when
/// HEAD is shown to be the approved commit, `drift` when its tree is not the
/// reviewed one.
pub(super) fn commit_end(
    sha: &str,
    cause: Option<&str>,
    proven: bool,
    drift: Option<(String, bool)>,
) -> (ToolStatus, String, String) {
    let secret = drift.as_ref().is_some_and(|(_, secret)| *secret);
    let unchecked = matches!(&drift, Some((notice, _)) if notice == NOT_CHECKED);
    let notice = drift.map(|(notice, _)| redact(&notice).text);
    let Some(cause) = cause else {
        return match notice {
            None => (ToolStatus::Ok, "git commit".to_owned(), String::new()),
            Some(mut notice) => {
                if !proven && !unchecked {
                    notice.push_str(" git ended well, so a commit was made, but the content or message at HEAD is not exactly what was approved: run git_log before committing again.");
                }
                (ToolStatus::Error, drifted(proven, secret), notice)
            }
        };
    };
    if !proven {
        let (status, row, mut text) = hinted(commit_unproven(cause, secret));
        if let Some(notice) = notice.filter(|_| !unchecked) {
            text = format!("{text}\n{notice}");
        }
        return (status, row, text);
    }
    match notice {
        None => hinted(commit_finished(sha, cause, "")),
        Some(_) if unchecked => {
            let note = "; its tree was not compared with the reviewed changes";
            hinted(commit_finished(sha, cause, note))
        }
        // A different tree takes precedence over the hint.
        Some(notice) => {
            let text = format!(
                "{notice}\ngit did not end well ({cause}): the commit was made, do not commit again"
            );
            (ToolStatus::Error, drifted(proven, secret), text)
        }
    }
}

/// The row of a HEAD whose tree is not the reviewed one.
fn drifted(proven: bool, secret: bool) -> String {
    let what = if proven { "commit" } else { "HEAD" };
    let held = match (secret, proven) {
        (false, _) => "",
        (true, true) => "; a secret path was committed",
        (true, false) => "; a secret path is in it",
    };
    format!("{what} differs from the reviewed changes{held}")
}

/// The commit object `sha`, or `None` when it cannot be read.
async fn read_commit(opened: &Opened, sha: &str) -> Option<pure::CommitObject> {
    let argv = pure::commit_object_argv(&opened.repo.dir, sha)?;
    pure::parse_commit(&text_of(opened, argv, true).await?)
}

/// The commit HEAD points at, `Some(None)` on an unborn branch; `None` when
/// it cannot be read.
async fn read_head(opened: &Opened) -> Option<Option<String>> {
    let ran = exec(opened, pure::pinned_head_argv(&opened.repo.dir), true)
        .await
        .ok()?;
    match (ran.done.ended.exit, ran.done.ended.timed_out) {
        (Some(0), false) => match runtime::status_output(&ran.done) {
            Output::Text(raw) => Some(Some(raw.trim().to_owned())),
            _ => None,
        },
        (Some(1), false) => Some(None),
        _ => None,
    }
}

/// The approved commit: only if the index is what the user read.
async fn commit(
    host: &ToolHost,
    scope: &TurnScope,
    message: &str,
    reviewed: Option<ApprovalAsk>,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), &'static str> {
    let Some(ApprovalAsk::Commit(reviewed)) = reviewed else {
        return Err(COULD_NOT);
    };
    let mut opened = open(host, scope).await?;
    opened.ctx.timeout = COMMIT_TIMEOUT;
    let who = repo_identity(&opened, scope)?;
    // Where HEAD is before anything runs; unreadable means nothing runs.
    let head = read_head(&opened).await.ok_or(FAILED)?;
    // The tree is taken BEFORE the byte-for-byte recheck, so an index change
    // between the two cannot become the "reviewed" tree: the recheck sees it.
    let tree = exec(&opened, pure::write_tree_argv(&opened.repo.dir), false).await?;
    let before = match runtime::status_output(&tree.done) {
        Output::Text(raw) => raw.trim().to_owned(),
        // Git's words, such as a held index.lock, say why; nothing is retried.
        _ => return Ok(git_failed(&tree.done.capture.text(), nonce)),
    };
    if !reviewed.same_staged(&staged_diff(&opened).await?.1) {
        return Err(STAGED_CHANGED);
    }
    let argv = pure::commit_argv(&opened.repo.dir, &who, message).map_err(GitError::reason)?;
    opened.ctx.timeout = host.exec.commit_timeout;
    let ran = exec(&opened, argv, false).await;
    #[cfg(test)]
    let ran = match host.exec.commit_unreaped {
        true => ran.and(Err(COULD_NOT)),
        false => ran,
    };
    opened.ctx.timeout = TIMEOUT;
    // A runner that failed may have run git first: HEAD decides, not the error.
    let (ok, raw, changes, fault) = match ran {
        Ok(ran) => {
            let ended = &ran.done.ended;
            let ok = ended.exit == Some(0) && !ended.timed_out;
            (ok, ran.done.capture.text(), ran.changes, None)
        }
        Err(why) => (false, String::new(), Vec::new(), Some(why)),
    };
    let after = read_head(&opened).await;
    // The output holds the hooks' words: data, wrapped like any other.
    let body = match fault {
        None => label::wrap(nonce, &raw),
        Some(_) => String::new(),
    };
    let (status, summary, lead) =
        match judge_commit(ok, head.as_deref(), after.as_ref().map(Option::as_deref)) {
            Judged::Failed => {
                if let Some(why) = fault {
                    return Err(why);
                }
                let mut text = format!("{FAILED}\n{body}");
                if let Some(note) = index_drift(&opened, &before).await {
                    text = format!("{FAILED}: {note}\n{body}");
                }
                let reason = failed_with(&raw, FAILED);
                let done = (ToolStatus::Error, reason.as_str());
                return Ok(finish(&opened, changes, done, text, nonce));
            }
            // Warn, never undo (user decision 2026-10-28): a hook may have
            // changed what was committed after the review.
            Judged::Compare(sha) | Judged::Unclean(sha) => {
                // A HEAD that moved is not by itself our commit: a hook or
                // another process may have moved it.
                let made = read_commit(&opened, sha).await;
                let proven = made
                    .as_ref()
                    .is_some_and(|c| c.is(head.as_deref(), message));
                let tree = made.as_ref().map(|c| c.tree.as_str());
                let drift = differing(&opened, &before, tree).await.map(|listing| {
                    let notice = listing.map(|l| pure::drift_notice_for(&l, false, proven));
                    notice.unwrap_or_else(|| (NOT_CHECKED.to_owned(), false))
                });
                let cause = (!ok).then(|| match fault {
                    Some(_) => "lazarobox lost track of git after it ran".to_owned(),
                    None => {
                        let secs = host.exec.commit_timeout.as_secs();
                        format!("a hook or the {secs} s limit")
                    }
                });
                commit_end(sha, cause.as_deref(), proven, drift)
            }
            Judged::Unmoved => hinted(head_unmoved()),
            Judged::Unreadable => hinted(head_unreadable()),
        };
    let text = match (lead.is_empty(), body.is_empty()) {
        (true, _) => body,
        (false, true) => lead,
        (false, false) => format!("{lead}\n{body}"),
    };
    Ok(finish(&opened, changes, (status, &summary), text, nonce))
}

/// A hint as the status, the row and the first line of a result.
fn hinted(hint: Hint) -> (ToolStatus, String, String) {
    let text = hint.to_string();
    (ToolStatus::Error, text.clone(), text)
}

/// The text of a git run that ended well, or `None`.
pub(super) async fn text_of(opened: &Opened, argv: Vec<String>, read_verb: bool) -> Option<String> {
    let ran = exec(opened, argv, read_verb).await.ok()?;
    match runtime::status_output(&ran.done) {
        Output::Text(raw) => Some(raw),
        _ => None,
    }
}

/// The notice for a failed commit whose hooks changed the index, or `None`.
async fn index_drift(opened: &Opened, before: &str) -> Option<String> {
    let dir = &opened.repo.dir;
    let after = text_of(opened, pure::write_tree_argv(dir), false).await?;
    if after.trim() == before {
        return None;
    }
    let names = text_of(opened, pure::index_names_argv(dir), true).await;
    let secret = names.is_some_and(|n| pure::staged_has_secret(&n));
    Some(pure::index_notice(secret))
}

/// How the commit just made differs from the reviewed tree: the notice and
/// whether a secret path is in it, or `None` when it is the reviewed tree.
async fn drift_of(opened: &Opened, before: &str, amend: bool) -> Option<(String, bool)> {
    let after = text_of(opened, pure::head_tree_argv(&opened.repo.dir), true).await;
    let listing = differing(opened, before, after.as_deref().map(str::trim)).await?;
    Some(listing.map_or((NOT_CHECKED.to_owned(), false), |l| {
        pure::drift_notice_for(&l, amend, true)
    }))
}

/// The paths that differ between the reviewed tree and `after` (`None`: not
/// known), as a `-z` listing: `None` when they are the same tree, `Some(None)`
/// when they cannot be compared.
async fn differing(opened: &Opened, before: &str, after: Option<&str>) -> Option<Option<String>> {
    if after == Some(before) {
        return None;
    }
    Some(
        match after.and_then(|a| pure::tree_diff_argv(&opened.repo.dir, before, a)) {
            Some(argv) => text_of(opened, argv, true).await,
            None => None,
        },
    )
}

/// The result of a write verb, with the watched places it changed.
pub(super) fn finish(
    opened: &Opened,
    mut changes: Vec<Change>,
    (status, summary): (ToolStatus, &str),
    mut text: String,
    nonce: &str,
) -> (Outcome, ToolStatus, String) {
    changes.extend(opened.unreported.drain());
    if let Some(note) = super::exec::changes_note(&changes, nonce) {
        text.push_str(&note);
    }
    ended(status, text, summary)
}

/// The preflight of the repository of a chat or a worker's run: the run
/// context and what git says.
pub(super) async fn open(host: &ToolHost, scope: &TurnScope) -> Result<Opened, &'static str> {
    let key = scope.git_key().ok_or(COULD_NOT)?;
    let helper = host.exec.helper.clone().ok_or(COULD_NOT)?;
    let parent = scratch_parent(host).ok_or(COULD_NOT)?;
    let read = host.exec.read.clone();
    let unreported = host.exec.sink(key);
    let (env, origin, home) = (
        host.scope_env(scope),
        scope.origin.clone(),
        host.home.clone(),
    );
    let ctx = {
        let (read, unreported) = (read.clone(), unreported.clone());
        tokio::task::spawn_blocking(move || {
            context(&*read, &env, &origin, home, parent, helper, unreported)
        })
        .await
        .map_err(|_| COULD_NOT)??
    };
    let repo = runtime::open(&ctx, &*read).await.map_err(fault_text)?;
    Ok(Opened {
        ctx,
        repo,
        read,
        unreported,
    })
}

async fn go(
    host: &ToolHost,
    scope: &TurnScope,
    call: &Call,
    nonce: &str,
) -> Result<(Outcome, ToolStatus, String), &'static str> {
    let opened = open(host, scope).await?;
    let repo = &opened.repo;
    let (argv, label) = match call {
        Call::GitStatus => (Ok(pure::status_argv(&repo.dir)), "git status"),
        Call::GitDiff { staged, path } => (
            pure::diff_argv(&repo.dir, *staged, path.as_deref()),
            "git diff",
        ),
        Call::GitLog { max_count, path } => (
            pure::log_argv(&repo.dir, *max_count, path.as_deref()),
            "git log",
        ),
        _ => return Err(refusal_text(ToolError::UnknownTool)),
    };
    let argv = argv.map_err(|why: GitError| why.reason())?;
    let ran = exec(&opened, argv, true).await?;
    let mut changes = ran.changes;
    changes.extend(opened.unreported.drain());
    let body = match call {
        Call::GitDiff { .. } => diff_text(&ran.done),
        _ => listing(call, &ran.done),
    };
    let (status, mut text) = match body {
        Ok(body) => (ToolStatus::Ok, label::wrap(nonce, &body)),
        Err(why) => (ToolStatus::Error, why.to_owned()),
    };
    if let Some(note) = super::exec::changes_note(&changes, nonce) {
        text.push_str(&note);
    }
    let summary = if status == ToolStatus::Ok {
        label
    } else {
        FAILED
    };
    Ok(ended(status, text, summary))
}

/// What a git run needs: the helper, a git in a system place, the canonical
/// home and root. Reads the disk: blocking.
fn context(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    env: &crate::runtime::tools::ToolEnv,
    origin: &Path,
    home: Option<OsString>,
    parent: PathBuf,
    helper: PathBuf,
    unreported: crate::runtime::tools::runner::Unreported,
) -> Result<Ctx, &'static str> {
    // The plan already gave the model the text of a refused root; a root
    // refused only now gets the one path text.
    let (_, root) = root_of(env, origin).map_err(|why| match why {
        Cow::Borrowed(text) => text,
        Cow::Owned(_) => REFUSED,
    })?;
    let home = home.and_then(|h| fs::canonicalize(h).ok()).ok_or(REFUSED)?;
    let scrubbed = scrub(read, &root, &parent);
    let path = scrubbed.iter().find(|(name, _)| name == "PATH");
    let git = path.and_then(|(_, value)| find_git(value)).ok_or(NO_GIT)?;
    Ok(Ctx {
        helper,
        git,
        home,
        root,
        scratch_parent: parent,
        timeout: TIMEOUT,
        unreported,
    })
}

/// The first executable `git` on a PATH whose real path is in a system place
/// (the only places the jail grants): a user-installed git first on PATH is
/// skipped, not picked and then refused.
pub(super) fn find_git(path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter_map(|dir| executable(&dir.join("git")))
        .find(|real| SYSTEM_RX.iter().any(|place| real.starts_with(place)))
}

/// The system places a git is looked for when the login PATH has none.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/local/bin";

/// [`find_git`] on `path`, then in the system places.
pub(crate) fn locate_git(path: &std::ffi::OsStr) -> Option<PathBuf> {
    find_git(path).or_else(|| find_git(std::ffi::OsStr::new(SYSTEM_PATH)))
}

pub(super) fn executable(candidate: &Path) -> Option<PathBuf> {
    let real = fs::canonicalize(candidate).ok()?;
    let meta = fs::metadata(&real).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(real)
}

/// The fixed text of a git fault: never a path or an OS message.
pub(super) fn fault_text(fault: Fault) -> &'static str {
    match fault {
        Fault::Spec(_) => NO_GIT,
        Fault::Root | Fault::Dir => REPO_REFUSED,
        Fault::Env | Fault::Version => TOO_OLD,
        Fault::Preflight => NOT_A_REPO,
        Fault::Io(_) => COULD_NOT,
    }
}

/// The text of a status or a log: parsed and rendered with clean names, then
/// redacted like a diff. A cut or failed run is an error, never a half-parsed list.
fn listing(
    call: &Call,
    done: &crate::runtime::tools::runner::Done,
) -> Result<String, &'static str> {
    let raw = match runtime::status_output(done) {
        Output::Text(raw) => raw,
        Output::Truncated => return Err(TOO_LARGE),
        Output::Failed => return Err(FAILED),
    };
    let text = match call {
        Call::GitStatus => pure::render_status(&pure::parse_status(&raw)),
        _ => pure::render_log(&pure::parse_log(&raw)),
    };
    Ok(redact(&text).text)
}

/// The text of a diff: the capture is already cleaned, cut and redacted.
fn diff_text(done: &crate::runtime::tools::runner::Done) -> Result<String, &'static str> {
    let ended = &done.ended;
    if ended.exit != Some(0) || ended.timed_out {
        return Err(FAILED);
    }
    let text = done.capture.text();
    Ok(if text.trim().is_empty() {
        "(no changes)".to_owned()
    } else {
        text
    })
}

#[cfg(test)]
mod identity_tests {
    use std::path::PathBuf;

    use super::*;

    const BEFORE: &[u8] = b"[core]\n\tbare = false\n";
    const AFTER: &[u8] = b"[core]\n\tbare = false\n[user]\n\tname = Ana\n";

    fn change(path: &str, kind: Kind, before: Option<&[u8]>, mode: (u32, u32)) -> Change {
        Change {
            path: PathBuf::from(path),
            kind,
            before: before.map(<[u8]>::to_vec),
            after: Some(AFTER.to_vec()),
            mode: (Some(mode.0), Some(mode.1)),
        }
    }

    // Spec S1: only a config whose text and mode are on record, changed in
    // its identity lines alone, is left out of the report.
    #[test]
    fn only_a_known_identity_change_of_a_config_is_left_out() {
        let same = (0o644, 0o644);
        assert!(is_identity_write(&change(
            ".git/config",
            Kind::Changed,
            Some(BEFORE),
            same
        )));
        // A new config holding only the identity.
        let mut added = change(".git/config", Kind::Added, None, same);
        added.after = Some(b"[user]\n\tname = Ana\n".to_vec());
        assert!(is_identity_write(&added));
        // A new config with anything else: still reported.
        assert!(!is_identity_write(&change(
            ".git/config",
            Kind::Added,
            None,
            same
        )));
        for kept in [
            // The mode changed.
            change(".git/config", Kind::Changed, Some(BEFORE), (0o644, 0o755)),
            // No text before: it cannot be compared.
            change(".git/config", Kind::Changed, None, same),
            // Not something the watcher could compare.
            change(".git/config", Kind::Unchecked, Some(BEFORE), same),
            change(".git/config", Kind::Removed, Some(BEFORE), same),
            // Not a config file.
            change(".git/hooks/pre-commit", Kind::Changed, Some(BEFORE), same),
            change(".git/config.worktree", Kind::Changed, Some(BEFORE), same),
        ] {
            assert!(!is_identity_write(&kept), "{kept:?}");
        }
        // Another key changed with the identity: still reported.
        let mut other = change(".git/config", Kind::Changed, Some(BEFORE), same);
        other.after = Some(b"[core]\n\tbare = true\n[user]\n\tname = Ana\n".to_vec());
        assert!(!is_identity_write(&other));
    }

    // Spec S1: a name written without its email is an error that says so;
    // nothing written, or an email that does not read back, is an error.
    #[test]
    fn the_result_says_what_was_written() {
        let (status, _, text) = identity_result(2, Some("a@b.c\n"), "Ana", "a@b.c");
        assert_eq!(status, ToolStatus::Ok);
        assert_eq!(
            text,
            "commit author set to Ana <a@b.c> in this repository's config"
        );
        let (status, summary, _) = identity_result(2, Some("x@y.z"), "Ana", "a@b.c");
        assert_eq!(
            (status, summary),
            (ToolStatus::Error, IDENTITY_NOT_CONFIRMED)
        );
        assert_eq!(
            identity_result(2, None, "Ana", "a@b.c").1,
            IDENTITY_NOT_CONFIRMED
        );
        let (status, _, text) = identity_result(1, None, "Ana", "a@b.c");
        assert_eq!(status, ToolStatus::Error);
        assert!(text.contains("user.name was set to Ana but user.email was not written"));
        let (status, _, text) = identity_result(0, None, "Ana", "a@b.c");
        assert_eq!(status, ToolStatus::Error);
        assert!(text.contains("nothing was written"));
    }
}
