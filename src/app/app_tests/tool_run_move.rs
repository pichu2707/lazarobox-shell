//! A model's command whose pane runs a full-screen app (#1131): it is offered
//! an idle shell of the same tab, and always waits for `y`.

use super::tile_input::{on_chat_sized, tap, tap_char};
use super::tool_approval::{announce, live, pending, run, shell_output};
use super::tool_run::{chat_of, run_live};
use super::*;
use crate::app::{RunEvent, ShellReading};
use crate::core::ai::{
    chat::{
        approval::{BUSY, HELD_KEYS, RUN_KEYS},
        engine::{CallId, Decision},
    },
    config::ApprovalMode,
};

const OTHER: &str = "/other";
const ALT_SCREEN: &[u8] = b"\x1b[?1049h";
/// What a shell sends when its line editor starts and stops reading.
const PASTE_ON: &[u8] = b"\x1b[?2004h";
const PASTE_OFF: &[u8] = b"\x1b[?2004l";

fn output(a: &mut App, pane: PaneId, bytes: &[u8]) {
    a.update(AppEvent::Pty(pane, PtyEvent::Output(bytes.to_vec())));
}

fn make_agent(a: &mut App, pane: PaneId) {
    let pty = a.panes.get_mut(&pane).unwrap().pty_mut().unwrap();
    pty.agent = Some(crate::app::ended::Ran::Agent {
        program: "claude",
        status: None,
        signal: None,
        stopped: false,
        task: crate::core::tasks::TaskId(1),
    });
}

/// `run_live()` with a second shell in the tab. Pane 1 was focused last, so it
/// is where a command goes, and it runs a full-screen app.
fn two_shells() -> (App, u64, PaneId) {
    let (mut a, turn) = run_live();
    a.update(AppEvent::Resize {
        cols: 200,
        rows: 40,
    });
    a.set_focus(PaneId::FIRST);
    press(&mut a, "wv");
    let second = a.focused();
    output(&mut a, second, PASTE_ON);
    a.set_focus(PaneId::FIRST);
    a.set_focus(id2());
    shell_output(&mut a, ALT_SCREEN);
    (a, turn, second)
}

fn probed(a: &mut App, effects: &[Effect], foreground: bool) -> Vec<Effect> {
    let [Effect::ProbeShells(search)] = effects else {
        panic!("{effects:?}");
    };
    let readings = (search.candidates.iter())
        .map(|&pane| ShellReading {
            pane,
            foreground: Some(foreground),
            cwd: Some(OTHER.into()),
        })
        .collect();
    let effects = a.update(AppEvent::ShellsProbed(search.clone(), readings));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    effects
}

fn why(a: &App) -> String {
    a.approval_prompt(id2()).unwrap().why.unwrap_or_default()
}

#[test]
fn a_full_screen_target_moves_to_an_idle_shell_and_asks_even_in_run_mode() {
    let (mut a, turn, second) = two_shells();
    // `ls` would run without a prompt in the pane the user picked.
    let effects = announce(&mut a, turn, 1, run("ls"));
    assert_eq!(pending(&a), None, "nothing is asked before the reading");
    assert_eq!(probed(&mut a, &effects, true), vec![]);
    assert_eq!(pending(&a), Some((run("ls"), Some((turn, CallId(1))))));
    assert_eq!(chat_of(&a).run_target(), Some(second));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.keys, RUN_KEYS);
    let label = format!("run in pane {} ({OTHER})", a.pane_number(second));
    assert_eq!(prompt.target, label, "the folder is the new pane's");
    assert_eq!(why(&a), "pane 1 runs a full-screen app");

    let effects = a.update(key('y'));
    assert_eq!(
        effects,
        vec![Effect::AutoRun {
            chat: id2(),
            target: second,
            bytes: b"\x1b[200~ls\x1b[201~\r".to_vec(),
            turn,
            call: CallId(1),
            cwd: OTHER.into(),
        }]
    );
}

#[test]
fn ask_mode_moves_the_prompt_too() {
    let (mut a, turn, second) = two_shells();
    let chat = a.panes.get_mut(&id2()).and_then(PaneState::chat_mut);
    chat.unwrap().set_approval_mode(ApprovalMode::Ask);
    let effects = announce(&mut a, turn, 1, run("bun install"));
    probed(&mut a, &effects, true);
    assert_eq!(chat_of(&a).run_target(), Some(second));
}

#[test]
fn a_busy_second_shell_is_not_used() {
    let (mut a, turn, _) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, false);
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
    assert_eq!(why(&a), "pane 1 runs a full-screen app");
}

// With no free shell the question stays on the editor's pane: `y` cannot run
// there, and must not lose the call.
#[test]
fn y_keeps_the_question_while_the_editor_has_the_pane() {
    let (mut a, turn, _) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, false);
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(
        prompt.target.starts_with("cannot run in pane 1"),
        "{prompt:?}"
    );
    assert_eq!(prompt.keys, HELD_KEYS);
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
    assert_eq!(
        a.notice.as_deref(),
        Some("Pane 1 runs a full-screen app; nothing was written")
    );
    // The user quit the editor.
    output(&mut a, PaneId::FIRST, b"\x1b[?1049l");
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.starts_with("run in pane 1"), "{prompt:?}");
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let effects = a.update(key('y'));
    assert!(
        matches!(effects[..], [Effect::AutoRun { .. }]),
        "{effects:?}"
    );
}

#[test]
fn y_keeps_the_question_when_the_chosen_shell_opened_a_full_screen_app() {
    let (mut a, turn, second) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, true);
    output(&mut a, second, ALT_SCREEN);
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
}

// Behind the board a refused write asks again instead of typing.
#[test]
fn a_question_reopened_after_a_refused_write_keeps_its_recheck() {
    let (mut a, turn, second) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, true);
    let mut a = on_chat_sized(a, (200, 40));
    // The chat opens beside the board, where a moved command is answered.
    tap(&mut a, KeyCode::Enter);
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let effects = tap_char(&mut a, 'y');
    assert!(
        matches!(effects[..], [Effect::AutoRun { .. }]),
        "{effects:?} {:?}",
        a.notice
    );
    a.update(AppEvent::Run(
        second,
        RunEvent::NotRun {
            call: CallId(1),
            reason: BUSY,
        },
    ));
    assert!(pending(&a).is_some(), "asked again");
    // Back in the chat; `Esc` would answer the question.
    a.tasks = None;
    a.input = InputMode::Terminal;
    a.set_focus(id2());
    output(&mut a, second, PASTE_OFF);
    NOW_MS.with(|n| n.set(n.get() + 5_000));
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
}

// A half-typed line, an unsent command, an app on the alternate screen or a
// terminal agent: none is free, so none is even read.
#[test]
fn a_shell_that_is_not_idle_is_never_a_candidate() {
    let spoil: [fn(&mut App, PaneId); 5] = [
        |a, pane| {
            a.panes
                .get_mut(&pane)
                .unwrap()
                .pty_mut()
                .unwrap()
                .user_dirty = true
        },
        |a, pane| {
            let pty = a.panes.get_mut(&pane).unwrap().pty_mut().unwrap();
            pty.line_pending = Some(CallId(9));
        },
        |a, pane| drop(a.update(AppEvent::Pty(pane, PtyEvent::Output(ALT_SCREEN.to_vec())))),
        make_agent,
        // A builtin `read`, a loop: the line editor stopped reading.
        |a, pane| output(a, pane, PASTE_OFF),
    ];
    for (at, spoil) in spoil.into_iter().enumerate() {
        let (mut a, turn, second) = two_shells();
        spoil(&mut a, second);
        // As before: the check of the pane the command is bound for.
        let effects = announce(&mut a, turn, 1, run("ls"));
        assert!(
            matches!(effects[..], [Effect::CheckRun { .. }]),
            "case {at}: {effects:?}"
        );
    }
}

#[test]
fn a_reading_that_arrives_after_the_turn_was_cancelled_asks_nothing() {
    let (mut a, turn, _) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    a.chat_cancel_key(id2());
    let effects = probed(&mut a, &effects, true);
    assert!(
        matches!(
            effects[..],
            [Effect::ToolDecision {
                decision: Decision::Denied(_),
                ..
            }]
        ),
        "{effects:?}"
    );
    assert_eq!(pending(&a), None);
}

#[test]
fn a_shell_at_a_prompt_in_the_target_keeps_the_old_way() {
    let (mut a, turn) = live();
    assert_eq!(announce(&mut a, turn, 1, run("cargo test")), vec![]);
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
    assert_eq!(why(&a), "");
}

// The user was last in the agent's pane: a command typed there would reach
// the agent with no prompt of its own.
#[test]
fn a_terminal_agent_pane_is_never_a_target() {
    let (mut a, turn) = live();
    a.update(AppEvent::Resize {
        cols: 200,
        rows: 40,
    });
    a.set_focus(PaneId::FIRST);
    press(&mut a, "wv");
    let agent = a.focused();
    make_agent(&mut a, agent);
    a.set_focus(id2());
    announce(&mut a, turn, 1, run("cargo test"));
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
    a.update(key('p'));
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
}

// A `read` or a loop started while the question waits would get the command.
#[test]
fn y_writes_nothing_once_the_chosen_shell_stopped_reading() {
    let (mut a, turn, second) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, true);
    output(&mut a, second, PASTE_OFF);
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some(), "the question stays open");
    let number = a.pane_number(second);
    assert_eq!(
        a.notice,
        Some(format!(
            "Pane {number} is no longer at its prompt; nothing was written"
        ))
    );
    output(&mut a, second, PASTE_ON);
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let effects = a.update(key('y'));
    assert!(
        matches!(effects[..], [Effect::AutoRun { .. }]),
        "{effects:?}"
    );
}
