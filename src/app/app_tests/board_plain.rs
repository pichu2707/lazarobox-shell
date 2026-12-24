//! The board of a folder with no repository: tasks are kept there, nothing is
//! asked of git and nothing on screen speaks of it.

use super::orchestra_toggle::screen_at;
use super::tasks::{TOO_BROAD, enter, git_cmds, own, prompt, refused, the_save};
use super::*;
use crate::core::{
    ai::memory::local::port::{LocalCmd, LocalReply, TasksReply},
    tasks::{TaskId, TaskState, store::Store},
};

const FOLDER: &str = "/home/ana/my-project";

pub(super) fn answer(seq: u64, reply: TasksReply) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq,
        repo: Some(FOLDER.into()),
        plain: true,
        other: None,
        reply,
    })
}

/// The first answer of a board opened in `dir` below HOME: its tasks are those
/// of `root`, and `other` is the folder that comes with them.
fn opened(dir: &str, root: &str, plain: bool, other: Option<&str>) -> App {
    let home = |dir: &str| PathBuf::from(format!("/home/ana/{dir}"));
    let mut a = launched(80, 25).with_env(Some("/bin/zsh"), Some("/home/ana".into()), home(dir));
    press(&mut a, "B");
    a.update(first(&a, home(root), plain, other.map(home)));
    a
}

fn first(a: &App, root: PathBuf, plain: bool, other: Option<PathBuf>) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: own(a),
        repo: Some(root),
        plain,
        other,
        reply: TasksReply::Loaded(super::tasks::store(&["a"])),
    })
}

/// A board opened in [`FOLDER`], or in `sub` of it, on `store`.
pub(super) fn plain(sub: &str, store: Store) -> App {
    let cwd = format!("{FOLDER}{sub}");
    let mut a = launched(120, 30).with_env(Some("/bin/zsh"), None, cwd.into());
    press(&mut a, "B");
    let loaded = answer(own(&a), TasksReply::Loaded(store));
    let effects = a.update(loaded);
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    a
}

/// What a plain folder never says or shows.
pub(super) fn no_git_words(a: &App) {
    let screen = screen_at(a, 120, 30);
    let said = format!("{screen}\n{}", a.notice().unwrap_or_default()).to_lowercase();
    for word in ["git", "repo", "worktree", "branch", "⎇"] {
        assert!(!said.contains(word), "`{word}`:\n{said}");
    }
}

/// #1, as a hand edit or a repository that is gone may have left it.
fn edited() -> Store {
    let mut store = super::tasks::store(&["a"]);
    let task = &mut store.tasks[0];
    task.worktree = Some("/home/ana/elsewhere-task-1-a".to_owned());
    task.branch = Some("task/1-a".to_owned());
    task.base = Some("main".to_owned());
    store
}

#[test]
fn a_task_is_created_in_a_plain_folder_with_no_question() {
    let mut a = plain("", Store::empty());
    no_git_words(&a);
    insta::assert_snapshot!("board_plain_empty", screen_at(&a, 80, 25));
    a.update(key('+'));
    assert!(prompt(&a).is_some_and(|p| p.starts_with("new task")));
    a.update(key('x'));
    let effects = a.update(enter());
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    // The save names the folder the tasks were read from.
    let root = effects.iter().find_map(|e| match e {
        Effect::LocalMemory(LocalCmd::TasksSave { root, .. }) => Some(root.clone()),
        _ => None,
    });
    assert_eq!(root, Some(FOLDER.into()));
    let saved = the_save(&effects);
    let seq = own(&a);
    a.update(answer(
        seq,
        TasksReply::Saved {
            store: saved,
            gitignore: None,
        },
    ));
    assert_eq!(a.board().unwrap().tasks().len(), 1);
    no_git_words(&a);
}

#[test]
fn a_board_found_above_shows_the_name_of_its_folder() {
    let a = plain("/src/deep", Store::empty());
    let screen = screen_at(&a, 80, 25);
    let head = screen.lines().find(|l| l.contains("Supervise")).unwrap();
    assert!(head.contains("Supervise · my-project · 0 tasks"), "{head}");
}

#[test]
fn a_board_of_a_folder_above_says_on_open_whose_it_is() {
    let mut a = opened("Documents/a", "Documents", true, Some("Documents/a"));
    let said = "tasks: this is the board of ~/Documents, above this folder";
    assert_eq!(a.notice(), Some(said));
    assert!(
        screen_at(&a, 80, 25).contains(said),
        "{}",
        screen_at(&a, 80, 25)
    );
    no_git_words(&a);
    // Once: a later read of the same board does not repeat it.
    a.update(key('j'));
    a.notice = None;
    a.update(first(
        &a,
        "/home/ana/Documents".into(),
        true,
        Some("/home/ana/Documents/a".into()),
    ));
    assert_eq!(a.notice(), None);
    // The folder of the board itself, and a repository, add nothing.
    for plain in [true, false] {
        assert_eq!(opened("Documents", "Documents", plain, None).notice(), None);
    }
}

#[test]
fn a_long_path_keeps_its_end_and_no_control_character() {
    let root = format!(
        "{}/client\u{1b}[31m-site",
        "very-long-folder-name/".repeat(4)
    );
    let a = opened(
        &format!("{root}/a"),
        &root,
        true,
        Some(&format!("{root}/a")),
    );
    let said = a.notice().unwrap_or_default();
    assert!(said.contains("-site, above this folder"), "{said}");
    assert!(said.contains('…') && !said.contains('\u{1b}'), "{said:?}");
    assert!(said.chars().count() <= 80, "{said}");
}

#[test]
fn a_repository_says_where_the_older_tasks_of_the_folder_are() {
    let a = opened("site/notes", "site", false, Some("site/notes"));
    let said = "tasks: older tasks are in ~/site/notes/.lzr/tasks.json";
    assert_eq!(a.notice(), Some(said));
}

#[test]
fn keys_about_a_copy_say_that_there_is_none() {
    let mut a = plain("", edited());
    for (c, said) in [
        (
            's',
            "tasks: nothing to set up: agents work in this folder itself; a launches one",
        ),
        (
            'c',
            "tasks: nothing to clean up: agents work in this folder itself",
        ),
        (
            'R',
            "tasks: nothing to check: what agents change is already here",
        ),
    ] {
        let_go();
        let effects = a.update(key(c));
        assert!(effects.is_empty(), "{c}: {effects:?}");
        assert_eq!((a.notice(), prompt(&a)), (Some(said), None), "{c}");
        no_git_words(&a);
    }
    let_go();
    a.update(key('Q'));
    assert!(a.notice().is_some_and(|n| n.contains("+ new")));
    no_git_words(&a);
}

#[test]
fn a_recorded_worktree_counts_for_nothing_in_a_plain_folder() {
    let mut a = plain("", edited());
    no_git_words(&a);
    // Done: no cleanup is offered and no branch is read.
    a.update(key('m'));
    let effects = a.update(key('4'));
    let saved = the_save(&effects);
    assert_eq!(saved.tasks[0].state, TaskState::Done);
    assert!(saved.tasks[0].worktree.is_some(), "the file keeps it");
    let seq = own(&a);
    let effects = a.update(answer(
        seq,
        TasksReply::Saved {
            store: saved,
            gitignore: None,
        },
    ));
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    assert_eq!(prompt(&a), None);
    // Its result is only the note.
    a.update(key('v'));
    let line = "result #1: none yet · e edits the note, Esc closes";
    assert_eq!(prompt(&a).as_deref(), Some(line));
    for c in ['u', 'w'] {
        assert!(a.update(key(c)).is_empty());
        no_git_words(&a);
    }
    a.update(esc());
    // And it can be deleted.
    a.update(key('d'));
    let effects = a.update(key('y'));
    assert!(the_save(&effects).tasks.is_empty());
}

#[test]
fn a_refused_folder_says_why_and_offers_no_key() {
    let mut a = launched(80, 25).with_env(Some("/bin/zsh"), None, "/home/ana".into());
    press(&mut a, "B");
    let seq = own(&a);
    let effects = a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq,
        repo: None,
        plain: false,
        other: None,
        reply: refused(),
    }));
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    assert_eq!((a.input(), a.notice()), (InputMode::Tasks, Some(TOO_BROAD)));
    insta::assert_snapshot!("board_plain_too_broad", screen_at(&a, 80, 25));
    for c in "+armdbsxcovlhR".chars() {
        let_go();
        a.update(key('Q'));
        let effects = a.update(key(c));
        assert!(effects.is_empty(), "{c}: {effects:?}");
        assert_eq!((prompt(&a), a.notice()), (None, Some(TOO_BROAD)), "{c}");
    }
}

#[test]
fn a_reread_names_the_folder_the_tasks_came_from() {
    let mut a = plain("/src", super::tasks::store(&["a"]));
    // Another board's save met the file: this one reads it again.
    let other = answer(0, TasksReply::Conflict(Store::empty()));
    let effects = a.update(other);
    let [LocalCmd::TasksLoad { cwd, root, .. }] = &super::tasks::loads(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(cwd, "/home/ana/my-project/src");
    assert_eq!(root.as_deref(), Some(Path::new(FOLDER)));
    assert_eq!(a.board().unwrap().tasks()[0].id, TaskId(1));
}
