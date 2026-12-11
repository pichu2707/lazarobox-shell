//! Ranks the local notes against a question and cuts them to a byte budget.
//! Pure: the clock and the check of a referenced path come from the caller.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
};

use crate::core::ai::memory::{kind::MemKind, local::note::LocalNote, local::note::Origin};

/// The most notes one turn injects.
pub const MAX_PICKED: usize = 12;
/// Budget for a CLI engine, in bytes of rendered notes.
pub const CLI_BUDGET: usize = 2400;
/// Budget for a local server whose window is not known.
pub const UNKNOWN_WINDOW_BUDGET: usize = 900;
const SERVER_MIN: usize = 600;
const SERVER_MAX: usize = 1500;
/// Characters of a note text in its line; the latest summary gets more.
const LINE_CAP: usize = 280;
const SUMMARY_LINE_CAP: usize = 600;
/// The most bytes a small budget gives the latest summary line.
const SUMMARY_ROOM_MAX: usize = 640;
const DAY_SECS: f64 = 86_400.0;
/// Files named in a question that count as in play, and shared terms scored.
const MAX_FILES: usize = 8;
const MAX_TERMS: usize = 3;
/// Area words too common to say which part of the project a question is about.
const GENERIC_AREAS: [&str; 10] = [
    "src", "lib", "app", "core", "test", "tests", "docs", "pkg", "cmd", "internal",
];

/// Characters of the area in a line.
const AREA_CAP: usize = 60;

/// Where the answer comes from, which sets the budget.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Engine {
    Cli,
    Server { window_tokens: Option<usize> },
}

/// Bytes of rendered notes a turn may inject: a local server gets 3% of its
/// window (4 bytes a token) between 600 and 1500, always below a CLI. It
/// counts the lines of the notes only: the opening and closing delimiters and
/// the data line are outside it, and the send path counts the whole block when
/// it fits the history (`fit()`).
pub fn budget_for(engine: Engine) -> usize {
    match engine {
        Engine::Cli => CLI_BUDGET,
        Engine::Server {
            window_tokens: Some(tokens),
        } => (tokens.saturating_mul(12) / 100).clamp(SERVER_MIN, SERVER_MAX),
        Engine::Server {
            window_tokens: None,
        } => UNKNOWN_WINDOW_BUDGET,
    }
}

/// A note read from disk with what the load decided about it.
pub struct Candidate<'a> {
    pub note: &'a LocalNote,
    /// False for a note with a strong instruction marker.
    pub injectable: bool,
    /// True when another note replaced it.
    pub replaced: bool,
}

pub struct RankCtx<'a> {
    /// The area of the chat folder, `.` at the root.
    pub area: &'a str,
    pub question: &'a str,
    pub now: i64,
    /// Whether a repository-relative path still exists; `None` when it was
    /// not checked (the caller's cap): such a ref scores nothing.
    pub ref_exists: &'a dyn Fn(&str) -> Option<bool>,
}

/// The points of one note, by part.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Parts {
    pub area: i32,
    pub terms: i32,
    pub kind: i32,
    pub pinned: i32,
    pub user: i32,
    pub summary: i32,
    pub recency: i32,
    pub refs: i32,
}

impl Parts {
    pub fn total(&self) -> i32 {
        self.area
            + self.terms
            + self.kind
            + self.pinned
            + self.user
            + self.summary
            + self.recency
            + self.refs
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Pick {
    pub id: String,
    pub parts: Parts,
    pub total: i32,
    /// Bytes of the line and its line break.
    pub bytes: usize,
    pub line: String,
    /// The question words the note shares, sorted.
    pub shared: Vec<String>,
}

/// Notes left out, by reason.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Counts {
    pub replaced: usize,
    pub untrusted: usize,
    pub unrelated: usize,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Injection {
    pub budget: usize,
    pub used: usize,
    pub picked: Vec<Pick>,
    /// Ranked notes that did not fit: id and score.
    pub over_budget: Vec<(String, i32)>,
    pub excluded: Counts,
}

/// Ranks `candidates` against the question and fills `budget` from the top.
pub fn rank(candidates: &[Candidate], ctx: &RankCtx, budget: usize) -> Injection {
    let mut out = Injection {
        budget,
        ..Injection::default()
    };
    let latest = latest_summary(candidates);
    let cwd = components(ctx.area);
    let files = files_in_play(ctx.question);
    let question = terms(ctx.question).collect::<HashSet<_>>();
    let mut scored: Vec<(&LocalNote, Parts, Vec<String>)> = Vec::new();
    for c in candidates {
        if c.replaced {
            out.excluded.replaced += 1;
            continue;
        }
        if !c.injectable {
            out.excluded.untrusted += 1;
            continue;
        }
        let note = c.note;
        let is_latest = latest == Some(note.id.as_str());
        let comps = components(&note.area);
        let named: Vec<&str> = comps
            .iter()
            .map(String::as_str)
            .filter(|c| {
                c.chars().count() >= 4 && !GENERIC_AREAS.contains(c) && question.contains(*c)
            })
            .collect();
        let area = area_points(&comps, &cwd, &files, !named.is_empty());
        let shared = shared_terms(note, &question, &named);
        if area == 0 && shared.is_empty() && !note.pinned && !is_latest {
            out.excluded.unrelated += 1;
            continue;
        }
        let parts = Parts {
            area,
            terms: 10 * shared.len() as i32,
            kind: kind_points(note.kind),
            pinned: if note.pinned { 20 } else { 0 },
            user: if note.origin == Origin::User { 10 } else { 0 },
            summary: if is_latest { 15 } else { 0 },
            recency: recency_points(note.updated, ctx.now),
            refs: 0,
        };
        scored.push((note, parts, shared));
    }
    // Refs touch the disk, so they are checked as a note comes up to be
    // picked: until then a note counts with the most refs can add (+5), and a
    // stale one drops back and the next is looked at. Notes never reached stay
    // unchecked. Each path is asked once.
    let mut known: HashMap<String, Option<bool>> = HashMap::new();
    let mut check = |note: &LocalNote| {
        let mut exists = |r: &str| {
            *known
                .entry(r.to_owned())
                .or_insert_with(|| (ctx.ref_exists)(r))
        };
        refs_points(&note.refs, &mut exists)
    };
    let mut picks: Vec<(Pick, bool, i64)> = Vec::new();
    let place = |out: &mut Injection,
                 picks: &mut Vec<(Pick, bool, i64)>,
                 note: &LocalNote,
                 parts: &Parts,
                 shared: Vec<String>,
                 line: String| {
        let (total, bytes) = (parts.total(), line.len() + 1);
        if picks.len() < MAX_PICKED && out.used + bytes <= budget {
            out.used += bytes;
            let pick = Pick {
                id: note.id.clone(),
                parts: *parts,
                total,
                bytes,
                line,
                shared,
            };
            picks.push((pick, note.pinned, note.updated));
        } else {
            out.over_budget.push((note.id.clone(), total));
        }
    };
    // The latest summary goes first, cut to a third of the budget (up to half
    // on a small one, at most 640 bytes) so the other notes keep room: it is
    // never lost to them.
    if let Some(at) = scored.iter().position(|(_, p, _)| p.summary > 0) {
        let (note, mut parts, shared) = scored.swap_remove(at);
        parts.refs = check(note);
        place(
            &mut out,
            &mut picks,
            note,
            &parts,
            shared,
            render(
                note,
                SUMMARY_LINE_CAP,
                Some((budget / 3).max((budget / 2).min(SUMMARY_ROOM_MAX))),
            ),
        );
    }
    let mut heap: BinaryHeap<Key> = scored
        .iter()
        .enumerate()
        .map(|(i, (note, parts, _))| Key::new(note, parts, i, false))
        .collect();
    while let Some(key) = heap.pop() {
        if picks.len() >= MAX_PICKED || out.used >= budget {
            heap.push(key);
            break;
        }
        let (note, parts, shared) = &mut scored[key.idx];
        if !key.done {
            parts.refs = check(note);
            heap.push(Key::new(note, parts, key.idx, true));
            continue;
        }
        place(
            &mut out,
            &mut picks,
            note,
            parts,
            std::mem::take(shared),
            render(note, LINE_CAP, None),
        );
    }
    // What was not reached still ranks: listed by its best-case total.
    for key in heap.into_sorted_vec().into_iter().rev() {
        out.over_budget.push((key.id.0.to_owned(), key.total));
    }
    // Shown by score; ties by pin, then newer, then id.
    picks.sort_by(|(a, pa, ua), (b, pb, ub)| {
        (b.total, pb, ub, &a.id).cmp(&(a.total, pa, ua, &b.id))
    });
    out.picked = picks.into_iter().map(|(pick, ..)| pick).collect();
    out
}

/// Heap key: the best note is the greatest. A note not yet checked for refs
/// counts with the best case (+5).
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key<'a> {
    total: i32,
    pinned: bool,
    updated: i64,
    id: Reverse<&'a str>,
    idx: usize,
    done: bool,
}

impl<'a> Key<'a> {
    fn new(note: &'a LocalNote, parts: &Parts, idx: usize, done: bool) -> Key<'a> {
        Key {
            total: parts.total() + if done { 0 } else { 5 },
            pinned: note.pinned,
            updated: note.updated,
            id: Reverse(&note.id),
            idx,
            done,
        }
    }
}

/// The newest summary note that may be injected.
fn latest_summary<'a>(candidates: &[Candidate<'a>]) -> Option<&'a str> {
    candidates
        .iter()
        .filter(|c| c.injectable && !c.replaced && c.note.origin == Origin::Summary)
        .max_by(|a, b| {
            a.note
                .updated
                .cmp(&b.note.updated)
                .then(b.note.id.cmp(&a.note.id))
        })
        .map(|c| c.note.id.as_str())
}

/// `- [kind · area] text (n-xxxx)` with the text on one line and cut.
fn render(note: &LocalNote, cap: usize, room: Option<usize>) -> String {
    let flat: String = note.text.split_whitespace().collect::<Vec<_>>().join(" ");
    let area: String = note.area.chars().take(AREA_CAP).collect();
    let short: String = note.id.chars().take(6).collect();
    let head = format!("- [{} · {}] ", note.kind.as_str(), area);
    let tail = format!(" ({short})");
    // `room` is the bytes the whole line and its break may take.
    let mut left = room.map(|r| r.saturating_sub(head.len() + tail.len() + 1));
    let mut text = String::new();
    for c in flat.chars().take(cap) {
        if left.is_some_and(|l| l < c.len_utf8()) {
            break;
        }
        left = left.map(|l| l - c.len_utf8());
        text.push(c);
    }
    format!("{head}{text}{tail}")
}

fn kind_points(kind: MemKind) -> i32 {
    match kind {
        MemKind::Decision | MemKind::Architecture => 10,
        MemKind::Preference => 9,
        MemKind::Bugfix => 7,
        MemKind::Config | MemKind::Pattern => 6,
        MemKind::Discovery => 4,
    }
}

/// `10 * 0.5^(days / 30)`, rounded; a note from the future counts as new.
fn recency_points(updated: i64, now: i64) -> i32 {
    let days = (now.saturating_sub(updated).max(0) as f64) / DAY_SECS;
    (10.0 * 0.5_f64.powf(days / 30.0)).round() as i32
}

/// +5 when every ref exists, -15 when one is missing, 0 without refs or when
/// one was not checked and none is missing.
fn refs_points(refs: &[String], exists: &mut dyn FnMut(&str) -> Option<bool>) -> i32 {
    if refs.is_empty() {
        0
    } else {
        let mut unknown = false;
        for r in refs {
            match exists(r) {
                Some(false) => return -15,
                None => unknown = true,
                Some(true) => {}
            }
        }
        if unknown { 0 } else { 5 }
    }
}

/// The lowercase parts of a `/`-joined path, without empty or `.` parts.
fn components(path: &str) -> Vec<String> {
    path.split('/')
        .filter(|p| !p.is_empty() && *p != ".")
        .map(str::to_ascii_lowercase)
        .collect()
}

/// 30 when the note area holds the chat folder, a file in play or a word of
/// the question (a whole, specific area word), 20 for a
/// sub-area of the chat folder (below the root), 10 for a root note.
fn area_points(note: &[String], cwd: &[String], files: &[Vec<String>], named: bool) -> i32 {
    if note.is_empty() {
        return 10;
    }
    let holds = |path: &[String]| path.starts_with(note);
    if holds(cwd) || files.iter().any(|f| holds(f)) || named {
        30
    } else if !cwd.is_empty() && note.starts_with(cwd) {
        20
    } else {
        0
    }
}

/// The path-like words of a question: they hold a `/`.
fn files_in_play(question: &str) -> Vec<Vec<String>> {
    question
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| ",;:!?()\"'`.".contains(c)))
        .filter(|w| w.contains('/') && !w.contains("://") && !w.eq_ignore_ascii_case("and/or"))
        .take(MAX_FILES)
        .map(components)
        .collect()
}

const STOPWORDS: [&str; 24] = [
    "the", "and", "for", "with", "that", "this", "what", "why", "how", "does", "are", "you", "not",
    "from", "del", "los", "las", "una", "que", "por", "con", "para", "como", "pero",
];

/// Lowercase words of at least 3 characters, without the stop words.
pub(super) fn terms(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 3)
        .map(str::to_lowercase)
        .filter(|w| !STOPWORDS.contains(&w.as_str()))
}

/// The distinct question terms the note shares, at most `MAX_TERMS`, sorted.
fn shared_terms(note: &LocalNote, question: &HashSet<String>, skip: &[&str]) -> Vec<String> {
    if question.is_empty() {
        return Vec::new();
    }
    let mut found: HashSet<String> = HashSet::new();
    let words = terms(&note.text)
        .chain(terms(&note.area))
        .chain(note.refs.iter().flat_map(|r| terms(r).collect::<Vec<_>>()));
    for word in words {
        if question.contains(&word) && !skip.contains(&word.as_str()) {
            found.insert(word);
            if found.len() >= MAX_TERMS {
                break;
            }
        }
    }
    let mut found: Vec<String> = found.into_iter().collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::memory::local::note::NewNote;

    const NOW: i64 = 1_700_000_000;

    fn note(id: &str, area: &str, kind: &str, text: &str) -> LocalNote {
        let new = NewNote::new(kind, area, text, Origin::Model).expect("note");
        LocalNote::from_new(new, id.into(), "m-1".into(), NOW)
    }

    fn run(notes: &[LocalNote], area: &str, question: &str, budget: usize) -> Injection {
        let all: Vec<Candidate> = notes
            .iter()
            .map(|note| Candidate {
                note,
                injectable: true,
                replaced: false,
            })
            .collect();
        rank(&all, &ctx(area, question), budget)
    }

    fn ctx<'a>(area: &'a str, question: &'a str) -> RankCtx<'a> {
        RankCtx {
            area,
            question,
            now: NOW,
            ref_exists: &|_| Some(true),
        }
    }

    fn ids(out: &Injection) -> Vec<&str> {
        out.picked.iter().map(|p| p.id.as_str()).collect()
    }

    #[test]
    fn a_pick_names_the_question_words_it_shares() {
        let notes = [note(
            "n-1",
            "src/api",
            "decision",
            "Use Axum for the router",
        )];
        let out = run(&notes, ".", "which axum router", 2400);
        assert_eq!(out.picked[0].shared, ["axum", "router"]);
        let out = run(&notes, "src/api", "hello", 2400);
        assert!(out.picked[0].shared.is_empty());
    }

    #[test]
    fn the_chat_area_ranks_first() {
        let notes = [
            note("n-back", "backend", "decision", "alpha"),
            note("n-front", "frontend", "decision", "alpha"),
        ];
        let out = run(&notes, "frontend", "hello", 2400);
        assert_eq!(ids(&out), ["n-front"]);
        assert_eq!(out.excluded.unrelated, 1);
        let root = run(&notes, ".", "alpha", 2400);
        assert_eq!(root.picked.len(), 2);
    }

    #[test]
    fn a_question_about_the_topic_beats_the_area() {
        let notes = [
            note("n-front", "frontend", "decision", "colors of the theme"),
            note("n-back", "backend", "decision", "API timeout is 30 seconds"),
        ];
        let out = run(
            &notes,
            "frontend",
            "why does the backend API timeout?",
            2400,
        );
        assert_eq!(ids(&out), ["n-back", "n-front"]);
        assert_eq!(
            (out.picked[0].parts.area, out.picked[0].parts.terms),
            (30, 20)
        );
    }

    #[test]
    fn an_area_word_in_the_question_puts_the_area_in_play_without_the_text() {
        let notes = [
            note("n-front", "frontend", "decision", "colors of the theme"),
            note("n-back", "backend", "decision", "limits are low"),
        ];
        let out = run(&notes, "frontend", "what about the backend?", 2400);
        assert_eq!(ids(&out), ["n-back", "n-front"]);
        assert_eq!(out.picked[0].parts.area, 30);
    }

    #[test]
    fn and_or_and_urls_are_not_files_in_play() {
        assert!(files_in_play("use this and/or that, see https://a.b/c/d").is_empty());
        assert_eq!(files_in_play("open src/lib.rs now").len(), 1);
    }

    #[test]
    fn the_latest_summary_fits_the_smallest_server_budget() {
        let mut n = note("n-1", ".", "decision", &"s".repeat(900));
        n.origin = Origin::Summary;
        let budget = budget_for(Engine::Server {
            window_tokens: Some(1_000),
        });
        let out = run(&[n], ".", "", budget);
        assert_eq!(ids(&out), ["n-1"]);
        assert!(out.used <= budget);
    }

    #[test]
    fn the_latest_summary_text_has_room_on_a_small_and_a_big_budget() {
        let mut n = note("n-1", ".", "decision", &"x".repeat(900));
        n.origin = Origin::Summary;
        let text = |budget| {
            let out = run(std::slice::from_ref(&n), ".", "", budget);
            assert!(out.used <= budget);
            out.picked[0].line.matches('x').count()
        };
        // Half of the smallest server budget, less the line around the text.
        let small = text(600);
        assert!((250..=300).contains(&small), "{small}");
        // A CLI budget keeps the whole 600 characters.
        assert_eq!(text(2400), 600);
    }

    #[test]
    fn a_ref_that_was_not_checked_scores_nothing_and_is_not_stale() {
        let mut n = note("n-1", ".", "decision", "alpha");
        n.refs = vec!["a.rs".into(), "b.rs".into()];
        let all = [Candidate {
            note: &n,
            injectable: true,
            replaced: false,
        }];
        let score = |exists: &dyn Fn(&str) -> Option<bool>| {
            let ctx = RankCtx {
                ref_exists: exists,
                ..ctx(".", "alpha")
            };
            rank(&all, &ctx, 2400).picked[0].parts.refs
        };
        assert_eq!(score(&|_| None), 0);
        assert_eq!(score(&|r| (r == "a.rs").then_some(true)), 0, "one unknown");
        assert_eq!(score(&|r| (r == "a.rs").then_some(false)), -15);
        assert_eq!(score(&|_| Some(true)), 5);
    }

    #[test]
    fn a_long_area_is_cut_in_the_line() {
        let area = "a/".repeat(100);
        let out = run(&[note("n-1", &area, "decision", "x")], &area, "", 2400);
        assert!(out.picked[0].line.len() < 150);
    }

    #[test]
    fn a_pinned_note_wins_an_equal_total() {
        // Pinned: root area 10 + discovery 4 + pin 20; plain: area 30 + 4.
        let mut pinned = note("n-z", ".", "discovery", "x");
        pinned.pinned = true;
        let plain = note("n-a", "frontend", "discovery", "x");
        let out = run(&[plain, pinned], "frontend", "", 2400);
        assert_eq!(out.picked[0].total, out.picked[1].total);
        assert_eq!(ids(&out), ["n-z", "n-a"]);
    }

    #[test]
    fn input_order_does_not_change_the_result() {
        let notes: Vec<LocalNote> = (0..12)
            .map(|i| {
                let mut n = note(&format!("n-{i:02}"), "frontend", "decision", "same");
                n.updated = NOW - (i % 3) * 3600;
                n.pinned = i % 5 == 0;
                n
            })
            .collect();
        let base = run(&notes, "frontend", "same", 2400);
        let mut reversed = notes.clone();
        reversed.reverse();
        let shuffled: Vec<LocalNote> = [7, 2, 11, 0, 5, 9, 1, 8, 3, 10, 4, 6]
            .iter()
            .map(|&i| notes[i].clone())
            .collect();
        assert_eq!(run(&reversed, "frontend", "same", 2400), base);
        assert_eq!(run(&shuffled, "frontend", "same", 2400), base);
    }

    #[test]
    fn a_stale_note_drops_out_and_the_next_one_is_checked_too() {
        let notes: Vec<LocalNote> = (0..5000)
            .map(|i| {
                let mut n = note(&format!("n-{i:05}"), ".", "decision", "x");
                n.refs = (0..3).map(|j| format!("f{i}_{j}.rs")).collect();
                n
            })
            .collect();
        let calls = std::cell::Cell::new(0);
        // The first 20 notes (the best by id) have a missing path.
        let check = |path: &str| {
            calls.set(calls.get() + 1);
            let stale = path.strip_prefix('f').and_then(|p| p.split('_').next());
            Some(!stale.is_some_and(|i| i.parse::<usize>().is_ok_and(|i| i < 20)))
        };
        let all: Vec<Candidate> = notes
            .iter()
            .map(|note| Candidate {
                note,
                injectable: true,
                replaced: false,
            })
            .collect();
        let ctx = RankCtx {
            ref_exists: &check,
            ..ctx(".", "")
        };
        let out = rank(&all, &ctx, 2400);
        assert_eq!(out.picked.len(), MAX_PICKED);
        assert!(out.picked.iter().all(|p| p.parts.refs == 5));
        assert!(out.picked.iter().all(|p| p.id.as_str() >= "n-00020"));
        assert!(calls.get() <= (MAX_PICKED + 20) * 3, "{}", calls.get());
    }

    #[test]
    fn over_budget_lists_every_ranked_note_that_did_not_fit() {
        let notes: Vec<LocalNote> = (0..20)
            .map(|i| note(&format!("n-{i:02}"), ".", "decision", "x"))
            .collect();
        let out = run(&notes, ".", "", 2400);
        assert_eq!(out.picked.len(), MAX_PICKED);
        assert_eq!(out.over_budget.len(), 8);
        assert_eq!(out.over_budget[0].0, "n-12");
    }

    #[test]
    fn a_low_ranked_summary_is_picked_without_checking_the_whole_store() {
        let mut notes: Vec<LocalNote> = (0..5000)
            .map(|i| {
                let mut n = note(&format!("n-{i:05}"), ".", "decision", "x");
                n.refs = (0..3).map(|j| format!("f{i}_{j}.rs")).collect();
                n
            })
            .collect();
        let mut summary = note("n-sum", "backend", "discovery", "old");
        summary.origin = Origin::Summary;
        summary.updated = NOW - 400 * 86_400;
        summary.refs = vec!["s.rs".into()];
        notes.push(summary);
        let calls = std::cell::Cell::new(0);
        let check = |_: &str| {
            calls.set(calls.get() + 1);
            Some(true)
        };
        let all: Vec<Candidate> = notes
            .iter()
            .map(|note| Candidate {
                note,
                injectable: true,
                replaced: false,
            })
            .collect();
        let ctx = RankCtx {
            ref_exists: &check,
            ..ctx(".", "")
        };
        let out = rank(&all, &ctx, 2400);
        assert!(ids(&out).contains(&"n-sum"));
        assert_eq!(out.picked.len(), MAX_PICKED);
        assert!(calls.get() <= (MAX_PICKED - 1) * 3 + 1, "{}", calls.get());
    }

    #[test]
    fn the_latest_summary_is_cut_to_the_room_left_by_a_better_note() {
        let mut plain = note("n-1", ".", "decision", &"p".repeat(200));
        plain.pinned = true;
        let mut summary = note("n-2", ".", "decision", &"s".repeat(900));
        summary.origin = Origin::Summary;
        let out = run(&[plain, summary], ".", "", 600);
        assert_eq!(ids(&out), ["n-1", "n-2"]);
        assert!(out.used <= 600);
    }

    #[test]
    fn a_generic_or_short_area_word_does_not_put_the_area_in_play() {
        let notes = [note("n-1", "backend/src", "decision", "x")];
        let out = run(&notes, "frontend", "fix the src bug", 2400);
        assert_eq!(out.picked[0].parts.area, 0);
        assert_eq!(out.picked[0].parts.terms, 10);
        let mut short = note("n-2", "ui", "decision", "y");
        short.pinned = true;
        let out = run(&[short], "frontend", "the ui", 2400);
        assert_eq!(out.picked[0].parts.area, 0);
    }

    #[test]
    fn frontend_src_beats_backend_src_when_the_question_names_frontend() {
        let notes = [
            note("n-back", "backend/src", "decision", "x"),
            note("n-front", "frontend/src", "decision", "x"),
        ];
        let out = run(&notes, ".", "a bug in the frontend src", 2400);
        assert_eq!(ids(&out), ["n-front", "n-back"]);
        assert_eq!(out.picked[1].parts.area, 0);
    }

    #[test]
    fn an_area_word_is_not_also_counted_as_a_term() {
        let notes = [note("n-1", "backend", "decision", "limits")];
        let out = run(&notes, "frontend", "the backend", 2400);
        assert_eq!(
            (out.picked[0].parts.area, out.picked[0].parts.terms),
            (30, 0)
        );
    }

    #[test]
    fn pinned_first_and_stale_last() {
        let mut pinned = note("n-a", "frontend", "decision", "alpha");
        pinned.pinned = true;
        let plain = note("n-b", "frontend", "decision", "alpha");
        let mut stale = note("n-c", "frontend", "decision", "alpha");
        stale.refs = vec!["gone.rs".into()];
        let notes = [stale, plain, pinned];
        let all: Vec<Candidate> = notes
            .iter()
            .map(|note| Candidate {
                note,
                injectable: true,
                replaced: false,
            })
            .collect();
        let missing = |path: &str| Some(path != "gone.rs");
        let ctx = RankCtx {
            ref_exists: &missing,
            ..ctx("frontend", "")
        };
        let out = rank(&all, &ctx, 2400);
        assert_eq!(ids(&out), ["n-a", "n-b", "n-c"]);
        assert_eq!(out.picked[2].parts.refs, -15);
    }

    #[test]
    fn the_same_input_gives_the_same_order() {
        let notes: Vec<LocalNote> = (0..20)
            .map(|i| note(&format!("n-{i:02}"), "frontend", "decision", "same text"))
            .collect();
        let a = run(&notes, "frontend", "same", 2400);
        let b = run(&notes, "frontend", "same", 2400);
        assert_eq!(a, b);
    }

    #[test]
    fn the_parts_follow_the_design() {
        let mut n = note("n-1", "frontend/src", "preference", "use tokens");
        n.origin = Origin::User;
        n.updated = NOW - 30 * 86_400;
        n.refs = vec!["a.rs".into()];
        n.pinned = true;
        let out = run(&[n], "frontend/src", "tokens", 2400);
        let p = out.picked[0].parts;
        assert_eq!(
            p,
            Parts {
                area: 30,
                terms: 10,
                kind: 9,
                pinned: 20,
                user: 10,
                summary: 0,
                recency: 5,
                refs: 5
            }
        );
        assert_eq!(out.picked[0].total, 89);
    }

    #[test]
    fn the_area_points_are_30_20_10_and_0() {
        let notes = [
            note("n-in", "frontend", "decision", "x"),
            note("n-sub", "frontend/src/ui", "decision", "x"),
            note("n-root", ".", "decision", "x"),
            note("n-other", "backend", "decision", "x"),
        ];
        let out = run(&notes, "frontend/src", "", 2400);
        let area = |id: &str| out.picked.iter().find(|p| p.id == id).map(|p| p.parts.area);
        assert_eq!(area("n-in"), Some(30));
        assert_eq!(area("n-sub"), Some(20));
        assert_eq!(area("n-root"), Some(10));
        assert_eq!(area("n-other"), None);
        // A file named in the question puts its area in play.
        let files = run(&notes, "frontend/src", "see backend/api/mod.rs", 2400);
        let backend = files.picked.iter().find(|p| p.id == "n-other");
        assert_eq!(backend.map(|p| p.parts.area), Some(30));
    }

    #[test]
    fn terms_are_ten_each_to_thirty_with_stop_words_out() {
        let n = note("n-1", "docs", "decision", "alpha beta gamma delta");
        let out = run(&[n], ".", "the alpha beta gamma delta", 2400);
        assert_eq!(out.picked[0].parts.terms, 30);
        let n = note("n-2", ".", "decision", "the and for");
        let out = run(&[n], ".", "the and for", 2400);
        assert_eq!(out.picked[0].parts.terms, 0);
    }

    #[test]
    fn kind_weights_and_recency() {
        let weights = [
            ("decision", 10),
            ("architecture", 10),
            ("preference", 9),
            ("bugfix", 7),
            ("config", 6),
            ("pattern", 6),
            ("discovery", 4),
        ];
        for (kind, points) in weights {
            let out = run(&[note("n-1", ".", kind, "x")], ".", "", 2400);
            assert_eq!(out.picked[0].parts.kind, points, "{kind}");
        }
        assert_eq!(recency_points(NOW, NOW), 10);
        assert_eq!(recency_points(NOW - 60 * 86_400, NOW), 3);
        assert_eq!(recency_points(NOW + 99, NOW), 10);
    }

    #[test]
    fn the_latest_summary_gets_15_and_is_never_unrelated() {
        let mut old = note("n-old", "backend", "discovery", "x");
        old.origin = Origin::Summary;
        old.updated = NOW - 100;
        let mut new = note("n-new", "backend", "discovery", "x");
        new.origin = Origin::Summary;
        let out = run(&[old, new], "frontend", "hello", 2400);
        assert_eq!(ids(&out), ["n-new"]);
        assert_eq!(out.picked[0].parts.summary, 15);
        assert_eq!(out.excluded.unrelated, 1);
    }

    #[test]
    fn replaced_untrusted_and_unrelated_notes_are_left_out() {
        let notes = [
            note("n-ok", "frontend", "decision", "x"),
            note("n-old", "frontend", "decision", "x"),
            note("n-bad", "frontend", "decision", "x"),
            note("n-far", "backend", "decision", "x"),
        ];
        let flags = [(true, false), (true, true), (false, false), (true, false)];
        let all: Vec<Candidate> = notes
            .iter()
            .zip(flags)
            .map(|(note, (injectable, replaced))| Candidate {
                note,
                injectable,
                replaced,
            })
            .collect();
        let out = rank(&all, &ctx("frontend", ""), 2400);
        assert_eq!(ids(&out), ["n-ok"]);
        assert_eq!(
            out.excluded,
            Counts {
                replaced: 1,
                untrusted: 1,
                unrelated: 1
            }
        );
        // An unrelated note that is pinned stays.
        let mut far = note("n-pin", "backend", "decision", "x");
        far.pinned = true;
        assert_eq!(ids(&run(&[far], "frontend", "", 2400)), ["n-pin"]);
    }

    #[test]
    fn ties_break_by_pinned_then_newer_then_id() {
        let mut a = note("n-c", ".", "decision", "x");
        a.updated = NOW - 3600;
        let mut b = note("n-b", ".", "decision", "x");
        b.updated = NOW - 3600;
        let c = note("n-z", ".", "decision", "x");
        let out = run(&[a, b, c], ".", "", 2400);
        assert_eq!(ids(&out), ["n-z", "n-b", "n-c"]);
    }

    #[test]
    fn the_budget_by_engine() {
        assert_eq!(budget_for(Engine::Cli), 2400);
        let server = |tokens| {
            budget_for(Engine::Server {
                window_tokens: tokens,
            })
        };
        assert_eq!(server(None), 900);
        assert_eq!(server(Some(1_000)), 600);
        assert_eq!(server(Some(8_000)), 960);
        assert_eq!(server(Some(1_000_000)), 1500);
        assert_eq!(server(Some(usize::MAX)), 1500);
        assert!(server(Some(1_000_000)) < budget_for(Engine::Cli));
    }

    #[test]
    fn the_cut_skips_what_does_not_fit_and_never_cuts_a_note() {
        let long = "w".repeat(250);
        let notes = [
            note("n-1", ".", "decision", &long),
            note("n-2", ".", "decision", &long),
            note("n-3", ".", "decision", "short"),
        ];
        // Each long line is about 275 bytes: 3.5 of them do not fit in 600.
        let one = run(&notes[..1], ".", "", 2400).picked[0].bytes;
        let out = run(&notes, ".", "", one * 2 + one / 2);
        assert_eq!(ids(&out), ["n-1", "n-2", "n-3"]);
        let tight = run(&notes, ".", "", one + 40);
        assert_eq!(ids(&tight), ["n-1", "n-3"]);
        assert_eq!(tight.over_budget.len(), 1);
        assert_eq!(tight.over_budget[0].0, "n-2");
        assert!(tight.used <= tight.budget);
    }

    #[test]
    fn at_most_twelve_notes_with_lines_cut_at_280_and_600() {
        let notes: Vec<LocalNote> = (0..15)
            .map(|i| note(&format!("n-{i:02}"), ".", "decision", "x"))
            .collect();
        assert_eq!(run(&notes, ".", "", 2400).picked.len(), MAX_PICKED);
        let text = "y".repeat(900);
        let plain = run(&[note("n-1", ".", "decision", &text)], ".", "", 2400);
        assert!(plain.picked[0].line.contains(&"y".repeat(280)));
        assert!(!plain.picked[0].line.contains(&"y".repeat(281)));
        let mut summary = note("n-2", ".", "decision", &text);
        summary.origin = Origin::Summary;
        let latest = run(&[summary], ".", "", 2400);
        assert!(latest.picked[0].line.contains(&"y".repeat(600)));
        assert!(!latest.picked[0].line.contains(&"y".repeat(601)));
    }

    #[test]
    fn a_line_is_one_line_with_the_kind_area_and_short_id() {
        let n = note(
            "n-3f9aabbccddeeff00",
            "frontend",
            "decision",
            "Use\nAxum\n\nnow",
        );
        let out = run(&[n], "frontend", "", 2400);
        assert_eq!(
            out.picked[0].line,
            "- [decision · frontend] Use Axum now (n-3f9a)"
        );
        assert_eq!(out.picked[0].bytes, out.picked[0].line.len() + 1);
    }

    #[test]
    fn five_thousand_notes_rank_within_a_time_bound() {
        let notes: Vec<LocalNote> = (0..5000)
            .map(|i| {
                let text = format!("note {i} about thing{} and {}", i % 50, "word ".repeat(200));
                let mut n = note(
                    &format!("n-{i:05}"),
                    &format!("area{}/sub", i % 40),
                    "bugfix",
                    &text,
                );
                n.refs = vec!["a.rs".into(); 5];
                n
            })
            .collect();
        let start = std::time::Instant::now();
        let out = run(&notes, "area3", "why thing7 and area3 fail", 2400);
        // The bound catches a blow-up (quadratic scoring), not a slow machine:
        // a debug build on a shared CI runner, next to thousands of parallel
        // tests, took over 2 s (macOS Intel), so debug builds get more room.
        let bound = if cfg!(debug_assertions) { 15 } else { 2 };
        let took = start.elapsed();
        assert!(
            took < std::time::Duration::from_secs(bound),
            "ranking 5000 notes took {took:?}, over {bound} s"
        );
        assert!(out.used <= 2400 && out.picked.len() <= MAX_PICKED);
    }
}
