use serde_json::Value;

use super::{
    adapters::{ollama_round_body, ollama_round_body_with},
    budget::{Budget, budget},
    engine::{ChatMessage, ChatRequest, Role, Tools},
    model_profiles::{Key, ModelProfile, PROFILES, head, profile_for, profile_in},
};

const ROW: ModelProfile = ModelProfile {
    key: Key::Family("qwen3"),
    think: None,
    rounds: None,
    addendum: None,
    reminders: true,
};

fn family(name: &'static str) -> ModelProfile {
    ModelProfile {
        key: Key::Family(name),
        ..ROW
    }
}

fn exact(name: &'static str) -> ModelProfile {
    ModelProfile {
        key: Key::Exact(name),
        think: Some(false),
        ..ROW
    }
}

fn request(engine: &str, model: &str) -> ChatRequest {
    ChatRequest {
        drive_grant: None,
        cache: Default::default(),
        families: crate::core::ai::tools::registry::FamilySet::LEGACY,
        engine: engine.into(),
        model: Some(model.into()),
        system: "be brief".into(),
        memory: None,
        tools: Tools::Off,
        messages: vec![ChatMessage {
            role: Role::User,
            content: "hi".into(),
        }],
        ollama: Default::default(),
        github_read: false,
    }
}

fn body(bytes: Vec<u8>) -> Value {
    serde_json::from_slice(&bytes).unwrap()
}

// profile_for -------------------------------------------------------------

#[test]
fn the_family_is_the_name_before_the_colon_by_equality() {
    let table = [family("qwen3")];
    for hit in ["qwen3:14b", "qwen3:14b-nothink", "qwen3", "QWEN3:8b"] {
        assert_eq!(profile_in(&table, hit), Some(&table[0]), "{hit}");
    }
    for miss in ["qwen3-coder:30b", "qwen2.5:7b", "llama3:8b", ""] {
        assert_eq!(profile_in(&table, miss), None, "{miss}");
    }
}

#[test]
fn an_exact_row_wins_over_a_family_row_whatever_the_order() {
    let rows = [family("qwen3"), exact("qwen3:14b-nothink")];
    assert_eq!(profile_in(&rows, "qwen3:14b-nothink"), Some(&rows[1]));
    assert_eq!(profile_in(&rows, "qwen3:14b"), Some(&rows[0]));
    let reversed = [rows[1], rows[0]];
    assert_eq!(
        profile_in(&reversed, "qwen3:14b-nothink"),
        Some(&reversed[0])
    );
}

#[test]
fn a_namespace_is_stripped_before_matching() {
    let table = [family("qwen3"), exact("qwen3:14b-nothink")];
    for name in [
        "library/qwen3:14b",
        "hf.co/Qwen/qwen3:14b",
        "hf.co/org/qwen3:14b-nothink",
    ] {
        assert!(profile_in(&table, name).is_some(), "{name}");
    }
    assert_eq!(
        profile_in(&table, "hf.co/org/qwen3:14b-nothink"),
        Some(&table[1])
    );
}

#[test]
fn the_shipped_table_is_empty_so_no_model_has_a_row() {
    assert!(PROFILES.is_empty());
    assert_eq!(profile_for("qwen3:14b"), None);
}

// think -----------------------------------------------------------------------

#[test]
fn no_row_or_an_unset_think_sends_nothing_and_changes_no_byte() {
    let request = request("ollama", "qwen3:14b");
    let plain = ollama_round_body(&request, &[], false);
    assert!(body(plain.clone()).get("think").is_none());
    assert_eq!(ollama_round_body_with(&request, &[], false, None), plain);
    assert_eq!(
        ollama_round_body_with(&request, &[], false, Some(&ROW)),
        plain
    );
}

#[test]
fn a_set_think_is_a_top_level_boolean_and_nothing_else_differs() {
    let request = request("ollama", "qwen3:14b");
    let plain = body(ollama_round_body(&request, &[], true));
    for value in [false, true] {
        let row = ModelProfile {
            think: Some(value),
            ..ROW
        };
        let mut with = body(ollama_round_body_with(&request, &[], true, Some(&row)));
        assert_eq!(with["think"], Value::Bool(value));
        with.as_object_mut().unwrap().remove("think");
        assert_eq!(with, plain);
    }
}

#[test]
fn think_goes_to_the_ollama_wire_only() {
    let row = ModelProfile {
        think: Some(false),
        ..ROW
    };
    for engine in ["lmstudio", "llamacpp", "vllm"] {
        let request = request(engine, "qwen3:14b");
        let with = ollama_round_body_with(&request, &[], false, Some(&row));
        assert!(body(with).get("think").is_none(), "{engine}");
    }
}

// addendum ----------------------------------------------------------------

#[test]
fn the_addendum_follows_the_pinned_prompt_and_is_counted_in_the_head() {
    let row = ModelProfile {
        addendum: Some("Call a tool for every step."),
        ..ROW
    };
    assert_eq!(head("be brief", None), "be brief");
    assert_eq!(head("be brief", Some(&ROW)), "be brief");
    let with = head("be brief", Some(&row));
    assert_eq!(with, "be brief\n\nCall a tool for every step.");
    assert_eq!(head("", Some(&row)), "Call a tool for every step.");
    let room = |system: &str| match budget("ollama", Some(8192), system, "", 0) {
        Budget::Tokens { room, .. } => room,
        other => panic!("a known window gives tokens: {other:?}"),
    };
    assert!(room(&with) < room("be brief"));
}
