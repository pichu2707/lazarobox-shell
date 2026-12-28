//! The spawn core, driven with `/bin/sh` scripts: it sits below the
//! allow-list, so these are programs the allow-list would never let through.

use std::ffi::OsString;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::*;
use crate::runtime::proc::wait_gone;

fn script(text: &str) -> Run {
    Run {
        program: PathBuf::from("/bin/sh"),
        argv: vec![OsString::from("-c"), OsString::from(text)],
        cwd: std::env::temp_dir(),
        env: vec![(OsString::from("PATH"), OsString::from("/usr/bin:/bin"))],
        timeout: Duration::from_secs(30),
    }
}

async fn run(text: &str) -> Done {
    spawn_core(script(text)).await.expect("the shell starts")
}

#[tokio::test]
async fn stdout_and_stderr_share_one_pipe_and_keep_their_order() {
    let done = run("echo one; echo two >&2; echo three; echo four >&2").await;
    assert_eq!(done.capture.text(), "one\ntwo\nthree\nfour\n");
}

#[tokio::test]
async fn stdin_is_dev_null() {
    let done = run("if read line; then echo got; else echo eof; fi").await;
    assert_eq!(done.capture.text(), "eof\n");
}

#[tokio::test]
async fn the_child_leads_its_own_process_group() {
    let done = run("echo $$; ps -o pgid= -p $$").await;
    let text = done.capture.text();
    let mut lines = text.lines().map(str::trim);
    let (pid, pgid) = (lines.next().unwrap(), lines.next().unwrap());
    assert_eq!(pid, pgid);
    // SAFETY: getpgrp has no preconditions and cannot fail.
    assert_ne!(pgid, unsafe { libc::getpgrp() }.to_string());
}

#[tokio::test]
async fn the_environment_is_exactly_what_was_given() {
    let mut run = script("/usr/bin/env");
    run.env
        .push((OsString::from("ONLY"), OsString::from("this")));
    let done = spawn_core(run).await.unwrap();
    let mut seen: Vec<String> = done.capture.text().lines().map(str::to_owned).collect();
    seen.retain(|line| {
        !line.starts_with("PWD=") && !line.starts_with("_=") && !line.starts_with("SHLVL=")
    });
    seen.sort();
    assert_eq!(seen, ["ONLY=this", "PATH=/usr/bin:/bin"]);
}

#[tokio::test]
async fn it_runs_in_the_given_folder() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = script("pwd -P");
    run.cwd = dir.path().canonicalize().unwrap();
    let done = spawn_core(run.clone()).await.unwrap();
    assert_eq!(done.capture.text().trim(), run.cwd.to_str().unwrap());
}

#[tokio::test]
async fn an_exit_code_and_a_signal_are_told_apart() {
    let done = run("exit 101").await;
    assert_eq!((done.ended.exit, done.ended.signal), (Some(101), None));
    assert!(!done.ended.timed_out);
    let done = run("kill -9 $$").await;
    assert_eq!((done.ended.exit, done.ended.signal), (None, Some(9)));
}

#[tokio::test]
async fn a_program_that_does_not_exist_is_an_error() {
    let mut run = script("true");
    run.program = PathBuf::from("/nonexistent/lbx-program");
    assert!(spawn_core(run).await.is_err());
}

fn first_pid(done: &Done) -> libc::pid_t {
    done.capture
        .text()
        .lines()
        .next()
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test]
async fn a_timeout_kills_the_group_with_its_grandchild_and_says_so() {
    let mut run = script("sleep 300 & echo $!; wait");
    // Long enough for a starved runner to start the shell and print its pid.
    run.timeout = Duration::from_millis(1500);
    let done = spawn_core(run).await.unwrap();
    assert!(done.ended.timed_out);
    assert_eq!((done.ended.exit, done.ended.signal), (None, Some(9)));
    assert!(done.duration < Duration::from_secs(10));
    // What it printed before the deadline is kept.
    assert!(wait_gone(first_pid(&done)).await, "the grandchild lives");
}

#[tokio::test]
async fn a_run_that_ends_in_time_is_not_a_timeout() {
    let mut run = script("echo fast");
    run.timeout = Duration::from_secs(20);
    let done = spawn_core(run).await.unwrap();
    assert!(!done.ended.timed_out);
    assert_eq!(done.ended.exit, Some(0));
}

#[tokio::test]
async fn a_leader_that_exits_takes_the_grandchildren_it_left_with_it() {
    let done = run("sleep 300 >/dev/null 2>&1 & echo $!; exit 0").await;
    assert_eq!(done.ended.exit, Some(0));
    assert!(!done.ended.timed_out);
    assert!(wait_gone(first_pid(&done)).await, "the grandchild lives");
}

#[tokio::test]
async fn dropping_the_future_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let pids = dir.path().join("pids");
    let text = format!(
        "sleep 300 & echo $! > '{p}.tmp'; echo $$ >> '{p}.tmp'; mv '{p}.tmp' '{p}'; wait",
        p = pids.display()
    );
    let ready = async {
        while !pids.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = spawn_core(script(&text)) => panic!("the script ends only when killed"),
        _ = ready => {}
    }
    // The future is gone now: both processes must follow it.
    let read = std::fs::read_to_string(&pids).unwrap();
    for pid in read.lines().map(|l| l.parse::<libc::pid_t>().unwrap()) {
        assert!(wait_gone(pid).await, "{pid} lives");
    }
}

#[tokio::test]
async fn what_the_leader_wrote_last_is_read_after_it_exits() {
    // Far over the 64 KiB of a pipe: the end is still in it when the leader goes.
    let done = run("head -c 300000 /dev/zero | tr '\\0' x").await;
    assert_eq!(done.capture.total(), 300_000);
    assert!(done.capture.truncated());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_grandchild_that_left_the_group_cannot_hold_the_run() {
    let started = std::time::Instant::now();
    // The leader waits until the escapee has really left its group.
    let done = run("setsid sleep 300 & p=$!; echo $p; \
         while [ \"$(ps -o pgid= -p $p | tr -d ' ')\" = \"$$\" ]; do sleep 0.05; done; echo out")
    .await;
    let pid = first_pid(&done);
    // Reached the end although the pipe never closed: the drain is bounded.
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(done.capture.text().ends_with("out\n"));
    // A documented limit: it survives. Clean it up.
    assert!(
        !crate::runtime::proc::stopped(pid),
        "setsid left the group, the kill cannot reach it"
    );
    // SAFETY: a signal to the sleep this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

#[tokio::test]
async fn the_drain_reads_what_is_left_and_stops_at_its_bound_when_the_pipe_stays_open() {
    use std::io::Write;
    let (reader, mut writer) = std::io::pipe().unwrap();
    writer.write_all(b"left over").unwrap();
    let file = std::fs::File::from(std::os::fd::OwnedFd::from(reader));
    let mut pipe = Receiver::from_file(file).unwrap();
    let mut capture = Capture::new();
    let started = std::time::Instant::now();
    drain(&mut pipe, &mut capture, &mut [0u8; 64]).await;
    // The writer is still open: only the bound ended it, and not early.
    assert_eq!(capture.text(), "left over");
    assert!(started.elapsed() >= Duration::from_millis(400));
    assert!(started.elapsed() < Duration::from_secs(10));
    drop(writer);
}

// --- the jailed run: scrub, private folders, integrity, ring ---

use crate::core::ai::jail::{NetBind, Rlimits};
use crate::core::ai::tools::allow::Program;
use crate::runtime::tools::integrity::Kind;

/// A stand-in for `lazarobox __jail-exec`: it prints the options it was given
/// (one `arg:` line each), then runs the program after `--`.
const HELPER: &str = "#!/bin/sh\n\
    while [ \"$1\" != \"--\" ]; do echo \"arg:$1\"; shift; done\n\
    shift\n\
    exec \"$@\"\n";

struct Fixture {
    dir: tempfile::TempDir,
    helper: PathBuf,
    root: PathBuf,
    tmp_parent: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().canonicalize().unwrap();
    let helper = base.join("helper");
    crate::runtime::test_script::write_executable(&helper, HELPER);
    let root = base.join("project");
    std::fs::create_dir_all(root.join(".git/hooks")).unwrap();
    std::fs::write(root.join(".git/config"), "[core]\n").unwrap();
    Fixture {
        tmp_parent: base.join("tmp"),
        dir,
        helper,
        root,
    }
}

impl Fixture {
    fn job(&self, tool: Program, script: &str) -> Job {
        Job {
            helper: self.helper.clone(),
            spec: crate::core::ai::jail::JailSpec {
                rwx: vec![self.root.clone()],
                ..Default::default()
            },
            tool: Some(tool),
            program: PathBuf::from("/bin/sh"),
            argv: vec![OsString::from("-c"), OsString::from(script)],
            root: self.root.clone(),
            cwd: self.root.clone(),
            dir: held(&self.root),
            scratch: Scratch::unique(&self.tmp_parent, "run").unwrap(),
            timeout: Duration::from_secs(30),
            build_env: Vec::new(),
            unreported: Unreported::default(),
        }
    }
}

fn held(dir: &Path) -> Arc<OwnedFd> {
    Arc::new(std::fs::File::open(dir).unwrap().into())
}

// The lines are told while the command runs, the unfinished one too.
#[tokio::test]
async fn a_running_command_tells_its_lines_before_it_ends() {
    let fx = fixture();
    let script = "printf 'one\\ntw'; while [ ! -e go ]; do sleep 0.02; done; printf 'o\\n'";
    let (told, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let sink = move |lines: Vec<String>| told.send(lines).is_ok();
    let run = run_jailed_live(fx.job(Program::Cargo, script), &parent, Some(&sink));
    tokio::pin!(run);
    loop {
        tokio::select! {
            _ = &mut run => panic!("it waits for the file"),
            Some(lines) = heard.recv() => {
                // The stand-in for the jail helper prints lines first.
                if lines.ends_with(&["one".into(), "tw".into()]) {
                    break;
                }
            }
        }
    }
    std::fs::write(fx.root.join("go"), "").unwrap();
    let done = run.await.unwrap().done;
    assert!(done.capture.text().ends_with("one\ntwo\n"));
}

// A bar that redraws and a prompt, from a real program under a pipe.
#[tokio::test]
async fn a_running_command_tells_its_redraws_and_its_prompt() {
    let fx = fixture();
    let script = "printf '10%%\\r'; sleep 0.3; printf '99%%\\r'; \
                  while [ ! -e bar ]; do sleep 0.02; done; \
                  printf '\\n%s: ' Password; while [ ! -e go ]; do sleep 0.02; done; \
                  printf 'ok\\n'";
    let (told, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let sink = move |lines: Vec<String>| told.send(lines).is_ok();
    let run = run_jailed_live(fx.job(Program::Cargo, script), &parent, Some(&sink));
    tokio::pin!(run);
    let mut wanted = [(vec!["99%"], "bar"), (vec!["99%", "Password: "], "go")].into_iter();
    let mut next = wanted.next();
    let done = loop {
        tokio::select! {
            done = &mut run => break done.unwrap().done,
            Some(lines) = heard.recv() => {
                let ends = |want: &[&str]| {
                    let tail = lines.len().checked_sub(want.len());
                    tail.is_some_and(|from| lines[from..] == *want)
                };
                if let Some((_, file)) = next.as_ref().filter(|(want, _)| ends(want)) {
                    std::fs::write(fx.root.join(file), "").unwrap();
                    next = wanted.next();
                }
            }
        }
    };
    assert!(next.is_none());
    // The result glues the redraws.
    let text = done.capture.text();
    assert!(
        text.ends_with(&format!("10%99%\n{}: [REDACTED]\n", "Password")),
        "{text:?}"
    );
}

#[tokio::test]
async fn a_flood_is_told_a_few_times_a_second_and_kept_as_without_telling() {
    let fx = fixture();
    let script = "yes | head -n 3000000";
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = {
        let told = told.clone();
        move |lines: Vec<String>| {
            told.lock()
                .unwrap()
                .push((std::time::Instant::now(), lines));
            true
        }
    };
    let job = fx.job(Program::Cargo, script);
    let done = run_jailed_live(job, &parent, Some(&sink))
        .await
        .unwrap()
        .done;
    let quiet = run_jailed(fx.job(Program::Cargo, script), &parent)
        .await
        .unwrap()
        .done;
    assert_eq!(done.capture.total(), quiet.capture.total());
    let told = told.lock().unwrap();
    let most = done.duration.as_millis() / LIVE_EVERY.as_millis() + 2;
    assert!(
        told.len() as u128 <= most,
        "{} in {:?}",
        told.len(),
        done.duration
    );
    assert!(
        told.iter()
            .all(|(_, lines)| lines.len() <= crate::core::ai::tools::live::LINES)
    );
}

// The path of the folder leads elsewhere by the time the program starts.
#[tokio::test]
async fn a_job_starts_in_the_folder_it_holds_whatever_its_path_leads_to() {
    let fx = fixture();
    let (sub, moved) = (fx.root.join("sub"), fx.root.join("moved"));
    std::fs::create_dir(&sub).unwrap();
    let mut job = fx.job(Program::Cargo, "pwd -P");
    (job.cwd, job.dir) = (sub.clone(), held(&sub));
    std::fs::rename(&sub, &moved).unwrap();
    std::fs::create_dir(&sub).unwrap();
    let done = run_jailed(job, &parent).await.unwrap().done;
    assert_eq!(lines(&done).last().map(String::as_str), moved.to_str());
}

/// The parent's environment: a secret, the session token, and the usual.
fn parent(name: &str) -> Option<OsString> {
    match name {
        "PATH" => Some("/usr/bin:/bin".into()),
        "HOME" => Some("/home/someone".into()),
        "SECRET_TOKEN" => Some("hunter2".into()),
        "LAZAROBOX_SESSION_TOKEN" => Some("abc123".into()),
        "AWS_SECRET_ACCESS_KEY" => Some("aws".into()),
        _ => None,
    }
}

fn lines(done: &Done) -> Vec<String> {
    done.capture.text().lines().map(str::to_owned).collect()
}

#[tokio::test]
async fn no_secret_of_the_parent_reaches_the_child() {
    let fx = fixture();
    let done = run_jailed(fx.job(Program::Cargo, "/usr/bin/env"), &parent)
        .await
        .unwrap()
        .done;
    let text = done.capture.text();
    for secret in [
        "SECRET_TOKEN",
        "LAZAROBOX_SESSION_TOKEN",
        "hunter2",
        "abc123",
        "AWS_",
    ] {
        assert!(!text.contains(secret), "{secret} leaked:\n{text}");
    }
    assert!(text.contains("PATH=/usr/bin:/bin"));
    assert!(text.contains("NO_COLOR=1"));
}

#[tokio::test]
async fn a_run_gets_the_job_variables_it_was_given() {
    let fx = fixture();
    let mut job = fx.job(Program::Cargo, "/usr/bin/env");
    job.build_env = vec![
        ("CARGO_BUILD_JOBS".into(), "3".into()),
        ("CMAKE_BUILD_PARALLEL_LEVEL".into(), "3".into()),
    ];
    let done = run_jailed(job, &parent).await.unwrap().done;
    let text = done.capture.text();
    assert!(text.contains("CARGO_BUILD_JOBS=3"), "{text}");
    assert!(text.contains("CMAKE_BUILD_PARALLEL_LEVEL=3"), "{text}");
}

#[tokio::test]
async fn the_private_tmpdir_is_the_childs_and_is_gone_after_the_run() {
    let fx = fixture();
    let job = fx.job(Program::Cargo, "echo $TMPDIR; touch $TMPDIR/left-behind");
    let tmp = job.scratch.path().to_path_buf();
    let done = run_jailed(job, &parent).await.unwrap().done;
    assert_eq!(lines(&done).last().unwrap(), tmp.to_str().unwrap());
    assert!(tmp.starts_with(&fx.tmp_parent));
    assert!(!tmp.exists(), "the private folder outlived the run");
    assert!(fx.tmp_parent.exists());
}

#[tokio::test]
async fn a_dropped_run_removes_its_private_folder_too() {
    let fx = fixture();
    let job = fx.job(Program::Cargo, "touch $TMPDIR/up; sleep 300 & wait");
    let tmp = job.scratch.path().to_path_buf();
    let up = tmp.join("up");
    let ready = async {
        while !up.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = run_jailed(job, &parent) => panic!("it ends only when killed"),
        _ = ready => {}
    }
    // Removed on a detached thread: it goes shortly after the drop.
    let mut gone = false;
    for _ in 0..500 {
        gone = !tmp.exists();
        if gone {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(gone, "the private folder outlived the dropped run");
}

// A value of its own makes `go` link again: `build` would write another
// binary each time and `test` would not reuse what it linked.
#[tokio::test]
async fn only_go_run_is_made_to_link_again() {
    let fx = fixture();
    let mut values = Vec::new();
    for verb in ["run", "run", "build", "test", "vet"] {
        // The stand-in program is `/bin/sh`: it runs the file of the verb.
        std::fs::write(fx.root.join(verb), "echo \"[$GO_EXTLINK_ENABLED]\"").unwrap();
        let mut job = fx.job(Program::Go, "");
        job.argv = vec![OsString::from(verb)];
        let done = run_jailed(job, &parent).await.unwrap().done;
        values.push(lines(&done).last().unwrap().clone());
    }
    assert_ne!(values[0], "[]");
    assert_ne!(values[0], values[1], "each run has its own");
    assert_eq!(values[2..], ["[]", "[]", "[]"]);
}

#[tokio::test]
async fn only_go_gets_an_executable_tmp_under_the_root_and_it_is_removed_after() {
    let fx = fixture();
    let go = fx.job(
        Program::Go,
        "echo $GOTMPDIR; test -d \"$GOTMPDIR\" && echo there",
    );
    let done = run_jailed(go, &parent).await.unwrap().done;
    let seen = lines(&done);
    let gotmp = PathBuf::from(&seen[seen.len() - 2]);
    assert!(gotmp.starts_with(&fx.root), "{gotmp:?}");
    assert_eq!(seen.last().unwrap(), "there");
    assert!(!gotmp.exists());
    assert_eq!(
        std::fs::read_dir(&fx.root).unwrap().count(),
        1,
        "only .git is left"
    );

    let cargo = fx.job(Program::Cargo, "echo \"[$GOTMPDIR]\"");
    let done = run_jailed(cargo, &parent).await.unwrap().done;
    assert_eq!(lines(&done).last().unwrap(), "[]");
}

// #1131: bun's package cache is the run's own and goes with it; whatever the
// parent holds, and no link from `node_modules` may point into it.
#[tokio::test]
async fn only_bun_gets_a_package_cache_inside_its_private_folder() {
    let fx = fixture();
    let script = "echo \"[$BUN_INSTALL_CACHE_DIR][$BUN_INSTALL_GLOBAL_STORE]\"";
    let parent = |name: &str| match name {
        "BUN_INSTALL_CACHE_DIR" => Some("/home/someone/.bun/install/cache".into()),
        "BUN_INSTALL_GLOBAL_STORE" => Some("1".into()),
        other => parent(other),
    };
    let bun = fx.job(Program::Bun, script);
    let tmp = bun.scratch.path().to_path_buf();
    let done = run_jailed(bun, &parent).await.unwrap().done;
    let expected = format!("[{}][0]", tmp.join("bun-cache").display());
    assert_eq!(lines(&done).last().unwrap(), &expected);
    assert!(!tmp.exists(), "the cache goes with the run");

    let cargo = fx.job(Program::Cargo, script);
    let done = run_jailed(cargo, &parent).await.unwrap().done;
    assert_eq!(lines(&done).last().unwrap(), "[][]");
}

#[tokio::test]
async fn the_helper_gets_the_toolchain_profile_and_then_the_program() {
    let fx = fixture();
    let done = run_jailed(fx.job(Program::Cargo, "true"), &parent)
        .await
        .unwrap()
        .done;
    let args = lines(&done);
    let root = fx.root.to_str().unwrap();
    assert_eq!(
        args,
        [
            "arg:__jail-exec".to_owned(),
            "arg:--arg0".to_owned(),
            "arg:cargo".to_owned(),
            "arg:--rwx".to_owned(),
            format!("arg:{root}"),
            "arg:--net-bind".to_owned(),
            "arg:open".to_owned(),
            "arg:--rlimits".to_owned(),
            "arg:toolchain".to_owned(),
        ]
    );
}

#[test]
fn the_toolchain_profile_is_set_on_the_spec_whatever_the_caller_left() {
    let fx = fixture();
    let job = fx.job(Program::Cargo, "true");
    assert_eq!(
        (job.spec.net_bind, job.spec.rlimits),
        (NetBind::Closed, Rlimits::None)
    );
    let spec = profile(job.spec);
    assert_eq!(
        (spec.net_bind, spec.rlimits),
        (NetBind::Open, Rlimits::Toolchain)
    );
}

#[tokio::test]
async fn a_long_output_is_cut_to_head_and_tail_through_the_whole_run() {
    let fx = fixture();
    let script = "head -c 204800 /dev/zero | tr '\\0' x; echo; echo the-end";
    let done = run_jailed(fx.job(Program::Cargo, script), &parent)
        .await
        .unwrap()
        .done;
    assert!(done.capture.truncated());
    assert!(done.capture.total() > 200_000);
    let text = done.capture.text();
    assert!(text.len() <= crate::core::ai::tools::label::OUTPUT_CAP);
    assert!(text.contains("bytes omitted"));
    // The helper's own lines are the head; the end of the run is the tail.
    assert!(text.starts_with("arg:__jail-exec\n"));
    assert!(text.ends_with("the-end\n"));
}

#[tokio::test]
async fn a_hook_written_by_the_run_is_reported_and_nothing_else_is() {
    let fx = fixture();
    let script = "echo '#!/bin/sh' > .git/hooks/pre-commit; echo x > src.txt";
    let ran = run_jailed(fx.job(Program::Cargo, script), &parent)
        .await
        .unwrap();
    let found: Vec<_> = ran
        .changes
        .iter()
        .map(|c| (c.path.to_string_lossy().into_owned(), c.kind))
        .collect();
    assert_eq!(found, [(".git/hooks/pre-commit".to_owned(), Kind::Added)]);
    let quiet = run_jailed(fx.job(Program::Cargo, "echo y > other.txt"), &parent)
        .await
        .unwrap();
    assert_eq!(quiet.changes, []);
}

#[tokio::test]
async fn a_failing_run_is_still_checked_and_a_timeout_too() {
    let fx = fixture();
    let ready = fx.root.join("ready");
    let mut job = fx.job(
        Program::Cargo,
        "echo '[core]' >> .git/config; touch ready; sleep 300 & echo $$; wait",
    );
    // Generous: the script's first lines run in milliseconds; the deadline is
    // what ends it. The marker tells a slow start from a missed check.
    job.timeout = Duration::from_secs(5);
    let ran = run_jailed(job, &parent).await.unwrap();
    assert!(ready.exists(), "the script never got to run");
    assert!(ran.done.ended.timed_out);
    assert_eq!(ran.changes.len(), 1);
    assert_eq!(ran.changes[0].kind, Kind::Changed);
    // The leader was reaped, not left a zombie.
    let leader: libc::pid_t = lines(&ran.done).last().unwrap().trim().parse().unwrap();
    assert_eq!(crate::runtime::proc::process_state(leader), None);
    let _ = &fx.dir;
}

/// Starts `job`, waits until the file `marker` exists and drops the run.
async fn dropped_after(job: Job, marker: &std::path::Path) {
    let ready = async {
        while !marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = run_jailed(job, &parent) => panic!("it ends only when killed"),
        _ = ready => {}
    }
}

/// What the sink holds once a detached drop-time snapshot has pushed it
/// (bounded: it never waits more than a few seconds).
async fn drained_within(unreported: &Unreported) -> Vec<Change> {
    for _ in 0..500 {
        let found = unreported.drain();
        if !found.is_empty() {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Vec::new()
}

#[test]
fn the_drop_does_not_wait_for_the_snapshot_and_the_sink_fills_after() {
    let fx = fixture();
    let unreported = Unreported::default();
    let before = integrity::snapshot(&fx.root);
    std::fs::write(fx.root.join(".git/hooks/pre-commit"), "x").unwrap();
    let guard = AfterOnDrop {
        root: fx.root.clone(),
        extra: Vec::new(),
        before: Some(before),
        unreported: unreported.clone(),
    };
    // Holding the sink's lock stalls the snapshot's push: a drop that does
    // the work itself would never return.
    let held = unreported.lock();
    let (done, wait) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(guard);
        let _ = done.send(());
    });
    assert!(
        wait.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the drop waited for the snapshot"
    );
    drop(held);
    let mut found = Vec::new();
    for _ in 0..500 {
        found = unreported.drain();
        if !found.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, Kind::Added);
}

#[tokio::test]
async fn a_dropped_run_still_takes_its_after_snapshot_and_hands_it_over() {
    let fx = fixture();
    let job = fx.job(
        Program::Cargo,
        "echo '#!/bin/sh' > .git/hooks/pre-commit; touch ready; sleep 300 & wait",
    );
    let unreported = job.unreported.clone();
    dropped_after(job, &fx.root.join("ready")).await;
    // The snapshot is taken off the runtime, so it lands shortly after.
    let found = drained_within(&unreported).await;
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, Kind::Added);
    assert_eq!(found[0].path, PathBuf::from(".git/hooks/pre-commit"));
    // Handed over once.
    assert_eq!(unreported.drain(), []);
}

#[tokio::test]
async fn a_run_that_finished_reports_in_ran_and_not_in_the_unreported_sink() {
    let fx = fixture();
    let job = fx.job(Program::Cargo, "echo x > .git/hooks/late");
    let unreported = job.unreported.clone();
    let ran = run_jailed(job, &parent).await.unwrap();
    assert_eq!(ran.changes.len(), 1);
    assert_eq!(unreported.drain(), []);
}

#[tokio::test]
async fn a_dropped_go_run_removes_its_gotmpdir_and_kills_the_group() {
    let fx = fixture();
    let job = fx.job(
        Program::Go,
        "echo \"$GOTMPDIR\" > \"$TMPDIR/info.tmp\"; touch \"$GOTMPDIR/built\"; \
         sleep 300 & echo $! >> \"$TMPDIR/info.tmp\"; echo $$ >> \"$TMPDIR/info.tmp\"; \
         mv \"$TMPDIR/info.tmp\" \"$TMPDIR/info\"; wait",
    );
    let info = job.scratch.path().join("info");
    dropped_after_reading(job, &info).await;
}

/// [`dropped_after`] for a Go run: reads what the script told, then checks it.
async fn dropped_after_reading(job: Job, info: &std::path::Path) {
    let told = std::cell::RefCell::new(String::new());
    let ready = async {
        while !info.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        *told.borrow_mut() = std::fs::read_to_string(info).unwrap();
    };
    tokio::select! {
        _ = run_jailed(job, &parent) => panic!("it ends only when killed"),
        _ = ready => {}
    }
    let told = told.into_inner();
    let mut lines = told.lines();
    let gotmp = PathBuf::from(lines.next().unwrap());
    // Removed off the runtime, so it goes shortly after the drop.
    let mut gone = false;
    for _ in 0..500 {
        gone = !gotmp.exists();
        if gone {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(gone, "the Go folder outlived the run");
    let pids: Vec<libc::pid_t> = lines.map(|l| l.parse().unwrap()).collect();
    for pid in &pids {
        assert!(wait_gone(*pid).await, "{pid} lives");
    }
    // The leader is a child of this process: it must be reaped, not a zombie.
    let leader = *pids.last().unwrap();
    for _ in 0..2000 {
        if crate::runtime::proc::process_state(leader).is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{leader} is still a zombie");
}

#[tokio::test]
async fn what_the_program_left_unremovable_is_listed_and_a_read_only_folder_is_not() {
    let fx = fixture();
    let script = "mkdir -p $TMPDIR/mod/deep; echo x > $TMPDIR/mod/deep/f; \
                  chmod 500 $TMPDIR/mod/deep $TMPDIR/mod";
    let job = fx.job(Program::Cargo, script);
    let tmp = job.scratch.path().to_path_buf();
    let ran = run_jailed(job, &parent).await.unwrap();
    assert_eq!(ran.leftovers, Vec::<PathBuf>::new());
    assert!(!tmp.exists());
}

#[tokio::test]
async fn the_final_reap_is_bounded_and_says_so() {
    // A process stuck where SIGKILL does not reach it: the wait never ends.
    let started = std::time::Instant::now();
    let stuck = std::future::pending::<io::Result<()>>();
    let err = bounded(stuck, Duration::from_millis(50)).await.unwrap_err();
    assert!(err.to_string().contains("did not end"), "{err}");
    assert!(started.elapsed() < Duration::from_secs(5));
    // A wait that ends in time is passed through, errors included.
    assert_eq!(bounded(async { Ok(7) }, REAP).await.unwrap(), 7);
    let failed = bounded(async { Err::<(), _>(io::Error::other("x")) }, REAP).await;
    assert_eq!(failed.unwrap_err().to_string(), "x");
}

// --- the helper's own channel for "the jail was not applied" ---

use crate::core::ai::jail::NOT_ENFORCED_MARKER;

/// A helper that cannot apply the rules: it says so on the status descriptor.
const REFUSING: &str = "#!/bin/sh\n\
    eval \"echo 'lazarobox-jail: jail not enforced: a rule failed' >&$LAZAROBOX_JAIL_STATUS_FD\"\n\
    exit 125\n";

fn with_helper(fx: &mut Fixture, text: &str) {
    std::fs::write(&fx.helper, text).unwrap();
}

#[tokio::test]
async fn a_helper_that_reports_on_the_status_channel_is_not_enforced() {
    let mut fx = fixture();
    with_helper(&mut fx, REFUSING);
    let ran = run_jailed(fx.job(Program::Cargo, "true"), &parent)
        .await
        .unwrap();
    let said = ran.not_enforced.expect("the helper reported");
    assert!(said.starts_with(NOT_ENFORCED_MARKER), "{said}");
    assert_eq!(ran.done.ended.exit, Some(125));
}

// A program can print the marker and exit 125 itself: that is its own output.
#[tokio::test]
async fn a_program_that_prints_the_marker_and_exits_125_is_not_believed() {
    let fx = fixture();
    let script = format!("echo '{NOT_ENFORCED_MARKER}: x'; exit 125");
    let ran = run_jailed(fx.job(Program::Cargo, &script), &parent)
        .await
        .unwrap();
    assert_eq!(ran.not_enforced, None);
    assert_eq!(ran.done.ended.exit, Some(125));
}

// A run that fails after it started (the group could not be owned, the reap
// timed out) hands its changes over before it returns the error: the caller
// drains the sink right away, and a detached drop-time snapshot would not be
// there yet.
#[tokio::test]
async fn a_run_that_failed_after_it_started_hands_its_changes_over_at_once() {
    let fx = fixture();
    let unreported = Unreported::default();
    let before = watched(&fx.root, &[]).await;
    std::fs::write(fx.root.join(".git/hooks/pre-commit"), "x").unwrap();
    let guard = AfterOnDrop::new(fx.root.clone(), Vec::new(), before, unreported.clone());
    after_failure(guard).await;
    let found = unreported.drain();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].kind, Kind::Added);
}

#[tokio::test]
async fn a_failed_run_that_changed_nothing_hands_nothing_over() {
    let fx = fixture();
    let unreported = Unreported::default();
    let before = watched(&fx.root, &[]).await;
    let guard = AfterOnDrop::new(fx.root.clone(), Vec::new(), before, unreported.clone());
    after_failure(guard).await;
    assert_eq!(unreported.drain(), []);
}

// Spec (github-tools, Fixed read): `spawn_capped` keeps stdout and stderr
// apart and bounds both, so a flood cannot fill memory and a JSON reply is
// never cut in the middle without being told so.

fn capped(text: &str, cap: usize) -> impl Future<Output = io::Result<Split>> {
    spawn_capped(script(text), cap)
}

#[tokio::test]
async fn capped_stdout_and_stderr_are_kept_apart() {
    let split = capped("echo out; echo err >&2; exit 3", 1024)
        .await
        .unwrap();
    assert_eq!(split.stdout, b"out\n");
    assert_eq!(split.stderr, b"err\n");
    assert_eq!(split.ended.exit, Some(3));
    assert!(!split.over && !split.ended.timed_out);
}

#[tokio::test]
async fn a_stdout_flood_stops_at_the_cap_and_kills_the_group() {
    let started = Instant::now();
    let split = capped(
        "sleep 300 & echo $! >&2; yes | head -c 400000000; wait",
        4096,
    )
    .await
    .unwrap();
    assert!(split.over);
    assert_eq!(split.stdout.len(), 4096);
    assert!(started.elapsed() < Duration::from_secs(10));
    let pid = String::from_utf8_lossy(&split.stderr)
        .trim()
        .parse()
        .unwrap();
    assert!(wait_gone(pid).await, "the grandchild lives");
}

// Regression: after the kill, the last bytes of stderr are still in its pipe
// even when stdout already went over its cap. `a_stdout_flood_...` read an
// empty stderr (a ParseIntError) whenever the live pump read stdout first.
#[tokio::test]
async fn the_final_drain_keeps_stderr_after_stdout_went_over() {
    use std::io::Write;
    let receiver = |fd: io::PipeReader| Receiver::from_file(File::from(OwnedFd::from(fd))).unwrap();
    let ((out_r, mut out_w), (err_r, mut err_w)) = (io::pipe().unwrap(), io::pipe().unwrap());
    err_w.write_all(b"diagnostic\n").unwrap();
    out_w.write_all(&[b'x'; 100]).unwrap();
    drop((out_w, err_w));
    let (mut out_pipe, mut err_pipe) = (receiver(out_r), receiver(err_r));
    let (mut out, mut err) = (Lane::new(16), Lane::new(STDERR_CAP));
    out.over = true;
    drain_lanes(&mut out, &mut out_pipe, &mut err, &mut err_pipe).await;
    assert_eq!(err.kept, b"diagnostic\n");
    assert_eq!(out.kept.len(), 16);
    assert!(!err.open && !out.open);
}

#[tokio::test]
async fn a_reply_exactly_at_the_cap_is_not_over() {
    let split = capped("head -c 4096 /dev/zero | tr '\\0' x", 4096)
        .await
        .unwrap();
    assert!(!split.over);
    assert_eq!(split.stdout.len(), 4096);
}

#[tokio::test]
async fn stderr_is_capped_at_8_kib_without_blocking_the_program() {
    let split = capped("head -c 300000 /dev/zero | tr '\\0' e >&2; echo done", 1024)
        .await
        .unwrap();
    assert_eq!(split.stderr.len(), STDERR_CAP);
    assert_eq!(split.stdout, b"done\n");
    assert!(!split.over);
}

#[tokio::test]
async fn a_hang_is_killed_at_the_bound_with_no_survivor() {
    let mut run = script("sleep 300 & echo $! >&2; wait");
    // Long enough for a starved runner to start the shell and print its pid.
    run.timeout = Duration::from_millis(1500);
    let split = spawn_capped(run, 1024).await.unwrap();
    assert!(split.ended.timed_out);
    let pid = String::from_utf8_lossy(&split.stderr)
        .trim()
        .parse()
        .unwrap();
    assert!(wait_gone(pid).await, "the grandchild lives");
}

#[tokio::test]
async fn dropping_a_capped_run_kills_the_group() {
    let dir = tempfile::tempdir().unwrap();
    let pids = dir.path().join("pids");
    let text = format!(
        "sleep 300 & echo $! > '{p}.tmp'; mv '{p}.tmp' '{p}'; wait",
        p = pids.display()
    );
    let ready = async {
        while !pids.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::select! {
        _ = capped(&text, 1024) => panic!("the script ends only when killed"),
        _ = ready => {}
    }
    let pid: libc::pid_t = std::fs::read_to_string(&pids)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_gone(pid).await, "{pid} lives");
}

// --- spawn_net (remote git, #973): the one unjailed step ---

const FSIZE: u64 = 1024 * 1024;

async fn net(text: &str) -> Done {
    spawn_net(script(text), FSIZE, None)
        .await
        .expect("the shell starts")
}

#[tokio::test]
async fn spawn_net_new_session_group_kill() {
    // The macOS ps has no `sid` keyword: there only the group is read (the
    // session is covered by `a13_setsid_dev_tty_enxio`).
    #[cfg(target_os = "linux")]
    const IDS: &str = "-o sid= -o pgid=";
    #[cfg(not(target_os = "linux"))]
    const IDS: &str = "-o pgid=";
    let done = net(&format!(
        "echo $$; ps {IDS} -p $$; sleep 300 >/dev/null 2>&1 & echo $!; exit 0"
    ))
    .await;
    let text = done.capture.text();
    let mut lines = text.lines().map(str::trim);
    let (pid, ids, grandchild) = (
        lines.next().unwrap(),
        lines.next().unwrap(),
        lines.next().unwrap(),
    );
    let want = if cfg!(target_os = "linux") {
        vec![pid, pid]
    } else {
        vec![pid]
    };
    assert_eq!(ids.split_whitespace().collect::<Vec<_>>(), want, "{text}");
    // SAFETY: getsid has no preconditions; 0 asks about this process.
    assert_ne!(pid, unsafe { libc::getsid(0) }.to_string());
    assert!(
        wait_gone(grandchild.parse().unwrap()).await,
        "the grandchild lives"
    );
    let mut timed = script("sleep 300 & echo $!; wait");
    timed.timeout = Duration::from_millis(1500);
    let done = spawn_net(timed, FSIZE, None).await.unwrap();
    assert!(done.ended.timed_out);
    assert!(
        wait_gone(first_pid(&done)).await,
        "the grandchild of a timeout lives"
    );
}

#[tokio::test]
async fn spawn_net_fsize_limit() {
    let dir = tempfile::tempdir().unwrap();
    let mut run = script("dd if=/dev/zero of=big bs=1k count=4096 2>/dev/null; echo rc=$?");
    run.cwd = dir.path().canonicalize().unwrap();
    let done = spawn_net(run.clone(), 64 * 1024, None).await.unwrap();
    // SIGXFSZ is ignored, so the write fails with EFBIG and `dd` says so
    // (with stderr kept) and exits 1, instead of dying by the signal.
    let said = done.capture.text();
    assert_eq!(said.trim(), "rc=1", "{said}");
    assert_eq!(
        std::fs::metadata(run.cwd.join("big")).unwrap().len(),
        64 * 1024
    );
    let small = spawn_net(run, 64 * 1024 * 1024, None).await.unwrap();
    assert_eq!(small.capture.text().trim(), "rc=0");
}

// Only the capped step ignores SIGXFSZ, so that a git whose child writes too
// much can say why. Every other spawn keeps the default, which ends it.
#[tokio::test]
async fn only_spawn_net_ignores_the_file_size_signal() {
    let raise = "kill -s XFSZ $$; echo alive";
    let capped = spawn_net(script(raise), FSIZE, None).await.unwrap();
    assert_eq!(capped.capture.text(), "alive\n");
    let other = spawn_core(script(raise)).await.unwrap();
    assert_eq!(other.ended.signal, Some(libc::SIGXFSZ));
}

// S1i: a data limit bounds what a step can allocate (RLIMIT_DATA counts the
// heap and private writable mappings, not the packs git maps read-only). Linux
// only: macOS does not enforce RLIMIT_DATA, so nothing is promised there.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn spawn_net_data_limit_stops_a_step_that_allocates_past_it() {
    const MIB: u64 = 1024 * 1024;
    let eat = "perl -e 'my $x = \"a\" x 300000000; print \"ok\\n\"' 2>&1; echo rc=$?";
    let text = |done: Done| done.capture.text();
    let over = spawn_net(script(eat), FSIZE, Some(128 * MIB))
        .await
        .unwrap();
    let over = text(over);
    assert!(!over.contains("ok\n") && !over.contains("rc=0"), "{over}");
    for roomy in [Some(1024 * MIB), None] {
        let done = spawn_net(script(eat), FSIZE, roomy).await.unwrap();
        assert_eq!(text(done), "ok\nrc=0\n", "{roomy:?}");
    }
}

#[tokio::test]
async fn spawn_net_null_stdin() {
    let done = net("if read line; then echo got; else echo eof; fi").await;
    assert_eq!(done.capture.text(), "eof\n");
}

// A13: with no controlling terminal, ssh and git cannot open /dev/tty.
#[tokio::test]
async fn a13_setsid_dev_tty_enxio() {
    let probe = "( : </dev/tty ) 2>&1 && echo opened";
    let done = net(probe).await;
    // ENXIO reads "No such device or address" in glibc and "Device not
    // configured" in the macOS libc.
    let said = done.capture.text();
    assert!(
        said.contains("No such device or address") || said.contains("Device not configured"),
        "{said}"
    );
    // The control: where this test has a terminal, a plain run does open it.
    if std::fs::File::open("/dev/tty").is_ok() {
        assert!(run(probe).await.capture.text().contains("opened"));
    }
}

// --- S1g: the export stream (stdin bytes in, stdout to a sink with a cap) ---

/// Runs `text` with `stdin` and a cap, collecting what the sink was given.
async fn streamed(text: &str, stdin: &[u8], cap: u64) -> (Streamed, Vec<u8>) {
    let mut got = Vec::new();
    let done = spawn_streaming(script(text), stdin.to_vec(), cap, |chunk| {
        got.extend_from_slice(chunk);
        Ok(())
    })
    .await
    .expect("the shell starts");
    (done, got)
}

#[tokio::test]
async fn streaming_stdin_bytes_reach_the_program_and_stdout_reaches_the_sink() {
    let (done, got) = streamed("cat", b"one\n--not\ntwo\n", 1 << 20).await;
    assert_eq!(got, b"one\n--not\ntwo\n");
    assert_eq!(done.ended.exit, Some(0));
    assert!(!done.over);
    // A second input gives a second output: the bytes are the program's input.
    let (_, got) = streamed("cat", b"other", 1 << 20).await;
    assert_eq!(got, b"other");
    // Larger than a pipe buffer: the write must not block the read.
    let big = vec![b'x'; 300_000];
    let (done, got) = streamed("cat", &big, 1 << 20).await;
    assert_eq!(got.len(), big.len());
    assert!(!done.over);
}

#[tokio::test]
async fn streaming_keeps_stderr_apart_from_the_stream() {
    let (done, got) = streamed("echo pack; echo oops >&2; exit 3", b"", 1024).await;
    assert_eq!(got, b"pack\n");
    assert_eq!(done.stderr, b"oops\n");
    assert_eq!(done.ended.exit, Some(3));
}

#[tokio::test]
async fn streaming_stdout_over_the_cap_kills_the_group_and_stops_at_the_cap() {
    let pidfile = std::env::temp_dir().join(format!("lbx-stream-{}", std::process::id()));
    let text = format!(
        "sleep 60 & echo $! > {}; yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | head -c 5000000",
        pidfile.display()
    );
    let (done, got) = streamed(&text, b"", 4096).await;
    assert!(done.over, "{done:?}");
    assert_eq!(got.len(), 4096, "the sink gets exactly the cap, no more");
    let pid: libc::pid_t = std::fs::read_to_string(&pidfile)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(wait_gone(pid).await, "the group was not killed");
    std::fs::remove_file(&pidfile).unwrap();
    // Exactly at the cap is not over.
    let (done, got) = streamed("printf 12345678", b"", 8).await;
    assert!(!done.over);
    assert_eq!(got, b"12345678");
}

#[tokio::test]
async fn streaming_a_sink_that_fails_ends_the_run_with_its_error() {
    let mut run = script("echo data; sleep 60");
    run.timeout = Duration::from_secs(20);
    let failed = spawn_streaming(run, Vec::new(), 1024, |_| {
        Err(io::Error::other("disk full"))
    })
    .await;
    assert!(failed.is_err_and(|e| e.to_string().contains("disk full")));
}

#[cfg(target_os = "linux")]
fn contained(helper: &Path) -> Option<Uncontained> {
    containment(helper, &JailSpec::default(), &[], Path::new("/"))
}

// A helper script that says `$1` for the whole containment and `$2` for the
// bare one.
#[cfg(target_os = "linux")]
fn saying(fx: &Fixture, name: &str, command: &str, bare: &str) -> PathBuf {
    let say = |word: &str| {
        if word.is_empty() {
            "exit 0".to_owned()
        } else {
            format!("echo 'lazarobox-jail: jail not enforced: {word}' >&2; exit 125")
        }
    };
    let helper = fx.root.join(name);
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *'--contain trial'*) {} ;; *) {} ;; esac\n",
        say(bare),
        say(command)
    );
    crate::runtime::test_script::write_executable(&helper, &script);
    helper
}

// What the probe runs is the system's `true`: whatever it resolves to there,
// it is granted, so a system's layout is never taken for a refusal.
#[cfg(target_os = "linux")]
#[test]
fn the_containment_probe_grants_the_program_it_runs() {
    let fx = fixture();
    let seen = fx.root.join("probe-args");
    let helper = fx.root.join("records");
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", seen.display());
    crate::runtime::test_script::write_executable(&helper, &script);
    contained(&helper);
    let args = std::fs::read_to_string(&seen).unwrap();
    let program = std::fs::canonicalize("/bin/true").unwrap();
    let program = program.to_str().unwrap();
    assert!(args.contains(&format!("--rx\n{program}\n")), "{args}");
}

#[cfg(target_os = "linux")]
#[test]
fn the_containment_probe_tells_a_refusal_from_a_failure() {
    let fx = fixture();
    assert_eq!(contained(&fx.helper), None);
    let refused = |why: &str| Some(Uncontained::Refused(why.to_owned()));
    let failed = |why: &str| Some(Uncontained::Failed(why.to_owned()));
    for (name, command, bare, want) in [
        ("denied", "system: no userns", "", refused("no userns")),
        (
            "full",
            "busy: limit",
            "",
            failed(
                "a limit of this system was reached; if it keeps happening, run it in a pane (limit)",
            ),
        ),
        ("ours", "setup: a cover", "", failed("a cover")),
        ("both", "setup: proc", "setup: proc", failed("proc")),
        (
            "bare-denied",
            "setup: proc",
            "system: mount",
            refused("proc"),
        ),
        ("bare-full", "setup: proc", "busy: limit", failed("proc")),
        (
            "unworded",
            "no user namespace",
            "",
            failed("no user namespace"),
        ),
    ] {
        let helper = saying(&fx, name, command, bare);
        assert_eq!(contained(&helper), want, "{name}");
    }
    let says = |name: &str, script: &str| {
        let helper = fx.root.join(name);
        crate::runtime::test_script::write_executable(&helper, script);
        contained(&helper)
    };
    for (name, script) in [
        ("silent", "#!/bin/sh\nexit 1\n"),
        ("garbled", "#!/bin/sh\necho 'system: x' >&2\nexit 125\n"),
    ] {
        let said = says(name, script);
        assert!(
            matches!(said, Some(Uncontained::Failed(_))),
            "{name}: {said:?}"
        );
    }
    let missing = contained(&fx.root.join("missing"));
    assert!(matches!(missing, Some(Uncontained::Failed(_))));
}

// The helper is started in the command's folder, never in lazarobox's own,
// which the cover may take.
#[test]
fn the_probe_starts_in_the_command_s_folder_with_its_environment() {
    let fx = fixture();
    let echo = fx.root.join("echo-place");
    crate::runtime::test_script::write_executable(
        &echo,
        "#!/bin/sh\necho \"lazarobox-jail: jail not enforced: system: $PWD $MARK\" >&2\nexit 125\n",
    );
    let cwd = std::fs::canonicalize(&fx.root).unwrap();
    let env = [("MARK".into(), "here".into())];
    let said = containment(&echo, &JailSpec::default(), &env, &cwd);
    let want = format!("{} here", cwd.display());
    assert_eq!(said, Some(Uncontained::Refused(want)));
}

// The user's `~/.gitconfig` is not granted, and git dies on a config it cannot
// read: a test that makes its own repository would fail.
#[tokio::test]
async fn a_run_reads_no_global_git_config() {
    let fx = fixture();
    let job = fx.job(Program::Cargo, "echo \"global=$GIT_CONFIG_GLOBAL\"");
    let parent = |_: &str| None;
    let done = run_jailed(job, &parent).await.unwrap().done;
    let text = done.capture.text();
    assert!(text.ends_with("global=/dev/null\n"), "{text}");
}

#[test]
fn a_probe_that_hangs_ends_and_says_so() {
    let fx = fixture();
    let hanging = fx.root.join("hanging");
    std::fs::write(&hanging, "#!/bin/sh\nexec sleep 30\n").unwrap();
    let run = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    std::fs::set_permissions(&hanging, run).unwrap();
    let started = std::time::Instant::now();
    let spec = JailSpec::default();
    let why = containment_within(
        &hanging,
        &spec,
        &[],
        Path::new("/"),
        Duration::from_millis(300),
    );
    assert!(
        matches!(&why, Some(Uncontained::Failed(why)) if why.contains("took too long")),
        "{why:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn a_probe_that_was_only_slow_once_is_tried_again() {
    let fx = fixture();
    let once = fx.root.join("slow-once");
    let mark = fx.root.join("was-slow");
    let script = format!(
        "#!/bin/sh\nif [ ! -e '{m}' ]; then : > '{m}'; exec sleep 30; fi\nexit 0\n",
        m = mark.display()
    );
    crate::runtime::test_script::write_executable(&once, &script);
    let spec = JailSpec::default();
    let said = containment_within(
        &once,
        &spec,
        &[],
        Path::new("/"),
        Duration::from_millis(500),
    );
    assert_eq!(said, None);
}

#[tokio::test]
async fn hook_installers_are_told_to_stand_down_only_under_the_lock() {
    for locked in [true, false] {
        let fx = fixture();
        let script =
            "echo \"$HUSKY $SKIP_INSTALL_SIMPLE_GIT_HOOKS $CARGO_HUSKY_DONT_INSTALL_HOOKS\"";
        let mut job = fx.job(Program::Cargo, script);
        if locked {
            job.spec.locked = vec![fx.root.join("project")];
        }
        let done = run_jailed(job, &|_: &str| None).await.unwrap().done;
        let said = done.capture.text();
        let want = if locked { "0 1 1\n" } else { "  \n" };
        assert!(said.ends_with(want), "{said}");
    }
}

// Both folders lazarobox reserves are waited for against one clock.
#[tokio::test]
async fn a_run_waits_two_seconds_in_all_for_the_locks_others_keep() {
    use std::os::fd::AsRawFd;
    let fx = fixture();
    let kept = std::fs::File::open(&fx.root).unwrap();
    // SAFETY: the descriptor is open while `kept` lives.
    assert_eq!(unsafe { libc::flock(kept.as_raw_fd(), libc::LOCK_EX) }, 0);
    let mut job = fx.job(Program::Cargo, "true");
    job.spec.locked = vec![fx.root.join(".lzr"), fx.root.join(".git")];
    let started = std::time::Instant::now();
    let ran = run_jailed(job, &|_: &str| None).await.unwrap();
    let took = started.elapsed();
    assert!(ran.waited_out);
    assert!(took < Duration::from_millis(3500), "{took:?}");
}

// Without Landlock's abstract socket scope (ABI 6) the mount namespace cannot
// close them, and the prompt has to say so.
#[cfg(target_os = "linux")]
#[test]
fn a_system_without_the_abstract_scope_is_said() {
    let with = |abi| crate::core::ai::jail::support_from_abi(abi);
    let said = abstract_note(with(4)).unwrap();
    assert!(said.contains("abstract sockets"), "{said}");
    assert!(said.contains("type into your windows"), "{said}");
    assert_eq!(abstract_note(with(6)), None);
    assert_eq!(abstract_note(with(7)), None);
}
