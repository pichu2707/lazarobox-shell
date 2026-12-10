# Exploration: task-deps (#975)

Copy of engram `sdd/task-deps/explore` (observation #4454, 2026-12-10).

**What**: Exploration of #975 task dependencies + result handoff on the task board.

**Recommendation**:

1. `blocked_by: Vec<TaskId>` as a real field in Task (+TASK_KEYS, version stays 1), blocked is DERIVED (todo with an undone blocker), not a 5th TaskState; cycle/self refusal in store::refusal.
2. Soft block (launch of a blocked task asks `y`), never auto-start: launch needs picker every time + disk-warning y, so only a notice "#N unblocked"; #929 owns auto-assignment.
3. Result = app-derived facts (branch, pr, files, commit subjects via read-only git) + user-written note, stored in task record `result` (.lzr, not engram), inert data, sanitized; delivered by explicit user action: chat via existing send_to_chat/composer path (masked by chat), terminal agents only via user-visible prefilled input line (unmasked notice), never at spawn.
4. Stacked worktrees = opt-in last slice: Add takes `from` branch; needs Facts.base_ok fix, new cleanup Reason::Dependents, and merge::verdict must check PR baseRefName (a PR merged into the blocker branch would wrongly mark Done).
5. UI: new key `b` -> Mode::Deps picker (toggle), column line 2 shows "waiting on #5" instead of "no live agent".

**Slicing**: D1 model/store/cycle ~150; D2 UI deps.rs ~250; D3 result record + git facts ~250; D4 delivery ~200; D5 stacked ~250 (separate, risky). ~1100 total, 5 PRs.

**Where**: src/core/tasks/{mod,store,launch,merge,cleanup}.rs, src/app/tasks.rs (+new tasks/deps.rs), src/runtime/task_git.rs (add() ~467), src/ui/components/task_board.rs (column ~347, NO_AGENT).

**Learned**: Task.extra already holds `start` and `pr_seen` (precedent); orchestrator handoffs (specs/orchestrator-handoffs) are run-scoped, engram-opt-in -> mirror format (done/left/decisions) but do not reuse storage. #974 overlap: agent-facing tools (request/publish result) belong to #974; data record belongs here.
