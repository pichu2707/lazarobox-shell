//! `run_shell` in the host: one command line, judged as `run_command` judges a
//! call and run in the same jail, with the folders of every tool. No set holds
//! the tool yet, so only tests call it: it is wired in after its security
//! review.

// Nothing but the tests reaches it until then, and they run on Linux only.
#![cfg_attr(any(not(test), not(target_os = "linux")), allow(dead_code))]

use super::*;
use crate::app::{RunEvent, RunScope};
use crate::core::ai::chat::{
    RAN_UNASKED,
    engine::{Answer, CallId, Decision},
};
use crate::core::ai::toolchain::{command_line_grants, join_grants};
use crate::core::ai::tools::allow::{TIMEOUT_DEFAULT, TIMEOUT_MAX};
use crate::core::ai::tools::paths::is_build_file;
use crate::core::ai::tools::shell::{
    Class, Classified, DiskChecks, Permit, Place, ReadTarget, Verb, Work as Does, check_text,
    classify, is_secret_path, read_parts, user_asked,
};
use crate::runtime::run_check;
use crate::runtime::tools::changes::{self, Files, Report};
use crate::runtime::tools::host::Locality;
use crate::runtime::tools::host::exec::Tell;
use crate::runtime::tools::host::files::lock_set;
use std::cell::Cell;

/// Whether `root` has a repository: an empty `.git` is what a killed run left.
fn is_repository(root: &Path) -> bool {
    let git = root.join(".git");
    exists(&git) && fs::read_dir(&git).map_or(true, |mut entries| entries.next().is_some())
}

/// A command could make a repository where there is none, with a hook git
/// would later run outside the sandbox: the name is locked too, and the
/// runner makes it, empty, for the run.
fn reserve_git(locked: &mut Vec<PathBuf>, root: &Path) {
    let git = root.join(".git");
    if !exists(&git) {
        locked.push(git);
    }
}

/// The tools whose folders a command line may use.
const TOOLS: [Program; 8] = [
    Program::Cargo,
    Program::Npm,
    Program::Pnpm,
    Program::Yarn,
    Program::Bun,
    Program::Go,
    Program::Python3,
    Program::Pytest,
];
/// Settings that make git start a program, turned off over the repository's.
const GIT_OFF: [(&str, &str); 3] = [
    ("core.fsmonitor", "false"),
    ("core.hooksPath", "/dev/null"),
    ("core.pager", "cat"),
];
const BLOCKED: &str = "this conversation read GitHub text: a free command is not run until the user lifts the block; call run_in_pane to type it";
const SCRIPTS_AGAIN: &str =
    "in run mode, later runs of these same script lines in this chat start without asking";
const CHANGED_BEFORE: &str = "an earlier command of this chat may have changed what this runs";
const NOT_SHOWN: &str = "runs a script not shown here";
const WORKTREE: &str =
    "git cannot read a linked worktree inside the sandbox: run_in_pane runs it in a terminal";
const NO_REPOSITORY: &str = "this folder has no git repository, and .git is reserved in the sandbox: call run_in_pane so the user runs `git init` in a terminal";
/// The most entries of a folder looked through before a deletion of it asks.
const DELETE_WALK: usize = 5_000;
/// Words that may stand before the program of a command.
const BEFORE_PROGRAM: [&str; 15] = [
    "!", "{", "if", "then", "else", "elif", "do", "while", "until", "time", "env", "nohup",
    "command", "exec", "nice",
];
const NO_BASH: &str = "no bash was found on this system: nothing can run a command line";
const NOT_RUN: &str = "not approved: nothing ran";
const CHANGED: &str = "the folder, the scripts or the protections changed after the question: nothing ran; call run_shell again";
const WAY_OUT: &str = "note: a program was not found, or is in a folder the sandbox cannot run from: call run_in_pane to run this in the user's terminal";
const OWN_CACHES: &str = "package caches are this project's own, not the user's";
const OTHER_FOLDER: &str = "the command changes folder: scripts of other folders are not shown";

/// The arguments of a `run_shell` call.
pub(in crate::runtime::tools::host) struct ShellCall {
    pub command: String,
    pub cwd: Option<String>,
    pub timeout_secs: Option<u64>,
}

/// A command line that may be asked about. What it holds must still be so
/// after the `y`.
struct ShellPlan {
    folder: Folder,
    timeout: Duration,
    class: Classified,
    /// The `scripts` of the folder's `package.json`, when the line names a
    /// package manager.
    scripts: Option<String>,
    /// The script lines the prompt shows.
    shown: Option<String>,
    key: StageKey,
    unprotected: Option<String>,
    /// What the run gets read-only; `None` when it cannot be contained.
    locked: Option<Vec<PathBuf>>,
    /// What may start it with no prompt in `run` mode.
    permit: Option<Permit>,
    history: Option<bool>,
}

impl ShellPlan {
    fn same_as(&self, other: &ShellPlan) -> bool {
        (&self.folder.root, &self.folder.cwd) == (&other.folder.root, &other.folder.cwd)
            && self.class == other.class
            && self.scripts == other.scripts
            && self.shown == other.shown
            && self.unprotected == other.unprotected
    }
}

/// A command line that was judged and waits for its answer.
pub(in crate::runtime::tools::host) struct Prepared(ShellPlan);

/// Judges the call: the refusal the model gets, or what to ask.
pub(in crate::runtime::tools::host) async fn prepare(
    host: &ToolHost,
    scope: &TurnScope,
    call: &ShellCall,
) -> Result<(Prepared, ApprovalAsk), String> {
    let asked = plan(host, scope, call, None).await?;
    if host.exec.gate.is_busy(asked.key) {
        return Err(CHAT_BUSY.to_owned());
    }
    let ask = ask_for(host, scope, call, &asked);
    Ok((Prepared(asked), ask))
}

/// Judges an answered call again and runs it.
pub(in crate::runtime::tools::host) async fn finish(
    host: &ToolHost,
    scope: &TurnScope,
    id: CallId,
    call: &ShellCall,
    prepared: Prepared,
    answer: Answer,
) -> ((Outcome, ToolStatus, String), Option<Work>) {
    let mut notices = Vec::new();
    let done = attempt(host, scope, id, call, prepared.0, answer, &mut notices).await;
    for line in notices {
        let _ = scope.events.send(StreamEvent::Notice(line)).await;
    }
    let (end, ran) = done.unwrap_or_else(|why| (ended(ToolStatus::Error, why.clone(), &why), None));
    (end, ran.map(|(_, work)| work))
}

/// [`prepare`], the question and [`finish`], as the host does them around the
/// announcement of the call.
#[cfg(test)]
pub(in crate::runtime::tools::host) async fn call(
    host: &ToolHost,
    scope: &TurnScope,
    id: CallId,
    call: &ShellCall,
) -> ((Outcome, ToolStatus, String), Option<Work>) {
    match prepare(host, scope, call).await {
        Ok((prepared, ask)) => {
            let answer = scope.approver.ask(id, &ask).await;
            finish(host, scope, id, call, prepared, answer).await
        }
        Err(why) => (ended(ToolStatus::Error, why.clone(), &why), None),
    }
}

async fn attempt(
    host: &ToolHost,
    scope: &TurnScope,
    id: CallId,
    call: &ShellCall,
    asked: ShellPlan,
    answer: Answer,
    notices: &mut Vec<String>,
) -> Result<Done, String> {
    // An answer with no prompt counts only where this host's own ask allowed
    // it.
    let prompted = answer != Answer::Decided(Decision::Unprompted);
    let permit = if prompted {
        Permit::by_yes(&call.command, &answer)
    } else {
        asked.permit.clone()
    };
    let permit = permit.ok_or(NOT_RUN)?;
    // The disk may have changed while the prompt was open.
    if !asked.folder.unchanged() {
        return Err(CHANGED.to_owned());
    }
    let still =
        |now: &ShellPlan| asked.same_as(now) && (prompted || now.permit.as_ref() == Some(&permit));
    let now = plan(host, scope, call, asked.history).await?;
    if !still(&now) {
        return Err(CHANGED.to_owned());
    }
    let slot = (host.exec.gate.acquire(now.key).await).map_err(|why| why.text().to_owned())?;
    // Told before the last look at the disk: the channel may be full.
    if asked.class.effects.reads_github {
        let _ = scope.events.send(StreamEvent::GithubStarted).await;
    }
    // The wait for a slot may be long.
    let last = plan(host, scope, call, asked.history).await;
    if !last.is_ok_and(|last| still(&last)) || !asked.folder.unchanged() {
        return Err(CHANGED.to_owned());
    }
    remember(host, scope, &asked, prompted);
    let why = permit.why();
    // A full channel drops a telling; the next one holds the last lines
    // anyway. Only a chat gets here, so there is a row to show them under.
    let events = scope.events.clone();
    let live = move |lines| events.try_send(StreamEvent::ToolLive { id, lines }).is_ok();
    let row = (id, &scope.events);
    let mut done = start(host, permit, asked, now.locked, notices, (&live, row)).await;
    drop(slot);
    if let (Some(why), Ok((end, _))) = (why, &mut done) {
        let note = format!("{RAN_UNASKED}{why}");
        end.0.text.push('\n');
        end.0.text.push_str(&note);
        notices.push(note);
    }
    done
}

/// What this run leaves behind for the next ones: the script lines the user
/// approved, and what it may bring or change. Told before the start.
fn remember(host: &ToolHost, scope: &TurnScope, plan: &ShellPlan, prompted: bool) {
    let key = plan.key;
    let work = plan.class.unasked();
    if prompted {
        let mut approved = lock_set(&host.exec.approved);
        for line in script_lines_of(plan.shown.as_deref()) {
            approved.insert((key, plan.folder.cwd.clone(), line.to_owned()));
        }
        // The user looked, and was told that something may have changed: for
        // these tools they did.
        if let Some(Does::Parts(parts)) = work.as_ref().map(|u| u.work())
            && let Some(cleared) = lock_set(&host.exec.changed).get_mut(&key.pane())
        {
            cleared.extend(parts.iter().map(|(program, _)| *program));
        }
    }
    // A command of any other kind may write what a later build runs.
    if work.is_none() {
        host.exec.mark_changed(key);
    }
    if plan.class.effects.network {
        scope.fetched.store(true, Ordering::Relaxed);
    }
    // Before the start, as for `gh`: the output is GitHub's text.
    if plan.class.effects.reads_github {
        scope.github_read.store(true, Ordering::Relaxed);
        scope.shell_blocked.store(true, Ordering::Relaxed);
    }
}

/// The lines of a script block that are the project's scripts.
fn script_lines_of(shown: Option<&str>) -> impl Iterator<Item = &str> {
    (shown.into_iter())
        .flat_map(|text| text.split('\n'))
        .filter(|line| !line.starts_with(NOTE_MARK))
}

fn ask_for(host: &ToolHost, scope: &TurnScope, call: &ShellCall, plan: &ShellPlan) -> ApprovalAsk {
    let note = |text: &str| Some(format!("{NOTE_MARK}{text}"));
    let scripts = script_lines_of(plan.shown.as_deref()).next().is_some();
    let again = scripts.then(|| note(SCRIPTS_AGAIN)).flatten();
    let unseen = |work: &Does| match (work, lock_set(&host.exec.changed).get(&plan.key.pane())) {
        (Does::Parts(parts), Some(cleared)) => {
            parts.iter().any(|(program, _)| !cleared.contains(program))
        }
        _ => false,
    };
    let changed = (plan.class.unasked())
        .is_some_and(|u| unseen(u.work()))
        .then(|| note(CHANGED_BEFORE))
        .flatten();
    let own = plan.locked.is_some().then(|| note(OWN_CACHES)).flatten();
    // What a dropped run changed is told before the next one is allowed.
    let left = (lock_set(&host.exec.left).get(&plan.key.pane()))
        .into_iter()
        .flatten()
        .flat_map(Report::lines)
        .map(|line| format!("{NOTE_MARK}{line}"))
        .collect::<Vec<_>>();
    let script: Vec<String> = [plan.shown.clone(), again, changed, own]
        .into_iter()
        .flatten()
        .chain(left)
        .collect();
    ApprovalAsk::Shell {
        command: call.command.clone(),
        cwd: shown_folder(&plan.folder.root, &plan.folder.cwd).unwrap_or_default(),
        script: (!script.is_empty()).then(|| script.join("\n")),
        timeout_secs: plan.timeout.as_secs(),
        cloud: scope.cloud(),
        earlier: earlier_note(&host.exec.sink(plan.key).peek()),
        unprotected: plan.unprotected.clone(),
        effects: plan.class.effects,
        non_latin: plan.class.non_latin,
        unasked: plan.permit.as_ref().and_then(Permit::why),
    }
}

/// The checks of `run_command`, in its order; the first refusal is the text
/// the model gets.
async fn plan(
    host: &ToolHost,
    scope: &TurnScope,
    call: &ShellCall,
    seen: Option<bool>,
) -> Result<ShellPlan, String> {
    // A chat's tool: no worker has it.
    let (Some(key), None) = (scope.stage_key, &scope.read_scope) else {
        return Err(refusal_text(ToolError::UnknownTool).into());
    };
    if !scope.families.contains(Family::Exec) || !scope.families.contains(Family::Shell) {
        return Err(refusal_text(ToolError::UnknownTool).into());
    }
    if !host.exec.jailed() {
        return Err(NO_JAIL.into());
    }
    check_text(&call.command).map_err(|why| why.text())?;
    staged(&host.stages, key)?;
    let env = host.scope_env(scope);
    let origin = scope.origin.clone();
    let (command, cwd) = (call.command.clone(), call.cwd.clone());
    let (helper, probe) = (host.exec.helper.clone(), host.exec.containment.clone());
    let (read, home) = (host.exec.read.clone(), host.home.clone());
    let parent = scratch_parent(host);
    let contained = host.exec.contained.load(Ordering::Relaxed);
    let seconds = call.timeout_secs.unwrap_or(TIMEOUT_DEFAULT as u64);
    let timeout = Duration::from_secs(seconds.clamp(1, TIMEOUT_MAX as u64));
    let blocked = scope.shell_blocked.load(Ordering::Relaxed);
    let cloud = scope.cloud();
    let local = scope.locality == Locality::Local && !scope.ollama_cloud;
    let typed = scope.typed.clone();
    let fetched = scope.fetched.load(Ordering::Relaxed);
    let edited = lock(&host.stages).edited(key);
    let changed = lock_set(&host.exec.changed).get(&key.pane()).cloned();
    let approved: Vec<(PathBuf, String)> = (lock_set(&host.exec.approved).iter())
        .filter(|(chat, ..)| *chat == key)
        .map(|(_, cwd, line)| (cwd.clone(), line.clone()))
        .collect();
    let mut plan = tokio::task::spawn_blocking(move || -> Result<ShellPlan, Cow<'static, str>> {
        let (roots, root) = root_of(&env, &origin)?;
        let rel = match cwd.as_deref() {
            Some(text) => plain_below(&root, text).ok_or(REFUSED)?,
            None => PathBuf::new(),
        };
        let cwd = folder_of(&env, &roots, &root, &rel, None, &[])?;
        if shown_folder(&root, &cwd).is_none() {
            return Err(UNSHOWABLE.into());
        }
        let package = Package::read(Program::Npm, &cwd);
        let names = package
            .as_ref()
            .map_or_else(|_| Vec::new(), |p| p.names(Program::Npm));
        let place = Place {
            home: roots.home(),
            root: &root,
            cwd: &rel,
        };
        let class =
            classify(&command, &place, &names).map_err(|why| Cow::Borrowed(why.text()))?;
        if blocked && class.class == Class::Free {
            return Err(BLOCKED.into());
        }
        let parts = segments(&command);
        let runs_git = |verb: Option<&str>| {
            parts.iter().any(|words| {
                let rest = words.iter().skip(1).find(|w| !w.starts_with('-'));
                words.first().is_some_and(|w| w == "git")
                    && verb.is_none_or(|verb| rest.is_some_and(|w| w == verb))
            })
        };
        // Only the root's own name is reserved: another folder may get one.
        let init_here = parts.iter().any(|words| {
            matches!(words.as_slice(), [git, init, rest @ ..] if git == "git" && init == "init"
                && rest.iter().all(|w| w.starts_with('-') || w == "."))
        });
        if init_here && cwd == root && !is_repository(&root) {
            return Err(NO_REPOSITORY.into());
        }
        let (scripts, mut shown) = scripts_of(&command, &root, &cwd, timeout)?;
        if runs_git(None) && root.join(".git").is_file() {
            let note = format!("{NOTE_MARK}{WORKTREE}");
            shown = Some(shown.map_or(note.clone(), |shown| format!("{shown}\n{note}")));
        }
        let folder = Folder::open(&root, &cwd).ok_or(Cow::Borrowed(REFUSED))?;
        let mut places = locked::places(&folder.root);
        reserve_git(&mut places.locked, &folder.root);
        let tried = helper.and_then(|helper| {
            let scratch = Scratch::unique(parent.as_deref()?, "probe").ok()?;
            let tmp = scratch.path();
            let ((mut spec, _, env), _) = sandbox_of(&*read, home.clone(), &folder.root, tmp, &TOOLS).ok()?;
            spec.home = home.and_then(|home| fs::canonicalize(home).ok());
            spec.locked = places.locked.clone();
            let said = probe(&helper, &spec, &env, &folder.cwd);
            scratch.finish();
            said
        });
        let (locked, unprotected) = match tried {
            Some(Uncontained::Refused(why)) if contained => return Err(not_set_up(&why).into()),
            // A command nothing was read from never runs without.
            Some(Uncontained::Refused(why)) if class.class == Class::Free => {
                return Err(format!(
                    "this command needs protections this system does not allow ({}): nothing ran. Use run_command, or run_in_pane",
                    cut(&visible(&why), REASON_SHOWN)
                )
                .into());
            }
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
        // What the text of a command cannot show is judged on the disk.
        let history = Cell::new(seen);
        let permit = (!blocked && locked.is_some())
            .then(|| {
                let disk = Disk {
                    env: &env,
                    folder: &folder,
                    command: &command,
                    scope: RunScope {
                        root: folder.root.clone(),
                        cloud,
                        local,
                    },
                    timeout,
                    shown: shown.as_deref(),
                    edited: &edited,
                    approved: &approved,
                    changed: changed.as_ref(),
                    fetched,
                    history: &history,
                };
                let from_root = folder.cwd.strip_prefix(&folder.root).ok()?.to_str()?;
                match class.unasked() {
                    Some(unasked) => unasked.clear(&disk),
                    None => user_asked(&command, from_root, &typed)?.clear(&disk),
                }
            })
            .flatten();
        Ok(ShellPlan {
            permit,
            history: history.get(),
            folder,
            timeout,
            class,
            scripts,
            shown,
            key,
            unprotected,
            locked,
        })
    })
    .await
    .map_err(|_| COULD_NOT)??;
    plan.key = key;
    Ok(plan)
}

/// The disk of one call, as [`DiskChecks`] asks about it.
struct Disk<'a> {
    env: &'a ToolEnv,
    folder: &'a Folder,
    command: &'a str,
    scope: RunScope,
    timeout: Duration,
    shown: Option<&'a str>,
    edited: &'a [PathBuf],
    /// The script lines the user approved, by folder.
    approved: &'a [(PathBuf, String)],
    /// The tools the user has looked at since something may have changed;
    /// `None` while nothing has.
    changed: Option<&'a Vec<Program>>,
    fetched: bool,
    /// What the history check said, once asked.
    history: &'a Cell<Option<bool>>,
}

impl DiskChecks for Disk<'_> {
    fn cwd(&self) -> bool {
        self.folder.unchanged() && self.folder.cwd.starts_with(&self.folder.root)
    }

    fn links(&self, targets: &[ReadTarget]) -> bool {
        targets.iter().all(|target| {
            fs::canonicalize(self.folder.cwd.join(&target.input)).is_ok_and(|real| {
                real.strip_prefix(&self.folder.root)
                    .is_ok_and(|inside| inside.components().all(|c| c.as_os_str() != ".git"))
            })
        })
    }

    // The pane's own check of a read: refused places and what a search walks.
    fn walk(&self, _: &[ReadTarget]) -> bool {
        read_parts(self.command).is_some_and(|parts| {
            parts.into_iter().all(|part| {
                let cwd = self.folder.cwd.clone();
                let checked = run_check::check_parsed(self.env, CallId(0), cwd, part, &self.scope);
                matches!(checked, RunEvent::Checked { .. })
            })
        })
    }

    fn git_config(&self, verb: Verb) -> bool {
        !matches!(verb, Verb::GitStatus | Verb::GitLog | Verb::GitDiff)
            || run_check::config_is_inert(&self.folder.cwd, std::env::var_os("PATH"))
    }

    fn refs(&self, names: &[String]) -> bool {
        run_check::refs_are_commits(&self.folder.cwd, std::env::var_os("PATH"), names)
    }

    // Once a command: the looks before the start take what was seen.
    fn history(&self) -> bool {
        let seen = self.history.get().unwrap_or_else(|| {
            let path = std::env::var_os("PATH");
            run_check::history_is_clean(&self.folder.cwd, path, &is_secret_path)
        });
        self.history.set(Some(seen));
        seen
    }

    fn script_bodies(&self, program: Program, args: &[String]) -> bool {
        if !is_manager(program) {
            return true;
        }
        let (root, cwd) = (&self.folder.root, &self.folder.cwd);
        pinned(program, args.to_vec(), root, cwd, self.timeout).is_ok_and(|pin| {
            let shown = pin.and_then(|pin| pin.shown);
            // What is not shown was never approved.
            let hidden = (shown.iter())
                .flat_map(|text| text.split('\n'))
                .any(|line| line.starts_with(NOTE_MARK) && line.contains("not shown"));
            !hidden
                && script_lines_of(shown.as_deref())
                    .all(|line| (self.approved.iter()).any(|(at, seen)| at == cwd && seen == line))
        })
    }

    fn model_edits(&self, program: Program) -> bool {
        let seen = self
            .changed
            .is_none_or(|cleared| cleared.contains(&program));
        seen && !runs_edited(self.edited, &self.folder.root, &self.folder.cwd, self.shown)
    }

    fn untainted(&self) -> bool {
        !self.fetched
    }

    fn deletions(&self, paths: &[(String, bool)]) -> bool {
        let cwd = &self.folder.cwd;
        let spoken = paths
            .iter()
            .all(|(path, folder)| *folder || !cwd.join(path).is_dir());
        let paths: Vec<String> = paths.iter().map(|(path, _)| path.clone()).collect();
        spoken && may_delete(&self.folder.root, cwd, &paths)
    }
}

/// Whether the model wrote a file that a command would run: one that builds
/// run, or one that a script line names, with or without its extension.
fn runs_edited(edited: &[PathBuf], root: &Path, cwd: &Path, shown: Option<&str>) -> bool {
    let words: Vec<&str> = (shown.unwrap_or_default())
        .split(|c: char| !(c.is_alphanumeric() || "-_./".contains(c)))
        .map(|word| word.trim_start_matches("./"))
        .filter(|word| !matches!(*word, "" | "." | ".."))
        .collect();
    let named: Vec<&str> = (words.iter())
        .filter_map(|word| word.rsplit('/').find(|part| !part.is_empty()))
        .collect();
    edited.iter().any(|path| {
        let Ok(rel) = path.strip_prefix(root) else {
            return false;
        };
        let part = |part: Option<&OsStr>| {
            part.and_then(|name| name.to_str())
                .is_some_and(|name| named.contains(&name))
        };
        // A folder a script names holds what it runs: `node scripts/check`.
        let from = [Some(rel), path.strip_prefix(cwd).ok()];
        let inside =
            (from.into_iter().flatten()).any(|rel| words.iter().any(|word| rel.starts_with(word)));
        is_build_file(rel) || inside || part(rel.file_name()) || part(rel.file_stem())
    })
}

/// Whether every path is something of the project's own that a deletion can
/// reach by no link: not the project, and nothing of `.git` or `.lzr`, in a
/// named folder included.
pub(in crate::runtime::tools::host) fn may_delete(
    root: &Path,
    cwd: &Path,
    paths: &[String],
) -> bool {
    let kept =
        |name: &OsStr| name.eq_ignore_ascii_case(".git") || name.eq_ignore_ascii_case(locked::LZR);
    let mut seen = 0;
    paths.iter().all(|path| {
        let full = cwd.join(path);
        let Ok(rel) = full.strip_prefix(root) else {
            return false;
        };
        // As written is where it really is: no link on the way or at the end.
        if fs::canonicalize(&full).ok().as_deref() != Some(full.as_path())
            || rel.as_os_str().is_empty()
            || rel.components().any(|part| kept(part.as_os_str()))
        {
            return false;
        }
        let mut folders = vec![full];
        while let Some(at) = folders.pop() {
            if !fs::symlink_metadata(&at).is_ok_and(|meta| meta.is_dir()) {
                continue;
            }
            let Ok(entries) = fs::read_dir(&at) else {
                return false;
            };
            for entry in entries {
                seen += 1;
                match entry {
                    Ok(entry) if !kept(&entry.file_name()) && seen <= DELETE_WALK => {
                        folders.push(entry.path());
                    }
                    _ => return false,
                }
            }
        }
        true
    })
}

/// The words of each simple command of a line, from its program on. Quotes
/// and brackets split too: what is found is only shown or refused.
fn segments(command: &str) -> Vec<Vec<String>> {
    let assignment = |word: &str| {
        word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
    };
    command
        .split([';', '&', '|'])
        .map(|part| {
            let mut words: Vec<String> = (part
                .split([' ', '"', '\'', '(', ')', '`', '$', '<', '>']))
            .filter(|word| !word.is_empty())
            .skip_while(|word| BEFORE_PROGRAM.contains(word) || assignment(word))
            .map(str::to_owned)
            .collect();
            // What a shell is given to run is a command too.
            if matches!(
                words.first().map(String::as_str),
                Some("bash" | "sh" | "zsh")
            ) && let Some(at) = words.iter().position(|word| word == "-c")
            {
                words.drain(..=at);
            }
            words
        })
        .collect()
}

fn is_manager(program: Program) -> bool {
    matches!(
        program,
        Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun
    )
}

/// What a package manager's words run of the project.
enum Runs {
    /// As `run_command` would be given it.
    Script(Vec<String>),
    /// Something that cannot be told from here.
    Unknown,
    Nothing,
}

/// Reads `npm start`, `t`, `run-script`, flags before the verb and the short
/// forms of pnpm, yarn and bun.
fn runs(program: Program, words: &[String], has: &dyn Fn(&str) -> bool) -> Runs {
    let flags = words.iter().take_while(|w| w.starts_with('-')).count();
    let Some((verb, rest)) = words[flags..].split_first() else {
        return Runs::Nothing;
    };
    let args = |head: &[&str]| head.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let script = |name: &str| {
        if has(name) {
            Runs::Script(args(&["run", name]))
        } else {
            Runs::Unknown
        }
    };
    match verb.as_str() {
        verb @ ("install" | "i" | "ci" | "add") => {
            let verb = if verb == "i" { "install" } else { verb };
            let mut all = args(&[verb]);
            all.extend(rest.iter().cloned());
            Runs::Script(all)
        }
        "test" | "t" | "tst" => Runs::Script(args(&["test"])),
        verb @ ("start" | "stop" | "restart") => script(verb),
        "run" | "run-script" | "rum" | "urn" => {
            (rest.iter().find(|w| !w.starts_with('-'))).map_or(Runs::Nothing, |name| script(name))
        }
        name if program != Program::Npm => script(name),
        "exec" | "x" => Runs::Unknown,
        // A flag may have taken the word after it as its value.
        _ if flags > 0 => Runs::Unknown,
        _ => Runs::Nothing,
    }
}

/// The pin of one call of a package manager, read from its folder.
fn pinned(
    program: Program,
    args: Vec<String>,
    root: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Result<Option<Pin>, &'static str> {
    let package = Package::read(program, cwd)?;
    // A manager would walk up to scripts nothing here shows.
    if package.missing {
        return Err(NO_PACKAGE);
    }
    let request = RunRequest {
        program,
        args,
        cwd: PathBuf::new(),
        timeout,
    };
    bun_workspace(&request, &package, root, cwd)?;
    Ok(pin(&request, &package, root, cwd))
}

/// Whether a command starts something whose text is not on the line.
fn hidden_script(words: &[String]) -> bool {
    let Some((program, rest)) = words.split_first() else {
        return false;
    };
    let file = rest.iter().any(|w| !w.starts_with('-'));
    match program.as_str() {
        "make" | "just" | "npx" | "pnpx" | "bunx" | "uvx" | "source" | "." => true,
        // A runner before a manager: its scripts are not looked up.
        "timeout" | "xargs" | "stdbuf" | "setsid" | "find" => rest
            .iter()
            .any(|w| Program::parse(w).is_some_and(is_manager)),
        "bash" | "sh" | "zsh" | "node" | "python" | "python3" | "ruby" | "perl" | "deno" => {
            file && !rest
                .iter()
                .any(|w| matches!(w.as_str(), "-c" | "-e" | "-m"))
        }
        program => program.contains('/'),
    }
}

/// The `scripts` of the folder, pinned when the line runs a package manager,
/// and the lines of those it runs by name, which the prompt shows whole.
fn scripts_of(
    command: &str,
    root: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Result<(Option<String>, Option<String>), Cow<'static, str>> {
    let mut lines: Vec<String> = Vec::new();
    let mut scripts = None;
    let mut hidden = false;
    for words in segments(command) {
        hidden |= hidden_script(&words);
        let Some(program) = (words.first())
            .and_then(|word| Program::parse(word))
            .filter(|program| is_manager(*program))
        else {
            continue;
        };
        let package = Package::read(program, cwd)?;
        let args = match runs(program, &words[1..], &|name| package.body(name).is_some()) {
            Runs::Script(args) => args,
            Runs::Unknown => {
                hidden = true;
                continue;
            }
            Runs::Nothing => continue,
        };
        let Some(pin) = pinned(program, args, root, cwd, timeout)? else {
            continue;
        };
        scripts = Some(pin.scripts);
        for line in pin.shown.iter().flat_map(|shown| shown.split('\n')) {
            if !lines.iter().any(|seen| seen == line) {
                lines.push(line.to_owned());
            }
        }
    }
    let long: usize = (lines.iter())
        .filter(|line| !line.starts_with(NOTE_MARK))
        .map(|line| line.chars().count())
        .sum();
    if long > SCRIPT_SHOWN {
        return Err(TOO_LONG.into());
    }
    if hidden {
        lines.push(format!("{NOTE_MARK}{NOT_SHOWN}"));
    }
    if scripts.is_some() && command.split([' ', ';', '&', '|', '(']).any(|w| w == "cd") {
        lines.push(format!("{NOTE_MARK}{OTHER_FOLDER}"));
    }
    Ok((scripts, (!lines.is_empty()).then(|| lines.join("\n"))))
}

/// Whose folders a run gets. Without the containment it writes the user's own
/// caches, so a listed command gets its own tool's and nothing more.
pub(in crate::runtime::tools::host) fn tools_of(contained: bool, class: &Class) -> Vec<Program> {
    match class {
        _ if contained => TOOLS.to_vec(),
        Class::Listed { program, .. } => vec![*program],
        _ => Vec::new(),
    }
}

/// The rules of a command line: what every tool found here gets, added to what
/// bash needs. Also the bash, the scrubbed environment and those tools.
pub(in crate::runtime::tools::host) fn sandbox_of(
    read: &(dyn Fn(&str) -> Option<OsString> + Sync),
    home: Option<OsString>,
    root: &Path,
    tmp: &Path,
    wanted: &[Program],
) -> Result<(Sandbox, Vec<Program>), String> {
    let canonical = |path: OsString| fs::canonicalize(path).ok();
    let home = home.and_then(canonical).ok_or(REFUSED)?;
    let mut env = scrub(read, root, tmp);
    let bash = ["/usr/bin/bash", "/bin/bash"]
        .iter()
        .find_map(|path| executable(PathBuf::from(path)))
        .and_then(|path| fs::canonicalize(path).ok())
        .ok_or(NO_BASH)?;
    let resolve = |p: &Path| crate::runtime::jail::resolve(p);
    let layout = Layout {
        // Its arm grants nothing more for a program outside `$CARGO_HOME`.
        tool: Program::Cargo,
        home: home.clone(),
        root: root.to_path_buf(),
        program: bash.clone(),
        tmp: tmp.to_path_buf(),
        vars: Vars::default(),
        started: Vec::new(),
    };
    // Judges the root; a refusal here means nothing runs.
    let mut spec = toolchain_spec_listed(&layout, &resolve, &crate::runtime::jail::list)
        .map_err(|why| sandbox_text(&why, Program::Cargo, &bash))?;
    let mut tools = Vec::new();
    for &tool in wanted {
        // A tool that is not here, or cannot be jailed, adds nothing.
        if let Ok((more, ..)) = sandbox(read, Some(home.clone().into()), root, tool, tmp) {
            join_grants(&mut spec, more);
            tools.push(tool);
        }
    }
    let path = env.iter().find(|(name, _)| name == "PATH").map(|(_, v)| v);
    let bins: Vec<PathBuf> = path.iter().flat_map(|p| std::env::split_paths(p)).collect();
    command_line_grants(&mut spec, &home, &bins, &resolve)
        .map_err(|why| sandbox_text(&why, Program::Cargo, &bash))?;
    // The scrubbed environment has no `HOME` of its own to give the helper.
    if !env.iter().any(|(name, _)| name == "HOME") {
        env.push((OsString::from("HOME"), home.into_os_string()));
    }
    Ok(((spec, bash, env), tools))
}

/// What is set on top of the scrubbed environment.
fn extra_env(build_env: Vec<(OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let mut env = build_env;
    let mut set = |name: String, value: &str| env.push((name.into(), value.into()));
    set("GIT_CONFIG_NOSYSTEM".into(), "1");
    set("GIT_PAGER".into(), "cat");
    set("PAGER".into(), "cat");
    set("GIT_CONFIG_COUNT".into(), &GIT_OFF.len().to_string());
    for (at, (key, value)) in GIT_OFF.iter().enumerate() {
        set(format!("GIT_CONFIG_KEY_{at}"), key);
        set(format!("GIT_CONFIG_VALUE_{at}"), value);
    }
    env
}

async fn look(root: PathBuf) -> Result<Files, String> {
    tokio::task::spawn_blocking(move || changes::look(&root))
        .await
        .map_err(|_| COULD_NOT.to_owned())
}

/// Holds the look before a run: a run that is dropped is looked at as it
/// goes, on a thread of its own, and told by a later one.
struct Watch {
    epochs: std::sync::Arc<std::sync::Mutex<HashMap<crate::runtime::PaneId, u64>>>,
    /// The pane's conversation when the run started.
    epoch: u64,
    tell: std::sync::Arc<std::sync::OnceLock<Tell>>,
    before: Option<Files>,
    root: PathBuf,
    pane: crate::runtime::PaneId,
    left: std::sync::Arc<std::sync::Mutex<HashMap<crate::runtime::PaneId, Vec<Report>>>>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let Some(before) = self.before.take() else {
            return;
        };
        let (root, pane, left) = (self.root.clone(), self.pane, self.left.clone());
        let tell = self.tell.clone();
        let (epochs, epoch) = (self.epochs.clone(), self.epoch);
        std::thread::spawn(move || {
            let files = changes::compare(&before, &changes::look(&root));
            let lines = files.lines();
            if !files.changed_something() {
                return;
            }
            {
                let now = lock_set(&epochs);
                if now.get(&pane).copied().unwrap_or_default() != epoch {
                    return;
                }
                lock_set(&left).entry(pane).or_default().push(files);
            }
            // Not under the lock: the channel may be full.
            if let Some(tell) = tell.get() {
                tell(pane, epoch, lines);
            }
        });
    }
}

/// Starts the permitted line: nothing else can be run from here.
async fn start(
    host: &ToolHost,
    permit: Permit,
    plan: ShellPlan,
    locked: Option<Vec<PathBuf>>,
    notices: &mut Vec<String>,
    (live, (id, events)): (&LiveSink, (CallId, &tokio::sync::mpsc::Sender<StreamEvent>)),
) -> Result<Done, String> {
    let nonce = new_nonce().ok_or(COULD_NOT)?;
    let helper = host.exec.helper.clone().ok_or(NO_SANDBOX)?;
    let unreported = host.exec.sink(plan.key);
    let mut locked = fresh_locked(locked, &plan.folder.root);
    if let Some(locked) = &mut locked {
        reserve_git(locked, &plan.folder.root);
    }
    let (contained, locks) = (
        locked.is_some(),
        locked.as_ref().is_some_and(|l| !l.is_empty()),
    );
    let root = plan.folder.root.clone();
    let unprotected = plan.unprotected.clone();
    let argv = ["--noprofile", "--norc", "-c", "--", permit.command()].map(OsString::from);
    let (read, home) = (host.exec.read.clone(), host.home.clone());
    let (parent, caches) = (scratch_parent(host), caches_base(host));
    let build_env = extra_env(host.exec.build_env());
    let sink = unreported.clone();
    let (job, private) = tokio::task::spawn_blocking(move || -> Result<_, String> {
        let home = home
            .and_then(|path| fs::canonicalize(path).ok())
            .ok_or(REFUSED)?;
        let scratch = Scratch::unique(&parent.ok_or(NO_SANDBOX)?, "run").map_err(|_| COULD_NOT)?;
        let ((mut spec, program, _), tools) = sandbox_of(
            &*read,
            Some(home.clone().into()),
            &plan.folder.root,
            scratch.path(),
            &tools_of(locked.is_some(), &plan.class.class),
        )?;
        if let Some(locked) = locked {
            spec.contain = true;
            spec.home = Some(home.clone());
            spec.locked = locked;
        }
        let mut build_env = build_env;
        let private = caches_for(
            &*read,
            &home,
            &mut spec,
            &mut build_env,
            caches,
            (&plan.folder.root, scratch.path()),
            &tools,
        )?;
        let job = Job {
            helper,
            spec,
            tool: None,
            program,
            argv: argv.into(),
            root: plan.folder.root,
            cwd: plan.folder.cwd,
            dir: plan.folder.dir,
            scratch,
            timeout: plan.timeout,
            build_env,
            unreported: sink,
        };
        Ok((job, private))
    })
    .await
    .map_err(|_| COULD_NOT.to_owned())??;
    let launch = Launch {
        job,
        private,
        key_sink: unreported,
        shown: vec![
            "bash".to_owned(),
            "-c".to_owned(),
            permit.command().to_owned(),
        ],
        program: None,
        root,
        locks,
        contained,
        unprotected,
        offline: false,
    };
    let watched = launch.job.root.clone();
    let before = look(watched.clone()).await?;
    // Declared before the run, so it is dropped after it: the program is dead
    // when the dropped run is looked at.
    let mut watch = Watch {
        before: Some(before),
        root: watched.clone(),
        pane: plan.key.pane(),
        left: host.exec.left.clone(),
        tell: host.exec.tell.clone(),
        epochs: host.exec.epochs.clone(),
        epoch: host.files_epoch(plan.key.pane()),
    };
    let (mut end, ran) = report(host, launch, &nonce, notices, Some(live)).await;
    // From here on a stop kills nothing.
    let _ = events.send(StreamEvent::ToolEnded { id }).await;
    let after = look(watched).await?;
    let mine = (watch.before.take()).map(|before| changes::compare(&before, &after));
    let earlier = lock_set(&host.exec.left).remove(&plan.key.pane());
    for (files, dropped) in (earlier.into_iter().flatten())
        .map(|files| (files, true))
        .chain(mine.map(|files| (files, false)))
    {
        let Some(note) = files.note(&nonce) else {
            continue;
        };
        if dropped {
            end.0
                .text
                .push_str("\nchanged by an earlier command that did not finish:");
        }
        end.0.text.push_str(&note);
        // What was dropped was told as soon as it was known.
        if !dropped || host.exec.tell.get().is_none() {
            notices.extend(files.lines());
        }
    }
    let summary = &end.2;
    if summary.starts_with("exit code 127 ") || summary.starts_with("exit code 126 ") {
        end.0.text.push('\n');
        end.0.text.push_str(WAY_OUT);
    }
    Ok((end, ran))
}
