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
        let mut workers = Vec::new();
        for (&id, pane) in &self.panes {
            let Some(chat) = pane.chat_state() else {
                continue;
            };
            let model = Some(chat.stream_model()).filter(|m| !m.is_empty());
            if chat.phase() != Phase::Idle && refused(chat.stream_engine(), model) {
                turns.push((id, chat.stream_engine().to_owned()));
            } else if let Some((engine, model)) = chat.compaction_target()
                && refused(engine, model)
            {
                compactions.push((id, engine.to_owned()));
            }
            if let Some(run) = chat.orch_run() {
                for (worker, engine, model) in chat.live_worker_targets() {
                    if refused(&engine, model.as_deref()) {
                        workers.push((id, run, worker));
                    }
                }
            }
        }
        let mut effects = Vec::new();
        for (id, engine) in turns {
            effects.extend(self.chat_cancel_key(id));
            self.say_stopped(id, &engine);
        }
        for (id, engine) in compactions {
            if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
                chat.stop_compaction();
            }
            effects.push(Effect::ChatCompactCancel(id));
            self.say_stopped(id, &engine);
        }
        for (pane, run, worker) in workers {
            effects.push(Effect::OrchStopWorker { pane, run, worker });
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
