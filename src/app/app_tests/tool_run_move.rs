//! A model's command whose pane runs a full-screen app (#1131): it is offered
//! an idle shell of the same tab, or a new one, and always waits for `y`.

use super::tool_approval::{announce, decision, live, pending, run, shell_output};
use super::tool_run::{chat_of, run_live};
use super::*;
use crate::app::{RunEvent, ShellReading};
use crate::core::ai::{
    chat::{
        approval::{NEW_SHELL_KEYS, RUN_KEYS},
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

/// `live()` wide enough for a shell beside the chat, whose only other shell
/// runs a full-screen app.
fn one_busy_shell(cols: u16, rows: u16) -> (App, u64) {
    let (mut a, turn) = run_live();
    a.update(AppEvent::Resize { cols, rows });
    shell_output(&mut a, ALT_SCREEN);
    (a, turn)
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

fn spawned(effects: &[Effect]) -> (PaneId, PathBuf) {
    let found = effects.iter().find_map(|e| match e {
        Effect::SpawnPane(id, spec) => Some((*id, spec.cwd.clone())),
        _ => None,
    });
    found.unwrap_or_else(|| panic!("no pane spawned: {effects:?}"))
}

fn writes(effects: &[Effect]) -> bool {
    (effects.iter()).any(|e| matches!(e, Effect::AutoRun { .. } | Effect::WritePty(..)))
}

fn probe(a: &mut App, pane: PaneId, after_ms: u64) -> Vec<Effect> {
    NOW_MS.with(|n| n.set(n.get() + after_ms));
    a.update(AppEvent::Run(
        pane,
        RunEvent::Probe {
            foreground: Some(true),
            cwd: Some(LAUNCH.into()),
            echo_off: None,
        },
    ))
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
fn a_busy_second_shell_is_not_used_and_a_new_one_is_offered() {
    let (mut a, turn, _) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, false);
    assert_eq!(chat_of(&a).run_target(), None);
    let prompt = a.approval_prompt(id2()).unwrap();
    assert_eq!(prompt.keys, NEW_SHELL_KEYS);
    assert!(
        prompt.target.starts_with("run in a new shell pane ("),
        "{prompt:?}"
    );
    assert_eq!(
        why(&a),
        "pane 1 runs a full-screen app and no shell is free"
    );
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
        assert_eq!(announce(&mut a, turn, 1, run("ls")), vec![], "case {at}");
        assert_eq!(
            a.approval_prompt(id2()).unwrap().keys,
            NEW_SHELL_KEYS,
            "case {at}"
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
fn y_opens_a_shell_beside_the_chat_and_runs_there_at_its_prompt() {
    let (mut a, turn) = one_busy_shell(200, 40);
    assert_eq!(announce(&mut a, turn, 1, run("bun install")), vec![]);
    assert_eq!(a.panes.len(), 2, "nothing opens before `y`");

    let effects = a.update(key('y'));
    let (new, cwd) = spawned(&effects);
    assert_eq!(cwd, PathBuf::from(LAUNCH), "the chat's folder");
    assert_eq!(a.focused(), id2(), "the keys stay on the chat");
    assert_eq!(pending(&a), None);
    assert!(!writes(&effects), "{effects:?}");
    assert_eq!(a.run_probes(), vec![new], "waits for its prompt");

    // Silent so far: no prompt yet.
    assert!(!writes(&probe(&mut a, new, 1_000)));
    a.update(AppEvent::Pty(new, PtyEvent::Output(b"$ ".to_vec())));
    let effects = probe(&mut a, new, 1_000);
    assert!(
        matches!(&effects[..], [Effect::AutoRun { target, bytes, .. }]
            if *target == new && bytes == b"bun install\r"),
        "{effects:?}"
    );
}

#[test]
fn a_new_shell_that_never_gets_ready_denies_the_call_and_says_so() {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    let (new, _) = spawned(&a.update(key('y')));
    let effects = probe(&mut a, new, 16_000);
    assert_eq!(
        effects,
        vec![decision(
            turn,
            1,
            Decision::Denied("the new shell did not reach a prompt")
        )]
    );
    assert_eq!(
        a.notice.as_deref(),
        Some("Nothing was run: the new shell did not reach a prompt")
    );
    assert_eq!(a.run_probes(), vec![]);
}

#[test]
fn a_new_shell_the_user_typed_into_runs_nothing() {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    let (new, _) = spawned(&a.update(key('y')));
    a.update(AppEvent::Pty(new, PtyEvent::Output(b"$ ".to_vec())));
    a.panes.get_mut(&new).unwrap().pty_mut().unwrap().user_dirty = true;
    let effects = probe(&mut a, new, 1_000);
    assert!(!writes(&effects), "{effects:?}");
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
}

#[test]
fn a_new_shell_that_closes_denies_the_call() {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    let (new, _) = spawned(&a.update(key('y')));
    let effects = a.update(AppEvent::Pty(new, PtyEvent::Exited));
    assert!(
        effects.contains(&decision(turn, 1, Decision::Denied("the pane is gone"))),
        "{effects:?}"
    );
}

// Too narrow to be beside the chat: the shell goes below it.
#[test]
fn a_narrow_chat_gets_the_shell_below() {
    let (mut a, turn) = one_busy_shell(80, 40);
    announce(&mut a, turn, 1, run("ls"));
    spawned(&a.update(key('y')));
    assert_eq!(a.focused(), id2());
}

#[test]
fn no_room_for_a_new_shell_denies_the_call_and_says_so() {
    let (mut a, turn) = one_busy_shell(80, 25);
    announce(&mut a, turn, 1, run("ls"));
    a.update(AppEvent::Resize { cols: 40, rows: 6 });
    // The prompt still shows whole, so `y` is taken.
    a.panes.get_mut(&id2()).unwrap().size = PaneSize {
        cols: 200,
        rows: 40,
    };
    let effects = a.update(key('y'));
    assert_eq!(
        effects
            .iter()
            .filter(|e| matches!(e, Effect::ToolDecision { .. }))
            .collect::<Vec<_>>(),
        vec![&decision(
            turn,
            1,
            Decision::Denied("there is no room for a new shell pane")
        )]
    );
    assert_eq!(a.panes.len(), 2);
    assert_eq!(
        a.notice.as_deref(),
        Some("Nothing was run: there is no room for a new shell pane")
    );
}

#[test]
fn n_opens_nothing_and_p_goes_back_to_the_panes_there_are() {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    a.update(key('p'));
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
    assert_eq!(a.approval_prompt(id2()).unwrap().keys, RUN_KEYS);
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    let effects = a.update(key('n'));
    assert_eq!(
        effects,
        vec![decision(turn, 1, Decision::Denied("the user declined"))]
    );
    assert_eq!(a.panes.len(), 2);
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
