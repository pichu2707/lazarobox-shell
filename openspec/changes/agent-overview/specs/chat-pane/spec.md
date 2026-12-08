# Chat Pane Delta: agent overview

Delta for `openspec/specs/chat-pane/spec.md`. Slices S1 (`/agents`) and S2 (full-view flag on approvals).

## ADDED Requirements

### Requirement: The `/agents` command
`/agents` MUST be a user-only composer command, parsed like `/cost`: recognized when the composer text, trimmed of surrounding whitespace, is exactly `/agents` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and opens the agent overview (see agent-overview, modal-input AGENTS mode). It MUST work while a stream runs in the pane (the send-refusal rule does not apply), while an approval is pending, in a conversation with no messages and when no engine is configured. `/agents` followed by anything (`/agents now`) MUST show the system line `/agents takes no arguments` and keep the composer text. `//agents` MUST send the message `/agents` with one slash less. The composer rule that only `/cd` is a command is extended: `/cd`, `/cost`, `/feedback`, `/github` and `/agents` are the user-only commands, and any other text starting with `/` is a normal message.

#### Scenario: Not a message [auto]
- GIVEN an idle chat and the composer holding `/agents`
- WHEN send is requested
- THEN no user message is added, no ChatSend effect is emitted, the composer is empty and the overview is open

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/agents`
- WHEN send is requested
- THEN the overview opens, the stream is unaffected and no wait-or-cancel line appears

#### Scenario: Works with an approval pending [auto]
- GIVEN a pending approval and the composer holding `/agents`
- WHEN send is requested
- THEN the overview opens and the approval is still pending

#### Scenario: Arguments are refused with a visible line [auto]
- GIVEN the composer holding `/agents now`
- WHEN send is requested
- THEN the system line `/agents takes no arguments` is shown, the composer text is kept and no overview opens

#### Scenario: Not stored, not sent [auto]
- GIVEN `/agents` was run and then `hello` is sent
- WHEN the request is built and the store is read
- THEN the history holds `hello` only and the store holds nothing from `/agents`

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//agents is a command`
- WHEN it is sent
- THEN the message `/agents is a command` is sent to the engine and no overview opens

### Requirement: Agent rows come from one read-only snapshot
A chat pane MUST expose one read-only snapshot of its agent rows: its own row (state, engine and model of the request as sent, folder, state start instant, waiting flag, pending ask) and one row per worker of its orchestra run. The snapshot MUST NOT expose message content, composer text, tool results or the transcript, and taking it MUST NOT change any chat state. The mapping of the chat state to the row state is: pending approval is `waiting`; a running stream or a live worker is `working`; no stream is `idle`; an ended worker is `done`, `failed`, `cancelled` or `timed out` according to how it ended.

#### Scenario: Snapshot of a streaming chat [auto]
- GIVEN a streaming chat with composer text `draft` and a transcript
- WHEN the snapshot is taken
- THEN it holds one `working` row with engine, model of the request, folder and start instant, and no text of `draft` or the transcript

#### Scenario: Pending approval is waiting [auto]
- GIVEN a streaming chat with a pending `run_in_pane` approval
- WHEN the snapshot is taken
- THEN the row is `waiting` and carries the tool and its argument summary as the ask

#### Scenario: Snapshot changes nothing [auto]
- GIVEN any chat state
- WHEN the snapshot is taken twice
- THEN both are equal and the chat state is unchanged

#### Scenario: Worker end states [auto]
- GIVEN workers that finished, failed, were cancelled and timed out
- WHEN the snapshot is taken
- THEN the rows read `done`, `failed`, `cancelled` and `timed out`

### Requirement: Approvals can be flagged as needing the full view (S2)
A pending approval MUST carry a generic flag `needs full view`. An approval whose command, path or batch cannot be shown in full by the panel (for example the chat-guardrails forced approval) sets it; any approval kind MAY set it, and the default is unset. The flag MUST be part of the snapshot ask. It MUST NOT change how the chat itself shows or answers the approval (see Approval prompt): the chat prompt and its keys are unchanged. Only the agent overview reads the flag, to refuse `y`/`n` from the panel.

#### Scenario: Default unset [auto]
- GIVEN an ordinary `run_in_pane` approval
- WHEN the snapshot is taken
- THEN the ask is not flagged

#### Scenario: Flag does not change the chat prompt [auto, TestBackend + insta]
- GIVEN a flagged approval and an unflagged one with the same text
- WHEN each is rendered in the chat pane and answered with `y` in the chat once armed
- THEN the prompts are identical and both approve

#### Scenario: Flag reaches the snapshot [auto]
- GIVEN a flagged approval
- WHEN the snapshot is taken
- THEN the ask is flagged
