//! What may start a command with no prompt, and the only proof that may start
//! one at all. A [`Permit`] is made by the disk checks of what goes unasked,
//! by the user's `y`, or by what the user asked for; nothing else builds one.

use super::{ReadTarget, Verb};
use crate::core::ai::chat::engine::{Answer, Decision};
use crate::core::ai::tools::allow::Program;

/// Why a command ran without asking, as its row says it.
pub const ONLY_READS: &str = "it only reads inside the project";
pub const DECLARED: &str = "it only builds, tests or installs what the project declares";
pub const YOU_ASKED: &str = "you asked for it";

/// What the disk must say before anything goes unasked. No method has a
/// default, so a new check cannot be forgotten; `true` means nothing is wrong.
pub trait DiskChecks {
    /// The folder of the call is a plain folder of the project.
    fn cwd(&self) -> bool;
    /// No read target leads out of the project.
    fn links(&self, targets: &[ReadTarget]) -> bool;
    /// Neither a target nor what a walk of it enters is a secret.
    fn walk(&self, targets: &[ReadTarget]) -> bool;
    /// The repository's settings start no program for `verb`.
    fn git_config(&self, verb: Verb) -> bool;
    /// Each name is a ref that leads to a commit.
    fn refs(&self, names: &[String]) -> bool;
    /// No file a secret is named after was ever in the repository's history.
    fn history(&self) -> bool;
    /// Every script body the part runs is one the user was shown and approved.
    fn script_bodies(&self, program: Program, args: &[String]) -> bool;
    /// Nothing that a build or a test runs was changed since the user looked.
    fn model_edits(&self, program: Program) -> bool;
    /// No command of this turn may have brought text from outside.
    fn untainted(&self) -> bool;
    /// Each path is the project's own and reached by no link, and a folder
    /// among them is one the user spoke of as a folder.
    fn deletions(&self, paths: &[(String, bool)]) -> bool;
}

/// What a command does when it may go unasked.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Work {
    Read {
        verb: Verb,
        targets: Vec<ReadTarget>,
        /// It prints the text of files as git has them.
        prints_history: bool,
        /// What its revisions name besides `HEAD`.
        names: Vec<String>,
    },
    /// The programs of the line, in order, each with its arguments.
    Parts(Vec<(Program, Vec<String>)>),
}

/// A command whose text allows it to go unasked. The disk has the last word:
/// [`Self::clear`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Unasked {
    command: String,
    work: Work,
}

impl Unasked {
    pub(super) fn new(command: &str, work: Work) -> Self {
        Self {
            command: command.to_owned(),
            work,
        }
    }

    pub fn work(&self) -> &Work {
        &self.work
    }

    pub fn clear(self, disk: &impl DiskChecks) -> Option<Permit> {
        let (clear, why) = match &self.work {
            // Reading stays after text from outside: it runs nothing.
            Work::Read {
                verb,
                targets,
                prints_history,
                names,
            } => (
                disk.links(targets)
                    && disk.walk(targets)
                    && disk.git_config(*verb)
                    && (names.is_empty() || disk.refs(names))
                    && (!prints_history || disk.history()),
                ONLY_READS,
            ),
            Work::Parts(parts) => (
                disk.untainted()
                    && parts.iter().all(|(program, args)| {
                        disk.model_edits(*program) && disk.script_bodies(*program, args)
                    }),
                DECLARED,
            ),
        };
        (disk.cwd() && clear).then(|| Permit::unasked(self.command, why))
    }
}

/// The right to start exactly one command line.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Permit {
    command: String,
    why: Option<&'static str>,
}

impl Permit {
    pub(super) fn unasked(command: String, why: &'static str) -> Self {
        Self {
            command,
            why: Some(why),
        }
    }

    /// From the user's own `y`, and from nothing else they can answer.
    pub fn by_yes(command: &str, answer: &Answer) -> Option<Self> {
        (*answer == Answer::Decided(Decision::Sent)).then(|| Self {
            command: command.to_owned(),
            why: None,
        })
    }

    /// The line that may start.
    pub fn command(&self) -> &str {
        &self.command
    }

    /// Why it may start with no prompt; `None` for the user's `y`.
    pub fn why(&self) -> Option<&'static str> {
        self.why
    }
}
