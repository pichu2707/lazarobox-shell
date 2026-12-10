use serde_json::{Value, json};

use super::parse::{decode, encode};
use super::*;

fn inline(value: Value) -> Loadout {
    match decode(&value) {
        Some(Saved::Ref(LoadoutRef::Inline(l))) => l,
        other => panic!("not an inline loadout: {other:?}"),
    }
}

fn unreadable(value: Value) -> bool {
    matches!(decode(&value), Some(Saved::Unreadable(raw)) if raw == value)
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
    assert_eq!(encode(&decode(&value).unwrap()), value);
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
    assert_eq!(decode(&json!("reviewer")), Some(named));
    assert_eq!(decode(&Value::Null), None);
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
