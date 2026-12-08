//! Spec (project-memory-store, model saves): the arguments of `memory_note`
//! are checked here; a text over its limits is refused, never cut, and no
//! refusal or transcript line carries the note text.

use serde_json::{Value, json};

use super::*;
use crate::core::ai::tools::registry::FamilySet;
use crate::core::ai::tools::{Call, mcp::refusal_text, parse_call_in, registry::Family};

fn set() -> FamilySet {
    FamilySet::LEGACY.with(Family::Memory)
}

fn parse(args: Value) -> Result<Call, ToolError> {
    parse_call_in("memory_note", &args, &Default::default(), set())
}

fn ok(text: &str) -> Value {
    json!({"kind": "bugfix", "area": "backend", "text": text})
}

#[test]
fn a_valid_note_parses_into_its_call() {
    let args = json!({
        "kind": "decision",
        "area": "backend",
        "text": "We keep the queue in memory.",
        "refs": ["src/queue.rs", "docs/queue.md"],
    });
    let call = parse(args).unwrap();
    assert_eq!(
        call,
        Call::MemoryNote(MemoryNote {
            kind: MemKind::Decision,
            area: "backend".into(),
            text: "We keep the queue in memory.".into(),
            refs: vec!["src/queue.rs".into(), "docs/queue.md".into()],
        })
    );
    assert_eq!(call.name(), "memory_note");
    assert_eq!(call.family(), Some(Family::Memory));
}

#[test]
fn area_and_refs_are_optional() {
    let call = parse(json!({"kind": "pattern", "text": "Use the port."})).unwrap();
    let Call::MemoryNote(note) = call else {
        panic!("not a memory note")
    };
    assert_eq!((note.area.as_str(), note.refs.len()), ("", 0));
}

// The visible row of the call shows the kind and the area, never the text:
// the row is persisted and the text is not screened yet.
#[test]
fn the_visible_row_shows_kind_and_area_but_never_the_text() {
    let secret = "token=sk-live-1234567890abcdef";
    let call = parse(ok(secret)).unwrap();
    assert_eq!(call.argument(), "bugfix · backend");
    assert!(!format!("{call:?}").contains("sk-live"));
    let bare = parse(json!({"kind": "config", "text": secret})).unwrap();
    assert_eq!(bare.argument(), "config");
}

#[test]
fn a_missing_kind_has_its_own_fixed_refusal() {
    assert_eq!(
        parse(json!({"text": "A note."})),
        Err(ToolError::NoteKindMissing)
    );
    assert_eq!(
        refusal_text(ToolError::NoteKindMissing),
        "note not saved: missing kind"
    );
    assert_eq!(
        parse(json!({"kind": "decision"})),
        Err(ToolError::MissingArgument)
    );
}

#[test]
fn an_unknown_kind_is_refused_without_echoing_it() {
    for kind in ["learning", "", "Decision", " bugfix"] {
        let args = json!({"kind": kind, "text": "A note."});
        assert_eq!(parse(args), Err(ToolError::NoteKind), "{kind:?}");
    }
    assert!(!refusal_text(ToolError::NoteKind).contains("learning"));
}

#[test]
fn an_empty_text_is_refused() {
    for text in ["", "  \n\t "] {
        assert_eq!(parse(ok(text)), Err(ToolError::NoteEmpty), "{text:?}");
    }
}

// Counts characters, not bytes; 600 passes and 601 is refused, not cut.
#[test]
fn a_text_over_600_characters_is_refused_and_the_limit_itself_passes() {
    let at = "é".repeat(600);
    assert!(at.len() > 600);
    assert!(parse(ok(&at)).is_ok());
    assert_eq!(parse(ok(&"é".repeat(601))), Err(ToolError::NoteTooLong));
    assert_eq!(parse(ok(&"x".repeat(9_000))), Err(ToolError::NoteTooLong));
}

#[test]
fn a_text_over_six_lines_is_refused_and_six_pass() {
    assert!(parse(ok(&["a"; 6].join("\n"))).is_ok());
    assert_eq!(parse(ok(&["a"; 7].join("\n"))), Err(ToolError::NoteLines));
}

#[test]
fn at_most_five_refs() {
    let refs = |n: usize| (0..n).map(|i| format!("src/f{i}.rs")).collect::<Vec<_>>();
    let with = |n| json!({"kind": "bugfix", "text": "A note.", "refs": refs(n)});
    assert!(parse(with(5)).is_ok());
    assert_eq!(parse(with(6)), Err(ToolError::NoteRefs));
}

#[test]
fn refs_must_be_repo_relative() {
    for bad in [
        "/etc/passwd",
        "\\windows\\system32",
        "C:\\x",
        "../secret",
        "src/../../x",
        "src\\..\\x",
        "~/x",
        "",
        "a\nb",
    ] {
        let args = json!({"kind": "bugfix", "text": "A note.", "refs": [bad]});
        assert_eq!(parse(args), Err(ToolError::NoteRefs), "{bad:?}");
    }
    for bad in [" /etc/passwd", "\t~/x", " ../x", "src/a.rs ", "a b "] {
        let args = json!({"kind": "bugfix", "text": "A note.", "refs": [bad]});
        assert_eq!(parse(args), Err(ToolError::NoteRefs), "{bad:?}");
    }
    let fine = json!({"kind": "bugfix", "text": "A note.", "refs": ["./src/a.rs", "a..b/c"]});
    assert!(parse(fine).is_ok());
}

#[test]
fn the_family_gates_the_tool() {
    let args = ok("A note.");
    let off = parse_call_in("memory_note", &args, &Default::default(), FamilySet::ALL);
    assert_eq!(off, Err(ToolError::UnknownTool));
}

#[test]
fn a_valid_area_passes() {
    for area in ["src/app", ".", "backend", ""] {
        let args = json!({"kind": "bugfix", "area": area, "text": "A note."});
        assert!(parse(args).is_ok(), "{area:?}");
    }
    let at = json!({"kind": "bugfix", "area": "é".repeat(80), "text": "A note."});
    assert!(parse(at).is_ok());
}

#[test]
fn a_bad_area_is_refused_with_a_fixed_text_that_never_echoes_it() {
    let long = "a".repeat(81);
    let long_chars = "é".repeat(81);
    for bad in [
        long.as_str(),
        long_chars.as_str(),
        "src\napp",
        "src\rapp",
        "src\tapp",
        "src\u{1b}[31mapp",
        "/etc",
        "..",
        "../x",
        "~",
        "~/x",
        " src/app",
        "src/app ",
        "\\x",
    ] {
        let args = json!({"kind": "bugfix", "area": bad, "text": "A note."});
        assert_eq!(parse(args), Err(ToolError::NoteArea), "{bad:?}");
    }
    assert_eq!(
        refusal_text(ToolError::NoteArea),
        "note not saved: area must be one short line"
    );
}

#[test]
fn debug_never_prints_the_text() {
    let note = MemoryNote {
        kind: MemKind::Decision,
        area: "backend".into(),
        text: "token=sk-live-1234567890abcdef".into(),
        refs: vec!["a".into()],
    };
    let shown = format!("{note:?}");
    assert!(!shown.contains("sk-live"), "{shown}");
    assert!(shown.contains("backend") && shown.contains("30"), "{shown}");
}

#[test]
fn lone_cr_and_unicode_separators_count_as_line_breaks() {
    for sep in ["\r", "\r\n", "\u{2028}", "\u{2029}", "\n"] {
        assert!(parse(ok(&["a"; 6].join(sep))).is_ok(), "{sep:?}");
        assert_eq!(
            parse(ok(&["a"; 7].join(sep))),
            Err(ToolError::NoteLines),
            "{sep:?}"
        );
    }
}
