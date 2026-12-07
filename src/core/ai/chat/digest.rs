//! The idle digest (chat-memory-local D7): while a conversation is idle, a
//! side run writes its summary note. It follows `begin_compaction`: it takes
//! no stream slot, a send supersedes it, and the request holds the sendable
//! history only (no reasoning, no system line, no memory block).
//!
//! In this slice it runs only on a cloud CLI engine: the policy for local
//! engines (small budget, busy server, window check) is a later slice.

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
    /// The cadence the run in flight commits when it keeps a summary: a
    /// cancelled or failed run spends none.
    next: (usize, usize),
    /// The last text kept: the next run updates it instead of starting over.
    last: Option<String>,
    /// The text a run kept and nobody took yet.
    fresh: Option<String>,
    /// The lines already shown in this chat.
    said: Vec<String>,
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
    /// project memory. `None` otherwise, and always for an engine that is not
    /// a cloud CLI (a later slice owns the local policy).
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
            || locality(engine) != Some(Locality::Cloud)
        {
            return None;
        }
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
        let room = room_for(
            history_chars(engine).min(INPUT_CAP),
            previous.chars().count(),
        )?;
        let mut transcript = String::new();
        for message in build_context(&redacted, room).messages {
            let who = if message.role == Role::User {
                "User"
            } else {
                "Assistant"
            };
            transcript.push_str(&format!("{who}: {}\n", neutralize(message.content)));
        }
        self.turn += 1;
        self.digest.next = (self.digest.turns + EVERY, total);
        self.digest.run = Some(String::new());
        self.side_run = Some(SideRun::new("memory digest", engine, model.as_deref()));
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
        Some((
            self.turn,
            ChatRequest {
                local_only: false,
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
            },
        ))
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
                if run.len() + text.len() > COLLECT_CAP {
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
            | StreamEvent::ExternalTools(_)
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
        self.digest.last = Some(text.trim().chars().take(PREVIOUS_CAP).collect());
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
