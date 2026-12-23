//! Readies a folder for the task board, only after the user's `y`: `git init`
//! in a project folder with no repo, then an empty first commit, as the
//! worktree of a task needs one. Git runs as every other task command does:
//! no shell, cut off from the git variables, never a remote.

use std::path::{Path, PathBuf};

use super::{Fail, Git, folder, repo_of, workspace};
use crate::{core::ai::chat::folder::Verdict, runtime::tools::ToolEnv};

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
const INSIDE_REPO: &str = "tasks: this folder is already inside a git repo; nothing was made";
const COMMITTED: &str = "tasks: empty first commit made";
const HAD_ONE: &str = "tasks: the repo already has a commit";
const IDENTITY: &str = "set it with git config --global user.name \"Your Name\" and git config --global user.email you@example.com";

/// Where a preparation would act: the repo that gets the first commit, or
/// the project folder that gets `git init`, with its name.
enum Place {
    Repo(PathBuf),
    Bare(PathBuf, String),
}

/// Why `cwd` cannot be readied, asked when a board opens there with no repo:
/// the same answer [`prepare`] would give before running git.
pub(super) fn check(git: &Git, env: &ToolEnv, cwd: &Path) -> Option<String> {
    place(git, env, cwd).err()
}

/// Readies `cwd`: the line that says what was made, or why nothing was. A
/// folder in a repo gets only the first commit; a folder with none gets `git
/// init` only when the jail takes it as a project folder (never HOME, `/`,
/// `/tmp` or another broad or secret folder).
pub(super) fn prepare(git: &Git, env: &ToolEnv, cwd: &Path) -> Result<String, String> {
    let (dir, name) = match place(git, env, cwd)? {
        Place::Repo(repo) => {
            let made = first_commit(git, &repo)?;
            return Ok([HAD_ONE, COMMITTED][usize::from(made)].to_owned());
        }
        Place::Bare(dir, name) => (dir, name),
    };
    git.ask(&dir, &["init", "-q"], "git init failed")?;
    let made = format!("tasks: made a git repo in {name}");
    first_commit(git, &dir).map_err(|e| e.replacen("tasks:", &format!("{made};"), 1))?;
    Ok(format!("{made} with an empty first commit"))
}

/// Where `cwd` would be readied, or why it cannot be. Runs no git that
/// changes anything.
fn place(git: &Git, env: &ToolEnv, cwd: &Path) -> Result<Place, String> {
    let home = env.home.as_deref().map(Path::new);
    if workspace::git_root(cwd).is_some() {
        if workspace::memory_root(cwd, home).is_none() {
            return Err(HOME_REPO.to_owned());
        }
        return repo_of(cwd).map(Place::Repo);
    }
    let at_home = home.is_some_and(|h| h.canonicalize().ok() == cwd.canonicalize().ok());
    let name = match cwd.file_name() {
        _ if at_home => "~".to_owned(),
        Some(n) => n.to_string_lossy().into_owned(),
        None => cwd.display().to_string(),
    };
    let dir = match folder::probe(env, cwd) {
        Ok(p) if p.verdict == Verdict::Concrete => p.path,
        _ => {
            return Err(format!(
                "tasks: {name} is too broad for a git repo; start lazarobox in a project folder"
            ));
        }
    };
    // Git's own walk may find a repo the quick look does not.
    if git.run(&dir, &["rev-parse", "--git-dir"]).is_ok() {
        return Err(INSIDE_REPO.to_owned());
    }
    Ok(Place::Bare(dir, name))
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
fn said(fail: Fail) -> String {
    match fail {
        Fail::Missing => "git is not installed or not on PATH".to_owned(),
        Fail::Late(s) => format!("git did not finish in {s} s"),
        Fail::Git(line) => line,
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, process::Command};

    use super::*;

    /// A home with the folder `proj` in it, outside any repo; `/tmp` is fine
    /// here, as the home of the test is the folder the jail judges against.
    fn home_rig() -> (tempfile::TempDir, ToolEnv, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap().join("home");
        fs::create_dir_all(home.join("proj")).unwrap();
        let env = ToolEnv {
            drives: Default::default(),
            drive_grant: None,
            home: Some(home.clone().into_os_string()),
            xdg_config_home: None,
            xdg_data_home: None,
            origin: PathBuf::from("/"),
        };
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
    fn a_project_folder_gets_a_repo_with_one_empty_commit() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        fs::write(proj.join("notes.txt"), "x").unwrap();
        let line = prepare(&named(dir.path()), &env, &proj).unwrap();
        assert_eq!(
            line,
            "tasks: made a git repo in proj with an empty first commit"
        );
        assert_eq!(git_out(&proj, &["log", "--format=%s"]), "chore: start");
        // The commit is empty: the files stay untracked, no remote is made.
        assert_eq!(git_out(&proj, &["ls-files"]), "");
        assert_eq!(git_out(&proj, &["remote"]), "");
    }

    #[test]
    fn home_root_and_tmp_are_never_made_a_repo() {
        let (dir, env, home) = home_rig();
        let git = named(dir.path());
        for broad in [home.clone(), PathBuf::from("/"), PathBuf::from("/tmp")] {
            let err = prepare(&git, &env, &broad).unwrap_err();
            assert!(err.contains("too broad for a git repo"), "{broad:?}: {err}");
        }
        assert!(!home.join(".git").exists());
        // A folder outside the home is no project folder either.
        let outside = dir.path().canonicalize().unwrap().join("srv");
        fs::create_dir(&outside).unwrap();
        assert!(prepare(&git, &env, &outside).is_err());
        assert!(!outside.join(".git").exists());
    }

    #[test]
    fn a_repo_with_no_commit_gets_only_the_commit_and_keeps_what_was_staged() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        git_out(&proj, &["init", "-q"]);
        fs::write(proj.join("a.txt"), "x").unwrap();
        git_out(&proj, &["add", "a.txt"]);
        let git = named(dir.path());
        assert_eq!(prepare(&git, &env, &proj).unwrap(), COMMITTED);
        assert_eq!(
            git_out(&proj, &["ls-tree", "-r", "HEAD", "--name-only"]),
            ""
        );
        assert_eq!(
            git_out(&proj, &["diff", "--cached", "--name-only"]),
            "a.txt"
        );
        // Asked again: nothing more is made.
        assert_eq!(prepare(&git, &env, &proj.join(".")).unwrap(), HAD_ONE);
        assert_eq!(git_out(&proj, &["rev-list", "--count", "HEAD"]), "1");
    }

    #[test]
    fn a_folder_inside_a_repo_is_never_initialized_again() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        git_out(&proj, &["init", "-q"]);
        let sub = proj.join("src");
        fs::create_dir(&sub).unwrap();
        prepare(&named(dir.path()), &env, &sub).unwrap();
        assert!(!sub.join(".git").exists());
    }

    #[test]
    fn the_check_says_what_the_preparation_would_and_runs_nothing() {
        let (dir, env, home) = home_rig();
        let git = named(dir.path());
        assert_eq!(check(&git, &env, &home.join("proj")), None);
        assert_eq!(
            check(&git, &env, &home).as_deref(),
            Some("tasks: ~ is too broad for a git repo; start lazarobox in a project folder")
        );
        let tmp = check(&git, &env, Path::new("/tmp")).unwrap();
        assert_eq!(Some(tmp), prepare(&git, &env, Path::new("/tmp")).err());
        assert!(!home.join("proj/.git").exists());
        git_out(&home, &["init", "-q"]);
        assert_eq!(
            check(&git, &env, &home.join("proj")).as_deref(),
            Some(HOME_REPO)
        );
    }

    #[test]
    fn the_first_commit_has_the_time_of_a_write_not_of_a_query() {
        let git = Git::default();
        assert_eq!(git.limit(&FIRST_COMMIT), git.add);
        assert_eq!(git.limit(&["rev-parse", "HEAD"]), git.query);
    }

    #[test]
    fn a_repo_at_home_is_refused() {
        let (dir, env, home) = home_rig();
        git_out(&home, &["init", "-q"]);
        let err = prepare(&named(dir.path()), &env, &home.join("proj")).unwrap_err();
        assert_eq!(err, HOME_REPO);
        assert_eq!(git_out(&home, &["rev-list", "--all"]), "");
    }

    #[test]
    fn no_identity_shows_what_git_said_and_how_to_set_it() {
        let (dir, env, home) = home_rig();
        let proj = home.join("proj");
        let git = git_with(
            dir.path(),
            "-c user.useConfigOnly=true -c user.name= -c user.email=",
        );
        let err = prepare(&git, &env, &proj).unwrap_err();
        let head = "tasks: made a git repo in proj; git could not make the first commit: ";
        assert!(err.starts_with(head), "{err}");
        assert!(err.contains("git config --global user.email"), "{err}");
    }
}
