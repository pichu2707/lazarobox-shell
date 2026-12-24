//! What became of a loadout's context files when a chat started: counts and
//! reasons, never a path or a byte of content.

/// Why a context file was not given to the chat.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Left {
    /// The path is absolute or has `..`, `~` or a control character.
    Path,
    /// Outside the worktree, a link out of it, a hidden or secret file, or not
    /// a regular file.
    Outside,
    /// [`Self::Outside`] for a task that works in its folder itself.
    OutsideFolder,
    Missing,
    NotText,
    Unreadable,
    /// The block was full.
    Room,
}

impl Left {
    pub fn words(self) -> &'static str {
        match self {
            Left::Path => "not a safe path",
            Left::Outside => "outside the worktree or hidden",
            Left::OutsideFolder => "outside the folder or hidden",
            Left::Missing => "missing",
            Left::NotText => "not text",
            Left::Unreadable => "unreadable",
            Left::Room => "no room in the block",
        }
    }
}

/// How many files were given and cut, and the 1-based place in the loadout's
/// list of each one that was not.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ContextReport {
    pub given: usize,
    pub cut: usize,
    pub left: Vec<(usize, Left)>,
    /// The input line had a draft, so the files were read but not pasted.
    pub draft: bool,
    /// The block did not fit the input line, so nothing was pasted.
    pub overflow: bool,
}

impl ContextReport {
    /// `2 files given (1 cut), 1 not given: #3 missing`.
    pub fn summary(&self) -> String {
        // No file was named: what was given is the task note.
        if *self == ContextReport::default() {
            return "the task note".to_owned();
        }
        let files = if self.given == 1 { "file" } else { "files" };
        let mut out = if self.overflow {
            format!(
                "{} {files} read, not pasted: the block did not fit the input line",
                self.given
            )
        } else if self.draft {
            format!(
                "{} {files} read, not pasted: the input line has a draft",
                self.given
            )
        } else {
            format!("{} {files} given", self.given)
        };
        if self.cut > 0 {
            out.push_str(&format!(" ({} cut)", self.cut));
        }
        if !self.left.is_empty() {
            // One phrase per reason, with every place it holds.
            let mut groups: Vec<(Left, Vec<String>)> = Vec::new();
            for (at, why) in &self.left {
                match groups.iter_mut().find(|(w, _)| w == why) {
                    Some((_, places)) => places.push(format!("#{at}")),
                    None => groups.push((*why, vec![format!("#{at}")])),
                }
            }
            let each: Vec<String> = (groups.iter())
                .map(|(why, places)| format!("{} {}", places.join(" "), why.words()))
                .collect();
            out.push_str(&format!(
                ", {} not given: {}",
                self.left.len(),
                each.join(", ")
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_counts_the_files_and_says_why_the_others_were_left() {
        let report = ContextReport {
            given: 2,
            cut: 1,
            left: vec![(3, Left::Outside), (4, Left::Missing)],
            draft: false,
            overflow: false,
        };
        assert_eq!(
            report.summary(),
            "2 files given (1 cut), 2 not given: #3 outside the worktree or hidden, #4 missing"
        );
    }

    #[test]
    fn the_summary_is_short_when_every_file_was_given() {
        let one = ContextReport {
            given: 1,
            ..ContextReport::default()
        };
        assert_eq!(one.summary(), "1 file given");
        let none = ContextReport {
            given: 0,
            cut: 0,
            left: vec![(1, Left::Path)],
            draft: false,
            overflow: false,
        };
        assert_eq!(
            none.summary(),
            "0 files given, 1 not given: #1 not a safe path"
        );
    }

    #[test]
    fn places_with_the_same_reason_are_said_together() {
        let report = ContextReport {
            given: 1,
            cut: 0,
            left: vec![
                (2, Left::Outside),
                (3, Left::Outside),
                (4, Left::Missing),
                (5, Left::Outside),
            ],
            draft: false,
            overflow: false,
        };
        assert_eq!(
            report.summary(),
            "1 file given, 4 not given: #2 #3 #5 outside the worktree or hidden, #4 missing"
        );
    }

    #[test]
    fn a_report_with_no_file_at_all_is_the_task_note() {
        assert_eq!(ContextReport::default().summary(), "the task note");
    }

    #[test]
    fn a_draft_says_the_files_were_read_but_not_pasted() {
        let report = ContextReport {
            given: 2,
            cut: 0,
            left: vec![(3, Left::Missing)],
            draft: true,
            overflow: false,
        };
        assert_eq!(
            report.summary(),
            "2 files read, not pasted: the input line has a draft, 1 not given: #3 missing"
        );
    }

    #[test]
    fn every_reason_has_its_own_words() {
        let all = [
            Left::Path,
            Left::Outside,
            Left::Missing,
            Left::NotText,
            Left::Unreadable,
            Left::Room,
        ];
        let words: std::collections::HashSet<&str> = all.iter().map(|l| l.words()).collect();
        assert_eq!(words.len(), all.len());
    }

    #[test]
    fn a_block_that_did_not_fit_the_input_line_says_so() {
        let report = ContextReport {
            given: 2,
            overflow: true,
            ..ContextReport::default()
        };
        assert_eq!(
            report.summary(),
            "2 files read, not pasted: the block did not fit the input line"
        );
    }
}
