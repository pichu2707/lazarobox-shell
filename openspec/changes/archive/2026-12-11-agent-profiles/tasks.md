# Tasks: Agent loadouts (#974)

## Review Workload Forecast

| Slice | Est. production lines | Depends on |
|-------|-----------------------|------------|
| P1 model, codec, `effective`, `intersect` | ~280 | none |
| P2 ChatState, rule per turn, refusals, launch record | ~230 | P1 |
| P4 picker `p`, segment, chip, `l` view, terminal notice | ~370 | P2 |
| P6 `[[ai.agent_kits]]`, named loadouts, save as | ~300 | P4 |
| P3 `ChatRequest.connectors`, `Start` filter, notices | ~190 | P6 |
| P5 context reader, render, prefill | ~280 | P3 and task-deps D3+D4 (BLOCKER) |

| Field | Value |
|-------|-------|
| Estimated production lines | ~1650 total, 190-370 per PR (tests, snapshots, comments, blanks excluded) |
| 400-line budget risk | Medium overall, Low per PR (P4 is the closest) |
| Chained PRs recommended | Yes |
| Suggested split | P1, P2, P4, P6, P3, P5 |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: Medium

Order (orchestrator decision): P1, P2, P4, P6, P3, P5. P6 moves before P3 so named loadouts and "save as" make the feature usable without hand-editing JSON. P4 stays whole (~370); if apply passes ~400, cut the `l` view (4.9-4.10) into P4b. P5 is BLOCKED until task-deps D3 and D4 (planned in `../lazarobox-shell-deps`) are merged to main.

### Suggested Work Units

| Unit | Goal | PR | Notes |
|------|------|----|-------|
| 1 | Model, codec, rule | P1 | base main; no user-visible change; docs = note only |
| 2 | Enforcement per turn | P2 | after P1; saved loadout applied at launch |
| 3 | Picker, chip, view | P4 | after P2; first usable release (hand-edited JSON) |
| 4 | Named loadouts | P6 | after P4 |
| 5 | Connector filter | P3 | after P6 |
| 6 | Context block | P5 | after P3 and task-deps D3+D4 merged |

Every slice ends with: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test` (build with `CARGO_INCREMENTAL=0` in a worktree, then `rm -rf target`). Docs task = `README.md` + `README.es.md` (same sections) + CHANGELOG `[Unreleased]`. Live check = skills/run-lazarobox, isolated home, stub engine.

## P1: Model, codec, rule (PR 1)

- [x] 1.1 Create `src/core/ai/loadout.rs` (+ `loadout/{parse,view}.rs`): types only; clippy shows no dead_code.
- [x] 1.2 RED `loadout/tests.rs`: `absent_field_narrows_nothing`, `unknown_family_is_unreadable`, `limits_16_connectors_8_paths`, `path_rules_no_dotdot_tilde_abs`, `engine_model_keys_kept_ignored`, `no_secret_or_content_in_encoding`.
- [x] 1.3 RED rule: `loadout_names_off_family_out_menu`, `each_excluded_item_one_reason`, `orchestra_clarify_never_capped`, property `effective_subset_menu_and_loadout` (2^10 x 2^10 x local_only), `context_text_never_changes_effective`.
- [x] 1.4 GREEN: `Loadout`, `LoadoutRef`, `Saved`, `EffectiveSet`, `Out`, `effective`; `FamilySet::intersect` in `src/core/ai/tools/registry.rs` (test `intersect_is_subset`).
- [x] 1.5 RED `core/tasks/store.rs`: `loadout_roundtrip`, `no_loadout_byte_identical`, `unknown_keys_in_loadout_kept`, `unreadable_kept_raw_and_refuses`, `launch_record_loadout_roundtrip`, `pre_p1_task_keys_fixture_keeps_loadout`, `loadout_survives_move_and_rename`.
- [x] 1.6 GREEN: `Task.loadout`, `Launch.loadout`, typed key in `TASK_KEYS` (`src/core/tasks/{mod,store}.rs`); `VERSION` stays 1.
- [x] 1.7 Rebase step: task-deps also adds `blocked_by` to `TASK_KEYS`; whichever lands second merges both keys (trivial) and re-runs 1.5. Done when P1 was rebased onto main with task-deps D1: `TASK_KEYS` is `[&str; 13]` and holds both keys; test `blocked_by_and_loadout_are_both_known_keys`.
- [x] 1.8 Docs: CHANGELOG `[Unreleased]` and a README.md + README.es.md line on the `loadout` task key; state plainly that older versions ignore the loadout and use the full menu.
- [x] 1.9 Live check (stub engine): a hand-edited `loadout` survives a board edit and restart. (Done on the real binary with an isolated home and a throwaway repo; no engine or agent was needed, the board edits are enough.)

## P2: Enforcement per turn (PR 2)

- [x] 2.1 RED `src/app/app_tests/loadout.rs`: `workers_capped_by_loadout`, `write_refused_r_loadout`, `exec_github_grants_refused`, `menu_off_after_launch_wins`, `menu_on_after_launch_does_not_widen`, `missing_kit_refuses_turn`, `refusal_notice_holds_no_task_text`, `saved_loadout_applied_at_launch`, `inline_saved_never_overwritten`, `loadout_survives_resume_and_folder_change`.
- [x] 2.2 GREEN: `ChatState.loadout: Option<ChatLoadout>` (`src/core/ai/chat/mod.rs`); `App::chat_loadout`.
- [x] 2.3 GREEN: `orch_ceiling` (`src/app/write.rs`) and `offered_families` (`src/app/github.rs`) call `effective`; `loadout_refusal` in `send_with`; `R_LOADOUT` on `/write`, `/exec`, `/github`.
- [x] 2.4 GREEN: launch applies the saved loadout and writes the launch record (`src/app/tasks/launch.rs`).
- [x] 2.5 Docs (README x2, CHANGELOG; repeat the "older versions ignore the loadout" line).
- [x] 2.6 Live check (stub engine, `ro` loadout hand-edited): write tool not offered, `/write` refused. (There is no stub engine: done on the real binary with an isolated home and the local ollama assigned in that home only; no message was sent. `/write`, `/exec` and `/github` were refused with the loadout line. A turn's tool list is covered by the app tests.)

## P4: Picker, chip, view (PR 3)

- [x] 4.1 Key audit (before any code): verify `l`, `p` and `s` are free in the board and picker key handling (`src/app/tasks.rs`, `src/app/tasks/launch.rs`, `core/tasks/launch.rs`), including task-deps keys `b`, `v`, `h`, `u`, `e`. Record the result in the PR. If one is taken, stop and report; do not rebind silently. RED guard test: `board_and_picker_keys_are_unique`.
- [x] 4.2 RED picker: `p_cycles_none_saved_kits`, `p_on_terminal_row_notice`, `segment_text_ro_connector_files`, `segment_cut_order_keeps_p`, `missing_or_unreadable_shows_x_enter_notice_names_fix`, `default_is_saved_choice`, `named_choice_written_to_task`. Insta: `picker_80`, `picker_40`, `picker_24`.
- [x] 4.3 GREEN: `Mode::Pick(TaskId, Choice{at, kit})`, `Shared` and `board.after` carry `Choice`; segment and summary.
- [x] 4.4 RED chip (`core/tasks/tiles.rs`): `chip_ro`, `chip_rw`, `chip_combined_rw_mcp_ctx`, `chip_no_loadout`, `chip_follows_menu`, `chip_terminal_not_applied`, `chip_holds_no_text_paths_secrets`. Insta `tile_chip_80x24` (no line over 80, state chip intact).
- [x] 4.5 GREEN: `Tile.loadout`, drawn after the state label, cut first (`src/ui/components/task_board.rs`).
- [x] 4.6 RED: `terminal_picker_notice`, `terminal_tile_notice`, `terminal_spawn_carries_no_loadout`. GREEN: notices.
- [x] 4.7 (P4b) RED view: `l_opens_view_on_chat_tile`, `l_on_unbound_row_notice`, `any_key_closes`, `view_columns_item_menu_loadout_effective_why`, `connector_rows_marked_checked_at_start`. Insta `view_80x24`, `view_80x10_no_panic`.
- [x] 4.8 (P4b) GREEN: `Mode::Loadout(PaneId)`, read-only table in the grid area; `servers::resolve` on the chat root.
- [x] 4.9 Docs: README x2 (picker `p`, board `l`, chip, terminal notice), CHANGELOG.
- [x] 4.10 Live check (stub engine): pick a loadout with `p`, chip shows, `l` view opens.

## P6: Named loadouts and save as (PR 4)

- [x] 6.1 RED `src/core/ai/config.rs` (spec scenarios): `kits_default_none`, `kit_entry_parsed`, `kit_invalid_skipped_notice_exact`, `kit_duplicate_name`, `kit_reserved_names_none_saved`, `kit_note_bool_parsed`, `kit_note_not_bool_notice`, `kit_unknown_key_reported`, `repo_cannot_define_kit`.
- [x] 6.2 GREEN: `[[ai.agent_kits]]` read from the user file only (TOML to `serde_json::Value` to the same parser as the JSON codec); `App::agent_kits()`.
- [x] 6.3 RED app: `missing_named_loadout_refuses_launch_notice_names_fix`, `fix_by_picking_none`, `removed_from_config_refuses_next_turn`, `repo_file_not_read`.
- [x] 6.4 GREEN: resolve names at launch and per turn; picker lists kits.
- [x] 6.5 RED `src/core/config_append/kit.rs`: `append_keeps_every_other_byte`, `reparse_kits_grew_by_one`, `bak_written`, `duplicate_name_refused`. GREEN: pure append + runtime append (precedent: `google-connect`).
- [x] 6.6 RED app: `s_on_inline_choice_opens_name_field`, `y_confirms_then_appends`, `declined_noop`. GREEN: picker `s` name field.
- [x] 6.7 Docs: README x2 (`[[ai.agent_kits]]` incl. `note`, save as), CHANGELOG; older builds report `unknown key: ai.agent_kits`.
- [x] 6.8 Live check (no stub engine exists; isolated home, repo inside it, no engine assigned): save an inline choice as `reviewer`, relaunch with it; delete it from the config and see the refusal.

## P3: Connector filter (PR 5)

- [x] 3.1 RED runtime (`Start` with stub servers): `named_only_started`, `missing_notice_no_process`, `disabled_notice`, `local_only_notice`, `loadout_out_gives_no_notice`, `refused_memo_stores_notice_lines`, `other_connectors_unaffected`.
- [x] 3.2a Note: the `+N mcp` of the tile chip (P4, `core/ai/loadout/view.rs`) counts the connectors the loadout NAMES; once the filter exists it must count the effective servers instead (named, present, enabled, allowed), and `+mcp` (a user server active, none named) must follow the same result. Change `chip` and its tests with it.
- [x] 3.2 GREEN (and remove the P2 refusal in `launch_loadout` of a loadout that names connectors, `src/app/loadout.rs`): `ChatRequest.connectors: Option<Vec<String>>` set in `offer_tools` (`src/core/ai/chat/engine.rs`); filter in `Start::run` via `effective` (`src/runtime/chat/external.rs`).
- [x] 3.3 RED app: `connector_notices_hold_no_task_text`, `view_shows_refusal_reason`. GREEN: wire notices; view rows read the same result.
- [x] 3.4 Docs: README x2, CHANGELOG.
- [x] 3.5 Live check (stub engine, stub MCP server): a named missing connector gives a notice and no process.

## P5: Context block (PR 6) - done (D3+D4 merged)

- [x] 5.0 BLOCKER: do not start until task-deps D3 and D4 (`TaskResult`, `render_block`, `clean_line`, `‹ ›` escape in `src/core/tasks/result.rs`; planned in `../lazarobox-shell-deps`) are merged to main. Rebase on main, confirm the helpers exist.
- [x] 5.1 RED `core/tasks/result.rs`: `render_context_block_shape`, `one_line_values_escaped`, `body_defangs_task_context_tags_any_case`, `body_line_starting_dashes_gets_space`, `note_included_only_when_flagged`.
- [x] 5.2 RED `runtime/task_context.rs` (as built: `read`/`block` over the chat read tool with `Within::Root`): `file_inside_worktree_masked`, `symlink_escape_refused`, `dotdot_refused`, `directory_refused`, `fifo_refused_before_open`, `unix_socket_refused`, `over_16kib_refused`, `total_cap_48kib`, `non_utf8_refused`, `token_AAAA_ZZZZ_masked`, `notice_names_path_only`.
- [x] 5.3 RED app: `block_pasted_in_empty_composer_not_sent`, `nonempty_composer_untouched_notice`, `system_line_says_not_sent`, `tasks_json_holds_path_only`, `injection_text_cannot_widen_effective` (property).
- [x] 5.4 GREEN: `TaskContext`, `ContextFile`, `render_context`; `Effect::TaskContext` at `task_launched` (`src/runtime/task_context.rs`); composer prefill.
- [x] 5.5 Docs: README x2, CHANGELOG.
- [x] 5.6 Live check (stub engine): launch with `context` paths, block appears in the composer, nothing is sent.

As built (P5): the block lives in `src/core/tasks/context.rs` (`render_context`, `ContextFile`), the report in `src/core/ai/loadout/context.rs` (`ContextReport`, `Left`), the read in `src/runtime/task_context.rs` on the task-git thread (`TaskGitCmd::Context` / `TaskGitReply::Context`), the app side in `App::context_command` and `on_task_context` (`src/app/tasks/launch.rs`). Caps: 4096 bytes a file, 7000 characters a block (the input line holds 8000, so the design's 16 KiB / 48 KiB could not be pasted). A refusal is told by its place in the loadout's list (`#3 missing`), never by path. The chip shows `ctx N` and the picker counts the files.
