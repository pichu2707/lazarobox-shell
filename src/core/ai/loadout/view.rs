//! The short texts that show a loadout: the picker's summary and the tile's
//! chip. Pure, and never holding task text, paths or secrets.

use super::{
    FAMILIES, Item, Loadout, Menu, Out, ServerFact, context::ContextReport, effective, family_names,
};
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
/// the `servers` the next turn starts (the effective ones, not the names the
/// loadout holds), or `+mcp` when it names none and a user server is active;
/// `no loadout` when it holds none. The files given are added by the caller
/// (`ctx N`): only the chat knows what became of them.
pub fn chip(offered: FamilySet, loadout: Option<&Loadout>, servers: usize) -> String {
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
    match (&loadout.connectors, servers) {
        (_, 0) => {}
        (Some(_), n) => parts.push(format!("+{n} mcp")),
        (None, _) => parts.push("+mcp".to_owned()),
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
/// every configured or named connector with the menu, the loadout and the
/// effective set, and why an item is out. The connector rows come from the
/// same [`effective`] result the chat's start uses, so they never disagree.
pub fn table(
    menu: FamilySet,
    local_only: bool,
    loadout: Option<&Loadout>,
    servers: &[ServerFact],
) -> Vec<String> {
    let facts = Menu {
        families: menu,
        local_only,
        servers,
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
    let named = loadout.and_then(|l| l.connectors.as_deref());
    for fact in servers {
        let wanted = named.is_none_or(|names| names.contains(&fact.name));
        if set.connectors.contains(&fact.name) {
            on_rows.push(line(&fact.name, "on", flag(wanted), "on", ""));
            continue;
        }
        let why = set.rows.iter().find_map(|(item, out)| match item {
            Item::Connector(n) if n == &fact.name => Some(*out),
            _ => None,
        });
        // What the config and the folder give, before the loadout.
        let given = fact.enabled && fact.active && (!local_only || fact.local);
        let why = why.map_or("", connector_reason);
        off.push(line(&fact.name, flag(given), flag(wanted), "off", why));
    }
    // A name the loadout holds that no server answers to.
    for (item, out) in &set.rows {
        if let (Item::Connector(name), Out::Missing) = (item, out) {
            off.push(line(name, "-", "on", "off", connector_reason(*out)));
        }
    }
    let mut lines = vec![line("item", "menu", "loadout", "effective", "why")];
    lines.extend(off);
    lines.extend(on_rows);
    lines
}

/// Why a connector is out, as a row says it.
fn connector_reason(out: Out) -> &'static str {
    match out {
        Out::Missing => "not configured",
        other => reason(other),
    }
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

/// The context row of the view: the `files` the loadout names and what became
/// of them when the chat started (`None` while they are being read).
pub fn context_row(files: usize, report: Option<&ContextReport>) -> String {
    let names = format!("{files} file{}", if files == 1 { "" } else { "s" });
    let (on, why) = match report {
        Some(r) => (flag(r.given > 0 && !r.draft && !r.overflow), r.summary()),
        None => ("off", "reading".to_owned()),
    };
    line("context", "-", &names, on, &why)
}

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
