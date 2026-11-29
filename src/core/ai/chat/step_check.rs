//! The end-of-turn step check (openspec `local-multistep`, S4). A small local
//! model ends a turn saying it committed or ran the tests when no tool did, or
//! without doing a step the user named. The check compares the request and the
//! answer with the tool exchanges of the turn ("claimed vs shown"). Pure: it
//! only names the missing step; the loop sends the one reminder.

use super::adapters::ToolExchange;

/// The start of every text the host or the loop returns for a call that did
/// not run (pinned by a test against the real constants).
const REFUSALS: [&str; 17] = [
    "denied: ",
    "the tool failed",
    "result dropped:",
    "too many tool calls in one reply",
    "path not available",
    "unknown tool",
    "arguments must be an object",
    "missing argument",
    "argument must be a string",
    "unexpected argument",
    "argument too long",
    "pane must be",
    "scrollback must be",
    "kind must be",
    "title and description",
    "title must be",
    "description must be",
];

/// Whether a tool result says the call was refused, denied or failed. A
/// non-zero exit of a command is a normal result: the tool ran.
pub fn refused(result: &str) -> bool {
    REFUSALS.iter().any(|prefix| result.starts_with(prefix))
}

/// A step of a coding task the check looks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    FileWrite,
    TestRun,
    Commit,
}

/// Why a step is reported.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// The answer says it was done.
    Claimed,
    /// The request names it.
    Requested,
}

/// A step the answer claims or the request names that no exchange shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Missing {
    pub step: Step,
    pub why: Why,
}

impl Missing {
    /// The system line the pane gets.
    pub fn notice(self) -> &'static str {
        match self.why {
            Why::Claimed => "the model claimed a step no tool result shows; it was asked to go on",
            Why::Requested => "the model left a step you asked for undone; it was asked to go on",
        }
    }

    /// The message that follows the answer in the reminder request.
    pub fn reminder(self) -> String {
        let step = match self.step {
            Step::FileWrite => "writing the file",
            Step::TestRun => "running the tests",
            Step::Commit => "making the commit",
        };
        let what = match self.why {
            Why::Claimed => format!("Your answer says {step} is done, but no tool result shows it"),
            Why::Requested => format!("The user asked for {step}, but no tool result shows it"),
        };
        format!(
            "{what}. Call its tool now, or say plainly that you did not do it. Do not claim it otherwise."
        )
    }
}

const STEPS: [Step; 3] = [Step::FileWrite, Step::TestRun, Step::Commit];

/// Phrases of an answer that says the step is done, lowercased.
fn claims(step: Step) -> &'static [&'static str] {
    match step {
        Step::FileWrite => &[
            "i created",
            "i've created",
            "i have created",
            "i wrote",
            "i've written",
            "i have written",
            "he creado",
            "he escrito",
        ],
        Step::TestRun => &[
            "tests pass",
            "tests passed",
            "test passes",
            "test passed",
            "i ran the test",
            "i ran pytest",
            "los tests pasan",
            "las pruebas pasan",
        ],
        Step::Commit => &[
            "committed",
            "commit was made",
            "commit has been made",
            "commit is done",
            "he hecho el commit",
            "hice el commit",
        ],
    }
}

/// Phrases of a request that names the step, lowercased. Only a form that
/// asks for the action: a bare "commit" also appears in questions about one.
fn requests(step: Step) -> &'static [&'static str] {
    match step {
        Step::FileWrite => &[],
        Step::TestRun => &[
            "run pytest",
            "run the test",
            "run tests",
            "with pytest",
            "ejecuta pytest",
            "ejecuta los tests",
            "corre los tests",
        ],
        Step::Commit => &[
            "commit with",
            "and commit",
            "then commit",
            "commit it",
            "commit them",
            "commit the change",
            "make a commit",
            "create a commit",
            "haz un commit",
            "haz commit",
        ],
    }
}

/// Whether an exchange that ran shows `step`.
fn shows(step: Step, e: &ToolExchange) -> bool {
    if refused(&e.result) {
        return false;
    }
    match step {
        Step::FileWrite => matches!(
            e.name.as_str(),
            "write_file" | "edit_file" | "propose_batch"
        ),
        Step::Commit => e.name == "git_commit",
        Step::TestRun => {
            e.name == "run_command" && {
                let args = e.arguments.to_string().to_lowercase();
                args.contains("pytest") || args.contains("\"test\"") || args.contains("unittest")
            }
        }
    }
}

/// The first step the answer claims, else the request names, that no exchange
/// of the turn shows. `None` for an answer that ends with a question, a
/// request that is a question, or an answer that is a tool refusal.
pub fn check<'a>(
    request: &str,
    answer: &str,
    exchanges: impl IntoIterator<Item = &'a ToolExchange>,
) -> Option<Missing> {
    let answer = answer.trim();
    if answer.ends_with('?') || refused(answer) {
        return None;
    }
    let exchanges: Vec<&ToolExchange> = exchanges.into_iter().collect();
    let undone = |step: Step| !exchanges.iter().any(|e| shows(step, e));
    let said = |phrases: &[&str], text: &str| phrases.iter().any(|p| text.contains(p));
    let answer = answer.to_lowercase();
    let claimed = STEPS
        .into_iter()
        .find(|&step| said(claims(step), &answer) && undone(step));
    if let Some(step) = claimed {
        return Some(Missing {
            step,
            why: Why::Claimed,
        });
    }
    let request = request.trim().to_lowercase();
    if request.ends_with('?') {
        return None;
    }
    STEPS
        .into_iter()
        .find(|&step| said(requests(step), &request) && undone(step))
        .map(|step| Missing {
            step,
            why: Why::Requested,
        })
}
