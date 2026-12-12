//! The `LOCAL` badge of a chat whose rule requires local engines (chat-pane,
//! "Local badge").

use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};

use super::*;
use crate::core::ai::{
    chat::{
        SendOutcome,
        engine::{Availability, Finish, StreamEvent},
        review::Badge,
    },
    config::ApprovalMode,
};

fn theme() -> LazaroboxTheme {
    LazaroboxTheme::default()
}

fn answered() -> ChatState {
    let mut chat = ChatState::new(None);
    chat.set_usage_config(crate::core::ai::config::UsageConfig::without_line());
    let ready = Availability::Ready {
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
    };
    let SendOutcome::Sent { turn, .. } = chat.send("question", &ready, "") else {
        panic!("send refused");
    };
    chat.apply(turn, StreamEvent::Delta("an answer".into()));
    chat.apply(turn, StreamEvent::Done(Finish::Stop));
    chat
}

fn draw(chat: &ChatState, local: bool, orchestrating: bool, width: u16, height: u16) -> Buffer {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    ChatView::new(chat, &theme())
        .orchestrating(orchestrating)
        .local(local)
        .render(area, &mut buf);
    buf
}

fn row(buf: &Buffer, y: u16) -> String {
    (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect()
}

fn shot_of(buf: &Buffer) -> String {
    (0..buf.area.height)
        .map(|y| row(buf, y).trim_end().to_owned())
        .collect::<Vec<_>>()
        .join("\n")
}

fn modal() -> ChatState {
    let mut chat = answered();
    chat.set_run_hint(true);
    chat.set_approval_mode(ApprovalMode::Run);
    chat
}

#[test]
fn the_local_badge_sits_left_of_the_orch_badge() {
    let chat = modal();
    let buf = draw(&chat, true, true, 80, 12);
    let top = row(&buf, 0);
    assert!(top.ends_with(" LOCAL  ORCH  RUN "), "{top:?}");
    assert_eq!(buf[(80 - 18, 0)].bg, theme().info_blue);
    insta::assert_snapshot!("local_orch_run_80x12", shot_of(&buf));
}

#[test]
fn without_orch_it_sits_left_of_the_mode_badge() {
    let chat = modal();
    let top = row(&draw(&chat, true, false, 40, 6), 0);
    assert!(top.ends_with(" LOCAL  RUN "), "{top:?}");
}

#[test]
fn alone_it_takes_the_top_right_corner() {
    let chat = answered();
    let top = row(&draw(&chat, true, false, 40, 6), 0);
    assert!(top.ends_with(" LOCAL "), "{top:?}");
}

#[test]
fn no_rule_no_badge() {
    let chat = modal();
    let with = draw(&chat, false, true, 80, 12);
    assert!(!shot_of(&with).contains("LOCAL"));
    let plain = {
        let area = Rect::new(0, 0, 80, 12);
        let mut buf = Buffer::empty(area);
        ChatView::new(&chat, &theme())
            .orchestrating(true)
            .render(area, &mut buf);
        buf
    };
    assert_eq!(with, plain);
}

#[test]
fn a_narrow_pane_gets_one_letter_then_nothing_and_the_others_keep_their_place() {
    let chat = modal();
    // ` ORCH  RUN ` is 11 columns: one more makes room for `L`.
    let twelve = draw(&chat, true, true, 12, 4);
    assert_eq!(row(&twelve, 0), "L ORCH  RUN ");
    let eleven = draw(&chat, true, true, 11, 4);
    assert_eq!(row(&eleven, 0), " ORCH  RUN ");
    for width in 0..=40 {
        for height in 1..=3 {
            let buf = draw(&chat, true, true, width, height);
            let top = row(&buf, 0);
            assert!(!top.contains("LOCA ") && !top.contains(" LOC "), "{top:?}");
            if width >= 11 {
                assert!(top.ends_with(" ORCH  RUN "), "{top:?}");
            }
        }
    }
}

#[test]
fn it_never_displaces_the_batch_badge() {
    let mut chat = modal();
    chat.set_batch_badge(Some(Badge::Orphan(2)));
    let wide = row(&draw(&chat, true, true, 40, 5), 0);
    assert!(wide.starts_with(" orphan 2 "), "{wide:?}");
    assert!(wide.ends_with(" ORCH  RUN "), "{wide:?}");
    for width in 12..=40 {
        let without = row(&draw(&chat, false, true, width, 5), 0);
        let with = row(&draw(&chat, true, true, width, 5), 0);
        let batch = without.find("  ").unwrap_or(0);
        assert_eq!(with[..batch], without[..batch], "{with:?} vs {without:?}");
        assert!(with.ends_with(" ORCH  RUN "), "{with:?}");
    }
}

#[test]
fn the_top_row_with_every_badge_from_20_to_120_columns() {
    let mut chat = modal();
    chat.give_auto_apply(1, crate::core::ai::chat::engine::CallId(1));
    chat.auto_apply_over(
        1,
        crate::core::ai::chat::engine::CallId(1),
        crate::core::ai::chat::engine::ToolStatus::Ok,
        "applied",
    );
    chat.set_batch_badge(Some(Badge::Staged(3)));
    let rows: Vec<String> = [20, 30, 40, 60, 80, 120]
        .into_iter()
        .map(|width| row(&draw(&chat, true, true, width, 6), 0))
        .collect();
    for top in &rows {
        assert!(top.ends_with(" ORCH  RUN+A "), "{top:?}");
    }
    insta::assert_snapshot!("local_all_badges_top_rows", rows.join("\n"));
}
