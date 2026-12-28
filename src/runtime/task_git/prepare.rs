//! Makes the first commit of a repository that has none, only after the user's
//! `y`: empty, as the worktree of a task needs one. Git runs as every other
//! task command does: no shell, cut off from the git variables, never a remote.

use std::{ffi::OsStr, path::Path};

use super::{Fail, Git, repo_of, workspace};

/// The first commit: empty, and with `--only` it leaves out anything the user
/// staged before.
const FIRST_COMMIT: [&str; 6] = [
    "commit",
    "--allow-empty",
    "--only",
    "-q",
    "-m",
    "chore: start",
];

const HOME_REPO: &str =
    "tasks: this folder is inside the git repo of your home folder; tasks need a project repo";
const COMMITTED: &str = "tasks: empty first commit made";
const HAD_ONE: &str = "tasks: the repo already has a commit";
pub(super) const IDENTITY: &str = "set it with git config --global user.name \"Your Name\" and git config --global user.email you@example.com";

/// Makes the first commit of the repo of `cwd`: the line that says what was
/// made, or why nothing was. The repo of the home folder never gets one.
pub(super) fn prepare(git: &Git, home: Option<&OsStr>, cwd: &Path) -> Result<String, String> {
    let repo = repo_of(cwd)?;
    if workspace::memory_root(cwd, home.map(Path::new)).is_none() {
        return Err(HOME_REPO.to_owned());
    }
    let made = first_commit(git, &repo)?;
    Ok([HAD_ONE, COMMITTED][usize::from(made)].to_owned())
}

/// Makes the empty first commit of `repo`: `false` when it already has one.
/// A missing git identity says how to set it.
fn first_commit(git: &Git, repo: &Path) -> Result<bool, String> {
    if git
        .run(repo, &["rev-parse", "--verify", "-q", "HEAD"])
        .is_ok()
    {
        return Ok(false);
    }
    let failed = |why: String| format!("tasks: git could not make the first commit: {why}");
    // Asked apart, so that a missing identity is told in any language.
    match git.run(repo, &["var", "GIT_AUTHOR_IDENT"]) {
        Err(Fail::Git(line)) => return Err(failed(format!("{line}; {IDENTITY}"))),
        Err(fail) => return Err(failed(said(fail))),
        Ok(_) => {}
    }
    git.run(repo, &FIRST_COMMIT)
        .map(|_| true)
        .map_err(|fail| failed(said(fail)))
}

/// What a git call that failed says.
pub(super) fn said(fail: Fail) -> String {
    match fail {
        Fail::Missing => "git is not installed or not on PATH".to_owned(),
        Fail::Late(s) => format!("git did not finish in {s} s"),
        Fail::Git(line) => line,
    }
}

#[cfg(test)]
mod tests {
    use std::{ffi::OsString, fs, path::PathBuf, process::Command};

    use super::*;

    /// A home with the folder `proj` in it, outside any repo.
    fn home_rig() -> (tempfile::TempDir, OsString, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        fs::create_dir_all(home.join("proj")).unwrap();
        let env = home.clone().into_os_string();
        (dir, env, home)
    }

    /// A git with an identity of its own, as a user's config would give it.
    fn git_with(dir: &Path, config: &str) -> Git {
        let prog = dir.join("id-git");
        let text = format!("#!/bin/sh\nexec git {config} \"$@\"\n");
        crate::runtime::test_script::write_executable(&prog, text);
        Git {
            prog: prog.into_os_string(),
            ..Git::default()
        }
    }

    fn named(dir: &Path) -> Git {
        git_with(dir, "-c user.name=t -c user.email=t@t")
    }

    fn git_out(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn a_repo_with_no_commit_gets_only_the_commit_and_keeps_what_was_staged() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        git_out(&proj, &["init", "-q"]);
        fs::write(proj.join("a.txt"), "x").unwrap();
        git_out(&proj, &["add", "a.txt"]);
        let git = named(dir.path());
        assert_eq!(prepare(&git, Some(&env), &proj).unwrap(), COMMITTED);
        assert_eq!(
            git_out(&proj, &["ls-tree", "-r", "HEAD", "--name-only"]),
            ""
        );
        assert_eq!(
            git_out(&proj, &["diff", "--cached", "--name-only"]),
            "a.txt"
        );
        // Asked again: nothing more is made.
        assert_eq!(prepare(&git, Some(&env), &proj.join(".")).unwrap(), HAD_ONE);
        assert_eq!(git_out(&proj, &["rev-list", "--count", "HEAD"]), "1");
    }

    #[test]
    fn the_first_commit_has_the_time_of_a_write_not_of_a_query() {
        let git = Git::default();
        assert_eq!(git.limit(&FIRST_COMMIT), git.add);
        assert_eq!(git.limit(&["rev-parse", "HEAD"]), git.query);
    }

    #[test]
    fn a_folder_with_no_repo_never_gets_one() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        assert!(prepare(&named(dir.path()), Some(&env), &proj).is_err());
        assert!(!proj.join(".git").exists());
    }

    #[test]
    fn a_repo_at_home_is_refused() {
        let (dir, env, home) = home_rig();
        git_out(&home, &["init", "-q"]);
        let err = prepare(&named(dir.path()), Some(&env), &home.join("proj")).unwrap_err();
        assert_eq!(err, HOME_REPO);
        assert_eq!(git_out(&home, &["rev-list", "--all"]), "");
    }

    #[test]
    fn no_identity_shows_what_git_said_and_how_to_set_it() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        git_out(&proj, &["init", "-q"]);
        let git = git_with(
            dir.path(),
            "-c user.useConfigOnly=true -c user.name= -c user.email=",
        );
        let err = prepare(&git, Some(&env), &proj).unwrap_err();
        let head = "tasks: git could not make the first commit: ";
        assert!(err.starts_with(head), "{err}");
        assert!(err.contains("git config --global user.email"), "{err}");
    }
}
