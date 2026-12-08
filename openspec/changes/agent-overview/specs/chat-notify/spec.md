# Chat Notify Delta: agent overview

Delta for `openspec/specs/chat-notify/spec.md`. Slice S3.

Note: the base spec still describes the BEL bell (`should_bell`, `Effect::Bell`). The app already sends a desktop notice plus sound through `Effect::Notify` under `should_notify` (`core/ai/chat/notify.rs`) and writes a terminal BEL only in the owner's `bell` mode, because the BEL does not reach the user inside lazarobox otherwise. This delta is written against that current behavior; reconciling the base text is left to archive.

## ADDED Requirements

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
