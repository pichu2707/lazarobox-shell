# Pane Commands Specification

## Purpose

Run a command from a chat in the user's own shell pane: the target-pane rule, the confirmation, command validation, the write, and the accept-time rechecks. Engine-agnostic: it works for every engine from a fenced block of an answer, and it is the same path the `run_in_pane` tool uses (see agent-tools). The approval only TYPES the command; lazarobox never sends Enter, so the user reviews the line in their own shell and runs it. Tags: [auto] = `cargo test` (pure state machine, fake PTY effects, `TestBackend`); [manual] = real Kitty; [design-confirm] = behaviour fixed by this spec whose mechanism design must verify before the scenario becomes [auto].

Terms: "target pane" = the shell (PTY) pane a command is written to. "Shell pane" = a pane that owns a PTY (never a chat pane). "Bracketed paste on" = the target pane's terminal state has bracketed paste enabled. "Command" = the text to type, before validation. "Pending confirm" = the confirmation prompt shown at the composer of a chat pane.

## Requirements

### Requirement: Run action on a bash block
A chat pane with the conversation view shown MUST offer an action that opens a pending confirm for the last code block shown in the last finished assistant message, when its fence language is a shell language (`bash`, `sh`, `shell`, `zsh`; the exact list is pinned by design). A block without a language, with another language, an unclosed block, and a block of a message still streaming MUST NOT be runnable, and an earlier shell block MUST NOT be offered in place of a last block that is not runnable (the user runs what they see). The block is found with the same fence rule the transcript uses to draw code. The action MUST work for every engine, with no tool support in the engine or the model, and MUST be gated by `[ai.tools]` (see configuration). The action MUST NOT write anything by itself: only the confirm can. The binding is the prefix key `e` (see modal-input). The confirm is state of the chat pane drawn over its composer, not a global input mode.

#### Scenario: Action opens the confirm [auto]
- GIVEN an idle chat whose last answer holds a ```` ```bash ```` block `cd ~/dev/curso-rust` and a shell pane 2 with cwd `~/dev`
- WHEN the run action is used
- THEN a pending confirm shows `run in pane 2 (~/dev)` and the exact command, and no WritePty is emitted

#### Scenario: Not a shell block [auto]
- GIVEN a last answer whose only block is ```` ```rust ````, or a block with no language, or an unclosed block
- WHEN the run action is used
- THEN no confirm opens, the notice says there is no runnable command, and no effect is emitted

#### Scenario: Streaming message [auto]
- GIVEN a stream running whose partial message already holds a closed bash block
- WHEN the run action is used
- THEN no confirm opens until the message is finished

#### Scenario: Any engine [auto]
- GIVEN the same answer produced by a fake `ollama`, `claude`, `codex` and `gemini` engine with no tool support
- WHEN the run action is used on each
- THEN each opens the same confirm

#### Scenario: Tools off [auto]
- GIVEN `[ai.tools]` is off
- WHEN the run action is used
- THEN no confirm opens and the notice says tools are off

### Requirement: Target pane
The target pane MUST be the last focused shell pane of the chat's tab. A terminal-agent pane MUST NOT be a target, neither by default nor with `p`: a command typed there reaches the agent with no prompt of its own. `p` MUST skip a pane that cannot take the command (ended, on the alternate screen, or unable to take a multi-line one). When the chat was opened from a shell pane and no other shell pane was focused since, that pane is the target. The prompt MUST name it as `run in pane N (<cwd>)` where N is the pane's app-wide number (the one `list_panes` and `read_pane` give: stable, never reused, not its position in the tab) and `<cwd>` is its effective cwd (see terminal-session), abbreviated with `~` inside `$HOME` and sanitized. The cycle key, plain `p` while the confirm is pending, MUST move the target to the next shell pane of the tab, with wrap, before the user accepts; the prompt updates. With no other shell pane a notice MUST say so. A chat pane, and any pane of another tab, MUST NEVER be a target. With no shell pane in the tab the action MUST be refused with a notice and no confirm opens.

#### Scenario: Last focused shell pane [auto]
- GIVEN shell panes 1 and 2 and a chat, with focus order 2, then the chat
- WHEN the run action is used
- THEN the prompt names pane 2

#### Scenario: Cycle [auto]
- GIVEN a pending confirm on pane 1 with shell panes 1, 2 and 3
- WHEN `p` is pressed three times
- THEN the prompt names pane 2, then 3, then 1, and nothing is written

#### Scenario: Chat is never a target [auto]
- GIVEN a tab with only chat panes
- WHEN the run action is used
- THEN no confirm opens and the notice says there is no shell pane

#### Scenario: Other tabs excluded [auto]
- GIVEN a shell pane in tab 2 and a chat with no shell pane in tab 1
- WHEN the run action is used in tab 1
- THEN the action is refused

#### Scenario: Prompt text is sanitized [auto]
- GIVEN a target cwd containing an escape sequence in its name
- WHEN the prompt is rendered
- THEN the label contains no control or escape characters

### Requirement: Approval types, never executes
Only an unmodified lowercase `y` press MUST accept a pending confirm. Accepting MUST write the validated command into the target pane and nothing else: no Enter, no newline after the command, no carriage return, in every approval mode, except a model's command in `run` mode, which `y` runs (see pane-execution). Only `n` and Esc MUST decline (nothing is written). `Y`, Enter, a modified `y` and every other key MUST NOT answer: they are swallowed and the confirm stays pending (see modal-input, Approval keys), and a swallowed key, a paste and an answer key that arrives before the prompt is armed MUST show a notice (`Answer the pending confirm first`; `Prompt just opened: answer again in a moment` for the unarmed answer; in the batch review `y` keeps its own hint in the view instead) unless the footer already says something else; a modifier alone and a Repeat event MUST NOT. Repeat and Release events MUST NOT answer. One accept MUST produce exactly one write; a second `y` after the confirm closed MUST do nothing. There MUST be no setting, key or flag that skips the confirm of the run action, and no "always allow". Two paths write without this confirm, both for a model `run_in_pane` call and both running the same validation and rechecks: in a chat in `auto` mode the command is typed and never followed by Enter (see agent-tools, Chat approval mode); in a chat in `run` mode a command that passes the pane-execution grammar, flag allow-list and path policy is typed and followed by Enter in one write, or a model's command the user approves with `y` on this confirm is run the same way; those are the only ways lazarobox ever sends Enter on behalf of a model. In `ask` and `auto`, and for a command `y` cannot run, `y` types it with no Enter.

#### Scenario: y types without Enter [auto]
- GIVEN a pending confirm for `cd ~/dev/curso-rust` on pane 2
- WHEN `y` is pressed
- THEN exactly one WritePty addressed to pane 2 is emitted, its bytes end with the command text (or the end of the bracketed paste) and contain no `\r` or trailing `\n` outside the paste

#### Scenario: y never presses Enter in run mode [auto]
- GIVEN a chat in `run` mode with a pending confirm for the off-list command `git status`
- WHEN `y` is pressed
- THEN the write holds the command and no `\r`

#### Scenario: Decline writes nothing [auto]
- GIVEN a pending confirm
- WHEN `n` and Esc are pressed in separate runs
- THEN no WritePty is emitted and the confirm is closed each time

#### Scenario: Other keys are swallowed [auto]
- GIVEN a pending confirm
- WHEN `Y`, Enter, Space and Ctrl+y are pressed
- THEN no WritePty is emitted, the confirm is still pending and the footer says `Answer the pending confirm first`

#### Scenario: Repeat does not answer [auto]
- GIVEN a pending confirm
- WHEN a Repeat event for `y` arrives
- THEN the confirm is unchanged and nothing is written

#### Scenario: One accept, one write [auto]
- GIVEN a confirm accepted with `y`
- WHEN `y` is pressed again
- THEN no further WritePty is emitted

#### Scenario: User run action never runs [auto]
- GIVEN a chat in `run` mode and the run action used on the bash block `ls`
- WHEN the confirm opens and `y` is pressed
- THEN the command is typed with no `\r`, although `ls` is on the safe list

#### Scenario: Shell stays unexecuted [manual, Kitty]
- GIVEN a bash block `echo hi` and an idle shell pane
- WHEN the confirm is accepted
- THEN `echo hi` appears on the shell's input line, is not executed, and runs only after the user presses Enter in that pane

### Requirement: Command validation
Before a confirm opens and again at accept time, the command MUST be validated and, when it fails, REFUSED (never silently cleaned): the user and the model are told it was refused and nothing is written. A command MUST be refused when it is empty or blank after removing trailing newlines, when it holds ESC, any C0 or C1 control other than `\n` and `\t`, DEL, bidi controls or other format characters (see the output sanitizer in chat-engines), or when it exceeds the length cap (pinned by design). Trailing newlines and trailing blanks MUST be removed so no Enter is implied. The text shown in the prompt MUST be exactly the text that will be written, rendered visibly (control characters are never drawn raw).

#### Scenario: Escape sequence refused [auto]
- GIVEN a command `ls\u{1b}[31m` supplied by a tool call
- WHEN it is validated
- THEN it is refused, no confirm opens and no WritePty is emitted

#### Scenario: Embedded paste terminator [auto]
- GIVEN a command `echo x\u{1b}[201~; rm -rf ~` (an early end of the bracketed paste)
- WHEN it is validated
- THEN it is refused because of the ESC, and the same text without the ESC (`echo x[201~`) is valid and written as plain text

#### Scenario: Other controls refused [auto]
- GIVEN commands holding `\u{07}`, `\u{00}`, `\u{7f}`, `\u{9b}`, a lone `\r`, and U+202E
- WHEN each is validated
- THEN each is refused

#### Scenario: Newline and tab allowed [auto]
- GIVEN the command `for f in *; do\n\techo $f\ndone`
- WHEN it is validated with bracketed paste on
- THEN it is accepted unchanged

#### Scenario: Trailing newline removed [auto]
- GIVEN the command `cd /tmp\n\n`
- WHEN it is validated
- THEN the command is `cd /tmp` and the prompt shows `cd /tmp`

#### Scenario: Empty and over-long [auto]
- GIVEN an empty command, a blank command, and one over the cap
- WHEN each is validated
- THEN each is refused

#### Scenario: Prompt shows the exact bytes [auto]
- GIVEN a command with a tab and a newline
- WHEN the confirm is rendered
- THEN the tab and newline are shown visibly and the written bytes equal the validated command

### Requirement: Write respects bracketed paste
The write MUST be one atomic paste of the validated command. With bracketed paste on in the target pane, it MUST be framed as one bracketed paste (start marker, command, end marker) so a multi-line command is not run line by line. With bracketed paste off, a single-line command MUST be written as plain text, and a command with a newline or a tab MUST be refused with a notice (without the framing the shell would execute or complete as it reads). The framing MUST be decided from the target pane's state at accept time, not at prompt time.

#### Scenario: Multi-line with bracketed paste on [auto]
- GIVEN the command `a\nb` and bracketed paste on in pane 2
- WHEN `y` is pressed
- THEN one WritePty carries start marker, `a\nb`, end marker, and no Enter

#### Scenario: Multi-line without bracketed paste [auto]
- GIVEN the command `a\nb` and bracketed paste off in pane 2
- WHEN `y` is pressed
- THEN nothing is written and the notice says the shell cannot take a multi-line command safely (`a command with a tab` for `a\tb`)

#### Scenario: Single line without bracketed paste [auto]
- GIVEN `cd /tmp` and bracketed paste off
- WHEN `y` is pressed
- THEN one WritePty carries exactly `cd /tmp`

#### Scenario: State read at accept time [auto]
- GIVEN a confirm opened with bracketed paste on, and the shell turned it off before `y`
- WHEN `y` is pressed with a multi-line command
- THEN the write is refused

#### Scenario: Real shells [manual, Kitty]
- GIVEN bash, zsh and fish panes
- WHEN a two-line command is accepted in each
- THEN it appears as an editable two-line buffer in each and none of it runs until Enter

### Requirement: Accept-time rechecks
At accept time, before any byte is written, the target MUST be rechecked: the pane MUST still exist, MUST still be a shell pane of the same tab, and MUST NOT be on the alternate screen (a full-screen app such as nvim, htop or a pager). When a recheck fails the write MUST be refused with a notice naming the reason, and the confirm MUST close (with the task board open, where the pane is out of sight, an alternate screen is checked first and the confirm MUST stay: see task-board); no byte is written to any other pane. When the target pane was closed while the confirm was pending, `y` MUST be refused and the cycle key MAY select another shell pane; a command is never redirected to another pane without the prompt naming it.

#### Scenario: Full-screen app refused [auto]
- GIVEN a pending confirm on pane 2 and pane 2 enters the alternate screen
- WHEN `y` is pressed
- THEN nothing is written and the notice says pane 2 runs a full-screen app

#### Scenario: Pane closed before approval [auto]
- GIVEN a pending confirm on pane 2 and pane 2's shell exits before the user answers
- WHEN `y` is pressed
- THEN no WritePty is emitted to any pane, the notice says the pane is gone, and no panic occurs

#### Scenario: Closed pane then cycle [auto]
- GIVEN the same race with pane 1 still open
- WHEN `p` is pressed and the prompt names pane 1, then `y` is pressed
- THEN one WritePty is addressed to pane 1 only

#### Scenario: Never redirected silently [auto]
- GIVEN a pending confirm on pane 2 and focus moves to pane 3
- WHEN `y` is pressed
- THEN the write, if any, is addressed to pane 2

#### Scenario: Stale events after close [auto]
- GIVEN a closed target pane
- WHEN a late output or exit event for it arrives while the confirm is pending
- THEN it is ignored with no panic

#### Scenario: Half-typed line [design-confirm]
- GIVEN the target shell has user text on its input line
- WHEN the confirm is accepted
- THEN the behaviour pinned by design (refuse, or type after the existing text with the prompt warning about it) applies, and the prompt text says which

### Requirement: A full-screen app in the target pane
When a model's `run_in_pane` is asked and the pane it is bound for is on the alternate screen, the prompt MUST be aimed at another shell pane of the same tab that is free: not ended, not an update or terminal-agent pane, not on the alternate screen, able to take the command, with no run in progress, no unsent or half-typed line, its line editor reading (the shell has bracketed paste on, which it turns off while a command, a `read` or a loop runs; a shell that never turns it on is never free), and its shell holding the terminal at the reading taken for this ask. The prompt MUST name that pane, show and check its folder and never the old one, and say that the usual pane runs a full-screen app. A moved command MUST wait for `y` in every approval mode. At `y`, when the target of a moved command is on the alternate screen (the prompt MUST then say it cannot run there), or is the pane the move chose and no longer has bracketed paste on, nothing MUST be written, the prompt MUST stay open and a notice MUST say so; this holds too for a prompt asked again after a refused write. When no shell pane is free, the prompt MUST offer a new shell pane; while the task board is open the offer MUST wait, and no shell is opened behind it. Only on `y` a shell MUST open beside the chat (below it when the chat is too narrow) in the chat's folder, with the keys left on the chat. The command MUST be written there only on evidence that the shell's line editor is reading: the shell turned bracketed paste on, holds the terminal and is quiet. Output alone, or echo off, is not evidence. A question an rc file reads with the line editor (`read -e`, `vared`) turns bracketed paste on and cannot be told from the prompt. The checks that decide whether `y` runs or only types (policy, multi-line, locale, unreadable folder) MUST word the offer and MUST be the ones applied in the new shell. Nothing MUST be written, and the call MUST end as denied with the reason, when: the layout has no room for the pane; there is no such evidence within 15 s (the pane stays open; when the shell printed, is quiet, holds the terminal and never turned bracketed paste on, the reason MUST say so and that lazarobox cannot tell it is at its prompt); any key, paste or mouse input of the user reaches that pane first; the shell is in a folder whose real path is not that of the folder the prompt showed (the user is told the folder); folders that read differently cannot be compared within 5 s (the disk MUST be read off the event loop); or the pane closes. While a pane of the chat's own tab opened this way is open, has never turned bracketed paste on and the user has sent it no input, no other shell MUST be offered, the prompt MUST say why, and that pane MUST NOT be the default target while another shell is there. The offer MUST be one stop of the `p` cycle. `p` MUST skip panes that cannot take the command. Every other refusal keeps its behaviour. Workers and the orchestrator's coordinator do not get `run_in_pane`.

#### Scenario: Idle shell beside nvim [auto]
- GIVEN a chat in `run` mode, nvim in the last used shell and a second shell at its prompt
- WHEN the model asks to run `ls`
- THEN a prompt names the second pane and its folder, nothing is written before `y`, and `y` runs it there

#### Scenario: No free shell [auto]
- GIVEN nvim in the only shell of the tab
- WHEN the model asks to run a command and the user presses `y`
- THEN a shell opens in the chat's folder, the chat keeps the keys, and the command runs once that shell's line editor is reading

#### Scenario: Shell that never gets ready [auto]
- GIVEN an accepted offer of a new shell
- WHEN its rc file asks with a `read` that does not use the line editor, or it shows no ready prompt within 15 s
- THEN nothing is written, the pane stays open, the call is denied with the reason and the user sees a notice

#### Scenario: Shell with no bracketed paste [auto]
- GIVEN a command that was denied because the new shell showed no bracketed paste, its pane still open
- WHEN the model asks to run a command again with no free shell
- THEN no new shell is offered and the prompt says why

#### Scenario: The user gets there first [auto]
- GIVEN an accepted offer of a new shell that is not ready
- WHEN the user presses Enter or Ctrl+C in it
- THEN the command is never written there and the call is denied

### Requirement: Confirm lifecycle
A chat pane MUST have at most one pending confirm. The confirm MUST be closed (nothing written) when its chat pane is closed, when the stream that requested it is cancelled, when tools are turned off, and when the app quits. Opening a second confirm while one is pending MUST replace nothing: the new request is refused with a notice. A confirm MUST survive mode changes, focus changes and tab switches of its chat pane, and `y` MUST reach it only while that chat pane is focused in TERMINAL.

#### Scenario: Close pane cancels [auto]
- GIVEN a pending confirm in a chat pane
- WHEN the chat pane is closed
- THEN the confirm is gone and no WritePty is emitted

#### Scenario: Survives a tab switch [auto]
- GIVEN a pending confirm and a switch to another tab and back
- WHEN the chat pane is shown
- THEN the same confirm is pending and unanswered

#### Scenario: Second request refused [auto]
- GIVEN a pending confirm
- WHEN the run action is used again
- THEN the pending confirm is unchanged and a notice says one is already open

#### Scenario: Keys elsewhere do not answer [auto]
- GIVEN a pending confirm in chat pane A and focus on a shell pane
- WHEN `y` is pressed
- THEN `y` goes to the shell pane's PTY as normal input and the confirm stays pending

### Requirement: No output capture
Outside `run` mode the system MUST NOT read back what the command printed, and MUST NOT send any pane output to the model. The outcome of a run action, and of a command typed with `y` or in `auto`, is a system line only (`sent to pane N; press Enter there to run it` or `cancelled`), which is never stored and never sent to the model. The only capture is that of a command run in `run` mode under pane-execution: its bounded, redacted, wrapped output goes to the model as the tool result (see pane-execution) and is never stored beyond the transcript row rules of chat-pane. The run action of the user never captures.

#### Scenario: Outcome line only [auto]
- GIVEN an accepted confirm
- WHEN the pane produces output
- THEN the transcript holds only the outcome system line and the next request's history holds no pane output

#### Scenario: Auto captures nothing [auto]
- GIVEN a command typed in `auto`, then run by the user pressing Enter, with output
- WHEN the next request is built
- THEN the history holds no pane output

#### Scenario: Run mode captures [auto]
- GIVEN a chat in `run` and `ls` run through pane-execution
- WHEN the run settles
- THEN the bounded wrapped output is the tool result and nothing else of the pane is read
