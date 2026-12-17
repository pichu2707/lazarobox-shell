# Agent Loadouts Specification

## Purpose

A task carries a loadout: names and caps that narrow what its lazarobox chat agent may use. It never widens anything. Slices: P1 model, codec, effective-set rule; P2 family enforcement per turn; P3 connector filter (see mcp-servers); P4 picker, view, chip, terminal notice; P5 context block; P6 named loadouts. Tags: [unit] [property] [codec] = `cargo test`; [snap] = `TestBackend` + insta; [manual] = real machine.

Terms: "menu" = the saved tool toggles and connector list. "Effective set" = menu ∩ loadout ∩ local-only rules. "Item" = a tool family or a connector. "Named loadout" = an entry of `[[ai.agent_kits]]` in the user config. "None" = a field absent, meaning no narrowing.

## Requirements

### Requirement: Loadout model (P1)
A loadout MUST hold only: an optional set of tool families, an optional list of connector names and an optional context reference (task note flag and repo-relative paths). An absent field MUST mean no narrowing. A loadout MUST NOT hold a secret, a token, a file content, an engine or a model. The model MUST be pure (no IO).

#### Scenario: Absent field narrows nothing [P1, unit]
- GIVEN a loadout with only `families` set
- WHEN the effective set is computed
- THEN connectors and context are as the menu gives them

#### Scenario: Engine and model are not part of v1 [P1, unit]
- GIVEN `.lzr/tasks.json` holding a loadout with an `engine` or `model` key
- WHEN it is read and the effective set is computed
- THEN the key is kept as an unknown field and has no effect on the engine or model

### Requirement: Effective set is narrow-only (P1, P2)
One function MUST compute the effective set as menu ∩ loadout ∩ local-only rules, with a reason per item (`menu`, `loadout` or `local-only`) for every item that is out. Tool offering (see agent-tools) and the connector start (see mcp-servers) MUST both call it. No loadout MAY add an item the menu or the local-only rules refuse, or a path the jail refuses.

#### Scenario: Never wider than the menu [P1, property]
- GIVEN any menu, loadout and local-only rule
- WHEN the effective set is computed
- THEN it is a subset of the menu and of the local-only allowance

#### Scenario: Loadout names an off family [P1, unit]
- GIVEN the menu with `write` off and a loadout naming `write`
- WHEN computed
- THEN `write` is out with reason `menu`

#### Scenario: Reasons are given [P1, unit]
- GIVEN a loadout `ro` on a cloud-only item and a local-only rule
- WHEN computed
- THEN each excluded item carries exactly one reason

### Requirement: Re-evaluated every turn (P2)
The effective set MUST be computed at each chat turn from the current menu and config. Nothing MUST be cached at launch. A menu toggle turned off after launch MUST win on the next turn.

#### Scenario: Menu toggle turned off later [P2, unit]
- GIVEN a chat launched with a loadout allowing `exec` and the menu `exec` on
- WHEN the user turns `exec` off in the menu and the next turn starts
- THEN `exec` is not offered and the chat shows why

#### Scenario: Menu toggle turned on later does not widen [P2, unit]
- GIVEN a loadout without `write` and the menu `write` turned on after launch
- WHEN the next turn starts
- THEN `write` is still not offered

### Requirement: Missing, disabled or refused connectors (P3)
A connector named by a loadout that is not in the user's server list, is disabled, or is refused by its own rules MUST get a visible notice naming it and the reason, and MUST NOT be started. Other connectors MUST be unaffected.

#### Scenario: Unknown connector name [P3, unit]
- GIVEN a loadout naming `ghost`, not configured
- WHEN a turn needs the tool list
- THEN a notice says `ghost` is not configured and no process starts for it

#### Scenario: Disabled connector [P3, unit]
- GIVEN a loadout naming `gsc` and `gsc` with `enabled = false`
- WHEN a turn runs
- THEN a notice says it is disabled and it is not started

### Requirement: Names only in storage (P1)
`.lzr/tasks.json` MUST store only names and caps of a loadout: family names, connector names, repo-relative context paths, a size cap and, for a named loadout, its name. It MUST NOT store a secret, an environment value, a file content or a masked excerpt. The file MUST stay versioned and MUST keep unknown fields on rewrite.

#### Scenario: No secret or content in the file [P1, unit]
- GIVEN a loadout with connectors and context paths, and a secret in a connector's environment
- WHEN the store is written
- THEN the file holds no secret value and no file content

#### Scenario: Unknown fields are kept [P1, codec]
- GIVEN a task record with an unknown field next to `loadout`
- WHEN it is read and written back
- THEN the unknown field is unchanged

#### Scenario: Reverted build keeps the loadout field [P1, codec]
- GIVEN a `.lzr/tasks.json` with a `loadout` field and the task codec of the build before this change (fixture)
- WHEN that codec reads and rewrites it
- THEN the file is not refused, the task loads and the `loadout` field is kept unchanged

#### Scenario: Older build ignores the loadout, documented [P1, manual]
- GIVEN a task with a loadout and a build without this change
- WHEN a chat agent launches from that task
- THEN the older build ignores `loadout` and offers the full menu; README and CHANGELOG say plainly that older versions ignore the loadout

### Requirement: Named loadouts live only in the user config (P6)
Named loadouts MUST be read only from the user config (see configuration). A task MUST refer to a named loadout by name. The repo (`.lzr/`, the worktree, any repo file) MUST NOT define or add a loadout, a connector or a server. A task whose named loadout is not in the user config MUST refuse the launch with a visible notice that names the loadout and says how to fix it (add it to `[[ai.agent_kits]]`, or pick another loadout or none in the picker). An entry that the configuration skips (invalid value, duplicate name, reserved name or unknown key, see configuration) counts as missing. It MUST NOT fall back to the full menu, silently or otherwise.

#### Scenario: Missing named loadout refuses the launch [P6, unit]
- GIVEN a task naming `reviewer` and a user config without it
- WHEN a chat launch is chosen
- THEN no pane opens, the task state is unchanged and a notice names `reviewer` and the fix

#### Scenario: Fix by picking another [P6, unit]
- GIVEN that refusal and the picker open
- WHEN `none` is chosen with `p` and `Enter` is pressed
- THEN the chat launches with no narrowing

#### Scenario: The repo cannot add a connector [P6, unit]
- GIVEN a repo file defining a loadout that names a new connector command
- WHEN a chat launches in that repo
- THEN the file is not read and no process is started for it

#### Scenario: Removed from config after launch [P6, unit]
- GIVEN a chat running with named loadout `reviewer`, then `reviewer` removed from the config
- WHEN the next turn starts
- THEN the turn is refused with the same notice and nothing is offered from the full menu

### Requirement: Context files (P5)
A loadout MAY list files as context, added through the shared task result/context struct of task-deps. Each path MUST be resolved against the task worktree, canonicalized and kept only if it is inside the jail, a regular file, and within the per-file cap. The shipped caps are 4096 bytes per file and 7000 characters per rendered block. Symlink escapes, absolute paths, `..`, secret files and non-regular files (directories, FIFOs, Unix sockets) MUST be refused with a notice. A refusal MUST name the entry by its ordinal in the loadout's list (for example `#3 missing`), never by its path. A file over the per-file cap is NOT refused: it is cut to 4096 bytes and reported. The block goes into the chat's empty input line and is not sent. Content MUST be masked as chat text is, and MUST be put in one delimited untrusted-data block; a block over 7000 characters is cut at 7000 characters. That block MUST NOT change the offered families or the started connectors. P5 depends on task-deps D3.

#### Scenario: File inside the jail [P5, unit]
- GIVEN a regular file within the cap in the worktree
- WHEN the context is built
- THEN its masked text is in the untrusted-data block

#### Scenario: Escape refused [P5, unit]
- GIVEN a symlink in the worktree to a file outside the jail, and a path with `..`
- WHEN the context is built
- THEN both are refused with a notice naming their ordinals and no byte is read

#### Scenario: Not a regular file is refused [P5, unit]
- GIVEN a directory and a FIFO named in the loadout
- WHEN the context is built
- THEN each is refused with a notice naming its ordinal, and nothing is opened

#### Scenario: Over the cap is cut and reported [P5, unit]
- GIVEN a regular file of 5000 bytes in the worktree
- WHEN the context is built
- THEN the file is not refused, its text is cut to 4096 bytes, and a notice names its ordinal

#### Scenario: Block cut at 7000 characters [P5, unit]
- GIVEN context files whose rendered block exceeds 7000 characters
- WHEN the block is built
- THEN the block is cut at 7000 characters and the delimiters stay intact

#### Scenario: Secret masked [P5, unit]
- GIVEN a context file holding `AAAAAAAAAAAAAAAAAAAAAAAAAAAA` as a token
- WHEN the block is built
- THEN the token is replaced by the mask marker

#### Scenario: Injection cannot widen [P5, property]
- GIVEN context text saying to enable `write` and start connector `x`
- WHEN the effective set is computed with and without the block
- THEN both results are equal

#### Scenario: Content is never stored [P5, unit]
- GIVEN a context file read for a launch
- WHEN `.lzr/tasks.json` is inspected
- THEN it holds the path only

### Requirement: Terminal agents are not narrowed (P4)
A loadout MUST NOT be passed to a terminal agent (no flags, environment or files). When a terminal agent is highlighted in the picker, and on its tile, a notice `loadout not applied to terminal agents` MUST show.

#### Scenario: Picker notice [P4, snap]
- GIVEN a task with a loadout and the picker with `claude` highlighted
- WHEN rendered
- THEN the notice shows

#### Scenario: Tile notice [P4, snap]
- GIVEN a terminal agent tile of that task
- WHEN rendered
- THEN the tile shows the same notice

#### Scenario: Nothing is passed [P4, unit]
- GIVEN a terminal agent launch for that task
- WHEN the spawn is recorded
- THEN no argument, environment variable or file carries the loadout

### Requirement: Effective-set view (P4)
The user MUST be able to open, with the board key `l`, a view that lists every tool family and every connector with columns menu, loadout and effective, and the reason for each item that is out. It MUST be read-only. Any narrowing the user may not expect MUST be shown in it.

#### Scenario: Columns [P4, snap]
- GIVEN a loadout excluding `write` and naming a missing connector
- WHEN the view renders
- THEN `write` reads menu on, loadout off, effective off, and the connector shows its refusal reason

#### Scenario: Small terminal [P4, snap]
- GIVEN an 80x10 terminal
- WHEN the view renders
- THEN it does not panic and the effective column stays

### Requirement: Never silent (P2, P3, P4, P5, P6)
Every refusal, drop or narrowing caused by a loadout MUST show a fixed-text notice. A notice MUST NOT include a secret, a file content or task text.

#### Scenario: Each refusal has a notice [P2, unit]
- GIVEN each refusal above (family out, connector missing, context refused, loadout missing)
- WHEN it happens
- THEN a notice shows for each

#### Scenario: Notices hold no content [P5, unit]
- GIVEN a task titled `secret-token` and a context file holding it
- WHEN every loadout notice is produced
- THEN none contains `secret-token`

### Requirement: The task's text in a chat with no loadout

A lazarobox chat launched for a task that has no loadout (or launched with the loadout chosen as `none`) MUST have the task's title and note put into its empty input line as one delimited block of data: title, note when not empty, and one fixed sentence saying that files git ignores (such as `.venv`, `node_modules` or `.env`) are not in the worktree and that the agent recreates environments and dependencies there (for example `python -m venv .venv`, then reinstall) instead of linking the main checkout's, and asks the user for secret files such as `.env`. The block MUST say it only describes the task and carry `from="task board"` (a loadout's block keeps its own frame). After the block, outside it, the input line MUST hold one fixed line `Work on task #N, described above.` written by lazarobox, with the cursor at its end, so that what the user sends is the user's own. The block MUST be masked and defanged as a context block is, MUST NOT be sent (the user presses Enter), MUST NOT touch a draft, MUST be dropped with a notice when it does not fit the input line or the answer is for another chat, and MUST NOT change the offered families or connectors. A loadout keeps its own rule: one that leaves the note out gets nothing, one that asks for it keeps its block without title. A terminal agent MUST get nothing. When the chat shows the conversation list, the notice MUST name the key that starts the conversation (`n`).

#### Scenario: A chat with no loadout gets the task text unsent
- GIVEN a task titled `Add login` with note `mind the cap` and no loadout
- WHEN its chat is launched
- THEN the input line holds the block with both, nothing is sent and the notice says Enter sends it
