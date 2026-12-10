//! The loadout codec: a value of the task file to a [`Saved`] and back.

use serde_json::{Map, Value};

use super::{
    CONNECTORS_MAX, Loadout, LoadoutRef, PATH_MAX, PATHS_MAX, Saved, family, family_names,
};
use crate::core::ai::{config::valid_mcp_name, tools::registry::FamilySet};

/// The keys of an inline loadout; any other key is kept as it is.
const KEYS: [&str; 4] = ["families", "connectors", "context", "note"];
/// The longest name of a named loadout, in characters.
const NAME_MAX: usize = 32;

/// The loadout in `value`; `None` for `null`. A value this version cannot
/// read is [`Saved::Unreadable`], never dropped.
pub fn decode(value: &Value) -> Option<Saved> {
    let read = match value {
        Value::Null => return None,
        Value::String(name) => valid_name(name).then(|| LoadoutRef::Named(name.clone())),
        Value::Object(obj) => inline(obj).map(LoadoutRef::Inline),
        _ => None,
    };
    Some(read.map_or_else(|| Saved::Unreadable(value.clone()), Saved::Ref))
}

/// The value written for `saved`.
pub fn encode(saved: &Saved) -> Value {
    match saved {
        Saved::Ref(LoadoutRef::Named(name)) => name.clone().into(),
        Saved::Ref(LoadoutRef::Inline(loadout)) => encode_loadout(loadout),
        Saved::Unreadable(raw) => raw.clone(),
    }
}

/// The value of an inline loadout: names and caps only, then the unknown keys.
pub fn encode_loadout(loadout: &Loadout) -> Value {
    let mut obj = loadout.extra.clone();
    if let Some(set) = loadout.families {
        obj.insert("families".into(), family_names(set).into());
    }
    if let Some(names) = &loadout.connectors {
        obj.insert("connectors".into(), names.clone().into());
    }
    if !loadout.context.is_empty() {
        obj.insert("context".into(), loadout.context.clone().into());
    }
    if loadout.note {
        obj.insert("note".into(), true.into());
    }
    Value::Object(obj)
}

fn inline(obj: &Map<String, Value>) -> Option<Loadout> {
    let families = match obj.get("families") {
        None => None,
        Some(v) => Some(strings(v, usize::MAX, |n| family(n).is_some())?),
    };
    let connectors = match obj.get("connectors") {
        None => None,
        Some(v) => Some(strings(v, CONNECTORS_MAX, valid_mcp_name)?),
    };
    let context = match obj.get("context") {
        None => Vec::new(),
        Some(v) => strings(v, PATHS_MAX, valid_path)?,
    };
    let note = match obj.get("note") {
        None => false,
        Some(v) => v.as_bool()?,
    };
    let set = families.map(|names| {
        let parts = names.iter().filter_map(|n| family(n));
        parts.fold(FamilySet::EMPTY, FamilySet::union)
    });
    let extra = obj.iter().filter(|(k, _)| !KEYS.contains(&k.as_str()));
    Some(Loadout {
        families: set,
        connectors,
        context,
        note,
        extra: extra.map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

/// An array of at most `max` strings, all accepted by `keep`.
fn strings(value: &Value, max: usize, keep: fn(&str) -> bool) -> Option<Vec<String>> {
    let items = value.as_array().filter(|a| a.len() <= max)?;
    let all = items.iter();
    all.map(|v| v.as_str().filter(|s| keep(s)).map(str::to_owned))
        .collect()
}

/// A name of a named loadout: 1 to [`NAME_MAX`] of `[a-z0-9_-]`.
fn valid_name(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    (1..=NAME_MAX).contains(&name.chars().count()) && name.chars().all(ok)
}

/// A context path: repo-relative, no `..` part, no `~` or `/` first, no
/// control character or backslash, at most [`PATH_MAX`] characters.
fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.chars().count() <= PATH_MAX
        && !path.starts_with(['/', '~'])
        && !path.contains(|c: char| c.is_control() || c == '\\')
        && !path.split('/').any(|part| part == "..")
}
