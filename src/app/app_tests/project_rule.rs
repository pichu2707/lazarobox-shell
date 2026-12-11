//! A project entry makes one chat local only (project-engine-policy, Project
//! rule refuses cloud engines for that chat). The chat opens in `/launch`.

use super::chat_live::{ask, chat_id, composer};
use super::orchestra_send::{assign, orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::engine::Availability,
    config::{LocalOnlySource, LocalRule, Task},
};

const ROOT: &str = "/launch";
const REFUSED: &str = "claude: cloud engine, not used in this project \
     (local only by ai.projects root /launch): \
     pick a local engine in the menu (Ctrl+Space m)";

/// The orchestrator setup with `chat` on claude and the entries of `text`.
fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let (parsed, problems) = parse(text);
    assert!(problems.is_empty(), "{problems:?}");
    ai.set_projects(parsed);
    ai
}

fn parse(text: &str) -> (Vec<crate::core::ai::config::ProjectEntry>, Vec<String>) {
    let table: toml::Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let ai = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    (ai.projects().to_vec(), problems)
}

const MARKED: &str = "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n";

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }))
        .count()
}

#[test]
fn a_chat_under_a_marked_root_keeps_its_message_and_names_the_entry() {
    let before = config(MARKED);
    let mut a = orch_app_with(before.clone());
    let effects = ask(&mut a, "hello");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    assert_eq!(composer(&a), "hello");
    assert_eq!(a.ai(), &before, "assignments unchanged");
}

#[test]
fn an_unmarked_folder_and_no_entries_send_as_before() {
    for text in [
        "",
        "[[ai.projects]]\nroot = \"/elsewhere\"\nlocal_only = true\n",
        "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = false\n",
        "[[ai.projects]]\nroot = \"/launch-two\"\nlocal_only = true\n",
    ] {
        let mut a = orch_app_with(config(text));
        assert_eq!(sends(&ask(&mut a, "hello")), 1, "{text:?}");
    }
}

#[test]
fn the_orchestrator_turn_is_refused_under_a_marked_root() {
    let mut a = orch_app_with(config(MARKED));
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    assert_eq!(composer(&a), "plan it");
}

#[test]
fn compaction_the_summary_and_the_worker_roster_follow_the_chat_rule() {
    let a = orch_app_with(config(MARKED));
    let by = LocalOnlySource::Project {
        root: ROOT.to_owned(),
    };
    let refused = |engine: &str| Availability::LocalOnly {
        engine: engine.to_owned(),
        model: None,
        by: by.clone(),
    };
    assert_eq!(a.side_availability(chat_id()), refused("claude"));
    assert_eq!(a.chat_availability(chat_id()), refused("claude"));
    let roster = a.roster(&a.ai, &a.chat_rule(chat_id()));
    assert_eq!(roster.get(Task::Orchestrate), &refused("claude"));
    // Without the rule the same roster is not refused.
    let open = a.roster(&a.ai, &LocalRule::off());
    assert!(!matches!(
        open.get(Task::Orchestrate),
        Availability::LocalOnly { .. }
    ));
}

#[test]
fn the_same_chat_moved_to_an_unmarked_folder_runs_again_and_back_is_refused() {
    let mut a = orch_app_with(config(MARKED));
    assert_eq!(sends(&ask(&mut a, "one")), 0);
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert!(matches!(
        a.chat_availability(chat_id()),
        Availability::Ready { .. }
    ));
    assert_ne!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    a.apply_folder(chat_id(), "/launch/sub/dir".into());
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
}

#[test]
fn the_global_switch_is_named_first_when_both_apply() {
    let mut ai = config(MARKED);
    ai.set_local_only(true);
    let a = orch_app_with(ai);
    assert_eq!(
        a.chat_guidance(chat_id()).as_deref(),
        Some(
            "claude: cloud engine, not used while local only is on: \
             pick a local engine in the menu (Ctrl+Space m)"
        )
    );
}

// Spec (statusline, Local-only segment): the focused chat says so when only
// a project rule applies; the global switch keeps its own text.
#[test]
fn the_status_bar_flag_is_set_for_a_marked_chat_only() {
    assert!(orch_app_with(config(MARKED)).status_project_local_only());
    assert!(!orch_app_with(config("")).status_project_local_only());
    let mut both = config(MARKED);
    both.set_local_only(true);
    assert!(!orch_app_with(both).status_project_local_only());
}
