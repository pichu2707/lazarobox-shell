# Tasks: Agent overview (#493)

## Review Workload Forecast

| Slice | Est. production lines | Budget risk |
|-------|-----------------------|-------------|
| S1a core + snapshot + clock | ~200 | Low |
| S1b wiring + app + popup | ~240 | Medium |
| S2 y/n from panel | ~160 | Low |
| S3 alerts (+ bell mode, separable) | ~150 (+~30 bell) | Low |

| Field | Value |
|-------|-------|
| Estimated production lines | 750 total, 150-240 per PR (tests, snapshots, docs excluded) |
| 400-line budget risk | Medium overall, Low per PR |
| Chained PRs recommended | Yes (S1a, S1b, S2, S3) |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: Medium

Dead-code note: `lib.rs` declares `pub mod core`, and the crate has no `dead_code` allow or `[lints]`. Items that are `pub` and reachable from a `pub mod` chain raise no `dead_code` in a lib crate, so S1a needs no `#[cfg(test)]` or allow. Task 1.1 verifies this with clippy before any code is written.

### Suggested Work Units

| Unit | Goal | PR | Notes |
|------|------|----|-------|
| 1 | Pure core, snapshot, clock | PR 1 (S1a) | base main; tests + docs stub none (no user-visible change) |
| 2 | Overlay, /agents, Ctrl+Space A, jump | PR 2 (S1b) | base main after PR 1 merges; README x2 + CHANGELOG |
| 3 | y/n, stale guard, full-view refusal | PR 3 (S2) | after PR 2; README x2 + CHANGELOG |
| 4 | Alerts, grouping, `bell` split, bell-mode alerts | PR 4 (S3) | after PR 3; task 4.7 deferrable |

## S1a: Core (PR 1)

- [x] 1.1 Verify: add `pub mod agents;` in `src/core/ai/mod.rs` with a stub pub item; run `cargo clippy --all-targets -- -D warnings`; no dead_code. If it fails, mark items `pub` or use them in tests only.
- [x] 1.2 RED `src/core/ai/agents.rs` tests: `state_labels_cover_seven_states`, `only_waiting_has_mark`, `order_waiting_working_rest`, `order_stable_across_clocks`, `order_ties_by_tab_pane_worker`.
- [x] 1.3 GREEN: `AgentKey`, `AgentState` (+label), `AgentSnap`, `AgentRow`, `order`.
- [x] 1.4 RED: `clock_elapsed_75s_reads_1m15s`, `clock_never_goes_backwards`, `clock_resets_on_state_change`, `clock_emits_transition_once`, `clock_drops_vanished_keys`.
- [x] 1.5 GREEN: `AgentClock::observe(&[(AgentKey, AgentState)], now) -> Vec<Transition>` and `since`.
- [x] 1.6 RED `fit_line` tests: `fit_80_cuts_folder_then_model_then_engine`, `fit_keeps_state_mark_tabpane_elapsed`, `fit_140_cuts_nothing`, `fit_ends_with_ellipsis`, `fit_width_1_no_panic`, `fit_sanitizes_text`.
- [x] 1.7 GREEN: `fit_line(row, now, width)`.
- [x] 1.8 RED `src/core/ai/chat/state_tests.rs`: `snapshot_streaming_working_no_content` (`secret-token`, `draft`), `snapshot_pending_approval_waiting`, `snapshot_idle_failed_from_turn_failure`, `snapshot_is_pure_and_equal_twice`, `snapshot_worker_end_states`, `snapshot_only_orch_run_workers`, `snapshot_refused_is_failed`, `snapshot_orch_alert_waiting`.
- [x] 1.9 GREEN: `ChatState::agent_snapshot(&self) -> Vec<AgentSnap>` in `src/core/ai/chat/mod.rs` (state mapping per design).
- [x] 1.10 Run `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. No docs (not user-visible).

## S1b: Wiring, app, popup (PR 2)

- [x] 2.1 RED `src/core/ai/chat/folder_tests.rs`: `parse_agents_exact`, `parse_agents_args_refused`, `parse_double_slash_escapes`, `parse_agents_case_sensitive`; app level in `src/app/app_tests/agents.rs`: `a_double_slash_agents_sends_the_message_not_the_panel`, `the_opening_is_not_stored_and_not_in_later_request_history`.
- [x] 2.2 GREEN: `Command::Agents`/`AgentsArgs` in `chat/folder.rs`; dispatch in `src/app/chat.rs`.
- [x] 2.3 RED `src/core/prefix.rs` tests: `prefix_a_upper_leaf_valid`, `prefix_a_lower_still_approval`, `root_hint_unchanged_80_cols`.
- [x] 2.4 GREEN: `unhinted(act('A', "agents", ShowAgents))`.
- [x] 2.5 RED `src/app/app_tests/agents.rs`: `open_from_composer_no_message_no_chatsend`, `open_during_stream_and_pending_approval`, `open_from_prefix_no_writepty`, `ctrl_space_a_opens_the_overview_from_a_chat_showing_the_conversation_list`, `a_in_group_copy_resize_does_nothing`, `close_restores_focus`, `rows_across_tabs_and_workers`, `only_lazarobox_agents`, `rows_hold_no_content`, `empty_panel_line`, `row_disappears_on_pane_close`.
- [x] 2.6 RED keys: `up_down_clamp_no_wrap`, `jk_act_like_arrows`, `enter_jumps_chat_other_tab`, `enter_jumps_worker_opens_transcript`, `enter_vanished_target_notice`, `held_enter_jumps_once`, `unbound_key_notice_lists_keys`, `empty_panel_keys_notice`, `ctrl_space_notice_no_prefix`, `paste_dropped`, `wheel_ignored`, `repeat_rules`, `esc_no_leak_to_terminal`, `no_config_or_store_change`.
- [x] 2.7 GREEN: `InputMode::Agents` ("AGENTS") in `src/app.rs`, `src/ui/theme.rs`; field `agents: Option<AgentPanel>`; `ShowAgents`; clock observe at end of `App::update` (not Pty/Mouse/AnimTick); `src/app/agents.rs` (open, rows, keys, jump, notices).
- [x] 2.8 RED/GREEN render `src/ui/components/agents.rs` (model on `link_list.rs`), draw in `src/ui/mod.rs`: insta `agents_80x24`, `agents_140x30`, `agents_tiny_1x1_to_10x2_no_panic`, `agents_empty`.
- [x] 2.9 Docs: `README.md` + `README.es.md` (same sections) and CHANGELOG `[Unreleased]`. Run fmt, clippy, test.

## S2: Answer from panel (PR 3)

- [x] 3.1 RED `chat/approval.rs` tests: `full_view_default_unset`, `needs_full_view_kinds` (Batch, Commit, Screen, Folder, GithubGrant, ToolGrant, DriveGrant, Panes), and in `src/app/app_tests/agents.rs` `a_full_view_kind_keeps_its_chat_prompt_unchanged`.
- [x] 3.2 GREEN: `ApprovalAsk::needs_full_view()` (kind-derived, no settable flag); `AskRef { id, full_view }` in snapshot (`snapshot_ask_flag_reaches`).
- [x] 3.3 RED app tests: `y_approves_ordinary_armed`, `n_denies`, `not_armed_notice`, `y_on_non_waiting_notice`, `full_view_refuses_y_and_n`, `queued_behind_other_ask_notice`, `prompt_notice_refuses`, `stale_ask_changed_notice`, `held_y_answers_once`, `capital_Y_never_approves`, `s1_y_notice_answer_in_chat`, `jump_then_answer_in_chat`, `notices_hold_no_content`.
- [x] 3.4 GREEN: y/n guards, drawn-id `Cell<Option<(PaneId,u64)>>`, `on_approval_key(pane, key, false)` visibility in `src/app/agents.rs`, `src/app/run.rs`.
- [x] 3.5 RED/GREEN render: insta `ask_line_under_selected_waiting`, `no_yn_hint_for_full_view`; summary from `App::approval_prompt`.
- [x] 3.6 Docs: README x2 + CHANGELOG. Run fmt, clippy, test.

## S3: Alerts (PR 4)

- [x] 4.1 RED `chat/notify.rs` tests: `alert_for_wait_fail_done`, `no_alert_cancel_timeout_cancelled`, `watched_pane_no_alert`, `window_blurred_alerts`, `notify_off_no_alert`, `alert_body_fixed_no_content`, `failure_not_doubled_with_turn_end`.
- [x] 4.2 GREEN: `Alert`, `alert_for(Transition)`, `alert_body`.
- [x] 4.3 RED `AlertGroup` (injected clock): `three_finishes_one_notice_count_3`, `one_finish_single_text`, `windows_10s_apart_two_notices`, `watched_finish_not_counted`, `wait_alert_not_delayed`.
- [x] 4.4 GREEN: `AlertGroup` (5 s); emit after observe in `src/app.rs`; flush on `MemoryTick`; `memory_waiting` counts open group (`src/app/context.rs`).
- [x] 4.5 RED app tests: `several_alerts_one_tick_none_lost`, `urgent_alerts_of_one_update_fold_with_none_lost` (urgent alerts of one update fold into one `N agents need you` notice, deduplicated per pane and kind; a due group notice stays apart), `redraw_open_overview_no_realert`, `alert_then_overview_agrees`.
- [x] 4.6 RED/GREEN `Effect::Notify.bell: bool` (`src/app.rs`, `src/runtime.rs`): `a_notify_effect_rings_at_once_only_in_auto_and_always_hands_off_the_send` (turn-end notice, `bell: true`), `an_approval_in_an_unwatched_chat_alerts_once` and `a_worker_failure_alerts_at_once_without_bell` (alerts, `bell: false`), `runtime_rings_only_when_bell`, `auto_desktop_alert_no_bel`.
- [x] 4.7 (Deferrable, last) bell-mode alerts per owner decision: RED `bell_mode_agent_alert_rings`, `bell_mode_grouped_one_bell`, `off_mode_silent`; GREEN in `src/app.rs`/`runtime.rs`. If it complicates S3, defer as a follow-up change.
- [x] 4.8 Docs: README x2 + CHANGELOG. Run fmt, clippy, test. Manual live check (`run-lazarobox` skill, stub engine). Live check partial: no scripted engine can reach an approval or a worker on this machine (ollama and llama.cpp ports 11434/8080 are taken by the owner's own servers); only the panel open path was driven. The alerts are covered by app tests.
