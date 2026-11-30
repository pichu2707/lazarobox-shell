//! Tests of the `Local only` row of the Models tab (config-menu, Local only
//! row), at the `MenuState` level.

use super::ai_tests::{ch, machine, press, selected_label, value_of};
use super::footer_tests::hint;
use super::*;
use crate::core::ai::config::{Assignment, Task};

const ROW: &str = "Local only";
const SETTINGS_HINT: &str = "j/k move · h/l change · s save · Esc cancel";

fn open_with(ai: AiConfig) -> MenuState {
    MenuState::open(&Config::default()).with_ai(ai, Some(machine()))
}

fn on_row(on: bool) -> MenuState {
    let mut ai = AiConfig::default();
    ai.set_local_only(on);
    let mut m = open_with(ai);
    m.goto(ROW);
    m
}

fn send(menu: &mut MenuState, code: KeyCode, repeat: bool) -> MenuCommand {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    menu.on_key(&key, repeat, &mut Config::default())
}

fn local_only_edit(value: &'static str) -> ConfigEdit {
    ConfigEdit {
        table: "ai",
        key: "local_only",
        value: value.into(),
    }
}

#[test]
fn the_row_is_the_last_of_the_models_tab_and_reads_off_by_default() {
    let last = MODELS_SECTIONS[1].items.last().unwrap();
    assert_eq!(last.label, ROW);
    assert!(last.kind.needs_ai());
    let m = open_with(AiConfig::default());
    assert_eq!(value_of(&m, ROW), "off");
    assert_eq!(value_of(&on_row(true), ROW), "on");
}

#[test]
fn the_row_is_not_shown_without_the_ai_section() {
    let m = MenuState::open(&Config::default());
    let shown = m
        .all_rows(&Config::default())
        .into_iter()
        .any(|row| matches!(row, Row::Item { label, .. } if label == ROW));
    assert!(!shown);
}

#[test]
fn every_toggle_key_flips_the_draft_and_enter_does_not_repeat() {
    for code in [
        KeyCode::Char('l'),
        KeyCode::Char('h'),
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Char(' '),
        KeyCode::Enter,
    ] {
        let mut m = on_row(false);
        send(&mut m, code, false);
        assert!(m.ai_draft().local_only(), "{code:?}");
        assert_eq!(value_of(&m, ROW), "on");
        send(&mut m, code, false);
        assert!(!m.ai_draft().local_only(), "{code:?} back");
    }
    let mut m = on_row(false);
    send(&mut m, KeyCode::Enter, true);
    assert!(!m.ai_draft().local_only(), "Enter ignores Repeat");
    send(&mut m, KeyCode::Char('l'), true);
    assert!(m.ai_draft().local_only(), "other keys handle Repeat");
}

#[test]
fn the_footer_is_the_settings_hint_and_r_asks_for_no_detection() {
    let mut m = on_row(false);
    assert_eq!(hint(&m), SETTINGS_HINT);
    assert_eq!(send(&mut m, KeyCode::Char('r'), false), MenuCommand::None);
}

#[test]
fn s_saves_and_esc_cancels_on_the_row() {
    let mut m = on_row(false);
    assert_eq!(send(&mut m, KeyCode::Char('s'), false), MenuCommand::Save);
    assert_eq!(send(&mut m, KeyCode::Esc, false), MenuCommand::Cancel);
}

#[test]
fn the_edit_is_the_local_only_key_alone_written_as_a_boolean_when_changed() {
    let live = Config::default();
    let mut m = on_row(false);
    assert_eq!(m.edits(&live), vec![]);
    press(&mut m, 'l');
    assert_eq!(m.edits(&live), vec![local_only_edit("true")]);
    assert!(m.edits(&live)[0].is_flag());
    press(&mut m, 'l');
    assert_eq!(m.edits(&live), vec![]);
    let mut on = on_row(true);
    press(&mut on, 'l');
    assert_eq!(on.edits(&live), vec![local_only_edit("false")]);
}

#[test]
fn the_toggle_never_changes_an_assignment_and_touches_no_live_config() {
    let mut ai = AiConfig::default();
    ai.set(
        Task::General,
        Assignment {
            engine: Some("claude".into()),
            model: Some("sonnet".into()),
        },
    );
    let mut m = open_with(ai.clone());
    m.goto(ROW);
    let mut config = Config::default();
    m.on_key(&ch('l'), false, &mut config);
    assert_eq!(config, Config::default());
    assert_eq!(m.ai_draft().get(Task::General), ai.get(Task::General));
}

#[test]
fn the_task_rows_follow_the_draft_before_saving() {
    let mut ai = AiConfig::default();
    ai.set(
        Task::General,
        Assignment {
            engine: Some("claude".into()),
            model: Some("sonnet".into()),
        },
    );
    ai.set(
        Task::Code,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("llama3:8b".into()),
        },
    );
    let mut m = open_with(ai);
    assert_eq!(value_of(&m, "general"), "claude › sonnet");
    m.goto(ROW);
    press(&mut m, 'l');
    assert_eq!(value_of(&m, "general"), "claude › sonnet · off: local only");
    assert_eq!(value_of(&m, "code"), "ollama › llama3:8b");
    assert_eq!(value_of(&m, "chat"), "(default) · off: local only");
    assert_eq!(selected_label(&m), ROW);
}

#[test]
fn set_all_tasks_is_marked_when_the_shared_engine_is_refused() {
    let mut ai = AiConfig::default();
    ai.set(
        Task::General,
        Assignment {
            engine: Some("claude".into()),
            model: Some("sonnet".into()),
        },
    );
    ai.set_local_only(true);
    let m = open_with(ai.clone());
    assert_eq!(
        value_of(&m, "Set all tasks"),
        "claude › sonnet · off: local only"
    );
    ai.set_local_only(false);
    assert_eq!(value_of(&open_with(ai), "Set all tasks"), "claude › sonnet");
}

#[test]
fn set_all_tasks_is_not_marked_for_a_local_engine_or_mixed_tasks() {
    let mut ai = AiConfig::default();
    ai.set(
        Task::General,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("llama3:8b".into()),
        },
    );
    ai.set_local_only(true);
    assert_eq!(
        value_of(&open_with(ai.clone()), "Set all tasks"),
        "ollama › llama3:8b"
    );
    ai.set(
        Task::Code,
        Assignment {
            engine: Some("claude".into()),
            model: None,
        },
    );
    assert_eq!(value_of(&open_with(ai), "Set all tasks"), "(mixed)");
}

// -- S5: the Updates and GitHub rows ------------------------------------------

const SUFFIX: &str = " · checks off: local only";
const UPDATES_OFF: &str = "update checks are off while local only is on";
const GITHUB_OFF: &str = "GitHub tools are off while local only is on";

fn footer_text(menu: &MenuState) -> String {
    match menu.footer() {
        Footer::Hint(text) => text.into_owned(),
        Footer::Error(text) => text.to_owned(),
    }
}

fn mode_on(on: bool) -> MenuState {
    let mut ai = AiConfig::default();
    ai.set_local_only(on);
    open_with(ai)
}

#[test]
fn the_updates_row_says_the_checks_are_off_only_while_the_mode_is_on() {
    let mut m = mode_on(false);
    m.goto("Updates");
    assert!(!value_of(&m, "Updates").ends_with(SUFFIX));
    m.set_update(Some("9.9.9".into()));
    assert!(!value_of(&m, "* Updates").ends_with(SUFFIX));
    let mut m = mode_on(true);
    m.goto("Updates");
    assert!(value_of(&m, "Updates").ends_with(SUFFIX));
    m.set_update(Some("9.9.9".into()));
    assert_eq!(
        value_of(&m, "* Updates"),
        format!("9.9.9 available{SUFFIX}")
    );
}

#[test]
fn r_on_the_updates_row_starts_no_check_and_says_why() {
    let mut m = mode_on(true);
    m.goto("Updates");
    assert_eq!(send(&mut m, KeyCode::Char('r'), false), MenuCommand::None);
    assert_eq!(footer_text(&m), UPDATES_OFF);
    let mut off = mode_on(false);
    off.goto("Updates");
    assert_eq!(
        send(&mut off, KeyCode::Char('r'), false),
        MenuCommand::CheckUpdate
    );
}

#[test]
fn a_saved_mode_keeps_the_check_off_until_the_save_even_if_the_draft_is_off() {
    let mut m = mode_on(true);
    m.goto(ROW);
    press(&mut m, 'l');
    assert!(!m.ai_draft().local_only());
    m.goto("Updates");
    assert_eq!(send(&mut m, KeyCode::Char('r'), false), MenuCommand::None);
}

#[test]
fn the_github_row_reads_off_and_a_toggle_changes_nothing() {
    let mut ai = AiConfig::default();
    ai.set_toggle(crate::core::ai::config::ToolToggle::Github, true);
    let mut m = open_with(ai.clone());
    m.goto("GitHub");
    assert_eq!(value_of(&m, "GitHub"), "on");
    ai.set_local_only(true);
    let mut m = open_with(ai);
    m.goto("GitHub");
    assert_eq!(value_of(&m, "GitHub"), "off: local only");
    press(&mut m, 'l');
    assert!(
        m.ai_draft()
            .toggle(crate::core::ai::config::ToolToggle::Github)
    );
    assert_eq!(footer_text(&m), GITHUB_OFF);
    assert!(m.edits(&Config::default()).is_empty());
}

#[test]
fn enter_on_updates_still_opens_the_install_pane_under_local_only() {
    let mut m = mode_on(true);
    m.goto("Updates");
    m.set_update(Some("9.9.9".into()));
    assert_eq!(send(&mut m, KeyCode::Enter, false), MenuCommand::Update);
}

const CHECK_OFF: &str = "update checks are off";
const PENDING: &str = "update checks stay off until you save: local only is on now";

fn with_check(check: bool, mode: bool) -> MenuState {
    let mut ai = AiConfig::default();
    ai.set_local_only(mode);
    let config = Config {
        update_check: check,
        ..Config::default()
    };
    MenuState::open(&config).with_ai(ai, Some(machine()))
}

#[test]
fn the_action_follows_the_saved_mode_and_the_display_follows_the_draft() {
    // Saved on, draft off: no check, a hint about the save, no suffix.
    let mut m = mode_on(true);
    m.goto(ROW);
    press(&mut m, 'l');
    m.goto("Updates");
    assert!(!value_of(&m, "Updates").ends_with(SUFFIX));
    assert_eq!(send(&mut m, KeyCode::Char('r'), false), MenuCommand::None);
    assert_eq!(footer_text(&m), PENDING);
    // Saved off, draft on: the check still runs, the suffix shows.
    let mut m = mode_on(false);
    m.goto(ROW);
    press(&mut m, 'l');
    m.goto("Updates");
    assert!(value_of(&m, "Updates").ends_with(SUFFIX));
    assert_eq!(
        send(&mut m, KeyCode::Char('r'), false),
        MenuCommand::CheckUpdate
    );
}

#[test]
fn with_the_check_off_r_says_so_and_the_suffix_is_not_added() {
    for mode in [false, true] {
        let mut m = with_check(false, mode);
        m.goto("Updates");
        assert!(!value_of(&m, "Updates").ends_with(SUFFIX), "mode {mode}");
        assert_eq!(send(&mut m, KeyCode::Char('r'), false), MenuCommand::None);
        assert_eq!(footer_text(&m), CHECK_OFF, "mode {mode}");
    }
}
