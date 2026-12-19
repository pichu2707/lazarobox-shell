//! A model's `cd` that leaves the chat's folder (chat-folder-follow, S1/S8):
//! when the turn ends, the chat asks whether its folder moves there too, with
//! the same y/n confirmation as `/cd`. A `cd` into a subfolder, or one whose
//! real folder is not known, asks nothing.

use super::chat_live::{composer, type_text};
use super::run_pane_keys::system_lines;
use super::tool_approval::{announce, run, shell_output};
use super::tool_run::{chat_of, run_live};
use super::*;
use crate::app::RunEvent;
use crate::core::ai::chat::{
    approval::ApprovalAsk,
    engine::{CallId, Finish, StreamEvent},
    folder::{Probed, Purpose, Refusal, Verdict},
};

const SHELL: PaneId = PaneId::FIRST;
const OTHER: &str = "/home/u/Documents";

fn at(ms: u64) {
    NOW_MS.with(|n| n.set(ms));
}

fn now() -> u64 {
    NOW_MS.with(|n| n.get())
}

/// A chat in `run` mode whose model ran `command` in the shell pane, which
/// settled in `cwd` (read from the system, not from OSC 7).
fn ran(command: &str, cwd: &str) -> (App, u64, Vec<Effect>) {
    let (mut a, turn) = run_live();
    let effects = ran_on(&mut a, turn, 1, command, cwd);
    (a, turn, effects)
}

/// Call `call` of `turn` runs `command`, which settles in `cwd`.
fn ran_on(a: &mut App, turn: u64, call: u64, command: &str, cwd: &str) -> Vec<Effect> {
    announce(a, turn, call, run(command));
    a.update(AppEvent::Run(
        SHELL,
        RunEvent::Checked {
            call: CallId(call),
            cwd: "/launch".into(),
            cd_target: Some(cwd.into()),
        },
    ));
    let t0 = now();
    at(t0 + 10);
    shell_output(a, b"\r\n$ ");
    at(t0 + 400);
    let effects = a.update(AppEvent::Run(
        SHELL,
        RunEvent::Probe {
            foreground: Some(true),
            cwd: Some(cwd.into()),
            echo_off: None,
        },
    ));
    assert!(
        effects.iter().any(|e| matches!(e, Effect::RunDone { .. })),
        "{effects:?}"
    );
    effects
}

fn end_turn(a: &mut App, turn: u64) -> Vec<Effect> {
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)))
}

fn follow_probes(effects: &[Effect]) -> Vec<(PathBuf, Purpose)> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::ProbeFolder {
                pane,
                path,
                purpose,
            } if *pane == id2() => Some((path.clone(), *purpose)),
            _ => None,
        })
        .collect()
}

fn concrete(path: &str) -> Result<Probed, Refusal> {
    Ok(Probed {
        path: path.into(),
        verdict: Verdict::Concrete,
        drive: false,
        main_repo: None,
        project_root: None,
        policy: None,
    })
}

fn folder_ask(a: &App) -> Option<(String, PathBuf)> {
    match chat_of(a).approvals().pending().map(|p| p.ask().clone()) {
        Some(ApprovalAsk::Folder { from, to, .. }) => Some((from, to)),
        _ => None,
    }
}

fn folder_note(a: &App) -> Option<String> {
    match chat_of(a).approvals().pending().map(|p| p.ask().clone()) {
        Some(ApprovalAsk::Folder { note, .. }) => note,
        _ => None,
    }
}

/// The model's `cd` to `OTHER` ran and the turn ended: the folder ask is up.
fn asked() -> App {
    let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
    let effects = end_turn(&mut a, turn);
    let [(ref path, purpose)] = follow_probes(&effects)[..] else {
        panic!("expected one folder probe at the turn end, got {effects:?}");
    };
    assert_eq!(*path, PathBuf::from(OTHER));
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    super::chat_folder::delay_over(&mut a);
    a
}

// S1, L12: asked when the turn ends, not while the model answers.
#[test]
fn a_model_cd_out_of_the_folder_asks_only_when_the_turn_ends() {
    let (mut a, turn, effects) = ran(&format!("cd {OTHER}"), OTHER);
    assert_eq!(follow_probes(&effects), vec![], "not mid-turn");
    assert_eq!(folder_ask(&a), None, "not mid-turn");
    let effects = end_turn(&mut a, turn);
    assert_eq!(follow_probes(&effects).len(), 1, "{effects:?}");
    let a = asked();
    assert_eq!(
        folder_ask(&a),
        Some(("/launch".to_owned(), PathBuf::from(OTHER)))
    );
    assert_eq!(
        folder_note(&a).as_deref(),
        Some(crate::app::folder::FOLLOW_NOTE)
    );
    assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new("/launch")));
}

// S1: `y` moves the chat's folder, through the same last check as `/cd`.
#[test]
fn y_moves_the_chat_folder_to_the_pane_folder() {
    let mut a = asked();
    let effects = a.update(key('y'));
    let [(ref path, purpose @ Purpose::Confirm(_))] = follow_probes(&effects)[..] else {
        panic!("expected the confirm probe, got {effects:?}");
    };
    assert_eq!(*path, PathBuf::from(OTHER));
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new(OTHER)));
    assert_eq!(folder_ask(&a), None);
    assert!(
        system_lines(&a)
            .iter()
            .any(|l| l == &format!("folder changed: /launch -> {OTHER}")),
        "{:?}",
        system_lines(&a)
    );
}

// S1: `n` keeps the folder, and the same `cd` does not ask again.
#[test]
fn n_keeps_the_chat_folder_and_does_not_ask_again() {
    let mut a = asked();
    let effects = a.update(key('n'));
    assert_eq!(follow_probes(&effects), vec![]);
    assert_eq!(folder_ask(&a), None);
    assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new("/launch")));
    let turn = match super::chat_live::ask(&mut a, "next").as_slice() {
        [Effect::ChatSend { turn, .. }] => *turn,
        other => panic!("expected one ChatSend, got {other:?}"),
    };
    assert_eq!(follow_probes(&end_turn(&mut a, turn)), vec![]);
}

// S11, L12: a subfolder of the chat's folder asks nothing.
#[test]
fn a_model_cd_into_a_subfolder_asks_nothing() {
    let (mut a, turn, _) = ran("cd dev", "/launch/dev");
    assert_eq!(follow_probes(&end_turn(&mut a, turn)), vec![]);
    assert_eq!(folder_ask(&a), None);
}

// What the user was typing when the ask came is still there after `y`.
#[test]
fn moving_the_folder_keeps_the_composer_draft() {
    let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
    let effects = end_turn(&mut a, turn);
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("{effects:?}");
    };
    type_text(&mut a, "draft");
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    super::chat_folder::delay_over(&mut a);
    let effects = a.update(key('y'));
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("{effects:?}");
    };
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new(OTHER)));
    assert_eq!(composer(&a), "draft");
}

// The `/cd` that shares the flow still works as before.
#[test]
fn a_typed_cd_still_asks_and_moves() {
    let (mut a, turn) = run_live();
    end_turn(&mut a, turn);
    let effects = super::chat_live::ask(&mut a, &format!("/cd {OTHER}"));
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("{effects:?}");
    };
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    assert_eq!(
        folder_ask(&a),
        Some(("/launch".to_owned(), PathBuf::from(OTHER)))
    );
    assert_eq!(folder_note(&a), None, "a typed /cd carries no note");
}

fn refused(why: Refusal) -> Result<Probed, Refusal> {
    Err(why)
}

/// The turn ends and the follow probe it starts is answered with `result`.
fn end_and_answer(a: &mut App, turn: u64, result: Result<Probed, Refusal>) {
    let effects = end_turn(a, turn);
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("expected one folder probe at the turn end, got {effects:?}");
    };
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result,
    });
}

// S11: a later `cd` back inside the chat's folder drops the earlier one.
#[test]
fn a_cd_back_inside_drops_the_pending_one() {
    let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
    ran_on(&mut a, turn, 2, "cd /launch/dev", "/launch/dev");
    assert_eq!(follow_probes(&end_turn(&mut a, turn)), vec![]);
}

// A folder that only shares the name's start is not a subfolder.
#[test]
fn a_sibling_with_the_same_prefix_asks() {
    let (mut a, turn, _) = ran("cd /launchpad", "/launchpad");
    assert_eq!(follow_probes(&end_turn(&mut a, turn)).len(), 1);
}

// S4: a folder that cannot be the chat's asks nothing, says nothing and
// moves nothing.
#[test]
fn a_refused_folder_never_asks_or_moves() {
    let outside = Ok(Probed {
        path: OTHER.into(),
        verdict: Verdict::Outside,
        drive: false,
        main_repo: None,
        project_root: None,
        policy: None,
    });
    for result in [
        refused(Refusal::NotAllowed),
        refused(Refusal::NotFound),
        outside,
    ] {
        let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
        end_and_answer(&mut a, turn, result.clone());
        assert_eq!(folder_ask(&a), None, "{result:?}");
        assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new("/launch")));
        assert!(
            !system_lines(&a)
                .iter()
                .any(|l| l.contains("refused") || l.contains("not changed")),
            "{result:?}: {:?}",
            system_lines(&a)
        );
    }
}

// S1: `y` moves only when the last check finds the same folder; the line
// does not speak of a `/cd` the user never typed.
#[test]
fn y_on_a_folder_that_changed_since_does_not_move() {
    let mut a = asked();
    let effects = a.update(key('y'));
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("{effects:?}");
    };
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete("/home/u/Else"),
    });
    assert_eq!(chat_of(&a).origin_cwd(), Some(Path::new("/launch")));
    assert!(
        system_lines(&a)
            .iter()
            .any(|l| l == "folder not changed: folder changed since it was checked"),
        "{:?}",
        system_lines(&a)
    );
}

// S8, L12: a queued message goes first; the ask comes at the end of that
// turn, once.
#[test]
fn a_queued_message_defers_the_ask_to_the_next_turn_end() {
    let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
    type_text(&mut a, "next");
    a.update(super::chat_live::plain(KeyCode::Enter));
    let effects = end_turn(&mut a, turn);
    let next = effects
        .iter()
        .find_map(|e| match e {
            Effect::ChatSend { turn, .. } => Some(*turn),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the queued text goes: {effects:?}"));
    assert_eq!(follow_probes(&effects), vec![]);
    end_and_answer(&mut a, next, concrete(OTHER));
    assert_eq!(
        folder_ask(&a),
        Some(("/launch".to_owned(), PathBuf::from(OTHER)))
    );
}

// A chat that got busy between the turn end and the probe's answer asks at
// the next turn end instead of losing the ask.
#[test]
fn a_chat_busy_when_the_probe_answers_asks_at_the_next_turn_end() {
    let (mut a, turn, _) = ran(&format!("cd {OTHER}"), OTHER);
    let effects = end_turn(&mut a, turn);
    let [(_, purpose)] = follow_probes(&effects)[..] else {
        panic!("{effects:?}");
    };
    let next = match super::chat_live::ask(&mut a, "quick").as_slice() {
        [Effect::ChatSend { turn, .. }] => *turn,
        other => panic!("expected one ChatSend, got {other:?}"),
    };
    a.update(AppEvent::FolderProbed {
        pane: id2(),
        purpose,
        result: concrete(OTHER),
    });
    assert_eq!(folder_ask(&a), None, "not while the model answers");
    end_and_answer(&mut a, next, concrete(OTHER));
    assert_eq!(
        folder_ask(&a),
        Some(("/launch".to_owned(), PathBuf::from(OTHER)))
    );
}

// A closed chat leaves nothing behind.
#[test]
fn closing_the_chat_drops_its_follow() {
    let (mut a, _, _) = ran(&format!("cd {OTHER}"), OTHER);
    assert!(a.follow_folders.contains_key(&id2()));
    a.remove_pane(id2());
    assert!(!a.follow_folders.contains_key(&id2()));
}
