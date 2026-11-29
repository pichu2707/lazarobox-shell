//! The `/applied` view drawn inside the chat pane (chat-write-grant D13).

use ratatui::{
    buffer::Buffer,
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
    layout::Rect,
    widgets::Widget,
};

use super::*;
use crate::core::ai::chat::{
    engine::{CallId, ToolStatus},
    review_view::testing::review_of,
};
use crate::core::ai::config::ApprovalMode;

fn theme() -> LazaroboxTheme {
    LazaroboxTheme::default()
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

fn draw(chat: &ChatState, width: u16, height: u16) -> String {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    ChatView::new(chat, &theme()).render(area, &mut buf);
    text(&buf)
}

fn applied(files: &[&[(&str, &str, bool)]]) -> ChatState {
    let mut chat = ChatState::new(None);
    chat.set_approval_mode(ApprovalMode::Run);
    chat.give_auto_apply(1, CallId(1));
    chat.auto_apply_over(1, CallId(1), ToolStatus::Ok, "applied");
    for (n, batch) in files.iter().enumerate() {
        let call = CallId(n as u64 + 2);
        chat.start_auto_apply(1, call, review_of(batch));
        chat.auto_apply_over(1, call, ToolStatus::Ok, "applied");
    }
    chat
}

fn press(chat: &mut ChatState, code: KeyCode) {
    chat.applied_key(&KeyEvent::new(code, KeyModifiers::NONE), (60, 12));
}

#[test]
fn the_list_shows_each_chat_line_newest_first_and_its_keys() {
    let mut chat = applied(&[&[("one.txt", "x\n", false)], &[("two.txt", "x\n", false)]]);
    chat.open_applied();
    let shown = draw(&chat, 90, 8);
    let (two, one) = (shown.find("two.txt"), shown.find("one.txt"));
    assert!(two.is_some() && one.is_some() && two < one, "{shown}");
    assert!(shown.contains("applied without review"), "{shown}");
    assert!(shown.contains("Enter open · Esc close"), "{shown}");
}

#[test]
fn the_document_shows_every_path_and_says_it_is_read_only() {
    let owned: Vec<String> = (0..12).map(|i| format!("f{i}.txt")).collect();
    let rows: Vec<(&str, &str, bool)> = owned.iter().map(|p| (p.as_str(), "x\n", false)).collect();
    let mut chat = applied(&[&rows]);
    chat.open_applied();
    press(&mut chat, KeyCode::Enter);
    let shown = draw(&chat, 60, 60);
    for path in &owned {
        assert!(shown.contains(path.as_str()), "{path}\n{shown}");
    }
    assert!(shown.contains("read-only"), "{shown}");
    assert!(shown.contains("Esc back"), "{shown}");
    assert!(!shown.contains("y approve"), "{shown}");
}

#[test]
fn a_one_row_pane_still_draws_without_a_panic() {
    let mut chat = applied(&[&[("one.txt", "x\n", false)]]);
    chat.open_applied();
    for height in [1, 2, 3] {
        draw(&chat, 20, height);
    }
    press(&mut chat, KeyCode::Enter);
    for height in [1, 2, 3] {
        draw(&chat, 6, height);
    }
}
