//! The pure append of one `[[ai.agent_kits]]` entry (agent-profiles P6, "save
//! as"): the old bytes unchanged, then the entry, kept only when the text
//! reads back with the old kits and this one.

use toml::Value;

use super::{AppendRefusal, MAX_BYTES, joined};
use crate::core::{
    ai::{
        config::AgentKit,
        loadout::{Loadout, family, family_names},
        mcp_secrets::{Refusal, line_of},
        tools::registry::FamilySet,
    },
    config::Config,
};

/// `old` with the kit `name` after it, when the text reads back with the old
/// kits unchanged and this one last, and no new config problem. A name already
/// used by an entry of the file, valid or not, is refused. Only names and caps
/// are written: no key the codec keeps unread. The old bytes stay a prefix.
pub fn appended_kit(old: &str, name: &str, loadout: &Loadout) -> Result<String, AppendRefusal> {
    let raw: toml::Table = old.parse().map_err(|e: toml::de::Error| {
        AppendRefusal::NotToml(line_of(old.as_bytes(), e.span().map_or(0, |s| s.start)))
    })?;
    if taken(&raw, name) {
        return Err(AppendRefusal::KitTaken(name.to_owned()));
    }
    let before = Config::parse(old).map_err(|_| AppendRefusal::NotToml(1))?;
    let new = joined(old, &entry(name, loadout));
    if new.len() as u64 > MAX_BYTES {
        return Err(Refusal::TooLarge.into());
    }
    let after = Config::parse(&new).map_err(|_| AppendRefusal::WouldBreak)?;
    let want = AgentKit {
        name: name.to_owned(),
        loadout: written(loadout),
    };
    let (old_kits, kits) = (before.ai.agent_kits(), after.ai.agent_kits());
    let kept = kits.len() == old_kits.len() + 1
        && kits[..old_kits.len()] == *old_kits
        && kits[old_kits.len()] == want
        && before.problems == after.problems;
    if kept {
        Ok(new)
    } else {
        Err(AppendRefusal::KitsDiffer)
    }
}

/// Whether an `ai.agent_kits` entry of `raw` is named `name`, valid or not.
fn taken(raw: &toml::Table, name: &str) -> bool {
    let entries = raw.get("ai").and_then(|ai| ai.get("agent_kits"));
    let mut entries = entries.and_then(Value::as_array).into_iter().flatten();
    entries.any(|entry| entry.get("name").and_then(Value::as_str) == Some(name))
}

/// The text of the entry: its name, then the fields of [`lines`].
fn entry(name: &str, loadout: &Loadout) -> String {
    let quoted = Value::String(name.to_owned()).to_string();
    let mut text = format!("[[ai.agent_kits]]\nname = {quoted}\n");
    for line in lines(loadout) {
        text += &format!("{line}\n");
    }
    text
}

/// The `key = value` lines written for `loadout`: families, connectors and
/// the note flag. `context` is never written: its paths come from the repo's
/// task file, and the trusted file takes only what the user was shown.
fn lines(loadout: &Loadout) -> Vec<String> {
    let list = |names: &[&str]| {
        let quoted: Vec<String> = (names.iter())
            .map(|n| Value::String((*n).to_owned()).to_string())
            .collect();
        format!("[{}]", quoted.join(", "))
    };
    let mut out = Vec::new();
    if let Some(set) = loadout.families {
        out.push(format!("families = {}", list(&family_names(set))));
    }
    if let Some(names) = &loadout.connectors {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        out.push(format!("connectors = {}", list(&names)));
    }
    if loadout.note {
        out.push("note = true".to_owned());
    }
    out
}

/// The fields `appended_kit` writes for `loadout`, as the prompt shows them.
pub fn shown(loadout: &Loadout) -> String {
    let lines = lines(loadout);
    if lines.is_empty() {
        "no limits".to_owned()
    } else {
        lines.join(" \u{b7} ")
    }
}

/// `loadout` as it reads back from what is written: families only as the
/// table names them whole, no context, no unread keys.
pub fn written(loadout: &Loadout) -> Loadout {
    let whole = |set: FamilySet| {
        let named = family_names(set).into_iter().filter_map(family);
        named.fold(FamilySet::EMPTY, FamilySet::union)
    };
    Loadout {
        families: loadout.families.map(whole),
        context: Vec::new(),
        extra: Default::default(),
        ..loadout.clone()
    }
}

#[cfg(test)]
mod tests;
