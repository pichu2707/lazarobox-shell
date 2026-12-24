//! The board of a folder that takes no tasks: every key says why.
use super::*;

impl Board {
    /// Why no key does anything in this folder, when none does.
    pub(super) fn not_here(&self) -> Option<String> {
        match &self.view {
            View::Refused(why) => Some(why.clone()),
            _ => None,
        }
    }

    /// Whether the footer offers `hint` of the task column.
    pub fn offers(&self, hint: &str) -> bool {
        !matches!(self.view, View::Refused(_)) || hint == "Tab tiles"
    }
}
