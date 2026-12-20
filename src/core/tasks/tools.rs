//! What the tools row of a tile says: the tools and the MCP servers its agent
//! called. Pure: the app brings the figures, the widget the colours.

use std::cmp::Reverse;

use crate::core::ai::{
    chat::{tool_use::ToolUse, wrap::text_width},
    sanitize,
};
use crate::core::width::cut_graphemes;

/// How a piece of the row is drawn.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ink {
    /// The frame of the row (the mark, the dots, `+3`, `no data`) and the
    /// calls with no known end.
    Plain,
    Running,
    Used,
    /// A server the agent has and did not call.
    Unused,
    Failed,
}

/// A piece of the row.
pub type Piece = (String, Ink);

const MARK: &str = "\u{2699} ";
/// The most columns of a name, and the fewest it is cut to.
const NAME_MAX: usize = 24;
const NAME_MIN: usize = 6;

/// A name from outside as one line of at most `width` columns.
fn named(name: &str, width: usize) -> String {
    let clean = sanitize::clean(name).replace(char::is_control, " ");
    cut_graphemes(&clean, width)
}

/// The call an agent runs: `read_file`, or `MCP github search_issues` with
/// `tool`, the tool of that server.
pub fn in_use(name: &str, tool: Option<&str>) -> String {
    let name = named(name, NAME_MAX);
    match tool {
        Some(tool) => format!("MCP {name} {}", named(tool, NAME_MAX)),
        None => name,
    }
}

/// `run_in_pane ×3 ✗1 ?2`, its name in at most `name` columns, after `▸` when
/// it runs: the colour is not the only sign.
fn entry(tool: &ToolUse, name: usize) -> Vec<Piece> {
    let runs = ["", "\u{25b8} "][usize::from(tool.running)];
    let kind = ["", "MCP "][usize::from(tool.server)];
    let mut text = format!("{runs}{kind}{}", named(&tool.name, name));
    if tool.done > 0 {
        text.push_str(&format!(" \u{d7}{}", tool.done));
    }
    let ink = match (tool.running, tool.calls()) {
        (true, _) => Ink::Running,
        (false, 0) => Ink::Unused,
        _ => Ink::Used,
    };
    let failed = (tool.failed > 0).then(|| (format!(" \u{2717}{}", tool.failed), Ink::Failed));
    let unknown = (tool.unknown > 0).then(|| (format!(" ?{}", tool.unknown), Ink::Plain));
    let counts = failed.into_iter().chain(unknown);
    [(text, ink)].into_iter().chain(counts).collect()
}

fn size(row: &[Piece]) -> usize {
    row.iter().map(|(text, _)| text_width(text)).sum()
}

/// `⚙ read_file ×6 · run_in_pane ×2 ✗1 · MCP github ×3` in at most `width`
/// columns: what runs comes first, then what failed, then the tools and then
/// the servers, the most used first. With no room what runs and what failed
/// stay the longest, then the servers it called, then the tools, and the
/// servers nobody called go first; `+N` is how many entries
/// are out. `None` is an agent that tells nothing.
pub fn row(tools: Option<&[ToolUse]>, width: usize) -> Vec<Piece> {
    let said = |text: &str| vec![(format!("{MARK}{text}"), Ink::Plain)];
    let fits = |row: &Vec<Piece>| size(row) <= width;
    let Some(tools) = tools.filter(|tools| !tools.is_empty()) else {
        let text = ["no data", "no calls yet"][usize::from(tools.is_some())];
        return Some(said(text)).filter(fits).unwrap_or_default();
    };
    // The last keys keep the order the same from one draw to the next.
    let sorted = |rank: fn(&ToolUse) -> usize| {
        let mut all: Vec<&ToolUse> = tools.iter().collect();
        all.sort_by_key(|t| {
            (
                !t.running,
                t.failed == 0,
                rank(t),
                Reverse(t.calls()),
                &t.name,
            )
        });
        all
    };
    let shown = sorted(|t| usize::from(t.server));
    let kept = sorted(|t| match (t.server, t.calls()) {
        (true, 0) => 2,
        (true, _) => 0,
        (false, _) => 1,
    });
    let first = |count: usize, name: usize| {
        let mut row = vec![(MARK.to_owned(), Ink::Plain)];
        let dot = |row: &mut Vec<Piece>| {
            if row.len() > 1 {
                row.push((" \u{b7} ".to_owned(), Ink::Plain));
            }
        };
        for tool in shown.iter().filter(|t| kept[..count].contains(t)) {
            dot(&mut row);
            row.extend(entry(tool, name));
        }
        if count < kept.len() {
            dot(&mut row);
            row.push((format!("+{}", kept.len() - count), Ink::Plain));
        }
        row
    };
    let whole = (1..=kept.len()).rev().map(|count| first(count, NAME_MAX));
    let cut = (NAME_MIN..NAME_MAX).rev().map(|name| first(1, name));
    let mut rows = whole.chain(cut).chain([first(0, 0)]);
    rows.find(fits).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn used(name: &str, done: usize) -> ToolUse {
        ToolUse {
            name: name.to_owned(),
            done,
            ..ToolUse::default()
        }
    }

    fn server(name: &str, done: usize) -> ToolUse {
        ToolUse {
            server: true,
            ..used(name, done)
        }
    }

    fn running(tool: ToolUse) -> ToolUse {
        ToolUse {
            running: true,
            ..tool
        }
    }

    fn line(tools: &[ToolUse], width: usize) -> String {
        let row = row(Some(tools), width);
        row.into_iter().map(|p| p.0).collect()
    }

    #[test]
    fn the_tools_and_the_servers_with_their_calls() {
        let tools = [
            server("github", 3),
            used("run_in_pane", 2),
            used("read_file", 6),
        ];
        let want = "⚙ read_file ×6 · run_in_pane ×2 · MCP github ×3";
        assert_eq!(line(&tools, 80), want);
        assert_eq!(line(&tools, text_width(want)), want);
    }

    #[test]
    fn what_runs_is_first_and_stays_then_the_servers_then_the_most_used() {
        let tools = [
            used("read_file", 6),
            running(used("grep", 1)),
            server("github", 3),
            used("glob", 2),
        ];
        for (width, want) in [
            (80, "⚙ ▸ grep ×1 · read_file ×6 · glob ×2 · MCP github ×3"),
            (48, "⚙ ▸ grep ×1 · read_file ×6 · MCP github ×3 · +1"),
            (37, "⚙ ▸ grep ×1 · MCP github ×3 · +2"),
            (30, "⚙ ▸ grep ×1 · +3"),
            (13, "⚙ +4"),
            (3, ""),
        ] {
            assert_eq!(line(&tools, width), want, "{width}");
        }
        let row = row(Some(&tools), 80);
        assert_eq!(row[1], ("▸ grep ×1".to_owned(), Ink::Running));
        assert_eq!(row[3], ("read_file ×6".to_owned(), Ink::Used));
    }

    #[test]
    fn a_server_nobody_called_is_apart_and_has_no_count() {
        let row = row(Some(&[server("docs", 0), used("grep", 1)]), 80);
        assert_eq!(row.last(), Some(&("MCP docs".to_owned(), Ink::Unused)));
        // It never takes the place of a tool that was called.
        let tools = [server("docs", 0), used("grep", 1), server("github", 2)];
        assert_eq!(line(&tools, 34), "⚙ grep ×1 · MCP github ×2 · +1");
    }

    #[test]
    fn a_call_that_failed_is_never_in_the_count_of_the_work_done() {
        let some = ToolUse {
            failed: 1,
            ..used("run_in_pane", 2)
        };
        let none = ToolUse {
            failed: 2,
            ..used("grep", 0)
        };
        let tools = [some, none];
        assert_eq!(line(&tools, 80), "⚙ run_in_pane ×2 ✗1 · grep ✗2");
        let row = row(Some(&tools), 80);
        assert_eq!(row[2], (" ✗1".to_owned(), Ink::Failed));
    }

    #[test]
    fn a_tool_that_failed_goes_after_what_runs_and_before_the_rest() {
        let broken = ToolUse {
            failed: 1,
            ..used("run_command", 0)
        };
        let tools = [
            used("read_file", 6),
            server("github", 3),
            running(used("grep", 1)),
            broken,
        ];
        for (width, want) in [
            (
                80,
                "⚙ ▸ grep ×1 · run_command ✗1 · read_file ×6 · MCP github ×3",
            ),
            (36, "⚙ ▸ grep ×1 · run_command ✗1 · +2"),
        ] {
            assert_eq!(line(&tools, width), want, "{width}");
        }
        assert_eq!(line(&tools[..2], 80), "⚙ read_file ×6 · MCP github ×3");
    }

    #[test]
    fn a_call_with_no_known_end_says_so_and_is_a_call() {
        let pane = ToolUse {
            unknown: 3,
            ..used("run_in_pane", 0)
        };
        let some = ToolUse {
            failed: 1,
            unknown: 1,
            ..used("grep", 1)
        };
        let tools = [some, pane, server("docs", 0)];
        assert_eq!(
            line(&tools, 80),
            "⚙ grep ×1 ✗1 ?1 · run_in_pane ?3 · MCP docs"
        );
        // It was called, so it stays before a server nobody called.
        assert_eq!(line(&tools[1..], 24), "⚙ run_in_pane ?3 · +1");
        let row = row(Some(&tools[1..2]), 80);
        assert_eq!(row[1], ("run_in_pane".to_owned(), Ink::Used));
        assert_eq!(row[2], (" ?3".to_owned(), Ink::Plain));
    }

    #[test]
    fn nothing_known_is_not_the_same_as_nothing_called() {
        let said = |tools: Option<&[ToolUse]>, width| {
            let row = row(tools, width);
            row.into_iter().map(|p| p.0).collect::<String>()
        };
        assert_eq!(said(None, 40), "⚙ no data");
        assert_eq!(said(Some(&[]), 40), "⚙ no calls yet");
        assert_eq!(said(None, 8), "");
    }

    #[test]
    fn the_name_of_the_call_that_runs_is_clean_and_cut() {
        assert_eq!(in_use("read_file", None), "read_file");
        assert_eq!(in_use("github", Some("search")), "MCP github search");
        let bad = "a\u{1b}[2Jb\nc\u{202e}".to_owned() + &"x".repeat(90);
        let text = in_use(&bad, Some(&bad));
        assert!(text_width(&text) <= 5 + 2 * NAME_MAX, "{text:?}");
        assert!(!text.contains(|c: char| c.is_control() || c == '\u{202e}'));
    }

    #[test]
    fn a_long_or_hostile_name_stays_in_its_columns() {
        let long = [running(used("needs_specification_long_name", 12))];
        assert_eq!(line(&long, 80), "⚙ ▸ needs_specification_lon… ×12");
        assert_eq!(line(&long, 20), "⚙ ▸ needs_speci… ×12");
        assert_eq!(line(&long, 11), "⚙ +1");
        let bad = "a\u{1b}[2Jb\nc\u{202e}\u{7}検索検索検索検索検索検索検索";
        for tool in [used(bad, 1), server(bad, 0), running(server(bad, 2))] {
            let tools = [tool, used("grep", 1)];
            for width in 0..90 {
                let text = line(&tools, width);
                assert!(text_width(&text) <= width, "{width}: {text:?}");
                assert!(!text.chars().any(char::is_control), "{text:?}");
                assert!(!text.contains('\u{202e}'), "{text:?}");
            }
        }
    }
}
