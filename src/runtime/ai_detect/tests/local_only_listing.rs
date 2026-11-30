//! Local only (S5): detection runs the version probe of codex and claude and
//! no model listing, which can reach their providers.

use super::*;
use crate::core::ai::parse::claude_tests::REAL_REPLY;

/// Fakes that record every argv they get, and answer a listing with a real
/// reply and the version probe with a version.
fn recording_clis(lab: &Lab) {
    let reply = lab.rec.join("reply.json");
    fs::write(&reply, REAL_REPLY).unwrap();
    for (name, version) in [
        ("claude", "2.1.322 (Claude Code)"),
        ("codex", "codex 0.5.0"),
    ] {
        write_script(
            &lab.bin,
            name,
            &format!(
                "echo \"$@\" >> '{}/{name}_argv'\nif [ \"$1\" = --version ]; then echo '{version}'; else cat '{}'; fi",
                lab.rec.display(),
                reply.display()
            ),
            0o755,
        );
    }
}

async fn detect(lab: &Lab, local_only: bool) -> Detection {
    let env = env_of(lab, true);
    let cache = real_cache();
    detect_in(
        &cli_targets(&["claude", "codex"]),
        &join(&[&lab.bin]),
        Some(Lister {
            env: &env,
            cache: &cache,
            force: true,
            local_only,
        }),
    )
    .await
}

fn argv(lab: &Lab, name: &str) -> Vec<String> {
    fs::read_to_string(lab.rec.join(format!("{name}_argv")))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[tokio::test]
async fn local_only_runs_each_cli_for_its_version_only() {
    let lab = lab();
    recording_clis(&lab);
    let d = detect(&lab, true).await;
    for name in ["claude", "codex"] {
        assert_eq!(argv(&lab, name), ["--version"], "{name}");
        let engine = d.engines.iter().find(|e| e.id == name).unwrap();
        assert!(engine.version.is_some(), "{name}: the version stays");
        assert!(engine.model_labels.is_empty(), "{name}: no listing");
    }
}

#[tokio::test]
async fn without_local_only_the_listings_still_run() {
    let lab = lab();
    recording_clis(&lab);
    detect(&lab, false).await;
    assert!(argv(&lab, "codex").len() > 1, "{:?}", argv(&lab, "codex"));
}
