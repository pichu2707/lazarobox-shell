# Tasks: Task board (#928)

## Review Workload Forecast

| Slice | Est. production lines | Needs layer 1 (agent-overview) |
|-------|-----------------------|--------------------------------|
| S1a core, store, CAS | ~300 | No |
| S1b screen, `/tasks`, `B`, column, footer | ~220 | No |
| S1c create/rename/move/delete | ~170 | No |
| S2 task-git, worktree, disk confirm | ~330 | No |
| S3a picker, chat in worktree, links, jump | ~280 | PRs #945 (S1) |
| S3b chat tiles, grid, paging, chips | ~300 | #945 |
| S3c supervise screen styling | ~380 | #945 |
| S4 terminal agents, cell tiles, stop | ~360 | #945 |
| S5 tile input line, y/n | ~250 | #946 and #947 (S2, shared `DrawnAsk`) |
| S6 merge check, `R` | ~260 | No |
| S7 cleanup verdict and remove | ~340 | No |

| Field | Value |
|-------|-------|
| Estimated production lines | ~2510 total, 170-360 per PR (tests, snapshots, comments, docs excluded) |
| 400-line budget risk | Medium overall, Low per PR (S4 and S2 are the closest) |
| Chained PRs recommended | Yes |
| Suggested split | S1a, S1b, S1c, S2, S3a, S3b, S4, S5, S6, S7 |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: Medium

S1b was split (design ~380) into S1b and S1c. S4 stays whole (~360); if apply passes ~400, cut "stop from board" (4.8) into S4b. Spec slice labels differ from design slices (spec "S3" = tile input = design S5; spec "S5/S6" = merge/cleanup = design S6/S7). Slice order below follows the design.

### Suggested Work Units

| Unit | Goal | PR | Notes |
|------|------|----|-------|
| 1 | Model, codec, load/save | S1a | base main; no user-visible change, no docs |
| 2 | Read-only board | S1b | after S1a; docs |
| 3 | Edit tasks | S1c | after S1b; docs |
| 4 | Worktrees | S2 | after S1c; docs |
| 5 | Launch chat | S3a | after S2 and layer 1 S1 merged |
| 6 | Chat tiles | S3b | after S3a |
| 7 | Terminal agents | S4 | after S3b |
| 8 | Tile input, y/n | S5 | after S4 and layer 1 S2 merged |
| 9 | Merge check | S6 | after S2 (independent of 5-8; stack after S5 to keep order) |
| 10 | Cleanup | S7 | after S6 |

Every slice ends with: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`; docs task = `README.md` + `README.es.md` (same sections) + CHANGELOG `[Unreleased]`.

## S1a: Core and store (PR 1)

Shipped as two PRs: S1a (core, store) and S1a2 (IO, runtime save path).

- [x] 1.1 Create `src/core/tasks/mod.rs`; check clippy shows no dead_code (as agent-overview 1.1).
- [x] 1.2 RED `core/tasks/mod.rs` tests: `slug_lowercases_and_dashes`, `slug_empty_falls_back`, `slug_capped`, `state_order_and_labels`, `task_id_from_next_id_never_reused`, `title_sanitized`.
- [x] 1.3 GREEN: `Task`, `TaskId(u32)`, `TaskState`, `slug`.
- [x] 1.4 RED `store.rs`: `codec_roundtrip`, `version_newer_is_readonly`, `broken_file_is_readonly_never_written`, `unknown_fields_kept`, `cas_conflict_returns_current`, `text_is_data_not_instructions`.
- [x] 1.5 GREEN: codec and CAS verdict.
- [x] 1.6 RED `runtime/memory_local.rs` (tempfile): `load_missing_is_empty`, `save_atomic_under_flock`, `stale_rev_conflict`, `gitignore_added_on_create`, `linked_worktree_uses_main_lzr`.
- [x] 1.7 GREEN: `LocalCmd::TasksLoad/TasksSave`, `LocalReply::Tasks` in `core/ai/memory/local/port.rs` and `runtime/memory_local.rs`.

## S1b: Read-only board (PR 2)

- [x] 2.1 RED `chat/folder_tests.rs`: `parse_tasks_exact`, `parse_tasks_args_refused`, `parse_tasks_case_sensitive`. GREEN: `Command::Tasks/TasksArgs`, dispatch in `src/app/chat.rs`.
- [x] 2.2 RED `core/prefix.rs`: `prefix_b_upper_opens_board`, `prefix_b_lower_unchanged`, `root_hint_unchanged_80_cols`. GREEN: `unhinted(act('B', ...))`.
- [x] 2.3 RED `core/tasks/tiles.rs`: `grid_80x24`, `grid_140x30`, `grid_1x1_no_panic`, `paging_clamps`, `column_order_by_state`.
- [x] 2.4 GREEN: geometry, paging, column rows.
- [x] 2.5 RED `src/app/app_tests/tasks.rs`: `open_from_prefix_no_writepty`, `open_from_composer_no_chatsend`, `load_failure_notice`, `readonly_notice_newer_file`, `empty_board_line`, `unbound_key_notice`, `held_key_once`, `paste_dropped`, `wheel_ignored`, `esc_closes_restores_focus`, `no_config_change`.
- [x] 2.6 GREEN: `InputMode::Tasks` ("TASKS") in `src/app.rs`, `src/ui/theme.rs`; `tasks: Option<Board>`; `src/app/tasks.rs`.
- [x] 2.7 RED/GREEN render `src/ui/components/task_board.rs`, drawn in `src/ui/mod.rs`: insta `board_80x24`, `board_140x30`, `board_tiny_1x1_no_panic`, `board_empty`, `footer_totals`.
- [x] 2.8 Route every `TasksReply` (`Failed`, `Conflict`, `ReadOnly`, gitignore outcome) to a visible notice before the board is reachable.
- [x] 2.9 Docs.

## S1c: Edit tasks (PR 3)

- [x] 3.1 RED `core/tasks/field.rs`: `cap_512`, `no_control_chars`, `cursor_moves`.
- [x] 3.2 RED app tests: `create_saves_with_rev`, `rename_saves`, `move_state_saves`, `delete_confirm_then_saves`, `delete_declined_noop`, `save_conflict_notice_reloads`, `readonly_refuses_with_notice`, `empty_title_notice`.
- [x] 3.3 GREEN: field, create/rename/move/delete in `src/app/tasks.rs`.
- [x] 3.4 Render insta: `field_open`, `delete_confirm`. Docs.

Shipped as two PRs: S1c (editing) and S1c2 (paste, field notices, hold window).

## S2: Worktrees (PR 4)

Shipped as two PRs: S2a (4.1-4.3, 4.5: rules and git thread, no key) and S2b (4.4: confirm sub-mode, sizes, docs).

- [x] 4.1 RED `core/tasks/launch.rs`: `branch_name_task_id_slug`, `path_beside_repo`, `base_origin_head_else_main_branch`, `existing_path_refused`.
- [x] 4.2 RED `runtime/task_git.rs` (temp repo, non-`/tmp`): `add_records_start_commit`, `add_refused_existing_dir`, `git_missing_notice` (the sizes tests move to S2b).
- [x] 4.3 GREEN: `Effect::TaskGit`, `AppEvent::TaskGit`, thread in `src/runtime.rs`.
- [x] 4.4 RED app: `confirm_shows_count_and_total`, `declined_creates_nothing`, `size_shown_on_column`, `failure_notice_task_unchanged`. GREEN: confirm sub-mode. Docs.
- [x] 4.5 Validate branch, worktree and base at use, before any git call: no leading `-`, no `..`, no absolute worktree outside the repo's parent, and a git refname check.

## S3a: Launch chat (PR 5, needs layer 1 S1)

- [x] 5.1 RED: `picker_every_launch`, `picker_lists_chat_and_detected`, `picker_cancel_launches_nothing`, `picker_held_enter_once`, `picker_unbound_key_notice`.
- [x] 5.2 RED: `first_launch_creates_worktree_and_tab`, `later_agent_splits_into_task_tab`, `chat_root_is_worktree_jail`, `link_holds_no_paneid_on_disk`, `doing_set_on_launch`, `jump_activates_task_tab`, `jump_no_live_agent_notice`, `agent_row_carries_task`.
- [x] 5.3 GREEN: `open_chat_in(folder)` (`src/app/chat.rs`), `src/app/tasks/launch.rs`, `Link`, `AgentRow.task` (`core/ai/agents.rs`). Docs.

- [x] 5.4 Review fixes: the recorded worktree is re-validated (beside the repo, resolves to itself) before a chat opens; the picker line is windowed to the width; the launch is marked even if the board closes (CAS save kept on the pending launch); a conflict says the task was not marked; `after` cleared on every Added exit; a gone worktree can be forgotten with `s` (and its task deleted); agent detection runs on the git thread each time the picker opens; links and pending launches are pruned when a pane closes.

## S3b: Chat tiles (PR 6, needs layer 1 S1)

- [x] 6.1 RED `core/tasks/tail.rs`: `tail_only_last_entries`, `tail_4kib_per_entry`, `tail_stops_at_rows`, `cache_keyed_pane_generation_width`, `no_chat_linecache_eviction`.
- [x] 6.2 RED: `chips_waiting_running_idle_failed`, `tile_order_waiting_running_idle_ended`, `totals_count_chips`, `tile_holds_no_secrets`.
- [x] 6.3 GREEN: tail, chips, `src/app/tasks/tiles.rs`; render insta `chat_tiles_80x24`, `chat_tiles_140x30`. Docs.

## S3c: Supervise screen look (stacked on S3b, render only)

- [x] 6.4 RED: `header_bar_names_tasks_agents_live`, `page_with_a_waiting_tile_has_the_attention_dot`, `chips_carry_the_state_color_and_waiting_is_bold`, `border_follows_the_state`, `waiting_tile_says_the_ask_in_the_attention_color`, `ended_tile_without_a_tail_is_centered`, `tail_is_styled_like_the_chat`, `footer_gives_up_pieces_right_to_left`, `status_line_per_chip`, `page_labels_and_waiting_pages`, `title_is_the_first_user_line`.
- [x] 6.5 GREEN: `Areas.header`, `Tile.meta`, per-chip status, `TailLine` kinds, `line_style` shared with the chat, `TaskBoard::draw`. Insta `supervise_{80x24,140x30,165x25}_{1,3,4}`. Docs.
- [x] Review fixes shipped as S3d (attention never dropped, paging hint, spinner tick, waiting row, title cache).

## S4: Terminal agents (PR 7, needs layer 1 S1)

- [x] 7.1 RED `launch.rs`: `detects_claude_codex_gemini_opencode`, `missing_program_unavailable_in_picker`, `spawn_spec_cwd_worktree_args_empty_report_status`.
- [x] 7.2 RED app: `masking_notice_not_masked`, `second_agent_needs_confirm`, `second_agent_declined_noop`, `exit0_done`, `exit_nonzero_failed`, `stopped_is_cancelled`, `exit_copies_tail_once_bounded`, `status_hook_before_remove_pane`, `pty_size_unchanged_by_board`.
- [x] 7.3 GREEN: spawn, notice, confirm, Status/Exited hooks, stop. Render insta `term_tiles_cells_clipped`, `term_tile_ended_copy`. Docs. Manual check (`run-lazarobox`, stub terminal program).
- [x] 7.4 Review fixes shipped as S4b

## S5: Tile input and answering (PR 8, needs layer 1 S2)

- [x] 8.1 RED `app/agents.rs`: `drawn_ask_shared_by_panel_and_board`; GREEN: extract `DrawnAsk`.
- [x] 8.2 RED: `enter_chat_sets_composer_then_chat_submit`, `enter_refused_composer_nonempty`, `enter_terminal_writes_text_cr`, `enter_terminal_bracketed_paste`, `leading_slash_refused_notice`, `empty_enter_noop`, `field_cap_512`, `no_raw_passthrough`.
- [x] 8.3 RED: `y_approves_whole_view_only`, `n_denies`, `full_view_refuses_y_and_n`, `stale_ask_notice`, `held_y_once`, `capital_Y_never`, `y_on_terminal_tile_notice`.
- [x] 8.4 GREEN: tile field, `answer_refusal` + `on_approval_key`. Render insta `tile_input_open`, `tile_ask_line`. Docs. Manual live check (stub engine, approval).

## S6: Merge check (PR 9)

- [x] 9.1 RED `core/tasks/merge.rs`: `gh_merged_moves_done`, `gh_open_no_move`, `gh_closed_unmerged_no_move`, `fallback_ancestor_marked_as_of_last_fetch`, `fresh_branch_tip_eq_start_not_merged`, `only_forward_moves`, `manual_move_wins`, `moves_only_on_pr_state_change`.
- [x] 9.2 RED: `gh_absent_falls_back`, `gh_readonly_args_only` (`pr list`, no write verbs), `r_rechecks`, `open_triggers_check`, `save_after_move_uses_rev`.
- [x] 9.3 GREEN: `merge.rs`, `TaskGitCmd::Merge` in `task_git.rs`, `R` key. Docs.

## S7: Cleanup (PR 10)

- [ ] 10.1 RED `core/tasks/cleanup.rs` `verdict(Facts)`: `refuse_main_checkout`, `refuse_own_checkout`, `refuse_locked`, `refuse_base_branch`, `refuse_missing`, `refuse_dirty`, `refuse_untracked`, `refuse_status_failed`, `allow_head_in_base`, `allow_gh_merged_same_head`, `refuse_gh_merged_other_head`, `refuse_running_exe`, `refuse_unknown_os`, `refuse_live_pane_or_link`.
- [ ] 10.2 RED `task_git.rs`: `remove_worktree_and_branch_d`, `squash_keeps_branch_with_notice`, `never_force`, `running_exe_proc_scan`.
- [ ] 10.3 RED app: `done_offers_cleanup`, `confirm_shows_size_and_state`, `declined_noop`, `delete_task_with_worktree_asks_cleanup`.
- [ ] 10.4 GREEN: `cleanup.rs`, `src/app/tasks/cleanup.rs`, git effects. Docs. Manual live check on a throwaway repo.
