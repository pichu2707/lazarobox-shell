//! The watcher as lazarobox starts it: `lazarobox-shell __watch`, in its own
//! session, stopping what was listed once its stdin ends.

use std::{
    io::Write,
    os::unix::process::{CommandExt, ExitStatusExt},
    process::{Child, Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};

use lazarobox_shell::runtime::{proc::start_time, watch::SUBCOMMAND};

#[test]
fn the_watcher_stops_the_listed_group_once_lazarobox_closes_its_stdin() {
    let mut group = Command::new("sleep");
    group.arg("30").process_group(0);
    // `nohup` (or `trap '' HUP`) leaves SIGHUP ignored, and an ignored signal
    // survives `exec`: the group would then outlive the HUP and end on the
    // TERM that follows. The test is about the HUP, so it starts from the
    // default disposition, whatever way the test run was started.
    // SAFETY: `signal` is async-signal-safe, so it is fine between fork and exec.
    unsafe {
        group.pre_exec(|| {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            Ok(())
        });
    }
    let mut group = Reaper(Some(group.spawn().unwrap()));
    let pgid = group.child().id() as libc::pid_t;
    let mut watcher = Reaper(Some(
        Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"))
            .arg(SUBCOMMAND)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap(),
    ));
    let line = format!("+ {pgid} {}\n", start_time(pgid).unwrap());
    let mut stdin = watcher.child().stdin.take().unwrap();
    stdin.write_all(line.as_bytes()).unwrap();
    // What the kernel does when lazarobox ends, whatever the way.
    drop(stdin);
    let status = wait_within(group.child(), WAIT, "the listed group was not stopped");
    assert_eq!(status.signal(), Some(libc::SIGHUP));
    let status = wait_within(watcher.child(), WAIT, "the watcher did not exit");
    assert!(status.success());
}

/// Longest any wait here takes: the watcher gives the group 3 s, and a loaded
/// runner needs room, but a hang must end the test, never the CI job.
const WAIT: Duration = Duration::from_secs(30);

/// Waits for `child` up to `limit`; past it the test fails with `what`.
fn wait_within(child: &mut Child, limit: Duration, what: &str) -> ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "{what} within {limit:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Kills (its whole group) and reaps the child when the test ends, even by a
/// failed assertion, so nothing is left running.
struct Reaper(Option<Child>);

impl Reaper {
    fn child(&mut self) -> &mut Child {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Reaper {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            // SAFETY: plain `kill` on a pid this test started and has not reaped.
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
