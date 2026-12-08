# Design: Agent overview (#493)

## Technical Approach

Pure core (`core/ai/agents.rs`) owns row types, state mapping, ordering, the per-state clock and the 80-column line fit. `ChatState::agent_snapshot()` is the only read of chat internals. `app/agents.rs` aggregates every tab, owns the AGENTS overlay keys, the jump and (S2) answers through the chat's own `on_approval_key`. A popup modelled on `ui/components/link_list.rs` draws it. S3 turns the clock's transitions into alerts.

## Architecture Decisions

| Decision | Choice | Rejected | Why |
|---|---|---|---|
| Where state lives | App field `agents: Option<AgentPanel>` (selection keyed by `AgentKey`), rows rebuilt per frame | Cached `Vec<AgentRow>` | Spec: no stale rows; a key-based selection survives reorders |
| Elapsed time | `AgentClock` in core: `observe(&[(AgentKey, AgentState)], now) -> Vec<Transition>`, fed at the end of `App::update` (except `Pty`/`Mouse`/`AnimTick`) | Stamping `Instant`s in `ChatState`/`Approvals` | `worker_row` and `Approvals::open` take no clock; one tracker also gives S3 its transitions; ended workers use `WorkerRow.elapsed` |
| Ask summary | Snapshot holds `AskRef { id, full_view }` (`full_view` from the ask kind); the aggregator adds `summary` from `App::approval_prompt(pane)` (`target · command`, one line) | Second summary builder in core | One source of "as the chat shows it"; the prompt depends on app state (run target) |
| Full view | `ApprovalAsk::needs_full_view()` (Batch, Commit, Screen, Folder, GithubGrant, ToolGrant, DriveGrant, Panes) OR app-side `prompt.notice.is_some()` | Answering those from the panel | Those asks have their own handlers or facts that must be on screen |
| y/n path | Panel calls `self.on_approval_key(pane, key, false)` after its own guards | Calling `close_approval` directly | Same arming, fit, run-target and decline rules |
| Stale-ask guard | Renderer stores the drawn ask id in `Cell<Option<(PaneId,u64)>>`; `y`/`n` act only if the fresh pending id matches | Trust the rebuild | An event between draw and key could swap the ask |
| No BEL | Add `bell: bool` to `Effect::Notify`; turn-end passes `true`, alerts `false`; the runtime rings and arms the late bell only when `bell` | Reusing `Effect::Notify` as-is | Today `auto` rings BEL (`rings_at_once`) and `desktop` falls back to BEL |
| Chat failure alert | None new: the existing turn-end notice is that alert | A second alert | Spec: one notice per event |
| Alert modes | `auto`/`desktop` only (`wants_desktop`); `bell` and `off` send nothing | Desktop in `bell` mode | The user chose no desktop notice |

State mapping: own pending approval or orch alert -> waiting; `Phase::Waiting/Streaming` -> working; idle + `turn_failure` -> failed; idle -> idle. Worker: Queued/Running -> working (waiting if the pending or queued ask's `worker()` is it, or `orch_alert.worker`); Done/Failed/Cancelled/TimedOut map 1:1; Refused -> failed. Only workers of `orch_run` are listed.

## Data Flow

    App::update ─end─> snapshots (all chat panes) ─> AgentClock.observe ─> S3 alerts ─> Effect::Notify{bell:false}
    frame ─> App::agent_rows() = tabs × panes × ChatState::agent_snapshot() + clock.since + prompt summary
          ─> agents::order ─> AgentsPopup (agents::fit_line, 80 cols)
    key (InputMode::Agents) ─> app/agents.rs ─> select | jump (activate, set_focus_in, select_worker, view_worker) | y/n ─> on_approval_key

## File Changes

| Slice | File | Action | ~prod lines |
|---|---|---|---|
| S1 | `src/core/ai/agents.rs` | Create: `AgentKey`, `AgentState`(+label), `AgentSnap`, `AgentRow`, `order`, `AgentClock`, `fit_line` | 140 |
| S1 | `src/core/ai/mod.rs`, `src/core/ai/chat/mod.rs` | `pub mod agents`; `agent_snapshot(&self) -> Vec<AgentSnap>` | 45 |
| S1 | `src/core/ai/chat/folder.rs`, `src/app/chat.rs` | `Command::Agents/AgentsArgs`, `//agents`; dispatch | 15 |
| S1 | `src/core/prefix.rs` | `unhinted(act('A', "agents", ShowAgents))` | 3 |
| S1 | `src/app.rs`, `src/ui/theme.rs` | `InputMode::Agents` ("AGENTS"), field, key routing and modal set, Ctrl+Space notice, `ShowAgents`, clock observe | 30 |
| S1 | `src/app/agents.rs` | Create: open, rows, keys, jump, notices | 120 |
| S1 | `src/ui/components/agents.rs`, `src/ui/mod.rs` | Create popup; draw after the link list | 85 |
| S2 | `src/core/ai/chat/approval.rs` | `needs_full_view` (kind-derived; no settable flag, no `full_view` field) | 30 |
| S2 | `src/core/ai/agents.rs`, `chat/mod.rs` | `AskRef` in snapshot, summary line | 30 |
| S2 | `src/app/agents.rs`, `src/app/run.rs` | y/n guards, drawn-id check; `on_approval_key` visibility | 70 |
| S2 | `src/ui/components/agents.rs` | ask line under selected waiting row, y/n hint | 30 |
| S3 | `src/core/ai/chat/notify.rs` | `Alert`, `alert_for(Transition)`, `AlertGroup` (5 s), `alert_body` | 90 |
| S3 | `src/app.rs`, `src/app/agents.rs`, `src/app/context.rs` | emit alerts after observe; flush group on `MemoryTick`; `memory_waiting` includes an open group | 45 |
| S3 | `src/app.rs`, `src/runtime.rs` | `Effect::Notify.bell` | 12 |

All slices: README.md + README.es.md + CHANGELOG (docs, outside the budget). S1 ≈ 440 at the upper estimates, so S1 ships as two PRs: S1a = core + snapshot + clock (≈200; its items have no caller until S1b, so check the crate's `dead_code` lint before splitting), S1b = wiring + app + popup (≈240). S2 ≈ 160, S3 ≈ 150.

## Interfaces / Contracts

```rust
pub enum AgentKey { Chat(PaneId), Worker(PaneId, WorkerKey) }
pub struct AgentSnap { key: AgentKey, state: AgentState, engine: String,
    model: Option<String>, ended_after: Option<Duration>, ask: Option<AskRef> /* S2 */ }
pub struct AgentRow { snap: AgentSnap, tab: usize, folder: Option<String>,
    since: Option<Instant>, summary: Option<String> /* S2 */ }
pub fn fit_line(row: &AgentRow, now: Instant, width: usize) -> String; // cut folder > model > engine, ends with '…'
```

Notices (fixed text): empty-panel key, edge of list, unbound key (lists keys), Ctrl+Space ("Esc closes the agents panel"), vanished target, `y`/`n` on S1 ("Answer it in its chat: Enter goes there"), not waiting, queued behind another ask, full view, not armed (`JUST_OPENED`), ask changed.

## Testing Strategy

| Layer | What | Approach |
|---|---|---|
| Unit | mapping, order, clock (injected `Instant`), fit_line at 80/140/1, alert_for, grouping | `core/ai/agents.rs` tests, `notify.rs` tests, strict TDD |
| Unit | `agent_snapshot` purity/no content, `parse_command` | `chat/state_tests.rs`, `folder_tests.rs` |
| App | open/close/keys/jump/y-n/alerts | `src/app/app_tests/agents.rs` via `App::update` |
| Render | 80x24, 140x30, 1x1..10x2 | `TestBackend` + `insta` |

## Migration / Rollout

No migration. No config keys. Each slice is one revertible PR (auto-chain, stacked-to-main).

## Open Questions

- [x] Spec says the snapshot carries the ask summary; the design attaches it in the aggregator. Closed: built as designed, the aggregator adds the summary from `App::approval_prompt`; the spec's snapshot requirement is read accordingly.
- [x] Spec chat-notify note says the app never writes BEL; `auto` does today. Closed: `Effect::Notify.bell` keeps alerts BEL-free, and the spec now allows the BEL only in the owner's `bell` mode.
- [x] `bell` mode sends no agent alert. Closed by the owner decision below: bell mode rings for alerts (built, task 4.7).

## Owner decision (2026-12-08)

- In `[ai] notify = "bell"` mode, agent alerts (S3) ring the bell too, under the same grouping (one bell per grouped alert). It is the last, separable task of S3: if it complicates the slice, it may be deferred as a later improvement without blocking S3.

## As built (verify drift closed)

- Full view is derived from the ask kind only; there is no `Approval.full_view` field and no `Approvals::flag_full_view`. The kind list includes `Panes`.
- Alert flush runs at the end of every observing update, not only on `MemoryTick`.
- Urgent alerts (wait, failure) of one update are folded into one notice, deduplicated per pane and kind: one alert keeps its fixed text, several read `N agents need you`. A due group notice stays apart. This replaces the earlier "each its own notice" plan.
