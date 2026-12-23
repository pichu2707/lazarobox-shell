# Delta for Git Remote

## Base of this delta

This delta targets `openspec/specs/git-remote/spec.md` as it stands on main at 88af70b7. The MODIFIED blocks are full copies of "Pinned URL and sha" (lines 232-243), "git_pull" (lines 263-284), "git_push" (lines 286-317) and "Failure notices are clear and never silent" (lines 319-335). The changes are: the `refused` hint wording in the first three, the pointer to the push result in "git_push", the hint and `unconfirmed` sentences in the last, and the scenarios that name a hint or are added at the end of a block. Two requirements are ADDED. The hint, its two markers, what each promises and what it must never hold are defined in the new `tool-conditions` capability; this delta says where the remote tools use them. The design (`design.md`, section 4) lists the conditions. Slice tags: [S2] preconditions, [S3] push postcondition.

## ADDED Requirements

### Requirement: Remote tool refusals are hints [S2]
Every refusal of `git_fetch`, `git_pull` and `git_push` that comes before anything is sent (a detached HEAD, a repository with no commit, a dirty tree for a pull, a protected branch for a push, a missing or repeated `origin`, a refused URL, a missing ssh or store setup, a store in use, too many outgoing commits, a remote that cannot be reached, a changed URL, branch or HEAD) MUST be a `refused` hint (see `tool-conditions`): it names the cause, says why and says how to fix it, or says that only the user can. A local step that ran out of time or failed before anything was sent (looking up the host, reading the repository, the config check, listing the store tips) MUST be a `refused` hint that says nothing was sent, and MUST NOT be `unconfirmed` and MUST NOT say the push may have reached the remote. A refusal that can be judged before the ask MUST be returned before the ask and MUST NOT open a prompt. A refusal that needs the answer to the ask or a read of the remote (for example the server's default branch, a commit that was not shown, a missing remote tip, a failed export check, the host key or sign-in) MAY come after the `y`, and it MUST also be a `refused` hint that says nothing was sent. A hint MUST NOT replace or weaken an ask: a call that is not refused still asks every time.

#### Scenario: Refusal before the ask opens no prompt [S2, auto, integration]
- GIVEN a detached HEAD, then a dirty tree for `git_pull`, then a checked-out `main` for `git_push`, then a missing `origin`
- WHEN each tool is called
- THEN each returns a `refused` hint with a cause and a fix, no ask opens and no network step runs

#### Scenario: Every precondition refusal names a fix [S2, auto, unit]
- GIVEN each precondition refusal the three tools can return
- WHEN its text is read
- THEN it starts with `refused: ` and holds a condition, a reason and a fix (or says that only the user can fix it)

#### Scenario: The recheck after `y` still refuses [S2, auto, integration]
- GIVEN an open ask, then, in separate runs, `remote.origin.url` rewritten, another branch checked out, and a new commit made before `y`
- WHEN `y` is pressed
- THEN each run returns a `refused` hint saying what changed and that the call must be made again, and no network step runs

#### Scenario: A refusal after the `y` is also a hint [S2, auto, integration]
- GIVEN a push whose branch is the server's default branch, found after the ask
- WHEN `y` is pressed
- THEN the result is a `refused` hint that says nothing was sent, and `origin` is unchanged

#### Scenario: A local timeout before the send is not unconfirmed [S2, auto, integration]
- GIVEN a push whose lookup of the host, or whose listing of store tips, runs out of time before anything is sent
- WHEN the limit passes
- THEN the result is a `refused` hint that says nothing was sent and has no `unconfirmed` marker and no "may have reached" text

### Requirement: A push judges the remote's answer to the push itself [S3]
After a push starts, the host MUST decide the result from what git reported for the pushed ref in that same call, and MUST NOT trust the exit code alone. It MUST NOT read the remote again for this: a good push MUST still list the remote exactly once. The local `origin/<branch>` ref MUST NOT be used as evidence, because a push does not move it. The first outcome that matches wins:

- the remote clearly rejected the ref (a rejected or remote-rejected answer for it, with a failing exit): a `refused` hint that says the remote did not take the commit and nothing was forced; for a non-fast-forward the fix is to pull first, and for a protected branch or a server rule the fix is for the user and the server's reason follows inside the untrusted-data wrapper;
- the push ran out of time: an `unconfirmed` hint that says the push may or may not have reached the remote, tells the model to look (`git_fetch`) and not to push again, and to tell the user what it found;
- the remote took the ref (a pushed line and a good exit): a success that names the sha; when lazarobox could not record the new tip in its copy, an `unconfirmed` hint that says the push went out and the model must run `git_fetch` and not push that commit again;
- the remote already had the sha (an up-to-date line and a good exit): a success that says there was nothing to push;
- a failure whose cause comes before any data is sent (an unknown or changed host key, a failed sign-in, a redirect, a connection that was never made): a `refused` hint for that cause, and nothing was sent. A network error counts as a connection never made only on the line of a connect (ssh's `connect to host` or `Could not resolve hostname`, or curl's `unable to access`), and a refusal that only the server's text tells (such as GitHub's `Permission to ... denied` over ssh) is not such a failure, and neither is any failure whose text says the data was going out or the connection ended on git (`RPC failed`, `unexpected disconnect`, `hung up unexpectedly`, `early EOF`);
- anything else (no ref line, a line that is neither pushed, up to date nor rejected, a pushed line with a bad exit, a signal, an error in the step, or a connection that died after the data went out, which git reports as a remote failure): an `unconfirmed` hint that says the push ended without a clear answer and may have reached the remote, and tells the model to read the server's words below it and run `git_fetch`: when the remote branch has the commit it arrived, and otherwise the model tells the user why and pushes again only if the user asks.

A remote failure of the kind "remote failed to report status" MUST NOT be reported as a rejection. Nothing MUST be retried or undone by lazarobox.

#### Scenario: Timeout while sending [S3, auto, integration]
- GIVEN a push whose send step does not finish in the time limit
- WHEN the limit passes
- THEN the result is an `unconfirmed` hint that says the push may or may not have reached the remote and not to push again, and the fix is `git_fetch` and then telling the user

#### Scenario: Clear rejection [S3, auto, integration]
- GIVEN a remote branch ahead of the local one
- WHEN `git_push` is approved
- THEN the result is a `refused` hint that says the remote did not take the commit, nothing was forced and to pull first, and it is not `unconfirmed`

#### Scenario: A server rule rejects the push [S3, auto, integration]
- GIVEN a remote whose hook rejects the push with a message
- WHEN `git_push` is approved
- THEN the result is a `refused` hint whose fix is for the user, and the server's message appears only inside the untrusted-data wrapper

#### Scenario: Remote failure is not a rejection [S3, auto, unit]
- GIVEN git output with a line marked as a remote failure ("remote failed to report status")
- WHEN the result is judged
- THEN it is an `unconfirmed` hint, not a `refused` one

#### Scenario: Unclear porcelain output [S3, auto, unit]
- GIVEN a push that ends with no ref line, or a line that is neither pushed, up to date nor rejected, or a pushed line with a bad exit
- WHEN the result is judged
- THEN it is an `unconfirmed` hint

#### Scenario: A failure before any data [S3, auto, integration]
- GIVEN an unknown host key, then a failed sign-in, then a connection that is never made
- WHEN `git_push` is approved
- THEN each is a `refused` hint for its own cause that says nothing was sent

#### Scenario: Objects went out but the tip was not kept [S3, auto, integration]
- GIVEN a push that reached the remote and a store that could not record the new tip
- WHEN the result is judged
- THEN it is an `unconfirmed` hint that says the push went out, and not a plain error that invites a second push

#### Scenario: Already up to date [S3, auto, integration]
- GIVEN a remote that already holds the sha
- WHEN `git_push` is approved
- THEN the result says there was nothing to push and is not an error or a hint

#### Scenario: A good push lists the remote once [S3, auto, integration]
- GIVEN a feature branch with a new commit and a tempdir bare `origin`
- WHEN `git_push` is approved
- THEN the remote holds the sha, the result says the push succeeded, and the remote was listed once

## MODIFIED Requirements

### Requirement: Pinned URL and sha
The URL and, for push, the sha MUST be pinned from the answered ask. If the origin URL, the current branch or HEAD changed after the ask, the call MUST refuse with a notice, as a `refused` hint that says what changed and that the call must be made again, and run nothing. A pull MUST merge the sha that the fetch returned, not a re-read ref.

#### Scenario: URL changed after the ask [S2, auto, integration]
- GIVEN an open ask and `remote.origin.url` rewritten before `y`
- WHEN `y` is pressed
- THEN the call refuses with a notice that the remote changed (a `refused` hint), and no network step runs

#### Scenario: HEAD moved after the ask [S4, auto, integration]
- GIVEN an open push ask and a new commit made before `y`
- WHEN `y` is pressed
- THEN the push is refused (a `refused` hint), and the remote ref is unchanged

#### Scenario: Branch changed after the ask [S2, auto, integration]
- GIVEN an open ask and another branch checked out before `y`
- WHEN `y` is pressed
- THEN the call refuses as a `refused` hint and no network step runs

### Requirement: git_pull
`git_pull` MUST fetch as `git_fetch` does, then run a jailed `merge --ff-only <sha>` under the `git_write` lock. It MUST refuse a dirty working tree (staged, unstaged or untracked changes) before the network step, MUST refuse a non-fast-forward, and MUST NOT create a merge commit or rebase. Each refusal MUST be a `refused` hint. A refused non-fast-forward MUST say that `origin/<branch>` was fetched and kept and that HEAD did not move.

#### Scenario: Fast-forward [S3, auto, integration]
- GIVEN a clean tree behind `origin` by two commits
- WHEN `git_pull` is approved
- THEN HEAD equals the fetched sha and no merge commit exists

#### Scenario: Dirty tree refused [S3, auto, integration]
- GIVEN a modified tracked file, and in another run an untracked file
- WHEN `git_pull` is called
- THEN each is refused with a `refused` hint before the ask opens, and no network step runs

#### Scenario: Non-fast-forward refused [S3, auto, integration]
- GIVEN local and remote commits that diverge
- WHEN `git_pull` is approved
- THEN the merge is refused with a `refused` hint, HEAD is unchanged, the fetched ref is kept, and the text says it cannot fast-forward, that the fetched ref was kept, and that only the user can merge or rebase

#### Scenario: Lock held [S3, auto, integration]
- GIVEN another `git_write` call holding the lock
- WHEN `git_pull` reaches the merge
- THEN it waits or refuses with a notice, and never runs concurrently

### Requirement: git_push
`git_push` MUST send exactly one sha, HEAD of the current branch, to `refs/heads/<current branch>` of the pinned `origin` URL, via the scratch repo, with `--no-verify`. It MUST NOT force, push tags, delete a ref, mirror, push another branch, use a refspec with `+` or an empty source, or push a detached HEAD. It MUST refuse a protected branch: `main`, `master`, `develop`, `trunk` and the branch that `origin/HEAD` points at. The refusal MUST be a `refused` hint. The result after the push follows "A push judges the remote's answer to the push itself".

#### Scenario: Push succeeds [S4, auto, integration]
- GIVEN a feature branch with a new commit and a tempdir bare `origin`
- WHEN `git_push` is approved
- THEN `origin` holds that sha on that branch and no other ref changed

#### Scenario: Protected branches refused [S1a, auto, unit]
- GIVEN current branches `main`, `master`, `develop`, `trunk`, the `origin/HEAD` target `release`, and `feature/x`
- WHEN the protected-branch rule runs
- THEN the first five are refused and `feature/x` is allowed

#### Scenario: Protected push refused before the ask [S4, auto, integration]
- GIVEN a checked-out `main`
- WHEN `git_push` is called
- THEN a notice says the branch is protected (a `refused` hint whose fix is for the user, and never force), no ask opens and `origin` is unchanged

#### Scenario: Forbidden forms cannot be built [S1a, auto, unit]
- GIVEN the push argv builder
- WHEN it is given a detached HEAD, a branch named `-f`, `+main`, a tag ref, an empty source or `:main`
- THEN each is refused, and no argv ever holds `--force`, `--force-with-lease`, `--tags`, `--delete`, `--mirror` or `--all`

#### Scenario: Non-fast-forward rejected by the remote [S4, auto, integration]
- GIVEN a remote branch that is ahead of the local one
- WHEN `git_push` is approved
- THEN the remote rejects it, nothing is forced, and the notice (a `refused` hint) says to pull first

#### Scenario: Only one sha's closure [S4, auto, integration]
- GIVEN extra unreachable local objects and other branches
- WHEN `git_push` is approved
- THEN `origin` receives only the objects reachable from the pushed sha

### Requirement: Failure notices are clear and never silent
Every refusal and every network failure MUST end as an error result and a visible notice in the chat. A refusal MUST be a `refused` hint. A push whose end leaves the remote's state unknown MUST be an `unconfirmed` hint. The network failures of `git_fetch` and `git_pull` after the `y` MUST keep their own notice with no marker. The notice MUST name the cause in plain text for: unknown host key, passphrase-protected key without an agent, FIDO touch required, authentication failure, timeout, DNS or connection failure, rejected push, and a refused URL. Host-key and passphrase failures MUST suggest running `ssh` once by hand. The notice MUST NOT hold a URL with userinfo, a token or raw remote text.

#### Scenario: Classified failures [S1a, auto, unit]
- GIVEN stderr samples for unknown host key, `Permission denied (publickey)`, `Authentication failed`, `Could not resolve host`, a FIDO sign request, and a timeout
- WHEN the classifier maps each
- THEN each yields its own notice text, and the host-key and passphrase ones say `ssh once by hand`

#### Scenario: Never silent [S2, auto, integration]
- GIVEN an `origin` path that does not exist
- WHEN `git_fetch` is approved
- THEN an error result is returned and a notice shows in the chat

#### Scenario: Real credentials [manual]
- GIVEN a passphrase key with no agent, an unknown host and a FIDO key
- WHEN each is tried with `git_fetch`
- THEN each shows its own clear notice and the app stays responsive

#### Scenario: A hint is shown, not swallowed [S2, auto, integration]
- GIVEN a refused push and a push that ended `unconfirmed`
- WHEN each call ends
- THEN each has an error result and a visible notice in the chat, and neither holds a URL with userinfo or raw remote text
