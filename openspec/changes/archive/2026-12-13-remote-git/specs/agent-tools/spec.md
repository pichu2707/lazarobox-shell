# Delta for Agent Tools

Slice tag: S5 (worker plumbing), with the registry entries arriving in S2-S4. Tool behavior is in `git-remote`.

## ADDED Requirements

### Requirement: Remote git tools in the registry and the approval model
The registry MUST list `git_fetch`, `git_pull` and `git_push` as write tools of the git family, present only when both the `Git` and `GitWrite` toggles are on. Each call MUST need its own explicit unmodified `y`, every time. No approval mode (`ask`, `run`), auto-apply, server approval level, standing grant or per-session trust MUST answer them. They MUST NOT count toward `MAX_AUTO_PER_TURN`. A call while another approval is pending MUST be denied with `another approval is pending`. Wait outcomes (timeout, cancel, pane close, quit) MUST end as `denied`.

#### Scenario: Registry membership [S2, auto, unit]
- GIVEN both git rows on, and in another run one of them off
- WHEN the registry is built for the MCP and the native lists
- THEN both lists hold the same three tools with the same schemas in the first run, and none in the second

#### Scenario: Auto-apply covers no remote tool [S2, auto, unit]
- GIVEN a chat in `run` mode holding auto-apply
- WHEN the model calls `git_fetch`, `git_pull` and `git_push`
- THEN each opens its own approval and nothing runs until `y`

#### Scenario: Pending approval blocks the call [S2, auto, unit]
- GIVEN a pending cloud `read_file` approval
- WHEN the model calls `git_fetch`
- THEN the result is `denied` (`another approval is pending`) and nothing runs

### Requirement: Worker sessions and the remote verbs
A worker session MUST receive the remote verbs only under the existing git caps: both rows on, not a proposer worker, not a read-only goal. A worker's remote ask MUST be answered in the chat only, never from a tile or the overview panel. Remote-verb results for a worker MUST carry the same sanitized, wrapped output as in a plain chat.

#### Scenario: Worker caps [S5, auto, unit]
- GIVEN worker toolsets for a normal worker, a proposer worker and a read-only goal, both rows on
- WHEN each toolset is built
- THEN only the normal worker has the remote verbs

#### Scenario: Worker ask is chat-only [S5, auto, integration]
- GIVEN a worker with a pending `git_push` ask
- WHEN the user answers from the chat with an unmodified `y`
- THEN the push proceeds, and an answer from any tile or panel did not
