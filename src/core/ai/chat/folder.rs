//! Which folders a chat may work in (chat-folder, design D2/D3). Pure: the
//! disk is read by the runtime, which hands the resolved path and the secret
//! roots of one tool call to [`judge`].

use std::path::{Path, PathBuf};

use super::{ChatState, Phase, folder_picker::FolderPicker, store::StoreCmd};
use crate::core::ai::{
    config::RepoPolicy,
    sanitize::clean,
    tools::paths::{SecretRoots, normalize},
};
use crate::core::layout::PaneId;

/// A folder the runtime resolved and judged.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Probed {
    /// The resolved absolute path: the one stored, shown and used.
    pub path: PathBuf,
    pub verdict: Verdict,
    /// Under WSL, the folder lies on a Windows drive: writes there need the
    /// user's grant (openspec `wsl-drive-access` D8).
    pub drive: bool,
    /// When the folder lies in a linked git worktree, the main repository
    /// it belongs to (project-engine-policy: a task's worktree is a sibling
    /// of its repository). `None` when it is not one, or the link cannot be
    /// read: the folder's own rule applies then, never a looser one.
    pub main_repo: Option<PathBuf>,
    /// The project an entry of the menu's `This project` row would name: the
    /// main repository of a linked worktree, else the git root of the folder.
    /// `None` outside git.
    pub project_root: Option<PathBuf>,
    /// The repository file that makes the folder local only, when one does
    /// (project-engine-policy, A repository file can only tighten).
    pub policy: Option<RepoPolicy>,
}

/// Why a folder is being probed, so the answer reaches the right flow.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Purpose {
    /// The user typed `/cd`; the token names the request, so a stale
    /// answer (an earlier or an edited command) is told apart.
    Cd(u64),
    /// The check made when the user presses `y`: the folder is resolved once
    /// more, and must still be the one that was asked about.
    Confirm(u64),
    /// A conversation was resumed with a stored folder; the token names the
    /// request, so the answer of an earlier resume is told apart.
    Resume(u64),
    /// The folder picker chose a folder; the token is the picker id, so the
    /// answer for a closed picker is told apart.
    Pick(u64),
    /// A chat pane was just opened in the folder of its source pane.
    Open,
}

/// The argument of `/cd`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CdArg {
    /// `/cd` alone.
    Missing,
    /// The rest of the line, trimmed, unquoted.
    Path(String),
}

/// What a composer text is.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Command {
    /// A normal message, sent as typed.
    Plain,
    /// `//cd …`: a message that starts with `/cd`, sent with one slash less.
    Escaped(String),
    /// The user-only `/cd` command.
    Cd(CdArg),
    /// The user-only `/cost` command (ai-cost): shows the usage view.
    Cost,
    /// `/cost` followed by text: refused with a notice, nothing is sent.
    CostArgs,
    /// The user-only `/agents` command: opens the agent overview.
    Agents,
    /// `/agents` followed by text: refused with a system line, nothing is sent.
    AgentsArgs,
    /// The user-only `/memory` command (chat-memory-local).
    Memory(MemoryArg),
    /// The user-only `/github` command: asks to let this chat read the
    /// repository's issues and pull requests.
    Github,
    /// `/github` followed by text: refused with a notice, nothing is sent.
    GithubArgs,
    /// The user-only `/applied` command (chat-write-grant): lists the batches
    /// applied without review, read-only.
    Applied,
    /// `/applied` followed by text: refused with a notice, nothing is sent.
    AppliedArgs,
    /// The user-only `/write` command: asks to turn Write on for this chat.
    Write,
    /// `/write` followed by text: refused with a usage line, nothing is sent.
    WriteArgs,
    /// The user-only `/exec` command: asks to turn Exec on for this chat, on
    /// the same path as `/write` (D16).
    Exec,
    /// `/exec` followed by text: refused with a usage line, nothing is sent.
    ExecArgs,
    /// The user-only `/feedback` command: opens the Feedback form with the
    /// text that follows it, trimmed.
    Feedback(String),
    /// The user-only `/tasks` command (task-board): opens the board.
    Tasks,
    /// `/tasks` followed by text: refused with a notice, nothing is sent.
    TasksArgs,
}

/// What follows `/memory`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemoryArg {
    /// `/memory why`: what the last turn injected, and why.
    Why,
    /// `/memory`: the panel of the project notes.
    Panel,
    /// Anything else: refused with a usage line, nothing is sent.
    Other,
}

/// Reads a composer text. Only the exact tokens `/cd`, `/cost`, `/agents`, `/applied`, `/memory`, `/github`,
/// `/write`, `/exec`, `/tasks` and `/feedback` are commands (the text is the token, or
/// the token followed by whitespace); `//cd`, `//cost`, `//agents`, `//github`,
/// `//write`, `//exec` and `//feedback` escape them.
pub fn parse_command(text: &str) -> Command {
    let text = text.trim();
    let (token, rest) = match text.find(char::is_whitespace) {
        Some(at) => (&text[..at], text[at..].trim()),
        None => (text, ""),
    };
    match token {
        "/cd" if rest.is_empty() => Command::Cd(CdArg::Missing),
        "/cd" => Command::Cd(CdArg::Path(
            rest.lines().next().unwrap_or("").trim().to_owned(),
        )),
        "/cost" if rest.is_empty() => Command::Cost,
        "/cost" => Command::CostArgs,
        "/agents" if rest.is_empty() => Command::Agents,
        "/agents" => Command::AgentsArgs,
        "/memory" if rest == "why" => Command::Memory(MemoryArg::Why),
        "/memory" if rest.is_empty() => Command::Memory(MemoryArg::Panel),
        "/memory" => Command::Memory(MemoryArg::Other),
        "/github" if rest.is_empty() => Command::Github,
        "/github" => Command::GithubArgs,
        "/applied" if rest.is_empty() => Command::Applied,
        "/applied" => Command::AppliedArgs,
        "/write" if rest.is_empty() => Command::Write,
        "/write" => Command::WriteArgs,
        "/exec" if rest.is_empty() => Command::Exec,
        "/exec" => Command::ExecArgs,
        "/feedback" => Command::Feedback(rest.to_owned()),
        "/tasks" if rest.is_empty() => Command::Tasks,
        "/tasks" => Command::TasksArgs,
        "//cd" | "//cost" | "//agents" | "//applied" | "//memory" | "//github" | "//write"
        | "//exec" | "//feedback" | "//tasks" => Command::Escaped(text[1..].to_owned()),
        _ => Command::Plain,
    }
}

/// The folder a typed path names, by text alone: `~` and `~/x` from `home`,
/// a relative path from `current` (`None` when there is no folder to read it
/// against), `.` and `..` folded.
pub fn expand(arg: &str, home: &Path, current: Option<&Path>) -> Option<PathBuf> {
    let path = if arg == "~" {
        home.to_path_buf()
    } else if let Some(rest) = arg.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(arg).is_absolute() {
        PathBuf::from(arg)
    } else {
        current?.join(arg)
    };
    Some(normalize(&path))
}

/// What a resolved, existing directory is for a chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Inside HOME and allowed: the tools accept it as a root.
    Concrete,
    /// HOME itself: only an explicit choice.
    Home,
    /// A folder that holds HOME (`/home`): only an explicit choice.
    AboveHome,
    /// Outside HOME and not a secret root: the tools refuse it as a root.
    Outside,
    /// Under WSL, a broad Windows drive folder (a drive root, its `Users`
    /// folder or a profile root): only an explicit choice.
    BroadDrive,
}

/// Why a folder cannot be a chat folder.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    NotFound,
    NotAFolder,
    NotAllowed,
    Root,
}

impl Refusal {
    /// The short reason shown to the user.
    pub fn text(self) -> &'static str {
        match self {
            Self::NotFound => "folder not found",
            Self::NotAFolder => "not a folder",
            Self::NotAllowed => "not allowed",
            Self::Root => "/ is not a valid chat folder",
        }
    }
}

/// Judges an already resolved directory (no symlinks, no `..`) against the
/// roots the tools use. `/` is refused outright.
pub fn judge(real: &Path, roots: &SecretRoots) -> Result<Verdict, Refusal> {
    if real.parent().is_none() {
        return Err(Refusal::Root);
    }
    if real == roots.home() {
        return Ok(Verdict::Home);
    }
    if roots.home().starts_with(real) {
        return Ok(Verdict::AboveHome);
    }
    if real.starts_with(roots.home()) {
        return if roots.judge_real(real) {
            Ok(Verdict::Concrete)
        } else {
            Err(Refusal::NotAllowed)
        };
    }
    // Under WSL, a Windows drive folder follows the drive read policy.
    if roots.on_drive(real) {
        return match (roots.judge_real(real), roots.drives().is_broad(real)) {
            (false, _) => Err(Refusal::NotAllowed),
            (true, true) => Ok(Verdict::BroadDrive),
            (true, false) => Ok(Verdict::Concrete),
        };
    }
    if roots.holds_secret(real) {
        return Err(Refusal::NotAllowed);
    }
    Ok(Verdict::Outside)
}

/// What a folder change left for the caller to do.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FolderChange {
    pub old: Option<PathBuf>,
    /// The prompt was prepared and is dropped: prepare it again now.
    pub prompt_now: bool,
}

impl ChatState {
    /// Makes `new` (a probed, resolved folder) the chat's folder and
    /// invalidates what was pinned to the old one: the system prompt, and a
    /// tag proposed for a conversation nothing was saved for. Adds the
    /// visible line and the once-only notice for the model.
    pub fn set_folder(&mut self, new: PathBuf) -> FolderChange {
        let old = self.origin_cwd.replace(new.clone());
        self.unresolved = false;
        // A drive grant is for the folder it was given in only.
        self.drive_grant = None;
        self.drop_delegate();
        let show = |path: Option<&Path>| {
            path.map_or_else(|| "unknown".to_owned(), |p| clean(&p.to_string_lossy()))
        };
        let (from, to) = (show(old.as_deref()), show(Some(&new)));
        let prompt_now = self.invalidate_prompt();
        self.reset_memory_for_folder();
        if !self.tags_edited && self.store.is_fresh() {
            self.tag = None;
        }
        self.push_system_line(format!("folder changed: {from} -> {to}"));
        self.tell(format!(
            "The chat's folder changed from {from} to {to}. Paths from earlier \
             messages may not exist; tool paths are now relative to {to}."
        ));
        FolderChange { old, prompt_now }
    }

    /// The folder picker, while it is shown instead of the conversation.
    pub fn folder_picker(&self) -> Option<&FolderPicker> {
        self.folder_picker.as_ref()
    }

    pub fn folder_picker_mut(&mut self) -> Option<&mut FolderPicker> {
        self.folder_picker.as_mut()
    }

    /// Shows an empty picker named `id`; typed relative paths read against the folder
    /// the chat has now. `current` is the broad folder the pane had, offered
    /// as the first candidate.
    pub fn open_folder_picker(&mut self, id: u64, home: PathBuf, current: Option<PathBuf>) {
        self.folder_picker =
            Some(FolderPicker::new(id, home, self.origin_cwd.clone()).with_current(current));
    }

    pub fn close_folder_picker(&mut self) {
        self.folder_picker = None;
    }

    /// Puts back the folder a resumed conversation was stored with. Unlike
    /// [`set_folder`](Self::set_folder) this is not a change for the model
    /// (the earlier messages were made there): it is told where the
    /// conversation is, once. The resumed engram session stays unless the
    /// project of the chat has to be resolved again.
    pub fn restore_folder(&mut self, new: PathBuf) -> FolderChange {
        let old = self.origin_cwd.replace(new.clone());
        self.unresolved = false;
        // A drive grant is for the folder it was given in only.
        self.drive_grant = None;
        self.drop_delegate();
        let to = clean(&new.to_string_lossy());
        let prompt_now = self.invalidate_prompt();
        self.restore_memory_for_folder();
        self.push_system_line(format!("folder restored: {to}"));
        self.tell(format!("This conversation's folder is {to}."));
        FolderChange { old, prompt_now }
    }

    /// The stored conversation this chat saves to, once it exists.
    pub fn stored_conversation(&self) -> Option<i64> {
        self.store.conversation()
    }

    /// The command that keeps `folder` with the conversation, when it is
    /// stored already (a fresh one carries the folder in its `Create`).
    pub fn store_set_folder(&self, pane: PaneId, folder: PathBuf) -> Option<StoreCmd> {
        self.store.set_folder(pane, folder)
    }

    /// Why the folder cannot change now, in the order the user is told (design
    /// D4). `running` says a command typed for this chat runs in a pane: the
    /// app owns the run slots.
    pub fn folder_busy(&self, running: bool) -> Option<&'static str> {
        if self.approvals.pending().is_some() {
            Some("an approval is pending")
        } else if running {
            Some("a command is running")
        } else if self.phase != Phase::Idle || self.compaction.running() || self.digest.running() {
            Some("the model is answering")
        } else if self.batch_badge.is_some() || self.orphan.is_some() {
            Some("writes are staged or proposed")
        } else if !self.pending_save_ids().is_empty() {
            Some("a note is still being saved")
        } else if self.note_editor().is_some() || self.summary_draft().is_some() {
            Some("a note or summary is open")
        } else {
            None
        }
    }
}

/// Whether a verdict opens the picker. Never silently chosen; only the folder
/// the pane had can be a candidate row of its own (`Source::Current`), and
/// then only when the picker accepts it (`typed`).
pub fn is_broad(verdict: Verdict) -> bool {
    !matches!(verdict, Verdict::Concrete)
}

/// The verdict of a folder the user typed (picker field or `/cd`): the tools
/// refuse an outside folder as a root, so a typed one is `not allowed`.
pub fn typed(result: Result<Verdict, Refusal>) -> Result<Verdict, Refusal> {
    match result {
        Ok(Verdict::Outside) => Err(Refusal::NotAllowed),
        other => other,
    }
}
