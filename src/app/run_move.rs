//! A model's `run_in_pane` whose pane runs a full-screen app (#1131): the
//! prompt moves to an idle shell of the same tab and always asks for `y`.

use std::path::PathBuf;

use super::{
    tool::{RESTORED_LINE, TURN_OVER},
    *,
};
use crate::core::ai::{
    chat::{Phase, approval::ApprovalAsk, engine::CallId},
    tools::command::validate,
};

/// A command whose pane runs a full-screen app, while the runtime reads which
/// of the other shells of the tab is at its prompt.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShellSearch {
    pub chat: PaneId,
    pub turn: u64,
    pub call: CallId,
    command: String,
    restored: Vec<String>,
    /// The pane the command was bound for.
    taken: PaneId,
    /// The shells the app finds free, in layout order.
    pub candidates: Vec<PaneId>,
}

/// What the runtime read of one candidate.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ShellReading {
    pub pane: PaneId,
    /// Whether the shell, and no program, has the terminal; `None` when that
    /// cannot be told.
    pub foreground: Option<bool>,
    pub cwd: Option<PathBuf>,
}

impl App {
    /// Takes over a model's `run` ask bound for `target` when that pane runs a
    /// full-screen app; `None` leaves it to the usual way.
    pub(super) fn move_run(
        &mut self,
        id: PaneId,
        (turn, call): (u64, CallId),
        target: PaneId,
        command: &str,
        restored: &[String],
    ) -> Option<Vec<Effect>> {
        let full = (self.panes.get(&target).and_then(PaneState::pty))
            .is_some_and(|pty| pty.emu.mouse_facts().alt_screen);
        // Behind another question the ask waits its turn as it always did, and
        // a command no pane takes is refused as it always was.
        if !full || self.approval_pending(id) || validate(command).is_err() {
            return None;
        }
        let shells = (self.tab_of(id)).map_or_else(Vec::new, |tab| self.command_panes_in(tab));
        let search = ShellSearch {
            chat: id,
            turn,
            call,
            command: command.to_owned(),
            restored: restored.to_vec(),
            taken: target,
            candidates: (shells.into_iter())
                .filter(|&pane| pane != target && self.idle_here(pane, command))
                .collect(),
        };
        (!search.candidates.is_empty()).then(|| vec![Effect::ProbeShells(Box::new(search))])
    }

    /// What the app itself knows says `pane` is free for `command`: a shell
    /// that is running, takes it now, holds no line and has no run, and whose
    /// line editor is reading. Bracketed paste is the evidence of that: a
    /// shell turns it off while a command, a `read` or a loop runs.
    fn idle_here(&self, pane: PaneId, command: &str) -> bool {
        let free = (self.panes.get(&pane).and_then(PaneState::pty)).is_some_and(|pty| {
            pty.emu.modes().bracketed_paste
                && pty.run.is_none()
                && pty.line_pending.is_none()
                && !pty.user_dirty
        });
        free && self.writable(pane, command).is_ok()
    }

    /// The runtime's answer to `Effect::ProbeShells`.
    pub(super) fn on_shells_probed(
        &mut self,
        search: ShellSearch,
        readings: Vec<ShellReading>,
    ) -> Vec<Effect> {
        if !self.turn_goes_on(search.chat, search.turn) {
            return Self::deny(search.chat, search.turn, search.call, TURN_OVER);
        }
        let shells =
            (self.tab_of(search.chat)).map_or_else(Vec::new, |tab| self.command_panes_in(tab));
        let free = readings.into_iter().find(|read| {
            read.foreground == Some(true)
                && shells.contains(&read.pane)
                && self.idle_here(read.pane, &search.command)
        });
        let pane = free.map(|read| {
            if let Some(pty) = self.panes.get_mut(&read.pane).and_then(PaneState::pty_mut) {
                pty.busy = false;
                // The folder the prompt and the checks use is the new pane's.
                if read.cwd.is_some() {
                    pty.proc_cwd = read.cwd;
                }
            }
            read.pane
        });
        self.ask_moved(search, pane)
    }

    /// Whether turn `turn` of chat `id` still waits for its calls.
    fn turn_goes_on(&self, id: PaneId, turn: u64) -> bool {
        (self.panes.get(&id).and_then(PaneState::chat_state))
            .is_some_and(|chat| chat.turn() == turn && chat.phase() != Phase::Idle)
    }

    /// Opens the question of a moved command, aimed at `pane`. With none
    /// free it stays on the pane it was bound for, where `y` writes nothing
    /// while the app is there and `p` picks another.
    fn ask_moved(&mut self, search: ShellSearch, pane: Option<PaneId>) -> Vec<Effect> {
        let taken = self.pane_number(search.taken);
        let mut why = format!("pane {taken} runs a full-screen app");
        if !search.restored.is_empty() {
            why = format!("{why}; {RESTORED_LINE}: {}", search.restored.join(", "));
        }
        let target = Some(pane.unwrap_or(search.taken));
        let ask = ApprovalAsk::Run {
            command: search.command,
        };
        let key = (search.turn, search.call);
        let effects = self.open_prompt(search.chat, key, target, ask, Some(why));
        let chat = self
            .panes
            .get_mut(&search.chat)
            .and_then(PaneState::chat_mut);
        if let Some(chat) = chat {
            chat.set_run_moved(Some((key.0, key.1, pane)));
        }
        effects
    }

    /// The shell chosen for the pending question of chat `id` when it belongs
    /// to a moved command: `Some(None)` when none was free.
    fn moved(&self, id: PaneId) -> Option<Option<PaneId>> {
        let chat = self.panes.get(&id)?.chat_state()?;
        let (turn, call, chosen) = chat.run_moved()?;
        (chat.approvals().pending()?.call() == Some((turn, call))).then_some(chosen)
    }

    /// Whether the moved command of chat `id` is aimed at a pane that runs a
    /// full-screen app, where it cannot run now.
    pub(super) fn moved_on_full_screen(&self, id: PaneId, target: PaneId) -> bool {
        self.moved(id).is_some()
            && (self.panes.get(&target).and_then(PaneState::pty))
                .is_some_and(|pty| pty.emu.mouse_facts().alt_screen)
    }

    /// The notice for a `y` on a moved command that must write nothing and
    /// keep the question: `target` runs a full-screen app, or it is the shell
    /// the move chose and it stopped reading since (a `read`, a loop).
    pub(super) fn moved_held(&self, id: PaneId, target: PaneId) -> Option<String> {
        let chosen = self.moved(id)?;
        let number = self.pane_number(target);
        if self.moved_on_full_screen(id, target) {
            return Some(format!(
                "Pane {number} runs a full-screen app; nothing was written"
            ));
        }
        let reading = (self.panes.get(&target).and_then(PaneState::pty))
            .is_some_and(|pty| pty.emu.modes().bracketed_paste);
        (chosen == Some(target) && !reading)
            .then(|| format!("Pane {number} is no longer at its prompt; nothing was written"))
    }
}
