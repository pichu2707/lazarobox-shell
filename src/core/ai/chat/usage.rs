//! What a turn used. Engine-reported only: counts, a timing and, when the
//! engine says so, dollars. A value the engine did not report is `None`,
//! never 0. No message text lives here.

use serde_json::Value;

use super::{engine::StreamEvent, usage_fmt::grouped};
use crate::core::ai::sanitize::clean;

/// Longest model id kept, in characters.
const MODEL_CAP: usize = 80;
/// Millionths of a dollar in a dollar.
const MICROS: f64 = 1_000_000.0;

/// Where a dollar figure comes from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CostSource {
    /// The engine's own list price for the turn.
    EngineList,
    /// A gateway that bills (reserved).
    Gateway,
}

impl CostSource {
    /// The id the store keeps.
    pub fn id(self) -> &'static str {
        match self {
            Self::EngineList => "engine_list",
            Self::Gateway => "gateway",
        }
    }
}

/// The usage of one turn, or of one request of it. Token buckets are
/// disjoint: `input` is the fresh prompt only, the cache has its own buckets
/// and `reasoning` is part of `output`.
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct TurnUsage {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    /// Millionths of a dollar, as the engine reported them.
    pub cost_micros: Option<u64>,
    pub cost_source: Option<CostSource>,
    pub duration_ms: Option<u64>,
    /// Wall time of the turn or run, from send to end. Measured by
    /// lazarobox, not reported by the engine: the one field that is not.
    pub wall_ms: Option<u64>,
    /// Time a local engine spent processing the prompt: low means the prompt
    /// cache was hit. Never set by a cloud engine.
    pub prefill_ms: Option<u64>,
    /// Time Ollama spent loading the model (its `load_duration`).
    pub load_ms: Option<u64>,
    /// A sanitized model id.
    pub model: Option<String>,
    /// Some of the turn is not in the sums: a request of it reported no
    /// usage, or the turn ended before its end.
    pub partial: bool,
    /// The engine reported more than one model (sub-agents, side models), so
    /// `model` names none of them.
    pub multi_model: bool,
}

/// Adds two optional counts: `None` only when neither side has one.
fn add(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(0).saturating_add(b.unwrap_or(0))),
    }
}

impl TurnUsage {
    /// Adds the usage of another request of the same turn. A field only one
    /// side reported keeps its value; a field neither reported stays `None`.
    /// A field gap is no data, not a partial turn: `partial` is about whole
    /// requests (see [`UsageFold`]).
    pub fn merge(&mut self, other: &TurnUsage) {
        self.partial |= other.partial;
        self.input = add(self.input, other.input);
        self.output = add(self.output, other.output);
        self.cache_read = add(self.cache_read, other.cache_read);
        self.cache_write = add(self.cache_write, other.cache_write);
        self.reasoning = add(self.reasoning, other.reasoning);
        self.cost_micros = add(self.cost_micros, other.cost_micros);
        self.duration_ms = add(self.duration_ms, other.duration_ms);
        self.wall_ms = self.wall_ms.max(other.wall_ms);
        // A sum over some of the requests would pair with the whole turn's
        // prompt tokens: it stays unknown unless every request gave one.
        self.prefill_ms = self
            .prefill_ms
            .zip(other.prefill_ms)
            .map(|(a, b)| a.saturating_add(b));
        self.load_ms = add(self.load_ms, other.load_ms);
        self.cost_source = self.cost_source.or(other.cost_source);
        self.multi_model |= other.multi_model
            || matches!((&self.model, &other.model), (Some(a), Some(b)) if a != b);
        if self.multi_model {
            self.model = None;
        } else if self.model.is_none() {
            self.model.clone_from(&other.model);
        }
    }

    /// Input plus output: `None` when either is missing (cache and reasoning
    /// are never added).
    pub fn total(&self) -> Option<u64> {
        Some(self.input?.saturating_add(self.output?))
    }

    /// Nothing was used: every count and the cost are 0 or missing. A failed
    /// request reports this, and it is not a turn worth a record.
    pub fn idle(&self) -> bool {
        [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.reasoning,
            self.cost_micros,
        ]
        .iter()
        .all(|v| v.unwrap_or(0) == 0)
    }

    /// This usage if it holds any count or cost, else `None`: an object with
    /// nothing reported is no data, not a record of `None`s.
    pub fn reported(self) -> Option<Self> {
        let any = [
            self.input,
            self.output,
            self.cache_read,
            self.cache_write,
            self.reasoning,
            self.cost_micros,
        ]
        .iter()
        .any(Option::is_some);
        any.then_some(self)
    }
}

/// The usage of one run, waiting for the store. `role` says what ran: `chat`,
/// `compaction`, `summary` or `worker`; a worker run also names the worker.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pending {
    pub role: &'static str,
    /// `<run>.<worker>` of a `worker` run: identifiers, never text.
    pub worker: Option<String>,
    pub engine: String,
    pub usage: TurnUsage,
}

/// What a compaction or summary run used so far. Their model calls are real
/// spend the chat turns do not show, so each ends as a row of its own.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SideRun {
    role: &'static str,
    engine: String,
    model: Option<String>,
    usage: Option<TurnUsage>,
}

impl SideRun {
    pub fn new(role: &'static str, engine: &str, model: Option<&str>) -> Self {
        Self {
            role,
            engine: engine.to_owned(),
            model: model.and_then(model_id),
            usage: None,
        }
    }

    /// The engine the run was sent to.
    pub fn engine(&self) -> &str {
        &self.engine
    }

    /// The model the run was sent to, when it named one.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// A `Usage` event of the run.
    pub fn add(&mut self, mut usage: TurnUsage) {
        if usage.model.is_none() && !usage.multi_model {
            usage.model.clone_from(&self.model);
        }
        match self.usage.as_mut() {
            Some(sum) => sum.merge(&usage),
            None => self.usage = Some(usage),
        }
    }

    /// The run ended; `cut` when it did not end well. `None` when it reported
    /// no usage: no data writes no row.
    pub fn end(self, cut: bool) -> Option<Pending> {
        let mut usage = self.usage?;
        usage.partial |= cut;
        Some(Pending {
            role: self.role,
            worker: None,
            engine: self.engine,
            usage,
        })
    }
}

/// Folds the requests of one turn into one value.
#[derive(Default)]
pub struct UsageFold {
    requests: usize,
    reported: usize,
    sum: Option<TurnUsage>,
}

impl UsageFold {
    /// One request ended, with its usage if it reported any.
    pub fn add(&mut self, usage: Option<TurnUsage>) {
        self.requests += 1;
        let Some(usage) = usage else { return };
        self.reported += 1;
        match self.sum.as_mut() {
            Some(sum) => sum.merge(&usage),
            None => self.sum = Some(usage),
        }
    }

    /// The event that says what the requests up to now used, if any did.
    pub fn so_far(&self) -> Option<StreamEvent> {
        let mut sum = self.sum.clone()?;
        sum.partial |= self.reported < self.requests;
        Some(StreamEvent::UsageSoFar(Box::new(sum)))
    }

    /// The turn's usage: `None` when no request reported any. It is partial
    /// when a request reported nothing, or when the turn was `cut` (an error
    /// or the tool limit) after usage had been reported.
    pub fn finish(self, cut: bool) -> Option<TurnUsage> {
        let mut sum = self.sum?;
        sum.partial |= cut || self.reported < self.requests;
        Some(sum)
    }
}

/// A whole, non-negative count. Anything else is no data.
pub fn count(value: &Value) -> Option<u64> {
    value.as_u64()
}

/// The fresh part of a prompt count that includes cached tokens. Saturating:
/// a cached count over the total is the engine's inconsistency, not a debt.
pub fn net_input(total: Option<u64>, cached: Option<u64>) -> Option<u64> {
    total.map(|t| t.saturating_sub(cached.unwrap_or(0)))
}

/// The note of a turn whose known total went over `limit` (thresholds, per
/// turn). A turn with no known total never triggers it.
pub fn turn_note(usage: &TurnUsage, limit: Option<u64>) -> Option<String> {
    let (total, limit) = (usage.total()?, limit?);
    (total > limit).then(|| {
        format!(
            "turn used {} tokens (limit {})",
            grouped(total),
            grouped(limit)
        )
    })
}

/// The note of a day whose known tokens reached `limit`.
pub fn day_tokens_note(today: Option<u64>, limit: Option<u64>) -> Option<String> {
    let (today, limit) = (today?, limit?);
    (today >= limit).then(|| {
        format!(
            "today's usage reached {} tokens (limit {})",
            grouped(today),
            grouped(limit)
        )
    })
}

/// The note of a day whose spend (millionths of a dollar, per-token engines
/// only: the caller sums them) reached `limit`. No spend never triggers it.
pub fn day_spend_note(spend: Option<u64>, limit: Option<u64>) -> Option<String> {
    let (spend, limit) = (spend.filter(|s| *s > 0)?, limit?);
    (spend >= limit).then(|| {
        let usd = super::usage_view::format_usd;
        format!(
            "today's spend reached {} (limit {})",
            usd(spend),
            usd(limit)
        )
    })
}

/// A dollar figure as millionths, rounded. Negative, non-finite, non-number
/// and out-of-range values are no data.
pub fn micros(value: &Value) -> Option<u64> {
    let usd = value.as_f64().filter(|v| v.is_finite() && *v >= 0.0)?;
    let scaled = (usd * MICROS).round();
    (scaled < u64::MAX as f64).then_some(scaled as u64)
}

/// A model id as one safe, short token. Empty is no data.
pub fn model_id(raw: &str) -> Option<String> {
    // A managed llama-server is named by its model file: keep the file stem,
    // never a path from the user's disk.
    let raw = if raw.starts_with(['/', '~']) || raw.contains('\\') || raw.ends_with(".gguf") {
        let name = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
        name.strip_suffix(".gguf").unwrap_or(name)
    } else {
        raw
    };
    let id: String = clean(raw).trim().chars().take(MODEL_CAP).collect();
    (!id.is_empty()).then_some(id)
}

#[cfg(test)]
mod tests;
