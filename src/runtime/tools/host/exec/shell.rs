//! `run_shell` in the host: one command line, judged as `run_command` judges a
//! call and run in the same jail, with the folders of every tool. No set holds
//! the tool yet, so only tests call it: it is wired in after its security
//! review.

// Nothing but the tests reaches it until then.
#![cfg_attr(not(test), allow(dead_code))]

use super::*;
use crate::app::RunEvent;
use crate::app::RunScope;
use crate::core::ai::chat::engine::{Answer, CallId, Decision};
use crate::core::ai::toolchain::{command_line_grants, join_grants};
use crate::core::ai::tools::allow::{TIMEOUT_DEFAULT, TIMEOUT_MAX};
use crate::core::ai::tools::paths::is_build_file;
use crate::core::ai::tools::shell::{Class, Classified, Place, check_text, classify};
use crate::core::ai::tools::shell_asked::{Wanted, user_asked};
use crate::runtime::run_check;
use crate::runtime::tools::host::Locality;
use crate::runtime::tools::host::files::lock_set;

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
/// Why a command ran without asking, as its row says it.
pub(in crate::runtime::tools::host) const ONLY_READS: &str = "it only reads inside the project";
pub(in crate::runtime::tools::host) const DECLARED: &str =
    "it only builds, tests or installs what the project declares";
pub(in crate::runtime::tools::host) const YOU_ASKED: &str = "you asked for it";
const BLOCKED: &str = "this conversation read GitHub text: a free command is not run until the user lifts the block; call run_in_pane to type it";
const SCRIPTS_AGAIN: &str =
    "in run mode, later runs of these same scripts in this chat start without asking";
/// The most entries of a folder looked through before a deletion of it asks.
const DELETE_WALK: usize = 5_000;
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
    /// Why it may start without a prompt in `run` mode.
    unasked: Option<&'static str>,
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

/// Judges the call, asks, judges it again and runs it.
pub(in crate::runtime::tools::host) async fn call(
    host: &ToolHost,
    scope: &TurnScope,
    call: &ShellCall,
) -> ((Outcome, ToolStatus, String), Option<Work>) {
    let mut notices = Vec::new();
    let done = attempt(host, scope, call, &mut notices).await;
    for line in notices {
        let _ = scope.events.send(StreamEvent::Notice(line)).await;
    }
    let (end, ran) = done.unwrap_or_else(|why| (ended(ToolStatus::Error, why.clone(), &why), None));
    (end, ran.map(|(_, work)| work))
}

async fn attempt(
    host: &ToolHost,
    scope: &TurnScope,
    call: &ShellCall,
    notices: &mut Vec<String>,
) -> Result<Done, String> {
    let asked = plan(host, scope, call).await?;
    if host.exec.gate.is_busy(asked.key) {
        return Err(CHAT_BUSY.to_owned());
    }
    let ask = ask_for(host, scope, call, &asked);
    let id = CallId(host.next.fetch_add(1, Ordering::Relaxed));
    let unasked = match scope.approver.ask(id, &ask).await {
        Answer::Decided(Decision::Sent) => None,
        // Only where this host's own ask allowed it.
        Answer::Decided(Decision::Unprompted) if asked.unasked.is_some() => asked.unasked,
        _ => return Err(NOT_RUN.to_owned()),
    };
    // The disk may have changed while the prompt was open.
    if !asked.folder.unchanged() {
        return Err(CHANGED.to_owned());
    }
    let still =
        |now: &ShellPlan| asked.same_as(now) && (unasked.is_none() || now.unasked == unasked);
    let now = plan(host, scope, call).await?;
    if !still(&now) {
        return Err(CHANGED.to_owned());
    }
    let permit = (host.exec.gate.acquire(now.key).await).map_err(|why| why.text().to_owned())?;
    // The wait for a slot may be long.
    let last = plan(host, scope, call).await;
    let same = last.is_ok_and(|last| still(&last));
    if !same || !asked.folder.unchanged() {
        return Err(CHANGED.to_owned());
    }
    if unasked.is_none()
        && let (Some(scripts), Some(_)) = (&now.scripts, &now.shown)
    {
        let approved = (now.key, now.folder.cwd.clone(), scripts.clone());
        lock_set(&host.exec.approved).insert(approved);
    }
    // Before the start, as for `gh`: the output is GitHub's text.
    if asked.class.effects.reads_github {
        scope.github_read.store(true, Ordering::Relaxed);
        let _ = scope.events.send(StreamEvent::GithubStarted).await;
    }
    let mut done = start(host, call, asked, now.locked, notices).await;
    if let (Some(why), Ok((end, _))) = (unasked, &mut done) {
        let note = format!("ran without asking: {why}");
        end.0.text.push('\n');
        end.0.text.push_str(&note);
        notices.push(note);
    }
    drop(permit);
    done
}

fn ask_for(host: &ToolHost, scope: &TurnScope, call: &ShellCall, plan: &ShellPlan) -> ApprovalAsk {
    let own = plan
        .locked
        .is_some()
        .then(|| format!("{NOTE_MARK}{OWN_CACHES}"));
    let again = (plan.shown.is_some()).then(|| format!("{NOTE_MARK}{SCRIPTS_AGAIN}"));
    let script: Vec<String> = [plan.shown.clone(), again, own]
        .into_iter()
        .flatten()
        .collect();
    ApprovalAsk::Shell {
        command: call.command.clone(),
        cwd: shown_folder(&plan.folder.root, &plan.folder.cwd).unwrap_or_default(),
        script: (!script.is_empty()).then(|| script.join("\n")),
        timeout_secs: plan.timeout.as_secs(),
        cloud: scope.cloud(),
        earlier: earlier_note(&host.exec.sink(plan.key).peek()),
        unprotected: plan.unprotected.clone(),
        unasked: plan.unasked,
    }
}

/// The checks of `run_command`, in its order; the first refusal is the text
/// the model gets.
async fn plan(host: &ToolHost, scope: &TurnScope, call: &ShellCall) -> Result<ShellPlan, String> {
    // A chat's tool: no worker has it.
    let (Some(key), None) = (scope.stage_key, &scope.read_scope) else {
        return Err(refusal_text(ToolError::UnknownTool).into());
    };
    if !scope.families.contains(Family::Exec) {
        return Err(refusal_text(ToolError::UnknownTool).into());
    }
    if !host.exec.jailed() {
        return Err(NO_JAIL.into());
    }
    check_text(&call.command).map_err(|why| why.text())?;
    staged(&host.stages, key)?;
    let env = host.scope_env(scope);
    let origin = scope.origin.clone();
    let local = scope.locality == Locality::Local && !scope.ollama_cloud;
    let (command, cwd) = (call.command.clone(), call.cwd.clone());
    let (helper, probe) = (host.exec.helper.clone(), host.exec.containment.clone());
    let (read, home) = (host.exec.read.clone(), host.home.clone());
    let parent = scratch_parent(host);
    let contained = host.exec.contained.load(Ordering::Relaxed);
    let seconds = call.timeout_secs.unwrap_or(TIMEOUT_DEFAULT as u64);
    let timeout = Duration::from_secs(seconds.clamp(1, TIMEOUT_MAX as u64));
    let blocked = scope.github_read.load(Ordering::Relaxed);
    let cloud = scope.cloud();
    let typed = scope.typed.clone();
    let edited = lock(&host.stages).edited(key);
    let approved: Vec<(PathBuf, String)> = (lock_set(&host.exec.approved).iter())
        .filter(|(chat, ..)| *chat == key)
        .map(|(_, cwd, scripts)| (cwd.clone(), scripts.clone()))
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
            classify(&command, &place, local, &names).map_err(|why| Cow::Borrowed(why.text()))?;
        if blocked && class.class == Class::Free {
            return Err(BLOCKED.into());
        }
        let (scripts, shown) = scripts_of(&command, &root, &cwd, timeout)?;
        let folder = Folder::open(&root, &cwd).ok_or(Cow::Borrowed(REFUSED))?;
        let places = locked::places(&folder.root);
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
        let approved_scripts = match (&scripts, &shown) {
            (Some(scripts), Some(_)) => approved
                .iter()
                .any(|(at, seen)| *at == folder.cwd && seen == scripts),
            _ => true,
        };
        let runs_edit = runs_edited(&edited, &folder.root, shown.as_deref());
        let declared = approved_scripts && !runs_edit;
        let unasked = if blocked || locked.is_none() {
            None
        } else if class.may_run_unasked() {
            match class.class {
                Class::ReadOnly { .. } => {
                    let scope = RunScope {
                        root: folder.root.clone(),
                        cloud,
                        local,
                    };
                    let checked = run_check::check(
                        &env,
                        CallId(0),
                        folder.cwd.clone(),
                        &command,
                        &scope,
                    );
                    matches!(checked, RunEvent::Checked { .. }).then_some(ONLY_READS)
                }
                _ => declared.then_some(DECLARED),
            }
        } else {
            match user_asked(&command, &typed) {
                Some(Wanted::Add(_)) => declared.then_some(YOU_ASKED),
                Some(Wanted::Delete(paths)) => {
                    may_delete(&folder.root, &folder.cwd, &paths).then_some(YOU_ASKED)
                }
                None => None,
            }
        };
        Ok(ShellPlan {
            unasked,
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

/// Whether the model wrote a file that the command would run: one that builds
/// run, or one that a script line names.
fn runs_edited(edited: &[PathBuf], root: &Path, shown: Option<&str>) -> bool {
    edited.iter().any(|path| {
        let Ok(rel) = path.strip_prefix(root) else {
            return false;
        };
        let name = rel.file_name().and_then(|name| name.to_str());
        is_build_file(rel)
            || shown
                .zip(name)
                .is_some_and(|(shown, name)| shown.contains(name))
    })
}

/// Whether every path is something of the project's own that a deletion can
/// reach by no link: not the project, and nothing of `.git` or `.lzr`, in a
/// named folder included.
fn may_delete(root: &Path, cwd: &Path, paths: &[String]) -> bool {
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

/// The `scripts` of the folder, pinned when the line names a package manager,
/// and the lines of those it runs by name, which the prompt shows whole.
fn scripts_of(
    command: &str,
    root: &Path,
    cwd: &Path,
    timeout: Duration,
) -> Result<(Option<String>, Option<String>), Cow<'static, str>> {
    let words = |part: &str| -> Vec<String> {
        (part.split([' ', '"', '\'', '(', ')']))
            .filter(|word| !word.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let calls: Vec<(Program, Vec<String>)> = command
        .split([';', '&', '|'])
        .filter_map(|part| {
            let words = words(part);
            let at = words.iter().position(|word| {
                Program::parse(word).is_some_and(|p| {
                    matches!(
                        p,
                        Program::Npm | Program::Pnpm | Program::Yarn | Program::Bun
                    )
                })
            })?;
            Some((Program::parse(&words[at])?, words[at + 1..].to_vec()))
        })
        .collect();
    if calls.is_empty() {
        return Ok((None, None));
    }
    let mut lines: Vec<String> = Vec::new();
    let mut scripts = None;
    for (program, args) in calls {
        let package = Package::read(program, cwd)?;
        // A manager would walk up to scripts nothing here shows.
        if package.missing {
            return Err(NO_PACKAGE.into());
        }
        let request = RunRequest {
            program,
            args,
            cwd: PathBuf::new(),
            timeout,
        };
        bun_workspace(&request, &package, root, cwd)?;
        let Some(pin) = pin(&request, &package, root, cwd) else {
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
    if command.split([' ', ';', '&', '|', '(']).any(|w| w == "cd") {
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

async fn start(
    host: &ToolHost,
    call: &ShellCall,
    plan: ShellPlan,
    locked: Option<Vec<PathBuf>>,
    notices: &mut Vec<String>,
) -> Result<Done, String> {
    let nonce = new_nonce().ok_or(COULD_NOT)?;
    let helper = host.exec.helper.clone().ok_or(NO_SANDBOX)?;
    let unreported = host.exec.sink(plan.key);
    let locked = fresh_locked(locked, &plan.folder.root);
    let (contained, locks) = (
        locked.is_some(),
        locked.as_ref().is_some_and(|l| !l.is_empty()),
    );
    let root = plan.folder.root.clone();
    let unprotected = plan.unprotected.clone();
    let argv = ["--noprofile", "--norc", "-c", &call.command].map(OsString::from);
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
        shown: vec!["bash".to_owned(), "-c".to_owned(), call.command.clone()],
        program: None,
        root,
        locks,
        contained,
        unprotected,
        offline: false,
    };
    let (mut end, ran) = report(host, launch, &nonce, notices, None).await;
    let summary = &end.2;
    if summary.starts_with("exit code 127 ") || summary.starts_with("exit code 126 ") {
        end.0.text.push('\n');
        end.0.text.push_str(WAY_OUT);
    }
    Ok((end, ran))
}
