# Proposal: The chat works with the task board

## Intent

First part of #929. Today no chat tool reads or changes the task board: the user has to create every task, set every dependency and launch every agent by hand. This change lets the user plan a project in the chat, for example "split this Django site into tasks", and have the chat put the plan on the board and start its agents, with the user approving each change.

Found in real use of 1.62.5 (2026-12-19): the user asked the chat to manage the board and to start more agents, and it has no tool for either. They also expected the board to open lazarobox's own side chat to manage the tasks, and got a Claude Code session: the picker does not tell `chat` from the external programs, and the board covers the whole tab, so no chat can be seen beside it.

## Scope

In scope, one slice each:

0. **The chat beside the board, and clear names in the picker.** A key on the board opens a lazarobox chat next to it, with both visible, to manage the whole board; on a narrow terminal the two alternate. The picker of `a` calls its first row `lazarobox chat` and marks the others as external programs.
1. **`board_read`**: tasks, states, dependencies, what is blocked and why, and the live agents of each task with their state.
2. **`board_create`**: one call creates one or several tasks with their notes and dependencies. One approval shows the whole plan.
3. **`board_launch`**: starts an agent for one task. One approval shows the task, the agent, the folder, the branch and the exact first message. The `y` also sends that message, so the agent starts working.
4. **The same start from the board**: the board's launch offers to send the task brief at once, after showing it. Leaving it in the input line stays possible.
5. Both READMEs and the CHANGELOG, in the slice that changes each behaviour.

Out of scope:

- Choosing the engine or model of a task (see Follow-up).
- Deleting, renaming or moving tasks, merging branches and cleaning worktrees from the chat. The board keeps doing these.
- Orchestrator workers shown in their own panes, and the board in a folder with no repository (#1079). Both are separate changes.
- Agents that work with fewer questions, and agents that start other agents (see Follow-up).
- Starting agents with no approval, or a loop that runs the whole plan alone.

## Capabilities

### New Capabilities

- `chat-board-tools`: the three tools, what each approval shows, limits and refusals.

### Modified Capabilities

- `agent-tools`: a new tool family; `board_read` joins the tools that need no `y` on a local engine.
- `agent-launch`: the picker names the lazarobox chat and marks external programs; a launch can start from an approved chat request, beside the board's picker, and an approved launch can send the first message.
- `task-board`: a chat can be open beside the board; an open board shows tasks the chat created, without losing a field being edited.

## Approach

**The app answers the tools, not the process runner.** `memory_note` already goes from the tool call to the app, then to the `.lzr` thread and back to the waiting call. The board tools take the same route. The pane-reading tool is the precedent for adding an approval that shows frozen text. The tools live in the common registry, so the five engines with verified tools (claude, codex, gemini, ollama, llamacpp) are offered them in the same way.

**Reads and saves need no open board.** The `.lzr` thread already loads and saves tasks with the board closed. The tools use their own range of request numbers, as launches do, so a reply never reaches the wrong owner. The existing check of the file's revision and hash stays: if the file changed between the approval and the save, nothing is written and the tool says so.

**Launch is the expensive part.** Today it is a sequence of board screens: picker, dependency check, worktree, second-agent question. Slice 3 first separates those steps from the screens, with no change in behaviour, and then calls them from the approved request.

Illustrative approval of a plan; the design fixes the wording:

```text
Create 4 tasks on the board of my-site?
  A  Create the Django project
  B  Blog models            waits for A
  C  Page templates         waits for A
  D  Connect blog and pages waits for B, C
y create all · n refuse
```

## Rules

- A `y` covers only what the prompt showed whole. If the plan does not fit, it needs the full view, as other approvals do.
- `board_create` writes all the tasks or none. A cycle, an unknown dependency or a limit refuses the whole plan before the prompt, and says which task is wrong.
- Text in `.lzr/tasks.json` can come from a cloned repository. The model gets it cleaned, capped and marked as untrusted data. It can never approve, create or launch anything.
- On a cloud engine `board_read` asks first, and its result passes the same masking as other tool results. `local_only` applies unchanged.
- No refusal is silent: the model gets the reason and the user sees a line in the chat.
- The launch record keeps holding only the agent kind, the time and the loadout.
- `board_read` does not start the auto-run block: task text is typed by the user on the board and nothing imports it from GitHub. It is cleaned, redacted and marked as untrusted, as the text of a project file is.
- `board_create` must record on a task that its text was written by a chat that had read GitHub text, and `board_read` then starts the block when it returns such a task. This belongs to the `board_create` slice and is not built yet.

## Assumptions to confirm

| # | Topic | Default |
|---|---|---|
| 1 | Approval of a launch | One `y` in the chat per agent. It replaces the picker, because it shows the same choices. |
| 2 | Agent that starts | A lazarobox chat, unless the user asked for a terminal agent. A terminal agent also shows today's notice that its text is not masked, and it gets no first message: the owner decided that on 2026-12-10, and this change keeps it. |
| 3 | Blocked task, or one with a live agent | Refused with the reason. The user can still force it from the board. |
| 4 | First message of a launched chat | **Decided by the owner (2026-12-19):** the `y` sends it. The approval shows the whole text first; a text that was not shown whole is not sent and waits in the input line. |
| 5 | Who gets the tools | Normal chats. The orchestrator's coordinator comes after slice 3; its workers never get them. |
| 6 | Switch | One `Board` row in the Tools tab, off by default as the other families are. |
| 7 | Tasks per call | At most 20. |

Assumption 4 changes a current rule: today the brief is never sent by itself. The task note can come from a cloned repository, so the `y` must cover the text that is sent, not only the launch.

## The board stays the place to supervise

The chat tools are a second way in, not a replacement. Everything the chat does shows on the board, and every task can still be created, launched, answered and stopped there. Several agents at once already have their own worktree and tile, so a frontend and a backend task can run side by side; the dependencies say what must wait.

## Follow-up: how closely each agent is supervised

Asked for by the owner on 2026-12-19, as its own change after this one. Some agents should ask at every step; others should work alone and be reviewed on the board.

- **Two ways to launch:** `supervised` (today's approvals) and `on its own`, chosen per task and shown on its tile.
- **On its own is a fixed, visible limit, not "allow everything".** To decide: which actions inside its own worktree need no question. Commit, push, paid engines and anything outside the worktree are candidates to always ask.
- **Agents that need other agents:** a running agent proposes child tasks. They appear under its task on the board, with a limit on depth and number.
- **It needs its own spec change.** `agent-tools` says every tool call outside a short list needs a `y` and that there is no "always allow".

## Follow-up: a level per task

Agreed as the next goal, not part of this change. Each task gets a level that describes the work (local, paid and cheap, paid and strong) and never a brand; each level lists candidates from any engine. The chat proposes the level and the user confirms it.

- **Order:** rules first; then results kept on this machine (model, checks passed, cost); then a comparison with Laya on those results (#763, #803).
- **For users who do not know models:** three choices (free on my computer, balanced, best quality) and a spending limit.
- **It needs its own spec change.** `agent-orchestrator` says lazarobox never picks an engine or a model and never escalates to the cloud by itself, `agent-loadouts` forbids a model in a loadout, and `agent-launch` limits what a launch record stores.
- **Nothing to prepare in the file:** `tasks.json` already keeps keys it does not know, so a later `level` key needs no migration.

## Risks

| Risk | Mitigation |
|---|---|
| Small local models call tools badly (seen in #763 with `qwen3:14b`) | Few arguments, refusals that say how to fix the call, and a live check per engine before each release |
| Text in a cloned repository steers the model | Marked as untrusted data; every write and launch needs a `y` |
| Separating launch from the board breaks today's launches | A first pull request with no behaviour change, under the existing launch tests |
| Two agents on local models compete for the graphics card | Not solved here: a server may queue them or load one model at a time. Measure it on the owner's 16 GB card before promising parallel local work |
| Several agents at once cost money | One approval per agent; no automatic start |

## Delivery

Stacked pull requests to main, each within the project's size limit for production lines:

1. The chat beside the board, and the picker names. After the fix of the board closing by accident (`fix/board-accidental-close`), which changes the same keys.
2. `board_read`.
3. `board_create`.
4. Launch steps separated from the board's screens, no behaviour change.
5. `board_launch`, and the start from the board.

Each is useful alone and can be reverted alone. After the third, the user can already plan a project from the chat and launch from the board.

Approved by the owner on 2026-12-19, with slice 0 first.

## Success criteria

- From the board, one key opens a lazarobox chat beside it, and the user can type in the chat while the board stays in view.
- The picker never lets an external program be taken for the lazarobox chat.
- From a chat in an empty repository, one request creates four dependent tasks with one `y`.
- The chat answers what is running, what is blocked and what can start next, and it matches the board.
- The chat starts agents for two free tasks with one `y` each, both begin working with no further key, and it refuses a blocked one with the reason.
- Nothing is written or launched after `n`, `Esc` or a changed file.
