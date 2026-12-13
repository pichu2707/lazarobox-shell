# Delta for Task Board

## ADDED Requirements

### Requirement: Loadout chip on the tile (P4)
A chat agent tile of a task with a loadout MUST show a short chip: `ro` (no write, exec or git-write family), `rw` (write family in), `+N mcp` (N connectors named), `ctx N` (N context files) and `no loadout` when none; chips combine and are cut with `…` before the state chip, title or status row. A terminal agent tile MUST show `loadout not applied` instead. The chip MUST be derived from the effective set of the current turn, not from the saved loadout, so a menu change shows. The chip MUST NOT hold task text, paths or secrets. An effective-set view (see agent-loadouts) MUST open from the board with the key `l` on the selected chat tile or agent row. `l` MUST NOT collide with another board key (task-deps owns `b`, `v`, `h`, `u`, `e`).

#### Scenario: Read-only chip [P4, snap]
- GIVEN a chat tile whose effective set holds no write family
- WHEN the board renders
- THEN the chip reads `ro`

#### Scenario: Combined chip [P4, snap]
- GIVEN an effective set with write, two connectors and three context files
- WHEN rendered
- THEN the chip reads `rw`, `+2 mcp` and `ctx 3`

#### Scenario: No loadout [P4, snap]
- GIVEN a chat tile of a task with no loadout
- WHEN rendered
- THEN the chip reads `no loadout`

#### Scenario: Chip follows the menu [P4, unit]
- GIVEN a tile showing `rw` and the menu `write` turned off
- WHEN the board is rebuilt
- THEN the chip reads `ro`

#### Scenario: Terminal tile [P4, snap]
- GIVEN a terminal agent tile
- WHEN rendered
- THEN it shows `loadout not applied` and no other chip

#### Scenario: 80 columns [P4, snap]
- GIVEN a tile with a long chip in an 80x24 terminal
- WHEN rendered
- THEN no line is wider than 80 columns and the state chip is intact

#### Scenario: Open the view from a tile [P4, unit]
- GIVEN a selected chat tile
- WHEN `l` is pressed
- THEN the effective-set view opens, and on an unbound row a notice shows

## MODIFIED Requirements

### Requirement: Task model and states (S1)
A task MUST have: a stable `id` (not a `PaneId`, never reused inside a repo), `title` (1-80 characters after trim), optional `note` (at most 1,000 characters), `state`, optional `branch`, `worktree`, `base` and `pr`, an optional `loadout` (names and caps only, see agent-loadouts; never a secret or file content) and `created` and `updated` instants. The state MUST be one of `todo`, `doing`, `review`, `done`. A new task MUST start in `todo`. `doing` MUST be set when the first agent launches successfully (see agent-launch), `review` when an open PR for the branch is found and `done` when its PR merges (see task-worktrees) or by a manual move. Every manual move between any two states MUST be allowed. A manual move MUST NOT delete, create or change a worktree by itself. The model and its transitions are pure and need no IO. Empty titles and titles over 80 characters MUST be refused with a notice; the task is not created.
(Previously: no `loadout` field.)

#### Scenario: New task starts in todo [auto]
- GIVEN an empty board
- WHEN a task titled `Fix login` is created
- THEN it has a new id, state `todo`, no branch, no worktree, no loadout and equal `created` and `updated`

#### Scenario: Ids are stable and not reused [auto]
- GIVEN tasks with ids 1, 2 and 3 and task 3 deleted
- WHEN a new task is created
- THEN its id is not 3

#### Scenario: Any manual move is allowed [auto]
- GIVEN a task in `done`
- WHEN it is moved to `todo`, then `review`, then `doing`
- THEN each move succeeds and `updated` changes each time

#### Scenario: Title limits [auto]
- GIVEN a title of 81 characters and a title of only spaces
- WHEN each is submitted to create a task
- THEN each is refused with a notice and no task is added

#### Scenario: Manual move touches no worktree [auto]
- GIVEN a task with a worktree
- WHEN it is moved to `done` by hand
- THEN the worktree and the branch are untouched (the cleanup offer is a separate step, see task-worktrees)

#### Scenario: Loadout survives a move and a rename [P1, unit]
- GIVEN a task with a loadout
- WHEN it is renamed and moved to `review`
- THEN the loadout is unchanged
