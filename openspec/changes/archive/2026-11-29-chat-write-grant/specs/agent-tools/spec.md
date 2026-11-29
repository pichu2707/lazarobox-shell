# Delta for agent-tools

Change `chat-write-grant` (the concept is called run auto-apply; the folder keeps its name). Base: `openspec/specs/agent-tools/spec.md` on origin/main after chat-runs-commands was archived (the `ask | run` modes, the read-only unprompted run and the MCP approval level). Rebased in task 3.5: the stale `auto` base was dropped. Merged into `openspec/specs/agent-tools/spec.md`, Requirements `Approval model` and `Chat approval mode`; the merged text there is the reference. Below, only what this change adds to the current text of those two requirements (the rest of each requirement is as on main).

## MODIFIED Requirements

### Requirement: Approval model
Additions to the current text:

- After "nothing reaches the disk until the user approves the proposed batch as a whole": ", or the chat holds auto-apply and the batch is one it applies (see Chat approval mode)".
- "no per-session or per-tool trust" becomes "no per-session or per-tool trust other than exception (3)"; the exceptions sentence gains: (3) A `propose_batch` call of a chat in `run` mode that holds auto-apply, for a batch that auto-apply covers (see Chat approval mode and code-write): it applies without the batch review, because the user gave auto-apply with a key in an earlier review of that chat pane. It writes files through the same apply step as an approved batch and executes no command. (On main, exceptions (1) and (2) are the read-only unprompted run and the MCP server approval level, so this one is (3).)
- At the end: "A batch that auto-apply would cover is no exception to this: while an approval is pending it MUST be denied with that reason, never queued and never applied."

Changed scenario `Staging asks nothing, apply needs y`: THEN "no approval opens and the disk is untouched, and only the review of the proposed batch can write, unless run auto-apply is held for this pane and covers the batch (exception 3)".

#### Scenario: Auto-apply covers no other tool [auto]
- GIVEN a chat in `run` mode holding auto-apply
- WHEN the model calls `run_command`, `git_add`, `git_commit`, `gh_issue_draft` and a user MCP tool at the default level
- THEN each opens its own approval and nothing runs until `y`

#### Scenario: An auto-apply batch while an approval is pending [auto]
- GIVEN a chat in `run` mode holding auto-apply and an approval pending (for example a `run_command` waiting for `y`)
- WHEN the model proposes a batch that auto-apply would cover
- THEN the propose call returns `denied` (`another approval is pending`), nothing is written, nothing is queued, and the pending approval stays pending

### Requirement: Chat approval mode
Additions to the current text:

- "The mode never answers any other ask" becomes "The mode never answers any other ask, except the batch of a chat in `run` that holds auto-apply (see Auto-apply below)".
- The marker sentence reads: "While `run` is on and tools are on, the chat pane MUST show the marker ` RUN ` in red, or ` RUN OFF ` in orange while the conversation read GitHub text (blocked), or ` RUN+A ` in red while the chat holds auto-apply and is not blocked (` RUN OFF ` wins over ` RUN+A `, and ` RUN+A ` over ` RUN `), in every chat view, focused or not (see chat-pane); `ask` shows no marker."
- A new paragraph after the requirement text:

**Auto-apply.** Only in `run`, with tools on, in a plain chat (not a worker) whose folder is below HOME and is not a granted Windows drive folder, a chat pane MUST be able to hold auto-apply, given by the user with `a` in the review of one of its own batches (see code-write, Batch review and coverage gate). While it is held, the later batches of that pane apply without a review where code-write says so. Auto-apply is not the `/write` or `/exec` grant: it turns no tool family on, and `/write` does not give it. It MUST be set only once the host reports that first batch applied in full (the call's tool result has status `Ok`; an answer sent proves nothing), and only if the pane is still in the state in which `a` was pressed. It MUST be held in memory in that pane's own chat state, never stored, never sent to any engine, and never set or read by runtime code (the runtime MUST NOT be able to name it, as for the mode): no tool, tool result, MCP result, pane output or model text can give it. It MUST end, with the system line `Auto-apply is off because <why>`, when the user starts or switches to another conversation in that pane, resumes a saved conversation, or changes the pane's approval mode (leaving `run` included), changes the chat's folder (`/cd`), turns tools off, when the Write family stops being offered to the chat (the saved `write` toggle changes, or the `/write` grant ends), and when a batch applied under it does not apply in full (drift, refusal, failure, partial); it also ends when the pane closes and on quit. It MUST fail closed: when a turn is cancelled, or ends, or the pane closes, while an auto-applied batch has no result yet (no `Over(call, status)`, `src/app/tool.rs:146`), the app cannot know whether it applied in full, so auto-apply ends and the next batch opens the review. It has its own end hook: ending a `/write` or `/exec` grant does not clear it by itself, and it is not cleared by the grants' own end function. A pending review is not answered by its end. While it is held and tools are on, the marker MUST read ` RUN+A ` in red instead of ` RUN ` (unless the chat is blocked). It belongs to the pane that gave it: another chat pane MUST NOT inherit it, and a batch of another pane MUST be reviewed as without it.

New scenarios at the end of the requirement: `A new conversation asks again`, `Leaving run ends auto-apply`, `A folder change ends auto-apply`, `Tools off ends auto-apply`, `A changed Write toggle ends auto-apply`, `The /write grant does not give it`, `Another pane does not inherit auto-apply`, `The model cannot give auto-apply`, `The runtime cannot name the flag`, `Bar shows RUN+A`, `A cancelled turn ends auto-apply`, `Closing the pane or quitting ends auto-apply`. Their full text is in `openspec/specs/agent-tools/spec.md`.
