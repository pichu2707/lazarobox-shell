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

fn draw_project(right: &'static str, global: bool, width: u16) -> String {
    let theme: &'static LazaroboxTheme = Box::leak(Box::new(LazaroboxTheme::default()));
    let line = StatusLine::input(theme, InputMode::Terminal, "/srv/app", right)
        .chat(true)
        .local_only(global)
        .project_local_only(true)
        .usage(Some("today: 1234 tok"))
        .memory(Some(MemBadge::Ready));
    let mut terminal = Terminal::new(TestBackend::new(width, 1)).unwrap();
    terminal
        .draw(|frame| frame.render_widget(line, frame.area()))
        .unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..width).map(|x| buf[(x, 0)].symbol()).collect()
}

// Spec (statusline, Local-only segment, project rule): the prefix says
// `(project)` and the global text wins when both apply.
#[test]
fn a_project_rule_starts_the_right_side_with_its_own_prefix() {
    let shown = draw_project(ENGINE, false, 120);
    assert!(
        shown.contains("local only (project) · ollama › llama3:8b"),
        "{shown}"
    );
    insta::assert_snapshot!("project_chat_pane", shown);
    let both = draw_project(ENGINE, true, 120);
    assert!(both.contains("local only · ollama"), "{both}");
    assert!(!both.contains("(project)"), "{both}");
}

#[test]
fn a_narrow_project_line_never_cuts_the_prefix() {
    for width in 0..=120 {
        let shown = draw_project(ENGINE, false, width);
        if let Some(at) = shown.find("local only") {
            let rest = &shown[at + "local only".len()..];
            assert!(
                rest.trim().is_empty()
                    || rest.starts_with(&format!(" (project) · {ENGINE}"))
                    || rest.trim() == "(project)",
                "{width}: {shown}"
            );
        } else {
            assert!(!shown.contains(ENGINE), "{width}: {shown}");
        }
    }
}

#[test]
fn a_project_rule_that_is_off_adds_nothing() {
    for width in [0, 10, 40, 80, 120] {
        assert_eq!(
            draw(ENGINE, None, true, width),
            draw(ENGINE, Some(false), true, width)
        );
    }
}
