//! The send path of an orchestrating pane (agent-orchestrator D5): which
//! task, engine and model a turn goes to, and the roster it carries. State
//! asserts only.

use super::chat_live::{ask, chat_id, chat_of, composer, ctrl, delta, finish};
use super::*;
use crate::core::ai::{
    EngineState, Status,
    chat::engine::{Availability, OrchSend, Tools},
    config::{Assignment, Profile, Task},
    tools::registry::Family,
};

pub(super) fn assign(ai: &mut AiConfig, task: Task, engine: &str, model: Option<&str>) {
    ai.set(
        task,
        Assignment {
            engine: Some(engine.into()),
            model: model.map(Into::into),
        },
    );
}

/// `chat` on ollama / llama3:8b, `orchestrate` on claude / opus, tools on and
/// the global gate on.
pub(super) fn orch_ai() -> AiConfig {
    let mut ai = AiConfig::default();
    assign(&mut ai, Task::Chat, "ollama", Some("llama3:8b"));
    assign(&mut ai, Task::Orchestrate, "claude", Some("opus"));
    ai.set_tools_enabled(true);
    ai.orchestrator.enabled = true;
    ai
}

fn engine(id: &'static str, status: Status, models: &[&str]) -> EngineState {
    EngineState {
        binary: None,
        id,
        status,
        models: models.iter().map(|m| (*m).to_owned()).collect(),
        version: None,
        model_labels: Vec::new(),
        diagnostics: Default::default(),
    }
}

/// ollama with llama3:8b and claude both available; codex not installed.
pub(super) fn detected() -> AppEvent {
    AppEvent::EnginesDetected(Detection {
        engines: vec![
            engine("ollama", Status::Available, &["llama3:8b"]),
            engine("claude", Status::Available, &[]),
            engine("codex", Status::NotInstalled, &[]),
        ],
        ..Default::default()
    })
}

pub(super) fn prompt_ready(id: PaneId) -> AppEvent {
    AppEvent::PromptReady(
        id,
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    )
}

/// A ready chat (pane 2) on `ai`, both engines offering tools, on the test
/// clock.
pub(super) fn orch_app_with(ai: AiConfig) -> App {
    let mut a = launched(80, 25)
        .with_ai(ai)
        .with_tool_engines(&["claude", "ollama"])
        .with_clock(mock_now);
    a.update(detected());
    press(&mut a, "c");
    a.update(prompt_ready(chat_id()));
    a
}

pub(super) fn orch_app() -> App {
    orch_app_with(orch_ai())
}

/// Ctrl+O on the focused chat, a second after the last one so it is never
/// taken for a hold.
pub(super) fn toggle(a: &mut App) -> Vec<Effect> {
    let later = NOW_MS.with(|n| n.get()) + 1000;
    at(a, later, ctrl('o'))
}

/// The orchestrator turn among `effects`.
pub(super) fn orchestrated(effects: &[Effect]) -> Option<(PaneId, u64, &ChatRequest, &OrchSend)> {
    effects.iter().find_map(|e| match e {
        Effect::OrchestrateSend {
            pane,
            turn,
            request,
            orch,
        } => Some((*pane, *turn, request, orch.as_ref())),
        _ => None,
    })
}

/// The chat turn among `effects`.
fn chatted(effects: &[Effect]) -> Option<(PaneId, u64, &ChatRequest)> {
    effects.iter().find_map(|e| match e {
        Effect::ChatSend {
            pane,
            turn,
            request,
        } => Some((*pane, *turn, request)),
        _ => None,
    })
}

fn sends(effects: &[Effect]) -> usize {
    let send = |e: &&Effect| matches!(e, Effect::ChatSend { .. } | Effect::OrchestrateSend { .. });
    effects.iter().filter(send).count()
}

fn ready(engine: &str, model: Option<&str>) -> Availability {
    Availability::Ready {
        engine: engine.into(),
        model: model.map(Into::into),
    }
}

/// A normal chat turn on `chat`: ollama, no orchestration tool offered.
fn assert_chat_turn(effects: &[Effect], pane: PaneId) {
    assert_eq!(sends(effects), 1, "{effects:?}");
    let (to, _, request) = chatted(effects).expect("a chat turn");
    assert_eq!(to, pane);
    assert_eq!(request.engine, "ollama");
    assert_eq!(request.model.as_deref(), Some("llama3:8b"));
    assert!(!request.families.contains(Family::Orchestra));
}

/// An orchestrator turn on `orchestrate`: claude with opus, offering the
/// orchestration tools.
fn assert_orch_turn(effects: &[Effect], pane: PaneId) {
    assert_eq!(sends(effects), 1, "{effects:?}");
    let (to, _, request, _) = orchestrated(effects).expect("an orchestrator turn");
    assert_eq!(to, pane);
    assert_eq!(request.engine, "claude");
    assert_eq!(request.model.as_deref(), Some("opus"));
    assert!(request.families.contains(Family::Orchestra));
    assert!(
        !request.families.contains(Family::Pane),
        "never run_in_pane"
    );
}

// agent-orchestrator / Orchestrate engine runs the turn; tasks.md 1e1.3: the
// turn carries the roster of every task, as the menu resolves it.
#[test]
fn an_orchestrating_pane_sends_on_the_orchestrate_engine_with_the_roster() {
    let mut a = orch_app();
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_orch_turn(&effects, chat_id());
    let (_, turn, request, orch) = orchestrated(&effects).unwrap();
    assert_eq!(turn, chat_of(&a).turn());
    assert!(request.tools != Tools::Off, "the session is opened");
    assert_eq!(
        orch.roster.get(Task::Orchestrate),
        &ready("claude", Some("opus"))
    );
    assert_eq!(
        orch.roster.get(Task::Chat),
        &ready("ollama", Some("llama3:8b"))
    );
    for task in Task::ALL {
        assert_ne!(orch.roster.get(task), &Availability::Checking, "{task:?}");
    }
    assert_eq!(orch.profile, Profile::default());
    assert_eq!(orch.deadline, Duration::from_secs(600));
    assert_eq!(composer(&a), "");
}

// github-tools, Availability (Workers have none): the orchestrator turn offers
// the orchestrator toolset whatever the saved toggles and a chat grant say.
#[test]
fn an_orchestrator_turn_never_offers_the_github_family() {
    use crate::core::ai::config::ToolToggle;
    let mut ai = orch_ai();
    ai.set_toggle(ToolToggle::Github, true);
    let mut a = orch_app_with(ai);
    assert!(a.offered_families(chat_id()).contains(Family::Github));
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_orch_turn(&effects, chat_id());
    let (_, _, request, _) = orchestrated(&effects).unwrap();
    assert!(!request.families.contains(Family::Github));
    assert!(!request.github_read);
}

// agent-orchestrator / Unusable orchestrator engine.
#[test]
fn an_unusable_orchestrate_engine_sends_nothing_and_shows_its_guidance() {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Orchestrate, "codex", None);
    let mut a = orch_app_with(ai.clone());
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    let text = a.chat_guidance(chat_id()).expect("the engine guidance");
    assert!(
        text.contains("codex") && text.contains("not installed"),
        "{text}"
    );
    assert_eq!(composer(&a), "plan it", "the text is kept");
    assert_eq!(chat_of(&a).messages().count(), 0);
    assert_eq!(a.ai(), &ai, "assignments unchanged");
}

// Tools off, or an orchestrate engine whose tools are not verified: the turn
// could not offer the orchestration tools, so it is refused (parent decision
// 2026-10-29).
#[test]
fn an_orchestrator_turn_without_tools_is_refused_with_guidance() {
    let mut off = orch_ai();
    off.set_tools_enabled(false);
    let unverified = orch_app().with_tool_engines(&["ollama"]);
    for (mut a, says) in [(orch_app_with(off), "tools"), (unverified, "claude")] {
        let before = a.ai().clone();
        toggle(&mut a);
        let effects = ask(&mut a, "plan it");
        assert_eq!(sends(&effects), 0, "{effects:?}");
        let text = a.chat_guidance(chat_id()).expect("guidance");
        assert!(text.contains(says), "{text}");
        assert_eq!(composer(&a), "plan it");
        assert_eq!(chat_of(&a).messages().count(), 0);
        assert_eq!(a.ai(), &before);
    }
}

// agent-orchestrator / Enabled alone does not orchestrate.
#[test]
fn the_gate_alone_sends_a_chat_turn() {
    let mut a = orch_app();
    let effects = ask(&mut a, "hello");
    assert_chat_turn(&effects, chat_id());
}

// agent-orchestrator / Toggle applies to the next message.
#[test]
fn the_toggle_applies_to_the_next_message() {
    let mut a = orch_app();
    let first = ask(&mut a, "one");
    assert_chat_turn(&first, chat_id());
    let (_, turn, _) = chatted(&first).unwrap();
    // Only the one-time question about interrupted runs (S9) leaves.
    let recover = Effect::Store(StoreCmd::RecoverRuns { pane: chat_id() });
    assert_eq!(
        toggle(&mut a),
        vec![recover],
        "nothing reaches the running turn"
    );
    assert!(a.orchestrating(chat_id()));
    a.update(finish(turn));
    let next = ask(&mut a, "two");
    assert_orch_turn(&next, chat_id());
}

// agent-orchestrator / Panes are independent.
#[test]
fn panes_are_independent() {
    let mut a = orch_app();
    toggle(&mut a);
    press(&mut a, "c");
    let b = a.focused();
    a.update(prompt_ready(b));
    let in_b = ask(&mut a, "in b");
    assert_chat_turn(&in_b, b);
    a.set_focus(chat_id());
    let in_a = ask(&mut a, "in a");
    assert_orch_turn(&in_a, chat_id());
}

// agent-orchestrator / Gate off then on.
#[test]
fn gate_off_then_on() {
    let mut a = orch_app();
    toggle(&mut a);
    a.ai.orchestrator.enabled = false;
    let off = ask(&mut a, "one");
    assert_chat_turn(&off, chat_id());
    a.update(finish(chatted(&off).unwrap().1));
    a.ai.orchestrator.enabled = true;
    let on = ask(&mut a, "two");
    assert_orch_turn(&on, chat_id());
}

// S5: with the gate off a pane whose mode is on sends exactly what a pane
// with the mode off sends.
#[test]
fn with_the_gate_off_the_chat_send_is_unchanged() {
    let mut ai = orch_ai();
    ai.orchestrator.enabled = false;
    let mut plain = orch_app_with(ai.clone());
    let mut flagged = orch_app_with(ai);
    let id = chat_id();
    flagged
        .panes
        .get_mut(&id)
        .and_then(PaneState::chat_mut)
        .unwrap()
        .set_orch(true);
    let expected = ask(&mut plain, "hello");
    assert_chat_turn(&expected, id);
    assert_eq!(ask(&mut flagged, "hello"), expected);
}

// A send that waited for the first detection and is then refused (tools off)
// goes nowhere and keeps its text in the composer, like a direct send
// (review R3/R4, 2026-10-29).
#[test]
fn a_waiting_orchestrator_send_refused_after_detection_keeps_its_text() {
    let mut ai = orch_ai();
    ai.set_tools_enabled(false);
    let mut a = launched(80, 25)
        .with_ai(ai)
        .with_tool_engines(&["claude", "ollama"])
        .with_clock(mock_now);
    press(&mut a, "c");
    a.update(prompt_ready(chat_id()));
    toggle(&mut a);
    assert_eq!(sends(&ask(&mut a, "plan it")), 0, "the send waits");
    let effects = a.update(detected());
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(composer(&a), "plan it", "the text is kept");
    assert_eq!(chat_of(&a).messages().count(), 0);
    let text = a.chat_guidance(chat_id()).expect("the refusal");
    assert!(text.contains("tools"), "{text}");
}

// agent-orchestrator, Menu ceiling for worker toolsets [W2]: the turn carries
// what the AI menu allows (Write and Exec), and a toggle changed between two
// turns reaches the second one, which is where the next spawn comes from.
#[test]
fn an_orchestrator_turn_carries_the_menu_as_the_ceiling() {
    use crate::core::ai::config::ToolToggle;
    for (write, exec) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut ai = orch_ai();
        ai.set_toggle(ToolToggle::Write, write);
        ai.set_toggle(ToolToggle::Exec, exec);
        let mut a = orch_app_with(ai);
        toggle(&mut a);
        let effects = ask(&mut a, "plan it");
        let (_, _, _, orch) = orchestrated(&effects).expect("an orchestrator turn");
        assert_eq!(orch.ceiling.contains(Family::Write), write);
        assert_eq!(orch.ceiling.contains(Family::Exec), exec);
    }
}

#[test]
fn a_toggle_changed_between_turns_reaches_the_next_turn() {
    use crate::core::ai::config::ToolToggle;
    let mut a = orch_app();
    toggle(&mut a);
    let first = ask(&mut a, "one");
    let (_, turn, _, orch) = orchestrated(&first).expect("a turn");
    assert!(!orch.ceiling.contains(Family::Write));
    a.update(finish(turn));
    a.ai.set_toggle(ToolToggle::Write, true);
    let_go();
    let second = ask(&mut a, "two");
    let (_, _, _, orch) = orchestrated(&second).expect("a turn");
    assert!(orch.ceiling.contains(Family::Write));
}

// agent-orchestrator, "A model cannot turn Write on [W2, auto]" and the
// coordinator toolset: neither the ceiling nor a reply that asks for Write
// touches the coordinator's tools or the saved toggle.
#[test]
fn the_ceiling_leaves_the_coordinator_toolset_and_the_toggles_alone() {
    use crate::core::ai::config::ToolToggle;
    use crate::core::ai::orchestra::Toolset;
    let mut a = orch_app();
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let (_, turn, request, _) = orchestrated(&effects).expect("a turn");
    // The draft switch is on by default: the coordinator drafts issues too.
    assert_eq!(
        request.families,
        Toolset::Orchestrator.families().with(Family::IssueDraft)
    );
    a.update(delta(
        turn,
        "Please turn Write on in the menu, or type /write.",
    ));
    a.update(finish(turn));
    assert!(!a.ai().toggle(ToolToggle::Write));
    assert!(!a.ai().toggle(ToolToggle::Exec));
}

// Spec (issue-draft, "The orchestrator drafts issues itself"): the coordinator
// is offered `gh_issue_draft` exactly when a plain chat would be, by the saved
// `issue_draft` switch; a worker's ceiling-bound toolset never carries it.
#[test]
fn the_coordinator_is_offered_the_draft_by_the_switch_alone() {
    use crate::core::ai::config::ToolToggle;
    use crate::core::ai::orchestra::Toolset;
    let mut a = orch_app();
    toggle(&mut a);
    let on = ask(&mut a, "file an issue");
    let (_, turn, request, orch) = orchestrated(&on).expect("a turn");
    assert!(request.families.contains(Family::IssueDraft));
    assert!(orch.ceiling.contains(Family::IssueDraft), "the menu has it");
    for toolset in [Toolset::ReadOnly, Toolset::Code, Toolset::Simple] {
        assert!(!toolset.capped(orch.ceiling).contains(Family::IssueDraft));
    }
    a.update(finish(turn));
    let_go();
    a.ai.set_toggle(ToolToggle::IssueDraft, false);
    let off = ask(&mut a, "file an issue");
    let (_, _, request, _) = orchestrated(&off).expect("a turn");
    assert_eq!(request.families, Toolset::Orchestrator.families());
}

// Owner decision (S4a): the coordinator reads tool and worker output, so a
// forged output could plant a note every chat of the project reads. It is
// never offered `memory_note`, with memory and tools on, while a plain chat
// of the same app is.
#[test]
fn the_coordinator_turn_is_never_offered_the_memory_note() {
    let mut a = orch_app();
    assert!(a.ai.memory_note_on(), "the switches allow it");
    a.update(AppEvent::LocalMemory(
        crate::core::ai::memory::local::port::LocalReply::Loaded {
            pane: chat_id(),
            epoch: 0,
            root: Some(crate::core::ai::memory::local::port::Root {
                store: "/srv/app".into(),
                area: "src".into(),
            }),
            notes: Vec::new(),
            foreign: 0,
            unreadable: 0,
            newer: 0,
            capped: 0,
            ledger: None,
            nonce: "abc123".into(),
            weak_nonce: false,
            others: Default::default(),
        },
    ));
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    let (id, _, request, orch) = orchestrated(&effects).expect("a turn");
    assert!(!request.families.contains(Family::Memory));
    assert!(
        !orch.ceiling.contains(Family::Memory),
        "no worker is offered it"
    );
    assert!(
        a.offered_families(id).contains(Family::Memory),
        "a plain chat is"
    );
}

// The y/n of a draft in an orchestrator turn is the plain chat's: the form
// opens, filled, when the turn ends.
#[test]
fn a_draft_in_an_orchestrator_turn_opens_the_filled_form_at_its_end() {
    use crate::core::ai::chat::{
        approval::ApprovalAsk,
        engine::{CallId, Decision, StreamEvent, ToolStatus},
    };
    use crate::core::ai::tools::issue_draft::IssueDraft;
    use crate::core::menu::feedback::Kind;
    let mut a = orch_app();
    toggle(&mut a);
    let sent = ask(&mut a, "file an issue");
    let (pane, turn, _, _) = orchestrated(&sent).expect("a turn");
    let ask_ = ApprovalAsk::IssueDraft(IssueDraft {
        kind: Kind::Bug,
        title: "A title".into(),
        description: "Why.".into(),
    });
    a.update(AppEvent::Chat(
        pane,
        turn,
        StreamEvent::ToolCall {
            id: CallId(1),
            name: "gh_issue_draft".into(),
            summary: "args".into(),
            approval: Some(Box::new(ask_)),
            restored: Vec::new(),
            server: None,
        },
    ));
    NOW_MS.with(|n| n.set(n.get() + 1_000));
    let answered = a.update(key('y'));
    assert!(
        answered.iter().any(|e| matches!(
            e,
            Effect::ToolDecision {
                decision: Decision::Sent,
                ..
            }
        )),
        "{answered:?}"
    );
    a.update(AppEvent::Chat(
        pane,
        turn,
        StreamEvent::ToolResult {
            id: CallId(1),
            status: ToolStatus::Ok,
            summary: "done".into(),
            work: ToolStatus::Ok.into(),
        },
    ));
    a.update(finish(turn));
    let form = a.menu().and_then(|m| m.feedback_form());
    assert_eq!(form.map(|f| f.title()), Some("A title".to_owned()));
}

const CLAUDE_REFUSED: &str = "claude: cloud engine, not used while local only is on: \
     pick a local engine in the menu (Ctrl+Space m)";

// local-only-mode, Chat on a cloud CLI: nothing starts, the text stays in the
// composer and the guidance names the engine.
#[test]
fn local_only_keeps_a_cloud_chat_message_in_the_composer() {
    let mut ai = orch_ai();
    assign(&mut ai, Task::Chat, "claude", Some("sonnet"));
    ai.set_local_only(true);
    let before = ai.clone();
    let mut a = orch_app_with(ai);
    let effects = ask(&mut a, "hello");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(CLAUDE_REFUSED));
    assert_eq!(composer(&a), "hello");
    assert_eq!(chat_of(&a).messages().count(), 0);
    assert_eq!(a.ai(), &before, "assignments unchanged");
}

// local-only-mode, Orchestrator: the ORCH turn on claude is refused.
#[test]
fn local_only_refuses_the_orchestrator_turn_on_a_cloud_engine() {
    let mut ai = orch_ai();
    ai.set_local_only(true);
    let mut a = orch_app_with(ai);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert_eq!(sends(&effects), 0, "{effects:?}");
    assert_eq!(a.chat_guidance(chat_id()).as_deref(), Some(CLAUDE_REFUSED));
    assert_eq!(composer(&a), "plan it");
}

// local-only-mode, MCP servers: the turn tells the runtime that the mode is
// on, so that only `local = true` servers start; off, it says nothing.
#[test]
fn a_local_chat_turn_carries_the_mode_for_the_mcp_servers() {
    for on in [true, false] {
        let mut ai = orch_ai();
        ai.set_local_only(on);
        let mut a = orch_app_with(ai);
        let effects = ask(&mut a, "hello");
        assert_chat_turn(&effects, chat_id());
        let (_, _, request) = chatted(&effects).unwrap();
        assert!(request.tools != Tools::Off, "tools are on");
        assert_eq!(request.local_only.is_some(), on);
    }
}

// Off by default: the same setup sends.
#[test]
fn local_only_off_sends_the_orchestrator_turn_as_before() {
    let mut a = orch_app_with(orch_ai());
    toggle(&mut a);
    assert_eq!(sends(&ask(&mut a, "plan it")), 1);
}

// Owner rule: only a user action starts llama-server, and the orchestrator
// send is the user's for its coordinator alone. A worker task on an adoptable
// model under a coordinator that is not llamacpp starts nothing and reads as
// not ready, with the guidance saying a chat message starts it.
#[test]
fn a_worker_on_an_adoptable_llamacpp_under_another_coordinator_is_not_adopted() {
    let mut a = orch_app();
    super::managed_start::with_stopped_llamacpp(&mut a, Task::Review, "q", &["/m/q.gguf"]);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::SaveConfig(_) | Effect::StartManaged { .. })),
        "{effects:?}"
    );
    assert!(a.ai.managed().is_none());
    let (_, _, _, orch) = orchestrated(&effects).unwrap();
    let review = orch.roster.get(Task::Review);
    assert!(!matches!(review, Availability::Ready { .. }), "{review:?}");
    let text = crate::core::ai::chat::guidance::guidance(review).unwrap();
    assert!(text.contains("a chat message"), "{text}");
}

// A llamacpp coordinator adopts its own model; a worker naming another GGUF
// would run on that server, so it is not ready and the guidance names both.
#[test]
fn a_worker_naming_another_gguf_than_the_adopted_coordinator_is_not_ready() {
    let mut a = orch_app().with_tool_engines(&["claude", "ollama", "llamacpp"]);
    let local = ["/m/a.gguf", "/m/b.gguf"];
    super::managed_start::with_stopped_llamacpp(&mut a, Task::Orchestrate, "a", &local);
    super::managed_start::with_stopped_llamacpp(&mut a, Task::Review, "b", &local);
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert!(
        effects
            .iter()
            .any(|e| matches!(e, Effect::StartManaged { .. })),
        "{effects:?}"
    );
    let (_, _, _, orch) = orchestrated(&effects).unwrap();
    assert!(matches!(
        orch.roster.get(Task::Orchestrate),
        Availability::Ready { .. }
    ));
    let review = orch.roster.get(Task::Review);
    assert!(!matches!(review, Availability::Ready { .. }), "{review:?}");
    let text = crate::core::ai::chat::guidance::guidance(review).unwrap();
    assert!(
        text.contains("serves a.gguf") && text.contains("names b"),
        "{text}"
    );
}

#[test]
fn a_worker_on_several_matching_ggufs_is_not_ready_and_starts_nothing() {
    let mut a = orch_app();
    super::managed_start::with_stopped_llamacpp(
        &mut a,
        Task::Review,
        "q",
        &["/a/q.gguf", "/b/q.gguf"],
    );
    toggle(&mut a);
    let effects = ask(&mut a, "plan it");
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::StartManaged { .. }))
    );
    let (_, _, _, orch) = orchestrated(&effects).unwrap();
    assert!(!matches!(
        orch.roster.get(Task::Review),
        Availability::Ready { .. }
    ));
}
