# Delta for Task Board

## Base of this delta

This delta targets `openspec/specs/task-board/spec.md` with the two-step close and the group colours in it. "Opening the board" changes only in its last sentences. "Agent tiles" also corrects a drift: the code already gives a tile to chats with no task (src/app/tasks.rs, `board_tiles`).

## ADDED Requirements

### Requirement: The chat beside the board
`o` in navigation mode, from the column or the tiles, MUST give the keys to the board chat: a lazarobox chat for the whole board, linked to no task. There MUST be at most one per repository. When there is none, `o` MUST open it through the normal chat open path, in a tab of its own, with the repository of the board as its folder, no loadout, no shell and an empty conversation, so that the next key typed is text. A chat opened by hand or for a task MUST NOT be used as the board chat, and one whose folder was changed with `/cd` MUST stop being it. Until the board knows its repository, `o` MUST be refused with a notice. While the folder of a new board chat is being checked, a key or a paste MUST show a notice and not be dropped in silence.

The board MUST stay open while the board chat has the keys. `Ctrl+Space h`, `Ctrl+Space B` and `/tasks` MUST give the keys back to the board without reading the tasks again and with its selection kept. `Esc`, `Ctrl+C`, `Tab`, `y`, `n` and a paste in the chat MUST act in the chat only and MUST NOT close the board or start its close. The screen MUST show which side has the keys in words, not only by colour: the mode in the status line and a footer that starts with the key to the other side (`o chat`, or `Ctrl+Space h board` after the number of waiting agents). With no chat beside the board, the footer names `o chat` after the key of the tiles. The rows of the board MUST look selected only while it has the keys. Only a focused composer shows the cursor.

#### Scenario: Open and type [auto]
- GIVEN the board open over a shell in a repository with no board chat
- WHEN `o` and then `hello` are typed
- THEN the board is still open, one new chat has that repository as folder, its composer holds `hello` and no WritePty is emitted

#### Scenario: Reuse [auto]
- GIVEN a board chat with a conversation, and the board closed and opened again
- WHEN `o` is pressed
- THEN the same chat has the keys and no pane is opened

#### Scenario: Back to the board [auto]
- GIVEN the board chat with the keys and task #2 selected on the board
- WHEN `Ctrl+Space` then `h` are pressed
- THEN the mode is TASKS, #2 is still selected and no read of the tasks is asked for

#### Scenario: Esc in the chat does not touch the board [auto]
- GIVEN the board chat with the keys
- WHEN `Esc` is pressed three times
- THEN the board is open and its next `Esc` only shows the close hint

#### Scenario: Still reading [auto]
- GIVEN a board whose tasks have not arrived
- WHEN `o` is pressed
- THEN a notice says the tasks are still being read and no pane opens

### Requirement: Layout of the board and its chat
When the tab body is at least 102 columns wide, the board MUST be at the left and the board chat at the right, with at least 52 and 49 columns. Below that only the side with the keys MUST be drawn. Zoom (`Ctrl+Space w z`) in the board chat MUST draw only the chat until it is pressed again or the board gets the keys. Whenever the chat is drawn alone, the last row of the body MUST stay the board's footer, with the number of waiting agents and the key back to the board. A resize MUST change between the two layouts without moving the keys, and MUST NOT panic at any size down to 1x1.

Opening, showing, zooming or closing the board chat MUST NOT change the size of any other pane, apart from the row a tab bar takes when it appears or goes.

#### Scenario: Width limit [auto, snapshot]
- GIVEN the board chat open
- WHEN the body is 102 and then 101 columns wide
- THEN both sides are drawn the first time and only the one with the keys the second

#### Scenario: Agents keep their size [auto]
- GIVEN two tabs, with a terminal agent running in one of them
- WHEN the board chat is opened, left, zoomed and the board is closed
- THEN no ResizePty is emitted

#### Scenario: The way back in a narrow terminal [auto, snapshot]
- GIVEN 80 columns, a waiting agent and the board chat with the keys
- WHEN rendered
- THEN the last body row reads `1 waiting · Ctrl+Space h board` first

### Requirement: Closing the board or its chat
Closing the board MUST leave the board chat running in its tab, MUST return the focus to the pane the board was opened over when it still exists, and a notice MUST name the chat's tab. Closing the chat's pane MUST leave the board open with the keys and the full width, with a notice. A jump to an agent closes the board as before, MUST leave the chat running and MUST name its tab too. Going to another tab from the board chat, or changing its folder, MUST close the board, with a notice that names the key to open it again. Commands that would change panes hidden by the board (splits, resize, a new chat pane, closing the tab) MUST be refused with a notice while the board chat has the keys, and so MUST a focus move to a side that has nothing.

#### Scenario: The chat survives the board [auto]
- GIVEN an answer running in the board chat and the board opened over pane 1
- WHEN the board is closed with `Esc` twice
- THEN pane 1 has the focus, the answer goes on and the notice names the chat's tab

#### Scenario: The chat closes [auto]
- GIVEN the board chat with the keys
- WHEN `Ctrl+Space w q` and `y` are pressed
- THEN the chat is gone and the board is open in TASKS

#### Scenario: A split is refused [auto]
- GIVEN the board chat with the keys
- WHEN `Ctrl+Space w v` is pressed
- THEN no pane opens, the board stays and a notice says to close it first

#### Scenario: Another tab [auto]
- GIVEN the board chat with the keys
- WHEN `Ctrl+Space b 1` is pressed
- THEN tab 1 is active, the board is closed and a notice says `Ctrl+Space B` opens it again

### Requirement: Nothing takes the keys from the board chat
While the board chat has the keys, a launch, a worktree, a read or a save that ends MUST NOT move the focus or the active tab: the agent opens in its own tab, and a notice says in which. A question of the board MUST wait until the board has the keys, and the footer MUST say so meanwhile (`a question waits · Ctrl+Space h board`).

#### Scenario: A late launch [auto]
- GIVEN a launch of `claude` waiting for its worktree and the user typing in the board chat
- WHEN the worktree is ready and `x` is typed
- THEN `claude` is open in its own tab, the composer ends in `x` and no WritePty is emitted

#### Scenario: A cleanup offer waits [auto]
- GIVEN the board chat with the keys
- WHEN a merge check moves a task with a worktree to `done`
- THEN the cleanup question shows only after the board gets the keys

### Requirement: A question in the board chat
A pending approval of the board chat MUST NOT be answered by `y` or `n` on the board while the chat is drawn. While the board has the keys, its footer MUST start by saying that the chat asks and that `o` goes there. While the chat is not drawn, its tile MUST show it as waiting, under the same rules as any chat tile.

#### Scenario: y on the board [auto]
- GIVEN both sides drawn, a pending question in the board chat and the board with the keys
- WHEN `y` is pressed
- THEN the question is still pending and a notice shows

### Requirement: The board chat says what it cannot do
Until the chat has tools for the board, the board chat MUST show, while it is idle, a line that it cannot read or change the tasks yet and the key that goes to the board. The line MUST NOT be sent to an engine or saved, and MUST give way to a missing engine or a pending question. No text of the board or the chat may say that this chat manages tasks.

#### Scenario: The line stays after an answer [auto]
- GIVEN the board chat, after an answer ended
- WHEN rendered
- THEN the line shows, and the saved conversation does not hold it

#### Scenario: Other chats [auto]
- GIVEN a chat opened with `Ctrl+Space c`
- WHEN rendered
- THEN the line does not show

## MODIFIED Requirements

### Requirement: Opening the board (S1)
The board MUST open covering the tab like `/cost`, from two entries: the chat composer command `/tasks` and a prefix key (see modal-input). Opening MUST NOT start a chat request, change the focus or touch any chat state. The task list MUST be read from the store when the board opens, and the first task, if any, MUST be selected. Opening MUST start the merge check (see task-worktrees) and MUST NOT block drawing. Closing the board takes two steps. With the task column focused, the first `Esc` or `Ctrl+C` in navigation mode MUST close nothing: it MUST show the notice `Esc again closes the board`, and the next `Esc` or `Ctrl+C` MUST close the board and return to TERMINAL with the previous focus unchanged. Any other key, a paste, or an answer that replaces the notice MUST cancel the pending close, so that the close is pending only while the notice is on the screen. With the tiles focused, `Esc` and `Ctrl+C` MUST return the focus to the task column and MUST NOT close the board. A held key MUST NOT close the board or make the close pending: one hold of `Esc` does at most one step, also when the hold began in a dialog. Reopening the board in the same repository (from any folder or linked worktree that resolves to the same repository root) MUST select the task that was selected when it closed and, if the tiles had the focus and the tile's pane is still there, the same picked tile; otherwise the board MUST open as usual, with no error. Only the position of the last board that was closed after reading its tasks is kept; a board that could not read them MUST leave it as it was. A tile focus or tile the user chose while the tasks loaded MUST NOT be overridden. This position MUST be kept in memory only, MUST NOT be saved, and MUST NOT include dialogs, typed text or the pending close. A load that answers after the user has moved the selection MUST NOT override it. It applies to every way the board closes, `Enter`'s jump included. While the board has the keys, none reaches a PTY or a composer, except the text typed in input mode, which goes only to the selected tile's agent. While the board chat has the keys, they go to that chat only (see The chat beside the board).

#### Scenario: Open from the composer [auto]
- GIVEN an idle chat with the composer holding `/tasks`
- WHEN send is requested
- THEN the board opens, the composer is empty, no user message is added and no ChatSend is emitted

#### Scenario: Open from the prefix [auto]
- GIVEN TERMINAL on a shell pane
- WHEN `Ctrl+Space` then the board key are pressed
- THEN the board opens and no WritePty is emitted

#### Scenario: Close restores focus [auto]
- GIVEN the board open over pane 2 of tab 1
- WHEN `Esc` is pressed twice in navigation mode, each a new press
- THEN the mode is TERMINAL and pane 2 of tab 1 is still focused

#### Scenario: One Esc only arms the close [auto]
- GIVEN the board open with the task column focused
- WHEN `Esc` is pressed once
- THEN the board stays open and the notice reads `Esc again closes the board`
- AND another key, or a second `Esc` that is part of a hold, does not close it

#### Scenario: Esc on the tiles goes back [auto]
- GIVEN the board open with the tiles focused
- WHEN `Esc` or `Ctrl+C` is pressed
- THEN the task column has the focus and the board is still open

#### Scenario: Reopen returns to where it was [auto]
- GIVEN the board closed with the third task selected
- WHEN it is opened again in the same repository and its tasks load
- THEN the third task is selected; in another repository the first one is

#### Scenario: Board from a linked worktree [auto]
- GIVEN a task created in the main checkout and a lazarobox opened in that task's worktree
- WHEN the board is opened there
- THEN the same task shows (see project-memory-store)

#### Scenario: Empty board [auto, TestBackend + insta]
- GIVEN a repo with no tasks
- WHEN the board is opened
- THEN one line says there are no tasks and names the key that creates one, the grid area says no agents, and `Esc` twice closes it

#### Scenario: Not a git repo [auto]
- GIVEN a folder that is not in a git repo
- WHEN the board is opened
- THEN a notice says `git init first: tasks need a local repo` (a local repo is enough, no GitHub) and the board does not open

### Requirement: Agent tiles (S1, S3)
The grid MUST hold one tile per chat agent of any tab, linked to a task or not, and one per terminal agent launched for a task, live or ended since the board opened, and nothing else. A chat linked to no task of this board MUST have a tile with no task. The board chat MUST NOT have a tile while it is drawn beside the board, and MUST have one while it is not; its workers keep theirs. A tile MUST show: the agent title and its task (id and title), when it has one, a state chip, the live tail of its output and an input line. The chip MUST be one of `running`, `waiting`, `done`, `failed`, `cancelled`. Chat agents map from layer 1 (`working` is `running`, `waiting` is `waiting`, `idle` after a finished turn is `done`, `failed`, `cancelled` as is); a terminal agent that is alive is `running` and one that exited is `done` (exit code 0) or `failed` (any other code), whether its pane is still open or not. The tail MUST be the last lines of the text the agent's own pane already shows, sanitized (control characters and escape sequences removed), capped in lines and in width, wrapped or cut with `…`. For a chat agent that text is the already masked transcript text; for a terminal agent it is the screen text, which lazarobox cannot mask (see agent-launch). The grid shows tails of every chat in every tab, the same content the chat view shows: nothing masked in the chat is unmasked in a tile. A worker tile has no transcript tail and shows its status line (state and elapsed or ended time, as the agents panel does). Tiles MUST share the whole grid area evenly, with the columns and rows chosen for the number of tiles on the page and never below the minimum tile size. The tail MUST NOT be stored, MUST NOT be logged and MUST NOT appear in any notice or alert. Tail refresh MUST NOT start a request, steal focus or touch chat state. Tiles MUST be ordered `waiting` first, then `running`, then the rest, stable inside a group (task id, then launch time).

#### Scenario: One tile per agent [auto, TestBackend + insta]
- GIVEN two agents linked to tasks and a chat pane linked to none
- WHEN the board is rendered
- THEN three tiles show, each with title, chip and tail, and the unlinked chat has no task

#### Scenario: Chip for each state [auto]
- GIVEN agents in running, waiting, done, failed and cancelled states
- WHEN the tiles are built
- THEN each chip shows its own label

#### Scenario: Terminal agent exit [auto]
- GIVEN a terminal agent that exited with code 0 and another with code 2
- WHEN the tiles are built
- THEN the chips read `done` and `failed`

#### Scenario: Tail is sanitized [auto]
- GIVEN agent output holding an escape sequence that moves the cursor and a bell character
- WHEN the tail is built
- THEN no control character reaches the rendered cells

#### Scenario: Tail is not leaked [auto]
- GIVEN a tail holding `secret-token`
- WHEN any notice, alert or stored task is produced
- THEN none contains `secret-token`

#### Scenario: Waiting tiles first [auto]
- GIVEN an idle task agent, a running one and a waiting one
- WHEN the tiles are ordered
- THEN the order is waiting, running, then idle

#### Scenario: The board chat is not shown twice [auto]
- GIVEN the board chat drawn beside the board
- WHEN the tiles are built, and again after the terminal shrinks to 80 columns with the board holding the keys
- THEN it has no tile the first time and one tile with no task the second

### Requirement: Footer totals (S1, S3)
The footer MUST show the totals: tasks, agents and live agents (for example `3 tasks · 5 agents · 2 live`), the page indicator when there is more than one page, and the keys of the current mode. The last key shown MUST be `Esc Esc close` with the task column focused and `Esc back` with the tiles focused. At narrow widths the keys MUST be cut before the totals, except that with the task column focused the live count and then the agent count, which the header has too, MUST go before `n new`: at 80 columns `a agent`, `Tab tiles`, `o chat`, `n new` and `Esc Esc close` all show. Totals MUST be recomputed on every redraw.

#### Scenario: Totals [auto]
- GIVEN three tasks, five agents of which two are live
- WHEN the footer is built
- THEN it reads three tasks, five agents and two live

#### Scenario: Totals follow a closed pane [auto]
- GIVEN the board open with a live agent
- WHEN its pane closes and the screen is redrawn
- THEN the live count drops and the tile shows the agent as ended or is gone, with a valid selection

#### Scenario: Footer at 80 columns [auto, TestBackend + insta]
- GIVEN totals and the keys of navigation mode
- WHEN rendered at 80 columns
- THEN the line is at most 80 columns, the task and waiting counts are intact and `o chat`, `n new` and `Esc Esc close` show
