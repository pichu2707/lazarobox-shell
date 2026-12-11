//! The short texts that show a loadout: the picker's summary and the tile's
//! chip. Pure, and never holding task text, paths or secrets.

use super::{Loadout, family_names};
use crate::core::ai::tools::registry::{Family, FamilySet};

/// What the picker says while a terminal agent is highlighted.
pub const NOT_APPLIED: &str = "loadout not applied to terminal agents";
/// What a terminal agent's tile says.
pub const TILE_NOT_APPLIED: &str = "n/a";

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
/// turn offers (`+pane` when it may drive the other panes), then `+N mcp` for
/// the connectors the loadout names, or `+mcp` when it names none and a user
/// server is active, then `ctx N`; `no loadout` when it holds none.
pub fn chip(offered: FamilySet, loadout: Option<&Loadout>, mcp_active: bool) -> String {
    let Some(loadout) = loadout else {
        return "no loadout".to_owned();
    };
    let writes = [Family::Write, Family::Exec, Family::GitWrite];
    let mode = if writes.iter().any(|f| offered.contains(*f)) {
        "rw"
    } else {
        "ro"
    };
    let pane = if offered.contains(Family::Pane) {
        "+pane"
    } else {
        ""
    };
    let mut parts = vec![format!("{mode}{pane}")];
    match &loadout.connectors {
        Some(names) if !names.is_empty() => parts.push(format!("+{} mcp", names.len())),
        None if mcp_active => parts.push("+mcp".to_owned()),
        _ => {}
    }
    if !loadout.context.is_empty() {
        parts.push(format!("ctx {}", loadout.context.len()));
    }
    parts.join(" ")
}

/// `text` cut to `max` columns, the last one `…` when it was cut. Nothing is
/// shown only when there is no room at all.
pub fn fit(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let kept = text.chars().take(max.saturating_sub(1));
    kept.chain(max.checked_sub(1).map(|_| '\u{2026}')).collect()
}
