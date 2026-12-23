//! The terminal agents the user started by hand (issue #493): what the
//! readings of the panes found, and their tiles on the board. lazarobox only
//! sees them run: it writes nothing to them and changes no task for them.

use std::path::Path;

use super::*;
use crate::core::ai::sanitize;
use crate::core::tasks::detect::{Reading, Seen};

/// Why a key about a task does nothing on the tile of such an agent.
pub(super) const HAND_TASK: &str =
    "tasks: started by hand, so it has no task; Tab goes back to the list";
pub(super) const HAND_STOP: &str =
    "tasks: started by hand, not stopped from here; Enter opens its tab";
pub(super) const HAND_ASK: &str =
    "tasks: started by hand, its questions are unknown; Enter opens its tab";
/// A line is never typed to it: the agent may have exited, and the shell
/// would run the line.
pub(super) const HAND_TEXT: &str =
    "tasks: started by hand, it may have exited; Enter opens its tab to type";

/// A hand-started agent, as of the last reading of its pane.
#[derive(Clone)]
pub(in crate::app) struct HandAgent {
    pub(super) program: &'static str,
    group: i32,
    /// When it was first seen.
    since: Instant,
    /// The name of the folder it works in, clean for the screen.
    folder: String,
    /// Seen twice in a row: only then it has a tile.
    confirmed: bool,
}

fn folder_of(cwd: Option<&Path>) -> String {
    let name = cwd.and_then(Path::file_name).unwrap_or_default();
    let name = sanitize::clean(&name.to_string_lossy());
    name.replace(|c: char| c.is_control(), " ")
}

impl App {
    /// The agent of the tile of `pane`: seen twice, in a shell that lives and
    /// was not spawned for an agent of a task.
    pub(in crate::app) fn hand_agent(&self, pane: PaneId) -> Option<&HandAgent> {
        let agent = self.hand_agents.get(&pane).filter(|a| a.confirmed)?;
        let pty = self.panes.get(&pane).and_then(PaneState::pty)?;
        (pty.agent.is_none() && pty.ended.is_none()).then_some(agent)
    }

    /// A reading of the panes: an agent gets a tile with the second one of
    /// the same process group, and loses it to another program.
    pub(in crate::app) fn on_agents_seen(&mut self, found: Vec<(PaneId, Reading)>) -> Vec<Effect> {
        let now = self.now();
        let picked = self.tasks.as_ref().filter(|b| b.tiles_focus);
        let picked = picked.and_then(|b| b.tile).map(AgentKey::pane);
        let was_hand = picked.is_some_and(|pane| self.hand_agent(pane).is_some());
        let shown = |app: &App| app.hand_agents.values().any(|a| a.confirmed);
        let before = shown(self);
        for (pane, reading) in found {
            match reading {
                // What was known holds; a first sight is not confirmed by it.
                Reading::Unreadable => {
                    if self.hand_agents.get(&pane).is_some_and(|a| !a.confirmed) {
                        self.hand_agents.remove(&pane);
                    }
                }
                Reading::Other => {
                    self.hand_agents.remove(&pane);
                }
                Reading::Agent(Seen {
                    program,
                    group,
                    cwd,
                }) => {
                    let same = |a: &&HandAgent| (a.group, a.program) == (group, program);
                    let known = self.hand_agents.get(&pane).filter(same);
                    let agent = HandAgent {
                        program,
                        group,
                        since: known.map_or(now, |a| a.since),
                        folder: folder_of(cwd.as_deref()),
                        confirmed: known.is_some(),
                    };
                    self.hand_agents.insert(pane, agent);
                }
            }
        }
        let panes = &self.panes;
        self.hand_agents.retain(|pane, _| panes.contains_key(pane));
        // With no tile left the arrows go back to the tasks. With others, the
        // pick stays on the one that went: no key then acts on another.
        let emptied = was_hand && self.board_tiles().is_empty();
        let after = shown(self);
        if let Some(board) = self.tasks.as_mut() {
            board.tiles_focus &= !emptied;
            // Its time moves each second.
            self.dirty |= before || after;
        }
        Vec::new()
    }

    /// One tile per hand-started agent.
    pub(super) fn hand_tiles(&self) -> Vec<Tile> {
        let now = self.now();
        let panes = self.hand_agents.keys();
        let tile = |pane: &PaneId| {
            let agent = self.hand_agent(*pane)?;
            let elapsed = now.saturating_duration_since(agent.since);
            let tab = self.tab_index(*pane);
            Some(tiles::hand_tile(agent.program, *pane, tab, elapsed))
        };
        panes.filter_map(tile).collect()
    }

    /// What the hand-started agent of `pane` is called.
    pub(super) fn hand_name(&self, pane: PaneId) -> Option<tiles::Name> {
        let agent = self.hand_agent(pane)?;
        let tab = self.tab_index(pane);
        Some(tiles::hand_name(agent.program, pane, tab, &agent.folder))
    }

    /// Whether `key` is of a hand-started agent: nothing is typed to it.
    pub fn is_hand(&self, key: AgentKey) -> bool {
        matches!(key, AgentKey::Chat(pane) if self.hand_agent(pane).is_some())
    }
}
