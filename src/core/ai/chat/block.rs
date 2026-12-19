//! The block of data lazarobox puts before the first message of a task's
//! chat. It is sent and kept whole: this only tells where it ends, for the
//! views that show the message without it.

pub const OPEN: &str = "<task-context";
pub const CLOSE: &str = "</task-context>";

/// The block a message starts with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Leading<'a> {
    /// The number of its task.
    pub task: &'a str,
    pub lines: usize,
    /// What the message says after it.
    pub rest: &'a str,
}

impl Leading<'_> {
    /// The message with its block in one line.
    pub fn folded(&self) -> String {
        let (task, lines) = (self.task, self.lines);
        let head = format!("context of task #{task} · {lines} lines · Ctrl+Space w z: all");
        format!("{head}\n{}", self.rest).trim_end().to_owned()
    }
}

/// The block `text` starts with; `None` for one with no number or no end.
pub fn leading(text: &str) -> Option<Leading<'_>> {
    let text = text.trim_start();
    let task = text.strip_prefix(OPEN)?.strip_prefix(" id=\"")?;
    let task = task.split('"').next()?;
    if task.is_empty() || !task.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // The text inside cannot hold the closing tag: it is written without it.
    let end = text.find(&format!("\n{CLOSE}"))? + 1 + CLOSE.len();
    Some(Leading {
        task,
        lines: text[..end].lines().count(),
        rest: text[end..].trim_start(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SENT: &str = "<task-context id=\"12\" from=\"task board\">\ntitle: Blog\n</task-context>\nWork on task #12, described above.";

    #[test]
    fn a_block_folds_to_one_line_and_keeps_what_follows() {
        let block = leading(SENT).unwrap();
        assert_eq!((block.task, block.lines), ("12", 3));
        assert_eq!(block.rest, "Work on task #12, described above.");
        assert_eq!(
            block.folded(),
            "context of task #12 · 3 lines · Ctrl+Space w z: all\nWork on task #12, described above."
        );
    }

    #[test]
    fn what_is_not_a_whole_block_at_the_start_is_text() {
        for text in [
            "why",
            "<task-context",
            "<task-context id=\"1\">\nno end",
            "<task-context id=\"x\">\n</task-context>",
            "<task-context id=\"\">\n</task-context>",
        ] {
            assert_eq!(leading(text), None, "{text}");
        }
        assert_eq!(leading(&format!("see {SENT}")), None);
    }
}
