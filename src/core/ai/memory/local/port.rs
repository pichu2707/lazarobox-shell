//! The port between the app and the local memory thread: plain values, like
//! the engram `MemCmd`. Every outcome is typed and has its visible line.

use super::mirror::{Outcome, Plan};
use std::path::PathBuf;

use super::{
    cleanup,
    gitignore::GitignoreOutcome,
    ledger::LedgerError,
    note::{CUT_LINE, LocalNote, NewNote},
};
use crate::core::{
    ai::chat::engine::CallId,
    layout::PaneId,
    tasks::store::{ReadOnly, Store},
};

/// The most note files read in one load; the rest are counted and left out.
pub const MAX_NOTES: usize = 5000;

/// Where a chat's memory is: the store root (the main checkout for a linked
/// worktree) and the area of the chat folder.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Root {
    pub store: PathBuf,
    pub area: String,
}

/// What a load found of the notes made elsewhere (a clone, a pull, a teammate).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct Others {
    /// The remembered answer: `None` is not asked yet.
    pub trust: Option<bool>,
    /// Foreign notes the user trusted and nobody changed since: used as data.
    pub trusted: Vec<LocalNote>,
    /// Foreign notes not used, as read from disk: what an answer names.
    pub strangers: Vec<LocalNote>,
}

impl Others {
    /// Whether notes from others wait for an answer: some are not used and
    /// the user has not declined.
    pub fn awaiting(&self) -> bool {
        self.trust != Some(false) && !self.strangers.is_empty()
    }
}

/// The tool call a model save answers: the turn and the call, carried to the
/// thread and back so the model is answered only when its note is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ModelCall {
    pub turn: u64,
    pub call: CallId,
}

/// The note a model note replaces, after the user said yes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Replace {
    pub id: String,
    /// The user confirmed by name a note that is pinned.
    pub confirmed_pinned: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LocalCmd {
    /// Read the notes of the project of `cwd`, once, at project entry. `epoch`
    /// is the memory epoch of the chat, echoed back.
    Load {
        pane: PaneId,
        epoch: u32,
        cwd: String,
    },
    /// Write one note. The `.lzr/` folder is created here, never at load.
    Save {
        pane: PaneId,
        root: Root,
        note: NewNote,
    },
    /// Write one note the model asked for. Like `Save`, but the reply names
    /// `call` and always carries the note as written. With `replace` the old
    /// note is marked replaced in the same write, or nothing is written.
    Remember {
        pane: PaneId,
        root: Root,
        note: NewNote,
        call: ModelCall,
        replace: Option<Replace>,
    },
    /// Pin (`pinned`) or unpin one note of this machine.
    Pin {
        pane: PaneId,
        root: Root,
        id: String,
        pinned: bool,
    },
    /// Delete one note of this machine. The panel asks the user first.
    Delete {
        pane: PaneId,
        root: Root,
        id: String,
    },
    /// Remove the duplicate, stale and replaced notes of this machine (D10).
    /// `cwd` is the chat folder: its work root, next to the store, is a place a
    /// path may still be.
    Cleanup {
        pane: PaneId,
        root: Root,
        cwd: String,
    },
    /// Remember the answer about notes from others. `notes` are the ones the
    /// user was asked about: a yes trusts exactly those, as they were read.
    Trust {
        pane: PaneId,
        root: Root,
        answer: bool,
        notes: Vec<LocalNote>,
    },
    /// Plan what of the store's notes is due for engram `project`, and claim
    /// it. Sent only when the engram mirror is allowed (`mirror::gate`).
    Mirror {
        pane: PaneId,
        root: Root,
        project: String,
        /// `save_summaries`: summaries may leave too.
        summaries: bool,
        /// The first pass of this run for the project: a delete that engram
        /// kept refusing is tried once more.
        retry: bool,
    },
    /// Record what engram did with a plan.
    Mirrored {
        pane: PaneId,
        root: Root,
        outcomes: Vec<(String, Outcome)>,
    },
    /// Read the task board of `cwd`: the one of its repository or, in a folder
    /// with none, of the folder. `root` is where a board that is open has its
    /// tasks: with `cwd` leading elsewhere by now, the read is refused.
    TasksLoad {
        pane: PaneId,
        cwd: String,
        root: Option<PathBuf>,
        /// The board that asked; the answer carries it back.
        seq: u64,
    },
    /// Write the task board of `cwd` in `root`, the folder it was read from;
    /// refused when `cwd` leads elsewhere by now. `.lzr/` is created here, on
    /// the first save, never at load. The store carries the `rev` it was read
    /// at: a file written since is a conflict, not overwritten.
    TasksSave {
        pane: PaneId,
        cwd: String,
        root: PathBuf,
        store: Store,
        /// The board that saved (0 when none was open); the answer carries
        /// it back, so a board only takes the answers to its own saves.
        seq: u64,
    },
}

/// A pin or delete found no such note file.
pub const NOTE_GONE: &str = "the note is not in .lzr/ any more";

/// What a panel action did to a note.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
    Pinned,
    Unpinned,
    Deleted,
}

impl Change {
    /// The verb of the action, for a failure line.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Pinned => "pin",
            Self::Unpinned => "unpin",
            Self::Deleted => "delete",
        }
    }

    /// What the visible line says happened.
    fn done(self) -> &'static str {
        match self {
            Self::Pinned => "pinned",
            Self::Unpinned => "unpinned",
            Self::Deleted => "deleted",
        }
    }
}

/// Why a note was not written.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Failure {
    /// The folder (shown) cannot be written.
    ReadOnly(String),
    Io(String),
    /// The memory thread could not start or has stopped: nothing is read or
    /// saved.
    Unavailable(String),
    /// `.git/info/exclude` was changed (or refused) before this failure: the
    /// line says so and the cause follows it.
    AfterExclude(String, Box<Failure>),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LocalReply {
    /// What is due for engram, claimed, with the titles of every copy it
    /// has had.
    Mirror {
        pane: PaneId,
        store: PathBuf,
        plan: Plan,
        titles: Vec<String>,
        /// Observations of deleted notes engram refuses to delete.
        stuck: Vec<i64>,
    },
    Loaded {
        pane: PaneId,
        epoch: u32,
        /// `None` outside a git repository: nothing is remembered.
        root: Option<Root>,
        /// Notes this machine made and nobody changed.
        notes: Vec<LocalNote>,
        /// Notes made elsewhere or changed outside lazarobox: never used.
        foreign: usize,
        unreadable: usize,
        newer: usize,
        /// Note files past [`MAX_NOTES`]: not read.
        capped: usize,
        /// The private ledger could not be used: nothing is trusted.
        ledger: Option<LedgerError>,
        /// Unguessable, new for each load: the id in the delimiters of the
        /// block this load's notes are injected in. Empty means none.
        nonce: String,
        /// The nonce came from the clock: no system random source.
        weak_nonce: bool,
        /// The notes made elsewhere.
        others: Others,
    },
    Saved {
        pane: PaneId,
        id: String,
        cut: bool,
        /// Set only when this save wrote the file for the first time.
        gitignore: Option<GitignoreOutcome>,
        /// Something the save did on its own that the user should know.
        notice: Option<String>,
        /// The note as written, when the user made it: the chats show it.
        note: Option<LocalNote>,
    },
    /// A note the model asked for is written; the chats on `store` show it.
    Remembered {
        pane: PaneId,
        call: ModelCall,
        store: PathBuf,
        note: LocalNote,
        /// The id of the note this one replaced, after the user's yes.
        replaced: Option<String>,
        /// Set only when this save wrote the file for the first time.
        gitignore: Option<GitignoreOutcome>,
        /// Something the save did on its own that the user should know.
        notice: Option<String>,
    },
    /// A note the model asked for was not written.
    RememberFailed {
        pane: PaneId,
        call: ModelCall,
        failure: Failure,
    },
    /// A cleanup ran: the ids it removed, possibly none.
    Cleaned {
        pane: PaneId,
        store: PathBuf,
        removed: Vec<String>,
        /// Something the cleanup could not finish that the user should know.
        notice: Option<String>,
    },
    /// The answer about notes from others was remembered: `notes` are the ones
    /// now trusted (none for a no).
    Trusted {
        pane: PaneId,
        store: PathBuf,
        answer: bool,
        notes: Vec<LocalNote>,
    },
    /// The answer could not be remembered: nothing changed.
    TrustFailed {
        pane: PaneId,
        reason: String,
    },
    /// A cleanup could not run.
    CleanFailed {
        pane: PaneId,
        reason: String,
    },
    /// A pin, unpin or delete went through.
    Changed {
        pane: PaneId,
        id: String,
        change: Change,
        /// The store the change was made in: chats on it follow.
        store: PathBuf,
        /// Something the action could not finish that the user should know.
        notice: Option<String>,
    },
    /// A pin, unpin or delete did not go through: the note is as it was.
    NoteFailed {
        pane: PaneId,
        id: String,
        change: Change,
        store: PathBuf,
        reason: String,
    },
    /// The answer to a tasks load or save.
    Tasks {
        pane: PaneId,
        /// The board a load answers; `0` for a save.
        seq: u64,
        /// The repository whose tasks file this is about: the main checkout
        /// for a linked worktree, or the folder of a `plain` board. `None`
        /// when it is refused or unknown.
        repo: Option<PathBuf>,
        /// The tasks are of a folder with no repository.
        plain: bool,
        /// A folder the user must hear of: the one a `plain` board was opened
        /// in when its tasks are those of a folder above, or in a repository
        /// the folder on the way to its root that kept tasks of its own.
        other: Option<PathBuf>,
        reply: TasksReply,
    },
    Failed {
        pane: PaneId,
        failure: Failure,
    },
}

/// What the tasks file gave or took.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TasksReply {
    /// The folder takes no tasks (it is too broad): why.
    Refused(String),
    /// The file as read; an empty store when there is none yet.
    Loaded(Store),
    /// The file cannot be used: read-only, and it was not written.
    ReadOnly(ReadOnly),
    /// Written: the store with its new `rev`. `gitignore` is set only when
    /// this save wrote the file for the first time.
    Saved {
        store: Store,
        gitignore: Option<GitignoreOutcome>,
    },
    /// Another process wrote first: this is the file now, and nothing was
    /// written.
    Conflict(Store),
    Failed(Failure),
}

impl LocalCmd {
    pub fn pane(&self) -> PaneId {
        match self {
            Self::Load { pane, .. }
            | Self::Save { pane, .. }
            | Self::Remember { pane, .. }
            | Self::Pin { pane, .. }
            | Self::Delete { pane, .. }
            | Self::Cleanup { pane, .. }
            | Self::Trust { pane, .. }
            | Self::TasksLoad { pane, .. }
            | Self::TasksSave { pane, .. }
            | Self::Mirror { pane, .. }
            | Self::Mirrored { pane, .. } => *pane,
        }
    }
}

impl LocalCmd {
    /// The reply of a command that could not run: a model save is answered by
    /// its own failure, so the call it holds is never left waiting.
    pub fn failed(&self, failure: Failure) -> LocalReply {
        match self {
            Self::Remember { pane, call, .. } => LocalReply::RememberFailed {
                pane: *pane,
                call: *call,
                failure,
            },
            // The mirror is silent: nothing is due, and it is planned again.
            Self::Mirror { pane, root, .. } | Self::Mirrored { pane, root, .. } => {
                LocalReply::Mirror {
                    pane: *pane,
                    store: root.store.clone(),
                    plan: Plan::default(),
                    titles: Vec::new(),
                    stuck: Vec::new(),
                }
            }
            // The board waits for these: a save for its answer, a load for its
            // own `seq`.
            Self::TasksLoad { pane, seq, .. } => LocalReply::Tasks {
                pane: *pane,
                seq: *seq,
                repo: None,
                plain: false,
                other: None,
                reply: TasksReply::Failed(failure),
            },
            Self::TasksSave { pane, seq, .. } => LocalReply::Tasks {
                pane: *pane,
                seq: *seq,
                repo: None,
                plain: false,
                other: None,
                reply: TasksReply::Failed(failure),
            },
            _ => LocalReply::Failed {
                pane: self.pane(),
                failure,
            },
        }
    }
}

/// The most characters of the note text in the line of a model save.
const SAVED_SHOWN: usize = 80;

/// The line after the user let a model note replace another.
pub fn replaced_line(old: &str, new: &str) -> String {
    format!("memory: replaced {old} with {new}")
}

/// `memory: model saved [kind · area] <first 80 chars of the text> (id)`. The
/// text is the screened one; its line breaks are shown as spaces.
fn model_line(note: &LocalNote) -> String {
    let text = note.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let shown: String = text.chars().take(SAVED_SHOWN).collect();
    let tag = match note.area.as_str() {
        "" => note.kind.as_str().to_owned(),
        area => format!("{} \u{b7} {area}", note.kind.as_str()),
    };
    format!("memory: model saved [{tag}] {shown} ({})", note.id)
}

impl LocalReply {
    pub fn pane(&self) -> PaneId {
        match self {
            Self::Loaded { pane, .. }
            | Self::Saved { pane, .. }
            | Self::Remembered { pane, .. }
            | Self::RememberFailed { pane, .. }
            | Self::Changed { pane, .. }
            | Self::Cleaned { pane, .. }
            | Self::CleanFailed { pane, .. }
            | Self::Trusted { pane, .. }
            | Self::TrustFailed { pane, .. }
            | Self::NoteFailed { pane, .. }
            | Self::Tasks { pane, .. }
            | Self::Mirror { pane, .. }
            | Self::Failed { pane, .. } => *pane,
        }
    }

    /// The visible lines of this outcome, in order. Empty when there is
    /// nothing to say.
    pub fn lines(&self) -> Vec<String> {
        let notes = |n: usize| format!("{n} note{}", if n == 1 { "" } else { "s" });
        match self {
            Self::Mirror { .. } => Vec::new(),
            // Not a failure to announce: `/memory` says it when asked.
            Self::Loaded { root: None, .. } => Vec::new(),
            Self::Loaded {
                foreign,
                unreadable,
                newer,
                capped,
                ledger,
                weak_nonce,
                others,
                ..
            } => [
                (
                    usize::from(ledger.is_some()),
                    match ledger {
                        Some(LedgerError::Newer) => "memory: the private ledger was made by a newer lazarobox; no note is trusted".to_owned(),
                        _ => "memory: the private ledger is damaged; no note is trusted until it is repaired".to_owned(),
                    },
                ),
                (
                    *foreign,
                    if others.awaiting() {
                        format!(
                            "memory: {} from others (not created on this machine): open /memory to review them; t trusts or not",
                            notes(others.strangers.len())
                        )
                    } else {
                        format!(
                            "memory: {} from others ignored (not created on this machine)",
                            notes(*foreign)
                        )
                    },
                ),
                (
                    *unreadable,
                    format!(
                        "memory: skipped {} in .lzr/",
                        notes(*unreadable).replace("note", "unreadable note")
                    ),
                ),
                (
                    *newer,
                    format!("memory: skipped {} made by a newer lazarobox", notes(*newer)),
                ),
                (
                    usize::from(*weak_nonce),
                    "memory: no system random source; using a weaker id".to_owned(),
                ),
                (
                    *capped,
                    format!(
                        "memory: only the first {MAX_NOTES} notes in .lzr/ were read; {capped} more were left out"
                    ),
                ),
            ]
            .into_iter()
            .filter(|(count, _)| *count > 0)
            .map(|(_, line)| line)
            .collect(),
            Self::Saved {
                cut,
                gitignore,
                notice,
                note,
                ..
            } => cut
                .then(|| CUT_LINE.to_owned())
                .into_iter()
                .chain(gitignore.iter().filter_map(GitignoreOutcome::line))
                .chain(notice.clone())
                .chain(note.is_some().then(|| "memory: note added".to_owned()))
                .collect(),
            Self::Remembered {
                note,
                replaced,
                gitignore,
                notice,
                ..
            } => [model_line(note)]
                .into_iter()
                .chain(replaced.iter().map(|old| replaced_line(old, &note.id)))
                .chain(gitignore.iter().filter_map(GitignoreOutcome::line))
                .chain(notice.clone())
                .collect(),
            Self::RememberFailed { pane, failure, .. } => Self::Failed {
                pane: *pane,
                failure: failure.clone(),
            }
            .lines(),
            Self::Cleaned {
                removed, notice, ..
            } => vec![match notice {
                Some(notice) => format!("{} ({notice})", cleanup::line(removed.len())),
                None => cleanup::line(removed.len()),
            }],
            Self::Trusted {
                answer: true,
                notes: trusted,
                ..
            } => vec![format!(
                "memory: {} from others trusted; used as data only",
                notes(trusted.len())
            )],
            Self::Trusted { answer: false, .. } => {
                vec!["memory: notes from others are not used (t in /memory changes this)".to_owned()]
            }
            Self::TrustFailed { reason, .. } => vec![format!(
                "memory: could not save the answer ({reason}); notes from others stay unused"
            )],
            Self::CleanFailed { reason, .. } => {
                vec![format!("memory: cleanup failed ({reason})")]
            }
            Self::Changed { change, notice, .. } => vec![match notice {
                Some(notice) => format!("memory: note {} ({notice})", change.done()),
                None => format!("memory: note {}", change.done()),
            }],
            Self::NoteFailed { change, reason, .. } => {
                vec![format!(
                    "memory: could not {} the note ({reason})",
                    change.verb()
                )]
            }
            // The board says what it has to; the chats have nothing to add.
            Self::Tasks { .. } => Vec::new(),
            Self::Failed {
                pane,
                failure: Failure::AfterExclude(line, cause),
            } => std::iter::once(line.clone())
                .chain(
                    Self::Failed {
                        pane: *pane,
                        failure: (**cause).clone(),
                    }
                    .lines(),
                )
                .collect(),
            Self::Failed {
                failure: Failure::ReadOnly(path),
                ..
            } => {
                vec![format!("memory not saved: {path} is read-only")]
            }
            Self::Failed {
                failure: Failure::Unavailable(reason),
                ..
            } => vec![format!(
                "memory: not available ({reason}); notes are not read or saved"
            )],
            Self::Failed {
                failure: Failure::Io(reason),
                ..
            } => vec![format!(
                "memory: cannot write .lzr/ ({reason}); notes from this chat are not saved"
            )],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loaded(root: bool, foreign: usize, unreadable: usize, newer: usize) -> LocalReply {
        LocalReply::Loaded {
            pane: PaneId::FIRST,
            epoch: 0,
            root: root.then(|| Root {
                store: "/r".into(),
                area: ".".into(),
            }),
            notes: Vec::new(),
            foreign,
            unreadable,
            newer,
            capped: 0,
            ledger: None,
            nonce: String::new(),
            weak_nonce: false,
            others: Others::default(),
        }
    }

    #[test]
    fn a_weak_nonce_is_said_once_with_the_load() {
        let weak = |weak_nonce| match loaded(true, 0, 0, 0) {
            LocalReply::Loaded {
                pane,
                epoch,
                root,
                notes,
                foreign,
                unreadable,
                newer,
                capped,
                ledger,
                nonce,
                ..
            } => LocalReply::Loaded {
                pane,
                epoch,
                root,
                notes,
                foreign,
                unreadable,
                newer,
                capped,
                ledger,
                nonce,
                weak_nonce,
                others: Others::default(),
            },
            other => other,
        };
        assert_eq!(weak(false).lines(), Vec::<String>::new());
        assert_eq!(
            weak(true).lines(),
            ["memory: no system random source; using a weaker id"]
        );
    }

    #[test]
    fn a_damaged_or_newer_ledger_is_said_before_the_notes_it_makes_foreign() {
        let with = |ledger| match loaded(true, 3, 0, 0) {
            LocalReply::Loaded {
                pane,
                epoch,
                root,
                notes,
                foreign,
                unreadable,
                newer,
                capped,
                ..
            } => LocalReply::Loaded {
                pane,
                epoch,
                root,
                notes,
                foreign,
                unreadable,
                newer,
                capped,
                ledger: Some(ledger),
                nonce: String::new(),
                weak_nonce: false,
                others: Others::default(),
            },
            other => other,
        };
        assert_eq!(
            with(LedgerError::Damaged).lines()[0],
            "memory: the private ledger is damaged; no note is trusted until it is repaired"
        );
        assert_eq!(
            with(LedgerError::Newer).lines()[0],
            "memory: the private ledger was made by a newer lazarobox; no note is trusted"
        );
        assert_eq!(with(LedgerError::Newer).lines().len(), 2);
    }

    #[test]
    fn a_clean_load_says_nothing() {
        assert!(loaded(true, 0, 0, 0).lines().is_empty());
    }

    #[test]
    fn no_git_repository_adds_no_line() {
        assert!(loaded(false, 0, 0, 0).lines().is_empty());
    }

    #[test]
    fn one_note_from_a_newer_lazarobox_is_singular() {
        assert_eq!(
            loaded(true, 0, 0, 1).lines(),
            ["memory: skipped 1 note made by a newer lazarobox"]
        );
    }

    #[test]
    fn foreign_unreadable_and_newer_notes_each_get_a_line() {
        assert_eq!(
            loaded(true, 5, 2, 3).lines(),
            [
                "memory: 5 notes from others ignored (not created on this machine)",
                "memory: skipped 2 unreadable notes in .lzr/",
                "memory: skipped 3 notes made by a newer lazarobox",
            ]
        );
        assert_eq!(
            loaded(true, 1, 1, 0).lines(),
            [
                "memory: 1 note from others ignored (not created on this machine)",
                "memory: skipped 1 unreadable note in .lzr/",
            ]
        );
    }

    #[test]
    fn a_save_shows_the_cut_and_the_gitignore_outcome() {
        let saved = LocalReply::Saved {
            pane: PaneId::FIRST,
            id: "n-1".into(),
            cut: true,
            gitignore: Some(GitignoreOutcome::Excluded),
            notice: None,
            note: None,
        };
        assert_eq!(
            saved.lines(),
            [
                CUT_LINE.to_owned(),
                "added .lzr/ to .git/info/exclude (remove the entry to share memory through git)"
                    .to_owned()
            ]
        );
    }

    #[test]
    fn an_unavailable_memory_says_so() {
        let reply = LocalReply::Failed {
            pane: PaneId::FIRST,
            failure: Failure::Unavailable("out of threads".into()),
        };
        assert_eq!(
            reply.lines(),
            ["memory: not available (out of threads); notes are not read or saved"]
        );
    }

    #[test]
    fn a_failed_save_says_why() {
        let failed = |failure| LocalReply::Failed {
            pane: PaneId::FIRST,
            failure,
        };
        assert_eq!(
            failed(Failure::ReadOnly("/r".into())).lines(),
            ["memory not saved: /r is read-only"]
        );
        assert_eq!(
            failed(Failure::Io("disk full".into())).lines(),
            ["memory: cannot write .lzr/ (disk full); notes from this chat are not saved"]
        );
    }

    #[test]
    fn a_pin_unpin_or_delete_says_what_happened() {
        let changed = |change| LocalReply::Changed {
            pane: PaneId::FIRST,
            id: "n-1".into(),
            change,
            store: "/r".into(),
            notice: None,
        };
        assert_eq!(changed(Change::Pinned).lines(), ["memory: note pinned"]);
        assert_eq!(changed(Change::Unpinned).lines(), ["memory: note unpinned"]);
        assert_eq!(changed(Change::Deleted).lines(), ["memory: note deleted"]);
    }

    #[test]
    fn a_notice_of_a_change_is_part_of_its_line() {
        let reply = LocalReply::Changed {
            pane: PaneId::FIRST,
            id: "n-1".into(),
            change: Change::Deleted,
            store: "/r".into(),
            notice: Some("its ledger entry could not be removed".into()),
        };
        assert_eq!(
            reply.lines(),
            ["memory: note deleted (its ledger entry could not be removed)"]
        );
    }

    #[test]
    fn a_failed_pin_or_delete_says_the_action_and_why() {
        let failed = |change| LocalReply::NoteFailed {
            pane: PaneId::FIRST,
            id: "n-1".into(),
            store: "/r".into(),
            change,
            reason: "not a note of this machine".into(),
        };
        assert_eq!(
            failed(Change::Pinned).lines(),
            ["memory: could not pin the note (not a note of this machine)"]
        );
        assert_eq!(
            failed(Change::Deleted).lines(),
            ["memory: could not delete the note (not a note of this machine)"]
        );
    }

    fn stranger(text: &str) -> LocalNote {
        use crate::core::ai::memory::local::{
            ledger::note_id,
            note::{NewNote, Origin},
        };
        let new = NewNote::new("decision", ".", text, Origin::User).unwrap();
        LocalNote::from_new(new, note_id("m-other", 1, 1, text), "m-other".into(), 1)
    }

    fn others_load(foreign: usize, trust: Option<bool>, strangers: usize) -> LocalReply {
        let LocalReply::Loaded {
            pane,
            epoch,
            root,
            notes,
            unreadable,
            newer,
            capped,
            ledger,
            nonce,
            weak_nonce,
            ..
        } = loaded(true, foreign, 0, 0)
        else {
            unreachable!()
        };
        LocalReply::Loaded {
            pane,
            epoch,
            root,
            notes,
            foreign,
            unreadable,
            newer,
            capped,
            ledger,
            nonce,
            weak_nonce,
            others: Others {
                trust,
                trusted: Vec::new(),
                strangers: (0..strangers).map(|i| stranger(&format!("n{i}"))).collect(),
            },
        }
    }

    #[test]
    fn a_pending_decision_replaces_the_ignored_line_with_the_wait() {
        let wait = |n: &str| {
            format!(
                "memory: {n} from others (not created on this machine): open /memory to review them; t trusts or not"
            )
        };
        assert_eq!(others_load(2, None, 2).lines(), [wait("2 notes")]);
        assert_eq!(others_load(1, None, 1).lines(), [wait("1 note")]);
        // Trusted before, one new note after a pull: asked again.
        assert_eq!(others_load(1, Some(true), 1).lines(), [wait("1 note")]);
    }

    #[test]
    fn a_decline_keeps_the_ignored_line_and_asks_nothing() {
        assert_eq!(
            others_load(2, Some(false), 2).lines(),
            ["memory: 2 notes from others ignored (not created on this machine)"]
        );
        // The S1 line for a load that holds nothing back (damaged ledger).
        assert_eq!(
            others_load(3, None, 0).lines(),
            ["memory: 3 notes from others ignored (not created on this machine)"]
        );
    }

    #[test]
    fn the_answer_says_what_it_did() {
        let said = |answer, n| {
            LocalReply::Trusted {
                pane: PaneId::FIRST,
                store: "/r".into(),
                answer,
                notes: (0..n).map(|i| stranger(&format!("t{i}"))).collect(),
            }
            .lines()
        };
        assert_eq!(
            said(true, 2),
            ["memory: 2 notes from others trusted; used as data only"]
        );
        assert_eq!(
            said(true, 1),
            ["memory: 1 note from others trusted; used as data only"]
        );
        assert_eq!(
            said(false, 0),
            ["memory: notes from others are not used (t in /memory changes this)"]
        );
        let failed = LocalReply::TrustFailed {
            pane: PaneId::FIRST,
            reason: "disk full".into(),
        };
        assert_eq!(
            failed.lines(),
            ["memory: could not save the answer (disk full); notes from others stay unused"]
        );
    }

    #[test]
    fn awaiting_needs_notes_not_used_and_no_decline() {
        let others = |trust, n: usize| Others {
            trust,
            trusted: Vec::new(),
            strangers: (0..n).map(|i| stranger(&format!("w{i}"))).collect(),
        };
        assert!(others(None, 1).awaiting());
        assert!(others(Some(true), 2).awaiting());
        assert!(!others(Some(false), 2).awaiting());
        assert!(!others(None, 0).awaiting());
    }

    #[test]
    fn the_new_commands_belong_to_their_pane() {
        let root = Root {
            store: "/r".into(),
            area: ".".into(),
        };
        let pin = LocalCmd::Pin {
            pane: PaneId::FIRST,
            root: root.clone(),
            id: "n-1".into(),
            pinned: true,
        };
        let del = LocalCmd::Delete {
            pane: PaneId::FIRST,
            root,
            id: "n-1".into(),
        };
        assert_eq!((pin.pane(), del.pane()), (PaneId::FIRST, PaneId::FIRST));
    }

    fn model_note(text: &str, area: &str) -> LocalNote {
        let mut new =
            NewNote::new("bugfix", area, text, super::super::note::Origin::Model).unwrap();
        new.refs = Vec::new();
        LocalNote::from_new(new, "n-abc1".into(), "m-1".into(), 1)
    }

    fn call() -> ModelCall {
        ModelCall {
            turn: 3,
            call: CallId(7),
        }
    }

    // Owner decision (S4a, Q1): the line of a model save names the kind, the
    // area, the first 80 characters of the masked text and the id.
    #[test]
    fn a_model_save_line_has_the_kind_area_text_and_id() {
        let long = format!("first line\nsecond {}", "x".repeat(200));
        let saved = LocalReply::Remembered {
            pane: PaneId::FIRST,
            call: call(),
            store: "/r".into(),
            note: model_note(&long, "src/app"),
            replaced: None,
            gitignore: Some(GitignoreOutcome::Excluded),
            notice: Some("a notice".into()),
        };
        let lines = saved.lines();
        let text: String = "first line second ".to_owned() + &"x".repeat(62);
        assert_eq!(text.chars().count(), 80);
        assert_eq!(
            lines[0],
            format!("memory: model saved [bugfix \u{b7} src/app] {text} (n-abc1)")
        );
        assert_eq!(
            lines.len(),
            3,
            "the .gitignore outcome and the notice follow"
        );
        assert_eq!(lines[2], "a notice");
    }

    #[test]
    fn a_model_save_without_an_area_shows_the_kind_only() {
        let saved = LocalReply::Remembered {
            pane: PaneId::FIRST,
            call: call(),
            store: "/r".into(),
            note: model_note("short", ""),
            replaced: None,
            gitignore: None,
            notice: None,
        };
        assert_eq!(
            saved.lines(),
            ["memory: model saved [bugfix] short (n-abc1)"]
        );
    }

    #[test]
    fn a_replacement_adds_the_line_that_names_both_notes() {
        let saved = LocalReply::Remembered {
            pane: PaneId::FIRST,
            call: call(),
            store: "/r".into(),
            note: model_note("short", ""),
            replaced: Some("n-old1".into()),
            gitignore: None,
            notice: None,
        };
        assert_eq!(saved.lines()[1], "memory: replaced n-old1 with n-abc1");
    }

    // A thread that cannot run a model save answers with the call, so the
    // model is never left waiting; any other command keeps the plain failure.
    #[test]
    fn a_command_that_cannot_run_fails_with_its_own_call() {
        let root = Root {
            store: "/r".into(),
            area: ".".into(),
        };
        let new = NewNote::new("bugfix", ".", "x", super::super::note::Origin::Model).unwrap();
        let remember = LocalCmd::Remember {
            pane: PaneId::FIRST,
            root: root.clone(),
            note: new.clone(),
            call: call(),
            replace: None,
        };
        let failure = Failure::Unavailable("gone".into());
        assert_eq!(
            remember.failed(failure.clone()),
            LocalReply::RememberFailed {
                pane: PaneId::FIRST,
                call: call(),
                failure: failure.clone()
            }
        );
        let save = LocalCmd::Save {
            pane: PaneId::FIRST,
            root,
            note: new,
        };
        assert_eq!(
            save.failed(failure.clone()),
            LocalReply::Failed {
                pane: PaneId::FIRST,
                failure
            }
        );
        assert_eq!(remember.pane(), PaneId::FIRST);
    }

    #[test]
    fn a_tasks_command_that_cannot_run_answers_the_board() {
        let failure = Failure::Unavailable("gone".into());
        let load = LocalCmd::TasksLoad {
            pane: PaneId::FIRST,
            cwd: "/r".into(),
            root: None,
            seq: 4,
        };
        assert_eq!(
            load.failed(failure.clone()),
            LocalReply::Tasks {
                pane: PaneId::FIRST,
                seq: 4,
                repo: None,
                plain: false,
                other: None,
                reply: TasksReply::Failed(failure.clone()),
            }
        );
        let save = LocalCmd::TasksSave {
            pane: PaneId::FIRST,
            cwd: "/r".into(),
            root: "/r".into(),
            store: Store::empty(),
            seq: 6,
        };
        assert_eq!(
            save.failed(failure.clone()),
            LocalReply::Tasks {
                pane: PaneId::FIRST,
                seq: 6,
                repo: None,
                plain: false,
                other: None,
                reply: TasksReply::Failed(failure),
            }
        );
    }

    #[test]
    fn a_failed_model_save_says_why_like_any_failure() {
        let failed = LocalReply::RememberFailed {
            pane: PaneId::FIRST,
            call: call(),
            failure: Failure::ReadOnly("/r/.lzr".into()),
        };
        assert_eq!(failed.lines(), ["memory not saved: /r/.lzr is read-only"]);
    }
}
