//! `--storage` (#540): measures the places of `core::storage` and prints the
//! report. It only reads folder listings, file sizes and the one stamp that
//! names the project of a package cache. No link is followed, and every walk
//! has a time and an entry limit.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::core::ai::gguf::{DirsEnv, hub_dir};
use crate::core::ai::memory::local::STORE_DIR;
use crate::core::config::config_path;
use crate::core::desktop::ICONS;
use crate::core::start::absolute;
use crate::core::storage::{Bases, Item, Limits, Place, Report, Size, places, render, shown};
use crate::runtime::bounded_read::read_regular;
use crate::runtime::chat_store::{self, runs::RUNS_KEPT};
use crate::runtime::tools::git::net::store::STORES_MAX;
use crate::runtime::{caches, probe_store, workspace};

/// The longest one place is measured, and all of them.
const PLACE_TIME: Duration = Duration::from_secs(3);
const ALL_TIME: Duration = Duration::from_secs(20);
/// The most entries one walk looks at.
const ENTRIES: usize = 500_000;
/// The most bytes of a cache's stamp.
const STAMP_CAP: u64 = 8 * 1024;

/// The bounds of one walk.
#[derive(Clone, Copy, Debug)]
pub struct Bound {
    pub deadline: Instant,
    pub entries: usize,
}

/// The space the paths use, or `None` when none of them is there.
pub fn measure(paths: &[PathBuf], bound: Bound, hard: &mut HashSet<(u64, u64)>) -> Option<Size> {
    let mut size = Size::default();
    let mut there = false;
    let mut seen = 0usize;
    let mut pending = Vec::new();
    for path in paths {
        match fs::symlink_metadata(path) {
            Ok(meta) => {
                there = true;
                if meta.is_symlink() {
                    let target = fs::read_link(path).unwrap_or_default();
                    size.links.push((path.clone(), target));
                } else if meta.is_dir() {
                    pending.push(path.clone());
                } else if meta.nlink() > 1 && !hard.insert((meta.dev(), meta.ino())) {
                    continue;
                }
                size.bytes += meta.blocks() * 512;
            }
            Err(e) if absent(&e) => {}
            Err(_) => {
                there = true;
                unreadable(&mut size, path);
            }
        }
    }
    'walk: while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if absent(&e) => continue,
            Err(_) => {
                unreadable(&mut size, &dir);
                continue;
            }
        };
        for entry in entries {
            seen += 1;
            if seen > bound.entries || Instant::now() >= bound.deadline {
                size.partial = true;
                break 'walk;
            }
            let Ok(entry) = entry else {
                unreadable(&mut size, &dir);
                continue;
            };
            // Of the entry itself: a link is never followed.
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(e) if absent(&e) => continue,
                Err(_) => {
                    unreadable(&mut size, &entry.path());
                    continue;
                }
            };
            if meta.is_dir() {
                pending.push(entry.path());
            } else if meta.nlink() > 1 && !hard.insert((meta.dev(), meta.ino())) {
                continue;
            }
            size.bytes += meta.blocks() * 512;
        }
    }
    there.then_some(size)
}

fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

fn unreadable(size: &mut Size, path: &Path) {
    size.unreadable += 1;
    size.first_unreadable
        .get_or_insert_with(|| path.to_path_buf());
}

/// Whether lazarobox writes `name` at the top of one of its folders.
type Written = fn(&str) -> bool;

/// Whether `text` is `len` lowercase hex digits.
fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// A ledger of the memory records, or its temporary file.
fn ledger(name: &str) -> bool {
    let whole = |name: &str| name.strip_suffix(".json").is_some_and(|id| hex(id, 16));
    let temp = || {
        let rest = name.strip_prefix('.')?.strip_suffix(".tmp")?;
        let (file, id) = rest.rsplit_once('.')?;
        let (pid, n) = id.split_once('-')?;
        Some(whole(file) && digits(pid) && digits(n))
    };
    whole(name) || temp() == Some(true)
}

fn project_cache(name: &str) -> bool {
    hex(name, 24)
}

fn turn(name: &str) -> bool {
    name.split_once('-')
        .is_some_and(|(pid, n)| digits(pid) && digits(n))
}

fn remote_store(name: &str) -> bool {
    hex(name, 32)
}

/// What lies in the folders whose names are all known and is not one of them,
/// with its folder. A folder that is a link is not read.
fn foreign(bases: &Bases) -> Vec<(PathBuf, PathBuf)> {
    let data = bases.data.join("lazarobox");
    let folders: [(PathBuf, Written); 4] = [
        (data.join("memory"), ledger),
        (data.join("caches"), project_cache),
        (data.join("cli-tmp"), turn),
        (bases.state.join("lazarobox/remote-git"), remote_store),
    ];
    let mut all = Vec::new();
    for (folder, written) in folders {
        if !fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
            if !entry.file_name().to_str().is_some_and(written) {
                all.push((entry.path(), folder.clone()));
            }
        }
    }
    all.sort();
    all
}

/// What is named after the file `path` beside it, each with whether lazarobox
/// wrote it: only its own temporary names count. A folder is matched by its
/// exact name alone.
fn companions(path: &Path) -> Vec<(PathBuf, bool)> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Vec::new();
    };
    if path.is_dir() {
        return Vec::new();
    }
    let name = name.as_encoded_bytes();
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut all: Vec<(PathBuf, bool)> = entries
        .filter_map(|entry| {
            let file = entry.file_name();
            let other = file.as_encoded_bytes();
            let dotted = other.starts_with(b".");
            let rest = other.strip_prefix(b".").unwrap_or(other);
            let rest = rest.strip_prefix(name)?;
            matches!(rest.first(), Some(b'-' | b'.'))
                .then(|| (entry.path(), temporary(name, dotted, rest)))
        })
        .collect();
    all.sort();
    all
}

/// Whether `rest`, after the name of `file` (with a dot before it when
/// `dotted`), is exactly a temporary name lazarobox writes when it rewrites
/// that file. Each file has its own shapes, and most are never rewritten so.
fn temporary(file: &[u8], dotted: bool, rest: &[u8]) -> bool {
    let id = std::str::from_utf8(rest)
        .ok()
        .and_then(|rest| rest.strip_prefix('.')?.strip_suffix(".tmp"));
    let Some(id) = id else {
        return false;
    };
    let (pid, more) = match id.split_once('.') {
        Some((pid, more)) => (pid, Some(more)),
        None => (id, None),
    };
    if file == b"machine-id" {
        let parts = pid.split_once('-');
        return dotted && more.is_none() && parts.is_some_and(|(pid, n)| digits(pid) && digits(n));
    }
    if !digits(pid) {
        return false;
    }
    // The writer of secrets adds 16 hex digits.
    let random = more.is_some_and(|more| hex(more, 16));
    let icon = ICONS
        .iter()
        .any(|(path, _)| Path::new(path).file_name().map(|n| n.as_encoded_bytes()) == Some(file));
    match file {
        b"config.toml" => dotted && (more.is_none() || random),
        b"secrets.toml" | b"google-oauth-client.json" | b"lazarobox-google-client.json" => {
            dotted && random
        }
        b"terminals.json" => !dotted && more.is_some_and(digits),
        b"update-check.json" | b"star.json" => !dotted && more.is_none(),
        b"lazarobox.desktop" => dotted && more.is_none(),
        _ => icon && dotted && more.is_none(),
    }
}

/// Every place with what is there of it, its temporary files included, and
/// what is only named like one of its files, with that file.
fn present(bases: &Bases, limits: Limits) -> (Vec<Place>, Vec<(PathBuf, PathBuf)>) {
    let mut all = places(bases, limits);
    let mut known: HashSet<PathBuf> = all.iter().flat_map(|p| p.paths.clone()).collect();
    let mut alike = Vec::new();
    for place in all.iter_mut().filter(|p| !p.shared) {
        let mut temps = Vec::new();
        for path in &place.paths {
            for (other, ours) in companions(path) {
                if !known.insert(other.clone()) {
                    continue;
                }
                if ours {
                    temps.push(other);
                } else {
                    alike.push((other, path.clone()));
                }
            }
        }
        place.paths.extend(temps);
        place
            .paths
            .retain(|p| !matches!(fs::symlink_metadata(p), Err(e) if absent(&e)));
    }
    (all, alike)
}

/// The report of `bases`.
pub fn report(bases: &Bases, home: Option<&Path>) -> Report {
    report_within(bases, home, ENTRIES)
}

/// [`report`] with an entry limit of its own.
fn report_within(bases: &Bases, home: Option<&Path>, entries: usize) -> Report {
    let end = Instant::now() + ALL_TIME;
    let limits = Limits {
        runs: RUNS_KEPT,
        remote_stores: STORES_MAX,
    };
    let (all, alike) = present(bases, limits);
    let mut known: HashSet<PathBuf> = all.iter().flat_map(|p| p.paths.clone()).collect();
    let mut report = Report {
        home: home.map(Path::to_path_buf),
        ..Report::default()
    };
    let caches_dir = bases.data.join("lazarobox/caches");
    // A file with several names counts once, in the first place that has it.
    let mut hard = HashSet::new();
    for place in all {
        let Some(size) = measure(&place.paths, bound(end, entries), &mut hard) else {
            report.absent.push(place.name);
            continue;
        };
        let inside = if place.paths.first() == Some(&caches_dir) && size.links.is_empty() {
            projects(&caches_dir, home, end)
        } else {
            Vec::new()
        };
        report.found.push((place, size, inside));
    }
    let beside = alike.into_iter().filter_map(|(path, file)| {
        let file = shown(&file, home);
        known.insert(path.clone());
        item(
            path,
            Some(format!("next to {file}, not written by lazarobox")),
            end,
        )
    });
    report.leftovers = beside.collect();
    let inside = foreign(bases).into_iter().filter_map(|(path, folder)| {
        known.insert(path.clone());
        let folder = shown(&folder, home);
        let note = format!("not recognized inside {folder}");
        item(path, Some(note), end)
    });
    report.leftovers.extend(inside);
    let others = leftovers(bases, &known, end);
    report.leftovers.extend(others);
    report
}

/// The bounds of one walk, inside the time of the whole report.
fn bound(end: Instant, entries: usize) -> Bound {
    Bound {
        deadline: end.min(Instant::now() + PLACE_TIME),
        entries,
    }
}

fn item(path: PathBuf, note: Option<String>, end: Instant) -> Option<Item> {
    let size = measure(
        std::slice::from_ref(&path),
        bound(end, ENTRIES),
        &mut HashSet::new(),
    )?;
    Some(Item { path, size, note })
}

/// The package cache of each project, the largest first.
fn projects(caches_dir: &Path, home: Option<&Path>, end: Instant) -> Vec<Item> {
    let entries = fs::read_dir(caches_dir).into_iter().flatten().flatten();
    let mut all: Vec<Item> = entries
        .filter_map(|entry| {
            let folder = entry.path();
            // A link is measured as a link, and nothing under it is read.
            let real = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let root = real
                .then(|| read_regular(&folder.join(caches::STAMP), STAMP_CAP).ok())
                .flatten()
                .and_then(|stamp| caches::root_of(&stamp));
            let note = root.map(|root| {
                let gone = if root.exists() { "" } else { " (folder gone)" };
                format!("Project: {}{gone}", shown(&root, home))
            });
            item(folder, note, end)
        })
        .collect();
    all.sort_by(|a, b| b.size.bytes.cmp(&a.size.bytes).then(a.path.cmp(&b.path)));
    all
}

/// What is named after lazarobox, or lies in its folders, and no place covers.
fn leftovers(bases: &Bases, known: &HashSet<PathBuf>, end: Instant) -> Vec<Item> {
    let mut found = Vec::new();
    for base in [&bases.data, &bases.state, &bases.config, &bases.cache] {
        let own = base.join("lazarobox");
        // lazarobox writes no cache of its own: all of one is left over.
        let ours = base != &bases.cache;
        for (dir, named) in [(base, true), (&own, false)] {
            if !named && (!ours || own.is_symlink() && !own.is_dir()) {
                continue;
            }
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                if named {
                    let lazarobox = name.as_encoded_bytes().starts_with(b"lazarobox");
                    if !lazarobox || ours && name == "lazarobox" {
                        continue;
                    }
                }
                let path = entry.path();
                if !known.contains(&path) && found.iter().all(|i: &Item| i.path != path) {
                    found.extend(item(path, None, end));
                }
            }
        }
    }
    found.sort_by(|a, b| b.size.bytes.cmp(&a.size.bytes).then(a.path.cmp(&b.path)));
    found
}

/// The folders for this environment, with the `.lzr/` of the project at
/// `folder`. `None` without an absolute home or XDG folders.
pub fn bases(read: &dyn Fn(&str) -> Option<OsString>, folder: &Path) -> Option<Bases> {
    let absolute = |name| read(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let above = |path: PathBuf, up: usize| path.ancestors().nth(up).map(Path::to_path_buf);
    let data = chat_store::resolve_path(read("XDG_DATA_HOME").as_deref(), read("HOME").as_deref());
    let state = probe_store::dir_from(read("XDG_STATE_HOME"), read("HOME"));
    let config = config_path(read("XDG_CONFIG_HOME"), read("HOME"));
    let home = absolute("HOME");
    let cache =
        absolute("XDG_CACHE_HOME").or_else(|| home.as_ref().map(|home| home.join(".cache")));
    let project = workspace::memory_root(folder, home.as_deref())
        .map_or_else(|| folder.to_path_buf(), |(store, _)| store);
    let hub = hub_dir(&DirsEnv {
        home: home.clone(),
        xdg_data_home: absolute("XDG_DATA_HOME"),
        xdg_cache_home: absolute("XDG_CACHE_HOME"),
        llama_cache: None,
        hf_hub_cache: absolute("HF_HUB_CACHE"),
        hf_home: absolute("HF_HOME"),
        macos: cfg!(target_os = "macos"),
    });
    Some(Bases {
        data: above(data?, 2)?,
        state: above(state?, 1)?,
        config: above(config?, 2)?,
        cache: cache?,
        runtime: absolute("XDG_RUNTIME_DIR"),
        hub,
        project: Some(project.join(STORE_DIR)),
    })
}

/// The exit status of writing the report.
fn status(written: io::Result<()>) -> i32 {
    match written {
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            eprintln!("lazarobox-shell: cannot write the report: {e}");
            1
        }
        _ => 0,
    }
}

/// Prints the report for the project of `dir` (the `--dir` value), else of the
/// current folder. The exit status.
pub fn run(dir: Option<&str>) -> i32 {
    let env = |name: &str| std::env::var_os(name);
    let home = env("HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let cwd = std::env::current_dir().unwrap_or_else(|_| "/".into());
    let folder = dir.map_or_else(|| cwd.clone(), |dir| absolute(dir, &cwd, home.as_deref()));
    let Some(bases) = bases(&env, &folder) else {
        eprintln!("lazarobox-shell: cannot find the data folders: HOME is not an absolute path");
        return 1;
    };
    let text = render(&report(&bases, home.as_deref()));
    status(io::stdout().lock().write_all(text.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn bound() -> Bound {
        Bound {
            deadline: Instant::now() + Duration::from_secs(60),
            entries: ENTRIES,
        }
    }

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    fn on_disk(path: &Path) -> u64 {
        fs::symlink_metadata(path).unwrap().blocks() * 512
    }

    #[test]
    fn a_walk_counts_disk_space_once_and_follows_no_link() {
        let tmp = tempfile::tempdir().unwrap();
        let (kept, outside) = (tmp.path().join("kept"), tmp.path().join("outside"));
        write(&outside.join("big"), 1 << 20);
        write(&kept.join("a"), 10_000);
        fs::hard_link(kept.join("a"), kept.join("again")).unwrap();
        fs::File::create(kept.join("sparse"))
            .unwrap()
            .set_len(1 << 30)
            .unwrap();
        symlink(&outside, kept.join("out")).unwrap();
        let size = measure(std::slice::from_ref(&kept), bound(), &mut HashSet::new()).unwrap();
        let want: u64 = ["", "a", "sparse", "out"]
            .iter()
            .map(|name| on_disk(&kept.join(name)))
            .sum();
        assert_eq!(size.bytes, want);
        assert!(!size.partial && size.unreadable == 0 && size.links.is_empty());
        // A place that is itself a link is named, not walked.
        let size = measure(&[kept.join("out")], bound(), &mut HashSet::new()).unwrap();
        assert_eq!(size.links, [(kept.join("out"), outside)]);
        assert!(size.bytes < 1 << 20);
        assert_eq!(
            measure(&[tmp.path().join("none")], bound(), &mut HashSet::new()),
            None
        );
    }

    #[test]
    fn a_walk_past_its_limits_is_partial() {
        let tmp = tempfile::tempdir().unwrap();
        for n in 0..5 {
            write(&tmp.path().join(format!("{n}")), 1);
        }
        let few = Bound {
            entries: 2,
            ..bound()
        };
        let late = Bound {
            deadline: Instant::now(),
            ..bound()
        };
        for bound in [few, late] {
            let size = measure(&[tmp.path().to_path_buf()], bound, &mut HashSet::new()).unwrap();
            assert!(size.partial, "{size:?}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_said() {
        // SAFETY: geteuid has no preconditions and cannot fail.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let shut = tmp.path().join("shut");
        write(&shut.join("a"), 1);
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o000)).unwrap();
        let size = measure(&[tmp.path().to_path_buf()], bound(), &mut HashSet::new()).unwrap();
        fs::set_permissions(&shut, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            (size.unreadable, size.first_unreadable),
            (1, Some(shut.clone()))
        );
    }

    #[test]
    fn a_report_names_cache_projects_and_leftovers_and_changes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = home.join("proj");
        fs::create_dir_all(project.join(".git")).unwrap();
        write(&project.join(".lzr/memory/notes/a.md"), 10);
        let data = home.join(".local/share");
        write(&data.join("lazarobox/chat.db"), 100);
        write(&data.join("lazarobox/old.bak"), 100);
        write(&data.join("lazarobox-test/bin"), 100);
        fs::create_dir_all(home.join(".cache/lazarobox-rejudge")).unwrap();
        write(&home.join(".config/lazarobox/secrets.toml"), 100);
        let caches = data.join("lazarobox/caches");
        let gone = home.join("gone");
        write(&caches.join("abc/stamp"), 0);
        fs::write(
            caches.join("abc/stamp"),
            format!("1\n2\n{}", gone.display()),
        )
        .unwrap();
        let env = |name: &str| (name == "HOME").then(|| home.clone().into_os_string());
        let bases = bases(&env, &project).unwrap();
        let before = listing(tmp.path());
        let text = render(&report(&bases, Some(&home)));
        assert_eq!(listing(tmp.path()), before);
        for part in [
            "Chat history: ",
            "Credentials: ",
            "Project memory (this project): ",
            "~/proj/.lzr",
            "Project: ~/gone (folder gone)",
            "~/.local/share/lazarobox/old.bak",
            "~/.local/share/lazarobox-test",
            "~/.cache/lazarobox-rejudge",
            "Not there: ",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        assert!(!text.contains("xxxx"), "no contents: {text}");
    }

    fn listing(dir: &Path) -> Vec<PathBuf> {
        let mut all = Vec::new();
        for entry in fs::read_dir(dir).unwrap().flatten() {
            all.push(entry.path());
            if entry.file_type().unwrap().is_dir() {
                all.extend(listing(&entry.path()));
            }
        }
        all.sort();
        all
    }

    #[test]
    fn companions_of_a_known_file_belong_to_its_place() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = home.join(".local/share/lazarobox");
        let config = home.join(".config/lazarobox");
        let state = home.join(".local/state/lazarobox");
        let ours = [
            data.join("chat.db"),
            data.join("chat.db-journal"),
            data.join("star.json.7.tmp"),
            data.join("update-check.json.7.tmp"),
            config.join("config.toml.bak"),
            config.join(".config.toml.7.tmp"),
            config.join(".secrets.toml.7.00000000000000ff.tmp"),
            state.join("terminals.json.7.1.tmp"),
        ];
        for path in &ours {
            write(path, 1);
        }
        write(&config.join("notes.mine"), 1);
        let text = text_of(&home, ENTRIES);
        let (known, unknown) = text.split_once("Not recognized").unwrap();
        for path in &ours {
            let name = path.file_name().unwrap().to_str().unwrap();
            assert!(known.contains(name), "{name}\n{text}");
            assert!(!unknown.contains(name), "{name}\n{text}");
        }
        assert!(unknown.contains("notes.mine"), "{text}");
    }

    #[test]
    fn a_name_like_a_known_one_is_not_claimed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = home.join(".local/share/lazarobox");
        let config = home.join(".config/lazarobox");
        let state = home.join(".local/state/lazarobox");
        write(&data.join("run/socket"), 1);
        write(&config.join("config.toml"), 1);
        write(&config.join("secrets.toml"), 1);
        write(&state.join("terminals.json"), 1);
        write(&data.join("run-results/thesis.txt"), 1);
        let beside = [
            config.join("secrets.toml.old-keys"),
            config.join("config.toml.mine"),
            state.join("terminals.json.notes"),
        ];
        for path in &beside {
            write(path, 1);
        }
        let text = text_of(&home, ENTRIES);
        let (known, unknown) = text.split_once("Not recognized").unwrap();
        for name in ["run-results", "old-keys", "toml.mine", "json.notes"] {
            assert!(!known.contains(name), "{name}\n{text}");
            assert!(unknown.contains(name), "{name}\n{text}");
        }
        assert_eq!(unknown.matches("next to").count(), 3, "{text}");
        assert_eq!(unknown.matches("not written by lazarobox").count(), 3);
    }

    #[test]
    fn only_the_exact_temporary_names_are_lazaroboxs() {
        let hex = "0123456789abcdef";
        let append = format!(".7.{hex}.tmp");
        for (file, dotted, rest) in [
            ("config.toml", true, ".7.tmp"),
            ("config.toml", true, append.as_str()),
            ("secrets.toml", true, append.as_str()),
            ("google-oauth-client.json", true, append.as_str()),
            ("lazarobox-google-client.json", true, append.as_str()),
            ("terminals.json", false, ".7.12.tmp"),
            ("update-check.json", false, ".7.tmp"),
            ("star.json", false, ".7.tmp"),
            ("lazarobox.desktop", true, ".7.tmp"),
            ("lazarobox.png", true, ".7.tmp"),
            ("lazarobox.svg", true, ".7.tmp"),
        ] {
            assert!(
                temporary(file.as_bytes(), dotted, rest.as_bytes()),
                "{file}{rest}"
            );
            assert!(
                !temporary(file.as_bytes(), !dotted, rest.as_bytes()),
                "the dot: {file}{rest}"
            );
        }
        let short = format!(".7.{}.tmp", &hex[1..]);
        let long = format!(".7.{hex}0.tmp");
        let upper = format!(".7.{}.tmp", hex.to_uppercase());
        let letters = format!(".a.{hex}.tmp");
        for (file, dotted, rest) in [
            ("config.toml", true, ".2024-12-28.tmp"),
            ("config.toml", true, ".7-1.tmp"),
            ("config.toml", true, ".7.1.tmp"),
            ("config.toml", true, ".a.tmp"),
            ("config.toml", true, "..tmp"),
            ("config.toml", true, ".7.tmp.bak"),
            ("config.toml", true, "-7.tmp"),
            ("secrets.toml", true, ".7.tmp"),
            ("secrets.toml", true, short.as_str()),
            ("secrets.toml", true, long.as_str()),
            ("secrets.toml", true, upper.as_str()),
            ("secrets.toml", true, letters.as_str()),
            ("terminals.json", false, ".7.tmp"),
            ("terminals.json", false, ".7.x.tmp"),
            ("terminals.json", false, ".7.1.2.tmp"),
            ("update-check.json", false, ".7.1.tmp"),
            ("chat.db", true, ".7.tmp"),
            ("chat.db", false, ".2024-01-01.tmp"),
            ("secrets.toml.bak", true, append.as_str()),
        ] {
            assert!(
                !temporary(file.as_bytes(), dotted, rest.as_bytes()),
                "{file} {rest}"
            );
        }
    }

    #[test]
    fn only_what_is_named_after_a_file_with_a_dot_or_a_dash_is_next_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let config = home.join(".config/lazarobox");
        for name in [
            "config.toml",
            "config.toml.2024-12-28.tmp",
            "config.toml.1.tmp",
            "config.toml-old",
            "config.toml_mine",
            "config.tomlx",
        ] {
            write(&config.join(name), 1);
        }
        write(&home.join(".local/share/lazarobox/chat.db"), 1);
        write(
            &home.join(".local/share/lazarobox/chat.db.2024-01-01.tmp"),
            1,
        );
        let text = text_of(&home, ENTRIES);
        let (known, unknown) = text.split_once("Not recognized").unwrap();
        for name in [
            "2024-12-28",
            "1.tmp",
            "2024-01-01",
            "-old",
            "_mine",
            "tomlx",
        ] {
            assert!(!known.contains(name), "{name}\n{text}");
            assert!(unknown.contains(name), "{name}\n{text}");
        }
        assert_eq!(unknown.matches("next to").count(), 4, "{text}");
    }

    #[test]
    fn what_is_not_lazaroboxs_inside_its_folders_is_listed() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let data = home.join(".local/share/lazarobox");
        let stores = home.join(".local/state/lazarobox/remote-git");
        let ledger = "0123456789abcdef.json";
        let ours = [
            data.join("memory").join(ledger),
            data.join("memory").join(format!(".{ledger}.7-1.tmp")),
            data.join("caches").join("a".repeat(24)).join("stamp"),
            data.join("cli-tmp/42-1/mcp.json"),
            stores.join("b".repeat(32)).join("HEAD"),
        ];
        let theirs = [
            data.join("memory/mine.json"),
            data.join("caches/mine.txt"),
            data.join("cli-tmp/mine.txt"),
            stores.join("notes.txt"),
        ];
        for path in ours.iter().chain(&theirs) {
            write(path, 1);
        }
        let report = report(&bases_of(&home), Some(&home));
        let mut listed: Vec<_> = report.leftovers.iter().map(|i| i.path.clone()).collect();
        listed.sort();
        let mut want = theirs.to_vec();
        want.sort();
        assert_eq!(listed, want);
        let text = render(&report);
        assert_eq!(text.matches("not recognized inside").count(), 4, "{text}");
    }

    #[test]
    fn a_link_in_the_caches_is_not_followed_for_its_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let outside = tmp.path().join("outside");
        write(&outside.join("stamp"), 0);
        fs::write(outside.join("stamp"), "1\n2\n/secret/project").unwrap();
        let caches = home.join(".local/share/lazarobox/caches");
        fs::create_dir_all(&caches).unwrap();
        symlink(&outside, caches.join("abc")).unwrap();
        let text = text_of(&home, ENTRIES);
        assert!(text.contains("caches/abc"), "{text}");
        assert!(!text.contains("Project:"), "{text}");
    }

    #[test]
    fn leftovers_name_each_unknown_once_and_no_known_place() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        write(&home.join(".cache/lazarobox/inner"), 1);
        write(&home.join(".local/share/lazarobox/chat.db"), 1);
        write(&home.join(".config/lazarobox/config.toml"), 1);
        let bases = bases_of(&home);
        let report = report(&bases, Some(&home));
        let paths: Vec<_> = report.leftovers.iter().map(|i| i.path.clone()).collect();
        // The cache folder is named whole; lazarobox's own folders never are.
        assert_eq!(paths, [home.join(".cache/lazarobox")]);
    }

    #[test]
    fn the_entry_limit_reaches_the_report() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        for n in 0..5 {
            write(&home.join(format!(".local/share/lazarobox/caches/{n}")), 1);
        }
        assert!(!text_of(&home, ENTRIES).contains("Partial:"));
        let text = text_of(&home, 2);
        assert!(text.contains("Package caches: at least "), "{text}");
    }

    #[test]
    fn a_closed_pipe_is_not_an_error() {
        assert_eq!(status(Ok(())), 0);
        assert_eq!(status(Err(io::ErrorKind::BrokenPipe.into())), 0);
        assert_eq!(status(Err(io::ErrorKind::StorageFull.into())), 1);
    }

    #[test]
    fn hard_links_across_places_count_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
        write(&one.join("a"), 1 << 16);
        fs::create_dir_all(&two).unwrap();
        fs::hard_link(one.join("a"), two.join("a")).unwrap();
        let mut seen = HashSet::new();
        let first = measure(std::slice::from_ref(&one), bound(), &mut seen).unwrap();
        let second = measure(std::slice::from_ref(&two), bound(), &mut seen).unwrap();
        assert!(first.bytes >= 1 << 16 && second.bytes < 1 << 16);
    }

    fn bases_of(home: &Path) -> Bases {
        let env = |name: &str| (name == "HOME").then(|| home.as_os_str().to_owned());
        bases(&env, home).unwrap()
    }

    fn text_of(home: &Path, entries: usize) -> String {
        render(&report_within(&bases_of(home), Some(home), entries))
    }

    #[test]
    fn without_a_home_there_is_nothing_to_report() {
        assert_eq!(bases(&|_| None, Path::new("/")), None);
    }

    /// Every file and folder lazarobox writes under its own folders: the base
    /// folder and the path below it. A new one goes here and in
    /// `core::storage::places`; the two tests below fail until both know it.
    const WRITTEN: &[(&str, &str)] = &[
        ("data", "lazarobox/chat.db"),
        ("data", "lazarobox/memory"),
        ("data", "lazarobox/memory.lock"),
        ("data", "lazarobox/machine-id"),
        ("data", "lazarobox/caches"),
        ("data", "lazarobox/llama.cpp"),
        ("data", "lazarobox/cli-tmp"),
        ("data", "lazarobox/cli-cwd"),
        ("data", "lazarobox/run"),
        ("data", "lazarobox/update-check.json"),
        ("data", "lazarobox/star.json"),
        ("data", "applications/lazarobox.desktop"),
        ("data", "icons/hicolor"),
        ("state", "lazarobox/remote-git"),
        ("state", "lazarobox/llama-server.log"),
        ("state", "lazarobox/engram-serve.log"),
        ("state", "lazarobox/terminals.json"),
        ("config", "lazarobox/config.toml"),
        ("config", "lazarobox/prompts"),
        ("config", "lazarobox/secrets.toml"),
        ("config", "lazarobox/google-oauth-client.json"),
        ("config", "lazarobox/lazarobox-google-client.json"),
        ("runtime", "lazarobox"),
        ("runtime", "lazarobox-run"),
    ];

    #[test]
    fn every_path_lazarobox_writes_has_a_place() {
        let home = Path::new("/h");
        let env = |name: &str| match name {
            "HOME" => Some(OsString::from("/h")),
            "XDG_RUNTIME_DIR" => Some(OsString::from("/run/user/1")),
            _ => None,
        };
        let bases = bases(&env, home).unwrap();
        let limits = Limits {
            runs: 1,
            remote_stores: 1,
        };
        let placed: Vec<PathBuf> = (places(&bases, limits).into_iter())
            .flat_map(|place| place.paths)
            .collect();
        for (base, rest) in WRITTEN {
            let path = match *base {
                "data" => &bases.data,
                "state" => &bases.state,
                "config" => &bases.config,
                _ => bases.runtime.as_ref().unwrap(),
            }
            .join(rest);
            // A theme folder is shared: the place holds lazarobox's icons in it.
            let covered = |p: &PathBuf| path.starts_with(p) || p.starts_with(&path);
            assert!(
                placed.iter().any(covered),
                "no place for {}",
                path.display()
            );
        }
    }

    /// The names the code joins onto a variable that holds one of lazarobox's
    /// folders, with where it does. A name joined onto a variable called
    /// otherwise, or given by a constant, is not seen.
    fn joined_names(dir: &Path, found: &mut Vec<(String, PathBuf)>) {
        const HOLDERS: [&str; 6] = [
            "data",
            "data_home",
            "state",
            "config",
            "runtime",
            "join(\"lazarobox\")",
        ];
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if path.is_dir() {
                joined_names(&path, found);
                continue;
            }
            // The report's own two files name the places; they write nothing.
            let report = name == "storage.rs";
            if report || !name.ends_with(".rs") || name.contains("test") || name.contains("_live") {
                continue;
            }
            let text = fs::read_to_string(&path).unwrap();
            let tests = [
                "#[cfg(test)]\nmod ",
                "\nmod tests",
                "\npub(crate) mod tests",
            ];
            let end = tests.iter().filter_map(|mark| text.find(mark)).min();
            let code = &text[..end.unwrap_or(text.len())];
            let code: String = (code.lines())
                .map(str::trim)
                .filter(|line| !line.starts_with("//"))
                .collect();
            let parts: Vec<&str> = code.split(".join(\"").collect();
            for (i, part) in parts.iter().enumerate().skip(1) {
                let before = parts[..i].join(".join(\"");
                let held = HOLDERS.iter().any(|holder| {
                    before.strip_suffix(holder).is_some_and(|rest| {
                        !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_')
                            || holder.starts_with("join")
                    })
                });
                if held {
                    let joined = part.split('"').next().unwrap();
                    // Text glued with a separator is no file name.
                    if !joined.contains(['\\', ' ']) {
                        found.push((joined.to_owned(), path.clone()));
                    }
                }
            }
        }
    }

    #[test]
    fn a_name_joined_onto_a_lazarobox_folder_is_listed() {
        // Joined onto a folder of another program, or of one command's turn.
        const NOT_LAZAROBOXS: [&str; 2] = ["git/config", "settings.json"];
        let mut found = Vec::new();
        joined_names(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut found,
        );
        assert!(found.iter().any(|(name, _)| name == "machine-id"));
        for (name, file) in found {
            let listed = name == "lazarobox"
                || NOT_LAZAROBOXS.contains(&name.as_str())
                || WRITTEN.iter().any(|(_, rest)| {
                    let rest = rest.strip_prefix("lazarobox/").unwrap_or(rest);
                    let name = name.strip_prefix("lazarobox/").unwrap_or(&name);
                    Path::new(rest).starts_with(name)
                });
            assert!(
                listed,
                "{} writes {name:?}: give it a place",
                file.display()
            );
        }
    }

    #[test]
    fn the_machine_id_is_a_place_with_its_temporary_file() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        write(&home.join(".local/share/lazarobox/machine-id"), 1);
        write(&home.join(".local/share/lazarobox/.machine-id.12-0.tmp"), 1);
        let report = report(&bases_of(&home), Some(&home));
        assert_eq!(report.leftovers, []);
        let (place, ..) = &report.found[0];
        assert_eq!((place.name, place.paths.len()), ("Machine id", 2));
    }
}
