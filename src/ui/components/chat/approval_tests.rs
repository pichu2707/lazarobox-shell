//! The run-in-pane confirm and the hint under the last shell block
//! (chat-pane: "Approval prompt", "Run action on code blocks").

use std::time::{Duration, Instant};

use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};

use super::{
    approval::{Part, parts},
    *,
};
use crate::core::ai::chat::{
    Entry, SendOutcome,
    approval::{GITHUB_GRANT_KEYS, READ_KEYS, TYPE_KEYS, grant_prompt},
    engine::{Availability, Finish, StreamEvent},
    transcript::Scroll,
    yank,
};

const BLOCK: &str = "Try this:\n```bash\ncd ~/dev/curso-rust\n```";

fn base() -> Instant {
    use std::sync::OnceLock;
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn at(ms: u64) -> Instant {
    base() + Duration::from_millis(ms)
}

fn ready() -> Availability {
    Availability::Ready {
        engine: "ollama".into(),
        model: Some("llama3:8b".into()),
    }
}

/// A chat with one finished exchange whose answer is `answer`.
fn exchange(answer: &str) -> ChatState {
    let mut chat = ChatState::new(None);
    let SendOutcome::Sent { .. } = chat.send_at("how?", &ready(), "", at(0)) else {
        panic!("send refused");
    };
    let turn = chat.turn();
    chat.apply_at(turn, StreamEvent::Delta(answer.into()), at(10));
    chat.set_usage_config(crate::core::ai::config::UsageConfig::without_line());
    chat.apply_at(turn, StreamEvent::Done(Finish::Stop), at(20));
    chat
}

fn prompt(command: &str) -> ApprovalPrompt {
    ApprovalPrompt {
        whole_command: false,
        target: "run in pane 2 (~/dev)".into(),
        command: command.into(),
        keys: TYPE_KEYS,
        armed: true,
        why: None,
        notice: None,
    }
}

// A read prompt names what the file is for, shows `read <path>` in full and
// has its own keys (there is no pane to pick).
fn read_prompt(path: &str) -> ApprovalPrompt {
    ApprovalPrompt {
        whole_command: false,
        target: "send a file's text to the engine".into(),
        command: format!("read {path}"),
        keys: READ_KEYS,
        armed: true,
        why: None,
        notice: None,
    }
}

#[test]
fn a_read_prompt_shows_the_path_in_full_and_the_read_keys() {
    let path = "/home/u/dev/curso-rust/notes/very/deep/file.txt";
    let rows = parts(&read_prompt(path), 30, 12);
    let joined: String = rows
        .iter()
        .filter_map(|p| match p {
            Part::Command(t) => Some(t.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(joined, format!("read {path}"));
    assert_eq!(rows.last(), Some(&Part::Keys(READ_KEYS.to_owned())));
    assert!(!READ_KEYS.contains("pane") && TYPE_KEYS.contains("p next pane"));
}

#[test]
fn a_read_prompt_is_drawn_at_the_composer() {
    let chat = exchange("hello");
    let shown = draw(&chat, Some(&read_prompt("/home/u/note.txt")), 60, 12);
    assert!(
        shown.contains("send a file's text to the engine"),
        "{shown}"
    );
    assert!(shown.contains("read /home/u/note.txt"), "{shown}");
    assert!(shown.contains("y read it · n deny"), "{shown}");
}

// Spec (chat-pane, Dialog at 80 columns and TERM=linux): the dialog names the
// whole repository, wraps without cutting it and is ASCII only, so a `linux`
// console draws it as it is.
#[test]
fn the_github_dialog_names_the_repository_whole_in_ascii() {
    const REPO: &str = "owner/a-fairly-long-repository-name";
    let prompt = grant_prompt(REPO, true);
    for width in [80_usize, 40, 30] {
        let rows = parts(&prompt, width, 16);
        let text = |wanted: fn(&Part) -> Option<&str>| -> String {
            rows.iter().filter_map(wanted).collect()
        };
        let command = text(|p| match p {
            Part::Command(t) => Some(t.as_str()),
            _ => None,
        });
        assert_eq!(command, REPO, "{width}");
        let notice = text(|p| match p {
            Part::Notice(t) => Some(t.as_str()),
            _ => None,
        });
        assert!(notice.contains("cloud engine still asks"), "{notice}");
        assert!(
            notice.contains("commands are typed until you resume"),
            "{notice}"
        );
        assert_eq!(rows.last(), Some(&Part::Keys(GITHUB_GRANT_KEYS.to_owned())));
        for part in &rows {
            let (Part::Head(t)
            | Part::Command(t)
            | Part::Why(t)
            | Part::Notice(t)
            | Part::Marker(t)
            | Part::Keys(t)) = part;
            assert!(t.is_ascii(), "{width}: {t:?}");
            if !matches!(part, Part::Head(_)) {
                assert!(t.chars().count() <= width, "{width}: {t:?}");
            }
        }
    }
    let chat = exchange(BLOCK);
    let shot = draw(&chat, Some(&prompt), 80, 16);
    insta::assert_snapshot!("github_grant_80x16", shot);
    assert!(shot.contains(REPO), "{shot}");
    assert!(shot.contains("y allow | n or Esc decline"), "{shot}");
}

// The repository of an origin is sanitized: no control or escape character
// is ever drawn.
#[test]
fn the_github_dialog_draws_no_control_character() {
    let prompt = grant_prompt("o/r\u{1b}[31m\u{202e}x", true);
    let rows = parts(&prompt, 80, 16);
    for part in &rows {
        let (Part::Head(t)
        | Part::Command(t)
        | Part::Why(t)
        | Part::Notice(t)
        | Part::Marker(t)
        | Part::Keys(t)) = part;
        assert!(!t.chars().any(char::is_control), "{t:?}");
        assert!(!t.contains('\u{202e}'), "{t:?}");
    }
}

fn draw(chat: &ChatState, approval: Option<&ApprovalPrompt>, width: u16, height: u16) -> String {
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    let theme = LazaroboxTheme::default();
    ChatView::new(chat, &theme)
        .approval(approval)
        .render(area, &mut buf);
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

fn with_hint(answer: &str) -> ChatState {
    let mut chat = exchange(answer);
    chat.set_run_hint(true);
    chat
}

// The approval prompt -------------------------------------------------------

#[test]
fn the_pane_command_prompt_names_the_pane_the_command_and_the_keys() {
    let chat = exchange(BLOCK);
    let shot = draw(&chat, Some(&prompt("cd ~/dev/curso-rust")), 60, 16);
    insta::assert_snapshot!("approval_pane_command_60x16", shot);
    assert!(shot.contains("run in pane 2 (~/dev)"));
    assert!(shot.contains("cd ~/dev/curso-rust"));
    assert!(shot.contains("y type"));
    assert!(shot.contains("no Enter"));
    assert!(shot.contains("n cancel"));
    assert!(shot.contains("p next pane"));
}

// In `run` mode a command that does not run says why, one line, in the
// muted colour, between the command and the keys.
#[test]
fn a_prompt_that_fell_back_says_why_in_one_line() {
    let chat = exchange(BLOCK);
    let mut p = prompt("cd a && ls");
    p.why = Some("shell metacharacter: `&&`".into());
    let shot = draw(&chat, Some(&p), 60, 16);
    insta::assert_snapshot!("approval_with_reason_60x16", shot);
    let lines: Vec<&str> = shot.lines().collect();
    let at = lines.iter().position(|l| l.contains("cd a && ls")).unwrap();
    assert_eq!(lines[at + 1], "shell metacharacter: `&&`");
    assert!(lines[at + 2].starts_with("y type it"), "{shot}");
}

#[test]
fn the_reason_is_drawn_muted_not_as_the_command() {
    let chat = exchange(BLOCK);
    let mut p = prompt("cd a && ls");
    p.why = Some("the pane has a half-typed line".into());
    let (width, height) = (60, 16);
    let area = Rect::new(0, 0, width, height);
    let mut buf = Buffer::empty(area);
    let theme = LazaroboxTheme::default();
    ChatView::new(&chat, &theme)
        .approval(Some(&p))
        .render(area, &mut buf);
    let row = |text: &str| {
        (0..height)
            .find(|&y| {
                (0..width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .starts_with(text)
            })
            .unwrap()
    };
    let (command, why) = (row("cd a && ls"), row("the pane has"));
    assert_eq!(buf[(0, command)].fg, theme.success_green);
    assert_eq!(buf[(0, why)].fg, theme.text_muted);
}

#[test]
fn a_multi_line_command_with_a_tab_is_drawn_visibly_line_by_line() {
    let chat = exchange(BLOCK);
    let shot = draw(
        &chat,
        Some(&prompt("for f in *; do\n\techo $f\ndone")),
        60,
        16,
    );
    insta::assert_snapshot!("approval_multiline_with_tab", shot);
    assert!(shot.contains("for f in *; do"));
    assert!(
        shot.contains("→echo $f"),
        "a tab is drawn as an arrow: {shot}"
    );
    assert!(shot.contains("done"));
    assert!(!shot.contains('\t'));
}

#[test]
fn a_command_over_the_row_budget_says_the_pane_is_too_small_and_shows_no_part_of_it() {
    let command = (1..=20)
        .map(|n| format!("echo line{n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let chat = exchange(BLOCK);
    let shot = draw(&chat, Some(&prompt(&command)), 60, 16);
    insta::assert_snapshot!("approval_too_small", shot);
    assert!(shot.contains("pane too small to show it all"), "{shot}");
    assert!(
        !shot.contains("echo line1"),
        "no part of it is shown: {shot}"
    );
    assert!(
        !shot.contains("y type"),
        "no approve key is offered: {shot}"
    );
}

#[test]
fn the_prompt_is_drawn_even_when_the_transcript_is_scrolled_up() {
    let mut chat = exchange(&format!("{}\n{}", "filler\n".repeat(40), BLOCK));
    chat.set_scroll(Scroll::Pinned(0));
    let shot = draw(&chat, Some(&prompt("cd /tmp")), 40, 12);
    assert!(shot.contains("run in pane 2 (~/dev)"), "{shot}");
    assert!(shot.contains("cd /tmp"), "{shot}");
}

#[test]
fn the_real_cursor_is_hidden_while_the_prompt_is_up() {
    let chat = exchange(BLOCK);
    let theme = LazaroboxTheme::default();
    let area = Rect::new(0, 0, 40, 12);
    assert!(ChatView::new(&chat, &theme).cursor(area).is_some());
    let p = prompt("ls");
    assert!(
        ChatView::new(&chat, &theme)
            .approval(Some(&p))
            .cursor(area)
            .is_none()
    );
}

#[test]
fn a_prompt_in_a_tiny_pane_never_panics_and_never_hides_the_command_silently() {
    let chat = exchange(BLOCK);
    let p = prompt("a\nb\nc");
    for height in 1..=12 {
        for width in 1..=24 {
            let shot = draw(&chat, Some(&p), width, height);
            if height >= 6 && width >= 24 {
                assert!(shot.contains('a'), "{width}x{height}: {shot}");
            }
        }
    }
    // Too small for three lines: the prompt says so.
    let shot = draw(&chat, Some(&p), 40, 3);
    assert!(shot.contains("too small"), "{shot}");
}

// The hint under the block --------------------------------------------------

#[test]
fn the_hint_is_drawn_right_under_the_last_shell_block() {
    let chat = with_hint(BLOCK);
    let shot = draw(&chat, None, 50, 12);
    insta::assert_snapshot!("hint_under_the_shell_block", shot);
    let lines: Vec<&str> = shot.lines().collect();
    let close = lines.iter().rposition(|l| l.trim() == "```").unwrap();
    assert!(lines[close + 1].contains("Ctrl+Space e"), "{shot}");
}

#[test]
fn there_is_no_hint_without_a_runnable_block_or_with_tools_off() {
    let off = exchange(BLOCK);
    let no_hint = draw(&off, None, 50, 12);
    assert!(!no_hint.contains("Ctrl+Space e"), "{no_hint}");
    for answer in [
        "```rust\nfn main() {}\n```",
        "```\nls\n```",
        "```bash\nls",
        "plain",
    ] {
        let chat = with_hint(answer);
        let shot = draw(&chat, None, 50, 12);
        assert!(!shot.contains("Ctrl+Space e"), "{answer:?}: {shot}");
        let same = draw(&exchange(answer), None, 50, 12);
        assert_eq!(shot, same, "{answer:?}");
    }
}

#[test]
fn there_is_no_hint_while_the_message_is_still_streaming() {
    let mut chat = with_hint("hello");
    let SendOutcome::Sent { .. } = chat.send_at("again", &ready(), "", at(30)) else {
        panic!("send refused");
    };
    let turn = chat.turn();
    chat.apply_at(turn, StreamEvent::Delta(BLOCK.into()), at(40));
    let shot = draw(&chat, None, 50, 12);
    assert!(!shot.contains("Ctrl+Space e"), "{shot}");
}

#[test]
fn the_hint_is_not_content() {
    let chat = with_hint(BLOCK);
    let hint = "Ctrl+Space e";
    assert!(!yank::last_answer(&chat).unwrap().contains(hint));
    assert!(!yank::last_code_block(&chat).unwrap().contains(hint));
    assert!(chat.messages().all(|m| !m.text.contains(hint)));
    assert!(
        chat.entries()
            .iter()
            .all(|e| !matches!(e, Entry::System(t) if t.contains(hint)))
    );
}
