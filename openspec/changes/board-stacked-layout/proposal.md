# Proposal: The chat under the list, and tiles that scroll

Asked for by the owner on 2026-12-19, after the demo with six agents. One pull request, after the first one of `board-agents-beside` and before its part on who waits and who has finished.

## Intent

With a chat open, the list, the tiles and the chat stand side by side and the tiles get the least room: 66 of 165 columns, two per row. The tiles are what the owner watches.

## Rules

- The chat goes under the list, in one left column. The tiles take all the rest, at full height: about 104 of 165 columns, three per row.
- The list takes the rows its tasks need, up to a limit, and scrolls inside it. The chat takes the rest of the column.
- A body too low for one over the other keeps the chat at the side; one too narrow alternates, as today. The chat never gets less width than its minimum.
- **The user sizes the chat as needed:** one key, the same from the list and from the chat, goes between the chat under the list and the chat in the whole body. It replaces the three keys of the zoom for this. The size chosen stays while the board goes from one agent to another.
- With the chat in the whole body, one row still says which agents need attention, with their task numbers.
- The tile of the agent that is open stays in its place, marked. Opening or closing a chat does not move the others.
- **Up to 10 agents are shown at once when the screen has room for tiles of a useful size. From there on the tiles keep their size and the grid scrolls by rows.** A smaller screen starts to scroll sooner: a tile never gets too small to read its question.
- The selected tile is always in view. `PageUp`, `PageDown` and the wheel move the grid.
- The board says how many agents are out of view above and below, and whether one of them waits or has failed. A waiting agent is never hidden in silence.
- **The tile and the row of an agent that needs the user blink:** its border goes slowly between its two weights or colours, about once a second. Only an agent that waits for an answer keeps blinking, until it is answered. One that has finished or failed blinks a few times and then stays marked, until it is opened. The text inside never blinks.
- Blinking is never the only sign: the chip, the mark and the count say the same. It can be turned off in the config, and a board with nobody waiting does not redraw for it.
- An agent that needs the user and is out of view makes the line that counts it blink.
- **A tile is named by its task:** `#1 Create the project` comes first on its border, then the state. The number is never cut; the title gives way first. The address `t3 p4` leaves the tile. An agent of another project puts the project before the number; a chat with no task shows its title and no number.
- The same number and title name the agent everywhere: list, tile, header of the chat and notices.
- **The number goes to the agent:** typing it on the board selects that task and its tile, also when out of view, and `Enter` opens it. Numbers of several digits work. A number with no task says so.
- The tail of a tile leaves out the context block lazarobox adds to the first message: it shows what the agent says and does.
- The scroll replaces the pages (`1-6 · 7-12`).
- An approval that is not whole on screen cannot be given, as today. No terminal of an agent changes size.

## Success criteria

- At 165x42 with six agents and a chat open, the six tiles are in view in two rows.
- With 14 agents, the board shows 10 or as many as fit, says how many are left and whether any waits, and reaches all of them with the keys and the wheel.
