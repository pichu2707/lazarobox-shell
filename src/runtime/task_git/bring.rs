//! The merge of a task's branch into the branch of the main checkout, only
//! after the user's `y`. Git runs as every other task command does: the
//! user's config and hooks apply, the git variables of the environment are
//! cut off, and it never reads a terminal. Nothing is forced, and no file the
//! user made is replaced: a merge that was stopped is taken back path by path.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use super::{
    Fail, Git,
    bring_core::{Ask, Outcome, Plan},
    prepare::{IDENTITY, said},
    wait,
};
use crate::core::tasks::launch::refname_ok;

/// The most paths a refusal names; the rest are counted.
const SHOWN: usize = 8;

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
        Some(tip) if tip != plan.tip || ask.into.as_ref().is_some_and(|t| *t != plan.target) => {
            Outcome::Moved(plan)
        }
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
    let lock = index_lock(git, repo)?;
    if lock.exists() {
        return Err(format!(
            "{} is there: a git is running in {folder}, or one died there; when none runs, delete that file, then press M",
            lock.display()
        ));
    }
    // With no remote, `origin/x` can only mean the local `x`: switching to it
    // by that name would detach HEAD.
    let base = ask.base.as_deref().filter(|b| refname_ok(b)).map(|b| {
        let local = format!("refs/heads/{b}");
        match b.strip_prefix("origin/") {
            Some(name)
                if git
                    .run(repo, &["rev-parse", "--verify", "-q", &local])
                    .is_err() =>
            {
                name
            }
            _ => b,
        }
    });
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
    for tree in trees_of_task(git, repo, &name, ask.worktree.as_deref())? {
        unfinished(git, &tree)?;
        if dirty(git, &tree)? {
            return Err(format!(
                "#{n}'s worktree {} has uncommitted changes, which would be left out: commit them there, then press M",
                tree.display()
            ));
        }
        left_out(git, (repo, &tree), &tip, branch, n)?;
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
    let diverged = !is_ancestor(git, repo, "HEAD", &tip);
    if diverged && setting(git, repo, "merge.ff").as_deref() == Some("only") {
        return Err(format!(
            "merge.ff is only, and {target} has commits {branch} does not: run git rebase {target} in #{n}'s worktree, then press M"
        ));
    }
    in_the_way(git, repo, &folder, &tip, None)?;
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

/// The file git holds while it changes the main checkout.
fn index_lock(git: &Git, repo: &Path) -> Result<PathBuf, String> {
    Ok(repo.join(read(git, repo, &["rev-parse", "--git-path", "index.lock"])?))
}

fn setting(git: &Git, repo: &Path, key: &str) -> Option<String> {
    git.run(repo, &["config", "--get", key]).ok()
}

/// Refuses a task worktree whose HEAD holds commits the merge would not
/// bring and the main checkout does not have.
fn left_out(
    git: &Git,
    (repo, tree): (&Path, &Path),
    tip: &str,
    branch: &str,
    n: u32,
) -> Result<(), String> {
    let head = read(git, tree, &["rev-parse", "HEAD"])?;
    if is_ancestor(git, repo, &head, tip) || is_ancestor(git, repo, &head, "HEAD") {
        return Ok(());
    }
    let short: String = head.chars().take(12).collect();
    Err(format!(
        "#{n}'s worktree {} is not on {branch} and has commits that would be left out: run git switch {branch} there, then git merge {short}, then press M",
        tree.display()
    ))
}

/// Refuses when a path the merge would add or change holds something git does
/// not track, ignored or not: git may replace it without a word. `result` is
/// the tree the merge would make, when git can say.
fn in_the_way(
    git: &Git,
    repo: &Path,
    folder: &str,
    tip: &str,
    result: Option<&str>,
) -> Result<(), String> {
    let changed = |range: &[&str]| {
        let mut args = vec![
            "diff",
            "--name-only",
            "--no-renames",
            "--diff-filter=d",
            "-z",
        ];
        args.extend(range);
        list(git, repo, &args)
    };
    let mut paths = changed(&[&format!("HEAD...{tip}")])?;
    if let Some(tree) = result {
        paths.extend(changed(&["HEAD", tree])?);
    }
    let mut suspects = BTreeMap::new();
    for path in &paths {
        let parts: Vec<&str> = path.split('/').collect();
        for end in 1..=parts.len() {
            let part = parts[..end].join("/");
            let Ok(meta) = std::fs::symlink_metadata(repo.join(&part)) else {
                break;
            };
            // A folder above the path is where it goes, not in its way.
            if end == parts.len() || !meta.is_dir() {
                suspects.insert(part, meta.is_dir());
            }
        }
    }
    let suspects: Vec<(String, bool)> = suspects.into_iter().collect();
    let held = held_at(git, repo, &suspects)?;
    if held.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{folder} has files git does not track where the merge would write: {}. move them away, then press M",
        some_of(&held)
    ))
}

/// The paths of a `-z` answer, as git printed them.
fn list(git: &Git, dir: &Path, args: &[&str]) -> Result<Vec<String>, String> {
    let out = wait(git.command(dir, args), git.query, None).map_err(said)?;
    if !out.status.success() {
        return Err("git could not read the repository".to_owned());
    }
    Ok((out.out.text.split('\0').filter(|p| !p.is_empty()))
        .map(str::to_owned)
        .collect())
}

/// What of `suspects` (paths that are on disk, and whether each is a folder)
/// git does not surely hold.
fn held_at(git: &Git, repo: &Path, suspects: &[(String, bool)]) -> Result<Vec<String>, String> {
    let mut held = Vec::new();
    for some in suspects.chunks(500) {
        // Without case: a disk that ignores it has one file for both names.
        let specs: Vec<String> = (some.iter())
            .map(|(path, _)| format!(":(icase,literal){path}"))
            .collect();
        let listed = |which: &[&str]| {
            let mut args = vec!["ls-files", "-z"];
            args.extend(which);
            args.push("--");
            args.extend(specs.iter().map(String::as_str));
            list(git, repo, &args)
        };
        let others = listed(&["--others"])?;
        let tracked = listed(&[])?;
        // A file git neither tracks nor lists under any spelling it can
        // compare (accents stored another way): not surely the merge's.
        let unknown = some.iter().filter(|(path, folder)| {
            // Only ASCII letters are folded: another case of any other letter
            // does not match, and the file is held.
            let same = |known: &String| known.eq_ignore_ascii_case(path);
            !folder && !tracked.iter().any(same) && !others.iter().any(same)
        });
        held.extend(unknown.map(|(path, _)| path.clone()));
        held.extend(others);
    }
    Ok(held)
}

/// The first few paths, safe to show, and how many more there are.
fn some_of(paths: &[String]) -> String {
    let shown: Vec<String> = (paths.iter().take(SHOWN))
        .map(|p| crate::core::ai::sanitize::visible(p))
        .collect();
    match paths.len().checked_sub(SHOWN).filter(|n| *n > 0) {
        Some(more) => format!("{} and {more} more", shown.join(", ")),
        None => shown.join(", "),
    }
}

fn dirty(git: &Git, dir: &Path) -> Result<bool, String> {
    let status = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    Ok(!read(git, dir, &status)?.is_empty())
}

/// The worktrees that have `branch` checked out, and the recorded one (a
/// rebase or a switch moves it off): only ones git itself lists, as anyone can
/// edit the record.
fn trees_of_task(
    git: &Git,
    repo: &Path,
    branch: &str,
    recorded: Option<&str>,
) -> Result<Vec<PathBuf>, String> {
    let list = read(git, repo, &["worktree", "list", "--porcelain"])?;
    let held = format!("branch {branch}");
    Ok((list.split("\n\n"))
        // The first is the main checkout, checked on its own.
        .skip(1)
        .filter_map(|block| {
            let path = block.lines().find_map(|l| l.strip_prefix("worktree "))?;
            let ours = block.lines().any(|l| l == held) || Some(path) == recorded;
            ours.then(|| PathBuf::from(path))
        })
        .filter(|tree| tree.is_dir())
        .collect())
}

/// The files `merge-tree` says would conflict, without touching the checkout;
/// `None` when this git cannot say (before 2.38).
fn predicted(git: &Git, repo: &Path, tip: &str) -> Option<(String, Vec<String>)> {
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
    // The first field is the tree, then the conflicting files.
    let mut fields = names(&ended.out.text);
    if fields.is_empty() {
        return None;
    }
    let tree = fields.remove(0).trim().to_owned();
    match ended.status.code() {
        Some(0) => Some((tree, Vec::new())),
        Some(1) => Some((tree, fields)),
        _ => None,
    }
}

/// The names of a `-z` list, with what would not show written out.
fn names(list: &str) -> Vec<String> {
    (list.split('\0').filter(|n| !n.is_empty()))
        .map(crate::core::ai::sanitize::visible)
        .collect()
}

/// Merges `plan.tip`. A merge that stops is aborted, and what it says is left
/// as it was has been checked.
fn merge(git: &Git, repo: &Path, plan: Plan) -> Result<Outcome, String> {
    let tip = plan.tip.as_str();
    let predicted = predicted(git, repo, tip);
    if let Some((_, files)) = predicted.as_ref().filter(|p| !p.1.is_empty()) {
        return Ok(Outcome::Conflict(plan, files.clone()));
    }
    let result = predicted.map(|p| p.0);
    // A merge commit needs an identity; asked before anything is touched, in
    // any language.
    let off = setting(git, repo, "merge.ff");
    if !is_ancestor(git, repo, "HEAD", tip) || off.as_deref() == Some("false") {
        match git.run(repo, &["var", "GIT_COMMITTER_IDENT"]) {
            Err(Fail::Git(line)) => return Err(format!("{line}; {IDENTITY}")),
            Err(fail) => return Err(said(fail)),
            Ok(_) => {}
        }
    }
    let head = read(git, repo, &["rev-parse", "HEAD"])?;
    let message = format!("Merge branch '{}'", plan.branch);
    // A git that cannot predict the merge must not move files into renamed
    // folders, where nothing looked for the user's files.
    let renames: &[&str] = match result {
        Some(_) => &[],
        None => &["-c", "merge.directoryRenames=false"],
    };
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
    // Right before the merge: the flag above only guards a fast-forward.
    in_the_way(git, repo, &plan.folder, tip, result.as_deref())?;
    let lock = index_lock(git, repo)?;
    // Run apart from `Git::run`: the whole of what git says is wanted.
    let limit = git.limit(&args);
    let args = [renames, &args[..]].concat();
    let why = match wait(git.command(repo, &args), limit, None) {
        Ok(ended) if ended.status.success() => return Ok(Outcome::Merged(plan)),
        Ok(ended) => whole(&ended.err),
        Err(fail) => said(fail),
    };
    // Killed in the middle: nothing can be restored while the lock is there.
    if lock.exists() && !is_ancestor(git, repo, tip, "HEAD") {
        let left = list(git, repo, &STATUS)?;
        let left: Vec<String> = left
            .iter()
            .filter_map(|l| l.get(3..))
            .map(str::to_owned)
            .collect();
        let left = match left.is_empty() {
            true => String::new(),
            false => format!(" Changed or new there: {}.", some_of(&left)),
        };
        return Err(format!(
            "the merge was cut off and git left {}, so nothing was put back: when no git runs in {}, delete that file, then run git status.{left} git said: {}",
            lock.display(),
            plan.folder,
            if why.is_empty() { "nothing" } else { &why }
        ));
    }
    let unmerged = ["diff", "--name-only", "--diff-filter=U", "-z"];
    let files = git
        .run(repo, &unmerged)
        .map(|l| names(&l))
        .unwrap_or_default();
    let merging = |git: &Git| {
        git.run(repo, &["rev-parse", "--verify", "-q", "MERGE_HEAD"])
            .is_ok()
    };
    let stopped = merging(git);
    if stopped {
        let _ = git.run(repo, &["merge", "--abort"]);
    }
    let same = git
        .run(repo, &["rev-parse", "HEAD"])
        .is_ok_and(|now| now == head);
    let folder = &plan.folder;
    if merging(git) {
        return Err(format!(
            "the merge stopped and {folder} could not be put back: run git status there. git said: {why}"
        ));
    }
    if !same {
        // A hook can hang after the commit is made.
        if is_ancestor(git, repo, tip, "HEAD") {
            return Ok(Outcome::Merged(plan));
        }
        return Err(format!(
            "the merge stopped and HEAD of {folder} moved: run git log and git status there. git said: {why}"
        ));
    }
    let left = take_back(git, repo, tip, result.as_deref()).map_err(|unread| {
        format!("the merge stopped and {folder} could not be checked ({unread}): run git status there. git said: {why}")
    })?;
    if !left.is_empty() {
        return Err(format!(
            "the merge stopped, and {folder} has changes now: {}. Look with git status; git restore --source=HEAD --staged --worktree <file> undoes one you do not want. git said: {why}",
            some_of(&left)
        ));
    }
    if !files.is_empty() {
        return Ok(Outcome::Conflict(plan, files));
    }
    let next = match why.contains("failed to sign") {
        true => "fix the signing, or run git config commit.gpgsign false there, then press M. ",
        false => "",
    };
    let why = match why.is_empty() {
        true => "git gave no reason".to_owned(),
        false => why,
    };
    Err(format!(
        "{next}git could not merge: {why}. {folder} is as it was"
    ))
}

/// What git wrote to stderr, as one line.
fn whole(err: &str) -> String {
    let lines: Vec<&str> = err
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" ")
}

/// The status that names every changed and new file.
const STATUS: [&str; 6] = [
    "status",
    "--porcelain",
    "--no-renames",
    "--untracked-files=all",
    "--ignore-submodules=none",
    "-z",
];

/// Undoes what a merge that was stopped left in a checkout that was clean: a
/// path goes back only when the index and the file both hold what the merge
/// would have put there. Returns the paths still changed.
fn take_back(
    git: &Git,
    repo: &Path,
    tip: &str,
    result: Option<&str>,
) -> Result<Vec<String>, String> {
    let staged = list(
        git,
        repo,
        &["diff", "--cached", "--name-only", "--no-renames", "-z"],
    )?;
    if !staged.is_empty() {
        let tree = result.unwrap_or(tip);
        let other = list(
            git,
            repo,
            &[
                "diff",
                "--cached",
                "--name-only",
                "--no-renames",
                "-z",
                tree,
            ],
        )?;
        let edited = list(git, repo, &["diff", "--name-only", "--no-renames", "-z"])?;
        let ours: Vec<&str> = (staged.iter())
            .filter(|p| !other.contains(p) && !edited.contains(p))
            .map(String::as_str)
            .collect();
        for some in ours.chunks(500) {
            let mut args = vec![
                "--literal-pathspecs",
                "restore",
                "--source=HEAD",
                "--staged",
                "--worktree",
                "--",
            ];
            args.extend(some);
            // What cannot be restored is listed below.
            let _ = git.run(repo, &args);
        }
    }
    let left = list(git, repo, &STATUS)?;
    Ok(left
        .iter()
        .filter_map(|l| l.get(3..))
        .map(str::to_owned)
        .collect())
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
                into: None,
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

    impl Rig {
        fn ignore(&self, pattern: &str) {
            let file = self.repo.join(".git/info/exclude");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let mut text = fs::read_to_string(&file).unwrap_or_default();
            text.push_str(pattern);
            text.push('\n');
            fs::write(file, text).unwrap();
        }

        fn hook(&self, name: &str, body: &str) {
            let hook = self.repo.join(".git/hooks").join(name);
            crate::runtime::test_script::write_executable(&hook, format!("#!/bin/sh\n{body}\n"));
        }
    }

    /// A git that runs `before` in the shell ahead of the real one.
    fn wrapped_git(dir: &Path, before: &str) -> Git {
        let prog = dir.join("wrapped-git");
        let text = format!("#!/bin/sh\n{before}\nexec git \"$@\"\n");
        crate::runtime::test_script::write_executable(&prog, &text);
        Git {
            prog: prog.into_os_string(),
            ..Git::default()
        }
    }

    fn refusal_of(outcome: Outcome) -> String {
        match outcome {
            Outcome::Refused(why) => why,
            other => panic!("{other:?}"),
        }
    }

    /// What the branch adds or changes, and what the user has there.
    fn in_the_way(branch: &str, user: &str, ignore: &str, diverge: bool) {
        let rig = rig();
        let added = rig.tree.join(branch);
        fs::create_dir_all(added.parent().unwrap()).unwrap();
        commit(&rig.tree, branch, "from the task\n");
        if diverge {
            commit(&rig.repo, "c.txt", "main\n");
        }
        rig.ignore(ignore);
        let kept = rig.repo.join(user);
        fs::create_dir_all(kept.parent().unwrap()).unwrap();
        fs::write(&kept, "mine\n").unwrap();
        let before = rig.state();
        let why = rig.refused();
        assert!(why.contains(user), "{branch} over {user}: {why}");
        assert!(why.contains("move"), "{why}");
        assert_eq!(rig.state(), before);
        assert_eq!(fs::read_to_string(&kept).unwrap(), "mine\n");
    }

    #[test]
    fn an_ignored_file_or_folder_the_merge_would_replace_refuses() {
        for diverge in [false, true] {
            in_the_way("secret.env", "secret.env", "secret.env", diverge);
            in_the_way("data", "data/keep", "data/", diverge);
            in_the_way("data/x", "data", "data", diverge);
        }
    }

    #[test]
    fn a_file_that_appears_after_the_look_is_found_right_before_the_merge() {
        let rig = rig();
        commit(&rig.tree, "secret.env", "from the task\n");
        commit(&rig.repo, "c.txt", "main\n");
        rig.ignore("secret.env");
        let plan = rig.plan();
        let user = rig.repo.join("secret.env");
        let git = wrapped_git(
            rig._dir.path(),
            &format!(
                "for a; do [ \"$a\" = merge-tree ] && echo mine > '{}'; done",
                user.display()
            ),
        );
        let why = refusal_of(rig.merge(&git, &plan.tip));
        assert!(why.contains("secret.env"), "{why}");
        assert_eq!(fs::read_to_string(user).unwrap(), "mine\n");
    }

    // The last guard, for a file made while git starts to merge.
    #[test]
    fn a_fast_forward_never_overwrites_an_ignored_file() {
        let rig = rig();
        commit(&rig.tree, "secret.env", "from the task\n");
        rig.ignore("secret.env");
        let plan = rig.plan();
        let user = rig.repo.join("secret.env");
        let git = wrapped_git(
            rig._dir.path(),
            &format!(
                "case \"$*\" in *'merge --no-edit'*) echo mine > '{}';; esac",
                user.display()
            ),
        );
        refusal_of(rig.merge(&git, &plan.tip));
        assert_eq!(fs::read_to_string(user).unwrap(), "mine\n");
    }

    #[test]
    fn a_worktree_off_the_branch_with_later_commits_refuses() {
        for detach in [true, false] {
            let rig = rig();
            match detach {
                true => run(&rig.tree, &["switch", "-q", "--detach"]),
                false => run(&rig.tree, &["switch", "-q", "-c", "side"]),
            };
            commit(&rig.tree, "later.txt", "later\n");
            let why = rig.refused();
            assert!(why.contains(rig.tree.to_str().unwrap()), "{why}");
            assert!(why.contains("git switch task/1-a"), "{why}");
            assert!(why.contains("git merge "), "{why}");
        }
        // Behind the branch, nothing is left out.
        let rig = rig();
        run(&rig.tree, &["switch", "-q", "--detach", &rig.start]);
        rig.plan();
    }

    #[test]
    fn a_hook_past_the_limit_takes_back_only_what_the_merge_put_there() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        rig.hook("pre-merge-commit", "exec sleep 5");
        let plan = rig.plan();
        let before = rig.state();
        let git = Git {
            add: std::time::Duration::from_secs(1),
            ..Git::default()
        };
        let why = refusal_of(rig.merge(&git, &plan.tip));
        assert!(why.contains("as it was"), "{why}");
        assert_eq!(rig.state(), before);
        assert!(!rig.repo.join("b.txt").exists());
    }

    #[test]
    fn what_a_stopped_merge_leaves_behind_is_named_and_not_reset() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        rig.hook(
            "pre-merge-commit",
            "echo hook > c.txt; echo hook > made.txt; exec sleep 5",
        );
        let plan = rig.plan();
        let git = Git {
            add: std::time::Duration::from_secs(1),
            ..Git::default()
        };
        let why = refusal_of(rig.merge(&git, &plan.tip));
        assert!(!why.contains("as it was"), "{why}");
        for part in ["c.txt", "made.txt", "git status", "git restore"] {
            assert!(why.contains(part), "{part}: {why}");
        }
        assert!(!why.contains("reset"), "{why}");
        assert_eq!(
            fs::read_to_string(rig.repo.join("c.txt")).unwrap(),
            "hook\n"
        );
        assert!(rig.repo.join("made.txt").exists());
        assert!(!rig.repo.join("b.txt").exists());
    }

    #[test]
    fn an_abort_that_fails_says_the_checkout_was_not_put_back() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        rig.hook("pre-merge-commit", "exit 1");
        let plan = rig.plan();
        let git = wrapped_git(
            rig._dir.path(),
            "case \"$*\" in *'merge --abort'*) exit 1;; esac",
        );
        let why = refusal_of(rig.merge(&git, &plan.tip));
        assert!(why.contains("could not be put back"), "{why}");
    }

    #[test]
    fn a_hook_that_hangs_after_the_merge_commit_still_reports_the_merge() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        rig.hook("post-merge", "exec sleep 5");
        let plan = rig.plan();
        let git = Git {
            add: std::time::Duration::from_secs(1),
            ..Git::default()
        };
        assert_eq!(rig.merge(&git, &plan.tip), Outcome::Merged(plan));
    }

    #[test]
    fn merge_ff_only_on_a_diverged_base_says_how_to_go_on() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        let plan = rig.plan();
        run(&rig.repo, &["config", "merge.ff", "only"]);
        let why = rig.refused();
        assert!(
            why.contains("merge.ff") && why.contains("git rebase main"),
            "{why}"
        );
        let why = refusal_of(rig.merge(&Git::default(), &plan.tip));
        assert!(why.contains("git rebase main"), "{why}");
    }

    #[test]
    fn a_signing_failure_keeps_its_whole_message_and_names_the_way_out() {
        let rig = rig();
        commit(&rig.repo, "c.txt", "main\n");
        let signer = rig._dir.path().join("no-gpg");
        crate::runtime::test_script::write_executable(
            &signer,
            "#!/bin/sh\necho 'first line of the signer' >&2\necho 'the key is locked' >&2\nexit 1\n",
        );
        run(&rig.repo, &["config", "commit.gpgsign", "true"]);
        run(
            &rig.repo,
            &["config", "gpg.program", signer.to_str().unwrap()],
        );
        let plan = rig.plan();
        let before = rig.state();
        let why = refusal_of(rig.merge(&Git::default(), &plan.tip));
        for part in [
            "failed to sign",
            "the key is locked",
            "commit.gpgsign false",
        ] {
            assert!(why.contains(part), "{part}: {why}");
        }
        assert_eq!(rig.state(), before);
    }

    // As on a disk that ignores case, or that stores accents its own way.
    #[test]
    fn a_name_git_does_not_know_as_written_is_held() {
        let rig = rig();
        for file in ["secret.env", "\u{e9}.env"] {
            fs::write(rig.repo.join(file), "mine").unwrap();
        }
        let held = |name: &str| {
            let at = [(name.to_owned(), false)];
            held_at(&Git::default(), &rig.repo, &at).unwrap()
        };
        assert_eq!(held("Secret.env"), ["secret.env"]);
        assert_eq!(held("\u{c9}.env"), ["\u{c9}.env"]);
        // Tracked, also under another case: only one file can be there.
        assert_eq!(held("a.txt"), Vec::<String>::new());
        assert_eq!(held("A.txt"), Vec::<String>::new());
    }

    /// A git that, asked to merge, does `then` and dies.
    fn cut_git(dir: &Path, then: &str) -> Git {
        let prog = dir.join("cut-git");
        let text = format!(
            "#!/bin/sh\nfor a; do [ \"$a\" = merge ] && {{ {then}; exit 137; }}; done\nexec git \"$@\"\n"
        );
        crate::runtime::test_script::write_executable(&prog, &text);
        Git {
            prog: prog.into_os_string(),
            ..Git::default()
        }
    }

    #[test]
    fn a_merge_cut_off_names_the_lock_and_what_is_left() {
        let rig = rig();
        let lock = rig.repo.join(".git/index.lock");
        let git = cut_git(
            rig._dir.path(),
            &format!("touch '{}'; echo half > b.txt", lock.display()),
        );
        let plan = rig.plan();
        let why = refusal_of(rig.merge(&git, &plan.tip));
        for part in [lock.to_str().unwrap(), "b.txt", "delete", "git status"] {
            assert!(why.contains(part), "{part}: {why}");
        }
        assert!(!why.contains("git restore"), "{why}");
        assert!(!why.contains("as it was"), "{why}");
        assert!(lock.exists(), "the lock is the user's to delete");
    }

    #[test]
    fn a_lock_already_there_refuses_before_merging() {
        let rig = rig();
        let plan = rig.plan();
        fs::write(rig.repo.join(".git/index.lock"), "").unwrap();
        let why = refusal_of(rig.merge(&Git::default(), &plan.tip));
        assert!(!why.contains("could not merge"), "{why}");
        assert!(
            why.contains("index.lock") && !why.contains("cut off"),
            "{why}"
        );
    }

    #[test]
    fn a_git_without_merge_tree_does_not_follow_renamed_folders() {
        let rig = rig();
        let prog = rig._dir.path().join("older-git");
        let log = rig._dir.path().join("merges");
        let text = format!(
            "#!/bin/sh\nfor a; do [ \"$a\" = merge-tree ] && exit 129; done\nfor a; do [ \"$a\" = merge ] && echo \"$@\" >> '{}'; done\nexec git \"$@\"\n",
            log.display()
        );
        crate::runtime::test_script::write_executable(&prog, &text);
        let git = Git {
            prog: prog.into_os_string(),
            ..Git::default()
        };
        let plan = rig.plan();
        assert!(matches!(rig.merge(&git, &plan.tip), Outcome::Merged(_)));
        let merged = fs::read_to_string(log).unwrap();
        assert!(merged.contains("merge.directoryRenames=false"), "{merged}");
    }

    #[test]
    fn merge_ff_false_needs_an_identity_before_anything_is_touched() {
        let rig = rig();
        let plan = rig.plan();
        for (key, value) in [
            ("merge.ff", "false"),
            ("user.useConfigOnly", "true"),
            ("user.name", ""),
            ("user.email", ""),
        ] {
            run(&rig.repo, &["config", key, value]);
        }
        let why = refusal_of(rig.merge(&Git::default(), &plan.tip));
        // Asked before the merge, not told by the merge that failed.
        assert!(why.ends_with(IDENTITY), "{why}");
        assert!(!why.contains("could not merge"), "{why}");
    }

    #[test]
    fn a_base_named_after_a_remote_that_is_gone_means_the_local_branch() {
        let rig = rig();
        let ask = Ask {
            base: Some("origin/main".to_owned()),
            ..rig.ask(None)
        };
        let made = bring(&Git::default(), &rig.repo, &ask);
        assert!(matches!(made, Outcome::Ready(_)), "{made:?}");
    }

    #[test]
    fn a_checkout_that_switched_since_the_question_is_asked_again() {
        let rig = rig();
        let shown = rig.plan();
        run(&rig.repo, &["switch", "-q", "-c", "other"]);
        let ask = Ask {
            base: None,
            into: Some(shown.target.clone()),
            ..rig.ask(Some(&shown.tip))
        };
        match bring(&Git::default(), &rig.repo, &ask) {
            Outcome::Moved(plan) => assert_eq!(plan.target, "other"),
            other => panic!("{other:?}"),
        }
        assert_eq!(run(&rig.repo, &["rev-parse", "HEAD"]), rig.start);
    }

    #[test]
    fn a_dirty_submodule_counts_even_when_the_config_hides_it() {
        let rig = rig();
        let sub = rig._dir.path().join("lib");
        fs::create_dir(&sub).unwrap();
        run(&sub, &["init", "-q"]);
        run(&sub, &["config", "user.name", "Test User"]);
        run(&sub, &["config", "user.email", "test@example.invalid"]);
        run(&sub, &["config", "commit.gpgsign", "false"]);
        commit(&sub, "s.txt", "s\n");
        let allow = "protocol.file.allow=always";
        run(
            &rig.repo,
            &[
                "-c",
                allow,
                "submodule",
                "add",
                "-q",
                sub.to_str().unwrap(),
                "lib",
            ],
        );
        run(&rig.repo, &["commit", "-q", "-m", "lib"]);
        run(&rig.repo, &["config", "diff.ignoreSubmodules", "all"]);
        fs::write(rig.repo.join("lib/s.txt"), "edited\n").unwrap();
        let why = rig.refused();
        assert!(why.contains("uncommitted"), "{why}");
    }

    #[test]
    fn a_conflicting_name_with_control_characters_is_written_out() {
        let rig = rig();
        let name = "a\u{1b}[31m.txt";
        commit(&rig.tree, name, "from the task\n");
        commit(&rig.repo, name, "from main\n");
        let plan = rig.plan();
        match rig.merge(&Git::default(), &plan.tip) {
            Outcome::Conflict(_, files) => {
                assert!(!files[0].contains('\u{1b}'), "{files:?}");
                assert!(files[0].contains(".txt"), "{files:?}");
            }
            other => panic!("{other:?}"),
        }
    }
}
