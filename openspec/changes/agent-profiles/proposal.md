# Proposal: Agent loadouts (per-task tools, connectors and context for chat agents)

## Intent

Issue #974. A task's chat agent gets every tool family and every MCP connector the menu allows, and no task context unless the user pastes it. A review task can still write files; a docs task still sees the GitHub connector; each new agent starts blind. The user narrows this by hand every launch, or not at all.

Who: a user launching chat agents from the task board (#928). Why now: the board makes many parallel agents normal, and the coordinator (#929) needs a per-task "what this agent may use" unit.

Outcome: a task carries a **loadout**: names and caps that narrow what its lazarobox chat agent may use, chosen in the launch picker, visible on the tile, never wider than the menu.

## Owner decisions (2026-12-10, binding)

1. A per-task loadout lives in `.lzr/tasks.json`. It holds names and caps only: never file contents, never secrets.
2. It **narrows only**. Effective set = menu ceiling ∩ loadout ∩ local-only rules, computed in ONE function that `offered_families` calls, re-evaluated every turn. A connector that is missing, disabled or refused gets a notice and is never started.
3. v1 contents: tool families; MCP connector names (resolved through `active_servers`, secrets untouched); context (task note plus files inside the jail/worktree: canonicalized, regular files, size-capped, masked, inside a delimited untrusted-data block that never changes families or connectors).
4. Engine/model is out of v1 (#765, #929). The jail is never relaxed.
5. Named reusable loadouts live only in the user config (`[[ai.agent_kits]]` or similar), never in the repo. Repo-shared loadouts are a non-goal.
6. lazarobox chats only. Terminal agents show "loadout not applied to terminal agents" on the picker and tile; no CLI flags in v1.
7. Chosen in the `a` launch picker: a `p` key (or second step) cycles none / the task's saved loadout / named loadouts, with a read-only effective-set summary. The tile shows a short chip (`ro`, `rw`, `+2 mcp`, `ctx 3`, `no loadout`).
8. Never fail silently: every narrowing a user may not expect is visible in an effective-set view (tool/connector | menu | loadout | effective).
9. Name: `Loadout` in code, "loadout" in UI copy. `Profile` is taken twice (persona `Profile` in `src/core/ai/config.rs`, ollama wire `Profile` in `src/runtime/chat/ollama.rs`).
10. The context slice reuses the shared TaskResult/context struct owned by `task-deps` (#975) and lands after task-deps D3.

## Scope

### In Scope
- `Loadout` model, `.lzr/tasks.json` codec (versioned, unknown fields kept), the single effective-set function.
- Family enforcement per chat turn; per-pane MCP connector filter.
- Picker step, effective-set view, tile chip, terminal "not applied" notice.
- Context block (after task-deps D3).
- Named loadouts in user config and "save as".
- README.md and README.es.md together, CHANGELOG `[Unreleased]`, in each slice.

### Out of Scope
- Engine/model choice per task (#765, #929).
- Widening anything: no loadout grants a family, connector or path the menu or jail refuses.
- Passing loadouts to terminal agents (flags, env, files).

### Non-goals
- Repo-shared or committed loadouts.
- Secrets or file contents inside a loadout.

## Capabilities

### New Capabilities
- `agent-loadouts`: model, storage, effective-set rule, enforcement, notices, effective-set view, named loadouts, context block.

### Modified Capabilities
- `agent-launch`: the picker's loadout step; the launch record stores more than kind and time (the loadout reference), replacing "Only kind and time are stored".
- `agent-tools`: offered families are the effective set, re-evaluated each turn.
- `mcp-servers`: a chat pane starts only the connectors its effective set names.
- `task-board`: tile chip; the task record holds a loadout.
- `configuration`: `[[ai.agent_kits]]` user-config key; repo config cannot define it.

## Approach

- **Model (pure, `src/core/tasks/` or `src/core/ai/loadout.rs`).** `Loadout { families: Option<FamilySet>, connectors: Option<Vec<Name>>, context: Option<ContextRef> }`; `None` means "no narrowing". No IO.
- **One rule.** `effective(menu, loadout, local_only) -> Effective` with a per-item reason (menu, loadout, local-only). `offered_families` and the MCP start path both call it; the view renders it. Precedent: `Toolset::capped` (`src/core/ai/orchestra/mod.rs:137`).
- **Per turn.** Menu or config changes apply on the next turn; nothing is cached at launch.
- **MCP.** Filter `active_servers` output by name per pane; an unknown or refused name gives a notice and is skipped.
- **Context.** Paths resolved against the jail, canonicalized, symlink escapes and non-regular files refused with a notice, size-capped, masked, wrapped as untrusted data in task-deps' shared struct.
- **Named loadouts.** Read from user config only; the task stores the name or inline caps; a missing name refuses the launch with a notice until the user picks another loadout or none; it never silently falls back to the full menu.

## Slices (auto-chain, stacked-to-main, ≤400 production lines each)

| # | Content | Est. prod. lines |
|---|---|---|
| P1 | Model, codec, effective-set fn, agent-launch spec delta | ~250 |
| P2 | Chat family enforcement per turn, notices | ~250 |
| P4 | Picker step, effective-set view, tile chip, terminal notice | ~350 |
| P3 | Per-pane MCP connector filter | ~300 |
| P5 | Context block (after task-deps D3) | ~300 |
| P6 | Named loadouts in user config, save-as | ~250 |

P1 + P2 + P4 are the first usable release.

## Affected Areas

| Area | Impact |
|---|---|
| `src/core/ai/` (new loadout module) | New: model, effective-set rule |
| `src/core/tasks/`, `src/runtime/memory_local.rs` | Modified: loadout in `.lzr/tasks.json` |
| `src/app/github.rs` (`offered_families`) | Modified: calls the effective-set fn |
| `src/runtime/mcp/active.rs`, `src/runtime/chat/external.rs` | Modified: per-pane connector filter |
| `src/app/tasks/launch.rs`, task board UI in `src/ui/components/` | Modified: picker step, view, chip, notice |
| `src/core/ai/config.rs` | Modified: `[[ai.agent_kits]]` |

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| A loadout widens access | Low | One intersection fn; property tests: effective ⊆ menu, ⊆ local-only |
| Silent narrowing confuses users | Med | Chip, effective-set view, notice per refused item |
| Context injection steers the agent | Med | Untrusted-data block, masked, cannot change families/connectors |
| Path escape from the jail | Low | Canonicalize, jail check, regular files only, size cap |
| task-deps struct not ready | Med | P5 waits for D3; P1-P4, P6 do not need it |
| Users expect terminal agents narrowed | Med | Visible "not applied" on picker and tile |
| Name confusion with `Profile` | Low | `Loadout` everywhere |

## Rollback Plan

Each slice is one revertible PR. Reverting leaves a `loadout` field in `.lzr/tasks.json`; P1 must confirm (with a test) that the task codec of the reverted build reads it as an unknown field and does not refuse the file. With no loadout, behavior equals today's menu. Removing `[[ai.agent_kits]]` from config is harmless.

## Dependencies

- task-board (#928) launch picker and tiles.
- task-deps (#975) D3 shared context struct, for P5 only.

## Success Criteria

- [ ] A task with a read-only loadout launches a chat that cannot use write families; the tile shows `ro`.
- [ ] Effective set is never wider than the menu or local-only rules (tested).
- [ ] A missing or refused connector gives a notice and never starts.
- [ ] The effective-set view lists each item with menu, loadout and effective columns.
- [ ] A terminal agent launch shows "loadout not applied to terminal agents".
- [ ] No secret or file content is ever written to `.lzr/tasks.json`.

## Proposal question round

Not run: owner answers recorded 2026-12-10 (engram `sdd/task-deps-agent-profiles/owner-answers`) cover the product questions. Decided (orchestrator, 2026-12-10): a task whose named loadout is missing from the user config refuses the launch with a notice that names the loadout and how to fix it; no silent fallback to the full menu (fail closed, visible). Still open: the model module location is a design-phase choice.
