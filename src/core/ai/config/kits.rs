//! `[[ai.agent_kits]]` (agent-profiles P6): the named loadouts of the user's
//! config, and nothing else defines one.

use toml::{Table, Value};

use super::{note_unknown_keys, valid_mcp_name};
use crate::core::ai::loadout::{
    Loadout, LoadoutRef, Saved,
    parse::{RESERVED, decode, valid_name},
};

/// One named loadout of the user's config.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct AgentKit {
    pub name: String,
    pub loadout: Loadout,
}

const NAME_PROBLEM: &str =
    "expected a name of lowercase letters, digits and - (1 to 24 characters)";

/// Why `name` cannot name a kit, if it cannot.
pub fn name_problem(name: &str) -> Option<String> {
    if RESERVED.contains(&name) {
        return Some(format!("{name} is reserved"));
    }
    let fits = valid_mcp_name(name) && valid_name(name);
    (!fits).then(|| NAME_PROBLEM.to_owned())
}

/// What each key of an entry must hold, for the notice of one that does not.
const FIELDS: [(&str, &str); 4] = [
    ("families", "an array of known family names"),
    ("connectors", "an array of names"),
    ("context", "an array of relative paths"),
    ("note", "true or false"),
];

/// Reads `[[ai.agent_kits]]` out of the `[ai]` table. An entry with a problem
/// is skipped whole and each of its problems is reported; the others are kept.
/// A skipped entry is never kept wide: a task that names it is refused. The
/// keys are read by the codec of the task file, so both agree.
pub(super) fn read(ai: &Table, problems: &mut Vec<String>) -> Vec<AgentKit> {
    let entries = match ai.get("agent_kits") {
        None => return Vec::new(),
        Some(Value::Array(entries)) if entries.iter().all(Value::is_table) => entries,
        Some(_) => {
            problems.push("ai.agent_kits: expected an array of tables".to_owned());
            return Vec::new();
        }
    };
    let mut kits: Vec<AgentKit> = Vec::new();
    // Every name met so far, whether its entry was kept or skipped: a skipped
    // entry still holds its name.
    let mut seen: Vec<&str> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(entry) = entry.as_table() else {
            continue;
        };
        let path = format!("ai.agent_kits[{index}]");
        if let Some(name) = entry.get("name").and_then(Value::as_str) {
            if seen.contains(&name) {
                problems.push(format!("{path}.name: duplicate name"));
                continue;
            }
            seen.push(name);
        }
        if let Some(kit) = read_entry(entry, &path, problems) {
            kits.push(kit);
        }
    }
    kits
}

/// One entry, or `None` after reporting every problem it has.
fn read_entry(entry: &Table, path: &str, problems: &mut Vec<String>) -> Option<AgentKit> {
    let before = problems.len();
    let name = match entry.get("name") {
        Some(Value::String(name)) => name_problem(name).map_or_else(
            || Some(name.clone()),
            |why| {
                problems.push(format!("{path}.name: {why}"));
                None
            },
        ),
        _ => {
            problems.push(format!("{path}.name: {NAME_PROBLEM}"));
            None
        }
    };
    let known: Vec<&str> = FIELDS.iter().map(|(key, _)| *key).chain(["name"]).collect();
    // The keys the codec ignores (`engine`, `model`) are not typos.
    let tolerated = ["engine", "model"];
    let known: Vec<&str> = known.into_iter().chain(tolerated).collect();
    note_unknown_keys(entry, path, &known, problems);
    let mut value = serde_json::to_value(entry).unwrap_or_default();
    if let Some(obj) = value.as_object_mut() {
        obj.remove("name");
    }
    for (key, want) in FIELDS {
        let Some(field) = value.get(key) else {
            continue;
        };
        if decode(&serde_json::json!({ key: field })).is_unreadable() {
            problems.push(format!("{path}.{key}: expected {want}"));
        }
    }
    match decode(&value) {
        Saved::Ref(LoadoutRef::Inline(loadout)) if problems.len() == before => Some(AgentKit {
            name: name?,
            loadout,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
