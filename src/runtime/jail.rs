//! The OS side of the CLI jail: the startup probe and the `__jail-exec`
//! helper. The rules themselves are built by the pure `core::ai::jail`.
//!
//! The helper is a plain single-threaded process image (`main` dispatches it
//! before the tokio runtime exists), so building the ruleset may allocate
//! freely, unlike a `pre_exec` hook after `fork` in the multi-threaded app.

use std::ffi::OsString;

use std::path::{Path, PathBuf};

use crate::core::ai::jail::{
    JailSupport, NOT_ENFORCED_EXIT, NOT_ENFORCED_MARKER, STATUS_FD, STATUS_FD_VAR,
};

#[cfg(any(target_os = "macos", test))]
mod seatbelt;
#[cfg(target_os = "linux")]
mod sockets;
#[cfg(target_os = "macos")]
pub use seatbelt::Diag;

/// Exit status of a program the helper could not execute (shell convention).
const EXEC_FAILED: i32 = 127;

/// One raw `landlock_create_ruleset(NULL, 0, VERSION)` call: whether this
/// system can jail a CLI, and with which ABI.
pub fn probe() -> JailSupport {
    imp::probe()
}

/// The macOS probe on its own, without the [`SEATBELT_ENABLED`] gate: whether
/// `/usr/bin/sandbox-exec` confines a program. CI uses it to prove the
/// binary works on a runner before the jail is turned on.
///
/// [`SEATBELT_ENABLED`]: crate::core::ai::jail::SEATBELT_ENABLED
#[cfg(target_os = "macos")]
pub fn seatbelt_probe() -> Result<(), crate::core::ai::jail::SeatbeltFault> {
    seatbelt::probe()
}

/// [`seatbelt_probe`] and, on failure, which control failed and what
/// `sandbox-exec` said first. For test and CI output only.
#[cfg(target_os = "macos")]
pub fn seatbelt_probe_diagnosed() -> Result<(), (crate::core::ai::jail::SeatbeltFault, Diag)> {
    seatbelt::probe_diagnosed()
}

/// The canonicalizer `jail_spec_with` needs: the real target of a path, or
/// `None` when it does not exist (or loops). Reads no file content.
pub fn resolve(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok()
}

/// The lister `toolchain_spec_listed` needs: the files and folders in `path`,
/// links left out.
pub fn list(path: &Path) -> Option<Vec<(PathBuf, bool)>> {
    let mut out: Vec<(PathBuf, bool)> = std::fs::read_dir(path)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let kind = entry.file_type().ok()?;
            (!kind.is_symlink()).then(|| (entry.path(), kind.is_dir()))
        })
        .collect();
    out.sort();
    Some(out)
}

/// Runs the helper with the arguments that follow `__jail-exec`. On success
/// the process image is replaced and this never returns; it returns the exit
/// status only when the program did not run.
pub fn exec_main(args: &[OsString]) -> i32 {
    let status = take_status();
    match imp::exec(args) {
        Ok(never) => match never {},
        Err(Failure::NotEnforced(why)) => {
            eprintln!("{NOT_ENFORCED_MARKER}: {why}");
            report(status, &format!("{NOT_ENFORCED_MARKER}: {why}\n"));
            NOT_ENFORCED_EXIT
        }
        Err(Failure::Exec(program, error)) => {
            eprintln!("could not run {program}: {error}");
            EXEC_FAILED
        }
    }
}

/// The status descriptor a parent handed over, if it did: the one place the
/// helper can say "jail not enforced" that the program cannot forge, because
/// the descriptor is closed by the `exec` of the program. The variable is
/// removed so the program never sees it.
fn take_status() -> Option<libc::c_int> {
    let named = std::env::var_os(STATUS_FD_VAR)?;
    // SAFETY: the helper is single-threaded here, before any thread starts.
    unsafe { std::env::remove_var(STATUS_FD_VAR) };
    // Only the agreed number: an arbitrary one could name any descriptor.
    if named.to_str().and_then(|n| n.parse::<libc::c_int>().ok()) != Some(STATUS_FD) {
        return None;
    }
    // SAFETY: `fcntl` on a number is memory-safe; a bad one is an error.
    unsafe {
        let flags = libc::fcntl(STATUS_FD, libc::F_GETFD);
        if flags < 0 || libc::fcntl(STATUS_FD, libc::F_SETFD, flags | libc::FD_CLOEXEC) < 0 {
            return None;
        }
    }
    Some(STATUS_FD)
}

/// Writes `line` on the status descriptor, if there is one.
fn report(status: Option<libc::c_int>, line: &str) {
    let Some(fd) = status else {
        return;
    };
    // SAFETY: the buffer is valid for its length. A short or failed write
    // leaves the parent with no report, which it reads as "enforced": the
    // helper's exit status and stderr still say what happened.
    unsafe { libc::write(fd, line.as_ptr().cast(), line.len()) };
}

/// The system's words for "read-only file system" in `locale`, as a program
/// running in it prints them; `None` when the locale is not installed.
#[cfg(target_os = "linux")]
pub fn read_only_text(locale: &str) -> Option<String> {
    let name = std::ffi::CString::new(locale).ok()?;
    let mut said = [0 as libc::c_char; 128];
    // SAFETY: a NUL-terminated name and no base locale. `uselocale` changes
    // this thread's locale only, and the old one is back before the new one is
    // freed. `strerror_r` writes within the length given.
    unsafe {
        let loaded = libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut());
        if loaded.is_null() {
            return None;
        }
        let before = libc::uselocale(loaded);
        let done = libc::strerror_r(libc::EROFS, said.as_mut_ptr(), said.len());
        libc::uselocale(before);
        libc::freelocale(loaded);
        if done != 0 {
            return None;
        }
        Some(
            std::ffi::CStr::from_ptr(said.as_ptr())
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// Only the Linux jail mounts anything read-only.
#[cfg(not(target_os = "linux"))]
pub fn read_only_text(_: &str) -> Option<String> {
    None
}

/// Why the helper did not run the program.
#[derive(Debug)]
enum Failure {
    NotEnforced(String),
    /// The jail is in place but the program could not be executed. Only the
    /// Linux jail builds it: on macOS a failed exec of `sandbox-exec` means no
    /// jail, so it is a `NotEnforced`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Exec(String, std::io::Error),
}

#[cfg(target_os = "linux")]
mod imp {
    use std::convert::Infallible;
    use std::ffi::{CStr, CString, OsString};
    use std::fs;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    use landlock::{
        ABI, Access, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, NetPort, PathBeneath,
        PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, RulesetStatus, Scope,
    };

    use super::Failure;
    use crate::core::ai::jail::{BUSY_WORD, SETUP_WORD, SYSTEM_WORD};
    use crate::core::ai::jail::{
        JailArgs, JailSpec, Limit, MIN_ABI, NetBind, Os, RLIMIT_REASON, RWX_REASON, parse_args,
        support_from_abi,
    };
    use crate::core::ai::jail::{JailSupport, NET_RULES_ABI};

    /// `landlock_create_ruleset` has the same number on every architecture.
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const CREATE_RULESET_VERSION: libc::c_ulong = 1;
    /// The first ABI with `Scope` (abstract unix sockets and signals).
    const SCOPE_ABI: u32 = 6;
    pub fn probe() -> JailSupport {
        support_from_abi(kernel_abi())
    }

    /// 0 when the kernel has no Landlock (ENOSYS, EOPNOTSUPP) or it is off.
    fn kernel_abi() -> u32 {
        // SAFETY: with a null attribute, size 0 and the VERSION flag the call
        // only returns the ABI number; it reads and writes no memory.
        let abi = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<libc::c_void>(),
                0 as libc::size_t,
                CREATE_RULESET_VERSION,
            )
        };
        u32::try_from(abi).unwrap_or(0)
    }

    pub fn exec(args: &[OsString]) -> Result<Infallible, Failure> {
        let job = parse_args(args).map_err(|e| Failure::NotEnforced(e.0.to_owned()))?;
        let abi = kernel_abi();
        if let Some(min) = job.min_abi.filter(|min| abi < *min) {
            return Err(Failure::NotEnforced(format!(
                "ABI {abi} is below the required {min}"
            )));
        }
        if let JailSupport::Unavailable(off) = support_from_abi(abi) {
            return Err(Failure::NotEnforced(off.text()));
        }
        if job.spec.cache_from.len() != job.spec.cache_onto.len() {
            return Err(Failure::NotEnforced(
                "a cache mount lacks a side".to_owned(),
            ));
        }
        if !job.spec.cache_from.is_empty() && !job.spec.contain {
            return Err(Failure::NotEnforced(
                "a cache mount needs the command containment".to_owned(),
            ));
        }
        if !job.spec.locked.is_empty() && !job.spec.contain {
            return Err(Failure::NotEnforced(
                "a locked path needs the command containment".to_owned(),
            ));
        }
        check_rwx(&job.spec).map_err(|_| Failure::NotEnforced(RWX_REASON.to_owned()))?;
        set_limits(&job.spec).map_err(Failure::NotEnforced)?;
        let need = job.spec.min_landlock_abi();
        if abi < need {
            return Err(Failure::NotEnforced(format!(
                "the --net-bind ephemeral rule needs Landlock ABI {need} (Linux 6.7); \
                 this kernel has ABI {abi}"
            )));
        }
        let mut spec = job.spec.clone();
        if job.spec.contain {
            contain(&job.spec).map_err(Failure::NotEnforced)?;
            limit_processes().map_err(Failure::NotEnforced)?;
            spec.rw.extend(pnpm_locks().map_err(Failure::NotEnforced)?);
        } else if job.spec.private_proc {
            private_proc().map_err(Failure::NotEnforced)?;
        }
        enforce(&spec, abi).map_err(Failure::NotEnforced)?;
        if job.spec.contain {
            keep_to_itself().map_err(Failure::NotEnforced)?;
        }
        launch(&job)
    }

    /// The folder pnpm 11 and later keep their store locks in, made in the
    /// empty `/tmp` of a contained command and writable there. One that is
    /// there already is not this command's, so it gets no rule.
    fn pnpm_locks() -> Result<Option<PathBuf>, String> {
        if !fs::symlink_metadata("/tmp").is_ok_and(|meta| meta.is_dir()) {
            return Ok(None);
        }
        // SAFETY: `getuid` cannot fail and touches no memory.
        let uid = unsafe { libc::getuid() };
        let folder = PathBuf::from(format!("/tmp/pnpm-store-operation-locks-{uid}"));
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Ok(()) => Ok(Some(folder)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
            Err(e) => Err(format!("{}: {e}", folder.display())),
        }
    }

    /// Every descriptor above the standard three closes when the program
    /// starts: one left open by whoever started lazarobox could be a socket or
    /// a file the rules never granted.
    fn keep_to_itself() -> Result<(), String> {
        /// `CLOSE_RANGE_CLOEXEC`: mark them, so the helper's own stay usable.
        const MARK: libc::c_uint = 4;
        // SAFETY: plain numbers; the call only changes descriptor flags.
        let done = unsafe { libc::syscall(libc::SYS_close_range, 3, libc::c_uint::MAX, MARK) };
        if done != 0 {
            let error = std::io::Error::last_os_error();
            return Err(format!("close_range: {error}"));
        }
        Ok(())
    }

    /// Puts the rest of this process in its own PID namespace with a fresh
    /// `/proc`, so nothing it runs can see or read another process of the
    /// host. A failure here is a `NotEnforced`: no program starts.
    fn private_proc() -> Result<(), String> {
        let fail = |what: &str| format!("a private /proc could not be set up: {what}");
        // `subset=pid` (Linux 5.8) leaves out the host-wide files (`/proc/sys`,
        // `cmdline`, `modules`, `sysvipc`, `locks`, `cpuinfo`, `meminfo`,
        // `stat`): only the namespace's own processes remain.
        own_namespace(Some(c"subset=pid"), None).map_err(|e| fail(worded(&e).1))
    }

    /// The containment of a command: the namespaces of [`private_proc`] with a
    /// whole `/proc` of this namespace, because build tools read `cpuinfo` and
    /// `stat` there. What the program may read of it is still only what the
    /// rules grant.
    fn contain(spec: &JailSpec) -> Result<(), String> {
        own_namespace(None, Some(spec)).map_err(|what| {
            let (word, what) = worded(&what);
            format!("{word}{what}")
        })
    }

    /// The word a reason of the containment starts with, and the rest.
    fn worded(reason: &str) -> (&'static str, &str) {
        [SYSTEM_WORD, BUSY_WORD]
            .into_iter()
            .find_map(|word| Some((word, reason.strip_prefix(word)?)))
            .unwrap_or((SETUP_WORD, reason))
    }

    /// User, mount and PID namespaces with a new `/proc`, and a PID 1 that is
    /// this helper and never runs other code: it reaps, relays signals and
    /// ends as the program ends. It returns in the child of that PID 1, so the
    /// program is not an init and cannot take itself out of the namespace.
    /// When the program ends, or the helper is killed, the PID 1 ends and the
    /// kernel kills everything left in the namespace.
    fn own_namespace(data: Option<&CStr>, command: Option<&JailSpec>) -> Result<(), String> {
        // The program's wait status, told by the PID 1: it cannot end by a
        // signal itself, so its own exit cannot carry one.
        let [read, write] = pipe()?;
        // A signal to relay that arrives before the handler is there waits for
        // it, instead of ending the helper.
        let mask = hold_relayed();
        enter_namespaces(read, write, &mask)?;
        mount_proc(data).map_err(|e| denied("proc (a private one needs Linux 5.8)", &e))?;
        if command.is_some() {
            trial_mount()?;
        }
        if let Some(spec) = command.filter(|spec| !spec.trial) {
            // Before anything is covered, so each side is still where it was.
            // A cache the user does not have gets its mount point afterwards,
            // in the cover, so that nothing is made in the home itself.
            let failed = |path: &Path, e: String| format!("{}: {e}", path.display());
            let mut shown = spec.clone();
            let mut missing = Vec::new();
            for (own, cache) in spec.cache_from.iter().zip(&spec.cache_onto) {
                let held = held(own).map_err(|e| failed(cache, e))?;
                if fs::symlink_metadata(cache).is_ok() {
                    stand_in(&held.1, cache).map_err(|e| failed(cache, e))?;
                } else {
                    shown.rw.retain(|path| path != cache);
                    missing.push((held, cache));
                }
            }
            super::sockets::hide(&shown)?;
            for ((_own, source), cache) in missing {
                make_in_cover(spec, cache)
                    .and_then(|()| stand_in(&source, cache))
                    .map_err(|e| failed(cache, e))?;
            }
            let locked = &spec.locked;
            if !locked.is_empty() {
                let cwd = std::env::current_dir().map_err(|e| format!("working directory: {e}"))?;
                for folder in pinned(&spec.rwx, locked) {
                    pin(&folder).map_err(|e| format!("{e} ({})", folder.display()))?;
                }
                for path in locked {
                    lock(path).map_err(|e| format!("{e} ({})", path.display()))?;
                }
                // Entered again: a folder mounted on the way there is another one.
                std::env::set_current_dir(&cwd).map_err(|e| format!("{e} ({})", cwd.display()))?;
            }
        }
        // SAFETY: the process has one thread, so the child may go on freely.
        match unsafe { libc::fork() } {
            -1 => Err(denied("fork", &std::io::Error::last_os_error())),
            0 => {
                set_mask(&mask);
                Ok(())
            }
            program => relay_exit(program, Relay::Tell(write), &mask),
        }
    }

    fn pipe() -> Result<[libc::c_int; 2], String> {
        let mut ends = [0 as libc::c_int; 2];
        // SAFETY: `ends` has room for the two descriptors.
        if unsafe { libc::pipe2(ends.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(denied("pipe", &std::io::Error::last_os_error()));
        }
        Ok(ends)
    }

    /// User, mount and PID namespaces, then a fork: this returns in the PID 1
    /// of the new namespace, with `/` private. The parent never returns: it
    /// ends with the status read from `read`, else with the child's. The user
    /// namespace maps the user to itself (not to root), so the program that is
    /// exec'd later keeps no capability: a helper run as root is refused,
    /// since the identity map would keep its capabilities inside the
    /// namespace.
    fn enter_namespaces(
        read: libc::c_int,
        write: libc::c_int,
        mask: &libc::sigset_t,
    ) -> Result<(), String> {
        // SAFETY: plain syscalls; the helper is single-threaded here.
        let (uid, gid, real_uid) = unsafe { (libc::geteuid(), libc::getegid(), libc::getuid()) };
        if uid == 0 || real_uid == 0 {
            return Err(format!(
                "{SYSTEM_WORD}refused for root, whose capabilities would be kept"
            ));
        }
        // The parent's end stays open while it lives: the child sees the pipe
        // hang up when the parent is gone, which `PR_SET_PDEATHSIG` alone
        // cannot tell for a parent that died before the call.
        let ends = pipe()?;
        let flags = libc::CLONE_NEWUSER | libc::CLONE_NEWNS | libc::CLONE_NEWPID;
        // SAFETY: `unshare` takes only flags.
        if unsafe { libc::unshare(flags) } != 0 {
            return Err(denied(
                "no user namespace",
                &std::io::Error::last_os_error(),
            ));
        }
        for (file, text) in [
            ("/proc/self/setgroups", "deny".to_owned()),
            ("/proc/self/uid_map", format!("{uid} {uid} 1")),
            ("/proc/self/gid_map", format!("{gid} {gid} 1")),
        ] {
            fs::write(file, text).map_err(|e| denied(file, &e))?;
        }
        // SAFETY: the process has one thread, so the child may go on freely.
        match unsafe { libc::fork() } {
            -1 => Err(denied("fork", &std::io::Error::last_os_error())),
            0 => {
                // SAFETY: plain values and descriptors this process owns.
                unsafe {
                    libc::close(ends[1]);
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                }
                if parent_is_gone(ends[0]) {
                    // SAFETY: ends the child without running the parent's
                    // exit handlers.
                    unsafe { libc::_exit(super::EXEC_FAILED) };
                }
                // SAFETY: closes the descriptor this process owns.
                unsafe { libc::close(ends[0]) };
                private_root()
            }
            child => {
                // SAFETY: closes the descriptor this process owns.
                unsafe { libc::close(ends[0]) };
                // SAFETY: closes the descriptor this process owns.
                unsafe { libc::close(write) };
                relay_exit(child, Relay::Hear(read), mask)
            }
        }
    }

    /// Whether the other end of `fd` hung up: the parent that held it is gone.
    fn parent_is_gone(fd: libc::c_int) -> bool {
        let mut poll = libc::pollfd {
            fd,
            events: 0,
            revents: 0,
        };
        // SAFETY: one valid `pollfd` and a zero timeout.
        let got = unsafe { libc::poll(&mut poll, 1, 0) };
        got > 0 && poll.revents & libc::POLLHUP != 0
    }

    /// No mount made here reaches the host, and none of the host's arrives.
    fn private_root() -> Result<(), String> {
        mount(None, c"/", None, libc::MS_REC | libc::MS_PRIVATE, None)
            .map_err(|e| denied("mount", &e))
    }

    /// A step's error, with the word that says whose fault it is.
    fn denied(step: &str, error: &std::io::Error) -> String {
        let allowed = || {
            let most = fs::read_to_string("/proc/sys/user/max_user_namespaces");
            most.is_ok_and(|most| most.trim() != "0")
        };
        let word = denial_word(error.raw_os_error(), allowed);
        format!("{word}{step}: {error}")
    }

    /// The system refuses when it answers with a permission or a missing or
    /// unknown call. A full limit is its refusal only where it allows no
    /// namespace at all. Any other error is ours.
    pub(super) fn denial_word(code: Option<i32>, allowed: impl FnOnce() -> bool) -> &'static str {
        match code {
            Some(libc::EPERM | libc::EACCES | libc::ENOSYS | libc::EINVAL) => SYSTEM_WORD,
            Some(libc::ENOSPC | libc::EAGAIN) => {
                if allowed() {
                    BUSY_WORD
                } else {
                    SYSTEM_WORD
                }
            }
            _ => "",
        }
    }

    /// Mounts and takes off an empty folder: a system that lets the namespaces
    /// be made may still deny mounting in them (AppArmor does).
    fn trial_mount() -> Result<(), String> {
        let flags = libc::MS_NOSUID | libc::MS_NODEV;
        mount(Some(c"tmpfs"), c"/tmp", Some(c"tmpfs"), flags, None)
            .map_err(|e| denied("tmpfs", &e))?;
        // SAFETY: a NUL-terminated name and no flags.
        if unsafe { libc::umount2(c"/tmp".as_ptr(), 0) } != 0 {
            let error = std::io::Error::last_os_error();
            return Err(format!("unmounting the trial tmpfs: {error}"));
        }
        Ok(())
    }

    /// Mounts a new `/proc` of this PID namespace over the old one.
    fn mount_proc(data: Option<&CStr>) -> std::io::Result<()> {
        let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
        mount(Some(c"proc"), c"/proc", Some(c"proc"), flags, data)
    }

    /// The folders between a root and a locked path below it: each could be
    /// renamed and another put there, with what git outside would then run.
    fn pinned(roots: &[PathBuf], locked: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = locked
            .iter()
            .flat_map(|path| {
                path.ancestors().skip(1).filter(|folder| {
                    roots
                        .iter()
                        .any(|root| folder.starts_with(root) && *folder != root)
                        // What is in a read-only place cannot be renamed.
                        && !locked.iter().any(|done| folder.starts_with(done))
                })
            })
            .map(Path::to_path_buf)
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The descriptor and `/proc` name of `path`, checked to be the path
    /// itself: no link is followed, in it or at its end.
    fn held(path: &Path) -> Result<(fs::File, CString), String> {
        let io = |e: std::io::Error| e.to_string();
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
            .open(path)
            .map_err(io)?;
        let name = format!("/proc/self/fd/{}", file.as_raw_fd());
        // The kernel's name of what was opened: another one means a link was
        // on the way.
        if fs::read_link(&name).map_err(io)? != path {
            return Err("a link, or a path through one".to_owned());
        }
        if file.metadata().map_err(io)?.file_type().is_symlink() {
            return Err("a link".to_owned());
        }
        Ok((file, CString::new(name).map_err(|e| e.to_string())?))
    }

    /// Mounts the folder `own` where `cache` is, so that path leads to the
    /// project's own files. No link is followed on either side.
    fn stand_in(source: &CStr, cache: &Path) -> Result<(), String> {
        let (_cache, target) = held(cache)?;
        mount(Some(source), &target, None, libc::MS_BIND, None).map_err(|e| e.to_string())
    }

    /// Makes `folder` only where it lands on the empty home that covers the
    /// user's: on the same file system as that cover, not in a folder that was
    /// brought back.
    fn make_in_cover(spec: &JailSpec, folder: &Path) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let home = spec.home.as_deref().filter(|home| folder.starts_with(home));
        let home = home.ok_or("outside the home, so it cannot be made")?;
        let cover = fs::metadata(home).map_err(io)?.dev();
        let there = folder.ancestors().find(|a| fs::symlink_metadata(a).is_ok());
        let there = there.ok_or("no folder above it")?;
        if fs::symlink_metadata(there).map_err(io)?.dev() != cover {
            return Err("its folder is not the command's own, so it cannot be made".to_owned());
        }
        fs::create_dir_all(folder).map_err(io)
    }

    /// Mounts `path` over itself, as writable as it was: a mount point cannot
    /// be renamed or removed. What is mounted below it comes along.
    fn pin(path: &Path) -> Result<(), String> {
        let (_held, name) = held(path)?;
        let flags = libc::MS_BIND | libc::MS_REC;
        mount(Some(&name), &name, None, flags, None).map_err(|e| e.to_string())
    }

    /// Mounts `path` read-only over itself: its files cannot be written, and
    /// being a mount point it cannot be moved or removed either. No link is
    /// followed: the descriptor that is checked is the one that is mounted.
    fn lock(path: &Path) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let (_below, name) = held(path)?;
        mount(Some(&name), &name, None, libc::MS_BIND, None).map_err(io)?;
        // Opened again: the descriptor above still names what is underneath.
        let (_above, name) = held(path)?;
        // SAFETY: `statvfs` is plain data; the call fills it or fails.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a NUL-terminated name and a valid struct.
        if unsafe { libc::statvfs(name.as_ptr(), &mut stat) } != 0 {
            return Err(io(std::io::Error::last_os_error()));
        }
        let flags = libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY | kept_flags(stat.f_flag);
        mount(None, &name, None, flags, None).map_err(|e| format!("read-only remount: {e}"))
    }

    /// The mount flags the source already has, from its `statvfs` flags: an
    /// unprivileged remount may not drop them, and dropping one would weaken
    /// the mount.
    pub(super) fn kept_flags(has: libc::c_ulong) -> libc::c_ulong {
        [
            (libc::ST_NOSUID, libc::MS_NOSUID),
            (libc::ST_NODEV, libc::MS_NODEV),
            (libc::ST_NOEXEC, libc::MS_NOEXEC),
            (libc::ST_NOATIME, libc::MS_NOATIME),
            (libc::ST_NODIRATIME, libc::MS_NODIRATIME),
            (libc::ST_RELATIME, libc::MS_RELATIME),
        ]
        .into_iter()
        .filter(|(st, _)| has & st != 0)
        .fold(0, |all, (_, ms)| all | ms)
    }

    pub(super) fn cstring(path: &Path) -> Result<CString, String> {
        use std::os::unix::ffi::OsStrExt;
        CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())
    }

    pub(super) fn mount(
        source: Option<&CStr>,
        target: &CStr,
        kind: Option<&CStr>,
        flags: libc::c_ulong,
        data: Option<&CStr>,
    ) -> std::io::Result<()> {
        let text = |s: Option<&CStr>| s.map_or(std::ptr::null(), CStr::as_ptr);
        // SAFETY: every pointer is null or a NUL-terminated string that lives
        // for the call.
        let done = unsafe {
            libc::mount(
                text(source),
                target.as_ptr(),
                text(kind),
                flags,
                text(data).cast(),
            )
        };
        if done != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }

    /// The namespace's PID 1, for the signal handlers (0 until it exists).
    static CHILD: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);
    /// How long the program has to end on its own after a forwarded signal.
    const GRACE_SECONDS: libc::c_uint = 2;

    /// Passes a terminating signal on to the namespace's PID 1 and starts the
    /// grace period. A PID 1 with no handler of its own drops a signal that
    /// came from outside its namespace, which is why the period ends in a kill.
    extern "C" fn forward(sig: libc::c_int) {
        let child = CHILD.load(std::sync::atomic::Ordering::Relaxed);
        if child > 0 {
            // SAFETY: `kill` and `alarm` are async-signal-safe.
            unsafe {
                libc::kill(child, sig);
                libc::alarm(GRACE_SECONDS);
            }
        }
    }

    /// The grace period is over: the program did not end, so it is killed.
    extern "C" fn grace_over(_: libc::c_int) {
        let child = CHILD.load(std::sync::atomic::Ordering::Relaxed);
        if child > 0 {
            // SAFETY: `kill` is async-signal-safe.
            unsafe { libc::kill(child, libc::SIGKILL) };
        }
    }

    /// Where the status a waiting process ends with comes from, or goes.
    enum Relay {
        /// What the child wrote here, else the child's own.
        Hear(libc::c_int),
        /// A PID 1: the child's is written here for its parent to end with.
        Tell(libc::c_int),
    }

    /// Blocks the signals [`relay_exit`] forwards and returns the mask of
    /// before.
    fn hold_relayed() -> libc::sigset_t {
        // SAFETY: both sets are initialized before they are read, and these
        // calls cannot fail with these arguments.
        unsafe {
            let mut held: libc::sigset_t = std::mem::zeroed();
            let mut before: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut held);
            for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::sigaddset(&mut held, sig);
            }
            libc::sigprocmask(libc::SIG_BLOCK, &held, &mut before);
            before
        }
    }

    fn set_mask(mask: &libc::sigset_t) {
        // SAFETY: a set the kernel filled, in a process with one thread.
        unsafe { libc::sigprocmask(libc::SIG_SETMASK, mask, std::ptr::null_mut()) };
    }

    /// Waits for `child` and ends as it ended: its exit code, or the same
    /// signal (see [`Relay`]). Forwards SIGTERM, SIGINT and SIGHUP meanwhile,
    /// and reaps whatever else is left to it. Never returns.
    fn relay_exit(child: libc::pid_t, relay: Relay, mask: &libc::sigset_t) -> ! {
        CHILD.store(child, std::sync::atomic::Ordering::Relaxed);
        for (sig, handler) in [
            (libc::SIGTERM, forward as extern "C" fn(libc::c_int)),
            (libc::SIGINT, forward),
            (libc::SIGHUP, forward),
            (libc::SIGALRM, grace_over),
        ] {
            // SAFETY: the handlers only call async-signal-safe functions.
            unsafe { libc::signal(sig, handler as libc::sighandler_t) };
        }
        set_mask(mask);
        let mut status = 0;
        loop {
            // SAFETY: `status` is a valid int that outlives the call.
            let got = unsafe { libc::waitpid(-1, &mut status, 0) };
            if got == child {
                // Reaped: no signal may reach a pid that could be reused.
                CHILD.store(0, std::sync::atomic::Ordering::Relaxed);
                // SAFETY: `alarm` is async-signal-safe and takes a plain value.
                unsafe { libc::alarm(0) };
                break;
            }
            if got < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
            {
                std::process::exit(super::EXEC_FAILED);
            }
        }
        match relay {
            Relay::Hear(from) => {
                let mut told = [0u8; 4];
                // SAFETY: the buffer is valid for its length. The writers are
                // gone with the child, so the read does not wait.
                if unsafe { libc::read(from, told.as_mut_ptr().cast(), told.len()) } == 4 {
                    status = libc::c_int::from_ne_bytes(told);
                }
            }
            Relay::Tell(to) => {
                let told = status.to_ne_bytes();
                // SAFETY: the buffer is valid for its length.
                unsafe {
                    libc::write(to, told.as_ptr().cast(), told.len());
                    libc::_exit(0);
                }
            }
        }
        if libc::WIFSIGNALED(status) {
            let sig = libc::WTERMSIG(status);
            // SAFETY: default disposition, then the same signal on ourselves.
            unsafe {
                libc::signal(sig, libc::SIG_DFL);
                libc::raise(sig);
            }
            std::process::exit(128 + sig);
        }
        std::process::exit(libc::WEXITSTATUS(status));
    }

    /// The `rwx` root must pass `check_exec` (with `$HOME` in both of its
    /// spellings, so a broad root is refused, and under WSL the Windows drive
    /// mounts, so a broad or system drive folder is refused too) and be its
    /// own canonical path: a root that is a link would grant its target, not
    /// what was checked.
    fn check_rwx(spec: &JailSpec) -> Result<(), ()> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let real = home.as_deref().and_then(|h| fs::canonicalize(h).ok());
        let homes: Vec<&Path> = home.iter().chain(&real).map(PathBuf::as_path).collect();
        let drives = crate::runtime::win_drives::drives();
        spec.check_exec_with_drives(Os::Linux, &homes, drives.mounts())
            .map_err(|_| ())?;
        for root in &spec.rwx {
            if fs::canonicalize(root).ok().as_deref() != Some(root.as_path()) {
                return Err(());
            }
        }
        Ok(())
    }

    fn launch(job: &JailArgs) -> Result<Infallible, Failure> {
        // A proxy decides what to run from the name it is started as.
        let name = job.arg0.as_deref().unwrap_or(job.program.as_os_str());
        let error = Command::new(&job.program).arg0(name).args(&job.argv).exec();
        Err(Failure::Exec(job.program.display().to_string(), error))
    }

    /// The most processes and threads of a contained command.
    const PROCESSES: u64 = 4096;

    /// Bounds the processes of the new user namespace. Since Linux 5.14 the
    /// kernel counts them per namespace (`ucounts`), so the user's own do not
    /// count; before that the count is the user's everywhere, and no limit is
    /// set. Called after `unshare`: before it, this would bound the user.
    fn limit_processes() -> Result<(), String> {
        // SAFETY: an all-zero `utsname` is valid, and `uname` only fills it.
        let mut name: libc::utsname = unsafe { std::mem::zeroed() };
        // SAFETY: `name` outlives the call.
        if unsafe { libc::uname(&mut name) } != 0 {
            return Ok(());
        }
        // SAFETY: the kernel ends `release` with a zero byte.
        let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
        let mut parts = (release.to_str().unwrap_or_default())
            .split(|c: char| !c.is_ascii_digit())
            .map(|part| part.parse::<u32>().unwrap_or(0));
        let version = (parts.next().unwrap_or(0), parts.next().unwrap_or(0));
        if version < (5, 14) {
            return Ok(());
        }
        set_limit(libc::RLIMIT_NPROC, PROCESSES)
    }

    /// Sets both bounds of one limit of this process.
    fn set_limit(resource: libc::__rlimit_resource_t, value: u64) -> Result<(), String> {
        // A value this platform cannot hold is an error, never "no limit".
        let value = libc::rlim_t::try_from(value).map_err(|_| RLIMIT_REASON.to_owned())?;
        let mut current = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `current` is a valid struct that outlives the call.
        if unsafe { libc::getrlimit(resource, &mut current) } != 0 {
            return Err(RLIMIT_REASON.to_owned());
        }
        // A hard limit the parent already lowered stays: raising it is
        // EPERM, and the lower bound is the stricter one anyway.
        let value = value.min(current.rlim_max);
        let rlim = libc::rlimit {
            rlim_cur: value,
            rlim_max: value,
        };
        // SAFETY: `rlim` is a valid, initialized struct that outlives the call.
        if unsafe { libc::setrlimit(resource, &rlim) } != 0 {
            return Err(RLIMIT_REASON.to_owned());
        }
        Ok(())
    }

    /// Sets the spec's resource limits (soft and hard) on this process, so the
    /// program inherits them through `exec`.
    fn set_limits(spec: &JailSpec) -> Result<(), String> {
        for (limit, value) in spec.rlimits.limits() {
            let resource = match limit {
                Limit::Core => libc::RLIMIT_CORE,
                Limit::FileSize => libc::RLIMIT_FSIZE,
                Limit::CpuSeconds => libc::RLIMIT_CPU,
            };
            set_limit(resource, *value)?;
        }
        Ok(())
    }

    /// Builds the ruleset with every filesystem right of the probed ABI as a
    /// hard requirement, restricts this process and checks the outcome.
    fn enforce(spec: &JailSpec, abi: u32) -> Result<(), String> {
        debug_assert!(abi >= MIN_ABI);
        let abi_v = ABI::from(i32::try_from(abi).unwrap_or(i32::MAX));
        let all = AccessFs::from_all(abi_v);
        let mut ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::HardRequirement)
            .handle_access(all)
            .map_err(|e| e.to_string())?;
        if abi >= SCOPE_ABI {
            ruleset = ruleset
                .scope(Scope::from_all(abi_v))
                .map_err(|e| e.to_string())?;
        }
        if abi >= NET_RULES_ABI && spec.net_bind != NetBind::Open {
            // Handled with no rule at all: nothing may listen on TCP, while
            // outgoing connect (not handled) stays open for the CLIs' APIs.
            // A toolchain run (`net_bind` open) leaves bind unhandled; an
            // ephemeral one gets only the port 0 rule below.
            ruleset = ruleset
                .handle_access(AccessNet::BindTcp)
                .map_err(|e| e.to_string())?;
        }
        let mut created = ruleset.create().map_err(|e| e.to_string())?;
        for (path, access) in rules(spec, abi_v)? {
            let fd = PathFd::new(&path).map_err(|e| e.to_string())?;
            created = created
                .add_rule(PathBeneath::new(fd, access))
                .map_err(|e| e.to_string())?;
        }
        if abi >= NET_RULES_ABI && spec.net_bind == NetBind::Ephemeral {
            // Port 0 is the one bind rule: the kernel picks the port.
            created = created
                .add_rule(NetPort::new(0, AccessNet::BindTcp))
                .map_err(|e| e.to_string())?;
        }
        let status = created.restrict_self().map_err(|e| e.to_string())?;
        if status.ruleset != RulesetStatus::FullyEnforced || !status.no_new_privs {
            return Err(format!(
                "ruleset {:?}, no_new_privs {}",
                status.ruleset, status.no_new_privs
            ));
        }
        Ok(())
    }

    /// Each path with the rights its rule kind grants. Execute is only ever
    /// part of an `rx` rule or the one `rwx` root (R29).
    fn rules(spec: &JailSpec, abi: ABI) -> Result<Vec<(PathBuf, BitFlags<AccessFs>)>, String> {
        let read_dir = AccessFs::ReadFile | AccessFs::ReadDir;
        let read_write_dir = AccessFs::from_all(abi) & !BitFlags::from(AccessFs::Execute);
        let read_write_file = AccessFs::from_file(abi) & !BitFlags::from(AccessFs::Execute);
        let mut out: Vec<_> = spec
            .rwx
            .iter()
            .map(|p| (p.clone(), AccessFs::from_all(abi)))
            .collect();
        for path in &spec.rx {
            let access = if is_dir(path)? {
                read_dir | AccessFs::Execute
            } else {
                AccessFs::ReadFile | AccessFs::Execute
            };
            out.push((path.clone(), access));
        }
        out.extend(spec.ro.iter().map(|p| (p.clone(), read_dir)));
        out.extend(spec.rw.iter().map(|p| (p.clone(), read_write_dir)));
        out.extend(
            spec.ro_files
                .iter()
                .map(|p| (p.clone(), AccessFs::ReadFile.into())),
        );
        out.extend(spec.rw_files.iter().map(|p| (p.clone(), read_write_file)));
        Ok(out)
    }

    fn is_dir(path: &Path) -> Result<bool, String> {
        fs::metadata(path)
            .map(|m| m.is_dir())
            .map_err(|e| format!("{e} ({})", path.display()))
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::convert::Infallible;
    use std::ffi::OsString;
    #[cfg(target_os = "macos")]
    use std::path::Path;

    use super::Failure;
    #[cfg(not(target_os = "macos"))]
    use crate::core::ai::jail::JailOff;
    use crate::core::ai::jail::JailSupport;
    #[cfg(target_os = "macos")]
    use crate::core::ai::jail::{SEATBELT_ENABLED, seatbelt_support};

    #[cfg(target_os = "macos")]
    pub fn probe() -> JailSupport {
        // The gate answers before anything is spawned.
        let probed = if SEATBELT_ENABLED {
            super::seatbelt::probe()
        } else {
            Ok(())
        };
        seatbelt_support(SEATBELT_ENABLED, probed)
    }

    #[cfg(not(target_os = "macos"))]
    pub fn probe() -> JailSupport {
        JailSupport::Unavailable(JailOff::NoBackend)
    }

    /// Replaces this process with `/usr/bin/sandbox-exec`, which applies the
    /// profile and runs the program. All the logic is in the pure
    /// `seatbelt::command`; only the `exec` call is macOS-specific.
    #[cfg(target_os = "macos")]
    pub fn exec(args: &[OsString]) -> Result<Infallible, Failure> {
        use std::os::unix::process::CommandExt;

        use super::seatbelt::{SANDBOX_EXEC, command, not_started};

        // `exec` only returns on failure; then no sandbox is in place.
        let _error = command(Path::new(SANDBOX_EXEC), args)?.exec();
        Err(not_started())
    }

    #[cfg(not(target_os = "macos"))]
    pub fn exec(_args: &[OsString]) -> Result<Infallible, Failure> {
        Err(Failure::NotEnforced(
            "the CLI jail needs Linux or macOS".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn a_step_s_error_says_whose_fault_it_is() {
        use super::imp::denial_word;
        use crate::core::ai::jail::{BUSY_WORD, SYSTEM_WORD};
        for code in [libc::EPERM, libc::EACCES, libc::ENOSYS, libc::EINVAL] {
            assert_eq!(denial_word(Some(code), || true), SYSTEM_WORD);
        }
        for code in [libc::ENOSPC, libc::EAGAIN] {
            assert_eq!(denial_word(Some(code), || true), BUSY_WORD);
            assert_eq!(denial_word(Some(code), || false), SYSTEM_WORD);
        }
        for code in [Some(libc::ENOENT), Some(libc::EBUSY), None] {
            assert_eq!(denial_word(code, || false), "");
        }
    }

    use std::os::unix::fs::symlink;

    use super::*;
    use crate::core::ai::jail::{Cli, CliLayout, SpecError, jail_spec_with};

    fn layout(home: &Path) -> CliLayout {
        CliLayout {
            cli: Cli::Claude,
            home: home.to_path_buf(),
            codex_home: None,
            gemini_home: None,
            binary: home.join(".local/share/claude/versions/1"),
            interpreter: None,
            loaders: Vec::new(),
            lib_dirs: Vec::new(),
            data_files: Vec::new(),
            helpers: Vec::new(),
            shim: None,
            cwd: PathBuf::from("/run/user/1/cwd"),
            tmp: PathBuf::from("/run/user/1/tmp"),
        }
    }

    /// A temp dir outside `/tmp`, which the broad-folder check always refuses.
    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_read_only_remount_keeps_the_flags_of_the_mount() {
        assert_eq!(imp::kept_flags(0), 0);
        assert_eq!(
            imp::kept_flags(libc::ST_NOSUID | libc::ST_NOEXEC),
            libc::MS_NOSUID | libc::MS_NOEXEC
        );
        assert_eq!(
            imp::kept_flags(libc::ST_NODEV | libc::ST_RELATIME),
            libc::MS_NODEV | libc::MS_RELATIME
        );
    }

    #[test]
    fn resolve_follows_symlinks_and_reports_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(real.join("target")).unwrap();
        symlink(real.join("target"), real.join("link")).unwrap();
        assert_eq!(resolve(&real.join("link")), Some(real.join("target")));
        assert_eq!(resolve(&real.join("nothing")), None);
    }

    #[test]
    fn a_state_symlink_to_home_or_ssh_is_refused_with_the_real_resolver() {
        let dir = scratch();
        let home = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir(home.join(".ssh")).unwrap();
        for target in [home.clone(), home.join(".ssh")] {
            let link = home.join(".claude");
            let _ = std::fs::remove_file(&link);
            symlink(&target, &link).unwrap();
            let err = jail_spec_with(&layout(&home), &resolve).unwrap_err();
            assert_eq!(err, SpecError::RootTooBroad(target));
        }
        // A real, dedicated state dir passes and is granted by its path.
        let _ = std::fs::remove_file(home.join(".claude"));
        std::fs::create_dir(home.join(".claude")).unwrap();
        let spec = jail_spec_with(&layout(&home), &resolve).unwrap();
        assert!(spec.rw.contains(&home.join(".claude")));
    }

    #[test]
    fn a_symlinked_home_is_refused_under_its_other_spelling() {
        let dir = scratch();
        let base = std::fs::canonicalize(dir.path()).unwrap();
        let real = base.join("var-home-u");
        std::fs::create_dir_all(real.join(".ssh")).unwrap();
        let alias = base.join("home-u");
        symlink(&real, &alias).unwrap();

        // $HOME is named through the link; the state dir points at the real one.
        let mut l = layout(&alias);
        l.binary = real.join(".local/share/claude/versions/1");
        for target in [real.clone(), real.join(".ssh")] {
            let _ = std::fs::remove_file(real.join(".claude"));
            symlink(&target, real.join(".claude")).unwrap();
            let err = jail_spec_with(&l, &resolve).unwrap_err();
            assert_eq!(err, SpecError::RootTooBroad(target));
        }
    }
}
