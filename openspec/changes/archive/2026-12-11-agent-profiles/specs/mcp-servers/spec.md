# Delta for MCP Servers

## ADDED Requirements

### Requirement: A chat pane starts only its effective connectors (P3)
A chat pane with a loadout MUST start only the user servers in its effective set (see agent-loadouts): the active list (see Where servers are declared) filtered by the loadout's connector names, per pane. A server outside it MUST NOT be started, listed or registered for that pane, and another pane's servers MUST be unaffected. A name that is not in the active list, or is disabled, MUST NOT start anything and MUST show a notice naming it. A loadout MUST NOT add a server, change a command, an argument, an environment name or an approval level, or read a secret. A pane with no connector narrowing starts what it starts today.

#### Scenario: Only the named connectors [P3, unit]
- GIVEN active servers `a`, `b`, `c` and a loadout naming `a`
- WHEN the pane's turn needs the tool list
- THEN only `a` is started and only `a__*` tools are registered

#### Scenario: Another pane is unaffected [P3, unit]
- GIVEN two panes, one with that loadout and one without
- WHEN both run a turn
- THEN the second starts `a`, `b` and `c`

#### Scenario: Unknown or disabled name [P3, unit]
- GIVEN a loadout naming `ghost` (not configured) and `d` (disabled)
- WHEN a turn runs
- THEN a notice names each with its reason and neither is started

#### Scenario: Names only, no secrets [P3, unit]
- GIVEN a loadout naming `a`, whose entry names `GITHUB_TOKEN`
- WHEN `a` starts with a recorder
- THEN its environment follows the existing rules and the loadout contributed no value

#### Scenario: Menu change wins next turn [P3, unit]
- GIVEN a loadout naming `a` and `a` then set `enabled = false` in the config and reloaded
- WHEN the next turn starts
- THEN `a` is not started and a notice says it is disabled
