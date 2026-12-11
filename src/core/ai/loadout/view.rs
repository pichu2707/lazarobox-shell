//! The short texts that show a loadout: the picker's summary and the tile's
//! chip. Pure, and never holding task text, paths or secrets.

use super::{FAMILIES, Item, Loadout, Menu, Out, effective, family_names};
use crate::core::ai::tools::registry::{Family, FamilySet};

/// What the picker says while a terminal agent is highlighted.
pub const NOT_APPLIED: &str = "loadout not applied to terminal agents";
/// What a terminal agent's tile says.
pub const TILE_NOT_APPLIED: &str = "n/a";

/// `read, search · 1 connector`: the caps of `loadout`.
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
    if parts.is_empty() {
        "no limits".to_owned()
    } else {
        parts.join(" \u{b7} ")
    }
}

/// The chip of a task chat's tile: `ro` or `rw` from the families the next
/// turn offers (`+pane` when it may drive the other panes), then `+N mcp` for
/// the connectors the loadout names, or `+mcp` when it names none and a user
/// server is active; `no loadout` when it holds none. Context files are not
/// applied until P5, so neither the chip nor the summary names them.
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

/// The lines of the effective-set view: a header, then every tool family and
/// every named connector with the menu, the loadout and the effective set, and
/// why an item is out. A connector is only named here: the servers are checked
/// again when a chat starts.
pub fn table(menu: FamilySet, local_only: bool, loadout: Option<&Loadout>) -> Vec<String> {
    let facts = Menu {
        families: menu,
        local_only,
        servers: &[],
    };
    let set = effective(&facts, loadout);
    let cap = loadout.and_then(|l| l.families);
    // The rows that are out come first: a cut view never hides what is off.
    let (mut off, mut on_rows) = (Vec::new(), Vec::new());
    for (name, part) in FAMILIES.iter().copied() {
        let on = |set: FamilySet| set.intersect(part) != FamilySet::EMPTY;
        let why = set.rows.iter().find_map(|(item, out)| match item {
            Item::Family(n) if n == &name => Some(reason(*out)),
            _ => None,
        });
        let effective = on(set.families);
        let row = line(
            name,
            flag(on(menu)),
            flag(cap.is_none_or(on)),
            flag(effective),
            why.unwrap_or_default(),
        );
        if effective { &mut on_rows } else { &mut off }.push(row);
    }
    let named = loadout.and_then(|l| l.connectors.as_deref()).unwrap_or(&[]);
    for name in named {
        off.push(line(name, "-", "on", "off", CHECKED_AT_START));
    }
    // Context files are read in P5: until then the row only says so.
    if let Some(files) = loadout.map(|l| l.context.len()).filter(|n| *n > 0) {
        let files = format!("{files} file{}", if files == 1 { "" } else { "s" });
        off.push(line("context", "-", &files, "off", CONTEXT_NOT_APPLIED));
    }
    let mut lines = vec![line("item", "menu", "loadout", "effective", "why")];
    lines.extend(off);
    lines.extend(on_rows);
    lines
}

/// `lines` as `height` rows show them: all of them when they fit, else the
/// first ones and a last line that says how many are not shown.
pub fn rows(lines: &[String], height: usize) -> Vec<String> {
    if lines.len() <= height {
        return lines.to_vec();
    }
    let Some(kept) = height.checked_sub(1) else {
        return Vec::new();
    };
    let mut out = lines[..kept].to_vec();
    out.push(format!("\u{2026} {} more", lines.len() - kept));
    out
}

/// What the context row says until the files are applied (P5).
pub const CONTEXT_NOT_APPLIED: &str = "not applied yet";

/// What a connector row says: the servers are read again when a chat starts.
pub const CHECKED_AT_START: &str = "not applied yet; checked again at start";

fn flag(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

fn reason(out: Out) -> &'static str {
    match out {
        Out::Menu => "menu",
        Out::Loadout => "loadout",
        Out::LocalOnly => "local-only",
        Out::Rules => "rules",
        Out::Missing => "missing",
        Out::Disabled => "disabled",
    }
}

fn line(item: &str, menu: &str, loadout: &str, effective: &str, why: &str) -> String {
    format!("{item:<12} {menu:<5} {loadout:<8} {effective:<10} {why}")
        .trim_end()
        .to_owned()
}
