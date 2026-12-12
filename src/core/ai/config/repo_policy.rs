//! The repository file `.lzr/policy.toml` (project-engine-policy, A repository
//! file can only tighten). Pure: the runtime finds and reads the file. It can
//! only add a local-only rule, and anything it cannot understand is one.

use std::path::{Path, PathBuf};

use toml::Table;

use crate::core::ai::sanitize::{clean, drop_format};

/// The most characters of a key from the file that a notice shows.
const KEY_SHOWN: usize = 40;

/// The most bytes read from the file.
pub const POLICY_CAP: u64 = 4096;

/// A repository file that makes its folder local only.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct RepoPolicy {
    path: PathBuf,
    /// Set when the file could not be used: the rule holds until it is fixed.
    problem: Option<String>,
}

impl RepoPolicy {
    /// A valid file with `local_only = true`.
    pub fn local(path: PathBuf) -> Self {
        Self {
            path,
            problem: None,
        }
    }

    /// A file that fails closed, with the `problem` to show.
    pub fn failed(path: PathBuf, problem: impl Into<String>) -> Self {
        Self {
            path,
            problem: Some(problem.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// The system line for a file that fails closed.
    pub fn notice(&self) -> Option<String> {
        let problem = self.problem.as_deref()?;
        // The key in the problem comes from an untrusted file: the whole line
        // is cleaned, and what is left of a control character is a space.
        let line = format!(
            "{}: {problem} (this project is local only until this is fixed)",
            self.path.to_string_lossy()
        );
        let line = drop_format(&clean(&line));
        Some(
            line.chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect(),
        )
    }
}

/// Whether `text` asks for local only (`Ok(true)`), or adds no rule
/// (`Ok(false)`); otherwise the problem, for the notice.
pub fn parse_policy(text: &str) -> Result<bool, String> {
    let table: Table = text.parse().map_err(|_| "not valid TOML".to_owned())?;
    if let Some(key) = table.keys().find(|key| *key != "ai") {
        return Err(format!("unknown key: {}", shown(key)));
    }
    let Some(ai) = table.get("ai") else {
        return Ok(false);
    };
    let ai = ai.as_table().ok_or("unknown key: ai")?;
    if let Some(key) = ai.keys().find(|key| *key != "local_only") {
        return Err(format!("unknown key: ai.{}", shown(key)));
    }
    match ai.get("local_only") {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| "ai.local_only: expected true or false".to_owned()),
    }
}

/// `key` cut to what a notice shows.
fn shown(key: &str) -> String {
    match key.char_indices().nth(KEY_SHOWN) {
        Some((end, _)) => format!("{}...", &key[..end]),
        None => key.to_owned(),
    }
}

#[cfg(test)]
mod tests;
