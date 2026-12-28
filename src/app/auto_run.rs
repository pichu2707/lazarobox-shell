//! The `run` half of a chat's tool calls (design D21): `approval::route`
//! sends a safe command to a check that the runtime does off the UI thread,
//! and the answer is routed again, through the same function, before anything
//! is done with it. Every case that is not a clean pass ends in the prompt,
//! where `y` on a model's command in `run` mode runs it with no check: the
//! user approved it (`run_approved`). Elsewhere `y` types and never presses
//! Enter.
//!
//! One-write invariant: a run is exactly one `Effect::AutoRun`: the command,
//! framed like a `y` write, plus one `\r`. It is built only here, from the
//! second route or from `y` in `run` mode, so `ask`, `auto` and the confirm
//! of `Prefix e` cannot press Enter.
//!
//! Residual: the cwd is compared at the write, but a symlink swapped between
//! the check's `canonicalize` and the shell's `chdir` is not seen (it needs a
//! local attacker who can write a path component).

use super::run_move::{
    FOLDER_WAIT, MOVED_FOLDER, NO_PASTE_SEEN, NO_PROMPT, SHELL_USED, SHELL_WAIT, UNCHECKED_FOLDER,
    UNREADABLE_FOLDER,
};
use super::{
    typed_run::{NOT_SENT, Typed, closed_line, interrupted_line},
    *,
};
use crate::core::ai::chat::approval::TURNED_REMOTE;
use crate::core::ai::sanitize;
use crate::core::ai::tools::settle::QUIET;
use crate::core::ai::{
    chat::{
        approval::{ApprovalAsk, BUSY, NO_CWD, NOT_ALLOWED, Route},
        engine::locality,
    },
    tools::{
        Locality,
        capture::capture,
        report::{cd_folder, cwd_result, system_line},
        settle::{Anchor, End, Key, Limits, Probe, Settle},
    },
};

/// The system line (after `pane N: `) that says a run waits for the user.
const WAITING: &str =
    "waiting for your input in the pane; type it there (it is never sent to the chat)";

/// Why a call is denied when its target pane is closed or has no process.
pub const PANE_GONE: &str = "the pane is gone";

/// Why nothing was written: the call is over, or has no chat to answer to.
/// Like `PANE_GONE`, it denies the call and opens no prompt.
pub const CALL_OVER: &str = "the call is over";

/// A routed run, from its routing until it settles or its call ends. It lives
/// on the target pane, so closing the pane drops it, and its presence is the
/// pane's `executing` mark.
pub(super) struct RunSlot {
    pub(super) chat: PaneId,
    pub(super) turn: u64,
    pub(super) call: CallId,
    pub(super) command: String,
    stage: Stage,
    /// The user approved it with `y`: a write step that refuses it types the
    /// command instead of asking again.
    by_user: bool,
    /// Approved with the board open, where nobody sees the pane: until it is
    /// written, and a refusal types nothing.
    pub(super) unseen: bool,
    /// What its question said of why it was asked, for one that comes back.
    why: Option<String>,
    /// Not a run of the model's: the user pressed Enter on a command the model
    /// typed, and the end of it resumes the chat (#819). It has no call to
    /// answer, so no turn event or closing pane finishes it.
    pub(super) resume: bool,
}

/// A folder comparison the runtime was asked for.
struct Compared {
    found: PathBuf,
    asked: Instant,
    /// `None` until the answer.
    same: Option<bool>,
}

/// Where a run is: waiting for its check, or written and being settled.
enum Stage {
    Checking,
    /// Approved for a shell just opened beside the chat, which has not
    /// reached its prompt (#1131).
    Starting {
        since: Instant,
        /// Its last output; `None` while it has said nothing.
        heard: Option<Instant>,
        /// The user sent it something: the command will not run there.
        used: bool,
        /// The folder the question showed.
        folder: Option<PathBuf>,
        /// The comparison of that folder with the shell's, when they read
        /// differently.
        compared: Option<Compared>,
    },
    Running(Running),
}

/// A written run. The settle machine owns the anchor taken at the write.
struct Running {
    settle: Settle,
    /// The real directory a `cd` was checked against.
    cd_target: Option<PathBuf>,
    /// The pane's number when it was written, for a pane that closes.
    number: usize,
    /// The other machine the pane was on when it was written.
    on: Option<Remote>,
    /// The user pressed Ctrl+C or Ctrl+D in the pane while the run went on
    /// after the cut-off: the next probe ends the follow.
    interrupted: bool,
}

impl RunSlot {
    /// The user's Enter on the typed line `typed`, written at `written` in
    /// pane `number`: settled like a run, with no call to answer.
    pub(super) fn following(
        typed: Typed,
        number: usize,
        on: Option<Remote>,
        written: Instant,
    ) -> Self {
        let settle = Settle::new(typed.anchor, written).with_floor(typed.floor);
        Self {
            chat: typed.chat,
            turn: typed.turn,
            call: typed.call,
            command: typed.command,
            stage: Stage::Running(Running {
                settle: if typed.anchored {
                    settle
                } else {
                    settle.unanchored()
                },
                cd_target: None,
                number,
                on,
                interrupted: false,
            }),
            by_user: false,
            unseen: false,
            why: None,
            resume: true,
        }
    }

    /// The `y` of a command for a new shell, waiting for its prompt.
    pub(super) fn starting(
        (chat, turn, call): (PaneId, u64, CallId),
        command: &str,
        why: Option<&str>,
        since: Instant,
        folder: Option<PathBuf>,
    ) -> Self {
        Self {
            chat,
            turn,
            call,
            command: command.to_owned(),
            stage: Stage::Starting {
                since,
                heard: None,
                used: false,
                folder,
                compared: None,
            },
            by_user: true,
            unseen: false,
            why: why.map(str::to_owned),
            resume: false,
        }
    }

    /// The pane's number when the run was written (0 before).
    pub(super) fn number(&self) -> usize {
        let Stage::Running(run) = &self.stage else {
            return 0;
        };
        run.number
    }

    /// Pty output reached the pane: the quiet starts again.
    pub(super) fn output(&mut self, now: Instant) {
        match &mut self.stage {
            Stage::Running(run) => run.settle.output(now),
            Stage::Starting { heard, .. } => *heard = Some(now),
            Stage::Checking => {}
        }
    }

    /// The user sent something to the pane: a command still waiting for this
    /// new shell is not written into it any more.
    pub(super) fn touched(&mut self) {
        if let Stage::Starting { used, .. } = &mut self.stage {
            *used = true;
        }
    }

    /// The user wrote to the pane: the run is no longer the only thing in it.
    pub(super) fn user_key(&mut self, key: Key) {
        self.touched();
        if let Stage::Running(run) = &mut self.stage {
            if run.settle.rules() == Limits::Continue && key.interrupt {
                // A Ctrl+C or Ctrl+D with the shell already in the foreground
                // reached the shell, not the command: the follow goes on and
                // the command's end is reported as it is.
                match run.settle.foreground() {
                    Some(true) => return,
                    Some(false) | None => run.interrupted = true,
                }
            }
            run.settle.user_key(key);
        }
    }
}

/// What the check of a run judges the paths against: the chat's root (its
/// origin folder, `/` when unknown, as the tools read it), whether the engine
/// is a cloud one for the paths (`cloud`: an engine outside the catalog counts
/// as cloud, the strict side) and whether it gets the base tier of the grammar
/// only (`local`, see `local_tier`: an engine outside the catalog counts as
/// local, the narrow side). The two are not opposites.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunScope {
    pub root: PathBuf,
    pub cloud: bool,
    pub local: bool,
}

/// The scope of a run for a chat opened from `origin` whose turn runs on
/// `engine`: the root the tools read against (`/` when the origin is
/// unknown), cloud unless the catalog says the engine is local, and the tier
/// of [`local_tier`].
pub(super) fn run_scope(origin: Option<&Path>, engine: &str) -> RunScope {
    RunScope {
        root: origin.map_or_else(|| PathBuf::from("/"), Path::to_path_buf),
        cloud: locality(engine) != Some(Locality::Local),
        local: local_tier(engine),
    }
}

/// Whether a turn on `engine` gets the base tier of the grammar only (design
/// D3). Only an engine the catalog knows as cloud gets the wide list: an
/// idle chat (no engine on record once the turn ended or was cancelled) and an
/// engine outside the catalog count as local, the narrow side. This is the
/// opposite of [`RunScope::cloud`], whose strict side for paths is cloud; the
/// scope carries both, so the check never decides locality on its own.
pub(super) fn local_tier(engine: &str) -> bool {
    locality(engine) != Some(Locality::Cloud)
}

/// What the runtime says about the check of a run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RunEvent {
    /// The paths of the command passed in `cwd`, the shell's real directory
    /// when the runtime read it; `cd_target` is the real directory a `cd`
    /// goes to.
    Checked {
        call: CallId,
        cwd: PathBuf,
        cd_target: Option<PathBuf>,
    },
    /// The check refused the command or could not finish: the prompt opens
    /// with `reason`.
    Refused { call: CallId, reason: &'static str },
    /// The write step found the pane moved or busy, and wrote nothing: the
    /// prompt opens with `reason`.
    NotRun { call: CallId, reason: &'static str },
    /// Whether `found`, the folder of a new shell, and the one the question
    /// showed are one folder (#1131).
    Folders {
        call: CallId,
        found: PathBuf,
        same: bool,
    },
    /// The runtime read the pane on its tick while a run settles (design
    /// D22): whether the shell owns the terminal and the shell's real
    /// directory, each `None` when the system cannot say.
    Probe {
        foreground: Option<bool>,
        cwd: Option<PathBuf>,
        /// Whether the terminal echo is off (a password prompt), when known.
        echo_off: Option<bool>,
    },
    /// The command the user ran in pane `number` finished (#819): the runtime
    /// worded its report, output capped and redacted, and the chat goes on
    /// with it. The event is addressed to the chat.
    Resume { number: usize, text: String },
}

impl RunEvent {
    /// The call an answer is about; a probe is about the pane.
    fn call(&self) -> Option<CallId> {
        match self {
            Self::Checked { call, .. }
            | Self::Refused { call, .. }
            | Self::NotRun { call, .. }
            | Self::Folders { call, .. } => Some(*call),
            Self::Probe { .. } | Self::Resume { .. } => None,
        }
    }
}

impl App {
    /// Reserves the slot of a routed run and asks the runtime to check it.
    /// The count is taken now and never refunded, so a run that falls back
    /// still used one of the turn's slots (fail closed).
    pub(super) fn check_run(
        &mut self,
        id: PaneId,
        (turn, call): (u64, CallId),
        target: PaneId,
        command: &str,
    ) -> Vec<Effect> {
        // Without the chat's state, fail closed: a cloud chat rooted at `/`
        // makes every check ask (BROAD_ROOT). The route that follows the check
        // asks too, as it finds no chat.
        let mut scope = RunScope {
            root: PathBuf::from("/"),
            cloud: true,
            local: true,
        };
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.note_auto_typed();
            scope = run_scope(chat.origin_cwd(), chat.stream_engine());
        }
        if let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) {
            pty.run = Some(RunSlot {
                chat: id,
                turn,
                call,
                command: command.to_owned(),
                stage: Stage::Checking,
                by_user: false,
                unseen: false,
                why: None,
                resume: false,
            });
        }
        vec![Effect::CheckRun {
            chat: id,
            target,
            turn,
            call,
            command: command.to_owned(),
            scope,
        }]
    }

    /// The runtime's answer for pane `target`. An answer for a call that has
    /// no slot there (it ended, or the pane or the chat closed) changes
    /// nothing. The slot is taken first, so the route that follows does not
    /// see the run itself as one already in flight; it goes back only when the
    /// write is emitted, and stays until the run settles or the call ends.
    pub(super) fn on_run(&mut self, target: PaneId, event: RunEvent) -> Vec<Effect> {
        let Some(call) = event.call() else {
            return match event {
                RunEvent::Probe {
                    foreground,
                    cwd,
                    echo_off,
                } => self.on_probe(target, foreground, cwd, echo_off),
                RunEvent::Resume { number, text } => self.resume_turn(target, number, &text),
                _ => Vec::new(),
            };
        };
        let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        if let RunEvent::Folders { found, same, .. } = event {
            return self.on_folders_compared(target, call, &found, same);
        }
        // A check's answer is for a run still checking: a written one is
        // never written twice.
        let any_stage = matches!(event, RunEvent::NotRun { .. });
        let waiting = |slot: &RunSlot| any_stage || matches!(slot.stage, Stage::Checking);
        let Some(slot) = pty.run.take_if(|slot| slot.call == call && waiting(slot)) else {
            return Vec::new();
        };
        pty.busy |= matches!(event, RunEvent::NotRun { reason: BUSY, .. });
        if let (true, RunEvent::NotRun { reason, .. }) = (slot.unseen, &event) {
            self.say_card_run(slot.chat, target, Some(reason));
        }
        // The write step found no process: nothing to ask the user about.
        if matches!(
            event,
            RunEvent::NotRun {
                reason: PANE_GONE | CALL_OVER,
                ..
            }
        ) {
            return Self::deny(slot.chat, slot.turn, call, PANE_GONE);
        }
        // The user already said `y`: typing is what `y` did before `run`.
        let types = slot.by_user && !slot.unseen;
        // A machine the question did not name is asked about, never typed to.
        if let (true, RunEvent::NotRun { reason, .. }) = (types, &event)
            && *reason != TURNED_REMOTE
        {
            let command = slot.command.clone();
            return self.type_run(
                slot.chat,
                Some((slot.turn, call)),
                target,
                &command,
                Some(reason),
            );
        }
        let ask = ApprovalAsk::Run {
            command: slot.command.clone(),
        };
        if slot.unseen
            && let Some(chat) = self.panes.get_mut(&slot.chat).and_then(PaneState::chat_mut)
        {
            chat.approvals_mut().step_back();
        }
        let why = match event {
            RunEvent::Refused { reason, .. } => {
                if reason == NOT_ALLOWED {
                    self.note_policy_fallback(slot.chat);
                }
                Some(reason.to_owned())
            }
            // With the board open the pane itself says so while it lasts.
            RunEvent::NotRun { reason: BUSY, .. } if self.tasks.is_some() => slot.why,
            RunEvent::NotRun { reason, .. } => Some(match slot.why {
                Some(why) if why.contains(reason) => why,
                Some(why) => format!("{reason}; {why}"),
                None => reason.to_owned(),
            }),
            RunEvent::Probe { .. } | RunEvent::Resume { .. } | RunEvent::Folders { .. } => {
                return Vec::new();
            }
            RunEvent::Checked { cwd, cd_target, .. } => {
                match self.auto_route(slot.chat, target, &ask, true) {
                    Route::AutoRun(safe) => {
                        return match self.frame_bytes(target, safe.as_str()) {
                            Ok(bytes) => self.auto_run(slot, target, bytes, (cwd, cd_target)),
                            Err(refused) => Self::deny(slot.chat, slot.turn, call, refused.reason),
                        };
                    }
                    Route::Prompt(fallback) => {
                        self.fallback_why(slot.chat, fallback, &slot.command)
                    }
                }
            }
        };
        self.open_prompt(slot.chat, (slot.turn, call), Some(target), ask, why)
    }

    /// `y` on a model's command in `run` mode, which nothing in
    /// `y_run_blocker` stops: the approval stands for the check, so the run is
    /// written at once in the directory the app last read for the pane. The
    /// write step compares it with the shell's real one and refuses a pane that
    /// moved or runs a program, and the command is then typed. The run takes
    /// none of the turn's unprompted slots.
    pub(super) fn run_approved(
        &mut self,
        chat: PaneId,
        (turn, call): (u64, CallId),
        target: PaneId,
        (command, why): (&str, Option<&str>),
    ) -> Vec<Effect> {
        let bytes = match self.typed_bytes(target, command) {
            Ok(bytes) => bytes,
            Err(refused) => {
                self.notice = Some(refused.notice);
                return Self::deny(chat, turn, call, refused.reason);
            }
        };
        let cwd = (self.panes.get(&target))
            .and_then(PaneState::pty)
            .and_then(|pty| pty.proc_cwd.clone());
        let Some(cwd) = cwd else {
            return self.type_run(chat, Some((turn, call)), target, command, Some(NO_CWD));
        };
        let slot = RunSlot {
            chat,
            turn,
            call,
            command: command.to_owned(),
            stage: Stage::Checking,
            by_user: true,
            unseen: self.tasks.is_some(),
            why: why.map(str::to_owned),
            resume: false,
        };
        self.auto_run(slot, target, bytes, (cwd, None))
    }

    /// The run is decided: its one write, the command and one `\r`, goes to
    /// the runtime together with the directory it was checked in. The slot
    /// stays (the pane is executing) until the run settles or the call ends;
    /// it starts settling from where the cursor is now. The fallbacks before
    /// it are forgiven only when the run ends.
    pub(super) fn auto_run(
        &mut self,
        mut slot: RunSlot,
        target: PaneId,
        mut bytes: Vec<u8>,
        (cwd, cd_target): (PathBuf, Option<PathBuf>),
    ) -> Vec<Effect> {
        // The block of a conversation that read GitHub text: this door never
        // presses Enter for it, whatever route led here.
        let blocked = (self.panes.get(&slot.chat).and_then(PaneState::chat_state))
            .and_then(ChatState::run_block);
        if let Some(why) = blocked {
            let (turn, call, command) = (slot.turn, slot.call, slot.command.clone());
            return self.type_run(
                slot.chat,
                Some((turn, call)),
                target,
                &command,
                Some(why.reason()),
            );
        }
        bytes.push(b'\r');
        let effect = Effect::AutoRun {
            chat: slot.chat,
            target,
            bytes,
            turn: slot.turn,
            call: slot.call,
            cwd: cwd.clone(),
        };
        let (number, written) = (self.pane_number(target), (self.clock)());
        let on = self.remote_of_pane(target).cloned();
        if let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) {
            // A hidden cursor gives no line to move past: the first probe that
            // sees one anchors the run (see `Settle::unanchored`).
            let line = pty.emu.live_cursor_line();
            let anchor = Anchor {
                line: line.unwrap_or(0),
                col: pty.emu.live_cursor().map_or(0, |(_, col)| col),
                generation: pty.emu.line_generation(),
                cwd,
            };
            let settle = Settle::run(anchor, written);
            slot.stage = Stage::Running(Running {
                settle: if line.is_some() {
                    settle
                } else {
                    settle.unanchored()
                },
                cd_target,
                number,
                on,
                interrupted: false,
            });
            pty.run = Some(slot);
        }
        self.dirty = true;
        vec![effect]
    }

    /// Pane ids whose run is written and not settled, and with the board open
    /// those a command waits for: the runtime probes them on its tick, and no
    /// other pane.
    pub fn run_probes(&self) -> Vec<PaneId> {
        let asked: Vec<PaneId> = (self.asked_runs())
            .filter_map(|(id, _)| self.own_target(id))
            .collect();
        (self.panes.iter())
            .filter(|(id, state)| {
                asked.contains(id)
                    || (state.pty()).is_some_and(|pty| {
                        (pty.run.as_ref())
                            .is_some_and(|slot| !matches!(slot.stage, Stage::Checking))
                    })
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// The user wrote to pane `id`: a run being settled ends as `UserTyped`
    /// at the next probe.
    pub(super) fn note_typed(&mut self, id: PaneId) {
        self.note_key(id, false, false);
    }

    /// The same, for a key that ends the line (`enter`) or interrupts the
    /// program (`interrupt`). The settle machine records the cursor's line at
    /// this moment, so what the user typed can be hidden from the report.
    pub(super) fn note_key(&mut self, id: PaneId, enter: bool, interrupt: bool) {
        let Some(pty) = self.panes.get_mut(&id).and_then(PaneState::pty_mut) else {
            return;
        };
        let line = pty.emu.live_cursor_line();
        if let Some(slot) = pty.run.as_mut() {
            slot.user_key(Key {
                line,
                enter,
                interrupt,
            });
        }
    }

    /// One reading of the pane while its run settles. The run ends, with one
    /// report, as soon as the settle machine says so.
    fn on_probe(
        &mut self,
        target: PaneId,
        foreground: Option<bool>,
        cwd: Option<PathBuf>,
        echo_off: Option<bool>,
    ) -> Vec<Effect> {
        let now = (self.clock)();
        let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        let busy = foreground.map_or(pty.busy, |shell| !shell);
        self.dirty |= std::mem::replace(&mut pty.busy, busy) != busy;
        let Some(slot) = pty.run.as_mut() else {
            return Vec::new();
        };
        // A run that was refused has no slot by now: this one was written.
        if std::mem::take(&mut slot.unseen) {
            let chat = slot.chat;
            self.say_card_run(chat, target, None);
            return self.on_probe(target, foreground, cwd, echo_off);
        }
        if matches!(slot.stage, Stage::Starting { .. }) {
            return self.on_starting(target, foreground, cwd);
        }
        let (chat, Stage::Running(run)) = (slot.chat, &mut slot.stage) else {
            return Vec::new();
        };
        if run.interrupted {
            let number = run.number;
            pty.run = None;
            self.say_in_chat(chat, interrupted_line(number));
            return self.flush_resumes(chat);
        }
        let probe = Probe {
            now,
            foreground,
            cwd: cwd.clone(),
            cursor_line: pty.emu.live_cursor_line(),
            generation: pty.emu.line_generation(),
            alt_screen: pty.emu.mouse_facts().alt_screen,
            echo_off,
        };
        let end = run.settle.step(&probe);
        if let Some(number) = run.settle.take_waiting().then_some(run.number) {
            self.say_in_chat(chat, format!("pane {number}: {WAITING}"));
            self.say_needs_you(chat, target);
        }
        match end {
            Some(end) => self.end_run(target, end, cwd),
            None => Vec::new(),
        }
    }

    /// One reading of a new shell that a command waits for. The command is
    /// written only on evidence that the shell's line editor is reading: it
    /// turned bracketed paste on, holds the terminal and is quiet. A shell
    /// that only printed something may be asking a question of its own.
    fn on_starting(
        &mut self,
        target: PaneId,
        foreground: Option<bool>,
        cwd: Option<PathBuf>,
    ) -> Vec<Effect> {
        let now = (self.clock)();
        let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        let (reading, pasted) = (pty.emu.modes().bracketed_paste, pty.pasted);
        let Some(mut slot) = pty.run.take() else {
            return Vec::new();
        };
        let call = (slot.chat, slot.turn, slot.call);
        let Stage::Starting {
            since,
            heard,
            used,
            folder,
            compared,
        } = &mut slot.stage
        else {
            return Vec::new();
        };
        if *used {
            return self.run_not_made(call, SHELL_USED);
        }
        let unanswered = |c: &Compared| {
            c.same.is_none() && now.saturating_duration_since(c.asked) >= FOLDER_WAIT
        };
        if compared.as_ref().is_some_and(unanswered) {
            return self.run_not_made(call, UNCHECKED_FOLDER);
        }
        let quiet = foreground == Some(true)
            && heard.is_some_and(|at| now.saturating_duration_since(at) >= QUIET);
        if !(reading && quiet) {
            if now.saturating_duration_since(*since) < SHELL_WAIT {
                pty.run = Some(slot);
                return Vec::new();
            }
            // With none ever on, the pane is remembered. A shell with no
            // bracketed paste and a question of its rc file read by `read`
            // look the same from here.
            pty.unready = !pasted;
            let reason = [NO_PROMPT, NO_PASTE_SEEN][usize::from(quiet && !pasted)];
            return self.run_not_made(call, reason);
        }
        // Where no folder can be read the question only offered to type.
        if let Some(shown) = folder.as_deref().filter(|_| self.cwd_readable) {
            let Some(found) = cwd.as_deref() else {
                return self.run_not_made(call, UNREADABLE_FOLDER);
            };
            // Two names may be one folder: the disk says, off the loop.
            if found != shown {
                match compared.as_ref().filter(|c| c.found == found) {
                    Some(c) if c.same == Some(true) => {}
                    Some(_) => {
                        pty.run = Some(slot);
                        return Vec::new();
                    }
                    None => {
                        let effect = Effect::CompareFolders {
                            target,
                            call: slot.call,
                            found: found.to_path_buf(),
                            shown: shown.to_path_buf(),
                        };
                        *compared = Some(Compared {
                            found: found.to_path_buf(),
                            asked: now,
                            same: None,
                        });
                        pty.run = Some(slot);
                        return vec![effect];
                    }
                }
            }
        }
        if cwd.is_some() {
            pty.proc_cwd = cwd;
        }
        // The checks the question was worded with, on the shell that is there.
        let ask = ApprovalAsk::Run {
            command: slot.command.clone(),
        };
        let (key, command) = ((slot.turn, slot.call), slot.command.as_str());
        // A question asked again for this call rechecks this shell.
        let chat = self.panes.get_mut(&slot.chat).and_then(PaneState::chat_mut);
        if let Some(chat) = chat {
            chat.set_run_moved(Some((key.0, key.1, Some(target))));
        }
        match self.y_run_blocker(slot.chat, Some(target), &ask, command) {
            Some(why) => self.type_run(slot.chat, Some(key), target, command, Some(why)),
            None => self.run_approved(slot.chat, key, target, (command, slot.why.as_deref())),
        }
    }

    /// The answer to `Effect::CompareFolders`. A different folder ends the
    /// call; the same one lets the next reading write.
    fn on_folders_compared(
        &mut self,
        target: PaneId,
        call: CallId,
        found: &Path,
        same: bool,
    ) -> Vec<Effect> {
        let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        let Some(slot) = pty.run.as_mut().filter(|slot| slot.call == call) else {
            return Vec::new();
        };
        let Stage::Starting {
            compared: Some(compared),
            ..
        } = &mut slot.stage
        else {
            return Vec::new();
        };
        if compared.found != found {
            return Vec::new();
        }
        compared.same = Some(same);
        if same {
            return Vec::new();
        }
        let call = (slot.chat, slot.turn, slot.call);
        pty.run = None;
        let found = sanitize::visible(&self.home_label(found));
        let line = format!("the new shell is in {found}, not in the folder shown");
        self.run_not_made_saying(call, MOVED_FOLDER, &line)
    }

    /// The run in `target` ended: its slot is freed (the `executing` mark with
    /// it), and the report goes out once. The real cwd comes first; the one
    /// the shell announced (OSC 7) is a labelled fallback. A `cd` leaves its
    /// system line. The output is read from the screen when the run settled,
    /// or timed out or could not be confirmed (the output so far); a
    /// full-screen program, a typing user and a closed pane carry none.
    fn end_run(&mut self, target: PaneId, end: End, real_cwd: Option<PathBuf>) -> Vec<Effect> {
        let number = self.pane_number(target);
        let Some(pty) = self.panes.get_mut(&target).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        let osc7 = pty.emu.cwd().map(Path::to_path_buf);
        let Some(RunSlot {
            chat,
            turn,
            call,
            command,
            stage: Stage::Running(run),
            resume,
            ..
        }) = pty.run.take()
        else {
            return Vec::new();
        };
        let output = match end {
            End::Settled | End::TimedOut | End::Unconfirmed | End::StillRunning | End::NoInput => {
                // Only a run that settled or could not be confirmed has its
                // prompt on the cursor line; a cut or waiting one has none.
                let prompt_below = matches!(end, End::Settled | End::Unconfirmed);
                (run.settle.anchor()).and_then(|anchor| {
                    let hidden = run.settle.hidden();
                    capture(&mut pty.emu, anchor, &command, prompt_below, &hidden)
                })
            }
            End::FullScreen | End::UserTyped | End::PaneGone => None,
        };
        let report = RunReport {
            on: run.on,
            number,
            end,
            cwd: cwd_result(real_cwd, osc7),
            cd_target: run.cd_target,
            output,
            withheld: run.settle.withheld(),
            limits: run.settle.rules(),
        };
        if resume {
            return self.end_follow(chat, command, report);
        }
        // A command cut at the cut-off keeps running: its call is answered
        // below, and the app goes on following it until it ends (design D9).
        if end == End::StillRunning {
            pty.run = Some(RunSlot {
                chat,
                turn,
                call,
                command: command.clone(),
                stage: Stage::Running(Running {
                    settle: run.settle.limits(Limits::Continue),
                    cd_target: None,
                    number: report.number,
                    on: report.on.clone(),
                    interrupted: false,
                }),
                by_user: false,
                unseen: false,
                why: None,
                resume: true,
            });
        }
        if let Some(state) = self.panes.get_mut(&chat).and_then(PaneState::chat_mut) {
            state.clear_run_fallbacks();
            if let Some(line) = system_line(&command, &report) {
                state.push_system_line(line);
            }
            // A `cd` out of the chat's folder is asked about when the turn
            // ends; one back inside it drops the earlier one.
            if let (Some(to), Some(folder)) = (cd_folder(&command, &report), state.origin_cwd()) {
                if to.starts_with(folder) {
                    self.follow_folders.remove(&chat);
                } else {
                    self.follow_folders.insert(chat, to.to_path_buf());
                }
            }
        }
        self.dirty = true;
        vec![Effect::RunDone {
            chat,
            turn,
            call,
            report: Box::new(report),
        }]
    }

    /// A policy refusal counts toward the pause like a grammar one.
    fn note_policy_fallback(&mut self, chat: PaneId) {
        if let Some(chat) = self.panes.get_mut(&chat).and_then(PaneState::chat_mut) {
            chat.note_run_fallback();
        }
    }

    /// Denies the calls whose run is in flight in the panes `ids`, about to
    /// close (a chat closing with them is answered by its own end).
    pub(super) fn deny_closing_runs(&mut self, ids: &[PaneId]) -> Vec<Effect> {
        let mut slots = Vec::new();
        for id in ids {
            if let Some(pty) = self.panes.get_mut(id).and_then(PaneState::pty_mut) {
                slots.extend(pty.run.take());
            }
        }
        // The user's own run has no call to deny: the chat is told instead.
        // The others of that chat may be the last the held outputs wait for.
        let mut effects: Vec<Effect> = Vec::new();
        for slot in slots.iter().filter(|s| s.resume && !ids.contains(&s.chat)) {
            self.say_in_chat(slot.chat, closed_line(slot.number()));
            effects.extend(self.flush_resumes(slot.chat));
        }
        // A run that was written is parked: it ends with a report, not a denial.
        effects.extend(
            (slots.into_iter())
                .filter(|slot| !ids.contains(&slot.chat) && !slot.resume)
                .flat_map(|slot| match slot.stage {
                    Stage::Checking | Stage::Starting { .. } => {
                        Self::deny(slot.chat, slot.turn, slot.call, PANE_GONE)
                    }
                    Stage::Running(run) => vec![Effect::RunDone {
                        chat: slot.chat,
                        turn: slot.turn,
                        call: slot.call,
                        report: Box::new(RunReport {
                            on: run.on,
                            number: run.number,
                            end: End::PaneGone,
                            cwd: None,
                            cd_target: None,
                            output: None,
                            withheld: false,
                            limits: run.settle.rules(),
                        }),
                    }],
                }),
        );
        effects
    }

    /// The pane numbered `number` has closed: the final output of a command
    /// it ran, held until its chat is free, is dropped, with a line. The
    /// number is app-wide and never reused, so it names that pane alone. A
    /// chat that closed with it is gone and says nothing.
    pub(super) fn drop_held_of_pane(&mut self, number: usize) {
        let dropped: Vec<_> = (self.held_resumes)
            .extract_if(.., |h| h.1 == number)
            .collect();
        for (chat, number, ..) in dropped {
            self.say_in_chat(chat, format!("pane {number}: {NOT_SENT}"));
        }
    }

    /// Chat `id` is gone: its runs go too, the ones the user ran included.
    pub(super) fn drop_chat_slots(&mut self, id: PaneId) {
        for pty in self.panes.values_mut().filter_map(PaneState::pty_mut) {
            pty.run.take_if(|slot| slot.chat == id);
            pty.typed.take_if(|t| t.chat == id);
        }
        self.held_resumes.retain(|(chat, ..)| *chat != id);
    }

    /// Drops every run slot that `stale` names, which frees the pane's
    /// `executing` mark, and says whether there was one. A late answer for a
    /// dropped slot is ignored.
    pub(super) fn drop_run_slots(&mut self, stale: impl Fn(&RunSlot) -> bool) -> bool {
        let mut dropped = false;
        for pty in self.panes.values_mut().filter_map(PaneState::pty_mut) {
            dropped |= pty
                .run
                .take_if(|slot| !slot.resume && stale(slot))
                .is_some();
        }
        dropped
    }
}
