//! A host terminal for one child process: a pty it owns as its controlling
//! terminal, which the test can read and then close, as closing a terminal tab
//! does.

use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    process::{Child, Command, ExitStatus},
    sync::Mutex,
    time::{Duration, Instant},
};

/// Generous on purpose: CI includes slow runners.
pub const DEADLINE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(10);

/// No child may be forked while another pty's descriptors lack close-on-exec:
/// an inherited master would keep that terminal open.
static SPAWN: Mutex<()> = Mutex::new(());

pub struct PtyHost {
    master: Option<File>,
    pub child: Child,
    pub output: Vec<u8>,
}

impl PtyHost {
    /// Starts `command` with a new pty as stdin, stdout and stderr.
    pub fn spawn(mut command: Command) -> Self {
        let _lock = SPAWN.lock().unwrap_or_else(|lock| lock.into_inner());
        let (mut master, mut slave) = (-1, -1);
        let mut size = libc::winsize {
            ws_row: 30,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: the out pointers are valid; name and termios are optional.
        let opened = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &raw mut size,
            )
        };
        assert_eq!(opened, 0, "openpty: {}", std::io::Error::last_os_error());
        // SAFETY: both descriptors were just opened and are owned here.
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
            // SAFETY: plain fcntl on an open descriptor.
            unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
        }
        // SAFETY: as above. Non-blocking, so reading never outlives a bound.
        unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
        command
            .stdin(slave.try_clone().expect("clone slave"))
            .stdout(slave.try_clone().expect("clone slave"))
            .stderr(slave);
        // SAFETY: setsid and ioctl are async-signal-safe.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().expect("spawn on the pty");
        // `command` holds the slave ends until it goes.
        drop(command);
        Self {
            master: Some(master),
            child,
            output: Vec::new(),
        }
    }

    fn drain(&mut self) {
        let Some(master) = &mut self.master else {
            return;
        };
        let mut chunk = [0; 4096];
        while let Ok(read @ 1..) = master.read(&mut chunk) {
            self.output.extend_from_slice(&chunk[..read]);
        }
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.output).into_owned()
    }

    /// Reads until `done` accepts the output so far.
    pub fn read_until(&mut self, what: &str, done: impl Fn(&str) -> bool) {
        let start = Instant::now();
        loop {
            self.drain();
            let text = self.text();
            if done(&text) {
                return;
            }
            let exited = self.child.try_wait().expect("poll child");
            assert!(
                exited.is_none() && start.elapsed() < DEADLINE,
                "no {what} (child: {exited:?}); output: {text:?}"
            );
            std::thread::sleep(POLL);
        }
    }

    /// Types `bytes`, waiting while the child has not read enough: the input
    /// queue of a macOS terminal holds about 1 KiB.
    #[allow(dead_code, reason = "not every test binary types")]
    pub fn send(&mut self, mut bytes: &[u8]) {
        let start = Instant::now();
        while !bytes.is_empty() {
            let master = self.master.as_mut().expect("the terminal is open");
            match master.write(bytes) {
                Ok(written) => bytes = &bytes[written..],
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    assert!(start.elapsed() < DEADLINE, "the child reads no input");
                    self.drain();
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("type on the pty: {error}"),
            }
        }
    }

    /// Reads until nothing has arrived for `quiet`.
    #[allow(dead_code, reason = "not every test binary waits for quiet")]
    pub fn read_until_quiet(&mut self, quiet: Duration) {
        let start = Instant::now();
        let (mut seen, mut since) = (self.output.len(), Instant::now());
        while since.elapsed() < quiet {
            assert!(start.elapsed() < DEADLINE, "the output never went quiet");
            std::thread::sleep(POLL);
            self.drain();
            if self.output.len() != seen {
                (seen, since) = (self.output.len(), Instant::now());
            }
        }
    }

    /// Closes the terminal.
    pub fn close(&mut self) {
        self.master = None;
    }

    /// Waits for the child, still reading if the terminal is open.
    pub fn wait(&mut self) -> ExitStatus {
        let start = Instant::now();
        loop {
            self.drain();
            if let Some(status) = self.child.try_wait().expect("poll child") {
                self.drain();
                return status;
            }
            assert!(start.elapsed() < DEADLINE, "the child did not exit");
            std::thread::sleep(POLL);
        }
    }
}

impl Drop for PtyHost {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
