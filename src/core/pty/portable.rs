//! portable-pty adapter.
//!
//! The reader, the writer and a waiter each run on a detached `std::thread` (a
//! `spawn_blocking` task would hang the runtime's shutdown). The reader hands
//! events to a `PtySink`; the writer is fed by a `std::sync::mpsc` channel so a
//! stalled child can never block the caller.
//!
//! The waiter owns the `Child` and blocks on `wait()`, so `Exited` is reported
//! when the shell dies even if a background job still holds the PTY open and
//! the reader never sees EOF. `Exited` is sent at most once, by whichever of
//! the reader (EOF) or the waiter gets there first.

use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::Duration,
};

use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{Probe, PtyEvent, PtyHandle, PtySink, SpawnSpec};
use crate::core::{
    ai::tools::panes::{CMDLINE_CAP, Foreground, parse_cmdline},
    pane::PaneSize,
};

const READ_CHUNK: usize = 8 * 1024;
/// How long the waiter lets the reader drain the last output after the child
/// died, before reporting `Exited` anyway.
///
/// Best-effort: with a huge backlog and a slow consumer, trailing output can
/// still be dropped when quitting.
const DRAIN_GRACE: Duration = Duration::from_millis(100);
/// How long a shell gets to handle SIGHUP before its group is SIGKILLed.
const HUP_GRACE: Duration = Duration::from_millis(300);
/// Upper bound on waiting for the waiter to reap a SIGKILLed child.
const KILL_WAIT: Duration = Duration::from_secs(2);

/// The sink shared by the reader and the waiter, plus the once-only guard.
struct Events {
    sink: Mutex<PtySink>,
    exited: AtomicBool,
}

impl Events {
    fn send(&self, event: PtyEvent) -> bool {
        match self.sink.lock() {
            Ok(mut sink) => sink(event),
            Err(_) => false,
        }
    }

    /// Emits `Exited` unless it was already emitted.
    fn exited(&self) {
        if !self.exited.swap(true, Ordering::SeqCst) {
            self.send(PtyEvent::Exited);
        }
    }
}

/// The argv and folder of process group `pgid`, from `/proc`.
fn read_foreground(pgid: libc::pid_t) -> Option<Foreground> {
    use std::io::Read;
    let file = std::fs::File::open(format!("/proc/{pgid}/cmdline")).ok()?;
    let mut raw = Vec::new();
    file.take(CMDLINE_CAP as u64).read_to_end(&mut raw).ok()?;
    Some(Foreground {
        argv: parse_cmdline(&raw)?,
        cwd: std::fs::read_link(format!("/proc/{pgid}/cwd")).ok(),
    })
}

fn pty_size(size: PaneSize) -> PtySize {
    PtySize {
        rows: size.rows.max(1),
        cols: size.cols.max(1),
        pixel_width: 0,
        pixel_height: 0,
    }
}

struct PortableHandle {
    master: Box<dyn MasterPty + Send>,
    /// Signalled by the waiter right after `wait()` returns, i.e. once the
    /// child has been reaped. Deliberately not a join handle: the waiter may
    /// still be blocked delivering `Exited` to a sink nobody drains anymore.
    reaped: Receiver<()>,
    writer: Sender<Vec<u8>>,
    pid: Option<u32>,
    killed: bool,
    /// How long the shell gets to handle SIGHUP: `HUP_GRACE`, or longer in a
    /// test that must not depend on being scheduled within it.
    hup_grace: Duration,
}

impl PtyHandle for PortableHandle {
    fn write(&mut self, bytes: Vec<u8>) {
        // The writer thread only ends once the child is gone; nothing to do then.
        let _ = self.writer.send(bytes);
    }

    fn resize(&mut self, size: PaneSize) -> io::Result<()> {
        self.master.resize(pty_size(size)).map_err(io::Error::other)
    }

    fn pid(&self) -> Option<u32> {
        self.pid
    }

    fn shell_in_foreground(&self) -> Option<bool> {
        // tcgetpgrp on the master: the group the terminal's input goes to.
        let leader = self.master.process_group_leader()?;
        let shell = libc::pid_t::try_from(self.pid?).ok()?;
        Some(leader == shell)
    }

    fn echo_off(&self) -> Option<bool> {
        // tcgetattr on the master: the line discipline's flags are shared by
        // both ends, and a program that reads a password clears ECHO.
        let flags = self.master.get_termios()?.local_flags.bits();
        Some(flags & libc::ECHO == 0)
    }

    fn probe(&self) -> Probe {
        let pid = self.pid;
        let pgid = self.master.process_group_leader();
        Box::new(move || {
            let shell_cwd = pid.and_then(|pid| std::fs::read_link(format!("/proc/{pid}/cwd")).ok());
            (shell_cwd, pgid.and_then(read_foreground))
        })
    }

    fn kill(&mut self) {
        if self.killed {
            return;
        }
        self.killed = true;
        // Escalate: SIGHUP, then HUP_GRACE to react, then SIGKILL. SIGHUP (what
        // a closing terminal sends) is only worth sending while the shell is
        // still running: that is the only case where there is someone to ask
        // politely, so zsh or bash can save history and run their HUP/exit
        // traps.
        let running = matches!(self.reaped.try_recv(), Err(TryRecvError::Empty));
        if running {
            self.signal_group(libc::SIGHUP);
            if self.reaped.recv_timeout(self.hup_grace).is_ok() {
                // Shell gone; jobs it left behind can outlive it.
                self.signal_group(libc::SIGKILL);
                return;
            }
        }
        // Shell already gone, or it ignored SIGHUP: nothing is left to ask.
        // The group always gets SIGKILL to clean up jobs the shell left
        // behind, even after the reap: see `signal_group` for why that is safe.
        self.signal_group(libc::SIGKILL);
        if running {
            // The waiter reaps the child, so no zombie is left behind. SIGKILL
            // cannot be ignored, so this wait is short; it is bounded anyway.
            let _ = self.reaped.recv_timeout(KILL_WAIT);
        }
    }
}

impl PortableHandle {
    /// The child is a session leader (portable-pty calls `setsid`), so its pid
    /// is also its process group: background jobs started from the shell get
    /// the signal too instead of outliving the app.
    ///
    /// This is also safe on an already-reaped child: Linux does not reuse a
    /// pid while a process group with that id still has members, and with no
    /// members left the call just fails with ESRCH.
    fn signal_group(&self, signal: i32) {
        if let Some(pid) = self.pid.and_then(|pid| i32::try_from(pid).ok()) {
            // SAFETY: killpg only sends a signal; it touches no memory.
            unsafe {
                libc::killpg(pid, signal);
            }
        }
    }
}

impl Drop for PortableHandle {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Forwards everything `reader` produces to `sink` as `Output`. Returns `true`
/// when the stream ended (EOF or a real error) and `false` when the sink asked
/// to stop. A read interrupted by a signal is retried, not treated as the end.
fn pump<R: Read + ?Sized>(reader: &mut R, sink: &mut PtySink) -> bool {
    let mut buf = [0u8; READ_CHUNK];
    loop {
        match reader.read(&mut buf) {
            Ok(0) => return true,
            Ok(n) => {
                if !sink(PtyEvent::Output(buf[..n].to_vec())) {
                    return false;
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return true,
        }
    }
}

/// The `PWD` for a child that starts in `cwd`: the `inherited` one when it
/// names that folder (it may go through a symlink, which the prompt shows),
/// else `cwd`, else its real path. `None` when `cwd` cannot be resolved.
///
/// A shell trusts only an absolute `PWD` with no dots that names its folder.
/// Without one zsh finds its path by walking up to `/` with `chdir`, and
/// whoever reads its `/proc/<pid>/cwd` in that moment gets a folder above:
/// the task board and a new chat then opened there.
fn pwd_of(cwd: &Path, inherited: Option<&OsStr>) -> Option<PathBuf> {
    let real = cwd.canonicalize().ok()?;
    let names_it = |dir: &&Path| {
        // By bytes: `Path::components` would hide a `.`.
        let dots = (dir.as_os_str().as_bytes())
            .split(|&byte| byte == b'/')
            .any(|part| matches!(part, b"." | b".."));
        dir.is_absolute() && !dots && dir.canonicalize().is_ok_and(|dir| dir == real)
    };
    [inherited.map(Path::new), Some(cwd)]
        .into_iter()
        .flatten()
        .find(names_it)
        .map(Path::to_path_buf)
        .or(Some(real))
}

/// Starts the child described by `spec` on a new PTY. `sink` receives its
/// output and, once, `Exited` when the PTY closes.
pub fn spawn_portable(spec: &SpawnSpec, sink: PtySink) -> io::Result<Box<dyn PtyHandle>> {
    spawn_with_grace(spec, sink, HUP_GRACE)
}

/// [`spawn_portable`] with the SIGHUP grace of [`PtyHandle::kill`] given.
fn spawn_with_grace(
    spec: &SpawnSpec,
    sink: PtySink,
    hup_grace: Duration,
) -> io::Result<Box<dyn PtyHandle>> {
    let pair = native_pty_system()
        .openpty(pty_size(spec.size))
        .map_err(io::Error::other)?;

    let (program, args) = spec.launch();
    let mut cmd = CommandBuilder::new(&program);
    cmd.args(&args);
    cmd.cwd(&spec.cwd);
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    for (key, value) in &spec.env_os {
        cmd.env(key, value);
    }
    if let Some(pwd) = pwd_of(&spec.cwd, cmd.get_env("PWD")) {
        cmd.env("PWD", pwd);
    }
    let child = pair.slave.spawn_command(cmd).map_err(io::Error::other)?;
    // Keep no slave end open here, or the reader would never see EOF.
    drop(pair.slave);

    let mut reader = pair.master.try_clone_reader().map_err(io::Error::other)?;
    let mut writer = pair.master.take_writer().map_err(io::Error::other)?;

    let events = Arc::new(Events {
        sink: Mutex::new(sink),
        exited: AtomicBool::new(false),
    });

    // Dropped when the reader is done, which tells the waiter it may report.
    let (eof_tx, eof_rx) = mpsc::channel::<()>();
    let reader_events = Arc::clone(&events);
    let report_status = spec.report_status;
    thread::spawn(move || {
        let _eof = eof_tx;
        let events = Arc::clone(&reader_events);
        let mut sink: PtySink = Box::new(move |event| events.send(event));
        // A pane that reports the exit status leaves `Exited` to the waiter,
        // which sends the status first; the reader would win the race.
        if pump(&mut reader, &mut sink) && !report_status {
            reader_events.exited();
        }
    });

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        while let Ok(bytes) = rx.recv() {
            if writer
                .write_all(&bytes)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });

    let pid = child.process_id();
    let (reaped_tx, reaped) = mpsc::channel::<()>();
    thread::spawn(move || {
        let mut child = child;
        let status = child.wait();
        let _ = reaped_tx.send(());
        // Let the reader flush what the child wrote before it died.
        let _ = eof_rx.recv_timeout(DRAIN_GRACE);
        // After the output, before `Exited`: the app writes its final line
        // below what the child printed.
        if let (true, Ok(status)) = (report_status, status) {
            if let Some(signal) = status.signal() {
                let name = signal.chars().filter(|c| c.is_ascii_graphic() || *c == ' ');
                events.send(PtyEvent::Signal(name.collect()));
            }
            events.send(PtyEvent::Status(status.exit_code()));
        }
        events.exited();
    });

    Ok(Box::new(PortableHandle {
        master: pair.master,
        reaped,
        writer: tx,
        pid,
        killed: false,
        hup_grace,
    }))
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::{
        sync::mpsc::{self, Receiver, RecvTimeoutError},
        time::{Duration, Instant},
    };

    use super::*;
    use crate::core::{
        pane::PaneSize,
        pty::{PtyEvent, SpawnSpec},
    };
    use crate::runtime::proc::{stopped, wait_gone_blocking};

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn spawn(program: &str, size: PaneSize) -> (Box<dyn PtyHandle>, Receiver<PtyEvent>) {
        spawn_graced(program, size, HUP_GRACE)
    }

    fn spawn_graced(
        program: &str,
        size: PaneSize,
        hup_grace: Duration,
    ) -> (Box<dyn PtyHandle>, Receiver<PtyEvent>) {
        let (tx, rx) = mpsc::channel();
        let spec = SpawnSpec::new(Some(program), "/".into(), size);
        let sink: PtySink = Box::new(move |event| tx.send(event).is_ok());
        (spawn_with_grace(&spec, sink, hup_grace).expect("spawn"), rx)
    }

    /// Collects output until `needle` shows up or the timeout expires.
    fn wait_for(rx: &Receiver<PtyEvent>, needle: &str) -> String {
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = String::new();
        while Instant::now() < deadline && !seen.contains(needle) {
            if let Ok(PtyEvent::Output(bytes)) = rx.recv_timeout(Duration::from_millis(100)) {
                seen.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
        seen
    }

    fn size(rows: u16, cols: u16) -> PaneSize {
        PaneSize { rows, cols }
    }

    // Spec: echo round trip.
    #[test]
    fn echo_round_trip() {
        let (mut pty, rx) = spawn("/bin/cat", size(24, 80));
        pty.write(b"hello\n".to_vec());
        assert!(wait_for(&rx, "hello").contains("hello"));
    }

    // Spec (terminal-session): Bad cwd is not a failure. Characterization of
    // third-party behaviour (portable-pty falls back to the home directory when
    // the cwd is not a directory), so it passes on arrival. HOME is injected
    // through the spawn spec's env, so the test does not depend on the real one.
    #[test]
    fn a_missing_cwd_starts_the_shell_in_home() {
        let home = std::fs::canonicalize(std::env::temp_dir()).expect("temp dir");
        let mut spec = SpawnSpec::new(
            Some("/bin/sh"),
            "/lazarobox-no-such-dir".into(),
            size(24, 80),
        );
        spec.env.push(("HOME".into(), home.display().to_string()));
        let (tx, rx) = mpsc::channel();
        let sink: PtySink = Box::new(move |event| tx.send(event).is_ok());
        let mut pty = spawn_portable(&spec, sink).expect("a bad cwd is not a spawn failure");
        pty.write(b"echo CWD=$(pwd)\n".to_vec());
        // The echoed command line holds `$(pwd)`, never the expanded path.
        let expected = format!("CWD={}\r\n", home.display());
        assert!(wait_for(&rx, &expected).contains(&expected));
    }

    /// The `PWD` that a program started in `cwd` sees, with `inherited` as
    /// the value it would get without the adapter's own.
    fn pwd_seen(cwd: &Path, inherited: &str) -> String {
        let mut spec = SpawnSpec::new(Some("/usr/bin/env"), cwd.into(), size(24, 400));
        spec.env.push(("PWD".into(), inherited.into()));
        let (tx, rx) = mpsc::channel();
        let sink: PtySink = Box::new(move |event| tx.send(event).is_ok());
        let _pty = spawn_portable(&spec, sink).expect("spawn");
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = String::new();
        // Not until `Exited`: on a loaded machine it can come before the output.
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(PtyEvent::Output(bytes)) => seen.push_str(&String::from_utf8_lossy(&bytes)),
                Err(RecvTimeoutError::Disconnected) => break,
                _ => {}
            }
            let pwd = (seen.split_inclusive('\n'))
                .find_map(|line| line.strip_prefix("PWD=")?.strip_suffix('\n'));
            if let Some(pwd) = pwd {
                return pwd.trim_end_matches('\r').to_owned();
            }
        }
        panic!("no PWD in the child's environment: {seen:?}");
    }

    // zsh without a `PWD` that names its folder walks up to `/` with `chdir`
    // to work it out, and a cwd poll in that moment reads a folder above.
    #[test]
    fn the_child_gets_a_pwd_that_names_its_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let real = dir.path().canonicalize().expect("real path");
        let shown = real.display().to_string();
        assert_eq!(pwd_seen(&real, "/usr"), shown, "another folder's");
        assert_eq!(pwd_seen(&real, ""), shown, "an empty one");
        let dotted = format!("{shown}/.");
        assert_eq!(pwd_seen(&real, &dotted), shown, "zsh refuses dots");
    }

    #[test]
    fn a_pwd_through_a_symlink_to_the_same_folder_is_kept() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("real path");
        let (real, link) = (root.join("real"), root.join("link"));
        std::fs::create_dir(&real).expect("mkdir");
        std::os::unix::fs::symlink(&real, &link).expect("symlink");
        let link_text = link.display().to_string();
        assert_eq!(pwd_seen(&real, &link_text), link_text, "the inherited one");
        assert_eq!(pwd_seen(&link, "/usr"), link_text, "the one asked for");
    }

    #[test]
    fn a_start_folder_with_dots_gives_a_real_pwd() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("real path");
        std::fs::create_dir(root.join("sub")).expect("mkdir");
        let shown = root.display().to_string();
        assert_eq!(pwd_seen(&root.join("sub/.."), "/usr"), shown);
    }

    // Spec: resize propagates to the child.
    #[test]
    fn stty_size_reflects_a_resize() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.resize(size(30, 100)).unwrap();
        pty.write(b"stty size\n".to_vec());
        assert!(wait_for(&rx, "30 100").contains("30 100"));
    }

    /// Runs `/bin/sh -c script` with the exit status reported; returns the
    /// events seen until `Exited`.
    fn run_script(script: &str, report: bool) -> Vec<PtyEvent> {
        let (tx, rx) = mpsc::channel();
        let mut spec = SpawnSpec::new(Some("/bin/sh"), "/".into(), size(24, 80));
        spec.args = vec!["-c".into(), script.into()];
        spec.report_status = report;
        let sink: PtySink = Box::new(move |event| tx.send(event).is_ok());
        let _pty = spawn_portable(&spec, sink).expect("spawn");
        let deadline = Instant::now() + TIMEOUT;
        let mut events = Vec::new();
        while Instant::now() < deadline {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(PtyEvent::Exited) => {
                    events.push(PtyEvent::Exited);
                    break;
                }
                Ok(event) => events.push(event),
                Err(_) => {}
            }
        }
        events
    }

    // The program and its arguments run directly, with no shell parsing the
    // arguments of a pane that is not a shell.
    #[test]
    fn a_program_runs_with_its_arguments() {
        let events = run_script("echo ARGS-OK", false);
        let out: String = events
            .iter()
            .filter_map(|e| match e {
                PtyEvent::Output(b) => Some(String::from_utf8_lossy(b).into_owned()),
                _ => None,
            })
            .collect();
        assert!(out.contains("ARGS-OK"), "{out:?}");
    }

    #[test]
    fn the_exit_status_is_reported_before_exited_when_asked() {
        for (script, code) in [("exit 0", 0), ("exit 3", 3)] {
            let events = run_script(script, true);
            let n = events.len();
            assert_eq!(events[n - 1], PtyEvent::Exited, "{script}");
            assert_eq!(events[n - 2], PtyEvent::Status(code), "{script}");
        }
    }

    // A child killed by a signal says which one, before its status (the
    // library gives the status 1 then, which is not an exit code of its own).
    #[test]
    fn a_signal_is_reported_before_the_status() {
        let events = run_script("kill -TERM $$", true);
        let at = events.iter().position(|e| matches!(e, PtyEvent::Signal(_)));
        let status = events.iter().position(|e| matches!(e, PtyEvent::Status(_)));
        assert!(at.is_some() && at < status, "{events:?}");
        let exited = run_script("exit 1", true);
        assert!(!exited.iter().any(|e| matches!(e, PtyEvent::Signal(_))));
    }

    #[test]
    fn no_status_is_reported_unless_asked() {
        let events = run_script("exit 3", false);
        assert!(!events.iter().any(|e| matches!(e, PtyEvent::Status(_))));
    }

    // Spec (agent-tools, auto-type): the foreground check reads the real
    // process group of the PTY.
    #[test]
    fn a_shell_at_its_prompt_owns_the_foreground_and_a_child_does_not() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.write(b"echo READY\n".to_vec());
        wait_for(&rx, "READY");
        assert_eq!(pty.shell_in_foreground(), Some(true));
        pty.write(b"sleep 30\n".to_vec());
        let deadline = Instant::now() + TIMEOUT;
        while pty.shell_in_foreground() == Some(true) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(pty.shell_in_foreground(), Some(false));
    }

    // Password safety (design D7): echo off is the kernel's own signal.
    #[test]
    fn echo_off_follows_the_terminal_flag_of_the_real_pty() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        // The echoed command never holds the result, so waiting for the
        // result waits for the command to have run.
        pty.write(b"stty echo; echo $((40+1))\n".to_vec());
        wait_for(&rx, "41");
        assert_eq!(pty.echo_off(), Some(false));
        pty.write(b"stty -echo; echo $((40+2))\n".to_vec());
        wait_for(&rx, "42");
        assert_eq!(pty.echo_off(), Some(true));
        pty.write(b"stty echo; echo $((40+3))\n".to_vec());
        wait_for(&rx, "43");
        assert_eq!(pty.echo_off(), Some(false));
    }

    // list_panes: the argv of the foreground program is read from /proc.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_foreground_argv_is_the_running_program_with_its_arguments() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.write(b"echo READY\n".to_vec());
        wait_for(&rx, "READY");
        pty.write(b"sleep 31 32\n".to_vec());
        let want = vec!["sleep".to_owned(), "31".to_owned(), "32".to_owned()];
        let deadline = Instant::now() + TIMEOUT;
        while pty.probe()().1.map(|f| f.argv) != Some(want.clone()) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        let (shell_cwd, fg) = pty.probe()();
        let fg = fg.unwrap();
        assert!(shell_cwd.is_some());
        assert_eq!(fg.argv, want);
        assert!(fg.cwd.is_some());
    }

    // Spec: shell exits -> Exited event.
    #[test]
    fn exit_is_reported_as_exited() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.write(b"exit\n".to_vec());
        let deadline = Instant::now() + TIMEOUT;
        let exited = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(PtyEvent::Exited) => break true,
                Ok(_) => {}
                Err(_) if Instant::now() > deadline => break false,
                Err(_) => {}
            }
        };
        assert!(exited, "no Exited event");
    }

    /// Counts the `Exited` events: waits up to `bound` for the first one, then
    /// watches a short window for a duplicate. A slow runner delays the first
    /// event but cannot fail the wait, which ends as soon as it arrives.
    fn count_exited(rx: &Receiver<PtyEvent>, bound: Duration) -> usize {
        let deadline = Instant::now() + bound;
        let mut exited = 0;
        while exited == 0 && Instant::now() < deadline {
            if let Ok(PtyEvent::Exited) = rx.recv_timeout(Duration::from_millis(50)) {
                exited += 1;
            }
        }
        let settled = Instant::now() + Duration::from_secs(1);
        while Instant::now() < settled {
            if let Ok(PtyEvent::Exited) = rx.recv_timeout(Duration::from_millis(50)) {
                exited += 1;
            }
        }
        exited
    }

    // Spec: child exits -> app quits, even when a background job still holds
    // the PTY open (so the reader never sees EOF).
    #[test]
    fn exit_is_reported_while_a_background_job_holds_the_pty() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.write(b"sleep 20 &\nexit\n".to_vec());
        assert_eq!(count_exited(&rx, Duration::from_secs(15)), 1);
    }

    #[test]
    fn exited_is_emitted_exactly_once() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        pty.write(b"exit\n".to_vec());
        assert_eq!(count_exited(&rx, Duration::from_secs(15)), 1);
    }

    /// The pid in `job=<pid>` of the shell's output (the tty echo of the
    /// command line has `job=$!`, no digits). Only a whole line counts: the
    /// output can arrive in pieces, and `job=1` of `job=1234` is not pid 1.
    fn job_pid(seen: &str) -> Option<u32> {
        seen.split("job=")
            .filter_map(|rest| {
                let digits = &rest[..rest.find(|c: char| !c.is_ascii_digit())?];
                rest[digits.len()..]
                    .starts_with(['\r', '\n'])
                    .then_some(())?;
                digits.parse::<u32>().ok()
            })
            .next()
    }

    /// The parent pid of `pid`, from `/proc/<pid>/stat`.
    fn parent_of(pid: u32) -> Option<u32> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit(')')
            .next()?
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()
    }

    // The output can arrive in pieces: `job=1` of `job=1234` is not pid 1.
    #[test]
    fn job_pid_waits_for_the_end_of_the_line() {
        assert_eq!(job_pid("$ set +m; sleep 20 & echo job=$!\r\n"), None);
        assert_eq!(job_pid("echo job=$!\r\njob=1"), None);
        assert_eq!(job_pid("echo job=$!\r\njob=1234\r"), Some(1234));
        assert_eq!(job_pid("echo job=$!\r\njob=1234\r\n$ "), Some(1234));
    }

    // Spec: quit leaves no orphan, background jobs included.
    #[test]
    fn drop_kills_background_jobs() {
        let (mut pty, rx) = spawn("/bin/sh", size(24, 80));
        // Job control off: the job shares the shell's process group.
        pty.write(b"set +m; sleep 20 & echo job=$!\n".to_vec());
        // The tty echoes the command line too, so look for `job=` + digits.
        let deadline = Instant::now() + TIMEOUT;
        let mut seen = String::new();
        let job = loop {
            seen.push_str(&wait_for(&rx, "\n"));
            match job_pid(&seen) {
                Some(job) => break job,
                None if Instant::now() > deadline => panic!("no job pid in {seen:?}"),
                None => {}
            }
        };
        assert!(!stopped(job as libc::pid_t));
        assert_eq!(
            parent_of(job),
            pty.pid(),
            "job={job} is not the shell's child"
        );
        drop(pty);
        // The job is reparented once its shell is gone, so a zombie waiting
        // for init counts as gone.
        assert!(
            wait_gone_blocking(job as libc::pid_t),
            "background job survived the drop"
        );
    }

    /// Starts `/bin/sh`, installs `setup`, then spins so signals are handled
    /// promptly. Returns once the shell reported it is ready.
    fn spawn_spinning_shell(setup: &str) -> (Box<dyn PtyHandle>, Receiver<PtyEvent>) {
        spinning_shell(setup, HUP_GRACE)
    }

    fn spinning_shell(
        setup: &str,
        hup_grace: Duration,
    ) -> (Box<dyn PtyHandle>, Receiver<PtyEvent>) {
        let (mut pty, rx) = spawn_graced("/bin/sh", size(24, 80), hup_grace);
        // The split quotes keep the tty echo of the command line from matching.
        pty.write(format!("{setup}\necho rea\"\"dy; while :; do :; done\n").into_bytes());
        assert!(wait_for(&rx, "ready").contains("ready"), "shell not ready");
        (pty, rx)
    }

    // Quit must let the shell handle SIGHUP (save history, run traps) before
    // the group is force-killed. The grace is long here: a loaded runner may
    // not schedule the trap within `HUP_GRACE`, and kill() returns as soon as
    // the shell exits, so a passing run stays fast (#438).
    #[test]
    fn kill_lets_the_shell_handle_sighup() {
        let marker = std::env::temp_dir().join(format!("lazarobox-hup-{}", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let (mut pty, _rx) = spinning_shell(
            &format!("trap 'echo bye > {}; exit' HUP", marker.display()),
            Duration::from_secs(20),
        );
        pty.kill();
        let said = std::fs::read_to_string(&marker);
        let _ = std::fs::remove_file(&marker);
        assert_eq!(
            said.map(|s| s.trim().to_owned()).ok().as_deref(),
            Some("bye")
        );
    }

    // A shell that ignores SIGHUP is still killed, and kill() does not hang.
    #[test]
    fn kill_force_kills_a_shell_ignoring_sighup() {
        let (mut pty, _rx) = spawn_spinning_shell("trap '' HUP");
        let pid = pty.pid().expect("pid");
        let started = Instant::now();
        pty.kill();
        assert!(started.elapsed() < Duration::from_secs(15), "kill() hung");
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }

    // Spec: quit leaves no orphan.
    #[test]
    fn drop_leaves_no_orphan() {
        let (pty, _rx) = spawn("/bin/cat", size(24, 80));
        let pid = pty.pid().expect("pid");
        assert!(Path::new(&format!("/proc/{pid}")).exists());
        drop(pty);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }
}

#[cfg(test)]
mod pump_tests {
    use std::{cell::Cell, sync::mpsc};

    use super::*;

    /// Yields `Interrupted` once, then `data`, then EOF.
    struct Flaky {
        interrupted: Cell<bool>,
        data: Option<Vec<u8>>,
    }

    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if !self.interrupted.replace(true) {
                return Err(io::ErrorKind::Interrupted.into());
            }
            match self.data.take() {
                Some(data) => {
                    buf[..data.len()].copy_from_slice(&data);
                    Ok(data.len())
                }
                None => Ok(0),
            }
        }
    }

    // EINTR must not be mistaken for the end of the stream.
    #[test]
    fn interrupted_reads_are_retried() {
        let (tx, rx) = mpsc::channel();
        let mut sink: PtySink = Box::new(move |event| tx.send(event).is_ok());
        let mut reader = Flaky {
            interrupted: Cell::new(false),
            data: Some(b"hi".to_vec()),
        };
        assert!(pump(&mut reader, &mut sink));
        assert_eq!(rx.try_recv().unwrap(), PtyEvent::Output(b"hi".to_vec()));
    }

    #[test]
    fn a_real_read_error_ends_the_stream() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::Other.into())
            }
        }
        let mut sink: PtySink = Box::new(|_| true);
        assert!(pump(&mut Broken, &mut sink));
    }

    #[test]
    fn a_closed_sink_stops_the_pump() {
        let mut sink: PtySink = Box::new(|_| false);
        let mut reader = Flaky {
            interrupted: Cell::new(true),
            data: Some(b"x".to_vec()),
        };
        assert!(!pump(&mut reader, &mut sink));
    }
}
