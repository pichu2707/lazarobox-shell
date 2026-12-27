//! The board of a folder with no repository: tasks are kept there, nothing is
//! asked of git and nothing on screen speaks of it.

use super::orchestra_toggle::screen_at;
use super::tasks::{TOO_BROAD, enter, git_cmds, own, prompt, refused, the_save};
use super::*;
use crate::core::{
    ai::{
        chat::{
            Entry,
            folder::{Probed, Purpose, Verdict},
        },
        loadout::context::ContextReport,
        memory::local::port::{LocalCmd, LocalReply, TasksReply},
    },
    pty::PtyEvent,
    tasks::{
        TaskId, TaskState,
        launch::{TaskGitCmd, TaskGitReply},
        store::Store,
    },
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
        reply: TasksReply::Loaded(super::tasks::store(&["a", "b"])),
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

#[test]
fn a_folder_with_no_ids_left_says_so_as_a_folder() {
    let mut store = Store::empty();
    store.next_id = u32::MAX;
    let mut a = plain("", store);
    a.update(key('+'));
    a.update(key('x'));
    assert!(super::tasks::saves(&a.update(enter())).is_empty());
    assert_eq!(
        a.notice(),
        Some("tasks: no task ids are left in this folder")
    );
}

// ---- agents ----

/// `a`, Down `row` times and Enter on the selected task; the read of the file
/// a launch asks for is answered as the runtime would, `plain` or not.
fn choose(a: &mut App, row: usize) -> Vec<Effect> {
    a.update_settled(key('a'));
    for _ in 0..row {
        a.update_settled(key('j'));
    }
    let effects = a.update_settled(enter());
    reread(a, effects, true)
}

fn reread(a: &mut App, effects: Vec<Effect>, plain: bool) -> Vec<Effect> {
    let reads = super::tasks::loads(&effects);
    let [LocalCmd::TasksLoad { seq, root, .. }] = &reads[..] else {
        return effects;
    };
    assert_eq!(root.as_deref(), Some(Path::new(FOLDER)));
    let store = a.board().unwrap().store().cloned().unwrap();
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: *seq,
        repo: Some(FOLDER.into()),
        plain,
        other: None,
        reply: TasksReply::Loaded(store),
    }))
}

/// A board on #1 and #2 (both with what a hand edit left), `claude` found.
fn two() -> App {
    let mut store = super::tasks::store(&["a", "b"]);
    store.tasks[0] = edited().tasks.remove(0);
    super::tasks::found(plain("/src", store), &["claude"])
}

/// The folder of chat `pane` is accepted at `path`.
fn accept(a: &mut App, pane: PaneId, path: &str) -> Vec<Effect> {
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: Purpose::Open,
        result: Ok(Probed {
            path: path.into(),
            verdict: Verdict::Concrete,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }),
    })
}

/// The save that marks a launched task, answered as the disk would.
fn land(a: &mut App, effects: &[Effect]) {
    let saved = TasksReply::Saved {
        store: the_save(effects),
        gitignore: None,
    };
    let seq = own(a);
    a.update(answer(seq, saved));
}

/// A chat for the selected task, open and marked, with the board in front.
fn chat_at_work(a: &mut App) -> PaneId {
    choose(a, 0);
    let pane = a.focused();
    let effects = accept(a, pane, FOLDER);
    land(a, &effects);
    a.input = InputMode::Tasks;
    pane
}

fn probed_paths(effects: &[Effect]) -> Vec<PathBuf> {
    let paths = effects.iter().filter_map(|e| match e {
        Effect::ProbeFolder { path, .. } => Some(path.clone()),
        _ => None,
    });
    paths.collect()
}

#[test]
fn a_chat_opens_in_the_folder_itself_and_nothing_is_asked_of_git() {
    let mut a = two();
    let effects = choose(&mut a, 0);
    assert_eq!(prompt(&a), None, "no question");
    // Never the folder the file records, nor the one the board opened on.
    assert_eq!(probed_paths(&effects), [PathBuf::from(FOLDER)]);
    let shells = super::tasks::spawns(&effects);
    assert!(shells.iter().all(|(_, spec)| spec.cwd == Path::new(FOLDER)));
    assert!(git_cmds(&effects).is_empty(), "{effects:?}");
    let pane = a.focused();
    let effects = accept(&mut a, pane, FOLDER);
    // The one read of the launch is of the task's own text.
    let [TaskGitCmd::Context { root, folder, .. }] = &git_cmds(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!((root.as_str(), *folder), (FOLDER, true));
    let saved = the_save(&effects);
    assert_eq!(saved.tasks[0].state, TaskState::Doing);
    assert_eq!(saved.tasks[0].worktree, edited().tasks[0].worktree);
    land(&mut a, &effects);
    no_git_words(&a);
}

#[test]
fn a_folder_that_leads_elsewhere_opens_no_agent() {
    let mut a = two();
    choose(&mut a, 0);
    let pane = a.focused();
    let effects = accept(&mut a, pane, "/home/ana/other");
    assert!(super::tasks::saves(&effects).is_empty(), "{effects:?}");
    let line = "tasks: this folder is not where it was; no agent opened";
    assert_eq!(a.notice(), Some(line));
    assert!(a.pane(pane).is_none());
}

#[test]
fn a_folder_that_became_a_repository_opens_no_agent_in_place() {
    let mut a = two();
    a.update_settled(key('j'));
    a.update_settled(key('a'));
    let asked = a.update_settled(enter());
    let effects = reread(&mut a, asked, false);
    assert!(probed_paths(&effects).is_empty(), "{effects:?}");
    let said = "tasks: this folder is not where it was; no agent opened";
    assert_eq!(a.notice(), Some(said));
    assert_eq!(a.tab_count(), 1);
}

#[test]
fn a_second_chat_in_the_folder_is_told_and_not_asked() {
    let mut a = two();
    let one = chat_at_work(&mut a);
    a.update_settled(key('j'));
    let effects = choose(&mut a, 0);
    let two = effects.iter().find_map(|e| match e {
        Effect::ProbeFolder { pane, .. } => Some(*pane),
        _ => None,
    });
    let two = two.unwrap();
    assert_ne!(one, two);
    assert_eq!(prompt(&a), None, "no question between two chats");
    let effects = accept(&mut a, two, FOLDER);
    // Short: the bar shares its row with the chat that answers.
    let told = "tasks: shares files with #1's chat";
    assert!(
        a.notice().is_some_and(|n| n.contains(told)),
        "{:?}",
        a.notice()
    );
    // Whole in the chat itself, beside the board, however narrow the bar.
    let screen = screen_at(&a, 120, 30);
    let words: Vec<&str> = screen.split([' ', '\n', '│']).collect();
    let line = "#1's chat works on these files too: both can change them.";
    let chat = a.panes[&two].chat_state().unwrap();
    let said = |e: &Entry| matches!(e, Entry::System(l) if l == line);
    assert!(chat.entries().iter().any(said), "{screen}");
    assert!(line.split(' ').all(|w| words.contains(&w)), "{screen}");
    // The answer about the task's text does not wipe it.
    let [TaskGitCmd::Context { token, .. }] = &git_cmds(&effects)[..] else {
        panic!("{effects:?}");
    };
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane: two,
        id: TaskId(2),
        token: *token,
        made: Some((Some("text".to_owned()), ContextReport::default())),
    }));
    let notice = a.notice().unwrap();
    assert!(
        notice.starts_with(told) && notice.contains("#2: "),
        "{notice}"
    );
    no_git_words(&a);
    // Each has a tab of its own with its own shell.
    assert_eq!(a.tab_count(), 3);
    assert_eq!(a.task_shells.len(), 2);
}

#[test]
fn a_terminal_agent_on_either_side_is_asked_about_once() {
    // A terminal agent where a chat works.
    let mut a = two();
    chat_at_work(&mut a);
    a.update_settled(key('j'));
    let effects = choose(&mut a, 1);
    assert!(super::tasks::spawns(&effects).is_empty(), "{effects:?}");
    let line = "#1's chat works on these files too; y launches, other keys cancel · they can overwrite each other's files";
    assert_eq!(prompt(&a).as_deref(), Some(line));
    no_git_words(&a);
    a.update_settled(key('x'));
    assert_eq!(
        a.notice(),
        Some("tasks: launch cancelled; nothing was started")
    );
    choose(&mut a, 1);
    let effects = a.update_settled(key('y'));
    let effects = reread(&mut a, effects, true);
    let [(claude, spec)] = &super::tasks::spawns(&effects)[..] else {
        panic!("{effects:?}");
    };
    assert_eq!(spec.cwd, Path::new(FOLDER));
    // And a chat where a terminal agent works.
    a.input = InputMode::Tasks;
    let effects = super::tasks::first_output(&mut a, *claude);
    land(&mut a, &effects);
    super::tasks::close_board_if_open(&mut a);
    let mut a = reopened(a);
    choose(&mut a, 0);
    let line = prompt(&a).unwrap_or_default();
    assert!(
        line.starts_with("#1's chat, #2's claude work on these files too; y"),
        "{line}"
    );
}

/// The board opened again on the same tasks, `claude` found.
fn reopened(mut a: App) -> App {
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(
        seq,
        TasksReply::Loaded(super::tasks::store(&["a", "b"])),
    ));
    super::tasks::found(a, &["claude"])
}

#[test]
fn an_agent_that_ended_or_works_elsewhere_asks_nothing() {
    let mut a = two();
    let effects = choose(&mut a, 1);
    let pane = super::tasks::spawns(&effects)[0].0;
    // The same program in another folder.
    let links = a.task_links.values().next().unwrap().clone();
    a.task_links.clear();
    a.task_links.insert(task_key(1), links);
    a.update(AppEvent::Pty(pane, PtyEvent::Output(b"x".to_vec())));
    let mut a = {
        super::tasks::close_board_if_open(&mut a);
        reopened(a)
    };
    choose(&mut a, 0);
    assert_eq!(prompt(&a), None);
}

#[test]
fn a_hand_over_with_nothing_to_hand_says_how_to_write_a_result() {
    let mut store = super::tasks::store(&["a", "b"]);
    store.tasks[0].state = TaskState::Done;
    store.tasks[1].blocked_by = vec![TaskId(1)];
    let mut a = super::tasks::found(plain("", store), &["claude"]);
    a.update_settled(key('j'));
    choose(&mut a, 0);
    let pane = *a.task_links[&crate::core::tasks::launch::TaskKey {
        repo: FOLDER.into(),
        id: TaskId(2),
    }]
        .iter()
        .map(|l| match l {
            crate::core::tasks::launch::Link::Chat(p) => p,
            other => panic!("{other:?}"),
        })
        .next()
        .unwrap();
    let effects = accept(&mut a, pane, FOLDER);
    land(&mut a, &effects);
    a.input = InputMode::Tasks;
    a.update_settled(AppEvent::Key(KeyEvent::new(
        KeyCode::Tab,
        KeyModifiers::NONE,
    )));
    a.update_settled(key('h'));
    let line = "tasks: #2's blockers have no result yet; v then e writes one";
    assert_eq!(a.notice(), Some(line));
}

#[test]
fn a_context_that_was_not_read_is_said_in_plain_words() {
    let mut a = two();
    choose(&mut a, 0);
    let pane = a.focused();
    accept(&mut a, pane, FOLDER);
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane,
        id: TaskId(1),
        token: 1,
        made: None,
    }));
    assert!(a.notice().is_some_and(|n| n.contains("were not read")));
    no_git_words(&a);
}

#[test]
fn the_overlap_comes_before_what_else_the_launch_says() {
    // Too narrow for a shell beside the chat, which is said too.
    let mut a = two();
    chat_at_work(&mut a);
    a.update(AppEvent::Resize { cols: 90, rows: 30 });
    a.update_settled(key('j'));
    choose(&mut a, 0);
    let notice = a.notice().unwrap_or_default();
    let shell = "no room for a shell beside the chat; it opened alone";
    assert_eq!(
        notice,
        format!("tasks: shares files with #1's chat \u{b7} {shell}")
    );
}

const DOCS: &str = "/home/ana/Documents";
const WIDE: &str = "agents work in all of ~/Documents; y launches, other keys cancel";

/// The board of `~/Documents`, opened below it, with `claude` found.
fn wide() -> App {
    let a = opened("Documents/a", "Documents", true, Some("Documents/a"));
    super::tasks::found(a, &["claude"])
}

/// Presses `a`, goes `row` rows down and presses Enter.
fn pick(a: &mut App, row: usize) -> Vec<Effect> {
    a.update_settled(key('a'));
    for _ in 0..row {
        a.update_settled(key('j'));
    }
    a.update_settled(enter())
}

/// Answers the read of a launch, if `effects` ask for it: whether they do.
fn launched_in_docs(a: &mut App, effects: &[Effect]) -> bool {
    launched_for(a, effects, Some(format!("{DOCS}/a").into()))
}

/// The same for a board opened in `~/Documents` itself.
fn launched_at_docs(a: &mut App, effects: &[Effect]) -> bool {
    launched_for(a, effects, None)
}

fn launched_for(a: &mut App, effects: &[Effect], other: Option<PathBuf>) -> bool {
    let reads = super::tasks::loads(effects);
    let [LocalCmd::TasksLoad { seq, .. }] = &reads[..] else {
        return false;
    };
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: *seq,
        repo: Some(DOCS.into()),
        plain: true,
        other,
        reply: TasksReply::Loaded(super::tasks::store(&["a", "b"])),
    }));
    a.input = InputMode::Tasks;
    true
}

#[test]
fn the_picker_shows_the_folder_when_it_is_not_the_opened_one() {
    for (row, picked) in [(0, "[lazarobox chat]"), (1, "[claude]")] {
        let mut a = wide();
        a.update_settled(key('a'));
        (0..row).for_each(|_| drop(a.update_settled(key('j'))));
        let screen = screen_at(&a, 80, 25);
        assert!(screen.contains("in ~/Documents \u{b7} "), "{screen}");
        assert!(screen.contains(picked), "{screen}");
        no_git_words(&a);
        // Too narrow for both: the picker keeps its own words.
        let narrow = screen_at(&a, 48, 25);
        assert!(narrow.contains(picked), "{narrow}");
        assert!(!narrow.contains("in ~/Documents"), "{narrow}");
    }
    let mut a = opened("Documents", "Documents", true, None);
    a.update_settled(key('a'));
    assert!(!prompt(&a).unwrap().contains("~/Documents"));
}

#[test]
fn the_first_launch_in_a_wider_folder_asks_once_per_board() {
    let mut a = wide();
    let effects = pick(&mut a, 0);
    assert!(!launched_in_docs(&mut a, &effects), "{effects:?}");
    let screen = screen_at(&a, 80, 25);
    assert!(screen.contains(WIDE), "{screen}");
    no_git_words(&a);
    // Any other key cancels, and the next launch asks again.
    let_go();
    assert!(a.update_settled(enter()).is_empty());
    assert!(a.notice().unwrap().contains("launch cancelled"));
    pick(&mut a, 0);
    // A held `y` is no answer.
    a.update(super::chat_live::repeat(
        KeyCode::Char('y'),
        KeyModifiers::NONE,
    ));
    assert!(prompt(&a).unwrap().starts_with(WIDE));
    let_go();
    let effects = a.update_settled(key('y'));
    assert!(launched_in_docs(&mut a, &effects), "{effects:?}");
    // Its folder is taken and the task marked.
    let chat = a.focused();
    let marked = accept(&mut a, chat, DOCS);
    let store = the_save(&marked);
    let docs = || PathBuf::from(DOCS);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: own(&a),
        repo: Some(docs()),
        plain: true,
        other: Some(docs().join("a")),
        reply: TasksReply::Saved {
            store,
            gitignore: None,
        },
    }));
    a.input = InputMode::Tasks;
    // Answered: another launch of this board asks nothing about it.
    a.update_settled(key('j'));
    let effects = pick(&mut a, 0);
    assert!(
        launched_in_docs(&mut a, &effects),
        "{:?} {:?} {:?}",
        prompt(&a),
        a.notice(),
        effects
    );
    // A board opened again asks again.
    super::tasks::close_board_if_open(&mut a);
    press(&mut a, "B");
    a.update(first(&a, docs(), true, Some(docs().join("a"))));
    pick(&mut a, 0);
    assert!(prompt(&a).unwrap().starts_with(WIDE));
}

#[test]
fn the_overlap_is_asked_after_the_folder() {
    let mut a = wide();
    pick(&mut a, 0);
    let effects = a.update_settled(key('y'));
    assert!(launched_in_docs(&mut a, &effects));
    super::tasks::close_board_if_open(&mut a);
    press(&mut a, "B");
    let docs = || PathBuf::from(DOCS);
    a.update(first(&a, docs(), true, Some(docs().join("a"))));
    let mut a = super::tasks::found(a, &["claude"]);
    a.update_settled(key('j'));
    pick(&mut a, 1);
    assert!(prompt(&a).unwrap().starts_with(WIDE));
    assert!(super::tasks::loads(&a.update_settled(key('y'))).is_empty());
    let overlap = "#1's chat works on these files too; y launches, other keys cancel";
    let screen = screen_at(&a, 80, 25);
    assert!(screen.contains(overlap), "{screen}");
    pass(800);
    let effects = a.update_settled(key('y'));
    assert!(launched_in_docs(&mut a, &effects));
}

#[test]
fn the_folder_of_the_board_itself_is_not_asked_about() {
    let mut a = opened("Documents", "Documents", true, None);
    let effects = pick(&mut a, 0);
    assert!(launched_at_docs(&mut a, &effects));
}

/// What a terminal `cols` wide shows.
fn sized(a: &mut App, cols: u16) -> String {
    a.update(AppEvent::Resize { cols, rows: 25 });
    screen_at(a, cols, 25)
}

fn pass(ms: u64) {
    NOW_MS.with(|n| n.set(n.get() + ms));
}

/// The answer to a read of the board of `~/Documents` opened in `a` below it.
fn docs_loaded(a: &App, plain: bool, store: Store) -> AppEvent {
    AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: own(a),
        repo: Some(DOCS.into()),
        plain,
        other: plain.then(|| format!("{DOCS}/a").into()),
        reply: TasksReply::Loaded(store),
    })
}

#[test]
fn the_chat_of_a_wider_folder_asks_like_a_launch() {
    let line = "the chat works in all of ~/Documents; y opens it, other keys cancel";
    let mut a = wide();
    let panes = a.panes.len();
    a.update_settled(key('o'));
    assert_eq!(a.panes.len(), panes, "nothing opens yet");
    let screen = screen_at(&a, 80, 25);
    assert!(screen.contains(line), "{screen}");
    no_git_words(&a);
    a.update_settled(enter());
    assert_eq!((a.panes.len(), prompt(&a)), (panes, None));
    assert!(a.notice().unwrap().contains("nothing was started"));
    a.update_settled(key('o'));
    let_go();
    a.update_settled(key('y'));
    assert_eq!(
        a.panes.len(),
        panes + 1,
        "{:?} {:?}",
        prompt(&a),
        a.notice()
    );
    assert!(a.chat_has_keys());
    // Answered for the board: a launch does not ask again.
    a.input = InputMode::Tasks;
    let effects = pick(&mut a, 0);
    assert!(launched_in_docs(&mut a, &effects), "{:?}", prompt(&a));
    // The folder of the board itself: nothing to ask.
    let mut a = opened("Documents", "Documents", true, None);
    a.update_settled(key('o'));
    assert!(a.chat_has_keys());
}

/// `y` pressed and kept down: the first repeat comes `first` ms later and the
/// rest every `every` ms, all as new presses. Nothing may be launched.
fn hold_y(a: &mut App, first: u64, every: u64) {
    pass(1_000);
    a.update(key('y'));
    pass(first);
    for _ in 0..60 {
        let effects = a.update(key('y'));
        assert!(super::tasks::loads(&effects).is_empty(), "{first} {every}");
        pass(every);
    }
}

#[test]
fn a_held_y_never_answers_the_question_that_follows() {
    for (first, every) in [(250, 33), (400, 33), (600, 33), (600, 150)] {
        // `claude` works on #1, and #2 waits on #1.
        let mut a = wide();
        pick(&mut a, 1);
        let effects = a.update_settled(key('y'));
        assert!(launched_in_docs(&mut a, &effects));
        super::tasks::close_board_if_open(&mut a);
        press(&mut a, "B");
        let mut store = super::tasks::store(&["a", "b"]);
        store.tasks[1].blocked_by = vec![TaskId(1)];
        a.update(docs_loaded(&a, true, store));
        let mut a = super::tasks::found(a, &["claude"]);
        a.update_settled(key('j'));
        pick(&mut a, 0);
        let early = prompt(&a).unwrap();
        hold_y(&mut a, first, every);
        assert_ne!(prompt(&a), Some(early));
        assert!(prompt(&a).unwrap().starts_with(WIDE), "{:?}", prompt(&a));
        assert_eq!(a.notice(), Some(crate::app::run::JUST_OPENED));
        hold_y(&mut a, first, every);
        let overlap = "#1's claude works on these files too; y launches";
        assert!(prompt(&a).unwrap().starts_with(overlap), "{:?}", prompt(&a));
        assert_eq!(a.notice(), Some(crate::app::run::JUST_OPENED));
        // Let go: one deliberate press answers.
        pass(1_000);
        let effects = a.update_settled(key('y'));
        assert!(launched_in_docs(&mut a, &effects));
    }
}

#[test]
fn a_question_after_another_can_be_cancelled_at_once() {
    let mut a = wide();
    pick(&mut a, 1);
    let effects = a.update_settled(key('y'));
    assert!(launched_in_docs(&mut a, &effects));
    super::tasks::close_board_if_open(&mut a);
    press(&mut a, "B");
    a.update(docs_loaded(&a, true, super::tasks::store(&["a", "b"])));
    a.update_settled(key('j'));
    pick(&mut a, 0);
    a.update_settled(key('y'));
    a.update_settled(code(KeyCode::Esc));
    assert_eq!(prompt(&a), None);
    assert!(a.notice().unwrap().contains("launch cancelled"));
}

#[test]
fn the_question_shows_the_whole_path_when_the_width_allows_it() {
    let deep = "Documents/clients/north/website-2026/content";
    let whole = format!("~/{deep}");
    let mut a = opened(&format!("{deep}/a"), deep, true, Some(&format!("{deep}/a")));
    a.update_settled(key('a'));
    let screen = sized(&mut a, 120);
    assert!(screen.contains(&format!("in {whole} \u{b7} ")), "{screen}");
    a.update_settled(enter());
    for width in [80, 100, 120, 200] {
        let screen = sized(&mut a, width);
        assert!(screen.contains(&whole), "{width}\n{screen}");
        assert!(screen.contains("y launches"), "{width}\n{screen}");
    }
    // Only one that cannot fit is cut, at its start.
    let screen = sized(&mut a, 60);
    assert!(screen.contains("content ("), "{screen}");
    assert!(screen.contains("chars hidden)? y launches"), "{screen}");
    assert!(screen.contains("all of \u{2026}"), "{screen}");
}

#[test]
fn a_repository_that_is_gone_while_the_board_is_open_asks_too() {
    let mut a = opened("Documents/a", "Documents", false, None);
    a.update(docs_loaded(&a, true, super::tasks::store(&["a", "b"])));
    let said = "tasks: this is the board of ~/Documents, above this folder";
    assert_eq!(a.notice(), Some(said));
    let effects = pick(&mut a, 0);
    assert!(super::tasks::loads(&effects).is_empty());
    assert!(prompt(&a).unwrap().starts_with(WIDE));
    // Answered once; the same folder in a later answer keeps that.
    let effects = a.update_settled(key('y'));
    assert!(launched_in_docs(&mut a, &effects));
    a.update(docs_loaded(&a, true, super::tasks::store(&["a", "b"])));
    a.update_settled(key('o'));
    assert!(a.chat_has_keys(), "{:?}", prompt(&a));
}

#[test]
fn agents_of_a_board_below_or_above_are_named_with_its_folder() {
    for (repo, named) in [
        (
            "/home/ana/Documents",
            Some("#1's chat works on these files too; y"),
        ),
        (
            "/home/ana/Documents/a",
            Some("#1's chat (a) works on these files too; y"),
        ),
        (
            "/home/ana",
            Some("#1's chat (ana) works on these files too; y"),
        ),
        ("/home/ana/Documents-old", None),
        ("/home/ana/other", None),
    ] {
        let a = opened("Documents", "Documents", true, None);
        let mut a = super::tasks::found(a, &["claude"]);
        let effects = pick(&mut a, 0);
        assert!(launched_at_docs(&mut a, &effects));
        let (mut elsewhere, links) = a.task_links.drain().next().unwrap();
        elsewhere.repo = repo.into();
        a.task_links.insert(elsewhere, links);
        super::tasks::close_board_if_open(&mut a);
        press(&mut a, "B");
        a.update(first(&a, DOCS.into(), true, None));
        let mut a = super::tasks::found(a, &["claude"]);
        pick(&mut a, 1);
        let asked = prompt(&a);
        match named {
            Some(named) => assert!(asked.as_ref().unwrap().starts_with(named), "{asked:?}"),
            None => assert_eq!(asked, None, "{repo}"),
        }
    }
}

/// Agents of folders with long names: what to press is seen at 80 columns and
/// all of it, with who works there, at 120.
#[test]
fn the_overlap_question_keeps_its_keys_in_sight() {
    let long = "website-2026-content-for-the-north";
    for (repo, agents, at_80, at_120) in [
        (
            "/home/ana".to_owned(),
            1,
            "#1's chat (ana) works on these files too; y launches",
            "other keys cancel \u{b7} they can overwrite each other's files",
        ),
        (
            format!("{DOCS}/{long}"),
            1,
            ") works on these files too; y launches",
            "other keys cancel",
        ),
        (
            format!("{DOCS}/{long}"),
            3,
            ", 2 more work on these files too; y launches",
            "other keys cancel",
        ),
    ] {
        let a = opened("Documents", "Documents", true, None);
        let mut a = super::tasks::found(a, &["claude"]);
        let effects = pick(&mut a, 0);
        assert!(launched_at_docs(&mut a, &effects));
        let (mut elsewhere, links) = a.task_links.drain().next().unwrap();
        elsewhere.repo = repo.into();
        for id in 1..=agents {
            elsewhere.id = TaskId(id);
            a.task_links.insert(elsewhere.clone(), links.clone());
        }
        super::tasks::close_board_if_open(&mut a);
        press(&mut a, "B");
        a.update(first(&a, DOCS.into(), true, None));
        let mut a = super::tasks::found(a, &["claude"]);
        pick(&mut a, 1);
        let screen = sized(&mut a, 80);
        assert!(screen.contains(at_80), "{screen}");
        let screen = sized(&mut a, 120);
        assert!(screen.contains("#1's chat ("), "{screen}");
        assert!(screen.contains(at_120), "{screen}");
    }
}

/// Two agents are named up to the last column of 80, and one past it.
#[test]
fn the_longest_overlap_question_with_two_names_fits_80_columns() {
    for (second, asked) in [
        (
            "north-web",
            "#1's chat (south-web), #2's chat (north-web) work on these files too; y launches",
        ),
        (
            "north-webs",
            "#1's chat (south-web), 1 more work on these files too; y launches",
        ),
    ] {
        let a = opened("Documents", "Documents", true, None);
        let mut a = super::tasks::found(a, &["claude"]);
        let effects = pick(&mut a, 0);
        assert!(launched_at_docs(&mut a, &effects));
        let (mut key, links) = a.task_links.drain().next().unwrap();
        for (id, dir) in [(1, "south-web"), (2, second)] {
            (key.id, key.repo) = (TaskId(id), format!("{DOCS}/{dir}").into());
            a.task_links.insert(key.clone(), links.clone());
        }
        super::tasks::close_board_if_open(&mut a);
        press(&mut a, "B");
        a.update(first(&a, DOCS.into(), true, None));
        let mut a = super::tasks::found(a, &["claude"]);
        pick(&mut a, 1);
        assert!(prompt(&a).unwrap().starts_with(asked), "{:?}", prompt(&a));
        assert!(second != "north-web" || asked.len() == 80);
        let screen = sized(&mut a, 80);
        assert!(screen.lines().any(|l| l.contains(asked)), "{screen}");
    }
}

/// The board of the repository `~/Documents`, opened in `a` below it.
fn repository_above(worktree: Option<&str>) -> App {
    let mut store = super::tasks::store(&["a", "b"]);
    store.tasks[0].worktree = worktree.map(str::to_owned);
    let mut a = opened("Documents/a", "Documents", false, None);
    a.update(docs_loaded(&a, false, store));
    a
}

/// No agent opened, it was said, and the next launch asks about the folder.
fn refused_then_asked(a: &mut App, panes: usize) {
    assert_eq!(a.panes.len(), panes);
    let said = a.notice().unwrap_or_default();
    assert!(
        said.contains("this folder is not where it was; no agent opened"),
        "{said}"
    );
    pick(a, 0);
    assert!(prompt(a).unwrap().starts_with(WIDE), "{:?}", prompt(a));
}

#[test]
fn a_repository_gone_before_its_worktree_is_saved_opens_no_agent_above() {
    let mut a = repository_above(None);
    let panes = a.panes.len();
    pick(&mut a, 0);
    assert!(prompt(&a).unwrap().starts_with("worktree for #1?"));
    let effects = a.update_settled(key('y'));
    let [TaskGitCmd::Add { .. }] = &git_cmds(&effects)[..] else {
        panic!("{effects:?}");
    };
    let seq = own(&a);
    let effects = a.update(AppEvent::TaskGit(TaskGitReply::Added {
        seq,
        id: TaskId(1),
        branch: "task/1-a".to_owned(),
        path: format!("{DOCS}-task-1-a"),
        base: "origin/main".to_owned(),
        start: "abc123".to_owned(),
        stacked_on: None,
    }));
    let store = the_save(&effects);
    assert!(store.tasks[0].worktree.is_some());
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        pane: PaneId::FIRST,
        seq: own(&a),
        repo: Some(DOCS.into()),
        plain: true,
        other: Some(format!("{DOCS}/a").into()),
        reply: TasksReply::Saved {
            store,
            gitignore: None,
        },
    }));
    refused_then_asked(&mut a, panes);
}

#[test]
fn a_worktree_edited_to_the_folder_above_opens_no_agent_there() {
    let mut a = repository_above(Some(DOCS));
    let panes = a.panes.len();
    let effects = pick(&mut a, 0);
    assert!(launched_in_docs(&mut a, &effects), "{effects:?}");
    refused_then_asked(&mut a, panes);
}

// The board's folder question is answered with `y`: a folder whose name holds a
// character that draws nothing must not read as another one.
#[test]
fn the_wider_folder_question_writes_out_what_would_not_show() {
    let dir = "Doc\u{202e}s/a";
    let a = opened(dir, "Doc\u{202e}s", true, Some(dir));
    let mut a = super::tasks::found(a, &["claude"]);
    a.update_settled(key('o'));
    let asked = prompt(&a).unwrap_or_default();
    assert!(asked.contains("Doc⟨U+202E⟩s"), "{asked}");
}

// `y` answers the question, so a folder cut to fit says how much it hides.
#[test]
fn the_wider_folder_question_says_how_much_of_a_long_path_is_hidden() {
    let root = format!("{}end", "x".repeat(100));
    let dir = format!("{root}/a");
    let a = opened(&dir, &root, true, Some(&dir));
    let mut a = super::tasks::found(a, &["claude"]);
    a.update_settled(key('o'));
    let screen = screen_at(&a, 80, 25);
    let row = screen.lines().find(|l| l.contains("all of \u{2026}"));
    let row = row.unwrap_or_else(|| panic!("{screen}"));
    let kept = row
        .split('\u{2026}')
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap();
    // The path is `~/`, then the folder.
    let hidden = root.len() + 2 - kept.len();
    let said = format!("{kept} ({hidden} chars hidden)? y opens it, else cancels");
    assert!(kept.ends_with("xend") && row.contains(&said), "{screen}");
}

// The keys never leave the line. A folder cut with no room to say so is not
// answered with `y`.
#[test]
fn a_narrow_wider_folder_question_keeps_its_keys_and_does_not_answer_unread() {
    let root = format!("{}end", "x".repeat(100));
    let dir = format!("{root}/a");
    let a = opened(&dir, &root, true, Some(&dir));
    let mut a = super::tasks::found(a, &["claude"]);
    a.update_settled(key('o'));
    let panes = a.panes.len();
    for width in [80, 60, 50, 45, 40, 30] {
        let screen = sized(&mut a, width);
        assert!(
            screen.contains("y opens it, else cancels"),
            "{width}\n{screen}"
        );
        let said = screen.contains("hidden)? y opens it");
        assert_eq!(said, width >= 50, "{width}\n{screen}");
    }
    sized(&mut a, 45);
    let_go();
    a.update_settled(key('y'));
    assert_eq!(a.panes.len(), panes);
    let notice = a.notice().unwrap_or_default();
    assert!(notice.contains("widen the terminal"), "{notice}");
    sized(&mut a, 80);
    let_go();
    a.update_settled(key('y'));
    assert_eq!(a.panes.len(), panes + 1, "{:?}", a.notice());
}
