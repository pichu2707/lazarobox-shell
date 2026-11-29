//! The `local only · ` prefix of the right segment (statusline, "Local-only
//! segment").

use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::core::ai::chat::memory::MemBadge;

const ENGINE: &str = "ollama › llama3:8b";
const SHELL: &str = "zsh";

fn draw(right: &'static str, local_only: Option<bool>, chat: bool, width: u16) -> String {
    let theme: &'static LazaroboxTheme = Box::leak(Box::new(LazaroboxTheme::default()));
    let mut line = StatusLine::input(theme, InputMode::Terminal, "/srv/app", right)
        .chat(chat)
        .usage(Some("today: 1234 tok"))
        .memory(Some(MemBadge::Ready));
    if let Some(on) = local_only {
        line = line.local_only(on);
    }
    let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(line, frame.area()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..width).map(|x| buf[(x, 0)].symbol()).collect()
}

#[test]
fn a_chat_and_a_shell_pane_start_the_right_side_with_the_prefix() {
    let chat = draw(ENGINE, Some(true), true, 120);
    assert!(chat.contains("local only · ollama › llama3:8b"), "{chat}");
    insta::assert_snapshot!("chat_pane", chat);
    let shell = draw(SHELL, Some(true), false, 120);
    assert!(shell.contains("local only · zsh"), "{shell}");
    insta::assert_snapshot!("shell_pane", shell);
}

#[test]
fn off_adds_nothing() {
    for (right, chat) in [(ENGINE, true), (SHELL, false)] {
        for width in [0, 10, 40, 80, 120] {
            let plain = draw(right, None, chat, width);
            assert_eq!(draw(right, Some(false), chat, width), plain, "{width}");
            assert!(!plain.contains("local only"), "{plain}");
        }
    }
}

#[test]
fn a_narrow_line_never_panics_and_never_cuts_the_prefix() {
    for right in [ENGINE, SHELL] {
        for width in 0..=120 {
            let shown = draw(right, Some(true), true, width);
            // Anything of the prefix is the whole of it: the engine text
            // follows it, or it stands alone at the end of the line.
            if let Some(at) = shown.find("local only") {
                let rest = &shown[at + "local only".len()..];
                assert!(
                    rest.trim().is_empty() || rest.starts_with(&format!(" · {right}")),
                    "{width}: {shown}"
                );
            } else {
                assert!(!shown.contains(right), "{width}: {shown}");
            }
            // The marks go before the engine text, and the engine text before
            // the prefix.
            if shown.contains("mem: ready") || shown.contains("today:") {
                assert!(shown.contains(&format!("local only · {right}")), "{shown}");
            }
        }
    }
}
