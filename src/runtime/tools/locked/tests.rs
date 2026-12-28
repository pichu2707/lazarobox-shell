//! Which places of a project a command gets read-only.

use std::fs;
use std::path::PathBuf;

use super::*;

fn project() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("proj");
    fs::create_dir(&root).unwrap();
    (dir, root)
}

#[test]
fn a_plain_checkout_locks_git_and_lazarobox_s_folder() {
    let (_dir, root) = project();
    fs::create_dir(root.join(".git")).unwrap();
    let got = places(&root);
    assert_eq!(got.locked, [root.join(".git"), root.join(".lzr")]);
    assert_eq!(got.open, None);
}

#[test]
fn a_folder_without_git_has_both_names_reserved() {
    let (_dir, root) = project();
    assert_eq!(places(&root).locked, [root.join(".git"), root.join(".lzr")]);
}

// A bare repository beside its worktrees, inside the project.
#[test]
fn a_git_file_that_points_inside_the_project_locks_what_it_points_at() {
    let (_dir, root) = project();
    let own = root.join(".bare/worktrees/main");
    fs::create_dir_all(&own).unwrap();
    fs::write(own.join("commondir"), "../..\n").unwrap();
    fs::write(root.join(".git"), "gitdir: .bare/worktrees/main\n").unwrap();
    assert_eq!(
        places(&root).locked,
        [
            root.join(".git"),
            own,
            root.join(".bare"),
            root.join(".lzr")
        ]
    );
}

// A linked worktree: what it names outside is neither granted nor locked.
#[test]
fn a_git_file_that_points_outside_locks_only_itself() {
    let (dir, root) = project();
    let main = dir.path().canonicalize().unwrap().join("main/.git");
    fs::create_dir_all(&main).unwrap();
    for target in [
        main.display().to_string(),
        "../main/.git".into(),
        ".".into(),
    ] {
        fs::write(root.join(".git"), format!("gitdir: {target}\n")).unwrap();
        assert_eq!(places(&root).locked, [root.join(".git"), root.join(".lzr")]);
    }
}

#[test]
fn a_link_is_not_locked_and_that_is_said() {
    let (_dir, root) = project();
    fs::create_dir(root.join("real")).unwrap();
    std::os::unix::fs::symlink("real", root.join(".git")).unwrap();
    std::os::unix::fs::symlink("real", root.join(".lzr")).unwrap();
    let got = places(&root);
    assert!(got.locked.is_empty(), "{:?}", got.locked);
    let said = got.open.expect("a line");
    assert!(said.contains(".git") && said.contains(".lzr"), "{said}");
}
