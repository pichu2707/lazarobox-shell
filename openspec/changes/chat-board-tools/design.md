# Design: The chat beside the task board (slice 0)

Scope: slice 0 of proposal.md only. The board tools (slices 1 to 4) are not designed here.

Base: `main` with the two-step close (`step_out`, `arm`, `disarm_close`, `sync_armed`, `restore_board`, `Memory`, `board.armed`, `CLOSE_HINT`) and the group colours (`Shades`, `Groups`) merged: tile borders and the `#id` in the column are coloured by group, the state is in the chip, and a waiting tile has a thick border. The close key reads `Esc Esc close` in the footer of the column, and `Esc back` in the footer of the tiles. The section "What exists today" describes the code before this change; its `path:line` citations are from 85b6dd92 and have moved, so find them by name.

Terms: "board chat" is the chat `o` opens. "Beside" means the board is open and that chat belongs to it, even when only one of them is drawn.

## 1. What exists today

- The board is drawn over the whole tab body and hides every pane (src/ui/mod.rs:58-67). `App.tasks` holds it, and while it is open the input mode is always `InputMode::Tasks`.
- All chat code acts on the focused pane of the active tab: keys (`on_chat_key`, src/app/chat.rs), paste (src/app.rs, `on_paste`), cursor and status line. So a chat can only be typed in if it is `tab().focus` and the mode is `TERMINAL`.
- `tiling()` is what the renderer, the wheel and link clicks read (src/ui/mod.rs:55, src/app/scroll.rs:89, src/app/links.rs:56). `relayout()` sizes panes from each tab's own tree, not from `tiling()`.
- `open_chat_in(folder, new_tab)` opens a chat in a tab of its own (src/app/chat.rs:136). A chat has no PTY, so a new size only rewraps its text.
- A launch that ends later activates the agent's tab under the board (`launch_with`, src/app/tasks/launch.rs:715), and a saved launch jumps to it (src/app/tasks.rs:1031). Harmless while the board has the keys, dangerous when a chat has them (D8).
- A chat opens on its conversation list, also when there is none saved: `No conversations yet. Press n to start one.` (chat-history, Conversation list). Text typed there is not a message.

## 2. Layout

Wide (body of 102 columns or more), here with the chat in focus:

```text
 1 my-site │ 2 my-site
Supervise · 4 tasks · 2 agents · 1 waiting          │ › split this site into tasks
#2 doing ⎇ Blog models    ┌! waiting  t3 p5───────┐ │
  t3 p5 chat waiting 12s  │ edit models.py        │ │ Here is a plan you can put on
#3 todo Page templates    │                       │ │ the board: ...
  waiting on #2           │ waiting 12s · y / n   │ │
#4 todo Connect blog      └───────────────────────┘ │ This chat cannot read or change
  waiting on #2, #3                                 │ the tasks yet; Ctrl+Space h goes
                                                    │ to the board
1 waiting · Ctrl+Space h board · keys go to the chat│ > █
 CHAT  ~/my-site                                                  ollama › qwen3
```

With the board in focus the status line says `TASKS`, the composer has no cursor and the footer reads `o chat · 4 tasks · 2 agents · ... · a agent · ... · Esc Esc close`. The drawings above and below leave the colours out.

Narrow (below 102), one at a time:

```text
 board has the keys                        chat has the keys
Supervise · 4 tasks · 1 waiting           › split this site into tasks
#2 doing ⎇ Blog models                    Here is a plan you can put ...
  t3 p5 chat waiting 12s
#3 todo Page templates                    > █
o chat · 4 tasks · Esc Esc close          1 waiting · Ctrl+Space h board
 TASKS  ~/my-site                          CHAT  ~/my-site
```

The last body row stays the board's footer in both modes, so the way back and the number of waiting agents are always on screen.

## 3. Decisions

### D1. The key is `o`, named `o chat`

Taken in navigation mode (`on_nav_key`, src/app/tasks.rs:1277): `a b c d h i j k l m n r s v x y R`, `Tab`, `Enter`, `Esc`, `[`, `]`, the arrows and the page keys. `o` is free in both the column and the tiles, and is also free inside the picker, the confirmations and the result line, where it keeps its "unknown key" answer. In a text field it is text.

Rejected: `C` (a slip of Shift from `c`, which offers to remove a worktree), `c` (taken), `t` and `g` (tab and go groups after the prefix), and `Ctrl+Space c` (the prefix does nothing on the board today, modal-input "Prefix key in TASKS").

`o` is refused with `tasks: still reading the tasks` until the board knows its repository. It works while a save, a launch or a worktree is running, because it edits nothing.

### D2. Focus: `o` goes to the chat, `Ctrl+Space h` comes back

- Board to chat: `o`, from the column or the tiles.
- Chat to board: `Ctrl+Space h` (focus left, the key that already moves between panes) or `Ctrl+Space B` and `/tasks` (the board's own entries). With the board open these give it the keys; they never reload it.
- `Esc`, `Ctrl+C`, `Tab`, `y` and `n` keep their meaning in whichever has the keys. In the chat they never reach the board, so they cannot arm or close it. `o` itself disarms a pending close, as any key does.

Who has the keys needs no new state: `InputMode::Tasks` is the board, and anything else while the board is open is the chat. The user sees it in four places: the real cursor (only in a focused composer), the status block (`TASKS`, or `CHAT`: the label of `TERMINAL` over a chat), the footer, which names the way out of the side that has the keys, and the selected row, which is reversed only while the board has them. Colour is never the only sign; the separator takes the mode's accent as today.

The key that moved the focus is not typed on the other side: `hold_exit` already covers a modal view that gives way to TERMINAL (src/app.rs, end of `on_key`), and the same mark drops the rest of the hold of a key that gave the board the keys (the board's own hold window is 100 ms, shorter than the first delay of a repeat).

Rejected: `Tab` (completes and moves in the chat, picks tiles on the board), `Esc` from the chat (it stops a running answer, and one press too many would then reach the board: the bug being fixed), and a click to focus (clicks do not move the focus anywhere today).

A key typed in the chat before its folder is checked is refused with a notice (`tasks: the chat is still opening; type again in a moment`): a chat takes no text until then.

### D3. One board chat per repository, opened by `o` only

`board_chats: HashMap<PathBuf, PaneId>` next to `task_shells` (src/app.rs:1405): repository to pane. `o` shows the live one or opens a new one.

- Folder: the repository whose tasks the board shows (`Board::repo`, src/app/tasks.rs:304), through the normal folder probe, not a task's worktree.
- It is linked to no task, gets no loadout and opens no shell.
- It opens on an empty conversation, not on the list, so the first key typed is text. Its conversation is saved as any other.
- `/cd` in it ends the reuse: it becomes an ordinary chat and the next `o` opens another.
- A chat the user opened by hand, or one of a task, is never taken over: it has its own conversation, its own place in a tab and maybe a loadout.

### D4. It lives in its own tab, and survives the board

The pane is the only leaf of a new tab, opened with `open_chat_in(Some(repo), true)`. `o` makes that tab active, so all the chat code in section 1 works unchanged; the board is drawn over the rest of the body.

Closing the board leaves the chat running in its tab. The user goes back to the pane the board was opened over, as today, and a notice says `tasks: the board chat stays open in tab 2`. The next board opens full width, and `o` brings the same chat back. If the pane the board was opened over is gone, the chat's tab stays active.

If the chat's pane closes (`Ctrl+Space w q`, after its question) the board stays open, takes the keys and the full width, and a notice says so.

Rejected:

- A split in the current tab: it halves the pane under the board, so a running agent or shell gets a new PTY size, and closing the board leaves a split nobody asked for.
- A pane outside every tab: tabs, agent rows, closing and saved layouts all walk the tab trees. It would also vanish with the board.

### D5. One function for the geometry

`tiles::beside(body, chat_has_keys, zoomed) -> Beside { board, chat, separator }`, pure (a board one row high is its footer: `areas` already says so), next to `tiles::areas`:

| Case | Board | Chat |
|---|---|---|
| width >= 102 | the rest, at least 52 | `max(49, width * 2 / 5)` at the right, full height |
| narrow, board has the keys | the whole body | not drawn |
| narrow or zoomed, chat has the keys | its footer row only | the body less that row |

52 is the narrowest board with one tile (column 24 and tile 28, src/core/tasks/tiles.rs:23-27). 49 is the narrowest chat that does not cut a command question (the reason for `SHELL_MIN_COLS`, src/app/tasks/launch.rs:50). 52 + 1 + 49 = 102.

While the board is open, `App::tiling()` returns only the drawn chat and the separator (nothing without a board chat). The renderer, the wheel and link clicks then follow with no other change. The board's own callers of `screen().body` (`turn_page`, `per_page`) take the board's rectangle instead.

### D6. Sizes: no PTY changes because of the layout

`relayout()` takes the chat's rectangle from D5; every other pane keeps the size its tab gives it. So opening, moving the focus, zooming, resizing the terminal across 102 columns and closing only rewrap the chat. One exception, the same as for every new tab today: with a single tab open, the second one makes the tab bar appear and every pane loses one row.

One check at the end of `App::update`, `settle_board_chat`, keeps this true after any event: it drops a chat that closed, closes a board whose chat lost the focus to a key of the user (D7) or moved to another folder, gives the chat the focus back after any other event that took it (D8), and lays out again only when the geometry changed.

### D7. Prefix keys while the chat has the keys

| Keys after `Ctrl+Space` | Result |
|---|---|
| `h`, `B` | the board takes the keys |
| `j`, `k`, `l` | notice: `tasks: only the board is beside this chat; Ctrl+Space h goes there` |
| `w z` | the chat takes the whole body less the footer row; again, or going to the board, undoes it |
| `w v`, `w h`, `w r`, `c`, `t c` | refused: `tasks: close the board first (Ctrl+Space h, then Esc)`; they would act on panes the board hides |
| `w q` | asks as today, then closes the chat only (D4) |
| `t n`, `g b`, `g B`, `b 1`-`9`, a jump from `A` | go there; the board closes with `tasks: the board closed; Ctrl+Space B opens it again` |
| all others | act on the chat as today |

`Tab.zoom` is reused, so the status line already shows `Z`. The prefix on the board itself does not change.

### D8. Agents and late answers never take the keys from the chat

While the user types in the board chat:

- A launch whose worktree or file arrives late opens in its own tab, and the chat's tab is made active again before the update ends. Otherwise the next key would be typed into the agent.
- A saved launch does not jump; the notice says `tasks: #3's agent is open in tab 4`.
- The mode the chat is in (copy, menu, agents panel) is not touched by the tab that opens behind it.
- The offer to clean up a finished task waits until the board has the keys, so no question is shown that `y` would not answer. The footer says `a question waits · Ctrl+Space h board` meanwhile, for a worktree question too; when it does not fit beside the waiting count, the count goes.

Nothing else in a launch, a link or a worktree changes.

### D9. Approvals in the board chat

- It is drawn and the board has the keys: the prompt is visible in the chat, and the footer starts with `the chat asks: o`. `y` and `n` on the board still act only on the picked tile.
- It is not drawn (narrow): it has a normal tile with no task, as a chat opened by hand has, so `waiting` shows in the tile, the header and the footer, and the tile's `y` and `n` follow the existing "shown whole" rule.
- While it is drawn it has no tile: it would be on screen twice. Its workers keep theirs.
- `o` restarts the short delay of a question that has one (`rearm_github_dialog`), as a change of focus does.

### D10. What is said until the tools land

- The board names the key `o chat`, never "manage".
- The chat shows a quiet line over its composer while it is idle: `This chat cannot read or change the tasks yet; Ctrl+Space h goes to the board`, which ends in `Ctrl+Space B opens the board` while it is not beside the board. It is computed (`chat_guidance`, src/app/chat.rs:545), not a transcript line, so it stays on screen and slice 1 removes it by deleting one function. A missing engine or a pending question comes first.
- Both READMEs say the same.

The model is not told: a sentence in the system text needs a per-chat field in every request, for a fact slice 1 removes. The model may still claim it changed a task; the visible line is the answer to that.

### D11. Mouse and paste

- Paste follows the keys: the composer, or the board's field and its notices.
- With the chat in focus the wheel scrolls it and its links open. Over the board nothing happens.
- With the board in focus the wheel is ignored everywhere, as modal-input says today.

### D12. Picker names

`pick_line` (src/core/tasks/launch.rs:580) names row 0 `lazarobox chat` and puts `external: ` before the first external program shown:

```text
80: agent for #1: [lazarobox chat] · external: claude · codex ✗ … · p: none
80: agent for #1: … external: [claude] · codex ✗ … · not masked or approved by laz…
40: #1: [lazarobox chat] … · p:none
40: #1: … external: [claude] … · not maske…
```

The label is part of the window's width, so the options are dropped before it. When the line does not fit with `agent for #1: `, the head becomes `#1: `. From 34 columns the picked row, its group and the loadout marker are whole (`#123: [lazarobox chat] … · p:saved`); below that the row is cut at the right edge as today, and the loadout marker goes first. The rows, their order, the keys and the stored kind (`chat`) do not change.

Rejected: a mark on each program (`claude ↗`), which needs a legend, and two lines, which the footer does not have.

## 4. Later slices

The layout does not block them: the board chat is an ordinary chat with a known pane and repository, which is what a board tool needs to answer. Slice 1 removes D10's line.

## 5. Size

Production lines, estimated:

| Part | Lines |
|---|---|
| Picker names (D12) | 45 |
| Geometry (D5) | 40 |
| `o`, focus, reuse, close, prefix table, settle (D1-D4, D7), new file `src/app/tasks/side.rs` | 145 |
| `app.rs` hooks: `tiling`, `relayout`, `update`, prefix, fields | 30 |
| Guards (D8), tile filter (D9), quiet line (D10), `/cd` | 35 |
| Rendering: board rectangle, separator, cursor, footer, selected row | 55 |
| **Total** | **350** (270-400) |

Two pull requests: picker names (45), which depends on nothing, and the chat beside the board (305, range 240-350), on top of the close fix. If the second passes 400, D7's refusals and D8's guards must stay with it: they are what keeps keys out of the wrong place.

## 6. Risks

| Risk | Mitigation |
|---|---|
| A key typed for the chat reaches an agent or a hidden shell | `settle_board_chat` on every update, D8, and a test that drives each prefix action and each late answer with the chat in focus and asserts no `WritePty` |
| The board closes when the user changes tab from the chat | It is deliberate navigation, the notice names the key, and the board returns to its task |
| 102 columns is wide for a laptop | Narrow mode is complete, not a fallback. The number is one constant to tune after use |
| Spec drift found: task-board "Agent tiles" says unlinked chats have no tile, the code gives them one (`board_tiles`, src/app/tasks.rs:674) | The delta corrects that text |
