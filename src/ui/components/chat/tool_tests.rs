//! Tool rows drawn in the transcript (spec chat-pane "Tool rows").

use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};

use super::*;
use crate::core::ai::chat::{
    SendOutcome,
    engine::{Availability, CallId, Finish, StreamEvent, ToolStatus},
};

fn theme() -> LazaroboxTheme {
    LazaroboxTheme::default()
}

fn call(id: u64, name: &str, summary: &str) -> StreamEvent {
    StreamEvent::ToolCall {
        id: CallId(id),
        name: name.into(),
        summary: summary.into(),
        approval: None,
        restored: Vec::new(),
        server: None,
    }
}

fn result(id: u64, status: ToolStatus, summary: &str) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status,
        summary: summary.into(),
        work: status.into(),
    }
}

/// A chat whose turn is still open, so more events can follow.
fn open_turn() -> (ChatState, u64) {
    let mut chat = ChatState::new(None);
    let ready = Availability::Ready {
        engine: "claude".into(),
        model: None,
    };
    let SendOutcome::Sent { turn, .. } = chat.send("where is the course?", &ready, "") else {
        panic!("send refused");
    };
    (chat, turn)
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

/// The first cell of the first row that starts with `needle`.
fn row_style(buf: &Buffer, needle: &str) -> ratatui::style::Style {
    let y = (0..buf.area.height)
        .find(|&y| {
            let row: String = (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect();
            row.trim_start().starts_with(needle)
        })
        .unwrap_or_else(|| panic!("no row starts with {needle:?}"));
    buf[(0, y)].style()
}

fn with_pair(status: ToolStatus, summary: &str) -> ChatState {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "find_dir", "curso-rust"));
    chat.apply(turn, result(1, status, summary));
    chat.apply(turn, StreamEvent::Delta("It is under dev.".into()));
    chat.set_usage_config(crate::core::ai::config::UsageConfig::without_line());
    chat.apply(turn, StreamEvent::Done(Finish::Stop));
    chat
}

#[test]
fn snapshot_a_call_and_its_result_between_the_question_and_the_answer() {
    let chat = with_pair(ToolStatus::Ok, "1 result");
    let buf = draw(&chat, 40, 9);
    insta::assert_snapshot!(text(&buf));
    assert_eq!(row_style(&buf, "» find_dir").fg, Some(theme().info_blue));
    assert_eq!(row_style(&buf, "ok: 1 result").fg, Some(theme().info_blue));
}

#[test]
fn snapshot_a_denied_run_reads_denied_in_the_alert_style() {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "run_in_pane", "rm -rf ~"));
    chat.apply(turn, result(1, ToolStatus::Denied, "not approved"));
    let buf = draw(&chat, 40, 8);
    insta::assert_snapshot!(text(&buf));
    assert_eq!(row_style(&buf, "denied").fg, Some(theme().warning_orange));
}

#[test]
fn snapshot_a_call_still_running_has_no_result_row_yet() {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "read_file", "~/notes.txt"));
    insta::assert_snapshot!(text(&draw(&chat, 40, 7)));
}

#[test]
fn snapshot_row_text_is_shown_literally_without_code_styling() {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "read_file", "```\n# x"));
    chat.apply(turn, result(1, ToolStatus::Error, "``` # y"));
    let buf = draw(&chat, 40, 7);
    insta::assert_snapshot!(text(&buf));
    // The last row is the composer, which has its own panel colour.
    for y in 0..buf.area.height - 1 {
        for x in 0..buf.area.width {
            assert_ne!(buf[(x, y)].bg, theme().bg_panel, "code style at {x},{y}");
        }
    }
}

#[test]
fn snapshot_an_answer_that_imitates_a_row_keeps_the_answer_style() {
    let (mut chat, turn) = open_turn();
    chat.apply(
        turn,
        StreamEvent::Delta("» find_dir curso-rust\n  ok: 1 result".into()),
    );
    chat.set_usage_config(crate::core::ai::config::UsageConfig::without_line());
    chat.apply(turn, StreamEvent::Done(Finish::Stop));
    let buf = draw(&chat, 40, 7);
    insta::assert_snapshot!(text(&buf));
    assert_ne!(row_style(&buf, "» find_dir").fg, Some(theme().info_blue));
}

#[test]
fn a_tiny_pane_with_rows_never_panics() {
    let chat = with_pair(ToolStatus::Ok, "1 result");
    for width in 0..=10 {
        for height in 0..=2 {
            draw(&chat, width, height);
        }
    }
}

// Spec "A hint is readable whole": the row of a refused remote call wraps to
// the pane and keeps its fix, in a chat and for a worker's pane line.
const WHOLE: &str = "refused: on_branch: HEAD is detached, and remote git works on the current branch of origin. Fix: only the user can do this: check out a branch, then ask again";

fn a_refused_push() -> ChatState {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "git_push", ""));
    chat.apply(turn, result(1, ToolStatus::Error, WHOLE));
    chat
}

/// What the pane shows, as one line: nothing may be lost at a wrap.
fn whole(buf: &Buffer) -> String {
    text(buf).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn snapshot_a_refused_remote_call_shows_its_whole_hint_at_80_columns() {
    let buf = draw(&a_refused_push(), 80, 9);
    insta::assert_snapshot!(text(&buf));
    assert!(
        whole(&buf).contains(&format!("error: {WHOLE}")),
        "{}",
        text(&buf)
    );
}

#[test]
fn snapshot_a_refused_remote_call_shows_its_whole_hint_at_40_columns() {
    let buf = draw(&a_refused_push(), 40, 13);
    insta::assert_snapshot!(text(&buf));
    assert!(
        whole(&buf).contains(&format!("error: {WHOLE}")),
        "{}",
        text(&buf)
    );
}

#[test]
fn snapshot_a_worker_pane_line_shows_its_whole_hint_at_80_and_40_columns() {
    let (mut chat, turn) = open_turn();
    let line = format!("worker 2/3 code ollama>llama3:8b: git_push origin: {WHOLE}");
    chat.apply(turn, StreamEvent::Notice(line));
    for (width, name) in [(80, "worker_line_80"), (40, "worker_line_40")] {
        let buf = draw(&chat, width, 13);
        insta::assert_snapshot!(name, text(&buf));
        assert!(whole(&buf).contains(WHOLE), "{}", text(&buf));
    }
}

// The seconds are drawn from the clock of the view, after `running`.
#[test]
fn a_running_command_shows_how_long_it_has_run() {
    let (mut chat, turn) = open_turn();
    chat.apply(turn, call(1, "run_command", "cargo test"));
    let start = std::time::Instant::now();
    let live = |lines: &[&str]| StreamEvent::ToolLive {
        id: CallId(1),
        lines: lines.iter().map(|&line| line.to_owned()).collect(),
    };
    chat.apply_at(turn, live(&[]), start);
    chat.apply(turn, live(&["Compiling one", "Compiling two"]));
    let area = Rect::new(0, 0, 40, 16);
    let mut buf = Buffer::empty(area);
    let theme = theme();
    ChatView::new(&chat, &theme)
        .now(start + std::time::Duration::from_millis(12_400))
        .render(area, &mut buf);
    let shown = text(&buf);
    assert!(
        shown.contains(
            "» run_command cargo test\n  running 12s\n  ┊ Compiling one\n  ┊ Compiling two"
        ),
        "{shown}"
    );
}
