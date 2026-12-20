# Delta for Task Board

## Base of this delta

This delta targets `openspec/specs/task-board/spec.md`, with slice 0 of `chat-board-tools` in it. The panel is the place beside the board; the chat beside is the one it holds.

## ADDED Requirements

### Requirement: The agent beside the board
`Enter` in navigation mode, on a task or on a tile, MUST draw the lazarobox chat of that agent in the panel beside the board and give it the keys, for an agent of any repository. It is the chat itself: the keys, approvals, views and refusals of a chat pane apply unchanged. With a chat beside, `Enter` on another agent, `o` and the next-waiting key MUST replace it, and the chat that leaves the panel MUST keep running in its tab.

For a task, `Enter` MUST choose the chat beside if it works for that task, else the one that has waited longest, else the last one launched, and with more than one it MUST say how many there are. A task whose only open agent is a terminal agent, and the tile of one, MUST open its own tab and close the board, with a notice that says why. A task with no agent MUST open the launch question (see agent-launch), except a `done` one, which shows a notice. A worker's tile MUST open the chat it works for. A chat that ended its turn, failed or was cancelled, one on its conversation list and one whose folder is being checked MUST open as they are.

`g` MUST go to the agent's own tab and close the board. `Enter` on a tile MUST leave the focus of the board on the task column. `y` and `i` with the column focused MUST answer and type nothing, and their notice MUST name `Enter`.

While a chat is beside, its tab MUST keep its tree and its zoom, and no other pane of it may change size. A command approved in the panel MUST run in the chat's shell even though that shell is not on screen; when it is typed and not run, or waits for input there, a notice MUST say how to reach it.

#### Scenario: Open, answer, go back [auto]
- GIVEN tasks #1 and #4 with a chat each in tabs 2 and 3, #1 waiting for a command and #1 selected
- WHEN `Enter`, `y` (after the delay), `Ctrl+Space` `h`, `Down` and `Enter` are pressed
- THEN the command of #1 is answered once, the board never closed, and the chat of #4 is beside with the keys

#### Scenario: A terminal agent [auto]
- GIVEN a task whose only agent is `claude`, running
- WHEN `Enter` is pressed
- THEN its tab is active, the board is closed, the notice says it opens in its own tab and no ResizePty is emitted

#### Scenario: Several agents [auto]
- GIVEN a task with two idle chats and a third that waits
- WHEN `Enter` is pressed, then `Ctrl+Space` `h` and `Enter`
- THEN the one that waits opens both times and the notice says there are 3 agents

#### Scenario: A zoomed terminal in the same tab [auto]
- GIVEN a chat and a terminal agent in one tab, with the terminal zoomed
- WHEN the chat is opened beside the board, zoomed there, left, and the board is closed
- THEN no ResizePty is emitted

#### Scenario: The hidden shell [auto]
- GIVEN a chat beside that asks to run a command in its shell
- WHEN `y` is pressed in the panel
- THEN the command runs in that shell only and its result shows in the panel

#### Scenario: y in the column [auto]
- GIVEN the column focused and a waiting agent on the selected task
- WHEN `y` is pressed
- THEN nothing is answered and the notice says that `Enter` opens the agent

### Requirement: The header of the panel
The first row of the panel MUST name the chat: the number and title of its task, its project and its state with its time, on a heavy line that fills the width (`━━ #1 Blog models · my-site · ! waiting 12s ━━━`) in every layout, so that where the list ends and the chat starts shows without colour; the line MUST be in the colour of the mode, and bold, while the panel has the keys, and in another colour that neither the list nor the muted text has while the board has them; `board chat` and the project for the board chat; the chat's title, or its place, for a chat with no task. When it does not fit, the title MUST be cut first with `…` and the project MUST go next; then the state loses its time, and only then the line goes; the number and the state MUST NOT be cut from 17 columns. The title of a chat whose first message is a task block MUST be the title in that block, in the header and on the tile.

#### Scenario: At 49 columns [auto, snapshot]
- GIVEN the chat of #123, with an 80-character title, waiting
- WHEN the panel is 49 columns wide
- THEN the header shows `#123`, a title cut with `…` and `! waiting` with its time

#### Scenario: A task block is not a title [auto, unit]
- GIVEN a chat whose first message starts with `<task-context` and has `title: Blog models`
- WHEN its tile is drawn
- THEN its title is `Blog models`

### Requirement: Input reaches only the agent that is drawn with the keys
With the board open, a key or a paste MUST reach a chat only when that chat is the one beside, is drawn and has the keys. Only a key of the user may give the keys to the panel, and only a key may change the chat beside while the panel has them: the end of a launch, a worktree, a read, a save, a folder check or a turn MUST NOT. If the chat beside is gone, the board MUST take the keys before the next key is handled, with a notice. The key that gave the keys to a chat MUST NOT be typed in it, nor the rest of its hold. A question in the chat that gets the keys MUST wait its delay again before it takes an answer, of whatever kind it is: an approval, a folder change, the offer of a memory server, the alert of a failed worker, the provider notice, a held close, a gate or a delegation. Until then every key of it but `Ctrl+C` MUST do nothing and say so, also the one that changes the pane of a command, and so MUST a key on the list of conversations, the notes or the folder picker that the chat shows. If the chat beside goes while the prefix, a group, copy or resize mode waits for a key, the board MUST take the keys too; a menu, a list or a confirmation keeps them until it closes. No key of the board may act on the chat beside unless it is the one the selection names. An answer of the tasks file to a launch MUST keep the selected task.

#### Scenario: Late events while typing [auto]
- GIVEN the chat of #1 beside with the keys
- WHEN a launch, a worktree, a save, a folder check and the end of another agent arrive one by one, and `x` is typed after each
- THEN every `x` is in the composer of #1, and no WritePty is emitted

#### Scenario: The chat beside closes [auto]
- GIVEN a chat beside with the keys whose pane goes because its folder is refused
- WHEN the next key arrives
- THEN the board handles it and no pane gets it

#### Scenario: A held key [auto]
- GIVEN `Enter` on the board, or `Ctrl+Space` and a held `p` in the panel
- WHEN the Presses of the hold go on
- THEN the composer of the chat that arrived is empty and its question is pending

#### Scenario: An answer typed for the last agent [auto]
- GIVEN two agents that have waited for a minute
- WHEN `Ctrl+Space` `p` and, 100 ms later, `y` are pressed
- THEN the second question is still pending and a notice says it just opened

#### Scenario: The selection is not moved by a launch [auto]
- GIVEN #1 launched and #4 selected since
- WHEN the save that marks #1 `doing` is answered
- THEN #4 is selected

### Requirement: Who needs the user
The board MUST tell apart four states of a chat that is not running. `waiting` (`!`): it asks for an approval. `finished` (`●`): its last turn ended and the user has not opened it since. `not started` (`○`): it is linked to a task, its text waits in the composer and no message was sent. `idle`: anything else. An answer that ends in a question in plain text MUST count as finished: the text is not read to guess. The counts of failed agents in the header and the footer MUST be of those not seen, the ones `p` goes to. A turn that the user cancelled, or that goes on with a queued message or a worker, MUST NOT count as ended. A chat MUST be seen only when it has the keys, beside the board or in its tab; a turn that ends there is seen at once. A launch that lands, a resize or a board opened again MUST NOT mark a chat seen. This is kept in memory only.

The tile, the task row and the counts MUST say the state in words or with its mark. A task MUST show, after its number and whatever the width, the mark of its agent that needs the user most: waiting, failed (`✗`), finished, not started. The order of the list and of the tiles MUST NOT depend on it.

When the turn of a chat that does not have the keys ends and the board is open, a notice MUST name the agent (`tasks: #2's agent finished; your turn`, or `failed`); those that end before another notice takes its place MUST share one line, and it MUST NOT hide what the notice already says. It MUST NOT add a desktop alert to the ones of chat-notify, and MUST NOT move the keys, the selection or the chat beside.

`p` in navigation mode, and `Ctrl+Space` `p` while the chat beside has the keys, MUST open beside, with the keys, the next chat that needs the user: those that wait for an answer, the longest first and then by pane, then those whose turn ended and were not seen, the longest first. One the user has looked at since it began to wait MUST go after all the others, the one looked at longest ago first, so that the key goes round when one is left unanswered. It MUST take the chats of every tab, of any repository and of none, and the board chat; a question of a worker counts for its chat. It MUST NOT stop at one not started. When nobody needs the user, or nobody else does, a notice MUST say so and nothing moves.

#### Scenario: Four states [auto, snapshot]
- GIVEN an agent whose text was never sent, one that ended its turn, one that was opened after it and one that asks
- WHEN the board is rendered at 194x35, 120x40 and 80x24
- THEN they read `not started`, `finished`, `idle` and `waiting`, and the header counts all but the idle one

#### Scenario: A turn ends [auto]
- GIVEN the keys in the chat of #1 beside the board
- WHEN the turn of #2 ends
- THEN the notice is `tasks: #2's agent finished; your turn` and the keys, the selection and the chat beside are the same

#### Scenario: From one to the next [auto]
- GIVEN the agents of #1 and #4 waiting, #4 for longer, #2 finished, and the column focused
- WHEN `p` and then `Ctrl+Space` `p` twice are pressed
- THEN #4, #1 and #2 are beside in turn with the keys, and the board is open

#### Scenario: Nobody else [auto]
- GIVEN the only agent that waits beside with the keys
- WHEN `Ctrl+Space` `p` is pressed
- THEN the notice is `tasks: no other agent waits or has finished` and nothing else changes

#### Scenario: A late answer [auto]
- GIVEN a chat with a question beside the board with the keys
- WHEN `Ctrl+Space` `p` and, 100 ms later, `y` are pressed
- THEN the question of the chat that arrives is still pending

### Requirement: What blinks
While the list or the tiles are drawn, the border of the tile, the mark of the task row and the mark that starts a row of agents out of view MUST blink, one cycle a second that starts with its lit half, for an agent that waits, until it is answered, and for three seconds for one that failed or finished and was not seen. No text may change or blink, and the state MUST read the same with the blinking off. When nothing blinks and no agent runs the board MUST NOT be redrawn, and while something blinks it MUST be redrawn at most twice a second for it. `[notices] blink = false` MUST turn it off (see configuration).

#### Scenario: Only the border and the mark [auto]
- GIVEN an agent that waits and nobody running
- WHEN a second goes by
- THEN only the border of its tile, the mark of its row and the times change

#### Scenario: A moment [auto]
- GIVEN an agent that finished
- WHEN three seconds go by
- THEN its tile and row look as a still `finished` and the animation stops

### Requirement: Agents of other projects
An agent whose repository is not the board's MUST be named with its project, the folder name of its repository, and its task number when it has one (`my-api #3`), on its tile, in the header of the panel and in the notices that name it. The column MUST list, after the tasks, the agents that belong to no task of the board, one row each with name, state and time, and `Up`/`Down` MUST reach them. `Enter`, `g` and `l` MUST act on such a row, and the keys that act on a task MUST say that its task is in another repository, or that it has none.

#### Scenario: Reach and answer [auto]
- GIVEN the board of `my-site` and a waiting chat of #3 of `my-api`
- WHEN its row is selected with `Down`, and `Enter` and `y` (after the delay) are pressed
- THEN its question is answered and the header reads `my-api #3`

#### Scenario: A task key on it [auto]
- GIVEN that row selected
- WHEN `d`, `r`, `m`, `b`, `s`, `a`, `x` and `c` are pressed
- THEN each shows a notice, and no task of either repository changes

## MODIFIED Requirements

### Requirement: Opening the board (S1)
The board MUST open covering the tab like `/cost`, from two entries: the chat composer command `/tasks` and a prefix key (see modal-input). Opening MUST NOT start a chat request, change the focus or touch any chat state. The task list MUST be read from the store when the board opens, and the first task, if any, MUST be selected. Opening MUST start the merge check (see task-worktrees) and MUST NOT block drawing. Closing the board takes two steps. With the task column focused, the first `Esc` or `Ctrl+C` in navigation mode MUST close nothing: it MUST show the notice `Esc again closes the board`, and the next `Esc` or `Ctrl+C` MUST close the board and return to TERMINAL with the previous focus unchanged. Any other key, a paste, or an answer that replaces the notice MUST cancel the pending close, so that the close is pending only while the notice is on the screen. With the tiles focused, `Esc` and `Ctrl+C` MUST return the focus to the task column and MUST NOT close the board. A held key MUST NOT close the board or make the close pending: one hold of `Esc` does at most one step, also when the hold began in a dialog. Reopening the board in the same repository (from any folder or linked worktree that resolves to the same repository root) MUST select the task that was selected when it closed; otherwise the board MUST open as usual, with no error. It MUST open with the task column focused, with no chat beside. Only the position of the last board that was closed after reading its tasks is kept; a board that could not read them MUST leave it as it was. A tile focus or tile the user chose while the tasks loaded MUST NOT be overridden. This position MUST be kept in memory only, MUST NOT be saved, and MUST NOT include dialogs, typed text or the pending close. A load that answers after the user has moved the selection MUST NOT override it. It applies to every way the board closes, a jump included. While the board has the keys, none reaches a PTY or a composer, except the text typed in input mode, which goes only to the selected tile's agent. While a chat beside the board has the keys, they go to that chat only (see Input reaches only the agent that is drawn with the keys).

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
- AND the column has the focus, also when the tiles had it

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

### Requirement: The chat beside the board
`o` in navigation mode, from the column or the tiles, MUST give the keys to the board chat: a lazarobox chat for the whole board, linked to no task. There MUST be at most one per repository. When there is none, `o` MUST open it through the normal chat open path, in a tab of its own, with the repository of the board as its folder, no loadout, no shell and an empty conversation, so that the next key typed is text. A chat opened by hand or for a task MUST NOT be used as the board chat, and one whose folder was changed with `/cd` MUST stop being it, and stays beside while it is there. Until the board knows its repository, `o` MUST be refused with a notice. While the folder of a new board chat is being checked, a key or a paste MUST show a notice and not be dropped in silence.

The board MUST stay open while the board chat has the keys. `Ctrl+Space h`, `Ctrl+Space B` and `/tasks` MUST give the keys back to the board without reading the tasks again and with its selection kept. `Esc`, `Ctrl+C`, `Tab`, `y`, `n` and a paste in the chat MUST act in the chat only and MUST NOT close the board or start its close. The screen MUST show which side has the keys in words, not only by colour: the mode in the status line and, while the panel has them, a footer that names the key back to the board and the agent the keys go to (`Ctrl+Space h board · keys go to #2`). The footer of the column MUST name `o chat`, with a chat beside or not. While the chat beside is drawn and asks, and the board has the keys, the footer MUST begin with whose question it is (`#1 asks: open it`, or `the chat asks: o` for the board chat) in the place of the number of tasks, and its waiting count MUST be of the others. An agent of another repository MUST be named by its project, never by a number, in the footer, the header and the notices. The rows of the board MUST look selected only while it has the keys. Only a focused composer shows the cursor.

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
When the tab body is at least 102 columns wide, the board MUST be at the left and the panel at the right, with at least 52 and 49 columns. The panel is a header row and the chat beside under it. Below that only the side with the keys MUST be drawn. Zoom (`Ctrl+Space w z`) in the panel MUST draw only the panel, without changing the zoom of the chat's tab, until it is pressed again or the board gets the keys. Whenever the panel is drawn alone, the last row of the body MUST stay the board's footer, with the number of other agents that wait, the key to the next one and the key back to the board. A resize MUST change between the two layouts without moving the keys, and MUST NOT panic at any size down to 1x1.

Opening, changing, zooming or closing the chat beside MUST NOT change the size of any other pane, apart from the row a tab bar takes when it appears or goes.

#### Scenario: Width limit [auto, snapshot]
- GIVEN the board chat open
- WHEN the body is 102 and then 101 columns wide
- THEN both sides are drawn the first time and only the one with the keys the second

#### Scenario: Agents keep their size [auto]
- GIVEN two tabs, with a terminal agent running in one of them
- WHEN the board chat is opened, left, zoomed and the board is closed
- THEN no ResizePty is emitted

#### Scenario: The way back in a narrow terminal [auto, snapshot]
- GIVEN 80 columns, a waiting agent and another chat beside with the keys
- WHEN rendered
- THEN the last body row starts with `1 more waits · Ctrl+Space p next · Ctrl+Space h board`

### Requirement: Closing the board or its chat
Closing the board MUST leave the chat beside running in its tab, MUST return the focus to the pane the board was opened over when it still exists, and a notice MUST name the chat's tab. Closing the chat's pane MUST leave the board open with the keys and the full width, with a notice. A jump to an agent closes the board, MUST leave the chat beside running and MUST name its tab too. Going to a tab from the panel MUST close the board, with a notice that names the key to open it again, also when it is the tab of the chat beside. Changing the folder of the chat MUST NOT close the board. Commands that would change panes hidden by the board (splits, resize, a new chat pane, closing the tab) MUST be refused with a notice while the panel has the keys, and so MUST a focus move to a side that has nothing.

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

#### Scenario: The tab of the chat itself [auto]
- GIVEN the chat of #1 beside with the keys, in tab 3
- WHEN `Ctrl+Space b 3` is pressed
- THEN tab 3 is shown with the chat focused and the board is closed

### Requirement: Nothing takes the keys from the board chat
While the board chat or an agent beside has the keys, a launch, a worktree, a read or a save that ends MUST NOT move the focus, the active tab or the chat beside: the agent opens in its own tab, and a notice says in which. A question of the board MUST wait until the board has the keys, and the footer MUST say so meanwhile (`a question waits` and `Ctrl+Space h board`).

#### Scenario: A late launch [auto]
- GIVEN a launch of `claude` waiting for its worktree and the user typing in the chat beside
- WHEN the worktree is ready and `x` is typed
- THEN `claude` is open in its own tab, the composer ends in `x` and no WritePty is emitted

#### Scenario: A cleanup offer waits [auto]
- GIVEN the board chat with the keys
- WHEN a merge check moves a task with a worktree to `done`
- THEN the cleanup question shows only after the board gets the keys

### Requirement: A question in the board chat
A pending approval of the chat beside, the board chat or an agent, MUST NOT be answered by `y` or `n` on the board while the chat is drawn. It MUST count among the agents that wait, and the next-waiting key and `Enter` on its row go to it. While the chat is not drawn, its tile MUST show it as waiting, under the same rules as any chat tile.

#### Scenario: y on the board [auto]
- GIVEN both sides drawn, a pending question in the board chat and the board with the keys
- WHEN `y` is pressed
- THEN the question is still pending and a notice shows

### Requirement: Agent tiles (S1, S3)
The grid MUST hold one tile per chat agent of any tab, linked to a task or not, and one per terminal agent launched for a task, live or ended since the board opened, and nothing else. A chat linked to no task of this board MUST have a tile with no task. The chat drawn beside the board MUST NOT have a tile meanwhile; it MUST keep its row in the task column, marked, and its place in every count, and its workers keep their tiles. A tile MUST show: the agent title and its task (id and title), when it has one, a state chip, the live tail of its output and an input line. The chip MUST be one of `running`, `waiting`, `done`, `failed`, `cancelled`. Chat agents map from layer 1 (`working` is `running`, `waiting` is `waiting`, `idle` after a finished turn is `done`, `failed`, `cancelled` as is); a terminal agent that is alive is `running` and one that exited is `done` (exit code 0) or `failed` (any other code), whether its pane is still open or not. The tail MUST be the last lines of the text the agent's own pane already shows, sanitized (control characters and escape sequences removed), capped in lines and in width, wrapped or cut with `…`. For a chat agent that text is the already masked transcript text; for a terminal agent it is the screen text, which lazarobox cannot mask (see agent-launch). The grid shows tails of every chat in every tab, the same content the chat view shows: nothing masked in the chat is unmasked in a tile. A worker tile has no transcript tail and shows its status line (state and elapsed or ended time, as the agents panel does). Tiles MUST share the whole grid area evenly, with the columns and rows chosen for the number of tiles on the page and never below the minimum tile size. The tail MUST NOT be stored, MUST NOT be logged and MUST NOT appear in any notice or alert. Tail refresh MUST NOT start a request, steal focus or touch chat state. Tiles MUST be ordered `waiting` first, then `running`, then the rest, stable inside a group (task id, then launch time).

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
- THEN it has no tile the first time and one tile with no task the second, and it is counted both times

#### Scenario: The agent beside keeps its row [auto]
- GIVEN the only agent of #1 drawn beside the board
- WHEN the board is rendered
- THEN #1 shows its agent row with `▸`, not `no live agent`, and the header counts it

### Requirement: Managing agents from tiles and the column (S3)
On a selected agent (tile or column row) the board MUST offer: open it beside, jump to its pane, answer its pending approval, stop it, mark its task done and launch a new agent for its task. `Enter` in navigation mode MUST open the agent beside the board, or the launch question of a task with none (see The agent beside the board). `g` MUST jump (activate the tab, focus the pane, close the board, as in agent-overview). A held `Enter` or `g` MUST act once. Stop MUST ask for a confirmation, MUST cancel a running chat stream or end a terminal agent's process (the process is killed and its pane stays, marked as stopped, see agent-launch), and MUST be refused with a notice on an agent already ended. Mark done MUST move the task to `done` (a manual move) and, if it has a worktree, offer the cleanup (see task-worktrees). Opening or jumping to a target that no longer exists MUST NOT panic: it shows a notice and leaves the board open.

#### Scenario: Jump [auto]
- GIVEN a tile for a chat in pane 2 of tab 2 and the active tab is 1
- WHEN `g` is pressed on it
- THEN tab 2 is active, pane 2 is focused and the board is closed

#### Scenario: Jump to a vanished pane [auto]
- GIVEN a selected tile whose pane closed after the last redraw
- WHEN `Enter` or `g` is pressed
- THEN a notice says the agent is gone, the board stays open and nothing panics

#### Scenario: Held Enter opens once [auto]
- GIVEN `Enter` held as Presses every 50 ms
- WHEN the first Press opened the agent beside
- THEN the following Presses of the hold do nothing

#### Scenario: Stop a running chat [auto]
- GIVEN a running chat tile
- WHEN stop is pressed and confirmed
- THEN the stream is cancelled as the chat's own cancel does and the chip becomes `cancelled`

#### Scenario: Stop an ended agent [auto]
- GIVEN a `done` tile
- WHEN stop is pressed
- THEN a notice says the agent already ended and nothing changes

#### Scenario: Mark done from an agent [auto]
- GIVEN a tile of a task in `doing`
- WHEN mark done is pressed
- THEN the task is `done` and, if it has a worktree, the cleanup confirmation opens

#### Scenario: Enter on a task with no agent [auto]
- GIVEN a `todo` task with no agent, and then a `done` one
- WHEN `Enter` is pressed
- THEN the first opens the launch question with nothing started, and the second only shows a notice

### Requirement: The tile input line and answering (S5)
Each tile MUST have an input line. `i` MUST enter input mode on the selected tile; `Esc` MUST leave input mode and keep the board open. In input mode, typed text MUST go only to the selected tile's agent and nothing else: for a chat agent it MUST behave as typing in that chat's composer and Enter as its send, under the same rules and refusals as the composer (for example, sending while a stream runs follows the chat's wait-or-cancel line; the refusal shows as a notice); for a terminal agent it MUST be written to its PTY as typing in its pane. Free text MUST NOT be interpreted as an answer to an approval, and a chat's slash commands typed there MUST follow the composer's rules. The input line MUST NOT hold text across a close of the board for another agent, and unsent text MUST NOT be stored.

Answering approvals from a tile MUST follow layer 1's "approve only what was shown whole" rule. In navigation mode on a `waiting` chat tile, `y` approves and `n` denies that agent's pending approval through the same path as the chat's own approval keys, so the arming delay and the held-key rule apply; only an unmodified lowercase `y` approves. The tile MUST show the pending ask (tool and argument summary, sanitized and literal) and `y` MUST approve only when that ask is shown whole in the tile, uncut. An ask that does not fit whole, or that is flagged as needing full view, MUST stay pending when `y` or `n` is pressed, nothing is written, and a notice says it needs the full view and that `Enter` opens the chat. `y`/`n` on a tile that is not waiting, on a terminal agent tile (it has no approvals the board can answer) and in input mode (where they are text) MUST NOT answer, and outside input mode MUST show a notice.

#### Scenario: Enter input mode [auto]
- GIVEN a selected running tile
- WHEN `i` is pressed
- THEN the mode is input mode on that tile and the footer shows its keys

#### Scenario: Text to a chat agent [auto]
- GIVEN input mode on an idle chat tile
- WHEN `fix the test` is typed and Enter is pressed
- THEN the chat receives the message as if sent from its composer, and no WritePty is emitted

#### Scenario: Text to a terminal agent [auto]
- GIVEN input mode on a terminal agent tile
- WHEN `yes` is typed and Enter is pressed
- THEN the bytes are written to that pane's PTY only, as typing in the pane would

#### Scenario: Send refused while streaming [auto]
- GIVEN input mode on a chat tile whose stream is running
- WHEN text is typed and Enter is pressed
- THEN the composer's refusal applies, a notice shows and the text is kept in the line

#### Scenario: Free text is not an approval answer [auto]
- GIVEN a waiting chat tile in input mode
- WHEN `y` is typed and Enter pressed
- THEN the text goes through the chat's send rules and no approval is answered

#### Scenario: y approves an ordinary ask shown whole [auto]
- GIVEN a waiting tile whose ask `run_command cargo test` is shown whole and armed
- WHEN `y` is pressed in navigation mode
- THEN the chat's approval is answered as approved exactly as `y` in the chat would and no WritePty is emitted

#### Scenario: n denies [auto]
- GIVEN the same state
- WHEN `n` is pressed
- THEN the result is `denied` and the stream goes on as after a chat denial

#### Scenario: Ask too long for the tile [auto, TestBackend + insta]
- GIVEN a waiting tile whose ask is longer than the tile can show
- WHEN `y` is pressed
- THEN the ask stays pending, nothing is written and a notice says it needs the full view and `Enter` opens the chat

#### Scenario: Full-view flag refuses y and n [auto]
- GIVEN a waiting tile whose ask is flagged as needing full view
- WHEN `y`, then `n` are pressed
- THEN the ask stays pending both times and the notice shows

#### Scenario: Not armed yet [auto]
- GIVEN a model-opened ask less than 400 ms old
- WHEN `y` is pressed
- THEN the ask stays pending and a notice says the prompt is not ready yet

#### Scenario: Held y answers once [auto]
- GIVEN `y` held as Presses every 50 ms on an armed ordinary ask shown whole
- WHEN the first Press answered it
- THEN the next Presses of the hold answer nothing

#### Scenario: y on a tile that is not waiting [auto]
- GIVEN a selected `running` tile
- WHEN `y` is pressed in navigation mode
- THEN a notice says that agent is not waiting for you and no approval changes

#### Scenario: y on a terminal agent tile [auto]
- GIVEN a selected terminal agent tile
- WHEN `y` is pressed in navigation mode
- THEN a notice says terminal agents have no approvals here and to type into the input line, and no WritePty is emitted

#### Scenario: Unsent text is not stored [auto]
- GIVEN text typed in a tile input line and not sent
- WHEN the board is closed and the store is read
- THEN the text is in no file

### Requirement: The handoff key is named and a repeat asks first
The footer of the tiles MUST name `h hand off` after `g its tab`, cut like the other hints at narrow widths. `h` on a chat tile that was already given the same results (same tile, same text) MUST send nothing the first time and say `tasks: those results were already sent to this agent; h again sends them again`; the next `h` sends them again. Different results are not a repeat. The memory of what was sent lives only in the running app and is never stored.

#### Scenario: A second h warns [auto]
- GIVEN `h` handed results to a chat tile
- WHEN `h` is pressed again with the same results
- THEN nothing is sent and the notice says they were already sent; a third `h` sends them again

### Requirement: Footer totals (S1, S3)
The footer MUST show the totals: tasks, agents and live agents (for example `3 tasks · 5 agents · 2 live`), the page indicator when there is more than one page, and the keys of the current mode. The last key shown MUST be `Esc Esc close` with the task column focused and `Esc back` with the tiles focused. At narrow widths the keys MUST be cut before the totals, except that with the task column focused the live count and then the agent count, which the header has too, MUST go before `n new`: at 80 columns the waiting count, `Enter open`, `a agent`, `o chat`, `n new` and `Esc Esc close` all show. While an agent waits, the count MUST name the key that goes to it (`1 waiting: p`). Totals MUST be recomputed on every redraw.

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
- THEN the line is at most 80 columns, the task and waiting counts are intact and `Enter open`, `o chat`, `n new` and `Esc Esc close` show
