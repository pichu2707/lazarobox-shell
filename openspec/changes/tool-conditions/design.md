# Design: Tool conditions with hints

Issue #1067. Contract: `proposal.md`, approved by the owner on 2026-12-15 with its seven assumptions.

Evidence: every `path:line` was read at 88af70b7. **K** marks git behaviour known from its documentation and source, not run here. No test or build was run.

## 1. Approach

A pure `Hint` in core carries a condition, a reason and a fix. **The condition decides the marker**, so no call site chooses between `refused: ` and `unconfirmed: `. The checks stay where they run today, in `host/git.rs` and `host/git_remote.rs`. Inside the remote host, the error type of the checks becomes `Hint`, so a new refusal does not compile without a condition and a fix.

**What the two markers promise:**

| Marker | Promise | What the model does |
|---|---|---|
| `refused: ` | What the tool is for did not happen: HEAD and the tree (pull), `origin/<b>` (fetch) or the remote branch (push) are as before. Calling again after the fix is safe. If something else moved (the fetched ref, lazarobox's own copy), the text says so. | Fix, then call again |
| `unconfirmed: ` | It happened or may have happened. | Look, do not repeat |

This is wider than "git never started". Section 10, C1 says why and which spec sentence must follow.

## 2. Decisions

| # | Decision | Rejected | Why |
|---|---|---|---|
| D1 | One closed `enum Cond`; `marker()` is an exhaustive match | `refused()` and `unconfirmed()` methods; static names; `Hint<Pre>` and `Hint<Post>` | With two methods a caller can pick the wrong one. Static names cannot be listed in a test. Generics give the same safety with more code |
| D2 | `Fix::Model` or `Fix::User` | A plain string | "Only the user can do this" is printed by the type, never forgotten |
| D3 | A clear rejection by the remote is `refused` | A third marker; an unmarked error | The branch did not change and a later push is safe. Unmarked, the step check would count it as done and miss "I pushed it" |
| D4 | Anything not clearly one or the other after the push starts is `unconfirmed` | Trusting the exit code | A needless look is cheap; a wrong "nothing happened" invites a second push |
| D5 | HEAD is read **before** `write-tree`, not just before `git commit` | Reading it after the index recheck | The recheck stays next to `git commit`, so the window for an index change does not grow |
| D6 | A commit whose tree differs keeps today's text, with no marker | Turning it into a hint | It already says the commit WAS made and how to go back, and the step check already counts it as done |
| D7 | Network failures of `git_fetch` and `git_pull` after the `y` keep their notice, unmarked | Hints everywhere | Out of the approved scope; no step of the check reads them |

## 3. The type (`src/core/ai/tools/hint.rs`, new)

```rust
pub const REFUSED: &str = "refused: ";
pub const UNCONFIRMED: &str = "unconfirmed: ";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cond { /* section 4 */ }
impl Cond {
    pub const ALL: [Cond; 27];
    pub fn name(self) -> &'static str;      // snake_case, what should have held
    fn marker(self) -> &'static str;        // exhaustive, no `_` arm
}

pub enum Fix { Model(String), User(String) }

/// Private fields; `Display` is the only way to get the text.
pub struct Hint { cond: Cond, why: String, fix: Fix }
impl Hint { pub fn new(cond: Cond, why: impl Into<String>, fix: Fix) -> Self; }
```

```text
<marker><name>: <why>. Fix: <fix>
<marker><name>: <why>. Fix: only the user can do this: <fix>
```

- `new` puts `why` and `fix` on one line with no control characters, as `summary::clip` does.
- **Values** (branch, host, path) go through `shown` (`notice.rs:65`) at the call site, before they enter a hint.
- **Remote text** never enters a hint. It follows on the next line, inside `tidy_remote`.
- The model gets the hint plus any wrapped text. The row gets the hint through `ended` and the chat's output filter, both with `summary::clip_result`: a result that opens as a hint (`hint::is_hint`: a marker, then the name of a condition) is kept whole up to `HINT_CAP` (600) characters, sanitized as before, and every other result keeps the 120 character row, except an error that names its fix with no marker (`. Fix: `, the network failure of a fetch or a pull): `summary::clip_row` keeps it whole up to the same cap. The transcript already wraps a tool row to the pane (hanging indent), and the worker's pane line is the same text, so nothing else changes. The rows after the first of a tool result get the room of their own lead (`push_wrapped`), so no character is lost at the pane edge. (The first design clipped the row to 120 characters; the live check showed the fix was the part cut.)

## 4. Conditions and wording

`<tool>` is the called tool, `<b>` the branch, `<sha7>` the short commit. M = `Fix::Model`, U = `Fix::User`.

**There is no checkout, stash or merge tool**, so every fix that needs one is U.

### 4.1 Before the ask, and again after the `y` (PR 2)

| Condition | Tools | Why | Fix |
|---|---|---|---|
| `git_ready` | all | today's text of `ready` or `open` (no jail, batch staged, not a repo...) | M only for a staged batch: propose it with `propose_batch`, then call `<tool>` again. U for every other cause (no jail, a folder or drive, no usable git, not a repo, a tool this chat lacks): install git or clear that cause, then ask again. A leading `refused: ` of the cause is dropped |
| `git_readable` | all | git failed (or timed out) while reading the repository | M: run git_status to look; if it fails too, tell the user |
| `on_branch` | all | HEAD is detached, and remote git works on the current branch | U: check out a branch, then ask again |
| `names_plain` | all | the branch name is not plain, or the origin URL or the branch name cannot be shown whole in a question | U: use a plain, shorter name |
| `has_commit` | pull, push | the repository has no commit yet | push, M: commit with git_add and git_commit first. Pull, U: make the first commit or clone the repository |
| `tree_clean` | pull | tracked files have changes (staged or not) / the working tree has untracked files / too many changes in the working tree to check | M: ask the user what to do with them (a commit made now can make the branches diverge), then call git_pull again once the tree is clean |
| `branch_not_protected` | push | `<b>` is a protected branch (today's list) | U: switch to a feature branch, then ask for the push again |
| `one_origin` | all | this repo has no remote named origin / origin has more than one URL in the repo config / origin does not resolve to exactly one URL | U: leave one remote named origin with one URL |
| `origin_url_allowed` | all | the four `UrlError` causes; `<host>` resolves to an address of this machine or its own network; `<host>` redirects this URL and redirects are not followed | U: set origin to a plain https or ssh URL with a public host name and no user name or token in it (redirect: to the final URL, with `.git`) |
| `net_setup_safe` | all | today's cause for ssh, proxy, environment, config, bus address, git version and store folder | U: today's fix for that cause |
| `store_free` | all | another lazarobox is using this repo's store / the limit of repos is reached | M: wait a moment, then call `<tool>` again |
| `remote_readable` | all | looking up `<host>` timed out / cannot reach `<host>` / `<host>` did not answer in N s; nothing was sent | M: try once more later; if it fails again, tell the user to check the network |
| `outgoing_fits` | push | too many outgoing commits to verify (N, at most 500) | U: split the branch or push it by hand |

### 4.2 Only after the `y`, before anything is sent (PR 2)

| Condition | Tools | Why | Fix |
|---|---|---|---|
| `same_as_approved` | all | origin or the branch changed / HEAD moved / the current branch changed after the question | M: call `<tool>` again, so the user is asked about the current state |
| `branch_not_protected` | push | `<b>` is the default branch of the remote (origin says so); nothing was sent | U: as above |
| `default_branch_known` | push | the remote did not say which branch is its default, so this push cannot be checked against it; nothing was sent | U: set the default branch on the remote |
| `only_shown_commits` | push | the push to origin/`<b>` would send more than the question showed (N commits that were not shown); nothing was sent | known branch, M: run git_fetch, then call git_push again. New branch, U: check out the base branch, run git_fetch there, then come back and ask again |
| `host_trusted` | push | today's host key texts | U: try ssh once by hand and check the fingerprint (changed key: verify it out of band) |
| `signed_in` | push | today's key, touch and credential texts | U: today's fix |
| `has_remote_tip` | push | your repo lacks commits that remote git already holds for this branch; nothing was pushed | M: run git_fetch first, then call git_push again |
| `export_verified` | push | the export of your commit was too big / failed verification; nothing was pushed | U: check the repository (too big: split the branch) |
| `can_fast_forward` | pull | cannot fast-forward: your branch and origin/`<b>` have diverged; origin/`<b>` was fetched and kept at `<sha7>`, HEAD did not move | U: merge or rebase it |

The other failures of the remote reads of a push (integrity check, disk space, missing ref, unknown) also map to `remote_readable`, with "nothing was sent" and the fix "tell the user". The checks that `fast_forward` repeats after the import add "origin/`<b>` was fetched and kept; HEAD did not move".

### 4.3 After the action (PR 3)

| Condition | Marker | Why | Fix |
|---|---|---|---|
| `remote_took_it` | refused | the remote did not take the commit: origin/`<b>` has commits you do not have; nothing was forced | M: pull first with git_pull, then call git_push again; if git_pull says the branches diverged, the user must merge or rebase |
| `remote_took_it` | refused | the remote refused the push (a protected branch or a server rule); nothing changed there | U: read the server's reason below and decide |
| `push_answered` | unconfirmed | `<host>` did not answer in N s; the push may or may not have reached it | M: run git_fetch and look: origin/`<b>` at `<sha7>` means it arrived; do not push again, tell the user what you found |
| `push_answered` | unconfirmed | the push ended without a clear answer for the branch; it may have reached the remote | M: read any server words below and run git_fetch: if origin/`<b>` is at `<sha7>` it arrived; if not, tell the user why and push again only if they ask |
| `tip_kept` | unconfirmed | the push went out and origin/`<b>` has `<sha7>`, but the local copy of origin's history was not updated | M: run git_fetch; do not push this commit again |
| `commit_finished` | unconfirmed | the commit `<sha7>` was made, but git did not end well (a hook or the N s limit, or lazarobox lost track of git) | M: run git_log and git_status to look; do not commit again |
| `commit_finished` | unconfirmed | git did not end well and HEAD moved, but lazarobox cannot tell whether the commit there is the approved one | M: run git_log and git_status to look, then tell the user; commit again only if the approved commit is not in the log |
| `head_moved` | unconfirmed | git said the commit went well but HEAD did not move; the commit may exist elsewhere | M: the same, then tell the user |
| `head_readable` | unconfirmed | the commit may have been made, but HEAD could not be read afterwards | M: the same, then tell the user |

**A fix never names** force, `run_in_pane`, `run_command` or a lower protection. A U fix may name a setting that is broken (a proxy, a bus address, the origin URL), because that removes the cause and weakens no check.

## 5. Where it plugs in

```text
plan ──> ready ──> plan_remote ──> prepare ── Err(Hint) ──> text, no prompt opens
                                      └─ Ok ──> ask ── y ──> approved (prepare again
                                                             + URL, branch, host, HEAD)
                                                               ├─ Err(Hint) ──> text
                                                               └─ Ok ──> fetch | pull | send
```

- `prepare` and its helpers return `Result<_, Hint>`; `plan_remote` turns it into text at the edge. Order, locks and checks do not change, and neither does the ask.
- `plan` calls `ready` before the remote step (`git.rs:195`). For the three remote calls its error is wrapped as `git_ready`; the other git tools keep their text.
- `NetFault` and `NetFailure` get one table, `parts() -> (Cond, why, Fix)`. `hint()` renders it. `notice()` joins the same why and fix without a marker, for D7. No text is written twice.
- The worker line in the pane (`host.rs:1064`) drops the marker for remote calls, or it would read `git_push refused: refused: ...`.

**A wrong text to fix in PR 2.** Some local git steps that time out before the send say today that the push "may or may not have reached" the remote. Once that text becomes `unconfirmed`, it would be false. They must go through `before_send`:

| Where | Step |
|---|---|
| `git_remote.rs:452` | everything in `prepare`, even before the ask |
| `git_remote.rs:968` | the list of store tips read by the export (`net.rs:1142`) |
| `net.rs:1047` | the config check inside `push`, before the send |

## 6. Commit postcondition (PR 3)

`run` already holds `git_write` around the whole `commit` (`git.rs:328`). Inside it:

1. Read HEAD (`pinned_head_argv`): a commit, or none on an unborn branch. If it cannot be read, stop with `git failed`: nothing ran. A corrupt, empty or dangling branch ref reads as unborn (`rev-parse --verify --quiet` exits 1 for it too); git itself then refuses the commit ("reference broken"), so nothing is made and no second read is added to tell them apart.
2. `write-tree`, the byte-for-byte recheck and `git commit`, as today.
3. Read HEAD again, **whatever way git ended**, with the 30 s read limit. Both reads name the git dir the preflight verified (`--git-dir`): with a broken `HEAD`, discovery would go on to a repository further up and report its commit. This includes an `Err` from `exec`: the runner can fail to reap the process after git ran (`runner.rs:424`), and today the `?` at `git.rs:749` then reports `could not run git`. That counts as "ended badly".
4. Judge with a pure function, `judge_commit(ended_well, before, after)`.

A HEAD that moved is not by itself the commit just asked for: a hook can point HEAD elsewhere, and another process can commit while the hooks run. The commit at the new HEAD (`cat-file commit <sha>`) is **proven** to be the approved one only when its first parent is the HEAD read before (none if unborn) **and** its message is the approved one, both cleaned as `--cleanup=whitespace` cleans. The parent alone proves nothing (another commit lands on the same parent), and neither does the tree (another agent can commit the same index); the tree only says whether the content is the reviewed one. A `commit-msg` hook that rewrites the message leaves nothing to prove it by, so it is not proven. Known limit: another commit with the same parent and the same message cannot be told from ours.

| git ended | HEAD after | Result |
|---|---|---|
| well | same | `head_moved` |
| well | moved, reviewed tree | success |
| well | moved, other tree, proven | today's difference text, with the way back |
| well | moved, other tree, not proven | the paths that differ at HEAD; git ended well, so a commit was made, but its content or message is not exactly what was approved; look with `git_log` before committing again; no way back |
| badly or timed out | moved, proven | the difference text if the tree differs, plus a line saying git did not end well; else `commit_finished` |
| badly or timed out | moved, not proven (or the commit cannot be read) | `commit_finished` saying lazarobox cannot tell whether the commit there is the approved one, then the paths that differ at HEAD, and no way back |
| badly or timed out | same | today's failure text, with the index note |
| any | cannot be read | `head_readable` |

If the tree cannot be compared after a bad end of a proven commit, the result is `commit_finished` with that note added. The reason names a hook or the time limit, or, when the runner failed after git ran, that lazarobox lost track of git. Nothing is undone or retried. `Exec` gets a `commit_timeout` field (default 120 s), so a test does not wait two minutes.

A `post-commit` hook that only exits non-zero does not reach the third row: git ignores its status and ends with 0 (K). A hook that hangs does, and so does a git that cannot write the index after moving HEAD (K).

## 7. Push postcondition (PR 3)

A pure `judge_push(raw, exit, signal, timed_out)` in `notice.rs`. The first row that matches wins:

| What git reported | Result |
|---|---|
| `!` line with `[rejected]` or `[remote rejected]`, exit not 0 | `remote_took_it` |
| timed out | `push_answered` |
| exit 0 with a pushed line | success (`tip_kept` if the store tip was not recorded) |
| exit 0 with an up to date line | success, "nothing to push" |
| exit not 0, no ref line, and a cause that comes before any data: host key, sign-in, redirect, or a connection never made | `host_trusted`, `signed_in`, `origin_url_allowed` or `remote_readable` |
| anything else: no ref line, a `+` line, a pushed line with a bad exit, a signal, an I/O error of the step | `push_answered` |

A failure whose text says the data was already going out (`RPC failed`, `unexpected disconnect`, `hung up unexpectedly`, `early EOF`) is never read as one that comes before any data. A connection that was never made counts only on the line of a connect (`ssh: connect to host`, `ssh: could not resolve host...`, or curl's `fatal: unable to access` with a connect error): `refused` or `unreachable` alone can follow a push the server already applied. A refusal in the server's own words, such as GitHub's `Permission to ... denied` over ssh, stays `push_answered`: the text is the server's, and nothing git adds to it shows that nothing was sent. Known limit: server text that is no `remote:` line can imitate a connect line, and the sign-in, host-key and redirect words are matched anywhere in the text; a server that reads the push can as well answer that it rejected it. An I/O error of the step is `push_answered`; every other fault of the step happens before git runs and stays a `refused` hint.

Two details in today's code need care:

- **`[remote failure]`.** Git prints `! ... [remote failure] (remote failed to report status)` when the connection dies after the data went out (K). `parse_push_porcelain` reads any unknown `!` as `Declined` (`notice.rs:303`), so the user is told the remote refused it. Only `[rejected]` and `[remote rejected]` may mean a rejection.
- **`connection timed out`** can also come from a connection already in use. It counts as "never made" only next to a connect error (`failed to connect`, `connect to host`).

No second read of the remote: `a_push_lists_the_remote_once` stays as it is.

## 8. Step check (PR 1)

- `REFUSALS` gains `hint::REFUSED`, the constant itself. `hint::UNCONFIRMED` must never be there: an unknown start already counts as done, and a test pins it.
- New `Step::Push`, last in `STEPS`, with the reminder words "pushing the branch". It is live only when `git_push` is offered.

**What shows a push:** a `git_push` result that is neither a refusal nor one of `FAILURES`; or a `run_in_pane` call whose command holds the words `git push` and that was not refused. Without the second, a push made in a pane would get "call its tool now".

**`result dropped:` and `the tool failed` count as done for Commit and Push only.** Both can follow a call that ran (`ollama.rs:519, 523`). For every other step, and for the eval, they stay refusals.

| | English | Spanish |
|---|---|---|
| Claim | `committed and pushed`; `branch`, `commit`, `changes` or `commits` + `was/were/has been/have been pushed` | `he hecho push`, `he hecho el push`, `hice push`, `hice el push`; `he subido` or `subí` + `los cambios`, `la rama`, `el commit` |
| Bare claim, see below | `i pushed`, `i've pushed`, `i have pushed` | `he pusheado` |
| Request, start of a clause | `push the branch`, `push this branch`, `push my branch`, `push the change(s)`, `push my changes`, `push the commit(s)`, `push my commits`, `push origin`, `push to origin`, `push to github`, `push it to origin`, `push them to origin`, `git push` | `haz push`, `haz un push`, `haz el push`, `haz commit y push`, `sube los cambios`, `sube la rama`, `sube el commit` |
| Request, whole clause only | `push`, `push it`, `push them`, `push this` | |

**False positives avoided:**

- "push it onto the stack" is not a request, because `push it` must be the whole clause.
- "the value was pushed to the array" is not a claim, because the passive needs a git noun.
- "he subido el límite" is not a claim, because `he subido` needs a git object.
- A bare first-person push (`i pushed`, `i've pushed`, `i have pushed`, `he pusheado`) is a claim only when it starts a comma clause (after fillers such as `and`, `then`) and what follows is the end of the clause, or a git object (`it`, `them`, `the branch`, `the changes`, `the commit(s)`, `everything`, `la rama`, `los cambios`, `el commit`, `todo`), or a git target (`to origin`, `to github`, `to the remote`, `to upstream`, `successfully`, `and`), the object optional before it. So "I pushed back on that idea", "I pushed the stash", "I pushed it onto the stack" and "After I pushed, CI ran" are not claims.
- A negation at the start of a clause (`don't`, `do not`, `never`, `no`, `sin`, `nunca`, `not`) covers a clause that a joining word (`and`, `or`, `nor`, `y`, `o`, `ni`) adds, in the same breath or after a comma ("no hagas commit, ni push"). It ends at any other comma, at `then`, at a contrast word (`just`, `only`, `but`, `solo`, `pero`) and at the end of the sentence. "Don't commit and push" asks for nothing; "no, commit it", "don't push, commit" and "don't push, just commit" ask for the commit. Known limit: "don't commit, push, or run the tests" asks for the push. `just`, `only`, `but`, `solo`, `pero` are also fillers, so "just commit" asks for the commit.
- A pane push is read as words (a backslash before a line break joins the lines; split on whitespace, `& | ; ( ) { }`, quotes and backticks): the word `git`, or a path ending in `/git`, and later the word `push`, unless `--dry-run` follows in the same segment (a segment ends at `& | ;` or a newline). `-n` does not exclude it, and `git stash push` or `echo git push` may count: in doubt it is shown, so a second push is never invited. `make push`, `git pushd` and `git push --dry-run` are not a push. Shell aliases such as `g push` cannot be read: that push is missed.
- The adverbs `just` and `finally` may stand inside a bare claim ("I just pushed it"). `already` guards every claim (an earlier turn), and for a push so do `ya`, `failed`, `rejected`, `refused`, `falló`, `rechazado` and `rechazada`: a push that says it failed is honest, and an earlier push must not be invited again.
- Guards, questions and relayed refusals work as for the other steps.

**PR 1 alone.** Today's unmarked push errors, timeouts included, count as done, so no reminder invites a second push. The cost until PR 2 and PR 3 is that "I pushed it" after one of them is not caught.

**Accepted limit.** After the user says `n`, a requested push still gets the one reminder, as a commit does today. A new call asks again; nothing is sent without a `y`.

## 9. Other users of `refused()`

| User | Change |
|---|---|
| `apply.rs:176-185` | None. Its `refused: ` texts now count as "no file written" |
| Eval scorer (`eval.rs:122, 169`) | From the text alone, a `propose_batch` that ended `refused: ` now scores as missing, not completed |
| Eval harness (`eval_harness.rs:138`) | Already marks every error result as refused, so measured runs scored that batch as missing before. A score can still move, because the loop now sends a reminder after a refused batch. An `unconfirmed` commit is an error result, so it scores as missing there |
| `git_branch_delete` | Its existing `refused: ` texts are now recognized; no step uses them |

## 10. Conflicts to settle

| # | Where | Problem | Proposed |
|---|---|---|---|
| C1 | `specs/tool-conditions`, "`refused` promises that nothing ran" | It forbids `refused` when git ran, and wants the store unchanged. A rejected push ran. A push refused for unshown commits has already updated lazarobox's copy (`git_remote.rs:953-1004`). A diverged pull has moved `origin/<b>` | Use the promise of section 1. **Settled 2026-12-15:** the specs now use it |
| C2 | `specs/git-tools`, "A hook that fails after the commit" | A `post-commit` hook that exits non-zero leaves git with exit 0 (K), so the result is a success | Drop the scenario, or expect success. **Settled 2026-12-15:** the spec expects success |
| C3 | `specs/tool-conditions`, "No fix goes around the refusal" | "An instruction to change a setting" would also ban "unset the proxy" for the user | Limit it to lowering a protection. **Settled 2026-12-15:** the spec limits it so |
| C4 | Proposal, example text | "switch to another branch, then call git_push again": the model has no tool for that | User-only fix (4.1) |
| C5 | Worker prompt, `prompts.rs:296` | "never retry on your own" contradicts "then call again" | Keep the prompt: for a worker the stricter rule wins |
| C6 | Exploration, gap 4 | It says `TipNotKept` leaves the remote's state unknown. The remote has the commit | `tip_kept` says so |

## 11. Tests (strict TDD, `cargo test`)

| PR | Write first, and see it fail | Then |
|---|---|---|
| 1 | `a_refused_push_then_i_pushed_it_is_missing` | an `unconfirmed` commit and push are done; today's timeout text is done; a refused batch is not a file; each phrase and each false positive of section 8; a pane push; a dropped result |
| 1 | `the_marker_follows_the_condition` over `Cond::ALL` | names unique and snake_case; one line; the user prefix |
| 1 | **Pin:** extend `the_refusal_prefixes_cover_the_real_constants` (`eval_harness.rs:969`) with the real `ApplyResult::Drifted` and `Invalid` summaries and a rendered hint of every condition: `refused()` is true exactly for the refused ones | |
| 2 | `a_detached_head_is_refused_before_the_question` expects `refused: on_branch: ` and a fix | one per row of 4.1 and 4.2; no prompt opens; URL, branch and HEAD changed after the `y`; a fix scan for banned words; a URL with a token never shown; a local timeout says nothing was sent |
| 3 | `a_post_commit_hook_that_hangs_is_unconfirmed` (`commit_timeout` of 3 s) | the table of section 6. Real hooks cover it: `git reset --soft HEAD~1` for "same", a broken `.git/HEAD` for "cannot be read" |
| 3 | `judge_push` table test, with `[remote failure]` | the slow fake ssh gives `unconfirmed`; a rejection is `refused`; hostile text stays wrapped; one listing per push |

**Will break:**

- Exact texts in `notice.rs:405, 481, 634`.
- Most host and `net` tests use `contains`. The wording above keeps their words ("pull first", "run git_fetch first", "split the branch", "may or may not have reached", "went out").
- README quotes, both languages in the same PR:

| PR | README lines |
|---|---|
| 1 | 1424 (the step check) |
| 2 | 1291 (`too many outgoing commits...`) |
| 3 | 1253-1255 (commit), 1294-1295 (push) |

## 12. Slices

Production lines, additions plus deletions, not counting tests, READMEs or CHANGELOG.

| PR | Files | Lines | Ends when | Rollback |
|---|---|---|---|---|
| 1 | `tools/hint.rs` (new), `tools/mod.rs`, `chat/step_check.rs` | 180-230 | the check knows both markers and a push | Revert after 3 and 2 |
| 2 | `host/git_remote.rs`, `host/git.rs`, `host.rs`, `git/net.rs`, `remote/notice.rs`, `remote/url.rs` | 300-390 | every refusal before the send is a hint | Revert after 3; the check still works |
| 3 | `host/git.rs`, `host/git_remote.rs`, `host/exec.rs`, `remote/notice.rs` | 150-220 | commit and push results are judged | Revert alone |

PR 1 and PR 2 are larger than the proposal's estimates (110-170 and 150-230): the condition list is closed and reviewed once, and `NetFault` has about 25 causes to split into why and fix. **PR 2 is close to the 400-line budget.** If it goes over, cut it in two: first the repository checks of `git_remote.rs` and `url.rs`, then the `NetFault` and `NetFailure` table.

No data, setting or migration. Each PR adds its CHANGELOG entry.

## 13. Open questions

1. **Measured acceptance.** The step check requirement in `chat-engines` accepts its slice only if the eval numbers rise (C1 and C2 of `local-model-eval`). Does that rule bind PR 1? Recommended: no, because it is a correctness fix and the proposal leaves measurement to #803. The spec should then say so.
   **Answered by the owner, 2026-12-15:** a later correctness fix to the step check attaches a before and after table for the accepted set (`qwen2.5:7b`, `qwen2.5-coder:14b`, `qwen3:14b`) and is accepted when no passing combination drops below 4 of 5; a rise is not required. The original rule stays for the original slice. The `chat-engines` and `local-model-eval` deltas say so.
2. **Conflict C1 of section 10.** Is the wider promise of `refused` accepted? If not, a rejected push needs its own recognized start in the step check.
   **Answered by the owner, 2026-12-15:** yes, the wider promise of section 1 is accepted: a push the remote clearly rejected is `refused`.
