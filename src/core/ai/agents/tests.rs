use std::time::{Duration, Instant};

use super::*;
use crate::core::{ai::orchestra::WorkerKey, layout::PaneId};

const STATES: [(AgentState, &str); 7] = [
    (AgentState::Waiting, "waiting"),
    (AgentState::Working, "working"),
    (AgentState::Idle, "idle"),
    (AgentState::Done, "done"),
    (AgentState::Failed, "failed"),
    (AgentState::Cancelled, "cancelled"),
    (AgentState::TimedOut, "timed out"),
];

fn chat(pane: u32) -> AgentKey {
    AgentKey::Chat(PaneId::for_test(pane))
}

fn worker(pane: u32, run: u64, id: u32) -> AgentKey {
    AgentKey::Worker(PaneId::for_test(pane), WorkerKey::for_test(run, id))
}

fn snap(key: AgentKey, state: AgentState) -> AgentSnap {
    AgentSnap {
        key,
        state,
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
        ended_after: None,
        ask: None,
    }
}

fn row(tab: usize, key: AgentKey, state: AgentState) -> AgentRow {
    AgentRow {
        snap: snap(key, state),
        tab,
        folder: Some("/home/me/project".into()),
        since: None,
        summary: None,
        task: None,
    }
}

fn keys(rows: &[AgentRow]) -> Vec<AgentKey> {
    rows.iter().map(|r| r.snap.key).collect()
}

#[test]
fn state_labels_cover_seven_states() {
    for (state, label) in STATES {
        assert_eq!(state.label(), label);
    }
}

#[test]
fn only_waiting_has_mark() {
    let marked: Vec<_> = STATES
        .iter()
        .filter(|(state, _)| state.has_mark())
        .map(|(_, label)| *label)
        .collect();
    assert_eq!(marked, ["waiting"]);
}

#[test]
fn order_waiting_working_rest() {
    let mut rows = vec![
        row(0, chat(1), AgentState::Idle),
        row(0, worker(1, 1, 1), AgentState::Working),
        row(1, chat(2), AgentState::Waiting),
        row(0, worker(1, 1, 2), AgentState::Failed),
    ];
    order(&mut rows);
    assert_eq!(
        keys(&rows),
        [chat(2), worker(1, 1, 1), chat(1), worker(1, 1, 2)]
    );
}

#[test]
fn order_stable_across_clocks() {
    let t0 = Instant::now();
    let build = |at: Instant, shift: u64| {
        let mut rows = vec![
            row(0, worker(1, 1, 3), AgentState::Working),
            row(0, worker(1, 1, 1), AgentState::Working),
            row(0, worker(1, 1, 2), AgentState::Working),
        ];
        for (i, r) in rows.iter_mut().enumerate() {
            // The older the row, the later it would sort by elapsed time.
            r.since = Some(at + Duration::from_secs(shift * i as u64));
        }
        order(&mut rows);
        keys(&rows)
    };
    let first = build(t0, 1);
    let second = build(t0 + Duration::from_secs(500), 7);
    assert_eq!(first, [worker(1, 1, 1), worker(1, 1, 2), worker(1, 1, 3)]);
    assert_eq!(first, second);
}

#[test]
fn order_ties_by_tab_pane_worker() {
    let mut rows = vec![
        row(1, chat(1), AgentState::Idle),
        row(0, worker(5, 1, 2), AgentState::Idle),
        row(0, worker(5, 1, 1), AgentState::Idle),
        row(0, chat(5), AgentState::Idle),
        row(0, chat(4), AgentState::Idle),
    ];
    order(&mut rows);
    assert_eq!(
        keys(&rows),
        [chat(4), chat(5), worker(5, 1, 1), worker(5, 1, 2), chat(1)]
    );
}

fn seen(clock: &mut AgentClock, at: Instant, list: &[(AgentKey, AgentState)]) -> Vec<Transition> {
    clock.observe(list, at)
}

#[test]
fn clock_elapsed_75s_reads_1m15s() {
    let t0 = Instant::now();
    let mut clock = AgentClock::default();
    seen(&mut clock, t0, &[(chat(1), AgentState::Working)]);
    let mut r = row(0, chat(1), AgentState::Working);
    r.since = clock.since(chat(1));
    assert_eq!(
        elapsed_text(r.elapsed(t0 + Duration::from_secs(75))),
        "1m15s"
    );
    assert_eq!(elapsed_text(r.elapsed(t0 + Duration::from_secs(9))), "9s");
}

#[test]
fn clock_never_goes_backwards() {
    let t0 = Instant::now();
    let later = t0 + Duration::from_secs(30);
    let mut clock = AgentClock::default();
    seen(&mut clock, later, &[(chat(1), AgentState::Working)]);
    // An earlier `now` neither moves the stamp back nor shows a negative time.
    seen(&mut clock, t0, &[(chat(1), AgentState::Working)]);
    assert_eq!(clock.since(chat(1)), Some(later));
    let mut r = row(0, chat(1), AgentState::Working);
    r.since = clock.since(chat(1));
    assert_eq!(r.elapsed(t0), Duration::ZERO);
    // A change seen with an earlier `now` stamps no earlier than the last.
    seen(&mut clock, t0, &[(chat(1), AgentState::Idle)]);
    assert_eq!(clock.since(chat(1)), Some(later));
}

#[test]
fn clock_resets_on_state_change() {
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_secs(40);
    let t2 = t0 + Duration::from_secs(50);
    let mut clock = AgentClock::default();
    seen(&mut clock, t0, &[(chat(1), AgentState::Working)]);
    seen(&mut clock, t1, &[(chat(1), AgentState::Working)]);
    assert_eq!(clock.since(chat(1)), Some(t0));
    seen(&mut clock, t2, &[(chat(1), AgentState::Waiting)]);
    assert_eq!(clock.since(chat(1)), Some(t2));
}

#[test]
fn clock_emits_transition_once() {
    let t0 = Instant::now();
    let mut clock = AgentClock::default();
    let first = seen(&mut clock, t0, &[(chat(1), AgentState::Working)]);
    assert_eq!(
        first,
        [Transition {
            key: chat(1),
            from: None,
            to: AgentState::Working
        }]
    );
    let again = seen(&mut clock, t0, &[(chat(1), AgentState::Working)]);
    assert_eq!(again, []);
    let changed = seen(&mut clock, t0, &[(chat(1), AgentState::Waiting)]);
    assert_eq!(
        changed,
        [Transition {
            key: chat(1),
            from: Some(AgentState::Working),
            to: AgentState::Waiting
        }]
    );
    assert_eq!(seen(&mut clock, t0, &[(chat(1), AgentState::Waiting)]), []);
}

#[test]
fn clock_drops_vanished_keys() {
    let t0 = Instant::now();
    let t1 = t0 + Duration::from_secs(5);
    let mut clock = AgentClock::default();
    seen(
        &mut clock,
        t0,
        &[(chat(1), AgentState::Idle), (chat(2), AgentState::Idle)],
    );
    seen(&mut clock, t0, &[(chat(2), AgentState::Idle)]);
    assert_eq!(clock.since(chat(1)), None);
    assert_eq!(clock.since(chat(2)), Some(t0));
    // A pane id is never reused, but a key that comes back starts afresh.
    let back = seen(&mut clock, t1, &[(chat(1), AgentState::Idle)]);
    assert_eq!(clock.since(chat(1)), Some(t1));
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].from, None);
    assert_eq!(clock.since(chat(2)), None);
}

fn width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

const LONG_FOLDER: &str = "/home/me/work/some-very-long-organisation/another-long-folder/project";
const LONG_MODEL: &str = "qwen3-coder:30b-a3b-instruct-q8_0";

fn long_row(state: AgentState, model: &str, folder: &str) -> (AgentRow, Instant) {
    let t0 = Instant::now();
    let mut r = row(1, chat(3), state);
    r.snap.model = Some(model.into());
    r.folder = Some(folder.into());
    r.since = Some(t0);
    (r, t0 + Duration::from_secs(75))
}

#[test]
fn fit_80_cuts_folder_then_model_then_engine() {
    // Only the folder is too long: it alone is cut.
    let (r, now) = long_row(AgentState::Working, LONG_MODEL, LONG_FOLDER);
    let line = fit_line(&r, now, 80);
    assert!(width(&line) <= 80, "{line}");
    assert!(
        line.contains("ollama") && line.contains(LONG_MODEL),
        "{line}"
    );
    assert!(!line.contains(LONG_FOLDER) && line.ends_with('…'), "{line}");

    // A model too long for the line is cut once the folder is down to its mark.
    let huge = "m".repeat(90);
    let (r, now) = long_row(AgentState::Working, &huge, LONG_FOLDER);
    let line = fit_line(&r, now, 80);
    assert!(width(&line) <= 80, "{line}");
    assert!(line.contains("ollama") && !line.contains(&huge), "{line}");
    assert!(line.contains("m…"), "{line}");

    // The engine is the last to go.
    let (mut r, now) = long_row(AgentState::Working, &huge, LONG_FOLDER);
    r.snap.engine = "e".repeat(85);
    let line = fit_line(&r, now, 80);
    assert!(width(&line) <= 80, "{line}");
    assert!(line.contains("working") && line.contains("e…"), "{line}");
}

#[test]
fn fit_keeps_state_mark_tabpane_elapsed() {
    let huge = "x".repeat(200);
    let (r, now) = long_row(AgentState::Waiting, &huge, &huge);
    let line = fit_line(&r, now, 80);
    assert!(line.starts_with('!'), "{line}");
    for kept in ["waiting", "t2 p3", "1m15s"] {
        assert!(line.contains(kept), "{kept} in {line}");
    }
    // A worker names its worker, and no other state carries the mark.
    let mut w = row(0, worker(3, 1, 2), AgentState::Failed);
    w.snap.ended_after = Some(Duration::from_secs(9));
    let line = fit_line(&w, now, 80);
    assert!(!line.contains('!'), "{line}");
    for kept in ["failed", "t1 p3 w2", "9s"] {
        assert!(line.contains(kept), "{kept} in {line}");
    }
}

#[test]
fn fit_140_cuts_nothing() {
    let (r, now) = long_row(AgentState::Working, LONG_MODEL, LONG_FOLDER);
    let line = fit_line(&r, now, 140);
    assert!(!line.contains('…'), "{line}");
    for whole in ["ollama", LONG_MODEL, LONG_FOLDER] {
        assert!(line.contains(whole), "{whole} in {line}");
    }
}

#[test]
fn fit_ends_with_ellipsis() {
    let (r, now) = long_row(AgentState::Working, LONG_MODEL, LONG_FOLDER);
    // Whatever the width, a line that lost something says so.
    for cols in [30, 45, 60, 80] {
        let line = fit_line(&r, now, cols);
        assert!(width(&line) <= cols, "{cols}: {line}");
        assert!(line.ends_with('…'), "{cols}: {line}");
    }
    // One that lost nothing does not.
    assert!(!fit_line(&r, now, 200).ends_with('…'));
}

#[test]
fn fit_width_1_no_panic() {
    let (r, now) = long_row(AgentState::Waiting, LONG_MODEL, LONG_FOLDER);
    assert_eq!(fit_line(&r, now, 1), "…");
    assert_eq!(fit_line(&r, now, 0), "");
    for cols in 2..12 {
        let line = fit_line(&r, now, cols);
        assert!(width(&line) <= cols, "{cols}: {line}");
    }
}

#[test]
fn fit_sanitizes_text() {
    let (mut r, now) = long_row(AgentState::Idle, "mod\x1b[31mel\n", "/tmp/a\tb\x07c");
    r.snap.engine = "eng\x1b]0;title\x07ine".into();
    let line = fit_line(&r, now, 140);
    assert!(!line.chars().any(char::is_control), "{line:?}");
    assert!(
        line.contains("model") && line.contains("/tmp/a b"),
        "{line:?}"
    );
}

#[test]
fn fit_wide_chars_cut_mid_char_never_panics_or_overflows() {
    // Wide chars make a cut narrower than asked; the line still fits.
    let folder = "/home/me/プロジェクト/あいうえお/かきくけこ";
    let model = "aあbいcうdえeお-モデル";
    for engine in ["ollama", "あいうえおかきくけこさしすせそ"] {
        for cols in 20..120 {
            let (mut r, now) = long_row(AgentState::Working, model, folder);
            r.snap.engine = engine.into();
            let line = fit_line(&r, now, cols);
            assert!(width(&line) <= cols, "{cols}: {line}");
        }
    }
    // The folder alone is cut when that suffices: model and engine stay.
    let (r, now) = long_row(AgentState::Working, model, folder);
    let head_and_parts = width(&fit_line(&r, now, 1000));
    let line = fit_line(&r, now, head_and_parts - 3);
    assert!(line.contains("ollama") && line.contains(model), "{line}");
}

// ---- ask_fits measures as the renderer draws ---------------------------------

#[test]
fn ask_fits_counts_each_cluster_like_the_renderer() {
    let room = ask_room(80, 25, 1).unwrap();
    let cap = room - ASK_INDENT;
    // Plain ASCII fills the line exactly and still fits; one more does not.
    assert!(ask_fits(80, 25, 1, &"a".repeat(cap)));
    assert!(!ask_fits(80, 25, 1, &"a".repeat(cap + 1)));
    // "لا" is 1 column whole but 2 drawn cluster by cluster: n pairs at the
    // boundary must not be taken for fitting.
    let pairs = "\u{644}\u{627}".repeat(cap / 2);
    assert!(ask_fits(80, 25, 1, &"a".repeat(cap - 2 * (cap / 2) + 1)));
    assert!(!ask_fits(80, 25, 1, &format!("{pairs}a")), "tail clipped");
    assert!(!ask_fits(80, 25, 1, &format!("{pairs}{pairs}; rm -rf ~")));
}

#[test]
fn a_zero_width_cluster_is_never_a_whole_view() {
    // ratatui drops a cluster of no width, so the line is not what was asked.
    assert!(!ask_fits(80, 25, 1, "\u{301}ab"));
    assert!(!ask_fits(80, 25, 1, "\u{200d}ab"));
    assert!(ask_fits(80, 25, 1, "e\u{301}b"));
}

#[test]
fn a_summary_with_a_tab_or_a_break_is_not_what_the_chat_shows() {
    assert_eq!(summary_line("a b"), ("a b".to_owned(), true));
    assert_eq!(summary_line("a\tb"), ("a b".to_owned(), false));
    assert_eq!(summary_line("a\nb"), ("a b".to_owned(), false));
    assert_eq!(summary_line("a\rb"), ("a b".to_owned(), false));
    assert!(!summary_line("a\u{7}b").1);
}
