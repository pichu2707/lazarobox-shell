//! A task chat's loadout per turn (agent-loadouts P2, agent-tools: offered
//! families are the effective set): what a turn offers, what the grant
//! commands answer, what the workers get and what a launch records.

use std::path::PathBuf;

use serde_json::{Value, json};

use super::chat_live::{ask, plain};
use super::github_grant::{send, tools_app};
use super::orchestra_send::{orch_app, orchestrated, toggle};
use super::run_pane::chat;
use super::tasks::{
    TREE, at, choose_chat, found, launchable_with, loads, probed, reply, store, the_save,
};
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
        memory::local::port::{Failure, TasksReply},
        orchestra::Toolset,
        tools::registry::{Family, FamilySet},
    },
    tasks::store::Store,
};

use crate::app::loadout::R_LOADOUT;
use crate::core::tasks::{TaskId, launch::Choice};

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

// Design 7: a resume (through the store's reply) and a folder change keep the
// loadout, and the next turn is still narrowed.
#[test]
fn loadout_survives_resume_and_folder_change() {
    let mut a = super::chat_history::listing();
    a.ai.set_toggle(ToolToggle::Write, true);
    a.ai.set_toggle(ToolToggle::Search, true);
    let pane = super::chat_history::chat_id();
    let chat_loadout = |a: &App| chat(a, pane).loadout().cloned();
    a.panes
        .get_mut(&pane)
        .and_then(PaneState::chat_mut)
        .expect("a chat")
        .set_loadout(Some(read_only()));
    a.update(super::chat_history::resumed(pane, 30, "programmer"));
    assert!(chat(&a, pane).list().is_none(), "the resume happened");
    assert_eq!(chat_loadout(&a), Some(read_only()));
    assert!(!a.offered_families(pane).contains(Family::Write));
    a.apply_folder(pane, PathBuf::from("/tmp"));
    assert_eq!(chat_loadout(&a), Some(read_only()));
    assert!(a.offered_families(pane).contains(Family::Search));
    assert!(!a.offered_families(pane).contains(Family::Write));
}

/// Whether `effects` start probing a folder for a chat.
fn opens_a_chat(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|e| matches!(e, Effect::ProbeFolder { .. }))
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
        json!({"families": ["read"], "context": ["a.md"], "engine": "x"}),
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
    assert!(!opens_a_chat(&effects), "{effects:?}");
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

// Review: ORCH must not ignore the loadout for the read families. With
// `["search"]` or `[]` the coordinator reads nothing and the workers get no
// Read.
#[test]
fn orch_coordinator_and_workers_follow_the_loadout_for_read() {
    for value in [json!({"families": ["search"]}), json!({"families": []})] {
        let mut a = orch_app();
        toggle(&mut a);
        hold(&mut a, caps(value.clone()));
        let effects = ask(&mut a, "plan it");
        let (_, _, request, orch) = orchestrated(&effects).expect("an orchestrator turn");
        for out in [Family::Read, Family::PaneRead, Family::Pane] {
            assert!(!request.families.contains(out), "{value} {out:?}");
        }
        assert!(request.families.contains(Family::Orchestra), "{value}");
        for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Simple] {
            assert!(
                !toolset.capped(orch.ceiling).contains(Family::Read),
                "{value} {toolset:?}"
            );
        }
    }
    // With read in the loadout the coordinator keeps its reads (triangulation).
    let mut a = orch_app();
    toggle(&mut a);
    hold(&mut a, caps(json!({"families": ["read", "pane"]})));
    let effects = ask(&mut a, "plan it");
    let (_, _, request, orch) = orchestrated(&effects).expect("a turn");
    assert!(request.families.contains(Family::Read) && request.families.contains(Family::PaneRead));
    assert!(
        Toolset::ReadOnly
            .capped(orch.ceiling)
            .contains(Family::Read)
    );
    // No loadout: nothing changes.
    let mut a = orch_app();
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let (_, _, request, orch) = orchestrated(&effects).expect("a turn");
    assert!(request.families.contains(Family::Read) && request.families.contains(Family::PaneRead));
    assert!(
        Toolset::ReadOnly
            .capped(orch.ceiling)
            .contains(Family::Read)
    );
}

// Review W2: a connector filter does not exist yet (P3): a loadout with
// connectors does not launch a chat, and the notice says why.
#[test]
fn a_loadout_with_connectors_refuses_the_launch_until_they_are_applied() {
    for value in [
        json!({"connectors": ["gsc"]}),
        json!({"families": ["read"], "connectors": []}),
    ] {
        let saved = Some(Saved::Ref(caps(value.clone())));
        let mut a = board(task_store("secret-token", saved));
        let effects = choose_chat(&mut a);
        assert_eq!(a.tab_count(), 1, "{value}: no pane opened");
        assert!(!opens_a_chat(&effects), "{effects:?}");
        let notice = a.notice().expect("a notice").to_owned();
        assert!(
            notice.contains("#1") && notice.contains("connectors"),
            "{notice}"
        );
        assert!(
            notice.contains("not applied yet") && !notice.contains("secret-token"),
            "{notice}"
        );
    }
}

// Review W3: a terminal agent is not narrowed, and the launch says so.
#[test]
fn a_terminal_launch_of_a_task_with_a_loadout_says_it_is_not_applied() {
    let launch_claude = |saved: Option<Saved>| {
        let mut a = board(task_store("a", saved));
        a.update_settled(key('a'));
        a.update_settled(key('j'));
        let effects = a.update_settled(AppEvent::Key(KeyEvent::new(
            KeyCode::Enter,
            KeyModifiers::NONE,
        )));
        super::tasks::reread(&mut a, effects);
        a.notice().map(str::to_owned).unwrap_or_default()
    };
    let with = launch_claude(Some(Saved::Ref(read_only())));
    assert!(
        with.contains("this task's loadout is not applied to terminal agents"),
        "{with}"
    );
    assert!(with.contains("claude"), "{with}");
    let without = launch_claude(None);
    assert!(
        !without.contains("loadout") && without.contains("claude"),
        "{without}"
    );
}

// Review W4 (P2) and W2 (P4): the launch reads the file again, and a hand edit
// made while the picker was open is not what the picker showed: the launch is
// refused and the picker, opened again, launches on what is there.
#[test]
fn launch_reads_the_loadout_from_the_file_again() {
    let wide = Saved::Ref(caps(json!({"families": ["read", "search", "write"]})));
    let mut a = board(task_store("a", Some(wide)));
    a.update_settled(key('a'));
    let effects = a.update_settled(enter_key());
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    assert_eq!(a.tab_count(), 1, "nothing opens before the file is read");
    // The file was tightened by hand.
    let tight = Saved::Ref(read_only());
    let mut on_disk = task_store("a", Some(tight.clone()));
    on_disk.rev += 1;
    let after = a.update(reply(PaneId::FIRST, TasksReply::Loaded(on_disk)));
    assert_eq!(a.tab_count(), 1, "{after:?}");
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("task #1 changed; reopen the picker"),
        "{notice}"
    );
    // Opened again, the picker shows what is there and launches on it.
    a.update_settled(key('a'));
    assert!(
        picker_line(&a).contains("read, search"),
        "{}",
        picker_line(&a)
    );
    let effects = a.update_settled(enter_key());
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    let mut again = task_store("a", Some(tight));
    again.rev += 2;
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(again)));
    assert_eq!(a.tab_count(), 2);
    let pane = a.focused();
    assert_eq!(chat(&a, pane).loadout(), Some(&read_only()));
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].launches[0].loadout, Some(read_only()));
    // The file now holds one that cannot be read: refused, nothing opens.
    let mut a = board(task_store("a", None));
    a.update_settled(key('a'));
    let effects = a.update_settled(enter_key());
    assert_eq!(loads(&effects).len(), 1);
    let bad = task_store("a", Some(Saved::Unreadable(json!({"family": []}))));
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(bad)));
    assert_eq!(a.tab_count(), 1);
    assert!(
        a.notice().is_some_and(|n| n.contains("changed")),
        "{:?}",
        a.notice()
    );
}

/// A board where #1 holds `loadout` and waits on #2.
fn blocked_with(loadout: Saved) -> App {
    let mut st = task_store("a", Some(loadout));
    st.tasks[0].blocked_by.push(TaskId(2));
    board(st)
}

/// The file as a hand edit left it: #1 waits on #2 and holds `loadout`.
fn edited(loadout: Saved) -> Store {
    let mut st = task_store("a", Some(loadout));
    st.tasks[0].blocked_by.push(TaskId(2));
    st.rev += 1;
    st
}

// Task deps D2b and P4 together: a blocked task asks `y` first, then the
// launch goes on with the loadout the picker showed.
#[test]
fn a_blocked_task_asks_y_first_and_then_launches_with_its_loadout() {
    let mut a = blocked_with(Saved::Ref(read_only()));
    a.update_settled(key('a'));
    let effects = a.update_settled(enter_key());
    assert!(loads(&effects).is_empty(), "the question comes first");
    assert!(
        picker_line(&a).contains("#1 waits on #2"),
        "{}",
        picker_line(&a)
    );
    assert_eq!(a.tab_count(), 1);
    let effects = a.update_settled(key('y'));
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(edited(Saved::Ref(read_only()))),
    ));
    assert_eq!(a.tab_count(), 2);
    let pane = a.focused();
    assert_eq!(chat(&a, pane).loadout(), Some(&read_only()));
}

// Any other key cancels the question, and nothing is read or opened.
#[test]
fn a_blocked_task_with_a_loadout_cancels_on_another_key() {
    let mut a = blocked_with(Saved::Ref(read_only()));
    a.update_settled(key('a'));
    a.update_settled(enter_key());
    let effects = a.update_settled(key('x'));
    assert!(loads(&effects).is_empty(), "{effects:?}");
    assert_eq!(a.tab_count(), 1);
}

// After the `y`, a loadout edited by hand while the question was open is not
// what the picker showed: the launch is refused.
#[test]
fn a_blocked_launch_is_refused_when_the_loadout_changed_after_the_y() {
    let wide = Saved::Ref(caps(json!({"families": ["read", "search", "write"]})));
    let mut a = blocked_with(wide);
    a.update_settled(key('a'));
    a.update_settled(enter_key());
    let effects = a.update_settled(key('y'));
    assert_eq!(loads(&effects).len(), 1, "{effects:?}");
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(edited(Saved::Ref(read_only()))),
    ));
    assert_eq!(a.tab_count(), 1, "nothing opens");
    assert!(
        a.notice()
            .is_some_and(|n| n.contains("task #1 changed; reopen the picker")),
        "{:?}",
        a.notice()
    );
}

// Review W4: a read that fails refuses the launch, with a notice.
#[test]
fn a_failed_reread_refuses_the_launch() {
    let mut a = board(task_store("a", None));
    a.update_settled(key('a'));
    let effects = a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    assert_eq!(loads(&effects).len(), 1);
    let failed = TasksReply::Failed(Failure::Io("disk gone".to_owned()));
    a.update(reply(PaneId::FIRST, failed));
    assert_eq!(a.tab_count(), 1, "no chat opened");
    assert!(
        a.notice().is_some_and(|n| n.contains("disk gone")),
        "{:?}",
        a.notice()
    );
    // The board is not stuck: a launch can be tried again.
    a.update_settled(key('a'));
    assert!(a.board().is_some_and(|b| b.prompt(80).is_some()));
}

// Review S6: the GitHub hint never offers `/github` to a chat whose loadout
// leaves it out.
#[test]
fn the_github_hint_is_not_shown_when_the_loadout_leaves_github_out() {
    use crate::core::ai::tools::github::{GhRepo, slug_of};
    let probe = |a: &mut App| {
        let folder = chat(a, id2()).origin_cwd().expect("a folder").to_path_buf();
        let repo = GhRepo::Found(slug_of("https://github.com/o/r.git").unwrap());
        a.update(AppEvent::OriginProbed {
            pane: id2(),
            folder,
            dialog: false,
            repo,
        });
    };
    let mut a = tools_app();
    a.panes.get_mut(&id2()).unwrap().size.cols = 100;
    probe(&mut a);
    assert!(a.github_hint(id2()).is_some(), "without a loadout it shows");
    let mut a = tools_app();
    a.panes.get_mut(&id2()).unwrap().size.cols = 100;
    hold(&mut a, read_only());
    probe(&mut a);
    assert_eq!(a.github_hint(id2()), None);
    a.github_probed.remove(&id2());
    assert!(a.probe_hint(id2()).is_none());
    // A loadout that names github keeps the hint.
    let mut a = tools_app();
    a.panes.get_mut(&id2()).unwrap().size.cols = 100;
    hold(&mut a, caps(json!({"families": ["github"]})));
    probe(&mut a);
    assert!(a.github_hint(id2()).is_some());
}

// Review S7: the loadout alone decides what it leaves out; local-only is its
// own rule.
#[test]
fn leaves_out_looks_at_the_loadout_alone() {
    let mut a = tools_app();
    a.ai.set_local_only(true);
    hold(&mut a, caps(json!({"families": ["github", "read"]})));
    assert!(!a.loadout_leaves_out(id2(), Family::Github));
    assert!(a.loadout_leaves_out(id2(), Family::Write));
}

// Review S8: a summary of a chat whose named loadout is gone is refused with a
// notice, like a turn.
#[test]
fn the_summary_key_is_refused_when_the_named_loadout_is_gone() {
    let mut a = tools_app();
    hold(&mut a, LoadoutRef::Named("reviewer".to_owned()));
    let effects = a.chat_summary_key(id2());
    assert!(effects.is_empty(), "{effects:?}");
    assert!(
        a.notice().is_some_and(|n| n.contains("reviewer")),
        "{:?}",
        a.notice()
    );
}

fn enter_key() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

/// `a`, then Enter on the picker row `row` (0 chat, 1 first terminal agent):
/// the launch waits for the file to be read again.
fn start_launch(a: &mut App, row: usize) -> Vec<Effect> {
    a.update_settled(key('a'));
    for _ in 0..row {
        a.update_settled(key('j'));
    }
    a.update_settled(enter_key())
}

fn loaded(a: &mut App, st: Store) -> Vec<Effect> {
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(st)))
}

/// A store with one unreadable record besides `st`'s tasks.
fn with_skipped(st: Store) -> Store {
    let text = r#"{"version":1,"rev":7,"next_id":13,"tasks":[
        {"id":12,"title":"","note":"","state":"todo","created":1,"updated":1}]}"#;
    let mut out = crate::core::tasks::store::decode(text.as_bytes()).expect("a store");
    out.tasks = st.tasks;
    out
}

// Review W1: the read that decides a launch may find the task gone or its
// worktree not its own any more: nothing opens, and a notice says why.
#[test]
fn a_launch_refuses_when_the_reread_no_longer_has_the_task() {
    for row in [0, 1] {
        let mut a = board(task_store("secret-token", None));
        assert_eq!(loads(&start_launch(&mut a, row)).len(), 1);
        let mut gone = task_store("a", None);
        gone.tasks.remove(0);
        let effects = loaded(&mut a, gone);
        assert_eq!(a.tab_count(), 1, "row {row}: no pane opened");
        assert!(!opens_a_chat(&effects), "{effects:?}");
        let notice = a.notice().unwrap_or_default().to_owned();
        assert!(
            notice.contains("#1") && notice.contains("is gone") && notice.contains("no agent"),
            "{notice}"
        );
        assert!(!notice.contains("secret-token"), "{notice}");
        assert!(!a.launch_waiting(), "the board is free again");
    }
}

#[test]
fn a_launch_refuses_when_the_worktree_is_no_longer_the_tasks_own() {
    for other in [None, Some("/launch-task-2-b".to_owned())] {
        for row in [0, 1] {
            let mut a = board(task_store("a", None));
            start_launch(&mut a, row);
            let mut moved = task_store("a", None);
            moved.tasks[0].worktree = other.clone();
            let effects = loaded(&mut a, moved);
            assert_eq!(a.tab_count(), 1, "{other:?} row {row}: no pane opened");
            assert!(!opens_a_chat(&effects), "{effects:?}");
            let notice = a.notice().unwrap_or_default().to_owned();
            assert!(
                notice.contains("#1") && notice.contains("worktree changed"),
                "{notice}"
            );
        }
    }
}

// Review W3: the refusal of a launch and the line about unreadable records
// are both shown, never one over the other.
#[test]
fn a_refused_launch_keeps_the_skipped_records_line() {
    let unreadable = Saved::Unreadable(json!({"family": []}));
    let mut a = board(task_store("a", Some(unreadable)));
    start_launch(&mut a, 0);
    let mut bad = task_store("a", Some(Saved::Unreadable(json!({"family": []}))));
    bad.tasks[0].worktree = Some(TREE.to_owned());
    loaded(&mut a, with_skipped(bad));
    assert_eq!(a.tab_count(), 1);
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(notice.contains("cannot be read"), "{notice}");
    assert!(notice.contains("unreadable record(s)"), "{notice}");
    assert!(notice.contains(" · "), "{notice}");
}

#[test]
fn a_terminal_launch_keeps_the_not_applied_line_and_the_skipped_records_line() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    start_launch(&mut a, 1);
    let mut st = task_store("a", Some(Saved::Ref(read_only())));
    st.tasks[0].worktree = Some(TREE.to_owned());
    loaded(&mut a, with_skipped(st));
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("not applied to terminal agents"),
        "{notice}"
    );
    assert!(notice.contains("unreadable record(s)"), "{notice}");
}

// Review W4: only a load, a failure, no repo or a read-only file end the wait
// of a launch; any other answer leaves it for the load.
#[test]
fn another_answer_does_not_cancel_a_launch_that_waits_for_the_read() {
    let mut a = board(task_store("a", None));
    start_launch(&mut a, 0);
    let mut newer = task_store("a", None);
    newer.rev += 1;
    a.update(reply(PaneId::FIRST, TasksReply::Conflict(newer.clone())));
    assert_eq!(a.tab_count(), 1);
    let effects = loaded(&mut a, newer);
    assert_eq!(a.tab_count(), 2, "the load still launches: {effects:?}");
}

#[test]
fn every_end_of_the_read_clears_the_waiting_launch() {
    use crate::core::tasks::store::ReadOnly;
    for end in [
        TasksReply::Failed(Failure::Io("disk gone".to_owned())),
        TasksReply::ReadOnly(ReadOnly::Unreadable),
    ] {
        let mut a = board(task_store("a", None));
        start_launch(&mut a, 0);
        a.update(reply(PaneId::FIRST, end.clone()));
        assert_eq!(a.tab_count(), 1);
        // A later load of the same board launches nothing.
        let effects = loaded(&mut a, task_store("a", None));
        assert_eq!(a.tab_count(), 1, "{end:?}: {effects:?}");
    }
}

#[test]
fn a_launch_whose_read_never_comes_back_times_out_and_is_dropped() {
    let mut a = board(task_store("a", None));
    at(&mut a, 1_000, key('a'));
    let effects = a.update(enter_key());
    assert_eq!(loads(&effects).len(), 1);
    at(&mut a, 40_000, AppEvent::MemoryTick);
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("#1") && notice.contains("timed out"),
        "{notice}"
    );
    // The late read decides nothing.
    loaded(&mut a, task_store("a", None));
    assert_eq!(
        a.tab_count(),
        1,
        "the dropped launch does not open an agent"
    );
}

#[test]
fn closing_the_board_while_the_read_waits_drops_the_launch_with_a_notice() {
    let mut a = board(task_store("a", None));
    start_launch(&mut a, 0);
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Esc,
        KeyModifiers::NONE,
    )));
    assert!(a.board().is_none(), "Esc closes the board");
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("#1") && notice.contains("dropped"),
        "{notice}"
    );
    // A late read finds nobody waiting.
    loaded(&mut a, task_store("a", None));
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn a_second_pending_launch_is_refused_with_a_notice() {
    let mut a = board(task_store("a", None));
    start_launch(&mut a, 0);
    let effects = a.launch(TaskId(1), TREE.to_owned(), Choice::first(None));
    assert!(loads(&effects).is_empty(), "{effects:?}");
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(notice.contains("already waiting"), "{notice}");
}

// ---- P4: the picker and the tile ---------------------------------------------

fn picker_line(a: &App) -> String {
    a.board()
        .and_then(|b| b.prompt(120))
        .map(|p| p.0)
        .unwrap_or_default()
}

fn launch_row(a: &mut App, presses: &[char]) -> Vec<Effect> {
    for c in presses {
        a.update_settled(key(*c));
    }
    let effects = a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    super::tasks::reread(a, effects)
}

// The picker opens on the task's saved loadout and says what it holds.
#[test]
fn the_picker_shows_the_saved_loadout_and_p_turns_it_off_and_on() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    super::tasks::at(&mut a, 1_000, key('a'));
    assert!(
        picker_line(&a).contains("p: saved \u{b7} read, search"),
        "{}",
        picker_line(&a)
    );
    super::tasks::at(&mut a, 2_000, key('p'));
    assert!(picker_line(&a).contains("p: none"), "{}", picker_line(&a));
    super::tasks::at(&mut a, 3_000, key('p'));
    assert!(picker_line(&a).contains("p: saved"), "{}", picker_line(&a));
    // A held p never decides.
    super::tasks::at(&mut a, 3_030, repeat('p'));
    assert!(picker_line(&a).contains("p: saved"), "{}", picker_line(&a));
}

// Choosing none launches the chat with no loadout, whatever the task holds.
#[test]
fn choosing_none_launches_without_the_loadout() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    super::tasks::at(&mut a, 1_000, key('a'));
    super::tasks::at(&mut a, 2_000, key('p'));
    launch_row(&mut a, &[]);
    let pane = a.focused();
    assert_eq!(chat(&a, pane).loadout(), None);
    let sent = the_save(&probed(&mut a, pane, Verdict::Concrete));
    assert_eq!(sent.tasks[0].launches[0].loadout, None);
    // The stored loadout of the task stays.
    assert_eq!(sent.tasks[0].loadout, Some(Saved::Ref(read_only())));
}

// A task with nothing to pick says so and shows no segment of a loadout.
#[test]
fn p_without_a_saved_loadout_says_there_is_none_to_pick() {
    let mut a = board(task_store("a", None));
    a.update_settled(key('a'));
    assert!(picker_line(&a).contains("p: none"), "{}", picker_line(&a));
    a.update_settled(key('p'));
    assert!(
        a.notice().is_some_and(|n| n.contains("no other loadout")),
        "{:?}",
        a.notice()
    );
    assert!(picker_line(&a).contains("p: none"));
}

// A terminal row is not narrowed: the picker says so, and `p` does nothing there.
#[test]
fn the_terminal_row_says_the_loadout_is_not_applied() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    assert!(
        picker_line(&a).contains("not applied"),
        "{}",
        picker_line(&a)
    );
    a.update_settled(key('p'));
    assert!(
        a.notice().is_some_and(|n| n.contains("not applied")),
        "{:?}",
        a.notice()
    );
}

// An unreadable loadout shows as such, never as a summary.
#[test]
fn an_unreadable_loadout_shows_a_cross_in_the_picker() {
    let mut a = board(task_store(
        "a",
        Some(Saved::Unreadable(json!({"family": []}))),
    ));
    a.update_settled(key('a'));
    assert!(
        picker_line(&a).contains("p: saved \u{2717}"),
        "{}",
        picker_line(&a)
    );
}

/// The loadout chip of the tile of `pane` on the board.
fn chip_of(a: &App, pane: PaneId) -> Option<String> {
    let tiles = a.board_tiles();
    let tile = tiles.iter().find(|t| t.key.pane() == pane);
    tile.expect("a tile for the pane").loadout.clone()
}

// The tile of a chat launched with a loadout carries its chip, on the tile of
// that chat; one with none says so, and a terminal agent says `n/a`.
#[test]
fn the_tile_carries_the_loadout_chip() {
    let rw_ctx = caps(json!({"families": ["read", "write"], "context": ["a.md", "b.md"]}));
    let mut a = board(task_store("a", Some(Saved::Ref(rw_ctx))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    a.ai.set_toggle(ToolToggle::Write, true);
    assert_eq!(chip_of(&a, pane).as_deref(), Some("rw ctx 2"));
    // A read-only loadout is `ro`, whatever the menu allows.
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert_eq!(chip_of(&a, pane).as_deref(), Some("ro"));
    let mut a = board(task_store("a", None));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert_eq!(chip_of(&a, pane).as_deref(), Some("no loadout"));
}

#[test]
fn the_tile_of_a_terminal_agent_says_the_loadout_is_not_applicable() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    let effects = launch_row(&mut a, &['a', 'j']);
    let pane = super::tasks::spawns(&effects)[0].0;
    assert_eq!(chip_of(&a, pane).as_deref(), Some("n/a"));
}

// Review S2: a loadout that names no connectors leaves the user's active MCP
// servers on, and the chip says so.
#[test]
fn the_chip_says_mcp_when_a_user_server_is_active_and_none_is_named() {
    let toml = "[[ai.mcp.servers]]\nname = \"docs\"\ncommand = \"docs-server\"\n";
    let table: toml::Table = toml.parse().unwrap();
    let mut problems = Vec::new();
    let config = crate::core::ai::config::read_with_port_env(&table, &mut problems, None);
    assert!(problems.is_empty(), "{problems:?}");
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    a.ai = config;
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert_eq!(chip_of(&a, pane).as_deref(), Some("ro +mcp"));
}

// Review S2: the pane family shows on the chip.
#[test]
fn the_chip_says_pane_when_the_chat_may_drive_other_panes() {
    let with_pane = caps(json!({"families": ["read", "pane"]}));
    let mut a = board(task_store("a", Some(Saved::Ref(with_pane))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert_eq!(chip_of(&a, pane).as_deref(), Some("ro+pane"));
}

// Review W2: a task with no loadout when the picker opened must not launch on
// one that appeared meanwhile, and `p` to none is the only way to skip one.
#[test]
fn a_loadout_that_appears_after_the_picker_opened_refuses_the_launch() {
    let mut a = board(task_store("secret-token", None));
    a.update_settled(key('a'));
    let effects = a.update_settled(enter_key());
    assert_eq!(loads(&effects).len(), 1);
    let appeared = task_store("secret-token", Some(Saved::Ref(read_only())));
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(appeared)));
    assert_eq!(a.tab_count(), 1, "no chat without the loadout");
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("task #1 changed; reopen the picker"),
        "{notice}"
    );
    assert!(!notice.contains("secret-token"), "{notice}");
}

#[test]
fn a_loadout_that_changed_or_went_refuses_the_launch() {
    for after in [
        Some(Saved::Ref(caps(json!({"families": ["read"]})))),
        None,
        Some(Saved::Unreadable(json!({"family": []}))),
    ] {
        let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
        a.update_settled(key('a'));
        a.update_settled(enter_key());
        a.update(reply(
            PaneId::FIRST,
            TasksReply::Loaded(task_store("a", after.clone())),
        ));
        assert_eq!(a.tab_count(), 1, "{after:?}");
        assert!(
            a.notice().is_some_and(|n| n.contains("reopen the picker")),
            "{after:?}: {:?}",
            a.notice()
        );
    }
}

#[test]
fn an_explicit_none_skips_the_loadout_even_when_the_file_changed() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    a.update_settled(key('a'));
    a.update_settled(key('p'));
    a.update_settled(enter_key());
    let changed = task_store("a", Some(Saved::Unreadable(json!({"family": []}))));
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(changed)));
    assert_eq!(a.tab_count(), 2, "an explicit none launches");
    assert_eq!(chat(&a, a.focused()).loadout(), None);
}

#[test]
fn saved_chosen_again_still_follows_the_check() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    a.update_settled(key('a'));
    at(&mut a, 1_000, key('p'));
    at(&mut a, 2_000, key('p'));
    assert!(picker_line(&a).contains("p: saved"), "{}", picker_line(&a));
    a.update_settled(enter_key());
    let changed = task_store("a", None);
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(changed)));
    assert_eq!(a.tab_count(), 1);
    assert!(a.notice().is_some_and(|n| n.contains("reopen the picker")));
}

// Review S1: the none choice names what it gives, and says what it does to a
// task that holds a loadout.
#[test]
fn p_to_none_says_the_full_menu_and_that_the_task_keeps_its_loadout() {
    let mut a = board(task_store("secret-token", Some(Saved::Ref(read_only()))));
    a.update_settled(key('a'));
    a.update_settled(key('p'));
    assert!(
        picker_line(&a).contains("p: none (full menu)"),
        "{}",
        picker_line(&a)
    );
    let notice = a.notice().unwrap_or_default().to_owned();
    assert!(
        notice.contains("#1") && notice.contains("full menu") && notice.contains("keeps"),
        "{notice}"
    );
    assert!(!notice.contains("secret-token"), "{notice}");
}

// Review S5: no notice of the picker or the chip holds task text, connector
// names or paths of a loadout.
#[test]
fn the_picker_notices_and_chips_hold_no_task_text_names_or_paths() {
    let loadout = caps(json!({
        "families": ["read"], "connectors": ["secret-server"], "context": ["secret/path.md"]
    }));
    let mut a = board(task_store("secret-token", Some(Saved::Ref(loadout))));
    let mut seen = Vec::new();
    a.update_settled(key('a'));
    seen.push(picker_line(&a));
    for (ms, press) in [(1_000, 'p'), (2_000, 'p'), (3_000, 'j')] {
        at(&mut a, ms, key(press));
        seen.push(picker_line(&a));
        seen.extend(a.notice().map(str::to_owned));
    }
    // The terminal launch notice and the changed-loadout refusal.
    a.update_settled(enter_key());
    a.update(reply(
        PaneId::FIRST,
        TasksReply::Loaded(task_store("secret-token", None)),
    ));
    seen.extend(a.notice().map(str::to_owned));
    for line in seen {
        for secret in ["secret-token", "secret-server", "secret/path"] {
            assert!(!line.contains(secret), "{secret} in {line}");
        }
    }
}
// Task 4.1: `p` and `l` belong to no board key; the picker owns `p`.
#[test]
fn p_and_l_do_nothing_on_the_board() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    for (ms, c) in [(1_000, 'p'), (2_000, 'l')] {
        let effects = super::tasks::at(&mut a, ms, key(c));
        assert!(effects.is_empty(), "{c}: {effects:?}");
        assert_eq!(a.input(), InputMode::Tasks);
    }
}

// ---- P4b: the `l` view ---------------------------------------------------------

fn pick_tile(a: &mut App) {
    super::tasks::at(a, 40_000, key('\t'));
}

#[test]
fn l_opens_view_on_chat_tile() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert!(a.board().is_some(), "the board stays open after a launch");
    pick_tile(&mut a);
    super::tasks::at(&mut a, 41_000, key('l'));
    let view = a
        .board()
        .and_then(|b| b.loadout_view())
        .expect("the view opens");
    let write = view
        .iter()
        .find(|l| l.starts_with("write"))
        .expect("a write row");
    assert!(write.contains("off"), "{write}");
}

#[test]
fn l_on_unbound_row_notice() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    super::tasks::at(&mut a, 1_000, key('l'));
    assert!(a.board().and_then(|b| b.loadout_view()).is_none());
    assert!(
        a.notice().is_some_and(|n| n.contains("no chat")),
        "{:?}",
        a.notice()
    );
}

#[test]
fn any_key_closes() {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert!(a.board().is_some(), "the board stays open after a launch");
    pick_tile(&mut a);
    super::tasks::at(&mut a, 41_000, key('l'));
    assert!(a.board().and_then(|b| b.loadout_view()).is_some());
    super::tasks::at(&mut a, 42_000, key('x'));
    assert!(a.board().and_then(|b| b.loadout_view()).is_none());
    assert!(a.board().is_some(), "only the view closed");
}

fn view_screen(size: (u16, u16)) -> String {
    let mut a = board(task_store("a", Some(Saved::Ref(read_only()))));
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    pick_tile(&mut a);
    super::tasks::at(&mut a, 41_000, key('l'));
    a.update(AppEvent::Resize {
        cols: size.0,
        rows: size.1,
    });
    super::tiles::screen(&a, size).join("\n")
}

#[test]
fn view_80x24() {
    let text = view_screen((80, 24));
    assert!(text.contains("item"), "{text}");
    insta::assert_snapshot!(text);
}

#[test]
fn view_80x10_no_panic() {
    let text = view_screen((80, 10));
    assert!(text.lines().all(|l| l.chars().count() <= 80));
    insta::assert_snapshot!(text);
}
