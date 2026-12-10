# Verify report: task-board (#928)

Mode: hybrid, Strict TDD. Main at 4c20cfb1 (S1a-S7b merged).

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 2 WARNING, 3 SUGGESTION)

## Completeness
- tasks.md: 50 of 50 items `[x]`, 0 unchecked.
- Slices S1a, S1b, S1c, S2a/b, S3a, S3b, S3c/d, S4/S4b, S5, S6, S7a/S7b all merged.

## Gate (main checkout)
| Command | Result |
|---|---|
| `cargo fmt --check` | exit 0 |
| `cargo clippy --all-targets -- -D warnings` | exit 0 |
| `cargo test` | 14038 passed, 0 failed, 3 ignored (lib); all other test binaries ok |
| `cargo test tasks` | 50 passed (task-related filter); task_git, core/tasks and app_tests/tasks suites green |

## Strict TDD evidence
apply-progress (obs #4398) records RED then GREEN per slice with real failure counts
(S6: 6/10 core, 4/7 task_git, 11/11 app RED; S7: 16/18 core, 13/13 task_git, 17/17 app RED;
review-fix RED tests listed; live check found a bug that got its own RED test
`moving_a_done_task_to_done_again_offers_nothing`). Tests exist for every area in tasks.md.

## Spec compliance
Specs: task-board, task-worktrees (plus agent-launch, agent-overview, chat-pane, modal-input,
project-memory-store specs of the layer). Every scenario is tagged [auto] and is covered by a
passing runtime test in `src/core/tasks/*`, `src/runtime/task_git.rs`,
`src/app/app_tests/tasks.rs`, `src/ui/components/task_board.rs` (insta snapshots).
No scenario found FAILING. Scenarios without a clearly named test are listed as warnings.

## Owner rules
| Rule | Result |
|---|---|
| Never fail silently | OK: every refusal has a notice (NOT_DONE `src/app/tasks/cleanup.rs:12`, BUSY on R, unbound key, readonly, conflict, look/removal answers, `_` arm). Test `a_cleanup_answer_is_never_dropped_silently`. |
| Held keys never decide | OK: held-key tests for picker Enter, y confirmations, cleanup (`armed`/JUST_OPENED, `y` needs unmodified non-held). |
| Cleanup never forces or deletes unsafe worktrees | OK: `src/runtime/task_git.rs:678` `worktree remove <path>` without force; `:701` `branch -d` only; test at `:1478` asserts no `-D`, test at `:1511` bans --force/-f/-ff/-D/rm/clean/reset; verdict refuses main, own, locked, base, dirty, untracked, unread, unmerged, running, live, bad base. |
| gh read-only | OK: `src/core/tasks/merge.rs:147` only `pr list --head <b> --state all --json ...`; test `merge.rs:344` bans create/merge/close/edit/comment/review. |
| No git push/fetch/checkout on the main checkout | OK in production code (checkout/merge hits are test setup only). |

## README parity
`### Task board: /tasks (alpha)` (README.md:1506) and `### Panel de tareas: /tasks (alfa)`
(README.es.md:1506): same position (after Conversation history, before AI usage), same single
section, same content in the same order (keys, `R`, `c`, cleanup, `git worktree remove`/`branch -d`,
`pr list`, `/proc`, `baseRefName` all present in both). No parity defect found.

## Design coherence
Design deviations are documented in apply-progress and are non-breaking: input prompt in the
footer (not inside the tile); `refuse_missing` became `Gone`; added `Reason::Pattern`/`BadBase`;
gh fields include `headRefOid`/`baseRefName`; footer KEYS unchanged (keys listed in KEYS_LINE
notice and README); no snapshot for the cleanup confirmation (asserted as text).

## Issues
### CRITICAL
None.

### WARNING
1. Spec "Sizes on the board / No background polling" (task-worktrees spec.md:105) and
   "Off-thread" have no test whose name states it; coverage is indirect only. Confirm or add
   an explicit test (src/app/app_tests/tasks.rs).
2. tasks.md test names (planning names such as `refuse_main_checkout`, `gh_merged_moves_done`)
   do not exist as function names; implementation uses descriptive sentence names. tasks.md and
   code no longer map one-to-one, which makes name-based traceability fail. Deviations
   `missing_is_gone` and `Reason::Pattern` are noted only in apply-progress, not in tasks.md.

### SUGGESTION
1. No test for the `GH_REPO`/`GH_HOST` env removal in `gh_prs` (noted in apply-progress S6).
2. Cleanup confirmation has no insta snapshot (spec says "[auto, TestBackend + insta]" for
   "Offer after merge", task-worktrees spec.md:176); asserted as text only.
3. Cleanup/merge spec slice labels (S5/S6) differ from the design slices (S6/S7); tasks.md notes it,
   consider aligning at archive.

## Next recommended
sdd-archive (no CRITICAL issues).
