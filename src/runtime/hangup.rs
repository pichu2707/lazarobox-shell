//! Notices that the terminal on stdin hung up, with or without SIGHUP.
//!
//! crossterm 0.29 reads the terminal until `WouldBlock` or an event, and a
//! hung-up terminal gives neither, so whichever thread is reading it (its
//! input thread or the event loop itself) never returns. A thread of its own
//! therefore swaps stdin for an empty non-blocking pipe, which ends that loop
//! wherever it runs, and raises SIGHUP so the app quits as usual.
//!
//! The descriptor is looked at every [`PERIOD`] instead of being waited on:
//! a wait for input would spin while input is waiting to be read, and macOS
//! `poll` may not report a hangup to a wait that asks for no events.

use std::{
    io::{self, IsTerminal, PipeReader, PipeWriter},
    os::fd::{AsRawFd, IntoRawFd},
    thread,
    time::Duration,
};

const PERIOD: Duration = Duration::from_millis(100);

/// Starts watching. SIGHUP must have a handler by now.
pub(super) fn watch() -> io::Result<()> {
    // With stdin redirected, crossterm reads a `/dev/tty` descriptor of its
    // own, which cannot be swapped: put the terminal on stdin for it. Linux
    // only: macOS `poll` does not work on `/dev/tty`, so there a redirected
    // stdin is left as it is, and a hangup without SIGHUP is not noticed.
    #[cfg(target_os = "linux")]
    if !stdin_is_terminal()
        && let Ok(tty) = std::fs::File::options()
            .read(true)
            .write(true)
            .open("/dev/tty")
    {
        replace_stdin(&tty)?;
    }
    if !stdin_is_terminal() {
        return Ok(());
    }
    // Made now: at the hangup nothing may fail.
    let (empty, writer) = silent_pipe()?;
    thread::Builder::new()
        .name("hangup-watch".into())
        .spawn(move || {
            if !hung_up() {
                return;
            }
            // Never closed: without a writer the pipe would read as ended.
            let _ = writer.into_raw_fd();
            if replace_stdin(&empty).is_ok() {
                // SAFETY: raises a signal that has a handler.
                unsafe { libc::raise(libc::SIGHUP) };
            }
        })?;
    Ok(())
}

/// Whether stdout is a terminal. Asked at the start: once it hung up it no
/// longer says so.
pub(super) fn stdout_is_terminal() -> bool {
    io::stdout().is_terminal()
}

/// The loop's result, once the terminal may be gone: a write can meet the
/// closed terminal before the hangup is noticed, and that error is the hangup,
/// not a failure. With the terminal still there every error stays, and so it
/// does when stdout never was one (`on_terminal`): macOS reports a pipe with no
/// reader as hung up too.
pub(super) fn forgive(result: io::Result<()>, on_terminal: bool) -> io::Result<()> {
    forgive_on(libc::STDOUT_FILENO, result, on_terminal)
}

fn forgive_on(fd: libc::c_int, result: io::Result<()>, on_terminal: bool) -> io::Result<()> {
    match result {
        Err(_) if on_terminal && hung(fd).unwrap_or(false) => Ok(()),
        other => other,
    }
}

/// Whether the terminal on `fd` hung up; `None` when `fd` cannot be watched.
fn hung(fd: libc::c_int) -> Option<bool> {
    let mut watched = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid `pollfd` and a zero timeout.
    unsafe { libc::poll(&mut watched, 1, 0) };
    (watched.revents & libc::POLLNVAL == 0).then_some(watched.revents & libc::POLLHUP != 0)
}

fn stdin_is_terminal() -> bool {
    // SAFETY: a plain query of a descriptor number.
    unsafe { libc::isatty(libc::STDIN_FILENO) == 1 }
}

fn silent_pipe() -> io::Result<(PipeReader, PipeWriter)> {
    let (reader, writer) = io::pipe()?;
    // SAFETY: fcntl on a descriptor owned here; a new pipe has no other flags.
    if unsafe { libc::fcntl(reader.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((reader, writer))
}

fn replace_stdin(with: &impl AsRawFd) -> io::Result<()> {
    // SAFETY: stdin stays open, and nothing owns it as a Rust handle.
    if unsafe { libc::dup2(with.as_raw_fd(), libc::STDIN_FILENO) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Blocks until stdin hangs up (`true`) or cannot be watched (`false`).
fn hung_up() -> bool {
    loop {
        thread::sleep(PERIOD);
        match hung(libc::STDIN_FILENO) {
            Some(false) => {}
            found => return found.is_some(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::fd::{FromRawFd, OwnedFd},
        time::Instant,
    };

    fn pty() -> (OwnedFd, OwnedFd) {
        let (mut host, mut side) = (-1, -1);
        let none = std::ptr::null_mut();
        // SAFETY: both descriptors are valid out pointers; the rest is unset.
        let made = unsafe { libc::openpty(&mut host, &mut side, none, none.cast(), none.cast()) };
        assert_eq!(made, 0);
        for fd in [host, side] {
            // A child of another test must not keep the terminal open.
            // SAFETY: a flag on a descriptor just opened.
            assert_eq!(
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) },
                0
            );
        }
        // SAFETY: just opened, and owned by nobody else.
        unsafe { (OwnedFd::from_raw_fd(host), OwnedFd::from_raw_fd(side)) }
    }

    fn failed() -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    #[test]
    fn an_error_is_the_hangup_only_on_what_was_a_terminal() {
        let (host, side) = pty();
        let fd = side.as_raw_fd();
        assert!(forgive_on(fd, failed(), true).is_err(), "still there");
        drop(host);
        // A child that another test is starting holds a copy until it runs.
        let end = Instant::now() + Duration::from_secs(10);
        while !hung(fd).unwrap() && Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(forgive_on(fd, failed(), true).is_ok(), "hung up");
        assert!(forgive_on(fd, failed(), false).is_err(), "never a terminal");
        assert!(forgive_on(fd, Ok(()), false).is_ok());
    }
}
