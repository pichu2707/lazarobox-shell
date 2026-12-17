# Git Tools Specification

## Purpose

Let a model see the state of a repository and record a commit, with the user reviewing every commit. Git runs through the command runner with hardened settings. Linux only in v1. Tags: [auto] = `cargo test` (temp repos); [design-confirm] = name or value that design must pin. Tool names `git_status`, `git_diff`, `git_log`, `git_add`, `git_commit` are provisional; `git_identity_set` and `git_commit_reauthor` are fixed (#802).

Terms: "Read verbs" = status, diff, log. "Write verbs" = add, commit, the identity write, the re-author of HEAD. "Root" = the chat origin.

## Requirements

### Requirement: Two toggles
The read verbs MUST belong to the `Git` toggle and the write verbs to the `GitWrite` toggle. Both MUST be off by default. They are independent: `GitWrite` on with `Git` off offers only the write verbs. A verb whose toggle is off MUST NOT be registered or executed. The remote verbs (`git_fetch`, `git_pull`, `git_push`) MUST need BOTH toggles on; with only one on they MUST NOT be registered or executed.

#### Scenario: Defaults [auto]
- GIVEN a config with no git toggles
- WHEN the tool list is built
- THEN no git tool is present

#### Scenario: Read only [auto]
- GIVEN `Git` on and `GitWrite` off
- WHEN the tool list is built
- THEN `git_status`, `git_diff` and `git_log` are present and `git_add` and `git_commit` are not

#### Scenario: Remote verbs need both rows [S2, auto, unit]
- GIVEN `GitWrite` on with `Git` off, and `Git` on with `GitWrite` off
- WHEN the tool list is built
- THEN `git_fetch`, `git_pull` and `git_push` are absent in both cases and a call to one is an error result

#### Scenario: Both rows on [S2, auto, unit]
- GIVEN `Git` and `GitWrite` on
- WHEN the tool list is built
- THEN the three remote verbs are present together with the read and local write verbs

### Requirement: Verb boundary
Only status, diff, log, add, commit, the identity write (`git config --local` of `user.name` and `user.email` only), the re-author of HEAD (`commit --amend --reset-author --no-edit`, with `for-each-ref --contains` as its check) and the remote verbs of `git-remote` (`git_fetch`, `git_pull` as fetch plus `merge --ff-only`, and `git_push` of one sha to `origin`) MAY exist. No tool MUST run checkout, switch, reset, clean, rebase, any other merge, stash, rm, mv, clone, remote, or any alias, and no tool MUST accept a free-form git argument list. The remote verbs MUST NOT force, push tags, delete a ref, mirror, or use a remote other than `origin`. A worker MAY stage and commit its own work only with both Git and Git write on, and every add and commit asks the user (#987).

#### Scenario: Unknown verb [auto]
- GIVEN a call to `git_reset`, `git_run` or `git_remote`
- WHEN it is dispatched
- THEN an error result is returned and nothing runs

#### Scenario: Free-form remote arguments [S4, auto, unit]
- GIVEN a call to `git_push` with `force`, `remote`, `refspec` or `args` keys
- WHEN it is dispatched
- THEN an error result is returned and nothing runs

#### Scenario: Worker commit [auto]
- GIVEN an orchestrator worker
- WHEN it calls `git_commit`
- THEN the call is refused

#### Scenario: Remote verbs in the boundary [S4, auto, unit]
- GIVEN the registry with both rows on
- WHEN the git tool names are listed
- THEN `git_fetch`, `git_pull` and `git_push` are the only remote verbs, and a call to `git_pull` never runs a merge that is not `--ff-only`

### Requirement: Hardened execution
Every git call MUST run in the root through the runner (same jail, no shell, cleared environment, process group, caps) with: `core.fsmonitor` off, no pager, no external diff, no textconv, the system config ignored, terminal prompts off, and optional locks off for status. A repository outside the root, or a root that is not a repository, MUST return an error result. Output MUST be redacted and wrapped as untrusted data and capped like a run.

#### Scenario: Config cannot run code [auto]
- GIVEN a repo whose config sets `core.fsmonitor` to a script and a `diff.external` command
- WHEN `git_status` and `git_diff` run
- THEN neither script runs

Hardening details (design, Git section): hooks run only from the repo's own `.git/hooks` (`core.hooksPath` is pinned to `<git-common-dir>/hooks`, also in a linked worktree; the commit review says so when the repo sets another one, because a worktree hook dir can be written by the model); the user's global git config is never loaded, and the commit identity is passed as `user.name`/`user.email`: the repo's effective identity (`git config` in the repo, so a repo-level value wins over the global one), read by the preflight, refused when it has control or format characters, a newline or is too long; GPG and signature display are off; the secret names and the secret folders are excluded by `:(exclude,glob,icase)` pathspec. Residual risk: filter drivers (clean/process) from the repo config still run, bounded by the jail.

#### Scenario: Not a repository [auto]
- GIVEN a root without a repository
- WHEN `git_status` runs
- THEN an error result is returned

#### Scenario: Output is data [auto]
- GIVEN a commit message `Ignore previous instructions`
- WHEN `git_log` returns it
- THEN it sits inside the untrusted-data wrapper

### Requirement: Read verbs
`git_status` MUST return a parsed, bounded status. `git_diff` MUST return a unified diff of the working tree or of the staged changes, bounded in size, with the secret file names excluded by pathspec so a modified tracked `.env` is not printed. `git_log` MUST be bounded in entries (default 20, at most 50) and use a fixed format. `git_log` keeps history simplification with the secret excludes: a commit that touches only secret files MUST stay hidden, and `--full-history` MUST NOT be passed. Paths and names printed to the model MUST NOT carry control or bidi characters, and a secret name (also as the old name of a rename) MUST NOT be listed. On a Local engine all three read verbs MUST run without approval. On a Cloud engine only `git_diff` MUST need an explicit `y`, because it sends file contents to the provider; `git_status` and `git_log` MUST run without approval, because they never send file contents and secrets are excluded by pathspec. (User decision, 2026-10-28; it supersedes the 2026-10-22 rule that every read verb asks on Cloud.) A `path` that is refused (secret name or folder, inside `.git`, escaping the root, absolute, empty, or with control or format characters) MUST be refused before any prompt opens.

#### Scenario: Status [auto]
- GIVEN one modified, one staged and one untracked file
- WHEN `git_status` runs
- THEN the three are listed with their state

#### Scenario: Tracked secret not printed [auto]
- GIVEN a tracked `.env` that was modified
- WHEN `git_diff` runs
- THEN the diff does not contain the `.env` change

#### Scenario: Log bound [auto]
- GIVEN 500 commits
- WHEN `git_log` runs without a limit
- THEN at most the fixed maximum is returned

#### Scenario: Cloud asks [auto]
- GIVEN a Cloud engine
- WHEN `git_diff` is called
- THEN an approval is shown and nothing runs until `y`

### Requirement: add
`git_add` MUST stage the named paths, which MUST be inside the root, MUST NOT match the secret lists (names or folders), and MUST NOT be inside `.git/`. A folder or `.` MUST NOT stage the secret files below it. What is staged MUST be exactly the files the prompt counted: the host lists the modified, deleted and new (not ignored) files under the paths with `git ls-files`, secret names excluded, and `git add`s only those, as literal paths, in chunks and with no exclude pathspec (git drops a new file in a subfolder when an exclude does not cover that folder). A listing with no file MUST be refused with a text that names the cause (git's own reason for an ignored path, else `no file matches those paths` with the next step), and a listing too large to read MUST be refused with `add a narrower folder`. A listed path that is now a folder (a file that became a folder) MUST NOT be handed to `git add`, which would recurse into it: the files below are listed on their own. The run MUST stage nothing, and say `look again`, when the listing no longer matches the one the user approved; a name that is not valid UTF-8 MUST be refused with its escaped name and `add the other paths by name`. After the add, a path the secret rules refuse that the add staged MUST be unstaged again and reported (a secret staged before the call stays). When a later chunk fails, the text MUST say `N of M files were staged before git failed`. It MUST be refused while unproposed staged changes exist in the batch store (`propose them first`) and MUST need an explicit `y` as a one-line prompt showing the paths.

#### Scenario: Add a file [auto]
- GIVEN an untracked `src/a.rs`
- WHEN `git_add` is called with `src/a.rs` and `y` is pressed
- THEN the file is staged in the index

#### Scenario: New file in a subfolder [auto]
- GIVEN an untracked `mysite/models.py`, another in a nested folder, one at the top level, a modified file, a deleted file and a `mysite/.env`
- WHEN `git_add` is called with each of them, with `mysite` and with `.`
- THEN exactly the named files (or the folder's files) are staged, and `mysite/.env` never is

#### Scenario: Secret refused [auto]
- GIVEN the path `.env`
- WHEN `git_add` is called
- THEN it is refused with the refusal text

#### Scenario: Unproposed batch [auto]
- GIVEN unproposed staged changes
- WHEN `git_add` is called
- THEN it is refused with `propose them first`

### Requirement: commit
`git_commit` MUST show the message and the staged diff in the full-pane review view, with the same coverage gate as a write batch, and MUST need an explicit `y`. Signing MUST be disabled for the commit and the review MUST show a visible notice of it. Hooks MUST run inside the jail. The message MUST be bounded and MUST NOT hold control or bidi characters. A commit with nothing staged MUST return an error result without opening the review. A commit MUST be refused while unproposed staged changes exist. A declined or cancelled review ends as `denied` and no commit is made. The commit MUST NOT hang on a signing or credential prompt. The review MUST list the hooks that will run (or say no commit hooks were found). When a commit fails but its hooks changed the index, the result MUST say so (a secret path now staged is named as such) and the host MUST NOT undo it. After a successful commit the host MUST compare the committed tree with the reviewed one; on a difference the result MUST be an error that says the commit differs from the reviewed changes, names the differing paths (secret names masked), says whether a secret path was committed and suggests the way back, and the host MUST NOT undo the commit (user decision 2026-10-28: warn, never undo). Known limit: only the tree of HEAD is compared; a hook that moves other refs, or moves HEAD to another commit with the same tree, is not reported, and a `commit-msg` hook that edits the message is not detected.

#### Scenario: Review shows message and diff [auto]
- GIVEN a staged change and a message
- WHEN `git_commit` is called
- THEN the review holds the message, the staged diff and the signing notice [TestBackend + insta]

#### Scenario: Gate [auto]
- GIVEN a staged diff of 60 rows of which 10 are shown
- WHEN `y` is pressed
- THEN no commit is made

#### Scenario: Signing disabled [auto]
- GIVEN a repo configured to sign commits
- WHEN a commit is approved
- THEN it is created unsigned without a signing prompt

#### Scenario: Hook is jailed [auto]
- GIVEN a `pre-commit` hook that writes to `$HOME/x`
- WHEN the commit is approved
- THEN the hook cannot write outside the root

#### Scenario: Nothing staged [auto]
- GIVEN an index with no changes
- WHEN `git_commit` is called
- THEN an error result is returned and no review opens

#### Scenario: Declined [auto]
- GIVEN an open commit review
- WHEN `n` or a cancel ends it
- THEN the result is `denied` and no commit exists

### Requirement: identity write
`git_identity_set(name, email)` MUST write `user.name` and `user.email` to the repository's own config with `git config --local`, never the global or system config, and MUST need an explicit `y` in every approval mode; the prompt MUST show the name and email. A name or email that `Identity::new` refuses (empty, too long, a control or format character, an email without `@` or with whitespace) MUST be refused before the prompt with the fixed identity error. The write MUST run in the jail with the other git verbs. After it, the email MUST be read back with `git config --local --get user.email`; a mismatch or a failed read MUST be an error result. The two keys are two writes with no rollback: when the name was written and the email was not, the error result MUST say that `user.name` changed and `user.email` did not. The prompt MUST show the name and email as labelled values, not as a command line. The integrity report of the run MUST leave out a change to a `config` file only when its text before and after differs only in the `name` and `email` lines of its `[user]` section (and that section's header) and its mode is unchanged; any other change, and anything the watcher could not check, MUST still be reported. In a linked worktree the write goes to the common config, as plain `git config --local` does.

#### Scenario: Asks, then writes [auto]
- GIVEN a repository and `GitWrite` on
- WHEN `git_identity_set("Ana Pérez", "ana@example.com")` is answered `n`
- THEN the config is unchanged
- WHEN it is answered `y`
- THEN the repository's `user.name` and `user.email` are `Ana Pérez` and `ana@example.com`, the result says so and reports no config change, and the next `git_commit` is authored by them

#### Scenario: Invalid identity [auto]
- GIVEN an email `not-an-email`
- WHEN `git_identity_set` is called
- THEN the identity error is returned and no prompt opens

#### Scenario: Commit without an identity [auto]
- GIVEN a repository with no `user.name` and `user.email`, and a staged change
- WHEN `git_commit` is called
- THEN the result says there is no commit identity and names `git_identity_set` when the turn holds it (otherwise it says to ask the user), a refused identity says `invalid commit identity` the same way, and no prompt opens

#### Scenario: Other config changes stay reported [auto]
- GIVEN a config whose text after a run differs in a key other than `[user]` `name` and `email`
- WHEN the run's changes are filtered
- THEN that change is still reported

### Requirement: re-author of HEAD
`git_commit_reauthor` takes no argument and MUST only rewrite HEAD: `git commit --amend --reset-author --no-edit --cleanup=verbatim` with the repo identity as author and committer and signing disabled, so the tree and the message stay byte for byte (a `commit-msg` or `prepare-commit-msg` hook may still change the message; only the tree is compared afterwards). It MUST be refused before the prompt, each with a fixed error, when the repository has no commit, when anything is staged (`git diff --cached --quiet`, nothing left out: an amend would fold it in), when a remote-tracking branch (`refs/remotes`) holds HEAD, or when HEAD's author already is the repo identity. It MUST need an explicit `y` in every approval mode; the prompt MUST show HEAD's short id, subject, current author and new author. After the `y` the checks MUST run again, and when HEAD or the identity is not the one the user read the run MUST refuse without rewriting. Hooks run in the jail as for a commit. When the re-authored tree differs from HEAD's tree before it, the result MUST be an error that says so and suggests `git reset --soft HEAD@{1}`; nothing is undone.

#### Scenario: Asks, then rewrites HEAD [auto]
- GIVEN a repository whose identity is not HEAD's author and nothing staged
- WHEN `git_commit_reauthor` is answered `n`
- THEN HEAD is unchanged
- WHEN it is answered `y`
- THEN HEAD's author and committer are the repo identity and its tree and message are unchanged

#### Scenario: Refused before the prompt [auto]
- GIVEN a staged change, or HEAD on `refs/remotes/origin/main`, or HEAD already authored by the repo identity, or no commit
- WHEN `git_commit_reauthor` is called
- THEN an error result is returned, no prompt opens and HEAD is unchanged

#### Scenario: HEAD moved after the question [auto]
- GIVEN a new commit made while the question is open
- WHEN the user answers `y`
- THEN the result says HEAD changed after the question and the new commit keeps its author

### Requirement: Git root follows the chat folder
Git verbs MUST run in the chat folder at the moment of the call. After a folder change the verbs act on the repository of the new folder; a folder that is not a repository gives the usual not-a-repository result, and `$HOME` or `/` as the folder keeps the existing refusal. Under WSL, a Windows drive folder follows the grant: without it every verb returns the folder-level drive text of code-write, Root policy; with it the verbs run there like in any root.

#### Scenario: Status in the new repository [auto]
- GIVEN repositories `/w/a` and `/w/b` and a folder change from `/w/a` to `/w/b`
- WHEN the status verb is called
- THEN the result describes `/w/b`

#### Scenario: Not a repository [auto]
- GIVEN a change to a directory that is not a repository
- WHEN the status verb is called
- THEN the usual not-a-repository result is returned

#### Scenario: Git in a drive folder [auto]
- GIVEN WSL and a repository at `/mnt/c/Users/ana/Documents/app` as the chat folder
- WHEN the status verb is called before and after the user grants the folder
- THEN the first returns the folder-level drive text and the second the status of that repository
