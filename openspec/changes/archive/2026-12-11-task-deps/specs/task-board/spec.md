# Delta for Task Board

Note: the correction to the proposal applies here. A deleted blocker does not drop its dependents' edges silently; they show `waiting on #N (deleted)` until the user removes the edge with `b`, and the delete confirmation names how many tasks wait on the task. Rules for edges, blocked, unblock and the picker live in `task-dependencies`. Tags: `[D<n> · kind]`, kinds as in `task-dependencies`.

## MODIFIED Requirements

### Requirement: Task model and states (S1)
A task MUST have: a stable `id` (not a `PaneId`, never reused inside a repo), `title` (1-80 characters after trim), optional `note` (at most 1,000 characters), `state`, optional `branch`, `worktree`, `base` and `pr`, `blocked_by` (a set of task ids, empty by default, see task-dependencies), an optional `result` (see task-results), and `created` and `updated` instants. The state MUST be one of `todo`, `doing`, `review`, `done`; "blocked" is derived and is never a state. A new task MUST start in `todo` with no blockers and no result. `doing` MUST be set when the first agent launches successfully (see agent-launch), `review` when an open PR for the branch is found and `done` when its PR merges (see task-worktrees) or by a manual move. Every manual move between any two states MUST be allowed, including for a blocked task. A manual move MUST NOT delete, create or change a worktree by itself. The model and its transitions are pure and need no IO. Empty titles and titles over 80 characters MUST be refused with a notice; the task is not created.
(Previously: no `blocked_by` or `result` fields.)

#### Scenario: New task starts in todo [auto]
- GIVEN an empty board
- WHEN a task titled `Fix login` is created
- THEN it has a new id, state `todo`, no branch, no worktree and equal `created` and `updated`

#### Scenario: New task has no blockers or result [D1 · auto, unit]
- GIVEN an empty board
- WHEN a task is created
- THEN `blocked_by` is empty, there is no result and the task is not blocked

#### Scenario: Ids are stable and not reused [auto]
- GIVEN tasks with ids 1, 2 and 3 and task 3 deleted
- WHEN a new task is created
- THEN its id is not 3

#### Scenario: Any manual move is allowed [auto]
- GIVEN a task in `done`
- WHEN it is moved to `todo`, then `review`, then `doing`
- THEN each move succeeds and `updated` changes each time

#### Scenario: A blocked task can still be moved [D2 · auto, app test]
- GIVEN a blocked `todo` task
- WHEN it is moved to `doing` by hand
- THEN the move succeeds, no confirmation shows and the task is no longer blocked

#### Scenario: Title limits [auto]
- GIVEN a title of 81 characters and a title of only spaces
- WHEN each is submitted to create a task
- THEN each is refused with a notice and no task is added

#### Scenario: Manual move touches no worktree [auto]
- GIVEN a task with a worktree
- WHEN it is moved to `done` by hand
- THEN the worktree and the branch are untouched (the cleanup offer is a separate step, see task-worktrees)

### Requirement: Task column (S1, S3)
The left column MUST list the tasks, each with its id, title and state, and under each task the agents linked to it (S3), each with its kind, its live state and its elapsed time in that state, plus a `new agent` action row for the task. Tasks MUST be ordered by state (`doing`, `review`, `todo`, `done`), then by `updated` descending, then by id, so the order never depends on redraw timing. A task with a worktree MUST show a worktree mark; a task whose worktree is not yet created MUST NOT show it. A task with no live agent MUST say so (`no live agent`). A blocked task MUST show a waiting line, `waiting on #5, #7`, listing only the blockers that are not `done`, by id ascending; a blocker that no longer exists MUST read `#5 (deleted)` and a blocker whose PR was found closed unmerged `#5 (closed)`; a task on or behind a cycle MUST show `blocked · cycle` instead. A task that is not blocked MUST show no waiting line. Column text MUST be sanitized text. When the column does not fit, the title MUST be cut first with `…`, then the waiting list (cut with `…`, keeping `waiting on`), then the agent rows; the id, the state and the `new agent` action MUST stay. `Up` and `Down` MUST move the selection over tasks, agent rows and the `new agent` rows, stop at both ends (no wrap), and `j`/`k` MAY act the same. Selecting an agent row MUST select its tile in the grid, and selecting a tile MUST select its row.
(Previously: no waiting line and no waiting list in the cut order.)

#### Scenario: Order by state [auto]
- GIVEN tasks in `todo`, `done`, `doing` and `review`
- WHEN the column is built
- THEN the order is `doing`, `review`, `todo`, `done`

#### Scenario: Stable order [auto]
- GIVEN two `doing` tasks
- WHEN the column is built twice with different clocks
- THEN the order is the same both times

#### Scenario: Agents under their task [auto, TestBackend + insta]
- GIVEN a task with two linked agents, one running and one waiting
- WHEN the column is rendered
- THEN both agents show under the task with kind, live state and elapsed time, followed by the `new agent` row

#### Scenario: No live agent after restart [auto]
- GIVEN a task whose store holds an agent kind and launch time and a fresh process with no layer 1 agents
- WHEN the column is built
- THEN the task shows `no live agent` and no agent row

#### Scenario: Selection clamps [auto]
- GIVEN three selectable rows with the first selected
- WHEN `Up`, then `Down` four times are pressed
- THEN the selection is on the first row, then on the last row and stays there

#### Scenario: Column and tile stay in step [auto]
- GIVEN a column agent row selected
- WHEN the board is rendered
- THEN the tile of that agent is the highlighted one, on the page that holds it

#### Scenario: Waiting line [D2 · auto, insta]
- GIVEN task 9 in `todo` waiting on 5 (`doing`) and 7 (`review`)
- WHEN the column is rendered
- THEN task 9 shows `waiting on #5, #7`

#### Scenario: Done blockers are not listed [D2 · auto, unit]
- GIVEN task 9 waiting on 5 (`done`) and 7 (`todo`)
- WHEN the waiting line is built
- THEN it reads `waiting on #7`

#### Scenario: Deleted and closed suffixes [D2 · auto, insta]
- GIVEN task 9 waiting on a deleted task 5 and on 7 whose PR closed unmerged
- WHEN the column is rendered
- THEN it reads `waiting on #5 (deleted), #7 (closed)`

#### Scenario: Cycle wording [D2 · auto, insta]
- GIVEN tasks 1 and 2 waiting on each other
- WHEN the column is rendered
- THEN both show `blocked · cycle` and no `waiting on`

#### Scenario: Unblocked task has no line [D2 · auto, unit]
- GIVEN a `todo` task whose blockers are all `done`, and a `doing` task with an unfinished blocker
- WHEN the column is built
- THEN neither shows a waiting line

#### Scenario: Waiting line at 80 columns [D2 · auto, insta]
- GIVEN a task waiting on twelve blockers in an 80x24 terminal
- WHEN rendered
- THEN no line is wider than 80 columns, the waiting line is cut with `…` and the id, state and `new agent` row are intact

### Requirement: Create, rename, move and delete (S1)
From the board, the keys MUST create a task (prompting for a title), rename the selected task, move it to a state (a small chooser of the four states), delete it and, with `b`, open the dependency picker (see task-dependencies). Each MUST act on the selected task only. Delete MUST ask for a confirmation and MUST be refused with a notice while the task still has a worktree (see task-worktrees); it MUST NOT touch a task's agents' panes. When tasks wait on the task being deleted, the confirmation MUST say how many (`2 tasks wait on this task`); they stay blocked and show `waiting on #N (deleted)` until the edge is removed with `b`. Deleting a task with live agents MUST say so in the confirmation and leave the panes running; they stop being linked. Text for a title or a rename is entered in a prompt line, not in a tile's input line. Every refusal (empty title, over-long title, nothing selected, rename or move on an agent row without a task) MUST show a notice.
(Previously: no `b` key and no waiting count in the delete confirmation.)

#### Scenario: Create [auto]
- GIVEN the board in navigation mode
- WHEN the create key is pressed, `Fix login` typed and Enter pressed
- THEN a `todo` task titled `Fix login` shows in the column and is saved

#### Scenario: Rename [auto]
- GIVEN a selected task
- WHEN the rename key is pressed, a new title typed and Enter pressed
- THEN the title changes, `updated` changes and the id does not

#### Scenario: Move by chooser [auto]
- GIVEN a selected `todo` task
- WHEN the move key is pressed and `review` is chosen
- THEN the state is `review`

#### Scenario: Delete without worktree [auto]
- GIVEN a selected task with no worktree
- WHEN delete is pressed and confirmed
- THEN the task is gone from the column and the store

#### Scenario: Delete refused with a worktree [auto]
- GIVEN a selected task whose worktree exists
- WHEN delete is pressed
- THEN a notice says the task still has a worktree and to clean it up first, and the task stays

#### Scenario: Delete cancelled [auto]
- GIVEN the delete confirmation shown
- WHEN any key other than `y` is pressed
- THEN the task stays

#### Scenario: Delete a task with live agents [auto]
- GIVEN a task with a live chat agent and no worktree
- WHEN delete is confirmed
- THEN the confirmation said an agent is live, the task is gone and the chat pane is still open

#### Scenario: Delete confirmation names the waiting tasks [D2 · auto, app test]
- GIVEN task 5 with tasks 6 and 7 waiting on it
- WHEN delete is pressed on 5
- THEN the confirmation says `2 tasks wait on this task`

#### Scenario: Dependents survive the delete [D2 · auto, app test]
- GIVEN the same confirmation answered with `y`
- WHEN the column is built
- THEN 6 and 7 show `waiting on #5 (deleted)` and are still blocked

#### Scenario: Key `b` opens the picker [D2 · auto, app test]
- GIVEN a selected task
- WHEN `b` is pressed
- THEN the dependency picker opens for that task
