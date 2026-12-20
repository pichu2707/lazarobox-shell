//! Who needs the user on the board: the states an idle chat can be in, the
//! notice when a turn ends and the key that goes from one agent to the next.

use super::board_agent::{
    asking, assert_beside, joined, launch, open, prompt_ready, select, tree_of,
};
use super::board_chat::{
    ask_drive, asks, board_on, chat_mut, composer, drawn, prefixed, ready, typed,
};
use super::run_pane::enter_turn;
use super::tasks::{selected, store};
use super::tile_input::{notice, tap, tap_char, writes};
use super::tiles::screen;
use super::*;
use crate::core::{
    ai::{
        agents::AgentKey,
        chat::engine::{ChatError, Finish, StreamEvent},
        orchestra::{RunId, WorkerId, worker::WorkerStatus},
    },
    tasks::{
        TaskId,
        tiles::{Chip, Tile},
    },
};

const BIG: (u16, u16) = (194, 35);
const SIZES: [(u16, u16); 3] = [BIG, (120, 40), (80, 24)];
const TITLES: [&str; 6] = [
    "Create the project",
    "Blog models",
    "Page templates with a header, a menu and a footer",
    "Contact form",
    "Send the form by mail",
    "Legal texts",
];

/// Six tasks with an agent each, all idle with nothing to send, and the keys
/// on the list.
pub(super) fn team((cols, rows): (u16, u16)) -> (App, Vec<PaneId>) {
    let mut store = store(&TITLES);
    for (n, task) in (1..).zip(&mut store.tasks) {
        task.worktree = Some(tree_of(n).to_owned());
    }
    let mut a = board_on(ready(cols, rows), store);
    let panes: Vec<PaneId> = (1..=6).map(|id| launch(&mut a, id)).collect();
    for pane in &panes {
        chat_mut(&mut a, *pane).composer_mut().clear();
    }
    select(&mut a, 1);
    (a, panes)
}

/// The agent of task `id` gets a message and works; the keys go back.
pub(super) fn work(a: &mut App, id: u32) -> u64 {
    open(a, id);
    let chat = a.focused();
    typed(a, "start");
    prompt_ready(a, chat);
    wait(1000);
    let turn = enter_turn(a);
    prefixed(a, "h");
    turn
}

pub(super) fn ends(a: &mut App, pane: PaneId, turn: u64) -> Vec<Effect> {
    wait(1000);
    a.update(AppEvent::Chat(pane, turn, StreamEvent::Done(Finish::Stop)))
}

pub(super) fn fails(a: &mut App, pane: PaneId, turn: u64) {
    wait(1000);
    let why = ChatError::Failed("no".to_owned());
    a.update(AppEvent::Chat(pane, turn, StreamEvent::Error(why)));
}

/// #1 and #5 wait, #2 finished, #3 was not started, #4 is idle and seen and
/// #6 works.
fn mixed(size: (u16, u16)) -> (App, Vec<PaneId>) {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    ends(&mut a, panes[1], turn);
    let turn = work(&mut a, 4);
    ends(&mut a, panes[3], turn);
    open(&mut a, 4);
    prefixed(&mut a, "h");
    work(&mut a, 6);
    chat_mut(&mut a, panes[2]).composer_mut().paste("the task");
    for at in [0, 4] {
        wait(1000);
        ask_drive(&mut a, panes[at]);
        a.update(AppEvent::AnimTick);
    }
    select(&mut a, 1);
    a.update(AppEvent::Resize {
        cols: size.0,
        rows: size.1,
    });
    (a, panes)
}

pub(super) fn wait(ms: u64) {
    NOW_MS.with(|n| n.set(n.get() + ms));
}

pub(super) fn tile(a: &App, pane: PaneId) -> Tile {
    let mut tiles = a.board_tiles().into_iter();
    (tiles.find(|t| t.key == AgentKey::Chat(pane))).expect("a tile")
}

fn chips(a: &App, panes: &[PaneId]) -> Vec<Chip> {
    panes.iter().map(|p| tile(a, *p).chip).collect()
}

/// The rows of the list, with the `cols` columns it has at most.
fn row_of(a: &App, size: (u16, u16), start: &str) -> String {
    let rows = screen(a, size);
    let found = rows.iter().find(|r| r.starts_with(start));
    found
        .unwrap_or_else(|| panic!("{start}: {rows:#?}"))
        .clone()
}

// ---- the states --------------------------------------------------------------

#[test]
fn an_idle_chat_says_whether_it_started_finished_or_was_seen() {
    let (a, panes) = mixed(BIG);
    let want = [
        Chip::Waiting,
        Chip::Finished,
        Chip::NotStarted,
        Chip::Idle,
        Chip::Waiting,
        Chip::Running,
    ];
    assert_eq!(chips(&a, &panes), want);
    let status = |at: usize| tile(&a, panes[at]).status;
    assert!(status(1).starts_with("finished · "), "{}", status(1));
    assert!(status(1).ends_with(" ago · your turn"), "{}", status(1));
    assert_eq!(status(2), "not started");
    assert!(status(3).starts_with("idle · "), "{}", status(3));
}

#[test]
fn a_text_that_waits_is_not_started_only_for_an_agent_of_a_task() {
    let (mut a, panes) = team(BIG);
    assert_eq!(tile(&a, panes[2]).chip, Chip::Idle, "nothing to send");
    super::board_chat::go(&mut a);
    let board_chat = a.focused();
    typed(&mut a, "a draft");
    assert_eq!(tile(&a, board_chat).chip, Chip::Idle);
    prefixed(&mut a, "h");
    // A draft after the first turn is not a task that was not sent.
    let turn = work(&mut a, 3);
    ends(&mut a, panes[2], turn);
    open(&mut a, 3);
    typed(&mut a, "more");
    assert_eq!(tile(&a, panes[2]).chip, Chip::Idle);
}

#[test]
fn only_a_key_that_opens_the_agent_marks_it_seen() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    ends(&mut a, panes[1], turn);
    let chip = |a: &App| tile(a, panes[1]).chip;
    // It is beside and in sight, and the keys are on the board.
    assert_eq!(a.drawn_chat().map(|d| d.0), Some(panes[1]));
    assert_eq!(chip(&a), Chip::Finished);
    for size in SIZES {
        a.update(AppEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
    }
    launch(&mut a, 3);
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_none());
    let mut a = board_on(a, store(&TITLES));
    assert_eq!(chip(&a), Chip::Finished, "a board opened again");
    open(&mut a, 2);
    assert_eq!(chip(&a), Chip::Idle);
    prefixed(&mut a, "h");
    assert_eq!(chip(&a), Chip::Idle);
    // The next turn that ends marks it again, and its own tab counts as well.
    let turn = work(&mut a, 2);
    assert_eq!(chip(&a), Chip::Running);
    ends(&mut a, panes[1], turn);
    assert_eq!(chip(&a), Chip::Finished);
    select(&mut a, 2);
    tap_char(&mut a, 'g');
    assert!(a.board().is_none() && a.focused() == panes[1]);
    assert_eq!(chip(&a), Chip::Idle);
}

#[test]
fn a_turn_that_ends_under_the_keys_is_seen_at_once() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    open(&mut a, 2);
    ends(&mut a, panes[1], turn);
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle);
    assert_eq!(notice(&a), "");
    // One the user stops is not finished either.
    work(&mut a, 2);
    open(&mut a, 2);
    for _ in 0..2 {
        tap(&mut a, KeyCode::Esc);
    }
    prefixed(&mut a, "h");
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle);
}

#[test]
fn the_states_show_on_the_tile_the_row_and_the_counts() {
    let (mut a, _) = mixed(BIG);
    let text = joined(&a, BIG.0, BIG.1);
    for want in [
        "#1 Create the project  ! waiting",
        "#2 Blog models  ● finished",
        "○ not started",
        "#4 Contact form  · idle",
        " · 2 waiting · 1 finished · 1 not started",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    for start in ["#1 ! ", "#2 ● ", "#3 ○ ", "#4 doing ", "#5 ! ", "#6 doing "] {
        row_of(&a, BIG, start);
    }
    // The chat in the whole body leaves one row that names them.
    open(&mut a, 4);
    prefixed(&mut a, "z");
    row_of(&a, BIG, "! #1 · ! #5 · ● #2 · ○ #3");
}

#[test]
fn the_counts_of_what_is_out_of_view_say_the_states() {
    let (mut a, _) = mixed((80, 24));
    select(&mut a, 6);
    let text = joined(&a, 80, 24);
    assert!(
        text.contains("↑ 4 more · 1 waiting · 1 finished · 1 not"),
        "{text}"
    );
}

#[test]
fn no_room_never_cuts_the_waiting_count_for_the_others() {
    for cols in 24..=200 {
        let (mut a, _) = mixed(BIG);
        a.update(AppEvent::Resize { cols, rows: 24 });
        let head = screen(&a, (cols, 24))
            .into_iter()
            .find(|r| r.starts_with("Supervise"));
        let head = head.expect("the header");
        assert!(head.contains("· 2 waiting"), "{cols}: {head}");
        assert!(
            !head.contains("not started") || head.contains("1 finished"),
            "{cols}: {head}"
        );
        if cols >= 60 {
            assert!(head.contains("1 finished"), "{cols}: {head}");
        }
    }
}

// ---- the notice --------------------------------------------------------------

#[test]
fn a_turn_that_ends_says_whose_it_was_and_moves_nothing() {
    let (mut a, panes) = team(BIG);
    let two = work(&mut a, 2);
    let three = work(&mut a, 3);
    let four = work(&mut a, 4);
    open(&mut a, 1);
    let shells = |effects: &[Effect]| {
        let rings = |e: &&Effect| matches!(e, Effect::Bell | Effect::Notify { .. });
        (
            effects.iter().filter(rings).count(),
            writes(effects) + super::board_chat::resizes(effects),
        )
    };
    let before = chat_mut(&mut a, panes[0]).composer().text();
    let effects = ends(&mut a, panes[1], two);
    assert_eq!(notice(&a), "tasks: #2's agent finished; your turn");
    assert_eq!(shells(&effects), (0, 0), "`notify` is off here");
    assert_beside(&a, panes[0]);
    assert_eq!(selected(&a), Some(TaskId(1)));
    assert_eq!(composer(&a, panes[0]), before);
    // More of them before a key are one line, and a failure is told apart.
    ends(&mut a, panes[2], three);
    assert_eq!(notice(&a), "tasks: #2, #3 ended their turn; your turn");
    tap_char(&mut a, 'x');
    assert_eq!(notice(&a), "");
    fails(&mut a, panes[3], four);
    assert_eq!(notice(&a), "tasks: #4's agent failed; your turn");
    assert_eq!(tile(&a, panes[3]).chip, Chip::Failed);
    // It goes after a notice that was there, never in its place.
    prefixed(&mut a, "h");
    let turn = work(&mut a, 2);
    a.notice = Some("Agent waiting for you in pane 9".to_owned());
    ends(&mut a, panes[1], turn);
    assert_eq!(
        notice(&a),
        "Agent waiting for you in pane 9 · #2's agent finished; your turn"
    );
}

#[test]
fn the_desktop_alert_of_a_turn_is_still_one() {
    use crate::core::ai::config::{AiConfig, NotifyMode};
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    open(&mut a, 1);
    let mut ai: AiConfig = a.ai().clone();
    ai.set_notify(NotifyMode::Auto);
    a.ai = ai;
    let effects = ends(&mut a, panes[1], turn);
    let alerts = effects
        .iter()
        .filter(|e| matches!(e, Effect::Notify { .. }));
    assert_eq!(alerts.count(), 1, "{effects:?}");
}

#[test]
fn with_the_board_closed_the_turn_is_kept_and_nothing_is_said() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    let said = notice(&a);
    ends(&mut a, panes[1], turn);
    assert_eq!(notice(&a), said);
    let a = board_on(a, store(&TITLES));
    assert_eq!(tile(&a, panes[1]).chip, Chip::Finished);
}

#[test]
fn a_turn_the_user_cancelled_is_not_finished() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    open(&mut a, 2);
    wait(1000);
    tap(&mut a, KeyCode::Esc);
    prefixed(&mut a, "h");
    a.notice = None;
    a.update(AppEvent::Chat(
        panes[1],
        turn,
        StreamEvent::Error(ChatError::Interrupted),
    ));
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle);
    assert_eq!(notice(&a), "");
    tap_char(&mut a, 'p');
    assert_eq!(notice(&a), "tasks: no agent waits or has finished");
}

#[test]
fn a_turn_that_goes_on_is_not_finished() {
    // With a message that was queued behind it.
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    open(&mut a, 2);
    typed(&mut a, "more");
    wait(1000);
    tap(&mut a, KeyCode::Enter);
    prefixed(&mut a, "h");
    a.notice = None;
    ends(&mut a, panes[1], turn);
    assert_eq!(tile(&a, panes[1]).chip, Chip::Running);
    assert_eq!(notice(&a), "");
    // With a worker at work.
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    let chat = chat_mut(&mut a, panes[1]);
    chat.set_orch_run(Some(RunId(7)));
    let worker = super::orchestra_run::row(RunId(7), 1, WorkerStatus::Running);
    a.update(AppEvent::Orchestra(panes[1], worker));
    a.notice = None;
    ends(&mut a, panes[1], turn);
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle);
    assert_eq!(notice(&a), "");
}

#[test]
fn a_draft_in_a_chat_that_already_worked_is_not_a_task_not_started() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    ends(&mut a, panes[1], turn);
    open(&mut a, 2);
    typed(&mut a, "a draft");
    prefixed(&mut a, "h");
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle);
}

#[test]
fn a_failed_agent_not_seen_is_counted_and_p_goes_to_it() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    fails(&mut a, panes[1], turn);
    let text = |a: &App| joined(a, BIG.0, BIG.1);
    assert!(text(&a).contains(" live · 1 failed"), "{}", text(&a));
    assert!(text(&a).contains(" · 1 failed: p · "), "{}", text(&a));
    let turn = work(&mut a, 3);
    ends(&mut a, panes[2], turn);
    assert!(text(&a).contains(" live · 1 failed · 1 finished"));
    assert!(text(&a).contains(" · 1 failed · 1 finished: p · "));
    tap_char(&mut a, 'p');
    assert_beside(&a, panes[1]);
    prefixed(&mut a, "h");
    assert!(!text(&a).contains("1 failed"), "{}", text(&a));
    assert_eq!(tile(&a, panes[1]).chip, Chip::Failed, "it is still marked");
}

// ---- the next one ------------------------------------------------------------

#[test]
fn p_goes_from_one_agent_that_needs_the_user_to_the_next() {
    let (mut a, panes) = mixed(BIG);
    // #1 has waited longest, then #5; #2 finished; #3 and #4 are no stop.
    tap_char(&mut a, 'p');
    assert_beside(&a, panes[0]);
    assert_eq!(selected(&a), Some(TaskId(1)));
    for at in [4, 1, 0, 4, 0] {
        wait(1000);
        prefixed(&mut a, "p");
        assert_beside(&a, panes[at]);
    }
    assert!(
        asks(&a, panes[0]) && asks(&a, panes[4]),
        "none was answered"
    );
    assert_eq!(tile(&a, panes[1]).chip, Chip::Idle, "it was opened");
    // One that starts to wait goes before those that were already looked at.
    ask_drive(&mut a, panes[3]);
    wait(1000);
    a.update(AppEvent::AnimTick);
    prefixed(&mut a, "p");
    assert_beside(&a, panes[3]);
}

#[test]
fn p_works_on_the_tiles_and_on_a_narrow_screen() {
    for size in SIZES {
        let (mut a, panes) = mixed(size);
        tap(&mut a, KeyCode::Tab);
        tap_char(&mut a, 'p');
        assert_beside(&a, panes[0]);
        prefixed(&mut a, "h");
        wait(1000);
        tap_char(&mut a, 'p');
        assert_beside(&a, panes[4]);
    }
}

#[test]
fn p_with_nobody_to_go_to_says_so_and_moves_nothing() {
    let (mut a, panes) = team(BIG);
    tap_char(&mut a, 'p');
    assert_eq!(notice(&a), "tasks: no agent waits or has finished");
    assert_eq!(a.input(), InputMode::Tasks);
    ask_drive(&mut a, panes[0]);
    a.update(AppEvent::AnimTick);
    tap_char(&mut a, 'p');
    assert_beside(&a, panes[0]);
    prefixed(&mut a, "p");
    assert_eq!(notice(&a), "tasks: no other agent waits or has finished");
    assert_beside(&a, panes[0]);
    prefixed(&mut a, "h");
    tap_char(&mut a, 'p');
    assert_beside(&a, panes[0]);
}

#[test]
fn ctrl_space_p_with_no_board_says_where_it_works() {
    let mut a = ready(80, 24);
    let effects = prefixed(&mut a, "p");
    assert_eq!(writes(&effects), 0);
    assert_eq!(a.input(), InputMode::Terminal);
    assert_eq!(
        notice(&a),
        "Ctrl+Space p goes to the next agent that needs you; open the board first (Ctrl+Space B)"
    );
}

#[test]
fn a_held_p_types_nothing_and_an_early_y_answers_nobody() {
    for from_chat in [false, true] {
        let (mut a, panes) = mixed(BIG);
        let to = if from_chat {
            tap_char(&mut a, 'p');
            wait(1000);
            a.update(ctrl_space());
            panes[4]
        } else {
            panes[0]
        };
        let_go();
        for _ in 0..6 {
            a.update(key('p'));
            wait(30);
        }
        assert_beside(&a, to);
        assert_eq!(composer(&a, to), "", "{from_chat}");
        tap_char(&mut a, 'y');
        assert!(asks(&a, to), "{from_chat}: too early");
        wait(1000);
        tap_char(&mut a, 'y');
        assert!(!asks(&a, to), "{from_chat}");
        assert!(asks(&a, panes[if from_chat { 0 } else { 4 }]));
    }
}

#[test]
fn a_held_p_is_not_typed_where_nothing_is_asked() {
    for from_chat in [false, true] {
        let (mut a, panes) = team(BIG);
        let turn = work(&mut a, 2);
        ends(&mut a, panes[1], turn);
        if from_chat {
            open(&mut a, 4);
            wait(1000);
            a.update(ctrl_space());
        }
        let_go();
        for _ in 0..6 {
            a.update(key('p'));
            wait(30);
        }
        assert_beside(&a, panes[1]);
        assert_eq!(composer(&a, panes[1]), "", "{from_chat}");
        // Once it is let go, it is text as any other.
        tap_char(&mut a, 'p');
        assert_eq!(composer(&a, panes[1]), "p", "{from_chat}");
    }
}

#[test]
fn a_second_p_does_nothing_in_the_chat_that_just_opened() {
    type Ask = fn(&mut App, PaneId);
    let asks: [(&str, char, Ask); 5] = [
        ("a command", 'p', |_, _| {}),
        ("a failed worker", 'p', |a, pane| {
            withdraw(a, pane);
            chat_mut(a, pane).set_orch_alert(Some(crate::core::ai::chat::OrchAlert {
                run: RunId(7),
                worker: WorkerId(1),
                class: crate::core::ai::orchestra::worker::ErrorClass::Other,
                text: "boom".into(),
            }));
        }),
        ("the conversations", 'n', |a, pane| {
            withdraw(a, pane);
            chat_mut(a, pane).open_list();
        }),
        ("the notes", 'q', |a, pane| {
            withdraw(a, pane);
            chat_mut(a, pane).open_memory_panel(0);
        }),
        ("a command", 'y', |_, _| {}),
    ];
    for (what, code, ask) in asks {
        let (mut a, one, _) = asking("git status");
        prefixed(&mut a, "h");
        ask(&mut a, one);
        let_go();
        tap(&mut a, KeyCode::Enter);
        assert_beside(&a, one);
        let state = |a: &App| {
            let chat = super::run_pane::chat(a, one);
            let shown = (chat.list().is_some(), chat.memory_panel().is_some());
            (chat.run_target(), chat.orch_picker().is_some(), shown)
        };
        let before = state(&a);
        // After the time a held key has, and before the delay is over.
        wait(600);
        let effects = a.update(key(code));
        assert_eq!(effects, vec![], "{what} {code}");
        assert_eq!(state(&a), before, "{what} {code}");
        assert_eq!(composer(&a, one), "", "{what} {code}");
        let said = notice(&a);
        assert!(said.contains("just opened"), "{what} {code}: {said}");
        wait(1000);
        a.update(key(code));
        assert!(!notice(&a).contains("just opened"), "{what} {code}");
    }
}

fn withdraw(a: &mut App, pane: PaneId) {
    let asks = chat_mut(a, pane).approvals_mut();
    let id = asks.pending().unwrap().id();
    asks.withdraw(id);
}

#[test]
fn a_plain_p_in_the_chat_is_text() {
    let (mut a, panes) = mixed(BIG);
    open(&mut a, 4);
    tap_char(&mut a, 'p');
    assert_beside(&a, panes[3]);
    assert_eq!(composer(&a, panes[3]), "p");
}

// ---- how it looks ------------------------------------------------------------

#[test]
fn the_footers_name_the_key_that_goes_to_the_next() {
    for size in SIZES {
        let (mut a, _) = mixed(size);
        let foot = |a: &App| screen(a, size)[usize::from(size.1) - 2].clone();
        assert!(foot(&a).contains("2 waiting: p · "), "{}", foot(&a));
        open(&mut a, 1);
        let text = foot(&a);
        assert!(
            text.starts_with("1 waiting · Ctrl+Space p next · Ctrl+Space h board"),
            "{text}"
        );
    }
}

#[test]
fn every_state_at_every_size() {
    for (cols, rows) in SIZES {
        let (mut a, _) = mixed((cols, rows));
        let (lines, _) = drawn(&a, (cols, rows));
        insta::assert_snapshot!(format!("attention_board_{cols}x{rows}"), lines.join("\n"));
        open(&mut a, 2);
        let (lines, _) = drawn(&a, (cols, rows));
        insta::assert_snapshot!(format!("attention_keys_{cols}x{rows}"), lines.join("\n"));
        prefixed(&mut a, "z");
        let (lines, _) = drawn(&a, (cols, rows));
        insta::assert_snapshot!(format!("attention_whole_{cols}x{rows}"), lines.join("\n"));
    }
}

#[test]
fn no_size_panics_with_every_state() {
    let (mut a, _) = mixed(BIG);
    for cols in [1, 2, 12, 24, 28, 49, 101, 130, 200] {
        for rows in [1, 2, 3, 5, 12, 24] {
            a.update(AppEvent::Resize { cols, rows });
            for _ in 0..2 {
                wait(500);
                a.update(AppEvent::AnimTick);
                screen(&a, (cols, rows));
            }
            tap_char(&mut a, 'p');
            screen(&a, (cols, rows));
            prefixed(&mut a, "p");
            prefixed(&mut a, "h");
        }
    }
}

// ---- the blinking ------------------------------------------------------------

use crate::ui::theme::LazaroboxTheme;
use ratatui::{Terminal, backend::TestBackend, buffer::Buffer, style::Modifier};

pub(super) fn painted(a: &App, (cols, rows): (u16, u16)) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    let theme = LazaroboxTheme::default();
    terminal.draw(|f| crate::ui::render(f, a, &theme)).unwrap();
    terminal.backend().buffer().clone()
}

/// A tenth of a second, as the runtime gives it: only while it is asked for.
/// Whether the screen is drawn again for it.
fn tick(a: &mut App) -> bool {
    wait(100);
    let armed = a.animating();
    if armed {
        a.update(AppEvent::AnimTick);
    }
    a.take_dirty()
}

/// The cells that change in a cycle while nobody does anything.
fn changes(a: &mut App, size: (u16, u16)) -> Vec<(u16, u16)> {
    let first = painted(a, size);
    let mut found = Vec::new();
    for _ in 0..9 {
        tick(a);
        let now = painted(a, size);
        for y in 0..size.1 {
            for x in 0..size.0 {
                if now[(x, y)] != first[(x, y)] && !found.contains(&(x, y)) {
                    found.push((x, y));
                }
            }
        }
    }
    found
}

/// The agent of `pane` waits and nobody works.
fn one_waits(size: (u16, u16), at: usize) -> (App, Vec<PaneId>) {
    let (mut a, panes) = team(size);
    ask_drive(&mut a, panes[at]);
    a.update(AppEvent::AnimTick);
    wait(60_000);
    a.take_dirty();
    (a, panes)
}

#[test]
fn only_the_border_and_the_mark_of_the_agent_that_waits_blink() {
    for size in SIZES {
        let (mut a, panes) = one_waits(size, 1);
        let before = painted(&a, size);
        let cells = changes(&mut a, size);
        let symbols = |at: &(u16, u16)| before[*at].symbol().to_owned();
        let border = "┏━┓┃┗┛";
        let (edge, rest): (Vec<_>, Vec<_>) =
            (cells.into_iter()).partition(|at| border.contains(&symbols(at)));
        assert!(edge.len() > 50, "{size:?}: {}", edge.len());
        // The time of a wait is text that changes by itself.
        let time = |at: &&(u16, u16)| symbols(at).chars().all(|c| c.is_ascii_digit());
        let rest: Vec<String> = rest.iter().filter(|at| !time(at)).map(symbols).collect();
        assert_eq!(rest, ["!"], "{size:?}");
        // It goes on until it is answered.
        let asks = chat_mut(&mut a, panes[1]).approvals_mut();
        let id = asks.pending().unwrap().id();
        asks.withdraw(id);
        for _ in 0..3 {
            tick(&mut a);
        }
        assert!(!a.animating());
    }
}

#[test]
fn a_cycle_takes_a_second_and_draws_twice() {
    let (mut a, _) = one_waits(BIG, 0);
    assert!(a.animating());
    let drawn: Vec<bool> = (0..40).map(|_| tick(&mut a)).collect();
    let at: Vec<usize> = (0..40).filter(|n| drawn[*n]).collect();
    assert_eq!(at.len(), 8, "{at:?}");
    assert!(at.windows(2).all(|w| w[1] - w[0] == 5), "{at:?}");
}

#[test]
fn a_cycle_starts_lit_whenever_the_first_agent_begins_to_blink() {
    let (mut a, panes) = team(BIG);
    for gap in [0, 300, 700, 1100] {
        for _ in 0..3 {
            tick(&mut a);
        }
        assert!(!a.animating());
        wait(gap);
        ask_drive(&mut a, panes[0]);
        a.update(AppEvent::Resize {
            cols: BIG.0,
            rows: BIG.1,
        });
        a.take_dirty();
        let lit: Vec<bool> = (0..5)
            .map(|_| {
                tick(&mut a);
                tile(&a, panes[0]).lit
            })
            .collect();
        assert_eq!(lit, [true; 5], "{gap}");
        withdraw(&mut a, panes[0]);
        // The clock goes on until what is lit on screen is dark again.
        assert!(a.animating(), "{gap}");
        assert!(tick(&mut a), "{gap}: drawn once more");
        assert!(!a.animating(), "{gap}");
    }
}

#[test]
fn an_agent_that_finished_or_failed_blinks_for_a_moment_and_stays_marked() {
    for fail in [false, true] {
        let (mut a, panes) = team(BIG);
        let turn = work(&mut a, 2);
        match fail {
            true => fails(&mut a, panes[1], turn),
            false => drop(ends(&mut a, panes[1], turn)),
        }
        let still = painted(&a, BIG);
        a.take_dirty();
        let drawn = (0..60).filter(|_| tick(&mut a)).count();
        assert!((5..=7).contains(&drawn), "{drawn}");
        assert!(!a.animating(), "no more ticks");
        let end = painted(&a, BIG);
        let at = (0..BIG.1).find(|y| end[(0, *y)].symbol() == "#" && end[(1, *y)].symbol() == "2");
        let at = (3, at.expect("the row of #2"));
        assert_eq!(end[at].symbol(), ["●", "✗"][usize::from(fail)]);
        assert_eq!(end[at], still[at], "it ends as it was");
    }
}

#[test]
fn opening_an_agent_that_finished_ends_its_blinking() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 2);
    ends(&mut a, panes[1], turn);
    assert!(a.animating());
    open(&mut a, 2);
    for _ in 0..2 {
        tick(&mut a);
    }
    assert!(!a.animating());
}

#[test]
fn nothing_blinks_with_nobody_waiting_out_of_sight_or_turned_off() {
    let (a, _) = team(BIG);
    assert!(!a.animating(), "nobody needs the user");
    // The chat in the whole body, or alone on a narrow screen.
    for size in SIZES {
        let (mut a, _) = one_waits(size, 1);
        open(&mut a, 1);
        prefixed(&mut a, "z");
        tick(&mut a);
        assert!(!a.animating(), "{size:?}");
    }
    let (mut a, _) = one_waits(BIG, 1);
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    tick(&mut a);
    assert!(!a.animating(), "the board is closed");
    let (mut a, _) = one_waits(BIG, 1);
    a.config.blink = false;
    tick(&mut a);
    a.take_dirty();
    assert!(!a.animating());
    assert!((0..20).all(|_| !tick(&mut a)));
    let text = joined(&a, BIG.0, BIG.1);
    assert!(text.contains("┏ #2") && text.contains("#2 ! "), "{text}");
}

#[test]
fn the_arrow_that_counts_an_agent_out_of_view_blinks() {
    let size = (80, 24);
    let (mut a, _) = one_waits(size, 5);
    select(&mut a, 1);
    a.take_dirty();
    let before = painted(&a, size);
    let cells = changes(&mut a, size);
    let cells = cells.iter().map(|at| before[*at].symbol());
    let cells: Vec<_> = cells.filter(|s| s.parse::<u8>().is_err()).collect();
    assert_eq!(cells, ["!", "↓"]);
}

#[test]
fn the_mark_of_the_selected_task_blinks_too() {
    let (mut a, _) = one_waits(BIG, 0);
    let mark = |a: &App| painted(a, BIG)[(3, 2)].clone();
    let lit: Vec<bool> = (0..10)
        .map(|_| {
            tick(&mut a);
            let cell = mark(&a);
            assert_eq!(cell.symbol(), "!");
            !cell.modifier.contains(Modifier::REVERSED)
        })
        .collect();
    assert_eq!(lit.iter().filter(|l| **l).count(), 5, "{lit:?}");
}

#[test]
fn a_terminal_agent_that_fails_blinks_for_a_moment() {
    use crate::{
        app::Link,
        core::tasks::launch::{End, Term},
    };
    let (mut a, panes) = team(BIG);
    let term = Term {
        pane: panes[0],
        program: "claude",
        since: a.now(),
        status: None,
        stopped: false,
        end: Some((End::Failed, a.now())),
        tail: Vec::new(),
    };
    let links = a.task_links.values_mut().next().unwrap();
    links.push(Link::Term(term));
    assert!(a.animating());
    wait(3000);
    assert!(!a.animating());
}
