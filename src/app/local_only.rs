//! Turning local only on with work in flight (local-only-mode, Turning it on
//! stops cloud work in flight [S4]).

use super::*;
use crate::core::ai::chat::engine::refused_by_local_only;

impl App {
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
        let mut runs = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(chat) = pane.chat_state() else {
                continue;
            };
            let (engine, model) = chat.in_flight_target();
            if chat.phase() != Phase::Idle && refused(engine, model) {
                turns.push((id, engine.to_owned()));
            } else if let Some((engine, model)) = chat.compaction_target()
                && refused(engine, model)
            {
                compactions.push((id, engine.to_owned()));
            }
            if chat.orch_run().is_some() || chat.orch_turn_in_flight() {
                runs.push(id);
            }
        }
        let mut effects = Vec::new();
        for (id, engine) in turns {
            effects.extend(self.stop_turn(id));
            self.say_stopped(id, &engine);
        }
        for (id, engine) in compactions {
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.stop_compaction();
            }
            effects.push(Effect::ChatCompactCancel(id));
            self.say_stopped(id, &engine);
        }
        // Every live run takes the roster of the save, so what it starts from
        // now on (a worker, a retry, a judge) is refused on a cloud engine; its
        // running and queued workers on one are stopped by the run manager.
        for id in runs {
            let config = self
                .panes
                .get(&id)
                .and_then(PaneState::chat_state)
                .and_then(ChatState::orch_overrides)
                .map_or_else(|| self.ai.clone(), |over| over.apply(&self.ai));
            effects.push(Effect::OrchLocalOnly {
                pane: id,
                roster: self.roster(&config),
                policy: Box::new((self.ai.clone(), self.engines.clone())),
            });
        }
        effects
    }

    /// Stops the stream (or the summary) of chat `id` and nothing else: a
    /// parked send stays, no issue draft opens, and the orchestrator run the
    /// pane holds goes on with its workers on local engines. Without a run the
    /// turn is ended as a cancel ends it.
    fn stop_turn(&mut self, id: PaneId) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        chat.set_usage_config(self.ai.usage().clone());
        let run = chat.orch_run().is_some() || chat.orch_turn_in_flight();
        let engine = chat.in_flight_target().0.to_owned();
        if chat.cancel() != Follow::CancelEngine {
            return Vec::new();
        }
        let mut effects = self.store_effects(id);
        // As a cancel ends the turn: the tool session and the auto-run slots
        // go. With a run the turn stops alone and the run goes on.
        for effect in self.cancel_chat(id) {
            effects.push(match effect {
                Effect::ChatCancel(pane) if run => Effect::ChatStopTurn {
                    pane,
                    engine: engine.clone(),
                },
                effect => effect,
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
