//! What a command changed in its project: a look before the run and one
//! after it. It reads names and times only, follows no link, and writes
//! nothing. The git places of the project's own `.git` are told apart, by
//! [`super::integrity`].

use std::collections::{BTreeMap, VecDeque, hash_map::DefaultHasher};
use std::fs::{self, Metadata};
use std::hash::{Hash, Hasher};
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};

use crate::core::ai::sanitize::visible;
use crate::core::ai::tools::label;
use crate::core::ai::tools::paths::is_build_file;

#[cfg(test)]
mod tests;

/// What every line for the user starts with.
pub use crate::core::ai::chat::FILES_NOTICE as FILES_PREFIX;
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
    pub cut: bool,
}

impl Report {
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
            .collect()
    }

    /// The same for the model: the names are the program's, so they are data.
    pub fn note(&self, nonce: &str) -> Option<String> {
        let lines = self.lines();
        (!lines.is_empty()).then(|| format!("\n{}", label::wrap(nonce, &lines.join("\n"))))
    }
}

pub fn look(root: &Path) -> Files {
    look_up_to(root, CAP)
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

/// The entries of `dir` in name order, with what each is. No link is followed.
fn listed(dir: &Path) -> Vec<(PathBuf, Metadata)> {
    // A folder swapped for a link is not read.
    if !fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) {
        return Vec::new();
    }
    let mut entries: Vec<(PathBuf, Metadata)> = (fs::read_dir(dir).into_iter().flatten())
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            let meta = fs::symlink_metadata(&path).ok()?;
            Some((path, meta))
        })
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

/// Breadth first, so the files near the root are seen before a cap.
pub(crate) fn look_up_to(root: &Path, cap: usize) -> Files {
    let mut files = Files {
        root: root.to_owned(),
        ..Files::default()
    };
    let mut hash = DefaultHasher::new();
    let mut modules = 0;
    let mut dirs = VecDeque::from([root.to_owned()]);
    let mut seen = 0;
    while let Some(dir) = dirs.pop_front() {
        for (path, meta) in listed(&dir) {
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
            match name {
                "node_modules" => {
                    for (bin, meta) in listed(&path.join(".bin")) {
                        files.keep(&bin, &meta);
                    }
                    files.modules_cut |= !walk_all(&path, &mut modules, &mut hash);
                }
                // The project's own is told by the integrity check.
                ".git" if dir != root => {
                    let hooks = listed(&path.join("hooks"));
                    let config = path.join("config");
                    let config = fs::symlink_metadata(&config).ok().map(|m| (config, m));
                    for (path, meta) in hooks.into_iter().chain(config) {
                        files.keep(&path, &meta);
                    }
                }
                ".git" => {}
                name if LEFT_OUT.contains(&name) => {}
                _ => dirs.push_back(path),
            }
        }
    }
    files.modules = hash.finish();
    files
}

/// Mixes everything under `dir` into `hash`; `false` once over the cap.
fn walk_all(dir: &Path, seen: &mut usize, hash: &mut DefaultHasher) -> bool {
    let mut dirs = vec![dir.to_owned()];
    while let Some(dir) = dirs.pop() {
        for (path, meta) in listed(&dir) {
            *seen += 1;
            if *seen > MODULES_CAP {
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
    fn keep(&mut self, path: &Path, meta: &Metadata) {
        if let Ok(rel) = path.strip_prefix(&self.root) {
            self.entries.insert(rel.to_owned(), stamp(path, meta));
        }
    }
}

/// Whether something outside the sandbox may run `rel` later.
fn runs_later(rel: &Path) -> bool {
    let parts: Vec<&str> = rel.iter().filter_map(|part| part.to_str()).collect();
    is_build_file(rel)
        || parts.windows(2).any(|w| w == ["node_modules", ".bin"])
        // Any editor setting may name a program to start. Of a nested
        // repository only its hooks and settings are kept.
        || parts.iter().any(|part| matches!(*part, ".vscode" | ".git"))
}

/// Whether the link at `rel` names a place outside the project.
fn leads_out(rel: &Path, target: &Path) -> bool {
    if target.is_absolute() {
        return true;
    }
    let mut depth = rel.parent().map_or(0, |dir| dir.components().count());
    for part in target.components() {
        match part {
            Component::ParentDir if depth == 0 => return true,
            Component::ParentDir => depth -= 1,
            Component::Normal(_) => depth += 1,
            _ => {}
        }
    }
    false
}

/// `rel` as it can be drawn on one line.
fn shown(rel: &Path, stamp: &Stamp) -> String {
    let name = rel
        .to_string_lossy()
        .replace('\n', "\u{27e8}U+000A\u{27e9}");
    let out = stamp.link.as_deref().is_some_and(|to| leads_out(rel, to));
    let out = if out {
        " (a link out of the project)"
    } else {
        ""
    };
    format!("{}{out}", visible(&name))
}

pub fn compare(before: &Files, after: &Files) -> Report {
    let mut report = Report {
        cut: before.cut || after.cut,
        ..Report::default()
    };
    let mut say = |list: &mut Vec<String>, what: &str, rel: &Path, stamp: &Stamp| {
        let name = shown(rel, stamp);
        if runs_later(rel) {
            let line = format!("{name} was {what}; it can run later outside the sandbox");
            report.later.push(line);
        }
        list.push(name);
    };
    let (mut created, mut changed, mut deleted) = (Vec::new(), Vec::new(), Vec::new());
    for (rel, stamp) in &after.entries {
        match before.entries.get(rel) {
            Some(old) if old != stamp => say(&mut changed, "changed", rel, stamp),
            // Over a cap, what one look lacks was maybe not reached.
            None if !report.cut => say(&mut created, "created", rel, stamp),
            _ => {}
        }
    }
    for (rel, stamp) in &before.entries {
        if !report.cut && !after.entries.contains_key(rel) {
            say(&mut deleted, "deleted", rel, stamp);
        }
    }
    report.created = created;
    report.changed = changed;
    report.deleted = deleted;
    report.modules = if before.modules_cut || after.modules_cut {
        Some("node_modules is too large to compare: it may have changed")
    } else {
        (!report.cut && before.modules != after.modules).then_some("node_modules changed")
    };
    report
}
