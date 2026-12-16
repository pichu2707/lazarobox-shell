# Proposal: Reload in place after an update (the panes keep running)

## Intent

Issue #598, "Goal: reload after an update without stopping the panes". The owner's direction (2026-11-10, verbatim):

> "lo que quiere hacer es un reload una vez que se ha actualizado, ocmo si lo hiciéramos aquí"

and, on the scope:

> "y el dos si es posible hacerlo creo que además nos beneficia más que no tener que parar todo lo que se está haciendo para la actualización"

Today, after the update tab finishes, the Updates row reads `X.Y.Z installed: restart` (src/core/update.rs:380-383) and the footer reads `Updated to X.Y.Z · restart lazarobox to use it` (src/core/menu.rs:3531). The user has to quit and start lazarobox again (README.md:505). Quitting stops every pane (src/runtime.rs:910-950) and lazarobox saves no session: tabs, panes and folders are lost; only the chat history is kept.

This change replaces the running lazarobox with the newly installed binary **in the same process** (`exec`, same PID), so:

- **Scope 2, the goal (owner's choice):** the panes' processes keep running and each pane's screen and scrollback look the same after the reload.
- **Scope 1, the stepping stone and the fallback:** the same key restarts with the new version and reopens the same tabs and panes in their folders; the shells start again and the programs that ran in them do not.

## Scope

In scope:

1. A reload action on the Updates row once an update was installed in this run (see Open question 1 for whether it is offered at other times).
2. A **reload state**: before `exec`, the old process writes its state (tabs, layout, focus, zoom, each pane, each chat's conversation) to a private, unnamed 0600 file whose descriptor survives `exec`; the new process reads it, then closes it.
3. **Scope 1**: the new process rebuilds the tabs and layout and starts a new shell in each pane's last folder; chat panes reopen their stored conversation; a task's terminal agent still running ends and leaves a shell in its worktree (Open question 6, approved); a pane whose program had already ended stays, with its text and a mark, until the user closes it (Open question 11, answered).
4. **Scope 2**: the PTY master descriptors survive `exec`; the new process adopts each pane's live child and rebuilds its screen from a snapshot taken by the old process.
5. A **busy check** that refuses the reload, with a visible reason, while something would be lost: a chat answering, a pending approval, writes staged or proposed, a live orchestrator run (coordinator or worker turns) or its engram saves still outstanding, a download or install, git work of the task board, and the rest listed in design D7.
6. **Failure handling**: a refusal changes nothing; `exec` failing keeps the old process, which adopts its own panes again; a new binary that cannot adopt falls back to scope 1 or to the old binary; panes are never lost silently.
7. Docs: the sections "Update notices" and "When you close lazarobox" of README.md and the same two of README.es.md («Avisos de actualización», «Al cerrar lazarobox»), in the same pull request; CHANGELOG.

Out of scope:

- Saving a session to disk to reopen after a real quit or a reboot (the reload state lives only across one `exec`).
- The full reload (scope 2) on macOS. It is left for the end, not dropped (owner, 2026-12-16): until then macOS runs scope 1.
- Reloading a different install (a distro package, a local build) than the one the Updates row installed, unless Open question 1 decides otherwise.
- Keeping in-flight chat turns, approvals, orchestrator runs (and the saves of their handoffs to engram) or downloads alive across the reload: they refuse it instead. The orchestrator's `handoff` module is unrelated to this change's reload state.
- Native Windows: lazarobox has no native Windows build (README.md:131, :135); WSL is Linux here.

## Approach (short; the detail is in design.md)

- `exec` keeps the PID (probed on this machine, design D1), so the pane shells stay children of lazarobox and `LAZAROBOX=<pid>` (src/core/pty/mod.rs:53-56) stays true.
- portable-pty marks every PTY master close-on-exec (portable-pty 0.9.0 `src/unix.rs:64`) and its reader and writer clones too (`filedescriptor` `F_DUPFD_CLOEXEC`, `src/unix.rs:149`). The reload clears `FD_CLOEXEC` only on the descriptors it keeps: one master per live pane, the reload state descriptor and, on Linux, a descriptor of the old binary for the fallback. Probed: a close-on-exec master closes at `exec` and the shell dies of SIGHUP; a master without it survives and the shell answers through it after `exec`.
- The pane readers stop at a freeze point first, so no output byte is read by the old process and lost: what the children write afterwards stays in the kernel PTY buffer for the new process.
- The `__watch` watcher never lists pane shells (src/runtime/proc.rs:65-72 registers only `GroupKill` users; src/runtime.rs:2041-2064 spawns panes without one; README.md:208). It does list chat engines, MCP servers, the managed llama-server and short probes, and it stops them when its stdin pipe closes, which `exec` does (probed: EOF 10 ms after `exec`). The reload therefore stops those restartable groups first, exactly as quitting does, and refuses when anything listed is user work.
- The screen is serialized from the `vt100` parser through its public API, with the primary screen captured when an application enters the alternate screen; full-screen applications get a resize nudge so they redraw themselves (design D5, Open question 2).

## Slices (advisory, about 400 production lines each; tests and docs may exceed)

| Slice | What | Production lines |
|---|---|---|
| S1 | Reload state container and layout export/import (pure core), agent panes, ended panes with their text and a chat's limits included | 300-380 |
| S2a | The way out of the loop, the `run` split, starting again from its own state; no visible change | 180-260 |
| S2b | `__adopt`, the new-binary probe, the teardown, `exec`, a usable terminal on every failure; no visible change | 240-340 |
| S2c | Busy check (chats, runs, run store, connectors, task git, project memory, menu draft, history barrier); no visible change | 260-360 |
| S2d | Chats, agents and ended panes after the restart, a chat's limits; no visible change | 245-345 |
| S2e | Scope 1 on: the key, the prompt, the texts, docs | 180-260 |
| S3 | Screen snapshot core (pure: encoder, alternate-screen capture, restore) | 250-350 |
| S4 | PTY freeze and adoption (reader with a stop pipe, adopted handle, `FD_CLOEXEC`) | 285-385 |
| S5a | Scope 2: watcher, MCP and llama-server teardown before `exec` | 80-150 |
| S5b | Scope 2 adoption in the new process (two passes), nudge; no key reaches it yet | 205-310 |
| S6 | Fallbacks: per-pane fallback, old-binary fallback on Linux, notices; Enter runs scope 2 on Linux and WSL; docs | 200-300 |
| S7 | Full reload on macOS: deferred to the end (owner, 2026-12-16) | not estimated |

The numbers are estimates. S2 was one slice of 300-380 lines; with the split of `run`, the larger busy check and the chats' limits it would be 1105-1565, so it is five. No slice is estimated over 400; S1 and S4 are the closest. If S1 or S2d passes it, the ended panes (tasks 1.3b, 2.27a and 2.27b) get a PR of their own. The busy check comes before the key: scope 1 runs it too. S1 to S2e ship scope 1 on their own (Open question 5). Each later slice keeps scope 1 working, and scope 2 is turned on only by S6, when its fallbacks exist.

## Risks

- **`exec` is one-way.** Once it succeeds the old program is gone; a new binary that dies before adopting takes the panes with it. Mitigated by probing the new binary before `exec` (D9), by the Linux old-binary fallback (D10) and by catching panics during adoption.
- **Screen fidelity.** `vt100` 0.16.2 does not expose the scroll region, origin mode, the saved cursor or the inactive grid (design D5). Shells are unaffected in practice (inferred); full-screen programs are asked to redraw.
- **Secrets.** The reload state holds screen text and scrollback (in scope 1, only the text of panes whose program had ended). It never has a name on disk on Linux (memfd), is unlinked at once elsewhere, is 0600, and is closed as soon as it is read (D3).
- **Residual risks** (design section 4): the old-binary fallback is Linux-only, so on macOS a failed adoption would lose every pane, which is why scope 2 is not offered there yet; a new binary that passes the `--formats` probe but fails to adopt is saved only by that Linux fallback; a SIGHUP mid-reload and a second `CSI ? 1049 h` were not probed; macOS was never probed.
- **Platforms.** Only Linux (WSL2 included) was probed. On macOS CI builds lazarobox and passes its tests, but nobody has used it by hand there and 1.0 does not support it officially (README.md:130, :218); `exec` with live PTYs was never tried on a Mac.
- **What restricts a chat must survive.** A chat launched for a task has caps on its tools that live only in memory. Reopening it without them would give it more than the user allowed, so the reload state carries them, while everything the user *granted* is dropped (design D12).
- **The terminal.** It stays raw across `exec`. Every failure the new binary can handle puts it back, from a value that does not depend on the reload state (D11). A new binary that dies before its own `main` leaves it raw, and the user needs `reset`.

## Open questions

Options, tradeoffs and a recommendation for each are in design.md, "Open questions".

Settled by the owner in issue #598:

- The screen comes back with its scrollback, serialized from `vt100` (2026-11-10 18:47, decision 1; Q2).
- Busy means work that lives inside the lazarobox process; a long command in a shell does not refuse (decision 2; the rule behind Q3).
- The reload state has its own format version, and an unreadable one falls back (decision 4; D3, D10).
- **Platforms (2026-12-16): scope 2 ships for Linux and WSL first; macOS stays on scope 1 and its full reload is left for the end, not dropped** (Q4; this replaces the macOS part of decision 3). The platform tasks (6.7 and 6.9) are no longer blocked.

Approved by the owner on 2026-12-16, as recommended in design.md:

| Question | Decision | Does the user see it? |
|---|---|---|
| Q1 key | Enter on the Updates row, after an install in this run | yes |
| Q3 idle chat | it reloads without a prompt | yes |
| Q5 order | scope 1 ships first | yes |
| Q6 agent panes | scope 1: a shell in the worktree, with a line; scope 2: the agent goes on | yes |
| Q7 reopening a chat | the same steps as a resume from the list | only when the folder is broad or gone |
| Q8 engram `End` | sent, as quitting does | no |
| Q9 `chat.db` | opened after the adoption succeeded (scope 2) | only if a reload fails |
| Q10 a chat's limits | carried; what the user granted is not | no |

Answered by the owner on 2026-12-16, against the recommendation (a shell with a line):

- **Q11: a pane whose program had already ended is kept after the reload, marked as finished, and only the user closes it.** Verbatim: "si, que cuando acaben se mantenga y lo vayamos cerrando nosotros marcándonos que esos agentes han acabado". It does not block the reload and no process is started for it. Since #1089 the same rule holds without a reload, with a record and a mark on the pane, and the reload carries both. In scope 2 its screen and scrollback come back whole; in scope 1 as plain text, without colours and with at most 256 KiB of the newest rows (design D3).

Open for the owner: whether an agent still running at a scope 1 reload should also keep its pane, marked, instead of leaving a shell (Q6; design, Open question 11).
