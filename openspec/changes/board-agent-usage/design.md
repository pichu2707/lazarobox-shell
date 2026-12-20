# Design: the usage of the agents on the task board

## Figures

`StreamEvent::UsageSoFar` carries what the ended requests of a turn add up to. Each one replaces the last and the final `StreamEvent::Usage` replaces them all; only a turn that ends without it stores it, as partial. It is an event of its own so that nobody who adds up `Usage` counts a request twice.

`ChatState::spent()` is the session of `/cost` plus the turn in flight. A worker's own figure is kept beside it, for its tile, until its run ends.

`App::agent_spent` (`src/app/tasks/usage.rs`) is the one place where the board gets a figure. Another source, such as OxideGate, goes there. There is no trait for it: there is one source.

A figure that lacks something is a floor and takes the `~` of the tables of `/cost`. `Spent` carries it for the tokens and for the dollars apart: a claude turn that was cut keeps its tokens and has no dollars.

### Not proven with a real session

claude telling its usage in the middle of a turn rests on a message written by hand (`message_delta` with `stop_reason: "tool_use"`), in the tests and in the demo. No captured fixture of the repository has one. It must be checked with a real claude session that calls a tool; if the real stream differs, the figure moves only at the end of the turn, as for codex.

## Whose it is

`core/tasks/usage.rs` uses the providers of the usage dashboard. Two things differ: the board says `Claude` and not `Anthropic`, the word the owner uses for the agent, and an Ollama cloud model is `Other`, because `Local` would say that it stays on the machine.

## Where it goes

- A row over the status from 6 inner rows, because the status of a waiting agent already fills a narrow tile. Lower tiles share the status row, after it.
- Dollars in the header only: one engine gives them and only at the end of a turn, so on a tile they would take the room of the model on some tiles and be missing on the rest.
- `these agents:` and not `total:`, so it is not read as the `today:` of the status bar.

## Drawing

Every event of a chat already draws its pane or the open board. No timer was added.
