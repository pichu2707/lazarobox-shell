# Verify report: local-only-mode

Date: 2026-11-30. Checkout: main at c0a62f2f (v1.45.0), clean tree. Mode: hybrid. Strict TDD: active (cargo test).

## Verdict

PASS. 0 CRITICAL, 0 WARNING, 3 SUGGESTION. Archive can proceed.

## Execution evidence

- `cargo test` (whole workspace, run from the main checkout, not /tmp): lib 12638 passed, 0 failed, 3 ignored; integration and doc tests all ok (sandbox_denials 12, others green). Ignored tests are live-engine tests outside this change.
- `cargo test --lib local_only`: 96 passed, 0 failed.
- `cargo fmt --check`: clean. `cargo clippy --all-targets -- -D warnings`: clean.
- Tasks: 36 of 36 checked in tasks.md (1.1-1.9, 2.1-2.5, 3.1-3.6, 4.1-4.4, 5.1-5.6, 6.1-6.6). Matches code state: every slice (S1-S6) is on main and released up to v1.45.0. Apply-progress (#4170) still says "remaining: push/merge S4-S6", which is stale; the git log shows them merged.
- TDD: each behaviour has a dedicated named test (list below); no requirement is covered only by a snapshot.

## Spec to test matrix

local-only-mode spec:
- The switch is the user's [S1]: core/ai/config.rs `local_only_is_off_by_default_and_reads_a_boolean`, `local_only_is_a_known_key_and_its_source_is_the_user`, `a_wrong_local_only_fails_closed_with_the_exact_problem`; core/config.rs `a_file_that_fails_to_parse_and_mentions_local_only_keeps_it_on`, `a_root_local_only_key_is_a_problem_and_leaves_the_mode_off`; core/menu/local_only_tests.rs `the_toggle_never_changes_an_assignment_and_touches_no_live_config`, `the_edit_is_the_local_only_key_alone_written_as_a_boolean_when_changed`.
- Cloud engines refused for every task [S1]: chat/engine/availability_tests.rs `local_only_refuses_every_cloud_cli_for_every_task`, `local_only_keeps_unassigned_first_and_inherits_from_general`, `local_only_leaves_local_servers_as_they_are`; app_tests/orchestra_send.rs `local_only_keeps_a_cloud_chat_message_in_the_composer`, `local_only_refuses_the_orchestrator_turn_on_a_cloud_engine`, `local_only_off_sends_the_orchestrator_turn_as_before`; app_tests/chat_compact.rs `local_only_refuses_a_cloud_summarize_engine_and_starts_no_run`; app_tests/chat_summary.rs `local_only_refuses_the_summary_on_a_cloud_chat_engine`; app_tests/orchestra_resume.rs `local_only_refuses_the_resume_on_a_cloud_coordinator_and_keeps_the_run`; core/ai/orchestra/tests.rs `a_worker_refused_by_local_only_carries_the_engine_guidance`; runtime/orchestra/tests.rs `a_spawn_after_the_save_on_a_cloud_role_is_refused`, `a_retry_after_the_save_on_a_cloud_worker_is_refused`; guidance text in chat/guidance.rs tests.
- Ollama cloud models refused [S3]: availability_tests.rs `local_only_refuses_an_ollama_cloud_model_by_name_for_every_task`, `local_only_refuses_a_model_the_daemon_marks_remote_even_renamed`, `local_only_keeps_no_model_first_and_never_judges_other_engines_by_name`, `local_only_refuses_a_remote_model_assigned_without_its_latest_tag_or_in_another_case`; core/ai/tools/github/tests.rs `forwards_off_machine_reads_the_ollama_cloud_names_and_fails_closed`.
- Pickers show no cloud engine [S2, S3]: ui/components/menu.rs `snapshot_picker_without_cloud_engines_under_local_only`, `snapshot_models_tab_with_local_only`; picker/cloud_tests.rs `local_only_hides_cloud_models_and_ends_with_the_note_before_the_pull_row`, `with_the_mode_off_or_no_cloud_model_nothing_is_hidden_and_no_note`; menu/local_only_tests.rs `the_task_rows_follow_the_draft_before_saving`, `set_all_tasks_is_marked_when_the_shared_engine_is_refused`, `set_all_tasks_is_not_marked_for_a_local_engine_or_mixed_tasks`.
- Turning it on stops work in flight [S4]: app_tests/local_only_flight.rs `a_streaming_cloud_model_turn_is_cancelled_with_a_notice`, `a_streaming_local_turn_goes_on`, `a_cloud_coordinator_cancels_the_whole_run_with_one_notice`, `a_local_coordinator_with_mixed_workers_is_swept_not_cancelled`, `the_policy_stop_keeps_a_parked_send`, `a_parked_continuation_of_the_cancelled_run_is_dropped`, `turning_it_off_restarts_nothing_and_keeps_the_stopped_turn_as_it_was`, `a_save_that_leaves_the_mode_on_or_turns_it_off_stops_nothing`; chat_compact.rs `turning_local_only_on_stops_a_compaction_run_on_a_cloud_model`, `turning_local_only_on_leaves_a_local_compaction_run_going`; runtime/orchestra/tests.rs `a_worker_stopped_by_local_only_is_cancelled_and_says_why`, `the_sweep_launches_no_queued_cloud_worker`; tests/judges.rs `a_judge_started_after_the_save_on_a_cloud_engine_is_refused`.
- Stored data stays [S1]: covered by design (no code path rewrites stores) and by `turning_it_off_restarts_nothing_...`; no dedicated "reopen an old conversation" test (see SUGGESTION 1).
- Auto and model calls off; user calls stay [S5]: app_tests/local_only_calls.rs `the_effective_update_check_is_the_saved_one_and_not_local_only`, `the_newer_llama_server_build_is_not_asked_for_under_local_only`, `the_startup_star_check_and_the_prompt_are_off_under_the_mode`, `github_command_refuses_with_the_text_and_probes_nothing`, `the_github_family_is_not_offered_even_with_the_saved_toggle_or_a_grant`, `the_github_hint_is_not_probed_for_under_local_only`; menu/local_only_tests.rs `the_updates_row_says_the_checks_are_off_only_while_the_mode_is_on`, `r_on_the_updates_row_starts_no_check_and_says_why`, `the_github_row_reads_off_and_a_toggle_changes_nothing`, `enter_on_updates_still_opens_the_install_pane_under_local_only`; ai_detect/tests/local_only_listing.rs `local_only_runs_each_cli_for_its_version_only`, `without_local_only_the_listings_still_run`. "User calls stay" is covered negatively (no gate added; Updates install pane test above); no end-to-end test of Hugging Face search or Feedback send under the mode (SUGGESTION 2).
- MCP servers off unless local [S6]: runtime/chat/external_tests.rs `local_only_starts_the_local_server_and_names_the_other_once`, `local_only_with_no_local_server_starts_none_and_says_so_once`, `turning_local_only_on_restarts_the_local_server_and_announces_it`, `turning_local_only_on_between_turns_stops_the_cloud_server`, `local_only_off_starts_both_whatever_local_says`; runtime/tools/host/external_tests.rs `a_call_to_a_cloud_server_is_refused_while_local_only_is_on`, `a_call_asked_before_local_only_came_on_is_refused_at_the_send`; github_run_tests.rs `a_github_call_is_refused_while_local_only_is_on`, `a_github_call_asked_before_local_only_came_on_is_refused_at_the_send`; app_tests/connectors_area.rs `local_only_refuses_the_probe_of_a_cloud_server_with_a_notice`, `local_only_probes_a_server_that_says_local`, `local_only_refuses_the_google_link_with_a_notice`; mcp_catalog/tests.rs `no_catalog_snippet_declares_the_server_local`.
- README states the limits [S1, each slice] [manual]: README.md and README.es.md each hold 13 local-only mentions (same count); `#657` no longer appears in either. Checked by grep, not by reading every paragraph.

statusline spec: ui/components/statusline/local_only_tests.rs `a_chat_and_a_shell_pane_start_the_right_side_with_the_prefix`, `off_adds_nothing`, `a_narrow_line_never_panics_and_never_cuts_the_prefix`; ui/chat_status_tests.rs `local_only_starts_the_right_side_of_the_real_status_row`; ui/components/menu.rs `fit_keeps_the_off_local_only`.

config-menu spec: menu/local_only_tests.rs `the_row_is_the_last_of_the_models_tab_and_reads_off_by_default`, `the_row_is_not_shown_without_the_ai_section`, `every_toggle_key_flips_the_draft_and_enter_does_not_repeat`, `s_saves_and_esc_cancels_on_the_row`, `the_footer_is_the_settings_hint_and_r_asks_for_no_detection`, `with_the_check_off_r_says_so_and_the_suffix_is_not_added`, `a_saved_mode_keeps_the_check_off_until_the_save_even_if_the_draft_is_off`; descriptor and tab-wrap tests in core/menu/descriptor_tests.rs, tabs_tests.rs; config_edit.rs tests keep `ai.mcp.*` and `local = true` byte for byte.

configuration spec: config.rs tests above plus `ai.mcp.servers[0].local: expected a boolean` (config.rs:3866) and the unknown-keys walk tests.

chat-engines spec: availability_tests.rs (LocalOnly after Unassigned, `opencode` included) and guidance tests.

## Issues

CRITICAL: none.

WARNING: none.

SUGGESTION:
1. Add a dedicated test for "Reopen an old conversation" (stored rows untouched, history goes to the local chat engine only).
2. Add a positive test that Hugging Face search and the Feedback send still reach their fakes with the mode on (the "User calls stay" scenario is only covered by absence of gating and the update-install pane test).
3. apply-progress (#4170) is stale (says S4-S6 unpushed); refresh it or rely on the archive report. The "Verification of the field" note for older Ollama daemons without `remote_host` stays unverified live (already recorded in the spec).

## Archive

Can proceed. Delta specs (local-only-mode, config-menu, configuration, statusline, chat-engines) are ready to merge into the main specs.
