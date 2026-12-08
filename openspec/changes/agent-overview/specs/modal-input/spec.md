# Modal Input Delta: agent overview

Delta for `openspec/specs/modal-input/spec.md`. Slice S1.

## MODIFIED Requirements

### Requirement: Prefix tree with described key groups
(Previously: the table listed `a` for the approval mode and `u` for LINKS, and no key for an agent overview.) The binding table MUST gain this row:

| Keys | Action |
|---|---|
| `A` | open the agent overview (AGENTS; see agent-overview) |

`A` is the capital letter: lowercase `a` stays the approval-mode cycle. Letter keys keep matching by character case, so `A` (with or without SHIFT, as for `B` and `T`) opens the overview and `a` never does. `A` is a root leaf of the prefix table with a non-empty description, left out of the key hint like `n`, `o`, `s`, `T`, `e` and `a` (the root hint is full and MUST stay at most 80 columns; the pinned list of root hint entries is unchanged). It works from any pane kind: shell, chat in any view. It MUST NEVER write to a PTY. Inside a group, in COPY, RESIZE or a confirmation, `A` MUST NOT open the overview (a group cancels as for an unmapped key).

#### Scenario: Leaf in the table [auto]
- GIVEN the prefix table
- WHEN it is validated
- THEN `A` exists only at the root with a non-empty description, no duplicate key exists (`a` and `A` are distinct) and the root hint is unchanged and at most 80 columns

#### Scenario: A opens the overview from a shell pane [auto]
- GIVEN PREFIX on a shell pane
- WHEN `A` is pressed (with and without SHIFT)
- THEN the mode is AGENTS, the overview is open and no WritePty is emitted

#### Scenario: A opens the overview from a chat pane [auto]
- GIVEN PREFIX on a chat pane showing the conversation list
- WHEN `A` is pressed
- THEN the overview opens and the chat's view, composer and stream are unchanged

#### Scenario: Lowercase a still cycles the approval mode [auto]
- GIVEN PREFIX on a chat pane in `ask`
- WHEN `a` is pressed
- THEN the approval mode is `auto` and no overview opens

#### Scenario: A inside a group does nothing special [auto]
- GIVEN group `w` pending, or COPY, or RESIZE
- WHEN `A` is pressed
- THEN no overview opens (the group cancels as for an unmapped key)

## ADDED Requirements

### Requirement: AGENTS mode
`Ctrl+Space A` (and the chat command `/agents`, see chat-pane) MUST enter AGENTS, a sticky overlay mode like LINKS: the keys defined by agent-overview act, every other key is swallowed with a notice (never silently), no key reaches a PTY or a composer, and the mode stays AGENTS until `Esc` or `Ctrl+C` closes it or `Enter` jumps (jumping closes it). Opening and closing returns to TERMINAL. Keys: `Up`/`Down` (and `j`/`k`) select, `Enter` jumps, `y`/`n` answer a pending approval, `Esc`/`Ctrl+C` close. Repeat is handled like Press for `Up`/`Down`/`j`/`k` and ignored for `Enter`, `y`, `n`, `Esc` and `Ctrl+C`; a Press that is part of a hold MUST act like a Repeat for those keys (see TERMINAL mode), so a held key never jumps, answers or closes more than once. `Ctrl+Space` in AGENTS MUST show a notice saying the panel closes with Esc and MUST NOT enter PREFIX. A paste is dropped. A focus or tab change caused by a jump leaves AGENTS (the panel closes); a pane removal while the panel is open MUST NOT leave it (the row is rebuilt, see agent-overview). A key whose Press closed the panel MUST NOT leak into TERMINAL: while it is held it is dropped (as for the keys that leave COPY or MENU).

#### Scenario: Enter AGENTS [auto]
- GIVEN PREFIX
- WHEN `A` is pressed
- THEN the mode is AGENTS and no WritePty is emitted

#### Scenario: Keys do not reach a PTY or composer [auto]
- GIVEN AGENTS over a chat pane with composer `draft` next to a shell pane
- WHEN `x`, Enter on the empty panel, Backspace and Tab are pressed
- THEN no WritePty is emitted, the composer holds `draft` and each key shows a notice

#### Scenario: Repeat rules [auto]
- GIVEN AGENTS with three rows
- WHEN a Repeat for `Down` arrives, then Repeats for `Enter`, `y`, `n` and Esc
- THEN the selection moves once for `Down` and nothing else changes: no jump, no answer, the panel stays open

#### Scenario: Held key acts once [auto]
- GIVEN AGENTS and `y` held as Presses every 50 ms on an armed ordinary ask
- WHEN the first Press answered it
- THEN the next Presses of the hold answer nothing

#### Scenario: Esc closes and does not leak [auto]
- GIVEN AGENTS and Esc pressed, leaving it
- WHEN Repeat events of Esc arrive in TERMINAL
- THEN no WritePty is emitted and a deliberate Press after 600 ms is passed through

#### Scenario: Prefix key in AGENTS [auto]
- GIVEN AGENTS
- WHEN `Ctrl+Space` is pressed
- THEN the mode stays AGENTS, a notice says Esc closes the panel and no WritePty is emitted

#### Scenario: Paste dropped [auto]
- GIVEN AGENTS
- WHEN a paste arrives
- THEN no WritePty is emitted and no composer changes

#### Scenario: Jump leaves AGENTS [auto]
- GIVEN AGENTS and a chat row in another tab
- WHEN `Enter` is pressed
- THEN the mode is TERMINAL, the other tab is active and its pane is focused

### Requirement: Mouse events and the overview
Mouse wheel events MUST be ignored in AGENTS and MUST NOT change the mode or the selection (see Mouse events by mode).

#### Scenario: Wheel in AGENTS [auto]
- GIVEN AGENTS
- WHEN a wheel event arrives
- THEN nothing happens and the mode is still AGENTS
