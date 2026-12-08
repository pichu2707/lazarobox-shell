//! Chat guardrails: what leaves for a cloud engine is masked first. Pure
//! core, no IO: the runtime calls [`egress`] where a request is built.
//! Secrets become `[REDACTED]` for good; nothing is restored.

mod calls;
mod egress;
mod restore;
mod vault;

use std::ops::Deref;

use crate::core::ai::Detection;
use crate::core::ai::chat::engine::{ChatRequest, locality};
use crate::core::ai::cloud::is_ollama_cloud_model;
use crate::core::ai::tools::Locality;

pub use calls::{note_placeholder, reaches_network, restore};
pub use egress::{FULL_NOTICE, Report, egress, mask_text};
pub use restore::{Ingress, Restorer, restore_text};
pub use vault::{SessionGuard, Vault, open};

/// A request that went through [`egress`]. `Adapter::build` takes only this
/// type and only `egress` makes one, so no send path can skip the guard.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Guarded(ChatRequest);

impl Deref for Guarded {
    type Target = ChatRequest;

    fn deref(&self) -> &ChatRequest {
        &self.0
    }
}

impl Guarded {
    /// The request as it is, for tests that build an invocation without a
    /// turn behind it.
    #[cfg(test)]
    pub fn raw(request: &ChatRequest) -> Self {
        Self(request.clone())
    }
}

/// Whether a turn of `engine` and `model` sends text off this machine: a CLI
/// engine, an Ollama `*-cloud` model (by name, or by what the daemon lists in
/// `detection`) or a missing Ollama model. An engine outside the catalog
/// counts as cloud (fail closed). The other server engines are local.
pub fn is_cloud(engine: &str, model: Option<&str>, detection: Option<&Detection>) -> bool {
    match locality(engine) {
        None | Some(Locality::Cloud) => true,
        Some(Locality::Local) => {
            engine == "ollama"
                && model
                    .filter(|m| !m.is_empty())
                    .is_none_or(|m| is_ollama_cloud_model(detection, m))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ai::ModelFacts;
    use crate::core::ai::marks::Tools;

    fn listed_as_cloud(name: &str) -> Detection {
        Detection {
            model_facts: vec![ModelFacts {
                engine: "ollama",
                name: name.into(),
                params: None,
                digest: None,
                tools: Tools::Unknown,
                window: None,
                cloud: true,
            }],
            ..Detection::default()
        }
    }

    #[test]
    fn an_unknown_engine_and_every_cli_are_cloud() {
        for engine in ["nope", "", "claude", "codex", "gemini"] {
            assert!(is_cloud(engine, Some("m"), None), "{engine:?}");
            assert!(is_cloud(engine, None, None), "{engine:?}");
        }
    }

    #[test]
    fn an_ollama_cloud_model_is_cloud_by_name_and_by_what_the_daemon_lists() {
        assert!(is_cloud("ollama", Some("gpt-oss:120b-cloud"), None));
        assert!(is_cloud("ollama", Some("X:Cloud"), None));
        let listed = listed_as_cloud("mine:7b");
        assert!(is_cloud("ollama", Some("mine:7b"), Some(&listed)));
        assert!(!is_cloud("ollama", Some("mine:7b"), None));
        assert!(!is_cloud("ollama", Some("llama3:8b"), Some(&listed)));
    }

    #[test]
    fn a_missing_ollama_model_is_cloud_and_a_local_one_is_not() {
        assert!(is_cloud("ollama", None, None));
        assert!(is_cloud("ollama", Some(""), None));
        assert!(!is_cloud("ollama", Some("llama3:8b"), None));
    }

    #[test]
    fn the_other_server_engines_are_local_whatever_the_model_is_called() {
        for engine in ["llamacpp", "vllm", "lmstudio"] {
            assert!(!is_cloud(engine, None, None), "{engine}");
            assert!(!is_cloud(engine, Some("x-cloud"), None), "{engine}");
        }
    }
}
