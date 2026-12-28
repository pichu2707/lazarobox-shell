//! A GitHub write in the app (#543): the review opens in every mode, `y` waits
//! until the whole text was seen, nothing answers for the user, and a turn
//! that ends in the middle of a send says it may have gone out.

use std::sync::Arc;

use ratatui::{Terminal, backend::TestBackend};

use super::chat_live::plain;
use super::commit_review::{ms, paint, read_all, review};
use super::tool_approval::{announce_now, chat, decision, live, pending};
use super::tool_run::chat_mut;
use super::*;
use crate::app::tool::DECLINED;
use crate::core::ai::chat::{
    approval::ApprovalAsk,
    engine::CallId,
    engine::Decision,
    review::{ARM_DELAY, GithubWriteReview, WriteFacts},
};
use crate::core::ai::config::ApprovalMode;
use crate::core::ai::tools::{
    github::slug_of,
    github_write::{GhWrite, Visibility},
};
use crate::ui::theme::LazaroboxTheme;

fn ask(body: &str) -> ApprovalAsk {
    let facts = WriteFacts {
        slug: slug_of("https://github.com/o/r").unwrap(),
        visibility: Visibility::Public,
        target: None,
        github_read: true,
        restored: Vec::new(),
        pull: None,
    };
    let write = GhWrite::Comment {
        number: 7,
        body: body.to_owned(),
    };
    ApprovalAsk::GithubWrite(Arc::new(GithubWriteReview::new(write, facts)))
}

fn long() -> String {
    (0..80).map(|n| format!("line {n}\n")).collect()
}

fn lines(a: &App) -> Vec<String> {
    let lines = chat(a, id2()).lines(80);
    lines.iter().map(|l| l.text.clone()).collect()
}

#[test]
fn it_asks_in_every_mode_and_y_waits_for_the_whole_text() {
    for mode in [ApprovalMode::Ask, ApprovalMode::Run] {
        let (mut a, turn) = live();
        chat_mut(&mut a).set_approval_mode(mode);
        assert_eq!(announce_now(&mut a, turn, 1, ask(&long())), vec![]);
        NOW_MS.with(|n| n.set(0));
        paint(&mut a);
        assert!(review(&a).remaining() > 0, "{mode:?}");
        // Seen or not, the delay counts from the first frame.
        for early in [key('y'), key('a'), plain(KeyCode::Enter)] {
            assert_eq!(at(&mut a, 60_000, early), vec![], "{mode:?}");
        }
        assert!(pending(&a).is_some());
        read_all(&mut a);
        assert_eq!(at(&mut a, ms(ARM_DELAY) - 1, key('y')), vec![], "{mode:?}");
        assert!(pending(&a).is_some());
        // Neither Enter nor the auto-apply key is a yes, seen or not.
        for other in [key('a'), plain(KeyCode::Enter)] {
            assert_eq!(at(&mut a, ms(ARM_DELAY) + 60_000, other), vec![]);
        }
        assert_eq!(
            at(&mut a, ms(ARM_DELAY) + 60_000, key('y')),
            vec![decision(turn, 1, Decision::Sent)],
            "{mode:?}"
        );
        assert!(pending(&a).is_none());
    }
}

#[test]
fn n_and_esc_send_nothing_and_say_so() {
    for no in [key('n'), plain(KeyCode::Esc)] {
        let (mut a, turn) = live();
        announce_now(&mut a, turn, 1, ask("hi"));
        NOW_MS.with(|n| n.set(0));
        paint(&mut a);
        assert_eq!(
            at(&mut a, ms(ARM_DELAY), no),
            vec![decision(turn, 1, Decision::Denied(DECLINED))]
        );
        assert!(
            lines(&a).contains(&"• not sent to GitHub: comment on #7".to_owned()),
            "{:?}",
            lines(&a)
        );
    }
}

#[test]
fn a_turn_cancelled_in_the_middle_of_a_send_says_it_may_have_gone() {
    let (mut a, turn) = live();
    let chat = chat_mut(&mut a);
    let call = StreamEvent::ToolCall {
        id: CallId(1),
        name: "gh_issue_comment".to_owned(),
        summary: "#7".to_owned(),
        approval: None,
        restored: Vec::new(),
        server: None,
    };
    chat.apply(turn, call);
    let running = StreamEvent::ToolLive {
        id: CallId(1),
        lines: Vec::new(),
    };
    chat.apply(turn, running);
    assert_eq!(chat.running_command(), Some("gh_issue_comment"));
    chat.cancel_at(std::time::Instant::now());
    let shown = lines(&a).join(" ");
    assert!(shown.contains("it may have been sent"), "{shown}");
}

// A text that is wider on screen than it was measured hid its end while it
// counted as seen.
#[test]
fn the_end_of_a_row_of_halfwidth_kana_is_on_screen() {
    for kana in (1..=80).step_by(3) {
        let (mut a, turn) = live();
        let kana = "\u{ff76}\u{ff9e}".repeat(kana);
        let body = format!("{kana} the pin is 4711, call Ana at home tonight");
        announce_now(&mut a, turn, 1, ask(&body));
        NOW_MS.with(|n| n.set(0));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        let theme = LazaroboxTheme::default();
        let mut drawn = String::new();
        for _ in 0..6 {
            terminal
                .draw(|frame| crate::ui::render(frame, &mut a, &theme))
                .unwrap();
            a.frame_drawn();
            let cells = terminal.backend().buffer().content().iter();
            drawn.extend(cells.map(|c| c.symbol()));
            at(&mut a, 100, plain(KeyCode::PageDown));
        }
        assert_eq!(review(&a).remaining(), 0);
        let flat: String = (drawn.chars())
            .filter(|c| c.is_ascii_alphanumeric() || *c == ',')
            .collect();
        assert!(
            flat.contains("thepinis4711,callAnaathometonight"),
            "{drawn}"
        );
    }
}

// Defence in depth: only the review answers a write, whatever reaches here.
#[test]
fn the_plain_yes_of_a_prompt_never_answers_a_write() {
    let (mut a, turn) = live();
    announce_now(&mut a, turn, 1, ask("hi"));
    assert_eq!(a.approve(id2()), vec![]);
    assert!(pending(&a).is_some());
}
