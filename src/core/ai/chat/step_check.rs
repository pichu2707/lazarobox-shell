//! The end-of-turn step check (openspec `local-multistep`, S4). A small local
//! model ends a turn saying it committed or ran the tests when no tool did, or
//! without doing a step the user named. The check compares the request and the
//! answer with the tool exchanges of the turn ("claimed vs shown"). Pure: it
//! only names the missing step; the loop sends the one reminder.

use super::adapters::ToolExchange;
use crate::core::ai::tools::hint;

/// The start of every text the host or the loop returns for a call that did
/// not run (pinned by a test against the real constants).
const REFUSALS: [&str; 19] = [
    hint::REFUSED,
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
    "note not saved:",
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
    Push,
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
            Step::Push => "pushing the branch",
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

const STEPS: [Step; 4] = [Step::FileWrite, Step::TestRun, Step::Commit, Step::Push];

impl Step {
    /// The tools that can do this step.
    fn tools(self) -> &'static [&'static str] {
        match self {
            Step::FileWrite => &["write_file", "edit_file", "propose_batch"],
            Step::TestRun => &["run_command"],
            Step::Commit => &["git_commit"],
            Step::Push => &["git_push"],
        }
    }
}

/// Words of an answer sentence that make a claim not a plain report of work
/// done in this turn: a negation, a condition, advice, or the past of an
/// earlier turn (the tool exchanges are kept for one turn only).
const GUARDS: &[&str] = &[
    "not",
    "never",
    "no",
    "nothing",
    "without",
    "if",
    "unless",
    "until",
    "once",
    "only",
    "sure",
    "ensure",
    "check",
    "verify",
    "should",
    "would",
    "will",
    "can",
    "could",
    "cannot",
    "when",
    "whether",
    "before",
    "earlier",
    "already",
    "previously",
    "previous",
    "again",
    "still",
    "yet",
];

/// The lowercase words of a sentence, edge punctuation off.
fn words(sentence: &str) -> Vec<String> {
    sentence
        .replace('\u{2019}', "'")
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_owned())
        .filter(|w| !w.is_empty())
        .collect()
}

fn sentences(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(['.', '!', '?', ';', '\n'])
        .map(str::to_lowercase)
        .filter(|s| !s.trim().is_empty())
}

/// Whether `phrase` (a run of whole words) is in `words`.
fn has(words: &[String], phrase: &str) -> bool {
    let phrase: Vec<&str> = phrase.split(' ').collect();
    words
        .windows(phrase.len())
        .any(|w| w.iter().zip(&phrase).all(|(a, b)| a == b))
}

/// Phrases of an answer that says the step is done, in the first person or
/// the perfective, as whole words.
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
            "i ran the tests",
            "i ran the test",
            "i ran pytest",
            "los tests pasan",
            "las pruebas pasan",
        ],
        Step::Commit => &[
            "i committed",
            "i've committed",
            "i have committed",
            "i made the commit",
            "i made a commit",
            "commit was made",
            "commit has been made",
            "has been committed",
            "have been committed",
            "was committed",
            "were committed",
            "he hecho el commit",
            "hice el commit",
        ],
        Step::Push => &[
            "i pushed",
            "i've pushed",
            "i have pushed",
            "committed and pushed",
            "branch was pushed",
            "branch has been pushed",
            "commit was pushed",
            "commit has been pushed",
            "changes were pushed",
            "changes have been pushed",
            "commits were pushed",
            "commits have been pushed",
            "he hecho push",
            "he hecho el push",
            "hice push",
            "hice el push",
            "he pusheado",
            "he subido los cambios",
            "he subido la rama",
            "he subido el commit",
            "subí los cambios",
            "subí la rama",
            "subí el commit",
        ],
    }
}

/// Whether some sentence of `answer` claims `step`, with no guard word.
fn claimed(step: Step, answer: &str) -> bool {
    sentences(answer).any(|sentence| {
        let words = words(&sentence);
        let guarded = words
            .iter()
            .any(|w| GUARDS.contains(&w.as_str()) || w.ends_with("n't"));
        !guarded && claims(step).iter().any(|phrase| has(&words, phrase))
    })
}

/// Openers of a clause that do not change what it asks for.
const FILLERS: &[&str] = &[
    "please",
    "then",
    "and",
    "also",
    "now",
    "finally",
    "next",
    "afterwards",
    "luego",
    "después",
    "y",
    "por",
    "favor",
];

/// Phrases a clause of the request starts with when it asks for the step.
/// Only an imperative: "explain how to run tests" or "commit conventions"
/// start with something else.
fn requests(step: Step) -> &'static [&'static str] {
    match step {
        Step::FileWrite => &[],
        Step::TestRun => &[
            "run pytest",
            "run the test",
            "run the tests",
            "run all tests",
            "run tests",
            "run them",
            "ejecuta pytest",
            "ejecuta los tests",
            "corre los tests",
        ],
        Step::Commit => &[
            "commit",
            "commit with",
            "commit it",
            "commit them",
            "commit this",
            "commit the change",
            "commit the changes",
            "make a commit",
            "create a commit",
            "haz un commit",
            "haz commit",
        ],
        Step::Push => &[
            "push",
            "push it",
            "push them",
            "push this",
            "push the branch",
            "push the change",
            "push the changes",
            "push the commit",
            "push the commits",
            "push to origin",
            "push it to origin",
            "git push",
            "haz push",
            "haz un push",
            "haz el push",
            "haz commit y push",
            "sube los cambios",
            "sube la rama",
            "sube el commit",
        ],
    }
}

/// Phrases that ask for a step only as a whole clause: "push it onto the
/// stack" is not a request.
const WHOLE: [&str; 5] = ["commit", "push", "push it", "push them", "push this"];

/// Whether some clause of `request` starts by asking for `step`. A phrase of
/// [`WHOLE`] must be the whole clause.
fn asked(step: Step, request: &str) -> bool {
    request
        .replace(" and ", ",")
        .split(['.', '!', ';', '\n', ','])
        .any(|clause| {
            let mut words = words(&clause.to_lowercase());
            let skip = words
                .iter()
                .take_while(|w| FILLERS.contains(&w.as_str()))
                .count();
            words.drain(..skip);
            requests(step).iter().any(|phrase| {
                let n = phrase.split(' ').count();
                words.len() >= n
                    && has(&words[..n], phrase)
                    && (words.len() == n || !WHOLE.contains(phrase))
            })
        })
}

/// The texts a host returns when a commit or a batch failed (pinned by tests
/// against the real constants). Only these exact starts: a result that does
/// not clearly say it failed counts as shown.
const FAILURES: [&str; 6] = [
    "nothing is staged",
    "git failed",
    "could not run git",
    "the project is not a git repository",
    "the index holds a file that looks like a secret",
    "the staged changes changed",
];

/// Whether an exchange that ran shows `step`.
fn shows(step: Step, e: &ToolExchange) -> bool {
    // A dropped or failed result can follow a commit or push that ran.
    let may_have_run = matches!(step, Step::Commit | Step::Push)
        && (e.result.starts_with("result dropped:") || e.result.starts_with("the tool failed"));
    if !may_have_run && (refused(&e.result) || FAILURES.iter().any(|f| e.result.starts_with(f))) {
        return false;
    }
    let in_pane = step == Step::Push
        && e.name == "run_in_pane"
        && e.arguments.to_string().to_lowercase().contains("git push");
    if !in_pane && !step.tools().contains(&e.name.as_str()) {
        return false;
    }
    step != Step::TestRun || {
        let args = e.arguments.to_string().to_lowercase();
        args.contains("pytest") || args.contains("\"test\"") || args.contains("unittest")
    }
}

/// The first step the answer claims, else the request names, that no exchange
/// of the turn shows and whose tool the turn `offered`. `None` for an answer
/// that ends with a question, a request that is a question, or an answer that
/// is a tool refusal.
pub fn check<'a>(
    request: &str,
    answer: &str,
    exchanges: impl IntoIterator<Item = &'a ToolExchange>,
    offered: &[String],
) -> Option<Missing> {
    let answer = answer.trim();
    if answer.ends_with('?') || refused(answer) {
        return None;
    }
    let exchanges: Vec<&ToolExchange> = exchanges.into_iter().collect();
    let live = |step: &Step| step.tools().iter().any(|t| offered.iter().any(|o| o == t));
    let undone = |step: &Step| !exchanges.iter().any(|e| shows(*step, e));
    let claimed = STEPS
        .into_iter()
        .find(|s| live(s) && claimed(*s, answer) && undone(s));
    if let Some(step) = claimed {
        return Some(Missing {
            step,
            why: Why::Claimed,
        });
    }
    let request = request.trim();
    if request.ends_with('?') {
        return None;
    }
    STEPS
        .into_iter()
        .find(|s| live(s) && asked(*s, request) && undone(s))
        .map(|step| Missing {
            step,
            why: Why::Requested,
        })
}
