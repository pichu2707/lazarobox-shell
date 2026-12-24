//! An agent beside the task board: `Enter` opens its chat with the keys, `g`
//! goes to its tab, a launch lands there, and no event but a key of the user
//! decides which agent the next key reaches.

use super::board_chat::{
    ask_drive, asks, board_on, chat_mut, composer, drawn, go, prefixed, ready, resizes, typed,
};
use super::chat_live::repeat;
use super::run_pane::{chat, enter_turn};
use super::tasks::{
    TREE, answer, close_board, first_output, loads, own, prompt, saves, selected, settled, spawns,
    store, the_save,
};
use super::tile_input::{notice, tap, tap_char, writes};
use super::tiles::screen;
use super::*;
use crate::app::folder::CdRequest;
use crate::core::{
    ai::{
        agents::AgentKey,
        chat::{
            approval::{ApprovalAsk, Origin},
            engine::{CallId, StreamEvent},
            folder::{Probed, Purpose, Refusal, Verdict},
        },
        memory::local::port::{LocalCmd, TasksReply},
    },
    tasks::{TaskId, TaskState, launch::TaskGitReply, store::Store},
};

const TREE_2: &str = "/launch-task-2-b";

/// #1 and #2 with a worktree each, #3 with none.
pub(super) fn tasks() -> Store {
    let mut store = store(&["Blog models", "Page templates", "Feed"]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    store.tasks[1].worktree = Some(TREE_2.to_owned());
    store
}

pub(super) fn select(a: &mut App, id: u32) {
    for c in "k".repeat(14).chars().chain("j".repeat(14).chars()) {
        if selected(a) != Some(TaskId(id)) {
            tap_char(a, c);
        }
    }
    assert_eq!(selected(a), Some(TaskId(id)), "{}", notice(a));
}

/// `Tab` to the tiles and the arrows to the one of `pane`.
pub(super) fn pick(a: &mut App, pane: PaneId) {
    tap(a, KeyCode::Tab);
    for code in [KeyCode::Up, KeyCode::Left, KeyCode::Right, KeyCode::Down] {
        if a.board().unwrap().selected_tile() != Some(AgentKey::Chat(pane)) {
            tap(a, code);
        }
    }
    let picked = a.board().unwrap().selected_tile();
    assert_eq!(picked, Some(AgentKey::Chat(pane)));
}

fn probe(a: &mut App, pane: PaneId, result: Result<&str, Refusal>) -> Vec<Effect> {
    a.update(AppEvent::FolderProbed {
        pane,
        purpose: Purpose::Open,
        result: result.map(|path| Probed {
            path: path.into(),
            verdict: Verdict::Concrete,
            drive: false,
            main_repo: None,
            project_root: None,
            policy: None,
        }),
    })
}

fn last_chat(a: &App, id: u32) -> PaneId {
    a.task_links[&task_key(id)].last().expect("a link").pane()
}

/// Launches a chat for the selected task, up to its folder being asked for.
fn choose(a: &mut App, id: u32) -> PaneId {
    select(a, id);
    let_go();
    let now = NOW_MS.with(|n| n.get());
    let effects = a.update(key('a'));
    assert!(saves(&effects).is_empty());
    NOW_MS.with(|n| n.set(now + 500));
    let effects = a.update(enter());
    super::tasks::reread(a, effects);
    if prompt(a).is_some_and(|p| p.contains("has a live agent")) {
        let effects = tap_char(a, 'y');
        super::tasks::reread(a, effects);
    }
    last_chat(a, id)
}

/// The tab that holds `pane`, counted from 0.
fn tab_of(a: &App, pane: PaneId) -> usize {
    let holds = |tab: &Tab| tab.tree.leaves().contains(&pane);
    a.tabs.iter().position(holds).expect("a tab")
}

pub(super) fn tree_of(id: u32) -> &'static str {
    let more = ["/launch-task-3-c", "/launch-task-4-d"];
    let last = ["/launch-task-5-e", "/launch-task-6-f"];
    let known = [[TREE, TREE_2], more, last].concat();
    let other = || &*format!("/launch-task-{id}-x").leak();
    known.get(id as usize - 1).copied().unwrap_or_else(other)
}

/// The same, and the launch recorded.
pub(super) fn launch(a: &mut App, id: u32) -> PaneId {
    let pane = choose(a, id);
    let sent = the_save(&probe(a, pane, Ok(tree_of(id))));
    settled(a, sent);
    pane
}

fn enter() -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE))
}

/// A board with a chat launched for #1 and another for #2, the keys on the
/// board and #1 selected.
pub(super) fn agents(cols: u16, rows: u16) -> (App, PaneId, PaneId) {
    let mut a = board_on(ready(cols, rows), tasks());
    let one = launch(&mut a, 1);
    let two = launch(&mut a, 2);
    assert!(a.board().is_some(), "{}", notice(&a));
    select(&mut a, 1);
    (a, one, two)
}

/// `Enter` on task `id`.
pub(super) fn open(a: &mut App, id: u32) -> Vec<Effect> {
    select(a, id);
    tap(a, KeyCode::Enter)
}

/// The board with the chat of #1 beside it and the keys in it.
pub(super) fn beside_one(cols: u16, rows: u16) -> (App, PaneId, PaneId) {
    let (mut a, one, two) = agents(cols, rows);
    open(&mut a, 1);
    assert_beside(&a, one);
    (a, one, two)
}

#[track_caller]
pub(super) fn assert_beside(a: &App, pane: PaneId) {
    assert!(a.board().is_some(), "{}", notice(a));
    assert_eq!((a.focused(), a.input()), (pane, InputMode::Terminal));
    let shown: Vec<_> = a.tiling().panes.iter().map(|p| p.0).collect();
    assert_eq!(shown, vec![pane]);
}

pub(super) fn joined(a: &App, cols: u16, rows: u16) -> String {
    screen(a, (cols, rows)).join("\n")
}

// ---- who gets the input ------------------------------------------------------

/// `x` typed now goes to the composer of `one` and to nothing else.
#[track_caller]
fn assert_x_reaches(a: &mut App, one: PaneId, said: &str) {
    let chats = |a: &App| -> Vec<(PaneId, String)> {
        let mut all: Vec<_> = (a.panes.iter())
            .filter(|(_, state)| state.chat_state().is_some())
            .map(|(id, _)| (*id, composer(a, *id)))
            .collect();
        all.sort_by_key(|(id, _)| id.number());
        all
    };
    let mut want = chats(a);
    assert_eq!(writes(&tap_char(a, 'x')), 0, "{said}");
    for (id, text) in &mut want {
        if *id == one {
            text.push('x');
        }
    }
    assert_eq!(chats(a), want, "{said}");
    assert_beside(a, one);
}

/// #1 beside with the keys, and a chat of #2 whose folder is still asked.
fn late() -> (App, PaneId, PaneId) {
    let mut a = board_on(ready(140, 30), tasks());
    let one = launch(&mut a, 1);
    let two = choose(&mut a, 2);
    open(&mut a, 1);
    assert_beside(&a, one);
    (a, one, two)
}

#[test]
fn no_late_event_takes_the_keys_from_the_agent_beside() {
    let (mut a, one, two) = late();
    chat_mut(&mut a, one).composer_mut().clear();
    let sent = the_save(&probe(&mut a, two, Ok(TREE_2)));
    assert_x_reaches(&mut a, one, "a folder accepted");
    settled(&mut a, sent);
    assert_x_reaches(&mut a, one, "a launch saved");
    let seq = own(&a);
    a.update(answer(seq, two, TasksReply::Loaded(tasks())));
    assert_x_reaches(&mut a, one, "a read");
    a.update(answer(seq, two, TasksReply::Conflict(tasks())));
    assert_x_reaches(&mut a, one, "a conflict");
    a.update(AppEvent::TaskGit(TaskGitReply::Added {
        seq,
        id: TaskId(3),
        branch: "task/3-feed".to_owned(),
        path: "/launch-task-3-feed".to_owned(),
        base: "main".to_owned(),
        start: "abc".to_owned(),
        stacked_on: None,
    }));
    assert_x_reaches(&mut a, one, "a worktree");
    a.update(AppEvent::Chat(
        two,
        1,
        StreamEvent::Done(crate::core::ai::chat::engine::Finish::Stop),
    ));
    assert_x_reaches(&mut a, one, "the end of a turn");
    let shell = (
        a.task_shells[&(PathBuf::from(TREE), TaskId(1))],
        PtyEvent::Exited,
    );
    a.update(AppEvent::Pty(shell.0, shell.1));
    assert_x_reaches(&mut a, one, "the end of its shell");
    a.update(AppEvent::Pty(PaneId::FIRST, PtyEvent::Exited));
    assert_x_reaches(&mut a, one, "the end of the pane under the board");
    a.remove_pane(two);
    assert_x_reaches(&mut a, one, "the end of another agent");
    a.update(AppEvent::Resize { cols: 80, rows: 24 });
    assert_x_reaches(&mut a, one, "a resize");
    a.update(AppEvent::Paste("pasted".into()));
    assert!(composer(&a, one).ends_with("xpasted"));
}

#[test]
fn a_refused_folder_of_another_launch_leaves_the_agent_beside_alone() {
    let (mut a, one, two) = late();
    probe(&mut a, two, Err(Refusal::NotFound));
    assert!(a.pane_view(two).is_none());
    assert_x_reaches(&mut a, one, "a folder refused");
}

#[test]
fn the_agent_beside_whose_folder_is_refused_gives_the_keys_back() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = launch(&mut a, 1);
    open(&mut a, 1);
    let_go();
    a.remove_pane(one);
    a.update(AppEvent::AnimTick);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.tiling().panes.is_empty());
    assert!(notice(&a).contains("closed"), "{}", notice(&a));
    assert_eq!(writes(&tap_char(&mut a, 'j')), 0);
    assert_eq!(selected(&a), Some(TaskId(2)), "the board took the key");
}

#[test]
fn a_focus_moved_by_no_key_comes_back_to_the_agent_beside() {
    let (mut a, one, _) = beside_one(140, 30);
    // No event does it today: this is what holds when one does.
    let before = a.board_split();
    a.activate(0);
    a.settle_board_chat(before, false);
    assert_beside(&a, one);
    a.activate(0);
    a.settle_board_chat(before, true);
    assert!(a.board().is_none(), "a key typed in the panel leaves it");
}

#[test]
fn a_pane_that_goes_under_a_menu_leaves_the_board_with_the_keys() {
    let (mut a, one, _) = beside_one(140, 30);
    prefixed(&mut a, "m");
    a.remove_pane(one);
    a.update(AppEvent::AnimTick);
    assert_eq!(a.input(), InputMode::Menu);
    tap(&mut a, KeyCode::Esc);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.board().is_some());
}

#[test]
fn a_pane_that_goes_with_a_key_half_typed_gives_the_keys_to_the_board() {
    for keys in ["", "t", "w"] {
        let (mut a, one, _) = beside_one(140, 30);
        prefixed(&mut a, keys);
        assert!(!matches!(a.input(), InputMode::Terminal | InputMode::Tasks));
        let before = a.board_split();
        a.remove_pane(one);
        a.settle_board_chat(before, false);
        assert_eq!(a.input(), InputMode::Tasks, "{keys:?}");
        assert_eq!(tap_char(&mut a, 'j'), vec![], "{keys:?}");
        assert_eq!(selected(&a), Some(TaskId(2)), "{keys:?}");
    }
    for mode in [InputMode::Resize, InputMode::Copy(Default::default())] {
        let (mut a, one, _) = beside_one(140, 30);
        a.input = mode;
        let before = a.board_split();
        a.remove_pane(one);
        a.settle_board_chat(before, false);
        assert_eq!(a.input(), InputMode::Tasks);
    }
}

#[test]
fn a_prefix_typed_on_the_board_is_not_taken_by_it() {
    let mut a = board_on(ready(140, 30), tasks());
    prefixed(&mut a, "");
    let typed = a.input();
    a.update(AppEvent::AnimTick);
    assert_eq!(a.input(), typed);
}

#[test]
fn only_a_key_typed_in_the_panel_leaves_the_board() {
    // The focus is where it was: nothing happens.
    let (mut a, one, two) = beside_one(140, 30);
    a.update(AppEvent::AnimTick);
    assert_beside(&a, one);
    // Something else moved it: the agent beside comes back.
    let tab = tab_of(&a, two);
    a.activate(tab);
    a.update(AppEvent::AnimTick);
    assert_beside(&a, one);
    // A key of the user in the panel moved it: the board closes and says so.
    prefixed(&mut a, "tn");
    assert!(a.board().is_none());
    assert!(notice(&a).contains("the board closed"), "{}", notice(&a));
}

#[test]
fn a_held_enter_types_nothing_in_the_agent_that_opens() {
    let (mut a, one, _) = agents(140, 30);
    chat_mut(&mut a, one).composer_mut().clear();
    typed_in(&mut a, one, "draft");
    let_go();
    let now = NOW_MS.with(|n| n.get());
    at(&mut a, now, enter());
    assert_beside(&a, one);
    for ms in [30, 60, 90] {
        assert_eq!(at(&mut a, now + ms, enter()), vec![], "{ms}");
        let held = repeat(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(at(&mut a, now + ms, held), vec![], "{ms}");
    }
    assert_eq!(composer(&a, one), "draft");
    assert_beside(&a, one);
}

fn typed_in(a: &mut App, pane: PaneId, text: &str) {
    chat_mut(a, pane).composer_mut().paste(text);
}

fn questions() -> Vec<ApprovalAsk> {
    vec![
        ApprovalAsk::Run {
            command: "cargo build".into(),
        },
        ApprovalAsk::read("a.rs"),
        ApprovalAsk::DriveGrant {
            folder: REPO.into(),
        },
        ApprovalAsk::GithubGrant {
            repo: "o/r".into(),
            folder: REPO.into(),
        },
        ApprovalAsk::ToolGrant {
            toggle: crate::core::ai::config::ToolToggle::Write,
            folder: REPO.into(),
        },
        ApprovalAsk::Folder {
            from: REPO.into(),
            to: "/elsewhere".into(),
            note: None,
            checking: false,
        },
    ]
}

/// `pane` asks `ask`, with the `/cd` a folder question answers.
fn ask_long_ago(a: &mut App, pane: PaneId, ask: &ApprovalAsk, origin: Origin) {
    if matches!(ask, ApprovalAsk::Folder { .. }) {
        a.cd_requests.insert(
            pane,
            CdRequest {
                token: 1,
                arg: "/elsewhere".into(),
                confirm: None,
                follow: false,
            },
        );
    }
    let chat = chat_mut(a, pane);
    let old = std::time::Instant::now() - Duration::from_secs(3_600);
    chat.approvals_mut().request(ask.clone(), origin).unwrap();
    chat.set_armed_at(Some(old));
}

#[test]
fn a_y_on_its_way_does_not_answer_the_agent_that_arrives() {
    for ask in questions() {
        for origin in [Origin::Tool, Origin::Block] {
            for was_focus in [true, false] {
                let (mut a, one, two) = agents(140, 30);
                if !was_focus {
                    let shell = a.task_shells[&(PathBuf::from(TREE), TaskId(1))];
                    let tab = tab_of(&a, one);
                    a.tabs[tab].focus = shell;
                }
                for pane in [one, two] {
                    ask_long_ago(&mut a, pane, &ask, origin);
                }
                open(&mut a, 2);
                prefixed(&mut a, "h");
                open(&mut a, 1);
                for (c, ms) in [('n', 100), ('x', 100), ('y', 100)] {
                    let now = NOW_MS.with(|n| n.get());
                    let effects = at(&mut a, now + ms, key(c));
                    assert_eq!(effects, vec![], "{c} {ask:?} {origin:?} {was_focus}");
                    assert!(asks(&a, one), "{c} {ask:?} {origin:?} {was_focus}");
                    assert!(asks(&a, two), "{c} {ask:?} {origin:?} {was_focus}");
                }
            }
        }
    }
}

type Offered = (&'static str, KeyCode, fn(&mut App, PaneId));

/// What a chat can ask that is not an approval, with a key that answers it.
fn offers() -> Vec<Offered> {
    use crate::core::ai::{
        chat::{CloseOffer, GateOffer, OrchAlert},
        memory::offer::Offer,
        orchestra::{
            RunId, WorkerId,
            steps::{Gate, Step},
            worker::ErrorClass,
        },
    };
    fn orchestrate(a: &mut App, pane: PaneId) {
        a.ai.orchestrator.enabled = true;
        let chat = chat_mut(a, pane);
        chat.set_orch(true);
        chat.set_orch_run(Some(RunId(7)));
    }
    vec![
        ("the provider notice", KeyCode::Enter, |a, pane| {
            a.orch_notice = Some(pane)
        }),
        ("a failed worker", KeyCode::Char('c'), |a, pane| {
            chat_mut(a, pane).set_orch_alert(Some(OrchAlert {
                run: RunId(7),
                worker: WorkerId(1),
                class: ErrorClass::Other,
                text: "boom".into(),
            }));
        }),
        ("the memory server", KeyCode::Char('y'), |a, pane| {
            (a.ai.memory.enabled, a.ai.memory.acknowledged) = (true, true);
            a.server_offer.accept(Offer {
                path: "/bin/engram".into(),
                port: 7437,
            });
            (a.offer_shown, a.offer_pane) = (true, Some(pane));
        }),
        ("a held close", KeyCode::Enter, |a, pane| {
            orchestrate(a, pane);
            chat_mut(a, pane).offer_close(CloseOffer { run: RunId(7) });
        }),
        ("a gate", KeyCode::Enter, |a, pane| {
            orchestrate(a, pane);
            chat_mut(a, pane).offer_gates(GateOffer {
                run: RunId(7),
                gate: Gate::Answer,
                step: Step::Close,
            });
        }),
        ("a delegation", KeyCode::Enter, |a, pane| {
            use super::orchestra_send::{detected, orch_ai, prompt_ready};
            a.ai = orch_ai();
            a.tool_engines = &["claude", "ollama"];
            a.update(detected());
            a.update(prompt_ready(pane));
            orchestrate(a, pane);
            chat_mut(a, pane).set_orch_run(None);
            chat_mut(a, pane).offer_delegate("goal".into());
        }),
    ]
}

#[test]
fn a_key_on_its_way_answers_no_offer_of_the_agent_that_arrives() {
    for (what, code, ask) in offers() {
        let (mut a, one, _) = agents(140, 30);
        chat_mut(&mut a, one).composer_mut().clear();
        open(&mut a, 2);
        prefixed(&mut a, "h");
        select(&mut a, 1);
        ask(&mut a, one);
        // The `Enter` that opens is its own hold: the key comes after it.
        let_go();
        tap(&mut a, KeyCode::Enter);
        let press = || AppEvent::Key(KeyEvent::new(code, KeyModifiers::NONE));
        let now = NOW_MS.with(|n| n.get());
        assert_eq!(at(&mut a, now + 100, press()), vec![], "{what}");
        assert_eq!(composer(&a, one), "", "{what}");
        // Past the hold of `Enter`, which hides nothing: the delay does.
        at(&mut a, now + 200, key('j'));
        assert_eq!(at(&mut a, now + 700, press()), vec![], "{what}");
        assert!(notice(&a).contains("just opened"), "{what}: {}", notice(&a));
        at(&mut a, now + 750, AppEvent::AnimTick);
        let effects = at(&mut a, now + 2_000, press());
        assert!(!effects.is_empty(), "{what} is answered later");
    }
}

#[test]
fn y_and_n_on_the_board_never_answer_the_agent_beside() {
    let (mut a, one, _) = beside_one(140, 30);
    ask_drive(&mut a, one);
    prefixed(&mut a, "h");
    for c in ['y', 'n', 'i'] {
        assert_eq!(tap_char(&mut a, c), vec![]);
        assert!(asks(&a, one));
        assert_eq!(prompt(&a), None, "{c}");
        let said = notice(&a);
        assert!(said.contains("Enter goes to it"), "{c}: {said}");
        assert!(said.chars().count() <= 80);
        // Past the pause after `n`.
        super::board_attention::wait(1_000);
    }
}

// ---- what Enter opens --------------------------------------------------------

#[test]
fn enter_opens_the_agent_beside_with_the_keys() {
    for (cols, rows) in [(140, 30), (80, 24)] {
        let (mut a, one, two) = agents(cols, rows);
        let leaves = |a: &App| -> Vec<_> { a.tabs.iter().map(|t| t.tree.leaves()).collect() };
        let before = leaves(&a);
        open(&mut a, 2);
        assert_beside(&a, two);
        assert_eq!(leaves(&a), before);
        assert_eq!(selected(&a), Some(TaskId(2)));
        typed(&mut a, "hi");
        assert!(composer(&a, two).ends_with("hi"));
        prefixed(&mut a, "h");
        assert_eq!(a.input(), InputMode::Tasks);
        open(&mut a, 1);
        assert_beside(&a, one);
        assert!(!composer(&a, one).ends_with("hi"));
    }
}

#[test]
fn enter_on_a_tile_opens_its_chat_and_leaves_the_tiles() {
    // #2, the last launched, is beside: the tile is the one of #1.
    let (mut a, one, two) = agents(140, 30);
    select(&mut a, 3);
    pick(&mut a, one);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
    assert!(!a.board().unwrap().tiles_focused());
    assert_eq!(selected(&a), Some(TaskId(1)));
    prefixed(&mut a, "h");
    pick(&mut a, two);
}

#[test]
fn enter_on_a_chat_of_no_task_opens_it_too() {
    let mut a = ready(140, 30);
    press(&mut a, "c");
    let by_hand = a.focused();
    let mut a = board_on(a, tasks());
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, by_hand);
    assert_eq!(selected(&a), Some(TaskId(1)));
}

#[test]
fn with_several_agents_the_one_that_waits_opens_and_the_rest_are_named() {
    let (mut a, one, _) = agents(140, 30);
    let second = launch(&mut a, 1);
    let third = launch(&mut a, 1);
    prefixed_close(&mut a);
    assert_eq!(a.task_links[&task_key(1)].len(), 3);
    // Nobody waits: the last launched.
    open(&mut a, 1);
    assert_beside(&a, third);
    assert_eq!(notice(&a), "tasks: #1 has 3 agents; Tab picks another");
    prefixed(&mut a, "h");
    prefixed_close(&mut a);
    // The one that has waited longest.
    for pane in [second, one] {
        ask_drive(&mut a, pane);
        a.update(AppEvent::MemoryTick);
        NOW_MS.with(|n| n.set(n.get() + 5_000));
    }
    open(&mut a, 1);
    assert_beside(&a, second);
    // The one beside stays, whoever waits.
    prefixed(&mut a, "h");
    let seen = chat(&a, second).approvals().pending().unwrap().id();
    chat_mut(&mut a, second).approvals_mut().answer(
        seen,
        crate::core::ai::chat::approval::Reply::Decline,
        crate::core::ai::chat::approval::Press::Press,
    );
    open(&mut a, 1);
    assert_beside(&a, second);
}

/// Closes the board and opens it again, with nothing beside.
fn prefixed_close(a: &mut App) {
    close_board(a);
    press(a, "B");
    let seq = own(a);
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    assert!(a.tiling().panes.is_empty());
}

/// `claude` launched for #1 and recorded; it is shown in its tab.
fn terminal() -> (App, PaneId) {
    let mut a = board_on(ready(140, 30), tasks());
    tap_char(&mut a, 'a');
    tap_char(&mut a, 'j');
    let asked = tap(&mut a, KeyCode::Enter);
    let Some(LocalCmd::TasksLoad { seq, .. }) = loads(&asked).pop() else {
        panic!("{asked:?}")
    };
    let effects = a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    let agent = spawns(&effects)[0].0;
    let sent = the_save(&first_output(&mut a, agent));
    settled(&mut a, sent);
    (a, agent)
}

#[test]
fn a_terminal_agent_opens_in_its_own_tab_and_says_why() {
    for (ended, tile) in [(false, false), (true, false), (false, true)] {
        let (mut a, agent) = terminal();
        assert_eq!(a.focused(), agent, "it lands in its tab");
        assert!(a.board().is_none());
        press(&mut a, "b1");
        let_go();
        press(&mut a, "B");
        let seq = own(&a);
        a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
        if ended {
            a.update(AppEvent::Pty(agent, PtyEvent::Exited));
        }
        if tile {
            tap(&mut a, KeyCode::Tab);
        }
        let effects = tap(&mut a, KeyCode::Enter);
        assert_eq!(resizes(&effects), 0);
        assert!(a.board().is_none());
        assert_eq!((a.focused(), a.input()), (agent, InputMode::Terminal));
        assert_eq!(
            notice(&a),
            "tasks: claude is a terminal agent: it opens in its own tab"
        );
    }
}

/// #3 selected, with no agent, in `state`; #1 and #2 have one each.
fn no_agent(state: TaskState) -> App {
    let (mut a, _, _) = agents(140, 30);
    let mut st = a.board().unwrap().store().unwrap().clone();
    st.tasks[2].state = state;
    st.tasks[2].worktree = Some("/launch-task-3-feed".to_owned());
    let seq = own(&a);
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(st)));
    select(&mut a, 3);
    a
}

#[test]
fn enter_on_a_task_with_no_agent_opens_the_picker_of_a() {
    for state in [TaskState::Todo, TaskState::Doing, TaskState::Review] {
        let mut by_a = no_agent(state);
        let asked = tap_char(&mut by_a, 'a');
        let mut a = no_agent(state);
        let effects = tap(&mut a, KeyCode::Enter);
        assert_eq!(format!("{effects:?}"), format!("{asked:?}"));
        assert!(prompt(&a).is_some(), "{}", notice(&a));
        assert_eq!(prompt(&a), prompt(&by_a));
        assert_eq!(a.input(), InputMode::Tasks);
    }
    // A done task starts nothing by itself, and `g` goes nowhere.
    for (state, code) in [
        (TaskState::Done, KeyCode::Enter),
        (TaskState::Todo, KeyCode::Char('g')),
    ] {
        let mut a = no_agent(state);
        assert_eq!(tap(&mut a, code), vec![]);
        assert_eq!(prompt(&a), None);
        assert!(notice(&a).contains("a launches one"), "{}", notice(&a));
    }
}

#[test]
fn the_enter_that_opens_the_picker_chooses_nothing_in_it() {
    // Held with the delay of the system before it repeats, or pressed twice:
    // the second may come with a release in between.
    for release in [false, true] {
        let mut a = no_agent(TaskState::Todo);
        let_go();
        let t0 = NOW_MS.with(|n| n.get());
        let panes = a.panes.len();
        at(&mut a, t0, enter());
        let shown = prompt(&a);
        assert!(shown.is_some());
        if release {
            a.update(released(KeyCode::Enter));
        }
        for ms in [180, 400, 660, 690, 720, 750, 780, 810, 840, 900] {
            if release && ms > 400 {
                break;
            }
            assert_eq!(at(&mut a, t0 + ms, enter()), vec![], "{release} {ms}");
            assert_eq!(prompt(&a), shown, "{release} {ms}");
        }
        assert_eq!(a.panes.len(), panes);
        // Let go and pressed again, it chooses.
        let effects = at(&mut a, t0 + 2_000, enter());
        assert!(!loads(&effects).is_empty(), "{effects:?}");
    }
    // `a` is another key: its `Enter` waits for nothing.
    let mut a = no_agent(TaskState::Todo);
    tap(&mut a, KeyCode::Enter);
    tap(&mut a, KeyCode::Esc);
    tap_char(&mut a, 'a');
    let now = NOW_MS.with(|n| n.get());
    assert!(!loads(&at(&mut a, now + 100, enter())).is_empty());
}

fn released(code: KeyCode) -> AppEvent {
    AppEvent::Key(KeyEvent {
        kind: KeyEventKind::Release,
        ..KeyEvent::new(code, KeyModifiers::NONE)
    })
}

#[test]
fn a_chat_still_opening_or_on_its_list_opens_as_it_is() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = choose(&mut a, 1);
    assert!(a.folder_pending(one));
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
    tap_char(&mut a, 'x');
    assert!(notice(&a).contains("still opening"), "{}", notice(&a));
    assert_eq!(composer(&a, one), "");
}

#[test]
fn a_pane_that_is_gone_says_so_and_leaves_the_board() {
    for k in [KeyCode::Enter, KeyCode::Char('g')] {
        let (mut a, one, _) = agents(140, 30);
        pick(&mut a, one);
        a.remove_pane(one);
        tap(&mut a, k);
        assert_eq!(a.input(), InputMode::Tasks);
        assert!(notice(&a).contains("gone"), "{}", notice(&a));
    }
}

#[test]
fn every_text_that_said_enter_jumps_names_the_right_key() {
    let (mut a, _, _) = agents(140, 30);
    tap_char(&mut a, '?');
    let keys = notice(&a);
    assert!(keys.contains("Enter opens the agent"), "{keys}");
    assert!(keys.contains("g goes to its tab"), "{keys}");
    tap_char(&mut a, 'x');
    assert!(notice(&a).contains("Enter opens it"), "{}", notice(&a));
}

// ---- g -----------------------------------------------------------------------

#[test]
fn g_goes_to_the_tab_of_the_agent_and_closes_the_board() {
    for tile in [false, true] {
        let (mut a, one, _) = agents(140, 30);
        if tile {
            pick(&mut a, one);
        }
        tap_char(&mut a, 'g');
        assert!(a.board().is_none());
        assert_eq!((a.focused(), a.input()), (one, InputMode::Terminal));
        assert_eq!(a.tiling().panes.len(), 2, "with its shell");
    }
}

#[test]
fn going_to_the_tab_of_the_chat_beside_closes_the_board_there() {
    let (mut a, one, _) = beside_one(140, 30);
    let tab = tab_of(&a, one) + 1;
    prefixed(&mut a, &format!("b{tab}"));
    assert!(a.board().is_none());
    assert_eq!((a.focused(), a.input()), (one, InputMode::Terminal));
    assert!(notice(&a).contains("the board closed"), "{}", notice(&a));
}

// ---- sizes and the tab -------------------------------------------------------

#[test]
fn no_terminal_changes_size_while_agents_come_and_go() {
    for zoomed in [false, true] {
        let (mut a, one, two) = agents(140, 30);
        let shell = a.task_shells[&(PathBuf::from(TREE), TaskId(1))];
        close_board(&mut a);
        let tab = tab_of(&a, one);
        prefixed(&mut a, &format!("b{}", tab + 1));
        if zoomed {
            prefixed(&mut a, "l");
            assert_eq!(a.focused(), shell);
            prefixed(&mut a, "wz");
        }
        prefixed(&mut a, "b1");
        let size = a.panes[&shell].size;
        let mut a = board_on(a, tasks());
        let mut all = open(&mut a, 1);
        assert_beside(&a, one);
        assert!(!a.zoomed(), "the status line speaks of the panel");
        all.extend(prefixed(&mut a, "wz"));
        assert!(a.zoomed());
        assert_eq!(a.tiling().panes[0].1.width, 140);
        all.extend(prefixed(&mut a, "wz"));
        all.extend(prefixed(&mut a, "wz"));
        all.extend(prefixed(&mut a, "h"));
        assert!(!a.zoomed());
        all.extend(open(&mut a, 2));
        assert_beside(&a, two);
        all.extend(prefixed(&mut a, "h"));
        all.extend(open(&mut a, 1));
        all.extend(prefixed(&mut a, "h"));
        all.extend(tap(&mut a, KeyCode::Esc));
        all.extend(tap(&mut a, KeyCode::Esc));
        assert!(a.board().is_none());
        assert_eq!(resizes(&all), 0, "{zoomed}: {all:?}");
        assert_eq!(a.panes[&shell].size, size);
        assert_eq!(a.tabs[tab].zoom, zoomed, "the tab keeps its zoom");
        assert_eq!(a.focused(), PaneId::FIRST);
        let said = format!("tasks: #1's agent stays open in tab {}", tab + 1);
        assert_eq!(notice(&a), said);
    }
}

#[test]
fn the_agent_beside_keeps_its_row_and_its_place_in_the_counts() {
    let (mut a, one, two) = beside_one(140, 30);
    let text = joined(&a, 140, 30);
    let tab = tab_of(&a, one) + 1;
    let row = format!("\u{25b8} t{tab} p{} chat", one.number());
    assert!(text.contains(&row), "{text}");
    assert!(text.contains("3 tasks · 2 agents · 2 live"), "{text}");
    let keys: Vec<_> = a.board_tiles().iter().map(|t| t.key).collect();
    assert_eq!(keys, [one, two].map(AgentKey::Chat), "and its tile");
    // The footer of the panel counts the others that wait.
    ask_drive(&mut a, one);
    let footer = screen(&a, (140, 30))[28].clone();
    assert!(footer.starts_with("Ctrl+Space h board"), "{footer}");
    assert!(footer.contains("keys go to #1"), "{footer}");
    prefixed(&mut a, "h");
    let text = joined(&a, 140, 30);
    assert!(text.contains("1 waiting"), "{text}");
    assert!(text.contains(&row), "{text}");
    // The board has the keys and the question is in sight: the footer says
    // whose it is, or who has the keys when that is another agent.
    for (id, says) in [(1, "#1 asks: open it · "), (2, "keys go to #2 · ")] {
        select(&mut a, id);
        let footer = screen(&a, (140, 30))[28].clone();
        assert!(footer.starts_with(says), "{footer}");
        assert!(footer.contains("Enter open"), "{footer}");
    }
    let asked = chat(&a, one).approvals().pending().unwrap().id();
    chat_mut(&mut a, one).approvals_mut().withdraw(asked);
    select(&mut a, 1);
    let footer = screen(&a, (140, 30))[28].clone();
    assert!(footer.starts_with("3 tasks"), "{footer}");
}

#[test]
fn an_agent_of_another_repository_is_named_after_its_project() {
    let (mut a, one, _) = agents(140, 30);
    let links = a.task_links.remove(&task_key(1)).unwrap();
    let other = TaskKey {
        repo: "/work/my-api".into(),
        id: TaskId(1),
    };
    a.task_links.insert(other, links);
    pick(&mut a, one);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
    let text = joined(&a, 140, 30);
    assert!(text.contains("\n━━ my-api #1 new chat · idle"), "{text}");
    assert!(text.contains("┌▸ my-api #1 new chat  · idle"), "{text}");
    assert!(text.contains("keys go to my-api #1"), "{text}");
    let tab = tab_of(&a, one) + 1;
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    let said = format!("tasks: my-api #1's agent stays open in tab {tab}");
    assert_eq!(notice(&a), said);
}

#[test]
fn the_board_opens_on_the_column_with_the_last_task() {
    let (mut a, _, two) = agents(140, 30);
    select(&mut a, 2);
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'g');
    assert!(a.board().is_none());
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(seq, two, TasksReply::Loaded(tasks())));
    assert!(!a.board().unwrap().tiles_focused());
    assert_eq!(selected(&a), Some(TaskId(2)));
    assert!(a.tiling().panes.is_empty(), "and nothing beside");
}

// ---- approvals ---------------------------------------------------------------

pub(super) fn prompt_ready(a: &mut App, chat: PaneId) {
    a.update(AppEvent::PromptReady(
        chat,
        crate::core::ai::chat::prompts::Resolved {
            text: "system".to_owned(),
            notices: Vec::new(),
        },
    ));
}

/// #1 beside with a turn in flight that asks to run `command`.
pub(super) fn asking(command: &str) -> (App, PaneId, PaneId) {
    let (mut a, one, _) = beside_one(140, 30);
    a.cwd_readable = true;
    let shell = a.task_shells[&(PathBuf::from(TREE), TaskId(1))];
    prompt_ready(&mut a, one);
    a.update(AppEvent::Pty(shell, PtyEvent::Output(b"$ ".to_vec())));
    a.update(AppEvent::Run(
        shell,
        crate::app::RunEvent::Probe {
            foreground: Some(true),
            cwd: Some(TREE.into()),
            echo_off: None,
        },
    ));
    if let Some(pty) = a.panes.get_mut(&shell).and_then(PaneState::pty_mut) {
        pty.proc_cwd = Some(TREE.into());
    }
    chat_mut(&mut a, one).composer_mut().clear();
    tap_char(&mut a, 'q');
    let_go();
    let turn = enter_turn(&mut a);
    a.update(AppEvent::Chat(
        one,
        turn,
        StreamEvent::ToolCall {
            id: CallId(1),
            name: "tool".into(),
            summary: "args".into(),
            approval: Some(Box::new(ApprovalAsk::Run {
                command: command.to_owned(),
            })),
            restored: Vec::new(),
            server: None,
        },
    ));
    assert!(asks(&a, one));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    (a, one, shell)
}

#[test]
fn y_in_the_panel_runs_the_command_in_the_hidden_shell_of_that_chat() {
    let (mut a, one, shell) = asking("cargo build");
    let effects = tap_char(&mut a, 'y');
    let ran: Vec<_> = (effects.iter())
        .filter_map(|e| match e {
            Effect::AutoRun { chat, target, .. } => Some((*chat, *target)),
            _ => None,
        })
        .collect();
    assert_eq!(ran, vec![(one, shell)], "{effects:?} {}", notice(&a));
    assert_eq!(writes(&effects), 0);
    assert!(!asks(&a, one));
    assert_beside(&a, one);
}

#[test]
fn a_command_that_would_be_typed_says_the_way_to_its_pane() {
    let (mut a, one, shell) = asking("cargo build");
    a.run_policy.y_runs = false;
    let effects = tap_char(&mut a, 'y');
    assert_eq!(effects, [], "nothing is typed in a pane out of sight");
    assert!(asks(&a, one));
    let said = format!("Ctrl+Space h, g: pane {}, tab ", a.pane_number(shell));
    assert!(notice(&a).contains(&said), "{}", notice(&a));
    assert_beside(&a, one);
    // The way it names is true.
    prefixed(&mut a, "h");
    tap_char(&mut a, 'g');
    assert!(a.board().is_none());
    assert!(a.tiling().panes.iter().any(|(id, _)| *id == shell));
}

#[test]
fn a_program_that_waits_in_the_hidden_shell_says_the_way_to_its_pane() {
    let (mut a, one, shell) = asking("sudo ls");
    tap_char(&mut a, 'y');
    let t0 = NOW_MS.with(|n| n.get());
    let out = b"sudo ls\r\n[sudo] password: ".to_vec();
    a.update(AppEvent::Pty(shell, PtyEvent::Output(out)));
    for ms in [500, 2_000, 3_500] {
        NOW_MS.with(|n| n.set(t0 + ms));
        a.update(AppEvent::Run(
            shell,
            crate::app::RunEvent::Probe {
                foreground: Some(false),
                cwd: Some(TREE.into()),
                echo_off: Some(true),
            },
        ));
    }
    let said = format!("tasks: pane {} needs you", a.pane_number(shell));
    assert!(notice(&a).contains(&said), "{}", notice(&a));
    assert_beside(&a, one);
}

// ---- landing -----------------------------------------------------------------

#[test]
fn a_launched_chat_lands_beside_with_the_keys_on_the_board() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = launch(&mut a, 1);
    assert_eq!((a.input(), a.focused()), (InputMode::Tasks, one));
    assert_eq!(a.tiling().panes.len(), 1);
    assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Doing);
    let effects = tap_char(&mut a, 'j');
    assert!(effects.is_empty());
    // Narrow: the board stays and the notice names the key.
    let mut a = board_on(ready(80, 24), tasks());
    let one = launch(&mut a, 1);
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.tiling().panes.is_empty());
    assert!(
        notice(&a).contains("#1's agent is open; Enter goes to it"),
        "{}",
        notice(&a)
    );
    select(&mut a, 1);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
}

#[test]
fn a_launch_that_ends_while_a_chat_has_the_keys_only_says_where() {
    let (mut a, one, two) = late();
    let sent = the_save(&probe(&mut a, two, Ok(TREE_2)));
    settled(&mut a, sent);
    assert_beside(&a, one);
    let tab = tab_of(&a, two) + 1;
    let said = format!("tasks: #2's agent is open in tab {tab}");
    assert!(notice(&a).contains(&said), "{}", notice(&a));
}

#[test]
fn a_launch_that_ends_with_a_field_open_leaves_the_panel_alone() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = launch(&mut a, 1);
    let two = choose(&mut a, 2);
    let sent = the_save(&probe(&mut a, two, Ok(TREE_2)));
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'i');
    typed(&mut a, "to one");
    let line = prompt(&a);
    assert!(line.is_some());
    settled(&mut a, sent);
    assert_eq!(prompt(&a), line);
    assert_eq!(a.tiling().panes[0].0, one);
    assert!(notice(&a).contains("#2's agent is open"), "{}", notice(&a));
}

#[test]
fn the_save_of_a_launch_keeps_the_selected_task() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = choose(&mut a, 1);
    select(&mut a, 3);
    let sent = the_save(&probe(&mut a, one, Ok(TREE)));
    settled(&mut a, sent);
    assert_eq!(selected(&a), Some(TaskId(3)));
}

#[test]
fn enter_on_another_task_works_while_a_launch_runs() {
    let mut a = board_on(ready(140, 30), tasks());
    let one = launch(&mut a, 1);
    choose(&mut a, 2);
    tap(&mut a, KeyCode::Enter);
    assert!(notice(&a).contains("launching"), "{}", notice(&a));
    open(&mut a, 1);
    assert_beside(&a, one);
}

#[test]
fn the_task_text_waits_in_the_conversation_and_not_behind_the_list() {
    let mut a = ready(140, 30);
    a.history = true;
    let mut a = board_on(a, tasks());
    let one = choose(&mut a, 1);
    let sent = the_save(&probe(&mut a, one, Ok(TREE)));
    let token = a.context_asked[&one].1;
    settled(&mut a, sent);
    let text = "<task-context id=\"1\">\nWork on task #1, described above.";
    a.update(AppEvent::TaskGit(TaskGitReply::Context {
        pane: one,
        id: TaskId(1),
        token,
        made: Some((Some(text.to_owned()), Default::default())),
    }));
    assert!(!a.list_open(one));
    assert_eq!(a.input(), InputMode::Tasks);
    // The screen says the keys, and they are true.
    let said = notice(&a);
    assert!(said.contains("#1: Enter opens its chat"), "{said}");
    assert!(said.contains("then Enter starts it"), "{said}");
    a.update(AppEvent::PromptReady(
        one,
        crate::core::ai::chat::prompts::Resolved {
            text: "system".to_owned(),
            notices: Vec::new(),
        },
    ));
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, one);
    assert_eq!(composer(&a, one), text);
    let effects = tap(&mut a, KeyCode::Enter);
    assert!(
        (effects.iter()).any(|e| matches!(e, Effect::ChatSend { pane, .. } if *pane == one)),
        "{effects:?}"
    );
    assert_eq!(chat(&a, one).composer().text(), "");
}

// ---- how it looks ------------------------------------------------------------

#[test]
fn the_panel_is_one_row_shorter_for_its_header() {
    let (a, one, _) = beside_one(140, 20);
    let (_, rect) = a.tiling().panes[0];
    let body = a.screen().body;
    assert_eq!((rect.y, rect.height), (body.y + 1, body.height - 1));
    assert_eq!(a.panes[&one].size.rows, rect.height);
    let row = screen(&a, (140, 20))[usize::from(body.y)].clone();
    assert!(row.contains("━━ #1 Blog models · repo · idle"), "{row}");
}

#[test]
fn the_header_gives_up_the_title_before_the_project_and_keeps_the_rest() {
    use crate::core::tasks::tiles::{Name, panel_head};
    let name = Name {
        number: "#12".into(),
        title: "Blog models with every field the old site had".into(),
        ..Name::default()
    };
    let said = |width| {
        let state = ["● finished · 12m ago · your turn", "● finished"];
        panel_head(&name, "my-site", state, width)
    };
    let waits = |width| panel_head(&name, "my-site", ["! waiting 12s", "! waiting"], width);
    assert_eq!(
        waits(84),
        "━━ #12 Blog models with every field the old site had · my-site · ! waiting 12s ━━━━━"
    );
    assert_eq!(
        waits(49),
        "━━ #12 Blog models wit… · my-site · ! waiting 12s"
    );
    assert_eq!(waits(30), "━━ #12 Blog m… · ! waiting 12s");
    let text = "━━ #12 Blog m… · ● finished · 12m ago · your turn";
    assert_eq!(said(49), text);
    for width in 17..120 {
        for text in [said(width), waits(width)] {
            assert_eq!(text.chars().count(), width, "{text}");
            assert!(text.contains("#12"), "{width}: {text}");
            assert!(text.contains("● finished") || text.contains("! waiting"));
            assert!(width < 20 || text.starts_with("━━ #12"), "{width}: {text}");
        }
    }
    // The project of another repository goes before its number does.
    let other = Name {
        project: "a-long-project-name".into(),
        ..name.clone()
    };
    for width in 16..60 {
        let text = panel_head(&other, "", ["! waiting 12s", "! waiting"], width);
        assert!(text.contains("#12") && text.contains("! waiting"), "{text}");
    }
    for width in 0..17 {
        assert!(said(width).chars().count() <= width);
    }
}

#[test]
fn the_header_is_a_heavy_line_that_says_where_the_keys_go() {
    use crate::ui::theme::LazaroboxTheme;
    use ratatui::style::Modifier;
    let theme = LazaroboxTheme::default();
    // Under the list, at the right of the board and alone.
    for size in [(194, 35), (140, 20), (80, 24)] {
        let (mut a, one, _) = beside_one(size.0, size.1);
        let (_, rect) = a.tiling().panes[0];
        let end = rect.x + rect.width;
        let row = |a: &App| {
            let buf = super::board_attention::painted(a, size);
            let cells = (rect.x..end).map(|x| buf[(x, rect.y - 1)].clone());
            cells.collect::<Vec<_>>()
        };
        let cells = row(&a);
        let text: String = cells.iter().map(|c| c.symbol()).collect();
        assert!(text.starts_with("━━ #1 Blog models"), "{size:?}: {text}");
        assert!(text.ends_with("━━"), "{size:?}: {text}");
        let keys = theme.input_accent(a.input());
        assert!(cells.iter().all(|c| c.fg == keys), "{size:?}");
        assert!(cells.iter().all(|c| c.modifier.contains(Modifier::BOLD)));
        prefixed(&mut a, "h");
        if size.0 < 102 {
            continue;
        }
        assert!(a.tiling().panes.iter().any(|(id, _)| *id == one));
        let cells = row(&a);
        let quiet = cells[0].fg;
        assert!(![keys, theme.text_muted, theme.neutral].contains(&quiet));
        assert!(cells.iter().all(|c| c.fg == quiet));
        assert!(!cells[0].modifier.contains(Modifier::BOLD));
    }
}

#[test]
fn an_approval_that_no_longer_fits_under_the_header_is_not_answered() {
    // The panel is one row shorter than before: `y` must follow what is drawn.
    let mut lowest = None;
    for rows in (4..24).rev() {
        let (mut a, one, _) = asking("cargo build");
        a.update(AppEvent::Resize { cols: 140, rows });
        let drawn = joined(&a, 140, rows).contains("cargo build");
        tap_char(&mut a, 'y');
        assert_eq!(asks(&a, one), !drawn, "{rows} rows");
        lowest = (!drawn).then_some(rows).or(lowest);
    }
    assert!(lowest.is_some(), "a size that hides the command was tried");
}

#[test]
fn an_agent_that_moves_to_another_folder_stays_beside() {
    let (mut a, one, _) = beside_one(140, 30);
    a.apply_folder(one, "/elsewhere".into());
    a.update(AppEvent::AnimTick);
    assert_beside(&a, one);
}

#[test]
fn the_board_chat_and_a_chat_of_no_task_have_a_header_too() {
    let mut a = ready(140, 30);
    press(&mut a, "c");
    let by_hand = a.focused();
    chat_mut(&mut a, by_hand);
    let mut a = board_on(a, tasks());
    go(&mut a);
    assert!(joined(&a, 140, 30).contains("board chat · repo"));
    assert!(joined(&a, 140, 30).contains("keys go to the chat"));
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Tab);
    tap(&mut a, KeyCode::Enter);
    assert_beside(&a, by_hand);
    let text = joined(&a, 140, 30);
    assert!(text.contains("\n━━ new chat · launch · idle"), "{text}");
}

#[test]
fn an_agent_beside_at_every_size() {
    for (cols, rows) in [(165, 25), (102, 24), (80, 24)] {
        let (mut a, one, _) = beside_one(cols, rows);
        chat_mut(&mut a, one).composer_mut().clear();
        let (lines, cursor) = drawn(&a, (cols, rows));
        assert!(cursor.is_some(), "{cols}");
        insta::assert_snapshot!(format!("board_agent_keys_{cols}"), lines.join("\n"));
        prefixed(&mut a, "h");
        ask_drive(&mut a, one);
        let (lines, cursor) = drawn(&a, (cols, rows));
        assert_eq!(cursor, None);
        insta::assert_snapshot!(format!("board_agent_board_{cols}"), lines.join("\n"));
    }
}
