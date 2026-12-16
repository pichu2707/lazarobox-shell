# Proposal: Tool conditions with hints (the model can correct itself)

## Intent

Issue #1067. Small local models (7B/27B) stall or fall back to `run_in_pane` when a git tool refuses, and they sometimes claim a step that did not happen. This change gives the checks around a git call one shape that says **which condition failed, why, and how to fix it**, and it separates two cases that look alike today:

- **Refused:** what the tool is for did not happen, and calling again after the fix is safe. A push that the remote clearly rejected is refused too.
- **Unconfirmed:** the action ran, or may have run, and its result is not what was expected. Look first; do not repeat it.

Many of these checks already exist (see `exploration.md`). The value is the common shape, the missing checks after a commit or a push, and a step check that understands both.

## Scope

In scope:

1. A pure `Hint { cond, why, fix }` in core with one stable text form for each of the two cases.
2. The end-of-turn step check recognizes both forms and learns a **push** step, so "I pushed it" after a refused push is caught.
3. The preconditions of `git_fetch`, `git_pull` and `git_push` return hints, before the ask and in the recheck after the `y`.
4. Postconditions of `git_commit` and `git_push`.
5. Both READMEs where they quote a text that changes, and the CHANGELOG.

Out of scope:

- Per-model evaluations (#803).
- Other tools: `git_add`, branch delete, identity, re-author, files, `run_command`, GitHub, MCP. They can adopt `Hint` later.
- Automatic retry, undo or repair by lazarobox.
- Any change to asks, approval modes, protected branches, the URL policy or the jail.

## Capabilities

### New Capabilities

- `tool-conditions`: the hint, its two text forms, what each one promises and what it must never contain.

### Modified Capabilities

- `git-remote`: refusals carry a condition and a fix; a push whose end is unknown says so and says not to repeat it.
- `git-tools`: the commit requirement checks that HEAD moved, also when git ended badly.
- `chat-engines`: the end-of-turn step check covers a push and treats an unconfirmed result as done.

## Approach

**Option C from the exploration, confirmed.** `ToolDef` stays pure, `Copy` data. The checks need async git runs in the jail, so they live in `src/runtime/tools/host/git.rs` and `git_remote.rs`, inside the existing `plan`, `prepare`, `approved` and `run` steps. Function pointers in `ToolDef` would pull IO into core and touch 38 rows for three or four tools.

Illustrative text. The design fixes the wording and wins where it differs: for example, only the user can switch branches, so that fix is addressed to the user.

```text
refused: branch_not_protected: main is a protected branch. Fix: switch to another branch, then call git_push again
unconfirmed: push_reached_origin: the remote did not answer in 120 s, the push may have reached it. Fix: run git_fetch to check; do not push again before that
```

- **The marker is in the text** because the tool loop keeps only the result text (`src/runtime/chat/ollama.rs:513-535`) and the eval replay reads the same text.
- **Commit:** read HEAD before and after. This also runs when git fails or times out, because a hanging `post-commit` hook can end as `git failed` after the commit was made. The existing comparison with the reviewed tree stays.
- **Push:** judge what git already reported for the ref. No second network call: the local `origin/<branch>` does not move on a push, and a test pins one listing per push (`a_push_lists_the_remote_once`).

## Assumptions to confirm

The question round was skipped. These are the defaults this proposal uses:

| # | Topic | Default |
|---|---|---|
| 1 | First tools | Preconditions: `git_fetch`, `git_pull`, `git_push`. Postconditions: `git_commit`, `git_push`. |
| 2 | Failed postcondition | An error result marked `unconfirmed`. Nothing is undone or retried, and the fix is a read (`git_log`, `git_status`, `git_fetch`) or "tell the user". |
| 3 | Step check after `unconfirmed` | The step counts as done, so the reminder never says "call its tool now" for a commit or push that may exist. |
| 4 | Push check | Uses the remote's answer to the push itself. Re-reading the remote would cost another connection on every push. |
| 5 | User and model | Both get the same text: the model the whole result, the user the tool row, whole and wrapped to the pane (a hint is bounded at 600 characters; other rows stay at 120). A worker's refusal or result also stays a line in the pane. Nothing fails silently. |
| 6 | Security order | A refusal before the ask opens no prompt. The recheck after the `y` stays, and a hint never replaces an approval. |
| 7 | Fixes | A fix never suggests a way around a refusal: no force, no `run_in_pane`, no weaker setting. If only the user can fix it, it says so. |

**Assumption 4 is the one to look at:** the issue suggests that a postcondition re-reads the state, and this default does not do that for a push.

## Affected areas

| Area | Impact |
|---|---|
| `src/core/ai/tools/` (new module) | `Hint` and its text forms |
| `src/core/ai/chat/step_check.rs` | Markers, push step |
| `src/runtime/tools/host/git_remote.rs` | Preconditions, push postcondition |
| `src/runtime/tools/host/git.rs` | Commit postcondition |
| `src/core/ai/tools/git/remote/url.rs`, `notice.rs` | Reasons split into why and fix |

## Slices

Production lines only, rough estimates. Each PR ships on its own and is under the 400-line budget.

| PR | What | Lines |
|---|---|---|
| 1 | `Hint`, both markers, step check with the push step | 110-170 |
| 2 | Preconditions of the three remote tools | 150-230 |
| 3 | Postconditions of `git_commit` and `git_push` | 140-220 |

**PR 1 needs the push step, not only the `refused: ` prefix.** The prefix alone fixes a refused batch that counts as a written file today. PR 1 must also keep the current rule that a result which does not clearly say it failed counts as done. Until PR 3 marks them, push timeouts depend on that rule to avoid a reminder that invites a second push.

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| A hint leaks a URL credential or remote text | Low | Fixed condition names; values go through the existing `shown` cleaner; remote output stays in the untrusted wrapper |
| A model repeats a commit or push after `unconfirmed` | Medium | The text says it may have happened; the step check stays quiet; a repeated call still asks the user |
| False alarm after a good action | Low | Commit compares ids read under the write lock; push adds no new read |
| Changed texts break tests and README quotes | High | Update them in the same PR, both READMEs together |
| Eval scores shift, because the scorer shares `refused()` | Medium | Say so in PR 1; do not compare with older tables without a new run |
| Hints do not help small models | Medium | Not measured here (#803); the correctness fixes hold either way |

## Rollback plan

Revert the PRs in reverse order. There is no stored data, setting or migration. Reverting PR 3 or PR 2 leaves the earlier ones working.

## Dependencies

None.

## Success criteria

- [ ] Every precondition refusal of the three remote tools names a condition, a reason and a fix.
- [ ] No refusal that opens no prompt today opens one, and the checks after the `y` still refuse a changed URL, branch or HEAD.
- [ ] A refused push followed by "I pushed it" gets the one reminder.
- [ ] A commit made before its hook timed out is reported as `unconfirmed`, not as `git failed`.
- [ ] A push that timed out while sending is `unconfirmed` and gets no reminder to push again.
- [ ] A good push still lists the remote once.
