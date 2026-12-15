//! The `/memory` panel drawn inside the chat pane (chat-memory-local, S2a).

use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    widgets::Widget,
};

use super::*;
use crate::core::ai::memory::local::{
    note::{LocalNote, NewNote, Origin},
    port::Root,
    screen::screen_loaded,
};

const NOW: i64 = 1_700_000_000;
const DAY: i64 = 86_400;

fn theme() -> LazaroboxTheme {
    LazaroboxTheme::default()
}

fn note(id: &str, area: &str, kind: &str, text: &str, age_days: i64) -> LocalNote {
    let new = NewNote::new(kind, area, text, Origin::Model).expect("note");
    LocalNote::from_new(new, id.into(), "m-1".into(), NOW - age_days * DAY)
}

fn chat_with(notes: Vec<LocalNote>) -> ChatState {
    let mut chat = ChatState::new(None);
    let root = Root {
        store: "/srv/app".into(),
        area: "src/api".into(),
    };
    chat.set_local(Some(root), notes.into_iter().map(screen_loaded).collect());
    chat.set_local_loaded(true);
    chat.open_memory_panel(NOW);
    chat
}

fn notes() -> Vec<LocalNote> {
    let mut pinned = note("n-3", "src/api", "pattern", "Errors are typed.", 9);
    pinned.pinned = true;
    vec![
        note(
            "n-1",
            "src/api",
            "decision",
            "Use Axum for the api, with tower layers for tracing and auth.\nSecond line.",
            3,
        ),
        note("n-2", "web", "bugfix", "The web build needs node 20.", 1),
        pinned,
    ]
}

fn draw(chat: &ChatState, width: u16, height: u16) -> Buffer {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    ChatView::new(chat, &theme()).render(area, &mut buf);
    buf
}

fn text(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| {
            (0..buf.area.width)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn snapshot_the_panel_at_40_columns_drops_age_and_machine() {
    let shown = text(&draw(&chat_with(notes()), 40, 8));
    assert!(
        !shown.contains("machine") && !shown.contains("days old"),
        "{shown}"
    );
    insta::assert_snapshot!(shown);
}

#[test]
fn snapshot_the_panel_at_80_columns() {
    insta::assert_snapshot!(text(&draw(&chat_with(notes()), 80, 8)));
}

#[test]
fn snapshot_the_panel_at_120_columns() {
    let shown = text(&draw(&chat_with(notes()), 120, 8));
    assert!(
        shown.contains("this machine") && shown.contains("9 days old"),
        "{shown}"
    );
    insta::assert_snapshot!(shown);
}

#[test]
fn snapshot_an_expanded_note_shows_its_text() {
    let mut chat = chat_with(notes());
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
    let view = chat.memory_panel_mut().expect("open");
    view.on_key(&down);
    view.on_key(&enter);
    let shown = text(&draw(&chat, 40, 10));
    assert!(shown.contains("Second line."), "{shown}");
    insta::assert_snapshot!(shown);
}

#[test]
fn snapshot_an_empty_store_says_no_notes_yet() {
    let shown = text(&draw(&chat_with(Vec::new()), 40, 5));
    assert!(shown.contains("no notes yet"), "{shown}");
    insta::assert_snapshot!(shown);
}

#[test]
fn a_long_list_scrolls_to_keep_the_selected_row_in_view() {
    let many: Vec<LocalNote> = (0..30)
        .map(|n| {
            note(
                &format!("n-{n:02}"),
                "src/api",
                "decision",
                &format!("note {n:02}"),
                n,
            )
        })
        .collect();
    let mut chat = chat_with(many);
    let down = KeyEvent::new(KeyCode::Down, KeyModifiers::NONE);
    for _ in 0..20 {
        chat.memory_panel_mut().expect("open").on_key(&down);
    }
    let shown = text(&draw(&chat, 60, 8));
    assert!(shown.contains("note 20"), "{shown}");
    assert!(!shown.contains("note 00"), "{shown}");
}

#[test]
fn the_note_replaces_the_keys_line() {
    let mut chat = chat_with(Vec::new());
    chat.memory_panel_mut()
        .expect("open")
        .on_key(&KeyEvent::new(KeyCode::Char('p'), KeyModifiers::NONE));
    let shown = text(&draw(&chat, 60, 6));
    assert!(shown.ends_with("no note to pin"), "{shown}");
}

fn last_line(chat: &ChatState, width: u16) -> String {
    text(&draw(chat, width, 8))
        .lines()
        .last()
        .unwrap_or("")
        .to_owned()
}

#[test]
fn the_keys_line_shows_pin_and_delete_even_at_40_columns() {
    let chat = chat_with(notes());
    let keys = last_line(&chat, 40);
    for key in ["p pin", "c new", "d del", "x clean", "Esc"] {
        assert!(keys.contains(key), "{keys}");
    }
}

#[test]
fn an_expanded_note_shows_the_page_keys_pin_and_delete() {
    let mut chat = chat_with(notes());
    chat.memory_panel_mut()
        .expect("open")
        .on_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let keys = last_line(&chat, 40);
    for key in ["PgUp/PgDn", "p pin", "d delete"] {
        assert!(keys.contains(key), "{keys}");
    }
}

#[test]
fn a_delete_waiting_for_its_answer_says_so_in_place_of_the_keys() {
    let mut chat = chat_with(notes());
    chat.memory_panel_mut()
        .expect("open")
        .on_key(&KeyEvent::new(KeyCode::Char('d'), KeyModifiers::NONE));
    let keys = last_line(&chat, 60);
    // n-3 is pinned and first.
    assert!(
        keys.contains("delete \"Errors are typed.\" (n-3)? y deletes, any key keeps"),
        "{keys}"
    );
}

#[test]
fn tiny_panes_do_not_panic() {
    for (w, h) in [(10, 2), (1, 1), (0, 0), (40, 1), (3, 30), (1, 9)] {
        for with_notes in [true, false] {
            let notes = if with_notes { notes() } else { Vec::new() };
            let mut chat = chat_with(notes);
            if with_notes {
                chat.memory_panel_mut()
                    .expect("open")
                    .on_key(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
            }
            let _ = draw(&chat, w, h);
        }
    }
}

#[test]
fn the_panel_hides_the_composer_cursor() {
    let chat = chat_with(notes());
    let area = Rect::new(0, 0, 80, 12);
    assert_eq!(ChatView::new(&chat, &theme()).cursor(area), None);
}

#[test]
fn a_long_expanded_note_can_be_read_to_its_end_in_a_narrow_pane() {
    let long = (0..30)
        .map(|n| format!("word{n:02}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut chat = chat_with(vec![
        note("n-a", "src/api", "decision", "first", 0),
        note("n-b", "src/api", "decision", &long, 1),
    ]);
    let view = chat.memory_panel_mut().expect("open");
    for code in [KeyCode::Down, KeyCode::Enter] {
        view.on_key(&KeyEvent::new(code, KeyModifiers::NONE));
    }
    let top = text(&draw(&chat, 20, 6));
    assert!(top.contains("decision") && top.contains("word00"), "{top}");
    for _ in 0..40 {
        chat.memory_panel_mut()
            .expect("open")
            .on_key(&KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE));
    }
    let end = text(&draw(&chat, 20, 6));
    assert!(end.contains("decision") && end.contains("word29"), "{end}");
}

#[test]
fn the_editor_shows_what_is_typed_on_the_last_row_with_its_own_title() {
    let mut chat = chat_with(notes());
    let view = chat.memory_panel_mut().expect("open");
    for c in "cuse Axum".chars() {
        view.on_key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let shown = text(&draw(&chat, 40, 8));
    let rows: Vec<&str> = shown.lines().collect();
    assert_eq!(rows[0], "New note · Enter saves · Esc cancels", "{shown}");
    assert_eq!(rows[7], "> use Axum", "{shown}");
}

#[test]
fn a_long_note_scrolls_in_the_editor_and_keeps_the_cursor_in_view() {
    let mut chat = chat_with(notes());
    let view = chat.memory_panel_mut().expect("open");
    for c in format!("c{}END", "a".repeat(60)).chars() {
        view.on_key(&KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
    }
    let shown = text(&draw(&chat, 30, 6));
    let last = shown.lines().last().unwrap();
    assert!(
        last.ends_with("END") && last.chars().count() <= 30,
        "{shown}"
    );
}

#[test]
fn the_keys_line_names_new_note_and_cleanup_at_every_width() {
    let chat = chat_with(notes());
    for (width, hint) in [
        (40, "p pin · c new · d del · x clean · Esc"),
        (
            80,
            "↑↓ · Enter open · p pin · c new · d delete · x clean · Esc",
        ),
    ] {
        let shown = text(&draw(&chat, width, 8));
        assert_eq!(shown.lines().last().unwrap(), hint, "{shown}");
    }
}

#[test]
fn snapshot_enter_on_an_empty_note_says_so_above_the_editor() {
    let mut chat = chat_with(notes());
    let view = chat.memory_panel_mut().expect("open");
    for code in [KeyCode::Char('c'), KeyCode::Enter] {
        view.on_key(&KeyEvent::new(code, KeyModifiers::NONE));
    }
    let shown = text(&draw(&chat, 40, 6));
    assert!(shown.contains("write the note first"), "{shown}");
    insta::assert_snapshot!(shown);
}

#[test]
fn the_cleanup_question_replaces_the_keys_line() {
    let mut chat = chat_with(notes());
    let view = chat.memory_panel_mut().expect("open");
    view.on_key(&KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE));
    let shown = text(&draw(&chat, 80, 6));
    assert_eq!(
        shown.lines().last().unwrap(),
        "clean up duplicates, stale and replaced notes? y cleans, any key keeps",
        "{shown}"
    );
}

#[test]
fn the_empty_note_message_never_covers_a_list_row() {
    let mut chat = chat_with(notes());
    let view = chat.memory_panel_mut().expect("open");
    for code in [KeyCode::Char('c'), KeyCode::Enter] {
        view.on_key(&KeyEvent::new(code, KeyModifiers::NONE));
    }
    // Three rows high: title, one list row, the editor. No free row, no message.
    let short = text(&draw(&chat, 40, 3));
    let rows: Vec<&str> = short.lines().collect();
    assert!(rows[1].contains("Errors are typed"), "{short}");
    assert!(!short.contains("write the note first"), "{short}");
    // Four rows high there is one: the message, and the row above it intact.
    let four = text(&draw(&chat, 40, 4));
    let rows: Vec<&str> = four.lines().collect();
    assert!(rows[1].contains("Errors are typed"), "{four}");
    assert_eq!(rows[2], "write the note first", "{four}");
}
