//! A repository file makes one chat local only, and only tightens
//! (project-engine-policy, A repository file can only tighten).

use super::chat_live::{ask, chat_id, composer};
use super::orchestra_send::{assign, orch_ai, orch_app_with};
use super::*;
use crate::core::ai::{
    chat::{
        engine::Availability,
        folder::{Purpose, Verdict},
    },
    config::{LocalOnlySource, RepoPolicy, Task},
};

const FILE: &str = "/launch/.lzr/policy.toml";
const REFUSED: &str = "claude: cloud engine, not used in this project \
     (local only by /launch/.lzr/policy.toml): \
     pick a local engine in the menu (Ctrl+Space m)";

fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let table: toml::Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let parsed = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    ai.set_projects(parsed.projects().to_vec());
    ai
}

fn probed(path: &str, policy: Option<RepoPolicy>) -> Probed {
    Probed {
        path: path.into(),
        verdict: Verdict::Concrete,
        drive: false,
        main_repo: None,
        project_root: None,
        policy,
    }
}

fn local() -> Option<RepoPolicy> {
    Some(RepoPolicy::local(FILE.into()))
}

fn broken(problem: &'static str) -> Option<RepoPolicy> {
    Some(RepoPolicy::failed(FILE.into(), problem))
}

/// A chat whose open probe answered with `policy` for `/launch`.
fn opened(policy: Option<RepoPolicy>, ai: AiConfig) -> App {
    let mut a = orch_app_with(ai);
    a.open_chat_in(Some("/launch".into()), false);
    let pane = a.tab().focus;
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: Purpose::Open,
        result: Ok(probed("/launch", policy)),
    });
    a
}

/// The orchestrator setup's chat, already in `/launch`, after a probe of that
/// folder found `policy`.
fn probed_chat(policy: Option<RepoPolicy>, ai: AiConfig) -> App {
    let mut a = orch_app_with(ai);
    a.on_folder_probed(chat_id(), Purpose::Pick(0), Ok(probed("/launch", policy)));
    a.commit_repo_policy(chat_id(), Path::new("/launch"));
    a
}

fn lines(a: &App) -> Vec<String> {
    match a.pane_view(a.tab().focus) {
        Some(PaneView::Chat(chat)) => chat
            .entries()
            .iter()
            .filter_map(|e| match e {
                crate::core::ai::chat::Entry::System(s) => Some(s.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }))
        .count()
}

// Spec: File in the repository root.
#[test]
fn a_local_file_refuses_a_cloud_engine_and_names_the_file() {
    let mut a = probed_chat(local(), config(""));
    let pane = chat_id();
    assert!(a.chat_local(pane));
    assert_eq!(a.chat_guidance(pane).as_deref(), Some(REFUSED));
    assert_eq!(sends(&ask(&mut a, "hello")), 0);
    assert_eq!(composer(&a), "hello");
    // A valid file says nothing in the transcript.
    assert!(
        lines(&a).iter().all(|l| !l.contains("fixed")),
        "{:?}",
        lines(&a)
    );
}

#[test]
fn no_file_or_a_false_file_changes_nothing() {
    let mut a = probed_chat(None, config(""));
    let pane = chat_id();
    assert!(!a.chat_local(pane));
    assert_eq!(sends(&ask(&mut a, "hello")), 1);
}

// Spec: Unknown key fails closed.
#[test]
fn a_bad_file_says_so_once_and_the_chat_is_local_only() {
    let a = opened(broken("unknown key: ai.engines"), config(""));
    let pane = a.tab().focus;
    let line = "/launch/.lzr/policy.toml: unknown key: ai.engines \
                (this project is local only until this is fixed)";
    assert_eq!(
        lines(&a).iter().filter(|l| *l == line).count(),
        1,
        "{:?}",
        lines(&a)
    );
    assert_eq!(a.chat_guidance(pane).as_deref(), Some(REFUSED));
}

// Spec: the line is once per folder set, and a fixed file clears the rule.
#[test]
fn the_line_comes_with_each_folder_set_and_a_fixed_file_clears_the_rule() {
    let mut a = opened(broken("not valid TOML"), config(""));
    let pane = a.tab().focus;
    let probe = |a: &mut App, folder: &str, policy| {
        a.on_folder_probed(pane, Purpose::Pick(0), Ok(probed(folder, policy)));
        a.apply_folder(pane, folder.into());
    };
    probe(&mut a, "/elsewhere", None);
    assert!(!a.chat_local(pane));
    probe(&mut a, "/launch", broken("not valid TOML"));
    let said = lines(&a)
        .iter()
        .filter(|l| l.ends_with("(this project is local only until this is fixed)"))
        .count();
    assert_eq!(said, 2, "{:?}", lines(&a));
    probe(&mut a, "/launch", None);
    assert!(!a.chat_local(pane));
}

// Spec: A repository cannot loosen; the order names the entry before the file.
#[test]
fn a_file_never_loosens_and_the_entry_and_the_global_switch_are_named_first() {
    let entry = "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n";
    let a = opened(None, config(entry));
    assert!(a.chat_local(a.tab().focus));
    let a = opened(local(), config(entry));
    assert_eq!(
        a.chat_rule(a.tab().focus).by(),
        Some(&LocalOnlySource::Project {
            root: "/launch".to_owned()
        })
    );
    let mut global = config("");
    global.set_local_only(true);
    let a = opened(local(), global);
    assert_eq!(
        a.chat_rule(a.tab().focus).by(),
        Some(&LocalOnlySource::User)
    );
}

// Spec: a cloned repository cannot enable anything: with `false` the chat runs
// as before, and the result is never `Ready` for a refused engine.
#[test]
fn a_file_only_refuses_it_never_selects_another_engine() {
    let a = opened(local(), config(""));
    assert!(matches!(
        a.chat_availability(a.tab().focus),
        Availability::LocalOnly { .. }
    ));
}

// Review W2: only a confirmed folder set of a chat changes that chat's rule;
// another chat's probe or an unconfirmed preview of the same folder does not.
#[test]
fn a_preview_or_another_chats_probe_does_not_lift_the_rule_of_a_chat() {
    let mut a = probed_chat(local(), config(""));
    let pane = chat_id();
    assert!(a.chat_local(pane));
    // The file was fixed; chat B (any other pane) previews and opens `/launch`.
    a.open_chat_in(Some("/elsewhere".into()), false);
    let other = a.tab().focus;
    assert_ne!(other, pane);
    for purpose in [
        Purpose::Cd(1),
        Purpose::Confirm(1),
        Purpose::Pick(7),
        Purpose::Open,
    ] {
        a.on_folder_probed(other, purpose, Ok(probed("/launch", None)));
        a.on_folder_probed(pane, purpose, Ok(probed("/launch", None)));
        assert!(a.chat_local(pane), "{purpose:?}");
    }
    // Its own folder set takes the fixed file.
    a.apply_folder(pane, "/launch".into());
    assert!(!a.chat_local(pane));
}
