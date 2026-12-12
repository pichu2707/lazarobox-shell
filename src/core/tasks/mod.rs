//! The task board's model: plain values, no IO. A task is a title and a state
//! with the facts of its worktree; its text is data, never an instruction.

use serde_json::{Map, Value};

use crate::core::ai::loadout::{LoadoutRef, Saved};
use crate::core::ai::sanitize::is_format;

pub mod cleanup;
pub mod context;
pub mod deps;
pub mod field;
pub mod launch;
pub mod merge;
pub mod result;
pub mod stack;
pub mod store;
pub mod tail;
pub mod tiles;

/// The longest title, in characters.
pub const TITLE_MAX: usize = 80;
/// The longest note, in characters.
pub const NOTE_MAX: usize = 1000;
/// The most tasks one task waits on.
pub const BLOCKERS_MAX: usize = 32;
/// The longest slug, in characters.
const SLUG_MAX: usize = 40;

/// A task's stable id: from the store's `next_id`, never reused in a repo.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct TaskId(pub u32);

impl TaskId {
    /// The next id: takes `*next` and moves it on, so a deleted task's id is
    /// never handed out again. At `u32::MAX` it is an error, not a repeat.
    pub fn take(next: &mut u32) -> Result<TaskId, IdsExhausted> {
        let id = TaskId(*next);
        *next = next.checked_add(1).ok_or(IdsExhausted)?;
        Ok(id)
    }
}

/// Every id of the repo was handed out.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IdsExhausted;

/// Where a task is, in board order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TaskState {
    Doing,
    Review,
    Todo,
    Done,
}

impl TaskState {
    /// Every state, in the order the board lists them.
    pub const ALL: [TaskState; 4] = [Self::Doing, Self::Review, Self::Todo, Self::Done];

    pub fn label(self) -> &'static str {
        match self {
            Self::Doing => "doing",
            Self::Review => "review",
            Self::Todo => "todo",
            Self::Done => "done",
        }
    }

    pub fn from_label(label: &str) -> Option<TaskState> {
        Self::ALL.into_iter().find(|s| s.label() == label)
    }
}

/// One agent launched for a task: its kind and when.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Launch {
    pub kind: String,
    pub launched: i64,
    /// The loadout the chat launched with; none for a terminal agent.
    pub loadout: Option<LoadoutRef>,
    /// Fields this version does not know: kept when the file is rewritten.
    pub extra: Map<String, Value>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Task {
    pub id: TaskId,
    pub title: String,
    pub note: String,
    pub state: TaskState,
    pub branch: Option<String>,
    pub worktree: Option<String>,
    pub base: Option<String>,
    pub pr: Option<u64>,
    pub created: i64,
    pub updated: i64,
    pub launches: Vec<Launch>,
    /// The tasks this one waits on: no duplicates, at most [`BLOCKERS_MAX`].
    pub blocked_by: Vec<TaskId>,
    /// Caps on the task's chat agent. Names and caps only, never a secret.
    pub loadout: Option<Saved>,
    /// Fields this version does not know: kept when the file is rewritten.
    pub extra: Map<String, Value>,
}

/// Why a title was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TitleError {
    Empty,
    TooLong,
}

/// `text` as one line of plain text: control and format characters dropped
/// (the shared [`is_format`] set), line breaks and runs of blanks as one space,
/// trimmed. The one exception is a well-formed emoji flag tag sequence, see
/// [`flag_tags`].
pub fn clean_line(text: &str) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == BLACK_FLAG {
            kept.push(c);
            let mut tags = String::new();
            while let Some(t) = chars.next_if(|t| ('\u{e0000}'..='\u{e007f}').contains(t)) {
                tags.push(t);
            }
            if flag_tags(&tags) {
                kept.push_str(&tags);
            }
        } else if c.is_whitespace() {
            kept.push(' ');
        } else if !c.is_control() && !is_format(c) {
            kept.push(c);
        }
    }
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// U+1F3F4, the base of the England, Scotland and Wales flag emoji.
const BLACK_FLAG: char = '\u{1f3f4}';

/// Whether `tags` is the tag part of a flag emoji: 2 to 6 tag letters or
/// digits and the cancel tag U+E007F. Any other tag character is invisible
/// text and is dropped with the whole run.
fn flag_tags(tags: &str) -> bool {
    let Some(body) = tags.strip_suffix('\u{e007f}') else {
        return false;
    };
    (2..=6).contains(&body.chars().count())
        && body
            .chars()
            .all(|c| matches!(c, '\u{e0030}'..='\u{e0039}' | '\u{e0061}'..='\u{e007a}'))
}

/// A valid title: cleaned, 1 to [`TITLE_MAX`] characters.
pub fn clean_title(text: &str) -> Result<String, TitleError> {
    let title = clean_line(text);
    match title.chars().count() {
        0 => Err(TitleError::Empty),
        n if n > TITLE_MAX => Err(TitleError::TooLong),
        _ => Ok(title),
    }
}

impl Task {
    /// A new task in `Todo`, with equal `created` and `updated`.
    pub fn new(id: TaskId, title: &str, now: i64) -> Result<Task, TitleError> {
        Ok(Task {
            id,
            title: clean_title(title)?,
            note: String::new(),
            state: TaskState::Todo,
            branch: None,
            worktree: None,
            base: None,
            pr: None,
            created: now,
            updated: now,
            launches: Vec::new(),
            blocked_by: Vec::new(),
            loadout: None,
            extra: Map::new(),
        })
    }
}

/// The part of a branch or path that names a task: lowercase letters and
/// digits, runs of anything else as one dash, at most [`SLUG_MAX`] characters,
/// `task` when nothing is left.
pub fn slug(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(SLUG_MAX);
    let slug = slug.trim_end_matches('-');
    if slug.is_empty() { "task" } else { slug }.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_drops_unicode_tag_characters() {
        // U+E0041 is the invisible tag form of "A": it must not survive.
        assert_eq!(clean_title("a\u{e0041}b\u{e007f}").as_deref(), Ok("ab"));
        assert_eq!(clean_title("\u{e0041}"), Err(TitleError::Empty));
        // A flag base with a forged payload (capital A) is not a flag.
        assert_eq!(
            clean_title("\u{1f3f4}\u{e0041}\u{e007f} x").as_deref(),
            Ok("\u{1f3f4} x")
        );
        // Unterminated tags after a flag base are dropped too.
        assert_eq!(
            clean_title("\u{1f3f4}\u{e0067}\u{e0062}").as_deref(),
            Ok("\u{1f3f4}")
        );
    }

    #[test]
    fn slug_lowercases_and_dashes() {
        assert_eq!(slug("Fix  Login: the BUG!"), "fix-login-the-bug");
    }

    #[test]
    fn slug_empty_falls_back() {
        assert_eq!(slug("  ?!  "), "task");
        assert_eq!(slug(""), "task");
    }

    #[test]
    fn slug_capped() {
        let long = "ab ".repeat(40);
        let s = slug(&long);
        assert!(s.chars().count() <= 40);
        assert!(!s.ends_with('-') && !s.starts_with('-'));
    }

    #[test]
    fn state_order_and_labels() {
        let labels: Vec<_> = TaskState::ALL.iter().map(|s| s.label()).collect();
        assert_eq!(labels, ["doing", "review", "todo", "done"]);
        for state in TaskState::ALL {
            assert_eq!(TaskState::from_label(state.label()), Some(state));
        }
        assert_eq!(TaskState::from_label("Todo"), None);
    }

    #[test]
    fn task_id_from_next_id_never_reused() {
        let mut next = 1;
        let (a, b) = (
            TaskId::take(&mut next).unwrap(),
            TaskId::take(&mut next).unwrap(),
        );
        assert_eq!((a, b, next), (TaskId(1), TaskId(2), 3));
        // Deleting task 2 does not move `next` back.
        let c = TaskId::take(&mut next).unwrap();
        assert_eq!(c, TaskId(3));
    }

    #[test]
    fn title_sanitized() {
        assert_eq!(clean_title("  a\u{1b}[0m\tb\n c  ").unwrap(), "a[0m b c");
        assert_eq!(clean_title(" \u{7} \n"), Err(TitleError::Empty));
        assert_eq!(clean_title(&"x".repeat(81)), Err(TitleError::TooLong));
        assert!(clean_title(&"x".repeat(80)).is_ok());
        let task = Task::new(TaskId(1), " Fix login ", 7).unwrap();
        assert_eq!(
            (task.title.as_str(), task.state, task.created, task.updated),
            ("Fix login", TaskState::Todo, 7, 7)
        );
    }

    #[test]
    fn format_characters_are_dropped() {
        let bidi = "a\u{202e}b\u{2066}c\u{200f}d\u{061c}e\u{200b}f\u{200d}g\u{feff}h";
        assert_eq!(clean_line(bidi), "abcdefgh");
        assert_eq!(
            clean_title("\u{200b}\u{202e} \u{feff}"),
            Err(TitleError::Empty)
        );
    }

    #[test]
    fn a_title_keeps_its_emoji_selectors_and_flag_tags() {
        // U+FE0F makes an emoji; the keycap and the England flag (a tag
        // sequence) need their invisible parts too.
        for title in [
            "\u{26a0}\u{fe0f} careful",
            "\u{2764}\u{fe0f} love",
            "1\u{fe0f}\u{20e3} first",
        ] {
            assert_eq!(clean_title(title).as_deref(), Ok(title));
        }
        let england = "\u{1f3f4}\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f} flag";
        assert_eq!(clean_title(england).as_deref(), Ok(england));
    }

    #[test]
    fn ids_run_out_instead_of_repeating() {
        let mut next = u32::MAX;
        assert_eq!(TaskId::take(&mut next), Err(IdsExhausted));
        assert_eq!(next, u32::MAX);
        let mut last = u32::MAX - 1;
        assert_eq!(TaskId::take(&mut last), Ok(TaskId(u32::MAX - 1)));
        assert_eq!(TaskId::take(&mut last), Err(IdsExhausted));
    }
}
