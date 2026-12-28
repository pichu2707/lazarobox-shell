//! Turning local only on with work in flight (local-only-mode, Turning it on
//! stops cloud work in flight [S4]).

use super::*;
use crate::core::ai::config::{
    LocalOnlySource, LocalRule, ProjectEntry, RepoPolicy, local_rule, project_source,
};
use crate::core::ai::memory::port::MemCmd;
use crate::core::ai::{
    chat::engine::{Availability, global_rule, refused_by_local_only},
    menu::ProjectFacts,
    sanitize::clean,
};

/// What of engram was seen to belong to a local-only chat, until the settings
/// change.
#[derive(Default)]
pub(super) struct EngramHold {
    sessions: std::collections::HashSet<String>,
    projects: std::collections::HashSet<String>,
    /// Projects whose chat holds an approved summary.
    approved: std::collections::HashSet<String>,
}

const SUMMARY_HELD: &str = "Local-only mode: the approved summary is not sent to engram";

/// Why nothing went to engram.
pub(super) const ENGRAM_CLOSED: &str = "Local-only mode: nothing is sent to engram";

impl App {
    /// The local-only rule of chat `id`: the global switch, else the
    /// `[[ai.projects]]` entry that covers its folder, or the main repository
    /// of the linked worktree it lies in. A chat with no folder yet has no
    /// project (it cannot send anyway).
    pub(super) fn chat_rule(&self, id: PaneId) -> LocalRule {
        self.chat_rule_in(id, self.ai.projects())
    }

    /// Whether local-only mode keeps chat `id` from sending anything to
    /// engram, which may sync it out; said once in the chat.
    pub(super) fn engram_closed(&mut self, id: PaneId) -> bool {
        if !self.chat_rule(id).required() {
            return false;
        }
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.say_once(ENGRAM_CLOSED.to_owned());
            self.dirty = true;
        }
        true
    }

    /// Remembers what of engram belongs to a local-only chat, while its chat
    /// and session are still there, and takes from it what engram said.
    pub(super) fn note_engram_closed(&mut self) {
        let ids: Vec<PaneId> = self.panes.keys().copied().collect();
        for id in ids {
            let run = self.run_rule(id).required();
            let here = self.chat_rule(id).required();
            let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
                continue;
            };
            let project = chat.project().map(str::to_owned);
            if let (Some(_), Some(project)) = (chat.approved_summary(), &project) {
                self.engram_hold.approved.insert(project.clone());
            }
            if let Some(session) = chat.session().filter(|_| run) {
                self.engram_hold.sessions.insert(session.id.clone());
            }
            if let Some(project) = project.filter(|_| here) {
                self.engram_hold.projects.insert(project);
            }
            if run || here {
                chat.drop_engram_block();
            }
        }
    }

    /// Whether local-only mode keeps `cmd` from engram. A pane answers with
    /// the rule of its run, which may be stricter than its folder's.
    fn engram_held(&self, cmd: &MemCmd) -> bool {
        if matches!(
            cmd,
            MemCmd::StartServer | MemCmd::EnableForRun | MemCmd::Closed(_) | MemCmd::Quit
        ) {
            return false;
        }
        if self.ai.local_only() || cmd.pane().is_some_and(|id| self.run_rule(id).required()) {
            return true;
        }
        let hold = &self.engram_hold;
        match cmd {
            MemCmd::Context { project, .. } | MemCmd::Mirror { project, .. } => {
                hold.projects.contains(project)
            }
            MemCmd::Save {
                session, project, ..
            } => {
                hold.projects.contains(project)
                    || session.as_ref().is_some_and(|s| hold.sessions.contains(s))
            }
            MemCmd::End {
                session, project, ..
            } => hold.projects.contains(project) || hold.sessions.contains(session),
            MemCmd::Delete { notes, .. } => notes
                .iter()
                .any(|(project, ..)| hold.projects.contains(project)),
            _ => false,
        }
    }

    /// The one gate of local-only mode towards engram: every command the app
    /// hands out passes here, so no caller has to remember it.
    pub(super) fn seal_engram(&mut self, effects: &mut [Effect]) {
        for effect in effects {
            let Effect::Memory(cmd) = effect else {
                continue;
            };
            if !self.engram_held(cmd) {
                continue;
            }
            match cmd {
                MemCmd::Save { pane, .. } => {
                    let pane = *pane;
                    if let Some(chat) = self.panes.get_mut(&pane).and_then(PaneState::chat_mut) {
                        chat.say_once(ENGRAM_CLOSED.to_owned());
                    }
                }
                MemCmd::End { project, cwd, .. }
                    if cwd.is_some() || self.engram_hold.approved.contains(project) =>
                {
                    self.notice = Some(SUMMARY_HELD.to_owned());
                }
                _ => {}
            }
            let held = std::mem::replace(cmd, MemCmd::Quit);
            *cmd = MemCmd::Closed(Box::new(held));
            self.dirty = true;
        }
    }

    /// `chat_rule` judged against `entries` instead of the saved ones (the
    /// menu's draft, to see what a save would change).
    pub(super) fn chat_rule_in(&self, id: PaneId, entries: &[ProjectEntry]) -> LocalRule {
        local_rule(
            self.ai.local_only().then(|| self.ai.local_only_source()),
            self.chat_project(id, entries),
        )
    }

    /// The project source of chat `id`: an entry of `entries`, else the
    /// repository file. Never the global switch.
    fn chat_project(&self, id: PaneId, entries: &[ProjectEntry]) -> Option<LocalOnlySource> {
        let folder = self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .and_then(ChatState::origin_cwd);
        let unresolved = self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .is_some_and(ChatState::unresolved)
            && entries.iter().any(ProjectEntry::local_only);
        if unresolved {
            return Some(LocalOnlySource::Unresolved);
        }
        folder.and_then(|folder| {
            project_source(entries, folder)
                .or_else(|| {
                    // A task's worktree is a sibling of its repository: it
                    // takes the rule of the main repository.
                    let repos = self.main_repos.get(folder)?;
                    repos.iter().find_map(|repo| project_source(entries, repo))
                })
                // The repository file comes last, and only tightens.
                .or_else(|| {
                    self.repo_policies
                        .get(&id)
                        .map(|policy| LocalOnlySource::RepoFile {
                            path: clean(&policy.path().to_string_lossy()),
                        })
                })
        })
    }

    /// The git project of the focused chat for the menu's `This project` row:
    /// its root, and what keeps the chat local besides an entry for exactly
    /// that root. `None` for a shell pane or a chat with no project.
    pub(super) fn project_facts(&self) -> Option<ProjectFacts> {
        let id = self.tab().focus;
        let folder = self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)?
            .origin_cwd()?;
        let root = self.project_roots.get(folder)?;
        let others: Vec<ProjectEntry> = self
            .ai
            .projects()
            .iter()
            .filter(|entry| !entry.names(root))
            .cloned()
            .collect();
        Some(ProjectFacts {
            root: root.clone(),
            other: self.chat_project(id, &others),
        })
    }

    /// Why a menu save cannot go now: it would make a chat local that is busy
    /// (design D8). A chat's rule must not move under a running turn, and the
    /// tool host's late refusals read only the global switch. A save that only
    /// loosens is never refused.
    pub(super) fn project_save_refused(&self) -> Option<String> {
        self.project_draft_refused(&self.menu.as_ref()?.ai_draft())
    }

    /// `project_save_refused` for the draft `draft`.
    pub(super) fn project_draft_refused(&self, draft: &AiConfig) -> Option<String> {
        let reason = self.panes.iter().find_map(|(&id, pane)| {
            pane.chat_state()?;
            let tightens = !self.chat_rule(id).required()
                && self.chat_rule_in(id, draft.projects()).required();
            tightens.then(|| self.folder_busy(id)).flatten()
        })?;
        Some(format!(
            "not saved: a chat in this project is busy ({reason}); try again when it is idle"
        ))
    }

    /// The rule the run of chat `id` is judged by: its rule at start or the
    /// chat's current one, whichever requires local. Without a run, the
    /// chat's own rule.
    pub(super) fn run_rule(&self, id: PaneId) -> LocalRule {
        let now = self.chat_rule(id);
        let live = self
            .panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .is_some_and(|chat| chat.orch_run().is_some());
        match self.run_rules.get(&id) {
            Some(start) if live => now.or(start),
            _ => now,
        }
    }

    /// The chat's folder is about to change from a folder whose rule was
    /// `before`: the run keeps the stricter rule, and a run that was not local
    /// and now is hands its workers the roster of the new rule, so the ones on
    /// a refused engine stop (design D6).
    pub(super) fn tighten_run(&mut self, id: PaneId, before: &LocalRule) -> Option<Effect> {
        let chat = self.panes.get(&id).and_then(PaneState::chat_state)?;
        chat.orch_run()?;
        let config = chat
            .orch_overrides()
            .map_or_else(|| self.ai.clone(), |over| over.apply(&self.ai));
        let start = self.run_rules.get(&id).unwrap_or(before).clone();
        let rule = self.chat_rule(id).or(&start);
        self.run_rules.insert(id, rule.clone());
        if start.required() || !rule.required() {
            return None;
        }
        Some(Effect::OrchLocalOnly {
            pane: id,
            roster: self.roster(&config, &rule),
            policy: Box::new((rule, self.engines.clone())),
            project: true,
        })
    }

    /// The rule of every open chat, to compare with it after a menu save.
    pub(super) fn chat_rules(&self) -> Vec<(PaneId, LocalRule)> {
        let chats = self
            .panes
            .iter()
            .filter(|(_, pane)| pane.chat_state().is_some());
        chats.map(|(&id, _)| (id, self.chat_rule(id))).collect()
    }

    /// The menu saved entries: a chat that is local now and was not has its
    /// live run tightened as a move into a local project does (design D6).
    pub(super) fn retighten_runs(&mut self, before: Vec<(PaneId, LocalRule)>) -> Vec<Effect> {
        let mut effects = Vec::new();
        for (id, before) in before {
            // The global switch has its own sweep (`stop_cloud_work`).
            let by_project = !matches!(self.chat_rule(id).by(), None | Some(LocalOnlySource::User));
            if !before.required() && by_project {
                effects.extend(self.tighten_run(id, &before));
            }
        }
        effects
    }

    /// The chat's own folder was set: its rule takes what the latest probe of
    /// that folder found (a deleted or fixed file lifts it here, and only here).
    pub(super) fn commit_repo_policy(&mut self, id: PaneId, folder: &Path) {
        match self.probed_policies.get(folder).cloned().flatten() {
            Some(policy) => self.repo_policies.insert(id, policy),
            None => self.repo_policies.remove(&id),
        };
    }

    /// A repository file that fails closed says so in the transcript, once per
    /// folder set (project-engine-policy, A repository file can only tighten).
    pub(super) fn say_policy_problem(&mut self, id: PaneId) {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return;
        };
        let line = chat
            .origin_cwd()
            .and_then(|_| self.repo_policies.get(&id))
            .and_then(RepoPolicy::notice);
        if let Some(line) = line {
            chat.push_system_line(line);
            self.dirty = true;
        }
    }

    /// Whether chat `id`'s rule requires local engines, from any source: the
    /// chat wears the `LOCAL` badge.
    pub fn chat_local(&self, id: PaneId) -> bool {
        self.chat_rule(id).required()
    }

    /// Whether a project entry, and not the global switch, makes the focused
    /// chat local only: the status bar says so. A shell pane never.
    pub fn status_project_local_only(&self) -> bool {
        let focus = self.tab().focus;
        self.focused_is_chat() && !self.ai.local_only() && self.chat_rule(focus).required()
    }

    /// The menu saved local only as on: every chat turn, compaction run and
    /// worker on an engine that is now refused is stopped, with a notice in
    /// the transcript. Work on local engines is not touched, and turning the
    /// mode off restarts nothing (the caller only asks on the change to on).
    pub(super) fn stop_cloud_work(&mut self) -> Vec<Effect> {
        let refused = |engine: &str, model: Option<&str>| {
            refused_by_local_only(&self.ai, self.engines.as_ref(), engine, model)
        };
        let mut turns = Vec::new();
        let mut compactions = Vec::new();
        let mut cancelled = Vec::new();
        let mut swept = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(chat) = pane.chat_state() else {
                continue;
            };
            let (engine, model) = chat.in_flight_target();
            let turn_refused = chat.phase() != Phase::Idle && refused(engine, model);
            let compaction = chat.compaction_target();
            let compaction_refused = compaction.filter(|&(e, m)| refused(e, m));
            if chat.orch_run().is_some() || chat.orch_turn_in_flight() {
                // The run follows its coordinator: one on a refused engine
                // ends the run with its workers; a local one keeps it, and
                // only the workers on refused engines stop.
                let config = chat
                    .orch_overrides()
                    .map_or_else(|| self.ai.clone(), |over| over.apply(&self.ai));
                let roster = self.roster(&config, &self.run_rule(id));
                // A coordinator row on a refused engine before the switch
                // ends the run whole: `orchestrate` never takes it over.
                let mut was = config.clone();
                was.set_local_only(false);
                let start = self.run_rules.get(&id).cloned();
                let before = self.roster(&was, &start.unwrap_or_else(|| global_rule(&was)));
                let gone = match before.get(Task::Coordinator) {
                    Availability::Ready { engine, model }
                        if before.owns(Task::Coordinator) && refused(engine, model.as_deref()) =>
                    {
                        Some(engine.clone())
                    }
                    _ => None,
                };
                match (gone, roster.get(Task::Coordinator)) {
                    _ if turn_refused => {
                        cancelled.push((id, engine.to_owned(), compaction.is_some()));
                    }
                    (Some(engine), _) => {
                        cancelled.push((id, engine, compaction.is_some()));
                    }
                    (None, Availability::LocalOnly { engine, .. }) => {
                        cancelled.push((id, engine.clone(), compaction.is_some()));
                    }
                    _ => swept.push((id, roster)),
                }
                if let Some((engine, _)) = compaction_refused
                    && !cancelled.iter().any(|c| c.0 == id)
                {
                    compactions.push((id, engine.to_owned()));
                }
            } else if turn_refused {
                turns.push((id, engine.to_owned()));
            } else if let Some((engine, _)) = compaction_refused {
                compactions.push((id, engine.to_owned()));
            }
        }
        let mut effects = Vec::new();
        for (id, engine) in turns {
            effects.extend(self.cancel_turn_and_run(id, false).0);
            self.say_stopped(id, &engine);
        }
        for (id, engine, compacting) in cancelled {
            effects.extend(self.cancel_turn_and_run(id, false).0);
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                // The cancel aborts the pane's background task: no compaction
                // state is left standing.
                if compacting {
                    chat.stop_compaction();
                }
                chat.push_system_line(format!(
                    "run cancelled: its coordinator {engine} is off while local only is on"
                ));
                self.dirty = true;
            }
        }
        for (id, engine) in compactions {
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.stop_compaction();
            }
            effects.push(Effect::ChatCompactCancel(id));
            self.say_stopped(id, &engine);
        }
        // A run with a local coordinator takes the roster of the save, so what
        // it starts from now on (a worker, a judge) is refused on a cloud
        // engine; its workers on one are stopped by the run manager.
        for (pane, roster) in swept {
            effects.push(Effect::OrchLocalOnly {
                pane,
                roster,
                policy: Box::new((global_rule(&self.ai), self.engines.clone())),
                project: false,
            });
        }
        effects
    }

    fn say_stopped(&mut self, id: PaneId, engine: &str) {
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.push_system_line(format!("local only is on: the {engine} turn was stopped"));
            self.dirty = true;
        }
    }
}
