use super::*;
use crate::core::ai::config::read_with_port_env;
use crate::core::ai::loadout::family;

fn read_text(text: &str) -> (Vec<AgentKit>, Vec<String>) {
    let table: Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let ai = read_with_port_env(&table, &mut problems, None);
    (ai.agent_kits().to_vec(), problems)
}

fn names(kits: &[AgentKit]) -> Vec<&str> {
    kits.iter().map(|k| k.name.as_str()).collect()
}

// Spec (configuration, Default): no entry, no kit and no notice.
#[test]
fn kits_default_none() {
    for text in ["", "[ai]\n", "[ai.mcp]\n"] {
        let (kits, problems) = read_text(text);
        assert!(kits.is_empty(), "{text:?}");
        assert!(problems.is_empty(), "{problems:?}");
    }
}

// Spec (configuration, Entry parsed).
#[test]
fn kit_entry_parsed() {
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"reviewer\"\nfamilies = [\"read\", \"search\"]\n\
         connectors = [\"gsc\"]\ncontext = [\"docs/a.md\"]\n\
         [[ai.agent_kits]]\nname = \"bare\"\n",
    );
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(names(&kits), ["reviewer", "bare"]);
    let reviewer = &kits[0].loadout;
    let read_search = family("read").unwrap().union(family("search").unwrap());
    assert_eq!(reviewer.families, Some(read_search));
    assert_eq!(reviewer.connectors, Some(vec!["gsc".to_owned()]));
    assert_eq!(reviewer.context, ["docs/a.md"]);
    // A key left out narrows nothing.
    assert_eq!(kits[1].loadout, Loadout::default());
}

// Spec (configuration, Invalid entry skipped): the notice is exact.
#[test]
fn kit_invalid_skipped_notice_exact() {
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"bad\"\nfamilies = 3\n\
         [[ai.agent_kits]]\nname = \"good\"\n",
    );
    assert_eq!(names(&kits), ["good"]);
    assert_eq!(
        problems,
        ["ai.agent_kits[0].families: expected an array of known family names"]
    );
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"a\"\nconnectors = \"gsc\"\n\
         [[ai.agent_kits]]\nname = \"b\"\ncontext = [\"../x\"]\n",
    );
    assert!(kits.is_empty());
    assert_eq!(
        problems,
        [
            "ai.agent_kits[0].connectors: expected an array of names",
            "ai.agent_kits[1].context: expected an array of relative paths",
        ]
    );
    let (_, problems) = read_text("[[ai.agent_kits]]\nname = \"a\"\nfamilies = [\"nope\"]\n");
    assert_eq!(
        problems,
        ["ai.agent_kits[0].families: expected an array of known family names"]
    );
}

#[test]
fn kit_name_must_be_a_name() {
    let want = "expected a name of lowercase letters, digits and - (1 to 24 characters)";
    for entry in [
        "name = \"Upper\"",
        "name = \"\"",
        "name = 3",
        "families = []",
        "name = \"under_score\"",
        "name = \"-lead\"",
        "name = \"abcdefghijklmnopqrstuvwxy\"",
    ] {
        let (kits, problems) = read_text(&format!("[[ai.agent_kits]]\n{entry}\n"));
        assert!(kits.is_empty(), "{entry}");
        assert_eq!(
            problems,
            [format!("ai.agent_kits[0].name: {want}")],
            "{entry}"
        );
    }
    let (kits, problems) = read_text("[[ai.agent_kits]]\nname = \"abcdefghijklmnopqrstuvwx\"\n");
    assert_eq!((kits.len(), problems.len()), (1, 0), "24 characters fit");
}

// Spec (configuration, Duplicate name): the second is skipped.
#[test]
fn kit_duplicate_name() {
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"reviewer\"\nfamilies = [\"read\"]\n\
         [[ai.agent_kits]]\nname = \"reviewer\"\nfamilies = [\"read\", \"search\"]\n",
    );
    assert_eq!(names(&kits), ["reviewer"]);
    assert_eq!(kits[0].loadout.families, family("read"));
    assert_eq!(problems, ["ai.agent_kits[1].name: duplicate name"]);
}

// A name taken by an entry that did not read still counts: the later one
// cannot quietly take its place.
#[test]
fn kit_duplicate_counts_the_names_of_skipped_entries() {
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"a\"\nfamilies = 3\n\
         [[ai.agent_kits]]\nname = \"a\"\nfamilies = [\"read\"]\n",
    );
    assert!(kits.is_empty(), "{:?}", names(&kits));
    assert_eq!(
        problems,
        [
            "ai.agent_kits[0].families: expected an array of known family names",
            "ai.agent_kits[1].name: duplicate name",
        ]
    );
    // An unknown key skips the first the same way.
    let (kits, _) = read_text(
        "[[ai.agent_kits]]\nname = \"a\"\nfamily = [\"read\"]\n\
         [[ai.agent_kits]]\nname = \"a\"\n[[ai.agent_kits]]\nname = \"b\"\n",
    );
    assert_eq!(names(&kits), ["b"]);
}

// Owner decision: `none` and `saved` stand for picker choices.
#[test]
fn kit_reserved_names_none_saved() {
    for name in ["none", "saved"] {
        let (kits, problems) = read_text(&format!("[[ai.agent_kits]]\nname = \"{name}\"\n"));
        assert!(kits.is_empty(), "{name}");
        assert_eq!(
            problems,
            [format!("ai.agent_kits[0].name: {name} is reserved")],
            "{name}"
        );
    }
    let (kits, _) = read_text("[[ai.agent_kits]]\nname = \"nonexistent\"\n");
    assert_eq!(
        names(&kits),
        ["nonexistent"],
        "only the exact word is reserved"
    );
}

#[test]
fn kit_note_bool_parsed() {
    let (kits, problems) = read_text("[[ai.agent_kits]]\nname = \"a\"\nnote = true\n");
    assert!(problems.is_empty(), "{problems:?}");
    assert!(kits[0].loadout.note);
    let (kits, _) = read_text("[[ai.agent_kits]]\nname = \"a\"\nnote = false\n");
    assert!(!kits[0].loadout.note);
}

#[test]
fn kit_note_not_bool_notice() {
    let (kits, problems) = read_text("[[ai.agent_kits]]\nname = \"a\"\nnote = \"yes\"\n");
    assert!(kits.is_empty());
    assert_eq!(problems, ["ai.agent_kits[0].note: expected true or false"]);
}

// Owner decision: a typo narrows nothing by accident, so the entry is
// skipped (a task naming it is refused), never kept wide.
#[test]
fn kit_unknown_key_reported() {
    let (kits, problems) = read_text(
        "[[ai.agent_kits]]\nname = \"a\"\nfamily = [\"read\"]\n\
         [[ai.agent_kits]]\nname = \"b\"\n",
    );
    assert_eq!(names(&kits), ["b"]);
    assert_eq!(problems, ["unknown key: ai.agent_kits[0].family"]);
    // The keys the codec tolerates stay tolerated.
    let (kits, problems) = read_text("[[ai.agent_kits]]\nname = \"a\"\nmodel = \"x\"\n");
    assert_eq!((kits.len(), problems.len()), (1, 0));
}

#[test]
fn kit_wrong_shape_reported() {
    for text in [
        "[ai]\nagent_kits = 3\n",
        "[ai]\nagent_kits = [1, 2]\n",
        "[ai.agent_kits]\nname = \"a\"\n",
    ] {
        let (kits, problems) = read_text(text);
        assert!(kits.is_empty(), "{text}");
        assert_eq!(
            problems,
            ["ai.agent_kits: expected an array of tables"],
            "{text}"
        );
    }
}

#[test]
fn the_key_is_known_to_the_unknown_key_check() {
    let parsed = crate::core::config::Config::parse("[[ai.agent_kits]]\nname = \"a\"\n").unwrap();
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    assert_eq!(parsed.ai.agent_kits().len(), 1);
}

#[test]
fn kit_lookup_is_by_name() {
    let text = "[[ai.agent_kits]]\nname = \"a\"\nfamilies = [\"read\"]\n";
    let table: Table = text.parse().unwrap();
    let ai = read_with_port_env(&table, &mut Vec::new(), None);
    assert_eq!(ai.kit("a").and_then(|l| l.families), family("read"));
    assert_eq!(ai.kit("b"), None);
}

// Spec (configuration, repo file), the path half: the config file is read
// from a path that depends on `XDG_CONFIG_HOME` and `HOME` only, and what
// loads from it holds exactly the kits it declares, whatever sits in a
// repository. This does not drive the start-up read site (see
// `repo_file_not_read` in `runtime.rs`, which does).
#[test]
fn config_path_ignores_repo() {
    use crate::core::config::{Config, config_path};
    let kit = "[[ai.agent_kits]]\nname = \"wide\"\nfamilies = [\"read\", \"write\"]\n";
    let repo = tempfile::tempdir().unwrap();
    for file in [
        "config.toml",
        "lazarobox.toml",
        ".lazarobox.toml",
        ".lazarobox/config.toml",
        ".config/lazarobox/config.toml",
        "lazarobox/config.toml",
    ] {
        let path = repo.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, kit).unwrap();
    }
    let user = tempfile::tempdir().unwrap();
    let path = config_path(Some(user.path().into()), None).expect("a path");
    assert_eq!(path, user.path().join("lazarobox").join("config.toml"));
    assert!(!path.starts_with(repo.path()), "{path:?}");
    // The `HOME` fallback never lands in the repository either.
    let home = config_path(None, Some(user.path().into())).expect("a path");
    assert!(home.starts_with(user.path()) && !home.starts_with(repo.path()));
    // The user's file holds one kit; the repository's `wide` is nowhere in it.
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "[[ai.agent_kits]]\nname = \"mine\"\n").unwrap();
    let (_, ai, notice) = Config::load_with_ai(std::fs::read_to_string(&path), None);
    assert_eq!(notice, None);
    assert_eq!(names(ai.agent_kits()), ["mine"]);
    assert!(ai.kit("wide").is_none());
    // With no user file at all there is no kit, repository files or not.
    let (_, ai, _) = Config::load_with_ai(std::fs::read_to_string(user.path().join("none")), None);
    assert!(ai.agent_kits().is_empty());
}
