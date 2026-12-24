# Agent Launch Specification

## Purpose

Launching an agent for a task from the board: a picker shown every time, a lazarobox chat or a terminal agent, started in the task's worktree, with honest notices about what lazarobox can and cannot protect. Slices: S3 picker (chat), link, jump; S4 terminal agents, `PATH` detection, masking notice, second-agent confirmation. Tags: [auto] = `cargo test`; [manual] = real machine.

Terms: "lazarobox chat" = the built-in chat pane (secret and PII masking, approvals). "Terminal agent" = `claude`, `codex`, `gemini` or `opencode` run as a process in a terminal pane. "Live agent of a task" = an agent linked to the task whose pane is alive.

## Requirements

### Requirement: The picker appears on every launch (S3, S4)
`new agent` on a task (the action row, or the launch key on a task or agent) MUST open a picker every time and MUST NOT remember or default to an earlier choice of agent. The picker MUST list the lazarobox chat first, named `lazarobox chat`, and then each terminal agent under its program name. The terminal agents MUST be marked as external programs with the word `external:` before the first one shown, whichever row is highlighted. On a narrow terminal the other options MUST be dropped before the name of the highlighted one, its `external:` mark, the loadout marker or the start of the no-masking notice; from 34 columns on, the name and the mark MUST be whole. A terminal agent MUST be listed as available only if its program is found on `PATH`; one that is not found MUST be listed as unavailable and choosing it MUST show a notice saying the program is not on `PATH` and launching nothing. `Up`/`Down` select (clamped), `Enter` chooses, `p` cycles the loadout choice when the chat is highlighted (see The picker's loadout choice), `Esc` and `Ctrl+C` cancel with no change. A held `Enter` MUST choose once, and the `Enter` that opened the picker from the board MUST NOT choose in it for 0.8 s nor while it is held. Every other key MUST show a notice. The picker MUST NOT open for a task that does not exist, and MUST NOT open from an empty board (a notice says to create a task first).

#### Scenario: Picker every time [auto]
- GIVEN a task launched twice, choosing the chat the first time
- WHEN `new agent` is pressed the second time
- THEN the picker opens again with no preselected earlier choice

#### Scenario: Lists chat and detected agents [auto]
- GIVEN `claude` and `codex` on `PATH`, `gemini` and `opencode` not
- WHEN the picker opens
- THEN it lists `lazarobox chat` first, then `external:`, then `claude` and `codex` as available and `gemini` and `opencode` as unavailable

#### Scenario: Unavailable program [auto]
- GIVEN `gemini` not on `PATH`
- WHEN `gemini` is chosen
- THEN a notice says it is not on `PATH`, nothing is spawned and the picker stays open

#### Scenario: Cancel [auto]
- GIVEN the picker open
- WHEN `Esc` is pressed
- THEN no worktree, pane or task change results

#### Scenario: Unbound key [auto]
- GIVEN the picker open
- WHEN `x` is pressed
- THEN a notice lists the picker keys

#### Scenario: Held Enter chooses once [auto]
- GIVEN `Enter` held as Presses every 50 ms
- WHEN the first Press chose
- THEN the following Presses launch nothing

#### Scenario: p on a terminal agent [P4, unit]
- GIVEN `claude` highlighted
- WHEN `p` is pressed
- THEN a notice says the loadout is not applied to terminal agents and nothing changes

#### Scenario: Names at 80 columns [auto, snapshot]
- GIVEN an 80-column terminal and the picker just opened
- WHEN it renders
- THEN `[lazarobox chat]` is highlighted and `external: claude` follows it

#### Scenario: An external program at 40 columns [auto]
- GIVEN a 40-column terminal
- WHEN `claude` is highlighted
- THEN the line shows `external: [claude]` and at least the start of the no-masking notice, in 40 columns

#### Scenario: The chat at 40 columns [auto]
- GIVEN a 40-column terminal and task #123 with a saved loadout
- WHEN the chat is highlighted
- THEN the line shows `[lazarobox chat]` whole and `p:saved`, in 40 columns

### Requirement: The picker's loadout choice (P4, P6)
When the lazarobox chat is highlighted in the launch picker, `p` MUST cycle the loadout choice: `none`, the task's `saved` loadout (when it has one), then each named loadout of the user config, then back to `none`. The picker MUST show the choice and a read-only effective-set summary (see agent-loadouts) for it, for example `read, search · 1 connector · 2 files`. The summary and the not-applied notice MUST be cut with `…` before any other picker text and MUST NOT be dropped on small terminals. The choice is not remembered between launches (the picker still opens fresh every time); the default choice is the task's saved loadout, else `none`. A launch with a choice stores it in the task record (see Task-agent link). A named loadout missing from the config MUST refuse the launch (see agent-loadouts).

#### Scenario: Cycle [P4, unit]
- GIVEN a task with a saved loadout and named loadouts `a` and `b`
- WHEN the picker opens and `p` is pressed four times
- THEN the choice starts at `saved` and reads `a`, `b`, `none`, then `saved` again

#### Scenario: No saved loadout [P4, unit]
- GIVEN a task without one and no named loadouts
- WHEN the picker opens and `p` is pressed
- THEN the choice stays `none` and a notice says there is no other loadout

#### Scenario: Summary shown [P4, snap]
- GIVEN the choice `reviewer` (read, search, one connector)
- WHEN the picker renders
- THEN the summary shows the effective set of that choice

#### Scenario: Small terminal keeps the notice [P4, snap]
- GIVEN an 80x10 terminal and a terminal agent highlighted for a task with a loadout
- WHEN the picker renders
- THEN the not-applied notice is present (cut with `…` if needed) and nothing panics

#### Scenario: Summary is cut first [P4, snap]
- GIVEN a long summary in a narrow picker with the not-applied notice
- WHEN rendered
- THEN the summary is cut with `…` and the notice is intact or cut last

#### Scenario: Reuse on relaunch [P4, unit]
- GIVEN a task launched once with `reviewer`
- WHEN a new agent is launched for it
- THEN the picker offers `reviewer` as the saved choice but still opens every time and launches only after `Enter`

### Requirement: Launch in the task worktree (S3, S4)
A launch MUST run in the task's worktree. If the task has none, the launch MUST first create it (with the disk warning, see task-worktrees) and MUST continue only after it exists; a declined or failed creation MUST launch nothing. A lazarobox chat MUST open through the normal chat open path with the worktree as its folder (so the folder probe and the jail apply), and a terminal agent MUST open as a terminal pane with the program, no secrets in its arguments, and the worktree as cwd. If the worktree folder is refused by the jail or is missing, a notice MUST say so and nothing launches; the launch MUST NOT fall back silently to the main checkout. When a lazarobox chat is the first agent of a task's tab, the launch MUST also open a shell pane beside it, with the worktree as cwd and the focus left on the chat; the shell MUST NOT be linked to the task as an agent, MUST NOT use an agent's place and MUST go with the chat if the folder is refused. The shell MUST open only when the tab is at least 100 columns wide, and MUST NOT open when the shell lazarobox opened for the task is still open as a live pane: the new agent then opens beside that shell (a shell the user opened is never adopted). A notice that the chat opened alone MUST NOT be hidden by the task-text notice: one notice says both. Otherwise the chat MUST open alone and a notice MUST say so; the launch MUST NOT fail. A command the chat types there still needs the user's `y` as in any pane, and a loadout without the pane tools still cannot use it. A second agent of the task MUST NOT open another shell. On a successful launch the task MUST move to `doing` if it was `todo`; a task in `review` or `done` MUST keep its state. A failed launch MUST NOT change the task state. Task title and note MUST NOT be passed to the agent as arguments or environment by lazarobox, and MUST NOT be sent to it. A lazarobox chat launched with no loadout MAY have the title and note put, as one delimited, defanged and masked data block, into its empty input line (see agent-loadouts); the user presses Enter to send it, and a terminal agent gets nothing.

#### Scenario: First launch creates the worktree [auto]
- GIVEN a `todo` task with no worktree and the user confirms the disk warning
- WHEN the chat is chosen
- THEN the worktree is created, a chat opens with it as folder and the task is `doing`

#### Scenario: Declined creation launches nothing [auto]
- GIVEN the disk warning shown
- WHEN `n` is pressed
- THEN no pane opens and the task stays `todo`

#### Scenario: Chat uses the jail [auto]
- GIVEN a task worktree the jail refuses
- WHEN the chat is chosen
- THEN a notice says the folder was refused, no chat opens and no fallback to the main checkout happens

#### Scenario: Terminal agent spawn [auto]
- GIVEN `claude` available and a task worktree
- WHEN `claude` is chosen
- THEN a terminal pane spawns `claude` with the worktree as cwd and no task text in its arguments or environment

#### Scenario: Review state is kept [auto]
- GIVEN a `review` task
- WHEN an agent launches
- THEN the task stays `review`

#### Scenario: Failed launch leaves the task [auto]
- GIVEN a spawn that fails
- WHEN the launch runs
- THEN a notice gives a fixed reason and the task state is unchanged

### Requirement: Terminal agents are not masked (S4)
Choosing a terminal agent MUST show, before it starts, a clear notice that lazarobox cannot mask secrets or personal data, and cannot ask for approvals, for what that process sends or does, naming the lazarobox chat as the protected choice. The notice MUST show in the picker when a terminal agent is highlighted AND MUST be shown again on every launch of a terminal agent, never only the first time and never disabled. The launch MUST require the user's `Enter` after the notice is visible. The notice MUST NOT be dropped on small terminals: it MUST be cut with `…` before any other picker text. Tiles of terminal agents MUST be labeled as terminal agents so the user can tell them from chats.

#### Scenario: Notice in the picker [auto, TestBackend + insta]
- GIVEN the picker with `codex` highlighted
- WHEN rendered
- THEN the notice that lazarobox cannot mask what the process sends shows

#### Scenario: Notice on every launch [auto]
- GIVEN two terminal agent launches in one session
- WHEN each is chosen
- THEN the notice shows both times

#### Scenario: No notice for the chat [auto]
- GIVEN the lazarobox chat highlighted
- WHEN rendered
- THEN the no-masking notice does not show

#### Scenario: Small terminal keeps the notice [auto]
- GIVEN an 80x10 terminal and a terminal agent highlighted
- WHEN the picker is rendered
- THEN the notice is present (cut with `…` if needed) and nothing panics

#### Scenario: Tile label [auto]
- GIVEN a terminal agent tile and a chat tile
- WHEN rendered
- THEN the terminal agent tile is labeled as a terminal agent

### Requirement: Second agent needs a confirmation (S4)
When a task already has a live agent, launching another MUST ask a confirmation first, warning that both agents share the same branch and files and can overwrite each other's work. It MUST be confirmed with an unmodified `y`; any other key cancels with a notice. It MUST apply to every combination (chat after chat, chat after terminal agent, and so on), and it MUST NOT apply to a task whose earlier agents all ended (an ended terminal agent's pane that is still open does not count as live) or to a task with no live agent after a restart. The confirmation comes after the picker choice and before any spawn or open. A held `y` MUST act once. A launch cancelled here MUST change nothing.

#### Scenario: Confirmation with the warning [auto, TestBackend + insta]
- GIVEN a task with one live chat agent
- WHEN a terminal agent is chosen
- THEN the confirmation warns both agents share the branch and files and asks for `y`

#### Scenario: Confirmed [auto]
- GIVEN the confirmation shown
- WHEN `y` is pressed
- THEN the second agent launches in the same worktree and no second worktree is created

#### Scenario: Declined [auto]
- GIVEN the confirmation shown
- WHEN `n` is pressed
- THEN nothing launches and a notice says the launch was cancelled

#### Scenario: No live agent [auto]
- GIVEN a task whose only earlier agent ended
- WHEN an agent is chosen
- THEN no confirmation shows

#### Scenario: Held y confirms once [auto]
- GIVEN `y` held as Presses every 50 ms
- WHEN the first Press confirmed
- THEN the next Presses confirm nothing else

### Requirement: The pane of an ended terminal agent stays
When the program of a task's terminal agent pane ends (exit code 0, another code, killed, or no status known), the pane MUST stay open where it is, in its tab and split, with its screen and scrollback, and only the user closes it, with the key that closes any pane (`Ctrl+Space w q`, which asks `Close pane? (y/n)` as for any pane, or the quit question when it is the only pane). Focus MUST NOT move when an agent ends. The pane MUST show a mark on a row of its own right below the last text, also when the program left the alternate screen, a colour or a scroll region on: `[claude finished (exit code 0)]`, without the parenthesis when the status is not known, `[claude was killed (Terminated)]` when a signal killed it (the signal's name, as the system gives it), or `[claude stopped from the board]` when it was stopped from the board (the process is killed and the pane stays too). A notice MUST say the same when the agent ends (`Ctrl+Space w q closes this pane · claude finished (exit code 0)`, or `tasks: claude finished (exit code 0); its pane stays open` when another pane has the focus, because the keys act on the focused one). The mark is never the only sign: it is text, and the tile of the board says done, failed or cancelled as before. Output the process prints after the mark MUST NOT be drawn. A key, a paste or the prefix literal typed in the pane MUST NOT be written to it and MUST show one notice naming the keys that close it (`Ctrl+Space w q closes this pane · claude finished, nothing runs here`, or `... claude was killed, nothing runs here` for a program a signal killed); copy mode, scrolling and search keep working. The pane MUST keep a record of what ran (the program, its exit status when one was reported, whether it was stopped, and its task), set when the agent is spawned, so the pane is kept also when its task was deleted or its link trimmed. When the mark is written the mouse modes, focus reports, bracketed paste and the alternate screen the program left on MUST be reset (a half-written escape is cancelled first); the last frame of a full-screen program stays visible on the main screen and the wheel scrolls the history. Nothing is ever written to the pane: not a focus report, not a command from `run_in_pane` or `Prefix e` (an ended pane is never offered as the target, and typing a command into it is refused with `Pane N has ended; nothing was written`). `list_panes` lists the pane as `pane N (ended)`. The app MUST NOT treat the pane as running: it is not named by the quit prompt, it does not count as a live agent (no confirmation to launch again, `x` says there is no live agent), and it does not hold back removing the task's worktree. Launching the task again opens the new agent in its own tab and leaves the old pane open. Enter on the task or its tile jumps to the pane while it is open. Closing the last open shell never quits while a kept pane is open. A kept pane keeps the memory of any pane: its screen and at most 10,000 rows of scrollback; nothing is added.

#### Scenario: Every end keeps the pane [auto]
- GIVEN a terminal agent in its own tab
- WHEN its process ends with code 0, with code 2, with code 130 or with no status
- THEN its pane is still open and shows `[claude finished (exit code N)]` (or `[claude finished]`) on the row below its last text

#### Scenario: The mark stands over leftovers [auto]
- GIVEN an agent that left the alternate screen, a colour and a scroll region on
- WHEN its process ends
- THEN the mark is on its own row below the last text, uncoloured; on a full screen the screen scrolls one row

#### Scenario: Focus and layout stay [auto]
- GIVEN an agent pane in a split, or in a tab that is not shown
- WHEN its process ends
- THEN the panes and the focus are as they were

#### Scenario: Typing in it is said [auto]
- GIVEN the kept pane focused
- WHEN a key or a paste arrives
- THEN no WritePty is emitted and the notice names `Ctrl+Space w q`

#### Scenario: Stopped from the board [auto]
- GIVEN a running terminal agent, even the last pane of the app
- WHEN it is stopped from the board and confirmed
- THEN the process is killed, the pane stays with `[claude stopped from the board]` and the tile says cancelled

#### Scenario: Launching again [auto]
- GIVEN a task whose agent ended and whose pane is open
- WHEN another agent is launched for it
- THEN no confirmation shows, the new agent opens in its own tab and the old pane stays

### Requirement: Task-agent link and what is stored (S3)
The link from a task to its agents MUST be an in-memory map from task id to layer 1 agent keys (and, for terminal agents, their pane). Only the agent kind (`chat`, `claude`, `codex`, `gemini`, `opencode`), the launch time and, for a chat, the loadout reference (the name of a named loadout, or the task's inline names and caps; see agent-loadouts) MAY be stored per launch in the task record; no pane id, prompt, output, transcript, tool argument, secret, file content or path other than the task's own worktree and the loadout's repo-relative context paths MUST be stored. After a restart a task MUST show `no live agent`. When a linked pane closes the link MUST be dropped on the next rebuild. The board MUST read states from layer 1 (state and clock) and MUST NOT keep a second copy of chat state. A pane MUST belong to at most one task.

#### Scenario: Link follows launch [auto]
- GIVEN a chat launched for task 3
- WHEN the board is built
- THEN the chat agent shows under task 3 and has a tile

#### Scenario: Kind, time and loadout reference are stored [P1, unit]
- GIVEN a chat launched for a task with loadout `reviewer`
- WHEN the store is read
- THEN the launch record holds the kind, the time and the reference `reviewer` and nothing else about the agent

#### Scenario: Terminal launch stores no loadout [P4, unit]
- GIVEN a terminal agent launched for a task with a loadout
- WHEN the store is read
- THEN the launch record holds the kind and the time only

#### Scenario: Link dropped on close [auto]
- GIVEN a linked pane that closes
- WHEN the board is rebuilt
- THEN the agent row is gone from the task and the totals drop

#### Scenario: One task per pane [auto]
- GIVEN a pane already linked to task 3
- WHEN a link to task 4 is requested for the same pane
- THEN the second link is refused

#### Scenario: Restart [auto]
- GIVEN a store with launch records and a fresh process
- WHEN the board opens
- THEN no agent row shows and each task says `no live agent`

### Requirement: Jump to a task's agent (S3)
Jump from the board (`g`, or `Enter` on a terminal agent) follows the board's agent management rules (see task-board): it activates the tab, focuses the pane and closes the board; a vanished pane shows a notice and keeps the board open. A terminal agent's jump MUST focus its terminal pane.

#### Scenario: Jump to a terminal agent [auto]
- GIVEN a terminal agent tile in tab 2
- WHEN `Enter` is pressed on it
- THEN tab 2 is active, the terminal pane is focused and the board closes

#### Scenario: Vanished pane [auto]
- GIVEN a linked pane closed since the last redraw
- WHEN `Enter` or `g` is pressed on its row
- THEN a notice says the agent is gone and the board stays open

### Requirement: A launched chat opens beside the board
When a launch made from the board is recorded, the new lazarobox chat MUST be drawn beside the board with the keys left on the board, and the board MUST stay open. When a chat beside has the keys, or the board has a field or a question open, the panel MUST NOT change and a notice MUST name the tab of the new agent. In a narrow terminal the board stays and a notice names `Enter`. A terminal agent MUST be shown in its own tab, and the board closes; a key still held from the board MUST NOT be typed into it, as long as its repeats come within 500 ms of each other and of the key. A first repeat that comes later than that, once the tab is open, counts as a new key and can still be typed. A chat that gets the task text in its input line MUST show its conversation, not its conversation list, so that `Enter` on the task and then `Enter` in the chat send it, and a notice MUST say those keys.

#### Scenario: On the board with the agent beside [auto]
- GIVEN 165 columns and a launch approved with `y`
- WHEN the save that marks the task arrives
- THEN the board is open with the keys and the new chat is in the panel

#### Scenario: Typing to another agent [auto]
- GIVEN the chat of #1 beside with the keys and a launch of #3 that ends
- WHEN the save arrives
- THEN #1 is still beside with the keys and the notice names #3 and its tab

#### Scenario: A held key and the tab of a terminal agent [auto]
- GIVEN `y` or `Enter` kept down on the board since it launched a terminal agent, its first repeat at most 500 ms later or before the tab opens
- WHEN its tab opens
- THEN the repeats are not sent to the program, and the same key pressed after it is let go is

### Requirement: Launching a blocked task needs a confirmation (D2)
When the task is blocked (see task-dependencies, including `blocked · cycle`), launching an agent MUST ask a confirmation after the picker choice and before the disk warning, the second-agent confirmation, any worktree creation or any spawn. The text MUST name the blockers by id with their `(deleted)` or `(closed)` suffixes (ids only, never titles) and ask for `y`. Only an unmodified lowercase `y` confirms; any other key cancels with a notice and changes nothing. A held `y` MUST act once and never decide the confirmation by repeating. The confirmation MUST apply to the chat and to every terminal agent, and MUST NOT apply to a task that is not blocked. Confirming MUST only continue the normal launch; it MUST NOT change any edge or state beyond what a launch does. The worktree question that this `y` leads to MUST take no key for 0.8 s but `Esc` and `Ctrl+C`; each key it did not take MUST start that time again and say `Prompt just opened: answer again in a moment`, so that the same `y` kept down never makes the worktree. A worktree question opened with no such `y` keeps its rules. In a repo with no commit the first-commit question comes instead (see task-board): it and the worktree question after that commit wait their 0.8 s once, and a key pressed too soon does not start it again.

#### Scenario: Blocked launch asks [D2 · auto, app test]
- GIVEN task 7 in `todo` waiting on 5 (`doing`) and the chat chosen in the picker
- WHEN the choice is made
- THEN a confirmation naming `#5` shows and no worktree, pane or state change happens yet

#### Scenario: y continues the launch [D2 · auto, app test]
- GIVEN the confirmation shown
- WHEN `y` is pressed
- THEN the normal launch continues (disk warning, worktree, chat) and task 7 becomes `doing`

#### Scenario: Any other key cancels [D2 · auto, app test]
- GIVEN the confirmation shown
- WHEN `n`, `Y`, `Enter` and `Esc` are each pressed in separate runs
- THEN each cancels with a notice and nothing launches, no worktree is created and the task stays `todo`

#### Scenario: A held key never decides [D2 · auto, app test]
- GIVEN `Enter` held as Presses every 50 ms that chose the picker entry, and then `y` held as Presses every 50 ms
- WHEN the held `Enter` opened the confirmation and the held `y` follows
- THEN the Enter repeats did not confirm, the first `y` Press confirmed and the next Presses confirm nothing else

#### Scenario: A held y and the worktree question [D2 · auto, app test]
- GIVEN a blocked task with no worktree
- WHEN `y` is kept down on the confirmation, its first repeat 250, 400 or 600 ms later
- THEN the worktree question stays open, says to answer again in a moment and no worktree is made
- AND after the key is let go for 0.8 s one `y` makes it

#### Scenario: Not blocked, no confirmation [D2 · auto, app test]
- GIVEN a `todo` task whose blockers are all `done`, and a `doing` task with an unfinished blocker
- WHEN an agent is chosen for each
- THEN no blocked confirmation shows

#### Scenario: Terminal agent too [D2 · auto, app test]
- GIVEN a blocked task and `claude` available
- WHEN `claude` is chosen
- THEN the blocked confirmation shows before the no-masking notice flow continues

#### Scenario: Order with the second-agent confirmation [D2 · auto, app test]
- GIVEN a blocked task that already has a live agent
- WHEN an agent is chosen
- THEN the blocked confirmation comes first and the second-agent confirmation after it

#### Scenario: Cycle counts as blocked [D2 · auto, app test]
- GIVEN a task shown as `blocked · cycle`
- WHEN an agent is chosen
- THEN the blocked confirmation shows, naming the ids on the cycle

#### Scenario: Confirmation holds no titles [D2 · auto, app test]
- GIVEN a blocker titled `secret-token`
- WHEN the confirmation is built
- THEN its text does not contain `secret-token`

### Requirement: A result handed to a terminal agent only prefills the input line (D4)
For a terminal agent, the handoff key (see task-results) MUST only place the wrapped result text in the selected tile's input line. It MUST NOT write to the PTY, MUST NOT press Enter for the user, and the text MUST contain no line break, carriage return or control character, so nothing can run until the user presses Enter in input mode. Every handoff to a terminal agent MUST show the notice that lazarobox cannot mask what a terminal agent sends and that the result is in the input line, each time, never only the first time and never disabled. The handoff key acts on the board, where the line is closed, so it never meets text already in the line. The prefilled text MUST NOT be stored if it is not sent. The user's Enter then writes the line to the PTY as typing in the pane would (see task-board).

#### Scenario: Prefill only [D4 · auto, app test]
- GIVEN a terminal agent tile with an empty input line and a source result
- WHEN the handoff key is pressed
- THEN the input line holds the wrapped text, no WritePty is emitted and the cannot-mask notice shows

#### Scenario: No line breaks [D4 · auto, unit]
- GIVEN a result whose note and subjects held line breaks and control characters
- WHEN the terminal text is built
- THEN it is a single line with no `\n`, `\r` or control character

#### Scenario: The user sends it [D4 · auto, app test]
- GIVEN the prefilled line in input mode
- WHEN the user presses Enter
- THEN the line is written to that pane's PTY only, as typing would

#### Scenario: Notice every time [D4 · auto, app test]
- GIVEN two handoffs to terminal agents in one session
- WHEN each is made
- THEN the cannot-mask notice shows both times

#### Scenario: Unsent prefill is not stored [D4 · auto, app test]
- GIVEN a prefilled line left unsent and the board closed
- WHEN the store and logs are read
- THEN the text is in no file and no log

#### Scenario: Tail and notice stay clean [D4 · auto, app test]
- GIVEN a result holding `secret-token`
- WHEN the handoff is made to a terminal tile
- THEN no notice contains `secret-token`

#### Scenario: Live check on a real terminal agent [D4 · manual]
- GIVEN the real binary in an isolated home and a terminal agent tile
- WHEN the handoff key is pressed
- THEN the line is prefilled, nothing reaches the agent until Enter, and the notice shows

### Requirement: Terminal agents get no task text at spawn (D4)
A terminal agent MUST be started with no result text, no task title or note and no dependency data, in its arguments, environment, stdin or first write to its PTY. Results MUST reach a terminal agent only through the explicit prefill above. This holds with or without blockers and results on the task.

#### Scenario: Spawn carries nothing [D4 · auto, app test]
- GIVEN task 7 with a blocker that has a result, and `claude` chosen
- WHEN the agent spawns
- THEN its arguments and environment hold no result, title, note or blocker text and no bytes are written to the PTY at spawn

#### Scenario: Unblocking writes nothing [D4 · auto, app test]
- GIVEN a live terminal agent on task 7 and its blocker 5 marked done
- WHEN 7 is unblocked
- THEN no WritePty is emitted
