# Chat Pane Specification

## Purpose

The chat pane is a second kind of pane. It lives in the tile tree next to shell panes, owns its own conversation state (composer, transcript, stream), and talks to the engine assigned to the `chat` task (see chat-engines). It shows plain text and fenced code blocks only and does not see terminal output. Persistence is in chat-history, prompts in prompt-profiles, key routing in modal-input. Tags: [auto] = `cargo test` (pure state machine, fake engine, `TestBackend`); [manual] = real machine.

Terms: "idle" = no stream running; "streaming" = a request was sent and the answer is not finished; "system line" = a transcript line produced by lazarobox (error, notice, marker). System lines are never stored in the database and never sent to the model. "Origin cwd" = the effective cwd of the pane the chat was opened from. "Reasoning" = engine thinking text delivered as thinking deltas, separate from the answer (see chat-engines); it is shown but never stored and never sent back to an engine (see chat-history).

## Requirements

### Requirement: Chat pane kind and opening
`Ctrl+Space c` MUST open a chat: it splits the focused pane to the right exactly like `w v` (same minimum-size refusal, same focus rule), and the new pane is a chat pane. No shell is spawned and no PTY exists for it. The chat MAY be opened from a shell pane or from a chat pane, and several chat panes MAY exist at once in any tab. Opening a chat records the chat folder (the effective cwd of the pane it was opened from, or the current folder of the chat it was opened from), requests an engine detection run (single flight, see ai-engine-detection) and, when the folder is `$HOME`, `/` or unknown, shows the folder picker (see chat-folder) before the conversation list; otherwise it shows the conversation list directly (see chat-history).

#### Scenario: Open from a shell pane [auto]
- GIVEN one shell pane in TERMINAL
- WHEN `Ctrl+Space` then `c` are pressed
- THEN two panes exist side by side, the new pane is a focused chat pane, no SpawnPane effect is emitted and mode is TERMINAL

#### Scenario: Refused when too small [auto]
- GIVEN a focused pane already at the minimum size in the split direction
- WHEN `Ctrl+Space` then `c` are pressed
- THEN the layout is unchanged and no chat pane exists

#### Scenario: Several chats [auto]
- GIVEN a chat pane focused
- WHEN `Ctrl+Space` then `c` are pressed
- THEN a second, independent chat pane exists and each has its own composer and transcript

#### Scenario: Opening requests detection [auto]
- GIVEN no detection run in flight
- WHEN a chat pane is opened
- THEN exactly one detection run is requested; with a run in flight none is requested

#### Scenario: Chat in a real session [manual, Kitty]
- GIVEN the app in Kitty
- WHEN `Ctrl+Space c` is pressed
- THEN a chat pane appears beside the shell and typing goes to the chat, not to the shell

#### Scenario: Broad folder shows the picker [auto]
- GIVEN a shell pane whose cwd is `$HOME`
- WHEN `Ctrl+Space` then `c` are pressed
- THEN the chat pane shows the folder picker and detection is still requested once

#### Scenario: Project folder skips the picker [auto]
- GIVEN a shell pane whose cwd is an acceptable project folder
- WHEN a chat is opened
- THEN the conversation list is shown and no picker exists

### Requirement: Pane content layout
A chat pane MUST show the transcript above and the composer below. The composer MUST grow with its content up to 5 rows and MUST never take the transcript below 1 row. All text MUST be drawn through styled spans of already sanitized text; model output MUST NOT be written to the terminal as raw bytes. Rendering MUST NOT panic at any pane size down to 1x1.

#### Scenario: Transcript and composer [auto, TestBackend + insta]
- GIVEN a chat with one user and one assistant message and an empty composer
- WHEN rendered in a 40x12 pane
- THEN the transcript is above and the composer row is at the bottom, with user and assistant messages visually distinct

#### Scenario: Composer growth is capped [auto]
- GIVEN a composer holding 9 lines in a pane 20 rows high
- WHEN rendered
- THEN the composer uses 5 rows and the transcript keeps the remaining rows

#### Scenario: Tiny pane [auto]
- GIVEN a chat pane of any size from 1x1 to 10x2
- WHEN rendered, with and without a stream running
- THEN nothing panics

### Requirement: Composer
The composer MUST accept typed characters, Backspace, Delete, Left, Right, Home and End, and insert a newline on the newline binding (see modal-input). A paste MUST be inserted as text and MUST NOT send the message. Control and format characters other than newline MUST be dropped on input and on paste, and CRLF MUST become a newline. The composer MUST hold at most 8000 characters; input beyond the cap is not accepted. Sending a message that is empty or only whitespace MUST do nothing. While a stream is running a send MUST NOT start a second stream: the composer text MUST move to the turn's queue, the composer MUST be cleared and the text MUST be drawn as a `queued` line after the transcript entries (see Requirement: Turn input queue). While a summary request holds the stream slot a send MUST be refused and the composer text kept, as before. A guidance-blocked send MUST keep the composer text. A composer text whose first token is exactly `/cd` MUST be handled as the folder command and not sent to the model (see chat-folder); the other user-only composer commands are the ones this spec names in their own requirements (`/cost`, `/feedback`, `/github`, `/agents`, and those of other capabilities); any other text starting with `/` is a normal message. A command that is refused keeps the composer text.

#### Scenario: Type and send [auto]
- GIVEN an idle chat with a ready engine and the composer holding `hello`
- WHEN send is requested
- THEN a user message `hello` is appended, the composer is empty and a ChatSend effect names the pane

#### Scenario: Newline does not send [auto]
- GIVEN the composer holding `a`
- WHEN the newline binding is used and `b` is typed
- THEN the composer reads `a`, newline, `b` and no ChatSend is emitted

#### Scenario: Paste is not a send [auto]
- GIVEN an idle chat
- WHEN a paste of `x\r\ny\u{1b}[31m` arrives
- THEN the composer holds `x`, newline, `y[31m` (the ESC is dropped) and no ChatSend is emitted

#### Scenario: Blank send is ignored [auto]
- GIVEN the composer holding `   `
- WHEN send is requested
- THEN no message is added and no effect is emitted

#### Scenario: Send while streaming is queued [auto]
- GIVEN a stream running and the composer holding `next`
- WHEN send is requested
- THEN no second ChatSend is emitted, the composer is empty, no user message is appended and a `queued` line reads `next`

#### Scenario: Composer cap [auto]
- GIVEN the composer holding 8000 characters
- WHEN another character is typed
- THEN the composer is unchanged

#### Scenario: Slash command is not sent [auto]
- GIVEN an idle chat with a ready engine and the composer holding `/cd /w/proj`
- WHEN send is requested
- THEN no ChatSend effect is emitted and no user message is appended

#### Scenario: Other slash text is sent [auto]
- GIVEN the composer holding `/usr/bin is where?`
- WHEN send is requested
- THEN a user message is appended and ChatSend is emitted

### Requirement: Stream lifecycle
A send MUST append the user message, show a waiting state and start one request. Until the first byte arrives the pane MUST show `waiting for the model…`, and when the first byte has not arrived after 3 seconds it MUST show `still waiting for the model…` instead (a cold model load is not a hang). The line MUST name what the turn waits for: `waiting for your answer…` while an approval is pending, `running <tool>…` while a tool call has no result yet, and the model otherwise. For a server engine the model wait line, once the runtime clock has said it is slow, MUST add the whole seconds that clock has run and the first-byte limit it reads (`still waiting for the model… 45s (gives up at 120s)`; once the runtime reports a read, the limit MUST be the idle limit counted from the last reported read, e.g. `gives up at 73s`, at most the total limit of the turn, and MAY be up to one second low because reports are throttled; a read report MUST NOT end the wait or count as a byte of the answer; the first seconds of a new request inside a turn MAY still show the limit of the previous one), counted from that event, not from the send, and only while the line waits for the model (never under an approval or a running tool); it MUST drop the limit, then the seconds, when the pane is too narrow, and MUST NOT change its row count. A CLI engine MUST show neither seconds nor limit. Each text delta MUST be appended to the assistant message in arrival order and drawn incrementally. A final event MUST finish the message, return the pane to idle and persist the exchange (see chat-history). An error MUST add an error system line, keep any partial text received before it, and return the pane to idle. A stream that ends without a final event (cut stream) MUST keep the partial text, add the system line `stream interrupted`, and return to idle. A pane MUST run at most one stream at a time; several chat panes MAY stream at once.

#### Scenario: First-byte wait [auto]
- GIVEN a send was issued and no byte arrived
- WHEN 1 second passes, then 3 seconds
- THEN the pane shows `waiting for the model…` and then `still waiting for the model…`

#### Scenario: Deltas in order [auto]
- GIVEN a stream waiting for its first byte
- WHEN the deltas `Hel`, `lo` and then the final event arrive
- THEN the assistant message reads `Hello`, the pane is idle and the waiting text is gone

#### Scenario: Error keeps partial text [auto]
- GIVEN a stream that delivered `Hel`
- WHEN an error event `connection reset` arrives
- THEN the assistant text `Hel` is kept, an error system line is shown, the pane is idle and the composer accepts a new message

#### Scenario: Error before any text [auto]
- GIVEN a send waiting for its first byte
- WHEN an error event arrives
- THEN no empty assistant message remains, an error system line is shown and the pane is idle

#### Scenario: Cut stream [auto]
- GIVEN a stream that delivered `Hel` and then the connection closes without a final event
- WHEN the end of the stream is detected
- THEN `Hel` is kept, the system line `stream interrupted` is shown and the pane is idle

A turn MUST NOT end silently. When the final event arrives and the model sent no text since its last tool call (it may have sent text before it), the pane MUST add the system line `the model sent no answer after its last tool call`, unless a notice or error line of that stretch (an empty-answer or stopped notice, the tool limit, a failure, an interrupt, too long, a jail refusal) already says why; a turn with no text at all keeps `the model sent no answer`. When a turn ends with at least one command of that turn typed into a pane and not run (typed by `auto`, or by `y` when `run` could not run it), the pane MUST add one system line, `waiting for you: press Enter in pane N to run it, then send a message to go on`, with the pane number of the last such command and never the command text. The line is display-only: it is never stored and never sent to a model. When the typed line is followed (see the resume of a typed command), the chat goes on by itself after the user's Enter, and the line says `going on with the output of pane N` only after the note was sent; a pane label in these lines is the number the model was told when it typed the command. Otherwise nothing resumes the turn after the Enter; the user sends a message.

#### Scenario: Empty last round after a tool call [auto]
- GIVEN a turn whose model sent text, then a tool call and its result
- WHEN the final event arrives with no text after that call
- THEN the system line `the model sent no answer after its last tool call` is shown once

#### Scenario: Command typed and not run [auto]
- GIVEN a turn in which a command was typed into pane 2 and not run
- WHEN the turn ends
- THEN the system line `waiting for you: press Enter in pane 2 to run it, then send a message to go on` is shown and it does not contain the command

#### Scenario: Error lines are not context [auto]
- GIVEN a conversation that ended with an error system line
- WHEN the next message is sent
- THEN the history given to the engine contains no system line

#### Scenario: Two chats stream independently [auto]
- GIVEN two chat panes each streaming
- WHEN a delta arrives for the first
- THEN only the first transcript changes

### Requirement: Stream phase
A chat pane with a running stream MUST expose a phase, a start instant and the model of the request as sent. The phase is `thinking` from the send until the first non-empty text delta arrives (this covers waiting for the first byte and a stream that has only delivered reasoning), and `answering` from the first non-empty text delta until the terminal event. An idle pane has no phase. The statusline reads these values (see statusline). The pane's own waiting texts are unchanged: `waiting for the model…` and, after 3 seconds without a first byte, `still waiting for the model…`; a thinking delta counts as the first byte, after which the waiting text is replaced by the reasoning block.

#### Scenario: Phase while waiting [auto]
- GIVEN a send was issued and no byte arrived
- WHEN the phase is read, and again after 3 seconds
- THEN it is `thinking` both times, and the pane shows `waiting for the model…` and then `still waiting for the model…`

#### Scenario: Phase with reasoning only [auto]
- GIVEN a stream that delivered only thinking deltas
- WHEN the phase is read
- THEN it is `thinking`

#### Scenario: Phase flips on the first answer text [auto]
- GIVEN a stream in phase `thinking` that delivered reasoning
- WHEN the first non-empty text delta arrives
- THEN the phase is `answering` and stays so until the terminal event

#### Scenario: No phase when idle [auto]
- GIVEN a stream that ends by final, by error, by cut stream or by cancel
- WHEN the terminal event is handled
- THEN the pane has no phase, no start instant and no streaming flag

#### Scenario: Thinking delta replaces the waiting text [auto]
- GIVEN a stream showing `still waiting for the model…`
- WHEN the first thinking delta arrives
- THEN the waiting text is gone and the reasoning block is drawn

#### Scenario: Request model is kept [auto]
- GIVEN a send with model `llama3:8b` and the `chat` assignment changed in the menu while it streams
- WHEN the pane is read
- THEN it still reports `llama3:8b` for that stream

### Requirement: Reasoning block
When an engine sends thinking deltas, the pane MUST draw the reasoning of the turn in the transcript, before that turn's answer, as plain text in the `text_muted` style, every line prefixed by the gutter `┊ `, growing incrementally while it streams. Reasoning text is sanitized with the same sanitizer rules as answer text (its own sanitizer state), wrapped at the pane width less the gutter, and shown literally: no markdown and no fences are interpreted. Reasoning is not a message: it does not count toward the 400 messages per conversation and is not part of yank. When the first non-empty text delta of the turn arrives, or the final event arrives with no answer text, the block MUST collapse once into the single line `▸ reasoning (N.Ns)`, where N.N is the seconds from the first thinking delta to the collapse, with one decimal. The toggle key (Ctrl+R, see modal-input) MUST expand the most recent reasoning block of the conversation, showing the line `▾ reasoning (N.Ns)` followed by the gutter-prefixed dimmed text, and collapse it again on the next press; it does nothing while that reasoning is still streaming or when there is no reasoning. A block is collapsed by default. A thinking delta that arrives after the block collapsed MUST be dropped. A turn with no thinking delta MUST draw no reasoning line, and the pane renders exactly as before for engines without reasoning.

If the stream is cut, cancelled or fails while reasoning is streaming, the partial reasoning MUST be kept and collapsed to the same single line, and the existing outcome is unchanged: cancel shows no new system line, an error shows its error system line, a cut stream shows `stream interrupted`; no empty assistant message remains when no answer text arrived.

#### Scenario: Reasoning streams dimmed with a gutter [auto, TestBackend + insta]
- GIVEN a stream that delivered thinking deltas `Let me` and ` check`
- WHEN rendered
- THEN the transcript shows `┊ Let me check` in `text_muted` above the (empty) answer, and a further thinking delta extends that text

#### Scenario: Collapse on the first answer text [auto, TestBackend + insta]
- GIVEN reasoning that streamed for 2.3 seconds (injected clock)
- WHEN the first text delta `Hi` arrives
- THEN the reasoning lines are replaced by the single line `▸ reasoning (2.3s)` followed by the answer `Hi`

#### Scenario: Collapse on final with no answer text [auto]
- GIVEN reasoning that streamed for 1.0 seconds and no text delta
- WHEN the final event arrives
- THEN the block shows `▸ reasoning (1.0s)`, no empty assistant message exists and the pane is idle

#### Scenario: Toggle expands and collapses [auto, TestBackend + insta]
- GIVEN a collapsed block `▸ reasoning (2.3s)` over the reasoning `Let me check`
- WHEN the toggle key is pressed, and then pressed again
- THEN the transcript first shows `▾ reasoning (2.3s)` followed by `┊ Let me check` dimmed, and then the single collapsed line again

#### Scenario: Toggle while streaming reasoning does nothing [auto]
- GIVEN a stream whose reasoning is still streaming
- WHEN the toggle key is pressed
- THEN the transcript is unchanged and the block collapses only when the answer text arrives

#### Scenario: Toggle with no reasoning [auto]
- GIVEN a conversation with no reasoning block
- WHEN the toggle key is pressed
- THEN nothing changes and no effect is emitted

#### Scenario: Late thinking delta dropped [auto]
- GIVEN a block that collapsed because answer text arrived
- WHEN another thinking delta arrives in the same turn
- THEN the block text, the answer and the collapsed line are unchanged

#### Scenario: Reasoning is literal text [auto]
- GIVEN thinking text containing a line starting with three backticks, `# heading` and `*bold*`
- WHEN rendered streaming and expanded
- THEN all of it is shown literally behind the gutter with no code styling and no panic

#### Scenario: Reasoning is sanitized [auto]
- GIVEN a thinking delta `a\u{1b}[31mb` and another `c\u{1b}]0;t\u{07}d`
- WHEN the block is rendered expanded
- THEN it reads `┊ abcd` with no control or escape characters

#### Scenario: Engine without reasoning [auto, TestBackend + insta]
- GIVEN a stream with only text deltas
- WHEN rendered at every step
- THEN no reasoning line appears and the snapshots equal those of the pane without this requirement

#### Scenario: Cancel while thinking [auto]
- GIVEN a stream that delivered only reasoning `Let me`
- WHEN cancel is requested
- THEN a ChatCancel effect is emitted, the reasoning is kept as the collapsed line `▸ reasoning (N.Ns)`, no empty assistant message remains, no new system line is added and the pane is idle

#### Scenario: Error while thinking [auto]
- GIVEN a stream that delivered only reasoning `Let me`
- WHEN an error event `connection reset` arrives
- THEN the reasoning is kept collapsed, the usual error system line is shown, no empty assistant message remains and the pane is idle

#### Scenario: Cut stream while thinking [auto]
- GIVEN a stream that delivered only reasoning and then the connection closes without a final event
- WHEN the end of the stream is detected
- THEN the reasoning is kept collapsed, the system line `stream interrupted` is shown and the pane is idle

#### Scenario: Reasoning is not yanked [auto]
- GIVEN a conversation whose last turn had reasoning and the answer `hello`
- WHEN Ctrl+Y and Ctrl+B are pressed
- THEN the clipboard text is `hello` (or the code block) and never contains reasoning

#### Scenario: Reasoning follows the scroll rules [auto]
- GIVEN a transcript at the bottom, and another scrolled up
- WHEN thinking deltas that add lines arrive
- THEN the first follows the bottom and the second stays pinned, as for answer text

#### Scenario: Two chats reason independently [auto]
- GIVEN two chat panes each streaming reasoning
- WHEN a thinking delta arrives for the first
- THEN only the first transcript changes

#### Scenario: Tiny pane with reasoning [auto]
- GIVEN a pane from 1x1 to 10x2, streaming reasoning, collapsed and expanded
- WHEN rendered
- THEN nothing panics

### Requirement: Cancel
Cancel MUST stop the stream of the focused chat pane, keep the partial answer in the transcript, mark it as cancelled, persist it as a partial message, return the pane to idle and emit a ChatCancel effect so the engine stops (server: socket closed; CLI: child killed, see chat-engines). Events of a cancelled stream that arrive afterwards MUST be dropped. Cancel on an idle pane MUST do nothing. Ctrl+C on an idle chat pane MUST NOT quit the app and MUST NOT write to any PTY.

#### Scenario: Cancel keeps the partial answer [auto]
- GIVEN a stream that delivered `Hel`
- WHEN cancel is requested
- THEN the assistant text `Hel` stays with a cancelled mark, a ChatCancel effect is emitted and the pane is idle

#### Scenario: Late events dropped [auto]
- GIVEN a cancelled stream
- WHEN a late delta, final or error event for it arrives
- THEN the transcript and the state are unchanged

#### Scenario: Cancel while waiting [auto]
- GIVEN a send waiting for its first byte
- WHEN cancel is requested
- THEN a ChatCancel effect is emitted, no empty assistant message remains and the pane is idle

#### Scenario: Cancel while idle [auto]
- GIVEN an idle chat pane
- WHEN cancel is requested
- THEN nothing changes and no effect is emitted

#### Scenario: Ctrl+C idle never quits [auto]
- GIVEN an idle focused chat pane in TERMINAL
- WHEN Ctrl+C is pressed
- THEN no Quit and no WritePty effect is emitted and the state is unchanged

### Requirement: Transcript content
The transcript MUST show messages as plain text, wrapped at the pane width, and fenced code blocks (lines between a line starting with three backticks and the next such line) drawn in a distinct style without the fence lines' backticks being interpreted further. No other markdown MUST be interpreted: `*`, `#`, `|` and the like are shown literally. An unclosed fence MUST render the rest of the message as code and MUST NOT panic, including while the message is still streaming. System lines MUST be visually distinct from messages.

#### Scenario: Code block [auto, TestBackend + insta]
- GIVEN an assistant message with text, a fenced block of two lines, and more text
- WHEN rendered
- THEN the two code lines use the code style and the surrounding text uses the plain style

#### Scenario: No other markdown [auto]
- GIVEN an assistant message `**bold** # title | a | b |`
- WHEN rendered
- THEN the text appears literally, unstyled

#### Scenario: Unclosed fence while streaming [auto]
- GIVEN a streaming message that so far reads `ok` then a line starting with three backticks and one code line
- WHEN rendered
- THEN the code line uses the code style and nothing panics

#### Scenario: Long line wraps [auto]
- GIVEN a message line longer than the pane width
- WHEN rendered
- THEN the line wraps within the pane and no row is drawn outside it

### Requirement: Transcript scrolling
PageUp and PageDown MUST scroll the transcript by one page. The transcript MUST also scroll by lines: one line per `j`/`k` in COPY, half a page per Ctrl+d/Ctrl+u in COPY, to the top and bottom with `gg` and `G` in COPY (see modal-input, Chat COPY keys), and 3 lines per mouse wheel step (see mouse-input), up or down. Line, half-page and wheel steps are computed on the rendered (wrapped) lines. While the view is at the bottom it MUST follow new deltas. While scrolled up the view MUST stay on the same content when deltas arrive. Reaching the bottom by a scroll step (wheel down, `j`, `G` or a page) puts the view back in follow mode. Sending a message MUST return the view to the bottom. Scrolling MUST clamp at both ends, and a transcript shorter than the viewport does not scroll.

#### Scenario: Follow at the bottom [auto]
- GIVEN the view at the bottom
- WHEN deltas make the transcript longer
- THEN the last line stays visible

#### Scenario: Pinned when scrolled up [auto]
- GIVEN the view scrolled up 10 lines
- WHEN 5 more lines of delta arrive
- THEN the same content stays visible

#### Scenario: Send returns to the bottom [auto]
- GIVEN the view scrolled up
- WHEN a message is sent
- THEN the view is at the bottom

#### Scenario: Page keys still scroll by page [auto]
- GIVEN a long transcript at the bottom with a 20-line viewport
- WHEN PageUp is pressed
- THEN the view moves up one page

#### Scenario: Line step [auto]
- GIVEN a long transcript at the bottom
- WHEN the line-up step is applied once and the line-down step once
- THEN the view is 1 line above the bottom, then at the bottom again

#### Scenario: Wheel step is 3 lines [auto]
- GIVEN a long transcript at the bottom
- WHEN one wheel-up event arrives
- THEN the view is 3 lines above the bottom

#### Scenario: Line steps clamp [auto]
- GIVEN the view 2 lines above the bottom
- WHEN a wheel-down event arrives
- THEN the view is at the bottom (not below) and follows new deltas

#### Scenario: Wrapped lines count as lines [auto]
- GIVEN a message line that wraps into 3 rendered lines
- WHEN the line-up step is applied 3 times from below it
- THEN the whole wrapped message has been scrolled through

#### Scenario: Half page [auto]
- GIVEN a 20-line transcript viewport
- WHEN a half-page step is applied
- THEN the view moves 10 lines

#### Scenario: Short transcript [auto]
- GIVEN a transcript shorter than the viewport
- WHEN any scroll step is applied
- THEN nothing changes

### Requirement: Engine guidance states
Before a message is sent, and again on every send attempt, the engine for the chat task MUST be resolved (see chat-engines). When the engine is not ready the pane MUST show a guidance state in the transcript area and MUST NOT send anything; the composer text is kept. The engine MUST NEVER be switched silently: no other engine is tried and the assignment is never changed. The guidance MUST update without reopening the pane when a detection result arrives or when a saved menu change alters the assignment. Messages (the exact text of the first two is normative, the others MUST contain the quoted parts):
- unassigned (neither `chat` nor `general` has an engine): `No engine assigned to chat` and the hint to open the menu with `Ctrl+Space m`;
- undetected (engine not `available`): the engine id and its status text, and the hint to start or install it and refresh from the menu with `r`;
- unsupported (`opencode`): `not supported in chat yet`;
- no jail (`codex` or `gemini` on a system without a working CLI jail, see chat-engines): `<engine>: not available on this system yet`;
- CLI gated off (an adapter exists but a manual gate failed, see chat-engines): the engine id and `gated off`;
- server with no model, or a model that is not detected: the engine id, the model name when set, and `no model` or `download required`;
- `llamacpp` with a model the server does not serve under that name (llama.cpp cannot download): the engine id, the server address (`127.0.0.1:<port>`), the configured model, the fix (`--alias <model>` or setting the model to the served name) and then at most three served ids in quotes, each clipped, with `(+N more)` for the rest (or `it serves no model`). The fix MUST come before the ids so a long list never cuts it. It MUST NOT say `download required`.
While the first detection result has not arrived, the pane MUST show `checking engines…` and a send MUST wait for the result instead of failing.

#### Scenario: Unassigned [auto]
- GIVEN neither `chat` nor `general` is assigned
- WHEN the pane is shown and send is attempted
- THEN the guidance contains `No engine assigned to chat`, no ChatSend is emitted and the composer text is kept

#### Scenario: Undetected [auto]
- GIVEN `chat` is `ollama` / `llama3:8b` and ollama is `not running`
- WHEN send is attempted
- THEN the guidance names `ollama` and `not running`, no ChatSend is emitted and no other engine is used

#### Scenario: Unsupported opencode [auto]
- GIVEN `chat` is `opencode` and opencode is `available`
- WHEN send is attempted
- THEN the guidance reads `not supported in chat yet` and no ChatSend is emitted

#### Scenario: CLI gated off [auto]
- GIVEN `chat` is `codex`, codex is `available`, and the codex adapter is gated off
- WHEN send is attempted
- THEN the guidance names `codex` and `gated off`, and no process is started

#### Scenario: No jail [auto]
- GIVEN `chat` is `gemini`, gemini is `available`, and the CLI jail is unavailable
- WHEN send is attempted
- THEN the guidance reads `gemini: not available on this system yet`, no process is started and the composer text is kept

#### Scenario: Model not downloaded [auto]
- GIVEN `chat` is `ollama` / `old:7b` and ollama lists only `llama3:8b`
- WHEN send is attempted
- THEN the guidance names `old:7b` and `download required` and no ChatSend is emitted

#### Scenario: llama.cpp serves the model under another id [auto]
- GIVEN `chat` is `llamacpp` / `qwen` and the server lists only `/models/qwen2.5-7b.gguf`
- WHEN send is attempted
- THEN the guidance says the server at `127.0.0.1:8080` does not serve `"qwen"`, names `--alias qwen` and then the served `"/models/qwen2.5-7b.gguf"`, does not contain `download`, and no ChatSend is emitted

#### Scenario: Checking engines [auto]
- GIVEN no detection result has arrived and `chat` is `ollama` / `llama3:8b`
- WHEN the pane is shown
- THEN it shows `checking engines…`, and when the result arrives with ollama available and the model listed the guidance disappears without reopening

#### Scenario: Fix without reopening [auto]
- GIVEN the unassigned guidance is showing
- WHEN the menu saves `chat` as `ollama` / `llama3:8b` (available)
- THEN the guidance is gone and a send emits ChatSend

### Requirement: State survives modes, COPY and tabs
A chat pane's state (composer text and cursor, transcript, scroll position, running stream) MUST survive every mode change (PREFIX, RESIZE, COPY on another pane, MENU), focus changes, zoom, splits of other panes and tab switches, with one exception: COPY on the chat pane itself. Leaving that COPY with Esc or `q` (see copy-mode-scrollback) returns the transcript to the bottom and follow mode. Ctrl+Space inside chat COPY enters PREFIX and ends COPY without resetting the view, and a focus change or tab switch never resets a chat transcript, however it was scrolled (mouse wheel, PageUp/PageDown or COPY). A running stream MUST keep running in the background while its pane is not focused, not visible, or its tab is not active; deltas MUST keep accumulating and a final event MUST persist the exchange. While MENU is open no key or paste reaches the composer.

#### Scenario: Stream across a tab switch [auto]
- GIVEN a stream running in a chat pane of tab 1 and tab 2 becomes active
- WHEN deltas `ab` and `cd` and the final event arrive
- THEN returning to tab 1 shows the assistant message `abcd`, the pane is idle and the exchange was persisted

#### Scenario: Composer survives MENU [auto]
- GIVEN the composer holding `draft` and the menu opened and closed
- WHEN the chat pane is shown again
- THEN the composer still holds `draft`

#### Scenario: Keys do not reach the composer in MENU [auto]
- GIVEN MENU open over a focused chat pane with composer `draft`
- WHEN `x` is typed and a paste arrives
- THEN the composer still holds `draft`

#### Scenario: Zoom and focus [auto]
- GIVEN a streaming chat pane next to a shell pane
- WHEN focus moves to the shell, the shell is zoomed and unzoomed
- THEN the chat pane's transcript and stream are intact

#### Scenario: Stream survives a long background run [manual, Kitty]
- GIVEN a long answer streaming in a chat pane
- WHEN the user switches tabs, enters COPY elsewhere, and returns
- THEN the answer is complete and was not duplicated or lost

#### Scenario: Stream during COPY [auto]
- GIVEN COPY on a shell pane and a stream running in a chat pane of the same tab
- WHEN deltas arrive and COPY is left
- THEN the chat transcript contains them and the shell pane's COPY state was not affected by them

#### Scenario: Stream during COPY on the chat itself [auto]
- GIVEN COPY on the chat pane scrolled up 8 lines and its stream running
- WHEN 4 lines of delta arrive and Esc is pressed
- THEN the same content stayed visible while in COPY, the deltas are in the transcript and the view is at the bottom after Esc

#### Scenario: Wheel scroll survives a focus change [auto]
- GIVEN a chat pane scrolled up 6 lines with the mouse wheel and not in COPY
- WHEN focus moves to another pane and back
- THEN the chat pane is still 6 lines above the bottom

#### Scenario: Wheel scroll survives a tab switch [auto]
- GIVEN the same scrolled chat pane
- WHEN the user switches to another tab and returns
- THEN the view is still 6 lines above the bottom

#### Scenario: Composer and stream untouched by scrolling [auto]
- GIVEN a chat pane with composer text `hi` and a running stream
- WHEN the transcript is scrolled by the wheel and by COPY keys
- THEN the composer text and cursor are unchanged and the stream continues

#### Scenario: Scroll in COPY on the real terminal [manual, Kitty]
- GIVEN a long chat answer in Kitty
- WHEN the user scrolls with the wheel, then enters COPY with `Ctrl+Space [` and uses j/k, Ctrl+u/d, gg, G, then Esc
- THEN the transcript scrolls smoothly, the `[+N]` badge tracks it and Esc returns to the last line

### Requirement: Yank
Ctrl+Y on a focused chat pane MUST copy the text of the last finished (or cancelled) assistant message to the clipboard through the existing SetClipboard path, subject to the same size cap as copy-selection, and MUST show the notice `Copied N characters` (singular for 1) through the existing notice slot. With no assistant message, or an empty one, it MUST show `Nothing to copy`. Over the cap it MUST show `Selection too large to copy`. Ctrl+B does the same for the last fenced code block of the last assistant message (the code lines without the fence lines); with no code block it MUST show `Nothing to copy`. Yank MUST NOT change the transcript. Reasoning is never part of what is yanked (see Reasoning block).

#### Scenario: Yank last answer [auto]
- GIVEN an assistant message `hello`
- WHEN Ctrl+Y is pressed
- THEN a SetClipboard effect carries `hello` and the notice reads `Copied 5 characters`

#### Scenario: Nothing to yank [auto]
- GIVEN a chat with no assistant message
- WHEN Ctrl+Y is pressed
- THEN no SetClipboard effect is emitted and the notice reads `Nothing to copy`

#### Scenario: Yank the last code block [auto]
- GIVEN an assistant message with text, a fenced block `let x = 1;` and more text
- WHEN Ctrl+B is pressed
- THEN a SetClipboard effect carries `let x = 1;` without the fence lines; with no fenced block the notice reads `Nothing to copy`

#### Scenario: Yank is clean text [auto]
- GIVEN an assistant message that was sanitized on arrival
- WHEN Ctrl+Y is pressed
- THEN the copied text contains no control or escape characters

### Requirement: Closing a chat pane
Closing a chat pane (confirmed `w q`, closing its tab, or quitting) MUST cancel its stream, keep the partial answer persisted, and make every later event for that pane be dropped silently. A conversation is already saved, so closing never asks about unsaved chat data.

#### Scenario: Close while streaming [auto]
- GIVEN a chat pane streaming `Hel`
- WHEN the pane is closed
- THEN a ChatCancel effect is emitted, `Hel` is persisted as a partial message and the pane is gone

#### Scenario: Stale events after close [auto]
- GIVEN a closed chat pane
- WHEN a late delta, final or error event for it arrives
- THEN it is ignored with no panic and no effect

### Requirement: Context truncation marker
When the history sent to the engine omits older messages because of the client-side budget (the message cap, the character cap, or the real context window; see chat-engines), the transcript MUST show the system line `earlier messages are not sent to the model` once, at the position of the oldest message that is sent. The marker MUST NOT be stored.

#### Scenario: Marker shown [auto]
- GIVEN a conversation longer than the history cap
- WHEN a message is sent
- THEN the marker appears before the oldest sent message and is absent from the stored conversation

#### Scenario: Short conversation has no marker [auto]
- GIVEN a conversation within the cap
- WHEN a message is sent
- THEN no marker is shown

#### Scenario: Window trim shows the marker [auto]
- GIVEN a forced small window that drops the oldest pair
- WHEN a message is sent
- THEN the marker appears before the oldest sent message and is absent from the stored conversation

### Requirement: Memory views in the pane
The chat pane MUST support three memory views, each drawn inside the pane area in place of the conversation view while it is open, like the conversation list and the tag editor: the note editor (category, title and content fields, the focused field marked, a one-line key hint), the summary editor (the content field alone, with the line `Summary (not saved until you approve)`), and the start-server confirmation (the offer text of engram-client with `(y/n)`). While one of them is open the composer text, the transcript, the scroll position and any running stream MUST be kept and keep updating underneath, and closing the view returns to the conversation view unchanged. A pane has at most one memory view at a time. All text drawn is already sanitized text in styled spans, and rendering MUST NOT panic at any pane size down to 1x1.

#### Scenario: Note editor drawn [auto, TestBackend + insta]
- GIVEN the note editor with category `decision`, title `Use Axum` and two lines of content in a 50x16 pane
- WHEN rendered
- THEN the three fields are visible with the focused one marked, and the key hint is on the last row

#### Scenario: Summary editor drawn [auto, TestBackend + insta]
- GIVEN the summary editor with a proposed summary
- WHEN rendered
- THEN the line `Summary (not saved until you approve)` and the content field are visible

#### Scenario: Stream continues under a view [auto]
- GIVEN a stream running and the note editor opened over the previous answer
- WHEN deltas and the final event arrive, then the editor is closed
- THEN the transcript holds the full new answer and the composer text is as before

#### Scenario: Composer survives the view [auto]
- GIVEN the composer holding `draft` and the note editor opened and discarded
- WHEN the conversation view is shown again
- THEN the composer still holds `draft`

#### Scenario: Tiny pane [auto]
- GIVEN a pane of any size from 1x1 to 10x2
- WHEN each memory view is rendered
- THEN nothing panics

#### Scenario: Memory off changes nothing [auto, TestBackend + insta]
- GIVEN memory off
- WHEN the existing chat pane snapshots are rendered
- THEN they equal those rendered without this requirement

### Requirement: Memory hint lines
Memory system lines (`memory unavailable: <reason>`, the server-started line, the notes-remain lines of chat-history, deletion results) MUST be system lines: visually distinct from messages, never stored, never sent to the model. The line `memory unavailable: <reason>` MUST be shown at most once per conversation view, and a system line MUST never repeat because of a repeated probe.

#### Scenario: Once per view [auto]
- GIVEN an unavailable memory and two failed memory-key probes in one conversation view
- WHEN the transcript is read
- THEN `memory unavailable: engram is not running` appears once

#### Scenario: Not stored, not sent [auto]
- GIVEN a conversation with the memory hint line
- WHEN a message is sent and the store commands and the engine history are inspected
- THEN neither contains the hint

### Requirement: No-jail guidance on macOS (S1 refusal, S4 copy)
When `codex` or `gemini` is refused on macOS because Seatbelt is unavailable, the pane MUST keep the existing `<engine>: not available on this system yet` guidance, MUST add the macOS reason (Seatbelt not enforcing) in place of any "needs Linux" hint, MUST send nothing and MUST keep the composer text. A jail error (exit 71) MUST show as a jail error line, not as a CLI error. `claude` on macOS MUST never show the no-jail guidance. On Linux the guidance is unchanged.

#### Scenario: No jail on macOS [auto]
- GIVEN macOS, `chat` is `gemini`, gemini is `available` and the Seatbelt probe is Unavailable
- WHEN send is attempted
- THEN the guidance starts with `gemini: not available on this system yet`, names the Seatbelt reason, no process is started and the composer text is kept

#### Scenario: Exit 71 shows a jail error [auto]
- GIVEN macOS and a turn whose helper exits 71
- WHEN the turn ends
- THEN the transcript shows a jail error, not a CLI error

#### Scenario: claude on macOS [auto]
- GIVEN macOS, an Unavailable probe, `chat` is `claude` and claude is `available`
- WHEN send is attempted
- THEN no no-jail guidance is shown and the message is sent

#### Scenario: Linux guidance unchanged [auto]
- GIVEN Linux and an Unavailable jail
- WHEN send is attempted
- THEN the guidance equals the existing `No jail` text

### Requirement: Run action on code blocks
A chat pane MUST offer the run-in-pane action of pane-commands on the last shell code block of the last finished answer. When such a block exists and tools are on, the pane MUST show a one-line hint under that block naming the binding; the hint MUST NOT be stored, yanked or sent to the model. The action opens the pending confirm (see Approval prompt). Yank (Ctrl+B) MUST be unchanged.

#### Scenario: Hint under the block [auto, TestBackend + insta]
- GIVEN a finished answer with a bash block and tools on
- WHEN rendered
- THEN a hint line naming the run binding is drawn under the block

#### Scenario: No hint otherwise [auto, TestBackend + insta]
- GIVEN an answer with no shell block, or tools off, or a streaming message
- WHEN rendered
- THEN no hint line is drawn and the snapshot equals the one without this requirement

#### Scenario: Hint is not content [auto]
- GIVEN the hint shown
- WHEN Ctrl+Y and Ctrl+B are pressed and the next request is built
- THEN the clipboard text and the history contain no hint

### Requirement: Tool rows
Each tool event MUST be drawn inline in the transcript at its position in the turn, as a row distinct from messages, system lines and reasoning: a call row with the tool name and the short argument summary (for example `find_dir curso-rust`), and a result row with its status (`ok`, `error`, `denied`) and the short summary. A call and its result MUST read as a pair. Row text is already sanitized, wrapped at the pane width, shown literally (no markdown, no fences) and capped. Rows are system-produced: they are not messages, do not count toward the 400 messages per conversation, are never stored in the database, never yanked and never sent to the model. Text of an answer that imitates a row MUST NOT get the row style.

#### Scenario: Call and result rows [auto, TestBackend + insta]
- GIVEN a turn with a `find_dir` call returning `~/dev/curso-rust`
- WHEN rendered
- THEN a call row `find_dir curso-rust` and a result row `ok` with the summary appear between the surrounding text, in the tool-row style

#### Scenario: Denied row [auto, TestBackend + insta]
- GIVEN a declined `run_in_pane`
- WHEN rendered
- THEN the result row reads `denied`

#### Scenario: Rows are literal and sanitized [auto]
- GIVEN a result summary holding a line of three backticks, `# x` and an escape sequence
- WHEN rendered
- THEN everything is shown literally without code styling and no control character is drawn

#### Scenario: Rows are not stored or sent [auto]
- GIVEN a conversation with rows, then a send
- WHEN the store commands and the engine history are inspected
- THEN neither contains a row, and the message count is unchanged by rows

#### Scenario: Imitation is plain text [auto, TestBackend + insta]
- GIVEN an assistant answer whose text looks like a tool row
- WHEN rendered
- THEN it uses the plain answer style

#### Scenario: Rows follow the scroll rules [auto]
- GIVEN a transcript at the bottom, and another scrolled up
- WHEN tool rows arrive
- THEN the first follows the bottom and the second stays pinned

#### Scenario: Tiny pane with rows [auto]
- GIVEN a pane from 1x1 to 10x2 with rows and a pending confirm
- WHEN rendered
- THEN nothing panics

### Requirement: Issue draft prompt
A `gh_issue_draft` call MUST be asked with a prompt at the composer naming the kind and the title (`draft issue: Idea or goal` and the title below), with keys `y open the form · n deny`. Only an unmodified lowercase `y` accepts; `n`, Esc, a timeout, a cancel and a closed chat end as `denied`, and the chat shows `no draft issue was opened`. No approval mode answers it. A call while another approval is pending, or while a Feedback form is open, MUST be denied at once. After `y` the chat holds the draft and the Feedback form opens when the turn ends (see issue-draft); while the turn streams no form opens, so a later approval of the turn is not left under it. A form opened after the `y`, another input mode the user is in, or a menu screen that waits for the user (a warning, a picker with its delete confirmation, a field, a `y/n`, the usage view), is left alone: the draft is dropped and a system line names its title.

#### Scenario: The form waits for the end of the turn [auto]
- GIVEN a draft accepted with `y` during a streaming turn
- WHEN the tool result arrives and the turn goes on
- THEN no menu is open, and the Feedback form opens only when the turn ends

### Requirement: The `/feedback` hint
A chat turn that does not offer `gh_issue_draft` MUST show the system line `If this looks like a lazarobox problem, type /feedback to report it` after it fails or after a tool result that is an `Error`, at most once per turn and never after a `Denied` result (see issue-draft, The `/feedback` hint).

#### Scenario: A failed turn without the tool [auto]
- GIVEN a chat whose engine has no tools
- WHEN its turn fails
- THEN the transcript ends with the hint line

### Requirement: Approval prompt
A pending confirm or tool approval MUST be drawn at the composer (replacing the composer's hint line, not the transcript), naming what will happen: for the pane command `run in pane N (<cwd>)` and the exact command text drawn visibly; for `read_file` on a cloud engine `read <path>` with the sanitized path; for a user tool the server, tool and arguments; plus the keys (`y` run/allow, `n` decline, `p` target pane for the pane command). The prompt is an overlay of the chat pane's own state, not a global input mode. The composer text and cursor MUST be kept untouched under it. While a prompt is pending the pane MUST show it even when scrolled. A multi-line or long command MUST be wrapped and clipped to a visible maximum with the clipping marked, and the full text is what `y` writes; if the command or path cannot be shown in full in the available space (more than six wrapped rows, or a pane too short) the prompt MUST say so ("pane too small to show it all: enlarge it or press n") and show no part of it, and `y` MUST NOT approve it until a resize makes the whole text visible; `n`, Esc and Ctrl+C still deny. The same function decides what is drawn and whether `y` may approve. A prompt the model opened (not one the user opened with `Prefix e`) MUST ignore `y`, `n` and Esc for a short arming delay (400 ms) so a key typed for the composer cannot answer it, and its keys line MUST start with `… ` until then, with the keys after it; Ctrl+C always cancels. When a command cannot run in its pane (see task-board, The agent beside the board) and the prompt has no row for the reason, the reason MUST lead the first row; the command and the keys keep theirs.

#### Scenario: Pane command prompt [auto, TestBackend + insta]
- GIVEN a pending confirm for `cd ~/dev/curso-rust` on pane 2 with cwd `~/dev`
- WHEN rendered in a 60x16 pane
- THEN the prompt reads `run in pane 2 (~/dev)`, the command and the key hints appear at the composer

#### Scenario: Composer kept [auto]
- GIVEN a composer holding `draft` and a pending confirm
- WHEN the confirm is declined
- THEN the composer still holds `draft`

#### Scenario: Long command [auto, TestBackend + insta]
- GIVEN a command of 20 lines
- WHEN the prompt is rendered
- THEN the visible part is marked as clipped and the prompt states the line count

#### Scenario: Prompt in a scrolled transcript [auto]
- GIVEN a transcript scrolled up and a pending confirm
- WHEN rendered
- THEN the prompt is still visible at the composer

### Requirement: Streaming with a pending approval
While an approval is pending the pane stays in its streaming state (one stream at a time, send refused), and the stream phase is unchanged. Cancel MUST stop the stream and deny the approval. Closing the pane MUST deny it and write nothing. A pending approval MUST survive modes, focus changes, zoom and tab switches (as the stream does), and a send MUST be refused with the existing system line. The waiting texts of the first byte do not apply while an approval is pending.

#### Scenario: Cancel denies [auto]
- GIVEN a streaming chat with a pending `run_in_pane` approval
- WHEN cancel is requested
- THEN a ChatCancel effect is emitted, the approval result is `denied`, nothing is written and the pane is idle

#### Scenario: Close denies [auto]
- GIVEN the same state
- WHEN the pane is closed
- THEN the result is `denied`, no WritePty is emitted and late events are ignored

#### Scenario: Send is refused [auto]
- GIVEN a pending approval and composer text `next`
- WHEN send is requested
- THEN no ChatSend is emitted and the composer still holds `next`

#### Scenario: Survives a tab switch [auto]
- GIVEN a pending approval and a switch to another tab and back
- WHEN the pane is shown
- THEN the same approval is pending

### Requirement: Untrusted tool output in the transcript
Tool results shown in the pane MUST be drawn only as rows (see Tool rows) with sanitized text; the pane MUST NOT interpret anything in a tool result (no fences, no links, no escape sequences), and MUST label rows from user MCP servers with the server name so their origin is visible.

#### Scenario: Server origin visible [auto, TestBackend + insta]
- GIVEN a result row from user server `fs`
- WHEN rendered
- THEN the row names `fs`

#### Scenario: Hostile result [auto]
- GIVEN a result with a clickable-link escape sequence and a bidi control
- WHEN rendered
- THEN neither reaches the screen

### Requirement: Batch review view
A proposed write batch, and a `git_commit` review, MUST open as a full-pane view inside the chat pane, in the same family as the list, memory and tag views. The view MUST render every row of the batch with a fixed row model, and the renderer and the approving key MUST share one coverage count. The view MUST show how many rows remain unseen and keep the approving key disabled until all are shown and the arm delay has passed. The view MUST support scrolling, and MUST work in zoom and after a resize. It MUST show the total number of files, the added and removed lines, a warning on build files, and for a commit the message and the signing notice. The counter row MUST be headed by the chat's folder (`~` for `$HOME`, sanitized), so the destination is read before `y`: the folder keeps its end when it is cut and takes only the room the counter and the gate leave (it is left out when fewer than 8 cells remain), so it never displaces the gate. `n` and Esc MUST reject the whole batch.

#### Scenario: Folder in the review header [auto]
- GIVEN a chat whose folder is `/w/app` and a pending batch review
- WHEN the review is drawn
- THEN the counter row starts with `/w/app · `, and with a folder too long for the row it starts with `…` and the end of the path

#### Scenario: Remaining count [auto, TestBackend + insta]
- GIVEN a batch of 30 rows with 10 shown
- WHEN the view renders
- THEN it shows 20 rows remaining and the approve key reads as disabled

#### Scenario: Scroll covers rows [auto]
- GIVEN a batch taller than the pane
- WHEN the user scrolls to the end
- THEN the coverage count reaches the total and the approve key is enabled after the arm delay

#### Scenario: Resize keeps coverage [auto]
- GIVEN rows already covered
- WHEN the pane is resized
- THEN the covered rows stay covered and no row is lost

#### Scenario: Reject [auto]
- GIVEN an open review
- WHEN `n` is pressed
- THEN the view closes, the batch is discarded and the transcript gets a system line

#### Scenario: Reject waits like approve, except when it is the only exit [auto]
- GIVEN a reviewable batch whose review was first drawn at t
- WHEN `n` or Esc is pressed before t + 800 ms
- THEN nothing happens, and at t + 800 ms (the same delay as `y`) they reject the batch
- AND on a batch that cannot be reviewed (too large or empty) `n` and Esc reject at once

#### Scenario: Only drawn rows count [auto]
- GIVEN a review opened in a background tab, a hidden pane or under another chat view
- WHEN the pane is resized or scrolled without being drawn
- THEN no row counts as seen and the arm delay has not started, until a frame draws the review

#### Scenario: The countdown ends on screen [auto]
- GIVEN a drawn review counting down with no stream running
- WHEN the arm delay elapses
- THEN the screen is redrawn once more and the header reads `y ready`

#### Scenario: The review owns the pane [auto, TestBackend]
- GIVEN an open review in a pane with the RUN badge or a scrolled transcript
- WHEN the pane renders and the wheel turns over it
- THEN the badges do not cover the counter row, the wheel scrolls the review and never the transcript, and other mouse events do nothing
- AND the keys row cuts from the right with `n reject` first, then `y`, then the scroll hints

### Requirement: Staged batch indicator
While the chat holds a staged batch the pane MUST show an indicator with the number of staged entries. An orphan batch (after a cancelled turn) MUST show a distinct indicator and MUST offer the keys to review it or discard it. The indicator MUST be visible in every chat view, focused or not, and MUST disappear when the batch is applied or discarded.

#### Scenario: Indicator count [auto, TestBackend + insta]
- GIVEN 3 staged entries
- WHEN the pane renders
- THEN the indicator shows 3

#### Scenario: Orphan indicator and keys [auto]
- GIVEN a turn cancelled with a staged batch
- WHEN the pane renders and the review key is pressed
- THEN the orphan indicator is visible and the review view opens

#### Scenario: Gone after discard [auto]
- GIVEN an orphan batch
- WHEN it is discarded
- THEN the indicator disappears

### Requirement: Closing discards a batch
Closing a chat pane that holds a staged or orphan batch MUST discard the batch and MUST show a notice that names the number of discarded entries. Nothing is written to disk by the close. Quitting the app MUST do the same for every chat.

#### Scenario: Close notice [auto]
- GIVEN a chat with 2 staged entries
- WHEN the pane is closed
- THEN the batch is gone, the disk is untouched and a notice names 2 entries

#### Scenario: Quit [auto]
- GIVEN two chats with staged batches
- WHEN the app quits
- THEN both batches are discarded and a notice is shown

### Requirement: Approval mode badge and system lines
A chat pane with tools on in `run` mode MUST show the badge ` RUN ` in red, or ` RUN+A ` in red while the chat holds auto-apply (see agent-tools, Chat approval mode), or ` RUN OFF ` in orange while the conversation read GitHub text (blocked), all high contrast, in every chat view, focused or not; the precedence is ` RUN OFF `, then ` RUN+A `, then ` RUN `; `ask` shows none; there is no ` AUTO ` badge. When the pane is narrower than the badge (below 5 columns for ` RUN `, below 7 for ` RUN+A `, below 9 for ` RUN OFF `) the badge MUST shrink to `R` (`r` for ` RUN OFF `); the badge text is bold on the base background colour. The badge is system-drawn: never stored, yanked or sent to the model. Changing the mode (see modal-input) MUST add a system line naming the new mode and saying what it does. The `ask` line reads `approval: ask (every command asks for y; y runs it and the chat reads the output)`. The `run` line reads `approval: run (read-only commands run at once; every other command asks for y; y runs it and the chat reads the output)`. System lines are never stored or sent to the model. After a `cd` ran under pane-execution the transcript MUST show the system line `pane N: <exact command> → <cwd>`.
(Previously: three modes with an ` AUTO ` badge in amber; the `ask` line said it asks for each command; the `run` line named `cd, pwd, ls, tree, mkdir`.)

#### Scenario: Badges [auto, TestBackend + insta]
- GIVEN chats in `run` and `ask` with tools on
- WHEN rendered
- THEN ` RUN ` is red and `ask` has no badge

#### Scenario: Narrow pane [auto, TestBackend + insta]
- GIVEN a chat in `run` rendered at 4 columns, and another at 5 columns
- WHEN rendered
- THEN the badges read `R` and ` RUN `, and nothing panics

#### Scenario: System line on change to run [auto]
- GIVEN a chat in `ask`
- WHEN the mode changes to `run`
- THEN the system line reads `approval: run (read-only commands run at once; every other command asks for y; y runs it and the chat reads the output)`; it is not in the store or the next request

#### Scenario: System line on change to ask [auto]
- GIVEN a chat in `run`
- WHEN the mode changes to `ask`
- THEN the system line reads `approval: ask (every command asks for y; y runs it and the chat reads the output)`

#### Scenario: Cd line shows the exact command [auto]
- GIVEN `cd ~/dev/curso-rust` run and settled
- WHEN rendered
- THEN a system line reads `pane N: cd ~/dev/curso-rust → <cwd>`

#### Scenario: Tools off shows nothing [auto, TestBackend + insta]
- GIVEN tools off and `approval = "run"`
- WHEN rendered
- THEN no badge appears and the snapshot equals the one without this change

#### Scenario: Badge while auto-apply is held [auto, TestBackend + insta]
- GIVEN a chat in `run` with tools on and auto-apply held, and a chat in `run` without it
- WHEN rendered, focused or not
- THEN the first reads ` RUN+A ` in the red high-contrast style, the second ` RUN `, and a pane of 6 columns shows `R` for the first and nothing panics

#### Scenario: A blocked chat shows RUN OFF, not RUN+A [auto, TestBackend + insta]
- GIVEN a chat in `run` with tools on that holds auto-apply and whose conversation read GitHub text (blocked)
- WHEN rendered, focused or not
- THEN the badge reads ` RUN OFF `, never ` RUN+A ` (precedence: ` RUN OFF `, then ` RUN+A `, then ` RUN `), and the next batch opens the review

### Requirement: Run prompt keys, notices and resume
The prompt of a model's `run_in_pane` call MUST show the keys `RUN_KEYS` exactly as `y run it · n cancel · p next pane`. When `y` can only type the command (see agent-tools, A `y` runs the model's command) the prompt MUST show `TYPE_KEYS` exactly as `y type it (no Enter) · n cancel · p next pane` and the reason on its own line before `y` is pressed; a prompt the user opened with the run action (`Prefix e`) MUST show `TYPE_KEYS`. The former constant `RUN_NOW_KEYS` is merged into `RUN_KEYS`. The arming delay of 400 ms for prompts the model opened is unchanged. Every refusal and every fallback MUST have a visible line, from this list and no other text for the same case:
- `sent to pane N; press Enter there to run it (not run: <reason>)` for any typed-only result, with `<reason>` one of: `auto-run is off: this conversation read GitHub text`, `the pane has a half-typed line`, `pane N is running a program`, `the command has more than one line`, `the command has non-ASCII text and the locale is not UTF-8`, `commands are not run in this chat (policy)`, `the pane refused the write`, `the pane's directory cannot be read on this system` (macOS: `y` only types there);
- the prompt reason `5 unprompted runs already made in this turn`;
- the prompt reason `the pane's directory cannot be read on this system`;
- the system line `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)`;
- the system line `pane N: <exact command> is still running after 30 s; the chat goes on with the output so far`;
- the system line `pane N: no input after 5 min; the chat goes on (the command still waits in the pane)`;
- the continuation note `lazarobox: the command you approved in pane N finished.` when a cut command ends and the chat resumes again with its final output.
A run MUST resume the chat by itself: when the run ends, settles or is cut, the tool result continues the same turn and the model's next request is built with no user message; no `continue` message, `output is ready` message or key is asked of the user. The `RUN_HINT` text is the UI hint the user sees (`src/core/ai/chat/transcript.rs`) and MUST read exactly `Ctrl+Space e  type in pane` (see agent-tools, Model guidance); no UI hint or hint line of the chat pane may tell the user to run a command the model proposed by hand or to tell the chat when its output is ready.

#### Scenario: Run keys [auto, TestBackend + insta]
- GIVEN a model prompt for `brew install jq` in `ask`
- WHEN rendered
- THEN the keys line reads `y run it · n cancel · p next pane`

#### Scenario: Type keys with reason [auto, TestBackend + insta]
- GIVEN a model prompt in a GitHub-blocked conversation, and in another run one for a pane with a half-typed line
- WHEN rendered
- THEN each shows `y type it (no Enter) · n cancel · p next pane` and its reason line before `y`

#### Scenario: Prefix e shows type keys [auto, TestBackend + insta]
- GIVEN the run action on a bash block
- WHEN rendered
- THEN the keys line reads `y type it (no Enter) · n cancel · p next pane`

#### Scenario: Chat resumes with no user message [auto]
- GIVEN an approved run that settles
- WHEN it ends
- THEN the next request holds the tool result and no new user message, and the transcript has no row asking the user to report the output

#### Scenario: Every refusal has a line [auto]
- GIVEN each typed-only reason, the cap, the unknown cwd, the waiting state and the 30 s cut
- WHEN each case happens
- THEN exactly the line listed above is shown for it, and none is silent

#### Scenario: Waiting state is visible [auto]
- GIVEN a `sudo` run that reaches a password prompt
- WHEN the wait starts
- THEN the transcript shows `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)`

### Requirement: Run result rows
Within the Tool rows rules, the result row of a `run_in_pane` call MUST start with the exact command and then read `ran in pane N` (with the cwd or the line count), `ran in pane N — still running`, `ran — output not available`, `typed into pane N — no Enter` or `denied`, with at most a short sanitized preview of the output; the full bounded output goes to the model only and is never stored in the transcript.

#### Scenario: Ran row [auto, TestBackend + insta]
- GIVEN a settled `ls -l` with 30 output lines
- WHEN rendered
- THEN the row starts with `ls -l`, reads `ran in pane N` and shows at most a capped preview, not all 30 lines

#### Scenario: Timed out row [auto, TestBackend + insta]
- GIVEN a run that hit the timeout
- WHEN rendered
- THEN the row starts with the exact command and reads `ran in pane N — still running`

### Requirement: Folder views in the pane
The folder picker and the `/cd` confirmation MUST be drawn inside the chat pane area in place of the conversation view while open, like the memory views. While one is open the composer text, the transcript, the scroll position and any running stream MUST be kept and keep updating underneath; closing it returns to the conversation view (or, for the picker, to the conversation list). A pane has at most one such view at a time and never together with a memory view. The picker shows the candidate rows with the highlighted one marked, the typed-path field, the reason of the last refusal (or, while the `current` row is highlighted and no refusal stands, its warning about broad folders) and a one-line key hint. All text drawn is already sanitized text in styled spans (folder names are sanitized like any displayed path), and rendering MUST NOT panic at any pane size down to 1x1. Keys: Up/Down move the highlight, printable characters edit the typed path, Tab completes, Enter accepts, Esc dismisses; no key reaches the composer while the picker is open.

#### Scenario: Picker drawn [auto, TestBackend + insta]
- GIVEN the picker with three candidates, the first highlighted, in a 50x16 pane
- WHEN rendered
- THEN the rows, the highlight, the typed-path field and the key hint are visible

#### Scenario: Composer survives [auto]
- GIVEN the composer holding `draft` and a `/cd` confirmation opened and cancelled
- WHEN the conversation view is shown again
- THEN the composer still holds `draft`

#### Scenario: Keys do not reach the composer [auto]
- GIVEN the picker open
- WHEN `x` is typed and a paste arrives
- THEN they edit the typed path and the composer is unchanged

#### Scenario: Tiny pane [auto]
- GIVEN a pane of any size from 1x1 to 10x2
- WHEN the picker and the confirmation are rendered
- THEN nothing panics

#### Scenario: Hostile folder name [auto]
- GIVEN a candidate directory name containing an escape sequence and a bidi override
- WHEN the picker is rendered
- THEN the drawn text holds no control or bidi characters

### Requirement: Per-pane ORCH mode and badge [S1]
Each chat pane MUST have its own ORCH mode, off for a new pane, held in memory only (not saved, not restored). Ctrl+O toggles it (see modal-input). A pane MUST show an ORCH badge, in the same place and style family as AUTO and RUN (placed beside the existing mode badge), only while it is orchestrating: the global `enabled` gate is on AND the pane's ORCH mode is on. The badge MUST be absent otherwise. Only an orchestrating pane runs its chat turns on the `orchestrate` assignment; the other panes keep the `chat` assignment. While a run is active in the pane the toggle MUST NOT change the mode and the footer hint says so. With the global gate off the toggle does nothing.

#### Scenario: Badge follows both switches [auto, TestBackend + insta]
- GIVEN a chat pane
- WHEN `enabled` is false; then true with ORCH off; then true with ORCH on
- THEN the badge is absent, absent, then present

#### Scenario: Toggle is per pane [auto]
- GIVEN `enabled` true and two chat panes A and B, both with ORCH off
- WHEN Ctrl+O is pressed in A
- THEN A shows ORCH and B does not

#### Scenario: Toggle does nothing with the gate off [auto]
- GIVEN `enabled` false
- WHEN Ctrl+O is pressed in a chat pane
- THEN the pane mode and render are unchanged and no key reaches a PTY

#### Scenario: Toggle blocked during a run [auto]
- GIVEN an orchestrating pane with an active run
- WHEN Ctrl+O is pressed
- THEN the mode stays on and the footer hint says to cancel the run first

### Requirement: Worker rows [S1]
A worker MUST appear as a transcript row (kind, `engine>model`, status, elapsed), updated in place. The row MUST NOT be sent as history, MUST NOT be saved as a message, and MUST be included in yank and COPY like tool rows.

#### Scenario: Row rendered [auto, TestBackend + insta]
- GIVEN a `review` worker running on `claude>opus` for 12 s
- WHEN the pane is rendered
- THEN a row shows `review`, `claude>opus`, `running` and `12s`

### Requirement: Announced workers [S1]
A worker MUST be announced by its transcript row and start at once: no prompt, key or answer is needed to start a run or a worker (user decision, 2026-10-29: "lo avisas pero no pides permisos"). Its reads follow the run's read scope and the pane's approval mode (agent-orchestrator, Read scope of a run). The composer text MUST be kept.

#### Scenario: Worker starts without a prompt [auto]
- GIVEN an orchestrating pane whose composer holds `draft`
- WHEN the orchestrator spawns a `review` worker
- THEN its row is shown, the worker starts with no prompt and no key pressed, and the composer still holds `draft`

### Requirement: Failure alert [S1, S2]
A worker failure MUST show an inline alert in the pane with the worker label, the error class [S2] and the provider message, and the options: [S1] retry, cancel; [S2] retry, change model, change provider, cancel. The alert stays until the user chooses; it is not dismissed by a timer or by new output. While it is shown the pane MUST say the run is paused. When a run-scoped override is active the pane MUST show it in the run state and mark the affected worker rows (`engine>model` plus an override marker).

#### Scenario: Alert content [auto, TestBackend + insta]
- GIVEN a `code` worker failed with 429 `rate limit reached`
- WHEN the pane is rendered
- THEN the alert names the worker, shows class `rate_limit` and the message, and lists the four options

#### Scenario: Alert persists [auto]
- GIVEN an alert shown
- WHEN time passes and sibling output arrives
- THEN the alert is still shown with the same options

### Requirement: Approval label and queue [S1, S3]
Every approval prompt raised by a worker MUST show a label `worker n/m <kind> <engine>><model>`. [S3] The single pending approval limit MUST be replaced for workers by a FIFO queue showing one prompt at a time with the count waiting; each answer applies to its own prompt only. [S1] With one worker, at most one prompt is pending. A prompt MUST never be answered by a timer.

#### Scenario: Label shown [auto, TestBackend + insta]
- GIVEN worker 2 of 3, kind `review` on `claude>opus`, asks for a read
- WHEN the pane is rendered
- THEN the prompt shows `worker 2/3 review claude>opus` and the sanitized path

#### Scenario: Queue count [S3, auto]
- GIVEN three pending asks
- WHEN the pane is rendered
- THEN one prompt is shown and a `2 more waiting` indicator

### Requirement: Handoff persistence hint [S4]
When a run turned memory on the pane MUST show `memory on for this run` once per run (never again for the same run, however many handoffs follow); when handoffs are not persisted it MUST show `handoffs not persisted` once per run; and a verdict `off_course` or `blocked` MUST be shown as a transcript line.

#### Scenario: Hint once [auto]
- GIVEN memory off, engram unreachable and a run with three workers
- WHEN the run ends
- THEN `handoffs not persisted` was shown once

### Requirement: The `/feedback` command
`/feedback` MUST be a user-only composer command, recognized when the composer text, trimmed of surrounding whitespace, is exactly `/feedback` or `/feedback` followed by whitespace (case-sensitive). Sending it MUST NOT create a user message or a request to the engine, MUST clear the composer, and MUST open the Feedback form with the text that follows it (see config-menu). `//feedback` MUST send the message with one slash less.

#### Scenario: The command is not a message [auto]
- GIVEN an idle chat and the composer holding `/feedback The chat hangs`
- WHEN it is sent
- THEN the Feedback form opens holding that text, the composer is empty, the transcript is unchanged and no request starts

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//feedback is a command`
- WHEN it is sent
- THEN the message `/feedback is a command` is sent to the engine and no form opens

### Requirement: The `/cost` command
`/cost` MUST be a user-only composer command, recognized when the composer text, trimmed of surrounding whitespace, is exactly `/cost` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and appends the `/cost` view (see `ai-usage`) as system lines. It MUST work while a stream is running in the pane (the send-refusal rule does not apply) and in a conversation with no messages. `/cost` followed by anything (`/cost now`) MUST show the system line `/cost takes no arguments` and keep the composer text. The view's lines are system lines: not stored, not sent to an engine, not copied as part of an answer. If the pane has no engine configured, `/cost` still works.

#### Scenario: No message, no request [auto]
- GIVEN an idle chat and the composer holding `/cost`
- WHEN send is requested
- THEN no user message is added, no ChatSend effect is emitted, the composer is empty and the view lines are appended

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/cost`
- WHEN send is requested
- THEN the view is appended, the stream is unaffected and no wait-or-cancel line appears

#### Scenario: Not in the history [auto]
- GIVEN `/cost` was run and then `hello` is sent
- WHEN the request is built
- THEN the history holds `hello` only and nothing from `/cost`

#### Scenario: Not stored [auto]
- GIVEN a conversation where `/cost` was run
- WHEN the store is read
- THEN it holds no message with `/cost` or the view text

#### Scenario: Arguments refused [auto]
- GIVEN the composer holding `/cost now`
- WHEN send is requested
- THEN the system line `/cost takes no arguments` appears and the composer still holds `/cost now`

#### Scenario: Other text is a normal message [auto]
- GIVEN the composer holding `what does /cost do`
- WHEN send is requested
- THEN it is sent as a normal user message

#### Scenario: Pending read [auto]
- GIVEN a slow store
- WHEN `/cost` is sent
- THEN `reading usage…` shows at once and the view replaces it when the data arrives, without blocking keys

### Requirement: Per-answer usage line
After a turn that ended with a final event, the pane MUST append one dim system line below the answer, in the format of `ai-usage` (Usage text formats), when the `ai.usage.line` setting is on (default on). For a turn with no record the line reads `usage: no data`. For a cancelled, interrupted or errored turn the line appears only when the turn has a record (it is then marked `partial`). The line is not part of the assistant message: not stored, not sent to an engine, not included by yank of an answer, and not shown after resume. With the setting off, no usage line appears and nothing else changes. The line appears before any threshold note of the same turn. When the turn is the coordinator's turn of an orchestrator run, the line starts `usage (coordinator):` instead of `usage:` (every other part is unchanged, `no data` included): it is the coordinator's own usage, not the run total, and the workers' usage is recorded apart (see `ai-usage`, Worker usage).

#### Scenario: Line after a claude turn [auto, TestBackend + insta]
- GIVEN a claude turn with 2 in, 4 out, cost 0.004936 and mode `subscription`
- WHEN the turn ends
- THEN the line `usage: in 2 · out 4 · $0.0049 list-price equivalent` appears below the answer

#### Scenario: Local engine [auto]
- GIVEN an ollama turn with 12 in and 34 out
- WHEN the turn ends
- THEN the line reads `usage: in 12 · out 34`

#### Scenario: No data [auto]
- GIVEN a turn whose engine reported nothing
- WHEN the turn ends
- THEN the line reads `usage: no data`

#### Scenario: Coordinator label [auto]
- GIVEN an orchestrator turn with 12 in and 34 out
- WHEN the turn ends
- THEN the line reads `usage (coordinator): in 12 · out 34`, and a plain chat turn still reads `usage: in 12 · out 34`

#### Scenario: Turned off [auto]
- GIVEN `ai.usage.line` off
- WHEN a turn ends
- THEN no usage line appears

#### Scenario: Cancelled without usage [auto]
- GIVEN a turn cancelled before any usage was reported
- WHEN the pane returns to idle
- THEN no usage line appears

#### Scenario: Not stored or resumed [auto]
- GIVEN a turn with a usage line
- WHEN the store is read and the conversation is resumed
- THEN neither holds the line

#### Scenario: Yank excludes it [auto]
- GIVEN an answer followed by its usage line
- WHEN the answer is yanked
- THEN the yanked text does not contain the usage line

### Requirement: Threshold notes in the pane
Threshold notes (see `ai-usage`, Thresholds) MUST appear as dim system lines after the usage line of the turn that crossed them, in this order when several apply: turn, daily tokens, daily dollars. They MUST NOT block the composer, delay a send, hide the answer or change focus, and MUST NOT play a sound or notification of their own. They are shown whether or not the usage line is on.

#### Scenario: Note after the usage line [auto]
- GIVEN `turn_tokens` 100 and a turn of 300 tokens with the usage line on
- WHEN the turn ends
- THEN the usage line is followed by `turn used 300 tokens (limit 100)`

#### Scenario: Usage line off, note on [auto]
- GIVEN the usage line off and a crossed threshold
- WHEN the turn ends
- THEN only the note appears

#### Scenario: Composer stays usable [auto]
- GIVEN a note was shown
- WHEN a message is typed and sent
- THEN it is sent normally

### Requirement: The `/github` command
`/github` MUST be a user-only composer command, recognized when the composer text, trimmed of surrounding whitespace, is exactly `/github` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and opens the grant dialog (see below) when the chat can be granted. It MUST work while a stream is running in the pane; the grant then takes effect from the next message. `/github` followed by anything (`/github now`) MUST show the system line `/github takes no arguments` and keep the composer text, as `/cost` does. `//github` MUST send the message with one slash less (`/github`), and no dialog opens. Other text that merely contains `/github` is a normal message. The command MUST be refused with a visible system line, the composer cleared and no dialog, in these cases: tools are off (the line says so); the pane is orchestrating, or the engine of the chat offers no tools (the line says which, because a grant would never be offered); the chat folder is not in a git repository; the folder has no `origin`; `origin` is not on `github.com`; the GitHub tools are already on, by the toggle or by an earlier grant (the line says they are already on); another confirm, approval or dialog is pending in the pane (the line is `Answer the pending confirm first` and the composer is kept); a `/github` probe is still running in the pane (the line says it is still checking). On a valid command the pane MUST show the line `checking origin...`. There MUST be at most one probe in flight per pane. An answer that arrives and cannot open the dialog (the folder changed, tools are off, the toggle or a grant is on, the pane is orchestrating, the engine offers no tools, or the history list is open) MUST NOT vanish: it shows a line `/github cancelled: <why>`; only a closed pane stays silent. The repository checks MUST NOT block the render thread or the event loop and MUST NOT use the network.

#### Scenario: The command is not a message [auto]
- GIVEN an idle chat in a clone whose `origin` is on GitHub, tools on and the GitHub tools off, and the composer holding `/github`
- WHEN send is requested
- THEN the dialog opens, the composer is empty, no user message is added, no ChatSend effect is emitted and no request starts

#### Scenario: Not in the history or the store [auto]
- GIVEN `/github` was run and then `hello` is sent
- WHEN the request is built and the store is read
- THEN the history holds `hello` only and the store holds no message with `/github`

#### Scenario: Arguments refused [auto]
- GIVEN the composer holding `/github now`
- WHEN send is requested
- THEN the system line `/github takes no arguments` appears, the composer still holds `/github now` and no dialog opens

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//github is a command`
- WHEN it is sent
- THEN the message `/github is a command` is sent to the engine and no dialog opens

#### Scenario: Other text is a normal message [auto]
- GIVEN the composer holding `what does /github do`
- WHEN send is requested
- THEN it is sent as a normal user message

#### Scenario: Already on [auto]
- GIVEN the GitHub toggle on, and in another run a chat already granted
- WHEN `/github` is sent
- THEN a system line says the GitHub tools are already on, no dialog opens and the composer is cleared

#### Scenario: Folder with no repository [auto]
- GIVEN a chat whose folder is not in a git repository
- WHEN `/github` is sent
- THEN a system line says the folder has no repository, and no dialog opens

#### Scenario: No origin or not GitHub [auto]
- GIVEN a repository with no `origin`, and in another run an `origin` on `gitlab.com`
- WHEN `/github` is sent
- THEN a system line says there is no `origin` remote, or that `origin` is not on GitHub, and no dialog opens

#### Scenario: Tools off [auto]
- GIVEN `[ai.tools] enabled = false`
- WHEN `/github` is sent
- THEN a system line says tools are off, no dialog opens and no grant exists

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/github`
- WHEN send is requested and the user presses `y` on the dialog
- THEN the stream is unaffected, no wait-or-cancel line appears and the grant applies from the next message

#### Scenario: Pending confirm blocks the dialog [auto]
- GIVEN a pending confirm in the pane
- WHEN `/github` is sent
- THEN the system line `Answer the pending confirm first` appears, the composer is kept and no dialog opens

### Requirement: The grant dialog
The dialog MUST be state of the chat pane drawn over its composer, like the pending confirm, and MUST name the sanitized `owner/name` of `origin` and say what is being allowed (the model may read this repository's issues and pull requests for this chat). Only an unmodified lowercase `y` MUST grant. Only `n` and Esc MUST decline. `Y`, Enter, Space, a modified `y`, Repeat and Release events and every other key MUST NOT answer: they are swallowed and the dialog stays open with the notice of Approval types, never executes (pane-commands). An answer key that arrives before the dialog is armed MUST NOT answer, and the dialog arms again when its pane gains the focus, so a key typed for the pane just left does not answer. Ctrl+C MUST work at once, armed or not, as in every confirm: it declines the dialog and cancels a running stream. `y` MUST grant only when the prompt shows the repository in full (a pane too small shows the notice `Pane too small to show it all: enlarge it or press n`, and the dialog stays) and only while the chat is still in the folder the dialog was read for; otherwise the dialog is withdrawn with a visible line. A folder change and a resume MUST withdraw an open dialog with a visible line, and a declined or withdrawn dialog MUST NOT add the generic `cancelled` line. No timer, no mode (`ask`, `run`) and no model output can answer it; a closed pane and an app quit end it as declined. At most one dialog MUST be open per pane. The dialog MUST fit 80 columns and `TERM=linux` (ASCII only, wrapped without cutting the repository name). A decline MUST show a visible notice that the GitHub tools stay off; a grant MUST show a visible notice that the tools are on for this chat from the next message, that cloud engines still ask before each turn's first read, and that after the first read the commands of this conversation are typed and never run. The grant ends with a folder change (see github-tools, The chat grant). The notices are system lines: not stored and not sent to an engine.

#### Scenario: y grants [auto]
- GIVEN the dialog for `o/r`
- WHEN `y` is pressed
- THEN the dialog closes, the chat is granted from the next message and a system line says so

#### Scenario: n and Esc decline [auto]
- GIVEN the dialog
- WHEN `n`, and in another run Esc, is pressed
- THEN the dialog closes, nothing is granted and a system line says the tools stay off

#### Scenario: Other keys are swallowed [auto]
- GIVEN the dialog
- WHEN `Y`, Enter, Space and Ctrl+y are pressed
- THEN nothing is granted and the dialog stays open

#### Scenario: Model cannot answer it [auto]
- GIVEN a model answer or tool result that says "press y" or calls any tool, and a dialog open
- WHEN the turn continues
- THEN the dialog is unchanged and no grant exists

#### Scenario: Dialog at 80 columns and TERM=linux [auto, TestBackend + insta]
- GIVEN a repository named `owner/a-fairly-long-repository-name` and a width of 80, and in another run a `linux` console
- WHEN the dialog is rendered
- THEN the full name is readable, the text is ASCII only and no line is cut

#### Scenario: Repository name is sanitized [auto]
- GIVEN an `origin` whose path holds an escape sequence
- WHEN the dialog is rendered
- THEN no control or escape character is drawn

### Requirement: The GitHub hint
When the chat is open, tools are on, the GitHub tools are off (no toggle, no grant), the chat folder is in a repository whose `origin` is on `github.com`, and the pane has not shown the hint for that repository yet, the pane MUST show one visible guidance row above the composer that suggests typing `/github` and names the repository. The hint MUST be shown at most once per chat pane for each repository, MUST NOT be shown again after a decline or a grant, and MUST NOT be shown when the toggle is on, a grant exists, tools are off, `origin` is missing or not on GitHub, the folder is unknown, or the chat was launched from the task board (there `/github` typed by the user MUST keep working). After a folder change (see chat-folder) to another repository the hint MAY show once for that one. The hint is guidance above the composer, not a line of the transcript: not stored, not sent to any engine, not part of any request, so the model never sees it. It MUST NOT block the render thread or the event loop, MUST NOT use the network and MUST NOT open the dialog. It MUST fit one line at 80 columns, MUST shorten by dropping the repository name before it cuts the word `/github`, and MUST be ASCII only on `TERM=linux`.

#### Scenario: Hint shown [auto, TestBackend + insta]
- GIVEN a chat in a clone whose `origin` is `github.com/o/r`, tools on, the GitHub tools off
- WHEN the pane is shown
- THEN one guidance row above the composer suggests `/github` and names `o/r`, and no dialog is open

#### Scenario: Hint shown once [auto]
- GIVEN the hint was shown
- WHEN the user sends five messages, switches tabs and back, and the pane redraws
- THEN the hint line is shown no more than once for `o/r`

#### Scenario: No hint after decline or grant [auto]
- GIVEN the hint was shown and `/github` was declined, and in another run granted
- WHEN a new message is sent
- THEN no hint appears again for `o/r`

#### Scenario: No hint when it does not apply [auto]
- GIVEN each of: the toggle on; a grant; tools off; no `origin`; `origin` on `gitlab.com`; an unknown folder
- WHEN the pane is shown
- THEN no hint appears

#### Scenario: No hint in a task chat [auto]
- GIVEN a chat launched from the task board in a worktree whose `origin` is `github.com/o/r`
- WHEN the pane is shown
- THEN no hint appears, and `/github` typed there still reads the origin for the dialog

#### Scenario: Model never sees the hint [auto]
- GIVEN the hint was shown
- WHEN the next request is built and the store is read
- THEN neither holds the hint text

#### Scenario: Hint at 80 columns and TERM=linux [auto, TestBackend + insta]
- GIVEN a width of 80 and a long repository name, and in another run a `linux` console
- WHEN the hint is rendered
- THEN it takes one line, `/github` is intact, and on the console it is ASCII only

#### Scenario: New repository after /cd [auto]
- GIVEN the hint was shown for `o/a`, with a grant for `o/a` in another run, and the folder changes to a clone of `o/b`
- WHEN the pane is shown
- THEN the grant has ended and the hint may show once for `o/b`

### Requirement: read_pane approval preview
A pending `read_pane` approval MUST be drawn as a scrollable preview of the EXACT text that would be sent: after `redact(clean())`, with the truncation marker if any, and naming the pane (`read pane N`). The preview MUST scroll with the keys the prompt shows, and the same frozen value MUST be what is drawn and what `y` sends. The preview reuses the batch-review view: `y` stays locked until every line has been seen (scrolled to), then arms after the arming delay, as in the existing batch review. Keys `n`, Esc and Ctrl+C deny; the arming delay of the Approval prompt applies. The composer text and cursor MUST be kept. The model's text is untrusted: control and escape sequences MUST NOT reach the terminal.

#### Scenario: Exact preview, scrollable [auto, TestBackend + insta]
- GIVEN a frozen text of 60 lines with a secret assignment
- WHEN the prompt is rendered and scrolled down
- THEN later lines appear, the secret is redacted, and the drawn text equals the text `y` sends

#### Scenario: y locked until every line is seen [auto]
- GIVEN a frozen text longer than the preview rows
- WHEN `y` is pressed before the last line has been seen
- THEN nothing is sent; after scrolling to the end and the arming delay, `y` sends the frozen text

#### Scenario: Deny returns nothing [auto]
- GIVEN a pending `read_pane` prompt
- WHEN the user presses `n`
- THEN the tool result is a denial, no screen text is returned, and the composer still holds its draft

#### Scenario: Escape sequences neutralised [auto]
- GIVEN a screen holding `\x1b[2J` and a bidi override
- WHEN the preview is drawn
- THEN neither reaches the terminal

### Requirement: read_pane notices
The chat MUST show a visible notice (a system line, never silence) for each of these outcomes of `read_pane`: denied by the user; pane gone (closed before the prompt opened, so there is nothing to read; no prompt); empty screen (denied, no prompt); text truncated by the cap; scrollback requested in a pane running an alternate-screen (full-screen) app, where only the visible grid is read. The model MUST also receive a result that states the outcome.

#### Scenario: Denied [auto]
- GIVEN a pending `read_pane` prompt
- WHEN the user denies it, or it times out
- THEN a notice says the read was denied and the model gets a denied result

#### Scenario: Gone pane [auto]
- GIVEN `read_pane` on a pane that closed before the prompt opened
- WHEN the call is served
- THEN no prompt opens, a notice says the pane is gone, and the result is an error

#### Scenario: Empty screen [auto]
- GIVEN a pane with a blank screen
- WHEN the call is served
- THEN the call is denied without a prompt, a notice says the screen is empty, and the result tells the model the screen is empty

#### Scenario: Truncated [auto]
- GIVEN a read that exceeds the 8 KiB cap
- WHEN the prompt opens
- THEN the preview and a notice state the text was cut and the tail kept

#### Scenario: Scrollback in a full-screen app [auto]
- GIVEN a pane running an alternate-screen app and `scrollback: 50`
- WHEN the call is served
- THEN the visible grid is read and a notice says scrollback is unavailable there

### Requirement: Worker-flow notices are transcript notices [W1, W2, W7, W8]
Every notice this change introduces (undelegated reply, silent worker outcomes, spawn refusals, the Write-off refusal, gate refusals and overrides, the clarification limit, the same-model warning, the local-reviewer limits, the cloud-diff notice, the queue-for-one-writer notice) MUST be a system line in the pane's transcript. Each MUST be ASCII, short, neutral in tone, never sent to a model as history, never saved as a chat message, and included in yank and COPY like other system lines. A notice MUST be shown each time its condition occurs. The Write-off refusal notice MUST name the `Write` toggle and the step to turn it on from the chat.

#### Scenario: Notice is a system line, not history [W1, auto]
- GIVEN a notice raised during a run
- WHEN the next orchestrator turn is built
- THEN the history does not hold it, and the transcript still shows it

#### Scenario: Notice repeats [W1, auto]
- GIVEN the undelegated-reply condition happens in two turns
- WHEN each turn ends
- THEN the notice is shown after each

### Requirement: Worker asks are labelled and queued [W5, W6, W9]
A worker's command ask, line-limit ask and outside-brief ask MUST show the label `worker n/m <kind> <engine>><model>` and join the worker approval queue (one prompt visible at a time, FIFO, the count waiting shown), like a worker's read ask. Each answer applies to its own prompt, reaches the session of the worker that asked, and reaches no other worker. Cancelling a worker denies its pending and queued asks. A timer never answers any of them.

#### Scenario: Command ask reaches its own worker [W5, auto]
- GIVEN workers 1 and 2 each calling `run_command`
- WHEN the user answers the first prompt `y` and the second `n`
- THEN worker 1's command runs, worker 2's ends `denied`, and neither answer reaches the other worker

#### Scenario: Ask shows the label [W5, auto]
- GIVEN worker 2 of 3, kind `simple` on `ollama>llama3:8b`, asking to run `cargo test`
- WHEN the prompt is drawn
- THEN it shows `worker 2/3 simple ollama>llama3:8b` with the program, args and cwd

#### Scenario: Cancel denies the ask [W9, auto]
- GIVEN a worker with a pending line-limit ask
- WHEN the worker is cancelled
- THEN the ask ends as denied and no extra lines are written

### Requirement: A limit and a clarification stop are visible in the run row [W8, W9]
A worker row whose worker ended "needs specification", or ended with a split chosen, MUST show that state in its status text, and the run state MUST show the clarification round of the brief (`round n of 2`) while a brief is being clarified.

#### Scenario: Row shows the round [W8, auto, TestBackend + insta]
- GIVEN a `simple` worker that ended "needs specification" in round 2
- WHEN the row and run state are rendered
- THEN the row says it needs specification and the run state shows `round 2 of 2`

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

### Requirement: The `/agents` command
`/agents` MUST be a user-only composer command, parsed like `/cost`: recognized when the composer text, trimmed of surrounding whitespace, is exactly `/agents` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and opens the agent overview (see agent-overview, modal-input AGENTS mode). It MUST work while a stream runs in the pane (the send-refusal rule does not apply), while an approval is pending, in a conversation with no messages and when no engine is configured. `/agents` followed by anything (`/agents now`) MUST show the system line `/agents takes no arguments` and keep the composer text. `//agents` MUST send the message `/agents` with one slash less. The composer rule that only `/cd` is a command is extended: `/cd`, `/cost`, `/feedback`, `/github` and `/agents` are the user-only commands, and any other text starting with `/` is a normal message.

#### Scenario: Not a message [auto]
- GIVEN an idle chat and the composer holding `/agents`
- WHEN send is requested
- THEN no user message is added, no ChatSend effect is emitted, the composer is empty and the overview is open

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/agents`
- WHEN send is requested
- THEN the overview opens, the stream is unaffected and no wait-or-cancel line appears

#### Scenario: Works with an approval pending [auto]
- GIVEN a pending approval and the composer holding `/agents`
- WHEN send is requested
- THEN the overview opens and the approval is still pending

#### Scenario: Arguments are refused with a visible line [auto]
- GIVEN the composer holding `/agents now`
- WHEN send is requested
- THEN the system line `/agents takes no arguments` is shown, the composer text is kept and no overview opens

#### Scenario: Not stored, not sent [auto]
- GIVEN `/agents` was run and then `hello` is sent
- WHEN the request is built and the store is read
- THEN the history holds `hello` only and the store holds nothing from `/agents`

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//agents is a command`
- WHEN it is sent
- THEN the message `/agents is a command` is sent to the engine and no overview opens

### Requirement: Agent rows come from one read-only snapshot
A chat pane MUST expose one read-only snapshot of its agent rows: its own row (state, engine and model of the request as sent, folder, state start instant, waiting flag, pending ask) and one row per worker of its orchestra run. The snapshot MUST NOT expose message content, composer text, tool results or the transcript, and taking it MUST NOT change any chat state. The mapping of the chat state to the row state is: pending approval is `waiting`; a running stream or a live worker is `working`; no stream is `idle`; an ended worker is `done`, `failed`, `cancelled` or `timed out` according to how it ended.

#### Scenario: Snapshot of a streaming chat [auto]
- GIVEN a streaming chat with composer text `draft` and a transcript
- WHEN the snapshot is taken
- THEN it holds one `working` row with engine, model of the request, folder and start instant, and no text of `draft` or the transcript

#### Scenario: Pending approval is waiting [auto]
- GIVEN a streaming chat with a pending `run_in_pane` approval
- WHEN the snapshot is taken
- THEN the row is `waiting` and carries the tool and its argument summary as the ask

#### Scenario: Snapshot changes nothing [auto]
- GIVEN any chat state
- WHEN the snapshot is taken twice
- THEN both are equal and the chat state is unchanged

#### Scenario: Worker end states [auto]
- GIVEN workers that finished, failed, were cancelled and timed out
- WHEN the snapshot is taken
- THEN the rows read `done`, `failed`, `cancelled` and `timed out`

### Requirement: Approvals need the full view by their kind (S2)
Whether a pending approval needs the full view MUST be derived from its ask kind (`ApprovalAsk::needs_full_view`), not from a settable flag. The kinds that need it are those whose command, path or batch the panel cannot show in full or that have their own view or facts: batch review, commit, screen, folder, GitHub grant, tool grant, drive grant and panes. Every other kind (for example `read` and `run`) does not. The result MUST be part of the snapshot ask. It MUST NOT change how the chat itself shows or answers the approval (see Approval prompt): the chat prompt and its keys are unchanged. Only the agent overview reads it, to refuse `y`/`n` from the panel.

#### Scenario: Default unset [auto]
- GIVEN an ordinary `run_in_pane` approval
- WHEN the snapshot is taken
- THEN the ask does not need the full view

#### Scenario: Full-view kinds are fixed [auto]
- GIVEN one ask of each kind in the list above and an ordinary `read` and `run`
- WHEN `needs_full_view` is asked
- THEN the listed kinds say yes and the ordinary ones say no

#### Scenario: A full-view kind does not change the chat prompt [auto]
- GIVEN a pending approval of a full-view kind
- WHEN the agent overview is opened, drawn and closed
- THEN the chat prompt (target, command, keys) is the same before, during and after, and the ask is still pending

#### Scenario: Full-view kind reaches the snapshot [auto]
- GIVEN an approval of a full-view kind
- WHEN the snapshot is taken
- THEN the ask is marked as needing the full view

### Requirement: The `/tasks` command (S1)
`/tasks` MUST be a user-only composer command, parsed like `/cost` and `/agents`: recognized when the composer text, trimmed of surrounding whitespace, is exactly `/tasks` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and opens the task board (see task-board, modal-input TASKS mode). It MUST work while a stream runs in the pane (the send-refusal rule does not apply), while an approval is pending, in a conversation with no messages and when no engine is configured. `/tasks` followed by anything (`/tasks now`) MUST show the system line `/tasks takes no arguments` and keep the composer text. `//tasks` MUST send the message `/tasks` with one slash less. The set of user-only commands is `/cd`, `/cost`, `/feedback`, `/github`, `/agents` and `/tasks`; any other text starting with `/` is a normal message. Outside a git repo the board does not open and a system line says tasks need a git repo; the composer is cleared.

#### Scenario: Not a message [auto]
- GIVEN an idle chat and the composer holding `/tasks`
- WHEN send is requested
- THEN no user message is added, no ChatSend is emitted, the composer is empty and the board is open

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/tasks`
- WHEN send is requested
- THEN the board opens and the stream is unaffected

#### Scenario: Works with an approval pending [auto]
- GIVEN a pending approval and the composer holding `/tasks`
- WHEN send is requested
- THEN the board opens and the approval is still pending

#### Scenario: Arguments are refused with a visible line [auto]
- GIVEN the composer holding `/tasks now`
- WHEN send is requested
- THEN the system line `/tasks takes no arguments` is shown, the composer text is kept and no board opens

#### Scenario: Not stored, not sent [auto]
- GIVEN `/tasks` was run and then `hello` is sent
- WHEN the request is built and the store is read
- THEN the history holds `hello` only and the store holds nothing from `/tasks`

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//tasks is a command`
- WHEN it is sent
- THEN the message `/tasks is a command` is sent to the engine and no board opens

#### Scenario: Outside a git repo [auto]
- GIVEN a chat whose folder is not in a git repo and the composer holding `/tasks`
- WHEN send is requested
- THEN a notice says `git init first: tasks need a local repo`, the composer is empty and no board opens

### Requirement: A chat launched for a task starts in its worktree (S3)
A chat opened for a task (see agent-launch) MUST start with the task's worktree as its folder, through the normal open path (folder probe and jail). Its origin cwd, memory area and system-prompt folder context MUST come from the worktree, and its `.lzr` memory MUST resolve to the main checkout's `.lzr` (see project-memory-store). The chat MUST be linked to the task (the link is in memory only). If the folder is refused, the chat MUST NOT open and a notice MUST say so; there is no silent fallback to another folder. `/cd` inside such a chat follows the existing `/cd` rules and MUST NOT unlink the task.

#### Scenario: Folder is the worktree [auto]
- GIVEN a task with a worktree and the chat chosen in the picker
- WHEN the chat opens
- THEN its folder is the worktree, not the main checkout

#### Scenario: Memory resolves to the main checkout [auto]
- GIVEN the same chat saves a note
- WHEN the note is written
- THEN it goes to the main checkout's `.lzr/` and the `area` is repo-relative

#### Scenario: Refused folder [auto]
- GIVEN a worktree the jail refuses
- WHEN the launch runs
- THEN no chat opens and a notice says the folder was refused

#### Scenario: Snapshot keeps task link out of content [auto]
- GIVEN a chat linked to a task
- WHEN the agent snapshot is taken
- THEN it holds no message content, composer text or tool results (the task id is the only added field)

### Requirement: Local badge
A chat pane whose rule requires local engines (see project-engine-policy, Sources and how they combine; any source, the global switch included) MUST show the badge ` LOCAL ` on its top row, in the style family of AUTO, RUN and ORCH, just left of the ORCH badge when that one is drawn, else just left of the mode badge. When only one column is left it MUST be drawn as `L`; with no room it MUST be omitted, never drawn partially, and it MUST NOT displace the mode badge, the ORCH badge or the batch badge. It MUST be absent when the chat's rule does not require local. It follows the chat's rule as it is now: it appears and goes with a folder change and with a menu save of the global switch.

#### Scenario: Badge in a marked project [auto, TestBackend + insta]
- GIVEN a chat in a folder covered by a project entry with `local_only = true`, in ORCH mode, rendered 80x12
- WHEN drawn
- THEN the top row holds ` LOCAL ` left of ` ORCH `, and the mode badge is where it is without this requirement

#### Scenario: No rule, no badge [auto, TestBackend + insta]
- GIVEN a chat in an unmarked folder and local-only mode off
- WHEN drawn
- THEN the render equals the one without this requirement

#### Scenario: Narrow [auto]
- GIVEN a chat whose rule requires local and widths from 0 to 40
- WHEN drawn at each width
- THEN nothing panics, the badge is ` LOCAL `, `L` or absent, never cut, and the other badges keep their places

#### Scenario: Follows the folder [auto]
- GIVEN a chat with the badge in `/w/acme` (marked)
- WHEN `/cd /w/oss` (unmarked) is confirmed
- THEN the badge is gone
