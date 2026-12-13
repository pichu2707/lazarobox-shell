# Delta for Git Tools

Slice tags: S2 = `git_fetch`, S3 = `git_pull`, S4 = `git_push`. Behavior of the remote verbs lives in `git-remote`.

## MODIFIED Requirements

### Requirement: Two toggles
The read verbs MUST belong to the `Git` toggle and the write verbs to the `GitWrite` toggle. Both MUST be off by default. They are independent: `GitWrite` on with `Git` off offers only the write verbs. A verb whose toggle is off MUST NOT be registered or executed. The remote verbs (`git_fetch`, `git_pull`, `git_push`) MUST need BOTH toggles on; with only one on they MUST NOT be registered or executed.
(Previously: no remote verbs existed, so no verb needed both toggles.)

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
(Previously: push, fetch, pull and merge were all forbidden; no remote verb existed.)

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
