//! Which tools a chat and its workers called since the chat was opened, for
//! the task board. Made only from the events of the host that runs the calls,
//! as the tool rows are; kept apart from them because a resumed conversation
//! replaces the transcript and not what this chat did.

use std::collections::BTreeMap;

use super::{
    ChatState, Phase,
    approval::{ApprovalAsk, shown_name},
    engine::{CallId, ToolStatus},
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
    /// The calls that did no work: an error, a denial, or a turn that ended
    /// before their result.
    pub failed: usize,
    /// A call runs now. One that waits for the user does not run.
    pub running: bool,
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Call {
    name: String,
    server: bool,
    /// The turn it was announced in: an open call of an older one never ends.
    turn: u64,
    /// The worker that made it, once its own transcript says so.
    worker: Option<WorkerKey>,
    end: Option<ToolStatus>,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) struct Calls {
    /// By id: the host gives each call its own, so one that is told twice (in
    /// the chat and in the transcript of its worker) counts once.
    seen: BTreeMap<u64, Call>,
    /// The MCP servers that run for the last turn and offer a tool.
    servers: Vec<String>,
}

impl ChatState {
    /// A call was announced. The host's own questions come as calls too
    /// (`review`, `limit`): no agent made them, so they are left out.
    pub(super) fn note_call(&mut self, id: CallId, name: &str, ask: Option<&ApprovalAsk>) {
        let (name, server) = match ask {
            Some(ApprovalAsk::External { server, .. }) => (server.as_str(), true),
            _ if is_tool(name) => (name, false),
            _ => return,
        };
        let turn = self.turn;
        self.calls.seen.entry(id.0).or_insert_with(|| Call {
            name: name.to_owned(),
            server,
            turn,
            worker: None,
            end: None,
        });
    }

    pub(super) fn note_result(&mut self, id: CallId, status: ToolStatus) {
        if let Some(call) = self.calls.seen.get_mut(&id.0) {
            call.end = Some(status);
        }
    }

    /// A step of a worker of the pane's run. Returns whether a figure changed.
    pub fn note_worker_step(&mut self, worker: WorkerKey, item: &TraceItem) -> bool {
        if self.orch_run != Some(worker.run) {
            return false;
        }
        match item {
            TraceItem::Call { id, name, .. } => {
                self.note_call(*id, name, None);
                if let Some(call) = self.calls.seen.get_mut(&id.0) {
                    call.worker = Some(worker);
                }
            }
            TraceItem::Result { id, status, .. } => self.note_result(*id, *status),
            _ => return false,
        }
        true
    }

    /// The servers the runtime has running for this turn, none until it says.
    pub(super) fn note_servers(&mut self, names: &[String]) {
        self.calls.servers = names.iter().map(|name| shown_name(name)).collect();
    }

    /// What `worker` called or, with none, the chat and all its workers, with
    /// the servers nobody called yet.
    pub fn tool_uses(&self, worker: Option<WorkerKey>) -> Vec<ToolUse> {
        let asks = self.approvals();
        let asks = asks.pending().into_iter().chain(asks.queued());
        let asked: Vec<u64> = asks.filter_map(|ask| Some(ask.call()?.1.0)).collect();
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
            let live = match call.worker {
                Some(worker) => self.orch_run == Some(worker.run),
                None => self.phase != Phase::Idle && call.turn == self.turn,
            };
            let running = call.end.is_none() && live;
            // It waits for the user: nothing was called yet.
            if running && asked.contains(id) {
                continue;
            }
            counts.push((at(&call.name, call.server), call.end, running));
        }
        // A worker is never given a server (agent-tools, D31).
        for name in self.calls.servers.iter().filter(|_| worker.is_none()) {
            at(name, true);
        }
        for (n, end, running) in counts {
            let done = end == Some(ToolStatus::Ok);
            uses[n].done += usize::from(done);
            uses[n].failed += usize::from(!done && !running);
            uses[n].running |= running;
        }
        uses
    }
}
