//! A task's loadout: names and caps that narrow what its chat agent may use.
//! It never widens anything. Pure: no IO. One rule, [`effective`], and one
//! codec ([`parse`]) that the task file (JSON) and, later, the config (TOML)
//! share.

use serde_json::{Map, Value};

use super::{
    config::McpServer,
    tools::registry::{Family, FamilySet},
};

pub mod context;
pub mod parse;
#[cfg(test)]
mod tests;
pub mod view;

/// The most connector names a loadout may hold.
pub const CONNECTORS_MAX: usize = 16;
/// The most context paths a loadout may hold.
pub const PATHS_MAX: usize = 8;
/// The longest context path, in characters.
pub const PATH_MAX: usize = 256;

/// The family names a loadout may use. `Orchestra` and `Clarify` have no name:
/// a loadout never caps them.
const FAMILIES: [(&str, FamilySet); 11] = [
    ("read", FamilySet::EMPTY.with(Family::Read)),
    ("search", FamilySet::EMPTY.with(Family::Search)),
    ("write", FamilySet::EMPTY.with(Family::Write)),
    ("exec", FamilySet::EMPTY.with(Family::Exec)),
    ("git", FamilySet::EMPTY.with(Family::Git)),
    ("git_write", FamilySet::EMPTY.with(Family::GitWrite)),
    ("github", FamilySet::EMPTY.with(Family::Github)),
    ("issue_draft", FamilySet::EMPTY.with(Family::IssueDraft)),
    ("memory", FamilySet::EMPTY.with(Family::Memory)),
    ("board", FamilySet::EMPTY.with(Family::Board)),
    (
        "pane",
        FamilySet::EMPTY.with(Family::Pane).with(Family::PaneRead),
    ),
];
/// The families no loadout can take away.
const UNNAMED: FamilySet = FamilySet::EMPTY
    .with(Family::Orchestra)
    .with(Family::Clarify);

/// The families a name stands for.
pub fn family(name: &str) -> Option<FamilySet> {
    FAMILIES.iter().find(|(n, _)| *n == name).map(|(_, s)| *s)
}

/// The names of the families whose every member is in `set`, in table order.
pub fn family_names(set: FamilySet) -> Vec<&'static str> {
    let named = FAMILIES.iter().filter(|(_, s)| set.intersect(*s) == *s);
    named.map(|(name, _)| *name).collect()
}

/// Whether `set` holds any family of `part`.
fn has(set: FamilySet, part: FamilySet) -> bool {
    set.intersect(part) != FamilySet::EMPTY
}

/// Caps on one task's chat agent. A field left out narrows nothing.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Loadout {
    pub families: Option<FamilySet>,
    pub connectors: Option<Vec<String>>,
    /// Repo-relative files for the context block (P5).
    pub context: Vec<String>,
    /// Whether the task note goes in the context block (P5).
    pub note: bool,
    /// Keys this version does not know (`engine`, `model`...): kept, ignored.
    pub extra: Map<String, Value>,
}

/// What a task names: a loadout of the user config, or caps written inline.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum LoadoutRef {
    Named(String),
    Inline(Loadout),
}

/// What a record holds: a readable loadout, or the raw value of one this
/// version cannot read. The raw value is written back unchanged and refuses
/// the launch; the task never hides.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Saved {
    Ref(LoadoutRef),
    Unreadable(Value),
}

impl Saved {
    pub fn is_unreadable(&self) -> bool {
        matches!(self, Saved::Unreadable(_))
    }
}

/// What the user's setup gives one connector.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ServerFact {
    pub name: String,
    pub enabled: bool,
    /// Its own rules let it start in this folder.
    pub active: bool,
    /// It runs on this machine only.
    pub local: bool,
}

/// The facts of every server name of `list`, once each, in list order:
/// `enabled` when any entry of the name is, `active` when `active` (the
/// entries that apply to the chat's folder) holds it, and `local` from the
/// active entry. A name only a project entry turns off is enabled but not
/// active: its own rules refuse it here.
pub fn server_facts(list: &[McpServer], active: &[&McpServer]) -> Vec<ServerFact> {
    let mut facts: Vec<ServerFact> = Vec::new();
    for server in list {
        if facts.iter().any(|f| f.name == server.name) {
            continue;
        }
        let live = active.iter().find(|s| s.name == server.name);
        facts.push(ServerFact {
            name: server.name.clone(),
            enabled: list.iter().any(|s| s.name == server.name && s.enabled),
            active: live.is_some(),
            local: live.map_or(server.local, |s| s.local),
        });
    }
    facts
}

/// What the menu and the config give a turn, before any loadout.
#[derive(Clone, Copy, Debug)]
pub struct Menu<'a> {
    pub families: FamilySet,
    pub local_only: bool,
    pub servers: &'a [ServerFact],
}

/// An item of the effective set: a tool family or a connector.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Item {
    Family(&'static str),
    Connector(String),
}

/// Why an item is out. One per item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Out {
    Menu,
    Loadout,
    LocalOnly,
    /// The connector's own rules or the jail refuse it here.
    Rules,
    Missing,
    Disabled,
}

/// What a turn may use, and why each other item is out.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct EffectiveSet {
    pub families: FamilySet,
    pub connectors: Vec<String>,
    pub rows: Vec<(Item, Out)>,
}

/// The effective set: menu ∩ loadout ∩ local-only rules. Narrow-only: nothing
/// the menu or the local-only rules refuse comes back, and `context` and `note`
/// have no part in it.
pub fn effective(menu: &Menu, loadout: Option<&Loadout>) -> EffectiveSet {
    let (families, mut rows) = family_rows(menu, loadout.and_then(|l| l.families));
    let named = loadout.and_then(|l| l.connectors.as_deref());
    let mut connectors = Vec::new();
    for server in menu.servers {
        let why = server_out(menu, server, named);
        match why {
            None => connectors.push(server.name.clone()),
            Some(out) => rows.push((Item::Connector(server.name.clone()), out)),
        }
    }
    let wanted = named.unwrap_or_default().iter();
    for name in wanted.filter(|n| !menu.servers.iter().any(|s| s.name == **n)) {
        rows.push((Item::Connector(name.clone()), Out::Missing));
    }
    EffectiveSet {
        families,
        connectors,
        rows,
    }
}

/// The families left and the reason for each named one that is out.
fn family_rows(menu: &Menu, cap: Option<FamilySet>) -> (FamilySet, Vec<(Item, Out)>) {
    let mut families = menu.families;
    if let Some(cap) = cap {
        families = families.intersect(cap.union(UNNAMED));
    }
    if menu.local_only {
        families = families.without(Family::Github);
    }
    let mut rows = Vec::new();
    for (name, part) in FAMILIES {
        let why = if !has(menu.families, part) {
            Some(Out::Menu)
        } else if menu.local_only && name == "github" {
            Some(Out::LocalOnly)
        } else {
            cap.filter(|c| !has(*c, part)).map(|_| Out::Loadout)
        };
        rows.extend(why.map(|out| (Item::Family(name), out)));
    }
    (families, rows)
}

/// Why `server` is out of the effective set, if it is.
fn server_out(menu: &Menu, server: &ServerFact, named: Option<&[String]>) -> Option<Out> {
    if named.is_some_and(|names| !names.contains(&server.name)) {
        Some(Out::Loadout)
    } else if !server.enabled {
        Some(Out::Disabled)
    } else if !server.active {
        Some(Out::Rules)
    } else if menu.local_only && !server.local {
        Some(Out::LocalOnly)
    } else {
        None
    }
}
