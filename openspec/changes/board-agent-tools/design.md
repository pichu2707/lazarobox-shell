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

## The name of a server

It is the one in the question of the call (`ApprovalAsk::External`), which the host always makes for a server tool, also when the server level answers it. The qualified name `server__tool` is never split. A call to a server that local only refuses has no question and shows under its qualified name.

## Available

Only what the runtime said it has running for the turn, in the event that already told the weight of the external tools. Each send forgets the last answer until the new one comes. The config and the loadout say what could start, and a server that fails to start is in both.

## The room

The question and its keys take their rows first and the tools row takes one of the rest, so the question is drawn the same with or without it. What `y` compares (the summary, whether it is whole, the terminal) does not hold the tools.

A server nobody called gives way to a tool that was called: at 38 columns two idle servers hid every tool of the agent.
