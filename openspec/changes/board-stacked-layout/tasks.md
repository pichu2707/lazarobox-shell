# Tasks: The chat under the list, and tiles that scroll

Strict TDD: a failing test first for each item. At most about 400 production lines per pull request; tests, comments, snapshots and docs do not count. `S1` to `S9` are the decisions of design.md.

## PR A: The layout and the names — about 250 lines

- [ ] A.1 `tiles::beside` places list, header, chat and tiles; the side and one side at a time below the limits; no overlap at any size (S1).
- [ ] A.2 The list takes the rows its tasks need, up to half of the column, and keeps the selection in view; the chat is laid out again when it changes (S1).
- [ ] A.3 The open agent keeps its tile, in its place and marked; its question is not answered from there (S2).
- [ ] A.4 `Name` on the tile, the header, the footers and the notices; number and state whole at the smallest tile (S3).
- [ ] A.5 The tail without the block (S4).
- [ ] A.6 `Ctrl+Space k` goes to the list (S5).
- [ ] A.7 Snapshots with six agents and a chat open at 165x42, 120x40, 80x24 and 40x12; no panic at any size.
- [ ] A.8 Spec, READMEs, CHANGELOG, and a live check at 165x42 and 80x24.

## PR B: Scroll, size and numbers — about 300 lines

- [ ] B.1 Rows instead of pages, up to 10 tiles in view at 34x8 or more; `Pager` and the page tabs go (S6).
- [ ] B.2 The selected tile, and the one of the chat that opens, always in view, also after a resize (S6).
- [ ] B.3 The rows that count agents out of view, with waiting and failed; the same in the list for tasks out of view (S6).
- [ ] B.4 `PageUp`, `PageDown` and the wheel; both ends say so (S6).
- [ ] B.5 `z` and `Ctrl+Space z`, kept from one agent to another, and the row of who needs attention (S7).
- [ ] B.6 Typing a number (S8).
- [ ] B.7 Spec, READMEs, CHANGELOG, snapshots and a live check with 14 agents.

Later, in its own change: the blinking and its config (S9).

## Checks of every pull request

With `CARGO_INCREMENTAL=0`: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`.
