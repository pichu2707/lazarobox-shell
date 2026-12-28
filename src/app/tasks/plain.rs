//! The board of a folder with no repository: its agents work in the folder
//! itself, so what is about separate copies does not apply and says so. A path
//! or a branch a hand edit left in the file is never used here.

use super::*;
use crate::core::{
    ai::{memory::local::STORE_DIR, sanitize},
    tasks::store::TASKS_FILE,
    width,
};
use unicode_width::UnicodeWidthStr;

/// The columns a notice keeps for its other words, and the fewest of a path.
const NOTICE_WORDS: usize = 53;
const PATH_MIN: usize = 27;

const NO_COPY: &str = "tasks: nothing to set up: agents work in this folder itself; a launches one";
const NOTHING_TO_CLEAN: &str = "tasks: nothing to clean up: agents work in this folder itself";
const WIDEN_FOR_PATH: &str = "tasks: widen the terminal to read the folder";
const NOTHING_TO_CHECK: &str = "tasks: nothing to check: what agents change is already here";
const NOTHING_TO_MERGE: &str = "tasks: nothing to merge: what agents change is already here";
/// The keys of the result line, and what `u` says.
pub(super) const RESULT_KEYS: &str = "e edits the note, Esc closes";
pub(super) const NOTHING_TO_READ: &str =
    "tasks: nothing to read again: the result here is the note, e edits it";
pub(super) const NO_IDS: &str = "tasks: no task ids are left in this folder";
pub(super) const ELSEWHERE: &str = "tasks: that agent's task is in another folder";

impl Board {
    /// Why `key` does nothing in this folder, when it does not.
    pub(super) fn not_here(&self, key: char) -> Option<String> {
        let why = match (&self.view, key) {
            (View::Refused(why), _) => why,
            (_, 's') if self.plain => NO_COPY,
            (_, 'c') if self.plain => NOTHING_TO_CLEAN,
            (_, 'R') if self.plain => NOTHING_TO_CHECK,
            (_, 'M') if self.plain => NOTHING_TO_MERGE,
            _ => return None,
        };
        Some(why.to_owned())
    }

    /// Whether the footer offers `hint` of the task column.
    pub fn offers(&self, hint: &str) -> bool {
        match self.view {
            View::Refused(_) => hint == "Tab tiles",
            _ => !(self.plain && hint == "s worktree"),
        }
    }

    /// The name of the folder the tasks are of, when it is no repository.
    pub fn folder(&self) -> Option<String> {
        let name = self.repo().file_name().filter(|_| self.plain)?;
        Some(sanitize::clean(&name.to_string_lossy()))
    }

    /// Where the agents work, for a picker of `width` columns, when it is not
    /// the opened folder and leaves room for the picker's own words.
    pub(super) fn pick_place(&self, width: usize) -> String {
        let room = width.saturating_sub(45 + "in  \u{b7} ".chars().count());
        let place = (self.wide.as_ref()).filter(|(path, _)| room >= path.width().min(PATH_MIN));
        place.map_or_else(String::new, |(path, _)| {
            format!("in {} \u{b7} ", width::last(path, room))
        })
    }

    /// Whether the folder is wider than the opened one and nobody was asked.
    pub(super) fn asks_wide(&self) -> bool {
        matches!(self.wide, Some((_, false)))
    }

    /// The question of the first launch, or else of the board's chat, in a
    /// folder wider than the opened one, and whether `y` may answer it in
    /// `width` columns. The path is whole while the shortest words leave room
    /// for it; a cut one says how much is hidden, and `y` does not answer one
    /// there is no room to say it of. The keys are on the line at any width.
    pub(super) fn ask_wide(&self, launch: bool, width: usize) -> Option<(String, bool)> {
        let (path, _) = self.wide.as_ref()?;
        let (who, yes) = match launch {
            true => ("agents work", "y launches"),
            false => ("the chat works", "y opens it"),
        };
        let long = format!("{who} in all of {path}; {yes}, other keys cancel");
        if long.width() <= width {
            return Some((long + " \u{b7} not only here", true));
        }
        let keys = format!("{yes}, else cancels");
        let rest = format!("? {keys}");
        let room = width.saturating_sub("all of ".len() + rest.len());
        if path.width() <= room {
            return Some((format!("all of {path}{rest}"), true));
        }
        // The count is never longer than that of the whole path.
        let total = path.chars().count();
        for words in ["chars hidden", "hidden"] {
            let note = |hidden: usize| format!(" ({hidden} {words})");
            let left = room.saturating_sub(note(total).len());
            // The ellipsis and one character of the path at least.
            if left >= 2 {
                let kept = width::last(path, left);
                let hidden = total - kept.chars().count().saturating_sub(1);
                return Some((format!("all of {kept}{}{rest}", note(hidden)), true));
            }
        }
        match room >= 2 {
            true => Some((format!("all of {}{rest}", width::last(path, room)), false)),
            false => Some((keys, false)),
        }
    }

    /// The worktree recorded for `task`; in a plain folder none counts.
    pub(super) fn tree_of<'a>(&self, task: &'a Task) -> Option<&'a String> {
        task.worktree.as_ref().filter(|_| !self.plain)
    }
}

/// The agents of a folder as a sentence names them: `#1's chat, #2's claude`.
/// The second only where the question still shows its `y` in 80 columns.
fn who(others: &[(TaskId, String)]) -> String {
    let name = |count| {
        let named = others.iter().take(count);
        let mut names: Vec<String> = named.map(|(id, k)| format!("#{}'s {k}", id.0)).collect();
        let more = others.len() - names.len();
        names.extend((more > 0).then(|| format!("{more} more")));
        names.join(", ")
    };
    Some(name(2))
        .filter(|two| two.width() <= 44)
        .unwrap_or_else(|| name(1))
}

/// [`who`] with what they share, true of a folder above or below too.
fn here(others: &[(TaskId, String)]) -> String {
    let verb = ["works", "work"][usize::from(others.len() > 1)];
    format!("{} {verb} on these files too", who(others))
}

impl App {
    /// The running agents of the tasks of folder `root`, but the one of `but`,
    /// and of a folder in it or above it, which is named: they change the same
    /// files. Whether all are chats goes with them.
    fn others_in(&self, root: &Path, but: Option<PaneId>) -> (Vec<(TaskId, String)>, bool) {
        let runs = |p: PaneId| self.panes.get(&p).is_some_and(|s| !s.is_ended());
        let near = |dir: &Path| dir.starts_with(root) || root.starts_with(dir);
        let of = self.task_links.iter().filter(|(key, _)| near(&key.repo));
        let links = of.flat_map(|(key, links)| links.iter().map(move |l| (key, l)));
        let mut chats = true;
        let mut others: Vec<_> = links
            .filter(|(_, l)| Some(l.pane()) != but && runs(l.pane()))
            .map(|(key, l)| {
                let kind = match l {
                    Link::Chat(_) => "chat",
                    Link::Term(term) => term.program,
                };
                chats &= kind == "chat";
                let dir = key.repo.file_name().filter(|_| key.repo != root);
                let dir = dir.map(|d| width::cut(&sanitize::clean(&d.to_string_lossy()), 16));
                let dir = dir.map(|d| format!(" ({d})"));
                (key.id, format!("{kind}{}", dir.unwrap_or_default()))
            })
            .collect();
        others.sort_unstable();
        (others, chats)
    }

    /// The question of launching where another agent works, when one of them
    /// is a terminal agent: nothing checks what it writes.
    pub(super) fn ask_overlap(&self, choice: Choice) -> Option<String> {
        let board = self.tasks.as_ref().filter(|b| b.plain)?;
        let (others, chats) = self.others_in(board.repo(), None);
        ((choice.at > 0 || !chats) && !others.is_empty()).then(|| {
            format!(
                "{}; y launches, other keys cancel \u{b7} they can overwrite each other's files",
                here(&others)
            )
        })
    }

    /// What a chat that opened in the folder `root` says when only other chats
    /// work there, as nobody was asked: an edit is refused when its file changed
    /// after that chat prepared it, though not one prepared later. The
    /// notice is short, as the bar shares its row; the chat has it whole.
    pub(super) fn overlap_lines(&self, root: &Path, pane: PaneId) -> Option<(String, String)> {
        let (others, chats) = self.others_in(root, Some(pane));
        let all = ["both", "all"][usize::from(others.len() > 1)];
        (chats && !others.is_empty()).then(|| {
            let notice = format!("tasks: shares files with {}", who(&others));
            let line = format!("{}: {all} can change them.", here(&others));
            (notice, line)
        })
    }

    /// `line` as a folder with no repository has it, where `u` reads nothing.
    pub(super) fn plain_words(&self, line: String) -> String {
        match self.on_plain() {
            true => (line.replace("v then u reads one", "v then e writes one"))
                .replace("the git thread", "the reader"),
            false => line,
        }
    }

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

    /// `path` with the home folder as `~`, whole, with what would not show
    /// written out: `y` answers a question that names it.
    pub(super) fn whole_path(&self, path: &Path) -> String {
        sanitize::visible(&self.home_label(path))
    }

    /// `path` as a notice shows it: cut at its start when it does not fit.
    fn shown_path(&self, path: &Path) -> String {
        let room = usize::from(self.screen.body.width).saturating_sub(NOTICE_WORDS);
        width::last(&self.whole_path(path), room.max(PATH_MIN))
    }

    /// Only `y` lets the agents or the chat of the board work in the wider
    /// folder; what waited for it goes on.
    pub(super) fn on_wide_key(
        &mut self,
        (launch, armed): (Option<(TaskId, Choice)>, Option<Instant>),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if let Some(armed) = self.waits(armed, key, held) {
            return self.keep(Mode::Wide(launch, armed));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(launch::CANCELLED.to_owned());
            return Vec::new();
        }
        let width = usize::from(self.board_parts(self.board_area()).footer.width);
        let board = self.tasks.as_ref();
        if board
            .and_then(|b| b.ask_wide(launch.is_some(), width))
            .is_some_and(|(_, readable)| !readable)
        {
            self.notice = Some(WIDEN_FOR_PATH.to_owned());
            return self.keep(Mode::Wide(launch, None));
        }
        if let Some((_, told)) = self.tasks.as_mut().and_then(|b| b.wide.as_mut()) {
            *told = true;
        }
        match launch {
            Some((id, choice)) => self.choose_ready(id, choice, true),
            None => self.open_beside(),
        }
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
        let gone = [
            "s worktree, ",
            "M merges a finished branch, ",
            "c cleans up, ",
            "R checks merges, ",
        ];
        let gone = gone.iter().filter(|_| plain);
        gone.fold(KEYS_LINE.to_owned(), |line, key| line.replace(key, ""))
    }
}
