//! Rolling compaction (chat-memory S3, S4): after a turn ends, the history
//! that left the window is folded into a summary by the `summarize` task's
//! engine. The run takes no stream slot: the pane stays idle, so it never
//! delays the user, and the next send supersedes it.

use super::*;
use crate::core::ai::{
    chat::{
        compact::SUMMARY_NOTICE,
        engine::{Availability, availability_under},
    },
    config::{CompactionMode, Task},
    memory::{
        kind::MemKind,
        port::{MemCmd, Note},
    },
};

impl App {
    /// A turn of chat `id` ended well: asks for a compaction run when the
    /// conversation is due for one and its engine is ready. Any
    /// other state starts nothing (an adoptable llama-server too: it starts
    /// on a user action only); the truncation marker stands.
    pub(super) fn start_compaction(&mut self, id: PaneId) -> Vec<Effect> {
        // A turn of this chat was refused with a visible line already.
        if self.loadout_refusal(id).is_some() || self.ai.compaction() == CompactionMode::Off {
            return Vec::new();
        }
        let availability = self.side_availability(id);
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let Some((turn, request)) = chat.begin_compaction(&availability) else {
            return Vec::new();
        };
        vec![Effect::ChatCompact {
            pane: id,
            turn,
            request,
        }]
    }

    /// Whether the engine of a side run (compaction, digest) is ready. Chat
    /// content only goes to the engine the user picked for it: the
    /// `summarize` task when set explicitly, the chat engine otherwise (never
    /// the `general` fallback of an unset `summarize`).
    pub(super) fn side_availability(&self, id: PaneId) -> Availability {
        let task = if self.ai.get(Task::Summarize).engine.is_some() {
            Task::Summarize
        } else {
            Task::Chat
        };
        let rule = self.chat_rule(id);
        availability_under(task, &self.ai, &rule, self.engines.as_ref(), self.jail)
    }

    /// One event of a compaction run of chat `id`. A redraw only when the
    /// transcript changed; a run that outgrows its cap stops its engine.
    pub(super) fn on_compaction(&mut self, id: PaneId, event: StreamEvent) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let before = chat.generation();
        let follow = chat.apply_compaction(event);
        self.dirty |= chat.generation() != before;
        if follow == Follow::CancelEngine {
            return vec![Effect::ChatCompactCancel(id)];
        }
        match chat.take_fresh_summary() {
            Some(summary) => {
                let mut effects = self.save_local_summary(id, &summary, false);
                let saved = effects.iter().any(|e| matches!(e, Effect::LocalMemory(_)));
                if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
                    && (saved || chat.local_summary_held())
                {
                    chat.mark_local_rolled();
                }
                effects.extend(self.save_summary(id, summary));
                effects
            }
            None => Vec::new(),
        }
    }

    /// A run kept `summary` for chat `id` (chat-memory S5, S6). It goes to
    /// engram only when memory is on and ready, the conversation has a stable
    /// id and the user opted in (`[ai.memory] save_summaries`); the save
    /// upserts under `chat/<id>-<created>/summary` (unique per conversation
    /// lifetime; a resumed conversation saves nothing). Without the opt-in the
    /// user is told once, in this run, what would be stored. Memory off or
    /// unavailable writes nothing and says nothing (S8).
    fn save_summary(&mut self, id: PaneId, summary: String) -> Vec<Effect> {
        if !self.ai.memory.active() {
            return Vec::new();
        }
        let opted_in = self.ai.memory.save_summaries;
        let now = (self.clock)();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // The pair the session was registered with, as a note save does.
        let project = chat
            .session()
            .map(|s| s.project.clone())
            .or_else(|| chat.project().map(str::to_owned));
        // `None` for a resumed conversation: it never updates its saved summary.
        let (Some(project), Some(key)) = (project, chat.summary_key()) else {
            return Vec::new();
        };
        if !opted_in {
            if !self.summary_notice_shown {
                self.summary_notice_shown = true;
                // A transcript line, not the transient notice: it must outlive
                // the next key press and not replace another message.
                chat.push_system(SUMMARY_NOTICE);
                self.dirty = true;
            }
            return Vec::new();
        }
        let token = chat.quiet_save_sent_at(&project, now);
        vec![Effect::Memory(MemCmd::Save {
            pane: id,
            id: token,
            session: chat.session().map(|s| s.id.clone()),
            project,
            cwd: chat
                .origin_cwd()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            note: Note {
                kind: MemKind::Discovery,
                title: "Conversation summary".to_owned(),
                content: summary,
            },
            topic_key: Some(key),
        })]
    }
}
