//! Which notes a cleanup removes (D10). Pure: the caller hands over only the
//! notes this machine made and nobody changed, and a way to ask whether a
//! path is there.

use std::collections::HashMap;

use super::note::{LocalNote, Origin};

/// The age past which a stale note goes: 30 days, in seconds.
pub const STALE_AFTER: i64 = 30 * 86_400;

/// Why a note is removed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    /// Another note has the same text, kind and area and is newer.
    Duplicate,
    /// Older than 30 days, and every ref and the area path are gone.
    Stale,
    /// A model note the user let a newer one replace more than 30 days ago;
    /// the trace stays in the new note's `supersedes.head`.
    Replaced,
}

/// The ids to remove, with the reason. Pinned notes are never in it, a user's
/// own note is never stale and wins its duplicate group. A note a newer one
/// replaced goes 30 days after, unless the user wrote it, and takes no part in
/// a duplicate group. `gone` says whether
/// a path is definitely not there; anything uncertain must answer false.
pub fn plan(notes: &[LocalNote], now: i64, gone: &dyn Fn(&str) -> bool) -> Vec<(String, Why)> {
    let key = |n: &LocalNote| {
        let text = n.text.split_whitespace().collect::<Vec<_>>().join(" ");
        (text, n.kind.as_str(), n.area.clone())
    };
    // The user's own note wins its group, then the newest.
    let newest = |n: &LocalNote| (n.origin == Origin::User, n.updated, n.created, n.id.clone());
    let mut kept: HashMap<_, &LocalNote> = HashMap::new();
    // A replaced note is out of every group: it neither wins nor loses one.
    for n in notes.iter().filter(|n| n.replaced_by.is_none()) {
        let slot = kept.entry(key(n)).or_insert(n);
        if newest(n) > newest(slot) {
            *slot = n;
        }
    }
    let area_gone = |n: &LocalNote| n.area != "." && gone(&n.area);
    notes
        .iter()
        .filter(|n| !n.pinned)
        .filter_map(|n| {
            if let Some(r) = &n.replaced_by {
                // The user's own note is never removed, replaced or not.
                let old = n.origin != Origin::User && now - r.at > STALE_AFTER;
                return old.then(|| (n.id.clone(), Why::Replaced));
            }
            if kept[&key(n)].id != n.id {
                Some((n.id.clone(), Why::Duplicate))
            } else if now - n.updated > STALE_AFTER
                && n.origin != Origin::User
                && area_gone(n)
                && n.refs.iter().all(|r| gone(r))
            {
                Some((n.id.clone(), Why::Stale))
            } else {
                None
            }
        })
        .collect()
}

/// The visible line of a cleanup.
pub fn line(removed: usize) -> String {
    let s = if removed == 1 { "" } else { "s" };
    format!("memory cleanup: removed {removed} note{s}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::memory::local::note::{NewNote, Origin, ReplacedBy};

    const NOW: i64 = 100 * 86_400;
    const DAY: i64 = 86_400;

    fn note(id: &str, text: &str, area: &str, updated: i64) -> LocalNote {
        let new = NewNote::new("decision", area, text, Origin::Model).unwrap();
        let mut n = LocalNote::from_new(new, id.to_owned(), "m-1".to_owned(), updated);
        n.updated = updated;
        n
    }

    fn ids(plan: &[(String, Why)]) -> Vec<&str> {
        plan.iter().map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn exact_duplicates_keep_the_newest() {
        let notes = [
            note("a", "Use  Axum", "src", NOW - 3 * DAY),
            note("b", "Use Axum", "src", NOW - DAY),
            note("c", "Use Axum", "src", NOW - 2 * DAY),
            note("d", "Use Axum", "docs", NOW - 3 * DAY),
        ];
        let plan = plan(&notes, NOW, &|_| false);
        assert_eq!(ids(&plan), ["a", "c"]);
        assert!(plan.iter().all(|(_, why)| *why == Why::Duplicate));
    }

    #[test]
    fn a_pinned_duplicate_stays() {
        let mut old = note("a", "Use Axum", "src", NOW - 3 * DAY);
        old.pinned = true;
        let notes = [old, note("b", "Use Axum", "src", NOW - DAY)];
        assert!(plan(&notes, NOW, &|_| false).is_empty());
    }

    #[test]
    fn stale_needs_age_over_30_days_and_every_path_gone() {
        let mut old = note("a", "old", "src/gone", NOW - 31 * DAY);
        old.refs = vec!["src/gone/a.rs".to_owned()];
        let mut ref_left = old.clone();
        ref_left.id = "b".to_owned();
        ref_left.text = "ref left".to_owned();
        ref_left.refs.push("src/there.rs".to_owned());
        let mut young = old.clone();
        young.id = "c".to_owned();
        young.text = "young".to_owned();
        young.updated = NOW - 30 * DAY;
        let area_there = note("d", "area there", "src", NOW - 99 * DAY);
        let root = note("e", "no area", ".", NOW - 99 * DAY);
        let gone = |p: &str| p != "src" && p != "src/there.rs";
        let plan = plan(&[old, ref_left, young, area_there, root], NOW, &gone);
        assert_eq!(plan, [("a".to_owned(), Why::Stale)]);
    }

    #[test]
    fn a_pinned_stale_note_survives() {
        let mut n = note("a", "old", "src/gone", NOW - 90 * DAY);
        n.pinned = true;
        assert!(plan(&[n], NOW, &|_| true).is_empty());
    }

    #[test]
    fn a_note_is_counted_once() {
        let a = note("a", "same", "src/gone", NOW - 90 * DAY);
        let b = note("b", "same", "src/gone", NOW - 80 * DAY);
        let plan = plan(&[a, b], NOW, &|_| true);
        assert_eq!(
            plan,
            [
                ("a".to_owned(), Why::Duplicate),
                ("b".to_owned(), Why::Stale)
            ]
        );
    }

    #[test]
    fn a_user_note_is_never_stale() {
        let mut n = note("a", "mine", "src/gone", NOW - 90 * DAY);
        n.origin = Origin::User;
        assert!(plan(&[n], NOW, &|_| true).is_empty());
    }

    #[test]
    fn a_duplicate_group_with_a_user_note_keeps_the_user_note() {
        let mut mine = note("a", "same", "src", NOW - 9 * DAY);
        mine.origin = Origin::User;
        let notes = [
            mine,
            note("b", "same", "src", NOW - DAY),
            note("c", "same", "src", NOW),
        ];
        assert_eq!(ids(&plan(&notes, NOW, &|_| false)), ["b", "c"]);
    }

    #[test]
    fn a_note_replaced_over_30_days_ago_goes_unless_pinned() {
        let replaced = |id: &str, at: i64| {
            let mut n = note(id, id, "src", NOW - 99 * DAY);
            n.replaced_by = Some(ReplacedBy {
                id: "n-new".into(),
                at,
            });
            n
        };
        let mut pinned = replaced("c", NOW - 40 * DAY);
        pinned.pinned = true;
        let mut user = replaced("d", NOW - 40 * DAY);
        user.origin = Origin::User;
        let notes = [
            replaced("a", NOW - 31 * DAY),
            replaced("b", NOW - 30 * DAY),
            pinned,
            user,
        ];
        let plan = plan(&notes, NOW, &|_| false);
        assert_eq!(
            plan,
            [("a".to_owned(), Why::Replaced)],
            "never a user's note"
        );
    }

    #[test]
    fn a_replaced_note_does_not_take_part_in_duplicate_groups() {
        let mut a = note("a", "Use Axum", "src", NOW - 99 * DAY);
        a.origin = Origin::User;
        a.replaced_by = Some(ReplacedBy {
            id: "x".into(),
            at: NOW - DAY,
        });
        let b = note("b", "Use Axum", "src", NOW - 2 * DAY);
        assert!(plan(&[a, b], NOW, &|_| false).is_empty());
    }

    #[test]
    fn the_line_counts_and_is_never_empty() {
        assert_eq!(line(0), "memory cleanup: removed 0 notes");
        assert_eq!(line(1), "memory cleanup: removed 1 note");
        assert_eq!(line(2), "memory cleanup: removed 2 notes");
    }
}
