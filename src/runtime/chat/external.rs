//! The user's MCP servers of a chat, started for a turn that has tools on.
//!
//! The servers belong to the chat, not to a turn: the first turn with tools
//! starts them (spawn and `tools/list`, nothing is called) and tells the chat,
//! later turns reuse them, and they stop when the chat closes, when a turn
//! comes without tools, and at quit. A server that failed to start is not
//! retried while the set is reused: the chat keeps that outcome until it is
//! closed or a turn without tools resets it.
//!
//! The set is made inside the turn's task, ahead of the engine, so a cancelled
//! turn that is still starting drops the half-started servers (their processes
//! die with them). A chat closed during a start is caught by the pane's epoch.
//! Nothing starts for an engine that will not be wired (a CLI that runs bare).
//!
//! Each start of a set reads `secrets.toml` again (off the UI thread), so an
//! edit applies at the next start; its problems are told to the chat once per
//! start, and a value reaches only the server of its table.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use tokio::sync::mpsc;

use super::{Chats, Wires};
use crate::{
    core::{
        ai::{
            chat::{
                adapters::external_tools_tokens,
                engine::{ChatRequest, StreamEvent, Tools},
            },
            config::{
                LocalOnlySource, McpServer, mcp_disabled, mcp_not_configured, mcp_not_for_folder,
            },
            loadout::{Item, Menu, Out, effective, server_facts},
            tools::registry::FamilySet,
        },
        layout::PaneId,
    },
    runtime::{
        mcp::{
            active::active_servers,
            client::Timeouts,
            external::{ExternalSet, Slot},
        },
        mcp_secrets,
    },
};

/// The servers a chat is running, and what they were started for.
type Running = (Vec<McpServer>, Arc<ExternalSet>);

/// What the chats of the app have running. `epochs` counts, per pane, how
/// many times its servers were retired: a start that finds the count changed
/// belongs to a chat that was closed meanwhile.
#[derive(Default)]
struct State {
    running: HashMap<PaneId, Running>,
    /// The notice lines about servers that did not start for a pane (local
    /// only, or a loadout naming one that cannot), as last told to its chat:
    /// they go out once per set, not once per turn.
    refused: HashMap<PaneId, Vec<String>>,
    epochs: HashMap<PaneId, u64>,
}

impl State {
    fn epoch(&self, pane: PaneId) -> u64 {
        self.epochs.get(&pane).copied().unwrap_or(0)
    }
}

/// The configured servers and the sets that run.
#[derive(Clone)]
pub(super) struct Externals {
    list: Arc<Vec<McpServer>>,
    /// The neutral working directory of every server (`$HOME`).
    home: PathBuf,
    /// Where `secrets.toml` is, read on each start of a set; `None` (no
    /// config folder) gives every server the host's values only.
    secrets: Option<PathBuf>,
    /// Whether a turn's engine gets its tools wired at all.
    wires: Wires,
    sets: Arc<Mutex<State>>,
}

impl Default for Externals {
    fn default() -> Self {
        Self::new(Vec::new(), PathBuf::new(), Arc::new(|_| false))
    }
}

/// What a turn needs to start its chat's servers.
pub(super) struct Start {
    pub externals: Externals,
    pub slot: Slot,
    /// Local-only mode was on when the turn was built: only the servers that
    /// say `local = true` start.
    pub local_only: Option<LocalOnlySource>,
    /// The connector names the chat's loadout allows; `None` narrows nothing.
    pub connectors: Option<Vec<String>>,
}

impl Externals {
    pub fn new(list: Vec<McpServer>, home: PathBuf, wires: Wires) -> Self {
        Self {
            list: Arc::new(list),
            home,
            secrets: None,
            wires,
            sets: Arc::default(),
        }
    }

    /// A start for the turn of `request`, or `None` when nothing is configured
    /// or its engine will not get the tools.
    pub fn start_for(&self, slot: Slot, request: &ChatRequest) -> Option<Start> {
        // A loadout that names a server needs a start even with an empty
        // list: the name is told, never dropped.
        let names = request.connectors.as_ref().is_some_and(|n| !n.is_empty());
        let wanted = (!self.list.is_empty() || names) && (self.wires)(request);
        wanted.then(|| Start {
            externals: self.clone(),
            slot,
            local_only: request.local_only.clone(),
            connectors: request.connectors.clone(),
        })
    }

    /// Takes the set of `pane` out, to stop it, and marks the pane so that a
    /// start still in flight for it is stopped when it finishes.
    /// What the chat was told about refused servers is kept: it goes only
    /// with [`Externals::forget_refusals`].
    pub fn retire(&self, pane: PaneId) -> Option<Arc<ExternalSet>> {
        self.take_running(pane).map(|(_, set)| set)
    }

    /// [`Externals::retire`], with the list the set was started for.
    fn take_running(&self, pane: PaneId) -> Option<Running> {
        let mut state = self.sets.lock().ok()?;
        *state.epochs.entry(pane).or_default() += 1;
        state.running.remove(&pane)
    }

    /// The chat of `pane` closed, or local-only mode went off: what it was
    /// told about refused servers is not true any more.
    pub fn forget_refusals(&self, pane: PaneId) {
        if let Ok(mut state) = self.sets.lock() {
            state.refused.remove(&pane);
        }
    }

    /// Every chat forgets what it was told about refused servers.
    pub fn forget_all_refusals(&self) {
        if let Ok(mut state) = self.sets.lock() {
            state.refused.clear();
        }
    }

    /// Whether `names`, the notice lines about `pane`'s servers, differ from
    /// what its chat was last told.
    fn refusal_is_new(&self, pane: PaneId, names: &[String]) -> bool {
        let Ok(state) = self.sets.lock() else {
            return true;
        };
        state
            .refused
            .get(&pane)
            .map_or(!names.is_empty(), |t| t != names)
    }

    /// Remembers what `pane`'s chat was told.
    fn store_refused(&self, pane: PaneId, names: Vec<String>) {
        if let Ok(mut state) = self.sets.lock() {
            if names.is_empty() {
                state.refused.remove(&pane);
            } else {
                state.refused.insert(pane, names);
            }
        }
    }

    /// Takes every set out, to stop them at quit.
    pub fn drain(&self) -> Vec<Arc<ExternalSet>> {
        let Ok(mut state) = self.sets.lock() else {
            return Vec::new();
        };
        state.running.drain().map(|(_, (_, set))| set).collect()
    }

    /// The set of `pane` for `active`: the running one, or a new one (the old
    /// one stops) announced to the chat through `events`. A change of the
    /// list, as when local-only mode comes on, starts the whole set again. The
    /// flag says whether the set is kept for the chat: `false` when the chat
    /// closed meanwhile.
    async fn set_for(
        &self,
        pane: PaneId,
        active: Vec<McpServer>,
        events: &mpsc::Sender<StreamEvent>,
    ) -> (Arc<ExternalSet>, bool) {
        let running = self.sets.lock().ok().and_then(|state| {
            state
                .running
                .get(&pane)
                .filter(|(list, _)| *list == active)
                .map(|(_, set)| set.clone())
        });
        if let Some(set) = running {
            return (set, true);
        }
        let old = self.take_running(pane);
        let epoch = self.sets.lock().map_or(0, |state| state.epoch(pane));
        if let Some((_, old)) = old {
            old.shutdown().await;
        }
        let (set, problems) = self.start_set(&active).await;
        let kept = self.sets.lock().is_ok_and(|mut state| {
            let open = state.epoch(pane) == epoch;
            if open {
                state.running.insert(pane, (active, set.clone()));
            }
            open
        });
        if !kept {
            // The chat closed while the servers were starting: nobody owns
            // them. The turn goes on without them (its calls are refused).
            set.shutdown().await;
            return (set, false);
        }
        let problems = problems.into_iter().map(|p| format!("mcp: {p}"));
        for line in problems.chain(set.announcements()) {
            let _ = events.send(StreamEvent::Notice(line)).await;
        }
        (set, true)
    }

    /// Starts `active` and the `secrets.toml` problems of that start.
    async fn start_set(&self, active: &[McpServer]) -> (Arc<ExternalSet>, Vec<String>) {
        // Read again on every start, off the UI thread, so an edit applies
        // at the next start. A read that panicked uses no value and says
        // so, like a file that cannot be read.
        let loaded = mcp_secrets::load_for_start(self.secrets.clone()).await;
        let refs: Vec<&McpServer> = active.iter().collect();
        let set = Arc::new(
            ExternalSet::start_with(
                &refs,
                &self.home,
                |name| std::env::var_os(name),
                &loaded.secrets,
                Timeouts::default(),
            )
            .await,
        );
        // The problems name at most a table and a key, never a value.
        (set, loaded.problems)
    }
}

impl Chats {
    /// Where the user's `secrets.toml` is (openspec `mcp-secrets`): read on
    /// each start of a chat's servers, never written. `None` leaves every
    /// server with lazarobox's own environment only.
    pub fn with_secrets(mut self, path: Option<PathBuf>) -> Self {
        self.externals.secrets = path;
        self
    }
}

impl Start {
    /// Starts or reuses the servers for the turn on `tools` and hands them to
    /// the turn: the engine's tools, and the slot its session and host read.
    pub async fn run(&self, pane: PaneId, tools: &mut Tools, events: &mpsc::Sender<StreamEvent>) {
        let Tools::On {
            origin, external, ..
        } = tools
        else {
            return;
        };
        let mut active = active_servers(&self.externals.list, origin.as_deref());
        let mut refused: Vec<String> = Vec::new();
        if let Some(names) = &self.connectors {
            // A loadout only narrows: its names meet the configured, enabled
            // and active servers, and what it names but cannot have is told.
            let (kept, lines) = narrowed(
                &self.externals.list,
                active,
                names,
                self.local_only.as_ref(),
            );
            active = kept;
            refused = lines;
        } else if let Some(by) = &self.local_only {
            // In the mode, only what the user declared local starts (Q3 b);
            // the claim is theirs and is not checked.
            let (kept, left): (Vec<McpServer>, Vec<McpServer>) =
                active.into_iter().partition(|server| server.local);
            active = kept;
            let mut names: Vec<String> = Vec::new();
            for server in left {
                // Two entries of one name are one notice.
                if !names.contains(&server.name) {
                    names.push(server.name);
                }
            }
            refused = refusal_notices(&names, by);
        } else {
            // The mode is off: a later turn with it on says it all again.
            self.externals.forget_refusals(pane);
        }
        let fresh = self.externals.refusal_is_new(pane, &refused);
        let notices = if fresh { refused.clone() } else { Vec::new() };
        if active.is_empty() {
            // Nothing applies to this chat any more: the old servers stop.
            if let Some(old) = self.externals.retire(pane) {
                old.shutdown().await;
            }
            self.tell(pane, refused, notices, events).await;
            let _ = events.send(StreamEvent::ExternalTools(0, Vec::new())).await;
            return;
        }
        let (set, kept) = self.externals.set_for(pane, active, events).await;
        if kept {
            self.tell(pane, refused, notices, events).await;
        }
        **external = set.qualified().clone();
        // The app reserves them for the next turn and corrects this fill.
        let tokens = external_tools_tokens(&external.external());
        let names = external.servers();
        let _ = events.send(StreamEvent::ExternalTools(tokens, names)).await;
        let _ = self.slot.set(set);
    }

    /// Says `notices` to the chat and only then remembers that `refused` was
    /// told: a notice that did not get out is sent again at the next turn.
    async fn tell(
        &self,
        pane: PaneId,
        refused: Vec<String>,
        notices: Vec<String>,
        events: &mpsc::Sender<StreamEvent>,
    ) {
        for line in notices {
            if events.send(StreamEvent::Notice(line)).await.is_err() {
                return;
            }
        }
        self.externals.store_refused(pane, refused);
    }
}

/// The notice of each server that local-only mode did not start.
fn refusal_notices(names: &[String], by: &LocalOnlySource) -> Vec<String> {
    names
        .iter()
        .map(|name| crate::core::ai::config::mcp_refused_by(name, by))
        .collect()
}

/// `active` kept to the servers `names` allow, and one notice line for each
/// name that is out for a reason the user can fix: not configured, disabled,
/// not enabled for the folder, or refused by local-only mode. A server the
/// loadout leaves out gets no line. Pure: the rule is
/// [`effective`](crate::core::ai::loadout::effective), the same one the view
/// reads.
fn narrowed(
    list: &[McpServer],
    active: Vec<McpServer>,
    names: &[String],
    local_only: Option<&LocalOnlySource>,
) -> (Vec<McpServer>, Vec<String>) {
    let refs: Vec<&McpServer> = active.iter().collect();
    let facts = server_facts(list, &refs);
    let menu = Menu {
        families: FamilySet::EMPTY,
        local_only: local_only.is_some(),
        servers: &facts,
    };
    let loadout = crate::core::ai::loadout::Loadout {
        connectors: Some(names.to_vec()),
        ..Default::default()
    };
    let set = effective(&menu, Some(&loadout));
    let kept = active
        .into_iter()
        .filter(|s| set.connectors.contains(&s.name))
        .collect();
    let lines = set
        .rows
        .iter()
        .filter_map(|(item, out)| match (item, out) {
            (Item::Connector(n), Out::Missing) => Some(mcp_not_configured(n)),
            (Item::Connector(n), Out::Disabled) => Some(mcp_disabled(n)),
            (Item::Connector(n), Out::Rules) => Some(mcp_not_for_folder(n)),
            (Item::Connector(n), Out::LocalOnly) => {
                local_only.map(|by| crate::core::ai::config::mcp_refused_by(n, by))
            }
            _ => None,
        })
        .collect();
    (kept, lines)
}
