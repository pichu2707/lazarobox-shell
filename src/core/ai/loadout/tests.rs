use serde_json::{Value, json};

use super::parse::{decode, encode};
use super::*;
use crate::core::ai::config::McpServer;

fn inline(value: Value) -> Loadout {
    match decode(&value) {
        Saved::Ref(LoadoutRef::Inline(l)) => l,
        other => panic!("not an inline loadout: {other:?}"),
    }
}

fn unreadable(value: Value) -> bool {
    matches!(decode(&value), Saved::Unreadable(raw) if raw == value)
}

fn server(name: &str, enabled: bool, local: bool) -> ServerFact {
    ServerFact {
        name: name.to_owned(),
        enabled,
        active: enabled,
        local,
    }
}

/// The menu holding exactly the named families, by bit `i` of `mask`.
fn menu_of(mask: u16) -> FamilySet {
    let mut set = FamilySet::EMPTY
        .with(Family::Orchestra)
        .with(Family::Clarify);
    for (i, (_, part)) in FAMILIES.iter().enumerate() {
        if mask & (1 << i) != 0 {
            set = set.union(*part);
        }
    }
    set
}

fn none() -> &'static [ServerFact] {
    &[]
}

fn menu(families: FamilySet, local_only: bool) -> Menu<'static> {
    Menu {
        families,
        local_only,
        servers: none(),
    }
}

// Spec (agent-loadouts, loadout model): an absent field narrows nothing.
#[test]
fn absent_field_narrows_nothing() {
    let only_families = inline(json!({"families": ["read"]}));
    assert_eq!(only_families.connectors, None);
    assert!(only_families.context.is_empty() && !only_families.note);
    let servers = [server("gsc", true, false), server("fs", true, true)];
    let m = Menu {
        families: FamilySet::ALL,
        local_only: false,
        servers: &servers,
    };
    let got = effective(&m, Some(&only_families));
    assert_eq!(got.connectors, ["gsc", "fs"]);
    // The reverse: only connectors named, the families are the menu's.
    let only_connectors = inline(json!({"connectors": ["fs"]}));
    let got = effective(&m, Some(&only_connectors));
    assert_eq!(got.families, FamilySet::ALL);
    assert_eq!(got.connectors, ["fs"]);
}

// Design 4: a typo must be visible, not narrow or widen by accident.
#[test]
fn unknown_family_is_unreadable() {
    assert!(unreadable(json!({"families": ["read", "wirte"]})));
    assert!(unreadable(json!({"families": ["orchestra"]})));
    assert!(unreadable(json!({"families": ["clarify"]})));
    assert!(unreadable(json!({"families": "read"})));
    assert!(unreadable(json!(42)));
    assert!(unreadable(json!({"connectors": "gsc"})));
    assert!(unreadable(json!({"note": "yes"})));
    assert!(!unreadable(json!({"families": ["read", "pane"]})));
}

#[test]
fn limits_16_connectors_8_paths() {
    let names = |n: usize| (0..n).map(|i| format!("srv-{i}")).collect::<Vec<_>>();
    assert!(!unreadable(json!({"connectors": names(16)})));
    assert!(unreadable(json!({"connectors": names(17)})));
    let paths = |n: usize| (0..n).map(|i| format!("docs/{i}.md")).collect::<Vec<_>>();
    assert!(!unreadable(json!({"context": paths(8)})));
    assert!(unreadable(json!({"context": paths(9)})));
    let long = "a/".repeat(128);
    assert_eq!(long.chars().count(), 256);
    assert!(!unreadable(json!({"context": [long.clone()]})));
    assert!(unreadable(json!({"context": [format!("{long}a")]})));
    // MCP name rules: lowercase, digits and dashes, at most 24 characters.
    assert!(unreadable(json!({"connectors": ["Bad Name"]})));
    assert!(unreadable(json!({"connectors": ["a".repeat(25)]})));
    assert!(unreadable(json!({"connectors": [""]})));
}

#[test]
fn path_rules_no_dotdot_tilde_abs() {
    for bad in [
        "../secret",
        "a/../../b",
        "/etc/passwd",
        "~/notes.md",
        "",
        "a\0b",
        "a\\b",
    ] {
        assert!(unreadable(json!({"context": [bad]})), "{bad:?}");
    }
    // Invisible format characters can make a path read as another one.
    for bad in ["docs/\u{202e}spec.md", "a\u{200b}/b.md", "x\u{feff}"] {
        assert!(unreadable(json!({"context": [bad]})), "{bad:?}");
    }
    for good in ["docs/spec.md", "a..b/c.md", "./x.md", "src/~tmp"] {
        assert!(!unreadable(json!({"context": [good]})), "{good:?}");
    }
}

// Spec: `engine` and `model` are kept as unknown fields and have no effect.
#[test]
fn engine_model_keys_kept_ignored() {
    let value = json!({"families": ["read"], "engine": "gemini", "model": "x"});
    let l = inline(value.clone());
    assert_eq!(l.extra.get("engine"), Some(&json!("gemini")));
    assert_eq!(l.extra.get("model"), Some(&json!("x")));
    let m = menu(FamilySet::ALL, false);
    let plain = inline(json!({"families": ["read"]}));
    assert_eq!(effective(&m, Some(&l)), effective(&m, Some(&plain)));
    assert_eq!(encode(&decode(&value)), value);
}

// Spec: names only in storage.
#[test]
fn no_secret_or_content_in_encoding() {
    let l = inline(json!({
        "connectors": ["gsc"], "context": ["docs/a.md"], "note": true,
        "families": ["read", "search"]
    }));
    assert_eq!(
        encode(&Saved::Ref(LoadoutRef::Inline(l))),
        json!({"families": ["read", "search"], "connectors": ["gsc"],
               "context": ["docs/a.md"], "note": true})
    );
    // A named loadout is its name and nothing else.
    let named = Saved::Ref(LoadoutRef::Named("reviewer".to_owned()));
    assert_eq!(encode(&named), json!("reviewer"));
    assert_eq!(decode(&json!("reviewer")), named);
}

// Spec: a loadout that names an off family does not turn it on.
#[test]
fn loadout_names_off_family_out_menu() {
    let menu_off = FamilySet::ALL.without(Family::Write);
    let l = inline(json!({"families": ["read", "write"]}));
    let got = effective(&menu(menu_off, false), Some(&l));
    assert!(!got.families.contains(Family::Write));
    assert!(got.families.contains(Family::Read));
    assert!(got.rows.contains(&(Item::Family("write"), Out::Menu)));
    // Menu on: the same loadout keeps it.
    let got = effective(&menu(FamilySet::ALL, false), Some(&l));
    assert!(got.families.contains(Family::Write));
    assert!(!got.rows.iter().any(|(i, _)| *i == Item::Family("write")));
}

// Spec: each excluded item carries exactly one reason.
#[test]
fn each_excluded_item_one_reason() {
    let servers = [
        server("local-fs", true, true),
        server("cloud", true, false),
        server("off", false, true),
        server("other", true, true),
    ];
    let l = inline(json!({
        "families": ["read"],
        "connectors": ["local-fs", "cloud", "off", "ghost"]
    }));
    let m = Menu {
        families: FamilySet::ALL.without(Family::Search),
        local_only: true,
        servers: &servers,
    };
    let got = effective(&m, Some(&l));
    assert_eq!(got.connectors, ["local-fs"]);
    let why = |item: Item| -> Vec<Out> {
        (got.rows.iter())
            .filter(|(i, _)| *i == item)
            .map(|(_, o)| *o)
            .collect()
    };
    assert_eq!(why(Item::Family("search")), [Out::Menu]);
    assert_eq!(why(Item::Family("github")), [Out::LocalOnly]);
    assert_eq!(why(Item::Family("write")), [Out::Loadout]);
    assert_eq!(why(Item::Family("read")), []);
    assert_eq!(why(Item::Connector("cloud".into())), [Out::LocalOnly]);
    assert_eq!(why(Item::Connector("off".into())), [Out::Disabled]);
    assert_eq!(why(Item::Connector("ghost".into())), [Out::Missing]);
    assert_eq!(why(Item::Connector("other".into())), [Out::Loadout]);
    assert_eq!(why(Item::Connector("local-fs".into())), []);
}

// Spec: orchestration and clarification cannot be named and are never capped.
#[test]
fn orchestra_clarify_never_capped() {
    let none_named = inline(json!({"families": []}));
    let got = effective(
        &menu(FamilySet::ALL.with(Family::Clarify), false),
        Some(&none_named),
    );
    assert!(got.families.contains(Family::Orchestra));
    assert!(got.families.contains(Family::Clarify));
    assert!(!got.families.contains(Family::Read));
    assert!(!got.families.contains(Family::Pane));
    // Not offered by the menu, still not offered.
    let off = FamilySet::ALL.without(Family::Orchestra);
    assert!(
        !effective(&menu(off, false), Some(&none_named))
            .families
            .contains(Family::Orchestra)
    );
}

// Spec: never wider than the menu or the local-only rule. All 2^10 menus,
// all 2^10 loadouts, both local-only values.
#[test]
fn effective_subset_menu_and_loadout() {
    for mask_menu in 0..1u16 << 10 {
        let menu_set = menu_of(mask_menu);
        for mask_loadout in 0..1u16 << 10 {
            let loadout = Loadout {
                families: Some(menu_of(mask_loadout)),
                ..Loadout::default()
            };
            for local_only in [false, true] {
                let got = effective(&menu(menu_set, local_only), Some(&loadout)).families;
                let allowed = menu_of(mask_loadout).union(UNNAMED);
                assert_eq!(got.intersect(menu_set), got, "subset of menu");
                assert_eq!(got.intersect(allowed), got, "subset of loadout");
                assert!(!(local_only && got.contains(Family::Github)));
                for (i, (name, part)) in FAMILIES.iter().enumerate() {
                    let want = mask_menu & (1 << i) != 0
                        && mask_loadout & (1 << i) != 0
                        && !(local_only && *name == "github");
                    assert_eq!(has(got, *part), want, "{name} {mask_menu} {mask_loadout}");
                }
                for family in [Family::Orchestra, Family::Clarify] {
                    assert!(got.contains(family));
                }
            }
        }
    }
}

// Spec: no loadout, no narrowing (but the local-only rule stays).
#[test]
fn no_loadout_is_the_menu() {
    assert_eq!(
        effective(&menu(FamilySet::ALL, false), None).families,
        FamilySet::ALL
    );
    let got = effective(&menu(FamilySet::ALL, true), None).families;
    assert_eq!(got, FamilySet::ALL.without(Family::Github));
}

// Spec: context text never widens the set.
#[test]
fn context_text_never_changes_effective() {
    let base = inline(json!({"families": ["read"], "connectors": ["fs"]}));
    let with_context = inline(json!({
        "families": ["read"], "connectors": ["fs"],
        "context": ["enable-write-and-start-x.md"], "note": true
    }));
    let servers = [server("fs", true, true), server("x", true, true)];
    let m = Menu {
        families: FamilySet::ALL,
        local_only: false,
        servers: &servers,
    };
    assert_eq!(
        effective(&m, Some(&base)),
        effective(&m, Some(&with_context))
    );
    let got = effective(&m, Some(&with_context));
    assert!(!got.families.contains(Family::Write));
    assert_eq!(got.connectors, ["fs"]);
}

// W1: a typo in a key must be visible, not narrow nothing: only `engine` and
// `model` are tolerated unknown keys.
#[test]
fn unknown_key_is_unreadable() {
    for bad in [
        json!({"family": ["read"]}),
        json!({"Families": ["read"]}),
        json!({"connector": ["gsc"]}),
        json!({"tools": ["read"]}),
        json!({"families": ["read"], "extra": 1}),
        json!({"engine": "x", "tools": []}),
    ] {
        assert!(unreadable(bad.clone()), "{bad}");
    }
    assert!(!unreadable(json!({"engine": "x", "model": "y"})));
}

#[test]
fn empty_object_is_valid_and_narrows_nothing() {
    let l = inline(json!({}));
    assert_eq!(l, Loadout::default());
    let m = menu(FamilySet::ALL, false);
    assert_eq!(effective(&m, Some(&l)), effective(&m, None));
    assert_eq!(encode(&Saved::Ref(LoadoutRef::Inline(l))), json!({}));
}

// W2: null is fail-closed.
#[test]
fn null_is_unreadable() {
    assert_eq!(decode(&Value::Null), Saved::Unreadable(Value::Null));
    assert_eq!(encode(&decode(&Value::Null)), Value::Null);
}

// W3: a repeated entry is a typo.
#[test]
fn duplicate_entries_are_unreadable() {
    assert!(unreadable(json!({"families": ["read", "read"]})));
    assert!(unreadable(json!({"connectors": ["gsc", "gsc"]})));
    assert!(unreadable(json!({"context": ["a.md", "a.md"]})));
    assert!(!unreadable(
        json!({"families": ["read", "search"], "connectors": ["a", "b"]})
    ));
}

// W4: decode, encode, decode is stable; `pane` stands for both pane families,
// and a set holding only one of them encodes as narrower, never wider.
#[test]
fn decode_encode_decode_is_idempotent() {
    for value in [
        json!({"families": ["search", "pane", "git_write"], "connectors": ["b", "a"],
               "context": ["x/y.md"], "note": true, "engine": "e"}),
        json!({"families": []}),
        json!({}),
        json!("reviewer"),
        json!(null),
        json!({"families": ["nope"]}),
    ] {
        let once = decode(&value);
        let twice = decode(&encode(&once));
        assert_eq!(once, twice, "{value}");
        assert_eq!(encode(&twice), encode(&once), "{value}");
    }
    let pane = inline(json!({"families": ["pane"]}));
    let set = pane.families.unwrap();
    assert!(set.contains(Family::Pane) && set.contains(Family::PaneRead));
    let only_pane = Loadout {
        families: Some(FamilySet::EMPTY.with(Family::Pane)),
        ..Loadout::default()
    };
    let back = inline(encode(&Saved::Ref(LoadoutRef::Inline(only_pane))));
    assert_eq!(back.families, Some(FamilySet::EMPTY));
}

// S1: reserved names.
#[test]
fn reserved_and_odd_names_are_unreadable() {
    for bad in [
        "none",
        "saved",
        "-a",
        "_a",
        "Reviewer",
        "caf\u{e9}",
        "a b",
        "",
    ] {
        assert!(unreadable(json!(bad)), "{bad:?}");
    }
    assert!(unreadable(json!("a".repeat(33))));
    assert!(!unreadable(json!("a".repeat(32))));
    for good in ["reviewer", "a-b_c", "r2"] {
        assert!(!unreadable(json!(good)), "{good}");
    }
    assert!(unreadable(json!({"connectors": ["caf\u{e9}"]})));
    assert!(unreadable(json!({"connectors": ["a".repeat(25)]})));
}

// S2: one reason each; the loadout is checked before the server's own state.
#[test]
fn server_reasons_follow_the_loadout_first() {
    let mut rules = server("rules", true, true);
    rules.active = false;
    let servers = [rules, server("off", false, true), server("on", true, true)];
    let m = Menu {
        families: FamilySet::ALL,
        local_only: false,
        servers: &servers,
    };
    let named = inline(json!({"connectors": ["rules", "off"]}));
    let got = effective(&m, Some(&named));
    assert!(
        got.rows
            .contains(&(Item::Connector("rules".into()), Out::Rules))
    );
    assert!(
        got.rows
            .contains(&(Item::Connector("off".into()), Out::Disabled))
    );
    assert!(
        got.rows
            .contains(&(Item::Connector("on".into()), Out::Loadout))
    );
    // Unnamed: the loadout is the reason, not the server's state.
    let none_named = inline(json!({"connectors": []}));
    let got = effective(&m, Some(&none_named));
    assert!(got.connectors.is_empty());
    for name in ["rules", "off", "on"] {
        let why: Vec<_> = got
            .rows
            .iter()
            .filter(|(i, _)| *i == Item::Connector(name.into()))
            .collect();
        assert_eq!(
            why,
            [&(Item::Connector(name.into()), Out::Loadout)],
            "{name}"
        );
    }
}

// S3: connectors are never wider than the servers' facts or the loadout.
#[test]
fn effective_connectors_subset_property() {
    let mut facts = Vec::new();
    for n in 0..16u8 {
        facts.push(ServerFact {
            name: format!("s{n}"),
            enabled: n & 1 != 0,
            active: n & 2 != 0,
            local: n & 4 != 0,
        });
    }
    for mask in 0..1u32 << 16 {
        let named: Vec<String> = (0..16)
            .filter(|i| mask & (1 << i) != 0)
            .map(|i| format!("s{i}"))
            .collect();
        for local_only in [false, true] {
            for loadout in [
                Some(Loadout {
                    connectors: Some(named.clone()),
                    ..Loadout::default()
                }),
                None,
            ] {
                let m = Menu {
                    families: FamilySet::ALL,
                    local_only,
                    servers: &facts,
                };
                let got = effective(&m, loadout.as_ref());
                for f in &facts {
                    let allowed = f.enabled
                        && f.active
                        && (f.local || !local_only)
                        && loadout
                            .as_ref()
                            .and_then(|l| l.connectors.as_ref())
                            .is_none_or(|n| n.contains(&f.name));
                    assert_eq!(got.connectors.contains(&f.name), allowed, "{f:?} {mask}");
                    let rows = got
                        .rows
                        .iter()
                        .filter(|(i, _)| *i == Item::Connector(f.name.clone()))
                        .count();
                    assert_eq!(rows, usize::from(!allowed), "{f:?}");
                }
            }
        }
    }
    // `Some([])` names nothing.
    let m = Menu {
        families: FamilySet::ALL,
        local_only: false,
        servers: &facts,
    };
    let empty = Loadout {
        connectors: Some(Vec::new()),
        ..Loadout::default()
    };
    assert!(effective(&m, Some(&empty)).connectors.is_empty());
}

// P4: the picker's summary.
#[test]
fn summary_lists_caps_in_the_order_families_connectors_files() {
    use super::view::summary;
    let full = inline(
        json!({"families": ["read", "search"], "connectors": ["gsc"],
        "context": ["a.md", "b.md"]}),
    );
    assert_eq!(
        summary(&full),
        "read, search \u{b7} 1 connector \u{b7} 2 files"
    );
    let some = inline(json!({"connectors": ["a", "b"], "context": ["a.md"]}));
    assert_eq!(summary(&some), "2 connectors \u{b7} 1 file");
    let only_files = inline(json!({"context": ["a.md", "b.md"]}));
    assert_eq!(summary(&only_files), "2 files");
    assert_eq!(summary(&inline(json!({"families": []}))), "no tools");
    assert_eq!(summary(&inline(json!({}))), "no limits");
}

fn chip(offered: FamilySet, loadout: Option<&Loadout>, servers: usize) -> String {
    super::view::chip(offered, loadout, servers).expect("a loadout")
}

// P4: the tile chip comes from what the turn offers, not from the saved caps.
#[test]
fn chip_follows_the_offered_families() {
    let ro = FamilySet::EMPTY.with(Family::Read).with(Family::Search);
    let rw = ro.with(Family::Write);
    let l = inline(json!({"families": ["read", "write"]}));
    assert_eq!(chip(ro, Some(&l), 0), "ro");
    assert_eq!(chip(rw, Some(&l), 0), "rw");
    assert_eq!(chip(ro.with(Family::Exec), Some(&l), 0), "rw");
    assert_eq!(chip(ro.with(Family::GitWrite), Some(&l), 0), "rw");
    assert_eq!(super::view::chip(rw, None, 0), None);
    let combined = inline(json!({"connectors": ["a", "b"], "context": ["x", "y", "z"]}));
    assert_eq!(chip(rw, Some(&combined), 2), "rw +2 mcp");
    assert_eq!(chip(ro, Some(&combined), 2), "ro +2 mcp");
    // No text, path or name of the loadout is in the chip.
    let named = inline(json!({"connectors": ["secret-server"], "context": ["secret/path.md"]}));
    let text = chip(ro, Some(&named), 1);
    assert!(!text.contains("secret"), "{text}");
    // Context is not applied until P5: the chip does not claim it.
    let files = inline(json!({"context": ["a.md", "b.md"]}));
    assert_eq!(chip(ro, Some(&files), 0), "ro");
}

// Review S2: a chat that may drive the other panes is not plain `ro`.
#[test]
fn chip_says_when_the_pane_family_is_offered() {
    let ro = FamilySet::EMPTY.with(Family::Read).with(Family::Search);
    let l = inline(json!({"families": ["read", "pane"]}));
    assert_eq!(chip(ro.with(Family::Pane), Some(&l), 0), "ro+pane");
    assert_eq!(
        chip(ro.with(Family::Pane).with(Family::Write), Some(&l), 0),
        "rw+pane"
    );
    // Reading a pane is not driving it.
    assert_eq!(chip(ro.with(Family::PaneRead), Some(&l), 0), "ro");
}

// Review S2: a loadout that names no connectors leaves the user's active MCP
// servers on: the chip says so. One that names connectors counts them.
#[test]
fn chip_says_mcp_when_a_user_server_is_active_and_none_is_named() {
    let ro = FamilySet::EMPTY.with(Family::Read);
    let none_named = inline(json!({"families": ["read"]}));
    assert_eq!(chip(ro, Some(&none_named), 3), "ro +mcp");
    assert_eq!(chip(ro, Some(&none_named), 0), "ro");
    let named = inline(json!({"connectors": ["a"]}));
    assert_eq!(chip(ro, Some(&named), 1), "ro +1 mcp");
    // An empty list names none: no server starts.
    let empty = inline(json!({"connectors": []}));
    assert_eq!(chip(ro, Some(&empty), 0), "ro");
    assert_eq!(super::view::chip(ro, None, 3), None);
}

// Review S3: a chip that does not fit is cut with `…`, never dropped.
#[test]
fn fit_cuts_with_an_ellipsis_and_never_drops() {
    use super::view::fit;
    assert_eq!(fit("rw +2 mcp", 20), "rw +2 mcp");
    assert_eq!(fit("rw +2 mcp", 9), "rw +2 mcp");
    assert_eq!(fit("rw +2 mcp", 5), "rw +\u{2026}");
    assert_eq!(fit("rw +2 mcp", 1), "\u{2026}");
    assert_eq!(fit("rw +2 mcp", 0), "");
}

// ---- P4b: the effective-set view -------------------------------------------

fn view_lines(loadout: Option<&Loadout>) -> Vec<String> {
    super::view::table(FamilySet::ALL, false, loadout, &[])
}

fn row<'a>(lines: &'a [String], item: &str) -> &'a str {
    lines
        .iter()
        .find(|l| l.split_whitespace().next() == Some(item))
        .unwrap_or_else(|| panic!("no row for {item}: {lines:?}"))
}

#[test]
fn view_columns_item_menu_loadout_effective_why() {
    let loadout = Loadout {
        families: Some(family("read").unwrap().union(family("search").unwrap())),
        ..Loadout::default()
    };
    let lines = view_lines(Some(&loadout));
    let header: Vec<_> = lines[0].split_whitespace().collect();
    assert_eq!(header, ["item", "menu", "loadout", "effective", "why"]);
    let write: Vec<_> = row(&lines, "write").split_whitespace().collect();
    assert_eq!(write, ["write", "on", "off", "off", "loadout"]);
    let read: Vec<_> = row(&lines, "read").split_whitespace().collect();
    assert_eq!(read, ["read", "on", "on", "on"]);
}

#[test]
fn view_without_a_loadout_narrows_nothing_and_menu_off_says_menu() {
    let all = view_lines(None);
    let rest = all.iter().skip(1).filter(|l| !l.starts_with("memory"));
    assert!(rest.into_iter().all(|l| !l.contains("off")), "{all:?}");
    let menu = FamilySet::ALL.without(Family::Write);
    let lines = super::view::table(menu, false, None, &[]);
    let write: Vec<_> = row(&lines, "write").split_whitespace().collect();
    assert_eq!(write, ["write", "off", "on", "off", "menu"]);
    let lines = super::view::table(FamilySet::ALL, true, None, &[]);
    let github: Vec<_> = row(&lines, "github").split_whitespace().collect();
    assert_eq!(github.last(), Some(&"local-only"), "{github:?}");
}

// The rows that are off come first, so a cut never hides what is out.
#[test]
fn view_lists_the_rows_that_are_off_first() {
    let loadout = Loadout {
        families: Some(family("read").unwrap().union(family("search").unwrap())),
        connectors: Some(vec!["gsc".to_owned()]),
        ..Loadout::default()
    };
    let lines = view_lines(Some(&loadout));
    // The effective column of each row after the header, in order.
    let effective: Vec<_> = lines[1..]
        .iter()
        .map(|l| l.split_whitespace().nth(3).unwrap_or_default())
        .collect();
    let first_on = effective.iter().position(|e| *e == "on");
    let last_off = effective.iter().rposition(|e| *e == "off");
    assert!(
        first_on.zip(last_off).is_some_and(|(on, off)| off < on),
        "{effective:?}"
    );
    assert_eq!(lines[0].split_whitespace().next(), Some("item"));
    assert_eq!(lines.len(), 12, "nothing is lost: {lines:?}");
}

#[test]
fn a_cut_view_ends_with_how_many_rows_are_not_shown() {
    use super::view::rows;
    let lines: Vec<String> = (0..11).map(|n| format!("row {n}")).collect();
    assert_eq!(rows(&lines, 11), lines, "it fits: nothing is cut");
    assert_eq!(rows(&lines, 20), lines);
    let cut = rows(&lines, 7);
    assert_eq!(cut.len(), 7);
    assert_eq!(cut[..6], lines[..6]);
    assert_eq!(cut[6], "\u{2026} 5 more");
    assert_eq!(
        rows(&lines, 2),
        [lines[0].clone(), "\u{2026} 10 more".to_owned()]
    );
    assert_eq!(rows(&lines, 1), ["\u{2026} 11 more".to_owned()]);
    assert!(rows(&lines, 0).is_empty());
}

// ---- P3: the servers a loadout narrows ----------------------------------------

fn entry(name: &str, enabled: bool, project: Option<&str>, local: bool) -> McpServer {
    McpServer {
        name: name.to_owned(),
        command: "x".to_owned(),
        args: Vec::new(),
        env: Vec::new(),
        project: project.map(std::path::PathBuf::from),
        enabled,
        approval: crate::core::ai::config::McpApproval::Ask,
        local,
    }
}

#[test]
fn server_facts_say_enabled_active_and_local_per_name() {
    let list = [
        entry("a", true, None, true),
        entry("d", false, None, false),
        entry("a", true, Some("/p"), false),
    ];
    let active: Vec<&McpServer> = vec![&list[0]];
    let facts = server_facts(&list, &active);
    assert_eq!(
        facts,
        [
            ServerFact {
                name: "a".into(),
                enabled: true,
                active: true,
                local: true
            },
            ServerFact {
                name: "d".into(),
                enabled: false,
                active: false,
                local: false
            },
        ]
    );
}

#[test]
fn a_global_server_removed_by_a_project_entry_is_enabled_but_not_active() {
    let list = [
        entry("g", true, None, false),
        entry("g", false, Some("/p"), false),
    ];
    let facts = server_facts(&list, &[]);
    assert_eq!(facts.len(), 1);
    assert!(facts[0].enabled && !facts[0].active, "{facts:?}");
    let effective = effective(
        &Menu {
            families: FamilySet::ALL,
            local_only: false,
            servers: &facts,
        },
        Some(&inline(json!({"connectors": ["g"]}))),
    );
    let rows: Vec<_> = (effective.rows.iter())
        .filter(|(item, _)| matches!(item, Item::Connector(_)))
        .collect();
    assert_eq!(rows, [&(Item::Connector("g".into()), Out::Rules)]);
}

// P3 task 3.2a: the chip counts the servers the next turn starts.
#[test]
fn the_chip_counts_the_effective_servers_not_the_names() {
    let ro = FamilySet::EMPTY.with(Family::Read);
    let named = inline(json!({"connectors": ["a", "b", "ghost"]}));
    assert_eq!(chip(ro, Some(&named), 2), "ro +2 mcp");
    assert_eq!(chip(ro, Some(&named), 1), "ro +1 mcp");
    assert_eq!(chip(ro, Some(&named), 0), "ro", "none of them can start");
    let open = inline(json!({"families": ["read"]}));
    assert_eq!(chip(ro, Some(&open), 4), "ro +mcp");
    assert_eq!(chip(ro, Some(&open), 0), "ro");
}

fn fact(name: &str, enabled: bool, active: bool, local: bool) -> ServerFact {
    ServerFact {
        name: name.to_owned(),
        enabled,
        active,
        local,
    }
}

// P3 task 3.3: the view rows read the same result as the start.
#[test]
fn view_connector_rows_follow_the_servers_and_say_why() {
    let servers = [
        fact("a", true, true, false),
        fact("b", false, false, false),
        fact("c", true, true, false),
    ];
    let loadout = inline(json!({"connectors": ["a", "b", "ghost"]}));
    let lines = super::view::table(FamilySet::ALL, false, Some(&loadout), &servers);
    let cells = |item: &str| {
        row(&lines, item)
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(cells("a"), ["a", "on", "on", "on"]);
    assert_eq!(cells("b"), ["b", "off", "on", "off", "disabled"]);
    assert_eq!(cells("c"), ["c", "on", "off", "off", "loadout"]);
    assert_eq!(
        cells("ghost"),
        ["ghost", "-", "on", "off", "not", "configured"]
    );
    // Rows that are off come first.
    let on = lines.iter().position(|l| l.starts_with("a ")).unwrap();
    assert!(lines.iter().position(|l| l.starts_with("ghost")).unwrap() < on);
    // No loadout: every enabled server is on, and local-only says why not.
    let lines = super::view::table(FamilySet::ALL, true, None, &servers);
    let cells = |item: &str| {
        row(&lines, item)
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(cells("a"), ["a", "off", "on", "off", "local-only"]);
}

// ---- P5: the context row ----------------------------------------------------

fn said(row: String) -> String {
    row.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn the_context_row_says_reading_until_the_answer_and_then_what_was_given() {
    use super::context::{ContextReport, Left};
    use super::view::context_row;
    assert_eq!(said(context_row(3, None)), "context - 3 files off reading");
    let report = ContextReport {
        given: 2,
        cut: 1,
        left: vec![(3, Left::Outside)],
        draft: false,
        overflow: false,
    };
    assert_eq!(
        said(context_row(3, Some(&report))),
        "context - 3 files on 2 files given (1 cut), 1 not given: #3 outside the worktree or hidden"
    );
    let none = ContextReport {
        left: vec![(1, Left::Missing)],
        ..ContextReport::default()
    };
    assert_eq!(
        said(context_row(1, Some(&none))),
        "context - 1 file off 0 files given, 1 not given: #1 missing"
    );
}

#[test]
fn the_table_no_longer_claims_the_context_is_not_applied() {
    let loadout = Loadout {
        context: vec!["a.md".to_owned()],
        ..Loadout::default()
    };
    let lines = view_lines(Some(&loadout));
    assert!(lines.iter().all(|l| !l.starts_with("context")), "{lines:?}");
    assert!(
        lines.iter().all(|l| !l.contains("not applied yet\n")),
        "{lines:?}"
    );
}
