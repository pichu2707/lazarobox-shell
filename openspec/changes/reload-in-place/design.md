# Design: Reload in place after an update

Traceability: issue #598 and the owner's comment of 2026-11-10 (quoted in proposal.md). Scope 2 is the goal; scope 1 is the stepping stone and the fallback. On 2026-12-16 the owner decided that scope 2 ships for Linux and WSL first and that macOS stays on scope 1, its full reload left for the end (Q4).

Naming. The **reload state** is what the old process passes to the new one across `exec` (D3). It is unrelated to the orchestrator's `handoff` module (src/app/handoff.rs), which saves a run's handoffs to engram; this change never uses "handoff" for its own state.

Evidence marks. **V** = checked in the code on `main` at 0d19af29 (1.62.0) (cited `path:line`; first written against 3b9548c2, 1.27.0, and refreshed on 2026-12-16; what is said of ended panes, in §1.1, D3 and Q11, is at 6f41b955, which has #1089), or in a dependency's source in `~/.cargo/registry` at the version locked in `Cargo.lock`. **P** = probed on this machine (Linux 6.18, WSL2) with the throwaway Python probes listed at the end. **I** = inferred, not checked. **U** = OS or terminal behaviour not probed.

## 1. What exists today

### 1.1 The update flow (V)

- The notice is pure in `src/core/update.rs` (module doc, :1-8); the request and cache in `src/runtime/update.rs` (:1-8, `cache_path` :44).
- Enter on the Updates row runs `cargo install lazarobox-shell --locked --version <v> --root <root>` in a new tab (README.md:499-504; the plan, src/core/update.rs:291-318). Starting it closes the menu as Esc does (src/app.rs:2340-2343).
- When the pane's job ends with 0, `update_ended` sets `installed` (`update_ended`, src/app.rs:2351-2380): the notice `Updated to X.Y.Z. Restart lazarobox to use it.` (src/core/update.rs:375-378), the row `X.Y.Z installed: restart` (:380-383), the footer `Updated to X.Y.Z · restart lazarobox to use it` (src/core/menu.rs:3531). After that, `r` does nothing (`can_check_update`, src/core/menu.rs:1928-1930) and Enter has no effect (src/core/menu.rs:2750-2756; config-menu spec "Notify, Sound and Updates keys", openspec/specs/config-menu/spec.md:935).
- `InstallEnv.exe` is the running binary's canonical path, read once at start-up (`InstallEnv`, src/core/update.rs:321-337); after a `cargo install` the same path holds the new binary. `std::env::current_exe()` on Linux would read `/proc/self/exe`, which then ends in ` (deleted)` (P, probe 3), so the reload uses `InstallEnv.exe`. That field is an `Option` (:325): with `None` the reload is refused (D9).
- **An ended pane** is one whose program is gone and which is still shown (agent-launch "The pane of an ended terminal agent stays", terminal-session "Shell exit and shutdown"; #1089). `on_pty_exited` (src/app.rs:2407-2441) decides which stay; a shell's pane still closes by itself:
  - **the pane of a task's agent always stays**, however it ended, with a mark on a row of its own below its last text: `[claude finished (exit code 0)]`, `[claude finished]`, `[claude was killed (Terminated)]` or `[claude stopped from the board]` (`Ran::mark`, src/app/ended.rs:37-57). Stopping it from the board keeps it too (src/app/tasks/launch.rs:924-950);
  - a failed update tab always stays, and one that worked only when it is the last pane of the app. Its mark is its own last line, `The update did not finish (error N)` and the like (`update_ended`, src/app.rs:2373-2402; README.md:505);
  - a job (`report_status`) is only an update or an agent, so there is no third case.

  The pane keeps a **record**, `Ended { ran, marked }` (src/app/ended.rs:8-32): `Ran::Agent` with the program, the exit `status`, the `signal` (its name; `PtyEvent::Signal`, src/core/pty/mod.rs:89-91, comes before a `Status` of 1 that is no exit code), `stopped` and the task; or `Ran::Update` with the version and whether it was installed. An agent's is prepared at spawn (`PtyPane::agent`, src/app.rs:979-983), so it does not depend on the task or its link. When the mark is written the modes the program left on are reset and a full-screen program's last frame is drawn on the main screen, so a marked agent pane is never on the alternate screen (`reset_modes`, src/app/ended.rs:59-83).

  A key or a paste in an ended agent's pane is not written and shows `Ctrl+Space w q closes this pane · claude finished, nothing runs here` (`say_ended`, src/app/ended.rs:148-169); in an ended update tab it still does nothing, with no notice. Copy mode and scrolling work in both. No command is typed into an ended pane (src/app/run.rs:446-449, :577), and `list_panes` shows an agent's as `(ended)`, because the runtime is told with `Effect::PaneEnded` (src/runtime.rs:1760-1763, :2099-2101). `Ctrl+Space w q` closes it after `Close pane? (y/n)`, or asks to quit when it is the only pane. The board's tile reads done, failed or cancelled over a copy of the last 24 rows, for the last 8 ended agents of a task (`end_term`, src/app/tasks/launch.rs:858-886; :43), in memory only.

### 1.2 Panes and PTYs (V)

- `SpawnSpec` (src/core/pty/mod.rs:15-36) sets `TERM`, `COLORTERM` and `LAZAROBOX=<std::process::id()>` (:50-57). `exec` keeps the PID (P, probe 1), so the marker stays true without a change.
- The adapter is portable-pty 0.9.0 (Cargo.toml:40; src/core/pty/portable.rs). `spawn_portable` (:214, through `spawn_with_grace`, :219-302) opens the PTY, spawns the child (portable-pty calls `setsid` and `TIOCSCTTY`, portable-pty `src/unix.rs:257-271`), drops the slave (:239-240), then starts three detached threads: the reader on a clone of the master (:242, :254-263), the writer fed by a `std::sync::mpsc` channel (:243, :265-276) and the waiter that owns the `Child` and blocks on `wait()` (:278-292).
- **CLOEXEC.** portable-pty sets `FD_CLOEXEC` on the master and the slave right after `openpty` (portable-pty `src/unix.rs:60-65`). `try_clone_reader` and `take_writer` clone the master with `F_DUPFD_CLOEXEC` (portable-pty `src/unix.rs:352-363`; `filedescriptor` `src/unix.rs:144-166`). The child closes every descriptor above 2 before its `exec` (`close_random_fds`, portable-pty `src/unix.rs:152-176`, called at :276). So today **no PTY descriptor survives an `exec` of lazarobox**, and none leaks into a pane.
- The master's raw descriptor is reachable: `MasterPty::as_raw_fd` (portable-pty `src/unix.rs:366-368`). There is no constructor from a raw descriptor (the fields are private), so adoption needs its own handle (D6).
- `PortableHandle` kills the child's group on drop: SIGHUP, 300 ms, SIGKILL (src/core/pty/portable.rs:138-166, 187-191). `exec` runs no destructors, so the handles must simply stay alive until `exec` (I, standard: `execve` replaces the image).
- `Panes` (src/runtime.rs:1571) holds `handles: HashMap<PaneId, Box<dyn PtyHandle>>` (:1572) and `sessions: Vec<jobs::Session>` (:1665), the session of every pane spawned, closed ones included, which the quit prompt names (`spawn_pane`, :2041-2064).
- Each PTY pane's screen is a `Pane` around `vt100::Parser<Responder>` (src/core/pane.rs:182-191) with `SCROLLBACK_LINES = 10_000` (src/app.rs:119, :1056). `Responder` keeps state `vt100` does not: the DECSCUSR cursor shape, the last OSC 7 folder, the hostname, mode 1004 focus reports and the OSC 8 hyperlinks the child drew (`links`, src/core/pane.rs:115-126, 167-169). `feed` goes through `process_counting_evictions`, which counts evicted rows, gives the links their base line and already notices a switch of the alternate screen (:210-213, :239-257).
- App-side pane state: `PaneState` (src/app.rs:1047-1050), `PtyPane` (:955-976: `emu`, `proc_cwd`, `update`, `line_pending`, `run`, `user_dirty`, `typed`, `after_menu`), `Tab` (:1115-1123: `tree`, `focus`, `zoom`, `last_shell`), `App.tabs`, `active`, `ids` (:1167-1171). The layout tree is `Node`/`Split` with `axis` and `weights` (src/core/layout.rs:57-68); `PaneId` is a `u32` never reused (:5-6, :109-130). `PaneId.0` and `PaneIds.next` are private and only a test can build an arbitrary id (:17-21), so the import needs two small constructors there (D3).
- What a new pane can be is `NewPane` (src/app.rs:1018-1043): `Shell`, `Update`, `Chat`, and since 1.27.0 `Agent` (a task's terminal agent: `claude`, `codex`, `gemini` or `opencode`, run directly in the task's worktree) and `Connector` (a plain shell in `$HOME` with a line typed into it). `PaneContent` still has two cases, `Pty` and `Chat` (:1006-1009): an agent pane is a `PtyPane` with nothing in it that says so. What says so is the task link (`App.task_links`, :1370, `Link::Term` with the program, src/core/tasks/launch.rs:351-355, 334-344; `task_of`, src/app/tasks/launch.rs:166-171). Its spec carries an `AgentGuard`, and `spawn_pane` vets the worktree and the program before it starts (src/runtime.rs:2042-2053).
- `PtyHandle` also has `echo_off` (src/core/pty/mod.rs:113-119): the pane's termios say that a program is reading a password. Its default, `None`, reads as "echo on", so every handle over a real PTY must implement it (D6).

### 1.3 The watcher (V)

- `lazarobox-shell __watch` is started first thing in `run` (src/runtime.rs:257, `watch::start`, src/runtime/watch.rs:69-77), in its own session (:90-119), from `/proc/self/exe` on Linux (:121-128).
- lazarobox writes `+ <pgid> <start>` for each group a `GroupKill` arms and `- <pgid>` when it disarms (src/runtime/watch.rs:5-7, 132-150; src/runtime/proc.rs:65-72, 98-102). Users of `GroupKill`: chat CLI engines, AI detection probes, the managed llama-server, MCP servers, Hugging Face downloads, the llama-server install and the tool runner (`grep -rln GroupKill src`).
- **When its stdin ends**, the watcher sends SIGHUP and SIGTERM to every listed group, waits `GRACE` (3 s) and SIGKILLs the rest (src/runtime/watch.rs:8-10, 159-176, 217-250). Groups 0, 1 and its own are never signalled, nor a group whose leader changed (:11-14, 199-211).
- The pipe's write end is a `ChildStdin` made by `std::process::Command` (src/runtime/watch.rs:92-109). Rust's standard library creates descriptors close-on-exec (I, documented std behaviour; the probe confirmed the effect for a close-on-exec pipe: the reader sees EOF about 10 ms after the writer's `exec`, P probe 4).
- **Pane shells are not listed** (src/runtime.rs:2041-2064 arms no `GroupKill`; README.md:208 "Pane shells do not go through the watcher"). A pane shell dies with lazarobox only through its PTY: the master closes and the kernel hangs up the session (P, probe 2: SIGHUP).

### 1.4 Quit and the terminal (V)

- `main` dispatches the hidden subcommands before the nesting guard and before any thread exists (src/main.rs:9-30), then classifies the command line (:36-50; an unknown word exits 2, src/core/cli.rs:39-52, 56-73), runs the guard (:51-56) and builds the tokio runtime under a `QuitGuard` (:57-66; src/runtime.rs:216-251).
- `run` (src/runtime.rs:254-952, one function of about 700 lines) opens the chat store (:769), spawns the first pane before the UI (:894), then `ratatui::init()` (:897), `enter_modes` (bracketed paste, focus change, modifyOtherKeys off; :902, :2993-2997) and the loop (`event_loop`, :904, :1176-1186, which calls `run_loop`, :1200). After the loop: `restore()` (:910, :2999-3007), then the quit order (:914-950): polite stop of every listed group (`watch::stop_listed(QUIT_GRACE)`, 2 s, :930), store drain (:931), memory flush and chat shutdown (:933-941), PTY teardown (:943), then the jobs left running are printed.
- The loop has no result that says why it ended. `Outcome` (:1565-1568) is what `Panes::apply` returns for one batch of effects; `drive` turns it into a `bool` (:2830-2847), `step` passes it on (:2851-2853), and each arm of `run_loop` then does `return Ok(())`, as it does for SIGTERM, SIGHUP and a closed input. `run_loop` owns the `App` and drops it on return.
- Before the loop ends, a quit emits its last effects (`quit_effects`, src/app/notes.rs:492-505): for every chat the `Append` of what is not stored and, when notes were written in this view or a summary was approved, engram's `End` (`take_end`, src/core/ai/chat/memory.rs:974-995); then `BatchClose` for every chat, then `Quit`.
- Two workers added since 1.27.0 are not waited for at quit: the local project memory, one thread with a queue (`.lzr/`: notes, ledger, the tasks file; src/runtime/memory_local.rs:50-54, 90-139), and the task board's git, **one detached thread per command** that runs `git` with a plain `Command`, no `GroupKill` (src/runtime/task_git.rs:164-192, 489-500, 546-577).
- `ratatui::init` enables raw mode and enters the alternate screen (ratatui 0.30.2 `src/init.rs:397-400`). crossterm keeps the terminal mode from **before** raw mode in a process-wide static and only captures it when raw mode is off (crossterm 0.29.0 `src/terminal/sys/unix.rs:30, 108-121`). A new process that inherits a raw terminal would capture raw as "original" and leave the terminal raw on its final quit (I, from that code).
- SIGTERM and SIGHUP are handled by tokio (src/runtime.rs:181-203).
- The quit prompt names the jobs still running in the panes' sessions (modal-input spec, openspec/specs/modal-input/spec.md:822; archived change `2026-10-31-quit-names-pane-jobs`) and a shared llama-server that is answering (:845). Both answers arrive as events that only the open quit prompt accepts (`StillRunning`, `ServerAnswersOthers`, src/app.rs:2576-2587), and the label also says when a chat waits for a command (:1888-1920).

### 1.5 Other state (V unless marked)

| State | Where | Persisted today |
|---|---|---|
| Tabs, layout, focus, zoom, last shell | `App.tabs` (src/app.rs:1167), `Tab` (:1115-1123) | no |
| Pane folders | OSC 7 in `Responder.cwd` (src/core/pane.rs:119), `/proc` poll `proc_cwd` (src/app.rs:958); `effective_cwd` picks (:1106-1111) | no |
| Chat conversations | SQLite store; `ChatStore::conversation()` (src/core/ai/chat/store.rs:471) | yes, messages; resume by id (chat-history "Resume", openspec/specs/chat-history/spec.md:254) |
| Chat in-flight turn, approvals, staged writes | `ChatState` (`folder_busy`, src/core/ai/chat/folder.rs:339-355) | no (a partial answer is saved on close) |
| Orchestrator runs | the run of each orchestrating chat in `RunManager.runs: Mutex<HashMap<PaneId, Live>>` (src/runtime/orchestra.rs:606-614, :665; its worker turns are tokio tasks and engine process groups), `orch_run()` (src/core/ai/chat/mod.rs:840), `run_stores: HashMap<RunId, handoff::RunStore>` (src/app.rs:1198; the orchestrator's engram saves, src/app/handoff.rs, unrelated to this change's reload state) | rows in the chat store; a restart leaves a live run "interrupted" and offers a resume (src/app/run_resume.rs:1-12) |
| MCP hub sockets | `$XDG_RUNTIME_DIR/lazarobox` else `<data>/run` (src/runtime/mcp/mod.rs:165-174), `s-<pid>-<tail>.sock` 0600 (src/runtime/mcp/session.rs:226-237); swept at start by `comm` (:179-191, :340-356) | no |
| User MCP servers | started on demand (mcp-servers "Lifecycle") | no |
| Managed llama-server | `chat::Managed` (src/runtime.rs:498-510), stopped on quit | no; restarted by the next llamacpp turn |
| Engram link | memory worker (`memory_for`, src/runtime.rs:1003-1010); `engram serve` is never listed (src/runtime/watch.rs:17-18) | the notes are in engram |
| WSL drive write grant | in memory until the app closes (README.md:742) | no |
| What the user granted to one chat | `tool_grants`, `github_granted`, `drive_grant`, auto-apply (src/core/ai/chat/mod.rs:592-608) | no; a resume ends them (src/app/history.rs:576-582) |
| What restricts one chat | `loadout`, the caps of the task it was launched for (src/core/ai/chat/mod.rs:595-598: "Kept across a resume and a folder change, never widened by a menu change"); `approval_mode`, when the user chose `ask` over a configured `run` | no, and **losing either would widen the chat** (D12) |
| ORCH flag of a chat | `ChatState.orch`, toggled by key (src/app/orchestra.rs:1343-1345) | no |
| Task board | the tasks are in `.lzr/tasks.json`; the open board, the links from a task to its panes, launches, removals and late saves are in `App` (src/app.rs:1362-1386) | tasks yes, the rest no |
| Questions about a contradicting note | `note_questions` (src/core/ai/chat/memory.rs:218), closed when the turn ends (src/app/chat.rs:921) | no |

### 1.6 Platforms (V)

lazarobox is Unix-only (`std::os::unix` throughout, e.g. src/runtime/watch.rs:29); 1.0 is Linux-only and macOS is not officially supported (README.md:218), though CI builds it and passes every test on macOS arm64 and Intel (README.md:130, "untested by hand"); Windows means WSL (README.md:131, :135). WSL2 runs a Linux kernel: the probes below ran on WSL2. WSL1: U. macOS: same POSIX `execve` rules (PID kept, descriptors without `FD_CLOEXEC` inherited, other threads destroyed), U on a real Mac; no `/proc`, so no D10 fallback there.

lazarobox already replaces its own image in one place: the jail helper `__jail-exec` is dispatched before any thread exists (src/main.rs:10-15), execs the engine (src/runtime/jail.rs:394, :556) and carries a status descriptor across it (:76-92). That is a one-thread process with no terminal, so it shows the descriptor handling but does not probe the reload.

## 2. Design

### D1. The reload is an `exec` of the installed binary, from the main thread

The loop ends without saying why today (§1.4), so the reload needs its own way out:

1. Once everything in "The order of a reload" below has passed, the app emits `Effect::Reload { scope }`, **alone**: the last effects (engram's `End`, the discard of the batches) cannot be taken back, so they wait until nothing can refuse any more. `Outcome` (src/runtime.rs:1565-1568) gets a third value, `Reload`, which the runtime gives only when its own checks pass (D7).
2. `drive` and `step` return that `Outcome` instead of a `bool`, and every arm of `run_loop` that ends the loop on it returns why: `Ok(Exit::Quit)` or `Ok(Exit::Reload(state))`. SIGTERM, SIGHUP, a closed input and an error always mean `Quit`: only the app's own effect can reload.
3. Inside `run_loop`, on `Reload`: the app gives its last effects (those of `quit_effects` without the `Quit`, src/app/notes.rs:492-505), they are applied, and then the layout is exported. It happens there because `run_loop` owns the `App` and drops it on return (:1200-1207). `event_loop` (:1176-1186) passes the result on.
4. `run` then runs the reload's teardown (D2, D8) instead of the quit order, writes the state and execs.

**The order of a reload.**

1. Enter: the app's busy check (D7). A refusal shows in the menu's footer.
2. The probe of the new binary (D9), a child with a 5 s bound, so it runs aside and answers with an event; the footer reads `Checking the new version…`. Any key, click or paste before the answer cancels the reload and does nothing else; the footer then reads `reload cancelled`, and the late answer is dropped. So the user can open nothing meanwhile (the task board, a form) for the answer to land on.
3. Scope 1: the `Restart?` prompt, **with the menu still open under it**. Today `menu.is_some()` means `InputMode::Menu` (src/app.rs:164-166) and an answered prompt goes to `Terminal` (:4115-4119); for this prompt alone the menu stays and `n`, Esc or any other key gives the input back to it. Nothing was closed, stopped or discarded.
4. `y`, or the probe's answer in scope 2: the app's busy check **again**, because a prompt can stay open for minutes while events go on arriving and change what the first check saw. A refusal goes back to the menu with its reason.
5. The history barrier: the app sends what the chats have not stored and a new store command that is answered when everything before it is written. No answer within `STORE_JOIN_BOUND` (2 s, src/runtime.rs:156) refuses with `the chat history is still being written`, and lazarobox goes on. The footer reads `Saving the chats before the reload…`, and a key, click or paste cancels as in step 2: a message sent now would queue a write behind the barrier. When the answer arrives, the app runs its busy check **once more and emits `Effect::Reload` in that same update**, so no event fits between the check and the effect. Whatever started after step 4 is seen there and refuses with its reason.
6. `Effect::Reload`: the runtime's own checks (D7), then the end of the loop. The menu is never closed by a step of its own: it has nothing to save and goes with the `App`, so a refusal at any step still finds it open to show the reason.

Everything that can refuse without a trace happens before the loop ends. After that the `App` is gone, so a later failure (the state, the flags, `exec`) cannot "go on" as if nothing had happened: the old process starts again **from its own state, in the same process**, through `run_adopted` (D10).

`run` is split so that a start from the command line and a start from a reload state share everything but the first panes: `run(start_args)` and `run_adopted(state)` both build the app and the runtime through the same function. It is mostly moved code, but `run` is about 700 lines today, so it is a slice of its own (S2a). `exec` and `__adopt` are the next one (S2b).

The future of `run` is driven by `block_on` on the main thread (src/main.rs:62-66), so `exec` is called there (I: tokio's multi-thread `block_on` runs the future on the calling thread).

`execve` from a multi-threaded process destroys the other threads and keeps the PID (P, probe 1, with three extra threads). The `QuitGuard` drop (src/runtime.rs:245-251) never runs: nothing waits for the runtime.

Command line: `<InstallEnv.exe> __adopt --termios <hex> --state-fd <n> [--fallback-exe-fd <m>]`. `__adopt` is a hidden subcommand added to `KNOWN` (src/core/cli.rs:36) and dispatched in `main` before the nesting guard, like `__watch` (src/main.rs:23-26); it then builds the tokio runtime, gives it to a `QuitGuard` as `main` does today (src/main.rs:57-66; without it a wedged blocking thread could hold every quit after a reload) and calls `runtime::run_adopted`. The user's own arguments are not repeated: `--check-prefix` is not run again, and `--dir` has done its work, so the state carries the folder it gave (`launch_cwd`, src/app.rs:1244), which new panes fall back to. Being a subcommand, it is exempt from the guard (terminal-session "Nesting guard"), which matters for a lazarobox started with `--force` inside a pane.

### D2. Two scopes, one path

| Step | Scope 1 (restart keeping the layout) | Scope 2 (reload in place) |
|---|---|---|
| Busy check | D7 | D7; running pane programs are fine |
| Probe the new binary | D9 | D9 |
| Prompt | names the agents and jobs, like quit; D7 again on `y` | none; D7 again after the probe |
| History barrier | D1, step 5 | same |
| Last effects of the chats | as at quit: unsaved messages and usage, engram's `End` when there is one (Q8) | same |
| Store queue, memory flush, chat shutdown | drained as at quit, inside the same bounds | same |
| Children of lazarobox (chats, MCP, llama-server) | stopped as at quit | stopped as at quit (D8) |
| Pane children | torn down as at quit | frozen (D6), masters kept |
| Reload state | layout, folders, chats | layout, folders, chats, masters, screens |
| Terminal | stays raw on the alternate screen (D11) | same |
| New process | new shells in the saved folders | adopts each pane (D6) |

Scope 2 falls back to scope 1 per pane (D10).

### D3. The reload state file

**Location and life.**

- Linux: `memfd_create("lazarobox-reload-state", MFD_ALLOW_SEALING)` without `MFD_CLOEXEC`: no name on any filesystem, never on disk. `memfd_create` gives the file mode 0777 (probed: `fstat` reads `0o100777`), which the reader's own check below would refuse; the writer calls `fchmod(fd, 0o600)` **before** sealing (sealing does not block `fchmod`, but doing it first keeps one order to test). Sealed (`F_SEAL_WRITE | F_SEAL_GROW | F_SEAL_SHRINK`) once written.
- Elsewhere (macOS): `open(<private dir>/reload-state-<pid>-<16 random hex>, O_CREAT|O_EXCL|O_NOFOLLOW|O_RDWR, 0600)` in the 0700 private folder the MCP sockets already use (`$XDG_RUNTIME_DIR/lazarobox`, else `<data>/run`; `candidate_dirs`, src/runtime/mcp/mod.rs:165-174; `ensure_private_dir`, session.rs:180-183), written, then **unlinked at once**, before `exec`. Only the descriptor remains.
- The descriptor is the only way to it. The new process reads it whole, checks it (below) and never writes it back. It keeps the descriptor open until adoption has fully succeeded (D10) and only then closes it; on a refusal or a failed adoption the fallback path rewinds it with `lseek(fd, 0, SEEK_SET)` before `execveat`, because a read leaves the offset at EOF. When the process ends for any reason, the kernel frees it.
- Mode 0600 and owner: the reader checks with `fstat` that it is a regular file owned by its own uid with no group or other bits, and at most `STATE_CAP` (64 MiB) long; anything else is refused as unreadable (D10).

**Format** (binary container, version 1):

```
"LAZAROBOX-RELOAD-STATE\n"                      23 bytes, magic
u32 LE  format version                     1
u32 LE  header length H
H bytes JSON header (UTF-8)
u32 LE  blob count B, then B × (u32 LE length, bytes)
```

The JSON header is built by hand with `serde_json::Value` (the crate has `serde_json` but no serde derive, Cargo.toml:47; `src/core/update.rs` does the same). Blobs hold the screen snapshots (D5), referenced by index, so screen bytes are never escaped into JSON. Header fields:

```json
{
  "writer": "1.62.0",              // CARGO_PKG_VERSION of the writer, for messages only
  "pid": 12345,                    // must equal getpid() of the reader
  "created": 1762790400,           // seconds; older than 30 s is refused
  "scope": 2,
  "term": {"cols": 200, "rows": 50},
  "start_dir": "/home/u/p",
  "active": 0, "next_pane_id": 9,
  "tabs": [{"tree": {"split": {"axis": "x", "weights": [1, 1],
                                "children": [{"leaf": 1}, {"leaf": 4}]}},
            "focus": 4, "zoom": false, "last_shell": 1},
           {"tree": {"leaf": 3}, "focus": 3, "zoom": false, "last_shell": null},
           {"tree": {"leaf": 6}, "focus": 6, "zoom": false, "last_shell": null}],
  "panes": [
    {"id": 1, "kind": "shell", "rows": 49, "cols": 99,
     "fd": 7, "pid": 23001, "start": 8123456, "status_wanted": false,
     "cwd": "/home/u/p", "screen": 0},
    {"id": 3, "kind": "ended", "ran": "update", "version": "1.62.0", "installed": false,
     "marked": true, "cwd": "/home/u", "rows": 49, "cols": 99, "screen": 1},
    {"id": 4, "kind": "chat", "conversation": 812, "folder": "/home/u/p",
     "draft": "and then", "orch": false, "approval": "ask",
     "loadout": null, "task": null},
    {"id": 6, "kind": "agent", "program": "claude", "task": 17,
     "repo": "/home/u/p", "cwd": "/home/u/p-wt/task-17", "rows": 49, "cols": 99}
  ],
  "sessions": [{"sid": 23001, "start": 8123456}],
  "notice": null
}
```

- `kind`: `shell` (a live child, scope 2 adopts it), `job` (a live child whose exit status is reported, `report_status`, src/core/pty/mod.rs:29), `ended` (the child is gone and the pane is kept, like a failed update tab; its fields are below), `agent` (a task's terminal agent: `program` is one of `TERMINAL_AGENTS`, src/core/tasks/launch.rs:312, and any other name refuses the state), `chat`. A connector tab is a `shell`: its typed line blocks the reload until it is typed (D7). What scope 1 and scope 2 do with an `agent` is Q6.
- **What each kind becomes in scope 1** (no screen is carried there, only the text of ended panes):

  | Kind | In the new process |
  |---|---|
  | `shell`, a connector tab included | a shell in its last folder; a connector's line is not typed again |
  | `agent` | a shell in its worktree, with the line of Q6 |
  | `job` | only an update pane or an agent can be one (src/app.rs:3641, src/core/tasks/launch.rs:386). An agent has its own kind and a running update refuses the reload (D7), so a scope 1 state never holds a `job`, and a reader refuses one that does |
  | `ended` | an ended pane in the same place, with its record and its text, the mark included; no process is started (Q11) |
  | `chat` with a conversation | reopened (Q7) |
  | `chat` with no conversation | a new chat in its folder, with its draft, ORCH flag, task and limits (D12). Nothing is resumed; with the history on it opens on the list, as any new chat does (src/app/history.rs:45-47), and the draft is under it |

- **An ended pane (Q11, owner, 2026-12-16).** A finished pane stays open until the user closes it, across a reload too. Its entry is the record it already has (§1.1), so nothing new is recorded in the app:

  | | Scope 1 | Scope 2 |
  |---|---|---|
  | Place, size, folder | kept | kept |
  | Record: program, status, signal, `stopped`, task; or version and `installed` | kept | kept |
  | Screen | kept as plain text; **colours and attributes are lost** | kept (D5) |
  | Scrollback | kept as plain text, the newest rows up to the bound; **older rows are lost**, and the first row then says `[older scrollback not kept by the reload]` | kept, with the bound of D5 |
  | Mark | kept: it is a row of the screen | the same |
  | Process | none, nothing is started | none: no descriptor, no pid, not adopted, not nudged |

  - `text` (scope 1) is the history and the screen as plain rows, read from the newest back, at most 256 KiB per pane, cleaned as the board's copy is (`grid_tail`, src/core/tasks/tail.rs:23-51, which reads the screen only: no control, bidi or format character). The reader cleans it again. Scope 2 carries `screen` instead.
  - `marked` is true for every pane that was shown as ended. It is false only for one found gone during the reload itself (D6, D10): that one gets the line `[the program in this pane ended during the reload]`, once. No other mark is added, so any number of reloads leaves one.
  - An agent program that is not in `TERMINAL_AGENTS` refuses the state, as for `agent`. A `signal` name is cleaned and cut to 64 characters.

  The new process builds a `Pane` of that size, feeds it the rows, puts the record back and sends `Effect::PaneEnded` for it, for an update tab too: it has no handle any more, and `list_panes` names a pane with no handle only when it was told. No `SpawnPane` is sent; a write, a resize or a close for a pane with no handle is ignored (src/runtime.rs, `effects_for_unknown_ids_are_ignored`). With the record back, the notice for a key, the refusal of a command and the way it closes are those of §1.1. It does not refuse the reload (D7), and the `Restart?` prompt does not name it, as the quit prompt does not.

  The board's tile comes back too (`Link::Term` with its end, counted from the reload, and the last 24 rows of the text), done, failed or cancelled as before. The tiles of agents whose pane the user had closed are not carried.

- `task` (on `agent` and `chat`): the task the pane was launched for, so the board still links them (Q6). `loadout` and `approval` (on `chat`): what restricts the chat (D12).
- Importing ids needs a `PaneId` constructor and a `PaneIds` one in src/core/layout.rs; both check what they get: no id twice, none at or above `next_pane_id`, every leaf of a tree has its pane and every pane one leaf.
- Scope 1 omits `fd`, `pid`, `start` and `screen`; scope 2 has them for live panes, and `screen` for ended ones too. `text` is only in scope 1 and only on an `ended` pane. `start` is the child's start time (`proc::start_time`), so the new process never adopts a recycled pid.
- `sessions` carries the quit prompt's list (src/runtime.rs:1665) so jobs of panes closed before the reload are still named after it.
- The host terminal's mode is **not** in the state: it must reach the new process even when the state cannot be read, so it travels as an argument (D11).
- Paths are JSON strings when they are UTF-8, else an array of bytes (a folder name that is not text still round-trips).
- Never in the reload state: the environment, tokens, `secrets.toml` values, the MCP session tokens, chat messages (they are in the store), approvals, anything the user granted to a chat (D12).
- Left out on purpose, and lost: the open board and its launches, the tiles of ended agents whose pane has closed, the agent overview, alerts, the MCP probe reports, the link list, a pane's `typed`, `line_pending`, `user_dirty` and `after_menu` marks, the worker models chosen for a run. None of them is work; what would be is in D7. A line being typed in the board (a title, a message to an agent) or in the Feedback form is not lost by a reload because it cannot be open when one is asked. Opened by the user, both take every key while they are open (`on_board_key`, src/app/tasks.rs:1150-1174; `handle_key`, src/core/menu.rs:2714-2722), the board is only left by closing it (:698-699), and the key of Q1 is on the menu's own list. The form can also open **without a key**: a chat turn that ends with an accepted issue draft opens it, over the menu's list too (`open_issue_draft`, src/app/tool.rs:407-438, called at src/app.rs:3941 and src/app/chat.rs:899). There the keys protect nothing; what does is that the turn is busy until it ends (D7), so the reload is refused while the draft waits. For a turn that would start and end inside the reload's own steps, the answers of steps 2 and 5 go on only while the menu shows its own list (`holds_a_view` is false); with the form open they cancel with `reload cancelled` and the form stays. Tasks pin both (2.21, 2.34).

**Version rule.** The reader accepts exactly the format versions it lists (version 1 at first). A later reader may add versions it can read; it never guesses at one it does not know. The writer's binary version is recorded for the messages, not for the decision: the decision is made before `exec` by asking the new binary (D9).

### D4. Which descriptors cross `exec`

Every descriptor lazarobox and its dependencies create is close-on-exec (portable-pty, `filedescriptor`, Rust std; §1.2, §1.3). The reload clears `FD_CLOEXEC` (`fcntl(fd, F_SETFD, flags & !FD_CLOEXEC)`) on exactly:

1. the master of each live pane (`MasterPty::as_raw_fd`), one per pane; the reader and writer clones stay close-on-exec and vanish;
2. the reload state descriptor;
3. on Linux, the old-binary descriptor (D10).

Plus 0, 1, 2 (the host terminal). If clearing fails for any of them, the reload is abandoned before `exec` and the flags already cleared are set back. If `exec` itself fails, the flags are set back too (D10). In the new process these descriptors arrive with `FD_CLOEXEC` cleared and it MUST keep them so on every adopted master, the state descriptor and the old-binary descriptor until adoption has fully succeeded (D10, point of no return): the fallback `execveat` must carry them again. Only then does it set `FD_CLOEXEC` on each adopted master and close the state and old-binary descriptors, so that no later child (a new shell, a probe, an engine) inherits a master. The integration test (D13) lists `/proc/self/fd` after `exec` and fails on any other descriptor. That test execs a test binary, which opens less than lazarobox does (the history, sockets, caches, tokio's own), so a second one reads `/proc/<pid>/fdinfo` of the **real** binary while it runs: every descriptor but 0, 1 and 2 must have the close-on-exec flag (P: the `flags` line shows it, `02000000`).

### D5. The screen snapshot

What `vt100` 0.16.2 offers (V, `~/.cargo/registry/.../vt100-0.16.2`): `Screen` is `Clone` (`src/screen.rs:54`), `Parser` is not (`src/parser.rs:3-6`). `state_formatted` = `contents_formatted` + `input_mode_formatted` (`src/screen.rs:224-229`): it clears, draws the visible rows of the **active** grid with their attributes and wrap flags, puts the cursor, then the cursor visibility, application keypad and cursor, bracketed paste, and mouse mode and encoding (:249-259, :379-405; `src/grid.rs:217-252`). It does not include the scrollback, the inactive grid (the primary screen while an application uses the alternate one), the scroll region, origin mode, the saved cursor (`src/grid.rs:4-16` keeps them private) or the window title. `set_scrollback` moves the view into history (`src/screen.rs:113-115`) and `rows_formatted` draws the rows in view (:273-298).

**Snapshot (written by the old process), per PTY pane:**

1. The **primary grid with its history**: on a `Screen` clone, page through the history with `set_scrollback` and `rows_formatted`, oldest first, then the visible rows; rows are joined so that a parser of the same width, fed them, pushes the old ones into its own history and keeps the wrap flags.
2. If the alternate screen is active, the primary grid in step 1 comes from the **clone taken when the application entered it**: `Pane::feed` (through `process_counting_evictions`, which each part must pass so the line count and the link base stay right) splits a chunk at `CSI ? 1049 h` / `CSI ? 1047 h` / `CSI ? 47 h`, feeds the part before, clones the `Screen` (the primary is complete at that moment and does not change while the alternate screen is active), then feeds the rest. Then `CSI ? 1049 h` and the alternate grid's `contents_formatted`.
3. `input_mode_formatted` of the active screen, the cursor position, and lazarobox's own state from `Responder`: DECSCUSR shape (`CSI n SP q`), `CSI ? 1004 h` when focus reports are on, and the OSC 7 folder as a field (not replayed).

**Restore (the new process):** a new `Pane` with the same size and scrollback (src/core/pane.rs:194-207) is fed the snapshot; the replies `feed` returns are discarded (src/core/pane.rs:210-213), so no answer reaches the child.

**Bounds.** One snapshot is at most 8 MiB; when the history would exceed it, the oldest rows are dropped and the first restored line says `[older scrollback not kept by the reload]`. The whole reload state is at most `STATE_CAP`.

**Redraw nudge for full-screen programs.** A pane on the alternate screen, or with a mouse mode on, gets a size change after adoption: `TIOCSWINSZ` to one row less, then back. Linux sends SIGWINCH only when the size changes (P, probe 5: a same-size `TIOCSWINSZ` sent none), so the nudge is two real changes; nvim, htop and less redraw on SIGWINCH (I). That repaints what the snapshot cannot carry (the scroll region, their own state).

**Known losses (I, from the API above):** scroll region and origin mode of a shell that set them (rare), the primary's saved cursor (DECSC), the window title (not used by lazarobox), OSC 8 hyperlinks (`vt100` does not keep them and lazarobox records them apart, in `Responder.links`: the text stays, the link of text drawn before the reload does not), the copy-mode selection and the view's scroll offset (reset to the bottom).

The alternative, a replay of a bounded raw output log, is compared in Open question 2.

### D6. Freezing and adopting a pane (scope 2)

**Freeze (old process).** Today the reader blocks in `read` on a clone of the master (`pump`, src/core/pty/portable.rs:196-210, the reader thread :254-263); bytes it has read but the app has not drawn would be lost at `exec`. The reader becomes a `poll` loop on the master and a per-pane stop pipe. On reload:

1. the runtime writes the stop byte to every reader; each reader finishes delivering its current chunk, acknowledges and returns **without** sending `Exited`;
2. the runtime drains the PTY channel into the app (every `Output` is fed to its `Pane`), so the screens are complete;
3. it waits up to 500 ms for every writer queue to be empty (a byte counter next to the channel, src/core/pty/portable.rs:265-276); a pane that does not read its input refuses the reload: `pane <n> is not reading its input`, and the readers restart;
4. from now on, what a child writes stays in the kernel's PTY buffer; the new process reads it.

The waiter thread is left blocked in `wait()`; it vanishes at `exec`. If it already reaped the child (the `reaped` channel, :92, :279-283), the pane is written as `ended` and not `marked`, with what it ran when that is known.

**Adopt (new process).** An `AdoptedHandle` implements `PtyHandle` (src/core/pty/mod.rs:101-140) over the raw master: the same `poll` reader and writer threads (started only after the point of no return, D10), `resize` by `TIOCSWINSZ`, `shell_in_foreground` and `probe` by `tcgetpgrp` as today (src/core/pty/portable.rs:115-136), `echo_off` by `tcgetattr` on the master as today (:122-127; the trait's default would read a password prompt as "echo on"), `kill` with the same SIGHUP / grace / SIGKILL escalation (:138-191), and a waiter that calls `waitpid(pid, 0)` and, for a pane that reports its exit, sends `Signal` before `Status` when a signal killed the child, as the portable one does (src/core/pty/portable.rs:288-294). An adopted agent's pane gets its record back (`PtyPane::agent`), so when the agent ends later the pane stays, marked, as if there had been no reload. The children are still children of this process (P, probe 1: `waitpid` on a child forked before `exec` returns its exit status after `exec`). Before adopting, the new process checks `proc::start_time(pid) == start`; `ECHILD` or a different start makes the pane `ended`.

New panes after the reload keep using `spawn_portable` with the stoppable reader.

### D7. What is busy

The reload is refused, nothing is changed and the reason is shown, while any of these holds. The first applicable reason is shown with the pane it concerns; the reasons are those the app already gives for a folder change where they exist (`ChatState::folder_busy`, src/core/ai/chat/folder.rs:339-355; `App::folder_busy`, src/app/folder.rs:56-66, which the check calls). The check runs three times, on Enter, before the history barrier and when the barrier answers (D1, steps 1, 4 and 5), always with the menu open: closing the menu is not free, since it stops a running install download and leaves a link session with nobody to see its link, which is then cancelled (`close_menu`, src/app.rs:2865-2955; src/app/connector.rs:153-164). It holds for both scopes, so it lands before the key does (S2c):

| Reason shown | Check |
|---|---|
| `chat <n>: an approval is pending` | `approvals.pending()`; the question of `git_fetch`, `git_pull` and `git_push` is one of them (`ApprovalAsk::GitRemote`) |
| `chat <n>: a note question is open` | `note_questions` is not empty (src/core/ai/chat/memory.rs:218). The turn is still open then, so without its own line the user would read `the model is answering` while the chat waits for a `y` or an `n` |
| `chat <n>: a command is running` | a `PtyPane.run` slot of that chat (src/app/folder.rs:58-62) |
| `chat <n>: the model is answering` | phase not idle, or a compaction or a digest running. It covers a tool call in flight, a `git_push` after its `y` included: the phase returns to `Idle` only where a turn ends (src/core/ai/chat/mod.rs:2714, summary.rs:376, :402). A task with a slow fake tool pins it |
| `chat <n>: writes are staged or proposed` | batch badge or orphan batch; and, in the runtime, a batch with entries that has no badge yet (staged since the last poll, the case `quit_effects` names, src/app/notes.rs:488-491) |
| `chat <n>: a note is still being saved` | pending save ids |
| `chat <n>: a note or summary is open` | note editor or summary draft |
| `chat <n>: a message is waiting to be sent` | a parked send |
| `chat <n>: not saved yet` | the store's create is in flight (`Link::Creating`, src/core/ai/chat/store.rs:413-422) |
| `chat <n>: its messages are not in the history; close it to reload` | messages shown and no store to find them in (history unavailable, or the conversation was deleted: `Link::Detached`). It does not clear by itself, so the reason says what to do. With the history turned off in the config this is every chat with messages (Q3) |
| `chat <n>: its folder is still being chosen` | `opening`, `task_opening`, `cd_requests`, `resume_folders` or an open folder picker (src/app.rs:1250, :1274, :1372) |
| `chat <n>: an orchestrator run is live` | `orch_run()` is `Some` for the chat (the run lasts from its first event until its `Ended`: coordinator turn, worker turns, and the time between turns), or the runtime's `RunManager` still has a live run for the pane (`is_live`, src/runtime/orchestra.rs:955) |
| `chat <n>: an orchestrator run is still saving its handoffs to engram` | `run_store_waiting()` (src/app/handoff.rs:185): a run store still waits for the project of its pane or for a save's answer (`MEMORY_WAIT`, 5 s, src/core/ai/chat/memory.rs:32) |
| `chat <n>: the run store is still being read` | the `RunsRead::Recovering { pending }` state of the interrupted-runs read (src/app/run_store.rs:48-51): the store was asked and a key pressed meanwhile waits for its answer (`pending`) |
| `chat <n>: a run is about to start or resume` | pending `RunKeep` work (src/app/run_store.rs:74-112): `goals`, `resuming`, `awaiting`, `resume_of` or `resume_goal` held for a pane (a goal before its first worker, a resume not yet closed, a run the user's next reply will close) |
| `pane <n>: a command is waiting for its shell` | `App.typing` (src/app.rs:1317): a connector line waiting for its login or install shell to speak (`FALLBACK` 2 s, src/app/connector.rs:20) |
| `save or discard the menu changes first` | the open menu has an unsaved draft (below) |
| `an update is running` | an update pane still `Running` (`update_running`, src/app.rs:2267-2274); decision 2 of 2026-11-10 names it. Enter asks for a reload only once an update was installed, so no key reaches this today: it is a guard |
| `the chat history is still being written` | the history barrier had no answer in 2 s (D1, step 5) |
| `a download is running` / `llama-server is being installed` / `a model is being deleted` / `feedback is being sent` | the hub (`App.download`, Hugging Face and Ollama), install, delete and issue slots |
| `a connector is being linked or checked` | the menu's link session (`link_running`, src/core/menu.rs:1565) or a connector probe |
| `a task's git work is still running` | a count of the commands `TaskGit` has not answered (new, in the runtime). The app cannot tell by itself: a worktree goes on being created after its board is closed (src/app/tasks.rs:659-662). `exec` would end the thread that waits for that `git` and close its pipes |
| `project notes or tasks are still being saved` | a count of the commands `LocalMemory` has not answered (new, in the runtime): its thread would be cut in the middle of a write |
| `llama-server is answering another lazarobox` | scope 2 only: the quit's shared check (modal-input spec :845). Scope 1 names it in its prompt, as quit does |
| `pane <n> is not reading its input` | D6 step 3 (scope 2 only) |

**Orchestrator runs (V).** A run lives only in this process: `RunManager.runs` holds a `Live` per orchestrating pane with its worker turns as tokio tasks (`tasks: HashMap<WorkerId, JoinHandle<()>>`, src/runtime/orchestra.rs:577) that abort when the `Live` drops (:606-614); a worker turn is an engine turn through the chat `Runner`, so its process group is armed with `GroupKill` and listed on the watcher (§1.3; src/runtime/chat/cli.rs). A run can outlive its orchestrator turn (`turn_over`, `waiting`, :585-590). `exec` ends the tokio runtime and, through D8, would have the watcher kill the workers' groups: the run would be lost, with no state to adopt (its rows are in the store but `Live` is not, and a restart only marks it interrupted, src/app/run_resume.rs). Quitting does the same on purpose (`RunManager::shutdown`, src/runtime/orchestra.rs:1225-1240). So a live run is not restartable like an MCP server or a probe, and the reload takes the simplest safe rule: **any live run refuses it**, with the reason above and the chat's number; the user finishes or cancels the run first. No adoption of runs is attempted. The orchestrator's engram saves are an app-side queue (`run_stores: HashMap<RunId, handoff::RunStore>`, src/app.rs:1198) with answers that would arrive at a process that no longer holds the token: a store with an answer outstanding (or waiting for its project) also refuses, and clears by itself within `MEMORY_WAIT`. Before `exec` the runtime also asks the `RunManager` for a live run (a small accessor next to `is_live`), as a second check for a run that started between the app's check and the teardown, and refuses with the same reason.

**The runtime's own checks (V).** Four facts are not in the app: a live run in the `RunManager`, a staged batch with no badge yet, git work of the task board and writes of the project memory. The runtime checks them when it receives `Effect::Reload`, before it stops anything, and answers a refusal as an event that the app shows like its own. The last two need a counter on each handle (one up per command sent, one down per answer).

**Awaited engram replies are not all busy.** `memory_waiting()` (src/core/ai/chat/memory.rs:828-832) is also true while a chat waits for its project or its context. Both are read again when the conversation is reopened, so only the pending saves refuse.

**Run bookkeeping and connector lines are not carried (V).** `RunKeep` and `Typing` live only in the app's memory and hold pane ids, goals and a pending key that the new process cannot recreate faithfully (a connector line typed into a shell that is about to be replaced would run in the wrong place, or twice). The reload therefore refuses while any of them is held and **carries none of them in the state**: the `Recovering` read and a typed line clear on their own within seconds, `goals`, `resuming`, `awaiting` and `resume_of` clear when the run starts, ends or is discarded. A stored interrupted run (`RunKeep.interrupted`) is not busy: it is a stored row, offered again after the reload.

**An unsaved menu draft.** Starting an update closes the menu as Esc does and discards its draft by design (`close_menu(Outcome::Reverted)`, src/app.rs:2340-2343). A reload must not do that silently: when the menu has anything to save, which is `!menu.edits(app.config()).is_empty()` (`edits`, src/core/menu.rs:3231-3303: settings, build jobs, task models, AI drafts, the managed server and the project entries; comparing only `original()`, :3332, would miss all but the first two), the reload is refused with `save or discard the menu changes first` and the menu stays open. A menu with no changes needs no closing: it goes with the old process (D1).

Not busy: an ended pane (Q11), an ended run whose saves are all answered or given up, an interrupted run offered for resume (it is a stored row; the choice is made after the reload), an idle chat with history (it is reopened from the store, Open question 3), a shell running anything (scope 2 keeps it; scope 1 warns like quit), an open menu with no unsaved changes (it ends with the old process, D1), AI detection in flight (the new process detects again at start, `startup_effects`, src/runtime.rs:206), the links from tasks to panes (they are carried, Q6), a turn of the OpenCode adapter beyond the phase check (it starts one process per turn and keeps nothing between turns).

### D8. The watcher during the reload

1. After the busy check, the runtime stops every listed group with the quit's polite stop (`watch::stop_listed(QUIT_GRACE)`, src/runtime/watch.rs:82-86): MCP servers, the managed llama-server (restarted by the next llamacpp turn), detection probes. After D7 nothing listed is user work: the worker groups of an orchestrator run are listed too, which is why D7 refuses a live run before this step.
2. It closes the MCP hubs, which removes their sockets (src/runtime/mcp/session.rs:276-293). This matters: the sockets are named after the PID (:226-230) and the sweep judges liveness by `comm` (:185-191, :340-356), which `exec` into the same program keeps, so stale sockets would survive the new process's sweep (I).
3. It checks the watcher's list is empty; if a group was armed meanwhile, it stops again once, then gives the reload up with `something lazarobox started is still running`. The loop has ended by then, so this is a failure like that of `exec` (D10), not a refusal.
4. `exec` closes the watcher's stdin (P, probe 4); the old watcher finds an empty list and exits without signalling anyone (src/runtime/watch.rs:159-176). Pane shells were never on it (§1.3).
5. The new process starts a new watcher as any start does (src/runtime.rs:257).

Before step 4 the store thread is drained and the memory flushed, with the quit's bounds (src/runtime.rs:931-941): the messages are already stored (the barrier of D1), and what the last effects added (usage rows, the end of a conversation's notes) leaves here. **A drain that passes its bound never goes on to `exec`**: `StoreHandle::shutdown` returns nothing today (src/runtime/chat_store/worker.rs:1330-1337) and leaves a busy thread behind because the process is about to end. For a reload it says whether it drained; if not, the reload fails as a failed `exec` does (D10): the process stays, so that thread goes on and writes its rows. The project memory and the task git have nothing in flight, by D7.

Rejected: keeping the old watcher by clearing `FD_CLOEXEC` on its pipe. It would let the managed llama-server live across the reload, but the new process would have to rebuild the `Listed` set and the ownership of every armed group; the cost is one llama-server restart.

### D9. Probing the new binary before `exec`

Before anything is stopped:

1. `InstallEnv.exe` is `Some` (else `reload refused: the path of the running lazarobox is not known`), is canonicalized again and must be the path recorded at start-up and pass the same trust rule as the `cargo` the update ran (`trusted_cargo_path`, src/runtime/chat/cli.rs:788-790: not under `/tmp`, not writable by others; README.md:502).
2. `<exe> __adopt --formats` runs as a child (bounded 5 s, through `GroupKill` like other short probes). Its first line is `lazarobox-shell X.Y.Z`, as `--version` prints it; then come the reload state format versions it can **rebuild from**, one per line, and it exits 0 (no format is printed until the slice that rebuilds every kind of pane, S2d). The version must be the one the update installed (`App.installed`, src/app.rs:2371): a build put there by hand meanwhile, or an old file, is refused with `reload refused: <path> is X.Y.Z, not the installed X.Y.Z`. The state also carries its `scope`, and a reader refuses a scope it does not implement. The writer's format must be listed.
3. A binary from before this change answers `unknown command '__adopt'` with exit 2 (src/core/cli.rs:39-52, src/main.rs:47-50): the reload is refused with `X.Y.Z cannot reload in place: quit and start it again`. Nothing changed.
4. **The file that was probed is the file that runs.** The probe notes the file's device, inode, size and modification time, and the runtime compares them right before `exec`; a difference is a refusal when the loop still runs, else a failure (D10). What is left is the time between that `stat` and `execve`, in a folder only the user can write.

Considered and not taken: opening the binary once, then probing and running it through that descriptor. It closes the gap fully, but `execveat` is Linux-only (macOS would keep the path), and on kernels that name a process run that way after its descriptor number (I; this one, 6.19, uses the file's name, P) the new process would lose its `comm`, by which other lazaroboxes judge whether its sockets are alive (src/runtime/mcp/session.rs:185-191).

### D10. Failure handling

| When | What happens | Panes |
|---|---|---|
| Busy, the probe fails, the history barrier has no answer | refused with the reason; the loop never ended | untouched |
| Scope 2: a listed group does not end, the store drain passes its bound, the reload state or `FD_CLOEXEC` fails, or `execve` returns an error | flags restored; the old process calls `run_adopted` itself and adopts its own panes from its own state (from memory when the state could not be written). Its `PtyHandle`s are released first **without** their `Drop`, which kills the child (src/core/pty/portable.rs:187-191). The store, the memory and the MCP servers start again; notice `reload failed: <error>; still running X.Y.Z` | kept: same children, same screens, what a snapshot loses is lost (D5) |
| New process: reload state unreadable (magic, version, pid, age, size, owner, parse) | Linux: `execveat(<old exe fd>, "", AT_EMPTY_PATH)` with `--fallback` and the same reload state; the old binary reads its own format (P, probe 3: a deleted binary still runs through its descriptor). Elsewhere: start fresh, close the inherited masters, notice `reload failed: the panes could not be kept (<reason>)` and print the same to stderr after the next quit | Linux: kept; elsewhere: lost, never silently |
| New process: adoption fails after it took ownership of a master | see "Adoption is all-or-nothing" below | all treated alike |
| New process: one pane's entry cannot be adopted (descriptor not a PTY master, pid gone, start differs) | pass 1 only records it; after the point of no return that pane becomes `ended` with its snapshot and a last line `[the program in this pane ended during the reload]`; if its descriptor is open and the child lives, it is killed like a closed pane. State-level failures (below) are not this case | the others kept |
| Linux fallback: the `execveat` of the old binary itself fails (provisional) | the new process does not exit: it keeps every master open (no child gets a hangup), starts no reader or writer, and shows on its first screen `reload failed and the previous lazarobox could not be restarted: <cause>; your shells are still running but not shown; quit to end them`; after quit it prints the same to stderr, and quit ends the children as a normal quit does | shells alive, not shown; ended by quit |
| New process: a panic while adopting | caught (`catch_unwind`); handled as "reload state unreadable", with the state descriptor rewound (below) | as above |
| Scope 1, new process: the state is unreadable, names another process, is too old or holds a scope it does not know; an argument is bad; or a panic before the first frame | the host terminal's mode is put back from the argument (D11) and lazarobox starts as if from the command line: one new shell in the start folder, notice `reload failed: the panes could not be kept (<reason>)`, printed again on stderr after the next quit. If that start fails too, the terminal is left as it was before lazarobox, the reason goes to stderr and the exit code is 1 | the shells had ended by design; the layout is lost, never silently |
| Scope 1: the store drain passes its bound, the state cannot be written, or `execve` fails after the teardown | the old process calls `run_adopted` itself with the state it wrote: the same code the new process runs, with new shells. The store, the memory and the chats start again with it; `watch::start` returns at once the second time (src/runtime/watch.rs:69-72), so the watcher that still runs goes on serving. It must not touch the termios: crossterm still holds the original mode of this process and its `enable_raw_mode` returns at once when it has one (crossterm 0.29.0 `src/terminal/sys/unix.rs:108-112`), so a termios set back here would leave the terminal cooked under the app; notice says so | restarted, never vanished |

**Adoption is all-or-nothing, in two passes, with one point of no return.** Pass 1 validates the whole reload state without touching a master. State-level checks (magic, version, pid, age, size, owner, parse, and every snapshot decoding) fail the whole adoption: fallback. Entry-level checks (the descriptor is open and is a PTY master by `isatty`/`ptsname`, the pid has the recorded start time) never fail the adoption: they only mark that entry `ended` in memory. Pass 1 closes nothing and signals nothing, not even for a marked entry. Pass 2 builds the `AdoptedHandle`s (owning their descriptors, no thread) and restores every screen into memory, starting no thread. It does not read from, write to or resize any master. It ends at the **point of no return**: every handle built, every screen restored, the state descriptor closed (last). If anything in pass 2 fails or panics before that point, the new process has done nothing visible to a child or the old binary: it leaks the handles on purpose (never dropped, so no master closes and no child is signalled), rewinds the state descriptor with `lseek(fd, 0, SEEK_SET)` and runs the fallback below. Only after the point of no return does the new process, in this order: set `FD_CLOEXEC` on the adopted masters (D4), close and kill the entries marked `ended` as a closed pane is, start every reader and writer thread, and send the nudge and the redraw. Bytes a child wrote during the attempt therefore stay in the kernel's PTY buffer for whoever adopts next. On macOS, where there is no fallback, the masters are closed as the table says; the panes are lost and the user sees the notice `reload failed: the panes could not be kept (<reason>)` on the new process's first screen and on stderr after the next quit, never silence.

**Nothing the old binary reads is touched before that point either (Q9).** Opening the chat store migrates it, and a build refuses a store newer than itself (`SCHEMA_VERSION`, `refuse_newer`, src/runtime/chat_store.rs:22, :262-263, :402-420). Today `run` opens it before the first pane exists (src/runtime.rs:769, :894). In scope 2 `run_adopted` reaches the point of no return first and opens the chat store, the project memory and the caches after it.

The state descriptor stays open in the new process until adoption has fully succeeded; only then is it closed. The fallback (`execveat` of the old binary with `--fallback`) therefore reads the same bytes again from offset 0. Because no thread, read, write, resize, nudge or redraw happens before the point of no return, nothing a failed attempt did is visible to the old binary's second adoption.

The old-binary descriptor (Linux only) is `open("/proc/self/exe", O_RDONLY)` without `O_CLOEXEC`, taken just before `exec`; the new process closes it once adoption succeeded. Using it after a successful adoption is never needed.

### D11. The host terminal across `exec`

- Raw mode, the alternate screen, mouse capture, bracketed paste and focus reports are state of the host terminal and its line discipline; `exec` does not touch them (I). The old process does **not** call `restore()` (src/runtime.rs:2999-3007): no flash of the main screen, and with raw mode still on, a Ctrl+C typed in the gap cannot raise SIGINT (I: `ISIG` is off in raw mode).
- crossterm's saved "original" mode lives in the old process's memory (§1.4). The old process reads the host termios with `tcgetattr(0)` once before `ratatui::init()` and passes it as `--termios <hex>` on the command line, **not in the reload state**: a state that cannot be read must not cost the user the terminal. The new process sets that mode back with `tcsetattr` and immediately calls `ratatui::init()`, so crossterm captures the user's real mode and the final quit restores it. An argument that is missing, has the wrong length or is not hex is not trusted: the new process turns the usual cooked flags on over the current mode instead (`ICANON`, `ECHO`, `ISIG`, `IEXTEN`, `ICRNL`, `OPOST`). The old-binary fallback (D10) passes the same argument on. `--fallback-exe-fd` is only given in scope 2, so a new process that cannot read the state still knows which of the two ways out of D10 is its own. The window with `ISIG` on is the few microseconds between the two calls (I).
- **Every way out before that `init` leaves a usable terminal.** The first thing `__adopt` does, before it looks at the state, is to parse that argument and install a panic hook and a guard that put the mode back, undo the modes of `enter_modes` (`restore_to`, src/runtime.rs:2978-2989) and leave the alternate screen. `ratatui::init` takes over from the guard. It is there from the first slice that has `__adopt` (S2b), not from S6. Not covered: a new binary that dies before its `main` (a missing library, the OOM killer) or by a signal leaves the terminal raw, and the user needs `reset` (section 4, risk 2).
- The new process re-enters the modes (`enter_modes`, mouse sync) and clears and redraws the whole screen. A second `CSI ? 1049 h` while already on the alternate screen: U per terminal (xterm saves the cursor and clears; others may ignore it); the full redraw makes either harmless.
- Keys typed in the gap stay in the tty buffer and reach the new process, except what crossterm had already read (I, small window).
- Signal dispositions reset at `exec` to the default except ignored ones (I, POSIX); the new process installs its handlers at start as today. The signal mask is inherited too; whether tokio or a child spawn leaves anything blocked or ignored on the main thread was not checked, so the integration test reads `SigBlk` and `SigIgn` of `/proc/self/status` after a real `exec` (task 2.13). A SIGHUP in the gap (the terminal closing) ends the process, as it would end lazarobox anyway.

### D12. Security

- The reload state holds screen text (scope 2: every PTY pane, with its scrollback; scope 1: only the text of ended panes), which may show tokens or passwords echoed by a program, and chat drafts. It is protected by: no name on Linux; elsewhere a name inside a 0700 folder for microseconds, `O_EXCL|O_NOFOLLOW`, 0600; the descriptor reaches only the new image of the same process; it is closed as soon as it is read; it is never written to the data folder, the store or logs.
- The fallback descriptor of the old binary is read-only.
- No descriptor reaches a pane child: portable-pty still closes everything above 2 in the child (§1.2); `AdoptedHandle` is never used to spawn.
- The new binary must pass D9's trust rule before it is run with the panes' descriptors.
- The host terminal's mode on the command line shows in `ps`; it holds terminal flags and nothing else.
- The chat tools refuse `/proc/<pid>/fd` like any path outside the read roots (I: the read policy is root-based, src/core/ai/tools/paths.rs).
- **What the user granted to a chat is not carried** (§1.5): the `/write`, `/exec` and `/github` grants, auto-apply, the WSL drive write grant (README.md:742) and a `run` approval mode chosen over a configured `ask`. The chat asks again, as after any resume; the binary that would hold the grant changed.
- **What restricts a chat is carried (Q10).** A chat launched for a task has a `loadout` that caps its tools, and the user may have chosen `ask` over a configured `run`. Both live only in memory, and a resume puts the configured mode back (src/app/history.rs:577-582). Dropping them would reopen the chat with **more** than the user allowed, so the state holds the loadout (its name, or its caps when inline) and the mode, and the new process applies the mode only when it is the stricter one. A loadout that cannot be read refuses the state in pass 1.

### D13. Testing

Unit tests (pure, RED first):

- reload state encode/decode round trip for every pane kind; refused: wrong magic, unknown format version, other pid, older than 30 s, over the cap, truncated blob, header that is not JSON, non-UTF-8 path round trip;
- layout export/import: split trees, weights, focus, zoom, `last_shell`, `next_pane_id`; refused: an id twice, an id at or above `next_pane_id`, a leaf with no pane, a pane with no leaf, an agent program that is not in the list;
- screen snapshot round trip on a `Pane` fed known output: colours (indexed and RGB), bold/italic/underline/inverse, wide and combining characters, wrapped rows, cursor position and visibility, history length and content, a 10 000-row history trimmed to the bound with the marker line, application keypad and cursor, bracketed paste, mouse modes, focus reports, cursor shape, OSC 7 folder; the alternate screen with the primary underneath (nvim-like: prompt, `CSI ? 1049 h`, full-screen draw), with the switch in the middle of a chunk; replies from the restore are discarded;
- ended panes (Q11): each `ran` (an agent with a status, with none, killed by a signal, stopped from the board; an update) comes back with its record, its text and one mark, also after a second reload; nothing is spawned; the text is clean and within its bound;
- busy check: one test per reason in D7, and neither an idle chat with history nor an ended pane is busy;
- a reopened chat keeps its loadout and the stricter approval mode, and holds no grant;
- `__adopt --formats` output; the cli `KNOWN` list;
- the order of a reload (D1): a turn that starts while the prompt is open refuses the `y`; `n` finds the menu as it was; a store that does not answer refuses; no `End` and no batch discard before the runtime accepts.

Integration (`tests/reload_exec.rs`, unix): the test spawns its own test binary (`std::env::current_exe()`, `--exact <stage test> --test-threads=1 --nocapture`) as a child with `LAZAROBOX_RELOAD_STAGE=1`, so the `exec` never replaces the harness running the other tests. Stage 1 starts `/bin/sh` through `spawn_portable`, prints a marker, freezes, writes a reload state, clears `FD_CLOEXEC` and execs the same test binary with `LAZAROBOX_RELOAD_STAGE=2`. Stage 2 adopts through the library (no TUI), asserts: same PID, the shell answers through the adopted master, the restored screen equals the snapshot, `waitpid` reports the shell's `exit 7`, and on Linux `/proc/self/fd` holds only 0, 1, 2 and the kept descriptors. The parent asserts stage 2's exit code and output. A second case: a close-on-exec master is not inherited and its shell ends with SIGHUP.

Terminal (unix, in `tests/reload_exec.rs`, S2b): the **real** binary is started on a PTY as `__adopt` with the PTY already raw and, in turn, a closed state descriptor, a state of another pid and one 31 seconds old. Each shows the notice and, after a quit, the PTY's termios equals the one passed. A broken `--termios` ends with the cooked flags on. A panic cannot be injected in the real binary, so those cases run in a stage of the test binary. The real binary's descriptors are all close-on-exec but 0, 1 and 2 (D4).

Watcher: with an empty list, the old watcher exits on EOF without signalling; a listed group is stopped before `exec`.

Manual (Linux, Kitty and WSL Windows Terminal): nvim in a pane, htop, `sleep 300 &`, an ssh session, a chat with history, a failed update tab; reload; screens and scrollback match, nvim redraws, `jobs` still lists `sleep`, `echo $LAZAROBOX` is unchanged, quitting afterwards restores cooked mode (`stty -a` matches the value before lazarobox started).

## 3. Open questions

The owner's answers are the comments of issue #598: 2026-11-10 13:39 (the direction and the goal), 2026-11-10 18:47 (four decisions) and the decision of 2026-12-16 on macOS. Each question says what they settle. On 2026-12-16 the owner also approved the recommendations of Q1, Q3 and Q5 to Q10 as they are written here: each "Recommended" below is a decision. Q11 was answered the same day, against the recommendation.

### Q1. The key, and where it appears

- **A. Enter on the Updates row once an update was installed in this run** (the row reads `X.Y.Z installed: Enter reloads`; today Enter does nothing there). Discoverable where the user already is, no new key. Only after an update from the row.
- **B. A also, plus a prefix key always available** (for example `Ctrl+Space R`). Also reloads after a `cargo install` typed by hand or a local build; needs a free key and the D9 probe tells "same version" from "newer".
- **C. A, plus offering it when the binary on disk reports a different version** (`<exe> --version` read when the menu opens). Covers a manual install without a new global key; one short probe per menu open.

**Settled.** The goal of 2026-11-10 13:39 puts the key "on the Updates row". Which key, and whether the reload is offered at other times, was open until the owner approved the recommendation (2026-12-16). The user sees it.

Approved (owner, 2026-12-16): **A** now; C as a follow-up if manual installs matter. The notice after a successful install says `Updated to X.Y.Z. Enter on Updates reloads it.` (`installed_text`, src/core/update.rs:376-378, which the update pane shows too). The admin policy (openspec/changes/admin-policy-lock) does not lock this row: its spec says that `Updates` is not a setting, and its `[updates] check = false` only stops the checks.

### Q2. Screen state method

- **A. Serialize the `vt100` state at reload** (D5). No cost until a reload; exact for text, attributes, wrap, cursor, input modes and history; loses scroll region, saved cursor and title; needs the primary-screen capture at the alternate-screen switch (one `Screen` clone per switch, memory about the size of the history while an application runs, I).
- **B. Replay a bounded raw output log** (for example the last 2 MiB per pane, fed to a new parser). Simple and keeps every mode the parser knows, but costs memory in every pane all the time, holds secrets in memory all the time, loses history older than the window, and is wrong when the window starts after a mode change (an nvim started before the window comes back on the primary screen).
- **C. A, plus B's log only for panes on the alternate screen.** Better fidelity for full-screen apps, two mechanisms to maintain.

**Settled: A, scrollback included** (2026-11-10 18:47, decision 1: "vt100 serialization, scrollback included. No output replay"). The redraw nudge and the 8 MiB bound are additions of this design, recommended: full-screen programs repaint themselves on SIGWINCH, so the fidelity gap only matters for shells, which rarely set what is lost.

### Q3. What counts as busy, and an idle chat with history

- **A. The D7 list; an idle chat with history reloads without a prompt** (it reopens the same stored conversation, its draft is carried).
- **B. The D7 list, and a `y/n` prompt whenever any chat is open.** Safer-feeling, but asks every time for nothing that is lost.
- **C. Refuse only on in-flight turns and approvals; let staged writes, notes and runs be dropped with a warning.** Fewer refusals, but loses work the user has not seen.

**Settled.** Decision 2 (2026-11-10 18:47) fixes the rule: busy means "work that lives inside the lazarobox process", a long command in a shell does not refuse, and the refusal names what runs. The longer D7 list follows that rule. That an idle chat with history reloads without a prompt follows from it too, and the owner approved it on 2026-12-16. The user sees it.

One case the user will notice: a chat with messages that are in no history (the history is off, or the conversation was deleted) refuses until it is closed, because a reload would lose it. Approved (owner, 2026-12-16); the alternative is a `y/n` that says so.

Approved (owner, 2026-12-16): **A**. Scope 2 asks nothing when nothing is busy; scope 1 asks like quit (`Restart? still running: … (y/n)`), because its pane programs do stop.

### Q4. Platforms for scope 2

- **A. Linux, WSL2 included; macOS and WSL1 get scope 1.** Matches 1.0 (README.md:218) and the probes.
- **B. Linux and macOS.** Same POSIX rules, but unverified on a Mac and without the D10 old-binary fallback there.
- **C. Linux only, WSL excluded until a Windows Terminal check.**

**Settled: A, with macOS at the end** (owner, 2026-12-16). Scope 2 ships for Linux and WSL first; macOS runs scope 1 meanwhile, and its full reload is the last piece of work of this goal, deferred and not dropped. This replaces the part of decision 3 (2026-11-10 18:47) that put macOS in scope 2 from the start: without `/proc/self/exe` and `execveat` a failed adoption there would lose every pane. What macOS needs first is in section 4, risk 1. WSL1 was never probed and is told from WSL2 by its missing `memfd_create` or `execveat` (I): it falls to scope 1.

### Q5. Does scope 1 ship first?

- **A. Yes: S1 to S2e first.** Useful on its own (no more lost layout after an update), builds the `__adopt` start, the probe, the reload state and the terminal handling that scope 2 reuses, and is scope 2's fallback.
- **B. Serialization core first (S3), then scope 2, scope 1 last.** Reaches the goal sooner on paper, but ships nothing usable until the riskiest slice lands and has no fallback meanwhile.

**Settled: A** (owner, 2026-12-16). The comment of 2026-11-10 13:39 calls scope 1 a "stepping stone", "useful on its own", but does not give an order. The user sees it: with A the first release with the key restarts the shells on Linux too.

Approved (owner, 2026-12-16): **A**.

### Q6. Panes of a task's terminal agent

An agent pane (`claude`, `codex`, `gemini`, `opencode`) is new since this change was first designed (§1.2). In scope 1 its program ends like everything in a pane.

Scope 1:

- **A. A shell in the task's worktree**, with a line in the pane: `claude ended with the restart; launch it again from the task board`. Nothing starts that the user did not ask for, and the code is the shell path.
- **B. Start the agent again**, vetted as at its launch. The pane looks the same, but it is a new session of that CLI: its conversation is gone from the screen, and a program lazarobox neither masks nor approves starts without a key press for it.
- **C. Refuse the reload while an agent pane is open.** Loses nothing, and blocks the reload for as long as an agent works, which can be hours.

Approved (owner, 2026-12-16): **A** in scope 1. The `Restart?` prompt must name the agent itself: the running-jobs list leaves out the process a pane was started with (src/runtime/jobs.rs:1-8, :93), and in an agent pane that process **is** the agent. The quit prompt does not name it today either; that is outside this change.

Scope 2: the child is adopted like a `job` pane, since it reports its exit (`report_status`), and the task link is carried, so the board and the agent overview still show it. Approved (owner, 2026-12-16); the alternative (adopt it as a plain shell) loses the link, and then the board no longer knows that an agent works there and would launch a second one without the confirmation it asks for today (I, src/app/tasks/launch.rs:450).

The user sees both. A chat launched for a task keeps its link in both scopes.

### Q7. How a chat is reopened

The only way in today is the conversation list: `on_resumed` ignores an answer for a pane whose list is closed (src/app/history.rs:566-568) and refuses a conversation open in another pane (:569-572). With history on, a new chat opens on its list (src/app/history.rs:45-47), so the path exists; what is missing is that nobody presses Enter and that a key typed meanwhile can close the list.

- **A. The same steps a user would take**: open the chat in its folder, and when its folder is settled (`finish_open`, src/app/picker.rs:427-445) send `StoreCmd::Resume`. The pane is marked as reopening: its list takes no key until the answer, then the draft is put back. Every rule of a resume applies (grants end, the folder is judged again, the session is adopted).
- **B. A separate entry that builds the chat from the state and the store's rows**, without the list. No window for a key, but a second path that must repeat every rule of `on_resumed`, the security ones included.
- **C. Open the list with the conversation selected and let the user press Enter.** Almost no code; not a reload.

Approved (owner, 2026-12-16): **A**. What the user sees with it: a chat whose folder is broad (the home folder) or gone opens the folder picker, as any resume does (src/app/folder.rs:431-484); a conversation that can no longer be read leaves its pane on the list, with the reason and the draft kept.

### Q8. Engram's `End` on a reload

`End` closes the engram session of a chat with a summary. It is only sent when notes were written in this view or the user approved a summary (src/core/ai/chat/memory.rs:974-995). A resume adopts the same session id again (src/app/history.rs:607-609).

- **A. Send it, as quitting does.** Nothing new: a reload looks to engram like a quit and a resume, which already works today. A later note in the same chat reopens the work under an ended session, as it does now.
- **B. Do not send it.** One session for one conversation, which is truer, but the approved summary and the list of notes live only in memory: they would have to be carried, and a reload that fails to reopen a chat would leave its session open for ever.

Approved (owner, 2026-12-16): **A**. The user sees no difference in lazarobox; in engram the session shows an end at the reload.

### Q9. When the new process opens `chat.db` (scope 2)

- **A. After the point of no return** (D10). If the adoption fails, the old binary finds the history as it left it. It costs an order in `run_adopted` that differs from a normal start.
- **B. At the same place as today, first thing.** Simpler, and wrong the day a version raises the schema: the new binary migrates, fails to adopt, and the old one runs again with `history unavailable: store schema N is newer than this build`.

Approved (owner, 2026-12-16): **A**. The user sees nothing unless a reload fails. Scope 1 has no old binary to go back to, so the order does not matter there.

### Q10. What restricts a chat

- **A. Carry the loadout and the stricter approval mode** (D12).
- **B. Refuse the reload while a chat has a loadout.** Safe, but a chat launched from the board blocks every reload until it is closed.
- **C. Lose them, as quitting and resuming by hand does today.** The chat comes back with the tools of the config, which may be more than its task allowed, and nothing tells the user.

Approved (owner, 2026-12-16): **A**. Not a visible change; C would be a silent one.

### Q11. A pane whose program had already ended

- **A. Keep it as an ended pane, marked, until the user closes it** (D3).
- **B. A shell in its folder, with a line.** This was the recommendation; the text of the pane is lost in scope 1.
- **C. Refuse the reload until the user closes such panes.**

Answered by the owner (2026-12-16): **A**, in their words: "si, que cuando acaben se mantenga y lo vayamos cerrando nosotros marcándonos que esos agentes han acabado". The rule holds outside a reload too since #1089, so a reload meets many more of these panes than when the question was asked, and it only has to carry what they already have. Both scopes follow it. In scope 1 the text comes back plain: there is no live program whose modes would have to be restored, so it needs nothing of S3. What is lost is in the table of D3.

**Open for the owner: an agent still running at a scope 1 reload.** Q6 (approved, unchanged here) ends it and leaves a shell in its worktree, without its last screen. The rule of this question would leave its pane open instead, marked as ended by the restart and with its text. It would use the same code, and it would be the same thing the user sees when an agent ends in any other way. Until the owner says otherwise Q6 stands.

## 4. Residual risks

These stay after the design above; none changes a scope decision.

1. **The old-binary fallback is Linux-only (D10).** It needs `/proc/self/exe` and `execveat` on a descriptor. On macOS (no `/proc`; never probed, U) a new process that cannot read the reload state starts with one new shell and closes the inherited masters, so **every pane's program ends** (SIGHUP when the master closes). The loss is shown (a notice, then printed after the next quit) but it is destructive, not recoverable. By the owner's decision of 2026-12-16 (Q4) macOS runs scope 1, where the shells are torn down by design and the prompt says so, so nobody is exposed to this today. Before scope 2 is offered there, three things are needed: a fallback that does not depend on `/proc` (for example a copy of the old binary kept beside the new one, not designed yet), the probes of section 5 run on a real Mac, and a manual check of the terminal.
2. **A probe that passes does not prove the adoption.** `__adopt --formats` (D9) shows that the new binary starts, parses its arguments and lists the writer's format. It does not read a real reload state. A new binary whose probe passes but whose adoption later fails (a bug, a panic outside `catch_unwind`, a descriptor it mishandles) is saved only by the Linux fallback, and only when that new process still gets as far as running it: one that is killed or crashes before it (a missing library, SIGSEGV, the OOM killer) leaves the panes without an owner, and their masters close with it. The same death also leaves the host terminal raw, in either scope (D11). Elsewhere there is no fallback at all (risk 1).
3. **Unprobed (U).** A SIGHUP or a closing terminal in the gap between `exec` and the new process's handlers ends the process (it would end lazarobox anyway, D11), and what happens to the panes then follows from the masters closing; I did not probe that sequence mid-reload. A second `CSI ? 1049 h` while the terminal is already on the alternate screen is handled differently per terminal (xterm clears; others may ignore it), and only the full redraw makes it harmless (D11); it was not probed on Kitty or Windows Terminal.
4. **macOS was never probed.** Every P in this document ran on Linux 6.18 under WSL2. `execve`, `FD_CLOEXEC` and `waitpid` of a child forked before `exec` follow POSIX, but the memfd-less file path (D3), `ps`-based liveness and the terminal behaviour are unverified there; WSL1 is unverified too.
5. **Children with no owner after `exec`.** Any child the reload does not know about stays a child of the same PID, and nobody waits for it in the new process. D7 refuses the known cases (task git, tool calls, runs); what a `git` does when its pipes close in the middle of a `worktree add` was not probed, and by D7 it should not happen.
6. **After the old-binary fallback, the old program runs from a deleted file** (I). Its own path then reads `… (deleted)`, so what starts from that path (the MCP shim, the jail helper, another reload) is off until the user quits and starts lazarobox again; the notice of the fallback says to do so.
7. **Live orchestrator runs are not carried (D7).** The reload is refused while one is live or while its engram saves are outstanding. The cost is a refusal the user must resolve; the benefit is that no run is lost. If a later change adopts runs, D7 and D8 change with it.

## 5. Probes run (P)

Throwaway Python 3 scripts in a fresh `mktemp -d` (`/tmp/tmp.gfy7J2bYeY`), run with `python3 -I`, removed afterwards. No build of this crate.

1. A shell on a PTY (`pty.fork`), three extra threads, `FD_CLOEXEC` cleared on the master, `execv` of Python: same PID after `exec`; the master is valid; the shell answers `ALIVE-42` through it; `waitpid` on the shell returns its `exit 7`.
2. The same with `FD_CLOEXEC` set, for `/bin/sh` (dash) and `/bin/bash`: the master is gone after `exec` and the shell ends by signal 1 (SIGHUP). Without the flag, both shells are alive 3 s later.
3. A copy of `/bin/sleep`, started then deleted: `/proc/<pid>/exe` reads `… (deleted)`, opening it gives the ELF header, and running `/proc/self/fd/<n>` of that descriptor works (`sleep (GNU coreutils) 9.4`).
4. A watcher-like child reading a close-on-exec pipe: it sees EOF about 0.01 s after the writer's `exec`, while the exec'd program still runs.
5. `TIOCSWINSZ` with the size the PTY already has sends no SIGWINCH (one real change counted 1, the repeated same size added none).
