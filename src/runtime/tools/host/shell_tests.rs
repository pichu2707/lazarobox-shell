//! `run_shell` in the host: what is refused before the user is asked, what the
//! prompt shows, and what is judged again after the `y`. Nothing offers the
//! tool yet, so it is called here directly.

use std::sync::Mutex;

use super::exec::shell;
use super::exec_tests::{HELPER, World, exec_set, gate, key, runnable, script};
use super::*;
use crate::core::ai::chat::approval::ApprovalAsk;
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
    let (tx, mut rx) = mpsc::channel(32);
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = user;
    scope.families = exec_set();
    scope.stage_key = Some(key());
    let (out, _) = shell::call(&w.host, &scope, &call).await;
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
