//! A project's own package caches: folders in lazarobox's data folder that the
//! jail mounts where the user's caches are, so a command reads and writes only
//! what this project downloaded, at the paths its build output already names.
//! Nothing here touches the user's caches.
//!
//! A project is its canonical root path. The folder remembers the root's
//! inode and birth time, and starts fresh when they differ.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::runtime::tools::scratch;

/// Names the root and what it was, inside a project's folder.
pub(crate) const STAMP: &str = "stamp";
/// Held shared by every run that uses the folder.
const LOCK: &str = "lock";
/// How many times [`prepare`] waits for another run that is setting up.
const WAITS: u32 = 100;
/// The most entries [`size`] counts.
const SIZE_ENTRIES: usize = 500_000;

/// The caches of one run. Keep it while the program runs: the folder is not
/// reset or removed under it.
#[derive(Debug)]
pub struct Private {
    /// The project's folder.
    pub folder: PathBuf,
    /// What goes where: a private folder, and the cache it stands in for.
    pub mounts: Vec<(PathBuf, PathBuf)>,
    _held: File,
}

impl Drop for Private {
    // Closing alone leaves the lock held while a child forked meanwhile has not
    // yet called `exec`.
    fn drop(&mut self) {
        flock(&self._held, libc::LOCK_UN);
    }
}

/// The private folders of the project at `root` (canonical) for `caches`,
/// under `base`.
pub fn prepare(base: &Path, root: &Path, caches: &[PathBuf]) -> io::Result<Private> {
    let folder = base.join(hex(root.as_os_str().as_encoded_bytes()));
    make_private(&folder)?;
    let held = open_lock(&folder)?;
    let stamp = stamp_of(root)?;
    let mut waited = 0;
    loop {
        let same = fs::read(folder.join(STAMP)).is_ok_and(|found| found == stamp);
        if same && flock(&held, libc::LOCK_SH) {
            break;
        }
        // Alone, or not at all: another run may be using what would go.
        if !same && flock(&held, libc::LOCK_EX) {
            empty(&folder)?;
            fs::write(folder.join(STAMP), &stamp)?;
            continue;
        }
        waited += 1;
        if waited > WAITS {
            return Err(io::Error::other(
                "another run is using the caches of another folder that was here",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut mounts = Vec::new();
    for cache in caches {
        let name = cache.file_name().unwrap_or_default().to_string_lossy();
        let own = folder.join(format!(
            "{name}-{}",
            hex(cache.as_os_str().as_encoded_bytes())
        ));
        make_private(&own)?;
        mounts.push((fs::canonicalize(own)?, cache.clone()));
    }
    Ok(Private {
        folder,
        mounts,
        _held: held,
    })
}

/// A folder of the project's or the run's, `name` under `under`, for a cache the
/// user does not have.
pub fn extra(under: &Path, name: &std::ffi::OsStr) -> io::Result<PathBuf> {
    let folder = under.join(name);
    make_private(&folder)?;
    fs::canonicalize(folder)
}

/// Removes the folders under `base` whose project is gone and that no run is
/// using.
pub fn sweep(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else {
        return;
    };
    for folder in entries.flatten().map(|entry| entry.path()) {
        let Ok(stamp) = fs::read(folder.join(STAMP)) else {
            continue;
        };
        let Some(root) = root_of(&stamp) else {
            continue;
        };
        if gone(&root)
            && let Ok(held) = open_lock(&folder)
            && flock(&held, libc::LOCK_EX)
            && empty(&folder).is_ok()
        {
            scratch::remove(&folder);
        }
    }
}

/// Whether the project at `root` is gone. One whose parent is missing or empty
/// may be on a drive that is not mounted: it is kept.
fn gone(root: &Path) -> bool {
    let missing = fs::symlink_metadata(root).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
    let parent = root.parent().and_then(|parent| fs::read_dir(parent).ok());
    missing && parent.is_some_and(|mut entries| entries.next().is_some())
}

/// The bytes of the files under `folder`, counted up to a bound; no link is
/// followed.
/// What this module keeps at the top of a folder is not counted.
pub fn size(folder: &Path) -> u64 {
    let mut pending = vec![folder.to_path_buf()];
    let (mut bytes, mut seen) = (0u64, 0usize);
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let own = [STAMP, LOCK].iter().any(|name| entry.file_name() == *name);
            if own && dir == folder {
                continue;
            }
            seen += 1;
            if seen > SIZE_ENTRIES {
                return bytes;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else {
                bytes = bytes.saturating_add(meta.len());
            }
        }
    }
    bytes
}

/// Whether there is any file under `folder`; no link is followed.
pub fn holds_files(folder: &Path) -> bool {
    let mut pending = vec![folder.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            seen += 1;
            // A tree too large to walk is not an empty one.
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && seen <= SIZE_ENTRIES => pending.push(entry.path()),
                _ => return true,
            }
        }
    }
    false
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .take(12)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A folder only this user can enter; a link or a file in its place is refused.
fn make_private(folder: &Path) -> io::Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let meta = fs::symlink_metadata(folder)?;
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::other(
            "the cache folder is not a plain folder of yours",
        ));
    }
    Ok(())
}

/// The inode, birth time and path of `root`. Not the device: btrfs numbers it
/// anew at each mount. Where the file system keeps no birth time it reads 0,
/// and a new folder that got the old one's inode is taken as the same project.
fn stamp_of(root: &Path) -> io::Result<Vec<u8>> {
    let meta = fs::metadata(root)?;
    let born = meta.created().ok();
    let born = born.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    let born = born.map_or(0, |since| since.as_nanos());
    let mut stamp = format!("{}\n{born}\n", meta.ino()).into_bytes();
    stamp.extend(root.as_os_str().as_encoded_bytes());
    Ok(stamp)
}

pub(crate) fn root_of(stamp: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let path = stamp.splitn(3, |byte| *byte == b'\n').nth(2)?;
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(path));
    path.is_absolute().then_some(path)
}

/// Removes what is in `folder` but its lock. The stamp goes last: while it is
/// there, what failed is tried again.
fn empty(folder: &Path) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name() == LOCK || entry.file_name() == STAMP {
            continue;
        }
        if entry.file_type()?.is_dir() {
            if !scratch::remove(&entry.path()).is_empty() {
                return Err(io::Error::other("an old cache could not be removed"));
            }
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    match fs::remove_file(folder.join(STAMP)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn open_lock(folder: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(folder.join(LOCK))
}

/// Takes or changes the lock without waiting; whether it was had.
fn flock(file: &File, kind: libc::c_int) -> bool {
    // SAFETY: the descriptor is open for as long as `file` lives.
    unsafe { libc::flock(file.as_raw_fd(), kind | libc::LOCK_NB) == 0 }
}

#[cfg(test)]
mod tests;
