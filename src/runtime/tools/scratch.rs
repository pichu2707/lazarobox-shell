//! A private folder that lives for one run and is removed after it: the
//! `TMPDIR` of the toolchain (read-write, never executable) and the `GOTMPDIR`
//! under the project root (`go run` executes what it builds there). Also
//! [`Reserved`], the folder of a project that is made only to be locked.

use std::ffi::{CStr, CString};
use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static RUNS: AtomicU64 = AtomicU64::new(0);

/// How many names [`Scratch::unique`] tries before it gives up.
const TRIES: u32 = 16;

/// The folder is removed when this is dropped: the run ended, was cancelled or
/// failed to start. [`Scratch::finish`] removes it and says what was left.
#[derive(Debug)]
pub struct Scratch(PathBuf);

impl Scratch {
    /// A new private folder in `parent`, which is made (private too) when it
    /// does not exist. The name is `prefix`, the pid, a counter and the clock,
    /// so a program in the project cannot plant it in advance; a name that is
    /// taken anyway is skipped, up to [`TRIES`] times.
    pub fn unique(parent: &Path, prefix: &str) -> io::Result<Scratch> {
        // SAFETY: getpid has no preconditions and cannot fail. (`std::process`
        // is off limits to this file: it may write, not start a process.)
        let pid = unsafe { libc::getpid() };
        Scratch::unique_with(parent, |_| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos());
            let count = RUNS.fetch_add(1, Ordering::Relaxed);
            format!("{prefix}-{pid}-{count}-{nanos:x}")
        })
    }

    /// [`Scratch::unique`] with the names given by `name(attempt)`: an
    /// `AlreadyExists` moves on to the next attempt, any other error stops.
    fn unique_with(parent: &Path, mut name: impl FnMut(u32) -> String) -> io::Result<Scratch> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        let parent = fs::canonicalize(parent)?;
        let mut taken = io::Error::from(io::ErrorKind::AlreadyExists);
        for attempt in 0..TRIES {
            match Scratch::exact(&parent.join(name(attempt))) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => taken = e,
                other => return other,
            }
        }
        Err(taken)
    }

    /// The folder `path`, which must not exist and whose parent must.
    pub fn exact(path: &Path) -> io::Result<Scratch> {
        DirBuilder::new().mode(0o700).create(path)?;
        Ok(Scratch(fs::canonicalize(path)?))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Removes the folder now and returns what is still there (the folder's
    /// own path when it could not go), so the caller can say so.
    pub fn finish(self) -> Vec<PathBuf> {
        remove(&self.0)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        remove(&self.0);
    }
}

/// Removes `path` and everything below it, and returns `[path]` when something
/// is still there. A program decides what the tree looks like, so nothing here
/// depends on its shape: no recursion, at most a few open folders, every step
/// taken from a folder's descriptor, and no link is ever followed.
pub(crate) fn remove(path: &Path) -> Vec<PathBuf> {
    match delete_tree(path) {
        Ok(()) => Vec::new(),
        Err(_) if fs::symlink_metadata(path).is_err() => Vec::new(),
        Err(_) => vec![path.to_path_buf()],
    }
}

/// The most entries one removal handles, so that a program still making them
/// cannot keep it going for ever.
const REMOVALS: u64 = 20_000_000;

/// Empties the folder one level at a time: what is in a subfolder moves up to
/// the top, and the subfolder goes. The depth of the tree never adds an open
/// folder or a stack frame. A link is unlinked, never entered.
fn delete_tree(path: &Path) -> io::Result<()> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::from(io::ErrorKind::InvalidInput));
    };
    let parent = File::open(parent)?;
    let name = CString::new(name.as_bytes())?;
    match unlink(&parent, &name, 0) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(_) => {}
    }
    let top = open_folder(&parent, &name)?;
    let (mut moved, mut left) = (0u64, REMOVALS);
    loop {
        let names = entries(&top)?;
        if names.is_empty() {
            break;
        }
        let mut progress = false;
        for entry in names {
            left = left.checked_sub(1).ok_or(io::ErrorKind::TimedOut)?;
            if unlink(&top, &entry, 0).is_ok() {
                progress = true;
                continue;
            }
            let Ok(folder) = open_folder(&top, &entry) else {
                continue;
            };
            for child in entries(&folder)? {
                left = left.checked_sub(1).ok_or(io::ErrorKind::TimedOut)?;
                if unlink(&folder, &child, 0).is_ok() {
                    progress = true;
                    continue;
                }
                if elsewhere(&folder, &child) {
                    continue;
                }
                // Moving a folder writes its `..`.
                writable(&folder, &child);
                progress |= move_up(&folder, &child, &top, &mut moved);
            }
            progress |= unlink(&top, &entry, libc::AT_REMOVEDIR).is_ok();
        }
        if !progress {
            return Err(io::Error::from(io::ErrorKind::DirectoryNotEmpty));
        }
    }
    unlink(&parent, &name, libc::AT_REMOVEDIR)
}

/// `0700` on the folder `name`; a link is never followed to change its target.
fn writable(folder: &File, name: &CStr) {
    // SAFETY: the descriptor is open and `name` is a C string. A refusal
    // shows again when the folder is opened or removed.
    unsafe {
        libc::fchmodat(
            folder.as_raw_fd(),
            name.as_ptr(),
            0o700,
            libc::AT_SYMLINK_NOFOLLOW,
        );
    }
}

/// Whether `name` in `folder` is another file system, or (on Linux) a mount of
/// this one: what is in it is not part of the tree and stays. A btrfs
/// subvolume reads as another file system, so it stays too.
fn elsewhere(folder: &File, name: &CStr) -> bool {
    // SAFETY: `stat` is plain data, filled by the call that follows.
    let mut found: libc::stat = unsafe { std::mem::zeroed() };
    let flags = libc::AT_SYMLINK_NOFOLLOW;
    // SAFETY: the descriptor is open, `name` is a C string and `found` has room.
    let asked = unsafe { libc::fstatat(folder.as_raw_fd(), name.as_ptr(), &mut found, flags) };
    let own = folder.metadata().map(|meta| meta.dev());
    // `st_dev` has another width on macOS.
    #[allow(clippy::unnecessary_cast)]
    let other = asked == 0 && own.is_ok_and(|own| own != found.st_dev as u64);
    other || mounted(folder, name)
}

/// A mount of the same file system has the same `st_dev`: `openat2` is asked
/// not to cross one. Where it cannot be asked, only the device tells.
#[cfg(target_os = "linux")]
fn mounted(folder: &File, name: &CStr) -> bool {
    /// `struct open_how`.
    #[repr(C)]
    struct How {
        flags: u64,
        mode: u64,
        resolve: u64,
    }
    /// `RESOLVE_NO_XDEV`.
    const NO_XDEV: u64 = 0x01;
    let flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let how = How {
        flags: flags as u64,
        mode: 0,
        resolve: NO_XDEV,
    };
    // SAFETY: `name` and `how` outlive the call and the size is the real one.
    let fd = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            folder.as_raw_fd(),
            name.as_ptr(),
            &how as *const How,
            std::mem::size_of::<How>(),
        )
    };
    match i32::try_from(fd) {
        Ok(fd) if fd >= 0 => {
            // SAFETY: the call just returned it, and nothing else owns it.
            drop(unsafe { File::from_raw_fd(fd) });
            false
        }
        _ => io::Error::last_os_error().raw_os_error() == Some(libc::EXDEV),
    }
}

#[cfg(not(target_os = "linux"))]
fn mounted(_: &File, _: &CStr) -> bool {
    false
}

fn open_folder(parent: &File, name: &CStr) -> io::Result<File> {
    if elsewhere(parent, name) {
        return Err(io::Error::from(io::ErrorKind::CrossesDevices));
    }
    writable(parent, name);
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    // SAFETY: the descriptor is open and `name` is a C string.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` just returned it, and nothing else owns it.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn unlink(folder: &File, name: &CStr, flags: libc::c_int) -> io::Result<()> {
    // SAFETY: the descriptor is open and `name` is a C string.
    match unsafe { libc::unlinkat(folder.as_raw_fd(), name.as_ptr(), flags) } {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Moves the folder `name` of `from` into `top` under a name not taken there.
fn move_up(from: &File, name: &CStr, top: &File, moved: &mut u64) -> bool {
    for _ in 0..TRIES {
        *moved += 1;
        let Ok(fresh) = CString::new(format!("removing-{moved}")) else {
            return false;
        };
        // SAFETY: both descriptors are open and both names are C strings.
        let done = unsafe {
            libc::renameat(
                from.as_raw_fd(),
                name.as_ptr(),
                top.as_raw_fd(),
                fresh.as_ptr(),
            )
        };
        if done == 0 {
            return true;
        }
    }
    false
}

/// The names in `folder`, `.` and `..` left out.
fn entries(folder: &File) -> io::Result<Vec<CString>> {
    // Its own descriptor for the listing, which `closedir` closes.
    let own = open_folder(folder, c".")?.into_raw_fd();
    // SAFETY: `own` is an open folder that `fdopendir` takes over.
    let list = unsafe { libc::fdopendir(own) };
    if list.is_null() {
        let refused = io::Error::last_os_error();
        // SAFETY: `fdopendir` failed, so `own` is still ours to close.
        unsafe { libc::close(own) };
        return Err(refused);
    }
    let mut out = Vec::new();
    loop {
        // SAFETY: `list` is open; the entry is read before the next call.
        let entry = unsafe { libc::readdir(list) };
        if entry.is_null() {
            break;
        }
        // SAFETY: `d_name` is a C string inside the entry.
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
        if name != c"." && name != c".." {
            out.push(name.to_owned());
        }
    }
    // SAFETY: `list` is open and not used again.
    unsafe { libc::closedir(list) };
    Ok(out)
}

/// A folder that must exist so it can be locked. One that was missing is made,
/// and removed again, empty, when the last run that holds it drops this, in
/// this process or another: each holds a shared `flock` on the folder, which a
/// killed process gives up. An empty `.git` nobody holds is what a killed
/// lazarobox left, and is taken over: an empty folder is no repository. Where
/// the folder cannot be held, it is still there to be locked for the command,
/// and it is left in place afterwards.
#[derive(Debug)]
pub struct Reserved {
    /// The folder lazarobox keeps reserved, and its lock where it was taken.
    held: Option<(PathBuf, Option<File>)>,
    /// A lock someone else keeps was not waited for any longer.
    waited_out: bool,
}

/// How long the locks of one run are waited for, all of them together: a
/// command may hold one as long as it runs.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(2);
const PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

/// The end of a wait for locks that starts now.
pub fn patience_ends() -> std::time::Instant {
    std::time::Instant::now() + PATIENCE
}

/// Takes `how` without blocking in the kernel, trying until `until`; once at
/// least.
fn patiently(until: std::time::Instant, mut take: impl FnMut() -> bool) -> bool {
    loop {
        if take() {
            return true;
        }
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(PAUSE);
    }
}

fn flock(folder: &File, how: libc::c_int) -> bool {
    // SAFETY: the descriptor is open while `folder` is borrowed.
    unsafe { libc::flock(folder.as_raw_fd(), how) == 0 }
}

/// Held around making, joining and removing, so that none of them sees another
/// half done. It does not wait for ever for a lock someone else keeps.
fn turn(path: &Path, until: std::time::Instant) -> Option<File> {
    let parent = File::open(path.parent()?).ok()?;
    patiently(until, || flock(&parent, libc::LOCK_EX | libc::LOCK_NB)).then_some(parent)
}

impl Reserved {
    pub fn new(path: &Path) -> io::Result<Self> {
        Self::new_by(path, patience_ends())
    }

    /// [`Self::new`], for one of several folders of a run that share `until`.
    pub fn new_by(path: &Path, until: std::time::Instant) -> io::Result<Self> {
        Self::reserve(path, until, &flock)
    }

    fn reserve(
        path: &Path,
        until: std::time::Instant,
        lock: &dyn Fn(&File, libc::c_int) -> bool,
    ) -> io::Result<Self> {
        let turn = turn(path, until);
        let mut waited_out = turn.is_none() && path.parent().is_some_and(Path::is_dir);
        let made = match DirBuilder::new().create(path) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e),
        };
        let users = |waited_out| Self {
            held: None,
            waited_out,
        };
        if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir()) {
            return Ok(users(waited_out));
        }
        let Ok(folder) = File::open(path) else {
            let held = made.then(|| (path.to_path_buf(), None));
            return Ok(Self { held, waited_out });
        };
        let free = lock(&folder, libc::LOCK_EX | libc::LOCK_NB);
        let empty = fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none());
        let git = path.file_name().is_some_and(|name| name == ".git");
        // Another's reservation is joined; a folder of the user's is not.
        if !(made || empty && (git || !free)) {
            return Ok(users(waited_out));
        }
        let shared = patiently(until, || lock(&folder, libc::LOCK_SH | libc::LOCK_NB));
        waited_out |= !shared;
        Ok(Self {
            held: Some((path.to_path_buf(), shared.then_some(folder))),
            waited_out,
        })
    }

    /// Whether this folder is one of lazarobox's, not the user's.
    pub fn ours(&self) -> bool {
        self.held.is_some()
    }

    /// Whether a lock was given up on, so that the folder may stay.
    pub fn waited_out(&self) -> bool {
        self.waited_out
    }

    /// The descriptor that carries the lock, for a process that has to go on
    /// holding it.
    pub fn lock_fd(&self) -> Option<BorrowedFd<'_>> {
        let (_, folder) = self.held.as_ref()?;
        folder.as_ref().map(AsFd::as_fd)
    }
}

/// Removes the folder at `path` unless another still holds it.
fn give_back(path: &Path, folder: &File) {
    flock(folder, libc::LOCK_UN);
    if !flock(folder, libc::LOCK_EX | libc::LOCK_NB) {
        return;
    }
    let held = folder.metadata().map(|meta| (meta.dev(), meta.ino())).ok();
    let there = fs::symlink_metadata(path)
        .map(|meta| (meta.dev(), meta.ino()))
        .ok();
    if held == there {
        // Only an empty folder: what something else put there stays.
        let _ = fs::remove_dir(path);
    }
}

impl Drop for Reserved {
    fn drop(&mut self) {
        // Without the lock another may be using it: it stays.
        let Some((path, Some(folder))) = self.held.take() else {
            return;
        };
        let Some(parent) = path.parent().and_then(|dir| File::open(dir).ok()) else {
            return give_back(&path, &folder);
        };
        if flock(&parent, libc::LOCK_EX | libc::LOCK_NB) {
            return give_back(&path, &folder);
        }
        // Waited for on a thread of its own: a drop may run where nothing
        // may block.
        let later = std::thread::Builder::new().name("lbx-reserved".into());
        let _ = later.spawn(move || {
            let _turn = turn(&path, patience_ends());
            give_back(&path, &folder);
        });
    }
}

#[cfg(test)]
mod tests;
