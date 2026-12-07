//! The local notes in a turn (chat-memory-local): ranked against the
//! question, wrapped under the nonce of the load and kept as the record of
//! the turn.

use std::{
    path::{Component, Path},
    time::{SystemTime, UNIX_EPOCH},
};

use super::{ChatState, Entry, adapters, memory::MemoryLine};
use crate::core::ai::memory::{
    context::{ContextBlock, local_block},
    local::rank::{Candidate, Engine, Injection, RankCtx, budget_for, rank},
};

/// The nonce of the load and what the last turn injected.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LocalMemory {
    nonce: String,
    last: Option<(u64, Injection)>,
}

impl ChatState {
    /// Keeps the nonce of the load whose notes this chat holds.
    pub fn set_local_nonce(&mut self, nonce: String) {
        self.memory.local.nonce = nonce;
    }

    /// The turn and what it injected from the local notes, while the chat
    /// holds any.
    pub fn local_injection(&self) -> Option<(u64, &Injection)> {
        self.memory
            .local
            .last
            .as_ref()
            .map(|(turn, inj)| (*turn, inj))
    }

    /// The memory text a turn carries: the block of the local notes ranked
    /// against `question` first, then the engram block. The line at the top of
    /// the transcript shows what the turn carries. `None` for an engine that
    /// cannot carry it.
    pub(super) fn turn_memory(&mut self, question: &str, engine: &str) -> Option<String> {
        if !adapters::carries_memory(engine) {
            return None;
        }
        let local = self.local_block_for(question, engine);
        let engram = self.memory.injected().cloned();
        if !self.memory.local_notes.is_empty() {
            let blocks = local.iter().chain(engram.iter());
            let text = blocks.clone().map(|b| b.text.as_str()).collect::<Vec<_>>();
            self.set_memory_line(text.join("\n\n"), blocks.map(|b| b.notes).sum());
        }
        let blocks: Vec<String> = local.into_iter().chain(engram).map(|b| b.text).collect();
        (!blocks.is_empty()).then(|| blocks.join("\n\n"))
    }

    /// Ranks the local notes against the question for the turn about to be
    /// sent, wraps what fits and records the turn.
    fn local_block_for(&mut self, question: &str, engine: &str) -> Option<ContextBlock> {
        let memory = &self.memory;
        let root = memory.local_root.as_ref()?;
        if memory.local_notes.is_empty() {
            return None;
        }
        let candidates: Vec<Candidate> = memory
            .local_notes
            .iter()
            .map(|l| Candidate {
                note: &l.note,
                injectable: l.injectable,
                replaced: false,
            })
            .collect();
        let kind = if adapters::is_cli_engine(engine) {
            Engine::Cli
        } else {
            Engine::Server {
                window_tokens: self.window,
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let store = root.store.clone();
        // A ref that leaves the project never counts as existing.
        let ref_exists = |r: &str| {
            let path = Path::new(r);
            path.is_relative()
                && !path.components().any(|c| matches!(c, Component::ParentDir))
                && store.join(path).exists()
        };
        let ctx = RankCtx {
            area: &root.area,
            question,
            now,
            ref_exists: &ref_exists,
        };
        let mut inj = rank(&candidates, &ctx, budget_for(kind));
        let project = root
            .store
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let block = local_block(&mut inj, &memory.local.nonce, &project);
        self.memory.local.last = Some((self.turn + 1, inj));
        block
    }

    /// Shows what the turn carries: the line is made, updated or removed.
    fn set_memory_line(&mut self, text: String, notes: usize) {
        let at = self
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Memory(_)));
        match (at, notes) {
            (Some(at), 0) => {
                self.entries.remove(at);
            }
            (Some(at), _) => {
                if let Entry::Memory(line) = &mut self.entries[at] {
                    line.text = text;
                    line.notes = notes;
                }
            }
            (None, 0) => {}
            (None, _) => self.entries.insert(
                0,
                Entry::Memory(MemoryLine {
                    text,
                    notes,
                    expanded: false,
                }),
            ),
        }
    }
}
