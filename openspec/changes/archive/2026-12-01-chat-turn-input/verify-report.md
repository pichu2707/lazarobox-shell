# Verify report: chat-turn-input

Date: 2026-12-01. Checkout: `feat/chat-turn-input-4` on top of `feat/chat-turn-input-3` at 4ae91b01 (PR #905, stacked on #902, #901 and #900). Mode: hybrid (openspec files + feature document `odd/tasks/chat-turn-input.md`). Strict TDD: active (cargo test).

## Verdict

PASS. 0 CRITICAL, 0 WARNING, 3 SUGGESTION. Archive can proceed.

## Execution evidence

- Slices: PR1 #901 (queue, Up, Esc, turn-end delivery: b23b0179, 530f8f1d, e2c51ddc), PR2 #902 (local tool loop: b71d2b16, follow-up fixes 05dcc97e and e6f962b2), PR3 #905 (claude wired turns: 17c07efe, 4ae91b01). The proposal is PR #900.
- Independent verifiers: PASS for each slice. PR1 had one blocker (B1, queued text dropped when it returned to the composer), fixed in 530f8f1d and rechecked with its regression tests.
- Native reviews: PR2 review-0ced1b153f0235d5 (risk, resilience, reliability) approved and acknowledged; PR3 review-0a3bb89d90a492d0 (resilience, reliability) approved and acknowledged.
- `cargo test --locked --lib`: 12645 passed, 0 failed, 3 ignored on the PR4 head (whole chain); `cargo test --locked --test '*' --bins`: all pass. `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`: clean.
- Live check of PR3 with a real claude 2.1.333 (model haiku, isolated lazarobox HOME, `[ai.tools] write = true`): PASS (feature document, Log L15). A note queued while claude was thinking was delivered at the `propose_batch` pause and answered in the same turn; a note taken back with Up before the pause was never sent; a note queued during the final answer went as the next turn; the note delivered in the turn stayed in the history of a later turn. Not provoked live: a note written but never echoed (covered by an automated test).
- Tasks: 0.1, 1.1-1.5, 2.1-2.4, 3.1-3.3 checked by the slices; 4.1 and 4.2 checked by PR4 (this archive).
- TDD: each behaviour has a dedicated named test written RED first (PR1: 9 RED; PR2: 16 RED).

## Spec to test matrix

chat-pane delta:
- Composer, Send while streaming is queued: app_tests/chat_queue.rs `a_send_while_streaming_is_queued`, `a_blank_send_while_streaming_queues_nothing`, `a_queued_text_is_drawn_as_a_queued_line_after_the_entries`, `the_state_send_still_refuses_while_streaming`.
- Turn input queue: chat_queue.rs `the_turn_end_sends_the_queued_text_as_the_next_turn`, `two_queued_texts_go_as_one_message`, `a_turn_that_failed_still_sends_the_queued_text`, `a_draft_typed_after_queueing_survives_the_delivery`, `esc_and_ctrl_c_return_the_queue_to_the_composer`, `esc_puts_the_queue_before_a_draft_in_the_composer`, `a_queue_that_would_not_fit_the_message_box_refuses_and_keeps_the_text`, `esc_keeps_a_queue_that_does_not_fit_beside_the_draft`, `esc_returns_a_queue_that_exactly_fits`, `queueing_while_a_turn_runs_hands_the_turn_the_whole_queue`, `a_taken_note_leaves_the_queue_and_shows_as_a_user_message_before_the_answer`, `a_note_taken_from_part_of_the_queue_leaves_the_rest_for_the_turn_end`, `a_taken_note_is_stored_before_the_answer`; core chat tests `a_note_stays_in_later_history_joined_to_its_question`, `a_question_with_a_note_that_nobody_answered_is_not_sent_again`, `the_summary_history_joins_a_note_to_its_question`, `a_note_taken_while_streaming_goes_before_the_answer_and_leaves_the_queue`, `a_note_taken_before_any_answer_text_goes_last`.

modal-input delta (Chat pane input): chat_queue.rs `up_takes_the_newest_queued_text_back_into_an_empty_composer`, `a_taken_back_text_cleared_from_the_composer_is_dropped`, `up_on_an_idle_chat_changes_nothing`, `up_hands_the_turn_what_is_left_of_the_queue`, `an_idle_send_still_goes_at_once`.

chat-engines delta:
- Queued text of a running turn: runtime/chat/tests.rs `a_snapshot_reaches_its_running_turn_and_a_stale_one_is_dropped`, `cancel_and_a_background_run_drop_the_slot_with_the_turn`; core chat tests `the_queue_snapshot_changes_with_the_queue_of_the_running_turn`, `the_snapshot_counts_the_notes_the_app_saw_taken`.
- Queued notes in the local tool loop: runtime/chat/ollama_tests.rs `a_note_queued_during_a_round_goes_as_a_user_message_after_its_tool_results`, `a_note_whose_request_fails_is_not_reported_taken`, `the_same_text_queued_again_after_the_app_saw_it_taken_goes_again`, `a_snapshot_with_a_delivered_note_in_front_sends_only_the_new_text`, `a_stale_snapshot_leaves_the_request_after_the_round_unchanged`, `a_turn_with_no_further_round_never_takes_the_note`; llamacpp_tests.rs `a_queued_note_follows_the_tool_message_on_the_openai_wire`.
- Queued notes in a wired claude turn: core/ai/chat/adapters/tests.rs `a_wired_claude_turn_reads_stream_json_input_and_a_text_one_does_not`, `a_conversation_with_several_lines_is_one_claude_user_message` and the claude flag-version table (`--input-format` 1.0.0, `--replay-user-messages` 2.1.19, both under `CLAUDE_MIN_VERSION`); core/ai/chat/claude tests `a_user_line_is_the_stream_json_input_claude_reads`, `a_wired_claude_pauses_from_a_tool_call_start_to_its_result`, `parallel_calls_keep_the_pause_until_every_result_is_back`, `a_sub_agents_tool_call_is_no_pause_of_the_chat`; runtime/chat/cli/tests.rs `a_note_queued_at_claudes_pause_is_written_then_and_said_taken_after_the_answer`, `a_note_taken_back_before_claudes_pause_is_never_written`, `a_note_queued_during_the_final_answer_is_never_written_and_stays_queued`, `a_note_claude_never_took_is_not_said_taken_and_the_process_stops_at_once`, `a_note_taken_in_a_turn_that_fails_is_not_said_taken`, `a_turn_with_nothing_queued_writes_only_the_conversation`.
- CLI adapters are text-only (stdin exception): cli/tests.rs `a_text_only_claude_turn_gets_no_note_and_its_stdin_closes_at_once`, `a_claude_turn_that_falls_back_to_text_gets_the_plain_transcript`; the existing No shell, no stdin tests are unchanged.
- README and CHANGELOG [manual]: the chat key table of README.md and README.es.md holds the same `Enter`, `↑` and `Esc` / `Ctrl+C` rows; `queue full: wait for the answer or press Esc` matches `QUEUE_FULL` in `src/app/chat.rs`. The README tests that read both files (`the_readme_states_llamacpp_tools_and_their_template_requirement`, `the_run_verbs_are_the_same_in_the_hint_and_the_readmes`) pass.

## Issues

CRITICAL: none.

WARNING: none.

SUGGESTION:
1. The echo of a note is matched by exact text (`Live::echoed`). A claude that rewrites a user message before echoing it would leave the note untaken, which falls back to the stop-at-once path and keeps the text queued (native review advisory, PR3).
2. A note written at a pause that closes just before the write (stale pause) is handled by the same stop-at-once fallback; no live run provoked it (native review advisory, PR3).
3. A review screen takes the keys, so a note cannot be typed while an approval is open (Log L15). This is the proposal's Out scope, not a defect; worth a note if users ask.

## Archive

Can proceed. Delta specs (chat-pane, chat-engines, modal-input) are ready to merge into the main specs.
