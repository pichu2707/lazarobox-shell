//! What the coordinator reads when a call is refused: the argument that is
//! wrong and what would be accepted (#441). The shapes are the ones local
//! models really sent.

use std::path::Path;

use serde_json::{Value, json};

use super::steps::Step;
use super::tools::{OrchCall, parse};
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

#[test]
fn a_list_or_number_of_the_wrong_type_is_named() {
    for answers in [json!("2"), json!(-1), json!(1.5), Value::Null] {
        let args = json!({"kind": "simple", "goal": "g", "answers": answers});
        says(
            "spawn_agent",
            args,
            WRONG,
            &["`answers`", "from 1", "leave it out"],
        );
    }
    for args in [
        json!({"step": "track", "specs": "a; b"}),
        json!({"step": "track", "specs": [1]}),
        json!({"step": "track", "specs": ["a"], "tasks": "S1: t"}),
        json!({"step": "track", "specs": null}),
    ] {
        says("handoff", args, WRONG, &["`specs`", "`tasks`", "list"]);
    }
    for secs in [json!(-1), json!(1.5), Value::Null] {
        let args = json!({"ids": [1], "timeout": secs});
        says("wait", args, WRONG, &["`timeout`", "0 or more"]);
    }
}

#[test]
fn a_text_that_is_not_a_string_is_named() {
    for bad in [json!(3), Value::Null] {
        let kind = json!({"kind": bad, "prompt": "p"});
        says("spawn_agent", kind, WRONG, &["`kind`", "simple"]);
        let code = json!({"kind": "code", "prompt": bad});
        says("spawn_agent", code, WRONG, &["`prompt`", "string"]);
        let simple = json!({"kind": "simple", "prompt": bad});
        says("spawn_agent", simple, EXTRA, &["`prompt`", "leave it out"]);
        for key in ["goal", "done_when", "out_of_scope"] {
            let mut args = json!({"kind": "simple"});
            args[key] = bad.clone();
            let name = format!("`{key}`");
            says("spawn_agent", args, WRONG, &[&name, "strings"]);
        }
        for key in ["verdict", "reason", "done", "left", "decisions"] {
            let mut args = json!({"id": 1});
            args[key] = bad.clone();
            let name = format!("`{key}`");
            says("handoff", args, WRONG, &[&name, "strings"]);
        }
        for key in ["spec", "text", "correction"] {
            let mut args = json!({"step": "track", "spec": "S1", "text": "t", "correction": "c"});
            args[key] = bad.clone();
            let name = format!("`{key}`");
            says("handoff", args, WRONG, &[&name, "strings"]);
        }
        let tier = json!({"tier": bad, "reason": "r"});
        says("raise", tier, WRONG, &["`tier`", "strings"]);
        let reason = json!({"tier": "high", "reason": bad});
        says("raise", reason, WRONG, &["`reason`", "strings"]);
        let summary = json!({"summary": bad});
        says("finish", summary, WRONG, &["`summary`", "string"]);
    }
}

#[test]
fn a_bad_extra_field_name_is_named() {
    let args = json!({"kind": "simple", "bad key!": "x"});
    says("spawn_agent", args.clone(), EXTRA, &["32", "letters"]);
    assert!(!told("spawn_agent", &args).unwrap().contains("bad key"));
}

#[test]
fn document_keys_of_both_intents_are_told_apart() {
    let words = ["`specs`", "`correction`", "one set"];
    for args in [
        json!({"step": "track", "specs": ["a"], "text": ""}),
        json!({"step": "track", "tasks": ["S1: t"], "spec": "S1"}),
        json!({"step": "track", "specs": ["a"], "spec": "S1", "text": "t", "correction": "c"}),
    ] {
        says("handoff", args, EXTRA, &words);
    }
    let half = json!({"step": "track", "text": ""});
    says("handoff", half, MISSING, &["`correction`", "`specs`"]);
}

#[test]
fn two_mistakes_at_once_are_named_one_at_a_time() {
    let spawn = json!({"kind": 3, "answers": "2"});
    says("spawn_agent", spawn, WRONG, &["`kind`"]);
    let wait = json!({"ids": [0], "timeout": -1});
    let first = told("wait", &wait).unwrap();
    assert!(
        first.contains("`timeout`") || first.contains("`ids`"),
        "{first}"
    );
    says(
        "handoff",
        json!({"id": "1", "step": "x"}),
        EXTRA,
        &["not both"],
    );
}

// A call written by following the text of the refusal is accepted.
#[test]
fn following_the_text_gets_the_call_accepted() {
    for (name, refused, fixed) in [
        (
            "spawn_agent",
            json!({"kind": "code", "goal": "g"}),
            json!({"kind": "code", "prompt": "g"}),
        ),
        (
            "spawn_agent",
            json!({"kind": "code", "goal": "g"}),
            json!({"kind": "simple", "goal": "g"}),
        ),
        (
            "handoff",
            json!({"id": 1, "step": "implement"}),
            json!({"id": 1}),
        ),
        (
            "handoff",
            json!({"id": 1, "step": "implement"}),
            json!({"step": "implement"}),
        ),
        (
            "wait",
            json!({"ids": [0], "timeout": 120}),
            json!({"ids": [1], "timeout": 120}),
        ),
        (
            "handoff",
            json!({"step": "track", "specs": ["a"], "text": ""}),
            json!({"step": "track", "specs": ["a"]}),
        ),
    ] {
        assert!(told(name, &refused).is_some(), "{name} {refused}");
        assert_eq!(told(name, &fixed), None, "{name} {fixed}");
    }
}

// Leaving out what the text says to leave out gives a brief the run takes.
#[test]
fn leaving_out_what_the_text_names_gets_a_simple_spawn_taken() {
    let fixed = json!({
        "kind": "simple", "goal": "g", "inputs": ["a.rs"],
        "done_when": "d", "out_of_scope": "o",
    });
    for (key, bad) in [
        ("prompt", Value::Null),
        ("prompt", json!(5)),
        ("answers", Value::Null),
    ] {
        let mut refused = fixed.clone();
        refused[key] = bad;
        let text = told("spawn_agent", &refused).unwrap();
        assert!(text.contains("leave it out"), "{text}");
    }
    let Ok(OrchCall::SpawnSimple { brief }) = parse("spawn_agent", &fixed) else {
        panic!("not a simple spawn");
    };
    assert!(brief.validate(Path::new("/project")).is_ok());
}
