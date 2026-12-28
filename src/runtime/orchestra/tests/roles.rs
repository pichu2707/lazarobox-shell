//! A model per orchestrator role (#765) on the run: each internal worker runs
//! on its role's model and the rows and requests say so.

use super::*;

const ASSIGNED: [(Task, &str, &str); 8] = [
    (Task::Orchestrate, "claude", "opus"),
    (Task::Code, "codex", "default"),
    (Task::Review, "codex", "default"),
    (Task::ImplementCode, "claude", "code-role"),
    (Task::RiskLens, "claude", "risk-role"),
    (Task::ReliabilityLens, "claude", "reliability-role"),
    (Task::Refuter, "claude", "refuter-role"),
    (Task::Corrector, "claude", "corrector-role"),
];

fn roles_roster(assigned: &[(Task, &str, &str)]) -> Roster {
    let engines = vec![
        found("claude", &[]),
        found("codex", &[]),
        found("ollama", &["llama3:8b"]),
    ];
    roster(assigned, engines, JAIL)
}

fn model_of(requests: &[ChatRequest], by: impl Fn(&ChatRequest) -> bool) -> Vec<String> {
    (requests.iter().filter(|r| by(r)))
        .map(|r| format!("{}>{}", r.engine, r.model.as_deref().unwrap_or("default")))
        .collect()
}

fn notices(lab: &mut Lab) -> Vec<String> {
    (lab.sent().into_iter())
        .filter_map(|event| match event {
            OrchestraEvent::Notice { text } => Some(text),
            _ => None,
        })
        .collect()
}

/// (kind, row, model) of each worker row the pane got.
fn workers(events: &[OrchestraEvent]) -> Vec<(Task, Task, String)> {
    let mut rows: Vec<_> = (events.iter())
        .filter_map(|event| match event {
            OrchestraEvent::Worker(row) => {
                Some((row.kind, row.row, row.model.clone().unwrap_or_default()))
            }
            _ => None,
        })
        .collect();
    rows.dedup();
    rows
}

async fn reviewed_on(roster: Roster) -> (Lab, RunId) {
    let lab = lab_with(Script::By(blocker_then_fixed), |m, home| RunManager {
        scratch: |_| false,
        restage: Some(restaged_differently),
        diff: Some(staged_text),
        ..tooled(m, home)
    });
    let (run, handle) = lab.begin(lab.scope(roster, &[])).unwrap();
    handle.call(spawn(Task::Code, "write a")).await;
    lab.seen.first().await;
    let changes = lock_change();
    let assessment = handle.assess(run, &changes);
    let done = handle.review(run, WorkerId(1), changes, assessment, Answered::Granted);
    let ended = timeout(Duration::from_secs(10), done).await;
    assert!(ended.expect("the review ended").is_ok());
    (lab, run)
}

#[tokio::test]
async fn each_role_runs_on_its_own_model() {
    let (mut lab, _run) = reviewed_on(roles_roster(&ASSIGNED)).await;
    let requests = lab.seen.requests();
    assert_eq!(model_of(&requests[..1], |_| true), ["claude>code-role"]);
    let mut lenses = model_of(&requests, is_lens);
    lenses.sort();
    assert_eq!(lenses, ["claude>reliability-role", "claude>risk-role"]);
    assert_eq!(
        model_of(&requests, is_correction),
        ["claude>corrector-role"]
    );
    assert!(
        model_of(&requests, is_refuter)
            .iter()
            .all(|m| m == "claude>refuter-role")
    );
    // The worker rows name the models really used.
    let shown = workers(&lab.sent());
    for (kind, row, model) in [
        (Task::Code, Task::ImplementCode, "code-role"),
        (Task::Review, Task::RiskLens, "risk-role"),
        (Task::Review, Task::ReliabilityLens, "reliability-role"),
        (Task::Review, Task::Refuter, "refuter-role"),
        (Task::Code, Task::Corrector, "corrector-role"),
    ] {
        let want = (kind, row, model.to_owned());
        assert!(shown.contains(&want), "{model}: {shown:?}");
    }
}

#[tokio::test]
async fn without_role_keys_every_worker_runs_on_its_task() {
    let (lab, _run) = reviewed_on(roles_roster(&ASSIGNED[..3])).await;
    let requests = lab.seen.requests();
    assert!(requests.len() > 3);
    assert_eq!(
        model_of(&requests, |_| true),
        vec!["codex>default"; requests.len()]
    );
}

#[tokio::test]
async fn an_unusable_role_model_is_said_when_its_worker_starts() {
    let mut assigned = ASSIGNED[..3].to_vec();
    assigned[1] = (Task::Code, "ollama", "llama3:8b");
    assigned.push((Task::ImplementCode, "ollama", "absent:1b"));
    let mut lab = lab_with(Script::By(quiet), |m, home| RunManager {
        scratch: |_| false,
        ..tooled(m, home)
    });
    let (run, handle) = lab.begin(lab.scope(roles_roster(&assigned), &[])).unwrap();
    handle.call(spawn(Task::Code, "write a")).await;
    handle.call(spawn(Task::Code, "write b")).await;
    lab.seen.first().await;
    let found = lab.manager.on_run(pane(), run, |live| {
        live.run.spec(WorkerId(1)).unwrap().engine.clone()
    });
    assert_eq!(found.as_deref(), Some("ollama"));
    let lines = notices(&mut lab);
    let said = lines.iter().filter(|l| l.starts_with("implement-code: "));
    assert_eq!(said.count(), 1, "{lines:?}");
}

#[tokio::test]
async fn a_rule_that_arrives_mid_run_is_said_for_a_cloud_role() {
    let mut lab = lab_with(Script::By(quiet), |m, home| RunManager {
        scratch: |_| false,
        ..tooled(m, home)
    });
    let (_run, _handle) = lab.begin(lab.scope(roles_roster(&ASSIGNED), &[])).unwrap();
    let mut local = ASSIGNED[..3].to_vec();
    local[2] = (Task::Review, "ollama", "llama3:8b");
    local.push((Task::RiskLens, "ollama", "absent:1b"));
    lab.manager
        .local_only_on(pane(), roles_roster(&local), |_, _| false);
    let lines = notices(&mut lab);
    assert!(
        lines.iter().any(|l| l.starts_with("risk-lens: ")),
        "{lines:?}"
    );
}

#[tokio::test]
async fn a_run_starts_on_the_coordinator_row_not_on_orchestrate() {
    let lab = lab_with(Script::By(quiet), tooled);
    let only_coordinator = [(Task::Coordinator, "claude", "opus")];
    assert!(
        lab.begin(lab.scope(roles_roster(&only_coordinator), &[]))
            .is_ok()
    );
    let stopped = [
        (Task::Orchestrate, "claude", "opus"),
        (Task::Coordinator, "ollama", "absent:1b"),
    ];
    let why = lab.begin(lab.scope(roles_roster(&stopped), &[])).err();
    assert!(why.is_some_and(|why| why.starts_with("coordinator: ")));
}

/// What a review of one `code` change says about where its diff goes.
async fn diff_goes_to(assigned: &[(Task, &str, &str)]) -> Vec<String> {
    let (mut lab, _run) = reviewed_on(roles_roster(assigned)).await;
    let said = format!("{:?}", lab.sent());
    said.match_indices("the staged diff goes to ")
        .map(|(at, lead)| {
            let rest = &said[at + lead.len()..];
            rest[..rest.find('"').unwrap_or(rest.len())].to_owned()
        })
        .collect()
}

const LENSES: [Task; 4] = [
    Task::RiskLens,
    Task::ResilienceLens,
    Task::ReadabilityLens,
    Task::ReliabilityLens,
];

fn base(code: &'static str, review: &'static str) -> Vec<(Task, &'static str, &'static str)> {
    vec![
        (Task::Orchestrate, "claude", "opus"),
        (Task::Code, code, "default"),
        (Task::Review, review, "default"),
    ]
}

// The diff is said for the model really used, once per engine.
#[tokio::test]
async fn the_refuter_says_where_the_diff_goes_without_a_row_of_its_own() {
    let mut assigned = base("codex", "claude");
    assigned.extend(LENSES.map(|lens| (lens, "codex", "default")));
    let said = diff_goes_to(&assigned).await;
    assert_eq!(said, ["claude>default"]);
}

#[tokio::test]
async fn the_corrector_says_where_the_diff_goes_without_a_row_of_its_own() {
    let mut assigned = base("claude", "codex");
    assigned.push((Task::ImplementCode, "codex", "default"));
    let said = diff_goes_to(&assigned).await;
    assert_eq!(said, ["claude>default"]);
}

#[tokio::test]
async fn a_role_row_on_another_engine_says_where_the_diff_goes() {
    for role in [Task::RiskLens, Task::Refuter, Task::Corrector] {
        let mut assigned = base("codex", "codex");
        assigned.push((role, "claude", "own"));
        let said = diff_goes_to(&assigned).await;
        assert_eq!(said, ["claude>own"], "{}", role.id());
    }
}

// The reviewers, the refuter and the correction share one engine: said once.
#[tokio::test]
async fn the_diff_line_is_said_once_for_an_engine() {
    let mut assigned = base("claude", "claude");
    assigned.push((Task::ImplementCode, "codex", "default"));
    assigned.push((Task::Refuter, "claude", "own"));
    let said = diff_goes_to(&assigned).await;
    assert_eq!(said, ["claude>default"]);
}
