# Chat Pane Delta: task board

Delta for `openspec/specs/chat-pane/spec.md` and the layer 1 `/agents` delta. Slices S1 (`/tasks`) and S3 (chat in a task worktree).

## ADDED Requirements

### Requirement: The `/tasks` command (S1)
`/tasks` MUST be a user-only composer command, parsed like `/cost` and `/agents`: recognized when the composer text, trimmed of surrounding whitespace, is exactly `/tasks` (case-sensitive). Sending it MUST NOT create a user message, MUST NOT emit ChatSend, MUST NOT start a stream, MUST NOT contact any engine, MUST NOT be stored in the conversation and MUST NOT enter the history of later requests. It clears the composer and opens the task board (see task-board, modal-input TASKS mode). It MUST work while a stream runs in the pane (the send-refusal rule does not apply), while an approval is pending, in a conversation with no messages and when no engine is configured. `/tasks` followed by anything (`/tasks now`) MUST show the system line `/tasks takes no arguments` and keep the composer text. `//tasks` MUST send the message `/tasks` with one slash less. The set of user-only commands is `/cd`, `/cost`, `/feedback`, `/github`, `/agents` and `/tasks`; any other text starting with `/` is a normal message. Outside a git repo the board does not open and a system line says tasks need a git repo; the composer is cleared.

#### Scenario: Not a message [auto]
- GIVEN an idle chat and the composer holding `/tasks`
- WHEN send is requested
- THEN no user message is added, no ChatSend is emitted, the composer is empty and the board is open

#### Scenario: Works during a stream [auto]
- GIVEN a stream running and the composer holding `/tasks`
- WHEN send is requested
- THEN the board opens and the stream is unaffected

#### Scenario: Works with an approval pending [auto]
- GIVEN a pending approval and the composer holding `/tasks`
- WHEN send is requested
- THEN the board opens and the approval is still pending

#### Scenario: Arguments are refused with a visible line [auto]
- GIVEN the composer holding `/tasks now`
- WHEN send is requested
- THEN the system line `/tasks takes no arguments` is shown, the composer text is kept and no board opens

#### Scenario: Not stored, not sent [auto]
- GIVEN `/tasks` was run and then `hello` is sent
- WHEN the request is built and the store is read
- THEN the history holds `hello` only and the store holds nothing from `/tasks`

#### Scenario: Escaped [auto]
- GIVEN the composer holding `//tasks is a command`
- WHEN it is sent
- THEN the message `/tasks is a command` is sent to the engine and no board opens

#### Scenario: Outside a git repo [auto]
- GIVEN a chat whose folder is not in a git repo and the composer holding `/tasks`
- WHEN send is requested
- THEN a system line says tasks need a git repo, the composer is empty and no board opens

### Requirement: A chat launched for a task starts in its worktree (S3)
A chat opened for a task (see agent-launch) MUST start with the task's worktree as its folder, through the normal open path (folder probe and jail). Its origin cwd, memory area and system-prompt folder context MUST come from the worktree, and its `.lzr` memory MUST resolve to the main checkout's `.lzr` (see project-memory-store). The chat MUST be linked to the task (the link is in memory only). If the folder is refused, the chat MUST NOT open and a notice MUST say so; there is no silent fallback to another folder. `/cd` inside such a chat follows the existing `/cd` rules and MUST NOT unlink the task.

#### Scenario: Folder is the worktree [auto]
- GIVEN a task with a worktree and the chat chosen in the picker
- WHEN the chat opens
- THEN its folder is the worktree, not the main checkout

#### Scenario: Memory resolves to the main checkout [auto]
- GIVEN the same chat saves a note
- WHEN the note is written
- THEN it goes to the main checkout's `.lzr/` and the `area` is repo-relative

#### Scenario: Refused folder [auto]
- GIVEN a worktree the jail refuses
- WHEN the launch runs
- THEN no chat opens and a notice says the folder was refused

#### Scenario: Snapshot keeps task link out of content [auto]
- GIVEN a chat linked to a task
- WHEN the agent snapshot is taken
- THEN it holds no message content, composer text or tool results (the task id is the only added field)
