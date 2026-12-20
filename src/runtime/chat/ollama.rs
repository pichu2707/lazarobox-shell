//! The tool loop of the Ollama engine. Ollama has no CLI to run tools for it,
//! so lazarobox does: it sends the registry in `tools`, executes the calls of
//! each reply through the turn's [`Dispatch`] (the same host, approvals and
//! events as the MCP session of a CLI engine) and sends the results back, up
//! to [`max_rounds`] requests per turn.
//!
//! Tool messages live in the request bodies of one turn only: the turn's
//! events carry text and tool rows, so the history never sees them.

use std::{
    collections::HashSet,
    panic::AssertUnwindSafe,
    sync::{Arc, Mutex, PoisonError},
};

use futures::FutureExt;
use tokio::sync::mpsc;

use super::{TURN_CHANNEL, note_guard};

use crate::{
    core::ai::{
        chat::{
            ANSWER_CAP, REASONING_CAP,
            adapters::{
                ToolExchange, ToolRound, offered_names, ollama_round_body_with, openai_round_body,
            },
            budget::{CHARS_PER_TOKEN, PROMPT_SHARE},
            engine::{ChatError, ChatRequest, Finish, Role, StreamEvent, Tools},
            fit,
            leaked_thinking::{HOLD_CAP, LeakedThinking, Piece},
            model_profiles::{ModelProfile, PROFILES, profile_in},
            next_step, prompts, step_check,
            stream::{
                CallError, OllamaToolDecoder, OpenAiToolDecoder, StreamDecoder, ToolCalls,
                ToolRequest,
            },
            text_call,
            usage::{TurnUsage, UsageFold},
        },
        guard,
        tools::{
            mcp::refusal_text,
            registry::{Family, FamilySet},
            servers::Qualified,
        },
        window::{exceeded_line, parse_exceeded},
    },
    runtime::{
        loopback::{TOO_LONG, Timeouts, post_stream_with},
        mcp::Dispatch,
        tools::pending,
    },
};

/// Most requests of one turn. The calls of the last reply are not run: no
/// request would follow to use their results.
pub const MAX_ROUNDS: usize = 8;
/// Most requests of a turn once a coding-tools family is on: a coding turn
/// reads, searches and edits before it answers.
pub const CODING_ROUNDS: usize = 24;
/// The round limit of a turn offering `set`: the profile `row`'s when it sets
/// one, else [`CODING_ROUNDS`] when any coding family is on, else
/// [`MAX_ROUNDS`].
pub fn max_rounds(set: FamilySet, row: Option<&ModelProfile>) -> usize {
    let coding = [
        Family::Search,
        Family::Write,
        Family::Exec,
        Family::Git,
        Family::GitWrite,
    ];
    if let Some(rounds) = row.and_then(|row| row.rounds) {
        rounds
    } else if coding.into_iter().any(|family| set.contains(family)) {
        CODING_ROUNDS
    } else {
        MAX_ROUNDS
    }
}
/// The system line of a turn that hit the round limit.
pub const CAP_NOTICE: &str = "tool limit reached for this turn";
/// Most automatic continuations of a turn whose answer the model cut at its
/// output limit. The second cut ends the turn with [`LENGTH_NOTICE`].
pub const MAX_CONTINUATIONS: usize = 1;
/// What the model is asked after a cut answer.
pub const CONTINUE_PROMPT: &str = "Your answer was cut at the output limit. Continue exactly where you stopped, without repeating any text.";
/// The system line of a turn that asks the model to continue a cut answer.
pub const CONTINUE_NOTICE: &str = "answer cut by length: asking the model to continue";
/// The system line of a turn that ended cut by length with no continuation left.
pub const LENGTH_NOTICE: &str = "answer cut by length: switch model or raise the context window";
/// What a reply with more calls than [`MAX_CALLS`](crate::core::ai::chat::stream::MAX_CALLS)
/// is told about the extra ones.
pub(super) const TOO_MANY: &str = "too many tool calls in one reply";
/// Most bytes of tool results echoed back over one turn. Past it a result is
/// replaced by [`DROPPED`], so the request bodies stay bounded.
pub const RESULTS_CAP: usize = 256 * 1024;
/// What the model is told in place of a result over [`RESULTS_CAP`].
pub const DROPPED: &str = "result dropped: the tool output limit of this turn was reached";
/// What the model is told when a call panicked.
pub const FAILED: &str = "the tool failed";
/// How an Ollama reply that refused `tools` starts: the status, then the JSON
/// body, whose `error` says the model does not support tools.
const REJECTED: &str = "HTTP 400: ";
/// The line a pane gets once when its llama.cpp server refuses `tools` and the
/// turn goes on as text. The chat keeps one copy of a line per pane.
pub const NO_TOOLS_NOTICE: &str =
    "llama-server refused tools (start it with --jinja): answering as plain text";

/// The line a pane gets once when Ollama answers that the model has no tools and the turn
/// goes on as text. It never repeats the server message.
pub const OLLAMA_NO_TOOLS_NOTICE: &str =
    "Ollama says this model does not support tools: answering as plain text";

/// The wire a tool loop speaks: Ollama's own (`/api/chat`, NDJSON) or the
/// OpenAI chat-completions one (`/v1/chat/completions`, SSE) of llama.cpp.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    Ollama,
    OpenAi,
}

impl Profile {
    /// The path the requests of this wire go to.
    fn path(self) -> &'static str {
        match self {
            Profile::Ollama => "/api/chat",
            Profile::OpenAi => "/v1/chat/completions",
        }
    }

    /// Whether the error text of a reply says the server refused `tools`.
    /// Ollama answers a 400 whose JSON `error` says `does not support tools`
    /// (any case); any other 400 is a real error. llama-server answers a 4xx or 5xx whose
    /// message names the `--jinja` flag (recorded: 500 `tools param requires
    /// --jinja flag`); a template exception or any other 4xx/5xx is a real
    /// error. The status prefix keeps an in-stream error from matching.
    pub(super) fn rejected(self, text: &str) -> bool {
        match self {
            Profile::Ollama => text.strip_prefix(REJECTED).is_some_and(|body| {
                serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| v.get("error")?.as_str().map(str::to_lowercase))
                    .is_some_and(|error| error.contains("does not support tools"))
            }),
            Profile::OpenAi => {
                let lower = text.to_lowercase();
                (text.starts_with("HTTP 4") || text.starts_with("HTTP 5"))
                    && lower.contains("--jinja")
            }
        }
    }

    /// The line sent before the retry as text, if this wire says anything.
    pub(super) fn notice(self) -> Option<&'static str> {
        match self {
            Profile::Ollama => Some(OLLAMA_NO_TOOLS_NOTICE),
            Profile::OpenAi => Some(NO_TOOLS_NOTICE),
        }
    }

    /// The body of one request of this wire.
    fn body(
        self,
        request: &ChatRequest,
        rounds: &[ToolRound],
        tools: bool,
        row: Option<&ModelProfile>,
    ) -> Vec<u8> {
        match self {
            Profile::Ollama => ollama_round_body_with(request, rounds, tools, row),
            Profile::OpenAi => openai_round_body(request, rounds, tools),
        }
    }
}

tokio::task_local! {
    /// The dispatch of the tool session of the turn this task runs.
    pub static DISPATCH: Arc<dyn Dispatch>;
}

/// The dispatch of the turn the current task runs, if it offers tools.
pub fn current() -> Option<Arc<dyn Dispatch>> {
    DISPATCH.try_with(Arc::clone).ok()
}

/// The text the user queued while a turn runs, as the app last sent it
/// (chat-turn-input): the turn's tool loop takes it between two rounds.
/// Shared by the runtime, which replaces it, and the turn's task.
#[derive(Clone, Default, Debug)]
pub struct Notes(Arc<Mutex<Option<(String, usize)>>>);

impl Notes {
    /// The queue is now `text` (`None` when it is empty), the app having
    /// seen none of the turn's notes taken.
    #[cfg(test)]
    pub fn set(&self, text: Option<String>) {
        self.set_seen(text, 0);
    }

    /// The queue is now `text`, the app having seen `seen` of the turn's
    /// notes taken.
    pub fn set_seen(&self, text: Option<String>, seen: usize) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = text.map(|t| (t, seen));
    }

    /// Takes the queued text, leaving the slot empty.
    #[cfg(test)]
    pub fn take(&self) -> Option<String> {
        self.take_seen().map(|(text, _)| text)
    }

    /// Takes the queued text and how many notes the app had seen taken.
    pub fn take_seen(&self) -> Option<(String, usize)> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

tokio::task_local! {
    /// The queued text slot of the turn this task runs.
    pub static NOTES: Notes;
}

/// One turn with tools: rounds of request, reply and tool calls until the
/// model answers in text, the cap is hit or the turn fails. Ends with exactly
/// one `Done` or `Error` unless the receiver is gone. The total limit covers
/// every round together; a worker turn's pauses while it waits for the user.
pub async fn tool_turn(
    request: &ChatRequest,
    port: u16,
    dispatch: Arc<dyn Dispatch>,
    timeouts: &Timeouts,
    tx: &mpsc::Sender<StreamEvent>,
) {
    tool_turn_with(Profile::Ollama, request, port, dispatch, timeouts, tx).await;
}

/// [`tool_turn`] on the wire of `profile`.
pub async fn tool_turn_with(
    profile: Profile,
    request: &ChatRequest,
    port: u16,
    dispatch: Arc<dyn Dispatch>,
    timeouts: &Timeouts,
    tx: &mpsc::Sender<StreamEvent>,
) {
    tool_turn_with_window(profile, request, port, dispatch, timeouts, tx, None).await;
}

/// [`tool_turn_with`] with the server's context `window` in tokens, if known.
pub async fn tool_turn_with_window(
    profile: Profile,
    request: &ChatRequest,
    port: u16,
    dispatch: Arc<dyn Dispatch>,
    timeouts: &Timeouts,
    tx: &mpsc::Sender<StreamEvent>,
    window: Option<usize>,
) {
    let table = PROFILES;
    tool_turn_in(
        table, profile, request, port, dispatch, timeouts, tx, window,
    )
    .await;
}

/// [`tool_turn_with_window`] with the profile `table` given (tests pass their own).
#[allow(clippy::too_many_arguments)]
pub(super) async fn tool_turn_in(
    table: &[ModelProfile],
    profile: Profile,
    request: &ChatRequest,
    port: u16,
    dispatch: Arc<dyn Dispatch>,
    timeouts: &Timeouts,
    tx: &mpsc::Sender<StreamEvent>,
    window: Option<usize>,
) {
    let looped = rounds(
        table, profile, request, port, dispatch, timeouts, tx, window,
    );
    if pending::total_limit(timeouts.total, looped).await.is_err() {
        let _ = tx
            .send(StreamEvent::Error(ChatError::Failed(TOO_LONG.into())))
            .await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn rounds(
    table: &[ModelProfile],
    profile: Profile,
    request: &ChatRequest,
    port: u16,
    dispatch: Arc<dyn Dispatch>,
    timeouts: &Timeouts,
    tx: &mpsc::Sender<StreamEvent>,
    window: Option<usize>,
) {
    // The retry without tools must not describe tools: it keeps the original.
    let plain = request;
    let external = match &request.tools {
        Tools::On { external, .. } => (**external).clone(),
        Tools::Off => Qualified::default(),
    };
    // The Ollama wire only: llama.cpp keeps today's behaviour.
    let row = (profile == Profile::Ollama)
        .then(|| request.model.as_deref().and_then(|m| profile_in(table, m)))
        .flatten();
    let mut tooled = request.clone();
    tooled.system = prompts::with_tools(&plain.system, request.families);
    let mut used = 0;
    // The next text follows earlier text that did not end its line.
    let mut gap = false;
    let mut history: Vec<ToolRound> = Vec::new();
    // Decided per turn: a server without `--jinja` costs one refused request
    // every turn (the notice is deduped by the chat); a per-pane memory is a
    // follow-up.
    let mut offer = true;
    // A tool call written as text gets one reminder a turn (local-model-writes
    // D3); the text is never run.
    let offered = offered_names(&tooled);
    let mut text_call_reminded = false;
    // So does an answer that stops short: empty, or announcing a next step
    // without a call (#439), and one that claims or leaves undone a step the
    // tools do not show (the step check): they share one reminder.
    let mut reminded = false;
    let mut requests = 0;
    let mut continued = 0;
    let limit = max_rounds(request.families, row);
    // The usage of each request, folded into the one the turn reports.
    let mut usage = UsageFold::default();
    // Ollama's `num_ctx`, else the one given, else what a server reports.
    let mut window = request.ollama.num_ctx.or(window).filter(|&w| w > 0);
    // `(round, exchange)` of the results that are errors: never cut.
    let mut protected: HashSet<(usize, usize)> = HashSet::new();
    let mut retried = false;
    let mut originals = fit::Originals::default();
    // Notes the user queued that went into a request this turn, in order,
    // and the last one while its request has not been answered yet: it is
    // said taken only then, so one the model never saw stays queued.
    let mut sent_notes: Vec<String> = Vec::new();
    let mut unsaid: Option<String> = None;
    while requests < limit && !tx.is_closed() {
        let body_of = |history: &[ToolRound]| {
            if offer {
                profile.body(&tooled, history, true, row)
            } else {
                profile.body(plain, history, false, row)
            }
        };
        let mut body = body_of(&history);
        // Results are cut to the window, and the user told, before a request.
        if let Some(window) = window
            && !history.is_empty()
        {
            let tokens = prompt_tokens(&body);
            let allowed = window * PROMPT_SHARE / 100;
            if tokens > allowed {
                let need = (tokens - allowed) * CHARS_PER_TOKEN;
                if cut_results(&mut history, &protected, &mut originals, need, window, tx).await {
                    body = body_of(&history);
                }
                // Ollama cuts a prompt over its window without saying so;
                // llama-server answers with the error, which is handled below.
                let tokens = prompt_tokens(&body);
                if profile == Profile::Ollama && tokens > window {
                    report(tx, usage, true).await;
                    let line = exceeded_line(tokens, window, true);
                    let _ = tx.send(StreamEvent::Error(ChatError::Failed(line))).await;
                    return;
                }
            }
        }
        let path = profile.path();
        // A round after tool results may leak reasoning into its text.
        let hold = !history.is_empty();
        let mut reply = match profile {
            Profile::Ollama => {
                let decoder = OllamaToolDecoder::server_with(external.clone())
                    .with_families(request.families);
                round(timeouts, port, path, &body, gap, hold, decoder, tx).await
            }
            Profile::OpenAi => {
                let decoder = OpenAiToolDecoder::server_with(external.clone())
                    .with_families(request.families);
                round(timeouts, port, path, &body, gap, hold, decoder, tx).await
            }
        };
        // The model answered the request that carried the note: say it.
        let answered =
            matches!(reply.end, Some(Ok(_))) || !reply.text.is_empty() || !reply.calls.is_empty();
        if answered && let Some(note) = unsaid.take() {
            let _ = tx.send(StreamEvent::NoteTaken(note)).await;
        }
        // The server named its window: cut to it and retry, once.
        if let Some(Err(ChatError::Failed(text))) = &reply.end
            && let Some((needed, said)) = parse_exceeded(text)
        {
            window = Some(said);
            let over = needed.saturating_sub(said * PROMPT_SHARE / 100);
            let need = over * body.len() / needed;
            if !std::mem::replace(&mut retried, true)
                && cut_results(&mut history, &protected, &mut originals, need, said, tx).await
            {
                continue;
            }
        }
        let finish = match reply.end {
            Some(Ok(finish)) => finish,
            // A model that rejects `tools` is asked again as plain text,
            // once, and only before it took any: later it is an error. The
            // failed request produced no event, but llama.cpp says why.
            Some(Err(ChatError::Failed(text)))
                if offer && history.is_empty() && profile.rejected(&text) =>
            {
                offer = false;
                if let Some(line) = profile.notice() {
                    let _ = tx.send(StreamEvent::Notice(line.into())).await;
                }
                continue;
            }
            Some(Err(error)) => {
                usage.add(reply.usage.take());
                report(tx, usage, true).await;
                let _ = tx.send(StreamEvent::Error(error)).await;
                return;
            }
            // The receiver went away: nobody wants the rest.
            None => return,
        };
        requests += 1;
        retried = false;
        usage.add(reply.usage.take());
        // Without tools, whatever calls the reply holds are not run.
        if reply.calls.is_empty() || !offer {
            // An answer cut at the output limit is asked to go on, once; the
            // same step is never retried unchanged, and a second cut is said.
            if finish == Finish::Length {
                if continued < MAX_CONTINUATIONS && requests < limit {
                    // Also when the text is empty (the budget went on
                    // thinking): still one continuation, never more.
                    continued += 1;
                    tell(tx, &usage).await;
                    let _ = tx.send(StreamEvent::Notice(CONTINUE_NOTICE.into())).await;
                    // No `gap`: the cut may fall mid-sentence, so the
                    // continuation joins the text as it is.
                    history.push(ToolRound {
                        thinking: reply.thinking,
                        text: reply.text,
                        exchanges: Vec::new(),
                        nudge: Some(CONTINUE_PROMPT.to_owned()),
                    });
                    continue;
                }
                let _ = tx.send(StreamEvent::Notice(LENGTH_NOTICE.into())).await;
                report(tx, usage, true).await;
                let _ = tx.send(StreamEvent::Done(finish)).await;
                return;
            }
            let room = offer && requests < limit;
            // `reminders: false` gates the announced-step branch and the step
            // check only: an empty answer and a call written as text are
            // always reminded.
            let remind = row.is_none_or(|row| row.reminders);
            let written = (room && !text_call_reminded)
                .then(|| text_call::written_call(&reply.text, &offered))
                .flatten();
            let short = (room && !reminded)
                .then(|| {
                    next_step::go_on(&reply.text)
                        .filter(|_| remind || reply.text.trim().is_empty())
                        .map(|(notice, reminder)| (notice, reminder.to_owned()))
                        .or_else(|| {
                            if !remind {
                                return None;
                            }
                            let asked =
                                request.messages.iter().rev().find(|m| m.role == Role::User);
                            let shown = history.iter().flat_map(|round| &round.exchanges);
                            let said = asked.map_or("", |m| m.content.as_str());
                            step_check::check(said, &reply.text, shown, &offered)
                                .map(|missing| (missing.notice(), missing.reminder()))
                        })
                })
                .flatten();
            let reminder = match (written, short) {
                (Some(name), _) => {
                    text_call_reminded = true;
                    Some((text_call::TEXT_CALL_NOTICE, text_call::reminder(&name)))
                }
                (None, Some(short)) => {
                    reminded = true;
                    Some(short)
                }
                (None, None) => None,
            };
            let Some((notice, reminder)) = reminder else {
                report(tx, usage, false).await;
                let _ = tx.send(StreamEvent::Done(finish)).await;
                return;
            };
            tell(tx, &usage).await;
            let _ = tx.send(StreamEvent::Notice(notice.into())).await;
            if !reply.text.is_empty() {
                gap = !reply.text.ends_with('\n');
            }
            history.push(ToolRound {
                thinking: reply.thinking,
                text: reply.text,
                exchanges: Vec::new(),
                nudge: Some(reminder),
            });
            continue;
        }
        if requests == limit {
            break;
        }
        // Before the tools, which can wait for the user.
        tell(tx, &usage).await;
        let mut exchanges = Vec::new();
        for (n, call) in reply.calls.into_iter().enumerate() {
            let (done, failed) = exchange(call, &*dispatch, &mut used).await;
            if failed {
                protected.insert((history.len(), n));
            }
            exchanges.push(done);
        }
        if !reply.text.is_empty() {
            gap = !reply.text.ends_with('\n');
        }
        history.push(ToolRound {
            thinking: reply.thinking,
            text: reply.text,
            exchanges,
            nudge: None,
        });
        // What the user queued meanwhile goes after this round's results,
        // in the next request (chat-turn-input).
        if let Some((note, report)) = take_note(&mut history, &sent_notes, dispatch.cloud()) {
            sent_notes.push(note.clone());
            unsaid = Some(note);
            if report.secrets + report.personal > 0 {
                let _ = tx
                    .send(StreamEvent::Masked {
                        secrets: report.secrets,
                        personal: report.personal,
                    })
                    .await;
            }
        }
    }
    if !tx.is_closed() {
        report(tx, usage, true).await;
        let _ = tx.send(StreamEvent::Notice(CAP_NOTICE.into())).await;
        let _ = tx.send(StreamEvent::Done(Finish::Stop)).await;
    }
}

/// Takes the text the user queued for this task's turn, if any, into the
/// nudge of the last round: a user message after its tool results, after
/// any nudge it already had. The text taken, for the app. A snapshot that
/// still starts with notes already `sent` this turn (the app had not seen
/// them taken yet) gives only what follows them. On a cloud turn (E3) the
/// nudge carries the note masked; the text returned is the user's own, and how
/// what the mask took out of it.
fn take_note(
    history: &mut [ToolRound],
    sent: &[String],
    cloud: bool,
) -> Option<(String, guard::Report)> {
    let round = history.last_mut()?;
    let (note, seen) = NOTES.try_with(Notes::take_seen).ok().flatten()?;
    let note = unsent_part(&note, sent.get(seen..).unwrap_or_default())?;
    let (sendable, report) = guard::mask_text(&note, cloud, &mut guard::open(&note_guard(cloud)));
    round.nudge = Some(match round.nudge.take() {
        Some(nudge) => format!("{nudge}\n\n{sendable}"),
        None => sendable,
    });
    Some((note, report))
}

/// Sends the turn's usage, if any request reported some. It goes before the
/// final event: nothing after `Done` or `Error` is delivered. `cut` is a turn
/// that ended in an error or at the tool limit.
async fn report(tx: &mpsc::Sender<StreamEvent>, usage: UsageFold, cut: bool) {
    if let Some(total) = usage.finish(cut) {
        let _ = tx.send(StreamEvent::usage(total)).await;
    }
}

/// Says what the requests of the turn used so far: another one follows.
async fn tell(tx: &mpsc::Sender<StreamEvent>, usage: &UsageFold) {
    if let Some(event) = usage.so_far() {
        let _ = tx.send(event).await;
    }
}

/// Runs one call of a reply, or says why it was refused.
/// Whether the result is an error is the second half: such text is never cut.
async fn exchange(
    call: ToolRequest,
    dispatch: &dyn Dispatch,
    used: &mut usize,
) -> (ToolExchange, bool) {
    let mut failed = true;
    let mut result = match call.call {
        // A panic answers that call alone; the turn's task would end it.
        Ok(valid) => AssertUnwindSafe(async { dispatch.call(valid).await })
            .catch_unwind()
            .await
            .map_or_else(
                |_| FAILED.to_owned(),
                |outcome| {
                    failed = outcome.is_error;
                    outcome.text
                },
            ),
        Err(CallError::Invalid(error)) => refusal_text(error).to_owned(),
        Err(CallError::TooMany) => TOO_MANY.to_owned(),
    };
    if *used + result.len() > RESULTS_CAP {
        result = DROPPED.to_owned();
    } else {
        *used += result.len();
    }
    let exchange = ToolExchange {
        name: call.name,
        id: call.id,
        index: call.index,
        arguments: call.arguments,
        result,
    };
    (exchange, failed)
}

/// The tokens a request body weighs, estimated from the characters of its
/// strings (not its bytes or its escapes): a quarter token each, but a whole
/// one for a character of a script written without words (CJK, kana, hangul,
/// emoji). Every string counts, the tool schemas' names and descriptions
/// included; keys and punctuation do not.
pub(super) fn prompt_tokens(body: &[u8]) -> usize {
    fn chars(value: &serde_json::Value) -> usize {
        let weight = |c: char| {
            let wide = matches!(u32::from(c), 0x1100..=0x11FF | 0x2E80..=0xA4CF | 0xAC00..=0xD7AF
                | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF | 0x1F000..=0x1FAFF | 0x20000..=0x2FFFF);
            if wide { CHARS_PER_TOKEN } else { 1 }
        };
        match value {
            serde_json::Value::String(s) => s.chars().map(weight).sum(),
            serde_json::Value::Array(items) => items.iter().map(chars).sum(),
            serde_json::Value::Object(map) => map.values().map(chars).sum(),
            _ => 0,
        }
    }
    let text = serde_json::from_slice(body).map_or(body.len(), |v| chars(&v));
    text.div_ceil(CHARS_PER_TOKEN)
}

/// Cuts the results of `history` by `need` more characters to fit `window`,
/// telling the user; whether anything was cut.
async fn cut_results(
    history: &mut [ToolRound],
    protected: &HashSet<(usize, usize)>,
    originals: &mut fit::Originals,
    need: usize,
    window: usize,
    tx: &mpsc::Sender<StreamEvent>,
) -> bool {
    let cuts = fit::fit_results(history, protected, originals, need);
    if !cuts.is_empty() {
        let _ = tx
            .send(StreamEvent::Notice(fit::notice(window, &cuts)))
            .await;
    }
    !cuts.is_empty()
}

/// What one request brought back.
struct Reply {
    text: String,
    thinking: Option<String>,
    calls: Vec<ToolRequest>,
    /// What the request used, if its engine said.
    usage: Option<TurnUsage>,
    /// How the stream ended; `None` when the receiver went away first.
    end: Option<Result<Finish, ChatError>>,
}

/// One request. Text, reasoning and hints go on to `tx` as they arrive; the
/// end of the stream is held back, because a reply with tool calls is not the
/// end of the turn. `gap` puts a line break before the first text, to part it
/// from the text of the round before. What is kept to echo back is capped.
/// `hold` sorts reasoning leaked into the text ([`LeakedThinking`]).
#[allow(clippy::too_many_arguments)]
async fn round<D: StreamDecoder + ToolCalls + Send>(
    timeouts: &Timeouts,
    port: u16,
    path: &str,
    body: &[u8],
    gap: bool,
    hold: bool,
    mut decoder: D,
    tx: &mpsc::Sender<StreamEvent>,
) -> Reply {
    let (inner, mut events) = mpsc::channel(TURN_CHANNEL);
    let post = async {
        post_stream_with(
            timeouts,
            "127.0.0.1",
            port,
            path,
            body,
            &mut decoder,
            &inner,
        )
        .await;
        // The relay ends when the sender does.
        drop(inner);
    };
    let relay = async {
        let (mut text, mut thinking) = (String::new(), String::new());
        let mut end = None;
        let mut usage: Option<TurnUsage> = None;
        let mut gap = gap;
        let mut split = LeakedThinking::new(hold, HOLD_CAP);
        let mut sort = |piece: Piece, text: &mut String, thinking: &mut String| match piece {
            Piece::Answer(t) => {
                push_capped(text, &t, ANSWER_CAP);
                let lead = std::mem::take(&mut gap) && !t.is_empty();
                StreamEvent::Delta(if lead { format!("\n{t}") } else { t })
            }
            Piece::Reasoning(t) => {
                push_capped(thinking, &t, REASONING_CAP);
                StreamEvent::ThinkingDelta(t)
            }
        };
        while let Some(event) = events.recv().await {
            let out = match event {
                StreamEvent::Done(finish) => {
                    end = Some(Ok(finish));
                    continue;
                }
                StreamEvent::Error(error) => {
                    end = Some(Err(error));
                    continue;
                }
                // Held for the turn's fold, not forwarded: one goes out per turn.
                StreamEvent::Usage(u) => {
                    match usage.as_mut() {
                        Some(sum) => sum.merge(&u),
                        None => usage = Some(*u),
                    }
                    continue;
                }
                StreamEvent::Delta(t) => split.push(&t),
                StreamEvent::ThinkingDelta(t) => vec![Piece::Reasoning(t)],
                other => {
                    if tx.send(other).await.is_err() {
                        return (text, thinking, usage, None);
                    }
                    continue;
                }
            };
            for piece in out {
                let event = sort(piece, &mut text, &mut thinking);
                if tx.send(event).await.is_err() {
                    return (text, thinking, usage, None);
                }
            }
        }
        for piece in split.finish() {
            let event = sort(piece, &mut text, &mut thinking);
            if tx.send(event).await.is_err() {
                return (text, thinking, usage, None);
            }
        }
        (text, thinking, usage, end)
    };
    let ((), (text, thinking, usage, end)) = tokio::join!(post, relay);
    Reply {
        text,
        thinking: (!thinking.is_empty()).then_some(thinking),
        calls: decoder.take_calls(),
        usage,
        end,
    }
}

/// Appends as much of `part` as fits under `cap` bytes, cut on a character.
fn push_capped(buf: &mut String, part: &str, cap: usize) {
    let mut cut = part.len().min(cap.saturating_sub(buf.len()));
    while !part.is_char_boundary(cut) {
        cut -= 1;
    }
    buf.push_str(&part[..cut]);
}

/// What of `snapshot`, the joined queue, the model has not had: the queue
/// the app holds starts with the notes sent whose NoteTaken it has not seen
/// yet, `unseen`, unless the user took them back. None when nothing is new.
pub(super) fn unsent_part(snapshot: &str, unseen: &[String]) -> Option<String> {
    if unseen.is_empty() {
        return Some(snapshot.to_owned());
    }
    let delivered = unseen.join("\n\n");
    if snapshot == delivered {
        return None;
    }
    Some(
        snapshot
            .strip_prefix(&format!("{delivered}\n\n"))
            .unwrap_or(snapshot)
            .to_owned(),
    )
}
