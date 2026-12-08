# Proposal: Agent overview (lazarobox's own agents: state, place, waiting for you)

## Intent

Issue #493. Each chat pane holds its own phase, approvals and orchestra worker rows (`ChatState`, `worker_row` in `core/ai/chat/mod.rs`; `Approvals` in `approval.rs`). Nothing gathers them across panes and tabs. So the user learns that an agent needs them only by visiting its pane. A pending approval does not notify at all today: `should_notify` fires only when a chat turn ends (`core/ai/chat/notify.rs`).

Who: a user running several chats or an orchestra run across tabs. Why now: orchestra runs can start many workers that queue approvals in panes the user is not looking at.

This change narrows and replaces the draft `agents-overview` (2026-11-10, commit 18cebabf), removed in this change; it stays in the git history. The owner's decisions below answer its Q1-Q6. CLI agents in terminal panes, and branch/worktree and cost, are later slices of #493. The next layers on top of this overview are separate goals: #928 (task board with an agent per task) and #929 (project coordinator).

## Owner decisions (2026-12-08, binding)

1. An overlay panel, not a sidebar, read-only by default. Opened with the chat slash command `/agents` (parsed like `/cost`, `chat/folder.rs`) and with `Ctrl+Space A` (unhinted: the root hint line is full).
2. Slice 1 lists only built-in chat panes and orchestra workers, across every tab. Each row shows:
   - state: waiting for you / approval pending, working, idle, done, failed, cancelled, timed out
   - engine and model, tab and pane, folder, elapsed time
   - a mark on agents that are waiting for the user
3. Alerts are a desktop notice plus sound, through the existing notify settings and never terminal BEL. They fire when an agent starts waiting for an approval, when an agent fails, and when each worker finishes. Worker-finished alerts within a few seconds of each other are grouped into one notice.
4. Panel keys:
   - `↑`/`↓` select a row.
   - `Enter` jumps to the chat pane, or opens the worker transcript.
   - `y`/`n` approve or deny the selected agent's pending approval. The row first shows the tool and an argument summary, as the chat shows it.
   - An approval the chat must show in full (flagged as needing full view, for example the chat-guardrails forced approval) can only be answered from the chat. Pressing `y`/`n` on it shows a notice saying so.
5. Agents outside lazarobox are out of scope.
6. Every key in the panel either acts or shows a notice.

## Scope

### In Scope
- A pure agent-row model, its ordering (waiting, then working, then the rest) and elapsed time.
- An aggregator in the app over every tab and pane, the overlay renderer, `/agents`, `Ctrl+Space A`, and the jump.
- Approve and deny from the panel, with the full-view refusal.
- Alerts for an approval wait, a failure, and a worker finishing (grouped).
- README.md and README.es.md together, plus the CHANGELOG, in each slice.

### Out of Scope
- CLI agents in panes (claude/codex/gemini by program name, running/idle, Linux first): later.
- Git branch/worktree and cost columns: later.
- Agents outside lazarobox, a sidebar, typing a reply from the panel, and new orchestra run states.

## Capabilities

### New Capabilities
- `agent-overview`: the rows, states, ordering, the overlay, its keys, the jump, approve/deny from the panel, the full-view rule, and the notices.

### Modified Capabilities
- `modal-input`: the `Ctrl+Space A` key and the panel's input mode.
- `chat-pane`: the `/agents` slash command.
- `chat-notify`: new triggers (approval wait, failure, worker finished) and grouping.

## Approach

- **Core (pure).** `src/core/ai/agents.rs` holds `AgentRow { kind, state, engine, model, tab, pane, folder, since, waiting, ask }` and its ordering. Tests need no IO.
- **Snapshot accessor.** `ChatState` gets one read-only method that returns the agent rows of its chat and workers. The app does not reach into private fields.
- **App.** `src/app/agents.rs` handles opening, aggregation, keys, the jump (activate the tab, focus the pane, `open_run_view` for a worker) and approve/deny. Approve/deny goes through the same path as the chat's approval keys. Modelled on `app/links.rs` (`InputMode::Links`).
- **Renderer.** A list overlay modelled on the link list. At 80 columns the folder is cut first, then the model.
- **Alerts.** State transitions are found in the app and sent through `Effect::Notify` under the existing `should_notify` rules. The text is fixed and never includes content. A short window (about 5 s) groups worker finishes.

## Slice plan (auto-chain, stacked-to-main, ≤400 production lines each)

| # | Content | Est. prod. lines |
|---|---|---|
| S1 | Core model, snapshot accessor, aggregator, overlay, `/agents`, `Ctrl+Space A`, select, jump, notices for unbound keys | 300-380 |
| S2 | `y`/`n` approve or deny from the panel, ask summary on the selected row, full-view flag and its refusal notice | 150-250 |
| S3 | Alerts: approval wait, failure, worker finished, grouping window | 180-280 |
| Later | CLI agents in panes; branch/worktree and cost (#493) | - |

## Affected Areas

| Area | Impact |
|---|---|
| `src/core/ai/agents.rs`, `src/app/agents.rs`, the overlay in `src/ui/components/` | New |
| `src/core/ai/chat/mod.rs`, `approval.rs` | Modified: snapshot accessor, full-view flag |
| `src/core/ai/chat/folder.rs`, `src/app/chat.rs` | Modified: `/agents` |
| `src/core/prefix.rs` | Modified: `A` (unhinted) |
| `src/core/ai/chat/notify.rs`, `src/app.rs` | Modified: triggers, grouping |

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| The user approves from the panel without enough context | Med | The row shows the tool and argument summary before `y`/`n`; a full-view ask is refused with a notice |
| Too many alerts during orchestra runs | Med | Grouping window, the existing "not watched" rule, notify `off` by default |
| The aggregator couples to `ChatState` internals | Med | One read-only snapshot method, with no field access from the app |
| Layout at 80 columns | Med | Columns are cut in a fixed priority order; a test at 80 columns |
| A stale row after a pane or run closes | Low | Rows are rebuilt on open and on every redraw while the panel is open |

## Rollback Plan

Each slice is one revertible PR. No config keys and no stored data are added.

## Dependencies

- None blocking. The full-view flag is generic, so chat-guardrails S3 can set it later.

## Success Criteria

- [ ] With two chats on two tabs and a run of three workers, `/agents` lists five rows, with waiting ones first and marked.
- [ ] `Enter` on a worker in another tab switches to that tab and opens the worker's transcript.
- [ ] `y` on an ordinary ask approves it. `y` on a full-view ask shows the notice and leaves the ask pending.
- [ ] An approval that arrives in an unwatched pane gives one desktop notice. Three workers that finish within the window give one notice.

## Open questions

- Resolved (owner, 2026-12-08): the old `agents-overview` draft is removed in this docs change.
