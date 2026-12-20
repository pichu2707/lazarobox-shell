//! Starting from zero on the board: in a folder with no git repo `+` offers
//! `git init` with an empty first commit, and a launch in a repo with no
//! commit offers the commit. Both ask first; only a fresh `y` runs git, and
//! every outcome is a notice.

use super::*;
use crate::core::ai::chat::approval::ASK_ARM_DELAY;

/// The notice of a board opened in a folder with no repo.
pub(super) const NO_REPO_HERE: &str = "no git repo here: + makes one with git init";
const PREPARING: &str = "tasks: preparing the repo…";
const NOTHING_MADE: &str = "tasks: nothing was made";
const STILL_PREPARING: &str = "tasks: git is still preparing the repo; wait for it";

/// What goes on once the folder is ready: `None` opens the new-task field,
/// else the worktree question of this task's launch.
pub(super) type Resume = Option<(TaskId, Option<(TaskId, Choice)>)>;

/// The last part of `cwd`, as the board names the folder.
fn folder_name(cwd: &str) -> &str {
    let cwd = cwd.trim_end_matches('/');
    cwd.rsplit('/')
        .next()
        .filter(|n| !n.is_empty())
        .unwrap_or(cwd)
}

/// The column of a board in a folder with no repo, one line per row: what
/// `+` does, or why it cannot be done here.
pub(super) fn no_repo_line(cwd: &str, refused: Option<&str>) -> String {
    match refused {
        Some(why) => why.trim_start_matches("tasks: ").replace("; ", "\n"),
        None => format!("no git repo in {}\n+ runs git init", folder_name(cwd)),
    }
}

/// Whether a key cancels a question even while it takes no other key.
fn cancels(key: &KeyEvent) -> bool {
    let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
    ctrl_c || key.code == KeyCode::Esc
}

/// Whether a question armed until `armed` keeps its key: held, or too soon
/// for any key but one that cancels.
pub(super) fn too_soon(now: Instant, armed: Option<Instant>, key: &KeyEvent, held: bool) -> bool {
    held || (armed.is_some_and(|at| now < at) && !cancels(key))
}

impl Board {
    /// The question of `Mode::Prepare`.
    pub(super) fn prepare_prompt(&self, resume: Resume) -> String {
        match resume {
            None => format!(
                "git init {} with an empty first commit? y runs it, other keys cancel",
                folder_name(&self.cwd)
            ),
            Some(_) => format!("{NO_COMMITS_ASK}? y makes it, other keys cancel"),
        }
    }
}

const NO_COMMITS_ASK: &str = "the repo has no commits yet; make an empty first commit";

impl App {
    /// Opens the question; `by_itself` when no key of the user opened it, so
    /// that for a moment it takes no key.
    pub(super) fn ask_prepare(&mut self, resume: Resume, by_itself: bool) {
        let armed = by_itself.then(|| self.now() + ASK_ARM_DELAY);
        match self.tasks.as_mut() {
            Some(board) if board.preparing.is_some() => {
                self.notice = Some(STILL_PREPARING.to_owned());
            }
            Some(board) => board.mode = Mode::Prepare(resume, armed),
            None => {}
        }
    }

    /// The answer of the check of a folder with no repo: a refusal is said
    /// up front, in the column and the notice, and `+` only repeats it.
    pub(super) fn on_folder_checked(&mut self, seq: u64, refused: Option<&str>) {
        let board = self.tasks.as_mut().filter(|b| b.seq == seq);
        let Some(board) = board.filter(|b| matches!(b.view, View::NoRepo(_))) else {
            return;
        };
        board.refused = refused.map(str::to_owned);
        board.view = View::NoRepo(no_repo_line(&board.cwd, refused));
        if let Some(why) = refused {
            self.notice = Some(why.to_owned());
        }
    }

    /// `+` on a board with no repo: the question, or why it cannot be.
    pub(super) fn plus_without_repo(&mut self) {
        match self.tasks.as_ref().and_then(|b| b.refused.clone()) {
            Some(why) => self.notice = Some(why),
            None => self.ask_prepare(None, false),
        }
    }

    /// Only a fresh `y` runs git; a held key keeps the question, any other
    /// key cancels it.
    pub(super) fn on_prepare_key(
        &mut self,
        (resume, armed): (Resume, Option<Instant>),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if too_soon(self.now(), armed, key, held) {
            self.notice = (!held).then(|| crate::app::run::JUST_OPENED.to_owned());
            return self.keep(Mode::Prepare(resume, armed));
        }
        if (key.code, key.modifiers) != (KeyCode::Char('y'), KeyModifiers::NONE) {
            self.notice = Some(NOTHING_MADE.to_owned());
            return Vec::new();
        }
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        board.preparing = Some(resume);
        self.notice = Some(PREPARING.to_owned());
        let (seq, cwd) = (board.seq, board.cwd.clone());
        vec![Effect::TaskGit(TaskGitCmd::Prepare { seq, cwd })]
    }

    /// What git made, always said. A board in a folder with no repo reads it
    /// again (git init may have run even when the commit failed); a launch
    /// that waited goes on only when the commit was made.
    pub(super) fn on_prepared(&mut self, seq: u64, made: &Result<String, String>) -> Vec<Effect> {
        self.notice = Some(made.clone().unwrap_or_else(|why| why));
        let board = self.tasks.as_mut().filter(|b| b.seq == seq);
        let Some(resume) = board.and_then(|b| b.preparing.take()) else {
            return Vec::new();
        };
        match (resume, made.is_ok()) {
            // The commit is there: the worktree question the check would
            // open, which takes no key for a moment, as it opens by itself.
            (Some((id, after)), true) => {
                let armed = self.now() + ASK_ARM_DELAY;
                match self.tasks.as_mut().filter(|b| matches!(b.mode, Mode::Nav)) {
                    Some(board) => {
                        (board.after, board.mode) = (after, Mode::Start(id));
                        board.start_armed = Some(armed);
                    }
                    None => {
                        let line = format!(
                            "tasks: #{}: the first commit is made; launch it again",
                            id.0
                        );
                        self.notice = Some(line);
                    }
                }
                Vec::new()
            }
            (Some(_), false) => Vec::new(),
            (None, ok) => {
                let pane = self.tab().focus;
                let Some(board) = self.tasks.as_mut() else {
                    return Vec::new();
                };
                (board.view, board.after_prep) = (View::Loading, Some(ok));
                let cwd = board.cwd.clone();
                vec![Effect::LocalMemory(LocalCmd::TasksLoad { pane, cwd, seq })]
            }
        }
    }
}
