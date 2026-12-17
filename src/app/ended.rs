//! What a pane remembers of the program that ended in it, and the mark that
//! says so on its screen. The record is on the pane itself, so it does not
//! depend on the task link, which goes with the task.

use super::*;
use crate::core::{pane::Pane, tasks::TaskId};

/// A pane whose program is gone and which is still shown.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct Ended {
    /// What ran in it, when that is known.
    pub ran: Option<Ran>,
    /// Whether the mark is already on its screen.
    pub marked: bool,
}

/// The program that ran in an ended pane.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Ran {
    /// A task's terminal agent: its exit status when one was reported, and
    /// whether it was stopped from the board.
    Agent {
        program: &'static str,
        status: Option<u32>,
        /// The signal that killed it, by name, when the library said so.
        signal: Option<String>,
        stopped: bool,
        task: TaskId,
    },
    /// An update's `cargo install`; the error code is in the pane's own text.
    Update { version: String, installed: bool },
}

/// The keys that close a pane: `Ctrl+Space`, then `w`, then `q`.
pub(crate) const CLOSE_KEYS: &str = "Ctrl+Space w q";

impl Ran {
    /// The line the pane shows once it ended, on a row of its own. An update
    /// pane has its own closing line, written when its job ended.
    fn mark(&self) -> Option<String> {
        match self {
            Self::Agent {
                program,
                status,
                signal,
                stopped,
                ..
            } => Some(match (stopped, signal, status) {
                (true, ..) => format!("[{program} stopped from the board]"),
                (false, Some(signal), _) => format!("[{program} was killed ({signal})]"),
                (false, None, Some(code)) => format!("[{program} finished (exit code {code})]"),
                (false, None, None) => format!("[{program} finished]"),
            }),
            Self::Update { .. } => None,
        }
    }
}

/// Takes back what the program left on, so the pane is a plain screen the
/// wheel can scroll: mouse tracking, focus reports, bracketed paste and the
/// alternate screen. A half-written escape or character is cancelled first.
/// The last frame of a full-screen program is not lost: it is drawn again on
/// the main screen, whose own rows go up into the history.
fn reset_modes(pane: &mut Pane) {
    let frame = pane
        .mouse_facts()
        .alt_screen
        .then(|| pane.screen_formatted());
    let mut bytes =
        b"\x18\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?1004l\x1b[?2004l".to_vec();
    if let Some(frame) = frame {
        let rows = usize::from(pane.screen_size().rows);
        bytes.extend(
            format!(
                "\x1b[?1049l\x1b[{rows};1H{}\x1b[H\x1b[2J",
                "\n".repeat(rows)
            )
            .bytes(),
        );
        bytes.extend(frame);
    }
    pane.feed(&bytes);
}

/// What to feed `pane` so that `text` stands on a row of its own right below
/// the last text on its screen, whatever the program left on: a colour, a
/// scroll region, the origin mode, no wrapping, a character set. The cursor
/// is placed with absolute moves; a full screen scrolls one row for it.
fn mark_bytes(pane: &Pane, text: &str) -> Vec<u8> {
    let size = pane.screen_size();
    let written = |row: u16| {
        (0..size.cols).any(|col| {
            pane.cell(row, col)
                .is_some_and(|cell| !cell.text.is_empty())
        })
    };
    let mut row = (0..size.rows)
        .rev()
        .find(|r| written(*r))
        .map_or(0, |r| r + 1);
    // Reset what changes where text goes: attributes, the character sets,
    // insert mode, origin mode, the scroll region (it homes the cursor), wrap.
    let mut bytes = b"\x1b[0m\x1b(B\x0f\x1b[4l\x1b[?6l\x1b[r\x1b[?7h".to_vec();
    if row >= size.rows {
        bytes.extend(format!("\x1b[{};1H\n", size.rows).bytes());
        row = size.rows.saturating_sub(1);
    }
    bytes.extend(format!("\x1b[{};1H\x1b[2K{text}", row + 1).bytes());
    bytes
}

impl App {
    /// `ran` ended in pane `id`, which stays: the mark goes on its screen and
    /// the pane keeps the record.
    pub(super) fn end_pane(&mut self, id: PaneId, ran: Option<Ran>) -> Vec<Effect> {
        let mark = ran.as_ref().and_then(Ran::mark);
        // An update tab behaves as it always did: the runtime is not told.
        let told = matches!(ran, Some(Ran::Agent { .. }));
        let Some(pty) = self.panes.get_mut(&id).and_then(PaneState::pty_mut) else {
            return Vec::new();
        };
        if let Some(text) = &mark {
            reset_modes(&mut pty.emu);
            let bytes = mark_bytes(&pty.emu, text);
            pty.emu.feed(&bytes);
        }
        pty.ended = Some(Ended { ran, marked: true });
        if let Some(text) = mark {
            let text = text.trim_matches(['[', ']']);
            self.notice = Some(if self.tab().focus == id {
                // The keys first: a narrow statusline cuts the end.
                format!("{CLOSE_KEYS} closes this pane · {text}")
            } else {
                // The keys would close the focused pane, not this one.
                format!("tasks: {text}; its pane stays open")
            });
        }
        self.dirty = true;
        if told {
            vec![Effect::PaneEnded(id)]
        } else {
            Vec::new()
        }
    }
}

impl App {
    /// A key, a paste or the prefix literal reached the focused pane. When
    /// its agent has ended nothing is there to take it: say so, and which
    /// keys close the pane. Returns whether it did.
    pub(super) fn say_ended(&mut self) -> bool {
        let Some(Ended {
            ran: Some(ran @ Ran::Agent { program, .. }),
            ..
        }) = self.ended(self.tab().focus).cloned()
        else {
            return false;
        };
        let how = match ran {
            Ran::Agent { stopped: true, .. } => "stopped",
            Ran::Agent {
                signal: Some(_), ..
            } => "was killed",
            _ => "finished",
        };
        self.notice = Some(format!(
            "{CLOSE_KEYS} closes this pane · {program} {how}, nothing runs here"
        ));
        // A paste redraws nothing by itself, unlike a key.
        self.dirty = true;
        true
    }
}
