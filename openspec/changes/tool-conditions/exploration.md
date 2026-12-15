# Exploration: Pre and postconditions with hints on tools (#1067)

Source: the sdd-explore findings (engram `sdd/tool-conditions/explore`, observation 4543), checked against the code at `88af70b7`. All of this is from reading the code; nothing was run. Claims that did not hold are corrected here and listed at the end.

## Answer

Keep `ToolDef` as it is. Put a pure `Hint` type in core and run the checks in the runtime host, where the git verbs already check the repository (option C). Most of the work is giving checks that already exist one shape, plus closing a few real gaps after a commit or a push.

## How a git call runs today

| Step | Where | What happens |
|---|---|---|
| Definition | `src/core/ai/tools/registry.rs:167` | `ToolDef` is `Copy`, pure data: name, description, access, family, args. 38 rows in `src/core/ai/tools/mod.rs:760`. |
| Judge before the ask | `src/runtime/tools/host.rs:1048`, `host/git.rs:172` (`plan`) | Async, reads the repo in the jail. An `Err(String)` becomes the result and no prompt opens. |
| Remote checks | `host/git_remote.rs:429` (`prepare`) | Detached HEAD, dirty tree (pull), protected branch (push), origin URL, ssh and store setup. |
| Ask | `host.rs:1198` | The user answers `y`, or the call is denied. |
| Recheck after `y` | `host/git_remote.rs:541` (`approved`), `host/git.rs:308` (`run`) | The same checks again. URL, branch, host and HEAD must be the ones the user read. |
| Result | `host.rs:552` (`ended`) | `Outcome { text, is_error }` for the model, plus a status and a clipped line for the user's row. |

## Checks that already exist

**Before the call.** They are ad hoc `Result<_, String>` or `&'static str`. Only some start with `refused: ` (`git.rs:73-77`, `git_remote.rs:74-77, 88, 367, 415`). Others have no marker: `DETACHED`, `NO_ORIGIN`, `MANY_ORIGINS`, `CHANGED`, `HEAD_MOVED` (`git_remote.rs:60-79`), `UrlError::reason` (`src/core/ai/tools/git/remote/url.rs:46`) and `GitError::reason` (`src/core/ai/tools/git.rs:88`). Some name a fix and some do not.

**After the call.** They exist too, each with its own text:

| Verb | Check | Where |
|---|---|---|
| `git_commit` | HEAD's tree is the reviewed tree; warns, never undoes | `host/git.rs:770, 817` |
| `git_commit_reauthor` | The same comparison after the amend | `host/git.rs:699` |
| `git_identity_set` | The email is read back | `host/git.rs:405-432` |
| `git_fetch` | `refs/remotes/origin/<branch>` is the fetched commit | `host/git_remote.rs:699-711` |
| `git_pull` | HEAD is the fetched commit | `host/git_remote.rs:874-889` |
| `git_push` | Git's porcelain line says pushed, up to date or rejected | `host/git_remote.rs:1009-1038` |

## Gaps

1. **No common shape.** A model cannot tell "refused, nothing ran" from "it ran, but the result could not be confirmed".
2. **A commit that ends badly may still exist.** A non-zero exit or a timeout is reported as `git failed` (`host/git.rs:751-767`) without looking at HEAD. A `post-commit` hook that hangs past the 120 s limit would give that text for a commit that was made.
3. **A successful commit does not check that HEAD moved.** Only the tree is compared. `git-tools` lists this as a known limit.
4. **Some push endings leave the remote's state unknown.** A timeout (`notice.rs:243`), a missing ref line (`git_remote.rs:1033`) and `TipNotKept` (the push went out; `src/runtime/tools/git/net.rs:227`) are plain errors that a model may answer with a second push.
5. **The step check knows no push.** See below.

## The step check

`src/core/ai/chat/step_check.rs` compares what the answer claims with the tool results of the turn. It reads result text only: the tool loop keeps `outcome.text` and drops `is_error` (`src/runtime/chat/ollama.rs:513-535`).

- `REFUSALS` (line 11) lacks `refused: `. Confirmed.
- Adding that prefix does **not** catch "I pushed it" after a refused push. The check has three steps (`FileWrite`, `TestRun`, `Commit`, lines 40-44), and no push step, tool or claim phrase.
- What the prefix fixes alone is a refused batch: `refused: 1 path changed since the review, nothing was written` (`src/runtime/tools/apply.rs:177`) counts today as a file written.
- `refused()` is shared with the eval scorer (`src/core/ai/eval.rs:12`), so a wider list changes how those runs score.

## Options

| Option | For | Against |
|---|---|---|
| A. `pre`/`post` fn pointers in `ToolDef` | Closest to the issue's sketch | Core would need async and IO; 38 rows change for a few users of it |
| B. A `Tool` trait with the checks as methods | Extensible | Rewrites the dispatch of every tool for the same result |
| **C. Pure `Hint` in core, checks per verb in the host** | Fits the layers; reuses `plan`, `prepare`, `approved` and `run` | Nothing forces a new tool to declare checks |

## Constraints found

- **A push does not move the local `origin/<branch>`** (README, `git_push`; only `git_fetch` does). A postcondition that re-reads that ref would report a failure after every good push.
- **A second `ls-remote` after a push breaks a pinned behavior.** `a_push_lists_the_remote_once` (`host/git_remote_tests.rs:1873`) allows one listing per push.
- **The issue's example does not apply.** `remote_is_ssh: the origin is https` would refuse a valid origin: the `git-remote` spec accepts both https and ssh.

## Corrections to the first findings

| Claim | What the code shows |
|---|---|
| "Postconditions do not exist" | Six verbs have one, in different shapes (table above). |
| The missing `refused: ` prefix is why "I pushed it" is not caught | It is one of two causes: the check also has no push step. |
| `Outcome { text, is_error }` is what the model sees | In the Ollama and llama.cpp loop only the text survives. MCP clients get both. |
| Refusals run in `plan()` before the ask | Most do. The server's default branch, an unshown commit and the recheck refuse after the `y` (`git_remote.rs:939, 949, 1001, 541`). |
| Remote refusals start with `refused: ` | Only some do (see "Checks that already exist"). |
