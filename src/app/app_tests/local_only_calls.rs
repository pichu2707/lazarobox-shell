//! Local only, S5: the calls that start on their own or that a model starts
//! are off while the mode is on (local-only-mode, Auto and model calls are
//! off). The saved `[updates] check` and `[ai.tools] github` stay as they are.

use super::chat_live::{composer, type_text};
use super::github_grant::{grant, tools_app};
use super::run_pane::chat;
use super::tool_approval::pending;
use super::*;
use crate::core::ai::chat::Entry;
use crate::core::ai::config::{AiConfig, ToolToggle};
use crate::core::ai::picker::InstallAsk;
use crate::core::ai::tools::registry::Family;

const GITHUB_OFF: &str = "GitHub tools are off while local only is on";

fn local_only_app() -> App {
    let mut a = tools_app();
    a.ai.set_local_only(true);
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
fn github_command_refuses_with_the_text_and_probes_nothing() {
    let mut a = local_only_app();
    type_text(&mut a, "/github");
    let effects = a.update(super::chat_live::plain(KeyCode::Enter));
    assert_eq!(effects, vec![]);
    assert!(lines(&a).iter().any(|l| l == GITHUB_OFF), "{:?}", lines(&a));
    assert_eq!(composer(&a), "");
    assert_eq!(pending(&a), None);
}

#[test]
fn the_github_family_is_not_offered_even_with_the_saved_toggle_or_a_grant() {
    let mut a = tools_app();
    a.ai.set_toggle(ToolToggle::Github, true);
    assert!(a.offered_families(id2()).contains(Family::Github));
    a.ai.set_local_only(true);
    assert!(!a.offered_families(id2()).contains(Family::Github));
    assert!(a.ai.toggle(ToolToggle::Github), "the saved key is kept");
    a.ai.set_toggle(ToolToggle::Github, false);
    grant(&mut a, id2());
    assert!(!a.offered_families(id2()).contains(Family::Github));
}

#[test]
fn the_github_hint_is_not_probed_for_under_local_only() {
    let mut a = tools_app();
    a.github_probed.clear();
    assert!(a.probe_hint(id2()).is_some(), "control: the mode is off");
    let mut a = local_only_app();
    a.github_probed.clear();
    assert_eq!(a.probe_hint(id2()), None);
    assert_eq!(a.probe_hints(), vec![]);
}

#[test]
fn the_effective_update_check_is_the_saved_one_and_not_local_only() {
    let mut a = App::new(80, 24);
    assert!(a.update_check_on());
    a.ai.set_local_only(true);
    assert!(!a.update_check_on());
    assert!(a.config.update_check, "the saved value is not rewritten");
    a.config.update_check = false;
    a.ai.set_local_only(false);
    assert!(!a.update_check_on());
}

#[test]
fn the_newer_llama_server_build_is_not_asked_for_under_local_only() {
    let mut a = App::new(80, 24);
    a.ai.set_local_only(true);
    assert_eq!(a.install_effects(InstallAsk::CheckNewer), vec![]);
    a.ai.set_local_only(false);
    assert_eq!(
        a.install_effects(InstallAsk::CheckNewer),
        vec![Effect::Install(InstallAsk::CheckNewer)],
        "the refusal did not use up the once-per-run ask"
    );
}

fn local_only_effects(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::LocalOnly(_)))
        .collect()
}

#[test]
fn a_save_that_changes_the_mode_tells_the_runtime() {
    let mut a = launched(80, 25);
    let save = |a: &mut App, draft: AiConfig| {
        a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
        a.input = InputMode::Menu;
        a.update(AppEvent::ConfigSaved)
    };
    let mut on = a.ai.clone();
    on.set_local_only(true);
    assert_eq!(
        local_only_effects(&save(&mut a, on)),
        [&Effect::LocalOnly(true)]
    );
    let same = a.ai.clone();
    assert_eq!(
        local_only_effects(&save(&mut a, same)),
        Vec::<&Effect>::new()
    );
    let mut off = a.ai.clone();
    off.set_local_only(false);
    assert_eq!(
        local_only_effects(&save(&mut a, off)),
        [&Effect::LocalOnly(false)]
    );
}
