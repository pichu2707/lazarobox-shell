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
