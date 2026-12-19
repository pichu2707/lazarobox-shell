# Proposal: The chat under the list, and tiles that scroll

Asked for by the owner on 2026-12-19, after the demo with six agents. One pull request, after the first one of `board-agents-beside` and before its part on who waits and who has finished.

## Intent

With a chat open, the list, the tiles and the chat stand side by side and the tiles get the least room: 66 of 165 columns, two per row. The tiles are what the owner watches.

## Rules

- The chat goes under the list, in one left column. The tiles take all the rest, at full height: about 104 of 165 columns, three per row.
- The list takes the rows its tasks need, up to a limit, and scrolls inside it. The chat takes the rest of the column.
- A body too low for one over the other keeps the chat at the side; one too narrow alternates, as today. The chat never gets less width than its minimum.
- Zoom still gives the chat the whole body.
- The tile of the agent that is open stays in its place, marked. Opening or closing a chat does not move the others.
- **Up to 10 agents are shown at once when the screen has room for tiles of a useful size. From there on the tiles keep their size and the grid scrolls by rows.** A smaller screen starts to scroll sooner: a tile never gets too small to read its question.
- The selected tile is always in view. `PageUp`, `PageDown` and the wheel move the grid.
- The board says how many agents are out of view above and below, and whether one of them waits or has failed. A waiting agent is never hidden in silence.
- The scroll replaces the pages (`1-6 · 7-12`).
- An approval that is not whole on screen cannot be given, as today. No terminal of an agent changes size.

## Success criteria

- At 165x42 with six agents and a chat open, the six tiles are in view in two rows.
- With 14 agents, the board shows 10 or as many as fit, says how many are left and whether any waits, and reaches all of them with the keys and the wheel.
