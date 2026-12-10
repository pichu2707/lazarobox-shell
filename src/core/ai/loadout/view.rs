//! The short texts that show a loadout: the picker's summary and the tile's
//! chip. Pure, and never holding task text, paths or secrets.

use super::{Loadout, family_names};
use crate::core::ai::tools::registry::{Family, FamilySet};

/// What the picker says while a terminal agent is highlighted.
pub const NOT_APPLIED: &str = "loadout not applied to terminal agents";
/// What a terminal agent's tile says.
pub const TILE_NOT_APPLIED: &str = "loadout not applied";

/// `read, search · 1 connector · 2 files`: the caps of `loadout`.
pub fn summary(loadout: &Loadout) -> String {
    let mut parts = Vec::new();
    if let Some(set) = loadout.families {
        let names = family_names(set);
        parts.push(if names.is_empty() {
            "no tools".to_owned()
        } else {
            names.join(", ")
        });
    }
    let count = |n: usize, noun: &str| format!("{n} {noun}{}", if n == 1 { "" } else { "s" });
    if let Some(names) = &loadout.connectors {
        parts.push(count(names.len(), "connector"));
    }
    if !loadout.context.is_empty() {
        parts.push(count(loadout.context.len(), "file"));
    }
    if parts.is_empty() {
        "no limits".to_owned()
    } else {
        parts.join(" \u{b7} ")
    }
}

/// The chip of a task chat's tile: `ro` or `rw` from the families the next
/// turn offers, then `+N mcp` and `ctx N`; `no loadout` when it holds none.
pub fn chip(offered: FamilySet, loadout: Option<&Loadout>) -> String {
    let Some(loadout) = loadout else {
        return "no loadout".to_owned();
    };
    let writes = [Family::Write, Family::Exec, Family::GitWrite];
    let mut parts = vec![if writes.iter().any(|f| offered.contains(*f)) {
        "rw".to_owned()
    } else {
        "ro".to_owned()
    }];
    let servers = loadout.connectors.as_ref().map_or(0, Vec::len);
    if servers > 0 {
        parts.push(format!("+{servers} mcp"));
    }
    if !loadout.context.is_empty() {
        parts.push(format!("ctx {}", loadout.context.len()));
    }
    parts.join(" ")
}
