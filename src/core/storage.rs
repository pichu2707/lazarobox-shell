//! What lazarobox keeps on disk, for `--storage` (#540): the places it writes
//! to and the text of the report. Pure: the caller gives the base folders and
//! the measured sizes. Nothing is opened, changed or deleted here.

use std::path::{Path, PathBuf};

use crate::core::ai::chat::store::RETENTION_LIMIT;
use crate::core::ai::memory::local::port::MAX_NOTES;
use crate::core::ai::sanitize::visible;

/// The widest line of the report's own text. A path is never broken.
pub const WIDTH: usize = 80;

/// The folders lazarobox writes under, as the program resolves them. The first
/// three are base folders, such as `~/.local/share`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Bases {
    pub data: PathBuf,
    pub state: PathBuf,
    pub config: PathBuf,
    /// The base of caches: lazarobox writes nothing of its own there.
    pub cache: PathBuf,
    /// `$XDG_RUNTIME_DIR`, when set.
    pub runtime: Option<PathBuf>,
    /// The Hugging Face cache that model downloads go to.
    pub hub: Option<PathBuf>,
    /// The `.lzr/` of the current project.
    pub project: Option<PathBuf>,
}

/// The numbers other modules own.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Limits {
    /// The run records `chat.db` keeps.
    pub runs: usize,
    /// The copies of origin's history remote git keeps.
    pub remote_stores: usize,
}

/// One thing lazarobox keeps.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Place {
    pub name: &'static str,
    /// The sizes of all are added, and all that are there are shown.
    pub paths: Vec<PathBuf>,
    pub what: &'static str,
    pub limit: String,
    pub cost: &'static str,
    /// Also used by other programs: left out of the total.
    pub shared: bool,
    /// Its paths are folders: deleting one takes whatever is inside.
    pub folder: bool,
}

/// Every place, whether it is there or not.
pub fn places(bases: &Bases, limits: Limits) -> Vec<Place> {
    let data = bases.data.join("lazarobox");
    let state = bases.state.join("lazarobox");
    let config = bases.config.join("lazarobox");
    let place = |name, paths: Vec<PathBuf>, what, limit: &str, cost| Place {
        name,
        paths,
        what,
        limit: limit.to_owned(),
        cost,
        shared: false,
        folder: false,
    };
    let folder = |place: Place| Place {
        folder: true,
        ..place
    };
    let db = data.join("chat.db");
    let mut all = vec![
        place(
            "Chat history",
            vec![
                db,
                data.join("chat.db-journal"),
                data.join("chat.db-wal"),
                data.join("chat.db-shm"),
            ],
            "Saved conversations, token usage and orchestration runs, with SQLite's own files.",
            &format!(
                "{RETENTION_LIMIT} conversations and {} run records; usage for 90 days.",
                limits.runs
            ),
            "Every saved conversation is lost. Never delete it while lazarobox runs.",
        ),
        folder(place(
            "Memory records",
            vec![data.join("memory"), data.join("memory.lock")],
            "Which project notes were written or accepted on this machine.",
            "none.",
            "lazarobox forgets which notes it wrote or you accepted here.",
        )),
        place(
            "Machine id",
            vec![data.join("machine-id")],
            "A random id of this machine, written into the project notes saved here.",
            "one small file.",
            "The next saved note makes a new one. Your notes stay yours: that is kept \
             in the memory records.",
        ),
        folder(place(
            "Package caches",
            vec![data.join("caches")],
            "Each project's own downloads of the commands the model runs.",
            "none; a project's cache goes once its folder is gone.",
            "The next run of each project downloads again. Not while a command runs.",
        )),
        folder(place(
            "Remote git copies",
            vec![state.join("remote-git")],
            "lazarobox's copies of origin's history for git fetch, pull and push.",
            &format!("copies of {} repositories.", limits.remote_stores),
            "The next fetch or push copies the history again.",
        )),
        folder(place(
            "llama.cpp",
            vec![data.join("llama.cpp")],
            "The llama-server lazarobox installed, and an unfinished download.",
            "the current and the previous version.",
            "llama.cpp models stop working until you install it again.",
        )),
        folder(place(
            "Command line work folders",
            vec![data.join("cli-tmp"), data.join("cli-cwd")],
            "Temporary folders of chat turns with AI command line tools.",
            "removed after each turn; what stays was left by a crash.",
            "Nothing, when no chat is running.",
        )),
        folder(place(
            "Run folder",
            vec![data.join("run")],
            "Sockets and temporary files when there is no XDG_RUNTIME_DIR.",
            "removed after use.",
            "Nothing, when lazarobox is not running.",
        )),
        place(
            "Server logs",
            vec![
                state.join("llama-server.log"),
                state.join("engram-serve.log"),
            ],
            "Output of the llama-server and engram that lazarobox starts.",
            "emptied at a start (engram's when over 1 MiB); none while running.",
            "The record of why a server failed is lost.",
        ),
        place(
            "Terminal check",
            vec![state.join("terminals.json")],
            "Whether Ctrl+Space reaches lazarobox in each terminal.",
            "none.",
            "The check runs again on the next start.",
        ),
        place(
            "Update and star marks",
            vec![data.join("update-check.json"), data.join("star.json")],
            "The last version check, and whether you were asked for a GitHub star.",
            "one small file each.",
            "The version is checked again; you may be asked for a star again.",
        ),
        place(
            "Settings",
            vec![config.join("config.toml"), config.join("config.toml.bak")],
            "Your configuration, and the copy lazarobox keeps before it adds to it.",
            "one backup.",
            "Your settings are lost; lazarobox uses the defaults.",
        ),
        folder(place(
            "Prompts",
            vec![config.join("prompts")],
            "Your own system prompts, if you wrote any.",
            "none.",
            "Your prompts are lost; the built-in ones are used.",
        )),
        place(
            "Credentials",
            vec![
                config.join("secrets.toml"),
                config.join("secrets.toml.bak"),
                config.join("google-oauth-client.json"),
                config.join("google-oauth-client.json.bak"),
                config.join("lazarobox-google-client.json"),
            ],
            "Secrets and Google client files of MCP servers (never read here).",
            "one backup of each.",
            "MCP servers that use them have to be set up again.",
        ),
        place(
            "Desktop launcher",
            std::iter::once(bases.data.join("applications/lazarobox.desktop"))
                .chain(
                    crate::core::desktop::ICONS
                        .iter()
                        .map(|(icon, _)| bases.data.join(icon)),
                )
                .collect(),
            "The menu entry and icons of `install-desktop`.",
            "none.",
            "lazarobox leaves the applications menu.",
        ),
    ];
    if let Some(runtime) = &bases.runtime {
        all.push(folder(place(
            "Runtime folder",
            vec![runtime.join("lazarobox"), runtime.join("lazarobox-run")],
            "Sockets and temporary files of running turns, in memory.",
            "removed after use and at logout.",
            "Nothing, when lazarobox is not running.",
        )));
    }
    if let Some(lzr) = &bases.project {
        all.push(folder(place(
            "Project memory (this project)",
            vec![lzr.clone()],
            "The notes and the task board of the current project.",
            &format!("{MAX_NOTES} notes of 64 KiB are read."),
            "The project's notes and tasks are lost, unless git has them.",
        )));
    }
    if let Some(hub) = &bases.hub {
        all.push(Place {
            shared: true,
            folder: true,
            ..place(
                "Hugging Face cache (shared)",
                vec![hub.clone()],
                "Model downloads, yours and lazarobox's: other programs use it too.",
                "none.",
                "Those models download again, for every program that uses them.",
            )
        });
    }
    all
}

/// What a walk of one or more paths found.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Size {
    /// Bytes used on disk.
    pub bytes: u64,
    /// The walk ran out of time or entries: there is more.
    pub partial: bool,
    /// How many entries could not be read, and the first of them.
    pub unreadable: usize,
    pub first_unreadable: Option<PathBuf>,
    /// The paths that are links, with what they point at. Not followed.
    pub links: Vec<(PathBuf, PathBuf)>,
}

/// A named folder or file under a heading: a project's cache, a leftover.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Item {
    pub path: PathBuf,
    pub size: Size,
    /// What is known about it, such as the project of a cache.
    pub note: Option<String>,
}

/// Everything the report says.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Report {
    pub home: Option<PathBuf>,
    /// The places that are there, with their size and the items inside.
    pub found: Vec<(Place, Size, Vec<Item>)>,
    pub absent: Vec<&'static str>,
    /// What is in lazarobox's folders that no place covers.
    pub leftovers: Vec<Item>,
}

/// `path` on one line, `~` for the home folder, with what would not show
/// written out.
pub fn shown(path: &Path, home: Option<&Path>) -> String {
    let under = home.and_then(|home| path.strip_prefix(home).ok());
    let text = match under {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => path.to_string_lossy().into_owned(),
    };
    visible(&text)
}

/// `bytes` in decimal units.
pub fn human(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1_000_000_000, "GB"), (1_000_000, "MB"), (1_000, "kB")];
    match UNITS.iter().find(|(unit, _)| bytes >= *unit) {
        Some((unit, name)) => format!("{:.1} {name}", bytes as f64 / *unit as f64),
        None => format!("{bytes} B"),
    }
}

fn sized(size: &Size) -> String {
    let least = if size.partial || size.unreadable > 0 {
        "at least "
    } else {
        ""
    };
    format!("{least}{}", human(size.bytes))
}

/// `text` in lines of at most [`WIDTH`], each indented by two, the ones after
/// the first by four.
fn wrap(out: &mut String, text: &str) {
    let mut line = String::from(" ");
    for word in text.split(' ') {
        if line.trim() != "" && line.chars().count() + 1 + word.chars().count() > WIDTH {
            out.push_str(&line);
            out.push('\n');
            line = String::from("   ");
        }
        line.push(' ');
        line.push_str(word);
    }
    out.push_str(&line);
    out.push('\n');
}

/// `head` and then `path`, which is never broken: on the next line when both
/// do not fit.
fn with_path(out: &mut String, head: &str, path: &str) {
    if 3 + head.chars().count() + path.chars().count() <= WIDTH {
        out.push_str(&format!("  {head} {path}\n"));
    } else {
        wrap(out, head);
        out.push_str(&format!("    {path}\n"));
    }
}

fn problems(out: &mut String, size: &Size, home: Option<&Path>) {
    for (link, target) in &size.links {
        let link = format!("{} -> {}", shown(link, home), shown(target, home));
        with_path(out, "Link, not followed:", &link);
    }
    if let Some(first) = &size.first_unreadable {
        let head = format!("Could not read {} entries, first:", size.unreadable);
        with_path(out, &head, &shown(first, home));
    }
    if size.partial {
        wrap(out, "Partial: the time or entry limit was reached.");
    }
}

fn items(out: &mut String, items: &[Item], home: Option<&Path>) {
    for item in items {
        let head = format!("{} ", sized(&item.size));
        with_path(out, &head, &shown(&item.path, home));
        if let Some(note) = item.note.as_deref() {
            let head = ["next to", "not recognized inside"]
                .into_iter()
                .find(|head| note.starts_with(head))
                .unwrap_or("Project:");
            let rest = note.strip_prefix(head).unwrap_or(note).trim_start();
            with_path(out, &format!("  {head}"), rest);
        }
        problems(out, &item.size, home);
    }
}

/// What the report never counts.
const NOT_COUNTED: &str = "Not counted here: Ollama's models, engram's database, \
    the state of AI command line tools, task worktrees beside your repositories, \
    project memory of other projects, and the program itself (`cargo install`).";

/// The report as text.
pub fn render(report: &Report) -> String {
    let home = report.home.as_deref();
    let mut out = String::from(
        "lazarobox storage: what lazarobox keeps on disk. Nothing is changed or deleted.\n\
         Sizes are space used on disk.\n",
    );
    let (mut total, mut least) = (0u64, false);
    for (place, size, inside) in &report.found {
        if !place.shared {
            total += size.bytes;
            least |= size.partial || size.unreadable > 0;
        }
        out.push_str(&format!("\n{}: {}\n", place.name, sized(size)));
        for path in &place.paths {
            out.push_str(&format!("  {}\n", shown(path, home)));
        }
        wrap(&mut out, place.what);
        wrap(&mut out, &format!("Limit: {}", place.limit));
        let takes = match place.folder {
            true => " With everything inside, also what you put there.",
            false => "",
        };
        wrap(&mut out, &format!("If deleted: {}{takes}", place.cost));
        problems(&mut out, size, home);
        items(&mut out, inside, home);
    }
    let least = if least { "at least " } else { "" };
    out.push_str(&format!(
        "\nTotal, without what is shared: {least}{}\n",
        human(total)
    ));
    if !report.leftovers.is_empty() {
        out.push_str("\nNot recognized: lazarobox does not know what these are\n");
        items(&mut out, &report.leftovers, home);
    }
    if !report.absent.is_empty() {
        out.push('\n');
        wrap(
            &mut out,
            &format!("Not there: {}.", report.absent.join(", ")),
        );
    }
    out.push('\n');
    wrap(&mut out, NOT_COUNTED);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bases() -> Bases {
        Bases {
            data: "/h/.local/share".into(),
            state: "/h/.local/state".into(),
            config: "/h/.config".into(),
            cache: "/h/.cache".into(),
            runtime: Some("/run/user/1".into()),
            hub: Some("/h/.cache/huggingface/hub".into()),
            project: Some("/h/proj/.lzr".into()),
        }
    }

    fn limits() -> Limits {
        Limits {
            runs: 50,
            remote_stores: 16,
        }
    }

    #[test]
    fn every_writer_has_a_place_and_only_the_hub_is_shared() {
        let all = places(&bases(), limits());
        let paths: Vec<_> = all.iter().flat_map(|p| &p.paths).collect();
        for path in [
            "/h/.local/share/lazarobox/chat.db",
            "/h/.local/share/lazarobox/chat.db-journal",
            "/h/.local/share/lazarobox/chat.db-wal",
            "/h/.local/share/lazarobox/chat.db-shm",
            "/h/.config/lazarobox/config.toml.bak",
            "/h/.local/share/lazarobox/caches",
            "/h/.local/share/lazarobox/memory",
            "/h/.local/share/lazarobox/llama.cpp",
            "/h/.local/share/lazarobox/cli-tmp",
            "/h/.local/share/lazarobox/update-check.json",
            "/h/.local/share/applications/lazarobox.desktop",
            "/h/.local/state/lazarobox/remote-git",
            "/h/.local/state/lazarobox/llama-server.log",
            "/h/.local/state/lazarobox/engram-serve.log",
            "/h/.local/state/lazarobox/terminals.json",
            "/h/.config/lazarobox/config.toml",
            "/h/.config/lazarobox/secrets.toml",
            "/h/.config/lazarobox/prompts",
            "/run/user/1/lazarobox-run",
            "/h/proj/.lzr",
        ] {
            assert!(paths.contains(&&PathBuf::from(path)), "{path}");
        }
        let shared: Vec<_> = all.iter().filter(|p| p.shared).map(|p| p.name).collect();
        assert_eq!(shared, ["Hugging Face cache (shared)"]);
        let bare = Bases {
            runtime: None,
            hub: None,
            project: None,
            ..bases()
        };
        assert_eq!(places(&bare, limits()).len(), all.len() - 3);
    }

    // A file the user may have made is never covered by an "If deleted".
    #[test]
    fn a_folder_says_that_deleting_it_takes_everything_inside() {
        let all = places(&bases(), limits());
        let folders: Vec<_> = all.iter().filter(|p| p.folder).map(|p| p.name).collect();
        assert_eq!(
            folders,
            [
                "Memory records",
                "Package caches",
                "Remote git copies",
                "llama.cpp",
                "Command line work folders",
                "Run folder",
                "Prompts",
                "Runtime folder",
                "Project memory (this project)",
                "Hugging Face cache (shared)",
            ]
        );
        let report = Report {
            found: (all.into_iter())
                .map(|p| (p, Size::default(), Vec::new()))
                .collect(),
            ..Report::default()
        };
        let text = render(&report);
        let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let said = joined.matches("With everything inside, also what you put there.");
        assert_eq!(said.count(), folders.len(), "{text}");
    }

    #[test]
    fn a_path_is_one_line_with_home_as_tilde_and_nothing_hidden() {
        let home = Some(Path::new("/h"));
        assert_eq!(shown(Path::new("/h/a b"), home), "~/a b");
        assert_eq!(shown(Path::new("/h"), home), "~");
        assert_eq!(shown(Path::new("/hx/a"), home), "/hx/a");
        let odd = shown(Path::new("/x/a\nb\u{1b}[31m\u{202e}"), None);
        assert!(!odd.chars().any(char::is_control), "{odd:?}");
        assert!(!odd.contains('\u{202e}') && odd.contains("U+202E"), "{odd}");
    }

    #[test]
    fn sizes_read_in_decimal_units_and_say_when_there_is_more() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(999), "999 B");
        assert_eq!(human(1_500), "1.5 kB");
        assert_eq!(human(8_400_000), "8.4 MB");
        assert_eq!(human(2_000_000_000), "2.0 GB");
        let partial = Size {
            bytes: 1_000,
            partial: true,
            ..Size::default()
        };
        assert_eq!(sized(&partial), "at least 1.0 kB");
    }

    #[test]
    fn what_could_not_be_read_makes_the_total_a_least() {
        let size = Size {
            bytes: 5,
            unreadable: 1,
            ..Size::default()
        };
        let report = Report {
            found: vec![(places(&bases(), limits()).remove(0), size, Vec::new())],
            ..Report::default()
        };
        let text = render(&report);
        assert!(
            text.contains("Total, without what is shared: at least 5 B"),
            "{text}"
        );
    }

    #[test]
    fn a_path_with_spaces_is_never_broken() {
        let long = PathBuf::from(format!("/h/{}end", "a folder/".repeat(20)));
        let size = Size {
            links: vec![(long.clone(), long.clone())],
            unreadable: 1,
            first_unreadable: Some(long.clone()),
            ..Size::default()
        };
        let item = Item {
            path: long.clone(),
            size: size.clone(),
            note: Some(format!("Project: {}", long.display())),
        };
        let report = Report {
            leftovers: vec![item],
            ..Report::default()
        };
        let text = render(&report);
        let path = long.display().to_string();
        let whole = text.lines().filter(|line| line.contains(&path)).count();
        assert_eq!(whole, 4, "{text}");
        assert!(text.contains(&format!("{path} -> {path}")), "{text}");
    }

    #[test]
    fn the_report_fits_80_columns_and_totals_without_what_is_shared() {
        let all = places(&bases(), limits());
        let size = Size {
            bytes: 1_000_000,
            unreadable: 2,
            first_unreadable: Some("/h/x".into()),
            links: vec![("/h/l".into(), "/elsewhere".into())],
            partial: true,
        };
        let item = Item {
            path: "/h/.cache/lazarobox-old".into(),
            size: Size::default(),
            note: Some("empty".into()),
        };
        let report = Report {
            home: Some("/h".into()),
            found: all
                .into_iter()
                .map(|p| (p, size.clone(), Vec::new()))
                .collect(),
            absent: vec!["One", "Two"],
            leftovers: vec![item; 12],
        };
        let text = render(&report);
        for line in text.lines() {
            assert!(line.chars().count() <= WIDTH, "{line}");
        }
        let counted = report.found.iter().filter(|f| !f.0.shared).count() as u64;
        assert!(text.contains(&format!(
            "Total, without what is shared: at least {}",
            human(counted * 1_000_000)
        )));
        assert!(!text.contains("and 2 more"), "all are listed");
        for part in [
            "Chat history: at least 1.0 MB",
            "~/.local/share/lazarobox/chat.db",
            "Could not read 2 entries, first: ~/x",
            "Link, not followed: ~/l -> /elsewhere",
            "Partial:",
            "~/.config/lazarobox/secrets.toml.bak",
            "Not recognized: lazarobox does not know what these are",
            "Not while a command",
            "Not there: One, Two.",
            "Not counted here",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
    }
}
