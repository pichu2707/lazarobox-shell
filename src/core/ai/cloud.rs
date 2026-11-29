//! Which Ollama models are served by Ollama's cloud although the engine is a
//! local daemon. Shared by the GitHub tools (cloud consent) and local-only
//! mode, so both read one rule.

use super::Detection;

/// Whether the turn of `engine` and `model` sends tool results off this
/// machine although its adapter is local: an Ollama model named `*-cloud` or
/// tagged `cloud` is served by Ollama's cloud. A missing model counts as
/// cloud (fail closed). Other engines are judged by their kind, never by a
/// name. Compared ASCII case-insensitively.
pub fn forwards_off_machine(engine: &str, model: Option<&str>) -> bool {
    if engine != "ollama" {
        return false;
    }
    model
        .filter(|m| !m.is_empty())
        .is_none_or(is_cloud_model_name)
}

/// Whether `model` is named like an Ollama cloud model: `*-cloud` or the tag
/// `cloud`, ASCII case-insensitive. An empty name is not a cloud name.
pub fn is_cloud_model_name(model: &str) -> bool {
    let model = model.to_ascii_lowercase();
    model.ends_with("-cloud")
        || model
            .rsplit_once(':')
            .is_some_and(|(_, tag)| tag == "cloud")
}

/// Whether Ollama serves `model` from its cloud, for local-only mode: its
/// name says so, or the daemon's listing marked it remote (which also catches
/// a cloud model copied to another name; the listed name matches with the
/// `:latest` rule, ASCII case-insensitive). A model the daemon does not list is
/// judged by name alone.
pub fn is_ollama_cloud_model(detection: Option<&Detection>, model: &str) -> bool {
    is_cloud_model_name(model) || detection.is_some_and(|d| d.cloud("ollama", model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rule_lives_here_and_reads_names_and_fails_closed() {
        assert!(forwards_off_machine("ollama", Some("gpt-oss:120b-cloud")));
        assert!(forwards_off_machine("ollama", None));
        assert!(!forwards_off_machine("ollama", Some("llama3:8b")));
        assert!(!forwards_off_machine("claude", Some("x-cloud")));
    }

    #[test]
    fn a_set_model_is_judged_by_name_alone_and_an_empty_one_is_not_a_cloud_model() {
        assert!(is_cloud_model_name("X:Cloud"));
        assert!(is_cloud_model_name("deepseek-v3.1-cloud"));
        assert!(!is_cloud_model_name("cloud:7b"));
        assert!(!is_cloud_model_name(""));
    }
}
