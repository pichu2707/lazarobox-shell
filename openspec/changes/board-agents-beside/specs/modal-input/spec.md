# Delta for Modal Input

## Base of this delta

This delta targets `openspec/specs/modal-input/spec.md`, with slice 0 of `chat-board-tools` in it.

## ADDED Requirements

### Requirement: The next agent after the prefix
`Ctrl+Space` then `p` MUST be a root leaf of the prefix table, left out of the hint, that goes to the next agent that needs the user while the board is open and the chat beside it has the keys (see task-board). The rest of the hold of that `p` MUST NOT be typed in the chat that arrives. With no board open it MUST change nothing and show a notice that names `Ctrl+Space B`.

#### Scenario: With no board [auto]
- GIVEN a shell pane focused and the board closed
- WHEN `Ctrl+Space` `p` is pressed
- THEN no WritePty is emitted, the mode is TERMINAL and the notice names `Ctrl+Space B`

#### Scenario: A plain p is text [auto]
- GIVEN a chat beside the board with the keys and nothing pending
- WHEN `p` is pressed
- THEN the composer holds `p`

## MODIFIED Requirements

### Requirement: TASKS mode and input mode
`Ctrl+Space` plus the board key (and the chat command `/tasks`, see chat-pane) MUST enter TASKS, a sticky full-view mode like AGENTS: the keys defined by task-board act, every other key is swallowed with a notice (never silently), no key reaches a PTY or a composer except as defined for input mode, and the mode stays TASKS until `Esc` or `Ctrl+C` closes it in navigation mode (the second press in the column, see task-board), `g` jumps (jumping closes it), or `Enter`, `p` or `o` gives the keys to a chat beside the board. With a chat beside that has the keys the mode is TERMINAL and the board stays open; every mode entered from there returns to the chat, and `Ctrl+Space h`, `Ctrl+Space B` or `/tasks` returns to TASKS. Opening and closing return to TERMINAL.

TASKS has two sub-modes. In navigation mode, `Up`/`Down`/`j`/`k` select, `PageUp`/`PageDown`/`[`/`]` page, `Enter` opens the agent beside or the launch question, `g` goes to its tab, `p` goes to the next agent that needs the user, `y`/`n` answer a pending approval on the selected tile, the board's task and agent keys act, `i` enters input mode, `o` goes to the board chat, `Esc`/`Ctrl+C` go back one level and then close. In input mode, every printable key, Backspace, Delete, arrows for the line, Home/End and Enter go to the selected tile's input line only; `Esc` and `Ctrl+C` leave input mode and keep the board open; `y`, `n`, `j`, `k`, `i`, `[` and `]` are text. Prompt lines (title, rename) and confirmations (delete, stop, create worktree, launch, cleanup) are modal inside TASKS: they take their own keys, and only an unmodified `y` confirms. Repeat is handled like Press for selection, paging and text editing keys and ignored for `Enter`, `g`, `p`, `y`, `n`, `Esc` and `Ctrl+C`; a Press that is part of a hold MUST act like a Repeat for those keys (see TERMINAL mode), so a held key never jumps, answers, confirms, launches or closes more than once. `Ctrl+Space` in TASKS MUST show a notice saying the board closes with Esc and MUST NOT enter PREFIX. A key whose Press closed the board or went to a chat beside MUST NOT leak into TERMINAL: while it is held it is dropped. A focus or tab change caused by a jump leaves TASKS; a pane removal while the board is open MUST NOT leave it (rows and tiles are rebuilt).

A paste in navigation mode MUST be dropped with a notice. A paste in input mode MUST be inserted into the input line as text, with control characters and escape sequences removed and newlines never submitting; it MUST NOT reach a PTY until Enter sends the line. A paste in a prompt line is inserted as text, sanitized and cut at the field limit.

#### Scenario: Enter TASKS [auto]
- GIVEN PREFIX
- WHEN the board key is pressed
- THEN the mode is TASKS in navigation mode and no WritePty is emitted

#### Scenario: Keys do not reach a PTY or composer [auto]
- GIVEN TASKS over a chat pane with composer `draft` next to a shell pane
- WHEN `x`, Tab, Backspace and Ctrl+X are pressed in navigation mode
- THEN no WritePty is emitted, the composer holds `draft` and each key shows a notice

#### Scenario: Input mode keeps text off other panes [auto]
- GIVEN input mode on a tile with composer `draft` in another chat
- WHEN `hello` is typed
- THEN only the tile's input line changes and the other composer holds `draft`

#### Scenario: Letters are text in input mode [auto]
- GIVEN input mode on a waiting tile
- WHEN `y` and `n` are typed
- THEN they are text and no approval is answered

#### Scenario: Esc leaves input mode only [auto]
- GIVEN input mode
- WHEN `Esc` is pressed
- THEN the mode is navigation mode in TASKS and the board is still open

#### Scenario: Esc in navigation closes and does not leak [auto]
- GIVEN TASKS in navigation mode and Esc pressed twice in the column
- WHEN Repeat events of Esc arrive in TERMINAL
- THEN no WritePty is emitted and a deliberate Press after 600 ms is passed through

#### Scenario: Repeat rules [auto]
- GIVEN TASKS with three rows
- WHEN a Repeat for `Down` arrives, then Repeats for `Enter`, `y`, `n` and Esc
- THEN the selection moves once for `Down` and nothing else changes

#### Scenario: Held key acts once [auto]
- GIVEN a confirmation open and `y` held as Presses every 50 ms
- WHEN the first Press confirmed
- THEN the next Presses confirm nothing else

#### Scenario: Prefix key in TASKS [auto]
- GIVEN TASKS
- WHEN `Ctrl+Space` is pressed
- THEN the mode stays TASKS, a notice says Esc closes the board and no WritePty is emitted

#### Scenario: Paste in navigation mode [auto]
- GIVEN TASKS in navigation mode
- WHEN a paste arrives
- THEN no WritePty is emitted, no composer changes and a notice says paste goes to a tile's input line

#### Scenario: Paste in input mode is sanitized [auto]
- GIVEN input mode and a paste holding a newline and an escape sequence
- WHEN it arrives
- THEN the line holds the text with the control characters removed, nothing is sent and no WritePty is emitted

#### Scenario: Jump leaves TASKS [auto]
- GIVEN TASKS and a tile of a chat in another tab
- WHEN `g` is pressed in navigation mode
- THEN the mode is TERMINAL, the other tab is active and its pane is focused

#### Scenario: Pane removal keeps the mode [auto]
- GIVEN TASKS with a tile
- WHEN its pane closes
- THEN the mode is still TASKS and the selection is valid

#### Scenario: A held key types nothing [auto]
- GIVEN TASKS in navigation mode and `o`, `p` or `Enter` held as Presses every 50 ms
- WHEN the first Press gave the keys to a chat beside
- THEN the composer stays empty

#### Scenario: A mode opened from the board chat returns to it [auto]
- GIVEN the board chat with the keys
- WHEN the config menu is opened and closed
- THEN the mode is TERMINAL, the chat has the keys and the board is still open

### Requirement: Prefix tree with described key groups
After the prefix, the key table MUST be a tree: leaf bindings and groups `w` (labelled `WINDOW`), `t` (`TAB`), `g` (`GO`), `b` (`BUFFER`). Every binding AND every group MUST have a non-empty description, every group a non-empty label, and a group MUST NOT contain duplicate keys. The table is the single source of truth for dispatch, for the key hint (see statusline) and for the future command viewer. Letter keys are matched by character case: the SHIFT modifier MUST be ignored for character keys (terminals report `B` with or without SHIFT), while Ctrl chords match exactly. Bindings:

| Keys | Action |
|---|---|
| `h` `j` `k` `l` | focus left/down/up/right |
| `w v` / `w h` | split right / below |
| `w q` | close pane (confirm) |
| `w r` | enter RESIZE |
| `w z` | zoom toggle |
| `t n` / `t c` | new tab / close tab (confirm) |
| `g b` / `g B` | next / previous tab |
| `b 1`..`b 9` | go to tab N |
| `?` | reserved, no effect |
| `[` | enter COPY |
| `m` | open the config menu (enter MENU) |
| `c` | open a chat pane (split right) |
| `n` | save a note of the chat (see Save-note prefix key) |
| `o` | expand or collapse the memory block (see Memory keys) |
| `s` | the end-of-conversation summary (see Memory keys) |
| `T` | edit the tags of the conversation (see Chat pane input) |
| `e` | run the last shell code block of the chat in a pane (confirm; see pane-commands) |
| `u` | list the links the focused pane shows (LINKS; see below) |
| `a` | cycle the chat's approval mode `ask`, `auto`, `run` (see agent-tools) |
| `A` | open the agent overview (AGENTS; see agent-overview) |
| `p` | with the task board open, the next agent that needs the user (see task-board) |
| `q` | quit (confirm) |
| Ctrl+Space | send the prefix key itself: a NUL byte (0x00) to the focused shell pane (see Prefix key) |

`n`, `o`, `s`, `T`, `e` and `a` are root leaves left out of the key hint (the root hint is already 79 columns wide); on a pane that is not a chat they only show a notice.

`A` is the capital letter: lowercase `a` stays the approval-mode cycle. Letter keys keep matching by character case, so `A` (with or without SHIFT, as for `B` and `T`) opens the overview and `a` never does. `A` is a root leaf of the prefix table with a non-empty description, left out of the key hint like `n`, `o`, `s`, `T`, `e` and `a` (the root hint is full and MUST stay at most 80 columns; the pinned list of root hint entries is unchanged). It works from any pane kind: shell, chat in any view. It MUST NEVER write to a PTY. Inside a group, in COPY, RESIZE or a confirmation, `A` MUST NOT open the overview (a group cancels as for an unmapped key).

The task board key is the capital `B` (`Ctrl+Space` then `B`, see task-board), a root leaf with a non-empty description, left out of the key hint like `A`. It is distinct from the root group `b` (BUFFER) because letter keys match by character case; the lowercase `b` group is unchanged. It works from any pane kind, MUST NEVER write to a PTY, and inside a group, in COPY, RESIZE or a confirmation it MUST NOT open the board (a group cancels as for an unmapped key).

#### Scenario: B opens the board from a shell pane [auto]
- GIVEN PREFIX on a shell pane
- WHEN `B` is pressed
- THEN the mode is TASKS, the board is open and no WritePty is emitted

#### Scenario: Lowercase b still opens the buffer group [auto]
- GIVEN PREFIX on a shell pane
- WHEN `b` is pressed
- THEN the BUFFER group is pending and the board does not open

The root of the prefix tree also contains the leaf bindings `m` with description `menu`, entering MENU, and `c` with description `chat`, opening a chat pane; the root key hint therefore includes `m menu` and `c chat`, in that table order, before `q quit`. The pinned list of root hint entries changes from `w t g b [ m q` to `w t g b [ m c q`.

#### Scenario: Table integrity
- GIVEN the prefix table
- WHEN it is validated
- THEN every binding and group has a non-empty description and no group has duplicate keys

#### Scenario: Group opens
- GIVEN PREFIX
- WHEN `w` is pressed
- THEN a group-pending state for `w` is entered, no WritePty is emitted, and its child keys with descriptions are available to render

#### Scenario: Binding in a group
- GIVEN group `w` pending
- WHEN `v` is pressed
- THEN a split-right action is dispatched and mode is TERMINAL

#### Scenario: Shift on `g B`
- GIVEN group `g` pending
- WHEN `B` is pressed, once with the SHIFT modifier and once without
- THEN both select the previous tab

#### Scenario: Focus follows the new pane
- GIVEN one pane
- WHEN `w v` is pressed
- THEN the new pane is focused and mode is TERMINAL

#### Scenario: Focus keys
- GIVEN PREFIX
- WHEN `h` is pressed
- THEN focus moves left and mode is TERMINAL

#### Scenario: Reserved `?`
- GIVEN PREFIX
- WHEN `?` is pressed
- THEN mode is TERMINAL, no effect is emitted and nothing is written to the PTY

#### Scenario: `m` is in the table [auto]
- GIVEN the prefix table
- WHEN it is validated
- THEN `m` exists at the root with a non-empty description, and the table integrity rules still hold

#### Scenario: `c` is in the table [auto]
- GIVEN the prefix table
- WHEN it is validated
- THEN `c` exists at the root with the description `chat`, appears after `m` and before `q`, and the table integrity rules still hold

#### Scenario: `c` opens a chat [auto]
- GIVEN PREFIX
- WHEN `c` is pressed
- THEN a chat pane is opened as a right split (see chat-pane), mode is TERMINAL and no WritePty is emitted

#### Scenario: `c` inside a group or in another mode does nothing special [auto]
- GIVEN group `w` pending, or COPY, or RESIZE
- WHEN `c` is pressed
- THEN no chat is opened (the group cancels as for an unmapped key)

#### Scenario: Capital A leaf in the table [auto]
- GIVEN the prefix table
- WHEN it is validated
- THEN `A` exists only at the root with a non-empty description, no duplicate key exists (`a` and `A` are distinct) and the root hint is unchanged and at most 80 columns

#### Scenario: A opens the overview from a shell pane [auto]
- GIVEN PREFIX on a shell pane
- WHEN `A` is pressed (with and without SHIFT)
- THEN the mode is AGENTS, the overview is open and no WritePty is emitted

#### Scenario: A opens the overview from a chat pane [auto]
- GIVEN PREFIX on a chat pane showing the conversation list
- WHEN `A` is pressed
- THEN the overview opens and the chat's view, composer and stream are unchanged

#### Scenario: Lowercase a still cycles the approval mode [auto]
- GIVEN PREFIX on a chat pane in `ask`
- WHEN `a` is pressed
- THEN the approval mode is `auto` and no overview opens

#### Scenario: A inside a group does nothing special [auto]
- GIVEN group `w` pending, or COPY, or RESIZE
- WHEN `A` is pressed
- THEN no overview opens (the group cancels as for an unmapped key)
