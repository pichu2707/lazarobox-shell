//! Whose the agents of the board are and what they used, as it is reported.

use super::board_agent::{launch, open, prompt_ready, select, tree_of};
use super::board_chat::{ask_drive, board_on, chat_mut, drawn, prefixed, ready, typed};
use super::run_pane::enter_turn;
use super::tasks::store;
use super::tiles::screen;
use super::*;
use crate::core::{
    ai::{
        agents::AgentKey,
        chat::{
            engine::{Finish, StreamEvent},
            provider::Provider,
            usage::TurnUsage,
        },
        orchestra::{RunId, WorkerId, WorkerKey},
    },
    tasks::tiles::Tile,
};

const BIG: (u16, u16) = (194, 35);

fn report(input: u64, output: u64) -> Box<TurnUsage> {
    Box::new(TurnUsage {
        input: Some(input),
        output: Some(output),
        ..TurnUsage::default()
    })
}

/// Four tasks with an agent each and nothing sent, the keys on the list.
fn team((cols, rows): (u16, u16)) -> (App, Vec<PaneId>) {
    let mut store = store(&["Create the project", "Blog models", "Contact form", "Feed"]);
    for (n, task) in (1..).zip(&mut store.tasks) {
        task.worktree = Some(tree_of(n).to_owned());
    }
    let mut a = board_on(ready(cols, rows), store);
    let panes: Vec<PaneId> = (1..=4).map(|id| launch(&mut a, id)).collect();
    for pane in &panes {
        chat_mut(&mut a, *pane).composer_mut().clear();
    }
    select(&mut a, 1);
    (a, panes)
}

fn work(a: &mut App, id: u32) -> u64 {
    open(a, id);
    let chat = a.focused();
    typed(a, "start");
    prompt_ready(a, chat);
    NOW_MS.with(|n| n.set(n.get() + 1000));
    let turn = enter_turn(a);
    prefixed(a, "h");
    turn
}

fn tile(a: &App, key: AgentKey) -> Tile {
    let mut tiles = a.board_tiles().into_iter();
    tiles.find(|t| t.key == key).expect("a tile")
}

fn tokens(a: &App, pane: PaneId) -> Option<u64> {
    tile(a, AgentKey::Chat(pane)).usage.spent.tokens
}

#[test]
fn a_figure_shows_as_soon_as_the_engine_reports_a_request() {
    let (mut a, panes) = team(BIG);
    assert_eq!(tokens(&a, panes[0]), None, "no data, never 0");
    let turn = work(&mut a, 1);
    let mut seen = Vec::new();
    for event in [
        StreamEvent::UsageSoFar(report(900, 60)),
        StreamEvent::UsageSoFar(report(1_900, 130)),
        StreamEvent::Usage(report(3_000, 200)),
        StreamEvent::Done(Finish::Stop),
    ] {
        a.take_dirty();
        a.update(AppEvent::Chat(panes[0], turn, event));
        assert!(a.take_dirty(), "the screen is drawn again");
        seen.push(tokens(&a, panes[0]).unwrap());
    }
    assert_eq!(seen, [960, 2_030, 3_200, 3_200]);
    let usage = tile(&a, AgentKey::Chat(panes[0])).usage;
    assert_eq!(usage.provider, Some(Provider::Local));
    assert_eq!(usage.model, "llama3:8b");
    let rows = screen(&a, BIG);
    assert!(
        rows.iter()
            .any(|r| r.contains("⬡ Local · llama3:8b · 3.2k tok"))
    );
    assert!(
        rows[0..3]
            .concat()
            .contains("these agents: 3.2k tok · 3 no data")
    );
    // A late report of a turn that ended changes and draws nothing.
    a.take_dirty();
    let late = StreamEvent::UsageSoFar(report(9, 9));
    a.update(AppEvent::Chat(panes[0], turn, late));
    assert!(!a.take_dirty());
    assert_eq!(tokens(&a, panes[0]), Some(3_200));
}

#[test]
fn an_idle_agent_of_a_cli_still_says_whose_it_is() {
    // Nobody knows the window of a CLI, so nothing else names its engine.
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 1);
    a.update(AppEvent::Chat(
        panes[0],
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let usage = tile(&a, AgentKey::Chat(panes[0])).usage;
    assert_eq!(usage.provider, Some(Provider::Local));
    assert_eq!(usage.model, "llama3:8b");
    assert_eq!(usage.spent.tokens, None, "no data");
    let other = tile(&a, AgentKey::Chat(panes[1])).usage;
    assert_eq!(other.provider, None, "it has not talked to an engine");
}

#[test]
fn a_worker_counts_in_its_chat_and_once_on_the_board() {
    let (mut a, panes) = team(BIG);
    let key = WorkerKey {
        run: RunId(1),
        worker: WorkerId(1),
    };
    chat_mut(&mut a, panes[0]).record_worker_usage(key, "codex", *report(500, 50));
    assert_eq!(tokens(&a, panes[0]), Some(550));
    let spent = |id| a.agent_spent(AgentKey::Worker(panes[0], id)).tokens;
    assert_eq!(spent(key), Some(550));
    let other = WorkerKey {
        worker: WorkerId(2),
        ..key
    };
    assert_eq!(spent(other), None, "it has not reported");
}

#[test]
fn no_data_of_the_usage_reaches_a_request_or_the_transcript() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 1);
    let before = chat_mut(&mut a, panes[0]).entries().len();
    let so_far = StreamEvent::UsageSoFar(report(77_777, 1));
    let effects = a.update(AppEvent::Chat(panes[0], turn, so_far));
    assert_eq!(effects, vec![]);
    assert_eq!(chat_mut(&mut a, panes[0]).entries().len(), before);
}

#[test]
fn the_usage_of_four_agents_at_every_size() {
    for size in [BIG, (120, 40), (80, 24)] {
        let (mut a, panes) = team(BIG);
        // #1 ended its turn, #2 works after a request, #3 asks, #4 is new.
        let turn = work(&mut a, 1);
        for event in [
            StreamEvent::Usage(report(12_000, 400)),
            StreamEvent::Done(Finish::Stop),
        ] {
            a.update(AppEvent::Chat(panes[0], turn, event));
        }
        let turn = work(&mut a, 2);
        let so_far = StreamEvent::UsageSoFar(report(900, 60));
        a.update(AppEvent::Chat(panes[1], turn, so_far));
        ask_drive(&mut a, panes[2]);
        a.update(AppEvent::AnimTick);
        a.update(AppEvent::Resize {
            cols: size.0,
            rows: size.1,
        });
        let (lines, _) = drawn(&a, size);
        let name = format!("usage_{}x{}", size.0, size.1);
        insta::assert_snapshot!(name, lines.join("\n"));
    }
}

#[test]
fn a_cut_turn_marks_the_tile_the_total_and_the_dollars() {
    let (mut a, panes) = team(BIG);
    let key = |n| WorkerKey {
        run: RunId(1),
        worker: WorkerId(n),
    };
    let mut priced = report(450, 50);
    priced.cost_micros = Some(5_000);
    chat_mut(&mut a, panes[0]).record_worker_usage(key(1), "claude", *priced);
    let header = |a: &App| screen(a, BIG)[0..3].concat();
    assert!(
        header(&a).contains("these agents: 500 tok · "),
        "{}",
        header(&a)
    );
    assert!(header(&a).contains("Claude $0.0050"), "{}", header(&a));
    let mut cut = report(90, 10);
    cut.partial = true;
    chat_mut(&mut a, panes[0]).record_worker_usage(key(2), "claude", *cut);
    let rows = screen(&a, BIG);
    assert!(rows.iter().any(|r| r.contains("│~600 tok")), "{rows:#?}");
    assert!(header(&a).contains("these agents: ~600 tok · "));
    assert!(header(&a).contains("Claude ~$0.0050"), "{}", header(&a));
}
