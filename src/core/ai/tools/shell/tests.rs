use serde_json::json;

use super::*;
use crate::core::ai::config::Task;
use crate::core::ai::orchestra::Toolset;
use crate::core::ai::tools::registry::{Family, FamilySet};
use crate::core::ai::tools::{ToolError, parse_call_in, registry_with, servers};

// Spec (background-commands, "The tool and who has it"): nothing holds the
// family yet, and a worker or the coordinator never will.
#[test]
fn no_toolset_holds_the_shell_family() {
    let kinds = Task::ALL.into_iter().map(Toolset::for_kind);
    let toolsets = kinds.chain([Toolset::Orchestrator, Toolset::Simple]);
    for toolset in toolsets {
        assert!(!toolset.families().contains(Family::Shell), "{toolset:?}");
        let capped = toolset.capped(FamilySet::ALL.with(Family::Shell));
        assert!(!capped.contains(Family::Shell), "{toolset:?}");
    }
    assert!(!FamilySet::ALL.contains(Family::Shell));
    assert!(!FamilySet::LEGACY.contains(Family::Shell));
}

#[test]
fn no_list_offers_run_shell_and_a_forged_call_is_unknown() {
    let args = json!({"command": "ls"});
    let named = |set| {
        registry_with(&[], set)
            .iter()
            .any(|t| t.name == "run_shell")
    };
    for set in [FamilySet::LEGACY, FamilySet::ALL] {
        assert!(!named(set));
        let call = parse_call_in("run_shell", &args, &servers::Qualified::default(), set);
        assert_eq!(call, Err(ToolError::UnknownTool));
    }
    // Even a set that names the family parses no call: nothing runs it yet.
    let set = FamilySet::ALL.with(Family::Shell);
    let call = parse_call_in("run_shell", &args, &servers::Qualified::default(), set);
    assert_eq!(call, Err(ToolError::UnknownTool));
}

#[test]
fn the_definition_is_the_pinned_one() {
    let set = FamilySet::EMPTY.with(Family::Shell);
    let tools = registry_with(&[], set);
    let [tool] = tools.as_slice() else {
        panic!("{tools:?}")
    };
    assert_eq!(tool.name, "run_shell");
    assert_eq!(
        tool.description,
        "Run one shell command line in the project folder, in the background, and receive its output. Use it for tests, builds, installs and file commands. The user approves it with one key (a read-only command may run at once). Never print a command for the user to copy or run: call this tool instead. It has no terminal and takes no input; a folder change does not last between calls."
    );
    assert_eq!(tool.schema["required"], json!(["command"]));
    let names: Vec<&String> = tool.schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .collect();
    assert_eq!(names, ["command", "cwd", "timeout_secs"]);
}

fn refusal(command: &str) -> Option<Refusal> {
    check_text(command).err()
}

// Spec (background-commands, "What runs is what is shown").
#[test]
fn shell_syntax_on_one_line_is_accepted() {
    for command in [
        "cargo test",
        "printf 'b\\na\\n' | sort > out.txt && cat out.txt",
        "ls *.rs || true; echo done",
        "echo \"$(git rev-parse HEAD)\" >> log 2>&1",
        "echo `date`",
        "echo \"$(echo '\"')\"",
        "echo \"a'b\" 'c\"d' e\\'f",
        "echo $'it\\'s'",
        "ls # it's a comment",
        "echo a#'b'",
        "wc -l <<< word",
        "echo '<<EOF' \"<<\"",
        "mkdir -p a/{b,c}",
    ] {
        assert_eq!(refusal(command), None, "{command:?}");
    }
    assert_eq!(refusal(&"a".repeat(4096)), None);
}

#[test]
fn each_refusal_has_its_own_text() {
    for (command, want) in [
        ("", Refusal::Empty),
        ("   ", Refusal::Empty),
        ("ls\nrm -rf .", Refusal::Newline),
        ("ls\r", Refusal::Newline),
        ("ls\n", Refusal::Newline),
        ("ls\u{2028}", Refusal::Invisible),
        ("ls\t-l", Refusal::Control),
        ("ls \u{1b}[2J", Refusal::Control),
        ("ls\0", Refusal::Control),
        ("ls\u{85}", Refusal::Control),
        ("ls \u{202e}txt", Refusal::Invisible),
        ("ls\u{a0}-l", Refusal::Invisible),
        ("l\u{200b}s", Refusal::Invisible),
        ("ls \u{3164}", Refusal::Invisible),
        ("cat <<EOF", Refusal::Heredoc),
        ("cat<<-'EOF'", Refusal::Heredoc),
        ("echo \"$(cat <<EOF)\"", Refusal::Heredoc),
        ("echo `cat <<EOF`", Refusal::Heredoc),
        ("echo 'a", Refusal::Quotes),
        ("echo \"a", Refusal::Quotes),
        ("echo `a", Refusal::Quotes),
        ("echo $'a\\'", Refusal::Quotes),
        ("echo \"$(echo ')\"", Refusal::Quotes),
    ] {
        assert_eq!(refusal(command), Some(want), "{command:?}");
    }
    assert_eq!(refusal(&"a".repeat(4097)), Some(Refusal::TooLong));
    let all = [
        Refusal::Empty,
        Refusal::TooLong,
        Refusal::Newline,
        Refusal::Control,
        Refusal::Invisible,
        Refusal::Heredoc,
        Refusal::Quotes,
    ];
    let texts: std::collections::HashSet<_> = all.iter().map(|r| r.text()).collect();
    assert_eq!(texts.len(), all.len());
    assert!(texts.iter().all(|text| text.is_ascii()));
}

#[test]
fn sudo_and_a_lone_cd_have_their_own_texts() {
    for command in [
        "sudo ls",
        "ls && sudo rm x",
        "FOO=1 sudo ls",
        "env sudo ls",
        "echo $(sudo ls)",
        "echo `sudo ls`",
        "(sudo ls)",
        "if true; then sudo ls; fi",
        "'sudo' ls",
        "s\\udo ls",
        "/usr/bin/sudo ls",
        "2>log sudo ls",
    ] {
        assert_eq!(check_text(command), Err(Refusal::Sudo), "{command:?}");
    }
    for command in ["rg sudo src", "echo sudo", "cargo test sudo", "ls # ; sudo"] {
        assert!(check_text(command).is_ok(), "{command:?}");
    }
    for command in ["cd", "cd src", "cd ..", "cd \"a b\""] {
        assert_eq!(check_text(command), Err(Refusal::LoneCd), "{command:?}");
    }
    for command in ["cd src && ls", "cd src > log", "cd $(pwd)", "FOO=1 cd x"] {
        assert_eq!(check_text(command), Ok(()), "{command:?}");
    }
    let texts = [Refusal::Sudo, Refusal::LoneCd].map(Refusal::text);
    assert!(texts[0].contains("run_in_pane"), "{}", texts[0]);
    assert!(texts[1].contains("cwd") && texts[1].contains("run_in_pane"));
}
