# Archive report: agent-overview (#493)

**Change**: agent-overview (issue #493, layer 1)
**Project**: lazarobox-shell
**Artifact store**: hybrid (Engram + openspec)
**Archived on**: 2026-12-08
**Archive target**: `openspec/changes/archive/2026-12-08-agent-overview/` (the folder move is run by the owner with `git mv`; not done by this phase)
**Status**: archived with no warnings that block closure; three delta-merge notes below need owner awareness

## Slices merged to main

| Slice | PR | Content |
|-------|----|---------|
| S1a | - | core model, snapshot, clock |
| S1b | #945 | wiring, app, popup, `/agents`, `Ctrl+Space A` |
| S2 | #946 | y/n approve and deny from the panel, full-view refusal |
| S3 | #947 | alerts, grouping, bell mode |

## Observation IDs (traceability)

| Artifact | Engram topic key | Observation ID |
|----------|------------------|----------------|
| Proposal | `sdd/agent-overview/proposal` | 4368 |
| Spec (delta) | `sdd/agent-overview/spec` | 4370 |
| Design | `sdd/agent-overview/design` | 4371 |
| Tasks | `sdd/agent-overview/tasks` | 4373 |
| Apply progress | `sdd/agent-overview/apply-progress` | 4375 |
| Verify report | `sdd/agent-overview/verify-report` | 4410 |
| Archive report | `sdd/agent-overview/archive-report` | (assigned on save) |

## Gates

- **Task completion**: `tasks.md` has 33 of 33 tasks checked (1.1-1.10, 2.1-2.9, 3.1-3.6, 4.1-4.8). No stale checkboxes, so no reconciliation was needed.
- **Verification**: verdict PASS WITH WARNINGS, 0 CRITICAL. `cargo test` exit 0 (13472 passed), clippy and fmt clean. The owner resolution in the verify report (Resolution section) was applied on the S3 branch, and its effects are reflected in the delta specs read for this archive.

## Specs synced (source of truth)

| Domain | Action | Details |
|--------|--------|---------|
| `agent-overview` | Created | `openspec/specs/agent-overview/spec.md`. New capability, so the delta was copied as a full spec. Its `## ADDED Requirements` heading became `## Requirements`. 9 requirements. |
| `chat-notify` | Updated | 3 requirements added: Agent alerts reuse the notify decision (S3), Worker finish alerts are grouped (S3), Alerts and the agent overview agree (S3). 0 modified, 0 removed. |
| `chat-pane` | Updated | 3 requirements added: The `/agents` command, Agent rows come from one read-only snapshot, Approvals need the full view by their kind (S2). 0 modified, 0 removed. |
| `modal-input` | Updated | 1 requirement modified in place: Prefix tree with described key groups. Added the `A` row to the binding table, the `A` paragraph, and 5 scenarios (names prefixed "Capital A" where a name collides with the Approval mode binding requirement). 2 requirements added: AGENTS mode, Mouse events and the overview. 0 removed. |

All other requirements in the four main specs are preserved. No other main spec was touched.

## Deltas not applied cleanly (owner attention)

1. **chat-notify, BEL wording**: the delta contains no MODIFIED block. It says the base text is "left to archive", and the verify report (S1) asked to amend "never a BEL" to "no BEL except bell mode". The base spec has no such sentence, and the bell-mode permission is already written in the ADDED alerts requirement ("No terminal BEL is written for an alert, except in `[ai] notify = "bell"` mode"). The base requirements ("The bell decision is pure", "A finished live turn asks for one bell", "The bell is written after the frame", "Focus reporting") were left untouched because they still describe the turn-end bell correctly. No text was invented.
2. **chat-pane, Composer requirement**: the delta extends the "only `/cd` is a command" rule in prose only, with no MODIFIED block. The main Composer requirement still reads "`/cd` is the only composer command, and any other text starting with `/` is a normal message", and its scenario "Other slash text is sent" is unchanged. After archive, the main spec contradicts the new `/agents` requirement. Left unchanged, pending an owner decision on a MODIFIED block for Composer.
3. **modal-input, Prefix tree**: the delta's MODIFIED block is partial (it carries only the `A` row, a paragraph and scenarios, and a "(Previously ...)" note). Replacing the whole requirement with it would have deleted the binding table. It was merged in place instead, so the table, the group rules and the pinned root hint are intact. The "(Previously ...)" note was not carried over.

## Residual items carried from verify (non-blocking)

- W6: the manual desktop check of alerts (chat-notify "Notice on a real desktop", task 4.8 live check) was not run. The live check is partial; alerts are covered by app tests.
- W1: apply-progress has no TDD Cycle Evidence table (process note only).
- Design drift: `design.md` (archived as-is) still lists the alert mode row "bell and off send nothing", which the owner's bell-mode decision superseded. The delta spec is authoritative.

## Archive contents (for the folder move)

- proposal.md, design.md, tasks.md, verify-report.md, archive-report.md
- specs/agent-overview/spec.md, specs/chat-notify/spec.md, specs/chat-pane/spec.md, specs/modal-input/spec.md (deltas, kept as the audit trail)

## Next step

Owner runs `git mv openspec/changes/agent-overview openspec/changes/archive/2026-12-08-agent-overview`, then commits the spec merge and the archive. Next recommended: none for this change. Layer 2 of #493 (CLI agents in panes, branch/worktree and cost columns) is a later goal.
