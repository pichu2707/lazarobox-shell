//! An orchestrator run and the project rule when the chat's folder changes
//! (project-engine-policy, Orchestrator runs).

use super::chat_live::{ask, chat_id};
use super::orchestra_run::{RUN, row};
use super::orchestra_send::{assign, orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::engine::Availability,
    config::{LocalOnlySource, Task},
    orchestra::{event::OrchestraEvent, worker::WorkerStatus},
};

const ACME: &str = "[[ai.projects]]\nroot = \"/w/acme\"\nlocal_only = true\n";

fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    ai.orchestrator.acknowledged = true;
    // A local coordinator: the run is allowed to start in a marked folder.
    assign(&mut ai, Task::Orchestrate, "ollama", Some("llama3:8b"));
    assign(&mut ai, Task::Code, "claude", Some("sonnet"));
    let table: toml::Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let parsed = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    ai.set_projects(parsed.projects().to_vec());
    ai
}

fn worker(id: u32, engine: &str, model: &str) -> AppEvent {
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
