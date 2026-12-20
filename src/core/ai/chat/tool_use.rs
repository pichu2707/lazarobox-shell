//! Which tools a chat and its workers called since the chat was opened, for
//! the task board. Made only from the events of the host that runs the calls,
//! as the tool rows are; kept apart from them because a resumed conversation
//! replaces the transcript and not what this chat did.

use std::{
    collections::{BTreeMap, btree_map::Entry},
    time::Instant,
};

use super::{
    ChatState, Phase,
    approval::shown_name,
    engine::{CallId, Work},
};
use crate::core::ai::{
    orchestra::{WorkerKey, event::TraceItem},
    tools::is_tool,
};

/// One tool, or one MCP server with all its tools.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ToolUse {
    pub name: String,
    /// `name` is an MCP server of the user.
    pub server: bool,
    /// The calls that ended well.
    pub done: usize,
    /// The calls that did not do their work: an error, a command that failed,
    /// a denial, or a turn that ended before their result.
    pub failed: usize,
    /// The calls nobody knows the end of: a command in a pane of the user.
    pub unknown: usize,
    /// A call runs now. One that waits for the user does not run.
    pub running: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Call {
    name: String,
    /// Its name in the MCP server `name`; `None` for a lazarobox tool.
    tool: Option<String>,
    /// When it was announced or, if it waited for the user, answered.
    at: Instant,
    /// The transcript of its worker says that it asks, and the chat has not
    /// asked yet.
    held: bool,
    /// The turn it was announced in: an open call of an older one never ends.
    turn: u64,
    /// The worker that made it, once its own transcript says so.
    worker: Option<WorkerKey>,
    end: Option<Work>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct Calls {
    /// By id: the host gives each call its own, so one that is told twice (in
    /// the chat and in the transcript of its worker) counts once.
    seen: BTreeMap<u64, Call>,
    /// The MCP servers that run for the last turn and offer a tool.
    servers: Vec<String>,
}

impl ToolUse {
    /// The calls that are over.
    pub fn calls(&self) -> usize {
        self.done + self.failed + self.unknown
    }
}

impl ChatState {
    /// A call was announced. The host's own questions come as calls too
    /// (`review`, `limit`): no agent made them, so they are left out.
    /// Returns whether it is new.
    pub(super) fn note_call(
        &mut self,
        id: CallId,
        name: &str,
        server: Option<(String, String)>,
        at: Instant,
    ) -> bool {
        let (name, tool) = match server {
            Some((server, tool)) => (shown_name(&server), Some(tool)),
            None if is_tool(name) => (name.to_owned(), None),
            None => return false,
        };
        let call = Call {
            name,
            tool,
            at,
            held: false,
            turn: self.turn,
            worker: None,
            end: None,
        };
        match self.calls.seen.entry(id.0) {
            Entry::Vacant(free) => free.insert(call).end.is_none(),
            Entry::Occupied(_) => false,
        }
    }

    /// `id` goes on at `now`: the chat heard of it, or the user answered it.
    pub fn start_call(&mut self, id: CallId, now: Instant) {
        if let Some(call) = self.calls.seen.get_mut(&id.0) {
            (call.at, call.held) = (now, false);
        }
    }

    /// Returns whether it ended now.
    pub(super) fn note_result(&mut self, id: CallId, work: Work) -> bool {
        let call = self.calls.seen.get_mut(&id.0);
        call.is_some_and(|call| call.end.replace(work) != Some(work))
    }

    /// A step of a worker of the pane's run. Returns whether a figure changed.
    pub fn note_worker_step(&mut self, worker: WorkerKey, item: &TraceItem, now: Instant) -> bool {
        if self.orch_run != Some(worker.run) {
            return false;
        }
        match item {
            TraceItem::Call { id, name, asks, .. } => {
                let new = self.note_call(*id, name, None, now);
                let Some(call) = self.calls.seen.get_mut(&id.0) else {
                    return false;
                };
                call.held |= new && *asks;
                call.worker.replace(worker) != Some(worker) && !call.held
            }
            TraceItem::Result { id, work, .. } => self.note_result(*id, *work),
            _ => false,
        }
    }

    /// The servers the runtime has running for this turn, none until it says.
    pub(super) fn note_servers(&mut self, names: &[String]) {
        self.calls.servers = names.iter().map(|name| shown_name(name)).collect();
    }

    /// The calls that wait for the user: nothing was called yet.
    fn waiting_calls(&self) -> Vec<CallId> {
        let asks = self.approvals();
        let asks = asks.pending().into_iter().chain(asks.queued());
        let asks = asks.filter_map(|ask| Some(ask.call()?.1));
        let notes = self.memory.note_questions.iter().map(|q| q.call.call);
        asks.chain(notes).collect()
    }

    /// Whether `call` has no result and still can have one.
    fn is_open(&self, call: &Call) -> bool {
        let live = match call.worker {
            Some(worker) => self.orch_run == Some(worker.run),
            None => self.phase != Phase::Idle && call.turn == self.turn,
        };
        call.end.is_none() && live
    }

    /// The newest call of [`Self::tool_uses`] that runs: the tool or the
    /// server, the tool of that server, and since when.
    pub fn in_use(&self, worker: Option<WorkerKey>) -> Option<(String, Option<String>, Instant)> {
        let waiting = self.waiting_calls();
        let mut calls = self.calls.seen.iter().rev();
        let (_, call) = calls.find(|(id, call)| {
            (worker.is_none() || call.worker == worker)
                && self.is_open(call)
                && !call.held
                && !waiting.contains(&CallId(**id))
        })?;
        Some((call.name.clone(), call.tool.clone(), call.at))
    }

    /// What `worker` called or, with none, the chat and all its workers, with
    /// the servers nobody called yet.
    pub fn tool_uses(&self, worker: Option<WorkerKey>) -> Vec<ToolUse> {
        let waiting = self.waiting_calls();
        let mut uses: Vec<ToolUse> = Vec::new();
        let mut at = |name: &str, server: bool| {
            let known = uses
                .iter()
                .position(|u| (u.server, &*u.name) == (server, name));
            known.unwrap_or_else(|| {
                uses.push(ToolUse {
                    name: name.to_owned(),
                    server,
                    ..ToolUse::default()
                });
                uses.len() - 1
            })
        };
        let mut counts = Vec::new();
        for (id, call) in &self.calls.seen {
            if worker.is_some() && call.worker != worker {
                continue;
            }
            let running = self.is_open(call);
            if running && (call.held || waiting.contains(&CallId(*id))) {
                continue;
            }
            counts.push((at(&call.name, call.tool.is_some()), call.end, running));
        }
        // A worker is never given a server (agent-tools, D31).
        for name in self.calls.servers.iter().filter(|_| worker.is_none()) {
            at(name, true);
        }
        for (n, end, running) in counts {
            match end {
                Some(Work::Done) => uses[n].done += 1,
                Some(Work::Unknown) => uses[n].unknown += 1,
                None if running => uses[n].running = true,
                Some(Work::Failed) | None => uses[n].failed += 1,
            }
        }
        uses
    }
}
