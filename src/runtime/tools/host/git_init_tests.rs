//! `git_init`: the repository a chat creates in its own folder, after `y`.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures::{FutureExt, future::BoxFuture};
use tokio::sync::mpsc;

use super::{
    exec_tests::{Asks, LANDLOCK, ThreeWorkers, World, key},
    git_tests::{bare_world, sh, system_git, turn, write_set},
    *,
};
use crate::core::ai::tools::registry::{Family, FamilySet};
use crate::runtime::mcp::Dispatch;

/// A world whose project is a plain folder, with a global identity.
fn plain() -> Option<World> {
    if !system_git() {
        eprintln!("skipped: no git in a system place");
        return None;
    }
    let w = bare_world(LANDLOCK);
    fs::write(
        w.home.join(".gitconfig"),
        "[user]\n\tname = Test User\n\temail = test@example.invalid\n",
    )
    .unwrap();
    fs::write(w.proj.join("a.txt"), "one\n").unwrap();
    Some(w)
}

fn yes(w: &World) -> (Arc<Asks>, Arc<dyn Dispatch>) {
    let asks = Asks::new(Decision::Sent);
    (asks.clone(), turn(w, Locality::Local, asks, write_set()))
}

fn head(proj: &Path) -> String {
    fs::read_to_string(proj.join(".git/HEAD")).unwrap()
}

#[tokio::test]
async fn it_asks_first_and_only_y_creates_the_repository() {
    let Some(w) = plain() else { return };
    for decision in [Decision::Denied("the user declined"), Decision::Unprompted] {
        let asks = Asks::new(decision);
        let d = turn(&w, Locality::Local, asks.clone(), write_set());
        let out = d.call(Call::GitInit).await;
        assert!(out.is_error, "{out:?}");
        assert!(!w.proj.join(".git").exists());
    }
    let (asks, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    assert!(!out.is_error, "{out:?}");
    let asked = asks.asked();
    let [
        ApprovalAsk::GitInit {
            folder,
            branch,
            worker: None,
            ..
        },
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert!(folder.ends_with("proj"), "{folder}");
    assert_eq!(branch, "main");
    assert_eq!(head(&w.proj), "ref: refs/heads/main\n");
}

#[tokio::test]
async fn no_hooks_are_installed_and_the_users_default_branch_is_used() {
    let Some(w) = plain() else { return };
    let mut config = fs::read_to_string(w.home.join(".gitconfig")).unwrap();
    // A template with a hook, as a user's config may name one.
    let template = w.home.join("tpl");
    fs::create_dir_all(template.join("hooks")).unwrap();
    fs::write(template.join("hooks/post-commit"), "#!/bin/sh\n").unwrap();
    config.push_str(&format!(
        "[init]\n\tdefaultBranch = trunk\n\ttemplateDir = {}\n",
        template.display()
    ));
    fs::write(w.home.join(".gitconfig"), config).unwrap();
    let (_, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(head(&w.proj), "ref: refs/heads/trunk\n");
    assert!(!w.proj.join(".git/hooks").exists());
}

#[tokio::test]
async fn add_and_commit_work_in_the_same_turn() {
    let Some(w) = plain() else { return };
    let (_, d) = yes(&w);
    assert!(!d.call(Call::GitInit).await.is_error);
    let add = Call::GitAdd {
        paths: vec!["a.txt".to_owned()],
    };
    let out = d.call(add).await;
    assert!(!out.is_error, "{out:?}");
    let commit = Call::GitCommit {
        message: "chore: start".to_owned(),
    };
    let out = d.call(commit).await;
    assert!(!out.is_error, "{out:?}");
    sh(&w.proj, &["rev-parse", "--verify", "HEAD"]);
}

#[tokio::test]
async fn an_empty_git_folder_counts_as_none_and_lzr_stays_out_of_git() {
    let Some(w) = plain() else { return };
    fs::create_dir(w.proj.join(".git")).unwrap();
    fs::create_dir(w.proj.join(".lzr")).unwrap();
    fs::write(w.proj.join(".lzr/tasks.json"), "{}").unwrap();
    let (_, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    assert!(!out.is_error, "{out:?}");
    let exclude = fs::read_to_string(w.proj.join(".git/info/exclude")).unwrap();
    assert!(exclude.contains(".lzr"), "{exclude}");
}

async fn refusal(w: &World) -> String {
    let (asks, d) = yes(w);
    let out = d.call(Call::GitInit).await;
    assert!(out.is_error, "{out:?}");
    assert!(asks.asked().is_empty(), "{:?}", asks.asked());
    out.text
}

#[tokio::test]
async fn a_folder_already_in_a_repository_is_refused_and_named() {
    let Some(mut w) = plain() else { return };
    let outer = w.home.join("outer");
    w.proj = outer.join("sub");
    fs::create_dir_all(&w.proj).unwrap();
    sh(&outer, &["init", "-q"]);
    let text = refusal(&w).await;
    assert!(text.contains("already in a git repository at"), "{text}");
    assert!(text.contains("outer") && text.contains("git_add"), "{text}");
    assert!(!w.proj.join(".git").exists());
}

#[tokio::test]
async fn a_linked_worktree_is_refused() {
    let Some(w) = plain() else { return };
    let main = w.home.join("main");
    fs::create_dir(&main).unwrap();
    sh(&main, &["init", "-q"]);
    sh(&main, &["commit", "-q", "--allow-empty", "-m", "first"]);
    fs::remove_file(w.proj.join("a.txt")).unwrap();
    sh(
        &main,
        &["worktree", "add", "-q", "-f", w.proj.to_str().unwrap()],
    );
    let text = refusal(&w).await;
    assert!(text.contains("linked worktree"), "{text}");
}

#[tokio::test]
async fn the_home_folder_is_refused_with_the_next_step() {
    let Some(mut w) = plain() else { return };
    w.proj = w.home.clone();
    let text = refusal(&w).await;
    assert!(text.contains("/cd"), "{text}");
    assert!(!w.home.join(".git").exists());
}

#[tokio::test]
async fn without_the_git_write_rows_it_is_an_unknown_tool() {
    let Some(w) = plain() else { return };
    let asks = Asks::new(Decision::Sent);
    let set = FamilySet::LEGACY.with(Family::Git);
    let out = turn(&w, Locality::Local, asks.clone(), set)
        .call(Call::GitInit)
        .await;
    assert!(out.is_error && asks.asked().is_empty(), "{out:?}");
    assert!(!w.proj.join(".git").exists());
}

#[tokio::test]
async fn an_add_in_a_plain_folder_names_the_tool() {
    let Some(w) = plain() else { return };
    let (_, d) = yes(&w);
    let add = Call::GitAdd {
        paths: vec!["a.txt".to_owned()],
    };
    let out = d.call(add).await;
    assert!(out.is_error && out.text.contains("git_init"), "{out:?}");
    let out = d.call(Call::GitStatus).await;
    assert!(out.is_error && out.text.contains("git_init"), "{out:?}");
}

/// Answers `y` after doing what the user (or a program) did meanwhile.
struct Meddle {
    with: Box<dyn Fn() + Send + Sync>,
}

impl Approver for Meddle {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        (self.with)();
        async move { Decision::Sent.into() }.boxed()
    }
}

fn scope(w: &World, approver: Arc<dyn Approver>, families: FamilySet) -> TurnScope {
    let (tx, mut rx) = mpsc::channel(64);
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let mut scope = TurnScope::new(tx, Locality::Local, w.proj.clone());
    scope.approver = approver;
    scope.families = families;
    scope.stage_key = Some(key());
    scope
}

async fn meddled(w: &World, with: impl Fn() + Send + Sync + 'static) -> Outcome {
    let approver = Arc::new(Meddle {
        with: Box::new(with),
    });
    w.host
        .dispatch(scope(w, approver, write_set()))
        .call(Call::GitInit)
        .await
}

fn configure(w: &World, more: &str) {
    let file = w.home.join(".gitconfig");
    let config = fs::read_to_string(&file).unwrap();
    fs::write(file, config + more).unwrap();
}

#[tokio::test]
async fn a_hooks_path_in_the_users_config_runs_nothing() {
    for absolute in [false, true] {
        let Some(w) = plain() else { return };
        let hooks = w.proj.join(".githooks");
        let marker = w.home.join("ran");
        fs::create_dir(&hooks).unwrap();
        crate::runtime::test_script::write_executable(
            &hooks.join("reference-transaction"),
            format!("#!/bin/sh\n: > '{}'\n", marker.display()),
        );
        let at = match absolute {
            true => hooks.display().to_string(),
            false => ".githooks".to_owned(),
        };
        configure(&w, &format!("[core]\n\thooksPath = {at}\n"));
        let (_, d) = yes(&w);
        let out = d.call(Call::GitInit).await;
        assert!(!out.is_error, "{out:?}");
        assert!(!marker.exists(), "a hook ran, absolute: {absolute}");
    }
}

#[tokio::test]
async fn a_folder_that_changed_while_asked_gets_no_repository() {
    for linked in [true, false] {
        let Some(mut w) = plain() else { return };
        let (a, b) = (w.home.join("a"), w.home.join("b"));
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        let link = w.home.join("link");
        std::os::unix::fs::symlink(&a, &link).unwrap();
        w.proj = if linked { link.clone() } else { a.clone() };
        let (from, to, moved) = (a.clone(), b.clone(), w.home.join("moved"));
        let out = meddled(&w, move || match linked {
            true => {
                fs::remove_file(&link).unwrap();
                std::os::unix::fs::symlink(&to, &link).unwrap();
            }
            false => {
                fs::rename(&from, &moved).unwrap();
                fs::create_dir(&from).unwrap();
            }
        })
        .await;
        assert!(out.is_error, "linked {linked}: {out:?}");
        for dir in [&a, &b, &w.home.join("moved")] {
            assert!(!dir.join(".git").exists(), "{dir:?}");
        }
    }
}

#[tokio::test]
async fn a_branch_that_changed_while_asked_creates_nothing() {
    let Some(w) = plain() else { return };
    let file = w.home.join(".gitconfig");
    let text = fs::read_to_string(&file).unwrap() + "[init]\n\tdefaultBranch = other\n";
    let out = meddled(&w, move || fs::write(&file, &text).unwrap()).await;
    assert!(out.is_error, "{out:?}");
    assert!(!w.proj.join(".git").exists());
}

#[tokio::test]
async fn an_invalid_default_branch_is_refused_by_name_before_asking() {
    for name in ["a..b", "-x", "HEAD", "@{-1}"] {
        let Some(w) = plain() else { return };
        configure(&w, &format!("[init]\n\tdefaultBranch = \"{name}\"\n"));
        let text = refusal(&w).await;
        assert!(text.contains("init.defaultBranch"), "{name}: {text}");
        assert!(!w.proj.join(".git").exists(), "{name}");
    }
}

#[tokio::test]
async fn the_branch_in_the_result_is_written_out() {
    let Some(w) = plain() else { return };
    configure(&w, "[init]\n\tdefaultBranch = a\u{202e}b\n");
    let (_, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    assert!(!out.is_error, "{out:?}");
    assert!(!out.text.contains('\u{202e}'), "{out:?}");
}

#[tokio::test]
async fn a_bare_repository_is_refused() {
    let Some(w) = plain() else { return };
    fs::remove_file(w.proj.join("a.txt")).unwrap();
    sh(&w.proj, &["init", "-q", "--bare"]);
    let text = refusal(&w).await;
    assert!(text.contains("bare repository"), "{text}");
    assert!(!w.proj.join(".git").exists());
}

#[tokio::test]
async fn a_git_entry_that_is_no_repository_is_called_what_it_is() {
    for kind in ["file", "link", "folder"] {
        let Some(w) = plain() else { return };
        let dot_git = w.proj.join(".git");
        match kind {
            "file" => fs::write(&dot_git, "junk\n").unwrap(),
            "link" => std::os::unix::fs::symlink(w.home.join("gone"), &dot_git).unwrap(),
            _ => {
                fs::create_dir(&dot_git).unwrap();
                fs::write(dot_git.join("notes"), "n").unwrap();
            }
        }
        let text = refusal(&w).await;
        assert!(!text.contains("already in"), "{kind}: {text}");
        assert!(text.contains(".git is a"), "{kind}: {text}");
        assert!(fs::symlink_metadata(&dot_git).is_ok(), "{kind} stays");
    }
}

// git would write the whole repository wherever the link leads.
#[tokio::test]
async fn a_git_link_is_refused_whatever_it_leads_to() {
    for filled in [false, true] {
        let Some(w) = plain() else { return };
        let target = w.home.join("elsewhere");
        fs::create_dir(&target).unwrap();
        if filled {
            fs::write(target.join("notes"), "n").unwrap();
        }
        std::os::unix::fs::symlink(&target, w.proj.join(".git")).unwrap();
        let text = refusal(&w).await;
        assert!(text.contains(".git is a link"), "{text}");
        let written = fs::read_dir(&target).unwrap().count();
        assert_eq!(written, usize::from(filled), "{filled}");
    }
}

// What a failed init leaves stays, and a later one says what it is.
#[tokio::test]
async fn a_half_made_git_folder_is_kept_and_named() {
    let Some(w) = plain() else { return };
    let dot_git = w.proj.join(".git");
    fs::create_dir_all(dot_git.join("refs")).unwrap();
    fs::write(dot_git.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let text = refusal(&w).await;
    assert!(text.contains("not a complete git repository"), "{text}");
    assert!(text.contains("removes"), "{text}");
    assert!(dot_git.join("HEAD").is_file() && dot_git.join("refs").is_dir());
}

#[test]
fn only_a_git_folder_with_something_in_it_is_told_as_left_behind() {
    let dir = tempfile::tempdir().unwrap();
    let dot_git = dir.path().join(".git");
    assert_eq!(super::git::left_behind(dir.path()), "");
    fs::create_dir(&dot_git).unwrap();
    assert_eq!(super::git::left_behind(dir.path()), "");
    fs::write(dot_git.join("config"), "x").unwrap();
    let note = super::git::left_behind(dir.path());
    assert!(note.contains("incomplete"), "{note}");
    assert!(note.contains("nothing was deleted"), "{note}");
    assert!(dot_git.join("config").is_file());
}

// The folder itself is judged, not only what runs before.
#[test]
fn a_folder_too_broad_or_outside_home_is_not_a_project() {
    let Some(w) = plain() else { return };
    let env = w.host.scope_env(&TurnScope::new(
        mpsc::channel(1).0,
        Locality::Local,
        w.proj.clone(),
    ));
    let home = fs::canonicalize(&w.home).unwrap();
    let above = home.parent().unwrap().to_path_buf();
    let outside = above.join("elsewhere");
    fs::create_dir(&outside).unwrap();
    for dir in [home, above, outside] {
        let why = super::git::init_refusal(&env, &dir).unwrap_err();
        assert!(why.contains("too broad or outside"), "{dir:?}: {why}");
    }
    let proj = fs::canonicalize(&w.proj).unwrap();
    assert_eq!(super::git::init_refusal(&env, &proj), Ok(()));
}

#[tokio::test]
async fn a_dotfiles_repository_at_home_is_told_in_the_question() {
    for dotfiles in [false, true] {
        let Some(w) = plain() else { return };
        if dotfiles {
            sh(&w.home, &["init", "-q"]);
        }
        let (asks, d) = yes(&w);
        assert!(!d.call(Call::GitInit).await.is_error);
        let asked = asks.asked();
        let [ApprovalAsk::GitInit { dotfiles: said, .. }] = &asked[..] else {
            panic!("{asked:?}");
        };
        assert_eq!(*said, dotfiles);
    }
}

#[tokio::test]
async fn a_folder_outside_home_is_refused() {
    let Some(mut w) = plain() else { return };
    w.proj = w.home.parent().unwrap().join("elsewhere");
    fs::create_dir(&w.proj).unwrap();
    refusal(&w).await;
    assert!(!w.proj.join(".git").exists());
}

#[tokio::test]
async fn a_git_init_that_fails_says_so_and_leaves_the_users_folder() {
    let Some(w) = plain() else { return };
    let dot_git = w.proj.join(".git");
    fs::create_dir(&dot_git).unwrap();
    fs::set_permissions(&dot_git, fs::Permissions::from_mode(0o500)).unwrap();
    let (_, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    fs::set_permissions(&dot_git, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(out.is_error && !out.text.contains("created"), "{out:?}");
    assert!(dot_git.is_dir());
}

#[tokio::test]
async fn a_turn_that_cannot_create_one_is_not_told_to() {
    let Some(w) = plain() else { return };
    let asks = Asks::new(Decision::Sent);
    let set = FamilySet::LEGACY.with(Family::Git);
    let out = turn(&w, Locality::Local, asks, set)
        .call(Call::GitStatus)
        .await;
    assert!(out.is_error && !out.text.contains("git_init"), "{out:?}");
}

#[tokio::test]
async fn it_waits_for_the_other_git_writes() {
    let Some(w) = plain() else { return };
    let held = w.host.git_write.lock().await;
    let (_, d) = yes(&w);
    let call = tokio::spawn(async move { d.call(Call::GitInit).await });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!w.proj.join(".git").exists());
    drop(held);
    assert!(!call.await.unwrap().is_error);
    assert!(w.proj.join(".git").exists());
}

#[tokio::test]
async fn a_workers_question_names_the_worker() {
    use crate::core::ai::{
        config::Task,
        orchestra::{RunId, WorkerId},
    };
    let Some(w) = plain() else { return };
    let asks = Asks::new(Decision::Denied("the user declined"));
    let mut scope = scope(&w, asks.clone(), write_set());
    let label = crate::core::ai::chat::approval::worker_label(Task::Review, "ollama", "llama3:8b");
    scope.git_key = Some(key());
    scope.read_scope = Some(crate::runtime::tools::WorkerScope {
        handle: Arc::new(ThreeWorkers),
        run: RunId(1),
        worker: WorkerId(2),
        label: label.clone(),
    });
    w.host.dispatch(scope).call(Call::GitInit).await;
    let asked = asks.asked();
    let [
        ApprovalAsk::GitInit {
            worker: Some((_, said)),
            ..
        },
    ] = &asked[..]
    else {
        panic!("{asked:?}");
    };
    assert!(said.contains("llama3"), "{said}");
}

// git stops on this setting after it has begun to write `.git`.
#[tokio::test]
async fn an_init_that_fails_half_way_says_what_is_left() {
    let Some(w) = plain() else { return };
    configure(&w, "[core]\n\tlogAllRefUpdates = nonsense\n");
    let (_, d) = yes(&w);
    let out = d.call(Call::GitInit).await;
    assert!(out.is_error, "{out:?}");
    assert!(w.proj.join(".git/config").is_file(), "{out:?}");
    assert!(out.text.contains("is left incomplete"), "{out:?}");
}

// A link made after the folder was judged: the last check before git refuses it.
#[tokio::test]
async fn a_git_link_made_just_before_the_init_is_refused() {
    let Some(mut w) = plain() else { return };
    let target = w.home.join("elsewhere");
    fs::create_dir(&target).unwrap();
    let approved = Arc::new(AtomicBool::new(false));
    let (after_y, link, to) = (approved.clone(), w.proj.join(".git"), target.clone());
    // `XDG_CONFIG_HOME` is read to run git, after the folder was judged.
    let home = w.home.clone();
    Arc::get_mut(&mut w.host).unwrap().exec.read = Arc::new(move |name| match name {
        "XDG_CONFIG_HOME" => {
            if after_y.load(Ordering::SeqCst) && fs::symlink_metadata(&link).is_err() {
                std::os::unix::fs::symlink(&to, &link).unwrap();
            }
            None
        }
        "HOME" => Some(home.clone().into_os_string()),
        _ => std::env::var_os(name),
    });
    let out = meddled(&w, move || approved.store(true, Ordering::SeqCst)).await;
    assert!(out.is_error, "{out:?}");
    assert!(w.proj.join(".git").is_symlink(), "{out:?}");
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0, "{out:?}");
}
