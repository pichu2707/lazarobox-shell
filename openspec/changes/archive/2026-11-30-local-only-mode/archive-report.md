# Archive Report: local-only-mode

**Date**: 2026-11-30
**Artifact store**: hybrid (openspec files + engram `sdd/local-only-mode/archive-report`)
**Checkout**: main at c0a62f2f (v1.45.0)
**Status**: Specs merged into `openspec/specs/`. Verify verdict PASS (0 CRITICAL, 0 WARNING, 3 SUGGESTION). No gate override. The change folder is NOT moved by this phase: the orchestrator runs `git mv openspec/changes/local-only-mode openspec/changes/archive/2026-11-30-local-only-mode`.

## Change Summary

One user setting, `[ai] local_only`, that keeps the AI work of lazarobox on the machine. While it is on, cloud engines (claude, codex, gemini, opencode, and Ollama cloud models) are refused for every task, auto and model-initiated network calls are off, work in flight on refused engines is stopped, and MCP servers start only when declared `local = true`. The mode is shown in the statusline and set from the config menu (`Local only` row). Slices S1 to S6 are all merged on main and released through v1.45.0.

## Gate Checks

- Verify report: PASS, 0 CRITICAL, 0 WARNING, 3 SUGGESTION (`openspec/changes/local-only-mode/verify-report.md`, engram #4181).
- Tasks: 36 of 36 checked in `openspec/changes/local-only-mode/tasks.md` (S1 1.1-1.9, S2 2.1-2.5, S3 3.1-3.6, S4 4.1-4.4, S5 5.1-5.6, S6 6.1-6.6). No unchecked task, so no stale-checkbox reconciliation was needed.
- Slice status: S1 (#881, v1.42.0), S2 (#882), S3 (#883, v1.43.0), S4 to S6 merged on main and in v1.45.0. The `apply-progress` observation said S4 to S6 were unpushed; it was refreshed in this run.

## Observation IDs (traceability)

| Artifact | Topic key | Engram ID |
|----------|-----------|-----------|
| Verify report | `sdd/local-only-mode/verify-report` | #4181 |
| Apply progress (refreshed: all slices merged on main) | `sdd/local-only-mode/apply-progress` | #4170 |
| Proposal | `sdd/local-only-mode/proposal` | not found in engram; file `openspec/changes/local-only-mode/proposal.md` used |
| Spec (delta set) | `sdd/local-only-mode/spec` | not found in engram; delta files under `openspec/changes/local-only-mode/specs/` used |
| Design | `sdd/local-only-mode/design` | not found in engram; file `openspec/changes/local-only-mode/design.md` used |
| Tasks | `sdd/local-only-mode/tasks` | not found in engram; file `openspec/changes/local-only-mode/tasks.md` used (36/36 checked) |

## Specs Synced

| Capability | Action | Detail |
|------------|--------|--------|
| `local-only-mode` | Created (new full spec) | 9 requirements, 27 scenarios; copied from the delta, which is a full spec |
| `chat-engines` | 1 MODIFIED | `Engine resolution for chat`: result list gains `refused by local only`; 2 scenarios added (`Refused by local only`, `Local only leaves local engines alone`) |
| `config-menu` | 2 ADDED, 3 MODIFIED | ADDED `Local only row [S2]`, `Updates and GitHub rows under local only [S5]`. MODIFIED `Sections and items are data`, `Navigation`, `Models tab`, merged at sentence level (see Merge notes); 1 scenario added to Models tab (`Marks under local only`) |
| `configuration` | 2 ADDED | `The local-only key`, `The local key of an MCP server [S6]` (6 scenarios) |
| `statusline` | 1 ADDED | `Local-only segment` (3 scenarios) |

Counts are from the delta files and the new text. Delta preambles, tag legends and `(Previously: ...)` lines were dropped, as in earlier archives.

## Merge Notes

- The `config-menu` MODIFIED blocks in the delta were copies of the main spec at base e480992e. Main has since gained `simple`, the `ODD + RDD roles` section and the `judge-a` and `judge-b` rows. Replacing those blocks verbatim would have removed that content. The delta was therefore applied as sentence-level edits on the current text, adding only the `Local only` content (row, marks, key-path entry, navigation order, wrap counts, and the marks scenario).
- The same stale copies carried `Approval` as `ask, auto, run`. Main correctly says `ask, run` (the `auto` value was removed, see configuration, Approval mode key). That stale text was not copied.
- The `chat-engines` MODIFIED block matched main's base text, so the sentence and scenarios were replaced in place.
- `openspec/specs/local-only-mode/spec.md` was created from the delta. No existing main spec had that name.

## Verification After Merge

- [x] Main specs updated: `chat-engines`, `config-menu`, `configuration`, `statusline` edited; `local-only-mode` created.
- [ ] Change folder moved to `openspec/changes/archive/2026-11-30-local-only-mode/`: pending the orchestrator's `git mv`.
- [ ] Archive contains proposal, specs, design, tasks, verify-report, archive-report: true once the folder is moved (all are present in the active folder now).
- [x] Archived `tasks.md` has no unchecked implementation tasks (36/36).
- [ ] Active changes directory no longer has this change: pending the move.

## Accepted Follow-ups (verify SUGGESTIONS, not blocking)

1. No dedicated test for "Reopen an old conversation" (stored rows untouched, history goes to the local chat engine only).
2. No positive test that Hugging Face search and the Feedback send still reach their fakes with the mode on.
3. Apply progress was stale (S4 to S6 unpushed). Refreshed in this run; resolved.

## Risks and Notes

- Hybrid persistence gap: engram has no `proposal`, `spec`, `design` or `tasks` observation for this change. File copies were used as canonical. Re-persist them if the engram trail is needed.
- Pre-existing drift, not introduced here: `config-menu`, `Sections and items are data`, lists the Models rows without `simple`, `judge-a` and `judge-b`, although the Models tab requirement and its scenarios include them. Left as is, since it is outside this delta. Worth a follow-up.
- The `Marks under local only` scenario does not state the fallback of the `judge-a` and `judge-b` rows, because the delta does not specify it.
- `Tiny terminals` still states `MENU_BODY` 13 and the 24x16 minimum. The Models tab now has 14 body rows including `Local only`. The code constant was not checked in this phase.
- `openspec/changes/local-only-mode/verify-report.md` is untracked (`??` in git status). It must be included in the `git mv` and committed with the archive so it is not left behind.

## Relevant Files

- `openspec/specs/local-only-mode/spec.md` (created)
- `openspec/specs/chat-engines/spec.md` (edited)
- `openspec/specs/config-menu/spec.md` (edited)
- `openspec/specs/configuration/spec.md` (edited)
- `openspec/specs/statusline/spec.md` (edited)
- `openspec/changes/local-only-mode/` (active folder, to be moved by the orchestrator)
- `openspec/changes/archive/2026-11-30-local-only-mode/` (target, not yet created)
