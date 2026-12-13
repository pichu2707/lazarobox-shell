//! Turning local only on with work in flight (local-only-mode, Turning it on
//! stops cloud work in flight [S4]).

use super::*;
use crate::core::ai::config::{
    LocalOnlySource, LocalRule, ProjectEntry, RepoPolicy, local_rule, project_source,
};
use crate::core::ai::{
    chat::engine::{Availability, global_rule, refused_by_local_only},
    sanitize::clean,
};

impl App {
    /// The local-only rule of chat `id`: the global switch, else the
    /// `[[ai.projects]]` entry that covers its folder, or the main repository
    /// of the linked worktree it lies in. A chat with no folder yet has no
    /// project (it cannot send anyway).
    pub(super) fn chat_rule(&self, id: PaneId) -> LocalRule {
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
            && self.ai.projects().iter().any(ProjectEntry::local_only);
        let project = if unresolved {
            Some(LocalOnlySource::Unresolved)
        } else {
            folder.and_then(|folder| {
                project_source(self.ai.projects(), folder)
                    .or_else(|| {
                        // A task's worktree is a sibling of its repository: it
                        // takes the rule of the main repository.
                        let repos = self.main_repos.get(folder)?;
                        repos
                            .iter()
                            .find_map(|repo| project_source(self.ai.projects(), repo))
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
        };
        local_rule(
            self.ai.local_only().then(|| self.ai.local_only_source()),
            project,
        )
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
                match roster.get(Task::Orchestrate) {
                    _ if turn_refused => {
                        cancelled.push((id, engine.to_owned(), compaction.is_some()));
                    }
                    Availability::LocalOnly { engine, .. } => {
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
