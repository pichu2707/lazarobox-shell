//! The save pipeline of the local project memory (chat-memory-local): what a
//! summary goes through on its way to `.lzr/`, and the visible line of every
//! outcome. Lines are display-only system entries: never sent to the model
//! and never part of a note.

use super::*;
use crate::core::ai::memory::local::{
    note::{NewNote, Origin},
    port::LocalCmd,
    screen::{masked, screen},
};

impl App {
    /// Saves `text` as the summary note of chat `id`, upserted under the
    /// topic of the conversation. It goes to the local store whatever
    /// `save_summaries` says, because that flag only governs engram. The text
    /// is cut to the cap of its origin, then screened for that cap: a refusal
    /// saves nothing and says why. Nothing happens with the switch off or
    /// before the load told where the project's memory is.
    pub(super) fn save_local_summary(&mut self, id: PaneId, text: &str) -> Vec<Effect> {
        if !self.ai.memory.local {
            return Vec::new();
        }
        let born = (self.wall)();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let Some(root) = chat.local_root().cloned() else {
            return Vec::new();
        };
        let topic = chat.local_summary_topic(|| format!("chat/p{}-{born}/summary", id.number()));
        let cap = Origin::Summary.cap();
        let area = masked(&root.area);
        let Ok(mut note) = NewNote::new("discovery", &area, text, Origin::Summary) else {
            return Vec::new();
        };
        if note.cut {
            chat.push_system(format!("note cut to {cap} characters"));
            note.cut = false;
        }
        match screen(&note.text, cap) {
            Err(refusal) => {
                chat.push_system(refusal.line());
                self.dirty = true;
                return Vec::new();
            }
            Ok(screened) => {
                if let Some(line) = screened.line() {
                    chat.push_system(line);
                }
                (note.text, note.flags) = (screened.text, screened.flags);
            }
        }
        note.topic = Some(topic);
        self.dirty = true;
        vec![Effect::LocalMemory(LocalCmd::Save {
            pane: id,
            root,
            note,
        })]
    }
}
