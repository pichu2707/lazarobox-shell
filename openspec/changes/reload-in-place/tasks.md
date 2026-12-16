# Tasks: Reload in place after an update

Order follows Open question 5 (approved): scope 1 first (S1, S2a to S2e), then scope 2 (S3, S4, S5a, S5b, S6), then macOS (S7, deferred). Each slice is one PR under about 400 production lines (tests and docs may exceed; the size is an advisory heuristic and the numbers are estimates, not measurements). Until S2e nothing the user sees changes: S1 and S2a to S2d land as tested code that no key reaches. They stay clean under `cargo clippy --all-targets -- -D warnings` (.github/workflows/ci.yml:68) without an `allow`: the library does not warn about an unused item that is public all the way up (`app`, `core` and `runtime` are `pub mod`, src/lib.rs:1-4), so the entry point of each such slice is `pub` in a `pub mod` and every private helper is called from it. A private variant or field that only a later slice would use lands with that slice. Every RED/GREEN task writes the failing test first through the public interface, then the code. Every slice keeps the quit, the update install and the watcher behaving as today when no reload is asked; the characterization tasks pin that. Design references are `D#` in design.md, `Q#` its open questions; requirements are in specs/.

The owner approved Q1, Q3 and Q5 to Q10 on 2026-12-16 and answered Q11 the same day; a task that follows one of them names it.

## S1 Reload state container and layout (pure core) — 300-380 lines

- [ ] 1.1 RED/GREEN: container encode/decode: magic, format version 1, writer version, header JSON, blobs; refused: wrong magic, unknown version, other pid, older than 30 s, over 64 MiB, truncated blob, header not JSON, a scope this build does not implement (reload-in-place, Reload state file; D3).
- [ ] 1.2 RED/GREEN: paths as text or bytes round trip (`0xff` folder).
- [ ] 1.3 RED/GREEN: layout export/import from `App`: tabs, `Node`/`Split` axis and weights, focus, zoom, `last_shell`, active tab, next pane id, start folder; pane kinds `shell`, `job`, `ended`, `agent`, `chat` (src/app.rs:1047-1123, src/core/layout.rs:57-68). A `chat` carries folder, conversation id, draft, ORCH flag, loadout, stricter approval mode and task; an `agent` its program, repo, worktree and task (Q6, Q10).
- [ ] 1.3a RED/GREEN: `PaneId` and `PaneIds` constructors for the import (src/core/layout.rs:5-21, :109-130); refused: an id twice, an id at or above the next pane id, a leaf with no pane, a pane with no leaf, an agent program not in `TERMINAL_AGENTS`, a loadout that cannot be read (never dropped: it limits the chat, D12), a `job` in a scope 1 state.
- [ ] 1.3b RED/GREEN: ended panes (Q11; D3): the entry is the record the pane already has (`Ended`, src/app/ended.rs:8-32) and round trips for a failed update, an installed one, and an agent with a status, with none, killed by a signal, stopped from the board, and one whose task was deleted; an unknown agent program refuses the state. Its `text` is the rows of its screen through `grid_tail` (src/core/tasks/tail.rs:27), the mark included, at most 256 KiB with the oldest rows dropped, with no control character, on writing and on reading; no other kind carries text, and one that does refuses the state. What stays and what closes when a program ends does not change.
- [ ] 1.4 RED/GREEN: the reload state never holds environment, tokens or messages (a test app with a token in its env and a chat with messages, a `/write` grant and auto-apply on: none of them in the bytes).
- [ ] 1.5 RED/GREEN: the descriptor carrier: Linux memfd without close-on-exec, sealed after the write; other unix: `O_EXCL|O_NOFOLLOW` 0600 in the private run folder, unlinked at once; the reader's `fstat` checks (owner, mode, size).
- [ ] 1.5a RED/GREEN: the memfd mode: a fresh memfd reads `0o100777`; the writer calls `fchmod(fd, 0o600)` before sealing; the reader accepts the result and refuses a memfd left at 0777 (reload-in-place, Reload state file; D3).

## S2a The way out of the loop and the split of `run` — 180-260 lines

No key reaches it yet. Most of the diff is code of `run` that moves.

- [ ] 2.1 Characterization, before the split: quit by key, SIGTERM, SIGHUP and a closed input end the loop and run the same quit order; the store is drained and the memory flushed (src/runtime.rs:914-950).
- [ ] 2.2 RED/GREEN: `run_loop` returns `Exit::Quit` or `Exit::Reload(state)`; `drive` and `step` return `Outcome`; only `Effect::Reload` gives `Reload`. The last effects (engram's `End` included, Q8; the discard of the batches) are applied after the runtime accepted and before the state is exported; a reload the runtime refuses sends none of them (D1).
- [ ] 2.3 RED/GREEN: `run` and `run_adopted(state)` share the start; a state of two tabs of shells gives those tabs, spawned in the saved folders (a gone folder falls back as a new pane does), and a new tab with no folder to inherit opens in the state's start folder; no prefix probe is asked for (D1).
- [ ] 2.4 RED/GREEN: the same process starts again from its own state (what a failed reload does, D10): a second `watch::start` leaves one watcher, which still stops what is listed later (src/runtime/watch.rs:69-72); the terminal is still raw, and cooked as before lazarobox after the final quit (the in-process path never sets the termios itself).
- [ ] 2.5 RED/GREEN: the store's drain says whether it finished; one that passes its bound during a reload never reaches `exec`: the process starts again as in 2.4 and the rows that were queued are in the file once the slow store is released (D8).

## S2b `__adopt`, the probe, `exec` and the terminal — 240-340 lines

No key reaches it yet, but the subcommand exists in a released binary, so it must fail well from its first day.

- [ ] 2.6 RED/GREEN: `__adopt` in `KNOWN` (src/core/cli.rs:36), dispatched in `main` before the guard (src/main.rs:23-30), its runtime under a `QuitGuard` as a normal start (:57-66); in this slice `__adopt --formats` prints its version line and no format, so no reload can choose this version (D9).
- [ ] 2.7 RED/GREEN: the new-binary probe: `InstallEnv.exe` known, same canonical path, trust rule, `--formats` within 5 s; `None` gives `reload refused: the path of the running lazarobox is not known`; another version than the installed one gives `reload refused: <path> is X.Y.Z, not the installed X.Y.Z`; a binary without `__adopt`, or one that lists no format, gives `X.Y.Z cannot reload in place: quit and start it again`; nothing is stopped on a refusal (D9).
- [ ] 2.8 RED/GREEN: a file replaced between the probe and the reload (another inode, size or time) is not run (D9).
- [ ] 2.9 RED/GREEN: the reload's teardown: the quit's bounds, no `restore()`, the host termios read before `ratatui::init()` and passed as `--termios`, the reload state, `exec`; in the new process the termios set back, `ratatui::init()`, the modes, a full redraw (D1, D2, D11). `exec` that fails goes the way of 2.4.
- [ ] 2.10 RED/GREEN integration (real binary on a raw PTY): `__adopt` with a closed state descriptor, a state of another pid and one 31 seconds old each start one new shell with `reload failed: the panes could not be kept (<reason>)`, print it again on stderr after the quit, and leave the PTY with the termios that was passed (D10, D11; reload-in-place, The host terminal stays usable).
- [ ] 2.11 RED/GREEN integration: a `--termios` that is missing, has the wrong length or is not hex (the right length with a `zz` in it) leaves the cooked flags on after the quit (real binary); in a stage of the test binary, a panic injected before `ratatui::init`, and a fresh start that fails too, leave the same termios, the main screen and exit code 1 with the reason on stderr.
- [ ] 2.12 RED/GREEN integration (linux, real binary): with a chat open and the history on, every descriptor in `/proc/<pid>/fdinfo` but 0, 1 and 2 has the close-on-exec flag (D4).
- [ ] 2.13 Probe as a test (linux, real `exec`): `SigBlk` and `SigIgn` of `/proc/self/status` after the `exec` equal those of a fresh start; if not, the new process clears them first (D11).

## S2c Busy check — 260-360 lines

A function of `App` and a check in the runtime, with no caller yet. Both scopes use it, so it lands before the key.

- [ ] 2.14 RED/GREEN: one test per reason of the app's side of D7 with its text, the first reason shown with its pane; an idle chat with history is not busy (Q3; reload-in-place, Busy refuses the reload). The question of a `git_push` refuses as `an approval is pending`.
- [ ] 2.15 RED/GREEN: the slots of the app that are not a chat's, one test each with its text: a Hugging Face and an Ollama download, a llama-server install, a model delete, a feedback send, a running update.
- [ ] 2.16 RED/GREEN: orchestrator runs (D7): a live run refuses with `chat <n>: an orchestrator run is live` while a worker runs and while the run waits between turns, and no worker is stopped; outstanding engram saves of a run (`run_store_waiting`, src/app/handoff.rs:185) refuse with `chat <n>: an orchestrator run is still saving its handoffs to engram` and clear after the answer or `MEMORY_WAIT`; an ended run with its saves done, and an interrupted run offered for resume, do not refuse.
- [ ] 2.17 RED/GREEN: `RunsRead::Recovering { pending }` (src/app/run_store.rs:48-51), pending `RunKeep` work (:74-112) and `App.typing` connector lines (src/app.rs:1317) each refuse with their text and clear when resolved; none is written to the reload state (a test reads the bytes).
- [ ] 2.18 RED/GREEN: an open note question refuses with `chat <n>: a note question is open`, before `the model is answering`; a chat whose folder is still being chosen, and one whose messages are in no history, refuse with their own text.
- [ ] 2.19 Probe as a test: a tool call in flight keeps the chat's phase out of `Idle`: with a slow fake tool, and with a slow fake `git push` after its `y`, the reload is refused with `the model is answering` until the call ends (D7, read in the code only).
- [ ] 2.20 RED/GREEN: the unsaved menu draft: an `is_dirty` accessor on the menu over `edits(config)` (src/core/menu.rs:3231-3303); one test per kind of edit (a setting, the jobs, a project entry); a dirty menu refuses with `save or discard the menu changes first` and stays open with its draft. A link session, a connector probe and an install download refuse, and after the refusal they still run.
- [ ] 2.21 Characterization: with the task board open on a title being typed, on a message to an agent, and with the Feedback form open on a text, no key reaches the `Updates` row: it takes one only after the board or the form is closed (D3). And a turn that holds an accepted issue draft refuses the reload as `the model is answering`; when it ends, the form opens over the menu's list with its text (src/app/tool.rs:407-438).
- [ ] 2.22 RED/GREEN: the runtime's own checks (D7): a run that started after the app's check, a staged batch with no badge yet, task git work not answered, project memory writes not answered (one counter per handle); each is an event with its reason, and nothing was stopped.
- [ ] 2.23 RED/GREEN: the history barrier: a store command answered once everything queued before it is written; a store held for longer than the bound refuses with `the chat history is still being written`, the chat goes on and its messages are in the file afterwards (D1, step 5).
- [ ] 2.24 Probe as a test (linux): a `git worktree add` that is running when its parent execs; write down what is left of the worktree, so that the refusal of 2.22 is known to be needed (D7, design section 4 risk 5).

## S2d Chats and the other panes come back — 245-345 lines

Still no key. After it this version can be the new process of a reload.

- [ ] 2.25 RED/GREEN: each chat is reopened (Q7): its pane is marked, its list takes no key until the answer, the conversation is shown with its draft; a broad or gone folder opens the folder picker and keeps the draft; a conversation that cannot be read leaves the pane on its list with the reason and the draft; engram's session is adopted as in a resume.
- [ ] 2.26 RED/GREEN: what restricts a chat comes back (Q10): a chat with a task's loadout refuses, after the reload, a tool the loadout leaves out; `ask` chosen over a configured `run` is still `ask`; `run` chosen over a configured `ask` is `ask`; no `/write`, `/exec`, `/github`, drive grant or auto-apply is left.
- [ ] 2.27 RED/GREEN, one test per kind (D3): an `agent` pane becomes a shell in its worktree with `<program> ended with the restart; launch it again from the task board` (Q6), the board does not show an agent running there, and a chat launched for a task keeps its link; a connector tab becomes a shell and its line is not typed again; a chat with no conversation is a new chat with its draft, ORCH flag and limits, with the history on and off.
- [ ] 2.27a RED/GREEN: an `ended` pane stays an ended pane (Q11; reload-in-place, Ended panes stay): a failed update, an installed one, and an agent with exit code 0, with 1, with no status, killed by a signal and stopped from the board each come back in their place with their record, their text and the mark they had, once, also after a second reload; no process is started; a key in an agent's shows `Ctrl+Space w q closes this pane · claude finished, nothing runs here`; a command from a chat is refused with `Pane N has ended; nothing was written`, and `list_panes` says `(ended)`; copy mode reads the text; `Ctrl+Space w q` then `y` closes it, or asks to quit when it is the only pane; the board shows the agent's tile as done, failed or cancelled with its last rows.
- [ ] 2.27b RED/GREEN: the `text` of 1.3b also has the scrollback, read from the newest row back until 256 KiB; when older rows are dropped the first row says `[older scrollback not kept by the reload]`; the user's scrolled view is put back if the reload is given up (D3).
- [ ] 2.28 RED/GREEN: `__adopt --formats` also prints `1`; the new process shows `restarted with X.Y.Z: the shells started again` and names the jobs left running.

## S2e The key — 180-260 lines

The first slice the user sees.

- [ ] 2.29 RED/GREEN: Updates row and footer after an install: `X.Y.Z installed: Enter reloads`, `Updated to X.Y.Z · Enter reloads · Esc cancel`; a refusal reason shows in the footer until the next key; `r` still does nothing (Q1; config-menu delta).
- [ ] 2.30 RED/GREEN: the notice and the last line of the update pane read `Updated to X.Y.Z. Enter on Updates reloads it.` (`installed_text`, src/core/update.rs:376-378; its tests in src/core/update.rs:1055-1059 and src/app/app_tests/update_install.rs change with it) (Q1).
- [ ] 2.31 RED/GREEN: Enter runs the busy check, then the probe with `Checking the new version…`; a key, a click or a paste before the answer cancels with `reload cancelled` and does nothing else, and an answer that comes after does nothing (D1, steps 1 and 2).
- [ ] 2.32 RED/GREEN: the scope 1 prompt `Restart? still running: <jobs> (y/n)`, a new `Confirm` case: it takes `StillRunning` and `ServerAnswersOthers`, which today only the quit prompt takes (src/app.rs:2576-2587), and names them by the quit prompt's rules (modal-input "The quit prompt names what still runs"), after the programs of the agent panes, which that list leaves out (src/runtime/jobs.rs:93; Q6). An ended pane is not named: nothing of it stops (Q11).
- [ ] 2.33 RED/GREEN: the menu stays open under the prompt: after `n`, Esc or another key it is on the same row, with the input back, and nothing was stopped, closed or sent (D1, step 3).
- [ ] 2.34 RED/GREEN: `y` checks again: a turn, an approval and a pending save that are there at `y` and were not when the prompt opened each refuse with their reason in the menu's footer, and the turn goes on; with nothing busy the barrier follows, with `Saving the chats before the reload…`. During the barrier: a key, a click or a paste cancels with `reload cancelled`, sends nothing to a chat, and the late answer does nothing; a turn that starts by an event refuses when the answer arrives, and its messages are stored; a Feedback form that a turn's end opened meanwhile cancels and keeps its text (D3). With nothing busy, the update that takes the answer returns `Effect::Reload` itself (D1, steps 4 to 6).
- [ ] 2.35 RED/GREEN integration (linux): a stage of the test binary runs the whole runtime on a PTY in an isolated home, with the real binary as the installed one (its path and version injected): Enter, `y`, the same pid, now running the real binary, the same tabs; its descriptors, read after the adoption has closed the state descriptor (once its first screen is drawn), are 0, 1, 2 and close-on-exec ones; the termios after the quit is the first one.
- [ ] 2.36 Characterization: quit, the update install and its `installed` state, and `r` on Updates behave as before (src/app.rs:2351-2380, src/core/menu.rs:1928-1930).
- [ ] 2.37 [manual] Linux (Kitty) and WSL (Windows Terminal): with a failed update tab open, update, reload, same tabs and folders, and the failed tab still shows its error and the mark; `stty -a` after the final quit equals the value before start.
- [ ] 2.38 Docs: README.md "Updating" (:119) and "Update notices" (:505), README.es.md the same two places, same content (the new notice and row texts; Enter reloads; what scope 1 keeps, ended panes with their text included, and what it does not: grants, running agents, jobs), CHANGELOG.

## S3 Screen snapshot core (pure) — 250-350 lines

- [ ] 3.1 RED/GREEN: snapshot and restore of the primary screen with history, attributes, wide and combining characters, wrap flags, cursor (terminal-emulation, Screen snapshot; D5).
- [ ] 3.2 RED/GREEN: input modes, focus reports, cursor shape, OSC 7 folder.
- [ ] 3.3 RED/GREEN: `Pane::feed` splits a chunk at `CSI ? 1049 h` / `1047 h` / `47 h` and keeps the primary `Screen` clone; the snapshot on the alternate screen holds that primary, then the alternate grid.
- [ ] 3.4 RED/GREEN: restore discards replies; the 8 MiB bound drops the oldest rows and writes the marker row.
- [ ] 3.5 Characterization: the existing `Pane` tests (scrollback counts, eviction, alt-screen span) pass unchanged.

## S4 PTY freeze and adoption — 285-385 lines

- [ ] 4.1 RED/GREEN: the reader is a `poll` loop on the master and a stop pipe; a stop delivers the current chunk, acknowledges and sends no `Exited`; the existing portable tests pass (src/core/pty/portable.rs:304-) (D6).
- [ ] 4.2 RED/GREEN: the writer's queued byte count; empty within 500 ms, else `pane <n> is not reading its input` and the readers restart.
- [ ] 4.3 RED/GREEN: `AdoptedHandle` over a raw master: write, resize, `shell_in_foreground`, `echo_off` (a pane reading a password says so after the adoption), probe, kill escalation, `waitpid` waiter with the exit status for `job` and `agent` panes, and the signal before it when one killed the child (src/core/pty/portable.rs:288-294); a pid whose start time differs is `ended` (terminal-session delta).
- [ ] 4.4 RED/GREEN: clear close-on-exec on exactly the kept descriptors; set it back on any failure (reload-in-place, Only the kept descriptors cross exec; D4).
- [ ] 4.5 RED/GREEN integration (`tests/reload_exec.rs`): stage 1 child of the test binary spawns `/bin/sh`, freezes, writes a reload state, execs itself into stage 2; stage 2 adopts: same pid, `AFTER-42`, restored screen equals the snapshot, `exit 7` reported, `/proc/self/fd` holds only the kept descriptors; a close-on-exec master is not inherited and its shell ends with SIGHUP (D13).
- [ ] 4.5a RED/GREEN integration (same file): `sh -c 'sleep 0.2; echo LATE'` is frozen before `LATE`; stage 2 shows `LATE` once (reload-in-place, Output during the reload). And `stty size` after a resize to 30x100 on an adopted pane prints `30 100` (terminal-session, Resize reaches the adopted child).
- [ ] 4.6 RED/GREEN integration: `LAZAROBOX` equal before and after, for an adopted pane and a new one.

## S5a Scope 2: watcher and server teardown — 80-150 lines

No key reaches scope 2 until S6; scope 1 uses the same teardown.

- [ ] 5.1 RED/GREEN: scope 2's own refusal: the managed llama-server answering another lazarobox refuses with `llama-server is answering another lazarobox` (scope 1 names it in its prompt instead, 2.32).
- [ ] 5.2 RED/GREEN: before `exec`: stop the listed groups with the quit's polite stop, close the MCP hubs (sockets gone), check the list is empty, stop once more, else give up as a failed `exec` does (D10; reload-in-place, The watcher stops nothing during a reload; D8).
- [ ] 5.3 RED/GREEN: the old watcher with an empty list exits on EOF and signals nothing (src/runtime/watch.rs:159-176); the new process starts its own.

## S5b Scope 2: adoption and nudge — 205-310 lines

Enter still runs scope 1 after this slice: without S6 a failed adoption would lose the panes, so S6 turns scope 2 on.

- [ ] 5.4 RED/GREEN: the reload sequence: freeze, drain, snapshots, reload state, flags, `exec`; the new process adopts each live pane in two passes (D10: validate all, then take ownership), restores its screen, nudges alternate-screen and mouse-mode panes with a one-row resize and back, shows `reloaded to X.Y.Z`, and closes the state descriptor only after adoption succeeded.
- [ ] 5.5 Covered by 4.5a: the "Output during the reload" and "Resize reaches the adopted child" scenarios run through this sequence once it lands; re-run them here against the full path.
- [ ] 5.6 RED/GREEN: the chat store, the project memory and the caches are opened only after the point of no return: with a store one schema older and a failure in pass 2, the file is byte for byte what the old process left (Q9; D10).
- [ ] 5.7 RED/GREEN: an `agent` pane is adopted with its exit status reported, its task link and its record (`PtyPane::agent`, src/app.rs:979-983); when it ends after the reload its pane stays, with `[claude finished (exit code N)]`, or `[claude was killed (…)]` after a signal; the board and the agent overview show it running, and the board still asks before it launches a second one for the task (Q6).
- [ ] 5.7a RED/GREEN: an ended pane stays in scope 2 too (Q11): it has no descriptor or pid, is not adopted or nudged, and comes back with its record and its restored screen, colours and history included, with the mark it had and no other; its tile is on the board and it closes as before.
- [ ] 5.8 Characterization: a quit after a reload leaves no orphan within 3 s; the quit prompt still names jobs of panes closed before the reload.

## S6 Fallbacks, scope 2 on, docs — 200-300 lines

- [ ] 6.1 RED/GREEN: a failed `exec` (and a failed state write or flag change) after the loop ended: the old process releases its handles without killing their children, runs `run_adopted` on its own state and shows every pane with the same pids; flags restored; `reload failed: <error>; still running X.Y.Z` (reload-in-place, Failures never lose panes silently; D10).
- [ ] 6.2 RED/GREEN integration (linux): a stage 2 that refuses the reload state, or fails after reading it, runs the old binary through its descriptor, which reads the state again from offset 0 and adopts the panes; its notice says that tools and another reload need a real restart, since it runs from a deleted file (design section 4, risk 6).
- [ ] 6.3 RED/GREEN: a panic during adoption is caught and handled as an unreadable reload state: after pass 1 passed, a panic in pass 2 leaves every master open and every child unsignalled, the state descriptor is rewound with `lseek(fd, 0, SEEK_SET)` and the fallback adopts all panes from the same bytes; without a fallback the visible notice shows (D10, all-or-nothing).
- [ ] 6.3a RED/GREEN integration (linux): no reader or writer thread starts, and no master is read, written or resized, before the point of no return (a failure injected in pass 2 leaves the children's bytes in the PTY, shown once by the old binary); the new process keeps `FD_CLOEXEC` cleared on every adopted master, the state descriptor and the old-binary descriptor until adoption succeeds, and sets it on the masters only then (D4, D10).
- [ ] 6.3b RED/GREEN integration (linux) (provisional): when the fallback `execveat` fails, the new process stays alive with every master open, shows `reload failed and the previous lazarobox could not be restarted: <cause>; …` on its first screen, prints it to stderr after quit, and quit ends the children as a normal quit does (D10).
- [ ] 6.4 RED/GREEN: a pane whose entry cannot be adopted (marked in pass 1, handled after the point of no return) becomes an ended pane with its last screen and `[the program in this pane ended during the reload]` as its mark, and only the user closes it (Q11); a live child behind a broken descriptor is killed like a closed pane.
- [ ] 6.5 RED/GREEN: a scope 2 state that cannot be adopted where there is no old-binary fallback goes the way of 2.10 (one shell, the notice, the line after the quit), after it closed the inherited masters.
- [ ] 6.6 Docs: README «Avisos de actualización» (scope 2: what is kept, what refuses, including a live orchestrator run and its outstanding engram saves, what is lost: scroll region, title, selection, links of old text, grants; macOS restarts the shells) and «Al cerrar lazarobox» (the watcher during a reload), with the same content in "Update notices" and "When you close lazarobox" of README.md; CHANGELOG.
- [ ] 6.7 RED/GREEN, last: Enter on Updates runs scope 2, only on Linux, WSL2 included (owner, 2026-12-16; Q4); macOS runs scope 1; a Linux where `memfd_create` or `execveat` is missing (WSL1, never probed) runs scope 1 too (reload-in-place, Platforms).
- [ ] 6.8 [manual] Linux and WSL: nvim, htop, `sleep 300 &`, an ssh session, a chat with history and a failed update tab across a reload (design D13, Manual).
- [ ] 6.9 [manual] macOS: scope 1 on a real Mac: the reload keeps tabs and folders, `stty -a` is right after the final quit, and scope 2 is never offered (Q4).

## S7 Full reload on macOS — deferred to the end, not estimated

Deferred by the owner on 2026-12-16, not dropped. It starts after S6 and needs a Mac.

- [ ] 7.1 Probe on a real Mac what design section 1 probed on Linux: the pid, a PTY master and its shell across `exec`, and the foreground group of an adopted pane.
- [ ] 7.2 Design the fallback for a failed adoption without `/proc/self/exe` and `execveat` (design section 4, risk 1), then re-slice and estimate. Scope 2 is not offered on macOS without it.
- [ ] 7.3 RED/GREEN: the integration tests of 4.5, 4.5a, 4.6 and 6.2 pass on macOS.
- [ ] 7.4 [manual] The checks of 6.8 on a real Mac; then the Platforms requirement and both READMEs change.
