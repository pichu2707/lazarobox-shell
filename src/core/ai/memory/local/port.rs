//! The port between the app and the local memory thread: plain values, like
//! the engram `MemCmd`. Every outcome is typed and has its visible line.

use std::path::PathBuf;

use super::{
    cleanup,
    gitignore::GitignoreOutcome,
    ledger::LedgerError,
    note::{CUT_LINE, LocalNote, NewNote},
};
use crate::core::layout::PaneId;

/// The most note files read in one load; the rest are counted and left out.
pub const MAX_NOTES: usize = 5000;

/// The line for a folder outside any git repository.
pub const NO_GIT_LINE: &str =
    "memory: no git repository here; nothing is remembered for this folder";

/// Where a chat's memory is: the store root (the main checkout for a linked
/// worktree) and the area of the chat folder.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Root {
    pub store: PathBuf,
    pub area: String,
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
    /// Remove the duplicate and stale notes of this machine (D10).
    /// `cwd` is the chat folder: its work root, next to the store, is a place a
    /// path may still be.
    Cleanup {
        pane: PaneId,
        root: Root,
        cwd: String,
    },
}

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
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LocalReply {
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
    },
    Saved {
        pane: PaneId,
        id: String,
        cut: bool,
        /// Set only when this save created `.lzr/`.
        gitignore: Option<GitignoreOutcome>,
        /// Something the save did on its own that the user should know.
        notice: Option<String>,
        /// The note as written, when the user made it: the chats show it.
        note: Option<LocalNote>,
    },
    /// A cleanup ran: the ids it removed, possibly none.
    Cleaned {
        pane: PaneId,
        store: PathBuf,
        removed: Vec<String>,
        /// Something the cleanup could not finish that the user should know.
        notice: Option<String>,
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
    Failed {
        pane: PaneId,
        failure: Failure,
    },
}

impl LocalCmd {
    pub fn pane(&self) -> PaneId {
        match self {
            Self::Load { pane, .. }
            | Self::Save { pane, .. }
            | Self::Pin { pane, .. }
            | Self::Delete { pane, .. }
            | Self::Cleanup { pane, .. } => *pane,
        }
    }
}

impl LocalReply {
    pub fn pane(&self) -> PaneId {
        match self {
            Self::Loaded { pane, .. }
            | Self::Saved { pane, .. }
            | Self::Changed { pane, .. }
            | Self::Cleaned { pane, .. }
            | Self::CleanFailed { pane, .. }
            | Self::NoteFailed { pane, .. }
            | Self::Failed { pane, .. } => *pane,
        }
    }

    /// The visible lines of this outcome, in order. Empty when there is
    /// nothing to say.
    pub fn lines(&self) -> Vec<String> {
        let notes = |n: usize| format!("{n} note{}", if n == 1 { "" } else { "s" });
        match self {
            Self::Loaded { root: None, .. } => vec![NO_GIT_LINE.to_owned()],
            Self::Loaded {
                foreign,
                unreadable,
                newer,
                capped,
                ledger,
                weak_nonce,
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
                    format!(
                        "memory: {} from others ignored (not created on this machine)",
                        notes(*foreign)
                    ),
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
            Self::Cleaned {
                removed, notice, ..
            } => vec![match notice {
                Some(notice) => format!("{} ({notice})", cleanup::line(removed.len())),
                None => cleanup::line(removed.len()),
            }],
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
    fn no_git_repository_says_so() {
        assert_eq!(
            loaded(false, 0, 0, 0).lines(),
            ["memory: no git repository here; nothing is remembered for this folder"]
        );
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
            gitignore: Some(GitignoreOutcome::Added),
            notice: None,
            note: None,
        };
        assert_eq!(
            saved.lines(),
            [
                CUT_LINE.to_owned(),
                "added .lzr/ to .gitignore (remove the entry to share memory through git)"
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
}
