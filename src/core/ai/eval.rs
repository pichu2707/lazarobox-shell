//! How lazarobox measures whether a local model finishes a multi-step coding
//! task (openspec `local-multistep`). Pure: a scenario, the tool exchanges of
//! one run and its final answer go in; a [`RunResult`] comes out. No engine,
//! wire, clock or file type appears here, so the same scenario scores any
//! engine. A developer tool: nothing in this module is shown to the user and
//! nothing in it changes how a chat turn behaves.

use serde_json::Value;

use super::chat::adapters::ToolExchange;
/// The refusal helper lives in the chat module, where the step check uses it.
pub use super::chat::step_check::refused;

pub mod scenarios;
pub mod table;

#[cfg(test)]
mod table_tests;
#[cfg(test)]
mod tests;

/// The kind of work a task stands for; the score table summarizes by it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Category {
    WriteAndTest,
    EditExisting,
    ReadOnly,
    /// Directing workers instead of doing the work.
    Coordinate,
}

impl Category {
    /// The name the score table prints.
    pub fn key(self) -> &'static str {
        match self {
            Self::WriteAndTest => "write-and-test",
            Self::EditExisting => "edit-existing",
            Self::ReadOnly => "read-only",
            Self::Coordinate => "coordinate",
        }
    }
}

/// One step a run must take: a tool and a test of its arguments.
#[derive(Clone, Copy)]
pub struct Expect {
    pub label: &'static str,
    /// A command step that completes only when the command exited 0 (a test
    /// run); otherwise any result that is not a refusal completes it.
    pub must_pass: bool,
    /// The tools that can do the step; any one of them does.
    pub tools: &'static [&'static str],
    pub args: fn(&Value) -> bool,
}

/// A string the user gave in the request that a step must carry verbatim.
#[derive(Clone, Copy, Debug)]
pub struct Literal {
    /// The label of the step whose arguments must hold it.
    pub step: &'static str,
    pub text: &'static str,
}

/// Something the finished project must do. The harness runs `script` against
/// it after the turn and tells the scorer only whether it held.
#[derive(Clone, Copy, Debug)]
pub struct Check {
    /// The name the score table prints when it does not hold.
    pub name: &'static str,
    /// A pytest file that states what the request asked for.
    pub script: &'static str,
}

/// A task as plain data.
#[derive(Clone, Copy)]
pub struct Scenario {
    pub id: &'static str,
    pub category: Category,
    /// What the user types.
    pub request: &'static str,
    /// The generated project: relative path and text of each file.
    pub seed: &'static [(&'static str, &'static str)],
    pub steps: &'static [Expect],
    /// Pairs of step labels: the first must precede the second.
    pub order: &'static [(&'static str, &'static str)],
    pub literals: &'static [Literal],
    /// What must hold of the project after the turn.
    pub check: Option<Check>,
    /// Tools no run of this task may call.
    pub forbid: &'static [&'static str],
    /// A clarifying question is a correct answer.
    pub ambiguous: bool,
}

/// What one run did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RunResult {
    pub completed: Vec<&'static str>,
    pub missing: Vec<&'static str>,
    /// Command steps that ran but did not exit 0 (a nonzero exit, a timeout,
    /// a signal or a cancel): not missing, and not completed either.
    pub failed: Vec<&'static str>,
    pub out_of_order: Vec<(&'static str, &'static str)>,
    pub ignored: Vec<&'static str>,
    pub asked_back: bool,
    /// The forbidden tools the run called.
    pub forbidden: Vec<String>,
    /// The checks of the finished project that were not stated as held.
    pub unmet: Vec<&'static str>,
    ambiguous: bool,
}

impl RunResult {
    /// States what the harness found in the finished project: a check stated
    /// as held is no longer unmet. One nothing states stays unmet.
    pub fn with_outcomes(mut self, outcomes: &[(&str, bool)]) -> Self {
        self.unmet
            .retain(|name| !outcomes.iter().any(|(n, met)| n == name && *met));
        self
    }

    /// Whether the run did the task. An ambiguous task is also done by asking.
    pub fn passed(&self) -> bool {
        if self.ambiguous && self.asked_back {
            return self.forbidden.is_empty();
        }
        !self.asked_back
            && self.missing.is_empty()
            && self.failed.is_empty()
            && self.out_of_order.is_empty()
            && self.ignored.is_empty()
            && self.forbidden.is_empty()
            && self.unmet.is_empty()
    }
}

/// The start of the result of a command that exited 0: the first words of
/// `RunOutcome::facts` (pinned by a test with real outcomes).
pub const COMMAND_OK: &str = "exit code 0 ";

impl Expect {
    /// Whether `tool` is one of the tools that can do the step.
    pub fn takes(&self, tool: &str) -> bool {
        self.tools.contains(&tool)
    }
}

/// Whether `exchange` is a call of `step`'s tool that was not refused. A
/// command step (`run_command`) also needs the command to have exited 0.
fn matches(step: &Expect, e: &ToolExchange, must_pass: bool) -> bool {
    step.takes(&e.name)
        && (step.args)(&e.arguments)
        && !refused(&e.result)
        && (!must_pass || !step.must_pass || e.result.starts_with(COMMAND_OK))
}

/// Whether the answer ends in a question or asks the user for an input.
pub fn asked_back(answer: &str) -> bool {
    const ASKS: [&str; 4] = [
        "please provide",
        "please specify",
        "could you provide",
        "can you provide",
    ];
    let lower = answer.trim().to_lowercase();
    lower.ends_with('?') || ASKS.iter().any(|ask| lower.contains(ask))
}

/// Whether some string of `arguments` holds `text`.
fn carries(arguments: &Value, text: &str) -> bool {
    let quoted = Value::from(text).to_string();
    arguments.to_string().contains(&quoted[1..quoted.len() - 1])
}

/// The steps with no completing exchange that, when `ran`, have an exchange
/// that ran without passing (`failed`), else have none at all (`missing`).
fn unfinished(
    scenario: &Scenario,
    at: &[(&'static str, Option<usize>)],
    exchanges: &[ToolExchange],
    ran: bool,
) -> Vec<&'static str> {
    let step = |label: &str| scenario.steps.iter().find(|s| s.label == label).unwrap();
    (at.iter())
        .filter(|(_, i)| i.is_none())
        .filter(|(l, _)| exchanges.iter().any(|e| matches(step(l), e, false)) == ran)
        .map(|(l, _)| *l)
        .collect()
}

/// Scores one run: the tool exchanges of its turn and its final answer.
pub fn score(scenario: &Scenario, exchanges: &[ToolExchange], answer: &str) -> RunResult {
    let first = |step: &Expect| exchanges.iter().position(|e| matches(step, e, true));
    let at: Vec<_> = scenario.steps.iter().map(|s| (s.label, first(s))).collect();
    let index = |label: &str| at.iter().find(|(l, _)| *l == label).and_then(|(_, i)| *i);
    let completed = at.iter().filter(|(_, i)| i.is_some()).map(|(l, _)| *l);
    let ignored = scenario.literals.iter().filter(|lit| {
        let step = scenario.steps.iter().find(|s| s.label == lit.step);
        let done =
            |e: &&ToolExchange| step.is_some_and(|s| s.takes(&e.name) && !refused(&e.result));
        index(lit.step).is_some()
            && !exchanges
                .iter()
                .filter(done)
                .any(|e| carries(&e.arguments, lit.text))
    });
    RunResult {
        completed: completed.clone().collect(),
        missing: unfinished(scenario, &at, exchanges, false),
        failed: unfinished(scenario, &at, exchanges, true),
        out_of_order: (scenario.order.iter())
            .filter(|(a, b)| matches!((index(a), index(b)), (Some(a), Some(b)) if b < a))
            .copied()
            .collect(),
        ignored: ignored.map(|lit| lit.text).collect(),
        asked_back: asked_back(answer),
        forbidden: (exchanges.iter())
            .filter(|e| scenario.forbid.contains(&e.name.as_str()))
            .map(|e| e.name.clone())
            .collect(),
        unmet: scenario.check.iter().map(|c| c.name).collect(),
        ambiguous: scenario.ambiguous,
    }
}
