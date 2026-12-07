//! `/memory why`: what the last turn injected from the local notes and why,
//! as plain lines. Pure: the clock and the counts come from the caller.

use crate::core::ai::memory::local::{
    rank::{Injection, Pick},
    screen::{FLAG_INSTRUCTION, Loaded},
};

/// What the load left out, for the last two lines.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Skipped {
    pub foreign: usize,
    pub unreadable: usize,
}

/// The lines of `/memory why` for the last turn: a header, one row per
/// injected note, then what was left out and what the load skipped.
pub fn lines(
    last: Option<(u64, &Injection)>,
    notes: &[Loaded],
    now: i64,
    skipped: Skipped,
) -> Vec<String> {
    let mut out = Vec::new();
    match last.filter(|(_, inj)| !inj.picked.is_empty()) {
        None => out.push("no notes were injected".to_owned()),
        Some((turn, inj)) => {
            let n = inj.picked.len();
            let plural = if n == 1 { "note" } else { "notes" };
            out.push(format!(
                "memory why · turn {turn} · {n} {plural} · {} of {} bytes",
                inj.used, inj.budget
            ));
            out.extend(inj.picked.iter().map(|p| row(p, notes, now)));
        }
    }
    if let Some((_, inj)) = last {
        out.extend(left_out(inj));
    }
    if skipped.foreign > 0 || skipped.unreadable > 0 {
        let mut parts = Vec::new();
        if skipped.foreign > 0 {
            let n = skipped.foreign;
            parts.push(format!(
                "{n} {} from others ignored",
                if n == 1 { "note" } else { "notes" }
            ));
        }
        if skipped.unreadable > 0 {
            parts.push(format!("{} unreadable skipped", skipped.unreadable));
        }
        out.push(format!("  from disk: {}", parts.join(" · ")));
    }
    out
}

fn row(pick: &Pick, notes: &[Loaded], now: i64) -> String {
    let p = &pick.parts;
    let parts: Vec<String> = [
        ("area", p.area),
        ("terms", p.terms),
        ("kind", p.kind),
        ("pinned", p.pinned),
        ("user", p.user),
        ("summary", p.summary),
        ("recency", p.recency),
        ("refs", p.refs),
    ]
    .iter()
    .filter(|(_, points)| *points != 0)
    .map(|(name, points)| format!("{name} {points}"))
    .collect();
    let short: String = pick.id.chars().take(6).collect();
    let mut row = match notes.iter().find(|l| l.note.id == pick.id) {
        Some(l) => format!("  {short} {} · {}", l.note.kind.as_str(), l.note.area),
        None => format!("  {short}"),
    };
    row.push_str(&format!("  {} = {}", pick.total, parts.join(" + ")));
    if !pick.shared.is_empty() {
        row.push_str(&format!(" · shared: {}", pick.shared.join(", ")));
    }
    if let Some(l) = notes.iter().find(|l| l.note.id == pick.id) {
        row.push_str(&format!(" · {}", age(l.note.updated, now)));
        if p.refs != 0 {
            row.push_str(if p.refs > 0 {
                " · path exists"
            } else {
                " · path missing"
            });
        }
        if l.note.flags.iter().any(|f| f == FLAG_INSTRUCTION) {
            row.push_str(&format!(" · {FLAG_INSTRUCTION}"));
        }
    } else {
        row.push_str(" · (note no longer loaded)");
    }
    row
}

/// How old a note is, in whole days.
pub fn age(updated: i64, now: i64) -> String {
    match now.saturating_sub(updated).max(0) / 86_400 {
        0 => "today".to_owned(),
        1 => "1 day old".to_owned(),
        days => format!("{days} days old"),
    }
}

fn left_out(inj: &Injection) -> Option<String> {
    let mut parts = Vec::new();
    if let Some((id, total)) = inj.over_budget.iter().max_by_key(|(_, t)| *t) {
        let short: String = id.chars().take(6).collect();
        parts.push(format!(
            "{} over budget (best {short}, {total})",
            inj.over_budget.len()
        ));
    }
    let c = inj.excluded;
    for (n, what) in [
        (c.untrusted, "not trusted"),
        (c.replaced, "replaced"),
        (c.unrelated, "unrelated"),
    ] {
        if n > 0 {
            parts.push(format!("{n} {what}"));
        }
    }
    (!parts.is_empty()).then(|| format!("  left out: {}", parts.join(" · ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::memory::local::{
        note::{LocalNote, NewNote, Origin},
        rank::{Candidate, RankCtx, rank},
        screen::screen_loaded,
    };

    const NOW: i64 = 1_700_000_000;
    const DAY: i64 = 86_400;

    fn loaded(id: &str, area: &str, kind: &str, text: &str, age_days: i64) -> Loaded {
        let new = NewNote::new(kind, area, text, Origin::Model).expect("note");
        screen_loaded(LocalNote::from_new(
            new,
            id.into(),
            "m-1".into(),
            NOW - age_days * DAY,
        ))
    }

    fn ranked(notes: &[Loaded], question: &str, budget: usize) -> Injection {
        let all: Vec<Candidate> = notes
            .iter()
            .map(|l| Candidate {
                note: &l.note,
                injectable: l.injectable,
                replaced: false,
            })
            .collect();
        let ctx = RankCtx {
            area: "src/api",
            question,
            now: NOW,
            ref_exists: &|r| Some(r != "gone.rs"),
        };
        rank(&all, &ctx, budget)
    }

    fn why(notes: &[Loaded], question: &str, budget: usize, skipped: Skipped) -> Vec<String> {
        let inj = ranked(notes, question, budget);
        lines(Some((3, &inj)), notes, NOW, skipped)
    }

    #[test]
    fn a_row_gives_area_words_kind_recency_and_the_score_parts() {
        let notes = [loaded(
            "n-3f9a1",
            "src/api",
            "decision",
            "Use Axum for the API",
            3,
        )];
        let out = why(&notes, "which axum version", 2400, Skipped::default());
        assert_eq!(out[0], "memory why · turn 3 · 1 note · 54 of 2400 bytes");
        let row = &out[1];
        assert!(row.starts_with("  n-3f9a decision · src/api  "), "{row}");
        assert!(
            row.contains(" = area 30 + terms 10 + kind 10 + recency 9"),
            "{row}"
        );
        assert!(row.contains("shared: axum"), "{row}");
        assert!(row.contains("3 days old"), "{row}");
        assert!(
            !row.contains("pinned") && !row.contains("instruction-like"),
            "{row}"
        );
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn pinned_flagged_and_path_state_are_shown() {
        let mut pinned = loaded("n-p", "src/api", "decision", "Keep the router flat", 0);
        pinned.note.pinned = true;
        let mut flagged = loaded("n-f", "src/api", "bugfix", "Setting rules stay flat", 0);
        flagged.note.flags = vec!["instruction-like".into()];
        let mut with_refs = loaded("n-r", "src/api", "config", "Port setting lives here", 0);
        with_refs.note.refs = vec!["src/main.rs".into()];
        let mut gone = loaded("n-g", "src/api", "config", "Old setting lives here", 0);
        gone.note.refs = vec!["gone.rs".into()];
        let notes = [pinned, flagged, with_refs, gone];
        let out = why(&notes, "setting", 2400, Skipped::default());
        let row = |id: &str| out.iter().find(|l| l.contains(id)).expect(id).clone();
        assert!(row("n-p").contains("pinned"));
        assert!(row("n-f").contains("instruction-like"));
        assert!(row("n-r").contains("path exists"));
        assert!(row("n-g").contains("path missing"));
        assert!(row("n-g").contains("today"));
    }

    #[test]
    fn what_was_left_out_and_skipped_on_disk_comes_after_the_rows() {
        let notes = [
            loaded(
                "n-1",
                "src/api",
                "decision",
                "Use Axum for the API today",
                0,
            ),
            loaded(
                "n-2",
                "src/api",
                "decision",
                "Use Axum for the router today",
                0,
            ),
        ];
        // The budget fits one line, so the other is over budget.
        let out = why(
            &notes,
            "axum",
            60,
            Skipped {
                foreign: 3,
                unreadable: 1,
            },
        );
        let n = out.len();
        assert!(
            out[n - 2].starts_with("  left out: 1 over budget (best "),
            "{out:?}"
        );
        assert_eq!(
            out[n - 1],
            "  from disk: 3 notes from others ignored · 1 unreadable skipped"
        );
    }

    #[test]
    fn a_pick_whose_note_is_gone_says_so() {
        let notes = [loaded("n-1", "src/api", "decision", "Use Axum today", 0)];
        let inj = ranked(&notes, "axum", 2400);
        let out = lines(Some((3, &inj)), &[], NOW, Skipped::default());
        assert!(out[1].ends_with(" · (note no longer loaded)"), "{out:?}");
    }

    #[test]
    fn nothing_injected_says_so_and_still_gives_the_counts() {
        let out = lines(None, &[], NOW, Skipped::default());
        assert_eq!(out, ["no notes were injected"]);
        let inj = Injection::default();
        let out = lines(
            Some((2, &inj)),
            &[],
            NOW,
            Skipped {
                foreign: 1,
                unreadable: 0,
            },
        );
        assert_eq!(
            out,
            [
                "no notes were injected",
                "  from disk: 1 note from others ignored"
            ]
        );
    }
}
