# Archive Report: local-multistep

**Date**: 2026-12-03
**Artifact store**: hybrid (openspec files + engram `sdd/local-multistep/archive-report`)
**Checkout**: main checkout, branch `docs/archive-local-multistep`, base main at 6bea7c2e (PR #909 merged)
**Status**: Specs merged into `openspec/specs/`. Verify verdict PASS WITH WARNINGS (0 CRITICAL, 3 WARNING, 4 SUGGESTION), no gate override. The change folder is NOT moved by this phase: the orchestrator runs `git mv openspec/changes/local-multistep openspec/changes/archive/2026-12-03-local-multistep`. Nothing committed or pushed.

## Change Summary

Measure first, then tune: a developer-only eval capability (`local-model-eval`) that scores whether a local Ollama model finishes multi-step coding tasks, plus the chat-engines changes of the slices that shipped: HTTP 400 disambiguation (S2), per-model profiles and `think` with an empty profile table (S3), end-of-turn step check (S4), and the #442 follow-ups (S5.1a-d: courtesy closings, emoji tail, length continuation, loop tests). Acceptance on the owner's machine: the baseline table is recorded; no combination of the accepted set reaches 4 of 5 (see Risks).

## Gate Checks

- Verify report: PASS WITH WARNINGS, 0 CRITICAL (`openspec/changes/local-multistep/verify-report.md`, engram #3995). Gate passes.
- Tasks: 56 of 56 checked in `openspec/changes/local-multistep/tasks.md`. A full read of the file shows no `- [ ]` line, so no stale-checkbox reconciliation was needed.
- W1 (stale "Rerun needed" note in S5.1a) is already fixed in tasks.md: the note now reads "Rerun done". Verified by reading the file.
- Engram tasks observation #3974 is STALE (it lists 7.1, 7.2, S2-S5+ as open). The file is the source of truth and shows all tasks closed; #3974 was not rewritten.

## Observation IDs (traceability)

| Artifact | Topic key | Engram ID |
|----------|-----------|-----------|
| Proposal | `sdd/local-multistep/proposal` | #3968 |
| Spec (delta set) | `sdd/local-multistep/spec` | #3970 (files used as canonical) |
| Design | `sdd/local-multistep/design` | #3971 (file used as canonical) |
| Tasks | `sdd/local-multistep/tasks` | #3974 (STALE, see Gate Checks; file used as canonical) |
| Verify report | `sdd/local-multistep/verify-report` | #3995 |
| Archive report | `sdd/local-multistep/archive-report` | written by this phase (see Persistence) |

Engram observations #3968-#3995 are recorded in the project `lazarobox-shell`. No apply-progress observation was found; tasks.md notes serve as the apply record (as verify-report states).

## Specs Synced

| Capability | Action | Detail |
|------------|--------|--------|
| `local-model-eval` | Created (new full spec) | 9 requirements, copied from the delta, which is a full spec. Title drops "(new capability)" and `## ADDED Requirements` becomes `## Requirements`, matching other main specs. |
| `chat-engines` | 5 MODIFIED, 5 ADDED | MODIFIED (replaced in place at sentence/scenario level, not by block copy): `Ollama native tools` (400 silent-degrade limited to a tools refusal; scenario `Model without tools` reworded; scenario `Other 400 is not a tools refusal [S2]` added), `Loopback-only streaming client` (`think` allowed from a profile; scenario `think only from a profile [S3]` added), `Ollama round limit with coding tools` (profile may replace 8/24; scenario `Profile limit applies only to its family [S3]` added), `Reasoning events` (Ollama bullet and request-option sentence; scenario `Turn with think off shows no reasoning [S3]` added), `A next step announced in prose gets one reminder` (shared reminder with the step check; scenario `One reminder shared with the step check [S4]` added). ADDED (appended at end of file): `HTTP 400 disambiguation [S2]` (5 scenarios), `Per-model profiles [S3]` (5 scenarios), `Reasoning control per model [S3]` (4 scenarios), `End-of-turn step check [S4]` (7 scenarios), `An answer cut by length gets one continuation [S5]` (5 scenarios). |

All other requirements of `chat-engines` are untouched; no requirement was removed. REMOVED: none in the delta.

## Merge Notes

- Delta preambles, tag legends, "Added scenarios" lines and `(Previously: ...)` / `(Added by Sn.)` markers were dropped, as in the local-only-mode archive. Scenario tags such as `[S2]` were kept.
- Requirement headings of MODIFIED blocks keep the main-spec name without the slice tag (for example `### Requirement: Loopback-only streaming client`), so name matching stays exact. The delta headings carried `[S3]`/`[S4]`; those tags were not added to the merged main headings. This is a judgment call (see Ambiguities).
- Each MODIFIED requirement's base text was checked against the current main spec before editing: the `Previously` sentences matched, so no drift was found in the base of these five requirements.
- The delta's "Loopback" scenario `Body content` and the "Reasoning events" scenario `Request unchanged by reasoning` are unchanged; the delta says they hold for no-profile models, which is what the text already says.

## Verification After Merge

- [x] Main specs updated: `chat-engines` edited, `local-model-eval` created.
- [ ] Change folder moved to `openspec/changes/archive/2026-12-03-local-multistep/`: PENDING the orchestrator's `git mv` (this executor has no shell or move tool, and does not copy-then-delete).
- [ ] Archive contains proposal, specs, design, tasks, verify-report, archive-report: true once the folder is moved (all present in the active folder now, `archive-report.md` included).
- [x] Archived `tasks.md` has no unchecked implementation tasks (56/56).
- [ ] Active changes directory no longer has this change: pending the move.
- [x] Verify W1 fixed before archive.

## Accepted Follow-ups (verify WARNINGS and SUGGESTIONS, not blocking)

1. W2: no dedicated test for the scenario "Turn with `think` off shows no reasoning". Add when the first profile row ships (S-4).
2. W3: no dedicated test for "Profile is not configurable". Add when the first profile row ships (S-4).
3. S-1: no model of the accepted set reaches 4 of 5 on any task before or after any slice. The goal "a local model that finishes the job" is not met yet; keep the proposal goal open for a next change.
4. S-2: `accept` has no rule for a repeat that overturns a Refused (S5.1b). Consider adding one.
5. S-3: the length continuation also triggers in the no-tools retry inside the loop. Document in the follow-up.
6. S3.3 closed with no profile row (`PROFILES = &[]`); S2.3 closed with a live capture (`tests/fixtures/ollama/400-no-tools.txt`).

## Risks and Notes

- The archive move is not performed by this phase. Until the orchestrator runs the `git mv`, the change still sits in `openspec/changes/local-multistep/` alongside the new specs; the specs are already merged, so the main source of truth is correct either way.
- Tasks observation #3974 in engram is stale (see Gate Checks). Anyone recovering from engram alone will see open tasks; the file is canonical.
- The 8 live-test `#[ignore]` tests were not re-run in this phase; the recorded baseline `openspec/changes/local-multistep/scores/s1-baseline.txt` is the reference.
- Owner waivers recorded in tasks.md and the verify report: S5.1b shipped by owner decision on 2026-11-30 (noise); S3.3 closed with no row and 7.2 skipped by owner decision on 2026-12-03.

## Ambiguities

- MODIFIED heading tags: kept main names without `[S3]`/`[S4]` (see Merge Notes). Adding the tags is cosmetic if the orchestrator prefers the delta headings.
- `local-model-eval` title: "(new capability)" removed; if the owner prefers the marker kept, it is a one-line edit.

## Relevant Files

- `openspec/specs/local-model-eval/spec.md` (created)
- `openspec/specs/chat-engines/spec.md` (edited: 5 MODIFIED, 5 ADDED)
- `openspec/changes/local-multistep/archive-report.md` (this report, moves with the folder)
- `openspec/changes/local-multistep/` (active folder, to be moved by the orchestrator to `openspec/changes/archive/2026-12-03-local-multistep/`)
