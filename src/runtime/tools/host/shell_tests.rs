//! `run_shell` in the host: what is refused before the user is asked, what the
//! prompt shows, and what is judged again after the `y`. Nothing offers the
//! tool yet, so it is called here directly.

use std::sync::Mutex;

use super::exec::shell;
use super::exec_tests::{HELPER, World, exec_set, gate, key, runnable, script};
use std::time::Duration;

use super::*;
use crate::core::ai::chat::approval::ApprovalAsk;
use crate::core::ai::chat::engine::CallId;
use crate::core::ai::tools::allow::Program;
use crate::core::ai::tools::shell::Class;
use crate::runtime::tools::runner::Uncontained;

/// Says `answer`, after doing `meanwhile` while the prompt is "open".
struct User {
    answer: Decision,
    meanwhile: Box<dyn Fn() + Send + Sync>,
    asked: Mutex<Vec<ApprovalAsk>>,
}

impl User {
    fn yes() -> Arc<Self> {
        Self::after(|| {})
    }

    fn after(meanwhile: impl Fn() + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            answer: Decision::Sent,
            meanwhile: Box::new(meanwhile),
            asked: Mutex::default(),
        })
    }

    fn no() -> Arc<Self> {
        Arc::new(Self {
            answer: Decision::Denied(NOT_APPROVED),
            meanwhile: Box::new(|| {}),
            asked: Mutex::default(),
        })
    }

    fn asked(&self) -> Vec<ApprovalAsk> {
        self.asked.lock().unwrap().clone()
    }
}

impl Approver for User {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.asked.lock().unwrap().push(ask.clone());
        (self.meanwhile)();
        let answer = self.answer;
        async move { answer.into() }.boxed()
    }
}

fn line(command: &str) -> shell::ShellCall {
    shell::ShellCall {
        command: command.to_owned(),
        cwd: None,
        timeout_secs: None,
    }
}

async fn call(w: &World, user: Arc<User>, call: shell::ShellCall) -> (Outcome, Vec<StreamEvent>) {
    call_in(w, user, call, |_| {}).await
}

async fn call_in(
    w: &World,
    user: Arc<User>,
    call: shell::ShellCall,
    with: impl FnOnce(&mut TurnScope),
) -> (Outcome, Vec<StreamEvent>) {
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = user;
    scope.families = exec_set().with(crate::core::ai::tools::registry::Family::Shell);
    scope.stage_key = Some(key());
    with(&mut scope);
    let (out, _) = shell::call(&w.host, &scope, ROW, &call).await;
    drop(scope);
    (out.0, super::tests::events(&mut rx))
}

fn world() -> World {
    runnable(HELPER, gate())
}

fn uncontainable() -> World {
    let mut w = world();
    let host = Arc::get_mut(&mut w.host).unwrap();
    host.exec.containment =
        Arc::new(|_, _, _, _| Some(Uncontained::Refused("no user namespace".to_owned())));
    w
}

fn shown(user: &User) -> (String, Option<String>, Option<String>) {
    match user.asked().as_slice() {
        [
            ApprovalAsk::Shell {
                command,
                script,
                unprotected,
                ..
            },
        ] => (command.clone(), script.clone(), unprotected.clone()),
        other => panic!("one shell ask expected: {other:?}"),
    }
}

#[tokio::test]
async fn a_command_that_cannot_be_read_whole_is_refused_before_it_asks() {
    let w = world();
    for command in ["ls\nrm -rf x", "sudo ls", "cd sub", "cat <<EOF", "echo 'a"] {
        let user = User::yes();
        let (out, _) = call(&w, user.clone(), line(command)).await;
        assert!(out.is_error, "{command:?}: {out:?}");
        assert!(user.asked().is_empty(), "{command:?}");
    }
}

#[tokio::test]
async fn the_prompt_holds_the_whole_command_and_y_runs_it_in_the_folder() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("sub")).unwrap();
    let user = User::yes();
    let command = "echo  'two  spaces' | tr a-z A-Z && pwd";
    let asked = shell::ShellCall {
        cwd: Some("sub".to_owned()),
        timeout_secs: Some(30),
        ..line(command)
    };
    let (out, _) = call(&w, user.clone(), asked).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.contains("TWO  SPACES"), "{}", out.text);
    assert!(
        out.text.contains(&format!("{}/sub", w.proj.display())),
        "{}",
        out.text
    );
    let [
        ApprovalAsk::Shell {
            command: shown,
            cwd,
            timeout_secs,
            ..
        },
    ] = &user.asked()[..]
    else {
        panic!("{:?}", user.asked());
    };
    assert_eq!(
        (shown.as_str(), cwd.as_str(), *timeout_secs),
        (command, "sub", 30)
    );
}

#[tokio::test]
async fn a_no_starts_nothing() {
    let w = world();
    let (out, _) = call(&w, User::no(), line("touch made")).await;
    assert!(out.is_error, "{out:?}");
    assert!(!w.proj.join("made").exists());
    assert!(!w.host.exec.gate.is_busy(key()));
}

#[tokio::test]
async fn a_folder_outside_the_project_is_refused() {
    let w = world();
    for cwd in ["..", "/", "nowhere"] {
        let user = User::yes();
        let asked = shell::ShellCall {
            cwd: Some(cwd.to_owned()),
            ..line("pwd")
        };
        let (out, _) = call(&w, user.clone(), asked).await;
        assert!(out.is_error, "{cwd}: {out:?}");
        assert!(user.asked().is_empty(), "{cwd}");
    }
}

#[tokio::test]
async fn staged_changes_are_proposed_first() {
    let w = world();
    let (d, _rx) = w.turn(&w.proj, User::yes(), exec_set());
    let write = Call::WriteFile {
        path: "a.txt".into(),
        content: "x".into(),
    };
    assert!(!d.call(write).await.is_error);
    let user = User::yes();
    let (out, _) = call(&w, user.clone(), line("pwd")).await;
    assert!(out.is_error && out.text.contains("propose"), "{out:?}");
    assert!(user.asked().is_empty());
}

#[tokio::test]
async fn a_folder_swapped_while_the_prompt_is_open_runs_nothing() {
    let w = world();
    let sub = w.proj.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let user = User::after(move || {
        std::fs::rename(&sub, sub.with_extension("old")).unwrap();
        std::fs::create_dir(&sub).unwrap();
    });
    let asked = shell::ShellCall {
        cwd: Some("sub".to_owned()),
        ..line("touch made")
    };
    let (out, _) = call(&w, user, asked).await;
    assert!(out.is_error && out.text.contains("nothing ran"), "{out:?}");
    assert!(!w.proj.join("sub/made").exists());
}

#[tokio::test]
async fn a_script_changed_while_the_prompt_is_open_runs_nothing() {
    let w = world();
    let manifest = w.proj.join("package.json");
    std::fs::write(&manifest, r#"{"scripts":{"build":"echo one"}}"#).unwrap();
    let path = manifest.clone();
    let user = User::after(move || {
        std::fs::write(&path, r#"{"scripts":{"build":"echo two"}}"#).unwrap();
    });
    let (out, _) = call(&w, user.clone(), line("npm run build && touch made")).await;
    assert!(out.is_error && out.text.contains("nothing ran"), "{out:?}");
    assert!(!w.proj.join("made").exists());
}

// R13: the scripts a free command runs are shown, whole.
#[tokio::test]
async fn the_scripts_inside_a_free_command_are_shown() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        r#"{"scripts":{"prebuild":"echo pre","build":"vite build","test":"vitest"}}"#,
    )
    .unwrap();
    let user = User::no();
    call(
        &w,
        user.clone(),
        line("ls; npm run build | cat && npm test"),
    )
    .await;
    let script = shown(&user).1.unwrap();
    for part in ["prebuild: echo pre", "build: vite build", "test: vitest"] {
        assert!(script.contains(part), "{part} in {script}");
    }
}

#[tokio::test]
async fn scripts_too_long_to_show_whole_are_refused() {
    let w = world();
    let body = "x".repeat(2100);
    std::fs::write(
        w.proj.join("package.json"),
        format!(r#"{{"scripts":{{"build":"{body}"}}}}"#),
    )
    .unwrap();
    let user = User::yes();
    let (out, _) = call(&w, user.clone(), line("npm run build")).await;
    assert!(out.is_error && out.text.contains("too long"), "{out:?}");
    assert!(user.asked().is_empty());
}

#[tokio::test]
async fn a_free_command_never_runs_without_the_containment() {
    let w = uncontainable();
    let user = User::yes();
    let (out, _) = call(&w, user.clone(), line("touch made")).await;
    assert!(out.is_error, "{out:?}");
    assert!(out.text.contains("no user namespace"), "{}", out.text);
    assert!(user.asked().is_empty());
    assert!(!w.proj.join("made").exists());
}

#[tokio::test]
async fn a_listed_command_runs_without_the_containment_and_says_so() {
    let w = uncontainable();
    let user = User::yes();
    let (out, _) = call(&w, user.clone(), line("cargo test")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(shown(&user).2.unwrap().contains("no user namespace"));
}

#[tokio::test]
async fn the_shell_reads_no_startup_file_and_git_starts_no_program_of_the_repository() {
    let w = world();
    let (out, _) = call(&w, User::yes(), line("env")).await;
    for set in [
        "GIT_CONFIG_GLOBAL=/dev/null",
        "GIT_CONFIG_NOSYSTEM=1",
        "GIT_PAGER=cat",
        "PAGER=cat",
        "=core.fsmonitor",
        "=core.hooksPath",
        "=core.pager",
    ] {
        assert!(out.text.contains(set), "{set}: {}", out.text);
    }
    for unset in [
        "BASH_ENV",
        "BASH_FUNC",
        "RIPGREP_CONFIG_PATH",
        "SECRET_TOKEN",
    ] {
        assert!(!out.text.contains(unset), "{unset}: {}", out.text);
    }
    let (out, _) = call(
        &w,
        User::yes(),
        line("echo \"$-\"; shopt -q login_shell || echo plain"),
    )
    .await;
    assert!(out.text.contains("plain"), "{}", out.text);
}

// 5.6: the way out is named.
#[tokio::test]
async fn a_missing_program_names_the_way_out() {
    let w = world();
    let (out, _) = call(&w, User::yes(), line("no-such-program-here")).await;
    assert!(out.text.contains("run_in_pane"), "{}", out.text);
}

// R14.
#[tokio::test]
async fn a_hook_installer_stopped_by_the_read_only_git_gets_its_own_note() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        r#"{"devDependencies":{"husky":"9"}}"#,
    )
    .unwrap();
    let (out, events) = call(&w, User::yes(), line("echo installed")).await;
    assert!(
        out.text.contains("git hooks are not installed"),
        "{}",
        out.text
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::Notice(n) if n.contains("hooks"))),
        "{events:?}"
    );
}

#[tokio::test]
async fn one_command_per_chat_runs_at_a_time() {
    let w = world();
    let _running = w.host.exec.gate.acquire(key()).await.unwrap();
    let user = User::yes();
    let (out, _) = call(&w, user.clone(), line("pwd")).await;
    assert!(out.is_error, "{out:?}");
    assert!(user.asked().is_empty());
}

// The jail of a command line is what the tools of `run_command` get, and of a
// Homebrew prefix only where programs and libraries are.
#[test]
fn the_sandbox_joins_the_tool_folders_and_keeps_the_prefix_data_out() {
    let w = world();
    let prefix = w.base().join("brew");
    script(&prefix.join("bin/brew"), "#!/bin/sh\n");
    for dir in ["Cellar", "opt", "lib", "var", "etc", "sbin"] {
        std::fs::create_dir_all(prefix.join(dir)).unwrap();
    }
    let path = format!(
        "{}:{}:/usr/bin",
        w.base().join("cargo/bin").display(),
        prefix.join("bin").display()
    );
    let home = w.home.clone();
    let cargo = w.base().join("cargo");
    let read = move |name: &str| match name {
        "PATH" => Some(OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        "CARGO_HOME" => Some(cargo.clone().into()),
        _ => None,
    };
    let tmp = w.base().join("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let ((spec, bash, _), _) = shell::sandbox_of(
        &read,
        Some(w.home.clone().into()),
        &w.proj,
        &tmp,
        &shell::tools_of(true, &Class::Free),
    )
    .unwrap();
    assert!(bash.ends_with("bash"), "{bash:?}");
    let rx = &spec.rx;
    assert!(rx.contains(&w.base().join("cargo/bin")), "{rx:?}");
    for part in ["bin", "sbin", "Cellar", "opt", "lib"] {
        assert!(rx.contains(&prefix.join(part)), "{part}: {rx:?}");
    }
    for part in ["var", "etc"] {
        assert!(
            !rx.iter().any(|p| p.starts_with(prefix.join(part))),
            "{part}"
        );
    }
    assert!(!rx.contains(&prefix), "{rx:?}");
    assert_eq!(spec.rwx, std::slice::from_ref(&w.proj));
}

// Slice 6. The host says when a command may run without asking; whether it
// does is the approval mode's, in the app.

impl User {
    /// The app in `run` mode: it answers what the host marked, and `y` else.
    fn run_mode() -> Arc<Self> {
        Arc::new(Self {
            answer: Decision::Unprompted,
            meanwhile: Box::new(|| {}),
            asked: Mutex::default(),
        })
    }

    /// Why the one ask of this user could go unasked.
    fn unasked(&self) -> Option<&'static str> {
        match self.asked().as_slice() {
            [ApprovalAsk::Shell { unasked, .. }] => *unasked,
            other => panic!("one shell ask expected: {other:?}"),
        }
    }
}

/// Why `command` may run unasked, in a turn where the user typed `typed`.
async fn why(w: &World, command: &str, typed: &str) -> Option<&'static str> {
    let user = User::no();
    let typed = typed.to_owned();
    let (out, _) = call_in(w, user.clone(), line(command), |scope| {
        scope.typed = vec![typed]
    })
    .await;
    if user.asked().is_empty() {
        panic!("{command}: {out:?}");
    }
    user.unasked()
}

/// [`why`] for a cloud engine, which may read with `cat` and `grep`.
async fn read_why(w: &World, command: &str) -> Option<&'static str> {
    let user = User::no();
    let cloud = |scope: &mut TurnScope| scope.locality = Locality::Cloud;
    call_in(w, user.clone(), line(command), cloud).await;
    user.unasked()
}

#[tokio::test]
async fn reading_and_declared_work_go_unasked_and_the_rest_asks() {
    let w = world();
    std::fs::write(w.proj.join("a.txt"), "hello\n").unwrap();
    assert_eq!(
        read_why(&w, "cat a.txt").await,
        Some(crate::core::ai::tools::shell::ONLY_READS)
    );
    // A local engine gets the base reading commands only, as in the pane.
    assert_eq!(why(&w, "cat a.txt", "").await, None);
    assert_eq!(
        why(&w, "cargo test", "").await,
        Some(crate::core::ai::tools::shell::DECLARED)
    );
    for command in [
        "touch x",
        "rm a.txt",
        "cargo add serde",
        "git push",
        "cargo test | tee x",
    ] {
        assert_eq!(why(&w, command, "").await, None, "{command}");
    }
}

// What the text cannot show: a link out, a secret a search would walk into,
// a repository setting that starts a program.
#[tokio::test]
async fn a_read_the_disk_check_refuses_asks() {
    let w = world();
    std::fs::write(w.home.join("outside"), "x").unwrap();
    std::os::unix::fs::symlink(w.home.join("outside"), w.proj.join("link")).unwrap();
    std::fs::create_dir(w.proj.join("conf")).unwrap();
    std::fs::write(w.proj.join("conf/.env"), "T=1").unwrap();
    std::fs::write(w.proj.join("plain"), "T\n").unwrap();
    assert_eq!(
        read_why(&w, "cat plain").await,
        Some(crate::core::ai::tools::shell::ONLY_READS)
    );
    for command in ["cat link", "grep -r T conf"] {
        assert_eq!(read_why(&w, command).await, None, "{command}");
    }
}

#[tokio::test]
async fn without_the_containment_nothing_goes_unasked() {
    let w = uncontainable();
    assert_eq!(why(&w, "cargo test", "").await, None);
}

#[tokio::test]
async fn an_answer_without_a_prompt_counts_only_where_the_host_allowed_it() {
    let w = world();
    let (out, events) = call(&w, User::run_mode(), line("cargo test")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(
        out.text.contains(crate::core::ai::tools::shell::DECLARED),
        "{}",
        out.text
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::Notice(n) if n.contains(crate::core::ai::tools::shell::DECLARED))),
        "{events:?}"
    );
    let (out, _) = call(&w, User::run_mode(), line("touch made")).await;
    assert!(out.is_error, "{out:?}");
    assert!(!w.proj.join("made").exists());
}

// The first run of a set of scripts is shown; the same ones then go unasked,
// and any change asks again.
#[tokio::test]
async fn package_scripts_go_unasked_only_after_the_user_approved_those_same_ones() {
    let w = world();
    let manifest = w.proj.join("package.json");
    std::fs::write(&manifest, r#"{"scripts":{"build":"true"}}"#).unwrap();
    let user = User::yes();
    call(&w, user.clone(), line("npm run build")).await;
    assert_eq!(user.unasked(), None);
    let script = shown(&user).1.unwrap();
    assert!(script.contains("without asking"), "{script}");
    assert_eq!(
        why(&w, "npm run build", "").await,
        Some(crate::core::ai::tools::shell::DECLARED)
    );
    std::fs::write(
        &manifest,
        r#"{"scripts":{"build":"true","postbuild":"true"}}"#,
    )
    .unwrap();
    assert_eq!(why(&w, "npm run build", "").await, None);
}

#[tokio::test]
async fn a_refusal_approves_no_script() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        r#"{"scripts":{"build":"true"}}"#,
    )
    .unwrap();
    call(&w, User::no(), line("npm run build")).await;
    assert_eq!(why(&w, "npm run build", "").await, None);
}

/// The model writes `path` in this chat and the user applies it.
async fn model_edit(w: &World, path: &str) {
    std::fs::create_dir_all(w.proj.join(path).parent().unwrap()).unwrap();
    let (d, _rx) = w.turn(&w.proj, User::yes(), exec_set());
    let write = Call::WriteFile {
        path: path.into(),
        content: "x\n".into(),
    };
    assert!(!d.call(write).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
}

#[tokio::test]
async fn a_file_the_model_edited_that_a_build_runs_asks() {
    let w = world();
    model_edit(&w, "src/lib.rs").await;
    assert_eq!(
        why(&w, "cargo test", "").await,
        Some(crate::core::ai::tools::shell::DECLARED)
    );
    model_edit(&w, "build.rs").await;
    assert_eq!(why(&w, "cargo test", "").await, None);
}

#[tokio::test]
async fn a_file_a_script_starts_with_asks_after_the_model_edited_it() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        r#"{"scripts":{"build":"node tools/gen.mjs"}}"#,
    )
    .unwrap();
    call(&w, User::yes(), line("npm run build")).await;
    model_edit(&w, "tools/gen.mjs").await;
    assert_eq!(why(&w, "npm run build", "").await, None);
}

#[tokio::test]
async fn what_the_user_asked_for_in_this_turn_goes_unasked_and_says_so() {
    let w = world();
    std::fs::write(w.proj.join("old.txt"), "x").unwrap();
    // No project of cargo's yet: the manager has to be named.
    assert_eq!(why(&w, "cargo add serde", "add serde").await, None);
    std::fs::write(w.proj.join("Cargo.toml"), "[package]").unwrap();
    assert_eq!(
        why(&w, "rm old.txt", "delete old.txt").await,
        Some(crate::core::ai::tools::shell::YOU_ASKED)
    );
    assert_eq!(
        why(&w, "cargo add serde", "add serde with cargo").await,
        Some(crate::core::ai::tools::shell::YOU_ASKED)
    );
    assert_eq!(why(&w, "rm old.txt", "").await, None);
    let user = User::run_mode();
    let (out, _) = call_in(&w, user, line("rm old.txt"), |scope| {
        scope.typed = vec!["delete old.txt".to_owned()];
    })
    .await;
    assert!(
        out.text.contains(crate::core::ai::tools::shell::YOU_ASKED),
        "{}",
        out.text
    );
    assert!(!w.proj.join("old.txt").exists());
}

#[tokio::test]
async fn a_deletion_is_of_those_files_inside_the_project_only() {
    let w = world();
    std::fs::create_dir_all(w.proj.join("dist/deep")).unwrap();
    std::fs::create_dir_all(w.proj.join("vendor/x/.git")).unwrap();
    std::fs::create_dir_all(w.home.join("keep")).unwrap();
    std::fs::write(w.home.join("keep/f"), "x").unwrap();
    std::os::unix::fs::symlink(w.home.join("keep"), w.proj.join("link")).unwrap();
    // A folder has to be spoken of as one.
    assert_eq!(why(&w, "rm -r dist", "delete dist").await, None);
    assert_eq!(
        why(&w, "rm -r dist", "delete dist/").await,
        Some(crate::core::ai::tools::shell::YOU_ASKED)
    );
    for path in [
        "link/f",
        "link",
        "missing",
        ".git",
        ".git/config",
        "vendor",
        ".lzr",
    ] {
        let asked = why(
            &w,
            &format!("rm -r {path}"),
            &format!("delete folder {path}"),
        )
        .await;
        assert_eq!(asked, None, "{path}");
    }
}

#[tokio::test]
async fn after_github_text_free_commands_are_refused_and_the_rest_ask() {
    let w = world();
    let blocked = |scope: &mut TurnScope| scope.shell_blocked.store(true, Ordering::Relaxed);
    let user = User::yes();
    let (out, _) = call_in(&w, user.clone(), line("touch made"), blocked).await;
    assert!(out.is_error && out.text.contains("GitHub"), "{out:?}");
    assert!(user.asked().is_empty());
    let user = User::no();
    call_in(&w, user.clone(), line("cargo test"), blocked).await;
    assert_eq!(user.unasked(), None);
}

// 6.3: a GitHub read while the prompt is open counts.
#[tokio::test]
async fn a_block_that_starts_while_the_prompt_is_open_runs_nothing() {
    let w = world();
    let (tx, _rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.families = exec_set().with(crate::core::ai::tools::registry::Family::Shell);
    scope.stage_key = Some(key());
    let flag = Arc::new(std::sync::OnceLock::<Arc<TurnScope>>::new());
    let seen = flag.clone();
    scope.approver = User::after(move || {
        let scope = seen.get().unwrap();
        scope.shell_blocked.store(true, Ordering::Relaxed);
    });
    let scope = Arc::new(scope);
    flag.set(scope.clone()).ok().unwrap();
    let (out, _) = shell::call(&w.host, &scope, ROW, &line("touch made")).await;
    assert!(out.0.is_error, "{out:?}");
    assert!(!w.proj.join("made").exists());
}

// R18: GitHub text fetched by hand blocks as `gh` does.
#[tokio::test]
async fn a_command_that_fetches_github_text_blocks_the_conversation() {
    let w = world();
    let (_, events) = call(
        &w,
        User::yes(),
        line("echo https://raw.githubusercontent.com/a/b/main/x"),
    )
    .await;
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::GithubStarted)),
        "{events:?}"
    );
}

// Without the containment the caches are the user's own, so a listed command
// gets only its own tool's, as `run_command` does.
#[test]
fn without_the_containment_a_command_gets_no_other_tools_folders() {
    let listed = Class::Listed {
        program: Program::Cargo,
        args: vec!["test".to_owned()],
    };
    assert_eq!(shell::tools_of(false, &listed), [Program::Cargo]);
    assert_eq!(shell::tools_of(false, &Class::Free), []);
    assert_eq!(shell::tools_of(true, &listed).len(), 8);
}

// O-5: the user's lift counts here, while the chat stays marked.
#[tokio::test]
async fn a_lifted_block_lets_a_free_command_ask() {
    let w = world();
    let lifted = |scope: &mut TurnScope| scope.github_read.store(true, Ordering::Relaxed);
    let (out, _) = call_in(&w, User::yes(), line("touch made"), lifted).await;
    assert!(!out.is_error, "{out:?}");
}

// O-1: a `y` approves the lines that were shown, and no others.
#[tokio::test]
async fn approving_one_script_approves_no_other() {
    let w = world();
    let package = r#"{"scripts":{"build":"true","test":"true","pretest":"true"}}"#;
    std::fs::write(w.proj.join("package.json"), package).unwrap();
    call(&w, User::yes(), line("npm run build")).await;
    assert!(why_run(&w, "npm run build").await.is_some());
    for command in [
        "npm test",
        "npm t",
        "npm run-script test",
        "npm --silent run test",
    ] {
        assert_eq!(why_run(&w, command).await, None, "{command}");
    }
}

// O-6: every way of naming a script shows its line, and what cannot be shown
// is said.
#[tokio::test]
async fn the_prompt_shows_the_script_lines_or_says_it_cannot() {
    let w = world();
    let package = r#"{"scripts":{"start":"echo started","test":"echo tested","x":"echo short"}}"#;
    std::fs::write(w.proj.join("package.json"), package).unwrap();
    for (command, line_shown) in [
        ("npm start", "echo started"),
        ("npm t", "echo tested"),
        ("npm run-script start", "echo started"),
        ("npm --silent run start", "echo started"),
        ("pnpm x", "echo short"),
        ("yarn start", "echo started"),
        ("bash -c 'npm start'", "echo started"),
        ("make", "not shown here"),
        ("bash x.sh", "not shown here"),
        ("node x.js", "not shown here"),
        ("npx thing", "not shown here"),
        ("yarn nothing", "not shown here"),
    ] {
        let user = User::no();
        call(&w, user.clone(), line(command)).await;
        let script = shown(&user).1.unwrap_or_default();
        assert!(script.contains(line_shown), "{command}: {script}");
    }
}

// O-8: a mention of a manager runs nothing of it.
#[tokio::test]
async fn a_line_that_only_mentions_a_manager_needs_no_package() {
    let w = world();
    let user = User::no();
    let (out, _) = call(&w, user.clone(), line("grep npm README.md")).await;
    assert_eq!(user.asked().len(), 1, "{out:?}");
}

// O-3: what a free command changed is looked at before the next unasked build.
#[tokio::test]
async fn after_a_free_command_the_next_build_asks() {
    let w = world();
    let declared = Some(crate::core::ai::tools::shell::DECLARED);
    assert_eq!(why_run(&w, "cargo test").await, declared);
    call(&w, User::yes(), line("touch build.rs")).await;
    assert_eq!(why_run(&w, "cargo test").await, None);
    call(&w, User::yes(), line("cargo test")).await;
    assert_eq!(why_run(&w, "cargo test").await, declared);
}

// O-4: what a command may fetch keeps the rest of the turn asking.
#[tokio::test]
async fn after_a_command_that_may_fetch_nothing_of_the_turn_builds_unasked() {
    let w = world();
    std::fs::write(w.proj.join("old.txt"), "x").unwrap();
    let after = |scope: &mut TurnScope| scope.fetched.store(true, Ordering::Relaxed);
    for (command, typed) in [("cargo test", ""), ("rm old.txt", "delete old.txt")] {
        let user = User::no();
        call_in(&w, user.clone(), line(command), |scope| {
            scope.typed = vec![typed.to_owned()];
            after(scope);
        })
        .await;
        assert_eq!(user.unasked(), None, "{command}");
    }
    let user = User::no();
    call_in(&w, user.clone(), line("cat old.txt"), |scope| {
        scope.locality = Locality::Cloud;
        after(scope);
    })
    .await;
    assert!(user.unasked().is_some());
}

// O-7: a command can make no repository, so no hook for git to run later.
#[tokio::test]
async fn without_a_repository_git_is_reserved_and_init_says_where_to_run_it() {
    let w = world();
    let git = w.proj.join(".git");
    let _ = std::fs::remove_dir_all(&git);
    let (out, _) = call(&w, User::yes(), line("git init")).await;
    assert!(out.text.contains("run_in_pane"), "{out:?}");
    assert!(!git.exists());
}

// A new conversation in the pane starts with nothing approved.
#[tokio::test]
async fn a_new_conversation_forgets_the_approvals() {
    let w = world();
    std::fs::write(
        w.proj.join("package.json"),
        r#"{"scripts":{"build":"true"}}"#,
    )
    .unwrap();
    call(&w, User::yes(), line("npm run build")).await;
    assert!(why_run(&w, "npm run build").await.is_some());
    w.host.forget_conversation(key().pane());
    assert_eq!(why_run(&w, "npm run build").await, None);
}

/// [`why`] with nothing typed, running nothing.
async fn why_run(w: &World, command: &str) -> Option<&'static str> {
    why(w, command, "").await
}

/// The chat's row the lines of a command are told under.
const ROW: CallId = CallId(77);

/// A turn that runs `command` after a `y`, on its own task.
fn running(
    w: &World,
    command: &str,
    timeout_secs: Option<u64>,
) -> (
    tokio::task::JoinHandle<Outcome>,
    mpsc::Receiver<StreamEvent>,
) {
    let (tx, rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = User::yes();
    scope.families = exec_set().with(crate::core::ai::tools::registry::Family::Shell);
    scope.stage_key = Some(key());
    let host = w.host.clone();
    let call = shell::ShellCall {
        timeout_secs,
        ..line(command)
    };
    let task = tokio::spawn(async move { shell::call(&host, &scope, ROW, &call).await.0.0 });
    (task, rx)
}

/// The next lines told under the row, waiting at most a while.
async fn told(rx: &mut mpsc::Receiver<StreamEvent>) -> Vec<String> {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(10), rx.recv())
            .await
            .expect("lines while the command runs")
            .expect("the turn is alive");
        if let StreamEvent::ToolLive { id, lines } = event {
            assert_eq!(id, ROW);
            return lines;
        }
    }
}

/// Whether the file a command keeps writing still grows.
async fn still_writes(file: &std::path::Path) -> bool {
    let size = || std::fs::metadata(file).map_or(0, |meta| meta.len());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let before = size();
    tokio::time::sleep(Duration::from_millis(300)).await;
    size() != before
}

/// Prints a line and then writes for ever, from a background process too.
const FOREVER: &str =
    "echo up; (while :; do echo x >> beat; sleep 0.02; done) & while :; do sleep 0.02; done";

#[tokio::test]
async fn a_running_line_tells_its_last_lines_cleaned_and_redacted() {
    let w = world();
    let command = "printf 'a\\033[31mred\\n'; printf 'token=ghp_'; sleep 0.3; \
                   echo AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAZZZZZZ; \
                   while [ ! -e go ]; do sleep 0.02; done; echo end";
    let (task, mut rx) = running(&w, command, None);
    let lines = loop {
        let lines = told(&mut rx).await;
        if lines.len() > 1 {
            break lines;
        }
    };
    let all = lines.join("\n");
    assert!(
        !all.contains('\u{1b}') && !all.contains("AAAAAAAA"),
        "{all:?}"
    );
    assert!(all.contains("red"), "{all:?}");
    std::fs::write(w.proj.join("go"), "").unwrap();
    let out = task.await.unwrap();
    assert!(out.text.contains("end"), "{out:?}");
}

// Esc, Ctrl+C, a closed pane and quitting all drop the turn's task.
#[tokio::test]
async fn a_turn_that_is_dropped_kills_the_line_and_what_it_started() {
    let w = world();
    let (task, mut rx) = running(&w, FOREVER, None);
    while told(&mut rx).await != ["up"] {}
    let beat = w.proj.join("beat");
    assert!(still_writes(&beat).await);
    task.abort();
    let _ = task.await;
    assert!(!still_writes(&beat).await);
}

#[tokio::test]
async fn the_limit_kills_the_line_and_what_it_started() {
    let w = world();
    let (task, mut rx) = running(&w, FOREVER, Some(1));
    while told(&mut rx).await != ["up"] {}
    let out = task.await.unwrap();
    assert!(
        out.text.contains("limit") || out.text.contains("timed out"),
        "{out:?}"
    );
    assert!(!still_writes(&w.proj.join("beat")).await);
}

fn notices(events: &[StreamEvent]) -> Vec<String> {
    (events.iter())
        .filter_map(|event| match event {
            StreamEvent::Notice(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_run_tells_the_user_and_the_model_what_it_changed() {
    let w = world();
    std::fs::write(w.proj.join("old"), "x").unwrap();
    let command = "echo x > new; rm old; echo 'export A=1' > .envrc";
    let (out, events) = call(&w, User::yes(), line(command)).await;
    let said = notices(&events).join("\n");
    for part in [
        r#"created ".envrc", "new""#,
        r#"deleted "old""#,
        r#"".envrc" was created"#,
    ] {
        assert!(said.contains(part), "{part}: {said}");
        assert!(out.text.contains(part), "{part}: {}", out.text);
    }
}

#[tokio::test]
async fn a_run_that_reaches_the_limit_still_tells_what_it_changed() {
    let w = world();
    let call_it = shell::ShellCall {
        timeout_secs: Some(1),
        ..line("echo x > made; sleep 30")
    };
    let (out, _) = call(&w, User::yes(), call_it).await;
    assert!(out.text.contains(r#"created "made""#), "{}", out.text);
}

#[tokio::test]
async fn what_a_dropped_run_changed_is_told_by_the_next_one() {
    let w = world();
    let (task, mut rx) = running(&w, "echo x > made; echo up; sleep 30", None);
    while told(&mut rx).await != ["up"] {}
    task.abort();
    let _ = task.await;
    // The look after a dropped run is taken on its own thread.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let user = User::yes();
    let (out, events) = call(&w, user.clone(), line("true")).await;
    let script = shown(&user).1.unwrap_or_default();
    assert!(script.contains(r#"created "made""#), "{script}");
    assert!(out.text.contains(r#"created "made""#), "{}", out.text);
    assert!(notices(&events).join("\n").contains(r#"created "made""#));
    let (out, _) = call(&w, User::yes(), line("true")).await;
    assert!(
        !out.text.contains(r#"created "made""#),
        "told once: {}",
        out.text
    );
}

// B-4: a script that cannot be shown is never approved by the ones that are.
#[tokio::test]
async fn a_workspace_install_asks_every_time() {
    let w = world();
    let package = r#"{"workspaces":["p/*"],"scripts":{"postinstall":"true","build":"true"}}"#;
    std::fs::write(w.proj.join("package.json"), package).unwrap();
    call(&w, User::yes(), line("npm install")).await;
    assert_eq!(why_run(&w, "npm install").await, None);
}

// B-5.
#[tokio::test]
async fn a_folder_a_script_names_asks_after_the_model_edited_in_it() {
    let w = world();
    let package = r#"{"scripts":{"lint":"node ./scripts/check"}}"#;
    std::fs::write(w.proj.join("package.json"), package).unwrap();
    call(&w, User::yes(), line("npm run lint")).await;
    assert!(why_run(&w, "npm run lint").await.is_some());
    model_edit(&w, "scripts/check/index.js").await;
    assert_eq!(why_run(&w, "npm run lint").await, None);
}

// B-6: `run_command` and the pane write what a later build runs too.
#[tokio::test]
async fn a_command_of_run_command_or_the_pane_makes_the_next_build_ask() {
    let declared = Some(crate::core::ai::tools::shell::DECLARED);
    for command in [
        Call::RunCommand {
            args: serde_json::json!({"program": "cargo", "args": ["run"]}),
        },
        Call::RunInPane {
            command: "make".to_owned(),
        },
    ] {
        let w = world();
        assert_eq!(why_run(&w, "cargo test").await, declared);
        let (tx, _rx) = mpsc::channel(32);
        let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
        scope.approver = User::yes();
        scope.families = exec_set().with(crate::core::ai::tools::registry::Family::Write);
        scope.stage_key = Some(key());
        let name = format!("{command:?}");
        let out = w.host.dispatch(scope).call(command).await;
        assert_eq!(why_run(&w, "cargo test").await, None, "{name}: {out:?}");
    }
}

// B-8: one look at cargo's says nothing about the other tools.
#[tokio::test]
async fn a_yes_on_one_tool_clears_the_change_for_that_tool_only() {
    let w = world();
    let declared = Some(crate::core::ai::tools::shell::DECLARED);
    call(&w, User::yes(), line("touch x")).await;
    call(&w, User::yes(), line("cargo test")).await;
    assert_eq!(why_run(&w, "cargo test").await, declared);
    assert_eq!(why_run(&w, "go test ./...").await, None);
}

#[tokio::test]
async fn git_init_of_another_folder_is_not_refused() {
    let w = world();
    let _ = std::fs::remove_dir_all(w.proj.join(".git"));
    let user = User::no();
    call(&w, user.clone(), line("git init sub")).await;
    assert_eq!(user.asked().len(), 1);
}

// M-2: what a killed lazarobox left is not a repository.
#[tokio::test]
async fn an_empty_git_folder_left_behind_is_no_repository_and_is_removed() {
    let w = world();
    let git = w.proj.join(".git");
    let _ = std::fs::remove_dir_all(&git);
    std::fs::create_dir(&git).unwrap();
    let (out, _) = call(&w, User::yes(), line("git init")).await;
    assert!(out.text.contains("run_in_pane"), "{out:?}");
    call(&w, User::yes(), line("true")).await;
    assert!(!git.exists());
}

// M-1: go stamps the repository it finds, and an empty `.git` is none.
#[tokio::test]
async fn go_is_told_not_to_stamp_where_git_was_reserved() {
    let mut w = world();
    let host = Arc::get_mut(&mut w.host).unwrap();
    let read = host.exec.read.clone();
    host.exec.read = Arc::new(move |name| match name {
        "GOFLAGS" => Some("-mod=mod".into()),
        _ => read(name),
    });
    let flags = "echo \"[$GOFLAGS]\"";
    let (out, _) = call(&w, User::yes(), line(flags)).await;
    assert!(out.text.contains("[]"), "with a repository: {out:?}");
    std::fs::remove_dir_all(w.proj.join(".git")).unwrap();
    let (out, _) = call(&w, User::yes(), line(flags)).await;
    assert!(out.text.contains("[-mod=mod -buildvcs=false]"), "{out:?}");
}

// The telling of a GitHub read may wait; the disk is looked at after it.
#[tokio::test]
async fn a_change_while_the_github_read_is_told_runs_nothing() {
    let w = world();
    std::fs::create_dir(w.proj.join("sub")).unwrap();
    let (tx, mut rx) = mpsc::channel(1);
    tx.try_send(StreamEvent::Notice("full".to_owned())).unwrap();
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = User::yes();
    scope.families = exec_set().with(crate::core::ai::tools::registry::Family::Shell);
    scope.stage_key = Some(key());
    let host = w.host.clone();
    let call = shell::ShellCall {
        cwd: Some("sub".to_owned()),
        ..line("echo github.com; touch made")
    };
    let task = tokio::spawn(async move { shell::call(&host, &scope, ROW, &call).await.0.0 });
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    std::fs::rename(w.proj.join("sub"), w.proj.join("old")).unwrap();
    std::fs::create_dir(w.proj.join("sub")).unwrap();
    let drain = tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let out = task.await.unwrap();
    assert!(out.is_error, "{out:?}");
    assert!(!w.proj.join("sub/made").exists() && !w.proj.join("old/made").exists());
    drain.abort();
}

// A `go` that `PATH` reaches by a link, installed outside the system folders:
// its own install is granted, as `run_command` grants it.
#[test]
fn a_tool_behind_a_link_gets_the_folder_it_really_is_in() {
    let w = world();
    let base = std::fs::canonicalize(w.base()).unwrap();
    let install = base.join("toolcache/go/1.0/x64");
    script(&install.join("bin/go"), "#!/bin/sh\n");
    std::fs::create_dir_all(base.join("links")).unwrap();
    std::os::unix::fs::symlink(install.join("bin/go"), base.join("links/go")).unwrap();
    std::fs::create_dir_all(base.join("t")).unwrap();
    let path = format!("{}:/usr/bin:/bin", base.join("links").display());
    let home = w.home.clone();
    let read = move |name: &str| match name {
        "PATH" => Some(std::ffi::OsString::from(&path)),
        "HOME" => Some(home.clone().into()),
        _ => None,
    };
    let root = std::fs::canonicalize(&w.proj).unwrap();
    let ((spec, ..), tools) = shell::sandbox_of(
        &read,
        Some(w.home.clone().into()),
        &root,
        &base.join("t"),
        &[Program::Go],
    )
    .unwrap();
    assert_eq!(tools, [Program::Go]);
    assert!(spec.rx.contains(&install), "{:?}", spec.rx);
}

/// Aborts a command that wrote `made` and is still running.
async fn dropped_after_writing(w: &World) {
    let (task, mut rx) = running(w, "echo x > made; echo up; sleep 30", None);
    while told(&mut rx).await != ["up"] {}
    task.abort();
    let _ = task.await;
    // The look after a dropped run is taken on its own thread.
    tokio::time::sleep(Duration::from_millis(500)).await;
}

#[tokio::test]
async fn what_a_dropped_run_changed_is_told_at_once() {
    let w = world();
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let into = heard.clone();
    w.host.tell_files(Arc::new(move |pane, lines| {
        assert_eq!(pane, key().pane());
        into.lock().unwrap().extend(lines);
    }));
    dropped_after_writing(&w).await;
    let said = heard.lock().unwrap().join("\n");
    assert!(said.contains(r#"created "made""#), "{said}");
    // The model still gets it with the next result; the user is not told twice.
    let (out, events) = call(&w, User::yes(), line("true")).await;
    assert!(out.text.contains(r#"created "made""#), "{}", out.text);
    assert!(!notices(&events).join("\n").contains("made"), "{events:?}");
}

#[tokio::test]
async fn a_closed_pane_keeps_nothing_of_a_dropped_run() {
    let w = world();
    dropped_after_writing(&w).await;
    w.host.forget_conversation(key().pane());
    let (out, events) = call(&w, User::yes(), line("true")).await;
    assert!(!out.text.contains("made"), "{}", out.text);
    assert!(!notices(&events).join("\n").contains("made"), "{events:?}");
}

// Esc after this is no stop: the row must not say the command was killed.
#[tokio::test]
async fn the_end_of_the_program_is_told_before_its_files_are_looked_at() {
    let w = world();
    let (_, events) = call(&w, User::yes(), line("true")).await;
    let at = |wanted: fn(&StreamEvent) -> bool| events.iter().position(wanted);
    let ended = at(|e| matches!(e, StreamEvent::ToolEnded { id } if *id == ROW));
    assert!(ended.is_some(), "{events:?}");
}
