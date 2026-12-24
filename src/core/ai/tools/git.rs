//! The git verbs as fixed argv templates, and the parse of their output.
//! Pure: it spawns nothing and reads no file. The runner in the runtime owns
//! the jail and the process; this module only decides the words.
//!
//! Only status, diff, log, add, commit, the repo-local identity write
//! (`config --local` of `user.name` and `user.email`) and the re-author of
//! HEAD (`commit --amend --reset-author`, with its `for-each-ref` check) exist,
//! and no verb takes a free-form argument list. Every call carries the same `-c` hardening, and the secret
//! file names are excluded by pathspec so a tracked `.env` is never printed.

use std::path::{Component, Path};

use super::paths::{SECRET_DIRS, SECRET_FILES, SECRET_PATTERNS, is_excluded_name};
use crate::core::ai::jail::CREDENTIAL_DIRS;
use crate::core::ai::sanitize::is_format;

mod branch;
mod identity;
mod parse;
mod reauthor;
pub mod remote;

pub use branch::{
    Current, FIXED_BASES, MAX_BRANCH_BYTES, Worktrees, base_branch_argv, branch_delete_argv,
    branch_tip_argv, check_branch, current_branch_argv, default_branch_argv, is_protected,
    lost_count_argv, parse_base, parse_count, parse_current, parse_worktrees, reason_line,
    worktrees_argv,
};
pub use identity::{identity_get_argv, identity_set_argvs, only_identity_changed};
use parse::tidy;
pub use parse::{Commit, Entry, Kind, Status, parse_log, parse_status, render_log, render_status};
pub use reauthor::{
    HEAD_SHOWN, Head, author_of, head_argv, parse_head, reauthor_argv, remote_contains_argv,
    staged_argv,
};

/// The most log entries a call returns, whatever the model asks for.
pub const MAX_LOG_COUNT: usize = 50;
/// The log entries returned when the model names no count.
pub const DEFAULT_LOG_COUNT: usize = 20;
/// The most status entries kept; the rest are counted.
pub const MAX_STATUS_ENTRIES: usize = 200;
/// The longest commit message, in bytes.
pub const MAX_MESSAGE_BYTES: usize = 4096;
/// Most paths one `add` takes.
pub const MAX_ADD_PATHS: usize = 64;
/// The longest commit name or email, in bytes.
pub const MAX_IDENTITY_BYTES: usize = 256;

/// The settings in front of every verb. They turn off the config keys that
/// run a program, the pager, prompts and the network.
const HARDENING: [&str; 8] = [
    "core.fsmonitor=false",
    "core.untrackedCache=false",
    "core.pager=cat",
    "diff.external=",
    "protocol.allow=never",
    "credential.helper=",
    "core.sshCommand=false",
    "gpg.program=false",
];

/// Why an argument was refused. Short and content-free: it goes to a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GitError {
    /// A path that is empty, absolute, escapes the root, names `.git` or a
    /// secret file, or holds a NUL.
    Path,
    /// `add` with no path, or with more than [`MAX_ADD_PATHS`].
    PathCount,
    /// An add path with a quote: the prompt quotes paths, so it would be
    /// ambiguous.
    Quote,
    /// A commit message that is empty, too long, or holds a control or bidi
    /// character.
    Message,
    /// A git dir that is not an absolute, clean path.
    GitDir,
    /// A commit name or email that is empty, long, or holds a control or bidi
    /// character.
    Identity,
    /// The repository has no commit name or no commit email at all.
    IdentityUnset,
    /// A branch name that is not a plain, valid one.
    Branch,
}

impl GitError {
    /// The text sent back to the model.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Path => "path not available",
            Self::PathCount => "give between 1 and 64 paths",
            Self::Quote => "a path with a quote cannot be shown clearly in the question",
            Self::Message => "invalid commit message",
            Self::GitDir => "invalid git dir",
            Self::Identity => "invalid commit identity",
            Self::IdentityUnset => "no commit identity",
            Self::Branch => {
                "not a plain branch name: use letters, digits and . _ - / only, not starting with - . or /"
            }
        }
    }
}

impl GitError {
    /// The text of a commit that cannot take the repo's identity: it says what
    /// to do, with the tool only when this turn holds it (`can_set`).
    pub fn for_commit(self, can_set: bool) -> &'static str {
        match (self, can_set) {
            (Self::Identity, true) => {
                "invalid commit identity: set a valid one with git_identity_set"
            }
            (Self::Identity, false) => {
                "invalid commit identity: ask the user to fix git user.name and user.email"
            }
            (Self::IdentityUnset, true) => {
                "no commit identity: set one with git_identity_set (name and email)"
            }
            (Self::IdentityUnset, false) => {
                "no commit identity: ask the user to set git user.name and user.email"
            }
            (other, _) => other.reason(),
        }
    }
}

/// Whether text is one clean line: no control and no format character.
fn clean_line(text: &str) -> bool {
    !text.chars().any(|c| c.is_control() || is_format(c))
}

/// The git dirs of the repository, resolved by the runtime preflight
/// (`rev-parse --absolute-git-dir` and `--git-common-dir`). Hooks are pinned
/// to the `hooks` folder of the COMMON dir: that is the repo's own
/// `.git/hooks`, which the write tools refuse to touch, so a hooks folder the
/// model could write (husky) never runs. In a linked worktree the git dir is
/// `.git/worktrees/<name>`, which holds no hooks; the common dir does.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct GitDir {
    git: String,
    common: String,
}

impl GitDir {
    /// Both are absolute paths with no control or format character and no
    /// `..`, other than `/`. They are equal outside a linked worktree.
    pub fn new(git_dir: &str, common_dir: &str) -> Result<Self, GitError> {
        let clean = |path: &str| {
            path.starts_with('/')
                && path.len() > 1
                && clean_line(path)
                && !path.split('/').any(|part| part == "..")
        };
        if clean(git_dir) && clean(common_dir) {
            Ok(Self {
                git: git_dir.trim_end_matches('/').to_owned(),
                common: common_dir.trim_end_matches('/').to_owned(),
            })
        } else {
            Err(GitError::GitDir)
        }
    }

    pub fn hooks(&self) -> String {
        format!("{}/hooks", self.common)
    }

    /// The repo's own config file (the common dir's), the one a pinned read
    /// names with `--file`.
    pub fn config_file(&self) -> String {
        format!("{}/config", self.common)
    }

    /// The common git dir, only ever used as a name (the store key).
    pub fn common(&self) -> &str {
        &self.common
    }
}

/// The commit author: the repo's effective identity, that is `git config
/// user.name` and `user.email` as the repo sees them (its `.git/config` with
/// the global config in scope). The runtime reads them in the preflight,
/// outside the jail, and passes them in; the config itself is never loaded
/// in the jail.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Identity {
    name: String,
    email: String,
}

impl Identity {
    /// The repo's own config: a name or an email that is not set at all is
    /// [`GitError::IdentityUnset`], one that is set and refused is
    /// [`GitError::Identity`].
    pub fn read(name: &str, email: &str) -> Result<Self, GitError> {
        if name.is_empty() || email.is_empty() {
            return Err(GitError::IdentityUnset);
        }
        Self::new(name, email)
    }

    /// Both must be non-empty, at most [`MAX_IDENTITY_BYTES`], one clean line;
    /// the email holds an `@` and no whitespace.
    pub fn new(name: &str, email: &str) -> Result<Self, GitError> {
        let fits =
            |text: &str| !text.is_empty() && text.len() <= MAX_IDENTITY_BYTES && clean_line(text);
        let ok = fits(name)
            && fits(email)
            && email.contains('@')
            && !email.chars().any(char::is_whitespace);
        if ok {
            Ok(Self {
                name: name.to_owned(),
                email: email.to_owned(),
            })
        } else {
            Err(GitError::Identity)
        }
    }
}

/// The notice for the commit review when the repo sets `core.hooksPath`
/// elsewhere than its own hooks folder, or `None` when there is nothing to
/// say. The runtime (G-b) reads the configured value.
pub fn hooks_notice(dir: &GitDir, configured: &str) -> Option<String> {
    let configured = configured.trim_end_matches('/');
    if configured.is_empty() || configured == dir.hooks() {
        return None;
    }
    Some(format!(
        "this repo sets core.hooksPath to {}; lazarobox runs only the repo hooks folder",
        tidy(configured)
    ))
}

/// The `-c` hardening, the hooks pin and the pager switch: the start of every argv.
fn base(dir: &GitDir) -> Vec<String> {
    let mut argv = vec!["-c".to_owned(), format!("core.hooksPath={}", dir.hooks())];
    for setting in HARDENING {
        argv.push("-c".to_owned());
        argv.push(setting.to_owned());
    }
    argv.push("--no-pager".to_owned());
    argv
}

/// The commit HEAD points at, read from this git dir only: with a broken
/// `HEAD`, discovery would go on to a repository further up.
pub fn pinned_head_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.push(format!("--git-dir={}", dir.git));
    argv.extend(["rev-parse", "--verify", "--quiet", "HEAD^{commit}"].map(str::to_owned));
    argv
}

/// The commit object `sha` as it is stored, from this git dir only. `None`
/// for anything that is not a full object id.
pub fn commit_object_argv(dir: &GitDir, sha: &str) -> Option<Vec<String>> {
    let hex = matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit());
    let mut argv = base(dir);
    argv.push(format!("--git-dir={}", dir.git));
    argv.extend(["cat-file", "commit", sha].map(str::to_owned));
    hex.then_some(argv)
}

/// What a commit object says about which commit it is.
pub struct CommitObject {
    pub tree: String,
    parent: Option<String>,
    message: String,
}

impl CommitObject {
    /// Whether this is the commit of `message` on top of `parent` (`None`: a
    /// first commit). The message is compared as git cleans it.
    pub fn is(&self, parent: Option<&str>, message: &str) -> bool {
        self.parent.as_deref() == parent && cleaned(&self.message) == cleaned(message)
    }
}

/// Parses what `cat-file commit` prints: header lines, a blank line, the
/// message.
pub fn parse_commit(raw: &str) -> Option<CommitObject> {
    let (head, message) = raw.split_once("\n\n")?;
    let field = |name: &str| head.lines().find_map(|line| line.strip_prefix(name));
    Some(CommitObject {
        tree: field("tree ")?.to_owned(),
        parent: field("parent ").map(str::to_owned),
        message: message.to_owned(),
    })
}

/// What `--cleanup=whitespace` keeps of a message: no white space at the end
/// of a line, no blank line at either end, one between paragraphs.
fn cleaned(message: &str) -> String {
    let mut lines: Vec<&str> = message.lines().map(str::trim_end).collect();
    lines.dedup_by(|a, b| a.is_empty() && b.is_empty());
    lines.join("\n").trim_matches('\n').to_owned()
}

/// The environment of a call, as pairs. `read` adds `GIT_OPTIONAL_LOCKS=0`.
pub fn env(read: bool) -> Vec<(&'static str, &'static str)> {
    let mut pairs = vec![
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_ATTR_NOSYSTEM", "1"),
        ("GIT_TERMINAL_PROMPT", "0"),
        ("GIT_EDITOR", "true"),
    ];
    if read {
        pairs.push(("GIT_OPTIONAL_LOCKS", "0"));
    }
    pairs
}

/// The `:(exclude,glob,icase)` pathspecs for the secret names: every
/// [`SECRET_FILES`] entry and [`SECRET_PATTERNS`] glob, `.env`, `.env.*` and
/// the temp files, plus every secret root itself (some are files, such as
/// `.clasprc.json`) and its contents, at any depth. `icase` follows the case-insensitive rule of the
/// path guard.
pub fn excludes() -> Vec<String> {
    let mut specs: Vec<String> = [".env", ".env.*", ".lbx-*.tmp"]
        .iter()
        .chain(SECRET_FILES)
        .chain(SECRET_PATTERNS)
        .map(|name| format!(":(exclude,glob,icase)**/{name}"))
        .collect();
    for dir in SECRET_DIRS.iter().chain(CREDENTIAL_DIRS) {
        specs.push(format!(":(exclude,glob,icase)**/{dir}"));
        specs.push(format!(":(exclude,glob,icase)**/{dir}/**"));
    }
    specs.sort();
    specs
}

/// Checks a path given to a verb: relative, below the root, outside `.git`
/// and not a secret name. Pure: the runtime still resolves it.
pub(crate) fn check(path: &str) -> Result<(), GitError> {
    if path.is_empty() || !clean_line(path) {
        return Err(GitError::Path);
    }
    let mut names = Vec::new();
    for part in Path::new(path).components() {
        match part {
            Component::Normal(name) => names.push(name.to_string_lossy()),
            Component::CurDir => {}
            _ => return Err(GitError::Path),
        }
    }
    if names.iter().any(|name| name.eq_ignore_ascii_case(".git")) || secret_names(&names) {
        return Err(GitError::Path);
    }
    Ok(())
}

/// Whether the names hold a secret file name or a secret folder (ASCII
/// case-insensitive, component by component, at any depth).
fn secret_names<S: AsRef<str>>(names: &[S]) -> bool {
    names.iter().any(|name| is_excluded_name(name.as_ref()))
        || SECRET_DIRS.iter().chain(CREDENTIAL_DIRS).any(|root| {
            let parts: Vec<&str> = root.split('/').collect();
            names.windows(parts.len()).any(|window| {
                window
                    .iter()
                    .zip(&parts)
                    .all(|(name, part)| part.eq_ignore_ascii_case(name.as_ref()))
            })
        })
}

/// Whether a path from git output names a secret.
fn secret_path(path: &str) -> bool {
    let names: Vec<&str> = path.split('/').collect();
    secret_names(&names)
}

/// The pathspec of one path: literal, so `:` and glob characters are inert.
fn literal(path: &str) -> String {
    format!(":(literal){path}")
}

/// `git status`: parsed by [`parse_status`].
pub fn status_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(
        [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--ignore-submodules=all",
            "--untracked-files=normal",
            "--renames",
            "--",
            ".",
        ]
        .map(str::to_owned),
    );
    argv.extend(excludes());
    argv
}

/// `git diff` of the working tree, or of the index when `staged`.
pub fn diff_argv(dir: &GitDir, staged: bool, path: Option<&str>) -> Result<Vec<String>, GitError> {
    let target = match path {
        Some(path) => {
            check(path)?;
            literal(path)
        }
        None => ".".to_owned(),
    };
    let mut argv = base(dir);
    argv.push("diff".to_owned());
    if staged {
        argv.push("--cached".to_owned());
    }
    argv.extend(
        [
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--no-color",
            "--",
        ]
        .map(str::to_owned),
    );
    argv.push(target);
    argv.extend(excludes());
    Ok(argv)
}

/// Clamps the requested log count to `1..=`[`MAX_LOG_COUNT`].
pub fn clamp_count(requested: Option<u64>) -> usize {
    match requested {
        None => DEFAULT_LOG_COUNT,
        Some(n) => usize::try_from(n)
            .unwrap_or(MAX_LOG_COUNT)
            .clamp(1, MAX_LOG_COUNT),
    }
}

/// `git log`: a fixed format, never a patch.
pub fn log_argv(
    dir: &GitDir,
    max_count: Option<u64>,
    path: Option<&str>,
) -> Result<Vec<String>, GitError> {
    let mut argv = base(dir);
    argv.extend([
        "log".to_owned(),
        "-n".to_owned(),
        clamp_count(max_count).to_string(),
        "--no-color".to_owned(),
        "--no-show-signature".to_owned(),
        "--format=%H%x1f%an%x1f%aI%x1f%s".to_owned(),
        "--".to_owned(),
    ]);
    if let Some(path) = path {
        check(path)?;
        argv.push(literal(path));
    }
    argv.extend(excludes());
    Ok(argv)
}

/// How many resolved paths one `git add` argv carries: keeps the argv far
/// below the platform limit (macOS is the tightest) for a big folder.
pub const ADD_CHUNK: usize = 200;

/// The listing that decides what an add stages: the modified, deleted and new
/// (not ignored) files under the paths, secrets excluded, NUL separated. Git's
/// own `add` pathspec drops a new file in a folder as soon as an exclude does
/// not cover that folder, so the add itself gets only the files this lists.
pub fn add_list_argv(dir: &GitDir, paths: &[&str]) -> Result<Vec<String>, GitError> {
    check_add(paths)?;
    let mut argv = base(dir);
    argv.extend(
        [
            "ls-files",
            "-z",
            "--modified",
            "--deleted",
            "--others",
            "--exclude-standard",
            "--",
        ]
        .map(str::to_owned),
    );
    argv.extend(paths.iter().map(|path| literal(path)));
    argv.extend(excludes());
    Ok(argv)
}

/// The files of an [`add_list_argv`] listing: sorted, without repeats (a
/// deleted file is also modified) and without a secret name, as a second guard
/// behind the excludes. `Err` holds the first name that is not valid UTF-8,
/// escaped: it could not be passed back to git.
pub fn parse_add_list(raw: &[u8]) -> Result<Vec<String>, String> {
    let mut names = std::collections::BTreeSet::new();
    for name in raw.split(|byte| *byte == 0).filter(|name| !name.is_empty()) {
        let name = std::str::from_utf8(name).map_err(|_| name.escape_ascii().to_string())?;
        if !secret_path(name) {
            names.insert(name.to_owned());
        }
    }
    Ok(names.into_iter().collect())
}

/// A fingerprint of an add's file list: the ask carries it, so the run can
/// tell that the files are the ones the user approved.
pub fn add_digest(files: &[String]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    files.hash(&mut hasher);
    hasher.finish()
}

/// The names of the `-z` listing of [`index_names_argv`] that look like
/// secrets and were not already in `before`: what an add just staged against
/// its own rules. A secret staged before the add stays the user's.
pub fn leaked_secrets(before: &str, after: &str) -> Vec<String> {
    let known: std::collections::BTreeSet<&str> = before.split('\0').collect();
    after
        .split('\0')
        .filter(|name| !name.is_empty() && !known.contains(name) && secret_path(name))
        .map(str::to_owned)
        .collect()
}

/// `git reset` of literal paths: takes them out of the index again.
pub fn unstage_argv(dir: &GitDir, files: &[String]) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(["reset", "-q", "--"].map(str::to_owned));
    argv.extend(files.iter().map(|file| literal(file)));
    argv
}

/// The `git add` runs for resolved files, [`ADD_CHUNK`] literal paths each and
/// no exclude (the list already left the secrets out).
pub fn add_argvs(dir: &GitDir, files: &[String]) -> Vec<Vec<String>> {
    files
        .chunks(ADD_CHUNK)
        .map(|chunk| {
            let mut argv = base(dir);
            argv.extend(["add", "--"].map(str::to_owned));
            argv.extend(chunk.iter().map(|file| literal(file)));
            argv
        })
        .collect()
}

/// A dry run of `add` over the plain paths, used only when the listing is
/// empty: git then says why in its own words (an ignored path, a lock).
pub fn add_why_argv(dir: &GitDir, paths: &[&str]) -> Result<Vec<String>, GitError> {
    check_add(paths)?;
    let mut argv = base(dir);
    argv.extend(["add", "--dry-run", "--"].map(str::to_owned));
    argv.extend(paths.iter().map(|path| literal(path)));
    Ok(argv)
}

/// Whether the paths of an add are allowed: between 1 and
/// [`MAX_ADD_PATHS`], each one inside the root, with no quote (the prompt
/// quotes paths) and not a secret or `.git`.
pub fn check_add(paths: &[&str]) -> Result<(), GitError> {
    if paths.is_empty() || paths.len() > MAX_ADD_PATHS {
        return Err(GitError::PathCount);
    }
    paths.iter().try_for_each(|path| {
        if path.contains('\'') {
            return Err(GitError::Quote);
        }
        check(path)
    })
}

/// The names the index would commit, NUL separated, with no secret exclude
/// and no rename pairing: a renamed secret shows under both names.
pub fn index_names_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(
        [
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=none",
            "--",
            ".",
        ]
        .map(str::to_owned),
    );
    argv
}

/// Whether the `-z` listing of [`index_names_argv`] holds a secret name or a
/// path inside a secret folder: the commit is then refused, so the review
/// (which cannot show a secret) stays the whole truth.
pub fn staged_has_secret(listing: &str) -> bool {
    listing
        .split('\0')
        .filter(|name| !name.is_empty())
        .any(secret_path)
}

/// The diff the commit review shows: the whole index against `HEAD`, with
/// nothing left out (no secret exclude, because [`staged_has_secret`] has
/// refused a secret already; `--ignore-submodules=none` beats a `.gitmodules`
/// `ignore = all`, and `--text` beats a `-diff` attribute, so neither hides a
/// change the commit records).
pub fn review_diff_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(
        [
            "diff",
            "--cached",
            "--no-ext-diff",
            "--no-textconv",
            "--text",
            "--ignore-submodules=none",
            "--no-color",
            "--",
            ".",
        ]
        .map(str::to_owned),
    );
    argv
}

/// Whether a commit message is allowed: not empty, bounded, and free of
/// control (a newline and a tab excepted) and bidi characters.
pub fn check_message(message: &str) -> Result<(), GitError> {
    let bad = message.trim().is_empty()
        || message.len() > MAX_MESSAGE_BYTES
        || message
            .chars()
            .any(|c| (c.is_control() && c != '\n' && c != '\t') || is_format(c));
    if bad { Err(GitError::Message) } else { Ok(()) }
}

/// `git commit` with signing off. No hook is skipped: they run in the jail.
pub fn commit_argv(dir: &GitDir, who: &Identity, message: &str) -> Result<Vec<String>, GitError> {
    check_message(message)?;
    let mut argv = base(dir);
    for setting in [
        "commit.gpgsign=false".to_owned(),
        format!("user.name={}", who.name),
        format!("user.email={}", who.email),
    ] {
        argv.push("-c".to_owned());
        argv.push(setting);
    }
    argv.extend(["commit", "--cleanup=whitespace", "-m"].map(str::to_owned));
    argv.push(message.to_owned());
    Ok(argv)
}

/// The hooks a commit can run, in the order git runs them.
pub const COMMIT_HOOKS: [&str; 6] = [
    "pre-commit",
    "prepare-commit-msg",
    "commit-msg",
    "post-commit",
    "reference-transaction",
    "post-index-change",
];

/// Said when the commit made is not the one the user reviewed.
pub const DRIFT: &str = "the commit differs from the reviewed changes";

/// The most differing paths a [`drift_notice`] names.
const DRIFT_SHOWN: usize = 10;

/// The most characters of one path a [`drift_notice`] shows.
const DRIFT_PATH: usize = 120;

/// Said when a commit failed but its hooks changed the index.
pub const INDEX_CHANGED: &str = "the index was changed during the failed commit";

/// What a failed commit that changed the index says; nothing was undone.
pub fn index_notice(secret: bool) -> String {
    let mut text = format!("{INDEX_CHANGED}; nothing was undone");
    if secret {
        text.push_str("; a secret path is now staged");
    }
    text.push_str(
        ". The user can check it with `git status` and unstage with `git restore --staged`.",
    );
    text
}

/// The tree of the index, written to the object store: what the user's
/// review stands for, recorded before the commit runs its hooks.
pub fn write_tree_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.push("write-tree".to_owned());
    argv
}

/// The tree of the commit just made.
pub fn head_tree_argv(dir: &GitDir) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(["rev-parse", "HEAD^{tree}"].map(str::to_owned));
    argv
}

/// The paths where two trees differ, NUL separated, nothing left out. `None`
/// unless both are object names (never an option).
pub fn tree_diff_argv(dir: &GitDir, before: &str, after: &str) -> Option<Vec<String>> {
    let name = |t: &str| (40..=64).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_hexdigit());
    if !(name(before) && name(after)) {
        return None;
    }
    let mut argv = base(dir);
    argv.extend(
        [
            "diff-tree",
            "-r",
            "--name-only",
            "-z",
            "--no-renames",
            "--ignore-submodules=none",
            before,
            after,
        ]
        .map(str::to_owned),
    );
    Some(argv)
}

/// What a commit that differs from the reviewed one tells the model and the
/// user, from the `-z` listing of [`tree_diff_argv`], and whether a secret
/// path was committed. Names are one clean line and a secret name is masked.
/// The commit is never undone: the way back is only suggested.
#[cfg(test)]
pub fn drift_notice(listing: &str) -> (String, bool) {
    drift_notice_for(listing, false, true)
}

/// `drift_notice` for a commit or, with `amend`, for the re-author of HEAD,
/// whose way back is the HEAD before it (`HEAD@{1}`), not its parent. Without
/// `proven`, HEAD is not shown to be the approved commit.
pub fn drift_notice_for(listing: &str, amend: bool, proven: bool) -> (String, bool) {
    let names: Vec<&str> = listing.split('\0').filter(|n| !n.is_empty()).collect();
    let secret = names.iter().any(|n| secret_path(n));
    let shown: Vec<String> = names
        .iter()
        .take(DRIFT_SHOWN)
        .map(|n| {
            if secret_path(n) {
                "<secret path>".to_owned()
            } else {
                let name = tidy(n);
                if name.chars().count() > DRIFT_PATH {
                    let cut: String = name.chars().take(DRIFT_PATH).collect();
                    format!("{cut}…")
                } else {
                    name
                }
            }
        })
        .collect();
    let more = names.len().saturating_sub(DRIFT_SHOWN);
    let head = if proven {
        DRIFT
    } else {
        "the commit at HEAD differs from the reviewed changes"
    };
    let mut text = format!("{head}: {}", shown.join(", "));
    if more > 0 {
        text.push_str(&format!(" and {more} more"));
    }
    if !proven {
        // No way back is offered: it could drop someone else's work.
        if secret {
            text.push_str("; a secret path is in it");
        }
        text.push('.');
        return (text, secret);
    }
    text.push_str(". The commit WAS made and nothing was undone");
    if secret {
        text.push_str("; a secret path was committed");
    }
    text.push_str(if amend {
        ". To take it back the user can run `git reset --soft HEAD@{1}` \
         (HEAD before the re-author)."
    } else {
        ". To take it back the user can run `git reset --soft HEAD~1` \
         (for a first commit, `git update-ref -d HEAD`)."
    });
    (text, secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    // The facts that show a commit is the approved one.
    #[test]
    fn a_commit_object_gives_its_tree_first_parent_and_message() {
        let raw = "tree t1\nparent p1\nparent p2\nauthor A <a@b> 1 +0000\ngpgsig -----\n \n x\n\nfeat: two\n\nbody\n";
        let commit = parse_commit(raw).unwrap();
        assert_eq!(commit.tree, "t1");
        assert!(commit.is(Some("p1"), "feat: two\n\nbody"));
        // Git's `--cleanup=whitespace` is not a change of message.
        assert!(commit.is(Some("p1"), "\n\nfeat: two  \n\n\n\nbody\t\n\n"));
        for (parent, message) in [
            (Some("p2"), "feat: two\n\nbody"),
            (None, "feat: two\n\nbody"),
            (Some("p1"), "feat: two"),
            (Some("p1"), "  feat: two\n\nbody"),
            (Some("p1"), "X-1: feat: two\n\nbody"),
        ] {
            assert!(!commit.is(parent, message), "{parent:?} {message:?}");
        }
        let root = parse_commit("tree t2\nauthor A <a@b> 1 +0000\n\nfirst\n").unwrap();
        assert!(root.is(None, "first"));
        assert!(parse_commit("junk").is_none());
    }

    fn gd() -> GitDir {
        GitDir::new("/home/u/repo/.git", "/home/u/repo/.git").unwrap()
    }

    fn who() -> Identity {
        Identity::new("Ana Pérez", "ana@example.com").unwrap()
    }

    fn has(argv: &[String], word: &str) -> bool {
        argv.iter().any(|a| a == word)
    }

    fn pair(argv: &[String], key: &str) -> bool {
        argv.windows(2).any(|w| w[0] == "-c" && w[1] == key)
    }

    // Spec (git-tools, commit): the index is checked for secret paths, not
    // only the add arguments; a rename counts under both of its names.
    #[test]
    fn a_staged_secret_path_is_found_in_the_index_listing() {
        assert!(staged_has_secret(".env\0a.rs\0"));
        assert!(staged_has_secret("a.rs\0config/.ENV.local\0"));
        assert!(staged_has_secret("a.rs\0.ssh/id_rsa\0"));
        assert!(!staged_has_secret("a.rs\0src/env.rs\0"));
        assert!(!staged_has_secret(""));
        let argv = index_names_argv(&gd());
        for word in ["--cached", "--name-only", "-z", "--no-renames"] {
            assert!(has(&argv, word), "{word}");
        }
        // No exclude: the listing must show the secret it looks for.
        assert!(!argv.iter().any(|a| a.starts_with(":(exclude")), "{argv:?}");
    }

    // The review argv hardening: no external program, no textconv, no color.
    // What it must not hide is proved on a real repo (host git tests).
    #[test]
    fn the_commit_diff_has_no_program_and_every_verb_has_the_hardening() {
        let argv = review_diff_argv(&gd());
        for word in ["--cached", "--no-ext-diff", "--no-textconv", "--no-color"] {
            assert!(has(&argv, word), "{word}");
        }
        assert!(!argv.iter().any(|a| a.starts_with(":(exclude")), "{argv:?}");
        for setting in HARDENING {
            assert!(pair(&argv, setting), "{setting}");
        }
    }

    // A HEAD that is not shown to be the approved commit is not called ours.
    #[test]
    fn a_difference_at_an_unproven_head_names_the_head_and_offers_no_reset() {
        let (text, secret) = drift_notice_for("a.rs\0.env\0", false, false);
        assert!(secret);
        let head = "the commit at HEAD differs from the reviewed changes: a.rs, <secret path>";
        assert_eq!(text, format!("{head}; a secret path is in it."));
    }

    // User decision 2026-10-28: a commit that differs from the reviewed one is
    // reported, never undone. Secret names are masked, names are one clean
    // line, and the way back is suggested for a root commit too.
    #[test]
    fn a_drift_notice_lists_clean_names_masks_secrets_and_suggests_the_way_back() {
        let (text, secret) = drift_notice("b.rs\0x\u{1b}y.rs\0");
        assert!(!secret);
        assert!(text.starts_with(DRIFT), "{text}");
        assert!(text.contains("b.rs") && text.contains("x?y.rs"), "{text}");
        assert!(text.contains("git reset --soft HEAD~1"), "{text}");
        assert!(text.contains("git update-ref -d HEAD"), "{text}");
        assert!(!text.contains("secret path"), "{text}");

        let (text, secret) = drift_notice("b.rs\0config/.env\0.ssh/id_rsa\0");
        assert!(secret);
        assert!(text.contains("a secret path was committed"), "{text}");
        assert!(!text.contains(".env") && !text.contains("id_rsa"), "{text}");
        assert!(text.contains("b.rs"), "{text}");

        let many: String = (0..15).map(|n| format!("f{n}.rs\0")).collect();
        let (text, _) = drift_notice(&many);
        assert!(text.contains("f9.rs") && !text.contains("f10.rs"), "{text}");
        assert!(text.contains("and 5 more"), "{text}");
    }

    #[test]
    fn a_long_drift_path_is_cut() {
        let long = format!("{}\0", "a".repeat(500));
        let (text, _) = drift_notice(&long);
        assert!(text.len() < 400, "{text}");
        assert!(text.contains('…'), "{text}");
    }

    #[test]
    fn the_tree_checks_take_only_object_names() {
        let tree = "a".repeat(40);
        let diff = tree_diff_argv(&gd(), &tree, &tree).unwrap();
        for word in [
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--ignore-submodules=none",
        ] {
            assert!(has(&diff, word), "{word}");
        }
        assert!(tree_diff_argv(&gd(), "--output=x", &tree).is_none());
        assert!(tree_diff_argv(&gd(), &tree, "HEAD").is_none());
        assert!(has(&write_tree_argv(&gd()), "write-tree"));
        assert!(has(&head_tree_argv(&gd()), "HEAD^{tree}"));
    }

    /// The one-chunk `add` argv of a single file.
    fn add_one() -> Vec<String> {
        add_argvs(&gd(), &["a.rs".to_owned()])[0].clone()
    }

    #[test]
    fn the_add_why_is_a_dry_run_of_the_plain_paths() {
        let why = add_why_argv(&gd(), &["src", "a.rs"]).unwrap();
        let sep = why.iter().position(|a| a == "--").unwrap();
        assert_eq!(why[sep - 2..sep], ["add", "--dry-run"]);
        assert_eq!(why[sep + 1..], [":(literal)src", ":(literal)a.rs"]);
        assert_eq!(add_why_argv(&gd(), &[".env"]), Err(GitError::Path));
    }

    #[test]
    fn the_add_runs_are_chunked_literal_and_carry_no_exclude() {
        let files: Vec<String> = (0..ADD_CHUNK + 1).map(|n| format!("d/-f{n}")).collect();
        let runs = add_argvs(&gd(), &files);
        assert_eq!(runs.len(), 2);
        assert_eq!(
            runs[1][runs[1].len() - 1],
            format!(":(literal)d/-f{ADD_CHUNK}")
        );
        assert!(runs.iter().flatten().all(|a| !a.starts_with(":(exclude")));
        assert!(add_argvs(&gd(), &[]).is_empty());
    }

    #[test]
    fn the_add_list_is_sorted_deduplicated_and_secret_free() {
        let raw = b"b.rs\0a.rs\0b.rs\0src/.env\0.ENV\0";
        assert_eq!(parse_add_list(raw).unwrap(), ["a.rs", "b.rs"]);
        assert_eq!(parse_add_list(b"").unwrap(), Vec::<String>::new());
        assert_eq!(
            parse_add_list(b"ok\0bad-\xff.rs\0"),
            Err("bad-\\xff.rs".to_owned())
        );
    }

    #[test]
    fn the_digest_follows_the_list() {
        let (a, b) = (["a".to_owned()], ["a".to_owned(), "b".to_owned()]);
        assert_eq!(add_digest(&a), add_digest(&a));
        assert_ne!(add_digest(&a), add_digest(&b));
    }

    #[test]
    fn only_a_secret_staged_by_the_add_is_a_leak() {
        let before = "keep/.env\0a.rs\0";
        let after = "keep/.env\0a.rs\0t/.env\0t/x.py\0";
        assert_eq!(leaked_secrets(before, after), ["t/.env"]);
        assert!(leaked_secrets(after, after).is_empty());
        let un = unstage_argv(&gd(), &["t/.env".to_owned()]);
        assert_eq!(
            un[un.len() - 4..],
            ["reset", "-q", "--", ":(literal)t/.env"]
        );
    }

    #[test]
    fn every_verb_carries_the_hardening() {
        let all = [
            status_argv(&gd()),
            diff_argv(&gd(), false, None).unwrap(),
            log_argv(&gd(), None, None).unwrap(),
            add_one(),
            commit_argv(&gd(), &who(), "msg").unwrap(),
            identity_set_argvs(&gd(), &who())[0].clone(),
            identity_set_argvs(&gd(), &who())[1].clone(),
            identity_get_argv(&gd()),
            reauthor_argv(&gd(), &who()),
            head_argv(&gd()),
            staged_argv(&gd()),
            remote_contains_argv(&gd(), &"a".repeat(40)).unwrap(),
        ];
        for argv in &all {
            for setting in HARDENING {
                assert!(pair(argv, setting), "{setting} missing in {argv:?}");
            }
            assert!(has(argv, "--no-pager"));
            let verb = argv.iter().position(|a| a == "--no-pager").unwrap();
            assert!(argv[verb + 1..].iter().any(|a| !a.starts_with('-')));
        }
    }

    #[test]
    fn status_template() {
        let argv = status_argv(&gd());
        let at = argv.iter().position(|a| a == "status").unwrap();
        assert_eq!(
            argv[at..at + 9],
            [
                "status",
                "--porcelain=v2",
                "-z",
                "--branch",
                "--ignore-submodules=all",
                "--untracked-files=normal",
                "--renames",
                "--",
                "."
            ]
        );
        assert!(argv.iter().any(|a| a == ":(exclude,glob,icase)**/.env"));
    }

    #[test]
    fn excludes_cover_every_secret_name() {
        let specs = excludes();
        for name in SECRET_FILES {
            assert!(specs.contains(&format!(":(exclude,glob,icase)**/{name}")));
        }
        for pattern in SECRET_PATTERNS {
            assert!(specs.contains(&format!(":(exclude,glob,icase)**/{pattern}")));
        }
        assert!(specs.contains(&":(exclude,glob,icase)**/*.pem".to_owned()));
        assert!(specs.contains(&":(exclude,glob,icase)**/.env.*".to_owned()));
        assert!(specs.iter().all(|s| s.starts_with(":(exclude,glob")));
    }

    #[test]
    fn diff_templates() {
        let wt = diff_argv(&gd(), false, None).unwrap();
        assert!(!has(&wt, "--cached"));
        assert!(has(&wt, "--no-ext-diff") && has(&wt, "--no-textconv") && has(&wt, "--no-color"));
        let sep = wt.iter().position(|a| a == "--").unwrap();
        assert_eq!(wt[sep + 1], ".");
        assert!(wt[sep + 2..].iter().all(|a| a.starts_with(":(exclude")));

        let staged = diff_argv(&gd(), true, Some("src/a.rs")).unwrap();
        assert!(has(&staged, "--cached"));
        assert!(has(&staged, ":(literal)src/a.rs"));
    }

    #[test]
    fn log_template_and_clamp() {
        let argv = log_argv(&gd(), Some(500), None).unwrap();
        let n = argv.iter().position(|a| a == "-n").unwrap();
        assert_eq!(argv[n + 1], "50");
        assert!(has(&argv, "--format=%H%x1f%an%x1f%aI%x1f%s"));
        assert!(!argv.iter().any(|a| a == "-p" || a == "--patch"));
        assert_eq!(clamp_count(None), 20);
        assert_eq!(clamp_count(Some(0)), 1);
        assert_eq!(clamp_count(Some(7)), 7);
        assert_eq!(clamp_count(Some(u64::MAX)), 50);
    }

    #[test]
    fn log_path_is_literal_and_excluded() {
        let argv = log_argv(&gd(), Some(3), Some("src")).unwrap();
        assert!(has(&argv, ":(literal)src"));
        assert!(has(&argv, ":(exclude,glob,icase)**/.env"));
    }

    #[test]
    fn the_add_list_is_literal_and_refuses_secrets() {
        let argv = add_list_argv(&gd(), &["a.rs", ":(top)x", "*.rs"]).unwrap();
        let sep = argv.iter().position(|a| a == "--").unwrap();
        assert_eq!(argv[sep - 1], "--exclude-standard");
        assert_eq!(
            argv[sep + 1..sep + 4],
            [":(literal)a.rs", ":(literal):(top)x", ":(literal)*.rs"]
        );
        for bad in [
            ".env",
            "sub/.env.local",
            ".git/config",
            "a/.NPMRC",
            "",
            "/etc/x",
            "../x",
            "a\0b",
        ] {
            assert_eq!(
                add_list_argv(&gd(), &["ok", bad]),
                Err(GitError::Path),
                "{bad:?}"
            );
        }
        assert_eq!(add_list_argv(&gd(), &[]), Err(GitError::PathCount));
        let many = vec!["a"; MAX_ADD_PATHS + 1];
        assert_eq!(add_list_argv(&gd(), &many), Err(GitError::PathCount));
    }

    #[test]
    fn commit_disables_signing() {
        let argv = commit_argv(&gd(), &who(), "fix: a\n\nbody\twith tab").unwrap();
        assert!(pair(&argv, "commit.gpgsign=false"));
        let at = argv.iter().position(|a| a == "commit").unwrap();
        assert_eq!(argv[at + 1], "--cleanup=whitespace");
        assert_eq!(argv[at + 2], "-m");
        assert_eq!(argv[at + 3], "fix: a\n\nbody\twith tab");
        assert_eq!(argv.len(), at + 4);
        assert!(!has(&argv, "--no-verify"));
    }

    #[test]
    fn commit_message_rules() {
        for bad in ["", "  \n", "a\u{1b}[31m", "a\u{202e}b", "a\0b", "a\rb"] {
            assert_eq!(
                commit_argv(&gd(), &who(), bad),
                Err(GitError::Message),
                "{bad:?}"
            );
        }
        assert!(commit_argv(&gd(), &who(), &"x".repeat(MAX_MESSAGE_BYTES)).is_ok());
        assert!(commit_argv(&gd(), &who(), &"x".repeat(MAX_MESSAGE_BYTES + 1)).is_err());
        assert!(commit_argv(&gd(), &who(), "-leading dash").is_ok());
    }

    #[test]
    fn env_for_read_and_write() {
        assert!(env(true).contains(&("GIT_OPTIONAL_LOCKS", "0")));
        assert!(!env(false).iter().any(|(k, _)| *k == "GIT_OPTIONAL_LOCKS"));
        for pair in [
            ("GIT_CONFIG_NOSYSTEM", "1"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("GIT_EDITOR", "true"),
        ] {
            assert!(env(false).contains(&pair));
        }
    }

    #[test]
    fn no_other_verb_exists() {
        let verbs = [
            status_argv(&gd()),
            diff_argv(&gd(), true, None).unwrap(),
            log_argv(&gd(), None, None).unwrap(),
            add_one(),
            commit_argv(&gd(), &who(), "m").unwrap(),
            identity_set_argvs(&gd(), &who())[0].clone(),
            identity_get_argv(&gd()),
            reauthor_argv(&gd(), &who()),
            remote_contains_argv(&gd(), &"a".repeat(40)).unwrap(),
        ]
        .map(|argv| {
            let at = argv.iter().position(|a| a == "--no-pager").unwrap();
            let mut verb = at + 1;
            while argv[verb] == "-c" {
                verb += 2;
            }
            argv[verb].clone()
        });
        assert_eq!(
            verbs,
            [
                "status",
                "diff",
                "log",
                "add",
                "commit",
                "config",
                "config",
                "commit",
                "for-each-ref"
            ]
        );
    }

    #[test]
    fn status_parses_porcelain_v2() {
        let raw = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 aaa bbb src/a b.rs\0\
1 A. N... 000000 100644 100644 000 ccc new.rs\0\
2 R. N... 100644 100644 100644 aaa bbb R100 moved.rs\0old.rs\0\
u UU N... 1 2 3 4 aaa bbb ccc conflict.rs\0\
? untracked.txt\0\
! ignored.log\0";
        let s = parse_status(raw);
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 1));
        let got: Vec<_> = s
            .entries
            .iter()
            .map(|e| (e.kind, e.xy.as_str(), e.path.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Kind::Changed, ".M", "src/a b.rs"),
                (Kind::Changed, "A.", "new.rs"),
                (Kind::Renamed, "R.", "moved.rs"),
                (Kind::Unmerged, "UU", "conflict.rs"),
                (Kind::Untracked, "??", "untracked.txt"),
            ]
        );
        assert_eq!(s.entries[2].from.as_deref(), Some("old.rs"));
    }

    #[test]
    fn status_edge_cases() {
        assert_eq!(parse_status(""), Status::default());
        let s = parse_status("# branch.head (detached)\0garbage\x001 short\0");
        assert_eq!(s.branch.as_deref(), Some("(detached)"));
        assert!(s.entries.is_empty() && s.upstream.is_none());
        assert!(render_status(&s).ends_with("clean"));
    }

    #[test]
    fn status_is_bounded() {
        let raw: String = (0..MAX_STATUS_ENTRIES + 5)
            .map(|i| format!("? f{i}\0"))
            .collect();
        let s = parse_status(&raw);
        assert_eq!(s.entries.len(), MAX_STATUS_ENTRIES);
        assert_eq!(s.omitted, 5);
        assert!(render_status(&s).ends_with("[5 more entries not listed]"));
    }

    #[test]
    fn status_render() {
        let s = parse_status("# branch.head main\0? a\x002 R. N... 1 1 1 a b R100 n\0o\0");
        assert_eq!(render_status(&s), "branch main\n?? a\nR. n <- o");
    }

    #[test]
    fn log_parses_and_bounds() {
        let line = |i: usize| {
            format!(
                "{:040}\u{1f}Ana\u{1f}2026-01-01T00:00:00+00:00\u{1f}msg {i}\n",
                i
            )
        };
        let raw: String = (0..80).map(line).collect();
        let commits = parse_log(&raw);
        assert_eq!(commits.len(), MAX_LOG_COUNT);
        assert_eq!(commits[1].author, "Ana");
        assert_eq!(commits[1].subject, "msg 1");
        assert_eq!(commits[1].hash.len(), 40);
    }

    #[test]
    fn log_keeps_unit_separator_in_subject_and_skips_bad_lines() {
        let (h1, h2) = ("a".repeat(40), "B".repeat(64));
        let d = "2026-01-01T00:00:00+00:00";
        let raw = format!(
            "{h1}\u{1f}a\u{1f}{d}\u{1f}one\u{1f}two\nbroken line\n\n{h2}\u{1f}a\u{1f}{d}\u{1f}s\n"
        );
        let commits = parse_log(&raw);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "one\u{1f}two");
        assert_eq!(parse_log(""), []);
        assert_eq!(render_log(&[]), "no commits");
    }

    #[test]
    fn log_render() {
        let commits = parse_log(&format!(
            "{:040}\u{1f}Ana\u{1f}2026-01-01T00:00:00+00:00\u{1f}hi\n",
            1
        ));
        assert_eq!(
            render_log(&commits),
            "000000000000 2026-01-01T00:00:00+00:00 Ana hi"
        );
    }

    #[test]
    fn the_add_list_appends_the_secret_excludes_after_the_paths() {
        let argv = add_list_argv(&gd(), &["."]).unwrap();
        let ex = excludes();
        assert_eq!(argv[argv.len() - ex.len()..], ex[..]);
        assert_eq!(argv[argv.len() - ex.len() - 1], ":(literal).");
    }

    /// Runs git in `dir` with the argv of a verb; `None` when git is missing.
    fn git(dir: &std::path::Path, argv: &[String]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args(argv)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// What `git_add` does to `paths`: list, filter, then add the files.
    fn stage(dir: &std::path::Path, paths: &[&str]) {
        let raw = git(dir, &add_list_argv(&gd(), paths).unwrap()).unwrap();
        for argv in add_argvs(&gd(), &parse_add_list(raw.as_bytes()).unwrap()) {
            git(dir, &argv);
        }
    }

    #[test]
    fn the_unstage_argv_takes_a_staged_secret_out_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        if git(dir.path(), &args(&["init", "-q"])).is_none() {
            return;
        }
        for file in ["t/.env", "t/x.py"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        git(dir.path(), &args(&["add", "-f", "t"]));
        let names = argv_names(dir.path());
        assert_eq!(leaked_secrets("", &names), ["t/.env"]);
        git(dir.path(), &unstage_argv(&gd(), &["t/.env".to_owned()]));
        assert_eq!(argv_names(dir.path()), "t/x.py\0");
    }

    /// The `-z` names of the index, as the host reads them.
    fn argv_names(dir: &std::path::Path) -> String {
        git(dir, &index_names_argv(&gd())).unwrap()
    }

    #[test]
    fn add_of_a_folder_stages_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        if git(dir.path(), &args(&["init", "-q"])).is_none() {
            return;
        }
        for file in [
            "ok.txt",
            ".env",
            "src/.ENV.local",
            "n/.env.prod",
            "x/.aws/creds",
            "y/.config/gh/hosts.yml",
            "z/.npmrc",
            "src/keep.rs",
            ".clasprc.json",
            "w/.google_workspace_mcp/credentials/u.json",
            "v/.config/mcp-gsc/token.json",
            "u/.config/lazarobox/secrets.toml",
        ] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        stage(dir.path(), &["."]);
        let staged = git(dir.path(), &args(&["diff", "--cached", "--name-only"])).unwrap();
        let mut names: Vec<_> = staged.lines().collect();
        names.sort();
        assert_eq!(names, ["ok.txt", "src/keep.rs"]);
        stage(dir.path(), &["src"]);
        let staged = git(dir.path(), &args(&["diff", "--cached", "--name-only"])).unwrap();
        assert!(!staged.contains(".ENV"));
    }

    #[test]
    fn extra_flags_and_environment() {
        let log = log_argv(&gd(), None, None).unwrap();
        assert!(has(&log, "--no-show-signature"));
        let sep = log
            .iter()
            .position(|a| a == "--")
            .expect("log always has --");
        assert_eq!(sep, log.len() - excludes().len() - 1);
        assert!(log[sep + 1..].iter().all(|a| a.starts_with(":(exclude")));
        assert!(has(
            &diff_argv(&gd(), false, None).unwrap(),
            "--ignore-submodules=all"
        ));
        assert!(has(
            &commit_argv(&gd(), &who(), "m").unwrap(),
            "--cleanup=whitespace"
        ));
        assert!(pair(
            &commit_argv(&gd(), &who(), "m").unwrap(),
            "gpg.program=false"
        ));
        for p in [
            ("GIT_ATTR_NOSYSTEM", "1"),
            ("GIT_CONFIG_SYSTEM", "/dev/null"),
        ] {
            assert!(env(true).contains(&p) && env(false).contains(&p));
        }
        assert!(env(false).contains(&("GIT_CONFIG_GLOBAL", "/dev/null")));
    }

    #[test]
    fn rendering_cannot_forge_lines_or_hide_text() {
        let raw = "# branch.head ma\x1b[31min\0? a\nb\u{202e}c\0\
2 R. N... 1 1 1 a b R100 new\rname\0old\nforged\0";
        let out = render_status(&parse_status(raw));
        assert_eq!(out.lines().count(), 3, "{out:?}");
        assert!(!out.contains(['\r', '\x1b', '\u{202e}']));
        let commits = parse_log(&format!(
            "{:040}\u{1f}An\na\u{1f}2026-01-01T00:00:00Z\u{1f}sub\x1b[2Jject\u{202e}\n",
            1
        ));
        let out = render_log(&commits);
        assert_eq!(out.lines().count(), 1);
        assert!(!out.contains(['\x1b', '\u{202e}']));
    }

    #[test]
    fn a_hostile_orig_path_cannot_forge_an_entry() {
        let raw = "2 short\x001 .M N... 1 1 1 a b forged.rs\0? real\0";
        let s = parse_status(raw);
        let paths: Vec<_> = s.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["real"]);
    }

    #[test]
    fn status_drops_secret_names_old_and_new() {
        let raw = "1 .M N... 1 1 1 a b .env\0\
2 R. N... 1 1 1 a b R100 ok.rs\0.env\0\
2 R. N... 1 1 1 a b R100 .npmrc\0old.rs\0\
? sub/.ENV.local\0? x/.aws/c\0? fine\0";
        let s = parse_status(raw);
        let paths: Vec<_> = s.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["fine"]);
    }

    #[test]
    fn secret_directories_are_excluded_and_refused() {
        let specs = excludes();
        for dir in [".ssh", ".gnupg", ".config/gh", ".aws", ".claude"] {
            assert!(
                specs.contains(&format!(":(exclude,glob,icase)**/{dir}/**")),
                "{dir}"
            );
        }
        assert!(specs.contains(&":(exclude,glob,icase)**/.lbx-*.tmp".to_owned()));
        for bad in ["a/.ssh/id_rsa", ".SSH/x", "q/.Config/GH/hosts", ".aws"] {
            assert_eq!(add_list_argv(&gd(), &[bad]), Err(GitError::Path), "{bad}");
        }
        assert!(add_list_argv(&gd(), &[".config/other/x", "gh/x"]).is_ok());
        // Connector token locations (openspec mcp-connectors C6, C8).
        for bad in [
            ".clasprc.json",
            "a/.CLASPRC.json",
            ".google_workspace_mcp/credentials/u.json",
            ".config/mcp-gsc/token.json",
            ".config/lazarobox/secrets.toml",
        ] {
            assert_eq!(add_list_argv(&gd(), &[bad]), Err(GitError::Path), "{bad}");
        }
        assert!(add_list_argv(&gd(), &[".clasp.json", ".config/mcp-gsc-x/a"]).is_ok());
        // A secret root that is a file is excluded itself, not only its
        // contents.
        assert!(specs.contains(&":(exclude,glob,icase)**/.clasprc.json".to_owned()));
        let (amend, _) = drift_notice_for("ok.rs\0", true, true);
        assert!(amend.contains("git reset --soft HEAD@{1}"), "{amend}");
        assert!(!amend.contains("HEAD~1"), "{amend}");
        let (notice, secret) = drift_notice("ok.rs\0.clasprc.json\0");
        assert!(secret && !notice.contains(".clasprc"), "{notice}");
    }

    #[test]
    fn hooks_are_pinned_to_the_repo_git_dir() {
        let all = [
            status_argv(&gd()),
            diff_argv(&gd(), false, None).unwrap(),
            log_argv(&gd(), None, None).unwrap(),
            add_one(),
            commit_argv(&gd(), &who(), "m").unwrap(),
        ];
        for argv in &all {
            assert!(
                pair(argv, "core.hooksPath=/home/u/repo/.git/hooks"),
                "{argv:?}"
            );
        }
        for bad in ["", "rel/.git", "/a\0b", "/a\n/.git", "/a/\u{202e}"] {
            assert_eq!(
                GitDir::new(bad, "/a/.git"),
                Err(GitError::GitDir),
                "{bad:?}"
            );
            assert_eq!(
                GitDir::new("/a/.git", bad),
                Err(GitError::GitDir),
                "{bad:?}"
            );
        }
        assert!(GitDir::new("/", "/").is_err());
    }

    #[test]
    fn hooks_notice_names_a_foreign_hooks_path() {
        let dir = gd();
        assert_eq!(hooks_notice(&dir, "/home/u/repo/.git/hooks"), None);
        assert_eq!(hooks_notice(&dir, ""), None);
        let text = hooks_notice(&dir, ".husky/_\nforged").unwrap();
        assert_eq!(
            text,
            "this repo sets core.hooksPath to .husky/_?forged; lazarobox runs only the repo hooks folder"
        );
    }

    #[test]
    fn commit_carries_the_identity() {
        let argv = commit_argv(&gd(), &who(), "m").unwrap();
        assert!(pair(&argv, "user.name=Ana Pérez"));
        assert!(pair(&argv, "user.email=ana@example.com"));
        let commit = argv.iter().position(|a| a == "commit").unwrap();
        assert!(
            argv.iter()
                .position(|a| a == "user.name=Ana Pérez")
                .unwrap()
                < commit
        );
    }

    #[test]
    fn identity_rules() {
        assert!(Identity::new("A", "a@b").is_ok());
        let long = "x".repeat(MAX_IDENTITY_BYTES + 1);
        for (name, email) in [
            ("", "a@b"),
            ("A", ""),
            ("A\nB", "a@b"),
            ("A\u{202e}", "a@b"),
            ("A", "a@b\x1b"),
            ("A", "a @b"),
            ("A", "ab"),
            (long.as_str(), "a@b"),
            ("A", long.as_str()),
        ] {
            assert_eq!(
                Identity::new(name, email),
                Err(GitError::Identity),
                "{name:?} {email:?}"
            );
        }
    }

    #[test]
    fn log_skips_records_with_a_bad_hash_or_date() {
        let ok = format!("{:040}", 7);
        let d = "2026-01-01T00:00:00+02:00";
        // A unit separator inside the author shifts the fields: the date
        // slot then holds text, and the record is dropped.
        let shifted = format!("{ok}\u{1f}An\u{1f}a\u{1f}{d}\u{1f}subject\n");
        let bad_hash = format!("{}\u{1f}A\u{1f}{d}\u{1f}s\n", "z".repeat(40));
        let short_hash = format!("abc\u{1f}A\u{1f}{d}\u{1f}s\n");
        let bad_date = format!("{ok}\u{1f}A\u{1f}yesterday\u{1f}s\n");
        let good = format!("{ok}\u{1f}A\u{1f}{d}\u{1f}s\n");
        for bad in [&shifted, &bad_hash, &short_hash, &bad_date] {
            assert_eq!(parse_log(bad), [], "{bad:?}");
        }
        assert_eq!(parse_log(&good).len(), 1);
        assert_eq!(
            parse_log(&format!("{ok}\u{1f}A\u{1f}2026-01-01T00:00:00Z\u{1f}s")).len(),
            1
        );
    }

    #[test]
    fn log_keeps_history_simplification() {
        // Commits that touch only secret files stay hidden: the excludes
        // narrow the history. `--full-history` would show them.
        let argv = log_argv(&gd(), None, Some("src")).unwrap();
        assert!(!argv.iter().any(|a| a.starts_with("--full-history")));
        assert!(
            !argv
                .iter()
                .any(|a| a == "--simplify-merges" || a == "--sparse")
        );
    }

    #[test]
    fn paths_with_control_or_format_characters_are_refused() {
        for bad in [
            "a\nb",
            "a\x1b[2Jb",
            "a\u{202e}b",
            "a\rb",
            "a\tb",
            "a\u{200b}b",
        ] {
            assert_eq!(add_list_argv(&gd(), &[bad]), Err(GitError::Path), "{bad:?}");
            assert_eq!(diff_argv(&gd(), false, Some(bad)), Err(GitError::Path));
            assert_eq!(log_argv(&gd(), None, Some(bad)), Err(GitError::Path));
        }
    }

    #[test]
    fn hooks_follow_the_common_dir_in_a_linked_worktree() {
        let linked = GitDir::new("/home/u/repo/.git/worktrees/w1", "/home/u/repo/.git/").unwrap();
        for argv in [
            status_argv(&linked),
            add_argvs(&linked, &["a".to_owned()])[0].clone(),
            commit_argv(&linked, &who(), "m").unwrap(),
        ] {
            assert!(pair(&argv, "core.hooksPath=/home/u/repo/.git/hooks"));
            assert!(!argv.iter().any(|a| a.contains("worktrees")));
        }
        assert_eq!(hooks_notice(&linked, "/home/u/repo/.git/hooks"), None);
        assert!(hooks_notice(&linked, "/home/u/repo/.git/worktrees/w1/hooks").is_some());
        assert_eq!(GitDir::new("/a/.git", "rel/.git"), Err(GitError::GitDir));
    }

    #[test]
    fn add_dot_stages_everything_but_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        if git(dir.path(), &args(&["init", "-q"])).is_none() {
            return;
        }
        for file in ["a.txt", "d/b.txt", ".hidden", "d/.env", "e/.ssh/k"] {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        stage(dir.path(), &["."]);
        let staged = git(dir.path(), &args(&["diff", "--cached", "--name-only"])).unwrap();
        let mut names: Vec<_> = staged.lines().collect();
        names.sort();
        assert_eq!(names, [".hidden", "a.txt", "d/b.txt"]);
    }
}
