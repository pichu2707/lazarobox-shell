//! Incremental decoders for the two server stream formats: Ollama NDJSON and
//! OpenAI-style SSE. Pure: bytes in, `StreamEvent`s out, whatever the chunking.
//!
//! Deltas leave raw: the app feeds them to the stateful sanitizer, which has to
//! see them in order. Error text is sanitized and capped here, because it is
//! built from one whole line.

use serde_json::{Value, json};

use super::engine::{ChatError, Finish, StreamEvent};
use super::usage::{TurnUsage, count, model_id};
use crate::core::ai::{
    sanitize::clean,
    tools::{
        Call, ToolError, mcp::has_duplicate_keys, parse_call_in, registry::FamilySet,
        servers::Qualified,
    },
};

/// Line cap for server decoders, in bytes.
pub const SERVER_LINE_CAP: usize = 1 << 20;
/// Line cap for CLI decoders: the final `result` event repeats the answer.
pub const CLI_LINE_CAP: usize = 2 << 20;
/// Longest server error message kept, in characters.
pub const ERROR_CAP: usize = 200;

/// Turns bytes into events, one chunk at a time.
pub trait StreamDecoder {
    fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent>;
    /// The stream ended: flushes what is pending, and reports a stream that
    /// never said it was done.
    fn finish(&mut self) -> Vec<StreamEvent>;
    /// The engine is at a pause where it reads queued input: it started a
    /// tool call whose result has not come back yet. Only a wired claude says
    /// so (chat-turn-input).
    fn pausing(&self) -> bool {
        false
    }
}

/// A decoder that also collects the tool calls of a reply.
pub trait ToolCalls {
    /// The calls of the reply, in order, after a clean end; the decoder
    /// forgets them. Empty before the end, after an error and after a
    /// truncated stream.
    fn take_calls(&mut self) -> Vec<ToolRequest>;
}

/// Splits bytes into lines at `\n`, dropping a trailing `\r`. A line over the
/// cap is reported once and the buffer is dropped.
pub(crate) struct Lines {
    buf: Vec<u8>,
    /// Leading bytes of `buf` already known to hold no newline.
    scanned: usize,
    cap: usize,
}

/// A line was longer than the cap.
pub(crate) struct TooLong;

impl Lines {
    pub(crate) fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            scanned: 0,
            cap,
        }
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Result<Vec<u8>, TooLong>> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        let mut start = 0;
        let mut from = self.scanned;
        while let Some(i) = self.buf[from..].iter().position(|&b| b == b'\n') {
            let line = trim_cr(&self.buf[start..from + i]);
            if line.len() > self.cap {
                self.buf.clear();
                self.scanned = 0;
                out.push(Err(TooLong));
                return out;
            }
            out.push(Ok(line.to_vec()));
            start = from + i + 1;
            from = start;
        }
        self.buf.drain(..start);
        self.scanned = self.buf.len();
        // One byte of slack for a `\r` whose `\n` has not arrived yet, so the
        // verdict never depends on where the chunks were cut.
        if self.buf.len() > self.cap + 1 {
            self.buf.clear();
            self.scanned = 0;
            out.push(Err(TooLong));
        }
        out
    }

    /// The last line, when the stream ended without a newline.
    pub(crate) fn rest(&mut self) -> Result<Vec<u8>, TooLong> {
        self.scanned = 0;
        let buf = std::mem::take(&mut self.buf);
        let line = trim_cr(&buf);
        if line.len() > self.cap {
            Err(TooLong)
        } else {
            Ok(line.to_vec())
        }
    }
}

fn trim_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

pub(super) fn too_long() -> StreamEvent {
    StreamEvent::Error(ChatError::Failed("stream line over the size limit".into()))
}

pub(super) fn malformed() -> StreamEvent {
    StreamEvent::Error(ChatError::Failed("malformed stream data".into()))
}

/// Appends `events` to `out` up to and including the first final one, which
/// also ends the stream.
pub(super) fn emit(ended: &mut bool, out: &mut Vec<StreamEvent>, events: Vec<StreamEvent>) {
    for event in events {
        let last = matches!(event, StreamEvent::Done(_) | StreamEvent::Error(_));
        out.push(event);
        if last {
            *ended = true;
            return;
        }
    }
}

pub(super) fn finish_with(ended: &mut bool, mut out: Vec<StreamEvent>) -> Vec<StreamEvent> {
    if !*ended {
        *ended = true;
        out.push(StreamEvent::Error(ChatError::Interrupted));
    }
    out
}

/// The plumbing the four CLI decoders share: JSONL lines in, events out. An
/// engine gives its line buffer and `ended` flag (`state`) and maps one line to
/// events (`line`); buffering, the end of the stream and the line cap are here.
pub(super) trait JsonlDecoder {
    fn state(&mut self) -> (&mut Lines, &mut bool);

    /// Events of one line (one not over the cap).
    fn decode_line(&mut self, line: &[u8]) -> Vec<StreamEvent>;

    fn lines_events(&mut self, lines: Vec<Result<Vec<u8>, TooLong>>) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        for line in lines {
            if *self.state().1 {
                break;
            }
            let events = line.map_or_else(|TooLong| vec![too_long()], |l| self.decode_line(&l));
            emit(self.state().1, &mut out, events);
        }
        out
    }

    /// For `StreamDecoder::feed`: nothing once the stream ended.
    fn feed_lines(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        if *self.state().1 {
            return Vec::new();
        }
        let lines = self.state().0.feed(bytes);
        self.lines_events(lines)
    }

    /// For `StreamDecoder::finish`: the last line, when it has no newline.
    fn finish_lines(&mut self) -> Vec<StreamEvent> {
        if *self.state().1 {
            return Vec::new();
        }
        let rest = self.state().0.rest();
        self.lines_events(vec![rest])
    }
}

/// The JSON object of a line. Only a line that starts like one is an event:
/// anything else (a warning a wrapper or runtime prints on stdout) is noise,
/// and an object that does not parse is `malformed`. `Err` holds the events
/// to return.
pub(super) fn json_object(line: &[u8]) -> Result<Value, Vec<StreamEvent>> {
    if line.trim_ascii_start().first() != Some(&b'{') {
        return Err(vec![]);
    }
    serde_json::from_str(&String::from_utf8_lossy(line)).map_err(|_| vec![malformed()])
}

fn finish_reason(reason: Option<&str>) -> Finish {
    if reason == Some("length") {
        Finish::Length
    } else {
        Finish::Stop
    }
}

/// The error an engine reported in `value`, if any: `{"error":"..."}` or
/// `{"error":{"message":"..."}}`, flattened to one line and capped. Only a
/// non-empty string or an object counts; `null`, `false`, `""` and numbers
/// are values some servers send on healthy chunks.
fn server_error(value: &Value) -> Option<StreamEvent> {
    let error = value.get("error")?;
    let text = match error {
        Value::String(s) if !s.is_empty() => s.as_str(),
        Value::Object(_) => error.get("message").and_then(Value::as_str).unwrap_or(""),
        _ => return None,
    };
    let message = error_message(text);
    Some(StreamEvent::Error(ChatError::Failed(message)))
}

/// An engine's error text as one safe line: sanitized, whitespace collapsed,
/// at most `ERROR_CAP` characters, `engine error` when nothing is left.
pub(super) fn error_message(text: &str) -> String {
    // `clean` keeps `\n` and `\t`; both would let the text fake extra lines.
    let flat = clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
    let capped: String = flat.chars().take(ERROR_CAP).collect();
    let capped = capped.trim_end();
    if capped.is_empty() {
        "engine error".to_owned()
    } else {
        capped.to_owned()
    }
}

fn delta(text: Option<&str>) -> Option<StreamEvent> {
    text.filter(|t| !t.is_empty())
        .map(|t| StreamEvent::Delta(t.into()))
}

fn thinking(text: Option<&str>) -> Option<StreamEvent> {
    text.filter(|t| !t.is_empty())
        .map(|t| StreamEvent::ThinkingDelta(t.into()))
}

/// Nanoseconds to the nearest millisecond.
fn ns_to_ms(ns: u64) -> u64 {
    ns.saturating_add(500_000) / 1_000_000
}

/// What the final line of an Ollama reply says the turn used. Durations are
/// nanoseconds. Any `cost` field is ignored: a local engine has no dollars.
/// A line with no count is no data.
fn ollama_usage(line: &Value) -> Option<TurnUsage> {
    TurnUsage {
        input: count(&line["prompt_eval_count"]),
        output: count(&line["eval_count"]),
        duration_ms: count(&line["total_duration"]).map(|ns| ns / 1_000_000),
        prefill_ms: count(&line["prompt_eval_duration"]).map(ns_to_ms),
        load_ms: count(&line["load_duration"]).map(ns_to_ms),
        model: line["model"].as_str().and_then(model_id),
        ..TurnUsage::default()
    }
    .reported()
}

/// What the finish chunk of an OpenAI-style reply says the turn used: the
/// `timings` of llama.cpp (its `usage` chunk comes after the finish and is
/// lost), else a `usage` object. No dollars.
fn openai_usage(chunk: &Value) -> Option<TurnUsage> {
    let timings = &chunk["timings"];
    let usage = &chunk["usage"];
    let model = chunk["model"].as_str().and_then(model_id);
    let from_timings = TurnUsage {
        input: count(&timings["prompt_n"]),
        output: count(&timings["predicted_n"]),
        cache_read: count(&timings["cache_n"]),
        prefill_ms: timings["prompt_ms"]
            .as_f64()
            .filter(|ms| ms.is_finite() && *ms >= 0.0)
            .map(|ms| ms.round() as u64),
        duration_ms: match (
            timings["prompt_ms"].as_f64(),
            timings["predicted_ms"].as_f64(),
        ) {
            (Some(a), Some(b)) if (a + b).is_finite() && a + b >= 0.0 => {
                Some((a + b).round() as u64)
            }
            _ => None,
        },
        model: model.clone(),
        ..TurnUsage::default()
    };
    from_timings.reported().or_else(|| {
        TurnUsage {
            input: count(&usage["prompt_tokens"]),
            output: count(&usage["completion_tokens"]),
            model,
            ..TurnUsage::default()
        }
        .reported()
    })
}

/// Events of one Ollama line.
fn ndjson_line(line: &[u8]) -> Vec<StreamEvent> {
    ndjson_decode(line).0
}

/// Events of one Ollama line, and the line's JSON when it parsed and is not
/// an error. One parse feeds both, so events and tool calls cannot disagree.
fn ndjson_decode(line: &[u8]) -> (Vec<StreamEvent>, Option<Value>) {
    if line.iter().all(u8::is_ascii_whitespace) {
        return (vec![], None);
    }
    let Ok(value) = serde_json::from_str::<Value>(&String::from_utf8_lossy(line)) else {
        return (vec![malformed()], None);
    };
    if let Some(error) = server_error(&value) {
        return (vec![error], None);
    }
    // Reasoning first: Ollama sends `thinking` next to an empty `content`, and
    // a line holding both reads in that order.
    let message = &value["message"];
    let mut events: Vec<StreamEvent> = thinking(message["thinking"].as_str())
        .into_iter()
        .chain(delta(message["content"].as_str()))
        .collect();
    if value["done"].as_bool() == Some(true) {
        events.extend(ollama_usage(&value).map(StreamEvent::usage));
        events.push(StreamEvent::Done(finish_reason(
            value["done_reason"].as_str(),
        )));
    }
    (events, Some(value))
}

/// Events of one SSE `data` payload, and its JSON when it parsed and is not an
/// error. One parse feeds both, so events and tool calls cannot disagree.
fn sse_decode(data: &[u8]) -> (Vec<StreamEvent>, Option<Value>) {
    if data.trim_ascii() == b"[DONE]" {
        return (vec![StreamEvent::Done(Finish::Stop)], None);
    }
    let Ok(value) = serde_json::from_str::<Value>(&String::from_utf8_lossy(data)) else {
        return (vec![malformed()], None);
    };
    if let Some(error) = server_error(&value) {
        return (vec![error], None);
    }
    let choice = &value["choices"][0];
    let mut events: Vec<StreamEvent> = delta(choice["delta"]["content"].as_str())
        .into_iter()
        .collect();
    if let Some(reason) = choice["finish_reason"].as_str() {
        events.extend(openai_usage(&value).map(StreamEvent::usage));
        events.push(StreamEvent::Done(finish_reason(Some(reason))));
    }
    (events, Some(value))
}

/// Decodes Ollama `/api/chat` replies, one JSON object per line.
pub struct NdjsonSplitter {
    lines: Lines,
    ended: bool,
}

impl NdjsonSplitter {
    pub fn new(line_cap: usize) -> Self {
        Self {
            lines: Lines::new(line_cap),
            ended: false,
        }
    }

    pub fn server() -> Self {
        Self::new(SERVER_LINE_CAP)
    }
}

impl StreamDecoder for NdjsonSplitter {
    fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        for line in self.lines.feed(bytes) {
            let events = line.map_or_else(|TooLong| vec![too_long()], |l| ndjson_line(&l));
            emit(&mut self.ended, &mut out, events);
            if self.ended {
                break;
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.ended {
            let events = self
                .lines
                .rest()
                .map_or_else(|TooLong| vec![too_long()], |l| ndjson_line(&l));
            emit(&mut self.ended, &mut out, events);
        }
        finish_with(&mut self.ended, out)
    }
}

/// The most tool calls kept from one reply, over all its lines. One more
/// request may follow: the error that stands for the rest.
pub const MAX_CALLS: usize = 16;
/// The longest tool name or call id echoed back, in characters.
pub const MAX_NAME_ECHO: usize = 64;

/// Why a call was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallError {
    Invalid(ToolError),
    /// The reply held more than [`MAX_CALLS`] calls; this one stands for all
    /// the extra ones.
    TooMany,
}

/// One tool call a model asked for, as the server sent it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ToolRequest {
    /// At most [`MAX_NAME_ECHO`] characters; `unknown` when empty.
    pub name: String,
    /// The `id` the server sent, to echo as `tool_call_id`.
    pub id: Option<String>,
    /// The `function.index` the server sent.
    pub index: Option<u64>,
    /// The arguments to echo back in the follow-up. `{}` for any refused
    /// call, so a huge argument never travels back.
    pub arguments: Value,
    /// The validated call, or why it was refused. A refused call still gets a
    /// tool message, so the model sees the error.
    pub call: Result<Call, CallError>,
}

fn echo(text: &str) -> String {
    text.chars().take(MAX_NAME_ECHO).collect()
}

fn refused(error: CallError) -> ToolRequest {
    ToolRequest {
        name: "unknown".into(),
        id: None,
        index: None,
        arguments: json!({}),
        call: Err(error),
    }
}

/// One entry of `message.tool_calls[]`. `arguments` is an object on current
/// servers; a JSON string is also accepted, and anything else (or bad JSON)
/// is refused for that call alone.
fn tool_call(entry: &Value, external: &Qualified, families: FamilySet) -> ToolRequest {
    let function = &entry["function"];
    let name = function["name"].as_str().unwrap_or("");
    let raw = match &function["arguments"] {
        // A repeated key would collapse to the last one in a `Value`, so the
        // raw text is checked, but only once it parsed (the scanner expects
        // JSON). Both failures are refused like bad JSON.
        Value::String(text) => match serde_json::from_str(text) {
            Ok(value) if !has_duplicate_keys(text) => value,
            _ => Value::Null,
        },
        other => other.clone(),
    };
    let call = parse_call_in(name, &raw, external, families).map_err(CallError::Invalid);
    let arguments = if call.is_ok() { raw } else { json!({}) };
    ToolRequest {
        name: if name.is_empty() {
            "unknown".into()
        } else {
            echo(name)
        },
        id: entry["id"].as_str().map(echo),
        index: function["index"].as_u64(),
        arguments,
        call,
    }
}

/// [`NdjsonSplitter`] that also collects the tool calls of the reply. Text,
/// thinking, errors and the end of the stream decode exactly as before: the
/// calls ride beside the events.
///
/// [`Self::take_calls`] releases them only after a clean end: a `done` line
/// with no error before it. A truncated or failed stream yields none, so a
/// half-read reply never runs a tool.
pub struct OllamaToolDecoder {
    lines: Lines,
    ended: bool,
    clean: bool,
    overflowed: bool,
    calls: Vec<ToolRequest>,
    /// The user-server tools of the turn, which a call may name.
    external: Qualified,
    /// The built-ins a call may name: what the request offered.
    families: FamilySet,
}

impl OllamaToolDecoder {
    pub fn new(line_cap: usize) -> Self {
        Self {
            lines: Lines::new(line_cap),
            ended: false,
            clean: false,
            overflowed: false,
            calls: Vec::new(),
            external: Qualified::default(),
            families: FamilySet::LEGACY,
        }
    }

    pub fn server() -> Self {
        Self::new(SERVER_LINE_CAP)
    }

    /// A server decoder that also accepts the qualified names of `external`.
    pub fn server_with(external: Qualified) -> Self {
        Self {
            external,
            ..Self::server()
        }
    }

    /// This decoder with the built-ins of `families` callable (the default is
    /// [`FamilySet::LEGACY`]). A built-in outside it is an unknown tool.
    pub fn with_families(mut self, families: FamilySet) -> Self {
        self.families = families;
        self
    }

    /// The calls of the reply, in order, after a clean end; the decoder
    /// forgets them. Empty before the end, after an error and after a
    /// truncated stream.
    pub fn take_calls(&mut self) -> Vec<ToolRequest> {
        if self.clean {
            std::mem::take(&mut self.calls)
        } else {
            Vec::new()
        }
    }

    fn collect(&mut self, value: &Value) {
        let Some(list) = value["message"]["tool_calls"].as_array() else {
            return;
        };
        let room = MAX_CALLS.saturating_sub(self.calls.len());
        self.calls.extend(
            list.iter()
                .take(room)
                .map(|e| tool_call(e, &self.external, self.families)),
        );
        if list.len() > room && !self.overflowed {
            self.overflowed = true;
            self.calls.push(refused(CallError::TooMany));
        }
    }

    fn line(&mut self, line: Result<Vec<u8>, TooLong>) -> Vec<StreamEvent> {
        let (events, value) =
            line.map_or_else(|TooLong| (vec![too_long()], None), |l| ndjson_decode(&l));
        if let Some(value) = value {
            self.collect(&value);
        }
        for event in &events {
            match event {
                StreamEvent::Done(_) => self.clean = true,
                StreamEvent::Error(_) => self.clean = false,
                _ => {}
            }
        }
        events
    }
}

impl ToolCalls for OllamaToolDecoder {
    fn take_calls(&mut self) -> Vec<ToolRequest> {
        Self::take_calls(self)
    }
}

impl StreamDecoder for OllamaToolDecoder {
    fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        for line in self.lines.feed(bytes) {
            let events = self.line(line);
            emit(&mut self.ended, &mut out, events);
            if self.ended {
                break;
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.ended {
            let rest = self.lines.rest();
            let events = self.line(rest);
            emit(&mut self.ended, &mut out, events);
        }
        if !self.ended {
            self.clean = false;
        }
        finish_with(&mut self.ended, out)
    }
}

/// Decodes OpenAI-compatible `/v1/chat/completions` replies (SSE).
pub struct SseParser {
    lines: Lines,
    /// The `data` lines of the event being read, joined by `\n`.
    data: Option<Vec<u8>>,
    cap: usize,
    ended: bool,
    /// Collects `delta.tool_calls`; `None` for a text-only stream.
    calls: Option<openai::Calls>,
}

impl SseParser {
    pub fn new(event_cap: usize) -> Self {
        Self {
            lines: Lines::new(event_cap),
            data: None,
            cap: event_cap,
            ended: false,
            calls: None,
        }
    }

    pub fn server() -> Self {
        Self::new(SERVER_LINE_CAP)
    }

    /// Reads one line; a blank one dispatches the event.
    fn line(&mut self, line: &[u8]) -> Vec<StreamEvent> {
        if line.is_empty() {
            return self.dispatch();
        }
        let (field, value) = match line.iter().position(|&b| b == b':') {
            Some(0) => return vec![],
            Some(i) => (&line[..i], &line[i + 1..]),
            None => (line, &line[line.len()..]),
        };
        if field == b"data" {
            let data = self.data.get_or_insert_with(Vec::new);
            if !data.is_empty() {
                data.push(b'\n');
            }
            data.extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
            if data.len() > self.cap {
                return vec![too_long()];
            }
        }
        vec![]
    }

    fn dispatch(&mut self) -> Vec<StreamEvent> {
        match self.data.take() {
            Some(data) if !data.is_empty() => {
                let (mut events, value) = sse_decode(&data);
                if let (Some(calls), Some(value)) = (self.calls.as_mut(), value) {
                    events.splice(..0, calls.collect(&value));
                }
                events
            }
            _ => vec![],
        }
    }
}

impl StreamDecoder for SseParser {
    fn feed(&mut self, bytes: &[u8]) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if self.ended {
            return out;
        }
        for line in self.lines.feed(bytes) {
            let events = match line {
                Ok(l) => self.line(&l),
                Err(TooLong) => vec![too_long()],
            };
            emit(&mut self.ended, &mut out, events);
            if self.ended {
                break;
            }
        }
        out
    }

    fn finish(&mut self) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        if !self.ended {
            let mut events = match self.lines.rest() {
                Ok(rest) => self.line(&rest),
                Err(TooLong) => vec![too_long()],
            };
            if events.is_empty() {
                events = self.dispatch();
            }
            emit(&mut self.ended, &mut out, events);
        }
        finish_with(&mut self.ended, out)
    }
}

mod openai;
pub use openai::OpenAiToolDecoder;

#[cfg(test)]
mod tests;
