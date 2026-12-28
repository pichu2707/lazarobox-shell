use serde_json::Value;

use super::{
    adapters::{ollama_round_body, ollama_round_body_with},
    budget::{Budget, budget},
    engine::{ChatMessage, ChatRequest, Role, Tools},
    model_profiles::{Key, ModelProfile, PROFILES, head, profile_in},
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
        connectors: None,
        drive_grant: None,
        local_only: None,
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
        shell_blocked: false,
        typed: Vec::new(),
        cloud: None,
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

/// What is wrong with `table`, one line per fault.
fn faults(table: &[ModelProfile]) -> Vec<String> {
    let mut found = Vec::new();
    let mut seen: Vec<Key> = Vec::new();
    for row in table {
        let (Key::Exact(key) | Key::Family(key)) = row.key;
        if key.is_empty() || key != key.to_lowercase() {
            found.push(format!("{key:?}: the key must be non-empty lowercase"));
        }
        if matches!(row.key, Key::Family(_)) && key.contains(':') {
            found.push(format!("{key}: a family key has no tag"));
        }
        if seen.contains(&row.key) {
            found.push(format!("{key}: a duplicate key"));
        }
        seen.push(row.key);
        if row.think.is_none() && row.rounds.is_none() && row.addendum.is_none() && row.reminders {
            found.push(format!("{key}: the row sets nothing"));
        }
        if row.rounds == Some(0) {
            found.push(format!("{key}: rounds is zero"));
        }
    }
    found
}

#[test]
fn the_shipped_table_keeps_its_invariants() {
    assert_eq!(faults(PROFILES), Vec::<String>::new());
}

#[test]
fn the_invariant_check_catches_each_fault() {
    let set = |row: ModelProfile| ModelProfile {
        think: Some(true),
        ..row
    };
    assert!(faults(&[set(family("qwen3"))]).is_empty());
    for bad in [
        vec![set(family("Qwen3"))],
        vec![set(family(""))],
        vec![set(family("qwen3:14b"))],
        vec![set(family("qwen3")), set(family("qwen3"))],
        vec![family("qwen3")],
        vec![ModelProfile {
            rounds: Some(0),
            ..family("qwen3")
        }],
    ] {
        assert!(!faults(&bad).is_empty(), "{bad:?}");
    }
    // `reminders: false` alone is a setting.
    let quiet = ModelProfile {
        reminders: false,
        ..family("qwen3")
    };
    assert!(faults(&[quiet]).is_empty());
}

#[test]
fn an_exact_key_without_a_tag_means_latest_on_both_sides() {
    let bare = [exact("qwen3")];
    let tagged = [exact("qwen3:latest")];
    for table in [&bare, &tagged] {
        for hit in [
            "qwen3",
            "qwen3:latest",
            "library/Qwen3",
            "hf.co/o/qwen3:LATEST",
        ] {
            assert_eq!(profile_in(table, hit), Some(&table[0]), "{hit}");
        }
        for miss in ["qwen3:14b", "qwen3-coder", "qwen3-coder:latest"] {
            assert_eq!(profile_in(table, miss), None, "{miss}");
        }
    }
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

// the addendum in the chat head ------------------------------------------------

mod chat_head {
    use super::*;
    use crate::core::ai::chat::{
        ChatState, SendOutcome,
        budget::estimate_tokens,
        state_tests::{chat, ready},
    };
    use std::time::Instant;

    const ADDENDUM: &str = "Call a tool for every step.";

    fn row() -> ModelProfile {
        ModelProfile {
            key: Key::Family("llama3"),
            addendum: Some(ADDENDUM),
            ..ROW
        }
    }

    fn send(table: &[ModelProfile], system: &str) -> (ChatState, ChatRequest) {
        let mut state = chat();
        state.set_window(Some(8192));
        match state.send_in(table, "hi", &ready(), system, Instant::now()) {
            SendOutcome::Sent { request, .. } => (state, *request),
            SendOutcome::Refused => panic!("send refused"),
        }
    }

    fn used(state: &ChatState) -> usize {
        state
            .fill
            .as_ref()
            .expect("a known window gives a fill")
            .fill
            .used
    }

    #[test]
    fn a_row_with_an_addendum_ends_the_system_prompt_and_takes_room() {
        let (bare_state, bare) = send(&[], "be brief");
        let (state, with) = send(&[row()], "be brief");
        assert_eq!(bare.system, "be brief");
        assert_eq!(with.system, format!("be brief\n\n{ADDENDUM}"));
        assert!(used(&state) > used(&bare_state));
        assert_eq!(
            used(&state) - used(&bare_state),
            estimate_tokens(&with.system) - estimate_tokens(&bare.system)
        );
    }

    #[test]
    fn a_model_of_another_family_gets_no_addendum() {
        let other = ModelProfile {
            key: Key::Family("qwen3"),
            ..row()
        };
        let (_, request) = send(&[other], "be brief");
        assert_eq!(request.system, "be brief");
    }

    #[test]
    fn the_shipped_send_uses_the_shipped_table() {
        let mut state = chat();
        let SendOutcome::Sent { request, .. } = state.send("hi", &ready(), "be brief") else {
            panic!("send refused");
        };
        assert_eq!(
            request.system,
            head("be brief", profile_in(PROFILES, "llama3:8b"))
        );
    }
}
