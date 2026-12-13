//! Finds and reads `.lzr/policy.toml` for a chat folder (project-engine-policy,
//! design D7). Nothing in it is followed through a symlink, and nothing blocks.

use std::{fs, path::Path};

use super::{
    bounded_read::{ReadError, read_regular},
    workspace::{WALK_LIMIT, git_root},
};
use crate::core::ai::config::{POLICY_CAP, RepoPolicy, parse_policy};

/// The nearest file that makes `folder` local only, looking in `folder` and
/// each parent up to and including its git root (the folder alone outside a
/// repository). A file that cannot be used counts as one that does.
pub fn find(folder: &Path) -> Option<RepoPolicy> {
    let root = git_root(folder);
    for dir in folder.ancestors().take(WALK_LIMIT) {
        if let Some(policy) = read_in(dir) {
            return Some(policy);
        }
        if root.as_deref().is_none_or(|root| root == dir) {
            break;
        }
    }
    None
}

/// The rule of the file in `dir`, `None` when it has none or says `false`.
fn read_in(dir: &Path) -> Option<RepoPolicy> {
    let lzr = dir.join(".lzr");
    let file = lzr.join("policy.toml");
    let failed = |problem: &str| Some(RepoPolicy::failed(file.clone(), problem));
    match fs::symlink_metadata(&lzr) {
        Ok(meta) if meta.file_type().is_symlink() => return failed("not a regular file"),
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return None,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return failed("cannot be read"),
    }
    match fs::symlink_metadata(&file) {
        Ok(meta) if meta.file_type().is_symlink() => return failed("not a regular file"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        _ => {}
    }
    let bytes = match read_regular(&file, POLICY_CAP) {
        Ok(bytes) => bytes,
        Err(ReadError::Missing) => return None,
        Err(ReadError::NotRegular) => return failed("not a regular file"),
        Err(ReadError::TooLarge) => return failed("larger than 4 KiB"),
        Err(ReadError::Unreadable) => return failed("cannot be read"),
    };
    let parsed = String::from_utf8(bytes)
        .map_err(|_| "not valid TOML".to_owned())
        .and_then(|text| parse_policy(&text));
    match parsed {
        Ok(false) => None,
        Ok(true) => Some(RepoPolicy::local(file.clone())),
        Err(problem) => failed(&problem),
    }
}

#[cfg(test)]
mod tests;
