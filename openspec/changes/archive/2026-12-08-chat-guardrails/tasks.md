# Tasks: Chat guardrails (chat-guardrails, #911)

Sources: proposal.md, design.md, specs/{chat-guardrails,chat-engines,chat-history,agent-tools,mcp-servers,agent-orchestrator}, engram `sdd/chat-guardrails/{decisions,decisions-proposal}`. Strict TDD: every slice starts with RED tests. Production lines only count toward the budget.

## Review Workload Forecast

| Field | Value |
|-------|-------|
| Estimated production lines (total) | 1,060-1,540 (design estimate 910-1,250, scaled up: rustfmt lays code out about 1.9x longer than compact estimates, see chat-memory-local) |
| 400-line budget risk | High overall; S1 and S2 are tight and have a planned cut |
| Chained PRs recommended | Yes |
| Suggested split | S1 > S1b > S2 > S3 > S4 |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: High

| Slice | Goal | Est. prod lines | Risk | Cut if over 400 |
|-------|------|-----------------|------|-----------------|
| S1 | `guard` core (secrets), `is_cloud`, `Guarded` on `build`, E1, redact keys, `Masked` notice, README pair, CHANGELOG | 300-380 | Medium | E2/E3 are already in S1b |
| S1b | E2 (built-in and MCP results), E3 (queued notes), notice counts for them | 150-230 | Medium | none needed |
| S2 | `pii::spans`, `Vault`, session guard lifecycle and `Effect::ResetGuard`, `Restorer`, I1, I2; egress still emits no placeholders | 330-420 | High | move the `ResetGuard` effect, its line and the close/quit drop to S2b |
| S3 | `map_text`, `reaches_network`, I3, `restored` flag and forced ask, `[REDACTED]` write guard | 250-340 | Medium | move the write guard to S3b |
| S4 | PII on in E1/E2/E3, personal count, workers share the vault, end-to-end tests, README pair, CHANGELOG | 150-230 | Medium | none needed |

Slices S1 to S3 ship no placeholder, so restore never changes anything before S4 turns PII on. S3 (the approval gate) ships before S4.

## Resolved open questions (design.md "Open questions")

- Q-reset: the app does NOT tell the runtime about a new conversation. New chat `src/app/history.rs:155-165` (no effect), resume `src/app/history.rs:548-615` (no runtime effect), no clear command, pane close `src/app.rs:3851-3864` (chat gets no `ClosePane`). Tasks S2.8-S2.10 (RED) and S2.13-S2.14 add `Effect::ResetGuard(pane)`. Owner: show `personal data placeholders cleared for this conversation` only when the vault held at least one entry.
- Q-net: the sandbox is not network-off (`src/runtime/jail.rs:257-263` handles only `BindTcp`; `runner.rs:217-223` forces `NetBind::Open`; `jail/sbpl.rs:74` allows outbound). Information only. Owner: `RunCommand` stays in the forced-approval set (S3.3).

## Slice S1: guard core, E1, redact keys, notice (PR 1, base main)

RED
- [x] S1.1 Tests in `src/core/ai/memory/redact.rs` tests: `credential` key; `rk_test_` and `whsec_` prefixes; `clave: x`, `contraseña="x"`, `pass = x`, `DB_PASS=x` masked; `bypass=1`, `compass: n`, `la clave es`, `PWD=/a`, `OLDPWD=/a` untouched; linearity budget still passes.
- [x] S1.2 Tests in `src/core/ai/guard/mod.rs`: `is_cloud` table (unknown engine cloud, `Kind::Cli` cloud, ollama `*-cloud` cloud via detection and via `forwards_off_machine`, missing model cloud, llamacpp/vLLM/LM Studio local).
- [x] S1.3 Tests in `guard/egress.rs`: local turn returns request byte-identical; cloud turn masks `system`, `memory` and each message; `guard(guard(x)) == guard(x)`; secrets are `[REDACTED]`, never in any map; secret count counts only the last user message (new content).
- [x] S1.4 Test in `src/runtime/chat.rs` tests: enumerate every `Adapter` variant through `runner_live` with fakes; secret absent from `Invocation` bytes on cloud turns, local turns byte-identical to today (Spec: Every adapter is covered, Local engine is exempt).
- [x] S1.5 Test: summary side run (`src/app/summary.rs:98` `ChatSend`) and compaction (`send_background`, `runtime/chat.rs:786`) on a cloud engine carry no secret in the `Invocation`. Records that both go through `run_turn`, so E1 covers them.
- [x] S1.6 Test: a `memory` block built from an engram reply (`runtime/engram/worker.rs:88-105` is a loopback `Transport::call`, not a tool dispatch) with a secret is masked at E1.
- [x] S1.7 Tests for `StreamEvent::Masked { secrets, personal }`: renders `Entry::System` `1 secret masked before sending` / `N secrets masked before sending`; not deduplicated like `Notice`; none when 0; none for background runs; not re-reported when the key is only in history.

GREEN
- [x] S1.8 `redact.rs`: `credential` in `KEYS`; `rk_test_`, `whsec_` in `PREFIXES`; whole-segment `pass`/`pwd`/`clave`/`contraseña` in assignment form only; `PWD`/`OLDPWD` excluded; dedicated `name_run` for `ñ`/`Ñ`.
- [x] S1.9 Create `src/core/ai/guard/{mod,egress}.rs`: `Guarded` (private constructor, `#[cfg(test)] Guarded::raw`), `is_cloud`, `egress(req, cloud) -> (Guarded, Report)` for secrets; `Report` carries counts.
- [x] S1.10 `src/core/ai/chat/adapters.rs`: `build`/`build_with` take `&Guarded`; fix callers; `wires_tools` (`chat.rs:685`) uses a scratch guard and drops it.
- [x] S1.11 `src/runtime/chat.rs:428-434`: call `guard::egress` at E1 in `runner_live` (the cloud answer comes from `LiveServers::is_cloud`, which adds the daemon's remote listing to the name rule) and emit `StreamEvent::Masked`; `src/core/ai/chat/engine.rs` adds the variant with singular/plural text; the app chat handler renders it as `Entry::System`.
- [x] S1.12 `README.md` and `README.es.md` together, same sections and order: what is masked, local engines exempt, the limits (names, addresses and free-text personal data are not caught; tool results and queued notes are not masked until S1b; CLI engines' own tools are out of reach; secrets are one-way, keep them in env or files tools read locally). `CHANGELOG.md` [Unreleased].

REFACTOR / gate
- [x] S1.13 Tidy; measure production lines. If over 400, move S1.10 to the end and cut the README pair into S1b.
- [x] S1.14 Exit gate: `cargo test`; `cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`; `rm -rf target` in the worktree.

## Slice S1b: tool results and queued notes (PR 2, base main after PR 1)

RED
- [x] S1b.1 Test in `src/runtime/tools/host` tests: `ToolHost::dispatch` (`host.rs:391`) masks a built-in tool `Outcome.text` and an MCP result containing a secret on a cloud turn; local turn unchanged (Spec: MCP result masked, secrets part).
- [x] S1b.2 Tests for E3: a note queued during a turn is masked at `src/runtime/chat/ollama.rs:478` and `src/runtime/chat/cli/notes.rs:91` on cloud turns, untouched on local.
- [x] S1b.3 Test: secrets masked in tool results and notes add to the `Masked` count of the turn; one notice line per turn.

GREEN
- [x] S1b.4 E2 wrapper inside `ToolHost::dispatch` (`host.rs:391`, the only constructor of `TurnDispatch`) using `TurnScope.locality`/`ollama_cloud` as the cloud answer. `ollama_cloud` is not recomputed from the model name: `Chats::open_session` and the orchestra worker session take it from `LiveServers::is_cloud` (the same answer as the request path, including a model the daemon lists as remote under a local name), and `Dispatch::cloud` is a required method.
- [x] S1b.5 E3 at the two `NOTES` take sites.
- [x] S1b.6 Carry the masked counts to the turn's notice. `CHANGELOG.md` [Unreleased] line.

REFACTOR / gate
- [x] S1b.7 Exit gate: `cargo test`; `cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`; `rm -rf target`.

## Slice S2: PII spans, vault, lifecycle, restore (PR 3, base main after PR 2)

RED
- [x] S2.1 `src/core/ai/memory/local/pii.rs` tests: `spans` returns kind and range for email, phone, IBAN, card, ID; `mask` output is byte-identical to today on the existing corpus (characterisation).
- [x] S2.2 `guard/vault.rs` tests: numbering per kind from 1 by first appearance; exact-spelling keys (no normalisation); same spelling same placeholder; another spelling gets its own placeholder and restores to itself; cap 4096 then `[EMAIL]` one-way label; `Debug` prints `Vault(n entries)`.
- [x] S2.3 `guard/restore.rs` tests: `Restorer` split at every byte offset restores `[EMAIL_1]`; holds back at most 14 bytes; flushes before `ToolCall`/`Usage`/`Done`/`Error` and at end of stream; `[EMAIL_` at end stays literal; unknown `[EMAIL_9]` literal; `[REDACTED]` untouched; answer and reasoning are separate streams.
- [x] S2.4 Runtime tests with a pre-filled vault: I1 in `run_turn` restores `Delta`, `ThinkingDelta`, `NoteTaken`, `Notice` before `app.send`; I2 in `drive` (`orchestra.rs:2478`) restores before `Held` and the ledger; the DB rows hold originals.
- [x] S2.5 Test: a cloud turn with no `GUARD` task-local uses a throwaway vault, leaks nothing raw, and trips the `debug_assert!`.
- [x] S2.6 Test: the summary side run result (collected in `apply_summary`, `core/ai/chat/summary.rs:322`) and the compaction result are restored because I1 runs first; stored text has the real value.
- [x] S2.7 Test: no vault map reaches disk, DB, engram, notes or logs (grep-style test over serialised outputs of a session with placeholders).
- [x] S2.8 App tests: `Effect::ResetGuard(pane)` is emitted on new chat (`ListOutcome::New`, `app/history.rs:155`), in `on_resumed` (`app/history.rs:548`) and in `stop_effect` (`app.rs:3854`); not emitted when the resume is refused (`open_elsewhere`).
- [x] S2.9 Runtime test: `Chats::reset_guard(pane)` returns `Some(n)` for a vault with entries and `None` for an empty or absent one; a later cloud turn starts numbering at 1.
- [x] S2.10 App test: when the vault held at least one entry, the pane shows `Entry::System` `personal data placeholders cleared for this conversation` (after new chat and after resume); no line when the vault was empty; no line on pane close or quit.

GREEN
- [x] S2.11 `pii.rs`: `pub enum PiiKind`, `pub fn spans`; rebuild `mask` on `spans`.
- [x] S2.12 `guard/vault.rs` (`Vault`, `SessionGuard = Arc<Mutex<Vault>>`, never held across `.await`) and `guard/restore.rs` (`Restorer`).
- [x] S2.13 `Chats` guard map per pane (made on the first turn, empty until S4; a local turn never writes to it); `GUARD` task-local in `in_session` (`chat.rs:553`); `Chats::reset_guard` swaps in a new vault (a running worker keeps the old one, so it never writes against the new numbering); dropped on pane close (`DropGuard` in `stop_effect`) and dropped on quit (`shutdown`). The `TurnScope` field moves to S3 (I3 is its only reader; an unread field fails clippy).
- [x] S2.14 New `Effect::ResetGuard(pane)` in `src/app.rs`; emit at the three points of S2.8; handle in `runtime.rs` next to `EndToolSession` (`runtime.rs:2340`), answering the app with one event when `reset_guard` returned `Some`; the app pushes the System line.
- [x] S2.15 I1 in `run_turn` (before `app.send`), I2 in `orchestra.rs` `drive` (`OrchScope.guard` carries the coordinator pane's vault to the workers); `egress` takes `&mut Vault` but writes nothing yet (vault stays empty).
- [x] S2.16 Not user-visible (the vault is empty in production, so no line, no restore): no CHANGELOG entry and no README change; S4 carries both.

REFACTOR / gate
- [x] S2.17 Measured: 322 code lines (non-blank, non-comment), 423 added with comments and blanks, about 375 net of deletions; no cut to S2b.
- [x] S2.18 Exit gate: `cargo test`; `cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`; `rm -rf target`.

## Slice S3: tool arguments, forced approval (PR 4, base main after PR 3)
Tool events (`ToolCall`/`ToolResult` summaries and the restore of tool arguments) are restored in S3, not S2: `Ingress` leaves them untouched until then.

RED
- [x] S3.1 `guard/calls.rs` tests: `Call::map_text` visits every model-written string of every variant (paths, `content`, `old`/`new`, `command`, `RunCommand`/`External` JSON strings, commit messages, `Orchestra` briefs, `IssueDraft` fields) and returns the placeholder names replaced; unknown placeholder untouched.
- [x] S3.2 Table test for `reaches_network`: `true` for `RunInPane`, `RunCommand`, `External`, `IssueDraft`; `false` for file tools, `Git*`, `ListPanes`/`ReadPane`, `ProposeBatch`, `Github` reads, `Orchestra`. Exhaustive `match`, no `_` arm.
- [x] S3.3 Host tests: `edit_file` with `[EMAIL_1]` writes the real value with no forced approval; `run_command` with `[EMAIL_1]` under `run` mode and under an MCP `unasked` level still asks; `RunCommand` is forced regardless of the sandbox (owner decision); unchanged network-reach call follows the normal rule.
- [x] S3.4 `approval.rs` tests: `answers_itself(ask, mode, blocked, restored)` returns `None` when `restored` is not empty; the prompt shows the restored values and `contains restored personal data: [EMAIL_1]`.
- [x] S3.5 Test: a `write_file`/`edit_file` that would add `[REDACTED]` to a file that does not contain it is refused with a notice; a file that already has it is allowed.
- [x] S3.6 Test: the vault is shared by the E2 wrapper (restore of `Call`) so a result goes back masked with the same numbers. (S3 covers the sharing: `TurnScope.guard` is the pane's vault, chat and worker, and the host tests use one pre-filled vault; the numbered masking of results lands in S4 with `pii::spans` in `mask_text`.)

GREEN
- [x] S3.7 `guard/calls.rs`: `Call::map_text`, `reaches_network`.
- [x] S3.8 `engine.rs`: `StreamEvent::ToolCall.restored: Vec<String>`; `approval.rs`: `restored` parameter and prompt line; fix every `answers_itself` caller.
- [x] S3.9 `host.rs`: I3 in the E2 wrapper restores before `execute`; forced ask via `Unprompted::Never` when names are not empty and `reaches_network`.
- [x] S3.10 `[REDACTED]` write guard in the write path (`runtime/tools/host/files.rs`, `stage_as`: the one place that sees the file and the model's text) with a notice from `run_within`.
- [x] S3.11 `CHANGELOG.md` [Unreleased]; README pair only if the approval behaviour needs wording (keep both files equal).

REFACTOR / gate
- [x] S3.12 Measured: about 330 production lines (non-blank, non-comment, outside tests); no cut to S3b. Decision: `StreamEvent::ToolCall.restored` lists only the placeholders of a call that can reach the network (the forced-ask set), empty otherwise; the prompt line travels as the prompt's `why`; `MemoryNote` is not restored (the app screens it and it never leaves the machine).
- [x] S3.13 Exit gate: `cargo test`; `cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`; `rm -rf target`.

## Slice S4: turn PII on, workers, end to end (PR 5, base main after PR 4)

RED
- [x] S4.1 Egress tests: `write to ana@example.com` becomes `write to [EMAIL_1]`; two emails numbered `_1`/`_2`; `Ana@Example.com` after `ana@example.com` gets `[EMAIL_2]` (exact-spelling keys); shared history prefix byte-identical across two turns; idempotent.
- [x] S4.2 Notice tests: `1 personal data item replaced before sending` / `N personal data items replaced before sending`, counting only vault entries created by this egress; none on the next turn.
- [x] S4.3 E2/E3 tests with PII: MCP result with an email and a secret goes back as `[EMAIL_n]` and `[REDACTED]`; queued note masked.
- [x] S4.4 Orchestra tests: goal `email ana@example.com the report` reaches the worker prompt as `[EMAIL_1]` (`orchestra.rs:2454`); a worker edit with `[EMAIL_1]` writes the real value; the chat and the worker share numbering; local worker gets the real value; ledger stores originals.
- [x] S4.5 Resume test: a stored session with two emails resumed and sent to a cloud engine yields `[EMAIL_1]`, `[EMAIL_2]` in first-appearance order; old rows untouched, nothing reported at app start (the replaced items are reported on the first cloud turn).
- [x] S4.6 End-to-end test: `[EMAIL_1]` split across deltas shows the real email on screen and in the DB; summary and compaction results are stored restored.

GREEN
- [x] S4.7 Enable `pii::spans` in `guard::egress` (after `redact()`); fill the personal count of `Masked`; render the PII line.
- [x] S4.8 Orchestra: pass the coordinator pane's `SessionGuard` to workers; mask the goal and briefs through E1; restore `Orchestra` arguments.
- [x] S4.9 `README.md` and `README.es.md` together, same sections and order: PII placeholders, restored for display, the vault lives in RAM only and clears on a new conversation, the System line, forced approval for restored data in network tools. `CHANGELOG.md` [Unreleased].

REFACTOR / gate
- [x] S4.10 Exit gate: `cargo test`; `cargo clippy --all-targets -- -D warnings`; `cargo fmt --check`; `rm -rf target`.
- [x] S4.11 Live smoke per engine (stub, ollama local, a `*-cloud` model) with an isolated home, per `skills/run-lazarobox/SKILL.md`: notice lines, restore on screen, reset line on a new conversation. Done 2026-12-08 with an Ollama-compatible scripted stub on 127.0.0.1:11555 (isolated HOME, no owner servers, no real account): model `demo:7b-cloud` (cloud by name) sent `write to [EMAIL_1] and call [PHONE_1], key [REDACTED]`; the chat showed `1 secret masked before sending`, `2 personal data items replaced before sending`, and the stub's echo (split `[EMA`+`IL_1]`) came back as `ana@example.com`; a second turn with the same email showed no notice and sent `again [EMAIL_1]`. Model `demo:7b` (local) received the text byte-identical with no notice. A real `*-cloud` run was SKIPPED: it needs a real cloud account. The reset line is not reachable live: the conversation list is only the first view of a pane (`open_list` is called at pane creation only), when the vault is still empty, so a new conversation there shows no line (checked); the line with a filled vault is covered by the S2.10 app tests.

S4 apply note (2026-12-08, branch `feat/chat-guardrails-s4`): about 100 production lines (egress.rs mask/mask_text/egress with spans+vault, `mask_text(text, cloud, &mut Vault) -> (String, Report)`, E2 in host.rs, E3 in ollama.rs and cli/notes.rs through `chat::note_guard()`, the CLI `Live::masked` returns `(secrets, personal)`). The worker side (S4.8) needed no new code: workers already run in the coordinator pane's `GUARD` (S2) so E1 masks the goal and briefs with the shared vault; `Orchestra` arguments are restored by S3's `Call::map_text`. Deviations: (1) the resume scenario reports the replaced items on the first cloud turn after a resume (they are new in that vault); "nothing reported" is read as nothing at app start. (2) Two git tests (`an_identity_write...`, `a_reauthor...`) expected the real email in a cloud result; E2 now returns `<[EMAIL_1]>`, so they were updated. (3) Live reset line unreachable (see S4.11).
