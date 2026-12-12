//! A project rule turns off, for that chat only, the model calls that
//! local-only mode turns off (project-engine-policy, Per-chat model calls
//! follow the chat's rule): the GitHub family, `/github`, the MCP servers that
//! are not `local = true`. App-wide calls follow the global switch alone.

use super::chat_live::{composer, type_text};
use super::github_grant::{grant, send, tools_app};
use super::run_pane::chat;
use super::*;
use crate::core::ai::chat::Entry;
use crate::core::ai::config::{LocalOnlySource, ToolToggle};
use crate::core::ai::picker::InstallAsk;
use crate::core::ai::tools::registry::Family;

const OFF_IN_PROJECT: &str = "GitHub tools are off in this project \
     (local only by ai.projects root /launch)";
const OFF_GLOBAL: &str = "GitHub tools are off while local only is on";

/// A tools app whose chat folder is under a marked root (or under none).
fn app_in(marked: bool) -> App {
    let mut a = tools_app();
    a.ai.set_toggle(ToolToggle::Github, true);
    let text = if marked {
        "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n"
    } else {
        "[[ai.projects]]\nroot = \"/elsewhere\"\nlocal_only = true\n"
    };
    let table: toml::Table = text.parse().unwrap();
    let ai = crate::core::ai::config::read_with_port_env(&table, &mut Vec::new(), None);
    a.ai.set_projects(ai.projects().to_vec());
    a
}

fn lines(a: &App) -> Vec<String> {
    (chat(a, id2()).entries().iter())
        .filter_map(|e| match e {
            Entry::System(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_github_family_is_offered_in_an_unmarked_folder_and_not_in_a_marked_one() {
    assert!(
        app_in(false)
            .offered_families(id2())
            .contains(Family::Github)
    );
    let mut a = app_in(true);
    assert!(!a.offered_families(id2()).contains(Family::Github));
    assert!(a.ai.toggle(ToolToggle::Github), "the saved key is kept");
    a.ai.set_toggle(ToolToggle::Github, false);
    grant(&mut a, id2());
    assert!(
        !a.offered_families(id2()).contains(Family::Github),
        "a grant too"
    );
}

#[test]
fn the_github_command_refuses_in_a_marked_folder_with_the_source() {
    let mut a = app_in(true);
    type_text(&mut a, "/github");
    let effects = a.update(super::chat_live::plain(KeyCode::Enter));
    assert_eq!(effects, vec![]);
    assert!(
        lines(&a).iter().any(|l| l == OFF_IN_PROJECT),
        "{:?}",
        lines(&a)
    );
    assert_eq!(composer(&a), "");
}

#[test]
fn the_global_text_wins_when_both_apply() {
    let mut a = app_in(true);
    a.ai.set_local_only(true);
    type_text(&mut a, "/github");
    a.update(super::chat_live::plain(KeyCode::Enter));
    assert!(lines(&a).iter().any(|l| l == OFF_GLOBAL), "{:?}", lines(&a));
}

#[test]
fn the_turn_carries_the_source_that_requires_local() {
    let mut a = app_in(true);
    let (_, request) = send(&mut a);
    assert_eq!(
        request.local_only,
        Some(LocalOnlySource::Project {
            root: "/launch".into()
        })
    );
    let mut a = app_in(false);
    let (_, request) = send(&mut a);
    assert_eq!(request.local_only, None);
    let mut a = app_in(true);
    a.ai.set_local_only(true);
    let (_, request) = send(&mut a);
    assert_eq!(
        request.local_only,
        Some(LocalOnlySource::User),
        "global first"
    );
}

#[test]
fn the_github_hint_is_not_shown_in_a_marked_folder() {
    let mut a = app_in(false);
    a.ai.set_toggle(ToolToggle::Github, false);
    let repo = "acme/app".to_owned();
    a.github_repos.insert(id2(), repo);
    assert!(a.github_hint(id2()).is_some(), "control: unmarked");
    let mut a = app_in(true);
    a.ai.set_toggle(ToolToggle::Github, false);
    a.github_repos.insert(id2(), "acme/app".to_owned());
    assert_eq!(a.github_hint(id2()), None);
}

// The calls no chat owns follow the global switch alone (S5 stays global).
#[test]
fn update_checks_and_the_newer_build_ignore_the_project_rule() {
    let mut a = app_in(true);
    assert!(
        a.update_check_on(),
        "a project rule does not stop the check"
    );
    assert_eq!(
        a.install_effects(InstallAsk::CheckNewer),
        vec![Effect::Install(InstallAsk::CheckNewer)]
    );
    a.ai.set_local_only(true);
    assert!(!a.update_check_on());
}
