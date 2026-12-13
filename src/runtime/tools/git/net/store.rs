//! The store of remote git (#973, design section 11): one bare repo per repo
//! and URL, written byte by byte by lazarobox and read by no one else. The
//! unjailed git runs only in it, so it never opens a path a worker can write.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write as _};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::guard::{check_parent, vet_files};
use super::{NetFault, Read};
use crate::core::ai::tools::git::remote::url::RemoteUrl;
use crate::core::ai::tools::git::remote::{SafePath, store_files};
use crate::runtime::engram::serve::state_dir;

/// Stores swept per call, and how long one may go unused.
const SWEEP_MAX: usize = 8;
const STALE_AFTER: Duration = Duration::from_secs(30 * 24 * 3600);
/// Stores kept under the parent. A new one past this evicts the oldest ones
/// that are not in use; with all of them in use it is refused.
pub const STORES_MAX: usize = 16;
/// The folders a bare repo needs, empty (no hook can be in `hooks`).
const EMPTY_DIRS: [&str; 5] = [
    "hooks",
    "refs/heads",
    "refs/lbx/tip",
    "objects/pack",
    "incoming",
];

/// Where the stores live: `$XDG_STATE_HOME/lazarobox/remote-git`, else
/// `$HOME/.local/state/lazarobox/remote-git`. Not `$XDG_RUNTIME_DIR` (RAM,
/// emptied at logout).
pub fn store_parent(read: Read<'_>) -> Option<PathBuf> {
    state_dir(read("XDG_STATE_HOME"), read("HOME")).map(|dir| dir.join("remote-git"))
}

/// The folder name of a store: the first 32 hex characters of
/// `sha256(common dir, NUL, fetch URL)`, so a new URL starts a new store.
fn key(common: &SafePath, url: &RemoteUrl) -> String {
    let mut hash = Sha256::new();
    hash.update(common.as_str().as_bytes());
    hash.update([0]);
    hash.update(url.as_str().as_bytes());
    format!("{:x}", hash.finalize())[..32].to_owned()
}

/// Takes the lock of a folder without waiting.
pub(super) fn lock(file: &File) -> bool {
    // SAFETY: flock on a descriptor this process owns.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

/// Whether `file` (open on a folder) is still the folder at `dir`: a sweep that
/// took the lock first removes the folder, and a lock on that is worth nothing.
fn same_dir(file: &File, dir: &Path) -> io::Result<bool> {
    let (held, at) = (file.metadata()?, fs::symlink_metadata(dir));
    // A folder that is gone, or a link in its place, is not the one we hold.
    Ok(at.is_ok_and(|at| (at.dev(), at.ino()) == (held.dev(), held.ino())))
}

/// [`same_dir`] for a test: false when it cannot tell.
#[cfg(test)]
pub(super) fn same_dir_of(file: &File, dir: &Path) -> bool {
    same_dir(file, dir).unwrap_or(false)
}

/// Makes `dir` if it is missing, opens it and takes its lock, and checks that
/// the locked folder is the one at `dir`. A sweep can remove a store between
/// the make and the lock: that gets one more try, then the store is busy.
/// `after_lock(try)` runs after each lock, before the check (a test seam).
/// Returns the lock and whether this made the folder.
pub(super) fn lock_dir(
    dir: &Path,
    mut after_lock: impl FnMut(u32),
) -> Result<(File, bool), NetFault> {
    let mut made = false;
    for attempt in 0..2 {
        made |= match DirBuilder::new().mode(0o700).create(dir) {
            Ok(()) => true,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e.into()),
        };
        check_parent(dir)?;
        let guard = File::open(dir)?;
        if !lock(&guard) {
            return Err(NetFault::Busy);
        }
        after_lock(attempt);
        if same_dir(&guard, dir)? {
            return Ok((guard, made));
        }
    }
    Err(NetFault::Busy)
}

/// A store, locked while this lives (one operation at a time per repo).
#[derive(Debug)]
pub struct NetStore {
    dir: PathBuf,
    safe: SafePath,
    _lock: File,
    created: bool,
    evicted: usize,
}

impl NetStore {
    /// The folder name of the store: the key of its repo and URL.
    pub fn name(&self) -> String {
        self.dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Opens (or makes) the store of `common` (the canonical common git dir,
    /// only ever used as a name: it is never opened) and `url`, under
    /// `parent`, which must be private to us and outside every `writable`
    /// place. Locks it, refuses (and removes) one that holds an alternates
    /// file, and rewrites `HEAD`, `config` and `used` from scratch, so nothing
    /// written between two operations survives.
    pub fn open(
        parent: &Path,
        writable: &[PathBuf],
        common: &Path,
        sha256: bool,
        url: &RemoteUrl,
        push_url: Option<&RemoteUrl>,
    ) -> Result<Self, NetFault> {
        let common = SafePath::new(common).map_err(NetFault::Path)?;
        vet_files(&[parent.to_path_buf()], writable)?;
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
        check_parent(parent)?;
        sweep_stores(parent);
        let name = key(&common, url);
        let (fits, evicted) = evict_counted(parent, STORES_MAX, &name);
        if !fits {
            return Err(NetFault::StoresFull);
        }
        let dir = parent.join(name);
        let (guard, created) = lock_dir(&dir, |_| {})?;
        // `used` is what marks a folder as ours (`named_stores`), so it is the
        // first thing written under the lock: a failure or a crash after this
        // leaves a store that is counted, evicted and swept. The one window
        // left is between the make and the lock, an empty folder at most.
        replace(&dir, Path::new("used"), "")?;
        match fs::symlink_metadata(dir.join("objects/info/alternates")) {
            Ok(_) => {
                fs::remove_dir_all(&dir)?;
                return Err(NetFault::StoreAlternates);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        for rel in EMPTY_DIRS {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir.join(rel))?;
        }
        sweep_incoming(&dir.join("incoming"));
        // `used` is written again last, so its time is this operation's.
        let mut files = vec![(PathBuf::from("used"), String::new())];
        files.extend(store_files(url, push_url, sha256));
        for (rel, body) in files {
            replace(&dir, &rel, &body)?;
        }
        let dir = fs::canonicalize(&dir)?;
        let safe = SafePath::new(&dir).map_err(NetFault::Path)?;
        Ok(Self {
            dir,
            safe,
            _lock: guard,
            created,
            evicted,
        })
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn safe(&self) -> &SafePath {
        &self.safe
    }

    /// The note for the user when `open` removed other stores to make room.
    pub fn evicted_note(&self) -> Option<String> {
        (self.evicted > 0).then(|| {
            format!(
                "remote git removed the copy of origin's history of {} other repo(s) to make room (it keeps at most {STORES_MAX})",
                self.evicted
            )
        })
    }

    /// The one-time notice of a store that was just made.
    pub fn first_use(&self) -> Option<String> {
        self.created.then(|| {
            format!(
                "remote git keeps a copy of origin's history for this repo in {}",
                self.dir.display()
            )
        })
    }
}

/// A file in `incoming/` of the store, removed when this drops unless it was
/// installed: the `.pack` an export is streamed into, its `.idx` and `.rev`.
#[derive(Debug)]
pub struct Incoming {
    pack: PathBuf,
}

impl Incoming {
    pub fn pack(&self) -> &Path {
        &self.pack
    }

    pub fn idx(&self) -> PathBuf {
        self.pack.with_extension("idx")
    }
}

impl NetStore {
    /// A new file for an export in `incoming/`, exclusive and private.
    pub fn new_export(&self) -> io::Result<(Incoming, File)> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let pack = self.dir.join(format!("incoming/export-{n}.pack"));
        let file = create_private(&pack)?;
        Ok((Incoming { pack }, file))
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // What an install moved away is not here any more: nothing to remove.
        // `index-pack` also writes a reverse index that the store never uses.
        for name in [
            self.pack.clone(),
            self.idx(),
            self.pack.with_extension("rev"),
        ] {
            let _ = fs::remove_file(name);
        }
    }
}

/// Makes `path` for writing: exclusive create (so no link is followed at the
/// end either, and the no-follow flag says it twice), mode `0600`.
pub fn create_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// Writes `body` to `rel` in `dir` through a temp file and a rename.
fn replace(dir: &Path, rel: &Path, body: &str) -> io::Result<()> {
    let mut name = rel.as_os_str().to_owned();
    name.push(".new");
    let tmp = dir.join(name);
    File::create(&tmp)?.write_all(body.as_bytes())?;
    fs::rename(tmp, dir.join(rel))
}

/// Empties `incoming/`: the store is locked, so what is there is what a run
/// that died left half written. Links are removed, never followed.
fn sweep_incoming(incoming: &Path) {
    let Ok(entries) = fs::read_dir(incoming) else {
        return;
    };
    for entry in entries.flatten() {
        let real_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        let _ = if real_dir {
            fs::remove_dir_all(entry.path())
        } else {
            fs::remove_file(entry.path())
        };
    }
}

/// Removes the stores that were not used for 30 days and are not locked: at
/// most [`SWEEP_MAX`] per call; returns how many. Only real folders named as a
/// store are touched.
pub fn sweep_stores(parent: &Path) -> usize {
    let mut removed = 0;
    for (path, used) in named_stores(parent) {
        if removed == SWEEP_MAX {
            break;
        }
        let old = used.is_some_and(|t| {
            SystemTime::now()
                .duration_since(t)
                .is_ok_and(|age| age > STALE_AFTER)
        });
        let held = File::open(&path);
        if old && held.as_ref().is_ok_and(lock) && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// The folders of `parent` that are stores: a real folder named by 32 hex
/// characters, owned by us, that holds the `used` file `open` writes (a
/// folder of anything else with such a name is not counted or evicted), with
/// the time it was last used.
fn named_stores(parent: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let Ok(entries) = fs::read_dir(parent) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| is_store_name(&entry.file_name()))
        .filter(|entry| entry.file_type().is_ok_and(|k| k.is_dir()))
        .filter(|entry| is_ours(&entry.path()))
        .map(|entry| {
            let used = fs::metadata(entry.path().join("used"))
                .or_else(|_| entry.metadata())
                .and_then(|m| m.modified());
            (entry.path(), used.ok())
        })
        .collect()
}

/// Whether `dir` was made by `open`: owned by whoever owns the parent (which
/// `check_parent` made sure is us), with a regular `used` file (not a link).
fn is_ours(dir: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    let uid = |path: &Path| fs::symlink_metadata(path).map(|m| m.uid()).ok();
    let owned = uid(dir).is_some() && uid(dir) == dir.parent().and_then(uid);
    owned && fs::symlink_metadata(dir.join("used")).is_ok_and(|m| m.file_type().is_file())
}

fn is_store_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Makes room for the store `current` (which may not exist yet): removes the
/// stores that are not locked, oldest `used` first, until at most `max` stores
/// remain counting `current`. Returns whether it fits.
pub fn evict_stores(parent: &Path, max: usize, current: &str) -> bool {
    evict_counted(parent, max, current).0
}

/// [`evict_stores`], and how many stores it removed.
fn evict_counted(parent: &Path, max: usize, current: &str) -> (bool, usize) {
    let mut removed = 0;
    let mut others = named_stores(parent);
    others.retain(|(path, _)| path.file_name().is_some_and(|n| n != current));
    others.sort_by_key(|(_, used)| *used);
    let mut total = others.len() + 1;
    for (path, _) in others {
        if total <= max {
            break;
        }
        let held = File::open(&path);
        if held.as_ref().is_ok_and(lock) && fs::remove_dir_all(&path).is_ok() {
            total -= 1;
            removed += 1;
        }
    }
    (total <= max, removed)
}
