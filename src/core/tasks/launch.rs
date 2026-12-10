//! The rules of a task's worktree (task-board S2): its branch, its path, its
//! base, and what the git thread is asked and answers. No IO but one
//! existence check; every value is checked here before any git call.

use std::{
    path::{Component, Path, PathBuf},
    time::Instant,
};

use super::{
    Task, TaskId,
    cleanup::{Clean, Done, Verdict},
    merge::Found,
    result::ResultFacts,
    slug,
};
use crate::core::{
    ai::loadout::{
        LoadoutRef, Saved,
        view::{NOT_APPLIED, summary},
    },
    layout::PaneId,
    pane::PaneSize,
    pty::SpawnSpec,
};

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
    /// Which of the terminal agents are on the PATH.
    Agents,
    /// What each of these branches says about its merge, in the repo of `cwd`.
    Merge {
        seq: u64,
        cwd: String,
        probes: Vec<Probe>,
    },
    /// What may be done with this worktree, in the repo of `cwd`; with
    /// `remove`, and only when every rule holds, removes it. `live` is what
    /// the app knows: a pane or an agent of the task is inside it.
    Cleanup {
        seq: u64,
        cwd: String,
        task: Clean,
        live: bool,
        remove: bool,
    },
    /// What these branches changed, read-only, in the repo of `cwd`.
    Facts {
        seq: u64,
        cwd: String,
        probes: Vec<Probe>,
    },
}

/// A task the merge check looks at.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Probe {
    pub id: TaskId,
    pub branch: String,
    /// The ref the branch was made from, and the commit it started at.
    pub base: Option<String>,
    pub start: Option<String>,
}

/// What reading one branch gave.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum FactsOutcome {
    Read(ResultFacts),
    /// The branch, the start or the base is not something git can read.
    Unread,
    /// Git did not finish in time.
    Late,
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
    Agents {
        found: Vec<String>,
    },
    Merged {
        seq: u64,
        found: Vec<(TaskId, Found)>,
    },
    Cleaned {
        seq: u64,
        id: TaskId,
        verdict: Verdict,
        /// What was removed; `None` for a look, or when the verdict refused.
        done: Option<Done>,
    },
    /// What was read of each probed task's branch.
    Facts {
        seq: u64,
        found: Vec<(TaskId, FactsOutcome)>,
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
pub fn refname_ok(name: &str) -> bool {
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

/// How a terminal agent ended.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Done,
    Failed,
    Cancelled,
}

/// How a terminal agent ended: stopped from the board is `Cancelled`, exit
/// code 0 is `Done`, any other code (or none reported) is `Failed`.
pub fn end_of(status: Option<u32>, stopped: bool) -> End {
    match (stopped, status) {
        (true, _) => End::Cancelled,
        (false, Some(0)) => End::Done,
        (false, _) => End::Failed,
    }
}

/// A terminal agent of a task: its program, when it started, what its process
/// reported and, once it exited, how and when it ended.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Term {
    pub pane: PaneId,
    pub program: &'static str,
    pub since: Instant,
    pub status: Option<u32>,
    pub stopped: bool,
    pub end: Option<(End, Instant)>,
    /// The last rows of its screen, copied once when it ended.
    pub tail: Vec<String>,
}

/// The most rows and columns of a screen kept when an agent ends.
pub const EXIT_ROWS: usize = 24;
pub const EXIT_COLS: usize = 160;

/// An agent of a task, in memory only: a pane id never reaches the disk.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Link {
    Chat(PaneId),
    Term(Term),
}

impl Link {
    pub fn pane(&self) -> PaneId {
        match self {
            Self::Chat(pane) => *pane,
            Self::Term(term) => term.pane,
        }
    }
}

/// What the runtime checks before a terminal agent starts: the worktree
/// (`SpawnSpec::cwd`) is the folder recorded, and `name` resolves to a regular
/// executable on the PATH that is outside it and outside the `repo`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentGuard {
    pub name: &'static str,
    pub repo: PathBuf,
}

/// How to start a terminal agent: no arguments (the task text never reaches
/// it), the worktree as folder, and its exit code reported. `program` is only
/// the name: the runtime replaces it with the absolute path it vets, so a bare
/// name is never searched for from the worktree.
pub fn terminal_spec(
    program: &'static str,
    repo: PathBuf,
    cwd: PathBuf,
    size: PaneSize,
) -> SpawnSpec {
    let mut spec = SpawnSpec::new(Some(program), cwd, size);
    spec.report_status = true;
    spec.guard = Some(AgentGuard {
        name: program,
        repo,
    });
    spec
}

/// What the picker says while a terminal agent is highlighted.
pub const PICK_NOTICE: &str = "not masked or approved by lazarobox; the chat is";

/// What a launch of the terminal agent `program` says, every time.
pub fn launch_notice(program: &str, loadout: bool) -> String {
    let more = if loadout {
        " \u{b7} this task's loadout is not applied to terminal agents"
    } else {
        ""
    };
    format!(
        "tasks: lazarobox cannot mask secrets or personal data, or ask approvals, for what \
         {program} sends or does; the lazarobox chat can{more}"
    )
}

/// The loadout a launch from the picker takes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kit {
    /// No narrowing, whatever the task holds.
    None,
    /// The loadout the task holds.
    Saved,
}

/// What the picker has chosen: the row and the loadout.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Choice {
    pub at: usize,
    pub kit: Kit,
}

impl Choice {
    /// The picker as it opens: the chat, with the task's saved loadout when it
    /// has one.
    pub fn first(has_saved: bool) -> Choice {
        let kit = if has_saved { Kit::Saved } else { Kit::None };
        Choice { at: 0, kit }
    }

    /// The choice after `p`: the next loadout, back to `none` after the last.
    pub fn cycled(self, has_saved: bool) -> Choice {
        let kit = match self.kit {
            Kit::Saved => Kit::None,
            Kit::None if has_saved => Kit::Saved,
            Kit::None => Kit::None,
        };
        Choice { kit, ..self }
    }
}

/// The part of the picker line that tells the loadout: `p: saved · read, search`
/// while the chat is highlighted, the not-applied notice on a terminal agent
/// of a task with a loadout, nothing otherwise.
pub fn pick_segment(task: Option<&Task>, choice: Choice) -> String {
    let saved = task.and_then(|t| t.loadout.as_ref());
    if choice.at > 0 {
        return saved.map_or_else(String::new, |_| NOT_APPLIED.to_owned());
    }
    match (choice.kit, saved) {
        (Kit::Saved, Some(Saved::Ref(LoadoutRef::Inline(l)))) => {
            format!("p: saved \u{b7} {}", summary(l))
        }
        (Kit::Saved, Some(Saved::Ref(LoadoutRef::Named(name)))) => {
            format!("p: saved \u{b7} {name}")
        }
        (Kit::Saved, Some(Saved::Unreadable(_))) => "p: saved \u{2717}".to_owned(),
        _ => "p: none".to_owned(),
    }
}

/// The picker line of task `id` in `width` columns: the chat, then each
/// terminal agent, the highlighted one in brackets, the ones not on the PATH
/// marked. The options shown are a window around the highlighted one, with
/// `…` on each side that is cut.
pub fn pick_line(
    id: TaskId,
    choice: Choice,
    found: &[String],
    width: usize,
    segment: &str,
) -> String {
    let at = choice.at;
    let names = ["chat"].into_iter().chain(TERMINAL_AGENTS);
    let items: Vec<String> = names
        .enumerate()
        .map(|(n, name)| {
            let missing = n > 0 && !found.iter().any(|f| f == name);
            let name = if missing {
                format!("{name} \u{2717}")
            } else {
                name.to_owned()
            };
            if n == at { format!("[{name}]") } else { name }
        })
        .collect();
    let head = format!("agent for #{}: ", id.0);
    let room = width.saturating_sub(head.chars().count());
    // The loadout segment comes last and is cut with `…` before the picked
    // option is: the options and the notice give way to it.
    let shown = items[at.min(items.len() - 1)].chars().count();
    let seg_room = room.saturating_sub(shown + 5);
    let segment = cut_with_ellipsis(segment, seg_room);
    let room = match segment.is_empty() {
        true => room,
        false => room.saturating_sub(segment.chars().count() + 3),
    };
    let text = |lo: usize, hi: usize| {
        let left = if lo > 0 { "\u{2026} " } else { "" };
        let right = if hi + 1 < items.len() {
            " \u{2026}"
        } else {
            ""
        };
        format!("{left}{}{right}", items[lo..=hi].join(" \u{b7} "))
    };
    let notice = (at > 0).then_some(PICK_NOTICE);
    let reserve = notice.map_or(0, |n| n.chars().count() + 3);
    let fits = |lo, hi| text(lo, hi).chars().count() + reserve <= room;
    let at = at.min(items.len() - 1);
    let (mut lo, mut hi) = (at, at);
    loop {
        if hi + 1 < items.len() && fits(lo, hi + 1) {
            hi += 1;
        } else if lo > 0 && fits(lo - 1, hi) {
            lo -= 1;
        } else {
            break;
        }
    }
    let options = text(lo, hi);
    let left = room.saturating_sub(options.chars().count() + 3);
    let notice = notice.filter(|_| left > 0).map(|n| {
        let cut: String = if n.chars().count() <= left {
            n.to_owned()
        } else {
            n.chars().take(left - 1).chain(['\u{2026}']).collect()
        };
        format!(" \u{b7} {cut}")
    });
    let tail = if segment.is_empty() {
        String::new()
    } else {
        format!(" \u{b7} {segment}")
    };
    head + &options + &notice.unwrap_or_default() + &tail
}

/// `text` cut to `max` characters, the last one `…` when it was cut.
fn cut_with_ellipsis(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_owned()
    } else {
        let kept = text.chars().take(max.saturating_sub(1));
        kept.chain(max.checked_sub(1).map(|_| '\u{2026}')).collect()
    }
}

/// Whether the worktree `path` recorded for task `id` is still where this
/// program puts one: beside the checkout that holds `cwd` (the folder the
/// board opened on), named for it and the task, with no `..`.
pub fn beside(cwd: &Path, id: TaskId, path: &Path) -> Result<(), Refusal> {
    let parent = path.parent().ok_or(Refusal::BadPath)?;
    let rel = cwd.strip_prefix(parent).ok();
    let dir = rel
        .and_then(|r| r.components().next())
        .ok_or(Refusal::BadPath)?;
    let dir = dir.as_os_str().to_string_lossy();
    let file = path.file_name().ok_or(Refusal::BadPath)?.to_string_lossy();
    // The board may be open in a worktree of the repo, not in the repo itself.
    let main = dir.rsplit_once("-task-").map_or(&*dir, |(repo, _)| repo);
    let named = |repo: &str| {
        let own = format!("{repo}-task-{}", id.0);
        file == own || file.starts_with(&format!("{own}-"))
    };
    let repo = [&*dir, main]
        .into_iter()
        .find(|r| named(r))
        .ok_or(Refusal::BadPath)?;
    validate(&parent.join(repo), "task/x", path, "main")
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

    #[test]
    fn a_worktree_is_beside_the_repo_the_board_opened_in_or_one_of_its_worktrees() {
        let own = |cwd, id, path| beside(Path::new(cwd), TaskId(id), Path::new(path)).is_ok();
        assert!(own("/w/app", 1, "/w/app-task-1-a"));
        assert!(own("/w/app/src", 1, "/w/app-task-1-a"));
        assert!(own("/w/app-task-2-b/src", 1, "/w/app-task-1-a"));
        assert!(!own("/w/app", 2, "/w/app-task-1-a"));
        assert!(!own("/w/app", 1, "/w/other"));
        assert!(!own("/w/app", 1, "/w/app-task-1-a/../x"));
        assert!(!own("/w/app", 1, "/w/app"));
        assert!(!own("/w/app", 1, "app-task-1-a"));
    }

    #[test]
    fn the_picker_line_is_a_window_that_keeps_the_choice_in_view() {
        let found = ["claude".to_owned()];
        for width in [24, 40, 80] {
            for at in 0..5 {
                let line = pick_line(TaskId(123), self::tests::at(at), &found, width, "");
                let name = ["chat", "claude", "codex", "gemini", "opencode"][at];
                assert!(line.contains(&format!("[{name}")), "{line}");
                assert!(line.chars().count() <= width.max(30), "{width}: {line}");
            }
        }
        assert!(pick_line(TaskId(1), at(2), &found, 80, "").contains("codex \u{2717}]"));
    }

    #[test]
    fn spawn_spec_cwd_worktree_args_empty_report_status() {
        let size = crate::core::pane::PaneSize { rows: 24, cols: 80 };
        let repo = PathBuf::from("/w/app");
        let spec = terminal_spec(
            "claude",
            repo.clone(),
            PathBuf::from("/w/app-task-1-a"),
            size,
        );
        assert_eq!(spec.program, PathBuf::from("claude"));
        let guard = AgentGuard {
            name: "claude",
            repo,
        };
        assert_eq!(spec.guard, Some(guard), "the runtime must vet it");
        assert!(spec.args.is_empty());
        assert_eq!(spec.cwd, PathBuf::from("/w/app-task-1-a"));
        assert!(spec.report_status);
        assert_eq!((spec.umask, spec.size), (None, size));
        let known = ["TERM", "COLORTERM", crate::core::nesting::ENV_VAR];
        assert!(spec.env.iter().all(|(k, _)| known.contains(&k.as_str())));
    }

    #[test]
    fn a_terminal_agent_ends_done_failed_or_cancelled() {
        assert_eq!(end_of(Some(0), false), End::Done);
        assert_eq!(end_of(Some(2), false), End::Failed);
        assert_eq!(end_of(None, false), End::Failed);
        assert_eq!(end_of(Some(0), true), End::Cancelled);
        assert_eq!(end_of(None, true), End::Cancelled);
    }

    pub(super) fn at(at: usize) -> Choice {
        Choice { at, kit: Kit::None }
    }

    #[test]
    fn the_picker_names_the_missing_protection_of_a_terminal_agent() {
        let found = ["claude".to_owned()];
        assert!(!pick_line(TaskId(1), at(0), &found, 80, "").contains("masked"));
        for width in [80, 60, 40] {
            let line = pick_line(TaskId(1), at(1), &found, width, "");
            assert!(line.contains("[claude]"), "{line}");
            assert!(
                line.contains("masked") || line.ends_with('\u{2026}'),
                "{line}"
            );
            assert!(line.chars().count() <= width, "{width}: {line}");
        }
        let line = pick_line(TaskId(12), at(2), &found, 80, "");
        assert!(line.contains(PICK_NOTICE), "{line}");
    }

    fn task_with(loadout: Option<serde_json::Value>) -> Task {
        let mut task = Task::new(TaskId(1), "a", 1).unwrap();
        task.loadout = loadout.map(|v| crate::core::ai::loadout::parse::decode(&v));
        task
    }

    fn inline() -> Task {
        task_with(Some(serde_json::json!({
            "families": ["read", "search"], "connectors": ["gsc"], "context": ["a.md", "b.md"]
        })))
    }

    // Spec (the picker's loadout choice): `saved` first, then `none`.
    #[test]
    fn p_cycles_none_saved_kits() {
        let first = Choice::first(true);
        assert_eq!(first.kit, Kit::Saved);
        assert_eq!(first.cycled(true).kit, Kit::None);
        assert_eq!(first.cycled(true).cycled(true).kit, Kit::Saved);
        let bare = Choice::first(false);
        assert_eq!((bare.kit, bare.cycled(false).kit), (Kit::None, Kit::None));
        // The row does not move.
        let row = Choice {
            at: 2,
            kit: Kit::Saved,
        };
        assert_eq!(row.cycled(true).at, 2);
    }

    #[test]
    fn segment_text_ro_connector_files() {
        let saved = Choice {
            at: 0,
            kit: Kit::Saved,
        };
        assert_eq!(
            pick_segment(Some(&inline()), saved),
            "p: saved \u{b7} read, search \u{b7} 1 connector \u{b7} 2 files"
        );
        let none = Choice {
            at: 0,
            kit: Kit::None,
        };
        assert_eq!(pick_segment(Some(&inline()), none), "p: none");
        assert_eq!(pick_segment(Some(&task_with(None)), none), "p: none");
        let named = task_with(Some(serde_json::json!("reviewer")));
        assert_eq!(
            pick_segment(Some(&named), saved),
            "p: saved \u{b7} reviewer"
        );
    }

    #[test]
    fn missing_or_unreadable_shows_x() {
        let bad = task_with(Some(serde_json::json!({"family": ["read"]})));
        let saved = Choice {
            at: 0,
            kit: Kit::Saved,
        };
        assert_eq!(pick_segment(Some(&bad), saved), "p: saved \u{2717}");
    }

    // Spec (terminal agents are not narrowed): the notice shows for a task
    // with a loadout, and not for one without.
    #[test]
    fn terminal_row_says_not_applied_only_with_a_loadout() {
        let row = Choice {
            at: 1,
            kit: Kit::Saved,
        };
        assert_eq!(
            pick_segment(Some(&inline()), row),
            crate::core::ai::loadout::view::NOT_APPLIED
        );
        let none = Choice {
            at: 1,
            kit: Kit::None,
        };
        assert_eq!(pick_segment(Some(&task_with(None)), none), "");
        // A task with a loadout says it even when `none` is chosen.
        assert_eq!(
            pick_segment(Some(&inline()), none),
            crate::core::ai::loadout::view::NOT_APPLIED
        );
    }

    // Spec: the segment is cut with an ellipsis and never dropped, and the
    // highlighted option stays.
    #[test]
    fn segment_cut_order_keeps_p() {
        let found = ["claude".to_owned()];
        let seg = pick_segment(
            Some(&inline()),
            Choice {
                at: 0,
                kit: Kit::Saved,
            },
        );
        let wide = pick_line(
            TaskId(1),
            Choice {
                at: 0,
                kit: Kit::Saved,
            },
            &found,
            120,
            &seg,
        );
        assert!(wide.ends_with(&seg), "{wide}");
        for width in [80, 60, 40, 30] {
            let line = pick_line(
                TaskId(1),
                Choice {
                    at: 0,
                    kit: Kit::Saved,
                },
                &found,
                width,
                &seg,
            );
            assert!(line.chars().count() <= width, "{width}: {line}");
            assert!(
                line.contains("[chat]") && line.contains("p:"),
                "{width}: {line}"
            );
        }
        let narrow = pick_line(
            TaskId(1),
            Choice {
                at: 0,
                kit: Kit::Saved,
            },
            &found,
            40,
            &seg,
        );
        assert!(narrow.ends_with('\u{2026}'), "{narrow}");
        // On a terminal row the notice survives, cut when it must be.
        let note = crate::core::ai::loadout::view::NOT_APPLIED;
        let row = Choice {
            at: 1,
            kit: Kit::None,
        };
        let line = pick_line(TaskId(1), row, &found, 80, note);
        assert!(line.contains("loadout not applied"), "{line}");
        assert!(line.chars().count() <= 80);
    }
}
