# Tasks: Chat turn input

Order: 0 (owner decisions), then PR1 (queue, turn-end delivery, no runtime change), PR2 (local tool loop mid-turn), PR3 (claude wired turns mid-turn), PR4 (docs, spec sync, archive). Each PR is one work unit under 400 production lines, stacked on the previous one.

## Review Workload Forecast

| Field | Value |
|-------|-------|
| Estimated changed lines (production) | PR1 ~250; PR2 ~200; PR3 ~180; PR4 docs |
| 400-line budget risk | Low per PR |
| Risk items | 1 (history ordering), 3 (reverses a chat-pane rule, claude adapter argv/stdin), 4 (app-to-turn channel) |

## 0. Owner decisions

- [x] 0.1 Decide open questions 1-4 of `proposal.md` and write the answers into the proposal and the deltas (2026-12-01: all four as proposed).

## 1. PR1: queue and turn-end delivery

- [x] 1.1 RED: `a_send_while_streaming_is_queued` (`src/app/app_tests/chat_queue.rs`) replaces the app test `a_send_while_streaming_is_refused_and_keeps_the_text`. The state's own `send` keeps refusing with `BUSY` (internal senders: delegate ask, resume, typed run notes, `app.rs:2013` never queue), so the core refusal tests stay as they are.
- [x] 1.2 Queue on `ChatState`, `SendOutcome::Queued` in `send_in` (`mod.rs:1799`), `BUSY` removed; `chat_submit` clears the composer on `Queued` (`src/app/chat.rs:707`).
- [x] 1.3 RED, then `LineKind::Queued` drawn after the entries (`transcript.rs:126-131`), styled in `src/ui/components/chat.rs`; `a_refused_send_keeps_the_scroll` (`transcript/tests.rs:542`) kept for a queued send.
- [x] 1.4 RED, then delivery at turn end in `App::on_chat` (`src/app.rs:3566`), in the order decided in 0.1 against `take_continue` and compaction.
- [x] 1.5 Edit/drop and Esc behaviour as decided in 0.1, with RED tests through `on_chat_key`.

## 2. PR2: local tool loop

- [x] 2.1 RED: a running Ollama tool turn with a note sends it as `role: user` after the tool messages of the next request (fake Ollama server).
- [x] 2.2 App-to-turn channel in `Chats` (`src/runtime/chat.rs:797-828`) keyed by turn id; `Effect::ChatNotes` carries the whole queue each time it changes (`None` once empty) into a per-turn slot; dropped on cancel, abort and replace; stale turn id ignored (RED).
- [x] 2.3 `rounds()` (`src/runtime/chat/ollama.rs:262`) takes pending notes into `ToolRound.nudge`; `StreamEvent::NoteTaken` back to the app; the app moves the text from the queue to a user entry before the streaming assistant entry.
- [x] 2.4 RED, then `sendable_indices` (`mod.rs:370`) keeps a delivered note in later history (stored as status `note`, merged into the user message before it so the engine never gets two user messages in a row).

## 3. PR3: claude wired turns

- [x] 3.1 RED: adapter test for `--input-format stream-json` and the NDJSON user envelope on stdin (`adapters.rs:599-640`, `cli_stdin` `:841-854`); raise `CLAUDE_MIN_VERSION` only if the flag needs it.
- [x] 3.2 Keep stdin open until `result` for wired turns (`src/runtime/chat/cli.rs:1665-1670`, `relay` `:1696-1729`); write a note as one more user line; close stdin on `result`; a note after `result` stays queued (RED with a fake claude script).
- [x] 3.3 Text-only claude turns unchanged (turn-end delivery), with a test.

## 4. PR4: docs and archive

- [x] 4.1 README and README.es (chat section), CHANGELOG `[Unreleased]`, key help if 0.1 adds a key. (PR1 already updates the chat key table and CHANGELOG for the queue, `↑` and Esc.) PR4: the claude row of both READMEs says `↑` can take the text back until claude's pause; the CHANGELOG entry gains the 8000-character cap, `queue full: wait for the answer or press Esc` and the queue kept beside a draft that does not fit. No key help change: `↑` is in the README key table, which is the single key reference.
- [x] 4.2 Sync `openspec/specs/chat-pane`, `chat-engines` (and `modal-input` if touched), archive the change. PR4: `chat-engines` and `modal-input` deltas written from the code (PR2, PR3, PR1), all three synced; archived as `2026-12-01-chat-turn-input`.
