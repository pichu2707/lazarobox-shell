//! The first commit of a repository that has none, offered before the worktree
//! of a launch. Only a fresh `y` runs git, and every outcome is a notice.

use super::*;
use crate::core::ai::chat::approval::ASK_ARM_DELAY;

const PREPARING: &str = "tasks: preparing the repo…";
const NOTHING_MADE: &str = "tasks: nothing was made";
const STILL_PREPARING: &str = "tasks: git is still preparing the repo; wait for it";
/// The question of `Mode::Prepare`.
pub(super) const PROMPT: &str =
    "the repo has no commits yet; make an empty first commit? y makes it, other keys cancel";

/// What goes on once the commit is made: the worktree question of this task,
/// and the launch it is for, when it is for one.
pub(super) type Resume = (TaskId, Option<(TaskId, Choice)>);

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

impl App {
    /// Whether a question that may have been opened by the `y` of another keeps
    /// its key, and until when it takes none. Each key it did not take starts
    /// the wait again: the repeats of a held `y` never answer it, however late
    /// the first one comes.
    pub(super) fn waits(
        &mut self,
        armed: Option<Instant>,
        key: &KeyEvent,
        held: bool,
    ) -> Option<Option<Instant>> {
        too_soon(self.now(), armed, key, held).then(|| {
            armed.map(|_| {
                self.notice = Some(crate::app::run::JUST_OPENED.to_owned());
                self.now() + ASK_ARM_DELAY
            })
        })
    }

    /// Opens the question. No key of the user opened it: for a moment it takes
    /// none.
    pub(super) fn ask_prepare(&mut self, resume: Resume) {
        let armed = self.now() + ASK_ARM_DELAY;
        match self.tasks.as_mut() {
            Some(board) if board.preparing.is_some() => {
                self.notice = Some(STILL_PREPARING.to_owned());
            }
            Some(board) => board.mode = Mode::Prepare(resume, armed),
            None => {}
        }
    }

    /// Only a fresh `y` runs git; a held key keeps the question, any other
    /// key cancels it.
    pub(super) fn on_prepare_key(
        &mut self,
        (resume, armed): (Resume, Instant),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if too_soon(self.now(), Some(armed), key, held) {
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

    /// What git made, always said. The launch that waited goes on only when the
    /// commit was made.
    pub(super) fn on_prepared(&mut self, seq: u64, made: &Result<String, String>) {
        self.notice = Some(made.clone().unwrap_or_else(|why| why));
        let board = self.tasks.as_mut().filter(|b| b.seq == seq);
        let Some((id, after)) = board.and_then(|b| b.preparing.take()) else {
            return;
        };
        if made.is_err() {
            return;
        }
        // The commit is there: the worktree question the check would open,
        // which takes no key for a moment, as it opens by itself.
        let armed = self.now() + ASK_ARM_DELAY;
        match self.tasks.as_mut().filter(|b| matches!(b.mode, Mode::Nav)) {
            Some(board) => {
                (board.after, board.mode) = (after, Mode::Start(id));
                board.start_armed = Some((armed, false));
            }
            None => {
                let line = format!(
                    "tasks: #{}: the first commit is made; launch it again",
                    id.0
                );
                self.notice = Some(line);
            }
        }
    }
}
