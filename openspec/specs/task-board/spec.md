# Task Board Specification

## Purpose

A per-repo board of tasks, drawn as a supervise screen: a left column of tasks with their agents and live states, and a grid of live agent tiles. The owner creates, renames, moves and deletes tasks there and manages agents from it (jump, answer, stop, mark done, launch). Worktrees, launch and cleanup live in `task-worktrees` and `agent-launch`. Slices: S1 model, store use, screen, `/tasks`, key, create/rename/move/delete, notices; S3 agent link in the column and tiles; S5 tile input and answers; S6 refresh key. Tags: [auto] = `cargo test` (pure model, `TestBackend`); [manual] = real machine.

Terms: "task" = one unit of work that owns at most one worktree and branch. "Board" = the supervise screen. "Task column" = the left list. "Tile" = one agent in the grid. "Page" = the tiles that fit at once. "Navigation mode" = keys act on the board. "Input mode" = keys go to the selected tile's input line. "Agent" here = a built-in chat pane (layer 1 agent), a terminal agent launched from the board, or one the user started by hand (see Agents started by hand). "Shown whole" = the approval text is fully visible, uncut, in the place where the user answers (layer 1 rule).

## Requirements

### Requirement: Task model and states (S1)
A task MUST have: a stable `id` (not a `PaneId`, never reused inside a repo), `title` (1-80 characters after trim), optional `note` (at most 1,000 characters), `state`, optional `branch`, `worktree`, `base` and `pr`, `blocked_by` (a set of task ids, empty by default, see task-dependencies), an optional `result` (see task-results), an optional `loadout` (names and caps only, see agent-loadouts; never a secret or file content), and `created` and `updated` instants. The state MUST be one of `todo`, `doing`, `review`, `done`; "blocked" is derived and is never a state. A new task MUST start in `todo` with no blockers and no result. `doing` MUST be set when the first agent launches successfully (see agent-launch), `review` when an open PR for the branch is found and `done` when its PR merges (see task-worktrees) or by a manual move. Every manual move between any two states MUST be allowed, including for a blocked task. A manual move MUST NOT delete, create or change a worktree by itself. The model and its transitions are pure and need no IO. Empty titles and titles over 80 characters MUST be refused with a notice; the task is not created.

#### Scenario: New task starts in todo [auto]
- GIVEN an empty board
- WHEN a task titled `Fix login` is created
- THEN it has a new id, state `todo`, no branch, no worktree and equal `created` and `updated`

#### Scenario: Ids are stable and not reused [auto]
- GIVEN tasks with ids 1, 2 and 3 and task 3 deleted
- WHEN a new task is created
- THEN its id is not 3

#### Scenario: Any manual move is allowed [auto]
- GIVEN a task in `done`
- WHEN it is moved to `todo`, then `review`, then `doing`
- THEN each move succeeds and `updated` changes each time

#### Scenario: Title limits [auto]
- GIVEN a title of 81 characters and a title of only spaces
- WHEN each is submitted to create a task
- THEN each is refused with a notice and no task is added

#### Scenario: Manual move touches no worktree [auto]
- GIVEN a task with a worktree
- WHEN it is moved to `done` by hand
- THEN the worktree and the branch are untouched (the cleanup offer is a separate step, see task-worktrees)

#### Scenario: New task has no blockers or result [D1 · auto, unit]
- GIVEN an empty board
- WHEN a task is created
- THEN `blocked_by` is empty, there is no result and the task is not blocked

#### Scenario: A blocked task can still be moved [D2 · auto, app test]
- GIVEN a blocked `todo` task
- WHEN it is moved to `doing` by hand
- THEN the move succeeds, no confirmation shows and the task is no longer blocked

#### Scenario: Loadout survives a move and a rename [P1, unit]
- GIVEN a task with a loadout
- WHEN it is renamed and moved to `review`
- THEN the loadout is unchanged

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
- THEN one line says there are no tasks and names `+`, the key that creates one, the grid area says no agents, and `Esc` twice closes it

#### Scenario: Not a git repo [auto, TestBackend + insta]
- GIVEN a folder that is not in a git repo
- WHEN the board is opened
- THEN the board stays open and empty, its column reads `no git repo in <folder>` and `+ runs git init` on two rows, wrapped at words to the column, and the notice reads `no git repo here: + makes one with git init` (see Starting from zero)
- AND a board that had shown tasks and then finds no repo closes with `git init first: tasks need a local repo`, as does `Ctrl+Space B` with no folder to open on

### Requirement: Starting from zero
A folder with no git repo, and a repo with no commit, MUST be made ready from the board, and only after the user's `y`. When a board opens in a folder with no repo, the runtime MUST be asked once, with the same check the preparation runs, whether the folder can be readied; a refusal MUST be said up front in the column (its parts on rows of their own) and the notice, and `+` MUST then repeat it and ask nothing. Otherwise `+` MUST ask `git init <folder> with an empty first commit? y runs it, other keys cancel`; the other task keys MUST repeat the notice of the board. In a repo with no commit, a launch that needs a worktree MUST ask `the repo has no commits yet; make an empty first commit? y makes it, other keys cancel` (see task-worktrees). Only a fresh unmodified `y` MUST run git; a held key MUST keep the question and never answer it; a question that opened by itself MUST take no key for a moment, except `Esc` and `Ctrl+C`, which cancel it; any other key MUST cancel with `tasks: nothing was made`. While git runs the notice MUST read `tasks: preparing the repo…`, and a second ask MUST say git is still preparing and send nothing.

Git MUST run off the UI thread, as the other task commands do: no shell, the git variables of the environment removed, no terminal prompt, the user's own git config, and never a remote. `git init` MUST run only in a folder that is in no repo (by lazarobox's own look and by git's) and that the chat's jail takes as a project folder: never HOME, `/`, `/tmp`, a folder above HOME, outside HOME or holding secrets (`tasks: <folder> is too broad for a git repo; start lazarobox in a project folder`). A folder inside a repo at HOME MUST be refused (`tasks: this folder is inside the git repo of your home folder; tasks need a project repo`). The first commit MUST be `git commit --allow-empty --only -q -m "chore: start"`, with the time limit of git writes (the user's hooks and signing run), so that what the user staged stays staged and out of it, and MUST NOT be made when the repo already has a commit (`tasks: the repo already has a commit`).

Every outcome MUST be a notice, the answer of an older board's preparation included: `tasks: made a git repo in <folder> with an empty first commit`, `tasks: empty first commit made`, or what git said after `tasks: git could not make the first commit:` (after `tasks: made a git repo in <folder>;` when `git init` ran). A missing git identity MUST add how to set it (`git config --global user.name` and `user.email`), found with `git var GIT_AUTHOR_IDENT` so that it holds in any language. After a preparation in a folder with no repo the board MUST read its tasks again, keeping that notice; when it succeeded it MUST then open the new-task field, when the board is still in navigation. After a first commit for a launch, the worktree question of that launch MUST open, when the board is still in navigation, and take no key for a moment as it opened by itself; in another question the notice MUST read `tasks: #<id>: the first commit is made; launch it again`. Every answer of the read after a preparation MUST end its wait, so that a later read opens no field.

#### Scenario: `+` asks before anything runs [auto, TestBackend + insta]
- GIVEN a board open in `my-project`, a folder with no repo
- WHEN `+` is pressed
- THEN the question `git init my-project with an empty first commit? y runs it, other keys cancel` shows and nothing is sent
- AND `y` sends one preparation for the board's folder and the notice reads `tasks: preparing the repo…`

#### Scenario: Cancelled or held [auto]
- GIVEN that question
- WHEN a held `+` arrives, then another key
- THEN the held key keeps the question, the other cancels with `tasks: nothing was made`, and nothing runs

#### Scenario: Ready, then a new task [auto]
- GIVEN a preparation that made the repo
- WHEN its answer arrives
- THEN the notice says so, the tasks are read again and, once read, `new task:` is open

#### Scenario: Git fails [auto]
- GIVEN a preparation in a folder with no repo
- WHEN git answers that it could not make the first commit
- THEN the notice is git's line, the tasks are read again and no field opens

#### Scenario: First commit for a launch [auto]
- GIVEN a launch whose check found a repo with no commit
- WHEN `y` is pressed after the moment the question takes no key, and the commit is made
- THEN the notice reads `tasks: empty first commit made` and the worktree question of that launch opens

#### Scenario: Refused folders [auto]
- GIVEN HOME, `/`, `/tmp`, a folder outside HOME, a folder inside a repo, a folder inside a repo at HOME
- WHEN a preparation runs there
- THEN no repo is made: the broad folders are too broad, the folder inside a repo gets only the first commit of that repo, and the repo at HOME is refused

#### Scenario: A too-broad folder says so up front [auto, TestBackend + insta]
- GIVEN a board open in HOME, a folder with no repo
- WHEN the check of the folder answers that it is too broad
- THEN the column and the notice read `~ is too broad for a git repo; start lazarobox in a project folder`, and `+` repeats the notice and asks nothing

#### Scenario: No git identity [auto]
- GIVEN a git with no user name or email
- WHEN a preparation runs in a project folder
- THEN the notice says the repo was made, quotes git and says how to set the identity

### Requirement: The chat beside the board
`o` in navigation mode, from the column or the tiles, MUST give the keys to the board chat: a lazarobox chat for the whole board, linked to no task. There MUST be at most one per repository. When there is none, `o` MUST open it through the normal chat open path, in a tab of its own, with the repository of the board as its folder, no loadout, no shell and an empty conversation, so that the next key typed is text. A chat opened by hand or for a task MUST NOT be used as the board chat, and one whose folder was changed with `/cd` MUST stop being it, and stays beside while it is there. Until the board knows its repository, `o` MUST be refused with a notice. While the folder of a new board chat is being checked, a key or a paste MUST show a notice and not be dropped in silence.

The board MUST stay open while the board chat has the keys. `Ctrl+Space h`, `Ctrl+Space k`, `Ctrl+Space B` and `/tasks` MUST give the keys back to the board without reading the tasks again and with its selection kept. `Esc`, `Ctrl+C`, `Tab`, `y`, `n` and a paste in the chat MUST act in the chat only and MUST NOT close the board or start its close. The screen MUST show which side has the keys in words, not only by colour: the mode in the status line and, while the panel has them, a footer that names the key back to the board and the agent the keys go to (`Ctrl+Space h board · keys go to #2 Page templates`). The footer of the column MUST name `o chat`, with a chat beside or not. While the chat beside is drawn and asks, and the board has the keys, the footer MUST begin with whose question it is (`#1 asks: open it`, or `the chat asks: o` for the board chat) in the place of the number of tasks, and its waiting count MUST be of the others. An agent of another repository MUST be named by its project and its number (`my-api #3`), never by the number alone, in the tile, the footer, the header and the notices. The rows of the board MUST look selected only while it has the keys. Only a focused composer shows the cursor.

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

### Requirement: The agent beside the board
`Enter` in navigation mode, on a task or on a tile, MUST draw the lazarobox chat of that agent in the panel beside the board and give it the keys, for an agent of any repository. It is the chat itself: the keys, approvals, views and refusals of a chat pane apply unchanged. With a chat beside, `Enter` on another agent and `o` MUST replace it, and the chat that leaves the panel MUST keep running in its tab.

For a task, `Enter` MUST choose the chat beside if it works for that task, else the one that has waited longest, else the last one launched, and with more than one it MUST say how many there are. A task whose only open agent is a terminal agent, and the tile of one, MUST open its own tab and close the board, with a notice that says why. A task with no agent MUST open the picker that `a` opens (see agent-launch), except a `done` one, which shows a notice that names `a`. The `Enter` that opened the picker MUST NOT choose in it, held or pressed twice. A worker's tile MUST open the chat it works for. A chat that ended its turn, failed or was cancelled, one on its conversation list and one whose folder is being checked MUST open as they are.

`g` MUST go to the agent's own tab and close the board. `Enter` on a tile MUST leave the focus of the board on the task column. `y`, `n` and `i` with the column focused act on the card of the selected task (see Input to an agent and approvals), and MUST do nothing but say that the chat is open when it is that one.

While a chat is beside, its tab MUST keep its tree and its zoom, and no other pane of it may change size. A command approved in the panel MUST run in the chat's shell even though that shell is not on screen; when it waits for input there, a notice MUST say how to reach it. With the board open nothing MUST be typed in that shell without its Enter. When `y` cannot run the command, for any reason for which it would type it (see pane-execution, Run routing), because the user opened it, or because the checks of the write would refuse it (the alternate screen, or a newline or a tab with bracketed paste off; see pane-commands), `y` MUST write nothing, answer nothing and leave the question pending, and a notice MUST say the reason, the pane and the tab, the way there (`g` from the list when the chat is of the selected task) and that `n` cancels. The prompt MUST then read `cannot run in pane N` with the reason, and its keys `n cancel · p next pane`, without `p` when the tab has no other shell pane. A reason stored with the question that is the state of the pane (a program or a command running, a half-typed line, an unreadable directory) MUST NOT show, nor keep the card from answering, once the pane is no longer so. The way MUST come first in the notice and the reason last, because a narrow status line cuts the end. A program the user left running in that shell is such a reason too: while a command waits for a shell and the board is open, the app MUST read on its tick whether the shell owns its terminal. When the reason is over the prompt MUST offer `y run it` again, `y` MUST wait 0.8 s again (`n`, Esc and `p` MUST NOT, so a shell that is busy and free by turns never keeps a question from being cancelled) and the notice of that `y` MUST go, if it is still the one shown. In its own tab, with the board closed, the chat behaves as pane-execution says.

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

#### Scenario: A hidden shell that cannot run it [auto]
- GIVEN a chat beside that asks to run a command, and its shell with a command running, a half-typed line, an unknown directory or a program on the alternate screen, or a command with a tab and bracketed paste off
- WHEN `y` is pressed twice
- THEN nothing is written, the model is told nothing, the question is still pending and the notice says the reason, the pane, the tab and the way there
- AND after `g` the same `y` behaves as in any chat in its own tab

#### Scenario: A program in the hidden shell [auto]
- GIVEN a chat beside that asks to run a command, and `cat` running in its shell
- THEN the prompt reads `cannot run in pane N`, `the pane is running a program` and `n cancel`, before and after `y`
- AND when `cat` ends it reads `run in pane N` and `y run it · n cancel · p next pane`, the notice of `y` goes and `y`, and only `y`, does nothing until the delay passes

#### Scenario: The keys of the prompt in the small chat [auto]
- GIVEN a command that waits in the chat beside, at 194x35, 120x30 and 80x24, with each reason and with none
- THEN the label, the whole command and the keys are on screen, after `… ` during the delay

#### Scenario: y in the column with the chat open [auto]
- GIVEN the column focused and the chat of the selected task open beside, with a question
- WHEN `y` is pressed
- THEN nothing is answered and the notice says that the chat is open and `Enter` goes to it

### Requirement: The header of the panel
The first row of the panel MUST name the chat: the number and title of its task, its project and its state with its time, on a heavy line that fills the width (`━━ #1 Blog models · my-site · ! waiting 12s ━━━`) in every layout, so that where the list ends and the chat starts shows without colour; the line MUST be in the colour of the mode, and bold, while the panel has the keys, and in another colour that neither the list nor the muted text has while the board has them; `board chat` and the project for the board chat; the chat's title, or `new chat`, for a chat with no task. When it does not fit, the title MUST be cut first with `…` and the project MUST go next; then the state loses its time, and only then the line goes; the number and the state MUST NOT be cut from 17 columns. The title of a chat whose first message is a task block MUST be the title in that block, in the header and on the tile.

An agent MUST have one name everywhere: the number and the title of its task (`#1 Blog models`), with the project before them, cut to 12 columns, for a task of another repository, and `w2` after the number for a worker; the chat's title, `new chat` or `board chat` for a chat with no task. The tile, the header and the footer MUST show that name, and the notices and the prompt of the input line only its part without the title, because they hold no titles. The tile MUST NOT show the place of the agent (`t2 p4`), which is in its row of the task column.

#### Scenario: One name [auto]
- GIVEN the agent of #2 beside with the keys
- THEN its tile, the header and the footer read `#2 Page templates`, and no tile reads `t3 p4`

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
- GIVEN `Enter` held on the board
- WHEN the Presses of the hold go on
- THEN the composer of the chat that arrived is empty and its question is pending

#### Scenario: An answer typed for the last agent [auto]
- GIVEN two agents that have waited for a minute
- WHEN `Enter` on the second one and, 100 ms later, `y` are pressed
- THEN the second question is still pending and a notice says it just opened

#### Scenario: The selection is not moved by a launch [auto]
- GIVEN #1 launched and #4 selected since
- WHEN the save that marks #1 `doing` is answered
- THEN #4 is selected

### Requirement: Layout of the board and its chat
When the tab body is at least 102 columns wide and 22 rows high, the left column MUST hold the task column and, under it, the panel: a header row that a line fills, and the chat beside. The column MUST take 3/8 of the width, with at least 49 columns for the chat and one empty column after it, and the tiles MUST take the rest at the full height, between the header and the footer of the board, which keep the whole width. The task column MUST take the rows its tasks and agents need, at most half of the column and never fewer than 5, leaving at least 14 to the panel, and MUST scroll to keep the selection in view when it has more, with a row at each end that counts the tasks out of view and their agents that need the user, the ones folded in a `+N` line too, which says it itself when it is in view (`+7 · 1 waiting`); the help line of the selected task MUST NOT change that height. With fewer than 22 rows the panel MUST be at the right of the board, with at least 49 columns for it and 52 for the board.

Below 102 columns only the side with the keys MUST be drawn. `z` on the board MUST give the keys to the chat that is open and draw only the panel, and say so when none is open; `Ctrl+Space z` (and `Ctrl+Space w z`) in the panel MUST go between that and the panel with the list, without changing the zoom of the chat's tab. The size MUST stay from one agent to another, and while the board has the keys the list and the tiles MUST be drawn. Where there is room for one side only the key MUST say that it changes nothing. Whenever the panel is drawn alone, the last row of the body MUST stay the board's footer, with the number of other agents that wait (or else that finished), the key to the next one and the key back to the board, and with at least 17 rows the row over it MUST name the other agents that wait, then those that failed, finished and were not started (`! #2 · ✗ #6 · ● #3 · ○ #4`, `+3` for those with no room), or say that no other agent needs the user, so that the chat does not change its size. Changing the size of the chat MUST NOT restart the delay of its question; giving the keys to another chat MUST. A resize MUST change between the layouts without moving the keys, and MUST NOT panic at any size down to 1x1.

Opening, changing, zooming or closing the chat beside MUST NOT change the size of any other pane, apart from the row a tab bar takes when it appears or goes.

#### Scenario: Width limit [auto, snapshot]
- GIVEN the board chat open
- WHEN the body is 102 and then 101 columns wide
- THEN both sides are drawn the first time and only the one with the keys the second

#### Scenario: Chat under the list [auto, snapshot]
- GIVEN six tasks with an agent each, one of them beside, in a terminal of 194x35
- WHEN rendered
- THEN the list shows its 12 rows, the chat is under it, and the six tiles are at its right at the full height, each with the number of its task

#### Scenario: The size stays [auto]
- GIVEN the chat of #1 beside, in a terminal of 194x35
- WHEN `Ctrl+Space z`, `Ctrl+Space h`, and `Enter` on #2
- THEN the chat of #2 takes the whole body, and a row names who else waits

#### Scenario: The size does not restart a question [auto]
- GIVEN a chat with a question whose delay is running
- WHEN its size changes several times
- THEN the question takes an answer when the first delay ends

#### Scenario: A low terminal [auto]
- GIVEN a body of 102 columns
- WHEN it has 22 and then 21 rows
- THEN the chat is under the list the first time and at the right of the board the second

#### Scenario: Agents keep their size [auto]
- GIVEN two tabs, with a terminal agent running in one of them
- WHEN the board chat is opened, left, zoomed and the board is closed
- THEN no ResizePty is emitted

#### Scenario: The way back in a narrow terminal [auto, snapshot]
- GIVEN 80 columns, a waiting agent and another chat beside with the keys
- WHEN rendered
- THEN the last body row starts with `1 waiting · Ctrl+Space p next · Ctrl+Space h board`

### Requirement: The context of the task in the chat beside
While the chat of a task is drawn under or beside the list, the block lazarobox added before its text MUST take one line that says what it is, how long it is and the way to all of it (`context of task #2 · 9 lines · Ctrl+Space z: all`), followed by the rest of the message. Zoomed, alone on the screen or in its own tab the chat MUST show the block whole. Only a block exactly as lazarobox writes it (its first two lines and its closing line) may be folded; any other message MUST show as typed. COPY in the chat MUST show the block whole and copy its text. While the block waits in the input line the chat and the tile MUST say that it is there and not sent, and MUST stop saying it once it is sent or cleared. Only the view changes: the stored message, what the engine receives and a text not sent yet in the composer MUST stay whole.

#### Scenario: Folded and whole [auto]
- GIVEN the chat of #1 beside, with its task text sent
- WHEN it is drawn under the list, zoomed, left, and opened in its own tab
- THEN the block is one line, then whole, then one line, then whole, and the message kept is the same text

#### Scenario: Not sent yet [auto]
- GIVEN the task text waiting in the composer
- THEN the composer shows it whole, and the chat and the tile say that it is not sent
- WHEN it is sent
- THEN neither says it any more

#### Scenario: Text that looks like the block [auto, unit]
- GIVEN a message of the user that starts with `<task-context id="1">` without the first two lines lazarobox writes
- THEN the chat and the tail show it as typed

#### Scenario: COPY of a folded message [auto]
- GIVEN the block folded under the list
- WHEN COPY starts in the chat
- THEN the block is whole until COPY ends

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
A pending approval of the chat beside, the board chat or an agent, MUST NOT be answered by `y` or `n` on the board while the chat is drawn. It MUST count among the agents that wait, and `Enter` on its task, or `o` for the board chat, goes to it. Its tile MUST show it as waiting meanwhile, and `y` and `n` on that tile, and `y`, `n` and `i` on its card from the list, MUST do nothing and say that the chat is open. While the chat is not drawn, its tile answers under the same rules as any chat tile.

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

### Requirement: Task column (S1, S3)
The left column MUST list the tasks, each with its id, title and state, and under each task the agents linked to it (S3), each with its kind, its live state and its elapsed time in that state, plus a `new agent` action row for the task. Tasks MUST be ordered by number, ascending, the `done` ones too, so that no row moves when a task or an agent changes; only a new or a deleted task moves rows, and a list read again MUST keep the same task selected. The agents of a task MUST be in the order they were launched, the ended ones too. A task with a worktree MUST show a worktree mark; a task whose worktree is not yet created MUST NOT show it. A task with no live agent MUST say so (`no live agent`). A blocked task MUST show a waiting line, `waiting on #5, #7`, listing only the blockers that are not `done`, by id ascending; a blocker that no longer exists MUST read `#5 (deleted)` and a blocker whose PR was found closed unmerged `#5 (closed)`; a task on or behind a cycle MUST show `blocked · cycle` instead. A task that is not blocked MUST show no waiting line. Column text MUST be sanitized text. When the column does not fit, the title MUST be cut first with `…`, then the waiting list (cut with `…`, keeping `waiting on`), then the agent rows; the id, the state and the `new agent` action MUST stay. `Up` and `Down` MUST move the selection over tasks, agent rows and the `new agent` rows, stop at both ends (no wrap), and `j`/`k` MAY act the same. Selecting an agent row MUST select its tile in the grid, and selecting a tile MUST select its row. A task number is only unique within one repository: an agent MUST be linked to its task by the repository of the tasks file and the number, the repository being the same from any folder or linked worktree of it. The board MUST NOT list, jump to, stop, share a worktree with, or count for a cleanup an agent of another repository, a save in one repository MUST NOT drop the links of another, and the answer of a save made for one repository MUST NOT change the board of another.

#### Scenario: Same number in two repositories [auto]
- GIVEN an agent running for #1 of one repository and the board open on another that also has a #1
- WHEN #1 of the second is launched
- THEN no question about sharing a worktree shows, the agent opens in its own tab, and the first agent is listed under no task

#### Scenario: A mark of another repository [auto]
- GIVEN the board open on one repository and an agent of another that speaks for the first time
- WHEN the save that marks its task `doing` is answered
- THEN the open board keeps its own tasks

#### Scenario: Order by number [auto]
- GIVEN tasks in `todo`, `done`, `doing` and `review`
- WHEN the column is built
- THEN the order is the one of their numbers

#### Scenario: A task changes [auto]
- GIVEN #3 selected in a list of six
- WHEN #3 becomes `done` and #6 is updated
- THEN every row is where it was and #3 is still selected

#### Scenario: Stable order [auto]
- GIVEN two `doing` tasks
- WHEN the column is built twice with different clocks
- THEN the order is the same both times

#### Scenario: Agents under their task [auto, TestBackend + insta]
- GIVEN a task with two linked agents, one running and one waiting
- WHEN the column is rendered
- THEN both agents show under the task with kind, live state and elapsed time, followed by the `new agent` row

#### Scenario: No live agent after restart [auto]
- GIVEN a task whose store holds an agent kind and launch time and a fresh process with no layer 1 agents
- WHEN the column is built
- THEN the task shows `no live agent` and no agent row

#### Scenario: Selection clamps [auto]
- GIVEN three selectable rows with the first selected
- WHEN `Up`, then `Down` four times are pressed
- THEN the selection is on the first row, then on the last row and stays there

#### Scenario: Column and tile stay in step [auto]
- GIVEN a column agent row selected
- WHEN the board is rendered
- THEN the tile of that agent is the highlighted one, and it is in view

#### Scenario: Waiting line [D2 · auto, insta]
- GIVEN task 9 in `todo` waiting on 5 (`doing`) and 7 (`review`)
- WHEN the column is rendered
- THEN task 9 shows `waiting on #5, #7`

#### Scenario: Done blockers are not listed [D2 · auto, unit]
- GIVEN task 9 waiting on 5 (`done`) and 7 (`todo`)
- WHEN the waiting line is built
- THEN it reads `waiting on #7`

#### Scenario: Deleted and closed suffixes [D2 · auto, insta]
- GIVEN task 9 waiting on a deleted task 5 and on 7 whose PR closed unmerged
- WHEN the column is rendered
- THEN it reads `waiting on #5 (deleted), #7 (closed)`

#### Scenario: Cycle wording [D2 · auto, insta]
- GIVEN tasks 1 and 2 waiting on each other
- WHEN the column is rendered
- THEN both show `blocked · cycle` and no `waiting on`

#### Scenario: Unblocked task has no line [D2 · auto, unit]
- GIVEN a `todo` task whose blockers are all `done`, and a `doing` task with an unfinished blocker
- WHEN the column is built
- THEN neither shows a waiting line

#### Scenario: Waiting line at 80 columns [D2 · auto, insta]
- GIVEN a task waiting on twelve blockers in an 80x24 terminal
- WHEN rendered
- THEN no line is wider than 80 columns, the waiting line is cut with `…` and the id, state and `new agent` row are intact

### Requirement: Agent tiles (S1, S3)
The grid MUST hold one tile per chat agent of any tab, linked to a task or not, and one per terminal agent launched for a task, live or ended since the board opened, one per terminal agent started by hand (see Agents started by hand), and nothing else. A chat linked to no task of this board MUST have a tile with no task. The chat drawn beside the board MUST keep its tile, in the same place and marked with `▸`, its row in the task column, marked too, and its place in every count: opening or closing a chat MUST NOT move any other tile to another place in the order. A tile MUST show: the agent title and its task (id and title), when it has one, a state chip, the live tail of its output and an input line. The chip MUST be one of `running`, `waiting`, `finished`, `not started`, `idle`, `done`, `failed`, `cancelled`. Chat agents map from layer 1 (`working` is `running`, `waiting`, `failed` and `cancelled` as is, `idle` as Who needs the user says); a terminal agent that is alive is `running` and one that exited is `done` (exit code 0) or `failed` (any other code), whether its pane is still open or not. The tail MUST be the last lines of the text the agent's own pane already shows, sanitized (control characters and escape sequences removed), capped in lines and in width, wrapped or cut with `…`. For a chat agent that text is the already masked transcript text; for a terminal agent it is the screen text, which lazarobox cannot mask (see agent-launch). The grid shows tails of every chat in every tab, the same content the chat view shows: nothing masked in the chat is unmasked in a tile. A worker tile has no transcript tail and shows its status line (state and elapsed or ended time, as the agents panel does). The block lazarobox adds before the text of a task (`<task-context>`) MUST take one line of the tail, `context of task #2`, before what follows it. Only a block exactly as lazarobox writes it counts, by its first two lines and its closing line; anything else is text of the user and MUST show. Tiles MUST share the grid area evenly and have one size (apart from a column or row of rounding), the last one too when it leaves room after it, with the columns and rows chosen for the number of tiles in view and never below the minimum tile size. The tail MUST NOT be stored, MUST NOT be logged and MUST NOT appear in any notice or alert. Tail refresh MUST NOT start a request, steal focus or touch chat state. Tiles MUST have the order of the list: by task number and, in one task, by launch; then the agents of tasks of other repositories, by repository, number and launch; then the chats with no task, by when they were opened. A worker goes after its chat. Nothing an agent does (wait, run, end) and no tab that changes place MUST move a tile.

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

#### Scenario: Fixed order [auto]
- GIVEN an agent on each of #1, #2 and #3, one of another repository and a chat with no task
- WHEN the agent of #3 starts to wait
- THEN the order is still #1, #2, #3, the other repository and the chat

#### Scenario: The open chat keeps its tile [auto]
- GIVEN the board chat drawn beside the board
- WHEN the tiles are built, and again after the terminal shrinks to 80 columns with the board holding the keys
- THEN it has one tile with no task both times, and it is counted once

#### Scenario: A chat opens and closes [auto]
- GIVEN six agents and their tiles
- WHEN the chat of #3 is opened and closed
- THEN the order of the tiles is the same, and only the one of #3 has `▸` meanwhile

#### Scenario: The agent beside keeps its row [auto]
- GIVEN the only agent of #1 drawn beside the board
- WHEN the board is rendered
- THEN #1 shows its agent row with `▸`, not `no live agent`, and the header counts it

### Requirement: Scroll and small terminals (S1)
The grid MUST show up to 10 tiles at once, each of 34x8 or more, or as many of that size as fit; when not even one does, a tile of 28x6 MUST be enough; when that does not fit either, the grid MUST show one line saying the terminal is too small and the footer MUST stay. All tiles MUST have the same size wherever the grid is. With more tiles the grid MUST move by whole rows, and a row at each end MUST count those out of view with how many wait, failed, finished and were not started (`↓ 4 more · 1 waiting · 1 failed`), when the grid has 8 rows or more; an end with nothing out of view says nothing. `Tab` from the list MUST pick a tile of the selected task: the one picked before if it is of that task, else its card; only with no agent there, the one picked before or the first in view. The picked tile, the one of the chat that opens and the one of the selected task MUST be in view whole, with the least movement, also after a resize or when an agent goes. `PageDown`/`PageUp` (and `]`/`[`) MUST move the grid by the rows in view and the mouse wheel over the tiles by one, whoever has the keys, without changing the selection; the wheel MUST do nothing with `mouse = false`; nothing but a change of selection, of the open chat or of the size, or an agent that goes, takes it back. At both ends they MUST stop and say so. The tile a text goes to (`i`, or `h`) MUST be in view when its line opens and for as long as it is open, whatever is resized, starts or ends: the wheel then moves nothing and says why. With no room to draw a tile no line MUST open, and one already open MUST keep its text and send nothing until there is room. The board MUST be readable at 80 columns. Rendering MUST NOT panic at any size down to 1x1, with any number of tasks and tiles, including none.

#### Scenario: Agents out of view [auto, snapshot]
- GIVEN 14 agents, #11 waiting, in a terminal of 194x35 with a chat open
- WHEN the board is rendered
- THEN 9 tiles are in view and the row under them reads `↓ 5 more · 1 waiting`

#### Scenario: Page keys stop [auto]
- GIVEN the last row of tiles in view
- WHEN `PageDown` is pressed
- THEN nothing moves and a notice says there are no more agents below

#### Scenario: The selection goes on to the next row [auto]
- GIVEN the last tile in view selected
- WHEN `Down` moves the selection to the next one
- THEN the grid moves one row and the selected tile is in view

#### Scenario: Resize keeps the selection visible [auto]
- GIVEN tile 14 selected in a large terminal
- WHEN the terminal shrinks so only 2 tiles fit
- THEN tile 14 is in view

#### Scenario: 80 columns [auto, TestBackend + insta]
- GIVEN tasks and tiles with long titles in an 80x24 terminal
- WHEN rendered
- THEN no line is wider than 80 columns and the state chips, ids and the footer are intact

#### Scenario: Tiny terminal [auto]
- GIVEN a terminal from 1x1 to 10x2
- WHEN the board is rendered with and without tasks and tiles
- THEN nothing panics

#### Scenario: Too small for one tile [auto]
- GIVEN a grid area smaller than the minimum tile
- WHEN rendered with tiles
- THEN one `terminal too small` line shows in the grid area and the footer still shows

### Requirement: Going to a task by its number
A digit on the board, with no question or field open, MUST start a number and the next ones MUST add to it, with `go to #12` in the footer. Each digit MUST select the task with exactly that number, with its row and its tile in view, and pick that tile when the tiles have the focus. The number MUST be over 1 second after its last digit, or with any other key, which does its own work. With no task of that number and none that starts with it the board MUST say `tasks: no task #77`; with one that starts with it, only when the number is over, and `Enter` MUST then open nothing. A held digit MUST count once. With the tiles in focus, the number of a task with no agent MUST give the focus back to the list. The digits of a number MUST NOT reach an agent or a question that opens by itself meanwhile, and no cleanup is offered until the number is over.

#### Scenario: Two digits [auto]
- GIVEN tasks 1 to 14
- WHEN `1` and `2` are pressed
- THEN #1 is selected and then #12, whose tile is in view

#### Scenario: One digit and Enter [auto]
- GIVEN tasks 1 to 14
- WHEN `4` and `Enter` are pressed
- THEN the chat of #4 opens at once, with nothing typed in it

#### Scenario: No such task [auto]
- GIVEN no task 77
- WHEN `7` and `7` are pressed
- THEN a notice says so and #7 stays selected

### Requirement: The handoff key is named and a repeat asks first
The footer of the tiles MUST name `h hand off` after `g its tab`, cut like the other hints at narrow widths. `h` on a chat tile that was already given the same results (same tile, same text) MUST send nothing the first time and say `tasks: those results were already sent to this agent; h again sends them again`; the next `h` sends them again. Different results are not a repeat. The memory of what was sent lives only in the running app and is never stored.

#### Scenario: A second h warns [auto]
- GIVEN `h` handed results to a chat tile
- WHEN `h` is pressed again with the same results
- THEN nothing is sent and the notice says they were already sent; a third `h` sends them again

### Requirement: Footer totals (S1, S3)
The footer MUST show the totals: tasks, agents and live agents (for example `3 tasks · 5 agents · 2 live`), with the agent that takes the keys of the board in the place of the tasks when there is one and its chat is not the one drawn (`keys go to #1`, or `keys: #1` below 100 columns), then who `p` goes to first (`1 waiting: p`, or `1 failed · 1 finished: p` when nobody waits, without the key below 15 columns), and the keys of the current mode. The last key shown MUST be `Esc Esc close` with the task column focused and `Esc back` with the tiles focused. At narrow widths the keys MUST be cut before the totals, except that with the task column focused the live count and then the agent count, which the header has too, MUST go before `+ new`, and with the tiles focused before `Enter open`: at 80 columns the waiting count, `Enter open`, `a agent`, `o chat`, `+ new` and `Esc Esc close` all show. Totals MUST be recomputed on every redraw.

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
- THEN the line is at most 80 columns, the task and waiting counts are intact and `Enter open`, `o chat`, `+ new` and `Esc Esc close` show

### Requirement: Create, rename, move and delete (S1)
From the board, the keys MUST create a task (`+`, prompting for a title; `n` MUST NOT create one in any case), rename the selected task, move it to a state (a small chooser of the four states) and delete it, and, with `b`, open the dependency picker (see task-dependencies). Each MUST act on the selected task only. Delete MUST ask for a confirmation and MUST be refused with a notice while the task still has a worktree (see task-worktrees); it MUST NOT touch a task's agents' panes. When tasks wait on the task being deleted, the confirmation MUST say how many (`2 tasks wait on it and stay blocked`); they stay blocked and show `waiting on #N (deleted)` until the edge is removed with `b`. Deleting a task with live agents MUST say so in the confirmation and leave the panes running; they stop being linked. Text for a title or a rename is entered in a prompt line, not in a tile's input line. Every refusal (empty title, over-long title, nothing selected, rename or move on an agent row without a task) MUST show a notice.

#### Scenario: Create [auto]
- GIVEN the board in navigation mode
- WHEN `+` is pressed, `Fix login` typed and Enter pressed
- THEN a `todo` task titled `Fix login` shows in the column and is saved

#### Scenario: Rename [auto]
- GIVEN a selected task
- WHEN the rename key is pressed, a new title typed and Enter pressed
- THEN the title changes, `updated` changes and the id does not

#### Scenario: Move by chooser [auto]
- GIVEN a selected `todo` task
- WHEN the move key is pressed and `review` is chosen
- THEN the state is `review`

#### Scenario: Delete without worktree [auto]
- GIVEN a selected task with no worktree
- WHEN delete is pressed and confirmed
- THEN the task is gone from the column and the store

#### Scenario: Delete refused with a worktree [auto]
- GIVEN a selected task whose worktree exists
- WHEN delete is pressed
- THEN a notice says the task still has a worktree and to clean it up first, and the task stays

#### Scenario: Delete cancelled [auto]
- GIVEN the delete confirmation shown
- WHEN any key other than `y` is pressed
- THEN the task stays

#### Scenario: Delete a task with live agents [auto]
- GIVEN a task with a live chat agent and no worktree
- WHEN delete is confirmed
- THEN the confirmation read `#N? agent keeps running · y deletes · other keys cancel` (with `· K tasks stay blocked` after `y deletes` when tasks wait on it), the task is gone, the agent still runs and its pane is still open
- AND the agent is looked up when the question is drawn, so it follows an agent that ends or starts while the question is open
- AND the agent notice and `y deletes` fit 40 columns, and with `#NN` and `NN tasks stay blocked` they fit 80

#### Scenario: Delete confirmation ignores ended and other-repository agents [auto]
- GIVEN a task whose agent's program has ended, or whose number is also a task of another repository that has a live agent
- WHEN delete is pressed
- THEN the confirmation does not mention an agent

#### Scenario: Delete confirmation names the waiting tasks [D2 · auto, app test]
- GIVEN task 5 with tasks 6 and 7 waiting on it
- WHEN delete is pressed on 5
- THEN the confirmation says `2 tasks wait on it and stay blocked`

#### Scenario: Dependents survive the delete [D2 · auto, app test]
- GIVEN the same confirmation answered with `y`
- WHEN the column is built
- THEN 6 and 7 show `waiting on #5 (deleted)` and are still blocked

#### Scenario: Key `b` opens the picker [D2 · auto, app test]
- GIVEN a selected task
- WHEN `b` is pressed
- THEN the dependency picker opens for that task

### Requirement: Supervise screen look (S3c)

The board SHALL look like a supervisor, with the colours of the theme only. A header bar SHALL read `Supervise · N tasks · A agents · L live · W waiting · E failed · F finished · S not started` (the failed ones not seen; each in the colour of its state, bold, and left out at zero; the not started, then the finished, the failed and last the waiting count are dropped when narrow), and then whose the agents are and what they used (see Whose an agent is and what it used). The spinner SHALL keep turning while the board is open and an agent runs. A tile SHALL show on its top border a chip (glyph and state, in the colour of the state, bold when waiting, a spinner frame while running) after the name of the agent (see The header of the panel), then its loadout when it has one. What does not fit SHALL go in this order: the loadout (cut with `…`), the title, the project; the number and the state SHALL stay whole at the smallest tile; the border SHALL show the group of the agent, not its state, which the chip already shows (a waiting tile stays heavy; see What blinks for the lit half of a cycle). Ended agents count while their tiles stay on the board. Two agents are in one group when they work on the same task or on tasks joined by pending dependencies, directly or through other tasks; a done task joins nothing, and tasks that are missing or in another repository join nothing. The tiles of a group SHALL share one colour, and the `#id` of its tasks in the column SHALL have it. A tile in no group (a lone agent, a chat with no task, an agent of another repository) SHALL keep the dim border. The group colours SHALL be a small fixed set, clearly apart (CIE Lab distance of 45 or more) from the warning, primary, error, success and muted colours and from each other, with a contrast of 4.5 or more on the background, and a configured theme SHALL drop those that fail this. A group SHALL keep its colour while the board is redrawn, its agents change state or its tiles change order: the colour comes from the lowest task id of the group, moved on to the next free one only when another group shown has it, so it may change when a group appears, goes or splits; with more groups than colours they repeat, and the task number stays the reference. The tail SHALL use the chat's line styles (user `›` dim, tool rows `⎿`, system rows in the notice colour). The first rows of a waiting tile SHALL be what it asks, a command before the place it runs in (`git log · run in pane 6`) and alone when its shell is in a tab that is not shown, in bold in the warning colour, before the last thing the agent said: at most 4 rows and half of the tile, cut with `…`, never more of the ask than the agents panel shows. The last row of a tile SHALL be its status (`running 1m12s`, `idle · 3m ago`, `failed · 2m`) and, for a waiting tile whose ask cannot be answered from it, `waiting 1m05s · answer in the chat`. An ended tile with no tail SHALL show its status centred. The footer SHALL read `N tasks · A agents · L live · W waiting: p`, then the keys, then `supervise` at the right, and drop them from the right when narrow. Drawing SHALL read state only and never panic, down to a 1x1 area.

#### Scenario: Who needs the user out of view [auto]

- GIVEN four tiles at 80x24, with the waiting one and the failed one below those in view
- THEN the last row of the grid reads `↓ 2 more · 1 waiting · 1 failed` in the warning colour

#### Scenario: A group shares one colour [auto]

- GIVEN tasks 2 and 3 waiting on the pending task 1, with an agent on each of the three
- THEN the three tiles have one border colour, none of the state colours, and `#1`, `#2` and `#3` in the column have it

#### Scenario: A done blocker splits the group [auto]

- GIVEN the same, with task 1 done
- THEN the agents of 2 and 3 have the dim border and their ids keep the state colour

#### Scenario: Two agents on one task [auto]

- GIVEN two agents on task 2, which has no dependencies
- THEN their tiles and `#2` share a colour, and an agent alone on another task has the dim border

#### Scenario: A waiting tile [auto]

- GIVEN an agent that waits to run `git log --oneline`, after a long message
- THEN the first row of its tile is the command and the message comes after it

#### Scenario: Ended tile [auto, TestBackend + insta]

- GIVEN a failed tile with no tail
- THEN `failed · 23m` is centred in its body, in the error colour

#### Scenario: Narrow footer [auto]

- THEN `supervise` goes first, then the keys, then `waiting`, `live`, `agents`

### Requirement: Whose an agent is and what it used

A tile SHALL say whose its agent is, its model and the tokens it used: `⬡ Local · qwen3:14b · 12.4k tok`. With 6 rows or more inside its border this has a row of its own over the status; in a lower tile it goes after the status. It SHALL never cut the status, the number, the state or the question of a waiting tile. When it does not fit the model SHALL go first (cut with `…` down to 6 columns), then the name, then the tokens, then all of it. The glyph and the name SHALL have the colour of the provider; the glyph alone is only for a width where the name has no room.

The names are `Claude`, `Google`, `OpenAI`, `Local` and `Other`. The engine and the model SHALL be those of the last request, also when it has ended. An Ollama model that runs on a remote host SHALL be `Other`, never `Local`. A chat that has asked nothing yet has no owner: it reads `no data` and counts for nobody. A chat that changed engine counts whole for the last one. An Ollama cloud model copied to a name that does not say it reads `Local`.

The tokens are input plus output, as in `/cost`, of that chat since it was opened, with the turn in flight, its side runs and its workers. The tile of a worker shows its own. A figure nobody gave SHALL read `no data`, never 0, and nothing SHALL be estimated. A figure that lacks some of it (a turn that was cut or ended without its final report, a request that told nothing, only the input or only the output, which is then added alone) SHALL start with `~`, on the tile and in the total. The dollars SHALL start with `~` when claude told tokens without their dollars. A model given as the path of a file SHALL be named by the file, never by its path. A terminal agent reads `✻ Claude · terminal · no data`.

After the counts of who needs the user, the header SHALL show the agents of each provider, the total and its gaps: ` · ✻ Claude 2 · ⬡ Local 3 · these agents: 48.2k tok · 1 no data`. The total covers the chats on the board since each was opened, and adds the workers once, with their chat. Dollars SHALL be in the header only, last, only when an engine gave them, in the words of `/cost` (` · Claude $0.1200 list-price equivalent`). When narrow the pieces go from the right, then the names, then the glyphs; the counts of who needs the user SHALL never give way to them.

The board SHALL draw a figure when the engine tells it (see ai-usage) and SHALL NOT draw again when nothing changed. The figures SHALL NOT reach a model, a transcript or a log.

#### Scenario: A figure in the middle of a turn [auto]

- GIVEN the board open and a chat whose turn uses a tool
- WHEN its engine ends the first request, with 900 in and 60 out
- THEN its tile reads `960 tok` while the turn goes on, and the final figure of the turn replaces it

#### Scenario: No figure [auto]

- GIVEN a chat whose engine told nothing and a terminal agent
- THEN both tiles read `no data` and the header counts them apart from the total

#### Scenario: A cut turn [auto]

- GIVEN a claude chat with a turn of 500 tokens and $0.0050, and another cancelled after a request of 100 tokens
- THEN its tile reads `~600 tok` and the header `~$0.0050`

#### Scenario: Workers once [auto]

- GIVEN a chat with a worker that used 500 tokens
- THEN the tile of the worker reads them, the tile of the chat includes them and the total counts them once

#### Scenario: Cloud model of a local daemon [auto]

- GIVEN a chat on `ollama` with a `-cloud` model
- THEN its tile reads `⬦ Other`

#### Scenario: Every size [auto, TestBackend + insta]

- GIVEN agents of several engines at 194x35, 120x40 and 80x24
- THEN nothing is wider than its tile and no size panics

### Requirement: Which tools and MCP servers an agent called

A tile SHALL have a row over its usage with what its agent called: `⚙ ▸ read_file ×6 · run_command ×2 ✗1 · run_in_pane ?2 · MCP github ×3`. An MCP server is one entry, with the calls of all its tools, also the ones that local only refuses. `×N` SHALL count only the calls that ended well. A call that gave an error, was refused or denied, whose turn ended first, or whose command ended with another code than 0, by a signal or by its time limit SHALL count apart, as `✗N` in the error colour, and never in `×N`. A command given to a pane of the user SHALL count as `?N`, in neither of them: it may be only typed, and a pane tells no exit status. What the host says of the work is a value of its own, never read from the text of the result, and the model gets the same result as before. A call that waits for the user, a note that contradicts a saved one included, SHALL count nowhere until it is answered; nor SHALL one of a worker that its transcript tells before the chat asks for it.

What runs now SHALL come first, highlighted and after `▸`, then the entries with a `✗`, then the tools and then the servers, the most used first. When they do not fit SHALL stay, in this order: what runs, what has a `✗`, the servers it called, the tools by use, the servers it did not call; the rest is `+N`. A server it did not call SHALL be dim and with no count, and SHALL show only when the runtime said that it runs for the last turn of that chat and offers a tool: a server that did not start, or that the loadout or local only leaves out, SHALL NOT show. Names SHALL be drawn with no control characters, in 24 columns at most.

The calls are those lazarobox ran, as its host tells them, since the chat was opened: the span of the usage row, with the workers in their chat and each one on its own tile, once. A conversation resumed in that chat and a compaction SHALL keep them; a closed chat takes them away. A call that cannot be read (a tool that does not exist or that the turn does not have, malformed arguments) and the questions of the host (`review`, `limit`) do not count. A call that is read and refused by a check is `✗`. An agent nobody sees the calls of SHALL read `⚙ no data`: one in a terminal, and a chat whose engine is given no lazarobox tools and called none before. `⚙ no calls yet` is a chat that called none.

The row SHALL show only when the tile has a row for the usage and three free rows between its question (with its keys) and that usage. It SHALL change neither how the question is drawn nor whether it is whole, and a change in it SHALL NOT start the delay of the question again. The board SHALL draw when a figure changes and SHALL NOT when none did.

#### Scenario: A call from start to end [auto]

- GIVEN the board open and a chat that called `read_file` once
- WHEN it calls `grep`
- THEN its tile reads `⚙ ▸ grep · read_file ×1` with `grep` highlighted, and `⚙ grep ×1 · read_file ×1` once it ended

#### Scenario: A failed call [auto]

- GIVEN a chat with two `run_command` that ended with code 0 and one that ended with code 101
- THEN its tile reads `run_command ×2 ✗1`

#### Scenario: A failed call with little room [auto]

- GIVEN a chat that runs `grep`, called `read_file` six times and `github` three, and whose one `run_command` failed
- THEN at 36 columns its row reads `⚙ ▸ grep ×1 · run_command ✗1 · +2`

#### Scenario: A command in a pane [auto]

- GIVEN a chat whose two commands went to a pane, one typed and one that settled
- THEN its tile reads `run_in_pane ?2`

#### Scenario: A server nobody called [auto]

- GIVEN a chat whose last turn runs the servers `github` and `docs`, and that called `github` twice
- THEN its tile reads `MCP github ×2` and `MCP docs`, which is dim, and `docs` goes first when there is no room

#### Scenario: No data [auto]

- GIVEN a terminal agent and a chat on `opencode`
- THEN both tiles read `⚙ no data`

#### Scenario: The tools change under a question [auto]

- GIVEN the question of the selected card on screen
- WHEN the agent ends other calls during the next 0.8 s
- THEN `y` answers once 0.8 s passed since the question showed

#### Scenario: Workers [auto]

- GIVEN a chat with a worker that called `grep`
- THEN the tile of each one counts it once, and it goes on as running when the turn of the coordinator ends before it

### Requirement: The state says the call in use

While an agent is `running` and a call of it runs, the state on its tile SHALL say it: `running 44s · using read_file`, or `using MCP github search_issues` for a tool of a server. Of several calls, the newest. From 2 s on it SHALL add for how long, counted from the call or, if it waited for the user, from the answer, also when the question of a worker is answered while its chat works. The names SHALL be cleaned as in the tools row and cut to the room left; with less than 8 columns for them the state is alone, and it is never cut for them. The row of the agent in the list SHALL say the same in the room it has, with no line more.

It SHALL go when the call ends. A tile with no row for the usage, and one in any other state, a question included, SHALL NOT have it, so it never counts in what a question draws. The time SHALL bring no draw of its own: the board already draws while an agent works.

#### Scenario: A call to a server [auto]

- GIVEN an agent running for 44 s whose call to `search_issues` of `github` runs for 3 s
- THEN its state reads `running 44s · using MCP github search_issues 3s`
- AND it reads `running 44s` once the call ended

#### Scenario: A call the user answered late [auto]

- GIVEN a worker whose `read_file` waited 60 s for the user, on a chat that works
- WHEN 3 s passed since the user pressed `y`
- THEN the state of both tiles ends with `using read_file 3s`
- AND nothing said `using` before the answer

#### Scenario: A question [auto]

- GIVEN the question of the selected card on screen
- WHEN another call of that agent starts
- THEN the state reads `waiting` and its time, and the delay of the question goes on

### Requirement: Managing agents from tiles and the column (S3)
On a selected agent (tile or column row) the board MUST offer: open it beside, jump to its pane, answer its pending approval, stop it, mark its task done and launch a new agent for its task. `Enter` in navigation mode MUST open the agent beside the board (see The agent beside the board). `g` MUST jump (activate the tab, focus the pane, close the board, as in agent-overview). A held `Enter` or `g` MUST act once. Stop MUST ask for a confirmation, MUST cancel a running chat stream or end a terminal agent's process (the process is killed and its pane stays, marked as stopped, see agent-launch), and MUST be refused with a notice on an agent already ended. Mark done MUST move the task to `done` (a manual move) and, if it has a worktree, offer the cleanup (see task-worktrees). Opening or jumping to a target that no longer exists MUST NOT panic: it shows a notice and leaves the board open.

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
- THEN the first opens the picker with nothing started, and the second only shows a notice that names `a`

#### Scenario: The Enter that opens the picker [auto]
- GIVEN a task with no agent and `Enter` held, with the system's delay before it repeats, or pressed twice in 0.8 s
- WHEN the picker opens with the first press
- THEN nothing is chosen: only an `Enter` pressed anew after 0.8 s chooses

### Requirement: The tile input line and answering (S5)
The keys `y`, `n` and `i` MUST act on one agent: the picked tile with the tiles focused, and with the list focused the card of the selected task. That card is the agent `Enter` opens: the one whose chat is open, else the one that has waited longest, else the last launched. It MUST be marked as a picked tile is, and MUST NOT change while the task stays selected, unless the open chat or the agents of the task do; an agent that starts to wait MUST NOT take its place. With a question pending on the card `Enter` MUST open that agent.

Each tile MUST have an input line, the last row inside it; in a tile too low for it and the state it takes the row of the state, and with the tile out of view it is in the footer. The footer MUST say who the keys go to. `i` MUST enter input mode on that agent; `Esc` MUST leave input mode and keep the board open. In input mode, typed text MUST go only to the selected tile's agent and nothing else: for a chat agent it MUST behave as typing in that chat's composer and Enter as its send, under the same rules and refusals as the composer (for example, sending while a stream runs follows the chat's wait-or-cancel line; the refusal shows as a notice); for a terminal agent it MUST be written to its PTY as typing in its pane. Free text MUST NOT be interpreted as an answer to an approval, and a chat's slash commands typed there MUST follow the composer's rules. The input line MUST NOT hold text across a close of the board for another agent, and unsent text MUST NOT be stored. With a draft in the composer of the chat `i` MUST open no line and say so; a draft that arrives while the line is open MUST stop the send. In no case is the draft sent, joined or cleared. Text sent to a chat whose turn waits for an answer MUST be queued and answer nothing. A chat whose turn failed takes text. When the agent of the line ends, the line MUST close with a notice that says the text was not sent, and the keys typed until a pause of 0.8 s MUST do nothing on the board.

Answering approvals from a tile MUST follow layer 1's "approve only what was shown whole" rule. In navigation mode on a `waiting` chat card, `y` approves and `n` denies that agent's pending approval through the same path as the chat's own approval keys, so the arming delay and the held-key rule apply; only an unmodified lowercase `y` approves. The tile MUST show the pending ask (tool and argument summary, sanitized and literal) and `y` MUST approve only when that ask is shown whole in the tile: in four rows or fewer, uncut, with no word broken but the last one (the folder) and no space lost. The last frame MUST have drawn that same ask, with the same text, on that card, and it MUST have been there for 0.8 s; that time MUST start again when the selection, the tiles, the size, the place of the card or who has the keys change, and after any other letter key of the board, so that the `y` of a confirmation that did not open approves nothing. The size of the chat that is not shown MUST NOT matter. A command MUST run in the shell of its own chat and no other, also in a tab that is not shown: the card MUST say the pane and the folder, and the notice after it the pane and the tab, as running only once it was written. When it cannot be written (the shell runs another program, or is in another folder) nothing MUST be written to that pane, the question MUST come back with the reason, to be answered in the chat, and a notice MUST say why. It MUST come back with its pane and its delay started again, before a question of that chat that took its place, which waits first behind it and starts its own delay when it returns. The same MUST hold for the chat beside the board, whose shell is out of sight, and not for a chat in its own tab. If the call ends before it is known that the command was written, the notice MUST stop saying that it is being sent. One that `y` would only type MUST be answered in the chat. A command whose shell is gone MUST be answered in the chat, and so MUST the questions of a worker. A card that can be answered MUST end with a row of its keys (`y run · n deny · i type · Enter chat`), the last ones out first when it is narrow. `n` with nothing to deny MUST name `+`. After any `n` on the board, whatever it did, a key that writes MUST do nothing but say so until 0.8 s pass with no key, so that a title typed after it approves, denies, deletes, stops, launches and sends nothing. `Up`, `Down`, `PageUp`, `PageDown`, `Esc`, `Ctrl+C` and `Ctrl+Space` MUST act and end it, and so MUST `+`, `Left`, `Right` and the other `Ctrl` and `Alt` keys before the first letter; after it they write or edit the title and do nothing. On the list a digit, `Enter` and `Tab` MUST act before the first letter, and not after it nor in a question. A paste that no field takes MUST start it as a title that has begun, with or without an `n` before. In a question of the board the notice MUST name what acts there (an answer, or `Esc`) and not `+`. The mouse, the focus of the window and a resize MUST NOT end it. An ask that is out of view MUST be said to be so, and on a chat whose worker asks the notice MUST say that it is the worker. An ask that does not fit whole, or that is flagged as needing full view, MUST stay pending when `y` or `n` is pressed, nothing is written, and a notice says it needs the full view and that `Enter` opens the chat. `y`/`n` on a tile that is not waiting, on a terminal agent tile (it has no approvals the board can answer) and in input mode (where they are text) MUST NOT answer, and outside input mode MUST show a notice.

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
- GIVEN a model-opened ask less than 0.8 s old, or one that has been on the selected card for less than that
- WHEN `y` is pressed
- THEN the ask stays pending and a notice says the prompt is not ready yet

#### Scenario: Answer from the list [auto]
- GIVEN six agents, no chat open, two of them waiting to run a command and the keys on the list
- WHEN the first is selected and `y` pressed after the delay, and then the second and `n`
- THEN the first command runs in the shell of its own chat, in a tab that is not shown, the second is denied, and each notice names its agent

#### Scenario: n as an agent begins to wait [auto]
- GIVEN the card of a running agent
- WHEN it asks and `n` is pressed before the delay, with a frame drawn or not
- THEN nothing is denied, no task is created and a notice shows

#### Scenario: A title typed after n [auto]
- GIVEN an agent that has just begun to wait, a task with no agent or an agent with nothing to ask
- WHEN `nStyle`, `nStudy` or `nFix login` and Enter are typed with 0.2 s between keys
- THEN nothing is approved, deleted or sent, no line opens and a notice names `+`

#### Scenario: A title pasted after n [auto]
- GIVEN `n` pressed and a title pasted 0.65 s later
- WHEN `y`, `d` or Enter is pressed 0.2 s after the paste
- THEN nothing is approved, asked or opened, and the notice says to pause

#### Scenario: The command comes back behind a worker's question [auto]
- GIVEN a command on the card, a worker's question queued behind it and a busy shell
- WHEN `y` is pressed
- THEN the command is asked again with its pane, its reason and its delay, and the worker's question waits first behind it

#### Scenario: A busy shell out of sight [auto]
- GIVEN a command on the card and a program that has just started in its shell, in a tab that is not shown, after the last reading of it
- WHEN `y` is pressed
- THEN nothing is written there, the question is still pending and the notice says that the command did not run

#### Scenario: A card that moves [auto]
- GIVEN an ask on the card for longer than the delay
- WHEN the selection goes and comes back, a number is typed, the terminal is resized, the tiles scroll, an agent goes or a menu opens, and `y` is pressed
- THEN nothing is approved until the delay passes again

#### Scenario: The agent of the line ends [auto]
- GIVEN `hello` typed in the line of a card
- WHEN its agent ends and more keys arrive at once
- THEN the line closes, a notice says the text was not sent, and those keys do nothing on the board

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

### Requirement: Agents started by hand have a tile
On Linux, a `claude`, `codex`, `gemini` or `opencode` that the user started in a terminal pane MUST get a tile. It is one of them when the file name of the program in the foreground of the pane is exactly one of those names, or when that program is `node`, `nodejs` or `bun` and its first argument that is not a flag is an absolute path with that file name, or one inside the `@openai/codex/` or `@google/gemini-cli/` package. A program run by a path of the form `claude/versions/<number>`, as the native install names it, is `claude`. Nothing else counts, and only the first program of a pipeline is in the foreground: an agent at the end of one (`cat notes | claude`) MUST NOT get a tile. The tile MUST wait for two readings in a row of the same process group, one second apart, and another process group MUST start its time again. A reading that fails MUST keep the tile. The tile MUST go when another program is read in the foreground or the pane ends; When the picked tile goes, the pick MUST stay on it and the tiles MUST keep the focus, also when no tile is left: a key about a task or an agent shows that the tile is gone and does nothing else, `Tab` and the arrows lead back to the list once no tile is left, and an agent read again in that pane is picked. An agent launched from a task MUST NOT get a second tile.

The reading MUST keep only the program name, its process group and its folder: the arguments and the environment MUST NOT reach an event, a log, a notice or a cell.

The tile MUST claim only what is known: `running` with the time since it was first seen, never `idle`, `done` or `failed`, and `no data` for whether it waits, for its usage and for its tools. It MUST name the program, its tab and pane and its folder, show the screen of its pane, and count in the agents and the live ones. It MUST be drawn again on its output and once a second while the board is open, and MUST cost no drawing while it is closed.

With its tile picked the footer MUST offer only the keys that work there. `Enter` and `g` MUST open its tab, `Enter` with the notice that it is a terminal agent. `p` MUST NOT stop at it. `y`, `n`, `i`, `a`, `d`, `r`, `m`, `s`, `c`, `x`, `b`, `h` and `v` MUST show a notice that says why and what to do, MUST NOT write to its terminal and MUST NOT change a task.

#### Scenario: Two readings [auto]
- GIVEN `claude` read once in the foreground of a shell
- WHEN the next reading finds the same process group
- THEN a tile shows, `running` since the first reading

#### Scenario: Not an agent [auto]
- GIVEN `vim claude.md`, `grep codex`, `node ./gemini.js` or `tmux` in the foreground
- THEN no tile shows

#### Scenario: It exits [auto]
- GIVEN the tile of a hand-started agent
- WHEN the shell is read in the foreground again
- THEN the tile goes

#### Scenario: The only tile goes [auto]
- GIVEN the tile of a hand-started agent picked, the only one
- WHEN it goes and `d` is pressed
- THEN the notice reads `tasks: that tile is gone; Tab goes back to the list` and no task is asked about

#### Scenario: A line is never typed [auto]
- GIVEN the tile of a hand-started agent picked
- WHEN `i` is pressed
- THEN a notice says that it may have exited and that `Enter` opens its tab, and nothing is written to the pane

#### Scenario: A secret in the arguments [auto]
- GIVEN an agent started with `--api-key` and a key
- WHEN every key of its tile is pressed
- THEN the key is in no event, notice or cell that comes from the reading

### Requirement: A key about a task follows the picked tile
With the tiles in focus, `d`, `r`, `m`, `s`, `a`, `x`, `c`, `b`, `h` and `v` MUST act on the task of the agent of the picked tile, never on the task that was selected in the list before. When that agent has no task on this board, or its task is gone from the tasks file, the key MUST show a notice and change nothing. `+` is about no task and is not affected. When the picked tile has gone, `l` MUST show the same notice as the other keys, and the footer MUST say that the tile is gone and offer only `Tab` and `Esc`.

#### Scenario: A tile with no task [auto]
- GIVEN the tile of a chat opened by hand picked and #1 selected in the list
- WHEN `d`, `r`, `m`, `s`, `a`, `x`, `c` or `b` is pressed
- THEN the notice reads `tasks: that chat has no task`, no question or field opens and no task changes

#### Scenario: A tile with a task [auto]
- GIVEN the tile of the agent of #2 picked and #1 selected in the list
- WHEN `d` is pressed
- THEN #2 is selected and the question is about deleting #2

With a tile picked, `x` MUST stop the agent of that tile and no other agent of its task: a chat tile shows the notice for stopping a chat, and an ended one the notice that there is no live agent. From the list `x` stops the last live terminal agent of the task. The question MUST name the tab and pane when a tile is picked or the task has several agents at work. The agent is fixed when the question opens: if it has gone at `y`, nothing MUST be stopped and a notice says so.

#### Scenario: Two agents of one task [auto]
- GIVEN two terminal agents running on #1 and the tile of the first one picked
- WHEN `x` and then `y` are pressed
- THEN the question names its tab and pane and only its pane is closed

#### Scenario: Stop on a chat tile [auto]
- GIVEN #1 with a chat and a running terminal agent, and the chat tile picked
- WHEN `x` is pressed
- THEN the notice reads `tasks: stop a chat in its own pane; Enter opens it` and the terminal agent keeps running

#### Scenario: The agent goes while asked about [auto]
- GIVEN the stop question open for one of two agents of #1
- WHEN that agent ends and `y` is pressed
- THEN nothing is stopped and the notice reads `tasks: that agent has gone; nothing was stopped`

### Requirement: Refused keys and actions never fail silently (S1-S7)
Every key pressed while the board is open MUST either act or show a visible notice through the existing notice slot. This includes: keys with no binding in the current mode, selection keys on an empty board, `y`/`n` with nothing to answer, `Enter` on a vanished target, page keys at an end, an action on a row it does not apply to, a refused delete, a refused launch, and every refused worktree, cleanup or merge-check step. A notice MUST be a fixed text that never includes task titles or notes, message content, output tails, paths with user data beyond the repo-relative worktree name, or secrets. Alerts MUST NOT include task content. Repeat and Release follow modal-input.

#### Scenario: Unbound key [auto]
- GIVEN the board in navigation mode
- WHEN `x` is pressed
- THEN a notice says the key does nothing here and lists the board keys, and the board stays open

#### Scenario: Keys on the empty board [auto]
- GIVEN the empty board
- WHEN `Down`, `Enter`, `y` and delete are pressed
- THEN each shows a notice and nothing changes

#### Scenario: Notices hold no content [auto]
- GIVEN a task titled `secret-token` and a tile whose tail holds `secret-token`
- WHEN every notice of the board is produced
- THEN no notice contains `secret-token`

#### Scenario: Alerts hold no task content [auto]
- GIVEN a waiting agent of the task titled `secret-token`
- WHEN the alert is built (see chat-notify)
- THEN the alert text does not contain `secret-token`

### Requirement: GitHub stays read-only (S1-S7)
The board MUST NOT write to GitHub: no issue, project or PR is created, edited or commented, and no `git push` happens. The only GitHub access MUST be the read-only PR lookup defined in task-worktrees. Importing a task from an issue is out of this change.

#### Scenario: No write commands [auto]
- GIVEN every command the board can run
- WHEN the command list is inspected
- THEN no `git push`, `gh pr create`, `gh issue` write or `gh api` with a write method is among them

### Requirement: Loadout chip on the tile (P4)
A chat agent tile of a task with a loadout MUST show a short chip: `ro` (no write, exec or git-write family), `rw` (write family in), `+N mcp` (N connectors named), `ctx N` (N context files) and nothing when none; chips combine and are cut with `…` before the state chip, title or status row. A terminal agent tile MUST show none. The chip MUST be derived from the effective set of the current turn, not from the saved loadout, so a menu change shows. The chip MUST NOT hold task text, paths or secrets. An effective-set view (see agent-loadouts) MUST open from the board with the key `l` on the selected chat tile or agent row. `l` MUST NOT collide with another board key (task-deps owns `b`, `v`, `h`, `u`, `e`).

#### Scenario: Read-only chip [P4, snap]
- GIVEN a chat tile whose effective set holds no write family
- WHEN the board renders
- THEN the chip reads `ro`

#### Scenario: Combined chip [P4, snap]
- GIVEN an effective set with write, two connectors and three context files
- WHEN rendered
- THEN the chip reads `rw`, `+2 mcp` and `ctx 3`

#### Scenario: No loadout [P4, snap]
- GIVEN a chat tile of a task with no loadout
- WHEN rendered
- THEN its border holds the name and the state only

#### Scenario: Chip follows the menu [P4, unit]
- GIVEN a tile showing `rw` and the menu `write` turned off
- WHEN the board is rebuilt
- THEN the chip reads `ro`

#### Scenario: Terminal tile [P4, snap]
- GIVEN a terminal agent tile
- WHEN rendered
- THEN it shows no loadout chip

#### Scenario: 80 columns [P4, snap]
- GIVEN a tile with a long chip in an 80x24 terminal
- WHEN rendered
- THEN no line is wider than 80 columns and the state chip is intact

#### Scenario: Open the view from a tile [P4, unit]
- GIVEN a selected chat tile
- WHEN `l` is pressed
- THEN the effective-set view opens, and on an unbound row a notice shows

### Requirement: No new config
The board MUST add no config key but `[notices] blink` (see configuration), and MUST NOT write the config. The task store is the only new stored data (see project-memory-store).

#### Scenario: Config unchanged [auto]
- GIVEN the board opened, used and closed
- WHEN the config file is compared with its state before
- THEN it is unchanged

### Requirement: Remote git asks are shown, never answered, on a tile
A tile whose agent has a pending `git_fetch`, `git_pull` or `git_push` ask MUST show it as waiting with a sanitized summary (tool, redacted host, branch). The tile MUST NOT answer it: `y`, `n` and the tile input line MUST leave it pending, write nothing and show a notice that the ask is answered in the chat. A refused key MUST NOT fail silently.

#### Scenario: Tile y refused [S5, auto]
- GIVEN a tile with a pending `git_push` ask
- WHEN `y` is pressed on the tile
- THEN the ask stays pending, nothing runs and a notice says to answer in the chat

#### Scenario: Tile line cannot answer [S5, auto]
- GIVEN the same tile
- WHEN `y` is typed and sent in the tile input line
- THEN it is not taken as an approval and the ask stays pending

#### Scenario: Same rule as the panel [S5, auto]
- GIVEN the same ask visible on a tile and in the overview panel
- WHEN `y` is pressed in each
- THEN both refuse and show the full-view notice
