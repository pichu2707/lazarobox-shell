# Delta for Task Worktrees

## Base of this delta

This delta targets `openspec/specs/task-worktrees/spec.md`. The launch question of agent-launch takes the place of the separate confirmation; the key that only creates the worktree keeps its own.

## MODIFIED Requirements

### Requirement: Worktree and branch creation (S2)
A task worktree MUST be created on the first agent launch for the task, or by an explicit start key on the board, with `git worktree add -b task/<id>-<slug> <path> <base>`. The path MUST be a sibling of the repo root, `../<repo>-task-<id>-<slug>`, and MUST NOT be inside the repo and MUST NOT be under `/tmp` (the jail refuses it). `<slug>` MUST be derived from the title: lowercase ASCII letters, digits and `-`, other runs collapsed to one `-`, at most 40 characters, `task` if nothing remains; it MUST never contain `/`, `..`, a leading `-` or whitespace. The task MUST record branch, worktree and base once created. Creation MUST NOT run when the task already has a worktree (the existing one is used). Creation MUST run off the UI thread; the board MUST show a pending state and stay responsive. A failure (path exists, branch exists, not a git repo, git missing, detached or unborn base, git error) MUST show a notice with a fixed reason, MUST leave the task unchanged and MUST NOT leave a half-recorded worktree. lazarobox MUST NOT run `git push`, `git fetch` or `git checkout` on the main checkout.

#### Scenario: Create sibling worktree [auto]
- GIVEN a repo `/home/u/app`, a task 7 titled `Fix Login Bug`
- WHEN the worktree is created
- THEN the branch is `task/7-fix-login-bug`, the path is `/home/u/app-task-7-fix-login-bug` and the task records both and its base

#### Scenario: Slug is safe [auto]
- GIVEN titles `../../etc`, `  `, `Ünï/cødé -x` and a 200-character title
- WHEN slugs are derived
- THEN each slug is only `[a-z0-9-]`, at most 40 characters, with no `..`, `/` or leading `-`, and `task` when empty

#### Scenario: Never inside the repo or under /tmp [auto]
- GIVEN a repo whose parent is `/tmp/x`
- WHEN the path is resolved
- THEN creation is refused with a notice that task worktrees cannot live under `/tmp`, and nothing is created

#### Scenario: Path or branch exists [auto]
- GIVEN the target path already exists, or the branch name exists
- WHEN creation runs
- THEN a notice gives the reason, nothing is changed and the task has no worktree recorded

#### Scenario: Reuse [auto]
- GIVEN a task with a worktree
- WHEN another agent is launched for it
- THEN no `git worktree add` runs and the recorded worktree is used

#### Scenario: Off-thread [auto]
- GIVEN a slow creation
- WHEN the board is redrawn while it runs
- THEN the board draws a pending state and keys still act

#### Scenario: Linked worktree origin [auto]
- GIVEN lazarobox opened inside a task worktree and the board used there to start another task
- WHEN the new worktree is created
- THEN its path is a sibling of the main checkout, not of the current worktree

#### Scenario: Created from a repo with no commits [auto]
- GIVEN a repo with an unborn base
- WHEN creation runs
- THEN a notice says the repo has no commits yet and to make a first commit, and nothing is created

#### Scenario: A repo with no commits is said before the worktree question [auto]
- GIVEN a task with no worktree
- WHEN `s` is pressed
- THEN git is asked off the UI thread whether `HEAD` exists, the notice reads `tasks: checking the repo for a first commit` meanwhile, and the worktree question opens only when the answer says there is a commit or cannot tell (no repo, git missing or late)
- AND with no commit the notice reads `tasks: the repo has no commits yet; make a first commit`, no question opens and nothing is created
- AND only the answer of the last ask of that board counts: an older one, or one of another board, is dropped; an answer that finds the user in another question says `try again` and opens nothing
- AND a launch does not ask first: its own creation finds it, with the same notice, and no agent opens
- AND the check of the creation still runs, since the repo can change in between

### Requirement: Disk warning before creating (S2)
Before creating a task worktree the board MUST show, in a confirmation, how many task worktrees already exist and their total size on disk (for example `3 task worktrees · 41.2 GB`), and MUST create only after the user confirms with an unmodified `y`. With none, it MUST say `0 task worktrees`. The size MUST include build folders (`target/`) and MUST be computed off the UI thread; while it is being computed the confirmation MUST say `calculating…` and MUST still be answerable. A size that cannot be read (permission, vanished folder) MUST be shown as unknown for that worktree, counted in the number, and never block the confirmation. The board only warns: it MUST NOT refuse creation for size, MUST NOT set a shared build directory and MUST NOT remove anything. When an agent launch creates the worktree, the launch question (see agent-launch) is this confirmation and its keys apply; with the key that only creates the worktree, any other key cancels with a notice. A held `y` MUST act once.

#### Scenario: Count and size shown [auto, TestBackend + insta]
- GIVEN three task worktrees of 10, 15 and 16.2 GB
- WHEN a fourth is requested
- THEN the confirmation shows `3 task worktrees` and `41.2 GB` before anything is created

#### Scenario: Zero worktrees [auto]
- GIVEN no task worktree
- WHEN the first is requested
- THEN the confirmation says `0 task worktrees`

#### Scenario: Calculating [auto]
- GIVEN the size job still running
- WHEN the confirmation is shown and `y` pressed
- THEN the confirmation said `calculating…` and creation proceeds

#### Scenario: Unreadable size [auto]
- GIVEN one worktree whose size cannot be read
- WHEN the confirmation is shown
- THEN that worktree counts in the number, its size shows as unknown, and the total covers the readable ones

#### Scenario: Cancel [auto]
- GIVEN the confirmation shown
- WHEN Esc is pressed, or `n` on the question of the key that only creates the worktree
- THEN nothing is created and a notice says creation was cancelled

#### Scenario: Warn only [auto]
- GIVEN a total of 500 GB
- WHEN the confirmation is shown
- THEN it still offers `y` and no creation is refused for size

#### Scenario: No shared build folder [auto]
- GIVEN any task worktree creation or agent launch
- WHEN the environment of the launched process is inspected
- THEN `CARGO_TARGET_DIR` is not set by lazarobox

### Requirement: Stacked worktree creation is opt-in (D5)
When a task has a blocker that has a recorded branch, the creation confirmation (see Disk warning before creating) MUST offer, as a second key `f` beside `y`, to base the new worktree on that blocker's branch instead of the repo base; `y` creates from the repo base as today, and with several such open blockers nothing is offered (owner design decision 14: one open blocker with a `task/` branch). Without the choice, creation MUST be exactly as today. With it, creation MUST run `git worktree add -b task/<id>-<slug> <path> <blocker-branch>` with the same sibling path and slug rules, and the task MUST record that branch as its `base`. The offer MUST be made on every creation and MUST NOT be remembered or add a config key. It MUST NOT be offered when no blocker has a branch. A blocker branch that no longer exists MUST refuse creation with a fixed notice and change nothing. Choosing stacked MUST NOT run `git push`, `git fetch` or `git checkout`, and only an unmodified `y` or `f` that is not a held key creates; any other key cancels. In the launch question `f` MUST only switch the base, which the question shows, and `y` creates from the base shown.

#### Scenario: Default is the repo base [D5 · auto, integration with tempdir repos]
- GIVEN task 7 waiting on task 5 that has branch `task/5-api`
- WHEN the creation is confirmed without choosing stacked
- THEN `task/7-...` starts from the repo base and `base` is the repo base

#### Scenario: Stacked from the blocker branch [D5 · auto, integration with tempdir repos]
- GIVEN the same tasks and stacked chosen
- WHEN the creation is confirmed
- THEN the new branch starts at `task/5-api`'s tip and 7 records `base` = `task/5-api`

#### Scenario: Offer shown, `y` keeps the default [D5 · auto, app test]
- GIVEN the creation confirmation for 7, opened with the key that only creates the worktree
- WHEN rendered
- THEN it shows `y creates, f creates it from #5's branch` after the count and size, and `y` creates from the repo base

#### Scenario: Not offered without a blocker branch [D5 · auto, app test]
- GIVEN a task whose blockers have no branch, and a task with no blockers
- WHEN each creation confirmation shows
- THEN neither offers the stacked choice

#### Scenario: Offered again every time [D5 · auto, app test]
- GIVEN `f` pressed once for task 7
- WHEN task 8 with the same blocker is created
- THEN `y` still creates from the repo base and `f` is offered again

#### Scenario: Vanished blocker branch [D5 · auto, integration with tempdir repos]
- GIVEN stacked chosen and the blocker branch deleted
- WHEN creation runs
- THEN a notice gives a fixed reason, nothing is created and the task has no worktree recorded

#### Scenario: No forbidden commands [D5 · auto, unit]
- GIVEN stacked creation
- WHEN the commands it runs are listed
- THEN none is `push`, `fetch` or `checkout`

#### Scenario: In the launch question [D5 · auto, app test]
- GIVEN the launch question for 7, with 5 as its only blocker and a branch on 5
- WHEN `f` and `y` are pressed, and in another run `f`, `f` and `y`
- THEN the first creates from `task/5-api`'s tip and the second from the repo base, and `f` alone creates nothing
