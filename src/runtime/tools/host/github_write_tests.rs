//! The GitHub writes in the host, with a fake `gh` and a local repository:
//! nothing here reaches GitHub. Spec: github-tools (The writes): every write
//! asks, the text shown is the text sent, a secret is refused before the
//! question, and every failure says whether something was sent.

use std::{fs, sync::Mutex, time::Duration};

use futures::{FutureExt, future::BoxFuture};
use tokio::sync::mpsc;

use super::{
    exec_tests::Asks,
    github_run_tests::{ORIGIN, Rig, drain, rig_with},
    *,
};
use crate::core::ai::{
    chat::{approval::ApprovalAsk, review::GithubWriteReview},
    tools::{
        github_write::{GhWrite, fakes::made},
        registry::Family,
    },
};

const PUBLIC: &str = "echo '{\"nameWithOwner\":\"o/r\",\"visibility\":\"PUBLIC\"}'";
const LINK: &str = "https://github.com/o/r/issues/7#issuecomment-12";

/// A `gh` that keeps the body it was given and answers with `then`.
fn takes(then: &str) -> String {
    format!("cat > \"$DIR/body\"; {then}")
}

fn posts() -> String {
    takes(&format!("echo '{LINK}'"))
}

const TARGET: &str = "echo '{\"url\":\"https://github.com/o/r/issues/7\",\"title\":\"Crash\",\"state\":\"open\",\"pull\":false,\"merged\":false}'";

/// `main`, with the read of issue 7 answered by `target`.
fn with_target(target: &str, main: &str) -> String {
    format!("case \"$*\" in\n*repos/o/r/issues/7*) {target};;\n*) {main};;\nesac")
}

fn rig(main: &str, probe: &str) -> Rig {
    let main = with_target(TARGET, main);
    rig_with(Some(ORIGIN), &main, probe, Duration::from_secs(30))
}

fn turn(
    rig: &Rig,
    approver: Arc<dyn Approver>,
    change: impl FnOnce(&mut TurnScope),
) -> (Arc<dyn Dispatch>, mpsc::Receiver<StreamEvent>) {
    let (tx, rx) = mpsc::channel(64);
    let mut scope = TurnScope::new(tx, Locality::Local, rig.proj.clone());
    scope.approver = approver;
    scope.families = FamilySet::LEGACY.with(Family::Github).with(Family::Write);
    change(&mut scope);
    (rig.host.dispatch(scope), rx)
}

fn comment(body: &str) -> Call {
    Call::GithubWrite(GhWrite::Comment {
        number: 7,
        body: body.to_owned(),
    })
}

async fn run(rig: &Rig, call: Call, answer: Decision) -> (Outcome, Vec<StreamEvent>, Arc<Asks>) {
    let asks = Asks::new(answer);
    let (dispatch, mut rx) = turn(rig, asks.clone(), |_| {});
    let out = dispatch.call(call).await;
    (out, drain(&mut rx), asks)
}

fn review(asks: &Asks) -> Arc<GithubWriteReview> {
    match &asks.asked()[..] {
        [ApprovalAsk::GithubWrite(review)] => review.clone(),
        other => panic!("{other:?}"),
    }
}

fn notices(events: &[StreamEvent]) -> Vec<String> {
    let line = |e: &StreamEvent| match e {
        StreamEvent::Notice(line) => Some(line.clone()),
        _ => None,
    };
    events.iter().filter_map(line).collect()
}

fn body(rig: &Rig) -> Option<String> {
    fs::read_to_string(rig.dir.join("body")).ok()
}

const PROBE: &str = "repo view github.com/o/r --json nameWithOwner,visibility,defaultBranchRef";
const READ: &str = "api --hostname github.com --method GET repos/o/r/issues/7 --jq {url: .html_url, title, state, pull: (.pull_request != null), merged: (.pull_request.merged_at != null)}";
const SEND: &str = "issue comment 7 --repo github.com/o/r --body-file -";

#[tokio::test]
async fn a_yes_sends_the_shown_bytes_to_origin_and_gives_the_link() {
    let rig = rig(&posts(), PUBLIC);
    let text = "Hi @ana\r\n\u{200b}--web  \n\n";
    let (out, events, asks) = run(&rig, comment(text), Decision::Sent).await;
    assert!(!out.is_error, "{out:?}");
    assert_eq!(out.text, format!("comment on #7 sent: {LINK}"));
    assert_eq!(body(&rig).as_deref(), Some(text));
    assert_eq!(rig.calls(), [PROBE, READ, SEND]);
    let shown = review(&asks);
    assert_eq!(shown.write().body(), text);
    assert_eq!(shown.facts().slug.to_string(), "o/r");
    assert!(shown.facts().visibility.told().starts_with("public"));
    assert!(!shown.facts().github_read);
    let target = shown.facts().target.clone().unwrap();
    assert_eq!(
        (&*target.what, &*target.title),
        ("issue #7 (open)", "Crash")
    );
    assert!(notices(&events).is_empty());
    // The row runs only once the user said yes: a cancel then tells it.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, StreamEvent::ToolLive { .. }))
    );
}

#[tokio::test]
async fn no_answer_but_the_users_yes_sends() {
    for answer in [
        Decision::Denied("declined"),
        Decision::Unprompted,
        Decision::Standing,
        Decision::Typed(1),
        Decision::SentNotRun("x"),
        Decision::Busy(1),
    ] {
        let rig = rig(&posts(), PUBLIC);
        let (out, events, _) = run(&rig, comment("hi"), answer).await;
        assert!(out.is_error && out.text.starts_with("denied"), "{out:?}");
        assert_eq!(rig.calls(), [PROBE, READ], "{answer:?}");
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, StreamEvent::ToolLive { .. }))
        );
    }
}

#[tokio::test]
async fn every_write_asks_again() {
    let rig = rig(&posts(), PUBLIC);
    let asks = Asks::new(Decision::Sent);
    let (dispatch, _rx) = turn(&rig, asks.clone(), |_| {});
    for _ in 0..2 {
        assert!(!dispatch.call(comment("same")).await.is_error);
    }
    assert_eq!(asks.asked().len(), 2);
}

#[tokio::test]
async fn the_question_says_that_github_text_was_read() {
    let rig = rig(&posts(), PUBLIC);
    let asks = Asks::new(Decision::Sent);
    let (dispatch, _rx) = turn(&rig, asks.clone(), |scope| {
        scope.github_read = std::sync::atomic::AtomicBool::new(true);
    });
    dispatch.call(comment("hi")).await;
    assert!(review(&asks).facts().github_read);
}

#[tokio::test]
async fn a_secret_is_refused_before_anything_runs_and_is_not_repeated() {
    let rig = rig(&posts(), PUBLIC);
    let (out, events, asks) = run(&rig, comment(&made("key: §g§f")), Decision::Sent).await;
    assert!(out.is_error);
    assert!(out.text.contains("a GitHub token"), "{}", out.text);
    assert!(!format!("{out:?}{events:?}").contains("AAAA"));
    assert!(asks.asked().is_empty() && rig.calls().is_empty());
}

#[tokio::test]
async fn a_turn_without_both_families_or_of_a_run_has_no_such_tool() {
    let rig = rig(&posts(), PUBLIC);
    for families in [
        FamilySet::LEGACY.with(Family::Github),
        FamilySet::LEGACY.with(Family::Write),
    ] {
        let asks = Asks::new(Decision::Sent);
        let (dispatch, _rx) = turn(&rig, asks.clone(), |s| s.families = families);
        let out = dispatch.call(comment("hi")).await;
        assert!(out.is_error && asks.asked().is_empty(), "{out:?}");
    }
    assert!(rig.calls().is_empty());
}

#[tokio::test]
async fn local_only_refuses_a_write_at_the_start_and_after_the_yes() {
    let off = crate::core::ai::config::GITHUB_OFF_LOCAL_ONLY;
    let rig = rig(&posts(), PUBLIC);
    rig.host.set_local_only(true);
    let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
    assert!(out.text.contains(off) && asks.asked().is_empty(), "{out:?}");
    assert!(rig.calls().is_empty());

    struct ComesOn(Arc<ToolHost>);
    impl Approver for ComesOn {
        fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
            self.0.set_local_only(true);
            async move { Decision::Sent.into() }.boxed()
        }
    }
    rig.host.set_local_only(false);
    let (dispatch, _rx) = turn(&rig, Arc::new(ComesOn(rig.host.clone())), |_| {});
    let out = dispatch.call(comment("hi")).await;
    assert!(out.is_error && out.text.contains(off), "{out:?}");
    assert_eq!(rig.calls(), [PROBE, READ]);
}

// The question is built on facts: what rules the write out refuses it, and
// what only hides a fact is told as unknown.
#[tokio::test]
async fn the_probe_refuses_or_leaves_the_visibility_unknown() {
    for (probe, says) in [
        ("exit 4", "gh is not logged in"),
        ("echo 'HTTP 401: Bad credentials' >&2; exit 1", "rejected"),
        (
            "echo 'GraphQL: Could not resolve to a Repository' >&2; exit 1",
            "was not found on GitHub",
        ),
        (
            "echo '{\"nameWithOwner\":\"new/name\",\"visibility\":\"PUBLIC\"}'",
            "now new/name",
        ),
    ] {
        let rig = rig(&posts(), probe);
        let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(out.is_error && out.text.contains(says), "{out:?}");
        assert!(asks.asked().is_empty() && body(&rig).is_none());
    }
    for probe in ["echo 'HTTP 502' >&2; exit 1", "echo nonsense"] {
        let rig = rig(&posts(), probe);
        let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(!out.is_error, "{out:?}");
        let told = review(&asks).facts().visibility.told();
        assert!(told.contains("could not tell"), "{told}");
    }
}

#[tokio::test]
async fn a_refused_write_says_that_nothing_was_sent() {
    for (then, says) in [
        ("exit 4", "gh is not logged in"),
        (
            "echo 'GraphQL: Resource not accessible by personal access token (addComment)' >&2; exit 1",
            "may not write there",
        ),
        (
            "echo 'GraphQL: Could not resolve to an issue or pull request with the number of 7.' >&2; exit 1",
            "no issue or pull request has that number",
        ),
        (
            "echo 'error connecting to api.github.com' >&2; exit 1",
            "could not be reached",
        ),
    ] {
        let rig = rig(&takes(then), PUBLIC);
        let (out, events, _) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(out.is_error, "{out:?}");
        assert!(out.text.starts_with("not sent: "), "{}", out.text);
        assert!(out.text.contains(says), "{}", out.text);
        // What `gh` said is for the user, never for the model.
        assert!(notices(&events)[0].starts_with("gh failed (exit "));
        assert!(!out.text.contains("GraphQL"), "{}", out.text);
        assert_eq!(rig.calls(), [PROBE, READ, SEND], "never tried again");
    }
}

#[tokio::test]
async fn an_unknown_end_says_it_may_have_been_sent_and_where_to_look() {
    let slow = Duration::from_millis(700);
    for (then, bound) in [
        ("sleep 20", slow),
        (
            "echo 'HTTP 502: Bad Gateway' >&2; exit 1",
            Duration::from_secs(30),
        ),
        ("echo https://evil.test/x", Duration::from_secs(30)),
        ("true", Duration::from_secs(30)),
    ] {
        let rig = rig_with(
            Some(ORIGIN),
            &with_target(TARGET, &takes(then)),
            PUBLIC,
            bound,
        );
        let (out, events, _) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(out.is_error, "{out:?}");
        for part in ["may have been sent", "https://github.com/o/r/issues/7"] {
            assert!(out.text.contains(part), "{then}: {}", out.text);
        }
        assert!(!out.text.contains("evil"), "{}", out.text);
        let said = notices(&events);
        assert!(
            said.last().unwrap().contains("may have been sent"),
            "{said:?}"
        );
        let sends = rig.calls().iter().filter(|c| *c == SEND).count();
        assert_eq!(sends, 1, "never tried again");
    }
}

// The origin may change while the question is open: the write goes where the
// question said.
#[tokio::test]
async fn it_goes_to_the_repository_the_question_showed() {
    struct Moves(PathBuf, Mutex<u32>);
    impl Approver for Moves {
        fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
            *self.1.lock().unwrap() += 1;
            let config = self.0.join(".git/config");
            let text = fs::read_to_string(&config).unwrap();
            fs::write(&config, text.replace("o/r.git", "x/y.git")).unwrap();
            async move { Decision::Sent.into() }.boxed()
        }
    }
    let rig = rig(&posts(), PUBLIC);
    let moves = Arc::new(Moves(rig.proj.clone(), Mutex::new(0)));
    let (dispatch, _rx) = turn(&rig, moves.clone(), |_| {});
    assert!(!dispatch.call(comment("hi")).await.is_error);
    assert_eq!(*moves.1.lock().unwrap(), 1);
    assert_eq!(rig.calls(), [PROBE, READ, SEND]);
}

#[tokio::test]
async fn a_number_that_cannot_be_read_opens_no_question() {
    for (target, says) in [
        (
            "echo 'gh: Not Found (HTTP 404)' >&2; exit 1",
            "o/r has no issue or pull request #7",
        ),
        ("echo 'HTTP 502' >&2; exit 1", "could not read what #7 is"),
        ("echo nonsense", "could not read what #7 is"),
        ("exit 4", "gh is not logged in"),
        (
            "echo '{\"url\":\"https://github.com/x/y/issues/7\",\"title\":\"t\",\"state\":\"open\",\"pull\":false}'",
            "is not an issue or pull request of o/r now",
        ),
    ] {
        let main = with_target(target, &posts());
        let rig = rig_with(Some(ORIGIN), &main, PUBLIC, Duration::from_secs(30));
        let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(
            out.is_error && out.text.starts_with("not sent: "),
            "{out:?}"
        );
        assert!(out.text.contains(says), "{out:?}");
        assert!(asks.asked().is_empty() && body(&rig).is_none());
    }
}

#[tokio::test]
async fn an_origin_with_two_urls_is_refused() {
    let rig = rig(&posts(), PUBLIC);
    let config = rig.proj.join(".git/config");
    let text = fs::read_to_string(&config).unwrap();
    let two = format!("\turl = https://github.com/x/y.git\n\turl = {ORIGIN}");
    fs::write(&config, text.replace(&format!("\turl = {ORIGIN}"), &two)).unwrap();
    let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
    assert!(out.text.contains("origin has 2 urls"), "{out:?}");
    assert!(asks.asked().is_empty() && rig.calls().is_empty());
}

// --- gh_pr_create ---

const MAIN: &str = "echo '{\"nameWithOwner\":\"o/r\",\"visibility\":\"PUBLIC\",\"defaultBranchRef\":{\"name\":\"main\"}}'";
const PR_LINK: &str = "https://github.com/o/r/pull/12";

/// The answers of a `gh` for a pushed branch with one commit and no open pull
/// request. `SHA` is a file, so a test can move the pushed branch.
struct Hub {
    branch: &'static str,
    open: &'static str,
    ahead: &'static str,
    post: &'static str,
}

const HUB: Hub = Hub {
    branch: "echo \"{\\\"sha\\\":\\\"$(cat \"$DIR/sha\")\\\",\\\"protected\\\":false}\"",
    open: "echo '[]'",
    ahead: "echo '{\"ahead\":1,\"subjects\":[\"feat: x\"]}'",
    post: "cat > \"$DIR/body\"; echo https://github.com/o/r/pull/12",
};

impl Hub {
    fn script(&self) -> String {
        format!(
            "case \"$*\" in\n*branches/*) {};;\n'pr list'*) {};;\n*compare/*) {};;\n*'--method POST'*) {};;\n*) exit 9;;\nesac",
            self.branch, self.open, self.ahead, self.post
        )
    }

    /// A rig on the branch `name` with one commit, pushed as it is.
    fn rig(&self, name: &str) -> Rig {
        let rig = rig(&self.script(), MAIN);
        git(&rig, &["checkout", "-q", "-b", name]);
        commit(&rig);
        fs::write(rig.dir.join("sha"), head(&rig)).unwrap();
        rig
    }
}

fn git(rig: &Rig, args: &[&str]) -> String {
    let out = std::process::Command::new("/usr/bin/git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(&rig.proj)
        .env_clear()
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap()
}

fn commit(rig: &Rig) {
    git(rig, &["commit", "-q", "--allow-empty", "-m", "feat: x"]);
}

fn head(rig: &Rig) -> String {
    git(rig, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn pr() -> Call {
    Call::GithubWrite(GhWrite::PrCreate {
        title: "Add x".to_owned(),
        body: "Closes #7\n".to_owned(),
        draft: true,
    })
}

fn posted(rig: &Rig) -> usize {
    let calls = rig.calls();
    calls.iter().filter(|c| c.contains("--method POST")).count()
}

#[tokio::test]
async fn a_pull_request_goes_from_the_pushed_branch_to_the_default_one() {
    let rig = HUB.rig("feat/x");
    let (out, _, asks) = run(&rig, pr(), Decision::Sent).await;
    assert_eq!(out.text, format!("new draft pull request sent: {PR_LINK}"));
    let review = review(&asks);
    let pull = review.facts().pull.as_ref().unwrap();
    assert_eq!((&*pull.head, &*pull.base), ("feat/x", "main"));
    assert_eq!((&pull.sha, pull.commits), (&head(&rig), 1));
    assert_eq!(pull.subjects, ["feat: x"]);
    let sent: serde_json::Value = serde_json::from_str(&body(&rig).unwrap()).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({
            "title": "Add x", "body": "Closes #7\n", "draft": true,
            "head": "feat/x", "base": "main",
        })
    );
    assert_eq!(posted(&rig), 1);
}

#[tokio::test]
async fn a_branch_that_cannot_have_one_is_refused_before_the_question() {
    let not_found = "echo 'gh: Branch not found (HTTP 404)' >&2; exit 1";
    for (name, hub, says) in [
        ("main", HUB, "main is the default branch or a protected one"),
        ("Develop", HUB, "a protected one"),
        (
            "feat/x",
            Hub {
                branch: not_found,
                ..HUB
            },
            "feat/x is not on GitHub yet; push it with git_push first",
        ),
        (
            "feat/x",
            Hub {
                branch: "echo '{\"sha\":\"0\",\"protected\":false}'",
                ..HUB
            },
            "not at your last commit; bring them together with git_push",
        ),
        (
            "feat/x",
            Hub {
                branch: "echo \"{\\\"sha\\\":\\\"$(cat \"$DIR/sha\")\\\",\\\"protected\\\":true}\"",
                ..HUB
            },
            "feat/x is a protected branch on GitHub",
        ),
        (
            "feat/x",
            Hub {
                open: "echo '[{\"url\":\"https://github.com/o/r/pull/3\",\"isCrossRepository\":false}]'",
                ..HUB
            },
            "already has an open pull request: https://github.com/o/r/pull/3",
        ),
        (
            "feat/x",
            Hub {
                ahead: "echo '{\"ahead\":0,\"subjects\":[]}'",
                ..HUB
            },
            "feat/x has no commits that main lacks",
        ),
        (
            "feat/x",
            Hub {
                ahead: "echo 'HTTP 502' >&2; exit 1",
                ..HUB
            },
            "GitHub did not tell what the pull request would hold",
        ),
        (
            "feat/x",
            Hub {
                open: "exit 4",
                ..HUB
            },
            "gh is not logged in",
        ),
    ] {
        let rig = hub.rig(name);
        let (out, _, asks) = run(&rig, pr(), Decision::Sent).await;
        assert!(out.is_error && out.text.contains(says), "{says}: {out:?}");
        assert!(out.text.starts_with("not sent: "), "{}", out.text);
        assert!(asks.asked().is_empty() && posted(&rig) == 0, "{says}");
    }
}

#[tokio::test]
async fn a_detached_head_or_an_unknown_default_branch_is_refused() {
    let detached = HUB.rig("feat/x");
    git(&detached, &["checkout", "-q", "--detach"]);
    let (out, _, asks) = run(&detached, pr(), Decision::Sent).await;
    assert!(out.text.contains("detached HEAD"), "{out:?}");
    assert!(asks.asked().is_empty());

    let rig = rig(&HUB.script(), PUBLIC);
    git(&rig, &["checkout", "-q", "-b", "feat/x"]);
    commit(&rig);
    let (out, _, asks) = run(&rig, pr(), Decision::Sent).await;
    assert!(
        out.text.contains("could not read the default branch"),
        "{out:?}"
    );
    assert!(asks.asked().is_empty() && posted(&rig) == 0);
}

/// Changes something while the question is open, then says yes.
struct Moves(Box<dyn Fn() + Send + Sync>);
impl Approver for Moves {
    fn ask(&self, _: CallId, _: &ApprovalAsk) -> BoxFuture<'static, Answer> {
        (self.0)();
        async move { Decision::Sent.into() }.boxed()
    }
}

// The commits the user read are the ones that go: a branch that moved, here
// or on GitHub, while the question was open sends nothing.
#[tokio::test]
async fn a_branch_that_moved_while_the_question_was_open_sends_nothing() {
    let here = Arc::new(HUB.rig("feat/x"));
    let both = Arc::new(HUB.rig("feat/x"));
    let (a, b) = (here.clone(), both.clone());
    let local: Box<dyn Fn() + Send + Sync> = Box::new(move || {
        git(&a, &["commit", "-q", "--allow-empty", "-m", "late"]);
    });
    let pushed: Box<dyn Fn() + Send + Sync> = Box::new(move || {
        git(&b, &["commit", "-q", "--allow-empty", "-m", "late"]);
        fs::write(b.dir.join("sha"), head(&b)).unwrap();
    });
    for (rig, change, says) in [
        (here, local, "not at your last commit"),
        (both, pushed, "changed while the question was open"),
    ] {
        let (dispatch, _rx) = turn(&rig, Arc::new(Moves(change)), |_| {});
        let out = dispatch.call(pr()).await;
        assert!(out.is_error && out.text.contains(says), "{out:?}");
        assert_eq!(posted(&rig), 0);
    }
}

#[tokio::test]
async fn a_pull_request_that_ends_badly_says_what_is_known() {
    for (post, says) in [
        (
            "cat >/dev/null; echo 'gh: Validation Failed (HTTP 422)' >&2; exit 1",
            "not sent: GitHub refused it",
        ),
        (
            "cat >/dev/null; echo 'gh: Bad Gateway (HTTP 502)' >&2; exit 1",
            "the new draft pull request may have been sent; check https://github.com/o/r/pulls",
        ),
    ] {
        let rig = Hub { post, ..HUB }.rig("feat/x");
        let (out, events, _) = run(&rig, pr(), Decision::Sent).await;
        assert!(out.is_error && out.text.contains(says), "{out:?}");
        assert!(!notices(&events).is_empty());
        assert_eq!(posted(&rig), 1);
    }
}

// The pushed branch says it is not protected, or there is no pull request.
#[tokio::test]
async fn a_branch_with_no_word_on_its_protection_is_refused() {
    let rig = Hub {
        branch: "echo \"{\\\"sha\\\":\\\"$(cat \"$DIR/sha\")\\\"}\"",
        ..HUB
    }
    .rig("feat/x");
    let (out, _, asks) = run(&rig, pr(), Decision::Sent).await;
    assert!(out.text.contains("is a protected branch"), "{out:?}");
    assert!(asks.asked().is_empty() && posted(&rig) == 0);
}

// The user said yes to a private repository: a public one is another place.
#[tokio::test]
async fn a_repository_made_public_while_the_question_was_open_gets_nothing() {
    let probe = MAIN.replace("PUBLIC", "'$(cat \"$DIR/visibility\")'");
    let rig = Arc::new(rig(&HUB.script(), &probe));
    git(&rig, &["checkout", "-q", "-b", "feat/x"]);
    commit(&rig);
    fs::write(rig.dir.join("sha"), head(&rig)).unwrap();
    fs::write(rig.dir.join("visibility"), "PRIVATE").unwrap();
    let opened = rig.clone();
    let open: Box<dyn Fn() + Send + Sync> = Box::new(move || {
        fs::write(opened.dir.join("visibility"), "PUBLIC").unwrap();
    });
    let (dispatch, _rx) = turn(&rig, Arc::new(Moves(open)), |_| {});
    let out = dispatch.call(pr()).await;
    let says = "changed while the question was open";
    assert!(out.is_error && out.text.contains(says), "{out:?}");
    assert_eq!(posted(&rig), 0);
}

/// A probe that answers `first` once and `then` from there on.
fn turns(first: &str, then: &str) -> String {
    let say = |v: &str| match v {
        "" => "echo 'HTTP 502' >&2; exit 1".to_owned(),
        v => format!("echo '{{\"nameWithOwner\":\"o/r\",\"visibility\":\"{v}\"}}'"),
    };
    format!(
        "if [ -f \"$DIR/again\" ]; then {}; else : > \"$DIR/again\"; {}; fi",
        say(then),
        say(first)
    )
}

// The user said yes to a comment that few could read.
#[tokio::test]
async fn a_comment_is_not_sent_when_more_people_can_read_it_after_the_yes() {
    for (first, then) in [
        ("PRIVATE", "PUBLIC"),
        ("INTERNAL", "PUBLIC"),
        ("PRIVATE", "INTERNAL"),
        ("", "PUBLIC"),
        // It cannot be known any more.
        ("PRIVATE", ""),
    ] {
        let rig = rig(&posts(), &turns(first, then));
        let (out, _, asks) = run(&rig, comment("hi"), Decision::Sent).await;
        assert_eq!(asks.asked().len(), 1);
        assert!(out.is_error, "{first} {then}: {out:?}");
        assert!(
            out.text.starts_with("not sent: ") && out.text.ends_with("ask again"),
            "{}",
            out.text
        );
        assert_eq!(rig.calls(), [PROBE, READ, PROBE], "{first} {then}");
        assert!(body(&rig).is_none());
    }
    for (first, then) in [("PRIVATE", "PRIVATE"), ("PUBLIC", "PRIVATE"), ("", "")] {
        let rig = rig(&posts(), &turns(first, then));
        let (out, _, _) = run(&rig, comment("hi"), Decision::Sent).await;
        assert!(!out.is_error, "{first} {then}: {out:?}");
    }
}

// The second check of a tool that the parse already refuses: a worker never
// writes to GitHub, even with both families in its scope.
#[test]
fn the_gate_refuses_a_worker_with_every_family() {
    let rig = rig(&posts(), PUBLIC);
    let (tx, _rx) = mpsc::channel(1);
    let mut scope = TurnScope::new(tx, Locality::Local, rig.proj.clone());
    scope.families = FamilySet::LEGACY.with(Family::Github).with(Family::Write);
    assert!(super::files::gate(&scope, &comment("hi")).is_ok());
    scope.read_scope = Some(crate::runtime::tools::WorkerScope {
        handle: Arc::new(super::exec_tests::ThreeWorkers),
        run: crate::core::ai::orchestra::RunId(1),
        worker: crate::core::ai::orchestra::WorkerId(2),
        label: "w".to_owned(),
    });
    assert!(super::files::gate(&scope, &comment("hi")).is_err());
}
