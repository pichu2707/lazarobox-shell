# Chat Notify Specification

## Purpose

When a chat answer (or a summary run) finishes and the user is not looking at it, lazarobox asks the host terminal for one bell. The decision is a pure function of the focused pane, the tracked window focus and how the turn ended; the bell is a single BEL byte written after the frame, and terminal focus reporting is a restored terminal mode. The feature is opt-in (`[ai] notify`, see configuration and config-menu). Tags: [auto] = `cargo test`; [manual] = checked by hand in a real terminal.

## Requirements

### Requirement: The bell decision is pure
`should_bell(focused_pane, window_focused, pane, ended, enabled)` MUST return `true` exactly when `enabled` is true, `ended` is `Done` or `Error`, and (`pane != focused_pane` OR `!window_focused`). `Cancelled` never bells. It performs no IO.

#### Scenario: Disabled never rings [auto]
- GIVEN `enabled = false`
- WHEN any pane/focus/ended combination is evaluated
- THEN the result is `false`

#### Scenario: Watched answer is silent [auto]
- GIVEN `enabled`, `pane == focused_pane`, `window_focused`
- WHEN the answer is `Done` or `Error`
- THEN the result is `false`

#### Scenario: Other pane rings [auto]
- GIVEN `enabled`, `pane != focused_pane`, `window_focused`
- WHEN the answer is `Done` or `Error`
- THEN the result is `true`

#### Scenario: Unfocused window rings [auto]
- GIVEN `enabled`, `pane == focused_pane`, `!window_focused`
- WHEN the answer is `Done` or `Error`
- THEN the result is `true`

#### Scenario: Cancel is silent [auto]
- GIVEN `enabled`, an unwatched pane
- WHEN the end is `Cancelled`
- THEN the result is `false`

### Requirement: A finished live turn asks for one bell
When a chat turn ends (final `Done`, an error event, or the answer cap) the app MUST emit `Effect::Bell` if `should_bell` holds with the active tab's focused pane and the tracked window focus, and no effect otherwise. This applies to normal answers and to summary runs. Events of a stale turn, of an idle pane, or after a cancel end nothing and MUST NOT bell. A second final event of the same turn MUST NOT bell again.

#### Scenario: Answer finishes in an unfocused pane [auto]
- GIVEN notify on and a streaming chat pane that is not the focused pane
- WHEN `Done` arrives
- THEN exactly one `Effect::Bell` is returned

#### Scenario: Answer finishes in the focused pane of a focused window [auto]
- GIVEN notify on and the chat is the focused pane
- WHEN `Done` arrives
- THEN no `Effect::Bell` is returned

#### Scenario: Window blurred [auto]
- GIVEN notify on, the chat is focused and `WindowFocus(false)` was received
- WHEN `Done` arrives
- THEN one `Effect::Bell` is returned; after `WindowFocus(true)` none

#### Scenario: Error and summary [auto]
- GIVEN notify on and an unwatched pane streaming an answer, then another running a summary
- WHEN an error arrives for the first and `Done` for the summary
- THEN each returns one `Effect::Bell`

#### Scenario: Cancel and stale events [auto]
- GIVEN notify on and an unwatched streaming pane
- WHEN the user cancels, and then a late `Done` or `Error` of that turn arrives
- THEN no `Effect::Bell` is ever returned

#### Scenario: Duplicate final event [auto]
- GIVEN an unwatched turn that already rang
- WHEN a second `Done` of the same turn arrives
- THEN no `Effect::Bell` is returned

#### Scenario: Notify off [auto]
- GIVEN notify off (the default)
- WHEN an unwatched answer finishes
- THEN no `Effect::Bell` is returned

### Requirement: Window focus is tracked
`AppEvent::WindowFocus(bool)` sets the tracked window focus, which starts as focused. It never marks the screen dirty. Its only effect is the focus report of a pane that asked for one (see terminal-session). The runtime MUST map crossterm `FocusGained` / `FocusLost` to it.

#### Scenario: Focus events map [auto]
- GIVEN crossterm `FocusGained` and `FocusLost`
- WHEN mapped to app events
- THEN they become `WindowFocus(true)` and `WindowFocus(false)`

#### Scenario: Unsupported reporting [auto]
- GIVEN no focus event ever arrived
- WHEN an answer ends in the focused pane
- THEN the window counts as focused and no bell is requested

### Requirement: The bell is written after the frame
The runtime MUST turn `Effect::Bell` into one BEL byte (`0x07`) appended to the pending host bytes after the draw of the tick, written by the same writer that flushes OSC 52. Several bells requested in the same tick MUST produce one BEL. Nothing is written to any PTY.

#### Scenario: Bell is staged, not written at once [auto]
- GIVEN `Effect::Bell` applied by the registry
- WHEN no flush has happened yet
- THEN the registry writes nothing to any PTY and the host bytes are written only by the flush

#### Scenario: Coalescing [auto]
- GIVEN two `Effect::Bell` in the same tick
- WHEN the host bytes are staged for the flush
- THEN exactly one `\x07` is pending

#### Scenario: Ordered after other host bytes [auto]
- GIVEN pending OSC 52 bytes and a bell
- WHEN the flush runs
- THEN the OSC 52 bytes come first and the BEL last, in one write

### Requirement: Focus reporting is a restored terminal mode
The runtime MUST enable focus reporting after raw mode starts and MUST disable it in `restore_to`, which also runs in the panic hook.

#### Scenario: Restore disables focus reporting [auto]
- GIVEN `restore_to` writing to a buffer
- WHEN it finishes
- THEN the buffer holds the disable sequence `\x1b[?1004l`

### Requirement: End-to-end in a real terminal
#### Scenario: Kitty rings once when unwatched [manual]
- GIVEN Kitty, notify on, a long chat answer streaming
- WHEN the user switches to another pane or another window and the answer finishes
- THEN the bell rings once; looking at the chat when it finishes gives no bell

### Requirement: Agent alerts reuse the notify decision (S3)
Agent alerts MUST be a desktop notice plus sound through `Effect::Notify`, under the same enable switch (`[ai] notify`, off by default) and the same "not watched" rule as the end-of-turn notice: an alert fires only when the agent's pane is not the focused pane of the active tab, or the window is not focused. An alert about an agent the user is looking at MUST NOT fire. With notify off, no alert fires. No terminal BEL is written for an alert, except in `[ai] notify = "bell"` mode (owner decision), where an alert rings the bell and a grouped alert rings once. Alerts need no new config key.

Alerts fire on these transitions, detected in the app when an agent changes state:
- an agent starts waiting for an approval;
- an agent fails;
- a worker finishes (`done`).

An alert MUST fire once per transition: a state that is only re-read on a redraw, a repeated event of the same turn, or a stale event MUST NOT alert again. A cancel by the user and a `timed out` or `cancelled` worker end MUST NOT alert. The text is fixed, short and never includes message content, command text, paths or tool arguments: it names the kind (waiting for you, failed, finished) and, at most, the tab and pane number.

#### Scenario: Approval wait in an unwatched pane [auto]
- GIVEN notify on and a streaming chat that is not the focused pane
- WHEN a tool approval becomes pending in it
- THEN exactly one `Effect::Notify` is returned and no `Effect::Bell`

#### Scenario: Approval wait in the watched pane [auto]
- GIVEN notify on, the chat is the focused pane and the window is focused
- WHEN a tool approval becomes pending
- THEN no alert is returned

#### Scenario: Window blurred [auto]
- GIVEN notify on, the chat is focused and `WindowFocus(false)` was received
- WHEN a tool approval becomes pending
- THEN one alert is returned; after `WindowFocus(true)` none

#### Scenario: Failure alerts [auto]
- GIVEN notify on and an unwatched chat streaming
- WHEN its turn ends in an error
- THEN one alert reading as a failure is returned (and the end-of-turn notice of that same event is not doubled: one notice per event)

#### Scenario: Notify off [auto]
- GIVEN notify off (the default)
- WHEN an approval becomes pending, an agent fails and a worker finishes, all unwatched
- THEN no alert is returned

#### Scenario: Cancel and stale events [auto]
- GIVEN notify on and an unwatched agent
- WHEN the user cancels it, and a late event of that turn arrives
- THEN no alert is ever returned

#### Scenario: Redraw does not re-alert [auto]
- GIVEN an approval that already alerted and is still pending
- WHEN the screen is redrawn and the overview is opened
- THEN no further alert is returned

#### Scenario: Text holds no content [auto]
- GIVEN an approval whose command contains `secret-token` and a worker whose task contains it
- WHEN the alerts are built
- THEN no alert text contains `secret-token`, a path or a tool argument

### Requirement: Worker finish alerts are grouped (S3)
Alerts for workers that finish within a short window (about 5 seconds) MUST be grouped into one notice. The window opens at the first finish that would alert; finishes that would alert and arrive inside it are counted, and when it closes one notice is emitted: the single-worker text for one finish, a text with the count for several (for example `3 workers finished`). The window MUST be driven by an injected clock in tests. A finish that would not alert (watched pane, notify off) MUST NOT open a window or be counted. Approval-wait and failure alerts are not grouped with worker finishes and MUST NOT wait for the window. A finish after the window closed MUST open a new window.

#### Scenario: Three finishes, one notice [auto]
- GIVEN notify on and three workers of an unwatched run that finish within 3 seconds
- WHEN the window closes
- THEN exactly one `Effect::Notify` is emitted and its text carries the count 3

#### Scenario: One finish, one notice [auto]
- GIVEN notify on and one unwatched worker that finishes
- WHEN the window closes
- THEN one notice with the single-worker text is emitted

#### Scenario: Separate windows [auto]
- GIVEN two worker finishes 10 seconds apart
- WHEN each window closes
- THEN two notices are emitted, one per finish

#### Scenario: Watched finish is not counted [auto]
- GIVEN two unwatched finishes and one finish of a worker in the focused pane inside the same window
- WHEN the window closes
- THEN the notice carries the count 2

#### Scenario: Wait alert is not delayed [auto]
- GIVEN an open grouping window and an approval that becomes pending in another unwatched pane
- WHEN the approval is detected
- THEN its alert is emitted at once and the window is unaffected

#### Scenario: Several alerts in one update [auto]
- GIVEN an approval wait, a failure and a grouped worker notice due in the same tick
- WHEN the effects are applied
- THEN urgent alerts (a wait, a failure) of one update are folded into one notice, deduplicated per pane and kind: one alert reads with its fixed text and several read `N agents need you`, where `N` counts every distinct alert, so none is lost
- AND a grouped worker notice that is due stays its own notice

### Requirement: Alerts and the agent overview agree (S3)
When an alert fires for an agent, the overview opened afterwards MUST show that agent in the state the alert named (`waiting`, `failed` or `done`) and, for a waiting agent, with the mark. Opening the overview MUST NOT clear or re-fire an alert.

#### Scenario: Alert then overview [auto]
- GIVEN an alert for an approval wait in an unwatched pane
- WHEN the overview is opened
- THEN the first row is that agent, `waiting`, marked, and no new alert is emitted

#### Scenario: Notice on a real desktop [manual]
- GIVEN a desktop with notifications, notify on, an orchestra run of three workers started in tab 1 and the user in tab 2
- WHEN the workers finish within the window and, in another run, a worker asks for an approval
- THEN one desktop notice with sound shows for the three finishes, one for the approval, and no terminal BEL is heard (outside `bell` mode)
