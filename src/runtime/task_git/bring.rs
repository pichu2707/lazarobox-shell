//! The merge of a task's branch into the branch of the main checkout, only
//! after the user's `y`. Git runs as every other task command does: the
//! user's config and hooks apply, the git variables of the environment are
//! cut off, and it never reads a terminal. Nothing is forced or deleted.

use std::path::{Path, PathBuf};

use super::{
    Fail, Git,
    bring_core::{Ask, Outcome, Plan},
    prepare::{IDENTITY, said},
    wait,
};
use crate::core::tasks::launch::refname_ok;

/// The markers git leaves in its folder while something is half done, with the
/// way out of each.
const UNFINISHED: [(&str, &str); 5] = [
    (
        "MERGE_HEAD",
        "a merge is already in progress; finish it with git commit or run git merge --abort",
    ),
    (
        "rebase-merge",
        "a rebase is in progress; run git rebase --continue or git rebase --abort",
    ),
    (
        "rebase-apply",
        "a rebase is in progress; run git rebase --continue or git rebase --abort",
    ),
    (
        "CHERRY_PICK_HEAD",
        "a cherry-pick is in progress; finish it or run git cherry-pick --abort",
    ),
    (
        "REVERT_HEAD",
        "a revert is in progress; finish it or run git revert --abort",
    ),
];

/// Looks at the task's branch, and with `ask.expect` merges it. Every rule is
/// read again each time.
pub(super) fn bring(git: &Git, repo: &Path, ask: &Ask) -> Outcome {
    let plan = match look(git, repo, ask) {
        Ok(plan) => plan,
        Err(why) => return Outcome::Refused(why),
    };
    match ask.expect.as_deref() {
        None => Outcome::Ready(plan),
        Some(tip) if tip != plan.tip => Outcome::Moved(plan),
        Some(_) => merge(git, repo, plan).unwrap_or_else(Outcome::Refused),
    }
}

/// A read that must work.
fn read(git: &Git, dir: &Path, args: &[&str]) -> Result<String, String> {
    git.ask(dir, args, "git could not read the repository")
}

/// The merge that can be made now, or why there is none and what to do.
/// Reads only.
fn look(git: &Git, repo: &Path, ask: &Ask) -> Result<Plan, String> {
    let n = ask.id.0;
    let folder = repo.to_string_lossy().into_owned();
    let branch = ask.branch.as_str();
    if !refname_ok(branch) {
        return Err("the task's branch name is not one git can be given safely".to_owned());
    }
    if !read(git, repo, &["remote"])?.is_empty() {
        return Err("this repository has a remote: push the branch and merge it through a pull request, then press R".to_owned());
    }
    unfinished(git, repo)?;
    let base = ask.base.as_deref().filter(|b| refname_ok(b));
    let switch = base.unwrap_or("<the task's base branch>");
    let target = match git.run(repo, &["symbolic-ref", "--short", "-q", "HEAD"]) {
        Ok(head) => head,
        Err(Fail::Git(line)) if line.is_empty() => {
            return Err(format!(
                "{folder} has a detached HEAD: run git switch {switch} there, then press M"
            ));
        }
        Err(fail) => return Err(said(fail)),
    };
    if base.is_some_and(|b| b != target) {
        return Err(format!(
            "{folder} is on {target}, not {switch}: run git switch {switch} there, then press M"
        ));
    }
    let name = format!("refs/heads/{branch}");
    let tip = git.run(repo, &["rev-parse", "--verify", "-q", &name]);
    let tip = tip.map_err(|_| format!("the branch {branch} is gone"))?;
    let start = ask.start.clone().filter(|s| refname_ok(s));
    let Some(start) = start.filter(|s| is_ancestor(git, repo, s, "HEAD")) else {
        return Err(format!(
            "tasks cannot tell that {branch} started from {target}: merge it by hand"
        ));
    };
    if let Some(tree) = tree_of_task(git, repo, &name, ask.worktree.as_deref())? {
        unfinished(git, &tree)?;
        if dirty(git, &tree)? {
            return Err(format!(
                "#{n}'s worktree {} has uncommitted changes, which would be left out: commit them there, then press M",
                tree.display()
            ));
        }
    }
    if dirty(git, repo)? {
        return Err(format!(
            "{folder} has uncommitted changes: commit them or run git stash -u there, then press M"
        ));
    }
    if tip == start {
        return Err(format!("{branch} has no commits yet: nothing to merge"));
    }
    let range = format!("HEAD..{tip}");
    let commits = read(git, repo, &["rev-list", "--count", &range])?;
    let commits: u64 = commits
        .parse()
        .map_err(|_| "git could not count the commits")?;
    if commits == 0 {
        return Err(format!(
            "{target} already has {branch}: press R to mark #{n} done"
        ));
    }
    Ok(Plan {
        branch: branch.to_owned(),
        target,
        folder,
        commits,
        tip,
        start,
    })
}

fn is_ancestor(git: &Git, repo: &Path, tip: &str, of: &str) -> bool {
    git.run(repo, &["merge-base", "--is-ancestor", tip, of])
        .is_ok()
}

/// Refuses a checkout where a merge, rebase or the like is half done.
fn unfinished(git: &Git, dir: &Path) -> Result<(), String> {
    for (marker, way) in UNFINISHED {
        let at = read(git, dir, &["rev-parse", "--git-path", marker])?;
        if dir.join(at).exists() {
            return Err(format!("in {}: {way}, then press M", dir.display()));
        }
    }
    Ok(())
}

fn dirty(git: &Git, dir: &Path) -> Result<bool, String> {
    let status = ["status", "--porcelain", "--untracked-files=normal"];
    Ok(!read(git, dir, &status)?.is_empty())
}

/// The worktree that has `branch` checked out, or the recorded one (a rebase
/// detaches it): only one git itself lists, as anyone can edit the record.
fn tree_of_task(
    git: &Git,
    repo: &Path,
    branch: &str,
    recorded: Option<&str>,
) -> Result<Option<PathBuf>, String> {
    let list = read(git, repo, &["worktree", "list", "--porcelain"])?;
    let held = format!("branch {branch}");
    let trees: Vec<(bool, &str)> = (list.split("\n\n"))
        .filter_map(|block| {
            let path = block.lines().find_map(|l| l.strip_prefix("worktree "))?;
            Some((block.lines().any(|l| l == held), path))
        })
        // The first is the main checkout, checked on its own.
        .skip(1)
        .collect();
    let found =
        (trees.iter().find(|t| t.0)).or_else(|| trees.iter().find(|t| Some(t.1) == recorded));
    Ok(found
        .map(|t| PathBuf::from(t.1))
        .filter(|tree| tree.is_dir()))
}

/// The files `merge-tree` says would conflict, without touching the checkout;
/// `None` when this git cannot say (before 2.38).
fn predicted(git: &Git, repo: &Path, tip: &str) -> Option<Vec<String>> {
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        "-z",
        "HEAD",
        tip,
    ];
    let ended = wait(git.command(repo, &args), git.add, None).ok()?;
    match ended.status.code() {
        Some(0) => Some(Vec::new()),
        // The first field is the tree.
        Some(1) => Some(names(&ended.out.text).split_off(1)),
        _ => None,
    }
}

/// The names of a `-z` list, with what would not show written out.
fn names(list: &str) -> Vec<String> {
    (list.split('\0').filter(|n| !n.is_empty()))
        .map(crate::core::ai::sanitize::visible)
        .collect()
}

/// Merges `plan.tip`. A merge that stops is aborted, so the checkout is left
/// as it was.
fn merge(git: &Git, repo: &Path, plan: Plan) -> Result<Outcome, String> {
    let tip = plan.tip.as_str();
    let files = predicted(git, repo, tip);
    if let Some(files) = files.filter(|f| !f.is_empty()) {
        return Ok(Outcome::Conflict(plan, files));
    }
    // A merge commit needs an identity; asked before anything is touched, in
    // any language.
    let off = git.run(repo, &["config", "--get", "merge.ff"]);
    if !is_ancestor(git, repo, "HEAD", tip) || off.is_ok_and(|v| v == "false") {
        match git.run(repo, &["var", "GIT_COMMITTER_IDENT"]) {
            Err(Fail::Git(line)) => return Err(format!("{line}; {IDENTITY}")),
            Err(fail) => return Err(said(fail)),
            Ok(_) => {}
        }
    }
    let head = read(git, repo, &["rev-parse", "HEAD"])?;
    let message = format!("Merge branch '{}'", plan.branch);
    let args = [
        "merge",
        "--no-edit",
        "--no-squash",
        "--commit",
        "--no-overwrite-ignore",
        "-m",
        &message,
        tip,
    ];
    let Err(fail) = git.run(repo, &args) else {
        return Ok(Outcome::Merged(plan));
    };
    let unmerged = ["diff", "--name-only", "--diff-filter=U", "-z"];
    let files = git
        .run(repo, &unmerged)
        .map(|l| names(&l))
        .unwrap_or_default();
    let merging = |git: &Git| {
        git.run(repo, &["rev-parse", "--verify", "-q", "MERGE_HEAD"])
            .is_ok()
    };
    if merging(git) {
        let _ = git.run(repo, &["merge", "--abort"]);
    }
    let same = git
        .run(repo, &["rev-parse", "HEAD"])
        .is_ok_and(|now| now == head);
    if merging(git) || !same {
        return Err(format!(
            "the merge stopped and {} could not be put back: run git status there",
            plan.folder
        ));
    }
    if !files.is_empty() {
        return Ok(Outcome::Conflict(plan, files));
    }
    let why = match fail {
        Fail::Git(line) if line.is_empty() => "git gave no reason".to_owned(),
        other => said(other),
    };
    Err(format!(
        "git could not merge: {why}. {} is as it was",
        plan.folder
    ))
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf, process::Command};

    use super::*;
    use crate::core::tasks::{TaskId, bring::Plan};

    /// A repo `app` on `main` with `a.txt`, and the task branch `task/1-a`
    /// in the worktree `wt`, one commit ahead.
    struct Rig {
        _dir: tempfile::TempDir,
        repo: PathBuf,
        tree: PathBuf,
        start: String,
    }

    fn run(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn commit(dir: &Path, file: &str, text: &str) {
        fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", file]);
        run(dir, &["commit", "-q", "-m", file]);
    }

    fn rig() -> Rig {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (repo, tree) = (root.join("app"), root.join("app-task-1-a"));
        fs::create_dir(&repo).unwrap();
        run(&repo, &["init", "-q", "-b", "main"]);
        run(&repo, &["config", "user.name", "Test User"]);
        run(&repo, &["config", "user.email", "test@example.invalid"]);
        run(&repo, &["config", "commit.gpgsign", "false"]);
        commit(&repo, "a.txt", "one\n");
        let start = run(&repo, &["rev-parse", "HEAD"]);
        let at = tree.to_str().unwrap();
        run(&repo, &["worktree", "add", "-q", "-b", "task/1-a", at]);
        commit(&tree, "b.txt", "task\n");
        Rig {
            _dir: dir,
            repo,
            tree,
            start,
        }
    }

    impl Rig {
        fn ask(&self, expect: Option<&str>) -> Ask {
            Ask {
                id: TaskId(1),
                branch: "task/1-a".to_owned(),
                worktree: Some(self.tree.to_str().unwrap().to_owned()),
                base: Some("main".to_owned()),
                start: Some(self.start.clone()),
                expect: expect.map(str::to_owned),
            }
        }

        fn look(&self) -> Outcome {
            bring(&Git::default(), &self.repo, &self.ask(None))
        }

        fn plan(&self) -> Plan {
            match self.look() {
                Outcome::Ready(plan) => plan,
                other => panic!("{other:?}"),
            }
        }

        fn merge(&self, git: &Git, tip: &str) -> Outcome {
            bring(git, &self.repo, &self.ask(Some(tip)))
        }

        fn refused(&self) -> String {
            match self.look() {
                Outcome::Refused(why) => why,
                other => panic!("{other:?}"),
            }
        }

        /// Everything a merge could change in the main checkout.
        fn state(&self) -> (String, String, bool) {
            (
                run(&self.repo, &["rev-parse", "HEAD"]),
                run(&self.repo, &["status", "--porcelain"]),
                self.repo.join(".git/MERGE_HEAD").exists(),
            )
        }

        /// Both sides change `a.txt`.
        fn diverge(&self) {
            commit(&self.tree, "a.txt", "from the task\n");
            commit(&self.repo, "a.txt", "from main\n");
        }
    }

    /// A git with no `merge-tree --write-tree`, as before 2.38.
    fn old_git(dir: &Path) -> Git {
        let prog = dir.join("old-git");
        let text =
            "#!/bin/sh\nfor a; do [ \"$a\" = merge-tree ] && exit 129; done\nexec git \"$@\"\n";
        crate::runtime::test_script::write_executable(&prog, text);
        Git {
            prog: prog.into_os_string(),
            ..Git::default()
        }
    }

    #[test]
    fn the_look_names_the_branches_the_folder_and_the_commits() {
        let rig = rig();
        let plan = rig.plan();
        assert_eq!(plan.branch, "task/1-a");
        assert_eq!(plan.target, "main");
        assert_eq!(plan.folder, rig.repo.to_str().unwrap());
        assert_eq!(plan.commits, 1);
        assert_eq!(plan.tip, run(&rig.tree, &["rev-parse", "HEAD"]));
    }

    #[test]
    fn a_clean_merge_lands_on_the_base_and_keeps_the_worktree_and_branch() {
        let rig = rig();
        let plan = rig.plan();
        let made = rig.merge(&Git::default(), &plan.tip);
        assert_eq!(made, Outcome::Merged(plan.clone()));
        assert_eq!(run(&rig.repo, &["rev-parse", "HEAD"]), plan.tip);
        assert!(rig.tree.join("b.txt").exists());
        run(&rig.repo, &["rev-parse", "--verify", "refs/heads/task/1-a"]);
    }

    #[test]
    fn a_diverged_base_gets_a_merge_commit() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        let plan = rig.plan();
        assert!(matches!(
            rig.merge(&Git::default(), &plan.tip),
            Outcome::Merged(_)
        ));
        let parents = run(&rig.repo, &["log", "-1", "--format=%P %s"]);
        assert!(parents.contains(&plan.tip), "{parents}");
        assert!(parents.ends_with("Merge branch 'task/1-a'"), "{parents}");
    }

    #[test]
    fn a_conflict_names_the_files_and_leaves_the_checkout_as_it_was() {
        for old in [false, true] {
            let rig = rig();
            rig.diverge();
            let git = match old {
                true => old_git(rig._dir.path()),
                false => Git::default(),
            };
            let plan = rig.plan();
            let before = rig.state();
            let made = rig.merge(&git, &plan.tip);
            assert_eq!(
                made,
                Outcome::Conflict(plan, vec!["a.txt".to_owned()]),
                "old git: {old}"
            );
            assert_eq!(rig.state(), before, "old git: {old}");
            assert_eq!(
                fs::read_to_string(rig.repo.join("a.txt")).unwrap(),
                "from main\n"
            );
        }
    }

    #[test]
    fn uncommitted_changes_refuse_in_either_folder() {
        let rig = rig();
        fs::write(rig.tree.join("new.txt"), "x").unwrap();
        let why = rig.refused();
        assert!(why.contains(rig.tree.to_str().unwrap()), "{why}");
        assert!(why.contains("left out") && why.contains("commit"), "{why}");
        fs::remove_file(rig.tree.join("new.txt")).unwrap();
        fs::write(rig.repo.join("a.txt"), "edited").unwrap();
        let why = rig.refused();
        assert!(
            why.contains("uncommitted") && why.contains("stash"),
            "{why}"
        );
    }

    #[test]
    fn a_merge_or_rebase_in_progress_refuses_and_names_the_way_out() {
        let rig = rig();
        rig.diverge();
        let out = Command::new("git")
            .args(["merge", "task/1-a"])
            .current_dir(&rig.repo)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let why = rig.refused();
        assert!(why.contains("git merge --abort"), "{why}");
        run(&rig.repo, &["merge", "--abort"]);
        let out = Command::new("git")
            .args(["rebase", "main"])
            .current_dir(&rig.tree)
            .output()
            .unwrap();
        assert!(!out.status.success());
        let why = rig.refused();
        assert!(why.contains("git rebase --abort"), "{why}");
    }

    #[test]
    fn a_detached_or_other_branch_checkout_refuses() {
        let rig = rig();
        run(&rig.repo, &["switch", "-q", "--detach"]);
        let why = rig.refused();
        assert!(
            why.contains("detached") && why.contains("git switch main"),
            "{why}"
        );
        run(&rig.repo, &["switch", "-q", "-c", "other"]);
        let why = rig.refused();
        assert!(
            why.contains("on other") && why.contains("git switch main"),
            "{why}"
        );
    }

    #[test]
    fn a_repo_with_a_remote_refuses() {
        let rig = rig();
        run(&rig.repo, &["remote", "add", "origin", "/nowhere"]);
        let why = rig.refused();
        assert!(why.contains("pull request"), "{why}");
    }

    #[test]
    fn nothing_to_merge_says_which_way() {
        let rig = rig();
        run(&rig.repo, &["merge", "-q", "task/1-a"]);
        let why = rig.refused();
        assert!(why.contains("press R"), "{why}");
        run(&rig.tree, &["reset", "-q", "--hard", &rig.start]);
        let why = rig.refused();
        assert!(why.contains("no commits"), "{why}");
    }

    #[test]
    fn a_branch_that_moved_is_asked_again_and_nothing_is_merged() {
        let rig = rig();
        let shown = rig.plan();
        commit(&rig.tree, "c.txt", "later\n");
        let before = rig.state();
        match rig.merge(&Git::default(), &shown.tip) {
            Outcome::Moved(plan) => assert_eq!(plan.commits, 2),
            other => panic!("{other:?}"),
        }
        assert_eq!(rig.state(), before);
    }

    #[test]
    fn every_rule_is_checked_again_at_the_merge() {
        let rig = rig();
        let plan = rig.plan();
        fs::write(rig.tree.join("new.txt"), "x").unwrap();
        let before = rig.state();
        let made = rig.merge(&Git::default(), &plan.tip);
        assert!(matches!(made, Outcome::Refused(_)), "{made:?}");
        assert_eq!(rig.state(), before);
    }

    #[test]
    fn no_identity_names_the_fix_before_touching_the_checkout() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        let plan = rig.plan();
        run(&rig.repo, &["config", "user.useConfigOnly", "true"]);
        run(&rig.repo, &["config", "user.name", ""]);
        run(&rig.repo, &["config", "user.email", ""]);
        let before = rig.state();
        match rig.merge(&Git::default(), &plan.tip) {
            Outcome::Refused(why) => {
                assert!(why.contains("git config --global user.email"), "{why}");
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(rig.state(), before);
    }

    #[test]
    fn a_hook_that_stops_the_merge_is_undone() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        let hook = rig.repo.join(".git/hooks/pre-merge-commit");
        crate::runtime::test_script::write_executable(
            &hook,
            "#!/bin/sh\necho 'error: the hook says no' >&2\nexit 1\n",
        );
        let plan = rig.plan();
        let before = rig.state();
        match rig.merge(&Git::default(), &plan.tip) {
            Outcome::Refused(why) => assert!(why.contains("the hook says no"), "{why}"),
            other => panic!("{other:?}"),
        }
        assert_eq!(rig.state(), before);
    }
}
