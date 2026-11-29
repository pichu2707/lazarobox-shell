//! The Ollama model level under local-only mode (local-only-mode, The
//! pickers show no cloud engine).

use super::machine_tests::state;
use super::*;
use crate::core::ai::ModelFacts;
use crate::core::ai::marks::Tools;

fn ollama(models: &[&str]) -> Detection {
    Detection {
        engines: vec![state("ollama", Status::Available, models)],
        ..Default::default()
    }
}

fn labels(rows: &[PickRow]) -> Vec<String> {
    rows.iter().map(|r| r.label.clone()).collect()
}

fn rows(draft: &AiConfig, d: &Detection) -> Vec<PickRow> {
    model_rows("ollama", Target::Task(Task::Chat), draft, Some(d))
}

#[test]
fn local_only_hides_cloud_models_and_ends_with_the_note_before_the_pull_row() {
    let mut draft = AiConfig::default();
    draft.set_local_only(true);
    let d = ollama(&["llama3:8b", "gpt-oss:120b-cloud", "x:Cloud"]);
    let all = rows(&draft, &d);
    let got = labels(&all);
    assert!(
        got.iter()
            .all(|l| !l.to_lowercase().contains("cloud") || l.contains("hidden"))
    );
    assert_eq!(got[0], "llama3:8b");
    // The note ends the model list; the pull row stays last.
    let at = all.len() - 2;
    assert_eq!(got[at], "Ollama cloud models hidden: local only is on");
    assert_eq!(all[at].key, PickKey::Info);
    assert!(!all[at].enabled);
    assert_eq!(all[at + 1].key, PickKey::OllamaDownload);
}

#[test]
fn a_model_the_daemon_marks_remote_is_hidden_whatever_its_name() {
    let mut draft = AiConfig::default();
    draft.set_local_only(true);
    let mut d = ollama(&["renamed", "llama3:8b"]);
    d.model_facts = vec![ModelFacts {
        engine: "ollama",
        name: "renamed".to_owned(),
        params: None,
        digest: None,
        tools: Tools::Unknown,
        window: None,
        cloud: true,
    }];
    let got = labels(&rows(&draft, &d));
    assert!(!got.contains(&"renamed".to_owned()), "{got:?}");
    assert!(got.contains(&"llama3:8b".to_owned()));
}

#[test]
fn with_the_mode_off_or_no_cloud_model_nothing_is_hidden_and_no_note() {
    let d = ollama(&["llama3:8b", "gpt-oss:120b-cloud"]);
    let off = labels(&rows(&AiConfig::default(), &d));
    assert!(off.contains(&"gpt-oss:120b-cloud".to_owned()), "{off:?}");
    assert!(off.iter().all(|l| !l.contains("hidden")), "{off:?}");
    let mut draft = AiConfig::default();
    draft.set_local_only(true);
    let local = ollama(&["llama3:8b"]);
    assert!(
        rows(&draft, &local).iter().all(|r| r.key != PickKey::Info),
        "no note without a hidden model"
    );
}

#[test]
fn a_remote_model_assigned_without_its_latest_tag_or_in_another_case_stays_hidden() {
    for assigned in ["mine", "Mine"] {
        let mut draft = AiConfig::default();
        draft.set_local_only(true);
        draft.set(
            Task::Chat,
            Assignment {
                engine: Some("ollama".to_owned()),
                model: Some(assigned.to_owned()),
            },
        );
        let mut d = ollama(&["mine:latest", "llama3:8b"]);
        d.model_facts = vec![ModelFacts {
            engine: "ollama",
            name: "mine:latest".to_owned(),
            params: None,
            digest: None,
            tools: Tools::Unknown,
            window: None,
            cloud: true,
        }];
        let got = labels(&rows(&draft, &d));
        assert!(
            got.iter().all(|l| !l.to_lowercase().starts_with("mine")),
            "{assigned}: {got:?}"
        );
        assert!(got.contains(&"llama3:8b".to_owned()));
        assert!(got.iter().any(|l| l.contains("hidden")), "{got:?}");
    }
}
