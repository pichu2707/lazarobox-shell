# Proposal: Chat turn input (write to the chat while a turn runs)

## Intent

Today Enter during a turn is refused: `ChatState::send_in` (`src/core/ai/chat/mod.rs:1799-1801`) pushes `BUSY` (`still answering: wait for it or press Esc to cancel`) and keeps the composer text. The user has to wait for the whole turn, or cancel it, to add something the agent needs.

Owner (2026-11-27, verbatim):

> "lo que tenemos que tener en cuenta que podamos escribir y haya pequeñas pausas donde quizás pueda tener esa información adicional que se le entraga al agente a través del chat"

To the first sketch (queue on Enter, local engines at the next tool pause, CLIs at turn end, editable while queued), verbatim:

> "sí, vamos con eso, pero aquí en el CLI tu haces pausas donde puedo meter el texto, no podemos aprovecharlo en lazarobox?"

Checked on 2026-11-27 with Claude Code 2.1.332: `claude -p --input-format stream-json --output-format stream-json --verbose`, a second user message written to stdin 4 s into a turn with two `sleep 8` tool calls reached the model inside the same turn (`num_turns` 3, the final text followed the second message).

## Scope

In:

- Enter during a turn queues the composer text instead of refusing it. The queued text shows in the transcript as a `queued` line and can be taken back to edit or drop while it waits.
- Local tool loop (Ollama and llama.cpp with tools, `src/runtime/chat/ollama.rs:223-394`): a queued message is delivered at the next pause between tool rounds, as a `role: user` message after the round's tool results.
- claude CLI, wired turns (MCP tools): delivered mid-turn as a stream-json user message on stdin.
- Every other turn (text-only claude, codex, gemini, LM Studio, vLLM, a turn without tools): delivered when the turn ends, as the next turn.
- Esc/Ctrl+C keep cancelling the turn.

Out:

- Queueing while an approval is pending: Enter answers the approval there (`src/app/chat.rs:271`), unchanged.
- codex mid-turn input: not checked (codex is not installed on the PC where this was written). Turn end until a check shows otherwise.
- gemini mid-turn input: gemini 0.66.0 has no `--input-format`; only `--acp` (Agent Client Protocol), one prompt per session at a time. Turn end.

## Approach

### Queue (core, no runtime change)

- `ChatState` gets a queue of pending texts. `send_in` with a non-idle phase moves the composer text to the queue (`SendOutcome::Queued`) instead of `BUSY`; the composer clears.
- The transcript draws each queued text after the entries, beside the trailing waiting line (`transcript::layout`, `src/core/ai/chat/transcript.rs:126-131`), as a new `LineKind::Queued` with the label `queued`.
- Nothing reaches the outbox (`mod.rs:1810`) or history until delivery.
- At turn end (`App::on_chat`, `src/app.rs:3566`, `finished`), a non-empty queue is sent as the next turn through the normal `send` path.

### Mid-turn delivery (runtime)

- New app-to-turn channel: `Chats` keeps, per running turn, a sender of user notes tagged with the turn id. A new effect (`Effect::ChatNote`) delivers a queued text to the running turn; a stale turn id is dropped. Cancel, abort and replace drop the channel.
- Local loop: before each new request in `rounds()` (top of the `while` at `ollama.rs:262`), pending notes are taken and sent as the `nudge` of the last `ToolRound` (`ToolRound.nudge` already sends `{"role":"user"}` after the tool messages, `adapters.rs:404-406`, `:449`). When the loop has no further round, the note stays queued and goes at turn end.
- claude wired turns: add `--input-format stream-json`, write the history as one NDJSON user-message envelope (`cli_stdin`, `adapters.rs:841-854`), and keep stdin open until the `result` line instead of `shutdown()` right after writing (`src/runtime/chat/cli.rs:1665-1670`). A note is written as one more user-message line. After `result`, stdin closes; a note that arrives later stays queued for the next turn. Implemented (PR3, checked with Claude Code 2.1.333): `--replay-user-messages` echoes each stdin user message when claude takes it into the turn (a note written 2 s into a turn came back only after the first tool result, 6 s later), and NoteTaken goes once that echo came and the model answered. A message claude has read but not taken when `result` arrives starts a second turn even with stdin closed at `result` (observed), so a written note with no echo stops the process at once, with no exit grace, and stays queued for the next turn. Owner decision (2026-12-01, "Write only at a pause"): the queued text is written only while claude is at a pause, from the start of one of our tool calls (`content_block_start` with `tool_use`, or the repeated `assistant` message) to its `tool_result`; until then the slot is the app's and `Up` can take the text back, and a text queued during the final answer is never written and goes at turn end.
- The runtime answers each delivery with an event (`StreamEvent::NoteTaken`) so the app moves the text from the queue into the transcript as a user line at that point.

### History

- `sendable_indices` (`mod.rs:370`) drops a user message not followed by an assistant one. A note delivered mid-turn is stored as a user entry before the turn's assistant answer, and `sendable_indices` keeps consecutive user messages when the later one is followed by an answer, so the note stays in later history.
- `Phase::Streaming` assumes the last message entry is the assistant message being written (`mod.rs:329-333`). The delivered note is inserted before that entry, not after it.

## Owner decisions (2026-12-01, each answered with the recommended option)

1. **Edit or drop a queued message.** Decided: Up with an empty composer takes the newest queued text back into the composer (it leaves the queue); Enter queues it again, clearing the composer drops it.
2. **Several queued messages.** Decided: delivered together as one user message, joined by a blank line, in the order typed.
3. **Esc while messages are queued.** Decided: Esc cancels the turn and puts the queued texts back in the composer (joined as in 2), so nothing typed is lost and nothing is sent unasked.
4. **Order at turn end.** A turn end can also start an orchestrator continuation (`take_continue`, `mod.rs:975`), release held pane output (`pane-execution`, spec line 326) or start compaction (`app.rs:3609`). Decided: a queued message goes first and replaces the continuation (the user's new words decide what happens next); compaction is skipped as any send does today (`mod.rs:1886`); held pane output is released by the new user message as the spec already says.

## Risks

- Item 4 (concurrency): a new app-to-turn channel, notes racing the turn end, stale turn ids.
- Item 3 (contracts): reverses the chat-pane rule "While a stream is running a send MUST be refused"; the claude adapter's argv and stdin change.
- Item 1 (stored data): history ordering of a mid-turn note; a note must never be lost or stored twice.

## Specs touched

- `chat-pane`: Composer requirement (queue instead of refusal), new queued line, delivery and cancel scenarios.
- `chat-engines`: mid-turn note in the local tool loop and claude wired turns (delta added in the tasks phase).
- `modal-input`: Up in the chat composer with an empty composer (decision 1).
