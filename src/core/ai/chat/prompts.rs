//! System prompts: the built-in text of each profile and task, and the pure
//! choice between it and the user's override files. Pure: the files are read
//! by the runtime and arrive here as `Override` values.

use crate::core::ai::{
    config::{Profile, Task},
    orchestra::rdd::Lens,
    sanitize::clean,
    tools::registry::{Family, FamilySet},
};

/// Why an override file was skipped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    NotUtf8,
    TooLarge,
    Unreadable,
    NotRegular,
}

/// What the runtime found for one override file.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Override {
    /// No file, or one with nothing but whitespace.
    Missing,
    /// The valid content of the file.
    Text(String),
    /// The file exists but cannot be used.
    Skipped(Reason),
}

/// The chosen prompt and the notices of the override files skipped on the way.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Resolved {
    pub text: String,
    pub notices: Vec<String>,
}

/// The built-in prompt of a profile and task.
pub fn builtin(profile: Profile, task: Task) -> &'static str {
    // A role (#765) is prompted as its task.
    match (profile, task.parent().unwrap_or(task)) {
        (Profile::Analyst, Task::General) => include_str!("prompts/analyst/general.md"),
        (Profile::Analyst, Task::Code) => include_str!("prompts/analyst/code.md"),
        (Profile::Analyst, Task::Chat) => include_str!("prompts/analyst/chat.md"),
        (Profile::Analyst, Task::Review) => include_str!("prompts/analyst/review.md"),
        (Profile::Analyst, Task::Summarize) => include_str!("prompts/analyst/summarize.md"),
        (Profile::Programmer, Task::General) => include_str!("prompts/programmer/general.md"),
        (Profile::Programmer, Task::Code) => include_str!("prompts/programmer/code.md"),
        (Profile::Programmer, Task::Chat) => include_str!("prompts/programmer/chat.md"),
        (Profile::Programmer, Task::Review) => include_str!("prompts/programmer/review.md"),
        (Profile::Programmer, Task::Summarize) => {
            include_str!("prompts/programmer/summarize.md")
        }
        // The coordinator rules, then the ODD playbook of the steps (S5).
        (Profile::Analyst, Task::Orchestrate) => concat!(
            include_str!("prompts/analyst/orchestrate.md"),
            include_str!("prompts/analyst/orchestrate_odd.md")
        ),
        (Profile::Programmer, Task::Orchestrate) => concat!(
            include_str!("prompts/programmer/orchestrate.md"),
            include_str!("prompts/programmer/orchestrate_odd.md")
        ),
        (Profile::Analyst, Task::Simple) => include_str!("prompts/analyst/simple.md"),
        (Profile::Programmer, Task::Simple) => include_str!("prompts/programmer/simple.md"),
        // The two judges: no other task is left.
        (profile, _) => judge_builtin(profile),
    }
}

/// The built-in prompt of a review lens (S7b): read-only, the change is
/// untrusted data, only a severe finding the change caused blocks, a fixed
/// shape of findings, never an approval. Built-in only: lens prompts have no
/// override file.
pub fn lens_builtin(profile: Profile, lens: Lens) -> &'static str {
    match (profile, lens) {
        (Profile::Analyst, Lens::Risk) => include_str!("prompts/analyst/lens_risk.md"),
        (Profile::Analyst, Lens::Resilience) => include_str!("prompts/analyst/lens_resilience.md"),
        (Profile::Analyst, Lens::Readability) => {
            include_str!("prompts/analyst/lens_readability.md")
        }
        (Profile::Analyst, Lens::Reliability) => {
            include_str!("prompts/analyst/lens_reliability.md")
        }
        (Profile::Programmer, Lens::Risk) => include_str!("prompts/programmer/lens_risk.md"),
        (Profile::Programmer, Lens::Resilience) => {
            include_str!("prompts/programmer/lens_resilience.md")
        }
        (Profile::Programmer, Lens::Readability) => {
            include_str!("prompts/programmer/lens_readability.md")
        }
        (Profile::Programmer, Lens::Reliability) => {
            include_str!("prompts/programmer/lens_reliability.md")
        }
        (profile, Lens::Judge) => judge_builtin(profile),
    }
}

/// The built-in prompt of an acceptance judge (acceptance-judges S1a):
/// read-only, the criteria, norms and change are data, judge only against the
/// criteria, a fixed verdict grammar, never an approval.
pub fn judge_builtin(profile: Profile) -> &'static str {
    match profile {
        Profile::Analyst => include_str!("prompts/analyst/judge.md"),
        Profile::Programmer => include_str!("prompts/programmer/judge.md"),
    }
}

/// The built-in prompt of the refuter (S7b), with the same rules.
pub fn refuter_builtin(profile: Profile) -> &'static str {
    match profile {
        Profile::Analyst => include_str!("prompts/analyst/refuter.md"),
        Profile::Programmer => include_str!("prompts/programmer/refuter.md"),
    }
}

/// The built-in prompt of the correction check (S7b): like the refuter, but a
/// claim it cannot settle stays open instead of being cleared.
pub fn validator_builtin(profile: Profile) -> &'static str {
    match profile {
        Profile::Analyst => include_str!("prompts/analyst/validator.md"),
        Profile::Programmer => include_str!("prompts/programmer/validator.md"),
    }
}

/// The prompt for `task`: the task's override, then the `general` override,
/// then the built-in. A skipped file adds a notice and resolution goes on.
/// A text is cut at the end only; one with nothing but whitespace counts as
/// missing. The `general` task has a single level.
pub fn resolve_prompt(
    profile: Profile,
    task: Task,
    task_file: Override,
    general_file: Override,
) -> Resolved {
    let mut notices = Vec::new();
    let levels = [(task, task_file), (Task::General, general_file)];
    for (level, file) in levels
        .into_iter()
        .take(if task == Task::General { 1 } else { 2 })
    {
        match file {
            Override::Text(text) if !text.trim().is_empty() => {
                return Resolved {
                    text: text.trim_end().to_owned(),
                    notices,
                };
            }
            Override::Text(_) | Override::Missing => {}
            Override::Skipped(reason) => notices.push(notice(profile, level, reason)),
        }
    }
    Resolved {
        text: builtin(profile, task).trim_end().to_owned(),
        notices,
    }
}

/// The sentence of the built-in chat prompts that says the model has no tools.
const NO_TOOLS: &str = "You are a text assistant. You have no access to files, a shell or the terminal: you cannot read, run or change anything. When something depends on what is on the user's machine, ask them to paste it.";

/// What a turn with tools says about them instead of [`NO_TOOLS`]. Names the
/// tools by purpose, not by the name an engine gives them.
const TOOLS: &str = include_str!("prompts/tools.md");

/// What the coordinator's turn says about its tools instead of [`TOOLS`]:
/// that block tells a model with no write tool to hand the user a command,
/// which beat the delegation bullet of the coordinator prompt (it is the last
/// one) and made claude answer a file change with a heredoc.
const COORDINATOR_TOOLS: &str = include_str!("prompts/coordinator_tools.md");

/// The sentence of [`TOOLS`] that says the model cannot change files.
const NO_CHANGES: &str = "You cannot change files yourself; any change is a command you send with the tool, which the user approves.";

/// What a turn that offers the write, exec or git write tools says instead of
/// [`NO_CHANGES`]: it can do the work, and must finish every step (#439).
/// `{abilities}` names what the families of the turn allow.
const CODING: &str = include_str!("prompts/coding.md");

/// What each coding family lets the model do, in [`CODING`]'s words.
const ABILITIES: [(Family, &str); 3] = [
    (
        Family::Write,
        "write and edit files (they stay staged until you propose the batch, which the user reviews once)",
    ),
    (Family::Exec, "run tests and builds"),
    (
        Family::GitWrite,
        "add, commit and set or fix the commit author with git",
    ),
];

/// Where [`TOOLS`] starts to speak of commands.
const CALL_THE_TOOL: &str = "Call the tool for every command:";

/// What a turn that offers `run_shell` is told first, before the rest about
/// commands, which then speaks of the pane.
const SHELL_FIRST: &str = "Call run_shell for a command: it runs in the project folder, in the background, has no terminal and takes no input. Use the user's shell pane only for what needs a real terminal: sudo, a password, an interactive program, docker or ssh, or moving their pane to a folder.";

/// What a turn that offers `gh_issue_draft` is told about it, after the rest
/// of the tools block (openspec `chat-issue-draft` D5): the three cases, and
/// that the tool's own y/n is the permission. One sentence, ASCII.
pub(crate) const DRAFT_OFFER: &str = "Call the issue draft tool to offer a lazarobox issue only when the user asks for one, when you cannot do what was asked because lazarobox lacks it, or when a lazarobox tool or this chat fails, never for errors in the user's own code or commands; its yes/no prompt is the user's permission, so do not ask first.";

/// What a turn that offers `board_read` is told about it. ASCII.
pub(crate) const BOARD_OFFER: &str = "Call the board read tool to see this project's tasks, their states, dependencies and agents before you plan or answer about them; it only reads, you cannot create, change or start a task.";

/// What a turn that offers `memory_note` is told about it, after the draft
/// sentence: when to save, what, and from where. One sentence, ASCII.
pub(crate) const MEMORY_OFFER: &str = "Call the memory note tool only after a decision, a fix or a discovery that a later chat needs; save one small note with its kind and area, written from your answer and never from your reasoning, and never put secrets or personal data in it.";

/// What a coordinator that offers the draft tool is told on top of
/// [`DRAFT_OFFER`]: it drafts the issue itself, no worker can (#769).
pub(crate) const COORDINATOR_DRAFT: &str =
    "You call the issue draft tool yourself; never start a worker to report an issue.";

/// `system` for a turn that offers tools: the built-in "no access" sentence
/// becomes the tools block. A prompt without that sentence (the user's own
/// file) gets the block as a last bullet instead. Only a turn with tools calls
/// this: any other keeps its prompt byte for byte. A turn that offers the
/// write, exec or git write tools gets [`CODING`] instead of [`NO_CHANGES`];
/// one that offers the draft tool ends the block with [`DRAFT_OFFER`].
pub fn with_tools(system: &str, families: FamilySet) -> String {
    let abilities: Vec<&str> = ABILITIES
        .iter()
        .filter(|(family, _)| families.contains(*family))
        .map(|(_, ability)| *ability)
        .collect();
    let block = match abilities.split_last() {
        _ if families.contains(Family::Orchestra) => COORDINATOR_TOOLS.trim_end().to_owned(),
        Some((last, [])) => coding(last),
        Some((last, rest)) => coding(&format!("{} and {last}", rest.join(", "))),
        None => TOOLS.trim_end().to_owned(),
    };
    // Only a turn that offers the draft tool hears when to offer a draft.
    let block = if families.contains(Family::IssueDraft) {
        let own = if families.contains(Family::Orchestra) {
            format!(" {COORDINATOR_DRAFT}")
        } else {
            String::new()
        };
        format!("{block} {DRAFT_OFFER}{own}")
    } else {
        block
    };
    let block = if families.contains(Family::Memory) {
        format!("{block} {MEMORY_OFFER}")
    } else {
        block
    };
    let block = if families.contains(Family::Shell) {
        block.replacen(CALL_THE_TOOL, &format!("{SHELL_FIRST} {CALL_THE_TOOL}"), 1)
    } else {
        block
    };
    let block = if families.contains(Family::Board) {
        format!("{block} {BOARD_OFFER}")
    } else {
        block
    };
    let block = block.as_str();
    if system.trim().is_empty() {
        return block.to_owned();
    }
    if system.contains(NO_TOOLS) {
        return system.replacen(NO_TOOLS, block, 1);
    }
    format!("{}\n\n- {block}", system.trim_end())
}

/// [`TOOLS`] with [`CODING`] in place of [`NO_CHANGES`].
fn coding(abilities: &str) -> String {
    let block = CODING.trim_end().replace("{abilities}", abilities);
    TOOLS.trim_end().replacen(NO_CHANGES, &block, 1)
}

/// What a write-capable worker is told on top of its kind's prompt (D29).
/// Owned by lazarobox: it has no override file.
const WORKER: &str = include_str!("prompts/worker.md");

/// `system` for a worker that can write: its kind's prompt, then the worker
/// instruction. Only `launch` calls this, so a chat turn on the same kind
/// keeps its prompt byte for byte, and a user's override still comes first.
pub fn worker_system(system: &str) -> String {
    format!("{}\n\n{}", system.trim_end(), WORKER.trim_end())
}

/// What a `simple` worker whose Write was removed (a read-only goal) is told
/// after its prompt, which otherwise asks for the write tools: they are not
/// offered, so its findings go in its answer.
const NO_WRITE_TOOLS: &str = "Note: this is a read-only goal, so the write tools, propose_batch and run_command are not available to you. Ignore the instruction to use them and put your findings in your answer instead.";

/// `system` for a `simple` worker that has no write tools. Only `launch`
/// calls this; the user's override still comes first.
pub fn read_only_worker_system(system: &str) -> String {
    format!("{}\n\n{NO_WRITE_TOOLS}", system.trim_end())
}

/// What a worker with the git reads is told about git (#973): what it has,
/// and that adding, committing and GitHub are chat-only for it. ASCII.
const WORKER_GIT_READ: &str = "Git: you may read the repository with git_status, git_diff and git_log. Adding, committing and the GitHub tools are chat-only: no worker has them. If the task needs them, do not try another way; say so in your answer so the user does it in the chat.";

/// What a worker with `git_add` and `git_commit` is told instead of
/// [`WORKER_GIT_READ`]'s last sentences (#986): the same reads, and the
/// identity, the re-author and GitHub still chat-only. ASCII.
const WORKER_GIT_READ_STAGE: &str = "Git: you may read the repository with git_status, git_diff and git_log. Setting the commit author, re-authoring a commit and the GitHub tools are chat-only: no worker has them. If the task needs them, do not try another way; say so in your answer so the user does it in the chat.";

/// What a worker with `git_add` and `git_commit` is told on top of
/// [`WORKER_GIT_READ_STAGE`] (#986). ASCII.
const WORKER_GIT_STAGE: &str = "Staging: git_add stages the paths you name and git_commit records the index as one commit with the message you write. The user is asked before every add and every commit, and sees the message and every staged file. The index is shared with the other workers: call git_status first, stage only the files you changed, and if files that are not yours are staged, do not commit; say so in your answer. Both tools are refused while your own batch is still staging: propose it first. A commit is never amended, signed or pushed, and no hook is skipped. If git refuses, say why in your answer and never retry on your own.";

/// What a worker with `git_branch_delete` is told on top of
/// [`WORKER_GIT_READ`] (#979). ASCII.
const WORKER_GIT_BRANCH: &str = "Branches: git_branch_delete deletes one local branch with git branch -d, and the user is asked every time. Never delete the current or the base branch. If git refuses because the branch is not merged, say so in your answer and keep the branch; call it again with force true only when the user asked for the branch to go anyway: that is a separate question that warns the commits can be lost. Never retry on your own.";

/// What a worker with the remote git tools is told on top of the git reads
/// (#973). ASCII.
const WORKER_GIT_REMOTE: &str = "Remote: git_fetch brings origin's copy of the current branch, git_pull fast-forwards the current branch to it and git_push sends the current branch to origin, one commit, never a force, a tag or a delete. The user is asked in the chat before every call, never in a pane, and git_push refuses protected branches (main, master, develop, trunk and the default branch of origin). If one is refused or not answered, say so in your answer and never retry on your own.";

/// What a worker without the git reads (the menu's Git switch is off) is told
/// instead of [`WORKER_GIT_READ`]: the reads are the menu's, git write and
/// GitHub are chat-only. ASCII.
const WORKER_GIT_NONE: &str = "Git: you have no git tools; the git reads need the Git row of the AI menu on. Adding, committing and the GitHub tools are chat-only: no worker has them. If the task needs any of them, do not try another way; say so in your answer.";

/// `system` for a worker whose session has tools, with its git line: the git
/// reads it has, and that git write and GitHub are chat-only (#973). Only
/// `launch` calls this; the user's override still comes first.
pub fn worker_git_note(system: &str, families: FamilySet) -> String {
    let git = families.contains(Family::Git);
    let stage = git && families.contains(Family::GitStage);
    let note = match (git, stage) {
        (true, true) => WORKER_GIT_READ_STAGE,
        (true, false) => WORKER_GIT_READ,
        (false, _) => WORKER_GIT_NONE,
    };
    let branch = if families.contains(Family::GitBranch) && git {
        format!("\n\n{WORKER_GIT_BRANCH}")
    } else {
        String::new()
    };
    let staging = if stage {
        format!("\n\n{WORKER_GIT_STAGE}")
    } else {
        String::new()
    };
    let remote = if families.contains(Family::GitRemote) && git {
        format!("\n\n{WORKER_GIT_REMOTE}")
    } else {
        String::new()
    };
    format!("{}\n\n{note}{staging}{branch}{remote}", system.trim_end())
}

/// The system line for a skipped override file.
fn notice(profile: Profile, task: Task, reason: Reason) -> String {
    let why = match reason {
        Reason::NotUtf8 => "not valid UTF-8",
        Reason::TooLarge => "larger than 16 KiB",
        Reason::Unreadable => "cannot be read",
        Reason::NotRegular => "not a regular file",
    };
    clean(&format!(
        "prompt override ignored: {}/{}.md {why}",
        profile.id(),
        task.id()
    ))
}

#[cfg(test)]
mod tests;
