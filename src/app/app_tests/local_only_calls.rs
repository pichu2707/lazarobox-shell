//! Local only, S5: the calls that start on their own or that a model starts
//! are off while the mode is on (local-only-mode, Auto and model calls are
//! off). The saved `[updates] check` and `[ai.tools] github` stay as they are.

use super::chat_live::{composer, type_text};
use super::github_grant::{grant, tools_app};
use super::run_pane::chat;
use super::tool_approval::pending;
use super::*;
use crate::core::ai::chat::Entry;
use crate::core::ai::chat::engine::CallId;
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

const GITHUB_CANCELLED: &str = "/github cancelled: GitHub tools are off while local only is on";

fn folder_of(a: &App) -> std::path::PathBuf {
    chat(a, id2()).origin_cwd().expect("a folder").to_path_buf()
}

fn probe_reply(a: &mut App) -> Vec<Effect> {
    let folder = folder_of(a);
    a.update(AppEvent::OriginProbed {
        pane: id2(),
        folder,
        dialog: true,
        repo: crate::core::ai::tools::github::GhRepo::Found(
            crate::core::ai::tools::github::slug_of("https://github.com/o/r.git").unwrap(),
        ),
    })
}

/// The `/github` dialog is open in chat 2.
fn open_dialog(a: &mut App) {
    type_text(a, "/github");
    a.update(super::chat_live::plain(KeyCode::Enter));
    probe_reply(a);
    assert!(pending(a).is_some(), "control: the dialog is open");
    NOW_MS.with(|n| n.set(n.get() + 1_000));
}

fn save_local_only(a: &mut App, on: bool) -> Vec<Effect> {
    let mut draft = a.ai.clone();
    draft.set_local_only(on);
    a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
    a.input = InputMode::Menu;
    a.update(AppEvent::ConfigSaved)
}

#[test]
fn y_in_an_open_dialog_refuses_once_the_mode_is_on() {
    let mut a = tools_app();
    open_dialog(&mut a);
    a.ai.set_local_only(true);
    a.update(key('y'));
    assert!(!chat(&a, id2()).github_granted());
    assert_eq!(pending(&a), None);
    assert!(
        lines(&a).iter().any(|l| l == GITHUB_CANCELLED),
        "{:?}",
        lines(&a)
    );
}

#[test]
fn a_save_turning_the_mode_on_ends_grants_dialogs_and_probes_and_keeps_the_session() {
    let mut a = tools_app();
    grant(&mut a, id2());
    let (turn, _) = super::github_grant::send(&mut a);
    assert!(chat(&a, id2()).tool_session(), "control: a live session");
    let effects = save_local_only(&mut a, true);
    assert!(!chat(&a, id2()).github_granted());
    assert!(
        !effects.contains(&Effect::EndToolSession(id2())),
        "{effects:?}"
    );
    assert!(chat(&a, id2()).tool_session(), "the session lives on");
    assert!(
        lines(&a)
            .iter()
            .any(|l| l == "GitHub tools are off because local only was turned on"),
        "{:?}",
        lines(&a)
    );
    super::github_grant::finish(&mut a, turn);

    let mut a = tools_app();
    open_dialog(&mut a);
    save_local_only(&mut a, true);
    assert_eq!(pending(&a), None);
    assert!(
        lines(&a).iter().any(|l| l == GITHUB_CANCELLED),
        "{:?}",
        lines(&a)
    );
}

// One save turning the mode on runs S4's stop of the cloud turn in flight and
// S5's GitHub grant cleanup together.
#[test]
fn one_save_turning_the_mode_on_stops_the_cloud_turn_and_ends_the_github_grant() {
    let mut a = tools_app();
    grant(&mut a, id2());
    a.update(AppEvent::EnginesDetected(super::chat_live::detection(&[
        "llama3:8b",
        "gpt-oss:120b-cloud",
    ])));
    a.ai.set(
        crate::core::ai::config::Task::Chat,
        crate::core::ai::config::Assignment {
            engine: Some("ollama".into()),
            model: Some("gpt-oss:120b-cloud".into()),
        },
    );
    let (_turn, _) = super::github_grant::send(&mut a);
    let effects = save_local_only(&mut a, true);
    assert!(effects.contains(&Effect::LocalOnly(true)), "{effects:?}");
    assert!(effects.contains(&Effect::ChatCancel(id2())), "{effects:?}");
    assert!(
        lines(&a)
            .iter()
            .any(|l| l == "local only is on: the ollama turn was stopped"),
        "{:?}",
        lines(&a)
    );
    assert!(!chat(&a, id2()).github_granted());
    assert!(
        lines(&a)
            .iter()
            .any(|l| l == "GitHub tools are off because local only was turned on"),
        "{:?}",
        lines(&a)
    );
}

#[test]
fn a_probe_reply_after_the_save_opens_no_dialog_and_probing_is_cleared() {
    let mut a = tools_app();
    type_text(&mut a, "/github");
    a.update(super::chat_live::plain(KeyCode::Enter));
    assert!(a.github_probing.contains_key(&id2()), "control: probing");
    save_local_only(&mut a, true);
    assert!(a.github_probing.is_empty());
    assert_eq!(probe_reply(&mut a), vec![]);
    assert_eq!(pending(&a), None);
}

#[test]
fn a_grant_does_not_come_back_after_an_off_on_off_cycle() {
    let mut a = tools_app();
    grant(&mut a, id2());
    save_local_only(&mut a, true);
    save_local_only(&mut a, false);
    assert!(!chat(&a, id2()).github_granted());
    assert!(!a.offered_families(id2()).contains(Family::Github));
}

#[test]
fn a_save_turning_the_mode_off_queues_a_detection_after_the_flag() {
    let mut a = launched(80, 25);
    save_local_only(&mut a, true);
    a.detecting = false;
    let effects = save_local_only(&mut a, false);
    let flag = effects.iter().position(|e| *e == Effect::LocalOnly(false));
    let detect = effects.iter().position(|e| *e == Effect::DetectEngines);
    assert!(flag.is_some() && detect > flag, "{effects:?}");
    a.detecting = false;
    let on = save_local_only(&mut a, true);
    assert!(!on.contains(&Effect::DetectEngines), "{on:?}");
}

#[test]
fn the_startup_star_check_and_the_prompt_are_off_under_the_mode() {
    let mut a = App::new(80, 24);
    assert!(a.star_check_on(), "control: on by default");
    a.ai.set_local_only(true);
    assert!(!a.star_check_on());
    assert!(a.config.star_notice, "the saved value is not rewritten");
    let mut a = tools_app();
    a.update(AppEvent::StarChecked(crate::core::star::Due::Ask {
        gh: true,
    }));
    assert!(a.star_prompt(id2()).is_some(), "control: the prompt shows");
    a.ai.set_local_only(true);
    assert_eq!(a.star_prompt(id2()), None);
    assert_eq!(a.update(key('g')), vec![]);
}

#[test]
fn a_save_turning_the_mode_on_leaves_a_pending_local_approval_answerable() {
    use super::tool_approval::{announce, live, run};
    let (mut a, turn) = live();
    a.ai.set_toggle(ToolToggle::Github, true);
    if let Some(chat) = a.panes.get_mut(&id2()).and_then(PaneState::chat_mut) {
        chat.set_tool_session(true);
    }
    announce(&mut a, turn, 7, run("ls"));
    assert!(pending(&a).is_some(), "control: the approval waits");
    let effects = save_local_only(&mut a, true);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::EndToolSession(_))),
        "{effects:?}"
    );
    assert!(pending(&a).is_some(), "the approval is untouched");
    assert!(chat(&a, id2()).tool_session());
    let answered = a.update(key('y'));
    assert!(
        answered.iter().any(|e| matches!(
            e,
            Effect::AutoRun {
                call: CallId(7),
                ..
            }
        )),
        "{answered:?}"
    );
}
