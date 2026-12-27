//! The text of a task reaches the chat launched for it: title and note go,
//! ready but never sent, into its empty input line when its loadout says
//! nothing about them.

use serde_json::json;

use super::loadout::{caps, task_store};
use super::run_pane::chat;
use super::tasks::{TREE, choose_chat, found, probed, reply};
use super::*;
use crate::core::{
    ai::{
        chat::folder::Verdict,
        loadout::{Saved, context::ContextReport},
        memory::local::port::TasksReply,
    },
    tasks::{
        TaskId,
        context::render_context,
        launch::{TaskGitCmd, TaskGitReply},
    },
};

const READY: &str = "tasks: #1: Enter opens its chat, then Enter starts it";

/// A board 120 columns wide, where a chat has room for its shell and the
/// launch says nothing of one.
fn board(st: crate::core::tasks::store::Store) -> App {
    let mut a = super::launched(120, 25);
    press(&mut a, "B");
    a.update(reply(PaneId::FIRST, TasksReply::Loaded(st)));
    a.take_dirty();
    found(a, &["claude"])
}

fn commands(effects: &[Effect]) -> Vec<TaskGitCmd> {
    let all = effects.iter().filter_map(|e| match e {
        Effect::TaskGit(cmd @ TaskGitCmd::Context { .. }) => Some(cmd.clone()),
        _ => None,
    });
    all.collect()
}

/// A chat launched for task #1 (`title`, `note`) with `loadout`.
fn launched(title: &str, note: &str, loadout: Option<Saved>) -> (App, PaneId, Vec<Effect>) {
    let mut st = task_store(title, loadout);
    st.tasks[0].note = note.to_owned();
    let mut a = board(st);
    choose_chat(&mut a);
    let pane = a.focused();
    let effects = probed(&mut a, pane, Verdict::Concrete);
    (a, pane, effects)
}

fn token_of(a: &App, pane: PaneId) -> u64 {
    a.context_asked.get(&pane).map_or(0, |asked| asked.1)
}

/// The answer of the git thread for `pane`: the block, as made from `title`
/// and `note`.
fn answer(a: &mut App, pane: PaneId, text: Option<&str>) -> Vec<Effect> {
    let token = token_of(a, pane);
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane,
        id: TaskId(1),
        token,
        made: Some((text.map(str::to_owned), ContextReport::default())),
    }))
}

fn block(title: &str, note: &str) -> String {
    render_context((TaskId(1), false), Some(title), Some(note), &[]).text
}

fn notice(a: &App) -> String {
    a.notice().unwrap_or_default().to_owned()
}

#[test]
fn a_chat_with_no_loadout_asks_for_the_title_and_the_note() {
    let (a, pane, effects) = launched("Add login", "mind the cap", None);
    let token = token_of(&a, pane);
    assert_eq!(
        commands(&effects),
        vec![TaskGitCmd::Context {
            pane,
            id: TaskId(1),
            root: TREE.to_owned(),
            folder: false,
            token,
            paths: vec![],
            title: Some("Add login".to_owned()),
            note: Some("mind the cap".to_owned()),
        }]
    );
}

#[test]
fn a_task_with_only_a_title_is_asked_for_too() {
    let (_, _, effects) = launched("Only a title", "", None);
    let cmds = commands(&effects);
    let [TaskGitCmd::Context { title, note, .. }] = cmds.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(title.as_deref(), Some("Only a title"));
    assert_eq!(note.as_deref(), Some(""));
}

#[test]
fn a_loadout_that_leaves_the_note_out_is_asked_for_nothing_new() {
    let saved = Saved::Ref(caps(json!({"families": ["read"]})));
    let (_, _, effects) = launched("Add login", "mind the cap", Some(saved));
    assert_eq!(commands(&effects), vec![]);
    // A loadout that asks for the note keeps its own block: no title.
    let saved = Saved::Ref(caps(json!({"note": true})));
    let (_, _, effects) = launched("Add login", "mind the cap", Some(saved));
    let cmds = commands(&effects);
    let [TaskGitCmd::Context { title, .. }] = cmds.as_slice() else {
        panic!("{effects:?}")
    };
    assert_eq!(title, &None);
}

#[test]
fn a_terminal_agent_is_asked_for_nothing() {
    let mut a = board(task_store("Add login", None));
    a.update_settled(key('a'));
    a.update_settled(key('j'));
    let enter = AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
    let effects = a.update_settled(enter);
    super::tasks::reread(&mut a, effects);
    let pane = a.focused();
    let output = AppEvent::Pty(pane, crate::core::pty::PtyEvent::Output(b"$ ".to_vec()));
    assert_eq!(commands(&a.update(output)), vec![]);
}

#[test]
fn the_text_is_ready_in_the_empty_input_line_and_never_sent() {
    let (mut a, pane, _) = launched("Add login", "mind the cap", None);
    let text = block("Add login", "mind the cap");
    assert_eq!(answer(&mut a, pane, Some(&text)), vec![]);
    assert_eq!(chat(&a, pane).composer().text(), text);
    assert!(chat(&a, pane).queued().is_empty());
    // The user's own line comes last and the cursor is at its end.
    assert!(text.ends_with("\nWork on task #1, described above."));
    let composer = chat(&a, pane).composer();
    assert_eq!(composer.cursor(), composer.text().chars().count());
    assert_eq!(notice(&a), READY);
    assert_eq!(chat(&a, pane).context(), None, "no loadout view to fill");
}

#[test]
fn a_long_note_goes_whole() {
    let note = "word ".repeat(200);
    let note = note.trim();
    let (mut a, pane, _) = launched("Add login", note, None);
    let text = block("Add login", note);
    answer(&mut a, pane, Some(&text));
    assert_eq!(chat(&a, pane).composer().text(), text);
}

#[test]
fn a_block_the_line_cannot_hold_is_not_left_cut() {
    let (mut a, pane, _) = launched("Add login", "n", None);
    answer(&mut a, pane, Some(&"x".repeat(8_500)));
    assert_eq!(chat(&a, pane).composer().text(), "");
    assert_eq!(
        notice(&a),
        "tasks: #1: the task text did not fit the input line; nothing was pasted"
    );
}

#[test]
fn a_draft_is_never_touched() {
    let (mut a, pane, _) = launched("Add login", "n", None);
    let paste = |a: &mut App| {
        let chat = a.panes.get_mut(&pane).and_then(PaneState::chat_mut);
        chat.expect("a chat").composer_mut().paste("my draft");
    };
    paste(&mut a);
    answer(&mut a, pane, Some(&block("Add login", "n")));
    assert_eq!(chat(&a, pane).composer().text(), "my draft");
    assert_eq!(
        notice(&a),
        "tasks: #1: the task text was not pasted: the input line has a draft"
    );
}

#[test]
fn a_chat_born_on_the_conversation_list_leaves_it_for_the_task_text() {
    let mut a = board(task_store("Add login", None));
    a.history = true;
    choose_chat(&mut a);
    let pane = a.focused();
    probed(&mut a, pane, Verdict::Concrete);
    assert!(a.list_open(pane), "the chat opens on the list");
    answer(&mut a, pane, Some(&block("Add login", "n")));
    assert!(!a.list_open(pane), "Enter would open another conversation");
    assert_eq!(notice(&a), READY);
    assert!(notice(&a).chars().count() <= 80);
}

#[test]
fn an_answer_for_another_chat_is_dropped() {
    let (mut a, pane, _) = launched("Add login", "n", None);
    let token = token_of(&a, pane) + 1;
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane,
        id: TaskId(1),
        token,
        made: Some((Some(block("Add login", "n")), ContextReport::default())),
    }));
    assert_eq!(chat(&a, pane).composer().text(), "");
    assert!(notice(&a).contains("dropped"), "{}", notice(&a));
}
