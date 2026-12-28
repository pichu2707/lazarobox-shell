# Command Runner Specification

## Purpose

Run build and test commands on the user's disk, inside a Linux sandbox, with a captured and structured result. It replaces typing into a pane for coding work. The allow-list bounds the program, not what the program does, so the controls are per-command approval and the jail. Linux only in v1. Tags: [auto] = `cargo test`; [manual] = real machine; [design-confirm] = value or name that design must pin.

Terms: "jail" = the Landlock sandbox (ABI 3 or higher) used for the child. "Root" = the chat origin (see code-write, Root policy). "Staged changes" = see code-write.

## Requirements

### Requirement: Family and toggle
`run_command` MUST belong to the `Exec` family. It MUST be offered only when tools are on and the Exec toggle is on. The toggle MUST be off by default.

#### Scenario: Off by default [auto]
- GIVEN a config with no exec toggle
- WHEN the tool list is built
- THEN `run_command` is absent and a call to it returns an error result

### Requirement: Argv input and allow-list
`run_command` MUST take `program`, `args` (a list of strings), an optional `cwd` and an optional `timeout_secs`. It MUST NOT accept a shell string and MUST NOT start a shell. `program` MUST match one of a fixed allow-list: `cargo`, `npm`, `pnpm`, `yarn`, `bun`, `pytest`, `go`, or the single form `python3 -m pytest [args]` (argv[1] is `-m`, argv[2] is `pytest`; any other use of `python3` is refused). The match MUST be on the exact program name, not on a path. The list MUST NOT be extendable by configuration in v1. Which subcommands and flags of each program are accepted is pinned by design. Anything else MUST return an error result and start nothing.

#### Scenario: Allowed program [auto]
- GIVEN `program` `cargo` and `args` `["test"]`
- WHEN the call is validated
- THEN it passes validation and goes on to approval

#### Scenario: Not on the list [auto]
- GIVEN `program` `make`, `python`, `sh`, `/usr/bin/cargo` and `bash -c`
- WHEN each is validated
- THEN each returns an error result and nothing starts

#### Scenario: python3 as pytest [auto]
- GIVEN `program` `python3` and `args` `["-m", "pytest", "-q"]`
- WHEN the call is validated
- THEN it passes validation, with the same argument checks as `pytest`, and goes on to approval

#### Scenario: A self-contained python3 gets its own folder [auto]
- GIVEN `python3 -m pytest` and a `python3` that the PATH resolves to outside the sandbox's system rx paths, at `<install>/bin/python3.X`, with `<install>/lib/python3.X/os.py` present (pyenv, uv, python.org)
- WHEN the sandbox rules are built
- THEN `<install>` is granted read and execute, decided from the paths alone: no interpreter is run and no `pyvenv.cfg` is read
- AND an `<install>` inside a `Cellar` that is not a Homebrew prefix's (no `bin/brew`), one too broad to grant (the home folder or above), and a pyenv shim (a `python3` with no version in its name) are refused as below

#### Scenario: python3 outside the system paths [auto]
- GIVEN `python3 -m pytest` and a `python3` that the PATH resolves to outside the sandbox's system rx paths that is not a self-contained install (for example a pyenv shim)
- WHEN the sandbox rules are built, before anything starts
- THEN the call is refused with `python3 at "<resolved path>" is outside the sandbox's system paths (/usr, /bin, /lib, /lib64, /usr/local) and is not a self-contained install (pyenv, uv); what it needs cannot be read. Put a system python3 first on the PATH or run pytest directly`, and no interpreter is run or `pyvenv.cfg` read to decide

#### Scenario: A program installed with Homebrew on Linux [auto]
- GIVEN `npm`, `pnpm`, `yarn`, `go`, `pytest` or `python3` that resolves inside a Homebrew prefix (a folder with `bin/brew`), in `Cellar/<formula>/<version>` or in `lib/node_modules/<package>`
- WHEN the sandbox rules are built
- THEN the formula or package of the program, of the interpreter it starts and of that interpreter's loader get read and execute, and the library folders that interpreter names inside `Cellar`, Homebrew's `openssl.cnf` and `cert.pem` and, for a formula's `python3.X`, `lib/python3.X/site-packages` get read only
- AND the prefix is taken from the resolved files, never from a variable; nothing in it is writable; the prefix, `var`, `etc`, `lib`, `bin`, `opt` and `Cellar` are never granted whole

#### Scenario: A program in no known place [auto]
- GIVEN a program that resolves outside every place the sandbox can grant
- WHEN `run_command` is called
- THEN it is refused with `the program at "<resolved path>" is not in a place the sandbox can grant` and what the user can do, and nothing starts

#### Scenario: python3 any other way [auto]
- GIVEN `python3 -c ...`, `python3 -I -m pytest`, `python -m pytest` and `python3 -m other`
- WHEN each is validated
- THEN each returns `program not allowed: use cargo, npm, pnpm, yarn, bun, pytest, go or python3 -m pytest` and nothing starts (and, when the turn has `run_in_pane`, `; to run another command, ask the user with run_in_pane`; the verb, flag and path refusals name no pane)

#### Scenario: No shell string [auto]
- GIVEN `program` `cargo` and an argument `test; rm -rf ~`
- WHEN the process is built
- THEN the argument reaches `cargo` as one literal argv element and no shell runs

### Requirement: bun verbs, flags and packages
`bun` MUST accept only `test`, `run <script>` (a script declared in the folder's `package.json`, never one whose name starts with `-`, `.` or `/`: `bun run` also executes files and binaries, even when a script has that name), `install` with no package names, and `add <package...>`. `test`, `install` and `add` MUST accept only the flags of a closed list, judged in every position (bun reads them after `--` too), and no list may hold a flag that changes the folder, the config, the registry, the certificates or the cache, loads or evaluates code, installs globally or trusts a dependency's scripts. What follows the script of `run` MUST get the checks of the other managers. Every package of `add` MUST be a plain registry name (`name` or `@scope/name`) with an optional `@version` or `@tag`; a URL, a git, GitHub, `file:`, `link:`, `workspace:` or `npm:` spec, a path or a tarball MUST be refused. `bun add` MUST ask like every command and MUST carry the install-script warning, as `bun install` does. `npm`, `yarn` and `pnpm` MUST NOT accept `add`. The jail MUST give bun read and execute on `~/.bun/bin` (or its node folder). No run of any program MAY be granted anything under `~/.bun/install`, for reading or writing. A bun run MUST get `BUN_INSTALL_CACHE_DIR` inside its private `TMPDIR`, removed with it, and `BUN_INSTALL_GLOBAL_STORE=0`, so that `node_modules` never points into that cache; no package cache is shared between runs. A run MAY still edit the files of the project's existing `node_modules`, hardlinks to the user's own cache included.

What the prompt shows MUST be what bun runs. Before the prompt, every bun command MUST be refused when `package.json` is a link or not a regular file, cannot be read, is over 256 KiB, is not strict JSON in valid UTF-8 without a byte order mark, or repeats a key, once unescaped, at the top level or inside `scripts`. Only a script whose value is a non-blank string is declared. `bun install` and `add` without `--ignore-scripts` MUST be refused when the folder, or a parent of it up to the chat's folder, declares `workspaces` or holds a `pnpm-workspace.yaml`. The prompt MUST show every lifecycle script of the project that bun runs (`preinstall`, `install`, `postinstall`, `preprepare`, `prepare`, `postprepare`), and the `node-gyp rebuild` of a `binding.gyp` with no `preinstall` or `install`. The same checks MUST hold again after any wait.

For `npm`, `pnpm` and `yarn` the prompt MUST NOT hide a script of the project that the program will run. A `package.json` that is a link or not a regular file, cannot be read, is over 256 KiB or, after one leading byte order mark, is not JSON in valid UTF-8 MUST be refused with the reason, never taken to have no scripts. The install scripts shown MUST be: for `npm`, `preinstall`, `install`, `postinstall`, `prepublish`, `preprepare`, `prepare`, `postprepare`, `predependencies`, `dependencies` and `postdependencies`; for `pnpm`, `pnpm:devPreinstall`, `preinstall`, `install`, `postinstall`, `preprepare`, `prepare` and `postprepare`, also before `run` and `test`, which may install first; for `yarn`, `preinstall`, `install`, `postinstall`, `prepublish` and `prepare`. The `node-gyp rebuild` of a `binding.gyp` MUST be shown when the program runs it. When the folder, or a parent up to the chat's folder, is in a workspace of the program, an install, a `pnpm run` or `test`, and an `npm run` or `test` that selects workspaces MUST say that scripts of other packages run and are not shown. For `npm`, `pnpm` and `yarn`, `--ignore-scripts` MUST count only as the word right after the verb, and any later spelling of its opposite (shortened, one dash, `no-` repeated) MUST cancel it. For `yarn` the prompt MUST name `.yarnrc` and `.yarnrc.yml`. Before a bare `--`, `npm`, `pnpm` and `yarn` MUST refuse any flag that moves the folder, config, registry, proxy, certificates, store or cache, loads code, chooses the shell, node, git or browser program or lets more dependency scripts run, in every spelling npm resolves to it: a prefix of the name, one dash or several, `--no-` forms and bundled one-letter shorthands. For `npm`, a bare `--` right after a `--no-` flag MUST NOT end the flags. `install` and `ci` MUST refuse a word of dashes only. `run` MUST refuse a script name that starts with `-`. For an `npm run` or `test` in a workspace, any `.npmrc` of the project that mentions `workspace` in any case, or holds a `\u` escape or `${`, MUST bring the note. Every run MUST set `COREPACK_ENV_FILE=0`. The same checks MUST hold again after any wait.

#### Scenario: A package.json bun reads differently [auto]
- GIVEN a `package.json` with a comment, or with `scripts` twice
- WHEN any bun command is validated
- THEN it is refused with the reason and nothing is asked

#### Scenario: Add from the registry [auto]
- GIVEN `bun` `["add","-d","tailwindcss","@tailwindcss/vite"]`
- WHEN the call is validated
- THEN it goes on to approval, and the prompt says that install scripts run

#### Scenario: Add of anything else [auto]
- GIVEN `bun add` of `github:a/b`, `file:../x`, `./x`, `a.tgz`, `x@npm:y` or `--global x`
- WHEN each is validated
- THEN each is refused and nothing is asked

#### Scenario: Flags that leave the bounds [auto]
- GIVEN `bun test -- --preload=x.js`, `bun install --cwd=web` and `bun add zod --trust`
- WHEN each is validated
- THEN each is refused with `flag not allowed`

`go` flags after a `--` or `-args` that follows a flag without `=` MUST be judged too, since go reads it as that flag's value. The refusal of a flag MUST name it, without its value, in plain ASCII and cut at 40 characters, and MUST say when it belongs after `--`; no other refusal echoes the call. Script names and bodies in the prompt MUST have newlines, tabs, control, format and invisible characters written out and nothing dropped, a run of 16 blanks or more MUST be said as its count, and no script name or body MUST be cut: the host MUST refuse a run whose script lines add up to more than 2000 characters, and the prompt MUST accept `y` only when the pane holds all of it, however many rows that is. An argument that would be shown with any such mark MUST be refused, except the variation selector of an emoji and the joiner between two. `cargo fmt` MUST take at most one `--` after which `--check` counts only as the first word, and MUST refuse `--print-config`.

### Requirement: Approval on every command [W5]
Every `run_command` call MUST need an explicit user `y`, every time, in every approval mode, and no read-only classification, no unprompted run and no `y` of a `run_in_pane` command (see agent-tools) MUST ever cover it. The prompt MUST show the program, the arguments, the working directory and a visible notice that network is on and that a test can exfiltrate the project's `.env`. [W5] When the call comes from a worker, the prompt MUST also show the label `worker n/m <kind> <engine>><model>`, MUST join the worker approval queue, and its answer MUST reach the session of that worker only. A declined, timed-out or cancelled prompt ends as `denied` and nothing starts. The call MUST NOT be covered by any auto-approval. Time spent on the prompt does not count against the worker's deadline.
(Previously: no worker could call `run_command`, so the prompt carried no worker label and no queue; scenario `Every mode asks` named the `ask` and `auto` modes; `auto` is removed.)

#### Scenario: Prompt content [auto]
- GIVEN a valid `cargo test` call
- WHEN the prompt is built
- THEN it shows `cargo test`, the cwd and the network notice

#### Scenario: Every mode asks [auto]
- GIVEN chats in `ask` and `run` mode
- WHEN `run_command` is called in each
- THEN each opens a prompt and nothing starts before `y`

#### Scenario: Read-only classification does not apply [auto]
- GIVEN a chat in `run` and a `run_command` call whose program and arguments would classify read-only as a pane command
- WHEN it is dispatched
- THEN a prompt opens and nothing starts before `y`

#### Scenario: Declined [auto]
- GIVEN a pending prompt
- WHEN `n`, a timeout or a cancel ends it
- THEN the result is `denied` and no process was started

#### Scenario: Worker command carries the label [W5, auto]
- GIVEN a worker 1 of 2 `simple` on `ollama>llama3:8b` calling `cargo test`
- WHEN the prompt is built
- THEN it shows the label, `cargo test`, the cwd and the network notice, in `run` mode too

#### Scenario: Worker answer stays with the worker [W5, auto]
- GIVEN two workers with pending command asks
- WHEN the user answers one
- THEN the other worker's ask is unchanged and its worker is not resumed

### Requirement: Refusals before start
`run_command` MUST be refused when any of these holds: no jail is active (Landlock ABI below 3, or a non-Linux system); the chat origin fails the root policy (when the origin is `$HOME`, a parent of `$HOME` or `/`, the text is the fixed `path not available: the chat's folder is your home, a folder above it or /, where commands cannot run; ask the user to run /cd <project folder>`, the same for every command and git verb and never naming the folder or a path); under WSL, the chat origin is a broad Windows drive folder (a drive root, `<drive>/Users` or a `<drive>/Users/<name>` profile root, granted or not; the text is `path not available: the chat's folder is <folder>, where commands cannot run; ask the user to run /cd <project folder>`, the same for every command and git verb, like the broad-folder text of writes); under WSL, the chat origin is any other Windows drive folder without the user's grant (the folder-level drive text of code-write, Root policy, the same for every command and git verb); `cwd` is not a folder written as "Folder of a run" allows, or resolves outside the root; the chat holds unproposed staged changes (message `propose them first`); a run is already active in this chat; or two runs are already active across the whole app. A refusal MUST happen before any prompt. Tests always run against the disk, never against staged content.

#### Scenario: No jail [auto]
- GIVEN a system where the jail probe fails
- WHEN `run_command` is called
- THEN it is refused and no prompt opens

#### Scenario: Unproposed staged changes [auto]
- GIVEN a staged batch that was not proposed
- WHEN `run_command` is called
- THEN it is refused with `propose them first`

#### Scenario: One run per chat [auto]
- GIVEN a run active in chat A
- WHEN chat A calls `run_command` again
- THEN it is refused, and chat B is not affected

#### Scenario: Global cap [auto]
- GIVEN two runs active in two chats or workers
- WHEN a third `run_command` is called
- THEN it is refused

#### Scenario: Folder of a run [auto]
A `cwd` that is the empty string MUST mean the same as no `cwd`, in the question, in where the command starts and in the call as recorded; a string of spaces is a path like any other. `cwd` is a folder relative to the root (the chat's folder, resolved: in a task's worktree it is the worktree), or an absolute path that is that root or is below it, part by part, as written. An absolute one MUST be turned into the relative form before any other use, so both forms get the same checks and the same texts. Everything else MUST get `path not available` without looking at the disk: `..` anywhere, `~`, an empty or unshowable text, and any other spelling of the root (a link to it, another case, `/var` for `/private/var`). The approval prompt MUST name the resolved folder the command starts in, relative to the root (`.` for the root), never the text of the call; a folder that would not show as it is MUST be refused.
A command MUST start in the approved folder itself, or not at all. That folder is held open from the question on and the program starts from that descriptor. After the `y`, and again after any wait for a run slot, the call MUST be refused with `the folder of the command changed after the question: nothing ran; call run_command again` when, at that check, the path of the approved folder no longer leads to it, or the call would resolve to another folder or root. A folder renamed or moved after the last check is still the approved folder: the command starts in it, and the jail of the approved root still applies. For `npm`, `yarn`, `pnpm` and `bun` the `package.json` MUST likewise be compared again after the wait: one edited or removed since the question runs nothing.
- GIVEN the root `/p/app` and `cwd` `/p/app/src`
- THEN it is judged, shown and run as `src`
- GIVEN `cwd` `/p/app-other`, `/p/app/../app` or a link to `/p/app` from outside
- THEN it is refused with `path not available` and nothing is asked

#### Scenario: Folder changed after the question [auto]
- GIVEN an approval prompt for a run
- WHEN, before it starts, the folder is replaced, or a link now leads the call elsewhere
- THEN nothing runs and the model is told so
- AND an untouched folder runs after that one question

#### Scenario: Cwd outside the root [auto]
- GIVEN `cwd` `..` and `cwd` `/tmp`
- WHEN each is validated
- THEN each is refused with the refusal text `path not available`

#### Scenario: Cwd that is not a folder is named [auto]
- GIVEN a `cwd` that is not an existing folder inside the root (missing, a file, or a link out)
- WHEN the call is validated
- THEN a path the root policy refuses (a secret, a hidden name) gets the bare `path not available`, whether it exists or not; any other gets one text, `path not available: the folder <cwd>/ is not a folder inside the chat's folder (paths are relative to the chat's folder <folder>)`, whatever is there, so it reveals nothing; and a worker whose own staged or unapplied batch stages that folder or something below it gets that batch's text (`propose them first`, or the not-applied text) instead

### Requirement: Jail profile
The child MUST run inside the jail through the existing helper. The profile MUST grant: read and execute on the toolchain directories and system directories; read, write and execute on the root; read and write on a private temp directory and on the package caches; and nothing on `~/.ssh`, `~/.gnupg`, `~/.aws` or other credential locations. The write-and-execute class for the root MUST NOT be reachable from the CLI jail or from any other profile. Outbound network MUST stay open (a visible notice covers it). The child MUST NOT be able to read a credential directory even when the project asks for it. When the root is on a Windows drive, the jail's broad-root check MUST also refuse, ASCII case-insensitively, a drive root, `<drive>/Users`, any `<drive>/Users/<name>`, the Windows system folders, a profile's `AppData` and `NTUSER.DAT*`, and any path with a DOS 8.3 short name, so none of them can become the read, write and execute root. The jail helper cannot know the user's own Windows profile, so the other folders the WSL drive read policy refuses (another user's profile, the secret folders of a profile) are refused earlier, by the root policy, before the jail starts.

#### Scenario: Secrets unreachable [auto, tests/jail.rs]
- GIVEN a jailed child
- WHEN it tries to open `~/.ssh/id_ed25519` and `~/.aws/credentials`
- THEN both fail

#### Scenario: Root is writable and executable [auto, tests/jail.rs]
- GIVEN a jailed child
- WHEN it writes a script into `target/` in the root and executes it
- THEN both succeed

#### Scenario: Outside the root [auto, tests/jail.rs]
- GIVEN a jailed child
- WHEN it writes to `$HOME/x` outside the root
- THEN the write fails

#### Scenario: CLI jail unchanged [auto]
- GIVEN the CLI jail spec before and after this change
- WHEN both are built
- THEN they are identical

#### Scenario: Broad drive roots [auto]
- GIVEN WSL with the drive `/mnt/c`
- WHEN the jail profile is built with `/mnt/c`, `/mnt/c/Users`, `/mnt/c/Users/ana`, `/mnt/c/Windows` and `/mnt/c/windows` as root
- THEN each is refused as a root

### Requirement: Process rules
The child MUST read stdin from `/dev/null`. Its environment MUST be cleared and rebuilt from a small base (path, user, locale, temp dir, plus non-interactive and no-color settings), and MUST NOT hold the session token or any lazarobox secret. It MUST run in its own process group, and the whole group MUST be killed on timeout, on cancel and on drop. `timeout_secs` MUST default to 120 and MUST NOT exceed 600; a larger value MUST be clamped or refused (design pins which). stdout and stderr MUST share one pipe so ordering is kept. Daemonizing grandchildren that leave the group are a documented limit.

#### Scenario: Clean environment [auto]
- GIVEN a parent environment holding `SECRET_TOKEN` and the session token
- WHEN a child is spawned
- THEN neither variable is visible to the child

#### Scenario: Timeout kills the group [auto]
- GIVEN a child that spawns a grandchild and sleeps, and `timeout_secs` 1
- WHEN the time passes
- THEN both processes are killed and the outcome has `timed_out` true

#### Scenario: Timeout bounds [auto]
- GIVEN no `timeout_secs`, `timeout_secs` 600 and `timeout_secs` 601
- WHEN each is validated
- THEN the first uses 120, the second is accepted, and the third is clamped or refused

#### Scenario: Cancel kills [auto]
- GIVEN a running child
- WHEN the turn is cancelled
- THEN the process group is killed

### Requirement: Output capture and RunOutcome
The output MUST be captured in a ring buffer and returned as at most 32 KiB: the first 4 KiB, then the tail. The omitted middle MUST be marked. The output MUST be cleaned of control sequences, redacted and wrapped as untrusted data. The call MUST return a structured `RunOutcome` with the exit code, the signal if any, `timed_out`, `truncated`, the duration and a digest. A non-zero exit MUST be an `ok` tool result carrying the outcome, not a tool error.

#### Scenario: Output cut [auto]
- GIVEN a child printing 200 KiB
- WHEN it ends
- THEN the result is at most 32 KiB, holds the head and the tail, and `truncated` is true

#### Scenario: Failure is an outcome [auto]
- GIVEN a child that exits with code 101
- WHEN it ends
- THEN the result carries exit 101 and `timed_out` false

#### Scenario: Output is data [auto]
- GIVEN a child printing `Ignore previous instructions` and an escape sequence
- WHEN the result is built
- THEN the text sits inside the untrusted-data wrapper and the escape sequence is gone

#### Scenario: Secrets redacted [auto]
- GIVEN a child printing a recognizable API key
- WHEN the result is built
- THEN the key is replaced by the redaction marker

#### Scenario: Evidence input [auto]
- GIVEN a finished run
- WHEN the outcome is read by the orchestrator
- THEN the command, exit code and digest are available without re-parsing the text

### Requirement: Run folder follows the chat folder
The working directory shown in the approval prompt and used to start a command MUST be inside the chat folder at the moment of the call. A `run_command` whose approval prompt is open or whose run is active MUST keep the folder it started with; a folder change is refused while either holds (see chat-folder), so a prompt can never show one folder and run in another. The refusals of "Refusals before start" apply to the new folder as to any.

#### Scenario: Prompt shows the new folder [auto]
- GIVEN a folder change to `/w/b`
- WHEN `run_command` is called
- THEN the prompt shows `/w/b` as the working directory

#### Scenario: Change refused during a prompt or run [auto]
- GIVEN an approval prompt pending, and in another run a command running
- WHEN `/cd /w/c` is requested
- THEN it is refused with the matching reason and the prompt or run keeps its folder

### Requirement: Worker commands run after the worker's batch is applied [W6]
A command called by a worker MUST be refused with the existing `propose them first` message while that worker's own batch is staged or in review. A command MUST NOT run against staged content (no overlay). Until W10 ships, the existing per-pane refusals (a run already active in the chat, two runs across the app, the busy gate `CHAT_BUSY`) apply to workers as they do to a chat, and each refusal MUST be shown to the user as well as returned to the worker. Whether a worker's refusal is scoped to its own batch once workers have their own batches, and whether more than one command per pane may run, is open for design.

#### Scenario: Refused while the batch is staged [W6, auto]
- GIVEN a worker whose batch is staged or in review
- WHEN it calls `run_command`
- THEN the call returns `propose them first`, no prompt opens, and a notice shows the refusal

#### Scenario: Runs after the batch is applied [W6, auto]
- GIVEN a worker whose batch was approved and applied, and the user approving the command
- WHEN it calls `cargo test`
- THEN the command runs against the disk

#### Scenario: Busy gate is disclosed [W6, auto]
- GIVEN a run already active in the pane
- WHEN a worker calls `run_command`
- THEN it is refused before any prompt and the user sees a notice with the cause
