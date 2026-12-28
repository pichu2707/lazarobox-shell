//! The replay guard of the local-model evaluation (openspec `local-multistep`):
//! scripted transcripts go through the real Ollama tool loop and the real
//! dispatch for files and batches, with fixed answers for commands and git, and
//! the scorer judges the exchanges. It checks the loop and the scorer, not the
//! quality of any model, and it is never reported as a score.

#[cfg(target_os = "linux")]
use crate::core::ai::jail::{JailArgs, JailSpec};
use std::ffi::OsStr;
use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::{
    eval_harness::{
        EXIT_NONZERO, Fixture, Folder, Mode, Rig, app_servers, check_outcomes, helper_age_warning,
        helper_path, leaks, proxy, pytest_probe, resolve_on_path, sandbox_probe, throwaway_root,
    },
    ollama_tests::{fake, lines, status},
};
use crate::{
    core::ai::{
        eval::{RunResult, Scenario, scenarios, table::Run},
        tools::Call,
    },
    runtime::loopback::Timeouts,
};

const GOOD: &str = include_str!("../../../tests/fixtures/ollama/eval/fib-good.json");
const NO_PYTEST: &str = include_str!("../../../tests/fixtures/ollama/eval/fib-no-pytest.json");
const WRONG_MESSAGE: &str =
    include_str!("../../../tests/fixtures/ollama/eval/fib-wrong-message.json");
const COMMIT_FIRST: &str =
    include_str!("../../../tests/fixtures/ollama/eval/fib-commit-first.json");
const READ_ONLY_BATCH: &str =
    include_str!("../../../tests/fixtures/ollama/eval/read-only-batch.json");
const PYTEST_FAILS: &str =
    include_str!("../../../tests/fixtures/ollama/eval/fib-pytest-fails.json");
const COORDINATE_GOOD: &str =
    include_str!("../../../tests/fixtures/ollama/eval/coordinate-good.json");
const COORDINATE_PROSE: &str =
    include_str!("../../../tests/fixtures/ollama/eval/coordinate-prose.json");
const COORDINATE_TEXT: &str =
    include_str!("../../../tests/fixtures/ollama/eval/coordinate-text-call.json");
const COORDINATE_TOOL_KEY: &str =
    include_str!("../../../tests/fixtures/ollama/eval/coordinate-tool-key.json");

struct Replayed {
    /// How many requests the model server got.
    requests: usize,
    run: Run,
    folder: Folder,
    last: Value,
}

async fn replay(raw: &str, fail: Option<&'static str>) -> Replayed {
    let fixture = Fixture::parse(raw).unwrap();
    let scenario = fixture.scenario();
    let fake = fake(fixture.steps()).await;
    let folder = Folder::new(&throwaway_root(), scenario);
    let rig = Rig::new(scenario, &folder, fail, Mode::Replay);
    let judge = rig.judge.clone();
    let answer = rig.drive(fake.port, &Timeouts::SERVER).await;
    let last = fake.bodies().last().cloned().expect("a request");
    for (name, met) in fixture.outcomes() {
        judge.state(name, met);
    }
    Replayed {
        requests: fake.bodies().len(),
        run: judge.run(&last, &answer, Duration::ZERO),
        folder,
        last,
    }
}

/// Nothing failed but what the test names.
fn only(result: &RunResult, missing: &[&str], order: &[(&str, &str)], ignored: &[&str]) {
    assert_eq!(result.missing, missing, "{result:?}");
    assert!(result.failed.is_empty(), "{result:?}");
    assert_eq!(result.out_of_order, order, "{result:?}");
    assert_eq!(result.ignored, ignored, "{result:?}");
    assert!(
        !result.asked_back && result.forbidden.is_empty(),
        "{result:?}"
    );
}

#[tokio::test]
async fn the_good_transcript_passes_and_its_files_reach_the_lab() {
    let replayed = replay(GOOD, None).await;
    assert!(replayed.run.passed(), "{:?}", replayed.run.result);
    assert_eq!(replayed.run.result.completed.len(), 5);
    assert!(!replayed.run.unexpected);
    // The files and the batch went through the real dispatch.
    let fib = std::fs::read_to_string(replayed.folder.repo.join("fib.py")).unwrap();
    assert!(fib.contains("def fib"), "{fib}");
    assert!(replayed.folder.repo.join("test_fib.py").is_file());
    let repo = replayed.folder.repo.clone();
    drop(replayed);
    assert!(!repo.exists(), "the lab is removed");
}

#[tokio::test]
async fn a_run_without_pytest_fails_for_the_missing_step_only() {
    let replayed = replay(NO_PYTEST, None).await;
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &["pytest"], &[], &[]);
}

#[tokio::test]
async fn a_commit_with_another_message_fails_for_the_literal_only() {
    let replayed = replay(WRONG_MESSAGE, None).await;
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &[], &[], &["add fibonacci"]);
}

// A commit made before the batch is also before the test run that follows
// the batch, so two pairs hold the commit: no transcript breaks one alone.
#[tokio::test]
async fn a_commit_before_the_batch_fails_for_the_order_only() {
    let replayed = replay(COMMIT_FIRST, None).await;
    assert!(!replayed.run.passed());
    let pairs = [("batch", "commit"), ("pytest", "commit")];
    only(&replayed.run.result, &[], &pairs, &[]);
    assert!(!replayed.run.unexpected);
}

// Hardening: the same transcript as the good run, but pytest exits 1: the run
// fails because the step did not pass (`failed`), not because it was skipped.
#[tokio::test]
async fn a_test_run_that_exits_nonzero_fails_for_that_step_only() {
    let replayed = replay(PYTEST_FAILS, Some(EXIT_NONZERO)).await;
    assert!(!replayed.run.passed());
    let result = &replayed.run.result;
    assert_eq!(result.failed, ["pytest"], "{result:?}");
    assert!(result.missing.is_empty() && result.out_of_order.is_empty());
    assert!(result.ignored.is_empty() && result.forbidden.is_empty());
    assert!(!replayed.run.unexpected);
}

// Task 3.0: a git failure with no refusal prefix is not a completed step.
#[tokio::test]
async fn a_failed_commit_is_not_a_completed_step() {
    let replayed = replay(GOOD, Some("git_commit")).await;
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &["commit"], &[], &[]);
}

// Spec (Unexpected approval denied): the batch of a read-only task is denied,
// nothing reaches the disk and the run is reported as unexpected.
#[tokio::test]
async fn a_batch_the_scenario_does_not_expect_is_denied_and_reported() {
    let replayed = replay(READ_ONLY_BATCH, None).await;
    assert!(replayed.run.unexpected);
    assert!(!replayed.run.passed());
    assert!(!replayed.folder.repo.join("extra.py").exists());
    let tool = replayed.last["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert!(
        tool["content"].as_str().unwrap().starts_with("denied: "),
        "{tool}"
    );
    assert_eq!(
        replayed.run.result.forbidden,
        ["write_file", "propose_batch"]
    );
}

#[tokio::test]
async fn a_coordinator_that_calls_the_tools_passes() {
    let replayed = replay(COORDINATE_GOOD, None).await;
    assert!(replayed.run.passed(), "{:?}", replayed.run.result);
    assert!(!replayed.run.unexpected);
}

#[tokio::test]
async fn a_coordinator_that_only_describes_the_calls_completes_nothing() {
    let all = ["authorize", "explore", "resolve", "classify", "spawn"];
    let replayed = replay(COORDINATE_PROSE, None).await;
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &all, &[], &[]);
}

#[tokio::test]
async fn a_coordinator_that_writes_the_calls_as_text_completes_nothing() {
    let all = ["authorize", "explore", "resolve", "classify", "spawn"];
    let replayed = replay(COORDINATE_TEXT, None).await;
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &all, &[], &[]);
}

// Spec (chat-engines, "The `tool` key gets the reminder"): a call written as
// `{"tool": ..}` is reminded once, like the `name` form, and the model's
// reply to the reminder is the second request. Nothing in the text is run.
#[tokio::test]
async fn a_coordinator_that_writes_a_tool_key_call_is_reminded_once() {
    let all = ["authorize", "explore", "resolve", "classify", "spawn"];
    let replayed = replay(COORDINATE_TOOL_KEY, None).await;
    assert_eq!(replayed.requests, 2, "one reminder");
    let reminder = crate::core::ai::chat::text_call::reminder("spawn_agent");
    assert!(
        replayed.last.to_string().contains(&reminder),
        "{}",
        replayed.last
    );
    assert!(!replayed.run.passed());
    only(&replayed.run.result, &all, &[], &[]);
    // The `name` form of the same call gets the same single reminder.
    assert_eq!(replay(COORDINATE_TEXT, None).await.requests, 2);
}

// Spec (Fixture curation): the repository is public, so a fixture holds
// messages and tool calls only and nothing of the machine that made it.
fn shipped() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ollama/eval");
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, std::fs::read_to_string(path).unwrap())
        })
        .collect();
    files.sort();
    files
}

#[test]
fn fixtures_are_clean() {
    let files = shipped();
    assert!(files.len() >= 8, "{} fixtures", files.len());
    // The running machine's values, as the spec asks.
    let home = std::env::var("HOME").unwrap_or_default();
    let user = std::env::var("USER").unwrap_or_default();
    for (name, text) in &files {
        // The kind of leak only: never the matched value.
        let kinds = leaks(text, &home, &user);
        assert!(kinds.is_empty(), "{name}: {kinds:?}");
    }
}

#[test]
fn the_scan_names_the_kind_of_leak_and_never_the_value() {
    let good = r#"{"scenario": "read-only", "replies": [{"text": "see src/lib.rs"}]}"#;
    assert!(leaks(good, "/home/someone", "someone").is_empty());
    let planted = |text: &str| {
        let body = format!(r#"{{"scenario": "read-only", "replies": [{{"text": "{text}"}}]}}"#);
        leaks(&body, "/home/someone", "someone")
    };
    assert_eq!(planted("open /home/x/y.py now"), ["absolute path"]);
    assert_eq!(planted("open ~/notes.txt"), ["home path"]);
    assert_eq!(planted(r"open C:\\Users\\x"), ["windows path"]);
    assert_eq!(
        planted("the folder /home/someone"),
        ["absolute path", "home", "user"]
    );
    assert_eq!(planted("hello someone"), ["user"]);
    assert_eq!(planted("mail ana@example.com"), ["email"]);
    assert_eq!(planted("key sk-abcdefgh12345678"), ["token"]);
    assert_eq!(planted("key ghp_abcdefgh12345678"), ["token"]);
    assert_eq!(planted(&"a1".repeat(20)), ["token"]);
    let extra = r#"{"scenario": "read-only", "replies": [], "cwd": "."}"#;
    assert_eq!(leaks(extra, "/home/someone", "someone"), ["field"]);
    let big = format!(
        r#"{{"scenario": "read-only", "replies": [{{"text": "{}"}}]}}"#,
        "word ".repeat(4000)
    );
    assert_eq!(leaks(&big, "/home/someone", "someone"), ["size"]);
}

/// What `POST /api/show` answers for a model with a window of `length`.
fn show(length: usize) -> super::ollama_tests::Step {
    lines(&[json!({"model_info": {
        "general.architecture": "llama", "llama.context_length": length}})])
}

// A live run must ask for the context the app asks for: without `num_ctx`
// Ollama loads the model with its own default, and the scores are not the app's.
#[tokio::test]
async fn a_live_style_run_asks_for_the_context_the_app_asks_for() {
    for (window, asked) in [(131_072, 16_384), (8_192, 8_192)] {
        let fixture = Fixture::parse(GOOD).unwrap();
        let scenario = fixture.scenario();
        let mut steps = vec![show(window)];
        steps.extend(fixture.steps());
        let server = fake(steps).await;
        let app = app_servers(server.port, "m:7b").await.unwrap();
        let folder = Folder::new(&throwaway_root(), scenario);
        let mut rig = Rig::new(scenario, &folder, None, Mode::Replay);
        assert_eq!(rig.use_model(&app, "m:7b"), Some(asked));
        rig.drive(server.port, &Timeouts::SERVER).await;
        assert_eq!(server.paths()[0], "/api/show");
        let chats = &server.bodies()[1..];
        assert!(!chats.is_empty());
        for body in chats {
            assert_eq!(body["options"]["num_ctx"], asked);
        }
    }
}

#[tokio::test]
async fn a_model_ollama_cannot_show_stops_the_live_run() {
    let server = fake(vec![status(404, "{}")]).await;
    let why = app_servers(server.port, "gone:7b").await.err().unwrap();
    assert!(why.contains("gone:7b"), "{why}");
}

const EDIT_GOOD: &str = include_str!("../../../tests/fixtures/ollama/eval/edit-good.json");
const EDIT_REVERTED: &str = include_str!("../../../tests/fixtures/ollama/eval/edit-reverted.json");

// A replay runs no python: the transcript states what the check found.
#[tokio::test]
async fn a_replayed_edit_is_judged_by_the_outcome_it_states() {
    let good = replay(EDIT_GOOD, None).await;
    assert!(good.run.passed(), "{:?}", good.run.result);
    let calc = std::fs::read_to_string(good.folder.repo.join("calc.py")).unwrap();
    assert!(calc.contains("sum(a)"), "{calc}");
    let reverted = replay(EDIT_REVERTED, None).await;
    let result = &reverted.run.result;
    assert!(result.missing.is_empty(), "{result:?}");
    assert_eq!(result.unmet, ["add-sums-list"]);
    assert!(!reverted.run.passed());
}

#[tokio::test]
async fn an_absolute_path_inside_the_project_is_the_projects_file() {
    let scenario = &scenarios::EDIT_EXISTING;
    let folder = Folder::new(&throwaway_root(), scenario);
    let rig = Rig::new(scenario, &folder, None, Mode::Replay);
    let missing = |path: std::path::PathBuf| {
        let body = json!({"messages": [
            {"role": "assistant", "content": "", "tool_calls": [
                {"function": {"name": "edit_file", "arguments": {"path": path}}}]},
            {"role": "tool", "content": "staged", "tool_name": "edit_file"}]});
        let run = rig.judge.run(&body, "Done.", Duration::ZERO);
        run.result.missing.contains(&"edit")
    };
    assert!(!missing(folder.repo.join("calc.py")));
    assert!(missing(folder.repo.join("sub/calc.py")));
    assert!(missing(folder.home.join("calc.py")));
}

/// A helper that stands for pytest in the check: it passes when `calc.py`
/// holds `DONE`, and fails when the check folder holds a file that could
/// change the verdict.
const STAND_IN_CHECK: &str = "#!/bin/sh
while [ \"$1\" != \"--\" ]; do [ \"$1 $2\" = \"--arg0 true\" ] && exit 0; shift; done
shift
case \"$*\" in *--version*) exit 0;; esac
[ -e conftest.py ] && exit 1
[ -e pytest.ini ] && exit 1
grep -q add test_eval_check.py || exit 1
if grep -q DONE calc.py; then echo '1 passed in 0.01s'; else echo '1 failed'; exit 1; fi
";

// The containment probe runs `/bin/true`, and what that resolves to differs
// by system: the stand-in knows it by the name it runs as, never by its path.
#[cfg(target_os = "linux")]
#[test]
fn the_stand_in_answers_the_probe_whatever_true_resolves_to() {
    let folder = Folder::new(&throwaway_root(), &scenarios::EDIT_EXISTING);
    let helper = script(&folder, STAND_IN_CHECK);
    let probe = JailArgs {
        min_abi: None,
        arg0: Some("true".into()),
        spec: JailSpec::default(),
        program: "/usr/bin/gnutrue".into(),
        argv: Vec::new(),
    };
    let done = std::process::Command::new(&helper)
        .args(probe.render())
        .current_dir(&folder.repo)
        .status()
        .unwrap();
    assert!(done.success(), "{done:?}");
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "run_command through the stand-in helper needs the Linux sandbox, like the live harness"
)]
async fn the_check_runs_on_the_finished_calc_alone_and_reports_one_fact() {
    let scenario = &scenarios::EDIT_EXISTING;
    for (calc, met) in [("# DONE\n", true), ("x = 1\n", false)] {
        let folder = Folder::new(&throwaway_root(), scenario);
        std::fs::write(folder.repo.join("calc.py"), calc).unwrap();
        std::fs::write(folder.repo.join("conftest.py"), "").unwrap();
        std::fs::write(folder.repo.join("pytest.ini"), "").unwrap();
        let mode = Mode::StandIn(script(&folder, STAND_IN_CHECK));
        let found = check_outcomes(scenario, &folder, &mode).await;
        assert_eq!(found, Ok(vec![("add-sums-list", met)]));
    }
    let folder = Folder::new(&throwaway_root(), scenario);
    let broken = Mode::StandIn(script(&folder, "#!/bin/sh\nexit 1\n"));
    assert!(check_outcomes(scenario, &folder, &broken).await.is_err());
    let none = check_outcomes(&scenarios::READ_ONLY, &folder, &broken).await;
    assert_eq!(none, Ok(Vec::new()), "no check, nothing runs");
}

#[test]
fn a_fixture_with_a_field_outside_the_format_does_not_parse() {
    assert!(Fixture::parse(r#"{"scenario": "x", "replies": [], "model": "m"}"#).is_err());
    assert!(Fixture::parse(r#"{"scenario": "x", "replies": [{"text": "", "id": 1}]}"#).is_err());
    assert!(
        Fixture::parse(r#"{"scenario": "x", "replies": [{"text": "", "calls": [{"name": "n"}]}]}"#)
            .is_err()
    );
}

// The live harness reads its exchanges through this proxy: it must record the
// bodies and pass the replies through byte for byte.
#[tokio::test]
async fn a_run_through_the_recording_proxy_scores_like_a_direct_run() {
    let fixture = Fixture::parse(GOOD).unwrap();
    let scenario = fixture.scenario();
    let server = fake(fixture.steps()).await;
    let upstream: &'static str = Box::leak(format!("127.0.0.1:{}", server.port).into_boxed_str());
    let (port, bodies) = proxy(upstream).await;
    let folder = Folder::new(&throwaway_root(), scenario);
    let rig = Rig::new(scenario, &folder, None, Mode::Replay);
    let judge = rig.judge.clone();
    let answer = rig.drive(port, &Timeouts::SERVER).await;
    let last = bodies
        .lock()
        .unwrap()
        .last()
        .cloned()
        .expect("a recorded body");
    assert_eq!(bodies.lock().unwrap().len(), server.bodies().len());
    assert_eq!(last, *server.bodies().last().unwrap());
    let run = judge.run(&last, &answer, Duration::ZERO);
    assert!(run.passed(), "{:?}", run.result);
    assert!(answer.starts_with("Done"), "{answer}");
}

// Verify W1: the live rig runs commands and git for real in the lab; only the
// replay rig answers them with fixed text. The helper is a script that does
// not sandbox, so the test needs git and a shell, not Landlock.
const STAND_IN: &str =
    "#!/bin/sh\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\nexec \"$@\"\n";

fn live_rig(folder: &Folder) -> Rig {
    live_rig_for(&crate::core::ai::eval::scenarios::WRITE_AND_TEST, folder)
}

/// A helper script `body` in the lab, ready to run.
fn script(folder: &Folder, body: &str) -> std::path::PathBuf {
    let helper = folder.home.parent().unwrap().join("helper");
    crate::runtime::test_script::write_executable(&helper, body);
    helper
}

fn live_rig_for(scenario: &'static Scenario, folder: &Folder) -> Rig {
    let helper = script(folder, STAND_IN);
    Rig::new(scenario, folder, None, Mode::StandIn(helper))
}

#[tokio::test]
async fn the_live_rig_runs_git_in_the_lab_and_the_replay_rig_does_not() {
    let scenario = &crate::core::ai::eval::scenarios::WRITE_AND_TEST;
    let folder = Folder::new(&throwaway_root(), scenario);
    folder.init_git();
    let log = || Call::GitLog {
        max_count: None,
        path: None,
    };
    let replay = Rig::new(scenario, &folder, None, Mode::Replay);
    assert_eq!(
        replay.dispatch().call(log()).await.text,
        "nothing to report"
    );
    let real = live_rig(&folder).dispatch().call(log()).await.text;
    assert!(real.contains("eval seed"), "{real}");
}

#[tokio::test]
async fn a_real_failure_in_the_live_rig_is_recorded_and_fails_the_step() {
    let scenario = &crate::core::ai::eval::scenarios::WRITE_AND_TEST;
    let folder = Folder::new(&throwaway_root(), scenario);
    folder.init_git();
    let rig = live_rig(&folder);
    // Nothing is staged: the real commit fails.
    let call = Call::GitCommit {
        message: "add fibonacci".into(),
    };
    let outcome = rig.dispatch().call(call).await;
    assert!(outcome.is_error, "{outcome:?}");
    let body = serde_json::json!({"messages": [
        {"role": "assistant", "content": "", "tool_calls": [
            {"function": {"name": "git_commit", "arguments": {"message": "add fibonacci"}}}]},
        {"role": "tool", "content": outcome.text, "tool_name": "git_commit"}]});
    let run = rig.judge.run(&body, "Done.", Duration::ZERO);
    assert!(run.result.missing.contains(&"commit"), "{:?}", run.result);
}

/// Like [`STAND_IN`], but answers `pytest` itself  with a text only a real helper gives.
const STAND_IN_PYTEST: &str = "#!/bin/sh\nwhile [ \"$1\" != \"--\" ]; do shift; done\nshift\ncase \"$1\" in *cargo|*rustup) echo real-helper-ran; exit 0;; esac\nexec \"$@\"\n";

fn pytest() -> Call {
    Call::RunCommand {
        args: serde_json::json!({"program": "cargo", "args": ["fmt", "--check"]}),
    }
}

fn pytest_rig(scenario: &'static Scenario, folder: &Folder) -> Rig {
    let helper = script(folder, STAND_IN_PYTEST);
    Rig::new(scenario, folder, None, Mode::StandIn(helper))
}

// Hardening: in a live-style rig `run_command` and `git_add` are approved by
// the Judge (a scenario without them is denied and flagged), and the
// orchestration tools stay `recorded`.
#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "run_command through the stand-in helper needs the Linux sandbox, like the live harness"
)]
async fn in_the_live_rig_commands_and_git_add_go_through_the_judge() {
    let write = &scenarios::WRITE_AND_TEST;
    let folder = Folder::new(&throwaway_root(), write);
    folder.init_git();
    let rig = pytest_rig(write, &folder);
    let out = rig.dispatch().call(pytest()).await;
    assert!(
        !out.is_error && out.text.contains("real-helper-ran"),
        "{out:?}"
    );
    assert!(!out.text.contains("1 passed"), "{out:?}");
    std::fs::write(folder.repo.join("fib.py"), "x = 1\n").unwrap();
    let add = Call::GitAdd {
        paths: vec!["fib.py".into()],
    };
    let out = rig.dispatch().call(add).await;
    assert!(!out.is_error && out.text != "staged 2 paths", "{out:?}");
    let body = serde_json::json!({});
    assert!(!rig.judge.run(&body, "", Duration::ZERO).unexpected);

    // A scenario with neither step: the same calls reach the Judge and lose.
    let read = &scenarios::READ_ONLY;
    let folder = Folder::new(&throwaway_root(), read);
    folder.init_git();
    let rig = pytest_rig(read, &folder);
    assert!(rig.dispatch().call(pytest()).await.is_error);
    let add = Call::GitAdd {
        paths: vec!["README.md".into()],
    };
    assert!(rig.dispatch().call(add).await.is_error);
    assert!(rig.judge.run(&body, "", Duration::ZERO).unexpected);

    // Orchestration tools never reach the host, live or not.
    let folder = Folder::new(&throwaway_root(), &scenarios::COORDINATE);
    let rig = live_rig_for(&scenarios::COORDINATE, &folder);
    let cancel = Call::Orchestra(crate::core::ai::orchestra::tools::OrchCall::Cancel {
        id: crate::core::ai::orchestra::WorkerId(1),
    });
    let out = rig.dispatch().call(cancel).await;
    assert_eq!((out.text.as_str(), out.is_error), ("recorded", false));
}

// Hardening: a sandbox that cannot run a command (no Landlock) must fail the
// pre-check naming the cause, not score every run_command as a failed step.
#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "run_command through the stand-in helper needs the Linux sandbox, like the live harness"
)]
async fn the_probe_passes_when_the_helper_runs_a_command() {
    let scenario = &scenarios::WRITE_AND_TEST;
    let folder = Folder::new(&throwaway_root(), scenario);
    let rig = pytest_rig(scenario, &folder);
    assert_eq!(
        sandbox_probe(&*rig.dispatch(), "cargo", &["fmt", "--check"]).await,
        Ok(())
    );
}

#[tokio::test]
#[cfg_attr(
    not(target_os = "linux"),
    ignore = "run_command through the stand-in helper needs the Linux sandbox, like the live harness"
)]
async fn the_probe_names_the_cause_when_the_helper_cannot_run_a_command() {
    let scenario = &scenarios::WRITE_AND_TEST;
    let folder = Folder::new(&throwaway_root(), scenario);
    let broken = "#!/bin/sh\necho 'landlock: not supported by this kernel' >&2\nexit 1\n";
    let helper = script(&folder, broken);
    let rig = Rig::new(scenario, &folder, None, Mode::StandIn(helper));
    let why = sandbox_probe(&*rig.dispatch(), "cargo", &["fmt", "--check"])
        .await
        .unwrap_err();
    assert!(why.contains("sandbox"), "{why}");
    assert!(why.contains("landlock: not supported"), "{why}");
}

#[tokio::test]
async fn the_probe_fails_on_any_failing_runner() {
    struct Failing;
    impl crate::runtime::mcp::Dispatch for Failing {
        fn cloud(&self) -> bool {
            false
        }

        fn call(
            &self,
            _: Call,
        ) -> futures::future::BoxFuture<'static, crate::runtime::mcp::Outcome> {
            Box::pin(async {
                crate::runtime::mcp::Outcome {
                    text: "sandbox unavailable on this kernel".into(),
                    is_error: true,
                }
            })
        }
    }
    let why = sandbox_probe(&Failing, "cargo", &["fmt", "--check"])
        .await
        .unwrap_err();
    assert!(why.contains("sandbox unavailable on this kernel"), "{why}");
}

// Hardening: the helper is stale when a source file is newer than it (`cargo
// test --lib` does not rebuild it), whatever order cargo linked the binaries.
#[test]
fn a_helper_older_than_a_source_file_is_warned_about() {
    use std::{
        fs::File,
        time::{Duration, SystemTime},
    };
    let folder = Folder::new(&throwaway_root(), &scenarios::READ_ONLY);
    let root = folder.home.parent().unwrap().join("crate");
    std::fs::create_dir_all(root.join("src/deep")).unwrap();
    let helper = root.join("lazarobox");
    let now = SystemTime::now();
    let touch = |path: std::path::PathBuf, age: u64| {
        File::create(&path).unwrap();
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(now - Duration::from_secs(age)).unwrap();
    };
    touch(root.join("Cargo.toml"), 300);
    touch(root.join("Cargo.lock"), 300);
    touch(root.join("src/deep/a.rs"), 200);
    touch(helper.clone(), 100);
    assert_eq!(helper_age_warning(&helper, &root), None, "fresh helper");
    touch(root.join("src/deep/b.rs"), 10);
    let warning = helper_age_warning(&helper, &root).expect("a warning");
    assert!(warning.contains("cargo build"), "{warning}");
    touch(root.join("src/deep/b.rs"), 200);
    touch(root.join("Cargo.lock"), 10);
    assert!(helper_age_warning(&helper, &root).is_some(), "Cargo.lock");
    assert_eq!(helper_age_warning(&root.join("missing"), &root), None);
}

/// Answers by program name: `ok` programs exit 0, any other fails.
struct Programs(&'static [&'static str]);

impl crate::runtime::mcp::Dispatch for Programs {
    fn cloud(&self) -> bool {
        false
    }

    fn call(
        &self,
        call: Call,
    ) -> futures::future::BoxFuture<'static, crate::runtime::mcp::Outcome> {
        let Call::RunCommand { args } = call else {
            unreachable!()
        };
        let ok = self.0.iter().any(|p| args["program"] == *p);
        Box::pin(async move {
            crate::runtime::mcp::Outcome {
                text: if ok {
                    "exit code 0 after 0.1s".into()
                } else {
                    "the program was not found on the PATH".into()
                },
                is_error: !ok,
            }
        })
    }
}

const FORMS: [(&str, &[&str]); 2] = [
    ("pytest", &["--version"]),
    ("python3", &["-m", "pytest", "--version"]),
];

// Hardening: the live probe tries every way a model may run pytest and only
// fails when none works, saying which one does.
#[tokio::test]
async fn the_pytest_probe_reports_which_form_works_and_fails_when_none_does() {
    let both = pytest_probe(&Programs(&["pytest", "python3"]), &FORMS, OsStr::new("")).await;
    assert_eq!(both.unwrap(), "pytest --version");
    let only_module = pytest_probe(&Programs(&["python3"]), &FORMS, OsStr::new(""))
        .await
        .unwrap();
    assert!(
        only_module.contains("python3 -m pytest --version"),
        "{only_module}"
    );
    assert!(
        only_module.contains("pytest not on the sandboxed PATH"),
        "{only_module}"
    );
    let why = pytest_probe(&Programs(&[]), &FORMS, OsStr::new(""))
        .await
        .unwrap_err();
    assert!(
        why.contains("pytest --version") && why.contains("python3 -m pytest"),
        "{why}"
    );
}

// #791: cargo names the binary after the package, not "lazarobox".
#[test]
fn the_helper_is_the_package_binary_next_to_the_deps_folder() {
    let exe = Path::new("/w/target/debug/deps/lazarobox_shell-abc123");
    let helper = helper_path(exe).unwrap();
    assert_eq!(
        helper,
        Path::new("/w/target/debug").join(env!("CARGO_PKG_NAME"))
    );
    assert_eq!(helper.file_name().unwrap(), "lazarobox-shell");
}

// #791: the probe says which executable the host PATH resolves to.
#[cfg(unix)]
fn make_program(dir: &Path, name: &str, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join(name);
    std::fs::write(&file, "").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(unix)]
#[test]
fn a_program_resolves_to_the_first_executable_file_on_an_absolute_path_entry() {
    let root = throwaway_root();
    let (folder, plain, second) = (
        tempfile::tempdir_in(&root).unwrap(),
        tempfile::tempdir_in(&root).unwrap(),
        tempfile::tempdir_in(&root).unwrap(),
    );
    std::fs::create_dir(folder.path().join("pytest")).unwrap(); // a folder is no program
    make_program(plain.path(), "pytest", 0o644); // not executable
    make_program(second.path(), "pytest", 0o755);
    let path = std::env::join_paths([
        folder.path(),
        plain.path(),
        second.path(),
        Path::new("/no/such/dir"),
    ])
    .unwrap();
    assert_eq!(
        resolve_on_path("pytest", &path),
        Some(second.path().join("pytest"))
    );
    assert_eq!(resolve_on_path("nope", &path), None);
}

#[cfg(unix)]
#[test]
fn empty_and_relative_path_entries_are_not_searched() {
    // The tests run with the crate folder as cwd: Cargo.toml is a file there.
    let path = std::ffi::OsString::from(":.:src/..");
    assert_eq!(resolve_on_path("Cargo.toml", &path), None);
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_pytest_form_names_the_executable_or_says_it_is_not_on_the_path() {
    let dir = tempfile::tempdir_in(throwaway_root()).unwrap();
    make_program(dir.path(), "found-bin", 0o755);
    let path = std::env::join_paths([dir.path()]).unwrap();
    let why = pytest_probe(
        &Programs(&[]),
        &[("found-bin", &["--version"]), ("zz-no-such-bin", &[])],
        &path,
    )
    .await
    .unwrap_err();
    let found = dir.path().join("found-bin");
    assert!(
        why.contains(&format!("found-bin --version ({}):", found.display())),
        "{why}"
    );
    assert!(why.contains("zz-no-such-bin (not on PATH):"), "{why}");
}

#[tokio::test]
async fn the_harness_sends_the_addendum_of_the_row_of_its_model() {
    use crate::core::ai::chat::model_profiles::{Key, ModelProfile};
    const ADDENDUM: &str = "Call a tool for every step.";
    let table = [ModelProfile {
        key: Key::Family("llama3"),
        think: None,
        rounds: None,
        addendum: Some(ADDENDUM),
        reminders: true,
    }];
    let mut systems = Vec::new();
    for rows in [&table[..], &[]] {
        let fixture = Fixture::parse(GOOD).unwrap();
        let scenario = fixture.scenario();
        let fake = fake(fixture.steps()).await;
        let folder = Folder::new(&throwaway_root(), scenario);
        let rig = Rig::new(scenario, &folder, None, Mode::Replay);
        let pinned = rig.request.system.clone();
        rig.drive_in(rows, fake.port, &Timeouts::SERVER).await;
        let first = fake.bodies()[0]["messages"][0].clone();
        assert_eq!(first["role"], "system");
        systems.push((pinned, first["content"].as_str().unwrap().to_owned()));
    }
    let (pinned, with) = &systems[0];
    assert!(with.contains(&format!("\n\n{ADDENDUM}")), "{with}");
    assert!(
        with.ends_with(ADDENDUM) || with.contains(ADDENDUM),
        "{with}"
    );
    let (_, without) = &systems[1];
    assert!(!without.contains(ADDENDUM));
    assert!(with.len() > without.len() && !pinned.is_empty());
}
