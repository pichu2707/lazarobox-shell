//! The local notes in a turn (chat-memory-local): ranked against the
//! question, wrapped under the nonce of the load and kept as the record of
//! the turn.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use super::{
    ChatState, Entry, adapters,
    memory::MemoryLine,
    memory_view::{LOADING, MemoryView, NO_PROJECT, UNAVAILABLE},
};
use crate::core::ai::memory::{
    context::{ContextBlock, engram_lines, local_block, without_observations},
    local::mirror,
    local::{
        note::{LocalNote, NewNote},
        port::{Change, ModelCall, Others, Root},
        rank::{Candidate, Engine, Injection, RankCtx, budget_for, rank},
        screen::{screen_loaded, screen_trusted},
        why::{self, Skipped},
    },
};
use crate::core::ai::tools::memory_note::{CHAT_LIMIT, TURN_LIMIT};

/// The line after a reload changed the notes a trust question was about.
const TRUST_CHANGED_LINE: &str = "memory: the notes from others changed; press t again";

/// The nonce of the load and what the last turn injected.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct LocalMemory {
    nonce: String,
    /// What each ref was found to be, for this load.
    refs: HashMap<String, bool>,
    /// What the load skipped, for `/memory why`.
    skipped: Skipped,
    last: Option<(u64, Injection)>,
    /// The titles engram has had copies under, as the mirror reported them.
    mirrored: Vec<String>,
}

impl LocalMemory {
    /// A new load: what refs were found to be is asked again, and the record
    /// of the old notes is no longer current.
    pub(super) fn forget_refs(&mut self) {
        self.refs.clear();
        self.mirrored.clear();
        self.last = None;
    }
}

/// The most notes the model may save in one turn, and in one chat.
const NOTES_PER_TURN: u32 = 5;
const NOTES_PER_CHAT: u32 = 20;

/// How many notes the model asked to save (see `take_model_note_slot`).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(super) struct ModelNotes {
    turn: u64,
    in_turn: u32,
    in_chat: u32,
}

/// A model note that may contradict a saved one: nothing is written until the
/// user answers, and the model waits for that answer.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct NoteQuestion {
    pub call: ModelCall,
    pub root: Root,
    pub note: NewNote,
    /// The saved note the new one may replace, and the start of its text.
    pub old: String,
    pub old_head: String,
    /// The saved note is pinned: a second yes, naming it, is needed.
    pub pinned: bool,
    pub confirming: bool,
    /// Keys answer from this time on, so one already being typed does not.
    pub armed: Instant,
}

/// The characters of a note text the question shows.
const ASKED_SHOWN: usize = 40;

fn shown(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = flat.chars().take(ASKED_SHOWN).collect();
    if cut.len() < flat.len() {
        format!("{cut}...")
    } else {
        cut
    }
}

impl ChatState {
    /// The notes a model note is compared with: this machine's own, which
    /// nobody edited and nobody replaced.
    pub fn conflict_candidates(&self) -> Vec<LocalNote> {
        (self.memory.local_notes.iter())
            .filter(|l| !l.other)
            .map(|l| l.note.clone())
            .collect()
    }

    /// Holds a model note until the user answers about the saved note `old`.
    pub fn hold_note_question(
        &mut self,
        (call, root, note): (ModelCall, Root, NewNote),
        old: &LocalNote,
        armed: Instant,
    ) {
        self.memory.note_questions.push_back(NoteQuestion {
            call,
            root,
            note,
            old: old.id.clone(),
            old_head: shown(&old.text),
            pinned: old.pinned,
            confirming: false,
            armed,
        });
    }

    /// The question to show: what the model wants to replace, and the keys.
    pub fn note_question_prompt(&self) -> Option<String> {
        let q = self.memory.note_questions.front()?;
        Some(if q.confirming {
            format!(
                "memory: {} is pinned: y replaces \"{}\" anyway, n keeps it",
                q.old, q.old_head
            )
        } else {
            format!(
                "memory: the model's note \"{}\" contradicts {}{} \"{}\": y replaces it, n keeps the old one",
                shown(&q.note.text),
                q.old,
                if q.pinned { " (pinned)" } else { "" },
                q.old_head
            )
        })
    }

    /// A yes on a pinned note asks again, naming it. False when there is
    /// nothing to confirm (the question can be answered).
    pub fn confirm_note_question(&mut self, armed: Instant) -> bool {
        match self.memory.note_questions.front_mut() {
            Some(q) if q.pinned && !q.confirming => {
                (q.confirming, q.armed) = (true, armed);
                true
            }
            _ => false,
        }
    }

    /// The question shown takes no answer before `armed`.
    pub fn rearm_note_question(&mut self, armed: Instant) {
        if let Some(q) = self.memory.note_questions.front_mut() {
            q.armed = armed;
        }
    }

    /// The question that was asked, answered.
    pub fn take_note_question(&mut self) -> Option<NoteQuestion> {
        self.memory.note_questions.pop_front()
    }

    /// Takes the questions `hit` names and gives their slots back.
    fn take_questions(&mut self, hit: impl Fn(&NoteQuestion) -> bool) -> Vec<NoteQuestion> {
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut self.memory.note_questions)
            .into_iter()
            .partition(|q| hit(q));
        self.memory.note_questions = kept.into();
        gone.iter()
            .for_each(|q| self.release_model_note_slot(q.call.turn));
        gone
    }

    /// Closes the questions whose call `stale` names. How many there were.
    pub fn drop_note_questions(&mut self, stale: impl Fn(&ModelCall) -> bool) -> usize {
        self.take_questions(|q| stale(&q.call)).len()
    }

    /// Takes every question about the saved note `old` (it was just replaced).
    pub fn take_questions_about(&mut self, old: &str) -> Vec<NoteQuestion> {
        self.take_questions(|q| q.old == old)
    }

    /// Whether the keys answer the question now, and the turn it belongs to.
    pub fn note_question_state(&self, now: Instant) -> Option<(bool, ModelCall)> {
        let q = self.memory.note_questions.front()?;
        Some((now >= q.armed, q.call))
    }

    /// The `/memory` panel, while it is shown.
    pub fn memory_panel(&self) -> Option<&MemoryView> {
        self.memory_panel.as_ref()
    }

    pub fn memory_panel_mut(&mut self) -> Option<&mut MemoryView> {
        self.memory_panel.as_mut()
    }

    /// Shows the panel of the notes this chat holds, those of its own folder
    /// first.
    pub fn open_memory_panel(&mut self, now: i64) {
        let area = self.memory.local_root.as_ref().map(|r| r.area.clone());
        let unused: Vec<_> = (self.memory.local_others.strangers.iter().cloned())
            .map(screen_loaded)
            .collect();
        let view = MemoryView::new(&self.memory.local_notes, area.as_deref(), now)
            .with_unused(&unused, now);
        self.memory_panel = Some(if !self.memory.local_loaded {
            view.with_empty(LOADING)
        } else if self.memory.local_failed {
            view.with_empty(UNAVAILABLE)
        } else if self.memory.local_root.is_none() {
            view.with_empty(NO_PROJECT)
        } else {
            view
        });
    }

    /// A pin, unpin or delete went through: the notes this chat holds follow
    /// it, so the next turn ranks with the pin and never injects a deleted
    /// note, and an open panel is drawn again.
    pub fn apply_local_change(&mut self, id: &str, change: Change, now: i64) {
        let notes = &mut self.memory.local_notes;
        if change == Change::Deleted {
            notes.retain(|l| l.note.id != id);
        } else if let Some(l) = notes.iter_mut().find(|l| l.note.id == id) {
            l.note.pinned = change == Change::Pinned;
        }
        self.memory.local.forget_refs();
        self.refresh_memory_panel(now, Some(id));
    }

    /// A cleanup removed `ids`: this chat forgets them, like a delete.
    pub fn apply_local_removed(&mut self, ids: &[String], now: i64) {
        self.memory
            .local_notes
            .retain(|l| !ids.contains(&l.note.id));
        self.memory.local.forget_refs();
        self.refresh_memory_panel(now, None);
    }

    /// Counts one note the model asked to save in `turn`: `Ok` while the turn
    /// and the chat are under their limits, else the fixed refusal. A refused
    /// note is not counted.
    pub fn take_model_note_slot(&mut self, turn: u64) -> Result<(), &'static str> {
        let counts = &mut self.memory.model_notes;
        if counts.turn != turn {
            (counts.turn, counts.in_turn) = (turn, 0);
        }
        if counts.in_turn >= NOTES_PER_TURN {
            return Err(TURN_LIMIT);
        }
        if counts.in_chat >= NOTES_PER_CHAT {
            return Err(CHAT_LIMIT);
        }
        counts.in_turn += 1;
        counts.in_chat += 1;
        Ok(())
    }

    /// Gives back the slot of a note that was not written.
    pub fn release_model_note_slot(&mut self, turn: u64) {
        let counts = &mut self.memory.model_notes;
        counts.in_chat = counts.in_chat.saturating_sub(1);
        if counts.turn == turn {
            counts.in_turn = counts.in_turn.saturating_sub(1);
        }
    }

    /// A note the user wrote was saved: this chat holds it from now on,
    /// screened like a loaded one.
    pub fn add_local_note(&mut self, note: LocalNote, now: i64) {
        self.memory.local_notes.push(screen_loaded(note));
        self.memory.local.forget_refs();
        self.refresh_memory_panel(now, None);
    }

    /// Draws an open panel again over the notes the chat holds, on the same
    /// note (or the same row, when it is gone) and with the same deletes on
    /// their way, except `answered`.
    pub fn refresh_memory_panel(&mut self, now: i64, answered: Option<&str>) {
        let kept = self.memory_panel.as_ref().map(|view| {
            let mut deleting = view.deleting().to_vec();
            deleting.retain(|d| Some(d.as_str()) != answered);
            (
                view.selected_id().map(str::to_owned),
                view.selected(),
                deleting,
                view.carry(),
            )
        });
        if let Some((selected, index, deleting, carry)) = kept {
            self.open_memory_panel(now);
            let dropped = (self.memory_panel.as_mut())
                .is_some_and(|view| view.restore(selected.as_deref(), index, deleting, carry));
            if dropped {
                self.push_system(TRUST_CHANGED_LINE);
            }
        }
    }

    pub fn close_memory_panel(&mut self) {
        self.memory_panel = None;
    }

    /// Keeps what the load found of the notes made elsewhere.
    pub fn set_local_others(&mut self, others: Others) {
        self.memory.local_others = others;
    }

    /// The notes from others, as the load read them.
    pub fn local_others(&self) -> &Others {
        &self.memory.local_others
    }

    /// The question about notes from others while it waits for an answer.
    pub fn trust_prompt(&self) -> Option<String> {
        let others = &self.memory.local_others;
        others.awaiting().then(|| {
            let n = others.strangers.len();
            format!(
                "{n} note{} from others in .lzr/ (not made on this machine): open /memory to review them; t trusts or not",
                if n == 1 { "" } else { "s" }
            )
        })
    }

    /// The answer about notes from others was remembered: `notes` are the
    /// ones now trusted (none for a no). The notes this chat holds follow it.
    pub fn apply_trust(&mut self, answer: bool, notes: &[LocalNote], now: i64) {
        let others = &mut self.memory.local_others;
        others.trust = Some(answer);
        if answer {
            let (taken, kept): (Vec<_>, Vec<_>) =
                others.strangers.drain(..).partition(|n| notes.contains(n));
            (others.strangers, others.trusted) =
                (kept, [others.trusted.as_slice(), &taken].concat());
        } else {
            let back = std::mem::take(&mut others.trusted);
            others.strangers.extend(back);
        }
        let notes = &mut self.memory.local_notes;
        notes.retain(|l| !l.other);
        notes.extend(
            others
                .trusted
                .iter()
                .cloned()
                .map(|n| screen_trusted(n, now)),
        );
        self.memory.local.skipped.foreign = others.strangers.len();
        self.memory.local.forget_refs();
        self.refresh_memory_panel(now, None);
    }

    /// Keeps the nonce of the load whose notes this chat holds.
    pub fn set_local_nonce(&mut self, nonce: String) {
        self.memory.local.nonce = nonce;
    }

    /// Keeps what the load left out, for `/memory why`.
    pub fn set_local_skipped(&mut self, foreign: usize, unreadable: usize) {
        self.memory.local.skipped = Skipped {
            foreign,
            unreadable,
        };
    }

    /// The lines of `/memory why`: what the last turn injected and why.
    pub fn why_lines(&self, now: i64) -> Vec<String> {
        let last = self.local_injection();
        why::lines(
            last,
            &self.memory.local_notes,
            now,
            self.memory.local.skipped,
        )
    }

    /// The turn and what it injected from the local notes, while the chat
    /// holds any.
    pub fn local_injection(&self) -> Option<(u64, &Injection)> {
        self.memory
            .local
            .last
            .as_ref()
            .map(|(turn, inj)| (*turn, inj))
    }

    /// The memory text a turn carries: the block of the local notes ranked
    /// against `question` first, then the engram block. The line at the top of
    /// the transcript shows what the turn carries. `None` for an engine that
    /// cannot carry it.
    pub(super) fn turn_memory(&mut self, question: &str, engine: &str) -> Option<String> {
        if !adapters::carries_memory(engine) {
            self.memory.local.last = None;
            return None;
        }
        let engram = self.memory.injected().cloned();
        // Once this store has copies in engram, engram's notes join the local
        // block as candidates, and its own block goes.
        let merge = engram.is_some() && !self.memory.local.mirrored.is_empty();
        let extra = match &engram {
            Some(block) if merge => self.engram_candidates(block, question),
            _ => Vec::new(),
        };
        let local = self.local_block_for(question, engine, &extra);
        // Its observations are in the local block now; the rest of it stays.
        // With candidates and no local block to hold them (no nonce), it
        // stays whole.
        let engram = match engram {
            Some(block) if merge && (local.is_some() || extra.is_empty()) => {
                without_observations(&block, &self.held_titles())
            }
            whole => whole,
        };
        let blocks = local.iter().chain(engram.iter());
        let text = blocks.clone().map(|b| b.text.as_str()).collect::<Vec<_>>();
        self.set_memory_line(text.join("\n\n"), blocks.map(|b| b.notes).sum());
        let blocks: Vec<String> = local.into_iter().chain(engram).map(|b| b.text).collect();
        (!blocks.is_empty()).then(|| blocks.join("\n\n"))
    }

    /// Ranks the local notes against the question for the turn about to be
    /// sent, wraps what fits and records the turn.
    fn local_block_for(
        &mut self,
        question: &str,
        engine: &str,
        extra: &[String],
    ) -> Option<ContextBlock> {
        let refs = std::mem::take(&mut self.memory.local.refs);
        let memory = &self.memory;
        let nothing = memory.local_notes.is_empty() && extra.is_empty();
        let (Some(root), false) = (memory.local_root.as_ref(), nothing) else {
            self.memory.local.refs = refs;
            self.memory.local.last = None;
            return None;
        };
        let candidates: Vec<Candidate> = memory
            .local_notes
            .iter()
            .map(|l| Candidate {
                note: &l.note,
                injectable: l.injectable,
                replaced: false,
            })
            .collect();
        let kind = if adapters::is_cli_engine(engine) {
            Engine::Cli
        } else {
            Engine::Server {
                window_tokens: self.window,
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
        let store = root.store.clone();
        let cache = RefCell::new(refs);
        let left = Cell::new(REF_CHECKS);
        let ref_exists = |r: &str| -> Option<bool> {
            cached_ref(&mut cache.borrow_mut(), &left, r, |r| {
                ref_is_there(&store, r)
            })
        };
        let ctx = RankCtx {
            area: &root.area,
            question,
            now,
            ref_exists: &ref_exists,
        };
        let mut inj = rank(&candidates, &ctx, budget_for(kind));
        let project = root
            .store
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let block = local_block(&mut inj, extra, &memory.local.nonce, &project);
        if block.is_none() {
            // Nothing was injected, so the record claims nothing.
            inj.over_budget
                .extend(inj.picked.drain(..).map(|p| (p.id, p.total)));
            inj.used = 0;
        }
        self.memory.local.last = Some((self.turn + 1, inj));
        self.memory.local.refs = cache.into_inner();
        block
    }

    /// Engram's notes as lines for the local block: none that the local store
    /// holds or has mirrored (local wins), those sharing words with the
    /// question first.
    fn engram_candidates(&self, block: &ContextBlock, question: &str) -> Vec<String> {
        engram_lines(&block.text, &self.held_titles(), question)
    }

    /// The titles the local store holds or has mirrored, lowercase.
    fn held_titles(&self) -> HashSet<String> {
        self.memory
            .local_notes
            .iter()
            .map(|l| mirror::title(&l.note.text))
            .chain(self.memory.local.mirrored.iter().cloned())
            .map(|title| title.to_lowercase())
            .collect()
    }

    /// The titles of the copies the mirror has made.
    pub fn set_mirrored_titles(&mut self, titles: &[String]) {
        self.memory.local.mirrored = titles.to_vec();
    }

    /// Shows what the turn carries: the line is made, updated or removed.
    fn set_memory_line(&mut self, text: String, notes: usize) {
        let at = self
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Memory(_)));
        match (at, notes) {
            (Some(at), 0) => {
                self.entries.remove(at);
            }
            (Some(at), _) => {
                if let Entry::Memory(line) = &mut self.entries[at] {
                    line.text = text;
                    line.notes = notes;
                }
            }
            (None, 0) => {}
            (None, _) => self.entries.insert(
                0,
                Entry::Memory(MemoryLine {
                    text,
                    notes,
                    expanded: false,
                }),
            ),
        }
    }
}

/// The ref checks one turn may make; the rest count as not checked (0 points,
/// not stale). So on a cold first turn with more than this many refs the
/// unchecked ones score 0, and ranking converges over the next sends as the
/// cache fills. The cache lives for one load: a file deleted mid-chat is
/// noticed on the next load.
const REF_CHECKS: usize = 64;

/// What a ref is: the cache first, else one of the `left` checks. `None`
/// when the checks ran out.
fn cached_ref(
    cache: &mut HashMap<String, bool>,
    left: &Cell<usize>,
    r: &str,
    probe: impl FnOnce(&str) -> bool,
) -> Option<bool> {
    if let Some(&known) = cache.get(r) {
        return Some(known);
    }
    if left.get() == 0 {
        return None;
    }
    left.set(left.get() - 1);
    let found = probe(r);
    cache.insert(r.to_owned(), found);
    Some(found)
}

/// Whether a repository-relative path is there: a leading `./` is dropped,
/// and the path counts only when it resolves (links included) to a place
/// inside the project. A link that leaves the project never counts.
fn ref_is_there(store: &Path, r: &str) -> bool {
    let parts: Vec<Component> = Path::new(r)
        .components()
        .filter(|c| *c != Component::CurDir)
        .collect();
    if parts.is_empty() || !parts.iter().all(|c| matches!(c, Component::Normal(_))) {
        return false;
    }
    let (Ok(root), Ok(found)) = (
        store.canonicalize(),
        store.join(parts.iter().collect::<PathBuf>()).canonicalize(),
    ) else {
        return false;
    };
    found.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_capped_cached_and_the_rest_are_not_checked() {
        let (mut cache, left, calls) = (HashMap::new(), Cell::new(REF_CHECKS), Cell::new(0));
        let probe = |_: &str| {
            calls.set(calls.get() + 1);
            false
        };
        let seen: Vec<Option<bool>> = (0..REF_CHECKS + 36)
            .map(|n| cached_ref(&mut cache, &left, &format!("f{n}"), probe))
            .collect();
        assert_eq!(calls.get(), REF_CHECKS);
        assert_eq!(
            seen.iter().filter(|s| **s == Some(false)).count(),
            REF_CHECKS
        );
        assert!(seen[REF_CHECKS..].iter().all(Option::is_none));
        // A path already known is answered from the cache, with no check left.
        assert_eq!(cached_ref(&mut cache, &left, "f0", probe), Some(false));
        assert_eq!(calls.get(), REF_CHECKS);
    }

    #[test]
    fn the_limit_texts_name_the_limits() {
        assert!(
            TURN_LIMIT.contains(&NOTES_PER_TURN.to_string()),
            "{TURN_LIMIT}"
        );
        assert!(
            CHAT_LIMIT.contains(&NOTES_PER_CHAT.to_string()),
            "{CHAT_LIMIT}"
        );
    }

    #[test]
    fn a_released_slot_is_free_again_in_its_turn_and_never_below_zero() {
        let mut chat = ChatState::new(None);
        for _ in 0..NOTES_PER_TURN {
            chat.take_model_note_slot(1).unwrap();
        }
        assert_eq!(chat.take_model_note_slot(1), Err(TURN_LIMIT));
        chat.release_model_note_slot(1);
        assert_eq!(chat.take_model_note_slot(1), Ok(()));
        let mut fresh = ChatState::new(None);
        fresh.release_model_note_slot(7);
        assert_eq!(fresh.memory.model_notes, ModelNotes::default());
    }

    #[test]
    fn a_new_load_asks_again() {
        let mut memory = LocalMemory::default();
        memory.refs.insert("a".into(), true);
        memory.forget_refs();
        assert!(memory.refs.is_empty());
    }

    #[test]
    fn a_ref_must_resolve_inside_the_project() {
        let store = tempfile::tempdir().unwrap();
        std::fs::create_dir(store.path().join("src")).unwrap();
        std::fs::write(store.path().join("src/a.rs"), "x").unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), "x").unwrap();
        assert!(ref_is_there(store.path(), "src/a.rs"));
        assert!(!ref_is_there(store.path(), "src/gone.rs"));
        assert!(ref_is_there(store.path(), "./src/a.rs"), "a leading ./");
        assert!(ref_is_there(store.path(), "./src/./a.rs"));
        assert!(!ref_is_there(store.path(), "."));
        assert!(!ref_is_there(store.path(), "./"));
        assert!(!ref_is_there(store.path(), "../x"));
        assert!(!ref_is_there(store.path(), "/etc/passwd"));
        assert!(!ref_is_there(store.path(), ""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(outside.path(), store.path().join("link")).unwrap();
            symlink(outside.path().join("secret"), store.path().join("file")).unwrap();
            symlink(store.path().join("src"), store.path().join("inner")).unwrap();
            assert!(!ref_is_there(store.path(), "link"), "a link to a folder");
            assert!(!ref_is_there(store.path(), "link/secret"), "through a link");
            assert!(!ref_is_there(store.path(), "file"), "a link to a file");
            assert!(
                ref_is_there(store.path(), "inner"),
                "a link inside the project"
            );
            assert!(ref_is_there(store.path(), "inner/a.rs"), "through it");
        }
    }
}
