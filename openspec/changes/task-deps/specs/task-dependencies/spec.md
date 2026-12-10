# Task Dependencies Specification

> Correction to the proposal (owner-approved wording wins, 2026-12-10): when a blocker is DELETED, its dependents do NOT get their edges dropped silently. They stay blocked and show `waiting on #N (deleted)` until the user removes the edge with `b`. The delete confirmation names how many tasks wait on it. A blocker whose PR closed unmerged behaves the same (`waiting on #N (closed)`). The proposal file was fixed in the same edit session.

## Purpose

Tasks on the board can wait on other tasks. Edges form a DAG, "blocked" is derived (never a state), launching a blocked task is a soft block, and finishing a blocker tells the user and starts nothing. Slices: D1 model, store fields, cycle check, `unblocked()`; D2 picker, column, notices, soft block, delete count. Tags: `[D<n> · kind]` with kind = `auto, unit` (pure model), `auto, app test` (app state and keys), `auto, insta` (`TestBackend` snapshots), `auto, integration with tempdir repos`, `manual` (real binary in an isolated home).

Terms: "blocker" = a task another task waits on. "Dependent" = a task with at least one blocker in its `blocked_by`. "Edge" = one `blocked_by` entry (dependent to blocker, by task id). "Dangling edge" = an edge whose blocker no longer exists. "Blocked" = state `todo` and at least one blocker that is not `done` (a dangling edge counts as not done). "Notice" = the existing notice slot; every notice is a fixed text with task ids only, never titles or notes.

## ADDED Requirements

### Requirement: Edges form a DAG (D1)
A task MUST carry `blocked_by`, a set of task ids. Adding an edge MUST be refused, with a notice and no change, when it is a self-edge (`tasks: a task cannot wait on itself`), a duplicate (`tasks: #5 is already a blocker of #7`) or would close a cycle of any length (`tasks: #5 already depends on #7 (through other tasks); that would be a cycle`, with the blocker first and the dependent second). A refused edge MUST NOT change `updated` or the store. The check is pure and needs no IO. Removing an edge MUST always be allowed. Adding or removing an edge MUST change the dependent's `updated`.

#### Scenario: Self-edge refused [D1 · auto, unit]
- GIVEN task 7
- WHEN an edge 7 waits on 7 is added
- THEN it is refused with the self-edge reason and `blocked_by` is unchanged

#### Scenario: Duplicate refused [D1 · auto, unit]
- GIVEN task 7 already waiting on 5
- WHEN 7 waits on 5 is added again
- THEN it is refused with the duplicate reason and `blocked_by` still holds 5 once

#### Scenario: Direct cycle refused [D1 · auto, unit]
- GIVEN task 7 waiting on 5
- WHEN 5 waits on 7 is added
- THEN it is refused with the cycle reason

#### Scenario: Long cycle refused [D1 · auto, unit]
- GIVEN 3 waits on 2 and 2 waits on 1
- WHEN 1 waits on 3 is added
- THEN it is refused with the cycle reason and no edge changes

#### Scenario: Diamond accepted [D1 · auto, unit]
- GIVEN 4 waits on 2 and 3, and 2 and 3 each wait on 1
- WHEN the last edge is added
- THEN it is accepted (shared ancestors are not a cycle)

#### Scenario: Each refusal shows its notice [D2 · auto, app test]
- GIVEN the picker for task 7
- WHEN a self, a duplicate and a cycle edge are each chosen
- THEN each shows its own fixed notice, the store is byte-identical and `updated` is unchanged

#### Scenario: Edge changes bump updated [D1 · auto, unit]
- GIVEN a task with `updated` at T
- WHEN an edge is added, then removed
- THEN `updated` changes each time

### Requirement: A file that holds a cycle never crashes the board (D1)
A `tasks.json` edited by hand or merged so that edges form a cycle, a self-edge or a duplicate MUST load. Every task on a cycle (and every task whose only unfinished blockers are on a cycle) MUST show `blocked · cycle` instead of a waiting list, and MUST count as blocked. A duplicate edge MUST be read once. Reading MUST NOT panic or loop at any graph size, and MUST NOT rewrite the file. Opening the board MUST show the notice `tasks: dependency cycle found; remove an edge with b`.

#### Scenario: Cyclic file shows cycle [D1 · auto, insta]
- GIVEN a file where 1 waits on 2 and 2 waits on 1, both `todo`
- WHEN the board is rendered
- THEN both rows show `blocked · cycle` and the notice was shown on open

#### Scenario: Cycle never loops or panics [D1 · auto, unit]
- GIVEN a file with a self-edge, a 3-cycle and a task waiting on the cycle
- WHEN blocked state and `unblocked()` are computed
- THEN both finish, all four tasks are blocked, and nothing panics

#### Scenario: Untouched tasks are unaffected [D1 · auto, unit]
- GIVEN a cycle among 1 and 2 and an unrelated task 3 with no edges
- WHEN blocked state is computed
- THEN task 3 is not blocked

#### Scenario: Cycle is repairable from the picker [D2 · auto, app test]
- GIVEN the cyclic file
- WHEN the user removes one edge in the picker
- THEN `blocked · cycle` is gone and the remaining tasks show `waiting on`

### Requirement: Blocked is derived, never a state (D1)
There MUST be no `blocked` task state. A task is blocked exactly when its state is `todo` and at least one blocker is not `done`; a task in `doing`, `review` or `done` is never blocked. Blocked MUST be recomputed from the tasks on every read, MUST NOT be stored, and the state chooser MUST still offer only `todo`, `doing`, `review`, `done`. Manual moves MUST always be allowed for a blocked task (to any state) and MUST NOT ask a confirmation because of a blocker. A blocker moved out of `done` MUST block its dependents again.

#### Scenario: Blocked by an unfinished blocker [D1 · auto, unit]
- GIVEN task 7 in `todo` waiting on 5 in `doing`
- WHEN blocked is derived
- THEN 7 is blocked

#### Scenario: All blockers done [D1 · auto, unit]
- GIVEN task 7 in `todo` waiting on 5 and 6, both `done`
- WHEN blocked is derived
- THEN 7 is not blocked

#### Scenario: Only todo can be blocked [D1 · auto, unit]
- GIVEN tasks in `doing`, `review` and `done` each waiting on an unfinished task
- WHEN blocked is derived
- THEN none is blocked

#### Scenario: No stored blocked flag [D1 · auto, unit]
- GIVEN a blocked task saved
- WHEN `tasks.json` is read as text
- THEN it holds `blocked_by` but no `blocked` field and no `blocked` state

#### Scenario: Manual moves of a blocked task [D2 · auto, app test]
- GIVEN a blocked task
- WHEN it is moved to `doing`, then `done`, then `review` by hand
- THEN each move succeeds with no confirmation and `updated` changes each time

#### Scenario: Reopened blocker blocks again [D1 · auto, unit]
- GIVEN 7 unblocked because 5 is `done`
- WHEN 5 is moved to `review`
- THEN 7 is blocked again

### Requirement: Unblocking tells the user and starts nothing (D1, D2)
`unblocked()` MUST be a pure function of two task lists: it returns the ids of tasks that were blocked before and are not blocked after. When a blocker reaches `done` (manual move, mark done or merge check) and a dependent becomes unblocked, the board MUST show the notice `tasks: #5 is unblocked` (`tasks: #5, #7 are unblocked` for several) and MUST select the first of them in board order. The board MUST NOT create a worktree, open a picker, launch an agent, send text or change any state because of it. A dependent still waiting on another unfinished blocker, and a dependent not in `todo`, MUST NOT produce the notice. Removing an edge with `b`, or deleting a blocker, MUST NOT produce it either: only a blocker that reached `done` does. No check MUST run while the board is closed.

#### Scenario: Transition is detected [D1 · auto, unit]
- GIVEN 7 waiting only on 5, and 5 moves to `done`
- WHEN `unblocked(before, after)` runs
- THEN it returns 7 only

#### Scenario: Still waiting on another [D1 · auto, unit]
- GIVEN 7 waiting on 5 and 6, and 5 moves to `done`
- WHEN `unblocked(before, after)` runs
- THEN it returns nothing

#### Scenario: Notice and selection [D2 · auto, app test]
- GIVEN the board with 7 waiting on 5 and another task selected
- WHEN 5 is marked done
- THEN the notice `tasks: #7 is unblocked` shows and 7 is selected

#### Scenario: Nothing starts [D2 · auto, app test]
- GIVEN the same unblock
- WHEN the board is inspected
- THEN no worktree was created, no picker opened, no pane spawned, no ChatSend or WritePty emitted and 7 is still `todo`

#### Scenario: Unblocked by a merge check [D2 · auto, app test]
- GIVEN 7 waiting on 5, and a merge check that finds 5's PR merged
- WHEN the check finishes
- THEN 5 is `done`, the unblock notice shows and 7 is selected

#### Scenario: Several at once [D2 · auto, app test]
- GIVEN 6 and 7 waiting only on 5
- WHEN 5 is marked done
- THEN one notice lists both ids and the first in board order is selected

#### Scenario: Notice holds no content [D2 · auto, app test]
- GIVEN task 7 titled `secret-token`
- WHEN it is unblocked
- THEN the notice contains no `secret-token`

### Requirement: The dependency picker `b` (D2)
`b` on a task row or on an agent row MUST open `Mode::Deps` for that task (the dependent). It MUST list every task of the board, each marked when it is already a blocker, plus any dangling edge as `#N (deleted)`. The task itself MUST be listed as `#7 (this task)` and choosing it MUST show the self-edge notice; the cursor starts on the first other task. `Up`/`Down` (and `j`/`k`) MUST select and clamp at both ends. `Space` MUST toggle the selected entry in the choice: add the edge (with the refusals above, each checked when toggled) or drop it, saving nothing. `Enter` MUST save the whole choice once, checking every new edge again against the board as it is then, and close the picker; a choice equal to what is saved says `tasks: dependencies unchanged`. `Esc` and `Ctrl+C` MUST close it with no further change. Every other key MUST show a notice listing the picker keys. A held `Space` or `Enter` MUST do nothing. No key MUST reach a PTY, a composer or a tile input line while the picker is open. `b` on an empty board or on no selectable row MUST show a notice and open nothing. A save shows `tasks: #7 now waits on #5, #6` (`no task` when the choice is empty).

#### Scenario: Open on a task [D2 · auto, app test]
- GIVEN task 7 selected
- WHEN `b` is pressed
- THEN the mode is Deps for 7, listing every task, and no WritePty is emitted

#### Scenario: Open from an agent row [D2 · auto, app test]
- GIVEN an agent row of task 7 selected
- WHEN `b` is pressed
- THEN the picker opens for task 7

#### Scenario: Toggle add and remove [D2 · auto, app test]
- GIVEN the picker for 7 with 5 selected
- WHEN `Space` is pressed twice, then `Enter`
- THEN the first adds 5 to the choice, the second drops it, nothing is saved by them, and `Enter` saves the choice once with its notice

#### Scenario: Selection clamps [D2 · auto, app test]
- GIVEN three entries with the first selected
- WHEN `Up`, then `Down` four times are pressed
- THEN the selection is on the first, then on the last and stays

#### Scenario: Esc closes cleanly [D2 · auto, app test]
- GIVEN the picker open after one edge was added
- WHEN `Esc` is pressed
- THEN the board is back in navigation mode, the edge stays and nothing else changed

#### Scenario: Unbound key [D2 · auto, app test]
- GIVEN the picker open
- WHEN `x` is pressed
- THEN a notice lists the picker keys and the picker stays open

#### Scenario: Held Space or Enter does nothing [D2 · auto, app test]
- GIVEN `Space` or `Enter` held as Repeats
- WHEN the repeats arrive
- THEN a repeated `Space` toggles nothing and a repeated `Enter` saves nothing

#### Scenario: Dangling edge is removable [D2 · auto, app test]
- GIVEN 7 waiting on a deleted task 9
- WHEN the picker opens and `#9 (deleted)` is toggled
- THEN the edge is gone and 7 is no longer blocked by it

#### Scenario: Empty board [D2 · auto, app test]
- GIVEN the empty board
- WHEN `b` is pressed
- THEN a notice says there is no task and nothing opens

#### Scenario: Picker at 80 columns and tiny sizes [D2 · auto, insta]
- GIVEN a picker with long titles at 80x24, and sizes from 1x1 to 10x2
- WHEN rendered
- THEN no line is wider than 80 columns and nothing panics

### Requirement: Deleting or closing a blocker keeps its dependents blocked (D2)
Deleting a task MUST NOT remove edges that point at it. The delete confirmation MUST say how many tasks wait on it (`3 tasks wait on this task`, counting tasks that are blocked because of it; nothing extra when zero). After the delete, every dependent MUST stay blocked and show `waiting on #N (deleted)` until the user removes the edge with `b`; a notice MUST say so. The exception is a blocker deleted while `done`: nobody waits on it, so its edges MUST be removed with a notice. A blocker whose PR was found closed unmerged (see task-worktrees) MUST keep its dependents blocked and shown as `waiting on #N (closed)` until the user removes the edge or the blocker reaches `done`. Task ids are never reused, so a dangling edge never points at a different task.

#### Scenario: Confirmation counts waiting tasks [D2 · auto, app test]
- GIVEN 5 with 6 and 7 waiting on it
- WHEN delete is pressed on 5
- THEN the confirmation says `2 tasks wait on this task`

#### Scenario: No count when nobody waits [D2 · auto, app test]
- GIVEN 5 with no dependents
- WHEN delete is pressed on 5
- THEN the confirmation has no waiting count

#### Scenario: Delete keeps dependents blocked [D2 · auto, app test]
- GIVEN 7 waiting only on 5, and 5 deleted and confirmed
- WHEN the column is built
- THEN 7 shows `waiting on #5 (deleted)`, is blocked and a notice says the edge stays until removed with `b`

#### Scenario: Edge removed by the user [D2 · auto, app test]
- GIVEN 7 showing `waiting on #5 (deleted)`
- WHEN `b` opens, `#5 (deleted)` is toggled off
- THEN 7 is no longer blocked

#### Scenario: Deleting a done blocker [D2 · auto, app test]
- GIVEN 5 in `done` with 7 listing it, and 5 deleted
- WHEN the column is built
- THEN 7 has no edge to 5, is not blocked and a notice says the edge was removed

#### Scenario: Closed unmerged blocker [D2 · auto, app test]
- GIVEN 7 waiting on 5 and a merge check finding 5's PR closed unmerged
- WHEN the column is built
- THEN 7 shows `waiting on #5 (closed)` and stays blocked

#### Scenario: Closed then merged later [D2 · auto, app test]
- GIVEN 7 showing `waiting on #5 (closed)` and a later check finding 5's PR merged
- WHEN the check finishes
- THEN 5 is `done`, 7 is unblocked and the unblock notice shows

#### Scenario: Ids never reused [D1 · auto, unit]
- GIVEN 7 with a dangling edge to deleted 5
- WHEN a new task is created
- THEN its id is not 5 and 7's edge still dangles
