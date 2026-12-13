//! The loadout codec: a value of the task file to a [`Saved`] and back.

use serde_json::{Map, Value};

use super::{
    CONNECTORS_MAX, Loadout, LoadoutRef, PATH_MAX, PATHS_MAX, Saved, family, family_names,
};
use crate::core::ai::sanitize::is_format;
use crate::core::ai::{config::valid_mcp_name, tools::registry::FamilySet};

/// The keys of an inline loadout; any other key is kept as it is.
const KEYS: [&str; 4] = ["families", "connectors", "context", "note"];
/// Unknown keys that are kept and ignored. Any other unknown key is a typo
/// (`family`, `tools`...) and makes the loadout unreadable: narrowing nothing
/// by accident would be a fail-open.
const TOLERATED: [&str; 2] = ["engine", "model"];
/// Names a task may not give a loadout: they stand for "no loadout" and "the
/// task's own" in the picker.
pub(crate) const RESERVED: [&str; 2] = ["none", "saved"];
/// The longest name of a named loadout, in characters.
const NAME_MAX: usize = 32;

/// The loadout in `value`. A value this version cannot read (`null`
/// included) is [`Saved::Unreadable`], never dropped.
pub fn decode(value: &Value) -> Saved {
    let read = match value {
        Value::Null => None,
        Value::String(name) => valid_name(name).then(|| LoadoutRef::Named(name.clone())),
        Value::Object(obj) => inline(obj).map(LoadoutRef::Inline),
        _ => None,
    };
    read.map_or_else(|| Saved::Unreadable(value.clone()), Saved::Ref)
}

/// The value written for `saved`.
pub fn encode(saved: &Saved) -> Value {
    match saved {
        Saved::Ref(LoadoutRef::Named(name)) => name.clone().into(),
        Saved::Ref(LoadoutRef::Inline(loadout)) => encode_loadout(loadout),
        Saved::Unreadable(raw) => raw.clone(),
    }
}

/// The value of an inline loadout: names and caps only, then the tolerated
/// unknown keys. Normalised: families in table order, and only a family whose
/// every member is in the set is named (a set holding just `Pane` encodes
/// narrower, never wider).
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
    let unknown = || obj.iter().filter(|(k, _)| !KEYS.contains(&k.as_str()));
    if unknown().any(|(k, _)| !TOLERATED.contains(&k.as_str())) {
        return None;
    }
    Some(Loadout {
        families: set,
        connectors,
        context,
        note,
        extra: unknown().map(|(k, v)| (k.clone(), v.clone())).collect(),
    })
}

/// An array of at most `max` distinct strings, all accepted by `keep`.
fn strings(value: &Value, max: usize, keep: fn(&str) -> bool) -> Option<Vec<String>> {
    let items = value.as_array().filter(|a| a.len() <= max)?;
    let all = items.iter();
    let list: Option<Vec<String>> = (all)
        .map(|v| v.as_str().filter(|s| keep(s)).map(str::to_owned))
        .collect();
    list.filter(|l| l.iter().enumerate().all(|(i, a)| !l[..i].contains(a)))
}

/// A name of a named loadout: 1 to [`NAME_MAX`] of `[a-z0-9_-]`, starting
/// with a letter or a digit, and not a [`RESERVED`] one.
pub(crate) fn valid_name(name: &str) -> bool {
    let ok = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    (1..=NAME_MAX).contains(&name.chars().count())
        && name.chars().all(ok)
        && !name.starts_with(['-', '_'])
        && !RESERVED.contains(&name)
}

/// A context path: repo-relative, no `..` part, no `~` or `/` first, no
/// control or invisible format character or backslash, at most [`PATH_MAX`] characters.
pub(crate) fn valid_path(path: &str) -> bool {
    !path.is_empty()
        && path.chars().count() <= PATH_MAX
        && !path.starts_with(['/', '~'])
        && !path.contains(|c: char| c.is_control() || is_format(c) || c == '\\')
        && !path.split('/').any(|part| part == "..")
}
