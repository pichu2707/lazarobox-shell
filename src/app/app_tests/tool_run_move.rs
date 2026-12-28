//! A model's command whose pane runs a full-screen app (#1131): it is offered
//! an idle shell of the same tab, or a new one, and always waits for `y`.

use super::chat_live::{ctrl, plain};
use super::tasks::close_board;
use super::tile_input::{on_chat_sized, tap, tap_char};
use super::tool_approval::{announce, decision, live, pending, run, shell_output};
use super::tool_run::{chat_of, run_live};
use super::*;
use crate::app::run_move::{MOVED_FOLDER, NO_PASTE_SEEN, NO_PROMPT, SHELL_USED, UNCHECKED_FOLDER};
use crate::app::{RunEvent, ShellReading};
use crate::core::ai::{
    chat::{
        approval::{
            BUSY, HELD_KEYS, MULTI_LINE, NEW_SHELL_ALONE_KEYS, NEW_SHELL_KEYS, NO_CWD, NON_UTF8,
            RUN_KEYS,
        },
        engine::{CallId, Decision},
    },
    config::ApprovalMode,
};
use ratatui::crossterm::event::{MouseEvent, MouseEventKind};

type Input = fn(&mut App, PaneId);
type Setup = fn(&mut App);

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

/// The new shell draws its prompt: its line editor starts reading.
fn prompt_of(a: &mut App, pane: PaneId) {
    output(a, pane, b"$ \x1b[?2004h");
}

/// A command approved for a new shell that is not at its prompt yet.
fn waiting_shell(command: &str) -> (App, u64, PaneId) {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run(command));
    let (new, _) = spawned(&a.update(key('y')));
    (a, turn, new)
}

fn probe(a: &mut App, pane: PaneId, after_ms: u64) -> Vec<Effect> {
    probe_at(a, pane, after_ms, LAUNCH)
}

fn probe_at(a: &mut App, pane: PaneId, after_ms: u64, folder: &str) -> Vec<Effect> {
    NOW_MS.with(|n| n.set(n.get() + after_ms));
    a.update(AppEvent::Run(
        pane,
        RunEvent::Probe {
            foreground: Some(true),
            cwd: Some(folder.into()),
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

// The "no new shell" question stays on the editor's pane: `y` cannot run
// there, and must not lose the call.
#[test]
fn y_keeps_the_question_while_the_editor_has_the_pane() {
    let (mut a, turn, _) = unready_shell();
    announce(&mut a, turn, 2, run("ls"));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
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
        assert_eq!(announce(&mut a, turn, 1, run("ls")), vec![], "case {at}");
        assert_eq!(
            a.approval_prompt(id2()).unwrap().keys,
            if at == 1 || at == 0 || at == 4 {
                NEW_SHELL_KEYS
            } else {
                NEW_SHELL_ALONE_KEYS
            },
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
    prompt_of(&mut a, new);
    let effects = probe(&mut a, new, 1_000);
    assert!(
        matches!(&effects[..], [Effect::AutoRun { target, bytes, .. }]
            if *target == new && bytes == b"\x1b[200~bun install\x1b[201~\r"),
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
        vec![decision(turn, 1, Decision::Denied(NO_PROMPT))]
    );
    assert_eq!(a.notice, Some(format!("Nothing was run: {NO_PROMPT}")));
    assert_eq!(a.run_probes(), vec![]);
}

// A shell with no sign that its line editor reads may be asking a question
// with a builtin `read`, or still working in its rc file.
#[test]
fn a_new_shell_that_only_printed_and_went_quiet_gets_nothing() {
    for printed in [&b"Update oh-my-zsh? [Y/n] "[..], b"Password: ", b"$ "] {
        let (mut a, _, new) = waiting_shell("ls");
        output(&mut a, new, printed);
        assert_eq!(probe(&mut a, new, 1_000), vec![], "{printed:?}");
    }
    let (mut a, _, new) = waiting_shell("ls");
    output(&mut a, new, PASTE_ON);
    output(&mut a, new, PASTE_OFF);
    assert_eq!(probe(&mut a, new, 1_000), vec![], "a command took over");
}

// Whatever the user sends to the new shell ends the call, also a key that
// leaves no half-typed line behind.
#[test]
fn any_input_in_the_new_shell_before_the_command_denies_the_call() {
    let inputs: [(&str, Input); 6] = [
        ("Enter", |a, _| drop(a.update(plain(KeyCode::Enter)))),
        ("Ctrl+C", |a, _| drop(a.update(ctrl('c')))),
        ("a line", |a, _| {
            a.update(key('l'));
            a.update(plain(KeyCode::Enter));
        }),
        ("paste", |a, _| {
            drop(a.update(AppEvent::Paste("ls\n".to_owned())))
        }),
        ("prefix literal", |a, _| {
            a.update(ctrl(' '));
            a.update(ctrl(' '));
        }),
        ("wheel", |a, pane| {
            output(a, pane, b"\x1b[?1000h\x1b[?1006h");
            let rect = (a.tiling().panes.iter())
                .find(|(id, _)| *id == pane)
                .unwrap()
                .1;
            let effects = a.update(AppEvent::Mouse(MouseEvent {
                kind: MouseEventKind::ScrollUp,
                column: rect.x + 1,
                row: rect.y + 1,
                modifiers: KeyModifiers::NONE,
            }));
            assert!(writes(&effects), "the wheel reaches the program");
        }),
    ];
    for (name, input) in inputs {
        let (mut a, turn, new) = waiting_shell("ls");
        a.config.mouse = true;
        a.set_focus(new);
        input(&mut a, new);
        output(&mut a, new, PASTE_ON);
        assert_eq!(
            probe(&mut a, new, 1_000),
            vec![decision(turn, 1, Decision::Denied(SHELL_USED))],
            "{name}"
        );
        assert_eq!(a.run_probes(), vec![], "{name}: for good");
    }
}

/// The command that waits for the new shell `pane`, asked to compare the
/// folder it is in with the one the question showed.
fn compared(effects: &[Effect], pane: PaneId) -> (CallId, PathBuf, PathBuf) {
    let [
        Effect::CompareFolders {
            target,
            call,
            found,
            shown,
        },
    ] = effects
    else {
        panic!("{effects:?}");
    };
    assert_eq!(*target, pane);
    (*call, found.clone(), shown.clone())
}

fn answer(a: &mut App, pane: PaneId, call: CallId, found: &str, same: bool) -> Vec<Effect> {
    a.update(AppEvent::Run(
        pane,
        RunEvent::Folders {
            call,
            found: found.into(),
            same,
        },
    ))
}

#[test]
fn a_new_shell_that_went_to_another_folder_runs_nothing() {
    let (mut a, turn, new) = waiting_shell("ls");
    prompt_of(&mut a, new);
    let effects = probe_at(&mut a, new, 1_000, "/elsewhere");
    let (call, found, shown) = compared(&effects, new);
    assert_eq!((found, shown), ("/elsewhere".into(), PathBuf::from(LAUNCH)));
    assert_eq!(
        answer(&mut a, new, call, "/elsewhere", false),
        vec![decision(turn, 1, Decision::Denied(MOVED_FOLDER))]
    );
    assert_eq!(
        a.notice.as_deref(),
        Some("Nothing was run: the new shell is in /elsewhere, not in the folder shown")
    );
}

#[test]
fn the_folder_a_new_shell_went_to_is_said_with_what_would_not_show() {
    let (mut a, _, new) = waiting_shell("ls");
    prompt_of(&mut a, new);
    let found = "/else\u{202e}where";
    let (call, ..) = compared(&probe_at(&mut a, new, 1_000, found), new);
    answer(&mut a, new, call, found, false);
    assert_eq!(
        a.notice.as_deref(),
        Some("Nothing was run: the new shell is in /else⟨U+202E⟩where, not in the folder shown")
    );
}

// The chat's folder may be written through a link; the shell reports the real
// one. Only the runtime reads the disk to tell.
#[test]
fn folders_that_read_differently_run_once_they_are_found_to_be_one() {
    let (mut a, _, new) = waiting_shell("ls");
    prompt_of(&mut a, new);
    let (call, ..) = compared(&probe_at(&mut a, new, 1_000, "/real"), new);
    assert_eq!(probe_at(&mut a, new, 100, "/real"), vec![], "asked once");
    assert_eq!(answer(&mut a, new, call, "/real", true), vec![]);
    let effects = probe_at(&mut a, new, 100, "/real");
    assert!(
        matches!(effects[..], [Effect::AutoRun { .. }]),
        "{effects:?}"
    );
}

// A stalled mount: the answer never comes.
#[test]
fn folders_that_cannot_be_compared_in_time_run_nothing() {
    let (mut a, turn, new) = waiting_shell("ls");
    prompt_of(&mut a, new);
    let (call, ..) = compared(&probe_at(&mut a, new, 1_000, "/real"), new);
    assert_eq!(
        probe_at(&mut a, new, 6_000, "/real"),
        vec![decision(turn, 1, Decision::Denied(UNCHECKED_FOLDER))]
    );
    assert_eq!(
        a.notice,
        Some(format!("Nothing was run: {UNCHECKED_FOLDER}"))
    );
    assert_eq!(answer(&mut a, new, call, "/real", true), vec![], "late");
}

/// A command whose new shell printed, went quiet and never turned bracketed
/// paste on: `sh`, or an rc file asking with `read`.
fn unready_shell() -> (App, u64, PaneId) {
    let (mut a, turn, new) = waiting_shell("ls");
    output(&mut a, new, b"$ ");
    assert_eq!(
        probe(&mut a, new, 16_000),
        vec![decision(turn, 1, Decision::Denied(NO_PASTE_SEEN))]
    );
    assert_eq!(a.notice, Some(format!("Nothing was run: {NO_PASTE_SEEN}")));
    (a, turn, new)
}

// Its `read` may still be waiting: a command must not go there by itself.
#[test]
fn the_unready_shell_is_not_where_the_next_command_goes() {
    let (mut a, turn, new) = unready_shell();
    announce(&mut a, turn, 2, run("ls"));
    assert_eq!(chat_of(&a).run_target(), Some(PaneId::FIRST));
    a.update(key('p'));
    assert_eq!(chat_of(&a).run_target(), Some(new), "`p` still picks it");
}

#[test]
fn no_second_shell_is_offered_while_one_showed_no_bracketed_paste() {
    let (mut a, turn, new) = unready_shell();
    assert_eq!(announce(&mut a, turn, 2, run("ls")), vec![]);
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(!prompt.target.contains("new shell"), "{prompt:?}");
    let number = a.pane_number(new);
    // First, so that a narrow card does not cut it off.
    assert_eq!(
        why(&a),
        format!(
            "pane {number} showed no bracketed paste: no new shell; pane 1 runs a full-screen app"
        )
    );
    a.update(key('y'));
    assert_eq!(a.panes.len(), 3, "nothing more was opened");
}

#[test]
fn a_shell_that_turns_bracketed_paste_on_later_is_used() {
    let (mut a, turn, new) = unready_shell();
    // The question of its rc file was answered and the prompt came.
    prompt_of(&mut a, new);
    a.set_focus(PaneId::FIRST);
    a.set_focus(id2());
    let effects = announce(&mut a, turn, 2, run("ls"));
    probed(&mut a, &effects, true);
    assert_eq!(chat_of(&a).run_target(), Some(new));
}

#[test]
fn closing_the_unready_shell_brings_the_offer_back() {
    let (mut a, turn, new) = unready_shell();
    a.update(AppEvent::Pty(new, PtyEvent::Exited));
    announce(&mut a, turn, 2, run("ls"));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.contains("new shell"), "{prompt:?}");
}

// A shell that had it on is busy, not one without it.
#[test]
fn a_busy_new_shell_is_not_taken_for_one_without_bracketed_paste() {
    let (mut a, turn, new) = waiting_shell("ls");
    output(&mut a, new, PASTE_ON);
    output(&mut a, new, PASTE_OFF);
    assert_eq!(
        probe(&mut a, new, 16_000),
        vec![decision(turn, 1, Decision::Denied(NO_PROMPT))]
    );
    // The user went back to the editor.
    a.set_focus(PaneId::FIRST);
    a.set_focus(id2());
    announce(&mut a, turn, 2, run("ls"));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.contains("new shell"), "{prompt:?}");
}

// What would make `y` type a command in a shell that is there makes it type it
// in the new one, as the question says.
#[test]
fn the_new_shell_types_what_the_question_said_it_would_type() {
    let cases: [(&str, Setup, &str); 3] = [
        ("echo caf\u{e9}", |a| a.utf8_locale = false, NON_UTF8),
        ("echo a\necho b", |_| {}, MULTI_LINE),
        ("ls", |a| a.cwd_readable = false, NO_CWD),
    ];
    for (command, setup, why) in cases {
        let (mut a, turn) = one_busy_shell(200, 40);
        setup(&mut a);
        announce(&mut a, turn, 1, run(command));
        let prompt = a.approval_prompt(id2()).unwrap();
        assert!(
            prompt.target.starts_with("type in a new shell pane ("),
            "{prompt:?}"
        );
        assert!(prompt.why.unwrap().contains(why), "{command:?}");
        let (new, _) = spawned(&a.update(key('y')));
        prompt_of(&mut a, new);
        let effects = probe(&mut a, new, 1_000);
        assert!(
            matches!(&effects[..], [Effect::WritePty(pane, bytes), last]
                if *pane == new && !bytes.ends_with(b"\r")
                    && *last == decision(turn, 1, Decision::SentNotRun(why))),
            "{command:?}: {effects:?}"
        );
    }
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
fn n_opens_nothing() {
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
fn p_never_leaves_the_offer_for_a_pane_that_takes_no_command() {
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    assert_eq!(a.approval_prompt(id2()).unwrap().keys, NEW_SHELL_ALONE_KEYS);
    a.update(key('p'));
    assert_eq!(chat_of(&a).run_target(), None);
    assert!(a.notice.is_some(), "a key never does nothing in silence");
    spawned(&a.update(key('y')));
}

#[test]
fn p_goes_round_the_panes_that_take_the_command_and_back_to_the_offer() {
    let (mut a, turn, second) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, false);
    assert_eq!(a.approval_prompt(id2()).unwrap().keys, NEW_SHELL_KEYS);
    // Never pane 1, which runs the full-screen app.
    for stop in [Some(second), None, Some(second), None] {
        NOW_MS.with(|n| n.set(n.get() + 1_000));
        a.update(key('p'));
        assert_eq!(chat_of(&a).run_target(), stop);
    }
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.contains("a new shell pane"), "{prompt:?}");
}

#[test]
fn an_ask_that_came_with_the_board_open_offers_the_shell_once_it_closes() {
    let (mut a, turn) = one_busy_shell(200, 40);
    a.open_board();
    announce(&mut a, turn, 1, run("ls"));
    assert_eq!(a.panes.len(), 2);
    close_board(&mut a);
    assert!(a.board().is_none());
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(
        prompt.target.starts_with("run in a new shell pane ("),
        "{prompt:?}"
    );
    a.set_focus(id2());
    spawned(&a.update(key('y')));
}

// The folder the offered shell opens in is part of what `y` approves: what
// cannot be seen in its name is written out, as in every other run question.
#[test]
fn the_offer_writes_out_what_cannot_be_seen_in_the_folder() {
    let (mut a, turn) = one_busy_shell(200, 40);
    let chat = a.panes.get_mut(&id2()).and_then(PaneState::chat_mut);
    chat.unwrap().adopt_resolved("/w/a\u{202e}b".into());
    announce(&mut a, turn, 1, run("ls"));
    let target = a.approval_prompt(id2()).unwrap().target;
    assert_eq!(target, "run in a new shell pane (/w/a⟨U+202E⟩b)");
}

// Only the scripts of a `run_command` may take the whole pane: the questions
// of a command for a pane, moved or offering a shell, and the resume confirm
// keep the usual rows.
#[test]
fn moved_and_offered_questions_and_the_resume_confirm_keep_the_row_cap() {
    let (mut a, turn, second) = two_shells();
    let effects = announce(&mut a, turn, 1, run("ls"));
    probed(&mut a, &effects, true);
    assert_eq!(chat_of(&a).run_target(), Some(second));
    assert!(!a.approval_prompt(id2()).unwrap().whole_command);
    let (mut a, turn) = one_busy_shell(200, 40);
    announce(&mut a, turn, 1, run("ls"));
    let offer = a.approval_prompt(id2()).unwrap();
    assert_eq!(offer.keys, NEW_SHELL_ALONE_KEYS);
    assert!(!offer.whole_command);
    assert!(!crate::core::ai::chat::approval::resume_prompt(true).whole_command);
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

// Once the user writes in it, its question is theirs to see: it is a shell
// like any other again.
#[test]
fn input_of_the_user_makes_the_unready_shell_the_default_again() {
    let inputs: [Input; 2] = [
        |a, pane| {
            a.set_focus(pane);
            a.update(key('x'));
        },
        |a, pane| {
            a.set_focus(pane);
            a.mark_dirty(pane);
        },
    ];
    for (n, input) in inputs.into_iter().enumerate() {
        let (mut a, turn, new) = unready_shell();
        input(&mut a, new);
        a.set_focus(id2());
        announce(&mut a, turn, 2, run("ls"));
        assert_eq!(chat_of(&a).run_target(), Some(new), "input {n}");
    }
}

#[test]
fn an_unready_shell_of_another_tab_does_not_hold_back_the_offer() {
    let (mut a, turn) = one_busy_shell(200, 40);
    press(&mut a, "tn");
    let other = a.focused();
    a.panes.get_mut(&other).unwrap().pty_mut().unwrap().unready = true;
    announce(&mut a, turn, 1, run("ls"));
    let prompt = a.approval_prompt(id2()).unwrap();
    assert!(prompt.target.contains("new shell"), "{prompt:?}");
}

// Behind the board a refused write in the new shell asks again.
#[test]
fn a_new_shell_question_reopened_after_a_refused_write_is_rechecked() {
    let (mut a, turn, new) = waiting_shell("ls");
    a.open_board();
    prompt_of(&mut a, new);
    probe(&mut a, new, 0);
    let effects = probe(&mut a, new, 1_000);
    assert!(
        matches!(effects[..], [Effect::AutoRun { .. }]),
        "{effects:?} of turn {turn}"
    );
    a.update(AppEvent::Run(
        new,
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
    output(&mut a, new, PASTE_OFF);
    NOW_MS.with(|n| n.set(n.get() + 5_000));
    assert_eq!(a.update(key('y')), vec![]);
    assert!(pending(&a).is_some());
}
