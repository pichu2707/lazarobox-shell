//! `M` on the board: a finished task's branch is merged into the branch of
//! the main checkout. The git thread looks first, the board asks, and only an
//! unmodified `y` merges the commit it showed; a merged task then moves as
//! the merge check (`R`) moves it.

use std::cell::Cell;

use super::*;
use crate::core::{
    ai::{chat::approval::ASK_ARM_DELAY, sanitize},
    tasks::{
        bring::{self, Ask, Outcome, Plan},
        merge::{self, Found},
        stack,
    },
};

const CANCELLED: &str = "tasks: merge cancelled; nothing changed";
const STILL_CHECKING: &str = "tasks: still checking; press y again when the question shows";
const MERGING: &str = "tasks: merging; wait for it";
const ASK_KEYS: &str = "tasks: y merges, n or Esc cancels";
const CUT: &str = "tasks: the question is cut; enlarge the window to see it, then press y";

/// Where the merge of one task is.
pub(super) enum Step {
    /// The look of request `u64` is out.
    Checking(u64),
    /// The question; it takes no key before the time, when the branch moved
    /// under the last one.
    Ask {
        plan: Plan,
        moved: bool,
        armed: Option<Instant>,
        /// Whether the last draw showed the target, folder and count: only
        /// then is `y` taken.
        seen: Cell<bool>,
    },
    /// The merge of request `u64` is out.
    Merging(u64),
    /// Why nothing was merged, until a key.
    Said(Vec<String>),
}

impl Step {
    pub(super) fn waits_for(&self, seq: u64) -> bool {
        matches!(self, Step::Checking(s) | Step::Merging(s) if *s == seq)
    }
}

impl Board {
    /// The footer line of the merge of task `id`.
    pub(super) fn bring_prompt(&self, id: TaskId, step: &Step) -> String {
        let n = id.0;
        match step {
            Step::Checking(_) => format!("merge #{n}? checking… · n or Esc cancels"),
            Step::Ask { .. } => format!("merge #{n}? y merges, n or Esc cancels"),
            Step::Merging(_) => format!("merging #{n}…"),
            Step::Said(_) => format!("#{n} was not merged · any key closes"),
        }
    }

    /// The rows over the tiles while a merge is asked or was refused.
    pub fn bring_panel(&self) -> Option<Vec<String>> {
        let Mode::Bring(id, step) = &self.mode else {
            return None;
        };
        match step {
            Step::Ask { plan, moved, .. } => {
                let task = self.tasks().into_iter().find(|t| t.id == *id);
                let title = task.map_or(String::new(), |t| sanitize::clean(&t.title));
                Some(bring::question(*id, &title, plan, *moved))
            }
            Step::Said(lines) => Some(lines.clone()),
            Step::Checking(_) | Step::Merging(_) => None,
        }
    }

    /// How many rows at the top of the question `y` needs on the screen.
    pub fn bring_needed(&self) -> usize {
        match &self.mode {
            Mode::Bring(_, Step::Ask { moved, .. }) => bring::needed(*moved),
            _ => 0,
        }
    }

    /// The screen says whether it showed those rows.
    pub fn bring_drawn(&self, whole: bool) {
        if let Mode::Bring(_, Step::Ask { seen, .. }) = &self.mode {
            seen.set(whole);
        }
    }
}

/// The most characters of a project's name in a notice.
const PROJECT_SHOWN: usize = 24;

/// The name of the project at `repo`, short enough to leave room in a notice.
fn project(repo: &std::path::Path) -> String {
    let name = repo.file_name().unwrap_or(repo.as_os_str());
    let name = sanitize::visible(&name.to_string_lossy());
    match name.char_indices().nth(PROJECT_SHOWN) {
        Some((end, _)) => format!("{}…", &name[..end]),
        None => name,
    }
}

impl App {
    /// `M` on a task: the look that fills the question, or why there is none.
    pub(super) fn begin_bring(&mut self, id: TaskId) -> Vec<Effect> {
        if let Some(why) = self.bring_refusal(id) {
            self.notice = Some(why);
            return Vec::new();
        }
        self.bring_cmd(id, None)
    }

    /// What the app itself knows that stops a merge of task `id`.
    fn bring_refusal(&self, id: TaskId) -> Option<String> {
        let store = self.tasks.as_ref()?.store()?;
        let task = store.tasks.iter().find(|t| t.id == id)?;
        let n = id.0;
        let working =
            |t: &Tile| t.task == Some(id) && matches!(t.chip, Chip::Running | Chip::Waiting);
        let why = if task.state == TaskState::Done {
            format!("#{n} is already done; c cleans up its worktree")
        } else if task.branch.is_none() {
            format!("#{n} has no branch to merge; s creates its worktree")
        } else if let Some(pr) = task.pr {
            format!("#{n} has pull request #{pr}; merge it there, then press R")
        } else if task.extra.contains_key(stack::STACKED_ON) {
            format!("#{n} is built on another task's branch; merge it by hand")
        } else if self.board_tiles().iter().any(working) {
            format!("#{n}'s agent is still running; let it finish or stop it (x), then M")
        } else {
            return None;
        };
        Some(format!("tasks: {why}"))
    }

    /// The command that looks at the branch of `id`, or merges `expect`.
    fn bring_cmd(&mut self, id: TaskId, expect: Option<(String, String)>) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        let Some(task) = (board.store()).and_then(|s| s.tasks.iter().find(|t| t.id == id)) else {
            return Vec::new();
        };
        let Some(branch) = task.branch.clone() else {
            return Vec::new();
        };
        let start = task.extra.get("start").and_then(Value::as_str);
        let (expect, into) = expect.unzip();
        let ask = Ask {
            id,
            branch,
            worktree: task.worktree.clone(),
            base: task.base.clone(),
            start: start.map(str::to_owned),
            expect,
            into,
        };
        self.board_seq += 1;
        let (seq, cwd) = (self.board_seq, board.cwd.clone());
        let step = match ask.expect {
            None => Step::Checking(seq),
            Some(_) => Step::Merging(seq),
        };
        board.mode = Mode::Bring(id, step);
        self.bring_out
            .push((seq, board.repo().to_path_buf(), board.cwd.clone()));
        vec![Effect::TaskGit(TaskGitCmd::Bring { seq, cwd, ask })]
    }

    pub(super) fn on_bring_key(
        &mut self,
        (id, step): (TaskId, Step),
        key: &KeyEvent,
        held: bool,
    ) -> Vec<Effect> {
        if held {
            return self.keep(Mode::Bring(id, step));
        }
        let ctrl_c = key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c');
        let yes = (key.code, key.modifiers) == (KeyCode::Char('y'), KeyModifiers::NONE);
        let no = key.code == KeyCode::Esc || key.code == KeyCode::Char('n') || ctrl_c;
        match &step {
            Step::Said(_) => return Vec::new(),
            Step::Merging(_) => self.notice = Some(MERGING.to_owned()),
            Step::Checking(_) if yes => self.notice = Some(STILL_CHECKING.to_owned()),
            Step::Checking(seq) => {
                self.bring_out.retain(|out| out.0 != *seq);
                self.notice = Some(CANCELLED.to_owned());
                return Vec::new();
            }
            Step::Ask { armed, .. } if !ctrl_c && armed.is_some_and(|at| self.now() < at) => {
                self.notice = Some(crate::app::run::JUST_OPENED.to_owned());
            }
            Step::Ask { seen, .. } if yes && !seen.get() => {
                self.notice = Some(CUT.to_owned());
            }
            Step::Ask { plan, .. } if yes => {
                // An agent may have started since the question opened.
                if let Some(why) = self.bring_refusal(id) {
                    self.notice = Some(why);
                    return Vec::new();
                }
                let shown = (plan.tip.clone(), plan.target.clone());
                return self.bring_cmd(id, Some(shown));
            }
            Step::Ask { .. } if no => {
                self.notice = Some(CANCELLED.to_owned());
                return Vec::new();
            }
            Step::Ask { .. } => self.notice = Some(ASK_KEYS.to_owned()),
        }
        self.keep(Mode::Bring(id, step))
    }

    /// The answer of the git thread. One nobody waits for any more is only
    /// told when it changed, or tried to change, the repository.
    pub(super) fn on_brought(&mut self, seq: u64, id: TaskId, outcome: &Outcome) -> Vec<Effect> {
        let waiting = self.tasks.as_ref().is_some_and(
            |b| matches!(&b.mode, Mode::Bring(at, step) if *at == id && step.waits_for(seq)),
        );
        let n = id.0;
        // Asked and never cancelled: the user still waits to hear of it, also
        // on a board opened again.
        let asked = self.bring_out.iter().position(|out| out.0 == seq);
        let asked = asked.map(|at| self.bring_out.remove(at));
        let expected = asked.is_some();
        if !waiting {
            // The same number is another task on another project's board.
            let elsewhere = |(_, repo, cwd): &&(u64, std::path::PathBuf, String)| {
                (self.tasks.as_ref()).is_some_and(|shown| !shown.is_of(repo, cwd))
            };
            let task = match asked.as_ref().filter(elsewhere) {
                Some((_, repo, _)) => format!("#{n} of {}", project(repo)),
                None => format!("#{n}"),
            };
            match outcome {
                Outcome::Refused(why) if expected => {
                    let why = sanitize::visible(why);
                    self.notice = Some(format!("tasks: {task} was not merged: {why}"));
                }
                Outcome::Moved(_) if expected => {
                    self.notice = Some(format!(
                        "tasks: {task} was not merged: the branch moved; open /tasks and press M"
                    ));
                }
                Outcome::Merged(plan) => {
                    self.notice = Some(format!(
                        "tasks: merged {} into {}; open /tasks and press R",
                        sanitize::visible(&plan.branch),
                        sanitize::visible(&plan.target)
                    ));
                }
                Outcome::Conflict(..) => {
                    self.notice = Some(format!(
                        "tasks: {task} was not merged: it conflicts; nothing changed"
                    ));
                }
                _ => {}
            }
            return Vec::new();
        }
        let shown = |plan: &Plan| {
            let home = self.home.as_deref().and_then(|h| h.to_str());
            Plan {
                folder: sanitize::visible(&merge::shell_project(&plan.folder, home)),
                ..plan.clone()
            }
        };
        let step = match outcome {
            Outcome::Ready(plan) => Step::Ask {
                plan: shown(plan),
                moved: false,
                armed: None,
                seen: Cell::new(false),
            },
            Outcome::Moved(plan) => Step::Ask {
                plan: shown(plan),
                moved: true,
                armed: Some(self.now() + ASK_ARM_DELAY),
                seen: Cell::new(false),
            },
            Outcome::Refused(why) => Step::Said(bring::refusal(id, &sanitize::visible(why))),
            Outcome::Conflict(plan, files) => Step::Said(bring::conflict(id, &shown(plan), files)),
            Outcome::Merged(plan) => return self.brought(id, plan),
        };
        self.keep(Mode::Bring(id, step))
    }

    /// Task `id` was merged: it moves and is offered its cleanup as after `R`.
    fn brought(&mut self, id: TaskId, plan: &Plan) -> Vec<Effect> {
        let Some(board) = self.tasks.as_mut() else {
            return Vec::new();
        };
        board.mode = Mode::Nav;
        board.finish.retain(|f| f.0 != id);
        let saving = board.saving;
        let task = (board.store()).and_then(|s| s.tasks.iter().find(|t| t.id == id));
        let Some(task) = task else {
            return Vec::new();
        };
        let n = id.0;
        let mut line = format!(
            "tasks: merged {} into {}",
            sanitize::visible(&plan.branch),
            sanitize::visible(&plan.target)
        );
        let found = Found::Local {
            tip: plan.tip.clone(),
            start: Some(plan.start.clone()),
            ancestor: true,
            here: None,
        };
        let verdict = merge::verdict(task, &found);
        if task.worktree.is_some() {
            line.push_str(&format!("; c cleans up #{n}"));
        }
        if saving {
            self.notice = Some(format!("{line}; press R to mark it done"));
            return Vec::new();
        }
        self.notice = Some(line.clone());
        if !verdict.changes() {
            return Vec::new();
        }
        if let Some(board) = self.tasks.as_mut() {
            board.merge_line = Some(line);
        }
        self.apply_verdicts(vec![(id, verdict)])
    }
}
