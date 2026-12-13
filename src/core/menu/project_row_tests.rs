//! Tests of the `This project` row of the Chat tab (project-engine-policy,
//! Menu row `This project`), at the `MenuState` level.

use std::path::PathBuf;

use super::ai_tests::{machine, value_of};
use super::*;
use crate::core::ai::config::LocalOnlySource;
use crate::core::ai::menu::ProjectFacts;

const ROW: &str = "This project";
const NO_PROJECT: &str = "This project: focus a chat inside a git repository";

fn facts(root: &str, other: Option<LocalOnlySource>) -> Option<ProjectFacts> {
    Some(ProjectFacts {
        root: PathBuf::from(root),
        other,
    })
}

fn open(ai: AiConfig, project: Option<ProjectFacts>) -> MenuState {
    let mut m = MenuState::open(&Config::default())
        .with_ai(ai, Some(machine()))
        .with_project(project);
    m.goto(ROW);
    m
}

fn flip(menu: &mut MenuState, code: KeyCode) {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    menu.on_key(&key, false, &mut Config::default());
}

fn project_edits(menu: &MenuState) -> Vec<ConfigEdit> {
    menu.edits(&Config::default())
}

fn repo_file() -> Option<LocalOnlySource> {
    Some(LocalOnlySource::RepoFile {
        path: "/w/acme/.lzr/policy.toml".into(),
    })
}

#[test]
fn the_row_is_the_last_of_the_chat_tab_and_the_popup_does_not_grow() {
    let last = CHAT_SECTION.items.last().unwrap();
    assert_eq!(last.label, ROW);
    assert!(last.kind.needs_ai());
    // The Models tab binds the popup height: a row there would grow it.
    assert!(
        MODELS_SECTIONS
            .iter()
            .all(|s| s.items.iter().all(|i| i.label != ROW))
    );
    assert_eq!(VIEW_BODY, 14);
}

#[test]
fn a_project_without_a_rule_reads_no_rule_and_a_flip_turns_it_on() {
    let mut m = open(AiConfig::default(), facts("/w/acme", None));
    assert_eq!(value_of(&m, ROW), "no rule");
    assert!(project_edits(&m).is_empty());
    flip(&mut m, KeyCode::Enter);
    assert_eq!(value_of(&m, ROW), "local only");
    assert_eq!(
        project_edits(&m),
        vec![ConfigEdit::project("/w/acme", true)]
    );
    flip(&mut m, KeyCode::Char('h'));
    assert_eq!(value_of(&m, ROW), "no rule");
    assert!(
        project_edits(&m).is_empty(),
        "a flip there and back writes nothing"
    );
}

#[test]
fn every_cycle_key_flips_the_row() {
    for code in [
        KeyCode::Char('l'),
        KeyCode::Char('h'),
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Char(' '),
    ] {
        let mut m = open(AiConfig::default(), facts("/w/acme", None));
        flip(&mut m, code);
        assert_eq!(value_of(&m, ROW), "local only", "{code:?}");
    }
}

#[test]
fn a_saved_entry_reads_local_only_and_a_flip_removes_it_as_written() {
    let mut ai = AiConfig::default();
    ai.set_project(std::path::Path::new("/w/acme"), true);
    let mut m = open(ai, facts("/w/acme", None));
    assert_eq!(value_of(&m, ROW), "local only");
    flip(&mut m, KeyCode::Enter);
    assert_eq!(value_of(&m, ROW), "no rule");
    assert_eq!(
        project_edits(&m),
        vec![ConfigEdit::project("/w/acme", false)]
    );
}

#[test]
fn another_source_is_named_on_the_row_and_the_entry_cannot_loosen_it() {
    let mut m = open(AiConfig::default(), facts("/w/acme", repo_file()));
    assert_eq!(
        value_of(&m, ROW),
        "local only by the repository file · no entry"
    );
    flip(&mut m, KeyCode::Enter);
    assert_eq!(
        value_of(&m, ROW),
        "local only by the repository file · entry on"
    );
    flip(&mut m, KeyCode::Enter);
    assert_eq!(
        value_of(&m, ROW),
        "local only by the repository file · no entry"
    );
}

#[test]
fn each_other_source_has_its_own_words() {
    let kinds = [
        (
            LocalOnlySource::Project {
                root: "~/clients".into(),
            },
            "another entry",
        ),
        (LocalOnlySource::Unresolved, "an unresolved folder"),
    ];
    for (source, words) in kinds {
        let m = open(AiConfig::default(), facts("/w/acme", Some(source)));
        assert_eq!(
            value_of(&m, ROW),
            format!("local only by {words} · no entry")
        );
    }
}

#[test]
fn without_a_project_the_row_says_so_and_a_key_changes_nothing() {
    let mut m = open(AiConfig::default(), None);
    assert_eq!(value_of(&m, ROW), "no git project");
    flip(&mut m, KeyCode::Enter);
    assert_eq!(value_of(&m, ROW), "no git project");
    assert_eq!(m.notice.as_deref(), Some(NO_PROJECT));
    assert!(project_edits(&m).is_empty());
    assert_eq!(m.ai_draft().projects().len(), 0);
}

#[test]
fn the_row_follows_the_focus_and_the_draft_keeps_what_was_flipped() {
    let mut m = open(AiConfig::default(), facts("/w/a", None));
    flip(&mut m, KeyCode::Enter);
    m.set_project(facts("/w/b", None));
    assert_eq!(value_of(&m, ROW), "no rule");
    m.set_project(None);
    assert_eq!(value_of(&m, ROW), "no git project");
    m.set_project(facts("/w/a", None));
    assert_eq!(value_of(&m, ROW), "local only");
    assert_eq!(project_edits(&m), vec![ConfigEdit::project("/w/a", true)]);
}

#[test]
fn enter_does_not_repeat_but_the_other_keys_do() {
    let mut m = open(AiConfig::default(), facts("/w/acme", None));
    let key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    m.on_key(&key, true, &mut Config::default());
    assert_eq!(value_of(&m, ROW), "no rule");
    let key = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::NONE);
    m.on_key(&key, true, &mut Config::default());
    assert_eq!(value_of(&m, ROW), "local only");
}
