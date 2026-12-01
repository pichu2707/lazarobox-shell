# Archive Report: chat-turn-input

**Date**: 2026-12-01
**Artifact store**: hybrid (openspec files + feature document `odd/tasks/chat-turn-input.md` and its engram mirror `odd/chat-turn-input/tasks`)
**Checkout**: `feat/chat-turn-input-4` on top of `feat/chat-turn-input-3` at 4ae91b01 (PR #905)
**Status**: Specs merged into `openspec/specs/`. Verify verdict PASS (0 CRITICAL, 0 WARNING, 3 SUGGESTION). No gate override. The change folder is moved to `openspec/changes/archive/2026-12-01-chat-turn-input/` in the same commit as this report (PR4).

## Change Summary

Enter during a chat turn no longer refuses with `still answering: wait for it or press Esc to cancel`: the text waits in a queue, drawn as `queued › …`, and Up with an empty composer takes the newest one back. A local tool loop (Ollama, llama.cpp with tools) hands the queue to the model between tool rounds as a `role: user` message after the round's tool results; a claude turn with the lazarobox tools gets it on stdin (`--input-format stream-json --replay-user-messages`) only while claude is at a pause at one of its tool calls. The runtime reports `NoteTaken` once the model answered, and the app moves the text from the queue into the transcript and history at that point. Every other turn gets the queue as the next turn when it ends, before an orchestrator continuation. Esc and Ctrl+C cancel the turn and return the queue to the composer. Slices: PR1 #901, PR2 #902, PR3 #905, PR4 (docs, spec sync, archive), stacked on the proposal PR #900.

## Gate Checks

- Verify report: PASS, 0 CRITICAL, 0 WARNING, 3 SUGGESTION (`verify-report.md` in this folder).
- Tasks: 15 of 15 checked in `tasks.md` (0.1, 1.1-1.5, 2.1-2.4, 3.1-3.3, 4.1-4.2). 4.1 and 4.2 were checked by PR4.
- Slice status: PR1 #901, PR2 #902 and PR3 #905 each passed an independent verifier; PR2 and PR3 native reviews approved and acknowledged. Live check of PR3 with claude 2.1.333: PASS. Merge order: #900, then #901, #902, #905 and PR4, each retargeted without `--delete-branch`.

## Observation IDs (traceability)

| Artifact | Location |
|----------|----------|
| Feature document (specs S1-S4, tasks T0-T5, log L1-L16) | `odd/tasks/chat-turn-input.md`, engram topic `odd/chat-turn-input/tasks` |
| Proposal (with owner decisions 1-4) | `proposal.md` in this folder |
| Spec (delta set) | `specs/chat-pane`, `specs/chat-engines`, `specs/modal-input` in this folder |
| Design | none: the proposal's Approach section holds the design |
| Tasks | `tasks.md` in this folder (15/15 checked) |
| Verify report | `verify-report.md` in this folder |

## Specs Synced

| Capability | Action | Detail |
|------------|--------|--------|
| `chat-pane` | 1 MODIFIED, 1 ADDED | MODIFIED `Composer`: the stream sentence (queue instead of refusal) and the scenario `Send while streaming is refused` replaced by `Send while streaming is queued`; the other 7 scenarios kept (see Merge Notes). ADDED `Turn input queue` (11 scenarios) |
| `chat-engines` | 1 MODIFIED, 3 ADDED | MODIFIED `CLI adapters are text-only`: stdin is written and closed except in a wired claude turn; scenario `A text-only claude turn closes stdin at once` added (12 scenarios). ADDED `Queued text of a running turn` (2 scenarios), `Queued notes in the local tool loop` (5), `Queued notes in a wired claude turn` (8) |
| `modal-input` | 1 MODIFIED | `Chat pane input`: Enter queues while a stream runs, new Up row, Esc and Ctrl+C return the queue; scenario `Up takes back a queued text` added |

Counts are from the delta files. Delta preambles were dropped, as in earlier archives.

## Merge Notes

- The `chat-pane` MODIFIED block listed only the changed scenario. Replacing the whole requirement would have removed the 7 unchanged scenarios (`Type and send`, `Newline does not send`, `Paste is not a send`, `Blank send is ignored`, `Composer cap`, `Slash command is not sent`, `Other slash text is sent`). The delta was applied as a sentence-level edit: the requirement text was replaced (it matched main's base text except the stream sentence), and only the refused scenario was swapped for the queued one.
- The `chat-engines` delta was missing from the change folder (the proposal deferred it to the tasks phase). PR4 wrote it from the code of PR2 and PR3: `StreamEvent::NoteTaken` (`src/core/ai/chat/engine.rs`), the notes slot and `Effect::ChatNotes` (`src/runtime/chat.rs`, `src/app.rs`), `rounds()` and `take_note` (`src/runtime/chat/ollama.rs`), `claude_wired` and `CLAUDE_NOTES_ARGS` (`src/core/ai/chat/adapters.rs`), the echo and `pausing` of the claude decoder (`src/core/ai/chat/claude.rs`), and the relay and stop-at-once path (`src/runtime/chat/cli.rs`, `src/runtime/chat/cli/notes.rs`). Its MODIFIED block is a full copy of main's `CLI adapters are text-only` with one sentence changed, because main said stdin is "written and then closed", which a wired claude turn no longer does.
- The `modal-input` delta was also missing; the proposal names it (decision 1, Up). PR4 wrote it as a full copy of main's `Chat pane input` with the Enter, Up and Esc rows changed and one scenario added.
- `ChatEngine contract` was left unchanged: its event list already omits non-content events such as notices, and the new requirement states that `NoteTaken` comes before the terminal event and that every consumer accepts it.

## Verification After Merge

- [x] Main specs updated: `chat-pane`, `chat-engines`, `modal-input` edited.
- [x] Change folder moved to `openspec/changes/archive/2026-12-01-chat-turn-input/`.
- [x] Archive contains proposal, specs, tasks, verify-report, archive-report (no design: the proposal holds it).
- [x] Archived `tasks.md` has no unchecked task (15/15).
- [x] Active changes directory no longer has this change.

## Accepted Follow-ups (verify SUGGESTIONS, not blocking)

1. Exact-text echo match for claude notes; a rewritten echo falls back to stop at once with the text kept queued.
2. A stale pause write is handled by the same fallback; not provoked live.
3. A note cannot be typed while an approval is open (Out of scope in the proposal).

## Risks and Notes

- codex mid-turn input was not checked (codex not installed on the machine where the proposal was written); codex keeps turn-end delivery until a check shows otherwise. gemini 0.66.0 has no `--input-format`; turn end.
- The claude behaviour rests on `--replay-user-messages` echoing a user message only when claude takes it into the turn, observed with claude 2.1.333. A later claude that changes the echo would leave notes untaken; the stop-at-once path keeps them queued, so no text is lost or sent twice.

## Relevant Files

- `openspec/specs/chat-pane/spec.md` (edited)
- `openspec/specs/chat-engines/spec.md` (edited)
- `openspec/specs/modal-input/spec.md` (edited)
- `openspec/changes/archive/2026-12-01-chat-turn-input/` (archived change)
- `README.md`, `README.es.md`, `CHANGELOG.md` (PR4 doc fixes)
