//! The local project memory in a chat view (chat-memory-local): what a view
//! asks the `.lzr/` store when it opens, and how each outcome becomes a
//! visible, display-only line.

use super::run::JUST_OPENED;
use super::*;
use crate::core::ai::chat::{
    Phase, approval::ASK_ARM_DELAY, engine::NoteAnswer, folder::MemoryArg, memory::RepoAnswer,
    memory_view::MemoryKey,
};
use crate::core::ai::config::LocalRule;
use crate::core::ai::memory::local::port::{Change, NOTE_GONE};
use crate::core::ai::memory::local::{
    conflict::{self, Verdict},
    mirror::{self, Plan},
    note::{NewNote, Origin},
    port::{Failure, LocalCmd, LocalReply, ModelCall, Replace, Root},
    screen::{masked, screen, screen_loaded, screen_trusted},
};
use crate::core::ai::memory::port::MemCmd;
use crate::core::ai::tools::memory_note::{
    self as note_tool, DUPLICATE as NOTE_DUPLICATE, KEPT as NOTE_KEPT, MemoryNote,
    NO_PROJECT as NOTE_NO_PROJECT, OFF as NOTE_OFF, REPLACED as NOTE_REPLACED,
};
use std::path::Path;

/// Said once a run: engram refuses to delete the copies `observations`.
fn stuck_line(observations: &[i64]) -> String {
    let by_hand: Vec<String> = observations
        .iter()
        .map(|id| format!("`engram delete {id}`"))
        .collect();
    format!(
        "engram refuses to delete the copy of a note you deleted: set ENGRAM_HTTP_TOKEN to the \
         engram server's token and restart lazarobox, or run {}",
        by_hand.join(" and ")
    )
}

/// The line that says a note reached `.lzr/`, once per chat.
const SAVED_LINE: &str = "memory: saved to .lzr/ in this project";

/// The line that says a chat noticed the repository its folder now belongs to.
const REPO_FOUND_LINE: &str =
    "memory: a git repository was found here; the project and its notes were refreshed";

/// The same, with the local memory off: there are no notes to refresh.
const REPO_FOUND_PROJECT_LINE: &str =
    "a git repository was found here; the project line was refreshed";

/// A message went before the notes of a new repository were read.
pub(super) const NOTES_LATE_LINE: &str =
    "memory: the notes are not loaded yet; this message goes without them";

/// Why a ready memory copies no local note.
const CONSENT_LINE: &str = "Your notes are not copied to engram yet: turn Memory off and on in \
     the menu (Ctrl+Space m, Chat tab) to read and accept the new notice";
const LOCAL_ONLY_LINE: &str = "Local-only mode: your notes are not copied to engram, since \
     lazarobox cannot tell whether engram syncs them out";
/// What `/memory` says when the local memory is off.
const OFF_LINE: &str = "Memory is off; turn on Local memory in the menu (Ctrl+Space m, Chat tab)";

/// What `/memory` says to anything but `why` and nothing.
const USAGE_LINE: &str = "usage: /memory or /memory why";

/// The line after a delete the user declined.
const KEPT_LINE: &str = "memory: note kept";

/// The line after a cleanup the user declined.
const CLEANUP_DECLINED_LINE: &str = "memory: cleanup cancelled";

/// The line after the user left the note editor without a note.
const DROPPED_LINE: &str = "memory: note not added";

/// The line after a yes when no note from others is left to trust.
const NO_STRANGERS_LINE: &str = "memory: no notes from others to trust";

/// The line after the user left the question about notes from others open.
const TRUST_KEPT_LINE: &str = "memory: trust decision unchanged";

/// What a pin or delete says with no project to write to.
const NO_PROJECT_LINE: &str = "memory: no project to change notes in";

/// The note the user wrote in the panel, checked like any other: the cut, the
/// screen and the redaction each say what they did. A refusal says why and
/// saves nothing.
fn user_note(chat: &mut ChatState, pane: PaneId, root: Root, text: &str) -> Option<LocalCmd> {
    let area = masked(&root.area);
    let mut note = match NewNote::new("decision", &area, text, Origin::User) {
        Ok(note) => note,
        Err(line) => {
            chat.push_system(line);
            return None;
        }
    };
    // `note.cut` stays set: the thread says `note cut to 1000 characters` with
    // the answer, so the line comes only when the note is really saved.
    match screen(&note.text, Origin::User.cap()) {
        Err(refusal) => {
            chat.push_system(refusal.line());
            return None;
        }
        Ok(screened) => {
            if let Some(line) = screened.line() {
                chat.push_system(line);
            }
            (note.text, note.flags) = (screened.text, screened.flags);
        }
    }
    Some(LocalCmd::Save { pane, root, note })
}

/// The command that remembers an answer about notes from others: a yes names
/// the notes that were shown (`ids`), as they were read.
fn trust_cmd(chat: &ChatState, pane: PaneId, root: Root, answer: bool, ids: &[String]) -> LocalCmd {
    LocalCmd::Trust {
        pane,
        root,
        answer,
        notes: if answer {
            (chat.local_others().strangers.iter())
                .filter(|n| ids.contains(&n.id))
                .cloned()
                .collect()
        } else {
            Vec::new()
        },
    }
}

/// The notice of a save after the first one of a chat.
const UPDATED_NOTICE: &str = "memory: summary updated in .lzr/";

/// What the model is told when the write failed: a fixed text per failure,
/// never the reason the thread gave, which names paths.
fn write_failure(failure: &Failure) -> &'static str {
    match failure {
        Failure::ReadOnly(_) => note_tool::READ_ONLY,
        Failure::Io(_) => note_tool::WRITE_FAILED,
        Failure::Unavailable(_) => note_tool::UNAVAILABLE,
        Failure::AfterExclude(_, cause) => write_failure(cause),
    }
}

const NOT_CHANGED: &str = "the note was not changed; the chat says why";

impl App {
    /// The model asks to save a note (`memory_note`). No prompt: the note is
    /// screened, masked and counted here, sent to the memory thread, and the
    /// model is answered only when the thread replies. Anything that stops
    /// it is a fixed refusal to the model and a visible line, and writes
    /// nothing.
    pub(super) fn on_note_ask(
        &mut self,
        id: PaneId,
        (turn, call): (u64, CallId),
        asked: MemoryNote,
    ) -> Vec<Effect> {
        let on = self.ai.memory_note_on();
        let answer = |why: &'static str| {
            vec![Effect::ToolNote {
                pane: id,
                turn,
                call,
                answer: NoteAnswer::Refused(why),
            }]
        };
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return answer(NOTE_NO_PROJECT);
        };
        let refused = |chat: &mut ChatState, why: &'static str| {
            chat.push_system(format!("memory: model {why}"));
            answer(why)
        };
        if !on {
            return refused(chat, NOTE_OFF);
        }
        let Some(root) = chat.local_root().cloned() else {
            return refused(chat, NOTE_NO_PROJECT);
        };
        let area = masked(if asked.area.is_empty() {
            &root.area
        } else {
            &asked.area
        });
        let Ok(mut note) = NewNote::new(asked.kind.as_str(), &area, &asked.text, Origin::Model)
        else {
            return refused(chat, note_tool::WRITE_FAILED);
        };
        match screen(&note.text, Origin::Model.cap()) {
            Err(refusal) => return refused(chat, refusal.line()),
            Ok(screened) => {
                // Only a note that passed the screen takes a slot; a failed
                // write gives it back.
                if let Err(why) = chat.take_model_note_slot(turn) {
                    return refused(chat, why);
                }
                if let Some(line) = screened.line() {
                    chat.push_system(line);
                }
                (note.text, note.flags) = (screened.text, screened.flags);
            }
        }
        note.refs = asked.refs.iter().map(|r| masked(r)).collect();
        self.dirty = true;
        let call = ModelCall { turn, call };
        let saved = chat.conflict_candidates();
        match conflict::check(&note, &saved) {
            Verdict::Fresh => {}
            Verdict::Duplicate(_) => {
                chat.release_model_note_slot(turn);
                return refused(chat, NOTE_DUPLICATE);
            }
            // Only the user decides: the model waits for the answer.
            Verdict::Conflict(old) => {
                if let Some(old) = saved.iter().find(|n| n.id == old) {
                    let armed = (self.clock)() + ASK_ARM_DELAY;
                    chat.hold_note_question((call, root, note), old, armed);
                    return Vec::new();
                }
            }
        }
        vec![Effect::LocalMemory(LocalCmd::Remember {
            pane: id,
            root,
            note,
            call,
            replace: None,
        })]
    }

    /// The question about a model note that contradicts a saved one, while
    /// it waits in chat `id`, whatever the phase: the model's call is open.
    pub(super) fn note_question_prompt(&self, id: PaneId) -> Option<String> {
        self.panes.get(&id)?.chat_state()?.note_question_prompt()
    }

    /// A key with a note question on screen. Only a press of `y` or `n` on an
    /// empty composer answers, and the key goes no further. A yes on a pinned
    /// note asks once more, naming it. Every other key returns `None`.
    pub(super) fn answer_note_question(
        &mut self,
        id: PaneId,
        key: KeyEvent,
    ) -> Option<Vec<Effect>> {
        let now = (self.clock)();
        let chat = self.panes.get_mut(&id).and_then(PaneState::chat_mut)?;
        let (armed, call) = chat.note_question_state(now)?;
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if key.kind != KeyEventKind::Press || !plain || !chat.composer().text().is_empty() {
            return None;
        }
        // The turn or the call is over: the question is closed, never
        // answered, and the key goes on to the composer.
        if chat.turn() != call.turn || chat.phase() == Phase::Idle {
            self.close_note_questions(id, |c| c.turn == call.turn);
            return None;
        }
        let yes = match key.code {
            KeyCode::Char('y' | 'Y') => true,
            KeyCode::Char('n' | 'N') => false,
            _ => return None,
        };
        // Like a model-opened approval: a key pressed before it is armed is
        // taken and answers nothing.
        if !armed {
            self.ignored_key(&key, JUST_OPENED);
            return Some(Vec::new());
        }
        self.dirty = true;
        if yes && chat.confirm_note_question(now + ASK_ARM_DELAY) {
            return Some(Vec::new());
        }
        let asked = chat.take_note_question()?;
        let call = asked.call;
        chat.start_call(call.call, now);
        if yes {
            let replace = Replace {
                id: asked.old,
                confirmed_pinned: asked.pinned,
            };
            return Some(vec![Effect::LocalMemory(LocalCmd::Remember {
                pane: id,
                root: asked.root,
                note: asked.note,
                call,
                replace: Some(replace),
            })]);
        }
        chat.release_model_note_slot(call.turn);
        chat.push_system(format!(
            "memory: kept {}; the model's note was dropped",
            asked.old
        ));
        Some(vec![Effect::ToolNote {
            pane: id,
            turn: call.turn,
            call: call.call,
            answer: NoteAnswer::Refused(NOTE_KEPT),
        }])
    }

    /// A conversation view opened (or changed folder): asks for the notes of
    /// its project, once. Reads only, and never when `[ai.memory] local` is
    /// off. A view without a directory has no project: `/memory` says so.
    pub(super) fn begin_local_memory(&mut self, id: PaneId) -> Vec<Effect> {
        if !self.ai.memory.local {
            return Vec::new();
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let Some(cwd) = chat.origin_cwd().map(|p| p.to_string_lossy().into_owned()) else {
            chat.set_local_loaded(true);
            self.dirty = true;
            return Vec::new();
        };
        chat.set_local_loaded(false);
        let epoch = chat.memory_epoch();
        vec![Effect::LocalMemory(LocalCmd::Load {
            pane: id,
            epoch,
            cwd,
        })]
    }

    /// A send in a chat whose folder had no repository looks for one first:
    /// the text is parked and the look runs off the UI thread. `None` for a
    /// chat that needs no look (or has nothing to refresh), so the send goes on.
    pub(super) fn check_repo_before_send(&mut self, id: PaneId, text: &str) -> Option<Effect> {
        if !(self.ai.memory.local || self.ai.context()) || text.trim().is_empty() {
            return None;
        }
        let cwd = self.panes.get_mut(&id)?.chat_mut()?.begin_repo_check()?;
        self.drop_parked_send(id);
        self.waiting_sends.push((id, text.to_owned()));
        Some(Effect::CheckRepo { pane: id, cwd })
    }

    /// The look at the folder of chat `id` answered. A repository found while
    /// a send waits refreshes what the chat pinned about its project: the
    /// prompt and the memory, under the folder it already had. The parked
    /// message goes when they are ready; with nothing found, a look that
    /// failed, or a turn running, it goes as the chat had it.
    pub(super) fn on_repo_checked(
        &mut self,
        id: PaneId,
        cwd: &Path,
        found: Option<bool>,
    ) -> Vec<Effect> {
        let now = (self.clock)();
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        match chat.repo_answer(cwd, found) {
            RepoAnswer::Ignored => return Vec::new(),
            RepoAnswer::NotFound => return self.run_waiting_sends(),
            RepoAnswer::Found => {}
        }
        let prompt_now = chat.refresh_for_repo();
        chat.push_system(if self.ai.memory.local {
            REPO_FOUND_LINE
        } else {
            REPO_FOUND_PROJECT_LINE
        });
        self.dirty = true;
        let mut effects: Vec<Effect> = Vec::new();
        if prompt_now {
            effects.extend(self.prepare_prompt(id));
        }
        effects.extend(self.begin_memory(id));
        let load = self.begin_local_memory(id);
        if !load.is_empty()
            && let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
        {
            chat.wait_for_notes(now);
        }
        effects.extend(load);
        effects
    }

    /// `/memory`: clears the composer and shows, as display-only lines, what
    /// the last turn injected. With the local memory off it says so and reads
    /// nothing.
    pub(super) fn memory_submit(&mut self, id: PaneId, arg: MemoryArg) -> Vec<Effect> {
        let (local, now) = (self.ai.memory.local, (self.wall)());
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        chat.composer_mut().clear();
        if local && arg == MemoryArg::Panel {
            chat.open_memory_panel(now);
            self.dirty = true;
            return Vec::new();
        }
        let lines = match (local, arg) {
            (false, _) => vec![OFF_LINE.to_owned()],
            (true, MemoryArg::Other | MemoryArg::Panel) => vec![USAGE_LINE.to_owned()],
            (true, MemoryArg::Why) => chat.why_lines(now),
        };
        for line in lines {
            chat.push_system(line);
        }
        self.dirty = true;
        Vec::new()
    }

    /// Whether chat `id` shows the `/memory` panel.
    pub(super) fn memory_panel_open(&self, id: PaneId) -> bool {
        self.panes
            .get(&id)
            .and_then(PaneState::chat_state)
            .is_some_and(|chat| chat.memory_panel().is_some())
    }

    /// A key while the panel of chat `id` is shown. A pin or a delete goes to
    /// the store thread; the chat changes when the thread answers.
    pub(super) fn on_memory_key(&mut self, id: PaneId, key: &KeyEvent) -> Vec<Effect> {
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        let asked = chat.memory_panel_mut().map(|view| view.on_key(key));
        let root = chat.local_root().cloned();
        let cmd = match (asked, root) {
            (Some(MemoryKey::Close), _) => {
                chat.close_memory_panel();
                None
            }
            (Some(MemoryKey::Kept), _) => {
                chat.push_system(KEPT_LINE);
                None
            }
            (Some(MemoryKey::Pin { id: note, pinned }), Some(root)) => Some(LocalCmd::Pin {
                pane: id,
                root,
                id: note,
                pinned,
            }),
            (Some(MemoryKey::Delete(note)), Some(root)) => Some(LocalCmd::Delete {
                pane: id,
                root,
                id: note,
            }),
            (Some(MemoryKey::Pin { .. } | MemoryKey::Delete(_)), None) => {
                // Not expected (a note is listed under a root), but never silent.
                if let Some(view) = chat.memory_panel_mut() {
                    view.clear_deleting();
                }
                chat.push_system(NO_PROJECT_LINE);
                None
            }
            (Some(MemoryKey::CleanupDeclined), _) => {
                chat.push_system(CLEANUP_DECLINED_LINE);
                None
            }
            (Some(MemoryKey::Dropped), _) => {
                chat.push_system(DROPPED_LINE);
                None
            }
            (Some(MemoryKey::Cleanup), Some(root)) => {
                let cwd = chat.origin_cwd().map(|p| p.to_string_lossy().into_owned());
                if cwd.is_none() {
                    chat.push_system(NO_PROJECT_LINE);
                }
                cwd.map(|cwd| LocalCmd::Cleanup {
                    pane: id,
                    root,
                    cwd,
                })
            }
            (Some(MemoryKey::Create(text)), Some(root)) => user_note(chat, id, root, &text),
            (Some(MemoryKey::Cleanup | MemoryKey::Create(_)), None) => {
                chat.push_system(NO_PROJECT_LINE);
                None
            }
            (Some(MemoryKey::TrustKept), _) => {
                chat.push_system(TRUST_KEPT_LINE);
                None
            }
            (Some(MemoryKey::Trust { answer, ids }), Some(root)) => {
                let cmd = trust_cmd(chat, id, root, answer, &ids);
                if answer && matches!(&cmd, LocalCmd::Trust { notes, .. } if notes.is_empty()) {
                    chat.push_system(NO_STRANGERS_LINE);
                    None
                } else {
                    Some(cmd)
                }
            }
            (Some(MemoryKey::Trust { .. }), None) => {
                chat.push_system(NO_PROJECT_LINE);
                None
            }
            (Some(MemoryKey::Handled) | None, _) => None,
        };
        self.dirty = true;
        cmd.map(Effect::LocalMemory).into_iter().collect()
    }

    /// The question about notes from others, when it may show in chat `id`:
    /// idle, nothing else answering keys, memory on.
    pub(super) fn trust_prompt(&self, id: PaneId) -> Option<String> {
        let chat = self.panes.get(&id)?.chat_state()?;
        let quiet = self.ai.memory.local
            && chat.phase() == Phase::Idle
            && !self.memory_view_open(id)
            && self.server_offer_prompt(id).is_none()
            && self.orch_guidance(id).is_none();
        quiet.then(|| chat.trust_prompt()).flatten()
    }

    /// A paste while the panel is shown: it goes into the note editor, when
    /// that is open.
    pub(super) fn memory_paste(&mut self, id: PaneId, text: &str) {
        if let Some(view) = self
            .panes
            .get_mut(&id)
            .and_then(PaneState::chat_mut)
            .and_then(ChatState::memory_panel_mut)
        {
            view.paste(text);
            self.dirty = true;
        }
    }

    /// An answer of the local memory thread. Every outcome that needs a word
    /// is a system line: shown, never stored and never sent to the model. An
    /// answer for a closed pane or for the folder the chat left is dropped.
    pub(super) fn on_local_reply(&mut self, reply: &LocalReply) -> Vec<Effect> {
        // The task board answers for itself; no chat has anything to add.
        if let LocalReply::Tasks {
            reply,
            seq,
            repo,
            plain,
            other,
            ..
        } = reply
        {
            return self.on_tasks_reply(*seq, (repo.as_deref(), *plain, other.as_deref()), reply);
        }
        if let LocalReply::Mirror {
            pane,
            store,
            plan,
            titles,
            stuck,
        } = reply
        {
            return self.on_mirror_plan(*pane, store, plan, titles, stuck);
        }
        let id = reply.pane();
        let now = (self.wall)();
        if let LocalReply::Loaded { epoch, .. } = reply
            && !self.memory_epoch_is(id, *epoch)
        {
            return Vec::new();
        }
        // Every chat on the store holds the same notes, so they all follow,
        // even when the pane that asked is gone or left the folder.
        if let LocalReply::Changed {
            id: note,
            change,
            store,
            ..
        } = reply
        {
            for other in self
                .panes
                .values_mut()
                .filter_map(PaneState::chat_mut)
                .filter(|chat| chat.local_root().is_some_and(|r| r.store == *store))
            {
                other.apply_local_change(note, *change, now);
            }
            self.dirty = true;
        }
        // The same for what a cleanup removed and for a note the user wrote
        // (the store of that one is the store of the chat that wrote it).
        let store = match reply {
            LocalReply::Cleaned { store, .. } | LocalReply::Trusted { store, .. } => {
                Some(store.clone())
            }
            LocalReply::Saved { note: Some(_), .. } => self
                .panes
                .get(&id)
                .and_then(PaneState::chat_state)
                .and_then(|chat| chat.local_root())
                .map(|root| root.store.clone()),
            // A note the model saved names its store: it needs no pane.
            LocalReply::Remembered { store, .. } => Some(store.clone()),
            _ => None,
        };
        let mut closed = Vec::new();
        if let Some(store) = store {
            for (pane, other) in self
                .panes
                .iter_mut()
                .filter_map(|(pane, state)| Some((*pane, state.chat_mut()?)))
                .filter(|(_, chat)| chat.local_root().is_some_and(|r| r.store == store))
            {
                match reply {
                    LocalReply::Cleaned { removed, .. } => other.apply_local_removed(removed, now),
                    LocalReply::Trusted { answer, notes, .. } => {
                        other.apply_trust(*answer, notes, now);
                        // The pane that asked says it below, with the rest.
                        if pane != id {
                            reply.lines().into_iter().for_each(|l| other.push_system(l));
                        }
                    }
                    LocalReply::Saved {
                        note: Some(note), ..
                    } => other.add_local_note(note.clone(), now),
                    LocalReply::Remembered { note, replaced, .. } => {
                        other.add_local_note(note.clone(), now);
                        if let Some(old) = replaced {
                            other.apply_local_removed(std::slice::from_ref(old), now);
                            // Questions about the same note are closed, not failed.
                            for q in other.take_questions_about(old) {
                                other.push_system(format!(
                                    "memory: {} was replaced meanwhile; a model note about it was dropped",
                                    q.old
                                ));
                                closed.push((pane, q.call));
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.dirty = true;
        }
        let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) else {
            return Vec::new();
        };
        // A thread that cannot answer fails every load the same way: one chat
        // says it once.
        let said = matches!(
            reply,
            LocalReply::Failed {
                failure: Failure::Unavailable(_),
                ..
            } | LocalReply::RememberFailed {
                failure: Failure::Unavailable(_),
                ..
            }
        );
        let mut pending = None;
        let mut noted = None;
        match reply {
            // What this machine made is screened again: anyone may have
            // edited a file since.
            LocalReply::Loaded {
                root,
                notes,
                nonce,
                foreign,
                unreadable,
                others,
                ..
            } => {
                chat.set_local_nonce(nonce.clone());
                chat.set_local_skipped(*foreign, *unreadable);
                chat.set_local(
                    root.clone(),
                    (notes.iter().cloned().map(screen_loaded))
                        .chain(
                            others
                                .trusted
                                .iter()
                                .cloned()
                                .map(|n| screen_trusted(n, now)),
                        )
                        .collect(),
                );
                chat.set_local_others(others.clone());
                chat.set_local_loaded(true);
                // An open panel shows what the load found, not what it had.
                if chat.memory_panel().is_some() {
                    chat.refresh_memory_panel(now, None);
                    self.dirty = true;
                }
                // A summary that waited for the root goes now; without a
                // project it is dropped, and said if the user approved it.
                let held = chat.take_local_summary();
                if root.is_none() && held.as_ref().is_some_and(|(_, approved)| *approved) {
                    chat.push_system(super::project_memory::SUMMARY_NOT_KEPT);
                    self.dirty = true;
                }
                pending = held.filter(|_| root.is_some());
            }
            // The user's own note says so in its lines; it is not a summary.
            LocalReply::Saved { note: Some(_), .. } => {}
            LocalReply::Saved { .. } => {
                let said = crate::core::ai::chat::Entry::System(SAVED_LINE.to_owned());
                if chat.entries().contains(&said) {
                    // Later saves are transient: the line is shown once.
                    self.notice = Some(UPDATED_NOTICE.to_owned());
                } else {
                    chat.push_system(SAVED_LINE);
                    self.dirty = true;
                }
                for line in chat.take_local_lines() {
                    chat.push_system(line);
                    self.dirty = true;
                }
            }
            // The chats followed above; the model hears it now.
            LocalReply::Remembered { call, note, .. } => {
                noted = Some((*call, NoteAnswer::Saved(note.id.clone())));
            }
            LocalReply::RememberFailed { call, failure, .. } => {
                chat.release_model_note_slot(call.turn);
                noted = Some((*call, NoteAnswer::Failed(write_failure(failure))));
            }
            LocalReply::Changed { .. }
            | LocalReply::Trusted { .. }
            | LocalReply::TrustFailed { .. }
            | LocalReply::Cleaned { .. }
            | LocalReply::CleanFailed { .. }
            | LocalReply::Tasks { .. }
            | LocalReply::Mirror { .. } => {}
            LocalReply::NoteFailed {
                id: note, reason, ..
            } => {
                // The panel covers the transcript line, so it says it too.
                let gone = reason == NOTE_GONE;
                if gone {
                    chat.apply_local_change(note, Change::Deleted, now);
                }
                if let Some(view) = chat.memory_panel_mut() {
                    view.forget_deleting(note);
                    view.say(if gone { NOTE_GONE } else { NOT_CHANGED });
                }
                self.dirty = true;
            }
            LocalReply::Failed { failure, .. } => {
                drop(chat.take_local_lines());
                // Nothing the thread had on its way is going to be answered.
                if let Some(view) = chat.memory_panel_mut() {
                    view.clear_deleting();
                }
                // The thread could not answer the load that was waiting.
                if matches!(failure, Failure::Unavailable(_)) && !chat.local_loaded() {
                    chat.set_local_failed();
                    if chat.memory_panel().is_some() {
                        chat.open_memory_panel(now);
                        self.dirty = true;
                    }
                }
            }
        }
        let lines: Vec<String> = reply
            .lines()
            .into_iter()
            .filter(|line| {
                !said
                    || !chat
                        .entries()
                        .contains(&crate::core::ai::chat::Entry::System(line.clone()))
            })
            .collect();
        self.dirty |= !lines.is_empty();
        for line in lines {
            chat.push_system(line);
        }
        let mut effects: Vec<Effect> = noted
            .map(|(call, answer)| (id, call, answer))
            .into_iter()
            .chain(
                closed
                    .into_iter()
                    .map(|(pane, call)| (pane, call, NoteAnswer::Refused(NOTE_REPLACED))),
            )
            .map(|(pane, call, answer)| Effect::ToolNote {
                pane,
                turn: call.turn,
                call: call.call,
                answer,
            })
            .collect();
        if let Some((text, approved)) = pending {
            effects.extend(self.save_local_summary(id, &text, approved));
        }
        // The local write is done: what changed may go to engram now.
        if matches!(
            reply,
            LocalReply::Loaded { .. }
                | LocalReply::Saved { .. }
                | LocalReply::Remembered { .. }
                | LocalReply::Changed { .. }
        ) {
            effects.extend(self.mirror_notes(id));
        }
        // A message that waited for the notes of a new repository goes now.
        if matches!(reply, LocalReply::Loaded { .. } | LocalReply::Failed { .. }) {
            effects.extend(self.run_waiting_sends());
        }
        effects
    }

    /// The engram project chat `id` mirrors to, when the mirror is allowed.
    fn mirror_target(&self, id: PaneId) -> Option<(Root, String)> {
        let chat = self.panes.get(&id).and_then(PaneState::chat_state)?;
        let local_only = self.chat_rule(id).required();
        let project = mirror::gate(&self.ai.memory, local_only, chat.project())?;
        Some((chat.local_root()?.clone(), project.to_owned()))
    }

    /// Says once in chat `id` why the notes of a memory that is on and ready
    /// are not copied.
    fn say_why_no_mirror(&mut self, id: PaneId) {
        let memory = self.ai.memory;
        let local_only = self.chat_rule(id).required();
        let line = match (memory.mirror_acknowledged, local_only) {
            (_, true) => LOCAL_ONLY_LINE,
            (false, false) => CONSENT_LINE,
            (true, false) => return,
        };
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut)
            && memory.active()
            && memory.local
            && chat.project().is_some()
        {
            chat.say_once(line.to_owned());
            self.dirty = true;
        }
    }

    /// The menu saved: a chat whose copy it may have allowed or forbidden (the
    /// notice accepted, local-only mode changed) is looked at again now.
    pub(super) fn mirror_after_save(
        &mut self,
        was: &AiConfig,
        before: &[(PaneId, LocalRule)],
    ) -> Vec<Effect> {
        let switched = was.memory != self.ai.memory
            || was.local_only() != self.ai.local_only()
            || was.projects() != self.ai.projects();
        if switched {
            // The passes handed out under the old settings send nothing more.
            std::mem::take(&mut self.mirror_permit).revoke();
        }
        let accepted = was.memory.mirror_acknowledged != self.ai.memory.mirror_acknowledged;
        let changed: Vec<PaneId> = before
            .iter()
            .filter(|(id, rule)| accepted || rule.required() != self.chat_rule(*id).required())
            .map(|(id, _)| *id)
            .collect();
        changed
            .into_iter()
            .filter_map(|id| self.mirror_notes(id))
            .collect()
    }

    /// Asks for what is due for engram; nothing at all with the mirror off.
    pub(super) fn mirror_notes(&mut self, id: PaneId) -> Option<Effect> {
        self.say_why_no_mirror(id);
        let (root, project) = self.mirror_target(id)?;
        Some(Effect::LocalMemory(LocalCmd::Mirror {
            pane: id,
            root,
            retry: self.mirror_retried.insert(project.clone()),
            project,
            summaries: self.ai.memory.save_summaries,
        }))
    }

    fn on_mirror_plan(
        &mut self,
        id: PaneId,
        store: &Path,
        plan: &Plan,
        titles: &[String],
        stuck: &[i64],
    ) -> Vec<Effect> {
        // Checked again: the menu or the folder may have changed since.
        let Some((root, project)) = self.mirror_target(id).filter(|(r, _)| r.store == store) else {
            return Vec::new();
        };
        if let Some(chat) = self.panes.get_mut(&id).and_then(PaneState::chat_mut) {
            chat.set_mirrored_titles(titles);
            if !stuck.is_empty() && !self.mirror_stuck_said {
                self.mirror_stuck_said = true;
                chat.push_system(stuck_line(stuck));
                self.dirty = true;
            }
        }
        if plan.is_empty() {
            return Vec::new();
        }
        vec![Effect::Memory(MemCmd::Mirror {
            pane: id,
            root,
            project,
            plan: plan.clone(),
            permit: self.mirror_permit.clone(),
        })]
    }
}
