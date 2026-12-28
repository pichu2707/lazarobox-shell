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
            engine::{CallId, Finish, MCP_VERIFIED, StreamEvent, ToolStatus},
            provider::Provider,
            usage::TurnUsage,
        },
        config::Task,
        orchestra::{
            RunId, WorkerId, WorkerKey,
            event::{OrchestraEvent, TraceItem},
        },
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
    a.tool_engines = MCP_VERIFIED;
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

// ---- the tools ------------------------------------------------------------------

fn call(id: u64, name: &str) -> StreamEvent {
    StreamEvent::ToolCall {
        id: CallId(id),
        name: name.into(),
        summary: String::new(),
        approval: None,
        restored: Vec::new(),
        server: None,
    }
}

fn over(id: u64) -> StreamEvent {
    StreamEvent::ToolResult {
        id: CallId(id),
        status: ToolStatus::Ok,
        summary: String::new(),
        work: ToolStatus::Ok.into(),
    }
}

/// The tools rows of the tiles on screen.
fn tools(a: &App) -> Vec<String> {
    let rows = screen(a, BIG).into_iter();
    rows.filter(|r| r.contains('⚙')).collect()
}

#[test]
fn a_tile_shows_its_tools_as_they_are_called_and_draws_only_then() {
    let (mut a, panes) = team(BIG);
    let none = tile(&a, AgentKey::Chat(panes[0])).tools;
    assert_eq!(none, Some(Vec::new()), "it asked nobody, so it called none");
    let turn = work(&mut a, 1);
    assert!(tools(&a).concat().contains("⚙ no calls yet"));
    for (event, want) in [
        (call(1, "read_file"), "⚙ ▸ read_file "),
        (over(1), "⚙ read_file ×1 "),
        (call(2, "grep"), "⚙ ▸ grep · read_file ×1 "),
        (over(2), "⚙ grep ×1 · read_file ×1 "),
    ] {
        a.take_dirty();
        a.update(AppEvent::Chat(panes[0], turn, event));
        assert!(a.take_dirty(), "the screen is drawn again");
        assert!(
            tools(&a).concat().contains(want),
            "{want}: {:#?}",
            tools(&a)
        );
    }
    a.update(AppEvent::Chat(
        panes[0],
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    a.take_dirty();
    a.update(AppEvent::Chat(panes[0], turn, call(3, "grep")));
    assert!(!a.take_dirty(), "a late call changes and draws nothing");
    assert!(tools(&a).concat().contains("⚙ grep ×1 · read_file ×1 "));
}

#[test]
fn an_engine_that_is_given_no_tools_reads_no_data_until_one_was_called() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 1);
    let key = AgentKey::Chat(panes[0]);
    let said = |a: &App, engine| a.agent_tools(key, engine).map(|t| t.len());
    for engine in ["", "ollama", "llamacpp", "claude", "codex", "gemini"] {
        assert_eq!(said(&a, engine), Some(0), "{engine}");
    }
    for engine in ["opencode", "lmstudio", "vllm"] {
        assert_eq!(said(&a, engine), None, "{engine}");
    }
    // A chat that changed engine keeps what the one before called.
    a.update(AppEvent::Chat(panes[0], turn, call(1, "grep")));
    assert_eq!(said(&a, "opencode"), Some(1));
}

#[test]
fn a_call_of_a_worker_is_drawn_only_with_the_board_open() {
    let (mut a, panes) = team(BIG);
    let key = WorkerKey {
        run: RunId(1),
        worker: WorkerId(1),
    };
    chat_mut(&mut a, panes[0]).set_orch_run(Some(key.run));
    let step = |item| {
        let (run, worker) = (key.run, key.worker);
        AppEvent::Orchestra(panes[0], OrchestraEvent::Trace { run, worker, item })
    };
    let grep = |id| {
        step(TraceItem::Call {
            id: CallId(id),
            name: "grep".into(),
            summary: String::new(),
            asks: false,
        })
    };
    a.take_dirty();
    a.update(step(TraceItem::Text("thinking".into())));
    assert!(!a.take_dirty());
    a.update(grep(1));
    assert!(a.take_dirty());
    let uses = |a: &App, key| a.agent_tools(key, "ollama").unwrap();
    assert_eq!(uses(&a, AgentKey::Worker(panes[0], key)).len(), 1);
    assert_eq!(uses(&a, AgentKey::Chat(panes[0])).len(), 1);
    super::tasks::close_board(&mut a);
    a.take_dirty();
    a.update(grep(2));
    assert!(!a.take_dirty(), "nothing on screen shows it");
}

#[test]
fn the_state_says_the_call_in_use_and_its_seconds() {
    let (mut a, panes) = team(BIG);
    let turn = work(&mut a, 1);
    let wait = |ms| NOW_MS.with(|n| n.set(n.get() + ms));
    let says = |a: &App, text: &str| screen(a, BIG).concat().contains(text);
    a.update(AppEvent::Chat(panes[0], turn, call(1, "read_file")));
    assert!(says(&a, "· using read_file "), "{:#?}", screen(&a, BIG));
    assert!(!says(&a, "using read_file 0s"));
    wait(3_000);
    a.take_dirty();
    a.update(AppEvent::AnimTick);
    assert!(a.take_dirty(), "the time goes on");
    assert!(says(&a, "· using read_file 3s"));
    a.update(AppEvent::Chat(panes[0], turn, over(1)));
    assert!(!says(&a, "using"));
    a.update(AppEvent::Chat(panes[0], turn, call(2, "grep")));
    let end = StreamEvent::Done(Finish::Stop);
    a.update(AppEvent::Chat(panes[0], turn, end));
    assert!(!says(&a, "using"), "nothing runs");
}

/// A call of a worker is told first in its transcript: until the chat asks for
/// it nobody can have said yes, and the time of the answer is not its time.
#[test]
fn a_call_of_a_worker_is_in_use_from_the_answer_of_the_user() {
    use super::orchestra_run::{RUN, event, row, running};
    use crate::core::ai::{
        chat::approval::{ApprovalAsk, Reach},
        orchestra::worker::WorkerStatus,
    };
    let (mut a, turn) = running();
    a.update(event(row(RUN, 1, WorkerStatus::Running)));
    let pane = a.agent_rows()[0].snap.key.pane();
    let worker = WorkerKey {
        run: RUN,
        worker: WorkerId(1),
    };
    let both = [AgentKey::Chat(pane), AgentKey::Worker(pane, worker)];
    let using = |a: &App| both.map(|key| tile(a, key).using);
    let wait = |ms| NOW_MS.with(|n| n.set(n.get() + ms));
    a.update(event(OrchestraEvent::Trace {
        run: RUN,
        worker: worker.worker,
        item: TraceItem::Call {
            id: CallId(1),
            name: "read_file".into(),
            summary: String::new(),
            asks: true,
        },
    }));
    assert_eq!(using(&a), [None, None], "its question is still to come");
    let ask = ApprovalAsk::WorkerRead {
        path: "b.txt".into(),
        label: "worker".into(),
        worker,
        reach: Reach::Other,
        cloud: true,
    };
    let mut asked = call(1, "read_file");
    if let StreamEvent::ToolCall { approval, .. } = &mut asked {
        *approval = Some(Box::new(ask));
    }
    a.update(AppEvent::Chat(pane, turn, asked));
    assert_eq!(using(&a), [None, None], "it waits");
    wait(60_000);
    a.update(key('y'));
    wait(3_000);
    let read = Some(("read_file".to_owned(), Duration::from_secs(3)));
    assert_eq!(using(&a), [read.clone(), read]);
}

// A cloud model copied to another name is not reported as local.
#[test]
fn a_renamed_cloud_model_is_not_shown_as_local() {
    for (cloud, want) in [(true, Provider::Other), (false, Provider::Local)] {
        let (mut a, panes) = team(BIG);
        let (assignment, _) = a.ai.resolve(Task::Chat);
        let mut found = a.engines.clone().unwrap();
        found.model_facts = vec![crate::core::ai::ModelFacts {
            engine: "ollama",
            name: assignment.model.unwrap(),
            params: None,
            digest: None,
            tools: Default::default(),
            window: None,
            cloud,
        }];
        a.update(AppEvent::EnginesDetected(found));
        work(&mut a, 1);
        let shown = tile(&a, AgentKey::Chat(panes[0])).usage.provider;
        assert_eq!(shown, Some(want), "cloud: {cloud}");
    }
}
