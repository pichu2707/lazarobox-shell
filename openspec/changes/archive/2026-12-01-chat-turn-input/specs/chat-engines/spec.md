# Delta: chat-engines (chat-turn-input)

## MODIFIED Requirements

### Requirement: CLI adapters are text-only
The `claude`, `codex` and `gemini` adapters MUST launch the CLI in a mode where its own tools cannot execute commands, edit files, browse or read files; the only tools it can call are the lazarobox tools served over MCP when tools are on (see lazarobox-mcp-server), each guarded by lazarobox's own approval. Design MUST verify, against each CLI's real `--help` and output, the flags and the output format that give that guarantee, and MUST pin them; if a CLI cannot be made safe, that adapter MUST be gated off (resolution `gated off`) instead of shipping, and if only the MCP injection cannot be verified the adapter MUST ship text-only. Flags are a first layer only; the guarantee that a CLI has the same reach as an API connection comes from the CLI jail (see below). The CLI MUST be started directly (no shell, no `sh -c`), with each argument a separate argv element, stdout and stderr piped, and no credential, token or key of the user or the engine added to its arguments or environment by lazarobox. The one exception is the per-chat lazarobox MCP session token, which is lazarobox's own and MUST NOT appear in argv. The conversation (system prompt for CLIs without a system-prompt flag, and every message) MUST travel on stdin, which is written and then closed; the one exception is a wired claude turn, whose conversation is the first stream-json user message and whose stdin stays open until its output ends (see Queued notes in a wired claude turn). argv MUST NEVER hold a message or history. lazarobox MUST NOT open for reading any credential or config file of the CLI; the CLI uses the user's own login. Holding a directory handle, or a handle on the claude config file, only to grant the jail access to it is not reading. The prompt text and the model name MUST be passed so they can never be read as an option (a message or model starting with `-` is data). For `codex` and `gemini` each turn MUST run with a private `CODEX_HOME` or `GEMINI_CLI_HOME` inside its wiped temp folder, holding only symlinks to the login files (for gemini also a `settings.json` with the login type and `context.memoryBoundaryMarkers`, and a `.env` rewritten with only its login keys), so that the CLI loads none of the user's global instruction files or skills; a turn that cannot prepare it MUST fail with a notice instead of using the real folder (#519, since 1.2.1). Model `default` MUST mean no model option. Text is streamed to the pane as the CLI produces it. A non-zero exit, a launch failure or empty output MUST end the turn with an error event carrying the CLI's sanitized, capped stderr summary. The system prompt MAY include the workspace context block (see prompt-profiles); it is text in the prompt and does not change the CLI's neutral empty cwd or its jail. The conversation context for each turn MUST be the system prompt plus the capped history (see Context window); a CLI session of its own is not used.

#### Scenario: Tools are disabled in argv [auto]
- GIVEN a fake `claude`, a fake `codex` and a fake `gemini` that record their argv
- WHEN a turn runs with each, with tools off
- THEN each recorded argv contains the design-pinned options that disable tools for that CLI

#### Scenario: Only lazarobox tools with tools on [auto]
- GIVEN the same fakes and tools on
- WHEN a turn runs with each
- THEN each argv or config keeps the CLI's own tools disabled and allows only the lazarobox MCP server

#### Scenario: No shell, no stdin [auto]
- GIVEN a fake CLI recording how it was started
- WHEN a turn runs with a prompt containing `; touch /tmp/x $(id) | cat`
- THEN the prompt arrives as data on stdin (never in argv), no shell process is involved, stdin is closed after the write and `/tmp/x` is not created

#### Scenario: A text-only claude turn closes stdin at once [auto]
- GIVEN a fake `claude` and a turn with tools off
- WHEN the turn runs
- THEN argv holds neither `--input-format` nor `--replay-user-messages`, stdin carries the plain transcript and is closed after the write

#### Scenario: Option injection [auto]
- GIVEN a user message `--dangerous-flag` and a model named `-m`
- WHEN a turn runs
- THEN neither is interpreted as an option by the adapter's argv construction

#### Scenario: Default model passes no model option [auto]
- GIVEN the model `default`
- WHEN the argv is built
- THEN it contains no model option

#### Scenario: Credentials never read [auto]
- GIVEN a home directory with decoy credential files for each CLI and a recording of file opens by the adapter
- WHEN a turn runs
- THEN no decoy file is opened for reading by lazarobox and no secret is present in argv or added environment

#### Scenario: Session token not in argv [auto]
- GIVEN a turn with tools on
- WHEN the argv and the process list are inspected
- THEN the lazarobox session token is in neither

#### Scenario: Failure becomes an error [auto]
- GIVEN a fake CLI that prints `boom` and an escape sequence on stderr and exits 1
- WHEN a turn runs
- THEN an error event carries `boom` with the escape sequence removed

#### Scenario: Gated off [auto]
- GIVEN an adapter whose tool-less mode is flagged unavailable
- WHEN the engine is resolved
- THEN the result is gated off and no process is started

#### Scenario: Injection unverified falls back to text [auto]
- GIVEN an adapter whose MCP injection is flagged unverified
- WHEN the engine is resolved and a turn runs
- THEN the engine is ready and the turn is text-only, identical to a turn with tools off

#### Scenario: A write request produces no file [manual]
- GIVEN each real CLI installed and logged in
- WHEN the message asks it to create a file in the current directory
- THEN the answer is text only and no file is created

## ADDED Requirements

### Requirement: Queued text of a running turn
While a chat turn runs, the app MUST hand the runtime the whole queue of the pane (see chat-pane, Turn input queue) each time it changes, as one text joined by a blank line (`Effect::ChatNotes`, none once the queue is empty), tagged with the turn id and with how many notes of the turn the app has seen taken. The runtime MUST keep it in a slot of that turn only: a text for a stale turn id, or for a pane with no running turn, MUST be dropped, and cancel, abort and replace MUST drop the slot with the turn. When the turn hands the model a queued text, it MUST report it with one `NoteTaken` event carrying that text, before the terminal event; `NoteTaken` is the user's own text, never part of the answer, and every consumer of the stream (chat, compaction, summary) MUST accept it. A snapshot that still starts with texts the turn already handed over, whose `NoteTaken` the app had not seen yet, MUST give only the text that follows them, and a snapshot that holds nothing new MUST hand over nothing. Only local tool loops (Ollama, llama.cpp with tools) and wired claude turns take a queued text; every other turn (text-only claude, codex, gemini, lmstudio, vllm, a turn without tools) MUST leave it in the app's queue for the turn end.

#### Scenario: A snapshot reaches its running turn only [auto]
- GIVEN a pane whose turn 2 is running
- WHEN the app hands a queue for turn 2 and then one for turn 1
- THEN the turn's slot holds the text for turn 2 and the text for turn 1 is dropped

#### Scenario: A snapshot with a delivered note in front gives only the new text [auto]
- GIVEN a local tool turn that already handed `a` to the model, and a snapshot `a`, blank line, `b` with no `NoteTaken` seen
- WHEN the next round's request is built
- THEN only `b` is added to it

### Requirement: Queued notes in the local tool loop
In the tool loop of Ollama and llama.cpp (see Ollama native tools, llama.cpp native tools), after a round's tool calls are executed and before the next request of the same turn, the loop MUST take the queued text of its turn, if any, and send it as a `role: user` message after that round's tool messages, after any reminder that round already carries (joined by a blank line). The loop MUST report `NoteTaken` for that text only once the request carrying it was answered (a final reply, answer text or tool calls); a request that fails MUST NOT report it, so the text stays queued. A text queued when the loop makes no further request MUST NOT be taken; it goes at the turn end. The same text queued again after the app saw it taken MUST go again. The delivered text is the user's: it is not a tool message and the rule that tool messages belong to the current turn only does not apply to it (see chat-pane, Turn input queue, for its place in later history).

#### Scenario: A note goes after the round's tool results [auto]
- GIVEN an Ollama tool turn whose first reply calls a tool, and `use the staging db` queued while the round runs
- WHEN the second request is sent
- THEN it carries, after the tool message, a `role: user` message `use the staging db`, and one `NoteTaken` `use the staging db` is reported once that request is answered

#### Scenario: The OpenAI wire takes it the same way [auto]
- GIVEN a llama.cpp tool turn and a note queued during a round
- WHEN the next request is sent
- THEN the note follows the tool message as a `role: user` message

#### Scenario: A note whose request fails is not taken [auto]
- GIVEN a note sent in a request that fails
- WHEN the turn ends
- THEN no `NoteTaken` is reported

#### Scenario: No further round, no note taken [auto]
- GIVEN a note queued during a reply that calls no tool
- WHEN the turn ends
- THEN no request carries it and no `NoteTaken` is reported

#### Scenario: A snapshot for another turn changes nothing [auto]
- GIVEN a local tool turn 4 whose tool call waits for the user, and a queue handed for turn 3
- WHEN the call is answered and the next request is sent
- THEN that request ends with the tool message, holds no queued text and no `NoteTaken` is reported

### Requirement: Queued notes in a wired claude turn
A claude turn with the lazarobox tools (wired) MUST add `--input-format stream-json --replay-user-messages` after its argv and write the conversation on stdin as one stream-json user message (`{"type":"user","message":{"role":"user","content":[{"type":"text","text":...}]}}`, newline-ended). Its stdin MUST stay open while the output runs and MUST close when the output ends. A queued text MUST be written as one more such user message only while claude is at a pause: from the start of one of its tool calls (a `content_block_start` with `tool_use`, or the `tool_use` block of an `assistant` line) until that call's `tool_result`, and with parallel calls until every result is back; a tool call of a sub-agent (`parent_tool_use_id` set) is no pause. Outside a pause nothing is written, so the queue stays the app's and Up can take a text back; a text queued during the final answer MUST NOT be written. A `user` line with `isReplay: true` and no `parent_tool_use_id` is claude's echo of a user message it took into the turn: the first echo of the conversation is not a note, and an echo of the next written note marks it taken. A taken note MUST be reported as `NoteTaken` only once the model answered after it (a text delta, a thinking delta or the final event), and never after a failure. When the output ends and a written note was never echoed, the process MUST be stopped at once, with no exit grace, so claude does not run it as another turn; no `NoteTaken` is reported and the text stays queued for the next turn. A text-only claude turn, a claude turn that falls back to text, and codex and gemini turns MUST NOT get these flags and MUST keep stdin written and then closed. The flags need no newer claude than `CLAUDE_MIN_VERSION`. Checked with claude 2.1.333.

#### Scenario: Wired argv and stdin [auto]
- GIVEN a claude turn with tools on
- WHEN the job is built
- THEN argv ends with `--input-format`, `stream-json`, `--replay-user-messages` and stdin is the conversation as one stream-json user message, a multi-line conversation included

#### Scenario: A note queued at claude's pause [auto]
- GIVEN a wired claude turn and `use the staging db` queued
- WHEN claude starts a tool call, echoes the note and the model answers
- THEN the note was written only after the tool call started, one `NoteTaken` `use the staging db` is reported before the final event and stdin closes when the output ends

#### Scenario: A note taken back before the pause is never written [auto]
- GIVEN a wired claude turn and a queued text taken back with Up before claude starts a tool call
- WHEN the turn ends
- THEN stdin held only the conversation and no `NoteTaken` is reported

#### Scenario: A note queued during the final answer is never written [auto]
- GIVEN a wired claude turn writing its final answer and a text queued
- WHEN the `result` line arrives
- THEN nothing but the conversation was written and no `NoteTaken` is reported

#### Scenario: A note claude never took stops the process at once [auto]
- GIVEN a wired claude turn with a note written at a pause that claude never echoes
- WHEN its output ends
- THEN no `NoteTaken` is reported and the process is stopped without the exit grace

#### Scenario: A note in a turn that fails is not taken [auto]
- GIVEN a wired claude turn that echoed a note and then failed
- WHEN the turn ends
- THEN no `NoteTaken` is reported

#### Scenario: Pauses follow claude's tool calls [auto]
- GIVEN the claude decoder of a wired turn
- WHEN a tool call starts, a second one starts, the first result comes back, then the second
- THEN it is pausing from the first start until the second result, and a sub-agent's tool call never makes it pause

#### Scenario: A real claude takes a note at a pause [manual]
- GIVEN a real claude 2.1.333 with the lazarobox tools and a note queued while claude thinks
- WHEN claude calls a lazarobox tool
- THEN the note shows as a user message after the tool result and the model answers it in the same turn
