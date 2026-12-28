//! The pure core of the orchestrator: the run and worker state machines, the
//! orchestration tool calls and the read scope. No IO beyond the path checks
//! of `scope`; time comes in as explicit `Instant`s.

pub mod brief;
pub mod changes;
pub mod claims;
pub mod commands;
pub mod errors;
pub mod event;
pub mod evidence;
pub mod feature;
pub mod judge;
pub mod ledger;
pub mod limit;
pub mod overrides;
pub mod persist;
pub mod rdd;
pub mod receipt;
pub mod record;
pub mod review;
pub mod rounds;
pub mod run;
pub mod scope;
pub mod scrub;
pub mod steps;
pub mod textcall;
pub mod tools;
pub mod trail;
pub mod worker;

use super::config::Task;
use super::tools::registry::{Family, FamilySet};
use crate::core::layout::PaneId;

/// One orchestrated job.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct RunId(pub u64);

/// One worker of a run, numbered from 1.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct WorkerId(pub u32);

/// A worker of a run: the key of its tool session.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct WorkerKey {
    pub run: RunId,
    pub worker: WorkerId,
}

impl WorkerKey {
    #[cfg(test)]
    pub fn for_test(run: u64, worker: u32) -> Self {
        Self {
            run: RunId(run),
            worker: WorkerId(worker),
        }
    }
}

/// The owner of a tool session and of the approvals it waits on: a chat pane,
/// or one worker of a run (which belongs to the pane that started the run).
/// Two sessions never share a wait, a token or an ask.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum SessionKey {
    Pane(PaneId),
    Worker(PaneId, WorkerKey),
}

impl SessionKey {
    /// The chat pane the session belongs to.
    pub fn pane(self) -> PaneId {
        match self {
            Self::Pane(pane) | Self::Worker(pane, _) => pane,
        }
    }
}

impl From<PaneId> for SessionKey {
    fn from(pane: PaneId) -> Self {
        Self::Pane(pane)
    }
}

/// The tools a session is offered.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Toolset {
    /// `find_dir`, `list_dir` and `read_file`, the git reads (`git_status`,
    /// `git_diff`, `git_log`, #973), `git_branch_delete` (#979) and `git_add`
    /// and `git_commit` (#986): what every worker but a `code` one gets.
    ReadOnly,
    /// The read tools, the coding-tools write tools (S7): `create_dir`,
    /// `write_file`, `edit_file` and `propose_batch`, and `run_command` (W6).
    /// Writes are staged in the worker's own batch and reach the disk only
    /// through the user's review; a command runs only after that batch is
    /// applied, and asks the user every time. The menu caps Write and Exec.
    Code,
    /// The `simple` worker (W8a): the families of `Code` and `needs_specification`
    /// (W8c), for a direct, fully specified task. Kept apart from `Code` so a read-only goal can
    /// start it without Write instead of refusing it.
    Simple,
    /// The orchestration tools and the pane reads (`list_panes`,
    /// `read_pane`), for the orchestrator turn only.
    Orchestrator,
}

impl Toolset {
    /// The tool families this toolset is offered and may call. The single
    /// gate for both the list and the parse. No toolset gets `Pane`: only a
    /// chat pane may type into the user's session. The coordinator gets
    /// `PaneRead`, asked as in a chat (W11); a worker gets no pane tool.
    /// Every worker reads git (#973), may delete a merged local branch (#979)
    /// and may add and commit (#986, see [`Self::capped`]); only a `code` or
    /// `simple` worker may fetch (#973), and its ask is answered in the chat.
    /// The identity, the re-author and GitHub stay chat-only.
    pub fn families(self) -> FamilySet {
        let read = FamilySet::EMPTY.with(Family::Read);
        let worker = read
            .with(Family::Git)
            .with(Family::GitBranch)
            .with(Family::GitStage);
        match self {
            Self::ReadOnly => worker,
            Self::Code => worker
                .with(Family::Write)
                .with(Family::Exec)
                .with(Family::GitRemote),
            // `Clarify` has no toggle: the ceiling never takes it away.
            Self::Simple => worker
                .with(Family::Write)
                .with(Family::Exec)
                .with(Family::GitRemote)
                .with(Family::Clarify),
            Self::Orchestrator => read.with(Family::PaneRead).with(Family::Orchestra),
        }
    }

    /// [`Self::families`] under the menu's ceiling: Read (a task loadout may
    /// drop it; the menu always has it), Write, Exec and Git go
    /// when `menu` lacks them, the branch delete, add and commit go unless
    /// `menu` has both Git and Git write (#979, #986), and nothing else
    /// changes, so the result is never wider than the role's own set.
    pub fn capped(self, menu: FamilySet) -> FamilySet {
        let capped = [Family::Read, Family::Write, Family::Exec, Family::Git]
            .into_iter()
            .filter(|family| !menu.contains(*family))
            .fold(self.families(), FamilySet::without);
        if menu.contains(Family::Git) && menu.contains(Family::GitWrite) {
            capped
        } else {
            capped
                .without(Family::GitBranch)
                .without(Family::GitStage)
                .without(Family::GitRemote)
        }
    }

    /// The toolset of a worker kind: `Code` for a `code` worker, `Simple`
    /// for a `simple` one, read-only for every other kind.
    pub fn for_kind(task: Task) -> Self {
        match task {
            Task::Code => Self::Code,
            Task::Simple => Self::Simple,
            _ => Self::ReadOnly,
        }
    }
}

#[cfg(test)]
mod brief_extra_tests;
#[cfg(test)]
mod brief_spawn_tests;
#[cfg(test)]
mod brief_tests;
#[cfg(test)]
mod ceiling_exec_tests;
#[cfg(test)]
mod ceiling_tests;
#[cfg(test)]
mod claims_tests;
#[cfg(test)]
mod clarify_tests;
#[cfg(test)]
mod close_tests;
#[cfg(test)]
mod feature_tests;
#[cfg(test)]
mod gate_tests;
#[cfg(test)]
mod ledger_tests;
#[cfg(test)]
mod limit_run_tests;
#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod memory_tests;
#[cfg(test)]
mod persist_tests;
#[cfg(test)]
mod rdd_tests;
#[cfg(test)]
mod receipt_tests;
#[cfg(test)]
mod refusal_tests;
#[cfg(test)]
mod review_tests;
#[cfg(test)]
mod roles_tests;
#[cfg(test)]
mod rounds_tests;
#[cfg(test)]
mod share_tests;
#[cfg(test)]
mod simple_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod textcall_tests;
#[cfg(test)]
mod tools_tests;
