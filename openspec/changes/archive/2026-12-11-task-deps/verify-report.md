# Verification Report: task-deps (#975)

Mode: Strict TDD, hybrid store. Slices D1-D5 merged (PRs #994 #998 #999 #1004 #1005 #1007 #1008 #1010 #1011). Verified on main.

## Completeness
Tasks: 35/35 marked [x] in tasks.md (D1 1.1-1.6, D2 2.1-2.12, D3 3.1-3.7, D4 4.1-4.5, D5 5.1-5.5). No incomplete task.

## Execution evidence
- `cargo test` (main checkout, once): exit 0, 16 test binaries, 14695 passed, 0 failed, 8 ignored. No flaky test (#1014) failed, so no rerun was needed.
- Coverage: not available (no cargo-llvm-cov/tarpaulin). Skipped, not a failure.
- clippy/fmt: not rerun here (read-only run, another verifier shares the build dir); apply-progress reports clean for every slice.

## TDD compliance
| Check | Result | Details |
|---|---|---|
| TDD evidence reported | WARNING | apply-progress holds narrative RED/GREEN/mutant evidence per batch, not the formal "TDD Cycle Evidence" table |
| Tests exist for tasks | OK | 30 of 35 task-named tests found by exact name; the other 5 exist under renamed tests (see Suggestions) |
| GREEN confirmed | OK | whole suite passes |
| Triangulation | OK | many multi-case tests, mutants recorded (D4, D5) |
| Safety net | OK | baseline counts recorded (e.g. D5 519 task tests) |

Assertion quality: spot checks of core/tasks/{deps,result,stack}.rs and app_tests/{tasks,task_handoff,task_stack}.rs found concrete value assertions (exact notice strings, exact rendered rows, byte-identical stores); no tautologies or ghost loops seen. Not an exhaustive audit of ~14k tests.

Layers: unit (core/tasks/*), app tests (src/app/app_tests/{tasks,task_handoff,task_stack}.rs), insta/TestBackend (ui/components/task_board.rs), integration with tempdir repos (runtime/task_git.rs), manual live checks recorded for D2, D2b, D3, D4, D5.

## Spec compliance (by requirement)
| Spec / requirement | Evidence | Status |
|---|---|---|
| task-dependencies: Edges form a DAG | core/tasks/deps.rs would_cycle_* ; app picker refusal notices; strings present in src | COMPLIANT |
| Cyclic file never crashes | hand_edited_cycle_is_wait_cycle_no_panic; task_board.rs insta `blocked · cycle` (lines 1651-1652); open-board notice | COMPLIANT |
| Blocked is derived | wait_of tests, doing_task_not_blocked, no stored flag (store tests) | COMPLIANT |
| Unblocking tells, starts nothing | unblock_notice_* tests, nothing_starts_after_an_unblock | COMPLIANT |
| Picker `b` | picker_* tests (toggle, enter once, esc/ctrl-c, held keys, cap 32, dangling edge) | COMPLIANT |
| Delete/close keeps dependents blocked | delete_* tests, waiting_deleted/closed insta | COMPLIANT (wording deviation W2) |
| task-board: model, column, create/delete | store roundtrip, waiting_80, waiting_* insta, delete count tests | COMPLIANT |
| agent-launch: blocked launch needs confirmation | early_* tests in launch.rs/app tests | COMPLIANT |
| agent-launch: terminal prefill only | h_terminal_prefills_and_notices_each_time, h_held_never_sends | COMPLIANT |
| agent-launch: terminal agents get no task text at spawn | no dedicated test (apply-progress says not added; unblock write covered by nothing_starts_after_an_unblock) | PARTIAL (W3) |
| task-results: TaskResult struct, caps, sanitizing | result.rs unit tests (caps, totals, redaction, unknown keys 64 KiB) | COMPLIANT |
| task-results: read-only facts off UI thread | task_git.rs facts_* with temp repo, facts_* app tests, 60 s deadline | COMPLIANT |
| task-results: note, never logged/notices | e_edits_note_cap_500, no_notice_holds_result_text, h_notice_has_ids_only | COMPLIANT; engram/log scenarios have no named dedicated test (W3) |
| task-results: handoff only on key, via masking | h_* tests incl. masked via real guard::egress, queue full, streaming | COMPLIANT |
| task-worktrees: stacked creation, base_ok, merge base, cleanup dependents | task_stack.rs, add_from_*, base_ok_accepts_stacked, parse_gh_other_base_not_merged, dependents_refuse_cleanup | COMPLIANT |
| project-memory-store: fields, older build keeps keys, wrong shape = bad record | blocked_by_*, older_build_keeps_key_in_extra, skipped_record_kept_in_file | COMPLIANT |

## Design coherence
Deviations are owner-decided and documented (tasks.md D5 note, apply-progress): `f` as a second creating key instead of a toggle (spec text updated), `Reason::Dependents(Vec<TaskId>)`, `Found::Elsewhere(base)`, one `h` handoff of all done blockers with no chooser, no git refresh before handoff, D2/D3 splits (D2b, D3a, D3a1, D3c). No deviation breaks a spec.

## Issues
CRITICAL: none.

WARNING
- W1: apply-progress has no formal "TDD Cycle Evidence" table (strict-tdd-verify expects one); evidence exists as narrative RED/GREEN/mutant notes per batch, and tests pass today.
- W2: delete confirmation text is `N tasks wait on it and stay blocked` (src/app/tasks.rs:404-405); spec requires `N tasks wait on this task`. Behavior (count, dependents stay blocked) is right; only the wording differs. Either fix the code string or update the spec.
- W3: scenarios without a dedicated test found by name: "Spawn carries nothing" (agent-launch, explicitly not added per apply-progress), "Not in engram", "No polling", "Not in logs". Behavior is plausibly guarded (no engram/log calls in the code path), but not proven by a named test.

SUGGESTION
- S1: five task-named tests were renamed in the code (b_refused_..., deps_line_cursor_in_view_24_40_80, board_1x1_no_panic, facts_while_save_running_notice, h_refuses_worker_ended_no_blocker_no_result map to picker_line_keeps_the_cursor_in_view_at_24_40_80, board_tiny_1x1_no_panic, facts_during_a_save_wait_and_two_quick_dones_both_end_with_a_result, h_refuses_an_ended_agent_and_a_worker / h_refuses_and_says_why_...). Update tasks.md names or leave as is.
- S2: spec "Chat busy" scenario says no ChatSend while the requirement text says the chat queues; code queues. Align the scenario wording at archive.
- S3: follow-ups S10-S12 of the D2 review are parked "after D5"; track them as issues before archive.

## Verdict
PASS WITH WARNINGS. Ready for sdd-archive.
