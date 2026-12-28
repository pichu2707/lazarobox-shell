//! The merge check's verdict (task-board S6): what the pull request of a
//! task's branch, or the local refs without `gh`, say about the task. Pure:
//! the commands run on the git thread.

use serde_json::Value;

use super::{Task, TaskId, TaskState, launch::refname_ok};
use crate::core::ai::chat::wrap::{text_width, wrap_words};

/// The key of `Task::extra` that holds the PR state the last check saw.
const SEEN_KEY: &str = "pr_seen";
/// The commands the check may run end with these `gh` arguments: read-only.
const GH_FIELDS: &str = "number,state,mergedAt,headRefOid,baseRefName";

/// What a pull request is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrState {
    Open,
    Merged,
    /// Closed without merging.
    Closed,
}

impl PrState {
    fn label(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }

    fn from_label(label: &str) -> Option<PrState> {
        [Self::Open, Self::Merged, Self::Closed]
            .into_iter()
            .find(|s| s.label() == label)
    }
}

/// A pull request of the branch.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pr {
    pub number: u64,
    pub state: PrState,
}

/// What the git thread found for one task.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Found {
    /// `gh` answered: the pull request that counts, if the branch has one.
    Gh(Option<Pr>),
    /// Without `gh`: the local refs. `tip` is the branch's commit and `start`
    /// the commit it was made from.
    Local {
        tip: String,
        start: Option<String>,
        ancestor: bool,
        /// The main checkout, when it is on the base itself and a merge
        /// there lands on it (the base is a local branch, and the task
        /// started on it).
        here: Option<String>,
    },
    /// `gh` says the branch's pull request was merged into another branch
    /// than the repo's base, named here: it moves nothing.
    Elsewhere(String),
    /// Nothing could be read.
    Unread,
}

/// What a check changes in one task.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Verdict {
    /// The state to move to; only ever forward.
    pub state: Option<TaskState>,
    /// The pull request number to record.
    pub pr: Option<u64>,
    /// The PR state to remember, when it differs from the one remembered.
    pub seen: Option<PrState>,
    /// The PR was closed without merging: a notice, no change.
    pub closed: bool,
    /// The answer came from the local refs: as of the last fetch.
    pub local: bool,
}

impl Verdict {
    /// Whether the task record changes.
    pub fn changes(&self) -> bool {
        self.state.is_some() || self.pr.is_some() || self.seen.is_some()
    }
}

fn rank(state: TaskState) -> u8 {
    match state {
        TaskState::Todo => 0,
        TaskState::Doing => 1,
        TaskState::Review => 2,
        TaskState::Done => 3,
    }
}

/// The PR state the last check saw for `task`.
pub fn pr_seen(task: &Task) -> Option<PrState> {
    PrState::from_label(task.extra.get(SEEN_KEY)?.as_str()?)
}

/// What `found` changes in `task`. A task moves forward only, and only when
/// the PR state seen differs from the one seen last time, so a manual move
/// stays where it was put.
pub fn verdict(task: &Task, found: &Found) -> Verdict {
    let (now, number) = match found {
        Found::Gh(Some(pr)) => (Some(pr.state), Some(pr.number)),
        Found::Local {
            tip,
            start,
            ancestor: true,
            ..
        } if start.as_ref().is_some_and(|s| s != tip) => (Some(PrState::Merged), None),
        _ => (None, None),
    };
    let mut verdict = Verdict {
        local: matches!(found, Found::Local { .. }),
        closed: now == Some(PrState::Closed),
        ..Verdict::default()
    };
    let Some(now) = now else { return verdict };
    if Some(now) != pr_seen(task) {
        verdict.seen = Some(now);
        let to = match now {
            PrState::Merged => Some(TaskState::Done),
            PrState::Open => Some(TaskState::Review),
            PrState::Closed => None,
        };
        verdict.state = to.filter(|to| rank(*to) > rank(task.state));
    }
    verdict.pr = number.filter(|n| now != PrState::Closed && task.pr != Some(*n));
    verdict
}

/// Where and what to merge to finish `task`, when it holds commits the base
/// lacks and has no pull request: the local refs read it (tip past its start,
/// not merged), a merge in the main checkout lands on the base, the task is
/// not stacked on another, and no name git or a shell could misread is used.
/// Returns `(branch, main checkout)`.
pub fn finish_branch(task: &Task, found: &Found) -> Option<(String, String)> {
    let Found::Local {
        tip,
        start: Some(start),
        ancestor: false,
        here: Some(project),
    } = found
    else {
        return None;
    };
    let branch = task.branch.as_deref().filter(|b| refname_ok(b))?;
    let own = !task.extra.contains_key(super::stack::STACKED_ON);
    (own && task.pr.is_none() && task.state != TaskState::Done && start != tip)
        .then(|| (branch.to_owned(), project.clone()))
}

/// `path` as one shell word, with the home folder as a `~` outside the quotes
/// so that the shell expands it: `~/Documents/site`, `~/'my site'`.
pub fn shell_project(path: &str, home: Option<&str>) -> String {
    let quote = crate::core::ai::shell_quote;
    let home = home
        .map(|h| h.trim_end_matches('/'))
        .filter(|h| !h.is_empty());
    match home {
        Some(h) if path == h => "~".to_owned(),
        Some(h) => match path.strip_prefix(h).and_then(|r| r.strip_prefix('/')) {
            Some(rest) if !rest.is_empty() => format!("~/{}", quote(rest)),
            _ => quote(path),
        },
        None => quote(path),
    }
}

/// The help rows of such a task, at most `width` columns wide. `project` is
/// the shell word of the main checkout ([`shell_project`]). The command names
/// the folder (`git -C`), so it cannot be run from the task's own worktree
/// and answer "up to date". It breaks, with a trailing ` \`, only between
/// words (after `git -C`, the path and `merge`), never inside one. When a
/// word fits no row it gives the steps in words, wrapped, not a cut command.
pub fn finish_lines(branch: &str, project: &str, width: usize) -> Vec<String> {
    let room = width.saturating_sub(2).max(1);
    let indented = |text: &str| -> Vec<String> {
        (wrap_words(text, room).into_iter())
            .map(|row| format!("  {row}"))
            .collect()
    };
    let tail = "then R (marks it done), close its panes, then c (removes the worktree)";
    let branch = crate::core::ai::shell_quote(branch);
    let pieces = ["git -C", project, "merge", branch.as_str()];
    let mut rows: Vec<String> = Vec::new();
    let mut fits = true;
    for (n, piece) in pieces.iter().enumerate() {
        // Every row but the last ends in ` \`.
        let need = |row: &str, last: bool| 2 + text_width(row) + if last { 0 } else { 2 };
        let last = n == pieces.len() - 1;
        match rows.last_mut() {
            Some(row) if need(&format!("{row} {piece}"), last) <= width => {
                row.push(' ');
                row.push_str(piece);
            }
            _ => {
                fits &= need(piece, last) <= width;
                rows.push((*piece).to_owned());
            }
        }
    }
    let mut lines = Vec::new();
    if fits {
        lines.extend(indented("not merged. Press M, or in a shell pane run:"));
        let last = rows.len() - 1;
        lines.extend(rows.iter().enumerate().map(|(n, row)| {
            let more = if n < last { " \\" } else { "" };
            format!("  {row}{more}")
        }));
        lines.extend(indented(tail));
    } else {
        let words = format!(
            "not merged. Press M, or in a shell in the project's folder run git merge with this task's branch, {tail}"
        );
        lines.extend(indented(&words));
    }
    lines
}

/// Writes `verdict` into `task`.
pub fn apply(task: &mut Task, verdict: &Verdict) {
    if let Some(state) = verdict.state {
        task.state = state;
    }
    if verdict.pr.is_some() {
        task.pr = verdict.pr;
    }
    if let Some(seen) = verdict.seen {
        task.extra
            .insert(SEEN_KEY.to_owned(), Value::String(seen.label().to_owned()));
    }
}

/// The `gh` arguments that list the pull requests of `branch`: read-only, the
/// branch as one argument, nothing else of the task. `None` for a branch name
/// git or `gh` could misread.
pub fn gh_args(branch: &str) -> Option<Vec<String>> {
    refname_ok(branch).then(|| {
        let args = ["pr", "list", "--head", branch, "--state", "all"];
        let json = ["--json", GH_FIELDS];
        args.into_iter().chain(json).map(str::to_owned).collect()
    })
}

/// The base a pull request of `item` merged into, when it says.
fn merged_into(item: &Value) -> Option<&str> {
    let merged = item.get("state").and_then(Value::as_str) == Some("MERGED");
    item.get("baseRefName")
        .and_then(Value::as_str)
        .filter(|_| merged)
}

/// The pull request that counts in `gh`'s JSON: the newest one that is merged
/// or open, else the newest closed. Only `state` says merged, and only a merge
/// into `base` (a branch name as a pull request gives it, with no remote)
/// counts: one into another branch, as a stacked task's into its blocker's, is
/// not the task's merge. `None` when the text is not the list, and when a
/// merged one does not name its base: that is no answer to trust, and the
/// caller reads the local refs instead.
pub fn parse_gh(json: &str, base: &str) -> Option<Option<Pr>> {
    let list: Value = serde_json::from_str(json).ok()?;
    let mut best: Option<Pr> = None;
    for item in list.as_array()? {
        let number = item.get("number")?.as_u64()?;
        let state = match item.get("state")?.as_str()? {
            "MERGED" => PrState::Merged,
            "OPEN" => PrState::Open,
            "CLOSED" => PrState::Closed,
            _ => return None,
        };
        if state == PrState::Merged {
            match merged_into(item) {
                None => return None,
                Some(into) if into != base => continue,
                Some(_) => {}
            }
        }
        let weight = |p: Pr| (p.state != PrState::Closed, p.number);
        let pr = Pr { number, state };
        if best.is_none_or(|b| weight(pr) > weight(b)) {
            best = Some(pr);
        }
    }
    Some(best)
}

/// Whether a pull request in `gh`'s JSON was merged into a branch other than
/// `base`.
pub fn merged_elsewhere(json: &str, base: &str) -> bool {
    let Ok(Value::Array(list)) = serde_json::from_str(json) else {
        return false;
    };
    let other = |p: &Value| merged_into(p).is_some_and(|b| b != base);
    list.iter().any(other)
}

/// What the check says of the pull requests that were merged into another
/// branch, naming the base it compared them with. `None` when there are none.
pub fn elsewhere_line(found: &[(TaskId, Found)]) -> Option<String> {
    let mut base = None;
    let mut ids = Vec::new();
    for (id, f) in found {
        if let Found::Elsewhere(b) = f {
            base.get_or_insert(b);
            ids.push(format!("#{}", id.0));
        }
    }
    let base = base?;
    let ids = ids.join(", ");
    Some(format!(
        "the PR of {ids} was merged into another branch, not {base}"
    ))
}

/// The head commits of the pull requests merged into `base` in `gh`'s JSON
/// (a branch name with no remote, as a pull request names it): a branch whose HEAD
/// is one of them was squashed or rebased into the base. One merged into
/// another branch, as a stacked one is, does not count.
pub fn merged_heads(json: &str, base: &str) -> Vec<String> {
    let Ok(Value::Array(list)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    let text = |p: &Value, key: &str| p.get(key).and_then(Value::as_str).map(str::to_owned);
    let merged = list.iter().filter(|p| {
        text(p, "state").as_deref() == Some("MERGED")
            && text(p, "baseRefName").as_deref() == Some(base)
    });
    merged.filter_map(|p| text(p, "headRefOid")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::tasks::TaskId;

    #[test]
    fn merged_heads_are_only_those_merged_into_the_base() {
        let json = r#"[{"number":1,"state":"MERGED","headRefOid":"aaa","baseRefName":"main"},
            {"number":2,"state":"OPEN","headRefOid":"bbb","baseRefName":"main"},
            {"number":3,"state":"CLOSED","headRefOid":"ccc","baseRefName":"main"},
            {"number":4,"state":"MERGED","headRefOid":"ddd","baseRefName":"dev"},
            {"number":5,"state":"MERGED","headRefOid":"eee"},
            {"number":6,"state":"MERGED","baseRefName":"main"}]"#;
        assert_eq!(merged_heads(json, "main"), ["aaa"]);
        assert_eq!(merged_heads(json, "dev"), ["ddd"]);
        assert!(merged_heads("not json", "main").is_empty());
        assert!(merged_heads(r#"{"state":"MERGED"}"#, "main").is_empty());
    }

    fn task(state: TaskState) -> Task {
        let mut task = Task::new(TaskId(1), "t", 0).unwrap();
        task.state = state;
        task.branch = Some("task/1-t".to_owned());
        task
    }

    #[test]
    fn pr_seen_closed_reads_marker() {
        let mut t = task(TaskState::Doing);
        assert_eq!(pr_seen(&t), None);
        for (label, state) in [
            ("closed", PrState::Closed),
            ("merged", PrState::Merged),
            ("open", PrState::Open),
        ] {
            t.extra.insert(SEEN_KEY.to_owned(), label.into());
            assert_eq!(pr_seen(&t), Some(state), "{label}");
        }
        t.extra.insert(SEEN_KEY.to_owned(), "nonsense".into());
        assert_eq!(pr_seen(&t), None);
    }

    fn pr(number: u64, state: PrState) -> Found {
        Found::Gh(Some(Pr { number, state }))
    }

    fn after(mut task: Task, found: &Found) -> (Task, Verdict) {
        let v = verdict(&task, found);
        apply(&mut task, &v);
        (task, v)
    }

    #[test]
    fn gh_merged_moves_done() {
        for from in [TaskState::Todo, TaskState::Doing, TaskState::Review] {
            let (t, v) = after(task(from), &pr(4, PrState::Merged));
            assert_eq!((t.state, t.pr), (TaskState::Done, Some(4)), "{from:?}");
            assert!(!v.local && !v.closed);
        }
    }

    #[test]
    fn gh_open_no_move() {
        // An open PR moves a todo or doing task to review and records it.
        let (t, _) = after(task(TaskState::Doing), &pr(4, PrState::Open));
        assert_eq!((t.state, t.pr), (TaskState::Review, Some(4)));
        let (t, _) = after(task(TaskState::Todo), &pr(4, PrState::Open));
        assert_eq!(t.state, TaskState::Review);
        // It never moves a done task back.
        let (t, v) = after(task(TaskState::Done), &pr(4, PrState::Open));
        assert_eq!(t.state, TaskState::Done);
        assert_eq!(v.state, None);
    }

    #[test]
    fn gh_closed_unmerged_no_move() {
        let (t, v) = after(task(TaskState::Doing), &pr(4, PrState::Closed));
        assert_eq!((t.state, t.pr), (TaskState::Doing, None));
        assert!(v.closed && v.state.is_none() && v.pr.is_none());
    }

    #[test]
    fn fallback_ancestor_marked_as_of_last_fetch() {
        let found = Found::Local {
            tip: "b".to_owned(),
            start: Some("a".to_owned()),
            ancestor: true,
            here: None,
        };
        let (t, v) = after(task(TaskState::Doing), &found);
        assert_eq!(t.state, TaskState::Done);
        assert!(v.local);
        // Not an ancestor (a squash merge): no move, no claim, still labelled.
        let squash = Found::Local {
            tip: "b".to_owned(),
            start: Some("a".to_owned()),
            ancestor: false,
            here: None,
        };
        let (t, v) = after(task(TaskState::Doing), &squash);
        assert_eq!(t.state, TaskState::Doing);
        assert!(v.local && !v.changes());
    }

    #[test]
    fn fresh_branch_tip_eq_start_not_merged() {
        let same = |start: Option<&str>| Found::Local {
            tip: "a".to_owned(),
            start: start.map(str::to_owned),
            ancestor: true,
            here: None,
        };
        for found in [same(Some("a")), same(None)] {
            let (t, v) = after(task(TaskState::Todo), &found);
            assert_eq!(t.state, TaskState::Todo, "{found:?}");
            assert!(!v.changes());
        }
    }

    #[test]
    fn only_forward_moves() {
        let (t, v) = after(task(TaskState::Done), &pr(4, PrState::Open));
        assert_eq!((t.state, v.state), (TaskState::Done, None));
        let (t, _) = after(task(TaskState::Review), &pr(4, PrState::Open));
        assert_eq!(t.state, TaskState::Review);
        let (t, _) = after(task(TaskState::Done), &Found::Gh(None));
        assert_eq!(t.state, TaskState::Done);
        let (t, _) = after(task(TaskState::Doing), &Found::Unread);
        assert_eq!(t.state, TaskState::Doing);
    }

    #[test]
    fn manual_move_wins() {
        let (mut t, _) = after(task(TaskState::Doing), &pr(4, PrState::Open));
        assert_eq!(t.state, TaskState::Review);
        // Moved back by hand: the same open PR does not pull it forward again.
        t.state = TaskState::Todo;
        let (t, v) = after(t, &pr(4, PrState::Open));
        assert_eq!(t.state, TaskState::Todo);
        assert!(!v.changes());
        // Done by hand with an open PR: stays done.
        let (t, _) = after(task(TaskState::Done), &pr(5, PrState::Open));
        assert_eq!(t.state, TaskState::Done);
    }

    #[test]
    fn moves_only_on_pr_state_change() {
        let (mut t, _) = after(task(TaskState::Doing), &pr(4, PrState::Open));
        // A new state seen moves it; the same state again changes nothing.
        let (merged, _) = after(t.clone(), &pr(4, PrState::Merged));
        assert_eq!(merged.state, TaskState::Done);
        t.state = TaskState::Todo;
        assert!(!verdict(&t, &pr(4, PrState::Open)).changes());
        // A closed state is remembered, so a reopened PR is a change.
        let (mut t, _) = after(t, &pr(4, PrState::Closed));
        assert!(verdict(&t, &pr(4, PrState::Closed)).seen.is_none());
        t.state = TaskState::Doing;
        assert_eq!(
            verdict(&t, &pr(4, PrState::Open)).state,
            Some(TaskState::Review)
        );
    }

    #[test]
    fn gh_readonly_args_only() {
        let args = gh_args("task/1-fix").unwrap();
        assert_eq!(&args[..2], ["pr", "list"]);
        assert!(args.contains(&"task/1-fix".to_owned()));
        let verbs = ["create", "merge", "close", "edit", "comment", "review"];
        assert!(
            args.iter().all(|a| !verbs.contains(&a.as_str())),
            "{args:?}"
        );
        // A hostile branch is refused, never turned into more arguments.
        for bad in ["task/1-x; rm -rf ~", "-x", "a b", ""] {
            assert_eq!(gh_args(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_the_state_says_merged() {
        // A merge date on a PR whose state is not MERGED never moves a task.
        for state in ["OPEN", "CLOSED"] {
            let json =
                format!(r#"[{{"number":3,"state":"{state}","mergedAt":"0001-01-01T00:00:00Z"}}]"#);
            let got = parse_gh(&json, "main").unwrap().unwrap();
            assert_ne!(got.state, PrState::Merged, "{state}");
            let (t, _) = after(task(TaskState::Doing), &Found::Gh(Some(got)));
            assert_ne!(t.state, TaskState::Done, "{state}");
        }
    }

    #[test]
    fn gh_json_picks_the_pr_that_counts() {
        let one = r#"[{"number":3,"state":"CLOSED","mergedAt":null},
            {"number":5,"state":"OPEN","mergedAt":null},
            {"number":4,"state":"MERGED","mergedAt":"2026-01-01T00:00:00Z","baseRefName":"main"}]"#;
        // The newest of the PRs that are not closed counts.
        let open = Pr {
            number: 5,
            state: PrState::Open,
        };
        assert_eq!(parse_gh(one, "main"), Some(Some(open)));
        let reused = r#"[{"number":2,"state":"MERGED","mergedAt":"2026-01-01T00:00:00Z","baseRefName":"main"},
            {"number":6,"state":"OPEN","mergedAt":null}]"#;
        assert_eq!(
            parse_gh(reused, "main"),
            Some(Some(Pr {
                number: 6,
                state: PrState::Open
            }))
        );
        let newer = r#"[{"number":2,"state":"OPEN","mergedAt":null},
            {"number":6,"state":"MERGED","mergedAt":"2026-01-01T00:00:00Z","baseRefName":"main"},
            {"number":9,"state":"CLOSED","mergedAt":null}]"#;
        assert_eq!(
            parse_gh(newer, "main"),
            Some(Some(Pr {
                number: 6,
                state: PrState::Merged
            }))
        );
        assert_eq!(parse_gh("[]", "main"), Some(None));
        assert_eq!(parse_gh("not json", "main"), None);
        assert_eq!(parse_gh(r#"[{"number":1,"state":"WEIRD"}]"#, "main"), None);
    }

    const STACKED: &str = r#"[{"number":8,"state":"MERGED","baseRefName":"task/5-api"}]"#;

    #[test]
    fn parse_gh_other_base_not_merged() {
        // Merged into the blocker's branch: not into the repo base.
        assert_eq!(parse_gh(STACKED, "main"), Some(None));
        let into_main = r#"[{"number":8,"state":"MERGED","baseRefName":"main"}]"#;
        let merged = Pr {
            number: 8,
            state: PrState::Merged,
        };
        assert_eq!(parse_gh(into_main, "main"), Some(Some(merged)));
        // The base is compared as the name the pull request uses, exactly.
        assert_eq!(parse_gh(into_main, "upstream/main"), Some(None));
    }

    #[test]
    fn a_merged_pr_that_does_not_name_its_base_is_not_an_answer() {
        // Not trusted and not dropped: the text is not the list, so the
        // caller falls back to the local refs and says so.
        for item in [
            r#"{"number":8,"state":"MERGED"}"#,
            r#"{"number":8,"state":"MERGED","baseRefName":null}"#,
            r#"{"number":8,"state":"MERGED","baseRefName":5}"#,
        ] {
            assert_eq!(parse_gh(&format!("[{item}]"), "main"), None, "{item}");
        }
        // An open or closed one never needed it.
        let open = r#"[{"number":8,"state":"OPEN"}]"#;
        assert!(matches!(parse_gh(open, "main"), Some(Some(_))));
    }

    #[test]
    fn a_pr_merged_elsewhere_leaves_the_open_one_counting() {
        let json = r#"[{"number":8,"state":"MERGED","baseRefName":"task/5-api"},
            {"number":9,"state":"OPEN","baseRefName":"main"}]"#;
        let open = Pr {
            number: 9,
            state: PrState::Open,
        };
        assert_eq!(parse_gh(json, "main"), Some(Some(open)));
        // Another base's open or closed PR is still read as before.
        let closed = r#"[{"number":4,"state":"CLOSED","baseRefName":"task/5-api"}]"#;
        let seen = Pr {
            number: 4,
            state: PrState::Closed,
        };
        assert_eq!(parse_gh(closed, "main"), Some(Some(seen)));
    }

    #[test]
    fn merged_elsewhere_says_only_a_merge_into_another_base() {
        assert!(merged_elsewhere(STACKED, "main"));
        let into_main = r#"[{"number":8,"state":"MERGED","baseRefName":"main"}]"#;
        assert!(!merged_elsewhere(into_main, "main"));
        let open = r#"[{"number":8,"state":"OPEN","baseRefName":"task/5-api"}]"#;
        assert!(!merged_elsewhere(open, "main"));
        assert!(!merged_elsewhere("not json", "main"));
        assert!(!merged_elsewhere("[]", "main"));
    }

    #[test]
    fn a_merge_elsewhere_moves_nothing_and_the_base_is_named() {
        let found = Found::Elsewhere("main".to_owned());
        let (t, v) = after(task(TaskState::Review), &found);
        assert_eq!(t.state, TaskState::Review);
        assert!(!v.changes() && !v.local);
        assert_eq!(
            elsewhere_line(&[(TaskId(7), found)]).as_deref(),
            Some("the PR of #7 was merged into another branch, not main")
        );
        let two = [
            (TaskId(7), Found::Elsewhere("main".to_owned())),
            (TaskId(9), Found::Elsewhere("main".to_owned())),
            (TaskId(3), Found::Unread),
        ];
        assert_eq!(
            elsewhere_line(&two).as_deref(),
            Some("the PR of #7, #9 was merged into another branch, not main")
        );
        assert_eq!(elsewhere_line(&[(TaskId(3), Found::Unread)]), None);
    }

    #[test]
    fn the_project_is_written_with_the_home_as_a_tilde_outside_the_quotes() {
        let home = Some("/home/u");
        for (path, want) in [
            ("/home/u/Documents/site", "~/Documents/site"),
            ("/home/u/my site/x", "~/'my site/x'"),
            ("/home/u", "~"),
            ("/home/u/it's", "~/'it'\\''s'"),
            ("/home/u2/x", "/home/u2/x"),
            ("/srv/a b", "'/srv/a b'"),
        ] {
            assert_eq!(shell_project(path, home), want, "{path}");
        }
        assert_eq!(shell_project("/home/u/x", None), "/home/u/x");
    }

    /// The command rows of `lines`: from `  git -C` to the row with no ` \`.
    fn command_rows(lines: &[String]) -> Option<Vec<String>> {
        let from = lines.iter().position(|l| l.starts_with("  git -C"))?;
        let to = from + lines[from..].iter().position(|l| !l.ends_with(" \\"))?;
        Some(lines[from..=to].to_vec())
    }

    #[test]
    fn the_help_never_vanishes_and_never_cuts_a_word() {
        let long = format!("task/1-{}", "b".repeat(43));
        let paths = [
            format!("/home/user/Documents/{}", "p".repeat(60)),
            "/srv/work/site".to_owned(),
            "/home/user/my site/it's".to_owned(),
        ];
        for path in &paths {
            let word = shell_project(path, Some("/home/user"));
            for branch in ["task/1-a", long.as_str()] {
                for width in [26, 40, 60] {
                    let lines = finish_lines(branch, &word, width);
                    assert!(!lines.is_empty(), "{path} {branch} {width}");
                    assert!(lines.iter().all(|l| text_width(l) <= width), "{lines:?}");
                    let joined = lines
                        .join(" ")
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    let words = joined.contains("git merge with this task's branch");
                    match command_rows(&lines) {
                        // A command shows every word whole, in order.
                        Some(rows) => {
                            let text = rows.join("\n").replace(" \\\n  ", " ");
                            let want = format!(
                                "  git -C {word} merge {}",
                                crate::core::ai::shell_quote(branch)
                            );
                            assert_eq!(text, want, "{width}");
                        }
                        None => assert!(words, "{lines:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn the_rows_run_in_a_shell_and_merge_the_branch() {
        use std::process::Command;
        let git = |dir: &std::path::Path, args: &[&str]| {
            let out = Command::new("git")
                .args(args)
                .current_dir(dir)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .output()
                .unwrap();
            assert!(out.status.success(), "{args:?}: {out:?}");
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let long = format!("task/1-{}", "b".repeat(43));
        for (folder, branch, width) in [
            ("it's a site", "task/1-a", 26),
            ("plain", long.as_str(), 60),
        ] {
            let home = tempfile::tempdir().unwrap();
            let home_path = home.path().canonicalize().unwrap();
            let repo = home_path.join(folder);
            std::fs::create_dir(&repo).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
            git(&repo, &["checkout", "-q", "-b", branch]);
            git(&repo, &["commit", "-q", "--allow-empty", "-m", "work"]);
            git(&repo, &["checkout", "-q", "main"]);
            let word = shell_project(repo.to_str().unwrap(), home_path.to_str());
            let rows = command_rows(&finish_lines(branch, &word, width)).expect("a command");
            let script = rows.join("\n");
            let elsewhere = home_path.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            let run = Command::new("sh")
                .args(["-c", &script])
                .env("HOME", &home_path)
                .current_dir(&elsewhere)
                .output()
                .unwrap();
            assert!(run.status.success(), "{script}\n{run:?}");
            assert!(
                git(&repo, &["branch", "--merged", "main"]).contains(branch),
                "{script}"
            );
        }
    }
}
