//! A project entry makes one chat local only (project-engine-policy, Project
//! rule refuses cloud engines for that chat). The chat opens in `/launch`.

use super::chat_live::{ask, chat_id, composer};
use super::orchestra_send::{assign, orch_ai, orch_app_with, toggle};
use super::*;
use crate::core::ai::{
    chat::engine::Availability,
    config::{LocalOnlySource, LocalRule, Task},
};

const ROOT: &str = "/launch";
const REFUSED: &str = "claude: cloud engine, not used in this project \
     (local only by ai.projects root /launch): \
     pick a local engine in the menu (Ctrl+Space m)";

/// The orchestrator setup with `chat` on claude and the entries of `text`.
fn config(text: &str) -> AiConfig {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    let (parsed, problems) = parse(text);
    assert!(problems.is_empty(), "{problems:?}");
    ai.set_projects(parsed);
    ai
}

fn parse(text: &str) -> (Vec<crate::core::ai::config::ProjectEntry>, Vec<String>) {
    let table: toml::Table = text.parse().unwrap();
    let mut problems = Vec::new();
    let ai = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    (ai.projects().to_vec(), problems)
}

const MARKED: &str = "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = true\n";

fn sends(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. }))
        .count()
}

#[test]
fn a_chat_under_a_marked_root_keeps_its_message_and_names_the_entry() {
    let before = config(MARKED);
    let mut a = orch_app_with(before.clone());
    let effects = ask(&mut a, "hello");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    assert_eq!(composer(&a), "hello");
    assert_eq!(a.ai(), &before, "assignments unchanged");
}

#[test]
fn an_unmarked_folder_and_no_entries_send_as_before() {
    for text in [
        "",
        "[[ai.projects]]\nroot = \"/elsewhere\"\nlocal_only = true\n",
        "[[ai.projects]]\nroot = \"/launch\"\nlocal_only = false\n",
        "[[ai.projects]]\nroot = \"/launch-two\"\nlocal_only = true\n",
    ] {
        let mut a = orch_app_with(config(text));
        assert_eq!(sends(&ask(&mut a, "hello")), 1, "{text:?}");
    }
}

#[test]
fn the_orchestrator_turn_is_refused_under_a_marked_root() {
    let mut a = orch_app_with(config(MARKED));
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    assert_eq!(composer(&a), "plan it");
}

#[test]
fn compaction_the_summary_and_the_worker_roster_follow_the_chat_rule() {
    let a = orch_app_with(config(MARKED));
    let by = LocalOnlySource::Project {
        root: ROOT.to_owned(),
    };
    let refused = |engine: &str| Availability::LocalOnly {
        engine: engine.to_owned(),
        model: None,
        by: by.clone(),
    };
    assert_eq!(a.side_availability(chat_id()), refused("claude"));
    assert_eq!(a.chat_availability(chat_id()), refused("claude"));
    let roster = a.roster(&a.ai, &a.chat_rule(chat_id()));
    assert_eq!(roster.get(Task::Orchestrate), &refused("claude"));
    // Without the rule the same roster is not refused.
    let open = a.roster(&a.ai, &LocalRule::off());
    assert!(!matches!(
        open.get(Task::Orchestrate),
        Availability::LocalOnly { .. }
    ));
}

#[test]
fn the_same_chat_moved_to_an_unmarked_folder_runs_again_and_back_is_refused() {
    let mut a = orch_app_with(config(MARKED));
    assert_eq!(sends(&ask(&mut a, "one")), 0);
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert!(matches!(
        a.chat_availability(chat_id()),
        Availability::Ready { .. }
    ));
    assert_ne!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
    a.apply_folder(chat_id(), "/launch/sub/dir".into());
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(REFUSED));
}

#[test]
fn the_global_switch_is_named_first_when_both_apply() {
    let mut ai = config(MARKED);
    ai.set_local_only(true);
    let a = orch_app_with(ai);
    assert_eq!(
        a.chat_guidance(chat_id()).as_deref(),
        Some(
            "claude: cloud engine, not used while local only is on: \
             pick a local engine in the menu (Ctrl+Space m)"
        )
    );
}

// Spec (statusline, Local-only segment): the focused chat says so when only
// a project rule applies; the global switch keeps its own text.
#[test]
fn the_status_bar_flag_is_set_for_a_marked_chat_only() {
    assert!(orch_app_with(config(MARKED)).status_project_local_only());
    assert!(!orch_app_with(config("")).status_project_local_only());
    let mut both = config(MARKED);
    both.set_local_only(true);
    assert!(!orch_app_with(both).status_project_local_only());
}

fn probed(path: &str, main_repo: Option<&str>) -> Probed {
    Probed {
        path: path.into(),
        verdict: crate::core::ai::chat::folder::Verdict::Concrete,
        drive: false,
        main_repo: main_repo.map(Into::into),
        project_root: None,
        policy: None,
    }
}

/// A chat opened from a pane whose raw cwd is `raw`, once the probe answered
/// with `probed`.
fn opened_from(raw: &str, answer: Probed, ai: AiConfig) -> App {
    opened_with(raw, Ok(answer), ai)
}

fn opened_with(raw: &str, answer: Result<Probed, Refusal>, ai: AiConfig) -> App {
    let mut a = orch_app_with(ai);
    let effects = a.open_chat_in(Some(raw.into()), false);
    let pane = a.tab().focus;
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ProbeFolder { path, .. } if path == Path::new(raw))),
        "{effects:?}"
    );
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: crate::core::ai::chat::folder::Purpose::Open,
        result: answer,
    });
    a
}

// Review C1: the rule follows the resolved folder, not the raw cwd the pane
// reported (a symlink, a `..` component).
#[test]
fn a_raw_cwd_through_a_symlink_or_dots_is_matched_by_its_resolved_folder() {
    for raw in ["/short", "/elsewhere/../short", "/Launch"] {
        let a = opened_from(raw, probed("/launch/acme", None), config(MARKED));
        let pane = a.tab().focus;
        assert_eq!(
            a.chat_availability(pane),
            Availability::LocalOnly {
                engine: "claude".to_owned(),
                model: None,
                by: LocalOnlySource::Project {
                    root: ROOT.to_owned()
                },
            },
            "{raw}"
        );
    }
}

#[test]
fn a_resolved_folder_outside_every_entry_stays_unmarked_whatever_the_raw_cwd() {
    let a = opened_from(
        "/launch/looks-marked",
        probed("/elsewhere", None),
        config(MARKED),
    );
    assert!(!a.chat_rule(a.tab().focus).required());
}

// Review C2: a task worktree is a sibling of its repository; it takes the rule
// of the main repository, and with no mapping only its own folder counts.
#[test]
fn a_linked_worktree_takes_the_rule_of_its_main_repository() {
    let a = opened_from(
        "/launch-task-3-x",
        probed("/launch-task-3-x", Some("/launch")),
        config(MARKED),
    );
    assert!(a.chat_rule(a.tab().focus).required());
}

#[test]
fn an_unmapped_sibling_folder_gets_only_its_own_rule() {
    let a = opened_from(
        "/launch-task-3-x",
        probed("/launch-task-3-x", None),
        config(MARKED),
    );
    assert!(!a.chat_rule(a.tab().focus).required());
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

// Spec (project-engine-policy, Project rule refuses cloud engines): a folder
// change into a marked project says so in the transcript; leaving it does not.
#[test]
fn moving_into_a_marked_project_says_so_once_and_leaving_it_does_not() {
    let mut a = orch_app_with(config(MARKED));
    let id = chat_id();
    a.apply_folder(id, "/elsewhere".into());
    assert!(
        lines(&a).iter().all(|l| !l.starts_with("local only")),
        "{:?}",
        lines(&a)
    );
    a.apply_folder(id, "/launch/sub".into());
    let said = "local only in this project (ai.projects root /launch)";
    assert_eq!(
        lines(&a).iter().filter(|l| *l == said).count(),
        1,
        "{:?}",
        lines(&a)
    );
    a.apply_folder(id, "/elsewhere".into());
    assert_eq!(lines(&a).iter().filter(|l| *l == said).count(), 1);
}

fn esc(a: &mut App) {
    a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
}

// Review W1: a folder the picker refuses to accept still resolved; Esc keeps
// the resolved folder, so the rule sees where the chat really is.
#[test]
fn esc_after_a_non_concrete_verdict_keeps_the_resolved_folder_and_its_rule() {
    use crate::core::ai::chat::folder::Verdict;
    for verdict in [Verdict::Outside, Verdict::Home] {
        let answer = Probed {
            verdict,
            ..probed("/launch/acme", None)
        };
        let mut a = opened_from("/short", answer, config(MARKED));
        let pane = a.tab().focus;
        esc(&mut a);
        assert!(a.chat_rule(pane).required(), "{verdict:?}");
    }
}

// Review W1: with no resolved folder (HOME unusable) and a project rule in the
// config, the chat is local only, with a visible reason.
#[test]
fn an_unresolved_folder_is_local_only_when_any_entry_exists() {
    let mut a = opened_with("/short", Err(Refusal::NotAllowed), config(MARKED));
    let pane = a.tab().focus;
    esc(&mut a);
    assert!(a.chat_rule(pane).required());
    let text = a.chat_guidance(pane).unwrap_or_default();
    assert!(
        text.contains("local only by ai.projects (the folder could not be resolved)"),
        "{text}"
    );
    let other = opened_with("/short", Err(Refusal::NotAllowed), config(""));
    assert!(!other.chat_rule(other.tab().focus).required());
}

// Delta review: picking the folder the chat is already in must clear the
// unresolved flag a failed first probe left.
#[test]
fn picking_the_folder_the_chat_is_in_clears_the_unresolved_flag() {
    let mut a = opened_with("/launch", Err(Refusal::NotAllowed), config(MARKED));
    let pane = a.tab().focus;
    let picker = a
        .panes
        .get(&pane)
        .and_then(PaneState::chat_state)
        .and_then(|c| c.folder_picker())
        .map(|p| p.id())
        .expect("a picker");
    assert!(a.chat_rule(pane).by() == Some(&LocalOnlySource::Unresolved));
    let rows = Probed {
        path: "/launch".into(),
        verdict: crate::core::ai::chat::folder::Verdict::Concrete,
        drive: false,
        main_repo: None,
        project_root: None,
        policy: None,
    };
    a.update(AppEvent::FoldersProbed {
        pane,
        id: picker,
        busy: false,
        found: vec![(
            crate::core::ai::chat::folder_picker::Source::PaneRoot,
            Ok(rows),
        )],
    });
    a.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: crate::core::ai::chat::folder::Purpose::Pick(picker),
        result: Ok(Probed {
            path: "/launch".into(),
            verdict: crate::core::ai::chat::folder::Verdict::Concrete,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }),
    });
    // Still local only, now by the entry that covers the resolved folder.
    assert_eq!(
        a.chat_rule(pane).by(),
        Some(&LocalOnlySource::Project {
            root: ROOT.to_owned()
        })
    );
}

// Review W2: a probe that cannot read the link never removes a mapping that
// was read, so a transient error cannot loosen the rule.
#[test]
fn a_later_probe_without_a_mapping_keeps_the_one_already_known() {
    let mut a = opened_from(
        "/launch-task-3-x",
        probed("/launch-task-3-x", Some("/launch")),
        config(MARKED),
    );
    let pane = a.tab().focus;
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: crate::core::ai::chat::folder::Purpose::Open,
        result: Ok(probed("/launch-task-3-x", None)),
    });
    assert!(a.chat_rule(pane).required());
}

// Delta review: editing the `.git` file between probes must not swap a covered
// repository for an uncovered one; every mapping read stays.
#[test]
fn a_new_mapping_never_replaces_the_one_already_known_for_the_same_path() {
    let mut a = opened_from(
        "/launch-task-3-x",
        probed("/launch-task-3-x", Some("/launch")),
        config(MARKED),
    );
    let pane = a.tab().focus;
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: crate::core::ai::chat::folder::Purpose::Open,
        result: Ok(probed("/launch-task-3-x", Some("/uncovered"))),
    });
    assert!(a.chat_rule(pane).required());
}

// Spec (chat-pane, Local badge): the badge follows the chat's rule from any
// source, and goes with a folder change.
#[test]
fn the_local_badge_flag_follows_the_rule_and_the_folder() {
    assert!(orch_app_with(config(MARKED)).chat_local(chat_id()));
    assert!(!orch_app_with(config("")).chat_local(chat_id()));
    let mut global = config("");
    global.set_local_only(true);
    assert!(orch_app_with(global).chat_local(chat_id()));
    let mut a = orch_app_with(config(MARKED));
    a.apply_folder(chat_id(), "/elsewhere".into());
    assert!(!a.chat_local(chat_id()));
    a.apply_folder(chat_id(), "/launch/sub".into());
    assert!(a.chat_local(chat_id()));
}

// Spec (project-engine-policy, Menu task-row mark): the menu opened over a
// marked chat marks the refused rows.
#[test]
fn the_menu_opened_over_a_marked_chat_marks_a_cloud_row() {
    let general = |a: &App| {
        a.menu()
            .unwrap()
            .all_rows(&a.config)
            .iter()
            .find_map(|row| match row {
                crate::core::menu::Row::Item {
                    label: "chat",
                    value,
                    ..
                } => value.as_deref().map(str::to_owned),
                _ => None,
            })
            .unwrap()
    };
    let mut marked = orch_app_with(config(MARKED));
    marked.open_menu();
    assert_eq!(general(&marked), "claude › sonnet · off in this project");
    let mut open = orch_app_with(config(""));
    open.open_menu();
    assert_eq!(general(&open), "claude › sonnet");
}

// An open menu keeps the mark of the chat that is focused now: a focus move
// and a folder change update it.
#[test]
fn the_open_menu_mark_follows_the_focus_and_the_folder() {
    let mark = |a: &App| {
        a.menu()
            .unwrap()
            .all_rows(&a.config)
            .iter()
            .find_map(|row| match row {
                crate::core::menu::Row::Item {
                    label: "chat",
                    value,
                    ..
                } => value.as_deref().map(str::to_owned),
                _ => None,
            })
            .unwrap()
    };
    const MARKED_ROW: &str = "claude › sonnet · off in this project";
    let mut a = orch_app_with(config(MARKED));
    a.open_menu();
    assert_eq!(mark(&a), MARKED_ROW);
    a.set_focus(PaneId::FIRST);
    a.update(AppEvent::AnimTick);
    assert_eq!(mark(&a), "claude › sonnet", "focus on a shell pane");
    a.set_focus(chat_id());
    a.update(AppEvent::AnimTick);
    assert_eq!(mark(&a), MARKED_ROW, "back on the marked chat");
    a.apply_folder(chat_id(), "/elsewhere".into());
    a.update(AppEvent::AnimTick);
    assert_eq!(mark(&a), "claude › sonnet", "the chat moved out");
}
