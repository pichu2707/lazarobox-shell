# Delta for Agent Launch

## ADDED Requirements

### Requirement: The picker's loadout choice (P4, P6)
When the lazarobox chat is highlighted in the launch picker, `p` MUST cycle the loadout choice: `none`, the task's `saved` loadout (when it has one), then each named loadout of the user config, then back to `none`. The picker MUST show the choice and a read-only effective-set summary (see agent-loadouts) for it, for example `read, search · 1 connector · 2 files`. The summary and the not-applied notice MUST be cut with `…` before any other picker text and MUST NOT be dropped on small terminals. The choice is not remembered between launches (the picker still opens fresh every time); the default choice is the task's saved loadout, else `none`. A launch with a choice stores it in the task record (see Task-agent link). A named loadout missing from the config MUST refuse the launch (see agent-loadouts).

#### Scenario: Cycle [P4, unit]
- GIVEN a task with a saved loadout and named loadouts `a` and `b`
- WHEN the picker opens and `p` is pressed four times
- THEN the choice starts at `saved` and reads `a`, `b`, `none`, then `saved` again

#### Scenario: No saved loadout [P4, unit]
- GIVEN a task without one and no named loadouts
- WHEN the picker opens and `p` is pressed
- THEN the choice stays `none` and a notice says there is no other loadout

#### Scenario: Summary shown [P4, snap]
- GIVEN the choice `reviewer` (read, search, one connector)
- WHEN the picker renders
- THEN the summary shows the effective set of that choice

#### Scenario: Small terminal keeps the notice [P4, snap]
- GIVEN an 80x10 terminal and a terminal agent highlighted for a task with a loadout
- WHEN the picker renders
- THEN the not-applied notice is present (cut with `…` if needed) and nothing panics

#### Scenario: Summary is cut first [P4, snap]
- GIVEN a long summary in a narrow picker with the not-applied notice
- WHEN rendered
- THEN the summary is cut with `…` and the notice is intact or cut last

#### Scenario: Reuse on relaunch [P4, unit]
- GIVEN a task launched once with `reviewer`
- WHEN a new agent is launched for it
- THEN the picker offers `reviewer` as the saved choice but still opens every time and launches only after `Enter`

## MODIFIED Requirements

### Requirement: The picker appears on every launch (S3, S4)
`new agent` on a task (the action row, or the launch key on a task or agent) MUST open a picker every time and MUST NOT remember or default to an earlier choice of agent. The picker MUST list the lazarobox chat first and then each terminal agent. A terminal agent MUST be listed as available only if its program is found on `PATH`; one that is not found MUST be listed as unavailable and choosing it MUST show a notice saying the program is not on `PATH` and launching nothing. `Up`/`Down` select (clamped), `Enter` chooses, `p` cycles the loadout choice when the chat is highlighted (see The picker's loadout choice), `Esc` and `Ctrl+C` cancel with no change. A held `Enter` MUST choose once. Every other key MUST show a notice. The picker MUST NOT open for a task that does not exist, and MUST NOT open from an empty board (a notice says to create a task first).
(Previously: no `p` key; every other key showed a notice.)

#### Scenario: Picker every time [auto]
- GIVEN a task launched twice, choosing the chat the first time
- WHEN `new agent` is pressed the second time
- THEN the picker opens again with no preselected earlier choice of agent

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
- THEN a notice lists the picker keys, `p` included

#### Scenario: Held Enter chooses once [auto]
- GIVEN `Enter` held as Presses every 50 ms
- WHEN the first Press chose
- THEN the following Presses launch nothing

#### Scenario: p on a terminal agent [P4, unit]
- GIVEN `claude` highlighted
- WHEN `p` is pressed
- THEN a notice says the loadout is not applied to terminal agents and nothing changes

### Requirement: Task-agent link and what is stored (S3)
The link from a task to its agents MUST be an in-memory map from task id to layer 1 agent keys (and, for terminal agents, their pane). Per launch, only the agent kind (`chat`, `claude`, `codex`, `gemini`, `opencode`), the launch time and, for a chat, the loadout reference (the name of a named loadout, or the task's inline names and caps; see agent-loadouts) MAY be stored in the task record; no pane id, prompt, output, transcript, tool argument, secret, file content or path other than the task's own worktree and the loadout's repo-relative context paths MUST be stored. After a restart a task MUST show `no live agent`. When a linked pane closes the link MUST be dropped on the next rebuild. The board MUST read states from layer 1 (state and clock) and MUST NOT keep a second copy of chat state. A pane MUST belong to at most one task.
(Previously: "Only the agent kind ... and the launch time MAY be stored per launch"; the loadout reference is new.)

#### Scenario: Link follows launch [auto]
- GIVEN a chat launched for task 3
- WHEN the board is built
- THEN the chat agent shows under task 3 and has a tile

#### Scenario: Kind, time and loadout reference are stored [P1, unit]
- GIVEN a chat launched for a task with loadout `reviewer`
- WHEN the store is read
- THEN the launch record holds the kind, the time and the reference `reviewer` and nothing else about the agent

#### Scenario: Terminal launch stores no loadout [P4, unit]
- GIVEN a terminal agent launched for a task with a loadout
- WHEN the store is read
- THEN the launch record holds the kind and the time only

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
