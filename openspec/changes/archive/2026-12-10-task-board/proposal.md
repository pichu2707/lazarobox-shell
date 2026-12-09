# Proposal: Task board (tasks that own a worktree and their agents)

## Intent

Issue #928, layer 2 of the agent supervisor. Layer 1 (agent-overview, #493) shows which agents run and which wait for the user. It does not say what each agent is working on, where its files live, or when the work is finished. Today the user creates worktrees and branches by hand, remembers which pane works on which issue, and cleans up build folders later (`AGENTS.md`: a worktree's `target/` grows to 10-20 GB).

Who: a user running several agents in parallel on one repository. Why now: layer 1 makes many agents visible; without tasks the user still tracks the "why" and the cleanup in their head. Layer 3, the project coordinator (#929), needs tasks as its unit of work.

Outcome: a per-repo board of tasks. A task owns one worktree and branch, launches agents there, moves to done when its PR merges or by hand, and then offers a safe cleanup.

## Owner decisions (2026-12-08, binding)

1. Tasks are private per repo, stored in `.lzr/`. Sharing them through git would need the same trust level as foreign notes and is not part of this change. GitHub stays read-only: no writes to issues, projects or PRs.
2. A task closes when its PR merges, and also by a manual move.
3. On done, lazarobox asks to clean up the worktree and branch, showing size and state. It never deletes dirty or unmerged work.
4. One worktree per task. A second agent on the same task needs a confirmation that warns both agents share the branch and files.
5. "New agent" on a task asks every time which agent to launch: the lazarobox chat (secret/PII masking, approvals) or a terminal agent (claude, codex, gemini, opencode), with a clear notice that lazarobox cannot mask what those processes send.
6. The board is a **supervise screen** (owner reference: a Kairos-like screenshot, 2026-12-08), opened with `/tasks` and a prefix key, covering the tab like `/cost`: a left column lists the tasks (id, title, state, the agents under each task with their live state, and a "new agent" action per task); the rest is a grid of live agent tiles, one per agent at work, each with its title and task, a state chip (running, waiting, done, failed, cancelled), the live tail of its output, and an input line to write to it; tiles page in groups when there are more than fit; a footer line gives totals (tasks, agents, live). The owner manages agents from there: jump to one, answer it, stop it, mark it done, launch a new one for a task.
7. Task worktrees are siblings of the repo (`../<repo>-task-<id>-<slug>`), never inside it. Later (not this change): work on a task's worktree from a lazarobox screen that controls and orchestrates its agents, instead of only through a plain terminal pane. Recorded as a follow-up for the coordinator layer (#929).
8. Disk: the board only warns (how many task worktrees exist and their total size) before creating one, and offers cleanup on done. No shared build folder between task worktrees.
9. The merge check runs only when `/tasks` opens and on a refresh key. No background polling.
10. Importing a task from a GitHub issue comes later, not in the first slices.
11. Deleting a task that still has a worktree is refused, with a notice, until the worktree is cleaned up.

## Scope

### In Scope
- Task model, states, and a store in `.lzr/` shared by every worktree of the repo.
- Supervise screen (`/tasks` and a prefix key): task column plus a grid of live agent tiles; every task and agent action starts from it; create, rename, move, delete.
- Worktree and branch creation per task, with disk-cost warnings.
- Agent launch picker (chat or terminal agent), link to layer 1 rows, jump.
- Read-only PR-merge detection through `gh`, with a git fallback.
- Done cleanup with the `scripts/clean-builds.sh` safety rules.
- README.md and README.es.md together, CHANGELOG `[Unreleased]`, in each slice.

### Out of Scope
- Writes to GitHub (issues, projects, PR creation), `git push`, sharing tasks through git.
- The coordinator (#929): assigning, splitting or reviewing tasks automatically.
- Deleting build folders on their own, or any delete of dirty, unmerged or running work.
- Masking or approvals for terminal agents.

## Capabilities

### New Capabilities
- `task-board`: task model, states, store, board view, keys, manual moves, notices.
- `task-worktrees`: worktree and branch creation, size display, merge detection, done cleanup and its safety rules.
- `agent-launch`: the per-launch picker, terminal-agent detection on `PATH`, the masking notice, the second-agent confirmation, the task-agent link.

### Modified Capabilities
- `agent-overview` (from the layer 1 change): rows show the task they belong to.
- `chat-pane`: the `/tasks` slash command; a chat launched for a task starts in its worktree.
- `modal-input`: the board key and input mode.
- `project-memory-store`: the tasks file in `.lzr/`.

## Approach

- **Data model (pure, `src/core/tasks/`).** `Task { id, title, note, state, branch, worktree, base, pr, created, updated }`, versioned. `id` is stable (`PaneId` is not). No IO in this module.
- **States.** `todo -> doing -> review -> done`. Every manual move is allowed. `doing` is set when the first agent launches, `review` when an open PR for the branch is found, `done` on merge or by hand.
- **Storage.** One file, `.lzr/tasks.json`, written through the `.lzr` IO thread (`runtime/memory_local.rs`), atomically (temp file and rename). Linked worktrees already resolve to the main checkout's `.lzr` (`runtime/workspace.rs`), so every task worktree sees the same board. `.lzr` stays git-ignored.
- **Agent link.** An in-memory map from task id to layer 1 `AgentKey`s. Only the agent kind and launch time are stored on disk; after a restart a task shows "no live agent". The board reads states from layer 1 (`AgentState`, `AgentClock`). Terminal agents show running or exited.
- **Worktree lifecycle.** Created on the first launch (or an explicit start) with `git worktree add -b task/<id>-<slug> <path> <base>`. The path is a sibling of the repo, never under `/tmp` (the jail refuses it). Before creating, the board shows how many task worktrees exist and their total size. Sizes are computed off the UI thread.
- **Launch.** Chat: `App::open_chat_pane` with the worktree as folder. Terminal agent: `Effect::SpawnPane` with program, args and worktree cwd. A program not on `PATH` gives a notice.
- **Merge detection (read-only).** `gh pr list --head <branch> --state all --json number,state,mergedAt`. Without `gh` or auth: `git merge-base --is-ancestor <branch> <base ref>` against the local refs; lazarobox never fetches, and the board says the result is as of the last fetch. Runs on board open and on a refresh key.
- **Done cleanup.** A pure port of the `clean-builds.sh` rules (the script lives in this repo, not in the user's). Remove only when the worktree is clean, has no untracked files, its commits are in the base ref, it is not locked, and no process runs a binary from it. Then `git worktree remove` and `git branch -d` (never `-D`). Otherwise list the reason and change nothing. The confirmation shows size, branch and state.
- **Notices.** Every refused key or action shows a notice; alert text never includes task content.

## Slice plan (auto-chain, stacked-to-main, ≤400 production lines each)

| # | Content | Est. prod. lines |
|---|---|---|
| S1 | Task model, states, `.lzr/tasks.json` store, supervise screen (task column, agent tiles), `/tasks`, key, create/rename/move/delete, notices | 330-400 |
| S2 | Worktree and branch per task, sizes off-thread, disk warning before create | 250-350 |
| S3 | Launch picker, chat in worktree, task-agent link, layer 1 task column, jump | 280-380 |
| S4 | Terminal agents: `PATH` detection, spawn, masking notice, second-agent confirmation | 200-300 |
| S5 | PR-merge detection (`gh`, git fallback), automatic `review`/`done`, refresh key | 200-300 |
| S6 | Done cleanup: safety rules, size and state in the confirmation, remove worktree and branch | 250-350 |
| Later | Coordinator (#929); sharing tasks through git with foreign-note trust | - |

## Affected Areas

| Area | Impact |
|---|---|
| `src/core/tasks/`, `src/app/tasks.rs`, board view in `src/ui/components/` | New |
| `src/runtime/memory_local.rs`, `src/runtime/workspace.rs` | Modified: tasks file, worktree resolution |
| `src/app/chat.rs`, `src/core/ai/chat/folder.rs` | Modified: `/tasks`, chat in a worktree |
| `src/core/ai/agents.rs`, `src/app/agents.rs` | Modified: task column |
| `src/core/prefix.rs` | Modified: board key |
| `src/runtime/` (new git/gh runners) | New: worktree add/remove, read-only `gh` |

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| Disk fills with one `target/` per task (10-20 GB each) | High | Count and total size before create; cleanup offered on done; sizes on the board |
| Cleanup deletes work | Low | Ported safety rules, `git branch -d` only, refusal lists the reason; tests per rule |
| Merge state wrong (no `gh`, stale refs, squash merges) | Med | `gh` first; fallback marked "as of last fetch"; manual move always works |
| Users assume terminal agents are masked | Med | Notice on every launch, per owner decision 5 |
| Two agents edit the same files | Med | Confirmation with the shared-branch warning |
| `.lzr/tasks.json` corrupt or from a newer version | Low | Atomic write, version field; unreadable file gives a notice and is never overwritten |
| Layer 1 not merged yet | Med | S1-S2 do not need it; S3 starts after agent-overview S1 |

## Rollback Plan

Each slice is one revertible PR. Reverting leaves `.lzr/tasks.json`, which nothing reads; it is safe to delete. Worktrees and branches created by tasks are ordinary git objects that `git worktree remove` or `scripts/clean-builds.sh` handle. No config keys are added.

## Dependencies

- agent-overview (#493) S1: `AgentKey`, `AgentState`, `AgentClock`, the `/agents` panel. Needed from S3.
- `git` on `PATH`; `gh` optional (fallback exists).

## Success Criteria

- [ ] A task created in the main checkout shows on the board opened from any of its worktrees.
- [ ] Launching an agent on a task creates `task/<id>-<slug>` in a sibling worktree and opens the chosen agent there; the picker appears every time.
- [ ] A terminal-agent launch shows the masking notice; a second agent asks for confirmation.
- [ ] A merged PR moves the task to `done` on refresh; the cleanup refuses a dirty or unmerged worktree and says why.
- [ ] Every refused key or action shows a notice.

## Second round (owner, 2026-12-08)

All answered; see decisions 7-11 above. Follow-up for the coordinator layer (#929): work on a task's worktree from a lazarobox screen that controls and orchestrates its agents, not only through a plain terminal pane.
