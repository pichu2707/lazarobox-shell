//! The cleanup verdict (task-board S7): whether a done task's worktree may be
//! removed, from the facts the git thread read. A port of the rules of
//! `scripts/clean-builds.sh`. Pure: nothing here touches the disk.

use std::{
    borrow::Cow,
    path::{Component, Path},
};

use super::TaskId;

/// What the git thread read about one task worktree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Facts {
    /// The path is a sibling of the repo named for the task.
    pub in_pattern: bool,
    /// The main checkout of the repo.
    pub main: bool,
    /// The folder lazarobox runs from, or one the board was opened in.
    pub own: bool,
    pub locked: bool,
    /// The worktree holds the base branch.
    pub base_branch: bool,
    /// The base the task records is the one the repo gives, and is neither
    /// the task's own branch nor `HEAD`. The record is a file anyone can edit.
    pub base_ok: bool,
    pub exists: bool,
    pub tree: Tree,
    /// Its commits are in the base ref.
    pub in_base: bool,
    /// Its HEAD commit.
    pub head: String,
    /// The head commits of the pull requests `gh` says are merged.
    pub merged_heads: Vec<String>,
    pub running: Running,
    /// A pane or an agent of the task is inside it.
    pub live: bool,
    /// The tasks made from its branch that still have a worktree or branch.
    pub dependents: Vec<TaskId>,
}

/// What `git status` says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tree {
    Clean,
    /// Changed tracked files and/or untracked files.
    Changed {
        tracked: bool,
        untracked: bool,
    },
    /// `git status` failed: refused, never guessed.
    Unread,
}

/// Whether a program runs from inside the worktree.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Running {
    No,
    /// None found, but some processes could not be read.
    NoUnread,
    Yes,
    /// This system cannot list running programs.
    Unknown,
}

/// Why a worktree is not removed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reason {
    Pattern,
    Main,
    Own,
    Locked,
    BaseBranch,
    BadBase,
    Dirty,
    Untracked,
    Unread,
    NotMerged,
    Running,
    Unknown,
    Live,
    /// Tasks are built on its branch.
    Dependents(Vec<TaskId>),
}

/// What may be done with a worktree.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Every rule holds: `git worktree remove` and `git branch -d`. `unread`:
    /// some processes could not be read, so a running program may be missed.
    Remove {
        unread: bool,
    },
    /// The folder is gone: only the record is cleared.
    Gone,
    Refuse(Vec<Reason>),
}

/// What happened after a removal.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Done {
    Removed,
    /// The worktree went; the branch stays, and why.
    BranchKept(String),
}

/// The worktree of a task, as the board recorded it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Clean {
    pub id: TaskId,
    pub branch: Option<String>,
    pub path: String,
    pub base: Option<String>,
    /// The base, when it is the branch of another task (the app checks it
    /// against the board): the one base besides the repo's that is accepted.
    pub stacked: Option<String>,
    /// The tasks made from this branch that still have a worktree or branch.
    pub dependents: Vec<TaskId>,
}

impl Reason {
    pub fn text(&self) -> Cow<'static, str> {
        let text = match self {
            Self::Pattern => "not a task worktree",
            Self::Main => "the main checkout",
            Self::Own => "lazarobox runs from there",
            Self::Locked => "locked",
            Self::BaseBranch => "it holds the base branch",
            Self::BadBase => "its recorded base is not the repo's base",
            Self::Dirty => "uncommitted changes",
            Self::Untracked => "untracked files",
            Self::Unread => "its state could not be read",
            Self::NotMerged => "commits not in the base branch",
            Self::Running => "a program runs from it",
            Self::Unknown => "running programs cannot be checked on this system",
            Self::Live => "an agent is running there; close its tab first",
            Self::Dependents(ids) => {
                let names: Vec<String> = ids.iter().map(|id| format!("#{}", id.0)).collect();
                let names = names.join(", ");
                return Cow::Owned(format!("tasks built on it: {names} (clean those first)"));
            }
        };
        Cow::Borrowed(text)
    }
}

impl Verdict {
    /// What the confirmation says of the check.
    pub fn state(&self) -> String {
        match self {
            Self::Remove { unread: false } => {
                "clean · merged · not locked · nothing running".to_owned()
            }
            Self::Remove { unread: true } => {
                "clean · merged · not locked · nothing running · some processes could not be read"
                    .to_owned()
            }
            Self::Gone => "the folder is already gone".to_owned(),
            Self::Refuse(why) => format!("not removable: {}", join(why)),
        }
    }

    /// The notice of a refused cleanup, `None` when nothing is refused.
    pub fn refusal(&self) -> Option<String> {
        match self {
            Self::Refuse(why) => Some(format!("tasks: not removed: {}", join(why))),
            _ => None,
        }
    }
}

fn join(why: &[Reason]) -> String {
    let texts: Vec<_> = why.iter().map(|r| r.text()).collect();
    texts.join(", ")
}

/// Whether `path` is where task `id`'s worktree goes: beside `repo`, named
/// `<repo>-task-<id>-…`, absolute and with no `..`.
pub fn in_pattern(repo: &Path, id: TaskId, path: &Path) -> bool {
    let (Some(parent), Some(name)) = (repo.parent(), repo.file_name()) else {
        return false;
    };
    let prefix = format!("{}-task-{}-", name.to_string_lossy(), id.0);
    let named = path.file_name().is_some_and(|n| {
        let n = n.to_string_lossy();
        n.starts_with(&prefix) && n.len() > prefix.len()
    });
    let plain = path.is_absolute() && path.components().all(|c| c != Component::ParentDir);
    plain && named && path.parent() == Some(parent)
}

/// What `git status --porcelain` says.
pub fn tree_of(porcelain: &str) -> Tree {
    let lines = porcelain.lines().filter(|l| !l.trim().is_empty());
    let (mut tracked, mut untracked) = (false, false);
    for line in lines {
        if line.starts_with("??") {
            untracked = true;
        } else {
            tracked = true;
        }
    }
    match tracked || untracked {
        true => Tree::Changed { tracked, untracked },
        false => Tree::Clean,
    }
}

/// Whether `exe`, as `/proc` or `ps` print it, is a file inside `dir`.
pub fn exe_under(exe: &str, dir: &Path) -> bool {
    let exe = exe.strip_suffix(" (deleted)").unwrap_or(exe);
    Path::new(exe).starts_with(dir) && Path::new(exe) != dir
}

/// What the facts allow: every reason that fails is listed.
pub fn verdict(facts: &Facts) -> Verdict {
    if !facts.in_pattern {
        return Verdict::Refuse(vec![Reason::Pattern]);
    }
    if !facts.exists {
        return Verdict::Gone;
    }
    let merged =
        facts.in_base || (!facts.head.is_empty() && facts.merged_heads.contains(&facts.head));
    let (tracked, untracked) = match facts.tree {
        Tree::Changed { tracked, untracked } => (tracked, untracked),
        _ => (false, false),
    };
    let checks = [
        (facts.main, Reason::Main),
        (facts.own, Reason::Own),
        (facts.locked, Reason::Locked),
        (facts.base_branch, Reason::BaseBranch),
        (!facts.base_ok, Reason::BadBase),
        (tracked, Reason::Dirty),
        (untracked, Reason::Untracked),
        (facts.tree == Tree::Unread, Reason::Unread),
        (!merged, Reason::NotMerged),
        (facts.running == Running::Yes, Reason::Running),
        (facts.running == Running::Unknown, Reason::Unknown),
        (facts.live, Reason::Live),
        (
            !facts.dependents.is_empty(),
            Reason::Dependents(facts.dependents.clone()),
        ),
    ];
    let why: Vec<Reason> = checks.into_iter().filter(|c| c.0).map(|c| c.1).collect();
    if why.is_empty() {
        Verdict::Remove {
            unread: facts.running == Running::NoUnread,
        }
    } else {
        Verdict::Refuse(why)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Facts of a worktree every rule lets go.
    fn ok() -> Facts {
        Facts {
            in_pattern: true,
            main: false,
            own: false,
            locked: false,
            base_branch: false,
            base_ok: true,
            exists: true,
            tree: Tree::Clean,
            in_base: true,
            head: "abc".to_owned(),
            merged_heads: Vec::new(),
            running: Running::No,
            live: false,
            dependents: Vec::new(),
        }
    }

    fn refused(facts: &Facts, want: &[Reason]) {
        assert_eq!(verdict(facts), Verdict::Refuse(want.to_vec()));
    }

    #[test]
    fn allow_head_in_base() {
        assert_eq!(verdict(&ok()), Verdict::Remove { unread: false });
    }

    #[test]
    fn refuse_main_checkout() {
        refused(&Facts { main: true, ..ok() }, &[Reason::Main]);
    }

    #[test]
    fn refuse_own_checkout() {
        refused(&Facts { own: true, ..ok() }, &[Reason::Own]);
    }

    #[test]
    fn refuse_locked() {
        refused(
            &Facts {
                locked: true,
                ..ok()
            },
            &[Reason::Locked],
        );
    }

    #[test]
    fn refuse_base_branch() {
        refused(
            &Facts {
                base_branch: true,
                ..ok()
            },
            &[Reason::BaseBranch],
        );
    }

    #[test]
    fn refuse_missing_pattern_and_gone_missing() {
        let gone = Facts {
            exists: false,
            ..ok()
        };
        assert_eq!(verdict(&gone), Verdict::Gone);
        let hand_edited = Facts {
            in_pattern: false,
            ..gone
        };
        refused(&hand_edited, &[Reason::Pattern]);
        refused(
            &Facts {
                in_pattern: false,
                ..ok()
            },
            &[Reason::Pattern],
        );
    }

    #[test]
    fn refuse_a_base_the_repo_does_not_give() {
        let facts = Facts {
            base_ok: false,
            ..ok()
        };
        refused(&facts, &[Reason::BadBase]);
    }

    #[test]
    fn unread_processes_do_not_refuse_but_say_so() {
        let running = Running::NoUnread;
        let v = verdict(&Facts { running, ..ok() });
        assert_eq!(v, Verdict::Remove { unread: true });
        assert!(v.state().contains("some processes could not be read"));
        assert!(!verdict(&ok()).state().contains("could not be read"));
    }

    #[test]
    fn refuse_dirty() {
        let tree = Tree::Changed {
            tracked: true,
            untracked: false,
        };
        refused(&Facts { tree, ..ok() }, &[Reason::Dirty]);
    }

    #[test]
    fn refuse_untracked() {
        let tree = Tree::Changed {
            tracked: false,
            untracked: true,
        };
        refused(&Facts { tree, ..ok() }, &[Reason::Untracked]);
    }

    #[test]
    fn refuse_status_failed() {
        let tree = Tree::Unread;
        refused(&Facts { tree, ..ok() }, &[Reason::Unread]);
    }

    #[test]
    fn allow_gh_merged_same_head() {
        let squashed = Facts {
            in_base: false,
            merged_heads: vec!["old".to_owned(), "abc".to_owned()],
            ..ok()
        };
        assert_eq!(verdict(&squashed), Verdict::Remove { unread: false });
    }

    #[test]
    fn refuse_gh_merged_other_head() {
        let moved_on = Facts {
            in_base: false,
            merged_heads: vec!["old".to_owned()],
            ..ok()
        };
        refused(&moved_on, &[Reason::NotMerged]);
        // No head at all is no match, even against an empty merged head.
        let empty = Facts {
            in_base: false,
            head: String::new(),
            merged_heads: vec![String::new()],
            ..ok()
        };
        refused(&empty, &[Reason::NotMerged]);
    }

    #[test]
    fn refuse_running_exe() {
        let running = Running::Yes;
        refused(&Facts { running, ..ok() }, &[Reason::Running]);
    }

    #[test]
    fn refuse_unknown_os() {
        let running = Running::Unknown;
        refused(&Facts { running, ..ok() }, &[Reason::Unknown]);
    }

    #[test]
    fn refuse_live_pane_or_link() {
        refused(&Facts { live: true, ..ok() }, &[Reason::Live]);
    }

    #[test]
    fn every_failed_reason_is_listed() {
        let facts = Facts {
            locked: true,
            in_base: false,
            tree: Tree::Changed {
                tracked: true,
                untracked: true,
            },
            ..ok()
        };
        let line = verdict(&facts).refusal().unwrap();
        assert_eq!(
            line,
            "tasks: not removed: locked, uncommitted changes, untracked files, \
             commits not in the base branch"
        );
        assert_eq!(Verdict::Remove { unread: false }.refusal(), None);
    }

    #[test]
    fn the_pattern_is_a_sibling_named_for_the_task() {
        let repo = Path::new("/home/u/app");
        let id = TaskId(7);
        let yes = |p: &str| in_pattern(repo, id, Path::new(p));
        assert!(yes("/home/u/app-task-7-fix-login"));
        assert!(!yes("/home/u"));
        assert!(!yes("/home/u/app"));
        assert!(!yes("/home/u/app-task-8-x"));
        assert!(!yes("/home/u/app-task-7"));
        assert!(!yes("/home/u/other-task-7-x"));
        assert!(!yes("/home/u/app/app-task-7-x"));
        assert!(!yes("/home/u/x/../app-task-7-x"));
        assert!(!yes("app-task-7-x"));
    }

    #[test]
    fn porcelain_tells_tracked_from_untracked() {
        assert_eq!(tree_of(""), Tree::Clean);
        let both = Tree::Changed {
            tracked: true,
            untracked: true,
        };
        // The first line may have lost its leading blank to a trim.
        assert_eq!(tree_of("M a\n?? b"), both);
        assert_eq!(tree_of(" M a\n?? b"), both);
        let new = Tree::Changed {
            tracked: false,
            untracked: true,
        };
        assert_eq!(tree_of("?? b\n?? c"), new);
    }

    #[test]
    fn an_exe_is_under_a_folder_by_whole_names() {
        let dir = Path::new("/w/app-task-1-a");
        assert!(exe_under("/w/app-task-1-a/target/release/app", dir));
        assert!(exe_under("/w/app-task-1-a/x (deleted)", dir));
        assert!(!exe_under("/w/app-task-1-ab/x", dir));
        assert!(!exe_under("/w/app-task-1-a", dir));
        assert!(!exe_under("/usr/bin/sleep", dir));
    }

    #[test]
    fn dependents_refuse_cleanup() {
        let facts = Facts {
            dependents: vec![TaskId(7)],
            ..ok()
        };
        let want = Verdict::Refuse(vec![Reason::Dependents(vec![TaskId(7)])]);
        assert_eq!(verdict(&facts), want);
        assert_eq!(
            want.refusal().as_deref(),
            Some("tasks: not removed: tasks built on it: #7 (clean those first)")
        );
        let two = Facts {
            dependents: vec![TaskId(7), TaskId(9)],
            ..ok()
        };
        assert_eq!(
            verdict(&two).refusal().as_deref(),
            Some("tasks: not removed: tasks built on it: #7, #9 (clean those first)")
        );
    }

    #[test]
    fn the_dependents_reason_joins_the_others() {
        let facts = Facts {
            tree: Tree::Changed {
                tracked: true,
                untracked: false,
            },
            dependents: vec![TaskId(7)],
            ..ok()
        };
        assert_eq!(
            verdict(&facts).refusal().as_deref(),
            Some(
                "tasks: not removed: uncommitted changes, tasks built on it: #7 (clean those first)"
            )
        );
        assert!(verdict(&facts).state().contains("tasks built on it: #7"));
    }
}
