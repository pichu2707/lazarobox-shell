# Delta for chat-pane

Change `chat-write-grant` (the concept is called run auto-apply; the folder keeps its name). Base: `openspec/specs/chat-pane/spec.md` on origin/main after chat-runs-commands was archived (` RUN ` only, no ` AUTO `). Rebased in task 3.5 and merged into Requirement `Approval mode badge and system lines`; the merged text there is the reference.

## MODIFIED Requirements

### Requirement: Approval mode badge and system lines
Additions to the current text, the rest is as on main:

- The badge sentence reads: "A chat pane with tools on in `run` mode MUST show the badge ` RUN ` in red, or ` RUN+A ` in red while the chat holds auto-apply (see agent-tools, Chat approval mode), or ` RUN OFF ` in orange while the conversation read GitHub text (blocked), all high contrast, in every chat view, focused or not; the precedence is ` RUN OFF `, then ` RUN+A `, then ` RUN `; `ask` shows none; there is no ` AUTO ` badge."
- The narrow-pane rule reads: "below 5 columns for ` RUN `, below 7 for ` RUN+A `, below 9 for ` RUN OFF `: the badge shrinks to `R` (`r` for ` RUN OFF `)". (` RUN OFF ` is in the code since #845; main's spec did not have it.)

#### Scenario: Badge while auto-apply is held [auto, TestBackend + insta]
- GIVEN a chat in `run` with tools on and auto-apply held, and a chat in `run` without it
- WHEN rendered, focused or not
- THEN the first reads ` RUN+A ` in the red high-contrast style, the second ` RUN `, and a pane of 6 columns shows `R` for the first and nothing panics

#### Scenario: A blocked chat shows RUN OFF, not RUN+A [auto, TestBackend + insta]
- GIVEN a chat in `run` with tools on that holds auto-apply and whose conversation read GitHub text (blocked)
- WHEN rendered, focused or not
- THEN the badge reads ` RUN OFF `, never ` RUN+A ` (precedence: ` RUN OFF `, then ` RUN+A `, then ` RUN `), and the next batch opens the review
