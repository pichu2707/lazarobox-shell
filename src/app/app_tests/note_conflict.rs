//! Spec (#926): a model note that contradicts a saved one is not saved until
//! the user says yes. The model waits for the answer, a duplicate is skipped,
//! a pinned note needs a second, named confirmation, and a turn that ends
//! with the question open changes nothing.

use super::chat_history::systems;
use super::model_note::{answered, ask, root, written};
use super::tool_approval::{announce_now, chat, live, result};
use super::*;
use crate::app::run::JUST_OPENED;
use crate::core::ai::{
    chat::{
        approval::ApprovalAsk,
        engine::{CallId, Finish, NoteAnswer, StreamEvent, ToolStatus},
    },
    memory::{
        kind::MemKind,
        local::{
            note::{LocalNote, NewNote, Origin},
            port::{LocalCmd, LocalReply, ModelCall, Replace},
        },
    },
    tools::memory_note::{DUPLICATE, KEPT, MemoryNote, REPLACED},
};

const OLD: &str = "n-old1";

fn saved_note(pinned: bool) -> LocalNote {
    let new = NewNote::new(
        "decision",
        "src",
        "use Axum for the http server",
        Origin::Model,
    );
    let mut n = LocalNote::from_new(new.unwrap(), OLD.into(), "m-1".into(), 1_700_000_000);
    n.pinned = pinned;
    n
}

/// A chat with a project and one saved note, and a turn in flight.
fn holding(pinned: bool) -> (App, u64) {
    let (mut a, turn) = live();
    a.update(AppEvent::LocalMemory(LocalReply::Loaded {
        pane: id2(),
        epoch: 0,
        root: Some(root()),
        notes: vec![saved_note(pinned)],
        foreign: 0,
        unreadable: 0,
        newer: 0,
        capped: 0,
        ledger: None,
        nonce: "abc123".into(),
        weak_nonce: false,
        others: Default::default(),
    }));
    (a, turn)
}

fn contradiction() -> MemoryNote {
    MemoryNote {
        kind: MemKind::Decision,
        area: "src".into(),
        text: "use Actix for the http server".into(),
        refs: Vec::new(),
    }
}

fn prompt(a: &App) -> String {
    a.chat_guidance(id2()).unwrap_or_default()
}

fn remember_cmd(effects: &[Effect]) -> Option<(NewNote, ModelCall, Option<Replace>)> {
    effects.iter().find_map(|e| match e {
        Effect::LocalMemory(LocalCmd::Remember {
            note,
            call,
            replace,
            ..
        }) => Some((note.clone(), *call, replace.clone())),
        _ => None,
    })
}

#[test]
fn a_contradicting_note_waits_for_the_user_and_the_model_waits_too() {
    let (mut a, turn) = holding(false);
    let effects = ask(&mut a, turn, 1, contradiction());
    assert_eq!(
        effects,
        Vec::new(),
        "nothing is saved and nothing is answered"
    );
    let text = prompt(&a);
    assert!(
        text.contains(OLD) && text.contains("y replaces") && text.contains("n keeps"),
        "{text}"
    );
    assert_eq!(chat(&a, id2()).local_notes().len(), 1);
}

#[test]
fn a_note_that_waits_for_the_user_does_not_run() {
    let (mut a, turn) = holding(false);
    let call = StreamEvent::ToolCall {
        id: CallId(1),
        name: "memory_note".into(),
        summary: String::new(),
        approval: Some(Box::new(ApprovalAsk::MemoryNote(contradiction()))),
        restored: Vec::new(),
        server: None,
    };
    a.update(AppEvent::Chat(id2(), turn, call));
    assert!(prompt(&a).contains("y replaces"));
    assert_eq!(chat(&a, id2()).tool_uses(None), []);
    // Once answered the note is being written, and only from then on.
    NOW_MS.with(|n| n.set(n.get() + 60_000));
    a.update(key('y'));
    assert!(chat(&a, id2()).tool_uses(None)[0].running);
    NOW_MS.with(|n| n.set(n.get() + 3_000));
    let tile = a.board_tiles().remove(0);
    let using = Some(("memory_note".to_owned(), Duration::from_secs(3)));
    assert_eq!(tile.using, using);
}

#[test]
fn yes_saves_the_new_note_as_a_replacement_and_says_so() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    let effects = a.update(key('y'));
    let (new, call, replace) = remember_cmd(&effects).expect("a save");
    assert_eq!(new.text, "use Actix for the http server");
    assert_eq!((call.turn, call.call), (turn, CallId(1)));
    assert_eq!(
        replace,
        Some(Replace {
            id: OLD.into(),
            confirmed_pinned: false
        })
    );
    assert_eq!(prompt(&a), "", "the question is closed");
    let reply = AppEvent::LocalMemory(LocalReply::Remembered {
        pane: id2(),
        call,
        store: "/srv/app".into(),
        note: written("use Actix for the http server"),
        replaced: Some(OLD.into()),
        gitignore: None,
        notice: None,
    });
    let effects = a.update(reply);
    assert_eq!(
        effects,
        vec![answered(turn, 1, NoteAnswer::Saved("n-ab12".into()))]
    );
    let lines = systems(chat(&a, id2()));
    assert!(
        lines.contains(&"memory: replaced n-old1 with n-ab12".to_owned()),
        "{lines:?}"
    );
    let ids: Vec<_> = chat(&a, id2())
        .local_notes()
        .iter()
        .map(|l| l.note.id.clone())
        .collect();
    assert_eq!(ids, ["n-ab12"], "the old note is not used any more");
}

#[test]
fn no_keeps_the_old_note_drops_the_new_one_and_tells_the_model() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    let effects = a.update(key('n'));
    assert_eq!(effects, vec![answered(turn, 1, NoteAnswer::Refused(KEPT))]);
    let lines = systems(chat(&a, id2()));
    assert!(
        lines.contains(&"memory: kept n-old1; the model's note was dropped".to_owned()),
        "{lines:?}"
    );
    assert_eq!(chat(&a, id2()).local_notes().len(), 1);
    assert_eq!(prompt(&a), "");
}

#[test]
fn a_duplicate_is_skipped_with_a_line_and_no_question() {
    let (mut a, turn) = holding(false);
    let mut same = contradiction();
    same.text = "use Axum for the http server".into();
    let effects = ask(&mut a, turn, 1, same);
    assert_eq!(
        effects,
        vec![answered(turn, 1, NoteAnswer::Refused(DUPLICATE))]
    );
    let lines = systems(chat(&a, id2()));
    assert!(
        lines.contains(&format!("memory: model {DUPLICATE}")),
        "{lines:?}"
    );
    assert_eq!(prompt(&a), "");
}

#[test]
fn a_pinned_note_needs_a_second_confirmation_that_names_it() {
    let (mut a, turn) = holding(true);
    ask(&mut a, turn, 1, contradiction());
    assert_eq!(
        remember_cmd(&a.update(key('y'))),
        None,
        "one yes is not enough"
    );
    let text = prompt(&a);
    assert!(text.contains(OLD) && text.contains("pinned"), "{text}");
    // The same key again at once would be a held key.
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let (_, _, replace) = remember_cmd(&a.update(key('y'))).expect("confirmed");
    assert_eq!(replace.map(|r| r.confirmed_pinned), Some(true));
}

#[test]
fn a_no_on_the_pinned_confirmation_keeps_the_note() {
    let (mut a, turn) = holding(true);
    ask(&mut a, turn, 1, contradiction());
    a.update(key('y'));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let effects = a.update(key('n'));
    assert_eq!(effects, vec![answered(turn, 1, NoteAnswer::Refused(KEPT))]);
}

#[test]
fn a_turn_that_ends_with_the_question_open_changes_nothing_and_says_so() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    a.update(AppEvent::Chat(id2(), turn, StreamEvent::Done(Finish::Stop)));
    assert_eq!(prompt(&a), "");
    let lines = systems(chat(&a, id2()));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("question about a note closed")),
        "{lines:?}"
    );
    assert_eq!(chat(&a, id2()).local_notes().len(), 1);
}

#[test]
fn a_failed_replacement_gives_the_slot_back_and_says_why() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    let (_, call, _) = remember_cmd(&a.update(key('y'))).unwrap();
    let effects = a.update(AppEvent::LocalMemory(LocalReply::RememberFailed {
        pane: id2(),
        call,
        failure: crate::core::ai::memory::local::port::Failure::Io("changed".into()),
    }));
    assert_eq!(effects.len(), 1);
    assert_eq!(chat(&a, id2()).local_notes().len(), 1);
    // Five more notes fit in the turn only if the slot came back.
    for call in 2..=6 {
        let fresh = MemoryNote {
            kind: MemKind::Bugfix,
            area: "src".into(),
            text: format!("fixed bug {call}"),
            refs: Vec::new(),
        };
        assert!(
            remember_cmd(&ask(&mut a, turn, call, fresh)).is_some(),
            "note {call}"
        );
    }
}

#[test]
fn a_cancelled_turn_closes_the_question_and_a_late_y_writes_nothing() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    a.update(super::chat_live::ctrl('c'));
    assert_eq!(prompt(&a), "");
    let lines = systems(chat(&a, id2()));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("question about a note closed")),
        "{lines:?}"
    );
    assert_eq!(remember_cmd(&a.update(key('y'))), None);
}

#[test]
fn a_denied_or_failed_result_of_the_call_closes_its_question() {
    for status in [ToolStatus::Denied, ToolStatus::Error] {
        let (mut a, turn) = holding(false);
        ask(&mut a, turn, 1, contradiction());
        result(&mut a, turn, 1, status);
        assert_eq!(prompt(&a), "", "{status:?}");
        assert_eq!(remember_cmd(&a.update(key('y'))), None);
        let lines = systems(chat(&a, id2()));
        assert!(
            lines
                .iter()
                .any(|l| l.contains("question about a note closed")),
            "{lines:?}"
        );
    }
}

#[test]
fn a_closed_chat_writes_nothing_for_its_question() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    a.remove_pane(id2());
    assert!(!a.panes.contains_key(&id2()));
    assert_eq!(remember_cmd(&a.update(key('y'))), None);
}

#[test]
fn a_key_typed_before_the_question_is_armed_answers_nothing() {
    let (mut a, turn) = holding(false);
    announce_now(&mut a, turn, 1, ApprovalAsk::MemoryNote(contradiction()));
    assert_eq!(remember_cmd(&a.update(key('y'))), None, "not armed yet");
    assert!(prompt(&a).contains(OLD));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert!(remember_cmd(&a.update(key('n'))).is_none());
    assert_eq!(prompt(&a), "", "armed: n answers");
}

#[test]
fn the_pinned_confirmation_is_armed_again() {
    let (mut a, turn) = holding(true);
    ask(&mut a, turn, 1, contradiction());
    a.update(key('y'));
    NOW_MS.with(|n| n.set(n.get() + 100));
    assert_eq!(remember_cmd(&a.update(key('n'))), None);
    assert!(prompt(&a).contains("pinned"), "{}", prompt(&a));
}

#[test]
fn a_second_question_about_a_note_just_replaced_is_closed_with_a_line() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    let mut other = contradiction();
    other.text = "use Rocket for the http server".into();
    ask(&mut a, turn, 2, other);
    let (_, call, _) = remember_cmd(&a.update(key('y'))).expect("first yes");
    let effects = a.update(AppEvent::LocalMemory(LocalReply::Remembered {
        pane: id2(),
        call,
        store: "/srv/app".into(),
        note: written("use Actix for the http server"),
        replaced: Some(OLD.into()),
        gitignore: None,
        notice: None,
    }));
    assert!(effects.contains(&answered(turn, 1, NoteAnswer::Saved("n-ab12".into()))));
    assert!(
        effects.contains(&answered(turn, 2, NoteAnswer::Refused(REPLACED))),
        "{effects:?}"
    );
    assert_eq!(prompt(&a), "");
    let lines = systems(chat(&a, id2()));
    assert!(
        lines.iter().any(|l| l.contains("replaced meanwhile")),
        "{lines:?}"
    );
}

#[test]
fn a_question_whose_turn_is_not_the_live_one_is_closed_and_never_written() {
    let (mut a, turn) = holding(false);
    let old = saved_note(false);
    let stale = ModelCall {
        turn: turn + 5,
        call: CallId(1),
    };
    let new = NewNote::new("decision", "src", "use Actix", Origin::Model).unwrap();
    let chat = a.focused_state_mut().chat_mut().unwrap();
    chat.hold_note_question((stale, root(), new), &old, std::time::Instant::now());
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    assert_eq!(remember_cmd(&a.update(key('y'))), None);
    assert_eq!(prompt(&a), "");
}

#[test]
fn an_early_answer_says_so_and_writes_nothing_also_after_the_first_pinned_yes() {
    let (mut a, turn) = holding(true);
    announce_now(&mut a, turn, 1, ApprovalAsk::MemoryNote(contradiction()));
    assert_eq!(remember_cmd(&a.update(key('y'))), None);
    assert_eq!(a.notice.as_deref(), Some(JUST_OPENED));
    a.notice = None;
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    a.update(key('y'));
    NOW_MS.with(|n| n.set(n.get() + 100));
    a.notice = None;
    assert_eq!(remember_cmd(&a.update(key('n'))), None);
    assert_eq!(a.notice.as_deref(), Some(JUST_OPENED));
    assert!(prompt(&a).contains("pinned"));
}

#[test]
fn a_stale_question_closes_and_lets_the_key_reach_the_composer() {
    let (mut a, turn) = holding(false);
    let old = saved_note(false);
    let stale = ModelCall {
        turn: turn + 5,
        call: CallId(1),
    };
    let new = NewNote::new("decision", "src", "use Actix", Origin::Model).unwrap();
    let chat = a.focused_state_mut().chat_mut().unwrap();
    chat.hold_note_question((stale, root(), new), &old, std::time::Instant::now());
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    a.update(key('x'));
    assert_eq!(prompt(&a), "");
    assert_eq!(chat_text(&a), "x");
}

#[test]
fn a_chat_cancelled_alone_closes_its_questions() {
    let (mut a, turn) = holding(false);
    ask(&mut a, turn, 1, contradiction());
    a.cancel_chat(id2());
    assert_eq!(prompt(&a), "");
}

fn chat_text(a: &App) -> String {
    chat(a, id2()).composer().text()
}
