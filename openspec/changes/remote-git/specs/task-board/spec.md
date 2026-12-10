# Delta for Task Board

Slice tag: S5.

## ADDED Requirements

### Requirement: Remote git asks are shown, never answered, on a tile
A tile whose agent has a pending `git_fetch`, `git_pull` or `git_push` ask MUST show it as waiting with a sanitized summary (tool, redacted host, branch). The tile MUST NOT answer it: `y`, `n` and the tile input line MUST leave it pending, write nothing and show a notice that the ask is answered in the chat. A refused key MUST NOT fail silently.

#### Scenario: Tile y refused [S5, auto]
- GIVEN a tile with a pending `git_push` ask
- WHEN `y` is pressed on the tile
- THEN the ask stays pending, nothing runs and a notice says to answer in the chat

#### Scenario: Tile line cannot answer [S5, auto]
- GIVEN the same tile
- WHEN `y` is typed and sent in the tile input line
- THEN it is not taken as an approval and the ask stays pending

#### Scenario: Same rule as the panel [S5, auto]
- GIVEN the same ask visible on a tile and in the overview panel
- WHEN `y` is pressed in each
- THEN both refuse and show the full-view notice
