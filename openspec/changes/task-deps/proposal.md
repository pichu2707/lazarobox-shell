# Proposal: Task dependencies and result handoff

## Intent

Issue #975, on top of the task board (#928). Tasks on the board are independent today. Real work is ordered: #7 needs #5's branch or result first. The user keeps that order in their head, starts agents too early, and copies by hand what a finished task produced into the next agent.

Outcome: a task can wait on other tasks. The board says what it waits on, warns before launching it early, tells the user when it is unblocked, and lets the user hand a finished task's result to the next agent on an explicit key. The coordinator (#929) will later use the same graph and result record.

## Owner decisions (2026-12-10, binding)

1. `blocked_by` is a DAG. Cycles, self-edges and duplicates are refused with a notice.
2. Blocked is derived: state `todo` and at least one blocker not `done`. No new state. The column shows `waiting on #5, #7`; a file that holds a cycle shows `blocked · cycle`.
3. Soft block: launching on a blocked task asks for `y`, like the shared confirm. A held key never decides.
4. Result: read-only git facts derived by the app (branch, PR, files changed, commit subjects; sanitized) plus an optional user note, stored as `result` in the task record in `.lzr/tasks.json`. Never logged, never in notices.
5. Handoff only on an explicit user key, wrapped as data. Chat: through `send_to_chat` with masking (#911). Terminal agent: only prefills the tile input line; the user presses Enter; the "cannot mask" notice shows every time. Terminal agents never get spawn text.
6. No auto-start. On unblock: notice `tasks: #5 is unblocked`, and the task is selected. Auto-start belongs to #929.
7. Deleting a blocker: the confirm says how many tasks wait on it. On delete the edges are NOT dropped silently: the dependents stay blocked and show `waiting on #N (deleted)` until the user removes the edge with `b`. A blocker whose PR closed unmerged is the same: dependents stay blocked and show `waiting on #N (closed)` until the user removes the edge with `b`.
8. Key `b` opens a dependency picker (`Mode::Deps`, `src/app/tasks/deps.rs`).
9. Stacked worktrees (a dependent branching from its blocker's branch) are opt-in and come last (D5), with the merge-verdict base check, `base_ok` for task branches and `Reason::Dependents` in cleanup.
10. This change owns one pure `TaskResult` struct in `src/core/tasks/`; #974 (agent kits) reuses it for its context slice.

## Scope

### In Scope
- `blocked_by` field, cycle/self/duplicate refusal, derived blocked, `unblocked()` transition.
- `b` picker, column line, soft-block confirm, unblock notice, delete confirm count.
- `TaskResult`: git facts plus note; handoff to chat or terminal tile.
- Opt-in stacked worktrees (D5).
- README.md and README.es.md together, CHANGELOG `[Unreleased]`, per slice.

### Out of Scope / Non-goals
- Auto-start or auto-assignment of unblocked tasks (#929).
- Agent-facing tools to request or publish results (#974).
- Masking for terminal agents; any text sent at spawn.
- Storing results in engram; writes to GitHub.
- A new `blocked` task state.

## Capabilities

### New Capabilities
- `task-dependencies`: edges, refusals, derived blocked, picker, unblock notice, delete behavior.
- `task-results`: `TaskResult` shape, git facts, note, sanitizing, handoff rules.

### Modified Capabilities
- `task-board`: column line `waiting on`, `b` key, delete confirm count.
- `agent-launch`: soft-block confirm; terminal prefill with notice.
- `task-worktrees`: stacked base, merge verdict checks PR base, `base_ok`, `Reason::Dependents`.
- `project-memory-store`: `blocked_by` and `result` in the task record (version stays 1).

## Approach

- Pure model in `src/core/tasks/` (DFS cycle check, `unblocked()`, `TaskResult`); IO only in `src/runtime/task_git.rs`.
- Unknown-key preservation as for `start`/`pr_seen`, so older builds keep the fields.
- Result text is inert data: wrapped, sanitized, masked by the chat path.

## Slices (auto-chain, stacked-to-main, <=400 production lines each)

| # | Content | Est. |
|---|---|---|
| D1 | Model, store fields, cycle DFS, `unblocked()` | ~150 |
| D2 | `b` picker, column, notices, soft block, delete count | ~250 |
| D3 | `TaskResult`: git facts, note | ~250 |
| D4 | Handoff send (chat, terminal prefill) | ~200 |
| D5 | Stacked worktrees | ~250 |

## Affected Areas

| Area | Impact |
|---|---|
| `src/core/tasks/{mod,store,launch,merge,cleanup}.rs` | Modified |
| `src/app/tasks.rs`, `src/app/tasks/deps.rs` | Modified / New |
| `src/runtime/task_git.rs` | Modified: facts, stacked `add` |
| `src/ui/components/task_board.rs` | Modified: column line |

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| Result text leaks secrets to a terminal agent | Med | Explicit key, prefill only, notice each time |
| Prompt injection via commit subjects or note | Med | Wrapped as data, sanitized |
| Stacked PR merged into blocker branch marks done | Med | Verdict checks PR base (D5) |
| Hand-edited file holds a cycle | Low | `blocked · cycle`, never crash |
| #974 diverges from `TaskResult` | Low | This change owns the shape; D3 lands first |

## Rollback

Each slice is one revertible PR. Older builds ignore `blocked_by` and `result`. Stacked worktrees are opt-in and ordinary git objects.

## Success Criteria

- [ ] A cycle, self-edge or duplicate is refused with a notice.
- [ ] A blocked task shows `waiting on #N` and asks `y` before launch.
- [ ] Finishing a blocker shows `tasks: #N is unblocked` and selects it; nothing starts.
- [ ] Handoff reaches chat masked; a terminal tile gets only a prefilled line plus notice.
- [ ] Result text never appears in logs or notices.
- [ ] Deleting or closing a blocker never drops edges silently: dependents show `waiting on #N (deleted)` / `(closed)` until `b` removes the edge.
