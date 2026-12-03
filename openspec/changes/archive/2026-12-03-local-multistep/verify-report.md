# Verification Report: local-multistep

Change: local-multistep. Mode: hybrid (files + engram). Strict TDD: active (runner `cargo test`). Verified at main 6bea7c2e (PR #909 merged), 2026-12-03, from the main checkout (target kept).

## Completeness

| Item | Result |
|---|---|
| Tasks checked | 56/56 (S1 1.x-7.x, H1-H8, S2.1-S2.3, S3.1-S3.3, S4.1-S4.3, S5.1a-d); 0 unchecked |
| Owner decisions honoured | Finish::Length one continuation then notice (`MAX_CONTINUATIONS` = 1, ollama.rs:80, :367-385); S5.1b accepted as noise 2026-11-30; 7.2 skipped and S3.3 closed with no row (`PROFILES = &[]`, model_profiles.rs:35) 2026-12-03 |
| apply-progress artifact | Absent by design; tasks.md notes used as the apply record |

## Execution evidence

| Command | Result |
|---|---|
| `cargo test --locked` | exit 0. lib 12720 passed, 0 failed, 3 ignored; integration: cli_flags 8, codex_outcome 15, jail 26, mcp_shim 3, nesting_guard 2, sandbox_denials 12, version_stdin 1, watch 1. Total 12788 passed, 0 failed, 8 ignored (live, `#[ignore]`, not re-run) |
| `cargo clippy --all-targets --locked -- -D warnings` | exit 0, no warnings |
| `cargo fmt --all -- --check` | exit 0 |
| Coverage tool | not available / not required |

## Spec compliance matrix (all tests passed at runtime in the run above)

### chat-engines

| Requirement / scenario | Evidence | Status |
|---|---|---|
| Ollama native tools: one round, cap, no tools, write tool, cancel, tool messages not kept | src/runtime/chat/ollama_tests.rs:291, :428, :503, :707, :481, :754 | COMPLIANT |
| Other 400 not a refusal, unreadable body (empty, non-JSON, truncated), long body capped 200, no echo, per-turn refusal | ollama_tests.rs:624 (6 bodies), :647, :660, :503; rule at ollama.rs:133-140 | COMPLIANT |
| Wires not mixed | llamacpp_tests.rs:73-110 (`/api/chat` vs `/v1/chat/completions`), model_profiles_tests.rs:207, ollama_tests.rs:2004 | COMPLIANT |
| Round limit 8/24, tools off, batch stays, profile limit per family | ollama.rs:60-75; ollama_tests.rs:446, :466, :1932 | COMPLIANT |
| Loopback client: `think` only from a profile (set, unset, no row) | model_profiles_tests.rs:179, :191, :207 | COMPLIANT |
| Reasoning events: think-off turn shows no reasoning | No dedicated test; holds by construction (no `think` field is sent for a no-row model, decoder tests in reasoning_tests.rs cover thinking deltas) | PARTIAL (WARNING W2) |
| Announced step reminder, empty answer, ready-for, second announcement, shared reminder | ollama_tests.rs:1285, :1315, :1335-1408, :1462, :1491, :1550 | COMPLIANT |
| HTTP 400 disambiguation (all 5 scenarios) | see row 2; fixture tests/fixtures/ollama/400-no-tools.txt captured live 2026-11-30 (tasks.md S2.3) | COMPLIANT |
| Per-model profiles: family/exact/namespace/`:latest`, addendum in head, shipped invariants | model_profiles_tests.rs:60, :71, :83, :125, :158, :222, :279, :292 | COMPLIANT |
| Per-model profiles: "Profile is not configurable" | No test; structural (the only readers are `profile_for`/`PROFILES`, ollama.rs:242, adapters.rs:362; no config key exists) | PARTIAL (WARNING W3) |
| Per-model profiles: "Seed values are justified" [manual] | No row ships; S3.3 closed by owner 2026-12-03 | COMPLIANT (vacuous) |
| Reasoning control per model: unset, set boolean, rejected `think` visible, off never default | model_profiles_tests.rs:179, :191; ollama_tests.rs:2025; "off never default" holds by `PROFILES = &[]` | COMPLIANT |
| End-of-turn step check (all 6 auto scenarios) | step_check_tests.rs (unit, :54-213), ollama_tests.rs:1530, :1550, :1566, :1600, :1629, :1648, :1667 | COMPLIANT |
| Step check: Measured acceptance [manual] | tasks.md S4.3 table: Accepted (qwen3:14b read-only 1/5 to 3/5, write-and-test 0/5 to 1/5; nothing fell) | COMPLIANT with caveat (S-1) |
| Length continuation: one continuation, second cut, no request left | ollama_tests.rs:2062, :2091, :2112, :2131; code ollama.rs:362-385 | COMPLIANT |
| Length: turns outside the loop [manual]; cut reply with calls [manual] | Out of scope per spec. Code: `reply.calls.is_empty() \|\| !offer` (ollama.rs:362) continues a cut also in the no-tools retry inside the loop; a cut with calls runs as a normal round | COMPLIANT (see S-3) |

### local-model-eval

| Requirement | Evidence | Status |
|---|---|---|
| Scenario format, tasks a-d, engine-neutral, coordinator calls not prose | src/core/ai/eval/tests.rs:257, :283, :310, :325, :336, :374, :381, :413, :422 | COMPLIANT |
| Scorer (complete, missing, failed, order, literal, refused, text call, asked back, read-only, pure) | eval/tests.rs:77-248, :429-484 | COMPLIANT |
| Pass and acceptance rule (4/5, 601 s, raise without lowering, 5-to-4 noise, borderline repeat, missing combo) | eval/table_tests.rs:78-145, :286, :296 | COMPLIANT |
| Replay guard (good, no-pytest, wrong-message, commit-first, coordinator runs, offline, lab removed) | eval_replay_tests.rs:85-196; eval_harness.rs:1054 | COMPLIANT |
| Live harness opt-in, never CI, unexpected approval denied | ollama_live.rs:196 `#[ignore]`; eval_harness.rs:1083 (no workflow passes `--ignored`); eval_replay_tests.rs:148 | COMPLIANT |
| Live scenarios [live] | Not re-run; recorded table scores/s1-baseline.txt (4 models x 4 tasks x 5 runs, 2026-11-16) | COMPLIANT (recorded) |
| Throwaway repo outside /tmp, removed on panic, global git config untouched | eval_harness.rs:1040, :1054, :1070 | COMPLIANT |
| Fixture curation (scan, leak caught without value, format) | eval_replay_tests.rs:230, :244, :273 | COMPLIANT |
| Score table (header, rows, median, summary, stable ASCII) | table_tests.rs:152-265 | COMPLIANT |
| Baseline recorded [manual] | scores/s1-baseline.txt: 2/20, 0/20, 6/20, 5/20 | COMPLIANT |
| S1 changes no behaviour | S1 only added eval/harness; existing request-body tests unchanged (task 4.5) and green | COMPLIANT |

## Proposal success criteria

| Criterion | Status |
|---|---|
| test, clippy, fmt pass | Met on main (this run) |
| Replay guard fails each bad transcript for its own reason | Met |
| Baseline table (3 models x 3 tasks x 5 runs) | Met and exceeded (4 models x 4 tasks) |
| Every slice after S1 attaches a before/after table that raises and lowers nothing | Met for S4 (S4.3) and S5.1a; S5.1b by owner waiver (Refused by `accept`, accepted as noise 2026-11-30); S2, S3, S5.1c, S5.1d justified as no measured behaviour change |
| No 400 handled silently unless a tools refusal | Met (ollama.rs:133-140; ollama_tests.rs:624) |

## Design coherence

Task notes record the design decisions (D2, D5, D7, D14 etc.) and deviations with reasons (S1 split S1a/S1b, hand-written fixture parser, addendum composed in `Chat::send_at`). design.md is consistent with the code paths checked; no deviation that breaks a spec found.

## Issues

CRITICAL: none.

WARNING
- W1: tasks.md S5.1a still says "Rerun needed: ... must be rerun on the fixed commit before this box is checked", while the box is checked and the table above it already reports the re-run on 51a2ebfb. Stale text; fix the note before archive.
- W2: spec scenario "Turn with `think` off shows no reasoning" has no dedicated test (no row sets `think`, so the path is unreachable in the shipped build).
- W3: spec scenario "Profile is not configurable" has no dedicated test; it holds structurally (no config reader).

SUGGESTION
- S-1: No model of the accepted set reaches 4/5 on any task before or after any slice (best: `qwen2.5:7b` read-only 4/5 in one run, `qwen3:14b-nothink` read-only 5/5). The measured rises are 1-2 runs of 5 and partly noise (S5.1b repeat swung 4/5 and 2/5 on the same binary). The change delivers the measurement and guard rails, not "a local model that finishes the job"; keep the proposal goal open for a next change.
- S-2: `accept` has no rule for a repeat that overturns a Refused (S5.1b); consider adding one so the owner waiver is not needed again.
- S-3: Length continuation also triggers in the no-tools retry inside the loop, while the spec manual scenario says turns without tools are not covered yet; harmless, document it in the follow-up.
- S-4: Add the two missing tests of W2/W3 when the first profile row ships.

## Verdict

PASS WITH WARNINGS (0 CRITICAL, 3 WARNING, 4 SUGGESTION). Ready for archive after the stale note W1 is corrected (optional).
