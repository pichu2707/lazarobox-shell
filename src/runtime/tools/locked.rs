//! The places of a project a command gets read-only: git's and lazarobox's
//! own. The jail helper mounts them; here they are only chosen.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::core::ai::tools::allow::Program;

/// What a run in a project locks, and what it cannot.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Places {
    /// Canonical paths under the root. All exist, except possibly
    /// [`LZR`], which [`Reserved`](super::scratch::Reserved) makes.
    pub locked: Vec<PathBuf>,
    /// What stays writable although it should not, for the prompt.
    pub open: Option<String>,
}

/// lazarobox's folder in a project: `policy.toml` there is a protection, so a
/// command may not even create it.
pub const LZR: &str = ".lzr";

/// The most of a `.git` or `commondir` file read.
const POINTER_MAX: u64 = 4096;

/// The places of `root`, a canonical folder. Nothing outside it is named: what
/// a `.git` file points at elsewhere is neither granted nor locked.
pub fn places(root: &Path) -> Places {
    let mut places = Places::default();
    let mut open = Vec::new();
    let git = root.join(".git");
    match fs::symlink_metadata(&git) {
        Ok(meta) if meta.is_symlink() => open.push(".git"),
        Ok(meta) => {
            places.locked.push(git.clone());
            if meta.is_file() {
                places.locked.extend(pointed(root, &git));
            }
        }
        // A command could make one, with a hook git would later run outside:
        // [`Reserved`](super::scratch::Reserved) makes it empty, to be locked.
        Err(e) if e.kind() == ErrorKind::NotFound => places.locked.push(git),
        Err(_) => open.push(".git"),
    }
    let lzr = root.join(LZR);
    match fs::symlink_metadata(&lzr) {
        Ok(meta) if meta.is_dir() => places.locked.push(lzr),
        Err(e) if e.kind() == ErrorKind::NotFound => places.locked.push(lzr),
        _ => open.push(LZR),
    }
    if !open.is_empty() {
        places.open = Some(format!(
            "{} here is not a plain folder or file, so a command can change it",
            open.join(" and ")
        ));
    }
    places
}

/// What to tell when the project at `root` has a hook installer that the
/// read-only `.git` stopped, and no hook is installed yet.
pub fn hooks_note(root: &Path, program: Program) -> Option<String> {
    let text = |name: &str| fs::read_to_string(root.join(name)).unwrap_or_default();
    let command = if program == Program::Cargo {
        text("Cargo.lock")
            .contains("name = \"cargo-husky\"")
            .then_some("cargo clean -p cargo-husky && cargo test")?
    } else {
        let package = text("package.json");
        [
            ("husky", "npx husky"),
            ("simple-git-hooks", "npx simple-git-hooks"),
            ("lefthook", "npx lefthook install"),
        ]
        .into_iter()
        .find(|(name, _)| package.contains(&format!("\"{name}\"")))?
        .1
    };
    let git = root.join(".git");
    let installed = !git.is_dir()
        || text(".git/config").contains("hooksPath")
        || fs::read_dir(git.join("hooks")).is_ok_and(|hooks| {
            hooks
                .flatten()
                .any(|hook| !hook.file_name().to_string_lossy().ends_with(".sample"))
        });
    (!installed).then(|| {
        format!(
            "note: git hooks are not installed: .git is read-only inside the sandbox; to install them run `{command}` in a pane"
        )
    })
}

/// The git folders inside `root` that a `.git` file leads to: its `gitdir`,
/// and that folder's `commondir`.
fn pointed(root: &Path, git: &Path) -> Vec<PathBuf> {
    let inside = |base: &Path, text: &str| {
        let target = Path::new(text.trim_end_matches(['\n', '\r']));
        let real = fs::canonicalize(base.join(target)).ok()?;
        (real.is_dir() && real != root && real.starts_with(root)).then_some(real)
    };
    let mut found = Vec::new();
    let Some(own) = read(git)
        .as_deref()
        .and_then(|text| text.strip_prefix("gitdir: "))
        .and_then(|text| inside(root, text))
    else {
        return found;
    };
    let common = read(&own.join("commondir")).and_then(|text| inside(&own, &text));
    found.push(own);
    found.extend(common.filter(|common| !found.contains(common)));
    found
}

fn read(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    (meta.is_file() && meta.len() <= POINTER_MAX)
        .then(|| fs::read_to_string(path).ok())
        .flatten()
}

#[cfg(test)]
mod tests;
