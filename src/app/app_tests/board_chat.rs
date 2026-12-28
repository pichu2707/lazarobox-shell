//! The chat beside the task board: `o` opens it, the keys go to one side at a
//! time, and nothing typed for the chat or the board reaches another pane.

use super::chat_history::{detection, history_app, ollama};
use super::chat_live::{ctrl, plain};
use super::tasks::{
    TREE, answer, arm, cleaned, cleanups, close_board, enter, first_output, found, loads, own,
    prompt, saves, selected, settled, spawns, store, the_save,
};
use super::tile_input::{notice, tap, tap_char, writes};
use super::tiles::screen;
use super::*;
use crate::core::{
    ai::{
        agents::AgentKey,
        chat::{
            approval::{ApprovalAsk, Origin},
            engine::MCP_VERIFIED,
            folder::{Probed, Purpose, Verdict},
        },
        memory::local::port::{LocalCmd, LocalReply, TasksReply},
    },
    tasks::{
        TaskId, TaskState,
        cleanup::Verdict as Clearance,
        launch::{TaskGitCmd, TaskGitReply},
        store::Store,
    },
};

const WAY_BACK: &str = "Ctrl+Space h board";
const QUIET: &str = "This chat cannot read or change the tasks yet";

/// The board of `store` open over the first pane.
pub(super) fn board_on(mut a: App, store: Store) -> App {
    // The engines that get tools in the real app.
    a.tool_engines = MCP_VERIFIED;
    press(&mut a, "B");
    let seq = own(&a);
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(store)));
    found(a, &["claude", "codex"])
}

fn tasks() -> Store {
    let mut store = store(&["a", "b", "c"]);
    store.tasks[0].worktree = Some(TREE.to_owned());
    store
}

pub(super) fn ready(cols: u16, rows: u16) -> App {
    let mut a = launched(cols, rows).with_ai(ollama());
    a.update(AppEvent::EnginesDetected(detection()));
    a
}

fn board(cols: u16, rows: u16) -> App {
    board_on(ready(cols, rows), tasks())
}

/// `o` as a new press, with the probe of the chat's folder answered.
pub(super) fn go(a: &mut App) -> Vec<Effect> {
    let_go();
    a.update_settled(key('o'))
}

/// The board with its chat beside it, the chat with the keys.
fn beside(cols: u16, rows: u16) -> (App, PaneId) {
    let mut a = board(cols, rows);
    go(&mut a);
    let chat = a.focused();
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.focused_is_chat());
    (a, chat)
}

/// `Ctrl+Space` and then `keys`, each as a new press.
pub(super) fn prefixed(a: &mut App, keys: &str) -> Vec<Effect> {
    let_go();
    a.update(ctrl_space());
    let mut all = Vec::new();
    for c in keys.chars() {
        let_go();
        all.extend(a.update_settled(key(c)));
    }
    all
}

pub(super) fn typed(a: &mut App, text: &str) -> Vec<Effect> {
    text.chars().flat_map(|c| tap_char(a, c)).collect()
}

pub(super) fn composer(a: &App, pane: PaneId) -> String {
    super::run_pane::chat(a, pane).composer().text()
}

pub(super) fn chat_mut(a: &mut App, pane: PaneId) -> &mut ChatState {
    (a.panes.get_mut(&pane))
        .and_then(PaneState::chat_mut)
        .expect("a chat")
}

pub(super) fn resizes(effects: &[Effect]) -> usize {
    effects
        .iter()
        .filter(|e| matches!(e, Effect::ResizePty(..)))
        .count()
}

pub(super) fn ask_drive(a: &mut App, pane: PaneId) {
    let ask = ApprovalAsk::DriveGrant {
        folder: REPO.into(),
    };
    (chat_mut(a, pane).approvals_mut())
        .request(ask, Origin::Block)
        .unwrap();
}

pub(super) fn asks(a: &App, pane: PaneId) -> bool {
    super::run_pane::chat(a, pane)
        .approvals()
        .pending()
        .is_some()
}

/// The invariant of the feature: with the board open the keys go to the board
/// or to its chat, and only that chat is drawn.
fn assert_side(a: &App, chat: PaneId) {
    if a.board().is_some() && a.input() != InputMode::Tasks {
        assert_eq!(a.focused(), chat);
    }
    if a.board().is_some() {
        assert!(a.tiling().panes.iter().all(|(id, _)| *id == chat));
    }
}

// ---- opening -----------------------------------------------------------------

#[test]
fn o_opens_one_chat_of_the_repository_ready_to_type() {
    for tiles in [false, true] {
        let mut a = board(140, 30);
        if tiles {
            press_chat_tile(&mut a);
        }
        let panes = a.panes.len();
        let tabs = a.tab_count();
        let opened = go(&mut a);
        assert!(spawns(&opened).is_empty(), "no shell: {opened:?}");
        let chat = a.focused();
        assert_eq!((a.panes.len(), a.tab_count()), (panes + 1, tabs + 1));
        assert!(a.board().is_some());
        assert_eq!(a.chat_origin(chat), Some(REPO.into()));
        assert_eq!(a.task_of(chat), None);
        assert!(super::run_pane::chat(&a, chat).loadout().is_none());
        assert_eq!(writes(&typed(&mut a, "hello")), 0);
        assert_eq!(composer(&a, chat), "hello");
        assert_side(&a, chat);
    }
}

/// Puts a hand opened chat under the board and picks its tile.
fn press_chat_tile(a: &mut App) {
    close_board(a);
    press(a, "c");
    let_go();
    press(a, "B");
    let seq = own(a);
    a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    tap(a, KeyCode::Tab);
    assert!(a.board().unwrap().tiles_focused());
}

#[test]
fn it_opens_on_an_empty_conversation_and_not_on_the_list() {
    let mut a = board_on(history_app(), tasks());
    go(&mut a);
    let chat = a.focused();
    assert!(!a.list_open(chat));
    typed(&mut a, "nd");
    assert_eq!(composer(&a, chat), "nd");
}

#[test]
fn o_waits_for_the_repository() {
    let mut a = ready(140, 30);
    press(&mut a, "B");
    assert!(go(&mut a).is_empty());
    assert_eq!(a.tab_count(), 1);
    assert_eq!(a.input(), InputMode::Tasks);
    assert_eq!(notice(&a), "tasks: still reading the tasks");
}

#[test]
fn a_key_typed_before_the_folder_is_checked_is_not_lost_in_silence() {
    let mut a = board(140, 30);
    tap_char(&mut a, 'o');
    let chat = a.focused();
    assert!(a.folder_pending(chat));
    assert!(tap_char(&mut a, 'x').is_empty());
    assert!(notice(&a).contains("still opening"), "{}", notice(&a));
    a.update(AppEvent::Paste("y".into()));
    assert!(notice(&a).contains("still opening"), "{}", notice(&a));
}

#[test]
fn a_second_o_brings_the_same_chat_back() {
    let (mut a, chat) = beside(140, 30);
    typed(&mut a, "draft");
    prefixed(&mut a, "h");
    let panes = a.panes.len();
    go(&mut a);
    assert_eq!((a.focused(), a.panes.len()), (chat, panes));
    // And after the board was closed and opened again.
    prefixed(&mut a, "h");
    close_board(&mut a);
    let mut a = board_on(a, tasks());
    assert!(a.tiling().panes.is_empty(), "full width until o");
    go(&mut a);
    assert_eq!((a.focused(), a.panes.len()), (chat, panes));
    assert_eq!(composer(&a, chat), "draft");
}

#[test]
fn each_repository_has_its_own_chat() {
    let (mut a, first) = beside(140, 30);
    prefixed(&mut a, "h");
    close_board(&mut a);
    let_go();
    press(&mut a, "B");
    let seq = own(&a);
    a.update(AppEvent::LocalMemory(LocalReply::Tasks {
        plain: false,
        other: None,
        pane: PaneId::FIRST,
        seq,
        repo: Some("/other".into()),
        reply: TasksReply::Loaded(tasks()),
    }));
    go(&mut a);
    assert_ne!(a.focused(), first);
    assert_eq!(a.chat_origin(a.focused()), Some("/other".into()));
}

#[test]
fn a_chat_that_moved_to_another_folder_is_not_the_board_chat_any_more() {
    let (mut a, chat) = beside(140, 30);
    typed(&mut a, "/cd /w");
    let probe = |a: &mut App, effects: Vec<Effect>| {
        let token = effects.iter().find_map(|e| match e {
            Effect::ProbeFolder { purpose, .. } => Some(*purpose),
            _ => None,
        });
        a.update(AppEvent::FolderProbed {
            pane: chat,
            purpose: token.expect("a probe"),
            result: Ok(Probed {
                path: "/w".into(),
                verdict: Verdict::Concrete,
                drive: false,
                main_repo: None,
                project_root: None,
                policy: None,
            }),
        })
    };
    let asked = tap(&mut a, KeyCode::Enter);
    probe(&mut a, asked);
    // The question takes no answer until its delay is over.
    let early = tap_char(&mut a, 'y');
    assert!(early.is_empty(), "{early:?}");
    NOW_MS.with(|n| n.set(n.get() + 800));
    let asked = tap_char(&mut a, 'y');
    assert!(matches!(
        asked.as_slice(),
        [Effect::ProbeFolder {
            purpose: Purpose::Confirm(_),
            ..
        }]
    ));
    probe(&mut a, asked);
    // It stays beside with the keys, as the ordinary chat it is now.
    assert_eq!((a.focused(), a.input()), (chat, InputMode::Terminal));
    assert_side(&a, chat);
    typed(&mut a, "z");
    assert_eq!(composer(&a, chat), "z");
    prefixed(&mut a, "h");
    go(&mut a);
    assert_ne!(a.focused(), chat);
    assert_eq!(a.input(), InputMode::Terminal);
}

// ---- who has the keys --------------------------------------------------------

#[test]
fn the_board_gets_the_keys_back_without_reading_again() {
    for way in ["h", "B", "/tasks"] {
        let mut a = board(140, 30);
        tap_char(&mut a, 'j');
        go(&mut a);
        let chat = a.focused();
        let effects = match way {
            "/tasks" => {
                typed(&mut a, way);
                tap(&mut a, KeyCode::Enter)
            }
            keys => prefixed(&mut a, keys),
        };
        assert_eq!(a.input(), InputMode::Tasks, "{way}");
        assert!(loads(&effects).is_empty(), "{way}: {effects:?}");
        assert_eq!(selected(&a), Some(TaskId(2)), "{way}");
        assert_eq!(composer(&a, chat), "", "{way}");
        assert_eq!(a.tiling().panes.len(), 1, "{way}: still beside");
    }
}

#[test]
fn keys_in_the_chat_never_reach_the_board() {
    let (mut a, chat) = beside(140, 30);
    for _ in 0..3 {
        tap(&mut a, KeyCode::Esc);
    }
    for event in [plain(KeyCode::Tab), ctrl('c'), key('y'), key('n'), key('d')] {
        let_go();
        assert_eq!(writes(&a.update(event)), 0);
    }
    a.update(AppEvent::Paste("pasted".into()));
    assert_eq!(composer(&a, chat), "yndpasted");
    assert!(a.board().is_some_and(|b| !b.tiles_focused()));
    assert_eq!(prompt(&a), None);
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Esc);
    assert_eq!(notice(&a), "Esc again closes the board");
    assert!(a.board().is_some(), "the first Esc only arms");
}

#[test]
fn o_cancels_a_pending_close() {
    let mut a = board(140, 30);
    tap(&mut a, KeyCode::Esc);
    go(&mut a);
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Esc);
    assert!(a.board().is_some());
}

#[test]
fn a_held_key_does_nothing_on_the_other_side() {
    let mut a = board(140, 30);
    NOW_MS.with(|n| n.set(10_000));
    a.update_settled(key('o'));
    let chat = a.focused();
    for ms in [10_400, 10_430, 10_460] {
        assert!(at(&mut a, ms, key('o')).is_empty());
    }
    assert_eq!(composer(&a, chat), "");
    at(&mut a, 12_000, ctrl_space());
    at(&mut a, 12_500, key('h'));
    assert_eq!(a.input(), InputMode::Tasks);
    for ms in [12_900, 12_930, 12_960] {
        assert!(at(&mut a, ms, key('h')).is_empty());
        assert_eq!(a.notice(), None, "h hands a result over on the board");
    }
}

#[test]
fn a_held_y_that_closed_the_chat_answers_nothing_on_the_board() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "wq");
    let_go();
    let now = NOW_MS.with(|n| n.get());
    at(&mut a, now, key('y'));
    assert!(a.pane_view(chat).is_none());
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(at(&mut a, now + 400, key('y')).is_empty());
    assert!(
        notice(&a).contains("the chat beside the board closed"),
        "{}",
        notice(&a)
    );
}

// ---- the prefix table --------------------------------------------------------

#[test]
fn prefix_keys_that_need_the_hidden_panes_are_refused() {
    let only = "tasks: only the board is beside this chat; Ctrl+Space h goes there";
    let first = "tasks: close the board first (Ctrl+Space h, then Esc)";
    for (keys, said) in [
        ("j", only),
        ("l", only),
        ("wv", first),
        ("wh", first),
        ("wr", first),
        ("c", first),
        ("tc", first),
    ] {
        let (mut a, chat) = beside(140, 30);
        let panes = a.panes.len();
        let effects = prefixed(&mut a, keys);
        assert!(effects.is_empty(), "{keys}: {effects:?}");
        assert_eq!(notice(&a), said, "{keys}");
        assert_eq!(a.panes.len(), panes, "{keys}");
        assert_eq!(a.input(), InputMode::Terminal, "{keys}");
        assert!(a.board().is_some(), "{keys}");
        assert_side(&a, chat);
    }
}

#[test]
fn zoom_gives_the_chat_the_whole_body_less_two_rows() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "wz");
    let body = a.screen().body;
    let [(id, rect)] = a.tiling().panes[..] else {
        panic!()
    };
    assert_eq!((id, rect.width, rect.height), (chat, 140, body.height - 3));
    prefixed(&mut a, "wz");
    assert!(a.tiling().panes[0].1.width < 140);
    prefixed(&mut a, "wz");
    prefixed(&mut a, "h");
    assert!(!a.zoomed(), "the board undoes it");
    assert!(a.tiling().panes[0].1.width < 140);
}

#[test]
fn going_to_another_tab_closes_the_board_and_says_so() {
    for keys in ["tn", "gb", "gB", "b1"] {
        let (mut a, chat) = beside(140, 30);
        prefixed(&mut a, keys);
        assert!(a.board().is_none(), "{keys}");
        assert_ne!(a.focused(), chat, "{keys}");
        assert_eq!(a.input(), InputMode::Terminal, "{keys}");
        assert!(
            notice(&a).contains("tasks: the board closed; Ctrl+Space B opens it again"),
            "{keys}: {}",
            notice(&a)
        );
    }
}

#[test]
fn a_jump_from_the_agents_panel_closes_the_board() {
    let mut a = ready(140, 30);
    press(&mut a, "c");
    let other = a.focused();
    let mut a = board_on(a, tasks());
    go(&mut a);
    let chat = a.focused();
    prefixed(&mut a, "A");
    assert_eq!(a.input(), InputMode::Agents);
    while a.agents_selected().map(|n| a.agent_rows()[n].snap.key) != Some(AgentKey::Chat(other)) {
        tap(&mut a, KeyCode::Down);
    }
    tap(&mut a, KeyCode::Enter);
    assert_eq!(a.focused(), other);
    assert!(a.board().is_none());
    assert_ne!(chat, other);
}

#[test]
fn a_view_opened_from_the_chat_returns_to_it() {
    for keys in ["m", "A"] {
        let (mut a, chat) = beside(140, 30);
        prefixed(&mut a, keys);
        tap(&mut a, KeyCode::Esc);
        assert_eq!((a.input(), a.focused()), (InputMode::Terminal, chat));
        assert!(a.board().is_some());
        assert_eq!(writes(&typed(&mut a, "ok")), 0);
        assert_eq!(composer(&a, chat), "ok");
    }
}

// ---- closing -----------------------------------------------------------------

#[test]
fn closing_the_board_goes_back_and_names_the_tab_of_the_chat() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Esc);
    tap(&mut a, KeyCode::Esc);
    assert_eq!((a.focused(), a.active_tab()), (PaneId::FIRST, 0));
    assert_eq!(a.input(), InputMode::Terminal);
    assert!(a.pane_view(chat).is_some());
    assert_eq!(notice(&a), "tasks: the board chat stays open in tab 2");
}

#[test]
fn a_jump_to_an_agent_names_the_tab_of_the_chat_too() {
    let mut a = ready(140, 30);
    press(&mut a, "c");
    let other = a.focused();
    let mut a = board_on(a, tasks());
    go(&mut a);
    prefixed(&mut a, "h");
    tap(&mut a, KeyCode::Tab);
    tap_char(&mut a, 'g');
    assert_eq!(a.focused(), other);
    assert!(a.board().is_none());
    assert_eq!(notice(&a), "tasks: the board chat stays open in tab 2");
}

#[test]
fn an_update_run_from_the_chat_is_never_a_tab_opened_in_silence() {
    use crate::core::{layout::Rect, update::InstallEnv};
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let a = ready(140, 30)
        .with_update(Some("99.0.0".into()))
        .with_install_env(Some(InstallEnv {
            exe: Some("/home/ana/.cargo/bin/lazarobox".into()),
            bin_dir: Some("/home/ana/.cargo/bin".into()),
            cargo: Some("/home/ana/.cargo/bin/cargo".into()),
            cargo_refused: false,
            path: "/usr/bin".into(),
        }))
        .with_cargo_check(|_| true);
    let mut a = board_on(a, tasks());
    go(&mut a);
    prefixed(&mut a, "mkk");
    // A click on any cell of the menu runs no row.
    let term = Rect {
        x: 0,
        y: 0,
        width: 140,
        height: 30,
    };
    let inner = (a.menu().unwrap().popup_layout(&a.config, term))
        .unwrap()
        .inner;
    for row in inner.y..inner.y + inner.height {
        a.update(AppEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: inner.x + 2,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }
    assert_eq!((a.tab_count(), a.input()), (2, InputMode::Menu));
    // Enter does: the keys go to the new tab, and the board says it closed.
    assert_eq!(spawns(&tap(&mut a, KeyCode::Enter)).len(), 1);
    assert_eq!((a.tab_count(), a.active_tab()), (3, 2));
    assert!(a.board().is_none());
    assert!(notice(&a).contains("the board closed"), "{}", notice(&a));
}

#[test]
fn with_the_pane_under_the_board_gone_the_chat_stays() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "h");
    a.update(AppEvent::Pty(
        PaneId::FIRST,
        crate::core::pty::PtyEvent::Exited,
    ));
    assert_eq!(a.input(), InputMode::Tasks);
    close_board(&mut a);
    assert_eq!((a.focused(), a.input()), (chat, InputMode::Terminal));
}

#[test]
fn closing_the_chat_leaves_the_board_with_the_keys() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "wq");
    assert!(a.board().is_some());
    tap_char(&mut a, 'y');
    assert!(a.pane_view(chat).is_none());
    assert_eq!(a.input(), InputMode::Tasks);
    assert!(a.tiling().panes.is_empty());
    assert!(
        notice(&a).contains("the chat beside the board closed"),
        "{}",
        notice(&a)
    );
    assert!(a.board_chats.is_empty(), "a closed chat is forgotten");
    go(&mut a);
    assert_ne!(a.focused(), chat);
}

#[test]
fn a_shell_split_into_the_tab_of_the_chat_never_gets_its_keys() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "h");
    close_board(&mut a);
    prefixed(&mut a, "b2");
    prefixed(&mut a, "wv");
    let mut a = board_on(a, tasks());
    assert_eq!(resizes(&go(&mut a)), 0);
    assert_side(&a, chat);
    prefixed(&mut a, "wq");
    tap_char(&mut a, 'y');
    assert_eq!(a.input(), InputMode::Tasks);
    assert_eq!(writes(&typed(&mut a, "zz")), 0);
}

// ---- sizes -------------------------------------------------------------------

#[test]
fn no_pty_changes_its_size_for_the_layout() {
    let mut a = ready(140, 30);
    press(&mut a, "tn");
    let mut a = board_on(a, tasks());
    let mut all = go(&mut a);
    for keys in ["wz", "wz", "h"] {
        all.extend(prefixed(&mut a, keys));
    }
    all.extend(go(&mut a));
    all.extend(prefixed(&mut a, "h"));
    all.extend(tap(&mut a, KeyCode::Esc));
    all.extend(tap(&mut a, KeyCode::Esc));
    assert!(a.board().is_none());
    assert_eq!(resizes(&all), 0, "{all:?}");
}

#[test]
fn a_resize_gives_the_panes_the_size_they_have_without_the_chat() {
    let sized = |with: bool| {
        let mut a = ready(140, 30);
        press(&mut a, "tn");
        let mut a = board_on(a, tasks());
        go(&mut a);
        if !with {
            prefixed(&mut a, "h");
            close_board(&mut a);
        }
        let mut sizes = Vec::new();
        for cols in [101, 102, 60, 140] {
            for effect in a.update(AppEvent::Resize { cols, rows: 30 }) {
                if let Effect::ResizePty(id, size) = effect {
                    sizes.push((cols, id, size));
                }
            }
        }
        sizes.sort_by_key(|(cols, id, _)| (*cols, id.number()));
        sizes
    };
    assert!(!sized(true).is_empty());
    assert_eq!(sized(true), sized(false));
}

fn assert_drawn_size(a: &App, chat: PaneId) {
    let (_, rect) = a.tiling().panes[0];
    let size = a.panes[&chat].size;
    assert_eq!((size.cols, size.rows), (rect.width, rect.height));
}

#[test]
fn the_chat_is_laid_out_at_the_size_it_is_drawn() {
    let (mut a, chat) = beside(140, 30);
    let check = |a: &App| assert_drawn_size(a, chat);
    check(&a);
    prefixed(&mut a, "wz");
    check(&a);
    a.update(AppEvent::Resize { cols: 80, rows: 24 });
    check(&a);
    a.update(AppEvent::Resize {
        cols: 102,
        rows: 24,
    });
    prefixed(&mut a, "h");
    check(&a);
}

#[test]
fn scrolling_uses_the_part_of_the_board() {
    let mut a = ready(140, 20);
    for _ in 0..3 {
        press(&mut a, "tn");
        press(&mut a, "c");
    }
    let mut a = board_on(a, tasks());
    tap_char(&mut a, ']');
    let full = notice(&a);
    assert!(full.contains("no more agents below"), "all fit: {full}");
    go(&mut a);
    prefixed(&mut a, "h");
    // The last tile, of the chat that opened, is in view: the rest is above.
    tap_char(&mut a, '[');
    assert_eq!(a.notice(), None, "there are agents above now");
}

// ---- answers that come late --------------------------------------------------

/// `claude` chosen for task #1 and `o` pressed before the file was read again.
fn launching_beside() -> (App, PaneId, u64) {
    let mut a = board(140, 30);
    tap_char(&mut a, 'a');
    tap_char(&mut a, 'j');
    let asked = tap(&mut a, KeyCode::Enter);
    let Some(LocalCmd::TasksLoad { seq, .. }) = loads(&asked).pop() else {
        panic!("{asked:?}")
    };
    go(&mut a);
    let chat = a.focused();
    (a, chat, seq)
}

#[test]
fn a_late_launch_never_takes_the_keys_from_the_chat() {
    let (mut a, chat, seq) = launching_beside();
    typed(&mut a, "he");
    let effects = a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    let [(agent, _)] = spawns(&effects).try_into().unwrap();
    assert_eq!(a.focused(), chat);
    assert_eq!(writes(&tap_char(&mut a, 'x')), 0);
    let effects = first_output(&mut a, agent);
    assert_eq!(a.focused(), chat);
    let sent = the_save(&effects);
    settled(&mut a, sent);
    assert!(a.board().is_some(), "a saved launch does not jump");
    assert_eq!(a.focused(), chat);
    assert!(
        notice(&a).starts_with("tasks: #1's agent is open in tab 3"),
        "{}",
        notice(&a)
    );
    assert_eq!(writes(&tap_char(&mut a, 'y')), 0);
    assert_eq!(composer(&a, chat), "hexy");
}

#[test]
fn a_late_launch_leaves_every_mode_of_the_chat_alone() {
    for keys in ["", "m", "A", "["] {
        let (mut a, chat, seq) = launching_beside();
        chat_mut(&mut a, chat).push_system_line("one line".to_owned());
        let_go();
        a.update(ctrl_space());
        for c in keys.chars() {
            a.update(key(c));
        }
        let mode = a.input();
        a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
        assert_eq!((a.input(), a.focused()), (mode, chat), "{keys:?}");
        assert_drawn_size(&a, chat);
    }
}

#[test]
fn a_launch_from_the_board_still_jumps_to_its_agent() {
    let (mut a, _, seq) = launching_beside();
    prefixed(&mut a, "h");
    let effects = a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    let agent = spawns(&effects)[0].0;
    assert_eq!(a.tiling().panes.len(), 1, "the chat stays beside");
    let sent = the_save(&first_output(&mut a, agent));
    settled(&mut a, sent);
    assert!(a.board().is_none());
    assert_eq!(a.focused(), agent);
}

#[test]
fn a_failed_spawn_leaves_the_keys_in_the_chat() {
    let (mut a, chat, seq) = launching_beside();
    let effects = a.update(answer(seq, PaneId::FIRST, TasksReply::Loaded(tasks())));
    let agent = spawns(&effects)[0].0;
    a.update(AppEvent::SpawnFailed(agent, "no".into()));
    assert_eq!((a.focused(), a.input()), (chat, InputMode::Terminal));
    assert!(a.board().is_some());
}

#[test]
fn a_late_worktree_launches_behind_the_chat() {
    let mut a = board(140, 30);
    tap_char(&mut a, 'j');
    tap_char(&mut a, 'a');
    tap_char(&mut a, 'j');
    let_go();
    a.update_settled(enter());
    tap_char(&mut a, 'y');
    go(&mut a);
    let chat = a.focused();
    let seq = own(&a);
    let made = TaskGitReply::Added {
        seq,
        id: TaskId(2),
        branch: "task/2-b".to_owned(),
        path: "/repo-task-2-b".to_owned(),
        base: "main".to_owned(),
        start: "abc".to_owned(),
        stacked_on: None,
    };
    let sent = the_save(&a.update(AppEvent::TaskGit(made)));
    let effects = settled(&mut a, sent);
    assert_eq!((a.focused(), a.input()), (chat, InputMode::Terminal));
    assert_eq!(writes(&effects) + writes(&tap_char(&mut a, 'x')), 0);
    assert_eq!(composer(&a, chat), "x");
}

#[test]
fn a_repo_that_is_gone_closes_the_board_under_an_open_menu() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "m");
    let seq = own(&a);
    a.update(answer(seq, PaneId::FIRST, super::tasks::refused()));
    assert!(a.board().is_none());
    assert_eq!((a.input(), a.focused()), (InputMode::Menu, chat));
}

fn assert_question_waits(a: &mut App) {
    for cols in [140, 80, 40] {
        a.update(AppEvent::Resize { cols, rows: 30 });
        let footer = screen(a, (cols, 30))[28].clone();
        let said = footer.starts_with("a question waits · Ctrl+Space h board");
        assert!(said, "{cols}: {footer}");
    }
    a.update(AppEvent::Resize {
        cols: 140,
        rows: 30,
    });
}

#[test]
fn the_question_of_a_worktree_waits_for_the_board() {
    let mut a = board(140, 30);
    tap_char(&mut a, 'j');
    let asked = tap_char(&mut a, 's');
    let Some((seq, token)) = asked.iter().find_map(|e| match e {
        Effect::TaskGit(TaskGitCmd::Commits { seq, token, .. }) => Some((*seq, *token)),
        _ => None,
    }) else {
        panic!("{asked:?}")
    };
    go(&mut a);
    let chat = a.focused();
    let unborn = false;
    a.update(AppEvent::TaskGit(TaskGitReply::Commits {
        seq,
        token,
        unborn,
    }));
    assert!(!screen(&a, (140, 30)).join("\n").contains("worktree for #2"));
    assert_question_waits(&mut a);
    tap_char(&mut a, 'y');
    assert_eq!(composer(&a, chat), "y");
    prefixed(&mut a, "h");
    assert!(prompt(&a).is_some_and(|p| p.starts_with("worktree for #2")));
}

#[test]
fn the_cleanup_offer_waits_for_the_board() {
    let mut a = board(140, 30);
    tap_char(&mut a, 'm');
    let sent = the_save(&tap_char(&mut a, '4'));
    go(&mut a);
    assert!(cleanups(&settled(&mut a, sent)).is_empty());
    assert_question_waits(&mut a);
    assert_eq!(prompt(&a), None);
    let asked = cleanups(&prefixed(&mut a, "h"));
    assert_eq!(asked.len(), 1);
    assert!(prompt(&a).is_some_and(|p| p.starts_with("clean #1?")));
    a.update(cleaned(
        asked[0].0,
        1,
        Clearance::Remove { unread: false },
        None,
    ));
    arm();
    assert_eq!(cleanups(&tap_char(&mut a, 'y')).len(), 1);
    assert_eq!(a.board().unwrap().tasks()[0].state, TaskState::Done);
}

// ---- questions of the chat ---------------------------------------------------

#[test]
fn y_and_n_on_the_board_never_answer_the_chat() {
    let (mut a, chat) = beside(140, 30);
    ask_drive(&mut a, chat);
    prefixed(&mut a, "h");
    for c in ['y', 'n'] {
        assert!(saves(&tap_char(&mut a, c)).is_empty());
        assert!(asks(&a, chat), "{c}");
        if c == 'y' {
            assert!(a.notice().is_some());
        }
        tap(&mut a, KeyCode::Esc);
    }
    let screen = screen(&a, (140, 30)).join("\n");
    assert!(screen.contains("board chat · repo · ! waiting"), "{screen}");
}

#[test]
fn the_chat_has_a_tile_drawn_or_not() {
    let (mut a, chat) = beside(140, 30);
    let tile = |a: &App| {
        let tiles = a.board_tiles();
        tiles.iter().any(|t| t.key == AgentKey::Chat(chat))
    };
    assert!(tile(&a));
    prefixed(&mut a, "h");
    assert!(tile(&a));
    a.update(AppEvent::Resize { cols: 80, rows: 24 });
    assert!(tile(&a));
}

#[test]
fn o_restarts_the_delay_of_a_question() {
    let (mut a, chat) = beside(140, 30);
    prefixed(&mut a, "h");
    let ask = ApprovalAsk::GithubGrant {
        repo: "o/r".into(),
        folder: REPO.into(),
    };
    (chat_mut(&mut a, chat).approvals_mut())
        .request(ask, Origin::Block)
        .unwrap();
    go(&mut a);
    assert!(!a.approval_armed_at(chat));
}

// ---- what is said ------------------------------------------------------------

#[test]
fn the_chat_says_it_cannot_change_the_tasks() {
    let (mut a, chat) = beside(140, 30);
    let line = a.chat_guidance(chat).unwrap_or_default();
    assert!(line.starts_with(QUIET), "{line}");
    assert!(line.contains("Ctrl+Space h"), "{line}");
    assert!(a.guidance_is_hint(chat));
    chat_mut(&mut a, chat).push_system_line("an answer".to_owned());
    assert!(a.chat_guidance(chat).is_some_and(|g| g.starts_with(QUIET)));
    // With the board closed the way there is another key.
    prefixed(&mut a, "h");
    close_board(&mut a);
    let line = a.chat_guidance(chat).unwrap_or_default();
    assert!(
        line.starts_with(QUIET) && line.contains("Ctrl+Space B"),
        "{line}"
    );
    // Another chat does not say it, and a missing engine comes first.
    prefixed(&mut a, "c");
    let other = a.focused();
    assert!((a.chat_guidance(other)).is_none_or(|g| !g.contains(QUIET)));
    a.update(AppEvent::EnginesDetected(Detection::default()));
    assert!((a.chat_guidance(chat)).is_some_and(|g| !g.contains(QUIET)));
}

/// The screen and where the real cursor is, when there is one.
pub(super) fn drawn(a: &App, (cols, rows): (u16, u16)) -> (Vec<String>, Option<(u16, u16)>) {
    use ratatui::{Terminal, backend::TestBackend};
    let mut terminal = Terminal::new(TestBackend::new(cols, rows)).unwrap();
    let theme = crate::ui::theme::LazaroboxTheme::default();
    let mut cursor = None;
    terminal
        .draw(|frame| crate::ui::render(frame, a, &theme))
        .unwrap();
    if terminal.backend().cursor_visible() {
        let at = terminal.backend().cursor_position();
        cursor = Some((at.x, at.y));
    }
    (screen(a, (cols, rows)), cursor)
}

#[test]
fn both_sides_and_the_narrow_screens() {
    for (cols, rows) in [(140, 30), (102, 24), (80, 24), (40, 12)] {
        let (mut a, chat) = beside(cols, rows);
        typed(&mut a, "hi");
        let (lines, cursor) = drawn(&a, (cols, rows));
        assert!(cursor.is_some(), "{cols}");
        let body = a.screen().body;
        let footer = &lines[usize::from(body.y + body.height) - 1];
        assert!(footer.starts_with(WAY_BACK), "{cols}: {footer}");
        insta::assert_snapshot!(format!("board_chat_keys_{cols}"), lines.join("\n"));
        prefixed(&mut a, "h");
        let lines = screen(&a, (cols, rows));
        let footer = &lines[usize::from(body.y + body.height) - 1];
        assert!(footer.starts_with("3 tasks"), "{cols}: {footer}");
        assert!(cols == 40 || footer.contains("Esc Esc close"), "{footer}");
        ask_drive(&mut a, chat);
        let (lines, cursor) = drawn(&a, (cols, rows));
        assert_eq!(cursor, None, "{cols}: the cursor is the composer's");
        insta::assert_snapshot!(format!("board_chat_board_{cols}"), lines.join("\n"));
    }
}

#[test]
fn a_question_does_not_push_the_way_back_out() {
    let mut a = ready(80, 30);
    press(&mut a, "c");
    let other = a.focused();
    ask_drive(&mut a, other);
    let mut a = board_on(a, tasks());
    tap_char(&mut a, 'm');
    let sent = the_save(&tap_char(&mut a, '4'));
    go(&mut a);
    assert!(!screen(&a, (80, 30))[28].contains("question"));
    settled(&mut a, sent);
    for (cols, said) in [
        (
            80,
            "1 waiting · Ctrl+Space p next · a question waits · Ctrl+Space h board",
        ),
        (49, "1 waiting · a question waits · Ctrl+Space h board"),
        (40, "a question waits · Ctrl+Space h board"),
    ] {
        a.update(AppEvent::Resize { cols, rows: 30 });
        assert!(screen(&a, (cols, 30))[28].starts_with(said), "{cols}");
    }
}

#[test]
fn the_footer_of_the_chat_counts_who_waits() {
    let mut a = ready(80, 24);
    press(&mut a, "c");
    let waiting = a.focused();
    ask_drive(&mut a, waiting);
    let mut a = board_on(a, tasks());
    go(&mut a);
    for (cols, next) in [
        (80, "Ctrl+Space p next · "),
        (50, "Ctrl+Space p next · "),
        (49, ""),
    ] {
        a.update(AppEvent::Resize { cols, rows: 24 });
        let lines = screen(&a, (cols, 24));
        assert!(
            lines[22].starts_with(&format!("1 waiting · {next}Ctrl+Space h board")),
            "{cols}: {}",
            lines[22]
        );
    }
}

#[test]
fn no_size_panics() {
    let (mut a, _) = beside(140, 30);
    for cols in [1, 2, 27, 49, 101, 102, 103] {
        for rows in [1, 2, 3, 5, 24] {
            a.update(AppEvent::Resize { cols, rows });
            screen(&a, (cols, rows));
            prefixed(&mut a, "h");
            screen(&a, (cols, rows));
            go(&mut a);
        }
    }
}

// Only a chat that holds `board_read` says it can read; with the Board switch
// off the line stays as it was.
#[test]
fn a_chat_with_the_board_tool_says_it_can_read_the_tasks() {
    let mut ai = ollama();
    ai.set_toggle(crate::core::ai::config::ToolToggle::Board, true);
    let mut a = board_on(ready(140, 30).with_ai(ai), tasks());
    a.update(AppEvent::EnginesDetected(detection()));
    go(&mut a);
    let chat = a.focused();
    let line = a.board_chat_line(chat).unwrap();
    assert!(
        line.starts_with("This chat can read the tasks but cannot change them yet;"),
        "{line}"
    );
}
