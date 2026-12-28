//! Closing the host terminal ends lazarobox cleanly: once the terminal is gone
//! every write to stdout and stderr fails, and none of them may panic. It ends
//! too when no SIGHUP reaches it, which leaves only the descriptor to tell.
//!
//! The binary runs for real on a pty of its own, in an isolated home, with a
//! stand-in for the shell of its pane.

#![cfg(unix)]

#[path = "support/pty_host.rs"]
mod pty_host;

use std::{
    fs,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::Command,
    time::Duration,
};

use pty_host::PtyHost;

const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";
const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
const READY: &str = "LZRREADY";
const LEFT_RUNNING: &str = "still running from your panes";

/// Hides the cursor, so the UI has one to show again, and leaves a job in its
/// own process group, so quitting has one to report. Both outlive
/// [`pty_host::DEADLINE`]: a pane that ended would end lazarobox by itself.
const PANE_SHELL: &str = r#"#!/bin/sh
# The login PATH probes pass arguments; the pane does not.
[ "$#" -gt 1 ] && exit 0
set -m
(trap '' HUP TERM; exec sleep 120) </dev/null >/dev/null 2>&1 &
echo $! > "$HOME/job.pid"
printf '\033[?25lLZRREADY'
exec sleep 120
"#;

/// Runs lazarobox (`$0`) under a shell that ignores SIGHUP and stays the
/// session leader, so closing the terminal signals nothing to lazarobox. Its
/// stderr goes to a file, to show what it did after the terminal was gone.
const NO_SIGHUP: &str = r#"trap '' HUP
/bin/sh -c 'echo $$ > "$HOME/app.pid"; exec "$0" 2> "$HOME/stderr"' "$0"
exit $?"#;

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Self {
        // Not under /tmp: the app's jail refuses such roots.
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("terminal-close-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = dir.join(".config/lazarobox");
        fs::create_dir_all(&config).unwrap();
        fs::set_permissions(&config, fs::Permissions::from_mode(0o700)).unwrap();
        // No network calls from a test.
        fs::write(config.join("config.toml"), "[updates]\ncheck = false\n").unwrap();
        Self(dir)
    }

    fn start(&self) -> PtyHost {
        self.run(Command::new(env!("CARGO_BIN_EXE_lazarobox-shell")))
    }

    /// As [`Self::start`], through `script` (see [`NO_SIGHUP`]).
    fn start_without_sighup(&self, script: &str) -> PtyHost {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script, env!("CARGO_BIN_EXE_lazarobox-shell")]);
        self.run(command)
    }

    fn run(&self, command: Command) -> PtyHost {
        self.run_shell(command, PANE_SHELL)
    }

    fn run_shell(&self, command: Command, pane: &str) -> PtyHost {
        let mut host = self.spawn(command, pane);
        host.read_until("frame with a hidden cursor", |text| {
            text.split_once(READY)
                .is_some_and(|(_, after)| after.contains(HIDE_CURSOR))
        });
        host
    }

    /// Starts `command` in this home without waiting for a first frame.
    fn spawn(&self, mut command: Command, pane: &str) -> PtyHost {
        let shell = self.0.join("pane-shell");
        fs::write(&shell, pane).unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).unwrap();
        command
            .current_dir(&self.0)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("TERM", "xterm-256color")
            .env("SHELL", &shell)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join(".config"))
            .env("XDG_DATA_HOME", self.0.join(".local/share"))
            .env("XDG_STATE_HOME", self.0.join(".local/state"))
            .env("XDG_CACHE_HOME", self.0.join(".cache"));
        PtyHost::spawn(command)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // The job the pane left behind is ours to stop, and so is a lazarobox
        // that outlived the shell it ran under.
        for file in ["job.pid", "app.pid"] {
            if let Some(pid) = fs::read_to_string(self.0.join(file))
                .ok()
                .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
            {
                // SAFETY: a signal to a process this test started.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn closing_the_terminal_ends_without_a_panic_or_an_abort() {
    let home = Home::new("closed");
    let mut host = home.start();

    host.close();
    let status = host.wait();

    assert_eq!(status.signal(), None, "{status:?}");
    // 101 is a panic. A write that meets the closed terminal is no error (1).
    assert_eq!(status.code(), Some(0), "{status:?}");
}

#[test]
fn quitting_with_a_live_terminal_restores_it_and_names_the_jobs() {
    let home = Home::new("live");
    let mut host = home.start();
    let before = host.output.len();

    // SAFETY: a signal to the child this test started and has not reaped.
    unsafe { libc::kill(host.child.id() as libc::pid_t, libc::SIGTERM) };
    let status = host.wait();

    assert_eq!(status.code(), Some(0), "{status:?}: {:?}", host.text());
    let after = String::from_utf8_lossy(&host.output[before..]).into_owned();
    let report = after.find(LEFT_RUNNING).expect("the report of jobs left");
    for restored in [SHOW_CURSOR, LEAVE_ALTERNATE_SCREEN] {
        let at = after.find(restored).expect("the terminal is restored");
        assert!(
            at < report,
            "{restored:?} comes after the report: {after:?}"
        );
    }
}

/// The report of the jobs left is the last step of the quit work.
fn assert_quit_work_done(home: &Home) {
    let stderr = fs::read_to_string(home.0.join("stderr")).unwrap_or_default();
    assert!(stderr.contains(LEFT_RUNNING), "{stderr:?}");
}

/// Idle, it is the thread waiting for input that meets the dead terminal.
fn closing_idle_without_sighup(name: &str, script: &str) {
    let home = Home::new(name);
    let mut host = home.start_without_sighup(script);
    // A redraw still to come would end the loop by itself, and the input
    // thread would not be the one to notice. The first-run prefix check giving
    // up is one, so answer it: Ctrl+Space, then Esc.
    host.send(b"\0");
    host.read_until("the prefix mode", |text| text.contains("PREFIX"));
    host.send(b"\x1b");
    host.read_until_quiet(Duration::from_secs(2));

    host.close();
    let status = host.wait();

    // As with SIGHUP.
    assert_eq!(status.code(), Some(0), "{status:?}");
    assert_quit_work_done(&home);
}

#[test]
fn closing_the_terminal_without_sighup_runs_the_quit_work() {
    closing_idle_without_sighup("no-sighup", NO_SIGHUP);
}

/// With stdin redirected, the input is read from `/dev/tty`.
#[cfg(target_os = "linux")]
#[test]
fn closing_the_terminal_without_sighup_or_a_tty_on_stdin_runs_the_quit_work() {
    let script = NO_SIGHUP.replace("2> \"$HOME/stderr\"", "2> \"$HOME/stderr\" </dev/null");
    closing_idle_without_sighup("no-sighup-stdin", &script);
}

/// A pane that prints for as long as it lives.
fn printing_pane() -> String {
    let pane = PANE_SHELL.replace(
        "LZRREADY'\nexec sleep 120",
        "LZRREADY'\ni=0; while :; do i=$((i+1)); echo $i; sleep 0.01; done",
    );
    assert_ne!(pane, PANE_SHELL);
    pane
}

/// Output that keeps coming redraws after the close, so a write fails before
/// the hangup is noticed: that is the hangup too, not an error.
#[test]
fn closing_the_terminal_while_a_pane_prints_is_not_an_error() {
    let pane = printing_pane();
    for attempt in 0..5 {
        let home = Home::new(&format!("printing-{attempt}"));
        let mut command = Command::new("/bin/sh");
        command.args(["-c", NO_SIGHUP, env!("CARGO_BIN_EXE_lazarobox-shell")]);
        let mut host = home.run_shell(command, &pane);

        host.close();
        let status = host.wait();

        assert_eq!(status.code(), Some(0), "attempt {attempt}: {status:?}");
        assert_quit_work_done(&home);
    }
}

/// An error with the terminal still there is not the hangup: it stays one.
/// Here the output goes down a pipe whose reader leaves early.
#[test]
fn an_error_with_the_terminal_still_there_exits_1_and_says_why() {
    let home = Home::new("write-error");
    let mut command = Command::new("/bin/sh");
    let script =
        r#"{ "$0" 2> "$HOME/stderr"; echo $? > "$HOME/status"; } | head -c 20000 > /dev/null"#;
    command.args(["-c", script, env!("CARGO_BIN_EXE_lazarobox-shell")]);
    let mut host = home.spawn(command, &printing_pane());

    host.wait();

    let log = fs::read_to_string(home.0.join("stderr")).unwrap_or_default();
    let status = fs::read_to_string(home.0.join("status")).unwrap_or_default();
    assert_eq!(status.trim(), "1", "{log}");
    assert!(
        log.contains("Error:") && log.contains("Broken pipe"),
        "{log}"
    );
}

/// Input that arrives right before the close can leave the event loop itself,
/// not its input thread, to meet the dead terminal. Which one does is a race,
/// so it is run several times with the close at different moments.
#[test]
fn closing_the_terminal_during_input_without_sighup_runs_the_quit_work() {
    for attempt in 0..10 {
        let home = Home::new(&format!("busy-{attempt}"));
        let mut host = home.start_without_sighup(NO_SIGHUP);
        // Focus reports: input that changes nothing.
        host.send(&b"\x1b[I\x1b[O".repeat(600));
        std::thread::sleep(Duration::from_micros(400 * attempt));

        host.close();
        let status = host.wait();

        assert_eq!(status.code(), Some(0), "attempt {attempt}: {status:?}");
        assert_quit_work_done(&home);
    }
}
