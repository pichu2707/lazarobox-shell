# Tasks: The chat under the list, and tiles that scroll

Strict TDD: a failing test first for each item. At most about 400 production lines per pull request; tests, comments, snapshots and docs do not count. `S1` to `S10` are the decisions of design.md.

## PR A: The layout and the names — about 390 lines

- [x] A.1 `tiles::beside` places list, header, chat and tiles; the side and one side at a time below the limits; no overlap at any size; tiles of one size (S1).
- [x] A.2 The list takes the rows its tasks need, up to half of the column, and keeps the selection in view; the chat is laid out again when it changes (S1).
- [x] A.3 The open agent keeps its tile, in its place and marked; its question is not answered from there (S2).
- [x] A.4 `Name` on the tile, the header and the footers, its number in the notices; number and state whole at the smallest tile (S3).
- [x] A.5 The tail without the block, and the block in one line in the chat under the list (S4).
- [x] A.6 `Ctrl+Space k` goes to the list (S5).
- [x] A.7 A waiting tile starts with its question, the command first (S4b).
- [x] A.8 Snapshots with six agents and a chat open at 194x35, 165x42, 120x40, 80x24 and 40x12; no panic at any size.
- [x] A.9 Spec, READMEs, CHANGELOG, and a live check at 194x35, 165x42 and 80x24.

## PR A2: The fixed order — about 25 lines, one commit

- [x] A2.1 The list by task number, done tasks in their place, and the selection on the same task after a read (S4c).
- [x] A2.2 The tiles in the same order, then other repositories, then chats with no task (S4c).

## PR B: Scroll, size and numbers — about 300 lines

- [x] B.1 Rows instead of pages, up to 10 tiles in view at 34x8 or more; `Pager` and the page tabs go (S6).
- [x] B.2 The selected tile, and the one of the chat that opens, always in view, also after a resize (S6).
- [x] B.3 The rows that count agents out of view, with waiting and failed; the same in the list for tasks out of view (S6).
- [x] B.4 `PageUp`, `PageDown` and the wheel; both ends say so (S6).
- [x] B.5 `z` and `Ctrl+Space z`, kept from one agent to another, and the row of who needs attention (S7).
- [x] B.6 Typing a number (S8).
- [x] B.7 Spec, READMEs, CHANGELOG, snapshots and a live check with 14 agents.

## PR C: Answering in the card — about 250 lines

After PR B, which decides which card is in view. The owner agreed to `+` in the place of `n` on 2026-12-20.

- [x] C.1 The card of the selected task is picked from the list, and does not change while the task is selected (S10).
- [x] C.2 `+` creates a task; `n` never does and names `+` (S10).
- [x] C.3 `y` and `n` on the list answer that card when its question is whole and past the delay, which starts again when the selection moves; every other case says why (S10).
- [x] C.4 A question may take up to 4 rows and still be whole (S10).
- [x] C.5 A command approved from the card runs in the shell of its chat, in its own tab (S10).
- [x] C.6 The input line inside the card, closed with a notice when its agent ends (S10).
- [x] C.7 `i` says so before typing when the composer holds a draft or a task text not sent (S10).
- [x] C.8 Spec, READMEs, CHANGELOG, snapshots, and a live check that answers six agents with no chat open.

The blinking and its config (S9) are built with PR 2 of board-agents-beside (its D13).

## Checks of every pull request

With `CARGO_INCREMENTAL=0`: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`.
