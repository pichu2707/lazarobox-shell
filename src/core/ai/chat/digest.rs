//! The idle digest (chat-memory-local D7): while a conversation is idle, a
//! side run writes its summary note. It follows `begin_compaction`: it takes
//! no stream slot, a send supersedes it, and the request holds the sendable
//! history only (no reasoning, no system line, no memory block).
//!
//! A cloud engine (a CLI, or an Ollama cloud model) gets the large budget. A
//! local server gets a small input and a short output, never starts while the
//! server is busy, and needs a known window the request fits in.

use super::{
    ChatState, Follow, Phase,
    compact::MESSAGE_CAP,
    engine::{
        Availability, ChatError, ChatMessage, ChatRequest, Finish, Role, StreamEvent, Tools,
        build_context, history_chars, locality,
    },
    summary::COLLECT_CAP,
    usage::SideRun,
};
use crate::core::ai::{
    cloud::forwards_off_machine,
    memory::{context::neutralize, redact::redact},
    sanitize::clean,
    tools::Locality,
};

/// The fixed system prompt of a digest request.
pub const DIGEST_PROMPT: &str = include_str!("prompts/digest.md");
/// The last line of the request.
pub const INSTRUCTION: &str = "Write the updated summary now, following your instructions.";
/// What the prompt and the instruction take of the input cap.
pub const PROMPT_ROOM: usize = DIGEST_PROMPT.len() + INSTRUCTION.len();
/// The most characters of the previous summary a request carries: the cap of a note.
const PREVIOUS_CAP: usize = 1_500;
/// The most characters of history a digest request carries on a local server.
pub const LOCAL_INPUT_CAP: usize = 6_000;
/// The most bytes a digest answer may have on a local server.
pub const LOCAL_OUTPUT_CAP: usize = 3_000;
/// The tokens a local request leaves free for the answer.
pub(super) const LOCAL_OUTPUT_TOKENS: usize = 1_000;

/// Where a digest goes, which decides its budget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    /// A CLI, or an Ollama cloud model: it leaves the machine.
    Cloud,
    /// A loopback server.
    Local,
}

/// The mode of `engine`; `None` for one outside the catalog. An Ollama model
/// served by Ollama's cloud counts as cloud, whatever its adapter is.
pub(super) fn mode_of(engine: &str, model: Option<&str>) -> Option<Mode> {
    match locality(engine)? {
        Locality::Local if !forwards_off_machine(engine, model) => Some(Mode::Local),
        Locality::Local | Locality::Cloud => Some(Mode::Cloud),
    }
}

/// `text` cut to at most `cap` characters at a line end, so no bullet is left
/// half; a single line longer than the cap is cut where it stands.
pub(super) fn cut_at_line(text: &str, cap: usize) -> String {
    let Some((end, _)) = text.char_indices().nth(cap) else {
        return text.to_owned();
    };
    let head = &text[..end];
    let whole = if text[end..].starts_with('\n') {
        head
    } else {
        head.rsplit_once('\n').map_or(head, |(lines, _)| lines)
    };
    whole.trim_end().to_owned()
}

/// The room left for the transcript, or `None` when it is too small to be
/// worth a model call.
pub fn room_for(cap: usize, previous: usize) -> Option<usize> {
    let room = cap.saturating_sub(previous + PROMPT_ROOM);
    (room >= MIN_NEW_CHARS).then_some(room)
}
/// The user turn after which the first digest is due.
pub const FIRST_TURN: usize = 2;
/// How many turns pass between two digests.
pub const EVERY: usize = 3;
/// The fewest characters of history added since the last digest.
pub const MIN_NEW_CHARS: usize = 800;
/// The most characters of history one digest request carries.
pub const INPUT_CAP: usize = 24_000;
const TOO_LONG: &str = "the answer was too long";
/// What a failed run says, before the reason.
pub const NOT_SAVED: &str = "memory: summary not saved: ";

/// The bookkeeping of the digest of one conversation.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Digest {
    /// User turns sent.
    turns: usize,
    /// The turn count at which the next digest is due; 0 before the first.
    due: usize,
    /// Characters of sendable history at the last digest.
    seen: usize,
    run: Option<String>,
    /// The daemon lists the model of the next or running digest as remote:
    /// its name alone does not say so (`guard::is_cloud`).
    remote: bool,
    /// The cadence the run in flight commits when it keeps a summary: a
    /// cancelled or failed run spends none.
    next: (usize, usize),
    /// The last text kept: the next run updates it instead of starting over.
    last: Option<String>,
    /// The text a run kept and nobody took yet.
    fresh: Option<String>,
    /// The lines already shown in this chat.
    said: Vec<String>,
    /// The most bytes the run in flight may collect.
    cap: usize,
    /// Another chat uses the local server the digest would go to.
    busy: bool,
    /// The window in tokens of the engine the digest goes to, when known.
    window: Option<usize>,
}

impl Digest {
    /// A send went out.
    pub(super) fn sent(&mut self) {
        self.turns += 1;
    }

    /// A newer turn supersedes the run in flight.
    pub(super) fn cancel(&mut self) {
        self.run = None;
    }

    /// A different conversation: nothing of the old one may reach it.
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn running(&self) -> bool {
        self.run.is_some()
    }
}

/// The line for a run that failed: one per reason per chat.
fn reason_of(error: &ChatError) -> String {
    match error {
        ChatError::Interrupted => "the engine stopped before it finished".to_owned(),
        ChatError::Truncated => TOO_LONG.to_owned(),
        ChatError::Failed(why) | ChatError::Jail(why) => {
            let why: String = clean(why).chars().take(120).collect();
            if why.trim().is_empty() {
                "the engine reported a problem".to_owned()
            } else {
                why
            }
        }
    }
}

impl ChatState {
    /// Starts a digest run when one is due: the second user turn, then every
    /// third, with at least 800 new characters, an idle pane and a known
    /// project memory. A local server also needs to be free and to have a known
    /// window the request fits in. `None` otherwise: a skip that depends on
    /// the server keeps the cadence and says why once per chat.
    pub fn begin_digest(&mut self, availability: &Availability) -> Option<(u64, ChatRequest)> {
        let Availability::Ready { engine, model } = availability else {
            return None;
        };
        if self.phase != Phase::Idle
            || self.closing
            || self.summarizing.is_some()
            || self.compaction.running()
            || self.digest.running()
            || self.digest.turns < self.digest.due.max(FIRST_TURN)
            || !self.queued.is_empty()
            || self.orch_continue.is_some()
            || self.memory_local_root_missing()
            || self.local_approved()
            || self.local_rolled()
        {
            return None;
        }
        let mode = match mode_of(engine, model.as_deref())? {
            _ if self.digest.remote => Mode::Cloud,
            mode => mode,
        };
        let all: Vec<&super::Msg> = self.messages().collect();
        let (_, history) = super::sendable_history(&all);
        let total: usize = history.iter().map(|m| m.content.chars().count()).sum();
        if total.saturating_sub(self.digest.seen) < MIN_NEW_CHARS {
            return None;
        }
        // Redacted before the cap, so a secret is not split by it.
        let redacted: Vec<ChatMessage> = history
            .into_iter()
            .map(|m| ChatMessage {
                role: m.role,
                content: redact(&clean(&m.content))
                    .text
                    .chars()
                    .take(MESSAGE_CAP)
                    .collect(),
            })
            .collect();
        let previous = self.digest.last.clone().unwrap_or_default();
        let (input, output) = match mode {
            Mode::Cloud => (INPUT_CAP, COLLECT_CAP),
            Mode::Local => (LOCAL_INPUT_CAP, LOCAL_OUTPUT_CAP),
        };
        if mode == Mode::Local && self.digest.busy {
            self.say_not_saved("the local server is busy".to_owned());
            return None;
        }
        let room = room_for(history_chars(engine).min(input), previous.chars().count())?;
        let mut transcript = String::new();
        for message in build_context(&redacted, room).messages {
            let who = if message.role == Role::User {
                "User"
            } else {
                "Assistant"
            };
            transcript.push_str(&format!("{who}: {}\n", neutralize(message.content)));
        }
        let mut content = String::new();
        if !previous.is_empty() {
            content.push_str(&format!(
                "<previous-summary>\n{}\n</previous-summary>\n",
                neutralize(clean(&previous))
            ));
        }
        content.push_str(&format!(
            "<conversation>\n{transcript}</conversation>\n\n{INSTRUCTION}"
        ));
        if mode == Mode::Local && !self.fits_window(&content) {
            return None;
        }
        self.turn += 1;
        self.digest.next = (self.digest.turns + EVERY, total);
        self.digest.run = Some(String::new());
        self.digest.cap = output;
        self.side_run = Some(SideRun::new("memory digest", engine, model.as_deref()));
        Some((
            self.turn,
            ChatRequest {
                local_only: None,
                connectors: None,
                drive_grant: None,
                cache: Default::default(),
                families: crate::core::ai::tools::registry::FamilySet::LEGACY,
                engine: engine.clone(),
                model: model.clone(),
                system: DIGEST_PROMPT.trim_end().to_owned(),
                memory: None,
                tools: Tools::Off,
                messages: vec![ChatMessage {
                    role: Role::User,
                    content,
                }],
                ollama: Default::default(),
                github_read: false,
                shell_blocked: false,
                typed: Vec::new(),
                cloud: None,
            },
        ))
    }

    /// Whether the request fits the window of the engine it goes to; says why
    /// once per chat when it does not. An unknown window is a skip.
    fn fits_window(&mut self, content: &str) -> bool {
        let Some(window) = self.digest.window.filter(|&w| w > 0) else {
            self.say_not_saved("the model window is unknown".to_owned());
            return false;
        };
        // Worst case for a small model's tokenizer: two characters a token.
        let chars = DIGEST_PROMPT.chars().count() + content.chars().count();
        let need = chars.div_ceil(2) + LOCAL_OUTPUT_TOKENS;
        if need > window {
            self.say_not_saved("the digest does not fit the model window".to_owned());
        }
        need <= window
    }

    /// Whether a turn, a compaction or a digest of this chat is on `engine`.
    pub fn uses_engine(&self, engine: &str) -> bool {
        let side = self.compaction_target().map(|(e, _)| e);
        (self.phase != Phase::Idle && self.in_flight_target().0 == engine) || side == Some(engine)
    }

    /// A send went to `engine`: a local digest of this chat on it is dropped
    /// like a send drops it, so the user's turn never queues behind it. The
    /// cadence stands and it is tried again at the next idle turn.
    pub fn stop_local_digest_on(&mut self, engine: &str) -> bool {
        let local = self.side_run.as_ref().is_some_and(|run| {
            !self.digest.remote
                && run.engine() == engine
                && mode_of(engine, run.model()) == Some(Mode::Local)
        });
        local && self.stop_digest()
    }

    /// The window in tokens of the engine the next digest goes to.
    pub fn set_digest_window(&mut self, window: Option<usize>) {
        self.digest.window = window;
    }

    /// Whether the model the next digest goes to leaves the machine by the
    /// daemon's listing, whatever it is called.
    pub fn set_digest_remote(&mut self, remote: bool) {
        self.digest.remote = remote;
    }

    /// Whether another chat holds the local server the digest would use.
    pub fn set_server_busy(&mut self, busy: bool) {
        self.digest.busy = busy;
    }

    /// The pane is closing: a run in flight is dropped, without a save and
    /// without a line, and the engine is not waited for. `true` when there
    /// was one. What an earlier run kept is saved already.
    pub fn stop_digest(&mut self) -> bool {
        if !self.digest.running() {
            return false;
        }
        self.digest.cancel();
        self.end_side_run(true);
        self.turn += 1;
        true
    }

    /// The engine and turn belong to the digest run in flight.
    pub fn is_digest_turn(&self, turn: u64) -> bool {
        turn == self.turn && self.digest.running()
    }

    /// The text a run kept, once.
    pub fn take_fresh_digest(&mut self) -> Option<String> {
        self.digest.fresh.take()
    }

    /// One event of the run: text is collected and kept when the run ends
    /// well. Any other end shows one line per reason per chat.
    pub fn apply_digest(&mut self, event: StreamEvent) -> Follow {
        match event {
            StreamEvent::Delta(text) => {
                let Some(run) = self.digest.run.as_mut() else {
                    return Follow::Nothing;
                };
                if run.len() + text.len() > self.digest.cap {
                    self.fail_digest(TOO_LONG.to_owned());
                    // Anything the engine still sends belongs to a turn nobody awaits.
                    self.turn += 1;
                    return Follow::CancelEngine;
                }
                run.push_str(&text);
            }
            StreamEvent::Done(Finish::Length) => self.fail_digest(TOO_LONG.to_owned()),
            StreamEvent::Done(_) => self.keep_digest(),
            StreamEvent::Error(error) => self.fail_digest(reason_of(&error)),
            StreamEvent::Usage(usage) => {
                if self.digest.running()
                    && let Some(run) = self.side_run.as_mut()
                {
                    run.add(*usage);
                }
            }
            StreamEvent::Slow
            | StreamEvent::Reading
            | StreamEvent::Notice(_)
            | StreamEvent::ThinkingDelta(_)
            | StreamEvent::ToolCall { .. }
            | StreamEvent::ToolResult { .. }
            | StreamEvent::UsageSoFar(_)
            | StreamEvent::ExternalTools(..)
            | StreamEvent::Masked { .. }
            | StreamEvent::ToolLive { .. }
            | StreamEvent::ToolEnded { .. }
            | StreamEvent::GithubStarted
            | StreamEvent::NoteTaken(_) => {}
        }
        Follow::Nothing
    }

    /// The run ended well: its text, cleaned and redacted, waits for the app.
    fn keep_digest(&mut self) {
        let Some(text) = self.digest.run.take() else {
            return;
        };
        self.end_side_run(false);
        let text = redact(&clean(&text)).text;
        if text.trim().is_empty() {
            return self.fail_digest("the model sent no summary".to_owned());
        }
        (self.digest.due, self.digest.seen) = self.digest.next;
        // A summary was kept: a failure that comes back is worth saying again.
        self.digest.said.retain(|line| !line.starts_with(NOT_SAVED));
        self.digest.last = Some(cut_at_line(text.trim(), PREVIOUS_CAP));
        self.digest.fresh = Some(text.trim().to_owned());
    }

    fn fail_digest(&mut self, reason: String) {
        self.digest.run = None;
        self.end_side_run(true);
        // A failure waits as long as a success would: a down engine is not
        // called on every turn. A cancel by a send keeps the cadence.
        self.digest.due = self.digest.turns + EVERY;
        self.say_not_saved(reason);
    }

    fn say_not_saved(&mut self, reason: String) {
        self.say_once(format!("{NOT_SAVED}{reason}"));
    }

    /// Shows `line` once per chat: a digest repeats itself, its lines must not.
    pub fn say_once(&mut self, line: String) {
        if !self.digest.said.contains(&line) {
            self.digest.said.push(line.clone());
            self.push_system(line);
        }
    }
}
