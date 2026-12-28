//! The menu ceiling of a worker's toolset (agent-orchestrator, "Menu ceiling
//! for worker toolsets [W2]"): what the AI menu allows caps what a spawn is
//! offered, and never widens it.

use std::time::{Duration, Instant};

use super::ledger::{Judgement, Verdict};
use super::run::{Refusal, Roster, Run, RunState, UserChoice, WorkerEvent};
use super::steps::{Grant, Mark, Step, WRITE_OFF};
use super::worker::{ErrorClass, WorkerStatus};
use super::{RunId, Toolset, WorkerId};
use crate::core::ai::chat::engine::Availability;
use crate::core::ai::config::Task;
use crate::core::ai::tools::registry::{Family, FamilySet};
use crate::core::ai::tools::registry_with;

const EVERY_FAMILY: [Family; 12] = [
    Family::Read,
    Family::Search,
    Family::Write,
    Family::Exec,
    Family::Git,
    Family::GitWrite,
    Family::GitBranch,
    Family::GitStage,
    Family::Pane,
    Family::PaneRead,
    Family::Orchestra,
    Family::Github,
];

const EVERY_TOOLSET: [Toolset; 3] = [Toolset::ReadOnly, Toolset::Code, Toolset::Orchestrator];

/// The menus the ceiling can take: Write and Exec each on or off, with the
/// rest of the families on.
fn menus() -> Vec<FamilySet> {
    let rest = FamilySet::ALL;
    let mut out = Vec::new();
    for write in [false, true] {
        for exec in [false, true] {
            let mut menu = rest;
            if !write {
                menu = menu.without(Family::Write);
            }
            if !exec {
                menu = menu.without(Family::Exec);
            }
            out.push(menu);
        }
    }
    out
}

fn ready() -> Availability {
    Availability::Ready {
        engine: "ollama".to_owned(),
        model: Some("qwen".to_owned()),
    }
}

fn full_roster() -> Roster {
    Roster::new(
        Task::SET_ALL
            .into_iter()
            .map(|task| (task, ready()))
            .collect(),
    )
}

fn write_off() -> FamilySet {
    FamilySet::ALL.without(Family::Write)
}

fn run_with(menu: FamilySet) -> Run {
    let mut run = Run::new(RunId(1), full_roster(), Duration::from_secs(600)).with_ceiling(menu);
    run.close_steps_for_tests();
    run
}

// Spec (agent-orchestrator, "The menu never widens [W2, auto]"): whatever the
// menu holds, the capped set is a subset of the role's own set.
#[test]
fn the_cap_never_widens_a_toolset() {
    for toolset in EVERY_TOOLSET {
        for menu in menus() {
            let capped = toolset.capped(menu);
            for family in EVERY_FAMILY {
                assert!(
                    !capped.contains(family) || toolset.families().contains(family),
                    "{toolset:?} {family:?}"
                );
            }
        }
    }
}

// Spec ("Ceiling limits a writer"): Write, Exec and Git go when the menu
// lacks them (#973), the branch delete goes unless the menu has Git and Git
// write (#979), and nothing else goes.
#[test]
fn the_cap_removes_write_exec_and_git_and_nothing_else() {
    for toolset in EVERY_TOOLSET {
        for menu in menus()
            .into_iter()
            .flat_map(|menu| [menu, menu.without(Family::Git)])
        {
            let capped = toolset.capped(menu);
            // #979, #986: the branch delete, add and commit need both git rows.
            let branch = menu.contains(Family::Git) && menu.contains(Family::GitWrite);
            for family in EVERY_FAMILY {
                let held = toolset.families().contains(family);
                let gone = (matches!(family, Family::Write | Family::Exec | Family::Git)
                    && !menu.contains(family))
                    || (matches!(family, Family::GitBranch | Family::GitStage) && !branch);
                assert_eq!(
                    capped.contains(family),
                    held && !gone,
                    "{toolset:?} {family:?}"
                );
            }
        }
    }
}

// Spec ("Role toolsets [auto]"): with every family on, a role gets exactly
// its own set, so the read-only kinds and the coordinator never change.
#[test]
fn a_full_menu_leaves_every_toolset_as_it_was() {
    for toolset in EVERY_TOOLSET {
        assert_eq!(toolset.capped(FamilySet::ALL), toolset.families());
    }
    let read_only = Toolset::ReadOnly.families();
    for menu in menus() {
        assert_eq!(Toolset::ReadOnly.capped(menu), read_only);
        assert_eq!(
            Toolset::Orchestrator.capped(menu),
            Toolset::Orchestrator.families()
        );
    }
}

fn tool_names(set: FamilySet) -> Vec<String> {
    registry_with(&[], set)
        .into_iter()
        .map(|tool| tool.name)
        .collect()
}

// #973 (S1): every worker kind gets git_status, git_diff and git_log only
// when the menu's Git switch is on, and never git write or GitHub, whatever
// the menu holds. The coordinator gets no git tool.
#[test]
fn a_worker_reads_git_only_under_the_git_switch_and_never_writes_it() {
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Simple] {
        let on = toolset.capped(FamilySet::ALL);
        assert!(on.contains(Family::Git), "{toolset:?}");
        assert!(!on.contains(Family::GitWrite), "{toolset:?}");
        assert!(!on.contains(Family::Github), "{toolset:?}");
        let names = tool_names(on);
        for tool in ["git_status", "git_diff", "git_log"] {
            assert!(names.contains(&tool.to_owned()), "{toolset:?} {tool}");
        }
        for tool in ["gh_issue_list", "gh_pr_view"] {
            assert!(!names.contains(&tool.to_owned()), "{toolset:?} {tool}");
        }
        let off = toolset.capped(FamilySet::ALL.without(Family::Git));
        assert!(!off.contains(Family::Git), "{toolset:?}");
        assert!(!tool_names(off).contains(&"git_status".to_owned()));
    }
    assert!(
        !Toolset::Orchestrator
            .capped(FamilySet::ALL)
            .contains(Family::Git)
    );
}

// #979: a worker may delete a merged local branch only when the menu has both
// the Git and the Git write rows on, and it gets no other git write with it.
#[test]
fn a_worker_deletes_branches_only_under_both_git_rows_and_nothing_else_writes() {
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Simple] {
        let on = toolset.capped(FamilySet::ALL);
        assert!(on.contains(Family::GitBranch), "{toolset:?}");
        assert!(!on.contains(Family::GitWrite), "{toolset:?}");
        let names = tool_names(on);
        assert!(
            names.contains(&"git_branch_delete".to_owned()),
            "{toolset:?}"
        );
        for tool in ["git_identity_set", "git_commit_reauthor"] {
            assert!(!names.contains(&tool.to_owned()), "{toolset:?} {tool}");
        }
        for menu in [
            FamilySet::ALL.without(Family::GitWrite),
            FamilySet::ALL.without(Family::Git),
            FamilySet::ALL
                .without(Family::Git)
                .without(Family::GitWrite),
        ] {
            let off = toolset.capped(menu);
            assert!(!off.contains(Family::GitBranch), "{toolset:?}");
            assert!(!tool_names(off).contains(&"git_branch_delete".to_owned()));
        }
    }
    let coordinator = Toolset::Orchestrator.capped(FamilySet::ALL);
    assert!(!coordinator.contains(Family::GitBranch));
}

// #986: a worker may add and commit only under both git rows, with nothing
// else that writes git (no identity, no re-author, no GitHub), and the
// coordinator never.
#[test]
fn a_worker_stages_and_commits_only_under_both_git_rows() {
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Simple] {
        let on = toolset.capped(FamilySet::ALL);
        assert!(on.contains(Family::GitStage), "{toolset:?}");
        assert!(!on.contains(Family::GitWrite), "{toolset:?}");
        let names = tool_names(on);
        for tool in ["git_add", "git_commit"] {
            assert!(names.contains(&tool.to_owned()), "{toolset:?} {tool}");
        }
        for tool in ["git_identity_set", "git_commit_reauthor", "gh_issue_list"] {
            assert!(!names.contains(&tool.to_owned()), "{toolset:?} {tool}");
        }
        for menu in [
            FamilySet::ALL.without(Family::GitWrite),
            FamilySet::ALL.without(Family::Git),
        ] {
            let off = toolset.capped(menu);
            assert!(!off.contains(Family::GitStage), "{toolset:?}");
            let names = tool_names(off);
            for tool in ["git_add", "git_commit"] {
                assert!(!names.contains(&tool.to_owned()), "{toolset:?} {tool}");
            }
        }
    }
    assert!(
        !Toolset::Orchestrator
            .capped(FamilySet::ALL)
            .contains(Family::GitStage)
    );
}

// #973 (S1): a spawned worker carries Git under the switch, and a read-only
// one still keys no batch: its reads never turn into a stage view.
#[test]
fn a_spawned_worker_gets_git_only_under_the_switch_and_keys_no_batch() {
    let now = Instant::now();
    let mut on = run_with(FamilySet::ALL);
    let review = on.spawn(now, Task::Review, "look").unwrap();
    let spec = on.spec(review).unwrap();
    assert!(spec.families.contains(Family::Git));
    assert!(!spec.keys_a_batch());
    let mut off = run_with(FamilySet::ALL.without(Family::Git));
    let review = off.spawn(now, Task::Review, "look").unwrap();
    assert!(!off.spec(review).unwrap().families.contains(Family::Git));
}

// D25: a spec writes when its own set holds Write, not when its kind is `code`.
#[test]
fn a_spec_carries_the_families_it_was_capped_to() {
    let mut run = run_with(FamilySet::ALL);
    let now = Instant::now();
    let code = run.spawn(now, Task::Code, "write").unwrap();
    let review = run.spawn(now, Task::Review, "look").unwrap();
    let (code, review) = (run.spec(code).unwrap(), run.spec(review).unwrap());
    assert_eq!(code.families, Toolset::Code.families());
    assert!(code.writes());
    assert_eq!(review.families, Toolset::ReadOnly.families());
    assert!(!review.writes());
}

// Spec ("Code worker refused with Write off", "A refusal before a worker does
// not pause the run [W2, auto]").
#[test]
fn a_code_spawn_with_write_off_makes_no_worker_and_does_not_pause_the_run() {
    let mut run = run_with(FamilySet::ALL.without(Family::Write));
    let now = Instant::now();
    assert_eq!(run.spawn(now, Task::Code, "write"), Err(Refusal::WriteOff));
    assert_eq!(run.worker_count(), 0);
    assert_eq!(run.state(), &super::run::RunState::Open);
    // The next spawn behaves as if nothing happened.
    let id = run.spawn(now, Task::Review, "look").unwrap();
    assert_eq!(run.status(id), Some(WorkerStatus::Running));
    assert!(!run.spec(id).unwrap().writes());
}

// A toggle change applies from the next spawn; a started worker keeps its spec.
#[test]
fn a_new_ceiling_applies_to_the_next_spawn_only() {
    let mut run = run_with(FamilySet::ALL);
    let now = Instant::now();
    let first = run.spawn(now, Task::Code, "one").unwrap();
    run.set_ceiling(FamilySet::ALL.without(Family::Write));
    assert!(run.spec(first).unwrap().writes());
    assert_eq!(run.spawn(now, Task::Code, "two"), Err(Refusal::WriteOff));
    run.set_ceiling(FamilySet::ALL);
    let third = run.spawn(now, Task::Code, "three").unwrap();
    assert!(run.spec(third).unwrap().writes());
}

// A read-only goal says so before the menu is blamed: turning Write on would
// not help.
#[test]
fn a_read_only_goal_is_refused_as_read_only_even_with_write_off() {
    let mut run = run_with(FamilySet::ALL.without(Family::Write));
    run.handoff_step(
        Step::Authorize,
        Mark::Grant(Grant::ReadOnly),
        Judgement {
            verdict: Verdict::OnCourse,
            reason: "fits".to_owned(),
            done: "explain".to_owned(),
            left: String::new(),
            decisions: String::new(),
        },
    )
    .expect("authorized");
    assert_eq!(
        run.spawn(Instant::now(), Task::Code, "x"),
        Err(Refusal::ReadOnly)
    );
}

#[test]
fn the_refusal_text_names_the_toggle_and_says_no_worker_started() {
    assert!(WRITE_OFF.contains("Write"), "{WRITE_OFF}");
    assert!(WRITE_OFF.contains("not started"), "{WRITE_OFF}");
    assert!(WRITE_OFF.contains("/write"), "{WRITE_OFF}");
    assert!(WRITE_OFF.contains("this chat"), "{WRITE_OFF}");
    assert!(WRITE_OFF.is_ascii());
}

// A `simple` worker with files to write is refused by the same text, so it
// must not call it a `code` worker.
#[test]
fn the_refusal_text_fits_a_simple_worker_that_writes_files() {
    assert!(
        WRITE_OFF.contains("a worker that writes files"),
        "{WRITE_OFF}"
    );
    assert!(!WRITE_OFF.contains("code worker"), "{WRITE_OFF}");
}

fn failed() -> WorkerEvent {
    WorkerEvent::Failed {
        class: ErrorClass::Other,
        text: "x".to_owned(),
    }
}

/// Fails the running worker `id` and checks it, and any queued sibling named
/// in `also`, ended refused with the Write-off text: never read-only.
fn assert_refused_for_write(run: &Run, ids: &[WorkerId]) {
    for id in ids {
        assert_eq!(run.status(*id), Some(WorkerStatus::Refused), "{id:?}");
        let error = run.result(*id).and_then(|r| r.error.as_ref());
        assert!(
            error.is_some_and(|(_, text)| text.contains(WRITE_OFF)),
            "{id:?} {error:?}"
        );
    }
}

// A worker re-resolved after the menu lost Write must not run read-only
// without a word: relaunch.
#[test]
fn a_relaunched_code_worker_is_refused_when_write_went_off() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let id = run.spawn(now, Task::Code, "write").unwrap();
    run.on_event(now, id, failed());
    run.set_ceiling(write_off());
    run.decide(now, UserChoice::Relaunch(full_roster()))
        .unwrap();
    assert_refused_for_write(&run, &[id]);
}

// ... and the workers queued behind it, re-resolved with it.
#[test]
fn queued_code_workers_are_refused_with_it_when_write_went_off() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let first = run.spawn(now, Task::Code, "one").unwrap();
    let second = run.spawn(now, Task::Code, "two").unwrap();
    assert_eq!(run.status(second), Some(WorkerStatus::Queued));
    run.on_event(now, first, failed());
    run.set_ceiling(write_off());
    run.decide(now, UserChoice::Relaunch(full_roster()))
        .unwrap();
    assert_refused_for_write(&run, &[first, second]);
}

// ... and a retry of a worker that was refused before it started (its engine
// was missing), once the engine is back.
#[test]
fn a_retried_refused_code_worker_is_refused_when_write_went_off() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    run.set_roster(Roster::new(vec![(Task::Code, Availability::Unassigned)]));
    let id = run.spawn(now, Task::Code, "write").unwrap();
    assert_eq!(run.status(id), Some(WorkerStatus::Refused));
    run.set_roster(full_roster());
    run.set_ceiling(write_off());
    run.decide(now, UserChoice::Retry).unwrap();
    assert_refused_for_write(&run, &[id]);
}

// Guard: with Write still on, the same paths keep the write tools.
#[test]
fn a_relaunched_code_worker_keeps_its_tools_while_write_is_on() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let id = run.spawn(now, Task::Code, "write").unwrap();
    run.on_event(now, id, failed());
    run.decide(now, UserChoice::Relaunch(full_roster()))
        .unwrap();
    assert_eq!(run.status(id), Some(WorkerStatus::Running));
    assert!(run.spec(id).unwrap().writes());
}

// A retry is a new process: a writer that failed while Write was on and is
// retried after it went off is refused, not relaunched with Write.
#[test]
fn a_retried_failed_code_worker_is_refused_when_write_went_off() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let id = run.spawn(now, Task::Code, "write").unwrap();
    run.on_event(now, id, failed());
    run.set_ceiling(write_off());
    run.decide(now, UserChoice::Retry).unwrap();
    assert_refused_for_write(&run, &[id]);
}

// A writer queued while Write was on is checked again when it leaves the
// queue: if the menu (or a `/write` grant) lost Write meanwhile it is refused
// with the visible Write-off text and never started.
#[test]
fn a_queued_code_worker_is_refused_when_write_went_off_before_it_starts() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let first = run.spawn(now, Task::Code, "one").unwrap();
    let second = run.spawn(now, Task::Code, "two").unwrap();
    assert_eq!(run.status(second), Some(WorkerStatus::Queued));
    run.set_ceiling(write_off());
    run.on_event(now, first, WorkerEvent::Done { text: "ok".into() });
    assert_refused_for_write(&run, &[second]);
    assert_ne!(run.status(second), Some(WorkerStatus::Running));
    // The same visible path as a refused retry: the run asks the user.
    assert!(matches!(run.state(), RunState::Halted { worker, .. } if *worker == second));
}

// Guard: with Write still on, the queued writer starts with the write tools.
#[test]
fn a_queued_code_worker_starts_with_write_while_write_is_on() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let first = run.spawn(now, Task::Code, "one").unwrap();
    let second = run.spawn(now, Task::Code, "two").unwrap();
    run.on_event(now, first, WorkerEvent::Done { text: "ok".into() });
    assert_eq!(run.status(second), Some(WorkerStatus::Running));
    assert!(run.spec(second).unwrap().writes());
}

// Guard: a queued reader is not touched by a menu without Write.
#[test]
fn a_queued_reader_starts_when_write_went_off() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let first = run.spawn(now, Task::Code, "one").unwrap();
    let second = run.spawn(now, Task::Review, "look").unwrap();
    run.set_ceiling(write_off());
    run.on_event(now, first, WorkerEvent::Done { text: "ok".into() });
    assert_eq!(run.status(second), Some(WorkerStatus::Running));
}

// Guards: a retry with Write still on keeps the tools, and a reader is not
// touched by a menu without Write.
#[test]
fn a_retried_worker_keeps_what_the_menu_still_allows() {
    let (now, mut run) = (Instant::now(), run_with(FamilySet::ALL));
    let code = run.spawn(now, Task::Code, "write").unwrap();
    run.on_event(now, code, failed());
    run.decide(now, UserChoice::Retry).unwrap();
    assert_eq!(run.status(code), Some(WorkerStatus::Running));
    assert!(run.spec(code).unwrap().writes());

    let mut run = run_with(FamilySet::ALL);
    let review = run.spawn(now, Task::Review, "look").unwrap();
    run.on_event(now, review, failed());
    run.set_ceiling(write_off());
    run.decide(now, UserChoice::Retry).unwrap();
    assert_eq!(run.status(review), Some(WorkerStatus::Running));
}

// Spec (agent-tools, "Role toolsets [auto]"; agent-orchestrator, "A code
// worker with run_command [W6, auto]"; #973): the `code` role holds Read,
// Write, Exec and the git reads, and nothing else.
#[test]
fn the_code_role_holds_read_write_exec_and_git() {
    let code = Toolset::Code.families();
    for family in EVERY_FAMILY {
        assert_eq!(
            code.contains(family),
            matches!(
                family,
                Family::Read
                    | Family::Write
                    | Family::Exec
                    | Family::Git
                    | Family::GitBranch
                    | Family::GitStage
            ),
            "{family:?}"
        );
    }
}

// Spec ("Exec off means no run_command [W2, auto]"): with Exec off the `code`
// role loses Exec only and keeps Read and Write.
#[test]
fn exec_off_removes_exec_only_from_the_code_role() {
    let capped = Toolset::Code.capped(FamilySet::ALL.without(Family::Exec));
    assert_eq!(capped, Toolset::Code.families().without(Family::Exec));
    assert!(capped.contains(Family::Write) && capped.contains(Family::Read));
    assert!(!capped.contains(Family::Exec));
}

// Spec ("The menu never widens [W2, auto]"): a `review` worker stays exactly
// read-only (the reads and the git reads, #973) with Write and Exec on, and a
// `code` spawn carries Exec.
#[test]
fn exec_on_reaches_a_code_spawn_and_never_a_review_one() {
    let mut run = run_with(FamilySet::ALL);
    let now = Instant::now();
    let code = run.spawn(now, Task::Code, "write").unwrap();
    let review = run.spawn(now, Task::Review, "look").unwrap();
    assert!(run.spec(code).unwrap().families.contains(Family::Exec));
    assert_eq!(
        run.spec(review).unwrap().families,
        FamilySet::EMPTY
            .with(Family::Read)
            .with(Family::Git)
            .with(Family::GitBranch)
            .with(Family::GitStage)
    );
}

// Task 16.2 (D19, the `stage_key` half): a worker with Exec on and Write off
// (a `simple` worker with inputs only, from W8a) still has a batch key, so its
// `run_command` is judged instead of refused as an unknown tool; a reader has
// none.
#[test]
fn a_spec_with_exec_or_write_has_a_batch_key_and_a_reader_has_none() {
    use super::worker::WorkerSpec;
    let spec = |families: FamilySet| WorkerSpec {
        task: Task::Code,
        role: Task::Code,
        row: Task::Code,
        prompt: String::new(),
        engine: "ollama".into(),
        model: None,
        toolset: Toolset::Code,
        families,
        deadline: Duration::from_secs(60),
        brief: None,
    };
    let read = FamilySet::EMPTY.with(Family::Read);
    assert!(spec(read.with(Family::Exec)).keys_a_batch());
    assert!(spec(read.with(Family::Write)).keys_a_batch());
    assert!(!spec(read).keys_a_batch());
}

// #986: under a read-only grant no worker may stage, commit or delete a
// branch, whatever the menu holds; the git reads stay.
#[test]
fn a_read_only_goal_takes_the_git_writes_from_every_worker() {
    let mut run = run_with(FamilySet::ALL);
    let now = Instant::now();
    let before = run.spawn(now, Task::Review, "look").unwrap();
    assert!(
        run.spec(before)
            .unwrap()
            .families
            .contains(Family::GitStage)
    );
    run.read_only_for_tests();
    let review = run.spawn(now, Task::Review, "look again").unwrap();
    let families = run.spec(review).unwrap().families;
    assert!(families.contains(Family::Git), "{families:?}");
    assert!(!families.contains(Family::GitStage), "{families:?}");
    assert!(!families.contains(Family::GitBranch), "{families:?}");
}

// #986: a worker that loses Write (a `simple` worker on a read-only brief)
// loses the git writes with it.
#[test]
fn a_stripped_simple_worker_has_no_git_writes() {
    let mut run = run_with(FamilySet::ALL);
    run.read_only_for_tests();
    let simple = run.spawn(Instant::now(), Task::Simple, "explain").unwrap();
    let families = run.spec(simple).unwrap().families;
    assert!(!families.contains(Family::Write), "{families:?}");
    assert!(!families.contains(Family::GitStage), "{families:?}");
    assert!(!families.contains(Family::GitBranch), "{families:?}");
}

// #973 S2b: the remote verbs reach a normal `code` or `simple` worker only. A
// proposer worker (a stripped `simple`), a read-only goal, a reader role, the
// orchestrator and a menu without both git rows never hold them.
#[test]
fn worker_caps_normal_only_not_proposer_not_readonly() {
    let now = Instant::now();
    let held = |run: &Run, id| run.spec(id).unwrap().families.contains(Family::GitRemote);
    let mut run = run_with(FamilySet::ALL);
    let code = run.spawn(now, Task::Code, "write").unwrap();
    let mut run_simple = run_with(FamilySet::ALL);
    let simple = run_simple.spawn(now, Task::Simple, "do it").unwrap();
    let mut run_review = run_with(FamilySet::ALL);
    let review = run_review.spawn(now, Task::Review, "look").unwrap();
    assert!(held(&run, code), "a normal code worker");
    assert!(held(&run_simple, simple), "a normal simple worker");
    assert!(!held(&run_review, review), "a reader role");
    assert!(
        !Toolset::Orchestrator
            .capped(FamilySet::ALL)
            .contains(Family::GitRemote)
    );
    for menu in [
        FamilySet::ALL.without(Family::GitWrite),
        FamilySet::ALL.without(Family::Git),
    ] {
        assert!(
            !Toolset::Code.capped(menu).contains(Family::GitRemote),
            "{menu:?}"
        );
        assert!(
            !Toolset::Simple.capped(menu).contains(Family::GitRemote),
            "{menu:?}"
        );
    }
    let mut run_proposer = run_with(FamilySet::ALL);
    run_proposer.read_only_for_tests();
    let proposer = run_proposer.spawn(now, Task::Simple, "explain").unwrap();
    let mut run_reader = run_with(FamilySet::ALL);
    run_reader.read_only_for_tests();
    let reader = run_reader.spawn(now, Task::Review, "look again").unwrap();
    assert!(!held(&run_proposer, proposer), "a stripped simple worker");
    assert!(!held(&run_reader, reader), "a read-only goal");
}

// #973 S2b: the ceiling is `FamilySet::ALL`, so only the role's own families
// keep `git_fetch` from a worker. Whatever the role or the grant, a worker
// that is not a normal `code` or `simple` one never holds it.
#[test]
fn no_other_toolset_or_role_gets_git_fetch_under_a_full_menu() {
    for toolset in [Toolset::ReadOnly, Toolset::Orchestrator] {
        assert!(
            !toolset.capped(FamilySet::ALL).contains(Family::GitRemote),
            "{toolset:?}"
        );
    }
    for task in [Task::General, Task::Chat, Task::Review, Task::Summarize] {
        let mut run = run_with(FamilySet::ALL);
        let id = run.spawn(Instant::now(), task, "look").unwrap();
        let families = run.spec(id).unwrap().families;
        assert!(!families.contains(Family::GitRemote), "{task:?}");
    }
    for task in [Task::Code, Task::Simple] {
        let mut run = run_with(FamilySet::ALL);
        run.read_only_for_tests();
        let Ok(id) = run.spawn(Instant::now(), task, "x") else {
            continue; // refused: it runs nothing
        };
        let families = run.spec(id).unwrap().families;
        assert!(
            !families.contains(Family::GitRemote),
            "{task:?} on a read-only goal"
        );
    }
}
