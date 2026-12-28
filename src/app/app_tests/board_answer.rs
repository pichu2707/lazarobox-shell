//! Answering in the card: with the keys on the list, no `Tab` and no chat open
//! on that agent, `y`, `n` and `i` act on the card of the selected task, and
//! only on the question that is whole on it.

use super::auto_run::RunEvent;
use super::board_agent::{joined, launch, open, select, tree_of};
use super::board_attention::{ends, team, tile, wait, work};
use super::board_chat::{asks, board_on, chat_mut, composer, prefixed, resizes, typed};
use super::chat_live::repeat;
use super::run_pane::chat;
use super::tasks::{close_board, selected};
use super::tile_input::{notice, prompt, tap, tap_char, writes};
use super::tiles::{screen, term_app};
use super::tool_approval::read;
use super::*;
use crate::core::{
    ai::{
        agents::AgentKey,
        chat::{
            approval::{ASK_ARM_DELAY, ApprovalAsk, Origin, Reply},
            engine::{CallId, Decision, Finish, StreamEvent, ToolStatus},
        },
        memory::local::port::{LocalReply, TasksReply},
    },
    tasks::{TaskId, tiles::Chip},
};

const BIG: (u16, u16) = (194, 35);
const JUST_OPENED: &str = "Prompt just opened: answer again in a moment";
const IN_CHAT: &str = "Answer it in its chat: Enter goes there";
const KEYS: &str = "y run · n deny · i type · Enter chat";

fn run(command: &str) -> ApprovalAsk {
    ApprovalAsk::Run {
        command: command.to_owned(),
    }
}

/// The shell in the tab of the agent of task `id`, at its prompt.
fn shell_of(a: &mut App, id: u32) -> PaneId {
    let shell = a.task_shells[&(PathBuf::from(tree_of(id)), TaskId(id))];
    let pty = a.panes.get_mut(&shell).and_then(PaneState::pty_mut);
    pty.unwrap().proc_cwd = Some(tree_of(id).into());
    shell
}

/// The turn `turn` of `pane` asks for `ask` as its call `call`.
fn announce(a: &mut App, pane: PaneId, (turn, call): (u64, u64), ask: ApprovalAsk) {
    let call = StreamEvent::ToolCall {
        id: CallId(call),
        name: "tool".into(),
        summary: "args".into(),
        approval: Some(Box::new(ask)),
        restored: Vec::new(),
        server: None,
    };
    a.update(AppEvent::Chat(pane, turn, call));
    assert!(asks(a, pane));
}

/// Six agents with no chat open and the keys on the list: those of `asks` wait
/// for an answer. #6 is selected, and nothing was drawn.
fn cards(size: (u16, u16), asks: &[(u32, ApprovalAsk)]) -> (App, Vec<PaneId>, Vec<u64>) {
    let (mut a, panes) = team(BIG);
    a.cwd_readable = true;
    let mut turns = vec![0; 7];
    for (id, _) in asks {
        turns[*id as usize] = work(&mut a, *id);
        shell_of(&mut a, *id);
    }
    let store = a.board().unwrap().store().unwrap().clone();
    close_board(&mut a);
    assert!(a.board().is_none());
    let mut a = board_on(a, store);
    select(&mut a, 6);
    for (id, ask) in asks {
        let pane = panes[*id as usize - 1];
        if matches!(ask, ApprovalAsk::Run { .. } | ApprovalAsk::Read { .. }) {
            announce(&mut a, pane, (turns[*id as usize], 1), ask.clone());
        } else {
            let asks = chat_mut(&mut a, pane).approvals_mut();
            asks.request(ask.clone(), Origin::Block).unwrap();
        }
    }
    a.update(AppEvent::Resize {
        cols: size.0,
        rows: size.1,
    });
    wait(1_000);
    assert!(a.drawn_chat().is_none() && a.input() == InputMode::Tasks);
    (a, panes, turns)
}

/// #1 and #2 ask to run a command each.
fn two_ask() -> (App, Vec<PaneId>, Vec<u64>) {
    let asks = [(1, run("git status")), (2, run("ls -la"))];
    cards(BIG, &asks)
}

/// Selects task `id` and lets its card be on the screen past the delay.
fn look(a: &mut App, id: u32, size: (u16, u16)) {
    select(a, id);
    screen(a, size);
    wait(1_000);
}

fn runs(effects: &[Effect]) -> Vec<(PaneId, PaneId)> {
    let runs = effects.iter().filter_map(|e| match e {
        Effect::AutoRun { chat, target, .. } => Some((*chat, *target)),
        _ => None,
    });
    runs.collect()
}

/// Nobody was answered: nothing left the app and every question is there.
#[track_caller]
fn nobody(a: &App, effects: &[Effect], panes: &[PaneId], said: &str) {
    assert_eq!(effects, [], "{said}");
    assert!(panes.iter().all(|p| asks(a, *p)), "{said}");
    assert!(!notice(a).is_empty(), "{said}: never silent");
}

// ---- answering -----------------------------------------------------------------

#[test]
fn y_runs_the_command_in_the_shell_of_its_own_chat_in_a_hidden_tab() {
    for id in [1, 2] {
        let (mut a, panes, _) = two_ask();
        let shell = shell_of(&mut a, id);
        let tab = a.active;
        look(&mut a, id, BIG);
        assert!(!a.tab().tree.leaves().contains(&shell), "a hidden tab");
        let effects = tap_char(&mut a, 'y');
        let own = panes[id as usize - 1];
        assert_eq!(runs(&effects), [(own, shell)], "{}", notice(&a));
        assert_eq!((writes(&effects), resizes(&effects)), (0, 0));
        assert!(!asks(&a, own) && asks(&a, panes[2 - id as usize]));
        let at = a.tabs.iter().position(|t| t.tree.leaves().contains(&shell));
        let place = format!("pane {}, in tab {}", shell.number(), at.unwrap() + 1);
        assert_eq!(
            notice(&a),
            format!("tasks: #{id}: sending its command to {place}")
        );
        // It is said to run only once it was written.
        a.update(AppEvent::Run(shell, probe()));
        let said = format!("tasks: #{id}'s command runs in {place}");
        assert_eq!(notice(&a), said);
        a.update(AppEvent::Run(shell, probe()));
        assert_eq!(notice(&a), said, "once");
        assert_eq!((a.active, a.input()), (tab, InputMode::Tasks));
    }
}

#[test]
fn n_denies_only_the_selected_agent() {
    let (mut a, panes, turns) = two_ask();
    look(&mut a, 2, BIG);
    let effects = tap_char(&mut a, 'n');
    let denied = Effect::ToolDecision {
        pane: panes[1],
        worker: None,
        turn: turns[2],
        call: CallId(1),
        decision: Decision::Denied("the user declined"),
    };
    assert_eq!(effects, [denied]);
    assert!(asks(&a, panes[0]) && !asks(&a, panes[1]));
    assert_eq!(notice(&a), "tasks: #2: denied");
}

#[test]
fn a_question_that_is_no_command_is_approved_too() {
    let (mut a, panes, _) = cards(BIG, &[(1, read("notes/plan.txt"))]);
    look(&mut a, 1, BIG);
    let text = joined(&a, BIG.0, BIG.1);
    assert!(
        text.contains("y read · n deny · i type · Enter chat"),
        "{text}"
    );
    let effects = tap_char(&mut a, 'y');
    assert!(matches!(effects[..], [Effect::ToolDecision { pane, .. }] if pane == panes[0]));
    assert_eq!(notice(&a), "tasks: #1: approved");
}

/// `y` may run a command that only the shell can tell it did not: the board
/// says where it waits, with no chat open.
#[test]
fn a_command_typed_and_not_run_says_where_it_waits() {
    let (mut a, _, _) = cards(BIG, &[]);
    let shell = shell_of(&mut a, 1);
    let one = a.task_links[&task_key(1)][0].pane();
    a.say_needs_you(one, shell);
    let said = format!(
        "tasks: pane {} needs you for #1; it is in tab 2",
        shell.number()
    );
    assert_eq!(notice(&a), said);
}

fn probe() -> RunEvent {
    RunEvent::Probe {
        foreground: Some(false),
        cwd: None,
        echo_off: None,
    }
}

/// The runtime wrote nothing: a program has the hidden shell. The chat would
/// type the command there, and nobody would see where it went.
#[test]
fn a_busy_hidden_shell_gets_nothing_and_the_question_stays() {
    for reason in [
        "the pane is running a program",
        "the pane's directory changed before the command could run",
    ] {
        let (mut a, panes, _) = two_ask();
        let shell = shell_of(&mut a, 1);
        look(&mut a, 1, BIG);
        assert_eq!(runs(&tap_char(&mut a, 'y')), [(panes[0], shell)]);
        let call = CallId(1);
        let effects = a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
        assert_eq!(effects, [], "nothing is typed");
        assert!(asks(&a, panes[0]), "the question is back");
        let said = format!("tasks: #1's command did not run: {reason}; Enter opens its chat");
        assert_eq!(notice(&a), said);
        a.update(AppEvent::Run(shell, probe()));
        assert_eq!(notice(&a), said, "no success is said");
        // Its card does not answer it again: the reason is read in the chat.
        look(&mut a, 1, BIG);
        assert_eq!(tap_char(&mut a, 'y'), []);
        assert_eq!(notice(&a), IN_CHAT);
    }
    // A pane that closed has nothing to ask about, and it is said too.
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    look(&mut a, 1, BIG);
    tap_char(&mut a, 'y');
    let (call, reason) = (CallId(1), PANE_GONE);
    let effects = a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
    assert_eq!(writes(&effects), 0);
    assert!(!asks(&a, panes[0]));
    assert!(
        notice(&a).contains("did not run: the pane is gone"),
        "{}",
        notice(&a)
    );
}

/// What `y` would only type, unseen, is not offered on the card.
#[test]
fn a_command_that_would_only_be_typed_is_answered_in_the_chat() {
    type Set = fn(&mut App, PaneId, PaneId);
    let cases: [(&str, Set); 3] = [
        ("opened by the user", |a, chat, _| {
            a.close_approval(chat, Reply::Decline);
            let asks = chat_mut(a, chat).approvals_mut();
            asks.request(run("ls"), Origin::Block).unwrap();
        }),
        ("a half-typed line", |a, _, shell| {
            let pty = a.panes.get_mut(&shell).and_then(PaneState::pty_mut);
            pty.unwrap().user_dirty = true;
        }),
        ("a full-screen program", |a, _, shell| {
            let output = PtyEvent::Output(b"\x1b[?1049h".to_vec());
            a.update(AppEvent::Pty(shell, output));
        }),
    ];
    for (what, set) in cases {
        for before in [true, false] {
            let (mut a, panes, _) = two_ask();
            let shell = shell_of(&mut a, 1);
            if before {
                set(&mut a, panes[0], shell);
                chat_mut(&mut a, panes[0]).set_run_target(Some(shell));
            }
            look(&mut a, 1, BIG);
            if before {
                let text = joined(&a, BIG.0, BIG.1);
                assert!(text.contains("answer in the chat"), "{what}: {text}");
                assert!(!text.contains("n deny"), "{what}: {text}");
            } else {
                set(&mut a, panes[0], shell);
                chat_mut(&mut a, panes[0]).set_run_target(Some(shell));
            }
            let effects = tap_char(&mut a, 'y');
            nobody(&a, &effects, &panes[..2], what);
        }
    }
}

#[test]
fn the_size_of_the_hidden_chat_does_not_stop_the_card() {
    let (mut a, panes, _) = two_ask();
    a.panes.get_mut(&panes[0]).unwrap().size = PaneSize { cols: 12, rows: 2 };
    let keys = std::mem::replace(&mut a.input, InputMode::Terminal);
    assert!(!a.prompt_fits(panes[0]));
    a.input = keys;
    look(&mut a, 1, BIG);
    let effects = tap_char(&mut a, 'y');
    assert_eq!(runs(&effects).len(), 1, "{}", notice(&a));
}

// ---- what is typed after `n` ----------------------------------------------------

/// Types `text` with `gap` ms between keys and a frame after each one, as a
/// person does: `tap` lets half a second pass and hides fast typing.
fn type_fast(a: &mut App, text: &str, gap: u64) -> Vec<Effect> {
    let mut all = Vec::new();
    for c in text.chars() {
        wait(gap);
        let code = match c {
            '\n' => KeyCode::Enter,
            c => KeyCode::Char(c),
        };
        let shift = match c.is_uppercase() {
            true => KeyModifiers::SHIFT,
            false => KeyModifiers::NONE,
        };
        all.extend(a.update(AppEvent::Key(KeyEvent::new(code, shift))));
        screen(a, BIG);
    }
    all
}

fn at_rest(a: &App, id: u32, what: &str) {
    assert_eq!(prompt(a), None, "{what}");
    assert_eq!(selected(a), Some(TaskId(id)), "{what}");
    assert_eq!(a.input(), InputMode::Tasks, "{what}");
    assert!(a.board().is_some_and(|b| !b.tiles_focused()), "{what}");
    assert!(
        notice(a).contains("+ creates a task"),
        "{what}: {}",
        notice(a)
    );
}

#[test]
fn a_title_typed_after_n_is_no_command_of_the_board() {
    for gap in [120, 200, 400, 700] {
        // The `y` of the title comes past the delay of the question.
        let (mut a, panes, _) = two_ask();
        select(&mut a, 1);
        screen(&a, BIG);
        wait(100);
        // `n` itself comes too early to deny, whatever the speed of the rest.
        type_fast(&mut a, "n", 100);
        let effects = type_fast(&mut a, "Style", gap);
        nobody(&a, &effects, &panes[..2], "nStyle");
        at_rest(&a, 1, "nStyle");

        // `d` and `y` delete, `x` and `y` stop, `a` and Enter launch.
        for title in [
            "nStudy",
            "nFix y\n",
            "nmake a\n\n",
            "n2FA days\n",
            "nC 2 d y\n",
        ] {
            let (mut a, panes, _) = two_ask();
            a.task_links.remove(&task_key(2));
            select(&mut a, 2);
            screen(&a, BIG);
            let effects = type_fast(&mut a, title, gap);
            assert_eq!(effects, [], "{title} {gap}");
            at_rest(&a, 2, title);
            assert_eq!(a.board().unwrap().tasks().len(), 6);
            assert!(asks(&a, panes[0]));
        }

        // `i` opens the line of an idle agent and Enter sends the rest.
        let (mut a, panes, _) = two_ask();
        look(&mut a, 5, BIG);
        assert_eq!(type_fast(&mut a, "nFix login\n", gap), []);
        at_rest(&a, 5, "nFix login");
        assert!(panes.iter().all(|p| composer(&a, *p).is_empty()));

        // The same after one that did deny.
        let (mut a, panes, _) = two_ask();
        look(&mut a, 1, BIG);
        let effects = type_fast(&mut a, "nFix daily login\n", gap);
        assert!(
            matches!(effects[..], [Effect::ToolDecision { pane, .. }] if pane == panes[0]),
            "{effects:?}"
        );
        at_rest(&a, 1, "after a denial");
        assert!(asks(&a, panes[1]));
    }
}

#[test]
fn after_n_the_tiles_and_a_question_are_no_different() {
    // With the tiles in focus.
    let (mut a, _, _) = two_ask();
    look(&mut a, 5, BIG);
    tap(&mut a, KeyCode::Tab);
    assert_eq!(type_fast(&mut a, "nFix login\n", 200), []);
    assert_eq!(prompt(&a), None);
    assert!(a.board().unwrap().tiles_focused());
    // `n` says no to a question, and the title goes on.
    let (mut a, _, _) = two_ask();
    a.task_links.remove(&task_key(1));
    a.gone_trees.insert(tree_of(1).to_owned());
    select(&mut a, 1);
    tap_char(&mut a, 'd');
    assert!(prompt(&a).is_some());
    assert_eq!(type_fast(&mut a, "nStudy\n", 200), []);
    at_rest(&a, 1, "after a question");
    // One that `n` does not close keeps its digits and its `Enter` too.
    for c in ['m', 'a'] {
        wait(1_000);
        tap_char(&mut a, c);
        let asked = prompt(&a);
        assert!(asked.is_some());
        assert_eq!(type_fast(&mut a, "n2 d\n", 200), []);
        assert_eq!(prompt(&a), asked);
        wait(1_000);
        tap(&mut a, KeyCode::Esc);
    }
}

/// Who denies one and goes on does not wait: these keys begin no title.
#[test]
fn after_n_the_keys_that_go_on_act_at_once() {
    let fast = |a: &mut App, code: KeyCode| {
        wait(150);
        a.update(AppEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)))
    };
    let denied = || {
        let (mut a, _, _) = two_ask();
        look(&mut a, 1, BIG);
        assert_eq!(type_fast(&mut a, "n", 1).len(), 1);
        a
    };
    let mut a = denied();
    fast(&mut a, KeyCode::Char('2'));
    assert_eq!(selected(&a), Some(TaskId(2)));
    fast(&mut a, KeyCode::Enter);
    wait(1_000);
    let mut a = denied();
    fast(&mut a, KeyCode::Down);
    assert_eq!(selected(&a), Some(TaskId(2)));
    // It ended the pause: the next letter is a key again.
    fast(&mut a, KeyCode::Char('m'));
    assert!(prompt(&a).is_some());
    let mut a = denied();
    fast(&mut a, KeyCode::Enter);
    assert_eq!(a.input(), InputMode::Terminal, "its chat is open");
    let mut a = denied();
    fast(&mut a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused());
    let mut a = denied();
    fast(&mut a, KeyCode::Char('+'));
    assert_eq!(type_fast(&mut a, "Fix login", 120), []);
    assert_eq!(prompt(&a).as_deref(), Some("new task: Fix login"));
    let mut a = denied();
    fast(&mut a, KeyCode::Esc);
    assert_eq!(notice(&a), "Esc again closes the board");
    let mut a = denied();
    wait(150);
    a.update(ctrl_space());
    fast(&mut a, KeyCode::Char('m'));
    assert!(prompt(&a).is_some());
    // Shift on its own ends nothing.
    let mut a = denied();
    let shift = crossterm::event::ModifierKeyCode::LeftShift;
    fast(&mut a, KeyCode::Modifier(shift));
    fast(&mut a, KeyCode::Char('m'));
    assert_eq!(prompt(&a), None);
    let mut a = denied();
    fast(&mut a, KeyCode::Modifier(shift));
    fast(&mut a, KeyCode::Char('2'));
    assert_eq!(selected(&a), Some(TaskId(2)), "nor is it a letter");
    // After a pause every key is of the board.
    let mut a = denied();
    wait(800);
    a.update(key('m'));
    assert!(prompt(&a).is_some());
}

/// `d` then `y` deleted and `s` then `y` made a worktree: when the first one
/// asks nothing, the `y` that follows it is not for the card.
#[test]
fn the_y_meant_for_a_question_that_did_not_open_answers_nobody() {
    for keys in ["dy", "xy", "cy", "sy", "Ry", "vy", "hy"] {
        for gap in [120, 400] {
            let (mut a, panes, _) = two_ask();
            look(&mut a, 1, BIG);
            type_fast(&mut a, keys, gap);
            assert!(asks(&a, panes[0]), "{keys} {gap}: {}", notice(&a));
        }
    }
}

/// A tools row that changes under the question is not a new question.
#[test]
fn the_tools_of_the_agent_do_not_start_the_delay_again() {
    let (mut a, panes, turns) = two_ask();
    select(&mut a, 1);
    let mut drawn = Vec::new();
    for id in [10, 11, 12, 13] {
        let free = StreamEvent::ToolCall {
            id: CallId(id),
            name: "read_file".into(),
            summary: "README.md".into(),
            approval: None,
            restored: Vec::new(),
            server: None,
        };
        a.update(AppEvent::Chat(panes[0], turns[1], free));
        drawn.push(screen(&a, BIG).concat());
        wait(250);
        let over = StreamEvent::ToolResult {
            id: CallId(id),
            status: ToolStatus::Ok,
            summary: String::new(),
            work: ToolStatus::Ok.into(),
        };
        a.update(AppEvent::Chat(panes[0], turns[1], over));
    }
    assert!(drawn[3].contains("⚙ ▸ read_file ×3"), "{}", drawn[3]);
    assert!(drawn.iter().all(|rows| rows.contains("git status")));
    assert!(
        !drawn.concat().contains("using"),
        "only the question counts"
    );
    let effects = tap_char(&mut a, 'y');
    assert_eq!(runs(&effects).len(), 1, "{}", notice(&a));
}

// ---- when nothing is answered --------------------------------------------------

#[test]
fn the_delay_counts_from_the_frame_that_shows_the_selected_card() {
    let late = u64::try_from(ASK_ARM_DELAY.as_millis()).unwrap();
    for c in ['y', 'n'] {
        let (mut a, panes, _) = two_ask();
        // It waits for long, and its tile was drawn, but it was not selected.
        screen(&a, BIG);
        wait(5_000);
        select(&mut a, 1);
        let effects = tap_char(&mut a, c);
        nobody(&a, &effects, &panes[..2], "no frame since");
        // Past the pause after `n`, whose next letters are no command.
        wait(late);
        screen(&a, BIG);
        wait(late - 600);
        let effects = tap_char(&mut a, c);
        nobody(&a, &effects, &panes[..2], "too soon");
        assert_eq!(notice(&a), JUST_OPENED);
        // Other frames do not start it again.
        screen(&a, BIG);
        wait(400);
        tap_char(&mut a, c);
        assert!(!asks(&a, panes[0]), "{c}: {}", notice(&a));
    }
}

#[test]
fn a_question_that_changed_since_the_frame_is_not_answered() {
    let (mut a, panes, turns) = two_ask();
    look(&mut a, 1, BIG);
    // The same command asked again is another question.
    a.close_approval(panes[0], Reply::Decline);
    announce(&mut a, panes[0], (turns[1], 2), run("git status"));
    wait(1_000);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "another question");
    assert!(notice(&a).contains("changed"), "{}", notice(&a));
    screen(&a, BIG);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "drawn just now");
    // Its shell went to another folder: the place is part of the question.
    wait(1_000);
    let shell = shell_of(&mut a, 1);
    a.update(AppEvent::Pty(
        shell,
        PtyEvent::Output(b"\x1b]7;file:///elsewhere\x07".to_vec()),
    ));
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "another folder");
}

#[test]
fn whatever_moves_a_card_starts_its_delay_again() {
    type Move = fn(&mut App, &[PaneId]);
    let moves: [(&str, Move); 8] = [
        ("the list and back", |a, _| {
            tap_char(a, 'j');
            tap_char(a, 'k');
        }),
        ("a digit", |a, _| {
            tap_char(a, '2');
            tap_char(a, '1');
            tap_char(a, '1');
        }),
        ("a resize", |a, _| {
            for rows in [34, 35] {
                a.update(AppEvent::Resize { cols: 194, rows });
            }
        }),
        ("an agent that goes", |a, panes| {
            a.remove_pane(panes[5]);
            a.update(AppEvent::AnimTick);
        }),
        ("a new agent", |a, _| {
            let links = a.task_links[&task_key(6)].clone();
            a.task_links.insert(task_key(5), links);
            launch(a, 6);
            select(a, 1);
        }),
        ("a question of the board", |a, _| {
            tap_char(a, 'm');
            tap(a, KeyCode::Esc);
        }),
        ("the menu", |a, _| {
            prefixed(a, "m");
            screen(a, BIG);
            tap(a, KeyCode::Esc);
        }),
        ("p and back", |a, _| {
            tap_char(a, 'p');
            prefixed(a, "h");
        }),
    ];
    for (what, act) in moves {
        for (drawn, c) in [(false, 'y'), (true, 'y'), (false, 'n'), (true, 'n')] {
            let (mut a, panes, _) = two_ask();
            look(&mut a, 1, BIG);
            act(&mut a, &panes);
            assert_eq!(selected(&a), Some(TaskId(1)), "{what}");
            if drawn {
                screen(&a, BIG);
            }
            let effects = tap_char(&mut a, c);
            nobody(&a, &effects, &panes[..2], what);
            // `p` leaves the chat of #1 open: it is answered there.
            if drawn && what != "p and back" {
                assert_eq!(notice(&a), JUST_OPENED, "{what}");
            }
        }
    }
}

#[test]
fn a_card_scrolled_out_of_view_is_not_answered() {
    let size = (80, 24);
    let (mut a, panes, _) = cards(size, &[(1, run("ls")), (2, run("pwd"))]);
    look(&mut a, 1, size);
    tap(&mut a, KeyCode::PageDown);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "scrolled");
    screen(&a, size);
    wait(1_000);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "out of view");
    let said = "tasks: that card is out of view; PageUp and PageDown move the cards";
    assert_eq!(notice(&a), said);
    tap(&mut a, KeyCode::PageUp);
    look(&mut a, 1, size);
    tap_char(&mut a, 'y');
    assert!(!asks(&a, panes[0]), "{}", notice(&a));
}

#[test]
fn an_agent_that_starts_to_wait_does_not_take_the_card() {
    let (mut a, panes, _) = two_ask();
    // #6 has two agents: the last one is on the card when the other asks.
    let first = panes[5];
    let last = launch(&mut a, 6);
    let turn = work(&mut a, 6);
    let store = a.board().unwrap().store().unwrap().clone();
    close_board(&mut a);
    let mut a = board_on(a, store);
    look(&mut a, 6, BIG);
    assert_eq!(a.board_target(), Some(AgentKey::Chat(last)));
    let _ = turn;
    super::board_chat::ask_drive(&mut a, first);
    a.update(AppEvent::AnimTick);
    screen(&a, BIG);
    wait(1_000);
    assert_eq!(a.board_target(), Some(AgentKey::Chat(last)));
    let effects = tap_char(&mut a, 'n');
    nobody(&a, &effects, &[first], "the other one");
    wait(1_000);
    // `Enter` opens the one that is marked; the selection moves to change it.
    tap_char(&mut a, 'k');
    tap_char(&mut a, 'j');
    assert_eq!(a.board_target(), Some(AgentKey::Chat(first)));
    select(&mut a, 1);
}

#[test]
fn n_pressed_as_an_agent_begins_to_wait_denies_nobody() {
    let (mut a, panes, _) = cards(BIG, &[(2, run("ls"))]);
    let turn = work(&mut a, 1);
    open(&mut a, 4);
    prefixed(&mut a, "h");
    look(&mut a, 1, BIG);
    announce(&mut a, panes[0], (turn, 1), run("git status"));
    for frame in [false, true] {
        if frame {
            screen(&a, BIG);
        }
        let effects = tap_char(&mut a, 'n');
        nobody(&a, &effects, &panes[..2], "just began");
        assert_eq!(prompt(&a), None, "and creates nothing");
    }
}

#[test]
fn a_held_key_answers_nobody() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 1, BIG);
    for c in ['y', 'n'] {
        assert_eq!(a.update(repeat(KeyCode::Char(c), KeyModifiers::NONE)), []);
        assert!(asks(&a, panes[0]), "{c}");
    }
    // The hold of the key that answered #1 does not reach #2.
    tap_char(&mut a, 'y');
    tap_char(&mut a, 'j');
    screen(&a, BIG);
    assert_eq!(a.update(repeat(KeyCode::Char('y'), KeyModifiers::NONE)), []);
    assert!(asks(&a, panes[1]));
}

#[test]
fn what_needs_the_chat_is_not_answered_in_the_card() {
    let long = format!("cargo test {}", "--exclude a-crate ".repeat(20));
    let exec = ApprovalAsk::Exec {
        program: "cargo".into(),
        args: vec!["test".into()],
        cwd: ".".into(),
        script: None,
        timeout_secs: 120,
        cloud: false,
        earlier: None,
        unprotected: None,
        worker: None,
    };
    let mut scripted = exec.clone();
    if let ApprovalAsk::Exec { script, .. } = &mut scripted {
        *script = Some(format!("test: {}", "x".repeat(1500)));
    }
    let folder = ApprovalAsk::DriveGrant {
        folder: "/mnt/c/x".into(),
    };
    let panes_text = ApprovalAsk::Panes {
        text: "pane 1: sh".into(),
    };
    let lines = run("cd a\nrm b");
    let resume = ApprovalAsk::ResumeRun;
    for ask in [
        run(long.trim()),
        exec,
        scripted,
        folder,
        panes_text,
        lines,
        resume,
    ] {
        let (mut a, panes, _) = cards(BIG, &[(1, ask.clone())]);
        look(&mut a, 1, BIG);
        let text = joined(&a, BIG.0, BIG.1);
        assert!(text.contains("answer in the chat"), "{ask:?} {text}");
        assert!(!text.contains("n deny"), "{ask:?} {text}");
        for c in ['y', 'n'] {
            let effects = tap_char(&mut a, c);
            nobody(&a, &effects, &panes[..1], &format!("{ask:?}"));
            assert_eq!(notice(&a), IN_CHAT, "{ask:?}");
        }
        // The chat does answer.
        tap(&mut a, KeyCode::Enter);
        wait(1_000);
        tap_char(&mut a, 'n');
        assert!(!asks(&a, panes[0]), "{ask:?}: {}", notice(&a));
    }
}

/// A command whose shell is gone, or is not one of the tab of its chat.
#[test]
fn a_command_with_no_shell_of_its_own_is_not_run() {
    let (mut a, panes, _) = two_ask();
    let other = shell_of(&mut a, 2);
    chat_mut(&mut a, panes[0]).set_run_target(Some(other));
    look(&mut a, 1, BIG);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "the shell of another chat");
    let own = shell_of(&mut a, 1);
    chat_mut(&mut a, panes[0]).set_run_target(Some(own));
    look(&mut a, 1, BIG);
    a.update(AppEvent::Pty(own, PtyEvent::Exited));
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..2], "it ended");
}

#[test]
fn the_agent_of_the_open_chat_is_answered_there() {
    let (mut a, panes, _) = two_ask();
    open(&mut a, 1);
    prefixed(&mut a, "h");
    look(&mut a, 1, BIG);
    for c in ['y', 'n', 'i'] {
        let effects = tap_char(&mut a, c);
        nobody(&a, &effects, &panes[..2], "open");
        assert_eq!(notice(&a), "tasks: that chat is open; Enter goes to it");
        assert_eq!(prompt(&a), None, "{c}");
        wait(1_000);
    }
    // The card of another task answers with that chat open.
    look(&mut a, 2, BIG);
    tap_char(&mut a, 'y');
    assert!(asks(&a, panes[0]) && !asks(&a, panes[1]));
}

#[test]
fn the_agents_panel_still_sends_a_hidden_command_to_its_chat() {
    let (mut a, panes, _) = cards(BIG, &[(1, run("git status"))]);
    close_board(&mut a);
    a.open_agents();
    screen(&a, BIG);
    wait(1_000);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..1], "the panel");
    assert_eq!(notice(&a), IN_CHAT);
}

// Only the user's `y` in the chat itself lifts the block.
#[test]
fn the_agents_panel_never_answers_the_resume_confirm() {
    let (mut a, panes, _) = cards(BIG, &[(1, ApprovalAsk::ResumeRun)]);
    close_board(&mut a);
    a.open_agents();
    screen(&a, BIG);
    wait(1_000);
    let effects = tap_char(&mut a, 'y');
    nobody(&a, &effects, &panes[..1], "the panel");
    assert!(!chat_mut(&mut a, panes[0]).block_lifted());
}

// ---- nothing to answer, and `+` ------------------------------------------------

#[test]
fn n_with_nothing_to_deny_names_the_key_that_creates_a_task() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 3, BIG);
    for tiles in [false, true] {
        if tiles {
            tap(&mut a, KeyCode::Tab);
        }
        assert_eq!(tap_char(&mut a, 'n'), []);
        assert_eq!(
            notice(&a),
            "That agent is not waiting for you · + creates a task"
        );
        assert_eq!(prompt(&a), None);
        wait(1_000);
        tap_char(&mut a, 'y');
        assert_eq!(notice(&a), "That agent is not waiting for you");
        tap_char(&mut a, '+');
        assert_eq!(prompt(&a).as_deref(), Some("new task: "));
        tap(&mut a, KeyCode::Esc);
    }
    assert!(panes[..2].iter().all(|p| asks(&a, *p)));
}

#[test]
fn plus_creates_a_task_also_when_the_card_waits() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 1, BIG);
    let plus = KeyEvent::new(KeyCode::Char('+'), KeyModifiers::SHIFT);
    a.update(AppEvent::Key(plus));
    assert_eq!(prompt(&a).as_deref(), Some("new task: "));
    assert!(asks(&a, panes[0]));
}

#[test]
fn a_task_with_no_agent_and_an_empty_board_say_so() {
    let (mut a, panes, _) = two_ask();
    a.task_links.remove(&task_key(1));
    select(&mut a, 2);
    select(&mut a, 1);
    for (c, more) in [('y', ""), ('i', ""), ('n', " · + creates a task")] {
        assert_eq!(tap_char(&mut a, c), []);
        let said = notice(&a);
        assert!(said.contains("a launches one"), "{c}: {said}");
        assert!(said.ends_with(more), "{c}: {said}");
    }
    assert!(asks(&a, panes[0]));
    let mut a = board_on(
        super::board_chat::ready(80, 24),
        crate::core::tasks::store::Store::empty(),
    );
    for c in ['y', 'n', 'i'] {
        assert_eq!(tap_char(&mut a, c), []);
        assert!(notice(&a).contains("+ creates"), "{c}: {}", notice(&a));
    }
}

// ---- the input line ------------------------------------------------------------

#[test]
fn i_types_in_the_card_and_reaches_only_its_agent() {
    let (mut a, panes, _) = two_ask();
    let turn = work(&mut a, 5);
    ends(&mut a, panes[4], turn);
    open(&mut a, 4);
    prefixed(&mut a, "h");
    look(&mut a, 5, BIG);
    assert_eq!(tap_char(&mut a, 'i'), []);
    typed(&mut a, "use SMTP yn+1");
    assert_eq!(prompt(&a).as_deref(), Some("to #5: use SMTP yn+1"));
    let rows = screen(&a, BIG);
    let at = rows.iter().position(|r| r.contains("to #5: use SMTP yn+1"));
    let at = at.expect("the line");
    assert!(
        rows[at + 1].contains('┘'),
        "the last row of the card: {rows:#?}"
    );
    let last = rows.iter().rfind(|r| r.contains("keys go to")).unwrap();
    assert!(
        last.starts_with("keys go to #5 Send the form by mail · Enter sends · Esc cancels"),
        "{last}"
    );
    // Another task is selected by the app meanwhile: the line does not move.
    a.tasks.as_mut().unwrap().select(TaskId(1));
    a.update(AppEvent::AnimTick);
    let effects = tap(&mut a, KeyCode::Enter);
    let sent: Vec<_> = (effects.iter())
        .filter_map(|e| match e {
            Effect::ChatSend { pane, .. } => Some(*pane),
            _ => None,
        })
        .collect();
    assert_eq!(sent, [panes[4]]);
    assert_eq!((writes(&effects), prompt(&a)), (0, None));
    assert!(panes.iter().all(|p| composer(&a, *p).is_empty()));
    assert!(panes[..2].iter().all(|p| asks(&a, *p)));
}

#[test]
fn a_text_to_an_agent_that_asks_waits_for_its_turn_and_answers_nothing() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 1, BIG);
    tap_char(&mut a, 'i');
    typed(&mut a, "y");
    let effects = tap(&mut a, KeyCode::Enter);
    let own = |e: &Effect| matches!(e, Effect::ChatNotes { pane, .. } if *pane == panes[0]);
    assert!(effects.iter().all(own), "{effects:?}");
    assert!(notice(&a).contains("queued for #1"), "{}", notice(&a));
    assert_eq!(chat(&a, panes[0]).queued().len(), 1);
    assert!(asks(&a, panes[0]) && asks(&a, panes[1]));
}

#[test]
fn a_draft_or_a_task_text_not_sent_stops_i_before_typing() {
    let (mut a, panes, _) = two_ask();
    chat_mut(&mut a, panes[2]).composer_mut().paste("my draft");
    for (id, tiles) in [(3, false), (3, true)] {
        look(&mut a, id, BIG);
        if tiles {
            tap(&mut a, KeyCode::Tab);
        }
        assert_eq!(tap_char(&mut a, 'i'), []);
        let said = format!("tasks: #{id} has a draft in its chat; Enter opens it");
        assert_eq!((notice(&a), prompt(&a)), (said, None));
    }
    assert_eq!(composer(&a, panes[2]), "my draft");
    // One that comes while the line is open is not joined nor cleared.
    tap(&mut a, KeyCode::Tab);
    look(&mut a, 6, BIG);
    tap_char(&mut a, 'i');
    typed(&mut a, "hello");
    chat_mut(&mut a, panes[5]).composer_mut().paste("late");
    assert_eq!(tap(&mut a, KeyCode::Enter), []);
    assert!(notice(&a).contains("draft"), "{}", notice(&a));
    assert_eq!(composer(&a, panes[5]), "late");
    assert_eq!(prompt(&a).as_deref(), Some("to #6: hello"));
}

#[test]
fn an_agent_that_ends_closes_its_line_and_says_so() {
    for text in ["", "hello"] {
        let (mut a, panes, _) = two_ask();
        look(&mut a, 6, BIG);
        tap_char(&mut a, 'i');
        typed(&mut a, text);
        a.remove_pane(panes[5]);
        a.update(AppEvent::AnimTick);
        assert_eq!(prompt(&a), None);
        let lost = ["", "; the text was not sent"][usize::from(!text.is_empty())];
        let said = format!("tasks: #6 ended and its line closed{lost}");
        assert!(notice(&a).contains(&said), "{}", notice(&a));
        assert!(!notice(&a).contains("hello"), "no text in a notice");
        // The rest of the text is typed for it and not for the board.
        for c in ['2', 'd', 'y', 'n', '+'] {
            assert_eq!(tap_char(&mut a, c), []);
            assert!(notice(&a).contains(&said), "{c}: {}", notice(&a));
        }
        assert_eq!(tap(&mut a, KeyCode::Enter), []);
        assert_eq!((prompt(&a), selected(&a)), (None, Some(TaskId(6))));
        wait(1_000);
        tap_char(&mut a, 'k');
        assert_eq!(selected(&a), Some(TaskId(5)));
        assert!(panes[..5].iter().all(|p| composer(&a, *p).is_empty()));
    }
    // A terminal agent whose program ends.
    let (mut a, pane) = term_app("$ ");
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    typed(&mut a, "ls");
    a.update(AppEvent::Pty(pane, PtyEvent::Status(0)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert_eq!(prompt(&a), None, "{}", notice(&a));
    assert!(
        notice(&a).contains("the text was not sent"),
        "{}",
        notice(&a)
    );
}

#[test]
fn a_chat_whose_turn_failed_still_takes_a_line() {
    let (mut a, panes, _) = cards(BIG, &[]);
    let turn = work(&mut a, 1);
    open(&mut a, 4);
    prefixed(&mut a, "h");
    look(&mut a, 1, BIG);
    tap_char(&mut a, 'i');
    typed(&mut a, "go on");
    super::board_attention::fails(&mut a, panes[0], turn);
    assert_eq!(tile(&a, panes[0]).chip, Chip::Failed);
    assert_eq!(prompt(&a).as_deref(), Some("to #1: go on"));
    tap(&mut a, KeyCode::Esc);
    tap_char(&mut a, 'i');
    assert_eq!(prompt(&a).as_deref(), Some("to #1: "), "{}", notice(&a));
    // Also when there is nothing above it on the card.
    assert!(joined(&a, BIG.0, BIG.1).contains("to #1:"));
}

#[test]
fn the_line_is_in_the_footer_where_its_card_has_no_room() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 6, BIG);
    tap_char(&mut a, 'i');
    typed(&mut a, "hello");
    a.update(AppEvent::Resize { cols: 40, rows: 12 });
    let rows = screen(&a, (40, 12));
    assert!(
        rows.iter().any(|r| r.starts_with("to #6: hello")),
        "{rows:#?}"
    );
    assert_eq!(tap(&mut a, KeyCode::Enter), []);
    assert!(composer(&a, panes[5]).is_empty());
}

// ---- how it looks --------------------------------------------------------------

#[test]
fn the_footer_and_the_card_say_who_the_keys_go_to() {
    let (mut a, _, _) = two_ask();
    look(&mut a, 1, BIG);
    let text = joined(&a, BIG.0, BIG.1);
    assert!(text.contains("\nkeys go to #1 · 6 agents"), "{text}");
    assert_eq!(text.matches(KEYS).count(), 1, "only its card: {text}");
    assert!(text.contains("git status · run in pane"), "{text}");
    look(&mut a, 2, BIG);
    assert!(joined(&a, BIG.0, BIG.1).contains("\nkeys go to #2 · "));
    open(&mut a, 2);
    prefixed(&mut a, "h");
    let text = joined(&a, BIG.0, BIG.1);
    assert!(
        !text.contains("keys go to") && !text.contains(KEYS),
        "{text}"
    );
}

#[test]
fn a_waiting_card_and_its_line_at_every_size() {
    for (cols, rows) in [BIG, (120, 40), (80, 24)] {
        let size = (cols, rows);
        let (mut a, _, _) = two_ask();
        // The chat of #4 open, as in daily use: the smallest cards.
        open(&mut a, 4);
        prefixed(&mut a, "h");
        a.update(AppEvent::Resize { cols, rows });
        look(&mut a, 1, size);
        let lines = screen(&a, size);
        insta::assert_snapshot!(format!("card_waits_{cols}x{rows}"), lines.join("\n"));
        // `Enter` is the first to go; the footer has it too.
        let keys = KEYS.strip_suffix(" · Enter chat").unwrap();
        assert!(lines.iter().any(|r| r.contains(keys)), "{lines:#?}");
        tap_char(&mut a, 'i');
        typed(&mut a, "use the other branch");
        let lines = screen(&a, size);
        insta::assert_snapshot!(format!("card_line_{cols}x{rows}"), lines.join("\n"));
    }
}

#[test]
fn no_size_panics_nor_changes_a_terminal() {
    let (mut a, _, _) = two_ask();
    let before: Vec<_> = sizes(&a);
    for key in ['i', 'x'] {
        look(&mut a, 1, BIG);
        assert_eq!(resizes(&tap_char(&mut a, key)), 0);
        assert_eq!(sizes(&a), before);
    }
    tap(&mut a, KeyCode::Esc);
    for line in [false, true] {
        for cols in [1, 2, 28, 49, 80, 102, 130, 200] {
            for rows in [1, 2, 3, 5, 8, 12, 24, 40] {
                a.update(AppEvent::Resize {
                    cols: 194,
                    rows: 35,
                });
                if line && prompt(&a).is_none() {
                    tap_char(&mut a, 'i');
                }
                a.update(AppEvent::Resize { cols, rows });
                screen(&a, (cols, rows));
                screen(&a, (cols.div_ceil(2), rows.div_ceil(2)));
                for c in ['y', 'n', '+'] {
                    tap_char(&mut a, c);
                    screen(&a, (cols, rows));
                }
                tap(&mut a, KeyCode::Esc);
            }
        }
    }
}

fn sizes(a: &App) -> Vec<(PaneId, PaneSize)> {
    let mut all: Vec<_> = a.panes.iter().map(|(id, p)| (*id, p.size)).collect();
    all.sort_by_key(|(id, _)| id.number());
    all
}

#[test]
fn a_terminal_agent_on_the_card_takes_text_and_no_answer() {
    let (mut a, pane) = term_app("$ ");
    let mut store = crate::core::tasks::store::Store::empty();
    let task = crate::core::tasks::Task::new(TaskId(900), "t", 10).unwrap();
    (store.tasks, store.next_id) = (vec![task], 901);
    let reply = TasksReply::Loaded(store);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane,
        seq: 1,
        repo: Some(REPO.into()),
        reply,
    }));
    assert_eq!(a.board_target(), Some(AgentKey::Chat(pane)));
    for (c, more) in [('y', ""), ('n', " · + creates a task")] {
        assert_eq!(tap_char(&mut a, c), []);
        let said = notice(&a);
        assert!(said.contains("no approvals"), "{said}");
        assert!(said.ends_with(more), "{said}");
    }
    wait(1_000);
    tap_char(&mut a, 'i');
    typed(&mut a, "ls");
    let effects = tap(&mut a, KeyCode::Enter);
    let to: Vec<_> = (effects.iter())
        .filter_map(|e| match e {
            Effect::WritePty(to, bytes) => Some((*to, bytes.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(to, [(pane, b"ls".to_vec()), (pane, b"\r".to_vec())]);
}

/// Several agents of one task ask: `Enter` opens the one whose question is on
/// the card, not the one that has waited longest.
#[test]
fn enter_opens_the_question_that_is_on_the_card() {
    let (mut a, panes, _) = two_ask();
    let first = panes[5];
    let last = launch(&mut a, 6);
    let store = a.board().unwrap().store().unwrap().clone();
    close_board(&mut a);
    let mut a = board_on(a, store);
    look(&mut a, 6, BIG);
    assert_eq!(a.board_target(), Some(AgentKey::Chat(last)));
    for pane in [first, last] {
        super::board_chat::ask_drive(&mut a, pane);
        a.update(AppEvent::MemoryTick);
        wait(5_000);
    }
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.drawn_chat().map(|(chat, _)| chat), Some(last));
}

/// Two reasons that need the chat and that no other rule covers.
#[test]
fn a_forced_delete_and_a_command_of_two_lines_are_read_in_the_chat() {
    let delete = |unmerged| ApprovalAsk::GitBranchDelete {
        branch: "fix/login".into(),
        commit: "0000000".into(),
        unmerged,
        worker: None,
        folder: None,
    };
    let (mut a, panes, _) = cards(BIG, &[(1, delete(Some(3))), (2, delete(None))]);
    look(&mut a, 1, BIG);
    for c in ['y', 'n'] {
        let effects = tap_char(&mut a, c);
        nobody(&a, &effects, &panes[..2], "its notice is in the chat");
        assert!(notice(&a).starts_with(IN_CHAT), "{}", notice(&a));
        wait(1_000);
    }
    look(&mut a, 2, BIG);
    tap_char(&mut a, 'y');
    assert!(!asks(&a, panes[1]), "{}", notice(&a));

    // A command the user opened, with a shell to type it in.
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    close_board(&mut a);
    for (command, whole) in [("ls", true), ("ls\nrm -r x", false)] {
        a.close_approval(panes[0], Reply::Decline);
        let chat = chat_mut(&mut a, panes[0]);
        (chat.approvals_mut().request(run(command), Origin::Block)).unwrap();
        chat.set_run_target(Some(shell));
        let rows = a.agent_rows();
        let row = rows.iter().find(|row| row.snap.key.pane() == panes[0]);
        let ask = row.unwrap().snap.ask.unwrap();
        assert_eq!(ask.full_view, !whole, "{command:?}");
    }
}

/// The chat of a worker that asks does not wait itself: it says who does.
#[test]
fn the_chat_of_a_worker_that_asks_says_so() {
    use super::orchestra_run::{RUN, event, row, running};
    let (mut a, turn) = running();
    let status = crate::core::ai::orchestra::worker::WorkerStatus::Running;
    a.update(event(row(RUN, 1, status)));
    let ask = super::agents::worker_git_asks().remove(0);
    let pane = a.agent_rows()[0].snap.key.pane();
    announce(&mut a, pane, (turn, 1), ask);
    let chat = (a.agent_rows().iter())
        .find(|row| matches!(row.snap.key, AgentKey::Chat(_)))
        .map(|row| row.snap.key)
        .unwrap();
    let mut a = super::tile_input::on_chat_sized(a, (240, 30));
    for _ in 0..4 {
        if a.board().unwrap().selected_tile() != Some(chat) {
            let on = usize::from(a.board().unwrap().tiles_focused());
            tap(&mut a, [KeyCode::Tab, KeyCode::Up][on]);
        }
    }
    screen(&a, (240, 30));
    wait(1_000);
    tap_char(&mut a, 'y');
    let said = "tasks: a worker of that chat asks; its own card has the question";
    assert_eq!(notice(&a), said);
}

// ---- a paste is typing too -----------------------------------------------------

fn paste(a: &mut App, text: &str, gap: u64) {
    wait(gap);
    assert_eq!(a.update(AppEvent::Paste(text.into())), []);
    assert!(notice(a).contains("for that paste"), "{}", notice(a));
    assert!(notice(a).contains("pause a moment"), "{}", notice(a));
    screen(a, BIG);
}

#[test]
fn a_paste_after_n_is_part_of_the_title() {
    let (mut a, panes, _) = two_ask();
    select(&mut a, 1);
    screen(&a, BIG);
    type_fast(&mut a, "n", 100);
    paste(&mut a, "Fix login ", 650);
    let effects = type_fast(&mut a, "y", 200);
    nobody(&a, &effects, &panes[..2], "approved");
    at_rest(&a, 1, "y");
    for text in ["dy\n", "\n", "2\n"] {
        let (mut a, _, _) = two_ask();
        a.task_links.remove(&task_key(2));
        a.gone_trees.insert(tree_of(2).to_owned());
        select(&mut a, 2);
        type_fast(&mut a, "n", 100);
        paste(&mut a, "Fix login ", 650);
        assert_eq!(type_fast(&mut a, text, 200), [], "{text:?}");
        at_rest(&a, 2, text);
        // Each paste starts the pause again.
        paste(&mut a, "more", 700);
        assert_eq!(type_fast(&mut a, "d", 700), []);
        at_rest(&a, 2, "again");
    }
}

#[test]
fn a_paste_with_no_field_begins_the_pause_by_itself() {
    let (mut a, panes, _) = two_ask();
    look(&mut a, 1, BIG);
    type_fast(&mut a, "1", 10);
    paste(&mut a, "2 Fix login ", 50);
    let effects = type_fast(&mut a, "y\n", 200);
    nobody(&a, &effects, &panes[..2], "pasted");
    at_rest(&a, 1, "pasted");
    // Nor does one in a question, whose keys it would answer.
    wait(1_000);
    tap_char(&mut a, 'm');
    let asked = prompt(&a);
    paste(&mut a, "Fix", 50);
    assert_eq!(type_fast(&mut a, "2\n", 200), []);
    assert_eq!(prompt(&a), asked);
    // What is not typing leaves the pause as it is.
    let (mut a, panes, _) = two_ask();
    look(&mut a, 1, BIG);
    paste(&mut a, "Fix ", 50);
    wait(300);
    a.update(AppEvent::WindowFocus(false));
    a.update(AppEvent::WindowFocus(true));
    a.update(AppEvent::Resize {
        cols: 190,
        rows: 35,
    });
    screen(&a, BIG);
    let wheel = crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::ScrollDown,
        column: 100,
        row: 8,
        modifiers: KeyModifiers::NONE,
    };
    a.update(AppEvent::Mouse(wheel));
    let effects = type_fast(&mut a, "dy", 200);
    nobody(&a, &effects, &panes[..2], "still typing");
    assert_eq!(prompt(&a), None);
}

/// The keys that edit a title are part of it, and so is a `+`.
#[test]
fn the_keys_that_edit_a_title_do_not_end_the_pause() {
    let press = |a: &mut App, code, modifiers| {
        wait(200);
        a.update(AppEvent::Key(KeyEvent::new(code, modifiers)))
    };
    let (ctrl, alt, none) = (KeyModifiers::CONTROL, KeyModifiers::ALT, KeyModifiers::NONE);
    for (code, modifiers) in [
        (KeyCode::Left, none),
        (KeyCode::Right, none),
        (KeyCode::Left, ctrl),
        (KeyCode::Char('w'), ctrl),
        (KeyCode::Char('h'), ctrl),
        (KeyCode::Char('u'), ctrl),
        (KeyCode::Backspace, alt),
        (KeyCode::Backspace, none),
        (KeyCode::Char('+'), none),
    ] {
        let (mut a, panes, _) = two_ask();
        select(&mut a, 1);
        screen(&a, BIG);
        type_fast(&mut a, "nSt", 100);
        assert_eq!(press(&mut a, code, modifiers), []);
        let effects = type_fast(&mut a, "dy", 700);
        nobody(&a, &effects, &panes[..2], "a title that is edited");
        at_rest(&a, 1, &format!("{code:?}"));
    }
    for (code, modifiers) in [
        (KeyCode::Up, none),
        (KeyCode::Down, none),
        (KeyCode::PageUp, none),
        (KeyCode::Esc, none),
        (KeyCode::Char('c'), ctrl),
        (KeyCode::Char(' '), ctrl),
    ] {
        let (mut a, _, _) = two_ask();
        look(&mut a, 2, BIG);
        type_fast(&mut a, "nSt", 100);
        press(&mut a, code, modifiers);
        press(&mut a, KeyCode::Char('m'), none);
        assert!(prompt(&a).is_some(), "{code:?}");
    }
}

// ---- a question that comes back, and a command nobody waits for ----------------

fn of_worker(call: u64) -> ApprovalAsk {
    ApprovalAsk::WorkerRead {
        path: format!("b{call}.txt"),
        label: "worker".into(),
        worker: crate::core::ai::orchestra::WorkerKey::for_test(1, 1),
        reach: crate::core::ai::chat::approval::Reach::Other,
        cloud: true,
    }
}

#[test]
fn a_command_that_comes_back_goes_before_the_question_that_took_its_place() {
    let reason = "the pane is running a program";
    let mut asked = super::agents::worker_git_asks();
    for (n, worker) in [of_worker(8), asked.swap_remove(1)].into_iter().enumerate() {
        let (mut a, panes, turns) = two_ask();
        let shell = shell_of(&mut a, 1);
        announce(&mut a, panes[0], (turns[1], 8), worker.clone());
        announce(&mut a, panes[0], (turns[1], 9), of_worker(9));
        look(&mut a, 1, BIG);
        assert_eq!(runs(&tap_char(&mut a, 'y')).len(), 1, "{}", notice(&a));
        let shown = |a: &App| chat(a, panes[0]).approvals().pending().cloned().unwrap();
        assert_eq!(shown(&a).ask(), &worker, "its turn came");
        // The review of a commit opens with it, also the second time.
        assert_eq!(a.batch_pending(panes[0]), n == 1);
        let call = CallId(1);
        let effects = a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
        assert_eq!(effects, [], "nothing typed and no call denied");
        assert_eq!(shown(&a).ask(), &run("git status"));
        assert_eq!(shown(&a).call(), Some((turns[1], call)));
        assert!(!a.batch_pending(panes[0]));
        let state = chat(&a, panes[0]);
        assert_eq!(state.run_target(), Some(shell));
        assert_eq!(state.armed_at(), Some(a.now() + ASK_ARM_DELAY));
        let behind: Vec<_> = state
            .approvals()
            .queued()
            .map(|q| q.ask().clone())
            .collect();
        assert_eq!(behind, [worker.clone(), of_worker(9)]);
        assert_eq!(
            notice(&a),
            format!("tasks: #1's command did not run: {reason}; Enter opens its chat")
        );
        // It is answered, and the other one starts its delay again.
        wait(1_000);
        a.close_approval(panes[0], Reply::Decline).unwrap();
        assert_eq!(shown(&a).ask(), &worker);
        assert_eq!(a.batch_pending(panes[0]), n == 1);
        let armed = chat(&a, panes[0]).armed_at();
        assert_eq!(armed, Some(a.now() + worker.arm_delay()));
    }
}

#[test]
fn a_command_whose_call_ends_first_is_no_longer_said_to_be_sent() {
    let sent = || {
        let (mut a, panes, turns) = two_ask();
        let shell = shell_of(&mut a, 1);
        look(&mut a, 1, BIG);
        tap_char(&mut a, 'y');
        assert!(notice(&a).contains("sending"), "{}", notice(&a));
        (a, panes[0], turns[1], shell)
    };
    let (mut a, chat, turn, shell) = sent();
    a.update(AppEvent::Chat(chat, turn, StreamEvent::Done(Finish::Stop)));
    let number = a.pane_number(shell);
    let ended = format!("tasks: #1's call ended; its command went to pane {number}, in tab 2");
    assert!(notice(&a).starts_with(&ended), "{}", notice(&a));
    let (mut a, _, _, shell) = sent();
    a.update(AppEvent::Pty(shell, PtyEvent::Exited));
    a.update(AppEvent::AnimTick);
    assert!(notice(&a).starts_with(&ended), "{}", notice(&a));
    let (mut a, chat, _, _) = sent();
    a.cancel_chat(chat);
    a.update(AppEvent::AnimTick);
    assert!(notice(&a).starts_with(&ended), "{}", notice(&a));
}

/// From the chat beside the board nobody sees its shell either.
#[test]
fn the_chat_beside_the_board_types_nothing_in_a_busy_shell() {
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    open(&mut a, 1);
    wait(1_000);
    let reason = "the pane's directory changed before the command could run";
    for _ in 0..2 {
        assert_eq!(runs(&tap_char(&mut a, 'y')).len(), 1, "{}", notice(&a));
        let call = CallId(1);
        let effects = a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
        assert_eq!(effects, []);
        let ask = chat(&a, panes[0]).approvals().pending().unwrap();
        assert_eq!(ask.why(), Some(reason), "said once");
        let number = a.pane_number(shell);
        let said = format!("#1's command did not run: {reason}; see pane {number}, in tab 2");
        assert!(notice(&a).contains(&said), "{}", notice(&a));
        wait(1_000);
    }
    // In its own tab the shell is in sight, and `y` types it as before.
    prefixed(&mut a, "h");
    close_board(&mut a);
    a.show_pane(panes[0]);
    wait(1_000);
    let effects = tap_char(&mut a, 'y');
    assert_eq!(runs(&effects).len(), 1, "{}", notice(&a));
    let call = CallId(1);
    let effects = a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
    assert_eq!(writes(&effects), 1, "{effects:?}");
}

/// With the board open nobody sees the shell of the chat beside it: what `y`
/// would only type stays asked, with its reason and the way to the pane.
#[test]
fn the_chat_beside_the_board_never_types_in_a_shell_out_of_sight() {
    use crate::core::ai::chat::approval::{HALF_TYPED, NO_CWD, RUN_KEYS, RUNNING, TYPE_KEYS};
    type Set = fn(&mut App, PaneId, PaneId);
    const FULL: &str = "the pane runs a full-screen app";
    const TAB: &str = "the shell cannot take a command with a tab safely";
    const LINES: &str = "the shell cannot take a multi-line command safely";
    // A shell with no bracketed paste, as these are.
    fn asks_for(a: &mut App, chat: PaneId, shell: PaneId, command: &str) {
        a.close_approval(chat, Reply::Decline);
        a.open_prompt(chat, (1, CallId(9)), Some(shell), run(command), None);
        wait(1_000);
    }
    fn pty(a: &mut App, shell: PaneId) -> &mut PtyPane {
        a.panes
            .get_mut(&shell)
            .and_then(PaneState::pty_mut)
            .unwrap()
    }
    let cases: [(&str, Set); 7] = [
        (RUNNING, |a, chat, shell| {
            let slot = a.run_approved(chat, (9, CallId(9)), shell, ("sleep 9", None));
            assert_eq!(runs(&slot).len(), 1);
        }),
        (HALF_TYPED, |a, _, shell| pty(a, shell).user_dirty = true),
        (NO_CWD, |a, _, shell| pty(a, shell).proc_cwd = None),
        (FULL, |a, _, shell| {
            let output = PtyEvent::Output(b"\x1b[?1049h".to_vec());
            a.update(AppEvent::Pty(shell, output));
        }),
        (
            "a command you opened is typed, not run",
            |a, chat, shell| {
                a.close_approval(chat, Reply::Decline);
                let state = chat_mut(a, chat);
                (state
                    .approvals_mut()
                    .request(run("git status"), Origin::Block))
                .unwrap();
                state.set_run_target(Some(shell));
            },
        ),
        (TAB, |a, chat, shell| {
            asks_for(a, chat, shell, "printf 'a\tb'")
        }),
        (LINES, |a, chat, shell| asks_for(a, chat, shell, "ls\npwd")),
    ];
    for (why, set) in cases {
        let (mut a, panes, _) = two_ask();
        let shell = shell_of(&mut a, 1);
        open(&mut a, 1);
        wait(1_000);
        assert_eq!(a.approval_prompt(panes[0]).unwrap().keys, RUN_KEYS);
        set(&mut a, panes[0], shell);
        let prompt = a.approval_prompt(panes[0]).unwrap();
        assert_eq!(prompt.why.as_deref(), Some(why));
        assert!(
            prompt.target.starts_with("cannot run in pane 3"),
            "{}",
            prompt.target
        );
        assert_eq!(prompt.keys, "n cancel", "no other pane to pick");
        for _ in 0..2 {
            let effects = tap_char(&mut a, 'y');
            assert_eq!(effects, [], "{why}: nothing written, nobody told");
            assert!(asks(&a, panes[0]), "{why}");
            let way = "Ctrl+Space h, g: pane 3, tab 2; n cancels";
            assert_eq!(notice(&a), format!("{way}; not run: {why}"));
        }
        // The way it names is true, and there the shell is in sight.
        prefixed(&mut a, "h");
        tap_char(&mut a, 'g');
        assert!(a.board().is_none(), "{why}");
        assert!(a.tiling().panes.iter().any(|(id, _)| *id == shell), "{why}");
        let prompt = a.approval_prompt(panes[0]).unwrap();
        let (keys, count) = match why {
            FULL | TAB => (RUN_KEYS, 0),
            LINES => (TYPE_KEYS, 0),
            _ => (TYPE_KEYS, 1),
        };
        assert_eq!(prompt.keys, keys, "{why}: as before");
        wait(1_000);
        let written = writes(&tap_char(&mut a, 'y'));
        assert_eq!(written, count, "{why}");
        assert!(!asks(&a, panes[0]), "{why}");
    }
}

#[test]
fn a_question_free_again_runs_and_another_chat_says_where_its_shell_is() {
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    open(&mut a, 1);
    wait(1_000);
    let dirty = |a: &mut App, on| {
        let pty = a.panes.get_mut(&shell).and_then(PaneState::pty_mut);
        pty.unwrap().user_dirty = on;
    };
    dirty(&mut a, true);
    assert_eq!(tap_char(&mut a, 'y'), []);
    // `g` would go to the agent of the task that is selected.
    a.tasks.as_mut().unwrap().select(TaskId(2));
    assert_eq!(tap_char(&mut a, 'y'), []);
    assert!(
        notice(&a).starts_with("go to pane 3, tab 2; n cancels; not run: "),
        "{}",
        notice(&a)
    );
    dirty(&mut a, false);
    a.update(AppEvent::AnimTick);
    wait(1_000);
    assert_eq!(runs(&tap_char(&mut a, 'y')), [(panes[0], shell)]);
}

#[test]
fn a_question_whose_shell_is_gone_offers_no_y_beside_the_board() {
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    open(&mut a, 1);
    wait(1_000);
    a.update(AppEvent::Pty(shell, PtyEvent::Exited));
    let prompt = a.approval_prompt(panes[0]).unwrap();
    assert_eq!(prompt.target, "target pane is gone");
    assert_eq!(prompt.keys, "n cancel", "no shell is left");
    assert_eq!(tap_char(&mut a, 'y'), []);
    assert_eq!(
        notice(&a),
        "No shell pane in this tab",
        "and no `p` is told"
    );
}

fn owner(foreground: bool) -> RunEvent {
    RunEvent::Probe {
        foreground: Some(foreground),
        cwd: None,
        echo_off: None,
    }
}

/// A program the user left in the hidden shell: the app reads who has the
/// pane while a command waits for it, so the question never offers to run.
#[test]
fn a_program_in_the_hidden_shell_holds_the_question_until_it_ends() {
    use crate::core::ai::chat::approval::RUN_KEYS;
    const BUSY: &str = "the pane is running a program";
    for by_probe in [true, false] {
        let (mut a, panes, _) = two_ask();
        let shell = shell_of(&mut a, 1);
        let held = |a: &App| {
            let prompt = a.approval_prompt(panes[0]).unwrap();
            assert!(prompt.target.starts_with("cannot run in pane 3"));
            assert_eq!(
                (prompt.why.as_deref(), prompt.keys),
                (Some(BUSY), "n cancel")
            );
        };
        assert!(a.run_probes().contains(&shell), "a question waits for it");
        if by_probe {
            a.take_dirty();
            a.update(AppEvent::Run(shell, owner(false)));
            assert!(a.take_dirty(), "it is drawn");
            a.update(AppEvent::Run(shell, owner(false)));
            assert!(!a.take_dirty(), "nothing changed");
        } else {
            look(&mut a, 1, BIG);
            assert_eq!(runs(&tap_char(&mut a, 'y')).len(), 1);
            let (call, reason) = (CallId(1), BUSY);
            a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
        }
        held(&a);
        look(&mut a, 1, BIG);
        assert_eq!(tap_char(&mut a, 'y'), [], "nor does its card");
        assert_eq!(notice(&a), IN_CHAT);
        open(&mut a, 1);
        wait(1_000);
        for _ in 0..2 {
            assert_eq!(tap_char(&mut a, 'y'), []);
            assert!(notice(&a).ends_with(BUSY), "{}", notice(&a));
            held(&a);
        }
        // A reading that tells nothing changes nothing.
        a.update(AppEvent::Run(shell, probe_unknown()));
        held(&a);
        let armed = chat(&a, panes[0]).armed_at();
        assert!(armed.is_some_and(|at| at < a.now()), "its delay goes on");
        a.update(AppEvent::Run(shell, owner(true)));
        let prompt = a.approval_prompt(panes[0]).unwrap();
        assert_eq!((prompt.why, prompt.keys), (None, RUN_KEYS));
        // It is another question now: what it said is over and it waits.
        assert_eq!(a.notice(), None);
        assert!(!prompt.armed);
        assert_eq!(tap_char(&mut a, 'y'), []);
        wait(200);
        a.update(AppEvent::Run(shell, owner(true)));
        assert!(!a.approval_prompt(panes[0]).unwrap().armed);
        wait(200);
        assert!(a.approval_prompt(panes[0]).unwrap().armed, "once");
        assert_eq!(runs(&tap_char(&mut a, 'y')), [(panes[0], shell)]);
    }
    // With the board closed the shell is in sight and nothing is read.
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    a.update(AppEvent::Run(shell, owner(false)));
    close_board(&mut a);
    assert_eq!(a.run_probes(), []);
    assert_eq!(a.approval_prompt(panes[0]).unwrap().keys, RUN_KEYS);
}

/// The prompt of a command that did not run on its own has that reason too.
#[test]
fn the_reason_of_a_busy_shell_is_said_once() {
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    a.close_approval(panes[0], Reply::Decline);
    let why = Some("the pane is running a program".to_owned());
    a.open_prompt(
        panes[0],
        (1, CallId(1)),
        Some(shell),
        run("ls"),
        why.clone(),
    );
    a.update(AppEvent::Run(shell, owner(false)));
    assert_eq!(a.approval_prompt(panes[0]).unwrap().why, why);
}

fn probe_unknown() -> RunEvent {
    RunEvent::Probe {
        foreground: None,
        cwd: None,
        echo_off: None,
    }
}

/// The label, the command and the keys show in the small chat at every size,
/// whatever the reason and also while the question takes no answer yet.
#[test]
fn the_keys_of_a_question_show_in_the_chat_beside_the_board() {
    use super::board_chat::drawn;
    type Set = fn(&mut App, PaneId, PaneId);
    fn pty(a: &mut App, shell: PaneId) -> &mut PtyPane {
        (a.panes.get_mut(&shell).and_then(PaneState::pty_mut)).unwrap()
    }
    let cases: [(&str, Set); 6] = [
        ("", |_, _, _| {}),
        ("the pane is running a program", |a, _, shell| {
            a.update(AppEvent::Run(shell, owner(false)));
        }),
        (
            "a command is still running in the pane",
            |a, chat, shell| {
                a.run_approved(chat, (9, CallId(9)), shell, ("sleep 9", None));
            },
        ),
        ("the pane has a half-typed line", |a, _, shell| {
            pty(a, shell).user_dirty = true;
        }),
        ("the pane's directory cannot be read", |a, _, shell| {
            pty(a, shell).proc_cwd = None;
        }),
        ("the pane runs a full-screen app", |a, _, shell| {
            let output = PtyEvent::Output(b"\x1b[?1049h".to_vec());
            a.update(AppEvent::Pty(shell, output));
        }),
    ];
    for size in [(194, 35), (120, 30), (80, 24)] {
        for (why, set) in cases {
            let (mut a, panes, _) = cards(size, &[(1, run("git status")), (2, run("git log"))]);
            let shell = shell_of(&mut a, 1);
            set(&mut a, panes[0], shell);
            open(&mut a, 1);
            let (verb, keys) = match why {
                "" => (
                    "run in pane 3",
                    "y run it \u{b7} n cancel \u{b7} p next pane",
                ),
                _ => ("cannot run in pane 3", "n cancel"),
            };
            for lead in ["\u{2026} ", ""] {
                let (rows, _) = drawn(&a, size);
                let at = |text: &str| rows.iter().position(|row| row.starts_with(text));
                let head = at(verb);
                assert!(head.is_some(), "{size:?} {why}\n{}", rows.join("\n"));
                assert_eq!(at("git status"), head.map(|y| y + 1), "{size:?} {why}");
                assert!(
                    rows.iter().any(|row| row.starts_with(why)),
                    "{size:?} {why}"
                );
                let keys = format!("{lead}{keys}");
                assert!(at(&keys) > head, "{size:?} {why}\n{}", rows.join("\n"));
                wait(1_000);
            }
            tap_char(&mut a, 'y');
            if !why.is_empty() {
                let (rows, _) = drawn(&a, size);
                let way = "Ctrl+Space h, g: pane 3";
                assert!(rows.iter().any(|row| row.contains(way)), "{size:?} {why}");
            }
        }
    }
}

/// A reason of the pane that was true when the question opened is not told
/// once it is over: with the board open the pane itself says how it is.
#[test]
fn a_stored_reason_of_the_pane_does_not_outlive_it() {
    use crate::core::ai::chat::approval::{BUSY, HALF_TYPED, NO_CWD, RUNNING};
    const RISK: &str = "shell metacharacter: `&&`";
    for why in [BUSY, RUNNING, HALF_TYPED, NO_CWD] {
        for (stored, shown) in [
            (why.to_owned(), None),
            (format!("{why}; {RISK}"), Some(RISK)),
        ] {
            let (mut a, panes, _) = two_ask();
            let shell = shell_of(&mut a, 1);
            a.close_approval(panes[0], Reply::Decline);
            let (call, kept) = ((1, CallId(1)), Some(stored.clone()));
            a.open_prompt(panes[0], call, Some(shell), run("ls"), kept.clone());
            let told = a.approval_prompt(panes[0]).unwrap().why;
            assert_eq!(told.as_deref(), shown, "{stored}");
            look(&mut a, 1, BIG);
            let sent = runs(&tap_char(&mut a, 'y')).len();
            assert_eq!(sent, usize::from(shown.is_none()), "{stored}: the card");
            if sent == 0 {
                close_board(&mut a);
                let told = a.approval_prompt(panes[0]).unwrap().why;
                assert_eq!(told, kept, "in its own tab, as before");
            }
        }
    }
}

#[test]
fn p_says_when_there_is_no_other_shell_and_goes_to_one_that_is_free() {
    use crate::core::ai::chat::approval::{HELD_KEYS, RUN_KEYS};
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    let dirty = |a: &mut App, pane| {
        let pty = a.panes.get_mut(&pane).and_then(PaneState::pty_mut).unwrap();
        pty.user_dirty = true;
    };
    dirty(&mut a, shell);
    open(&mut a, 1);
    wait(1_000);
    assert_eq!(tap_char(&mut a, 'p'), []);
    assert_eq!(notice(&a), "No other shell pane in this tab");
    // A second shell in that tab, made while the board is put aside.
    prefixed(&mut a, "h");
    let was = (a.tasks.take(), a.active, a.input);
    a.input = InputMode::Terminal;
    a.show_pane(shell);
    prefixed(&mut a, "wv");
    let other = a.focused();
    assert_ne!(other, shell);
    a.update(AppEvent::Cwd(other, "/launch-task-1-a".into()));
    (a.tasks, a.active, a.input) = was;
    open(&mut a, 1);
    wait(1_000);
    assert_eq!(a.approval_prompt(panes[0]).unwrap().keys, HELD_KEYS);
    tap_char(&mut a, 'y');
    assert!(notice(&a).contains("not run"), "{}", notice(&a));
    tap_char(&mut a, 'p');
    assert_eq!(a.notice(), None);
    assert_eq!(a.approval_prompt(panes[0]).unwrap().keys, RUN_KEYS);
    assert_eq!(tap_char(&mut a, 'y'), [], "it waits its delay");
    wait(1_000);
    assert_eq!(runs(&tap_char(&mut a, 'y')), [(panes[0], other)]);
}

/// Only its own notice goes with the reason (the busy test sees it go).
#[test]
fn the_notice_of_a_held_command_goes_with_its_reason_and_no_other_does() {
    let held = || {
        let (mut a, _, _) = two_ask();
        let shell = shell_of(&mut a, 1);
        a.update(AppEvent::Run(shell, owner(false)));
        open(&mut a, 1);
        wait(1_000);
        tap_char(&mut a, 'y');
        (a, shell)
    };
    let (mut a, shell) = held();
    let said = notice(&a).to_owned();
    assert!(said.contains("not run"), "{said}");
    a.update(AppEvent::Run(shell, owner(false)));
    assert_eq!(notice(&a), said, "it is still so");
    a.notice = Some("another line".to_owned());
    a.update(AppEvent::Run(shell, owner(true)));
    assert_eq!(notice(&a), "another line");
}

/// In its own tab the reason that made the command ask is also why `y` only
/// types it: it is one reason.
#[test]
fn the_reason_of_a_prompt_in_its_own_tab_is_said_once() {
    use crate::core::ai::chat::approval::{HALF_TYPED, NO_CWD, NON_UTF8, RUNNING};
    for why in [HALF_TYPED, NO_CWD, RUNNING, NON_UTF8] {
        for on_board in [true, false] {
            let (mut a, panes, _) = two_ask();
            let shell = shell_of(&mut a, 1);
            a.close_approval(panes[0], Reply::Decline);
            if !on_board {
                close_board(&mut a);
                a.show_pane(panes[0]);
            }
            let stored = Some(why.to_owned());
            let ask = run("echo \u{f1}");
            a.open_prompt(panes[0], (1, CallId(1)), Some(shell), ask, stored);
            if why == RUNNING {
                a.run_approved(panes[0], (9, CallId(9)), shell, ("sleep 9", None));
            }
            a.utf8_locale = why != NON_UTF8;
            let pty = a.panes.get_mut(&shell).and_then(PaneState::pty_mut);
            let pty = pty.unwrap();
            pty.user_dirty = why == HALF_TYPED;
            if why == NO_CWD {
                pty.proc_cwd = None;
            }
            let told = a.approval_prompt(panes[0]).unwrap().why;
            assert_eq!(told.as_deref(), Some(why), "board: {on_board}");
        }
    }
}

/// A shell that is busy and free again and again holds `y`, never the keys
/// that end the question or pick another pane.
#[test]
fn a_shell_that_flips_holds_y_and_no_other_key() {
    let flips = |fresh: bool| {
        let (mut a, panes, _) = two_ask();
        let shell = shell_of(&mut a, 1);
        open(&mut a, 1);
        if !fresh {
            wait(1_000);
        }
        for _ in 0..3 {
            a.update(AppEvent::Run(shell, owner(false)));
            wait(50);
            a.update(AppEvent::Run(shell, owner(true)));
            wait(50);
        }
        (a, panes[0])
    };
    let press =
        |a: &mut App, code| a.update(AppEvent::Key(KeyEvent::new(code, KeyModifiers::NONE)));
    let (n, p, y) = (KeyCode::Char('n'), KeyCode::Char('p'), KeyCode::Char('y'));
    let (mut a, chat) = flips(false);
    assert_eq!(press(&mut a, y), []);
    assert_eq!(notice(&a), super::run::JUST_OPENED);
    press(&mut a, p);
    assert_eq!(notice(&a), "No other shell pane in this tab");
    wait(1_000);
    assert_eq!(runs(&press(&mut a, y)).len(), 1);
    assert!(!asks(&a, chat));
    for code in [n, KeyCode::Esc] {
        let (mut a, chat) = flips(false);
        press(&mut a, code);
        assert!(!asks(&a, chat), "{code:?} ends it");
        // One that has just opened still takes no key at all.
        let (mut a, chat) = flips(true);
        assert_eq!(press(&mut a, code), []);
        assert!(asks(&a, chat), "{code:?}");
    }
}

/// The pane itself says a program has it: the question does not keep it.
#[test]
fn the_program_that_stopped_a_run_is_not_kept_in_the_question() {
    let (mut a, panes, _) = two_ask();
    let shell = shell_of(&mut a, 1);
    look(&mut a, 1, BIG);
    assert_eq!(runs(&tap_char(&mut a, 'y')).len(), 1);
    let (call, reason) = (CallId(1), "the pane is running a program");
    a.update(AppEvent::Run(shell, RunEvent::NotRun { call, reason }));
    let full = |a: &App| {
        let mut asks = a.agent_rows().into_iter();
        let row = asks.find(|row| row.snap.key.pane() == panes[0]);
        row.unwrap().snap.ask.unwrap().full_view
    };
    assert!(full(&a), "read in the chat while it lasts");
    a.update(AppEvent::Run(shell, owner(true)));
    assert!(!full(&a));
    close_board(&mut a);
    assert_eq!(a.approval_prompt(panes[0]).unwrap().why, None);
    assert!(!full(&a));
}

/// In a question of the board `+` and `r` open nothing.
#[test]
fn a_title_in_a_question_is_told_what_that_question_takes() {
    let (mut a, _, _) = two_ask();
    for c in ['m', 'd', 'a'] {
        a.gone_trees.insert(tree_of(3).to_owned());
        select(&mut a, 3);
        wait(1_000);
        tap_char(&mut a, c);
        let asked = prompt(&a);
        assert!(asked.is_some(), "{c}");
        paste(&mut a, "Fix login", 50);
        for _ in 0..2 {
            let said = notice(&a);
            assert!(
                said.ends_with("pause a moment, then answer, or press Esc"),
                "{said}"
            );
            assert!(!said.contains('+'), "{said}");
            assert_eq!(type_fast(&mut a, "2", 200), []);
        }
        wait(200);
        a.update(AppEvent::Key(KeyEvent::new(
            KeyCode::Esc,
            KeyModifiers::NONE,
        )));
        assert_eq!(prompt(&a), None, "{c}");
        paste(&mut a, "Fix login", 50);
        assert!(notice(&a).contains("+ or r"), "{}", notice(&a));
    }
}
