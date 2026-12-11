# Delta for Agent Tools

## ADDED Requirements

### Requirement: Offered families are the effective set (P2)
The families a chat turn offers MUST be the effective set (see agent-loadouts): the menu's toggles ∩ the task's loadout ∩ local-only rules, computed by the one shared function and re-evaluated at every turn. A chat with no loadout MUST be offered exactly what it is offered today. A family out by loadout MUST NOT be registered, offered or executed in that turn, and a call to it MUST return an error result and execute nothing. The loadout MUST NOT make `Toolset::Code`, a worker or an orchestrator session see more than it sees today.

#### Scenario: Read-only loadout [P2, unit]
- GIVEN the menu with `write`, `exec` and `search` on and a loadout of `read` and `search`
- WHEN the turn's tools are built
- THEN `write_file`, `edit_file` and `run_command` are absent and the search tools are present

#### Scenario: A call to a removed family [P2, unit]
- GIVEN that turn and the model calling `write_file` anyway
- WHEN it is dispatched
- THEN an error result is returned and nothing is staged

#### Scenario: No loadout equals today [P2, unit]
- GIVEN a task with no loadout
- WHEN the tools are built
- THEN they equal the menu's list byte for byte

#### Scenario: Menu change applies next turn [P2, unit]
- GIVEN a running chat with a loadout and a menu toggle changed during a stream
- WHEN the stream ends and the next turn starts
- THEN the new effective set applies and the running stream was not altered

#### Scenario: Local-only still applies [P2, unit]
- GIVEN a local-only rule refusing a family and a loadout naming it
- WHEN the tools are built
- THEN it is absent, with reason `local-only`
