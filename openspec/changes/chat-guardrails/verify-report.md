# Verify report: chat-guardrails (#911), S4 (PR #954)

Change: chat-guardrails. Mode: hybrid, Strict TDD. Code: tip of feat/chat-guardrails-s4 (f745b735), S1-S3 already in main.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 6 WARNING, 4 SUGGESTION)

## Evidence
- cargo test (CARGO_INCREMENTAL=0): exit 0, 13448 passed, 0 failed, 3 ignored (lib) plus the smaller binaries/doctests all ok.
- cargo clippy --all-targets -- -D warnings: clean. cargo fmt --check: clean. rm -rf target done. Worktree status clean before this report.
- Tasks: S1.1-S4.11 all [x] (70 of 70); no unchecked task. S4.11 records a skipped real `*-cloud` run (needs an account) and an unreachable live reset line (covered by S2.10 app tests): accepted deviations.
- Strict TDD: apply-progress records RED (E0061, then 7 tests failing with the spans loop disabled) then GREEN. Test-per-requirement evidence below.

## Owner rules
- Vault never on disk/DB/engram/notes/logs: PASS. `Vault` has no Serialize/derive but Default, Debug prints a count only; no logging in guard/*.rs; test `nothing_a_guard_prints_or_sends_holds_a_value` (guard_tests.rs); S4 refuses a cloud `memory_note` holding a known placeholder (`a_note_with_a_known_placeholder_is_refused_with_an_error_and_a_notice`).
- Local engines byte-identical: PASS. `a_local_turn_comes_back_byte_identical_with_nothing_to_report`, `a_local_turn_is_byte_identical_and_says_nothing`, `a_local_turn_in_a_pane_with_a_full_vault_is_not_restored`, `a_local_worker_turn_is_not_restored`, `a_local_command_keeps_the_literal_placeholder_and_restores_nothing`, `a_note_queued_during_a_local_turn_goes_as_written`.
- Never fail silently: PASS. Note refusal, write refusal, full-table notice (`a_full_vault_says_so_once_per_pane`, `the_report_says_once_that_the_vault_is_full`) all surface a System line or tool error.
- README.md / README.es.md parity: PASS. Both change +3/-2 lines, same bullets in the same order, identical placeholders/keys/quoted texts. CHANGELOG: only inside [Unreleased] (hunk at line 17, section spans 11-25).

## Spec compliance matrix (scenario -> covering passing test)
chat-guardrails
- Cloud engine guarded / Every adapter covered: `a_cloud_turn_sends_no_secret_and_says_so_once`, `a_cloud_turn_masks_the_system_prompt_the_memory_and_every_message` (COVERED)
- Ollama cloud counts: `a_model_the_daemon_lists_as_remote_is_masked_under_a_local_name` + is_cloud table (COVERED)
- Local exempt: see owner rules (COVERED)
- Secret in history and memory: egress test above + `a_memory_block_from_an_engram_reply_is_masked_and_keeps_its_frame` (COVERED)
- Notice once / Not re-reported / Never restored: `a_cloud_turn_sends_no_secret_and_says_so_once`, `no_cloud_notice_when_the_secret_is_only_in_the_history`, `only_the_last_user_message_counts_as_new`, restore.rs `[REDACTED]` untouched test (COVERED)
- Key/prefix lists (3 scenarios): redact.rs tests S1.1 (COVERED)
- Email masked with notice: `personal_data_becomes_numbered_placeholders_the_same_for_the_same_value`, `personal_of` runtime test (COVERED)
- Numbering by first appearance: same test (COVERED)
- Same value same placeholder: COVERED only for same spelling (see W1)
- Byte-stable history: `a_shared_history_prefix_is_byte_identical_across_two_turns` (COVERED)
- Idempotent: `guarding_personal_data_twice_equals_guarding_once` (COVERED)
- Nothing persisted: `nothing_a_guard_prints_or_sends_holds_a_value` (COVERED)
- Split across deltas / ends mid-placeholder / unknown: `a_placeholder_split_at_every_byte_offset_is_restored`, `a_placeholder_cut_by_the_end_of_the_stream_stays_literal`, `a_placeholder_split_across_deltas_shows_the_real_email_on_a_cloud_turn` (COVERED)
- Reasoning restored: `answer_and_reasoning_are_separate_streams`, `events_are_restored_...` (COVERED)
- DB holds the original: no dedicated test; chat_store untouched by the diff, restore is at ingress (UNCOVERED by name, see S1)
- Old rows untouched: UNCOVERED by name (no DB code touched; see S1)
- Resume: `a_resumed_session_is_numbered_again_by_first_appearance_on_a_cloud_turn` (COVERED)
- Edit writes the real value / Command forces approval / Unchanged args: `an_edit_with_a_placeholder_matches_the_real_value_and_asks_nothing_more`, `a_command_in_a_pane_with_restored_data_asks_and_shows_the_real_value`, `a_call_without_a_placeholder_reports_nothing_restored` (COVERED)
- MCP result masked: secret part `a_cloud_turn_masks_a_secret_in_a_server_result_and_a_local_turn_does_not`; email part only via built-in git result tests (PARTIAL, see S2)
- Goal masked / Shared numbering (orchestra): `the_goal_of_a_cloud_worker_is_masked_with_the_vault_of_the_chat_and_its_report_restored`, `a_worker_turn_is_restored_before_the_transcript_and_the_report` (COVERED)
- Summary restored: `a_summary_run_on_a_cloud_engine_carries_no_secret`, `a_compaction_run_...` cover egress; restore of the stored result relies on `a_background_run_is_restored_too` (PARTIAL, see S3)
- README pair: manual parity check (COVERED)
Other delta specs (chat-engines, chat-history, agent-tools, agent-orchestrator, mcp-servers) map onto the scenarios above; "Local-only mode: guard not invoked" has no dedicated guard test (the refusal is older code) (SUGGESTION S4).

## Design/behaviour drift from S4 review fixes (all WARNING; spec text to amend)
W1. specs/chat-guardrails/spec.md, Requirement "Vault is deterministic, idempotent and RAM-only [S2]": replace "The vault key MUST be the normalised value: lower-case email, phone and card digits only, IBAN upper-case without spaces. The same value MUST always get the same placeholder in the session." with "The vault key MUST be the exact spelling of the value as written. The same spelling MUST always get the same placeholder in the session; another spelling of the same value (`Ana@Example.com` vs `ana@example.com`, a phone with and without spaces) MUST get its own placeholder, so a restore gives back exactly what was written." Scenario "Same value, same placeholder" must change to: GIVEN `ana@example.com` in turn 1 and turn 3 THEN both are `[EMAIL_1]`; add scenario "Another spelling": `Ana@Example.com` becomes `[EMAIL_2]` (test `another_spelling_of_the_same_address_gets_its_own_placeholder`, `every_spelling_restores_to_exactly_itself`). Also tasks.md S2.2 ("normalisation ... first-seen spelling restored") and S4.1 ("`Ana@Example.com` and `ana@example.com` share `[EMAIL_1]`").
W2. Requirement "Ingress restore [S2]": add "Restoring MUST happen on cloud turns only; a turn on a local engine, even in a pane whose vault holds entries, MUST pass through unrestored." Same sentence for "Tool arguments are restored for local execution [S3]" ("Placeholders in a tool call's arguments MUST be restored ... on cloud turns only") and in agent-tools delta. Test: `a_local_turn_in_a_pane_with_a_full_vault_is_not_restored`, `a_local_turn_writes_the_literal_placeholder_even_with_a_full_vault`.
W3. Requirement "Stated limits [S1]", sentence "Memory notes and digest keep their one-way masks; the vault is never written there." append: "A `memory_note` saved on a cloud turn that holds a placeholder of the pane's vault MUST be refused with a tool error and a System line (`memory note refused: it holds a personal data placeholder ([EMAIL_1]) that means nothing in another conversation; write the note without personal data`)." Test `a_note_with_a_known_placeholder_is_refused_with_an_error_and_a_notice`. (design says `MemoryNote` not restored; S3.12 consistent.)
W4. Requirement "Vault is deterministic ... [S2]": add the cap and notice: "The vault MUST hold at most 4096 values; later items MUST be masked one way (`[EMAIL]`, no number) and the chat MUST say once per pane `personal data placeholders are full for this conversation: further items are masked one way and cannot be restored`." (Cap is only in tasks S2.2; the notice is new in S4.) Tests `the_report_says_once_that_the_vault_is_full`, `a_full_vault_says_so_once_per_pane`, `past_the_cap_a_new_value_gets_the_one_way_label`.
W5. Requirement "History keeps originals; no backfill; resume re-masks [S2]", scenario "Old rows untouched": amend THEN to "nothing is reported at start" and add to "Resume": the items replaced are reported on the first cloud turn after the resume (they are new in the new vault). This is S4 apply deviation 1, still undocumented in the spec.
W6. Requirement "Personal data uses reversible placeholders [S2]" / the "Email masked with notice" and "Numbering" scenarios: no change needed, but the S2 requirement still lists `[ID_1]` etc. while the README names DNI, NIE, SSN; no test names the ID kind end to end in egress (low risk, `spans` is tested in pii.rs).
Also: the spec requirement "Stated limits" lists three limits, README keeps them (names/addresses/free text, CLI tools, one-way secrets): OK.

## Design coherence
E1/E2/E3 sites, `GUARD` task-local, shared `SessionGuard`, `Effect::ResetGuard`, `Guarded` newtype: all as designed. Worker side needs no new code since workers run in the coordinator pane's GUARD: matches design. Deviation: two git tests updated to expect `<[EMAIL_1]>` (E2), correct per spec.

## SUGGESTION
S1. Add a test that a cloud turn with a placeholder leaves the stored DB row with the original (`chat_store` write path) and that opening an existing DB changes no row; today it holds only by construction.
S2. Add an MCP (`external_tests.rs`) test with an email in a server result going back as `[EMAIL_1]` on cloud and unchanged on local (spec scenarios "MCP result masked", "Cloud", "Local").
S3. Add an explicit test that the summary/compaction result is stored restored (spec "Summary restored", tasks S2.6/S4.6); currently inferred from `a_background_run_is_restored_too`.
S4. Add a test for "Local-only mode refuses cloud and the guard is not invoked" (chat-engines delta).

## Result
0 CRITICAL, 6 WARNING (spec drift W1-W5 plus W6 note), 4 SUGGESTION. Next: amend the specs/tasks (W1-W5), then sdd-archive.

## Resolution

- W1-W5: the specs (chat-guardrails, agent-tools delta), tasks.md (S2.2, S4.1, S4.5) and design.md (Vault, Risks, test table) now state the shipped rules: exact-spelling vault keys with an "Another spelling" scenario; restore on cloud turns only; a cloud `memory_note` holding a known placeholder is refused (tool error plus `memory note refused: ...` line); the 4096 cap with one-way labels past it and the once-per-pane full notice; "nothing reported" means at app start, and items replaced after a resume are reported on the first cloud turn.
- W6: test `an_id_is_masked_on_egress_and_restored_on_ingress_on_a_cloud_turn` (adapter_tests.rs): a DNI goes out as `[ID_1]` and a split `[ID_1]` in the answer comes back as the real value. Passed at once: regression guard (no production change).
- S1: `a_cloud_conversation_stores_the_original_text_and_the_restored_answer` (app_tests/chat_guard.rs) and `reopening_leaves_rows_with_personal_data_byte_for_byte` (chat_store/tests.rs). Both passed at once: regression guards.
- S2: `a_cloud_turn_masks_an_email_in_a_server_result_and_a_local_turn_does_not` (host/external_tests.rs). Passed at once: regression guard.
- S3: `a_summary_run_on_a_cloud_engine_is_stored_restored` (adapter_tests.rs): the summary draft holds the real address. Passed at once: regression guard. The compaction path is covered by `a_background_run_is_restored_too`.
- S4 (local-only mode refuses cloud, guard not invoked): not added; it was not in scope for this round. The refusal is older code.
- No production code changed; no test revealed a bug.
