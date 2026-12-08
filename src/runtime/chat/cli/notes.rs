//! The text the user queues while a wired claude turn runs (chat-turn-input).
//!
//! claude runs with `--input-format stream-json --replay-user-messages`: it
//! keeps reading user messages on stdin, takes each at the next pause between
//! tool calls, and echoes it on stdout when it does (claude 2.1.333). So the
//! turn writes the conversation, and the queued text only while claude is at
//! a pause (one of our tool calls started and its result is not back): until
//! then the queue is the app's, and `Up` can take a text back. A text queued
//! during the final answer is never written; it goes when the turn ends. A
//! note is said taken only once claude echoed it and the model answered.
//! A note claude has not echoed when the turn ends was not taken: claude would
//! run it as a second turn, so the runtime closes stdin at `result` and stops
//! the process at once, and the note stays queued for the next turn.

use std::{
    sync::{Mutex, PoisonError},
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::ChildStdin};

use super::super::ollama::{NOTES, Notes, unsent_part};
use crate::core::ai::{
    chat::claude::user_line,
    guard::{self, SessionGuard, mask_text},
};

/// How often a turn looks for a new queued note.
const POLL: Duration = Duration::from_millis(100);

/// The notes of one turn whose CLI reads them on stdin.
pub(super) struct Live {
    /// The conversation, the first user message: its echo is not a note.
    prompt: Vec<u8>,
    /// The pane's vault, taken where the turn runs: the stdin writer may not.
    guard: SessionGuard,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// claude echoed a first user message (the conversation, normally).
    echoed: bool,
    /// claude is at a pause: a tool call of ours started, its result is not
    /// back yet (the decoder's `pausing`).
    pausing: bool,
    /// Every note written on stdin, in order.
    written: Vec<String>,
    /// How many of them claude echoed, in the same order.
    taken: usize,
    /// Notes taken that the model has not answered yet.
    unsaid: Vec<String>,
    /// Secrets masked in notes written since the turn last asked.
    masked: usize,
    /// Personal data items replaced in them.
    personal: usize,
}

impl Live {
    /// `prompt` is the first stdin line: the conversation.
    pub(super) fn new(prompt: &[u8]) -> Self {
        Self {
            prompt: prompt.to_vec(),
            guard: crate::runtime::chat::note_guard(true),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Writes the conversation, then each new note, until the turn drops it
    /// (which closes stdin) or claude stops reading.
    pub(super) async fn feed(&self, mut stdin: ChildStdin) {
        if stdin.write_all(&self.prompt).await.is_err() {
            return;
        }
        loop {
            tokio::time::sleep(POLL).await;
            if let Some(note) = self.next()
                && stdin.write_all(&user_line(&note)).await.is_err()
            {
                return;
            }
        }
    }

    /// Whether claude is at a pause, as the decoder last said.
    pub(super) fn pausing(&self, pausing: bool) {
        self.state().pausing = pausing;
    }

    /// The secrets masked and the personal data items replaced in the notes
    /// written since the last call.
    pub(super) fn masked(&self) -> (usize, usize) {
        let mut state = self.state();
        (
            std::mem::take(&mut state.masked),
            std::mem::take(&mut state.personal),
        )
    }

    /// At a pause, the queued text claude has not had: the app's queue still
    /// starts with the notes written whose `NoteTaken` it has not seen.
    /// Between pauses the slot is left alone.
    fn next(&self) -> Option<String> {
        if !self.state().pausing {
            return None;
        }
        let (queued, seen) = NOTES.try_with(Notes::take_seen).ok().flatten()?;
        let mut state = self.state();
        let note = unsent_part(&queued, state.written.get(seen..).unwrap_or_default())?;
        state.written.push(note.clone());
        // E3: a CLI engine is a cloud one, so claude gets the masked text.
        let (sendable, report) = mask_text(&note, true, &mut guard::open(&self.guard));
        state.masked += report.secrets;
        state.personal += report.personal;
        Some(sendable)
    }

    /// claude echoed a user message: the conversation once, first; then the
    /// next note written, when it is that one.
    pub(super) fn echoed(&self, text: &str) {
        let mut state = self.state();
        if !std::mem::replace(&mut state.echoed, true) && user_line(text) == self.prompt {
            return;
        }
        // claude echoes the masked text; the app is told the user's own.
        if let Some(note) = state.written.get(state.taken).cloned()
            && mask_text(&note, true, &mut guard::open(&self.guard)).0 == text
        {
            state.taken += 1;
            state.unsaid.push(note);
        }
    }

    /// The notes taken that the model has now answered: to say taken.
    pub(super) fn answered(&self) -> Vec<String> {
        std::mem::take(&mut self.state().unsaid)
    }

    /// A note was written that claude never took into the turn.
    pub(super) fn untaken(&self) -> bool {
        let state = self.state();
        state.taken < state.written.len()
    }
}
