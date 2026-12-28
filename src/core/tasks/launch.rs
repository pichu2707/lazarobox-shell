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
    cut_with_ellipsis,
    merge::Found,
    result::ResultFacts,
    slug,
    stack::Stack,
};
use crate::core::{
    ai::{
        config::AgentKit,
        loadout::{
            LoadoutRef, Saved,
            context::ContextReport,
            parse::encode,
            view::{NOT_APPLIED, summary},
        },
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
    /// A worktree and branch for task `id`, from the repo of `cwd`: from the
    /// repo's base, or from `from`, the branch of a blocker.
    Add {
        seq: u64,
        cwd: String,
        id: TaskId,
        title: String,
        from: Option<Stack>,
    },
    /// Which of the terminal agents are on the PATH, for the board `seq`.
    Agents { seq: u64 },
    /// Whether the repo of `cwd` has no commit yet, asked before a worktree
    /// question. `token` tells this ask from an older one.
    Commits { seq: u64, token: u64, cwd: String },
    /// Makes an empty first commit in the repo of `cwd` when it has none, once
    /// the user said `y`.
    Prepare { seq: u64, cwd: String },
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
    /// Looks at the branch of a task, or merges the commit the user said `y`
    /// to, in the repo of `cwd`.
    Bring {
        seq: u64,
        cwd: String,
        ask: super::bring::Ask,
    },
    /// What these branches changed, read-only, in the repo of `cwd`.
    Facts {
        seq: u64,
        cwd: String,
        probes: Vec<Probe>,
    },
    /// The context files of a chat's loadout, read in `root`, the worktree or
    /// the `folder` itself of a board with no repository (and the task `note`,
    /// when the loadout asks for it).
    Context {
        pane: PaneId,
        id: TaskId,
        /// Tells this read from an older one for the same pane.
        token: u64,
        root: String,
        folder: bool,
        paths: Vec<String>,
        title: Option<String>,
        note: Option<String>,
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
    /// What [`TaskGitCmd::Bring`] found or did.
    Brought {
        seq: u64,
        id: TaskId,
        outcome: super::bring::Outcome,
    },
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
        /// The blocker the worktree was stacked on, when it was asked to be.
        stacked_on: Option<TaskId>,
    },
    Agents {
        seq: u64,
        found: Vec<String>,
    },
    Commits {
        seq: u64,
        token: u64,
        /// The repo has no commit: only when git said so, never on a doubt.
        unborn: bool,
    },
    /// What a `Prepare` did: the line that says it, or why it failed.
    Prepared {
        seq: u64,
        made: Result<String, String>,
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
    /// The context of a chat: the block for its input line, when there is
    /// one, and what became of each file. `None` when nothing could be read.
    Context {
        pane: PaneId,
        id: TaskId,
        token: u64,
        made: Option<(Option<String>, ContextReport)>,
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

/// The task an agent works for. A task number is only unique within one
/// repository, so it goes with the one whose tasks file holds it.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TaskKey {
    pub repo: PathBuf,
    pub id: TaskId,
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

/// The refusal of a task command in a folder with no git repository.
pub const NO_REPO: &str = "tasks: this folder has no git repo; tasks need one";
/// The refusal of a launch in a repository with no commit.
pub const NO_COMMITS: &str = "the repo has no commits yet; make a first commit";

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
    /// What nobody chose: the launch follows the file as it is read again, and
    /// refuses when it is not what the picker showed.
    Default,
    /// The loadout the task holds, chosen with `p`.
    Saved,
    /// No loadout, chosen with `p`: the full menu, whatever the task holds.
    NoneChosen,
    /// The kit of this name in `[[ai.agent_kits]]`, chosen with `p`. It is
    /// looked up by name when it is launched, never by its place.
    Named(KitName),
}

/// The name of a kit held by value, so that a [`Choice`] stays `Copy`: a name
/// is at most 24 ASCII bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct KitName {
    len: u8,
    bytes: [u8; 24],
}

impl KitName {
    /// `name`, when it is short enough to be a kit's.
    pub fn new(name: &str) -> Option<KitName> {
        let mut bytes = [0; 24];
        bytes
            .get_mut(..name.len())?
            .copy_from_slice(name.as_bytes());
        Some(KitName {
            len: u8::try_from(name.len()).ok()?,
            bytes,
        })
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }
}

/// What the picker has chosen: the row, the loadout and a fingerprint of the
/// loadout the picker showed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Choice {
    pub at: usize,
    pub kit: Kit,
    pub seen: u64,
}

/// A fingerprint of the loadout `task` holds, for telling whether it is still
/// the one the picker showed. Equal for equal loadouts, in this process only.
pub fn fingerprint(task: Option<&Task>) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    // A task that is not there hashes apart from one that holds no loadout.
    let shown = task.map(|t| t.loadout.as_ref().map(encode).map(|v| v.to_string()));
    shown.hash(&mut hasher);
    hasher.finish()
}

impl Choice {
    /// The picker as it opens: the chat, on the loadout of `task` as it is now.
    pub fn first(task: Option<&Task>) -> Choice {
        Choice {
            at: 0,
            kit: Kit::Default,
            seen: fingerprint(task),
        }
    }

    /// The choice after `p`, round a ring: the task's own loadout (when it
    /// holds one), none, then each of the `kits` of the config. A task with
    /// nothing saved and no kit has nothing to pick. A kit that is not there
    /// any more goes on to the start of the ring.
    pub fn cycled(self, has_saved: bool, kits: &[AgentKit]) -> Choice {
        let first = usize::from(has_saved);
        let len = first + 1 + kits.len();
        let at = match self.kit {
            Kit::Default | Kit::Saved => 0,
            Kit::NoneChosen => first,
            Kit::Named(n) => {
                let at = kits.iter().position(|k| k.name == n.as_str());
                at.map_or(len - 1, |at| first + 1 + at)
            }
        };
        let kit = match (at + 1) % len {
            _ if len == 1 => self.kit,
            0 if has_saved => Kit::Saved,
            0 => Kit::Default,
            n if n == first => Kit::NoneChosen,
            n => KitName::new(&kits[n - first - 1].name).map_or(self.kit, Kit::Named),
        };
        Choice { kit, ..self }
    }
}

/// The part of the picker line that tells the loadout: the full text and the
/// short marker that stays when the full one does not fit.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Segment {
    pub full: String,
    pub min: String,
}

/// The part of the picker line that tells the loadout: `p: saved · read, search`
/// while the chat is highlighted, the not-applied notice on a terminal agent
/// of a task with a loadout, nothing otherwise.
pub fn pick_segment(task: Option<&Task>, choice: Choice, kits: &[AgentKit]) -> Segment {
    let saved = task.and_then(|t| t.loadout.as_ref());
    let one = |full: String, min: &str| Segment {
        full,
        min: min.to_owned(),
    };
    if choice.at > 0 {
        return saved.map_or_else(Segment::default, |_| one(NOT_APPLIED.to_owned(), "n/a"));
    }
    match (choice.kit, saved) {
        (Kit::NoneChosen, _) => one("p: none (full menu)".to_owned(), "p:none"),
        (Kit::Named(n), _) => match kits.iter().find(|k| k.name == n.as_str()) {
            Some(kit) => one(
                format!("p: {} \u{b7} {}", kit.name, summary(&kit.loadout)),
                "p:kit",
            ),
            None => one("p: kit \u{2717}".to_owned(), "p:kit"),
        },
        // Nothing saved, nothing chosen: the plain menu, said shortly.
        (Kit::Default | Kit::Saved, None) => one("p: none".to_owned(), "p:none"),
        (_, Some(Saved::Ref(LoadoutRef::Inline(l)))) => {
            one(format!("p: saved \u{b7} {}", summary(l)), "p:saved")
        }
        (_, Some(Saved::Ref(LoadoutRef::Named(name)))) => {
            one(format!("p: saved \u{b7} {name}"), "p:saved")
        }
        (_, Some(Saved::Unreadable(_))) => one("p: saved \u{2717}".to_owned(), "p:saved"),
    }
}

/// The mark before the first external program shown in the picker.
const EXTERNAL: &str = "external: ";

/// The fewest characters of the not-masked notice kept when the line is tight.
const NOTICE_START: usize = 7;

/// The fewest columns of a cut loadout segment: `p: saved …` and `p: none …`
/// still differ at this size.
const SEGMENT_CUT_MIN: usize = 12;

/// The picker line of task `id` in `width` columns: the chat, then each
/// terminal agent, the highlighted one in brackets, the ones not on the PATH
/// marked. The options shown are a window around the highlighted one, with
/// `…` on each side that is cut.
pub fn pick_line(
    id: TaskId,
    choice: Choice,
    found: &[String],
    width: usize,
    segment: &Segment,
) -> String {
    let at = choice.at;
    let names = ["lazarobox chat"].into_iter().chain(TERMINAL_AGENTS);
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
    let shown =
        items[at.min(items.len() - 1)].chars().count() + if at > 0 { EXTERNAL.len() } else { 0 };
    let cut_marks = 2 * usize::from(at > 0) + 2 * usize::from(at + 1 < items.len());
    // The long head gives way to `#1: ` when the picked option, the marker
    // and the start of the notice would not fit with it.
    let must = shown
        + cut_marks
        + if segment.min.is_empty() {
            0
        } else {
            segment.min.chars().count() + 3
        }
        + if at > 0 { NOTICE_START + 3 } else { 0 };
    let long = format!("agent for #{}: ", id.0);
    let head = if long.chars().count() + must <= width {
        long
    } else {
        format!("#{}: ", id.0)
    };
    let room = width.saturating_sub(head.chars().count());
    // The loadout segment comes last and gives way to nothing but the picked
    // option: the full text is cut with `…` while enough of it stays to tell
    // `saved` from `none`, and the short marker stays after that. On a
    // terminal row the start of the notice stays too.
    let notice_min = if at > 0 { NOTICE_START + 3 } else { 0 };
    let seg_room = room.saturating_sub(shown + 3 + cut_marks + notice_min);
    let segment = if segment.full.chars().count() <= seg_room {
        segment.full.clone()
    } else if seg_room >= SEGMENT_CUT_MIN {
        cut_with_ellipsis(&segment.full, seg_room)
    } else {
        segment.min.clone()
    };
    let room = match segment.is_empty() {
        true => room,
        false => room.saturating_sub(segment.chars().count() + 3),
    };
    let text = |lo: usize, hi: usize, marks: bool| {
        let left = if marks && lo > 0 { "\u{2026} " } else { "" };
        let right = if marks && hi + 1 < items.len() {
            " \u{2026}"
        } else {
            ""
        };
        let first = lo.max(1);
        let parts: Vec<String> = (lo..=hi)
            .map(|n| match n == first {
                true => format!("{EXTERNAL}{}", items[n]),
                false => items[n].clone(),
            })
            .collect();
        format!("{left}{}{right}", parts.join(" \u{b7} "))
    };
    let notice = (at > 0).then_some(PICK_NOTICE);
    let reserve = notice.map_or(0, |n| n.chars().count() + 3);
    let fits = |lo, hi| text(lo, hi, true).chars().count() + reserve <= room;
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
    // The `…` marks go before the picked option does.
    let options = match text(lo, hi, true) {
        o if o.chars().count() <= room => o,
        _ => text(lo, hi, false),
    };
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
    use crate::core::ai::loadout::Loadout;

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
            for at_row in 0..5 {
                let line = pick_line(TaskId(123), at(at_row), &found, width, &Segment::default());
                let name = ["lazarobox chat", "claude", "codex", "gemini", "opencode"][at_row];
                assert!(line.contains(&format!("[{name}")), "{line}");
                assert!(line.chars().count() <= width.max(30), "{width}: {line}");
            }
        }
        assert!(
            pick_line(TaskId(1), at(2), &found, 80, &Segment::default())
                .contains("codex \u{2717}]")
        );
    }

    // Spec (agent-launch, picker names): the chat is `lazarobox chat` and
    // `external:` comes once, before the first external program shown.
    #[test]
    fn the_picker_names_the_chat_and_marks_the_external_programs() {
        let found = ["claude".to_owned(), "codex".to_owned()];
        let seg = Segment::default();
        let first = pick_line(TaskId(1), at(0), &found, 120, &seg);
        assert!(
            first.contains("[lazarobox chat] \u{b7} external: claude \u{b7} codex"),
            "{first}"
        );
        let second = pick_line(TaskId(1), at(1), &found, 120, &seg);
        assert!(second.contains("external: [claude]"), "{second}");
        // The window starts at a later program: the mark is before the first shown.
        let late = pick_line(TaskId(1), at(3), &found, 60, &seg);
        assert!(
            late.contains("\u{2026} external: [gemini \u{2717}]"),
            "{late}"
        );
        for line in [first, second, late] {
            assert_eq!(line.matches("external:").count(), 1, "{line}");
        }
    }

    // Spec (agent-launch, picker names): from 34 columns the picked row, its
    // group and the marker are whole; from 40 the notice starts.
    #[test]
    fn the_picked_row_and_its_group_are_whole_at_every_width() {
        let found = ["claude".to_owned(), "codex".to_owned()];
        let names = ["lazarobox chat", "claude", "codex", "gemini", "opencode"];
        for task in [task_with(None), inline()] {
            for id in [1, 123] {
                for (row, name) in names.iter().enumerate() {
                    for width in 24..=120 {
                        let choice = ch(row, Kit::Default);
                        let seg = pick_segment(Some(&task), choice, &[]);
                        let line = pick_line(TaskId(id), choice, &found, width, &seg);
                        let ctx = format!("#{id} row {row} {width}: {line}");
                        assert!(line.chars().count() <= width.max(46), "{ctx}");
                        if width < 34 {
                            continue;
                        }
                        assert!(line.chars().count() <= width, "{ctx}");
                        let missing = row > 0 && !found.iter().any(|f| f == name);
                        let mark = if missing { " \u{2717}" } else { "" };
                        let whole = format!("[{name}{mark}]");
                        assert!(line.contains(&whole), "{ctx}");
                        if row > 0 {
                            assert!(line.contains("external: "), "{ctx}");
                            assert_eq!(line.matches("external:").count(), 1, "{ctx}");
                            let room_after = width.saturating_sub(line.chars().count());
                            let has_loadout = task.loadout.is_some();
                            if width >= 40 && (!has_loadout || width >= 48) {
                                assert!(line.contains("not ma"), "{ctx} ({room_after})");
                            }
                        }
                        if row == 0 {
                            assert!(line.contains("p:"), "{ctx}");
                        } else if task.loadout.is_some() {
                            assert!(line.contains("n/a") || line.contains("loadout"), "{ctx}");
                        }
                    }
                }
            }
        }
    }

    // Spec (agent-launch, picker names): the head is `#1: ` only when the
    // long one does not fit.
    #[test]
    fn the_head_is_short_only_when_the_long_one_does_not_fit() {
        let found = ["claude".to_owned()];
        let saved = ch(0, Kit::Saved);
        let seg = pick_segment(Some(&inline()), saved, &[]);
        let mut long_from = None;
        for width in 34..=120 {
            let line = pick_line(TaskId(1), saved, &found, width, &seg);
            let long = line.starts_with("agent for #1: ");
            assert!(long || line.starts_with("#1: "), "{width}: {line}");
            assert!(long || long_from.is_none(), "{width}: {line}");
            if long && long_from.is_none() {
                long_from = Some(width);
            }
        }
        assert!(
            long_from.is_some_and(|w| w > 40 && w <= 80),
            "{long_from:?}"
        );
        let line = pick_line(TaskId(123), saved, &found, 40, &seg);
        assert!(line.starts_with("#123: [lazarobox chat]"), "{line}");
        assert!(line.contains("p: s"), "{line}");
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
        ch(at, Kit::Default)
    }

    pub(super) fn ch(at: usize, kit: Kit) -> Choice {
        Choice { at, kit, seen: 0 }
    }

    #[test]
    fn the_picker_names_the_missing_protection_of_a_terminal_agent() {
        let found = ["claude".to_owned()];
        assert!(!pick_line(TaskId(1), at(0), &found, 80, &Segment::default()).contains("masked"));
        for width in [80, 60, 40] {
            let line = pick_line(TaskId(1), at(1), &found, width, &Segment::default());
            assert!(line.contains("[claude]"), "{line}");
            assert!(
                line.contains("masked") || line.ends_with('\u{2026}'),
                "{line}"
            );
            assert!(line.chars().count() <= width, "{width}: {line}");
        }
        let line = pick_line(TaskId(12), at(2), &found, 80, &Segment::default());
        // `external:` takes room: the notice may be cut, its start stays.
        assert!(line.contains("not masked or approved"), "{line}");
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

    // Spec (the picker's loadout choice): the picker opens on what the file
    // holds; `p` goes to none, then back to saved.
    #[test]
    fn p_cycles_none_saved_kits() {
        let task = inline();
        let first = Choice::first(Some(&task));
        assert_eq!(first.kit, Kit::Default);
        let none = first.cycled(true, &[]);
        assert_eq!(none.kit, Kit::NoneChosen);
        let saved = none.cycled(true, &[]);
        assert_eq!(saved.kit, Kit::Saved);
        assert_eq!(saved.cycled(true, &[]).kit, Kit::NoneChosen);
        // A task with nothing saved has nothing to pick: only an explicit
        // choice skips a loadout.
        let bare = Choice::first(None);
        assert_eq!(
            (bare.kit, bare.cycled(false, &[]).kit),
            (Kit::Default, Kit::Default)
        );
        // The row does not move.
        assert_eq!(ch(2, Kit::Saved).cycled(true, &[]).at, 2);
    }

    fn kits(names: &[&str]) -> Vec<AgentKit> {
        let make = |name: &&str| AgentKit {
            name: (*name).to_owned(),
            loadout: Loadout {
                families: crate::core::ai::loadout::family("read"),
                ..Loadout::default()
            },
        };
        names.iter().map(make).collect()
    }

    fn named(name: &str) -> Kit {
        Kit::Named(KitName::new(name).unwrap())
    }

    fn walk(mut choice: Choice, has_saved: bool, kits: &[AgentKit], steps: usize) -> Vec<Kit> {
        let mut seen = Vec::new();
        for _ in 0..steps {
            choice = choice.cycled(has_saved, kits);
            seen.push(choice.kit);
        }
        seen
    }

    // Spec (P6): `p` goes through none, the task's own loadout and then each
    // kit of the config, in file order, and round again.
    #[test]
    fn p_walks_the_kits_of_the_config() {
        let all = kits(&["reviewer", "writer"]);
        let ring = walk(Choice::first(Some(&inline())), true, &all, 5);
        assert_eq!(
            ring,
            [
                Kit::NoneChosen,
                named("reviewer"),
                named("writer"),
                Kit::Saved,
                Kit::NoneChosen
            ]
        );
        // A task with nothing saved has its plain menu, then the kits.
        let ring = walk(Choice::first(None), false, &all, 4);
        assert_eq!(
            ring,
            [
                named("reviewer"),
                named("writer"),
                Kit::Default,
                named("reviewer")
            ]
        );
        // The row stays.
        assert_eq!(ch(2, Kit::Default).cycled(false, &all).at, 2);
    }

    // The place in the ring comes from the name: the same kit after a reorder
    // goes on to the neighbour it has now.
    #[test]
    fn the_ring_follows_the_name_not_the_place() {
        let reversed = kits(&["writer", "reviewer"]);
        let at = ch(0, named("reviewer"));
        assert_eq!(at.cycled(true, &reversed).kit, Kit::Saved);
        assert_eq!(
            ch(0, named("writer")).cycled(true, &reversed).kit,
            named("reviewer")
        );
    }

    #[test]
    fn a_kit_that_is_gone_goes_back_to_the_start_of_the_ring() {
        let all = kits(&["a", "b"]);
        assert_eq!(ch(0, named("gone")).cycled(true, &all).kit, Kit::Saved);
        assert_eq!(ch(0, named("gone")).cycled(false, &all).kit, Kit::Default);
    }

    #[test]
    fn a_kit_name_is_held_whole_or_not_at_all() {
        let longest = "a".repeat(24);
        assert_eq!(KitName::new(&longest).unwrap().as_str(), longest);
        assert_eq!(KitName::new("reviewer").unwrap().as_str(), "reviewer");
        assert!(KitName::new(&"a".repeat(25)).is_none());
    }

    #[test]
    fn the_segment_of_a_kit_names_it_and_its_caps() {
        let all = kits(&["reviewer", "other"]);
        let seg = pick_segment(Some(&task_with(None)), ch(0, named("reviewer")), &all);
        assert_eq!(seg.full, "p: reviewer \u{b7} read");
        assert_eq!(seg.min, "p:kit");
        let seg = pick_segment(Some(&inline()), ch(0, named("other")), &all);
        assert_eq!(seg.full, "p: other \u{b7} read");
        // A kit that is not there says so, and shows a cross.
        let seg = pick_segment(Some(&inline()), ch(0, named("gone")), &all);
        assert_eq!(seg.full, "p: kit \u{2717}");
        // A terminal row is not narrowed whatever was picked.
        let seg = pick_segment(Some(&inline()), ch(1, named("reviewer")), &all);
        assert_eq!(seg.full, NOT_APPLIED);
    }

    // Review W2: the fingerprint tells a changed loadout from the same one.
    #[test]
    fn the_fingerprint_follows_the_loadout() {
        let (a, b) = (inline(), inline());
        assert_eq!(fingerprint(Some(&a)), fingerprint(Some(&b)));
        let other = task_with(Some(serde_json::json!({"families": ["read"]})));
        let named = task_with(Some(serde_json::json!("reviewer")));
        let bad = task_with(Some(serde_json::json!({"family": []})));
        let none = task_with(None);
        let all = [&a, &other, &named, &bad, &none];
        for (n, x) in all.iter().enumerate() {
            for (m, y) in all.iter().enumerate() {
                assert_eq!(
                    fingerprint(Some(x)) == fingerprint(Some(y)),
                    n == m,
                    "{n} {m}"
                );
            }
        }
        assert_eq!(Choice::first(Some(&a)).seen, fingerprint(Some(&a)));
        // A task that is not there is not a task with no loadout.
        assert_ne!(fingerprint(None), fingerprint(Some(&none)));
    }

    #[test]
    fn segment_text_ro_connector_files() {
        let saved = ch(0, Kit::Saved);
        let seg = pick_segment(Some(&inline()), saved, &[]);
        assert_eq!(
            seg.full,
            "p: saved \u{b7} read, search \u{b7} 1 connector \u{b7} 2 files"
        );
        assert_eq!(seg.min, "p:saved");
        let none = pick_segment(Some(&inline()), ch(0, Kit::NoneChosen), &[]);
        assert_eq!(none.full, "p: none (full menu)");
        assert_eq!(none.min, "p:none");
        let bare = pick_segment(Some(&task_with(None)), ch(0, Kit::Default), &[]);
        assert_eq!(bare.full, "p: none");
        let named = task_with(Some(serde_json::json!("reviewer")));
        assert_eq!(
            pick_segment(Some(&named), saved, &[]).full,
            "p: saved \u{b7} reviewer"
        );
        // Opening the picker on a task with a loadout shows it.
        let opened = pick_segment(Some(&inline()), ch(0, Kit::Default), &[]);
        assert!(opened.full.starts_with("p: saved"), "{opened:?}");
    }

    #[test]
    fn missing_or_unreadable_shows_x() {
        let bad = task_with(Some(serde_json::json!({"family": ["read"]})));
        let seg = pick_segment(Some(&bad), ch(0, Kit::Saved), &[]);
        assert_eq!(seg.full, "p: saved \u{2717}");
        assert_eq!(seg.min, "p:saved");
    }

    // Spec (terminal agents are not narrowed): the notice shows for a task
    // with a loadout, and not for one without.
    #[test]
    fn terminal_row_says_not_applied_only_with_a_loadout() {
        let seg = pick_segment(Some(&inline()), ch(1, Kit::Default), &[]);
        assert_eq!(seg.full, crate::core::ai::loadout::view::NOT_APPLIED);
        assert_eq!(seg.min, "n/a");
        let none = pick_segment(Some(&task_with(None)), ch(1, Kit::Default), &[]);
        assert_eq!(none, Segment::default());
        // A task with a loadout says it even when `none` is chosen.
        let chosen = pick_segment(Some(&inline()), ch(1, Kit::NoneChosen), &[]);
        assert_eq!(chosen.full, crate::core::ai::loadout::view::NOT_APPLIED);
    }

    // Spec: the segment is cut with an ellipsis and never dropped, and the
    // highlighted option stays.
    #[test]
    fn segment_cut_order_keeps_p() {
        let found = ["claude".to_owned()];
        let saved = ch(0, Kit::Saved);
        let seg = pick_segment(Some(&inline()), saved, &[]);
        let wide = pick_line(TaskId(1), saved, &found, 120, &seg);
        assert!(wide.ends_with(&seg.full), "{wide}");
        for width in [80, 60, 40, 30] {
            let line = pick_line(TaskId(1), saved, &found, width, &seg);
            // The picked option and the marker stay even where they do not fit.
            assert!(line.chars().count() <= width.max(32), "{width}: {line}");
            assert!(
                line.contains("[lazarobox chat]") && line.contains("p:"),
                "{width}: {line}"
            );
        }
        let narrow = pick_line(TaskId(1), saved, &found, 40, &seg);
        assert!(narrow.ends_with('\u{2026}'), "{narrow}");
        // On a terminal row the notice survives, cut when it must be.
        let row = ch(1, Kit::Default);
        let seg = pick_segment(Some(&inline()), row, &[]);
        let line = pick_line(TaskId(1), row, &found, 80, &seg);
        assert!(line.contains("loadout not applied"), "{line}");
        assert!(line.chars().count() <= 80);
    }

    // Review W5: at every width the chat row keeps a marker that tells saved
    // from none, and nothing panics.
    #[test]
    fn the_marker_stays_distinct_at_every_width() {
        let found = ["claude".to_owned(), "codex".to_owned()];
        let tasks = [inline(), task_with(None)];
        for task in &tasks {
            for kit in [Kit::Default, Kit::Saved, Kit::NoneChosen] {
                for width in 10..=80 {
                    let choice = ch(0, kit);
                    let seg = pick_segment(Some(task), choice, &[]);
                    let line = pick_line(TaskId(123), choice, &found, width, &seg);
                    let saved_shown = line.contains("p:saved") || line.contains("p: saved");
                    let none_shown = line.contains("p:none") || line.contains("p: none");
                    let wants_saved = task.loadout.is_some() && kit != Kit::NoneChosen;
                    assert_eq!(saved_shown, wants_saved, "{width} {kit:?}: {line}");
                    assert_eq!(none_shown, !wants_saved, "{width} {kit:?}: {line}");
                    assert!(line.contains("[lazarobox chat]"), "{width}: {line}");
                    assert!(line.chars().count() <= width.max(34), "{width}: {line}");
                }
            }
        }
    }

    // Review W5: a terminal row of a task with a loadout keeps `n/a` or the
    // notice, never nothing.
    #[test]
    fn the_terminal_marker_never_vanishes() {
        let found = ["claude".to_owned()];
        let task = inline();
        for at_row in 1..5 {
            for width in 10..=80 {
                let choice = ch(at_row, Kit::Default);
                let seg = pick_segment(Some(&task), choice, &[]);
                let line = pick_line(TaskId(123), choice, &found, width, &seg);
                assert!(
                    line.contains("n/a") || line.contains("loadout"),
                    "{at_row} {width}: {line}"
                );
                assert!(line.chars().count() <= width.max(46), "{width}: {line}");
            }
        }
    }
}
