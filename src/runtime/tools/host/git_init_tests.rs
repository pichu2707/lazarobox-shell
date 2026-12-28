//! `git_init`: the repository a chat creates in its own folder, after `y`.

use std::{fs, path::Path, sync::Arc};

use super::{
    exec_tests::{Asks, LANDLOCK, World},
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
