# Design: the usage of the agents on the task board

## Figures

`StreamEvent::UsageSoFar` carries what the ended requests of a turn add up to. Each one replaces the last and the final `StreamEvent::Usage` replaces them all; only a turn cut before that stores it, as partial. It is an event of its own so that nobody who adds up `Usage` counts a request twice.

`ChatState::spent()` is the session of `/cost` plus the turn in flight. A worker's own figure is kept beside it, for its tile, until its run ends.

`App::agent_spent` (`src/app/tasks/usage.rs`) is the one place where the board gets a figure. Another source, such as OxideGate, goes there. There is no trait for it: there is one source.

## Whose it is

`core/tasks/usage.rs` uses the providers of the usage dashboard. Two things differ: the board says `Claude` and not `Anthropic`, the word the owner uses for the agent, and an Ollama cloud model is `Other`, because `Local` would say that it stays on the machine.

## Where it goes

- A row over the status from 6 inner rows, because the status of a waiting agent already fills a narrow tile. Lower tiles share the status row, after it.
- Dollars in the header only: one engine gives them and only at the end of a turn, so on a tile they would take the room of the model on some tiles and be missing on the rest.
- `these agents:` and not `total:`, so it is not read as the `today:` of the status bar.

## Drawing

Every event of a chat already draws its pane or the open board. No timer was added.
