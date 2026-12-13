# Delta for Project Memory Store

Slices: D1 `blocked_by`, D3 `result`. The file `version` stays 1. Tags: `[D<n> · kind]` for new scenarios, kinds as in `task-dependencies`; scenarios copied unchanged keep `[auto]`.

## MODIFIED Requirements

### Requirement: The tasks file [S1]
The task board's data MUST live in one file, `.lzr/tasks.json`, in the same `.lzr/` the notes use, resolved from the git repo root; a linked worktree MUST resolve to the main checkout's `.lzr/`, so every worktree of the repo sees the same tasks. The file MUST carry a `version` field (still 1). It MUST be written through the `.lzr` IO thread, atomically (temp file in the same folder, then rename; a crash never leaves a half-written file), and MUST be created on the first task saved, never when the board opens. The file MUST hold only task records (`id`, `title`, `note`, `state`, `branch`, `worktree`, `base`, `pr`, `blocked_by`, `result`, `created`, `updated`) and per launch the agent kind and launch time. `blocked_by` is a list of task ids, omitted when empty. `result` is the `TaskResult` of the task (branch, PR number, changed files, commit subjects, note; see task-results), omitted when there is none. It MUST NOT hold message content, prompts, outputs, tool arguments, tails, secrets or pane ids; a derived blocked flag or state MUST NOT be stored. Text fields MUST be stored sanitized and within their limits (title 80, note 1,000, result caps). The file MUST stay out of git (`.lzr` remains git-ignored, see Gitignore handling) and is never shared; sharing tasks through git is out of this change. Unknown extra fields MUST be ignored on read.
(Previously: records had no `blocked_by` or `result`.)

#### Scenario: One file from any worktree [auto]
- GIVEN a repo with a task worktree at `/r-task-3-x` and a task saved from the main checkout
- WHEN the board is opened from the worktree
- THEN both resolve to `/r/.lzr/tasks.json` and show the same task

#### Scenario: Created on first save only [auto]
- GIVEN a repo with no `.lzr/tasks.json`
- WHEN the board is opened and closed
- THEN no file exists; after a task is created it exists

#### Scenario: Atomic write [auto]
- GIVEN a write interrupted after the temp file is written
- WHEN the store is read
- THEN the previous `tasks.json` is intact

#### Scenario: Only the allowed fields [auto]
- GIVEN tasks with launches saved after a chat with `secret-token` in its transcript
- WHEN the file is read as text
- THEN it holds no `secret-token`, no tail, no pane id and no prompt

#### Scenario: Stays out of git [auto]
- GIVEN a repo using the board
- WHEN `git status` runs
- THEN `.lzr/tasks.json` is not listed as untracked and lazarobox never stages it

#### Scenario: Unknown fields ignored [auto]
- GIVEN a file with an extra field in a task
- WHEN it is read
- THEN the task loads and the extra field is ignored

#### Scenario: Edges and result round trip [D1 · auto, unit]
- GIVEN a task with `blocked_by` of 3 and 5 and a result
- WHEN it is written and read back
- THEN both come back equal, the version is 1 and no `blocked` field exists

#### Scenario: Old file without the new fields [D1 · auto, unit]
- GIVEN a version 1 file written before this change
- WHEN it is read and written again
- THEN every task loads with no blockers and no result and no key is added to tasks that have none

#### Scenario: Result holds only the allowed shape [D3 · auto, unit]
- GIVEN a result built from a branch whose diff held `secret-token` in file contents
- WHEN the file is read as text
- THEN it has subjects and paths only and no `secret-token`

#### Scenario: Concurrent edits to edges [D2 · auto, app test]
- GIVEN the picker open for a task and another process saved the file with a different edge for it
- WHEN Enter saves the picker's choice
- THEN the save meets a newer `rev` and writes nothing, the board shows the file as it is now with the notice `tasks: the file changed on disk; showing it again`, and the user repeats the edit (the edge is not re-applied for them)

## ADDED Requirements

### Requirement: Older builds keep the dependency and result fields (D1, D3)
Reading and rewriting a task record MUST preserve fields it does not know, the way `start` and `pr_seen` are preserved, so a lazarobox that predates this change and edits `tasks.json` (rename, move, launch) MUST NOT drop `blocked_by` or `result` from any task. A newer build reading a file an older build rewrote MUST find the fields unchanged. Invalid dependency data MUST NOT crash: a `blocked_by` that is not a list of integers, or a `result` of the wrong shape, MUST make that record unreadable under the existing rule (skipped, counted, `tasks: skipped N unreadable tasks`), and an edge to an unknown id MUST be kept as a dangling edge, not removed.

#### Scenario: Older build rewrite keeps the fields [D1 · auto, unit]
- GIVEN a task record holding `blocked_by` and `result` read by a model that only knows the earlier fields
- WHEN the task is renamed and the file is written
- THEN the written record still holds the same `blocked_by` and `result`

#### Scenario: Unknown fields survive other edits [D3 · auto, unit]
- GIVEN a record with an unrelated unknown field next to `blocked_by`
- WHEN a state move is saved
- THEN the unknown field, `blocked_by` and `result` are all intact

#### Scenario: Wrong shape is one bad record [D1 · auto, unit]
- GIVEN 5 tasks, one with `blocked_by` set to `"x"`
- WHEN the board opens
- THEN 4 show, `tasks: skipped 1 unreadable tasks` shows and nothing panics

#### Scenario: Dangling edge is kept [D1 · auto, unit]
- GIVEN task 7 with an edge to id 99 that does not exist
- WHEN the file is read and written
- THEN the edge is still there and 7 shows `waiting on #99 (deleted)`
