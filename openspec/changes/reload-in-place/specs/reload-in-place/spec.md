# Reload In Place Specification

## Purpose

Replace the running lazarobox with the newly installed binary in the same process, after an update, without stopping what runs in the panes (issue #598; owner: "y el dos si es posible hacerlo creo que además nos beneficia más que no tener que parar todo lo que se está haciendo para la actualización"). Scope 2 keeps each pane's process and screen; scope 1 (the stepping stone and the fallback) keeps the tabs, layout and folders and starts new shells. Slice tags: [S1] reload state and layout, [S2a] the way out and the `run` split, [S2b] `__adopt`, `exec` and the terminal, [S2c] busy check, [S2d] the panes of scope 1, [S2e] the key, [S3] screen snapshot, [S4] PTY freeze and adoption, [S5a] watcher teardown, [S5b] adoption, [S6] fallbacks and scope 2 turned on, [S7] macOS (deferred). Scenario tags: [auto] = `cargo test` (pure, fake PTY, or a unix PTY with a real `exec` of the test binary); [manual] = real terminal. Items marked "owner, 2026-12-16, Open question N" follow an answer of design.md's open questions that the owner approved that day.

Naming: the reload state is unrelated to the orchestrator's `handoff` module (src/app/handoff.rs), which saves a run's handoffs to engram.

Terms: "old process" = lazarobox before `exec`; "new process" = the same process after `exec` of the new binary; "reload state" = the state the old process passes to the new one (design D3); "live pane" = a PTY pane whose child has not been reaped.

## Requirements

### Requirement: Reload starts only from a probed, trusted new binary [S2b]
A reload MUST run the binary at the path lazarobox was started from (the install path recorded at start-up), and only when, at the moment of the reload, that path still resolves to the same place, passes the same trust rule as the `cargo` the update runs, and the binary answers `__adopt --formats` within 5 seconds with its own version, which MUST be the one the update installed, and a list that contains the reload state format version of the running lazarobox. The file that runs MUST be the file that answered (same device, inode, size and modification time). Otherwise nothing MUST be stopped or changed, and the reason MUST be shown: `X.Y.Z cannot reload in place: quit and start it again` for a binary without `__adopt` or one that lists no format, else `reload refused: <reason>`.

#### Scenario: A binary from before this change [auto]
- GIVEN the installed binary answers `unknown command '__adopt'` with exit 2
- WHEN the reload is asked
- THEN the footer reads `0.9.0 cannot reload in place: quit and start it again`, no process is signalled and every pane keeps running

#### Scenario: The running binary's path is unknown [auto]
- GIVEN a lazarobox that could not resolve its own path at start-up
- WHEN the reload is asked
- THEN it is refused with `reload refused: the path of the running lazarobox is not known`

#### Scenario: Another version at the path [auto]
- GIVEN an update that installed `1.63.0` and a file at the path that answers `lazarobox-shell 1.62.1`
- WHEN the reload is asked
- THEN it is refused with `reload refused: <path> is 1.62.1, not the installed 1.63.0` and nothing changes

#### Scenario: The file changed after the probe [auto]
- GIVEN a binary that passed the probe and was then replaced
- WHEN the reload goes on
- THEN the replaced file is not run

#### Scenario: Format not supported [auto]
- GIVEN the new binary lists only format `2` and the running lazarobox writes `1`
- WHEN the reload is asked
- THEN it is refused and nothing changes

### Requirement: Busy refuses the reload with a visible reason [S2c]
In both scopes the reload MUST be refused, with nothing changed, while any chat has an approval pending, a command running for it, the model answering or a compaction running, writes staged or proposed, a note being saved, a note, a summary or a question about a note open, its folder still being chosen, a message waiting to be sent, messages not yet stored or in no history, the interrupted-runs read still answering a key pressed meanwhile (`RunsRead::Recovering` with a `pending` key), orchestrator run bookkeeping held for a pane (a goal before its first worker, a resume or the reply a resumed run waits for), a connector line waiting for its shell to speak, or a live orchestrator run (any active run of an orchestrating chat: its coordinator turn, its worker turns, or the time between them) or orchestrator handoffs still being saved to engram (a save awaiting engram's answer, or a run waiting for its project); while a download, an install, an update, a model delete, a feedback send, a connector's link or check, git work of the task board or a write of the project's notes or tasks is in flight; and, in scope 2, while the managed llama-server is answering another lazarobox [S5a] or while a pane does not take its queued input within 500 ms. None of the run bookkeeping or connector lines is carried in the reload state. The first reason MUST be shown as `reload refused: <reason>` naming the pane for a chat (`chat 3: the model is answering`). An idle chat with history MUST NOT refuse the reload (owner, 2026-12-16, Open question 3). The check MUST run when the reload is asked and again when it goes on (after `y` in scope 1, after the new binary answered in scope 2) and when the history answers [S2e], and what only the runtime knows (a run that just started, a staged batch not shown yet, task git, project writes) MUST be checked there before anything is stopped. Before that, everything the chats have to store MUST have been written: without an answer from the history within 2 seconds the reload MUST be refused with `the chat history is still being written`. While the history is awaited the footer MUST read `Saving the chats before the reload…`, and any key, click or paste MUST cancel the reload, do nothing else and show `reload cancelled`. When the history answers, the check MUST run once more and the reload MUST go on in that same step, with no event handled in between. A form that opened by itself meanwhile (an issue draft at the end of a turn) MUST cancel the reload too and keep its text. Until the reload is accepted nothing MUST be closed, stopped, discarded or sent to engram. An open menu with no unsaved changes does not refuse: it MUST stay open until the reload is accepted and is gone after it; an open menu with an unsaved draft MUST refuse the reload with `reload refused: save or discard the menu changes first`, keep the menu open with its draft, and discard nothing.

#### Scenario: A chat is answering [auto]
- GIVEN chat pane 3 streaming an answer
- WHEN the reload is asked
- THEN the footer reads `reload refused: chat 3: the model is answering` and the turn goes on

#### Scenario: An idle chat with history [auto]
- GIVEN an idle chat pane with 12 stored messages and the draft `and then`
- WHEN the reload is asked
- THEN it is not refused, and after it the pane shows the same conversation with the draft `and then`

#### Scenario: A live orchestrator run [auto]
- GIVEN an ORCH pane whose run has a worker running
- WHEN the reload is asked
- THEN it is refused with `chat <n>: an orchestrator run is live`, no worker is stopped and the run goes on

#### Scenario: A run between turns [auto]
- GIVEN an ORCH pane whose run has no worker running and waits for the user's reply
- WHEN the reload is asked
- THEN it is refused with `chat <n>: an orchestrator run is live`

#### Scenario: Run handoffs still being saved [auto]
- GIVEN an ORCH pane whose run has ended but whose last handoff save to engram has no answer yet
- WHEN the reload is asked
- THEN it is refused with `chat <n>: an orchestrator run is still saving its handoffs to engram`, and asked again after the answer or after 5 seconds it is not refused for that reason

#### Scenario: The run store is still being read [auto]
- GIVEN the interrupted-runs read is `Recovering` with a key pressed in pane 3 waiting
- WHEN the reload is asked
- THEN it is refused with `chat 3: the run store is still being read`, and asked again after the store answered it is not refused for that reason

#### Scenario: A run is about to start or resume [auto]
- GIVEN pane 3 holds a goal for a run that has no worker yet, then a resume not yet closed, then a reply a resumed run awaits
- WHEN the reload is asked in each case
- THEN each is refused with `chat 3: a run is about to start or resume`, and a stored interrupted run offered for resume does not refuse

#### Scenario: A connector line waits for its shell [auto]
- GIVEN a connector line typed into a new tab's shell that has not spoken yet
- WHEN the reload is asked
- THEN it is refused with `pane <n>: a command is waiting for its shell`, nothing is typed twice, and after the line was typed it is not refused for that reason

#### Scenario: An unsaved menu draft [auto]
- GIVEN the menu open on `Updates` with `Notify` changed and not saved
- WHEN the reload is asked
- THEN the footer reads `reload refused: save or discard the menu changes first`, the menu stays open and the draft still shows the change

#### Scenario: A clean menu does not refuse [auto]
- GIVEN the menu open with no change to any row
- WHEN the reload is asked and nothing else is busy
- THEN the reload goes on, and after it no menu is open

#### Scenario: Busy again at the answer [auto]
- GIVEN the `Restart?` prompt open and nothing busy when it was opened
- WHEN chat 3 starts a turn and then `y` is pressed
- THEN the menu's footer reads `reload refused: chat 3: the model is answering`, the turn goes on and no pane was stopped

#### Scenario: A key while the history is awaited [auto]
- GIVEN `y` pressed and the history not answered yet
- WHEN a key is pressed and the answer arrives after it
- THEN the footer reads `reload cancelled`, no chat got the key, and nothing is reloaded

#### Scenario: Busy when the history answers [auto]
- GIVEN `y` pressed with nothing busy, and a turn of chat 3 that starts before the history answers
- WHEN the answer arrives
- THEN the footer reads `reload refused: chat 3: the model is answering`, and the messages of that turn are stored

#### Scenario: A history that does not answer [auto]
- GIVEN a store that is held for longer than 2 seconds
- WHEN the reload goes on
- THEN it is refused with `the chat history is still being written`, and the messages are in the history once the store is free

#### Scenario: A question about a note is open [auto]
- GIVEN chat pane 3 asking whether a note replaces another, in the middle of a turn
- WHEN the reload is asked
- THEN it is refused with `chat 3: a note question is open`, not with `the model is answering`

#### Scenario: A worktree is being created [auto]
- GIVEN a task whose worktree `git` is creating, with the task board closed
- WHEN the reload is asked
- THEN it is refused with `a task's git work is still running`, the `git` goes on, and after it ends the reload is not refused for that reason

#### Scenario: A connector is being linked [auto]
- GIVEN the menu open with a connector's link session waiting
- WHEN the reload is asked
- THEN it is refused with `a connector is being linked or checked`, and the menu and the session stay

#### Scenario: An ended run is not busy [auto]
- GIVEN an ORCH pane whose run ended and whose saves are all answered or given up, and an interrupted run offered for resume
- WHEN the reload is asked
- THEN it is not refused for the run

### Requirement: Reload state file [S1]
The reload state MUST be readable only through a descriptor that survives `exec`: on Linux an anonymous memory file with no name; elsewhere a file created with `O_EXCL|O_NOFOLLOW` and mode 0600 in lazarobox's 0700 private run folder and unlinked before `exec`. It MUST start with the magic `LAZAROBOX-RELOAD-STATE`, a format version and the writer's version, and hold the process id, the creation time, the host terminal's size, the start folder, the tabs (layout tree, weights, focus, zoom, last shell), the next pane id, and each pane: kind (`shell`, `job`, `ended`, `agent`, `chat`), size, folder, and for scope 2 the master descriptor number, child pid and start time and a screen snapshot; for a chat its conversation id, folder, draft, ORCH flag, task, loadout and an approval mode stricter than the config's; for an agent its program, repository, worktree and task; for an ended pane what ran (an update with its version and result, or an agent with its task, its exit status and signal when known, and whether it was stopped from the board), whether its mark is already shown, and in scope 1 its text; and the pane sessions the quit prompt names. That text MUST be plain, with no control characters, at most 256 KiB per pane, and scope 1 MUST hold no screen text of any other pane. It MUST NOT hold the environment, tokens, secrets, chat messages, approvals or anything the user granted to a chat. The new process MUST refuse a reload state with another magic, a format version it does not list, another process id, ids or a layout that do not match, an agent program it does not know, a loadout it cannot read, a scope it does not implement, older than 30 seconds, larger than 64 MiB, not owned by its user or with group or other permission bits; it MUST NOT write it, and it MUST keep the descriptor open until adoption has fully succeeded, closing it then. The writer MUST set the mode to 0600 with `fchmod` before sealing, because `memfd_create` creates the file with mode 0777.

#### Scenario: Round trip [auto]
- GIVEN two tabs, one with a vertical split of a shell and a chat, the other zoomed on an ended pane
- WHEN the reload state is written and read back
- THEN tabs, weights, focus, zoom, last shell, next pane id, kinds, folders, conversation id and draft are equal

#### Scenario: Refused reload states [auto]
- GIVEN a reload state with the wrong magic, then format `9`, then another pid, then 31 seconds old, then a truncated blob
- WHEN each is read
- THEN each is refused with its reason and nothing in it is used

#### Scenario: A memfd passes its own mode check [auto, linux]
- GIVEN a reload state written to a memfd
- WHEN `fstat` is read on it before and after the writer finishes
- THEN the mode is `0o100600` after, owner is the process's uid, it carries the seals, and the reader accepts it; a memfd left at `0o100777` is refused

#### Scenario: Never named on Linux [auto, linux]
- GIVEN a reload in progress
- WHEN the private run folder is listed just before `exec`
- THEN it holds no reload state file

#### Scenario: A folder that is not text [auto]
- GIVEN a pane whose folder name holds the byte `0xff`
- WHEN the reload state is written and read back
- THEN the folder is the same bytes

### Requirement: Only the kept descriptors cross exec [S4]
Before `exec`, close-on-exec MUST be cleared only on the master of each live pane, the reload state descriptor and, on Linux, a read-only descriptor of the running binary; every other descriptor MUST stay close-on-exec, in the real binary with its history, sockets and caches open too [S2b]. If clearing fails for one of them, or `exec` fails, the flags MUST be set back and the reload abandoned. No kept descriptor MUST reach a pane child.

#### Scenario: The real binary opens nothing that leaks [auto, linux]
- GIVEN the real binary running on a PTY with a chat open and the history on
- WHEN the flags of its descriptors are read
- THEN every one but 0, 1 and 2 is close-on-exec

#### Scenario: Descriptor list after exec [auto, linux]
- GIVEN a test process with one shell pane that execs itself through the reload path
- WHEN its descriptors are listed after `exec`
- THEN they are 0, 1, 2, the master, the reload state and the old-binary descriptor, and nothing else

### Requirement: Scope 1 restarts keeping the layout [S2d, S2e]
In scope 1 the old process MUST ask first, as quit does, naming the agents (owner, 2026-12-16, Open question 6) and the jobs still running in the panes (`Restart? still running: sleep 77 (y/n)`), with the menu still open under the prompt; any answer but `y` MUST go back to that menu with nothing changed; on `y`, once the reload is accepted, it MUST save the chats and stop the panes and every child it started as quitting does, without restoring the host terminal, then `exec` the new binary with the reload state. The new process MUST rebuild the same tabs, layout, focus and zoom, start a new shell in each shell pane's last folder (falling back as a new pane does when the folder is gone), reopen each chat pane's conversation in its folder with its draft by the rules of a resume (owner, 2026-12-16, Open question 7), start a shell in an agent pane's worktree with the line `<program> ended with the restart; launch it again from the task board` (owner, 2026-12-16, Open question 6), keep a pane whose program had already ended as an ended pane (next requirement), open a new chat with its draft for a chat that had no conversation yet, never type a connector's line again, and show `restarted with X.Y.Z: the shells started again`. The jobs left running MUST be named in the new process's first notice instead of on stderr.

#### Scenario: Layout and folders come back [auto]
- GIVEN two tabs: shells in `/w/a` and `/w/b` split side by side, and a chat on conversation 812
- WHEN scope 1 runs through the reload state
- THEN the new app has the same tabs and split, the shells are spawned in `/w/a` and `/w/b`, and the chat shows conversation 812

#### Scenario: An agent pane after a restart [auto]
- GIVEN a pane running `claude` for task 17 in its worktree
- WHEN scope 1 runs
- THEN the prompt reads `Restart? still running: claude (y/n)`, and after `y` the pane holds a shell in that worktree with `claude ended with the restart; launch it again from the task board`, and no `claude` was started

#### Scenario: No at the prompt [auto]
- GIVEN the menu on `Updates` and the `Restart?` prompt open
- WHEN `n` is pressed
- THEN the menu is open on `Updates`, and no pane, chat or child was touched

#### Scenario: A chat with only a draft [auto]
- GIVEN a chat pane with no message sent and the draft `and then`
- WHEN scope 1 runs
- THEN the pane is a chat in the same folder with the draft `and then`, and no conversation was resumed

#### Scenario: A chat whose folder is gone [auto]
- GIVEN a chat pane whose folder was deleted, with the draft `and then`
- WHEN scope 1 runs
- THEN the folder picker opens in that pane, as for a resume, and the draft is kept

#### Scenario: Jobs are named [auto]
- GIVEN a pane that started `sleep 77 &`
- WHEN scope 1 is asked
- THEN the statusline reads `Restart? still running: sleep 77 (y/n)`, and after `y` the new process's notice names `sleep 77`

### Requirement: Ended panes stay, marked, until the user closes them [S1, S2d, S5b]
A pane that is still open although its program had ended before the reload (a task's agent, however it ended; a failed update tab; a finished update in the last pane of the app) MUST come back in its place as an ended pane, in both scopes (owner, 2026-12-16, Open question 11). It MUST keep its record: the program, the exit status, the signal, whether it was stopped from the board, and the task, or the update's version and result. It MUST keep the mark it had, and MUST NOT get another one, however many reloads follow. In scope 2 it MUST show its restored screen with its history. In scope 1 it MUST show its screen and its scrollback as plain text, without colours, the newest rows first to be kept within the bound; when older rows are dropped its first row MUST say `[older scrollback not kept by the reload]`. No process MUST be started or adopted for it. It MUST behave as an ended pane does without a reload (agent-launch "The pane of an ended terminal agent stays"): the notice for a key, no command written to it, `(ended)` in `list_panes`. It MUST NOT refuse the reload nor be named by the `Restart?` prompt. Only the user closes it, with the key and the question that close any pane. An ended agent's tile MUST still be on the task board, as done, failed or cancelled. A pane whose agent was adopted and ends after the reload MUST stay and be marked too.

#### Scenario: A failed update tab [auto]
- GIVEN the tab of a failed update showing `The update did not finish (error 101)`, then a later update installed
- WHEN scope 1 runs
- THEN that tab shows the same text with that line once, and no process was started for it

#### Scenario: Finished agents [auto]
- GIVEN three kept panes of `claude`: one that exited with code 0, one killed by SIGTERM and one stopped from the board
- WHEN scope 1 runs
- THEN they show their text and `[claude finished (exit code 0)]`, `[claude was killed (Terminated)]` and `[claude stopped from the board]`, each once, and the board shows their tiles as done, failed and cancelled

#### Scenario: Only the user closes it [auto]
- GIVEN the pane of a finished `claude` after a reload, with another tab open
- WHEN a letter is typed in it, and then `Ctrl+Space w q` and `y` are pressed
- THEN the letter shows `Ctrl+Space w q closes this pane · claude finished, nothing runs here`, `Close pane? (y/n)` is asked, and the pane closes

#### Scenario: A second reload [auto]
- GIVEN an ended pane that came back from a reload
- WHEN it is reloaded again
- THEN its text and its record are the same and the mark is there once

#### Scenario: More text than is kept in scope 1 [auto]
- GIVEN a kept agent pane whose scrollback and screen hold more than 256 KiB of text
- WHEN scope 1 runs
- THEN the pane has the newest rows and the mark, and its first row says `[older scrollback not kept by the reload]`

#### Scenario: An ended pane in scope 2 [auto]
- GIVEN a kept agent pane with coloured text and more output than its screen holds
- WHEN scope 2 runs
- THEN it shows the same screen, colours and history with one mark, and no descriptor was kept for it

#### Scenario: An agent that ends after the reload [auto, unix PTY, real exec]
- GIVEN an agent pane adopted in scope 2
- WHEN its process is killed by SIGTERM
- THEN its pane stays with `[claude was killed (Terminated)]`

### Requirement: A reload never widens a chat [S2d]
After a reload of either scope a chat MUST NOT be able to do more than before it (owner, 2026-12-16, Open question 10): the tool caps of the task it was launched for MUST still hold, and `ask` chosen over a configured `run` MUST still be `ask`. Nothing the user granted to the chat MUST survive: write, command and GitHub grants, the drive write permission, auto-apply and `run` chosen over a configured `ask` all end, as in a resume.

#### Scenario: A task's caps hold [auto]
- GIVEN a chat launched with a loadout that leaves out `run_command`
- WHEN it is reloaded and the model asks for `run_command`
- THEN the tool is refused as before the reload

#### Scenario: Grants end [auto]
- GIVEN a chat with `/write` granted and auto-apply on
- WHEN it is reloaded
- THEN the next write asks again and auto-apply is off

### Requirement: Scope 2 keeps the panes running [S5b]
In scope 2 every live pane's child MUST keep running across the reload with the same pid, and its output written during the reload MUST NOT be lost: the old process stops its readers at a freeze point, draws what they read, and leaves the rest in the PTY. The new process MUST adopt each live pane whose pid still has the recorded start time, report its exit as before (with the exit status for a `job` or `agent` pane, and an agent still linked to its task; owner, 2026-12-16, Open question 6), and show `reloaded to X.Y.Z`. Children that are not panes (chat engines, MCP servers, the managed llama-server, probes) MUST be stopped before `exec` as quitting stops them, and start again on demand.

#### Scenario: A shell survives [auto, unix PTY, real exec]
- GIVEN a shell pane that printed `BEFORE`
- WHEN the reload runs and the new process writes `echo AFTER-$((40+2))` to the adopted pane
- THEN the pid is unchanged, the screen shows `BEFORE` and then `AFTER-42`, and `exit 7` is later reported as the pane's exit

#### Scenario: Output during the reload [auto, unix PTY, real exec]
- GIVEN a pane running `sh -c 'sleep 0.2; echo LATE'`
- WHEN the reload freezes its reader before `LATE` is written
- THEN the new process shows `LATE` once

#### Scenario: nvim keeps running [manual]
- GIVEN nvim open on a file in one pane and `sleep 300 &` in another
- WHEN the reload runs
- THEN nvim redraws the same file at the same place, `jobs` in the second pane still lists `sleep 300`, and `echo $LAZAROBOX` prints the same pid as before

### Requirement: The watcher stops nothing during a reload [S5a]
Before `exec`, every process group on the watcher's list MUST have been stopped and taken off it, and the MCP session sockets removed; if a group is still listed after one more stop, `exec` MUST NOT run and the reload fails as a failed `exec` does, with `something lazarobox started is still running`. The old watcher MUST end on `exec` without signalling any group, and the new process MUST start its own watcher. Pane shells are never on the list.

#### Scenario: Empty list at exec [auto]
- GIVEN a running MCP server listed with the watcher
- WHEN the reload reaches `exec`
- THEN the server was stopped and unlisted first, and the watcher exits on its stdin's end having signalled nothing

### Requirement: The host terminal stays usable [S2b]
The old process MUST NOT restore the host terminal before `exec`: raw mode and the alternate screen stay on. It MUST pass the host terminal's mode from before raw mode apart from the reload state, so that a state that cannot be read does not lose it; the new process MUST set it back immediately before entering raw mode again, re-enter its terminal modes and redraw the whole screen. After a reload, quitting MUST leave the host terminal as it was before lazarobox started. Whatever fails in the new process before that (the arguments, the state, a panic), it MUST either start with one new shell and the notice `reload failed: the panes could not be kept (<reason>)`, or put the host terminal back as it was before lazarobox, print the reason on stderr and exit with code 1. A scope 2 state with the fallback follows "Failures never lose panes silently" instead.

#### Scenario: A state that cannot be read [auto, unix PTY, real binary]
- GIVEN a raw terminal and the new binary started with a closed state descriptor, then a state of another process, then one 31 seconds old
- WHEN each starts and is then quit
- THEN each shows one shell and the notice with its reason, and the terminal's mode after the quit is the one from before lazarobox

#### Scenario: A panic before the first screen [auto, unix PTY, real exec]
- GIVEN a raw terminal and a new process that panics before it draws, and again when it starts afresh
- WHEN it ends
- THEN the terminal is on its main screen with its first mode, the reason is on stderr and the exit code is 1

#### Scenario: Cooked mode after quitting [manual]
- GIVEN `stty -a` noted before starting lazarobox
- WHEN lazarobox is reloaded, then quit
- THEN `stty -a` prints the same

### Requirement: Failures never lose panes silently [S6]
A refusal MUST change nothing. In scope 2 a failed `exec`, or any failure between the end of the event loop and `exec`, MUST keep the old process and every pane's child running (the old process adopts its own panes from its own reload state), and show `reload failed: <error>; still running X.Y.Z`. When the new process of a scope 2 reload cannot read the reload state or panics while adopting, on Linux it MUST run the old binary through its descriptor with the same reload state; elsewhere it MUST start with a single new shell and show and, after its next quit, print `reload failed: the panes could not be kept (<reason>)`. Adoption MUST be all-or-nothing in two passes: the new process MUST validate the whole state before it takes ownership of any master (a state-level failure fails the whole adoption; an entry whose pid or descriptor is invalid is only marked, and handled after the point of no return), and a failure after that point MUST NOT close a master or signal a child before the fallback has run; where there is no fallback, the loss MUST be shown as a visible notice. Before the point of no return (adoption fully succeeded, state descriptor closed) the new process MUST NOT start a reader or writer thread, read from, write to or resize any master, or open the chat store or any other file it might change the format of (owner, 2026-12-16, Open question 9), and it MUST keep close-on-exec cleared on every adopted master, the state descriptor and the old-binary descriptor; only after it may it set close-on-exec on the masters. The new process MUST keep the reload state descriptor open until adoption succeeded and the fallback MUST rewind it to offset 0 before `execveat`. A pane that cannot be adopted MUST stay shown with its last screen and the line `[the program in this pane ended during the reload]`. If the fallback `execveat` itself fails (provisional), the new process MUST NOT exit: it MUST keep every master open, show `reload failed and the previous lazarobox could not be restarted: <cause>; your shells are still running but not shown; quit to end them` on its first screen, print the same to stderr after quit, and end the children on quit as a normal quit does. When scope 1's `exec` fails after the teardown, or the history does not finish writing in its bound then, the old process MUST NOT exec and MUST rebuild the layout from its own reload state with new shells [S2a]; what the history had queued MUST still be written.

#### Scenario: exec fails [auto]
- GIVEN an `exec` that returns `ENOENT`
- WHEN the reload runs
- THEN the old process goes on with the same pid, every pane is live with the same child and screen, its descriptors are close-on-exec again, and the notice reads `reload failed: … ; still running 1.62.0`

#### Scenario: New binary cannot read the reload state [auto, linux, real exec]
- GIVEN a new binary that refuses the reload state
- WHEN it starts
- THEN the old binary runs again through its descriptor and adopts the panes

#### Scenario: The fallback reads the state again [auto, linux, real exec]
- GIVEN a new binary that read the whole reload state and then fails or panics while adopting
- WHEN it runs the old binary through its descriptor
- THEN the state descriptor was still open and is rewound to offset 0, and the old binary reads the same state and adopts every pane

#### Scenario: Adoption is all-or-nothing [auto, linux]
- GIVEN a reload state of three panes where pass 1 validates all and a panic happens while the second pane is being adopted
- WHEN the new process handles it
- THEN no master was closed and no child signalled, the first pane's threads are stopped, the old binary runs and all three panes are adopted there; on a platform without the fallback the notice `reload failed: the panes could not be kept (<reason>)` is visible on the first screen

#### Scenario: Nothing reads before the point of no return [auto, linux, real exec]
- GIVEN a reload state of two panes whose children keep writing, and a failure in pass 2 after the first handle is built
- WHEN the new process falls back to the old binary
- THEN no thread read either master, every byte the children wrote is still in the PTY and shows once in the old binary, and no master was resized

#### Scenario: The history is not migrated by a failed reload [auto, linux, real exec]
- GIVEN a new binary with a newer store schema that fails while adopting
- WHEN the old binary runs again
- THEN the chat store has its old schema and the history opens

#### Scenario: Close-on-exec stays cleared until success [auto, linux, real exec]
- GIVEN the new process in pass 2
- WHEN its descriptors' flags are read before and after the point of no return
- THEN the masters, the state descriptor and the old-binary descriptor are not close-on-exec before it, and after it the masters are close-on-exec and the other two are closed

#### Scenario: The fallback exec fails [auto, linux, real exec] (provisional)
- GIVEN a new process that cannot adopt and whose old-binary descriptor refuses `execveat`
- WHEN it handles the failure
- THEN it is still running, every shell is alive with its master open, the first screen shows `reload failed and the previous lazarobox could not be restarted: …`, and quitting ends the shells and prints the same line to stderr

#### Scenario: One pane cannot be adopted [auto]
- GIVEN a reload state whose pane 2 pid now has another start time
- WHEN the new process adopts
- THEN pane 2 shows its last screen and `[the program in this pane ended during the reload]`, and the other panes are adopted; nothing was closed or signalled for pane 2 before the point of no return

### Requirement: Platforms [S6]
Scope 2 MUST be offered on Linux, WSL2 included, when the system has `memfd_create` and `execveat`. On macOS, and on a Linux without them, the reload MUST run scope 1 (owner, 2026-12-16: Linux and WSL first; the full reload on macOS is deferred to the end [S7], not dropped).

#### Scenario: macOS runs scope 1 [auto, macos]
- GIVEN lazarobox on macOS after an update
- WHEN the reload is asked
- THEN the scope 1 prompt opens
