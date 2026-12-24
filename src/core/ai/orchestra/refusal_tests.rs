//! What the coordinator reads when a call is refused: the argument that is
//! wrong and what would be accepted (#441). The shapes are the ones local
//! models really sent.

use serde_json::{Value, json};

use super::steps::Step;
use crate::core::ai::chat::step_check::refused;
use crate::core::ai::config::Task;
use crate::core::ai::tools::mcp::refusal_text;
use crate::core::ai::tools::parse_call_in;
use crate::core::ai::tools::registry::{Family, FamilySet};
use crate::core::ai::tools::servers::Qualified;

/// The text of the refusal of a call, or `None` when it is accepted.
fn told(name: &str, args: &Value) -> Option<&'static str> {
    let set = FamilySet::LEGACY.with(Family::Orchestra);
    let got = parse_call_in(name, args, &Qualified::default(), set);
    got.err().map(refusal_text)
}

fn says(name: &str, args: Value, prefix: &str, words: &[&str]) {
    let text = told(name, &args).unwrap_or_else(|| panic!("accepted: {name} {args}"));
    assert!(text.starts_with(prefix), "{name} {args}: {text}");
    for word in words {
        assert!(text.contains(word), "{name} {args}: {word} not in {text}");
    }
    // The end-of-turn check reads it as a refusal and the tool row, cut at
    // 120 characters, shows all of it.
    assert!(refused(text), "{text}");
    assert!(text.chars().count() <= 120, "{text}");
}

const MISSING: &str = "missing argument: ";
const EXTRA: &str = "unexpected argument: ";
const WRONG: &str = "wrong argument: ";

#[test]
fn a_spawn_refusal_names_kind_and_prompt() {
    let brief = json!({"goal": "g", "inputs": [], "outputs": [], "done_when": "d"});
    let mut code = brief.clone();
    code["kind"] = json!("code");
    says(
        "spawn_agent",
        code.clone(),
        MISSING,
        &["`prompt`", "simple"],
    );
    code["prompt"] = json!("p");
    says(
        "spawn_agent",
        code,
        EXTRA,
        &["`kind`", "`prompt`", "simple"],
    );
    let kinds: Vec<&str> = Task::SET_ALL.iter().map(|t| t.id()).collect();
    for args in [brief, json!({})] {
        says("spawn_agent", args, MISSING, &["`kind`", "simple"]);
    }
    for args in [
        json!({"kind": "orchestrate", "prompt": "p"}),
        json!({"kind": "a-very-long-kind-that-is-not-one", "prompt": "p"}),
    ] {
        let text = told("spawn_agent", &args).unwrap();
        assert!(!text.contains("orchestrate"), "{text}");
        assert!(!text.contains("very-long"), "{text}");
    }
    let bad = json!({"kind": "deploy", "prompt": "p"});
    says("spawn_agent", bad.clone(), WRONG, &["`kind`", "simple"]);
    says("spawn_agent", bad, WRONG, &kinds);
    let empty = json!({"kind": "code", "prompt": ""});
    says("spawn_agent", empty, MISSING, &["`prompt`", "empty"]);
    let list = json!({"kind": "simple", "goal": "g", "inputs": "a.rs"});
    says(
        "spawn_agent",
        list,
        WRONG,
        &["`inputs`", "`outputs`", "list"],
    );
}

#[test]
fn a_wait_collect_or_cancel_refusal_names_the_id() {
    let ids = ["`ids`", "from 1"];
    says("wait", json!({"ids": [0], "timeout": 120}), WRONG, &ids);
    says("wait", json!({"ids": ["a"]}), WRONG, &ids);
    says("wait", json!({"ids": 1}), WRONG, &ids);
    says("wait", json!({}), MISSING, &["`ids`"]);
    says("wait", json!({"ids": []}), MISSING, &["`ids`"]);
    let secs = json!({"ids": [1], "timeout": "1"});
    says("wait", secs, WRONG, &["`timeout`", "seconds"]);
    let extra = json!({"ids": [1], "id": 1});
    says("wait", extra, EXTRA, &["`ids`", "`timeout`"]);
    for name in ["collect", "cancel"] {
        says(name, json!({}), MISSING, &["`id`"]);
        says(name, json!({"id": 0}), WRONG, &["`id`", "from 1"]);
        says(name, json!({"id": "1"}), WRONG, &["`id`", "from 1"]);
        says(name, json!({"id": 1, "x": 2}), EXTRA, &["`id`"]);
    }
}

#[test]
fn a_handoff_refusal_names_the_argument() {
    let both = json!({"id": 1, "step": "implement"});
    says("handoff", both, EXTRA, &["`id`", "`step`", "not both"]);
    says("handoff", json!({}), MISSING, &["`id`", "`step`"]);
    let scoped = json!({"step": "implement", "scope": "implement"});
    says(
        "handoff",
        scoped,
        EXTRA,
        &["`scope`", "authorize", "classify"],
    );
    let worker = json!({"id": 1, "scope": "implement"});
    says("handoff", worker, EXTRA, &["`id`", "verdict", "decisions"]);
    says("handoff", json!({"id": 0}), WRONG, &["`id`", "from 1"]);
    let steps: Vec<&str> = Step::ALL.iter().map(|s| s.label()).collect();
    says("handoff", json!({"step": "plan"}), WRONG, &steps);
    let scope = ["`scope`", "read_only", "implement"];
    says("handoff", json!({"step": "authorize"}), MISSING, &scope);
    let all = json!({"step": "authorize", "scope": "all"});
    says("handoff", all, WRONG, &scope);
    let size = ["`size`", "small", "large"];
    says("handoff", json!({"step": "classify"}), MISSING, &size);
    let huge = json!({"step": "classify", "size": "huge"});
    says("handoff", huge, WRONG, &size);
}

#[test]
fn a_document_refusal_names_its_fields() {
    let track = |mut args: Value| {
        args["step"] = json!("track");
        args
    };
    let none = track(json!({"tasks": []}));
    says("handoff", none, MISSING, &["`specs`"]);
    let half = track(json!({"spec": "S1"}));
    says(
        "handoff",
        half,
        MISSING,
        &["`spec`", "`text`", "`correction`"],
    );
    let fix = track(json!({"spec": "S1", "text": "t", "correction": "c", "specs": []}));
    says("handoff", fix, EXTRA, &["`spec`", "`text`", "`correction`"]);
    let built = track(json!({"specs": ["a"], "scope": "implement"}));
    says("handoff", built, EXTRA, &["`specs`", "`tasks`"]);
}

#[test]
fn a_raise_or_finish_refusal_names_its_arguments() {
    let raise = ["`tier`", "`reason`"];
    says("raise", json!({"tier": "high"}), MISSING, &raise);
    let more = json!({"tier": "high", "reason": "r", "x": 1});
    says("raise", more, EXTRA, &raise);
    says("finish", json!({}), MISSING, &["`summary`"]);
    says(
        "finish",
        json!({"summary": "s", "x": 1}),
        EXTRA,
        &["`summary`"],
    );
}

#[test]
fn accepted_calls_stay_accepted() {
    for (name, args) in [
        ("spawn_agent", json!({"kind": "code", "prompt": "p"})),
        ("spawn_agent", json!({"kind": "simple"})),
        ("spawn_agent", json!({"kind": "simple", "extra": "x"})),
        ("wait", json!({"ids": [1], "timeout": 900})),
        ("handoff", json!({"id": 1, "verdict": "nonsense"})),
        ("handoff", json!({"step": "implement", "decisions": ""})),
    ] {
        assert_eq!(told(name, &args), None, "{name} {args}");
    }
}
