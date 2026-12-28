//! A model per orchestrator role (#765): the config keys, their fallbacks and
//! what the roster of a run resolves them to.

use std::{
    path::Path,
    time::{Duration, Instant},
};

use super::{
    RunId,
    brief::Brief,
    ledger::{Judgement, Verdict},
    run::WorkerEvent,
    run::{Roster, Run, UserChoice},
    steps::{Grant, Mark, Step},
    worker::ErrorClass,
};
use crate::core::ai::{
    Detection, EngineState, ModelFacts, Status,
    chat::{engine::Availability, guidance::guidance},
    config::{AiConfig, Assignment, LocalOnlySource, Task},
    jail::{Backend, JailSupport},
    marks::Tools,
};

const JAIL: JailSupport = JailSupport::Available {
    backend: Backend::Landlock,
    abi: 6,
};

/// The roles that fall back to a task, with that task.
const ROLES: [(Task, &str, Task); 9] = [
    (Task::Coordinator, "coordinator", Task::Orchestrate),
    (Task::ImplementCode, "implement-code", Task::Code),
    (Task::ImplementSimple, "implement-simple", Task::Simple),
    (Task::RiskLens, "risk-lens", Task::Review),
    (Task::ResilienceLens, "resilience-lens", Task::Review),
    (Task::ReadabilityLens, "readability-lens", Task::Review),
    (Task::ReliabilityLens, "reliability-lens", Task::Review),
    (Task::Refuter, "refuter", Task::Review),
    (Task::Corrector, "corrector", Task::Code),
];

fn asg(engine: &str, model: &str) -> Assignment {
    Assignment {
        engine: Some(engine.to_owned()),
        model: Some(model.to_owned()),
    }
}

fn config(assigned: &[(Task, &str, &str)]) -> AiConfig {
    let mut cfg = AiConfig::default();
    for (task, engine, model) in assigned {
        cfg.set(*task, asg(engine, model));
    }
    cfg
}

/// The models ollama lists as running on a remote host: one named like a
/// cloud model and one copied to another name.
const REMOTE: [&str; 2] = ["big:120b-cloud", "mycopy:7b"];

/// Claude and ollama with one local model and two cloud ones.
fn detection() -> Detection {
    let state = |id, models: &[&str]| EngineState {
        id,
        status: Status::Available,
        models: models.iter().map(|m| (*m).to_owned()).collect(),
        version: (id == "claude").then(|| "2.1.302".to_owned()),
        model_labels: Vec::new(),
        diagnostics: Default::default(),
        binary: None,
    };
    Detection {
        engines: vec![
            state("claude", &[]),
            state("ollama", &["llama3:8b", REMOTE[0], REMOTE[1]]),
        ],
        model_facts: REMOTE
            .map(|name| ModelFacts {
                engine: "ollama",
                name: name.to_owned(),
                params: None,
                digest: None,
                tools: Tools::Unknown,
                window: None,
                cloud: true,
            })
            .into(),
        ..Default::default()
    }
}

fn build(cfg: &AiConfig) -> Roster {
    let rule = crate::core::ai::chat::engine::global_rule(cfg);
    Roster::build(cfg, &rule, Some(&detection()), JAIL)
}

fn ready(roster: &Roster, task: Task) -> String {
    match roster.get(task) {
        Availability::Ready { engine, model } => {
            format!("{engine}>{}", model.as_deref().unwrap_or("default"))
        }
        other => panic!("{}: {other:?}", task.id()),
    }
}

#[test]
fn each_role_has_its_own_optional_key_and_falls_back_to_its_task() {
    for (role, id, parent) in ROLES {
        assert_eq!(role.id(), id);
        assert_eq!(role.table(), format!("ai.tasks.{id}"));
        assert_eq!(role.parent(), Some(parent), "{id}");
        assert!(role.removable(), "{id}");
        assert!(Task::ROLES.contains(&role), "{id}");
        assert!(!Task::SET_ALL.contains(&role), "{id}");
    }
}

// A file without the new keys behaves as before, for every role: with the
// parent task set, and with only the run default.
#[test]
fn a_config_without_role_keys_resolves_every_role_as_its_task() {
    let base = [(Task::General, "claude", "sonnet")];
    let tasks = [
        (Task::General, "claude", "sonnet"),
        (Task::Orchestrate, "claude", "opus"),
        (Task::Code, "claude", "haiku"),
        (Task::Simple, "ollama", "llama3:8b"),
        (Task::Review, "claude", "opus"),
    ];
    for cfg in [config(&base), config(&tasks)] {
        let roster = build(&cfg);
        for (role, id, parent) in ROLES {
            assert_eq!(cfg.resolve(role).0, cfg.resolve(parent).0, "{id}");
            assert_eq!(roster.get(role), roster.get(parent), "{id}");
            assert!(!roster.owns(role), "{id}");
            assert_eq!(roster.note(role), None, "{id}");
        }
    }
}

#[test]
fn a_role_reads_its_own_key_from_the_file() {
    for (role, id, _) in ROLES {
        let text = format!("[ai.tasks.{id}]\nengine = \"claude\"\nmodel = \"opus\"\n");
        let (_, ai, notice) = crate::core::config::Config::load_with_ai(Ok(text), None);
        assert_eq!(notice, None, "{id}");
        assert_eq!(ai.get(role), &asg("claude", "opus"), "{id}");
    }
}

#[test]
fn a_usable_role_runs_on_its_own_model() {
    for (role, id, parent) in ROLES {
        let cfg = config(&[
            (Task::General, "claude", "sonnet"),
            (role, "claude", "opus"),
        ]);
        let roster = build(&cfg);
        assert_eq!(ready(&roster, role), "claude>opus", "{id}");
        assert_eq!(ready(&roster, parent), "claude>sonnet", "{id}");
        assert!(roster.owns(role), "{id}");
    }
}

#[test]
fn an_unusable_role_model_says_so_and_runs_on_its_task() {
    for (engine, model) in [("ollama", "absent:1b"), ("nosuch", "x")] {
        for (role, id, parent) in ROLES {
            let cfg = config(&[
                (Task::General, "ollama", "llama3:8b"),
                (role, engine, model),
            ]);
            let roster = build(&cfg);
            assert_eq!(ready(&roster, role), "ollama>llama3:8b", "{id} {engine}");
            assert!(!roster.owns(role), "{id}");
            let note = roster.note(role).expect("never silent");
            assert!(note.starts_with(&format!("{id}: ")), "{note}");
            let used = format!("using {} instead (ollama \u{203a} llama3:8b)", parent.id());
            assert!(note.ends_with(&used), "{note}");
        }
    }
}

#[test]
fn local_only_wins_over_a_cloud_role() {
    for (role, id, _) in ROLES {
        let mut cfg = config(&[
            (Task::General, "ollama", "llama3:8b"),
            (role, "claude", "opus"),
        ]);
        cfg.set_local_only(true);
        let roster = build(&cfg);
        assert_eq!(ready(&roster, role), "ollama>llama3:8b", "{id}");
        assert!(roster.note(role).is_some(), "{id}");
    }
}

#[test]
fn a_project_rule_wins_over_a_cloud_role() {
    let cfg = config(&[
        (Task::General, "ollama", "llama3:8b"),
        (Task::RiskLens, "claude", "opus"),
    ]);
    let by = LocalOnlySource::Project { root: "/p".into() };
    let rule = crate::core::ai::config::local_rule(Some(by), None);
    let roster = Roster::build(&cfg, &rule, Some(&detection()), JAIL);
    assert_eq!(ready(&roster, Task::RiskLens), "ollama>llama3:8b");
}

#[test]
fn a_cloud_role_over_a_cloud_task_under_local_only_runs_nothing() {
    let mut cfg = config(&[
        (Task::General, "claude", "sonnet"),
        (Task::Refuter, "claude", "opus"),
    ]);
    cfg.set_local_only(true);
    let roster = build(&cfg);
    assert!(matches!(
        roster.get(Task::Refuter),
        Availability::LocalOnly { .. }
    ));
}

// A fallback never moves the content from a local model to a cloud engine, nor
// from one cloud provider to another: the role stops and says what to do.
#[test]
fn a_role_never_falls_back_to_more_exposure() {
    for (engine, model) in [
        ("ollama", "absent:1b"),
        ("codex", "default"),
        ("nosuch", "x"),
    ] {
        for (role, id, _) in ROLES {
            let cfg = config(&[(Task::General, "claude", "sonnet"), (role, engine, model)]);
            let roster = build(&cfg);
            let why = guidance(roster.get(role)).expect("stopped");
            // What to do comes first: a small pane cuts the end.
            let first = match engine {
                "ollama" => format!("download it (ollama pull {model})"),
                _ => format!("start {engine}"),
            };
            let action = format!("{id}: {first} or pick claude \u{203a} sonnet for it");
            assert!(why.starts_with(&action), "{why}");
            assert!(why.contains(&format!("{engine} \u{203a} {model}")), "{why}");
            assert!(why.contains("claude \u{203a} sonnet"), "{why}");
            assert!(why.contains("Ctrl+Space m"), "{why}");
            assert!(roster.owns(role), "{id}");
            assert_eq!(roster.note(role), None, "{id}");
        }
    }
}

fn run_on(assigned: &[(Task, &str, &str)]) -> Run {
    let mut run = Run::new(RunId(1), build(&config(assigned)), Duration::from_secs(60));
    run.close_steps_for_tests();
    run
}

#[test]
fn a_step_the_coordinator_closes_names_its_own_model() {
    let cfg = [
        (Task::General, "claude", "sonnet"),
        (Task::Coordinator, "claude", "opus"),
    ];
    let mut run = Run::new(RunId(1), build(&config(&cfg)), Duration::from_secs(60));
    let note = Judgement {
        verdict: Verdict::OnCourse,
        reason: "read".to_owned(),
        done: String::new(),
        left: String::new(),
        decisions: String::new(),
    };
    let mark = Mark::Grant(Grant::Implement);
    let done = run.handoff_step(Step::Authorize, mark, note).unwrap();
    assert_eq!(done.handoff.engine, "claude");
    assert_eq!(done.handoff.model.as_deref(), Some("opus"));
}

#[test]
fn a_simple_brief_runs_on_implement_simple() {
    let mut run = run_on(&[
        (Task::General, "claude", "sonnet"),
        (Task::ImplementSimple, "claude", "opus"),
    ]);
    let brief = Brief {
        goal: "add a flag".to_owned(),
        inputs: vec!["src/a.rs".to_owned()],
        outputs: Some(vec!["src/a.rs".to_owned()]),
        done_when: "it parses".to_owned(),
        out_of_scope: "docs".to_owned(),
        ..Brief::default()
    };
    let id = run
        .spawn_simple(Instant::now(), brief, Path::new("/work/app"))
        .unwrap();
    let spec = run.spec(id).unwrap();
    assert_eq!(spec.row, Task::ImplementSimple);
    assert_eq!(spec.model.as_deref(), Some("opus"));
}

// Queued workers follow a relaunch by the row they run on, not their kind.
#[test]
fn a_relaunch_resolves_again_the_queued_workers_of_the_same_row() {
    let before = [
        (Task::General, "claude", "sonnet"),
        (Task::ImplementCode, "claude", "opus"),
    ];
    let mut run = run_on(&before);
    let now = Instant::now();
    let failed = run.spawn(now, Task::Code, "a").unwrap();
    let same_row = run.spawn(now, Task::Code, "b").unwrap();
    let same_kind = run
        .spawn_role(now, Task::Code, Task::Corrector, "fix")
        .unwrap();
    let error = WorkerEvent::Failed {
        class: ErrorClass::Other,
        text: "boom".to_owned(),
    };
    run.on_event(now, failed, error);
    let after = [
        (Task::General, "claude", "haiku"),
        (Task::ImplementCode, "claude", "fable"),
    ];
    let choice = UserChoice::Relaunch(build(&config(&after)));
    run.decide(now, choice).unwrap();
    let model = |id| run.spec(id).unwrap().model.clone().unwrap_or_default();
    assert_eq!(model(same_row), "fable");
    assert_eq!(model(same_kind), "sonnet");
}

// Ollama's listing says which models are remote, whatever they are called.
#[test]
fn a_local_model_never_falls_back_to_an_ollama_cloud_model() {
    for remote in REMOTE {
        for (role, id, _) in ROLES {
            let cfg = config(&[
                (Task::General, "ollama", remote),
                (role, "ollama", "absent:1b"),
            ]);
            let why = guidance(build(&cfg).get(role)).expect("stopped");
            assert!(why.contains(remote), "{id}: {why}");
        }
    }
}

#[test]
fn an_author_on_a_renamed_cloud_model_is_not_cheap_and_a_reviewer_on_one_is_said() {
    let mut run = run_on(&[
        (Task::General, "ollama", "mycopy:7b"),
        (Task::Review, "ollama", "llama3:8b"),
    ]);
    let id = run.spawn(Instant::now(), Task::Code, "a").unwrap();
    assert!(!run.cheap(id));
    let mut run = run_on(&[
        (Task::General, "ollama", "llama3:8b"),
        (Task::Review, "ollama", "mycopy:7b"),
    ]);
    let id = run.spawn(Instant::now(), Task::Code, "a").unwrap();
    assert!(run.cheap(id));
    let (_, line) = run.diff_line(id, Task::Review).expect("said");
    assert!(line.ends_with("ollama>mycopy:7b"), "{line}");
}

#[test]
fn the_roster_of_a_run_adopts_the_coordinator_local_gguf() {
    let mut found = detection();
    found.engines.push(EngineState {
        id: "llamacpp",
        status: Status::NotRunning,
        models: Vec::new(),
        version: None,
        model_labels: Vec::new(),
        diagnostics: Default::default(),
        binary: None,
    });
    found.local_models = vec!["/m/q.gguf".into()];
    let cfg = config(&[
        (Task::General, "claude", "sonnet"),
        (Task::Coordinator, "llamacpp", "q"),
    ]);
    let rule = crate::core::ai::chat::engine::global_rule(&cfg);
    let roster = Roster::build(&cfg, &rule, Some(&found), JAIL);
    assert!(matches!(
        roster.get(Task::Coordinator),
        Availability::Adoptable { .. }
    ));
}
