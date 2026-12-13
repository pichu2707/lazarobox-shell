//! Remote git (#973), the pure policy: which URL, which words and which
//! environment the one unjailed network step may use, and how its failures
//! read. Nothing here spawns a process; the only reads of the file system are
//! the checks that resolve a path (`nearest_real`, used by `check_origins` and
//! the `PATH` filter), and they only look.

use std::io;
use std::path::{Component, Path, PathBuf};

use super::{FIXED_BASES, GitDir, base, check_branch};
use url::RemoteUrl;

#[cfg(test)]
pub(crate) mod assume;
pub mod dbus;
pub mod env;
pub mod notice;
pub mod resolve;
pub mod url;

/// The name of the remote in the store.
pub const REMOTE: &str = "lbx";
/// Where the network fetch lands in the store.
const INCOMING: &str = "refs/lbx/in";
/// Where the store keeps the tip of each fetched branch.
const TIPS: &str = "refs/lbx/tip";

/// What a remote tool does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RemoteOp {
    Fetch,
    Pull,
    Push,
}

/// Why an argument was refused. Content-free: it goes to a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Branch,
    Sha,
    Protected,
    Path,
}

impl Refusal {
    /// The text sent back to the model.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Branch => "not a plain branch name for a remote call",
            Self::Sha => "not a full commit id",
            Self::Protected => "the branch is protected: push from another branch",
            Self::Path => "invalid store path",
        }
    }
}

/// An absolute path that git cannot read as an option or a transport: UTF-8,
/// no control character, no `..`, no `::`, not starting with `-`. The store
/// goes into argv and files only as this.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SafePath(String);

impl SafePath {
    pub fn new(path: &Path) -> Result<Self, Refusal> {
        let text = path.to_str().filter(|t| {
            path.is_absolute()
                && !t.starts_with('-')
                && !t.contains("::")
                && !t.chars().any(char::is_control)
                && !path
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
        });
        text.map(|t| Self(t.to_owned())).ok_or(Refusal::Path)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn as_path(&self) -> &Path {
        Path::new(&self.0)
    }
}

/// A branch that [`check_push_branch`] let through: the only value
/// [`push_argv`] takes, so a protected name has no push argv at all.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PushBranch(String);

impl PushBranch {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The `-c` settings in front of every unjailed call. They come after the
/// global config, so they win. `credential.helper` is deliberately not reset:
/// the store has none, so only the system and global helpers apply, which is
/// how the user's credentials reach the remote. The cost: a helper that is
/// configured globally runs with the user's rights on every network step.
pub const NET_HARDENING: [&str; 34] = [
    "core.hooksPath=/dev/null",
    "core.fsmonitor=false",
    "core.pager=cat",
    "core.askPass=",
    "core.alternateRefsCommand=true",
    "protocol.allow=never",
    "protocol.https.allow=always",
    "protocol.ssh.allow=always",
    "transfer.fsckObjects=true",
    "fetch.fsckObjects=true",
    "gc.auto=0",
    "maintenance.auto=false",
    "fetch.writeCommitGraph=false",
    "fetch.prune=false",
    "fetch.recurseSubmodules=false",
    "submodule.recurse=false",
    "push.recurseSubmodules=no",
    "push.followTags=false",
    "push.gpgSign=false",
    "push.pushOption=",
    "http.followRedirects=false",
    "http.extraHeader=",
    "http.cookieFile=",
    "core.commitGraph=false",
    "core.multiPackIndex=false",
    "pack.useBitmaps=false",
    "core.useReplaceRefs=false",
    "ssh.variant=ssh",
    "pack.readReverseIndex=false",
    "fetch.unpackLimit=1",
    "transfer.unpackLimit=1",
    // Bounds of `repack` and `pack-objects` memory (RLIMIT_DATA is per
    // process): the delta window is per thread, so two threads hold 512 MiB.
    "pack.windowMemory=256m",
    "pack.threads=2",
    "core.deltaBaseCacheLimit=32m",
];

/// The start of every unjailed argv: the hardening, no pager, the store.
pub fn net_base(store: &SafePath) -> Vec<String> {
    let mut argv = Vec::new();
    for setting in NET_HARDENING {
        argv.extend(["-c".to_owned(), setting.to_owned()]);
    }
    argv.push("--no-pager".to_owned());
    argv.push(format!("--git-dir={}", store.as_str()));
    argv
}

/// `words` after `base`.
fn join(mut base: Vec<String>, words: &[&str]) -> Vec<String> {
    base.extend(words.iter().map(|w| (*w).to_owned()));
    base
}

/// A full object name: 40 (sha1) or 64 (sha256) lower-case hex digits.
pub fn check_sha(sha: &str) -> Result<(), Refusal> {
    let hex = sha
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if hex && matches!(sha.len(), 40 | 64) {
        Ok(())
    } else {
        Err(Refusal::Sha)
    }
}

/// A plain branch name that cannot read as a ref outside `refs/heads/`.
fn check_name(name: &str) -> Result<(), Refusal> {
    let ok = check_branch(name).is_ok() && !name.starts_with("refs/");
    if ok { Ok(()) } else { Err(Refusal::Branch) }
}

/// Deploy branches a push never sends to, next to the base branches.
const DEPLOY_BRANCHES: [&str; 5] = ["prod", "production", "stable", "staging", "gh-pages"];

/// The branch a push may send: a plain name that no base branch protects,
/// compared ignoring ASCII case (`Main` is `main` on a case-insensitive
/// remote). `known` holds the `origin/HEAD` target, `init.defaultBranch` and
/// the like.
pub fn check_push_branch(name: &str, known: &[&str]) -> Result<PushBranch, Refusal> {
    check_name(name)?;
    let protected = FIXED_BASES
        .iter()
        .chain(&DEPLOY_BRANCHES)
        .chain(known)
        .any(|p| p.eq_ignore_ascii_case(name));
    if protected {
        Err(Refusal::Protected)
    } else {
        Ok(PushBranch(name.to_owned()))
    }
}

/// The config files and command line the store reads.
pub fn origins_argv(store: &SafePath) -> Vec<String> {
    join(
        net_base(store),
        &["config", "--show-origin", "-z", "--list"],
    )
}

/// The URL the run will use, after the global `insteadOf`; with `push` the
/// push URL (exactly one value is expected).
pub fn get_url_argv(store: &SafePath, push: bool) -> Vec<String> {
    let mut words = vec!["remote", "get-url"];
    if push {
        words.push("--push");
    }
    words.extend(["--all", REMOTE]);
    join(net_base(store), &words)
}

/// The `http.proxy` git would use for `url` (`http.<url>.proxy` included):
/// exit 1 and no text when there is none.
pub fn proxy_argv(store: &SafePath, url: &RemoteUrl) -> Vec<String> {
    join(
        net_base(store),
        &["config", "--get-urlmatch", "http.proxy", url.as_str()],
    )
}

/// The `remote.<name>.proxy` of the store's remote (git does not read it
/// through `http.proxy`): exit 1 and no text when there is none.
pub fn remote_proxy_argv(store: &SafePath) -> Vec<String> {
    let key = format!("remote.{REMOTE}.proxy");
    join(net_base(store), &["config", "--get", &key])
}

/// The network fetch of one branch into the store.
pub fn fetch_argv(store: &SafePath, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let spec = format!("+refs/heads/{branch}:{INCOMING}");
    let words = [
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--end-of-options",
        REMOTE,
        &spec,
    ];
    Ok(join(net_base(store), &words))
}

/// The commit the network fetch brought.
pub fn fetched_sha_argv(store: &SafePath) -> Vec<String> {
    let rev = format!("{INCOMING}^{{commit}}");
    join(net_base(store), &["rev-parse", "--verify", "--quiet", &rev])
}

/// The branch the server calls its default, and the tip of `branch`.
pub fn ls_remote_argv(store: &SafePath, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let tip = format!("refs/heads/{branch}");
    let words = [
        "ls-remote",
        "--symref",
        "--end-of-options",
        REMOTE,
        "HEAD",
        &tip,
    ];
    Ok(join(net_base(store), &words))
}

/// Asks whether the remote has any branch at all: exit 0 when it does, 2 when
/// it has none (`--exit-code`). Only a remote that says nothing about its
/// default branch is asked, to tell an empty one from a broken one.
pub fn heads_probe_argv(store: &SafePath) -> Vec<String> {
    let words = [
        "ls-remote",
        "--heads",
        "--exit-code",
        "--end-of-options",
        REMOTE,
    ];
    join(net_base(store), &words)
}

/// The sha the remote reports for `refs/heads/<branch>` in a `ls-remote`
/// listing, when it names that one ref and a well-formed object name.
pub fn remote_tip(listing: &str, branch: &str) -> Option<String> {
    let name = format!("refs/heads/{branch}");
    listing.lines().find_map(|line| {
        let (sha, found) = line.split_once('\t')?;
        (found == name && check_sha(sha).is_ok()).then(|| sha.to_owned())
    })
}

/// The sha the remote reports for `HEAD` in a `ls-remote` listing, when it is
/// a well-formed object name.
pub fn remote_head(listing: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        let (sha, name) = line.split_once('\t')?;
        (name == "HEAD" && check_sha(sha).is_ok()).then(|| sha.to_owned())
    })
}

/// The branch the server calls its default, in a `ls-remote --symref`
/// listing (`ref: refs/heads/main<TAB>HEAD`); a plain branch name only.
pub fn remote_default(listing: &str) -> Option<String> {
    listing.lines().find_map(|line| {
        let (symref, name) = line.split_once('\t')?;
        let branch = symref.strip_prefix("ref: refs/heads/")?;
        (name == "HEAD" && check_name(branch).is_ok()).then(|| branch.to_owned())
    })
}

/// What a push would send, counted against the local `origin/<branch>` or,
/// when there is none (a branch new on the remote), against every local
/// `refs/remotes/origin/*` ref; with none of those either, all of `sha`'s
/// history. The revision words, one argv entry each.
fn outgoing_range(branch: &str, sha: &str, have: bool) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    check_sha(sha)?;
    Ok(if have {
        vec![format!("refs/remotes/origin/{branch}..{sha}")]
    } else {
        vec![
            sha.to_owned(),
            "--not".to_owned(),
            "--remotes=origin".to_owned(),
        ]
    })
}

/// The newest `max` subjects of the outgoing commits, NUL-ended.
pub fn outgoing_log_argv(
    dir: &GitDir,
    branch: &str,
    sha: &str,
    have: bool,
    max: usize,
) -> Result<Vec<String>, Refusal> {
    let range = outgoing_range(branch, sha, have)?;
    let limit = format!("--max-count={max}");
    let mut words = vec!["log", "--no-show-signature", "--format=%s%x00", &limit];
    words.extend(range.iter().map(String::as_str));
    words.push("--");
    Ok(join(base(dir), &words))
}

/// How many commits the push would send.
pub fn outgoing_count_argv(
    dir: &GitDir,
    branch: &str,
    sha: &str,
    have: bool,
) -> Result<Vec<String>, Refusal> {
    let range = outgoing_range(branch, sha, have)?;
    let mut words = vec!["rev-list", "--count"];
    words.extend(range.iter().map(String::as_str));
    words.push("--");
    Ok(join(base(dir), &words))
}

/// Up to `max` commits the push would send, one full sha per line (the same range as
/// [`outgoing_count_argv`]): what the question is checked against after the `y`.
pub fn outgoing_list_argv(
    dir: &GitDir,
    branch: &str,
    sha: &str,
    have: bool,
    max: usize,
) -> Result<Vec<String>, Refusal> {
    let range = outgoing_range(branch, sha, have)?;
    let limit = format!("--max-count={max}");
    let mut words = vec!["rev-list", &limit];
    words.extend(range.iter().map(String::as_str));
    words.push("--");
    Ok(join(base(dir), &words))
}

/// The tips the store holds (one object name per line).
pub fn tips_argv(store: &SafePath) -> Vec<String> {
    let prefix = format!("{TIPS}/");
    join(
        net_base(store),
        &["for-each-ref", "--format=%(objectname)", &prefix],
    )
}

/// The object names of [`tips_argv`] output, each checked.
pub fn parse_tips(listing: &str) -> Result<Vec<String>, Refusal> {
    listing
        .lines()
        .map(|sha| check_sha(sha).map(|()| sha.to_owned()))
        .collect()
}

/// The jailed export of one commit over the store tips: `pack-objects` reads
/// the revisions on stdin ([`export_input`]) and writes the pack to stdout.
pub fn export_argv(dir: &GitDir) -> Vec<String> {
    join(base(dir), &["pack-objects", "--revs", "--stdout"])
}

/// What the export reads on stdin: the pinned sha, then `--not` and the tips.
pub fn export_input(sha: &str, tips: &[String]) -> Result<Vec<u8>, Refusal> {
    check_sha(sha)?;
    let mut text = format!("{sha}\n");
    if !tips.is_empty() {
        text.push_str("--not\n");
    }
    for tip in tips {
        check_sha(tip)?;
        text.push_str(tip);
        text.push('\n');
    }
    Ok(text.into_bytes())
}

/// The unjailed index of an export: strict, with the index in `idx`, and a
/// pack that gives up past `max_input` bytes (the worker wrote it).
pub fn index_pack_argv(
    store: &SafePath,
    idx: &SafePath,
    pack: &SafePath,
    max_input: u64,
) -> Vec<String> {
    let max = format!("--max-input-size={max_input}");
    let words = [
        "index-pack",
        "--strict",
        &max,
        "-o",
        idx.as_str(),
        pack.as_str(),
    ];
    join(net_base(store), &words)
}

/// The commit `sha` names in the store (it must print `sha` back).
pub fn rev_parse_commit_argv(store: &SafePath, sha: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let rev = format!("{sha}^{{commit}}");
    Ok(join(
        net_base(store),
        &["rev-parse", "--verify", "--quiet", &rev],
    ))
}

/// The closure of `sha` above the store tips: exit 0 when none is missing.
/// The tips are named by one glob over their refs (the store is locked, so
/// they are the ones just listed), so the argv never grows with them.
pub fn closure_argv(store: &SafePath, sha: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let glob = format!("--glob={TIPS}/*");
    Ok(join(
        net_base(store),
        &["rev-list", "--objects", "--quiet", sha, "--not", &glob],
    ))
}

/// The commits of `sha` the remote lacks, listed in the store: above
/// `remote` (the tip the remote reported for the branch, held as a store tip)
/// or, when the branch is not on the remote, above every store tip but the
/// branch's own (a stale one must not hide commits). Never the user's repo.
pub fn store_outgoing_argv(
    store: &SafePath,
    sha: &str,
    branch: &str,
    remote: Option<&str>,
) -> Result<Vec<String>, Refusal> {
    store_outgoing(store, sha, branch, remote, false)
}

/// How many commits [`store_outgoing_argv`] lists: asked first, so a push too
/// big to list is refused with its own notice.
pub fn store_outgoing_count_argv(
    store: &SafePath,
    sha: &str,
    branch: &str,
    remote: Option<&str>,
) -> Result<Vec<String>, Refusal> {
    store_outgoing(store, sha, branch, remote, true)
}

fn store_outgoing(
    store: &SafePath,
    sha: &str,
    branch: &str,
    remote: Option<&str>,
    count: bool,
) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let mut words = vec!["rev-list".to_owned()];
    words.extend(count.then(|| "--count".to_owned()));
    words.extend([sha.to_owned(), "--not".to_owned()]);
    match remote {
        Some(tip) => {
            check_sha(tip)?;
            words.push(tip.to_owned());
        }
        None => {
            words.push(format!("--exclude={}", tip_ref(branch)?));
            words.push(format!("--glob={TIPS}/*"));
        }
    }
    words.push("--".to_owned());
    let mut argv = net_base(store);
    argv.extend(words);
    Ok(argv)
}

/// Pushes one commit to one branch: no `+`, no tags, no delete.
pub fn push_argv(store: &SafePath, sha: &str, branch: &PushBranch) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let spec = format!("{sha}:refs/heads/{}", branch.as_str());
    let words = [
        "push",
        "--porcelain",
        "--no-verify",
        "--no-follow-tags",
        "--no-signed",
        "--no-recurse-submodules",
        "--end-of-options",
        REMOTE,
        &spec,
    ];
    Ok(join(net_base(store), &words))
}

/// The jailed fetch from the store into `refs/remotes/origin/<branch>`.
/// `protocol.file` is allowed for this call only.
pub fn import_argv(dir: &GitDir, store: &SafePath, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let (from, spec) = (
        store.as_str().to_owned(),
        format!("+{INCOMING}:refs/remotes/origin/{branch}"),
    );
    // No detached `gc` or maintenance that outlives the import and repacks the
    // user's repo behind it (the unjailed steps force the same two).
    let words = [
        "-c",
        "protocol.file.allow=always",
        "-c",
        "gc.auto=0",
        "-c",
        "maintenance.auto=false",
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--no-write-fetch-head",
        "--end-of-options",
        &from,
        &spec,
    ];
    Ok(join(base(dir), &words))
}

/// The read of `remote.origin.url` (every value) from the repo's own config
/// file, in the jail: the file is named, includes are not followed, and no
/// global or system file is in play. Exit 1 means no such key.
pub fn origin_urls_argv(dir: &GitDir) -> Vec<String> {
    let file = dir.config_file();
    let words = [
        "config",
        "--no-includes",
        "--file",
        &file,
        "--get-all",
        "remote.origin.url",
    ];
    join(base(dir), &words)
}

/// The hash the repo uses (`sha1` or `sha256`), for the store's `config`.
pub fn object_format_argv(dir: &GitDir) -> Vec<String> {
    join(base(dir), &["rev-parse", "--show-object-format"])
}

/// The commit of the local `refs/remotes/origin/<branch>`; exit 1 when none.
pub fn remote_branch_argv(dir: &GitDir, branch: &str) -> Result<Vec<String>, Refusal> {
    check_name(branch)?;
    let tip = format!("refs/remotes/origin/{branch}^{{commit}}");
    Ok(join(base(dir), &["rev-parse", "--verify", "--quiet", &tip]))
}

/// The commit HEAD points at; exit 1 when there is none.
pub fn head_commit_argv(dir: &GitDir) -> Vec<String> {
    join(
        base(dir),
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
    )
}

/// Every change a pull would trip over: tracked changes (staged or not) and
/// untracked files, one NUL-ended record each. No renames, so a record is one
/// path; ignored files are not listed.
pub fn dirty_argv(dir: &GitDir) -> Vec<String> {
    let words = [
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=normal",
    ];
    join(base(dir), &words)
}

/// Whether `ancestor` is reachable from `of` (exit 0), or not (exit 1).
pub fn is_ancestor_argv(dir: &GitDir, ancestor: &str, of: &str) -> Result<Vec<String>, Refusal> {
    for rev in [ancestor, of] {
        if rev != "HEAD" {
            check_sha(rev)?;
        }
    }
    let words = [
        "merge-base",
        "--is-ancestor",
        "--end-of-options",
        ancestor,
        of,
    ];
    Ok(join(base(dir), &words))
}

/// How many records of a `dirty_argv` output are tracked changes and how many
/// are untracked files.
pub fn count_dirty(raw: &str) -> (usize, usize) {
    let records = raw.split('\0').filter(|r| !r.is_empty());
    records.fold((0, 0), |(tracked, untracked), r| {
        if r.starts_with("?? ") {
            (tracked, untracked + 1)
        } else {
            (tracked + 1, untracked)
        }
    })
}

/// The jailed fast-forward to the fetched commit.
pub fn merge_argv(dir: &GitDir, sha: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let words = [
        "merge",
        "--ff-only",
        "--no-edit",
        "--no-autostash",
        "--no-stat",
        "--end-of-options",
        sha,
    ];
    Ok(join(base(dir), &words))
}

/// The files of the store that lazarobox rewrites on every operation: `HEAD`
/// and `config` (the only place of the URLs), by hand, so `git init` never
/// reads a template or the global config. There is no alternates file and no
/// seeded ref: the store's own `refs/lbx/tip/*` are what a fetch negotiates with.
pub fn store_files(
    url: &RemoteUrl,
    push_url: Option<&RemoteUrl>,
    sha256: bool,
) -> Vec<(PathBuf, String)> {
    let version = u8::from(sha256);
    let mut config = format!("[core]\n\trepositoryformatversion = {version}\n\tbare = true\n");
    if sha256 {
        config.push_str("[extensions]\n\tobjectformat = sha256\n");
    }
    config.push_str(&format!(
        "[remote \"{REMOTE}\"]\n\turl = \"{}\"\n",
        url.as_str()
    ));
    if let Some(push) = push_url {
        config.push_str(&format!("\tpushurl = \"{}\"\n", push.as_str()));
    }
    vec![
        (PathBuf::from("HEAD"), format!("ref: refs/heads/{REMOTE}\n")),
        (PathBuf::from("config"), config),
    ]
}

/// Packs the store together (it keeps one pack per fetch). Reads only the
/// store and opens no connection.
pub fn repack_argv(store: &SafePath) -> Vec<String> {
    join(net_base(store), &["repack", "-a", "-d", "-q"])
}

/// Records the commit a vetted fetch brought as the tip of `branch`: the ref
/// the next fetch negotiates with.
pub fn set_tip_argv(store: &SafePath, branch: &str, sha: &str) -> Result<Vec<String>, Refusal> {
    check_sha(sha)?;
    let tip = tip_ref(branch)?;
    Ok(join(net_base(store), &["update-ref", &tip, sha]))
}

/// The ref that holds the tip of `branch`: the SHA-256 of the name in hex, as
/// one path component of fixed length, so `feat` and `feat/x` never meet as a
/// file and a folder, and a name of the longest size still fits a file name
/// (its own hex would not).
pub fn tip_ref(branch: &str) -> Result<String, Refusal> {
    use sha2::{Digest, Sha256};
    check_name(branch)?;
    Ok(format!("{TIPS}/{:x}", Sha256::digest(branch.as_bytes())))
}

/// Where `path` really is: its longest existing ancestor, canonical, with the
/// part that does not exist yet put back. A path that is relative, has `..`,
/// or ends in a dangling link is an error.
pub fn nearest_real(path: &Path) -> io::Result<PathBuf> {
    let bad = |_| io::Error::from(io::ErrorKind::InvalidInput);
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(bad(()));
    }
    let (mut at, mut tail) = (path.to_path_buf(), Vec::new());
    loop {
        match std::fs::canonicalize(&at) {
            Ok(mut real) => {
                real.extend(tail.iter().rev());
                return Ok(real);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(&at).is_ok() {
                    return Err(e);
                }
                let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
                    return Err(e);
                };
                tail.push(name.to_owned());
                at = parent.to_path_buf();
            }
            Err(e) => return Err(e),
        }
    }
}

/// Why the config of the store is not safe to use.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OriginError {
    /// The listing is empty or not `origin NUL entry NUL` pairs.
    Malformed,
    /// A source other than a file or the command line.
    Source,
    /// A relative `file:` origin, or a relative include path.
    Relative,
    /// A config file or include path in a place a worker can write.
    Writable,
    /// A path whose real place cannot be found (a dangling link, a loop, a
    /// `..`): it could be made to lead anywhere later.
    Unresolved,
    /// A value that cannot be expanded or judged here (`~user`, `..`, `~/`
    /// without a home): it must be a literal absolute path.
    Unjudgeable,
}

/// Checks the output of [`origins_argv`] (`config --show-origin -z --list`):
/// every origin is a `file:` with an absolute path outside every `writable`
/// place (links resolved, so a link into one counts) or the command line.
/// Includes are listed with their own origin, so a loaded include is covered;
/// an include that names a file that does not exist yet is skipped by git, so
/// the VALUE of every `include.path` and `includeIf.*.path` is judged too: it
/// must be absolute (`~/` is read against `home`; a relative one is read
/// against the directory of the file that holds it, as git does) and outside
/// every place.
///
/// Limits: this is a check at one moment. A worker can still write a file
/// between the check and the run, in a place the sandbox grants it; the
/// writable places must therefore cover every grant of the jail. It also
/// assumes the run uses the allowlisted environment of `net_env`: another
/// `GIT_CONFIG_*` or `HOME` would read files this listing never saw.
pub fn check_origins(
    raw: &str,
    writable: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), OriginError> {
    check_origins_at(raw, writable, home).map_err(|(why, _)| why)
}

/// [`check_origins`], with the path (or value) that was refused: empty when
/// the listing itself is malformed.
pub fn check_origins_at(
    raw: &str,
    writable: &[PathBuf],
    home: Option<&Path>,
) -> Result<(), (OriginError, PathBuf)> {
    let body = raw.strip_suffix('\0').filter(|b| !b.is_empty());
    let malformed = || (OriginError::Malformed, PathBuf::new());
    let parts: Vec<&str> = body.ok_or_else(malformed)?.split('\0').collect();
    if !parts.len().is_multiple_of(2) {
        return Err(malformed());
    }
    // The places themselves are ours: one that cannot be resolved is kept as
    // it is. A judged path that cannot be resolved is refused.
    let real = |p: &Path| nearest_real(p).unwrap_or_else(|_| p.to_path_buf());
    let places: Vec<PathBuf> = writable.iter().flat_map(|w| [w.clone(), real(w)]).collect();
    let judge = |path: &Path, shown: &str| {
        let refuse = |why| Err((why, PathBuf::from(shown)));
        if !path.is_absolute() {
            return refuse(OriginError::Relative);
        }
        let Ok(resolved) = nearest_real(path) else {
            return refuse(OriginError::Unresolved);
        };
        let under = places
            .iter()
            .any(|w| path.starts_with(w) || resolved.starts_with(w));
        if under {
            refuse(OriginError::Writable)
        } else {
            Ok(())
        }
    };
    for pair in parts.chunks(2) {
        let from = match pair[0].strip_prefix("file:") {
            Some(file) => Some(Path::new(file)),
            None if pair[0] == "command line:" => None,
            None => return Err((OriginError::Source, PathBuf::from(pair[0]))),
        };
        if let Some(file) = from {
            judge(file, &file.display().to_string())?;
        }
        let (key, value) = pair[1].split_once('\n').unwrap_or((pair[1], ""));
        let key = key.to_ascii_lowercase();
        if key == "include.path" || (key.starts_with("includeif.") && key.ends_with(".path")) {
            // `..` and `~user` cannot be judged: the value must be literal.
            let climbs = |rest: &str| {
                Path::new(rest)
                    .components()
                    .any(|c| c == Component::ParentDir)
            };
            let path = match value.strip_prefix("~/") {
                Some(rest) if climbs(rest) => Err(OriginError::Unjudgeable),
                Some(rest) => home.map(|h| h.join(rest)).ok_or(OriginError::Unjudgeable),
                None if value.starts_with('~') || value.contains("..") => {
                    Err(OriginError::Unjudgeable)
                }
                // Relative to the directory of the file that holds the line.
                None if Path::new(value).is_relative() => from
                    .and_then(Path::parent)
                    .filter(|_| !value.is_empty())
                    .map(|dir| dir.join(value))
                    .ok_or(OriginError::Relative),
                None => Ok(PathBuf::from(value)),
            };
            match path {
                Ok(path) => judge(&path, &path.display().to_string())?,
                Err(why) => return Err((why, PathBuf::from(value))),
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::git::remote::url::check_url;

    const SHA: &str = "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b";

    fn scratch() -> SafePath {
        SafePath::new(Path::new("/run/user/1000/lazarobox-run/gitnet-1")).unwrap()
    }

    fn url() -> RemoteUrl {
        check_url("https://example.com/o/r.git").unwrap()
    }

    fn branch(name: &str) -> PushBranch {
        check_push_branch(name, &[]).unwrap()
    }

    fn pos(argv: &[String], word: &str) -> usize {
        argv.iter()
            .position(|a| a == word)
            .unwrap_or_else(|| panic!("{word} missing in {argv:?}"))
    }

    fn net_argvs() -> Vec<Vec<String>> {
        let s = scratch();
        vec![
            origins_argv(&s),
            get_url_argv(&s, false),
            get_url_argv(&s, true),
            fetch_argv(&s, "feat/x").unwrap(),
            fetched_sha_argv(&s),
            ls_remote_argv(&s, "feat/x").unwrap(),
            push_argv(&s, SHA, &branch("feat/x")).unwrap(),
        ]
    }

    // Spec (git-remote, push) and review W1: the protected names, whatever the
    // case, are refused; a name that only looks like one is not.
    #[test]
    fn protected_names_refused_ignoring_case() {
        for name in [
            "main", "master", "develop", "trunk", "Main", "MASTER", "Develop", "TrUnK", "release",
            "RELEASE", "Release",
        ] {
            assert_eq!(
                check_push_branch(name, &["release"]),
                Err(Refusal::Protected),
                "{name}"
            );
        }
        assert_eq!(check_push_branch("main", &[]), Err(Refusal::Protected));
        for name in ["feature/x", "main-2", "x/main", "mainline"] {
            assert_eq!(
                check_push_branch(name, &["release"]).unwrap().as_str(),
                name
            );
        }
        assert_eq!(
            check_push_branch("release", &[]).unwrap().as_str(),
            "release"
        );
    }

    // Spec (git-remote, push): forbidden forms cannot be built; and review W1:
    // push_argv only takes a `PushBranch`, so a protected name has no argv.
    #[test]
    fn forbidden_push_forms_unbuildable() {
        let s = scratch();
        for name in ["HEAD", "-f", "+main", "refs/tags/v1", "", ":main", "a b"] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Branch),
                "{name:?}"
            );
        }
        for name in ["main", "Main", "MASTER"] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Protected),
                "{name:?}"
            );
        }
        for sha in [
            "",
            ":main",
            "HEAD",
            "+1a2b",
            &SHA[..39],
            "G".repeat(40).as_str(),
        ] {
            assert_eq!(
                push_argv(&s, sha, &branch("feat/x")),
                Err(Refusal::Sha),
                "{sha:?}"
            );
        }
        assert!(push_argv(&s, &"a".repeat(64), &branch("feat/x")).is_ok());
        let refspec = format!("{SHA}:refs/heads/feat/x");
        let argv = push_argv(&s, SHA, &branch("feat/x")).unwrap();
        assert_eq!(argv.last(), Some(&refspec));
    }

    #[test]
    fn pull_argvs_are_read_only_and_refuse_loose_revisions() {
        let head = head_commit_argv(&gd());
        assert!(head.ends_with(&["HEAD^{commit}".to_owned()]), "{head:?}");
        let dirty = dirty_argv(&gd());
        assert!(dirty.contains(&"--no-renames".to_owned()), "{dirty:?}");
        assert!(dirty.contains(&"-z".to_owned()), "{dirty:?}");
        let anc = is_ancestor_argv(&gd(), "HEAD", SHA).unwrap();
        assert!(pos(&anc, "--end-of-options") < pos(&anc, SHA), "{anc:?}");
        assert_eq!(is_ancestor_argv(&gd(), "--all", SHA), Err(Refusal::Sha));
        assert_eq!(is_ancestor_argv(&gd(), "HEAD", "-x"), Err(Refusal::Sha));
        assert_eq!(count_dirty(""), (0, 0));
        assert_eq!(count_dirty(" M a.txt\0?? b\0A  c\0"), (2, 1));
    }

    #[test]
    fn remote_default_reads_the_symref_line_only() {
        let listing =
            format!("ref: refs/heads/trunk-x\tHEAD\n{SHA}\tHEAD\n{SHA}\trefs/heads/feat\n");
        assert_eq!(remote_default(&listing).as_deref(), Some("trunk-x"));
        assert_eq!(remote_default(&format!("{SHA}\tHEAD\n")), None);
        // Only a plain branch counts; a tag or an option-like name does not.
        assert_eq!(remote_default("ref: refs/tags/v1\tHEAD\n"), None);
        assert_eq!(remote_default("ref: refs/heads/-f\tHEAD\n"), None);
        assert_eq!(remote_default("ref: refs/heads/main\trefs/heads/x\n"), None);
    }

    #[test]
    fn outgoing_argvs_name_a_range_and_refuse_loose_input() {
        let log = outgoing_log_argv(&gd(), "feat/x", SHA, true, 10).unwrap();
        let range = format!("refs/remotes/origin/feat/x..{SHA}");
        assert!(
            log.contains(&range) && log.contains(&"--max-count=10".to_owned()),
            "{log:?}"
        );
        assert_eq!(log.last().map(String::as_str), Some("--"));
        // No local `origin/<b>`: the commit minus every `origin/*` ref, each
        // one argv word, no user text as an option.
        let all = outgoing_count_argv(&gd(), "feat/x", SHA, false).unwrap();
        let tail: Vec<&str> = all.iter().rev().take(4).rev().map(String::as_str).collect();
        assert_eq!(tail, [SHA, "--not", "--remotes=origin", "--"], "{all:?}");
        assert!(!all.iter().any(|w| w.contains("..")), "{all:?}");
        assert_eq!(
            outgoing_log_argv(&gd(), "-f", SHA, true, 10),
            Err(Refusal::Branch)
        );
        assert_eq!(
            outgoing_count_argv(&gd(), "feat", "HEAD", true),
            Err(Refusal::Sha)
        );
    }

    #[test]
    fn argv_never_force_tags_delete_mirror_all() {
        let mut all = net_argvs();
        all.push(import_argv(&gd(), &scratch(), "feat/x").unwrap());
        all.push(merge_argv(&gd(), SHA).unwrap());
        for argv in &all {
            assert!(argv.len() > 4, "{argv:?}");
            for word in [
                "--force",
                "--force-with-lease",
                "-f",
                "--tags",
                "--delete",
                "-d",
                "--mirror",
                "--prune",
                "--follow-tags",
            ] {
                assert!(!argv.iter().any(|a| a == word), "{word} in {argv:?}");
            }
        }
        // `get-url --all` lists URLs; on a push or fetch `--all` would widen it.
        for argv in all.iter().filter(|a| !a.contains(&"get-url".to_owned())) {
            assert!(!argv.iter().any(|a| a == "--all"), "{argv:?}");
        }
        let push = push_argv(&scratch(), SHA, &branch("feat/x")).unwrap();
        assert!(!push.iter().any(|a| a.starts_with('+')), "{push:?}");
        assert!(push.iter().any(|a| a == "--no-verify"));
    }

    fn gd() -> GitDir {
        GitDir::new("/home/u/repo/.git", "/home/u/repo/.git").unwrap()
    }

    // 3.23: measured on a 241 MiB repo of 24 MiB blobs, `repack -adf` peaked at
    // 539 MiB by default, 333 MiB with a 256 MiB delta window on one thread and
    // the same pack size; a `core.bigFileThreshold` of 16 MiB cut it to 29 MiB
    // but made the pack ten times bigger (no deltas), so it is not set. The
    // window is per thread, so both are bounded (RLIMIT_DATA is per process).
    // 3.24: `index-pack` of a 25 MiB pack peaked at 124 MiB, and at 52 MiB on
    // one thread with a 32 MiB delta base cache; threads and cache are bounded
    // for it too. `core.bigFileThreshold` did not change it.
    #[test]
    fn net_base_bounds_the_memory_of_packing() {
        let base = net_base(&scratch());
        for bound in [
            "pack.windowMemory=256m",
            "pack.threads=2",
            "core.deltaBaseCacheLimit=32m",
        ] {
            assert!(
                base.windows(2).any(|w| w[0] == "-c" && w[1] == bound),
                "{bound}"
            );
        }
        assert!(
            !NET_HARDENING
                .iter()
                .any(|s| s.starts_with("core.bigFileThreshold"))
        );
    }

    #[test]
    fn net_base_has_every_forced_c() {
        let base = net_base(&scratch());
        assert_eq!(NET_HARDENING.len(), 34);
        for setting in NET_HARDENING {
            assert!(
                base.windows(2).any(|w| w[0] == "-c" && w[1] == setting),
                "{setting}"
            );
        }
        for forced in [
            "core.hooksPath=/dev/null",
            "core.alternateRefsCommand=true",
            "transfer.fsckObjects=true",
            "gc.auto=0",
            "maintenance.auto=false",
            "core.fsmonitor=false",
            "core.askPass=",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
        let n = base.len();
        assert_eq!(base[n - 2], "--no-pager");
        assert_eq!(base[n - 1], format!("--git-dir={}", scratch().as_str()));
        assert!(
            !NET_HARDENING
                .iter()
                .any(|s| s.starts_with("credential.helper"))
        );
    }

    // Review W7: no redirect, no planted header or cookie, no object helpers
    // that a hostile pack or the borrowed store could steer.
    #[test]
    fn hardening_covers_http_and_object_helpers() {
        for forced in [
            "http.followRedirects=false",
            "http.extraHeader=",
            "http.cookieFile=",
            "core.commitGraph=false",
            "core.multiPackIndex=false",
            "pack.useBitmaps=false",
            "core.useReplaceRefs=false",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
        assert!(!NET_HARDENING.contains(&"http.followRedirects=initial"));
    }

    // Review W3/W7: pack parsing and unpacking stay in the scratch's reach.
    #[test]
    fn hardening_limits_unpacking_and_reverse_index() {
        for forced in [
            "pack.readReverseIndex=false",
            "fetch.unpackLimit=1",
            "transfer.unpackLimit=1",
        ] {
            assert!(NET_HARDENING.contains(&forced), "{forced}");
        }
    }

    #[test]
    fn deploy_branches_are_protected_ignoring_case() {
        for name in [
            "prod",
            "production",
            "stable",
            "staging",
            "gh-pages",
            "Prod",
            "GH-Pages",
            "STAGING",
        ] {
            assert_eq!(
                check_push_branch(name, &[]),
                Err(Refusal::Protected),
                "{name}"
            );
        }
        assert!(check_push_branch("production-fix", &[]).is_ok());
    }

    #[test]
    fn allow_never_precedes_https_ssh() {
        let at = |s: &str| NET_HARDENING.iter().position(|h| *h == s).unwrap();
        let never = at("protocol.allow=never");
        assert!(never < at("protocol.https.allow=always"));
        assert!(never < at("protocol.ssh.allow=always"));
    }

    #[test]
    fn end_of_options_before_urls() {
        let s = scratch();
        let end = |argv: &[String], after: &str| {
            assert!(pos(argv, "--end-of-options") < pos(argv, after), "{argv:?}");
        };
        end(&fetch_argv(&s, "feat/x").unwrap(), REMOTE);
        end(&ls_remote_argv(&s, "feat/x").unwrap(), REMOTE);
        end(&push_argv(&s, SHA, &branch("feat/x")).unwrap(), REMOTE);
        end(&import_argv(&gd(), &s, "feat/x").unwrap(), s.as_str());
        end(&merge_argv(&gd(), SHA).unwrap(), SHA);
        let fetch = fetch_argv(&s, "feat/x").unwrap();
        assert_eq!(fetch.last().unwrap(), "+refs/heads/feat/x:refs/lbx/in");
        let import = import_argv(&gd(), &s, "feat/x").unwrap();
        assert_eq!(
            import.last().unwrap(),
            "+refs/lbx/in:refs/remotes/origin/feat/x"
        );
        assert!(pos(&import, "protocol.file.allow=always") > pos(&import, "protocol.allow=never"));
        assert_eq!(fetch_argv(&s, "-f"), Err(Refusal::Branch));
        assert_eq!(merge_argv(&gd(), "--abort"), Err(Refusal::Sha));
    }

    // Review W9: a path that git could read as an option or a transport is
    // never built into an argv or a scratch file.
    #[test]
    fn safe_path_refuses_unsafe_forms() {
        for bad in [
            "rel/dir", "", "-x", "/a/../b", "/a/..", "/a::b", "ext::sh", "/a\nb", "/a\0b", "/a\tb",
        ] {
            assert_eq!(SafePath::new(Path::new(bad)), Err(Refusal::Path), "{bad:?}");
        }
        use std::os::unix::ffi::OsStrExt;
        let raw = Path::new(std::ffi::OsStr::from_bytes(b"/a/\xff"));
        assert_eq!(SafePath::new(raw), Err(Refusal::Path));
        let ok = SafePath::new(Path::new("/run/user/1000/x-1/.git")).unwrap();
        assert_eq!(ok.as_str(), "/run/user/1000/x-1/.git");
        assert_eq!(ok.as_path(), Path::new("/run/user/1000/x-1/.git"));
    }

    // A listing is `origin NUL key [NL value] NUL` per entry.
    fn entry(origin: &str, key: &str, value: Option<&str>) -> String {
        match value {
            Some(v) => format!("{origin}\0{key}\n{v}\0"),
            None => format!("{origin}\0{key}\0"),
        }
    }

    #[test]
    fn check_origins_accepts_file_and_command_line_only() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("gitconfig");
        std::fs::write(&cfg, "").unwrap();
        let line = |origin: &str| entry(origin, "core.x", Some("v"));
        let file = format!("file:{}", cfg.display());
        assert_eq!(check_origins(&line(&file), &[], None), Ok(()));
        assert_eq!(check_origins(&line("command line:"), &[], None), Ok(()));
        let both = format!("{}{}", line(&file), line("command line:"));
        assert_eq!(check_origins(&both, &[], None), Ok(()));
        assert_eq!(
            check_origins(&entry(&file, "core.bare", None), &[], None),
            Ok(())
        );
        for other in ["standard input:", "blob:abc", "bogus"] {
            let r = check_origins(&line(other), &[], None);
            assert_eq!(r, Err(OriginError::Source), "{other}");
        }
        let cut = "file:/x\0core.x";
        assert_eq!(check_origins(cut, &[], None), Err(OriginError::Malformed));
    }

    // Review W5: an empty listing is not "nothing to check", and a relative
    // file origin has no place to be judged.
    #[test]
    fn empty_listing_and_relative_origin_refused() {
        assert_eq!(check_origins("", &[], None), Err(OriginError::Malformed));
        assert_eq!(check_origins("\0", &[], None), Err(OriginError::Malformed));
        let rel = entry("file:rel/config", "core.x", Some("v"));
        assert_eq!(check_origins(&rel, &[], None), Err(OriginError::Relative));
    }

    #[test]
    fn origin_inside_writable_place_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(work.join("cfg"), "").unwrap();
        std::fs::write(home.join("cfg"), "").unwrap();
        std::os::unix::fs::symlink(work.join("cfg"), home.join("link")).unwrap();
        let line = |p: &Path| entry(&format!("file:{}", p.display()), "core.x", Some("v"));
        let writable = [work.clone()];
        let check = |p: &Path| check_origins(&line(p), &writable, None);
        assert_eq!(check(&work.join("cfg")), Err(OriginError::Writable));
        assert_eq!(check(&home.join("link")), Err(OriginError::Writable));
        assert_eq!(check(&home.join("cfg")), Ok(()));
    }

    // Review W5: an include whose file does not exist yet is silently skipped,
    // so the PATH it names is judged too, not only the files that loaded.
    #[test]
    fn include_paths_judged_by_their_value() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let writable = [work.clone()];
        let origin = "command line:";
        let check = |key: &str, value: &str, home: Option<&Path>| {
            check_origins(&entry(origin, key, Some(value)), &writable, home)
        };
        let planted = work.join("later.cfg").display().to_string();
        let fine = home.join("fine.cfg").display().to_string();
        for key in [
            "include.path",
            "INCLUDE.path",
            "includeIf.gitdir:/home/u/.path",
            "includeif.hasconfig:remote.*.url:*.example.com.path",
        ] {
            assert_eq!(
                check(key, &planted, None),
                Err(OriginError::Writable),
                "{key}"
            );
            assert_eq!(
                check(key, "rel/x.cfg", None),
                Err(OriginError::Relative),
                "{key}"
            );
            assert_eq!(check(key, "", None), Err(OriginError::Relative), "{key}");
            assert_eq!(check(key, &fine, None), Ok(()), "{key}");
        }
        assert_eq!(
            check("include.path", "~/x.cfg", None),
            Err(OriginError::Unjudgeable)
        );
        assert_eq!(check("include.path", "~/x.cfg", Some(&home)), Ok(()));
        let in_work = check("include.path", "~/x.cfg", Some(&work));
        assert_eq!(in_work, Err(OriginError::Writable));
        assert_eq!(check("core.pathish", "rel", None), Ok(()));
        assert_eq!(check("include.pathx", "rel", None), Ok(()));
    }

    // S1h (design 11.7): git reads a relative `include.path` against the
    // directory of the file that holds it. It is judged there like any path.
    #[test]
    fn a_relative_include_path_is_judged_against_the_including_files_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(home.join("sub")).unwrap();
        std::fs::write(work.join("x.cfg"), "").unwrap();
        std::os::unix::fs::symlink(&work, home.join("link")).unwrap();
        let writable = [work.clone()];
        let from = format!("file:{}", home.join(".gitconfig").display());
        let check = |origin: &str, key: &str, value: &str| {
            check_origins(&entry(origin, key, Some(value)), &writable, Some(&home))
        };
        for key in ["include.path", "includeIf.gitdir:/x/.path"] {
            assert_eq!(check(&from, key, "extra.inc"), Ok(()), "{key}");
            assert_eq!(check(&from, key, "sub/extra.inc"), Ok(()), "{key}");
            assert_eq!(check(&from, key, "link/x.cfg"), Err(OriginError::Writable));
            for bad in ["../work/x.cfg", "~bob/x"] {
                let r = check(&from, key, bad);
                assert_eq!(r, Err(OriginError::Unjudgeable), "{bad}");
            }
            assert_eq!(check(&from, key, ""), Err(OriginError::Relative));
        }
        // a command-line include has no file to be relative to
        let cli = check("command line:", "include.path", "extra.inc");
        assert_eq!(cli, Err(OriginError::Relative));
    }

    // S1i (judgment day round 4): a path that cannot be resolved is refused,
    // not taken as it is, and a `~/` include cannot climb out of the home.
    #[test]
    fn a_path_that_cannot_be_resolved_is_refused_not_taken_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let writable = [work.clone()];
        let line = |p: &Path| entry(&format!("file:{}", p.display()), "core.x", Some("v"));
        // A link to a file a worker can create later, in its own place.
        std::os::unix::fs::symlink(work.join("later"), home.join("dangling")).unwrap();
        let r = check_origins(&line(&home.join("dangling")), &writable, None);
        assert_eq!(r, Err(OriginError::Unresolved), "dangling link");
        // A link loop.
        std::os::unix::fs::symlink(home.join("b"), home.join("a")).unwrap();
        std::os::unix::fs::symlink(home.join("a"), home.join("b")).unwrap();
        let r = check_origins(&line(&home.join("a")), &writable, None);
        assert_eq!(r, Err(OriginError::Unresolved), "link loop");
        // The same two as an include path value.
        for bad in ["dangling", "a"] {
            let value = home.join(bad).display().to_string();
            let listing = entry("command line:", "include.path", Some(&value));
            let r = check_origins(&listing, &writable, Some(&home));
            assert_eq!(r, Err(OriginError::Unresolved), "include {bad}");
        }
        // A path that only does not exist yet is fine (its folder is judged).
        let fresh = home.join("not/yet.cfg");
        assert_eq!(check_origins(&line(&fresh), &writable, None), Ok(()));
    }

    #[test]
    fn a_tilde_include_may_not_climb_out_of_the_home() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let writable = [work.clone()];
        for value in ["~/../work/later.cfg", "~/a/../../work/later.cfg", "~/.."] {
            let listing = entry("command line:", "include.path", Some(value));
            let r = check_origins(&listing, &writable, Some(&home));
            assert_eq!(r, Err(OriginError::Unjudgeable), "{value}");
        }
        // A name that only holds two dots is not a climb.
        let ok = entry("command line:", "include.path", Some("~/a..b/x.cfg"));
        assert_eq!(check_origins(&ok, &writable, Some(&home)), Ok(()));
    }

    // Round 6: the refused path comes back with the reason, exactly.
    #[test]
    fn check_origins_at_gives_the_reason_and_the_path_that_was_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (work, home) = (dir.path().join("work"), dir.path().join("home"));
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let writable = [work.clone()];
        let at = |raw: &str, home: Option<&Path>| check_origins_at(raw, &writable, home);
        let include = |value: &str| entry("command line:", "include.path", Some(value));
        let refused = |why, path: &str| Err((why, PathBuf::from(path)));
        assert_eq!(at("", None), refused(OriginError::Malformed, ""));
        assert_eq!(
            at("file:/x\0core.x", None),
            refused(OriginError::Malformed, "")
        );
        let rel = entry("file:rel/config", "core.x", Some("v"));
        assert_eq!(at(&rel, None), refused(OriginError::Relative, "rel/config"));
        let blob = entry("blob:abc", "core.x", Some("v"));
        assert_eq!(at(&blob, None), refused(OriginError::Source, "blob:abc"));
        for value in ["~bob/x", "~/../y", "a/../b"] {
            let r = at(&include(value), Some(&home));
            assert_eq!(r, refused(OriginError::Unjudgeable, value), "{value}");
        }
        let r = at(&include("~/x.cfg"), None);
        assert_eq!(r, refused(OriginError::Unjudgeable, "~/x.cfg"));
        assert_eq!(at(&include(""), None), refused(OriginError::Relative, ""));
        // A writable include is shown as the absolute path that was judged.
        let r = at(&include("~/x.cfg"), Some(&work));
        assert_eq!(r, Err((OriginError::Writable, work.join("x.cfg"))));
        let planted = work.join("later.cfg");
        let r = at(&include(planted.to_str().unwrap()), None);
        assert_eq!(r, Err((OriginError::Writable, planted)));
        // The listing's own file that cannot be resolved.
        let dangling = home.join("dangling");
        std::os::unix::fs::symlink(work.join("later"), &dangling).unwrap();
        let line = entry(&format!("file:{}", dangling.display()), "core.x", Some("v"));
        assert_eq!(at(&line, None), Err((OriginError::Unresolved, dangling)));
    }

    fn file<'a>(files: &'a [(PathBuf, String)], name: &str) -> &'a str {
        let hit = files.iter().find(|(p, _)| p == Path::new(name));
        &hit.unwrap_or_else(|| panic!("{name} missing in {files:?}"))
            .1
    }

    #[test]
    fn store_files_have_no_alternates_and_no_haves() {
        let push = check_url("git@example.com:o/r.git").unwrap();
        let files = store_files(&url(), Some(&push), false);
        let names: Vec<&Path> = files.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(names, [Path::new("HEAD"), Path::new("config")]);
        assert_eq!(file(&files, "HEAD"), "ref: refs/heads/lbx\n");
        let config = file(&files, "config");
        assert!(
            config.contains("\trepositoryformatversion = 0\n\tbare = true\n"),
            "{config}"
        );
        assert!(
            config.contains("[remote \"lbx\"]\n\turl = \"https://example.com/o/r.git\"\n"),
            "{config}"
        );
        assert!(
            config.contains("\tpushurl = \"git@example.com:o/r.git\"\n"),
            "{config}"
        );
        assert!(!config.contains("objectformat") && !config.contains("alternate"));
        let bare = store_files(&url(), None, false);
        assert!(!file(&bare, "config").contains("pushurl"));
    }

    // 3.12: a `config --local` read of the repo names the file, follows no
    // include and leaves the global files out; the hooks pin and hardening of
    // every jailed call come first.
    #[test]
    fn the_origin_read_is_pinned_to_the_repo_config_without_includes() {
        let dir = gd();
        let argv = origin_urls_argv(&dir);
        let at = pos(&argv, "config");
        assert_eq!(
            argv[at..],
            [
                "config",
                "--no-includes",
                "--file",
                "/home/u/repo/.git/config",
                "--get-all",
                "remote.origin.url"
            ]
        );
        assert!(argv.starts_with(&base(&dir)));
        assert_eq!(
            object_format_argv(&dir)[pos(&object_format_argv(&dir), "rev-parse")..],
            ["rev-parse", "--show-object-format"]
        );
        let branch = remote_branch_argv(&dir, "feat/x").unwrap();
        assert_eq!(
            branch[pos(&branch, "rev-parse")..],
            [
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/remotes/origin/feat/x^{commit}"
            ]
        );
        assert_eq!(remote_branch_argv(&dir, "-f"), Err(Refusal::Branch));
    }

    // Judgment day (S1i, both judges): the jailed import runs in the user's
    // repo, so it must not start a detached `gc` or `maintenance` that outlives
    // it, as `NET_HARDENING` keeps from the unjailed steps.
    #[test]
    fn the_jailed_import_disables_auto_gc_and_maintenance() {
        let argv = import_argv(&gd(), &scratch(), "feat/x").unwrap();
        let fetch = pos(&argv, "fetch");
        for setting in ["gc.auto=0", "maintenance.auto=false"] {
            let at = argv
                .windows(2)
                .position(|w| w[0] == "-c" && w[1] == setting)
                .unwrap_or_else(|| panic!("{setting} missing in {argv:?}"));
            assert!(at < fetch, "{setting} must come before fetch: {argv:?}");
        }
        // Both are also in the unjailed hardening, so the two sides agree.
        for setting in ["gc.auto=0", "maintenance.auto=false"] {
            assert!(NET_HARDENING.contains(&setting));
        }
    }

    #[test]
    fn repack_runs_in_the_store_under_the_hardened_base_and_opens_no_connection() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let argv = repack_argv(&store);
        assert_eq!(argv[argv.len() - 4..], ["repack", "-a", "-d", "-q"]);
        assert_eq!(argv[..argv.len() - 4], net_base(&store));
        assert!(argv.contains(&"protocol.allow=never".to_owned()));
        assert!(argv.contains(&"--git-dir=/s/abc".to_owned()));
    }

    #[test]
    fn store_files_sha256_format() {
        let files = store_files(&url(), None, true);
        let config = file(&files, "config");
        assert!(config.contains("repositoryformatversion = 1"), "{config}");
        assert!(
            config.contains("[extensions]\n\tobjectformat = sha256\n"),
            "{config}"
        );
        let sha1 = store_files(&url(), None, false);
        assert!(!file(&sha1, "config").contains("extensions"));
    }

    #[test]
    fn set_tip_argv_updates_only_the_tip_ref_of_a_checked_branch() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let argv = set_tip_argv(&store, "feat/x", SHA).unwrap();
        let tail = &argv[argv.len() - 3..];
        assert_eq!(
            tail,
            [
                "update-ref",
                "refs/lbx/tip/79b4cc554b80dca6f3dc57a8b275ba7a8b7b6f54608ce21dd90e5874c491c19d",
                SHA
            ]
        );
        assert!(argv.contains(&"--git-dir=/s/abc".to_owned()));
        assert_eq!(set_tip_argv(&store, "-x", SHA), Err(Refusal::Branch));
        assert_eq!(set_tip_argv(&store, "main", "zz"), Err(Refusal::Sha));
        assert_eq!(set_tip_argv(&store, "a..b", SHA), Err(Refusal::Branch));
    }

    const SHA2: &str = "9f8e7d6c5b4a39281706f5e4d3c2b1a09f8e7d6c";

    #[test]
    fn ls_remote_asks_for_head_and_the_one_branch() {
        let s = scratch();
        let argv = ls_remote_argv(&s, "feat/x").unwrap();
        assert_eq!(argv[argv.len() - 2..], ["HEAD", "refs/heads/feat/x"]);
        assert!(pos(&argv, "--end-of-options") < pos(&argv, REMOTE));
        let other = ls_remote_argv(&s, "main").unwrap();
        assert_eq!(other.last().unwrap(), "refs/heads/main");
        assert_eq!(ls_remote_argv(&s, "-f"), Err(Refusal::Branch));
        assert_eq!(ls_remote_argv(&s, "refs/heads/x"), Err(Refusal::Branch));
    }

    #[test]
    fn heads_probe_lists_heads_and_exits_2_when_there_are_none() {
        let s = scratch();
        let argv = heads_probe_argv(&s);
        assert!(argv.iter().any(|w| w == "--heads"));
        assert!(argv.iter().any(|w| w == "--exit-code"));
        assert_eq!(argv.last().unwrap(), REMOTE);
        assert!(pos(&argv, "--end-of-options") < pos(&argv, REMOTE));
    }

    #[test]
    fn remote_tip_reads_only_the_exact_branch_line() {
        let listing = format!(
            "ref: refs/heads/main\tHEAD\n{SHA}\tHEAD\n{SHA2}\trefs/heads/feat/x\n{SHA}\trefs/heads/feat/xy\n"
        );
        assert_eq!(remote_tip(&listing, "feat/x").as_deref(), Some(SHA2));
        assert_eq!(remote_tip(&listing, "feat/xy").as_deref(), Some(SHA));
        assert_eq!(remote_tip(&listing, "feat"), None);
        assert_eq!(remote_tip(&listing, "main"), None);
        let forged = "zz\trefs/heads/b\n";
        assert_eq!(remote_tip(forged, "b"), None);
        assert_eq!(remote_tip("", "b"), None);
    }

    #[test]
    fn tips_are_listed_and_parsed_as_object_names_only() {
        let argv = tips_argv(&scratch());
        assert_eq!(
            argv[argv.len() - 3..],
            ["for-each-ref", "--format=%(objectname)", "refs/lbx/tip/"]
        );
        assert_eq!(
            parse_tips(&format!("{SHA}\n{SHA2}\n")),
            Ok(vec![SHA.to_owned(), SHA2.to_owned()])
        );
        assert_eq!(parse_tips(""), Ok(Vec::new()));
        assert_eq!(parse_tips(&format!("{SHA}\n--all\n")), Err(Refusal::Sha));
    }

    #[test]
    fn export_argv_packs_revs_from_stdin_to_stdout_in_the_jail_base() {
        let argv = export_argv(&gd());
        assert_eq!(
            argv[argv.len() - 3..],
            ["pack-objects", "--revs", "--stdout"]
        );
        assert!(pos(&argv, "--no-pager") < pos(&argv, "pack-objects"));
        assert!(argv.iter().any(|a| a.starts_with("core.hooksPath=")));
    }

    #[test]
    fn export_input_is_the_pinned_sha_then_not_and_the_tips() {
        let tips = [SHA2.to_owned()];
        assert_eq!(
            export_input(SHA, &tips).unwrap(),
            format!("{SHA}\n--not\n{SHA2}\n").into_bytes()
        );
        assert_eq!(
            export_input(SHA, &[]).unwrap(),
            format!("{SHA}\n").into_bytes()
        );
        assert_eq!(export_input("--all", &tips), Err(Refusal::Sha));
        assert_eq!(export_input(SHA, &["-x".to_owned()]), Err(Refusal::Sha));
    }

    #[test]
    fn store_outgoing_counts_in_the_store_above_the_remote_tip_or_the_store_tips() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let above = store_outgoing_argv(&store, SHA, "feat/x", Some(SHA2)).unwrap();
        assert_eq!(
            above[above.len() - 5..],
            ["rev-list", SHA, "--not", SHA2, "--"]
        );
        assert!(above.contains(&"--git-dir=/s/abc".to_owned()));
        let tip = tip_ref("feat/x").unwrap();
        let new = store_outgoing_argv(&store, SHA, "feat/x", None).unwrap();
        assert_eq!(
            new[new.len() - 6..],
            [
                "rev-list".to_owned(),
                SHA.to_owned(),
                "--not".to_owned(),
                format!("--exclude={tip}"),
                "--glob=refs/lbx/tip/*".to_owned(),
                "--".to_owned()
            ]
        );
        assert_eq!(
            store_outgoing_argv(&store, "--all", "x", None),
            Err(Refusal::Sha)
        );
        assert_eq!(
            store_outgoing_argv(&store, SHA, "x", Some("-x")),
            Err(Refusal::Sha)
        );
        assert_eq!(
            store_outgoing_argv(&store, SHA, "-x", None),
            Err(Refusal::Branch)
        );
    }

    #[test]
    fn a_hostile_head_symref_or_sha_is_not_a_default_or_a_tip() {
        for name in ["--upload-pack=x", "a..b", "a b", "x;rm", "-x", "a\u{1b}[2J"] {
            let listing = format!("ref: refs/heads/{name}\tHEAD\n{SHA}\tHEAD\n");
            assert_eq!(remote_default(&listing), None, "{name:?}");
        }
        assert_eq!(remote_head("--all\tHEAD\n"), None);
        assert_eq!(remote_head(&format!("{SHA};x\tHEAD\n")), None);
    }

    #[test]
    fn store_outgoing_count_only_adds_count() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let list = store_outgoing_argv(&store, SHA, "x", Some(SHA2)).unwrap();
        let count = store_outgoing_count_argv(&store, SHA, "x", Some(SHA2)).unwrap();
        let mut with = list.clone();
        with.insert(list.len() - 4, "--count".to_owned());
        assert_eq!(count, with);
    }

    #[test]
    fn remote_head_reads_the_head_line_sha() {
        let listing = format!("ref: refs/heads/main\tHEAD\n{SHA}\tHEAD\n{SHA2}\trefs/heads/x\n");
        assert_eq!(remote_head(&listing).as_deref(), Some(SHA));
        assert_eq!(remote_head("zz\tHEAD\n"), None);
    }

    #[test]
    fn index_pack_is_strict_and_writes_the_index_where_told() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let idx = SafePath::new(Path::new("/s/abc/incoming/e-1.idx")).unwrap();
        let pack = SafePath::new(Path::new("/s/abc/incoming/e-1.pack")).unwrap();
        let argv = index_pack_argv(&store, &idx, &pack, 4096);
        assert_eq!(
            argv[argv.len() - 6..],
            [
                "index-pack",
                "--strict",
                "--max-input-size=4096",
                "-o",
                "/s/abc/incoming/e-1.idx",
                "/s/abc/incoming/e-1.pack"
            ]
        );
        assert!(argv.contains(&"--git-dir=/s/abc".to_owned()));
    }

    #[test]
    fn the_checks_after_install_name_the_pinned_sha_and_the_tips() {
        let store = SafePath::new(Path::new("/s/abc")).unwrap();
        let rp = rev_parse_commit_argv(&store, SHA).unwrap();
        assert_eq!(
            rp[rp.len() - 4..],
            [
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{SHA}^{{commit}}")
            ]
        );
        // The tips are one glob, not a list: the argv does not grow with them.
        let walk = closure_argv(&store, SHA).unwrap();
        assert_eq!(
            walk[walk.len() - 6..],
            [
                "rev-list",
                "--objects",
                "--quiet",
                SHA,
                "--not",
                "--glob=refs/lbx/tip/*"
            ]
        );
        assert_eq!(rev_parse_commit_argv(&store, "-x"), Err(Refusal::Sha));
        assert_eq!(closure_argv(&store, "-x"), Err(Refusal::Sha));
    }
}
