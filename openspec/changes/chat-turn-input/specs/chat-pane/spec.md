# Delta: chat-pane (chat-turn-input)

## MODIFIED Requirements

### Requirement: Composer
The composer MUST accept typed characters, Backspace, Delete, Left, Right, Home and End, and insert a newline on the newline binding (see modal-input). A paste MUST be inserted as text and MUST NOT send the message. Control and format characters other than newline MUST be dropped on input and on paste, and CRLF MUST become a newline. The composer MUST hold at most 8000 characters; input beyond the cap is not accepted. Sending a message that is empty or only whitespace MUST do nothing. While a stream is running a send MUST NOT start a second stream: the composer text MUST move to the turn's queue, the composer MUST be cleared and the text MUST be drawn as a `queued` line after the transcript entries (see Requirement: Turn input queue). While a summary request holds the stream slot a send MUST be refused and the composer text kept, as before. A guidance-blocked send MUST keep the composer text. A composer text whose first token is exactly `/cd` MUST be handled as the folder command and not sent to the model (see chat-folder); `/cd` is the only composer command, and any other text starting with `/` is a normal message. A command that is refused keeps the composer text.

#### Scenario: Send while streaming is queued [auto]
- GIVEN a stream running and the composer holding `next`
- WHEN send is requested
- THEN no second ChatSend is emitted, the composer is empty, no user message is appended and a `queued` line reads `next`

## ADDED Requirements

### Requirement: Turn input queue
A queued text MUST NOT reach the history or the conversation store until it is delivered. It MUST be delivered at most once. When the running turn can take it (a local tool loop between tool rounds, or a claude turn with MCP tools before its `result` line), it MUST be delivered inside that turn and appear as a user message at that point. Otherwise it MUST be sent as the next turn when the running turn ends. Several queued texts MUST be delivered together as one user message, joined by a blank line, in the order typed. The joined queue MUST NOT exceed the composer cap: a send that would make it longer MUST be refused with `queue full: wait for the answer or press Esc` and the composer text kept. When the queue goes back to the composer (a cancel, or a turn-end send that was refused) and it does not fit beside the draft, it MUST stay queued with a system line, and no character MUST be dropped. A user message delivered inside a turn MUST stay in the history of later turns. A claude turn with MCP tools MUST get a queued text on its stdin only while it is at a pause (one of its tool calls started and the call's result is not back), so until then Up takes it back as with a local engine, and a text queued during claude's final answer MUST NOT be written to claude. The text MUST be shown as delivered only once claude echoed it and the model answered, and a text claude had not taken when its `result` line arrives MUST NOT start another claude turn (stdin closes and the process is stopped at once) and MUST stay queued for the next turn.

#### Scenario: Delivered between tool rounds [auto]
- GIVEN a local engine turn with tools, a tool round running, and `use the staging db` queued
- WHEN the round's tool results are sent back
- THEN the request carries a `role: user` message `use the staging db` after the tool messages, the `queued` line is gone and a user message `use the staging db` shows in the transcript

#### Scenario: Delivered inside a claude turn with tools [auto]
- GIVEN a claude turn with MCP tools running and `use the staging db` queued
- WHEN claude starts a tool call, then echoes `use the staging db` from its stdin and the model answers
- THEN nothing was written before the tool call started, one NoteTaken `use the staging db` is reported before the turn's end and stdin closes at the `result` line

#### Scenario: Taken back before claude's pause [auto]
- GIVEN a claude turn with MCP tools running and `use the staging db` queued
- WHEN Up takes it back before claude starts a tool call
- THEN nothing is written to claude and no NoteTaken is reported

#### Scenario: Queued during claude's final answer [auto]
- GIVEN a claude turn with MCP tools writing its final answer and `use the staging db` queued
- WHEN the `result` line arrives
- THEN nothing was written to claude, no NoteTaken is reported and the text stays queued for the next turn

#### Scenario: A text claude did not take stays queued [auto]
- GIVEN a claude turn with MCP tools that read `use the staging db` from its stdin but did not echo it
- WHEN its `result` line arrives
- THEN no NoteTaken is reported, the process is stopped without the exit grace and the text stays queued for the next turn

#### Scenario: Delivered at turn end [auto]
- GIVEN a text-only turn streaming and `and in Spanish` queued
- WHEN the turn ends
- THEN one ChatSend is emitted for a user message `and in Spanish` and the queue is empty

#### Scenario: Two queued texts go as one message [auto]
- GIVEN a stream running with `a` and then `b` queued
- WHEN the queue is delivered
- THEN one user message reads `a`, blank line, `b`

#### Scenario: A note delivered inside a turn stays in history [auto]
- GIVEN a turn that took the note `x` between tool rounds and then ended with an answer
- WHEN the next message is sent
- THEN the history sent to the engine holds one user message, the first user message then a blank line then `x`, then the answer, so the engine never gets two user messages in a row

#### Scenario: Esc returns the queue to the composer [auto]
- GIVEN a stream running, an empty composer and `later` queued
- WHEN Esc cancels the turn
- THEN the turn ends, nothing is sent, the queue is empty and the composer holds `later`

#### Scenario: Up takes the newest queued text back [auto]
- GIVEN a stream running, an empty composer and `a` then `b` queued
- WHEN Up is pressed
- THEN the composer holds `b`, the only `queued` line reads `a` and nothing is sent

#### Scenario: A turn end with a queued text drops the planned continuation [auto]
- GIVEN an orchestrator turn with a pending continuation and `stop here` queued
- WHEN the turn ends
- THEN one ChatSend is emitted for a user message `stop here` and the continuation is not started
