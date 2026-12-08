# Modal Input Delta: task board

Delta for `openspec/specs/modal-input/spec.md` and the layer 1 AGENTS delta. Slices S1 (board key, mode) and S3 (input mode, tile answers).

## MODIFIED Requirements

### Requirement: Prefix tree with described key groups
(Previously: the table had no key for a task board.) The binding table MUST gain one root leaf, the task board key (TASKS; see task-board). The letter MUST be fixed in design and MUST NOT collide with an existing root key or with `A` (agents); letter keys keep matching by character case. It MUST have a non-empty description, MAY be left out of the key hint like `n`, `o`, `s`, `T`, `e`, `a` and `A` (the root hint MUST stay at most 80 columns and the pinned list of root hint entries is unchanged), and MUST work from any pane kind: shell, chat in any view. It MUST NEVER write to a PTY. Inside a group, in COPY, RESIZE or a confirmation, the key MUST NOT open the board (a group cancels as for an unmapped key).

#### Scenario: Leaf in the table [auto]
- GIVEN the prefix table
- WHEN it is validated
- THEN the board key exists only at the root with a non-empty description, no duplicate key exists, and the root hint is unchanged and at most 80 columns

#### Scenario: Opens from a shell pane [auto]
- GIVEN PREFIX on a shell pane
- WHEN the board key is pressed
- THEN the mode is TASKS, the board is open and no WritePty is emitted

#### Scenario: Opens from a chat pane [auto]
- GIVEN PREFIX on a chat pane showing the conversation list
- WHEN the board key is pressed
- THEN the board opens and the chat's view, composer and stream are unchanged

#### Scenario: Inside a group nothing opens [auto]
- GIVEN group `w` pending, or COPY, or RESIZE
- WHEN the board key is pressed
- THEN no board opens

## ADDED Requirements

### Requirement: TASKS mode and input mode
`Ctrl+Space` plus the board key (and the chat command `/tasks`, see chat-pane) MUST enter TASKS, a sticky full-view mode like AGENTS: the keys defined by task-board act, every other key is swallowed with a notice (never silently), no key reaches a PTY or a composer except as defined for input mode, and the mode stays TASKS until `Esc` or `Ctrl+C` closes it in navigation mode or `Enter` jumps (jumping closes it). Opening and closing return to TERMINAL.

TASKS has two sub-modes. In navigation mode, `Up`/`Down`/`j`/`k` select, `PageUp`/`PageDown`/`[`/`]` page, `Enter` jumps or opens the picker, `y`/`n` answer a pending approval on the selected tile, the board's task and agent keys act, `i` enters input mode, `Esc`/`Ctrl+C` close. In input mode, every printable key, Backspace, Delete, arrows for the line, Home/End and Enter go to the selected tile's input line only; `Esc` and `Ctrl+C` leave input mode and keep the board open; `y`, `n`, `j`, `k`, `i`, `[` and `]` are text. Prompt lines (title, rename) and confirmations (delete, stop, create worktree, second agent, cleanup) are modal inside TASKS: they take their own keys, and only an unmodified `y` confirms. Repeat is handled like Press for selection, paging and text editing keys and ignored for `Enter`, `y`, `n`, `Esc` and `Ctrl+C`; a Press that is part of a hold MUST act like a Repeat for those keys (see TERMINAL mode), so a held key never jumps, answers, confirms, launches or closes more than once. `Ctrl+Space` in TASKS MUST show a notice saying the board closes with Esc and MUST NOT enter PREFIX. A key whose Press closed the board MUST NOT leak into TERMINAL: while it is held it is dropped. A focus or tab change caused by a jump leaves TASKS; a pane removal while the board is open MUST NOT leave it (rows and tiles are rebuilt).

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
- GIVEN TASKS in navigation mode and Esc pressed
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
- WHEN `Enter` is pressed in navigation mode
- THEN the mode is TERMINAL, the other tab is active and its pane is focused

#### Scenario: Pane removal keeps the mode [auto]
- GIVEN TASKS with a tile
- WHEN its pane closes
- THEN the mode is still TASKS and the selection is valid

### Requirement: Mouse events and the board
Mouse wheel events MUST be ignored in TASKS and MUST NOT change the mode, the selection or the page (see Mouse events by mode).

#### Scenario: Wheel in TASKS [auto]
- GIVEN TASKS
- WHEN a wheel event arrives
- THEN nothing happens and the mode is still TASKS
