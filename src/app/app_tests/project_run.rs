//! An orchestrator run and the project rule when the chat's folder changes
//! (project-engine-policy, Orchestrator runs).

use super::chat_live::{ask, chat_id, composer, finish};
use super::orchestra_run::{RUN, alerted, next_turn, row};
use super::orchestra_send::{assign, orch_ai, orch_app_with, prompt_ready, toggle};
use super::*;
use crate::core::ai::{
    chat::engine::Availability,
    config::{Assignment, LocalOnlySource, Task},
    orchestra::{event::OrchestraEvent, worker::WorkerStatus},
};

const ACME: &str = "[[ai.projects]]\nroot = \"/w/acme\"\nlocal_only = true\n";

fn entries(text: &str) -> Vec<crate::core::ai::config::ProjectEntry> {
    let table: toml::Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let parsed = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    parsed.projects().to_vec()
}

fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    // A local coordinator: the run is allowed to start in a marked folder.
    assign(&mut ai, Task::Orchestrate, "ollama", Some("llama3:8b"));
    assign(&mut ai, Task::Code, "claude", Some("sonnet"));
    ai.set_projects(entries(text));
    ai
}

pub(super) fn worker(id: u32, engine: &str, model: &str) -> AppEvent {
    let mut event = row(RUN, id, WorkerStatus::Running);
    if let OrchestraEvent::Worker(row) = &mut event {
        row.engine = engine.into();
        row.model = Some(model.into());
    }
    super::orchestra_run::event(event)
}

/// A run with a cloud and a local worker running, in `/launch`.
fn running_run(text: &str) -> App {
    let mut a = orch_app_with(config(text));
    toggle(&mut a);
    a.update(worker(1, "codex", "gpt-5"));
    a.update(worker(2, "ollama", "llama3:8b"));
    a
}

/// The `(roster, rule, project)` of every `OrchLocalOnly` in `effects`.
fn tightened(effects: &[Effect]) -> Vec<(PaneId, Availability, bool)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::OrchLocalOnly {
                pane,
                roster,
                project,
                ..
            } => Some((*pane, roster.get(Task::Code).clone(), *project)),
            _ => None,
        })
        .collect()
}

fn acme() -> LocalOnlySource {
    LocalOnlySource::Project {
        root: "/w/acme".to_owned(),
    }
}

#[test]
fn moving_into_a_marked_project_hands_the_run_a_refusing_roster() {
    let mut a = running_run(ACME);
    let effects = a.apply_folder(chat_id(), "/w/acme/sub".into());
    assert_eq!(
        tightened(&effects),
        vec![(
            chat_id(),
            Availability::LocalOnly {
                engine: "claude".to_owned(),
                model: None,
                by: acme(),
            },
            true,
        )],
        "{effects:?}"
    );
}

#[test]
fn moving_to_a_looser_or_equal_folder_changes_nothing_for_the_run() {
    // Out of a marked folder: nothing.
    let mut a = running_run("");
    assert!(tightened(&a.apply_folder(chat_id(), "/elsewhere".into())).is_empty());
    // Into an unmarked one, with an entry elsewhere: nothing.
    let mut a = running_run(ACME);
    assert!(tightened(&a.apply_folder(chat_id(), "/other".into())).is_empty());
    // Already local at the run's start: the roster is strict already.
    let mut a = running_run(ACME);
    a.apply_folder(chat_id(), "/w/acme".into());
    assert!(tightened(&a.apply_folder(chat_id(), "/w/acme/sub".into())).is_empty());
}

#[test]
fn a_chat_without_a_run_hands_nothing_to_the_run_manager() {
    let mut a = orch_app_with(config(ACME));
    assert!(tightened(&a.apply_folder(chat_id(), "/w/acme".into())).is_empty());
}

// The run's rule at its start is kept: moving out of a marked folder does not
// loosen what the run spawns or relaunches.
#[test]
fn a_run_started_in_a_marked_folder_stays_local_after_the_chat_moves_out() {
    let mut a = orch_app_with(config(
        "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n",
    ));
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::OrchestrateSend { .. })),
        "{effects:?}"
    );
    a.update(worker(1, "ollama", "llama3:8b"));
    assert!(a.run_rule(chat_id()).required());
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert!(!a.chat_rule(chat_id()).required());
    assert_eq!(
        a.run_rule(chat_id()).by(),
        Some(&LocalOnlySource::Project {
            root: "/launch".to_owned()
        })
    );
    let roster = a.roster(&a.ai, &a.run_rule(chat_id()));
    assert!(matches!(
        roster.get(Task::Code),
        Availability::LocalOnly { .. }
    ));
}

// Moving into a marked folder and out again must not loosen the run either.
#[test]
fn a_run_that_moved_into_a_marked_folder_and_out_stays_local() {
    let mut a = running_run(ACME);
    assert!(!a.run_rule(chat_id()).required());
    a.apply_folder(chat_id(), "/w/acme".into());
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert_eq!(a.run_rule(chat_id()).by(), Some(&acme()));
}

// A chat with no run follows its own rule; a stale start rule is not used.
#[test]
fn a_chat_with_no_run_uses_its_current_rule() {
    let mut a = orch_app_with(config(ACME));
    a.apply_folder(chat_id(), "/w/acme".into());
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert!(!a.run_rule(chat_id()).required());
}

/// Into a marked folder and out again: the run is local for good, the chat is
/// not.
fn round_trip(a: &mut App) {
    a.apply_folder(chat_id(), "/w/acme".into());
    a.apply_folder(chat_id(), "/elsewhere".into());
    settle_prompt(a);
    assert!(!a.chat_rule(chat_id()).required());
    assert!(a.run_rule(chat_id()).required());
}

/// A run with a failed worker alerted, the project entries of `ACME`, and the
/// chat moved in and out of the marked folder.
fn alerted_round_trip() -> App {
    let (mut a, _) = alerted();
    a.ai.set_projects(entries(ACME));
    round_trip(&mut a);
    a
}

/// The prompt of the new folder, answered (a second answer when the first one
/// was for a folder the chat had already left).
fn settle_prompt(a: &mut App) {
    a.update(prompt_ready(chat_id()));
    a.update(prompt_ready(chat_id()));
}

fn pick(engine: &str, model: &str) -> Assignment {
    Assignment {
        engine: Some(engine.into()),
        model: Some(model.into()),
    }
}

// The override a user confirms is judged by the run's rule, not the chat's.
#[test]
fn an_override_to_a_cloud_engine_is_refused_after_the_chat_left_the_project() {
    let mut a = alerted_round_trip();
    let effects = a.choose_override(chat_id(), Task::Review, pick("claude", "sonnet"));
    assert!(effects.is_empty(), "{effects:?}");
    let says = |a: &App, line: &str| {
        super::chat_live::chat_of(a)
            .entries()
            .iter()
            .any(|e| matches!(e, crate::core::ai::chat::Entry::System(l) if l == line))
    };
    assert!(says(&a, "engine not available"));
}

// The relaunch carries the run's rule: a cloud role stays refused for the
// worker's later retries and spawns.
#[test]
fn a_relaunch_after_the_chat_left_the_project_keeps_cloud_roles_refused() {
    let mut a = alerted_round_trip();
    let effects = a.choose_override(chat_id(), Task::Review, pick("ollama", "llama3:8b"));
    let roster = match effects.as_slice() {
        [
            Effect::OrchDecide {
                choice: crate::core::ai::orchestra::run::UserChoice::Relaunch(roster),
                ..
            },
        ] => roster.clone(),
        other => panic!("one relaunch: {other:?}"),
    };
    assert!(matches!(
        roster.get(Task::Orchestrate),
        Availability::LocalOnly { by, .. } if *by == acme()
    ));
}

// The next turn of a live run (a continuation) hands the run's rule on.
#[test]
fn a_continuation_after_the_chat_left_the_project_keeps_cloud_roles_refused() {
    let mut a = orch_app_with(config(ACME));
    toggle(&mut a);
    let turn = match ask(&mut a, "plan it").as_slice() {
        [.., Effect::OrchestrateSend { turn, .. }] => *turn,
        other => panic!("an orchestrator turn: {other:?}"),
    };
    a.update(worker(1, "ollama", "llama3:8b"));
    round_trip(&mut a);
    a.update(super::orchestra_run::event(OrchestraEvent::Continue(
        next_turn(2),
    )));
    let effects = a.update(finish(turn));
    let roster = effects
        .iter()
        .find_map(|e| match e {
            Effect::OrchestrateSend { orch, .. } => Some(orch.roster.clone()),
            _ => None,
        })
        .expect("the continuation turn");
    assert!(matches!(
        roster.get(Task::Code),
        Availability::LocalOnly { by, .. } if *by == acme()
    ));
}

// A live run's coordinator turns follow the run's rule too: derived worker
// results never reach a cloud coordinator after the chat left the project.
#[test]
fn a_cloud_coordinator_turn_of_a_run_is_refused_after_the_chat_left_the_project() {
    let mut ai = config(ACME);
    assign(&mut ai, Task::Orchestrate, "claude", Some("opus"));
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let turn = match ask(&mut a, "plan it").as_slice() {
        [.., Effect::OrchestrateSend { turn, .. }] => *turn,
        other => panic!("an orchestrator turn: {other:?}"),
    };
    a.update(worker(1, "ollama", "llama3:8b"));
    round_trip(&mut a);
    a.update(finish(turn));
    let effects = ask(&mut a, "next");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::OrchestrateSend { .. })),
        "{effects:?}"
    );
    let refused = "claude: cloud engine, not used in this project \
         (local only by ai.projects root /w/acme): \
         pick a local engine in the menu (Ctrl+Space m)";
    assert!(
        super::chat_live::chat_of(&a)
            .entries()
            .iter()
            .any(|e| matches!(e, crate::core::ai::chat::Entry::System(l) if l == refused)),
        "the refusal is in the transcript"
    );
    assert_eq!(composer(&a), "next");
}

// With no live run the coordinator follows the chat's own rule.
#[test]
fn a_cloud_coordinator_turn_without_a_run_follows_the_chat_rule() {
    let mut ai = config(ACME);
    assign(&mut ai, Task::Orchestrate, "claude", Some("opus"));
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    a.apply_folder(chat_id(), "/w/acme".into());
    a.apply_folder(chat_id(), "/elsewhere".into());
    settle_prompt(&mut a);
    let effects = ask(&mut a, "plan it");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::OrchestrateSend { .. })),
        "{effects:?}"
    );
}

// The run's rule is dropped when the run ends.
#[test]
fn the_start_rule_goes_when_the_run_ends() {
    let mut a = running_run(ACME);
    a.apply_folder(chat_id(), "/w/acme".into());
    assert!(a.run_rules.contains_key(&chat_id()));
    a.update(super::orchestra_run::event(OrchestraEvent::Ended {
        run: RUN,
    }));
    assert!(!a.run_rules.contains_key(&chat_id()));
}

/// A run with a cloud `chat` task, moved into a marked folder and out again.
fn cloud_chat_after_round_trip() -> App {
    let mut ai = config(ACME);
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    ask(&mut a, "plan it");
    a.update(worker(1, "ollama", "llama3:8b"));
    round_trip(&mut a);
    a
}

// Compaction, the digest and the summary draft send the conversation, worker
// results included: they follow the run's rule while it is live.
#[test]
fn side_runs_and_the_summary_of_a_live_run_stay_local_after_the_chat_left_the_project() {
    let a = cloud_chat_after_round_trip();
    for availability in [
        a.side_availability(chat_id()),
        a.chat_availability(chat_id()),
    ] {
        assert!(
            matches!(&availability, Availability::LocalOnly { by, .. } if *by == acme()),
            "{availability:?}"
        );
    }
}

#[test]
fn side_runs_and_the_summary_without_a_run_follow_the_chat_rule() {
    let mut ai = config(ACME);
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let mut a = orch_app_with(ai);
    a.apply_folder(chat_id(), "/w/acme".into());
    a.apply_folder(chat_id(), "/elsewhere".into());
    for availability in [
        a.side_availability(chat_id()),
        a.chat_availability(chat_id()),
    ] {
        assert!(
            matches!(availability, Availability::Ready { .. }),
            "{availability:?}"
        );
    }
}

// The refusal line of a live run is for runs only: a plain chat refused by
// the rule shows the guidance on screen and adds nothing to the transcript.
#[test]
fn a_refused_send_without_a_run_adds_no_system_line() {
    let mut ai = config(ACME);
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let mut a = orch_app_with(ai);
    a.apply_folder(chat_id(), "/w/acme".into());
    settle_prompt(&mut a);
    let before = super::chat_live::chat_of(&a).entries().len();
    let effects = ask(&mut a, "hello");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. })),
        "{effects:?}"
    );
    assert_eq!(super::chat_live::chat_of(&a).entries().len(), before);
    assert_eq!(composer(&a), "hello");
}
