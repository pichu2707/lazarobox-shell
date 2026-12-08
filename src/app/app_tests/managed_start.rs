//! A save that turns lazarobox's own llama-server on starts it at once, with
//! no restart (llamacpp-pick-model S4).

use std::path::PathBuf;

use super::*;
use crate::core::ai::config::{MANAGED_PORT, ManagedServer, Task};

fn managing(model: &str) -> AiConfig {
    let mut ai = AiConfig::default();
    ai.manage(PathBuf::from(model));
    ai
}

/// The menu saves `draft` over the app's current AI config.
fn save(a: &mut App, draft: AiConfig) -> Vec<Effect> {
    a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
    a.input = InputMode::Menu;
    a.update(AppEvent::ConfigSaved)
}

/// Adds an installed but stopped llama-server and `local` GGUF files to what
/// the app detected, and assigns `task` the model `model` on it.
pub(super) fn with_stopped_llamacpp(a: &mut App, task: Task, model: &str, local: &[&str]) {
    use crate::core::ai::{EngineState, Status, config::Assignment};
    a.ai.set(
        task,
        Assignment {
            engine: Some("llamacpp".into()),
            model: Some(model.into()),
        },
    );
    let mut found = a.engines.clone().unwrap_or_default();
    found.engines.push(EngineState {
        binary: None,
        id: "llamacpp",
        status: Status::NotRunning,
        models: Vec::new(),
        version: None,
        model_labels: Vec::new(),
        diagnostics: Default::default(),
    });
    found.local_models = local.iter().map(PathBuf::from).collect();
    a.update(AppEvent::EnginesDetected(found));
}

/// A run on an adoptable model saves the choice and starts the server before
/// the run goes out, never a bare send at a dead port.
pub(super) fn assert_adopts_before(effects: &[Effect], run: impl Fn(&Effect) -> bool) {
    let at = |want: &dyn Fn(&Effect) -> bool| effects.iter().position(want);
    let save = at(&|e| matches!(e, Effect::SaveConfig(_)));
    let start = at(&|e| matches!(e, Effect::StartManaged { .. }));
    let run = at(&run);
    assert!(
        matches!((save, start, run), (Some(s), Some(t), Some(r)) if s < t && t < r),
        "expected save, start, then the run: {effects:?}"
    );
}

fn starts(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::StartManaged { .. }))
        .collect()
}

#[test]
fn a_save_that_turns_the_managed_server_on_starts_it() {
    let mut a = launched(80, 25);
    let effects = save(&mut a, managing("/m/qwen.gguf"));
    assert_eq!(
        starts(&effects),
        [&Effect::StartManaged {
            model: PathBuf::from("/m/qwen.gguf"),
            port: MANAGED_PORT,
        }]
    );
    assert_eq!(a.notice(), Some("starting llama-server with qwen.gguf…"));
    assert_eq!(
        a.ai.managed(),
        Some(&ManagedServer {
            model: PathBuf::from("/m/qwen.gguf")
        })
    );
}

#[test]
fn another_model_restarts_it_on_its_own_port() {
    let mut a = launched(80, 25);
    let mut before = AiConfig::default()
        .with_servers(crate::core::ai::ServerPorts::default().with("llamacpp", 39080));
    before.manage(PathBuf::from("/m/a.gguf"));
    a.ai = before.clone();
    before.manage(PathBuf::from("/m/b.gguf"));
    let effects = save(&mut a, before);
    assert_eq!(
        starts(&effects),
        [&Effect::StartManaged {
            model: PathBuf::from("/m/b.gguf"),
            port: 39080,
        }]
    );
}

#[test]
fn a_save_that_leaves_the_managed_server_alone_starts_nothing() {
    let mut a = launched(80, 25);
    assert_eq!(
        starts(&save(&mut a, AiConfig::default())),
        Vec::<&Effect>::new()
    );
    a.ai = managing("/m/a.gguf");
    assert_eq!(
        starts(&save(&mut a, managing("/m/a.gguf"))),
        Vec::<&Effect>::new()
    );
    assert_eq!(a.notice(), None);
}

#[test]
fn a_started_server_is_detected_again_and_says_so() {
    let mut a = launched(80, 25);
    save(&mut a, managing("/m/qwen.gguf"));
    let effects = a.update(AppEvent::ManagedStarted(Ok(())));
    assert_eq!(effects, vec![Effect::RedetectEngines]);
    assert_eq!(a.notice(), Some("llama-server is ready"));
}

#[test]
fn a_failed_start_says_why_and_detects_nothing() {
    let mut a = launched(80, 25);
    save(&mut a, managing("/m/qwen.gguf"));
    let reason = "could not start llama-server: is it on the PATH?";
    let effects = a.update(AppEvent::ManagedStarted(Err(reason.to_owned())));
    assert_eq!(effects, vec![]);
    assert_eq!(a.notice(), Some(reason));
}

// Found by the independent verifier.

#[test]
fn a_cancelled_menu_starts_nothing_and_keeps_the_ai_config() {
    let mut a = launched(80, 25);
    a.menu = Some(MenuState::open(&a.config).with_ai(managing("/m/q.gguf"), a.engines.clone()));
    a.input = InputMode::Menu;
    let effects = a.close_menu(super::super::Outcome::Reverted);
    assert_eq!(starts(&effects), Vec::<&Effect>::new());
    assert_eq!(a.ai.managed(), None);
    assert_eq!(a.notice(), None);
}

#[test]
fn a_failed_save_starts_nothing() {
    let mut a = launched(80, 25);
    a.menu = Some(MenuState::open(&a.config).with_ai(managing("/m/q.gguf"), a.engines.clone()));
    a.input = InputMode::Menu;
    let effects = a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
    assert_eq!(starts(&effects), Vec::<&Effect>::new());
    assert_eq!(a.ai.managed(), None);
}

#[test]
fn a_failed_start_after_ready_does_not_redetect() {
    let mut a = launched(80, 25);
    let effects = a.update(AppEvent::ManagedStarted(Err(
        crate::runtime::chat::managed::REPLACED.to_owned(),
    )));
    assert_eq!(effects, vec![]);
}

fn idles(effects: &[Effect]) -> Vec<&Effect> {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ManagedIdle(_)))
        .collect()
}

// Spec S8: a save that changes the idle time hands it to the runtime at once.
#[test]
fn a_save_that_changes_the_idle_time_hands_it_to_the_runtime() {
    let mut a = launched(80, 25);
    let mut draft = a.ai.clone();
    draft.set_idle_minutes(30);
    let effects = save(&mut a, draft);
    assert_eq!(
        idles(&effects),
        [&Effect::ManagedIdle(Some(std::time::Duration::from_secs(
            30 * 60
        )))]
    );
    assert_eq!(a.ai.managed_options().idle_minutes, 30);
    let mut never = a.ai.clone();
    never.set_idle_minutes(0);
    assert_eq!(idles(&save(&mut a, never)), [&Effect::ManagedIdle(None)]);
    // Unchanged: nothing for the runtime.
    let same = a.ai.clone();
    assert_eq!(idles(&save(&mut a, same)), Vec::<&Effect>::new());
}

// Owner decision 2026-12-08: a turn whose selected llamacpp model names one
// local GGUF adopts it as the managed server, as a menu pick would.
mod adopt {
    use super::*;
    use crate::core::ai::{
        EngineState, Status,
        config::{Assignment, Task},
    };

    fn llamacpp(model: &str) -> AiConfig {
        let mut ai = AiConfig::default();
        ai.set(
            Task::Chat,
            Assignment {
                engine: Some("llamacpp".into()),
                model: Some(model.into()),
            },
        );
        ai.set_usage(crate::core::ai::config::UsageConfig::without_line());
        ai
    }

    fn stopped(local: &[&str]) -> Detection {
        Detection {
            engines: vec![EngineState {
                binary: None,
                id: "llamacpp",
                status: Status::NotRunning,
                models: Vec::new(),
                version: None,
                model_labels: Vec::new(),
                diagnostics: Default::default(),
            }],
            local_models: local.iter().map(PathBuf::from).collect(),
            ..Default::default()
        }
    }

    fn chat_on(model: &str, local: &[&str]) -> App {
        let mut a = launched(80, 25).with_ai(llamacpp(model));
        a.update(AppEvent::EnginesDetected(stopped(local)));
        press(&mut a, "c");
        a.update(super::super::orchestra_send::prompt_ready(
            super::super::chat_live::chat_id(),
        ));
        a
    }

    #[test]
    fn one_matching_gguf_is_adopted_saved_started_and_the_message_goes() {
        let mut a = chat_on("q", &["/m/q.gguf", "/m/other.gguf"]);
        let effects = super::super::chat_live::ask(&mut a, "hi");
        let [Effect::SaveConfig(edits), start, Effect::ChatSend { .. }] = effects.as_slice() else {
            panic!("expected save, start, send: {effects:?}");
        };
        let saved: Vec<_> = edits
            .iter()
            .map(|e| (e.table, e.key, e.value.as_ref()))
            .collect();
        assert_eq!(
            saved,
            [
                ("ai.servers.llamacpp", "managed", "true"),
                ("ai.servers.llamacpp", "model", "/m/q.gguf"),
            ]
        );
        assert_eq!(
            start,
            &Effect::StartManaged {
                model: PathBuf::from("/m/q.gguf"),
                port: MANAGED_PORT,
            }
        );
        assert_eq!(a.notice(), Some("starting llama-server with q.gguf…"));
        assert_eq!(
            a.ai.managed(),
            Some(&ManagedServer {
                model: PathBuf::from("/m/q.gguf")
            })
        );
        let ready = a.update(AppEvent::ManagedStarted(Ok(())));
        assert_eq!(ready, vec![Effect::RedetectEngines]);
        assert_eq!(a.notice(), Some("llama-server is ready"));
    }

    #[test]
    fn a_second_turn_starts_nothing_again() {
        let mut a = chat_on("q", &["/m/q.gguf"]);
        let first = super::super::chat_live::ask(&mut a, "hi");
        let Some(Effect::ChatSend { turn, .. }) = first.last() else {
            panic!("{first:?}");
        };
        a.update(super::super::chat_live::finish(*turn));
        let second = super::super::chat_live::ask(&mut a, "again");
        assert_eq!(starts(&second), Vec::<&Effect>::new());
        assert!(matches!(second.as_slice(), [Effect::ChatSend { .. }]));
    }

    #[test]
    fn several_matches_start_nothing_and_say_what_to_do() {
        let mut a = chat_on("q", &["/a/q.gguf", "/b/q.gguf"]);
        let effects = super::super::chat_live::ask(&mut a, "hi");
        assert_eq!(effects, vec![]);
        assert_eq!(a.ai.managed(), None);
        let text = a.chat_guidance(super::super::chat_live::chat_id()).unwrap();
        assert!(text.contains("llama-server is not running"), "{text}");
    }

    #[test]
    fn a_failed_config_write_is_shown_and_says_the_server_runs_for_this_session() {
        let mut a = chat_on("q", &["/m/q.gguf"]);
        super::super::chat_live::ask(&mut a, "hi");
        a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
        assert_eq!(
            a.notice(),
            Some(
                "could not save the llama.cpp model: save failed: disk full; \
                 llama-server starts for this session only"
            )
        );
    }

    fn open_menu(a: &mut App, draft: AiConfig) {
        a.menu = Some(MenuState::open(&a.config).with_ai(draft, a.engines.clone()));
        a.input = InputMode::Menu;
    }

    #[test]
    fn a_menu_opened_before_the_adoption_result_is_not_closed_by_it() {
        let mut a = chat_on("q", &["/m/q.gguf"]);
        super::super::chat_live::ask(&mut a, "hi");
        let draft = a.ai.clone();
        open_menu(&mut a, draft);
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu.is_some(), "the adoption's result is not the menu's");
        assert_eq!(a.input, InputMode::Menu);
    }

    #[test]
    fn an_adoption_failure_during_a_menu_save_is_not_the_menus_error() {
        let mut a = chat_on("q", &["/m/q.gguf"]);
        super::super::chat_live::ask(&mut a, "hi");
        open_menu(&mut a, managing("/m/z.gguf"));
        // What `request_save` records when the menu asks for a write.
        a.saves.push_back(SaveFor::Menu);
        // Results come back in order: the adoption's first.
        a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
        assert_eq!(a.menu.as_ref().and_then(|m| m.error()), None);
        assert!(
            a.notice()
                .is_some_and(|n| n.contains("starts for this session only")),
            "{:?}",
            a.notice()
        );
        a.update(AppEvent::ConfigSaved);
        assert!(a.menu.is_none(), "the menu's own save closes it");
    }

    #[test]
    fn an_orchestra_notice_save_in_flight_never_swallows_the_adoption_failure() {
        use super::super::chat_live::chat_id;
        let mut a = chat_on("q", &["/m/q.gguf"]);
        a.ai.orchestrator.enabled = true;
        a.orch_notice = Some(chat_id());
        let sent = super::super::chat_live::ask(&mut a, "hi");
        assert!(
            sent.iter().any(|e| matches!(e, Effect::SaveConfig(_))),
            "{sent:?}"
        );
        let_go();
        let accepted = a.update(super::super::chat_live::plain(KeyCode::Enter));
        assert!(
            accepted.iter().any(|e| matches!(e, Effect::SaveConfig(_))),
            "{accepted:?}"
        );
        a.update(AppEvent::ConfigSaveFailed("save failed: disk full".into()));
        assert!(
            a.notice()
                .is_some_and(|n| n.contains("starts for this session only")),
            "{:?}",
            a.notice()
        );
        assert!(
            a.ai.orchestrator.acknowledged,
            "the notice save did not fail"
        );
        a.update(AppEvent::ConfigSaved);
        // Nothing stays pending: a later failure with no menu is silent as before.
        a.notice = None;
        a.update(AppEvent::ConfigSaveFailed("save failed: later".into()));
        assert_eq!(a.notice(), None);
    }
}
