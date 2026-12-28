//! The check half of a run (design D21): the path policy for the exact bytes
//! of a safe command, against the shell's real directory. The disk work runs
//! on the blocking pool under a bound; a failure or timeout is a refusal.

use std::os::unix::ffi::OsStrExt;
use std::{
    ffi::OsStr,
    io::Read as _,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use ignore::{WalkBuilder, gitignore::Gitignore};
use tokio::{sync::mpsc, time::timeout};

use crate::{
    app::{RunEvent, RunScope},
    core::{
        ai::{
            chat::{
                approval::{BROAD_ROOT, GIT_CONFIG_RISK, NOT_ALLOWED, OUTSIDE_ROOT},
                engine::CallId,
            },
            tools::{
                exec::{Verb, parse_for},
                paths::{
                    PathVerdict, SecretRoots, Want, is_excluded_name, is_git_secret, resolve_exec,
                },
            },
        },
        layout::PaneId,
    },
    runtime::tools::{ToolEnv, fs::load_roots},
};

/// Longest the disk work of one check may take.
pub const TIMEOUT: Duration = Duration::from_secs(2);
pub const TIMED_OUT: &str = "the path check did not finish in time";
const NO_ROOTS: &str = "the secret locations cannot be read";
/// Why a search does not run on its own: its folder holds more entries than
/// the check looks at.
pub const TOO_LARGE: &str = "the folder is too large to check";
/// Why a read or search verb does not run on its own: an explicit path is not
/// a regular file (a FIFO would block the pane, a device or a socket is no
/// file; a folder is an error for the read verbs and fine for a search). It is
/// a test at check time, not a guarantee: the file can be swapped before the
/// command runs (the same window as the `.git/config` and symlink checks).
pub const NOT_A_FILE: &str = "a path in the command is not a regular file";
/// The most entries the check of a `grep -r` or an `rg` looks at.
pub const MAX_SEARCHED: usize = 5_000;
/// Why an `rg` does not run on its own: a folder or an ignore file below
/// what it searches cannot be read, so what it would read is not known.
pub const UNCHECKED: &str = "a folder in the search cannot be checked";
/// Why an `rg` does not run on its own: an ignore file it may read has a
/// `!` line, which can make it read hidden files. The installed `rg` may
/// apply its ignore files apart from the walker of the check, so any such
/// line asks, whatever the walker yields.
pub const UNIGNORED: &str = "an ignore file may let the search read hidden files";

/// What the check reads from the process: the same environment the read tools
/// judge paths by.
pub fn process_env() -> ToolEnv {
    ToolEnv {
        home: std::env::var_os("HOME"),
        xdg_config_home: std::env::var_os("XDG_CONFIG_HOME"),
        xdg_data_home: std::env::var_os("XDG_DATA_HOME"),
        origin: PathBuf::from("/"),
        drives: None,
        drive_grant: None,
    }
}

/// Starts the checks of runs and sends their answers to the event loop.
pub struct Checker {
    env: ToolEnv,
    tx: mpsc::Sender<(PaneId, RunEvent)>,
}

impl Checker {
    pub fn new(env: ToolEnv, tx: mpsc::Sender<(PaneId, RunEvent)>) -> Self {
        Self { env, tx }
    }

    /// Checks `command` for `pane` against `cwd` on the blocking pool and
    /// sends exactly one answer. Returns at once; needs a tokio runtime.
    pub fn start(
        &self,
        pane: PaneId,
        call: CallId,
        cwd: PathBuf,
        command: String,
        scope: RunScope,
    ) {
        let (env, tx) = (self.env.clone(), self.tx.clone());
        tokio::spawn(async move {
            let work = move || check(&env, call, cwd, &command, &scope);
            let event = within(TIMEOUT, call, work).await;
            let _ = tx.send((pane, event)).await;
        });
    }

    /// Whether `found` and `shown` are one folder, links followed, read on
    /// the blocking pool: a stalled mount holds a thread, never the loop. The
    /// app stops waiting on its own, so there is no bound here.
    pub fn compare_folders(&self, pane: PaneId, call: CallId, found: PathBuf, shown: PathBuf) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let (one, other) = (found.clone(), shown);
            let work = move || match (one.canonicalize(), other.canonicalize()) {
                (Ok(one), Ok(other)) => one == other,
                _ => false,
            };
            let same = tokio::task::spawn_blocking(work).await.unwrap_or(false);
            let event = RunEvent::Folders { call, found, same };
            let _ = tx.send((pane, event)).await;
        });
    }
}

/// Parses `command` again (the same bytes the app routed, for the engine of
/// `scope`: a local one gets the base tier only) and judges every
/// path it touches against `cwd`, the shell's real directory, and against
/// the chat's root in `scope`. The answer carries `cwd` and, for a `cd`, the
/// real directory it goes to.
///
/// In order: a cloud chat whose root is HOME or `/` runs nothing on its own
/// ([`BROAD_ROOT`]); then, path by path, a refused path, a git setting a
/// search is given, a walk (`find` or a search) that reaches a secret root,
/// or a search that would read a sensitive file below the folder it walks,
/// is [`NOT_ALLOWED`], a searched folder with more than [`MAX_SEARCHED`]
/// entries is [`TOO_LARGE`], an `rg` whose walk meets a folder or an ignore
/// file it cannot read is [`UNCHECKED`], and an `rg` that may read an
/// ignore file with a `!` line is [`UNIGNORED`]; last, a path the command
/// acts on outside the root is [`OUTSIDE_ROOT`]; a git command in a
/// repository whose config can run a program is [`GIT_CONFIG_RISK`]. Each one opens the prompt;
/// only [`NOT_ALLOWED`] counts toward the pause, [`TOO_LARGE`],
/// [`UNCHECKED`] and [`UNIGNORED`] do not.
pub fn check(
    env: &ToolEnv,
    call: CallId,
    cwd: PathBuf,
    command: &str,
    scope: &RunScope,
) -> RunEvent {
    let refused = |reason| RunEvent::Refused { call, reason };
    match parse_for(command, scope.local) {
        Ok(safe) => check_parsed(env, call, cwd, safe, scope),
        Err(fallback) => refused(fallback.why),
    }
}

/// [`check`] for a command already parsed, whatever table accepted it.
pub(crate) fn check_parsed(
    env: &ToolEnv,
    call: CallId,
    cwd: PathBuf,
    safe: crate::core::ai::tools::exec::SafeCommand<'_>,
    scope: &RunScope,
) -> RunEvent {
    let refused = |reason| RunEvent::Refused { call, reason };
    let Ok(roots) = load_roots(env) else {
        return refused(NO_ROOTS);
    };
    let Ok(root) = scope.root.canonicalize() else {
        return refused(OUTSIDE_ROOT);
    };
    // HOME or a folder that holds it, `/` among them (L14).
    if scope.cloud && roots.home().starts_with(&root) {
        return refused(BROAD_ROOT);
    }
    let rg = RgFlags::of(safe.as_str());
    let (mut cd_target, mut outside) = (None, false);
    for target in safe.targets() {
        let PathVerdict::Allowed(real) = resolve_exec(&roots, &cwd, target.input, target.want)
        else {
            return refused(NOT_ALLOWED);
        };
        // A search reads a file it is given like a read does: a git setting
        // is refused, by the name it is given or the file it reaches.
        let reads = matches!(
            safe.verb(),
            Verb::Grep
                | Verb::Rg
                | Verb::Cat
                | Verb::Head
                | Verb::Tail
                | Verb::Wc
                | Verb::GitStatus
                | Verb::GitLog
                | Verb::GitDiff
        );
        if reads && (is_git_secret(Path::new(target.input)) || is_git_secret(&real)) {
            return refused(NOT_ALLOWED);
        }
        // A FIFO, a device or a socket may block the pane or never end. The
        // read verbs take files only; a search also takes a folder to walk.
        // A missing path never gets here: it does not resolve.
        let walks = matches!(safe.verb(), Verb::Grep | Verb::Rg);
        if (walks || matches!(safe.verb(), Verb::Cat | Verb::Head | Verb::Tail | Verb::Wc))
            && target.want == Want::Home
            && std::fs::metadata(&real)
                .is_ok_and(|meta| !(meta.is_file() || (walks && meta.is_dir())))
        {
            return refused(NOT_A_FILE);
        }
        if target.confined && !real.starts_with(&root) {
            outside = true;
        } else if target.searched
            && let Err(reason) = searchable(&roots, &real, safe.verb(), rg)
        {
            return refused(reason);
        }
        if safe.verb() == Verb::Cd {
            cd_target = Some(real);
        }
    }
    if outside {
        return refused(OUTSIDE_ROOT);
    }
    // The repository's own config can make git run a program (design D5).
    let git = matches!(safe.verb(), Verb::GitStatus | Verb::GitLog | Verb::GitDiff);
    if git && !config_is_inert(&cwd, std::env::var_os("PATH")) {
        return refused(GIT_CONFIG_RISK);
    }
    RunEvent::Checked {
        call,
        cwd,
        cd_target,
    }
}

/// Whether `verb` may walk `real`, a resolved path, on its own. No secret
/// root may lie at or below it: `find` would list its names, a search would
/// read its files. `find` lists names only, so an ordinary name such as
/// `.env` does not stop it. A search also reads every file it walks, so none
/// may be sensitive by name, position or as a git setting: `grep -r` reads
/// every entry, hidden ones too; `rg` reads what its own walker yields (see
/// [`rg_walk`]), as its flags in `rg` bound it. Links are not
/// followed, as no verb follows them below its arguments. More than
/// [`MAX_SEARCHED`] entries are not looked through. A search refuses a FIFO,
/// a socket or a device inside the folder, as it does one named as a target.
fn searchable(
    roots: &SecretRoots,
    real: &Path,
    verb: Verb,
    rg: RgFlags,
) -> Result<(), &'static str> {
    if roots.holds_root(real) {
        return Err(NOT_ALLOWED);
    }
    if !real.is_dir() {
        return Ok(());
    }
    match verb {
        Verb::Grep => grep_walk(roots, real),
        Verb::Rg => rg_walk(roots, real, rg),
        // These name files, never a folder to walk (`cat dir` is an error).
        Verb::Cd
        | Verb::Pwd
        | Verb::Ls
        | Verb::Tree
        | Verb::Find
        | Verb::Cat
        | Verb::Head
        | Verb::Tail
        | Verb::Wc
        | Verb::GitStatus
        | Verb::GitLog
        | Verb::GitDiff
        | Verb::Version => Ok(()),
    }
}

/// Whether a search would read something it must not: an entry that is
/// sensitive by name, by position or as a git setting.
fn sensitive(roots: &SecretRoots, path: &Path, name: &OsStr) -> bool {
    is_excluded_name(&name.to_string_lossy()) || is_git_secret(path) || !roots.judge_real(path)
}

/// The walk of `grep -r`: every entry below `real`, hidden ones too, as
/// grep reads no ignore file. A folder it cannot read is skipped, as grep
/// cannot read it either. A FIFO, a socket or a device among them is
/// [`NOT_A_FILE`]: grep may open it and block.
fn grep_walk(roots: &SecretRoots, real: &Path) -> Result<(), &'static str> {
    let (mut queue, mut seen) = (vec![real.to_path_buf()], 0usize);
    while let Some(dir) = queue.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_SEARCHED {
                return Err(TOO_LARGE);
            }
            let path = entry.path();
            if sensitive(roots, &path, &entry.file_name()) {
                return Err(NOT_ALLOWED);
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                queue.push(path);
            } else if !kind.is_file() && !kind.is_symlink() {
                return Err(NOT_A_FILE);
            }
        }
    }
    Ok(())
}

/// The walk of `rg`, with ripgrep's own walker set as `rg` sets it by
/// default, so it yields what `rg` would read: hidden entries skipped;
/// `.ignore`, `.rgignore`, `.gitignore`, `.git/info/exclude`, the global git
/// excludes and the ignore files of the folders above all honoured, a
/// `.gitignore` only inside a git repository; links not followed; down to
/// the command's `--max-depth`. A folder or an ignore file it cannot read is
/// [`UNCHECKED`]. A FIFO, a socket or a device it yields is [`NOT_A_FILE`],
/// as `rg` would open it.
///
/// The installed `rg` may be older than this walker and apply some ignore
/// patterns apart from it, so the walker is not trusted to know which
/// hidden file a `!` line lets back in: any `!` line in the global excludes,
/// in the ignore files of the folders above `real` or in those of any
/// folder below it, ignored or not ([`plain_walk`]), is [`UNIGNORED`]. A type (`-t`, `-T`) can let a hidden
/// file back in too (`rg -t sh` reads `.bashrc`), and this walker's type
/// definitions may differ from the installed `rg`'s, so with a type every
/// hidden file is judged as well; hidden folders stay skipped, as a type
/// never matches a folder.
fn rg_walk(roots: &SecretRoots, real: &Path, rg: RgFlags) -> Result<(), &'static str> {
    let (global, error) = Gitignore::global();
    if error.is_some() {
        return Err(UNCHECKED);
    }
    if global.num_whitelists() > 0 {
        return Err(UNIGNORED);
    }
    for dir in real.ancestors().skip(1) {
        unignored(dir)?;
    }
    plain_walk(roots, real, rg)?;
    let mut walk = WalkBuilder::new(real);
    walk.hidden(!rg.typed)
        .parents(true)
        .ignore(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(true)
        .follow_links(false)
        .add_custom_ignore_filename(".rgignore")
        .max_depth(rg.depth);
    if rg.typed {
        walk.filter_entry(|entry| {
            let folder = entry.file_type().is_some_and(|kind| kind.is_dir());
            entry.depth() == 0 || !folder || !entry.file_name().as_encoded_bytes().starts_with(b".")
        });
    }
    let mut seen = 0usize;
    for entry in walk.build() {
        let Ok(entry) = entry else {
            return Err(UNCHECKED);
        };
        if entry.error().is_some() {
            return Err(UNCHECKED);
        }
        // The folder itself was judged as a path of the command.
        if entry.depth() == 0 {
            continue;
        }
        seen += 1;
        if seen > MAX_SEARCHED {
            return Err(TOO_LARGE);
        }
        if sensitive(roots, entry.path(), entry.file_name()) {
            return Err(NOT_ALLOWED);
        }
        if entry
            .file_type()
            .is_some_and(|kind| !kind.is_file() && !kind.is_dir() && !kind.is_symlink())
        {
            return Err(NOT_A_FILE);
        }
    }
    Ok(())
}

/// The most entries [`plain_walk`] looks at; more is [`UNCHECKED`].
const MAX_PLAIN: usize = 100_000;

/// The walk of `rg` without its ignore files: an older installed `rg` may
/// enter a folder the walker of [`rg_walk`] ignores, so every non-hidden
/// entry down to the command's `--max-depth` is judged, and so are hidden
/// files with a type. Hidden folders are skipped, as `rg` skips them
/// without `--hidden`, and links are not followed. Each folder's ignore
/// files are read for a `!` line ([`UNIGNORED`]). A folder that cannot be
/// read, or more than [`MAX_PLAIN`] entries, is [`UNCHECKED`].
fn plain_walk(roots: &SecretRoots, real: &Path, rg: RgFlags) -> Result<(), &'static str> {
    let (mut queue, mut seen) = (vec![(real.to_path_buf(), 0usize)], 0usize);
    while let Some((dir, depth)) = queue.pop() {
        unignored(&dir)?;
        if rg.depth.is_some_and(|most| depth >= most) {
            continue;
        }
        let entries = std::fs::read_dir(&dir).map_err(|_| UNCHECKED)?;
        for entry in entries {
            let entry = entry.map_err(|_| UNCHECKED)?;
            seen += 1;
            if seen > MAX_PLAIN {
                return Err(UNCHECKED);
            }
            let (path, name) = (entry.path(), entry.file_name());
            let folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let hidden = name.as_encoded_bytes().starts_with(b".");
            if hidden && (folder || !rg.typed) {
                continue;
            }
            if sensitive(roots, &path, &name) {
                return Err(NOT_ALLOWED);
            }
            if folder {
                queue.push((path, depth + 1));
            }
        }
    }
    Ok(())
}

/// The ignore files `rg` reads in a folder, as paths below it.
const IGNORE_FILES: [&str; 4] = [".ignore", ".rgignore", ".gitignore", ".git/info/exclude"];
/// The longest ignore file the check reads; a longer one is [`UNCHECKED`].
const MAX_IGNORE_BYTES: u64 = 1 << 20;

/// [`UNIGNORED`] when an ignore file `rg` reads in `dir` holds an
/// exception: a line that starts with `!` after optional spaces. One that
/// cannot be read or is too long is [`UNCHECKED`] (fail closed); a missing
/// one, or one that is no regular file, is fine, as `rg` reads neither.
fn unignored(dir: &Path) -> Result<(), &'static str> {
    for name in IGNORE_FILES {
        let path = dir.join(name);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(error) => match error.kind() {
                std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory => continue,
                _ => return Err(UNCHECKED),
            },
        };
        if !meta.is_file() {
            continue;
        }
        if meta.len() > MAX_IGNORE_BYTES {
            return Err(UNCHECKED);
        }
        let text = std::fs::read(&path).map_err(|_| UNCHECKED)?;
        let exception = text
            .split(|&b| b == b'\n')
            .any(|line| line.trim_ascii_start().starts_with(b"!"));
        if exception {
            return Err(UNIGNORED);
        }
    }
    Ok(())
}

/// The flags of an `rg` command that change what it reads.
#[derive(Clone, Copy, Default)]
struct RgFlags {
    /// The value of the last `--max-depth`, as `rg` takes the last one;
    /// `None` when there is none or it does not read as a number (an
    /// unbounded walk is the safe side).
    depth: Option<usize>,
    /// A `-t` or `-T` is given.
    typed: bool,
}

impl RgFlags {
    /// The flags of `command`, a command the grammar accepted. The grammar
    /// keeps a quoted word whole, with no quote inside, and never lets one
    /// start with a dash, so a flag is always a whole unquoted word, and no
    /// allowed bundle of short flags holds `t` or `T`. For any other verb
    /// the flags are not read.
    fn of(command: &str) -> Self {
        let words = words(command);
        if words.first() != Some(&"rg") {
            return Self::default();
        }
        let depth = words
            .iter()
            .rposition(|&word| word == "--max-depth")
            .and_then(|at| words.get(at + 1))
            .and_then(|value| value.trim_matches(['\'', '"']).parse().ok());
        let typed = words.iter().any(|&word| word == "-t" || word == "-T");
        Self { depth, typed }
    }
}

/// The words of a command the grammar accepted, quoted ones with their
/// quotes: words are split by one space, and a quoted word runs to its
/// closing quote.
fn words(command: &str) -> Vec<&str> {
    let bytes = command.as_bytes();
    let (mut words, mut i) = (Vec::new(), 0);
    while i < bytes.len() {
        let end = match bytes[i] {
            quote @ (b'\'' | b'"') => bytes[i + 1..]
                .iter()
                .position(|&b| b == quote)
                .map_or(bytes.len(), |n| i + n + 2),
            _ => bytes[i..]
                .iter()
                .position(|&b| b == b' ')
                .map_or(bytes.len(), |n| i + n),
        };
        words.push(&command[i..end.min(bytes.len())]);
        i = end + 1;
    }
    words
}

/// The most bytes of the config listing the gate reads.
const CONFIG_CAP: u64 = 64 * 1024;

/// Whether a config key is inert: git never runs a program because of it
/// (design D5). An allow-list: `core.*` only for the plain repository keys,
/// the URLs and refs of a remote, the tracking of a branch, the identity and
/// the object format. Git lowercases the section and the variable.
pub fn inert_key(key: &str) -> bool {
    let Some((section, rest)) = key.split_once('.') else {
        return false;
    };
    match (section, rest.rsplit_once('.')) {
        ("core", None) => matches!(
            rest,
            "repositoryformatversion"
                | "filemode"
                | "bare"
                | "logallrefupdates"
                | "ignorecase"
                | "precomposeunicode"
                | "symlinks"
        ),
        ("user", None) => matches!(rest, "name" | "email"),
        ("extensions", None) => rest == "objectformat",
        ("remote", Some((name, var))) => {
            !name.is_empty() && matches!(var, "url" | "fetch" | "pushurl")
        }
        ("branch", Some((name, var))) => {
            !name.is_empty() && matches!(var, "remote" | "merge" | "rebase")
        }
        _ => false,
    }
}

/// Whether every key of the config of the repository holding `dir` is
/// [`inert_key`]. Git lists only that repository's own file (`--local`, no
/// includes, so `include.path` shows up as a key); the user's global and the
/// system config are never read, so they stay trusted. Anything that goes
/// wrong (no repository, a broken file, git missing, too long a listing) is
/// `false`: the command asks.
pub fn config_is_inert(dir: &Path, path: Option<std::ffi::OsString>) -> bool {
    let Some(out) = hardened_git(
        dir,
        path.clone(),
        &[
            "config",
            "--local",
            "--no-includes",
            "--name-only",
            "-z",
            "--list",
        ],
        CONFIG_CAP,
    ) else {
        return false;
    };
    let keys_inert = out
        .split(|&b| b == 0)
        .filter(|key| !key.is_empty())
        .all(|key| std::str::from_utf8(key).is_ok_and(inert_key));
    keys_inert && !has_submodules(dir, path)
}

/// The most bytes of the index listing the gate reads (about 100 000 files).
const INDEX_CAP: u64 = 8 * 1024 * 1024;

/// Whether each of `names` is a ref of the repository holding `dir` and leads
/// to a commit, so that no id and no file of the git folder is meant. Fails
/// closed.
pub fn refs_are_commits(dir: &Path, path: Option<std::ffi::OsString>, names: &[String]) -> bool {
    let args = [
        "for-each-ref",
        "--format=%(refname) %(objecttype) %(*objecttype)",
    ];
    let Some(out) = hardened_git(dir, path, &args, INDEX_CAP) else {
        return false;
    };
    let Ok(refs) = std::str::from_utf8(&out) else {
        return false;
    };
    names.iter().all(|name| {
        // git looks in its folder first: `ORIG_HEAD`, `AUTO_MERGE`...
        let pseudo =
            name.ends_with("HEAD") || name.bytes().all(|b| b.is_ascii_uppercase() || b == b'_');
        // And takes this for an object, whatever ref has the name.
        let id = matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit());
        let full = ["", "refs/", "refs/tags/", "refs/heads/", "refs/remotes/"]
            .map(|at| format!("{at}{name}"));
        let mut found = (refs.lines())
            .map(|line| line.split(' ').collect::<Vec<_>>())
            .filter(|words| full.iter().any(|full| words[0] == full))
            .peekable();
        !pseudo
            && !id
            && found.peek().is_some()
            && found.all(|words| matches!(words[1..], ["commit", _] | ["tag", "commit"]))
    })
}

/// Whether no file of the repository holding `dir`, in its index or in any
/// commit, has a name that `secret` says. Fails closed.
pub fn history_is_clean(
    dir: &Path,
    path: Option<std::ffi::OsString>,
    secret: &dyn Fn(&Path) -> bool,
) -> bool {
    let listings: [&[&str]; 2] = [
        &[
            "log",
            "--all",
            // A merge lists no file without it.
            "-m",
            "--no-renames",
            "--name-only",
            "--pretty=format:",
            "-z",
        ],
        &["ls-files", "-z", "--", ":/"],
    ];
    // A replacement is shown in the place of what the history lists.
    let replaced = ["for-each-ref", "--count=1", "refs/replace"];
    let none = hardened_git(dir, path.clone(), &replaced, INDEX_CAP);
    none.is_some_and(|out| out.is_empty())
        && listings.iter().all(|args| {
            hardened_git(dir, path.clone(), args, INDEX_CAP).is_some_and(|out| {
                out.split(|&b| b == 0 || b == b'\n')
                    .filter(|name| !name.is_empty())
                    .all(|name| !secret(Path::new(std::ffi::OsStr::from_bytes(name))))
            })
        })
}

/// Whether the repository holding `dir` has a gitlink in its index (mode
/// 160000) or a `.gitmodules` at its top. `git status` and `git diff --stat`
/// start a child git in each submodule worktree, and that child reads the
/// submodule's own config, which this gate does not list. So any gitlink asks.
/// Fails closed: an index listing that cannot be read whole counts as one.
fn has_submodules(dir: &Path, path: Option<std::ffi::OsString>) -> bool {
    let top = dir.ancestors().find(|up| up.join(".git").exists());
    if top.is_none_or(|top| top.join(".gitmodules").exists()) {
        return true;
    }
    let Some(out) = hardened_git(
        dir,
        path,
        &["ls-files", "--stage", "-z", "--", ":/"],
        INDEX_CAP,
    ) else {
        return true;
    };
    out.split(|&b| b == 0)
        .any(|record| record.starts_with(b"160000 "))
}

/// Runs `git args` in `dir` with a cleared environment (the global and the
/// system config off) and returns its whole stdout. `None` when git cannot
/// start, fails, or prints more than `cap` bytes.
fn hardened_git(
    dir: &Path,
    path: Option<std::ffi::OsString>,
    args: &[&str],
    cap: u64,
) -> Option<Vec<u8>> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .envs(path.map(|path| ("PATH", path)))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|pipe| pipe.take(cap + 1).read_to_end(&mut out));
    let whole = read.is_some_and(|read| read.is_ok()) && out.len() as u64 <= cap;
    if !whole {
        let _ = child.kill();
    }
    let done = child.wait().is_ok_and(|status| status.success());
    (whole && done).then_some(out)
}

/// Runs `work` on the blocking pool for at most `bound`. A check that is too
/// slow, or whose thread dies, is refused; the thread itself cannot be
/// stopped, but nothing waits for it.
pub async fn within(
    bound: Duration,
    call: CallId,
    work: impl FnOnce() -> RunEvent + Send + 'static,
) -> RunEvent {
    match timeout(bound, tokio::task::spawn_blocking(work)).await {
        Ok(Ok(event)) => event,
        _ => RunEvent::Refused {
            call,
            reason: TIMED_OUT,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::tools::exec::LOCAL_ASKS;
    use std::fs;

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        for sub in ["home/dev/app", "home/.ssh", "srv/data"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        Fixture {
            home: root.join("home"),
            _dir: dir,
        }
    }

    fn env(home: Option<&Path>) -> ToolEnv {
        ToolEnv {
            drives: Default::default(),
            drive_grant: None,
            home: home.map(|h| h.as_os_str().to_owned()),
            xdg_config_home: None,
            xdg_data_home: None,
            origin: PathBuf::from("/"),
        }
    }

    /// A local engine whose root is `/`: every path is in the root, so the
    /// path policy alone decides, as before the root rule.
    fn anywhere() -> RunScope {
        RunScope {
            root: PathBuf::from("/"),
            cloud: false,
            local: true,
        }
    }

    fn run(f: &Fixture, cwd: &str, command: &str) -> RunEvent {
        check(
            &env(Some(&f.home)),
            CallId(4),
            f.home.join(cwd),
            command,
            &anywhere(),
        )
    }

    fn reason(event: &RunEvent) -> Option<&'static str> {
        match event {
            RunEvent::Refused { reason, .. } => Some(reason),
            RunEvent::Checked { .. }
            | RunEvent::NotRun { .. }
            | RunEvent::Probe { .. }
            | RunEvent::Resume { .. }
            | RunEvent::Folders { .. } => None,
        }
    }

    // S3.8: the answer carries the checked cwd and the resolved cd target.
    #[test]
    fn a_safe_command_is_checked_against_the_real_cwd_and_answers_with_it() {
        let f = fixture();
        assert_eq!(
            run(&f, "dev", "ls app"),
            RunEvent::Checked {
                call: CallId(4),
                cwd: f.home.join("dev"),
                cd_target: None,
            }
        );
        assert_eq!(
            run(&f, "dev", "cd app"),
            RunEvent::Checked {
                call: CallId(4),
                cwd: f.home.join("dev"),
                cd_target: Some(f.home.join("dev/app")),
            }
        );
        assert!(matches!(
            run(&f, "dev", "rg -n foo app"),
            RunEvent::Checked { .. }
        ));
    }

    #[test]
    fn a_path_outside_home_runs_unless_it_is_secret() {
        let f = fixture();
        let data = f.home.parent().unwrap().join("srv/data");
        let cd = format!("cd {}", data.display());
        assert!(matches!(run(&f, "dev", &cd), RunEvent::Checked { .. }));
        assert!(reason(&run(&f, "dev", "cd ../.ssh")).is_some());
        assert!(reason(&run(&f, "dev", "cd ~/.ssh")).is_some());
        assert!(reason(&run(&f, ".ssh", "ls")).is_some(), "the cwd itself");
    }

    #[test]
    fn ls_and_cd_go_outside_home_but_tree_and_a_search_do_not() {
        let f = fixture();
        let srv = f.home.parent().unwrap().join("srv");
        let abs = |verb: &str, rest: &str| format!("{verb} {}{rest}", srv.display());
        for command in [abs("ls", ""), abs("ls -la", "/data"), abs("cd", "/data")] {
            assert!(
                matches!(run(&f, "dev", &command), RunEvent::Checked { .. }),
                "{command}"
            );
        }
        for command in [
            abs("tree", ""),
            abs("tree -d", "/data"),
            abs("rg foo", "/data"),
        ] {
            assert_eq!(
                reason(&run(&f, "dev", &command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        // Inside HOME the confined verbs still run; the cwd counts for tree.
        assert!(matches!(
            run(&f, "dev", "tree app"),
            RunEvent::Checked { .. }
        ));
        let outside_cwd = check(
            &env(Some(&f.home)),
            CallId(4),
            srv.clone(),
            "tree",
            &anywhere(),
        );
        assert_eq!(reason(&outside_cwd), Some(NOT_ALLOWED));
        let ls_there = check(&env(Some(&f.home)), CallId(4), srv, "ls", &anywhere());
        assert!(matches!(ls_there, RunEvent::Checked { .. }));
    }

    #[test]
    fn a_link_outside_home_into_a_secret_folder_is_refused_for_ls_and_cd() {
        let f = fixture();
        let link = f.home.parent().unwrap().join("srv/to-ssh");
        std::os::unix::fs::symlink(f.home.join(".ssh"), &link).unwrap();
        for verb in ["ls", "ls -la", "cd", "tree"] {
            let command = format!("{verb} {}", link.display());
            assert_eq!(
                reason(&run(&f, "dev", &command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        assert_eq!(reason(&run(&f, "dev", "ls ~/.ssh")), Some(NOT_ALLOWED));
    }

    #[test]
    fn tree_with_a_depth_stays_inside_home_and_dot_dot_cannot_leave_it() {
        let f = fixture();
        let srv = f.home.parent().unwrap().join("srv/data");
        assert!(matches!(
            run(&f, "dev", "tree -L 2 app"),
            RunEvent::Checked { .. }
        ));
        let outside = format!("tree -L 2 {}", srv.display());
        assert_eq!(reason(&run(&f, "dev", &outside)), Some(NOT_ALLOWED));
        // `../..` from dev/ is the folder that holds HOME: outside it.
        assert_eq!(reason(&run(&f, "dev", "tree ../..")), Some(NOT_ALLOWED));
        assert!(matches!(
            run(&f, "dev", "tree .."),
            RunEvent::Checked { .. }
        ));
    }

    #[test]
    fn a_link_inside_home_to_the_outside_is_listed_by_ls_and_cd_not_by_tree() {
        let f = fixture();
        let target = f.home.parent().unwrap().join("srv/data");
        std::os::unix::fs::symlink(&target, f.home.join("dev/out")).unwrap();
        for command in ["ls out", "cd out"] {
            assert!(
                matches!(run(&f, "dev", command), RunEvent::Checked { .. }),
                "{command}"
            );
        }
        assert_eq!(reason(&run(&f, "dev", "tree out")), Some(NOT_ALLOWED));
    }

    // `/proc/self` is lazarobox's own process, not the pane's shell. That is
    // conservative: the shell's own cwd is checked separately.
    #[test]
    fn a_proc_root_path_into_a_secret_folder_is_refused() {
        if !Path::new("/proc/self/root").exists() {
            return;
        }
        let f = fixture();
        let secret = format!("/proc/self/root{}/.ssh", f.home.display());
        for verb in ["ls", "cd", "ls -la"] {
            let command = format!("{verb} {secret}");
            assert_eq!(
                reason(&run(&f, "dev", &command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        // The same prefix on an ordinary folder still resolves and runs.
        let plain = format!("ls /proc/self/root{}/dev", f.home.display());
        assert!(matches!(run(&f, "dev", &plain), RunEvent::Checked { .. }));
    }

    #[test]
    fn a_search_outside_home_and_a_missing_directory_are_refused() {
        let f = fixture();
        assert_eq!(reason(&run(&f, "dev", "rg x ../../srv")), Some(NOT_ALLOWED));
        assert!(reason(&run(&f, "dev", "cd nowhere")).is_some());
    }

    #[test]
    fn the_command_is_parsed_again_and_the_grammar_reason_comes_back() {
        let f = fixture();
        assert_eq!(reason(&run(&f, "dev", "ls *")), Some("shell metacharacter"));
        assert_eq!(
            reason(&run(&f, "dev", "cargo build")),
            Some("not a safe command")
        );
    }

    #[test]
    fn roots_that_cannot_be_loaded_refuse_everything() {
        let f = fixture();
        let none = check(&env(None), CallId(1), f.home.clone(), "pwd", &anywhere());
        assert!(reason(&none).is_some());
        let relative = ToolEnv {
            drives: Default::default(),
            drive_grant: None,
            home: Some("relative".into()),
            ..env(None)
        };
        assert!(
            reason(&check(
                &relative,
                CallId(1),
                f.home.clone(),
                "pwd",
                &anywhere()
            ))
            .is_some()
        );
    }

    fn scope(root: &Path, cloud: bool) -> RunScope {
        RunScope {
            root: root.to_path_buf(),
            cloud,
            local: !cloud,
        }
    }

    /// `command` in `home/<cwd>` for a chat whose root is `home/<root>`.
    fn run_in(f: &Fixture, root: &str, cloud: bool, cwd: &str, command: &str) -> RunEvent {
        let root = f.home.join(root);
        let env = env(Some(&f.home));
        check(
            &env,
            CallId(4),
            f.home.join(cwd),
            command,
            &scope(&root, cloud),
        )
    }

    /// A project below HOME: `dev/proj` with source files, a git folder and
    /// an environment file in `dev/proj/web`.
    fn project(f: &Fixture) {
        for sub in ["dev/proj/src", "dev/proj/web"] {
            fs::create_dir_all(f.home.join(sub)).unwrap();
        }
        git_folder(&f.home.join("dev/proj/.git"), PLAIN_CONFIG);
        fs::write(f.home.join("dev/proj/src/main.rs"), "fn main() {}").unwrap();
        fs::write(f.home.join("dev/proj/web/.env"), "TOKEN=x").unwrap();
    }

    /// What `git init` writes.
    const PLAIN_CONFIG: &str = "[core]\n\trepositoryformatversion = 0\n\tfilemode = true\n\tbare = false\n\tlogallrefupdates = true\n";

    /// A folder git takes for a git folder: `HEAD`, `objects/`, `refs/`,
    /// a config and the sample hooks.
    fn git_folder(dir: &Path, config: &str) {
        for sub in ["objects/info", "refs/heads", "hooks"] {
            fs::create_dir_all(dir.join(sub)).unwrap();
        }
        fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        fs::write(dir.join("config"), config).unwrap();
        fs::write(dir.join("hooks/pre-commit.sample"), "#!/bin/sh\n").unwrap();
    }

    fn checked(event: &RunEvent) -> bool {
        matches!(event, RunEvent::Checked { .. })
    }

    // S1: search and navigation inside the chat's root run on their own, on
    // a local and on a cloud engine.
    #[test]
    fn search_inside_the_root_runs_without_a_prompt() {
        let f = fixture();
        project(&f);
        for cloud in [false, true] {
            for (cwd, command) in [
                ("dev/proj", "rg foo"),
                ("dev/proj", "rg -n foo src"),
                ("dev/proj", "grep -rn foo src"),
                ("dev/proj", "grep foo src/main.rs"),
                ("dev/proj", "find . -name main.rs"),
                ("dev/proj", "tree src"),
            ] {
                let event = run_in(&f, "dev/proj", cloud, cwd, command);
                assert!(checked(&event), "{command} (cloud {cloud}): {event:?}");
            }
        }
    }

    // L22: `cd` and `ls` inside the root still run at once.
    #[test]
    fn cd_and_ls_inside_the_root_still_run() {
        let f = fixture();
        project(&f);
        for cloud in [false, true] {
            assert!(checked(&run_in(&f, "dev/proj", cloud, "dev/proj", "ls")));
            assert!(checked(&run_in(
                &f,
                "dev/proj",
                cloud,
                "dev/proj",
                "ls -la src"
            )));
            assert!(checked(&run_in(
                &f,
                "dev/proj",
                cloud,
                "dev/proj/src",
                "pwd"
            )));
            assert_eq!(
                run_in(&f, "dev/proj", cloud, "dev/proj", "cd src"),
                RunEvent::Checked {
                    call: CallId(4),
                    cwd: f.home.join("dev/proj"),
                    cd_target: Some(f.home.join("dev/proj/src")),
                }
            );
        }
    }

    // L22: a target elsewhere asks: the path argument, or the pane's own
    // directory when the command names none; a bare `cd` goes HOME.
    #[test]
    fn cd_ls_and_search_outside_the_root_ask() {
        let f = fixture();
        project(&f);
        let srv = f.home.parent().unwrap().join("srv/data");
        let outside = [
            ("dev/proj", "cd .."),
            ("dev/proj", "cd"),
            ("dev/proj", "ls ../.."),
            ("dev/proj", &format!("ls {}", srv.display())),
            ("dev/proj", &format!("cd {}", srv.display())),
            ("dev", "ls"),
            ("dev", "tree"),
            ("dev", "find"),
            ("dev/proj", "rg foo .."),
            ("dev/proj", "grep foo ../app"),
        ];
        for (cwd, command) in outside {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, cwd, command)),
                Some(OUTSIDE_ROOT),
                "{command} in {cwd}"
            );
        }
        // With a path inside the root, the pane's directory does not matter.
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev",
            "ls proj/src"
        )));
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev",
            "rg foo proj/src"
        )));
    }

    // Ruling 1: `pwd` reads no file and goes nowhere: it runs at once
    // wherever the pane is, as before; a secret folder is still refused.
    #[test]
    fn pwd_runs_wherever_the_pane_is() {
        let f = fixture();
        project(&f);
        let srv = f.home.parent().unwrap().join("srv/data");
        for cloud in [false, true] {
            assert!(checked(&run_in(&f, "dev/proj", cloud, "dev", "pwd")));
            let env = env(Some(&f.home));
            let root = f.home.join("dev/proj");
            let there = check(&env, CallId(4), srv.clone(), "pwd", &scope(&root, cloud));
            assert!(checked(&there), "{there:?}");
        }
        assert_eq!(
            reason(&run_in(&f, "dev/proj", false, ".ssh", "pwd")),
            Some(NOT_ALLOWED)
        );
    }

    // L32: a git command runs only when the repository's own config is inert
    // (design D5). A plain repository passes; the other git words are not
    // in the grammar and keep the grammar's reason.
    #[test]
    fn only_the_git_rows_run_and_only_in_a_plain_repository() {
        let f = fixture();
        project(&f);
        for command in [
            "git status",
            "git status -s src",
            "git --no-pager log -n 5",
            "git --no-pager diff --stat",
            "git --no-pager diff --name-only --cached",
        ] {
            let got = run_in(&f, "dev/proj", true, "dev/proj", command);
            assert!(checked(&got), "{command}: {got:?}");
            // A local engine asks for every git row.
            let got = run_in(&f, "dev/proj", false, "dev/proj", command);
            assert_eq!(reason(&got), Some(LOCAL_ASKS), "{command}");
        }
        // From a folder below the repository's root the config is the same.
        let got = run_in(&f, "dev/proj", true, "dev/proj/src", "git status");
        assert!(checked(&got), "{got:?}");
        for command in ["git log --oneline", "git diff", "git show", "git push"] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", true, "dev/proj", command)),
                Some("not a safe command"),
                "{command}"
            );
        }
    }

    /// A project below HOME whose git config is `config`.
    fn repo_with(f: &Fixture, config: &str) {
        project(f);
        fs::write(f.home.join("dev/proj/.git/config"), config).unwrap();
    }

    fn git_status(f: &Fixture) -> RunEvent {
        run_in(f, "dev/proj", true, "dev/proj", "git status")
    }

    // D5: a key that can make git run a program asks, with its own reason.
    #[test]
    fn a_config_key_that_can_run_a_program_asks() {
        for risky in [
            "[core]\n\tfsmonitor = /tmp/x\n",
            "[core]\n\tfsmonitor = true\n",
            "[Core]\n\tFsMonitor = /tmp/x\n",
            "[core]\n\tpager = sh\n",
            "[core]\n\thookspath = /x\n",
            "[core]\n\tsshcommand = sh\n",
            "[core]\n\teditor = sh\n",
            "[core]\n\tattributesfile = /x\n",
            "[include]\n\tpath = ../x\n",
            "[includeIf \"gitdir:/\"]\n\tpath = ../x\n",
            "[diff]\n\texternal = /x\n",
            "[diff \"d\"]\n\ttextconv = sh\n",
            "[filter \"f\"]\n\tclean = sh\n",
            "[alias]\n\tstatus = !sh\n",
            "[extensions]\n\tworktreeConfig = true\n",
            "[remote \"o\"]\n\tvcs = x\n",
            "[remote \"o\"]\n\tproxy = x\n",
            "[branch \"m\"]\n\tpushremote = x\n",
            "[user]\n\tsigningkey = x\n",
            "[gpg]\n\tprogram = sh\n",
            "[credential]\n\thelper = sh\n",
            "[url \"x\"]\n\tinsteadOf = y\n",
            "[status]\n\tsubmoduleSummary = true\n",
        ] {
            let f = fixture();
            repo_with(&f, &format!("{PLAIN_CONFIG}{risky}"));
            for cmd in [
                "git status",
                "git --no-pager log -n 5",
                "git --no-pager diff --stat",
            ] {
                let got = run_in(&f, "dev/proj", true, "dev/proj", cmd);
                assert_eq!(reason(&got), Some(GIT_CONFIG_RISK), "{risky:?} {cmd}");
            }
        }
    }

    #[test]
    fn plain_and_allow_listed_config_keys_pass() {
        for config in [
            PLAIN_CONFIG.to_owned(),
            format!(
                "{PLAIN_CONFIG}[core]\n\tignorecase = true\n\tprecomposeunicode = true\n\tsymlinks = true\n"
            ),
            format!(
                "{PLAIN_CONFIG}[remote \"origin\"]\n\turl = git@github.com:a/b.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n\tpushurl = x\n"
            ),
            format!("{PLAIN_CONFIG}[remote \"a.b\"]\n\turl = x\n"),
            format!(
                "{PLAIN_CONFIG}[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n\trebase = true\n"
            ),
            format!("{PLAIN_CONFIG}[user]\n\tname = A\n\temail = a@b.c\n"),
            // `extensions.*` needs repository format 1.
            PLAIN_CONFIG.replace("= 0", "= 1") + "[extensions]\n\tobjectformat = sha1\n",
        ] {
            let f = fixture();
            repo_with(&f, &config);
            let got = git_status(&f);
            assert!(checked(&got), "{config:?}: {got:?}");
        }
    }

    // The user's own global and system config stay out of the listing, so
    // they are trusted: only the repository's can ask.
    #[test]
    fn the_users_global_config_is_not_judged() {
        let f = fixture();
        repo_with(&f, PLAIN_CONFIG);
        fs::write(f.home.join(".gitconfig"), "[core]\n\tfsmonitor = true\n").unwrap();
        let got = git_status(&f);
        assert!(checked(&got), "{got:?}");
    }

    // A config that cannot be read (no repository here, a broken file) is a
    // refusal, never a pass.
    #[test]
    fn a_config_that_cannot_be_listed_asks() {
        let f = fixture();
        project(&f);
        fs::write(f.home.join("dev/proj/.git/config"), "[core\n\t= =\n").unwrap();
        assert_eq!(reason(&git_status(&f)), Some(GIT_CONFIG_RISK));
        let f = fixture();
        fs::create_dir_all(f.home.join("dev/proj")).unwrap();
        assert_eq!(reason(&git_status(&f)), Some(GIT_CONFIG_RISK));
    }

    // The listing is read up to a cap; one over it asks even when every key
    // in it is inert.
    #[test]
    fn a_config_listing_over_the_cap_asks() {
        let mut config = PLAIN_CONFIG.to_owned();
        let mut n = 0;
        while (config.len() as u64) <= 3 * CONFIG_CAP {
            config.push_str(&format!("[remote \"r{n}\"]\n\turl = x\n"));
            n += 1;
        }
        let f = fixture();
        repo_with(&f, &config);
        assert_eq!(reason(&git_status(&f)), Some(GIT_CONFIG_RISK));
        // The same keys under the cap pass.
        let f = fixture();
        repo_with(&f, &format!("{PLAIN_CONFIG}[remote \"r\"]\n\turl = x\n"));
        assert!(checked(&git_status(&f)));
    }

    /// Records a gitlink named `sub` in the index of `dir/.git`.
    fn add_gitlink(dir: &Path) {
        let out = Command::new("git")
            .args([
                "update-index",
                "--add",
                "--cacheinfo",
                "160000,1111111111111111111111111111111111111111,sub",
            ])
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    // A child git runs in every submodule worktree and reads that
    // submodule's own config, which the gate does not list: any gitlink or
    // `.gitmodules` asks, for the three git verbs.
    #[test]
    fn a_repository_with_a_gitlink_or_gitmodules_asks() {
        let commands = [
            "git status",
            "git --no-pager log -n 3 --stat",
            "git --no-pager diff --name-only",
            "git --no-pager diff --stat",
        ];
        let f = fixture();
        repo_with(&f, PLAIN_CONFIG);
        add_gitlink(&f.home.join("dev/proj"));
        for cmd in commands {
            let got = run_in(&f, "dev/proj", true, "dev/proj", cmd);
            assert_eq!(reason(&got), Some(GIT_CONFIG_RISK), "gitlink {cmd}");
        }
        // From a folder below the top the whole repository still counts.
        let got = run_in(&f, "dev/proj", true, "dev/proj/src", "git status");
        assert_eq!(reason(&got), Some(GIT_CONFIG_RISK));
        let f = fixture();
        repo_with(&f, PLAIN_CONFIG);
        fs::write(f.home.join("dev/proj/.gitmodules"), "").unwrap();
        for cmd in commands {
            let got = run_in(&f, "dev/proj", true, "dev/proj", cmd);
            assert_eq!(reason(&got), Some(GIT_CONFIG_RISK), ".gitmodules {cmd}");
        }
    }

    #[test]
    fn a_version_check_needs_no_repository() {
        let f = fixture();
        fs::create_dir_all(f.home.join("dev/proj")).unwrap();
        let got = run_in(&f, "dev/proj", true, "dev/proj", "git --version");
        assert!(checked(&got), "{got:?}");
    }

    #[test]
    fn the_git_paths_are_judged_like_the_read_verbs() {
        let f = fixture();
        repo_with(&f, PLAIN_CONFIG);
        for (command, why) in [
            ("git status web/.env", NOT_ALLOWED),
            ("git --no-pager log -n 5 web/.env", NOT_ALLOWED),
            ("git --no-pager diff --stat .git/config", NOT_ALLOWED),
            ("git status ..", OUTSIDE_ROOT),
        ] {
            let got = run_in(&f, "dev/proj", true, "dev/proj", command);
            assert_eq!(reason(&got), Some(why), "{command}");
        }
        let got = run_in(&f, "dev/proj", true, "dev/proj", "git status src");
        assert!(checked(&got), "{got:?}");
    }

    // S2: a sensitive path stays refused, and a search that would read one
    // below the folder it walks does not run on its own either.
    #[test]
    fn a_search_of_a_sensitive_path_is_refused() {
        let f = fixture();
        project(&f);
        for command in [
            "grep TOKEN web/.env",
            "rg TOKEN web/.env",
            "grep -r TOKEN web",
            "grep -rn url .git",
            "grep -r url .",
            "ls ~/.ssh",
        ] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, "dev/proj", command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        // rg skips hidden files by default; `--hidden` is not allowed.
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev/proj",
            "rg TOKEN web"
        )));
        // A secret folder whose real path is below the searched one.
        std::os::unix::fs::symlink(f.home.join("dev/proj/src"), f.home.join(".aws")).unwrap();
        assert_eq!(
            reason(&run_in(&f, "dev/proj", false, "dev/proj", "rg foo")),
            Some(NOT_ALLOWED)
        );
    }

    #[test]
    fn a_recursive_grep_of_a_folder_too_large_to_check_asks() {
        let f = fixture();
        let big = f.home.join("dev/big");
        fs::create_dir_all(&big).unwrap();
        for n in 0..=MAX_SEARCHED {
            fs::write(big.join(n.to_string()), "").unwrap();
        }
        assert_eq!(
            reason(&run_in(&f, "dev/big", false, "dev/big", "grep -r foo .")),
            Some(TOO_LARGE)
        );
        assert!(checked(&run_in(
            &f,
            "dev/big",
            false,
            "dev/big",
            "grep foo 1"
        )));
        // T2b: rg walks the same folder before it runs, under the same cap.
        assert_eq!(
            reason(&run_in(&f, "dev/big", false, "dev/big", "rg foo")),
            Some(TOO_LARGE)
        );
        assert!(checked(&run_in(
            &f, "dev/big", false, "dev/big", "rg foo 1"
        )));
    }

    // T2b: rg skips hidden entries but reads every other file below what it
    // searches. Given a hidden folder, it reads the plain names inside it:
    // `.git/config` may hold a credential, so the search asks (NOT_ALLOWED,
    // the refusal that counts toward the pause).
    #[test]
    fn an_rg_search_that_would_read_a_secret_named_file_asks() {
        let f = fixture();
        project(&f);
        for (cwd, command) in [
            ("dev/proj", "rg url .git"),
            ("dev/proj", "rg -n url src .git"),
            ("dev/proj/.git", "rg url"),
        ] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, cwd, command)),
                Some(NOT_ALLOWED),
                "{command} in {cwd}"
            );
        }
        // Without the git setting the same folder holds nothing secret.
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev/proj",
            "rg url .git/hooks"
        )));
    }

    // A private key or credentials file is not hidden, so the walk meets it:
    // rg would read it, so the search is refused like any secret name.
    #[test]
    fn an_rg_search_over_a_private_key_or_credentials_file_asks() {
        for name in [
            "src/id_ed25519",
            "web/credentials.json",
            "src/server.pem",
            "web/tls.key",
            "web/token.json",
            "src/client_secret_1.json",
            "src/service-account-ci.json",
        ] {
            let f = fixture();
            project(&f);
            fs::write(f.home.join("dev/proj").join(name), "secret").unwrap();
            assert_eq!(
                reason(&run_in(&f, "dev/proj", true, "dev/proj", "rg url")),
                Some(NOT_ALLOWED),
                "{name}"
            );
        }
        let f = fixture();
        project(&f);
        fs::write(f.home.join("dev/proj/src/id_ed25519.pub"), "ssh-ed25519 x").unwrap();
        fs::write(f.home.join("dev/proj/src/server.pem.txt"), "x").unwrap();
        assert!(checked(&run_in(&f, "dev/proj", true, "dev/proj", "rg url")));
    }

    // T2b: find lists the names below what it walks: a secret root there,
    // `~/.ssh` here, asks (NOT_ALLOWED), as for grep and rg.
    #[test]
    fn find_over_a_secret_root_asks() {
        let f = fixture();
        project(&f);
        for (cwd, command) in [
            ("", "find . -name x"),
            ("", "find"),
            ("dev/proj", "find ~ -maxdepth 2"),
            ("dev", "find .. -type f"),
        ] {
            let event = check(
                &env(Some(&f.home)),
                CallId(4),
                f.home.join(cwd),
                command,
                &scope(&f.home, false),
            );
            assert_eq!(reason(&event), Some(NOT_ALLOWED), "{command} in {cwd:?}");
        }
    }

    // T2b (A2): an explicit file a search reads is judged like a read: a git
    // setting is NOT_ALLOWED, by name or through a link.
    #[test]
    fn a_search_of_an_explicit_git_setting_is_refused() {
        let f = fixture();
        project(&f);
        let proj = f.home.join("dev/proj");
        std::os::unix::fs::symlink(proj.join(".git/config"), proj.join("cfg")).unwrap();
        std::os::unix::fs::symlink(proj.join(".git"), proj.join("g")).unwrap();
        for command in [
            "rg url .git/config",
            "grep url .git/config",
            "rg url cfg",
            "grep -n url cfg",
            "grep url g/config",
            "rg url src g/config",
        ] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, "dev/proj", command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        assert_eq!(
            reason(&run_in(
                &f,
                "dev/proj",
                false,
                "dev/proj/.git",
                "grep url config"
            )),
            Some(NOT_ALLOWED)
        );
        // Other files in the git folder are no setting.
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev/proj",
            "grep ref .git/HEAD"
        )));
    }

    // T2c-fix: a `!` line in an ignore file can make rg read a hidden file
    // it would skip, and the installed rg may apply the ignore files apart
    // from the walker, so any `!` line asks (UNIGNORED, which never counts
    // toward the pause). The ignore files of the folders above count too.
    #[test]
    fn an_ignore_file_with_an_exception_makes_rg_ask() {
        for (file, text) in [
            (".ignore", "!.env\n"),
            (".rgignore", "target/\n!web/.env\n"),
            (".gitignore", "!.env\n"),
            (".git/info/exclude", "!.env\n"),
        ] {
            let f = fixture();
            project(&f);
            fs::create_dir_all(f.home.join("dev/proj/.git/info")).unwrap();
            fs::write(f.home.join("dev/proj").join(file), text).unwrap();
            for command in ["rg url", "rg -n url web"] {
                assert_eq!(
                    reason(&run_in(&f, "dev/proj", false, "dev/proj", command)),
                    Some(UNIGNORED),
                    "{command} with {file}"
                );
            }
            // grep reads no ignore file and keeps its own rule.
            assert!(checked(&run_in(
                &f,
                "dev/proj",
                false,
                "dev/proj",
                "grep -rn url src"
            )));
        }
    }

    /// A git repository at `home/<at>` for the version-skew cases.
    fn repo(f: &Fixture, at: &str, files: &[(&str, &str)]) {
        let dir = f.home.join(at);
        git_folder(&dir.join(".git"), PLAIN_CONFIG);
        for (path, text) in files {
            let path = dir.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    // T2c-fix (L16 repro): rg 14.1.0 searching from `pkg/` skips the parent
    // slash pattern that the walker applies, so it reads `a/.env` through
    // the `!` line. The `!` line asks, whatever the installed rg does.
    #[test]
    fn a_whitelist_below_a_parent_slash_pattern_asks() {
        let f = fixture();
        repo(
            &f,
            "dev/L16",
            &[
                (".ignore", "pkg/*/.env*\n"),
                ("pkg/a/.gitignore", "!.env\n"),
                ("pkg/a/.env", "T=1\n"),
            ],
        );
        assert_eq!(
            reason(&run_in(&f, "dev/L16", false, "dev/L16/pkg", "rg foo")),
            Some(UNIGNORED)
        );
    }

    // T2c-fix: the same skew with a root `.rgignore`, from `sub/` and with
    // `sub` given from the root.
    #[test]
    fn a_whitelist_below_a_root_rgignore_pattern_asks() {
        let f = fixture();
        repo(
            &f,
            "dev/R",
            &[
                (".rgignore", "sub/keep/.env\n"),
                ("sub/keep/.gitignore", "!.env\n"),
                ("sub/keep/.env", "T=1\n"),
            ],
        );
        for (cwd, command) in [("dev/R/sub", "rg foo"), ("dev/R", "rg foo sub")] {
            assert_eq!(
                reason(&run_in(&f, "dev/R", false, cwd, command)),
                Some(UNIGNORED),
                "{command} in {cwd}"
            );
        }
    }

    // R3: a folder the walker ignores may still be entered by the
    // installed rg, so its ignore files are read too: a `!` line there asks.
    #[test]
    fn a_whitelist_inside_an_ignored_folder_asks() {
        let f = fixture();
        repo(
            &f,
            "dev/P",
            &[
                (".ignore", "pkg/*/\n"),
                ("pkg/a/.gitignore", "!.env\n"),
                ("pkg/a/.env", "T=1\n"),
            ],
        );
        assert_eq!(
            reason(&run_in(&f, "dev/P", false, "dev/P", "rg foo")),
            Some(UNIGNORED)
        );
    }

    // R1: what a folder the walker ignores holds is judged too: with a type,
    // a hidden secret-named file in an ignored `vendor/` is refused.
    #[test]
    fn a_sensitive_entry_inside_an_ignored_folder_is_refused() {
        let f = fixture();
        repo(
            &f,
            "dev/V",
            &[
                (".gitignore", "vendor/\n"),
                ("vendor/lib/.zsh_history", "ls\n"),
                ("src/main.sh", "echo\n"),
            ],
        );
        assert_eq!(
            reason(&run_in(&f, "dev/V", false, "dev/V", "rg -t sh foo")),
            Some(NOT_ALLOWED)
        );
        // Without a type rg skips the hidden file, ignored or not.
        assert!(checked(&run_in(&f, "dev/V", false, "dev/V", "rg foo")));
    }

    // T2c-fix: a type glob lets hidden files back in (`rg -t sh` reads
    // `.bashrc`), so with `-t` or `-T` the hidden files are judged too; the
    // hidden folders stay skipped, as types never match a folder.
    #[test]
    fn rg_with_a_type_judges_hidden_files() {
        let f = fixture();
        project(&f);
        fs::write(f.home.join("dev/proj/.zsh_history"), "ls\n").unwrap();
        for command in ["rg -t sh foo", "rg -T rust foo", "rg -t sh foo web"] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, "dev/proj", command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
        // No hidden file below `src`, and `.git` is still not walked.
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev/proj",
            "rg -t rust foo src"
        )));
        fs::remove_file(f.home.join("dev/proj/.zsh_history")).unwrap();
        fs::remove_file(f.home.join("dev/proj/web/.env")).unwrap();
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            false,
            "dev/proj",
            "rg -t rust foo"
        )));
    }

    // T2c: what rg ignores is not looked at: a gitignored `target/` larger
    // than the cap leaves a plain rg running; grep -r, which reads no ignore
    // file, still walks it.
    #[test]
    fn an_ignored_folder_does_not_count_for_rg() {
        let f = fixture();
        project(&f);
        let target = f.home.join("dev/proj/target");
        fs::create_dir_all(&target).unwrap();
        for n in 0..=MAX_SEARCHED {
            fs::write(target.join(n.to_string()), "").unwrap();
        }
        fs::write(f.home.join("dev/proj/.gitignore"), "target/\n").unwrap();
        for command in ["rg foo", "rg -n foo src web"] {
            let event = run_in(&f, "dev/proj", false, "dev/proj", command);
            assert!(checked(&event), "{command}: {event:?}");
        }
        assert_eq!(
            reason(&run_in(
                &f,
                "dev/proj",
                false,
                "dev/proj",
                "grep -r foo target"
            )),
            Some(TOO_LARGE)
        );
    }

    // T2c: `--max-depth` bounds the walk as it bounds rg.
    #[test]
    fn rg_max_depth_bounds_the_walk() {
        let f = fixture();
        let deep = f.home.join("dev/deep/a");
        fs::create_dir_all(&deep).unwrap();
        for n in 0..=MAX_SEARCHED {
            fs::write(deep.join(n.to_string()), "").unwrap();
        }
        let run = |command| run_in(&f, "dev/deep", false, "dev/deep", command);
        assert!(checked(&run("rg --max-depth 1 foo")));
        assert!(checked(&run("rg --max-depth 1 foo .")));
        assert_eq!(reason(&run("rg foo")), Some(TOO_LARGE));
        assert_eq!(reason(&run("rg --max-depth 2 foo")), Some(TOO_LARGE));
        // A pattern that only looks like the flag bounds nothing.
        assert_eq!(reason(&run("rg 'x --max-depth 1' .")), Some(TOO_LARGE));
    }

    // T2c: a folder the walker cannot read asks (UNCHECKED, which never
    // counts toward the pause).
    #[test]
    fn a_folder_rg_cannot_read_asks() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        project(&f);
        let locked = f.home.join("dev/proj/src/locked");
        fs::create_dir_all(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let readable = fs::read_dir(&locked).is_ok();
        let event = run_in(&f, "dev/proj", false, "dev/proj", "rg url");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            return; // root reads every folder
        }
        assert_eq!(reason(&event), Some(UNCHECKED));
    }

    /// Set in the child process of
    /// [`a_global_exclude_with_an_exception_makes_rg_read_the_hidden_file`]:
    /// the folder its `HOME` and `XDG_CONFIG_HOME` point into.
    const GLOBAL_CHILD: &str = "LBX_RUN_CHECK_GLOBAL_EXCLUDES";

    // T2c: the global git excludes count like rg reads them. The walker reads
    // `HOME` and `XDG_CONFIG_HOME` from the process, so the check runs in a
    // child test process with both pointed at a temporary folder; setting
    // them here would race with the tests running in parallel.
    #[test]
    fn a_global_exclude_with_an_exception_makes_rg_read_the_hidden_file() {
        let name = "a_global_exclude_with_an_exception_makes_rg_read_the_hidden_file";
        let Some(root) = std::env::var_os(GLOBAL_CHILD) else {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().canonicalize().unwrap();
            let test = format!("{}::{name}", module_path!().split_once("::").unwrap().1);
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .args([test.as_str(), "--exact", "--test-threads=1"])
                .env(GLOBAL_CHILD, &root)
                .env("HOME", root.join("home"))
                .env("XDG_CONFIG_HOME", root.join("xdg"))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&out.stdout);
            let err = String::from_utf8_lossy(&out.stderr);
            assert!(out.status.success(), "{text}{err}");
            assert!(text.contains("1 passed"), "the child ran no test: {text}");
            return;
        };
        let root = PathBuf::from(root);
        let f = Fixture {
            _dir: tempfile::tempdir().unwrap(),
            home: root.join("home"),
        };
        for sub in ["home/dev/app", "home/.ssh", "xdg/git"] {
            fs::create_dir_all(root.join(sub)).unwrap();
        }
        project(&f);
        let run = || run_in(&f, "dev/proj", false, "dev/proj", "rg url");
        assert!(checked(&run()), "before the global excludes");
        fs::write(root.join("xdg/git/ignore"), "!.env\n").unwrap();
        assert_eq!(reason(&run()), Some(UNIGNORED));
    }

    // T2b keeps: ignore files without an exception leave rg running, with a
    // hidden `.env` in the tree.
    #[test]
    fn an_ignore_file_without_an_exception_keeps_rg_running() {
        let f = fixture();
        project(&f);
        for (file, text) in [(".ignore", "target/\n"), (".gitignore", "*.log\n# !no\n")] {
            fs::write(f.home.join("dev/proj").join(file), text).unwrap();
        }
        for command in ["rg url", "rg -n url web"] {
            let event = run_in(&f, "dev/proj", false, "dev/proj", command);
            assert!(checked(&event), "{command}: {event:?}");
        }
    }

    // T2b keeps: a plain rg search, a find inside a project, even over a
    // `.env` it only names, and grep -r as before.
    #[test]
    fn plain_searches_inside_a_project_still_run() {
        let f = fixture();
        project(&f);
        fs::write(f.home.join("dev/proj/README.md"), "url").unwrap();
        for command in [
            "rg url",
            "rg -n url src web",
            "find . -name main.rs",
            "find web -name .env",
            "find . -type f -maxdepth 3",
            "grep -rn fn src",
        ] {
            let event = run_in(&f, "dev/proj", false, "dev/proj", command);
            assert!(checked(&event), "{command}: {event:?}");
        }
        for command in ["grep -r TOKEN web", "grep -r url ."] {
            assert_eq!(
                reason(&run_in(&f, "dev/proj", false, "dev/proj", command)),
                Some(NOT_ALLOWED),
                "{command}"
            );
        }
    }

    // L14: under a root that is HOME or `/`, nothing a cloud engine sends
    // runs on its own.
    #[test]
    fn a_cloud_chat_under_a_broad_root_asks() {
        let f = fixture();
        project(&f);
        let env = env(Some(&f.home));
        for root in [f.home.clone(), PathBuf::from("/")] {
            for command in ["ls", "cd src", "pwd", "rg foo"] {
                let event = check(
                    &env,
                    CallId(4),
                    f.home.join("dev/proj"),
                    command,
                    &scope(&root, true),
                );
                assert_eq!(reason(&event), Some(BROAD_ROOT), "{command} under {root:?}");
            }
        }
    }

    // L16: a local engine under a broad root keeps the folder rule: the
    // root holds everything below it.
    #[test]
    fn a_local_chat_under_a_broad_root_runs() {
        let f = fixture();
        project(&f);
        let env = env(Some(&f.home));
        for command in ["ls", "cd src", "rg foo", "find . -name x"] {
            let event = check(
                &env,
                CallId(4),
                f.home.join("dev/proj"),
                command,
                &scope(&f.home, false),
            );
            assert!(checked(&event), "{command}: {event:?}");
        }
        let srv = f.home.parent().unwrap().join("srv/data");
        let event = check(&env, CallId(4), srv, "ls", &scope(&f.home, false));
        assert_eq!(reason(&event), Some(OUTSIDE_ROOT), "outside HOME");
    }

    // S3, L20: mkdir and other commands are no longer checked to run.
    #[test]
    fn mkdir_and_other_commands_are_not_run() {
        let f = fixture();
        for command in ["mkdir x", "mkdir -p app/new", "cargo build"] {
            assert_eq!(
                reason(&run(&f, "dev", command)),
                Some("not a safe command"),
                "{command}"
            );
        }
    }

    // S3b: `cat head tail wc` read files like a search does: the paths are
    // judged for secrets and for the chat's root.
    #[test]
    fn the_read_verbs_judge_every_path_they_are_given() {
        let f = fixture();
        project(&f);
        fs::write(f.home.join(".ssh/id_rsa"), "key").unwrap();
        for verb in ["cat", "head -n 5", "tail -n 5", "wc -l"] {
            for command in [
                format!("{verb} web/.env"),
                format!("{verb} ../../../../etc/passwd"),
                format!("{verb} ~/.ssh/id_rsa"),
                format!("{verb} .git/config"),
            ] {
                let event = run_in(&f, "dev/proj", true, "dev/proj", &command);
                assert!(
                    matches!(reason(&event), Some(NOT_ALLOWED | OUTSIDE_ROOT)),
                    "{command}: {event:?}"
                );
            }
            let ok = format!("{verb} src/main.rs");
            let event = run_in(&f, "dev/proj", true, "dev/proj", &ok);
            assert!(checked(&event), "{ok}: {event:?}");
            // A file of the project below the root, outside the pane's folder.
            let up = format!("{verb} ../src/main.rs");
            assert!(checked(&run_in(&f, "dev/proj", true, "dev/proj/src", &up)));
        }
        // A file inside HOME but outside the chat's root asks.
        fs::write(f.home.join("dev/other.txt"), "x").unwrap();
        let outside = run_in(&f, "dev/proj", true, "dev/proj", "cat ../other.txt");
        assert_eq!(reason(&outside), Some(OUTSIDE_ROOT));
    }

    // S3b: `<program> --version` acts in the pane's folder only.
    #[test]
    fn a_version_check_runs_in_the_root_and_asks_outside_it() {
        let f = fixture();
        project(&f);
        assert!(checked(&run_in(
            &f,
            "dev/proj",
            true,
            "dev/proj",
            "git --version"
        )));
        let outside = run_in(&f, "dev/proj", true, "dev/app", "git --version");
        assert_eq!(reason(&outside), Some(OUTSIDE_ROOT));
    }

    // The check judges the command for the engine of the chat: a local one
    // gets the base tier only, so an Extended command never passes there.
    #[test]
    fn the_check_parses_for_the_engine_of_the_scope() {
        let f = fixture();
        project(&f);
        let local = run_in(&f, "dev/proj", false, "dev/proj", "cat src/main.rs");
        assert_eq!(reason(&local), Some(LOCAL_ASKS));
        assert!(checked(&run_in(
            &f, "dev/proj", false, "dev/proj", "ls src"
        )));
    }

    // One definition of locality: an engine outside the catalog has strict
    // paths (`cloud`) and the base tier (`local`), as `local_tier` says.
    #[test]
    fn an_unknown_engine_parses_as_local_in_the_check() {
        let f = fixture();
        project(&f);
        let unknown = RunScope {
            root: f.home.join("dev/proj"),
            cloud: true,
            local: true,
        };
        let event = check(
            &env(Some(&f.home)),
            CallId(4),
            f.home.join("dev/proj"),
            "cat src/main.rs",
            &unknown,
        );
        assert_eq!(reason(&event), Some(LOCAL_ASKS));
    }

    // S3b: the read verbs read regular files only: a FIFO would block the
    // pane, a device or a socket is no file, a folder is an error.
    #[test]
    fn the_read_verbs_refuse_what_is_not_a_regular_file() {
        let f = fixture();
        project(&f);
        let fifo = f.home.join("dev/proj/pipe");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|s| s.success()), "mkfifo");
        std::os::unix::fs::symlink(&fifo, f.home.join("dev/proj/link")).unwrap();
        for verb in ["cat", "head -n 5", "tail -n 5", "wc -l"] {
            for target in ["pipe", "link", "src"] {
                let command = format!("{verb} {target}");
                let event = run_in(&f, "dev/proj", true, "dev/proj", &command);
                assert_eq!(reason(&event), Some(NOT_A_FILE), "{command}: {event:?}");
            }
        }
        // A search never opens a FIFO either; a folder is fine for it.
        for verb in ["grep x", "rg x"] {
            for target in ["pipe", "./pipe", "link"] {
                let command = format!("{verb} {target}");
                for cloud in [false, true] {
                    let event = run_in(&f, "dev/proj", cloud, "dev/proj", &command);
                    assert_eq!(reason(&event), Some(NOT_A_FILE), "{command}: {event:?}");
                }
            }
            let command = format!("{verb} src");
            let event = run_in(&f, "dev/proj", true, "dev/proj", &command);
            assert!(checked(&event), "{command}: {event:?}");
        }
    }

    // A FIFO inside a folder a search walks is refused too: BSD `grep -r`
    // may open it and block the pane.
    #[test]
    fn a_search_refuses_a_fifo_inside_a_folder_it_walks() {
        let f = fixture();
        project(&f);
        let mkfifo = |path: std::path::PathBuf| {
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.is_ok_and(|s| s.success()), "mkfifo");
        };
        fs::create_dir_all(f.home.join("dev/proj/pipes/deep")).unwrap();
        mkfifo(f.home.join("dev/proj/pipes/pipe"));
        fs::create_dir_all(f.home.join("dev/proj/nested/deep")).unwrap();
        mkfifo(f.home.join("dev/proj/nested/deep/pipe"));
        for command in [
            "grep -r x pipes",
            "grep -r x nested",
            "rg x pipes",
            "rg x nested",
        ] {
            let event = run_in(&f, "dev/proj", true, "dev/proj", command);
            assert_eq!(reason(&event), Some(NOT_A_FILE), "{command}: {event:?}");
        }
        // `rg` does not walk a hidden FIFO, so it has nothing to refuse.
        fs::create_dir_all(f.home.join("dev/proj/quiet")).unwrap();
        mkfifo(f.home.join("dev/proj/quiet/.pipe"));
        let event = run_in(&f, "dev/proj", true, "dev/proj", "rg x quiet");
        assert!(checked(&event), "{event:?}");
        let event = run_in(&f, "dev/proj", true, "dev/proj", "grep -r x quiet");
        assert_eq!(reason(&event), Some(NOT_A_FILE), "{event:?}");
    }

    // `.git/FETCH_HEAD` can hold the URL of a remote with a token, like
    // `.git/config`.
    // A partial clone fetches missing objects while `git log --stat` or
    // `git diff --stat` runs: such a config is never inert, so those commands
    // ask, also in a conversation whose run block the user lifted.
    #[test]
    fn a_partial_clone_config_is_never_inert() {
        for key in [
            "remote.origin.promisor",
            "remote.origin.partialclonefilter",
            "extensions.partialclone",
        ] {
            assert!(!inert_key(key), "{key}");
        }
    }

    #[test]
    fn fetch_head_is_refused_like_the_git_config() {
        let f = fixture();
        project(&f);
        fs::write(
            f.home.join("dev/proj/.git/FETCH_HEAD"),
            "abc\t\thttps://user:token@host/r\n",
        )
        .unwrap();
        std::os::unix::fs::symlink(
            f.home.join("dev/proj/.git/FETCH_HEAD"),
            f.home.join("dev/proj/fh"),
        )
        .unwrap();
        for verb in [
            "cat",
            "head -n 5",
            "tail -n 5",
            "wc -l",
            "grep foo",
            "rg foo",
        ] {
            for target in [".git/FETCH_HEAD", "./.git/../.git/FETCH_HEAD", "fh"] {
                let command = format!("{verb} {target}");
                for cloud in [false, true] {
                    let event = run_in(&f, "dev/proj", cloud, "dev/proj", &command);
                    let extended = ["cat", "head -n 5", "tail -n 5", "wc -l"].contains(&verb);
                    let want = if cloud || !extended {
                        Some(NOT_ALLOWED)
                    } else {
                        Some(LOCAL_ASKS)
                    };
                    assert_eq!(reason(&event), want, "{command} cloud={cloud}");
                }
            }
        }
    }

    // The disk work is bounded: a slow answer becomes a refusal.
    #[tokio::test]
    async fn a_check_that_takes_too_long_is_refused() {
        let slow = within(Duration::from_millis(20), CallId(8), || {
            std::thread::sleep(Duration::from_millis(400));
            RunEvent::Checked {
                call: CallId(8),
                cwd: PathBuf::from("/"),
                cd_target: None,
            }
        })
        .await;
        assert_eq!(
            slow,
            RunEvent::Refused {
                call: CallId(8),
                reason: TIMED_OUT
            }
        );
        let quick = within(Duration::from_secs(5), CallId(9), || RunEvent::Refused {
            call: CallId(9),
            reason: "x",
        })
        .await;
        assert_eq!(reason(&quick), Some("x"));
        assert_eq!(TIMEOUT, Duration::from_secs(2));
    }

    /// A throwaway repository with one commit.
    fn committed() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["commit", "-qm", "a", "--allow-empty"]);
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let done = std::process::Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
    }

    fn a_ref(dir: &Path, name: &str) -> bool {
        refs_are_commits(dir, std::env::var_os("PATH"), &[name.to_owned()])
    }

    // git looks for these in its own folder before any branch of the name,
    // and takes 40 or 64 hex digits for an object.
    #[test]
    fn a_name_git_reads_as_something_else_is_no_ref() {
        let dir = committed();
        let ids = ["a".repeat(40), "B1".repeat(32)];
        let others = ["ORIG_HEAD", "x/HEAD", "AUTO_MERGE"].map(str::to_owned);
        for name in ids.iter().chain(&others) {
            git(
                dir.path(),
                &["update-ref", &format!("refs/heads/{name}"), "HEAD"],
            );
            assert!(!a_ref(dir.path(), name), "{name}");
        }
        git(dir.path(), &["branch", "abcd1234"]);
        for name in ["main", "abcd1234", "refs/heads/main"] {
            assert!(a_ref(dir.path(), name), "{name}");
        }
    }

    #[test]
    fn a_history_with_a_replacement_is_not_taken_for_clean() {
        let dir = committed();
        git(dir.path(), &["commit", "-qm", "b", "--allow-empty"]);
        let clean = || history_is_clean(dir.path(), std::env::var_os("PATH"), &|_| false);
        assert!(clean());
        git(dir.path(), &["replace", "HEAD", "HEAD~1"]);
        assert!(!clean());
    }
}
