//! Whether a new note contradicts a saved one (D9). Pure and model-free: the
//! heuristic only says "possible conflict"; the user decides.
//!
//! Not wired yet: nothing calls `check` until slice S3 of #926. The caller
//! passes areas as `area_of` writes them; `overlaps` still tolerates a
//! trailing `/` and a leading `./`.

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
/// `sin` ("without") counts: a note that says `sin X` turns `con X` around;
/// the same word on both sides is no signal, as with every other entry.
const NEGATIONS: [&str; 17] = [
    "not",
    "never",
    "no",
    "nunca",
    "instead",
    "deprecated",
    "don't",
    "doesn't",
    "won't",
    "isn't",
    "can't",
    "shouldn't",
    "cannot",
    "avoid",
    "jamás",
    "tampoco",
    "sin",
];
/// Articles and determiners that are never the thing chosen.
const DETERMINERS: [&str; 11] = [
    "the", "a", "an", "this", "that", "el", "la", "los", "las", "un", "una",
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
    let mut best: Option<(f64, i64, &str)> = None;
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
        // The closest note; on a tie the newest, then the greater id as text
        // (ids are fixed-width hex, so that is also their numeric order).
        if best.is_none_or(|b| (j, old.updated, old.id.as_str()) > b) {
            best = Some((j, old.updated, &old.id));
        }
    }
    best.map_or(Verdict::Fresh, |(_, _, id)| {
        Verdict::Conflict(id.to_owned())
    })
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

/// An area without a leading `./` or a trailing `/`; empty means `.`.
fn area(a: &str) -> &str {
    let a = a.trim_end_matches('/');
    let a = a.strip_prefix("./").unwrap_or(a);
    if a.is_empty() { "." } else { a }
}

/// One area equals or contains the other (`.` is the whole repository).
fn overlaps(a: &str, b: &str) -> bool {
    let inside = |outer: &str, inner: &str| {
        outer == "."
            || inner
                .strip_prefix(outer)
                .is_some_and(|r| r.starts_with('/'))
    };
    let (a, b) = (area(a), area(b));
    a == b || inside(a, b) || inside(b, a)
}

/// The words of a text, lowercase, without edge punctuation; `=` and a
/// `: ` stand alone so `size=10` and `size = 10` read the same.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('\u{2019}', "'")
        .replace('=', " = ")
        .replace(": ", " : ")
        .split_whitespace()
        .map(|w| match w {
            "=" | ":" => w,
            _ => w
                .trim_matches(|c| ",;:()\"`'!?\u{2026}\u{2018}\u{201c}\u{201d}".contains(c))
                .trim_end_matches('.'),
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
            (_, _) if CHOOSERS.contains(&w.as_str()) => {
                let chosen = words[i + 1..]
                    .iter()
                    .find(|v| !DETERMINERS.contains(&v.as_str()));
                out.extend(chosen.map(|v| ("use", v.as_str())));
            }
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
    // A key both set, with no value in common: a note that only adds a value
    // does not contradict.
    fn values<'a>(p: &[(&'a str, &'a str)], key: &str) -> Vec<&'a str> {
        p.iter().filter(|e| e.0 == key).map(|e| e.1).collect()
    }
    pa.iter().any(|(k, _)| {
        let (mine, theirs) = (values(&pa, k), values(&pb, k));
        !theirs.is_empty() && mine.iter().all(|v| !theirs.contains(v))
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

    /// `n` distinct terms, each of at least 3 characters, named by `tag`.
    fn terms_of(tag: &str, n: usize) -> String {
        (0..n)
            .map(|i| format!("{tag}q{i}x"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Two texts sharing `shared` terms, each with its own extra terms; `new`
    /// gets `mark` in front (short words like `no` add no term).
    fn pair_of(shared: usize, own_new: usize, own_old: usize, mark: &str) -> (String, String) {
        let base = terms_of("s", shared);
        (
            format!("{mark} {base} {}", terms_of("n", own_new)),
            format!("{base} {}", terms_of("o", own_old)),
        )
    }

    fn pair_verdict(p: (String, String)) -> Verdict {
        verdict(("decision", ".", &p.0), ("decision", ".", &p.1))
    }

    #[test]
    fn related_text_without_a_signal_is_fresh() {
        // J = 5/8, no polarity and no value.
        assert_eq!(pair_verdict(pair_of(5, 1, 2, "")), Verdict::Fresh);
    }

    #[test]
    fn unrelated_text_with_a_signal_is_fresh() {
        // J = 1/8 with a negation on one side.
        assert_eq!(pair_verdict(pair_of(1, 3, 4, "no")), Verdict::Fresh);
    }

    #[test]
    fn the_related_boundary_is_inclusive_at_035() {
        // inter 7, union 20 = 0.35 exactly; inter 7, union 21 is just under.
        assert_eq!(
            pair_verdict(pair_of(7, 6, 7, "no")),
            Verdict::Conflict("n-1".into())
        );
        assert_eq!(pair_verdict(pair_of(7, 7, 7, "no")), Verdict::Fresh);
    }

    #[test]
    fn the_duplicate_boundary_is_inclusive_at_09() {
        // inter 9, union 10 = 0.9 exactly; inter 8, union 9 is just under.
        assert_eq!(
            pair_verdict(pair_of(9, 1, 0, "")),
            Verdict::Duplicate("n-1".into())
        );
        assert_eq!(pair_verdict(pair_of(8, 0, 1, "")), Verdict::Fresh);
    }

    #[test]
    fn texts_without_terms_are_fresh() {
        assert_eq!(
            verdict(("decision", ".", "ok no"), ("decision", ".", "ok no")),
            Verdict::Fresh
        );
    }

    #[test]
    fn unrelated_text_is_fresh() {
        let v = verdict(
            (
                "decision",
                "backend",
                "never commit generated protobuf files",
            ),
            ("decision", "backend", "use Axum for the http server"),
        );
        assert_eq!(v, Verdict::Fresh);
    }

    #[test]
    fn an_article_is_not_the_choice() {
        let same = verdict(
            ("decision", ".", "use the Axum framework for http"),
            ("decision", ".", "use an axum framework for http"),
        );
        assert_eq!(same, Verdict::Duplicate("n-1".into()));
        let other = verdict(
            ("decision", ".", "use the Actix framework for http"),
            ("decision", ".", "use an Axum framework for http"),
        );
        assert_eq!(other, Verdict::Conflict("n-1".into()));
        let es = verdict(
            ("decision", ".", "usa el framework axum para http"),
            ("decision", ".", "usa un framework axum para http"),
        );
        assert_eq!(es, Verdict::Duplicate("n-1".into()));
    }

    #[test]
    fn a_note_that_adds_a_choice_does_not_contradict() {
        let v = verdict(
            (
                "decision",
                ".",
                "use axum for http; use tower for middleware",
            ),
            ("decision", ".", "use axum for http"),
        );
        assert_eq!(v, Verdict::Fresh);
    }

    #[test]
    fn every_negation_word_turns_a_statement_around() {
        for w in [
            "not",
            "never",
            "no",
            "nunca",
            "instead",
            "deprecated",
            "don't",
            "doesn't",
            "won't",
            "isn't",
            "can't",
            "shouldn't",
            "cannot",
            "avoid",
            "jamás",
            "tampoco",
            "sin",
            "don\u{2019}t",
        ] {
            let v = verdict(
                (
                    "decision",
                    ".",
                    &format!("{w} use axum for the http server"),
                ),
                ("decision", ".", "use axum for the http server"),
            );
            assert_eq!(v, Verdict::Conflict("n-1".into()), "{w}");
        }
    }

    #[test]
    fn a_negation_with_punctuation_still_counts() {
        for text in [
            "never! use axum for the http server",
            "'never' use axum for the http server",
            "use axum for the http server, never:",
            "never: use axum for the http server",
        ] {
            let v = verdict(
                ("decision", ".", text),
                ("decision", ".", "use axum for the http server"),
            );
            assert_eq!(v, Verdict::Conflict("n-1".into()), "{text}");
        }
    }

    #[test]
    fn the_same_negation_on_both_sides_is_no_signal() {
        let v = verdict(
            ("decision", ".", "sin redis para la cache de sesiones web"),
            ("decision", ".", "sin redis para la cache de sesiones"),
        );
        assert_eq!(v, Verdict::Fresh);
    }

    #[test]
    fn a_tie_names_the_newest_note_then_the_greater_id() {
        let mut older = saved("n-b", "decision", ".", "use Axum for the http server");
        older.updated = 5;
        let mut newer = saved("n-a", "decision", ".", "use Axum for the http server");
        newer.updated = 9;
        let n = new("decision", ".", "use Actix for the http server");
        assert_eq!(check(&n, &[older, newer]), Verdict::Conflict("n-a".into()));
        // Same age: plain string order, so n-9 beats n-10 (real ids are
        // fixed-width hex, where this is also numeric order).
        let a = saved("n-9", "decision", ".", "use Axum for the http server");
        let b = saved("n-10", "decision", ".", "use Axum for the http server");
        assert_eq!(check(&n, &[b, a]), Verdict::Conflict("n-9".into()));
    }

    #[test]
    fn an_area_is_compared_without_a_trailing_slash_or_dot_prefix() {
        let at = |new_area, old_area| {
            verdict(
                ("decision", new_area, "use Actix for the http server"),
                ("decision", old_area, "use Axum for the http server"),
            )
        };
        let hit = Verdict::Conflict("n-1".into());
        assert_eq!(at("backend/", "backend"), hit);
        assert_eq!(at("./backend", "backend"), hit);
        assert_eq!(at("./backend/api/", "backend"), hit);
        assert_eq!(at("", "backend"), hit);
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
