//! The statusline and the guidance of a live chat pane, end to end through
//! `ui::render`.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{Terminal, backend::TestBackend};

use super::*;
use crate::{
    app::{AppEvent, Effect},
    core::ai::{
        Detection, EngineState, Status,
        chat::engine::{Finish, StreamEvent},
        config::{AiConfig, Assignment, Task},
    },
};

const COLS: u16 = 120;
const ROWS: u16 = 8;

fn key(c: char, mods: KeyModifiers) -> AppEvent {
    AppEvent::Key(KeyEvent::new(KeyCode::Char(c), mods))
}

fn keys(app: &mut App, text: &str) {
    for c in text.chars() {
        app.update_settled(key(c, KeyModifiers::NONE));
    }
}

fn prefixed(app: &mut App, text: &str) {
    app.update(key(' ', KeyModifiers::CONTROL));
    keys(app, text);
}

fn ollama() -> AiConfig {
    let mut ai = AiConfig::default();
    ai.set(
        Task::Chat,
        Assignment {
            engine: Some("ollama".into()),
            model: Some("llama3:8b".into()),
        },
    );
    ai
}

fn ready_detection() -> Detection {
    Detection {
        engines: vec![EngineState {
            binary: None,
            id: "ollama",
            status: Status::Available,
            models: vec!["llama3:8b".into()],
            version: None,
            model_labels: Vec::new(),
            diagnostics: Default::default(),
        }],
        ..Default::default()
    }
}

/// An app with a ready engine and a focused chat opened from `/srv/app`.
fn chat_app() -> App {
    let mut app = App::new(COLS, ROWS)
        .with_env(Some("/bin/zsh"), None, "/srv/app".into())
        .with_ai(ollama());
    app.update(AppEvent::EnginesDetected(ready_detection()));
    prefixed(&mut app, "c");
    app.update(AppEvent::PromptReady(
        chat_id(),
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    app
}

fn chat_id() -> crate::core::layout::PaneId {
    crate::core::layout::PaneId::for_test(2)
}

/// Sends a message from the chat and returns the turn.
fn send(app: &mut App, text: &str) -> u64 {
    keys(app, text);
    let effects = app.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )));
    match effects.as_slice() {
        [Effect::ChatSend { turn, .. }] => *turn,
        other => panic!("expected one ChatSend, got {other:?}"),
    }
}

fn rows(app: &App) -> Vec<String> {
    let theme = LazaroboxTheme::default();
    let mut terminal = Terminal::new(TestBackend::new(COLS, ROWS)).unwrap();
    terminal.draw(|frame| render(frame, app, &theme)).unwrap();
    let buf = terminal.backend().buffer().clone();
    (0..ROWS)
        .map(|y| (0..COLS).map(|x| buf[(x, y)].symbol()).collect())
        .collect()
}

fn status(app: &App) -> String {
    rows(app).pop().unwrap()
}

#[test]
fn a_focused_chat_shows_chat_the_origin_cwd_and_the_engine() {
    let app = chat_app();
    let line = status(&app);
    assert!(
        line.contains("CHAT") && !line.contains("TERMINAL"),
        "{line}"
    );
    assert!(line.contains("/srv/app"), "{line}");
    assert!(line.contains("ollama › llama3:8b"), "{line}");
}

#[test]
fn moving_focus_to_the_shell_brings_terminal_and_the_shell_name_back() {
    let mut app = chat_app();
    prefixed(&mut app, "h");
    let line = status(&app);
    assert!(line.contains("TERMINAL") && line.contains("zsh"), "{line}");
    assert!(!line.contains("ollama"), "{line}");
}

#[test]
fn prefix_over_a_chat_reads_prefix() {
    let mut app = chat_app();
    app.update(key(' ', KeyModifiers::CONTROL));
    let line = status(&app);
    assert!(line.contains("PREFIX") && !line.contains("CHAT"), "{line}");
}

#[test]
fn the_guidance_is_drawn_in_the_chat_pane() {
    let mut app = App::new(COLS, ROWS).with_env(Some("/bin/zsh"), None, "/srv".into());
    app.update(AppEvent::EnginesDetected(Detection::default()));
    prefixed(&mut app, "c");
    let all = rows(&app).join("\n");
    assert!(all.contains("No engine assigned to chat"), "{all}");
    assert!(status(&app).contains("no engine"));
}

#[test]
fn a_ready_chat_draws_no_guidance() {
    let all = rows(&chat_app()).join("\n");
    assert!(
        !all.contains("No engine") && !all.contains("checking"),
        "{all}"
    );
}

#[test]
fn no_stream_means_no_indicator_in_any_mode() {
    let mut app = chat_app();
    for _ in 0..3 {
        let line = status(&app);
        assert!(!line.contains('▰') && !line.contains("thinking"), "{line}");
        app.update(key(' ', KeyModifiers::CONTROL));
    }
}

#[test]
fn a_running_stream_shows_the_indicator_and_the_phase_flips() {
    // A known window keeps the unknown-window notice off the status line.
    let mut app = windowed_app(Some(100_000));
    let turn = send(&mut app, "hi");
    let line = status(&app);
    assert!(line.contains("▰▰▰") && line.contains("thinking"), "{line}");
    assert!(line.contains("llama3:8b") && line.contains("0s"), "{line}");
    assert!(line.contains("CHAT") && line.contains("/srv/app"), "{line}");
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Delta("Hello".into()),
    ));
    assert!(status(&app).contains("answering"));
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    let line = status(&app);
    assert!(!line.contains('▰') && !line.contains("answering"), "{line}");
}

#[test]
fn the_indicator_shows_in_prefix_with_a_shell_focused_and_in_the_menu() {
    let mut app = chat_app();
    send(&mut app, "hi");
    prefixed(&mut app, "h");
    assert!(status(&app).contains("thinking"), "shell focused");
    app.update(key(' ', KeyModifiers::CONTROL));
    let line = status(&app);
    assert!(
        line.contains("PREFIX") && line.contains("thinking"),
        "{line}"
    );
    app.update(key('m', KeyModifiers::NONE));
    let line = status(&app);
    assert!(line.contains("MENU") && line.contains("thinking"), "{line}");
}

#[test]
fn a_stream_in_another_tab_is_shown() {
    let mut app = chat_app();
    send(&mut app, "hi");
    prefixed(&mut app, "tn");
    let line = status(&app);
    assert!(
        line.contains("TERMINAL") && line.contains("thinking"),
        "{line}"
    );
}

#[test]
fn several_streams_show_the_focused_one_and_the_count() {
    let mut app = chat_app();
    send(&mut app, "first");
    prefixed(&mut app, "c");
    let second = app.focused();
    assert_ne!(second, chat_id());
    app.update(AppEvent::PromptReady(
        second,
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    send(&mut app, "second");
    assert!(status(&app).contains("+1"), "{}", status(&app));
    prefixed(&mut app, "wq");
    app.update(key('y', KeyModifiers::NONE));
    assert!(!status(&app).contains("+1"), "{}", status(&app));
}

#[test]
fn the_frame_moves_the_lit_segment() {
    let mut app = chat_app();
    send(&mut app, "hi");
    let first = status(&app);
    app.update(AppEvent::AnimTick);
    let second = status(&app);
    assert_ne!(first, second);
    assert!(second.contains("━▰▰▰━━━━"), "{second}");
}

// 10.7: the memory segment through `ui::render` -----------------------------------

fn memory_ai() -> AiConfig {
    let mut ai = ollama();
    ai.memory = crate::core::ai::config::MemoryConfig {
        enabled: true,
        acknowledged: true,
        ..Default::default()
    };
    ai
}

fn memory_app() -> App {
    let mut app = App::new(COLS, ROWS)
        .with_env(Some("/bin/zsh"), None, "/srv/app".into())
        .with_ai(memory_ai());
    app.update(AppEvent::EnginesDetected(ready_detection()));
    prefixed(&mut app, "c");
    app
}

#[test]
fn the_memory_segment_follows_the_state_of_the_chat() {
    use crate::core::ai::memory::{
        port::{MemReply, Reason},
        reply::ProjectError,
    };
    let mut app = memory_app();
    assert!(
        status(&app).contains("ollama › llama3:8b · mem: checking"),
        "{}",
        status(&app)
    );
    app.update(AppEvent::Memory(MemReply::Project {
        pane: chat_id(),
        epoch: 0,
        result: Ok("lazarobox-shell".into()),
    }));
    assert!(status(&app).contains("· mem: ready"), "{}", status(&app));

    let mut app = memory_app();
    app.update(AppEvent::Memory(MemReply::Unavailable {
        epoch: None,
        pane: Some(chat_id()),
        reason: Reason::NotRunning,
    }));
    assert!(
        status(&app).contains("· mem: unavailable"),
        "{}",
        status(&app)
    );

    let mut app = memory_app();
    app.update(AppEvent::Memory(MemReply::Project {
        pane: chat_id(),
        epoch: 0,
        result: Err(ProjectError::NotGit),
    }));
    assert!(
        status(&app).contains("· mem: unavailable"),
        "{}",
        status(&app)
    );
}

#[test]
fn memory_off_and_a_shell_pane_show_no_memory_text() {
    let line = status(&chat_app());
    assert!(!line.contains("mem:"), "memory off: {line}");
    let mut app = memory_app();
    prefixed(&mut app, "h");
    let line = status(&app);
    assert!(
        line.contains("zsh") && !line.contains("mem:"),
        "shell: {line}"
    );
}

// chat-memory S1 / S2: the context fill ----------------------------------------

/// What the default tool families (and the memory note) weigh in the budget
/// of a turn.
fn tools_reserve() -> usize {
    crate::core::ai::chat::adapters::tools_reserve_tokens(
        ollama()
            .families()
            .with(crate::core::ai::tools::registry::Family::Memory),
    )
}

/// A chat whose engine reports a context window of `window` tokens.
fn windowed_app(window: Option<usize>) -> App {
    let mut app = App::new(COLS, ROWS)
        .with_env(Some("/bin/zsh"), None, "/srv/app".into())
        .with_ai(ollama());
    let mut detection = ready_detection();
    detection.model_facts = vec![crate::core::ai::ModelFacts {
        engine: "ollama",
        name: "llama3:8b".into(),
        params: None,
        digest: None,
        tools: crate::core::ai::marks::Tools::Yes,
        window,
        cloud: false,
    }];
    app.update(AppEvent::EnginesDetected(detection));
    prefixed(&mut app, "c");
    app.update(AppEvent::PromptReady(
        chat_id(),
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    app
}

#[test]
fn a_chat_shows_no_fill_before_its_first_send() {
    assert!(!status(&windowed_app(Some(10_000))).contains("context"));
}

#[test]
fn the_fill_is_the_share_of_the_engines_window_after_a_send() {
    let mut app = windowed_app(Some(10_000));
    send(&mut app, "hi");
    // 1 history + 2 system + the tools reserve of the default families.
    let used = 3 + tools_reserve();
    let line = status(&app);
    let expected = format!("ollama › llama3:8b · context {}%", used * 100 / 10_000);
    assert!(line.contains(&expected), "{line}");
}

#[test]
fn without_a_window_there_is_no_fill_to_show() {
    let mut app = windowed_app(None);
    send(&mut app, "hi");
    let line = status(&app);
    assert!(!line.contains("· context"), "{line}");
    // What is shown instead is the notice that the characters rule the turn.
    assert!(line.contains("window unknown"), "{line}");
}

#[test]
fn a_smaller_window_fills_faster() {
    let mut app = windowed_app(Some(3_000));
    send(&mut app, "hi");
    let line = status(&app);
    let expected = format!("context {}%", (3 + tools_reserve()) * 100 / 3_000);
    assert!(line.contains(&expected), "{line}");
}

#[test]
fn a_shell_pane_shows_no_fill() {
    let mut app = windowed_app(Some(10_000));
    send(&mut app, "hi");
    prefixed(&mut app, "h");
    assert!(!status(&app).contains("context"));
}

#[test]
fn snapshot_a_chat_status_with_the_context_fill() {
    let mut app = windowed_app(Some(10_000));
    send(&mut app, "hi");
    insta::assert_snapshot!("chat_status_context_fill", status(&app).trim_end());
}

// chat-memory review fixes: the window reaches the turn through `send_text`,
// and a failing llama-server asks for a fresh probe ----------------------------

/// Types `text`, presses Enter and returns what the app asked for.
fn submit(app: &mut App, text: &str) -> Vec<Effect> {
    keys(app, text);
    app.update(AppEvent::Key(KeyEvent::new(
        KeyCode::Enter,
        KeyModifiers::NONE,
    )))
}

fn sent_messages(effects: &[Effect]) -> usize {
    match effects {
        [Effect::ChatSend { request, .. }] => request.messages.len(),
        other => panic!("expected one ChatSend, got {other:?}"),
    }
}

fn answer(app: &mut App, turn: u64) {
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Delta("a".repeat(400)),
    ));
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
}

/// The messages the second request of a chat carries after a long first
/// exchange, with `window` as the engine's reported window.
fn second_request_messages(window: Option<usize>) -> usize {
    let mut app = windowed_app(window);
    let first = submit(&mut app, &"q".repeat(400));
    let [Effect::ChatSend { turn, .. }] = first.as_slice() else {
        panic!("one ChatSend: {first:?}");
    };
    answer(&mut app, *turn);
    sent_messages(&submit(&mut app, &"w".repeat(400)))
}

#[test]
fn the_detected_window_sizes_the_turn_sent_by_the_app() {
    // Unknown: the character cap keeps the whole exchange (3 messages).
    assert_eq!(second_request_messages(None), 3);
    // 1000 * 75% = 750 tokens, less the tools reserve: no room, so only the
    // newest message goes.
    assert_eq!(second_request_messages(Some(1_000)), 1);
    // A roomy window keeps everything.
    assert_eq!(second_request_messages(Some(100_000)), 3);
}

/// An app whose chat is on llama-server, with its window detected.
fn llamacpp_app() -> App {
    let mut ai = AiConfig::default();
    ai.set(
        Task::Chat,
        Assignment {
            engine: Some("llamacpp".into()),
            model: Some("qwen".into()),
        },
    );
    let mut detection = ready_detection();
    detection.engines[0].id = "llamacpp";
    detection.engines[0].models = vec!["qwen".into()];
    detection.windows = vec![("llamacpp", 16_384)];
    let mut app = App::new(COLS, ROWS)
        .with_env(Some("/bin/zsh"), None, "/srv/app".into())
        .with_ai(ai);
    app.update(AppEvent::EnginesDetected(detection.clone()));
    prefixed(&mut app, "c");
    app.update(AppEvent::PromptReady(
        chat_id(),
        crate::core::ai::chat::prompts::Resolved {
            text: "system".into(),
            notices: Vec::new(),
        },
    ));
    // Opening the chat started a detection: let it end, so a new one can.
    app.update(AppEvent::EnginesDetected(detection));
    app
}

#[test]
fn a_llama_server_error_asks_to_detect_the_window_again() {
    let mut app = llamacpp_app();
    let effects = submit(&mut app, "hi");
    let [Effect::ChatSend { turn, .. }] = effects.as_slice() else {
        panic!("one ChatSend: {effects:?}");
    };
    let effects = app.update(AppEvent::Chat(
        chat_id(),
        *turn,
        StreamEvent::Error(crate::core::ai::chat::engine::ChatError::Failed(
            "connection refused".into(),
        )),
    ));
    assert!(effects.contains(&Effect::DetectEngines), "{effects:?}");
}

#[test]
fn another_engines_error_or_a_clean_end_detects_nothing() {
    let mut app = llamacpp_app();
    let effects = submit(&mut app, "hi");
    let [Effect::ChatSend { turn, .. }] = effects.as_slice() else {
        panic!("one ChatSend: {effects:?}");
    };
    let effects = app.update(AppEvent::Chat(
        chat_id(),
        *turn,
        StreamEvent::Done(Finish::Stop),
    ));
    assert!(!effects.contains(&Effect::DetectEngines), "{effects:?}");

    let mut app = windowed_app(Some(10_000));
    // No detection in flight, so only the engine keeps a new one away.
    app.update(AppEvent::EnginesDetected(ready_detection()));
    let effects = submit(&mut app, "hi");
    let [Effect::ChatSend { turn, .. }] = effects.as_slice() else {
        panic!("one ChatSend: {effects:?}");
    };
    let effects = app.update(AppEvent::Chat(
        chat_id(),
        *turn,
        StreamEvent::Error(crate::core::ai::chat::engine::ChatError::Failed(
            "boom".into(),
        )),
    ));
    assert!(!effects.contains(&Effect::DetectEngines), "{effects:?}");
}

// #556: the next turn reserves what the external tools of the last one
// weighed, beside the built-in tools.
#[test]
fn the_next_send_reserves_the_external_tools_the_last_turn_reported() {
    let mut app = windowed_app(Some(10_000));
    let turn = send(&mut app, "hi");
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::ExternalTools(5_000),
    ));
    app.update(AppEvent::Chat(
        chat_id(),
        turn,
        StreamEvent::Done(Finish::Stop),
    ));
    send(&mut app, "hi");
    let line = status(&app);
    // 2 history + 2 system + the built-in reserve + 5000 external.
    let expected = format!("context {}%", (4 + tools_reserve() + 5_000) * 100 / 10_000);
    assert!(line.contains(&expected), "{line}");
}

#[test]
fn local_only_starts_the_right_side_of_the_real_status_row() {
    let mut ai = ollama();
    ai.set_local_only(true);
    let mut app = App::new(COLS, ROWS)
        .with_env(Some("/bin/zsh"), None, "/srv/app".into())
        .with_ai(ai);
    app.update(AppEvent::EnginesDetected(ready_detection()));
    prefixed(&mut app, "c");
    let line = status(&app);
    assert!(line.contains("local only · ollama › llama3:8b"), "{line}");
    assert!(!status(&chat_app()).contains("local only"));
}
