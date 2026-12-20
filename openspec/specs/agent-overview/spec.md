# Agent Overview Specification

## Purpose

One read-only overlay that gathers lazarobox's own agents (built-in chat panes and orchestra workers) across every tab, so the user sees which one works, which one waits for them and where it is. Slices: S1 rows, overlay, selection and jump; S2 approve and deny from the panel; S3 alerts (the alert triggers live in chat-notify). Tags: [auto] = `cargo test` (pure model, `TestBackend`); [manual] = real machine.

Terms: "agent" = a built-in chat pane or an orchestra worker of lazarobox. "Row" = one agent in the overlay. "Waiting" = the agent has a pending approval and cannot go on without the user. "Full-view ask" = an approval the chat must show in full (an ask whose kind needs the full view, for example a folder, batch or panes ask).

## Requirements

### Requirement: Agent rows (S1)
The overview MUST list one row per built-in chat pane and one per orchestra worker, across every tab and pane of the app, and nothing else. Agents outside lazarobox (CLI agents in terminal panes, other processes) MUST NOT appear. A row MUST show: the state, the engine and model, the tab and pane, the folder and the elapsed time in that state, and a mark when the agent is waiting for the user. The state MUST be one of: `waiting` (approval pending), `working`, `idle`, `done`, `failed`, `cancelled`, `timed out`. A row MUST NOT hold message content: no transcript text, no prompt, no tool argument other than the ask summary of S2, no model output. Row text MUST be sanitized text. A row MUST also show the task it belongs to, when its agent is linked to a task (see agent-launch): the task id, and the task title cut with `…`. An agent with no task MUST show no task field. The task id and title are user-authored text, MUST be sanitized, and are NOT message content; the rule that a row holds no transcript, prompt, tool argument (other than the ask summary of S2) or model output is unchanged. Terminal agents launched from the task board (`claude`, `codex`, `gemini`, `opencode`) are processes in terminal panes, MUST NOT have a row here and appear only on the task board. The row model and its ordering are pure and need no IO.

#### Scenario: Chats and workers across tabs [auto]
- GIVEN two chat panes on two tabs and an orchestra run of three workers
- WHEN the overview is opened
- THEN five rows are listed, each with state, engine and model, tab and pane, folder and elapsed time

#### Scenario: Only lazarobox agents [auto]
- GIVEN a shell pane running `claude` and a chat pane
- WHEN the overview is opened
- THEN only the chat pane has a row

#### Scenario: Rows hold no content [auto]
- GIVEN a chat whose transcript holds `secret-token` and a worker whose task text holds `secret-token`
- WHEN the rows are built and rendered
- THEN no row field and no rendered cell contains `secret-token`

#### Scenario: Every state has a label [auto]
- GIVEN agents in each of the seven states
- WHEN the rows are rendered
- THEN each row shows its own state label, and only `waiting` rows carry the mark

#### Scenario: Empty overview [auto]
- GIVEN no chat pane and no worker
- WHEN the overview is opened
- THEN the overlay shows one line saying there are no agents and `Esc` closes it

#### Scenario: Row shows its task [auto]
- GIVEN a chat linked to task 7 titled `Fix login`
- WHEN the overview is built and rendered
- THEN the row shows `#7` and the title

#### Scenario: Unlinked chat has no task field [auto]
- GIVEN a chat linked to no task
- WHEN the row is rendered
- THEN no task field shows

#### Scenario: Task title cut first [auto, TestBackend + insta]
- GIVEN rows with long task titles, folders and models in an 80x24 terminal
- WHEN rendered
- THEN no row is wider than 80 columns, the title is cut before the folder, and the task id, state, mark, tab and pane and elapsed time are intact

#### Scenario: Terminal agents stay off the overview [auto]
- GIVEN a `claude` terminal agent launched from the board and a linked chat
- WHEN the overview is opened
- THEN only the chat has a row

### Requirement: Row order (S1)
Rows MUST be ordered: waiting first, then working, then all other states. Within a group the order MUST be stable and not depend on redraw timing (tab, then pane, then worker index). Elapsed time MUST count from the instant the agent entered its current state and MUST be derived from an injected clock in tests.

#### Scenario: Waiting first [auto]
- GIVEN an idle chat, a working worker and a waiting chat
- WHEN the rows are ordered
- THEN the order is the waiting chat, the working worker, the idle chat

#### Scenario: Stable inside a group [auto]
- GIVEN three working workers
- WHEN the rows are ordered twice with different clocks
- THEN the order is the same both times

#### Scenario: Elapsed time [auto]
- GIVEN an agent that entered `working` 75 seconds before the injected clock
- WHEN the row is built
- THEN the elapsed time reads `1m15s` (or the project's duration format) and never goes backwards

### Requirement: Opening the overview (S1)
The overview MUST open as an overlay panel, read-only by default, from two entries: the chat composer command `/agents` and the prefix key `Ctrl+Space A` (see modal-input). Opening MUST NOT start a request, change the focus or touch any chat state. Rows MUST be rebuilt when the panel opens and on every redraw while it is open, so a closed pane or a finished run never leaves a stale row. `Esc` and `Ctrl+C` MUST close the panel and return to TERMINAL with the previous focus unchanged. No key reaches a PTY or a composer while the panel is open.

#### Scenario: Open from the composer [auto]
- GIVEN an idle chat with the composer holding `/agents`
- WHEN send is requested
- THEN the overview opens, the composer is empty, no user message is added and no ChatSend is emitted

#### Scenario: Open from the prefix [auto]
- GIVEN TERMINAL on a shell pane
- WHEN `Ctrl+Space` then `A` are pressed
- THEN the overview opens and no WritePty is emitted

#### Scenario: Close restores focus [auto]
- GIVEN the overview open over pane 2 of tab 1
- WHEN `Esc` is pressed
- THEN the mode is TERMINAL and pane 2 of tab 1 is still focused

#### Scenario: A row disappears when its pane closes [auto]
- GIVEN the overview open with a row for chat pane 3
- WHEN pane 3 is closed and the screen is redrawn
- THEN the row is gone and the selection is on a valid row, or the empty line shows

#### Scenario: Keys are swallowed [auto]
- GIVEN the overview open
- WHEN `x`, Tab and Ctrl+X are pressed
- THEN no WritePty and no composer edit happens and each key shows a notice (see Keys never fail silently)

### Requirement: Selection and jump (S1)
`Up` and `Down` MUST move the selected row and stop at both ends (no wrap), and `j`/`k` MAY act the same. The first row MUST be selected on open. `Enter` MUST jump: for a chat row it activates the tab and focuses the pane, and closes the panel; for a worker row it activates the tab of its chat, focuses that chat pane and opens the worker's transcript (run view, see agent-orchestrator), and closes the panel. A held `Enter` MUST jump once (see modal-input, TERMINAL mode). `Enter` on a row whose target no longer exists MUST NOT panic: it shows a notice and leaves the panel open.

#### Scenario: Move and clamp [auto]
- GIVEN three rows with the first selected
- WHEN `Up`, then `Down` three times are pressed
- THEN the selection is on the first row, then on the last row and stays there

#### Scenario: Enter on a chat in another tab [auto]
- GIVEN a chat row for pane 2 of tab 2 and the active tab is 1
- WHEN `Enter` is pressed on it
- THEN tab 2 is active, pane 2 is focused and the panel is closed

#### Scenario: Enter on a worker in another tab [auto]
- GIVEN a worker row of a run in a chat of tab 2
- WHEN `Enter` is pressed on it
- THEN tab 2 is active, the chat pane is focused, the worker transcript is open and the panel is closed

#### Scenario: Enter on a vanished target [auto]
- GIVEN a selected row whose pane closed after the last redraw
- WHEN `Enter` is pressed
- THEN a notice says the agent is gone, the panel stays open and nothing panics

#### Scenario: Held Enter jumps once [auto]
- GIVEN the overview open and `Enter` held as Presses every 50 ms
- WHEN the first Press jumped
- THEN the following Presses of the hold do nothing

### Requirement: Overlay layout at 80 columns (S1)
The overlay MUST be readable at 80 columns. When a row does not fit, columns MUST be cut in this fixed order: the task title first (when the row has one, see Agent rows), then the folder, then the model, then the engine; the task id, the state, the waiting mark, the tab and pane and the elapsed time MUST always stay. Cut text MUST end with `…`. Rendering MUST NOT panic at any size down to 1x1.

#### Scenario: 80 columns [auto, TestBackend + insta]
- GIVEN rows with long folders and long model names in an 80x24 terminal
- WHEN rendered
- THEN no row is wider than 80 columns, the folder is cut before the model, and the state, mark, tab and pane and elapsed time are intact

#### Scenario: Wide terminal [auto, TestBackend + insta]
- GIVEN the same rows in a 140x30 terminal
- WHEN rendered
- THEN nothing is cut

#### Scenario: Tiny terminal [auto]
- GIVEN a terminal from 1x1 to 10x2
- WHEN the overlay is rendered with and without rows
- THEN nothing panics

### Requirement: Approve and deny from the panel (S2)
On a selected row that is `waiting`, the row MUST show the pending ask first: the tool and its argument summary, as the chat shows it (sanitized, capped, literal). `y` MUST approve and `n` MUST deny that agent's pending approval through the same path as the chat's own approval keys, so the same rules apply (including the arming delay of a prompt the model opened, and the held-key rule). Only an unmodified lowercase `y` approves; `Y`, `n` and Esc never approve. After the answer the row MUST leave `waiting` on the next rebuild. `y`/`n` on a row that is not waiting MUST show a notice and change nothing. The panel and the task board's tiles MUST apply the same rule: an approval is answered from a place only when its ask is shown whole there, uncut, and not flagged as needing full view, through the one answering path of the chat, so the arming delay, the held-key rule and the lowercase-`y`-only rule are identical in both places. A command whose chat is in a tab that is not shown is answered in its chat from the panel; the task board's card names its pane and answers it.

#### Scenario: Ask shown before the answer [auto, TestBackend + insta]
- GIVEN a selected waiting row whose ask is `run_command cargo test`
- WHEN rendered
- THEN the tool and its argument summary are visible on or under the selected row

#### Scenario: y approves an ordinary ask [auto]
- GIVEN a selected waiting row with an ordinary ask, armed
- WHEN `y` is pressed
- THEN the chat's approval is answered as approved exactly as `y` in the chat would, and no WritePty is emitted

#### Scenario: n denies [auto]
- GIVEN the same state
- WHEN `n` is pressed
- THEN the approval result is `denied` and the stream goes on as after a chat denial

#### Scenario: Not armed yet [auto]
- GIVEN a model-opened ask that is less than 0.8 s old
- WHEN `y` is pressed in the panel
- THEN the ask stays pending and a notice says the prompt is not ready yet

#### Scenario: y on a row that is not waiting [auto]
- GIVEN a selected `working` row
- WHEN `y` is pressed
- THEN a notice says that agent is not waiting for you and no approval changes

#### Scenario: Same rule in the panel and a tile [auto]
- GIVEN the same flagged ask visible in the panel and on a tile
- WHEN `y` is pressed in each
- THEN both refuse, leave the ask pending and show the full-view notice

#### Scenario: Same arming in both places [auto]
- GIVEN a model-opened ask less than 0.8 s old
- WHEN `y` is pressed in the panel and on a tile
- THEN both leave it pending with the not-ready notice

### Requirement: Full-view asks are answered in the chat only (S2)
An approval whose kind needs the full view MUST NOT be answerable from the panel. `y` or `n` on its row MUST leave the ask pending, MUST NOT write anything, and MUST show a notice saying it needs the full view and naming how to get there (`Enter` jumps to the chat). The row MUST show the waiting mark and MAY show the ask summary, but the panel MUST NOT offer `y`/`n` for it. The rule is derived from the ask kind, not from a settable flag.

#### Scenario: Full-view ask refuses y [auto]
- GIVEN a selected waiting row whose ask kind needs the full view
- WHEN `y` is pressed
- THEN the ask is still pending, nothing is written and the notice says it needs the full view in the chat

#### Scenario: Full-view ask refuses n [auto]
- GIVEN the same row
- WHEN `n` is pressed
- THEN the ask is still pending and the same notice shows

#### Scenario: Jump then answer in the chat [auto]
- GIVEN the same row
- WHEN `Enter` is pressed and then `y` in the chat once the prompt is armed and fully visible
- THEN the chat approves it by its own rules

### Requirement: Keys never fail silently (S1, S2)
Every key pressed while the panel is open MUST either act or show a visible notice through the existing notice slot; no key may be ignored without a message. This includes: keys with no binding, `y`/`n` on a row with nothing to answer, `Enter` on a vanished target, and any key on the empty panel other than the closers. A notice MUST be a fixed text that never includes message content. Repeat and Release follow modal-input (a Release is ignored; a held `y`/`n`/`Enter` acts once).

#### Scenario: Unbound key shows a notice [auto]
- GIVEN the overview open
- WHEN `x` is pressed
- THEN a notice says the key does nothing here and lists the panel keys, and the panel stays open

#### Scenario: Selection keys on an empty panel [auto]
- GIVEN the empty overview
- WHEN `Down`, `Enter` and `y` are pressed
- THEN each shows a notice and nothing else changes

#### Scenario: Notices hold no content [auto]
- GIVEN a waiting row whose ask text contains `secret-token`
- WHEN any notice of the panel is shown
- THEN no notice contains `secret-token`

### Requirement: No new config or stored data
The overview MUST add no config key and no stored data. It MUST NOT change what a chat persists. Alerts use the existing notify settings (see chat-notify).

#### Scenario: Nothing persisted [auto]
- GIVEN the overview opened, used and closed
- WHEN the config file and the conversation store are compared with their state before
- THEN both are unchanged

### Requirement: Remote git asks are shown, never answered, in the panel
A pending `git_fetch`, `git_pull` or `git_push` ask of an agent MUST make its row `waiting` and MAY show the sanitized summary (tool, redacted host, branch). Its ask kind MUST need the full view: `y` and `n` on that row MUST leave the ask pending, write nothing and show the full-view notice naming `Enter` to jump to the chat. The rule MUST come from the ask kind, not from a flag.

#### Scenario: y refused on a remote ask [S5, auto]
- GIVEN a selected waiting row whose ask is `git_push`
- WHEN `y` is pressed
- THEN the ask stays pending, nothing runs and the notice says it needs the full view in the chat

#### Scenario: n refused on a remote ask [S5, auto]
- GIVEN the same row
- WHEN `n` is pressed
- THEN the ask stays pending and the same notice shows

#### Scenario: Summary has no credentials [S5, auto, TestBackend + insta]
- GIVEN an `origin` URL with userinfo
- WHEN the row is rendered
- THEN the host and branch show and the userinfo does not
