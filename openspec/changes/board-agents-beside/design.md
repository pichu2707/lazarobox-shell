# Design: Work with every agent from the board

Implements proposal.md (approved 2026-12-19). Base: `feat/board-chat` (slice 0 of `chat-board-tools`). Code is cited by name; line numbers move.

Terms. **Panel**: the place beside the board. **Beside**: the chat the panel holds. **Board chat**: the general chat `o` opens. **Sheet**: the launch question, drawn in the panel.

## 1. What the code does today

| Fact | Where |
|---|---|
| A chat can only be typed in, answered or pasted into if it is the focus of the active tab | `on_chat_key`, `chat_paste` (src/app/chat.rs) |
| The split exists only for the board chat: `board_split` starts from `board_chats[repo]` | src/app/tasks/side.rs |
| `settle_board_chat` puts back `before.chat` after any update that was not a key typed in the chat. If a board key changed the panel, this would undo it | side.rs |
| `relayout` sizes every pane from its own tab's tree and overrides only the drawn chat | src/app.rs |
| `board_takes_keys` clears `tab.zoom`. On a tab whose other pane is zoomed, that resizes a terminal | side.rs, `Tab::tiling` |
| A command asked by a chat whose tab is not active is never answered by `y` on its tile (`run_leaves_the_tab` forces the full view). Every launched agent has its own tab, so tile `y` never approves a command | src/app/agents.rs |
| `y` on a command needs its shell in the active tab, not on screen. `y_run_blocker` says so on purpose | src/app/run.rs |
| In `run` mode a command runs alone only if `tab_shown`, which is false while the split exists | `auto_route`, src/app/tool.rs |
| The column is built from the same tiles as the grid, so a chat removed from the tiles also loses its row and its count | `board_tiles`, `TaskBoard::column` |
| Only the `/github` and `/write` dialogs restart their delay when a chat gets the focus | `rearm_github_dialog` |
| `hold_exit` covers a modal view that gives way to a pane, not a jump from chat to chat through the prefix | `on_key`, src/app.rs |
| The save that marks a launched task `doing` selects that task, even if the user has moved | `mark_doing`, `reload` |
| A launch lands by closing the board and going to the agent's tab | `land`, `show_pane` |
| The task text needs no worktree when there is no loadout: no file is read, only masking | `context_command`, `task_context::give` |
| The text of a brief is about 500 characters plus the title and a note of at most 1,000: about 13 to 28 rows at 64 columns, and the composer shows 5 | src/core/tasks/context.rs, `MAX_ROWS` |
| Once a chat leaves its conversation list there is no key to open it again | `open_list` has one caller |

## 2. Sketches

Wide (165x25; board 98, separator, panel 66), keys in the panel:

```text
 1 my-site │ 2 my-site │ 3 my-site │ 4 my-api
Supervise · 4 tasks · 3 agents · 3 live · 2 waiting     │#1 Blog models · my-site · ! waiting 12s
#1 ! doing ⎇ Blog models     ┏! waiting  t4 p9━━━━━━━┓  │› Work on task #1, described above.
 ▸ t3 p5 chat waiting 12s    ┃ my-api #3             ┃  │⎿ read models.py
#4 doing ⎇ Connect blog      ┃ git_status            ┃  │
   t4 p7 chat running 40s    ┗ waiting 1m05s ━━━━━━━━┛  │ run in pane 6 (~/my-site-1)
#2 todo Page templates       ┌⠋ running  t4 p7───────┐  │   python manage.py makemigrations
   waiting on #1             │ ...                   │  │ y run · n deny · p target
1 more waits · Ctrl+Space p next · Ctrl+Space h board · keys go to #1
 CHAT  ~/my-site-1                                                     ollama › qwen3:14b
```

The sheet, keys on the board (`a`, or `Enter` on a task with no agent):

```text
Supervise · 4 tasks · 0 agents                          │Launch an agent for #1 · my-site
#1 todo Blog models                                     │agent   [lazarobox chat] · external: claude …
  no live agent                                         │loadout p: none
#4 todo Connect blog                                    │folder  a new worktree · 0 task worktrees
  waiting on #1                                         │engine  ollama · qwen3:14b
                                                        │text    sent when you press y:
                                                        │  <task-context id="1" from="task board">
                                                        │  This describes the task, as written in ...
                                                        │  title: Blog models
                                                        │  ...
                                                        │  Work on task #1, described above.
y launches and sends the text · Up/Down agent · p loadout · t text · Esc cancels
 TASKS  ~/my-site
```

With a warning, the second line reads `! waits on #2` or `! another agent works in this folder: they can overwrite each other`, in the warning colour.

Narrow (80x24), one side at a time, the footer always there:

```text
 board has the keys                     panel has the keys
Supervise · 4 tasks · 2 waiting        #1 Blog models · my-site · ! waiting 12s
#1 ! doing ⎇ Blog models               › Work on task #1, described above.
  t3 p5 chat waiting 12s                run in pane 6 (~/my-site-1)
#4 doing ⎇ Connect blog                  python manage.py makemigrations
  t4 p7 chat running 40s                y run · n deny · p target
4 tasks · 2 waiting: p · Enter open ·  1 more waits · Ctrl+Space p next ·
```

(The two narrow footers are cut here; D5 has them whole.) In a narrow terminal the sheet takes the body above the footer.

## 3. Decisions

### D1. One notion: `Board.beside`

`Board` gets `beside: Option<PaneId>`, the only answer to "which chat is in the panel". `o` sets it to the board chat, `Enter` and `p` to an agent's chat, a landed launch to the new chat. `board_split` reads it instead of `board_chats`, which stays as the memory of which chat `o` reuses. Any lazarobox chat can be beside, of any repository.

Opening is one function, `show_beside(pane, keys)`: it sets `beside`, selects the task of the pane when this board has it, leaves the tiles, makes the chat the focus of its tab and that tab the active one, restarts the delay of its question, and gives the keys to the panel when asked to.

What happens to the agent's tab:

| Part | While its chat is beside |
|---|---|
| Tab | It is the active tab, under the board. This is what makes every chat key work unchanged, and what lets `y` reach the chat's own shell |
| Tree | Not touched |
| Shell, terminal agent in the same tab | Keep their size: `relayout` overrides only the chat |
| Zoom | The panel uses its own `Board.zoom`. `tab.zoom` is neither read nor written, so a zoomed terminal is not resized. `Ctrl+Space w z` in the panel toggles the board's |
| Focus of the tab | Moves to the chat, as any jump does |
| `/cd` in the chat | It stays beside. If it was the board chat, the next `o` opens another |

Closing the board leaves the chat in its tab, goes back to the pane the board was opened over and names the tab (`tasks: #1's agent stays open in tab 3`). The next board opens with an empty panel and the same task selected.

Rejected: moving the pane out of its tab into a panel (tabs, saved layouts and closing walk the trees, and its shell would be resized); drawing a copy of the chat and forwarding keys (the chat code reads `tab().focus` throughout); a list of open chats in the panel (a second board).

### D2. A command approved in the panel

- The prompt already names the pane and its folder. `y` runs it in the chat's own shell, hidden or not, and the result comes back to the chat, which is in view.
- When it can only be typed and not run (several lines, a half-typed shell), or a program waits for input in that shell, the chat says so today with the pane number. With the panel open, a notice adds the way: `tasks: pane 6 needs you; Ctrl+Space h, then g goes to its tab`.
- With `run` mode on, a command still asks while the chat is beside (`tab_shown` is false). That stays: nobody sees the shell.

### D3. Which agent `Enter` opens

| Selected | `Enter` |
|---|---|
| Task with one chat | That chat |
| Task with several | The one beside if it is of this task; else the one that has waited longest; else the last launched. `tasks: #2 has 2 agents; Tab picks another` |
| Task with only a terminal agent, running or ended with its pane open | Its tab, as today, with `tasks: claude is a terminal agent: it opens in its own tab` |
| Task with none | What `a` opens: the picker in PR 1, the launch sheet from PR 3 (nothing starts without its `y`). The `Enter` that opens the picker does not choose in it, held or doubled. On a `done` task, the notice that `a` launches one |
| Tile of a chat | That chat |
| Tile of a worker | The chat it works for; its questions are answered there |
| Tile of a terminal agent | Its tab |
| Chat that finished, failed or was cancelled | Opens as any other: it can be read and typed to |
| Chat on its conversation list | Opens on the list, which takes the keys as in its tab |
| Chat with its folder pending | Opens; a key says `tasks: the chat is still opening; type again in a moment` |
| Pane that is gone | Notice; the board keeps the keys |

### D4. The header of the panel

One row over the chat: `━━ #1 Blog models · my-site · ! waiting 12s ━━━━`, a heavy line from edge to edge. Owner, 2026-12-20: as a muted text with a thin line after it, it was not clear where the list ended. One row is enough because the line starts at the left edge, before the title, where the rows of the list have their text; a second one would be taken from the chat, which has 14 at the least. The board chat reads `board chat · my-site`; a chat with no task, its title or its place. The title is cut first with `…`, then the project goes, then the time of the state; number and state are never cut. The row is bold and in the accent colour while the panel has the keys, blue while the board has them, and the footer says it in words. `tiles::beside` returns it as `head`, so the chat, its question and `prompt_fits` all use one row less.

The sent text begins with `<task-context`, and `first_user_title` would make that the title of the tile. It takes the `title:` line of the block instead.

The chat beside leaves the grid but keeps its row in the column (marked `▸`) and its place in the counts: the app keeps all the agents, and only the grid filters the drawn one.

### D5. Keys

| Key | Where | Does |
|---|---|---|
| `Enter` | column, tile | Opens the agent beside, with the keys (D3) |
| `g` | column, tile | Goes to the agent's own tab; the board closes. What `Enter` did |
| `p` | column, tile | Next agent that waits, then one that finished, beside, with the keys (D12) |
| `Ctrl+Space` `p` | panel | The same, from the panel |
| `Ctrl+Space` `h` | panel | Back to the list |
| `Ctrl+Space` `b` and the number of its tab | panel | The same as `g`; today that key does nothing there |
| `o` | column, tile | The general chat |
| `a` | column | The launch sheet, also for a second agent |
| `y`, `t`, `p`, `s`, `f`, `Up`/`Down`, `PgUp`/`PgDn`, `Esc` | sheet | Launch; text sent or kept; loadout; save it as a kit; build on the blocker's branch; agent; scroll; cancel |
| `Tab` | column | The tiles, as today |
| `i`, `y`, `n` | tile | As today |

- `p` is "pending". It is free in navigation mode and after the prefix, so one letter works in both. Rejected: `w` (the window group after the prefix), `N` (one slip from `n new` and from the note key), `Tab` (taken on the board, and it completes in the chat).
- `y` in the column answers nothing and says `tasks: Enter opens the agent; y answers there`; `i` says the same for typing. A `y` that acts on the selected row would act on what the user may not have read, and `n` is `new` there.
- **`Tab` stays, but nothing needs it.** It is still the only way to pick one of several agents of a task and to type to a terminal agent without leaving the board. Its cost today is that reopening the board restores the tiles, so a habitual `Tab` goes back to the column: the board now always opens on the column. Its hint moves after `n new`. Removing the tile mode is for later, with use (section 7).
- Until PR 3, `Enter` chooses in the picker, so one that has just opened it is refused for the delay of a question (0.8 s, longer than the wait of a system before a held key repeats).
- `Ctrl+Space p` with no board open says `Ctrl+Space p goes to the next agent that needs you; open the board first (Ctrl+Space B)`.

Footers, each checked to fit:

| State | 80 columns | 165 columns |
|---|---|---|
| Column, empty panel | `3 tasks · 1 waiting: p · Enter open · a agent · o chat · n new · Esc Esc close` (78) | `3 tasks · 2 agents · 2 live · 1 waiting: p · Enter open · a agent · o chat · n new · Tab tiles · b waits on · s worktree · x stop · g its tab · Esc Esc close` (157) |
| Column, panel drawn (98) | not drawn at 80 | `3 tasks · 2 agents · 2 live · 1 waiting: p · Enter open · a agent · o chat · n new · Esc Esc close` (98) |
| Tiles | `3 tasks · 1 waiting: p · i type · y approve · n deny · Enter open · Esc back` (76) | the same, then `g its tab · h hand off · Tab tasks` |
| Panel has the keys | `1 waiting · Ctrl+Space p next · Ctrl+Space h board · keys go to #2` | the same, with the title and `Ctrl+Space z chat size` |
| Panel, nobody else waits | `Ctrl+Space h board · keys go to #2` | the same |
| Panel, under 50 columns | `1 waiting · Ctrl+Space h board` | — |
| Sheet | `y launches and sends · Up/Down agent · p loadout · t text · Esc cancels` (71) | `y launches and sends the text · ... · PgDn more · Esc cancels` (92) |

The sheet says `y launches` alone whenever the text will not be sent. `: p` goes when nobody waits. `a question waits` stays in the panel footer and goes before the keys. With the keys on the board and the chat in sight asking, the footer begins with `#1 asks: open it` (`the chat asks: o` for the board chat) in the place of the number of tasks: the panel draws `y` and `n`, and they answer nothing from there. It stays with `p`: `p` goes to the others, and the count after it is of them. As built in PR 2, the count reads `1 finished: p` when nobody waits, and loses `: p` under 15 columns.

### D6. The launch sheet: one question instead of up to four

Today: the picker, then `waits on`, then the worktree, then the shared folder, each with its own key. The sheet shows all of them at once and one unmodified `y` approves all of it.

- **Rows**, built by a pure function (`core/tasks/sheet.rs`): agent, warnings, loadout, folder, engine, text. The warnings are the texts of today's questions.
- **Agent.** The row is today's `pick_line` without its head. A terminal agent shows its not-masked notice whole, and `text    none: a terminal agent gets no first message`.
- **Folder.** `a new worktree · 2 task worktrees · 1.2 GB`, or the one there is. With one blocker to build on: `f builds it on #2's branch`, a switch and not a launch. The early check for a first commit stays for `s`; here `git worktree add` already refuses an empty repository with the same text.
- **`Enter` does not launch**: it says `tasks: y launches`. `Enter` also opens the sheet, so a second one must not start anything.
- **`y` needs what it approves on screen.** The last frame must have drawn every row above the text whole; otherwise nothing starts and the notice says to enlarge the terminal.
- **Nothing is asked after `y`.** Failures are notices, and nothing has opened.
- `s` in the column keeps its own question.

Rejected: keeping the four questions and only adding the text to the last (the user still presses four keys, and the footer cannot show the text); a popup (it hides the list, and the panel is where the agent appears anyway); no question for a free task (the text can come from a cloned repository).

### D7. What is sent

The text is today's brief: title, note, the fixed sentence about ignored files and `Work on task #N, described above.` It is asked of the git thread when the sheet opens, already masked, under a number of its own. What is drawn is that string; what is sent is that string.

**Shown whole.** It normally fits. If it does not, `PgDn` scrolls it, and it counts as shown once its last row has been drawn with no gap, at the same width. A resize starts again. Until then the row reads `text    not all shown: PgDn reads the rest; y now leaves it unsent`.

| Case | The sheet says | After `y` |
|---|---|---|
| Local engine | `ollama · qwen3:14b` | Sent |
| Cloud engine | `gemini · <model> · cloud: the text leaves this computer` | Sent |
| No engine, refused by `local_only`, or still looking | The engine's own line and `the text stays unsent` | The agent opens, the text waits |
| The chat's engine at the send is not the one on the sheet (a project rule on its folder, a change in the menu) | — | The text waits, and the notice says why |
| Masked parts | The masks, as they will be sent | Sent as shown |
| Text still being prepared | `preparing the text` | Refused: `tasks: the text is not ready; y again in a moment` |
| Text not available (the thread is not running) | `text    not available` | The agent opens with no text |
| `t` pressed | `kept in the input line` | As today: the list if there is history, the text unsent |
| Launched before | Adds `launched before: t keeps the text and opens its conversations` | Sent unless `t` |
| A loadout is chosen | `its note and files wait in the input line` | Unsent: its files are read in the worktree, which may not exist yet |
| The title, note or loadout changed on disk | — | Refused before anything opens: `tasks: #1 changed on disk; nothing was launched, a shows it again` |
| The worktree fails | — | Nothing opens and the approval is dropped |
| The folder is still checked | — | The approved text travels with the opening and goes when the folder is accepted. Refused folder: the pane closes, nothing is sent |
| The board closes before the file is read again | — | The launch is dropped and said, as today |
| The board closes after the agent opened | — | Sent: it was approved |

**How.** `Approved { text, engine }` goes from the board to `Opening`. `task_launched` closes the list, pastes the text into the composer, checks it is equal to what was approved, and calls `chat_submit`: the same send, gates and parking as `Enter`. If anything refuses, the text stays in the composer. Unlike a typed draft, nothing can be there before: a chat takes no key until its folder is accepted.

`fingerprint` already refuses a changed loadout; it adds the title and the note and is checked for every choice.

**A text that waits** shows in the column: `t3 p5 chat idle · text not sent`. It is computed (no message yet and a composer with text), with no new state.

This replaces slice 4 of `chat-board-tools`. Its slice 3 can reuse the sheet's rows and `Approved` for the approval in the chat.

### D8. Landing beside

The user stays on the board. When the launch is saved, `land` calls `show_beside(pane, false)`: the agent is in the panel, the keys stay on the board.

- A chat beside has the keys: the panel does not change; `tasks: #3's agent is open in tab 4`.
- The board is in a field or a question: the same notice.
- Narrow: the board stays, with `tasks: #1's agent is open; Enter goes to it`.
- A terminal agent: its tab, as today. It starts empty and has to be typed to.
- `Enter` on another task works during a launch. Only `a`, and `Enter` on the task being launched, wait for it.
- The save that marks a launch keeps the selected task, not the launched one.

### D9. Who waits

- The task row gets `!` in the warning colour after its number: `#1 ! doing Blog models`. It is never cut. The agent row under it still says `waiting 12s`.
- As built (PR 2): `✗`, `●` and `○` take the same place for an agent that failed, finished or was not started, in that order after `!` (D12).
- The order of the column does not change: a row that jumps under the selection is how `Enter` opens the wrong agent.
- `p` goes by longest wait, then pane. One the user has looked at since it began to wait goes after the rest, so the key goes round even when the first is left unanswered. It takes every chat of every tab: other repositories, chats with no task, the board chat. A worker's question counts for its chat.
- Nobody: `tasks: no agent waits or has finished`. Only the one beside: from the list it gets the keys; from the panel, `tasks: no other agent waits or has finished`.
- Narrow: the mark and the count are on the list, and `1 waiting · Ctrl+Space p next` is in the footer of the panel.

### D10. Several projects

**Works already:** tiles of every chat of any repository, with no task; `y`, `n` and `i` on them; links by repository and number (`TaskKey`); and with D1 and D9 the panel and `p`.

**Missing:** a name. An agent whose repository is not the board's is named `my-api #3`: the folder name of the repository of its link, or of its own folder with no link. It shows on its tile, in the panel and in notices.

**Reach without `Tab`:** after the tasks, the column lists `other agents`, one row each (`my-api #3 ! waiting 1m05s`), and `Up`/`Down` go on into them. `Enter`, `g` and `l` act; the keys of a task say `tasks: that agent's task is in another repository`. Chats opened by hand are listed there too.

**Later change: the tasks of several repositories in the column.**

- `Board` holds a list of projects `{ repo, cwd, store, seq, saving }` instead of one. The projects are the repositories of the open tabs, the one it was opened on first.
- The column has a heading per project. A project with no agent starts folded.
- Selection, modes and launches carry `TaskKey` instead of `TaskId`; a save goes to the store of its project, with its own `rev` check.
- `n` creates in the project of the selected row. Dependencies stay inside a repository.

What this change must not block: new code takes a `PaneId` or a `TaskKey`, never a bare `TaskId` with "the board's store" implied; the sheet holds its repository; `p` walks panes, not tasks; the header reads the project from the link.

### D11. The safety rule

Input goes to `tab().focus`. So the rule is four invariants, held by `settle_board_chat` after every update and before the next key:

1. **One source.** With the board open, the keys are in the panel only if `beside` is alive, is the focus of the active tab and is drawn. If not, the board takes them.
2. **Only a key moves the keys into the panel, and only a key changes `beside` while the panel has them.** An async event (launch, worktree, save, probe, end of a turn) can set `beside` only while the board has the keys.
3. **Settle restores `beside`, not what was there before.** This is the change that lets `Enter` and `p` switch chats:

```text
board open, after any update:
  beside is gone             -> beside = None; the board takes the keys; notice
  focus is beside            -> nothing
  a key typed in the panel
    moved the focus          -> the user left: the board closes; notice
  anything else moved it     -> bring(beside)
```

4. **The key that moved the keys is not typed.** `hold_exit` also after `Ctrl+Space p` and `Enter`. The question of the chat that arrives restarts its delay, whatever its kind, so a `y` on its way to the last agent does not answer the next. Those that are not approvals (a memory server, a failed worker, the provider notice, a held close, a gate, a delegation) share one check with the time the chat was opened.

Nothing on the board acts on "the one beside" by implication: `Enter`, `g`, `a` and `x` name the selected row, `p` the one that waits. A launch that lands can change the panel under the user's eyes, never the target of a key.

An approval keeps its own gates: `prompt_fits` on the panel's size, the delay, only a Press. A question that does not fit says to enlarge it: `Ctrl+Space w z`.

### D12. Who has finished

Owner, 2026-12-19, after a demo with six agents: three different states read `idle`. Planned for PR 2.

| State | When | Shown |
|---|---|---|
| Not started | The chat of a task, no message sent yet, and its text waits in the composer | `○ not started` on the tile and the row, and a count in the header |
| Finished, your turn | Its last turn ended and the user has not opened it since | `●` on the tile and the row, `finished · 2m ago · your turn`, and a count in the header |
| Idle | Finished and seen, or a chat with nothing to do | As today |

- The text is not read to guess whether the answer is a question: "finished, your turn" covers both.
- **Seen** is set by the user's key that opens the agent, beside or in its tab. A turn that ends in the chat that has the keys is seen at once; in a chat that is beside with the keys on the board it is not. It lives in memory only.
- When it happens with the board open, a notice names the task, beside the desktop alert there is today. It moves nothing (D11).
- `p` goes to the agents that wait first, then to the finished ones not seen, longest first; the notice of D9 only with neither. One that failed and was not seen goes with the finished ones. One not started is marked and counted, but `p` does not stop there: it has nothing to say yet, and the user knows they did not send it.
- **Order of `p`.** Strictly the longest first would go back and forth between the first two when the user leaves them unanswered. One that was looked at since it began to wait goes after the rest, the one looked at longest ago first; one that begins to wait anew is new again.
- `p` twice: the second, past the time of a held key, reaches the chat that just opened. For 0.8 s no key acts on its question, its list, its notes or its folder picker, `p` (the pane of a command, the provider of a failed worker, a pin) included.
- The header and the footer also count the agents that failed and were not seen, since `p` goes to them.
- A conversation never loses the messages of the user while its chat is open (a compaction keeps them, and there is no command that clears it), so a draft in a chat that worked is never `not started`.
- The waiting mark and count win over the finished ones when there is no room.
- Not a turn that ended: one the user cancelled, and one that goes on with a queued message or a worker.
- The layout changed since (board-stacked-layout: the chat under the list, rows in place of pages). The states also go in the rows that count who is out of view and in the row that names who needs attention with the chat alone.

### D13. Blinking

From board-stacked-layout (S9 and its proposal), built with PR 2.

- Only the border of the tile, the mark of the task row and the mark that starts a row of agents out of view. Lit: the border heavy in the colour of the state, the mark reversed. Dark: the board as it is when nothing blinks. Text never changes.
- One cycle a second, all in step, that starts with the lit half. An agent that waits, until it is answered; one that finished or failed, for three seconds, or until it is opened.
- It uses the animation clock that turns the spinner (100 ms). With nobody running, a tick draws only when a half of the cycle ends: twice a second. With nobody blinking the clock stops. With the list and the tiles hidden (the chat alone) nothing blinks.
- `[notices] blink = false` turns it off.

## 4. Key presses

| From the list, with the task selected | Today | After |
|---|---|---|
| Free task to agent working | 5: `a` `Enter` `y` `n` `Enter`, ending in another tab | 2: `a` (or `Enter`) `y`, on the board |
| Blocked task | 6 | 2 |
| Second agent on a task | 5 | 2 |
| Back on the board after that | +2 | 0 |
| Approve its first command and be back on the list | 4: `Enter` `y` `Ctrl+Space` `B`, leaving the board | 4: `Enter` (or `p`) `y` `Ctrl+Space` `h`, with the list in sight |
| From one waiting agent to the next | 4 or more: `Ctrl+Space` `B`, find its row, `Enter` | 2: `Ctrl+Space` `p` |

After PR 1 alone a launch still takes 5 keys (`a` `Enter` `y`, then `Enter` to open and `Enter` to send) and never leaves the board. After PR 3, 4. After PR 4, 2.

## 5. Delivery

Stacked on `feat/board-chat`. Production lines, estimated; tests and docs are not counted.

| PR | Content | Lines |
|---|---|---|
| 1 | The agent beside: D1 to D4, D8, D11, `g`, the column on opening | 330 (280-390) |
| 2 | Who waits and who has finished: `p`, `Ctrl+Space p`, the marks, the notice, footers (D9, D12) | 200 |
| 3 | The sheet: one question, the text shown, still unsent (D6) | 320 (270-380) |
| 4 | `y` sends it (D7) | 150 |
| 5 | Other projects: names and rows (D10) | 150 |

PR 1 unblocks: every agent can be read, started, answered and typed to from the board. PR 2 is second because it is small and completes answering. Without PR 4, PR 3 says `the text waits in the input line`. If PR 1 passes 400, the header (about 45) moves to PR 2; the invariants of D11 never leave PR 1.

## 6. Risks

| Risk | Mitigation |
|---|---|
| A key reaches the wrong agent | D11, with a test that drives every async event and every prefix action with the panel in focus and asserts that only the composer beside changes and no `WritePty` is sent |
| One `y` covers more than before (blocked, shared folder, worktree, text) | Warnings first and in colour; `y` is refused unless they were drawn whole; `Enter` does not launch |
| Text of a cloned repository is sent with one key | Only what was drawn whole, framed as data, masked and defanged as today; tools still ask |
| A merge check that frees a task moves the selection (task-dependencies) just before `Enter` | The header names the agent before any text is sent; the sheet names its task. Unchanged here |
| A relaunch starts a new conversation when the user wanted the old one | `launched before: t ...` on the sheet |
| Two agents on a local model at once | Not solved here, as in `chat-board-tools` |
| `Enter` no longer jumps | `g` does; footer, key list, READMEs and CHANGELOG say so |

## 7. Questions for the owner

Neither blocks PR 1 to PR 3.

1. **A chat with a loadout: is its context also sent by the `y`?** Default: no. Its files are read in a worktree that may not exist yet, so they cannot be shown before the `y`; it waits in the input line.
2. **Does `Tab` go once PR 5 is in?** Default: keep it, and decide after using the board on real projects.
