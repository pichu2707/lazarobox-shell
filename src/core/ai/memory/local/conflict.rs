//! Whether a new note contradicts a saved one (D9). Pure and model-free: the
//! heuristic only says "possible conflict"; the user decides.

use std::collections::HashSet;

use super::note::{LocalNote, NewNote};
use super::rank::terms;
use crate::core::ai::memory::kind::MemKind;

/// What a new note is against the notes already saved.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// Nothing close: save it.
    Fresh,
    /// The same note again (Jaccard 0.9 or more): skip it with a line.
    Duplicate(String),
    /// It may contradict this note: ask the user before changing anything.
    Conflict(String),
}

/// Jaccard from which two notes are the same note.
const DUPLICATE_AT: f64 = 0.9;
/// Jaccard below which two notes are about different things.
const RELATED_FROM: f64 = 0.35;

/// Words that turn a statement around.
const NEGATIONS: [&str; 9] = [
    "not",
    "never",
    "no",
    "nunca",
    "instead",
    "deprecated",
    "don't",
    "doesn't",
    "won't",
];
/// Words after which a choice follows: `use A`, `usa A`.
const CHOOSERS: [&str; 6] = ["use", "using", "usa", "usar", "prefer", "prefiere"];

/// Compare `new` with `saved` (the caller leaves out foreign, untrusted and
/// already replaced notes). A text that is the same but turned around (`never
/// use X` against `use X`) is a conflict, not a duplicate, even at 0.9.
pub fn check(new: &NewNote, saved: &[LocalNote]) -> Verdict {
    if !in_family(new.kind) {
        return Verdict::Fresh;
    }
    let mine = terms(&new.text).collect::<HashSet<_>>();
    let mut best: Option<(f64, &str)> = None;
    for old in saved {
        if !in_family(old.kind) || !overlaps(&new.area, &old.area) {
            continue;
        }
        let theirs = terms(&old.text).collect::<HashSet<_>>();
        let union = mine.union(&theirs).count();
        if union == 0 {
            continue;
        }
        let j = mine.intersection(&theirs).count() as f64 / union as f64;
        if j < RELATED_FROM {
            continue;
        }
        if !opposed(&new.text, &old.text) {
            if j >= DUPLICATE_AT {
                return Verdict::Duplicate(old.id.clone());
            }
            continue;
        }
        if best.is_none_or(|(b, id)| (j, old.id.as_str()) > (b, id)) {
            best = Some((j, &old.id));
        }
    }
    best.map_or(Verdict::Fresh, |(_, id)| Verdict::Conflict(id.to_owned()))
}

fn in_family(kind: MemKind) -> bool {
    matches!(
        kind,
        MemKind::Decision
            | MemKind::Architecture
            | MemKind::Preference
            | MemKind::Config
            | MemKind::Pattern
    )
}

/// One area equals or contains the other (`.` is the whole repository).
fn overlaps(a: &str, b: &str) -> bool {
    let inside = |outer: &str, inner: &str| {
        outer == "."
            || inner
                .strip_prefix(outer)
                .is_some_and(|r| r.starts_with('/'))
    };
    a == b || inside(a, b) || inside(b, a)
}

/// The words of a text, lowercase, without edge punctuation; `=` and a
/// `: ` stand alone so `size=10` and `size = 10` read the same.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('=', " = ")
        .replace(": ", " : ")
        .split_whitespace()
        .map(|w| {
            w.trim_matches(|c| ",;()\"`".contains(c))
                .trim_end_matches('.')
        })
        .filter(|w| !w.is_empty())
        .map(str::to_owned)
        .collect()
}

fn negated(words: &[String]) -> bool {
    words.iter().any(|w| NEGATIONS.contains(&w.as_str()))
        || words.windows(3).any(|w| w == ["en", "lugar", "de"])
}

/// `(key, value)` pairs: `k = v`, `k: v`, `name 1.2` and `use v`.
fn pairs(words: &[String]) -> Vec<(&str, &str)> {
    let version = |w: &str| w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.');
    let mut out = Vec::new();
    for (i, w) in words.iter().enumerate() {
        let (prev, next) = (i.checked_sub(1).map(|p| &words[p]), words.get(i + 1));
        match (prev, next) {
            (Some(k), Some(v)) if w == "=" || w == ":" => out.push((k.as_str(), v.as_str())),
            (Some(k), _) if version(w) => out.push((k.as_str(), w.as_str())),
            (_, Some(v)) if CHOOSERS.contains(&w.as_str()) => out.push(("use", v.as_str())),
            _ => {}
        }
    }
    out
}

/// Polarity or value signal (D9): only one side negates, or a key they share
/// has different values on each side.
fn opposed(new: &str, old: &str) -> bool {
    let (a, b) = (words(new), words(old));
    if negated(&a) != negated(&b) {
        return true;
    }
    let (pa, pb) = (pairs(&a), pairs(&b));
    pa.iter().any(|(k, v)| {
        let theirs: Vec<_> = pb.iter().filter(|(k2, _)| k2 == k).collect();
        !theirs.is_empty() && theirs.iter().all(|(_, v2)| v2 != v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::memory::local::note::Origin;

    fn new(kind: &str, area: &str, text: &str) -> NewNote {
        NewNote::new(kind, area, text, Origin::Model).unwrap()
    }

    fn saved(id: &str, kind: &str, area: &str, text: &str) -> LocalNote {
        let n = NewNote::new(kind, area, text, Origin::User).unwrap();
        LocalNote::from_new(n, id.into(), "m-1".into(), 1)
    }

    fn verdict(n: (&str, &str, &str), s: (&str, &str, &str)) -> Verdict {
        check(&new(n.0, n.1, n.2), &[saved("n-1", s.0, s.1, s.2)])
    }

    #[test]
    fn a_different_choice_of_the_same_thing_is_a_conflict() {
        let v = verdict(
            ("decision", "backend", "use Actix for the http server"),
            ("decision", "backend", "use Axum for the http server"),
        );
        assert_eq!(v, Verdict::Conflict("n-1".into()));
    }

    #[test]
    fn a_negation_on_one_side_only_is_a_conflict() {
        let v = verdict(
            ("preference", ".", "never use unwrap in the parser module"),
            ("preference", ".", "use unwrap in the parser module"),
        );
        assert_eq!(v, Verdict::Conflict("n-1".into()));
        let es = verdict(
            (
                "config",
                ".",
                "ya no se usa redis para la cache de sesiones",
            ),
            ("config", ".", "se usa redis para la cache de sesiones"),
        );
        assert_eq!(es, Verdict::Conflict("n-1".into()));
    }

    #[test]
    fn the_same_key_with_another_value_is_a_conflict() {
        let v = verdict(
            ("config", ".", "pool size = 20 for the database pool"),
            ("config", ".", "pool size = 10 for the database pool"),
        );
        assert_eq!(v, Verdict::Conflict("n-1".into()));
        let ver = verdict(
            ("config", ".", "pin tokio 1.38 across the whole workspace"),
            ("config", ".", "pin tokio 1.30 across the whole workspace"),
        );
        assert_eq!(ver, Verdict::Conflict("n-1".into()));
    }

    #[test]
    fn near_identical_text_is_a_duplicate() {
        let v = verdict(
            ("decision", "backend", "Use Axum for the http server."),
            ("decision", "backend", "use axum for the http server"),
        );
        assert_eq!(v, Verdict::Duplicate("n-1".into()));
    }

    #[test]
    fn no_signal_or_unrelated_text_is_fresh() {
        let same_topic = verdict(
            (
                "decision",
                "backend",
                "the http server also serves metrics on port nine",
            ),
            (
                "decision",
                "backend",
                "the http server logs every request with tracing",
            ),
        );
        assert_eq!(same_topic, Verdict::Fresh);
        let unrelated = verdict(
            (
                "decision",
                "backend",
                "never commit generated protobuf files",
            ),
            ("decision", "backend", "use Axum for the http server"),
        );
        assert_eq!(unrelated, Verdict::Fresh);
    }

    #[test]
    fn kinds_outside_the_family_never_conflict() {
        let v = verdict(
            ("bugfix", "backend", "never use Axum for the http server"),
            ("bugfix", "backend", "use Axum for the http server"),
        );
        assert_eq!(v, Verdict::Fresh);
        let mixed = verdict(
            ("decision", "backend", "never use Axum for the http server"),
            ("discovery", "backend", "use Axum for the http server"),
        );
        assert_eq!(mixed, Verdict::Fresh);
    }

    #[test]
    fn only_an_area_that_equals_or_contains_the_other_counts() {
        let text = ("decision", "use Actix for the http server");
        let at = |new_area, old_area| {
            verdict(
                (text.0, new_area, text.1),
                ("decision", old_area, "use Axum for the http server"),
            )
        };
        let hit = Verdict::Conflict("n-1".into());
        assert_eq!(at("backend", "backend"), hit);
        assert_eq!(at("backend/api", "backend"), hit);
        assert_eq!(at("backend", "backend/api"), hit);
        assert_eq!(at(".", "backend"), hit);
        assert_eq!(at("frontend", "backend"), Verdict::Fresh);
        assert_eq!(at("backend2", "backend"), Verdict::Fresh);
    }

    #[test]
    fn the_closest_note_is_the_one_named() {
        let list = [
            saved(
                "n-far",
                "decision",
                ".",
                "use Axum for the http server and tracing",
            ),
            saved("n-near", "decision", ".", "use Axum for the http server"),
        ];
        let v = check(
            &new("decision", ".", "use Actix for the http server"),
            &list,
        );
        assert_eq!(v, Verdict::Conflict("n-near".into()));
    }

    #[test]
    fn a_duplicate_wins_over_a_conflict() {
        let list = [
            saved("n-old", "decision", ".", "use Axum for the http server"),
            saved("n-same", "decision", ".", "use Actix for the http server"),
        ];
        let v = check(
            &new("decision", ".", "use Actix for the http server"),
            &list,
        );
        assert_eq!(v, Verdict::Duplicate("n-same".into()));
    }

    #[test]
    fn the_same_words_turned_around_are_a_conflict_not_a_duplicate() {
        let v = verdict(
            ("decision", ".", "do not use Axum for the http server"),
            ("decision", ".", "use Axum for the http server"),
        );
        assert_eq!(v, Verdict::Conflict("n-1".into()));
    }
}
