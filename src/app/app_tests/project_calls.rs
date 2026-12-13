//! A project rule turns off, for that chat only, the model calls that
//! local-only mode turns off (project-engine-policy, Per-chat model calls
//! follow the chat's rule): the GitHub family, `/github`, the MCP servers that
//! are not `local = true`. App-wide calls follow the global switch alone.

use super::chat_live::{composer, type_text};
use super::github_grant::{grant, send, tools_app};
use super::run_pane::chat;
use super::*;
use std::path::{Path, PathBuf};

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

fn folder_of(a: &App) -> Option<PathBuf> {
    chat(a, id2()).origin_cwd().map(Path::to_path_buf)
}

fn cd_answer(a: &mut App, path: &str) -> Vec<Effect> {
    let token = a.cd_requests.get(&id2()).map_or(0, |r| r.token);
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose: crate::core::ai::chat::folder::Purpose::Cd(token),
        result: Ok(crate::core::ai::chat::folder::Probed {
            path: path.into(),
            verdict: crate::core::ai::chat::folder::Verdict::Concrete,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }),
    })
}

// Design D8: a chat's rule changes only when its folder is set, and a busy chat
// cannot set it, so the host's late refusals (global flag) never see it move.
#[test]
fn a_busy_chat_cannot_take_a_folder_so_its_rule_stays() {
    // Answering: the `/cd` is refused at once.
    let mut a = app_in(false);
    a.ai.set_projects(
        crate::core::ai::config::read_with_port_env(
            &"[[ai.projects]]\nroot = \"/elsewhere\"\nlocal_only = true\n"
                .parse::<toml::Table>()
                .unwrap(),
            &mut Vec::new(),
            None,
        )
        .projects()
        .to_vec(),
    );
    let before = a.chat_rule(id2());
    assert!(!before.required());
    send(&mut a);
    assert_eq!(a.folder_busy(id2()), Some("the model is answering"));
    type_text(&mut a, "/cd /elsewhere");
    let effects = a.update(super::chat_live::plain(KeyCode::Enter));
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::ProbeFolder { .. })),
        "{effects:?}"
    );
    assert!(
        lines(&a)
            .iter()
            .any(|l| l.contains("the model is answering")),
        "{:?}",
        lines(&a)
    );
    assert_eq!(a.chat_rule(id2()), before);
    // Idle at the submit, busy when the answer arrives: still refused.
    let mut a = app_in(false);
    type_text(&mut a, "/cd /elsewhere");
    let effects = a.update(super::chat_live::plain(KeyCode::Enter));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ProbeFolder { .. })),
        "{effects:?}"
    );
    let folder = folder_of(&a);
    // Control: the same answer on an idle chat asks the user to confirm.
    let mut idle = app_in(false);
    type_text(&mut idle, "/cd /elsewhere");
    idle.update(super::chat_live::plain(KeyCode::Enter));
    cd_answer(&mut idle, "/elsewhere");
    assert!(chat(&idle, id2()).approvals().pending().is_some());
    a.waiting_sends.push((id2(), "hi".into()));
    cd_answer(&mut a, "/elsewhere");
    assert_eq!(folder_of(&a), folder, "the folder did not move");
    assert!(!a.chat_rule(id2()).required());
    assert!(
        lines(&a).iter().any(|l| l.contains("waiting to be sent")),
        "{:?}",
        lines(&a)
    );
}

// The move path end to end: an unmarked chat that offers GitHub is moved into
// a marked project by `/cd`.
#[test]
fn a_chat_moved_into_a_marked_project_loses_github_and_refuses_the_command() {
    let mut a = tools_app();
    a.ai.set_toggle(ToolToggle::Github, true);
    let text = "[[ai.projects]]\nroot = \"/elsewhere\"\nlocal_only = true\n";
    let table: toml::Table = text.parse().unwrap();
    let ai = crate::core::ai::config::read_with_port_env(&table, &mut Vec::new(), None);
    a.ai.set_projects(ai.projects().to_vec());
    assert!(a.offered_families(id2()).contains(Family::Github));
    a.apply_folder(id2(), "/elsewhere".into());
    assert_eq!(folder_of(&a), Some(PathBuf::from("/elsewhere")));
    assert!(!a.offered_families(id2()).contains(Family::Github));
    // The blocker reads the chat's rule too, not only the global switch.
    a.ai.set_toggle(ToolToggle::Github, false);
    assert_eq!(
        a.github_blocker(id2()),
        Some("GitHub tools are off while local only is on")
    );
    type_text(&mut a, "/github");
    a.update(super::chat_live::plain(KeyCode::Enter));
    assert!(
        lines(&a).iter().any(|l| l
            == "GitHub tools are off in this project (local only by ai.projects root /elsewhere)"),
        "{:?}",
        lines(&a)
    );
}
