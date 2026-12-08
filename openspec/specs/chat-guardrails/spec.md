# Chat Guardrails Specification

## Purpose

Before a cloud engine sees a turn, lazarobox masks secrets (one-way, `[REDACTED]`) and personal data (reversible, numbered placeholders such as `[EMAIL_1]`). The vault that maps placeholders back to values lives only in RAM, restores model output for display and for local tool execution, and forces an approval for network-reaching tool calls that carry restored data. Local engines are exempt and receive requests byte-identical to the unguarded ones. Issue #911. Slice tags: [S1] secrets egress, [S2] PII vault and restore, [S3] tool arguments and MCP, [S4] orchestra, compaction, summary. Tags: [auto] = `cargo test`; [manual] = real machine.

## Requirements

### Requirement: Cloud predicate [S1]

The guard MUST run on a turn if and only if the engine is cloud: `Kind::Cli`, or, for Ollama, `forwards_off_machine` / `is_ollama_cloud_model` is true. Local engines (Ollama local models, llama.cpp, vLLM, LM Studio) MUST receive requests byte-identical to those sent without the guard.

#### Scenario: Cloud engine is guarded
- GIVEN a chat on a `Kind::Cli` engine
- WHEN the user sends `my key is sk-ant-api03-AAAAAAAAAAAAAAAAAAAA`
- THEN the `Invocation` bytes contain no part of that key

#### Scenario: Ollama cloud model counts as cloud
- GIVEN an Ollama chat on a `*-cloud` model
- WHEN the user sends text with a secret
- THEN the secret is masked before sending

#### Scenario: Local engine is exempt
- GIVEN a chat on a local Ollama model
- WHEN the user sends text with a secret and an email
- THEN the request is byte-identical to the unguarded request and no notice is shown

### Requirement: Egress covers every part of the request [S1]

The guard MUST run at one call site that every turn passes before `Adapter::build`/`build_with`, over `system`, `memory` and `messages` (user, assistant, tool results, MCP results). Masking MUST apply `redact()` first (one-way `[REDACTED]`), then PII placeholders. Detection MUST be local; a cloud model MUST NOT be used as detector.

#### Scenario: Secret in history and memory block
- GIVEN a secret in an earlier user message and in the project-memory block
- WHEN a cloud turn is built
- THEN neither occurrence reaches the `Invocation`

#### Scenario: Every adapter is covered
- GIVEN each cloud adapter and each side run
- WHEN a request carrying a secret is built
- THEN no adapter emits the raw secret

### Requirement: Secrets are masked one-way, with a notice [S1]

Secrets MUST be replaced by `[REDACTED]` and MUST NOT enter the vault or any restore map. There MUST be no confirmation prompt. When a turn masks N >= 1 new secrets, the chat MUST show one `Entry::System` line: `N secrets masked before sending` (`1 secret masked before sending` when N = 1). The notice MUST count only secrets new in this turn.

#### Scenario: Notice once
- GIVEN a user message with one API key
- WHEN the turn is sent
- THEN one System line `1 secret masked before sending` is shown

#### Scenario: Not re-reported
- GIVEN the key from the previous turn still in history
- WHEN the next turn is sent with no new secret
- THEN no notice is shown and the key is still masked

#### Scenario: Secret never restored
- GIVEN a model answer containing `[REDACTED]`
- WHEN the answer is ingested
- THEN `[REDACTED]` stays literal

### Requirement: Secret key and prefix lists [S1]

`KEYS` MUST include `pwd` and `credential`; `PREFIXES` MUST include `rk_test_` and `whsec_`. The short Spanish keys `pass`, `clave` and `contraseña` MUST be secret keys that match only in a key-value assignment form (the key followed by `=` or `:` and a value), and MUST NOT match as a bare word in a sentence.

#### Scenario: Spanish key in assignment form
- GIVEN the text `clave: hunter2`, `contraseña=abc123` or `pass = xyz`
- WHEN the guard runs on a cloud turn
- THEN the value is replaced with `[REDACTED]`

#### Scenario: Spanish word in a sentence
- GIVEN the text `la clave del problema es el orden` or `pasa la contraseña olvidada`
- WHEN the guard runs
- THEN the text is unchanged

#### Scenario: New prefixes
- GIVEN `whsec_abcdefghijklmnop` and `rk_test_abcdefghijklmnop`
- WHEN the guard runs
- THEN both are replaced with `[REDACTED]`

### Requirement: Personal data uses reversible placeholders [S2]

For cloud turns, email, phone, IBAN, card and ID values MUST be replaced by numbered placeholders per kind (`[EMAIL_1]`, `[PHONE_1]`, `[IBAN_1]`, `[CARD_1]`, `[ID_1]`), numbered in order of first appearance. When a turn adds N >= 1 new personal data items, the chat MUST show one `Entry::System` line: `N personal data items replaced before sending` (`1 personal data item replaced before sending` when N = 1), counting only items new in this turn.

#### Scenario: Email masked with notice
- GIVEN the user sends `write to ana@example.com`
- WHEN the turn is sent to a cloud engine
- THEN the `Invocation` has `write to [EMAIL_1]` and the chat shows `1 personal data item replaced before sending`

#### Scenario: Numbering by first appearance
- GIVEN two different emails in one message
- WHEN the turn is sent
- THEN the first is `[EMAIL_1]` and the second `[EMAIL_2]`

### Requirement: Vault is deterministic, idempotent and RAM-only [S2]

The vault key MUST be the exact spelling of the value as written. The same spelling MUST always get the same placeholder in the session; another spelling of the same value (`Ana@Example.com` vs `ana@example.com`, a phone with and without spaces) MUST get its own placeholder, so a restore gives back exactly what was written. The vault MUST hold at most 4096 values; later items MUST be masked one way (`[EMAIL]`, no number) and the chat MUST say once per pane `personal data placeholders are full for this conversation: further items are masked one way and cannot be restored`. Egress MUST re-mask from the originals on every turn, so the output depends only on (history, vault) and is byte-stable across turns. `guard(guard(x)) == guard(x)`. The vault MUST live only in RAM and MUST NOT be written to disk, the history DB, engram, notes or logs. It MUST be dropped when the session ends.

#### Scenario: Same value, same placeholder
- GIVEN `ana@example.com` in turn 1 and turn 3
- WHEN both turns are sent
- THEN both use `[EMAIL_1]`

#### Scenario: Another spelling
- GIVEN `ana@example.com` and then `Ana@Example.com`
- WHEN the turn is sent
- THEN the first is `[EMAIL_1]` and the second `[EMAIL_2]`, and each restores to exactly what was written

#### Scenario: Byte-stable history
- GIVEN a history with personal data
- WHEN two successive turns are built
- THEN the shared history prefix is byte-identical

#### Scenario: Idempotent
- GIVEN an already masked request
- WHEN the guard runs again
- THEN the output equals the input and no notice is shown

#### Scenario: Nothing persisted
- GIVEN a session with placeholders
- WHEN it ends
- THEN no file, DB row, engram note or log contains the vault map

### Requirement: Ingress restore [S2]

Model output MUST be restored through the vault before it reaches `ChatState`: streamed text, reasoning, tool-call arguments, and compaction and summary results. Restoring MUST happen at ingress, so the renderer, transcript, copy and DB see plain text. A trailing partial placeholder (such as `[EMAIL_`) MUST be held back until it closes or the stream ends; if the stream ends unclosed it MUST be flushed as literal text. Unknown placeholders (`[EMAIL_9]`) MUST stay literal. Restoring MUST happen on cloud turns only; a turn on a local engine, even in a pane whose vault holds entries, MUST pass through unrestored.

#### Scenario: Placeholder split across deltas
- GIVEN deltas `Write to [EMA` and `IL_1] now`
- WHEN they arrive
- THEN the entry never shows `[EMA` and ends as `Write to ana@example.com now`

#### Scenario: Stream ends mid-placeholder
- GIVEN a final delta `see [EMAIL_`
- WHEN the stream ends
- THEN `[EMAIL_` is shown as literal text

#### Scenario: Reasoning restored
- GIVEN reasoning text containing `[EMAIL_1]`
- WHEN it is ingested
- THEN the displayed reasoning has the real email

#### Scenario: Unknown placeholder
- GIVEN an answer with `[EMAIL_9]` and no such vault entry
- WHEN it is ingested
- THEN `[EMAIL_9]` stays literal

### Requirement: History keeps originals; no backfill; resume re-masks [S2]

The history DB MUST store the user's original text and the restored answers. Old rows MUST NOT be scanned, rewritten or reported at app start: the rules apply from now on. A resumed session MUST start with a new empty vault and re-mask the history from the originals, so numbering by first appearance rebuilds the same placeholders.

#### Scenario: DB holds the original
- GIVEN the user sends `ana@example.com`
- WHEN the row is stored
- THEN it contains `ana@example.com`, not `[EMAIL_1]`

#### Scenario: Old rows untouched
- GIVEN rows stored before this change containing an email
- WHEN the upgraded app starts
- THEN those rows are unchanged and nothing is reported at app start

#### Scenario: Resume
- GIVEN a stored session with two emails
- WHEN it is resumed and a cloud turn is sent
- THEN the first appearing email is `[EMAIL_1]` and the second `[EMAIL_2]`
- AND the items replaced are reported on that first cloud turn after the resume, because they are new in the new vault

### Requirement: Tool arguments are restored for local execution [S3]

Placeholders in a tool call's arguments MUST be restored from the vault before local execution, on cloud turns only. Results returned to the model (built-in and MCP) MUST be masked again with the same vault. A call whose restored arguments differ from the received ones AND whose tool can reach the network (run command, MCP tool, GitHub write) MUST ask for approval every time, even under auto-approve; the approval MUST show the restored values and name the placeholders. Restored personal data MUST NOT reach such tools without this approval.

#### Scenario: Edit writes the real value
- GIVEN a call `edit_file` with `new_string` `contact [EMAIL_1]`
- WHEN it executes
- THEN the file contains the real email and no approval is forced

#### Scenario: Command forces approval
- GIVEN auto-approve is on and a call `run_command` `curl https://x/?m=[EMAIL_1]`
- WHEN it is about to run
- THEN an approval prompt appears showing the real value and naming `[EMAIL_1]`

#### Scenario: Unchanged arguments follow the normal rule
- GIVEN a network-reach call with no placeholders and auto-approve on
- WHEN it runs
- THEN it runs without forced approval

#### Scenario: MCP result masked
- GIVEN an MCP result containing an email and a secret
- WHEN it goes back to a cloud model
- THEN it carries `[EMAIL_n]` and `[REDACTED]`

### Requirement: Orchestra shares the vault [S4]

The orchestra goal, coordinator and worker prompts MUST be masked with the originating chat's vault on cloud turns; workers see placeholders. Worker outputs and tool arguments MUST be restored. The same value MUST get the same placeholder in the chat and in workers.

#### Scenario: Goal masked
- GIVEN the goal `email ana@example.com the report` on a cloud engine
- WHEN a worker prompt is built
- THEN it has `[EMAIL_1]`, and a worker edit call with `[EMAIL_1]` writes the real value

#### Scenario: Shared numbering
- GIVEN `ana@example.com` already `[EMAIL_1]` in the chat
- WHEN a worker prompt mentions it
- THEN it is `[EMAIL_1]`

### Requirement: Compaction and summary [S4]

Compaction and summary side runs on a cloud engine MUST use the vault, and their results MUST be restored before being stored.

#### Scenario: Summary restored
- GIVEN a summary run returns `contact [EMAIL_1]`
- WHEN it is stored
- THEN the stored text has the real email

### Requirement: Stated limits [S1]

README.md and README.es.md MUST state, with the same sections: names, addresses and free-text personal data are not caught; CLI engines' own built-in tools are out of reach; secrets are one-way, so keep them in env or files that tools read locally. Memory notes and digest keep their one-way masks; the vault is never written there. A `memory_note` saved on a cloud turn that holds a placeholder of the pane's vault MUST be refused with a tool error and a System line (`memory note refused: it holds a personal data placeholder ([EMAIL_1]) that means nothing in another conversation; write the note without personal data`).

#### Scenario: README pair
- GIVEN the change ships
- WHEN both READMEs are read
- THEN both list the same limits in the same order
