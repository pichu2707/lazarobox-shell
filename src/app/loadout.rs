//! A task chat's loadout at each turn (agent-loadouts P2): the families a
//! turn offers are the menu narrowed by the loadout, computed again every
//! turn from the current menu and config.

use super::*;
use crate::core::ai::{
    chat::ChatState,
    loadout::{
        Item, Loadout, LoadoutRef, Menu, Out, Saved, ServerFact, effective, server_facts,
        view::{chip, context_row, table},
    },
    tools::registry::{Family, FamilySet},
};
use crate::core::tasks::{
    TaskId,
    launch::{Choice, Kit, fingerprint},
    store::Store,
};

/// Why a grant command does not apply: the loadout of the chat leaves it out.
pub(super) const R_LOADOUT: &str = "this chat's loadout leaves it out";

/// What the user's servers are for each folder, kept while one draw asks it
/// for every tile, so the servers are resolved once per folder and not once
/// per tile.
#[derive(Default)]
pub(super) struct McpCache(HashMap<Option<PathBuf>, Vec<ServerFact>>);

// How many times a draw asked for the user's servers (tests only).
#[cfg(test)]
thread_local! {
    pub(super) static MCP_ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl McpCache {
    pub(super) fn get(
        &mut self,
        origin: Option<&Path>,
        compute: impl FnOnce() -> Vec<ServerFact>,
    ) -> &[ServerFact] {
        let key = origin.map(Path::to_path_buf);
        self.0.entry(key).or_insert_with(compute)
    }
}

impl App {
    /// The named loadout `name` of the user config: `[[ai.agent_kits]]` is
    /// the only place one is defined.
    pub(super) fn kit(&self, name: &str) -> Option<Loadout> {
        self.ai.kit(name).cloned()
    }

    /// The loadout chat `id` holds, resolved now. A named one that is not in
    /// the config any more is `Err(name)`.
    pub(super) fn chat_loadout(&self, id: PaneId) -> Result<Option<Loadout>, String> {
        let chat = self.panes.get(&id).and_then(PaneState::chat_state);
        match chat.and_then(ChatState::loadout) {
            None => Ok(None),
            Some(LoadoutRef::Inline(loadout)) => Ok(Some(loadout.clone())),
            Some(LoadoutRef::Named(name)) => self.kit(name).map(Some).ok_or_else(|| name.clone()),
        }
    }

    /// `set` as chat `id` may use it: narrowed by its loadout, or as it is.
    pub(super) fn narrow(&self, id: PaneId, set: FamilySet) -> FamilySet {
        self.narrow_with(id, set, self.chat_rule(id).required())
    }

    /// [`Self::narrow`] with the local-only rule given.
    fn narrow_with(&self, id: PaneId, set: FamilySet, local_only: bool) -> FamilySet {
        let loadout = match self.chat_loadout(id) {
            Ok(None) => return set,
            Ok(Some(loadout)) => loadout,
            // A named loadout that is gone offers nothing of the menu.
            Err(_) => Loadout {
                families: Some(FamilySet::EMPTY),
                ..Loadout::default()
            },
        };
        let menu = Menu {
            families: set,
            local_only,
            servers: &[],
        };
        effective(&menu, Some(&loadout)).families
    }

    /// Whether the loadout of chat `id` leaves `family` out. The loadout alone
    /// decides: the local-only rule is its own refusal.
    pub(super) fn loadout_leaves_out(&self, id: PaneId, family: Family) -> bool {
        let all = FamilySet::ALL.with(family);
        !self.narrow_with(id, all, false).contains(family)
    }

    /// Why the turn of chat `id` does not go: its named loadout is gone.
    pub(super) fn loadout_refusal(&self, id: PaneId) -> Option<String> {
        let name = self.chat_loadout(id).err()?;
        Some(format!(
            "loadout {name} is not in your config, so this turn was not sent; \
             start a new agent with another loadout or none"
        ))
    }

    /// The lines of chat `id`'s effective-set view.
    pub(super) fn loadout_view_lines(&self, id: PaneId) -> Vec<String> {
        let held = match self.chat_loadout(id) {
            Ok(held) => held,
            // Fail closed: a gone named loadout offers no tool and no server.
            Err(_) => Some(Loadout {
                families: Some(FamilySet::EMPTY),
                connectors: Some(Vec::new()),
                ..Loadout::default()
            }),
        };
        let facts = self.server_facts_at(self.chat_origin(id).as_deref());
        let mut lines = table(
            self.unnarrowed_families(id),
            self.chat_rule(id).required(),
            held.as_ref(),
            &facts,
        );
        // Off rows come first, and the context row is one of them when it is.
        let files = held.as_ref().map_or(0, |l| l.context.len());
        if files > 0 {
            let report = self.panes.get(&id).and_then(PaneState::chat_state);
            lines.insert(1, context_row(files, report.and_then(ChatState::context)));
        }
        lines
    }

    /// The chip of chat `id`'s tile: what its next turn is offered.
    pub(super) fn loadout_chip(&self, id: PaneId, mcp: &mut McpCache) -> Option<String> {
        match self.chat_loadout(id) {
            Ok(held) => {
                let origin = self.chat_origin(id);
                let facts = mcp.get(origin.as_deref(), || {
                    self.server_facts_at(origin.as_deref())
                });
                let servers = self.start_servers(id, facts, held.as_ref()).len();
                let chip = chip(self.offered_families(id), held.as_ref(), servers)?;
                let given = (self.panes.get(&id).and_then(PaneState::chat_state))
                    .and_then(ChatState::context)
                    .map_or(0, |r| if r.draft || r.overflow { 0 } else { r.given });
                Some(match given {
                    0 => chip,
                    n => format!("{chip} ctx {n}"),
                })
            }
            Err(_) => Some("loadout missing".to_owned()),
        }
    }

    /// The folder chat `id` was opened in.
    pub(super) fn chat_origin(&self, id: PaneId) -> Option<PathBuf> {
        let chat = self.panes.get(&id).and_then(PaneState::chat_state);
        chat.and_then(ChatState::origin_cwd).map(Path::to_path_buf)
    }

    /// What the user's servers are for a chat opened in `origin`: each name
    /// with whether it is enabled, active for the folder, and local. The
    /// folder is resolved by the runtime's own `active_servers` (git root,
    /// real paths), so what is shown is what a chat starts; the lookups are
    /// a few `stat`s, made once per folder per draw through [`McpCache`].
    pub(super) fn server_facts_at(&self, origin: Option<&Path>) -> Vec<ServerFact> {
        #[cfg(test)]
        MCP_ASKED.with(|n| n.set(n.get() + 1));
        let list = self.ai.mcp_servers();
        let active = (self.active_servers)(list, origin);
        server_facts(list, &active.iter().collect::<Vec<_>>())
    }

    /// The servers the next turn of a chat holding `loadout` starts: the
    /// same rule `Start::run` applies, from the same facts.
    fn start_servers(
        &self,
        id: PaneId,
        facts: &[ServerFact],
        loadout: Option<&Loadout>,
    ) -> Vec<String> {
        let menu = Menu {
            families: FamilySet::EMPTY,
            local_only: self.chat_rule(id).required(),
            servers: facts,
        };
        effective(&menu, loadout).connectors
    }

    /// The connector names chat `id`'s next turn may start, `None` when its
    /// loadout narrows none. A named loadout that is gone allows none.
    pub(super) fn chat_connectors(&self, id: PaneId) -> Option<Vec<String>> {
        match self.chat_loadout(id) {
            Ok(held) => held.and_then(|l| l.connectors),
            Err(_) => Some(Vec::new()),
        }
    }

    /// The launch line that says which connectors of the loadout will not
    /// start in `origin`, and why. Names and reasons only: no task text.
    pub(super) fn connectors_notice(
        &self,
        id: TaskId,
        loadout: Option<&LoadoutRef>,
        origin: &Path,
    ) -> Option<String> {
        let held = match loadout? {
            LoadoutRef::Inline(l) => l.clone(),
            LoadoutRef::Named(name) => self.kit(name)?,
        };
        held.connectors.as_ref()?;
        let facts = self.server_facts_at(Some(origin));
        let menu = Menu {
            families: FamilySet::EMPTY,
            local_only: self.ai.local_only(),
            servers: &facts,
        };
        let why = |out: Out| match out {
            Out::Missing => Some("not configured"),
            Out::Disabled => Some("disabled"),
            Out::Rules => Some("not enabled for this folder"),
            Out::LocalOnly => Some("local only is on"),
            Out::Menu | Out::Loadout => None,
        };
        let out: Vec<String> = effective(&menu, Some(&held))
            .rows
            .iter()
            .filter_map(|(item, out)| match item {
                Item::Connector(name) => why(*out).map(|why| format!("{name} ({why})")),
                Item::Family(_) => None,
            })
            .collect();
        (!out.is_empty()).then(|| {
            format!(
                "tasks: #{}: these connectors will not start: {}",
                id.0,
                out.join(", ")
            )
        })
    }

    /// Says why a request of chat `id` to its engine does not go (a named
    /// loadout that is gone) as a notice, and tells the caller to stop.
    pub(super) fn loadout_blocks(&mut self, id: PaneId) -> bool {
        let line = self.loadout_refusal(id);
        let blocked = line.is_some();
        if line.is_some() {
            self.notice = line;
            self.dirty = true;
        }
        blocked
    }

    /// The loadout a chat launched for task `id` takes: the task's saved one.
    /// A task whose loadout cannot be read, or names one that is not in the
    /// config, gets a refusal line and no agent.
    pub(super) fn launch_loadout(
        &self,
        store: &Store,
        id: TaskId,
        choice: Choice,
    ) -> Result<Option<LoadoutRef>, String> {
        match choice.kit {
            Kit::NoneChosen => return Ok(None),
            // A kit picked in the picker: the one shown, or nothing.
            Kit::Named(n) => {
                let Some(kit) = self.ai.agent_kits().iter().find(|k| k.name == n.as_str()) else {
                    return Err(format!(
                        "tasks: #{}: the loadout picked is not in your config any more; reopen the picker",
                        id.0
                    ));
                };
                return Ok(Some(LoadoutRef::Named(kit.name.clone())));
            }
            Kit::Default | Kit::Saved => {}
        }
        let saved = store.tasks.iter().find(|t| t.id == id);
        // What the picker showed is what the launch takes: a loadout that
        // appeared, changed or went since is for the user to see again.
        if fingerprint(saved) != choice.seen {
            return Err(format!("tasks: task #{} changed; reopen the picker", id.0));
        }
        match saved.and_then(|t| t.loadout.as_ref()) {
            None => Ok(None),
            Some(Saved::Unreadable(_)) => Err(format!(
                "tasks: #{}'s loadout cannot be read; fix it in .lzr/tasks.json, no agent opened",
                id.0
            )),
            Some(Saved::Ref(LoadoutRef::Named(name))) => match self.kit(name) {
                None => Err(format!(
                    "tasks: #{} names loadout {name}, which is not in your config; add it to \
                     [[ai.agent_kits]] or pick p: none or another with a; no agent opened",
                    id.0
                )),
                Some(_) => Ok(Some(LoadoutRef::Named(name.clone()))),
            },
            Some(Saved::Ref(LoadoutRef::Inline(l))) => Ok(Some(LoadoutRef::Inline(l.clone()))),
        }
    }
}
