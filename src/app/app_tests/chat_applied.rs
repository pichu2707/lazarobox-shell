//! `/applied` (chat-write-grant D13): the read-only list of the batches
//! applied without review in this conversation, newest first, and the
//! document of each. It is a user command: no message, no request, no write.

use super::chat_history::*;
use super::*;
use crate::core::ai::chat::{
    applied::{NONE_APPLIED, READ_ONLY},
    approval::{ApprovalAsk, Origin},
    engine::{CallId, ToolStatus},
    review_view::testing::review_of,
};
use crate::core::ai::config::ApprovalMode;

fn chat_mut(a: &mut App) -> &mut ChatState {
    a.panes
        .get_mut(&chat_id())
        .and_then(PaneState::chat_mut)
        .unwrap()
}

/// Applies `files` as call `call` of a grant held in turn 1.
fn apply(a: &mut App, call: u64, files: &[(&str, &str, bool)]) {
    let c = chat_mut(a);
    if c.auto_apply() != crate::core::ai::chat::auto_apply::AutoApply::On {
        c.set_approval_mode(ApprovalMode::Run);
        c.give_auto_apply(1, CallId(1));
        c.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    }
    c.start_auto_apply(1, CallId(call), review_of(files));
    c.auto_apply_over(1, CallId(call), ToolStatus::Ok, "applied");
}

fn plain_key(k: KeyCode) -> KeyEvent {
    KeyEvent::new(k, KeyModifiers::NONE)
}

/// A key press and its release, so the next press is not read as held.
fn tap(a: &mut App, key: KeyCode) -> Vec<Effect> {
    let effects = a.update(plain(key));
    a.update(AppEvent::Key(KeyEvent::new_with_kind(
        key,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    )));
    effects
}

fn open(a: &mut App) {
    ask(a, "/applied");
    a.update(AppEvent::Key(KeyEvent::new_with_kind(
        KeyCode::Enter,
        KeyModifiers::NONE,
        KeyEventKind::Release,
    )));
}

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. }))
        .count()
}

fn said(a: &App, text: &str) -> bool {
    systems(chat_of(a)).iter().any(|l| l == text)
}

fn shown(a: &App) -> bool {
    chat_of(a).applied_view().is_some()
}

#[test]
fn with_nothing_applied_it_says_so_and_opens_nothing() {
    let mut a = conversation();
    let before = chat_of(&a).messages().count();
    let effects = ask(&mut a, "/applied");
    assert!(effects.is_empty(), "{effects:?}");
    assert!(said(&a, NONE_APPLIED));
    assert!(!shown(&a));
    assert_eq!(chat_of(&a).messages().count(), before);
    assert_eq!(chat_of(&a).composer().text(), "");
}

#[test]
fn it_lists_newest_first_and_opens_no_message_nor_request() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    apply(&mut a, 3, &[("second.txt", "x\n", false)]);
    let before = chat_of(&a).messages().count();
    let effects = ask(&mut a, "/applied");
    assert_eq!(sends(&effects), 0);
    assert_eq!(chat_of(&a).messages().count(), before);
    let view = chat_of(&a).applied_view().expect("the list is open");
    assert_eq!(view.selected(), 0);
    let lines: Vec<&str> = chat_of(&a).applied_lines().collect();
    assert!(lines[0].contains("second.txt"), "{lines:?}");
    assert!(lines[1].contains("first.txt"), "{lines:?}");
}

#[test]
fn enter_opens_the_document_read_only_and_esc_goes_back_then_closes() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    apply(&mut a, 3, &[("second.txt", "x\n", false)]);
    open(&mut a);
    tap(&mut a, KeyCode::Down);
    assert_eq!(chat_of(&a).applied_view().unwrap().selected(), 1);
    tap(&mut a, KeyCode::Enter);
    let doc = chat_of(&a).applied_view().unwrap().doc().expect("opened");
    assert!(doc.review().doc().entries()[0].path.ends_with("first.txt"));
    tap(&mut a, KeyCode::Esc);
    assert!(shown(&a));
    assert!(chat_of(&a).applied_view().unwrap().doc().is_none());
    tap(&mut a, KeyCode::Esc);
    assert!(!shown(&a));
    assert!(chat_of(&a).conversation_shown());
}

#[test]
fn y_a_and_enter_in_the_document_write_nothing_and_say_why() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    open(&mut a);
    tap(&mut a, KeyCode::Enter);
    for k in [KeyCode::Char('y'), KeyCode::Char('a'), KeyCode::Enter] {
        a.notice = None;
        let effects = tap(&mut a, k);
        assert!(effects.is_empty(), "{k:?}: {effects:?}");
        assert_eq!(a.notice.as_deref(), Some(READ_ONLY), "{k:?}");
        assert!(chat_of(&a).applied_view().unwrap().doc().is_some());
    }
    // In the list too: `y` and `a` give a notice, nothing else.
    tap(&mut a, KeyCode::Esc);
    for k in [KeyCode::Char('y'), KeyCode::Char('a')] {
        a.notice = None;
        assert!(tap(&mut a, k).is_empty());
        assert_eq!(a.notice.as_deref(), Some(READ_ONLY), "{k:?}");
    }
    assert!(chat_of(&a).composer().text().is_empty());
}

#[test]
fn a_big_batch_lists_and_shows_every_path() {
    let mut a = conversation();
    let owned: Vec<String> = (0..12).map(|i| format!("f{i}.txt")).collect();
    let rows: Vec<(&str, &str, bool)> = owned.iter().map(|p| (p.as_str(), "x\n", false)).collect();
    apply(&mut a, 2, &rows);
    assert!(chat_of(&a).applied()[0].line.ends_with("+2 more"));
    open(&mut a);
    tap(&mut a, KeyCode::Enter);
    let doc = chat_of(&a).applied_view().unwrap().doc().unwrap();
    assert_eq!(doc.review().doc().entries().len(), 12);
    let all: String = (doc.visible(1000).iter())
        .map(|row| row.text_for_review_renderer_only())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("f11.txt"), "{all}");
}

#[test]
fn a_new_conversation_closes_and_drops_the_view() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    open(&mut a);
    chat_mut(&mut a).end_auto_apply_for_conversation("a new conversation was started");
    assert!(!shown(&a));
    assert!(chat_of(&a).applied().is_empty());
}

#[test]
fn it_is_refused_with_text_after_it_and_a_double_slash_is_a_message() {
    let mut a = conversation();
    let effects = ask(&mut a, "/applied now");
    assert_eq!(sends(&effects), 0);
    assert!(said(&a, "/applied takes no arguments"));
    assert_eq!(chat_of(&a).composer().text(), "/applied now");
    let mut b = conversation();
    assert_eq!(sends(&ask(&mut b, "//applied")), 1);
    assert_eq!(chat_of(&b).messages().last().unwrap().text, "/applied");
}

#[test]
fn the_read_only_refusal_replaces_a_notice_already_on_screen() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    open(&mut a);
    tap(&mut a, KeyCode::Enter);
    // A notice already up when the key is handled (the key press itself
    // clears the older one, so the handler is called directly).
    a.notice = Some("something else".to_owned());
    a.on_applied_key(chat_id(), &plain_key(KeyCode::Char('y')), false);
    assert_eq!(a.notice.as_deref(), Some(READ_ONLY));
}

#[test]
fn an_approval_opened_under_the_view_is_not_answered_by_y_esc_or_enter() {
    let mut a = conversation();
    apply(&mut a, 2, &[("first.txt", "x\n", false)]);
    open(&mut a);
    chat_mut(&mut a)
        .approvals_mut()
        .request(ApprovalAsk::read("a.rs"), Origin::Block)
        .unwrap();
    for k in [KeyCode::Char('y'), KeyCode::Esc, KeyCode::Enter] {
        let before = chat_of(&a).approvals().pending().is_some();
        assert!(before);
        tap(&mut a, k);
        assert!(
            chat_of(&a).approvals().pending().is_some(),
            "{k:?} answered the hidden prompt"
        );
        if !shown(&a) {
            open(&mut a);
        }
    }
}
