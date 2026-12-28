//! The host's service sockets, out of a contained command's reach: Landlock
//! does not judge a connect to a path, so in the command's own mount namespace
//! the folders where services and user agents listen (the home among them)
//! are covered with empty ones, where only what was granted comes back, and
//! every other socket the system lists is covered one by one. A socket made
//! later, or under another name than listed, outside those folders is not
//! covered.

use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::imp::{cstring, mount};
use crate::core::ai::jail::JailSpec;

/// Passed to the program and naming folders it looks in.
const FOLDER_VARS: [&str; 7] = [
    "HOME",
    "CARGO_HOME",
    "RUSTUP_HOME",
    "GOPATH",
    "GOROOT",
    "GOCACHE",
    "GOMODCACHE",
];
/// Folders of the home that toolchains reach by name, and that may be links.
const HOME_NAMES: [&str; 13] = [
    ".cargo/registry",
    ".cargo/git",
    ".rustup",
    ".npm",
    ".cache/go-build",
    ".cache/yarn",
    ".cache/pip",
    "go/pkg/mod",
    ".local/share/pnpm",
    ".nvm",
    ".cache/pre-commit",
    // A Homebrew prefix in the home: libraries and venvs go through these.
    ".linuxbrew/opt",
    ".linuxbrew/etc",
];
/// What tools look up by name in the home and above the project. An empty file
/// stands where each one is, with no rule that lets it be read: gone, a registry
/// or a workspace would be dropped without a word, and the user's own file
/// could be changed through a bind of it.
const HOME_SETTINGS: [&str; 12] = [
    ".cargo/config.toml",
    ".cargo/config",
    ".cargo/credentials.toml",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".bunfig.toml",
    ".pip/pip.conf",
    ".config/pip/pip.conf",
    ".config/go/env",
    ".config/pnpm/rc",
    ".gitconfig",
];
const ABOVE_SETTINGS: [&str; 13] = [
    "Cargo.toml",
    ".cargo/config.toml",
    ".cargo/config",
    "package.json",
    "pnpm-workspace.yaml",
    ".npmrc",
    ".yarnrc.yml",
    "go.work",
    "go.mod",
    "pyproject.toml",
    "pytest.ini",
    "tox.ini",
    "setup.cfg",
];
/// Read from `CARGO_HOME`, wherever it is.
const CARGO_SETTINGS: [&str; 3] = ["config.toml", "config", "credentials.toml"];
/// The most entries of one folder looked at for links.
const LINK_ENTRIES: usize = 4096;
/// The folders where services listen: each gets an empty one over it, and so
/// does the home.
const HIDDEN: [&str; 3] = ["/run", "/var/run", "/tmp"];
/// Local databases listen here, and test suites connect to them: they stay.
const DATA_SERVICES: [&str; 2] = ["/run/postgresql", "/run/mysqld"];
/// Read to resolve names, and often a link into `/run`.
const RESOLVER: &str = "/etc/resolv.conf";

/// Covers the host's sockets, keeping every path `spec` grants where it was.
/// The working directory is entered again, so it is the one now in place.
pub(super) fn hide(spec: &JailSpec) -> Result<(), String> {
    let said = |what: &Path, e: io::Error| format!("{e} ({})", what.display());
    let cwd = std::env::current_dir().map_err(|e| format!("working directory: {e}"))?;
    // Read before anything is covered.
    let table = fs::read("/proc/self/net/unix").map_err(|e| format!("/proc/net/unix: {e}"))?;
    let covered = covered(spec)?;
    // Read before anything is covered, as the links are.
    let mut wanted = named();
    wanted.extend(links_to_granted(spec, &wanted, &covered));
    let settings = settings(spec, &covered);
    wanted.extend(settings.iter().cloned());
    let settings: Vec<PathBuf> = settings
        .iter()
        .filter_map(|f| fs::canonicalize(f).ok())
        .collect();
    let links = covered_links(&wanted, &covered);
    let mut held = Vec::new();
    for (target, source) in kept(spec, &covered) {
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(&source)
            .map_err(|e| said(&source, e))?;
        let folder = file.metadata().map_err(|e| said(&source, e))?.is_dir();
        held.push((target, file, folder));
    }
    for folder in &covered {
        if fs::symlink_metadata(folder).is_ok_and(|meta| meta.is_dir()) {
            let flags = libc::MS_NOSUID | libc::MS_NODEV;
            let target = cstring(folder)?;
            mount(
                Some(c"tmpfs"),
                &target,
                Some(c"tmpfs"),
                flags,
                Some(c"mode=0755"),
            )
            .map_err(|e| said(folder, e))?;
        }
    }
    let mut back: Vec<&Path> = Vec::new();
    for (target, file, folder) in &held {
        // A folder that is back brings what is below it.
        if back.iter().any(|done| target.starts_with(done)) {
            continue;
        }
        let made = if *folder {
            fs::create_dir_all(target)
        } else {
            let parent = target.parent().unwrap_or(Path::new("/"));
            fs::create_dir_all(parent).and_then(|()| fs::File::create(target).map(drop))
        };
        made.map_err(|e| said(target, e))?;
        let source = cstring(Path::new(&format!("/proc/self/fd/{}", file.as_raw_fd())))?;
        let flags = libc::MS_BIND | libc::MS_REC;
        mount(Some(&source), &cstring(target)?, None, flags, None).map_err(|e| said(target, e))?;
        back.push(target);
    }
    for file in settings.iter().filter(|file| is_under(file, &covered)) {
        stand_for(file).map_err(|e| said(file, e))?;
    }
    for (link, target) in &links {
        if fs::symlink_metadata(link).is_ok() {
            continue;
        }
        let parent = link.parent().unwrap_or(Path::new("/"));
        fs::create_dir_all(parent)
            .and_then(|()| std::os::unix::fs::symlink(target, link))
            .map_err(|e| said(link, e))?;
    }
    for socket in listed(&table) {
        // What the command makes or was granted is its own.
        let own = spec.rwx.iter().any(|root| socket.starts_with(root));
        if own || is_under(&socket, &covered) {
            continue;
        }
        // Gone, or in a folder this user cannot enter: nothing to connect to.
        if !fs::symlink_metadata(&socket).is_ok_and(|meta| meta.file_type().is_socket()) {
            continue;
        }
        let target = cstring(&socket)?;
        gone_is_covered(|| mount(Some(c"/dev/null"), &target, None, libc::MS_BIND, None))
            .map_err(|e| said(&socket, e))?;
    }
    std::env::set_current_dir(&cwd).map_err(|e| said(&cwd, e))
}

/// Puts an empty file in the cover where `file` was. One that is there already
/// came back with a granted folder, and stays as it is.
fn stand_for(file: &Path) -> io::Result<()> {
    if fs::symlink_metadata(file).is_ok() {
        return Ok(());
    }
    fs::create_dir_all(file.parent().unwrap_or(Path::new("/")))?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o0)
        .open(file)
        .map(drop)
}

/// A socket that went between the look and the mount has nothing to cover.
fn gone_is_covered(mount: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    match mount() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

/// The folders that get an empty one over them. A home that cannot be named
/// could not be covered, so it is a failure.
fn covered(spec: &JailSpec) -> Result<Vec<PathBuf>, String> {
    let mut out: Vec<PathBuf> = HIDDEN.map(PathBuf::from).to_vec();
    let home = spec
        .home
        .clone()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .and_then(|home| fs::canonicalize(home).ok())
        .ok_or("the home folder is unknown, so it cannot be covered")?;
    if home.parent().is_some() && !is_under(&home, &out) {
        out.push(home);
    }
    Ok(out)
}

/// The links that reach a granted place from beside it: those in a covered
/// folder of `looked` (a PATH folder) leading under an execute grant, and
/// those next to a granted folder, as a version alias is.
fn links_to_granted(spec: &JailSpec, looked: &[PathBuf], covered: &[PathBuf]) -> Vec<PathBuf> {
    let beside = spec.rx.iter().filter_map(|granted| granted.parent());
    let mut folders: Vec<&Path> = looked.iter().map(PathBuf::as_path).chain(beside).collect();
    folders.retain(|folder| is_under(folder, covered));
    folders.sort();
    folders.dedup();
    let mut out = Vec::new();
    for folder in folders {
        let mut entries = fs::read_dir(folder).into_iter().flatten().flatten();
        for entry in entries.by_ref().take(LINK_ENTRIES) {
            if !entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
                continue;
            }
            let path = entry.path();
            let leads = fs::canonicalize(&path);
            if leads.is_ok_and(|real| spec.rx.iter().any(|granted| real.starts_with(granted))) {
                out.push(path);
            }
        }
        if entries.next().is_some() {
            eprintln!(
                "lazarobox: {} has more than {LINK_ENTRIES} entries: links past those are missing in the sandbox",
                folder.display()
            );
        }
    }
    out
}

/// The settings files there are: in the covered home, in `CARGO_HOME` and
/// above each project root.
fn settings(spec: &JailSpec, covered: &[PathBuf]) -> Vec<PathBuf> {
    let above = spec
        .rwx
        .iter()
        .flat_map(|root| root.ancestors().skip(1))
        .flat_map(|folder| ABOVE_SETTINGS.map(|name| folder.join(name)));
    let home = covered
        .iter()
        .find(|folder| !HIDDEN.iter().any(|h| *folder == Path::new(h)));
    let own = home
        .into_iter()
        .flat_map(|home| HOME_SETTINGS.map(|name| home.join(name)));
    let cargo = std::env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute());
    let cargo = cargo
        .into_iter()
        .flat_map(|folder| CARGO_SETTINGS.map(|name| folder.join(name)));
    above
        .chain(own)
        .chain(cargo)
        .filter(|path| path.is_file())
        .collect()
}

fn is_under(path: &Path, folders: &[PathBuf]) -> bool {
    folders.iter().any(|folder| path.starts_with(folder))
}

/// The paths the program may look for by name.
fn named() -> Vec<PathBuf> {
    let set = |name: &str| std::env::var_os(name);
    let mut out: Vec<PathBuf> = FOLDER_VARS
        .iter()
        .filter_map(|name| set(name))
        .map(PathBuf::from)
        .collect();
    if let Some(path) = set("PATH") {
        out.extend(std::env::split_paths(&path));
    }
    if let Some(home) = set("HOME").map(PathBuf::from) {
        out.extend(HOME_NAMES.map(|name| home.join(name)));
    }
    out.retain(|path| path.is_absolute());
    out
}

/// The links met on the way to each of `paths` that lie in a `covered` folder,
/// with what they say.
fn covered_links(paths: &[PathBuf], covered: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let mut out = Vec::new();
    for path in paths {
        let mut wanted = path.clone();
        // A chain longer than this is a loop.
        for _ in 0..16 {
            let mut walked = PathBuf::new();
            let mut parts = wanted.components();
            let mut next = None;
            for part in parts.by_ref() {
                walked.push(part);
                if let Ok(target) = fs::read_link(&walked) {
                    let parent = walked.parent().unwrap_or(Path::new("/"));
                    next = Some(normal(&parent.join(&target)));
                    if is_under(&walked, covered) {
                        out.push((walked.clone(), target));
                    }
                    break;
                }
            }
            let Some(next) = next else {
                break;
            };
            wanted = parts.fold(next, |path, part| path.join(part));
        }
    }
    out.sort();
    out.dedup();
    out
}

/// What has to come back inside the covered folders, as the path it is wanted
/// at and the file that goes there, outer folders first.
fn kept(spec: &JailSpec, covered: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let granted = [
        &spec.rwx,
        &spec.rx,
        &spec.ro,
        &spec.rw,
        &spec.ro_files,
        &spec.rw_files,
    ];
    let mut wanted: Vec<PathBuf> = granted.into_iter().flatten().cloned().collect();
    wanted.extend(DATA_SERVICES.map(PathBuf::from));
    wanted.extend(links(Path::new(RESOLVER)));
    let mut out: Vec<(PathBuf, PathBuf)> = wanted
        .into_iter()
        // Bringing a whole covered folder back would undo it.
        .filter(|path| is_under(path, covered) && !covered.contains(path))
        .filter_map(|path| fs::canonicalize(&path).ok().map(|real| (path, real)))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// `path` and every path its chain of links goes through.
fn links(path: &Path) -> Vec<PathBuf> {
    let mut chain = vec![path.to_path_buf()];
    while chain.len() < 8 {
        let last = &chain[chain.len() - 1];
        let Ok(next) = fs::read_link(last) else {
            break;
        };
        let parent = last.parent().unwrap_or(Path::new("/"));
        chain.push(normal(&parent.join(next)));
    }
    chain
}

/// `path` with its `.` and `..` taken out, by name.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

/// The paths of the sockets in a `/proc/net/unix` table. A line is seven
/// fields and then the name, which may hold spaces; abstract names start with
/// `@` and are Landlock's to refuse.
pub(super) fn listed(table: &[u8]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = table
        .split(|b| *b == b'\n')
        .skip(1)
        .filter_map(|line| {
            let mut rest = line;
            for _ in 0..7 {
                let start = rest.iter().position(|b| *b != b' ')?;
                rest = &rest[start..];
                let end = rest.iter().position(|b| *b == b' ')?;
                rest = &rest[end + 1..];
            }
            rest.starts_with(b"/")
                .then(|| PathBuf::from(std::ffi::OsStr::from_bytes(rest)))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
