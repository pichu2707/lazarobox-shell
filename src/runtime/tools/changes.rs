//! What a command changed in its project: a look before the run and one
//! after it. It reads names and times only, follows no link, and writes
//! nothing. The git places of the project's own `.git` are told apart, by
//! [`super::integrity`].

use std::collections::{BTreeMap, BTreeSet, VecDeque, hash_map::DefaultHasher};
use std::fs::{self, Metadata};
use std::hash::{Hash, Hasher};
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::core::ai::sanitize::visible;
use crate::core::ai::tools::label;
use crate::core::ai::tools::paths::is_build_file;

#[cfg(test)]
mod tests;

/// What every line for the user starts with.
pub use crate::core::ai::chat::FILES_NOTICE as FILES_PREFIX;
/// What a line about what was not looked at starts with.
pub use crate::core::ai::chat::FILES_SKIPPED as SKIPPED_PREFIX;
/// The most names of one kind a line holds, and the most lines of files that
/// run later.
pub(crate) const SHOWN: usize = 40;
/// The most entries of a project compared.
const CAP: usize = 50_000;
/// The most entries of `node_modules` compared.
const MODULES_CAP: usize = 200_000;
/// Folders of dependencies, caches and build output.
const LEFT_OUT: [&str; 9] = [
    "target",
    ".pnpm-store",
    ".venv",
    "venv",
    "__pycache__",
    ".pytest_cache",
    ".mypy_cache",
    ".ruff_cache",
    ".next",
];

/// What tells one version of a file from another. The time of the last status
/// change cannot be set back by a program.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Stamp {
    len: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    inode: u64,
    mode: u32,
    link: Option<PathBuf>,
}

/// The files of a project at one moment.
#[derive(Debug, Default)]
pub struct Files {
    root: PathBuf,
    entries: BTreeMap<PathBuf, Stamp>,
    /// One number for all of `node_modules`, however deep.
    modules: u64,
    /// Every folder looked at, with its mode.
    folders: BTreeMap<PathBuf, u32>,
    /// Folders that could not be looked into.
    unread: BTreeSet<PathBuf>,
    /// The names of the folders left out that are there.
    skipped: BTreeSet<&'static str>,
    /// Folders that hold a folder not walked as the others: not empty ones.
    holds: BTreeSet<PathBuf>,
    /// Over a cap: not everything is here.
    cut: bool,
    modules_cut: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub created: Vec<String>,
    pub changed: Vec<String>,
    pub deleted: Vec<String>,
    /// The files that may run later, outside the sandbox, one line each.
    pub later: Vec<String>,
    modules: Option<&'static str>,
    /// What was left out or could not be looked into.
    unseen: Vec<String>,
    pub cut: bool,
}

impl Report {
    /// Whether there is more to tell than what was not looked at.
    pub fn changed_something(&self) -> bool {
        let lists = [&self.created, &self.changed, &self.deleted, &self.later];
        lists.iter().any(|list| !list.is_empty()) || self.modules.is_some() || self.cut
    }

    /// The lines for the user; none when nothing changed.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        let kinds = [
            ("created", &self.created),
            ("changed", &self.changed),
            ("deleted", &self.deleted),
        ];
        for (kind, names) in kinds {
            if names.is_empty() {
                continue;
            }
            let shown = names[..names.len().min(SHOWN)].join(", ");
            let more = match names.len().saturating_sub(SHOWN) {
                0 => String::new(),
                n => format!(" +{n} more"),
            };
            lines.push(format!("{kind} {shown}{more}"));
        }
        lines.extend(self.later.iter().take(SHOWN).cloned());
        if let n @ 1.. = self.later.len().saturating_sub(SHOWN) {
            lines.push(format!("{n} more files that can run later changed"));
        }
        lines.extend(self.modules.map(str::to_owned));
        if self.cut {
            lines.push("too many files to compare: this list is not complete".to_owned());
        }
        (lines.into_iter())
            .map(|line| format!("{FILES_PREFIX}{line}"))
            .chain((self.unseen.iter()).map(|line| format!("{SKIPPED_PREFIX}{line}")))
            .collect()
    }

    /// The same for the model: the names are the program's, so they are data.
    pub fn note(&self, nonce: &str) -> Option<String> {
        let lines = self.lines();
        (!lines.is_empty()).then(|| format!("\n{}", label::wrap(nonce, &lines.join("\n"))))
    }
}

pub fn look(root: &Path) -> Files {
    look_up_to(root, CAP, MODULES_CAP)
}

fn stamp(path: &Path, meta: &Metadata) -> Stamp {
    Stamp {
        len: meta.len(),
        mtime: (meta.mtime(), meta.mtime_nsec()),
        ctime: (meta.ctime(), meta.ctime_nsec()),
        inode: meta.ino(),
        mode: meta.mode(),
        link: meta
            .is_symlink()
            .then(|| fs::read_link(path).ok())
            .flatten(),
    }
}

/// The entries of `dir` in name order, with what each is; `None` when it
/// cannot be looked into. No link is followed.
fn listed(dir: &Path) -> Option<Vec<(PathBuf, Metadata)>> {
    let gone = |e: &std::io::Error| e.kind() == ErrorKind::NotFound;
    // A folder swapped for a link is not read.
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Err(e) if !gone(&e) => return None,
        _ => return Some(Vec::new()),
    }
    let mut entries = Vec::new();
    for entry in fs::read_dir(dir).ok()? {
        let path = entry.ok()?.path();
        match fs::symlink_metadata(&path) {
            Ok(meta) => entries.push((path, meta)),
            Err(e) if gone(&e) => {}
            Err(_) => return None,
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Some(entries)
}

/// Breadth first, so the files near the root are seen before a cap.
pub(crate) fn look_up_to(root: &Path, cap: usize, modules_cap: usize) -> Files {
    let mut files = Files {
        root: root.to_owned(),
        ..Files::default()
    };
    let mut hash = DefaultHasher::new();
    let mut modules = 0;
    let mut dirs = VecDeque::from([root.to_owned()]);
    let mut seen = 0;
    while let Some(dir) = dirs.pop_front() {
        for (path, meta) in files.open(&dir) {
            seen += 1;
            if seen > cap {
                files.cut = true;
                return files;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if !meta.is_dir() {
                files.keep(&path, &meta);
                continue;
            }
            if matches!(name, ".git" | "node_modules") || LEFT_OUT.contains(&name) {
                let holder = dir.strip_prefix(&files.root).unwrap_or(&dir).to_owned();
                files.holds.insert(holder);
            }
            if let Some(left_out) = LEFT_OUT.iter().find(|left| **left == name) {
                files.skipped.insert(left_out);
                if matches!(name, ".venv" | "venv") {
                    files.environment(&path);
                }
                continue;
            }
            match name {
                "node_modules" => {
                    files.all(&path.join(".bin"));
                    files.modules_cut |= !walk_all(&path, &mut modules, modules_cap, &mut hash);
                }
                // The project's own is told by the integrity check.
                ".git" if dir != root => {
                    files.all(&path.join("hooks"));
                    let config = path.join("config");
                    if let Ok(meta) = fs::symlink_metadata(&config) {
                        files.keep(&config, &meta);
                    }
                }
                ".git" => {}
                _ => {
                    files.folder(&path, &meta);
                    dirs.push_back(path);
                }
            }
        }
    }
    files.modules = hash.finish();
    files
}

/// Mixes everything under `dir` into `hash`; `false` once over the cap.
fn walk_all(dir: &Path, seen: &mut usize, cap: usize, hash: &mut DefaultHasher) -> bool {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        // A folder in there that closes changes the number.
        let Some(entries) = listed(&dir) else {
            dir.hash(hash);
            continue;
        };
        for (path, meta) in entries {
            *seen += 1;
            if *seen > cap {
                return false;
            }
            path.hash(hash);
            stamp(&path, &meta).hash(hash);
            if meta.is_dir() {
                dirs.push(path);
            }
        }
    }
    true
}

impl Files {
    fn empty(&self, folder: &Path) -> bool {
        let under = |path: &PathBuf| path != folder && path.starts_with(folder);
        !self.entries.keys().any(under)
            && !self.folders.keys().any(under)
            && !self.unread.contains(folder)
            && !self.holds.contains(folder)
    }

    fn keep(&mut self, path: &Path, meta: &Metadata) {
        if let Ok(rel) = path.strip_prefix(&self.root) {
            self.entries.insert(rel.to_owned(), stamp(path, meta));
        }
    }

    fn folder(&mut self, path: &Path, meta: &Metadata) {
        if let Ok(rel) = path.strip_prefix(&self.root) {
            self.folders.insert(rel.to_owned(), meta.mode() & 0o7777);
        }
    }

    /// The entries of `dir`, noting it when it cannot be looked into.
    fn open(&mut self, dir: &Path) -> Vec<(PathBuf, Metadata)> {
        listed(dir).unwrap_or_else(|| {
            let rel = dir.strip_prefix(&self.root).unwrap_or(dir);
            self.unread.insert(rel.to_owned());
            Vec::new()
        })
    }

    /// Keeps what `dir` holds, one level.
    fn all(&mut self, dir: &Path) {
        for (path, meta) in self.open(dir) {
            self.keep(&path, &meta);
        }
    }

    /// Of a virtual environment: its programs, and the path files Python runs
    /// at every start.
    fn environment(&mut self, venv: &Path) {
        self.all(&venv.join("bin"));
        for (version, _) in self.open(&venv.join("lib")) {
            for (path, meta) in self.open(&version.join("site-packages")) {
                if path.extension().is_some_and(|ext| ext == "pth") {
                    self.keep(&path, &meta);
                }
            }
        }
    }
}

/// Names that an editor, an agent or a tool starts something from, beside the
/// build files.
const STARTS: [&str; 24] = [
    "agents.md",
    "claude.md",
    "gemini.md",
    ".cursorrules",
    "opencode.json",
    ".nvim.lua",
    ".lazy.lua",
    ".dir-locals.el",
    "taskfile.yml",
    "gradlew",
    "mvnw",
    "configure",
    "meson.build",
    "flake.nix",
    "shell.nix",
    "composer.json",
    "gemfile",
    "directory.build.props",
    "lefthook.yml",
    "procfile",
    "sitecustomize.py",
    ".gdbinit",
    "jenkinsfile",
    "azure-pipelines.yml",
];
const STARTS_ENDINGS: [&str; 4] = [".code-workspace", ".csproj", ".pth", ".tf"];
const STARTS_FOLDERS: [&str; 10] = [
    ".vscode",
    ".git",
    ".cursor",
    ".codex",
    ".gemini",
    ".opencode",
    ".idea",
    ".zed",
    ".circleci",
    ".husky",
];

/// Whether something outside the sandbox may run `rel` later.
fn runs_later(rel: &Path) -> bool {
    let parts: Vec<String> = rel
        .iter()
        .filter_map(|part| part.to_str())
        .map(str::to_ascii_lowercase)
        .collect();
    let Some((name, folders)) = parts.split_last() else {
        return false;
    };
    let under = |a: &str, b: &str| folders.windows(2).any(|w| w[0] == a && w[1] == b);
    is_build_file(rel)
        || STARTS.contains(&name.as_str())
        || STARTS_ENDINGS.iter().any(|end| name.ends_with(end))
        // Any editor setting may name a program to start. Of a nested
        // repository only its hooks and settings are kept.
        || folders.iter().any(|part| STARTS_FOLDERS.contains(&part.as_str()))
        || under("node_modules", ".bin")
        || under(".venv", "bin")
        || under("venv", "bin")
        || under(".github", "actions")
}

/// Whether the link at `rel` of `root` names a place outside it.
fn leads_out(root: &Path, rel: &Path, target: &Path) -> bool {
    let from = root.join(rel.parent().unwrap_or(Path::new("")));
    !follow(from, target, 0).is_some_and(|to| to.starts_with(root))
}

/// Where `target` goes from the folder `at`, link by link, also past what is
/// not there: `..` after a link leaves from where that one leads. `None` for a
/// chain too long to follow.
fn follow(mut at: PathBuf, target: &Path, links: usize) -> Option<PathBuf> {
    if links > 40 {
        return None;
    }
    for part in target.components() {
        match part {
            Component::RootDir => at = PathBuf::from("/"),
            Component::ParentDir => {
                at.pop();
            }
            Component::Normal(name) => {
                at.push(name);
                if let Ok(next) = fs::read_link(&at) {
                    at.pop();
                    at = follow(at, &next, links + 1)?;
                }
            }
            _ => {}
        }
    }
    Some(at)
}

/// `rel` in quotes, as it can be drawn on one line: no name reads as two, or
/// as a count.
fn quoted(rel: &Path, end: &str) -> String {
    let name = rel
        .to_string_lossy()
        .replace('\n', "\u{27e8}U+000A\u{27e9}")
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{}{end}\"", visible(&name))
}

pub fn compare(before: &Files, after: &Files) -> Report {
    let mut report = Report {
        cut: before.cut || after.cut,
        ..Report::default()
    };
    // What one look did not reach is not said to be new, or gone.
    let reached = |files: &Files, rel: &Path| {
        !files.cut && !files.unread.iter().any(|dir| rel.starts_with(dir))
    };
    let later = |list: &mut Vec<String>, name: &str, what: &str| {
        list.push(format!(
            "{name} was {what}; it can run later outside the sandbox"
        ));
    };
    // An install writes hundreds: one line counts them.
    let program = |rel: &Path| {
        let parts: Vec<_> = rel.iter().collect();
        parts.windows(2).any(|w| w == ["node_modules", ".bin"])
    };
    let mut programs: Vec<String> = Vec::new();
    for (rel, stamp) in &after.entries {
        let old = before.entries.get(rel);
        let what = match old {
            Some(old) if old != stamp => "changed",
            None if reached(before, rel) => "created",
            _ => continue,
        };
        if program(rel) {
            programs.push(format!("{} was {what}", quoted(rel, "")));
            continue;
        }
        let out = (stamp.link.as_deref()).is_some_and(|to| leads_out(&after.root, rel, to));
        let mut name = quoted(rel, "");
        if out {
            name.push_str(" (a link out of the project)");
        }
        let executable = stamp.link.is_none()
            && stamp.mode & 0o111 != 0
            && old.is_none_or(|old| old.mode & 0o111 == 0);
        if runs_later(rel) {
            later(&mut report.later, &name, what);
        } else if executable {
            later(&mut report.later, &name, "made executable");
        }
        if old.is_some_and(|old| old.mode != stamp.mode) {
            name.push_str(&format!(" (mode now {:o})", stamp.mode & 0o7777));
        }
        match old {
            Some(_) => report.changed.push(name),
            None => report.created.push(name),
        }
    }
    for rel in before.entries.keys() {
        if !after.entries.contains_key(rel) && reached(after, rel) {
            if program(rel) {
                programs.push(format!("{} was deleted", quoted(rel, "")));
                continue;
            }
            let name = quoted(rel, "");
            if runs_later(rel) {
                later(&mut report.later, &name, "deleted");
            }
            report.deleted.push(name);
        }
    }
    let outside = "it can run later outside the sandbox";
    match programs.as_slice() {
        [] => {}
        [one] => report.later.push(format!("{one}; {outside}")),
        many => report.later.push(format!(
            "{} programs in node_modules/.bin changed; they can run later outside the sandbox",
            many.len()
        )),
    }
    for (rel, mode) in &after.folders {
        match before.folders.get(rel) {
            Some(old) if old != mode => {
                let name = quoted(rel, "/");
                report.changed.push(format!("{name} (mode now {mode:o})"));
            }
            None if reached(before, rel) && after.empty(rel) => {
                let name = quoted(rel, "/");
                report.created.push(format!("{name} (empty folder)"));
            }
            _ => {}
        }
    }
    report.modules = if before.modules_cut || after.modules_cut {
        Some("node_modules is too large to compare: it may have changed")
    } else {
        (!report.cut && before.modules != after.modules).then_some("node_modules changed")
    };
    let skipped: BTreeSet<&str> = before.skipped.union(&after.skipped).copied().collect();
    if !skipped.is_empty() {
        let names: Vec<&str> = skipped.into_iter().collect();
        report.unseen.push(names.join(", "));
    }
    let closed = before.unread.union(&after.unread);
    let unseen = closed.map(|dir| {
        let name = quoted(dir, "");
        match (before.unread.contains(dir), after.unread.contains(dir)) {
            (true, true) => format!("could still not look inside {name}"),
            (false, _) => format!("could not look inside {name}"),
            (true, false) => format!(
                "could not look inside {name} before the command: what changed in it is not known"
            ),
        }
    });
    report.unseen.extend(unseen.take(SHOWN));
    report
}
