//! A task chat's loadout per turn (agent-loadouts P2, agent-tools: offered
//! families are the effective set): what a turn offers, what the grant
//! commands answer, what the workers get and what a launch records.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::chat_live::plain;
use super::github_grant::{send, tools_app};
use super::orchestra_send::{orch_app, toggle};
use super::run_pane::chat;
use super::tasks::{TREE, choose_chat, found, launchable_with, probed, store, the_save};
use super::write_grant::{lines, submit};
use super::*;
use crate::core::{
    ai::{
        chat::folder::Verdict,
        config::ToolToggle,
        loadout::{
            LoadoutRef, Saved,
            parse::{decode, encode},
        },
        orchestra::Toolset,
        tools::registry::{Family, FamilySet},
    },
    tasks::store::Store,
};

use crate::app::loadout::R_LOADOUT;

fn caps(value: Value) -> LoadoutRef {
    match decode(&value) {
        Saved::Ref(r) => r,
        other => panic!("{other:?}"),
    }
}

fn read_only() -> LoadoutRef {
    caps(json!({"families": ["read", "search"]}))
}

/// Chat `id2` holds `loadout`, as a launch from a task leaves it.
fn hold(a: &mut App, loadout: LoadoutRef) {
    let chat = a.panes.get_mut(&id2()).and_then(PaneState::chat_mut);
    chat.expect("a chat").set_loadout(Some(loadout));
}

fn all_on(a: &mut App) {
    for toggle in [ToolToggle::Write, ToolToggle::Exec, ToolToggle::Search] {
        a.ai.set_toggle(toggle, true);
    }
}

fn ceilings(effects: &[Effect]) -> Vec<FamilySet> {
    let all = effects.iter().filter_map(|e| match e {
        Effect::OrchCeiling { ceiling, .. } => Some(*ceiling),
        _ => None,
    });
    all.collect()
}

// Spec (agent-tools, no loadout equals today): nothing is narrowed.
#[test]
fn no_loadout_offers_what_the_menu_offers() {
    let mut a = tools_app();
    all_on(&mut a);
    assert_eq!(a.offered_families(id2()), a.ai.families());
    assert!(a.offered_families(id2()).contains(Family::Write));
    assert_eq!(a.orch_ceiling(id2()), a.ai.families());
}

// Spec (read-only loadout): the families it leaves out are not in the request.
#[test]
fn a_read_only_loadout_offers_no_write_or_exec() {
    let mut a = tools_app();
    all_on(&mut a);
    let (_, request) = send(&mut a);
    assert!(request.families.contains(Family::Write));
    let mut a = tools_app();
    all_on(&mut a);
    hold(&mut a, read_only());
    let (_, request) = send(&mut a);
    for out in [Family::Write, Family::Exec, Family::Pane] {
        assert!(!request.families.contains(out), "{out:?}");
    }
    for kept in [Family::Read, Family::Search] {
        assert!(request.families.contains(kept), "{kept:?}");
    }
}

// Design 6: the loadout reaches the workers through the ceiling.
#[test]
fn workers_capped_by_loadout() {
    let mut a = orch_app();
    toggle(&mut a);
    all_on(&mut a);
    let full = a.orch_ceiling(id2());
    assert!(full.contains(Family::Write) && Toolset::Code.capped(full).contains(Family::Write));
    hold(&mut a, read_only());
    let ceiling = a.orch_ceiling(id2());
    assert!(!ceiling.contains(Family::Write) && !ceiling.contains(Family::Exec));
    assert!(ceiling.contains(Family::Search));
    assert!(!Toolset::Code.capped(ceiling).contains(Family::Write));
    // The live run is told the narrowed ceiling.
    assert_eq!(ceilings(&a.ceiling_effect(id2())), [ceiling]);
}

// Spec (re-evaluated every turn): a toggle turned off later wins.
#[test]
fn menu_off_after_launch_wins() {
    let mut a = tools_app();
    all_on(&mut a);
    hold(&mut a, caps(json!({"families": ["read", "exec"]})));
    let (turn, request) = send(&mut a);
    assert!(request.families.contains(Family::Exec));
    super::github_grant::finish(&mut a, turn);
    a.ai.set_toggle(ToolToggle::Exec, false);
    let (_, request) = send(&mut a);
    assert!(!request.families.contains(Family::Exec));
}

// Spec: a toggle turned on later does not widen.
#[test]
fn menu_on_after_launch_does_not_widen() {
    let mut a = tools_app();
    hold(&mut a, read_only());
    let (turn, request) = send(&mut a);
    assert!(!request.families.contains(Family::Write));
    super::github_grant::finish(&mut a, turn);
    a.ai.set_toggle(ToolToggle::Write, true);
    let (_, request) = send(&mut a);
    assert!(!request.families.contains(Family::Write));
    assert!(request.families.contains(Family::Read));
}

// Spec (named loadout removed): the turn is refused, with a line, and nothing
// from the full menu is offered.
#[test]
fn missing_kit_refuses_turn() {
    let mut a = tools_app();
    all_on(&mut a);
    hold(&mut a, LoadoutRef::Named("reviewer".to_owned()));
    a.update(key('q'));
    let effects = a.update(plain(KeyCode::Enter));
    assert!(
        !effects.iter().any(|e| matches!(e, Effect::ChatSend { .. })),
        "{effects:?}"
    );
    assert!(
        lines(&a)
            .iter()
            .any(|l| l.contains("reviewer") && l.contains("not sent")),
        "{:?}",
        lines(&a)
    );
    let offered = a.offered_families(id2());
    assert!(!offered.contains(Family::Read) && !offered.contains(Family::Write));
    assert!(
        a.loadout_refusal(id2())
            .is_some_and(|l| l.contains("reviewer"))
    );
    // The same chat with caps written inline is not refused.
    let mut a = tools_app();
    hold(&mut a, read_only());
    assert_eq!(a.loadout_refusal(id2()), None);
    let (_, request) = send(&mut a);
    assert!(request.families.contains(Family::Read));
}

// Spec: `/write` and `/exec` are refused when the loadout leaves them out, and
// said so; a loadout that names them leaves the dialog alone.
#[test]
fn write_refused_r_loadout() {
    let mut a = tools_app();
    hold(&mut a, read_only());
    assert_eq!(submit(&mut a, "/write"), vec![]);
    assert!(!a.write_ask_pending(id2()));
    assert!(
        lines(&a).iter().any(|l| l.contains(R_LOADOUT)),
        "{:?}",
        lines(&a)
    );
    let mut a = tools_app();
    hold(&mut a, caps(json!({"families": ["read", "write"]})));
    assert_eq!(submit(&mut a, "/write"), vec![]);
    assert!(a.write_ask_pending(id2()), "{:?}", lines(&a));
}

#[test]
fn exec_github_grants_refused() {
    let mut a = tools_app();
    hold(&mut a, read_only());
    assert_eq!(submit(&mut a, "/exec"), vec![]);
    assert!(!a.write_ask_pending(id2()));
    assert!(lines(&a).iter().any(|l| l.contains(R_LOADOUT)));
    let effects = submit(&mut a, "/github");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::ProbeOrigin { .. }))
    );
    let said = lines(&a).iter().filter(|l| l.contains(R_LOADOUT)).count();
    assert_eq!(said, 2, "{:?}", lines(&a));
    // Naming them keeps both commands working.
    let mut a = tools_app();
    hold(&mut a, caps(json!({"families": ["exec", "github"]})));
    submit(&mut a, "/exec");
    assert!(a.write_ask_pending(id2()), "{:?}", lines(&a));
    let mut a = tools_app();
    hold(&mut a, caps(json!({"families": ["github"]})));
    let effects = submit(&mut a, "/github");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::ProbeOrigin { .. }))
    );
}

// Design 7: a resume and a folder change keep the loadout.
#[test]
fn loadout_survives_resume_and_folder_change() {
    let mut a = tools_app();
    all_on(&mut a);
    hold(&mut a, read_only());
    a.apply_folder(id2(), PathBuf::from("/tmp"));
    a.end_grants_for_resume(id2());
    assert_eq!(chat(&a, id2()).loadout(), Some(&read_only()));
    assert!(!a.offered_families(id2()).contains(Family::Write));
    assert!(a.offered_families(id2()).contains(Family::Search));
}

fn task_store(title: &str, loadout: Option<Saved>) -> Store {
    let mut st = store(&[title, "other"]);
    st.tasks[0].worktree = Some(TREE.to_owned());
    st.tasks[0].loadout = loadout;
    st
}

fn board(st: Store) -> App {
    found(launchable_with(st), &["claude"])
}

// Task 2.4: the saved loadout is applied at launch and recorded.
#[test]
fn saved_loadout_applied_at_launch() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    choose_chat(&mut a);
    let pane = a.focused();
    assert_eq!(chat(&a, pane).loadout(), Some(&read_only()));
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].launches[0].loadout, Some(read_only()));
    // A task with none launches with none.
    let mut a = board(task_store("a", None));
    choose_chat(&mut a);
    let pane = a.focused();
    assert_eq!(chat(&a, pane).loadout(), None);
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].launches[0].loadout, None);
}

// Design 8: a hand-written inline loadout is never overwritten by a launch.
#[test]
fn inline_saved_never_overwritten() {
    let saved = Some(Saved::Ref(caps(
        json!({"families": ["read"], "connectors": ["gsc"], "engine": "x"}),
    )));
    let mut a = board(task_store("a", saved.clone()));
    choose_chat(&mut a);
    let pane = a.focused();
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].loadout, saved);
    let back = encode(sent.tasks[0].loadout.as_ref().unwrap());
    assert_eq!(back["engine"], "x");
}

// A loadout this build cannot read refuses the launch with a notice, and the
// notice holds no task text.
#[test]
fn an_unreadable_loadout_refuses_the_launch_with_a_notice() {
    let raw = Saved::Unreadable(json!({"family": ["read"]}));
    let mut a = board(task_store("secret-token", Some(raw)));
    let effects = choose_chat(&mut a);
    assert_eq!(a.tab_count(), 1, "no pane opened");
    assert!(effects.is_empty(), "{effects:?}");
    let notice = a.notice().expect("a notice").to_owned();
    assert!(
        notice.contains("#1") && notice.contains("loadout"),
        "{notice}"
    );
    assert!(!notice.contains("secret-token"), "{notice}");
}

// Spec (refusal_notice_holds_no_task_text): a named loadout that is gone
// refuses the launch and names the loadout, not the task.
#[test]
fn refusal_notice_holds_no_task_text() {
    let named = Saved::Ref(LoadoutRef::Named("reviewer".to_owned()));
    let mut a = board(task_store("secret-token", Some(named)));
    choose_chat(&mut a);
    assert_eq!(a.tab_count(), 1);
    let notice = a.notice().expect("a notice").to_owned();
    assert!(
        notice.contains("reviewer") && !notice.contains("secret-token"),
        "{notice}"
    );
    let mut a = tools_app();
    hold(&mut a, LoadoutRef::Named("reviewer".to_owned()));
    let line = a.loadout_refusal(id2()).unwrap();
    assert!(!line.contains("secret-token") && line.contains("reviewer"));
}
