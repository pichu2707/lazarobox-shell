# Proposal: Work with every agent from the board

Approved by the owner on 2026-12-19, after trying the chat beside the board in a demo.

## Intent

The chat is for one conversation, or its orchestration. The board is for working with all the active agents at one glance, possibly of several projects. Today it shows them, but the owner could not act on them:

- Acting on an agent needs `Tab`, then picking its tile, then `y`, `n` or `i`. Selecting a task does not select its agent, and `y` in the column only says `tasks: Tab picks a tile first`.
- A chat launched for a task is born stopped: its text waits unsent in the composer. A line typed from the board is refused (`that chat has a draft in its composer; clear it first`), so no agent can be started from the board.

## Scope

1. **The agent beside the board.** `Enter` on a task, or on a tile, opens the chat of its agent in the panel beside the board that `o` uses. It is the real chat: read it whole, approve with `y`, deny with `n`, type to it. `Ctrl+Space h` goes back to the list; `Enter` on another task changes the panel to that agent. `o` still opens the general chat. Going to the agent's own tab moves to another key.
2. **A launch starts the work.** The launch question shows the whole text that will be sent, and the `y` that approves the launch sends it. A text that was not shown whole is not sent: it waits in the composer, and the board says so. This is slice 4 and assumption 4 of `chat-board-tools`, brought forward.
3. **Who needs me, from the list.** The row of a task says that its agent waits for an answer, with no `Tab`. One key goes to the next agent that waits. Agents also tell when they have finished (owner, 2026-12-19): in a demo with six agents, one that had finished its turn, one that had ended by asking the user something in plain text and one never started all read `idle`. The board tells apart an agent not started (its text not sent), one that finished its turn and has not been seen, and one idle and already seen. It marks a finished one on its tile, on its row and in the count of the header, and says it in a notice when it happens, naming the task, beside the desktop alert there is today. It does not guess from the text whether an answer is a question: "finished, your turn" covers both. The same key goes to the agents that wait first and then to the finished ones not seen; opening an agent marks it seen.
4. **Several projects.** Agents of every project open in the session can be reached and answered from the same board, and each shows its project. The panel works for an agent of any repository from slice 1. Showing the tasks of several repositories in the column is designed here and built as its own change.

## Out of scope

- The board tools of the general chat (`chat-board-tools`), which come after this.
- A terminal agent (Claude Code, Codex, ...) in the panel: it would change the size of its terminal. `Enter` on one keeps going to its tab, and says so.
- Agents that work with fewer questions.

## Rules

- Input never reaches an agent that is not drawn in the panel with the keys. An approval is answered only while its question is on screen whole, as today.
- The panel never changes the size of any agent's terminal.
- A terminal agent gets no first message (owner, 2026-12-10).
- The `y` of a launch covers exactly the text it showed. The text of a task can come from a cloned repository.

## Success criteria

- In the demo project: launch #1, approve its first question, launch #4, deny its question, and go back to #1 and type to it, without leaving the board and without `Tab`.
- With two agents waiting, one key goes from one to the other.
- An agent of another project in the session can be opened beside the board and answered.
