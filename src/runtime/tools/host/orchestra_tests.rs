//! The host in an orchestrated turn: the role toolset filter in `execute`
//! and the orchestration calls routed to the run manager.

// What only the Linux-only tests use is dead code elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(dead_code, unused_imports))]

use std::{sync::Mutex, time::Duration};

use serde_json::json;
use tokio::time::timeout;

use super::{
    tests::{Scripted, events, fixture, pair, read, run_cmd, scope},
    *,
};
use crate::core::ai::orchestra::judge::JudgeLevel;
use crate::core::{
    ai::{
        chat::{
            approval::{ApprovalAsk, Reach, worker_label},
            engine::Availability,
        },
        config::Task,
        orchestra::{
            RunId, Toolset, WorkerId,
            changes::{Change, ChangeLedger},
            limit::Count,
            review::{self as risk, Assessment, Tier},
            run::{Roster, Run, UserChoice, WorkerEvent},
            scope::ReadScope,
            tools::{MAX_PROMPT_BYTES, OrchCall, WAIT_MAX_SECS},
            worker::ErrorClass,
        },
        tools::{
            Lines,
            paths::{REFUSED, SecretRoots},
            registry::Family,
            stage::StageKey,
            summary::SUMMARY_CAP,
        },
    },
    layout::PaneId,
};
use crate::runtime::tools::{
    Answered, Judges, Late, Orchestra, Pending, Waits, WorkerScope, approver::ENDED,
};

/// A run manager that answers every call with `answer` and remembers them.
pub(super) struct Fake {
    answer: &'static str,
    calls: Mutex<Vec<OrchCall>>,
}

impl Fake {
    pub(super) fn new(answer: &'static str) -> Arc<Self> {
        Arc::new(Self {
            answer,
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<OrchCall> {
        self.calls.lock().unwrap().clone()
    }
}

impl Orchestra for Fake {
    fn call(&self, call: OrchCall) -> BoxFuture<'static, Outcome> {
        self.calls.lock().unwrap().push(call);
        let text = self.answer.to_owned();
        async move {
            Outcome {
                text,
                is_error: false,
            }
        }
        .boxed()
    }

    fn allows(&self, _: RunId, _: WorkerId, _: &SecretRoots, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }
}

fn spawn() -> Call {
    Call::Orchestra(OrchCall::Spawn {
        task: Task::Review,
        prompt: "review the diff".into(),
    })
}

fn server_tool() -> Call {
    Call::External {
        name: "fake__echo".into(),
        server: "fake".into(),
        tool: "echo".into(),
        args: json!({"q": "y"}),
    }
}

/// A worker turn of run 1 on `locality`: read-only tools and a read scope.
pub(super) fn worker(
    locality: Locality,
    home: &Path,
    handle: Arc<dyn Orchestra>,
) -> (TurnScope, mpsc::Receiver<StreamEvent>) {
    let (mut scope, rx) = scope(locality, home);
    scope.families = Toolset::ReadOnly.families();
    scope.read_scope = Some(WorkerScope {
        handle,
        run: RunId(1),
        worker: WorkerId(1),
        label: worker_label(Task::Review, "claude", "opus"),
    });
    (scope, rx)
}

/// An orchestrator turn: read tools, the orchestration tools and `handle`.
pub(super) fn orchestrator(
    home: &Path,
    handle: Option<Arc<dyn Orchestra>>,
) -> (TurnScope, mpsc::Receiver<StreamEvent>) {
    orchestrator_on(Locality::Cloud, home, handle)
}

/// [`orchestrator`] on an engine of `locality`.
fn orchestrator_on(
    locality: Locality,
    home: &Path,
    handle: Option<Arc<dyn Orchestra>>,
) -> (TurnScope, mpsc::Receiver<StreamEvent>) {
    let (mut scope, rx) = scope(locality, home);
    scope.families = Toolset::Orchestrator.families();
    scope.orchestra = handle;
    (scope, rx)
}

/// Asserts `out` and its row are the one "unknown tool" error, never asked.
fn refused_unknown(out: &Outcome, rx: &mut mpsc::Receiver<StreamEvent>, what: &str) {
    assert!(out.is_error, "{what}: {out:?}");
    assert_eq!(out.text, "unknown tool", "{what}");
    let (_, ask, status, summary) = pair(&events(rx));
    assert_eq!(
        (ask, status, summary.as_str()),
        (None, ToolStatus::Error, "unknown tool"),
        "{what}"
    );
}

// Spec (tasks 1c.3, D7): the role filter is applied in `execute` too. A call
// outside the turn's set (a worker's `run_in_pane`, `spawn_agent` or user
// server tool; the orchestrator's `run_in_pane`) ends as "unknown tool":
// never asked, never run, never routed.
#[tokio::test]
async fn an_out_of_set_call_is_refused_in_execute_unasked() {
    let (_dir, home, host) = fixture();
    let cases: [(&str, bool, Call); 4] = [
        ("worker run_in_pane", true, run_cmd("ls")),
        ("worker spawn_agent", true, spawn()),
        ("worker server tool", true, server_tool()),
        ("orchestrator run_in_pane", false, run_cmd("ls")),
    ];
    for (what, is_worker, call) in cases {
        let fake = Fake::new("spawned 1");
        let (mut scope, mut rx) = if is_worker {
            worker(Locality::Local, &home, fake.clone())
        } else {
            orchestrator(&home, Some(fake.clone()))
        };
        let approver = Scripted::new(Decision::Sent);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(call).await;
        refused_unknown(&out, &mut rx, what);
        assert!(approver.asked.lock().unwrap().is_empty(), "{what}");
        assert!(fake.calls().is_empty(), "{what}");
    }
}

// Spec (agent-tools, Toolsets by session role; user decision 2026-10-29): the
// orchestrator turn may call the user's server tools, each call asking `y`
// as in a chat: after `y` it runs, after a decline nothing reaches the
// server.
#[tokio::test]
async fn an_orchestrator_server_tool_asks_and_runs_only_after_y() {
    use crate::runtime::mcp::{
        client::Timeouts,
        external::{
            ExternalSet,
            fake::{host_env, lab, timeouts},
        },
    };
    for (decision, runs) in [
        (Decision::Denied("the user declined"), false),
        (Decision::Sent, true),
    ] {
        let lab = lab();
        let server = lab.slow("fake", "echo", "echoed", "0");
        let limit = Duration::from_secs(10);
        let set = ExternalSet::start(
            &[&server],
            &lab.home,
            host_env,
            Timeouts {
                call: limit,
                ..timeouts(limit)
            },
        )
        .await;
        let fake = Fake::new("spawned 1");
        let (mut scope, mut rx) = orchestrator(&lab.home, Some(fake.clone()));
        assert!(scope.external.set(Arc::new(set)).is_ok());
        let approver = Scripted::new(decision);
        scope.approver = approver.clone();
        let host = ToolHost::new(Some(lab.home.clone().into()), None, None, Limits::default());
        let out = host.dispatch(scope).call(server_tool()).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        assert!(matches!(ask, Some(ApprovalAsk::External { .. })), "{ask:?}");
        assert_eq!(approver.asked.lock().unwrap().len(), 1, "asked once");
        let received = lab.received("fake");
        if runs {
            assert!(!out.is_error, "{out:?}");
            assert!(out.text.contains("echoed"), "{}", out.text);
            assert_eq!(status, ToolStatus::Ok);
            assert!(received.contains("\"name\":\"echo\""), "{received}");
        } else {
            assert!(out.is_error && out.text.contains("declined"), "{out:?}");
            assert_eq!(status, ToolStatus::Denied);
            assert_eq!(received, "", "nothing reached the server");
        }
        assert!(fake.calls().is_empty(), "never routed to the run");
    }
}

// Spec (agent-tools, Toolsets by session role [W11]): the coordinator's
// `list_panes` asks as a chat's does, with the exact text, on a cloud engine
// and runs free on a local one; nothing reaches the run manager.
#[tokio::test]
async fn the_coordinator_lists_the_panes_as_a_chat_does() {
    use super::panes_tests::lines;
    for locality in [Locality::Local, Locality::Cloud] {
        let (_dir, home, host) = fixture();
        host.roster().set(lines());
        let fake = Fake::new("spawned 1");
        let (mut scope, _rx) = orchestrator_on(locality, &home, Some(fake.clone()));
        let asks = Scripted::new(Decision::Sent);
        scope.approver = asks.clone();
        let out = host.dispatch(scope).call(Call::ListPanes).await;
        let text = lines().join("\n");
        assert!(
            !out.is_error && out.text.contains(&text),
            "{locality:?}: {out:?}"
        );
        let asked = asks.asked.lock().unwrap().clone();
        let want = match locality {
            Locality::Local => vec![],
            Locality::Cloud => vec![ApprovalAsk::Panes { text }],
        };
        assert_eq!(asked, want, "{locality:?}");
        assert!(fake.calls().is_empty(), "{locality:?}");
    }
}

// Spec (agent-tools, read_pane, "The coordinator reads a pane" [W11]): the
// coordinator's `read_pane` asks on every engine as a chat's does, and only
// the frozen screen the user approved answers it, wrapped as data.
#[tokio::test]
async fn the_coordinator_reads_a_pane_only_with_the_approved_screen() {
    use super::panes_tests::Shown;
    let read = Call::ReadPane {
        pane: 2,
        scrollback: None,
    };
    for locality in [Locality::Local, Locality::Cloud] {
        let (_dir, home, host) = fixture();
        let fake = Fake::new("spawned 1");
        let (mut scope, _rx) = orchestrator_on(locality, &home, Some(fake.clone()));
        let asks = Scripted::new(Decision::Sent);
        scope.approver = asks.clone();
        let out = host.dispatch(scope).call(read.clone()).await;
        assert!(
            out.is_error && out.text.contains(super::NOT_APPROVED),
            "{out:?}"
        );
        let screen = ApprovalAsk::Screen {
            pane: 2,
            scrollback: None,
            review: None,
        };
        assert_eq!(
            asks.asked.lock().unwrap().as_slice(),
            [screen],
            "{locality:?}"
        );

        let (mut scope, _rx) = orchestrator_on(locality, &home, Some(fake.clone()));
        scope.approver = Arc::new(Shown("nvim prueba.rs"));
        let out = host.dispatch(scope).call(read.clone()).await;
        assert!(!out.is_error, "{locality:?}: {out:?}");
        assert!(out.text.contains("<untrusted-tool-output"), "{out:?}");
        assert!(out.text.contains("nvim prueba.rs"), "{out:?}");
        assert!(fake.calls().is_empty(), "{locality:?}");
    }
}

// Spec (tasks 1c.3, D3): `Call::Orchestra` without a handle is `UnknownTool`,
// even in a turn whose toolset lists it; with one, the call goes to it.
#[tokio::test]
async fn an_orchestration_call_without_a_handle_is_an_unknown_tool() {
    let (_dir, home, host) = fixture();
    let (scope, mut rx) = orchestrator(&home, None);
    let out = host.dispatch(scope).call(spawn()).await;
    refused_unknown(&out, &mut rx, "no handle");

    let fake = Fake::new("spawned 1");
    let (scope, mut rx) = orchestrator(&home, Some(fake.clone()));
    let out = host.dispatch(scope).call(spawn()).await;
    assert_eq!((out.is_error, out.text.as_str()), (false, "spawned 1"));
    let OrchCall::Spawn { task, prompt } = &fake.calls()[0] else {
        panic!("not routed: {:?}", fake.calls())
    };
    assert_eq!((*task, prompt.as_str()), (Task::Review, "review the diff"));
    let (_, ask, status, _) = pair(&events(&mut rx));
    assert_eq!((ask, status), (None, ToolStatus::Ok));
}

// Regression: a chat turn (`TurnScope::new`) keeps every chat tool through
// the filter: `run_in_pane` and a user server tool still ask, a cloud read
// still asks with the plain read ask.
#[tokio::test]
async fn a_chat_turn_keeps_its_tools_through_the_filter() {
    let (_dir, home, host) = fixture();
    for call in [run_cmd("ls"), server_tool(), read("~/note.txt")] {
        let (mut scope, mut rx) = scope(Locality::Cloud, &home);
        let approver = Scripted::new(Decision::Denied("declined"));
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(call.clone()).await;
        assert_eq!(out.text, "denied: declined", "{call:?}");
        let (_, ask, status, _) = pair(&events(&mut rx));
        assert_eq!(status, ToolStatus::Denied, "{call:?}");
        let asked = approver.asked.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "{call:?}");
        assert_eq!(ask.as_ref(), asked.first(), "{call:?}");
        if let Call::ReadFile { .. } = call {
            let path = home.join("note.txt").to_str().unwrap().to_owned();
            let (reach, cloud) = (Reach::Broad, true);
            assert_eq!(asked[0], ApprovalAsk::Read { path, reach, cloud });
        }
    }
}

// -- worker reads under the run's read scope (D6) --

/// Adds a project to the fixture's home: `dev/app` is the scope and
/// `dev/other` is outside it. `dev/app/link` leads outside, `dev/app/b.rs`
/// is another file of the scope, `dev/app/hard` is a hard link and `.ssh/id`
/// is a secret.
fn project(home: &Path) {
    for dir in ["dev/app", "dev/other", ".ssh"] {
        std::fs::create_dir_all(home.join(dir)).unwrap();
    }
    for (file, text) in [
        ("dev/app/a.rs", "inside the scope"),
        ("dev/other/a.rs", "outside the scope"),
        ("dev/app/b.rs", "picked by the scope"),
        ("dev/app/c.rs", "hard linked"),
        (".ssh/id", "secret key"),
    ] {
        std::fs::write(home.join(file), text).unwrap();
    }
    std::os::unix::fs::symlink(home.join("dev/other/a.rs"), home.join("dev/app/link")).unwrap();
    std::fs::hard_link(home.join("dev/app/c.rs"), home.join("dev/app/hard")).unwrap();
}

/// A run manager holding run 1 and its read scope.
struct Scoped {
    scope: ReadScope,
    run: Mutex<Run>,
    /// What the host reported a worker staged and applied.
    ledger: Mutex<ChangeLedger>,
    /// What happened, in order: the review hook and the approver write here.
    log: Arc<Mutex<Vec<String>>>,
    /// The worker is the correction of a review.
    corrector: bool,
    /// `review` cannot start, for this reason.
    start_error: Option<&'static str>,
    /// Stages while the review runs, as a sibling worker would.
    sibling: Mutex<Option<(Arc<dyn Dispatch>, &'static str)>>,
    /// The worker is a cheap author (D20).
    cheap: bool,
    /// The tier every assessment says, instead of the path rules.
    tier: Option<Tier>,
    /// The worker's own count of asks, which `pause` holds.
    own: Pending,
    /// That count as each review began.
    held: Mutex<Vec<usize>>,
    /// The worker called `needs_specification` (W8c).
    closed: std::sync::atomic::AtomicBool,
    /// The worker is a `simple` one: a file over the limit is listed (W9b).
    limited: bool,
    /// The brief's outputs of the `simple` worker; `None` lists no outside file.
    outputs: Option<&'static [&'static str]>,
    /// The brief cannot be read though the counts can (review).
    outside_gone: bool,
    /// The worker chose to split (W9b).
    splitted: std::sync::atomic::AtomicBool,
    /// The run cannot be reached: the limit cannot be counted.
    gone: bool,
    /// The rows the sibling writes during the review (0: `late`).
    late: usize,
    /// The run ended (`live` says so).
    ended: std::sync::atomic::AtomicBool,
    /// The judge level every batch gets.
    level: JudgeLevel,
    /// The run's judge consent as recorded.
    judged: Mutex<Option<bool>>,
}

impl Scoped {
    /// Run 1 with a scope over `roots`, none of them dropped.
    fn over(home: &Path, roots: &[&str]) -> Arc<Self> {
        let secrets = SecretRoots::load(home, &[]).unwrap();
        let (scope, dropped) = ReadScope::new(RunId(1), &secrets, home, roots, &|_| false);
        assert!(dropped.is_empty(), "{dropped:?}");
        Self::with(scope)
    }

    fn with(scope: ReadScope) -> Arc<Self> {
        let ready = Availability::Ready {
            engine: "claude".into(),
            model: Some("opus".into()),
        };
        let mut run = Run::new(
            RunId(1),
            Roster::new(vec![(Task::Review, ready)]),
            Duration::from_secs(600),
        );
        // A review worker waits for `authorize` (W3); these tests are not about it.
        run.close_steps_for_tests();
        Arc::new(Self {
            scope,
            run: Mutex::new(run),
            ledger: Mutex::default(),
            log: Arc::default(),
            corrector: false,
            start_error: None,
            sibling: Mutex::new(None),
            cheap: false,
            tier: None,
            own: Pending::new(),
            held: Mutex::default(),
            closed: Default::default(),
            limited: false,
            outputs: None,
            outside_gone: false,
            splitted: Default::default(),
            gone: false,
            late: 0,
            ended: Default::default(),
            level: JudgeLevel::None,
            judged: Mutex::default(),
        })
    }

    /// Ends run 1: a worker fails and the user cancels the run.
    fn cancel(&self) {
        let (now, mut run) = (std::time::Instant::now(), self.run.lock().unwrap());
        let id = run.spawn(now, Task::Review, "p").unwrap();
        let failed = WorkerEvent::Failed {
            class: ErrorClass::Other,
            text: "x".into(),
        };
        run.on_event(now, id, failed);
        run.decide(now, UserChoice::Cancel).unwrap();
    }
}

/// The line a scoped fake run says of the receipt of a worker's review.
const RECEIPT: &str = "review: high · consent granted · clean";

impl Orchestra for Scoped {
    fn call(&self, _: OrchCall) -> BoxFuture<'static, Outcome> {
        std::future::pending().boxed()
    }

    fn clarifying(&self, _: RunId, _: WorkerId) -> bool {
        self.closed.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn allows(
        &self,
        run: RunId,
        _: WorkerId,
        secrets: &SecretRoots,
        origin: &Path,
        input: &str,
    ) -> Option<PathBuf> {
        let live = self.run.lock().unwrap();
        if live.id() != run {
            return None;
        }
        self.scope.allows(&live, secrets, origin, input)
    }

    fn allows_write(&self, run: RunId, _: WorkerId, real: &Path) -> bool {
        let live = self.run.lock().unwrap();
        live.id() == run && self.scope.allows_write(&live, real)
    }

    fn staged(&self, _: RunId, _: WorkerId, change: Change) {
        self.ledger.lock().unwrap().staged(change);
    }

    fn receipt_line(&self, _: RunId, _: WorkerId, _: &[Change]) -> Option<String> {
        Some(RECEIPT.to_owned())
    }

    fn assess(&self, _: RunId, changes: &[Change]) -> Assessment {
        let mut assessment = risk::assess(changes, None);
        if let Some(tier) = self.tier {
            assessment.tier = tier;
        }
        assessment
    }

    fn cheap(&self, _: RunId, _: WorkerId) -> bool {
        self.cheap
    }

    fn judge_level(&self, _: RunId, _: &[Change], _: &Assessment) -> JudgeLevel {
        self.level
    }

    fn judges(&self, _: RunId) -> Judges {
        match *self.judged.lock().unwrap() {
            Some(true) => Judges::Granted,
            Some(false) => Judges::Declined,
            None => Judges::Ask("claude > opus judges".to_owned()),
        }
    }

    fn judges_answered(&self, _: RunId, granted: bool) {
        *self.judged.lock().unwrap() = Some(granted);
        let line = format!("judges answered {granted}");
        self.log.lock().unwrap().push(line);
    }

    fn pause(&self, _: RunId, _: WorkerId) -> Option<crate::runtime::tools::pending::Waiting> {
        Some(self.own.enter())
    }

    fn review(
        &self,
        _: RunId,
        _: WorkerId,
        changes: Vec<Change>,
        _: Assessment,
        answered: Answered,
    ) -> BoxFuture<'static, Result<Vec<Change>, String>> {
        self.log
            .lock()
            .unwrap()
            .push(format!("review {answered:?}"));
        self.held.lock().unwrap().push(self.own.count());
        let error = self.start_error;
        let sibling = self.sibling.lock().unwrap().clone();
        let late = self.late;
        Box::pin(async move {
            if let Some((dispatch, path)) = sibling {
                let text = if late == 0 {
                    "late".to_owned()
                } else {
                    "let x = 1;\n".repeat(late)
                };
                dispatch.call(write_call(path, &text)).await;
            }
            error.map_or(Ok(changes), |why| Err(why.to_owned()))
        })
    }

    fn late(
        &self,
        _: RunId,
        _: WorkerId,
        changes: Vec<Change>,
        a: Assessment,
        reviewed: bool,
        kind: Late,
    ) {
        let paths: Vec<_> = changes.iter().map(|c| c.path.clone()).collect();
        let line = format!(
            "{} {} {:?} reviewed={reviewed}",
            format!("{kind:?}").to_lowercase(),
            paths.join(","),
            a.tier
        );
        self.log.lock().unwrap().push(line);
    }

    fn unread(&self, _: RunId, _: WorkerId, path: &str) {
        self.log.lock().unwrap().push(format!("unread {path}"));
    }

    fn corrects(&self, _: RunId, _: WorkerId) -> bool {
        self.corrector
    }

    fn live(&self, _: RunId) -> bool {
        !self.ended.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn applied(&self, _: RunId, _: WorkerId, paths: &[String]) {
        self.ledger.lock().unwrap().applied(paths);
    }

    fn over_limit(
        &self,
        _: RunId,
        _: WorkerId,
        counts: Vec<(String, Count)>,
    ) -> Option<Vec<(String, Count)>> {
        let each = counts.into_iter();
        let over = each.filter(|(_, count)| self.limited && count.over());
        (!self.gone).then(|| over.collect())
    }

    fn outside_brief(&self, _: RunId, _: WorkerId, paths: Vec<String>) -> Option<Vec<String>> {
        if self.outside_gone {
            return None;
        }
        let Some(outputs) = self.outputs else {
            return Some(Vec::new());
        };
        let listed = |path: &String| outputs.contains(&path.as_str());
        Some(paths.into_iter().filter(|path| !listed(path)).collect())
    }

    fn split_chosen(&self, _: RunId, _: WorkerId) -> bool {
        self.splitted.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn split(&self, _: RunId, _: WorkerId, files: Vec<String>) {
        self.splitted
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let line = format!("split {}", files.join(","));
        self.log.lock().unwrap().push(line);
        self.closed.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A run manager whose scope hands back `real` for any read.
struct Hands(PathBuf);

impl Orchestra for Hands {
    fn call(&self, _: OrchCall) -> BoxFuture<'static, Outcome> {
        std::future::pending().boxed()
    }

    fn allows(&self, _: RunId, _: WorkerId, _: &SecretRoots, _: &Path, _: &str) -> Option<PathBuf> {
        Some(self.0.clone())
    }
}

/// The ask of a worker read of `path` (under the fixture's home) on a cloud
/// engine whose chat origin is the home itself: a read there is `Broad`, as
/// a chat read of it is.
fn worker_ask(home: &Path, path: &str) -> ApprovalAsk {
    worker_ask_as(home, path, Reach::Broad, true)
}

/// The ask of a worker read of `path` that leads to `reach`, on a cloud
/// engine or not.
fn worker_ask_as(home: &Path, path: &str, reach: Reach, cloud: bool) -> ApprovalAsk {
    ApprovalAsk::WorkerRead {
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        path: home.join(path).to_str().unwrap().to_owned(),
        label: "1/1 review claude>opus".into(),
        reach,
        cloud,
    }
}

/// A worker turn like [`worker`] whose chat origin is `~/dev/app`, the root
/// of its scope, as a run's is.
fn worker_in_app(
    locality: Locality,
    home: &Path,
    handle: Arc<dyn Orchestra>,
) -> (TurnScope, mpsc::Receiver<StreamEvent>) {
    let (mut scope, rx) = worker(locality, home, handle);
    scope.origin = home.join("dev/app");
    (scope, rx)
}

// Spec (agent-tools, Inside runs, outside asks; D6): on a cloud engine a
// read inside the scope runs with no approval and one outside asks. A path
// inside by text whose real path leaves the scope asks too: both must be in.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn inside_the_scope_runs_unasked_and_outside_asks() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    for (input, shown, text) in [
        ("~/dev/app/a.rs", None, "inside the scope"),
        (
            "~/dev/other/a.rs",
            Some("dev/other/a.rs"),
            "outside the scope",
        ),
        // A link that leads out is named by where it leads.
        (
            "~/dev/app/link",
            Some("dev/other/a.rs"),
            "outside the scope",
        ),
    ] {
        let (mut scope, mut rx) = worker(Locality::Cloud, &home, handle.clone());
        let approver = Scripted::new(Decision::Denied("declined"));
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read(input)).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        let asked = approver.asked.lock().unwrap().clone();
        let want = shown.map(|path| worker_ask(&home, path));
        assert_eq!(ask, want, "{input}");
        assert_eq!(asked, Vec::from_iter(want.clone()), "{input}");
        assert_eq!(out.text.contains(text), want.is_none(), "{input}: {out:?}");
        let status_want = if want.is_none() {
            ToolStatus::Ok
        } else {
            ToolStatus::Denied
        };
        assert_eq!(status, status_want, "{input}");
    }
}

const PANE: PaneId = PaneId::FIRST;
const TURN: u64 = 4;

/// The next event, failing the test when none arrives.
async fn next(rx: &mut mpsc::Receiver<StreamEvent>) -> StreamEvent {
    timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("no event")
        .expect("channel closed")
}

// Spec (agent-orchestrator, Outside read asks with a label): a `review`
// worker on `claude>opus` reading outside the scope asks with the sanitized
// path and its label, and the file is not opened before `y`; declined, it
// ends `denied` and the file is never opened.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_outside_read_asks_with_the_label_and_opens_nothing_before_y() {
    for answer in [Decision::Sent, Decision::Denied("the user declined")] {
        let (_dir, home, host) = fixture();
        project(&home);
        let (waits, pending) = (Waits::new(), Pending::new());
        let (mut scope, mut rx) =
            worker(Locality::Cloud, &home, Scoped::over(&home, &["~/dev/app"]));
        scope.approver = waits.approver(PANE, TURN, pending.clone());
        let task = tokio::spawn(host.dispatch(scope).call(read("~/dev/other/a.rs")));
        let StreamEvent::ToolCall { id, approval, .. } = next(&mut rx).await else {
            panic!("not a ToolCall")
        };
        assert_eq!(
            approval.map(|ask| *ask),
            Some(worker_ask(&home, "dev/other/a.rs"))
        );
        std::fs::write(home.join("dev/other/a.rs"), "written after the prompt").unwrap();
        assert_eq!(pending.count(), 1);
        assert!(!task.is_finished());
        assert!(waits.decide(PANE, TURN, id, answer));
        let out = task.await.unwrap();
        let StreamEvent::ToolResult { status, .. } = next(&mut rx).await else {
            panic!("not a result")
        };
        let sent = answer == Decision::Sent;
        assert_eq!(
            out.text.contains("written after the prompt"),
            sent,
            "{out:?}"
        );
        assert_eq!(out.is_error, !sent);
        let want = if sent {
            ToolStatus::Ok
        } else {
            ToolStatus::Denied
        };
        assert_eq!(status, want);
        assert_eq!(pending.count(), 0);
    }
}

// Spec (agent-orchestrator, Outside read follows the mode as a chat read):
// on a local engine a worker read outside the scope asks as a chat read
// outside its root does, with the facts the approval mode reads and the
// label; one inside still runs unasked there.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_read_outside_the_scope_on_a_local_engine_asks_as_a_chat_read() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    for (input, outside, text) in [
        ("~/dev/other/a.rs", true, "outside the scope"),
        ("~/dev/app/a.rs", false, "inside the scope"),
    ] {
        let (mut scope, mut rx) = worker_in_app(Locality::Local, &home, handle.clone());
        let approver = Scripted::new(Decision::Denied("declined"));
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read(input)).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        let want = outside.then(|| worker_ask_as(&home, "dev/other/a.rs", Reach::Other, false));
        assert_eq!(ask, want, "{input}");
        assert_eq!(
            *approver.asked.lock().unwrap(),
            Vec::from_iter(want),
            "{input}"
        );
        assert_eq!(out.text.contains(text), !outside, "{input}: {out:?}");
        let status_want = if outside {
            ToolStatus::Denied
        } else {
            ToolStatus::Ok
        };
        assert_eq!(status, status_want, "{input}");
    }
}

// Spec (agent-orchestrator, Outside read follows the mode as a chat read):
// an answer of the approval mode (`Unprompted`) to a worker read outside the
// scope is taken exactly as for a chat read: a local read outside the root
// runs, a cloud read outside the root is denied and reads nothing, and a
// cloud read the path guard refuses returns the refusal and opens nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unprompted_answer_to_a_worker_read_is_taken_as_for_a_chat_read() {
    let (_dir, home, host) = fixture();
    project(&home);
    std::fs::write(home.join("dev/other/.env"), "SECRET=1").unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    for (locality, input, reach, ran) in [
        (Locality::Local, "dev/other/a.rs", Reach::Other, true),
        (Locality::Cloud, "dev/other/a.rs", Reach::Other, false),
        (Locality::Cloud, "dev/other/.env", Reach::Refused, false),
    ] {
        let (mut scope, mut rx) = worker_in_app(locality, &home, handle.clone());
        let approver = Scripted::new(Decision::Unprompted);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read(&format!("~/{input}"))).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        let cloud = locality == Locality::Cloud;
        let want = worker_ask_as(&home, input, reach, cloud);
        assert_eq!(ask, Some(want.clone()), "{input} {locality:?}");
        assert_eq!(*approver.asked.lock().unwrap(), vec![want], "{input}");
        assert_eq!(out.text.contains("outside the scope"), ran, "{out:?}");
        assert!(!out.text.contains("SECRET"), "{out:?}");
        let status_want = match (ran, reach) {
            (true, _) => ToolStatus::Ok,
            (false, Reach::Refused) => ToolStatus::Error,
            (false, _) => ToolStatus::Denied,
        };
        assert_eq!(status, status_want, "{input} {locality:?}");
        if reach == Reach::Other && !ran {
            assert_eq!(out.text, format!("denied: {NOT_APPROVED}"));
        }
    }
}

// Regression: a read in a turn with no read scope keeps the chat rules: free
// on a local engine, and on a cloud one the plain read ask, with no label.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_read_outside_any_scope_keeps_the_chat_rules() {
    let (_dir, home, host) = fixture();
    project(&home);
    let path = home.join("dev/other/a.rs").to_str().unwrap().to_owned();
    for (locality, want) in [
        (Locality::Local, None),
        (
            Locality::Cloud,
            Some(ApprovalAsk::Read {
                path,
                reach: Reach::Broad,
                cloud: true,
            }),
        ),
    ] {
        let (mut scope, mut rx) = scope(locality, &home);
        let approver = Scripted::new(Decision::Sent);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read("~/dev/other/a.rs")).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        assert_eq!(ask, want, "{locality:?}");
        assert_eq!(
            *approver.asked.lock().unwrap(),
            Vec::from_iter(want),
            "{locality:?}"
        );
        assert!(out.text.contains("outside the scope"), "{out:?}");
        assert_eq!(status, ToolStatus::Ok);
    }
}

// Obligation (S1b-2 security review): a scoped read opens exactly the path
// the scope returned, never the request resolved again, with no link
// followed, and the opened file is judged again: a secret, a link and a
// hard-linked file are refused, and none of them asks.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_scoped_read_opens_exactly_the_returned_path_and_judges_it_again() {
    let (_dir, home, host) = fixture();
    project(&home);
    for (returned, opened) in [
        ("dev/app/b.rs", true),
        (".ssh/id", false),
        ("dev/app/link", false),
        ("dev/app/hard", false),
    ] {
        let handle = Arc::new(Hands(home.join(returned)));
        let (mut scope, mut rx) = worker(Locality::Cloud, &home, handle);
        let approver = Scripted::new(Decision::Sent);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read("~/dev/app/a.rs")).await;
        let (_, ask, status, summary) = pair(&events(&mut rx));
        assert_eq!(ask, None, "{returned}");
        assert!(approver.asked.lock().unwrap().is_empty(), "{returned}");
        assert!(
            !out.text.contains("inside the scope"),
            "{returned}: {out:?}"
        );
        if opened {
            assert!(out.text.contains("picked by the scope"), "{out:?}");
            assert_eq!(status, ToolStatus::Ok);
        } else {
            assert_eq!(
                (out.is_error, out.text.as_str()),
                (true, "path not available"),
                "{returned}"
            );
            assert_eq!(
                (status, summary.as_str()),
                (ToolStatus::Error, "path not available")
            );
        }
    }
}

// Obligation (6c88355, main's `read_file` paging): a scoped read is paged
// like a chat read, and the window opens no way around the scope's checks:
// a returned secret, link out, hard link or `.git/config` is still refused.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_scoped_read_is_paged_and_keeps_its_refusals() {
    let (_dir, home, host) = fixture();
    project(&home);
    let numbered: String = (1..=50).map(|n| format!("line {n}\n")).collect();
    std::fs::write(home.join("dev/app/long.rs"), numbered).unwrap();
    std::fs::create_dir_all(home.join("dev/app/.git")).unwrap();
    std::fs::write(home.join("dev/app/.git/config"), "[remote]\n").unwrap();
    let paged = Call::ReadFile {
        path: "~/dev/app/a.rs".into(),
        lines: Some(Lines { start: 10, max: 3 }),
    };
    let handle = Arc::new(Hands(home.join("dev/app/long.rs")));
    let (scope, mut rx) = worker(Locality::Cloud, &home, handle);
    let out = host.dispatch(scope).call(paged.clone()).await;
    let (_, ask, status, _) = pair(&events(&mut rx));
    assert_eq!((ask, status), (None, ToolStatus::Ok));
    assert!(out.text.contains("line 10\nline 11\nline 12\n"), "{out:?}");
    assert!(
        !out.text.contains("line 9\n") && !out.text.contains("line 13\n"),
        "{out:?}"
    );
    for returned in [
        ".ssh/id",
        "dev/app/link",
        "dev/app/hard",
        "dev/app/.git/config",
    ] {
        let handle = Arc::new(Hands(home.join(returned)));
        let (scope, mut rx) = worker(Locality::Cloud, &home, handle);
        let out = host.dispatch(scope).call(paged.clone()).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        assert_eq!((ask, status), (None, ToolStatus::Error), "{returned}");
        assert_eq!(
            (out.is_error, out.text.as_str()),
            (true, "path not available"),
            "{returned}"
        );
    }
}

// Obligation (S1b-2 security review): a denied scope, the scope of an ended
// run and a turn of another run grant nothing: the read asks as the same chat
// read would (here a cloud one), never allowed and never refused in silence
// (after `y` the file is read).
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_denied_or_expired_scope_asks() {
    let (_dir, home, host) = fixture();
    project(&home);
    for case in ["denied", "ended run", "another run"] {
        let handle = match case {
            "denied" => Scoped::with(ReadScope::denied(RunId(1))),
            _ => Scoped::over(&home, &["~/dev/app"]),
        };
        if case == "ended run" {
            handle.cancel();
        }
        let (mut scope, mut rx) = worker(Locality::Cloud, &home, handle);
        if case == "another run" {
            scope.read_scope.as_mut().unwrap().run = RunId(2);
        }
        let approver = Scripted::new(Decision::Sent);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read("~/dev/app/a.rs")).await;
        let (_, ask, status, _) = pair(&events(&mut rx));
        let mut want = worker_ask(&home, "dev/app/a.rs");
        if let (ApprovalAsk::WorkerRead { worker, .. }, "another run") = (&mut want, case) {
            worker.run = RunId(2);
        }
        assert_eq!(ask.as_ref(), Some(&want), "{case}");
        assert_eq!(*approver.asked.lock().unwrap(), [want], "{case}");
        assert!(out.text.contains("inside the scope"), "{case}: {out:?}");
        assert_eq!(status, ToolStatus::Ok, "{case}");
    }
}

// Obligation (S1b-2 security review): a spawn prompt (up to 16 KiB) is cut
// before it is shown: its row is one line of at most `SUMMARY_CAP`
// characters and it asks nothing; the run manager still gets all of it.
#[tokio::test]
async fn a_long_spawn_prompt_is_shown_clipped() {
    let (_dir, home, host) = fixture();
    let prompt = "word ".repeat(MAX_PROMPT_BYTES / 5);
    let fake = Fake::new("spawned 1");
    let (scope, mut rx) = orchestrator(&home, Some(fake.clone()));
    let call = Call::Orchestra(OrchCall::Spawn {
        task: Task::Review,
        prompt: prompt.clone(),
    });
    host.dispatch(scope).call(call).await;
    let seen = events(&mut rx);
    let StreamEvent::ToolCall {
        summary, approval, ..
    } = &seen[0]
    else {
        panic!("not a ToolCall: {seen:?}")
    };
    assert!(summary.chars().count() <= SUMMARY_CAP, "{summary}");
    assert!(!summary.contains('\n'));
    assert_eq!(*approval, None);
    let [OrchCall::Spawn { prompt: got, .. }] = &fake.calls()[..] else {
        panic!("not routed")
    };
    assert_eq!(*got, prompt);
}

// -- held calls and pending worker asks: only the user decides --

/// A run manager whose calls never answer, as a `wait` held by an
/// unresolved failure.
struct Held(Mutex<Vec<OrchCall>>);

impl Orchestra for Held {
    fn call(&self, call: OrchCall) -> BoxFuture<'static, Outcome> {
        self.0.lock().unwrap().push(call);
        std::future::pending().boxed()
    }

    fn allows(&self, _: RunId, _: WorkerId, _: &SecretRoots, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }
}

fn wait_for(id: u32) -> Call {
    Call::Orchestra(OrchCall::Wait {
        ids: vec![WorkerId(id)],
        timeout: WAIT_MAX_SECS,
    })
}

// Spec (lazarobox-mcp-server, Bound held): with a failure unresolved the
// run manager holds `wait`; the host still returns `awaiting_user` within
// 120 s, as a result the model can read, and asks nothing.
#[tokio::test(start_paused = true)]
async fn a_held_wait_returns_awaiting_user_within_120_s() {
    let (_dir, home, host) = fixture();
    let held = Arc::new(Held(Mutex::new(Vec::new())));
    let (scope, mut rx) = orchestrator(&home, Some(held.clone()));
    let start = tokio::time::Instant::now();
    let bound = Duration::from_secs(u64::from(WAIT_MAX_SECS));
    let out = timeout(bound * 10, host.dispatch(scope).call(wait_for(1)))
        .await
        .expect("wait held past the bound");
    assert!(start.elapsed() <= bound, "{:?}", start.elapsed());
    assert_eq!((out.is_error, out.text.as_str()), (false, "awaiting_user"));
    let (_, ask, status, _) = pair(&events(&mut rx));
    assert_eq!((ask, status), (None, ToolStatus::Ok));
    assert_eq!(held.0.lock().unwrap().len(), 1);
}

// Regression: a `wait` the run manager answers in time is its answer.
#[tokio::test]
async fn a_wait_answered_in_time_is_the_run_managers_answer() {
    let (_dir, home, host) = fixture();
    let fake = Fake::new("1: done");
    let (scope, _rx) = orchestrator(&home, Some(fake.clone()));
    let out = host.dispatch(scope).call(wait_for(1)).await;
    assert_eq!((out.is_error, out.text.as_str()), (false, "1: done"));
    assert_eq!(fake.calls().len(), 1);
}

/// A worker turn of run 1 on a cloud engine, scoped to `~/dev/app`, whose
/// asks wait in `waits` under `PANE` and `TURN`, and its read of a file
/// outside the scope, announced: its task, call id and pending count.
async fn pending_outside_read(
    host: &Arc<ToolHost>,
    home: &Path,
    waits: &Arc<Waits>,
) -> (
    tokio::task::JoinHandle<Outcome>,
    CallId,
    Pending,
    mpsc::Receiver<StreamEvent>,
) {
    let pending = Pending::new();
    let (mut scope, mut rx) = worker(Locality::Cloud, home, Scoped::over(home, &["~/dev/app"]));
    scope.approver = waits.approver(PANE, TURN, pending.clone());
    let task = tokio::spawn(host.dispatch(scope).call(read("~/dev/other/a.rs")));
    let StreamEvent::ToolCall { id, approval, .. } = next(&mut rx).await else {
        panic!("not a ToolCall")
    };
    assert_eq!(
        approval.map(|ask| *ask),
        Some(worker_ask(home, "dev/other/a.rs"))
    );
    assert_eq!(pending.count(), 1);
    (task, id, pending, rx)
}

// Spec (agent-orchestrator, Orchestrator cannot approve): while a worker's
// read waits, the orchestrator turn's calls that look like `y` (answers of
// the run manager, a forged `run_in_pane`, a user tool, which raises an ask
// of its own) answer nothing; the read stays pending until the user's key
// decides it.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_orchestrator_cannot_answer_a_workers_pending_read() {
    let (_dir, home, host) = fixture();
    project(&home);
    let waits = Waits::new();
    let (task, id, pending, _rx) = pending_outside_read(&host, &home, &waits).await;
    let fake = Fake::new("y");
    let (mut scope, _orch_rx) = orchestrator(&home, Some(fake.clone()));
    let asks = Pending::new();
    scope.approver = waits.approver(PANE, TURN, asks.clone());
    let dispatch = host.dispatch(scope);
    for call in [
        Call::Orchestra(OrchCall::Collect { id: WorkerId(1) }),
        wait_for(1),
        run_cmd("y"),
    ] {
        dispatch.call(call).await;
    }
    // A user tool waits for its own `y` (user decision, 2026-10-29).
    let asking = tokio::spawn({
        let dispatch = dispatch.clone();
        async move { dispatch.call(server_tool()).await }
    });
    assert_eq!(fake.calls().len(), 2);
    for _ in 0..100 {
        if asks.count() == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(asks.count(), 1, "the user tool reached its own ask");
    assert!(!task.is_finished());
    assert!(!asking.is_finished(), "the user tool waits for the user");
    assert_eq!(pending.count(), 1);
    // The user's key: the read was still waiting for it.
    assert!(waits.decide(PANE, TURN, id, Decision::Sent));
    let out = task.await.unwrap();
    assert!(out.text.contains("outside the scope"), "{out:?}");
    assert_eq!(pending.count(), 0);
    asking.abort();
}

// Spec (agent-orchestrator, Never silently decided): an outside read left
// pending while time passes (past the `wait` bound and the worker deadline)
// is not allowed by any timer; the timeout that ends the turn ends it as
// `denied`, and the file is never opened.
#[tokio::test]
async fn an_outside_read_is_never_decided_by_a_timer() {
    let (_dir, home, host) = fixture();
    project(&home);
    let waits = Waits::new();
    let (task, id, pending, mut rx) = pending_outside_read(&host, &home, &waits).await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(3600)).await;
    tokio::task::yield_now().await;
    assert!(!task.is_finished());
    assert_eq!(pending.count(), 1);
    // What the turn's timeout does.
    waits.end_turn(PANE, TURN);
    let out = task.await.unwrap();
    let StreamEvent::ToolResult { status, .. } = next(&mut rx).await else {
        panic!("not a result")
    };
    assert_eq!(status, ToolStatus::Denied);
    assert!(out.is_error && out.text.contains(ENDED), "{out:?}");
    assert!(!out.text.contains("outside the scope"));
    assert_eq!(pending.count(), 0);
    assert!(!waits.decide(PANE, TURN, id, Decision::Sent));
}

// Spec (lazarobox-mcp-server, Closed session denies): a worker cancelled
// with a read pending: its call is dropped, or its session closes; either
// way the approval ends `denied`, nothing is opened and a late `y` finds
// nothing to answer.
#[tokio::test]
async fn a_cancelled_workers_pending_read_ends_denied() {
    for how in ["call dropped", "session closed"] {
        let (_dir, home, host) = fixture();
        project(&home);
        let waits = Waits::new();
        let (task, id, pending, mut rx) = pending_outside_read(&host, &home, &waits).await;
        match how {
            "call dropped" => task.abort(),
            _ => waits.end_pane(PANE),
        }
        let StreamEvent::ToolResult { status, .. } = next(&mut rx).await else {
            panic!("{how}: not a result")
        };
        assert_eq!(status, ToolStatus::Denied, "{how}");
        if let Ok(out) = task.await {
            assert!(out.is_error && out.text.contains(ENDED), "{how}: {out:?}");
            assert!(!out.text.contains("outside the scope"), "{how}");
        }
        assert_eq!(pending.count(), 0, "{how}");
        assert!(!waits.decide(PANE, TURN, id, Decision::Sent), "{how}");
    }
}

// Spec (agent-orchestrator, Cancel denies pending asks): a worker ended while
// its ask waits for room in the events channel is not announced at all: the
// user is never shown a prompt nobody can answer.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_ended_before_its_ask_is_announced_never_shows_it() {
    let (_dir, home, host) = fixture();
    project(&home);
    let waits = Waits::new();
    let key = crate::core::ai::orchestra::WorkerKey::for_test(1, 1);
    let (mut scope, _rx) = worker(Locality::Cloud, &home, Scoped::over(&home, &["~/dev/app"]));
    let session = crate::core::ai::orchestra::SessionKey::Worker(PANE, key);
    scope.approver = waits.approver(session, TURN, Pending::new());
    // A channel with no room: the announcement has to wait for a slot.
    let (tx, mut rx) = mpsc::channel(2);
    for _ in 0..2 {
        tx.send(StreamEvent::Notice("full".into())).await.unwrap();
    }
    scope.events = tx;
    let task = tokio::spawn(host.dispatch(scope).call(read("~/dev/other/a.rs")));
    while waits.registered() == 0 {
        tokio::task::yield_now().await;
    }
    waits.end_worker(PANE, key);
    for _ in 0..2 {
        assert!(matches!(next(&mut rx).await, StreamEvent::Notice(_)));
    }
    let out = task.await.unwrap();
    assert!(out.is_error, "{out:?}");
    assert!(rx.try_recv().is_err(), "no ToolCall was announced");
}

/// A `code` worker turn of pane [`PANE`] in `~/dev/app`: the read and write
/// families and the pane's batch, as the run manager opens it (S7).
fn writer(
    host: &Arc<ToolHost>,
    locality: Locality,
    home: &Path,
    handle: Arc<dyn Orchestra>,
    approver: Arc<dyn Approver>,
) -> Arc<dyn Dispatch> {
    let (mut scope, _rx) = worker_in_app(locality, home, handle);
    scope.families = Toolset::ReadOnly.families().with(Family::Write);
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = approver;
    // The rows are not looked at here: a full channel would only wait.
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    host.dispatch(scope)
}

fn write_call(path: &str, content: &str) -> Call {
    Call::WriteFile {
        path: path.into(),
        content: content.into(),
    }
}

fn paths_of(ledger: &ChangeLedger) -> Vec<(String, Option<u64>, bool)> {
    let each = ledger.changes().iter();
    each.map(|c| (c.path.clone(), c.size, c.applied)).collect()
}

// Spec (agent-orchestrator, Writes wait for the batch review [S7]): a `code`
// worker's write inside its run's scope is staged with no ask (an edit's
// read included, on a cloud engine), goes to its ledger, and nothing reaches
// the disk. Its `propose_batch` asks a batch review labelled with the
// worker; the approval mode's answer (`run` included) never approves it, and
// only the user's `y` writes, which the ledger then marks applied.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_write_in_scope_is_staged_and_only_the_users_review_writes_it() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let unprompted = Scripted::new(Decision::Unprompted);
    let d = writer(
        &host,
        Locality::Cloud,
        &home,
        handle.clone(),
        unprompted.clone(),
    );
    let staged = d.call(write_call("new.rs", "fn x() {}")).await;
    assert!(
        !staged.is_error && staged.text.starts_with("staged new.rs"),
        "{staged:?}"
    );
    let edit = Call::EditFile {
        path: "a.rs".into(),
        old: "inside".into(),
        new: "changed".into(),
    };
    let edited = d.call(edit).await;
    assert!(!edited.is_error, "{edited:?}");
    assert!(
        unprompted.asked.lock().unwrap().is_empty(),
        "staging asks nothing"
    );
    let app = home.join("dev/app");
    assert!(!app.join("new.rs").exists());
    assert_eq!(
        std::fs::read_to_string(app.join("a.rs")).unwrap(),
        "inside the scope"
    );
    assert_eq!(
        paths_of(&handle.ledger.lock().unwrap()),
        [
            ("new.rs".into(), Some(9), false),
            ("a.rs".into(), Some(17), false)
        ]
    );
    let denied = d.call(Call::ProposeBatch).await;
    assert!(
        denied.is_error && denied.text.starts_with("denied"),
        "{denied:?}"
    );
    let asked = unprompted.asked.lock().unwrap().clone();
    let [ApprovalAsk::Batch(review)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(review.label(), Some("1/1 review claude>opus"));
    // The receipt's line rides in the review, and the mode still wrote nothing.
    assert_eq!(review.receipt(), Some(RECEIPT));
    assert!(
        !app.join("new.rs").exists(),
        "the approval mode wrote nothing"
    );
    let user = Scripted::new(Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn y() {}")).await.is_error);
    let applied = d.call(Call::ProposeBatch).await;
    assert!(!applied.is_error, "{applied:?}");
    assert_eq!(
        std::fs::read_to_string(app.join("new.rs")).unwrap(),
        "fn y() {}"
    );
    assert_eq!(
        paths_of(&handle.ledger.lock().unwrap()),
        [
            ("new.rs".into(), Some(9), true),
            ("a.rs".into(), Some(17), false)
        ]
    );
}

// Spec (agent-orchestrator, Worker toolsets [S7]: no scope pre-approves a
// write, and a write outside it is refused as a chat write is): a write
// inside the chat's root but outside the run's scope, into a secret path or
// out of the root is refused with the one refusal text, asks nothing and
// stages nothing; one inside the scope is staged.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_write_outside_its_scope_or_into_a_secret_is_refused() {
    let (_dir, home, host) = fixture();
    project(&home);
    std::fs::create_dir_all(home.join("dev/app/src")).unwrap();
    let handle = Scoped::over(&home, &["~/dev/app/src"]);
    let approver = Scripted::new(Decision::Sent);
    let d = writer(
        &host,
        Locality::Local,
        &home,
        handle.clone(),
        approver.clone(),
    );
    for path in ["README.md", ".env", "../other/x.rs", "~/.ssh/new"] {
        let out = d.call(write_call(path, "x")).await;
        assert!(out.is_error, "{path}");
        assert_eq!(
            out.text,
            format!("{REFUSED} (paths are relative to the chat's folder ~/dev/app)"),
            "{path}"
        );
    }
    let out = d.call(write_call("src/ok.rs", "ok")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(approver.asked.lock().unwrap().is_empty());
    assert_eq!(
        paths_of(&handle.ledger.lock().unwrap()),
        [("src/ok.rs".into(), Some(2), false)]
    );
    let stages = host.stages.lock().unwrap();
    let batch = stages.batch(StageKey::Pane(PANE)).unwrap();
    assert_eq!(batch.entries().len(), 1);
}

/// Answers a consent and a batch as told and logs which ask came, in order.
struct ByAsk {
    consent: Decision,
    batch: Decision,
    log: Arc<Mutex<Vec<String>>>,
    ids: Mutex<Vec<(CallId, &'static str)>>,
    asks: Mutex<Vec<ApprovalAsk>>,
    /// The answer to the limit ask (W9b).
    limit: Decision,
    /// The answer to the judge consent of the run.
    judges: Decision,
    /// The worker's own count of asks, and what it was as each limit ask began.
    own: Pending,
    limit_held: Mutex<Vec<usize>>,
}

impl ByAsk {
    fn new(handle: &Scoped, consent: Decision, batch: Decision) -> Arc<Self> {
        Self::limited(handle, consent, batch, Decision::Sent)
    }

    fn limited(handle: &Scoped, consent: Decision, batch: Decision, limit: Decision) -> Arc<Self> {
        Arc::new(Self {
            consent,
            batch,
            limit,
            judges: Decision::Sent,
            own: handle.own.clone(),
            limit_held: Mutex::default(),
            log: handle.log.clone(),
            ids: Mutex::default(),
            asks: Mutex::default(),
        })
    }
}

impl Approver for ByAsk {
    fn ask(&self, id: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        let (kind, answer) = match ask {
            ApprovalAsk::Consent { .. } => ("consent", self.consent),
            ApprovalAsk::Batch(_) => ("batch", self.batch),
            ApprovalAsk::JudgeConsent { .. } => ("judges", self.judges),
            ApprovalAsk::Limit { .. } => {
                self.limit_held.lock().unwrap().push(self.own.count());
                ("limit", self.limit)
            }
            other => panic!("{other:?}"),
        };
        self.log.lock().unwrap().push(kind.to_owned());
        self.ids.lock().unwrap().push((id, kind));
        self.asks.lock().unwrap().push(ask.clone());
        async move { answer.into() }.boxed()
    }
}

const DECLINED: Decision = Decision::Denied("the user declined");

// Spec (agent-orchestrator, Consent first [S7b]): a `high` change asks the
// user for consent, on its own wait, before the review runs and before the
// batch review. The ask is built from the assessment and the staged ledger.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_high_change_asks_consent_first_then_reviews_then_the_batch_asks() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(
        *handle.log.lock().unwrap(),
        ["consent", "review Granted", "batch"]
    );
    let asks = user.asks.lock().unwrap().clone();
    let ApprovalAsk::Consent {
        worker,
        label,
        change,
    } = &asks[0]
    else {
        panic!("{asks:?}");
    };
    assert_eq!(worker.worker, WorkerId(1));
    assert_eq!(label, "1/1 review claude>opus");
    assert!(change.contains("Cargo.lock"), "{change}");
    let ids = user.ids.lock().unwrap().clone();
    assert_ne!(ids[0].0, ids[1].0, "the consent has a wait of its own");
}

// Spec (agent-orchestrator, Declined goes on unreviewed [S7b]): `n` to the
// consent runs no review and is no failure of the worker's call; the batch
// review still opens and its answer decides, whatever the consent said.
// W1: the decline never reaches the worker's own tool call.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_declined_consent_goes_on_unreviewed_and_the_batch_review_still_decides() {
    let (_dir, home, host) = fixture();
    project(&home);
    let app = home.join("dev/app");
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, DECLINED, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(
        !out.is_error,
        "the decline is not the worker's failure: {out:?}"
    );
    assert_eq!(
        *handle.log.lock().unwrap(),
        ["consent", "review Declined", "batch"]
    );
    assert_eq!(
        std::fs::read_to_string(app.join("Cargo.lock")).unwrap(),
        "x"
    );
    // The same decline on the batch itself denies it.
    let user = ByAsk::new(&handle, Decision::Sent, DECLINED);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    assert!(!d.call(write_call("Cargo.lock", "y")).await.is_error);
    let denied = d.call(Call::ProposeBatch).await;
    assert!(
        denied.is_error && denied.text.starts_with("denied"),
        "{denied:?}"
    );
    assert_eq!(
        std::fs::read_to_string(app.join("Cargo.lock")).unwrap(),
        "x"
    );
}

// A proposal that reaches the host after its run ended (a call that was in
// flight when the run ended) opens no review and leaves no asked batch for
// the pane to reopen: it is refused, said, and the batch is dropped.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_proposal_of_a_run_that_ended_opens_no_review() {
    let (_dir, home, host) = fixture();
    project(&home);
    let fake = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    fake.ended.store(true, std::sync::atomic::Ordering::SeqCst);
    let out = d.call(Call::ProposeBatch).await;
    assert!(out.is_error, "{out:?}");
    assert!(out.text.contains("the run ended"), "{out:?}");
    assert!(user.asks.lock().unwrap().is_empty(), "no review was asked");
    assert!(
        host.review_batch(PANE, false).is_none(),
        "no orphan is left for a later y"
    );
}

// A passive change asks nothing before its batch review.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_passive_change_goes_straight_to_the_batch_review() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(*handle.log.lock().unwrap(), ["batch"]);
}

// Spec "Cheap author, no consent" and "A cheap author needs no consent"
// (17.2, D21): a cheap author's staged change is reviewed whatever its tier,
// `passive`, `medium` or `high`, with no consent ask, and the batch review
// follows. The non-cheap GUARDs are the tests above: a `high` change asks
// consent first, a declined one goes on unreviewed, a `passive` one runs no
// review.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cheap_authors_change_is_reviewed_at_every_tier_with_no_consent_ask() {
    for (tier, path) in [
        (None, "new.rs"),
        (Some(Tier::Medium), "new.rs"),
        (None, "Cargo.lock"),
    ] {
        let (_dir, home, host) = fixture();
        project(&home);
        let mut fake = Scoped::over(&home, &["~/dev/app"]);
        let only = Arc::get_mut(&mut fake).unwrap();
        (only.cheap, only.tier) = (true, tier);
        let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
        let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
        assert!(!d.call(write_call(path, "x")).await.is_error);
        let out = d.call(Call::ProposeBatch).await;
        assert!(!out.is_error, "{out:?}");
        assert_eq!(
            *fake.log.lock().unwrap(),
            ["review Mandatory", "batch"],
            "{path} {tier:?}"
        );
        let asks = user.asks.lock().unwrap().clone();
        assert!(
            !asks
                .iter()
                .any(|ask| matches!(ask, ApprovalAsk::Consent { .. })),
            "{asks:?}"
        );
    }
}

// Spec "A model review does not time out its author" (17.4, D6): the host
// holds the worker's own count through the run manager for the consent and
// review span, a cheap author's and a strong author's `high` one alike, and
// lets go when the review returns. A change that is not reviewed holds
// nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_review_span_holds_the_authors_own_clock_and_only_it() {
    for (cheap, path, held) in [
        (true, "new.rs", vec![1]),
        (false, "Cargo.lock", vec![1]),
        (false, "new.rs", vec![]),
    ] {
        let (_dir, home, host) = fixture();
        project(&home);
        let mut fake = Scoped::over(&home, &["~/dev/app"]);
        Arc::get_mut(&mut fake).unwrap().cheap = cheap;
        let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
        let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
        assert!(!d.call(write_call(path, "x")).await.is_error);
        assert!(!d.call(Call::ProposeBatch).await.is_error);
        assert_eq!(*fake.held.lock().unwrap(), held, "{path} cheap={cheap}");
        assert_eq!(fake.own.count(), 0, "let go after the review");
    }
}

// Spec "A cheap author needs no consent", bypass path (17.3, PR11): a cheap
// author whose batch the user denied and that proposes again is reviewed
// again, mandatory, before the second batch review.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cheap_author_proposing_again_after_a_denial_is_reviewed_again() {
    let (_dir, home, host) = fixture();
    project(&home);
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    Arc::get_mut(&mut fake).unwrap().cheap = true;
    let user = ByAsk::new(&fake, Decision::Sent, DECLINED);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("new.rs", "one")).await.is_error);
    assert!(d.call(Call::ProposeBatch).await.is_error, "denied");
    assert!(!d.call(write_call("new.rs", "two")).await.is_error);
    assert!(d.call(Call::ProposeBatch).await.is_error, "denied again");
    assert_eq!(
        *fake.log.lock().unwrap(),
        ["review Mandatory", "batch", "review Mandatory", "batch"]
    );
}

// Spec "One correction at most" with a cheap author (17.3, D7 mapping): the
// correction worker of a cheap author's review is not a new author. It
// cannot propose, so its restage starts no second review and asks nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cheap_authors_correction_is_not_a_new_author() {
    let (_dir, home, host) = fixture();
    project(&home);
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    let only = Arc::get_mut(&mut fake).unwrap();
    (only.cheap, only.corrector) = (true, true);
    let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("new.rs", "fixed")).await.is_error);
    assert!(d.call(Call::ProposeBatch).await.is_error);
    assert!(fake.log.lock().unwrap().is_empty());
}

// Spec (One correction at most): the correction worker stages its fixes in
// the pane's batch; the worker under review proposes it. Asks nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_correction_worker_cannot_propose_the_batch() {
    let (_dir, home, host) = fixture();
    project(&home);
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    Arc::get_mut(&mut fake).unwrap().corrector = true;
    let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(out.is_error, "{out:?}");
    assert!(out.text.contains("correction"), "{out:?}");
    assert!(fake.log.lock().unwrap().is_empty(), "nothing asked");
}

// Spec (Each lens runs as a read-only worker over the staged change): a
// read-only review worker reads the staged text, marked pending.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_worker_reads_the_staged_view_and_cannot_stage() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = Scripted::new(Decision::Sent);
    let w = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!w.call(write_call("a.rs", "staged text")).await.is_error);
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.families = Toolset::ReadOnly.families();
    scope.stage_key = Some(StageKey::Pane(PANE));
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let lens = host.dispatch(scope);
    let seen = lens.call(read("a.rs")).await;
    assert!(seen.text.contains("staged text"), "{seen:?}");
    assert!(seen.text.contains("pending, not on disk"), "{seen:?}");
    let write = lens.call(write_call("evil.rs", "x")).await;
    assert!(write.is_error, "{write:?}");
}

/// A writer whose rows are kept.
fn writer_rows(
    host: &Arc<ToolHost>,
    home: &Path,
    handle: Arc<dyn Orchestra>,
    approver: Arc<dyn Approver>,
) -> (Arc<dyn Dispatch>, Arc<Mutex<Vec<StreamEvent>>>) {
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, home, handle);
    scope.families = Toolset::ReadOnly.families().with(Family::Write);
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = approver;
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    let rows = Arc::new(Mutex::new(Vec::new()));
    let kept = rows.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            kept.lock().unwrap().push(event);
        }
    });
    (host.dispatch(scope), rows)
}

fn result_summaries(rows: &Mutex<Vec<StreamEvent>>) -> Vec<(ToolStatus, String)> {
    let rows = rows.lock().unwrap();
    rows.iter()
        .filter_map(|event| match event {
            StreamEvent::ToolResult {
                status, summary, ..
            } => Some((*status, summary.clone())),
            _ => None,
        })
        .collect()
}

// W5: an ask nobody answered (cancelled, expired) is recorded as such, never
// as the user's decline.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_consent_nobody_answered_is_not_recorded_as_a_decline() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Denied("turn ended"), Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let log = handle.log.lock().unwrap().clone();
    assert_eq!(log[1], "review Unanswered(\"turn ended\")", "{log:?}");
}

// W5: a review that cannot start shows a row of its own and the batch goes on
// to the user's review.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_that_cannot_start_is_shown_and_the_batch_goes_on() {
    let (_dir, home, host) = fixture();
    project(&home);
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    Arc::get_mut(&mut fake).unwrap().start_error = Some("the run ended");
    let user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
    let (d, rows) = writer_rows(&host, &home, fake.clone(), user);
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    tokio::task::yield_now().await;
    let seen = result_summaries(&rows);
    assert!(
        seen.iter()
            .any(|(status, text)| *status == ToolStatus::Error
                && text.contains("review could not start: the run ended")),
        "{seen:?}"
    );
    assert_eq!(fake.log.lock().unwrap().last().unwrap(), "batch");
}

// W5: a staged set that cannot be read is never taken for passive: a row
// says so, no review runs and the batch still reaches the user.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unreadable_staged_set_is_said_and_never_passive() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.families = Toolset::ReadOnly.families().with(Family::Write);
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = user;
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    let rows = Arc::new(Mutex::new(Vec::new()));
    let kept = rows.clone();
    tokio::spawn(async move {
        while let Some(event) = rx.recv().await {
            kept.lock().unwrap().push(event);
        }
    });
    super::review::before_batch_with(&host, &scope, async { None }).await;
    tokio::task::yield_now().await;
    let seen = result_summaries(&rows);
    assert!(
        seen.iter()
            .any(|(status, text)| *status == ToolStatus::Error
                && text.contains("could not read the staged changes")),
        "{seen:?}"
    );
    assert!(handle.log.lock().unwrap().is_empty(), "no ask, no review");
}

// W5: a failed join is `None`, not an empty (passive) set.
#[tokio::test]
async fn a_failed_read_of_the_staged_set_is_none_not_empty() {
    let failed = tokio::task::spawn_blocking(|| -> Vec<Change> { panic!("boom") }).await;
    assert_eq!(super::review::joined(failed), None);
    assert_eq!(super::review::joined(Ok(Vec::new())), Some(Vec::new()));
}

// W1: a path staged while the review ran (a sibling worker, or the
// correction going beyond its blockers) was not reviewed: the run manager
// is told, with its tier.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_path_staged_during_the_review_is_reported_as_not_reviewed() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    let other = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    *handle.sibling.lock().unwrap() = Some((other, "Cargo.toml"));
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let log = handle.log.lock().unwrap().clone();
    assert_eq!(
        log[..3],
        [
            "consent",
            "review Granted",
            "staged Cargo.toml High reviewed=true"
        ],
        "{log:?}"
    );
    assert_eq!(log[3], "batch");
}

// W1: with no review at all (a passive set), a high path that got into the
// batch after the assessment is still reported, as not reviewed.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_high_path_staged_after_a_passive_assessment_is_reported() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    // The assessment saw only `new.rs`: `Cargo.lock` came after it.
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.families = Toolset::ReadOnly.families().with(Family::Write);
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = user;
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let seen = vec![Change {
        path: "new.rs".into(),
        size: Some(9),
        hash: "h".into(),
        applied: false,
    }];
    super::review::before_batch_with(&host, &scope, async { Some(seen) }).await;
    assert_eq!(
        *handle.log.lock().unwrap(),
        ["staged Cargo.lock High reviewed=false"]
    );
}

// W6: a review worker reads a file that is only staged (not on disk yet)
// inside the run's scope with no prompt; a path outside the scope is refused,
// not asked, and the review is told it could not be read.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_worker_reads_staged_only_files_in_scope_and_never_asks() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = Scripted::new(Decision::Sent);
    let w = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    assert!(!w.call(write_call("fresh.rs", "only staged")).await.is_error);
    let reader = Scripted::new(Decision::Denied("must not be asked"));
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.families = Toolset::ReadOnly.families();
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = reader.clone();
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let lens = host.dispatch(scope);
    let seen = lens.call(read("fresh.rs")).await;
    assert!(seen.text.contains("only staged"), "{seen:?}");
    // Harmless probes are refused to the worker with a reason, asked of
    // nobody, and do not make the review incomplete.
    for probe in [
        "../other/a.rs",
        ".git/config",
        "node_modules/x",
        "~/.ssh/id",
        "/etc/passwd",
    ] {
        let out = lens.call(read(probe)).await;
        assert!(out.is_error, "{probe}: {out:?}");
    }
    assert!(reader.asked.lock().unwrap().is_empty(), "never asked");
    let told =
        |log: &Mutex<Vec<String>>| log.lock().unwrap().iter().any(|l| l.starts_with("unread"));
    assert!(!told(&handle.log), "{:?}", handle.log);
    // A staged file the scope no longer lets the worker read is counted.
    handle.cancel();
    let gone = lens.call(read("fresh.rs")).await;
    assert!(gone.is_error, "{gone:?}");
    assert!(told(&handle.log), "{:?}", handle.log);
}

// W-D: a reviewed file re-staged with other content while the review ran is
// reported as changed after the review.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_reviewed_file_restaged_during_the_review_is_reported_as_changed() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = ByAsk::new(&handle, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), user.clone());
    let other = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    *handle.sibling.lock().unwrap() = Some((other, "Cargo.lock"));
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let log = handle.log.lock().unwrap().clone();
    assert_eq!(
        log[..3],
        [
            "consent",
            "review Granted",
            "changed Cargo.lock High reviewed=true"
        ],
        "{log:?}"
    );
}

// T10: every spelling of a secret file, and the same name under another
// folder of the run (a worker's own cwd, where nothing exists), reaches the
// ask as `Refused`, so the approval mode can answer it with the refusal and
// no prompt. The answer comes back as the one refusal text, reading nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn every_spelling_of_a_secret_is_refused_at_the_ask_with_the_one_text() {
    let (_dir, home, host) = fixture();
    project(&home);
    std::fs::write(home.join("dev/app/.env"), "SECRET=1").unwrap();
    std::fs::create_dir_all(home.join("dev/app/cli-cwd")).unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let abs = home.join("dev/app/.env").to_str().unwrap().to_owned();
    let elsewhere = home
        .join("dev/app/cli-cwd/.env")
        .to_str()
        .unwrap()
        .to_owned();
    for input in [
        ".env",
        "./.env",
        "sub/../.env",
        "~/dev/app/.env",
        abs.as_str(),
        elsewhere.as_str(),
        "cli-cwd/.env",
    ] {
        let (mut scope, mut rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
        let approver = Scripted::new(Decision::Unprompted);
        scope.approver = approver.clone();
        let out = host.dispatch(scope).call(read(input)).await;
        let _ = pair(&events(&mut rx));
        let asked = approver.asked.lock().unwrap().clone();
        assert!(
            matches!(
                asked.as_slice(),
                [ApprovalAsk::WorkerRead {
                    reach: Reach::Refused,
                    cloud: true,
                    ..
                }]
            ),
            "{input}: {asked:?}"
        );
        assert_eq!(out.text, REFUSED, "{input}");
        assert!(out.is_error, "{input}");
    }
}

// D8: a CLI worker joins a relative path to its private cwd; the path means
// the project's file. It is read from the project, unasked, and never offered
// for approval.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_path_under_the_cli_cwd_is_read_from_the_project_and_never_asked() {
    let (_dir, home, host) = fixture();
    project(&home);
    let cwd = home.join(".local/share/lazarobox/cli-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let input = cwd.join("a.rs");
    let (mut scope, mut rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.cli = true;
    let approver = Scripted::new(Decision::Denied("must not be asked"));
    scope.approver = approver.clone();
    let out = host
        .dispatch(scope)
        .call(read(input.to_str().unwrap()))
        .await;
    let (_, ask, status, _) = pair(&events(&mut rx));
    assert!(out.text.contains("inside the scope"), "{out:?}");
    assert_eq!(status, ToolStatus::Ok);
    assert_eq!(ask, None);
    assert!(approver.asked.lock().unwrap().is_empty());
}

// D8: the rewrite is for CLI turns; a server engine's path is judged as typed
// (and so asked), and the row says when a path was rewritten.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn only_a_cli_turn_has_its_cli_cwd_paths_rewritten_and_the_row_says_so() {
    let (_dir, home, host) = fixture();
    project(&home);
    let cwd = home.join(".local/share/lazarobox/cli-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let input = cwd.join("a.rs");
    for cli in [false, true] {
        let (mut scope, mut rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
        scope.cli = cli;
        scope.approver = Scripted::new(Decision::Denied("declined"));
        let out = host
            .dispatch(scope)
            .call(read(input.to_str().unwrap()))
            .await;
        let seen = events(&mut rx);
        let row = seen.iter().find_map(|e| match e {
            StreamEvent::ToolCall { summary, .. } => Some(summary.clone()),
            _ => None,
        });
        let row = row.expect("a row");
        assert_eq!(out.is_error, !cli, "{out:?}");
        assert_eq!(row.ends_with("(from cli-cwd path)"), cli, "{row}");
    }
}

// D8: the note on the row is never cut, whatever the path's length.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_cli_cwd_note_survives_a_long_path() {
    let (_dir, home, host) = fixture();
    project(&home);
    let cwd = home.join(".local/share/lazarobox/cli-cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let long = format!("{}/{}.rs", cwd.display(), "d".repeat(400));
    let (mut scope, mut rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
    scope.cli = true;
    host.dispatch(scope).call(read(&long)).await;
    let row = events(&mut rx).iter().find_map(|e| match e {
        StreamEvent::ToolCall { summary, .. } => Some(summary.clone()),
        _ => None,
    });
    assert!(row.expect("a row").ends_with("(from cli-cwd path)"));
}

// D4: the diff text a review prompt carries is built from the staged batch,
// only for paths the review may read; the others are named and not shown.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_staged_diff_holds_readable_paths_and_names_the_others() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = Scripted::new(Decision::Sent);
    let w = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    assert!(!w.call(write_call("fresh.rs", "only staged")).await.is_error);
    let origin = home.join("dev/app");
    let key = StageKey::Pane(PANE);
    let all = host.staged_diff(key, &origin, |_| true).await.unwrap();
    assert!(all.skipped.is_empty(), "{all:?}");
    assert_eq!(all.files.len(), 1);
    assert_eq!(all.files[0].path, "fresh.rs");
    assert_eq!(all.files[0].text, "only staged");
    let none = host.staged_diff(key, &origin, |_| false).await.unwrap();
    assert!(none.files.is_empty(), "{none:?}");
    assert_eq!(none.skipped, ["fresh.rs"]);
}

// #583: a worker asks no one before it stages, so `edit_file` on a template it
// may not read would tell it what the file holds. It can still write one.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_worker_writes_an_env_template_but_cannot_probe_one_with_edit() {
    let (_dir, home, host) = fixture();
    project(&home);
    let app = home.join("dev/app");
    std::fs::write(app.join(".env.sample"), "TOKEN=abc\n").unwrap();
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let d = writer(
        &host,
        Locality::Cloud,
        &home,
        handle,
        Scripted::new(Decision::Unprompted),
    );
    let probe = Call::EditFile {
        path: ".env.sample".into(),
        old: "TOKEN=abc".into(),
        new: "TOKEN=x".into(),
    };
    let out = d.call(probe).await;
    assert_eq!(
        out.text,
        format!("{REFUSED} (paths are relative to the chat's folder ~/dev/app)")
    );
    let staged = d.call(write_call(".env.example", "A=1\n")).await;
    assert!(!staged.is_error, "{staged:?}");
}

// #583: a worker cannot be asked, so a write over an existing template gets
// one refusal whatever the file holds. A new template still stages.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_worker_write_over_an_existing_env_template_is_refused_whatever_it_holds() {
    let (_dir, home, host) = fixture();
    project(&home);
    let app = home.join("dev/app");
    let files = [
        (".env.plain.example", "A=1\n".to_owned()),
        (
            ".env.secret.example",
            "KEY=sk-abcDEF1234567890abcdef\n".to_owned(),
        ),
        (".env.crlf.example", "A=1\r\nB=2\r\n".to_owned()),
        (".env.big.example", "A=1\n".repeat(30_000)),
    ];
    for (name, content) in &files {
        std::fs::write(app.join(name), content).unwrap();
    }
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let d = writer(
        &host,
        Locality::Cloud,
        &home,
        handle,
        Scripted::new(Decision::Unprompted),
    );
    let mut answers = Vec::new();
    for (name, _) in &files {
        answers.push(d.call(write_call(name, "x\n")).await);
    }
    assert!(answers.iter().all(|a| a.is_error), "{answers:?}");
    assert!(
        answers.iter().all(|a| a.text == answers[0].text),
        "{answers:?}"
    );
    assert!(answers[0].text.starts_with(REFUSED), "{answers:?}");
    let fresh = d.call(write_call(".env.new.example", "A=1\n")).await;
    assert!(!fresh.is_error, "{fresh:?}");
}

// #583: a review worker's read tools refuse an env template, so its prompt
// names the file and carries none of its text, whatever `allow` says.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[tokio::test]
async fn a_review_prompt_never_carries_an_env_template() {
    let (_dir, home, host) = fixture();
    project(&home);
    let app = home.join("dev/app");
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = Scripted::new(Decision::Unprompted);
    let w = writer(&host, Locality::Cloud, &home, handle, user);
    let staged = w.call(write_call(".env.sample", "NEW=kept\n")).await;
    assert!(!staged.is_error, "{staged:?}");
    let key = StageKey::Pane(PANE);
    let diff = host.staged_diff(key, &app, |_| true).await.unwrap();
    assert!(diff.files.is_empty(), "{diff:?}");
    assert!(!format!("{diff:?}").contains("NEW=kept"), "{diff:?}");
    assert_eq!(diff.skipped, [".env.sample"]);
}

// DIAGNOSIS (investigate/orch-orphans, F1): a worker's proposed batch whose ask
// ended with the turn (`ENDED`) stays as an orphan, and the review the pane
// then opens for it (`Stages::review` -> `BatchReview::new`) has no worker
// label, so the user answers a batch of an ended run with no name on it.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_orphan_review_of_a_workers_batch_keeps_the_worker_label() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let ended = Scripted::new(Decision::Denied(ENDED));
    let d = writer(&host, Locality::Cloud, &home, handle, ended);
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(d.call(Call::ProposeBatch).await.is_error);
    let (_, review) = host.review_batch(PANE, false).expect("an orphan to review");
    assert_eq!(review.label(), Some("1/1 review claude>opus"));
}

// The worker staged and its turn ended before `propose_batch` (a cancel, an
// early end): the batch was never sealed, yet the review of the orphan names
// the worker. No receipt is made up: no review covered an unsealed batch.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_orphan_review_of_a_never_proposed_batch_keeps_the_worker_label() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let unprompted = Scripted::new(Decision::Unprompted);
    let d = writer(&host, Locality::Cloud, &home, handle, unprompted);
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    let (_, review) = host.review_batch(PANE, false).expect("an orphan to review");
    assert_eq!(review.label(), Some("1/1 review claude>opus"));
    assert_eq!(review.receipt(), None);
}

// A correction worker stages into its proposer's batch (S7b). If the proposer
// ends before it seals, the orphan is still the proposer's: its label and its
// worker key, never the correction's.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_correction_staging_in_a_proposers_batch_does_not_take_its_label() {
    use crate::core::ai::orchestra::WorkerKey;
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let batch = StageKey::Worker(
        PANE,
        WorkerKey {
            run: RunId(1),
            worker: WorkerId(1),
        },
    );
    for number in [1, 2] {
        let (mut scope, _rx) = worker_in_app(Locality::Cloud, &home, handle.clone());
        scope.families = Toolset::ReadOnly.families().with(Family::Write);
        scope.stage_key = Some(batch);
        scope.approver = Scripted::new(Decision::Unprompted);
        if let Some(read) = scope.read_scope.as_mut() {
            read.worker = WorkerId(number);
        }
        let (tx, mut rx) = mpsc::channel(64);
        scope.events = tx;
        tokio::spawn(async move { while rx.recv().await.is_some() {} });
        let file = format!("f{number}.rs");
        let call = write_call(&file, "fn x() {}");
        let out = host.dispatch(scope).call(call).await;
        assert!(!out.is_error, "{out:?}");
    }
    let (_, review) = host.review_batch(PANE, false).expect("an orphan to review");
    assert_eq!(review.label(), Some("1/1 review claude>opus"));
    assert_eq!(
        review.worker(),
        Some(WorkerKey {
            run: RunId(1),
            worker: WorkerId(1)
        })
    );
}

// A batch the chat staged itself has no worker: its orphan stays unlabelled.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_orphan_review_of_a_plain_chat_batch_has_no_label() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (mut scope, _rx) = scope(Locality::Cloud, &home);
    scope.origin = home.join("dev/app");
    scope.families = Toolset::ReadOnly.families().with(Family::Write);
    scope.stage_key = Some(StageKey::Pane(PANE));
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    let d = host.dispatch(scope);
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    let (_, review) = host.review_batch(PANE, false).expect("an orphan to review");
    assert_eq!(review.label(), None);
}

/// A run manager that records `needs_specification` and says the worker has
/// closed once it did.
struct Clarifies {
    asked: Mutex<Vec<String>>,
}

impl Clarifies {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl Orchestra for Clarifies {
    fn call(&self, _: OrchCall) -> BoxFuture<'static, Outcome> {
        async { unreachable!("no orchestration call") }.boxed()
    }

    fn allows(&self, _: RunId, _: WorkerId, _: &SecretRoots, _: &Path, _: &str) -> Option<PathBuf> {
        None
    }

    fn clarify(&self, _: RunId, _: WorkerId, what: &str) -> bool {
        let mut asked = self.asked.lock().unwrap();
        asked.push(what.to_owned());
        asked.len() == 1
    }

    fn clarifying(&self, _: RunId, _: WorkerId) -> bool {
        !self.asked.lock().unwrap().is_empty()
    }
}

fn needs(what: &str) -> Call {
    Call::NeedsSpecification { what: what.into() }
}

// W8c 20.1: only a `simple` worker has the tool; a `code` or `review`
// worker and the coordinator get an unknown tool, and nothing is recorded.
#[tokio::test]
async fn only_a_simple_worker_may_call_needs_specification() {
    let (_dir, home, host) = fixture();
    let cases: [(&str, Option<Toolset>); 4] = [
        ("code", Some(Toolset::Code)),
        ("review", Some(Toolset::ReadOnly)),
        ("coordinator", None),
        ("simple", Some(Toolset::Simple)),
    ];
    for (what, toolset) in cases {
        let handle = Clarifies::new();
        let (mut scope, mut rx) = match toolset {
            Some(toolset) => {
                let (mut scope, rx) = worker(Locality::Local, &home, handle.clone());
                scope.families = toolset.families();
                (scope, rx)
            }
            None => orchestrator(&home, Some(handle.clone())),
        };
        scope.approver = Scripted::new(Decision::Sent);
        let out = host.dispatch(scope).call(needs("which file?")).await;
        let recorded = handle.asked.lock().unwrap().len();
        if what == "simple" {
            assert!(!out.is_error, "{out:?}");
            assert_eq!(recorded, 1);
            let (_, ask, status, _) = pair(&events(&mut rx));
            assert_eq!((ask, status), (None, ToolStatus::Ok));
        } else {
            refused_unknown(&out, &mut rx, what);
            assert_eq!(recorded, 0, "{what}");
        }
    }
}

// W8c 20.2: after the call, a write tool and a command are refused with a
// fixed text, unasked and unstaged; a second question is not recorded.
#[tokio::test]
async fn a_worker_that_asked_writes_and_runs_nothing_more() {
    let (_dir, home, host) = fixture();
    let handle = Clarifies::new();
    let (mut scope, mut rx) = worker(Locality::Local, &home, handle.clone());
    scope.families = Toolset::Simple.families();
    let approver = Scripted::new(Decision::Sent);
    scope.approver = approver.clone();
    let d = host.dispatch(scope);
    assert!(!d.call(needs("which file?")).await.is_error);
    let calls = [
        write_call("a.rs", "fn x() {}"),
        Call::ProposeBatch,
        Call::RunCommand {
            args: json!({"program": "cargo", "args": ["test"]}),
        },
    ];
    for call in calls {
        let out = d.call(call).await;
        assert!(
            out.is_error && out.text.contains("clearer brief"),
            "{out:?}"
        );
    }
    let again = d.call(needs("another")).await;
    assert!(again.is_error, "{again:?}");
    assert!(approver.asked.lock().unwrap().is_empty());
    let _ = events(&mut rx);
}

/// An approver whose ask first records the worker's `needs_specification`
/// (a parallel call of the same turn), then approves.
struct Closes(Arc<Scoped>);

impl Approver for Closes {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        self.0
            .closed
            .store(true, std::sync::atomic::Ordering::SeqCst);
        async { Decision::Sent.into() }.boxed()
    }
}

// W8c review fix: a call that passed the pre-flight and waited for the user
// is judged again after the answer. A batch approved after the worker asked
// for a clearer brief is not applied: it is denied and discarded, visibly.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_batch_approved_after_the_worker_asked_is_not_applied() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let d = writer(
        &host,
        Locality::Cloud,
        &home,
        handle.clone(),
        Arc::new(Closes(handle.clone())),
    );
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(
        out.is_error && out.text.starts_with("denied") && out.text.contains("clearer brief"),
        "{out:?}"
    );
    assert!(!home.join("dev/app/new.rs").exists());
    // A write after the closing is refused too.
    let late = d.call(write_call("later.rs", "fn y() {}")).await;
    assert!(
        late.is_error && late.text.contains("clearer brief"),
        "{late:?}"
    );
}

/// The text of `n` code rows, as a staged file of `n` counted lines.
#[cfg(target_os = "linux")]
fn rows(n: usize) -> String {
    "let x = 1;\n".repeat(n)
}

/// A `simple` worker of a fake run, with the limit answered by `limit`.
#[cfg(target_os = "linux")]
fn limited(home: &Path, cheap: bool, limit: Decision) -> (Arc<Scoped>, Arc<ByAsk>) {
    for dir in ["src", "tests"] {
        std::fs::create_dir_all(home.join("dev/app").join(dir)).unwrap();
    }
    let mut fake = Scoped::over(home, &["~/dev/app"]);
    let only = Arc::get_mut(&mut fake).unwrap();
    (only.limited, only.cheap) = (true, cheap);
    let user = ByAsk::limited(&fake, Decision::Sent, Decision::Sent, limit);
    (fake, user)
}

// 22.1 (D14, spec "401 counted lines asks", "Ask first, review after"): a
// `simple` worker's 401-line file gets ONE limit ask, labelled with the
// worker, before the mandatory review and the seal.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_over_the_limit_asks_before_the_review_and_the_batch() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = limited(&home, true, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(
        *fake.log.lock().unwrap(),
        ["limit", "review Mandatory", "batch"]
    );
    let asks = user.asks.lock().unwrap().clone();
    let ApprovalAsk::Limit {
        worker,
        label,
        over,
        outside,
    } = &asks[0]
    else {
        panic!("{asks:?}");
    };
    assert_eq!(worker.worker, WorkerId(1));
    assert_eq!(label, "1/1 review claude>opus");
    assert_eq!(over.len(), 1);
    assert_eq!((over[0].path.as_str(), over[0].lines), ("src/a.rs", 401));
    assert!(outside.is_empty());
    let ids = user.ids.lock().unwrap().clone();
    assert_ne!(ids[0].0, ids[1].0, "the limit ask has a wait of its own");
}

// 22.1: 400 counted lines asks nothing, and neither does a test file of 900.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_within_the_limit_or_a_test_file_goes_straight_to_the_batch() {
    for (path, n) in [("src/a.rs", 400), ("tests/a.rs", 900)] {
        let (_dir, home, host) = fixture();
        project(&home);
        let (fake, user) = limited(&home, false, Decision::Sent);
        let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
        assert!(!d.call(write_call(path, &rows(n))).await.is_error);
        assert!(!d.call(Call::ProposeBatch).await.is_error);
        assert_eq!(*fake.log.lock().unwrap(), ["batch"], "{path}");
    }
}

// 22.2 (clock, risk 4): the author's own count holds while the limit ask
// waits, and is let go after it.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_limit_ask_holds_the_authors_own_clock() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = limited(&home, false, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(*user.limit_held.lock().unwrap(), vec![1]);
    assert_eq!(fake.own.count(), 0, "let go after the answer");
}

// 22.4 (owner item 6, spec "Split ends the worker", "Split discards the
// staged batch"): `n` or Esc discards the whole staged batch with the count
// shown, records the split, and nothing is reviewed or proposed.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_split_discards_the_staged_batch_and_says_how_many() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = limited(&home, true, DECLINED);
    let (d, seen) = writer_rows(&host, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    assert!(!d.call(write_call("src/b.rs", "x")).await.is_error);
    // A folder is no file: it is discarded too but never counted.
    let dir = Call::CreateDir {
        path: "src/sub".into(),
    };
    assert!(!d.call(dir).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(
        out.text.contains("split chosen: 2 staged files discarded"),
        "{out:?}"
    );
    assert_eq!(*fake.log.lock().unwrap(), ["limit", "split src/a.rs"]);
    let origin = home.join("dev/app");
    let staged = host.staged_changes(StageKey::Pane(PANE), &origin).await;
    assert_eq!(staged, Some(Vec::new()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let notices: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Notice(line) => Some(line.clone()),
            _ => None,
        })
        .collect();
    let said = notices
        .iter()
        .any(|n| n.contains("split chosen: 2 staged files discarded"));
    assert!(said, "{notices:?}");
    // The worker may not write again: the split ended its work, and the
    // refusal says so (not that it asked for a clearer brief).
    let late = d.call(write_call("src/c.rs", "x")).await;
    assert!(late.is_error, "{late:?}");
    assert!(
        late.text.contains("split") && !late.text.contains("clearer brief"),
        "{late:?}"
    );
}

// 22.4, 22.7: an ask nobody answered (cancelled, expired) is no split: the
// batch stays staged, nothing is recorded, and proposing again asks again.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_limit_ask_nobody_answered_discards_nothing_and_asks_again() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = limited(&home, false, Decision::Denied("turn ended"));
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    for _ in 0..2 {
        let out = d.call(Call::ProposeBatch).await;
        assert!(out.is_error && out.text.contains("not answered"), "{out:?}");
    }
    assert_eq!(*fake.log.lock().unwrap(), ["limit", "limit"]);
    let origin = home.join("dev/app");
    let staged = host.staged_changes(StageKey::Pane(PANE), &origin).await;
    assert_eq!(staged.map(|s| s.len()), Some(1));
}

/// A `simple` worker whose brief lists only `outputs`.
#[cfg(target_os = "linux")]
fn briefed(
    home: &Path,
    limit: Decision,
    outputs: &'static [&'static str],
) -> (Arc<Scoped>, Arc<ByAsk>) {
    for dir in ["src", "tests"] {
        std::fs::create_dir_all(home.join("dev/app").join(dir)).unwrap();
    }
    let mut fake = Scoped::over(home, &["~/dev/app"]);
    let only = Arc::get_mut(&mut fake).unwrap();
    (only.limited, only.outputs) = (true, Some(outputs));
    let user = ByAsk::limited(&fake, Decision::Sent, Decision::Sent, limit);
    (fake, user)
}

// 22.5 (C, F, spec "Unlisted file inside the scope asks"): a staged file the
// brief does not list is named in the SAME ask as the file over the limit.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_unlisted_file_is_named_in_the_same_ask_as_the_limit() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = briefed(&home, Decision::Sent, &["src/a.rs"]);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    assert!(!d.call(write_call("src/b.rs", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let asks = user.asks.lock().unwrap().clone();
    let limits: Vec<_> = (asks.iter())
        .filter(|ask| matches!(ask, ApprovalAsk::Limit { .. }))
        .collect();
    assert_eq!(limits.len(), 1, "{asks:?}");
    let ApprovalAsk::Limit { over, outside, .. } = limits[0] else {
        panic!("{asks:?}");
    };
    assert_eq!(over.len(), 1);
    assert_eq!(*outside, ["src/b.rs"]);
}

// 22.5: a file inside the brief and under the limit asks nothing.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn files_the_brief_lists_ask_nothing() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = briefed(&home, Decision::Sent, &["src/a.rs"]);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("src/a.rs", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(*fake.log.lock().unwrap(), ["batch"]);
}

// 22.5 (K2): an ask that lists only outside files: `y` keeps the batch,
// `n` or Esc discards it with the decline wording, which is no split.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_outside_only_ask_keeps_on_y_and_declines_on_n_without_a_split() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = briefed(&home, Decision::Sent, &["src/a.rs"]);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("src/b.rs", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(*fake.log.lock().unwrap(), ["limit", "batch"]);

    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = briefed(&home, DECLINED, &["src/a.rs"]);
    let (d, seen) = writer_rows(&host, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("src/a.rs", "x")).await.is_error);
    assert!(!d.call(write_call("src/b.rs", "x")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    let said = "writes outside the brief declined: 2 staged files discarded";
    assert!(out.text.contains(said), "{out:?}");
    assert_eq!(*fake.log.lock().unwrap(), ["limit"], "no split recorded");
    let origin = home.join("dev/app");
    let staged = host.staged_changes(StageKey::Pane(PANE), &origin).await;
    assert_eq!(staged, Some(Vec::new()));
    tokio::time::sleep(Duration::from_millis(50)).await;
    let notices: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Notice(line) => Some(line.clone()),
            _ => None,
        })
        .collect();
    assert!(notices.iter().any(|n| n.contains(said)), "{notices:?}");
}

// 22.5 (spec "Outside the scope is refused, not asked", GUARD): a secret path
// and a path outside the chat's root are refused at staging, never asked.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_secret_or_out_of_root_write_is_refused_and_never_asked() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = briefed(&home, Decision::Sent, &["src/a.rs"]);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    for path in [".env", "../other/x.rs"] {
        let out = d.call(write_call(path, "x")).await;
        assert!(out.is_error, "{path}: {out:?}");
    }
    assert!(user.asks.lock().unwrap().is_empty());
}

// Review fix 2: a correction or a sibling stages into the author's batch while
// its review runs, so the lines are counted again at the seal: a file that
// crossed 400 there asks, naming only what was not asked about.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_that_crosses_the_limit_during_the_review_asks_before_the_seal() {
    let (_dir, home, host) = fixture();
    project(&home);
    for dir in ["src", "tests"] {
        std::fs::create_dir_all(home.join("dev/app").join(dir)).unwrap();
    }
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    let only = Arc::get_mut(&mut fake).unwrap();
    (only.limited, only.cheap, only.late) = (true, true, 401);
    let user = ByAsk::limited(&fake, Decision::Sent, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    let other = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    *fake.sibling.lock().unwrap() = Some((other, "src/b.rs"));
    assert!(!d.call(write_call("src/a.rs", &rows(300))).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(!out.is_error, "{out:?}");
    let log = fake.log.lock().unwrap().clone();
    let log: Vec<_> = log.iter().filter(|l| !l.starts_with("staged")).collect();
    assert_eq!(log, ["review Mandatory", "limit", "batch"]);
    let asks = user.asks.lock().unwrap().clone();
    let ApprovalAsk::Limit { over, .. } = &asks[0] else {
        panic!("{asks:?}");
    };
    let paths: Vec<_> = over.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["src/b.rs"]);
}

// Review fix 2: a file already asked about and kept is not asked about twice.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_file_kept_before_the_review_is_not_asked_about_again() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = limited(&home, true, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let log = fake.log.lock().unwrap().clone();
    assert_eq!(log, ["limit", "review Mandatory", "batch"]);
}

// Review fix 3: a run that cannot be reached cannot count the lines, and the
// batch is not proposed unasked: the call ends with a visible reason.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_batch_whose_lines_cannot_be_counted_is_not_proposed() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (mut fake, _) = limited(&home, false, Decision::Sent);
    Arc::get_mut(&mut fake).unwrap().gone = true;
    let user = ByAsk::limited(&fake, Decision::Sent, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("src/a.rs", &rows(401))).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(out.is_error, "{out:?}");
    assert!(
        out.text
            .contains("could not count the staged lines: nothing is proposed"),
        "{out:?}"
    );
    assert!(fake.log.lock().unwrap().is_empty());
}

// Review: a run whose brief cannot be read cannot name the outside files, and
// the batch is not proposed unasked, as when the lines cannot be counted.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_batch_whose_outside_files_cannot_be_judged_is_not_proposed() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (mut fake, _) = briefed(&home, Decision::Sent, &["src/a.rs"]);
    Arc::get_mut(&mut fake).unwrap().outside_gone = true;
    let user = ByAsk::limited(&fake, Decision::Sent, Decision::Sent, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user);
    assert!(!d.call(write_call("src/b.rs", "x")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(out.is_error, "{out:?}");
    assert!(
        out.text.contains("could not count the staged lines"),
        "{out:?}"
    );
    assert!(fake.log.lock().unwrap().is_empty());
}

// ---- acceptance-judges S2a: the gate and the judge consent ----

/// A fake whose batches get `level` judges, and a user who answers the judge
/// consent with `judges`.
fn judged(home: &Path, level: JudgeLevel, judges: Decision) -> (Arc<Scoped>, Arc<ByAsk>) {
    let mut fake = Scoped::over(home, &["~/dev/app"]);
    Arc::get_mut(&mut fake).unwrap().level = level;
    let mut user = ByAsk::new(&fake, Decision::Sent, Decision::Sent);
    Arc::get_mut(&mut user).unwrap().judges = judges;
    (fake, user)
}

// Spec (The gate is wider than before): a low-tier one-file batch is judged,
// the consent is asked first, once, and the review is told it is judges only.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_low_tier_batch_with_a_judge_level_asks_the_judge_consent_then_reviews() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::One, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(
        *fake.log.lock().unwrap(),
        ["judges", "judges answered true", "review Judges", "batch"]
    );
    let asks = user.asks.lock().unwrap().clone();
    let ApprovalAsk::JudgeConsent { text, .. } = &asks[0] else {
        panic!("{asks:?}");
    };
    assert!(text.contains("claude"), "{text}");
}

// The judge consent is asked by a worker's batch, on that worker's session: the
// app answers to the session the ask names, so an ask that names none is
// answered on the pane's session and never reaches the waiting call.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_judge_consent_names_the_worker_session_it_is_answered_on() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::One, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let asks = user.asks.lock().unwrap().clone();
    let ask = &asks[0];
    assert!(matches!(ask, ApprovalAsk::JudgeConsent { .. }), "{ask:?}");
    assert_eq!(
        ask.worker(),
        Some(crate::core::ai::orchestra::WorkerKey::for_test(1, 1)),
        "{ask:?}"
    );
    assert!(ask.is_worker(), "{ask:?}");
}

// Spec (Read-only goal gets none; lens review keeps its own gate and ask): no
// level and a passive set means no ask and no review, as before.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn no_judge_level_asks_no_judge_consent_and_a_high_change_keeps_its_own_ask() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::None, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(*fake.log.lock().unwrap(), ["batch"]);
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    let log = fake.log.lock().unwrap().clone();
    assert_eq!(log[1..], ["consent", "review Granted", "batch"], "{log:?}");
}

// Spec (Consent once per run): three batches, one ask.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn the_judge_consent_is_asked_once_over_three_batches() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::One, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    for n in 0..3 {
        assert!(
            !d.call(write_call("new.rs", &format!("fn x{n}() {{}}")))
                .await
                .is_error
        );
        assert!(!d.call(Call::ProposeBatch).await.is_error);
    }
    let log = fake.log.lock().unwrap().clone();
    assert_eq!(log.iter().filter(|l| *l == "judges").count(), 1, "{log:?}");
    assert_eq!(log.iter().filter(|l| *l == "review Judges").count(), 3);
}

// Spec (Declined leaves changes not judged): the decline is recorded once and
// every batch still reaches the run manager, which marks it `not judged`.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_declined_judge_consent_is_recorded_and_not_asked_again() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::One, DECLINED);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    for n in 0..2 {
        assert!(
            !d.call(write_call("new.rs", &format!("fn x{n}() {{}}")))
                .await
                .is_error
        );
        assert!(!d.call(Call::ProposeBatch).await.is_error);
    }
    let log = fake.log.lock().unwrap().clone();
    assert_eq!(
        log,
        [
            "judges",
            "judges answered false",
            "review Judges",
            "batch",
            "review Judges",
            "batch"
        ]
    );
}

// Spec (Consent once per run, D10): a cancelled ask records nothing, says so
// in a row, and the next judged batch asks again.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_cancelled_judge_consent_records_nothing_and_asks_again_next_batch() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (fake, user) = judged(&home, JudgeLevel::One, Decision::Denied("turn ended"));
    let (d, rows) = writer_rows(&host, &home, fake.clone(), user.clone());
    for n in 0..2 {
        assert!(
            !d.call(write_call("new.rs", &format!("fn x{n}() {{}}")))
                .await
                .is_error
        );
        assert!(!d.call(Call::ProposeBatch).await.is_error);
    }
    tokio::task::yield_now().await;
    let log = fake.log.lock().unwrap().clone();
    assert_eq!(log.iter().filter(|l| *l == "judges").count(), 2, "{log:?}");
    assert!(
        !log.iter().any(|l| l.starts_with("judges answered")),
        "{log:?}"
    );
    let seen = result_summaries(&rows);
    assert!(
        seen.iter()
            .any(|(status, text)| *status == ToolStatus::Denied
                && text.contains("consent not answered (turn ended)")),
        "{seen:?}"
    );
}

// Spec (Declining the lens consent does not cancel the judges): the two asks
// never answer each other.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn declining_the_lens_consent_leaves_the_judge_consent_to_its_own_answer() {
    let (_dir, home, host) = fixture();
    project(&home);
    let mut fake = Scoped::over(&home, &["~/dev/app"]);
    Arc::get_mut(&mut fake).unwrap().level = JudgeLevel::Two;
    let user = ByAsk::new(&fake, DECLINED, Decision::Sent);
    let d = writer(&host, Locality::Cloud, &home, fake.clone(), user.clone());
    assert!(!d.call(write_call("Cargo.lock", "x")).await.is_error);
    assert!(!d.call(Call::ProposeBatch).await.is_error);
    assert_eq!(
        *fake.log.lock().unwrap(),
        [
            "consent",
            "judges",
            "judges answered true",
            "review Declined",
            "batch"
        ]
    );
}

// chat-write-grant D1: a worker's batch is never applied on the app's
// standing answer, only on the user's `y`; nothing reaches the disk.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_worker_batch_is_refused_the_standing_answer() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let standing = Scripted::new(Decision::Standing);
    let d = writer(&host, Locality::Cloud, &home, handle.clone(), standing);
    assert!(!d.call(write_call("new.rs", "fn x() {}")).await.is_error);
    let out = d.call(Call::ProposeBatch).await;
    assert!(out.is_error, "{out:?}");
    assert_eq!(out.text, format!("denied: {NOT_APPROVED}"));
    assert!(!home.join("dev/app/new.rs").exists());
    assert_eq!(
        paths_of(&handle.ledger.lock().unwrap()),
        [("new.rs".into(), Some(9), false)]
    );
}

/// A review worker of a chat of `~/dev/app`, whose approver must stay unused.
fn lens(
    host: &Arc<ToolHost>,
    home: &Path,
    handle: Arc<Scoped>,
) -> (Arc<dyn Dispatch>, Arc<Scripted>) {
    let approver = Scripted::new(Decision::Denied("must not be asked"));
    let (mut scope, _rx) = worker_in_app(Locality::Cloud, home, handle);
    scope.families = Toolset::ReadOnly.families();
    scope.stage_key = Some(StageKey::Pane(PANE));
    scope.approver = approver.clone();
    let (tx, mut rx) = mpsc::channel(64);
    scope.events = tx;
    tokio::spawn(async move { while rx.recv().await.is_some() {} });
    (host.dispatch(scope), approver)
}

// Spec (What a read question names): a review worker is asked nothing, so no
// answer of the user's can be applied to another file. A link in its scope,
// to another file of the chat's root, is refused.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_worker_is_asked_nothing_and_reads_through_no_link() {
    let (_dir, home, host) = fixture();
    project(&home);
    std::os::unix::fs::symlink(home.join("dev/app/b.rs"), home.join("dev/app/alias")).unwrap();
    let (lens, approver) = lens(&host, &home, Scoped::over(&home, &["~/dev/app"]));
    let out = lens.call(read("alias")).await;
    assert!(out.is_error, "{out:?}");
    assert!(!out.text.contains("picked by the scope"), "{out:?}");
    assert!(approver.asked.lock().unwrap().is_empty());
}

// The file the run's scope was judged for is the file read, or none: a link
// put there between the two is not followed to another file of the root.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_worker_reads_the_judged_file_or_nothing() {
    let (_dir, home, host) = fixture();
    project(&home);
    let (lens, _) = lens(&host, &home, Scoped::over(&home, &["~/dev/app"]));
    let (judged, other) = (home.join("dev/app/a.rs"), home.join("dev/app/b.rs"));
    crate::runtime::tools::fs::hooks::before_read(&home.join("dev/app"), move || {
        std::fs::remove_file(&judged).unwrap();
        std::os::unix::fs::symlink(other, judged).unwrap();
    });
    let out = lens.call(read("a.rs")).await;
    assert_eq!(out.text, crate::runtime::tools::fs::MOVED);
}

// The same swap for a review worker: the staged text of a file it was not
// judged for is not given to it.
// Needs the file tools: they open files with `openat2` and `/proc/self/fd`, Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_review_worker_gets_no_staged_text_of_a_file_it_was_not_judged_for() {
    let (_dir, home, host) = fixture();
    project(&home);
    let handle = Scoped::over(&home, &["~/dev/app"]);
    let user = Scripted::new(Decision::Sent);
    let w = writer(&host, Locality::Cloud, &home, handle.clone(), user);
    assert!(!w.call(write_call("b.rs", "staged b")).await.is_error);
    let (lens, _) = lens(&host, &home, handle);
    let (judged, other) = (home.join("dev/app/a.rs"), home.join("dev/app/b.rs"));
    crate::runtime::tools::fs::hooks::before_read(&home.join("dev/app"), move || {
        std::fs::remove_file(&judged).unwrap();
        std::os::unix::fs::symlink(other, judged).unwrap();
    });
    let out = lens.call(read("a.rs")).await;
    assert!(!out.text.contains("staged b"), "{out:?}");
    assert_eq!(out.text, crate::runtime::tools::fs::MOVED);
}
