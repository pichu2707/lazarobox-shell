use super::*;
use crate::core::ai::loadout::{LoadoutRef, Saved, family, parse::decode};

const OLD: &str = "# my settings\nmouse = false # keep\n\n[[ai.mcp.servers]]\nname = \"docs\"\ncommand = \"/usr/bin/docs-mcp\"\n\n[[ai.agent_kits]]\nname = \"first\"\nfamilies = [\"read\"]\n";

fn loadout(value: serde_json::Value) -> Loadout {
    match decode(&value) {
        Saved::Ref(LoadoutRef::Inline(l)) => l,
        other => panic!("{other:?}"),
    }
}

fn read_search() -> Loadout {
    loadout(serde_json::json!({"families": ["read", "search"]}))
}

fn kits(text: &str) -> Vec<AgentKit> {
    Config::parse(text).unwrap().ai.agent_kits().to_vec()
}

// Spec (configuration, Save as keeps the file): every other byte stays, as a
// prefix.
#[test]
fn append_keeps_every_other_byte() {
    let new = appended_kit(OLD, "reviewer", &read_search()).unwrap();
    assert!(new.starts_with(OLD), "{new}");
    assert_eq!(
        &new[OLD.len()..],
        "\n[[ai.agent_kits]]\nname = \"reviewer\"\nfamilies = [\"read\", \"search\"]\n"
    );
    // No newline at the end, and an empty file.
    let bare = "mouse = true";
    let new = appended_kit(bare, "a", &read_search()).unwrap();
    assert!(
        new.starts_with("mouse = true\n\n[[ai.agent_kits]]\n"),
        "{new}"
    );
    let new = appended_kit("", "a", &read_search()).unwrap();
    assert!(new.starts_with("[[ai.agent_kits]]\nname = \"a\""), "{new}");
    // A file with CRLF lines gets CRLF lines.
    let crlf = "mouse = true\r\n";
    let new = appended_kit(crlf, "a", &read_search()).unwrap();
    assert!(new.starts_with(crlf), "{new:?}");
    assert!(
        !new[crlf.len()..].replace("\r\n", "").contains('\n'),
        "{new:?}"
    );
}

// The text is kept only when the kits read back are the old ones and this one.
#[test]
fn reparse_kits_grew_by_one() {
    let before = kits(OLD);
    let wide = loadout(serde_json::json!({
        "families": ["read"], "connectors": ["gsc"], "context": ["docs/a.md"], "note": true
    }));
    for (name, loadout) in [
        ("reviewer", read_search()),
        ("wide", wide),
        ("bare", Loadout::default()),
    ] {
        let new = appended_kit(OLD, name, &loadout).unwrap();
        let after = kits(&new);
        assert_eq!(after.len(), before.len() + 1, "{name}");
        assert_eq!(after[..before.len()], before[..], "{name}");
        assert_eq!(after[before.len()].name, name);
        assert_eq!(after[before.len()].loadout, loadout, "{name}: {new}");
        assert_eq!(Config::parse(&new).unwrap().problems, Vec::<String>::new());
    }
    assert_eq!(before[0].loadout.families, family("read"));
}

// Names only: a key the codec keeps unread is not written.
#[test]
fn only_names_and_caps_are_written() {
    let l = loadout(serde_json::json!({"families": ["read"], "engine": "x", "model": "m"}));
    let new = appended_kit(OLD, "a", &l).unwrap();
    assert!(!new.contains("engine") && !new.contains("model"), "{new}");
    let after = kits(&new);
    assert_eq!(after[1].loadout.families, family("read"));
}

#[test]
fn duplicate_name_refused() {
    assert_eq!(
        appended_kit(OLD, "first", &read_search()),
        Err(AppendRefusal::KitTaken("first".to_owned()))
    );
    // A same-named entry that reads wrong is still declared.
    let broken = "[[ai.agent_kits]]\nname = \"first\"\nfamilies = 3\n";
    assert_eq!(
        appended_kit(broken, "first", &read_search()),
        Err(AppendRefusal::KitTaken("first".to_owned()))
    );
    assert!(appended_kit(OLD, "second", &read_search()).is_ok());
}

#[test]
fn a_name_that_would_not_read_back_is_refused() {
    for name in ["none", "saved", "", "Upper", "a b", "x\"y", &"a".repeat(25)] {
        assert_eq!(
            appended_kit(OLD, name, &read_search()),
            Err(AppendRefusal::KitsDiffer),
            "{name:?}"
        );
    }
}

#[test]
fn a_file_that_cannot_take_the_entry_is_refused() {
    assert!(matches!(
        appended_kit("mouse = [", "a", &read_search()),
        Err(AppendRefusal::NotToml(_))
    ));
    // An inline list cannot be extended with a `[[...]]` header.
    let inline = "[ai]\nagent_kits = []\n";
    assert_eq!(
        appended_kit(inline, "a", &read_search()),
        Err(AppendRefusal::WouldBreak)
    );
    let huge = format!("# {}\n", "x".repeat(MAX_BYTES as usize));
    assert!(matches!(
        appended_kit(&huge, "a", &read_search()),
        Err(AppendRefusal::File(Refusal::TooLarge))
    ));
}

#[test]
fn a_config_problem_the_file_already_had_does_not_refuse() {
    let old = "[ai]\nlocal_only = 3\n";
    let new = appended_kit(old, "a", &read_search()).unwrap();
    assert!(new.starts_with(old));
    assert_eq!(kits(&new).len(), 1);
}

#[test]
fn the_notices_name_a_loadout_and_no_value() {
    assert_eq!(
        AppendRefusal::KitTaken("reviewer".to_owned()).notice(),
        "config.toml already has a loadout named reviewer"
    );
    assert!(AppendRefusal::KitsDiffer.notice().contains("loadouts"));
}
