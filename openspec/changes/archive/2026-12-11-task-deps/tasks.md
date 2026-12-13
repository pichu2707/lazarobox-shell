# Tasks: Task dependencies and result handoff (#975)

## Review Workload Forecast

| Slice | Est. production lines | Depends on |
|-------|-----------------------|------------|
| D1 `blocked_by` codec, graph, wait, `pr_seen` | ~170 | none |
| D2 `b` picker, unblock, column line, soft block, delete count | ~330 | D1 |
| D3 TaskResult, Facts, capture, `v`/`u`/`e`, cleanup guard | ~300 | D2 |
| D4 render_block/line, `h` handoff | ~170 | D3 |
| D5 stacked Add, base_ok, Dependents, parse_gh base | ~270 | D4 |

| Field | Value |
|-------|-------|
| Estimated production lines | ~1240 total, 170-330 per PR (tests, snapshots, comments, docs, blanks excluded) |
| 400-line budget risk | Low per PR (D2 is the closest; split the soft block into D2b if it passes ~400) |
| Chained PRs recommended | Yes |
| Suggested split | D1 -> D2 -> D3 -> D4 -> D5 |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: Low

### Suggested Work Units

| Unit | Goal | PR | Notes |
|------|------|----|-------|
| 1 | Model and graph, no UI | D1 | base main; no user-visible change, CHANGELOG only |
| 2 | Edit and see dependencies | D2 | base main after D1 merged; docs |
| 3 | Capture results | D3 | after D2; docs. `TaskResult` must be final: #974 (agent-profiles) reuses it |
| 4 | Hand results over | D4 | after D3; docs |
| 5 | Stacked branches | D5 | after D4; docs |

Every slice ends with `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (worktrees: `CARGO_INCREMENTAL=0`, `rm -rf target` after). Docs task = `README.md` + `README.es.md` (same section) + CHANGELOG `[Unreleased]`.

## D1: Model and graph (PR 1)

- [x] 1.1 RED `core/tasks/store.rs`: `blocked_by_roundtrip`, `blocked_by_absent_stays_absent` (byte-identical file), `blocked_by_dupes_dropped_order_kept`, `blocked_by_wrong_type_skips_record`, `blocked_by_over_32_skips_record`, `skipped_record_kept_in_file` (malformed record is not rewritten or lost on save), `older_build_keeps_key_in_extra`, `refusal_checks_cap`.
- [x] 1.2 GREEN `core/tasks/{mod,store}.rs`: `Task.blocked_by: Vec<TaskId>`, `TASK_KEYS` to 12, `BLOCKERS_MAX = 32`, codec, `refusal`.
- [x] 1.3 RED `core/tasks/deps.rs`: `would_cycle_self`, `would_cycle_two`, `would_cycle_long_chain`, `would_cycle_dangling_leaf`, `hand_edited_cycle_is_wait_cycle_no_panic`, `wait_free_when_blockers_done`, `wait_waiting_lists_blockers`, `wait_marks_deleted`, `wait_marks_closed`, `doing_task_not_blocked`, `unblocked_on_move_to_done`, `unblocked_on_edge_removed`, `deleted_blocker_does_not_unblock`.
- [x] 1.4 GREEN `deps.rs`: `Wait`, `Blocker`, `would_cycle`, `on_cycle`, `wait_of`, `unblocked`, `dependents`; `merge::pr_seen(&Task)` (RED `pr_seen_closed_reads_marker`).
- [x] 1.5 Check clippy shows no dead_code (items used by tests only: add the narrowest `cfg`/allow the repo already uses).
- [x] 1.6 Docs: CHANGELOG only (no user-visible change).

## D2: Picker, unblock, column, soft block (PR 2, after D1)

- [x] 2.1 Verify `b`, `v`, `h`, `u`, `e` against the board key handling and `KEYS_LINE` in `src/app/tasks.rs` (and the tile-focus handler). Keep `v` and `h` if free; if taken, pick free alternatives and record the choice in the design Open Questions and here before D3/D4.
- [x] 2.2 RED `app_tests/tasks.rs` picker: `b_opens_picker`, `b_refused_creating_saving_readonly_none_selected`, `picker_space_toggles`, `picker_enter_saves_once`, `picker_esc_ctrl_c_cancel`, `picker_held_space_enter_ignored`, `picker_unbound_key_notice_not_held`, `picker_no_other_task_notice`, `picker_cap_32_notice`, `picker_cycle_refused_notice`, `picker_cycle_rechecked_on_changed_store`, `picker_lists_deleted_edge_for_removal`.
- [x] 2.3 GREEN `src/app/tasks/deps.rs`: `Mode::Deps(TaskId, at, chosen)`, keys, footer line window, one `save_with`; `begin('b')`; add `b` to `KEYS_LINE`.
- [x] 2.4 RED unblock: `unblock_notice_one`, `unblock_notice_many`, `unblock_selects_first_in_column_order`, `loaded_or_conflict_reload_says_nothing`, `unblock_joins_merge_summary_one_line` (`moving #3 to done · #5 is unblocked`), `unblock_alone_when_no_merge_summary`.
- [x] 2.5 GREEN `Saved` arm of `on_tasks_reply`: `deps::unblocked(before, after)`, select, notice; merge-summary join.
- [x] 2.6 RED column `task_board.rs`: insta `waiting_80`, `waiting_deleted`, `waiting_closed`, `waiting_cycle`, `waiting_before_agents_row_cap`, narrow fallbacks (`+N`, `waiting on N`, `cut`), `deps_line_cursor_in_view_24_40_80`, `board_1x1_no_panic`.
- [x] 2.7 GREEN `Line::Waiting(n)` after `Line::Task(n)`, replaces `Line::NoAgent`, row cap `height - 4`.
- [x] 2.8 RED soft block `launch.rs`: `blocked_a_opens_early`, `early_y_launches`, `early_other_key_cancels`, `early_held_y_noop`, `early_cycle_text`, `early_then_shared_and_start_paths`, `free_task_skips_early`. GREEN `Mode::Early`, `on_early_key`, first gate in `choose`.
- [x] 2.9 RED/GREEN delete prompt: `delete_prompt_counts_waiting_dependents`, `delete_keeps_edges_dependents_stay_blocked`; `deps::dependents`.
- [x] 2.10 D2 went past ~400 production lines with 2.8-2.9 in it (450), so 2.8-2.9 are split into D2b (branch `feat/task-deps-d2b`, stacked on D2). D2 holds 2.1-2.7, 2.12 and its docs and live check.
- [x] 2.12 D2 owns these spec scenarios, moved from D1 (they need the picker): self-edge, duplicate and cycle refused with their own fixed notices and no store change; an edge add or remove changes the dependent's `updated`; a diamond accepted through the picker; concurrent edits to edges (a CAS Conflict reloads and shows the conflict notice, nothing is re-applied). Also the unblock notice fires only when a blocker reached `done`, not when an edge is removed with `b` (S5), and the delete count counts only `todo` dependents blocked because of it (S6). The cycle notice on opening the board is D2 too.
- [x] 2.11 Docs (README.md, README.es.md, CHANGELOG) for the picker, the column line, the unblock notice and the cycle notice. Live check (`run-lazarobox`, stub engine): `b`, block, move done, unblock notice. D2b adds the docs and the live check (`a` early confirm, delete count) for 2.8-2.9.

### Follow-ups (from review, not scheduled)

- S10, S11, S12 of the D2 review: skipped on purpose; pick them up after D5.

## D3: Results and facts (PR 3, after D2)

D3 went past 400 production lines (about 440), so it is split: D3a is 3.1-3.4 (the value and the read-only git facts, no user-visible change) on `feat/task-deps-d3a`, D3b is 3.5-3.7 (the keys, the capture, the cleanup guard, docs) on `feat/task-deps-d3`, stacked on D3a.

- [x] 3.1 RED `core/tasks/result.rs`: `result_roundtrip_in_extra`, `malformed_result_reads_none_task_visible`, `unknown_keys_kept`, `caps_files_40_160_commits_20_120_note_500`, `totals_kept`, `clean_line_applied`, `subjects_redacted_files_not`, `facts_of_parses_z_names_and_subjects`, `facts_of_caps`. Freeze `TaskResult` fields (#974 reuses them; no change after merge).
- [x] 3.2 GREEN `result.rs`: `TaskResult` read/write, `ResultFacts`, `facts_of`.
- [x] 3.3 RED `runtime/task_git.rs` (temp repo, non-`/tmp`): `facts_start_tip_after_merge_commit`, `facts_base_fallback_no_start`, `facts_caps`, `facts_hostile_branch_runs_nothing`, `facts_bad_refname_none`, `facts_changes_nothing_in_the_repo`.
- [x] 3.4 GREEN `TaskGitCmd::Facts`/`TaskGitReply::Facts` in `core/tasks/launch.rs`, `task_git.rs` (read-only, `GIT_ENV`, no fetch).
- [x] 3.5 RED app: `done_with_branch_reads_facts_once_batched`, `facts_reply_saves_keeping_note`, `facts_while_save_running_notice`, `v_shows_counts_only`, `u_reads_again`, `e_edits_note_cap_500`, `no_notice_holds_result_text`, `cleanup_y_still_checking_while_reading` (named race guard: cleanup `y` vs in-flight facts, `reading` covers the task), `cleanup_y_ok_after_facts_reply`.
- [x] 3.6 GREEN `Saved`-arm capture, `board.reading`, `Mode::Result`, `Edit::Note`, cleanup guard in `src/app/tasks/cleanup.rs`; `v`/`u`/`e` in `KEYS_LINE`.
- [x] 3.7 Docs. Live check: finish a task on a temp repo, `v` shows counts.

## D4: Handoff (PR 4, after D3)

- [x] 4.1 RED `result.rs`: `render_block_one_line_values`, `render_block_cannot_forge_closing_tag`, `render_block_not_instruction_header`, `render_line_cut_to_cap_and_redacted`, `render_line_prefix`.
- [x] 4.2 GREEN `render_block`, `render_line`.
- [x] 4.3 RED app: `h_chat_tile_sends_block_masked`, `h_terminal_prefills_and_notices_each_time`, `h_held_never_sends`, `h_refuses_worker_ended_no_blocker_no_result`, `h_notice_has_ids_only`.
- [x] 4.4 GREEN `h` in the tile handler, `send_to_chat`, `Mode::Input` prefill; `KEYS_LINE`.
- [x] 4.5 Docs. Live check: stub engine chat tile and terminal agent. Done on the real binary: a stub ollama model named `stub-cloud` (cloud by name, so the guard masks) got `rotate [REDACTED] and mail [EMAIL_1]`; a fake `claude` (cat) got only the prefilled line, the cannot-mask notice twice, and the text after Enter.

## D5: Stacked branches (PR 5, after D4)

- [x] 5.1 RED `launch.rs`/`task_git.rs`: `add_from_task_branch_records_base_and_stacked_on`, `from_non_task_refused`, `from_bad_refname_refused`, `from_missing_branch_refused`, `start_is_from_tip`.
- [x] 5.2 RED `cleanup.rs`: `base_ok_accepts_stacked`, `dependents_refuse_cleanup`. RED `merge.rs`: `parse_gh_other_base_not_merged`, `found_for_uses_derived_base`.
- [x] 5.3 RED app: `f_offered_only_one_open_blocker_with_branch`, `squash_notice_for_stacked_dependents`.
- [x] 5.4 GREEN `Add.from`, `Clean.stacked`, `Reason::Dependents`, `parse_gh(json, base)`, notice, `f` in the Start prompt.
- [x] 5.5 Docs. Live check: stack two tasks on a throwaway repo.

D5 is one PR (about 230 production lines). Deviations from the design, all small: `f` is a second creating key in the Start prompt (the spec's off-by-default toggle was replaced, spec text updated); `Clean` carries both `stacked` and `dependents` (a list of ids, so the notice can name them) and `Reason::Dependents(Vec<TaskId>)` is no longer `Copy`; the merge check answers `Found::Elsewhere(base)` so the notice can name the base it checked, and with no readable base it answers `Unread` even when `gh` is there; the facts reader is unchanged (it reads `start..tip` and never uses the recorded base unless `start` is missing, where it already requires a valid ref).
