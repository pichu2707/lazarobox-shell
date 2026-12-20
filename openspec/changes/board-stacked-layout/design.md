# Design: The chat under the list

Implements proposal.md. Base: `feat/board-agent-beside`. It changes D1 (the open chat left the grid), D4 and D5 of `board-agents-beside/design.md`; D2, D3 and D11 stay as they are. Sizes are columns x rows. The body is the terminal without the tab bar and the status line: 165x40 in a terminal of 165x42. The main size is the owner's, 194x35; 165x42, 120x40, 80x24 and 40x12 are checked too.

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
| Tiles | The rest, from the header to the footer: 122 of 194, 104 of 165, 70 of 120, 52 of 102. All of one size: a last row with fewer tiles leaves its room empty |
| List | The rows its tasks need, at most half of the column |
| Header of the chat | 1 row, a heavy line from edge to edge with the name on it: it is what separates list and chat |
| Chat | The rest, never less than 14 rows |
| Header and footer of the board | The whole width |

At 194x35 six tasks take 12 rows, the chat 18 with its header, and six tiles are in view, about 40x15.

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

One value, `Name { project, number, title }`, made in one place (`App::agent_name`) and used by the tile, the header and the footers. **Notices and the prompt of the input line use its part without the title** (`#1`, `my-api #3`, `#1 claude` for a terminal agent, `the chat`): the spec forbids task titles there, and this change keeps that rule.

| Agent | Name |
|---|---|
| Of a task of this board | `#1 Create the project` |
| Of a task of another repository | `my-api #3 Title`, the project cut to 12 columns |
| Worker | `#1 w2 Create the project` |
| Chat with no task | Its title, else `new chat`; `board chat` for the one of `o` |
| Terminal agent | `#1 Title`; its program is at the right, where a chat has its engine |

On the border: name, state, loadout, and engine at the right. What does not fit goes in this order: the model, the engine, the loadout down to `…`, the title, the project. Number and state stay whole at 28 columns.

The rows of the list keep `t3 p5`: they are under the name of their task already, and it is what `Ctrl+Space b 3` needs.

## S4. The tail

A user message that starts with the block lazarobox adds shows `context of task #1` and what follows it (`Work on task #1, described above.`). The block goes before the cut at 4 KiB, or its end would show. A block is known by the exact text lazarobox writes: its first line with one of the two `from` values, the frame line of that value, and the closing line. Anything else is text as any other. Rejected: a mark of origin on the message, since a saved conversation has no place for it and the store would change. What can still pass for one is a copy of those exact lines, and even that leaves its line.

`Context of task #1 is in the input line…` is not an entry of the transcript: it is drawn under it until the input line is empty.

In the chat drawn with the list in sight the same block takes one line: `context of task #2 · 9 lines · Ctrl+Space z: all`. Zoomed, alone on a narrow screen or in its own tab it is whole. It is a way to draw the message: what is stored, what the engine receives and the composer do not change. COPY unfolds it, so what is copied is the text.

## S4b. A tile that waits

Its first rows are what it asks, at most 4 and half of the tile, then the tail. A command comes before the place it runs in, because the place alone can fill two rows; with its shell in a tab that is not shown, only the command. `y` and `n` still answer only an ask on one uncut row; when they do not, the last row says `answer in the chat`.

## S4c. A fixed order

- The list: by task number. **Done tasks stay in their place**: a block at the end would move a row each time one finishes, which is what the owner asked to avoid.
- The tiles: by task number; in one task, by launch; then the agents of other repositories, by repository and number; then chats with no task, by when they were opened. A worker goes after its chat. The number of the pane gives the launch order, so changing the place of a tab moves nothing.
- Only a new or a deleted task moves rows. A list read again keeps the same task selected, not the same row.
- The cost: a waiting agent may be out of view. The header counts it and marks its page, and S6 says it at the edge.
- It is a commit of its own, so that it can be its own pull request.

## S5. Keys

`Ctrl+Space k` goes to the list as `h` does, in every layout. `j` and `l` still say what is there.

## S6. Scroll by rows (PR B)

- **Useful tile: 34x8.** The grid shows `min(agents, 10)` at that size or larger. If not even one fits, the minimum of today (28x6) decides.
- Columns: as many as today for the tiles in view (`cells`), at most `width / 34`. Rows in view: `min(height / 8, ceil(10 / columns))`. 165x42 with a chat: 3 columns and 4 rows, 12 places, so 10 agents are seen whole; 120x40: 2 and 4; 80x24: 1 and 2.
- State: `top`, the first row in view. It replaces `Pager`. With every agent in view `top` is 0. All tiles have the same size.
- Moving the selection changes `top` by the least that shows the tile whole. The tile of the open agent counts as selected when a chat opens. A resize or an agent that goes clamps `top` and then does the same.
- `PageUp` and `PageDown` move by the rows in view, the wheel by one row. They move `top` only; the next arrow brings the selection back. At an end they say so.
- **Out of view:** one row under the header and one over the footer, only when there is something there: `↑ 3 more · 1 waiting` and `↓ 4 more · 1 failed`. With agents out of view both rows are taken from the grid before it is divided, and the one with nothing to count stays empty: with one row or two, the tiles would change size while the grid moves. The list says the same with its tasks.

## S7. The size of the chat (PR B)

`z` on the board and `Ctrl+Space z` in the chat go between the chat under the list and the chat in the whole body. `z` gives the keys to the chat, since the whole body is the chat's. `Board.zoom` stays true from one agent to another and when the board gets the keys. In the whole body, the row over the footer says who needs attention: `! #2 · ! #5 · ✗ #6`. The row is there with nobody to name too, so the chat keeps its size, and from 17 rows on, so a command question still fits. `Ctrl+Space z` is of the board's chat only: in the key tree each action has one key.

## S8. Going to a number (PR B)

- A digit on the board, with no question or field open, starts a number; the next ones add to it while some task starts with it. The footer shows it: `go to #12`.
- Each digit selects the task with exactly that number, its tile and its row, and scrolls to them. `1` `2` selects #1 and then #12.
- It expires **1 second** after the last digit, or with any other key, which does its own work: `1` `Enter` opens #1 at once. After that a digit starts again.
- With no task of that number and none that starts with it: `tasks: no task #7`. With a longer one possible, nothing is said until it expires or `Enter` is pressed, which opens nothing.

## S9. Room for the blinking

It belongs to the change on who waits and who has finished. What it needs is here: the weight and colour of a tile's border come from one function of the tile, the mark in the list is its own cell, and the rows of S6 that count agents out of view are lines of their own. None of them takes a clock now. Built with PR 2 of board-agents-beside: see its D13.

## S10. Answering in the card (PR C)

With the keys on the list and no chat open on that agent, the card of the selected task is the target, with no `Tab`.

**Which card.** The one `Enter` would open: the agent that has waited longest, else the last launched. It has the mark of a picked tile, and what it is does not change while it is selected: an agent that starts to wait is not picked until the selection moves, or a key could answer a question nobody had read. With none, the keys say so. It is chosen again only when the selection, the open chat or the number of agents of the task changes. `Enter` opens the card's agent while it asks; with no question there, the one that waits longest, as before.

| Key on the list | The card waits, whole, past its delay | It waits, but cannot be answered here | It does not wait |
|---|---|---|---|
| `y` | Approves | Nothing; says why and that `Enter` opens the chat | Nothing; says it does not wait |
| `n` | Denies | The same | Nothing; says it does not wait and that `+` creates a task |
| `i` | Opens the input line of the card | The same | The same |
| `+` | Creates a task | The same | The same |

**`n` and creating a task.** Today `n` on the list creates one. One key cannot mean both: the agent may start to wait between looking and pressing. So creating goes to `+`, in every case, and `n` on the board only denies. The owner agreed on 2026-12-20. The footer says `+ new`, and `n` with nothing to deny names `+`, for who has the old habit. Rejected: `n` denies if the card waits and creates if not, since the same key then does one or the other depending on a moment; and asking for a confirmation, one key more for each denial.

**After `n`.** Who has the old habit types the title too, and its letters are commands: `d` then `y` deletes, `i` opens a line and Enter sends it, a `y` approves. So after any `n`, whatever it did, keys that write do nothing until a pause of 0.8 s, with a notice. `Up`, `Down`, paging, `Esc`, `Ctrl+C` and `Ctrl+Space` end it: none is part of a title. `+`, `Left`, `Right` and the editing keys end it only before the first letter; after it they are of the title. A paste outside a field is a title that has begun, also with no `n` before. A digit, `Enter` and `Tab` still act while no letter came, so that denying one and going to the next is as quick as before: they only select or open. After a letter they are part of the title or its end. `p` waits: it is a letter, and it gives the keys to a chat. For the same reason any letter but `y` and `n` starts the delay of the card again: in `d`, `y` the first may open no question.

**Whole and past its delay.** The delay (0.8 s, the one of every other question) counts from when that question is on that card *and* the card is the selected one, so moving to a task and pressing `y` at once answers nothing. It starts again with anything that moves the card: the selection, a number, `p`, a resize, a scroll, an agent that comes or goes, a menu or a question of the board. Whole means every row of the question is on the card, uncut. Here it may take up to the 4 rows of S4b, not only one as now: at 40 columns almost no command fits on one. Rows that break a word, other than the folder at the end, or lose a space do not count as whole. A question that does not fit, that needs the whole view (a notice, a reason, a remote git action) or is of a worker is answered in the chat only.

**A command** runs in the shell of its chat, though it is in a tab that is not shown, by the same way as from the chat under the list; its notice says where, once it was written. From the card nobody sees that shell, so when it runs another program nothing is typed into it: the question comes back with the reason and is answered in the chat, before a worker's question that took its place. The chat beside the board follows the same rule, for the same reason, and for every other reason for which `y` would type or be refused: it is checked before the question closes, so the question stays, says why and offers no `y`, and the way on is the tab of the chat (`g`), `n`, another pane (`p`), or `y` once the shell is free. In its own tab the shell is in sight and the command is typed, as before. The card names the pane and the folder, as the chat does. The agents panel keeps those asks for the chat. A command whose shell is gone, or is not of the tab of its chat, is answered in the chat.

**The input line** is the last row inside the card, not the footer of the board. `Enter` sends, `Esc` leaves, and the text is not kept for another card. It belongs to the agent it was opened on: if that one ends, the line closes with a notice. The footer says who it goes to. A card too low for its state and the line shows the line, and one out of view leaves it in the footer. The keys typed after the line closes by itself do nothing until a pause of 0.8 s: they were text, and on the board they would be commands.

**The keys of the card** take the same last row when the question can be answered: `y run · n deny · i type · Enter chat`. The state and the usage row (S4) stay above it; the last keys go first when it is narrow. `finished`, `not started` and `failed` cards take text with `i` and have nothing to answer.

**A composer that holds a draft**, or a task text not sent yet: `i` opens no line and says `tasks: #2 has a draft in its chat; Enter opens it`. It says so before typing and not on `Enter`, as now, when the text is already written. The draft is never sent, joined or cleared.

`Enter` keeps opening the whole chat under the list. While the selected agent is the one of the chat in sight, `y`, `n` and `i` go on being refused: the question is there.
