# Proposal: Related agents share a border colour

Approved by the owner on 2026-12-19. One small pull request, after `fix/board-accidental-close`.

## Intent

With several agents working at once, the board does not show which ones belong together. The border colour of a tile repeats the state its chip already tells.

## Rules

- Two agents are related when they work on the same task, or on tasks joined by pending dependencies, directly or through other tasks. A done task joins nothing, so a finished first task does not turn the whole project into one group.
- The tiles of a group share one border colour. The `#id` of its tasks in the column has the same colour.
- An agent related to no other task or agent, or with no task, keeps the muted border.
- The state stays in the chip, in its own colour. A waiting tile keeps its thick border.
- Group colours are not the state colours (waiting, running, failed, done). They may repeat when there are many groups: the task number stays the sure reference, and colour is never the only sign.
- A group keeps its colour while the board is redrawn, its agents change state or its tiles change order.
- Tasks of another repository never join a group here.

## Modified Capabilities

- `task-board`: the tile border and the task id show the group instead of the state.

## Success criteria

- Two tasks that wait for the same pending task, and that task, show one colour on their tiles and ids.
- When that task is done, the two no longer share a colour, unless another pending task joins them: alone, each goes back to the muted border.
- A waiting agent is still the first thing seen on the board.
