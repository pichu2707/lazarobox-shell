# Design: the tools of the agents on the task board

## Where the calls come from

Only the host that runs the calls tells them (`StreamEvent::ToolCall` and `ToolResult`), on every engine: a server engine hands its calls to it and a CLI reaches it through the MCP session of lazarobox. No figure is read from the output of an engine.

| Engine | lazarobox tools and MCP servers | Its own tools |
|---|---|---|
| ollama, llamacpp | seen | it has none |
| claude, codex, gemini | seen | off; the decoder ends the turn at the first one |
| opencode, lmstudio, vllm | not given | opencode: denied, and the decoder ends the turn; the others have none |
| a terminal agent | not given | not seen |

The last two rows read `no data`. The list of the engines that get tools is `MCP_VERIFIED`, the one the requests use.

## Counting

`ChatState` keeps each call by the id of the host (`tool_use.rs`), apart from the tool rows: those leave with the transcript when a conversation is resumed, and the span here is that of the usage. Every figure is derived when it is read, so a call whose turn or run ended cannot stay as running.

The host tells a call of a worker twice, in the turn of the coordinator and in the transcript of the worker. The id makes it one, and the transcript says whose it is.

`×N` is work done. A failed, denied or cut call is `✗N`: in one number they would read as done, and leaving them out would hide an agent that only fails.

The status of a result says whether the tool answered, not whether its command worked: `run_command` that exits with 101 is `Ok`, and the model needs it so. The result carries a second value, `Work`, set by the host: done or failed by the exit code of `run_command`, unknown for every `run_in_pane`, since a pane tells no exit status. The unknown ones are `?N`: left out they would hide a tool the agent uses.

## The name of a server

The event of the call carries the server and the tool, so the qualified name `server__tool` is never split and a call that local only refuses, which asks nothing, counts in the entry of its server.

## In use

The calls are short and a colour is easy to miss, so the state says the newest one in words and the row marks it with `▸`. Its time needs no timer: the board draws on each animation step while an agent works. A call that waited for the user starts again when the app takes the answer, so the time of the question is never time in use.

The transcript of a worker tells its call before the chat asks for it. It says that the call asks, and the call is held, in no figure, until the event of the chat comes or the call ends.

## Available

Only what the runtime said it has running for the turn, in the event that already told the weight of the external tools. Each send forgets the last answer until the new one comes. The config and the loadout say what could start, and a server that fails to start is in both.

## The room

The question and its keys take their rows first and the tools row takes one of the rest, so the question is drawn the same with or without it. What `y` compares (the summary, whether it is whole, the terminal) does not hold the tools.

A tool that failed goes right after what runs: behind `+N` nobody would see it.

A server nobody called gives way to a tool that was called: at 38 columns two idle servers hid every tool of the agent.
