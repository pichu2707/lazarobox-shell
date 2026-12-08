# Task Worktrees Specification

## Purpose

Each task owns at most one git worktree and branch, created on demand, measured, checked against its PR and cleaned up when done, never at the cost of the user's work. Slices: S2 creation, sizes and disk warning; S5 merge detection; S6 cleanup. Tags: [auto] = `cargo test` (pure rules, fake runners, temp repos); [manual] = real machine.

Terms: "task worktree" = a worktree created for a task. "Base" = the ref the branch starts from and the merge is checked against (default: the repo's default branch ref). "Clean" = no uncommitted changes and no untracked files. "Merged" = all commits of the branch are in the base ref.

## ADDED Requirements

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
- THEN a notice says the repo has no commits yet and nothing is created

### Requirement: Disk warning before creating (S2)
Before creating a task worktree the board MUST show, in a confirmation, how many task worktrees already exist and their total size on disk (for example `3 task worktrees · 41.2 GB`), and MUST create only after the user confirms with an unmodified `y`. With none, it MUST say `0 task worktrees`. The size MUST include build folders (`target/`) and MUST be computed off the UI thread; while it is being computed the confirmation MUST say `calculating…` and MUST still be answerable. A size that cannot be read (permission, vanished folder) MUST be shown as unknown for that worktree, counted in the number, and never block the confirmation. The board only warns: it MUST NOT refuse creation for size, MUST NOT set a shared build directory and MUST NOT remove anything. Any other key cancels with a notice. A held `y` MUST act once.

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
- WHEN `n` or Esc is pressed
- THEN nothing is created and a notice says creation was cancelled

#### Scenario: Warn only [auto]
- GIVEN a total of 500 GB
- WHEN the confirmation is shown
- THEN it still offers `y` and no creation is refused for size

#### Scenario: No shared build folder [auto]
- GIVEN any task worktree creation or agent launch
- WHEN the environment of the launched process is inspected
- THEN `CARGO_TARGET_DIR` is not set by lazarobox

### Requirement: Sizes on the board (S2)
The board MUST show each task worktree's size next to its worktree mark once known. Sizes MUST be computed off the UI thread, MUST NOT follow symlinks outside the worktree, MUST be refreshed when the board opens and after a creation or cleanup, and MUST NOT poll in the background.

#### Scenario: Size shown [auto]
- GIVEN a task worktree of 12 GB
- WHEN the board is rendered after the size job ends
- THEN the task shows its worktree mark and `12 GB`

#### Scenario: Symlink out of the tree [auto]
- GIVEN a symlink inside a worktree to a 50 GB folder elsewhere
- WHEN the size is computed
- THEN the 50 GB are not counted

#### Scenario: No background polling [auto]
- GIVEN the board closed for ten minutes
- WHEN no key is pressed
- THEN no size job and no git or `gh` command runs

### Requirement: Merge detection, read-only (S5)
The merge check MUST run only when the board opens and when the refresh key is pressed, MUST NOT poll in the background, and MUST run off the UI thread. For a task with a branch it MUST first run `gh pr list --head <branch> --state all --json number,state,mergedAt` (read-only). A merged PR MUST move the task to `done`; an open PR MUST move a `todo` or `doing` task to `review` and record the PR number; a closed unmerged PR MUST change nothing and show a notice. Without `gh`, without auth or on a `gh` error, the check MUST fall back to `git merge-base --is-ancestor <branch> <base ref>` on the local refs, MUST NOT fetch, and the board MUST say the result is as of the last fetch. A task already `done` by hand MUST NOT be moved back. A task in `done` for which the check finds no merge MUST stay `done`. The branch MUST be passed as one argument, never through a shell. Task content MUST NOT reach the `gh` arguments except the branch name. A check failure MUST show a notice and leave every task unchanged. A refresh pressed while a check runs MUST show a notice and start no second check. The check MUST NOT write to GitHub or the repo.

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

### Requirement: Cleanup offer on done (S6)
When a task with a worktree becomes `done` (a merged PR found, or a manual move or mark done), the board MUST offer a cleanup confirmation. It MUST show the worktree size, the branch name and the state of the check (clean or not, merged or not, locked, running). It MUST be confirmed with an unmodified `y`; any other key cancels with a notice, the task stays `done` and the worktree stays. The cleanup MUST also be reachable later from the board with a key on a `done` task that still has a worktree. A task with no worktree MUST get no offer. The offer MUST NOT run without the user's confirmation, and several offers at once (several merged tasks found by one check) MUST be asked one at a time, never batched.

#### Scenario: Offer after merge [auto, TestBackend + insta]
- GIVEN a task whose merge was found and whose worktree is clean and merged, 14 GB
- WHEN the offer shows
- THEN it shows `14 GB`, the branch, `clean` and `merged`, and asks to confirm

#### Scenario: Decline keeps everything [auto]
- GIVEN the offer shown
- WHEN `n` is pressed
- THEN the task stays `done`, the worktree and branch are untouched and a notice says so

#### Scenario: Later cleanup key [auto]
- GIVEN a `done` task whose worktree still exists
- WHEN the cleanup key is pressed
- THEN the same confirmation opens

#### Scenario: No worktree no offer [auto]
- GIVEN a task with no worktree
- WHEN it becomes `done`
- THEN no offer shows

#### Scenario: One at a time [auto]
- GIVEN a check that marks three tasks `done`
- WHEN the offers show
- THEN only the first is asked; the next after it is answered

#### Scenario: Cleanup key on a task that is not done [auto]
- GIVEN a `doing` task with a worktree
- WHEN the cleanup key is pressed
- THEN a notice says cleanup is only for `done` tasks and nothing changes

### Requirement: Cleanup safety rules (S6)
Cleanup is a pure port of the rules of `scripts/clean-builds.sh`. It MUST remove a worktree only when ALL hold: the worktree is clean (no uncommitted changes, no untracked files); all its commits are in the base ref (merged); it is not locked; no process runs a binary from inside it; it is not the main checkout, the worktree lazarobox runs from, or the base branch's worktree; and the path is a task worktree recorded for that task. Otherwise it MUST change nothing and the notice MUST list every failed reason (for example `not removed: untracked files, commits not in main`). When all hold, it MUST run `git worktree remove <path>` (without `--force`) and `git branch -d <branch>` (never `-D`); if `git branch -d` refuses, the notice MUST say so and the worktree removal is not undone silently (the state is shown). On success the task's worktree, branch and size MUST be cleared in the store. The task stays `done`. Cleanup MUST NOT delete a build folder on its own, MUST NOT delete a directory by any means other than `git worktree remove`, and MUST NOT run for a path outside the sibling pattern. A missing worktree folder (removed by hand) MUST be treated as already gone and the record cleared with a notice. Checks MUST run off the UI thread. On a non-Linux, non-macOS system where running binaries cannot be read, cleanup MUST be refused with a notice that the check is unavailable.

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

### Requirement: Deleting a task with a worktree (S1, S6)
A task that still has a worktree MUST NOT be deleted. The refusal MUST show a notice saying the worktree must be cleaned up first. After a successful cleanup the delete MUST work. A task whose worktree record exists but whose folder is gone is cleaned up by the already-gone rule first.

#### Scenario: Refused [auto]
- GIVEN a task with a worktree
- WHEN delete is confirmed
- THEN the task stays and a notice says to clean up the worktree first

#### Scenario: Allowed after cleanup [auto]
- GIVEN the same task after a successful cleanup
- WHEN delete is confirmed
- THEN the task is deleted
