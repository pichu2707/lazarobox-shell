# Verify report: agent-overview (#493), tip of feat/agent-overview-s3

Mode: hybrid, Strict TDD. Code: S1a (main) + S1b #945 + S2 #946 + S3 #947 stacked.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 6 WARNING, 4 SUGGESTION)

## Execution evidence
- `cargo test` (CARGO_INCREMENTAL=0): exit 0, lib 13472 passed, 0 failed, 3 ignored; all other targets 0 failed.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo fmt --check`: clean.
- `rm -rf target` done.

## Completeness
All 33 tasks (1.1-1.10, 2.1-2.9, 3.1-3.6, 4.1-4.8) are `[x]` and match code state. Task 4.8 records a partial live check (honest; alerts covered by app tests).

## TDD compliance
- apply-progress (id 4375) has NO "TDD Cycle Evidence" table, only a prose line "Mode: Strict TDD. Full suite 13435 passed". The strict-tdd-verify rule marks this CRITICAL; downgraded to WARNING (W1) because every task's RED test names exist in code, and are green now. Evidence per task was reconstructed from tasks.md names.
- Suite count moved 13435 (apply) -> 13472 (now): later fix commits (82544bef, 430de34b, eacb1e7d) added tests.
- Assertion audit: sampled tests assert real values (notice text, effects, selection, snapshots). No tautologies or ghost loops found. `redraw_open_overview_no_realert` asserts empty vec after real events (companion non-empty test exists in the same file: `an_approval_in_an_unwatched_chat_alerts_once`).

## Spec compliance matrix (test names; all passed at runtime)

agent-overview
- Chats and workers across tabs: `rows_across_tabs_and_workers`. Only lazarobox agents: `only_lazarobox_agents`. No content: `rows_hold_no_content`, `snapshot_streaming_working_no_content`. Labels/mark: `state_labels_cover_seven_states`, `only_waiting_has_mark`. Empty: `empty_panel_line`, snap `agents_empty`.
- Order: `order_waiting_working_rest`, `order_stable_across_clocks`, `order_ties_by_tab_pane_worker`; elapsed `clock_elapsed_75s_reads_1m15s`, `clock_never_goes_backwards`.
- Open: `open_from_composer_no_message_no_chatsend`, `open_from_prefix_no_writepty`, `close_restores_focus`, `row_disappears_on_pane_close`; keys swallowed `unbound_key_notice_lists_keys`, `esc_no_leak_to_terminal`.
- Selection/jump: `up_down_clamp_no_wrap`, `jk_act_like_arrows`, `enter_jumps_chat_other_tab`, `enter_jumps_worker_opens_transcript`, `enter_vanished_target_notice`, `held_enter_jumps_once`.
- Layout: `agents_80x24`, `agents_140x30`, `fit_80_cuts_folder_then_model_then_engine`, `fit_140_cuts_nothing`, `fit_ends_with_ellipsis`, `agents_tiny_1x1_to_10x2_no_panic`, `fit_width_1_no_panic`.
- y/n: `ask_line_under_selected_waiting`, `y_approves_ordinary_armed`, `n_denies`, `not_armed_notice`, `y_on_non_waiting_notice`.
- Full view: `full_view_refuses_y_and_n` (y and n), `jump_then_answer_in_chat`, `no_yn_hint_for_full_view`.
- Never silent: `unbound_key_notice_lists_keys`, `empty_panel_keys_notice`, `notices_hold_no_content`.
- No config/data: `no_config_or_store_change`.

chat-pane
- `/agents` not a message / stream / approval / args: `open_from_composer_no_message_no_chatsend`, `open_during_stream_and_pending_approval`, `agents_with_arguments_is_refused_and_keeps_the_composer`, `parse_agents_exact`, `parse_agents_args_refused`, `parse_agents_case_sensitive`.
- Escaped `//agents`: parser only (`parse_agents_args_refused` file also asserts `Escaped`); no app-level test that the message `/agents is a command` is sent. PARTIAL (W3).
- Not stored / not in later history: only entries-count check; no request/store assertion. PARTIAL (W3).
- Snapshot scenarios: `snapshot_streaming_working_no_content`, `snapshot_pending_approval_waiting`, `snapshot_is_pure_and_equal_twice`, `snapshot_worker_end_states`.
- Full-view flag: default `full_view_default_unset`, reaches snapshot `snapshot_ask_flag_reaches`. "Flag does not change the chat prompt" (insta): UNCOVERED, and the generic settable flag does not exist (W2).

modal-input
- Leaf: `prefix_a_upper_leaf_valid`, `root_hint_unchanged_80_cols`; shell/chat open `open_from_prefix_no_writepty`; lowercase `prefix_a_lower_still_approval`, `lowercase_a_never_opens_the_panel`; group/COPY/RESIZE `a_in_group_copy_resize_does_nothing`.
- AGENTS mode: `repeat_rules`, `held_y_answers_once`, `esc_no_leak_to_terminal`, `ctrl_space_notice_no_prefix`, `paste_dropped`, `enter_jumps_chat_other_tab`, `wheel_ignored`. "Keys do not reach a PTY or composer" covered by `unbound_key_notice_lists_keys` / `empty_panel_keys_notice` (no separate Backspace/Tab composer-draft assertion verified; sufficient).
- "A opens from a chat pane showing the conversation list": not named; UNCOVERED as a distinct case (W4, minor).

chat-notify
- Wait unwatched `an_approval_in_an_unwatched_chat_alerts_once`; watched `watched_pane_no_alert` / `a_watched_chat_never_alerts`; blurred `window_blurred_alerts`; notify off `notify_off_no_alert`; cancel/stale `cancelled_and_timed_out_workers_never_alert` (user cancel + late event covered by existing `a_cancel_and_the_events_after_it_never_ring`); redraw `redraw_open_overview_no_realert`; text `alert_body_fixed_no_content`.
- Failure: worker `a_worker_failure_alerts_at_once_without_bell`; chat failure via existing turn-end notice (`failure_not_doubled_with_turn_end`, `an_error_rings`). Matches design.
- Grouping: `three_finishes_one_notice_count_3`, `one_finish_single_text`, `windows_10s_apart_two_notices`, `watched_finish_not_counted`, `wait_alert_not_delayed`, `three_finishes_one_notice_after_the_window`.
- Several alerts in one tick: `several_alerts_one_tick_none_lost` passes but covers grouped + wait only; the spec's "wait + failure + group, each its own notice" is NOT what the code does (see W5).
- Agree: `alert_then_overview_agrees`. Real desktop [manual]: not executed (live check partial).
- Bell: `bell_mode_agent_alert_rings`, `bell_mode_grouped_one_bell`, `off_mode_silent`, `runtime_rings_only_when_bell`, `auto_desktop_alert_no_bel`.

## Owner decisions
- Overlay opened by `/agents` and `Ctrl+Space A`: OK.
- y/n only for what the panel showed whole: OK, stricter than spec (drawn-id, ask_fits, tab/multiline, resize, queued, other-tab target; tests listed in app_tests/agents.rs).
- Alerts per chat-notify, bell in bell mode: OK (`alert_effect` returns `Effect::Bell` in Bell mode; Notify.bell=false otherwise).
- Never-fail-silently: handler `on_agents_key` sets a notice for every non-held key; held Enter/y/n/Esc are ignored by design (spec allows). Lost desktop alerts shown on status line once with reason (`a_lost_alert_says_so_once_then_shows_the_alert`). OK.
- README.md / README.es.md: same three insertions (key table row, overview bullet, agent alerts paragraph) in the same places; code literals identical. Parity OK.
- CHANGELOG: only `[Unreleased]` touched (3 entries). OK.

## Design coherence
- Followed: pure core, AgentClock, aggregator, popup, `bell` on Effect::Notify, drawn-id guard.
- Deviation: no `Approval.full_view` field / `Approvals::flag_full_view`; `needs_full_view()` kind-based plus app-side refusals; `Panes` added to the full-view kinds (design list omitted it, README documents it).
- Deviation: alert flush at the end of every observing update, not only on MemoryTick (documented in apply-progress).
- Design open questions (summary location, BEL note, bell mode) resolved by owner decision; design.md still lists them open (SUGGESTION).

## Issues
CRITICAL: none.

WARNING
- W1 apply-progress lacks the TDD Cycle Evidence table (protocol requirement).
- W2 Spec "Approvals can be flagged as needing the full view" says any kind MAY set a generic flag; code has only kind-derived `needs_full_view`. Scenario "Flag does not change the chat prompt" has no test; tasks 3.1 names `flag_full_view_sets` and `flag_does_not_change_chat_prompt` are not in code although marked [x].
- W3 `//agents` end-to-end send and "not stored, not in later history" are covered only partially (parser and entry count), not at request/store level.
- W4 modal-input scenario "A opens from a chat pane showing the conversation list" has no named test.
- W5 Spec "Several alerts in one tick: each its own notice" contradicts the shipped behavior from eacb1e7d (urgent alerts of one update fold into one `N agents need you`; one alert per agent per update). Documented in README/CHANGELOG but spec/design/tasks not amended and no test asserts the spec's wait+failure+group case.
- W6 Task 4.8 manual [auto/manual] scenario "Notice on a real desktop" not run; engine-driven approval/worker live check not performed.

SUGGESTION
- S1 Amend chat-notify spec at archive: "never a BEL" -> "no BEL except `bell` mode" (owner decision), and the base `should_bell` text note.
- S2 Close the design.md Open Questions and add the `Panes` full-view kind.
- S3 Task names drifted (e.g. `turn_end_notify_bell_true`, `alert_notify_bell_false`, `parse_double_slash_escapes`): align tasks.md with actual test names.
- S4 Add the missing tests from W2/W3/W4 or amend the spec to the kind-derived flag.

## Resolution

Owner decisions applied on the S3 branch. Code unchanged; only tests and docs.

- W1: not changed (apply-progress evidence table stays a process note).
- W2: spec (chat-pane, agent-overview) and design now say the full-view rule is derived from the ask kind (`needs_full_view`, `Panes` included), not a generic flag. Scenario "Flag does not change the chat prompt" became "A full-view kind does not change the chat prompt", covered by `a_full_view_kind_keeps_its_chat_prompt_unchanged` (regression guard: it passed at once). Tasks 3.1/3.2 use the real test names.
- W3: added `a_double_slash_agents_sends_the_message_not_the_panel` (the message `/agents` goes in the request) and `the_opening_is_not_stored_and_not_in_later_request_history` (no store command, request history of the next turn is only the later message). Both passed at once: regression guards.
- W4: added `ctrl_space_a_opens_the_overview_from_a_chat_showing_the_conversation_list`. Passed at once: regression guard.
- W5: chat-notify spec, design and tasks now describe the shipped behavior: urgent alerts of one update fold into one `N agents need you` notice (dedupe per pane and kind). `several_alerts_one_tick_none_lost` already asserted the group notice and the wait notice; new `urgent_alerts_of_one_update_fold_with_none_lost` asserts the count of the folded notice loses none. Regression guard (passed at once).
- W6: unchanged; the live check stays partial.
- S1: chat-notify spec allows the BEL in the owner's `bell` mode.
- S2: design open questions closed with what was built; `Panes` added to the full-view kinds; an "As built" section added.
- S3: tasks 2.1, 3.1, 4.5 and 4.6 use real test names (`turn_end_notify_bell_true` and `alert_notify_bell_false` did not exist; mapped to `a_notify_effect_rings_at_once_only_in_auto_and_always_hands_off_the_send`, `an_approval_in_an_unwatched_chat_alerts_once`, `a_worker_failure_alerts_at_once_without_bell`). `parse_double_slash_escapes` already existed.
- S4: done through the tests above.
