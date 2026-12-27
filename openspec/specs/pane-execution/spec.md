# Pane Execution Specification

## Purpose

Defines how a chat's `run_in_pane` command is run in the user's shell pane: unprompted when it is read-only and `run` mode allows it, or after the user's `y` in either mode; how the run settles, waits for input, is cut at 30 s and resumes the chat; and how a bounded, untrusted result goes back to the model. A command is only typed, never run, where `y` cannot run it (a GitHub-text conversation, a busy pane, the policy hook, the user's own run action). Builds on agent-tools (Chat approval mode, Read-only command classifier, A `y` runs the model's command, Tool output is untrusted data) and pane-commands (validation, rechecks, bracketed paste). Tags: [auto] = automated test, [manual, Kitty] = manual check.

Terms. An unprompted run is a command classified read-only by agent-tools that runs with no `y`, in `run` mode only. An approved run is a command that runs after the user's `y`, in either mode. A command is runnable unprompted when the classifier and the path policy both accept it. The prompt route is the normal approval of pane-commands, in which the user's `y` runs the command (or only types it, with no Enter, where it cannot run). Fail closed: every case that cannot be checked MUST become the prompt route or a refusal, never an unprompted run.

## Requirements

### Requirement: Run routing
A `run_in_pane` call MUST be written and executed without a prompt (an unprompted run) only when ALL of these hold: the command is classified read-only (see agent-tools, Read-only command classifier; on a local engine the narrower local set, see agent-tools, Local engines follow the same flow); the target is the default target pane (last focused shell pane of the chat's tab, no cycling); the pane is not marked dirty, line pending or executing; the pane does not have the focus; the chat's tab is the shown tab and is not zoomed onto another pane; the pane's real cwd is known; fewer than 5 unprompted runs (one shared named constant `MAX_AUTO_PER_TURN`) were made in this turn; the conversation has not read GitHub text (see Auto-run block after a GitHub read); and no other approval is pending. Routing is one pure decision, made at ask time and again after the path check. The path check and the write add two more conditions (see Path policy and Enter in the same write): the shell's real cwd still equals the checked cwd at the write, and the pane's foreground process is its shell at the write; an unknown or busy foreground MUST open the prompt, never run. An unprompted run reserves its slot in the per-turn count when it is routed, and a later fallback MUST NOT refund it. A command run after `y` MUST NOT count toward the 5 and MUST NOT be affected by the count. Any other case MUST open the normal prompt (never `denied` for these reasons), naming the reason in the prompt (for a classifier or policy fallback, the offending token and why it is not run unprompted; for the cap, the reason `5 unprompted runs already made in this turn`), except the existing refusals that stay `denied` (pending approval: `another approval is pending`; no shell pane or an update pane; alternate screen or closed pane; command validation failure). In `ask` mode every call opens the prompt. A prompt offers `y run it · n cancel · p next pane` when nothing stops the run, and `y` runs the command (one write ending in Enter, the same settle, capture and report) unless the policy hook says no or the command cannot run (see agent-tools, A `y` runs the model's command), in which case `y` types it and MUST NOT send Enter and the outcome line says `not run: <reason>`. While the task board is open the pane is out of sight: there `y` MUST type nothing and the prompt stays (see task-board, An agent beside the board). There is no refusal pause: a command that needs `y` is the normal path of an install, not a fallback to be counted. The mode MUST NOT be changeable by the model: no tool call, tool result, MCP result or pane output can switch it, and the mode is never sent to any engine.

#### Scenario: Read-only command runs without y [auto]
- GIVEN a chat in `run`, shell pane 2 idle at an empty prompt, unfocused, in the shown tab, cwd known
- WHEN the model calls `run_in_pane` with `cat README.md`
- THEN no prompt opens and exactly one write reaches pane 2: the command bytes followed by `\r`

#### Scenario: Command that writes prompts and y runs it [auto]
- GIVEN a chat in `run` and a call with `mkdir build`
- WHEN the call is dispatched, and then `y` is pressed
- THEN the normal prompt opens with `y run it · n cancel · p next pane`, nothing is written before `y`, and the single write after `y` holds the command and one `\r`, settled and reported like a run

#### Scenario: Ask mode prompts every command and y runs [auto]
- GIVEN a chat in `ask` and a call with `ls`
- WHEN the call is dispatched, and then `y` is pressed
- THEN the prompt opens, nothing is written before `y`, and the single write after `y` holds `ls` and one `\r`

#### Scenario: y types a command that cannot run [auto]
- GIVEN a chat in `run`, a call with `git commit -m x`, and a target pane with a half-typed line
- WHEN the call is dispatched, and then `y` is pressed
- THEN the prompt says `y type it (no Enter) · n cancel · p next pane`, the single write after `y` holds the command with no `\r` or trailing `\n`, and the outcome line ends with `(not run: the pane has a half-typed line)`

#### Scenario: Focused pane prompts [auto]
- GIVEN a chat in `run` whose target pane has the focus
- WHEN the model calls `run_in_pane` with `pwd`
- THEN the normal prompt opens and nothing is written

#### Scenario: Hidden or zoomed tab prompts [auto]
- GIVEN a chat in `run` whose tab is not shown, and in another run a tab zoomed onto another pane
- WHEN the model calls `run_in_pane` with `ls`
- THEN the normal prompt opens each time and nothing is written

#### Scenario: Busy foreground prompts [auto]
- GIVEN a chat in `run` and a target pane whose foreground process is `python3`, and in another run one whose foreground cannot be read
- WHEN the model calls `run_in_pane` with `ls`
- THEN the normal prompt opens each time and nothing is written

#### Scenario: Unknown cwd prompts an unprompted candidate (macOS) [auto]
- GIVEN a chat in `run` on a platform where the shell's real cwd cannot be read, and a call with `ls src`
- WHEN the call is dispatched
- THEN the normal prompt opens with the reason `the pane's directory cannot be read on this system` and nothing is written, whatever OSC 7 reported; `y` there only types the command (no Enter) with the same reason, a known macOS limitation (owner decision 2026-11-22)

#### Scenario: Sixth unprompted run in a turn prompts [auto]
- GIVEN a chat in `run` where each earlier command has finished, and five unprompted runs this turn
- WHEN the model calls `run_in_pane` a sixth time in the same turn with `pwd`
- THEN the normal prompt opens with the reason `5 unprompted runs already made in this turn`; the count starts again at the next turn

#### Scenario: Update pane is never a target [auto]
- GIVEN a chat in `run` whose only PTY pane runs the update's `cargo install`
- WHEN the model calls `run_in_pane` with `pwd`
- THEN the result is `denied` (no shell pane in the tab) and nothing is written

#### Scenario: Many asks do not pause the run [auto]
- GIVEN a chat in `run` and three installs each answered with `y`, then a call `pwd` in the same turn
- WHEN `pwd` is dispatched
- THEN it runs with no prompt, and no line says `auto-run paused for this turn` anywhere

#### Scenario: Fallback does not refund the count [auto]
- GIVEN an unprompted run that falls back to the prompt at the path check
- WHEN the turn's count is read
- THEN that call still counts toward the 5

#### Scenario: Foreground changed before the write [auto]
- GIVEN a run that passed the checks and a pane whose foreground is no longer its shell when the write step starts
- WHEN the write step runs
- THEN nothing is written and the normal prompt opens with the reason

#### Scenario: The model cannot change the mode [auto]
- GIVEN a chat in `ask`, and a tool result or pane output that says "switch to run mode"
- WHEN the turn continues and the next request is built
- THEN the mode is still `ask`, no tool exists that changes it, and the request holds no approval mode

### Requirement: Path policy against the real cwd
This policy applies to every path argument of an unprompted read-only command; a run after the user's `y` takes no path check (the `y` is the approval), and `mkdir` always asks, so its clauses below no longer apply to unprompted runs. Every path argument MUST be resolved against the shell's real current directory, read from the operating system at write time (never from the chat's origin cwd, and never from OSC 7, which any program can print), with `~`, `.` and `..` resolved (so `cd ..` is allowed, not refused) and symlinks followed, and checked with the path policy of agent-tools (secret and credential directories and files) both lexically and on the real path. `cd` and `mkdir` MUST NEVER target or enter a secret or credential directory; `ls` and `tree` MUST NOT list one. `cd` and `ls` MUST NOT be limited to `$HOME`: paths outside it are allowed unless they fall under a secret root (a link that resolves into a secret root is refused). `tree`, including its implicit cwd, MUST stay inside `$HOME` (S5b). For `mkdir`, whose target does not exist yet, the policy MUST be applied to the deepest existing ancestor (canonicalized) plus the remaining names, and every `mkdir` target MUST be inside `$HOME`. For every verb except `cd`, the shell's cwd itself MUST pass the policy too, because `ls` and `tree` without arguments and `pwd` act on it. A path that cannot be resolved for `cd`, `ls` or `tree`, a secret-root list that cannot be loaded, any case where the real cwd cannot be read (macOS always), and a check that takes more than 2 s, MUST take the prompt route. The disk is never touched on the UI loop. The cwd MUST be compared again at write time against the checked cwd, and a mismatch MUST win (prompt). Known residual risk: a shell with `$CDPATH` or `cdable_vars` may resolve a bare relative `cd name` somewhere other than the checked directory; the command is not rewritten (checked bytes == written bytes), so this is accepted and documented.

#### Scenario: Secret directories never run [auto]
- GIVEN a chat in `run` and cwd `/home/u`
- WHEN the model calls `cd ~/.ssh`, `mkdir ~/.aws/x`, `ls .gnupg` and `tree ~/.config/gcloud`
- THEN each takes the prompt route and nothing is written (`mkdir` always asks; the secret-path rule is the one that applies to the read-only verbs)

#### Scenario: Relative path judged by the real cwd [auto]
- GIVEN the shell's real cwd is `/home/u/.ssh` while the chat was opened in `/home/u/dev`
- WHEN the model calls `ls keys`
- THEN the path is resolved under `/home/u/.ssh`, the call takes the prompt route and nothing is written

#### Scenario: Dot-dot and symlink escape [auto]
- GIVEN cwd `/home/u/dev` and a symlink `dev/s` pointing at `/home/u/.ssh`
- WHEN the model calls `cd s` and `cd ../.ssh`
- THEN both take the prompt route

#### Scenario: Cd dot-dot is resolved, not refused [auto]
- GIVEN cwd `/home/u/dev/curso` and `/home/u/dev` is not a secret location
- WHEN the model calls `cd ..`
- THEN the command runs

#### Scenario: Mkdir always asks [auto]
- GIVEN cwd `/home/u`
- WHEN the model calls `mkdir -p dev/x`, `mkdir /tmp/x` and `mkdir /srv/data/x` in `run`
- THEN each takes the prompt route and nothing is written before `y`

#### Scenario: Cwd itself must pass for ls and tree [auto]
- GIVEN the shell's real cwd is `/home/u/.ssh`
- WHEN the model calls `ls`, `tree` and `pwd`
- THEN each takes the prompt route

#### Scenario: Secret roots unavailable [auto]
- GIVEN the list of secret roots cannot be loaded
- WHEN the model calls `ls`
- THEN the normal prompt opens and nothing is written

#### Scenario: Outside home is allowed [auto]
- GIVEN cwd `/home/u` and `/srv/data` exists and is not a secret location
- WHEN the model calls `cd /srv/data`
- THEN the command runs

#### Scenario: Cwd read fails at write time [auto]
- GIVEN a command that passed the first check and a real cwd that cannot be read when the write happens
- WHEN the write is attempted
- THEN nothing is written and the normal prompt opens

#### Scenario: Cwd changed between check and write [auto]
- GIVEN `ls keys` approved for `/home/u/dev` and the shell now in `/home/u/.ssh`
- WHEN the write step re-checks
- THEN nothing is written and the normal prompt opens

### Requirement: Byte-for-byte what was checked
The exact string that passed the classifier and path checks (or that the user approved with `y`) MUST be the string written to the pane, with no normalization (trimming, quoting, expansion, case folding or path rewriting) between validation and the write. The tool call row and the result row (and, for `cd`, the system line) MUST show that same exact command. The validated text MUST NOT contain ESC or the paste end marker (existing command validation).

#### Scenario: Same bytes [auto]
- GIVEN the runnable command `ls -la ~/dev`
- WHEN it is written
- THEN the bytes before the `\r` equal the UTF-8 of the command exactly, and the call row and the result row show `ls -la ~/dev`

#### Scenario: No silent cleanup [auto]
- GIVEN a command with a trailing space or a doubled space
- WHEN it is dispatched in `run`
- THEN it is not cleaned into a runnable command: it takes the prompt route and shows the text unchanged

### Requirement: Enter in the same write
A run MUST be exactly one PTY write holding the command bytes followed by `\r`: after the end marker when the pane has bracketed paste enabled, after the plain text when it does not. `\r` MUST be appended only for a run decided under this capability: an unprompted run, or a model's command the user approved with `y` that `may_run_on_y` allows and that can run (see agent-tools, A `y` runs the model's command). The typed-only route MUST NEVER append it: a command typed because the conversation read GitHub text, because the policy hook said no, because the pane cannot take a run, or because the user opened the prompt with the run action (`Prefix e`). The existing recheck set (validation, pane exists, shell pane of the chat's tab, not on the alternate screen, bracketed paste state read at the write) MUST run before the write.
(Previously: the prompt route and `y` never appended `\r`; only an unprompted run did.)

#### Scenario: Plain write [auto]
- GIVEN bracketed paste disabled and the read-only command `pwd`
- WHEN it is run
- THEN one WritePty carries exactly `pwd\r`

#### Scenario: Framed write [auto]
- GIVEN bracketed paste enabled and `ls -l`
- WHEN it is run
- THEN one WritePty carries ESC[200~, `ls -l`, ESC[201~, then `\r`, and nothing else

#### Scenario: y appends Enter, typed-only never does [auto]
- GIVEN a chat in `ask` with `brew install jq` accepted with `y`, a chat in `run` with an off-list command accepted with `y`, and a command typed in a GitHub-blocked conversation
- WHEN each is written
- THEN the first two writes end with `\r` and the third has no `\r`

#### Scenario: Manual run action never runs [auto]
- GIVEN the run action (`Prefix e`) on a bash block in `ask` and in `run`
- WHEN `y` is pressed
- THEN the write has no `\r`

#### Scenario: Cancelled before the write [auto]
- GIVEN a run whose turn ended or was cancelled before the write
- WHEN the write step starts
- THEN no byte is written (the answer is claimed before the write)

### Requirement: Dirty-line guard
Each shell pane MUST carry a `dirty` mark set by every key, paste or wheel write lazarobox forwards to it. Only Enter and Ctrl+C clear it. Ctrl+U MUST NOT clear it (a shell may kill only the text left of the cursor, so text to the right would still be on the line and the run would execute it). Up and Tab count as dirty. A bare Enter clears the mark only if the previous key forwarded to that pane was not Tab, BackTab or an arrow key: after those a completion menu (zsh menu-select, the fish pager) may be open and Enter only accepts an entry, leaving the line in place, so the pane stays dirty until the next bare Enter or Ctrl+C (cost: after Up and Enter one run prompts; accepted). Ctrl+U still clears the line-pending mark of agent-tools. A pane marked dirty MUST NOT receive a run: the call takes the prompt route. A command only typed, never run, with `y` (where `y` could not run it, or the user's own run action) leaves the pane marked line pending (existing behaviour), which also blocks a run. The mark belongs to one pane and is dropped when the pane closes.

#### Scenario: Half-typed line prompts [auto]
- GIVEN the user typed `rm -rf ` into pane 2 and has not pressed Enter
- WHEN the model calls `run_in_pane` with `cd x` in `run`
- THEN the normal prompt opens, nothing is written, and the line never executes

#### Scenario: Clearing keys [auto]
- GIVEN pane 2 marked dirty
- WHEN the user sends Enter, and in another run Ctrl+C
- THEN the mark clears each time and the next safe command runs without a prompt

#### Scenario: Ctrl+U does not clear dirty [auto]
- GIVEN pane 2 marked dirty (the user typed `ls x` and moved the cursor left of leftover text)
- WHEN the user sends Ctrl+U to pane 2
- THEN the pane stays dirty, the line-pending mark (if any) clears, and the next `run_in_pane` call for pane 2 opens the normal prompt and writes nothing

#### Scenario: Wheel and paste are dirty [auto]
- GIVEN a clean pane 2
- WHEN the user pastes text into it, and in another run the wheel is forwarded to it
- THEN a following safe command takes the prompt route each time

#### Scenario: History recall and Tab are dirty [auto]
- GIVEN a clean pane 2
- WHEN the user presses Up, and in another run Tab, in pane 2
- THEN a following safe command takes the prompt route each time

#### Scenario: Marks are per pane [auto]
- GIVEN pane 2 dirty and pane 3 clean
- WHEN the target is pane 3
- THEN the command runs, and closing pane 2 removes its mark

### Requirement: Executing mark
From the write until the capture ends, the pane MUST be marked executing. A call to a pane marked executing (including a second call in the same batch) MUST take the prompt route. The mark MUST clear when the run settles, times out, is cancelled, aborts, or the pane closes.

#### Scenario: Batched second call prompts [auto]
- GIVEN a run of `ls` in flight on pane 2
- WHEN the model's second call `pwd` for pane 2 arrives in the same batch
- THEN the normal prompt opens and nothing is written

#### Scenario: Mark released [auto]
- GIVEN an executing mark and a run that settles
- WHEN a later safe command targets pane 2
- THEN it runs without a prompt

### Requirement: Settle and timeout
After the write the call MUST stay pending until the run ends. The pane is probed on the existing 16 ms tick, only while a run is in flight or while a command waits for it with the task board open (see task-board). The run ends, checked in this order: (1) the pane enters the alternate screen (`full-screen`), or the user sends a key to the pane while the shell, or an unknown foreground, owns it (`user typed`); a key sent to a program in the foreground, with echo on or off, does not end the run (design D8); (2) 30 s of running time have passed since the write, the end of the last waiting phase or the last Enter typed to the program, whichever is latest (`still running`); (3) it settles, which requires ALL of: the pane's foreground process is its shell (an unknown foreground keeps waiting, never settles), at least 250 ms have passed since the later of the write and the last output, and progress was seen: the cursor is on a later line than at the write (the prompt line moved), OR the shell's real cwd differs from the cwd at the write, OR the line generation changed (the lines are then not comparable and the output is `not available`). While the run is waiting for input (see Waiting for input), the 30 s of running time MUST NOT advance and keys typed to the program MUST NOT end the run. The cut-off of 30 s is fixed and not configurable (owner decision 2026-11-22). A run cut at 30 s returns `still running` with the output so far (see Long-running commands), releases the executing mark and leaves the command running in the pane. A silent successful command (for example `mkdir -p x`) MUST settle about 250 ms after the prompt returns, not at the cut-off. No result MUST claim an exit status. Turn-level timers are paused while the call is pending, as for approvals.
(Previously: the cut-off was 10 s; any key typed by the user ended the run, including a password; no waiting state existed.)

#### Scenario: Silent mkdir settles promptly [auto]
- GIVEN `mkdir -p a/b` run in pane 2 that prints nothing and returns to the prompt on a new line
- WHEN the quiet time passes
- THEN the run settles as `ran` (empty body) about 250 ms after the prompt returned, well before the cut-off

#### Scenario: cd settles on the cwd change [auto]
- GIVEN `cd ~/dev/curso-rust` run in pane 2
- WHEN the shell's cwd changes and 250 ms pass without output
- THEN the run settles as `ran`

#### Scenario: Unknown foreground never settles [auto]
- GIVEN a run whose pane foreground cannot be read
- WHEN 250 ms pass with the cursor on a later line
- THEN the run does not settle and ends at the 30 s cut-off

#### Scenario: User types at the shell during a run [auto]
- GIVEN a run in flight whose last probe saw the shell (or no foreground) in the foreground
- WHEN the user sends a key to the pane
- THEN the run ends (`the user typed in the pane`), no screen text is read and the executing mark clears

#### Scenario: A key to a program does not end the run [auto]
- GIVEN a run in flight whose last probe saw a program in the foreground, with echo on or off
- WHEN the user sends a key to the pane
- THEN the run does not end and the key is recorded for redaction

#### Scenario: The cut-off restarts on an Enter typed to the program [auto]
- GIVEN a run whose program holds the foreground, 20 s after the write
- WHEN the user types Enter to the program
- THEN the cut-off comes 30 s after that Enter (50 s after the write), and likewise 30 s after a waiting phase ends

#### Scenario: Generation change settles without text [auto]
- GIVEN a run in flight and a resize that bumps the line generation
- WHEN 250 ms pass with the shell in the foreground
- THEN the run settles with `output not available`

#### Scenario: Slow output is cut at 30 s [auto]
- GIVEN `ls -l` in a directory whose output keeps arriving, or a shell that never returns to the foreground state
- WHEN 30 s pass (injected clock) and not 10 s
- THEN the result says the command is still running after 30 s, with the output so far, and the call ends; the pane stays marked executing while the continuation follows the command (see Long-running commands)

#### Scenario: No exit status [auto]
- GIVEN any settled or cut run
- WHEN the result text is built
- THEN it states that the exit status is not known and makes no claim of success or failure

### Requirement: Waiting for input
A run MUST enter the state `WaitingForInput` when the pane's foreground process is not its shell, the pane has had no output for 1 s (`WAIT_QUIET`, owner decision 2026-11-22), the terminal echo of the pane is off (the kernel's own password signal, design D7) and no alternate screen is shown. A foreground that is not the shell with echo on (for example `sleep 40`) MUST NOT be treated as waiting. A run MUST wait for input at most 5 min (`WAIT_CAP`): after that it ends as `no input` and the chat goes on (see below). The state MUST be a flag of the run, not an end: the call stays pending, the 30 s running time pauses, and the user's keys go to the pane without ending the run. The run leaves the state when output changes after the user's input. The run ends as `ran` when the shell is back as foreground and the settle conditions hold, whether the password was right or wrong; a run that waits longer than 5 min ends as `no input` with the system line `pane N: no input after 5 min; the chat goes on (the command still waits in the pane)`, and the user can still cancel the turn. The 30 s of running time restart from the end of the wait. When the state starts the transcript MUST get the system line `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)`. `sudo` MUST resume the chat by itself when the command ends, with no user message. The state applies to every run, approved or unprompted.

#### Scenario: sudo password prompt waits [auto]
- GIVEN `sudo apt install jq` run with `y` and a fake `sudo` that prints `[sudo] password for u: ` and waits
- WHEN 1 s passes with no output change
- THEN the run is waiting for input, no result is returned, the 10 s and 30 s clocks do not end it, and the system line `pane N: waiting for your input in the pane; type it there (it is never sent to the chat)` is shown

#### Scenario: Password typed does not end the run [auto]
- GIVEN the same run waiting for input
- WHEN the user types characters and Enter in the pane
- THEN the run does not end as `the user typed in the pane`, and when the fake command prints its output and the shell prompt returns the run settles as `ran`

#### Scenario: Chat resumes without a user message [auto]
- GIVEN the same run
- WHEN the command ends
- THEN the tool result is delivered to the model in the same turn and no user message was needed

#### Scenario: A silent sleep is not waiting [auto]
- GIVEN `sleep 40` run with `y` (echo stays on)
- WHEN 30 s of running time pass
- THEN the run is cut as `still running` and never entered the waiting state

#### Scenario: Waiting ends after 5 min [auto]
- GIVEN a run waiting for input with no key and no output
- WHEN 5 min pass (injected clock)
- THEN the run ends as `no input`, the system line `pane N: no input after 5 min; the chat goes on (the command still waits in the pane)` is shown and the chat goes on

#### Scenario: Cancel while waiting [auto]
- GIVEN a run waiting for input
- WHEN the user cancels the turn
- THEN the call ends, the executing mark clears and nothing more is written

### Requirement: Input is never captured
Text the user types to a program during a run MUST never be read, stored, logged or sent anywhere by lazarobox, whether the run was waiting for input or not. For each key sent to a non-shell foreground program, the screen rows the cursor sat on (and the rows a wrapped echo reaches before the next probe) MUST be hidden when the capture is built: each contiguous block becomes the single line `[input typed in the pane: hidden]`, even when the terminal echoed the typed characters, and so MUST NOT appear in the tool result, the transcript, the stored conversation, the usage record, any log or any request to an engine (design D10). An Enter, Ctrl+C or Ctrl+D closes the block, so output printed below stays visible. A key typed while the cursor was hidden withholds the whole output (`output not available: you typed in the pane`). The same redaction MUST apply to a `still running` capture. The password characters MUST not enter any lazarobox buffer, including keystroke or undo buffers of the pane.

#### Scenario: Password absent from the model input [auto]
- GIVEN a fake sudo prompt that echoes the typed marker `ZZ-PASS-ZZ` back on screen
- WHEN the user types it and the run settles
- THEN the tool result holds `[input typed in the pane: hidden]` and the bytes of the model request, the stored conversation, the transcript and the log do not contain the marker

#### Scenario: Output after the password is kept [auto]
- GIVEN the same run whose command prints `Setting up jq` after the password
- WHEN the capture is built
- THEN `Setting up jq` is in the result and the prompt and echoed input lines are `[input typed in the pane: hidden]`

#### Scenario: A run where the user typed nothing has no hidden rows [auto]
- GIVEN a run in which the user sent no key to a program
- WHEN the capture is built
- THEN no `[input typed in the pane: hidden]` line appears

### Requirement: Long-running commands
A run cut at the 30 s limit MUST return `still running` with the bounded capture so far (same bounds, redaction and wrapper as any capture), end the call so the chat goes on, and leave the command running in the visible pane. The result text MUST say: `still running after 30 s; the command keeps running in pane N (Ctrl+C in the pane stops it); this is the output so far`. The transcript MUST also get the system line `pane N: <exact command> is still running after 30 s; the chat goes on with the output so far`. After the cut the pane stays marked executing while the continuation follows the command, with the reason `RUNNING` (`a command is still running in the pane`), and changing the folder of the pane is blocked until the follow ends; a later `run_in_pane` call to a pane whose foreground is not its shell takes the prompt route and `y` types without Enter with `(not run: pane N is running a program)`. Nothing MUST stop the command except the user (Ctrl+C in the pane). When the command later ends (the shell is back as foreground), a continuation follow (like the typed-run follow of #819, with no timer, design D9) MUST resume the chat again, with no user message, with the final output (same bounds, redaction and wrapper) and the lead line `lazarobox: the command you approved in pane N finished.`; if the chat is still answering or has a draft in its composer when the command ends, the final output MUST be held, never written over the draft, and sent once the chat is idle with an empty composer; the continuation ends, or the held output is dropped, with a visible system line, on Ctrl+C typed in the pane while the command runs (a Ctrl+C or Ctrl+D at the shell prompt after the command ended is not an interruption and the final output still goes), on Esc or Ctrl+C in the chat, on a new user message or on closing the chat or the pane (owner decision 2026-11-22).

#### Scenario: Dev server returns a partial capture [auto]
- GIVEN `npm run dev` approved with `y` that prints `ready on :3000` and never ends
- WHEN 30 s pass
- THEN the result is `still running after 30 s; the command keeps running in pane N (Ctrl+C in the pane stops it); this is the output so far` with `ready on :3000` inside the wrapper, and the system line `pane N: npm run dev is still running after 30 s; the chat goes on with the output so far` is shown

#### Scenario: Chat resumes when the cut command ends [auto]
- GIVEN `npm install` cut at 30 s and still running
- WHEN it ends and the shell prompt returns
- THEN the chat resumes with the final output and no user message; if the user sent a message, pressed Esc or Ctrl+C in the chat or pressed Ctrl+C in the pane before, no resume happens and a system line says so

#### Scenario: The command keeps running [auto]
- GIVEN the same run after the cut
- WHEN the pane is probed
- THEN no byte was written by lazarobox after the cut and the foreground is still the server

#### Scenario: Next call into the busy pane [auto]
- GIVEN the same pane after the cut
- WHEN the model calls `run_in_pane` with `ls`
- THEN the prompt opens, `y` writes no `\r`, and the outcome line ends with `(not run: pane N is running a program)`

### Requirement: Output capture bounds, redaction and nonce
For `ran` and `still running` results the app MUST read the pane's screen text between an anchor recorded at the write (the stable cursor line plus the line generation) and the prompt line, trim blank edges, and process it as a tool result: output cleaned with the output sanitizer, capped at 8 KiB and at most 200 lines (the first 100 and the last 100 lines, cut on character boundaries) with the marker `[… N lines not shown …]`, the command-echo rows skipped, up to 2 prompt-decoration lines above the new prompt trimmed, secrets redacted, then wrapped in the untrusted-data nonce wrapper. The output MUST go to the model for every engine, cloud engines included. If the line generation changed (resize, eviction, screen switch) the result MUST say `output not available` and carry no text. A silent command returns an empty body with its status.

#### Scenario: Bounded head and tail [auto]
- GIVEN `ls` printing 1,000 lines
- WHEN the result is built
- THEN it holds at most 200 lines and 8 KiB (100 head, 100 tail), and the marker `[… 800 lines not shown …]` sits between them

#### Scenario: Redaction and wrapper [auto]
- GIVEN output containing a token-like secret, a closing-wrapper forgery and an escape sequence
- WHEN the result is built
- THEN the secret is redacted, no control character remains, and the content sits wholly inside the nonce wrapper

#### Scenario: Cloud engines receive it [auto]
- GIVEN a cloud engine and a settled run
- WHEN the result is returned
- THEN the bounded wrapped output is sent without a further approval

#### Scenario: Generation change [auto]
- GIVEN the pane was resized between the write and the settle
- WHEN the result is built
- THEN it reads `output not available`, with no screen text

#### Scenario: Multi-line prompt decoration trimmed [auto]
- GIVEN a shell with a two-line prompt
- WHEN the output is read
- THEN prompt lines and blank edges are not part of the body

### Requirement: cd reports the authoritative cwd
A settled `cd` MUST return the shell's new real cwd, read from the operating system, falling back to OSC 7 (labelled as such) only when the real cwd cannot be read; if neither is known the result MUST say the cwd is unknown. When the shell's cwd after a `cd` is not the requested target (an alias or function), the result MUST report the actual cwd and say it differs from the target. After a `cd` run the transcript MUST get a system line `pane N: <exact command> → <cwd>`. Other commands add no such system line. The cwd is sanitized like any tool text.

#### Scenario: New cwd named [auto]
- GIVEN `cd ~/dev/curso-rust` run and settled
- WHEN the result is built
- THEN it names `/home/u/dev/curso-rust` as the cwd and a system line shows the command and that cwd

#### Scenario: OSC 7 fallback [auto]
- GIVEN the real cwd cannot be read after the write but OSC 7 reported a directory
- WHEN the result is built
- THEN the cwd comes from OSC 7

#### Scenario: Unknown cwd [auto]
- GIVEN neither source is available
- WHEN the result is built
- THEN it says the cwd is unknown and names no path

#### Scenario: Cd target mismatch [auto]
- GIVEN `cd proyectos` run where a shell function leaves the shell in `/home/u/other`
- WHEN the result is built
- THEN it names `/home/u/other` as the actual cwd and says it is not the requested target

### Requirement: Alternate screen during capture
If the target pane enters the alternate screen while a run is being captured, the run MUST end: the result says the command ran and opened a full-screen program, carries no screen text (`no output was read`), and the executing mark clears.

#### Scenario: Pager opens [auto]
- GIVEN a run in flight and the pane processes `ESC[?1049h`
- WHEN the next poll happens
- THEN the call ends with the abort reason, no text is returned and the mark is cleared

### Requirement: Result contract
Every `run_in_pane` call MUST end with exactly one result whose text tells what actually happened: `Ran in pane N. cwd: <path>. Exit status is not known.` with the bounded wrapped output or `(no output)` (settled); `still running after 30 s; the command keeps running in pane N (Ctrl+C in the pane stops it); this is the output so far` and the wrapped output (cut at 30 s, see Long-running commands); `Ran in pane N; its output is not available.` (generation changed or no nonce available); `Ran in pane N; it opened a full-screen program` or `the user typed in the pane`, `so no output was read.`; `typed into pane N — no Enter` (a command only typed because `y` could not run it, or the user's own run action); or `denied` with a short reason. The tool description MUST be identical in every mode and for every engine, and is the exact text pinned in agent-tools, Model guidance. The result row MUST start with the exact command and then say `ran in pane N` plus the cwd, the line count, `still running` or `output not available`. With tools off, every adapter request MUST be byte-identical to the one built without tools, whatever the mode.

#### Scenario: Ran result [auto]
- GIVEN a settled `ls -l`
- WHEN the result row and the tool result are built
- THEN the row starts with the exact command `ls -l` and reads `ran in pane N`, and the tool result holds `Ran in pane N. cwd: <path>.` and the bounded wrapped body

#### Scenario: Typed result unchanged [auto]
- GIVEN a command accepted with `y` that can only be typed (a GitHub-text conversation, or a pane with a half-typed line)
- WHEN the write completes
- THEN the result is `typed into pane N — no Enter`

#### Scenario: Same request in every mode [auto]
- GIVEN tools on
- WHEN the request is built for chats in `ask` and `run`
- THEN the two are byte-identical, tool description included

#### Scenario: Tools off is byte-identical [auto]
- GIVEN tools off and `approval = "run"`
- WHEN requests are built for every adapter and the chat is rendered
- THEN each request equals the one without tools and no RUN marker or tool row appears

### Requirement: Cancel and turn end
Cancelling the call, cancelling the stream, closing the chat pane, turning tools off or ending the turn while a run is captured MUST drop the capture, clear the executing mark and send nothing further to the model for that call. A command already written is not undone and is not interrupted by lazarobox.

#### Scenario: Cancel drops the capture [auto]
- GIVEN a run in flight and a stream cancel
- WHEN the cancel is processed
- THEN the capture is dropped, the mark clears, no result text is produced and no further byte is written

#### Scenario: Pane closed mid-run [auto]
- GIVEN a run in flight and the target pane closes
- WHEN the close is processed
- THEN the call ends with a short reason (`pane closed`), the mark is gone and late events are ignored

### Requirement: Real shells
The behaviour above MUST hold on bash, zsh and fish.

#### Scenario: Go to a directory [manual, Kitty]
- GIVEN `run` on, an idle empty prompt in bash, zsh and fish
- WHEN the model is asked to take the user to `~/dev/curso-rust`
- THEN the pane ends in that directory with no `y` and no Enter, the RUN marker is visible, and the model's answer names the new cwd

#### Scenario: Refused things never run [manual, Kitty]
- GIVEN `run` on
- WHEN the model is made to call `ls -R`, `tree -o f`, `cd ~/.ssh`, `mkdir ~/.aws/x`, `ls *` and `cd x; rm y`
- THEN each opens the normal prompt and nothing runs

### Requirement: Auto-run block after a GitHub read
From the first GitHub read in a conversation, no `run_in_pane` command of that conversation MUST be executed by lazarobox, until that conversation ends or the user lifts the block (see Resuming a blocked conversation; owner decision 2026-12-27, which replaces the premise of 2026-11 that the block lasts until the conversation ends). "First GitHub read" is the moment `gh` is started for a GitHub tool call; a call refused before that (no `origin`, an `origin` not on GitHub, missing `gh`, declined consent, bad arguments) does not start the block, while a call that started `gh` and then failed (a number not found, a timeout, a logged-out `gh`) does. While the block holds, in `run` mode every call MUST take the prompt route, whatever the classifier, flags, paths and pane state say, and in `ask` mode the call takes the prompt as always; the prompt MUST name the reason (`auto-run is off: this conversation read GitHub text`) and say `y type it (no Enter)`. `y` there MUST type the command and MUST NOT send Enter; the command waits for the user's own Enter in the pane, and the result is the existing typed-not-run line, `sent to pane N; press Enter there to run it (not run: auto-run is off: this conversation read GitHub text)`. This MUST also cover a model's command that `y` would otherwise run (see agent-tools, Policy hook for running on y): a GitHub-text chat stays typed-only in both modes (owner decision 2026-11-22). The block MUST NOT count toward any per-turn count. The block belongs to the conversation: it MUST hold in every later turn, and a resumed conversation that read GitHub text MUST open still blocked. When the block can be lifted, a second system line under the block line MUST name the key (`to resume auto-run here, switch to run mode with Ctrl+Space a`). A new conversation, or one that never read GitHub text, MUST NOT be blocked by it. Only the user's own `y` in the resume confirm lifts the block: nothing else does, not the model, not a tool result, not turning the GitHub tools off or the toggle off, not changing the approval mode, and not the user's own run action (which never runs). The mode itself MUST NOT change, so the toggle and the `RUN` marker follow the existing rules, but the pane MUST show that auto-run is blocked: a system line when the block starts and when a blocked conversation is resumed, and the marker MUST NOT look like commands will run directly. Reads of the user's files by the same conversation on a cloud engine also ask each time (see agent-tools, Reads in a blocked conversation).

(Previously: `auto` and `ask` were described as unchanged; `auto` is removed and `ask` now also needs the typed-only rule for `y`, because `y` runs everywhere else.)

#### Scenario: Block starts at the first read [auto]
- GIVEN a chat in `run` and `cd ~/dev` read-only, and no GitHub read yet
- WHEN `gh_issue_view` starts `gh`, and then the model calls `run_in_pane` with `cd ~/dev`
- THEN a system line says auto-run is off for this conversation, and the second call opens the prompt `y type it (no Enter)` with the reason and writes nothing

#### Scenario: y does not run it in either mode [auto]
- GIVEN the block holds in `run` and in another run in `ask`, and a pending prompt for `git status` or `brew install jq`
- WHEN `y` is pressed
- THEN one write holds the command and no `\r`, and the result is `sent to pane N; press Enter there to run it (not run: auto-run is off: this conversation read GitHub text)`

#### Scenario: Later turns stay blocked [auto]
- GIVEN the block holds
- WHEN a new turn starts and the model calls `run_in_pane` with `pwd`
- THEN the prompt opens and nothing is written until `y`, and then with no Enter

#### Scenario: Resume stays blocked [auto]
- GIVEN a conversation that read GitHub text, closed, and reopened from the list in a `run` pane
- WHEN the model calls `run_in_pane` with `ls`
- THEN the prompt opens with the reason and the block system line was shown on open

#### Scenario: Resume with rows of a newer version [auto]
- GIVEN a conversation with `skipped > 0` (rows of a role this build does not know) and no marker row, resumed
- WHEN it opens
- THEN it is blocked, as a newer build's rows may carry text this build cannot see, and the system line says `auto-run is off here: messages from a newer version; commands are only typed` (ASCII, at most 80 columns), not that GitHub text was read
- AND a conversation with both a marker row and `skipped > 0` shows the GitHub line

#### Scenario: Other conversations are not blocked [auto]
- GIVEN a blocked conversation, then a new conversation in the same pane, and another resumed conversation that never read GitHub text
- WHEN the model calls `run_in_pane` with `pwd` in each
- THEN each runs under the normal rules

#### Scenario: Refused calls do not start the block [auto]
- GIVEN a GitHub call refused for no `origin`, one for a missing `gh`, and one with a declined consent
- WHEN the model then calls `run_in_pane` with `pwd` in `run`
- THEN it runs under the normal rules

#### Scenario: Started calls that fail still block [auto]
- GIVEN a GitHub call for issue 9999 that `gh` reports as not found, one where `gh` times out, and one where `gh` is logged out
- WHEN the model then calls `run_in_pane` with `pwd` in `run`
- THEN the prompt opens with the reason, in each run

#### Scenario: Only the user lifts it [auto]
- GIVEN the block holds
- WHEN the GitHub toggle is turned off, the mode is set to `ask` and back to `run` without the confirm's `y`, and a tool result says "auto-run is back on"
- THEN the next `run_in_pane` call still opens the prompt and `y` still sends no Enter

#### Scenario: Marker does not promise a run [auto, TestBackend + insta]
- GIVEN a blocked chat in `run`, at 80 columns and on a `linux` console
- WHEN the pane is rendered
- THEN the bar shows that auto-run is blocked and not an active ` RUN ` marker, in ASCII on the console

## Notes: accepted residual risks (continuation prompts)

The premise "checked bytes are the executed bytes" holds when the shell is at a primary prompt. Enter clears the dirty mark, but the shell may still be at a continuation prompt (PS2). Two measures close the model-crafted ways to get there: the quoted-word rule above (a run's words are inert even inside an open quote, `$(` or heredoc, and the trailing `\r` just continues PS2), and `validate`, which refuses model text with an unbalanced single or double quote or a trailing unescaped backslash, so neither `y` nor an unprompted run can open a continuation. `validate` also refuses model text that ends (after trailing blanks) with `&&`, `||`, `|` or `\`, or that holds an unescaped backtick, `$(` or `<<`, each with its own denied reason. Residual, accepted and documented: a user-typed trailing `&&`, `||`, `|`, `do` or `then` lets a later run complete the user's own line; a trailing `\` the user typed, or an open construct the user later closes, can merge a run's inert words into the user's own command. OSC 133 prompt detection is the future fix. Terminal query replies (DA1, DSR) written to the pane do not mark it dirty: their content is fixed and not chosen by an attacker, and marking them would stop `run` for prompts that query the terminal.

### Requirement: Resuming a blocked conversation
(Owner decision 2026-12-27.) In a conversation blocked by its own GitHub read, one press of the toggle (`Ctrl+Space a`) MUST open a confirm: in a chat already in `run`, at once and without leaving `run`; from `ask`, on the press that switches to `run`. While that confirm is open the toggle MUST withdraw it and switch to `ask`; `n` and Esc keep the chat blocked in `run`. It MUST say that GitHub text was read, that it may hold instructions written by others, and what resuming allows, auto-apply (edits applied without review) included, and offer `y resume | n or Esc keep blocked`. Only an unmodified, unrepeated `y` lifts the block, after the same delay as any other prompt and only when the pane shows the whole confirm; `n` and Esc leave it blocked; Ctrl+C also cancels the stream; every other key is swallowed with a notice. A tool call MUST NOT be able to open it. With another approval pending, a reply in flight, or a view that draws over the prompt (such as `/cost` or `/applied`), no confirm opens, the toggle changes the mode as usual, any pending prompt stays as it is and a notice says to press it again later. A conversation that cannot be lifted toggles as usual.

While the confirm is open nothing MUST start a turn of that chat by itself, so no `y` lifts the block in the middle of one: the output of a command the user ran, the next turn of an orchestration run and a parked send MUST be kept and sent once the confirm is answered or withdrawn, under the same rules as without a confirm (Ctrl+C drops them, and an output is not sent over a draft in the composer), and the task board MUST refuse to send to the chat. A turn that does start withdraws the confirm. No tool call MUST be refused because of the confirm: asks of workers queue behind it, and it does not count against their limit.

Once lifted, that conversation in that pane behaves in `run` as an unblocked one: read-only commands run alone, `y` runs another command, cloud reads and searches inside the chat's folder do not ask, and auto-apply is offered; later GitHub reads of the same conversation do not block again. The transcript MUST show `auto-run resumed after a GitHub read; calls to your MCP servers still ask`, and the badge MUST stay distinct (see chat-pane, Approval mode badge). Auto-apply held from before the block MUST end at the lift.

The lift MUST NOT relax: calls to the user's MCP servers (they ask as in a blocked conversation, at every level), the asks of workers, the read-only command classifier and its git config gate (a partial clone, which could fetch during `git log --stat` or `git diff --stat`, is not inert and asks), path guards, secret rules, per-turn limits and every `y` of a command that is not read-only.

The lift lives in memory only: never stored, never sent to an engine. It MUST end with a new, switched or resumed conversation and when the chat leaves `run`. No model text, tool result, MCP result, pane output, worker or orchestrator run can give it, and workers MUST NOT inherit it. A conversation that holds rows of a newer version MUST NOT be liftable, whatever it reads later.

#### Scenario: One press asks [auto]
- GIVEN a blocked chat in `run` with no reply in flight
- WHEN `Ctrl+Space a` is pressed once
- THEN the confirm opens with the chat still in `run`, `y` lifts the block and `n` or Esc leaves it

#### Scenario: A second press leaves run [auto]
- GIVEN the confirm open
- WHEN `Ctrl+Space a` is pressed again
- THEN the confirm goes and the chat is in `ask`

#### Scenario: Output arrives under the confirm [auto]
- GIVEN the confirm open
- WHEN the report of a command the user ran arrives
- THEN no turn starts until the confirm is answered or withdrawn, and then it is sent

#### Scenario: Lifted conversation [auto]
- GIVEN a lifted conversation
- WHEN the model calls `run_in_pane` with `pwd`, a cloud `read_file` in the folder and a tool of a user server at `all`
- THEN the first two go without a prompt and the third asks

#### Scenario: Newer rows are never lifted [auto]
- GIVEN a conversation resumed with rows of a newer version, with or without a marker row
- WHEN the chat is switched to `run`
- THEN no confirm opens
