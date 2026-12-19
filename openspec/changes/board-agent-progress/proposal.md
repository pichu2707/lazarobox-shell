# Proposal: Each tile says what its agent is doing and what is left

Asked for by the owner on 2026-12-19. Starts after the first slices of `board-agents-beside`, which change the same tiles. Needs a design.

## Intent

A tile shows a state, a time and the tail of the chat. `running 33m` does not tell whether the agent advances, what it is on or what is missing. The owner wants to see it in the tile of each agent, with no need to open it.

## What a tile should show

```text
┌ ⠋ running 33m · #1 Blog models ──────────┐
│ Step 2 of 4: write the models            │
│ ✓ create the app   ▸ models   · tests    │
│ Now: run python manage.py makemigrations │
│ 6 files changed · last action 20s ago    │
└──────────────────────────────────────────┘
```

- **Goal:** the task number and title, always.
- **Steps:** done, current and left, only when the agent has given a plan.
- **Now:** the action in progress, or what it waits for.
- **Signs of life:** time since the last action, and files changed in its worktree.

## Rules

- What lazarobox sees itself (action, times, files) is told apart from what the agent says (its steps). A step the agent marks as done is a claim, not a check.
- No plan, no steps: the tile says what it knows and invents no percentage.
- No extra request to a model, paid or local, only to fill a tile.
- A waiting agent shows its question first: it goes before the progress.
- Text of the agent is data: cleaned, capped and masked as the rest of the tile.
- On a small tile the order to give way is: files, steps, now. The goal and the state stay.

## To settle in the design

- How an agent gives its plan and updates it, and how well the small local models do it.
- What can be known of a terminal agent (Claude Code, Codex), whose screen is all there is.
- When a quiet agent is called stalled, if at all.

## Success criteria

- With three agents running, the owner can tell from the board, without opening any, what each does and whether it advances.
