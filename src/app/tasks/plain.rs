//! The board of a folder with no repository: its agents work in the folder
//! itself, so what is about separate copies does not apply and says so. A path
//! or a branch a hand edit left in the file is never used here.

use super::*;
use crate::core::{
    ai::{memory::local::STORE_DIR, sanitize},
    tasks::store::TASKS_FILE,
    width,
};

/// The columns a notice keeps for its other words, and the fewest of a path.
const NOTICE_WORDS: usize = 53;
const PATH_MIN: usize = 27;

const NO_COPY: &str = "tasks: nothing to set up: agents work in this folder itself; a launches one";
const NOTHING_TO_CLEAN: &str = "tasks: nothing to clean up: agents work in this folder itself";
const NOTHING_TO_CHECK: &str = "tasks: nothing to check: what agents change is already here";
const NO_AGENTS_YET: &str = "tasks: agents cannot work in this folder yet";
/// The keys of the result line, and what `u` says.
pub(super) const RESULT_KEYS: &str = "e edits the note, Esc closes";
pub(super) const NOTHING_TO_READ: &str =
    "tasks: nothing to read again: the result here is the note, e edits it";
pub(super) const ELSEWHERE: &str = "tasks: that agent's task is in another folder";

impl Board {
    /// Why `key` does nothing in this folder, when it does not.
    pub(super) fn not_here(&self, key: char) -> Option<String> {
        let why = match (&self.view, key) {
            (View::Refused(why), _) => why,
            (_, 's') if self.plain => NO_COPY,
            (_, 'a') if self.plain => NO_AGENTS_YET,
            (_, 'c') if self.plain => NOTHING_TO_CLEAN,
            (_, 'R') if self.plain => NOTHING_TO_CHECK,
            _ => return None,
        };
        Some(why.to_owned())
    }

    /// Whether the footer offers `hint` of the task column.
    pub fn offers(&self, hint: &str) -> bool {
        match self.view {
            View::Refused(_) => hint == "Tab tiles",
            _ => !(self.plain && matches!(hint, "s worktree" | "a agent")),
        }
    }

    /// The name of the folder the tasks are of, when it is no repository.
    pub fn folder(&self) -> Option<String> {
        let name = self.repo().file_name().filter(|_| self.plain)?;
        Some(sanitize::clean(&name.to_string_lossy()))
    }

    /// The worktree recorded for `task`; in a plain folder none counts.
    pub(super) fn tree_of<'a>(&self, task: &'a Task) -> Option<&'a String> {
        task.worktree.as_ref().filter(|_| !self.plain)
    }
}

impl App {
    /// Whether the open board is of a folder with no repository.
    pub(super) fn on_plain(&self) -> bool {
        self.tasks.as_ref().is_some_and(|b| b.plain)
    }

    /// Whether the folder takes no tasks and its column has the keys: said.
    pub(super) fn refuses_keys(&mut self) -> bool {
        let board = self.tasks.as_ref();
        let why = board.and_then(|b| match &b.view {
            View::Refused(why) if !b.tiles_focus => Some(why.clone()),
            _ => None,
        });
        let refused = why.is_some();
        self.notice = why.or(self.notice.take());
        refused
    }

    /// `path` with the home folder as `~`, clean and whole.
    pub(super) fn whole_path(&self, path: &Path) -> String {
        sanitize::clean(&self.home_label(path))
    }

    /// `path` as a notice shows it: cut at its start when it does not fit.
    fn shown_path(&self, path: &Path) -> String {
        let room = usize::from(self.screen.body.width).saturating_sub(NOTICE_WORDS);
        width::last(&self.whole_path(path), room.max(PATH_MIN))
    }

    /// What a board says once, on open, when its tasks are of a folder above the
    /// opened one, or when a repository hides those `other` kept.
    pub(super) fn opened_line(&self, root: &Path, plain: bool, other: &Path) -> String {
        match plain {
            true => format!(
                "tasks: this is the board of {}, above this folder",
                self.shown_path(root)
            ),
            false => format!(
                "tasks: older tasks are in {}/{STORE_DIR}/{TASKS_FILE}",
                self.shown_path(other)
            ),
        }
    }

    /// What an unbound key says: the keys, but those that do nothing here.
    pub(super) fn keys_line(&self) -> String {
        let plain = self.on_plain();
        let gone = ["s worktree, ", "c cleans up, ", "R checks merges, "];
        let gone = gone.iter().filter(|_| plain);
        gone.fold(KEYS_LINE.to_owned(), |line, key| line.replace(key, ""))
    }
}
