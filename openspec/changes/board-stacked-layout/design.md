# Design: The chat under the list

Implements proposal.md. Base: `feat/board-agent-beside`. It changes D1 (the open chat left the grid), D4 and D5 of `board-agents-beside/design.md`; D2, D3 and D11 stay as they are. Sizes are columns x rows. The body is the terminal without the tab bar and the status line: 165x40 in a terminal of 165x42.

## S1. Where things go

```text
Supervise · 6 tasks · 6 agents · 6 live · 2 waiting
#1 ! doing  Create the project  ┌▸ #1 Create the project  ! waiting ┐┌ #2 Blog models ...
▸ t2 p2 chat waiting 12s        │                                   ││
#2 doing  Blog models           │                                   ││
  t3 p4 chat running 40s        │                                   ││
#1 Create the project · my-site · ! waiting 12s ─────               ││
› Work on task #1               │                                   ││
...                             └ waiting 12s · answer in the chat ─┘└
1 waiting · Ctrl+Space h board · keys go to #1 Create the project
```

| Part | Size |
|---|---|
| Left column | 3/8 of the body, at least 49 for the chat, and 1 empty column after it |
| Tiles | The rest, from the header to the footer: 104 of 165, 70 of 120, 52 of 102 |
| List | The rows its tasks need, at most half of the column |
| Header of the chat | 1 row, filled with a line: it is what separates list and chat |
| Chat | The rest, never less than 14 rows |
| Header and footer of the board | The whole width |

With no chat open the list keeps its column of today (24 to 40) and its full height.

**Which layout**, from the size alone, so that no task or agent changes it:

| Body | Layout |
|---|---|
| 102 columns or more, 22 rows or more (a terminal of 24) | Chat under the list |
| 102 or more, fewer rows | Chat at the side, as before: 2/5, at least 49 |
| Fewer than 102 columns | One side at a time, as before |

14 rows hold a command question with its folder and keys, and the composer. 22 is header, footer, a list of 5, the row of the chat and those 14. Rejected: stacking from 78 columns, where it would fit; tiles of 28 beside a list of 5 rows show less than one side at a time.

**The rows of the list** are counted once, at the end of each update, next to the check that already lays the chat out again. The geometry is asked many times per key and cannot build the agents each time. The help under a selected task is not counted: the chat would change size with each `Up` or `Down`. Those rows scroll.

The list scrolls as it does today: the selected task, with its agents, is always in view.

## S2. The open agent keeps its tile

- The grid holds every agent. The open one has `▸` before its name, and the name in the accent colour. Its border keeps its group and its weight.
- Opening and closing change the width of the tiles, never their order.
- `y` and `n` on the tile of the open chat answer nothing: `tasks: that chat is open; Enter goes to it`. The same question would otherwise take keys in two places. `i` works as on any tile.
- The footer still counts the others that wait.

## S3. Names

One value, `Name { project, number, title }`, made in one place (`App::agent_name`) and used by the tile, the header, the footers and the notices.

| Agent | Name |
|---|---|
| Of a task of this board | `#1 Create the project` |
| Of a task of another repository | `my-api #3 Title`, the project cut to 12 columns |
| Worker | `#1 w2 Create the project` |
| Chat with no task | Its title, else `new chat`; `board chat` for the one of `o` |
| Terminal agent | `#1 Title`; its program is at the right, where a chat has its engine |

On the border: name, state, loadout, and engine at the right. What does not fit goes in this order: the engine, the loadout down to `…`, the title, the project. Number and state stay whole at 28 columns.

The rows of the list keep `t3 p5`: they are under the name of their task already, and it is what `Ctrl+Space b 3` needs.

## S4. The tail

A user message that starts with the block lazarobox adds shows only what follows it (`Work on task #1, described above.`). The block goes before the cut at 4 KiB, or its end would show. A block that is not closed is text as any other.

## S5. Keys

`Ctrl+Space k` goes to the list as `h` does, in every layout. `j` and `l` still say what is there.

## S6. Scroll by rows (PR B)

- **Useful tile: 34x8.** The grid shows `min(agents, 10)` at that size or larger. If not even one fits, the minimum of today (28x6) decides.
- Columns: as many as today for the tiles in view (`cells`), at most `width / 34`. Rows in view: `min(height / 8, ceil(10 / columns))`. 165x42 with a chat: 3 columns and 4 rows, 12 places, so 10 agents are seen whole; 120x40: 2 and 4; 80x24: 1 and 2.
- State: `top`, the first row in view. It replaces `Pager`. With every agent in view `top` is 0 and the last row stretches as today; when it scrolls all tiles have the same size.
- Moving the selection changes `top` by the least that shows the tile whole. The tile of the open agent counts as selected when a chat opens. A resize or an agent that goes clamps `top` and then does the same.
- `PageUp` and `PageDown` move by the rows in view, the wheel by one row. They move `top` only; the next arrow brings the selection back. At an end they say so.
- **Out of view:** one row under the header and one over the footer, only when there is something there: `↑ 3 more · 1 waiting` and `↓ 4 more · 1 failed`. They take their row from the grid before it is divided. The list says the same with its tasks.

## S7. The size of the chat (PR B)

`z` on the board and `Ctrl+Space z` in the chat go between the chat under the list and the chat in the whole body. `Board.zoom` stays true from one agent to another and when the board gets the keys. In the whole body, the row over the footer says who needs attention: `! #2 · ! #5 · ✗ #6`.

## S8. Going to a number (PR B)

- A digit on the board, with no question or field open, starts a number; the next ones add to it, up to 6. The footer shows it: `go to #12`.
- Each digit selects the task with exactly that number, its tile and its row, and scrolls to them. `1` `2` selects #1 and then #12.
- It expires **1 second** after the last digit, or with any other key, which does its own work: `1` `Enter` opens #1 at once. After that a digit starts again.
- With no task of that number and none that starts with it: `tasks: no task #7`. With a longer one possible, nothing is said until it expires or `Enter` is pressed, which opens nothing.

## S9. Room for the blinking

It belongs to the change on who waits and who has finished. What it needs is here: the weight and colour of a tile's border come from one function of the tile, the mark in the list is its own cell, and the rows of S6 that count agents out of view are lines of their own. None of them takes a clock now.
