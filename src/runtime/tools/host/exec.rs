//! `run_command` in the host. A call is judged here BEFORE the user is asked
//! (no jail, root policy, folder, allow-list, staged changes, a run already
//! going), and judged again after the `y`, because the disk and the chat may
//! have changed while the prompt was open. Nothing here starts a process: the
//! spawn core is `runner.rs`.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    fs::{self, File},
    os::{
        fd::OwnedFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::Value;

pub(super) mod shell;

use super::{
    Outcome, ToolHost, ToolStatus, TurnScope, Work, ended,
    files::lock,
    gate::{CHAT_BUSY, RunGate},
};
use crate::core::ai::chat::approval::NOTE_MARK;
use crate::core::ai::chat::engine::{CallId, StreamEvent};
use crate::core::width::cut;
use crate::runtime::chat::{elf_search_dirs, read_head, read_loader};
use crate::runtime::tools::changes;
use crate::{
    core::ai::{
        chat::approval::{ApprovalAsk, SCRIPT_SHOWN, script_line},
        jail::{
            BUSY_WORD, ELF_HEAD_BYTES, Interpreter, JailSpec, JailSupport, NOT_ENFORCED_MARKER,
            SETUP_WORD, SYSTEM_WORD, parse_shebang,
        },
        orchestra::commands::{Ran, RanEnd},
        sanitize::visible,
        toolchain::{
            Layout, Refusal, SYSTEM_RX, Started, Vars, cache_target, env::scrub, private_grants,
            toolchain_spec_listed,
        },
        tools::{
            Call, ToolError,
            allow::{self, Program, RunError, RunRequest, parse_run},
            label,
            manifest::{self, Fault},
            mcp::refusal_text,
            paths::{REFUSED, SecretRoots, plain_below, plain_relative},
            registry::Family,
            run::RunOutcome,
            stage::{StageKey, State},
        },
    },
    runtime::caches::{self, Private},
    runtime::tools::{
        ToolEnv,
        fs::load_roots,
        integrity::{Change, Kind},
        locked, new_nonce,
        open::{fd_path, hold_beneath},
        runner::{Job, LiveSink, Uncontained, Unreported, containment, run_jailed_live},
        scratch::Scratch,
        stage::Stages,
    },
};

/// The refusal of a run on a system with no Landlock jail (design D18).
pub(super) const NO_JAIL: &str = "commands need the Linux sandbox (Landlock ABI 3+)";
/// Says how to go on, so a small model retries after proposing (#439).
pub(super) const PROPOSE_FIRST: &str = "staged changes are not proposed: propose them first with propose_batch, then call this tool again";
pub(super) const IN_REVIEW: &str = "a batch is waiting for the user's review";
/// A worker's command before its own batch was applied (W6).
const NOT_APPLIED: &str = "your changes are not applied: stage them and propose them first with propose_batch; a command runs only after the user applied your batch";
/// Text the prompt could not show exactly as it will run.
const UNSHOWABLE: &str = "command cannot be shown safely";
/// `arg` without the invisible marks of an emoji: a variation selector
/// (U+FE0F) after an emoji, and a zero-width joiner between two. Anywhere else
/// they stay, and count as characters the user would not see.
fn without_emoji_marks(arg: &str) -> String {
    let emoji = |c: char| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f300}'..='\u{1faff}');
    let chars: Vec<char> = arg.chars().collect();
    let at = |i: usize| chars.get(i).copied();
    let marked = |i: usize| at(i).is_some_and(emoji);
    let selector = |i: usize| at(i) == Some('\u{fe0f}') && i > 0 && marked(i - 1);
    let joiner = |i: usize| {
        at(i) == Some('\u{200d}') && i > 0 && (marked(i - 1) || selector(i - 1)) && marked(i + 1)
    };
    let kept = (0..chars.len()).filter(|&i| !selector(i) && !joiner(i));
    kept.map(|i| chars[i]).collect()
}
/// More script text than [`SCRIPT_SHOWN`].
const TOO_LONG: &str = "the scripts this would run are too long to show whole (over 2000 characters), so they cannot be approved: ask the user to run it in a terminal";
const FOLDER_CHANGED: &str =
    "the folder of the command changed after the question: nothing ran; call run_command again";
const COULD_NOT: &str = "could not run";
const NOT_FOUND: &str = "the program was not found on the PATH";
const PROGRAM_PANE: &str = "program not allowed: use cargo, npm, pnpm, yarn, bun, pytest, go or python3 -m pytest; to run another command, ask the user with run_in_pane";
const NO_SANDBOX: &str = "the sandbox could not be built for this run";
const NOT_ENFORCED: &str = "the Linux sandbox could not be applied";
const NO_PACKAGE: &str = "run it from the folder that has package.json";
const PROTECTIONS_CHANGED: &str = "the protections of this system changed after the question: nothing ran; call run_command again";
/// The most characters of the reason the line below shows.
const REASON_SHOWN: usize = 120;

/// What the user and the model are told when a run cannot be contained.
fn uncontained(why: &str) -> String {
    format!(
        "this system does not allow the extra protections ({}): .git stays writable, package caches are shared between projects, this system's services (Docker, D-Bus) stay reachable and a process the command leaves behind may outlive it",
        cut(&visible(why), REASON_SHOWN)
    )
}

/// What the user and the model are told when nothing runs because the
/// containment could not be set up.
fn not_set_up(why: &str) -> String {
    format!(
        "the sandbox could not be set up here: {}; nothing ran. Run the command in a pane, or report this.",
        // Twice the note's room: a reason can carry advice and a path.
        cut(&visible(why), 2 * REASON_SHOWN)
    )
}

/// Added to a result that shows a write the read-only places stopped.
pub(super) const LOCKED_NOTE: &str = "note: .git and .lzr are read-only inside the sandbox, so a step that writes hooks or git config fails or is skipped; run it in a pane if you need it";

const LOCK_NOTE: &str = "note: another program holds a lock on the project folder, .lzr or .git: lazarobox did not wait for it, so a folder it made there may stay";
const PARTIAL_NOTE: &str = "note: this project has too many folders to search them all for git folders the command may have changed";

/// A cache is told from this size on, so that none is said to hold 0 MB.
const SAID_FROM: u64 = 1_000_000;
/// A cache of more than this is told again.
const BIG_CACHE: u64 = 1_000_000_000;

const COLD_CACHE_NOTE: &str =
    "note: this project's own cache does not have these packages yet; run once with network";

/// What a package manager prints when it needs a download it cannot make.
const OFFLINE_SIGNS: [&str; 11] = [
    "ENOTCACHED",
    "ERR_PNPM_NO_OFFLINE",
    "--offline",
    "ENOTFOUND",
    "EAI_AGAIN",
    "ENETUNREACH",
    "Could not resolve host",
    "no such host",
    "Temporary failure in name resolution",
    "Network is unreachable",
    "failed to download",
];

const GO_DOWNLOAD_NOTE: &str = "note: in the shared module cache a command cannot add a new module host: run `go mod download` in a pane, then run this again";

pub(super) const SERVICES_NOTE: &str = "note: the sandbox hides this system's service sockets (Docker, podman, D-Bus), which may be why this step failed; run it in a pane";
/// What a tool that found no service prints.
const SERVICE_SIGNS: [&str; 6] = [
    "docker.sock",
    "podman.sock",
    "Cannot connect to the Docker daemon",
    "failed to connect to the docker API",
    "system_bus_socket",
    "Could not find a valid Docker environment",
];

pub(super) const NO_CACHES: &str =
    "the private package caches of this project could not be set up: nothing ran";

const PACKAGE_CHANGED: &str = "package.json changed after the question; ask again";
/// The most bytes of `package.json` read to find its scripts.
const PACKAGE_MAX: u64 = 256 * 1024;
// Why the scripts of a `package.json` cannot be shown as they will run.
const NOT_JSON: &str =
    "package.json cannot be parsed as JSON in UTF-8, so its scripts cannot be shown: nothing ran";
const NOT_STRICT: &str =
    "package.json is not strict JSON (comment, trailing comma, BOM or bad UTF-8): nothing ran";
const REPEATED: &str = "package.json repeats a key at the top level or in scripts, so what bun would run cannot be shown: nothing ran";
const NOT_PLAIN: &str =
    "package.json is a link or not a regular file, so its scripts cannot be shown: nothing ran";
const TOO_BIG: &str = "package.json is over 256 KiB, so its scripts cannot be shown: nothing ran";
const UNREADABLE: &str = "package.json cannot be read, so its scripts cannot be shown: nothing ran";
const WORKSPACE: &str = "bun install and add in a workspace run scripts of its packages without showing them: add --ignore-scripts";
// What the script block of an ask says when more runs than it can show.
const INSTALL_NOTE: &str =
    "workspace: any scripts of its root and other packages run too and are not shown";
const PNPM_NOTE: &str =
    "workspace: pnpm may install first, running scripts of the other packages, which are not shown";
const SELECTED_NOTE: &str =
    "workspace: this runs the script of the packages it selects, which is not shown";
const PNPM_FIRST: &str = "pnpm installs first if dependencies are out of date, running:";
/// What pnpm runs on the project when it installs, in its order.
const PNPM_INSTALL: [&str; 7] = [
    "pnpm:devPreinstall",
    "preinstall",
    "install",
    "postinstall",
    "preprepare",
    "prepare",
    "postprepare",
];

/// The parent's environment, by name.
pub(super) type Reader = Arc<dyn Fn(&str) -> Option<OsString> + Send + Sync>;

/// Why the helper at a path cannot contain a command and lock these paths, if
/// it cannot.
pub(super) type Containment = Arc<
    dyn Fn(&Path, &JailSpec, &[(OsString, OsString)], &Path) -> Option<Uncontained> + Send + Sync,
>;

/// What the host knows about running commands: who may run, and the system
/// facts a test replaces.
pub(super) struct Exec {
    /// A command has run contained: from then on the system is known to allow
    /// it, so nothing runs without.
    pub(super) contained: AtomicBool,
    /// The projects already told that their git hooks were not installed.
    pub(super) hooks_told: Mutex<HashSet<PathBuf>>,
    /// The projects already told where their package caches are, each with
    /// whether they had grown past [`BIG_CACHE`] when told.
    pub(super) caches_told: Mutex<HashMap<PathBuf, bool>>,
    /// The script lines the user approved a run of, by chat and folder.
    pub(super) approved: Mutex<HashSet<(StageKey, PathBuf, String)>>,
    /// The chats in which a command that may have changed what a build runs
    /// started, by pane, each with the tools whose next run the user has
    /// looked at since.
    pub(super) changed: Mutex<HashMap<crate::runtime::PaneId, Vec<Program>>>,
    /// What runs that were dropped changed, by pane, until a later run tells
    /// it.
    pub(super) left: Arc<Mutex<HashMap<crate::runtime::PaneId, Vec<changes::Report>>>>,
    /// Told what a dropped run changed as soon as it is known: its turn is
    /// over and no result carries it to the user.
    pub(super) tell: Arc<std::sync::OnceLock<Tell>>,
    /// How many conversations of each pane are gone: what a run of one of
    /// those changed is nobody's any more.
    pub(super) epochs: Arc<Mutex<HashMap<crate::runtime::PaneId, u64>>>,
    pub(super) gate: RunGate,
    /// What the jail probe says now.
    pub(super) jail: Box<dyn Fn() -> JailSupport + Send + Sync>,
    /// The `lazarobox` binary that serves `__jail-exec`.
    pub(super) helper: Option<PathBuf>,
    /// Why the helper cannot contain a command on this system, if it cannot.
    pub(super) containment: Containment,
    /// The environment the child's own is rebuilt from.
    pub(super) read: Reader,
    /// What `[build] jobs` says now: the next run gets it.
    pub(super) build_env: Mutex<Vec<(OsString, OsString)>>,
    /// Changes of runs that were dropped before they ended, by chat.
    pub(super) sinks: Mutex<HashMap<StageKey, Unreported>>,
    /// What the network git steps (`git_fetch`) use; a test replaces it.
    pub(super) net: super::git_remote::Net,
    /// How long `git commit` may take; a test shortens it.
    pub(super) commit_timeout: Duration,
    /// A test makes the runner fail after `git commit` ran.
    #[cfg(test)]
    pub(super) commit_unreaped: bool,
}

/// Takes lines for the chat of a pane, from any thread.
pub(crate) type Tell = Arc<dyn Fn(crate::runtime::PaneId, u64, Vec<String>) + Send + Sync>;

impl Exec {
    /// The real machine.
    pub(super) fn system() -> Self {
        Self {
            contained: AtomicBool::new(false),
            hooks_told: Mutex::default(),
            caches_told: Mutex::default(),
            approved: Mutex::default(),
            changed: Mutex::default(),
            left: Arc::default(),
            tell: Arc::default(),
            epochs: Arc::default(),
            gate: RunGate::default(),
            jail: Box::new(crate::runtime::jail::probe),
            helper: std::env::current_exe().and_then(fs::canonicalize).ok(),
            containment: Arc::new(containment),
            read: Arc::new(|name| std::env::var_os(name)),
            build_env: Mutex::default(),
            sinks: Mutex::default(),
            net: super::git_remote::Net::system(),
            commit_timeout: super::git::COMMIT_TIMEOUT,
            #[cfg(test)]
            commit_unreaped: false,
        }
    }

    /// The sink of `key`'s runs that were dropped before they ended (a shared
    /// handle): the next ask peeks at it for the user's notice, and every result drains
    /// it for the model.
    /// A command of the chat of `key` may have written what a build runs.
    pub(super) fn mark_changed(&self, key: StageKey) {
        use crate::runtime::tools::host::files::lock_set;
        lock_set(&self.changed).insert(key.pane(), Vec::new());
    }

    pub(super) fn sink(&self, key: StageKey) -> Unreported {
        let mut sinks = self.sinks.lock().unwrap_or_else(PoisonError::into_inner);
        sinks.entry(key).or_default().clone()
    }

    /// What `[build] jobs` says from now on.
    pub(super) fn set_build_env(&self, env: [(String, String); 2]) {
        *self
            .build_env
            .lock()
            .unwrap_or_else(PoisonError::into_inner) =
            env.into_iter().map(|(k, v)| (k.into(), v.into())).collect();
    }

    /// The job variables of the next run.
    pub(super) fn build_env(&self) -> Vec<(OsString, OsString)> {
        (self.build_env.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn jailed(&self) -> bool {
        (self.jail)().runs_commands()
    }
}

/// A command the allow-list let through, and where it runs. Every path is
/// canonical.
pub(super) struct Plan {
    /// What a package manager will read from `package.json` when it runs.
    pub(super) pin: Option<Pin>,
    pub(super) request: RunRequest,
    pub(super) folder: Folder,
    pub(super) key: StageKey,
    /// What the run cannot be given here, as the prompt says it.
    pub(super) unprotected: Option<String>,
    /// What the run gets read-only; `None` when it cannot be contained.
    pub(super) locked: Option<Vec<PathBuf>>,
}

/// The scripts a `npm`, `yarn`, `pnpm` or `bun` command runs, as they were when the
/// user was asked. The manager reads the body when it runs, not the host, so
/// the host keeps the whole `scripts` object (not a hash of it: nothing to
/// collide) and refuses to run when it is not the same after the `y`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) struct Pin {
    /// The sanitized lines the prompt shows: the script and its `pre`/`post`.
    pub(super) shown: Option<String>,
    scripts: String,
}

/// The folder of a command, held open: the program starts in this very
/// folder, whatever its path leads to by then.
#[derive(Clone, Debug)]
pub(super) struct Folder {
    root: PathBuf,
    cwd: PathBuf,
    dir: Arc<OwnedFd>,
}

impl Folder {
    /// Opens `cwd` below `root`, both resolved, with no link on the way.
    fn open(root: &Path, cwd: &Path) -> Option<Self> {
        let dir = hold_beneath(root, cwd.strip_prefix(root).ok()?).ok()?;
        (fd_path(&dir).ok()? == cwd).then(|| Self {
            root: root.to_path_buf(),
            cwd: cwd.to_path_buf(),
            dir: Arc::new(dir),
        })
    }

    /// The chat's folder as it is now, held open: what a question about it is
    /// judged on, to be checked again after the answer.
    pub(super) fn of_chat(env: &ToolEnv, origin: &Path) -> Option<Self> {
        let (_, root) = root_of(env, origin).ok()?;
        Self::open(&root, &root)
    }

    /// The real path of this folder while `origin` still leads to it, the
    /// chat's folder of [`Self::of_chat`]; `None` once it changed.
    pub(super) fn still_chat(&self, env: &ToolEnv, origin: &Path) -> Option<&Path> {
        let (_, root) = root_of(env, origin).ok()?;
        (root == self.root && self.unchanged()).then_some(self.root.as_path())
    }

    /// The real path the folder was opened at.
    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the path of the folder still leads to it. The descriptor held
    /// here keeps its inode from being used again.
    fn unchanged(&self) -> bool {
        let inode = |folder: &Folder| {
            let meta = File::from(folder.dir.try_clone().ok()?).metadata().ok()?;
            Some((meta.dev(), meta.ino()))
        };
        Self::open(&self.root, &self.cwd)
            .and_then(|now| inode(&now))
            .is_some_and(|now| inode(self) == Some(now))
    }
}

/// What the user was asked about, which must still hold after the `y`.
pub(super) struct Asked {
    folder: Folder,
    pin: Option<Pin>,
    pub(super) unprotected: Option<String>,
}

impl Plan {
    pub(super) fn asked(self) -> Asked {
        Asked {
            folder: self.folder,
            pin: self.pin,
            unprotected: self.unprotected,
        }
    }
}

/// Judges a call. The checks come in the order of the spec; the first refusal
/// is the text the model gets.
pub(super) async fn plan(host: &ToolHost, scope: &TurnScope, call: &Call) -> Result<Plan, String> {
    let (Some(key), Call::RunCommand { args }) = (scope.stage_key, call) else {
        return Err(refusal_text(ToolError::UnknownTool).into());
    };
    if !host.exec.jailed() {
        return Err(NO_JAIL.into());
    }
    let (env, origin, args) = (host.scope_env(scope), scope.origin.clone(), args.clone());
    let worker = scope.read_scope.is_some();
    let pane = scope.families.contains(Family::Pane);
    let stages = host.stages.clone();
    let (helper, probe) = (host.exec.helper.clone(), host.exec.containment.clone());
    let (read, home) = (host.exec.read.clone(), host.home.clone());
    let parent = scratch_parent(host);
    let contained = host.exec.contained.load(Ordering::Relaxed);
    let judged = tokio::task::spawn_blocking(move || {
        // What the worker's own batch says, judged first: a folder it staged
        // is not on disk, and the disk check would blame the path.
        let pending: Option<Cow<'static, str>> = match staged(&stages, key) {
            Err(why) => Some(why.into()),
            // A worker's command runs only after its own batch was applied (W6).
            Ok(()) if worker && !lock(&stages).applied(key) => Some(NOT_APPLIED.into()),
            Ok(()) => None,
        };
        let under: Vec<PathBuf> = lock(&stages).batch(key).map_or_else(Vec::new, |batch| {
            (batch.entries().iter())
                .map(|entry| entry.target.real.clone())
                .collect()
        });
        let (request, root, cwd, pin) =
            inspect(&env, &origin, &args, pending.clone(), &under, pane)?;
        if let Some(why) = pending {
            return Err(why);
        }
        let folder = Folder::open(&root, &cwd).ok_or(Cow::Borrowed(REFUSED))?;
        let places = locked::places(&folder.root);
        // What will run is what is tried. Where its rules cannot be built,
        // the run says why and nothing starts.
        let tried = helper.and_then(|helper| {
            let scratch = Scratch::unique(parent.as_deref()?, "probe").ok()?;
            let tool = request.program;
            let tmp = scratch.path();
            let (mut spec, _, env) = sandbox(&*read, home.clone(), &folder.root, tool, tmp).ok()?;
            spec.home = home.and_then(|home| fs::canonicalize(home).ok());
            spec.locked = places.locked.clone();
            let said = probe(&helper, &spec, &env, &folder.cwd);
            scratch.finish();
            said
        });
        let (locked, unprotected) = match tried {
            Some(Uncontained::Refused(why)) if contained => return Err(not_set_up(&why).into()),
            Some(Uncontained::Refused(why)) => (None, Some(uncontained(&why))),
            Some(Uncontained::Failed(why)) => return Err(not_set_up(&why).into()),
            None => {
                let abstracts =
                    crate::runtime::tools::runner::abstract_note(crate::runtime::jail::probe());
                let open: Vec<String> = places.open.into_iter().chain(abstracts).collect();
                (
                    Some(places.locked),
                    (!open.is_empty()).then(|| open.join("; ")),
                )
            }
        };
        Ok::<_, Cow<'static, str>>((request, folder, pin, unprotected, locked))
    })
    .await
    .map_err(|_| COULD_NOT)??;
    if host.exec.gate.is_busy(key) {
        return Err(CHAT_BUSY.into());
    }
    let (request, folder, pin, unprotected, locked) = judged;
    Ok(Plan {
        unprotected,
        locked,
        pin,
        request,
        folder,
        key,
    })
}

/// Fills in what only the host knows: the folder the run will start in, the
/// script bodies, the timeout the run will have and what an earlier cancelled run changed.
pub(super) fn fill(host: &ToolHost, plan: &Plan, ask: &mut ApprovalAsk) {
    if let ApprovalAsk::Exec {
        cwd,
        script,
        timeout_secs,
        earlier,
        unprotected,
        ..
    } = ask
    {
        unprotected.clone_from(&plan.unprotected);
        // Never the model's text; `plan` refused what would not show.
        if let Some(folder) = shown_folder(&plan.folder.root, &plan.folder.cwd) {
            *cwd = folder;
        }
        script.clone_from(&plan.pin.as_ref().and_then(|pin| pin.shown.clone()));
        *timeout_secs = plan.request.timeout.as_secs();
        *earlier = earlier_note(&host.exec.sink(plan.key).peek());
    }
}

/// The most columns of one path in the earlier-run line, and of the line.
const PATH_COLUMNS: usize = 60;
const EARLIER_COLUMNS: usize = 240;

/// One line about the changes a cancelled run left in the sink: the names are
/// the program's, so what cannot be seen in them is written out and each is cut at [`PATH_COLUMNS`], and
/// the line at [`EARLIER_COLUMNS`], so it cannot push the rest of the prompt
/// out of the pane. `None` when there are none.
pub(super) fn earlier_note(changes: &[Change]) -> Option<String> {
    const NAMES: usize = 3;
    if changes.is_empty() {
        return None;
    }
    let mut parts: Vec<String> = changes
        .iter()
        .take(NAMES)
        .map(|change| {
            let what = match change.kind {
                Kind::Added => "added",
                Kind::Changed => "changed",
                Kind::Removed => "removed",
                _ => return "could not verify git hooks and config".to_owned(),
            };
            let path = cut(&visible(&change.path.display().to_string()), PATH_COLUMNS);
            format!("{what} {path}")
        })
        .collect();
    if changes.len() > NAMES {
        parts.push("\u{2026}".to_owned());
    }
    let (count, places, was) = match changes.len() {
        1 => (1, "place", "was"),
        n => (n, "places", "were"),
    };
    let line = format!(
        "{count} {places} under .git {was} touched by a cancelled run (not reverted): {}",
        parts.join(", ")
    );
    Some(cut(&line, EARLIER_COLUMNS))
}

/// The refusal of a command or git verb when the chat's folder is HOME, a
/// folder above it or `/`. It is about the folder, not a path, and fixed, so
/// it leaks nothing about excluded paths, and it stops a model from retrying.
const BROAD: &str = "path not available: the chat's folder is your home, a folder above it or /, where commands cannot run; ask the user to run /cd <project folder>";

/// The chat origin as a root a command or a git verb may use: absolute, a real
/// folder, not HOME, not a place the path guard refuses and, on a Windows
/// drive, the folder the user granted (openspec `wsl-drive-access` D10) and
/// never a broad one.
pub(super) fn root_of(
    env: &ToolEnv,
    origin: &Path,
) -> Result<(SecretRoots, PathBuf), Cow<'static, str>> {
    let roots = load_roots(env).map_err(|_| REFUSED)?;
    let root = origin
        .is_absolute()
        .then(|| fs::canonicalize(origin).ok())
        .flatten()
        .filter(|root| root.is_dir())
        .ok_or(REFUSED)?;
    if roots.home().starts_with(&root) {
        return Err(BROAD.into());
    }
    if roots.on_drive(&root) {
        if roots.drives().is_broad(&root) {
            return Err(format!(
                "{REFUSED}: the chat's folder is {}, where commands cannot run; ask the user to run /cd <project folder>",
                super::files::chat_folder(env)
            )
            .into());
        }
        if !roots.granted_root(&root) {
            return Err(super::files::ungranted_text(env).into());
        }
    }
    if !roots.judge_real(&root) {
        return Err(REFUSED.into());
    }
    Ok((roots, root))
}

/// The root policy of the chat origin, the folder, the allow-list and what the
/// prompt can show. Reads the disk.
fn inspect(
    env: &ToolEnv,
    origin: &Path,
    args: &Value,
    pending: Option<Cow<'static, str>>,
    staged_paths: &[PathBuf],
    pane: bool,
) -> Result<(RunRequest, PathBuf, PathBuf, Option<Pin>), Cow<'static, str>> {
    let (roots, root) = root_of(env, origin)?;
    let mut args = args.clone();
    let rel = match args["cwd"].as_str() {
        Some(text) => {
            let rel = plain_below(&root, text).ok_or(REFUSED)?;
            // From here on an absolute folder is the relative one.
            if Path::new(text).is_absolute() {
                let text = if rel.as_os_str().is_empty() {
                    Path::new(".")
                } else {
                    &rel
                };
                args["cwd"] = text.to_string_lossy().into_owned().into();
            }
            rel
        }
        None => PathBuf::new(),
    };
    let args = &args;
    let cwd = folder_of(env, &roots, &root, &rel, pending, staged_paths)?;
    // Only a package manager reads `package.json`.
    let manager = (args["program"].as_str())
        .and_then(Program::parse)
        .filter(|_| runs_scripts(args));
    let package = match manager {
        Some(program) => Package::read(program, &cwd)?,
        None => Package::none(),
    };
    // A manager walks up to a parent `package.json` that nothing here would
    // show or pin, so a script runs only from the folder that has its own.
    if package.missing && runs_scripts(args) {
        return Err(NO_PACKAGE.into());
    }
    let request =
        parse_run(args, &manager.map_or_else(Vec::new, |p| package.names(p))).map_err(|why| {
            match why {
                RunError::Shape(shape) => refusal_text(shape).into(),
                // A program off the list may still run in a pane, with the user's yes.
                RunError::Refused(allow::Refusal::Program) if pane => PROGRAM_PANE.into(),
                RunError::Refused(allow::Refusal::Flag) => named_flag(args),
                RunError::Refused(refusal) => refusal.text().into(),
            }
        })?;
    if request.args.iter().any(|arg| {
        let plain = without_emoji_marks(arg);
        visible(&plain) != plain
    }) {
        return Err(UNSHOWABLE.into());
    }
    // The ask names the resolved folder, so it must show as it is.
    if shown_folder(&root, &cwd).is_none() {
        return Err(UNSHOWABLE.into());
    }
    bun_workspace(&request, &package, &root, &cwd)?;
    let pin = pin(&request, &package, &root, &cwd);
    // The user approves what is on screen, so nothing is cut: past the limit
    // nothing is asked.
    let long = pin.as_ref().and_then(|pin| pin.shown.as_deref());
    let long = long.map_or(0, |shown| {
        let scripts = shown
            .split('\n')
            .filter(|line| !line.starts_with(NOTE_MARK));
        scripts.map(|line| line.chars().count()).sum()
    });
    if long > SCRIPT_SHOWN {
        return Err(TOO_LONG.into());
    }
    Ok((request, root, cwd, pin))
}

/// The folder `rel` below `root` that a command may start in.
fn folder_of(
    env: &ToolEnv,
    roots: &SecretRoots,
    root: &Path,
    rel: &Path,
    pending: Option<Cow<'static, str>>,
    staged_paths: &[PathBuf],
) -> Result<PathBuf, Cow<'static, str>> {
    fs::canonicalize(root.join(rel))
        .ok()
        .filter(|cwd| cwd.starts_with(root) && cwd.is_dir() && roots.judge_real(cwd))
        .ok_or_else(|| not_a_folder(env, roots, &root.join(rel), rel, pending, staged_paths))
}

/// The refusal of a flag, which names it and never its value.
fn named_flag(call: &Value) -> Cow<'static, str> {
    let words: Vec<String> = (call["args"].as_array().into_iter().flatten())
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let program = call["program"].as_str().unwrap_or_default();
    allow::flag_refusal(program, &words).map_or(allow::Refusal::Flag.text().into(), Cow::from)
}

/// The folder `cwd` as the ask names it: relative to `root`, `.` for the root
/// itself. `None` when it would not show as it is.
fn shown_folder(root: &Path, cwd: &Path) -> Option<String> {
    let rel = cwd.strip_prefix(root).ok()?.to_str()?;
    if rel.is_empty() {
        return Some(".".to_owned());
    }
    plain_relative(rel).map(|_| rel.to_owned())
}

/// Why `target` (`root` plus the plain relative `rel`) cannot be the folder of
/// a command. A refused place (a secret, a hidden name) is the bare refusal
/// whether it exists or not, judged on the path as written, so the text is no
/// oracle for what exists. Any other path gets one text whatever is there
/// (nothing, a file, a link out), or what the worker's own batch says when
/// that batch stages the folder or something below it.
fn not_a_folder(
    env: &ToolEnv,
    roots: &SecretRoots,
    target: &Path,
    rel: &Path,
    pending: Option<Cow<'static, str>>,
    staged_paths: &[PathBuf],
) -> Cow<'static, str> {
    if !roots.judge_real(target) {
        return REFUSED.into();
    }
    if let Some(why) = pending.filter(|_| staged_paths.iter().any(|at| at.starts_with(target))) {
        return why;
    }
    format!(
        "{REFUSED}: the folder {}/ is not a folder inside the chat's folder (paths are relative to the chat's folder {})",
        rel.display(),
        super::files::chat_folder(env)
    )
    .into()
}

/// A command runs against the disk, never against staged content.
pub(super) fn staged(
    stages: &Arc<std::sync::Mutex<Stages>>,
    key: StageKey,
) -> Result<(), &'static str> {
    match lock(stages).batch(key).map(|batch| batch.state()) {
        Some(State::Staging) => Err(PROPOSE_FIRST),
        Some(State::Proposed) => Err(IN_REVIEW),
        _ => Ok(()),
    }
}

/// The `scripts` of the `package.json` in a folder.
struct Package {
    scripts: serde_json::Map<String, Value>,
    /// There is no `package.json` in the folder.
    missing: bool,
    /// It declares workspaces; for bun, so may `pnpm-workspace.yaml`.
    workspaces: bool,
    /// There is a `binding.gyp` next to it.
    gyp: bool,
    /// `"gypfile": false`, which keeps npm from building it.
    no_gypfile: bool,
}

/// Whether `args` is a `npm`, `yarn`, `pnpm` or `bun` call. Any of them walks up to a
/// parent `package.json` (and its unseen scripts) when the folder has none.
fn runs_scripts(args: &Value) -> bool {
    args["program"]
        .as_str()
        .and_then(Program::parse)
        .is_some_and(|p| {
            matches!(
                p,
                Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun
            )
        })
}

impl Package {
    fn none() -> Self {
        Self {
            scripts: Default::default(),
            missing: true,
            workspaces: false,
            gyp: false,
            no_gypfile: false,
        }
    }

    /// Reads `dir/package.json` the way `program` will, and refuses what it
    /// cannot show: a file is never taken to have no scripts because it could
    /// not be read or parsed. bun parses its own way, so it needs strict JSON
    /// with unique keys; the others drop a byte order mark and parse JSON.
    fn read(program: Program, dir: &Path) -> Result<Self, &'static str> {
        let path = dir.join("package.json");
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::none()),
            Err(_) => return Err(UNREADABLE),
        };
        if !meta.is_file() {
            return Err(NOT_PLAIN);
        }
        if meta.len() > PACKAGE_MAX {
            return Err(TOO_BIG);
        }
        let text = fs::read(&path).map_err(|_| UNREADABLE)?;
        let mut package = Self {
            missing: false,
            gyp: exists(&dir.join("binding.gyp")),
            ..Self::none()
        };
        if program == Program::Bun {
            let manifest = manifest::strict(&text).map_err(|fault| match fault {
                Fault::NotStrict => NOT_STRICT,
                Fault::Repeated => REPEATED,
            })?;
            // bun makes workspaces out of pnpm's file when it installs.
            package.workspaces = manifest.workspaces || exists(&dir.join("pnpm-workspace.yaml"));
            package.scripts = manifest.scripts;
            return Ok(package);
        }
        let text = text.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&text);
        let mut json: Value = serde_json::from_slice(text).map_err(|_| NOT_JSON)?;
        package.workspaces = json.get("workspaces").is_some();
        package.no_gypfile = json.get("gypfile") == Some(&Value::Bool(false));
        if let Some(Value::Object(scripts)) = json.get_mut("scripts").map(Value::take) {
            package.scripts = scripts;
        }
        Ok(package)
    }

    /// The scripts `run` accepts. yarn, like bun, may run a binary of the name
    /// when the key holds no command.
    fn names(&self, program: Program) -> Vec<String> {
        (self.scripts.iter())
            .filter(|(_, body)| {
                program != Program::Yarn
                    || body.as_str().is_some_and(|body| !body.trim().is_empty())
            })
            .map(|(name, _)| name.clone())
            .collect()
    }

    fn body(&self, name: &str) -> Option<&str> {
        self.scripts.get(name).and_then(Value::as_str)
    }

    /// Whether installing builds the `binding.gyp` on its own.
    fn builds_gyp(&self, program: Program) -> bool {
        let unset = |name| self.body(name).is_none_or(str::is_empty);
        self.gyp
            && unset("install")
            && match program {
                // yarn adds its `install` whatever `preinstall` says.
                Program::Yarn => true,
                Program::Npm => !self.no_gypfile && unset("preinstall"),
                _ => unset("preinstall"),
            }
    }
}

/// Whether something is at `path`, or cannot be ruled out.
fn exists(path: &Path) -> bool {
    !matches!(fs::symlink_metadata(path), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// The folders above `cwd` up to `root`, which a manager in the jail may read.
fn parents<'a>(root: &'a Path, cwd: &'a Path) -> impl Iterator<Item = &'a Path> {
    cwd.ancestors()
        .skip(1)
        .take_while(move |p| p.starts_with(root))
}

/// Whether `cwd` may belong to a workspace of `program`. A parent whose
/// `package.json` cannot be read may declare one.
fn in_workspace(program: Program, package: &Package, root: &Path, cwd: &Path) -> bool {
    let mut folders = std::iter::once(cwd).chain(parents(root, cwd));
    match program {
        Program::Pnpm => folders.any(|dir| exists(&dir.join("pnpm-workspace.yaml"))),
        _ => {
            package.workspaces
                || (folders.skip(1))
                    .any(|dir| Package::read(program, dir).map_or(true, |p| p.workspaces))
        }
    }
}

/// Whether an `npm run` or `test` picks workspaces to run in: a flag (npm
/// takes it shortened) or an `.npmrc` of the project.
fn selects_workspaces(args: &[String], root: &Path, cwd: &Path) -> bool {
    let flag = args.iter().any(|arg| allow::names_workspaces(arg));
    flag || std::iter::once(cwd).chain(parents(root, cwd)).any(|dir| {
        let path = dir.join(".npmrc");
        exists(&path)
            && fs::read_to_string(&path).map_or(true, |text| {
                // npm drops a byte order mark, unquotes a key and expands
                // `${VAR}` in it, so any mention counts, and so does what
                // could spell one.
                let text = text.to_lowercase();
                ["workspace", "\\u", "${"]
                    .iter()
                    .any(|mark| text.contains(mark))
            })
    })
}

/// Why `bun install` or `add` in `cwd` cannot run its scripts: in a workspace
/// bun also runs those of its packages, without a word.
fn bun_workspace(
    request: &RunRequest,
    package: &Package,
    root: &Path,
    cwd: &Path,
) -> Result<(), &'static str> {
    if request.program != Program::Bun
        || !matches!(
            request.args.first().map(String::as_str),
            Some("install" | "add")
        )
        || allow::skips_scripts(request.program.name(), &request.args)
    {
        return Ok(());
    }
    if package.workspaces {
        return Err(WORKSPACE);
    }
    for parent in parents(root, cwd) {
        if Package::read(Program::Bun, parent)?.workspaces {
            return Err(WORKSPACE);
        }
    }
    Ok(())
}

/// What the user must see, and what must still hold after the `y`, for a
/// package manager. `None` for any other program.
fn pin(request: &RunRequest, package: &Package, root: &Path, cwd: &Path) -> Option<Pin> {
    let program = request.program;
    if !matches!(
        program,
        Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun
    ) {
        return None;
    }
    let own = |names: &[&str]| -> Vec<String> { names.iter().map(|n| (*n).to_owned()).collect() };
    // What installing runs on the project, besides what each manager runs on
    // its dependencies (which the prompt says in general terms).
    let install: &[&str] = match program {
        Program::Npm => &[
            "preinstall",
            "install",
            "postinstall",
            "prepublish",
            "preprepare",
            "prepare",
            "postprepare",
            "predependencies",
            "dependencies",
            "postdependencies",
        ],
        Program::Pnpm => &PNPM_INSTALL,
        Program::Yarn => &[
            "preinstall",
            "install",
            "postinstall",
            "prepublish",
            "prepare",
        ],
        _ => &[
            "preinstall",
            "install",
            "postinstall",
            "preprepare",
            "prepare",
            "postprepare",
        ],
    };
    let verb = request.args.first().map(String::as_str);
    let workspace = || program != Program::Bun && in_workspace(program, package, root, cwd);
    // `bun test` is bun's own test runner, not the `test` script.
    let runs: Vec<String> = match verb {
        Some("test") if program != Program::Bun => own(&["pretest", "test", "posttest"]),
        Some("run") => request
            .args
            .get(1)
            .into_iter()
            .flat_map(|name| [format!("pre{name}"), name.clone(), format!("post{name}")])
            .collect(),
        _ => Vec::new(),
    };
    let mut note = None;
    let mut before: Vec<String> = Vec::new();
    match verb {
        Some("install" | "ci" | "add")
            if !allow::skips_scripts(request.program.name(), &request.args) =>
        {
            before = own(install);
            note = workspace().then_some(INSTALL_NOTE);
        }
        // pnpm installs first when `node_modules` is out of date.
        Some("test" | "run") if program == Program::Pnpm => {
            before = own(install);
            note = workspace().then_some(PNPM_NOTE);
        }
        Some("test" | "run") if program == Program::Npm => {
            note = (workspace() && selects_workspaces(&request.args, root, cwd))
                .then_some(SELECTED_NOTE);
        }
        _ => {}
    }
    let gyp = package.builds_gyp(program);
    let line = |key: &String| {
        if gyp && key == "install" && before.contains(key) {
            return Some(script_line(key, "node-gyp rebuild (binding.gyp)"));
        }
        package.body(key).map(|body| script_line(key, body))
    };
    let mut lines: Vec<String> = before.iter().filter_map(line).collect();
    if program == Program::Pnpm && !runs.is_empty() && !lines.is_empty() {
        lines.insert(0, format!("{NOTE_MARK}{PNPM_FIRST}"));
    }
    lines.extend(runs.iter().filter_map(line));
    if let Some(note) = note {
        lines.insert(0, format!("{NOTE_MARK}{note}"));
    }
    Some(Pin {
        shown: (!lines.is_empty()).then(|| lines.join("\n")),
        scripts: Value::Object(package.scripts.clone()).to_string(),
    })
}

/// Runs an approved command: judged again, then one run per chat and two in
/// the app, then the jail. A non-zero exit is an ok result: what the command
/// did is told apart, when it ran.
pub(super) async fn run(
    host: &ToolHost,
    scope: &TurnScope,
    call: &Call,
    asked: Option<Asked>,
    id: CallId,
) -> ((Outcome, ToolStatus, String), Option<Work>) {
    let (done, ran) = attempt(host, scope, call, asked, id).await;
    let (end, work) = ran.unzip();
    // A worker's command reaches the coordinator through `collect` (W6).
    if let Some(worker) = &scope.read_scope {
        let end = end.unwrap_or_else(|| RanEnd::Error(done.2.clone()));
        let (program, command) = shown(call);
        let ran = Ran {
            program,
            command,
            end,
        };
        (worker.handle).ran(worker.run, worker.worker, ran);
    }
    (done, work)
}

/// The program of a command and its whole line, for a worker's record.
pub(super) fn shown(call: &Call) -> (String, String) {
    let program = call.command().map(|(program, ..)| program.to_owned());
    (program.unwrap_or_default(), call.argument().into_owned())
}

/// [`run`], with how the command ended when it ran.
async fn attempt(
    host: &ToolHost,
    scope: &TurnScope,
    call: &Call,
    asked: Option<Asked>,
    id: CallId,
) -> Done {
    let fail = |why: &str| (ended(ToolStatus::Error, why.to_owned(), why), None);
    // Without a nonce the output cannot be wrapped, so nothing may start.
    let Some(nonce) = new_nonce() else {
        return fail(COULD_NOT);
    };
    let Some(asked) = asked else {
        return fail(COULD_NOT);
    };
    // The disk may have changed while the prompt was open.
    if !asked.folder.unchanged() {
        return fail(FOLDER_CHANGED);
    }
    let mut plan = match plan(host, scope, call).await {
        Ok(plan) => plan,
        Err(why) => return fail(&why),
    };
    // The same text may lead elsewhere by now: a link, the chat's folder.
    if (&plan.folder.root, &plan.folder.cwd) != (&asked.folder.root, &asked.folder.cwd) {
        return fail(FOLDER_CHANGED);
    }
    if plan.pin != asked.pin {
        return fail(PACKAGE_CHANGED);
    }
    if plan.unprotected != asked.unprotected {
        return fail(PROTECTIONS_CHANGED);
    }
    let permit = match host.exec.gate.acquire(plan.key).await {
        Ok(permit) => permit,
        Err(refused) => return fail(refused.text()),
    };
    // The wait for a slot may be long. From here the descriptor of the
    // approved folder decides where the program starts.
    if !asked.folder.unchanged() {
        return fail(FOLDER_CHANGED);
    }
    // And what there is to lock: another chat's run has its own `.lzr` then.
    let places = locked::places(&plan.folder.root);
    let told = plan.unprotected.as_deref().unwrap_or_default();
    if plan.locked.is_some() && places.open.is_some_and(|open| !told.contains(&open)) {
        return fail(PROTECTIONS_CHANGED);
    }
    plan.locked = fresh_locked(plan.locked.take(), &plan.folder.root);
    // So may the scripts. A manager with no `package.json` of its own walks
    // up to a parent's, which nobody was shown.
    // Only a package manager is held to its `package.json`.
    if asked.pin.is_some() {
        let (root, cwd) = (&plan.folder.root, &plan.folder.cwd);
        let Ok(package) = Package::read(plan.request.program, cwd) else {
            return fail(PACKAGE_CHANGED);
        };
        let now = pin(&plan.request, &package, root, cwd);
        if package.missing
            || now != asked.pin
            || bun_workspace(&plan.request, &package, root, cwd).is_err()
        {
            return fail(PACKAGE_CHANGED);
        }
    }
    plan.folder = asked.folder;
    let mut notices = Vec::new();
    // Only the chat's own command has a row to show its lines under: a
    // worker's lines are not told. A full channel drops a telling; the next
    // one holds the last lines anyway.
    let events = scope.events.clone();
    let live = move |lines| events.try_send(StreamEvent::ToolLive { id, lines }).is_ok();
    let live: Option<&LiveSink> = match scope.read_scope {
        None => Some(&live),
        Some(_) => None,
    };
    let done = go(host, plan, &nonce, &mut notices, live).await;
    drop(permit);
    for line in notices {
        let _ = scope.events.send(StreamEvent::Notice(line)).await;
    }
    done.unwrap_or_else(|why| fail(&why))
}

type Done = ((Outcome, ToolStatus, String), Option<(RanEnd, Work)>);

/// The places to lock when the run starts, if it is contained at all.
pub(super) fn fresh_locked(locked: Option<Vec<PathBuf>>, root: &Path) -> Option<Vec<PathBuf>> {
    locked.map(|_| locked::places(root).locked)
}

async fn go(
    host: &ToolHost,
    plan: Plan,
    nonce: &str,
    notices: &mut Vec<String>,
    live: Option<&LiveSink>,
) -> Result<Done, String> {
    let Some(helper) = host.exec.helper.clone() else {
        return Err(NO_SANDBOX.to_owned());
    };
    let unreported = host.exec.sink(plan.key);
    host.exec.mark_changed(plan.key);
    let unprotected = plan.unprotected.clone();
    let locks = plan.locked.as_ref().is_some_and(|l| !l.is_empty());
    let contained = plan.locked.is_some();
    let read = host.exec.read.clone();
    let (root, program) = (plan.folder.root.clone(), plan.request.program);
    let parent = scratch_parent(host);
    let argv_text: Vec<String> = std::iter::once(plan.request.program.name().to_owned())
        .chain(plan.request.args.iter().cloned())
        .collect();
    let offline = plan
        .request
        .args
        .iter()
        .any(|arg| arg == "--offline" || arg == "--frozen");
    let (job, private) = {
        let caches = caches_base(host);
        let (read, unreported) = (read.clone(), unreported.clone());
        let home = host.home.clone();
        let build_env = host.exec.build_env();
        tokio::task::spawn_blocking(move || {
            job(
                &*read,
                home,
                (parent, caches),
                plan,
                helper,
                build_env,
                unreported,
            )
        })
        .await
        .map_err(|_| COULD_NOT.to_owned())??
    };
    let launch = Launch {
        job,
        private,
        key_sink: unreported,
        shown: argv_text,
        program: Some(program),
        root,
        locks,
        contained,
        unprotected,
        offline,
    };
    Ok(report(host, launch, nonce, notices, live).await)
}

/// A job ready to start, and what its result is told with.
struct Launch {
    job: Job,
    private: Option<(Private, bool)>,
    /// Where the changes of a dropped run are.
    key_sink: Unreported,
    /// The argv as the result shows it.
    shown: Vec<String>,
    /// `None` for `run_shell`, which may start any of them.
    program: Option<Program>,
    root: PathBuf,
    /// Whether anything is read-only for this run.
    locks: bool,
    contained: bool,
    unprotected: Option<String>,
    offline: bool,
}

/// Runs the job and words its result.
async fn report(
    host: &ToolHost,
    launch: Launch,
    nonce: &str,
    notices: &mut Vec<String>,
    live: Option<&LiveSink>,
) -> Done {
    let Launch {
        job,
        private,
        key_sink: unreported,
        shown,
        program,
        root,
        locks,
        contained,
        unprotected,
        offline,
    } = launch;
    let read = host.exec.read.clone();
    // What the run changed is told on every path, an error included: the
    // watched places are read whatever the program did, and a run that is
    // dropped hands its changes over through the sink.
    let ran = match run_jailed_live(job, &*read, live).await {
        Ok(ran) => ran,
        Err(_) => return (failed(COULD_NOT, unreported.drain(), nonce), None),
    };
    let mut changes = ran.changes;
    changes.extend(unreported.drain());
    // Only the helper's own status channel says the jail was not applied: the
    // program's output (and its exit 125) can be forged by the program.
    if let Some(said) = &ran.not_enforced {
        let why = said.trim_start_matches(NOT_ENFORCED_MARKER);
        let why = why.trim_start_matches(':').trim();
        let why = [SYSTEM_WORD, BUSY_WORD, SETUP_WORD]
            .iter()
            .fold(why, |why, word| why.trim_start_matches(word));
        let why = format!("{NOT_ENFORCED}: {}", cut(&visible(why), REASON_SHOWN));
        return (failed(&why, changes, nonce), None);
    }
    if contained {
        host.exec.contained.store(true, Ordering::Relaxed);
    }
    let capture = &ran.done.capture;
    let outcome = RunOutcome::new(shown, ran.done.ended, capture, ran.done.duration);
    let mut text = outcome.render(nonce, capture);
    let summary = text.lines().next().unwrap_or_default().to_owned();
    if let Some(note) = changes_note(&changes, nonce) {
        text.push_str(&note);
    }
    if contained
        && !summary.starts_with("exit code 0 ")
        && SERVICE_SIGNS.iter().any(|sign| text.contains(sign))
    {
        text.push('\n');
        text.push_str(SERVICES_NOTE);
        notices.push(SERVICES_NOTE.to_owned());
    }
    if !contained
        && program.is_none_or(|program| program == Program::Go)
        && !summary.starts_with("exit code 0 ")
        && text.contains("go/pkg/mod")
        && text.contains("permission denied")
    {
        text.push('\n');
        text.push_str(GO_DOWNLOAD_NOTE);
        notices.push(GO_DOWNLOAD_NOTE.to_owned());
    }
    if ran.partial {
        text.push('\n');
        text.push_str(PARTIAL_NOTE);
    }
    if ran.waited_out {
        text.push('\n');
        text.push_str(LOCK_NOTE);
        notices.push(LOCK_NOTE.to_owned());
    }
    let said = notices.len();
    if locks {
        // git and others print the system's own words, in the user's language.
        let locale = ["LC_ALL", "LANG"]
            .iter()
            .filter_map(|name| read(name)?.into_string().ok())
            .find(|value| !value.is_empty());
        let translated = locale.and_then(|l| crate::runtime::jail::read_only_text(&l));
        let stopped = ["Read-only file system", "EROFS"]
            .into_iter()
            .chain(translated.as_deref())
            .any(|said| text.contains(said));
        if stopped {
            notices.push(LOCKED_NOTE.to_owned());
        }
        let hooks = match program {
            Some(program) => locked::hooks_note(&root, program),
            None => [Program::Cargo, Program::Npm]
                .into_iter()
                .find_map(|program| locked::hooks_note(&root, program)),
        };
        if let Some(note) = hooks
            && host
                .exec
                .hooks_told
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(root)
        {
            notices.push(note);
        }
        for note in &notices[said..] {
            text.push('\n');
            text.push_str(note);
        }
    }
    if let Some((private, cold)) = private {
        let failed = !summary.starts_with("exit code 0 ");
        if cold && failed && (offline || OFFLINE_SIGNS.iter().any(|sign| text.contains(sign))) {
            text.push('\n');
            text.push_str(COLD_CACHE_NOTE);
            notices.push(COLD_CACHE_NOTE.to_owned());
        }
        let told = host
            .exec
            .caches_told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&private.folder)
            .copied();
        // Told twice at most: when there is something, and past the large size.
        if told != Some(true) {
            let folder = private.folder.clone();
            let bytes = tokio::task::spawn_blocking(move || caches::size(&folder))
                .await
                .unwrap_or_default();
            let big = bytes > BIG_CACHE;
            if bytes >= SAID_FROM && (told.is_none() || big) {
                host.exec
                    .caches_told
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(private.folder.clone(), big);
                // Every project's, walked only when it is going to be said.
                let every = private.folder.parent().map(Path::to_path_buf);
                let all =
                    tokio::task::spawn_blocking(move || every.map_or(0, |all| caches::size(&all)))
                        .await
                        .unwrap_or_default();
                let note = format!(
                    "note: this project has its own package caches ({} MB, {} MB for all projects) in {:?}: a first run downloads again; delete that folder to free the space",
                    bytes / 1_000_000,
                    all / 1_000_000,
                    private.folder
                );
                text.push('\n');
                text.push_str(&note);
                notices.push(note);
            }
        }
    }
    if let Some(line) = unprotected {
        text.push_str("\nnote: ");
        text.push_str(&line);
    }
    if !ran.leftovers.is_empty() {
        text.push_str("\nsome private temporary files could not be removed");
    }
    let work = outcome.work();
    let end = RanEnd::Ended {
        facts: outcome.facts(),
        tail: outcome.digest,
    };
    (ended(ToolStatus::Ok, text, &summary), Some((end, work)))
}

/// An error result that still says what the run changed.
fn failed(why: &str, changes: Vec<Change>, nonce: &str) -> (Outcome, ToolStatus, String) {
    let mut text = why.to_owned();
    if let Some(note) = changes_note(&changes, nonce) {
        text.push_str(&note);
    }
    ended(ToolStatus::Error, text, why)
}

/// Where the private temp folders go: `$XDG_RUNTIME_DIR`, else the data folder.
pub(super) fn scratch_parent(host: &ToolHost) -> Option<PathBuf> {
    let absolute = |path: OsString| Some(PathBuf::from(path)).filter(|p| p.is_absolute());
    if let Some(runtime) = (host.exec.read)("XDG_RUNTIME_DIR").and_then(absolute) {
        return Some(runtime.join("lazarobox-run"));
    }
    let data = host.xdg_data_home.clone().and_then(absolute).or_else(|| {
        let home = host.home.clone().and_then(absolute)?;
        Some(home.join(".local/share"))
    })?;
    Some(data.join("lazarobox/run"))
}

/// Where the private package caches of every project are.
fn caches_base(host: &ToolHost) -> Option<PathBuf> {
    let data = crate::core::desktop::data_home(host.xdg_data_home.as_deref(), host.home.as_deref());
    Some(data.ok()?.join("lazarobox/caches"))
}

/// Gives a contained run the project's own package caches in place of the
/// user's. `wanted` asks for the project's folder though no cache exists.
fn private_caches(
    spec: &mut crate::core::ai::jail::JailSpec,
    base: Option<PathBuf>,
    (root, tmp): (&Path, &Path),
    (home, cargo_home): (&Path, &Path),
    cargo: bool,
    wanted: bool,
) -> Result<Option<Private>, String> {
    if !spec.contain {
        return Ok(None);
    }
    let resolve = |p: &Path| crate::runtime::jail::resolve(p);
    let mut shared = private_grants(spec, tmp, home, cargo_home, &resolve);
    // cargo cannot make these in the home: the helper does, in its cover.
    if cargo && cargo_home.starts_with(home) {
        let folders = ["registry", "git"].map(|name| cargo_home.join(name));
        for folder in folders {
            if fs::symlink_metadata(&folder)
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                spec.rw.push(folder.clone());
                shared.push(folder);
            }
        }
    }
    if shared.is_empty() && !wanted {
        return Ok(None);
    }
    // Inside the project, a command could change them as files of its own.
    let base = base.ok_or_else(|| format!("{NO_CACHES}: no data folder"))?;
    if base.starts_with(root) {
        return Err(format!("{NO_CACHES}: it is inside the project: {base:?}"));
    }
    caches::sweep(&base);
    let private = caches::prepare(&base, root, &shared)
        .map_err(|why| format!("{NO_CACHES}: {why}: {base:?}"))?;
    for (own, cache) in &private.mounts {
        spec.cache_from.push(own.clone());
        spec.cache_onto.push(cache.clone());
    }
    Ok(Some(private))
}

/// The caches a tool cannot make in the home: `(variable, place)`. It is given
/// a folder of the project's, or else of the run's, instead. A contained run
/// also gets one where the user's cache is a link no private folder stands for.
fn missing_caches(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    home: &Path,
    tool: Program,
    contained: bool,
) -> Vec<(&'static str, &'static str)> {
    let there = |place: &str| {
        let resolve = |p: &Path| crate::runtime::jail::resolve(p);
        if contained {
            cache_target(&resolve, &home.join(place)).is_some()
        } else {
            home.join(place).exists()
        }
    };
    match tool {
        Program::Go => [("GOCACHE", ".cache/go-build"), ("GOMODCACHE", "go/pkg/mod")]
            .into_iter()
            .filter(|(name, place)| {
                read(name).is_none()
                    && (*name != "GOMODCACHE" || read("GOPATH").is_none())
                    && !there(place)
            })
            .collect(),
        // npm makes `_cacache` itself in a private `~/.npm`, not in the user's.
        Program::Npm => {
            let needed = if contained { ".npm" } else { ".npm/_cacache" };
            Vec::from_iter((!there(needed)).then_some(("npm_config_cache", ".npm")))
        }
        _ => Vec::new(),
    }
}

/// The project's folders that would hold what `tool` downloads. bun has none:
/// its cache lasts one run.
fn package_folders(tool: Program, private: &Private) -> Vec<PathBuf> {
    // The end of the cache's path, and where packages go below it.
    let kept: &[(&str, &str)] = match tool {
        Program::Cargo => &[("registry", "cache"), ("git", "db")],
        Program::Npm => &[(".npm", "_cacache")],
        Program::Pnpm => &[("pnpm/store", "")],
        Program::Yarn => &[(".cache/yarn", "")],
        Program::Pytest | Program::Python3 => &[(".cache/pip", "")],
        Program::Go => &[("pkg/mod", "")],
        Program::Bun => &[],
    };
    let mounted = private.mounts.iter().filter_map(|(own, cache)| {
        let (_, below) = kept.iter().find(|(end, _)| cache.ends_with(end))?;
        Some(own.join(below))
    });
    // A folder given by a variable, where the user has no cache.
    let given = kept.iter().filter_map(|(end, below)| {
        let name = Path::new(end).file_name()?;
        let own = private.folder.join(name);
        own.is_dir().then(|| own.join(below))
    });
    mounted.chain(given).collect()
}

/// pnpm falls back to another store when it cannot link from its own across
/// the mount: the one `node_modules` was installed from is named to it.
fn pnpm_store(home: &Path, root: &Path, private: &Private) -> Vec<(OsString, OsString)> {
    let own = home.join(".local/share/pnpm/store");
    let same_disk = fs::metadata(&own)
        .and_then(|a| fs::metadata(root).map(|b| a.dev() == b.dev()))
        .unwrap_or(false);
    if !same_disk || !private.mounts.iter().any(|(_, cache)| *cache == own) {
        return Vec::new();
    }
    ["npm_config_store_dir", "pnpm_config_store_dir"]
        .map(|name| (name.into(), own.clone().into_os_string()))
        .into()
}

/// Gives a run the project's own caches for `tools`: mounted over the user's,
/// or named by a variable where the user has none. The `bool` says that no
/// package is in them yet.
fn caches_for(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    home: &Path,
    spec: &mut JailSpec,
    build_env: &mut Vec<(OsString, OsString)>,
    caches: Option<PathBuf>,
    (root, tmp): (&Path, &Path),
    tools: &[Program],
) -> Result<Option<(Private, bool)>, String> {
    // Its real path: what is missing in it is made and mounted by that name.
    let cargo_home = read("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".cargo"));
    let cargo_home = fs::canonicalize(&cargo_home).unwrap_or(cargo_home);
    let mut missing: Vec<(&str, &str)> = tools
        .iter()
        .flat_map(|tool| missing_caches(read, home, *tool, spec.contain))
        .collect();
    missing.dedup();
    let private = private_caches(
        spec,
        caches,
        (root, tmp),
        (home, &cargo_home),
        tools.contains(&Program::Cargo),
        !missing.is_empty(),
    )?;
    for (name, place) in missing {
        let under = private.as_ref().map_or(tmp, |p| &p.folder);
        let last = Path::new(place).file_name().unwrap_or_default();
        let own =
            caches::extra(under, last).map_err(|why| format!("{NO_CACHES}: {why}: {under:?}"))?;
        spec.rw.push(own.clone());
        build_env.push((name.into(), own.into_os_string()));
    }
    if let Some(private) = &private
        && tools.contains(&Program::Pnpm)
    {
        build_env.extend(pnpm_store(home, root, private));
    }
    // Asked before the run: a failed one may leave something behind.
    let cold = private.as_ref().is_some_and(|private| {
        let holds: Vec<PathBuf> = (tools.iter())
            .flat_map(|tool| package_folders(*tool, private))
            .collect();
        !holds.is_empty() && !holds.iter().any(|folder| caches::holds_files(folder))
    });
    Ok(private.map(|private| (private, cold)))
}

/// Builds the job: the scratch folder, the program found on the scrubbed
/// `PATH`, and the sandbox rules. Reads and makes folders: blocking.
fn job(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    home: Option<OsString>,
    (parent, caches): (Option<PathBuf>, Option<PathBuf>),
    plan: Plan,
    helper: PathBuf,
    mut build_env: Vec<(OsString, OsString)>,
    unreported: Unreported,
) -> Result<(Job, Option<(Private, bool)>), String> {
    let home = home
        .and_then(|path| fs::canonicalize(path).ok())
        .ok_or(REFUSED)?;
    let scratch = Scratch::unique(&parent.ok_or(NO_SANDBOX)?, "run").map_err(|_| COULD_NOT)?;
    let tool = plan.request.program;
    let tmp = scratch.path();
    let (mut spec, program, _) = sandbox(
        read,
        Some(home.clone().into_os_string()),
        &plan.folder.root,
        tool,
        tmp,
    )?;
    if let Some(locked) = plan.locked {
        spec.contain = true;
        spec.home = Some(home.clone());
        spec.locked = locked;
    }
    let private = caches_for(
        read,
        &home,
        &mut spec,
        &mut build_env,
        caches,
        (&plan.folder.root, scratch.path()),
        &[tool],
    )?;
    let job = Job {
        helper,
        spec,
        tool: Some(tool),
        program,
        argv: plan.request.args.iter().map(OsString::from).collect(),
        root: plan.folder.root,
        cwd: plan.folder.cwd,
        dir: plan.folder.dir,
        scratch,
        timeout: plan.request.timeout,
        build_env,
        unreported,
    };
    Ok((job, private))
}

/// The program found on the scrubbed `PATH`, that environment and the rules
/// for them, with `tmp` as the private temp folder.
type Sandbox = (JailSpec, PathBuf, Vec<(OsString, OsString)>);

fn sandbox(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    home: Option<OsString>,
    root: &Path,
    tool: Program,
    tmp: &Path,
) -> Result<Sandbox, String> {
    let canonical = |path: OsString| fs::canonicalize(path).ok();
    let home = home.and_then(canonical).ok_or(REFUSED)?;
    let env = scrub(read, root, tmp);
    let path = env.iter().find(|(name, _)| name == "PATH").map(|(_, v)| v);
    let program = find(tool, root, path.map(OsString::as_os_str)).ok_or(NOT_FOUND)?;
    let var = |name: &str| read(name).and_then(canonical);
    let started = started(tool, root, &program, path.map(OsString::as_os_str));
    let layout = Layout {
        tool,
        home: home.clone(),
        root: root.to_path_buf(),
        program: program.clone(),
        tmp: tmp.to_path_buf(),
        vars: Vars {
            // By its real path, also when `~/.cargo` is a link.
            cargo_home: var("CARGO_HOME").or_else(|| fs::canonicalize(home.join(".cargo")).ok()),
            rustup_home: var("RUSTUP_HOME"),
            goroot: var("GOROOT"),
        },
        started,
    };
    let resolve = |p: &Path| crate::runtime::jail::resolve(p);
    let spec = toolchain_spec_listed(&layout, &resolve, &crate::runtime::jail::list)
        .map_err(|why| sandbox_text(&why, tool, &program))?;
    // The scrubbed environment has no `HOME` of its own to give the helper.
    let mut env = env;
    if !env.iter().any(|(name, _)| name == "HOME") {
        env.push((OsString::from("HOME"), home.into_os_string()));
    }
    Ok((spec, program, env))
}

/// What the run starts, with what each executable says of itself: the program,
/// the interpreter its first line asks for and, for a package manager, the
/// `node` on the `PATH`, which its wrappers and scripts start. Only small reads
/// of the executables: blocking.
pub(super) fn started(
    tool: Program,
    root: &Path,
    program: &Path,
    path: Option<&OsStr>,
) -> Vec<Started> {
    let asked = read_head(program, ELF_HEAD_BYTES).and_then(|head| parse_shebang(&head));
    let interpreter = match asked {
        // A regular file only: opening a FIFO would wait for a writer.
        Some(Interpreter::Path(file)) => executable(file),
        Some(Interpreter::OnPath(name)) => on_path(&name, path),
        None => None,
    };
    let node = matches!(tool, Program::Npm | Program::Pnpm | Program::Yarn)
        .then(|| on_path("node", path))
        .flatten();
    [Some(program.to_path_buf()), interpreter, node]
        .into_iter()
        .flatten()
        .filter(|file| !file.starts_with(root))
        .map(|file| Started {
            lib_dirs: elf_search_dirs(&file),
            loader: read_loader(&file).and_then(|loader| fs::canonicalize(loader).ok()),
            file,
        })
        .collect()
}

/// The places the sandbox can grant `tool` from, for the refusal.
fn places(tool: Program) -> &'static str {
    match tool {
        Program::Cargo => "the system packages or rustup",
        Program::Bun => "the system packages or bun's installer",
        Program::Npm | Program::Pnpm | Program::Yarn => {
            "the system packages, Homebrew or a node version manager"
        }
        Program::Go | Program::Pytest | Program::Python3 => "the system packages or Homebrew",
    }
}

fn sandbox_text(why: &Refusal, tool: Program, program: &Path) -> String {
    match why {
        Refusal::Root(_) => REFUSED,
        // The path comes from the environment: quoted and escaped.
        Refusal::Program(_) | Refusal::InRoot(_) => {
            let places = places(tool);
            return format!(
                "the program at {program:?} is not in a place the sandbox can grant: put one from {places} first on the PATH, or run the command in a pane"
            );
        }
        Refusal::Interpreter(python) => return interpreter_text(python),
        _ => NO_SANDBOX,
    }
    .to_owned()
}

/// Names the python3 the PATH resolved to and why it cannot run (#794). The
/// path is quoted and escaped: it comes from the environment, not from a fixed
/// text.
fn interpreter_text(python: &Path) -> String {
    let system = SYSTEM_RX.join(", ");
    format!(
        "python3 at {python:?} is outside the sandbox's system paths ({system}) and is not a self-contained install (pyenv, uv); what it needs cannot be read. Put a system python3 first on the PATH or run pytest directly"
    )
}

/// The executable file `tool` names: the project's pytest venv first, then the
/// first hit on `path`, with every link followed. The venv is the project's
/// own, so it counts only while it stays in the project: a link to `/bin/sh`
/// there is a shell, and the model chooses the arguments.
pub(super) fn find(tool: Program, root: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
    let venv = (tool == Program::Pytest)
        .then(|| executable(root.join(".venv/bin/pytest")))
        .flatten()
        .filter(|real| real.starts_with(root));
    venv.or_else(|| on_path(tool.name(), path))
}

/// The real path of `candidate` when it is a file that can be executed.
fn executable(candidate: PathBuf) -> Option<PathBuf> {
    let real = fs::canonicalize(candidate).ok()?;
    let meta = fs::metadata(&real).ok()?;
    (meta.is_file() && meta.permissions().mode() & 0o111 != 0).then_some(real)
}

/// The first `name` on `path` that can be executed, with every link followed.
fn on_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    path.into_iter()
        .flat_map(std::env::split_paths)
        .find_map(|dir| executable(dir.join(name)))
}

/// What the run did to the watched git places, as text for the model: the
/// names are the program's, so they sit inside the data wrapper. This is the
/// one place that reads an integrity kind.
pub(super) fn changes_note(changes: &[Change], nonce: &str) -> Option<String> {
    if changes.is_empty() {
        return None;
    }
    let checked = |kind: Kind| matches!(kind, Kind::Added | Kind::Changed | Kind::Removed);
    let list: Vec<String> = changes
        .iter()
        .filter(|change| checked(change.kind))
        .map(|change| {
            let what = match change.kind {
                Kind::Added => "added",
                Kind::Changed => "changed",
                _ => "removed",
            };
            format!("{what} {}", change.path.display())
        })
        .collect();
    let mut note = String::new();
    if changes.iter().any(|change| !checked(change.kind)) {
        note.push_str(
            "\ncould not verify git hooks and config after this run: treat the project as \
             tainted and tell the user.",
        );
    }
    if !list.is_empty() {
        note.push_str("\ngit hooks or config changed during the run (not reverted):\n");
        note.push_str(&label::wrap(nonce, &list.join("\n")));
    }
    Some(note)
}
