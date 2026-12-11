# Delta for Task Worktrees

Slice D5 (opt-in stacked worktrees, last in the chain). Tags: `[D5 · kind]` for new scenarios, with kind = `auto, unit`, `auto, app test`, `auto, insta`, `auto, integration with tempdir repos`, `manual`; scenarios copied unchanged keep their `[auto]` tag. "Repo base" = the repo's default branch ref the merge verdict and cleanup use. "Stacked" = a task whose worktree branch was created from another task's branch (its recorded `base` is that branch).

## ADDED Requirements

### Requirement: Stacked worktree creation is opt-in (D5)
When a task has a blocker that has a recorded branch, the creation confirmation (see Disk warning before creating) MUST offer, as a second key `f` beside `y`, to base the new worktree on that blocker's branch instead of the repo base; `y` creates from the repo base as today, and with several such open blockers nothing is offered (owner design decision 14: one open blocker with a `task/` branch). Without the choice, creation MUST be exactly as today. With it, creation MUST run `git worktree add -b task/<id>-<slug> <path> <blocker-branch>` with the same sibling path and slug rules, and the task MUST record that branch as its `base`. The offer MUST be made on every creation and MUST NOT be remembered or add a config key. It MUST NOT be offered when no blocker has a branch. A blocker branch that no longer exists MUST refuse creation with a fixed notice and change nothing. Choosing stacked MUST NOT run `git push`, `git fetch` or `git checkout`, and only an unmodified `y` or `f` that is not a held key creates; any other key cancels.

#### Scenario: Default is the repo base [D5 · auto, integration with tempdir repos]
- GIVEN task 7 waiting on task 5 that has branch `task/5-api`
- WHEN the creation is confirmed without choosing stacked
- THEN `task/7-...` starts from the repo base and `base` is the repo base

#### Scenario: Stacked from the blocker branch [D5 · auto, integration with tempdir repos]
- GIVEN the same tasks and stacked chosen
- WHEN the creation is confirmed
- THEN the new branch starts at `task/5-api`'s tip and 7 records `base` = `task/5-api`

#### Scenario: Offer shown, `y` keeps the default [D5 · auto, app test]
- GIVEN the creation confirmation for 7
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

### Requirement: A recorded base must be the repo base or a task branch (D5)
`base_ok` MUST accept a task's recorded `base` only when it is the repo base ref, or the recorded `branch` of another task in the store (never the task's own). Any other value (for example a hand-edited path or an arbitrary ref) MUST be refused by the merge check, the facts reader and cleanup with a fixed notice, changing nothing. Stored tasks without a stacked base stay valid.

#### Scenario: Another task's branch is accepted [D5 · auto, unit]
- GIVEN task 7 with `base` = `task/5-api`, the branch of task 5
- WHEN `base_ok` runs
- THEN it accepts

#### Scenario: Repo base accepted [D5 · auto, unit]
- GIVEN a task whose `base` is the repo base
- WHEN `base_ok` runs
- THEN it accepts

#### Scenario: Own branch or unknown ref refused [D5 · auto, unit]
- GIVEN a task whose `base` is its own branch, and another whose `base` is `../../etc`
- WHEN `base_ok` runs
- THEN both are refused and a cleanup of either changes nothing

## MODIFIED Requirements

### Requirement: Merge detection, read-only (S6)
The merge check MUST run only when the board opens and when the refresh key is pressed, MUST NOT poll in the background, and MUST run off the UI thread. For a task with a branch it MUST first run `gh pr list --head <branch> --state all --json number,state,mergedAt,baseRefName` (read-only). A merged PR MUST move the task to `done` only when the PR's base is the repo base; a PR merged into any other branch (for example a blocker's branch in a stacked chain) MUST NOT move the task, MUST show a notice that it was merged into another branch and not the base, and MUST leave the state as it was. An open PR MUST move a `todo` or `doing` task to `review` and record the PR number; a closed unmerged PR MUST change nothing about the task state and show a notice, and the dependents of that task MUST show `waiting on #N (closed)` until the edge is removed or the task reaches `done` (see task-dependencies). Without `gh`, without auth or on a `gh` error, the check MUST fall back to `git merge-base --is-ancestor <branch> <repo base ref>` on the local refs, never against another task's branch, MUST NOT fetch, and the board MUST say the result is as of the last fetch. A task already `done` by hand MUST NOT be moved back. A task in `done` for which the check finds no merge MUST stay `done`. The branch MUST be passed as one argument, never through a shell. Task content MUST NOT reach the `gh` arguments except the branch name. A check failure MUST show a notice and leave every task unchanged. A refresh pressed while a check runs MUST show a notice and start no second check. The check MUST NOT write to GitHub or the repo.
(Previously: a merged PR moved the task to `done` whatever its base; the JSON fields had no `baseRefName`; the closed case did not mention dependents; the fallback used the task's base.)

#### Scenario: Merged PR moves to done [auto]
- GIVEN a `review` task whose branch has a merged PR in the `gh` output
- WHEN the board opens
- THEN the task is `done` and the cleanup offer is made (see below)

#### Scenario: Open PR moves to review [auto]
- GIVEN a `doing` task whose branch has an open PR
- WHEN the refresh key is pressed
- THEN the task is `review` and the PR number is recorded

#### Scenario: Closed unmerged PR [auto]
- GIVEN a task whose PR was closed without merging
- WHEN the check runs
- THEN the task state is unchanged and a notice says the PR was closed unmerged

#### Scenario: Fallback without gh [auto]
- GIVEN `gh` not on `PATH` and a branch that is an ancestor of the base ref
- WHEN the check runs
- THEN the task becomes `done`, no network call is made and the board says `as of last fetch`

#### Scenario: Fallback on auth failure [auto]
- GIVEN `gh` exits with an authentication error
- WHEN the check runs
- THEN the git fallback runs and the as-of-last-fetch label shows

#### Scenario: Squash merge without gh [auto]
- GIVEN a branch squash-merged remotely and `gh` unavailable
- WHEN the fallback runs
- THEN the branch is not an ancestor, the task is not moved and no claim of merged is made

#### Scenario: Manual done is kept [auto]
- GIVEN a task moved to `done` by hand and an open PR on its branch
- WHEN the check runs
- THEN the task stays `done`

#### Scenario: Runs only on open and refresh [auto]
- GIVEN the board open for ten minutes with no key
- WHEN commands run is counted
- THEN only the open-time check ran

#### Scenario: Refresh while running [auto]
- GIVEN a check running
- WHEN the refresh key is pressed
- THEN a notice says a check is already running and no second check starts

#### Scenario: Check failure [auto]
- GIVEN both `gh` and git fail
- WHEN the check runs
- THEN a notice says the merge state could not be read and every task is unchanged

#### Scenario: Branch is never shell-interpreted [auto]
- GIVEN a stored branch `task/1-x; rm -rf ~`
- WHEN the check runs
- THEN it is passed as a single argument or refused, and no other command runs

#### Scenario: Read-only commands only [auto]
- GIVEN the merge check
- WHEN the commands it can run are listed
- THEN each is `gh pr list`, `git merge-base --is-ancestor` or another read-only git query

#### Scenario: PR merged into the repo base [D5 · auto, unit]
- GIVEN a stacked task whose PR is merged with `baseRefName` equal to the repo base
- WHEN the verdict is computed
- THEN the task is `done`

#### Scenario: PR merged into the blocker branch [D5 · auto, unit]
- GIVEN a stacked task whose PR is merged with `baseRefName` = `task/5-api`
- WHEN the verdict is computed
- THEN the task is not moved, the notice says it was merged into another branch, and no cleanup offer is made

#### Scenario: Fallback ignores a stacked base [D5 · auto, integration with tempdir repos]
- GIVEN a stacked task whose branch is an ancestor of `task/5-api` but not of the repo base, and `gh` unavailable
- WHEN the fallback runs
- THEN the task is not moved

#### Scenario: Closed blocker shows on dependents [D5 · auto, app test]
- GIVEN 5's PR closed unmerged and 7 waiting on 5
- WHEN the check finishes
- THEN 7 shows `waiting on #5 (closed)`

### Requirement: Cleanup safety rules (S7)
Cleanup is a pure port of the rules of `scripts/clean-builds.sh`. It MUST remove a worktree only when ALL hold: the worktree is clean (no uncommitted changes, no untracked files); all its commits are in the repo base ref (merged), whatever its recorded base; it is not locked; no process runs a binary from inside it; it is not the main checkout, the worktree lazarobox runs from, or the base branch's worktree; no other task's worktree or branch is still built on its branch (a stacked dependent whose recorded `base` is this branch and that still has a worktree or branch); its recorded base passes `base_ok`; and the path is a task worktree recorded for that task. Otherwise it MUST change nothing and the notice MUST list every failed reason (for example `not removed: untracked files, commits not in main, tasks built on it: #7`; this reason is `Reason::Dependents`). When all hold, it MUST run `git worktree remove <path>` (without `--force`) and `git branch -d <branch>` (never `-D`); if `git branch -d` refuses, the notice MUST say so and the worktree removal is not undone silently (the state is shown). On success the task's worktree, branch and size MUST be cleared in the store. The task stays `done`. Cleanup MUST NOT delete a build folder on its own, MUST NOT delete a directory by any means other than `git worktree remove`, and MUST NOT run for a path outside the sibling pattern. A missing worktree folder (removed by hand) MUST be treated as already gone and the record cleared with a notice. Checks MUST run off the UI thread. On a non-Linux, non-macOS system where running binaries cannot be read, cleanup MUST be refused with a notice that the check is unavailable.
(Previously: no `Reason::Dependents` and no `base_ok`; "merged" was against the task's base.)

#### Scenario: Clean merged worktree is removed [auto]
- GIVEN a clean, merged, unlocked worktree of a `done` task with no process in it
- WHEN cleanup is confirmed
- THEN `git worktree remove` and `git branch -d` run, the worktree and branch are gone and the task record is cleared

#### Scenario: Dirty [auto]
- GIVEN a worktree with a modified tracked file
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice lists `uncommitted changes`

#### Scenario: Untracked files [auto]
- GIVEN a worktree with an untracked file
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice lists `untracked files`

#### Scenario: Unmerged [auto]
- GIVEN a worktree with a commit not in the base ref (for example a squash-merged branch)
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice lists `commits not in the base branch`

#### Scenario: Locked [auto]
- GIVEN a locked worktree
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice lists `locked`

#### Scenario: Running process [auto]
- GIVEN a process running a binary from `target/release/` inside the worktree
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice names the running state, not task content

#### Scenario: A live agent of the task [auto]
- GIVEN a live agent whose cwd is the worktree
- WHEN cleanup is confirmed
- THEN nothing is removed and the notice lists `an agent is running there`

#### Scenario: All reasons listed [auto]
- GIVEN a dirty and unmerged and locked worktree
- WHEN cleanup is confirmed
- THEN the notice lists all three reasons

#### Scenario: Never the main checkout or current worktree [auto]
- GIVEN a task whose recorded worktree is the main checkout, or the worktree lazarobox runs from
- WHEN cleanup is confirmed
- THEN it is refused with a notice and nothing is removed

#### Scenario: Path outside the pattern [auto]
- GIVEN a store edited by hand so a task points at `/home/u`
- WHEN cleanup is confirmed
- THEN it is refused with a notice and nothing is removed

#### Scenario: Branch -d refuses [auto]
- GIVEN `git branch -d` refuses as not fully merged
- WHEN cleanup runs
- THEN no `-D` is used, a notice says the branch was kept, and the task record shows the branch still exists

#### Scenario: Already gone [auto]
- GIVEN a recorded worktree whose folder no longer exists
- WHEN cleanup is confirmed
- THEN the record is cleared and a notice says the worktree was already gone

#### Scenario: Build folders untouched alone [auto]
- GIVEN cleanup refused for a dirty worktree
- WHEN the filesystem is compared before and after
- THEN nothing changed, including `target/`

#### Scenario: Blocker with a stacked dependent is refused [D5 · auto, integration with tempdir repos]
- GIVEN done task 5 (clean, merged) whose branch is the `base` of task 7 that still has a worktree
- WHEN cleanup of 5 is confirmed
- THEN nothing is removed and the notice lists `tasks built on it: #7`

#### Scenario: Allowed after the dependent is cleaned [D5 · auto, integration with tempdir repos]
- GIVEN the same tasks after 7's worktree and branch are cleaned up
- WHEN cleanup of 5 is confirmed
- THEN it proceeds as for any clean merged worktree

#### Scenario: Dependents reason joins the others [D5 · auto, unit]
- GIVEN 5 dirty and with a stacked dependent
- WHEN cleanup is confirmed
- THEN the notice lists `uncommitted changes` and `tasks built on it: #7`

#### Scenario: Unstacked dependent does not count [D5 · auto, unit]
- GIVEN task 7 waiting on 5 but based on the repo base
- WHEN cleanup of 5 is confirmed
- THEN no dependents reason is listed

#### Scenario: Stacked task needs the repo base [D5 · auto, integration with tempdir repos]
- GIVEN stacked 7 whose commits are in `task/5-api` but not in the repo base
- WHEN cleanup of 7 is confirmed
- THEN nothing is removed and the notice lists `commits not in the base branch`

#### Scenario: Bad base refused [D5 · auto, unit]
- GIVEN a task whose recorded base is `../../etc`
- WHEN cleanup is confirmed
- THEN it is refused with a fixed notice and nothing is removed
