//! What the approval prompt draws, as rows, and whether it can show everything
//! the user would approve. The renderer and the `y` key both ask this module,
//! so what is drawn and what may be approved cannot drift apart.
//!
//! A prompt is approved only when its whole text (the path, or every line of
//! the command) is on screen. Otherwise it draws a short "too small" notice
//! and `y` does nothing until the pane is enlarged; `n`, Esc and Ctrl+C still
//! deny.

use super::{
    BlockWhy, ChatState,
    approval::{ApprovalPrompt, HELD_ALONE_KEYS, HELD_KEYS},
    wrap::wrap_ranges,
};
use crate::core::width::cut;

/// The most rows of the command drawn.
pub const MAX_COMMAND_ROWS: usize = 6;
/// The most rows of command `prompt` may take. A command of `run_command`
/// takes what its scripts need: the pane's height is its only limit.
fn command_cap(prompt: &ApprovalPrompt) -> usize {
    match prompt.whole_command {
        true => usize::from(u16::MAX),
        false => MAX_COMMAND_ROWS,
    }
}

/// The most rows of notice `wanted` plans for.
const NOTICE_ROOM: usize = 12;
/// What the prompt says when it cannot show the whole text.
pub const TOO_SMALL: &str = "pane too small to show it all: enlarge it or press n";
/// What it says when the prompt is over the row cap: height does not help.
pub const TOO_WIDE_TEXT: &str = "prompt too long for this pane: widen the pane or press n";
/// What leads the keys line while the prompt does not answer yet.
pub const NOT_ARMED: &str = "…";
/// How a tab is drawn.
const TAB: char = '→';

/// What a row of the prompt holds.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Part {
    Head(String),
    Command(String),
    /// Why a `run` command was not run directly. Advice only: it is drawn
    /// when there is a spare row and never changes whether the command fits.
    Why(String),
    /// A fact the user must see before answering (see
    /// [`ApprovalPrompt::notice`]); counted by [`fits`].
    Notice(String),
    Marker(String),
    Keys(String),
}

/// The command as rows `width` columns wide, one or more per logical line.
pub(crate) fn command_rows(command: &str, width: usize) -> Vec<String> {
    command
        .split('\n')
        .flat_map(|line| {
            let chars: Vec<char> = line
                .chars()
                .filter(|c| *c != '\r')
                .map(|c| if c == '\t' { TAB } else { c })
                .collect();
            wrap_ranges(&chars, width)
                .into_iter()
                .map(|range| chars[range].iter().collect::<String>())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether `why` is a reason of the GitHub block.
fn is_block(why: &str) -> bool {
    [BlockWhy::Marker, BlockWhy::NewerRows]
        .iter()
        .any(|block| why == block.reason() || why == block.read_ask())
}

/// The rows when the whole command fits in `height` rows, else `None`.
fn full_rows(prompt: &ApprovalPrompt, width: usize, height: usize) -> Option<Vec<Part>> {
    let rows = command_rows(&prompt.command, width.max(1));
    let notes = prompt
        .notice
        .as_deref()
        .map(|text| command_rows(text, width.max(1)))
        .unwrap_or_default();
    let head = Part::Head(prompt.target.clone());
    // The notice has its own budget on top of the command's.
    let room = |height: usize| {
        (height - 2)
            .saturating_sub(notes.len())
            .min(command_cap(prompt))
    };
    match height {
        0 | 1 => None,
        2 if rows.len() == 1 && notes.is_empty() => {
            Some(vec![head, Part::Command(rows[0].clone())])
        }
        2 => None,
        _ if height - 2 < notes.len() || rows.len() > room(height) => None,
        _ => {
            let spare = rows.len() < room(height);
            // The reason of the GitHub block, or of a command that cannot run,
            // must not vanish in a short pane: with no spare row it leads the
            // head row, ahead of the target.
            let held = [HELD_KEYS, HELD_ALONE_KEYS].contains(&prompt.keys);
            let stays = |why: &&str| !spare && (is_block(why) || held);
            let head = match prompt.why.as_deref().filter(stays) {
                Some(why) => Part::Head(cut(&format!("{why} - {}", prompt.target), width)),
                None => head,
            };
            let mut out = vec![head];
            out.extend(rows.into_iter().map(Part::Command));
            out.extend(notes.into_iter().map(Part::Notice));
            if let Some(why) = prompt.why.as_deref().filter(|_| spare) {
                out.push(Part::Why(cut(why, width)));
            }
            let keys = match prompt.armed {
                true => prompt.keys.to_owned(),
                false => format!("{NOT_ARMED} {}", prompt.keys),
            };
            out.push(Part::Keys(keys));
            Some(out)
        }
    }
}

/// The rows of the prompt for `width` x `height`, at most `height` of them.
/// Everything the user would approve is shown, or the prompt says the pane is
/// too small; text is never cut off silently.
pub fn parts(prompt: &ApprovalPrompt, width: usize, height: usize) -> Vec<Part> {
    full_rows(prompt, width, height).unwrap_or_else(|| {
        // Over the cap because the text wraps, a taller pane does not help but
        // a wider one does.
        let wide = full_rows(prompt, WIDE, row_cap(prompt)).is_some();
        let marker = if wide && full_rows(prompt, width, row_cap(prompt)).is_none() {
            TOO_WIDE_TEXT
        } else {
            TOO_SMALL
        };
        match height {
            0 => Vec::new(),
            1 => vec![Part::Marker(marker.to_owned())],
            _ => vec![
                Part::Head(prompt.target.clone()),
                Part::Marker(marker.to_owned()),
            ],
        }
    })
}

/// The most rows `wanted` plans for.
fn row_cap(prompt: &ApprovalPrompt) -> usize {
    command_cap(prompt) + 3 + NOTICE_ROOM
}

/// A width at which text that only wraps too much would fit the cap.
const WIDE: usize = 1000;

/// The rows the whole prompt wants at `width`.
pub fn wanted(prompt: &ApprovalPrompt, width: usize) -> usize {
    full_rows(prompt, width, row_cap(prompt)).map_or(2, |rows| rows.len())
}

/// Whether the prompt shows all of its text in a chat pane `width` x
/// `pane_height`. The chat pane gives the prompt `wanted` rows, less when the
/// pane is short (it keeps a transcript row), and `parts` is asked for exactly
/// that many: the same call the renderer makes.
pub fn fits(prompt: &ApprovalPrompt, width: usize, pane_height: usize) -> bool {
    let height = u16::try_from(pane_height).unwrap_or(u16::MAX);
    let rows = ChatState::clamp_composer_rows(wanted(prompt, width), height);
    full_rows(prompt, width, usize::from(rows)).is_some()
}

#[cfg(test)]
mod tests {
    use unicode_width::UnicodeWidthStr;

    use super::*;
    use crate::core::ai::chat::approval::EXEC_TARGET;
    use crate::core::ai::chat::approval::{HELD_KEYS, READ_KEYS, RUN_KEYS};

    fn run(command: &str) -> ApprovalPrompt {
        ApprovalPrompt {
            whole_command: false,
            target: "run in pane 1".into(),
            command: command.into(),
            keys: RUN_KEYS,
            armed: true,
            why: None,
            notice: None,
        }
    }

    fn explained(command: &str) -> ApprovalPrompt {
        ApprovalPrompt {
            whole_command: false,
            why: Some("shell metacharacter: `&&`".into()),
            ..run(command)
        }
    }

    fn read(path: &str) -> ApprovalPrompt {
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

    // A pane that cannot run the command offers no `y`: the reason leads the
    // head row when it has no row of its own, and the keys keep theirs.
    #[test]
    fn a_held_command_keeps_its_reason_and_its_keys_in_a_short_pane() {
        let p = ApprovalPrompt {
            whole_command: false,
            target: "cannot run in pane 3".into(),
            keys: HELD_KEYS,
            ..explained("git status")
        };
        let rows = parts(&p, 80, 3);
        let head = "shell metacharacter: `&&` - cannot run in pane 3";
        assert_eq!(rows[0], Part::Head(head.into()));
        assert_eq!(rows[1], Part::Command("git status".into()));
        assert_eq!(rows[2], Part::Keys(HELD_KEYS.to_owned()));
    }

    fn noticed(command: &str, notice: &str) -> ApprovalPrompt {
        ApprovalPrompt {
            whole_command: false,
            notice: Some(notice.into()),
            ..run(command)
        }
    }

    // The notice is not advice: it is part of what the user approves, so the
    // prompt that cannot show it all is not answerable.
    #[test]
    fn a_notice_is_drawn_after_the_command_and_counts_for_fits() {
        let p = noticed("cargo test", "network is on\nthe output goes to the model");
        let rows = parts(&p, 60, 12);
        assert_eq!(
            rows,
            [
                Part::Head("run in pane 1".into()),
                Part::Command("cargo test".into()),
                Part::Notice("network is on".into()),
                Part::Notice("the output goes to the model".into()),
                Part::Keys(RUN_KEYS.to_owned()),
            ]
        );
        assert!(fits(&p, 60, 12));
        assert_eq!(wanted(&p, 60), 5);
        // head + command + two notice rows + keys = 5 rows.
        assert!(!fits(&p, 60, 4));
    }

    #[test]
    fn a_full_command_budget_still_leaves_room_for_the_notice() {
        let six = (1..=6)
            .map(|n| format!("echo {n}"))
            .collect::<Vec<_>>()
            .join("\n");
        let p = noticed(&six, "one\ntwo");
        assert!(fits(&p, 60, 20));
        let seven = noticed("1\n2\n3\n4\n5\n6\n7", "one");
        assert!(!fits(&seven, 60, 20));
    }

    // A command of `run_command` may need many rows for its scripts: it is
    // answerable as soon as the pane holds all of it.
    #[test]
    fn a_command_ask_with_long_scripts_fits_a_big_enough_pane_only() {
        let script = format!("vite build\nin .\nscript build: {}", "x".repeat(2000));
        for target in [
            EXEC_TARGET.to_owned(),
            format!("worker 1/1 code a>b: {EXEC_TARGET}"),
        ] {
            let p = ApprovalPrompt {
                whole_command: true,
                target,
                ..noticed(&script, "one\ntwo")
            };
            assert!(!fits(&p, 80, 24));
            assert!(matches!(&parts(&p, 80, 24)[1], Part::Marker(m) if m == TOO_SMALL));
            assert!(fits(&p, 80, 40));
            let rows = parts(
                &p,
                80,
                usize::from(ChatState::clamp_composer_rows(wanted(&p, 80), 40)),
            );
            let drawn: String = rows
                .iter()
                .filter_map(|row| match row {
                    Part::Command(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            assert_eq!(drawn.matches('x').count(), 2000);
        }
        // Any other prompt keeps the cap of six rows.
        assert!(!fits(&noticed(&script, "one"), 80, 200));
    }

    #[test]
    fn a_notice_wider_than_the_pane_wraps_and_is_never_cut() {
        let p = noticed("ls", &"word ".repeat(10));
        let rows = parts(&p, 20, 20);
        let drawn: String = rows
            .iter()
            .filter_map(|r| match r {
                Part::Notice(t) => Some(t.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("");
        assert_eq!(drawn.split_whitespace().count(), 10, "{rows:?}");
    }

    #[test]
    fn a_prompt_that_is_not_armed_shows_dots_before_the_keys() {
        let mut p = run("ls");
        p.armed = false;
        assert_eq!(
            parts(&p, 40, 8).last(),
            Some(&Part::Keys(format!("\u{2026} {RUN_KEYS}")))
        );
        p.armed = true;
        assert_eq!(
            parts(&p, 40, 8).last(),
            Some(&Part::Keys(RUN_KEYS.to_owned()))
        );
    }

    #[test]
    fn a_short_command_fits_a_roomy_pane() {
        assert!(fits(&run("cd x"), 40, 12));
        assert!(fits(&read("/home/u/a.txt"), 40, 12));
    }

    // `read ` and 100 characters at width 20 take 6 rows; with the head and the
    // keys that is 8, and a pane keeps a row for the transcript.
    #[test]
    fn a_long_path_in_a_narrow_pane_needs_a_tall_enough_pane() {
        let p = read(&"a".repeat(100));
        for height in [1, 3, 6, 8] {
            assert!(!fits(&p, 20, height), "{height}");
        }
        assert!(fits(&p, 20, 9));
        // More than six rows of text never fit.
        assert!(!fits(&read(&"a".repeat(150)), 20, 60));
    }

    #[test]
    fn a_five_row_pane_at_width_40_cannot_hold_a_three_line_command() {
        let p = run("echo a\necho b\necho c");
        // head + 3 rows + keys = 5 rows, but the composer may not take the
        // last transcript row: 4 at most in a 5-row pane.
        assert!(!fits(&p, 40, 5));
        assert!(fits(&p, 40, 6));
    }

    #[test]
    fn a_pane_of_three_rows_or_fewer_fits_at_most_a_one_line_command() {
        for height in 0..=3 {
            assert!(!fits(&run("a\nb"), 40, height), "{height}");
        }
        assert!(!fits(&run("ls"), 40, 1));
        assert!(fits(&run("ls"), 40, 3));
    }

    #[test]
    fn a_command_over_the_row_budget_never_fits_however_tall_the_pane() {
        let command = (1..=7).map(|n| format!("echo {n}")).collect::<Vec<_>>();
        assert!(!fits(&run(&command.join("\n")), 40, 60));
        assert!(fits(&run(&command[..6].join("\n")), 40, 60));
    }

    #[test]
    fn growing_the_pane_makes_it_fit_again() {
        let p = read(&"a".repeat(100));
        assert!(!fits(&p, 20, 8));
        assert!(fits(&p, 20, 12));
        assert!(!fits(&p, 20, 6));
        assert!(fits(&p, 120, 6));
    }

    #[test]
    fn when_it_does_not_fit_the_rows_say_so_and_never_cut_the_text() {
        let p = read(&"a".repeat(100));
        for height in 1..=7 {
            let rows = parts(&p, 20, height);
            assert!(
                rows.iter()
                    .any(|r| matches!(r, Part::Marker(t) if t == TOO_SMALL)),
                "{height}: {rows:?}"
            );
            assert!(!rows.iter().any(|r| matches!(r, Part::Command(_))));
        }
    }

    // What `fits` says is what `parts` draws.
    #[test]
    fn fits_agrees_with_the_rows_drawn() {
        use crate::core::ai::chat::ChatState;
        for command in ["ls", "a\nb\nc", &"x".repeat(90), "1\n2\n3\n4\n5\n6\n7"] {
            let p = run(command);
            for width in [10, 20, 40, 80] {
                for height in 0..=14usize {
                    let wanted = wanted(&p, width);
                    let rows = usize::from(ChatState::clamp_composer_rows(
                        wanted,
                        u16::try_from(height).unwrap(),
                    ));
                    let drawn = parts(&p, width, rows);
                    let whole = drawn.iter().any(|r| matches!(r, Part::Command(_)));
                    assert_eq!(
                        fits(&p, width, height),
                        whole,
                        "{command:?} {width}x{height}"
                    );
                }
            }
        }
    }

    // The reason is cut by display columns, so wide characters get the ellipsis.
    #[test]
    fn a_wide_reason_is_clipped_to_the_columns() {
        use unicode_width::UnicodeWidthStr;
        for (text, width, want) in [
            ("abcdef", 6, "abcdef"),
            ("abcdefg", 6, "abcde…"),
            ("日本語日本語", 12, "日本語日本語"),
            ("日本語日本語", 6, "日本…"),
            ("日本語日本語", 5, "日本…"),
            ("日本語日本語", 4, "日…"),
            ("aあ", 2, "a…"),
            ("abc", 0, ""),
        ] {
            let got = cut(text, width);
            assert_eq!(got, want, "{text:?} {width}");
            assert!(got.width() <= width, "{text:?} {width}");
        }
    }

    // `fits` is the same with or without a reason, for every command length.
    #[test]
    fn fits_does_not_depend_on_the_reason_for_one_to_seven_rows() {
        for rows in 1..=7usize {
            let command = (1..=rows)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("\n");
            for width in [10, 20, 80] {
                for height in 0..=14usize {
                    let plain = run(&command);
                    let why = explained(&command);
                    assert_eq!(
                        fits(&plain, width, height),
                        fits(&why, width, height),
                        "{rows} rows {width}x{height}"
                    );
                }
            }
        }
    }

    // The longest run-list reason (a 24-character token plus the ellipsis)
    // is drawn whole at 62 and 80 columns, never clipped.
    #[test]
    fn the_run_list_reason_is_never_clipped_at_62_and_80_columns() {
        let token = format!("{}…", "a".repeat(24));
        let why = format!("`{token}` is not on the run list");
        for width in [62, 80] {
            let mut prompt = explained("cd a");
            prompt.why = Some(why.clone());
            let rows = parts(&prompt, width, 12);
            assert!(rows.contains(&Part::Why(why.clone())), "{width}: {rows:?}");
        }
    }

    // The reason sits between the command and the keys when there is room.
    #[test]
    fn the_reason_is_drawn_between_the_command_and_the_keys() {
        let rows = parts(&explained("cd a && ls"), 60, 12);
        assert_eq!(
            rows,
            [
                Part::Head("run in pane 1".into()),
                Part::Command("cd a && ls".into()),
                Part::Why("shell metacharacter: `&&`".into()),
                Part::Keys(RUN_KEYS.to_owned()),
            ]
        );
        // The same prompt without a reason has one row less.
        assert_eq!(parts(&run("cd a && ls"), 60, 12).len(), 3);
        assert_eq!(wanted(&explained("cd a"), 60), wanted(&run("cd a"), 60) + 1);
    }

    // The reason is advice: it never takes the room the command needs, and
    // it never changes whether the command fits.
    #[test]
    fn the_reason_never_changes_whether_the_command_fits() {
        for command in ["ls", "a\nb\nc", &"x".repeat(90), "1\n2\n3\n4\n5\n6\n7"] {
            for width in [10, 20, 40, 80] {
                for height in 0..=14usize {
                    assert_eq!(
                        fits(&explained(command), width, height),
                        fits(&run(command), width, height),
                        "{command:?} {width}x{height}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_pane_with_no_spare_row_drops_the_reason_and_keeps_the_command() {
        // head + command + keys = 3 rows: a pane of 4 gives the composer 3.
        let rows = parts(&explained("ls"), 40, 3);
        assert_eq!(rows.len(), 3);
        assert!(!rows.iter().any(|r| matches!(r, Part::Why(_))), "{rows:?}");
        assert!(rows.contains(&Part::Command("ls".into())));
        // The full budget of command rows leaves no room for it either.
        let six = (1..=6).map(|n| format!("echo {n}")).collect::<Vec<_>>();
        let rows = parts(&explained(&six.join("\n")), 40, MAX_COMMAND_ROWS + 2);
        assert!(!rows.iter().any(|r| matches!(r, Part::Why(_))), "{rows:?}");
    }

    #[test]
    fn the_newer_rows_reason_survives_a_pane_with_no_spare_row_too() {
        for why in [BlockWhy::NewerRows.reason(), BlockWhy::NewerRows.read_ask()] {
            let blocked = ApprovalPrompt {
                whole_command: false,
                why: Some(why.into()),
                ..read("src/main.rs")
            };
            let rows = parts(&blocked, 80, 3);
            assert!(
                matches!(&rows[0], Part::Head(h) if h.starts_with(why)),
                "{rows:?}"
            );
        }
    }

    #[test]
    fn the_block_reason_survives_a_pane_with_no_spare_row() {
        use super::super::approval::GITHUB_READ_ASK;
        let blocked = ApprovalPrompt {
            whole_command: false,
            why: Some(GITHUB_READ_ASK.into()),
            ..read("src/main.rs")
        };
        // head + command + keys: no spare row for a Why row.
        let rows = parts(&blocked, 80, 3);
        assert_eq!(rows.len(), 3);
        assert!(
            matches!(&rows[0], Part::Head(h) if h.starts_with(GITHUB_READ_ASK)),
            "{rows:?}"
        );
        assert!(rows.contains(&Part::Command("read src/main.rs".into())));
        assert_eq!(fits(&blocked, 80, 4), fits(&read("src/main.rs"), 80, 4));
        // Narrow: the head is clipped to the width, never wider.
        let rows = parts(&blocked, 30, 3);
        assert!(
            matches!(&rows[0], Part::Head(h) if h.width() <= 30),
            "{rows:?}"
        );
        // With a spare row it is the usual Why row and the head is untouched.
        let rows = parts(&blocked, 80, 4);
        assert!(rows.iter().any(|r| matches!(r, Part::Why(_))), "{rows:?}");
        assert_eq!(rows[0], Part::Head(blocked.target.clone()));
    }

    // Past the row cap more height does not help: the marker says to widen.
    #[test]
    fn a_prompt_over_the_row_cap_says_to_widen_the_pane() {
        let text = |rows: &[Part]| {
            rows.iter()
                .find_map(|r| match r {
                    Part::Marker(t) => Some(t.clone()),
                    _ => None,
                })
                .unwrap()
        };
        let long = noticed("ls", &"word ".repeat(400));
        let rows = parts(&long, 20, 40);
        assert!(text(&rows).contains("widen"), "{rows:?}");
        assert!(!fits(&long, 20, 40));
        let small = parts(&read(&"a".repeat(100)), 20, 4);
        assert_eq!(text(&small), TOO_SMALL);
    }

    #[test]
    fn a_reason_wider_than_the_pane_is_cut_with_an_ellipsis() {
        let rows = parts(&explained("ls"), 12, 8);
        assert!(rows.contains(&Part::Why("shell metac…".into())), "{rows:?}");
    }
}

#[cfg(test)]
mod width_golden {
    //! Golden output of the width-aware `clip` in this file, before it was shared.
    use super::*;

    const CASES: &[(&str, usize, &str)] = &[
        ("hello world", 0, ""),
        ("hello world", 1, "…"),
        ("hello world", 2, "h…"),
        ("hello world", 3, "he…"),
        ("hello world", 5, "hell…"),
        ("hello world", 7, "hello …"),
        ("hello world", 20, "hello world"),
        ("日本語テキスト", 0, ""),
        ("日本語テキスト", 1, "…"),
        ("日本語テキスト", 2, "…"),
        ("日本語テキスト", 3, "日…"),
        ("日本語テキスト", 5, "日本…"),
        ("日本語テキスト", 7, "日本語…"),
        ("日本語テキスト", 20, "日本語テキスト"),
        ("a日本b", 0, ""),
        ("a日本b", 1, "…"),
        ("a日本b", 2, "a…"),
        ("a日本b", 3, "a…"),
        ("a日本b", 5, "a日…"),
        ("a日本b", 7, "a日本b"),
        ("a日本b", 20, "a日本b"),
        ("abcde", 0, ""),
        ("abcde", 1, "…"),
        ("abcde", 2, "a…"),
        ("abcde", 3, "ab…"),
        ("abcde", 5, "abcde"),
        ("abcde", 7, "abcde"),
        ("abcde", 20, "abcde"),
        ("👨\u{200d}👩\u{200d}👧 x", 0, ""),
        ("👨\u{200d}👩\u{200d}👧 x", 1, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 2, "…"),
        ("👨\u{200d}👩\u{200d}👧 x", 3, "👨\u{200d}…"),
        ("👨\u{200d}👩\u{200d}👧 x", 5, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 7, "👨\u{200d}👩\u{200d}👧 x"),
        ("👨\u{200d}👩\u{200d}👧 x", 20, "👨\u{200d}👩\u{200d}👧 x"),
        ("❤\u{fe0f} ab", 0, ""),
        ("❤\u{fe0f} ab", 1, "…"),
        ("❤\u{fe0f} ab", 2, "❤\u{fe0f}…"),
        ("❤\u{fe0f} ab", 3, "❤\u{fe0f} …"),
        ("❤\u{fe0f} ab", 5, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 7, "❤\u{fe0f} ab"),
        ("❤\u{fe0f} ab", 20, "❤\u{fe0f} ab"),
        ("e\u{301}cole", 0, ""),
        ("e\u{301}cole", 1, "…"),
        ("e\u{301}cole", 2, "e\u{301}…"),
        ("e\u{301}cole", 3, "e\u{301}c…"),
        ("e\u{301}cole", 5, "e\u{301}cole"),
        ("e\u{301}cole", 7, "e\u{301}cole"),
        ("e\u{301}cole", 20, "e\u{301}cole"),
        ("a\u{1}b\tc", 0, ""),
        ("a\u{1}b\tc", 1, "…"),
        ("a\u{1}b\tc", 2, "a\u{1}…"),
        ("a\u{1}b\tc", 3, "a\u{1}b\t…"),
        ("a\u{1}b\tc", 5, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 7, "a\u{1}b\tc"),
        ("a\u{1}b\tc", 20, "a\u{1}b\tc"),
    ];

    #[test]
    fn output_is_pinned() {
        for (text, room, want) in CASES {
            assert_eq!(cut(text, *room), *want, "{text:?} in {room}");
        }
    }
}
