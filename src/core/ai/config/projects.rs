//! `[[ai.projects]]` and the local-only rule of a chat (project-engine-policy,
//! design D1 and D2). Pure: the disk is only touched through the function the
//! runtime hands to [`AiConfig::resolve_projects`].

use std::path::{Path, PathBuf};

use toml::{Table, Value};

use super::{AiConfig, LocalOnlySource};
use crate::core::config::{ConfigEdit, note_unknown_keys};

/// One `[[ai.projects]]` entry.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ProjectEntry {
    /// The root as written (`~` kept): what the notices name.
    root: String,
    /// Its position in the file, for notices.
    index: usize,
    local_only: bool,
    /// Where the root lies on this machine: its expanded text and, once
    /// resolved, its real path. A symlinked root matches by either, so it
    /// never fails open.
    places: Vec<PathBuf>,
}

impl ProjectEntry {
    pub fn root(&self) -> &str {
        &self.root
    }

    pub fn local_only(&self) -> bool {
        self.local_only
    }

    fn contains(&self, folder: &Path) -> bool {
        let fold = cfg!(target_os = "macos");
        self.places.iter().any(|place| covers(place, folder, fold))
    }

    /// The expanded text of the root: absolute as written, or `~` against
    /// `home`. `None` for a `~` root without a home.
    fn expanded(&self, home: Option<&Path>) -> Option<PathBuf> {
        match (self.root.as_str(), self.root.strip_prefix("~/"), home) {
            ("~", _, Some(home)) => Some(home.to_path_buf()),
            (_, Some(rest), Some(home)) => Some(home.join(rest)),
            (root, _, _) if root.starts_with('/') => Some(PathBuf::from(root)),
            _ => None,
        }
    }
}

/// Whether `folder` is `place` or lies under it, by whole components. With
/// `fold`, case is ignored (macOS volumes are case-insensitive).
fn covers(place: &Path, folder: &Path, fold: bool) -> bool {
    if !fold {
        return folder.starts_with(place);
    }
    let lower = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    lower(folder).starts_with(&lower(place))
}

/// Why a chat is local only: nothing, or the source that decided. The first
/// source that applies is named; no input ever makes the rule looser.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct LocalRule {
    by: Option<LocalOnlySource>,
}

impl LocalRule {
    /// No rule: the behaviour of a build without this feature.
    pub fn off() -> Self {
        Self { by: None }
    }

    pub fn required(&self) -> bool {
        self.by.is_some()
    }

    pub fn by(&self) -> Option<&LocalOnlySource> {
        self.by.as_ref()
    }

    /// The stricter of two rules: `self` if it requires local, else `other`.
    /// Never looser than either (a run keeps what it started with).
    pub fn or(self, other: &LocalRule) -> LocalRule {
        if self.required() { self } else { other.clone() }
    }
}

/// The rule of a chat from the global switch and its project, in the order
/// the notices name them (global first).
pub fn local_rule(global: Option<LocalOnlySource>, project: Option<LocalOnlySource>) -> LocalRule {
    LocalRule {
        by: global.or(project),
    }
}

/// The source of the first entry with `local_only = true` that covers
/// `folder` (the root, or anything under it).
pub fn project_source(entries: &[ProjectEntry], folder: &Path) -> Option<LocalOnlySource> {
    entries
        .iter()
        .find(|entry| entry.local_only && entry.contains(folder))
        .map(|entry| LocalOnlySource::Project {
            root: entry.root.clone(),
        })
}

impl AiConfig {
    /// The `[[ai.projects]]` entries, in file order.
    pub fn projects(&self) -> &[ProjectEntry] {
        &self.projects
    }

    /// Replaces the entries (tests build a config this way).
    #[cfg(test)]
    pub fn set_projects(&mut self, entries: Vec<ProjectEntry>) {
        self.projects = entries;
    }

    /// Expands the `~` of every root against `home` and adds the real path
    /// `canon` finds for it. Called once at start by the runtime. Returns a
    /// problem for each root that cannot be applied.
    pub fn resolve_projects(
        &mut self,
        home: Option<&Path>,
        canon: &dyn Fn(&Path) -> Option<PathBuf>,
    ) -> Vec<String> {
        let mut problems = Vec::new();
        for entry in &mut self.projects {
            let Some(literal) = entry.expanded(home) else {
                problems.push(format!(
                    "ai.projects[{}].root: ~ needs HOME, which is not set \
                     (this entry cannot be applied)",
                    entry.index
                ));
                entry.places.clear();
                continue;
            };
            let real = canon(&literal).filter(|real| *real != literal);
            entry.places = std::iter::once(literal).chain(real).collect();
        }
        problems
    }
}

impl ProjectEntry {
    /// Whether the entry names exactly `root`, by any of its places.
    pub fn names(&self, root: &Path) -> bool {
        self.places.iter().any(|place| place == root)
    }
}

impl AiConfig {
    /// Whether an entry that names exactly `root` (by any of its places) makes
    /// it local only.
    pub fn project_on(&self, root: &Path) -> bool {
        self.projects
            .iter()
            .any(|entry| entry.local_only && entry.names(root))
    }

    /// Takes the entries of `other` (a save whose rule change must wait).
    pub fn keep_projects_of(&mut self, other: &AiConfig) {
        self.projects = other.projects.clone();
    }

    /// Turns the entries that name exactly `root` on or off (the menu's
    /// `This project` row): on flips the first entry that names it, or adds
    /// one written as the absolute path; off drops the ones that are on.
    pub fn set_project(&mut self, root: &Path, on: bool) {
        if !on {
            self.projects
                .retain(|entry| !(entry.local_only && entry.names(root)));
        } else if !self.project_on(root) {
            if let Some(entry) = self.projects.iter_mut().find(|entry| entry.names(root)) {
                entry.local_only = true;
            } else {
                self.projects.push(ProjectEntry {
                    root: root.to_string_lossy().into_owned(),
                    index: self.projects.len(),
                    local_only: true,
                    places: vec![root.to_path_buf()],
                });
            }
        }
    }

    /// The edits that take `before`'s entries to this config's, by root as
    /// written: the ones turned off first, then the ones turned on.
    pub fn project_edits(&self, before: &AiConfig) -> Vec<ConfigEdit> {
        let on = |config: &AiConfig, root: &str| {
            config
                .projects
                .iter()
                .any(|entry| entry.local_only && entry.root == root)
        };
        let mut edits: Vec<ConfigEdit> = Vec::new();
        let mut push = |root: &str, now: bool| {
            let edit = ConfigEdit::project(root, now);
            if !edits.contains(&edit) {
                edits.push(edit);
            }
        };
        for entry in before.projects.iter().filter(|entry| entry.local_only) {
            if !on(self, &entry.root) {
                push(&entry.root, false);
            }
        }
        for entry in self.projects.iter().filter(|entry| entry.local_only) {
            if !on(before, &entry.root) {
                push(&entry.root, true);
            }
        }
        edits
    }
}

const PROBLEM_SHAPE: &str = "ai.projects: expected an array of tables";

/// Reads `[[ai.projects]]`. An entry with a bad `root` is skipped, a wrong
/// `local_only` fails closed to `true`; both are reported.
pub(super) fn read(table: &Table, problems: &mut Vec<String>) -> Vec<ProjectEntry> {
    let Some(ai) = table.get("ai").and_then(Value::as_table) else {
        return Vec::new();
    };
    let entries = match ai.get("projects") {
        None => return Vec::new(),
        Some(Value::Array(entries)) => entries,
        Some(_) => {
            problems.push(PROBLEM_SHAPE.to_owned());
            return Vec::new();
        }
    };
    let mut kept = Vec::new();
    let mut shape_reported = false;
    for (index, entry) in entries.iter().enumerate() {
        let Value::Table(entry) = entry else {
            if !shape_reported {
                problems.push(PROBLEM_SHAPE.to_owned());
                shape_reported = true;
            }
            continue;
        };
        let path = format!("ai.projects[{index}]");
        let root = match entry.get("root") {
            Some(Value::String(root))
                if root.starts_with('/') || root == "~" || root.starts_with("~/") =>
            {
                root.clone()
            }
            _ => {
                problems.push(format!("{path}.root: expected an absolute path"));
                continue;
            }
        };
        let local_only = match entry.get("local_only") {
            None => false,
            Some(Value::Boolean(on)) => *on,
            Some(_) => {
                problems.push(format!(
                    "{path}.local_only: expected true or false \
                     (local only is on for this project until this is fixed)"
                ));
                true
            }
        };
        let mut entry = ProjectEntry {
            root,
            index,
            local_only,
            places: Vec::new(),
        };
        entry.places = entry.expanded(None).into_iter().collect();
        kept.push(entry);
    }
    kept
}

/// Reports the keys of `[[ai.projects]]` entries that are not read.
pub(super) fn note_unknown(ai: &Table, problems: &mut Vec<String>) {
    let Some(Value::Array(entries)) = ai.get("projects") else {
        return;
    };
    for (index, entry) in entries.iter().enumerate() {
        if let Value::Table(entry) = entry {
            let path = format!("ai.projects[{index}]");
            note_unknown_keys(entry, &path, &["root", "local_only"], problems);
        }
    }
}

#[cfg(test)]
mod tests;
