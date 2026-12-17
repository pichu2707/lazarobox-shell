//! The pane of a task's terminal agent that ended stays open, marked as
//! finished, until the user closes it (terminal-session "Shell exit and
//! shutdown"; task-board "Agent pane kept").

use super::tasks::{TREE, at, choose_row, first_output, land, launchable, reopen, spawns, term_of};
use super::tiles::screen;
use super::*;
use crate::core::{
    pty::PtyEvent,
    tasks::{TaskId, launch::End},
};
use ratatui::crossterm::event::{MouseEvent, MouseEventKind};

fn enter() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

/// Task #1 with a `claude` that has spoken, in its own tab; the board is
/// closed and the agent pane has the focus.
fn agent() -> (App, PaneId) {
    let mut a = launchable();
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    (a, pane)
}

/// The agent's process ends: its status, if one was reported, then the exit.
fn end(a: &mut App, pane: PaneId, status: Option<u32>) -> Vec<Effect> {
    if let Some(code) = status {
        a.update(AppEvent::Pty(pane, PtyEvent::Status(code)));
    }
    a.update(AppEvent::Pty(pane, PtyEvent::Exited))
}

/// The rows of the pane's own screen, trailing blanks cut.
fn rows(a: &App, pane: PaneId) -> Vec<String> {
    let pane = a.pane(pane).expect("the pane is open");
    let size = pane.screen_size();
    (0..size.rows)
        .map(|r| {
            let row: String = (0..size.cols)
                .map(|c| pane.cell(r, c).map_or("", |cell| cell.text))
                .map(|t| if t.is_empty() { " " } else { t })
                .collect();
            row.trim_end().to_owned()
        })
        .collect()
}

fn feed(a: &mut App, pane: PaneId, bytes: &str) {
    a.update(AppEvent::Pty(
        pane,
        PtyEvent::Output(bytes.as_bytes().to_vec()),
    ));
}

#[test]
fn the_pane_stays_with_a_mark_for_every_end() {
    for (status, mark) in [
        (Some(0), "[claude finished (exit code 0)]"),
        (Some(2), "[claude finished (exit code 2)]"),
        (Some(130), "[claude finished (exit code 130)]"),
        (None, "[claude finished]"),
    ] {
        let (mut a, pane) = agent();
        let tabs = a.tab_count();
        end(&mut a, pane, status);
        assert!(a.pane(pane).is_some(), "{status:?}: the pane closed");
        assert_eq!(a.tab_count(), tabs, "{status:?}");
        let screen = rows(&a, pane);
        assert!(screen.iter().any(|r| r == mark), "{status:?}: {screen:?}");
    }
}

#[test]
fn the_mark_is_on_a_row_of_its_own_below_the_last_text() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    let screen = rows(&a, pane);
    assert_eq!(&screen[0], "hello");
    assert_eq!(&screen[1], "[claude finished (exit code 0)]", "{screen:?}");
}

#[test]
fn the_mark_stands_after_the_alternate_screen_a_colour_and_a_scroll_region() {
    let (mut a, pane) = agent();
    // The program draws a full-screen view with a colour on and a scroll
    // region set, and never cleans up.
    let rows_n = usize::from(a.pane(pane).unwrap().screen_size().rows);
    let region = format!("\x1b[?1049h\x1b[31m\x1b[3;{}r\x1b[3;1Hbody", rows_n - 1);
    feed(&mut a, pane, &region);
    end(&mut a, pane, Some(0));
    let screen = rows(&a, pane);
    let at = screen
        .iter()
        .position(|r| r == "[claude finished (exit code 0)]")
        .unwrap_or_else(|| panic!("{screen:?}"));
    assert!(
        screen[at - 1].contains("body"),
        "right under the text: {screen:?}"
    );
    let cell = a
        .pane(pane)
        .unwrap()
        .cell(u16::try_from(at).unwrap(), 0)
        .unwrap();
    assert_eq!(
        cell.fg,
        crate::core::pane::TermColor::Default,
        "no colour left on"
    );
}

#[test]
fn a_screen_full_of_text_scrolls_to_make_room_for_the_mark() {
    let (mut a, pane) = agent();
    let n = usize::from(a.pane(pane).unwrap().screen_size().rows);
    for i in 0..n {
        feed(&mut a, pane, &format!("line {i}\r\n"));
    }
    end(&mut a, pane, Some(0));
    let screen = rows(&a, pane);
    assert_eq!(
        screen.last().unwrap(),
        "[claude finished (exit code 0)]",
        "{screen:?}"
    );
    assert!(screen[n - 2].starts_with("line"), "{screen:?}");
}

#[test]
fn the_focus_does_not_move_when_an_agent_ends() {
    let (mut a, pane) = agent();
    // Another tab takes the focus; the agent's tab is not the shown one.
    press(&mut a, "tn");
    let (focused, tab) = (a.focused(), a.active_tab());
    assert_ne!(focused, pane);
    end(&mut a, pane, Some(0));
    assert_eq!((a.focused(), a.active_tab()), (focused, tab));
    assert!(a.pane(pane).is_some());
}

#[test]
fn a_split_pane_stays_where_it_is() {
    let (mut a, pane) = agent();
    press(&mut a, "wv");
    let before = a.tiling().panes.clone();
    assert_eq!(before.len(), 2);
    end(&mut a, pane, Some(1));
    assert_eq!(a.tiling().panes, before, "same panes, same places");
    assert!(rows(&a, pane).iter().any(|r| r.contains("exit code 1")));
}

#[test]
fn the_only_pane_stays_and_the_app_does_not_quit() {
    let mut a = launchable();
    // The agent has its own tab: closing the shell tab leaves it alone.
    let pane = spawns(&choose_row(&mut a, 1, 1_000))[0].0;
    let effects = first_output(&mut a, pane);
    land(&mut a, &effects);
    press(&mut a, "b1");
    press(&mut a, "tc");
    a.update_settled(key('y'));
    assert_eq!(a.tab_count(), 1);
    let effects = end(&mut a, pane, Some(0));
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Quit)),
        "{effects:?}"
    );
    assert!(a.pane(pane).is_some());
}

#[test]
fn the_mark_shows_in_a_narrow_pane() {
    let (mut a, pane) = agent();
    a.update(AppEvent::Resize { cols: 40, rows: 12 });
    end(&mut a, pane, Some(0));
    let shown = screen(&a, (40, 12));
    assert!(
        shown.iter().any(|r| r == "[claude finished (exit code 0)]"),
        "{shown:?}"
    );
}

#[test]
fn the_board_and_the_notice_say_how_it_ended() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Done));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("claude finished (exit code 0)")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn the_pane_remembers_what_ran() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(3));
    let ended = a.ended(pane).expect("the pane records its end");
    assert!(ended.marked);
    assert_eq!(
        ended.ran,
        Some(crate::app::ended::Ran::Agent {
            program: "claude",
            status: Some(3),
            signal: None,
            stopped: false,
            task: TaskId(1),
        })
    );
    // A second exit changes nothing and writes no second mark.
    let before = rows(&a, pane);
    end(&mut a, pane, None);
    assert_eq!(rows(&a, pane), before);
}

/// The board opened on the task, ready to answer its keys.
fn board_of(a: &mut App) {
    reopen(a);
}

#[test]
fn stopped_from_the_board_the_pane_stays_and_says_so() {
    let (mut a, pane) = agent();
    board_of(&mut a);
    a.update_settled(key('x'));
    let effects = at(&mut a, 30_000, key('y'));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ClosePane(p) if *p == pane)),
        "the process is killed: {effects:?}"
    );
    assert!(a.pane(pane).is_some(), "the pane stays");
    assert!(
        rows(&a, pane)
            .iter()
            .any(|r| r == "[claude stopped from the board]"),
        "{:?}",
        rows(&a, pane)
    );
    assert_eq!(term_of(&a, 1).end.map(|e| e.0), Some(End::Cancelled));
    // What the dying process reports changes nothing and adds no second mark.
    let before = rows(&a, pane);
    a.update(AppEvent::Pty(pane, PtyEvent::Status(137)));
    a.update(AppEvent::Pty(pane, PtyEvent::Exited));
    assert_eq!(rows(&a, pane), before);
    assert_eq!(a.board_tiles()[0].chip.label(), "cancelled");
}

#[test]
fn the_only_pane_can_be_stopped_from_the_board_and_stays() {
    let (mut a, pane) = agent();
    press(&mut a, "b1");
    press(&mut a, "tc");
    a.update_settled(key('y'));
    assert_eq!(a.tab_count(), 1);
    board_of(&mut a);
    a.update_settled(key('x'));
    at(&mut a, 30_000, key('y'));
    assert!(a.pane(pane).is_some(), "{:?} {:?}", a.notice(), a.input());
    assert!(rows(&a, pane).iter().any(|r| r.contains("stopped")));
}

#[test]
fn output_after_the_end_does_not_touch_the_kept_screen() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    let before = rows(&a, pane);
    feed(&mut a, pane, "late\r\n");
    assert_eq!(rows(&a, pane), before);
}

#[test]
fn a_key_typed_in_an_ended_pane_is_said_not_swallowed() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    for event in [key('x'), AppEvent::Paste("text".into())] {
        let effects = a.update(event);
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::WritePty(..))),
            "{effects:?}"
        );
        let notice = a.notice().expect("a notice");
        assert!(notice.contains("Ctrl+Space w q"), "{notice}");
        assert!(notice.contains("claude"), "{notice}");
    }
    // The prefix key sent as itself has nowhere to go either.
    a.update(ctrl_space());
    let effects = a.update(ctrl_space());
    assert!(!effects.iter().any(|e| matches!(e, Effect::WritePty(..))));
    assert!(a.notice().is_some_and(|n| n.contains("Ctrl+Space w q")));
}

#[test]
fn copy_mode_and_the_close_keys_work_in_an_ended_pane() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    press(&mut a, "[");
    assert!(matches!(a.input(), InputMode::Copy(_)), "{:?}", a.input());
    a.update(esc());
    press(&mut a, "wq");
    assert_eq!(a.input(), InputMode::Confirm(Confirm::ClosePane));
    let effects = a.update(key('y'));
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ClosePane(p) if *p == pane))
    );
    assert!(a.pane(pane).is_none(), "only the user's close removes it");
}

#[test]
fn the_last_ended_pane_asks_to_quit_instead_of_quitting() {
    let (mut a, pane) = agent();
    press(&mut a, "b1");
    press(&mut a, "tc");
    a.update_settled(key('y'));
    end(&mut a, pane, Some(0));
    press(&mut a, "wq");
    assert_eq!(a.input(), InputMode::Confirm(Confirm::Quit));
}

#[test]
fn an_ended_pane_is_not_a_running_job_when_quitting() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    assert_eq!(press(&mut a, "q"), vec![Effect::ListRunning]);
    a.update(AppEvent::StillRunning(Vec::new()));
    assert_eq!(a.status_label(80), None, "nothing is named as running");
    assert!(a.pane(pane).is_some());
}

#[test]
fn an_ordinary_shell_still_closes_when_it_exits() {
    let (mut a, pane) = agent();
    let shell = PaneId::FIRST;
    end(&mut a, pane, Some(0));
    let effects = a.update(AppEvent::Pty(shell, PtyEvent::Exited));
    assert!(a.pane(shell).is_none(), "the shell closed");
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::Quit)),
        "{effects:?}"
    );
    assert!(
        a.pane(pane).is_some(),
        "only the finished pane is left, and stays"
    );
}

#[test]
fn relaunching_the_task_leaves_the_old_pane_and_does_not_ask_to_share() {
    let (mut a, old) = agent();
    end(&mut a, old, Some(0));
    reopen(&mut a);
    let tabs = a.tab_count();
    let effects = choose_row(&mut a, 2, 9_000);
    assert_eq!(
        spawns(&effects).len(),
        1,
        "no question, one launch: {effects:?}"
    );
    assert!(a.pane(old).is_some(), "the old pane is the user's to close");
    assert_eq!(a.tab_count(), tabs + 1, "the new agent has its own tab");
    assert_eq!(term_of(&a, 1).program, "codex");
}

#[test]
fn the_task_still_jumps_to_its_ended_pane() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    press(&mut a, "b1");
    assert_ne!(a.focused(), pane);
    reopen(&mut a);
    a.update_settled(enter());
    assert_eq!(a.focused(), pane);
}

#[test]
fn an_ended_pane_does_not_hold_back_removing_the_worktree() {
    let (mut a, pane) = agent();
    reopen(&mut a);
    assert!(a.task_live(TaskId(1), TREE), "a running agent does");
    end(&mut a, pane, Some(0));
    a.update(AppEvent::Cwd(pane, TREE.into()));
    assert!(!a.task_live(TaskId(1), TREE), "a finished one does not");
}

#[test]
fn the_record_does_not_depend_on_the_task_link() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    a.task_links.clear();
    assert!(a.pane(pane).is_some());
    a.update(key('x'));
    assert!(
        a.notice().is_some_and(|n| n.contains("claude")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_failed_update_tab_is_kept_as_before_and_its_keys_still_go_to_it() {
    let (mut a, id) = super::update_install::started();
    a.update(AppEvent::Pty(id, PtyEvent::Status(101)));
    a.update(AppEvent::Pty(id, PtyEvent::Exited));
    assert!(a.pane(id).is_some(), "a failed update stays");
    assert!(matches!(
        a.ended(id).and_then(|e| e.ran.clone()),
        Some(crate::app::ended::Ran::Update {
            installed: false,
            ..
        })
    ));
    let effects = a.update(key('x'));
    assert_eq!(effects, vec![Effect::WritePty(id, b"x".to_vec())]);
}

fn feed_bytes(a: &mut App, pane: PaneId, bytes: &[u8]) {
    a.update(AppEvent::Pty(pane, PtyEvent::Output(bytes.to_vec())));
}

const MARK0: &str = "[claude finished (exit code 0)]";

#[test]
fn an_ended_pane_is_never_offered_or_accepted_as_a_run_target() {
    let (mut a, pane) = agent();
    assert!(a.shell_panes_in(&a.tabs[a.active_tab()]).contains(&pane));
    end(&mut a, pane, Some(0));
    let tab = &a.tabs[a.active_tab()];
    assert!(!a.shell_panes_in(tab).contains(&pane));
    assert_eq!(a.default_run_target_in(tab).filter(|p| *p == pane), None);
    // The program may end while the question is open: the check at the time
    // of typing refuses, and nothing is written.
    let refused = a.frame_bytes(pane, "ls").expect_err("refused");
    assert!(refused.notice.contains("has ended"), "{}", refused.notice);
}

#[test]
fn focus_reports_do_not_reach_an_ended_pane() {
    let (mut a, pane) = agent();
    feed(&mut a, pane, "\x1b[?1004h");
    end(&mut a, pane, Some(0));
    for focused in [false, true] {
        let effects = a.update(AppEvent::WindowFocus(focused));
        assert!(
            !effects.iter().any(|e| matches!(e, Effect::WritePty(..))),
            "{effects:?}"
        );
    }
}

#[test]
fn leftover_modes_are_reset_and_the_last_full_screen_frame_stays_visible() {
    let (mut a, pane) = agent();
    feed(
        &mut a,
        pane,
        "\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[2;1Hlast frame",
    );
    end(&mut a, pane, Some(0));
    let emu = a.pane(pane).unwrap();
    assert_eq!(emu.mouse_facts(), crate::core::mouse::MouseFacts::default());
    assert!(!emu.modes().bracketed_paste);
    let screen = rows(&a, pane);
    let at = screen
        .iter()
        .position(|r| r == MARK0)
        .unwrap_or_else(|| panic!("{screen:?}"));
    assert!(screen[at - 1].contains("last frame"), "{screen:?}");
    // The wheel scrolls the history instead of writing arrows to nobody.
    let wheel = MouseEvent {
        kind: MouseEventKind::ScrollUp,
        column: 2,
        row: 3,
        modifiers: KeyModifiers::NONE,
    };
    let effects = a.update(AppEvent::Mouse(wheel));
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::WritePty(..))),
        "{effects:?}"
    );
    assert!(
        a.scrolled_by(pane).is_some_and(|n| n > 0),
        "{:?}",
        a.scrolled_by(pane)
    );
}

#[test]
fn mouse_tracking_on_the_main_screen_is_reset_too() {
    let (mut a, pane) = agent();
    feed(&mut a, pane, "\x1b[?1000h\x1b[?1004h");
    end(&mut a, pane, Some(0));
    let emu = a.pane(pane).unwrap();
    assert_eq!(emu.mouse_facts(), crate::core::mouse::MouseFacts::default());
    assert!(!emu.focus_reports());
}

#[test]
fn a_pane_is_kept_with_no_task_and_says_so_right() {
    let (mut a, pane) = agent();
    a.task_links.clear();
    end(&mut a, pane, Some(2));
    assert!(a.pane(pane).is_some(), "the task is gone, the pane is not");
    assert!(rows(&a, pane).contains(&"[claude finished (exit code 2)]".to_owned()));
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("claude finished (exit code 2)")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn a_pane_is_kept_when_its_link_was_trimmed() {
    let (mut a, first) = agent();
    end(&mut a, first, None);
    // Nine later agents end; the task keeps the links of the last 8 only.
    let mut last = first;
    for round in 0..9u64 {
        reopen(&mut a);
        let ms = 20_000 + round * 20_000;
        let pane = spawns(&choose_row(&mut a, 1, ms))[0].0;
        let effects = first_output(&mut a, pane);
        land(&mut a, &effects);
        end(&mut a, pane, Some(0));
        last = pane;
    }
    assert!(a.task_links[&task_key(1)].len() <= 8);
    assert!(a.pane(first).is_some(), "the first pane is still open");
    assert!(rows(&a, first).iter().any(|r| r == "[claude finished]"));
    assert!(a.pane(last).is_some());
}

#[test]
fn the_exit_after_the_user_closed_the_pane_is_ignored() {
    let (mut a, pane) = agent();
    press(&mut a, "wq");
    a.update(key('y'));
    assert!(a.pane(pane).is_none());
    for event in [
        PtyEvent::Output(b"late".to_vec()),
        PtyEvent::Status(0),
        PtyEvent::Exited,
    ] {
        assert_eq!(a.update(AppEvent::Pty(pane, event)), Vec::new());
    }
}

#[test]
fn a_half_written_escape_or_character_does_not_spoil_the_mark() {
    for half in [&b"\x1b[3"[..], b"\x1b]0;ti", b"\xe2\x82", b"\x1b"] {
        let (mut a, pane) = agent();
        feed_bytes(&mut a, pane, half);
        end(&mut a, pane, Some(0));
        let screen = rows(&a, pane);
        assert!(screen.iter().any(|r| r == MARK0), "{half:?}: {screen:?}");
    }
}

#[test]
fn the_runtime_is_told_when_a_pane_ended() {
    let (mut a, pane) = agent();
    let effects = end(&mut a, pane, Some(0));
    assert!(effects.contains(&Effect::PaneEnded(pane)), "{effects:?}");
    let (mut a, pane) = agent();
    board_of(&mut a);
    a.update_settled(key('x'));
    let effects = at(&mut a, 30_000, key('y'));
    let at_of = |e: Effect| effects.iter().position(|x| *x == e);
    assert!(
        at_of(Effect::PaneEnded(pane)) > at_of(Effect::ClosePane(pane)),
        "told after the kill: {effects:?}"
    );
}

#[test]
fn a_program_killed_by_a_signal_says_so() {
    let (mut a, pane) = agent();
    a.update(AppEvent::Pty(pane, PtyEvent::Signal("Terminated".into())));
    end(&mut a, pane, Some(1));
    assert!(
        rows(&a, pane).contains(&"[claude was killed (Terminated)]".to_owned()),
        "{:?}",
        rows(&a, pane)
    );
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("claude was killed (Terminated)"))
    );
}

#[test]
fn typing_in_a_pane_whose_program_was_killed_says_killed() {
    let (mut a, pane) = agent();
    a.update(AppEvent::Pty(pane, PtyEvent::Signal("Terminated".into())));
    end(&mut a, pane, Some(1));
    a.update(key('x'));
    let said = a.notice().unwrap_or_default();
    assert!(said.contains("claude was killed"), "{said}");
    assert!(!said.contains("finished"), "{said}");
}

#[test]
fn a_paste_in_an_ended_pane_redraws_the_notice() {
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    press(&mut a, "[");
    a.update(esc());
    assert_eq!(a.notice(), None);
    a.take_dirty();
    a.update(AppEvent::Paste("text".into()));
    assert!(a.notice().is_some());
    assert!(a.take_dirty(), "a notice nobody redraws is not shown");
}

#[test]
fn the_close_keys_show_at_40_and_80_columns() {
    for cols in [40u16, 80] {
        let (mut a, pane) = agent();
        a.update(AppEvent::Resize { cols, rows: 12 });
        end(&mut a, pane, Some(0));
        let ending = screen(&a, (cols, 12)).pop().unwrap();
        assert!(ending.contains("Ctrl+Space w q"), "{cols}: {ending:?}");
        a.update(key('x'));
        let typed = screen(&a, (cols, 12)).pop().unwrap();
        assert!(typed.contains("Ctrl+Space w q"), "{cols}: {typed:?}");
    }
}

// The close keys act on the focused pane: named while another pane has the
// focus, they would close the wrong one.
#[test]
fn the_notice_names_the_close_keys_only_when_the_ended_pane_has_the_focus() {
    let (mut a, pane) = agent();
    press(&mut a, "tn");
    assert_ne!(a.focused(), pane);
    end(&mut a, pane, Some(0));
    assert_eq!(
        a.notice(),
        Some("tasks: claude finished (exit code 0); its pane stays open")
    );
    let (mut a, pane) = agent();
    end(&mut a, pane, Some(0));
    assert_eq!(
        a.notice(),
        Some("Ctrl+Space w q closes this pane · claude finished (exit code 0)")
    );
}
