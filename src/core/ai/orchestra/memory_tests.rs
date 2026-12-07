//! Workers have no way to save a project memory note (chat-memory-local
//! 1c.6): no toolset lists a tool that writes notes.

use super::*;
use crate::core::ai::tools::registry_with;

// TODO(S4): when `Family::Memory` exists, assert no worker toolset holds it
// instead of matching tool names.
#[test]
fn no_toolset_offers_a_memory_tool() {
    for toolset in [
        Toolset::ReadOnly,
        Toolset::Code,
        Toolset::Simple,
        Toolset::Orchestrator,
    ] {
        let names: Vec<String> = registry_with(&[], toolset.families())
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert!(
            names.iter().any(|n| n == "read_file"),
            "{toolset:?}: {names:?}"
        );
        let memory: Vec<&String> = names
            .iter()
            .filter(|n| n.contains("memory") || n.contains("note"))
            .collect();
        assert!(memory.is_empty(), "{toolset:?}: {memory:?}");
    }
}
