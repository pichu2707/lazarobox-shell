//! `git_branch_delete` (#979): the argv of the delete of a merged local
//! branch, of the checks before it (the tip, the current branch, the base
//! branch, the worktrees) and the parse of their output. Pure.

use super::{GitDir, GitError, base, parse::tidy};

/// The longest branch name the tool takes, in bytes.
pub const MAX_BRANCH_BYTES: usize = 200;
/// The most characters of git's reason that a result shows.
const REASON_SHOWN: usize = 200;
/// The characters of an object name the question shows.
#[cfg(test)]
const SHORT_ID: usize = 7;

/// Checks a branch name the model gave: a plain name of ASCII letters,
/// digits and `._-/`, a valid ref name that cannot read as an option. Narrower
/// than git on purpose: a name that is not plain is refused, never guessed.
pub fn check_branch(name: &str) -> Result<(), GitError> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/".contains(c);
    let part_ok =
        |part: &str| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock");
    let ok = !name.is_empty()
        && name.len() <= MAX_BRANCH_BYTES
        && name.chars().all(plain)
        && !name.starts_with(['-', '/'])
        && !name.ends_with(['/', '.'])
        && !name.contains("..")
        && name != "HEAD"
        && name.split('/').all(part_ok);
    if ok { Ok(()) } else { Err(GitError::Branch) }
}

/// `base(dir)` and then `words`.
fn with(dir: &GitDir, words: &[&str]) -> Vec<String> {
    let mut argv = base(dir);
    argv.extend(words.iter().map(|w| (*w).to_owned()));
    argv
}

/// The full object name of the branch's tip, or exit 1 when there is no such
/// local branch.
pub fn branch_tip_argv(dir: &GitDir, name: &str) -> Result<Vec<String>, GitError> {
    check_branch(name)?;
    let tip = format!("refs/heads/{name}^{{commit}}");
    Ok(with(dir, &["rev-parse", "--verify", "--quiet", &tip]))
}

/// The name of the branch HEAD is on; exit 1 when HEAD is detached.
pub fn current_branch_argv(dir: &GitDir) -> Vec<String> {
    with(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"])
}

/// `origin/<base>`: the branch the remote calls its default; exit 1 when
/// `origin/HEAD` is not set.
pub fn base_branch_argv(dir: &GitDir) -> Vec<String> {
    with(
        dir,
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
    )
}

/// Every worktree with the branch it has checked out.
pub fn worktrees_argv(dir: &GitDir) -> Vec<String> {
    with(dir, &["worktree", "list", "--porcelain"])
}

/// The branches the worktrees have checked out: the main checkout's first.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Worktrees {
    pub main: Option<String>,
    pub all: Vec<String>,
}

/// The output of [`worktrees_argv`]: one block per worktree, the main
/// checkout first; a detached one has no `branch` line.
pub fn parse_worktrees(raw: &str) -> Worktrees {
    let branch_of = |block: &str| {
        (block.lines())
            .find_map(|line| line.strip_prefix("branch refs/heads/"))
            .map(str::to_owned)
    };
    let mut blocks = raw.split("\n\n").filter(|b| !b.trim().is_empty());
    let main = blocks.next().and_then(branch_of);
    let rest = blocks.filter_map(branch_of);
    Worktrees {
        all: main.iter().cloned().chain(rest).collect(),
        main,
    }
}

/// The base branch name in the output of [`base_branch_argv`] (`origin/main`
/// gives `main`).
pub fn parse_base(raw: &str) -> Option<String> {
    let name = raw.trim().strip_prefix("origin/")?;
    (!name.is_empty()).then(|| name.to_owned())
}

/// `git branch -d -- <name>`: git itself refuses a branch that is not merged.
/// `-D` only with `force`, which the user approved in a question of its own.
pub fn branch_delete_argv(dir: &GitDir, name: &str, force: bool) -> Result<Vec<String>, GitError> {
    check_branch(name)?;
    let flag = if force { "-D" } else { "-d" };
    Ok(with(dir, &["branch", flag, "--", name]))
}

/// The commits only `name` holds: reachable from it and from no other local
/// or remote branch. These are the ones a forced delete loses.
pub fn lost_count_argv(dir: &GitDir, name: &str) -> Result<Vec<String>, GitError> {
    check_branch(name)?;
    let tip = format!("refs/heads/{name}");
    // The pattern is relative to `refs/heads/`, which `--branches` strips.
    let exclude = format!("--exclude={name}");
    let words = [
        "rev-list",
        "--count",
        &tip,
        "--not",
        &exclude,
        "--branches",
        "--remotes",
    ];
    Ok(with(dir, &words))
}

/// The count in the output of [`lost_count_argv`].
pub fn parse_count(raw: &str) -> Option<usize> {
    raw.trim().parse().ok()
}

/// The branches git itself names as the default one, besides `origin/HEAD`.
pub const FIXED_BASES: [&str; 4] = ["main", "master", "develop", "trunk"];

/// `init.defaultBranch` of the repository's own config (the global one is not
/// read in the jail); exit 1 when it is not set.
pub fn default_branch_argv(dir: &GitDir) -> Vec<String> {
    with(dir, &["config", "--get", "init.defaultBranch"])
}

/// Whether `name` is a base branch that is never deleted: one of
/// [`FIXED_BASES`] or one of `known` (the `origin/HEAD` target, the
/// `init.defaultBranch` and the main checkout's branch, when they exist).
pub fn is_protected(name: &str, known: &[&str]) -> bool {
    FIXED_BASES.contains(&name) || known.contains(&name)
}

/// What `symbolic-ref HEAD` said about the branch HEAD is on.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Current {
    Branch(String),
    /// HEAD is detached: git's exit 1.
    Detached,
    /// Any other end: it is not known, so the delete is refused.
    Unknown,
}

/// Reads the end of [`current_branch_argv`]: only exit 1 means detached.
pub fn parse_current(exit: Option<i32>, timed_out: bool, text: &str) -> Current {
    match (exit, timed_out, text.trim()) {
        (Some(0), false, name) if !name.is_empty() => Current::Branch(name.to_owned()),
        (Some(1), false, _) => Current::Detached,
        _ => Current::Unknown,
    }
}

/// The seven first characters of an object name, for the question.
#[cfg(test)]
pub fn short_id(id: &str) -> String {
    id.chars().take(SHORT_ID).collect()
}

/// The line of git's words that says why: the first `error:` or `fatal:`
/// line, else the first line, as one clean cut line.
pub fn reason_line(text: &str) -> String {
    let lines = || text.lines().map(str::trim).filter(|l| !l.is_empty());
    let line = lines()
        .find(|l| l.starts_with("error:") || l.starts_with("fatal:"))
        .or_else(|| lines().next())
        .unwrap_or_default();
    tidy(line).chars().take(REASON_SHOWN).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gd() -> GitDir {
        GitDir::new("/home/u/repo/.git", "/home/u/repo/.git").unwrap()
    }

    fn tail(argv: &[String], n: usize) -> Vec<&str> {
        argv[argv.len() - n..].iter().map(String::as_str).collect()
    }

    // #979: only a plain, valid branch name goes any further.
    #[test]
    fn a_plain_branch_name_passes_and_every_odd_one_is_refused() {
        for ok in [
            "feat/x",
            "fix-1",
            "release_1.2",
            "a",
            "feat/worker-branch-delete",
        ] {
            assert_eq!(check_branch(ok), Ok(()), "{ok}");
        }
        let long = "a".repeat(MAX_BRANCH_BYTES + 1);
        for bad in [
            "",
            "-D",
            "--force",
            "-x",
            "/abs",
            ".hidden",
            "a/.b",
            "a//b",
            "a..b",
            "a/",
            "a.",
            "a.lock",
            "a/b.lock",
            "HEAD",
            "@",
            "a b",
            "a\nb",
            "a~1",
            "a^",
            "a:b",
            "a?b",
            "a*b",
            "a[b",
            "a\\b",
            "a@{u}",
            "ñandú",
            "refs/heads/x\0",
            long.as_str(),
        ] {
            assert_eq!(check_branch(bad), Err(GitError::Branch), "{bad:?}");
        }
    }

    // The delete is `branch -d --` and nothing else: no force, no remote.
    #[test]
    fn the_delete_argv_is_branch_d_and_never_force() {
        let argv = branch_delete_argv(&gd(), "feat/x", false).unwrap();
        assert_eq!(tail(&argv, 4), ["branch", "-d", "--", "feat/x"]);
        for word in [
            "-D", "--force", "-f", "push", "--delete", "fetch", "--prune",
        ] {
            assert!(!argv.iter().any(|a| a == word), "{word}");
        }
        assert!(argv.iter().any(|a| a == "--no-pager"));
        assert_eq!(
            branch_delete_argv(&gd(), "-D", false),
            Err(GitError::Branch)
        );
        // The forced one is `-D` and nothing else changes: still no remote.
        let forced = branch_delete_argv(&gd(), "feat/x", true).unwrap();
        assert_eq!(tail(&forced, 4), ["branch", "-D", "--", "feat/x"]);
        for word in ["--force", "-f", "push", "--delete", "fetch", "--prune"] {
            assert!(!forced.iter().any(|a| a == word), "{word}");
        }
        assert_eq!(branch_delete_argv(&gd(), "-D", true), Err(GitError::Branch));
    }

    #[test]
    fn the_lost_count_is_what_no_other_branch_or_remote_holds() {
        let argv = lost_count_argv(&gd(), "feat/x").unwrap();
        assert_eq!(
            tail(&argv, 7),
            [
                "rev-list",
                "--count",
                "refs/heads/feat/x",
                "--not",
                "--exclude=feat/x",
                "--branches",
                "--remotes"
            ]
        );
        assert_eq!(lost_count_argv(&gd(), "-x"), Err(GitError::Branch));
        assert_eq!(lost_count_argv(&gd(), "a b"), Err(GitError::Branch));
        assert_eq!(parse_count("3\n"), Some(3));
        assert_eq!(parse_count("0\n"), Some(0));
        assert_eq!(parse_count("x"), None);
        assert_eq!(parse_count(""), None);
    }

    #[test]
    fn the_checks_name_the_local_branch_ref_and_the_current_and_base() {
        let tip = branch_tip_argv(&gd(), "feat/x").unwrap();
        assert_eq!(
            tail(&tip, 4),
            [
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/feat/x^{commit}"
            ]
        );
        assert_eq!(branch_tip_argv(&gd(), "a b"), Err(GitError::Branch));
        assert_eq!(
            tail(&current_branch_argv(&gd()), 4),
            ["symbolic-ref", "--quiet", "--short", "HEAD"]
        );
        assert_eq!(
            tail(&base_branch_argv(&gd()), 4),
            [
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD"
            ]
        );
        assert_eq!(
            tail(&worktrees_argv(&gd()), 3),
            ["worktree", "list", "--porcelain"]
        );
    }

    #[test]
    fn the_worktree_listing_gives_the_main_checkout_first_and_every_branch() {
        let raw = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\n\
                   worktree /r-a\nHEAD bbb\nbranch refs/heads/feat/a\n\n\
                   worktree /r-d\nHEAD ccc\ndetached\n\n\
                   worktree /r-b\nHEAD ddd\nbranch refs/heads/feat/b\n";
        let got = parse_worktrees(raw);
        assert_eq!(got.main.as_deref(), Some("main"));
        assert_eq!(got.all, ["main", "feat/a", "feat/b"]);
        let detached = parse_worktrees("worktree /r\nHEAD aaa\ndetached\n");
        assert_eq!((detached.main, detached.all), (None, Vec::new()));
        assert_eq!(parse_worktrees(""), Worktrees::default());
    }

    #[test]
    fn the_base_branch_is_what_origin_head_points_at() {
        assert_eq!(parse_base("origin/main\n").as_deref(), Some("main"));
        assert_eq!(
            parse_base("origin/release/1\n").as_deref(),
            Some("release/1")
        );
        assert_eq!(parse_base(""), None);
        assert_eq!(parse_base("upstream/main\n"), None);
    }

    // #979: the protected set is the fixed names plus what the repo says.
    #[test]
    fn a_base_branch_is_protected_by_its_name_or_by_what_the_repo_says() {
        for name in FIXED_BASES {
            assert!(is_protected(name, &[]), "{name}");
        }
        assert!(is_protected("release", &["main", "release"]));
        assert!(!is_protected("release", &["main"]));
        assert!(!is_protected("feat/x", &[]));
        assert!(!is_protected("mainline", &[]));
        assert_eq!(
            tail(&default_branch_argv(&gd()), 3),
            ["config", "--get", "init.defaultBranch"]
        );
    }

    // #979: the current branch check fails closed: only exit 1 is detached.
    #[test]
    fn only_exit_one_of_symbolic_ref_means_detached() {
        assert_eq!(
            parse_current(Some(0), false, "work\n"),
            Current::Branch("work".into())
        );
        assert_eq!(parse_current(Some(1), false, ""), Current::Detached);
        for (exit, timed_out) in [
            (Some(128), false),
            (Some(2), false),
            (None, false),
            (Some(0), true),
            (Some(1), true),
        ] {
            assert_eq!(
                parse_current(exit, timed_out, "work\n"),
                Current::Unknown,
                "{exit:?} {timed_out}"
            );
        }
        assert_eq!(parse_current(Some(0), false, "\n"), Current::Unknown);
    }

    #[test]
    fn the_question_shows_seven_characters_of_the_tip() {
        assert_eq!(
            short_id("0123456789abcdef0123456789abcdef01234567"),
            "0123456"
        );
        assert_eq!(short_id("abc"), "abc");
    }

    // The reason is git's own words, one clean cut line.
    #[test]
    fn the_reason_is_the_error_line_of_git_cut_and_cleaned() {
        let raw = "hint: x\nerror: the branch 'a' is not fully merged\nhint: if you are sure\n";
        assert_eq!(
            reason_line(raw),
            "error: the branch 'a' is not fully merged"
        );
        assert_eq!(reason_line("\n\nsomething odd\nmore"), "something odd");
        assert_eq!(reason_line("fatal: bad\x1b[2Jtext"), "fatal: bad?[2Jtext");
        assert_eq!(
            reason_line("error: ".to_owned().repeat(100).as_str())
                .chars()
                .count(),
            200
        );
        assert_eq!(reason_line(""), "");
    }
}
