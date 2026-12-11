# Delta for Configuration

## ADDED Requirements

### Requirement: Agent kits key (P6)
The file MAY hold an array of tables `[[ai.agent_kits]]`, the named loadouts. Each entry has `name` (lowercase letters, digits and `-`, 1 to 24 characters, unique), and optional `families` (array of family names), `connectors` (array of server names) `context` (array of repo-relative paths) and `note` (boolean: include the task note in the context block, default false). It holds names only: no secret, value or file content. It is read from the user file only; no repo file defines or adds an entry. An invalid entry MUST be skipped whole and reported, the others kept: `ai.agent_kits[N].name: expected a name of lowercase letters, digits and - (1 to 24 characters)`, `ai.agent_kits[N].name: duplicate name`, `ai.agent_kits[N].families: expected an array of known family names`, `ai.agent_kits[N].connectors: expected an array of names`, `ai.agent_kits[N].context: expected an array of relative paths`, `ai.agent_kits[N].note: expected true or false`, `ai.agent_kits: expected an array of tables`. An unknown key in an entry (other than `engine` and `model`, which the codec tolerates) skips the entry whole and is reported as `unknown key: ai.agent_kits[N].<key>`: a typo such as `family` must never read as a kit that narrows nothing. The names `none` and `saved` are reserved and reported as `ai.agent_kits[N].name: <name> is reserved`. A task that names a skipped entry is refused. The key is read at startup and at each turn's effective-set computation (see agent-loadouts). The menu does not write it, except the picker's "save as" (P6), which appends one entry after the user's confirmation and changes nothing else.

#### Scenario: Default [P6, unit]
- GIVEN a file with no `[[ai.agent_kits]]`
- WHEN it is parsed
- THEN there are no named loadouts and no notice

#### Scenario: Entry parsed [P6, unit]
- GIVEN an entry `reviewer` with `families = ["read", "search"]` and `connectors = ["gsc"]`
- WHEN it is parsed
- THEN the named loadout holds those names and no notice is produced

#### Scenario: Invalid entry skipped [P6, unit]
- GIVEN two entries, the first with `families = 3` and the second valid
- WHEN the app starts
- THEN only the second is kept and the notice is `config: ai.agent_kits[0].families: expected an array of known family names`

#### Scenario: Duplicate name [P6, unit]
- GIVEN two entries named `reviewer`
- WHEN the app starts
- THEN the second is skipped with `ai.agent_kits[1].name: duplicate name`

#### Scenario: Repo cannot define one [P6, unit]
- GIVEN a repo file defining a named loadout and no entry in the user file
- WHEN a task names it
- THEN the name is missing and the launch is refused (see agent-loadouts)

#### Scenario: Save as keeps the file [P6, unit]
- GIVEN a config with comments and other keys
- WHEN save as appends `reviewer` after confirmation
- THEN only the new entry is added and every other byte is kept

#### Scenario: Older build ignores the key [P6, manual]
- GIVEN a file with `[[ai.agent_kits]]` and a build without this change
- WHEN it starts
- THEN the notice is `config: unknown key: ai.agent_kits` and nothing else changes
