//! The GitHub reads in the host, with a fake `gh` on a private PATH and a
//! real temporary repository for `origin`. Spec: github-tools (The
//! repository is always origin, Cloud consent, Fixed read, Visible failures,
//! No content in logs) and pane-execution (Block starts at the first read).

use std::{
    ffi::OsString,
    fs,
    path::Path,
    process::Command,
    sync::{Mutex, atomic::AtomicU64},
    time::Duration,
};

use futures::FutureExt;
use tokio::sync::mpsc;

use super::{
    exec_tests::Asks,
    github::{gh_env, why_failed},
    *,
};
use crate::core::ai::{
    chat::approval::ApprovalAsk,
    tools::{
        github::{GhCall, State},
        registry::Family,
    },
};

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/github");

/// The main reply of the fake `gh` for every call but the fork probe.
const LIST: &str = "cat \"$FIX/issue-list.json\"";

pub(super) struct Rig {
    _tmp: tempfile::TempDir,
    pub(super) host: Arc<ToolHost>,
    pub(super) dir: PathBuf,
    pub(super) proj: PathBuf,
}

fn git(dir: &Path, home: &Path, args: &[&str]) {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

/// A host whose `gh` is the script `main` (the probe answers `probe`, by
/// default the fixture of a plain repository), and a folder whose `origin`
/// is `origin`.
pub(super) fn rig_with(origin: Option<&str>, main: &str, probe: &str, bound: Duration) -> Rig {
    rig_core(origin, main, probe, (bound, bound), true)
}

fn rig_core(
    origin: Option<&str>,
    main: &str,
    probe: &str,
    (bound, probe_bound): (Duration, Duration),
    gh_on_path: bool,
) -> Rig {
    let tmp = tempfile::tempdir().unwrap();
    let (dir, home, proj) = (
        tmp.path().join("bin"),
        tmp.path().join("home"),
        tmp.path().join("proj"),
    );
    for d in [&dir, &home, &proj] {
        fs::create_dir_all(d).unwrap();
    }
    git(&proj, &home, &["init", "-q", "."]);
    if let Some(url) = origin {
        git(&proj, &home, &["remote", "add", "origin", url]);
    }
    let script = format!(
        "#!/bin/sh\nDIR='{dir}'\nFIX='{FIXTURES}'\n\
         echo \"$*\" >> \"$DIR/calls\"\npwd > \"$DIR/pwd\"\nenv > \"$DIR/env\"\n\
         case \"$1 $2\" in\n'repo view') {probe};;\n*) {main};;\nesac\n",
        dir = dir.display()
    );
    let program = dir.join("gh");
    crate::runtime::test_script::write_executable(&program, script);
    let host = Arc::new(ToolHost {
        home: Some(home.into()),
        xdg_config_home: None,
        xdg_data_home: None,
        limits: Limits::default(),
        next: AtomicU64::new(1),
        stages: Arc::default(),
        exec: exec::Exec::system(),
        cli_cwds: std::sync::OnceLock::new(),
        roster: Default::default(),
        gh: super::github::Gh::with_bounds(bound, probe_bound),
        drives: Default::default(),
        judge_ask: Default::default(),
        git_write: Default::default(),
        git_net: Default::default(),
        local_only: Default::default(),
    });
    // Without `gh` on the login PATH git is still found in the system places.
    let login = if gh_on_path {
        format!("{}:/usr/bin:/bin", dir.display())
    } else {
        let empty = tmp.path().join("empty");
        fs::create_dir_all(&empty).unwrap();
        empty.display().to_string()
    };
    host.set_gh_path(OsString::from(login));
    Rig {
        _tmp: tmp,
        host,
        dir,
        proj,
    }
}

fn rig(origin: Option<&str>, main: &str) -> Rig {
    rig_with(
        origin,
        main,
        "cat \"$FIX/repo-view.json\"",
        Duration::from_secs(30),
    )
}

pub(super) const ORIGIN: &str = "https://github.com/o/r.git";

impl Rig {
    pub(super) fn calls(&self) -> Vec<String> {
        fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn turn(
        &self,
        locality: Locality,
        approver: Arc<dyn Approver>,
    ) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
        let (tx, rx) = mpsc::channel(64);
        let mut scope = TurnScope::new(tx, locality, self.proj.clone());
        scope.approver = approver;
        scope.families = FamilySet::LEGACY.with(Family::Github);
        (self.host.dispatch(scope), rx)
    }
}

fn list() -> Call {
    Call::Github(GhCall::IssueList {
        state: State::Open,
        limit: 20,
        repo: None,
    })
}

fn view(number: u32, comments: bool) -> Call {
    Call::Github(GhCall::IssueView {
        number,
        comments,
        repo: None,
    })
}

pub(super) fn drain(rx: &mut mpsc::Receiver<StreamEvent>) -> Vec<StreamEvent> {
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

/// `ToolCall`, `GithubStarted`, `ToolResult` as short words, and the result.
fn shape(events: &[StreamEvent]) -> (Vec<&'static str>, Option<(ToolStatus, String)>) {
    let words = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolCall { .. } => Some("call"),
            StreamEvent::GithubStarted => Some("started"),
            StreamEvent::ToolResult { .. } => Some("result"),
            _ => None,
        })
        .collect();
    let result = events.iter().find_map(|e| match e {
        StreamEvent::ToolResult {
            status, summary, ..
        } => Some((*status, summary.clone())),
        _ => None,
    });
    (words, result)
}

async fn one(rig: &Rig, call: Call) -> (Outcome, Vec<StreamEvent>) {
    let (dispatch, mut rx) = rig.turn(Locality::Local, Asks::new(Decision::Sent));
    let out = dispatch.call(call).await;
    (out, drain(&mut rx))
}

// --- the run: argv, folder, environment (Injection in arguments) ---

#[tokio::test]
async fn gh_runs_the_fixed_argv_from_the_root_with_a_clean_environment() {
    let rig = rig(Some(ORIGIN), LIST);
    let (out, events) = one(&rig, list()).await;
    assert!(!out.is_error, "{out:?}");
    // Spec (Issue list): the three issues, inside the untrusted-data wrapper.
    assert!(
        out.text.starts_with("<untrusted-tool-output id="),
        "{}",
        out.text
    );
    let issues = out.text.lines().filter(|l| l.starts_with('#')).count();
    assert_eq!(issues, 3, "{}", out.text);
    assert!(
        out.text.contains("GitHub issues of o/r (open), 3 shown:"),
        "{}",
        out.text
    );
    let slug = crate::core::ai::tools::github::slug_of(ORIGIN).unwrap();
    let call = GhCall::IssueList {
        state: State::Open,
        limit: 20,
        repo: None,
    };
    let want = [
        crate::core::ai::tools::github::fork_argv(&slug),
        crate::core::ai::tools::github::argv(&call, &slug),
    ]
    .map(|argv| argv.join(" "));
    assert_eq!(rig.calls(), want);
    assert_eq!(fs::read_to_string(rig.dir.join("pwd")).unwrap().trim(), "/");
    let env = fs::read_to_string(rig.dir.join("env")).unwrap();
    for line in [
        "GH_PROMPT_DISABLED=1",
        "GH_NO_UPDATE_NOTIFIER=1",
        "NO_COLOR=1",
        &format!("PATH={}:/usr/bin:/bin", rig.dir.display()),
    ] {
        assert!(env.lines().any(|l| l == line), "{line} in {env}");
    }
    assert_eq!(shape(&events).0, ["call", "started", "result"]);
}

#[test]
fn the_environment_filter_drops_what_could_redirect_gh_and_keeps_the_login() {
    let os = |s: &str| OsString::from(s);
    let vars = [
        "GH_HOST",
        "GH_REPO",
        "GH_ENTERPRISE_TOKEN",
        "GITHUB_ENTERPRISE_TOKEN",
        "GH_DEBUG",
        "DEBUG",
        "GH_PAGER",
        "PAGER",
        "GH_FORCE_TTY",
        "CLICOLOR_FORCE",
        "GH_ACCESSIBLE_PROMPTER",
        "GH_COLOR_LABELS",
        "GH_ACCESSIBLE_COLORS",
        "GH_MDWIDTH",
        "GLAMOUR_STYLE",
        "GH_SPINNER_DISABLED",
        "PATH",
        "NO_COLOR",
    ]
    .map(|n| (os(n), os("x")))
    .into_iter()
    .chain([
        (os("GH_TOKEN"), os("keep")),
        (os("HOME"), os("/h")),
        (os("DBUS_SESSION_BUS_ADDRESS"), os("bus")),
    ]);
    let mut got = gh_env(vars, &os("/login/bin"));
    got.sort();
    let want: Vec<(OsString, OsString)> = [
        ("DBUS_SESSION_BUS_ADDRESS", "bus"),
        ("GH_NO_UPDATE_NOTIFIER", "1"),
        ("GH_PROMPT_DISABLED", "1"),
        ("GH_TOKEN", "keep"),
        ("HOME", "/h"),
        ("LANGUAGE", "C"),
        ("LC_MESSAGES", "C"),
        ("NO_COLOR", "1"),
        ("PATH", "/login/bin"),
    ]
    .map(|(n, v)| (os(n), os(v)))
    .to_vec();
    assert_eq!(got, want);
}

// --- the block: GithubStarted only once gh is about to start ---

#[tokio::test]
async fn a_call_refused_before_the_spawn_sends_no_started_event() {
    let cases = [
        (None, "no origin"),
        (Some("https://gitlab.com/o/r.git"), "not on GitHub"),
        (Some("https://ghe.example.com/o/r.git"), "not on GitHub"),
    ];
    for (origin, want) in cases {
        let rig = rig(origin, LIST);
        let (out, events) = one(&rig, list()).await;
        let (words, result) = shape(&events);
        assert_eq!(words, ["call", "result"], "{origin:?}");
        assert_eq!(result.unwrap().0, ToolStatus::Error);
        assert!(
            out.is_error && out.text.contains(want),
            "{origin:?}: {}",
            out.text
        );
        assert!(rig.calls().is_empty(), "gh must not start: {origin:?}");
    }
}

#[tokio::test]
async fn a_folder_that_is_not_a_repository_says_so_and_starts_nothing() {
    let rig = rig(Some(ORIGIN), LIST);
    let bare = rig._tmp.path().join("plain");
    fs::create_dir(&bare).unwrap();
    let (tx, mut rx) = mpsc::channel(64);
    let mut scope = TurnScope::new(tx, Locality::Local, bare);
    scope.families = FamilySet::LEGACY.with(Family::Github);
    let out = rig.host.dispatch(scope).call(list()).await;
    assert!(
        out.is_error
            && out.text.contains(
                "the folder has no repository, or git refused it (ownership or a broken config)"
            ),
        "{}",
        out.text
    );
    assert_eq!(shape(&drain(&mut rx)).0, ["call", "result"]);
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn a_missing_gh_is_an_error_that_starts_no_block() {
    let rig = rig_core(
        Some(ORIGIN),
        LIST,
        "true",
        (Duration::from_secs(30), Duration::from_secs(30)),
        false,
    );
    let (out, events) = one(&rig, list()).await;
    assert!(
        out.is_error && out.text.contains("gh is not installed"),
        "{}",
        out.text
    );
    assert!(out.text.contains("https://cli.github.com"));
    assert_eq!(shape(&events).0, ["call", "result"]);
}

// Spec (Visible failures): each case is an error; every one that started gh
// has sent the event first.
#[tokio::test]
async fn failures_after_the_spawn_are_errors_with_fixed_words_and_still_block() {
    let stderr = |name: &str| format!("cat \"$FIX/{name}\" >&2");
    let cases: Vec<(String, Call, &str)> = vec![
        (
            format!("{}; exit 4", stderr("logged-out.stderr")),
            list(),
            "gh auth login",
        ),
        (
            format!("{}; exit 1", stderr("not-found-issue.stderr")),
            view(99_999_999, false),
            "#99999999 was not found in o/r",
        ),
        (
            format!("{}; exit 1", stderr("not-found-pr.stderr")),
            Call::Github(GhCall::PrView { number: 7 }),
            "#7 was not found in o/r",
        ),
        (
            "echo '[]' | head -c 3; echo not-json".into(),
            list(),
            "unreadable",
        ),
        (
            "echo 'SECRET-TOKEN-123' >&2; echo SECRET-TOKEN-123; exit 2".into(),
            list(),
            "gh failed",
        ),
        (
            "head -c 5000000 /dev/zero | tr '\\0' x".into(),
            view(3, true),
            "try without comments",
        ),
        (
            "head -c 5000000 /dev/zero | tr '\\0' x".into(),
            view(3, false),
            "too large",
        ),
    ];
    for (script, call, want) in cases {
        let rig = rig(Some(ORIGIN), &script);
        let (out, events) = one(&rig, call).await;
        let (words, result) = shape(&events);
        assert_eq!(words, ["call", "started", "result"], "{want}");
        let (status, row) = result.unwrap();
        assert_eq!(status, ToolStatus::Error, "{want}");
        assert!(
            out.is_error && out.text.contains(want),
            "{want}: {}",
            out.text
        );
        assert_eq!(row, out.text, "{want}");
        for text in [&out.text, &row] {
            assert!(!text.contains("SECRET-TOKEN-123"), "{text}");
        }
    }
}

// Spec (UI stays responsive, gh timeout): a hang is killed at the bound with
// a message and no partial text.
#[tokio::test]
async fn a_gh_that_never_answers_ends_at_its_bound() {
    let rig = rig_with(
        Some(ORIGIN),
        "echo partial; sleep 300",
        "cat \"$FIX/repo-view.json\"",
        Duration::from_millis(400),
    );
    let started = std::time::Instant::now();
    let (out, events) = one(&rig, list()).await;
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(
        out.is_error && out.text.contains("did not answer in time"),
        "{}",
        out.text
    );
    assert!(!out.text.contains("partial"));
    assert_eq!(shape(&events).0, ["call", "started", "result"]);
}

// --- the repository: origin at the moment of the call ---

#[tokio::test]
async fn both_origin_forms_read_the_same_repository_and_a_folder_change_moves_it() {
    let (a, b) = (
        rig(Some("git@github.com:o/a.git"), LIST),
        rig(Some("https://github.com/o/b"), LIST),
    );
    one(&a, list()).await;
    one(&b, list()).await;
    assert!(
        a.calls()[1].contains("--repo github.com/o/a "),
        "{:?}",
        a.calls()
    );
    assert!(
        b.calls()[1].contains("--repo github.com/o/b "),
        "{:?}",
        b.calls()
    );
    // One host, two folders: the next call reads the new `origin`.
    let (tx, _rx) = mpsc::channel(64);
    let mut scope = TurnScope::new(tx, Locality::Local, b.proj.clone());
    scope.families = FamilySet::LEGACY.with(Family::Github);
    let moved = a.host.dispatch(scope).call(list()).await;
    assert!(!moved.is_error, "{moved:?}");
    assert!(
        a.calls().last().unwrap().contains("github.com/o/b "),
        "{:?}",
        a.calls()
    );
}

// --- the fork note ---

#[tokio::test]
async fn a_fork_names_its_parent_once_and_the_parent_is_never_queried() {
    let rig = rig_with(
        Some(ORIGIN),
        LIST,
        "cat \"$FIX/repo-view-fork.json\"",
        Duration::from_secs(30),
    );
    let (first, _) = one(&rig, list()).await;
    let (second, _) = one(&rig, list()).await;
    for out in [&first, &second] {
        assert!(
            out.text.contains(
                "o/r is a fork of Gentleman-Programming/gentle-ai; the parent is not read"
            ),
            "{}",
            out.text
        );
    }
    let probes = rig
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("repo view"))
        .count();
    assert_eq!(probes, 1, "{:?}", rig.calls());
    assert!(
        rig.calls().iter().all(|c| !c.contains("gentle-ai")),
        "{:?}",
        rig.calls()
    );
}

#[tokio::test]
async fn a_plain_repository_has_no_fork_note_and_a_failed_probe_says_unknown() {
    let plain = rig(Some(ORIGIN), LIST);
    let (out, _) = one(&plain, list()).await;
    assert!(!out.text.contains("fork"), "{}", out.text);
    let failing = rig_with(
        Some(ORIGIN),
        LIST,
        "echo boom >&2; exit 1",
        Duration::from_secs(30),
    );
    let (out, _) = one(&failing, list()).await;
    assert!(!out.is_error, "the read goes on: {}", out.text);
    assert!(
        out.text.contains("note: fork status unknown"),
        "{}",
        out.text
    );
    // A failure is not cached: the next call probes again.
    one(&failing, list()).await;
    let probes = failing
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("repo view"))
        .count();
    assert_eq!(probes, 2);
}

// A probe that timed out or found `gh` logged out is not asked again in the
// run: each later call would pay it again, up to the bound.
#[tokio::test]
async fn a_logged_out_or_timed_out_probe_is_not_repeated_and_still_says_unknown() {
    // The main read is slower than the probe bound, as on a loaded CI runner:
    // only the probe may be cut by its own bound, never the read.
    let slow_main = "sleep 1; cat \"$FIX/issue-list.json\"";
    for (probe, probe_bound) in [
        (
            "echo 'run gh auth login' >&2; exit 4",
            Duration::from_secs(30),
        ),
        ("sleep 5", Duration::from_millis(300)),
    ] {
        let rig = rig_core(
            Some(ORIGIN),
            slow_main,
            probe,
            (Duration::from_secs(30), probe_bound),
            true,
        );
        for _ in 0..2 {
            let (out, _) = one(&rig, list()).await;
            assert!(!out.is_error, "{probe}: {}", out.text);
            assert!(
                out.text.contains("note: fork status unknown"),
                "{probe}: {}",
                out.text
            );
        }
        let probes = (rig.calls().into_iter())
            .filter(|c| c.starts_with("repo view"))
            .count();
        assert_eq!(probes, 1, "{probe}");
    }
}

#[tokio::test]
async fn a_hostile_parent_name_is_not_shown() {
    let probe = "echo '{\"isFork\":true,\"parent\":{\"name\":\"x\\u001b[2Jevil y\",\"owner\":{\"login\":\"o\"}}}'";
    let rig = rig_with(Some(ORIGIN), LIST, probe, Duration::from_secs(30));
    let (out, _) = one(&rig, list()).await;
    assert!(!out.text.contains("evil"), "{}", out.text);
    assert!(out.text.contains("fork"), "{}", out.text);
}

// --- consent ---

/// Records, at the moment of each ask, whether `gh` had started.
struct Watch {
    calls: PathBuf,
    answer: Decision,
    seen: Mutex<Vec<(ApprovalAsk, bool)>>,
}

impl Approver for Watch {
    fn ask(&self, _: CallId, ask: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        let started = self.calls.exists();
        self.seen.lock().unwrap().push((ask.clone(), started));
        let answer = self.answer;
        async move { answer.into() }.boxed()
    }
}

fn watch(rig: &Rig, answer: Decision) -> Arc<Watch> {
    Arc::new(Watch {
        calls: rig.dir.join("calls"),
        answer,
        seen: Mutex::default(),
    })
}

#[tokio::test]
async fn a_cloud_engine_asks_once_per_repository_and_turn_before_gh_starts() {
    let rig = rig(Some(ORIGIN), LIST);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, mut rx) = rig.turn(Locality::Cloud, approver.clone());
    for _ in 0..3 {
        assert!(!dispatch.call(list()).await.is_error);
    }
    let seen = approver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    let (ask, started) = &seen[0];
    assert!(!started, "gh had already started");
    let ApprovalAsk::GithubRead { repo, what, .. } = ask else {
        panic!("{ask:?}")
    };
    assert_eq!(
        (repo.as_str(), what.as_str()),
        ("o/r", "gh_issue_list open (max 20)")
    );
    // The announced ToolCall carries the same ask, with the repository.
    let announced = drain(&mut rx)
        .into_iter()
        .find_map(|e| match e {
            StreamEvent::ToolCall { approval, .. } => approval,
            _ => None,
        })
        .unwrap();
    assert_eq!(*announced, *ask);
    // The next turn asks again.
    let (next, _rx) = rig.turn(Locality::Cloud, approver.clone());
    next.call(list()).await;
    assert_eq!(approver.seen.lock().unwrap().len(), 2);
}

// Spec (Cloud consent: separate from the grant): a chat that was just granted
// offers the saved toggles plus the GitHub family (what `/github` yields with
// the toggle off), and the first read of its first cloud turn still asks
// before `gh` starts.
#[tokio::test]
async fn a_cloud_engine_asks_on_the_first_read_right_after_a_grant() {
    let rig = rig(Some(ORIGIN), LIST);
    let approver = watch(&rig, Decision::Sent);
    let (tx, _rx) = mpsc::channel(64);
    let mut scope = TurnScope::new(tx, Locality::Cloud, rig.proj.clone());
    scope.approver = approver.clone();
    let saved = crate::core::ai::config::AiConfig::default().families();
    assert!(!saved.contains(Family::Github), "the toggle is off");
    scope.families = saved.with(Family::Github);
    let dispatch = rig.host.dispatch(scope);
    assert!(!dispatch.call(list()).await.is_error);
    assert!(!dispatch.call(list()).await.is_error);
    let seen = approver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        matches!(&seen[0], (ApprovalAsk::GithubRead { repo, .. }, false) if repo == "o/r"),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_local_engine_never_asks() {
    let rig = rig(Some(ORIGIN), LIST);
    let asks = Asks::new(Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, asks.clone());
    assert!(!dispatch.call(list()).await.is_error);
    assert_eq!(asks.asked(), Vec::new());
}

#[tokio::test]
async fn a_declined_consent_is_denied_and_the_turn_is_not_asked_again() {
    for answer in [
        Decision::Denied("the user declined"),
        Decision::Denied("cancelled"),
        Decision::Denied("timed out"),
    ] {
        let rig = rig(Some(ORIGIN), LIST);
        let approver = watch(&rig, answer);
        let (dispatch, mut rx) = rig.turn(Locality::Cloud, approver.clone());
        let first = dispatch.call(list()).await;
        let second = dispatch.call(view(2, false)).await;
        assert!(first.is_error && second.is_error, "{answer:?}");
        assert!(second.text.contains("denied"), "{}", second.text);
        assert_eq!(approver.seen.lock().unwrap().len(), 1, "{answer:?}");
        assert!(rig.calls().is_empty(), "gh must not start: {answer:?}");
        let events = drain(&mut rx);
        let statuses: Vec<ToolStatus> = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::ToolResult { status, .. } => Some(*status),
                _ => None,
            })
            .collect();
        assert_eq!(
            statuses,
            [ToolStatus::Denied, ToolStatus::Denied],
            "{answer:?}"
        );
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, StreamEvent::GithubStarted))
        );
    }
}

/// Answers the first ask with a decline once both are asked, and the second
/// with a yes a moment later: two parallel calls whose asks were both
/// computed before either was answered.
struct Parallel {
    asked: std::sync::atomic::AtomicUsize,
}

impl Approver for Parallel {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        let nth = self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async move {
            if nth == 0 {
                tokio::time::sleep(Duration::from_millis(100)).await;
                Decision::Denied("the user declined").into()
            } else {
                tokio::time::sleep(Duration::from_millis(250)).await;
                Decision::Sent.into()
            }
        }
        .boxed()
    }
}

// A decline holds for the turn even against a parallel call that was already
// asked: the answer is read again before `gh` starts.
#[tokio::test]
async fn a_decline_beats_a_parallel_call_asked_before_it() {
    let rig = rig(Some(ORIGIN), LIST);
    let approver = Arc::new(Parallel {
        asked: Default::default(),
    });
    let (dispatch, mut rx) = rig.turn(Locality::Cloud, approver);
    let (first, second) = tokio::join!(dispatch.call(list()), dispatch.call(view(2, false)));
    assert!(first.is_error && second.is_error, "{first:?} {second:?}");
    assert!(second.text.contains("denied"), "{}", second.text);
    assert!(rig.calls().is_empty(), "gh must not start");
    assert!(
        !drain(&mut rx)
            .iter()
            .any(|e| matches!(e, StreamEvent::GithubStarted))
    );
}

// The event travels the turn's ordered channel: it precedes the result of its
// own call and so the next round's call, whatever `gh` then does.
#[tokio::test]
async fn started_comes_before_the_result_and_the_next_rounds_call() {
    let rig = rig(Some(ORIGIN), "exit 2");
    let (dispatch, mut rx) = rig.turn(Locality::Local, Asks::new(Decision::Sent));
    assert!(dispatch.call(list()).await.is_error);
    assert!(dispatch.call(list()).await.is_error);
    assert_eq!(
        shape(&drain(&mut rx)).0,
        ["call", "started", "result", "call", "started", "result"]
    );
}

// Spec (Ollama cloud model asks): an Ollama `*-cloud` model is a local
// adapter that counts as cloud for a GitHub read, and once `gh` has started
// the bit that makes its file reads ask is up for the next call.
#[tokio::test]
async fn an_ollama_cloud_model_asks_for_a_github_read_and_the_start_blocks_its_reads() {
    use std::sync::atomic::Ordering;
    let rig = rig(Some(ORIGIN), LIST);
    let approver = watch(&rig, Decision::Sent);
    let (tx, _rx) = mpsc::channel(64);
    let mut scope = TurnScope::new(tx, Locality::Local, rig.proj.clone());
    scope.ollama_cloud = true;
    scope.approver = approver.clone();
    scope.families = FamilySet::LEGACY.with(Family::Github);
    let scope = Arc::new(scope);
    assert!(!scope.github_read.load(Ordering::Relaxed));
    let out = execute(rig.host.clone(), scope.clone(), list()).await;
    assert!(!out.is_error, "{out:?}");
    let seen = approver.seen.lock().unwrap().clone();
    assert!(
        matches!(&seen[..], [(ApprovalAsk::GithubRead { repo, ollama_cloud: true, .. }, false)] if repo == "o/r"),
        "{seen:?}"
    );
    assert!(scope.github_read.load(Ordering::Relaxed));
    // A refused call starts nothing and leaves the bit down.
    let none = rig_with(None, LIST, "true", Duration::from_secs(30));
    let (tx, _rx) = mpsc::channel(64);
    let mut refused = TurnScope::new(tx, Locality::Local, none.proj.clone());
    refused.ollama_cloud = true;
    refused.families = FamilySet::LEGACY.with(Family::Github);
    let refused = Arc::new(refused);
    assert!(
        execute(none.host.clone(), refused.clone(), list())
            .await
            .is_error
    );
    assert!(!refused.github_read.load(Ordering::Relaxed));
}

// What `run_shell` goes by: a read that started `gh` blocks the rest of the
// turn, and one that was refused does not.
#[tokio::test]
async fn a_github_read_blocks_the_shell_lines_of_the_same_turn() {
    use std::sync::atomic::Ordering;
    for (origin, blocks) in [(Some(ORIGIN), true), (None, false)] {
        let rig = rig_with(origin, LIST, "true", Duration::from_secs(30));
        let (tx, _rx) = mpsc::channel(64);
        let mut scope = TurnScope::new(tx, Locality::Local, rig.proj.clone());
        scope.approver = Asks::new(Decision::Sent);
        scope.families = FamilySet::LEGACY.with(Family::Github);
        let scope = Arc::new(scope);
        assert!(!scope.shell_blocked.load(Ordering::Relaxed));
        let out = execute(rig.host.clone(), scope.clone(), list()).await;
        assert_eq!(out.is_error, !blocks, "{out:?}");
        assert_eq!(scope.shell_blocked.load(Ordering::Relaxed), blocks);
    }
}

// A failed `gh` names its cause with a fixed sentence picked by known
// substrings of its stderr; gh's own words never reach the output.
#[test]
fn stderr_is_classified_into_fixed_sentences_only() {
    let cases = [
        (
            "gh: API rate limit exceeded for user ID 42.",
            "rate limit reached",
        ),
        (
            "HTTP 403: You have exceeded a secondary rate limit",
            "rate limit reached",
        ),
        ("HTTP 403: API rate limit exceeded", "rate limit reached"),
        ("HTTP 429: Too Many Requests", "rate limit reached"),
        ("error connecting to api.github.com", "network error"),
        (
            "dial tcp: lookup api.github.com: no such host",
            "network error",
        ),
        (
            "Get \"https://api.github.com\": dial tcp: i/o timeout",
            "network error",
        ),
        (
            "HTTP 404: Not Found (https://api.github.com/x)",
            "not found or no access",
        ),
        (
            "HTTP 403: Resource not accessible by integration",
            "not found or no access",
        ),
        (
            "GraphQL: Could not resolve to a Repository with the name 'o/r'.",
            "not found or no access",
        ),
    ];
    for (stderr, want) in cases {
        assert_eq!(why_failed(stderr), Some(want), "{stderr}");
        // Every sentence is a constant of ours, never a slice of the input.
        let tagged = format!("{stderr} SECRET-TOKEN-123");
        let word = why_failed(&tagged).unwrap();
        assert!(!word.contains("SECRET-TOKEN-123"), "{word}");
    }
    for unknown in [
        "",
        "boom",
        "SECRET-TOKEN-123",
        "HTTP 500: server error",
        "could not resolve x",
    ] {
        assert_eq!(why_failed(unknown), None, "{unknown}");
    }
}

#[tokio::test]
async fn a_classified_failure_appends_its_fixed_sentence_and_never_stderr() {
    let cases = [
        (
            "API rate limit exceeded",
            "gh failed (exit 1): rate limit reached",
        ),
        (
            "error connecting to api.github.com",
            "gh failed (exit 1): network error",
        ),
        (
            "HTTP 404: Not Found",
            "gh failed (exit 1): not found or no access",
        ),
        ("totally unknown", "gh failed (exit 1)"),
    ];
    for (stderr, want) in cases {
        let script = format!("echo '{stderr} SECRET-TOKEN-123' >&2; exit 1");
        let rig = rig(Some(ORIGIN), &script);
        let (out, _) = one(&rig, list()).await;
        assert!(out.is_error, "{}", out.text);
        assert_eq!(out.text, want);
        assert!(!out.text.contains("SECRET-TOKEN-123"), "{}", out.text);
    }
}

fn notice_lines(events: &[StreamEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::Notice(line) => Some(line.clone()),
            _ => None,
        })
        .collect()
}

// Issue #795: the user sees gh's own stderr in a notice; the model-facing
// text keeps only the fixed sentence.
#[tokio::test]
async fn a_failed_gh_shows_its_stderr_to_the_user_and_never_to_the_model() {
    let rig = rig(Some(ORIGIN), "echo 'boom: SECRET-TOKEN-123' >&2; exit 1");
    let (out, events) = one(&rig, list()).await;
    assert_eq!(out.text, "gh failed (exit 1)");
    assert!(!out.text.contains("SECRET-TOKEN-123"));
    assert_eq!(
        notice_lines(&events),
        ["gh failed (exit 1), it said: boom: SECRET-TOKEN-123"]
    );
    // Nothing else in the stream carries it: the result row says the sentence.
    let results: Vec<&String> = events
        .iter()
        .filter_map(|e| match e {
            StreamEvent::ToolResult { summary, .. } => Some(summary),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1, "a result row must exist");
    assert!(!results[0].contains("SECRET-TOKEN-123"), "{}", results[0]);
}

#[tokio::test]
async fn a_failed_gh_with_no_stderr_says_it_printed_nothing() {
    let rig = rig(Some(ORIGIN), "exit 1");
    let (_, events) = one(&rig, list()).await;
    assert_eq!(
        notice_lines(&events),
        ["gh failed (exit 1) and printed nothing"]
    );
}

const SAID: &str = "gh failed (exit 1), it said: ";

/// The one notice a failing `gh` that prints `printf_arg` on stderr leaves.
async fn told_for(printf_arg: &str) -> String {
    let rig = rig(Some(ORIGIN), &format!("printf '{printf_arg}' >&2; exit 1"));
    let (_, events) = one(&rig, list()).await;
    let mut told = notice_lines(&events);
    assert_eq!(told.len(), 1, "{told:?}");
    told.remove(0)
}

#[tokio::test]
async fn the_stderr_notice_is_stripped_of_escapes_and_capped() {
    let long = "ab ".repeat(300);
    let told = told_for(&format!("\\033[31mred\\033[0m {long}\\n")).await;
    assert!(told.starts_with(&format!("{SAID}red ab ab")), "{told}");
    assert!(!told.contains('\u{1b}'), "{told}");
    // Exactly 300 characters of stderr, then the marker.
    assert_eq!(
        told.chars().count(),
        SAID.chars().count() + 300 + 1,
        "{told}"
    );
    assert!(told.ends_with('…'), "{told}");
}

#[tokio::test]
async fn the_stderr_notice_drops_links_bidi_overrides_cr_and_nul() {
    let told = told_for(
        "a \\033]8;;https://evil.example\\033\\\\click\\033]8;;\\033\\\\ b \\342\\200\\256txt\\r\\000 c\\n",
    )
    .await;
    assert!(told.starts_with(SAID), "{told}");
    for bad in ['\u{1b}', '\u{202e}', '\r', '\0'] {
        assert!(!told.contains(bad), "{bad:?} in {told:?}");
    }
    assert!(!told.contains("evil.example"), "{told}");
    assert!(told.contains("click"), "{told}");
    assert_eq!(told.lines().count(), 1, "{told:?}");
}

#[tokio::test]
async fn a_token_in_the_stderr_notice_is_redacted_on_screen() {
    let told = told_for("bad credentials ghp_abcdefghijklmnopqrstuvwxyz0123456789\\n").await;
    assert!(told.starts_with(SAID), "{told}");
    assert!(!told.contains("ghp_abcdefgh"), "{told}");
    assert!(told.contains("bad credentials"), "{told}");
}

// Only "any other exit failure" speaks: the classified endings keep their
// fixed sentence and add no notice.
#[tokio::test]
async fn the_classified_failures_add_no_notice() {
    let cases = [
        ("echo 'gh auth login' >&2; exit 4", list()),
        (
            "echo 'no pull requests match with the number of 9' >&2; exit 1",
            view(9, false),
        ),
        ("kill -9 $$", list()),
        ("head -c 5000000 /dev/zero | tr '\\0' a", list()),
    ];
    for (script, call) in cases {
        let rig = rig(Some(ORIGIN), script);
        let (out, events) = one(&rig, call).await;
        assert!(out.is_error, "{script}: {}", out.text);
        assert!(notice_lines(&events).is_empty(), "{script}: {events:?}");
    }
    let rig = rig_with(
        Some(ORIGIN),
        "sleep 300",
        "cat \"$FIX/repo-view.json\"",
        Duration::from_millis(300),
    );
    let (out, events) = one(&rig, list()).await;
    assert!(out.is_error, "{}", out.text);
    assert!(notice_lines(&events).is_empty(), "{events:?}");
}

// Issue #816: git's messages are localized, so gh runs with English messages
// and the UTF-8 character set kept; an inherited LC_ALL would override both.
#[test]
fn gh_runs_with_english_messages_and_keeps_the_character_set() {
    let os = |s: &str| OsString::from(s);
    let vars = [
        ("LC_MESSAGES", "es_ES.UTF-8"),
        ("LANGUAGE", "es"),
        ("LC_ALL", "es_ES.UTF-8"),
        ("LC_CTYPE", "en_US.UTF-8"),
    ]
    .map(|(n, v)| (os(n), os(v)));
    let mut got = gh_env(vars, &os("/p"));
    got.sort();
    let want: Vec<(OsString, OsString)> = [
        ("LANGUAGE", "C"),
        ("LC_CTYPE", "es_ES.UTF-8"),
        ("LC_MESSAGES", "C"),
        ("PATH", "/p"),
    ]
    .map(|(n, v)| (os(n), os(v)))
    .into_iter()
    .chain([
        (os("GH_NO_UPDATE_NOTIFIER"), os("1")),
        (os("GH_PROMPT_DISABLED"), os("1")),
        (os("NO_COLOR"), os("1")),
    ])
    .collect();
    let mut want = want;
    want.sort();
    assert_eq!(got, want);
}

// Issue #816: the real stderr of a bad token names `gh auth login` too, and
// still is a rejected token, not a logged-out gh; exit 4 stays logged out.
#[tokio::test]
async fn the_real_401_is_a_rejected_token_and_exit_4_stays_logged_out() {
    let real = "HTTP 401: Bad credentials (https://api.github.com/graphql)\nTry authenticating with:  gh auth login -h github.com";
    let r = rig(
        Some(ORIGIN),
        &format!("printf '%s\\n' '{real}' >&2; exit 1"),
    );
    let (out, _) = one(&r, list()).await;
    assert_eq!(
        out.text,
        "gh's token was rejected: run gh auth login in a shell pane and try again"
    );
    let r = rig(Some(ORIGIN), "echo 'HTTP 401: Bad credentials' >&2; exit 4");
    let (out, _) = one(&r, list()).await;
    assert_eq!(
        out.text,
        "gh is not logged in: run gh auth login in a shell pane and try again"
    );
}

// The scope comes from the required part of the message, not from the
// granted scopes listed before it; a required scope outside the read-only
// list is not named.
#[tokio::test]
async fn the_scope_is_taken_from_the_required_part_only() {
    let unknown =
        "gh's token lacks a required scope: run gh auth refresh in a shell pane and try again";
    let cases = [
        (
            "Token scopes: 'repo', 'workflow'. your authentication token is missing required scopes [read:project]",
            "gh's token lacks the read:project scope: run gh auth refresh -s read:project in a shell pane and try again",
        ),
        (
            "Token scopes: 'repo'. missing required scopes [workflow]. run: gh auth refresh -s workflow",
            unknown,
        ),
        (
            "missing required scopes. To request it, run: gh auth refresh -s project",
            "gh's token lacks the project scope: run gh auth refresh -s project in a shell pane and try again",
        ),
        ("missing required scopes [delete_repo]", unknown),
        ("Token scopes: 'repo'. INSUFFICIENT_SCOPES", unknown),
    ];
    for (stderr, want) in cases {
        let rig = rig(Some(ORIGIN), &format!("echo \"{stderr}\" >&2; exit 1"));
        let (out, _) = one(&rig, list()).await;
        assert_eq!(out.text, want, "{stderr}");
    }
}

// Precedence: a rate limit wins over the auth branch; exit 0 never
// classifies; a view's not-found still wins; the fixed git sentence needs the
// English text gh prints.
#[tokio::test]
async fn precedence_between_the_failure_branches() {
    let cases: Vec<(&str, Call, &str)> = vec![
        (
            "echo 'HTTP 403: API rate limit exceeded. HTTP 401 Bad credentials' >&2; exit 1",
            list(),
            "gh failed (exit 1): rate limit reached",
        ),
        (
            "echo 'GraphQL: Could not resolve to an issue or pull request with the number of 5. HTTP 401' >&2; exit 1",
            view(5, false),
            "#5 was not found in o/r",
        ),
        (
            "echo 'failed to run git: fatal: not a git repository (or any of the parent directories): .git' >&2; exit 1",
            list(),
            "this folder is not a GitHub repository: it has no git repository or no github.com remote",
        ),
        (
            "echo 'fatal: no es un repositorio git' >&2; exit 1",
            list(),
            "gh failed (exit 1)",
        ),
    ];
    for (script, call, want) in cases {
        let rig = rig(Some(ORIGIN), script);
        let (out, _) = one(&rig, call).await;
        assert_eq!(out.text, want, "{script}");
    }
    let rig = rig(
        Some(ORIGIN),
        "echo 'HTTP 401: Bad credentials' >&2; echo '[]'",
    );
    let (out, _) = one(&rig, list()).await;
    assert!(!out.text.contains("rejected"), "{}", out.text);
}

// Issue #816: an auth, scope or repository failure of `gh` gets a fixed
// sentence that names the action, never the bare `gh failed (exit 1)`.
#[tokio::test]
async fn auth_scope_and_repo_failures_get_fixed_sentences_with_the_action() {
    const REJECTED: &str =
        "gh's token was rejected: run gh auth login in a shell pane and try again";
    const NOT_GITHUB: &str =
        "this folder is not a GitHub repository: it has no git repository or no github.com remote";
    let cases = [
        (
            "HTTP 401: Bad credentials (https://api.github.com/graphql)",
            REJECTED,
        ),
        ("gh: authentication required", REJECTED),
        ("The token in GH_TOKEN is invalid.", REJECTED),
        (
            "error: your authentication token is missing required scopes [project]",
            "gh's token lacks the project scope: run gh auth refresh -s project in a shell pane and try again",
        ),
        (
            "Your token has not been granted the required scopes to execute this query. Run: gh auth refresh -s read:project",
            "gh's token lacks the read:project scope: run gh auth refresh -s read:project in a shell pane and try again",
        ),
        (
            "INSUFFICIENT_SCOPES: SECRET-TOKEN-123",
            "gh's token lacks a required scope: run gh auth refresh in a shell pane and try again",
        ),
        (
            "failed to run git: fatal: not a git repository (or any of the parent directories): .git",
            NOT_GITHUB,
        ),
        ("no git remotes found", NOT_GITHUB),
        (
            "none of the git remotes configured for this repository point to a known GitHub host.",
            NOT_GITHUB,
        ),
    ];
    for (stderr, want) in cases {
        let script = format!("echo '{stderr} SECRET-TOKEN-123' >&2; exit 1");
        let rig = rig(Some(ORIGIN), &script);
        let (out, events) = one(&rig, list()).await;
        assert!(out.is_error, "{stderr}");
        assert_eq!(out.text, want, "{stderr}");
        // The raw stderr reaches the user's notice only, never the model.
        assert!(!out.text.contains("SECRET-TOKEN-123"), "{}", out.text);
        assert!(!out.text.contains(stderr), "{}", out.text);
        let notices = notice_lines(&events);
        assert_eq!(notices.len(), 1, "{stderr}: {notices:?}");
        assert!(
            notices[0].starts_with("gh failed (exit 1), it said:"),
            "{notices:?}"
        );
    }
}

// A scope name comes from a fixed list, never from the stderr.
#[tokio::test]
async fn a_scope_the_list_does_not_know_is_not_named() {
    let script = "echo 'missing required scopes [evil-scope-SECRET-TOKEN-123]' >&2; exit 1";
    let rig = rig(Some(ORIGIN), script);
    let (out, _) = one(&rig, list()).await;
    assert_eq!(
        out.text,
        "gh's token lacks a required scope: run gh auth refresh in a shell pane and try again"
    );
}

// local-only-mode: a live turn whose tool list still names the GitHub family
// is refused at dispatch, with a visible error, and `gh` never runs.
#[tokio::test]
async fn a_github_call_is_refused_while_local_only_is_on() {
    let rig = rig(Some(ORIGIN), LIST);
    let (out, events) = one(&rig, list()).await;
    assert!(!out.is_error, "control: it runs with the mode off");
    let before = rig.calls().len();
    rig.host.set_local_only(true);
    let (out, events_on) = one(&rig, list()).await;
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text
            .contains("GitHub tools are off while local only is on"),
        "{}",
        out.text
    );
    assert_eq!(rig.calls().len(), before, "gh did not run");
    let (_, result) = shape(&events_on);
    let (status, summary) = result.expect("a visible result");
    assert_ne!(status, ToolStatus::Ok);
    assert!(summary.contains("local only"), "{summary}");
    drop(events);
    rig.host.set_local_only(false);
    let (out, _) = one(&rig, list()).await;
    assert!(!out.is_error, "the mode off again lets it run");
}

/// Says `y` after turning local-only mode on: the user was still reading the
/// ask when the mode came on.
struct ModeComesOn(Arc<ToolHost>);

impl Approver for ModeComesOn {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> futures::future::BoxFuture<'static, Answer> {
        self.0.set_local_only(true);
        async { Decision::Sent.into() }.boxed()
    }
}

// local-only-mode: a GitHub call that waited for `y` while the mode came on
// is refused when it is answered, and `gh` never runs.
#[tokio::test]
async fn a_github_call_asked_before_local_only_came_on_is_refused_at_the_send() {
    let rig = rig(Some(ORIGIN), LIST);
    let (dispatch, mut rx) = rig.turn(Locality::Cloud, Arc::new(ModeComesOn(rig.host.clone())));
    let out = dispatch.call(list()).await;
    assert!(out.is_error, "{}", out.text);
    assert!(
        out.text
            .contains("GitHub tools are off while local only is on"),
        "{}",
        out.text
    );
    assert!(rig.calls().is_empty(), "gh did not run: {:?}", rig.calls());
    let (_, result) = shape(&drain(&mut rx));
    let (status, _) = result.expect("a visible result");
    assert_ne!(status, ToolStatus::Ok);
}

// --- projects, slice 1 ---

const PROJECTS: &str = "cat \"$FIX/project-list.json\"";

fn projects(owner: Option<&str>) -> Call {
    Call::Github(GhCall::ProjectList {
        owner: owner.map(|o| crate::core::ai::tools::github::Owner::new(o).unwrap()),
    })
}

#[tokio::test]
async fn a_project_list_runs_the_fixed_argv_pins_the_host_and_skips_the_fork_probe() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let (out, _) = one(&rig, projects(Some("acme"))).await;
    assert!(!out.is_error, "{out:?}");
    assert!(
        out.text.contains("GitHub projects of acme, 2 shown:"),
        "{}",
        out.text
    );
    let calls = fs::read_to_string(rig.dir.join("calls")).unwrap();
    assert_eq!(
        calls.trim(),
        "project list --owner acme --format json --limit 31"
    );
    let env = fs::read_to_string(rig.dir.join("env")).unwrap();
    assert!(env.lines().any(|l| l == "GH_HOST=github.com"), "{env}");
}

#[tokio::test]
async fn a_project_list_without_an_owner_reads_the_origin_owner() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let (out, _) = one(&rig, projects(None)).await;
    assert!(!out.is_error, "{out:?}");
    let calls = fs::read_to_string(rig.dir.join("calls")).unwrap();
    assert!(calls.starts_with("project list --owner o "), "{calls}");
}

#[tokio::test]
async fn a_cloud_engine_asks_once_per_owner_for_a_project_list() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Cloud, approver.clone());
    for _ in 0..2 {
        assert!(!dispatch.call(projects(Some("acme"))).await.is_error);
    }
    assert!(!dispatch.call(projects(Some("other"))).await.is_error);
    let seen = approver.seen.lock().unwrap().clone();
    let owners: Vec<&str> = seen
        .iter()
        .map(|(ask, _)| match ask {
            ApprovalAsk::GithubRead { repo, .. } => repo.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        owners,
        [
            "acme (not this repo's owner)",
            "other (not this repo's owner)"
        ]
    );
}

#[tokio::test]
async fn a_declined_owner_is_not_asked_again_and_other_owners_still_are() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Cloud, approver.clone());
    assert!(dispatch.call(projects(Some("acme"))).await.is_error);
    assert!(dispatch.call(projects(Some("acme"))).await.is_error);
    assert_eq!(approver.seen.lock().unwrap().len(), 1);
    assert!(!fs::exists(rig.dir.join("calls")).unwrap());
}

// --- projects: foreign owners always ask ---

#[tokio::test]
async fn a_local_engine_asks_for_a_foreign_owner_and_not_for_the_origin_owner() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(projects(None)).await.is_error);
    assert!(!dispatch.call(projects(Some("o"))).await.is_error);
    assert!(approver.seen.lock().unwrap().is_empty());
    for _ in 0..2 {
        assert!(!dispatch.call(projects(Some("acme"))).await.is_error);
    }
    let seen = approver.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1, "{seen:?}");
    assert!(
        matches!(&seen[0], (ApprovalAsk::GithubRead { repo, ollama_cloud: false, .. }, _) if repo == "acme (not this repo's owner)"),
        "{seen:?}"
    );
}

#[tokio::test]
async fn a_declined_foreign_owner_ends_every_foreign_ask_of_the_turn() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(dispatch.call(projects(Some("acme"))).await.is_error);
    let other = dispatch.call(projects(Some("other"))).await;
    assert!(other.is_error);
    assert!(
        other.text.ends_with(super::github::DECLINED),
        "{}",
        other.text
    );
    assert_eq!(approver.seen.lock().unwrap().len(), 1);
    // The origin owner is not a foreign one.
    assert!(!dispatch.call(projects(None)).await.is_error);
}

#[tokio::test]
async fn foreign_owner_asks_are_capped_per_turn_with_a_visible_reason() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    for owner in ["a1", "a2", "a3"] {
        assert!(!dispatch.call(projects(Some(owner))).await.is_error);
    }
    let fourth = dispatch.call(projects(Some("a4"))).await;
    assert!(fourth.is_error);
    assert_eq!(
        fourth.text,
        "too many other owners and repositories asked this turn"
    );
    assert_eq!(approver.seen.lock().unwrap().len(), 3);
    // An owner already accepted still reads, and the next turn starts over.
    assert!(!dispatch.call(projects(Some("a1"))).await.is_error);
    let (next, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!next.call(projects(Some("a4"))).await.is_error);
}

#[tokio::test]
async fn a_project_list_without_origin_is_refused_with_a_visible_reason() {
    let rig = rig(None, PROJECTS);
    let (out, _) = one(&rig, projects(Some("acme"))).await;
    assert!(out.is_error);
    assert_eq!(out.text, "this folder has no origin remote");
    assert!(!fs::exists(rig.dir.join("calls")).unwrap());
}

#[tokio::test]
async fn a_project_list_names_the_read_project_scope_when_it_is_missing() {
    let script = "echo 'Your token has not been granted the required scopes to execute this query. Run: gh auth refresh -s read:project' >&2; exit 1";
    let rig = rig(Some(ORIGIN), script);
    let (out, _) = one(&rig, projects(None)).await;
    assert!(out.is_error);
    assert_eq!(
        out.text,
        "gh's token lacks the read:project scope: run gh auth refresh -s read:project in a shell pane and try again"
    );
}

#[tokio::test]
async fn gh_host_is_pinned_once_for_projects_and_never_for_issues_and_prs() {
    let proj = rig(Some(ORIGIN), PROJECTS);
    one(&proj, projects(None)).await;
    let env = fs::read_to_string(proj.dir.join("env")).unwrap();
    assert_eq!(env.lines().filter(|l| l.starts_with("GH_HOST=")).count(), 1);
    for call in [
        list(),
        view(3, false),
        Call::Github(GhCall::PrView { number: 3 }),
    ] {
        let issues = rig(Some(ORIGIN), LIST);
        one(&issues, call).await;
        let env = fs::read_to_string(issues.dir.join("env")).unwrap();
        assert!(!env.lines().any(|l| l.starts_with("GH_HOST=")), "{env}");
    }
}

// --- projects: case and parallel calls ---

#[tokio::test]
async fn owner_case_does_not_make_a_foreign_owner_or_a_second_one() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    // Origin's owner is `o`, in any case.
    assert!(!dispatch.call(projects(Some("O"))).await.is_error);
    assert!(approver.seen.lock().unwrap().is_empty());
    // One foreign owner in three cases asks once and counts once.
    for owner in ["Foo", "FOO", "foo"] {
        assert!(!dispatch.call(projects(Some(owner))).await.is_error);
    }
    assert_eq!(approver.seen.lock().unwrap().len(), 1);
    for owner in ["b", "c", "d"] {
        let out = dispatch.call(projects(Some(owner))).await;
        assert_eq!(out.is_error, owner == "d", "{owner}: {}", out.text);
    }
}

#[tokio::test]
async fn a_declined_owner_stays_declined_in_any_case() {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(dispatch.call(projects(Some("Acme"))).await.is_error);
    assert!(dispatch.call(projects(Some("ACME"))).await.is_error);
    assert_eq!(approver.seen.lock().unwrap().len(), 1);
}

/// Answers each ask after a pause: the first with `first`, the rest with `Sent`.
struct Slow {
    asked: std::sync::atomic::AtomicUsize,
    first: Decision,
}

impl Approver for Slow {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        let nth = self.asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let answer = if nth == 0 { self.first } else { Decision::Sent };
        let pause = if nth == 0 { 100 } else { 250 };
        async move {
            tokio::time::sleep(Duration::from_millis(pause)).await;
            answer.into()
        }
        .boxed()
    }
}

async fn four_owners_at_once(first: Decision) -> (Vec<Outcome>, usize, Rig) {
    let rig = rig(Some(ORIGIN), PROJECTS);
    let approver = Arc::new(Slow {
        asked: Default::default(),
        first,
    });
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    let outs = futures::future::join_all(
        ["a1", "a2", "a3", "a4"].map(|o| dispatch.call(projects(Some(o)))),
    )
    .await;
    let asked = approver.asked.load(std::sync::atomic::Ordering::SeqCst);
    (outs, asked, rig)
}

#[tokio::test]
async fn a_parallel_batch_of_four_foreign_owners_asks_three_at_most() {
    let (outs, asked, _rig) = four_owners_at_once(Decision::Sent).await;
    assert_eq!(asked, 3);
    assert_eq!(outs.iter().filter(|o| !o.is_error).count(), 3);
    let refused = outs.iter().find(|o| o.is_error).unwrap();
    assert!(
        refused
            .text
            .contains("too many other owners and repositories asked this turn"),
        "{}",
        refused.text
    );
}

#[tokio::test]
async fn a_decline_stops_the_parallel_asks_already_open() {
    let (outs, asked, rig) = four_owners_at_once(Decision::Denied("no")).await;
    assert!(asked <= 3);
    assert!(outs.iter().all(|o| o.is_error), "{outs:?}");
    assert!(!fs::exists(rig.dir.join("calls")).unwrap(), "gh ran");
}

// --- projects, slice 2: the items ---

/// The items of the fixture, of acme/roadmap and acme/app.
const ITEMS: &str = "cat \"$FIX/project-item-list.json\"";
/// The same with every item in `origin`.
const OWN_ITEMS: &str = "sed 's#acme/[a-z]*#O/r#g' \"$FIX/project-item-list.json\"";

fn items(owner: Option<&str>) -> Call {
    Call::Github(GhCall::ProjectItems {
        number: 4,
        owner: owner.map(|o| crate::core::ai::tools::github::Owner::new(o).unwrap()),
        limit: 30,
    })
}

// The items are a read like the others: fixed argv, pinned host, no fork
// probe, and the block of the conversation starts before the result.
#[tokio::test]
async fn project_items_run_the_fixed_argv_and_start_the_block() {
    let rig = rig(Some(ORIGIN), OWN_ITEMS);
    let (out, events) = one(&rig, items(None)).await;
    assert!(!out.is_error, "{out:?}");
    assert!(out.text.starts_with("<untrusted-tool-output id="));
    assert!(out.text.contains("draft: Rename the tool"), "{}", out.text);
    assert_eq!(
        rig.calls(),
        ["project item-list 4 --owner o --format json --limit 30"]
    );
    let env = fs::read_to_string(rig.dir.join("env")).unwrap();
    assert!(env.lines().any(|l| l == "GH_HOST=github.com"), "{env}");
    let (words, result) = shape(&events);
    assert_eq!(words, ["call", "started", "result"]);
    assert_eq!(result, Some((ToolStatus::Ok, "3 items, 43 more".into())));
}

// One `y` covers the projects of an owner and their items, and only them.
#[tokio::test]
async fn the_items_of_a_foreign_owner_ask_on_a_local_engine_once_with_its_list() {
    let rig = rig(Some(ORIGIN), OWN_ITEMS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(items(Some("acme"))).await.is_error);
    assert!(!dispatch.call(items(Some("ACME"))).await.is_error);
    let seen = approver.seen.lock().unwrap().clone();
    assert!(
        matches!(&seen[..], [(ApprovalAsk::GithubRead { repo, what, .. }, false)]
            if repo == "acme (not this repo's owner)"
                && what == "gh_project_item_list #4 of acme (max 30)"),
        "{seen:?}"
    );
    // The owner of origin stays free on a local engine.
    assert!(!dispatch.call(items(None)).await.is_error);
    assert_eq!(approver.seen.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_project_that_does_not_exist_is_named() {
    let script = "echo 'GraphQL: Could not resolve to a ProjectV2 with the number 4. (organization.projectV2)' >&2; exit 1";
    let rig = rig(Some(ORIGIN), script);
    let (out, _) = one(&rig, items(Some("acme"))).await;
    assert!(out.is_error);
    assert_eq!(out.text, "project #4 of acme was not found");
}

// A project read needs `read:project` and no more: the command is exact also
// when gh names no scope lazarobox knows, or the wider one that writes.
#[tokio::test]
async fn a_project_read_without_its_scope_gives_the_exact_command() {
    let want = "gh's token lacks the read:project scope: run gh auth refresh -s read:project in a shell pane and try again";
    for stderr in [
        "error: your authentication token is missing required scopes [read:project]",
        "error: your authentication token is missing required scopes [project]",
        "error: your authentication token is missing required scopes",
        "GraphQL: INSUFFICIENT_SCOPES",
    ] {
        for call in [items(None), projects(None)] {
            let rig = rig(Some(ORIGIN), &format!("echo '{stderr}' >&2; exit 1"));
            let (out, _) = one(&rig, call).await;
            assert_eq!(out.text, want, "{stderr}");
            assert_eq!(rig.calls().len(), 1, "lazarobox never runs the command");
        }
    }
}

#[tokio::test]
async fn too_many_items_say_to_lower_the_limit() {
    let rig = rig(Some(ORIGIN), "head -c 5000000 /dev/zero");
    let (out, _) = one(&rig, items(None)).await;
    assert!(out.is_error);
    assert_eq!(out.text, "the reply is too large; try a lower limit");
}

// --- another repository than origin ---

fn view_in(repo: &str) -> Call {
    Call::Github(GhCall::IssueView {
        number: 7,
        comments: false,
        repo: Some(crate::core::ai::tools::github::Repo::new(repo).unwrap()),
    })
}

/// The issue, as the repository the call names has it.
const VIEW: &str = "R=${5#github.com/}; sed \"s#pichu2707/lazarobox-shell/issues#$R/issues#\" \"$FIX/issue-view.json\"";

/// The `(repo, what)` of every ask, and whether `gh` had run before it.
fn asked(approver: &Watch) -> Vec<(String, String, bool)> {
    let seen = approver.seen.lock().unwrap().clone();
    seen.into_iter()
        .map(|(ask, ran)| match ask {
            ApprovalAsk::GithubRead { repo, what, .. } => (repo, what, ran),
            other => panic!("{other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn another_repo_asks_on_a_local_engine_before_gh_once_per_turn() {
    let rig = rig(Some(ORIGIN), VIEW);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, mut rx) = rig.turn(Locality::Local, approver.clone());
    let out = dispatch.call(view_in("acme/x")).await;
    assert!(!out.is_error, "{out:?}");
    assert!(
        out.text.contains("GitHub issue #7 of acme/x"),
        "{}",
        out.text
    );
    assert_eq!(
        asked(&approver),
        [(
            "acme/x".to_owned(),
            "gh_issue_view #7 in acme/x (not this repo)".to_owned(),
            false
        )]
    );
    assert_eq!(shape(&drain(&mut rx)).0, ["call", "started", "result"]);
    let calls = rig.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    assert!(
        calls.iter().all(|c| c.contains("github.com/acme/x ")),
        "{calls:?}"
    );
    assert!(!dispatch.call(view_in("ACME/X")).await.is_error);
    assert_eq!(asked(&approver).len(), 1);
    let (next, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!next.call(view_in("acme/x")).await.is_error);
    assert_eq!(asked(&approver).len(), 2);
}

// The owner of `origin` is not enough: its other repositories may be private.
#[tokio::test]
async fn another_repo_of_the_same_owner_asks_too() {
    let rig = rig(Some(ORIGIN), VIEW);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(view_in("o/private")).await.is_error);
    assert_eq!(asked(&approver)[0].0, "o/private");
}

#[tokio::test]
async fn the_origin_named_as_an_argument_is_the_origin() {
    let rig = rig(Some(ORIGIN), VIEW);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(view_in("O/R")).await.is_error);
    assert!(asked(&approver).is_empty());
    assert!(rig.calls().iter().all(|c| c.contains("github.com/o/r ")));
}

// On a cloud engine each repository has its own question, and one answer
// never stands for the other.
#[tokio::test]
async fn a_cloud_engine_asks_for_the_origin_and_for_the_other_repo() {
    let rig = rig(Some(ORIGIN), VIEW);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Cloud, approver.clone());
    for call in [view(7, false), view_in("acme/x"), view_in("acme/x")] {
        assert!(!dispatch.call(call).await.is_error);
    }
    let repos: Vec<String> = asked(&approver).into_iter().map(|a| a.0).collect();
    assert_eq!(repos, ["o/r", "acme/x"]);
}

#[tokio::test]
async fn a_yes_to_an_owner_is_not_a_yes_to_its_repo_nor_the_reverse() {
    let rig = rig(Some(ORIGIN), "cat \"$FIX/project-list.json\"");
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    dispatch.call(projects(Some("acme"))).await;
    dispatch.call(view_in("acme/x")).await;
    dispatch.call(view_in("beta/x")).await;
    assert_eq!(asked(&approver).len(), 3);
    // Owners and repositories share the limit of the turn.
    let fourth = dispatch.call(projects(Some("beta"))).await;
    assert_eq!(
        fourth.text,
        "too many other owners and repositories asked this turn"
    );
    assert_eq!(asked(&approver).len(), 3);
}

#[tokio::test]
async fn a_declined_repo_ends_every_foreign_ask_and_never_runs_gh() {
    let rig = rig(Some(ORIGIN), VIEW);
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    for call in [view_in("acme/x"), view_in("beta/y"), projects(Some("acme"))] {
        assert!(dispatch.call(call).await.is_error);
    }
    assert_eq!(asked(&approver).len(), 1);
    assert!(rig.calls().is_empty());
    // The origin is not a foreign one.
    assert!(!dispatch.call(view(7, false)).await.is_error);
}

#[tokio::test]
async fn another_repo_still_needs_an_origin_and_names_itself_when_not_found() {
    let none = rig(None, VIEW);
    let (out, _) = one(&none, view_in("acme/x")).await;
    assert_eq!(out.text, "this folder has no origin remote");
    assert!(none.calls().is_empty());
    let missing = rig(
        Some(ORIGIN),
        "cat \"$FIX/not-found-issue.stderr\" >&2; exit 1",
    );
    let (out, _) = one(&missing, view_in("acme/x")).await;
    assert_eq!(out.text, "#7 was not found in acme/x");
}

// --- the repositories of the items of a project ---

const ACME: &str = "2 other repositories";
const ACME_ASK: &str = "gh_project_item_list #4 of origin owner (max 30): items of acme/roadmap, acme/app (not this repo)";

// The project is of the owner of `origin`, but its items are of repositories
// nobody accepted: they ask by name on a local engine before the model reads.
#[tokio::test]
async fn items_of_other_repositories_ask_by_name_before_the_model_reads_them() {
    let rig = rig(Some(ORIGIN), ITEMS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, mut rx) = rig.turn(Locality::Local, approver.clone());
    let out = dispatch.call(items(None)).await;
    assert!(out.text.contains("Nested filtering"), "{}", out.text);
    assert!(!out.text.contains("left out"), "{}", out.text);
    assert_eq!(asked(&approver), [(ACME.into(), ACME_ASK.into(), true)]);
    assert_eq!(
        shape(&drain(&mut rx)).0,
        ["call", "started", "call", "result", "result"]
    );
    // Once per project and turn.
    assert!(!dispatch.call(items(None)).await.is_error);
    assert_eq!(asked(&approver).len(), 1);
    // A `y` to the items is not one to the issues of the repository.
    dispatch.call(view_in("acme/app")).await;
    assert_eq!(asked(&approver).len(), 2);
}

#[tokio::test]
async fn a_no_gives_only_the_items_of_origin_and_the_drafts_and_says_so() {
    let mixed = "sed 's#acme/app#O/r#g' \"$FIX/project-item-list.json\"";
    let rig = rig(Some(ORIGIN), mixed);
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    for _ in 0..2 {
        let out = dispatch.call(items(None)).await;
        assert!(!out.is_error, "{out:?}");
        assert!(out.text.contains("Fix the menu"), "{}", out.text);
        assert!(out.text.contains("Rename the tool"), "{}", out.text);
        for gone in ["acme", "roadmap", "Nested"] {
            assert!(!out.text.contains(gone), "{gone}: {}", out.text);
        }
        let says = "note: 1 item of other repositories left out: the user did not accept them";
        assert!(out.text.contains(says), "{}", out.text);
    }
    // One question, which names the one repository, and the no ends the rest.
    let first = &asked(&approver)[..];
    assert!(matches!(first, [(repo, _, true)] if repo == "acme/roadmap"));
    assert!(dispatch.call(view_in("beta/x")).await.is_error);
    assert_eq!(asked(&approver).len(), 1);
}

// The limit of the turn counts projects too; without a question they are left
// out, never shown.
#[tokio::test]
async fn items_past_the_limit_of_the_turn_are_left_out() {
    let rig = rig(
        Some(ORIGIN),
        &format!("case \"$1\" in project) {ITEMS};; *) {VIEW};; esac"),
    );
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    for repo in ["a/x", "b/x", "c/x"] {
        assert!(!dispatch.call(view_in(repo)).await.is_error);
    }
    let out = dispatch.call(items(None)).await;
    assert!(!out.is_error && !out.text.contains("acme"), "{}", out.text);
    let says = "note: 2 items of other repositories left out: not asked about, too many other owners and repositories asked this turn";
    assert!(out.text.contains(says), "{}", out.text);
    assert_eq!(asked(&approver).len(), 3);
}

// A repository accepted in this turn needs no second question, and one that
// shows up after the question of the project is left out.
#[tokio::test]
async fn only_the_repositories_that_were_accepted_are_shown() {
    let script = "if [ -f \"$DIR/late\" ]; then sed 's#acme/app#late/z#g' \"$FIX/project-item-list.json\"; else cat \"$FIX/project-item-list.json\"; fi";
    let rig = rig(Some(ORIGIN), script);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(items(None)).await.is_error);
    fs::write(rig.dir.join("late"), "").unwrap();
    let out = dispatch.call(items(None)).await;
    assert!(out.text.contains("acme/roadmap#928"), "{}", out.text);
    assert!(!out.text.contains("late/z"), "{}", out.text);
    assert!(out.text.contains("note: 1 item of other"), "{}", out.text);
    assert_eq!(asked(&approver).len(), 1);
}

// The owner's `y` is asked before `gh`, the one for its repositories after.
#[tokio::test]
async fn the_items_of_a_foreign_owner_ask_for_their_repositories_too() {
    let rig = rig(Some(ORIGIN), ITEMS);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Cloud, approver.clone());
    assert!(!dispatch.call(items(Some("acme"))).await.is_error);
    let seen = asked(&approver);
    let repos: Vec<_> = seen.iter().map(|(repo, _, ran)| (&**repo, *ran)).collect();
    assert_eq!(
        repos,
        [("acme (not this repo's owner)", false), (ACME, true)]
    );
}

// --- a repository that GitHub follows to another name ---

#[tokio::test]
async fn a_renamed_repository_gives_nothing_and_is_named() {
    let moved = VIEW.replace("${5#github.com/}", "beta/new");
    let list = "echo '[{\"number\":1,\"title\":\"AAAA\",\"url\":\"https://github.com/beta/new/issues/1\"}]'";
    let script = format!("case \"$2\" in list) {list};; *) {moved};; esac");
    let rig = rig(Some(ORIGIN), &script);
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver);
    let list_in = Call::Github(GhCall::IssueList {
        state: State::Open,
        limit: 5,
        repo: crate::core::ai::tools::github::Repo::new("acme/x"),
    });
    for call in [view_in("acme/x"), list_in] {
        let out = dispatch.call(call).await;
        assert!(out.is_error);
        assert_eq!(
            out.text,
            "acme/x is beta/new on GitHub now: nothing was read; ask for beta/new by its name"
        );
    }
}

#[tokio::test]
async fn an_answer_that_names_no_repository_gives_nothing() {
    for url in [
        "",
        "https://evil.test/acme/x/issues/7",
        "https://github.com/acme/x y/issues/7",
    ] {
        let script = format!("echo '{{\"number\":7,\"title\":\"AAAA\",\"url\":\"{url}\"}}'");
        let rig = rig(Some(ORIGIN), &script);
        let (dispatch, _rx) = rig.turn(Locality::Local, watch(&rig, Decision::Sent));
        let out = dispatch.call(view_in("acme/x")).await;
        assert_eq!(out.text, "gh returned something unreadable", "{url}");
    }
    // In another case it is the same repository.
    let script =
        "echo '{\"number\":7,\"title\":\"AAAA\",\"url\":\"https://github.com/Acme/X/issues/7\"}'";
    let rig = rig(Some(ORIGIN), script);
    let (dispatch, _rx) = rig.turn(Locality::Local, watch(&rig, Decision::Sent));
    assert!(!dispatch.call(view_in("acme/x")).await.is_error);
}

/// A reply of project items: each a title, a repository and its links.
fn reply(all: &[(&str, &str, &[&str])]) -> String {
    let items: Vec<_> = (all.iter())
        .map(|(title, repo, links)| {
            serde_json::json!({
                "title": title,
                "content": {"type": "Issue", "repository": repo, "number": 1},
                "linked pull requests": links,
            })
        })
        .collect();
    serde_json::json!({"items": items, "totalCount": all.len()}).to_string()
}

/// A rig whose project reply is the file `items`, so a test can change it.
fn with_reply(json: &str) -> Rig {
    let rig = rig(Some(ORIGIN), "cat \"$DIR/items\"");
    fs::write(rig.dir.join("items"), json).unwrap();
    rig
}

// A `y` covers what the question named and nothing else.
#[tokio::test]
async fn a_yes_covers_only_the_repositories_the_question_named() {
    let repos: Vec<String> = (0..40).map(|n| format!("owner-{n}/some-name")).collect();
    let all: Vec<_> = repos.iter().map(|r| ("title", &**r, &[][..])).collect();
    let rig = with_reply(&reply(&all));
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    let out = dispatch.call(items(None)).await;
    let what = asked(&approver)[0].1.clone();
    let named = repos.iter().filter(|r| what.contains(&***r)).count();
    assert!(named > 3 && named < 40, "{what}");
    let more = format!(
        "(not this repo); {} more repositories stay left out",
        40 - named
    );
    assert!(what.ends_with(&more), "{what}");
    for repo in &repos {
        assert_eq!(
            out.text.contains(&format!("{repo}#")),
            what.contains(&**repo),
            "{repo}"
        );
    }
    let says = format!(
        "note: {} items of other repositories left out: not asked about",
        40 - named
    );
    assert!(out.text.contains(&says), "{}", out.text);
}

// The links of an item can be of another repository than the item.
#[tokio::test]
async fn a_link_to_another_repository_is_asked_for_like_an_item() {
    let json = reply(&[(
        "mine",
        "o/r",
        &[
            "https://github.com/O/R/pull/2",
            "https://github.com/acme/x/pull/3",
        ],
    )]);
    for (answer, seen) in [(Decision::Sent, true), (Decision::Denied("no"), false)] {
        let rig = with_reply(&json);
        let approver = watch(&rig, answer);
        let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
        let out = dispatch.call(items(None)).await;
        assert_eq!(asked(&approver)[0].0, "acme/x");
        assert!(
            out.text.contains("mine") && out.text.contains("O/R/pull/2"),
            "{}",
            out.text
        );
        assert_eq!(out.text.contains("acme"), seen, "{}", out.text);
        let says = "note: 1 link of other repositories left out: the user did not accept them";
        assert_eq!(out.text.contains(says), !seen, "{}", out.text);
    }
}

// The note never says the user refused what nobody asked.
#[tokio::test]
async fn a_repository_that_shows_up_later_is_said_to_be_not_asked_about() {
    let rig = with_reply(&reply(&[("one", "acme/x", &[])]));
    let approver = watch(&rig, Decision::Sent);
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(!dispatch.call(items(None)).await.is_error);
    fs::write(rig.dir.join("items"), reply(&[("two", "late/z", &[])])).unwrap();
    let out = dispatch.call(items(None)).await;
    let says = "1 item of other repositories left out: not asked about, one question per project and turn; to ask, read the repository with gh_issue_list and its repo, or list the project in a later turn";
    assert!(out.text.contains(says), "{}", out.text);
    assert!(!out.text.contains("late/z"), "{}", out.text);
    // As it says: a `y` to the repository brings its items.
    let issues = "[{\"number\":1,\"title\":\"t\",\"url\":\"https://github.com/late/z/issues/1\"}]";
    fs::write(rig.dir.join("items"), issues).unwrap();
    assert!(!dispatch.call(list_in("late/z")).await.is_error);
    fs::write(rig.dir.join("items"), reply(&[("two", "late/z", &[])])).unwrap();
    let out = dispatch.call(items(None)).await;
    assert!(out.text.contains("late/z#1"), "{}", out.text);
}

// One no ends the questions about other repositories, this one too.
#[tokio::test]
async fn a_declined_repository_ends_the_question_about_items() {
    let rig = with_reply(&reply(&[("one", "acme/x", &[]), ("mine", "o/r", &[])]));
    let approver = watch(&rig, Decision::Denied("no"));
    let (dispatch, _rx) = rig.turn(Locality::Local, approver.clone());
    assert!(dispatch.call(view_in("beta/y")).await.is_error);
    let out = dispatch.call(items(None)).await;
    assert_eq!(asked(&approver).len(), 1, "no second question");
    assert!(
        out.text.contains("mine") && !out.text.contains("acme"),
        "{}",
        out.text
    );
    let says = "left out: not asked about, the user declined another repository in this turn";
    assert!(out.text.contains(says), "{}", out.text);
}

fn list_in(repo: &str) -> Call {
    Call::Github(GhCall::IssueList {
        state: State::Open,
        limit: 5,
        repo: crate::core::ai::tools::github::Repo::new(repo),
    })
}
