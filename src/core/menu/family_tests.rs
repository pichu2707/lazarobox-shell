//! Tests of the seven family toggle rows of the AI section, at the
//! `MenuState` level.

use super::ai_tests::{ch, machine, press, selected_label};
use super::*;
use crate::core::ai::config::ToolToggle;

const ROWS: [(&str, ToolToggle); 8] = [
    ("Search", ToolToggle::Search),
    ("Write", ToolToggle::Write),
    ("Exec", ToolToggle::Exec),
    ("Git", ToolToggle::Git),
    ("Git write", ToolToggle::GitWrite),
    ("GitHub", ToolToggle::Github),
    ("Issue draft", ToolToggle::IssueDraft),
    ("Board", ToolToggle::Board),
];

fn open() -> MenuState {
    MenuState::open(&Config::default()).with_ai(AiConfig::default(), Some(machine()))
}

fn on(label: &str) -> MenuState {
    let mut m = open();
    m.goto(label);
    m
}

fn send(menu: &mut MenuState, code: KeyCode, repeat: bool) -> MenuCommand {
    let key = KeyEvent::new(code, KeyModifiers::NONE);
    menu.on_key(&key, repeat, &mut Config::default())
}

fn value_of(menu: &MenuState, wanted: &str) -> Option<String> {
    menu.all_rows(&Config::default())
        .into_iter()
        .find_map(|row| match row {
            Row::Item {
                label,
                value: Some(value),
                ..
            } if label == wanted => Some(value.into_owned()),
            _ => None,
        })
}

// Spec (config-menu): six static rows between Tools and Approval, each with
// its own kind and a distinct key path.
#[test]
fn the_eight_rows_sit_between_tools_and_approval_in_order() {
    let labels: Vec<_> = TOOLS_SECTION.items.iter().map(|i| i.label).collect();
    let tools = labels.iter().position(|l| *l == "Tools").unwrap();
    let rows: Vec<_> = ROWS.iter().map(|(label, _)| *label).collect();
    assert_eq!(labels[tools + 1..tools + 9], rows[..]);
    assert_eq!(labels[tools + 9], "Approval");
}

#[test]
fn each_row_is_found_by_its_own_kind_and_key_paths_are_distinct() {
    let mut paths = Vec::new();
    for (label, toggle) in ROWS {
        let item = TOOLS_SECTION
            .items
            .iter()
            .find(|i| i.label == label)
            .unwrap();
        assert!(
            matches!(&item.kind, ItemKind::Draft(c) if c.key() == toggle.key()),
            "{label}"
        );
        paths.push(format!("ai.tools.{}", toggle.key()));
    }
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), 8);
}

#[test]
fn navigation_goes_tools_then_the_eight_rows_then_approval() {
    let mut m = on("Tools");
    for (label, _) in ROWS {
        press(&mut m, 'j');
        assert_eq!(selected_label(&m), label);
    }
    press(&mut m, 'j');
    assert_eq!(selected_label(&m), "Approval");
}

#[test]
fn every_row_reads_off_by_default_and_needs_the_ai_section() {
    let m = open();
    for (label, toggle) in ROWS {
        let want = if toggle.default_on() { "on" } else { "off" };
        assert_eq!(value_of(&m, label).as_deref(), Some(want), "{label}");
    }
    let plain = MenuState::open(&Config::default());
    assert_eq!(value_of(&plain, "Write"), None);
}

#[test]
fn every_cycle_key_toggles_the_draft_and_emits_nothing() {
    for (label, toggle) in ROWS {
        for code in [
            KeyCode::Char('l'),
            KeyCode::Right,
            KeyCode::Char(' '),
            KeyCode::Enter,
            KeyCode::Char('h'),
            KeyCode::Left,
        ] {
            let mut m = on(label);
            let first = toggle.default_on();
            assert_eq!(send(&mut m, code, false), MenuCommand::None, "{code:?}");
            assert_eq!(m.ai_draft().toggle(toggle), !first, "{label} {code:?}");
            let shown = if first { "off" } else { "on" };
            assert_eq!(value_of(&m, label).as_deref(), Some(shown));
            send(&mut m, code, false);
            assert_eq!(m.ai_draft().toggle(toggle), first, "{label} back {code:?}");
        }
    }
}

#[test]
fn toggling_one_row_leaves_the_others_and_the_live_config_alone() {
    let mut m = on("Write");
    let mut config = Config::default();
    m.on_key(&ch('l'), false, &mut config);
    assert_eq!(config, Config::default());
    for toggle in ToolToggle::ALL {
        assert_eq!(
            m.ai_draft().toggle(toggle),
            toggle == ToolToggle::Write || toggle == ToolToggle::IssueDraft
        );
    }
    assert!(m.ai_draft().tools_enabled());
}

#[test]
fn an_enter_repeat_is_ignored() {
    let mut m = on("Exec");
    assert_eq!(send(&mut m, KeyCode::Enter, true), MenuCommand::None);
    assert!(!m.ai_draft().toggle(ToolToggle::Exec));
}

// Spec (config-persistence): only the keys that differ are saved.
#[test]
fn only_a_changed_toggle_is_an_edit_and_it_is_that_key_alone() {
    let live = Config::default();
    let mut m = on("Git write");
    assert_eq!(m.edits(&live), vec![]);
    press(&mut m, 'l');
    assert_eq!(
        m.edits(&live),
        vec![ConfigEdit::toggle(ToolToggle::GitWrite, true)]
    );
    press(&mut m, 'l');
    assert_eq!(m.edits(&live), vec![], "back to the open value");
}

#[test]
fn several_changed_toggles_are_edits_in_row_order_before_approval() {
    let live = Config::default();
    let mut m = on("Exec");
    press(&mut m, 'l');
    m.goto("Search");
    press(&mut m, 'l');
    m.goto("Approval");
    press(&mut m, 'l');
    let keys: Vec<_> = m.edits(&live).iter().map(|e| e.key).collect();
    assert_eq!(keys, ["search", "exec", "approval"]);
}

// Spec (config-menu): Write, Exec and GitWrite show a one-line caution.
#[test]
fn only_the_rows_that_change_files_or_run_code_carry_a_caution() {
    for (label, toggle) in ROWS {
        let m = on(label);
        let risky = matches!(
            toggle,
            ToolToggle::Write | ToolToggle::Exec | ToolToggle::GitWrite
        );
        // The Git and GitHub rows have a line of their own (below); the
        // other rows carry the caution only when risky.
        let has_line = risky || matches!(toggle, ToolToggle::Git | ToolToggle::Github);
        assert_eq!(m.caution().is_some(), has_line, "{label}");
    }
    // Its own hint: GitHub only reads, so the "change files" caution is untrue.
    let hint = on("GitHub").caution().unwrap();
    assert_ne!(Some(hint), on("Write").caution());
    assert_eq!(hint, "Issues and PRs in chat, or /github; locks auto-run");
    assert!(hint.is_ascii() && hint.len() <= 44 + 8, "{hint}");
    // #973 (S3): the git rows say what reaches the workers.
    let git = on("Git").caution().unwrap();
    assert_eq!(git, "Reads status, diff, log; workers get it too");
    let git_write = on("Git write").caution().unwrap();
    assert_eq!(
        git_write,
        "Changes files; workers may commit, delete branches"
    );
    for line in [git, git_write] {
        assert!(line.is_ascii() && line.len() <= 44 + 8, "{line}");
    }
    assert_eq!(on("Tools").caution(), None);
    // The Approval row says what `y` does in each mode.
    let approval = on("Approval").caution().unwrap();
    assert_eq!(
        approval,
        "ask: y runs; run: safe reads alone, rest y; per chat"
    );
    assert!(
        approval.is_ascii() && approval.len() <= 44 + 8,
        "{approval}"
    );
    let line = on("Write").caution().unwrap();
    assert!(!line.contains('\n') && line.len() <= 44, "{line}");
}

// Design D18: the Exec row says why commands will be refused when the system
// has no Landlock jail. The reason is a short note next to the value.
fn exec_on(sandbox: Option<bool>) -> MenuState {
    let mut m = open();
    if let Some(sandbox) = sandbox {
        m = m.with_sandbox(sandbox);
    }
    m.goto("Exec");
    send(&mut m, KeyCode::Char(' '), false);
    m
}

#[test]
fn the_exec_row_says_it_needs_the_linux_sandbox_when_there_is_no_jail() {
    let m = exec_on(Some(false));
    assert_eq!(
        value_of(&m, "Exec").as_deref(),
        Some("on · needs Linux sandbox")
    );
}

#[test]
fn the_exec_row_is_plain_with_a_jail_or_before_the_system_is_known() {
    for sandbox in [Some(true), None] {
        assert_eq!(value_of(&exec_on(sandbox), "Exec").as_deref(), Some("on"));
    }
}

#[test]
fn the_reason_shows_only_while_exec_is_on_and_only_on_its_row() {
    let mut m = exec_on(Some(false));
    send(&mut m, KeyCode::Char(' '), false);
    assert_eq!(value_of(&m, "Exec").as_deref(), Some("off"));
    assert_eq!(value_of(&m, "Write").as_deref(), Some("off"));
    m.goto("Write");
    send(&mut m, KeyCode::Char(' '), false);
    assert_eq!(value_of(&m, "Write").as_deref(), Some("on"));
}
