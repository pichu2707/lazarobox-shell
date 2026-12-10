# Delta for Agent Launch

Tags: `[D<n> · kind]` with kind = `auto, unit`, `auto, app test`, `auto, insta`, `auto, integration with tempdir repos`, `manual`. Blocked and result terms are in `task-dependencies` and `task-results`.

## ADDED Requirements

### Requirement: Launching a blocked task needs a confirmation (D2)
When the task is blocked (see task-dependencies, including `blocked · cycle`), launching an agent MUST ask a confirmation after the picker choice and before the disk warning, the second-agent confirmation, any worktree creation or any spawn. The text MUST name the blockers by id with their `(deleted)` or `(closed)` suffixes (ids only, never titles) and ask for `y`. Only an unmodified lowercase `y` confirms; any other key cancels with a notice and changes nothing. A held `y` MUST act once and never decide the confirmation by repeating. The confirmation MUST apply to the chat and to every terminal agent, and MUST NOT apply to a task that is not blocked. Confirming MUST only continue the normal launch; it MUST NOT change any edge or state beyond what a launch does.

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
For a terminal agent, the handoff key (see task-results) MUST only place the wrapped result text in the selected tile's input line. It MUST NOT write to the PTY, MUST NOT press Enter for the user, and the text MUST contain no line break, carriage return or control character, so nothing can run until the user presses Enter in input mode. Every handoff to a terminal agent MUST show the notice that lazarobox cannot mask what a terminal agent sends and that the result is in the input line, each time, never only the first time and never disabled. If the input line already holds text the handoff MUST be refused with a notice and the line left as it is. The prefilled text MUST NOT be stored if it is not sent. The user's Enter then writes the line to the PTY as typing in the pane would (see task-board).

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

#### Scenario: Line already has text [D4 · auto, app test]
- GIVEN an input line holding `yes`
- WHEN the handoff key is pressed
- THEN a notice refuses it and the line still reads `yes`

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
