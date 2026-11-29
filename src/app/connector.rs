//! Connectors in the app: the install and login of a catalog entry run as
//! visible text in a new shell tab, and the probe's reports are kept for the
//! session (mcp-connect). The `y` that asks for either is the menu's; this
//! file only acts on the command it emits.

use std::time::{Duration, Instant};

use super::{App, Effect, NewPane, Outcome};
use crate::core::{
    ai::{
        mcp_catalog::{checks::Probed, link::Step},
        sanitize::is_format,
    },
    layout::PaneId,
};

/// How long a line waits for its shell's first output before it is typed
/// anyway. The runtime's one-second tick checks it, so it is typed between 2
/// and 3 seconds after the tab opens.
const FALLBACK: Duration = Duration::from_secs(2);

/// A catalog line waiting to be typed into the shell of `pane`.
pub(super) struct Typing {
    pane: PaneId,
    /// The line and Enter.
    bytes: Vec<u8>,
    due: Instant,
}

impl App {
    /// Opens a shell tab and types `line` into it, Enter included, when the
    /// shell first speaks (or after [`FALLBACK`]): after the user's `y` the
    /// command runs on its own (D19). The menu closes as it does for an
    /// update, so the tab is in view; unsaved menu changes are discarded.
    ///
    /// This TRUSTS ITS CALLER: it does not ask. The only caller must emit
    /// `MenuCommand::Connector` after the user's `y` on a prompt that showed
    /// this full line (S4); a path that skips the `y` runs a command unasked.
    pub(super) fn start_connector(&mut self, line: String) -> Vec<Effect> {
        // A catalog line is one plain line of static text; anything else would
        // run more than the prompt showed.
        if line.is_empty() || line.chars().any(|c| c.is_control() || is_format(c)) {
            self.notice = Some("connector command refused".to_owned());
            self.dirty = true;
            return Vec::new();
        }
        let mut effects = self.new_tab_with(NewPane::Connector);
        self.typing.push(Typing {
            pane: self.tab().focus,
            bytes: format!("{line}\r").into_bytes(),
            due: (self.clock)() + FALLBACK,
        });
        effects.extend(self.close_menu(Outcome::Reverted));
        effects
    }

    /// The shell of `pane` spoke: its line is typed, once.
    pub(super) fn type_connector(&mut self, pane: PaneId) -> Vec<Effect> {
        let (ready, rest) = std::mem::take(&mut self.typing)
            .into_iter()
            .partition::<Vec<_>, _>(|t| t.pane == pane);
        self.typing = rest;
        ready
            .into_iter()
            .map(|t| Effect::WritePty(t.pane, t.bytes))
            .collect()
    }

    /// The lines whose shell stayed silent for [`FALLBACK`] are typed now; a
    /// pane that is gone types nothing.
    pub(super) fn type_due_connectors(&mut self, now: Instant) -> Vec<Effect> {
        let waiting = std::mem::take(&mut self.typing);
        let mut effects = Vec::new();
        for t in waiting {
            if !self.panes.contains_key(&t.pane) {
                continue;
            }
            if t.due <= now {
                effects.push(Effect::WritePty(t.pane, t.bytes));
            } else {
                self.typing.push(t);
            }
        }
        effects
    }

    /// Whether a line waits: the runtime ticks.
    pub(super) fn typing_waiting(&self) -> bool {
        self.typing.iter().any(|t| self.panes.contains_key(&t.pane))
    }

    /// Asks for a probe, numbered so that the report of an older one (a late
    /// `Stopped`) cannot overwrite a newer report.
    pub(super) fn start_mcp_probe(
        &mut self,
        server: Box<crate::core::ai::config::McpServer>,
    ) -> Vec<Effect> {
        self.mcp_probe_seq += 1;
        if self.refuses_mcp_server(&server) {
            // Nothing starts: the report says why, and the menu stops waiting.
            let report = Probed {
                server: server.name.clone(),
                verdict: crate::core::ai::mcp_catalog::checks::Verdict::Failed,
                lines: vec![crate::core::ai::config::mcp_refused_local_only(
                    &server.name,
                )],
                problems: Vec::new(),
            };
            // Only the menu shows it: it is not a probe's report to keep.
            if let Some(menu) = self.menu.as_mut() {
                menu.probe_reply(report);
            }
            self.dirty = true;
            return Vec::new();
        }
        vec![Effect::McpProbe(self.mcp_probe_seq, server)]
    }

    /// Local-only mode is on and `server` does not say `local = true`: it must
    /// not be spawned, by a probe or a link any more than by a chat.
    pub(super) fn refuses_mcp_server(&self, server: &crate::core::ai::config::McpServer) -> bool {
        self.ai.local_only() && !server.local
    }

    /// Asks for the Google link session, unless local-only mode refuses the
    /// server: then the menu is told the session ended, with the notice.
    pub(super) fn start_google_link(
        &mut self,
        server: Box<crate::core::ai::config::McpServer>,
        ask: crate::core::ai::mcp_catalog::link::Ask,
    ) -> Vec<Effect> {
        if self.refuses_mcp_server(&server) {
            let notice = crate::core::ai::config::mcp_refused_local_only(&server.name);
            return self.on_mcp_link(Step::Ended(Err(notice)));
        }
        vec![Effect::LinkGoogle { server, ask }]
    }

    /// Probe `id` ended: its report is kept for the session, unless it is
    /// not the last one asked for.
    pub(super) fn on_mcp_probe(&mut self, id: u64, report: Probed) -> Vec<Effect> {
        if id != self.mcp_probe_seq {
            return Vec::new();
        }
        if let Some(menu) = self.menu.as_mut() {
            menu.probe_reply(report.clone());
        }
        self.mcp_probes.insert(report.server.clone(), report);
        self.dirty = true;
        Vec::new()
    }

    /// The link session of `google` moved on: the menu opens (or copies) the
    /// link it says, or shows how the session ended. With the menu closed
    /// nobody sees the link (the menu is closed, or was reopened), so the session is stopped, and its end is a notice.
    pub(super) fn on_mcp_link(&mut self, step: Step) -> Vec<Effect> {
        self.dirty = true;
        let shown = self.menu.as_ref().is_some_and(|m| m.link_running());
        match (self.menu.as_mut().filter(|_| shown), step) {
            (Some(menu), step) => {
                let command = menu.link_step(step);
                self.on_menu_command(command)
            }
            (None, Step::Waiting(_)) => vec![Effect::CancelMcpProbe],
            (None, Step::Ended(result)) => {
                self.notice = Some(result.unwrap_or_else(|notice| notice));
                Vec::new()
            }
        }
    }

    /// The last probe report of the server `name` this session.
    pub fn mcp_probe(&self, name: &str) -> Option<&Probed> {
        self.mcp_probes.get(name)
    }
}
