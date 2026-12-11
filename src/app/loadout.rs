//! A task chat's loadout at each turn (agent-loadouts P2): the families a
//! turn offers are the menu narrowed by the loadout, computed again every
//! turn from the current menu and config.

use super::*;
use crate::core::ai::{
    chat::ChatState,
    loadout::{
        Loadout, LoadoutRef, Menu, Saved, effective,
        view::{chip, table},
    },
    tools::{
        registry::{Family, FamilySet},
        servers::resolve,
    },
};
use crate::core::tasks::{
    TaskId,
    launch::{Choice, Kit, fingerprint},
    store::Store,
};

/// Why a grant command does not apply: the loadout of the chat leaves it out.
pub(super) const R_LOADOUT: &str = "this chat's loadout leaves it out";

/// The answer of "is a user MCP server active" for each folder, kept while
/// one draw asks it for every tile, so the servers are resolved once per
/// folder and not once per tile.
#[derive(Default)]
pub(super) struct McpCache(HashMap<Option<PathBuf>, bool>);

// How many times a draw asked for the user's servers (tests only).
#[cfg(test)]
thread_local! {
    pub(super) static MCP_ASKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl McpCache {
    pub(super) fn get(&mut self, origin: Option<&Path>, compute: impl FnOnce() -> bool) -> bool {
        let key = origin.map(Path::to_path_buf);
        *self.0.entry(key).or_insert_with(compute)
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
        self.narrow_with(id, set, self.ai.local_only())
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
            Err(_) => Some(Loadout {
                families: Some(FamilySet::EMPTY),
                ..Loadout::default()
            }),
        };
        table(
            self.unnarrowed_families(id),
            self.ai.local_only(),
            held.as_ref(),
        )
    }

    /// The chip of chat `id`'s tile: what its next turn is offered.
    pub(super) fn loadout_chip(&self, id: PaneId, mcp: &mut McpCache) -> String {
        match self.chat_loadout(id) {
            Ok(held) => {
                let origin = (self.panes.get(&id).and_then(PaneState::chat_state))
                    .and_then(ChatState::origin_cwd);
                let active = mcp.get(origin, || self.user_mcp_active(origin));
                chip(self.offered_families(id), held.as_ref(), active)
            }
            Err(_) => "loadout missing".to_owned(),
        }
    }

    /// Whether a server of the user's `[[ai.mcp.servers]]` is active for chat
    /// `id`: enabled for its folder and, in local-only mode, declared local.
    /// The folder is the chat's own; a project entry matches only that exact
    /// path.
    fn user_mcp_active(&self, origin: Option<&Path>) -> bool {
        #[cfg(test)]
        MCP_ASKED.with(|n| n.set(n.get() + 1));
        let active = resolve(self.ai.mcp_servers(), origin);
        active
            .iter()
            .any(|server| !self.ai.local_only() || server.local)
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
                return connectors_refusal(id, Some(&kit.name), &kit.loadout)
                    .map_or_else(|| Ok(Some(LoadoutRef::Named(kit.name.clone()))), Err);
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
                Some(kit) => match connectors_refusal(id, Some(name), &kit) {
                    Some(line) => Err(line),
                    None => Ok(Some(LoadoutRef::Named(name.clone()))),
                },
            },
            Some(Saved::Ref(LoadoutRef::Inline(l))) => match connectors_refusal(id, None, l) {
                Some(line) => Err(line),
                None => Ok(Some(LoadoutRef::Inline(l.clone()))),
            },
        }
    }
}

/// Why `loadout` of task `id` cannot launch yet: no connector filter exists
/// (P3), so a loadout that names connectors would start every server.
fn connectors_refusal(id: TaskId, name: Option<&str>, loadout: &Loadout) -> Option<String> {
    loadout.connectors.as_ref()?;
    let whose = name.map_or_else(|| "loadout".to_owned(), |n| format!("loadout {n}"));
    Some(format!(
        "tasks: #{}'s {whose} names connectors, which are not applied yet; no agent opened",
        id.0
    ))
}
