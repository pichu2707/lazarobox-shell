# Tasks: Reload in place after an update

Order follows Open question 5's recommendation: scope 1 first (S1, S2a, S2b, S2c), then scope 2 (S3, S4, S5a, S5b, S6), then macOS (S7, deferred). Each slice is one PR under about 400 production lines (tests and docs may exceed; the size is an advisory heuristic and the numbers are estimates, not measurements). Until S2c nothing the user sees changes: S1, S2a and S2b land as public, tested code of the library that no key reaches. Every RED/GREEN task writes the failing test first through the public interface, then the code. Every slice keeps the quit, the update install and the watcher behaving as today when no reload is asked; the characterization tasks pin that. Design references are `D#` in design.md, `Q#` its open questions; requirements are in specs/.

Tasks that follow a recommendation the owner has not approved yet name its question: Q1, Q3, Q5, Q6, Q7, Q8, Q9, Q10.

## S1 Reload state container and layout (pure core) — 280-360 lines

- [ ] 1.1 RED/GREEN: container encode/decode: magic, format version 1, writer version, header JSON, blobs; refused: wrong magic, unknown version, other pid, older than 30 s, over 64 MiB, truncated blob, header not JSON (reload-in-place, Reload state file; D3).
- [ ] 1.2 RED/GREEN: paths as text or bytes round trip (`0xff` folder).
- [ ] 1.3 RED/GREEN: layout export/import from `App`: tabs, `Node`/`Split` axis and weights, focus, zoom, `last_shell`, active tab, next pane id; pane kinds `shell`, `job`, `ended`, `agent`, `chat` (src/app.rs:1047-1123, src/core/layout.rs:57-68). A `chat` carries folder, conversation id, draft, ORCH flag, loadout, stricter approval mode and task; an `agent` its program, repo, worktree and task (Q6, Q10).
- [ ] 1.3a RED/GREEN: `PaneId` and `PaneIds` constructors for the import (src/core/layout.rs:5-21, :109-130); refused: an id twice, an id at or above the next pane id, a leaf with no pane, a pane with no leaf, an agent program not in `TERMINAL_AGENTS`.
- [ ] 1.4 RED/GREEN: the reload state never holds environment, tokens or messages (a test app with a token in its env and a chat with messages, a `/write` grant and auto-apply on: none of them in the bytes).
- [ ] 1.5 RED/GREEN: the descriptor carrier: Linux memfd without close-on-exec, sealed after the write; other unix: `O_EXCL|O_NOFOLLOW` 0600 in the private run folder, unlinked at once; the reader's `fstat` checks (owner, mode, size).
- [ ] 1.5a RED/GREEN: the memfd mode: a fresh memfd reads `0o100777`; the writer calls `fchmod(fd, 0o600)` before sealing; the reader accepts the result and refuses a memfd left at 0777 (reload-in-place, Reload state file; D3).

## S2a The way out and back in: exit, `__adopt`, `exec` — 280-360 lines

No key reaches it yet. Most of the diff is code of `run` that moves.

- [ ] 2.1 RED/GREEN: `__adopt` in `KNOWN` (src/core/cli.rs:36), dispatched in `main` before the guard (src/main.rs:23-30); in this slice `__adopt --formats` prints nothing and exits 0, so no reload can choose this version (reload-in-place, Reload starts only from a probed, trusted new binary).
- [ ] 2.2 RED/GREEN: the new-binary probe: `InstallEnv.exe` known, same canonical path, trust rule, `--formats` within 5 s; `None` gives `reload refused: the path of the running lazarobox is not known`; a binary without `__adopt`, or one that lists no format, gives `X.Y.Z cannot reload in place: quit and start it again`; nothing is stopped on a refusal (D9).
- [ ] 2.3 Characterization, before the split: quit by key, SIGTERM, SIGHUP and a closed input end the loop and run the same quit order; the store is drained and the memory flushed (src/runtime.rs:914-950).
- [ ] 2.4 RED/GREEN: `run_loop` returns `Exit::Quit` or `Exit::Reload(state)`; `drive` and `step` return `Outcome`; only `Effect::Reload` gives `Reload`, and the state is exported inside `run_loop` after the last effects (D1).
- [ ] 2.5 RED/GREEN: `run` and `run_adopted(state)` share the start; a state of two tabs of shells gives those tabs, spawned in the saved folders (a gone folder falls back as a new pane does).
- [ ] 2.6 RED/GREEN: the reload's teardown: the last effects (engram's `End` included, Q8), the quit's bounds, no `restore()`, the host termios read before `ratatui::init()`, the reload state, `exec`; in the new process the termios set back, `ratatui::init()`, the modes, a full redraw (D1, D2, D11).
- [ ] 2.7 RED/GREEN: `exec` fails after the teardown: the same process runs `run_adopted` with its own state, and a second `watch::start` leaves one watcher, which still stops what is listed later (D10; src/runtime/watch.rs:69-72).
- [ ] 2.8 Probe as a test (linux, real `exec`): `SigBlk` and `SigIgn` of `/proc/self/status` after the `exec` equal those of a fresh start; if not, the new process clears them first (D11).

## S2b Busy check — 200-280 lines

A function of `App` and a check in the runtime, with no caller yet. Both scopes use it, so it lands before the key.

- [ ] 2.9 RED/GREEN: one test per reason of the app's side of D7 with its text, the first reason shown with its pane; an idle chat with history is not busy (Q3; reload-in-place, Busy refuses the reload).
- [ ] 2.10 RED/GREEN: orchestrator runs (D7): a live run refuses with `chat <n>: an orchestrator run is live` while a worker runs and while the run waits between turns, and no worker is stopped; outstanding engram saves of a run (`run_store_waiting`, src/app/handoff.rs:185) refuse with `chat <n>: an orchestrator run is still saving its handoffs to engram` and clear after the answer or `MEMORY_WAIT`; an ended run with its saves done, and an interrupted run offered for resume, do not refuse.
- [ ] 2.11 RED/GREEN: `RunsRead::Recovering { pending }` (src/app/run_store.rs:48-51), pending `RunKeep` work (:74-112) and `App.typing` connector lines (src/app.rs:1317) each refuse with their text and clear when resolved; none is written to the reload state (a test reads the bytes).
- [ ] 2.12 RED/GREEN: an open note question refuses with `chat <n>: a note question is open`, before `the model is answering`; a chat whose folder is still being chosen, and one whose messages are in no history, refuse with their own text.
- [ ] 2.13 Probe as a test: a tool call in flight keeps the chat's phase out of `Idle`: with a slow fake tool, and with a slow fake `git push` after its `y`, the reload is refused with `the model is answering` until the call ends (D7, read in the code only).
- [ ] 2.14 RED/GREEN: the unsaved menu draft: an `is_dirty` accessor on the menu over `edits(config)` (src/core/menu.rs:3231-3303); one test per kind of edit (a setting, the jobs, a project entry); a dirty menu refuses with `save or discard the menu changes first` and stays open with its draft. A link session, a connector probe and an install download refuse **before** the menu is closed; a clean menu is closed as Esc (src/app.rs:2340-2343).
- [ ] 2.15 RED/GREEN: the runtime's own checks (D7): a run that started after the app's check, a staged batch with no badge yet, task git work not answered, project memory writes not answered (one counter per handle); each is an event with its reason, and nothing was stopped.
- [ ] 2.16 Probe as a test (linux): a `git worktree add` that is running when its parent execs; write down what is left of the worktree, so that the refusal of 2.15 is known to be needed (D7, design section 4 risk 5).

## S2c Scope 1: restart keeping the layout — 260-350 lines

The first slice the user sees.

- [ ] 2.17 RED/GREEN: Updates row and footer after an install: `X.Y.Z installed: Enter reloads`, `Updated to X.Y.Z · Enter reloads · Esc cancel`; Enter emits the reload effect; a refusal reason shows in the footer until the next key; `r` still does nothing (Q1; config-menu delta).
- [ ] 2.18 RED/GREEN: the scope 1 prompt `Restart? still running: <jobs> (y/n)`, a new `Confirm` case: it takes `StillRunning` and `ServerAnswersOthers`, which today only the quit prompt takes (src/app.rs:2576-2587), and names them by the quit prompt's rules (modal-input "The quit prompt names what still runs"), after the programs of the agent panes, which that list leaves out (src/runtime/jobs.rs:93; Q6); `n` and Esc change nothing.
- [ ] 2.19 RED/GREEN: `__adopt --formats` prints `1`; the new process shows `restarted with X.Y.Z: the shells started again` and names the jobs left running.
- [ ] 2.20 RED/GREEN: each chat is reopened (Q7): its pane is marked, its list takes no key until the answer, the conversation is shown with its draft; a broad or gone folder opens the folder picker and keeps the draft; a conversation that cannot be read leaves the pane on its list with the reason and the draft; engram's session is adopted as in a resume.
- [ ] 2.21 RED/GREEN: what restricts a chat comes back (Q10): a chat with a task's loadout refuses, after the reload, a tool the loadout leaves out; `ask` chosen over a configured `run` is still `ask`; `run` chosen over a configured `ask` is `ask`; no `/write`, `/exec`, `/github`, drive grant or auto-apply is left.
- [ ] 2.22 RED/GREEN: an `agent` pane becomes a shell in its worktree with `<program> ended with the restart; launch it again from the task board` (Q6); the board does not show an agent running there; a chat launched for a task keeps its link.
- [ ] 2.23 Characterization: quit, the update install and its `installed` state, and `r` on Updates behave as before (src/app.rs:2351-2380, src/core/menu.rs:1928-1930).
- [ ] 2.24 [manual] Linux (Kitty) and WSL (Windows Terminal): update, reload, same tabs and folders; `stty -a` after the final quit equals the value before start.
- [ ] 2.25 Docs: "Update notices" in README.md and «Avisos de actualización» in README.es.md, same content (Enter reloads; what scope 1 keeps and what it does not: grants, agents, jobs), CHANGELOG.

## S3 Screen snapshot core (pure) — 250-350 lines

- [ ] 3.1 RED/GREEN: snapshot and restore of the primary screen with history, attributes, wide and combining characters, wrap flags, cursor (terminal-emulation, Screen snapshot; D5).
- [ ] 3.2 RED/GREEN: input modes, focus reports, cursor shape, OSC 7 folder.
- [ ] 3.3 RED/GREEN: `Pane::feed` splits a chunk at `CSI ? 1049 h` / `1047 h` / `47 h` and keeps the primary `Screen` clone; the snapshot on the alternate screen holds that primary, then the alternate grid.
- [ ] 3.4 RED/GREEN: restore discards replies; the 8 MiB bound drops the oldest rows and writes the marker row.
- [ ] 3.5 Characterization: the existing `Pane` tests (scrollback counts, eviction, alt-screen span) pass unchanged.

## S4 PTY freeze and adoption — 280-380 lines

- [ ] 4.1 RED/GREEN: the reader is a `poll` loop on the master and a stop pipe; a stop delivers the current chunk, acknowledges and sends no `Exited`; the existing portable tests pass (src/core/pty/portable.rs:304-) (D6).
- [ ] 4.2 RED/GREEN: the writer's queued byte count; empty within 500 ms, else `pane <n> is not reading its input` and the readers restart.
- [ ] 4.3 RED/GREEN: `AdoptedHandle` over a raw master: write, resize, `shell_in_foreground`, `echo_off` (a pane reading a password says so after the adoption), probe, kill escalation, `waitpid` waiter with the exit status for `job` panes; a pid whose start time differs is `ended` (terminal-session delta).
- [ ] 4.4 RED/GREEN: clear close-on-exec on exactly the kept descriptors; set it back on any failure (reload-in-place, Only the kept descriptors cross exec; D4).
- [ ] 4.5 RED/GREEN integration (`tests/reload_exec.rs`): stage 1 child of the test binary spawns `/bin/sh`, freezes, writes a reload state, execs itself into stage 2; stage 2 adopts: same pid, `AFTER-42`, restored screen equals the snapshot, `exit 7` reported, `/proc/self/fd` holds only the kept descriptors; a close-on-exec master is not inherited and its shell ends with SIGHUP (D13).
- [ ] 4.5a RED/GREEN integration (same file): `sh -c 'sleep 0.2; echo LATE'` is frozen before `LATE`; stage 2 shows `LATE` once (reload-in-place, Output during the reload). And `stty size` after a resize to 30x100 on an adopted pane prints `30 100` (terminal-session, Resize reaches the adopted child).
- [ ] 4.6 RED/GREEN integration: `LAZAROBOX` equal before and after, for an adopted pane and a new one.

## S5a Scope 2: watcher and server teardown — 80-150 lines

No key reaches scope 2 until S6; scope 1 uses the same teardown.

- [ ] 5.1 RED/GREEN: scope 2's own refusal: the managed llama-server answering another lazarobox refuses with `llama-server is answering another lazarobox` (scope 1 names it in its prompt instead, 2.18).
- [ ] 5.2 RED/GREEN: before `exec`: stop the listed groups with the quit's polite stop, close the MCP hubs (sockets gone), check the list is empty, stop once more, else refuse (reload-in-place, The watcher stops nothing during a reload; D8).
- [ ] 5.3 RED/GREEN: the old watcher with an empty list exits on EOF and signals nothing (src/runtime/watch.rs:159-176); the new process starts its own.

## S5b Scope 2: adoption and nudge — 200-300 lines

Enter still runs scope 1 after this slice: without S6 a failed adoption would lose the panes, so S6 turns scope 2 on.

- [ ] 5.4 RED/GREEN: the reload sequence: freeze, drain, snapshots, reload state, flags, `exec`; the new process adopts each live pane in two passes (D10: validate all, then take ownership), restores its screen, nudges alternate-screen and mouse-mode panes with a one-row resize and back, shows `reloaded to X.Y.Z`, and closes the state descriptor only after adoption succeeded.
- [ ] 5.4b RED/GREEN: the chat store, the project memory and the caches are opened only after the point of no return: with a store one schema older and a failure in pass 2, the file is byte for byte what the old process left (Q9; D10).
- [ ] 5.4c RED/GREEN: an `agent` pane is adopted with its exit status reported and its task link; the board and the agent overview show it running, and the board still asks before it launches a second one for the task (Q6).
- [ ] 5.4a Covered by 4.5a: the "Output during the reload" and "Resize reaches the adopted child" scenarios run through this sequence once it lands; re-run them here against the full path.
- [ ] 5.6 Characterization: a quit after a reload leaves no orphan within 3 s; the quit prompt still names jobs of panes closed before the reload.

## S6 Fallbacks, scope 2 on, docs — 200-300 lines

- [ ] 6.1 RED/GREEN: a failed `exec` (and a failed state write or flag change) after the loop ended: the old process releases its handles without killing their children, runs `run_adopted` on its own state and shows every pane with the same pids; flags restored; `reload failed: <error>; still running X.Y.Z` (reload-in-place, Failures never lose panes silently; D10).
- [ ] 6.2 RED/GREEN integration (linux): a stage 2 that refuses the reload state, or fails after reading it, runs the old binary through its descriptor, which reads the state again from offset 0 and adopts the panes.
- [ ] 6.3 RED/GREEN: a panic during adoption is caught and handled as an unreadable reload state: after pass 1 passed, a panic in pass 2 leaves every master open and every child unsignalled, the state descriptor is rewound with `lseek(fd, 0, SEEK_SET)` and the fallback adopts all panes from the same bytes; without a fallback the visible notice shows (D10, all-or-nothing).
- [ ] 6.3a RED/GREEN integration (linux): no reader or writer thread starts, and no master is read, written or resized, before the point of no return (a failure injected in pass 2 leaves the children's bytes in the PTY, shown once by the old binary); the new process keeps `FD_CLOEXEC` cleared on every adopted master, the state descriptor and the old-binary descriptor until adoption succeeds, and sets it on the masters only then (D4, D10).
- [ ] 6.3b RED/GREEN integration (linux) (provisional): when the fallback `execveat` fails, the new process stays alive with every master open, shows `reload failed and the previous lazarobox could not be restarted: <cause>; …` on its first screen, prints it to stderr after quit, and quit ends the children as a normal quit does (D10).
- [ ] 6.4 RED/GREEN: a pane whose entry cannot be adopted (marked in pass 1, handled after the point of no return) keeps its last screen and `[the program in this pane ended during the reload]`; a live child behind a broken descriptor is killed like a closed pane.
- [ ] 6.5 RED/GREEN: without the old-binary fallback, the new process starts with one shell and shows, then prints after its next quit, `reload failed: the panes could not be kept (<reason>)`.
- [ ] 6.6 Docs: README «Avisos de actualización» (scope 2: what is kept, what refuses, including a live orchestrator run and its outstanding engram saves, what is lost: scroll region, title, selection, links of old text, grants; macOS restarts the shells) and «Al cerrar lazarobox» (the watcher during a reload), with the same content in "Update notices" and "When you close lazarobox" of README.md; CHANGELOG.
- [ ] 6.8 RED/GREEN, last: Enter on Updates runs scope 2, only on Linux, WSL2 included (owner, 2026-12-16; Q4); macOS runs scope 1; a Linux where `memfd_create` or `execveat` is missing (WSL1, never probed) runs scope 1 too (reload-in-place, Platforms).
- [ ] 6.9 [manual] Linux and WSL: nvim, htop, `sleep 300 &`, an ssh session, a chat with history and a failed update tab across a reload (design D13, Manual).
- [ ] 6.7 [manual] macOS: scope 1 on a real Mac: the reload keeps tabs and folders, `stty -a` is right after the final quit, and scope 2 is never offered (Q4).

## S7 Full reload on macOS — deferred to the end, not estimated

Deferred by the owner on 2026-12-16, not dropped. It starts after S6 and needs a Mac.

- [ ] 7.1 Probe on a real Mac what design section 1 probed on Linux: the pid, a PTY master and its shell across `exec`, and the foreground group of an adopted pane.
- [ ] 7.2 Design the fallback for a failed adoption without `/proc/self/exe` and `execveat` (design section 4, risk 1), then re-slice and estimate. Scope 2 is not offered on macOS without it.
- [ ] 7.3 RED/GREEN: the integration tests of 4.5, 4.5a, 4.6 and 6.2 pass on macOS.
- [ ] 7.4 [manual] The checks of 6.9 on a real Mac; then the Platforms requirement and both READMEs change.
