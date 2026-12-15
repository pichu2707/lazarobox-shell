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
            "he subido los cambios",
            "he subido la rama",
            "he subido el commit",
            "subí los cambios",
            "subí la rama",
            "subí el commit",
        ],
    }
}

/// First-person pushes that also mean something else ("I pushed back", "I
/// pushed it onto the stack"): a claim only when they start a clause and a git
/// object or the end of the clause follows.
const BARE_PUSH: [&str; 4] = ["i pushed", "i've pushed", "i have pushed", "he pusheado"];
const GIT_OBJECTS: [&str; 12] = [
    "it",
    "them",
    "everything",
    "the branch",
    "the changes",
    "the commit",
    "the commits",
    "la rama",
    "los cambios",
    "el commit",
    "todo",
    "ello",
];
const GIT_TAILS: [&str; 9] = [
    "to origin",
    "to github",
    "to the remote",
    "to upstream",
    "a origin",
    "a github",
    "successfully",
    "and",
    "y",
];

/// Whether a clause of `sentence` starts with a bare push that a git object,
/// a git target or the end of the clause follows.
fn bare_push(sentence: &str) -> bool {
    sentence.split(',').any(|clause| {
        let all = words(clause);
        let skip = all
            .iter()
            .take_while(|w| FILLERS.contains(&w.as_str()))
            .count();
        let from = |w: &[String], phrase: &str| {
            let n = phrase.split(' ').count();
            (w.len() >= n && has(&w[..n], phrase)).then_some(n)
        };
        BARE_PUSH.iter().any(|bare| {
            let Some(n) = from(&all[skip..], bare) else {
                return false;
            };
            let rest = &all[skip + n..];
            let rest = GIT_OBJECTS
                .iter()
                .find_map(|o| from(rest, o))
                .map_or(rest, |n| &rest[n..]);
            rest.is_empty() || GIT_TAILS.iter().any(|t| from(rest, t).is_some())
        })
    })
}

/// Whether some sentence of `answer` claims `step`, with no guard word.
fn claimed(step: Step, answer: &str) -> bool {
    sentences(answer).any(|sentence| {
        let words = words(&sentence);
        let guarded = words
            .iter()
            .any(|w| GUARDS.contains(&w.as_str()) || w.ends_with("n't"));
        !guarded
            && (claims(step).iter().any(|phrase| has(&words, phrase))
                || (step == Step::Push && bare_push(&sentence)))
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
    "just",
    "only",
    "but",
    "solo",
    "sólo",
    "pero",
];

/// Openers of a clause that take back a negation before it: "don't push,
/// just commit".
const CONTRAST: &[&str] = &["just", "only", "but", "solo", "sólo", "pero"];

/// Openers of a clause that refuse what it and the clauses after it name.
const NEGATIONS: &[&str] = &["don't", "dont", "never", "no", "sin", "nunca", "not"];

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
            "push this branch",
            "push my branch",
            "push my changes",
            "push my commits",
            "push origin",
            "push to origin",
            "push to github",
            "push it to origin",
            "push them to origin",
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
/// [`WHOLE`] must be the whole clause. A negation ("don't commit and push",
/// "sin commit ni push") covers the clauses after it in its sentence, until a
/// contrast ("just commit").
fn asked(step: Step, request: &str) -> bool {
    request.split(['.', '!', ';', '\n']).any(|sentence| {
        let mut negated = false;
        sentence
            .replace(" and ", ",")
            .replace(" ni ", ",")
            .split(',')
            .any(|clause| {
                let mut words = words(&clause.to_lowercase());
                let skip = words
                    .iter()
                    .take_while(|w| FILLERS.contains(&w.as_str()))
                    .count();
                if words[..skip].iter().any(|w| CONTRAST.contains(&w.as_str())) {
                    negated = false;
                }
                words.drain(..skip);
                if words
                    .first()
                    .is_some_and(|w| NEGATIONS.contains(&w.as_str()))
                    || has(&words[..words.len().min(2)], "do not")
                {
                    negated = true;
                }
                !negated
                    && requests(step).iter().any(|phrase| {
                        let n = phrase.split(' ').count();
                        words.len() >= n
                            && has(&words[..n], phrase)
                            && (words.len() == n || !WHOLE.contains(phrase))
                    })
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

/// Git options that take the next word as their value.
const WITH_VALUE: [&str; 5] = ["-c", "-C", "--git-dir", "--work-tree", "--namespace"];
/// Git options that take none.
const NO_VALUE: [&str; 5] = [
    "--no-pager",
    "--paginate",
    "--bare",
    "-p",
    "--no-optional-locks",
];

/// Whether one command, as words, is `git [options] push` and not a dry run.
fn git_push(words: &[&str]) -> bool {
    if words.first() != Some(&"git") {
        return false;
    }
    let (mut at, mut doubt) = (1, false);
    while let Some(word) = words.get(at) {
        at += 1;
        match *word {
            "push" => return !words[at..].iter().any(|w| matches!(*w, "-n" | "--dry-run")),
            w if WITH_VALUE.contains(&w) => at += 1,
            w if w.starts_with('-') => {
                // An option of unknown arity may swallow the next word: in
                // doubt it is a push, never a second invitation to push.
                doubt |= w.starts_with("--") && !w.contains('=') && !NO_VALUE.contains(&w);
            }
            _ if doubt => {}
            _ => return false,
        }
    }
    false
}

/// Whether a pane command holds a git push, chained or not. A shell run with
/// `-c` that names `git push` counts: in doubt it is shown.
fn pane_pushes(command: &str) -> bool {
    let command = command.to_lowercase();
    let first = command.split_whitespace().next().unwrap_or_default();
    (matches!(first, "sh" | "bash" | "zsh") && command.contains("git push"))
        || command
            .split(['&', '|', ';', '\n'])
            .any(|part| git_push(&part.split_whitespace().collect::<Vec<_>>()))
}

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
        && pane_pushes(e.arguments["command"].as_str().unwrap_or_default());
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
