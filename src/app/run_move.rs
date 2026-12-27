//! A model's `run_in_pane` whose pane runs a full-screen app (#1131): the
//! prompt moves to an idle shell of the same tab, else it offers a new one
//! beside the chat. Either way the user's `y` is asked, in `run` mode too.

use std::path::PathBuf;
use std::time::Duration;

use super::{
    auto_run::RunSlot,
    tool::{RESTORED_LINE, TURN_OVER},
    *,
};
use crate::core::ai::{
    chat::{
        Phase,
        approval::{
            Approval, ApprovalAsk, ApprovalPrompt, HELD_ALONE_KEYS, HELD_KEYS,
            NEW_SHELL_ALONE_KEYS, NEW_SHELL_KEYS, NEW_SHELL_TYPE_ALONE_KEYS, NEW_SHELL_TYPE_KEYS,
            Reply,
        },
        engine::CallId,
    },
    sanitize,
    tools::command::validate,
};

/// The columns a tab needs for a shell beside its chat: below them the chat
/// would be left under 49 and the question of a command would be cut.
pub(in crate::app) const SHELL_MIN_COLS: u16 = 100;
/// How long a new shell has to reach its prompt.
pub(super) const SHELL_WAIT: Duration = Duration::from_secs(15);
/// Why a call ends when the new shell never shows one. The pane stays.
pub(super) const NO_PROMPT: &str =
    "the new shell showed no ready prompt; its pane stays open for you";
/// Why a call ends when the new shell is not where the question said.
pub(super) const MOVED_FOLDER: &str = "the new shell is in another folder than the one shown";
pub(super) const UNREADABLE_FOLDER: &str = "the folder of the new shell cannot be read";
/// Why a call ends when the disk does not say whether two folders are one.
pub(super) const UNCHECKED_FOLDER: &str =
    "the folder of the new shell could not be checked in time";
/// How long that answer may take.
pub(super) const FOLDER_WAIT: Duration = Duration::from_secs(5);
/// Why a call ends when the new shell is quiet at something and never turned
/// bracketed paste on: true of `sh` and of an rc file asking with `read`.
pub(super) const NO_PASTE_SEEN: &str = "the new shell showed no bracketed paste, so lazarobox \
     cannot tell it is at its prompt; its pane stays open for you";
/// Why a call ends when the user wrote in the new shell first.
pub(super) const SHELL_USED: &str = "the new shell was used before the command could run";
const NO_ROOM: &str = "there is no room for a new shell pane";
const OPEN_THE_CHAT: &str = "Open the chat to open a new shell";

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
        Some(if search.candidates.is_empty() {
            self.ask_moved(search, None)
        } else {
            vec![Effect::ProbeShells(Box::new(search))]
        })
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

    /// Opens the question of a moved command: aimed at `pane`, or, with none
    /// free, offering a new shell. With the board open the offer waits: no
    /// shell is opened behind it.
    fn ask_moved(&mut self, search: ShellSearch, pane: Option<PaneId>) -> Vec<Effect> {
        // One such shell already waits: another would most likely end the
        // same way, and the panes would pile up.
        let shells =
            (self.tab_of(search.chat)).map_or_else(Vec::new, |tab| self.command_panes_in(tab));
        let unready = (shells.into_iter()).find(|&shell| pane.is_none() && self.is_unready(shell));
        let offer = pane.is_none() && unready.is_none();
        let taken = self.pane_number(search.taken);
        let mut why = format!("pane {taken} runs a full-screen app");
        if offer {
            why.push_str(" and no shell is free");
        }
        if let Some(shell) = unready {
            let number = self.pane_number(shell);
            why = format!("pane {number} showed no bracketed paste: no new shell; {why}");
        }
        if !search.restored.is_empty() {
            why = format!("{why}; {RESTORED_LINE}: {}", search.restored.join(", "));
        }
        let ask = ApprovalAsk::Run {
            command: search.command,
        };
        let key = (search.turn, search.call);
        let target = pane.or((!offer).then_some(search.taken));
        let effects = self.open_prompt(search.chat, key, target, ask, Some(why));
        let chat = self
            .panes
            .get_mut(&search.chat)
            .and_then(PaneState::chat_mut);
        if let Some(chat) = chat {
            chat.set_run_moved(Some((key.0, key.1, pane)));
            let shown = chat.approvals().pending().filter(|p| p.call() == Some(key));
            if let Some(id) = shown.map(Approval::id).filter(|_| offer) {
                chat.set_run_offer(Some(id));
            }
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

    /// Whether a command waited in vain for `pane`, a new shell that has
    /// never turned bracketed paste on.
    pub(super) fn is_unready(&self, pane: PaneId) -> bool {
        (self.panes.get(&pane).and_then(PaneState::pty))
            .is_some_and(|pty| pty.unready && !pty.pasted && pty.ended.is_none())
    }

    /// Whether the pending question of chat `id` offers a new shell.
    pub(super) fn offers_shell(&self, id: PaneId) -> bool {
        (self.panes.get(&id).and_then(PaneState::chat_state)).is_some_and(|chat| {
            let pending = chat.approvals().pending().map(Approval::id);
            pending.is_some() && chat.run_offer() == pending && chat.run_target().is_none()
        })
    }

    /// The question that offers a new shell, for chat `id`.
    pub(super) fn offer_prompt(
        &self,
        id: PaneId,
        command: &str,
        why: Option<String>,
        armed: bool,
    ) -> Option<ApprovalPrompt> {
        let chat = self.panes.get(&id)?.chat_state()?;
        let approval = chat.approvals().pending()?;
        // What would make `y` type it in the new shell instead of running it.
        let blocker = self.y_run_blocker(id, None, approval.ask(), command);
        let why = match (why, blocker) {
            (Some(why), Some(blocker)) if !why.contains(blocker) => {
                Some(format!("{blocker}; {why}"))
            }
            (why, _) => why,
        };
        let others = !self.takers(id, command).is_empty();
        let (verb, keys) = match (self.tasks.is_some(), blocker) {
            (true, _) if others => ("cannot run", HELD_KEYS),
            (true, _) => ("cannot run", HELD_ALONE_KEYS),
            (false, None) if others => ("run", NEW_SHELL_KEYS),
            (false, None) => ("run", NEW_SHELL_ALONE_KEYS),
            (false, Some(_)) if others => ("type", NEW_SHELL_TYPE_KEYS),
            (false, Some(_)) => ("type", NEW_SHELL_TYPE_ALONE_KEYS),
        };
        let folder = chat.origin_cwd().map_or_else(String::new, |cwd| {
            format!(" ({})", sanitize::visible(&self.home_label(cwd)))
        });
        Some(ApprovalPrompt {
            whole_command: false,
            target: format!("{verb} in a new shell pane{folder}"),
            command: command.to_owned(),
            keys,
            armed,
            why,
            notice: None,
        })
    }

    /// `y` on the offer: a shell opens beside the chat (below it when the chat
    /// is too narrow), in the chat's folder, the keys stay on the chat, and
    /// the command waits for that shell's prompt.
    pub(super) fn open_shell_for_run(&mut self, id: PaneId) -> Vec<Effect> {
        if self.tasks.is_some() || self.tab().focus != id {
            self.notice = Some(OPEN_THE_CHAT.to_owned());
            return Vec::new();
        }
        let Some(approval) = self.close_approval(id, Reply::Approve) else {
            return Vec::new();
        };
        let (ApprovalAsk::Run { command }, Some((turn, call))) = (approval.ask(), approval.call())
        else {
            return Vec::new();
        };
        let cwd = (self.panes.get(&id).and_then(PaneState::chat_state))
            .and_then(ChatState::origin_cwd)
            .map(Path::to_path_buf);
        let wide = self.panes.get(&id).map_or(0, |s| s.size.cols) >= SHELL_MIN_COLS;
        let axis = if wide { Axis::X } else { Axis::Y };
        let shown = cwd.clone();
        let (shell, mut effects) = self.shell_beside(axis, cwd);
        let Some(shell) = shell else {
            effects.extend(self.run_not_made((id, turn, call), NO_ROOM));
            return effects;
        };
        let (since, why) = ((self.clock)(), approval.why());
        let slot = RunSlot::starting((id, turn, call), command, why, since, shown);
        if let Some(pty) = self.panes.get_mut(&shell).and_then(PaneState::pty_mut) {
            pty.run = Some(slot);
        }
        effects
    }

    /// Opens a shell by splitting the focused pane along `axis`, in `cwd` or
    /// the folder it inherits, and leaves the keys where they were. No pane
    /// when the layout refused the split.
    pub(super) fn shell_beside(
        &mut self,
        axis: Axis,
        cwd: Option<PathBuf>,
    ) -> (Option<PaneId>, Vec<Effect>) {
        let keys = self.tab().focus;
        let effects = self.split_in(axis, NewPane::Shell, cwd);
        let shell = self.tab().focus;
        self.set_focus(keys);
        ((shell != keys).then_some(shell), effects)
    }

    /// The call of an approved command that nothing ran: the user and the
    /// model are told why.
    pub(super) fn run_not_made(
        &mut self,
        call: (PaneId, u64, CallId),
        reason: &'static str,
    ) -> Vec<Effect> {
        self.run_not_made_saying(call, reason, reason)
    }

    /// [`run_not_made`](Self::run_not_made) where the user is told `said`,
    /// which names more than the model's `reason`.
    pub(super) fn run_not_made_saying(
        &mut self,
        (chat, turn, call): (PaneId, u64, CallId),
        reason: &'static str,
        said: &str,
    ) -> Vec<Effect> {
        let line = format!("Nothing was run: {said}");
        self.say_in_chat(chat, line.clone());
        self.notice = Some(line);
        self.dirty = true;
        Self::deny(chat, turn, call, reason)
    }
}
