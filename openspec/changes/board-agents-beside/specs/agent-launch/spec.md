# Delta for Agent Launch

## Base of this delta

This delta targets `openspec/specs/agent-launch/spec.md`, with the picker names of `chat-board-tools` in it. It replaces slice 4 of that change.

## ADDED Requirements

### Requirement: One launch question that shows everything it approves
The launch question MUST be drawn in the panel beside the board (in a narrow terminal, over the board and above its footer), with the keys on the board. It MUST show, before the text: the task and its project; the agent; the loadout; the worktree to be created, with the count and size of those there are, or the existing one; that the task waits, naming the blockers by id; that another live agent works in the same folder and both can overwrite each other's work; and the engine, saying so when it is in the cloud. Then it MUST show the first message, exactly as it will be sent, or why there is none.

Only an unmodified `y` that is not part of a hold MUST launch, and it approves everything shown: the launch MUST ask nothing after it. `y` MUST be refused with a notice, and nothing started, when the last frame did not draw every row above the text whole, or while the text is being prepared. `Enter` MUST NOT launch and its notice MUST name `y`. `f` MUST switch between the base of the repository and the blocker's branch when there is one to build on, and is any other key when there is none. `Esc` and `Ctrl+C` cancel with no change.

#### Scenario: Two keys [auto]
- GIVEN a `todo` task with no worktree selected, an engine ready and no loadout
- WHEN `a` and `y` are pressed
- THEN one worktree is created, one chat opens in it, the task is `doing`, and no other question shows

#### Scenario: Everything at once [auto, snapshot]
- GIVEN a task that waits on #2 and has a live agent
- WHEN the question opens
- THEN it shows `waits on #2` and the shared-folder warning above the text, and one `y` launches

#### Scenario: Not whole [auto]
- GIVEN a terminal so small that the warning is cut
- WHEN `y` is pressed
- THEN nothing starts and a notice says to enlarge the terminal

#### Scenario: Enter twice [auto]
- GIVEN a task with no agent
- WHEN `Enter` is pressed twice, and then held
- THEN the question is open, nothing has started and the notice names `y`

#### Scenario: A failed worktree [auto]
- GIVEN the question approved and git refusing the worktree
- WHEN the answer arrives
- THEN no chat opens, nothing is sent then or later, and the notice says why

### Requirement: The launch sends the first message it showed
For a lazarobox chat with no loadout, the `y` of the launch MUST also send the task text (see agent-loadouts) as the first message of the chat, through the chat's own send, when its folder is accepted. It MUST send exactly the string the question drew, and only if the question drew it whole: every row of it, in one piece or scrolled without a gap at one width. `t` MUST switch between sending the text and leaving it in the input line.

The text MUST stay unsent in the input line, the chat MUST open all the same and a notice MUST say why, when it was not shown whole, when the engine is missing, refused by the local-only rule or still being looked for, when the engine of the chat is not the one the question named, or when the chat's send refuses it. With a loadout, the note and files MUST stay unsent. A terminal agent MUST get no first message. If the title, the note or the loadout of the task is not what the question showed when the file is read again, nothing MUST open and a notice MUST say it changed. A refused folder MUST send nothing. The launch record MUST hold nothing about the text.

While a launched chat has its text unsent, its row in the task column MUST say `text not sent`.

#### Scenario: Sent as shown [auto]
- GIVEN a task whose note holds a token that is masked, and a ready local engine
- WHEN it is launched with `y` and its folder is accepted
- THEN one ChatSend holds the drawn text with the mask, the composer is empty and the chat shows the conversation

#### Scenario: Not shown whole [auto]
- GIVEN a text longer than the panel
- WHEN `y` is pressed without scrolling, and in another run after `PageDown` to its end
- THEN the first leaves the text in the input line with a notice and emits no ChatSend, and the second sends it

#### Scenario: Another engine [auto]
- GIVEN the question naming a cloud engine and a local-only rule on the worktree's folder
- WHEN the chat opens
- THEN no ChatSend is emitted, the text is in the input line and the notice says the engine is not the one shown

#### Scenario: The file changed [auto]
- GIVEN the note of the task edited on disk while the question is open
- WHEN `y` is pressed
- THEN no pane opens and the notice says the task changed on disk

#### Scenario: A terminal agent [auto]
- GIVEN `claude` chosen
- WHEN `y` is pressed
- THEN `claude` starts and no task text is in its arguments, its environment or a WritePty

#### Scenario: Left unsent by choice [auto]
- GIVEN `t` pressed on the question
- WHEN `y` is pressed
- THEN the chat opens with the text in its input line and nothing is sent

### Requirement: A launched chat opens beside the board
When a launch made from the board is recorded, the new lazarobox chat MUST be drawn beside the board with the keys left on the board, and the board MUST stay open. When a chat beside has the keys, or the board has a field or a question open, the panel MUST NOT change and a notice MUST name the tab of the new agent. In a narrow terminal the board stays and a notice names `Enter`. A terminal agent MUST be shown in its own tab, and the board closes.

#### Scenario: On the board with the agent beside [auto]
- GIVEN 165 columns and a launch approved with `y`
- WHEN the save that marks the task arrives
- THEN the board is open with the keys and the new chat is in the panel

#### Scenario: Typing to another agent [auto]
- GIVEN the chat of #1 beside with the keys and a launch of #3 that ends
- WHEN the save arrives
- THEN #1 is still beside with the keys and the notice names #3 and its tab

## MODIFIED Requirements

### Requirement: The picker appears on every launch (S3, S4)
`new agent` on a task (the action row, or the launch key on a task or agent) MUST open the launch question, with its picker of agents, every time and MUST NOT remember or default to an earlier choice of agent. The picker MUST list the lazarobox chat first, named `lazarobox chat`, and then each terminal agent under its program name. The terminal agents MUST be marked as external programs with the word `external:` before the first one shown, whichever row is highlighted. On a narrow terminal the other options MUST be dropped before the name of the highlighted one, its `external:` mark, the loadout marker or the start of the no-masking notice; from 34 columns on, the name and the mark MUST be whole. A terminal agent MUST be listed as available only if its program is found on `PATH`; one that is not found MUST be listed as unavailable and choosing it MUST show a notice saying the program is not on `PATH` and launching nothing. `Up`/`Down` select (clamped), `y` launches (see One launch question that shows everything it approves), `p` cycles the loadout choice when the chat is highlighted (see The picker's loadout choice), `Esc` and `Ctrl+C` cancel with no change. A held `y` MUST launch once. Every other key MUST show a notice. The picker MUST NOT open for a task that does not exist, and MUST NOT open from an empty board (a notice says to create a task first).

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

#### Scenario: Held y launches once [auto]
- GIVEN `y` held as Presses every 50 ms
- WHEN the first Press launched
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
- THEN the picker offers `reviewer` as the saved choice but still opens every time and launches only after `y`

### Requirement: Launch in the task worktree (S3, S4)
A launch MUST run in the task's worktree. If the task has none, the launch question MUST say so with the disk warning (see task-worktrees), the launch MUST first create it and MUST continue only after it exists; a cancelled question or a failed creation MUST launch nothing. A lazarobox chat MUST open through the normal chat open path with the worktree as its folder (so the folder probe and the jail apply), and a terminal agent MUST open as a terminal pane with the program, no secrets in its arguments, and the worktree as cwd. If the worktree folder is refused by the jail or is missing, a notice MUST say so and nothing launches; the launch MUST NOT fall back silently to the main checkout. When a lazarobox chat is the first agent of a task's tab, the launch MUST also open a shell pane beside it, with the worktree as cwd and the focus left on the chat; the shell MUST NOT be linked to the task as an agent, MUST NOT use an agent's place and MUST go with the chat if the folder is refused. The shell MUST open only when the tab is at least 100 columns wide, and MUST NOT open when the shell lazarobox opened for the task is still open as a live pane: the new agent then opens beside that shell (a shell the user opened is never adopted). A notice that the chat opened alone MUST NOT be hidden by the task-text notice: one notice says both. Otherwise the chat MUST open alone and a notice MUST say so; the launch MUST NOT fail. A command the chat types there still needs the user's `y` as in any pane, and a loadout without the pane tools still cannot use it. A second agent of the task MUST NOT open another shell. On a successful launch the task MUST move to `doing` if it was `todo`; a task in `review` or `done` MUST keep its state. A failed launch MUST NOT change the task state. Task title and note MUST NOT be passed to the agent as arguments or environment by lazarobox. They MUST be sent to a lazarobox chat only as the delimited, defanged and masked data block the launch question showed whole (see The launch sends the first message it showed); otherwise the block stays in its empty input line for the user to send, and a terminal agent gets nothing.

#### Scenario: First launch creates the worktree [auto]
- GIVEN a `todo` task with no worktree and the launch question open on the chat
- WHEN `y` is pressed
- THEN the worktree is created, a chat opens with it as folder and the task is `doing`

#### Scenario: Declined creation launches nothing [auto]
- GIVEN the launch question shown with its disk warning
- WHEN `Esc` is pressed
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
Choosing a terminal agent MUST show, before it starts, a clear notice that lazarobox cannot mask secrets or personal data, and cannot ask for approvals, for what that process sends or does, naming the lazarobox chat as the protected choice. The notice MUST show in the picker when a terminal agent is highlighted AND MUST be shown again on every launch of a terminal agent, never only the first time and never disabled. The launch MUST require the user's `y` after the notice is visible whole. The notice MUST NOT be dropped on small terminals: it MUST be cut with `…` before any other picker text. Tiles of terminal agents MUST be labeled as terminal agents so the user can tell them from chats.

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
When a task already has a live agent, the launch question MUST warn that both agents share the same branch and files and can overwrite each other's work, and its `y` confirms that too. It MUST apply to every combination (chat after chat, chat after terminal agent, and so on), and it MUST NOT apply to a task whose earlier agents all ended (an ended terminal agent's pane that is still open does not count as live) or to a task with no live agent after a restart. The warning MUST be on screen whole before `y` is taken. A held `y` MUST act once. A launch cancelled here MUST change nothing.

#### Scenario: Confirmation with the warning [auto, TestBackend + insta]
- GIVEN a task with one live chat agent
- WHEN the launch question opens, on any agent
- THEN it warns both agents share the branch and files

#### Scenario: Confirmed [auto]
- GIVEN the question with the warning
- WHEN `y` is pressed
- THEN the second agent launches in the same worktree and no second worktree is created

#### Scenario: Declined [auto]
- GIVEN the question with the warning
- WHEN `Esc` is pressed
- THEN nothing launches and a notice says the launch was cancelled

#### Scenario: No live agent [auto]
- GIVEN a task whose only earlier agent ended
- WHEN the question opens
- THEN no such warning shows

#### Scenario: Held y confirms once [auto]
- GIVEN `y` held as Presses every 50 ms
- WHEN the first Press confirmed
- THEN the next Presses confirm nothing else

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

### Requirement: Launching a blocked task needs a confirmation (D2)
When the task is blocked (see task-dependencies, including `blocked · cycle`), the launch question MUST say so as its first warning, before any worktree creation or spawn. The text MUST name the blockers by id with their `(deleted)` or `(closed)` suffixes (ids only, never titles), and the `y` of the question confirms it. Only an unmodified lowercase `y` confirms, with the warning on screen whole; a held `y` MUST act once. The warning MUST apply to the chat and to every terminal agent, and MUST NOT apply to a task that is not blocked. Confirming MUST only continue the normal launch; it MUST NOT change any edge or state beyond what a launch does.

#### Scenario: Blocked launch asks [D2 · auto, app test]
- GIVEN task 7 in `todo` waiting on 5 (`doing`)
- WHEN the launch question opens
- THEN a warning naming `#5` shows and no worktree, pane or state change happens yet

#### Scenario: y continues the launch [D2 · auto, app test]
- GIVEN the question with the warning
- WHEN `y` is pressed
- THEN the launch goes on with no other question (worktree, chat) and task 7 becomes `doing`

#### Scenario: No other key launches [D2 · auto, app test]
- GIVEN the question with the warning
- WHEN `n`, `Y`, `Enter` and `Esc` are each pressed in separate runs
- THEN nothing launches, no worktree is created, the task stays `todo`, and each shows a notice

#### Scenario: A held key never decides [D2 · auto, app test]
- GIVEN `Enter` held as Presses every 50 ms that opened the question, and then `y` held as Presses every 50 ms
- WHEN the held `y` follows
- THEN the Enter repeats launched nothing, the first `y` Press launched and the next Presses do nothing else

#### Scenario: Not blocked, no confirmation [D2 · auto, app test]
- GIVEN a `todo` task whose blockers are all `done`, and a `doing` task with an unfinished blocker
- WHEN the question opens for each
- THEN no blocked warning shows

#### Scenario: Terminal agent too [D2 · auto, app test]
- GIVEN a blocked task and `claude` available
- WHEN `claude` is highlighted
- THEN the blocked warning and the no-masking notice both show

#### Scenario: Order with the shared-folder warning [D2 · auto, app test]
- GIVEN a blocked task that already has a live agent
- WHEN the question opens
- THEN the blocked warning comes first and the shared-folder warning after it

#### Scenario: Cycle counts as blocked [D2 · auto, app test]
- GIVEN a task shown as `blocked · cycle`
- WHEN the question opens
- THEN the blocked warning shows, naming the ids on the cycle

#### Scenario: The warning holds no titles [D2 · auto, app test]
- GIVEN a blocker titled `secret-token`
- WHEN the warning is built
- THEN its text does not contain `secret-token`
