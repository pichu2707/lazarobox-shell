# Agent Launch Specification

## Purpose

Launching an agent for a task from the board: a picker shown every time, a lazarobox chat or a terminal agent, started in the task's worktree, with honest notices about what lazarobox can and cannot protect. Slices: S3 picker (chat), link, jump; S4 terminal agents, `PATH` detection, masking notice, second-agent confirmation. Tags: [auto] = `cargo test`; [manual] = real machine.

Terms: "lazarobox chat" = the built-in chat pane (secret and PII masking, approvals). "Terminal agent" = `claude`, `codex`, `gemini` or `opencode` run as a process in a terminal pane. "Live agent of a task" = an agent linked to the task whose pane is alive.

## ADDED Requirements

### Requirement: The picker appears on every launch (S3, S4)
`new agent` on a task (the action row, or the launch key on a task or agent) MUST open a picker every time and MUST NOT remember or default to an earlier choice. The picker MUST list the lazarobox chat first and then each terminal agent. A terminal agent MUST be listed as available only if its program is found on `PATH`; one that is not found MUST be listed as unavailable and choosing it MUST show a notice saying the program is not on `PATH` and launching nothing. `Up`/`Down` select (clamped), `Enter` chooses, `Esc` and `Ctrl+C` cancel with no change. A held `Enter` MUST choose once. Every other key MUST show a notice. The picker MUST NOT open for a task that does not exist, and MUST NOT open from an empty board (a notice says to create a task first).

#### Scenario: Picker every time [auto]
- GIVEN a task launched twice, choosing the chat the first time
- WHEN `new agent` is pressed the second time
- THEN the picker opens again with no preselected earlier choice

#### Scenario: Lists chat and detected agents [auto]
- GIVEN `claude` and `codex` on `PATH`, `gemini` and `opencode` not
- WHEN the picker opens
- THEN it lists the chat, `claude` and `codex` as available and `gemini` and `opencode` as unavailable

#### Scenario: Unavailable program [auto]
- GIVEN `gemini` not on `PATH`
- WHEN `gemini` is chosen
- THEN a notice says it is not on `PATH`, nothing is spawned and the picker stays open

#### Scenario: Cancel [auto]
- GIVEN the picker open
- WHEN `Esc` is pressed
- THEN no worktree, pane or task change results

#### Scenario: Unbound key [auto]
- GIVEN the picker open
- WHEN `x` is pressed
- THEN a notice lists the picker keys

#### Scenario: Held Enter chooses once [auto]
- GIVEN `Enter` held as Presses every 50 ms
- WHEN the first Press chose
- THEN the following Presses launch nothing

### Requirement: Launch in the task worktree (S3, S4)
A launch MUST run in the task's worktree. If the task has none, the launch MUST first create it (with the disk warning, see task-worktrees) and MUST continue only after it exists; a declined or failed creation MUST launch nothing. A lazarobox chat MUST open through the normal chat open path with the worktree as its folder (so the folder probe and the jail apply), and a terminal agent MUST open as a terminal pane with the program, no secrets in its arguments, and the worktree as cwd. If the worktree folder is refused by the jail or is missing, a notice MUST say so and nothing launches; the launch MUST NOT fall back silently to the main checkout. On a successful launch the task MUST move to `doing` if it was `todo`; a task in `review` or `done` MUST keep its state. A failed launch MUST NOT change the task state. Task title and note MUST NOT be passed to the agent as arguments or environment by lazarobox.

#### Scenario: First launch creates the worktree [auto]
- GIVEN a `todo` task with no worktree and the user confirms the disk warning
- WHEN the chat is chosen
- THEN the worktree is created, a chat opens with it as folder and the task is `doing`

#### Scenario: Declined creation launches nothing [auto]
- GIVEN the disk warning shown
- WHEN `n` is pressed
- THEN no pane opens and the task stays `todo`

#### Scenario: Chat uses the jail [auto]
- GIVEN a task worktree the jail refuses
- WHEN the chat is chosen
- THEN a notice says the folder was refused, no chat opens and no fallback to the main checkout happens

#### Scenario: Terminal agent spawn [auto]
- GIVEN `claude` available and a task worktree
- WHEN `claude` is chosen
- THEN a terminal pane spawns `claude` with the worktree as cwd and no task text in its arguments or environment

#### Scenario: Review state is kept [auto]
- GIVEN a `review` task
- WHEN an agent launches
- THEN the task stays `review`

#### Scenario: Failed launch leaves the task [auto]
- GIVEN a spawn that fails
- WHEN the launch runs
- THEN a notice gives a fixed reason and the task state is unchanged

### Requirement: Terminal agents are not masked (S4)
Choosing a terminal agent MUST show, before it starts, a clear notice that lazarobox cannot mask secrets or personal data, and cannot ask for approvals, for what that process sends or does, naming the lazarobox chat as the protected choice. The notice MUST show in the picker when a terminal agent is highlighted AND MUST be shown again on every launch of a terminal agent, never only the first time and never disabled. The launch MUST require the user's `Enter` after the notice is visible. The notice MUST NOT be dropped on small terminals: it MUST be cut with `…` before any other picker text. Tiles of terminal agents MUST be labeled as terminal agents so the user can tell them from chats.

#### Scenario: Notice in the picker [auto, TestBackend + insta]
- GIVEN the picker with `codex` highlighted
- WHEN rendered
- THEN the notice that lazarobox cannot mask what the process sends shows

#### Scenario: Notice on every launch [auto]
- GIVEN two terminal agent launches in one session
- WHEN each is chosen
- THEN the notice shows both times

#### Scenario: No notice for the chat [auto]
- GIVEN the lazarobox chat highlighted
- WHEN rendered
- THEN the no-masking notice does not show

#### Scenario: Small terminal keeps the notice [auto]
- GIVEN an 80x10 terminal and a terminal agent highlighted
- WHEN the picker is rendered
- THEN the notice is present (cut with `…` if needed) and nothing panics

#### Scenario: Tile label [auto]
- GIVEN a terminal agent tile and a chat tile
- WHEN rendered
- THEN the terminal agent tile is labeled as a terminal agent

### Requirement: Second agent needs a confirmation (S4)
When a task already has a live agent, launching another MUST ask a confirmation first, warning that both agents share the same branch and files and can overwrite each other's work. It MUST be confirmed with an unmodified `y`; any other key cancels with a notice. It MUST apply to every combination (chat after chat, chat after terminal agent, and so on), and it MUST NOT apply to a task whose earlier agents all ended or to a task with no live agent after a restart. The confirmation comes after the picker choice and before any spawn or open. A held `y` MUST act once. A launch cancelled here MUST change nothing.

#### Scenario: Confirmation with the warning [auto, TestBackend + insta]
- GIVEN a task with one live chat agent
- WHEN a terminal agent is chosen
- THEN the confirmation warns both agents share the branch and files and asks for `y`

#### Scenario: Confirmed [auto]
- GIVEN the confirmation shown
- WHEN `y` is pressed
- THEN the second agent launches in the same worktree and no second worktree is created

#### Scenario: Declined [auto]
- GIVEN the confirmation shown
- WHEN `n` is pressed
- THEN nothing launches and a notice says the launch was cancelled

#### Scenario: No live agent [auto]
- GIVEN a task whose only earlier agent ended
- WHEN an agent is chosen
- THEN no confirmation shows

#### Scenario: Held y confirms once [auto]
- GIVEN `y` held as Presses every 50 ms
- WHEN the first Press confirmed
- THEN the next Presses confirm nothing else

### Requirement: Task-agent link and what is stored (S3)
The link from a task to its agents MUST be an in-memory map from task id to layer 1 agent keys (and, for terminal agents, their pane). Only the agent kind (`chat`, `claude`, `codex`, `gemini`, `opencode`) and the launch time MAY be stored per launch in the task record; no pane id, prompt, output, transcript, tool argument or path other than the task's own worktree MUST be stored. After a restart a task MUST show `no live agent`. When a linked pane closes the link MUST be dropped on the next rebuild. The board MUST read states from layer 1 (state and clock) and MUST NOT keep a second copy of chat state. A pane MUST belong to at most one task.

#### Scenario: Link follows launch [auto]
- GIVEN a chat launched for task 3
- WHEN the board is built
- THEN the chat agent shows under task 3 and has a tile

#### Scenario: Only kind and time are stored [auto]
- GIVEN an agent launched for a task
- WHEN the store is read
- THEN the launch record holds the kind and the time and nothing else about the agent

#### Scenario: Link dropped on close [auto]
- GIVEN a linked pane that closes
- WHEN the board is rebuilt
- THEN the agent row is gone from the task and the totals drop

#### Scenario: One task per pane [auto]
- GIVEN a pane already linked to task 3
- WHEN a link to task 4 is requested for the same pane
- THEN the second link is refused

#### Scenario: Restart [auto]
- GIVEN a store with launch records and a fresh process
- WHEN the board opens
- THEN no agent row shows and each task says `no live agent`

### Requirement: Jump to a task's agent (S3)
Jump from the board follows the board's agent management rules (see task-board): it activates the tab, focuses the pane and closes the board; a vanished pane shows a notice and keeps the board open. A terminal agent's jump MUST focus its terminal pane.

#### Scenario: Jump to a terminal agent [auto]
- GIVEN a terminal agent tile in tab 2
- WHEN `Enter` is pressed on it
- THEN tab 2 is active, the terminal pane is focused and the board closes

#### Scenario: Vanished pane [auto]
- GIVEN a linked pane closed since the last redraw
- WHEN `Enter` is pressed on its row
- THEN a notice says the agent is gone and the board stays open
