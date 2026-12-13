use super::*;
use crate::core::ai::{
    EngineState, ServerPorts,
    config::Assignment,
    jail::{Backend, JailOff, JailSupport},
};

const JAIL: JailSupport = JailSupport::Available {
    backend: Backend::Landlock,
    abi: 6,
};
const NO_JAIL: JailSupport = JailSupport::Unavailable(JailOff::NoBackend);

fn cfg(task: Task, engine: Option<&str>, model: Option<&str>) -> AiConfig {
    let mut cfg = AiConfig::default();
    cfg.set(
        task,
        Assignment {
            engine: engine.map(str::to_owned),
            model: model.map(str::to_owned),
        },
    );
    cfg
}

fn state(id: &'static str, status: Status, models: &[&str]) -> EngineState {
    EngineState {
        binary: None,
        id,
        status,
        models: models.iter().map(|m| (*m).to_owned()).collect(),
        version: None,
        model_labels: Vec::new(),
        diagnostics: Default::default(),
    }
}

fn detected(states: Vec<EngineState>) -> Detection {
    Detection {
        engines: states,
        ..Default::default()
    }
}

fn ready(engine: &str, model: Option<&str>) -> Availability {
    Availability::Ready {
        engine: engine.to_owned(),
        model: model.map(str::to_owned),
    }
}

#[test]
fn a_listed_model_on_an_available_server_is_ready() {
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("llama3:8b"))
    );
}

#[test]
fn chat_falls_back_to_general() {
    let c = cfg(Task::General, Some("claude"), Some("sonnet"));
    let d = detected(vec![state("claude", Status::Available, &[])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("claude", Some("sonnet"))
    );
}

#[test]
fn nothing_assigned_is_unassigned_even_before_detection() {
    let c = AiConfig::default();
    assert_eq!(availability(&c, None, JAIL), Availability::Unassigned);
    let d = detected(vec![]);
    assert_eq!(availability(&c, Some(&d), JAIL), Availability::Unassigned);
}

#[test]
fn no_detection_yet_is_checking() {
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    assert_eq!(availability(&c, None, JAIL), Availability::Checking);
}

#[test]
fn an_engine_that_is_not_available_is_undetected_with_its_status() {
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![state("ollama", Status::NotInstalled, &[])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "ollama".into(),
            status: "not installed".into()
        }
    );
    let d = detected(vec![state("ollama", Status::NotRunning, &[])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "ollama".into(),
            status: "not running".into()
        }
    );
}

#[test]
fn a_failed_detection_run_is_undetected_unknown() {
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "ollama".into(),
            status: "unknown".into()
        }
    );
}

#[test]
fn an_engine_with_no_adapter_is_unsupported_even_when_available() {
    let c = cfg(Task::Chat, Some("nope"), Some("default"));
    let d = detected(vec![state("nope", Status::Available, &[])]);
    for detection in [Some(&d), None] {
        assert_eq!(
            availability(&c, detection, JAIL),
            Availability::Unsupported {
                engine: "nope".into()
            }
        );
    }
}

#[test]
fn codex_and_gemini_need_a_jail() {
    for id in ["codex", "gemini"] {
        let c = cfg(Task::Chat, Some(id), Some("default"));
        let d = detected(vec![state(
            if id == "codex" { "codex" } else { "gemini" },
            Status::Available,
            &[],
        )]);
        assert_eq!(
            availability_with(&c, Some(&d), NO_JAIL, &[], &|_| true),
            Availability::NoJail {
                engine: id.into(),
                reason: JailOff::NoBackend.text_required(),
            }
        );
        assert_eq!(
            availability_with(&c, Some(&d), JAIL, &[], &|_| true),
            ready(id, Some("default"))
        );
    }
}

#[test]
fn the_no_jail_reason_names_the_kernel_abi() {
    let c = cfg(Task::Chat, Some("codex"), Some("default"));
    let d = detected(vec![state("codex", Status::Available, &[])]);
    let old_kernel = JailSupport::Unavailable(JailOff::NoLandlock(2));
    assert_eq!(
        availability(&c, Some(&d), old_kernel),
        Availability::NoJail {
            engine: "codex".into(),
            reason: "Landlock ABI 3+ needed (Linux 6.2); this kernel has ABI 2".into()
        }
    );
}

#[test]
fn engines_without_an_adapter_are_unsupported_whatever_the_jail() {
    for id in ["nope"] {
        let c = cfg(Task::Chat, Some(id), Some("default"));
        let d = detected(vec![state(id, Status::Available, &["default"])]);
        for jail in [NO_JAIL, JAIL] {
            assert_eq!(
                availability(&c, Some(&d), jail),
                Availability::Unsupported { engine: id.into() },
                "{id}"
            );
        }
    }
}

#[test]
fn codex_is_ready_with_a_jail_and_no_jail_otherwise() {
    let c = cfg(Task::Chat, Some("codex"), Some("default"));
    let d = detected(vec![state("codex", Status::Available, &[])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("codex", Some("default"))
    );
    assert_eq!(
        availability(&c, Some(&d), NO_JAIL),
        Availability::NoJail {
            engine: "codex".into(),
            reason:
                "the CLI jail needs Linux or macOS; on this system use claude or Ollama for chat"
                    .into()
        }
    );
}

#[test]
fn gemini_is_ready_with_a_jail_and_no_jail_otherwise() {
    let c = cfg(Task::Chat, Some("gemini"), Some("default"));
    let d = detected(vec![state("gemini", Status::Available, &[])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("gemini", Some("default"))
    );
    assert_eq!(
        availability(&c, Some(&d), NO_JAIL),
        Availability::NoJail {
            engine: "gemini".into(),
            reason:
                "the CLI jail needs Linux or macOS; on this system use claude or Ollama for chat"
                    .into()
        }
    );
}

#[test]
fn claude_runs_without_a_jail() {
    let c = cfg(Task::Chat, Some("claude"), Some("sonnet"));
    let d = detected(vec![state("claude", Status::Available, &[])]);
    assert_eq!(
        availability(&c, Some(&d), NO_JAIL),
        ready("claude", Some("sonnet"))
    );
}

#[test]
fn a_cli_whose_manual_check_failed_is_gated_off() {
    let c = cfg(Task::Chat, Some("codex"), Some("default"));
    let d = detected(vec![state("codex", Status::Available, &[])]);
    assert_eq!(
        availability_with(&c, Some(&d), JAIL, &["codex"], &|_| true),
        Availability::GatedOff {
            engine: "codex".into()
        }
    );
    assert_eq!(
        availability_with(&c, Some(&d), JAIL, &["gemini"], &|_| true),
        ready("codex", Some("default"))
    );
    assert_eq!(
        availability_with(&c, Some(&d), JAIL, &[], &|_| true),
        ready("codex", Some("default")),
        "nothing is gated off yet"
    );
}

#[test]
fn a_server_needs_a_model() {
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    for model in [None, Some("")] {
        let c = cfg(Task::Chat, Some("ollama"), model);
        assert_eq!(
            availability(&c, Some(&d), JAIL),
            Availability::NoModel {
                engine: "ollama".into()
            }
        );
    }
}

#[test]
fn a_model_that_is_not_listed_needs_a_download() {
    let c = cfg(Task::Chat, Some("ollama"), Some("old:7b"));
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::ModelMissing {
            engine: "ollama".into(),
            model: "old:7b".into()
        }
    );
}

// llama.cpp cannot download a model: a name the server does not serve is a
// naming mismatch (`--alias`), never a download.
#[test]
fn a_llamacpp_model_under_another_served_name_is_not_served() {
    let c = cfg(Task::Chat, Some("llamacpp"), Some("qwen"));
    let d = detected(vec![state(
        "llamacpp",
        Status::Available,
        &["/models/qwen2.5-7b.gguf"],
    )]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::ModelNotServed {
            engine: "llamacpp".into(),
            model: "qwen".into(),
            served: vec!["/models/qwen2.5-7b.gguf".into()],
            port: 8080,
        }
    );
}

#[test]
fn a_llamacpp_alias_equal_to_the_model_is_ready() {
    let c = cfg(Task::Chat, Some("llamacpp"), Some("qwen"));
    let d = detected(vec![state("llamacpp", Status::Available, &["qwen"])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("llamacpp", Some("qwen"))
    );
}

#[test]
fn a_llamacpp_port_override_reaches_the_not_served_state() {
    let c = cfg(Task::Chat, Some("llamacpp"), Some("qwen"))
        .with_servers(ServerPorts::default().with("llamacpp", 39080));
    let d = detected(vec![state("llamacpp", Status::Available, &[])]);
    assert!(matches!(
        availability(&c, Some(&d), JAIL),
        Availability::ModelNotServed { port: 39080, ref served, .. } if served.is_empty()
    ));
}

#[test]
fn latest_is_equivalent_to_the_bare_name_both_ways() {
    let d = detected(vec![state("ollama", Status::Available, &["llama3:latest"])]);
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3"));
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("llama3"))
    );
    let d = detected(vec![state("ollama", Status::Available, &["llama3"])]);
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:latest"));
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("llama3:latest"))
    );
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    assert!(matches!(
        availability(&c, Some(&d), JAIL),
        Availability::ModelMissing { .. }
    ));
}

#[test]
fn it_never_switches_engine() {
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let before = c.clone();
    let d = detected(vec![
        state("ollama", Status::NotRunning, &[]),
        state("claude", Status::Available, &[]),
    ]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "ollama".into(),
            status: "not running".into()
        }
    );
    assert_eq!(c, before);
}

#[test]
fn every_catalog_engine_has_an_adapter() {
    let without: Vec<_> = CATALOG
        .iter()
        .filter(|e| !has_adapter(e.id))
        .map(|e| e.id)
        .collect();
    assert_eq!(without, Vec::<&str>::new());
}

fn opencode_at(version: Option<&str>) -> Detection {
    let mut opencode = state("opencode", Status::Available, &[]);
    opencode.version = version.map(str::to_owned);
    detected(vec![opencode])
}

#[test]
fn an_opencode_two_is_ready_with_a_jail_and_never_without() {
    let c = cfg(Task::Chat, Some("opencode"), Some("default"));
    assert_eq!(
        availability(&c, Some(&opencode_at(Some("opencode v2.2.2"))), JAIL),
        ready("opencode", Some("default"))
    );
    assert!(matches!(
        availability(&c, Some(&opencode_at(Some("opencode v2.2.2"))), NO_JAIL),
        Availability::NoJail { .. }
    ));
}

#[test]
fn an_opencode_that_is_not_two_is_refused_with_its_version() {
    let c = cfg(Task::Chat, Some("opencode"), Some("default"));
    for (line, shown) in [
        (Some("1.17.13"), "1.17.13"),
        (Some("opencode v3.0.0"), "3.0.0"),
        (None, "unknown"),
        (Some("version unknown"), "unknown"),
    ] {
        for jail in [JAIL, NO_JAIL] {
            assert_eq!(
                availability(&c, Some(&opencode_at(line)), jail),
                Availability::UnsupportedVersion {
                    engine: "opencode".into(),
                    version: shown.into(),
                },
                "{line:?}"
            );
        }
    }
}

#[test]
fn the_version_gate_of_opencode_is_its_alone() {
    let c = cfg(Task::Chat, Some("codex"), Some("default"));
    let mut codex = state("codex", Status::Available, &[]);
    codex.version = Some("codex-cli 1.0.0".into());
    assert_eq!(
        availability(&c, Some(&detected(vec![codex])), JAIL),
        ready("codex", Some("default"))
    );
}

fn claude_at(version: Option<&str>) -> Detection {
    let mut claude = state("claude", Status::Available, &[]);
    claude.version = version.map(str::to_owned);
    detected(vec![claude])
}

#[test]
fn a_claude_below_the_minimum_is_outdated_and_never_ready() {
    let c = cfg(Task::Chat, Some("claude"), Some("sonnet"));
    for jail in [JAIL, NO_JAIL] {
        assert_eq!(
            availability(&c, Some(&claude_at(Some("2.1.258 (Claude Code)"))), jail),
            Availability::Outdated {
                engine: "claude".into(),
                version: "2.1.258".into(),
            }
        );
    }
}

#[test]
fn a_claude_at_the_minimum_or_newer_is_ready() {
    let c = cfg(Task::Chat, Some("claude"), Some("sonnet"));
    for line in ["2.1.259 (Claude Code)", "2.1.302 (Claude Code)"] {
        assert_eq!(
            availability(&c, Some(&claude_at(Some(line))), JAIL),
            ready("claude", Some("sonnet")),
            "{line}"
        );
    }
}

#[test]
fn a_claude_with_no_known_version_fails_open_and_is_ready() {
    let c = cfg(Task::Chat, Some("claude"), Some("sonnet"));
    for version in [None, Some("version unknown"), Some("2.1")] {
        assert_eq!(
            availability(&c, Some(&claude_at(version)), JAIL),
            ready("claude", Some("sonnet")),
            "{version:?}"
        );
    }
}

// The gate is claude's alone: another CLI's version number means something else.
#[test]
fn an_old_looking_version_of_another_cli_is_not_gated() {
    let c = cfg(Task::Chat, Some("codex"), Some("default"));
    let mut codex = state("codex", Status::Available, &[]);
    codex.version = Some("codex-cli 0.1.0".into());
    assert_eq!(
        availability(&c, Some(&detected(vec![codex])), JAIL),
        ready("codex", Some("default"))
    );
}

fn managed_cfg(model: Option<&str>) -> AiConfig {
    cfg(Task::Chat, Some("llamacpp"), model).with_managed(crate::core::ai::config::ManagedServer {
        model: "/m/q.gguf".into(),
    })
}

// Spec: A managed llama-server starts on the first turn (chat gate).
#[test]
fn a_managed_llamacpp_that_is_installed_is_ready_running_or_not() {
    for status in [Status::NotRunning, Status::Available] {
        // A running llama-server lists its model by path, never by the
        // assigned name: llama-server ignores the name anyway.
        let d = detected(vec![state("llamacpp", status, &["/m/q.gguf"])]);
        assert_eq!(
            availability(&managed_cfg(Some("qwen2.5")), Some(&d), JAIL),
            ready("llamacpp", Some("qwen2.5"))
        );
        assert_eq!(
            availability(&managed_cfg(None), Some(&d), NO_JAIL),
            ready("llamacpp", Some("/m/q.gguf"))
        );
    }
}

// Spec: A managed llama-server starts on the first turn (not installed).
#[test]
fn a_managed_llamacpp_that_is_not_installed_is_still_undetected() {
    let d = detected(vec![state("llamacpp", Status::NotInstalled, &[])]);
    assert!(matches!(
        availability(&managed_cfg(Some("qwen2.5")), Some(&d), JAIL),
        Availability::Undetected { .. }
    ));
}

// Verifier A8: the managed shortcut returns before the jail and gated-off
// checks. That is right only while neither applies to llamacpp; adding it to
// either list must move the shortcut after those checks.
#[test]
fn the_managed_shortcut_skips_no_check_that_applies_to_llamacpp() {
    let skipped = "the managed shortcut in availability_with would skip this check";
    assert!(!JAIL_REQUIRED.contains(&"llamacpp"), "{skipped}");
    assert!(!GATED_OFF.contains(&"llamacpp"), "{skipped}");
}

// Spec: A managed llama-server is opt-in (chat gate unchanged without it).
#[test]
fn an_unmanaged_llamacpp_that_is_not_running_is_stopped() {
    let c = cfg(Task::Chat, Some("llamacpp"), Some("qwen2.5"));
    let d = detected(vec![state("llamacpp", Status::NotRunning, &[])]);
    assert!(matches!(
        availability(&c, Some(&d), JAIL),
        Availability::Stopped { .. }
    ));
}

#[test]
fn a_jail_required_cli_whose_layout_is_refused_is_not_ready() {
    let c = cfg(Task::Chat, Some("codex"), None);
    let mut codex = state("codex", Status::Available, &["default"]);
    codex.diagnostics.jail = Some("…/bin is run and written".to_owned());
    codex.diagnostics.jail_full = Some("codex (standalone) cannot be isolated".to_owned());
    let d = detected(vec![codex]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Refused {
            engine: "codex".to_owned(),
            reason: "codex (standalone) cannot be isolated".to_owned(),
        }
    );
}

#[test]
fn a_claude_with_a_jail_note_still_runs_bare() {
    let c = cfg(Task::Chat, Some("claude"), None);
    let mut claude = state("claude", Status::Available, &["default"]);
    claude.diagnostics.jail = Some("no Landlock".to_owned());
    let d = detected(vec![claude]);
    assert_eq!(availability(&c, Some(&d), JAIL), ready("claude", None));
}

#[test]
fn another_task_resolves_its_own_engine_and_chat_is_unchanged() {
    let mut c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    c.set(
        Task::Summarize,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("tiny".into()),
        },
    );
    let d = detected(vec![state(
        "ollama",
        Status::Available,
        &["llama3:8b", "tiny"],
    )]);
    assert_eq!(
        availability_for(Task::Summarize, &c, Some(&d), JAIL),
        ready("ollama", Some("tiny"))
    );
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("llama3:8b"))
    );
}

#[test]
fn an_unassigned_task_inherits_general_and_a_missing_model_is_not_ready() {
    let mut c = cfg(Task::General, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    assert_eq!(
        availability_for(Task::Summarize, &c, Some(&d), JAIL),
        ready("ollama", Some("llama3:8b"))
    );
    c.set(
        Task::Summarize,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("gone".into()),
        },
    );
    assert!(matches!(
        availability_for(Task::Summarize, &c, Some(&d), JAIL),
        Availability::ModelMissing { .. }
    ));
}

// Characterization (agent-orchestrator / Disabled offers no tools): with the
// orchestrator gate at its default (off), the chat resolution is what 0.18.0
// gave. Written before `availability_for` and unchanged by it.
#[test]
fn chat_availability_with_the_gate_off_matches_0_18_0() {
    let rows: [(&str, AiConfig, Option<Detection>, JailSupport); 7] = [
        ("nothing assigned", AiConfig::default(), None, JAIL),
        (
            "general fallback",
            cfg(Task::General, Some("claude"), Some("sonnet")),
            Some(detected(vec![state("claude", Status::Available, &[])])),
            JAIL,
        ),
        (
            "server model listed",
            cfg(Task::Chat, Some("ollama"), Some("llama3:8b")),
            Some(detected(vec![state(
                "ollama",
                Status::Available,
                &["llama3:8b"],
            )])),
            JAIL,
        ),
        (
            "server model missing",
            cfg(Task::Chat, Some("ollama"), Some("llama3:8b")),
            Some(detected(vec![state("ollama", Status::Available, &["m2"])])),
            JAIL,
        ),
        (
            "no jail",
            cfg(Task::Chat, Some("gemini"), Some("default")),
            Some(detected(vec![state("gemini", Status::Available, &[])])),
            NO_JAIL,
        ),
        (
            "engine down",
            cfg(Task::Chat, Some("ollama"), Some("llama3:8b")),
            Some(detected(vec![state("ollama", Status::NotRunning, &[])])),
            JAIL,
        ),
        (
            "still checking",
            cfg(Task::Chat, Some("claude"), None),
            None,
            JAIL,
        ),
    ];
    let shown: Vec<String> = rows
        .iter()
        .map(|(name, c, d, jail)| format!("{name}: {:?}", availability(c, d.as_ref(), *jail)))
        .collect();
    insta::assert_snapshot!("chat_availability_gate_off", shown.join("\n"));
}

fn two(tasks: &[(Task, &str, &str)]) -> AiConfig {
    let mut c = AiConfig::default();
    for (task, engine, model) in tasks {
        c.set(
            *task,
            Assignment {
                engine: Some((*engine).to_owned()),
                model: Some((*model).to_owned()),
            },
        );
    }
    c
}

// Spec (chat-engines): Availability per task.
#[test]
fn availability_is_computed_for_the_task_asked_not_always_chat() {
    let c = two(&[
        (Task::Chat, "claude", "sonnet"),
        (Task::Review, "gemini", "default"),
    ]);
    let d = detected(vec![
        state("claude", Status::Available, &[]),
        state("gemini", Status::Available, &[]),
    ]);
    assert_eq!(
        availability_for(Task::Chat, &c, Some(&d), NO_JAIL),
        ready("claude", Some("sonnet"))
    );
    assert!(matches!(
        availability_for(Task::Review, &c, Some(&d), NO_JAIL),
        Availability::NoJail { ref engine, .. } if engine == "gemini"
    ));
    // The chat wrapper is the Chat task, byte for byte.
    assert_eq!(
        availability(&c, Some(&d), NO_JAIL),
        availability_for(Task::Chat, &c, Some(&d), NO_JAIL)
    );
}

// Spec (chat-engines): No fallback engine.
#[test]
fn an_unavailable_task_engine_never_borrows_the_one_of_chat() {
    let c = two(&[
        (Task::Chat, "claude", "sonnet"),
        (Task::Review, "ollama", "llama3:8b"),
    ]);
    let before = c.clone();
    let d = detected(vec![
        state("claude", Status::Available, &[]),
        state("ollama", Status::NotRunning, &[]),
    ]);
    assert_eq!(
        availability_for(Task::Review, &c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "ollama".into(),
            status: "not running".into()
        }
    );
    assert_eq!(c, before, "Assignment never changed");
    assert_eq!(
        availability_for(Task::Chat, &c, Some(&d), JAIL),
        ready("claude", Some("sonnet"))
    );
}

// Spec (ai-task-models): Fallback to general, Orchestrate falls back.
#[test]
fn an_unassigned_task_resolves_through_general() {
    let c = two(&[(Task::General, "claude", "opus")]);
    let d = detected(vec![state("claude", Status::Available, &[])]);
    for task in [Task::Orchestrate, Task::Code, Task::Summarize] {
        assert_eq!(
            availability_for(task, &c, Some(&d), JAIL),
            ready("claude", Some("opus")),
            "{task:?}"
        );
    }
    assert_eq!(
        availability_for(Task::Orchestrate, &AiConfig::default(), Some(&d), JAIL),
        Availability::Unassigned
    );
}

// Spec (ai-task-models): Worker kind uses its own row, Summarize row is used.
#[test]
fn each_worker_kind_uses_its_own_row() {
    let c = two(&[
        (Task::Review, "codex", "default"),
        (Task::Code, "claude", "sonnet"),
        (Task::Summarize, "claude", "haiku"),
        (Task::Chat, "ollama", "llama3:8b"),
    ]);
    let d = detected(vec![
        state("codex", Status::Available, &[]),
        state("claude", Status::Available, &[]),
        state("ollama", Status::Available, &["llama3:8b"]),
    ]);
    let got = |task| availability_for(task, &c, Some(&d), JAIL);
    assert_eq!(got(Task::Review), ready("codex", Some("default")));
    assert_eq!(got(Task::Code), ready("claude", Some("sonnet")));
    assert_eq!(got(Task::Summarize), ready("claude", Some("haiku")));
    assert_eq!(got(Task::Chat), ready("ollama", Some("llama3:8b")));
}

// Spec (ai-task-models): Server model must be detected, Empty server model,
// CLI model not validated, for a task other than chat.
#[test]
fn the_model_rules_hold_for_every_task() {
    let d = detected(vec![
        state("ollama", Status::Available, &["m2"]),
        state("claude", Status::Available, &[]),
    ]);
    let missing = two(&[(Task::Code, "ollama", "m1")]);
    assert_eq!(
        availability_for(Task::Code, &missing, Some(&d), JAIL),
        Availability::ModelMissing {
            engine: "ollama".into(),
            model: "m1".into()
        }
    );
    let empty = two(&[(Task::Code, "ollama", "")]);
    assert_eq!(
        availability_for(Task::Code, &empty, Some(&d), JAIL),
        Availability::NoModel {
            engine: "ollama".into()
        }
    );
    let listed = two(&[(Task::Code, "ollama", "m2")]);
    assert_eq!(
        availability_for(Task::Code, &listed, Some(&d), JAIL),
        ready("ollama", Some("m2"))
    );
    let cli = two(&[(Task::Orchestrate, "claude", "custom-x")]);
    assert_eq!(
        availability_for(Task::Orchestrate, &cli, Some(&d), JAIL),
        ready("claude", Some("custom-x"))
    );
}

fn local_only_cfg(task: Task, engine: Option<&str>, model: Option<&str>) -> AiConfig {
    let mut c = cfg(task, engine, model);
    c.set_local_only(true);
    c
}

fn refused(engine: &str) -> Availability {
    Availability::LocalOnly {
        engine: engine.to_owned(),
        model: None,
        by: LocalOnlySource::User,
    }
}

// Spec (local-only-mode): every cloud CLI is refused for every task, right
// after `Unassigned`, before the adapter and detection checks.
#[test]
fn local_only_refuses_every_cloud_cli_for_every_task() {
    for task in Task::ALL {
        for engine in ["claude", "codex", "gemini", "opencode"] {
            let c = local_only_cfg(task, Some(engine), Some("m"));
            assert_eq!(
                availability_for(task, &c, None, JAIL),
                refused(engine),
                "{task:?} {engine}"
            );
            let d = detected(vec![state(
                CATALOG.iter().find(|e| e.id == engine).unwrap().id,
                Status::Available,
                &[],
            )]);
            assert_eq!(
                availability_for(task, &c, Some(&d), NO_JAIL),
                refused(engine),
                "{task:?} {engine} detected"
            );
        }
    }
}

#[test]
fn local_only_keeps_unassigned_first_and_inherits_from_general() {
    let c = local_only_cfg(Task::Chat, None, None);
    assert_eq!(availability(&c, None, JAIL), Availability::Unassigned);
    let c = local_only_cfg(Task::General, Some("codex"), Some("default"));
    assert_eq!(availability(&c, None, JAIL), refused("codex"));
}

#[test]
fn local_only_leaves_local_servers_as_they_are() {
    let mut c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    let off = availability(&c, Some(&d), JAIL);
    c.set_local_only(true);
    assert_eq!(availability(&c, Some(&d), JAIL), off);
    assert_eq!(off, ready("ollama", Some("llama3:8b")));
}

fn refused_model(model: &str) -> Availability {
    Availability::LocalOnly {
        engine: "ollama".to_owned(),
        model: Some(model.to_owned()),
        by: LocalOnlySource::User,
    }
}

// Spec (local-only-mode, Ollama cloud models are refused): the model is the
// cloud part; the engine stays local.
#[test]
fn local_only_refuses_an_ollama_cloud_model_by_name_for_every_task() {
    for model in ["gpt-oss:120b-cloud", "qwen3-coder:cloud", "GLM-4.6-CLOUD"] {
        for task in Task::ALL {
            let c = local_only_cfg(task, Some("ollama"), Some(model));
            let d = detected(vec![state("ollama", Status::Available, &[model])]);
            assert_eq!(
                availability_for(task, &c, Some(&d), JAIL),
                refused_model(model),
                "{task:?} {model}"
            );
            assert_eq!(
                availability_for(task, &c, None, JAIL),
                refused_model(model),
                "{task:?} {model} before detection"
            );
        }
    }
    // The mode off: as today.
    let c = cfg(Task::Chat, Some("ollama"), Some("gpt-oss:120b-cloud"));
    let d = detected(vec![state(
        "ollama",
        Status::Available,
        &["gpt-oss:120b-cloud"],
    )]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("gpt-oss:120b-cloud"))
    );
}

#[test]
fn local_only_refuses_a_model_the_daemon_marks_remote_even_renamed() {
    let c = local_only_cfg(Task::Chat, Some("ollama"), Some("mine"));
    let mut d = detected(vec![state("ollama", Status::Available, &["mine"])]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("ollama", Some("mine"))
    );
    d.model_facts = vec![crate::core::ai::ModelFacts {
        engine: "ollama",
        name: "mine".to_owned(),
        params: None,
        digest: None,
        tools: crate::core::ai::marks::Tools::Unknown,
        window: None,
        cloud: true,
    }];
    assert_eq!(availability(&c, Some(&d), JAIL), refused_model("mine"));
}

#[test]
fn local_only_keeps_no_model_first_and_never_judges_other_engines_by_name() {
    let c = local_only_cfg(Task::Chat, Some("ollama"), None);
    let d = detected(vec![state("ollama", Status::Available, &["a"])]);
    assert!(matches!(
        availability(&c, Some(&d), JAIL),
        Availability::NoModel { .. }
    ));
    let c = local_only_cfg(Task::Chat, Some("llamacpp"), Some("x-cloud.gguf"));
    let d = detected(vec![state(
        "llamacpp",
        Status::Available,
        &["x-cloud.gguf"],
    )]);
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        ready("llamacpp", Some("x-cloud.gguf"))
    );
}

fn cloud_facts(name: &str) -> crate::core::ai::ModelFacts {
    crate::core::ai::ModelFacts {
        engine: "ollama",
        name: name.to_owned(),
        params: None,
        digest: None,
        tools: crate::core::ai::marks::Tools::Unknown,
        window: None,
        cloud: true,
    }
}

#[test]
fn local_only_refuses_a_remote_model_assigned_without_its_latest_tag_or_in_another_case() {
    for assigned in ["mine", "Mine", "MINE:Latest"] {
        let c = local_only_cfg(Task::Chat, Some("ollama"), Some(assigned));
        let mut d = detected(vec![state("ollama", Status::Available, &["mine:latest"])]);
        d.model_facts = vec![cloud_facts("mine:latest")];
        assert_eq!(
            availability(&c, Some(&d), JAIL),
            refused_model(assigned),
            "{assigned}"
        );
    }
}

#[test]
fn the_refusal_check_is_one_function_for_availability_and_work_in_flight() {
    let on = local_only_cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    for (engine, model, refused) in [
        ("claude", None, true),
        ("opencode", Some("m"), true),
        ("ollama", Some("gpt-oss:120b-cloud"), true),
        ("ollama", Some("GPT-OSS:Cloud"), true),
        ("ollama", Some("llama3:8b"), false),
        ("ollama", None, false),
        ("ollama", Some(""), false),
        ("llamacpp", Some("x-cloud.gguf"), false),
    ] {
        assert_eq!(
            refused_by_local_only(&on, None, engine, model),
            refused,
            "{engine} {model:?}"
        );
    }
    let off = AiConfig::default();
    assert!(!refused_by_local_only(&off, None, "claude", None));
}

fn with_local(status: Status, local: &[&str]) -> Detection {
    Detection {
        local_models: local.iter().map(std::path::PathBuf::from).collect(),
        ..detected(vec![state("llamacpp", status, &[])])
    }
}

fn adoptable(model: &str, file: &str) -> Availability {
    Availability::Adoptable {
        engine: "llamacpp".to_owned(),
        model: model.to_owned(),
        file: std::path::PathBuf::from(file),
    }
}

// Owner decision 2026-12-08: a selected model that matches exactly one local
// GGUF is adoptable: the turn adopts it, so it can start it. It is never
// `Ready` before that, so no caller can send at a dead port.
#[test]
fn an_unmanaged_llamacpp_with_one_gguf_matching_by_stem_is_adoptable() {
    let d = with_local(
        Status::NotRunning,
        &["/m/qwen2.5-0.5b-instruct-q2_k.gguf", "/m/other.gguf"],
    );
    let c = cfg(
        Task::Chat,
        Some("llamacpp"),
        Some("qwen2.5-0.5b-instruct-q2_k"),
    );
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        adoptable(
            "qwen2.5-0.5b-instruct-q2_k",
            "/m/qwen2.5-0.5b-instruct-q2_k.gguf"
        )
    );
}

#[test]
fn an_unmanaged_llamacpp_with_a_full_path_or_split_first_part_is_adoptable() {
    let d = with_local(Status::NotRunning, &["/m/big-00001-of-00003.gguf"]);
    for model in ["/m/big-00001-of-00003.gguf", "big", "big-00001-of-00003"] {
        let c = cfg(Task::Chat, Some("llamacpp"), Some(model));
        assert_eq!(
            availability(&c, Some(&d), JAIL),
            adoptable(model, "/m/big-00001-of-00003.gguf"),
            "{model}"
        );
    }
}

#[test]
fn a_model_named_in_other_case_or_with_the_suffix_is_adoptable() {
    let d = with_local(Status::NotRunning, &["/m/Qwen-Q2_K.gguf"]);
    for model in ["qwen-q2_k", "qwen-q2_k.gguf"] {
        let c = cfg(Task::Chat, Some("llamacpp"), Some(model));
        assert_eq!(
            availability(&c, Some(&d), JAIL),
            adoptable(model, "/m/Qwen-Q2_K.gguf"),
            "{model}"
        );
    }
}

// Several matches or none: nothing to start. With local files the guidance
// says to pick one in the menu; with none, to start the server by hand.
#[test]
fn an_ambiguous_or_missing_match_is_not_adopted_and_knows_if_files_exist() {
    let c = cfg(Task::Chat, Some("llamacpp"), Some("q"));
    for (local, any) in [
        (&["/a/q.gguf", "/b/q.gguf"][..], true),
        (&["/m/other.gguf"][..], true),
        (&[][..], false),
    ] {
        let d = with_local(Status::NotRunning, local);
        let want = Availability::Stopped {
            engine: "llamacpp".into(),
            port: 8080,
            local_models: any,
        };
        assert_eq!(availability(&c, Some(&d), JAIL), want, "{local:?}");
    }
}

#[test]
fn a_gguf_is_not_adopted_when_llama_server_is_not_installed() {
    let d = with_local(Status::NotInstalled, &["/m/q.gguf"]);
    let c = cfg(Task::Chat, Some("llamacpp"), Some("q"));
    assert_eq!(
        availability(&c, Some(&d), JAIL),
        Availability::Undetected {
            engine: "llamacpp".into(),
            status: "not installed".into(),
        }
    );
}

// A managed llama-server serves one model: a task whose model names another
// local GGUF is not ready (it would silently run on the served one).
#[test]
fn a_managed_llamacpp_with_a_model_naming_another_gguf_is_not_ready() {
    let d = with_local(Status::NotRunning, &["/m/a.gguf", "/m/b.gguf"]);
    let managed = |model| {
        cfg(Task::Chat, Some("llamacpp"), Some(model)).with_managed(
            crate::core::ai::config::ManagedServer {
                model: std::path::PathBuf::from("/m/a.gguf"),
            },
        )
    };
    assert_eq!(
        availability(&managed("b"), Some(&d), JAIL),
        Availability::OtherModel {
            engine: "llamacpp".to_owned(),
            model: "b".to_owned(),
            serving: "a.gguf".to_owned(),
        }
    );
    for same in ["a", "/m/a.gguf", "unknown-alias"] {
        assert!(
            matches!(
                availability(&managed(same), Some(&d), JAIL),
                Availability::Ready { .. }
            ),
            "{same}"
        );
    }
}

fn project_rule(root: &str) -> LocalRule {
    local_rule(
        None,
        Some(LocalOnlySource::Project {
            root: root.to_owned(),
        }),
    )
}

// Spec (project-engine-policy, Project rule refuses cloud engines for that
// chat): the same check, with the rule of the chat as input, naming its source.
#[test]
fn a_project_rule_refuses_a_cloud_cli_for_every_task_and_names_the_source() {
    let rule = project_rule("/srv/acme");
    for task in Task::ALL {
        let c = cfg(task, Some("claude"), Some("m"));
        assert_eq!(
            availability_under(task, &c, &rule, None, JAIL),
            Availability::LocalOnly {
                engine: "claude".to_owned(),
                model: None,
                by: rule.by().cloned().unwrap(),
            },
            "{task:?}"
        );
    }
}

#[test]
fn a_project_rule_refuses_an_ollama_cloud_model_and_leaves_local_engines() {
    let rule = project_rule("/srv/acme");
    let c = cfg(Task::Chat, Some("ollama"), Some("gpt-oss:120b-cloud"));
    let d = detected(vec![state(
        "ollama",
        Status::Available,
        &["gpt-oss:120b-cloud"],
    )]);
    assert!(matches!(
        availability_under(Task::Chat, &c, &rule, Some(&d), JAIL),
        Availability::LocalOnly { model: Some(_), .. }
    ));
    let c = cfg(Task::Chat, Some("ollama"), Some("llama3:8b"));
    let d = detected(vec![state("ollama", Status::Available, &["llama3:8b"])]);
    assert_eq!(
        availability_under(Task::Chat, &c, &rule, Some(&d), JAIL),
        ready("ollama", Some("llama3:8b"))
    );
}

#[test]
fn a_project_rule_keeps_unassigned_first_and_no_rule_changes_nothing() {
    let rule = project_rule("/srv/acme");
    let none = cfg(Task::Chat, None, None);
    assert_eq!(
        availability_under(Task::Chat, &none, &rule, None, JAIL),
        Availability::Unassigned
    );
    let c = cfg(Task::Chat, Some("claude"), Some("m"));
    assert_eq!(
        availability_under(Task::Chat, &c, &LocalRule::off(), None, JAIL),
        availability_for(Task::Chat, &c, None, JAIL)
    );
    assert!(matches!(
        availability_for(Task::Chat, &c, None, JAIL),
        Availability::Unsupported { .. } | Availability::Checking
    ));
}

#[test]
fn the_global_switch_wins_the_source_when_both_apply() {
    let c = local_only_cfg(Task::Chat, Some("codex"), Some("m"));
    let rule = local_rule(
        Some(LocalOnlySource::User),
        Some(LocalOnlySource::Project {
            root: "/srv/acme".to_owned(),
        }),
    );
    assert_eq!(
        availability_under(Task::Chat, &c, &rule, None, JAIL),
        refused("codex")
    );
}
