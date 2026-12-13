# Verification Report: agent-profiles (#974 agent loadouts)

Mode: hybrid, Strict TDD. Base: main at a86bf878 (P1 #995, P2 #996, P4 #1001/#1002/#1006/#1009, P6 #1012/#1013, P3 #1015, P5 #1016/#1017).

## Completeness
| Item | Result |
|---|---|
| Tasks | 46/46 checked (P1 9, P2 6, P4 10, P6 8, P3 5+3.2a, P5 7); no unchecked task |
| Artifacts read | proposal, 6 spec deltas, design, tasks, apply-progress (engram #4470) |

## Execution evidence
| Command | Result |
|---|---|
| `cargo test` (all targets) | exit 0; integration binaries green (jail 26, mcp_shim 3, nesting_guard 2, sandbox_denials 12, version_stdin 1, watch 1) |
| `cargo test --lib` (re-run to read the count) | 14627 passed, 0 failed, 3 ignored; no flaky test failed |
| `cargo clippy --all-targets -- -D warnings` | clean |
| `cargo fmt --check` | clean |
| `tests/jail_macos_codex.rs` (macOS-only, read) | `ChatRequest` literal has `connectors: None`; claude/codex/gemini live tests too |

## TDD compliance (apply-progress)
- Evidence: apply-progress has per-slice RED lists (named failing tests, compile-RED where types were missing), mutants killed, and gates. No single "TDD Cycle Evidence" table, but each batch records RED then GREEN: 6/6 slices. (WARNING-level format gap only.)
- Test files exist and pass: loadout/tests.rs (35 tests), config/kits/tests.rs, config_append/kit/tests.rs, runtime/task_context.rs (11), runtime/chat/external_tests/connectors.rs, app_tests/loadout.rs (127 `#[test]`), core/tasks/{launch,tiles}.rs, core/tasks/store.rs, ui task_board.rs.
- Layers: unit and property (exhaustive 2^10 x 2^10), codec, app-level behavior over the real App, insta snapshots (view_80x24, view_80x10_no_panic, chat_tiles_80x24/140x30). No E2E tool in the stack; live checks were manual per slice (tasks 1.9, 2.6, 4.10, 6.8, 3.5, 5.6).
- Assertion quality: spot-checked, no tautologies or ghost loops found. Tests drive real answer/paste/send/egress flows (P5 review rewrite).
- Coverage tool: none detected (cargo llvm-cov not run); skipped, not a failure.

## Spec compliance matrix (passing run = whole lib suite green)
| Requirement | Scenarios | Evidence | Status |
|---|---|---|---|
| Loadout model | absent field, engine/model keys | loadout/tests.rs `absent_field_narrows_nothing`, `engine_model_keys_kept_ignored` | COMPLIANT |
| Effective set narrow-only | never wider (property), off family, reasons | `effective_subset_menu_and_loadout`, `loadout_names_off_family_out_menu`, `each_excluded_item_one_reason` | COMPLIANT |
| Re-evaluated per turn | menu off later, menu on later | app_tests/loadout.rs `menu_off_after_launch_wins`, `menu_on_after_launch_does_not_widen` | COMPLIANT |
| Connectors missing/disabled | unknown, disabled | runtime external_tests/connectors.rs `missing_notice_no_process`, `disabled_notice` | COMPLIANT |
| Names only in storage | no secret, unknown kept, reverted build, older build (manual) | store.rs `no_loadout_byte_identical`, `unknown_keys_in_loadout_kept`, `pre_p1_task_keys_fixture_keeps_loadout`; README/CHANGELOG state older versions ignore | COMPLIANT |
| Named loadouts config-only | missing refuses, fix by none, repo cannot add, removed later | `missing_named_loadout_refuses_launch...`, `fix_by_picking_none`, `removed_from_config_refuses_next_turn`; repo case: no repo reader exists (nothing to read), config test for repo kit absent by name | COMPLIANT (see W2) |
| Context files | inside jail, escape, non-regular/over cap, masked, injection, never stored | task_context.rs `file_inside_worktree_masked`, `symlink_escape_refused`, `directory_fifo_and_socket_refused`, `a_filler_token_is_masked`; app `injection_text_cannot_widen...`, `tasks_json_holds_path_only` | COMPLIANT (over-cap file is cut not refused, see W1) |
| Terminal not narrowed | picker notice, tile notice, nothing passed | launch.rs `terminal_row_says_not_applied_only_with_a_loadout`; app `the_terminal_row_says_the_loadout_is_not_applied`, `the_tile_of_a_terminal_agent_...`, `a_terminal_agent_is_asked_for_no_context` | COMPLIANT (picker/tile as text asserts, not insta, see S1) |
| Effective-set view | columns, small terminal | app_tests/loadout.rs snapshots view_80x24, view_80x10_no_panic | COMPLIANT |
| Never silent | each refusal, no content | app tests `refusal_notice_holds_no_task_text`, `connector_notices_hold_no_task_text`, notices test | COMPLIANT |
| agent-launch: picker choice | cycle, none, summary, small, cut first, reuse | launch.rs `p_walks_*`, `segment_text_ro_connector_files`, `segment_cut_order_keeps_p`; app `p_walks_none_saved_and_kits` | COMPLIANT |
| agent-launch: picker every time (modified) | p on terminal, unbound key lists p | app tests on terminal row notice | COMPLIANT |
| agent-launch: stored link | kind/time/loadout ref; terminal stores none | store.rs `launch_record_loadout_roundtrip`; app terminal launch tests | COMPLIANT |
| agent-tools: offered = effective | read-only, call removed family, no loadout = today, next turn, local-only | `workers_capped_by_loadout`, `write_refused_r_loadout`, `no_loadout_offers_what_the_menu_offers` | COMPLIANT |
| configuration: agent_kits | default, parsed, invalid skipped, duplicate, repo, save-as bytes, older build | kits/tests.rs (`kit_duplicate...`, `kit_unknown_key_reported`, `kit_wrong_shape_reported`), kit/tests.rs `append_keeps_every_other_byte` | COMPLIANT |
| mcp-servers: effective connectors | named only, other pane, unknown/disabled, no secrets, next turn | external_tests/connectors.rs `named_only_started`, `other_connectors_unaffected`, `disabled_notice`, `the_next_turn_reads_the_loadout_again` | COMPLIANT |
| task-board: chip | ro/rw/combined/no loadout/terminal/80 cols/follows menu/`l` | tiles.rs chip tests, task_board.rs chip cut tests, app `l_on_unbound_row_notice`, tiles snapshots | COMPLIANT |
| task-board: task model | loadout survives move/rename | store.rs `loadout_survives_move_and_rename` | COMPLIANT |

Manual scenarios (older build ignores loadout / older config key): documented in README x2 and CHANGELOG; live checks recorded in apply-progress.

## Design coherence
| Decision | Followed? |
|---|---|
| D1 pure module, D5 one rule at every call site | Yes (`effective`; app/runtime call it; app layer has no runtime import in prod) |
| D3 typed storage, Unreadable kept raw | Yes |
| D7 reference not copy, refuse gone kit per turn | Yes |
| D14 context caps | DEVIATION: 4096 B per file, 7000 chars per block (design text now says so), refusals by ordinal |
| D15 kits | DEVIATION (documented, spec updated): unknown key in an entry skips the entry |
| Block is pasted not sent | Yes (design D14) |

## Issues
### CRITICAL
None.

### WARNING
- W1: Spec "Not a regular file, or over the cap" says each is refused; as built an over-cap file is cut (4096 B) and reported, not refused. Documented in tasks.md, README, apply-progress; spec text not updated.
- W2: No test named for "repo file defines a loadout is not read" (`repo_file_not_read`, `repo_cannot_define_kit`); apply-progress says no repo reader exists. Behavior holds by construction, not by test.
- W3: Task 4.1 guard test `board_and_picker_keys_are_unique` was not found by name or by behavior (rg for unique/distinct key tests in tasks/launch code). Key collisions are covered only indirectly (`l_on_unbound_row_notice` etc.).
- W4: apply-progress lacks a literal "TDD Cycle Evidence" table; evidence is prose per batch.
- W5: Spec scenarios that say "snap" for picker 80/40/24 and tile terminal notice are asserted as text, not insta snapshots (no `picker_80/40/24`, `tile_chip_80x24` snapshot files). Width behavior is covered by `segment_cut_order_keeps_p` and tile cut tests.

### SUGGESTION
- S1: Add insta snapshots for the picker at 80/40/24 as planned in task 4.2.
- S2: CHANGELOG P6 entry still says "A kit that names connectors does not launch a chat yet"; superseded by the P3 entry. Historical, but could mislead.
- S3: Merge delta specs into `openspec/specs/*` at archive (agent-launch, task-board exist; agent-loadouts, agent-tools, configuration, mcp-servers deltas) .
- S4: Known unrelated flakes (#1014) did not fire in this run.

## Verdict: PASS WITH WARNINGS
