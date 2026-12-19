# Delta for Agent Loadouts

## Base of this delta

This delta targets `openspec/specs/agent-loadouts/spec.md`. Only the text of a chat with no loadout changes; a loadout keeps its own rule and its context is never sent by the launch.

## MODIFIED Requirements

### Requirement: The task's text in a chat with no loadout

A lazarobox chat launched for a task that has no loadout (or launched with the loadout chosen as `none`) MUST get the task's title and note as one delimited block of data: title, note when not empty, and one fixed sentence saying that files git ignores (such as `.venv`, `node_modules` or `.env`) are not in the worktree and that the agent recreates environments and dependencies there (for example `python -m venv .venv`, then reinstall) instead of linking the main checkout's, and asks the user for secret files such as `.env`. The block MUST say it only describes the task and carry `from="task board"` (a loadout's block keeps its own frame). After the block, outside it, MUST come one fixed line `Work on task #N, described above.` written by lazarobox, so that what is sent is the user's own. The block MUST be masked and defanged as a context block is, MUST be prepared before the launch is approved so that the launch question shows it, MUST be sent only by the `y` that approved it whole (see agent-launch), MUST otherwise wait in the empty input line with the cursor at its end, MUST NOT touch a draft, MUST be dropped with a notice when it does not fit the input line or the answer is for another chat, and MUST NOT change the offered families or connectors. A loadout keeps its own rule: one that leaves the note out gets nothing, one that asks for it keeps its block without title. A terminal agent MUST get nothing. When the chat shows the conversation list, the notice MUST name the key that starts the conversation (`n`).

#### Scenario: A chat with no loadout whose text is kept
- GIVEN a task titled `Add login` with note `mind the cap`, no loadout and `t` pressed on the launch question
- WHEN its chat is launched
- THEN the input line holds the block with both, nothing is sent and the notice says Enter sends it
