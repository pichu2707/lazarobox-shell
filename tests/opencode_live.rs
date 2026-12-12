//! Manual check of the deny-all config against the real `opencode` (2.x): its
//! own `debug agents --standalone` must list `deny:*:*` as the last rule that
//! matches every action, for every agent a chat can run as. The permissions
//! are ordered rules and the last match wins, so this is the proof that the
//! config of `chat::opencode::CONFIG` takes effect (opencode 2.2.2 has no
//! `tools: false` listing like 1.x had). It needs no login and no network.
//!
//! ```text
//! cargo test --test opencode_live -- --ignored --nocapture
//! ```
//!
//! Without `--standalone`, `debug agents` asks the shared background service,
//! which ignores `OPENCODE_CONFIG_CONTENT`: that is why the turn always passes
//! it.

#![cfg(unix)]

use std::{fs, process::Command};

use lazarobox_shell::core::ai::chat::opencode::{CONFIG, ENV};

#[test]
#[ignore = "runs the real opencode 2.x; see the module docs"]
fn the_deny_all_config_is_the_last_rule_of_every_primary_agent() {
    let root = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
    let base = fs::canonicalize(root.path()).unwrap();
    let mut command = Command::new("opencode");
    command.args(["debug", "agents", "--standalone"]);
    command.current_dir(&base).env("HOME", &base);
    for (name, dir) in [
        ("XDG_CONFIG_HOME", "c"),
        ("XDG_DATA_HOME", "d"),
        ("XDG_STATE_HOME", "s"),
        ("XDG_CACHE_HOME", "k"),
    ] {
        let path = base.join(dir);
        fs::create_dir_all(&path).unwrap();
        command.env(name, path);
    }
    command.env("OPENCODE_CONFIG_CONTENT", CONFIG);
    command.envs(ENV);
    let out = command.output().expect("opencode is on PATH");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let agents: serde_json::Value = serde_json::from_slice(&out.stdout).expect("JSON");
    let mut checked = 0;
    for agent in agents.as_array().expect("a list") {
        if agent["hidden"] == true || agent["mode"] != "primary" {
            continue;
        }
        let rules = agent["permissions"].as_array().expect("rules");
        // The last rule that names every action and every resource.
        let last = rules
            .iter()
            .rev()
            .find(|r| r["action"] == "*" && r["resource"] == "*")
            .unwrap_or_else(|| panic!("no catch-all rule: {agent}"));
        assert_eq!(last["effect"], "deny", "{}: {rules:?}", agent["id"]);
        checked += 1;
    }
    assert!(checked >= 1, "no primary agent was listed");
}
