# Tasks: Work with every agent from the board

Strict TDD: each item starts with a failing test (RED), then the smallest code (GREEN). Sizes are estimates of production lines; tests, snapshots and docs are not counted. Limit: about 400 per pull request. `D1` to `D12` are the decisions of design.md.

Every pull request ends with the checks at the bottom of this file.

## PR 1: The agent beside the board — about 330 lines

Starts from `feat/board-chat`, or from `main` once it is merged.

One pane beside (D1)

- [x] 1.1 RED/GREEN: `Board.beside` decides the split. `o` sets it to the board chat and reuses the same pane as today. All tests of `board_chat.rs` stay green, except those this change names.
- [x] 1.2 RED/GREEN: `show_beside` with a chat of another tab: its tab is active, the chat is its focus, the tree is the same, the task is selected, the tiles lose the focus, the keys are in the panel.
- [x] 1.3 RED/GREEN: no `ResizePty` from opening, changing, zooming, leaving and closing, with a shell beside the chat and with another pane of its tab zoomed. `Ctrl+Space w z` changes only `Board.zoom`, and the status line's `Z` reads it.
- [x] 1.4 RED/GREEN: the agent beside keeps its row (with `▸`), its group colour and its place in the counts, and has no tile.
- [x] 1.5 RED/GREEN: `/cd` in the chat beside keeps it beside. If it was the board chat, the next `o` opens another. Replaces the test that expects the board to close.

Keys (D3, D5)

- [x] 1.6 RED/GREEN: `Enter`, one test per row of the D3 table. No row is silent. A task with no agent opens the picker of `a` (owner, after the demo of 2026-12-19), except a `done` one, which shows a notice; the `Enter` that opens it, held or doubled, chooses nothing in it.
- [x] 1.7 RED/GREEN: `g` on the column and on a tile does what `Enter` did: tab active, pane focused, board closed. `Ctrl+Space b N` to the tab of the chat beside closes the board there.
- [x] 1.8 RED/GREEN: `y` and `i` in the column answer and type nothing and name `Enter`. The notices that said "Enter jumps" name the right key.
- [x] 1.9 RED/GREEN: the board opens on the column with the last task selected, also when it was closed from the tiles.

Panel (D4)

- [x] 1.10 RED/GREEN: the header, as a pure function: task, board chat, chat with no task, long title; at 49, 66 and 80 columns. `prompt_fits` counts one row less.
- [x] 1.11 RED/GREEN: `first_user_title` takes the `title:` line of a task block, and nothing else of the block.
- [x] 1.12 Snapshots: wide at 165x25 and 102x24, narrow at 80x24, with the keys on each side.

Safety (D11)

- [x] 1.13 RED/GREEN: settle restores `beside`: the three branches of the diagram, one test each. The pane beside gone: the board has the keys before the next key, with a notice.
- [x] 1.14 RED/GREEN: with #1 beside and the keys in it, send each async event (worktree, read, save, folder accepted, folder refused, end of a turn, process exit, probe) and type `x` after each: only the composer of #1 changes and no `WritePty` is sent.
- [x] 1.15 RED/GREEN: a held `Enter` types nothing in the chat that opens. Its question restarts the delay, also when that chat was already the focus of its tab, for a command, a write and a tool question.
- [x] 1.16 RED/GREEN: `y` in the panel runs a command in the hidden shell of that chat and in no other. A command typed but not run, and a program that waits there, show the notice with `g` (D2).

Landing (D8)

- [x] 1.17 RED/GREEN: a launched chat lands beside with the keys on the board. With a chat that has the keys, with a field open, and narrow: only the notice. A terminal agent goes to its tab.
- [x] 1.18 RED/GREEN: a launched chat with a task text does not stay on its conversation list, so the next `Enter`, `Enter` sends it.
- [x] 1.19 RED/GREEN: the save that marks a launch keeps the selected task. `Enter` on another task works while a launch runs.
- [x] 1.20 README.md and README.es.md (the paragraphs on the board, its keys, the chat beside and the shell of a task) and CHANGELOG.
- [x] 1.21 Live check, stub engine, 165x25 and 80x24: launch #1 and #4, open each with `Enter`, approve a command of #1, deny one of #4, type to #1. Nothing leaves the board and `Tab` is not used.

## PR 2: Who waits and who has finished — about 350 lines, with the blinking

Depends on PR 1.

- [x] 2.1 RED/GREEN: the next waiting chat, as a pure function over the agent rows: longest wait first, then pane; one looked at and left goes after the rest; a worker counts for its chat, once; other repositories and chats with no task are in (D9).
- [x] 2.2 RED/GREEN: `p` on the column and on the tiles opens it beside with the keys. Nobody waits: notice, nothing moves.
- [x] 2.3 RED/GREEN: `Ctrl+Space p` in the panel. Only the one beside waits: `no other agent waits or has finished`. With no board: notice, no `WritePty`. A plain `p` in the chat is text, or the target of its question.
- [x] 2.4 RED/GREEN: a held `p` after the prefix types nothing in the chat that arrives, and an early `y` does not answer its question.
- [x] 2.5 RED/GREEN: `!` on the task row at 24, 52 and 98 columns. The order of the column is the same with and without a waiting agent.
- [x] 2.6 RED/GREEN: the footers of D5, as pure functions, at every width, with and without waiting. The lead of PR 1 (`#1 asks: open it`) stays.

Who has finished (owner, 2026-12-19; D12)

- [x] 2.7 Write the requirement and its scenarios in `specs/task-board/spec.md` of this change, from D12, before the code.
- [x] 2.8 RED/GREEN: the state, as a pure function: not started (its text not sent), finished its turn and not seen, idle and seen. A turn that ends while its chat is beside with the keys is seen at once. An answer that ends in a question is finished like any other.
- [x] 2.9 RED/GREEN: opening the agent, beside or in its tab, marks it seen; the next turn that ends marks it finished again. A launch that lands, a resize and a board opened again do not mark it seen.
- [x] 2.10 RED/GREEN: the mark of a finished agent not seen on its tile and its row, and its count in the header, at 24, 52, 98 and 165 columns; `waiting` is never cut for it.
- [x] 2.11 RED/GREEN: the notice on the board when a turn ends, with the number of the task (`tasks: #1's agent finished; your turn`), beside the desktop alert and with no second one. It moves neither the keys nor the chat beside, and does not cover the notice of an agent that waits.
- [x] 2.12 RED/GREEN: `p` and `Ctrl+Space p` go to the agents that wait first, then to the finished ones not seen, longest first. Notice only when there is neither.
- [x] 2.15 RED/GREEN: the states in the rows that count who is out of view and in the row of who needs attention (board-stacked-layout).
- [x] 2.16 RED/GREEN: the blinking (D13): only the border and the marks, two draws a second, three seconds for one that finished or failed, still with nobody to blink for, hidden or turned off.
- [x] 2.17 RED/GREEN: after the owner tried it: the header of the panel as a heavy line from edge to edge (D4).
- [x] 2.18 RED/GREEN: after the review: a second `p` acts on nothing in the chat that just opened; failed agents not seen are counted; a cycle starts lit.
- [x] 2.13 READMEs (keys of the board, prefix table, the states) and CHANGELOG.
- [x] 2.14 Live check, wide and narrow: two agents that wait, one that finished and one not started; one key from one to the next.

## PR 3: One launch question — about 320 lines

Depends on PR 1. The text is shown and still waits in the input line.

- [ ] 3.1 RED/GREEN: `core/tasks/sheet.rs`, rows from facts: agent, warnings (blocked, then shared folder), loadout, folder, engine, text. One test per variant, texts included (D6).
- [ ] 3.2 RED/GREEN: `a` opens the sheet in the place of the picker, and so does `Enter` on a task with no agent, which opens that picker since PR 1. It asks for the sizes and for the text under its own number. A late answer of another sheet is dropped.
- [ ] 3.3 RED/GREEN: `y` goes to the worktree or to the launch with nothing asked in between: free, blocked, shared folder, existing worktree, worktree on the blocker's branch with `f`.
- [ ] 3.4 RED/GREEN: `y` is refused with a notice while the text is prepared, and when the last frame did not draw the rows above the text whole. `Enter`, `Y`, `n`, a held `y` and a paste launch nothing.
- [ ] 3.5 RED/GREEN: `Up`/`Down`, `p` and `s` change the rows as the picker does today. A terminal agent shows its whole not-masked notice and no text.
- [ ] 3.6 RED/GREEN: the sheet takes the place of the chat beside and gives it back on `Esc`. Wide, narrow and 40x12 snapshots.
- [ ] 3.7 RED/GREEN: failures after `y` (no commit yet, worktree refused, task changed or gone, tab limit) are notices; nothing opens, and the next key is an ordinary board key.
- [ ] 3.8 Remove `Mode::Early`, `Mode::Shared` and the launch half of `Mode::Start`. `s` keeps its question, with its early check for a first commit.
- [ ] 3.9 READMEs (launching, blocked tasks, stacked worktrees, loadouts) and CHANGELOG.
- [ ] 3.10 Live check: free, blocked, stacked with `f`, second agent, each with `a` and `y`.

## PR 4: The `y` sends it — about 150 lines

Depends on PR 3.

- [ ] 4.1 RED/GREEN: `y`, then the folder accepted: one `ChatSend` with exactly the drawn text, an empty composer and the conversation on screen. A masked token is sent masked.
- [ ] 4.2 RED/GREEN: shown whole: a text that fits; one scrolled to its end; one jumped over; one whose width changed half way. Only the first two are sent.
- [ ] 4.3 RED/GREEN: every row of the D7 table that ends unsent: the agent opens, the text is in the composer, no `ChatSend`, and the notice says why.
- [ ] 4.4 RED/GREEN: the engine or model of the chat is not the one on the sheet (a local-only rule on its folder, the menu changed): unsent.
- [ ] 4.5 RED/GREEN: the fingerprint covers title, note and loadout for every choice. A change on disk before the second read opens nothing.
- [ ] 4.6 RED/GREEN: a refused folder, a failed worktree and a board closed before the second read send nothing, then or later. A board closed after the agent opened still sends.
- [ ] 4.7 RED/GREEN: no task text in the arguments, the environment or a `WritePty` of a terminal agent, nor in the launch record.
- [ ] 4.8 RED/GREEN: `text not sent` on the row of a launched chat, and gone after its first message.
- [ ] 4.9 READMEs ("The text of a task in its chat", which says it is never sent) and CHANGELOG. Note in `chat-board-tools` that its slice 4 is done here.
- [ ] 4.10 Live check, stub engine: `a` `y` and the agent works; what the stub received is what the sheet showed. A note longer than the panel, with and without `PgDn`.

## PR 5: Other projects — about 150 lines

Depends on PR 1.

- [ ] 5.1 RED/GREEN: the project of an agent: the repository of its link, or its folder; shown only when it is not the board's; on tiles, header and notices (D10).
- [ ] 5.2 RED/GREEN: the rows of `other agents` after the tasks: order, cut at 24 columns, none when there are none.
- [ ] 5.3 RED/GREEN: `Up`/`Down` reach them and come back; the selection stays on the same agent when another one closes.
- [ ] 5.4 RED/GREEN: `Enter`, `g`, `l` and `p` on them; every task key shows a notice and changes no file.
- [ ] 5.5 READMEs and CHANGELOG.
- [ ] 5.6 Live check: two repositories in two tabs; open and answer the agent of the second from the board of the first.

## Checks of every pull request

- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and the full `cargo test`, with `CARGO_INCREMENTAL=0`, from a worktree that is not under `/tmp`.
- [ ] README.md and README.es.md have the same sections in the same order; key names and printed texts match the code.
- [ ] The live check follows `skills/run-lazarobox/SKILL.md`: the binary of this worktree; an isolated `HOME` under `.claude/manual-<name>/home`, never under `/tmp` and never the user's; its own tmux session, with `env -u LAZAROBOX -u TMUX` and no `--force`; no real accounts, keys, cloud engines or model downloads; at the end only that session is killed and the isolated folder is deleted. The report has the screen text.
- [ ] A fresh review of the diff. For PR 1 and PR 4 it starts from D11 and D7.
- [ ] Production lines counted; over 400, split before opening it.
