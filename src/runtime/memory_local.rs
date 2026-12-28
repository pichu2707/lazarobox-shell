//! The local project memory in the runtime: one thread that does all the file
//! IO of `.lzr/`, the `.gitignore` edit, the private ledger and the machine
//! id. The app never waits on it: commands go in, replies come back as
//! events.

use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Component, Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use super::{
    bounded_read::{ReadError, read_opened, read_regular},
    task_folder::{self, Place},
    tools::open::open_beneath,
    workspace,
};
use crate::core::{
    ai::memory::local::{
        NOTES_DIR, STORE_DIR,
        area::area_of,
        cleanup,
        gitignore::{self, GitignoreOutcome},
        ledger::{self, Ledger, LedgerError},
        mirror,
        note::{LocalNote, NewNote, Origin, ReplacedBy, Supersedes, Unreadable, head_of},
        port::{
            Change, Failure, LocalCmd, LocalReply, MAX_NOTES, Others, Replace, Root, TasksReply,
        },
    },
    layout::PaneId,
    tasks::store::{self, Commit, ReadOnly, Store, TASKS_FILE},
};

/// The most bytes read from one note file; a bigger file is unreadable.
const NOTE_CAP: u64 = 64 * 1024;
/// The most bytes read from the ledger.
const LEDGER_CAP: u64 = 1024 * 1024;
/// Makes every temp file and note id of this run different.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// The runtime's handle on the memory thread.
pub struct LocalMemory {
    /// The thread's queue, or why it could not start.
    queue: Result<mpsc::Sender<LocalCmd>, String>,
    replies: tokio::sync::mpsc::Sender<LocalReply>,
}

impl LocalMemory {
    /// Queues a command; returns at once. With no thread to run it, the chat
    /// gets a failure instead of silence.
    pub fn send(&self, cmd: LocalCmd) {
        let cmd = match &self.queue {
            Ok(tx) => match tx.send(cmd) {
                Ok(()) => return,
                Err(mpsc::SendError(cmd)) => cmd,
            },
            Err(_) => cmd,
        };
        let reason = self
            .queue
            .as_ref()
            .err()
            .map_or("the memory thread stopped", String::as_str);
        let reply = cmd.failed(Failure::Unavailable(reason.to_owned()));
        // A full queue must not swallow the failure: wait for room off the
        // caller's thread. A closed queue means the app is gone.
        if let Err(tokio::sync::mpsc::error::TrySendError::Full(reply)) =
            self.replies.try_send(reply)
        {
            let replies = self.replies.clone();
            std::thread::spawn(move || {
                let _ = replies.blocking_send(reply);
            });
        }
    }
}

/// Starts the thread. `data` is the app's data folder (`<data>/lazarobox`),
/// where the ledger and the machine id live; without it nothing can be saved.
/// The thread ends when the handle is dropped. If it cannot start, every
/// command is answered with a visible failure.
pub fn spawn(
    data: Option<PathBuf>,
    home: Option<PathBuf>,
    replies: tokio::sync::mpsc::Sender<LocalReply>,
) -> LocalMemory {
    spawn_with(data, home, replies, |run| {
        std::thread::Builder::new()
            .name("local-memory".to_owned())
            .spawn(run)
            .map(drop)
    })
}

/// [`spawn`] with the way the thread is started injected, so a start that
/// fails can be tested. `start` runs the loop it is given, on a new thread.
fn spawn_with(
    data: Option<PathBuf>,
    home: Option<PathBuf>,
    replies: tokio::sync::mpsc::Sender<LocalReply>,
    start: impl FnOnce(Box<dyn FnOnce() + Send>) -> io::Result<()>,
) -> LocalMemory {
    let (tx, rx) = mpsc::channel();
    let answers = replies.clone();
    let run = Box::new(move || {
        serve(rx, replies, |cmd| {
            handle(data.as_deref(), home.as_deref(), cmd)
        });
    });
    LocalMemory {
        queue: start(run).map(|()| tx).map_err(|e| e.to_string()),
        replies: answers,
    }
}

/// The thread's loop: one reply per command.
fn serve(
    rx: mpsc::Receiver<LocalCmd>,
    replies: tokio::sync::mpsc::Sender<LocalReply>,
    mut run: impl FnMut(LocalCmd) -> LocalReply,
) {
    for cmd in rx {
        let failed = cmd.failed(Failure::Unavailable(
            "an internal error stopped this command".to_owned(),
        ));
        let reply = catch_unwind(AssertUnwindSafe(|| run(cmd))).unwrap_or(failed);
        if replies.blocking_send(reply).is_err() {
            break;
        }
    }
}

/// Runs one command to its reply. Blocking file IO: the thread calls it.
pub fn handle(data: Option<&Path>, home: Option<&Path>, cmd: LocalCmd) -> LocalReply {
    match cmd {
        LocalCmd::Load { pane, epoch, cwd } => load(data, home, pane, epoch, &cwd),
        LocalCmd::Save { pane, root, note } => match save(data, &root, note, None) {
            Ok((id, cut, gitignore, notice, note)) => LocalReply::Saved {
                pane,
                id,
                cut,
                gitignore,
                notice,
                note,
            },
            Err(failure) => LocalReply::Failed { pane, failure },
        },
        LocalCmd::Remember {
            pane,
            root,
            note,
            call,
            replace,
        } => match save(data, &root, note, replace.as_ref()) {
            Ok((_, _, gitignore, notice, Some(note))) => LocalReply::Remembered {
                pane,
                call,
                store: root.store,
                note,
                replaced: replace.map(|r| r.id),
                gitignore,
                notice,
            },
            Ok((_, _, _, _, None)) => LocalReply::RememberFailed {
                pane,
                call,
                failure: Failure::Io("the note was not returned".to_owned()),
            },
            Err(failure) => LocalReply::RememberFailed {
                pane,
                call,
                failure,
            },
        },
        LocalCmd::Pin {
            pane,
            root,
            id,
            pinned,
        } => act_on(
            data,
            pane,
            &root,
            id,
            if pinned {
                Change::Pinned
            } else {
                Change::Unpinned
            },
        ),
        LocalCmd::Delete { pane, root, id } => act_on(data, pane, &root, id, Change::Deleted),
        LocalCmd::Trust {
            pane,
            root,
            answer,
            notes,
        } => match remember_trust(data, &root, answer, &notes) {
            Ok(()) => LocalReply::Trusted {
                pane,
                store: root.store,
                answer,
                notes: if answer { notes } else { Vec::new() },
            },
            Err(reason) => LocalReply::TrustFailed { pane, reason },
        },
        LocalCmd::TasksLoad {
            pane,
            cwd,
            root,
            seq,
        } => tasks_reply((pane, seq), home, (&cwd, root.as_deref()), tasks_load),
        LocalCmd::TasksSave {
            pane,
            cwd,
            root,
            store,
            seq,
        } => tasks_reply((pane, seq), home, (&cwd, Some(&root)), |at| {
            tasks_save(at, store)
        }),
        LocalCmd::Mirror {
            pane,
            root,
            project,
            summaries,
            retry,
        } => mirror_reply(data, pane, &root, |notes, ledger, now| {
            if retry {
                mirror::retry_once(ledger);
            }
            mirror::plan(notes, ledger, &project, summaries, now)
        }),
        LocalCmd::Mirrored {
            pane,
            root,
            outcomes,
        } => mirror_reply(data, pane, &root, |_, ledger, now| {
            mirror::settle(ledger, &outcomes, now);
            mirror::Plan::default()
        }),
        LocalCmd::Cleanup { pane, root, cwd } => match clean_up(data, home, &root, &cwd) {
            Ok((removed, notice)) => LocalReply::Cleaned {
                pane,
                store: root.store,
                removed,
                notice,
            },
            Err(reason) => LocalReply::CleanFailed { pane, reason },
        },
    }
}

/// The board that `cwd` led to when it opened is not the one it leads to now.
const MOVED: &str =
    "the tasks of this folder are kept somewhere else now; close the board and open it again";

/// Runs `run` where a board on `cwd` keeps its tasks. A board that is open has
/// them in `root`: led anywhere else, nothing is read or written.
fn tasks_reply(
    (pane, seq): (PaneId, u64),
    home: Option<&Path>,
    (cwd, root): (&str, Option<&Path>),
    run: impl FnOnce(&Place) -> TasksReply,
) -> LocalReply {
    let failed = |why: String| (None, false, None, TasksReply::Failed(Failure::Io(why)));
    let (repo, plain, other, reply) = match task_folder::place(home, Path::new(cwd)) {
        Err(why) => (None, false, None, TasksReply::Refused(why)),
        Ok(at) if root.is_some_and(|root| root != at.root) => failed(MOVED.to_owned()),
        Ok(at) => match task_folder::linked(&at.root) {
            Some(why) => failed(why),
            None => (Some(at.root.clone()), at.plain, at.other.clone(), run(&at)),
        },
    };
    LocalReply::Tasks {
        pane,
        seq,
        repo,
        plain,
        other,
        reply,
    }
}

/// The tasks file of a board, read: an empty store when there is none.
fn tasks_load(at: &Place) -> TasksReply {
    match read_tasks(at) {
        Ok(store) => TasksReply::Loaded(store),
        Err(why) => TasksReply::ReadOnly(why),
    }
}

/// The store of a board: empty when the file is missing; a file that cannot be
/// read whole, or that is not a valid tasks file, is `ReadOnly`. It is opened
/// with no link followed below the root: a cloned repository can carry one
/// that leads to another project's board.
fn read_tasks(at: &Place) -> Result<Store, ReadOnly> {
    let file = Path::new(STORE_DIR).join(TASKS_FILE);
    let opened = open_beneath(&at.root, &file, false).map(fs::File::from);
    let read = read_opened(opened, store::FILE_CAP);
    match read {
        Err(ReadError::Missing) => Ok(Store::absent()),
        Err(_) => Err(ReadOnly::Unreadable),
        Ok(bytes) => store::decode(&bytes),
    }
}

/// Saves `mine` as the tasks file of a board, if the file is still
/// at the `rev` `mine` was read at. The file is read again under the lock, so
/// two lazarobox processes never overwrite each other; an unreadable or newer
/// file is never written.
fn tasks_save(at: &Place, mine: Store) -> TasksReply {
    let root = at.root.as_path();
    let lzr = root.join(STORE_DIR);
    let file = lzr.join(TASKS_FILE);
    let run = || -> Result<TasksReply, Failure> {
        // Asked again here, as close to the write as it can be.
        if let Some(why) = task_folder::linked(root) {
            return Err(Failure::Io(why));
        }
        // With no `.lzr/` there is no file: a save that cannot write leaves
        // nothing behind, not even the folder.
        if !lzr.exists()
            && let Err(reply) = verdict(store::commit(Store::absent(), mine.clone()))
        {
            return Ok(*reply);
        }
        // The local exclude goes in before `.lzr/` exists, so the tree is never
        // dirty because of lazarobox's own folder. Idempotent: asked while the
        // tasks file is missing, so an earlier attempt that left `.lzr/` behind
        // never costs the entry.
        let missing = || !at.plain && fs::symlink_metadata(&file).is_err();
        let early = missing().then(|| gitignore::ensure(root));
        fs::create_dir_all(&lzr).map_err(|e| failure(&e, root))?;
        let _lock = lock(&lzr.join("tasks.lock")).map_err(|e| match e.kind() {
            ErrorKind::TimedOut => Failure::Io("tasks are locked by another process".to_owned()),
            _ => failure(&e, &lzr),
        })?;
        let first = missing();
        let disk = match read_tasks(at) {
            Ok(disk) => disk,
            Err(why) => return Ok(TasksReply::ReadOnly(why)),
        };
        let store = match verdict(store::commit(disk, mine)) {
            Ok(store) => store,
            Err(reply) => return Ok(*reply),
        };
        write_atomic(&file, store::encode(&store).as_bytes(), 0o644)
            .map_err(|e| failure(&e, &lzr))?;
        Ok(TasksReply::Saved {
            store,
            gitignore: first.then(|| early.unwrap_or_else(|| gitignore::ensure(root))),
        })
    };
    run().unwrap_or_else(TasksReply::Failed)
}

/// The store to write, or the reply for a verdict that writes nothing.
fn verdict(commit: Commit) -> Result<Store, Box<TasksReply>> {
    match commit {
        Commit::Saved(store) => Ok(store),
        Commit::Conflict(disk) => Err(Box::new(TasksReply::Conflict(disk))),
        Commit::Refused(why) => Err(Box::new(TasksReply::Failed(Failure::Io(why)))),
    }
}

/// The nonce of one load and whether it is weak: 16 bytes of `/dev/urandom`,
/// or when that cannot be read, the clock, the process and a counter.
fn fresh_nonce() -> (String, bool) {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut seed = [0u8; 16];
    let random = fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut seed))
        .is_ok()
        .then_some(seed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    nonce_of(random, nanos, std::process::id(), counter)
}

/// The nonce from `random` bytes when there are any, else a weak one.
fn nonce_of(random: Option<[u8; 16]>, nanos: u128, pid: u32, counter: u64) -> (String, bool) {
    match random {
        Some(seed) => (ledger::nonce(&seed), false),
        None => (nonce_from_clock(nanos, pid, counter), true),
    }
}

/// The nonce without randomness: the clock, the process and a counter hashed.
fn nonce_from_clock(nanos: u128, pid: u32, counter: u64) -> String {
    ledger::nonce(format!("{nanos}-{pid}-{counter}").as_bytes())
}

fn load(
    data: Option<&Path>,
    home: Option<&Path>,
    pane: PaneId,
    epoch: u32,
    cwd: &str,
) -> LocalReply {
    let (nonce, weak_nonce) = fresh_nonce();
    let Some((store, work)) = workspace::memory_root(Path::new(cwd), home) else {
        return LocalReply::Loaded {
            pane,
            epoch,
            root: None,
            notes: Vec::new(),
            foreign: 0,
            unreadable: 0,
            newer: 0,
            capped: 0,
            ledger: None,
            nonce,
            weak_nonce,
            others: Others::default(),
        };
    };
    let area = area_of(&work.to_string_lossy(), cwd).unwrap_or_else(|| ".".to_owned());
    let (ledger, ledger_error) = match data.map(|data| read_ledger(&ledger_path(data, &store))) {
        Some(Err(error)) => (Ledger::default(), Some(error)),
        found => (found.and_then(Result::ok).unwrap_or_default(), None),
    };
    let (mut notes, mut foreign, mut unreadable, mut newer, mut capped) = (Vec::new(), 0, 0, 0, 0);
    let mut others = Others {
        trust: ledger.trust,
        ..Others::default()
    };
    match note_files(&store) {
        Ok((files, seen)) => {
            capped = seen.saturating_sub(files.len());
            for file in files {
                let plain = fs::symlink_metadata(&file).is_ok_and(|m| m.is_file());
                match read_regular(&file, NOTE_CAP)
                    .ok()
                    .filter(|_| plain)
                    .map(|b| LocalNote::parse(&b))
                {
                    // A note the user let another replace is not used any more;
                    // it stays on disk until a cleanup removes it.
                    Some(Ok(note)) if ledger.is_local(&note) => {
                        if note.replaced_by.is_none() {
                            notes.push(note);
                        }
                    }
                    // A note from others counts only under its own file name: a
                    // copy under another name is one more note not used, never
                    // held or trusted a second time.
                    Some(Ok(note)) if file.file_stem().is_none_or(|s| *s != *note.id) => {
                        foreign += 1;
                    }
                    Some(Ok(note)) if ledger.is_trusted(&note) => {
                        if note.replaced_by.is_none() {
                            others.trusted.push(note);
                        }
                    }
                    Some(Ok(note)) => {
                        foreign += 1;
                        // With a ledger that cannot be used no answer can be
                        // saved, so no question is held.
                        if ledger_error.is_none() {
                            others.strangers.push(note);
                        }
                    }
                    Some(Err(Unreadable::Newer)) => newer += 1,
                    _ => unreadable += 1,
                }
            }
        }
        // The folder itself cannot be listed: say so, as one unreadable thing.
        Err(_) => unreadable = 1,
    }
    LocalReply::Loaded {
        pane,
        epoch,
        root: Some(Root { store, area }),
        notes,
        foreign,
        unreadable,
        newer,
        capped,
        ledger: ledger_error,
        nonce,
        weak_nonce,
        others,
    }
}

/// The most directory entries looked at in one listing; a folder with more is read
/// as if it ended there.
const LIST_CAP: usize = 4 * MAX_NOTES;

/// The note files of a store: the first `MAX_NOTES` by name, sorted, and how
/// many note names were seen (at least; the listing stops after `LIST_CAP` entries). A store
/// that does not exist yet has none.
fn note_files(store: &Path) -> io::Result<(Vec<PathBuf>, usize)> {
    plain_store(store)?;
    let dir = match fs::read_dir(store.join(STORE_DIR).join(NOTES_DIR)) {
        Ok(dir) => dir,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        Err(e) => return Err(e),
    };
    Ok(smallest_names(
        dir.filter_map(|entry| Some(entry.ok()?.path())),
    ))
}

/// The note files of a folder, as [`note_files`] gives them.
fn list_notes(notes: &Path) -> io::Result<(Vec<PathBuf>, usize)> {
    Ok(smallest_names(
        fs::read_dir(notes)?.filter_map(|entry| Some(entry.ok()?.path())),
    ))
}

/// Walks the listing once, keeping only the `MAX_NOTES` smallest names in a
/// heap: no sort or allocation over every name, and a stop at `LIST_CAP`.
fn smallest_names(entries: impl Iterator<Item = PathBuf>) -> (Vec<PathBuf>, usize) {
    let mut heap = std::collections::BinaryHeap::with_capacity(MAX_NOTES + 1);
    let (mut seen, mut looked) = (0, 0);
    for path in entries {
        looked += 1;
        if path.extension().is_some_and(|ext| ext == "json") {
            seen += 1;
            heap.push(path);
            if heap.len() > MAX_NOTES {
                heap.pop();
            }
        }
        if looked >= LIST_CAP {
            break;
        }
    }
    (heap.into_sorted_vec(), seen)
}

/// What a save made: the note id, whether the text was cut, the `.gitignore`
/// outcome and a notice.
type Saved = (
    String,
    bool,
    Option<GitignoreOutcome>,
    Option<String>,
    Option<LocalNote>,
);

/// Refuses a store whose `.lzr`, `memory` or `notes` folder is a link: what
/// is read or written through it would not be in the repository.
fn plain_store(store: &Path) -> io::Result<()> {
    let mut dir = store.to_owned();
    for part in [STORE_DIR, "memory", "notes"] {
        dir.push(part);
        if fs::symlink_metadata(&dir).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(io::Error::other(format!("{part} is a link; refused")));
        }
    }
    Ok(())
}

/// Writes one note: folder, machine id, ledger claim, then the note itself.
/// The ledger goes first, so a note on disk is never left unclaimed. Returns
/// the id, whether the text was cut and, when this save created `.lzr/`, the
/// `.gitignore` outcome.
fn save(
    data: Option<&Path>,
    root: &Root,
    new: NewNote,
    replace: Option<&Replace>,
) -> Result<Saved, Failure> {
    let data = data.ok_or_else(|| Failure::Io("private data folder unavailable".to_owned()))?;
    private_dir(data).map_err(|e| failure(&e, data))?;
    private_dir(&data.join("memory")).map_err(|e| failure(&e, data))?;
    let _lock = lock(&data.join("memory.lock")).map_err(|e| failure(&e, data))?;
    let ledger_file = ledger_path(data, &root.store);
    let existing = read_ledger(&ledger_file).map_err(|_| {
        Failure::Io("the private ledger is damaged or newer; it was left as it is".to_owned())
    })?;
    plain_store(&root.store).map_err(|e| Failure::Io(e.to_string()))?;
    let lzr = root.store.join(STORE_DIR);
    let created = !lzr.exists();
    // Before the folder exists: no untracked `.lzr/` window. Asked while there
    // are no notes, not while there is no folder: a command's run makes an
    // empty `.lzr/` for a moment.
    let ignored = (!lzr.join(NOTES_DIR).exists()).then(|| gitignore::ensure(&root.store));
    let line = ignored.as_ref().and_then(GitignoreOutcome::line);
    let rest = || -> Result<Saved, Failure> {
        let notes = lzr.join(NOTES_DIR);
        fs::create_dir_all(&notes)
            .map_err(|e| failure(&e, if created { &root.store } else { &lzr }))?;
        let (machine, notice) = machine_id(data).map_err(|e| failure(&e, data))?;
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let (cut, shown) = (new.cut, new.origin != Origin::Summary);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let id = ledger::note_id(&machine, nanos, counter, &new.text);
        let old = new
            .topic
            .as_deref()
            .and_then(|topic| note_of_topic(&notes, &existing, topic));
        let mut note = LocalNote::from_new(new, id, machine, (nanos / 1_000_000_000) as i64);
        if let Some(old) = old {
            // The same topic is the same note: it keeps its file, its birth and
            // its pin, and its text is replaced.
            (note.id, note.created, note.pinned) = (old.id, old.created, old.pinned);
        }
        let id = note.id.clone();
        let replaced = replace
            .map(|r| replaceable(&notes, &existing, r))
            .transpose()?
            .map(|(file, mut old)| {
                let at = note.created;
                let head = head_of(&old.text);
                note.supersedes = Some(Supersedes {
                    id: old.id.clone(),
                    head,
                    at,
                });
                old.replaced_by = Some(ReplacedBy { id: id.clone(), at });
                // The user confirmed it: a replaced note must be able to age out.
                old.pinned = false;
                (file, old)
            });
        let mut mine = Ledger::default();
        mine.record(&note);
        if let Some((_, old)) = &replaced {
            mine.record(old);
        }
        let merged = mine.merged(existing.clone());
        write_atomic(&ledger_file, merged.to_json().as_bytes(), 0o600)
            .map_err(|e| failure(&e, data))?;
        // A crash between the three writes leaves the ledger claiming both
        // notes: the old one still loads (replaced_by is not on disk yet), the
        // new one is a plain note, and the next question may ask again.
        let file = notes.join(format!("{id}.json"));
        write_atomic(&file, note.to_json().as_bytes(), 0o644).map_err(|e| failure(&e, &lzr))?;
        if let Some((old_file, old)) = &replaced
            && let Err(e) = write_atomic(old_file, old.to_json().as_bytes(), 0o644)
        {
            // Both notes or neither: the new file goes and the ledger it was
            // claimed in is put back.
            let _ = fs::remove_file(&file);
            let _ = write_atomic(&ledger_file, existing.to_json().as_bytes(), 0o600);
            return Err(failure(&e, &lzr));
        }
        Ok((id, cut, ignored, notice, shown.then_some(note)))
    };
    // The exclude is already changed: a failure after that still says so.
    rest().map_err(|failure| match line {
        Some(line) => Failure::AfterExclude(line, Box::new(failure)),
        None => failure,
    })
}

/// The note a replacement is about, read again under the lock: one of this
/// machine that nobody edited and nobody replaced, and a pinned one only with
/// the user's confirmation. Anything else writes nothing.
fn replaceable(
    notes: &Path,
    ledger: &Ledger,
    replace: &Replace,
) -> Result<(PathBuf, LocalNote), Failure> {
    let changed =
        || Failure::Io("the note to replace changed or is gone; nothing was saved".into());
    let file = notes.join(format!("{}.json", replace.id));
    let plain = replace
        .id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-');
    let old = (plain && fs::symlink_metadata(&file).is_ok_and(|m| m.is_file()))
        .then(|| read_regular(&file, NOTE_CAP).ok())
        .flatten()
        .and_then(|bytes| LocalNote::parse(&bytes).ok())
        .filter(|n| n.id == replace.id && ledger.is_local(n) && n.replaced_by.is_none())
        .ok_or_else(changed)?;
    if old.pinned && !replace.confirmed_pinned {
        return Err(Failure::Io(
            "the note to replace is pinned and was not confirmed; nothing was saved".into(),
        ));
    }
    Ok((file, old))
}

/// Runs a pin, unpin or delete to its reply.
fn act_on(
    data: Option<&Path>,
    pane: PaneId,
    root: &Root,
    id: String,
    change: Change,
) -> LocalReply {
    match change_note(data, root, &id, change) {
        Ok(notice) => LocalReply::Changed {
            pane,
            id,
            change,
            store: root.store.clone(),
            notice,
        },
        Err(reason) => LocalReply::NoteFailed {
            pane,
            id,
            store: root.store.clone(),
            change,
            reason,
        },
    }
}

/// Pins, unpins or deletes one note. Only a note of this machine that nobody
/// edited (the ledger vouches for it) is touched, and only when the file name
/// and the note's `id` agree: the others belong to the repository, and a
/// delete there would dirty it. A pin writes the ledger first, like a save, so
/// a note on disk is never left unclaimed; if the note write then fails, the
/// old ledger is written back, so the note stays trusted and unchanged (and
/// the error says so if that rollback fails too). A delete removes the file
/// first; a failed ledger rewrite afterwards leaves an inert entry and comes
/// back as a notice.
fn change_note(
    data: Option<&Path>,
    root: &Root,
    id: &str,
    change: Change,
) -> Result<Option<String>, String> {
    let data = data.ok_or("private data folder unavailable")?;
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("that is not a note id".to_owned());
    }
    let io = |e: io::Error| e.to_string();
    private_dir(&data.join("memory")).map_err(io)?;
    let _lock = lock(&data.join("memory.lock")).map_err(io)?;
    let ledger_file = ledger_path(data, &root.store);
    let mut ledger = read_ledger(&ledger_file)
        .map_err(|_| "the private ledger is damaged or newer; it was left as it is")?;
    plain_store(&root.store).map_err(io)?;
    let file = root
        .store
        .join(STORE_DIR)
        .join(NOTES_DIR)
        .join(format!("{id}.json"));
    let mut note = fs::symlink_metadata(&file)
        .is_ok_and(|m| m.is_file())
        .then(|| read_regular(&file, NOTE_CAP).ok())
        .flatten()
        .and_then(|bytes| LocalNote::parse(&bytes).ok())
        .ok_or(crate::core::ai::memory::local::port::NOTE_GONE)?;
    if note.id != id {
        // A copy under another name: it is another note's content, so
        // acting on this file would act on the wrong note.
        return Err("the file holds another note's id".to_owned());
    }
    if !ledger.is_local(&note) {
        return Err("the note was not made on this machine, or was edited".to_owned());
    }
    if change == Change::Deleted {
        fs::remove_file(&file).map_err(io)?;
        // The file is gone, which is what was asked: an entry the ledger
        // keeps for it is inert, so a failed rewrite is not an error.
        ledger.own.remove(id);
        // The user confirmed this delete, so its copy in engram goes too.
        mirror::forget(&mut ledger, id);
        let kept = write_atomic(&ledger_file, ledger.to_json().as_bytes(), 0o600).is_err();
        return Ok(kept.then(|| "its ledger entry could not be removed".to_owned()));
    }
    let old_ledger = ledger.clone();
    note.pinned = change == Change::Pinned;
    ledger.record(&note);
    write_atomic(&ledger_file, ledger.to_json().as_bytes(), 0o600).map_err(io)?;
    if let Err(e) = write_atomic(&file, note.to_json().as_bytes(), 0o644) {
        // The ledger already holds the new hash: put the old one back, or the
        // note on disk would read as edited and drop out of the panel.
        return Err(
            match write_atomic(&ledger_file, old_ledger.to_json().as_bytes(), 0o600) {
                Ok(()) => e.to_string(),
                Err(back) => format!(
                    "{e}; the ledger could not be put back ({back}), so the note may read as edited"
                ),
            },
        );
    }
    Ok(None)
}

/// Runs `step` on the store's notes and ledger, under the lock that makes a
/// claim hold against a second lazarobox, and writes what it changed before the
/// plan is told. It says nothing when it cannot: the local memory is not
/// affected, and engram is tried again later.
fn mirror_reply(
    data: Option<&Path>,
    pane: PaneId,
    root: &Root,
    step: impl FnOnce(&[LocalNote], &mut Ledger, u64) -> mirror::Plan,
) -> LocalReply {
    let run = || -> Option<(mirror::Plan, Vec<String>, Vec<i64>)> {
        let data = data?;
        let ledger_file = ledger_path(data, &root.store);
        // Nothing was ever saved here: nothing to create.
        fs::symlink_metadata(&ledger_file).ok()?;
        let _lock = lock(&data.join("memory.lock")).ok()?;
        let mut ledger = read_ledger(&ledger_file).ok()?;
        let notes: Vec<LocalNote> = note_files(&root.store)
            .ok()?
            .0
            .iter()
            .filter(|file| fs::symlink_metadata(file).is_ok_and(|m| m.is_file()))
            .filter_map(|file| {
                let note = LocalNote::parse(&read_regular(file, NOTE_CAP).ok()?).ok()?;
                file.file_stem()
                    .is_some_and(|s| *s == *note.id)
                    .then_some(note)
            })
            .collect();
        let before = ledger.clone();
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        let plan = step(&notes, &mut ledger, now);
        if ledger != before {
            write_atomic(&ledger_file, ledger.to_json().as_bytes(), 0o600).ok()?;
        }
        let titles = ledger.mirrored.values().map(|m| m.title.clone()).collect();
        Some((plan, titles, mirror::stuck(&ledger)))
    };
    let (plan, titles, stuck) = run().unwrap_or_default();
    LocalReply::Mirror {
        pane,
        store: root.store.clone(),
        plan,
        titles,
        stuck,
    }
}

/// Remembers the answer about notes from others in the private ledger. A yes
/// trusts exactly `notes`, by id and content hash, so a note that changes
/// later is asked about again; a no forgets what was trusted. A damaged or
/// newer ledger is left as it is.
fn remember_trust(
    data: Option<&Path>,
    root: &Root,
    answer: bool,
    notes: &[LocalNote],
) -> Result<(), String> {
    let data = data.ok_or("private data folder unavailable")?;
    let io = |e: io::Error| e.to_string();
    private_dir(&data.join("memory")).map_err(io)?;
    let _lock = lock(&data.join("memory.lock")).map_err(io)?;
    let ledger_file = ledger_path(data, &root.store);
    let mut ledger = read_ledger(&ledger_file)
        .map_err(|_| "the private ledger is damaged or newer; it was left as it is")?;
    ledger.trust = Some(answer);
    if answer {
        for note in notes {
            ledger
                .trusted
                .insert(note.id.clone(), ledger::content_hash(note));
        }
    } else {
        ledger.trusted.clear();
    }
    write_atomic(&ledger_file, ledger.to_json().as_bytes(), 0o600).map_err(io)
}

/// Removes the duplicate, stale and replaced notes of this machine (D10), under the
/// same lock, ledger and path rules as a delete: only a note the ledger
/// vouches for, in a file named by its own id, is touched. Returns the ids
/// removed and a notice for what could not be finished.
fn clean_up(
    data: Option<&Path>,
    home: Option<&Path>,
    root: &Root,
    cwd: &str,
) -> Result<(Vec<String>, Option<String>), String> {
    let data = data.ok_or("private data folder unavailable")?;
    let io = |e: io::Error| e.to_string();
    private_dir(&data.join("memory")).map_err(io)?;
    let _lock = lock(&data.join("memory.lock")).map_err(io)?;
    let ledger_file = ledger_path(data, &root.store);
    let mut ledger = read_ledger(&ledger_file)
        .map_err(|_| "the private ledger is damaged or newer; it was left as it is")?;
    let (files, seen) = note_files(&root.store).map_err(io)?;
    let checked = files.len();
    let mine: Vec<(PathBuf, LocalNote)> = files
        .into_iter()
        .filter(|file| fs::symlink_metadata(file).is_ok_and(|m| m.is_file()))
        .filter_map(|file| {
            let note = LocalNote::parse(&read_regular(&file, NOTE_CAP).ok()?).ok()?;
            let named = file.file_stem().is_some_and(|s| *s == *note.id);
            (named && ledger.is_local(&note)).then_some((file, note))
        })
        .collect();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let notes: Vec<LocalNote> = mine.iter().map(|(_, note)| note.clone()).collect();
    // A path is gone only where it is gone under the store and under the work
    // root of the chat (a linked worktree or a sparse checkout may hold it).
    let mut roots = vec![root.store.clone()];
    if let Some((_, work)) = workspace::memory_root(Path::new(cwd), home)
        && work != root.store
    {
        roots.push(work);
    }
    let partial = checkout_is_partial(&root.store);
    let gone = |path: &str| !partial && roots.iter().all(|r| definitely_gone(r, path));
    let doomed: Vec<String> = cleanup::plan(&notes, now, &gone)
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    let (mut removed, mut stuck) = (Vec::new(), 0);
    for (file, note) in mine.iter().filter(|(_, n)| doomed.contains(&n.id)) {
        match fs::remove_file(file) {
            Ok(()) => removed.push(note.id.clone()),
            Err(_) => stuck += 1,
        }
    }
    let mut notice = Vec::new();
    if seen > checked {
        notice.push(format!("only the first {checked} notes were checked"));
    }
    if partial {
        notice.push("stale notes kept: sparse checkout or several worktrees".to_owned());
    }
    if stuck > 0 {
        notice.push(format!("{stuck} could not be removed"));
    }
    if !removed.is_empty() {
        removed.iter().for_each(|id| drop(ledger.own.remove(id)));
        if write_atomic(&ledger_file, ledger.to_json().as_bytes(), 0o600).is_err() {
            notice.push("their ledger entries could not be removed".to_owned());
        }
    }
    Ok((removed, (!notice.is_empty()).then(|| notice.join("; "))))
}

/// Whether a folder missing from this checkout may still be there in another:
/// a sparse checkout leaves folders out, and a note may come from a linked
/// worktree on another branch. Anything unreadable counts as yes: the stale
/// rule then stays off.
fn checkout_is_partial(store: &Path) -> bool {
    let git = store.join(".git");
    if !fs::symlink_metadata(&git).is_ok_and(|m| m.is_dir()) {
        return true;
    }
    let unsure = |e: &io::Error| e.kind() != ErrorKind::NotFound;
    let worktrees = match fs::read_dir(git.join("worktrees")) {
        Ok(mut dir) => dir.next().is_some(),
        Err(e) => unsure(&e),
    };
    let sparse_file = match read_regular(&git.join("info/sparse-checkout"), 1 << 20) {
        Ok(bytes) => bytes.iter().any(|b| !b.is_ascii_whitespace()),
        Err(ReadError::Missing) => false,
        Err(_) => true,
    };
    let sparse_config = match read_regular(&git.join("config"), 1 << 20) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).lines().any(|line| {
            let line: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            line.eq_ignore_ascii_case("sparsecheckout=true")
        }),
        Err(ReadError::Missing) => false,
        Err(_) => true,
    };
    worktrees || sparse_file || sparse_config
}

/// Whether `path` (relative to `root`) is certainly not there: every step of
/// the walk from `root` is a real folder until one says `NotFound`. A link, a
/// permission or IO error, a file where a folder should be, or a path that
/// does not stay inside `root` is unsure, which counts as not gone. A delete
/// rests on this, so it never takes "cannot tell" for "gone".
fn definitely_gone(root: &Path, path: &str) -> bool {
    let parts: Vec<Component> = Path::new(path)
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    if parts.is_empty() || !parts.iter().all(|c| matches!(c, Component::Normal(_))) {
        return false;
    }
    let mut at = root.to_owned();
    for part in parts {
        at.push(part);
        match fs::symlink_metadata(&at) {
            Err(e) if e.kind() == ErrorKind::NotFound => return true,
            Ok(meta) if meta.is_dir() => {}
            _ => return false,
        }
    }
    false
}

/// The note of this machine under `topic`, if one was saved: the upsert key.
fn note_of_topic(notes: &Path, ledger: &Ledger, topic: &str) -> Option<LocalNote> {
    let (files, _) = list_notes(notes).ok()?;
    files.into_iter().find_map(|file| {
        let bytes = read_regular(&file, NOTE_CAP).ok()?;
        let note = LocalNote::parse(&bytes).ok()?;
        (note.topic.as_deref() == Some(topic) && ledger.is_local(&note)).then_some(note)
    })
}

/// A write error as a typed failure: a permission or read-only error names
/// the folder `at`.
fn failure(error: &io::Error, at: &Path) -> Failure {
    match error.kind() {
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            Failure::ReadOnly(at.to_string_lossy().into_owned())
        }
        _ => Failure::Io(error.to_string()),
    }
}

/// The ledger file of a store, keyed by its real path so a link to the
/// repository finds the same ledger.
fn ledger_path(data: &Path, store: &Path) -> PathBuf {
    let real = fs::canonicalize(store).unwrap_or_else(|_| store.to_owned());
    data.join("memory").join(ledger::ledger_name(&real))
}

/// The ledger at `path`. A missing one is empty; a damaged or newer one is an
/// error, so it is said and never written over.
fn read_ledger(path: &Path) -> Result<Ledger, LedgerError> {
    match read_regular(path, LEDGER_CAP) {
        Err(ReadError::Missing) => Ok(Ledger::default()),
        Err(_) => Err(LedgerError::Damaged),
        Ok(bytes) => String::from_utf8(bytes)
            .map_err(|_| LedgerError::Damaged)
            .and_then(|text| Ledger::parse(&text)),
    }
}

/// This machine's id, made on the first save. An id that exists but cannot
/// be used is made again, and the notice says so. Another process may make
/// it first, so a few tries are made; then it is an error, never a loop.
fn machine_id(data: &Path) -> io::Result<(String, Option<String>)> {
    let file = data.join("machine-id");
    for _ in 0..3 {
        let damaged = match read_regular(&file, 64) {
            Ok(bytes) => {
                let id = String::from_utf8_lossy(&bytes).trim().to_owned();
                if id.starts_with("m-") && id.len() == 18 {
                    return Ok((id, None));
                }
                true
            }
            Err(ReadError::Missing) => false,
            Err(_) => true,
        };
        let mut seed = vec![0u8; 16];
        let random = fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut seed));
        if random.is_err() {
            let now = SystemTime::now().duration_since(UNIX_EPOCH);
            seed = format!("{now:?}-{}", std::process::id()).into_bytes();
        }
        let id = ledger::machine_id(&seed);
        let line = format!("{id}\n");
        if damaged {
            write_atomic(&file, line.as_bytes(), 0o600)?;
            let notice = "memory: the machine id could not be read and was made again";
            return Ok((id, Some(notice.to_owned())));
        }
        let created = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&file)
            .and_then(|mut f| f.write_all(line.as_bytes()));
        match created {
            Ok(()) => return Ok((id, None)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("the machine id cannot be created"))
}

/// Creates `dir` for the owner only; a folder that already exists with wider
/// permissions is tightened, because it holds the private ledger.
fn private_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    if fs::metadata(dir)?.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// How long a lock is waited for.
const LOCK_WAIT: Duration = Duration::from_secs(2);

/// An exclusive lock on `path`, held until the returned file is dropped, so
/// two lazarobox instances never interleave a read-merge-write. The open
/// never follows a link and refuses anything but a regular file; the wait is
/// bounded: past [`LOCK_WAIT`] it is a `TimedOut` error.
fn lock(path: &Path) -> io::Result<fs::File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("the lock is not a regular file"));
    }
    let deadline = Instant::now() + LOCK_WAIT;
    loop {
        // SAFETY: the descriptor is open for as long as `file` lives.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(file);
        }
        let error = io::Error::last_os_error();
        if !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) {
            return Err(error);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                ErrorKind::TimedOut,
                "locked by another process",
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Writes `bytes` to `path` without ever leaving it half written: a temp file
/// in the same folder, synced, then renamed over it.
fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    #[cfg(test)]
    if FAIL_WRITE.with(|f| f.borrow().as_deref() == Some(path)) {
        return Err(io::Error::other("injected"));
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}-{unique}.tmp", std::process::id()));
    let written = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
thread_local! {
    /// A path whose next writes fail, to test a rollback.
    static FAIL_WRITE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt};

    use super::*;
    use crate::core::{
        ai::chat::engine::CallId,
        ai::memory::local::{
            gitignore::GitignoreOutcome,
            ledger::LedgerError,
            note::{NewNote, Origin},
            port::{Failure, ModelCall, Root},
        },
        layout::PaneId,
    };

    const PANE: PaneId = PaneId::FIRST;

    /// Permissions do not bind root: the read-only tests skip there.
    fn is_root() -> bool {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() == 0 }
    }

    /// A repository, its data folder and the helpers to drive the thread's
    /// `handle` the way the app does.
    struct Rig {
        _tmp: tempfile::TempDir,
        repo: PathBuf,
        data: PathBuf,
    }

    impl Rig {
        fn new() -> Rig {
            let tmp = tempfile::tempdir().unwrap();
            let repo = tmp.path().join("repo");
            fs::create_dir_all(repo.join(".git")).unwrap();
            fs::create_dir_all(repo.join("frontend")).unwrap();
            let data = tmp.path().join("data");
            fs::create_dir_all(&data).unwrap();
            Rig {
                _tmp: tmp,
                repo,
                data,
            }
        }

        /// A linked worktree of the repository, laid out like `git worktree
        /// add`: a `.git` file, and `commondir` and the backlink in its git
        /// folder.
        fn linked_worktree(&self) -> PathBuf {
            let gitdir = self.repo.join(".git/worktrees/wt");
            fs::create_dir_all(&gitdir).unwrap();
            let wt = self._tmp.path().join("wt");
            fs::create_dir_all(wt.join("a")).unwrap();
            fs::write(gitdir.join("commondir"), "../..\n").unwrap();
            let back = wt.join(".git");
            fs::write(gitdir.join("gitdir"), format!("{}\n", back.display())).unwrap();
            fs::write(&back, format!("gitdir: {}\n", gitdir.display())).unwrap();
            wt
        }

        fn ledger_file(&self) -> PathBuf {
            fs::read_dir(self.data.join("memory"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path()
        }

        fn notes_dir(&self) -> PathBuf {
            self.repo.join(".lzr/memory/notes")
        }

        fn load(&self, cwd: &Path) -> LocalReply {
            handle(
                Some(&self.data),
                None,
                LocalCmd::Load {
                    pane: PANE,
                    epoch: 3,
                    cwd: cwd.to_string_lossy().into_owned(),
                },
            )
        }

        fn root(&self) -> Root {
            Root {
                store: self.repo.clone(),
                area: ".".into(),
            }
        }

        fn save(&self, text: &str) -> LocalReply {
            let note = NewNote::new("decision", ".", text, Origin::User).unwrap();
            handle(
                Some(&self.data),
                None,
                LocalCmd::Save {
                    pane: PANE,
                    root: self.root(),
                    note,
                },
            )
        }

        fn remember(&self, note: NewNote, root: Root) -> LocalReply {
            self.remember_replacing(note, root, None)
        }

        fn remember_replacing(
            &self,
            note: NewNote,
            root: Root,
            replace: Option<Replace>,
        ) -> LocalReply {
            handle(
                Some(&self.data),
                None,
                LocalCmd::Remember {
                    pane: PANE,
                    root,
                    note,
                    call: ModelCall {
                        turn: 4,
                        call: CallId(9),
                    },
                    replace,
                },
            )
        }

        fn save_topic(&self, text: &str, topic: &str) -> LocalReply {
            let mut note = NewNote::new("discovery", ".", text, Origin::Summary).unwrap();
            note.topic = Some(topic.to_owned());
            handle(
                Some(&self.data),
                None,
                LocalCmd::Save {
                    pane: PANE,
                    root: self.root(),
                    note,
                },
            )
        }

        fn counts(&self) -> (usize, usize, usize, usize) {
            match self.load(&self.repo) {
                LocalReply::Loaded {
                    notes,
                    foreign,
                    unreadable,
                    newer,
                    ..
                } => (notes.len(), foreign, unreadable, newer),
                other => panic!("{other:?}"),
            }
        }
    }

    // Model saves (S4a'): the reply names the call and carries the note as
    // written, refs included, so the chats on the store can show it.
    // A run of a command makes an empty `.lzr/` for a moment: the first note
    // saved then still has to leave it out of git.
    #[test]
    fn an_empty_lzr_folder_still_gets_the_local_exclude() {
        let rig = Rig::new();
        fs::create_dir(rig.repo.join(".lzr")).unwrap();
        rig.save("a private note");
        assert!(exclude_of(&rig).contains(".lzr/\n"));
    }

    #[test]
    fn a_model_save_answers_with_its_call_and_the_note_as_written() {
        let rig = Rig::new();
        let mut note = NewNote::new("bugfix", "src", "fixed the race", Origin::Model).unwrap();
        note.refs = vec!["src/a.rs".into()];
        let LocalReply::Remembered {
            pane,
            call,
            store,
            note,
            ..
        } = rig.remember(note, rig.root())
        else {
            panic!("not remembered");
        };
        assert_eq!(pane, PANE);
        assert_eq!((call.turn, call.call), (4, CallId(9)));
        assert_eq!(store, rig.repo);
        assert_eq!(
            (note.origin, note.refs.clone()),
            (Origin::Model, vec!["src/a.rs".to_owned()])
        );
        let on_disk =
            fs::read_to_string(rig.notes_dir().join(format!("{}.json", note.id))).unwrap();
        assert!(
            on_disk.contains("\"origin\":\"model\"") || on_disk.contains("\"origin\": \"model\""),
            "{on_disk}"
        );
        assert!(on_disk.contains("src/a.rs"));
        assert_eq!(
            rig.counts().0,
            1,
            "this machine made it: the next load trusts it"
        );
    }

    fn own_model_note(rig: &Rig, text: &str) -> String {
        let note = NewNote::new("decision", ".", text, Origin::Model).unwrap();
        match rig.remember(note, rig.root()) {
            LocalReply::Remembered { note, .. } => note.id,
            other => panic!("{other:?}"),
        }
    }

    fn replace_with(rig: &Rig, old: &str, confirmed_pinned: bool) -> LocalReply {
        let new =
            NewNote::new("decision", ".", "never use Axum, use Actix", Origin::Model).unwrap();
        let replace = Replace {
            id: old.to_owned(),
            confirmed_pinned,
        };
        rig.remember_replacing(new, rig.root(), Some(replace))
    }

    fn on_disk(rig: &Rig, id: &str) -> LocalNote {
        LocalNote::parse(&fs::read(rig.notes_dir().join(format!("{id}.json"))).unwrap()).unwrap()
    }

    // Conflicts (#926): the yes of the user writes both notes under one lock.
    #[test]
    fn a_replacement_links_both_notes_and_the_next_load_holds_only_the_new_one() {
        let rig = Rig::new();
        let old = own_model_note(&rig, "use Axum");
        let LocalReply::Remembered { note, replaced, .. } = replace_with(&rig, &old, false) else {
            panic!("not replaced");
        };
        assert_eq!(replaced.as_deref(), Some(old.as_str()));
        let sup = note.supersedes.clone().unwrap();
        assert_eq!(
            (sup.id.as_str(), sup.head.as_str()),
            (old.as_str(), "use Axum")
        );
        let gone = on_disk(&rig, &old).replaced_by.unwrap();
        assert_eq!((gone.id, gone.at), (note.id.clone(), sup.at));
        let LocalReply::Loaded { notes, foreign, .. } = rig.load(&rig.repo) else {
            panic!("not loaded");
        };
        assert_eq!(foreign, 0, "the ledger vouches for both files");
        assert_eq!(
            notes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(),
            [note.id.as_str()]
        );
    }

    #[test]
    fn replacing_a_multi_line_note_keeps_the_new_one_local_after_a_reload() {
        let rig = Rig::new();
        let note =
            NewNote::new("decision", ".", "use Axum\n\tfor the server", Origin::Model).unwrap();
        let LocalReply::Remembered { note, .. } = rig.remember(note, rig.root()) else {
            panic!("not saved");
        };
        let LocalReply::Remembered { note: new, .. } = replace_with(&rig, &note.id, false) else {
            panic!("not replaced");
        };
        let LocalReply::Loaded { notes, foreign, .. } = rig.load(&rig.repo) else {
            panic!("not loaded");
        };
        assert_eq!(foreign, 0);
        assert_eq!(
            notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
            [new.id]
        );
    }

    #[test]
    fn a_failed_write_of_the_old_note_leaves_no_new_file_and_the_ledger_as_it_was() {
        let rig = Rig::new();
        let old = own_model_note(&rig, "use Axum");
        let before = fs::read_to_string(rig.ledger_file()).unwrap();
        let files = |rig: &Rig| fs::read_dir(rig.notes_dir()).unwrap().count();
        let old_file = rig.notes_dir().join(format!("{old}.json"));
        FAIL_WRITE.with(|f| *f.borrow_mut() = Some(old_file));
        let reply = replace_with(&rig, &old, false);
        FAIL_WRITE.with(|f| *f.borrow_mut() = None);
        assert!(
            matches!(reply, LocalReply::RememberFailed { .. }),
            "{reply:?}"
        );
        assert_eq!(files(&rig), 1, "the new file is gone");
        assert_eq!(fs::read_to_string(rig.ledger_file()).unwrap(), before);
        assert_eq!(
            rig.counts(),
            (1, 0, 0, 0),
            "the old note is still local and live"
        );
    }

    #[test]
    fn a_pinned_note_needs_the_confirmation_and_is_unpinned_when_replaced() {
        let rig = Rig::new();
        let old = own_model_note(&rig, "use Axum");
        edit_note(&rig, &old, true, |n| n.pinned = true);
        let refused = replace_with(&rig, &old, false);
        assert!(
            matches!(refused, LocalReply::RememberFailed { .. }),
            "{refused:?}"
        );
        assert!(
            refused.lines()[0].contains("pinned"),
            "{:?}",
            refused.lines()
        );
        assert_eq!(rig.counts().0, 1, "nothing was written");
        assert!(matches!(
            replace_with(&rig, &old, true),
            LocalReply::Remembered { .. }
        ));
        assert!(!on_disk(&rig, &old).pinned);
    }

    #[test]
    fn a_replacement_of_a_note_that_changed_writes_nothing() {
        let rig = Rig::new();
        let edited = own_model_note(&rig, "use Axum");
        edit_note(&rig, &edited, false, |n| n.text = "edited".to_owned());
        let again = own_model_note(&rig, "use Rocket");
        assert!(matches!(
            replace_with(&rig, &again, false),
            LocalReply::Remembered { .. }
        ));
        for old in [edited.as_str(), again.as_str(), "n-missing"] {
            let reply = replace_with(&rig, old, false);
            assert!(
                matches!(reply, LocalReply::RememberFailed { .. }),
                "{old}: {reply:?}"
            );
        }
        assert_eq!(rig.counts(), (1, 1, 0, 0));
    }

    #[test]
    fn a_cleanup_removes_a_note_replaced_over_30_days_ago_only() {
        let rig = Rig::new();
        let (old, young) = (
            own_model_note(&rig, "use Axum"),
            own_model_note(&rig, "use Rocket"),
        );
        for (id, at) in [(&old, 1), (&young, i64::MAX / 2)] {
            edit_note(&rig, id, true, |n| {
                n.replaced_by = Some(ReplacedBy {
                    id: "n-new".into(),
                    at,
                })
            });
        }
        assert_eq!(removed(clean(&rig)), [old]);
        assert!(rig.notes_dir().join(format!("{young}.json")).exists());
    }

    #[test]
    fn a_model_save_that_fails_answers_with_its_call() {
        let rig = Rig::new();
        let blocked = rig.repo.join(".lzr");
        fs::write(&blocked, "not a folder").unwrap();
        let note = NewNote::new("bugfix", ".", "x", Origin::Model).unwrap();
        let reply = rig.remember(note, rig.root());
        assert!(
            matches!(&reply, LocalReply::RememberFailed { call, .. } if call.call == CallId(9)),
            "{reply:?}"
        );
    }

    #[test]
    fn each_load_has_its_own_nonce() {
        let rig = Rig::new();
        let nonce = |rig: &Rig| match rig.load(&rig.repo) {
            LocalReply::Loaded { nonce, .. } => nonce,
            other => panic!("{other:?}"),
        };
        let (a, b) = (nonce(&rig), nonce(&rig));
        assert_eq!((a.len(), b.len()), (32, 32));
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()), "{a}");
        assert_ne!(a, b);
    }

    #[test]
    fn a_load_without_a_repository_has_a_nonce_too() {
        let rig = Rig::new();
        let plain = rig.data.join("plain");
        fs::create_dir_all(&plain).unwrap();
        let LocalReply::Loaded { nonce, .. } = rig.load(&plain) else {
            panic!("not loaded");
        };
        assert_eq!(nonce.len(), 32);
    }

    #[test]
    fn without_randomness_the_time_the_process_and_a_counter_still_differ() {
        let a = nonce_from_clock(1, 7, 0);
        assert_eq!(a, nonce_from_clock(1, 7, 0));
        assert_ne!(a, nonce_from_clock(1, 7, 1), "counter");
        assert_ne!(a, nonce_from_clock(2, 7, 0), "time");
        assert_ne!(a, nonce_from_clock(1, 8, 0), "process");
        assert_eq!(a.len(), 32);
    }

    #[test]
    fn a_weak_nonce_is_marked_only_without_a_random_source() {
        let (strong, weak) = nonce_of(Some([7; 16]), 1, 2, 3);
        assert!(!weak);
        assert_eq!(strong, ledger::nonce(&[7; 16]));
        let (fallback, weak) = nonce_of(None, 1, 2, 3);
        assert!(weak);
        assert_eq!(fallback, nonce_from_clock(1, 2, 3));
    }

    #[test]
    fn a_save_with_a_topic_replaces_the_note_of_that_topic() {
        let rig = Rig::new();
        let LocalReply::Saved { id: first, .. } = rig.save_topic("one", "chat/1-2/summary") else {
            panic!("not saved");
        };
        let LocalReply::Saved { id: second, .. } = rig.save_topic("two", "chat/1-2/summary") else {
            panic!("not saved");
        };
        assert_eq!(first, second);
        // Another topic, and a note without one, are other notes.
        rig.save_topic("three", "chat/9-9/summary");
        rig.save("plain");
        let LocalReply::Loaded { notes, .. } = rig.load(&rig.repo) else {
            panic!("not loaded");
        };
        let mut texts: Vec<&str> = notes.iter().map(|n| n.text.as_str()).collect();
        texts.sort_unstable();
        assert_eq!(texts, ["plain", "three", "two"], "all trusted: ledger kept");
    }

    /// Rewrites the file of note `id` as `edit` changes it, and records it in
    /// the ledger when `trusted`, like a save would.
    fn edit_note(rig: &Rig, id: &str, trusted: bool, edit: impl FnOnce(&mut LocalNote)) {
        let file = rig.notes_dir().join(format!("{id}.json"));
        let mut note = LocalNote::parse(&fs::read(&file).unwrap()).unwrap();
        edit(&mut note);
        fs::write(&file, note.to_json()).unwrap();
        if trusted {
            let mut ledger = read_ledger(&rig.ledger_file()).unwrap();
            ledger.record(&note);
            fs::write(rig.ledger_file(), ledger.to_json()).unwrap();
        }
    }

    #[test]
    fn an_upsert_keeps_the_birth_and_the_pin() {
        let rig = Rig::new();
        let LocalReply::Saved { id, .. } = rig.save_topic("one", "chat/1-2/summary") else {
            panic!("not saved");
        };
        edit_note(&rig, &id, true, |n| (n.created, n.pinned) = (5, true));
        rig.save_topic("two", "chat/1-2/summary");
        let LocalReply::Loaded { notes, .. } = rig.load(&rig.repo) else {
            panic!("not loaded");
        };
        let [note] = notes.as_slice() else {
            panic!("{notes:?}");
        };
        assert_eq!(
            (note.text.as_str(), note.created, note.pinned),
            ("two", 5, true)
        );
        assert!(note.updated > 5);
    }

    #[test]
    fn a_hand_edited_note_of_the_same_topic_is_not_overwritten() {
        let rig = Rig::new();
        let LocalReply::Saved { id, .. } = rig.save_topic("one", "chat/1-2/summary") else {
            panic!("not saved");
        };
        edit_note(&rig, &id, false, |n| n.text = "edited by hand".into());
        let LocalReply::Saved { id: other, .. } = rig.save_topic("two", "chat/1-2/summary") else {
            panic!("not saved");
        };
        assert_ne!(id, other);
        let kept = fs::read_to_string(rig.notes_dir().join(format!("{id}.json"))).unwrap();
        assert!(kept.contains("edited by hand"));
    }

    #[test]
    fn a_saved_flag_is_written_to_the_note() {
        let rig = Rig::new();
        let mut note = NewNote::new("decision", ".", "x", Origin::User).unwrap();
        note.flags = vec!["instruction-like".to_owned()];
        let cmd = LocalCmd::Save {
            pane: PANE,
            root: rig.root(),
            note,
        };
        handle(Some(&rig.data), None, cmd);
        let LocalReply::Loaded { notes, .. } = rig.load(&rig.repo) else {
            panic!("not loaded");
        };
        assert_eq!(notes[0].flags, ["instruction-like"]);
    }

    #[test]
    fn the_store_folder_exists_only_after_the_first_save() {
        let rig = Rig::new();
        assert_eq!(rig.counts(), (0, 0, 0, 0));
        assert!(!rig.repo.join(".lzr").exists());
        assert!(matches!(rig.save("use Axum"), LocalReply::Saved { .. }));
        assert!(rig.notes_dir().is_dir());
        assert_eq!(rig.counts(), (1, 0, 0, 0));
    }

    #[test]
    fn a_load_replies_with_the_root_the_area_and_the_epoch() {
        let rig = Rig::new();
        let LocalReply::Loaded {
            pane, epoch, root, ..
        } = rig.load(&rig.repo.join("frontend"))
        else {
            panic!("not loaded");
        };
        assert_eq!((pane, epoch), (PANE, 3));
        assert_eq!(
            root,
            Some(Root {
                store: rig.repo.canonicalize().unwrap(),
                area: "frontend".into()
            })
        );
    }

    #[test]
    fn a_folder_outside_git_loads_nothing_and_writes_nothing() {
        let rig = Rig::new();
        let plain = rig._tmp.path().join("plain");
        fs::create_dir_all(&plain).unwrap();
        let LocalReply::Loaded { root, notes, .. } = rig.load(&plain) else {
            panic!("not loaded");
        };
        assert!(root.is_none() && notes.is_empty());
        assert_eq!(fs::read_dir(&plain).unwrap().count(), 0);
        assert_eq!(fs::read_dir(&rig.data).unwrap().count(), 0);
    }

    #[test]
    fn invalid_files_are_skipped_counted_and_left_byte_identical() {
        let rig = Rig::new();
        for i in 0..8 {
            rig.save(&format!("note {i}"));
        }
        let bad = [
            ("a.json", "{ not json".to_owned()),
            (
                "b.json",
                "<<<<<<< HEAD\n{}\n=======\n>>>>>>> x\n".to_owned(),
            ),
        ];
        for (name, text) in &bad {
            fs::write(rig.notes_dir().join(name), text).unwrap();
        }
        assert_eq!(rig.counts(), (8, 0, 2, 0));
        for (name, text) in &bad {
            assert_eq!(
                &fs::read_to_string(rig.notes_dir().join(name)).unwrap(),
                text
            );
        }
    }

    #[test]
    fn a_huge_binary_file_is_skipped_without_being_read_whole() {
        let rig = Rig::new();
        rig.save("one");
        fs::write(rig.notes_dir().join("big.json"), vec![0u8; 5 * 1024 * 1024]).unwrap();
        assert_eq!(rig.counts(), (1, 0, 1, 0));
    }

    #[test]
    fn notes_made_by_a_newer_version_are_counted_apart_and_never_rewritten() {
        let rig = Rig::new();
        rig.save("one");
        let text = r#"{"v":2,"id":"n-new","kind":"config","text":"t"}"#;
        fs::write(rig.notes_dir().join("n-new.json"), text).unwrap();
        assert_eq!(rig.counts(), (1, 0, 0, 1));
        assert_eq!(
            fs::read_to_string(rig.notes_dir().join("n-new.json")).unwrap(),
            text
        );
    }

    #[test]
    fn a_leftover_partial_write_is_not_a_note_and_the_old_notes_stay() {
        let rig = Rig::new();
        rig.save("kept");
        fs::write(rig.notes_dir().join(".n-1.json.tmp"), "{\"v\":1,\"id\":").unwrap();
        assert_eq!(rig.counts(), (1, 0, 0, 0));
        rig.save("second");
        assert_eq!(rig.counts(), (2, 0, 0, 0));
    }

    #[test]
    fn a_note_added_by_hand_or_edited_outside_is_foreign() {
        let rig = Rig::new();
        rig.save("mine");
        rig.save("also mine");
        let hand = r#"{"v":1,"id":"n-handmade","kind":"config","text":"hi","machine":"m-x"}"#;
        fs::write(rig.notes_dir().join("n-handmade.json"), hand).unwrap();
        assert_eq!(rig.counts(), (2, 1, 0, 0));
        let first = fs::read_dir(rig.notes_dir())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name().is_some_and(|n| {
                    n.to_string_lossy().starts_with("n-")
                        && !n.to_string_lossy().contains("handmade")
                })
            })
            .unwrap();
        let text = fs::read_to_string(&first).unwrap();
        fs::write(&first, text.replace("mine", "theirs")).unwrap();
        assert_eq!(rig.counts(), (1, 2, 0, 0));
    }

    #[test]
    fn two_writers_do_not_drop_each_others_ledger_entries() {
        let rig = Rig::new();
        rig.save("a");
        // A second instance wrote its own entry meanwhile.
        let ledger = fs::read_dir(rig.data.join("memory"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let mut text = fs::read_to_string(&ledger).unwrap();
        text = text.replace("\"own\": {", "\"own\": {\n    \"n-other\": \"h\",");
        fs::write(&ledger, text).unwrap();
        rig.save("b");
        assert!(fs::read_to_string(&ledger).unwrap().contains("n-other"));
        assert_eq!(rig.counts(), (2, 0, 0, 0));
    }

    #[test]
    fn the_machine_id_is_made_once_and_written_in_the_note() {
        let rig = Rig::new();
        rig.save("a");
        rig.save("b");
        let id = fs::read_to_string(rig.data.join("machine-id")).unwrap();
        assert!(id.trim().starts_with("m-") && id.trim().len() == 18);
        let LocalReply::Loaded { notes, .. } = rig.load(&rig.repo) else {
            panic!();
        };
        assert!(notes.iter().all(|n| n.machine == id.trim()));
    }

    /// The failure under the exclude line a failed save carries.
    fn bare(failure: Failure) -> Failure {
        match failure {
            Failure::AfterExclude(_, cause) => *cause,
            other => other,
        }
    }

    fn exclude_of(rig: &Rig) -> String {
        fs::read_to_string(rig.repo.join(".git/info/exclude")).unwrap_or_default()
    }

    #[test]
    fn the_local_exclude_is_edited_only_when_the_folder_is_created() {
        let rig = Rig::new();
        let outcome = |reply: LocalReply| match reply {
            LocalReply::Saved { gitignore, .. } => gitignore,
            other => panic!("{other:?}"),
        };
        assert_eq!(outcome(rig.save("a")), Some(GitignoreOutcome::Excluded));
        assert_eq!(exclude_of(&rig), ".lzr/\n");
        assert!(!rig.repo.join(".gitignore").exists());
        // The user shares the notes by removing the entry: it stays removed.
        fs::write(rig.repo.join(".git/info/exclude"), "x\n").unwrap();
        assert_eq!(outcome(rig.save("b")), None);
        assert_eq!(exclude_of(&rig), "x\n");
    }

    #[test]
    fn a_read_only_exclude_still_saves_the_note_and_says_so() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        fs::create_dir_all(rig.repo.join(".git/info")).unwrap();
        let file = rig.repo.join(".git/info/exclude");
        fs::write(&file, "x\n").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        let LocalReply::Saved { gitignore, .. } = rig.save("a") else {
            panic!("not saved");
        };
        assert!(matches!(
            gitignore,
            Some(GitignoreOutcome::ExcludeFailed(_))
        ));
        assert_eq!(rig.counts(), (1, 0, 0, 0));
    }

    #[test]
    fn a_failed_save_still_tells_that_the_exclude_was_changed() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        fs::create_dir_all(rig.repo.join(".git/info")).unwrap();
        // `.lzr/` cannot be made, but the git folder can still be written.
        fs::set_permissions(&rig.repo, fs::Permissions::from_mode(0o555)).unwrap();
        let reply = rig.save("a");
        fs::set_permissions(&rig.repo, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(reply, LocalReply::Failed { .. }), "{reply:?}");
        assert!(!rig.repo.join(".lzr").exists());
        // The entry is written before `.lzr/` exists.
        assert_eq!(exclude_of(&rig), ".lzr/\n");
        let lines = reply.lines();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("added .lzr/ to .git/info/exclude")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains("is read-only")),
            "{lines:?}"
        );
    }

    /// Runs the system git in `dir` with no user or system config. `None` when
    /// there is no git; CI must have one.
    fn git(dir: &Path, args: &[&str]) -> Option<String> {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("HOME", dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .ok()?;
        assert!(out.status.success(), "git {args:?}: {out:?}");
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    /// A real repo with a tracked `.gitignore` and a clean tree, or `None`
    /// without git.
    fn clean_repo(rig: &Rig) -> Option<()> {
        let dir = &rig.repo;
        fs::remove_dir_all(dir.join(".git")).unwrap();
        git(dir, &["init", "-q"])?;
        git(dir, &["config", "user.name", "Repo Dev"])?;
        git(dir, &["config", "user.email", "dev@example.com"])?;
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        git(dir, &["add", "."])?;
        git(dir, &["commit", "-q", "-m", "first"])?;
        Some(())
    }

    #[test]
    fn a_first_save_leaves_a_clean_repo_clean_and_excludes_lzr_locally() {
        let rig = Rig::new();
        if clean_repo(&rig).is_none() {
            assert!(std::env::var_os("CI").is_none(), "CI must have git");
            return;
        }
        assert!(matches!(rig.save("a"), LocalReply::Saved { .. }));
        let status = git(
            &rig.repo,
            &["status", "--porcelain", "--untracked-files=normal"],
        );
        assert_eq!(status.as_deref(), Some(""), "the tree must stay clean");
        assert_eq!(
            fs::read_to_string(rig.repo.join(".git/info/exclude"))
                .unwrap()
                .lines()
                .last(),
            Some(".lzr/")
        );
        assert_eq!(
            fs::read_to_string(rig.repo.join(".gitignore")).unwrap(),
            "target/\n",
            "a tracked file is never edited"
        );
    }

    #[test]
    fn a_read_only_repo_writes_nothing_and_says_so() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        fs::set_permissions(&rig.repo, fs::Permissions::from_mode(0o555)).unwrap();
        let reply = rig.save("a");
        fs::set_permissions(&rig.repo, fs::Permissions::from_mode(0o755)).unwrap();
        let LocalReply::Failed { failure, .. } = reply else {
            panic!("{reply:?}");
        };
        assert_eq!(
            bare(failure),
            Failure::ReadOnly(rig.repo.to_string_lossy().into_owned())
        );
        assert!(!rig.repo.join(".lzr").exists() && !rig.repo.join(".gitignore").exists());
    }

    #[test]
    fn a_read_only_store_still_reads_its_notes_and_keeps_them_intact() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        rig.save("kept");
        fs::set_permissions(rig.notes_dir(), fs::Permissions::from_mode(0o555)).unwrap();
        let reply = rig.save("refused");
        let counts = rig.counts();
        fs::set_permissions(rig.notes_dir(), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            matches!(
                reply,
                LocalReply::Failed {
                    failure: Failure::ReadOnly(_),
                    ..
                }
            ),
            "{reply:?}"
        );
        assert_eq!(counts, (1, 0, 0, 0));
    }

    #[test]
    fn without_a_data_folder_nothing_is_saved_and_the_chat_is_told() {
        let rig = Rig::new();
        let note = NewNote::new("decision", ".", "x", Origin::User).unwrap();
        let reply = handle(
            None,
            None,
            LocalCmd::Save {
                pane: PANE,
                root: rig.root(),
                note,
            },
        );
        assert!(matches!(
            reply,
            LocalReply::Failed {
                failure: Failure::Io(_),
                ..
            }
        ));
        assert!(!rig.repo.join(".lzr").exists());
    }

    #[test]
    fn a_linked_worktree_reads_and_writes_the_main_checkouts_store() {
        let rig = Rig::new();
        let wt = rig.linked_worktree();
        rig.save("shared");
        let LocalReply::Loaded { root, notes, .. } = rig.load(&wt.join("a")) else {
            panic!();
        };
        assert_eq!(
            root,
            Some(Root {
                store: rig.repo.canonicalize().unwrap(),
                area: "a".into()
            })
        );
        assert_eq!(notes.len(), 1);
        assert!(!wt.join(".lzr").exists());
    }

    // M2: the ledger key is the canonical store root, so a worktree, a
    // symlinked path and the checkout itself share one ledger.
    #[test]
    fn a_worktree_and_a_symlinked_path_use_the_same_ledger() {
        let rig = Rig::new();
        let wt = rig.linked_worktree();
        rig.save("one");
        let link = rig._tmp.path().join("link");
        std::os::unix::fs::symlink(&rig.repo, &link).unwrap();
        for cwd in [wt.join("a"), link] {
            let LocalReply::Loaded { notes, foreign, .. } = rig.load(&cwd) else {
                panic!();
            };
            assert_eq!((notes.len(), foreign), (1, 0), "{cwd:?}");
        }
        assert_eq!(fs::read_dir(rig.data.join("memory")).unwrap().count(), 1);
    }

    // The cap on notes read per load: the rest is counted, never read.
    #[test]
    fn a_load_reads_at_most_the_cap_and_counts_the_rest() {
        let rig = Rig::new();
        rig.save("one");
        let notes = rig.repo.join(".lzr/memory/notes");
        for i in 0..=MAX_NOTES {
            fs::write(notes.join(format!("z{i:05}.json")), "{").unwrap();
        }
        let LocalReply::Loaded {
            notes,
            unreadable,
            capped,
            ..
        } = rig.load(&rig.repo)
        else {
            panic!();
        };
        // The saved note sorts first and is read; the cap cuts the last two.
        assert_eq!((notes.len(), unreadable, capped), (1, MAX_NOTES - 1, 2));
    }

    // The listing itself is bounded: it stops at `LIST_CAP` names and keeps
    // the first `MAX_NOTES` by name.
    #[test]
    fn the_listing_stops_at_its_cap_and_keeps_the_first_names_sorted() {
        let dir = std::env::temp_dir().join(format!("lzr-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..(LIST_CAP + 5) {
            fs::write(dir.join(format!("n{i:06}.json")), "").unwrap();
        }
        let (files, seen) = list_notes(&dir).unwrap();
        assert_eq!((files.len(), seen), (MAX_NOTES, LIST_CAP));
        assert!(files.windows(2).all(|w| w[0] < w[1]));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_listing_keeps_exactly_the_first_names() {
        let dir = std::env::temp_dir().join(format!("lzr-first-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for i in 0..(MAX_NOTES + 10) {
            fs::write(dir.join(format!("n{i:05}.json")), "").unwrap();
        }
        let (files, seen) = list_notes(&dir).unwrap();
        let first: Vec<PathBuf> = (0..MAX_NOTES)
            .map(|i| dir.join(format!("n{i:05}.json")))
            .collect();
        assert_eq!((files, seen), (first, MAX_NOTES + 10));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_listing_stops_on_every_entry_not_only_json_names() {
        let pulled = std::cell::Cell::new(0);
        let entries = (0..LIST_CAP * 5).map(|i| {
            pulled.set(pulled.get() + 1);
            PathBuf::from(format!("x{i}.txt"))
        });
        let (files, _) = smallest_names(entries);
        assert!(files.is_empty());
        assert!(pulled.get() <= LIST_CAP, "{}", pulled.get());
    }

    // M3: a repository at HOME is never a project.
    #[test]
    fn a_repository_at_home_stores_nothing() {
        let rig = Rig::new();
        let reply = handle(
            Some(&rig.data),
            Some(&rig.repo),
            LocalCmd::Load {
                pane: PANE,
                epoch: 0,
                cwd: rig.repo.to_string_lossy().into_owned(),
            },
        );
        assert!(
            matches!(reply, LocalReply::Loaded { root: None, .. }),
            "{reply:?}"
        );
        assert!(!rig.repo.join(".lzr").exists());
    }

    // A damaged ledger is said out loud, trusts nothing and is never written
    // over: a later save would wipe every claim the machine had.
    #[test]
    fn a_damaged_ledger_is_reported_kept_and_blocks_saves() {
        for (text, want) in [
            ("{ broken", LedgerError::Damaged),
            (r#"{"v":2,"own":{}}"#, LedgerError::Newer),
        ] {
            let rig = Rig::new();
            rig.save("one");
            let file = rig.ledger_file();
            fs::write(&file, text).unwrap();
            let LocalReply::Loaded {
                notes,
                foreign,
                ledger,
                ..
            } = rig.load(&rig.repo)
            else {
                panic!();
            };
            assert_eq!((notes.len(), foreign, ledger), (0, 1, Some(want)), "{text}");
            let reply = rig.save("two");
            let LocalReply::Failed {
                failure: Failure::Io(reason),
                ..
            } = reply
            else {
                panic!("{reply:?}");
            };
            assert!(reason.contains("ledger"), "{reason}");
            assert_eq!(fs::read_to_string(&file).unwrap(), text, "never rewritten");
            assert_eq!(
                fs::read_dir(rig.notes_dir()).unwrap().count(),
                1,
                "no note written"
            );
        }
    }

    // Lossy decoding would turn bad bytes inside a string into a valid ledger.
    #[test]
    fn a_ledger_that_is_not_utf8_is_damaged() {
        let rig = Rig::new();
        rig.save("one");
        let file = rig.ledger_file();
        let bytes = b"{\"v\":1,\"own\":{\"n-1\":\"\xff\"}}".to_vec();
        fs::write(&file, &bytes).unwrap();
        let LocalReply::Loaded { ledger, .. } = rig.load(&rig.repo) else {
            panic!();
        };
        assert_eq!(ledger, Some(LedgerError::Damaged));
        assert!(matches!(rig.save("two"), LocalReply::Failed { .. }));
        assert_eq!(fs::read(&file).unwrap(), bytes, "never rewritten");
    }

    #[tokio::test]
    async fn a_thread_that_cannot_start_answers_every_command_with_a_failure() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let memory = spawn_with(None, None, tx, |_| {
            Err(io::Error::new(ErrorKind::WouldBlock, "no threads left"))
        });
        memory.send(LocalCmd::Load {
            pane: PANE,
            epoch: 0,
            cwd: "/x".into(),
        });
        let Some(LocalReply::Failed { pane, failure }) = rx.recv().await else {
            panic!("no failure reply");
        };
        assert_eq!(pane, PANE);
        assert!(
            matches!(failure, Failure::Unavailable(reason) if reason.contains("no threads left"))
        );
    }

    #[tokio::test]
    async fn the_thread_answers_on_the_reply_channel() {
        let rig = Rig::new();
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let memory = spawn(Some(rig.data.clone()), None, tx);
        memory.send(LocalCmd::Load {
            pane: PANE,
            epoch: 0,
            cwd: rig.repo.to_string_lossy().into_owned(),
        });
        let reply = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;
        assert!(
            matches!(reply, Ok(Some(LocalReply::Loaded { .. }))),
            "{reply:?}"
        );
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_private_files_and_folders_are_owner_only() {
        let rig = Rig::new();
        fs::set_permissions(&rig.data, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(rig.data.join("memory")).unwrap();
        fs::set_permissions(rig.data.join("memory"), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(matches!(rig.save("one"), LocalReply::Saved { .. }));
        assert_eq!(mode(&rig.data), 0o700, "a wider data folder is tightened");
        assert_eq!(mode(&rig.data.join("memory")), 0o700);
        assert_eq!(mode(&rig.data.join("machine-id")), 0o600);
        assert_eq!(mode(&rig.ledger_file()), 0o600);
    }

    #[test]
    fn new_private_folders_are_owner_only_under_the_current_umask() {
        let rig = Rig::new();
        fs::remove_dir_all(&rig.data).unwrap();
        let saved = rig.save("one");
        assert!(matches!(saved, LocalReply::Saved { .. }), "{saved:?}");
        assert_eq!(mode(&rig.data.join("memory")), 0o700);
        assert_eq!(mode(&rig.data.join("machine-id")), 0o600);
    }

    #[test]
    fn a_machine_id_that_cannot_be_made_fails_instead_of_looping() {
        let rig = Rig::new();
        std::os::unix::fs::symlink(rig._tmp.path().join("nowhere"), rig.data.join("machine-id"))
            .unwrap();
        let LocalReply::Failed { failure, .. } = rig.save("one") else {
            panic!("saved without a machine id");
        };
        assert!(matches!(bare(failure), Failure::Io(why) if why.contains("machine id")));
    }

    #[test]
    fn concurrent_saves_keep_every_claim_and_one_machine_id() {
        let rig = std::sync::Arc::new(Rig::new());
        let handles: Vec<_> = (0..8)
            .map(|n| {
                let rig = rig.clone();
                std::thread::spawn(move || rig.save(&format!("note number {n}")))
            })
            .collect();
        for handle in handles {
            assert!(matches!(handle.join().unwrap(), LocalReply::Saved { .. }));
        }
        assert_eq!(rig.counts(), (8, 0, 0, 0), "no claim was lost");
        let machine = fs::read_to_string(rig.data.join("machine-id")).unwrap();
        for entry in fs::read_dir(rig.notes_dir()).unwrap() {
            let text = fs::read_to_string(entry.unwrap().path()).unwrap();
            assert!(
                text.contains(machine.trim()),
                "one machine id in every note"
            );
        }
    }

    #[test]
    fn an_unreadable_machine_id_is_made_again_and_said() {
        let rig = Rig::new();
        fs::write(rig.data.join("machine-id"), "garbage").unwrap();
        let LocalReply::Saved { notice, .. } = rig.save("one") else {
            panic!("not saved");
        };
        let notice = notice.expect("the new machine id is said");
        assert!(notice.contains("machine id"), "{notice}");
        let again = fs::read_to_string(rig.data.join("machine-id")).unwrap();
        assert!(again.starts_with("m-"), "{again}");
        let LocalReply::Saved { notice, .. } = rig.save("two") else {
            panic!("not saved");
        };
        assert_eq!(notice, None, "said once");
    }

    #[test]
    fn a_linked_store_folder_is_refused_before_anything_is_written() {
        let rig = Rig::new();
        let outside = rig._tmp.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, rig.repo.join(".lzr")).unwrap();
        let LocalReply::Failed { failure, .. } = rig.save("one") else {
            panic!("saved through a link");
        };
        assert!(matches!(failure, Failure::Io(why) if why.contains("link")));
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
        let LocalReply::Loaded {
            notes, unreadable, ..
        } = rig.load(&rig.repo)
        else {
            panic!("not loaded");
        };
        assert_eq!(
            (notes.len(), unreadable),
            (0, 1),
            "a linked folder is not read"
        );
    }

    #[test]
    fn a_linked_note_file_is_not_read() {
        let rig = Rig::new();
        assert!(matches!(rig.save("one"), LocalReply::Saved { .. }));
        let file = fs::read_dir(rig.notes_dir())
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let real = rig._tmp.path().join("real.json");
        fs::rename(&file, &real).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
        assert_eq!(rig.counts(), (0, 0, 1, 0));
    }

    #[test]
    fn a_command_that_panics_gets_a_failure_and_the_thread_goes_on() {
        let (tx, rx) = mpsc::channel();
        let (replies, mut out) = tokio::sync::mpsc::channel(4);
        let load = || LocalCmd::Load {
            pane: PANE,
            epoch: 0,
            cwd: "/x".into(),
        };
        tx.send(load()).unwrap();
        tx.send(load()).unwrap();
        drop(tx);
        let mut first = true;
        serve(rx, replies, |cmd| {
            if std::mem::take(&mut first) {
                panic!("boom");
            }
            LocalReply::Failed {
                pane: cmd.pane(),
                failure: Failure::Io("second".into()),
            }
        });
        let Some(LocalReply::Failed { failure, .. }) = out.blocking_recv() else {
            panic!("no reply for the command that panicked");
        };
        assert!(matches!(failure, Failure::Unavailable(_)), "{failure:?}");
        assert!(matches!(
            out.blocking_recv(),
            Some(LocalReply::Failed {
                failure: Failure::Io(_),
                ..
            })
        ));
    }

    #[test]
    fn a_failure_is_not_dropped_when_the_reply_channel_is_full() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let filler = LocalReply::Failed {
            pane: PANE,
            failure: Failure::Io("filler".into()),
        };
        tx.try_send(filler).unwrap();
        let memory = spawn_with(None, None, tx, |_| {
            Err(io::Error::new(ErrorKind::WouldBlock, "no threads left"))
        });
        memory.send(LocalCmd::Load {
            pane: PANE,
            epoch: 0,
            cwd: "/x".into(),
        });
        let _ = rx.blocking_recv();
        let late = rx.blocking_recv();
        assert!(matches!(
            late,
            Some(LocalReply::Failed {
                failure: Failure::Unavailable(_),
                ..
            })
        ));
    }

    // ---- pin, unpin and delete (S2a') ---------------------------------------

    fn saved_id(rig: &Rig, text: &str) -> String {
        match rig.save(text) {
            LocalReply::Saved { id, .. } => id,
            other => panic!("{other:?}"),
        }
    }

    fn pin(rig: &Rig, id: &str, pinned: bool) -> LocalReply {
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Pin {
                pane: PANE,
                root: rig.root(),
                id: id.to_owned(),
                pinned,
            },
        )
    }

    /// A note a teammate committed: an id and machine this ledger never saw.
    fn teammate_note(rig: &Rig, id: &str, text: &str) {
        let json = format!(
            r#"{{"v":1,"id":"{id}","kind":"decision","area":".","text":"{text}","origin":"user","machine":"m-team","created":5,"updated":5}}"#
        );
        fs::create_dir_all(rig.notes_dir()).unwrap();
        fs::write(rig.notes_dir().join(format!("{id}.json")), json).unwrap();
    }

    fn others_of(rig: &Rig) -> (Others, usize) {
        match rig.load(&rig.repo) {
            LocalReply::Loaded {
                others, foreign, ..
            } => (others, foreign),
            other => panic!("{other:?}"),
        }
    }

    fn answer(rig: &Rig, answer: bool, notes: Vec<LocalNote>) -> LocalReply {
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Trust {
                pane: PANE,
                root: rig.root(),
                answer,
                notes,
            },
        )
    }

    #[test]
    fn a_trusted_note_that_was_replaced_is_not_used() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        answer(&rig, true, others.strangers.clone());
        assert_eq!(others_of(&rig).0.trusted.len(), 1);
        let file = rig.notes_dir().join("n-team1.json");
        let mut note = LocalNote::parse(&fs::read(&file).unwrap()).unwrap();
        note.replaced_by = Some(ReplacedBy {
            id: "n-new".into(),
            at: 9,
        });
        fs::write(&file, note.to_json()).unwrap();
        let mut ledger = read_ledger(&rig.ledger_file()).unwrap();
        ledger
            .trusted
            .insert(note.id.clone(), ledger::content_hash(&note));
        fs::write(rig.ledger_file(), ledger.to_json()).unwrap();
        assert_eq!(others_of(&rig).0.trusted, Vec::new());
    }

    #[test]
    fn a_foreign_note_is_held_for_the_question_and_not_used() {
        let rig = Rig::new();
        rig.save("mine");
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, foreign) = others_of(&rig);
        assert_eq!((foreign, others.trust), (1, None));
        assert_eq!(others.trusted, []);
        assert_eq!(others.strangers.len(), 1);
        assert_eq!(others.strangers[0].id, "n-team1");
        assert!(others.awaiting());
        assert_eq!(loaded_notes(&rig).0.len(), 1, "only the own note is used");
    }

    #[test]
    fn yes_trusts_the_notes_it_was_asked_about_and_the_next_load_uses_them() {
        let rig = Rig::new();
        rig.save("mine");
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        let reply = answer(&rig, true, others.strangers.clone());
        let LocalReply::Trusted {
            answer,
            notes,
            store,
            ..
        } = reply
        else {
            panic!("{reply:?}");
        };
        assert_eq!((answer, notes.len(), store), (true, 1, rig.repo.clone()));
        let (after, foreign) = others_of(&rig);
        assert_eq!((foreign, after.trust), (0, Some(true)));
        assert_eq!(after.trusted.len(), 1);
        assert_eq!(after.trusted[0].text, "use Axum");
        assert_eq!(after.strangers, []);
        assert!(!after.awaiting());
        // The own note is still the machine's own.
        assert_eq!(loaded_notes(&rig).0.len(), 1);
    }

    #[test]
    fn a_yes_trusts_only_the_notes_it_names_and_a_later_save_keeps_it() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "one");
        let (others, _) = others_of(&rig);
        answer(&rig, true, others.strangers);
        // A pull brings another note after the question.
        teammate_note(&rig, "n-team2", "two");
        let (after, foreign) = others_of(&rig);
        assert_eq!((after.trusted.len(), foreign), (1, 1));
        assert_eq!(after.strangers[0].id, "n-team2");
        assert!(after.awaiting(), "new notes ask again");
        // A save rewrites the ledger and must not lose the answer.
        rig.save("mine");
        let (kept, _) = others_of(&rig);
        assert_eq!((kept.trust, kept.trusted.len()), (Some(true), 1));
    }

    #[test]
    fn a_verbatim_copy_under_another_file_name_is_never_held_or_trusted_twice() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "use Axum");
        // Sorts before the real file, so it is read first.
        let copy = fs::read_to_string(rig.notes_dir().join("n-team1.json")).unwrap();
        fs::write(rig.notes_dir().join("n-copy.json"), copy).unwrap();
        let (others, foreign) = others_of(&rig);
        assert_eq!(others.strangers.len(), 1, "one note, once");
        assert_eq!(foreign, 2, "the copy is still counted as not used");
        answer(&rig, true, others.strangers);
        let (after, foreign) = others_of(&rig);
        assert_eq!(
            (after.trusted.len(), after.strangers.len(), foreign),
            (1, 0, 1)
        );
        // Another note's content under a trusted note's name is not trusted.
        let other = fs::read_to_string(rig.notes_dir().join("n-copy.json")).unwrap();
        fs::write(
            rig.notes_dir().join("n-team1.json"),
            other.replace("n-team1", "n-evil"),
        )
        .unwrap();
        assert_eq!(others_of(&rig).0.trusted.len(), 0);
    }

    #[test]
    fn a_trusted_note_that_changes_is_held_again() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        answer(&rig, true, others.strangers);
        teammate_note(&rig, "n-team1", "use Actix");
        let (after, foreign) = others_of(&rig);
        assert_eq!((after.trusted.len(), foreign), (0, 1));
        assert!(after.awaiting());
    }

    #[test]
    fn a_decline_is_remembered_keeps_the_notes_unused_and_asks_nothing() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        let reply = answer(&rig, false, Vec::new());
        assert!(
            matches!(reply, LocalReply::Trusted { answer: false, .. }),
            "{reply:?}"
        );
        let (after, foreign) = others_of(&rig);
        assert_eq!(
            (foreign, after.trust, after.trusted.len()),
            (1, Some(false), 0)
        );
        assert_eq!(after.strangers, others.strangers, "kept for the `t` key");
        assert!(!after.awaiting());
        // New notes after a decline do not ask either.
        teammate_note(&rig, "n-team2", "two");
        assert!(!others_of(&rig).0.awaiting());
    }

    #[test]
    fn stopping_trust_forgets_what_was_trusted() {
        let rig = Rig::new();
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        answer(&rig, true, others.strangers);
        answer(&rig, false, Vec::new());
        let (after, foreign) = others_of(&rig);
        assert_eq!(
            (after.trust, after.trusted.len(), foreign),
            (Some(false), 0, 1)
        );
        // Asking yes again names the notes again.
        answer(&rig, true, after.strangers);
        assert_eq!(others_of(&rig).0.trusted.len(), 1);
    }

    #[test]
    fn a_damaged_ledger_holds_nothing_back_and_refuses_an_answer() {
        let rig = Rig::new();
        rig.save("mine");
        teammate_note(&rig, "n-team1", "use Axum");
        let (others, _) = others_of(&rig);
        let ledger = rig.ledger_file();
        fs::write(&ledger, "{").unwrap();
        let (damaged, foreign) = others_of(&rig);
        assert_eq!(
            (foreign, damaged.strangers.len()),
            (2, 0),
            "no question to ask"
        );
        assert!(!damaged.awaiting());
        let LocalReply::TrustFailed { reason, .. } = answer(&rig, true, others.strangers) else {
            panic!("not refused");
        };
        assert!(reason.contains("damaged or newer"), "{reason}");
        assert_eq!(fs::read_to_string(&ledger).unwrap(), "{", "left as it was");
    }

    fn delete(rig: &Rig, id: &str) -> LocalReply {
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Delete {
                pane: PANE,
                root: rig.root(),
                id: id.to_owned(),
            },
        )
    }

    fn loaded_notes(rig: &Rig) -> (Vec<LocalNote>, usize) {
        match rig.load(&rig.repo) {
            LocalReply::Loaded { notes, foreign, .. } => (notes, foreign),
            other => panic!("{other:?}"),
        }
    }

    fn failed_reason(reply: LocalReply) -> String {
        match reply {
            LocalReply::NoteFailed { reason, .. } => reason,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_pin_marks_the_note_and_the_ledger_still_trusts_it() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        assert_eq!(
            pin(&rig, &id, true),
            LocalReply::Changed {
                pane: PANE,
                id: id.clone(),
                change: Change::Pinned,
                store: rig.repo.clone(),
                notice: None
            }
        );
        let (notes, foreign) = loaded_notes(&rig);
        assert_eq!(foreign, 0, "the ledger hash follows the note");
        assert_eq!(notes.len(), 1);
        assert!(notes[0].pinned);
        assert_eq!(notes[0].text, "use Axum");
    }

    #[test]
    fn an_unpin_clears_the_mark() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        pin(&rig, &id, true);
        assert!(matches!(
            pin(&rig, &id, false),
            LocalReply::Changed {
                change: Change::Unpinned,
                ..
            }
        ));
        let (notes, foreign) = loaded_notes(&rig);
        assert_eq!((notes.len(), foreign, notes[0].pinned), (1, 0, false));
    }

    #[test]
    fn a_delete_removes_the_file_and_the_ledger_entry() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        let keep = saved_id(&rig, "use Tokio");
        assert!(matches!(
            delete(&rig, &id),
            LocalReply::Changed {
                change: Change::Deleted,
                ..
            }
        ));
        assert!(!rig.notes_dir().join(format!("{id}.json")).exists());
        let (notes, foreign) = loaded_notes(&rig);
        assert_eq!((notes.len(), foreign), (1, 0));
        assert_eq!(notes[0].id, keep);
        let ledger = fs::read_to_string(rig.ledger_file()).unwrap();
        assert!(!ledger.contains(&id) && ledger.contains(&keep), "{ledger}");
    }

    #[test]
    fn a_note_that_is_not_this_machines_is_never_pinned_or_deleted() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        let file = rig.notes_dir().join(format!("{id}.json"));
        // Edited by hand: the ledger no longer trusts it.
        let edited = fs::read_to_string(&file).unwrap().replace("Axum", "Actix");
        fs::write(&file, &edited).unwrap();
        for reply in [pin(&rig, &id, true), delete(&rig, &id)] {
            let reason = failed_reason(reply);
            assert!(reason.contains("not made on this machine"), "{reason}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), edited, "left as it was");
    }

    #[test]
    fn an_unknown_or_unsafe_id_is_refused_and_touches_nothing_outside_the_store() {
        let rig = Rig::new();
        saved_id(&rig, "use Axum");
        let outside = rig.repo.join("outside.json");
        fs::write(&outside, "x").unwrap();
        for id in ["n-0000000000000000", "../../outside", "a/b", ""] {
            let reason = failed_reason(delete(&rig, id));
            assert!(!reason.is_empty());
            assert!(!failed_reason(pin(&rig, id, true)).is_empty());
        }
        assert!(outside.exists());
        assert_eq!(loaded_notes(&rig).0.len(), 1);
    }

    #[test]
    fn a_damaged_ledger_stops_a_delete_and_is_left_as_it_is() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        fs::write(rig.ledger_file(), "not json").unwrap();
        let reason = failed_reason(delete(&rig, &id));
        assert!(reason.contains("ledger"), "{reason}");
        assert!(rig.notes_dir().join(format!("{id}.json")).exists());
        assert_eq!(fs::read_to_string(rig.ledger_file()).unwrap(), "not json");
    }

    #[test]
    fn a_pin_keeps_the_text_the_topic_and_the_dates() {
        let rig = Rig::new();
        let LocalReply::Saved { id, .. } = rig.save_topic("one", "chat/1-2/summary") else {
            panic!("not saved");
        };
        let before = loaded_notes(&rig).0.remove(0);
        pin(&rig, &id, true);
        let after = loaded_notes(&rig).0.remove(0);
        assert_eq!(
            (&after.text, &after.topic, after.created, after.updated),
            (&before.text, &before.topic, before.created, before.updated)
        );
        assert!(after.pinned);
    }

    // ---- cleanup (S2b) ------------------------------------------------------

    fn clean(rig: &Rig) -> LocalReply {
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Cleanup {
                pane: PANE,
                root: rig.root(),
                cwd: rig.repo.to_string_lossy().into_owned(),
            },
        )
    }

    fn removed(reply: LocalReply) -> Vec<String> {
        match reply {
            LocalReply::Cleaned { mut removed, .. } => {
                removed.sort();
                removed
            }
            other => panic!("{other:?}"),
        }
    }

    fn old_in(rig: &Rig, id: &str, area: &str) {
        edit_note(rig, id, true, |n| {
            (n.updated, n.area, n.origin) = (1, area.to_owned(), Origin::Model)
        });
    }

    #[test]
    fn a_cleanup_removes_duplicates_and_stale_notes_and_nothing_else() {
        let rig = Rig::new();
        let (first, newest) = (saved_id(&rig, "use Axum"), saved_id(&rig, "use Axum"));
        edit_note(&rig, &first, true, |n| n.origin = Origin::Model);
        edit_note(&rig, &newest, true, |n| n.origin = Origin::Model);
        edit_note(&rig, &first, true, |n| n.updated = 1);
        let stale = saved_id(&rig, "old thing");
        old_in(&rig, &stale, "gone");
        let pinned = saved_id(&rig, "old pinned");
        old_in(&rig, &pinned, "gone");
        edit_note(&rig, &pinned, true, |n| n.pinned = true);
        let there = saved_id(&rig, "old but area is there");
        old_in(&rig, &there, "frontend");
        let fresh = saved_id(&rig, "fresh");
        let hand = saved_id(&rig, "edited by hand");
        old_in(&rig, &hand, "gone");
        edit_note(&rig, &hand, false, |n| n.text = "edited".to_owned());
        let reply = clean(&rig);
        let mut want = vec![first.clone(), stale.clone()];
        want.sort();
        assert_eq!(removed(reply.clone()), want);
        assert_eq!(reply.lines(), ["memory cleanup: removed 2 notes"]);
        for gone in [&first, &stale] {
            assert!(!rig.notes_dir().join(format!("{gone}.json")).exists());
        }
        for kept in [&newest, &pinned, &there, &fresh, &hand] {
            assert!(rig.notes_dir().join(format!("{kept}.json")).exists());
        }
        let ledger = fs::read_to_string(rig.ledger_file()).unwrap();
        assert!(
            !ledger.contains(&stale) && ledger.contains(&pinned),
            "{ledger}"
        );
        let (notes, foreign) = loaded_notes(&rig);
        assert_eq!((notes.len(), foreign), (4, 1));
    }

    #[test]
    fn a_cleanup_with_nothing_to_remove_still_answers() {
        let rig = Rig::new();
        saved_id(&rig, "fresh");
        let reply = clean(&rig);
        assert_eq!(reply.lines(), ["memory cleanup: removed 0 notes"]);
        assert_eq!(removed(reply), Vec::<String>::new());
        assert_eq!(rig.counts(), (1, 0, 0, 0));
    }

    #[test]
    fn a_cleanup_with_no_store_yet_removes_nothing() {
        let rig = Rig::new();
        assert!(removed(clean(&rig)).is_empty());
        assert!(
            !rig.repo.join(".lzr").exists(),
            "a cleanup never makes the store"
        );
    }

    #[test]
    fn a_damaged_ledger_stops_a_cleanup_and_is_left_as_it_is() {
        let rig = Rig::new();
        let id = saved_id(&rig, "old");
        old_in(&rig, &id, "gone");
        fs::write(rig.ledger_file(), "{ not json").unwrap();
        let reply = clean(&rig);
        assert!(
            matches!(&reply, LocalReply::CleanFailed { reason, .. } if reason.contains("ledger")),
            "{reply:?}"
        );
        assert!(reply.lines()[0].starts_with("memory: cleanup failed ("));
        assert!(rig.notes_dir().join(format!("{id}.json")).exists());
        assert_eq!(fs::read_to_string(rig.ledger_file()).unwrap(), "{ not json");
    }

    #[test]
    fn a_copy_of_a_note_under_another_file_name_is_not_removed_by_a_cleanup() {
        let rig = Rig::new();
        let id = saved_id(&rig, "old");
        old_in(&rig, &id, "gone");
        let copy = rig.notes_dir().join("copy.json");
        fs::copy(rig.notes_dir().join(format!("{id}.json")), &copy).unwrap();
        assert_eq!(removed(clean(&rig)), [id]);
        assert!(copy.exists());
    }

    fn clean_in(rig: &Rig, cwd: &Path) -> LocalReply {
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Cleanup {
                pane: PANE,
                root: rig.root(),
                cwd: cwd.to_string_lossy().into_owned(),
            },
        )
    }

    #[test]
    fn a_path_is_gone_only_when_every_step_says_not_found() {
        let rig = Rig::new();
        let root = &rig.repo;
        fs::create_dir_all(root.join("real/dir")).unwrap();
        fs::write(root.join("real/file"), "").unwrap();
        assert!(definitely_gone(root, "missing/x.rs"));
        assert!(definitely_gone(root, "real/nope.rs"));
        assert!(!definitely_gone(root, "real/dir"), "it is there");
        assert!(
            !definitely_gone(root, "real/file/below"),
            "a file is no folder: unsure"
        );
        assert!(!definitely_gone(root, ".."), "outside the root: unsure");
        assert!(!definitely_gone(root, "/etc"), "absolute: unsure");
        assert!(!definitely_gone(root, ""), "nothing named: unsure");
    }

    #[test]
    fn a_link_makes_a_path_unsure() {
        let rig = Rig::new();
        let out = rig._tmp.path().join("outside");
        fs::create_dir_all(&out).unwrap();
        std::os::unix::fs::symlink(&out, rig.repo.join("link")).unwrap();
        assert!(!definitely_gone(&rig.repo, "link"));
        assert!(
            !definitely_gone(&rig.repo, "link/missing.rs"),
            "below a link"
        );
        std::os::unix::fs::symlink("nowhere", rig.repo.join("dangling")).unwrap();
        assert!(!definitely_gone(&rig.repo, "dangling"));
    }

    #[test]
    fn a_folder_that_cannot_be_read_makes_a_path_unsure() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        let locked = rig.repo.join("locked");
        fs::create_dir_all(locked.join("in")).unwrap();
        with_mode(&locked, 0o000, || {
            assert!(!definitely_gone(&rig.repo, "locked/in/x.rs"));
        });
    }

    #[test]
    fn an_old_note_whose_area_is_a_link_out_of_the_project_is_kept() {
        let rig = Rig::new();
        let out = rig._tmp.path().join("outside");
        fs::create_dir_all(&out).unwrap();
        std::os::unix::fs::symlink(&out, rig.repo.join("shared")).unwrap();
        let id = saved_id(&rig, "old");
        old_in(&rig, &id, "shared");
        assert!(removed(clean(&rig)).is_empty());
    }

    #[test]
    fn a_path_that_exists_only_in_the_work_root_keeps_the_note() {
        let rig = Rig::new();
        let wt = rig.linked_worktree();
        fs::write(wt.join("a/only_here.rs"), "").unwrap();
        let id = saved_id(&rig, "old");
        old_in(&rig, &id, "a");
        edit_note(&rig, &id, true, |n| {
            n.refs = vec!["a/only_here.rs".to_owned()]
        });
        assert!(removed(clean_in(&rig, &wt.join("a"))).is_empty());
        // With a worktree around, the stale rule is off altogether.
        assert!(removed(clean(&rig)).is_empty());
    }

    const KEPT: &str =
        "memory cleanup: removed 1 note (stale notes kept: sparse checkout or several worktrees)";

    /// An old note on a folder that is not there, and a duplicate pair.
    fn stale_and_duplicates(rig: &Rig) -> String {
        let id = saved_id(rig, "old");
        old_in(rig, &id, "gone");
        for _ in 0..2 {
            let dup = saved_id(rig, "same");
            edit_note(rig, &dup, true, |n| n.origin = Origin::Model);
        }
        id
    }

    #[test]
    fn a_sparse_checkout_turns_the_stale_rule_off_but_not_the_duplicates() {
        for (file, text) in [
            ("config", "[core]\n\tsparseCheckout = true\n"),
            ("info/sparse-checkout", "/src/\n"),
        ] {
            let rig = Rig::new();
            let id = stale_and_duplicates(&rig);
            let at = rig.repo.join(".git").join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, text).unwrap();
            let reply = clean(&rig);
            assert_eq!(reply.lines(), [KEPT], "{file}");
            assert!(
                rig.notes_dir().join(format!("{id}.json")).exists(),
                "{file}"
            );
        }
    }

    #[test]
    fn linked_worktrees_turn_the_stale_rule_off_but_not_the_duplicates() {
        let rig = Rig::new();
        let id = stale_and_duplicates(&rig);
        rig.linked_worktree();
        assert_eq!(clean(&rig).lines(), [KEPT]);
        assert!(rig.notes_dir().join(format!("{id}.json")).exists());
    }

    #[test]
    fn an_empty_sparse_file_or_a_false_setting_changes_nothing() {
        let rig = Rig::new();
        let id = stale_and_duplicates(&rig);
        fs::create_dir_all(rig.repo.join(".git/info")).unwrap();
        fs::write(rig.repo.join(".git/info/sparse-checkout"), "").unwrap();
        fs::write(
            rig.repo.join(".git/config"),
            "[core]\n\tsparseCheckout = false\n",
        )
        .unwrap();
        fs::create_dir_all(rig.repo.join(".git/worktrees")).unwrap();
        assert_eq!(clean(&rig).lines(), ["memory cleanup: removed 2 notes"]);
        assert!(!rig.notes_dir().join(format!("{id}.json")).exists());
    }

    #[test]
    fn user_notes_are_never_stale_and_win_a_duplicate_group() {
        let rig = Rig::new();
        let mine = saved_id(&rig, "mine");
        old_in(&rig, &mine, "gone");
        edit_note(&rig, &mine, true, |n| n.origin = Origin::User);
        let (a, b) = (saved_id(&rig, "same"), saved_id(&rig, "same"));
        edit_note(&rig, &a, true, |n| n.updated = 1);
        edit_note(&rig, &b, true, |n| n.origin = Origin::Model);
        assert_eq!(removed(clean(&rig)), [b]);
        assert!(rig.notes_dir().join(format!("{mine}.json")).exists());
        assert!(rig.notes_dir().join(format!("{a}.json")).exists());
    }

    #[test]
    fn a_capped_listing_says_how_many_notes_were_checked() {
        let rig = Rig::new();
        rig.save("one");
        let notes = rig.notes_dir();
        for i in 0..=MAX_NOTES {
            fs::write(notes.join(format!("z{i:05}.json")), "{").unwrap();
        }
        let line = clean(&rig).lines().remove(0);
        assert_eq!(
            line,
            format!(
                "memory cleanup: removed 0 notes (only the first {MAX_NOTES} notes were checked)"
            )
        );
    }

    #[test]
    fn a_ref_that_exists_keeps_an_old_note() {
        let rig = Rig::new();
        let id = saved_id(&rig, "old");
        old_in(&rig, &id, "gone");
        fs::write(rig.repo.join("kept.rs"), "").unwrap();
        edit_note(&rig, &id, true, |n| n.refs = vec!["kept.rs".to_owned()]);
        assert!(removed(clean(&rig)).is_empty());
    }

    /// Runs `body` with `dir` made read-only (`mode`), then restores it.
    fn with_mode(dir: &Path, mode: u32, body: impl FnOnce()) {
        let old = fs::metadata(dir).unwrap().permissions();
        fs::set_permissions(dir, fs::Permissions::from_mode(mode)).unwrap();
        body();
        fs::set_permissions(dir, old).unwrap();
    }

    #[test]
    fn a_pin_whose_note_write_fails_leaves_the_note_trusted_and_unchanged() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        with_mode(&rig.notes_dir(), 0o555, || {
            let reason = failed_reason(pin(&rig, &id, true));
            assert!(!reason.is_empty());
        });
        let (notes, foreign) = loaded_notes(&rig);
        assert_eq!(foreign, 0, "the ledger was put back");
        assert_eq!(notes.len(), 1);
        assert!(!notes[0].pinned);
        // And the pin works once the folder can be written again.
        assert!(matches!(pin(&rig, &id, true), LocalReply::Changed { .. }));
        assert!(loaded_notes(&rig).0[0].pinned);
    }

    #[test]
    fn a_delete_whose_ledger_rewrite_fails_says_so() {
        if is_root() {
            return;
        }
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        with_mode(&rig.data.join("memory"), 0o500, || {
            let LocalReply::Changed { notice, change, .. } = delete(&rig, &id) else {
                panic!("not deleted");
            };
            assert_eq!(change, Change::Deleted);
            assert_eq!(
                notice.as_deref(),
                Some("its ledger entry could not be removed")
            );
        });
        assert!(!rig.notes_dir().join(format!("{id}.json")).exists());
    }

    #[test]
    fn a_copy_of_a_note_under_another_file_name_is_refused() {
        let rig = Rig::new();
        let id = saved_id(&rig, "use Axum");
        let copy = rig.notes_dir().join("n-copy.json");
        fs::copy(rig.notes_dir().join(format!("{id}.json")), &copy).unwrap();
        for reply in [pin(&rig, "n-copy", true), delete(&rig, "n-copy")] {
            let reason = failed_reason(reply);
            assert!(reason.contains("another note"), "{reason}");
        }
        assert!(copy.exists(), "the copy is left alone");
        assert!(rig.notes_dir().join(format!("{id}.json")).exists());
    }

    mod tasks {
        use super::*;
        use crate::core::tasks::{Task, TaskId};

        fn tasks_file(rig: &Rig) -> PathBuf {
            rig.repo.join(".lzr/tasks.json")
        }

        fn load(rig: &Rig, cwd: &Path) -> TasksReply {
            let cmd = LocalCmd::TasksLoad {
                pane: PANE,
                cwd: cwd.to_string_lossy().into_owned(),
                root: None,
                seq: 1,
            };
            reply(handle(Some(&rig.data), None, cmd))
        }

        fn save(rig: &Rig, cwd: &Path, store: Store) -> TasksReply {
            let cmd = LocalCmd::TasksSave {
                pane: PANE,
                cwd: cwd.to_string_lossy().into_owned(),
                root: rig.repo.canonicalize().unwrap(),
                store,
                seq: 0,
            };
            reply(handle(Some(&rig.data), None, cmd))
        }

        #[test]
        fn a_save_answers_with_the_seq_it_carried() {
            let rig = Rig::new();
            let cmd = LocalCmd::TasksSave {
                pane: PANE,
                cwd: rig.repo.to_string_lossy().into_owned(),
                root: rig.repo.canonicalize().unwrap(),
                store: store(7, "a"),
                seq: 5,
            };
            match handle(Some(&rig.data), None, cmd) {
                LocalReply::Tasks { seq, .. } => assert_eq!(seq, 5),
                other => panic!("{other:?}"),
            }
        }

        fn reply(reply: LocalReply) -> TasksReply {
            match reply {
                LocalReply::Tasks { reply, .. } => reply,
                other => panic!("{other:?}"),
            }
        }

        /// The agents of a task are told apart by this path: every folder of
        /// one repository must give the same one, and no other repository.
        #[test]
        fn an_answer_names_the_repository_of_its_tasks_file() {
            let rig = Rig::new();
            let sub = rig.repo.join("src/deep");
            fs::create_dir_all(&sub).unwrap();
            let asked = |cwd: &Path| {
                let load = LocalCmd::TasksLoad {
                    pane: PANE,
                    cwd: cwd.to_string_lossy().into_owned(),
                    root: None,
                    seq: 1,
                };
                match handle(Some(&rig.data), None, load) {
                    LocalReply::Tasks { repo, .. } => repo,
                    other => panic!("{other:?}"),
                }
            };
            let own = rig.repo.canonicalize().unwrap();
            assert_eq!(asked(&rig.repo), Some(own.clone()));
            assert_eq!(asked(&sub), Some(own.clone()));
            let save = LocalCmd::TasksSave {
                pane: PANE,
                cwd: sub.to_string_lossy().into_owned(),
                root: own.clone(),
                store: store(0, "a"),
                seq: 2,
            };
            match handle(Some(&rig.data), None, save) {
                LocalReply::Tasks { repo, reply, .. } => {
                    assert_eq!(repo, Some(own));
                    assert!(matches!(reply, TasksReply::Saved { .. }), "{reply:?}");
                }
                other => panic!("{other:?}"),
            }
            // A repository inside it is another one.
            let nested = rig.repo.join("nested");
            fs::create_dir_all(nested.join(".git")).unwrap();
            assert_eq!(asked(&nested), Some(nested.canonicalize().unwrap()));
        }

        /// A store at `rev` holding one task named `title`.
        fn store(rev: u64, title: &str) -> Store {
            let mut store = Store::empty();
            store.rev = rev;
            store.tasks = vec![Task::new(TaskId(1), title, 5).unwrap()];
            store.next_id = 2;
            store
        }

        #[test]
        fn load_missing_is_empty() {
            let rig = Rig::new();
            assert_eq!(load(&rig, &rig.repo), TasksReply::Loaded(Store::empty()));
            assert!(!rig.repo.join(".lzr").exists(), "a load never creates it");
            let outside = tempfile::tempdir().unwrap();
            // With no home there is no folder to keep tasks in but a repository.
            let refused = load(&rig, outside.path());
            assert!(matches!(refused, TasksReply::Refused(_)), "{refused:?}");
        }

        /// A home with `proj/src` in it and no repository, and how a board on
        /// `proj` is asked about.
        struct Plain {
            _dir: tempfile::TempDir,
            home: PathBuf,
            proj: PathBuf,
        }

        impl Plain {
            fn new() -> Plain {
                let dir = tempfile::tempdir().unwrap();
                let home = dir.path().canonicalize().unwrap().join("home");
                let proj = home.join("proj");
                fs::create_dir_all(proj.join("src")).unwrap();
                Plain {
                    _dir: dir,
                    home,
                    proj,
                }
            }

            fn load(&self, cwd: &Path, root: Option<&Path>) -> (Option<PathBuf>, bool, TasksReply) {
                let (cwd, root) = (cwd.to_string_lossy().into_owned(), root.map(Path::to_owned));
                self.ask(LocalCmd::TasksLoad {
                    pane: PANE,
                    cwd,
                    root,
                    seq: 1,
                })
            }

            fn save(&self, cwd: &Path, root: &Path) -> (Option<PathBuf>, bool, TasksReply) {
                self.ask(LocalCmd::TasksSave {
                    pane: PANE,
                    cwd: cwd.to_string_lossy().into_owned(),
                    root: root.to_owned(),
                    store: store(0, "a"),
                    seq: 1,
                })
            }

            fn ask(&self, cmd: LocalCmd) -> (Option<PathBuf>, bool, TasksReply) {
                match handle(None, Some(&self.home), cmd) {
                    LocalReply::Tasks {
                        repo, plain, reply, ..
                    } => (repo, plain, reply),
                    other => panic!("{other:?}"),
                }
            }

            /// Every file and folder of `proj`, by its name in it.
            fn tree(&self, dir: &str) -> Vec<String> {
                let read = fs::read_dir(self.proj.join(dir)).unwrap();
                let mut names: Vec<_> = read
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                names
            }
        }

        #[test]
        fn a_plain_folder_keeps_its_tasks_and_gets_no_repository() {
            let at = Plain::new();
            let empty = TasksReply::Loaded(Store::empty());
            assert_eq!(
                at.load(&at.proj, None),
                (Some(at.proj.clone()), true, empty)
            );
            assert_eq!(at.tree(""), ["src"], "a load makes nothing");
            let (repo, plain, saved) = at.save(&at.proj, &at.proj);
            assert_eq!((repo, plain), (Some(at.proj.clone()), true));
            let TasksReply::Saved { store, gitignore } = saved else {
                panic!("{saved:?}");
            };
            assert_eq!((store.rev, gitignore), (1, None));
            assert_eq!(at.tree(""), [".lzr", "src"]);
            assert_eq!(at.tree(".lzr"), ["tasks.json", "tasks.lock"]);
            // A subfolder has the same board now.
            let (repo, _, read) = at.load(&at.proj.join("src"), None);
            assert_eq!(repo, Some(at.proj.clone()));
            assert_eq!(read, TasksReply::Loaded(store));
        }

        #[test]
        fn a_board_whose_folder_changed_reads_and_writes_nothing() {
            let at = Plain::new();
            let src = at.proj.join("src");
            // Opened on `src`, which kept its own tasks; then `proj` got some.
            at.save(&at.proj, &at.proj);
            let before = fs::read(at.proj.join(".lzr/tasks.json")).unwrap();
            for (repo, plain, reply) in [at.save(&src, &src), at.load(&src, Some(&src))] {
                assert_eq!((repo, plain), (None, false));
                let TasksReply::Failed(Failure::Io(why)) = reply else {
                    panic!("{reply:?}");
                };
                assert!(why.contains("somewhere else now"), "{why}");
            }
            assert!(at.tree("src").is_empty());
            assert_eq!(fs::read(at.proj.join(".lzr/tasks.json")).unwrap(), before);
        }

        #[test]
        fn a_plain_folder_never_reads_or_writes_tasks_through_a_link() {
            use std::os::unix::fs::symlink;
            for file in [false, true] {
                let at = Plain::new();
                let other = at.home.join("other");
                fs::create_dir_all(other.join(".lzr")).unwrap();
                let target = other.join(".lzr/tasks.json");
                fs::write(&target, store::encode(&store(3, "stolen"))).unwrap();
                if file {
                    fs::create_dir(at.proj.join(".lzr")).unwrap();
                    symlink(&target, at.proj.join(".lzr/tasks.json")).unwrap();
                } else {
                    symlink(other.join(".lzr"), at.proj.join(".lzr")).unwrap();
                }
                let before = fs::read(&target).unwrap();
                for (_, _, reply) in [at.load(&at.proj, None), at.save(&at.proj, &at.proj)] {
                    let TasksReply::Failed(Failure::Io(why)) = reply else {
                        panic!("{reply:?}");
                    };
                    assert!(why.contains("is a link; refused"), "{why}");
                }
                assert_eq!(fs::read(&target).unwrap(), before);
            }
        }

        #[test]
        fn a_link_put_there_after_the_check_is_not_followed() {
            use std::os::unix::fs::symlink;
            for file in [false, true] {
                let at = Plain::new();
                let other = at.home.join("other/.lzr");
                fs::create_dir_all(&other).unwrap();
                fs::write(other.join("tasks.json"), store::encode(&store(3, "stolen"))).unwrap();
                let place = Place {
                    root: at.proj.clone(),
                    plain: true,
                    other: None,
                };
                let lzr = at.proj.join(".lzr");
                if file {
                    fs::create_dir(&lzr).unwrap();
                    symlink(other.join("tasks.json"), lzr.join("tasks.json")).unwrap();
                } else {
                    symlink(&other, &lzr).unwrap();
                }
                let got = tasks_load(&place);
                assert!(matches!(got, TasksReply::ReadOnly(_)), "{got:?}");
            }
        }

        #[test]
        fn the_home_takes_no_tasks_even_with_a_board_left_in_it() {
            let at = Plain::new();
            fs::create_dir(at.home.join(".lzr")).unwrap();
            fs::write(at.home.join(".lzr/tasks.json"), "{}").unwrap();
            for (repo, _, reply) in [at.load(&at.home, None), at.save(&at.home, &at.home)] {
                let why = "~ is too broad for tasks; open the board from a project folder";
                assert_eq!((repo, reply), (None, TasksReply::Refused(why.to_owned())));
            }
            assert!(!at.home.join(".git").exists());
        }

        // A cloned repository can carry such a link to another project's board.
        #[test]
        fn a_repository_never_reads_or_writes_tasks_through_a_link() {
            use std::os::unix::fs::symlink;
            for (file, named) in [
                (false, ".lzr is a link"),
                (true, ".lzr/tasks.json is a link"),
            ] {
                let rig = Rig::new();
                let other = rig._tmp.path().join("victim/.lzr");
                fs::create_dir_all(&other).unwrap();
                let target = other.join("tasks.json");
                fs::write(&target, store::encode(&store(0, "stolen"))).unwrap();
                if file {
                    fs::create_dir_all(rig.repo.join(".lzr")).unwrap();
                    symlink(&target, rig.repo.join(".lzr/tasks.json")).unwrap();
                } else {
                    symlink(&other, rig.repo.join(".lzr")).unwrap();
                }
                let before = fs::read(&target).unwrap();
                for reply in [
                    load(&rig, &rig.repo),
                    save(&rig, &rig.repo, store(0, "mine")),
                ] {
                    let TasksReply::Failed(Failure::Io(why)) = reply else {
                        panic!("{reply:?}");
                    };
                    let at = if file { &target } else { &other };
                    let next = format!(
                        "{named}; refused: replace it with a real {}; the tasks are in {}",
                        if file { "file" } else { "folder" },
                        at.display()
                    );
                    assert_eq!(why, next);
                }
                assert_eq!(fs::read(&target).unwrap(), before);
            }
        }

        #[test]
        fn a_linked_worktree_still_shares_its_repositorys_board() {
            let rig = Rig::new();
            let wt = rig.linked_worktree();
            save(&rig, &rig.repo, store(0, "shared"));
            let TasksReply::Loaded(seen) = load(&rig, &wt) else {
                panic!("the board");
            };
            assert_eq!(seen.tasks[0].title, "shared");
        }

        #[test]
        fn save_atomic_under_flock() {
            let rig = Rig::new();
            std::thread::scope(|scope| {
                let results: Vec<_> = (0..4)
                    .map(|n| {
                        let (rig, name) = (&rig, format!("t{n}"));
                        scope.spawn(move || save(rig, &rig.repo, store(0, &name)))
                    })
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|h| h.join().unwrap())
                    .collect();
                let saved = |r: &&TasksReply| matches!(r, TasksReply::Saved { .. });
                // All four read rev 0: the lock lets exactly one write.
                assert_eq!(results.iter().filter(saved).count(), 1, "{results:?}");
                assert!(
                    results
                        .iter()
                        .filter(|r| !saved(r))
                        .all(|r| matches!(r, TasksReply::Conflict(s) if s.rev == 1))
                );
            });
            let TasksReply::Loaded(disk) = load(&rig, &rig.repo) else {
                panic!("the file must load");
            };
            assert_eq!((disk.rev, disk.tasks.len()), (1, 1));
            let left: Vec<_> = fs::read_dir(rig.repo.join(".lzr"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|name| name.ends_with(".tmp"))
                .collect();
            assert!(left.is_empty(), "{left:?}");
        }

        #[test]
        fn stale_rev_conflict() {
            let rig = Rig::new();
            let TasksReply::Saved { store: first, .. } = save(&rig, &rig.repo, store(0, "a"))
            else {
                panic!("the first save must write");
            };
            assert_eq!(first.rev, 1);
            let before = fs::read(tasks_file(&rig)).unwrap();
            assert_eq!(
                save(&rig, &rig.repo, store(0, "b")),
                TasksReply::Conflict(first.clone())
            );
            assert_eq!(fs::read(tasks_file(&rig)).unwrap(), before);
            let next = store(1, "c");
            assert!(
                matches!(save(&rig, &rig.repo, next), TasksReply::Saved { store, .. } if store.rev == 2)
            );
        }

        #[test]
        fn exclude_added_on_create() {
            let rig = Rig::new();
            let outcome = |reply| match reply {
                TasksReply::Saved { gitignore, .. } => gitignore,
                other => panic!("{other:?}"),
            };
            let first = save(&rig, &rig.repo, store(0, "a"));
            assert_eq!(outcome(first), Some(GitignoreOutcome::Excluded));
            assert_eq!(
                fs::read_to_string(rig.repo.join(".git/info/exclude")).unwrap(),
                ".lzr/\n"
            );
            assert!(!rig.repo.join(".gitignore").exists());
            assert_eq!(outcome(save(&rig, &rig.repo, store(1, "b"))), None);
        }

        #[test]
        fn linked_worktree_uses_main_lzr() {
            let rig = Rig::new();
            let wt = rig.linked_worktree();
            assert!(matches!(
                save(&rig, &wt.join("a"), store(0, "a")),
                TasksReply::Saved { .. }
            ));
            assert!(tasks_file(&rig).exists());
            assert!(!wt.join(".lzr").exists());
            let TasksReply::Loaded(seen) = load(&rig, &rig.repo) else {
                panic!("the main checkout must read it");
            };
            assert_eq!(seen.tasks[0].title, "a");
        }

        #[test]
        fn broken_file_is_never_written() {
            let rig = Rig::new();
            fs::create_dir_all(rig.repo.join(".lzr")).unwrap();
            fs::write(tasks_file(&rig), "<<<<<<< not json").unwrap();
            let readonly = TasksReply::ReadOnly(ReadOnly::Unreadable);
            assert_eq!(load(&rig, &rig.repo), readonly);
            assert_eq!(save(&rig, &rig.repo, store(0, "a")), readonly);
            assert_eq!(fs::read(tasks_file(&rig)).unwrap(), b"<<<<<<< not json");
            let newer = br#"{"version":9,"tasks":[]}"#;
            fs::write(tasks_file(&rig), newer).unwrap();
            assert_eq!(
                save(&rig, &rig.repo, store(0, "a")),
                TasksReply::ReadOnly(ReadOnly::Newer)
            );
            assert_eq!(fs::read(tasks_file(&rig)).unwrap(), newer);
        }

        #[test]
        fn a_save_that_cannot_write_leaves_no_trace() {
            let rig = Rig::new();
            assert!(matches!(
                save(&rig, &rig.repo, store(5, "a")),
                TasksReply::Conflict(_)
            ));
            let long = "x".repeat(81);
            let mut bad = store(0, "a");
            bad.tasks[0].title = long;
            assert!(matches!(save(&rig, &rig.repo, bad), TasksReply::Failed(_)));
            assert!(!rig.repo.join(".lzr").exists());
            assert!(!rig.repo.join(".gitignore").exists());
        }

        #[test]
        fn exclude_added_when_lzr_was_left_by_an_earlier_attempt() {
            let rig = Rig::new();
            fs::create_dir_all(rig.repo.join(".lzr")).unwrap();
            let TasksReply::Saved { gitignore, .. } = save(&rig, &rig.repo, store(0, "a")) else {
                panic!("must save");
            };
            assert_eq!(gitignore, Some(GitignoreOutcome::Excluded));
            assert_eq!(
                fs::read_to_string(rig.repo.join(".git/info/exclude")).unwrap(),
                ".lzr/\n"
            );
        }

        #[test]
        fn a_store_the_loader_would_refuse_is_failed_and_not_written() {
            let rig = Rig::new();
            assert!(matches!(
                save(&rig, &rig.repo, store(0, "a")),
                TasksReply::Saved { .. }
            ));
            let before = fs::read(tasks_file(&rig)).unwrap();
            let TasksReply::Loaded(mut mine) = load(&rig, &rig.repo) else {
                panic!("must load");
            };
            mine.tasks[0].note = "n".repeat(1001);
            let TasksReply::Failed(Failure::Io(why)) = save(&rig, &rig.repo, mine) else {
                panic!("must be refused");
            };
            assert!(why.contains("note"), "{why}");
            assert_eq!(fs::read(tasks_file(&rig)).unwrap(), before);
        }

        #[test]
        fn a_hand_edit_that_keeps_rev_is_a_conflict() {
            let rig = Rig::new();
            assert!(matches!(
                save(&rig, &rig.repo, store(0, "a")),
                TasksReply::Saved { .. }
            ));
            let TasksReply::Loaded(mine) = load(&rig, &rig.repo) else {
                panic!("must load");
            };
            let text = fs::read_to_string(tasks_file(&rig)).unwrap();
            fs::write(tasks_file(&rig), text.replace("\"a\"", "\"edited\"")).unwrap();
            let edited = fs::read(tasks_file(&rig)).unwrap();
            assert!(matches!(
                save(&rig, &rig.repo, mine),
                TasksReply::Conflict(_)
            ));
            assert_eq!(fs::read(tasks_file(&rig)).unwrap(), edited);
        }

        #[test]
        fn a_symlinked_lock_is_refused() {
            let rig = Rig::new();
            fs::create_dir_all(rig.repo.join(".lzr")).unwrap();
            let target = rig.data.join("elsewhere.lock");
            std::os::unix::fs::symlink(&target, rig.repo.join(".lzr/tasks.lock")).unwrap();
            assert!(matches!(
                save(&rig, &rig.repo, store(0, "a")),
                TasksReply::Failed(_)
            ));
            assert!(!target.exists(), "the link must not be followed");
            assert!(!tasks_file(&rig).exists());
        }

        #[test]
        fn a_lock_held_by_another_process_fails_instead_of_blocking() {
            let rig = Rig::new();
            fs::create_dir_all(rig.repo.join(".lzr")).unwrap();
            let held = fs::File::create(rig.repo.join(".lzr/tasks.lock")).unwrap();
            // SAFETY: the descriptor lives as long as `held`.
            assert_eq!(unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) }, 0);
            let started = std::time::Instant::now();
            assert_eq!(
                save(&rig, &rig.repo, store(0, "a")),
                TasksReply::Failed(Failure::Io(
                    "tasks are locked by another process".to_owned()
                ))
            );
            assert!(started.elapsed() < std::time::Duration::from_secs(10));
            assert!(!tasks_file(&rig).exists());
        }
    }

    fn mirror_of(rig: &Rig, cmd: LocalCmd) -> (mirror::Plan, Vec<String>) {
        match handle(Some(&rig.data), None, cmd) {
            LocalReply::Mirror { plan, titles, .. } => (plan, titles),
            other => panic!("not a mirror reply: {other:?}"),
        }
    }

    // #927: the note is on disk and claimed before anything is sent, a second
    // lazarobox gets nothing, and only a confirmed delete removes the copy.
    #[test]
    fn a_saved_note_is_planned_once_and_its_delete_takes_the_copy() {
        let rig = Rig::new();
        let root = Root {
            store: rig.repo.clone(),
            area: ".".into(),
        };
        let plan = || LocalCmd::Mirror {
            pane: PANE,
            root: root.clone(),
            project: "p".into(),
            summaries: false,
            retry: false,
        };
        // Nothing saved yet: no ledger and no data folder is made.
        assert!(mirror_of(&rig, plan()).0.is_empty());
        assert!(!rig.data.join("memory").exists());
        let note = NewNote::new("decision", ".", "Use tabs", Origin::User).unwrap();
        let saved = handle(
            Some(&rig.data),
            None,
            LocalCmd::Save {
                pane: PANE,
                root: root.clone(),
                note,
            },
        );
        let LocalReply::Saved { id, .. } = saved else {
            panic!("not saved: {saved:?}");
        };
        let (due, titles) = mirror_of(&rig, plan());
        assert_eq!(due.saves.len(), 1);
        assert_eq!(titles, ["Use tabs"]);
        assert!(mirror_of(&rig, plan()).0.is_empty(), "claimed");
        mirror_of(
            &rig,
            LocalCmd::Mirrored {
                pane: PANE,
                root: root.clone(),
                outcomes: vec![(id.clone(), mirror::Outcome::Saved(7))],
            },
        );
        handle(
            Some(&rig.data),
            None,
            LocalCmd::Delete {
                pane: PANE,
                root: root.clone(),
                id: id.clone(),
            },
        );
        let due = mirror_of(&rig, plan()).0;
        assert_eq!(
            due.deletes,
            [mirror::Removal {
                id: id.clone(),
                obs: 7
            }]
        );
        // Refused for good: kept, and handed out again only to a retry.
        for _ in 0..mirror::MAX_REFUSALS {
            mirror_of(
                &rig,
                LocalCmd::Mirrored {
                    pane: PANE,
                    root: root.clone(),
                    outcomes: vec![(id.clone(), mirror::Outcome::Refused)],
                },
            );
        }
        assert!(mirror_of(&rig, plan()).0.is_empty());
        let mut again = plan();
        if let LocalCmd::Mirror { retry, .. } = &mut again {
            *retry = true;
        }
        let due = mirror_of(&rig, again).0;
        assert_eq!(due.deletes, [mirror::Removal { id, obs: 7 }]);
    }
}
