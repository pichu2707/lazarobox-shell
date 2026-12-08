# Design: Chat guardrails (chat-guardrails, #911)

## Technical Approach

All masking and restoring happens in the **runtime**, at the points where bytes leave for an engine and where events come back. The app, `ChatState`, the transcript and the history DB never see a placeholder. They keep originals with **no code change** in `chat_store`.

The work splits into two parts:

- **Pure core**, `src/core/ai/guard/`. It holds the vault, egress, the streaming restorer, the cloud predicate and the tool-call rules. It does no IO and runs no async code.
- **Runtime glue.** One session guard per pane. It is held by `Chats`, set as a task-local around each turn, and stored on `TurnScope` for the tool host.

Secrets are always one-way (`redact()`, `[REDACTED]`). Personal data is masked with numbered placeholders, `[EMAIL_1]`, that can be restored.

## Egress sinks (exhaustive)

| # | Sink | Where | Carries |
|---|---|---|---|
| E1 | Turn request | `runner_live` (`runtime/chat.rs:428-434`), the only production caller of `Adapter::build` that sends | system, memory, history, `reply_note`, the orchestra goal and briefs. It covers chat turns, `send_background` (compaction), orchestra workers (`orchestra.rs:2454`) and the first round of the Ollama/llama.cpp tool loop |
| E2 | Tool results | A wrapper inside `ToolHost::dispatch` (`host.rs:391`), the only constructor of `TurnDispatch` | `Outcome.text` of built-in tools and **MCP** results, for the CLI socket and the server tool loop |
| E3 | Queued notes | The two `NOTES` take sites: `ollama.rs:478` and `cli/notes.rs:91` | text the user queues during a turn |

**Proof:**

- `Adapter::build`/`build_with` take `&Guarded`. Only two things construct `Guarded`: `guard::egress()`, and `#[cfg(test)] Guarded::raw` for tests. A new call site therefore cannot compile without passing the guard.
- `wires_tools` (`chat.rs:685`) only inspects the result. It guards with a scratch vault that is then dropped.
- A test enumerates every `Adapter` variant through `runner_live` with fakes. It asserts that the secret and the email are absent from the `Invocation` bytes on cloud turns, and that local turns are byte-identical to today.
- A dispatch test covers E2. A notes test covers E3.

## Ingress (restore)

| # | Point | Where |
|---|---|---|
| I1 | Chat and background turns | In `run_turn`, after `pipe.event`, before `app.send`. Covers `Delta`, `ThinkingDelta`, `NoteTaken` and `Notice` |
| I2 | Worker turns | In `drive` (`orchestra.rs:2478`), before `Held`/the ledger. The ledger stores originals |
| I3 | Tool arguments | The E2 wrapper restores `Call` text before `execute` |

`Restorer` is per turn and per stream (answer and reasoning):

- It holds back any trailing text that is a **prefix** of the placeholder grammar `\[(EMAIL|PHONE|IBAN|CARD|ID)_[0-9]{1,6}\]`. That is at most 14 bytes.
- It flushes the held text when it can no longer become a placeholder, before any non-delta event (`ToolCall`, `Usage`, `Done`, `Error`), and when the stream ends.
- An unknown placeholder stays as literal text.
- `[REDACTED]` is never touched.

## Vault

- Type: `Vault { by_key: HashMap<(PiiKind, String), u32>, values: [Vec<String>; 5] }`. Each kind is numbered from 1 in order of first appearance. The key is the exact spelling as written, so another spelling of the same value gets its own placeholder and a restore returns exactly what was written. Restore runs on cloud turns only; a local turn passes through unrestored. A cloud `memory_note` holding a known placeholder is refused (tool error plus `memory note refused: …` System line).
- Handle: `SessionGuard = Arc<Mutex<Vault>>` (std mutex, never held across `.await`).
  - `Chats` keeps one per pane. It is created lazily on the first cloud turn.
  - It is dropped when the pane closes, on quit, and when the pane starts a new conversation (new, clear or resume).
  - A run's workers get the coordinator pane's handle.
- RAM only. It is never serialised, logged or put in `Debug` (`Vault` prints `Vault(n entries)`).
- Cap: 4096 entries. Past the cap, new values get the one-way label (`[EMAIL]`), which fails closed. Once per pane the chat says `personal data placeholders are full for this conversation: further items are masked one way and cannot be restored`.

## Egress algorithm

`guard::egress(req, &mut Vault, cloud) -> (Guarded, Report)`:

- **Local turn:** returns `req` unchanged.
- **Cloud turn:** for `system`, `memory`, then each message in order:
  1. Run `redact()`.
  2. Run `pii::spans()` on the result.
  3. Replace each span with `vault.placeholder(kind, value)`.

It always starts from the originals. The output depends only on (history, vault), so it is deterministic and keeps prompt caches valid. `guard(guard(x)) == guard(x)` because placeholders and `[REDACTED]` match no pattern.

**Cloud predicate** (`guard::is_cloud`):

- An unknown engine is cloud (fail closed).
- `Kind::Cli` is cloud.
- For `ollama`: `is_ollama_cloud_model(detection, model)` when the runtime has a detection, otherwise `forwards_off_machine(engine, model)` (a missing model counts as cloud). The answer is computed once per turn with `LiveServers::is_cloud` and carried to the request, the `TurnScope` (chat and orchestra worker sessions) and the queued notes; nothing recomputes it from the name.
- Every other server engine is local.
- In the tool host, `TurnScope.locality`/`ollama_cloud` already hold this answer.

**Missing guard:** if E1 finds no `GUARD` task-local, a cloud turn uses a throwaway vault. Placeholders stay unrestorable, but nothing raw leaves. A `debug_assert!` flags the case.

## Tool calls

- `Call::map_text(f)` mirrors `map_paths`. It visits every model-written string: paths, `content`, `old`/`new`, `command`, the JSON strings of `RunCommand`/`External`, commit messages, briefs (`Orchestra`) and `IssueDraft` fields.
- It returns the restored call and the placeholder names it replaced.
- `reaches_network(&Call)` is an **exhaustive `match` with no `_` arm**, so a new tool forces a decision at compile time.
  - `true`: `RunInPane`, `RunCommand` (fail closed: the sandbox may allow network), `External`, `IssueDraft`.
  - `false`:
    - the file tools, `Git*`, `ListPanes`/`ReadPane` and `ProposeBatch`;
    - `Github` reads, which take no free text;
    - `Orchestra`: a worker's own egress masks it again, and a local worker gets the real value.
- **Forced approval** applies when names are not empty and `reaches_network`. It mirrors the existing `blocked` precedent:
  - The host makes sure an ask exists and sets `Unprompted::Never`.
  - `StreamEvent::ToolCall` carries `restored: Vec<String>`.
  - `answers_itself(ask, mode, blocked, restored)` returns `None` when `restored` is not empty, so neither `run` mode nor an MCP server's `unasked` level skips the prompt.
  - The prompt shows the restored values plus one line: `contains restored personal data: [EMAIL_1]`.
- **Results:** E2 runs each result through the same egress with the turn's vault.
- **`[REDACTED]` write guard:** a `write_file`/`edit_file` that would add `[REDACTED]` to a file that does not contain it is refused, with a notice.

## Secret keys (Q2, owner)

- `redact.rs` additions:
  - `KEYS`: `credential`.
  - `PREFIXES`: `rk_test_`, `whsec_`.
- **Whole-segment** names, split on `_`/`-`, case-insensitive: `pass`, `pwd`, `clave`, `contraseña`.
  - They match only in the `name = value` / `name: value` form that `assignment_value` already requires. A bare word never matches.
  - Matches: `DB_PASS=x`, `clave: x`, `CONTRASEÑA="x"`.
  - No match: `bypass=1`, `compass: n`, `la clave es`.
  - `PWD` and `OLDPWD` are excluded: they are shell cwd variables.
- `contraseña` needs the name run to accept `ñ`/`Ñ` (`C3 B1`/`C3 91`). This uses a dedicated `name_run`, so `is_token` and the linearity proof stay as they are.
- Known false positive: `La clave: usar X` masks `usar`.

## Notices

- New `StreamEvent::Masked { secrets, personal }`, rendered as `Entry::System`. Separate from `Notice`, which is deduplicated per pane.
- Wording (owner, binding):
  - `1 secret masked before sending` / `N secrets masked before sending`
  - `1 personal data item replaced before sending` / `N personal data items replaced before sending`
- Counts:
  - **personal** = vault entries created by this egress.
  - **secrets** = `redact` hits in content that is new this turn: the last user message, tool results and notes. Secrets are not kept in RAM, so they cannot be deduplicated across turns.
- Sent only when a count is greater than 0. Background runs send none.

## Decisions

| Decision | Choice | Rejected | Why |
|---|---|---|---|
| Where to mask | Runtime sinks E1-E3 | App-side at `send_in` | Notes, tool results and worker requests are created inside the runtime. The app path would miss them |
| Proof of coverage | `Guarded` type on `Adapter::build` | Convention plus a grep test | The compiler enforces it, and tests are exempt from the budget |
| Passing the vault | Task-local `GUARD` in `in_session` plus a `TurnScope` field | A `ChatRequest` field | Follows the existing `DISPATCH`/`NOTES`/`TURN` pattern. `ChatRequest` stays pure data and `Eq` |
| Restore point | Runtime, before `app.send` | The UI renderer | The DB, copy and transcript get originals for free |
| History DB | Originals (Q1: no backfill) | A masked DB | A masked DB could not be restored after the vault dies, and numbering would collide on resume |
| Secrets | One-way | Reversible | A cloud model could aim a restored secret at the network |
| Forced approval | A `restored` flag, as `blocked` works today | A new `ApprovalAsk` wrapper variant | Smallest change. Host and app enforce it twice |
| Orchestra (Q3) | The goal is masked through E1, workers share the pane's vault, and `Orchestra` arguments are restored | A raw goal | Same placeholders everywhere. A local worker sees real values |
| Network classification | An exhaustive `match`, fail closed | Matching by tool name | New tools cannot slip through |

## File Changes

| File | Action |
|---|---|
| `src/core/ai/guard/{mod,vault,egress,restore,calls}.rs` | Create |
| `src/core/ai/memory/local/pii.rs` | `pub fn spans`, `pub enum PiiKind`; `mask` rebuilt on `spans` |
| `src/core/ai/memory/redact.rs` | Keys, prefixes, segment rule, `name_run` |
| `src/core/ai/chat/adapters.rs` | `build(&Guarded)` |
| `src/core/ai/chat/engine.rs` | `StreamEvent::Masked`; `ToolCall.restored` |
| `src/core/ai/chat/approval.rs` | The `restored` parameter and the prompt line |
| `src/runtime/chat.rs` | Guard map in `Chats`, `in_session`, E1, I1 |
| `src/runtime/chat/{ollama.rs,cli/notes.rs}` | E3 |
| `src/runtime/tools/host.rs` | E2/I3 wrapper, forced ask |
| `src/runtime/orchestra.rs` | The vault passed to workers, I2 |
| app chat event handler | Render `Masked` |
| `README.md`, `README.es.md`, `CHANGELOG.md` | Limits, wording, secrets in env or files |

## Performance

- `redact` and `pii` are linear. Re-masking a 1 MiB history takes well under 50 ms in release (a guarded test sets the budget at 5 s, as `redact.rs` does).
- Restoring a delta costs O(delta) plus at most 14 held bytes.

## Testing Strategy

| Layer | What |
|---|---|
| Unit (core) | Vault numbering and exact-spelling keys; idempotence on the seeded corpus; restorer splits at every byte; `map_text` covers every variant; `reaches_network` table; Spanish keys, true and false cases |
| Runtime | Adapter enumeration through `runner_live`; E2 with MCP; E3; I1/I2 with split placeholders; forced ask under `run` mode and `unasked` |
| App | Pluralised `Masked` render; DB rows hold originals |

## Slice plan (auto-chain, stacked-to-main; production lines only)

| # | Content | Est. | Safe alone because |
|---|---|---|---|
| S1 | `guard` skeleton, `is_cloud`, `Guarded` on `build`, E1/E2/E3 for **secrets only**, the redact keys and Spanish rule, the `Masked` notice (secrets), README pair, CHANGELOG | 280-360 | One-way only: nothing is ever restored |
| S2 | `pii::spans`, `Vault`, `SessionGuard` lifecycle in `Chats`, `Restorer`, I1/I2 wiring. Egress still produces **no** placeholders | 250-340 | The vault stays empty, so restore never changes anything |
| S3 | `map_text`, `reaches_network`, I3, the `restored` flag through `ToolCall`/`answers_itself`/host, the `[REDACTED]` write guard | 230-320 | Still nothing to restore. The approval gate exists before any restored value can |
| S4 | Turn PII on in E1/E2/E3, the personal count in the notice, the vault shared with workers, README pair, CHANGELOG | 150-230 | Turns on only once restore and the gate have shipped |

If S1 goes over 400 lines, split E2 and E3 into S1b. Restored data can never reach a network tool without the gate, because S3 ships before S4.

## Risks

- PII false positives in code (phone-like ids). Placeholders are deterministic, so the meaning holds.
- A user who types a literal `[EMAIL_1]` gets it rewritten to the vault value when the model echoes it back.
- Another spelling of the same value gets its own placeholder, so the model may not see they are the same person; accepted to keep restores exact.
- A side run that bypasses `run_turn`/`drive` would show placeholders. Checked: the summary run is a plain `Effect::ChatSend` (`src/app/summary.rs:98`) through `Chats::send` and `run_turn`, with `Tools::Off`, so E1 and I1 cover it; compaction goes through `send_background` (`runtime/chat.rs:786`) into the same `run_turn`. Tasks add tests that prove both.
- The engram worker (`runtime/engram/worker.rs:88-105`) is a `Transport::call` to the local engram HTTP server, not a tool dispatch. Its replies reach a model only inside `ChatRequest.memory`, which E1 masks. Tasks add a test for that.
- CLI engines' own built-in tools read files directly, which is a stated limit. The `clave:` prose false positive was accepted by the owner.

## Open Questions

Both resolved on 2026-12-08 by reading the code (main v1.51.0) and by owner decision.

- [x] **Does the app signal "new conversation in pane" to the runtime? No.**
  - New chat: `ListOutcome::New` (`src/app/history.rs:155-165`) closes the list and returns `Vec::new()`: no effect.
  - Resume: `on_resumed` (`src/app/history.rs:548-615`) calls `chat.resume_into` (`src/core/ai/chat/history.rs:250-286`) and returns only prompt, grant and folder effects. `StoreCmd::Resume` (`history.rs:171`) goes to the store, not to `Chats`.
  - Clear: no clear command exists in `src/app` (searched).
  - Pane close: `stop_effect` (`src/app.rs:3851-3864`) emits `ChatCancel`, `EndToolSession` only if `tool_session()`, and `BatchClose`. A chat "never gets `ClosePane`" (`app.rs:3852-3853`), and `Chats::end_session` (`runtime/chat.rs:1104`) does not touch a vault.
  - Decision: add `Effect::ResetGuard(pane)`, emitted at the new-chat point, in `on_resumed` and in `stop_effect`. `runtime.rs` (next to `Effect::EndToolSession`, `runtime.rs:2340`) calls `Chats::reset_guard(pane)`, which drops the vault and returns whether it held entries.
  - **Owner (2026-12-08, binding):** on new conversation or resume, when the dropped vault held at least one entry, the app shows `Entry::System` `personal data placeholders cleared for this conversation`. No line when the vault was empty or absent, and none on pane close or quit.
- [x] **Is `RunCommand`'s sandbox network-off? No (information only).**
  - Linux: the Landlock helper handles only `AccessNet::BindTcp`; the comment says outgoing connect is "not handled" and "stays open" (`src/runtime/jail.rs:257-263`).
  - Toolchain runs force `NetBind::Open` (`src/runtime/tools/runner.rs:217-223`); `--net-bind open` is the flag (`src/core/ai/jail.rs:1616-1617`).
  - macOS: `(allow network-outbound (remote ip "*:*"))` (`src/core/ai/jail/sbpl.rs:74`).
  - **Owner (2026-12-08, binding):** `RunCommand` stays in the forced-approval network-reach set whatever the sandbox does. Approval each time is acceptable.
