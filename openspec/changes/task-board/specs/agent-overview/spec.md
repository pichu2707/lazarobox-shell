# Agent Overview Delta: task board

Delta for `openspec/changes/agent-overview/specs/agent-overview/spec.md` (layer 1, PRs #945-#947). Slice S3. Depends on layer 1 S1.

## MODIFIED Requirements

### Requirement: Agent rows (S1)
(Previously: a row showed the state, the engine and model, the tab and pane, the folder, the elapsed time and the waiting mark.) A row MUST also show the task it belongs to, when its agent is linked to a task (see agent-launch): the task id, and the task title cut with `…`. An agent with no task MUST show no task field. The task id and title are user-authored text, MUST be sanitized, and are NOT message content; the rule that a row holds no transcript, prompt, tool argument (other than the ask summary) or model output is unchanged. In the 80-column cut order the task title MUST be cut first (before the folder, then the model, then the engine); the task id, the state, the waiting mark, the tab and pane and the elapsed time MUST always stay. The rule that agents outside lazarobox MUST NOT appear is unchanged: terminal agents launched from the task board (`claude`, `codex`, `gemini`, `opencode`) are processes in terminal panes, MUST NOT have a row in this overview and appear only on the task board.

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

#### Scenario: Rows hold no content [auto]
- GIVEN a chat whose transcript holds `secret-token` and whose task title is `Fix login`
- WHEN the rows are built and rendered
- THEN no field or cell contains `secret-token`

#### Scenario: Terminal agents stay off the overview [auto]
- GIVEN a `claude` terminal agent launched from the board and a linked chat
- WHEN the overview is opened
- THEN only the chat has a row

### Requirement: Approve and deny from the panel (S2)
(Previously unchanged in behaviour.) The panel and the task board's tiles MUST apply the same "approve only what was shown whole" rule: an approval is answered from a place only when its ask is shown whole there, uncut, and not flagged as needing full view. Both places MUST use the one answering path of the chat, so the arming delay, the held-key rule and the lowercase-`y`-only rule are identical.

#### Scenario: Same rule in the panel and a tile [auto]
- GIVEN the same flagged ask visible in the panel and on a tile
- WHEN `y` is pressed in each
- THEN both refuse, leave the ask pending and show the full-view notice

#### Scenario: Same arming in both places [auto]
- GIVEN a model-opened ask less than 400 ms old
- WHEN `y` is pressed in the panel and on a tile
- THEN both leave it pending with the not-ready notice
