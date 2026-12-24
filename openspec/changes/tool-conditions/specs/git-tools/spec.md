# Delta for Git Tools

## Base of this delta

This delta targets `openspec/specs/git-tools/spec.md` as it stands on main at 88af70b7. The MODIFIED block is a full copy of the requirement "commit" (lines 118-149). Only these differ: HEAD is read before and after the commit, also when git ended badly, timed out or could not be reaped (the sentences from "The host MUST read the id of HEAD" to "its commit is a success"), the tree comparison is also judged when HEAD moved but git ended badly, and the "Known limit" sentence states the limits of the proof that the commit at HEAD is the approved one. The scenarios of the base are kept; scenarios are added at the end. The hint markers come from the new `tool-conditions` capability. Slice tag: [S3].

## MODIFIED Requirements

### Requirement: commit
`git_commit` MUST show the message and the staged diff in the full-pane review view, with the same coverage gate as a write batch, and MUST need an explicit `y`. Signing MUST be disabled for the commit and the review MUST show a visible notice of it. Hooks MUST run inside the jail. The message MUST be bounded and MUST NOT hold control or bidi characters. A commit with nothing staged MUST return an error result without opening the review. A commit MUST be refused while unproposed staged changes exist. A declined or cancelled review ends as `denied` and no commit is made. The commit MUST NOT hang on a signing or credential prompt. The review MUST list the hooks that will run (or say no commit hooks were found). When a commit fails but its hooks changed the index, the result MUST say so (a secret path now staged is named as such) and the host MUST NOT undo it. The host MUST read the id of HEAD (a commit, or none on an unborn branch) before the tree is written for the commit, and again after the commit, under the same write lock. If the first read fails, the commit MUST NOT run and the result is `git failed`; a broken branch ref reads as an unborn branch, and git itself refuses to commit on it. The second read MUST be done whatever way git ended: a success, an error exit, a time-out, or a failure of the runner to reap the process after git ran (that case counts as a bad end, not as "could not run git"). A HEAD that moved MUST NOT by itself be told as the approved commit, because a hook or another process can move it. The commit at HEAD is shown to be the approved one only when its first parent is the HEAD read before (none if unborn) and its message is the approved one as git cleans it. The host MUST NOT say the commit was made, and MUST NOT suggest a reset, after a bad end unless that is shown, and MUST NOT suggest a reset after any end unless it is shown. After a bad end that moved HEAD without that proof, the result MUST be an `unconfirmed` hint that says HEAD moved, that lazarobox cannot tell whether the commit there is the approved one, and that the model must look (`git_log` and `git_status`) before anything else and commit again only if the approved commit is not in the log. When git ended badly or timed out, the commit at HEAD is shown to be the approved one, and the tree is the reviewed one, the result MUST be an `unconfirmed` hint that says the commit was made, why git did not end well (a hook, the time limit, or a runner that lost track of git), and that the model must look and not commit again; it MUST NOT be reported as a plain `git failed`. When the tree cannot be compared after such an end, the result is the same `unconfirmed` hint with a note that the tree was not compared. When git reported success and HEAD did not move, the result MUST be an `unconfirmed` hint that says the commit may exist elsewhere, not a success. When HEAD cannot be read after the commit, the result MUST be an `unconfirmed` hint that says the commit may have been made. When git ended badly or timed out and HEAD did not move, the result MUST stay the failure it is today, with the index note. A `post-commit` hook that only exits with an error does not end the commit badly (git ignores its status), and its commit is a success. After a commit that moved HEAD the host MUST compare the tree at HEAD with the reviewed one; on a difference it MUST name the differing paths (secret names masked) and say whether a secret path is among them. When the commit is shown to be the approved one, the result MUST be an error with no marker that says the commit differs from the reviewed changes and suggests the way back, and, when git did not end well, adds a line that says so. Without that proof the text MUST name it as the commit at HEAD that differs, with no way back: after a good end it has no marker and says that git ended well, so a commit was made, that its content or message is not exactly what was approved, and to look with `git_log` before committing again; after a bad end it follows the `unconfirmed` hint; the host MUST NOT undo the commit (user decision 2026-10-28: warn, never undo). The tree difference takes precedence over `unconfirmed`, and the step check counts it as done. Known limit: the proof is the first parent and the message, so another commit with the same parent and the same message cannot be told apart from the approved one. Only the commit at HEAD is checked: a hook that moves other refs is not reported, and after a good end a HEAD with the reviewed tree is a success, so a message a `commit-msg` hook edited, or a HEAD moved to another commit with that tree, is not detected there.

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

#### Scenario: A hanging post-commit hook [auto] [S3]
- GIVEN a `post-commit` hook that runs past the time limit
- WHEN the commit is approved and the limit passes
- THEN the commit exists, and the result is an `unconfirmed` hint that says the commit was made and not to commit again, not `git failed`

#### Scenario: A post-commit hook that exits with an error [auto] [S3]
- GIVEN a `post-commit` hook that exits non-zero
- WHEN the commit is approved
- THEN git ignores its status, HEAD moved, and the result is a success

#### Scenario: The runner fails to reap git after the commit [auto] [S3]
- GIVEN a commit that was made and a runner that fails after git ran
- WHEN the result is built
- THEN HEAD is read again, and the result is an `unconfirmed` hint, not `could not run git`

#### Scenario: HEAD cannot be read before the commit [auto] [S3]
- GIVEN a repository whose HEAD cannot be read before the commit
- WHEN the commit is approved
- THEN nothing ran and the result is `git failed`

#### Scenario: A failed commit that made nothing [auto] [S3]
- GIVEN a `pre-commit` hook that exits non-zero
- WHEN the commit is approved
- THEN HEAD did not move and the result is the failure of today, not `unconfirmed`

#### Scenario: A good commit moves HEAD [auto] [S3]
- GIVEN a staged change and a clean hook set
- WHEN the commit is approved
- THEN HEAD differs from the id read before, the tree matches the reviewed one, and the result is a success with no hint

#### Scenario: Success without a new HEAD [auto] [S3]
- GIVEN a fake runner that reports success and leaves HEAD where it was
- WHEN the commit is approved
- THEN the result is an `unconfirmed` hint

#### Scenario: HEAD cannot be read afterwards [auto] [S3]
- GIVEN a commit after which the second read of HEAD fails
- WHEN the result is built
- THEN it is an `unconfirmed` hint, and nothing is undone

#### Scenario: A different tree still warns [auto] [S3]
- GIVEN a commit whose tree differs from the reviewed one, and git that did not end well after HEAD moved
- WHEN the commit is approved
- THEN the result is the tree-difference error with no marker that names the paths and says git did not end well, and nothing is undone

#### Scenario: Another commit during a failing hook [auto] [S3]
- GIVEN a `pre-commit` hook that fails after another commit landed on HEAD, with another tree or with the reviewed one
- WHEN the commit is approved
- THEN the result is an `unconfirmed` hint that does not say the commit was made and suggests no reset

#### Scenario: HEAD switched by a failing hook [auto] [S3]
- GIVEN a `pre-commit` hook that points HEAD at another branch and fails
- WHEN the commit is approved
- THEN the result is an `unconfirmed` hint that does not say the commit was made and suggests no reset

#### Scenario: A commit on top of the approved one [auto] [S3]
- GIVEN a `post-commit` hook that puts another commit on top
- WHEN the commit is approved
- THEN the differing paths are named and no reset is suggested
