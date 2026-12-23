//! Which program in the foreground of a pane is a terminal agent the user
//! started by hand. Pure: the argv is looked at here and goes no further.

use std::path::{Path, PathBuf};

use super::launch::TERMINAL_AGENTS;
use crate::core::ai::tools::panes::Foreground;

/// A terminal agent in the foreground: all that leaves the reading of a pane.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Seen {
    pub program: &'static str,
    /// Its process group: another one is another run.
    pub group: i32,
    pub cwd: Option<PathBuf>,
}

/// What one reading of a pane found.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Reading {
    /// The foreground could not be read: what was known still holds.
    Unreadable,
    /// Another program.
    Other,
    Agent(Seen),
}

/// The interpreters that run an agent written in JavaScript.
const RUNNERS: [&str; 3] = ["node", "nodejs", "bun"];

/// The folders of the npm packages of two agents, and the program of each.
const PACKAGES: [(&str, &str, &str); 2] = [
    ("@openai", "codex", "codex"),
    ("@google", "gemini-cli", "gemini"),
];

/// The terminal agent that is the file name of `path`.
fn named(path: &str) -> Option<&'static str> {
    let name = Path::new(path).file_name()?.to_str()?;
    TERMINAL_AGENTS.into_iter().find(|agent| *agent == name)
}

/// The terminal agent whose package holds the script at `path`.
fn packaged(path: &Path) -> Option<&'static str> {
    let parts: Vec<_> = path.components().map(|c| c.as_os_str()).collect();
    let inside = |(scope, package, _): &&(&str, &str, &str)| {
        // Something follows the package folder: the script is inside it.
        (parts.windows(3)).any(|w| w[0] == *scope && w[1] == *package)
    };
    PACKAGES.iter().find(inside).map(|found| found.2)
}

/// The native install of claude, run by its path: a file named by its version.
fn versioned(program: &Path) -> Option<&'static str> {
    let version = program.file_name()?.to_str()?;
    let number = version.chars().all(|c| c.is_ascii_digit() || c == '.');
    (number && program.parent()?.ends_with("claude/versions")).then_some("claude")
}

/// The terminal agent `argv` runs, if it runs one: the program itself, or a
/// script given to `node` or `bun` by its absolute path.
pub fn agent_of(argv: &[String]) -> Option<&'static str> {
    let (program, args) = argv.split_first()?;
    if let Some(agent) = named(program).or_else(|| versioned(Path::new(program))) {
        return Some(agent);
    }
    let runner = Path::new(program).file_name()?.to_str()?;
    if !RUNNERS.contains(&runner) {
        return None;
    }
    let script = args.iter().find(|arg| !arg.starts_with('-'))?;
    let path = Path::new(script);
    if !path.is_absolute() {
        return None;
    }
    named(script).or_else(|| packaged(path))
}

/// The reading of a pane whose shell is in `shell_cwd` and whose foreground
/// is `fg`.
pub fn reading(shell_cwd: Option<&Path>, fg: Option<&Foreground>) -> Reading {
    let Some(fg) = fg else {
        return Reading::Unreadable;
    };
    match agent_of(&fg.argv) {
        Some(program) => Reading::Agent(Seen {
            program,
            group: fg.group,
            cwd: fg.cwd.clone().or_else(|| shell_cwd.map(Path::to_path_buf)),
        }),
        None => Reading::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    #[test]
    fn only_the_four_agents_are_recognised() {
        let table: &[(&[&str], Option<&str>)] = &[
            // The program itself.
            (&["claude"], Some("claude")),
            (&["/home/a/.local/bin/claude", "--resume"], Some("claude")),
            (&["codex", "exec", "x"], Some("codex")),
            (&["/usr/bin/gemini"], Some("gemini")),
            (&["opencode"], Some("opencode")),
            // Run by node or bun.
            (&["node", "/usr/bin/gemini"], Some("gemini")),
            (&["/usr/bin/nodejs", "/x/bin/codex"], Some("codex")),
            (&["bun", "--smol", "/x/bin/opencode"], Some("opencode")),
            (
                &["node", "--no-warnings", "/x/bin/claude", "-p"],
                Some("claude"),
            ),
            (
                &["node", "/x/node_modules/@openai/codex/bin/codex.js"],
                Some("codex"),
            ),
            (
                &["node", "/x/node_modules/@google/gemini-cli/dist/index.js"],
                Some("gemini"),
            ),
            // Nothing else.
            (&["vim", "claude.md"], None),
            (&["vim", "claude"], None),
            (&["grep", "codex"], None),
            (&["node", "./gemini.js"], None),
            (&["node", "gemini"], None),
            (&["node", "bin/claude"], None),
            (&["/h/.local/share/claude/versions/2.1.357"], Some("claude")),
            (&["/x/claude/versions/latest"], None),
            (&["/x/other/versions/2.1.357"], None),
            (&["/x/claude/2.1.357"], None),
            (&["node", "/x/gemini.js"], None),
            (&["node", "/x/server.js", "/x/bin/claude"], None),
            (&["node", "/x/@openai/other/codex.js"], None),
            (&["node", "/x/@google/gemini-cli"], None),
            (&["python", "/x/bin/claude"], None),
            (&["npx", "claude"], None),
            (&["node"], None),
            (&["tmux", "new", "claude"], None),
            (&["claude-code"], None),
            (&["Claude"], None),
            (&["-bash"], None),
            (&[], None),
        ];
        for (argv, want) in table {
            assert_eq!(agent_of(&words(argv)), *want, "{argv:?}");
        }
    }

    fn foreground(argv: &[&str], cwd: Option<&str>) -> Option<Foreground> {
        Some(Foreground {
            argv: words(argv),
            cwd: cwd.map(PathBuf::from),
            group: 7,
        })
    }

    #[test]
    fn a_reading_holds_the_program_the_group_and_the_folder_only() {
        let shell = Some(Path::new("/home/a"));
        let seen = |cwd: &str| {
            Reading::Agent(Seen {
                program: "claude",
                group: 7,
                cwd: Some(cwd.into()),
            })
        };
        let fg = foreground(&["claude", "--api-key", "AAAAZZZZ"], Some("/home/a/p"));
        let got = reading(shell, fg.as_ref());
        assert_eq!(got, seen("/home/a/p"));
        assert!(!format!("{got:?}").contains("AAAA"));
        // With no folder of its own, the one of the shell.
        let got = reading(shell, foreground(&["claude"], None).as_ref());
        assert_eq!(got, seen("/home/a"));
        let fg = foreground(&["zsh"], None);
        assert_eq!(reading(shell, fg.as_ref()), Reading::Other);
        assert_eq!(reading(shell, None), Reading::Unreadable);
    }
}
