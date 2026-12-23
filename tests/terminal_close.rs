//! Closing the host terminal ends lazarobox cleanly: once the terminal is gone
//! every write to stdout and stderr fails, and none of them may panic.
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
};

use pty_host::PtyHost;

const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";
const LEAVE_ALTERNATE_SCREEN: &str = "\x1b[?1049l";
const READY: &str = "LZRREADY";
const LEFT_RUNNING: &str = "still running from your panes";

/// Hides the cursor, so the UI has one to show again, and leaves a job in its
/// own process group, so quitting has one to report.
const PANE_SHELL: &str = r#"#!/bin/sh
# The login PATH probes pass arguments; the pane does not.
[ "$#" -gt 1 ] && exit 0
set -m
(trap '' HUP TERM; exec sleep 30) </dev/null >/dev/null 2>&1 &
echo $! > "$HOME/job.pid"
printf '\033[?25lLZRREADY'
exec sleep 30
"#;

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
        let shell = self.0.join("pane-shell");
        fs::write(&shell, PANE_SHELL).unwrap();
        fs::set_permissions(&shell, fs::Permissions::from_mode(0o700)).unwrap();
        let mut command = Command::new(env!("CARGO_BIN_EXE_lazarobox-shell"));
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
        let mut host = PtyHost::spawn(command);
        host.read_until("frame with a hidden cursor", |text| {
            text.split_once(READY)
                .is_some_and(|(_, after)| after.contains(HIDE_CURSOR))
        });
        host
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // The job the pane left behind is ours to stop.
        if let Some(pid) = fs::read_to_string(self.0.join("job.pid"))
            .ok()
            .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
        {
            // SAFETY: a signal to the job this test's own pane started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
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
    // 101 is a panic; the loop may end with an error (1) or cleanly (0).
    assert!(matches!(status.code(), Some(0 | 1)), "{status:?}");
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
