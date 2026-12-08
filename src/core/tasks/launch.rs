//! The rules of a task's worktree (task-board S2): its branch, its path, its
//! base, and what the git thread is asked and answers. No IO but one
//! existence check; every value is checked here before any git call.

use std::path::{Component, Path, PathBuf};

use super::{TaskId, slug};
use crate::core::layout::PaneId;

/// Why a worktree cannot be created.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    Tmp,
    NoParent,
    Exists,
    NoBase,
    BadBranch,
    BadPath,
    BadBase,
}

impl Refusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::Tmp => "tasks: task worktrees cannot live under /tmp",
            Self::NoParent => "tasks: the repo has no parent folder for a worktree",
            Self::Exists => "tasks: that worktree folder already exists",
            Self::NoBase => "tasks: the main checkout has no branch to start from",
            Self::BadBranch => "tasks: the branch name is not a valid git branch name",
            Self::BadPath => "tasks: the worktree must sit next to the repo",
            Self::BadBase => "tasks: the base is not a valid git ref",
        }
    }
}

/// How big a worktree is on disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Bytes(u64),
    /// The count was cut by its time cap.
    AtLeast(u64),
    Unknown,
}

/// What the app asks of the git thread.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaskGitCmd {
    /// The sizes of these worktree folders.
    Sizes { seq: u64, paths: Vec<String> },
    /// A worktree and branch for task `id`, from the repo of `cwd`.
    Add {
        seq: u64,
        cwd: String,
        id: TaskId,
        title: String,
    },
}

/// What the git thread answers.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaskGitReply {
    Sizes {
        seq: u64,
        sizes: Vec<(String, Size)>,
    },
    Added {
        seq: u64,
        id: TaskId,
        branch: String,
        path: String,
        base: String,
        start: String,
    },
    Failed {
        seq: u64,
        reason: String,
    },
}

impl Size {
    /// `12 GB`, `340 MB`; `unknown` when it could not be read.
    pub fn label(self) -> String {
        match self {
            Self::Unknown => "unknown".to_owned(),
            Self::Bytes(b) => human(b),
            Self::AtLeast(b) => format!("at least {}", human(b)),
        }
    }
}

fn human(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    match unit {
        0 => format!("{bytes} B"),
        _ => format!("{value:.1} {}", UNITS[unit]).replace(".0 ", " "),
    }
}

/// The total of the sizes that could be read, `at least` when one was cut and
/// `+ N unreadable` for those that could not.
pub fn total_label(sizes: &[Size]) -> String {
    let (mut total, mut cut, mut lost) = (0u64, false, 0);
    for size in sizes {
        match *size {
            Size::Bytes(b) => total = total.saturating_add(b),
            Size::AtLeast(b) => (total, cut) = (total.saturating_add(b), true),
            Size::Unknown => lost += 1,
        }
    }
    let label = Size::if_cut(total, cut).label();
    if lost == 0 {
        label
    } else {
        format!("{label} + {lost} unreadable")
    }
}

impl Size {
    fn if_cut(bytes: u64, cut: bool) -> Size {
        if cut {
            Size::AtLeast(bytes)
        } else {
            Size::Bytes(bytes)
        }
    }
}

/// `task/<id>-<slug>`.
pub fn branch_name(id: TaskId, title: &str) -> String {
    format!("task/{}-{}", id.0, slug(title))
}

/// `<parent>/<repo>-task-<id>-<slug>`: beside the repo, never under `/tmp`
/// (the jail refuses it).
pub fn worktree_path(repo: &Path, id: TaskId, title: &str) -> Result<PathBuf, Refusal> {
    let parent = repo.parent().ok_or(Refusal::NoParent)?;
    let name = repo.file_name().ok_or(Refusal::NoParent)?.to_string_lossy();
    if parent.starts_with("/tmp") || parent.starts_with("/private/tmp") {
        return Err(Refusal::Tmp);
    }
    Ok(parent.join(format!("{name}-task-{}-{}", id.0, slug(title))))
}

/// The ref to start from: the target of `origin/HEAD`, else the branch of the
/// main checkout; a detached checkout has none.
pub fn base_ref(origin_head: Option<&str>, branch: Option<&str>) -> Result<String, Refusal> {
    [origin_head, branch]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|r| !r.is_empty())
        .map(str::to_owned)
        .ok_or(Refusal::NoBase)
}

/// A folder nothing is at, not even a dangling link.
pub fn path_free(path: &Path) -> Result<(), Refusal> {
    match path.symlink_metadata() {
        Ok(_) => Err(Refusal::Exists),
        Err(_) => Ok(()),
    }
}

/// Whether `name` is a ref git accepts and none that could pass as an option.
fn refname_ok(name: &str) -> bool {
    let part = |p: &str| !p.is_empty() && !p.starts_with('.') && !p.ends_with(".lock");
    !name.starts_with('-')
        && !name.ends_with('.')
        && !name.contains("..")
        && !name.contains("@{")
        && name != "@"
        && name.split('/').all(part)
        && name
            .chars()
            .all(|c| !c.is_control() && !" ~^:?*[\\".contains(c))
}

/// The check before any git call: a branch and a base git accepts, a path
/// that is a sibling of `repo` and has no `..`.
pub fn validate(repo: &Path, branch: &str, path: &Path, base: &str) -> Result<(), Refusal> {
    if !refname_ok(branch) {
        return Err(Refusal::BadBranch);
    }
    if !refname_ok(base) {
        return Err(Refusal::BadBase);
    }
    let plain = path.is_absolute() && path.components().all(|c| c != Component::ParentDir);
    let beside = path.parent() == repo.parent() && path != repo;
    if plain && beside {
        Ok(())
    } else {
        Err(Refusal::BadPath)
    }
}

/// The programs the picker lists after the lazarobox chat.
pub const TERMINAL_AGENTS: [&str; 4] = ["claude", "codex", "gemini", "opencode"];

/// An agent of a task, in memory only: a pane id never reaches the disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Link {
    Chat(PaneId),
}

impl Link {
    pub fn pane(self) -> PaneId {
        match self {
            Self::Chat(pane) => pane,
        }
    }
}

/// The picker line of task `id`: the chat, then each terminal agent, the
/// highlighted one in brackets, the ones not on the PATH marked.
pub fn pick_line(id: TaskId, at: usize, found: &[String]) -> String {
    let names = ["chat"].into_iter().chain(TERMINAL_AGENTS);
    let items: Vec<String> = names
        .enumerate()
        .map(|(n, name)| {
            let missing = n > 0 && !found.iter().any(|f| f == name);
            let name = if missing {
                format!("{name} (n/a)")
            } else {
                name.to_owned()
            };
            if n == at { format!("[{name}]") } else { name }
        })
        .collect();
    format!("agent for #{}: {}", id.0, items.join(" \u{b7} "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_name_task_id_slug() {
        assert_eq!(
            branch_name(TaskId(7), "Fix Login Bug"),
            "task/7-fix-login-bug"
        );
        assert_eq!(branch_name(TaskId(2), "  "), "task/2-task");
    }

    #[test]
    fn path_beside_repo() {
        let path = worktree_path(Path::new("/home/u/app"), TaskId(7), "Fix Login Bug");
        assert_eq!(path, Ok(PathBuf::from("/home/u/app-task-7-fix-login-bug")));
        let tmp = worktree_path(Path::new("/tmp/x/app"), TaskId(1), "a");
        assert_eq!(tmp, Err(Refusal::Tmp));
        let root = worktree_path(Path::new("/"), TaskId(1), "a");
        assert_eq!(root, Err(Refusal::NoParent));
    }

    #[test]
    fn base_origin_head_else_main_branch() {
        assert_eq!(
            base_ref(Some("origin/main\n"), Some("dev")).unwrap(),
            "origin/main"
        );
        assert_eq!(base_ref(None, Some("dev")).unwrap(), "dev");
        assert_eq!(base_ref(Some(" "), None), Err(Refusal::NoBase));
    }

    #[test]
    fn existing_path_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(path_free(dir.path()), Err(Refusal::Exists));
        assert_eq!(path_free(&dir.path().join("new")), Ok(()));
        let link = dir.path().join("dangling");
        std::os::unix::fs::symlink(dir.path().join("nowhere"), &link).unwrap();
        assert_eq!(path_free(&link), Err(Refusal::Exists));
    }

    #[test]
    fn validate_refuses_what_git_could_misread() {
        let repo = Path::new("/home/u/app");
        let ok = Path::new("/home/u/app-task-1-a");
        assert_eq!(validate(repo, "task/1-a", ok, "origin/main"), Ok(()));
        for bad in [
            "-x", "a..b", "a b", "a/", "a.lock", "@", "a@{1}", "a~1", "a//b", ".a", "a\n",
        ] {
            assert_eq!(
                validate(repo, bad, ok, "main"),
                Err(Refusal::BadBranch),
                "{bad:?}"
            );
            assert_eq!(
                validate(repo, "ok", ok, bad),
                Err(Refusal::BadBase),
                "{bad:?}"
            );
        }
        for path in [
            "/home/u/app",
            "/home/u/app/inside",
            "/etc/x",
            "/home/u/../x/a",
            "rel",
        ] {
            let got = validate(repo, "ok", Path::new(path), "main");
            assert_eq!(got, Err(Refusal::BadPath), "{path}");
        }
    }

    #[test]
    fn sizes_read_as_text() {
        let gb = 1024u64.pow(3);
        let sizes = [
            Size::Bytes(10 * gb),
            Size::Unknown,
            Size::Bytes(gb + gb / 5 * 2),
        ];
        assert_eq!(total_label(&sizes), "11.4 GB + 1 unreadable");
        assert_eq!(total_label(&[]), "0 B");
        assert_eq!(Size::Unknown.label(), "unknown");
        assert_eq!(total_label(&[Size::AtLeast(2048)]), "at least 2 KB");
    }
}
