# Design: Task board (#928)

## Technical Approach

A pure core (`src/core/tasks/`) owns the task model, the store codec, tile geometry, the launch choices, the merge verdict and the cleanup rules. `src/app/tasks.rs` owns one app-wide `Board` (field `tasks: Option<Board>`, `InputMode::Tasks`), rebuilt from live state every frame like layer 1's `agent_rows()`. The `.lzr` IO thread (`runtime/memory_local.rs`) reads and writes `.lzr/tasks.json`; a new `task-git` thread (`runtime/task_git.rs`) runs `git`, `gh`, sizes and the process check. `src/ui/components/task_board.rs` draws the supervise screen over the whole tab body instead of the panes. Layer 1 (`AgentKey`, `agent_snapshot`, `agent_rows`, `AgentClock`, `answer_refusal`) is reused, never copied.

## Architecture Decisions

| Topic | Choice | Rejected | Why |
|---|---|---|---|
| Screen | App-wide full-body view drawn in `screen().body` instead of the tab's panes; PTYs keep feeding and keep their size | Per-chat overlay like `/cost` (`ChatState::open_cost`) | Tiles span every tab and the key works from a shell pane; `/cost` lives inside one chat |
| Terminal tile | Draw straight from `core::pane::Pane::cell(row, col)`: the rows ending at the cursor row, clipped to the tile width | Second PTY reader; resizing the PTY to the tile; copying the screen per frame | Zero allocation, no SIGWINCH to the agent's TUI, one reader stays the only reader |
| Chat tile | `core/tasks/tail.rs` wraps only the last entries (backwards walk, last 4 KiB per entry, stops at the tile's rows) into a board cache keyed `(pane, generation, width)` | `ChatState::lines(width)` | `LineCache` is one slot: a tile width would rebuild the whole history on every streamed token and evict the chat's own cache |
| Ended terminal agent | On `PtyEvent::Status` / `Exited`, copy the tail rows once (≤ tile rows × width) into the link before `remove_pane` | Keep the pane open | `on_pty_exited` removes the pane; one bounded copy keeps the last output and the chip |
| Tile input | Board-owned line field (`core/tasks/field.rs`, 512-char cap). Enter: chat → composer must be empty, text set, then `chat_submit(pane)` (queue, masking, engine checks); terminal → `Effect::WritePty(pane, text + "\r")`, bracketed paste if the child enabled it. Leading `/` refused | Raw key passthrough; writing to a non-empty composer | One send path per agent kind; never clobbers a draft; slash commands would act invisibly in a covered chat |
| Approvals | `y`/`n` on a waiting chat tile go through layer 1's `answer_refusal` + `on_approval_key`; S5 lifts its `Drawn` check into a shared `DrawnAsk` both panels store | A second approval path | Same whole-view, armed and stale-ask rules |
| Store | `.lzr/tasks.json` `{version:1, rev, next_id, tasks:[…]}`; `write_atomic` under `flock(.lzr/tasks.lock)`; save carries the `rev` it read, a different disk `rev` → `Conflict(current)` | Private data dir; one file per task | Proposal decision 1; linked worktrees already resolve to the main `.lzr` (`workspace::memory_root`); CAS stops two instances from losing edits |
| Newer or broken file | Board read-only with a notice, file never written | Overwrite with defaults | Proposal risk table |
| Ids | `TaskId(u32)` from `next_id`, never reused | `PaneId`; UUID | Stable, short in paths (`task/7-fix-login`) and notices |
| Agent link | In memory `HashMap<TaskId, Vec<Link>>`, `Link::Chat(PaneId)` or `Link::Term{pane, program, end}`; disk keeps `{kind, launched}` only | Persisting `PaneId` | `PaneId` is per-run; after a restart the task shows "no live agent" |
| Where agents open | One tab per task, created on its first launch; later agents split into it | Split the focused pane | Keeps tasks apart; jump = activate that tab |
| Worktree | `git worktree add -b task/<id>-<slug> ../<repo>-task-<id>-<slug> <base>`; base = `origin/HEAD` target, else the main checkout's branch; records `start` (the base commit). Existing path → refused | Reuse a folder | Never adopts unknown content; `start` makes the merge check honest |
| Disk warning | Before create: `task-git` sums the task worktrees (`symlink_metadata`, no follow, 512 × blocks, 5 s cap → "at least …"); confirm shows count and total | Size on the UI thread | 10-20 GB trees |
| `CARGO_INCREMENTAL=0` | Not exported | Exporting it for terminal agents | lazarobox runs on any repo; the env would slow builds silently; owner decision 8 is "only warn"; no config key in this change |
| Merge check | On open and `R`: `gh pr list --head <branch> --state all --json number,state,mergedAt,headRefOid`; no `gh`/auth → `git merge-base --is-ancestor <tip> <base>` with `tip != start`, marked "as of last fetch". Auto moves only forward, only when the seen PR state changes | Polling; fetch | Decision 9; a fresh branch is trivially an ancestor; manual moves win |
| Cleanup | Pure `cleanup::verdict(Facts) -> Verdict` porting `clean-builds.sh`: not main, not lazarobox's own checkout, not locked, not base branch, exists, `status --porcelain --untracked-files=normal` empty (a failed status = refuse), HEAD in base OR gh `MERGED` with `headRefOid == HEAD`, no running exe under it (`/proc/*/exe`; macOS `ps`; else refuse), no live pane or link inside it. Then `git worktree remove` and `git branch -d`; a refused `-d` (squash) keeps the branch with a notice | `-D`; `--force` | Decision 3 and proposal out-of-scope |
| Terminal agents | `claude`, `codex`, `gemini`, `opencode` found with the existing `find_on_path`; `SpawnSpec{program, args: [], cwd: worktree, report_status: true}` | A shell wrapper | Exit code gives done/failed; no shell parsing |
| Prefix key | `Ctrl+Space B` (board), unhinted | `T` (tags), `s` (summary) | Free at the root; hint row is full |

Chips: chat Waiting → `waiting`, Working → `running`, Idle → `idle`, Failed → `failed`, workers as layer 1. Terminal: alive → `running`; exit 0 → `done`; other → `failed`; stopped from the board → `cancelled`. Order: waiting, running, idle, ended.

## Data Flow

    /tasks | Ctrl+Space B ─> open_board ─> LocalCmd::TasksLoad{root} ─> .lzr thread ─> LocalReply::Tasks
                           └─> TaskGit::PrCheck* ─> task-git ─> AppEvent::TaskGit ─> forward moves ─> TasksSave{rev}
    frame ─> board_view(): tasks × links × agent_rows() × clock ─> tiles (cell reads | tail cache) ─> TaskBoard
    key (InputMode::Tasks; sub-mode Nav | Field | Picker | Confirm) ─> app/tasks.rs ─> effects

## File Changes

| File | Action |
|---|---|
| `src/core/tasks/{mod,store,field,tiles,tail,launch,merge,cleanup}.rs` | Create (pure) |
| `src/core/ai/memory/local/port.rs`, `src/runtime/memory_local.rs` | `TasksLoad`/`TasksSave`, replies, lock, gitignore on create |
| `src/runtime/task_git.rs`, `src/runtime.rs` | Create thread; route `Effect::TaskGit`, `AppEvent::TaskGit` |
| `src/app/tasks.rs`, `src/app/tasks/{launch,tiles,cleanup}.rs` | Create |
| `src/app.rs`, `src/ui/theme.rs` | `InputMode::Tasks` ("TASKS"), field, routing, Status/Exited hooks |
| `src/core/prefix.rs`, `src/core/ai/chat/folder.rs`, `src/app/chat.rs` | `B`, `Command::Tasks/TasksArgs`, dispatch, `open_chat_in(folder)` |
| `src/app/agents.rs`, `src/core/ai/agents.rs` | Shared `DrawnAsk`; `AgentRow.task` |
| `src/ui/components/task_board.rs`, `src/ui/mod.rs` | Create; draw instead of panes |

## Slices (stacked-to-main, ≤400 production lines, tests excluded)

| # | Content | ~lines | Needs layer 1 |
|---|---|---|---|
| S1a | Core model, slug, states, store codec, `.lzr` load/save with CAS | 300 | No |
| S1b | Board screen, `/tasks`, `B`, column, create/rename/move/delete, footer, notices | 380 | No |
| S2 | `task-git`: worktree add, sizes, disk confirm, start | 330 | No |
| S3a | Launch picker (chat), chat in worktree, task tab, links, `doing`, jump, `AgentRow.task` | 280 | agent-overview S1 |
| S3b | Chat tiles: tail cache, grid, paging, chips, totals | 300 | agent-overview S1 |
| S4 | Terminal agents: detection, spawn, masking notice, second-agent confirm, cell tiles, exit copy, stop | 360 | agent-overview S1 |
| S5 | Tile input line, `y`/`n` via shared `DrawnAsk` | 250 | agent-overview S2 |
| S6 | Merge check, forward moves, `R` | 260 | No |
| S7 | Cleanup verdict, confirm with size/state, remove | 340 | No |

README.md + README.es.md + CHANGELOG in each slice (outside the budget).

## Testing Strategy

| Layer | What | How |
|---|---|---|
| Unit | codec, version gate, CAS, slug, geometry, tail bounds, merge verdict, every cleanup rule | strict TDD in `core/tasks` |
| Runtime | atomic write, lock, CAS conflict; git runner (add, sizes, status, ancestry) on a temp repo | `tempfile`; chat-in-worktree tests use a non-`/tmp` root (the jail refuses `/tmp`) |
| App | keys, notices, launch, links, Status/Exited, answers | `src/app/app_tests/tasks.rs` via `App::update` |
| Render | 80×24, 140×30, 1×1 | `TestBackend` + `insta` |

## Migration / Rollout

No migration, no config keys. Each slice reverts alone; a leftover `tasks.json` is inert.

## Open Questions

- [ ] Spec agent: confirm `Ctrl+Space B` and the `idle` chip (owner list had no idle).
- [ ] Squash merges keep the local branch (`-d` refuses). Accept, or allow `-D` when gh reports `MERGED` with the same head?
