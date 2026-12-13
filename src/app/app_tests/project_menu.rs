//! The `This project` row of the menu and what a saved project rule does to
//! the chats that are open (project-engine-policy, Menu row `This project`, A
//! saved project rule applies to every open chat).

use super::chat_live::{ask, chat_id, finish};
use super::orchestra_send::{assign, orch_ai, orch_app_with, prompt_ready, toggle};
use super::*;
use crate::core::ai::{
    chat::folder::{Purpose, Verdict},
    config::{LocalOnlySource, RepoPolicy, Task},
};

const ROW: &str = "This project";

fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Chat, "ollama", Some("llama3:8b"));
    let table: toml::Table = text.parse().unwrap();
    let parsed = crate::core::ai::config::read_with_port_env(&table, &mut Vec::new(), None);
    ai.set_projects(parsed.projects().to_vec());
    ai
}

fn probed(path: &str, root: Option<&str>) -> Probed {
    Probed {
        path: path.into(),
        verdict: Verdict::Concrete,
        drive: false,
        main_repo: None,
        project_root: root.map(Into::into),
        policy: None,
    }
}

/// The chat of the orchestrator setup, after a probe put it in `folder`
/// inside the git project `root`.
fn chat_in(folder: &str, root: Option<&str>, text: &str) -> App {
    let mut a = orch_app_with(config(text));
    a.on_folder_probed(chat_id(), Purpose::Pick(0), Ok(probed(folder, root)));
    a.apply_folder(chat_id(), folder.into());
    a.update(prompt_ready(chat_id()));
    a
}

fn value(a: &App) -> String {
    let menu = a.menu.as_ref().expect("the menu is open");
    menu.all_rows(&Config::default())
        .into_iter()
        .find_map(|row| match row {
            Row::Item { label, value, .. } if label == ROW => value.map(|v| v.into_owned()),
            _ => None,
        })
        .expect("the row")
}

fn open_on_row(a: &mut App) {
    a.open_menu();
    a.menu.as_mut().unwrap().goto(ROW);
}

/// `s` a second after the last key, so it is a press and not a hold.
fn save(a: &mut App) -> Vec<Effect> {
    let later = NOW_MS.with(|n| n.get()) + 1000;
    super::tasks::at(a, later, key('s'))
}

fn saved(a: &mut App) -> Vec<Effect> {
    a.update(AppEvent::ConfigSaved)
}

fn edits(effects: &[Effect]) -> Vec<ConfigEdit> {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::SaveConfig(edits) => Some(edits.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

#[test]
fn the_row_names_the_project_of_the_focused_chat_and_a_save_adds_its_entry() {
    let mut a = chat_in("/w/acme/src", Some("/w/acme"), "");
    open_on_row(&mut a);
    assert_eq!(value(&a), "no rule");
    a.update(key('l'));
    assert_eq!(value(&a), "local only");
    let effects = save(&mut a);
    assert_eq!(edits(&effects), vec![ConfigEdit::project("/w/acme", true)]);
    saved(&mut a);
    assert!(a.menu.is_none());
    assert!(a.chat_local(chat_id()));
    assert_eq!(
        a.chat_rule(chat_id()).by(),
        Some(&LocalOnlySource::Project {
            root: "/w/acme".into()
        })
    );
}

#[test]
fn a_chat_outside_git_has_no_project_and_the_save_writes_nothing() {
    let mut a = chat_in("/w/loose", None, "");
    open_on_row(&mut a);
    assert_eq!(value(&a), "no git project");
    a.update(key('l'));
    assert_eq!(value(&a), "no git project");
    assert!(edits(&save(&mut a)).is_empty());
}

#[test]
fn an_entry_that_names_the_root_reads_local_only_and_a_save_removes_it() {
    let text = "[[ai.projects]]\nroot = \"/w/acme\"\nlocal_only = true\n";
    let mut a = chat_in("/w/acme", Some("/w/acme"), text);
    assert!(a.chat_local(chat_id()));
    open_on_row(&mut a);
    assert_eq!(value(&a), "local only");
    a.update(key('l'));
    assert_eq!(
        edits(&save(&mut a)),
        vec![ConfigEdit::project("/w/acme", false)]
    );
    saved(&mut a);
    assert!(!a.chat_local(chat_id()), "recomputed at once, no restart");
}

#[test]
fn a_wider_entry_and_a_repository_file_are_named_and_cannot_be_loosened() {
    let wider = "[[ai.projects]]\nroot = \"/w\"\nlocal_only = true\n";
    let mut a = chat_in("/w/acme", Some("/w/acme"), wider);
    open_on_row(&mut a);
    assert_eq!(value(&a), "local only by another entry · no entry");
    a.update(key('l'));
    assert_eq!(value(&a), "local only by another entry · entry on");
    a.update(key('l'));
    save(&mut a);
    assert!(a.chat_local(chat_id()), "the wider entry still holds");

    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    a.repo_policies.insert(
        chat_id(),
        RepoPolicy::local("/w/acme/.lzr/policy.toml".into()),
    );
    open_on_row(&mut a);
    assert_eq!(value(&a), "local only by the repository file · no entry");
}

#[test]
fn the_global_switch_is_not_repeated_on_the_row() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    a.ai.set_local_only(true);
    open_on_row(&mut a);
    assert_eq!(value(&a), "no rule");
}

#[test]
fn the_row_follows_the_focus_while_the_menu_is_open() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    open_on_row(&mut a);
    assert_eq!(value(&a), "no rule");
    // The folder of the focused chat moves out of git while the menu is open.
    a.apply_folder(chat_id(), "/w/loose".into());
    a.update(AppEvent::AnimTick);
    assert_eq!(value(&a), "no git project");
}

// Design D8: a chat that is answering never sees its rule move.
#[test]
fn a_save_that_would_make_a_busy_chat_local_is_refused_until_it_is_idle() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    let turn = match ask(&mut a, "hello").as_slice() {
        [Effect::ChatSend { turn, .. }] => *turn,
        other => panic!("{other:?}"),
    };
    open_on_row(&mut a);
    a.update(key('l'));
    let effects = save(&mut a);
    assert!(edits(&effects).is_empty(), "{effects:?}");
    assert!(a.menu.is_some(), "the menu stays open with its draft");
    assert_eq!(
        a.menu.as_ref().unwrap().error(),
        Some(
            "not saved: a chat in this project is busy (the model is answering); \
             try again when it is idle"
        )
    );
    assert!(!a.chat_local(chat_id()));
    a.update(finish(turn));
    let effects = save(&mut a);
    assert_eq!(edits(&effects), vec![ConfigEdit::project("/w/acme", true)]);
}

#[test]
fn a_save_that_only_loosens_is_never_held_back_by_a_busy_chat() {
    let text = "[[ai.projects]]\nroot = \"/w/acme\"\nlocal_only = true\n";
    let mut a = chat_in("/w/acme", Some("/w/acme"), text);
    ask(&mut a, "hello");
    assert!(a.folder_busy(chat_id()).is_some());
    open_on_row(&mut a);
    a.update(key('l'));
    assert_eq!(
        edits(&save(&mut a)),
        vec![ConfigEdit::project("/w/acme", false)]
    );
}

#[test]
fn every_open_chat_under_the_root_follows_the_saved_entry() {
    let mut a = chat_in("/w/acme/src", Some("/w/acme"), "");
    a.update(ctrl_space());
    a.update(key('c'));
    let second = a.focused();
    assert_ne!(second, chat_id());
    a.on_folder_probed(
        second,
        Purpose::Pick(0),
        Ok(probed("/w/acme/docs", Some("/w/acme"))),
    );
    a.apply_folder(second, "/w/acme/docs".into());
    open_on_row(&mut a);
    assert_eq!(value(&a), "no rule");
    a.update(key('l'));
    save(&mut a);
    saved(&mut a);
    assert!(a.chat_local(second));
    assert!(
        a.chat_local(chat_id()),
        "the chat the menu was not opened from"
    );
}

#[test]
fn a_live_run_that_became_local_stops_its_cloud_workers() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    assign(&mut a.ai, Task::Code, "claude", Some("sonnet"));
    a.ai.orchestrator.acknowledged = true;
    toggle(&mut a);
    a.update(super::project_run::worker(1, "codex", "gpt-5"));
    open_on_row(&mut a);
    a.update(key('l'));
    save(&mut a);
    let effects = saved(&mut a);
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::OrchLocalOnly { project: true, .. })),
        "{effects:?}"
    );
}

// Review W1: the write is answered later; what is applied is what was
// written, and only while no chat is busy.
#[test]
fn the_menu_ignores_input_until_the_answer_of_its_save_arrives() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    open_on_row(&mut a);
    a.update(key('l'));
    assert_eq!(
        edits(&save(&mut a)),
        vec![ConfigEdit::project("/w/acme", true)]
    );
    // A second flip while the write is out would change the draft.
    let later = NOW_MS.with(|n| n.get()) + 1000;
    super::tasks::at(&mut a, later, key('l'));
    assert_eq!(value(&a), "local only");
    saved(&mut a);
    assert!(a.chat_local(chat_id()), "exactly what was written");
}

#[test]
fn a_chat_that_became_busy_before_the_answer_keeps_its_rule() {
    let mut a = chat_in("/w/acme", Some("/w/acme"), "");
    open_on_row(&mut a);
    a.update(key('l'));
    assert_eq!(
        edits(&save(&mut a)),
        vec![ConfigEdit::project("/w/acme", true)]
    );
    // A send that was parked releases while the write is out.
    a.waiting_sends.push((chat_id(), "hello".into()));
    assert!(a.folder_busy(chat_id()).is_some());
    saved(&mut a);
    assert!(a.menu.is_none());
    assert!(!a.chat_local(chat_id()), "no rule moves under a busy chat");
    assert!(a.ai.projects().is_empty());
    assert!(
        a.notice.as_deref().unwrap_or_default().contains("busy"),
        "{:?}",
        a.notice
    );
}
