# Archive Report: project-engine-policy

- Change: `project-engine-policy` (goal #658, slices P1 to P6)
- Slices merged to main: P1 (1.60.0), P2 PR #1042, P3 PR #1044, P4 PR #1046, P5 PR #1050, P6 PR #1068 (final)
- Archive target: `openspec/changes/archive/2026-12-13-project-engine-policy/` (move pending, see Move list)
- Artifact store: hybrid (openspec files plus engram)
- Verdict carried from verify: PASS WITH WARNINGS, 0 CRITICAL in every slice

## Task completion gate

`openspec/changes/project-engine-policy/tasks.md` has 31 tasks (P1 10, P2 4, P3 7, P4 4, P5 3, P6 3). All 31 are `[x]`. No stale-checkbox reconciliation was needed. Gate passed.

## Engram observation IDs (traceability)

| Artifact | Engram topic key | Observation ID |
|---|---|---|
| apply-progress (P1 to P6, cumulative) | `sdd/project-engine-policy/apply-progress` | #4485 |
| apply-progress P4 | `sdd/project-engine-policy/apply-progress-p4` | #4520 |
| apply-progress P6 | `sdd/project-engine-policy/apply-progress-p6` | #4537 |
| verify-report P6 | `sdd/project-engine-policy/verify-report-p6` | #4538 |
| proposal, spec, design, tasks | none found in engram | openspec files used |

The verify reports for P2 to P5 are in `verify-report.md` (openspec). The P6 verify is only in engram (#4538).

## Specs merged into main

| Capability | Action | Detail |
|---|---|---|
| `chat-engines` | MODIFIED (1) | `Engine resolution for chat`: whole requirement replaced by the delta. Scenarios 8 to 9 (+`Refused by a project rule`). Requirement count unchanged. |
| `chat-pane` | ADDED (1) | `Local badge` appended (4 scenarios). |
| `configuration` | ADDED (1) | `Project entries` appended after `Agent kits key (P6)` (7 scenarios). |
| `statusline` | MODIFIED (1) | `Local-only segment`: project prefix sentence added, scenario `Project prefix` added (3 to 4). Two sentences kept from main, see Risks. |
| `project-engine-policy` | NEW | Created from the ADDED-only delta. 12 requirements, 30 scenarios. |

No REMOVED or RENAMED requirements. Every MODIFIED name was found in main before merging. Untouched main specs are byte-identical to HEAD.

## Residual items accepted at P6 verify

The owner accepted these residuals. Wording as given for this archive:

- W4: when a chat becomes busy while the menu save is being written, the saved rule applies at the next start, with a visible notice.
- S5: that hold also covers the other roots in the same save.
- S6: comments above a removed entry may move.

Source: W4, S5 and S6 come from the second P6 verify, run on commit 9c0fcb84 after the W1-W3 fixes. That pass was reported to the orchestrator and not saved to engram; the first P6 verify (engram #4538) holds W1 to W3 and S1 to S4, all fixed in 9c0fcb84.

## Open items from earlier verify reports (not closed by this change)

- P3 W4: README names no version for the builds that enforce or ignore the repository file. Blocks release notes, not the merge.
- P3 S3: open the policy file with `O_NOFOLLOW` on the final component.
- P3 S4: status text keeps the P1 prefix; only the refusal names the file.
- P3 S5: a nested repository stops the search at its own `.git`. Consider a README note.

## Risks and notes

- The `statusline` delta was stale against main. Its `Local-only segment` copy said the engine text is "shortened" and did not carry main's "dropped whole (never shortened)" and "alone it reads `local only`". A verbatim MODIFIED merge would have reverted shipped wording, so main's two sentences were kept and only the project prefix was added. The project form of the narrow rule (alone) is not specified; it is left as main has it. Owner to confirm.
- `openspec/specs/configuration/spec.md` keeps its pre-existing stray `## ADDED Requirements` heading under Purpose (noted in the config-menu archive). Untouched here.
- The P6 verify is in engram only, not in the openspec folder. The archive report points to it by ID.

## Move list (run by the owner)

Single command, from the repository root in the worktree:

```
git mv openspec/changes/project-engine-policy openspec/changes/archive/2026-12-13-project-engine-policy
```

Files moved with it (all of the change folder):

- `openspec/changes/project-engine-policy/apply-progress.md`
- `openspec/changes/project-engine-policy/archive-report.md` (this file)
- `openspec/changes/project-engine-policy/design.md`
- `openspec/changes/project-engine-policy/proposal.md`
- `openspec/changes/project-engine-policy/tasks.md`
- `openspec/changes/project-engine-policy/verify-report.md`
- `openspec/changes/project-engine-policy/specs/chat-engines/spec.md`
- `openspec/changes/project-engine-policy/specs/chat-pane/spec.md`
- `openspec/changes/project-engine-policy/specs/configuration/spec.md`
- `openspec/changes/project-engine-policy/specs/project-engine-policy/spec.md`
- `openspec/changes/project-engine-policy/specs/statusline/spec.md`
