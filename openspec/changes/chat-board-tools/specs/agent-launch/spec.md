# Delta for Agent Launch

## Base of this delta

This delta targets `openspec/specs/agent-launch/spec.md`. It changes one requirement: the names in the picker. The rows, their order, the keys and the stored kind stay.

## MODIFIED Requirements

### Requirement: The picker appears on every launch (S3, S4)
`new agent` on a task (the action row, or the launch key on a task or agent) MUST open a picker every time and MUST NOT remember or default to an earlier choice of agent. The picker MUST list the lazarobox chat first, named `lazarobox chat`, and then each terminal agent under its program name. The terminal agents MUST be marked as external programs with the word `external:` before the first one shown, whichever row is highlighted. On a narrow terminal the other options MUST be dropped before the name of the highlighted one, its `external:` mark, the loadout marker or the start of the no-masking notice; from 34 columns on, the name and the mark MUST be whole. A terminal agent MUST be listed as available only if its program is found on `PATH`; one that is not found MUST be listed as unavailable and choosing it MUST show a notice saying the program is not on `PATH` and launching nothing. `Up`/`Down` select (clamped), `Enter` chooses, `p` cycles the loadout choice when the chat is highlighted (see The picker's loadout choice), `Esc` and `Ctrl+C` cancel with no change. A held `Enter` MUST choose once. Every other key MUST show a notice. The picker MUST NOT open for a task that does not exist, and MUST NOT open from an empty board (a notice says to create a task first).

#### Scenario: Picker every time [auto]
- GIVEN a task launched twice, choosing the chat the first time
- WHEN `new agent` is pressed the second time
- THEN the picker opens again with no preselected earlier choice

#### Scenario: Lists chat and detected agents [auto]
- GIVEN `claude` and `codex` on `PATH`, `gemini` and `opencode` not
- WHEN the picker opens
- THEN it lists `lazarobox chat` first, then `external:`, then `claude` and `codex` as available and `gemini` and `opencode` as unavailable

#### Scenario: Unavailable program [auto]
- GIVEN `gemini` not on `PATH`
- WHEN `gemini` is chosen
- THEN a notice says it is not on `PATH`, nothing is spawned and the picker stays open

#### Scenario: Cancel [auto]
- GIVEN the picker open
- WHEN `Esc` is pressed
- THEN no worktree, pane or task change results

#### Scenario: Unbound key [auto]
- GIVEN the picker open
- WHEN `x` is pressed
- THEN a notice lists the picker keys

#### Scenario: Held Enter chooses once [auto]
- GIVEN `Enter` held as Presses every 50 ms
- WHEN the first Press chose
- THEN the following Presses launch nothing

#### Scenario: p on a terminal agent [P4, unit]
- GIVEN `claude` highlighted
- WHEN `p` is pressed
- THEN a notice says the loadout is not applied to terminal agents and nothing changes

#### Scenario: Names at 80 columns [auto, snapshot]
- GIVEN an 80-column terminal and the picker just opened
- WHEN it renders
- THEN `[lazarobox chat]` is highlighted and `external: claude` follows it

#### Scenario: An external program at 40 columns [auto]
- GIVEN a 40-column terminal
- WHEN `claude` is highlighted
- THEN the line shows `external: [claude]` and at least the start of the no-masking notice, in 40 columns

#### Scenario: The chat at 40 columns [auto]
- GIVEN a 40-column terminal and task #123 with a saved loadout
- WHEN the chat is highlighted
- THEN the line shows `[lazarobox chat]` whole and `p:saved`, in 40 columns
