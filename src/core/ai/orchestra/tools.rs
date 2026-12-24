//! The four orchestration tools: the validation of a call. Their schemas are
//! rows of the tool table (`tools::BUILT_INS`).

use std::borrow::Cow;

use serde_json::{Map, Value};

use super::WorkerId;
use super::brief::Brief;
use super::ledger::{Judgement, Verdict};
use super::steps::{Grant, Mark, Size, Step};
use crate::core::ai::config::Task;
use crate::core::ai::tools::ToolError;

/// The longest `wait`, in seconds: a request for more is clamped to it.
pub const WAIT_MAX_SECS: u16 = 120;

/// The longest worker prompt accepted, in bytes.
pub const MAX_PROMPT_BYTES: usize = 16 * 1024;

/// The most ids one `wait` may name.
pub const MAX_WAIT_IDS: usize = 32;

/// A validated orchestration call.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum OrchCall {
    Spawn {
        task: Task,
        prompt: String,
    },
    /// A `simple` worker, started from a brief instead of free text (W8b).
    /// The brief is not yet checked: `Run::spawn_simple` names what is
    /// missing.
    SpawnSimple {
        brief: Brief,
    },
    /// `timeout` is in seconds, already clamped to [`WAIT_MAX_SECS`].
    Wait {
        ids: Vec<WorkerId>,
        timeout: u16,
    },
    Collect {
        id: WorkerId,
    },
    Cancel {
        id: WorkerId,
    },
    /// The orchestrator's handoff for a finished worker (S4, D17).
    Handoff {
        id: WorkerId,
        note: Judgement,
    },
    /// The orchestrator's handoff for an ODD step (S5, D15): the same tool
    /// as a worker's, with `step` in place of `id`.
    StepHandoff {
        step: Step,
        mark: Mark,
        note: Judgement,
    },
    /// The feature document of a large goal, closing `track` (S5, D15):
    /// the requirements and the tasks written `S1,S2: title`.
    Feature {
        specs: Vec<String>,
        tasks: Vec<String>,
        note: Judgement,
    },
    /// A user correction of the document: requirement `spec` becomes `text`
    /// and `correction` is logged verbatim.
    Correct {
        spec: String,
        text: String,
        correction: String,
    },
    /// The orchestrator raises the risk tier of the run's staged changes
    /// (S7b, D16). Both fields are checked by `Raise::new`, not here.
    Raise {
        tier: String,
        reason: String,
    },
    /// The orchestrator is done (S4).
    Finish {
        summary: String,
    },
}

/// `texts` with `f` applied to each.
fn all(texts: Vec<String>, f: &mut dyn FnMut(String) -> String) -> Vec<String> {
    texts.into_iter().map(f).collect()
}

impl OrchCall {
    /// The call with `f` applied to every text the coordinator wrote.
    pub fn map_text(self, f: &mut dyn FnMut(String) -> String) -> OrchCall {
        match self {
            OrchCall::Spawn { task, prompt } => OrchCall::Spawn {
                task,
                prompt: f(prompt),
            },
            OrchCall::SpawnSimple { brief } => OrchCall::SpawnSimple {
                brief: Brief {
                    goal: f(brief.goal),
                    inputs: all(brief.inputs, f),
                    outputs: brief.outputs.map(|texts| all(texts, f)),
                    done_when: f(brief.done_when),
                    out_of_scope: f(brief.out_of_scope),
                    extra: brief.extra.into_iter().map(|(k, v)| (k, f(v))).collect(),
                    ..brief
                },
            },
            OrchCall::Handoff { id, note } => OrchCall::Handoff {
                id,
                note: note.map_text(f),
            },
            OrchCall::StepHandoff { step, mark, note } => OrchCall::StepHandoff {
                step,
                mark,
                note: note.map_text(f),
            },
            OrchCall::Feature { specs, tasks, note } => OrchCall::Feature {
                specs: all(specs, f),
                tasks: all(tasks, f),
                note: note.map_text(f),
            },
            OrchCall::Correct {
                spec,
                text,
                correction,
            } => OrchCall::Correct {
                spec,
                text: f(text),
                correction: f(correction),
            },
            OrchCall::Raise { tier, reason } => OrchCall::Raise {
                tier,
                reason: f(reason),
            },
            OrchCall::Finish { summary } => OrchCall::Finish {
                summary: f(summary),
            },
            other
            @ (OrchCall::Wait { .. } | OrchCall::Collect { .. } | OrchCall::Cancel { .. }) => other,
        }
    }

    /// The tool's name, as the registry offers it.
    pub fn name(&self) -> &'static str {
        match self {
            OrchCall::Spawn { .. } | OrchCall::SpawnSimple { .. } => "spawn_agent",
            OrchCall::Wait { .. } => "wait",
            OrchCall::Collect { .. } => "collect",
            OrchCall::Cancel { .. } => "cancel",
            OrchCall::Handoff { .. }
            | OrchCall::StepHandoff { .. }
            | OrchCall::Feature { .. }
            | OrchCall::Correct { .. } => "handoff",
            OrchCall::Raise { .. } => "raise",
            OrchCall::Finish { .. } => "finish",
        }
    }

    /// What the call is about, for a one-line display: the prompt, the ids
    /// (comma-separated) or the id.
    pub fn argument(&self) -> Cow<'_, str> {
        match self {
            OrchCall::Spawn { prompt, .. } => Cow::Borrowed(prompt),
            OrchCall::SpawnSimple { brief } => Cow::Borrowed(&brief.goal),
            OrchCall::Wait { ids, .. } => Cow::Owned(
                ids.iter()
                    .map(|id| id.0.to_string())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            OrchCall::Collect { id } | OrchCall::Cancel { id } | OrchCall::Handoff { id, .. } => {
                Cow::Owned(id.0.to_string())
            }
            OrchCall::StepHandoff { step, .. } => Cow::Borrowed(step.label()),
            OrchCall::Feature { .. } | OrchCall::Correct { .. } => Cow::Borrowed("track"),
            OrchCall::Raise { tier, .. } => Cow::Borrowed(tier),
            OrchCall::Finish { summary } => Cow::Borrowed(summary),
        }
    }
}

macro_rules! bad_args {
    ($($variant:ident => $text:literal),+ $(,)?) => {
        /// An argument a call got wrong. Each text names it and what is
        /// accepted, from our own schema: no value of the model is in it. It
        /// fits the 120 characters of a tool row.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum BadArg { $($variant),+ }

        impl BadArg {
            pub const ALL: [BadArg; [$(BadArg::$variant),+].len()] = [$(BadArg::$variant),+];

            pub fn text(self) -> &'static str {
                match self { $(BadArg::$variant => $text),+ }
            }
        }
    };
}

bad_args! {
    KindMissing => "missing argument: `kind` is required: general, code, chat, review, summarize or simple",
    Kind => "wrong argument: `kind` must be general, code, chat, review, summarize or simple",
    PromptMissing => "missing argument: `prompt` is required unless kind is simple, which takes goal, inputs and the rest",
    PromptEmpty => "missing argument: `prompt` must not be empty",
    PromptType => "wrong argument: `prompt` must be a string",
    BriefPrompt => "unexpected argument: kind simple takes no `prompt`; leave it out and send the brief fields",
    BriefText => "wrong argument: `goal`, `done_when` and `out_of_scope` must be strings",
    Answers => "wrong argument: `answers` must be a worker id, a whole number from 1; leave it out if you answer none",
    ExtraName => "unexpected argument: an extra field name takes up to 32 letters, digits, `_` or `-`",
    BriefOnOtherKind => "unexpected argument: only kind simple takes a brief; other kinds take just `kind` and `prompt`",
    BriefList => "wrong argument: `inputs` and `outputs` must each be a list of file paths",
    IdsMissing => "missing argument: `ids` needs at least one worker id",
    Ids => "wrong argument: `ids` must be a list of worker ids, whole numbers from 1",
    Timeout => "wrong argument: `timeout` must be a whole number of seconds, 0 or more",
    WaitExtra => "unexpected argument: wait takes only `ids` and `timeout`",
    IdMissing => "missing argument: `id`, a worker id, is required",
    Id => "wrong argument: `id` must be a worker id, a whole number from 1",
    IdOnly => "unexpected argument: only `id` is taken",
    IdAndStep => "unexpected argument: `id` and `step`, not both: `id` records a worker, `step` closes a step",
    NoTarget => "missing argument: give `id` (a finished worker) or `step` (the step to close)",
    WorkerExtra => "unexpected argument: with `id` send only verdict, reason, done, left and decisions",
    StepName => "wrong argument: `step` must be authorize, explore, resolve, classify, track, implement or close",
    StepExtra => "unexpected argument: a step takes the record fields; `scope` only on authorize, `size` on classify",
    ScopeMissing => "missing argument: step authorize needs `scope`: read_only or implement",
    Scope => "wrong argument: `scope` must be read_only or implement",
    SizeMissing => "missing argument: step classify needs `size`: small or large",
    Size => "wrong argument: `size` must be small or large",
    NoteType => "wrong argument: `verdict`, `reason`, `done`, `left` and `decisions` must be strings",
    DocList => "wrong argument: `specs` and `tasks` must each be a list of strings",
    DocMixed => "unexpected argument: `specs`/`tasks` build the document, `spec`/`text`/`correction` fix it; send one set",
    FixType => "wrong argument: `spec`, `text` and `correction` must be strings",
    SpecsMissing => "missing argument: a track document needs `specs`",
    DocExtra => "unexpected argument: beside the record fields a track document takes only `specs` and `tasks`",
    FixMissing => "missing argument: a correction needs `spec`, `text` and `correction`; to build the document send `specs`",
    FixExtra => "unexpected argument: a correction takes only `step`, `spec`, `text` and `correction`",
    RaiseMissing => "missing argument: raise needs `tier` and `reason`",
    RaiseType => "wrong argument: `tier` and `reason` must be strings",
    RaiseExtra => "unexpected argument: raise takes only `tier` and `reason`",
    SummaryMissing => "missing argument: finish needs `summary`",
    SummaryType => "wrong argument: `summary` must be a string",
    FinishExtra => "unexpected argument: finish takes only `summary`",
}

/// Why a call was refused. Short and content-free: it may go back to a model.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OrchError {
    UnknownTool,
    NotAnObject,
    TooLong,
    /// A refusal that names the argument.
    Arg(BadArg),
}

impl From<BadArg> for OrchError {
    fn from(bad: BadArg) -> Self {
        OrchError::Arg(bad)
    }
}

impl From<OrchError> for ToolError {
    /// The model-facing refusal.
    fn from(error: OrchError) -> Self {
        match error {
            OrchError::UnknownTool => ToolError::UnknownTool,
            OrchError::NotAnObject => ToolError::NotAnObject,
            OrchError::TooLong => ToolError::TooLong,
            OrchError::Arg(bad) => ToolError::Orchestra(bad),
        }
    }
}

/// The kinds `spawn_agent` takes: the five worker kinds and `simple`.
/// `orchestrate` is the coordinator itself and is never spawned.
fn spawnable() -> [Task; 6] {
    let [a, b, c, d, e] = Task::SET_ALL;
    [a, b, c, d, e, Task::Simple]
}

/// The coordinator's tools, by name.
pub const NAMES: [&str; 7] = [
    "spawn_agent",
    "wait",
    "collect",
    "cancel",
    "handoff",
    "raise",
    "finish",
];

/// The coordinator tool that `text` writes a call to as JSON, under `name`
/// or `tool`. Nothing in the text is run.
pub fn written_call(text: &str) -> Option<&'static str> {
    let offered: Vec<String> = NAMES.iter().map(|name| (*name).to_owned()).collect();
    let found = crate::core::ai::chat::text_call::written_call(text, &offered)?;
    NAMES.into_iter().find(|name| *name == found)
}

/// Checks an orchestration call by name against its schema.
pub fn parse(name: &str, args: &Value) -> Result<OrchCall, OrchError> {
    if !NAMES.contains(&name) {
        return Err(OrchError::UnknownTool);
    }
    let object = args.as_object().ok_or(OrchError::NotAnObject)?;
    match name {
        "spawn_agent" => spawn(object),
        "wait" => wait(object),
        "collect" => only_id(object).map(|id| OrchCall::Collect { id }),
        "handoff" => handoff(object),
        "raise" => {
            let need = |key| text(object, key, BadArg::RaiseMissing, BadArg::RaiseType);
            let (tier, reason) = (need("tier")?, need("reason")?);
            no_extra(object, 2, BadArg::RaiseExtra)?;
            Ok(OrchCall::Raise {
                tier: tier.to_owned(),
                reason: reason.to_owned(),
            })
        }
        "finish" => {
            let (missing, wrong) = (BadArg::SummaryMissing, BadArg::SummaryType);
            let summary = text(object, "summary", missing, wrong)?.to_owned();
            no_extra(object, 1, BadArg::FinishExtra)?;
            Ok(OrchCall::Finish { summary })
        }
        _ => only_id(object).map(|id| OrchCall::Cancel { id }),
    }
}

/// The keys a `simple` spawn declares; any other key is an extra field.
pub const BRIEF_KEYS: [&str; 7] = [
    "kind",
    "goal",
    "inputs",
    "outputs",
    "done_when",
    "out_of_scope",
    "answers",
];

/// The longest brief text, in bytes, and the limits of its lists and of the
/// extra fields.
pub const MAX_BRIEF_TEXT: usize = 4096;
pub const MAX_BRIEF_FILES: usize = 32;
pub const MAX_BRIEF_PATH: usize = 512;
const MAX_EXTRA: usize = 8;
const MAX_EXTRA_NAME: usize = 32;
const MAX_EXTRA_TEXT: usize = 512;

/// A `simple` spawn: the flat brief fields, and the unknown keys as extra
/// fields (D1, D2). Types and sizes are checked here; what is missing is
/// named by the run, so the refusal reaches the pane too.
fn spawn_simple(object: &Map<String, Value>) -> Result<OrchCall, OrchError> {
    let field = |key: &str| match object.get(key) {
        None => Ok(String::new()),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or(OrchError::Arg(BadArg::BriefText)),
    };
    let files = |key: &str| -> Result<Option<Vec<String>>, OrchError> {
        let Some(value) = object.get(key) else {
            return Ok(None);
        };
        let list = value.as_array().ok_or(BadArg::BriefList)?;
        let paths: Option<Vec<String>> =
            list.iter().map(|v| v.as_str().map(str::to_owned)).collect();
        Ok(Some(paths.ok_or(BadArg::BriefList)?))
    };
    let answers = match object.get("answers") {
        None => None,
        Some(value) => {
            let n = value.as_u64().and_then(|n| u32::try_from(n).ok());
            Some(n.ok_or(BadArg::Answers)?)
        }
    };
    let mut extra = Vec::new();
    for (name, value) in object
        .iter()
        .filter(|(k, _)| !BRIEF_KEYS.contains(&k.as_str()))
    {
        let plain = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
        if name.is_empty() || name.len() > MAX_EXTRA_NAME || !plain {
            return Err(BadArg::ExtraName.into());
        }
        let text = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        if text.len() > MAX_EXTRA_TEXT || extra.len() >= MAX_EXTRA {
            return Err(OrchError::TooLong);
        }
        extra.push((name.clone(), text));
    }
    if object.get("prompt").is_some_and(|p| !p.is_string()) {
        return Err(BadArg::BriefPrompt.into());
    }
    let brief = Brief {
        goal: field("goal")?,
        inputs: files("inputs")?.unwrap_or_default(),
        outputs: files("outputs")?,
        done_when: field("done_when")?,
        out_of_scope: field("out_of_scope")?,
        extra,
        answers,
        free_text: object.contains_key("prompt"),
    };
    let texts = [&brief.goal, &brief.done_when, &brief.out_of_scope];
    let paths = brief.inputs.iter().chain(brief.outputs());
    if texts.iter().any(|t| t.len() > MAX_BRIEF_TEXT)
        || paths.clone().any(|p| p.len() > MAX_BRIEF_PATH)
        || brief.inputs.len().max(brief.outputs().len()) > MAX_BRIEF_FILES
    {
        return Err(OrchError::TooLong);
    }
    Ok(OrchCall::SpawnSimple { brief })
}

fn spawn(object: &Map<String, Value>) -> Result<OrchCall, OrchError> {
    let kind = text(object, "kind", BadArg::KindMissing, BadArg::Kind)?;
    if kind == Task::Simple.id() {
        return spawn_simple(object);
    }
    let (missing, wrong) = (BadArg::PromptMissing, BadArg::PromptType);
    let prompt = text(object, "prompt", missing, wrong)?;
    no_extra(object, 2, BadArg::BriefOnOtherKind)?;
    let task = spawnable()
        .into_iter()
        .find(|task| task.id() == kind)
        .ok_or(BadArg::Kind)?;
    if prompt.is_empty() {
        return Err(BadArg::PromptEmpty.into());
    }
    if prompt.len() > MAX_PROMPT_BYTES {
        return Err(OrchError::TooLong);
    }
    Ok(OrchCall::Spawn {
        task,
        prompt: prompt.to_owned(),
    })
}

fn wait(object: &Map<String, Value>) -> Result<OrchCall, OrchError> {
    let list = object
        .get("ids")
        .ok_or(BadArg::IdsMissing)?
        .as_array()
        .ok_or(BadArg::Ids)?;
    let timeout = match object.get("timeout") {
        None => WAIT_MAX_SECS,
        Some(value) => {
            let secs = value.as_u64().ok_or(BadArg::Timeout)?;
            u16::try_from(secs.min(u64::from(WAIT_MAX_SECS))).unwrap_or(WAIT_MAX_SECS)
        }
    };
    let known = 1 + usize::from(object.contains_key("timeout"));
    no_extra(object, known, BadArg::WaitExtra)?;
    if list.is_empty() {
        return Err(BadArg::IdsMissing.into());
    }
    if list.len() > MAX_WAIT_IDS {
        return Err(OrchError::TooLong);
    }
    let ids = list
        .iter()
        .map(|id| worker_id(id, BadArg::Ids))
        .collect::<Result<_, _>>()?;
    Ok(OrchCall::Wait { ids, timeout })
}

/// `id` and the optional judgement. A wrong type is refused; a verdict that
/// is missing or not one of the three values is `unknown`, not refused.
fn handoff(object: &Map<String, Value>) -> Result<OrchCall, OrchError> {
    if object.get("step").and_then(Value::as_str) == Some("track")
        && DOC_KEYS.iter().any(|key| object.contains_key(*key))
    {
        return document(object);
    }
    let target = match (object.get("id"), object.get("step")) {
        (Some(_), Some(_)) => return Err(BadArg::IdAndStep.into()),
        (None, None) => return Err(BadArg::NoTarget.into()),
        (Some(id), None) => Err(worker_id(id, BadArg::Id)?),
        (None, Some(step)) => Ok(step
            .as_str()
            .and_then(Step::parse)
            .ok_or(BadArg::StepName)?),
    };
    let note = judgement(object)?;
    let notes = object.keys().filter(|k| is_note_key(k)).count();
    match target {
        Err(id) => {
            no_extra(object, notes + 1, BadArg::WorkerExtra)?;
            Ok(OrchCall::Handoff { id, note })
        }
        Ok(step) => {
            let mark = step_mark(object, step)?;
            let known = notes + 1 + usize::from(mark != Mark::None);
            no_extra(object, known, BadArg::StepExtra)?;
            Ok(OrchCall::StepHandoff { step, mark, note })
        }
    }
}

/// The keys of the feature document on a `track` handoff.
const DOC_KEYS: [&str; 5] = ["specs", "tasks", "spec", "text", "correction"];

/// The optional judgement fields of a handoff.
fn judgement(object: &Map<String, Value>) -> Result<Judgement, OrchError> {
    let optional = |key: &str| match object.get(key) {
        None => Ok(String::new()),
        Some(value) => value
            .as_str()
            .map(str::to_owned)
            .ok_or(OrchError::Arg(BadArg::NoteType)),
    };
    Ok(Judgement {
        verdict: Verdict::parse(&optional("verdict")?),
        reason: optional("reason")?,
        done: optional("done")?,
        left: optional("left")?,
        decisions: optional("decisions")?,
    })
}

/// The `track` handoff that carries the document: either the build (`specs`
/// and optional `tasks`, with the usual judgement) or one correction
/// (`spec`, `text` and `correction`, nothing else).
fn document(object: &Map<String, Value>) -> Result<OrchCall, OrchError> {
    let list = |key: &str| -> Result<Vec<String>, OrchError> {
        let Some(value) = object.get(key) else {
            return Ok(Vec::new());
        };
        let items = value.as_array().ok_or(BadArg::DocList)?;
        let text = |v: &Value| v.as_str().map(str::to_owned).ok_or(BadArg::DocList.into());
        items.iter().map(text).collect()
    };
    let fix = ["spec", "text", "correction"];
    if fix.iter().any(|key| object.contains_key(*key)) {
        // Never accepted together: a correction takes no other key.
        if object.contains_key("specs") || object.contains_key("tasks") {
            return Err(BadArg::DocMixed.into());
        }
        let need = |key| text(object, key, BadArg::FixMissing, BadArg::FixType);
        let [spec, text, correction] = fix.map(need);
        let (spec, text, correction) = (spec?.to_owned(), text?.to_owned(), correction?.to_owned());
        no_extra(object, 4, BadArg::FixExtra)?;
        return Ok(OrchCall::Correct {
            spec,
            text,
            correction,
        });
    }
    if !object.contains_key("specs") {
        return Err(BadArg::SpecsMissing.into());
    }
    let (specs, tasks) = (list("specs")?, list("tasks")?);
    let note = judgement(object)?;
    let known = 1 + 1 + usize::from(object.contains_key("tasks"));
    let known = known + object.keys().filter(|k| is_note_key(k)).count();
    no_extra(object, known, BadArg::DocExtra)?;
    Ok(OrchCall::Feature { specs, tasks, note })
}

/// What the handoff of `step` must carry besides the note: the `scope` of
/// `authorize`, the `size` of `classify`, nothing for the others.
fn step_mark(object: &Map<String, Value>, step: Step) -> Result<Mark, OrchError> {
    match step {
        Step::Authorize => {
            let scope = object.get("scope").ok_or(BadArg::ScopeMissing)?;
            let grant = scope.as_str().and_then(Grant::parse);
            Ok(Mark::Grant(grant.ok_or(BadArg::Scope)?))
        }
        Step::Classify => {
            let size = object.get("size").ok_or(BadArg::SizeMissing)?;
            let size = size.as_str().and_then(Size::parse);
            Ok(Mark::Size(size.ok_or(BadArg::Size)?))
        }
        _ => Ok(Mark::None),
    }
}

fn is_note_key(key: &str) -> bool {
    matches!(key, "verdict" | "reason" | "done" | "left" | "decisions")
}

fn only_id(object: &Map<String, Value>) -> Result<WorkerId, OrchError> {
    let id = object.get("id").ok_or(BadArg::IdMissing)?;
    let id = worker_id(id, BadArg::Id)?;
    no_extra(object, 1, BadArg::IdOnly)?;
    Ok(id)
}

fn worker_id(value: &Value, bad: BadArg) -> Result<WorkerId, OrchError> {
    let id = value.as_u64().ok_or(bad)?;
    // Workers are numbered from 1.
    u32::try_from(id)
        .ok()
        .filter(|id| *id > 0)
        .map(WorkerId)
        .ok_or(bad.into())
}

fn text<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    missing: BadArg,
    wrong: BadArg,
) -> Result<&'a str, OrchError> {
    object.get(key).ok_or(missing)?.as_str().ok_or(wrong.into())
}

fn no_extra(object: &Map<String, Value>, known: usize, bad: BadArg) -> Result<(), OrchError> {
    if object.len() > known {
        return Err(bad.into());
    }
    Ok(())
}
