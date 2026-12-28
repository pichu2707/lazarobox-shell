//! Bringing a finished task's work back into its base branch (`M` on the
//! board). Pure: what is asked of the git thread, what it answers and the
//! lines the board shows. The commands run on the git thread.

use super::TaskId;
use crate::core::ai::sanitize::visible;

/// What the git thread is asked about one task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Ask {
    pub id: TaskId,
    pub branch: String,
    /// The task's worktree, when the record says.
    pub worktree: Option<String>,
    /// The branch the task was made from, when the record says.
    pub base: Option<String>,
    /// The commit the branch started at.
    pub start: Option<String>,
    /// `None` only looks; `Some` merges this commit, if the branch is still
    /// on it and every rule still holds.
    pub expect: Option<String>,
    /// With `expect`: the branch the question said would receive it.
    pub into: Option<String>,
}

/// A merge that can be made.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Plan {
    pub branch: String,
    /// The branch the main checkout is on, which receives the commits.
    pub target: String,
    /// The main checkout.
    pub folder: String,
    pub commits: u64,
    /// The commit of the branch that was shown, and the only one merged.
    pub tip: String,
    pub start: String,
}

/// What the git thread found or did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// It can be merged: ask.
    Ready(Plan),
    /// The branch moved since it was shown: ask again.
    Moved(Plan),
    /// It cannot be merged: why, and what to do next.
    Refused(String),
    /// The merge would conflict in these files; the checkout is as it was.
    Conflict(Plan, Vec<String>),
    Merged(Plan),
}

/// The most conflicting files named; the rest are counted.
const FILES_SHOWN: usize = 8;

/// The rows of the question, before wrapping. What `y` needs comes first.
pub fn question(id: TaskId, title: &str, plan: &Plan, moved: bool) -> Vec<String> {
    let mut lines = Vec::new();
    if moved {
        lines.push("The branch moved or the checkout switched. Check it again.".to_owned());
    }
    let s = if plan.commits == 1 { "" } else { "s" };
    lines.extend([
        format!("into:    {}", visible(&plan.target)),
        format!("brings:  {} commit{s}", plan.commits),
        format!("folder:  {}", plan.folder),
        format!("Merge #{} {title}", id.0),
        format!("from:    {}", visible(&plan.branch)),
        "y merges · n or Esc cancels".to_owned(),
    ]);
    lines
}

/// How many rows of [`question`] must be on the screen for `y`: the target,
/// the count and the folder, and the line that says it changed.
pub fn needed(moved: bool) -> usize {
    3 + usize::from(moved)
}

/// The rows that say why nothing was merged.
pub fn refusal(id: TaskId, why: &str) -> Vec<String> {
    vec![
        format!("#{} was not merged.", id.0),
        why.to_owned(),
        "Any key closes this.".to_owned(),
    ]
}

/// The rows of a conflict: the files, and how to go on.
pub fn conflict(id: TaskId, plan: &Plan, files: &[String]) -> Vec<String> {
    // The way on comes before the files: a short window cuts the end.
    let mut lines = vec![
        format!("#{} was not merged: it conflicts.", id.0),
        format!("{} is as it was.", plan.folder),
        format!(
            "To go on: in the task's worktree run git merge {}, resolve and commit, then press M again.",
            visible(&plan.target)
        ),
        "Conflicts in:".to_owned(),
    ];
    let shown = files.iter().take(FILES_SHOWN);
    lines.extend(shown.map(|f| format!("  {f}")));
    if let Some(more) = files.len().checked_sub(FILES_SHOWN).filter(|n| *n > 0) {
        lines.push(format!("  and {more} more"));
    }
    lines.push("Any key closes this.".to_owned());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_characters_in_a_branch_name_are_written_out() {
        let plan = Plan {
            branch: "task/\u{202e}a".to_owned(),
            target: "ma\u{2066}in".to_owned(),
            folder: "/srv/app".to_owned(),
            commits: 1,
            tip: "def".to_owned(),
            start: "abc".to_owned(),
        };
        let asked = question(TaskId(1), "t", &plan, false);
        let conflicted = conflict(TaskId(1), &plan, &[]);
        let text = [asked, conflicted].concat().join("\n");
        assert!(!text.contains(['\u{202e}', '\u{2066}']), "{text:?}");
        assert!(text.contains("202") && text.contains("2066"), "{text}");
    }
}
