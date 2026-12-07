//! The local project memory in a chat view (chat-memory-local S1a): the load
//! at project entry, the config switch and one visible line per outcome.

use super::chat_notes::{CWD, ai, systems, type_text};
use super::*;
use crate::core::ai::{
    EngineState, Status,
    chat::prompts::Resolved,
    memory::local::{
        gitignore::GitignoreOutcome,
        note::{LocalNote, NewNote, Origin},
        port::{Failure, LocalCmd, LocalReply, Root},
    },
};

fn chat_id() -> PaneId {
    id2()
}

/// An app whose chat engine is ready, with a chat opened from `/srv/app`.
/// Engram stays off: the local memory does not depend on it.
fn opened(local: bool) -> (App, Vec<Effect>) {
    let mut config = ai(false);
    config.memory.local = local;
    let mut a = launched(80, 25).with_ai(config);
    a.update(cwd_event(CWD));
    a.update(AppEvent::EnginesDetected(Detection {
        engines: vec![EngineState {
            binary: None,
            id: "ollama",
            status: Status::Available,
            models: vec!["llama3:8b".to_owned()],
            version: None,
            model_labels: Vec::new(),
            diagnostics: Default::default(),
        }],
        ..Default::default()
    }));
    let effects = press(&mut a, "c");
    a.update(AppEvent::PromptReady(
        chat_id(),
        Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    (a, effects)
}

fn local_cmds(effects: &[Effect]) -> Vec<LocalCmd> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::LocalMemory(cmd) => Some(cmd.clone()),
            _ => None,
        })
        .collect()
}

fn loaded(epoch: u32, root: bool, foreign: usize, unreadable: usize) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Loaded {
        pane: chat_id(),
        epoch,
        root: root.then(|| Root {
            store: "/srv/app".into(),
            area: ".".into(),
        }),
        notes: Vec::new(),
        foreign,
        unreadable,
        newer: 0,
        capped: 0,
        ledger: None,
        nonce: String::new(),
        weak_nonce: false,
    })
}

/// A load of the project with `notes`, under the nonce `abc123`.
fn loaded_with(notes: Vec<LocalNote>, foreign: usize) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Loaded {
        pane: chat_id(),
        epoch: 0,
        root: Some(Root {
            store: "/srv/app".into(),
            area: ".".into(),
        }),
        notes,
        foreign,
        unreadable: 0,
        newer: 0,
        capped: 0,
        ledger: None,
        nonce: "abc123".into(),
        weak_nonce: false,
    })
}

fn summary_note() -> LocalNote {
    let new = NewNote::new("decision", ".", "We chose Axum.", Origin::Summary).unwrap();
    LocalNote::from_new(new, "n-1".into(), "m-1".into(), 1_700_000_000)
}

/// Types `text` and returns the memory the turn carries.
fn memory_of_turn(a: &mut App, text: &str) -> Option<String> {
    type_text(a, text);
    match a
        .update(AppEvent::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )))
        .as_slice()
    {
        [Effect::ChatSend { request, .. }, ..] => request.memory.clone(),
        other => panic!("expected a ChatSend, got {other:?}"),
    }
}

#[test]
fn the_notes_of_a_load_reach_the_next_turn_as_a_block_with_the_nonce_of_that_load() {
    let (mut a, _) = opened(true);
    a.update(loaded_with(vec![summary_note()], 0));
    let memory = memory_of_turn(&mut a, "what did we decide?").expect("a block");
    assert!(memory.contains("source=\"lzr\" id=\"abc123\""), "{memory}");
    assert!(memory.contains("We chose Axum."));
}

#[test]
fn notes_from_others_are_said_once_and_never_injected() {
    let (mut a, _) = opened(true);
    a.update(loaded_with(Vec::new(), 3));
    let line = "memory: 3 notes from others ignored (not created on this machine)";
    assert_eq!(systems(&a), [line]);
    assert_eq!(memory_of_turn(&mut a, "hi"), None);
    assert_eq!(systems(&a), [line], "not repeated by the turn");
}

#[test]
fn with_the_local_switch_off_nothing_is_injected() {
    let (mut a, _) = opened(true);
    a.update(loaded_with(vec![summary_note()], 0));
    a.ai.memory.local = false;
    assert_eq!(memory_of_turn(&mut a, "what did we decide?"), None);
}

#[test]
fn opening_a_chat_loads_the_local_memory_without_engram() {
    let (_, effects) = opened(true);
    assert_eq!(
        local_cmds(&effects),
        [LocalCmd::Load {
            pane: chat_id(),
            epoch: 0,
            cwd: CWD.into()
        }]
    );
}

#[test]
fn with_the_local_switch_off_nothing_is_asked() {
    let (_, effects) = opened(false);
    assert_eq!(local_cmds(&effects), []);
}

#[test]
fn every_outcome_of_a_load_is_a_visible_system_line() {
    let (mut a, _) = opened(true);
    assert_eq!(a.update(loaded(0, true, 5, 2)), vec![]);
    assert_eq!(
        systems(&a),
        [
            "memory: 5 notes from others ignored (not created on this machine)",
            "memory: skipped 2 unreadable notes in .lzr/",
        ]
    );
    assert!(a.take_dirty());
}

#[test]
fn a_folder_without_git_says_so() {
    let (mut a, _) = opened(true);
    a.update(loaded(0, false, 0, 0));
    assert_eq!(
        systems(&a),
        ["memory: no git repository here; nothing is remembered for this folder"]
    );
}

#[test]
fn a_clean_load_adds_no_line() {
    let (mut a, _) = opened(true);
    a.update(loaded(0, true, 0, 0));
    assert_eq!(systems(&a), Vec::<String>::new());
}

#[test]
fn a_load_for_another_epoch_or_a_closed_pane_is_ignored() {
    let (mut a, _) = opened(true);
    a.update(loaded(9, true, 5, 0));
    assert_eq!(systems(&a), Vec::<String>::new());
    let gone = AppEvent::LocalMemory(LocalReply::Failed {
        pane: PaneId::FIRST,
        failure: Failure::Io("x".into()),
    });
    assert_eq!(a.update(gone), vec![]);
}

#[test]
fn a_save_outcome_shows_its_lines_and_never_reaches_the_model() {
    let (mut a, _) = opened(true);
    a.update(AppEvent::LocalMemory(LocalReply::Saved {
        pane: chat_id(),
        id: "n-1".into(),
        cut: false,
        gitignore: Some(GitignoreOutcome::Added),
        notice: None,
    }));
    a.update(AppEvent::LocalMemory(LocalReply::Failed {
        pane: chat_id(),
        failure: Failure::ReadOnly("/srv/app".into()),
    }));
    assert_eq!(
        systems(&a),
        [
            "memory: saved to .lzr/ in this project",
            "added .lzr/ to .gitignore (remove the entry to share memory through git)",
            "memory not saved: /srv/app is read-only",
        ]
    );
}

#[test]
fn a_chat_without_a_folder_says_there_is_no_git_project() {
    let mut a = launched(80, 25).with_ai(ai(false));
    a.open_chat(None);
    assert_eq!(a.begin_local_memory(chat_id()), vec![]);
    assert_eq!(
        systems(&a),
        ["memory: no git repository here; nothing is remembered for this folder"]
    );
}

fn failed(failure: Failure) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Failed {
        pane: chat_id(),
        failure,
    })
}

#[test]
fn a_save_notice_is_a_visible_line() {
    let (mut a, _) = opened(true);
    a.update(AppEvent::LocalMemory(LocalReply::Saved {
        pane: chat_id(),
        id: "n-1".into(),
        cut: false,
        gitignore: None,
        notice: Some("memory: the machine id was made again".into()),
    }));
    assert_eq!(
        systems(&a),
        [
            "memory: saved to .lzr/ in this project",
            "memory: the machine id was made again"
        ]
    );
    assert!(a.take_dirty());
}

#[test]
fn a_thread_that_cannot_start_or_died_says_so() {
    let (mut a, _) = opened(true);
    a.update(failed(Failure::Unavailable(
        "the memory thread stopped".into(),
    )));
    a.update(failed(Failure::Unavailable(
        "an internal error stopped this command".into(),
    )));
    assert_eq!(
        systems(&a),
        [
            "memory: not available (the memory thread stopped); notes are not read or saved",
            "memory: not available (an internal error stopped this command); notes are not read or saved",
        ]
    );
    assert!(a.take_dirty());
}

#[test]
fn a_write_failure_says_the_notes_are_not_saved() {
    let (mut a, _) = opened(true);
    a.update(failed(Failure::Io("disk full".into())));
    assert_eq!(
        systems(&a),
        ["memory: cannot write .lzr/ (disk full); notes from this chat are not saved"]
    );
}

#[test]
fn a_failure_for_a_closed_pane_is_dropped_without_a_redraw() {
    let (mut a, _) = opened(true);
    a.take_dirty();
    let gone = AppEvent::LocalMemory(LocalReply::Failed {
        pane: PaneId::FIRST,
        failure: Failure::Unavailable("x".into()),
    });
    a.update(gone);
    assert!(!a.take_dirty());
}

#[test]
fn a_load_that_hit_the_note_cap_says_how_many_were_not_read() {
    let (mut a, _) = opened(true);
    a.update(AppEvent::LocalMemory(LocalReply::Loaded {
        pane: chat_id(),
        epoch: 0,
        root: Some(Root {
            store: "/srv/app".into(),
            area: ".".into(),
        }),
        notes: Vec::new(),
        foreign: 0,
        unreadable: 0,
        newer: 0,
        capped: 3,
        ledger: None,
        nonce: String::new(),
        weak_nonce: false,
    }));
    assert_eq!(
        systems(&a),
        ["memory: only the first 5000 notes in .lzr/ were read; 3 more were left out"]
    );
}

#[test]
fn a_dead_thread_says_so_once_however_many_loads_it_fails() {
    let (mut a, _) = opened(true);
    let dead = || failed(Failure::Unavailable("the memory thread stopped".into()));
    a.update(dead());
    a.update(dead());
    assert_eq!(systems(&a).len(), 1);
    a.update(failed(Failure::Unavailable("another reason".into())));
    assert_eq!(systems(&a).len(), 2);
}
