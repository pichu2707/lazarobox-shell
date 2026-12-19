# Tasks: The chat beside the task board (slice 0)

Slice 0 only; the other slices get their tasks when they are designed. Strict TDD: each item starts with a failing test (RED), then the smallest code (GREEN). The sizes are estimates of production lines; tests, snapshots and docs are not counted. Limit: about 400 per pull request.

## PR 1: Picker names — about 45 lines

Depends on nothing; can land before the close fix.

- [x] 1.1 RED/GREEN: row 0 reads `lazarobox chat`, and `external: ` comes once, before the first external program shown, also when the window starts at a later one (design D12; agent-launch, The picker appears on every launch).
- [x] 1.2 RED/GREEN: at every width from 34 to 120, for tasks #1 and #123, each row, and with and without a loadout: the line fits, and the picked row is whole. The chat row keeps its loadout marker, an external row keeps `external:`, and from 40 columns the start of the not-masked notice, cut with `…`. Below 34 nothing panics.
- [x] 1.3 RED/GREEN: the head becomes `#1: ` only when the long one does not fit. Update the existing tests that expect `[chat]` or the long head at 40 columns (src/core/tasks/launch.rs, src/app/app_tests/tasks.rs) and review the `picker_80`, `picker_40` and `picker_24` snapshots.
- [x] 1.4 Check: the launch record still says `chat`, and no key or order of the picker changed.
- [x] 1.5 README.md and README.es.md (same place in both) and CHANGELOG.

## PR 2: The chat beside the board — about 305 lines

Starts from `main` with `fix/board-accidental-close` merged.

- [ ] 2.0 Read the merged close fix and correct the design where its names or texts differ.

Geometry

- [ ] 2.1 RED/GREEN: `tiles::beside`: 101 is narrow and 102 is wide with 52, 1 and 49; 140 and 200 columns; zoom; the footer row; no overlap and no panic for every size from 1x1 (design D5).
- [ ] 2.2 RED/GREEN: with the board open, `tiling()` holds only the drawn chat and its separator, and nothing without a board chat. Paging uses the board's rectangle.

Opening and focus

- [ ] 2.3 RED/GREEN: `o` from the column and from the tiles opens one chat in its own tab, with the board's repository as folder, no task link, no loadout, no shell, and no conversation list; typed text lands in its composer. `o` while the tasks are being read is refused with the notice.
- [ ] 2.4 RED/GREEN: a second `o` reuses the pane. Two repositories get two chats. After `/cd`, or after the pane closed, `o` opens another. A chat opened by hand and a task's chat are never reused.
- [ ] 2.5 RED/GREEN: `Ctrl+Space h`, `Ctrl+Space B` and `/tasks` give the keys to the open board without reading the file again, and keep its selection and tile.
- [ ] 2.6 RED/GREEN: with the chat in focus, `Esc`, `Ctrl+C`, `Tab`, `y`, `n` and a paste act in the chat only: the board is neither armed nor closed. `o` disarms a pending close. A held `o` types nothing, and a held `h` does nothing on the board.
- [ ] 2.7 RED/GREEN: the prefix table of D7, one test per row. No refused key is silent.
- [ ] 2.8 RED/GREEN: closing the board goes back to the pane it was opened over and names the chat's tab; with that pane gone, the chat's tab stays. Closing the chat's pane leaves the board open with the keys.

Agents and sizes

- [ ] 2.9 RED/GREEN: no `ResizePty` from opening with two or more tabs, changing focus, zooming or closing. A resize across 102 columns gives the panes the same sizes as with no board chat.
- [ ] 2.10 RED/GREEN: with the chat in focus, a late worktree, a late read of the file and a saved launch leave the chat's tab active. The next key goes to the composer and no `WritePty` is sent. The notice names the agent's tab. The cleanup offer waits for the board.
- [ ] 2.11 RED/GREEN: the board chat has no tile while it is drawn, has one while it is not, and its workers keep theirs. `y` and `n` on the board never answer its drawn question. `o` restarts the delay of a question that has one.

Rendering

- [ ] 2.12 RED/GREEN, snapshots at 140x30, 102x24, 80x24 and 40x12, with each side in focus: cursor only in the focused composer, footer text, selected row, separator, chat question pending.
- [ ] 2.13 RED/GREEN: footers: `o chat` after `Tab tiles`; first when the chat is beside; `the chat asks: o`; with the chat in focus, the waiting count and then `Ctrl+Space h board`, whole at 49 columns.
- [ ] 2.14 RED/GREEN: the quiet line of D10: shown while idle, also after an answer; behind a missing engine and a pending question; never in another chat, and never sent to the engine or saved.

Close

- [ ] 2.15 `KEYS_LINE` names `o`. README.md and README.es.md (same sections and order): the key, the way back, the narrow mode, that the chat cannot read or change tasks yet. CHANGELOG.
- [ ] 2.16 Live check with skills/run-lazarobox (isolated home, tmux) at 140 and 80 columns: open, type, go back, `Esc` twice, reopen, `o` again; a launched agent keeps its size and its input stays empty.
- [ ] 2.17 `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, the full test suite, then `rm -rf target` (build with `CARGO_INCREMENTAL=0`).
