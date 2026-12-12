# Verify report: Project engine policy, slice P2 (tasks 2.1-2.4)

Change: project-engine-policy (#658). PR #1042, branch feat/project-policy-p2. Mode: openspec, Strict TDD.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 2 WARNING, 2 SUGGESTION)

## Evidence
- `cargo test --locked`: lib 14818 passed, 0 failed, 3 ignored; all integration targets ok.
- `cargo fmt --check`: clean. `cargo clippy --locked --all-targets -- -D warnings`: clean.
- Tasks 2.1-2.4 checked in tasks.md; code state matches (ChatView::local, draw_local_badge, task_label_in, OFF_PROJECT, README, CHANGELOG).

## Strict TDD compliance
apply-progress.md has a RED/GREEN/Refactor table per task, not the "TDD Cycle Evidence" layout (no TRIANGULATE or SAFETY NET columns).
- RED files exist and pass now: src/ui/components/chat/local_tests.rs, src/core/menu/project_mark_tests.rs, src/app/app_tests/project_rule.rs (chat_local, open_menu tests).
- 2.4 is docs only (n/a).
- Triangulation present: local/no-rule/narrow/batch/all-badges cases; mark/no mark/global wins/draft swap/assignment unchanged.
- Safety net column absent: WARNING (format only).

## Spec compliance matrix
| Requirement / scenario | Test | Result |
|---|---|---|
| Local badge: next to ORCH | local_tests::the_local_badge_sits_left_of_the_orch_badge (+ snap 80x12) | COMPLIANT |
| Badge left of mode badge without ORCH; alone in corner | without_orch_it_sits_left_of_the_mode_badge, alone_it_takes_the_top_right_corner | COMPLIANT |
| No rule, no badge (render equals baseline) | no_rule_no_badge | COMPLIANT |
| Narrow 0-40: ` LOCAL `, `L`, or absent; never cut; others keep place | a_narrow_pane_gets_one_letter_then_nothing_and_the_others_keep_their_place | COMPLIANT |
| Never displaces batch badge | it_never_displaces_the_batch_badge; the_top_row_with_every_badge_from_20_to_120_columns (snap) | COMPLIANT |
| Any source incl. global switch | project_rule.rs:396-400 (chat_local) | COMPLIANT |
| Follows the folder (/cd) | project_rule.rs:403-405 (chat_local false after move, true back) at app level | COMPLIANT (see S1) |
| Menu mark for a marked chat, picker unchanged | project_mark_tests (a_cloud_row_is_marked..., assignment unchanged), project_rule.rs open_menu test | COMPLIANT |
| Global mark wins; draft swap | the_global_mark_wins..., turning_the_global_switch_on_in_the_draft_swaps_the_mark | COMPLIANT |
| No project rule, no mark | no_project_rule_no_mark | COMPLIANT |
| No mark when global is the source | status_project_local_only is false when the global switch is on (project_rule.rs:359-364); the global mark shows instead | COMPLIANT |
| Statusline project prefix (P1 slice) | not changed here | n/a |

## Docs
- README.md and README.es.md: same sentence added in the same place, same content (badge, `L`, any source, /cd, menu mark, global wins). The "chat badge ... come in later versions" phrase was correctly trimmed in both. In sync.
- CHANGELOG [Unreleased] Added entry matches behavior (badge, `L`, left of ORCH or mode, not displacing batch, goes on /cd, mark only on project-only, global mark wins). Accurate.

## Adversarial review of the named risks
1. LOCAL disappears first on narrow panes: ALLOWED. Spec: `L` with one column, omitted with no room, "MUST NOT displace the mode badge, the ORCH badge or the batch badge". Drawing LOCAL last into the leftover room is exactly that. Tested at 11 and 12 columns.
2. Menu mark not refreshed when focus changes while the menu is open: no scenario requires it (the only mark scenario opens the menu then checks). The requirement text says "While the menu is open over a focused chat", and the menu survives a focus change (app_tests "the_focused_pane_exiting_moves_the_focus_and_keeps_the_menu"), so the mark can be stale until reopen. WARNING W2, not blocking.
3. `Set all tasks` row has no mark: the requirement names "a task row"; the aggregate label (`aggregate_label`) carries no global mark either. Consistent, not a violation. SUGGESTION S2: state this in the spec.

## Issues
CRITICAL: none.

WARNING
- W1: apply-progress.md does not use the strict-tdd "TDD Cycle Evidence" table (no triangulate/safety-net columns). Evidence is still verifiable from the tests.
- W2: menu mark is computed once at `open_menu` (src/app.rs:2794 via `with_project_local(self.status_project_local_only())`), so a focus change with the menu open (src/core/ai/menu.rs `project_local` field) leaves a stale mark. Either document it in the spec or refresh on focus change.

SUGGESTION
- S1: the "Follows the folder" badge scenario is tested through `chat_local` (app level), not as a full render before/after `/cd`; a render-level assertion would close the loop (src/app/app_tests/project_rule.rs:403-405).
- S2: add to the spec that `Set all tasks` is not marked, and that the mark applies to cloud CLI engines only (`is_cloud_cli`, src/core/ai/picker.rs:800), which is the same set refused by the rule today.

## Next
Ready for sdd-archive of P2 (no CRITICAL). P3-P6 tasks remain open by design.

---

# Verify report: Project engine policy, slice P3 (tasks 3.1-3.7)

Change: project-engine-policy (#658). PR #1044, branch feat/project-policy-p3 (stacked on #1042), head 2250be4e. Mode: openspec, Strict TDD. Scope: the repository file `.lzr/policy.toml`.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 4 WARNING, 5 SUGGESTION)

No input I could find lets the file loosen a rule, and every bad state of the file fails closed. The warnings are: control characters from the file reach the transcript (W1), the stored file state is shared per folder, so another chat's probe lifts a rule early (W2), a linked git worktree does not consult the main repository's file (W3), and the README names no version (W4).

## Evidence
- `cargo fmt --all -- --check`: clean. `cargo clippy --all-targets --locked -- -D warnings`: clean.
- `cargo test --locked` (CARGO_INCREMENTAL=0): lib 14836 passed, 0 failed, 3 ignored; every integration target ok. The 17 new tests (6 app, 3 core, 8 runtime) pass. No `.snap.new`.
- Tasks 3.1-3.7 are checked in tasks.md and match the code (`src/core/ai/config/repo_policy.rs`, `src/runtime/repo_policy.rs`, `Probed::policy`, `App::repo_policies`, `chat_rule`, `say_policy_problem`, `LocalOnlySource::RepoFile`).
- `target/` removed afterwards.

## Strict TDD compliance
apply-progress.md has a "TDD Cycle Evidence" table for P3 with Test file, Layer, Safety net, RED, GREEN, Triangulation and Refactor columns. It is not the checkmark layout of the module, but every field is present and checkable.

| Check | Result | Details |
|---|---|---|
| Evidence reported | OK | table present for 3.1-3.5; 3.6 and 3.7 are docs (n/a) |
| Tests exist for each code task | OK | 5/5 code tasks (3.1-3.5) have test files |
| RED confirmed | OK | all test files exist; RED is stated as compile failures (missing symbols), plausible for new files |
| GREEN confirmed | OK | all 17 tests pass on execution |
| Triangulation | OK | 3.1: 4 outcomes plus 9 failing shapes. 3.2: root, stop, outside git, nearest, false-goes-up. 3.3: 7 bad states plus the 4000-byte accept. 3.4: open, twice, cleared. 3.5: entry, global, none |
| Safety net | WARNING (minor) | 3.4 and 3.5 modify existing files (`folder.rs`, `local_only.rs`) and cite "14836 lib tests green at P2 base". P2's report counted 14818 at its head, so the figure is not the P2 base's. Not a real gap, but the number is unverified |

Assertion quality: no tautologies, no ghost loops. Value assertions throughout (`assert_eq!` on path and problem, exact system line, exact guidance). `a_file_only_refuses_it_never_selects_another_engine` asserts only `matches!(.., LocalOnly{..})` (a weak name for a narrow check, but it does assert the refusal). 0 CRITICAL, 0 WARNING.

Layers: unit (core/config, 3 tests), integration with temp dirs (runtime, 8), app (6).

## Spec compliance matrix (A repository file can only tighten, sources, selectable)
| Requirement / scenario | Test | Result |
|---|---|---|
| File in the repository root, named in refusal | runtime `a_file_at_the_git_root_is_found_from_a_subfolder`; app `a_local_file_refuses_a_cloud_engine_and_names_the_file` | COMPLIANT |
| Not above the git root | `the_search_stops_after_the_git_root` | COMPLIANT |
| Outside git, the folder only | `outside_a_repository_only_the_chat_folder_is_read` | COMPLIANT |
| A repository cannot loosen (entry + `false`) | `a_file_never_loosens_and_the_entry_and_the_global_switch_are_named_first` (entry wins the name, global wins the name); `no_file_or_a_false_file_changes_nothing`; `true_is_a_rule_false_and_a_missing_key_are_none` | COMPLIANT (the `false`-file case is covered in two layers, not as one scenario) |
| Unknown key fails closed, line once, refusal names file | `a_bad_file_says_so_once_and_the_chat_is_local_only`; `a_bad_file_fails_closed_and_names_the_problem` | COMPLIANT |
| Symlink and FIFO: nothing blocks, `not a regular file` | `a_symlinked_file_or_folder_is_not_followed`, `a_fifo_and_a_directory_do_not_block_and_fail_closed` | COMPLIANT |
| Problems list (`cannot be read`, `larger than 4 KiB`, `not valid TOML`, `ai.local_only: expected true or false`, `unknown key`) | parse tests plus runtime tests | `cannot be read` is UNTESTED (permission denied, see S1); the rest COMPLIANT |
| 4 KiB cap (4097 rejected, 4000 accepted) | `a_bad_file_fails_closed_and_names_the_problem` | COMPLIANT |
| Content never sent or logged | by construction (`RepoPolicy` holds path and a problem string) | COMPLIANT (source inspection only) |
| Once per folder set, repeated on a new set, fixed file lifts the rule | `the_line_comes_with_each_folder_set_and_a_fixed_file_clears_the_rule` | COMPLIANT (see W2 for the shared-state caveat) |
| Rule from the probe through `judged()` | none: the app tests build `Probed` by hand | PARTIAL (see S2) |
| Selectable / README in Spanish section: file, tighten only, deleting removes it, builds before P3 ignore it, version, #658 out of "Planificado" | README.md and README.es.md diff | COMPLIANT except the version (W4) |

## Adversarial review of the named risks

1. Can a repo file ever loosen a rule? No.
   - `parse_policy` returns `Ok(false)` for `false`, a missing key and an empty file; `find` maps that to `None` and keeps walking up, so a nearer `false` never hides a farther `true` or a failed parent.
   - In `chat_rule` (`src/app/local_only.rs`, around line 31-50) the file is the last `.or_else`, after the entry and the worktree's main-repo entry, and `local_rule(global, source)` still puts the global switch first. A `Some(RepoFile)` can only ever add a source. Under a user entry or the global switch the named source stays the entry or the switch (tested).
   - The `Unresolved` branch comes before the file, so an unresolvable folder with entries stays local.
2. Does every bad state fail closed?
   - Symlinked `.lzr` or `policy.toml`: `symlink_metadata` check, `not a regular file`. Tested.
   - FIFO and directory: `read_regular` opens with `O_NONBLOCK` and checks the handle. Tested, no hang.
   - Over 4 KiB: reads at most cap+1 and returns `TooLarge`. Tested at 4097.
   - Non-UTF-8: `not valid TOML`. Tested. Malformed TOML, unknown key at root and in `[ai]`, `ai` not a table, wrong type: all tested.
   - Permission denied: on `.lzr` (`Err(_)` other than NotFound gives `cannot be read`), on `policy.toml` (the `symlink_metadata` error falls to `read_regular`, `Unreadable`). Correct by reading; not tested (S1). Running as root would read the file, which is right.
   - Race between the probe and the read: `read_regular` opens without `O_NOFOLLOW`, so a swap to a symlink after the `symlink_metadata` check is followed. The handle check refuses a device or FIFO target. A swap to a regular file is parsed as if it were the file, which is no worse than editing it; a swap to a missing target is `Missing`, the same as deleting it. Nothing here loosens beyond what the file's owner can already do. S3 suggests `O_NOFOLLOW` for the final component.
   - A device node named `policy.toml`: `read_regular` returns `NotRegular`. OK.
3. Where does the search stop? `find` walks `folder.ancestors().take(WALK_LIMIT)` (64) and breaks after the directory equal to `git_root(folder)`; with no git root (`is_none_or`) it reads only the folder. `git_root` uses the same 64-level walk, and a symlinked `.git` is not a marker. So the search is bounded in both cases and stops exactly at the root, tested. In a linked worktree `.git` is a file, so the root is the worktree's own folder, not the main repository (W3).
4. A bare file named `.lzr`: `Ok(_) => return None`, so it is silently ignored (no `.lzr/policy.toml` can exist beneath it). I judge this acceptable (there is no policy file to fail), but it is untested and not in the spec (S1).
5. Valid `policy.toml` with `[ai]` and other keys: `unknown key: ai.<key>`, fails closed even when `local_only = false` is also present. Tested (`local_only = true` plus `extra`).
6. Follows `/cd`, pick and resume: the file is read in the probe (`judged`) for every `Purpose`, kept in `App::repo_policies` by resolved folder, and the notice is said in `on_open_probed` and `change_folder`. A deleted or fixed file removes the entry at the next probe of that folder (tested for pick). It lifts at that probe, so the notice is not skipped for the chat that moves; see W2 for the early lift.
7. README.md and README.es.md: same paragraph, same position, same facts (file, tighten only, order of naming, search up to the git root, read at folder set, 4 KiB, symlink not followed, fail closed with the line, builds before ignore it, `.lzr/*` plus `!.lzr/policy.toml`), and `#658` removed from "Planificado" in both. In sync. CHANGELOG [Unreleased] "Added" entry is accurate against the behavior.
8. "Older builds ignore it": the spec's "Selectable, stated in the README" requirement says the README must state "from which version each is enforced". P1's text is already released (1.60.0), but P3's README names no version. Not nameable before the release is decided. See W4.

## Issues

### CRITICAL
None.

### WARNING
- W1: Control and escape characters from an untrusted repo file reach the transcript. `RepoPolicy::notice` (`src/core/ai/config/repo_policy.rs:49-55`) cleans only the path, not `{problem}`; `parse_policy` builds `unknown key: ai.{key}` and `unknown key: {key}` (`repo_policy.rs:65-72`) from the file's own key names. A TOML quoted key may hold `\u001b[...`, a newline or a bidi override, up to 4 KiB, and `push_system_line` (`src/core/ai/chat/mod.rs:1634`) and the transcript renderer (`push_wrapped`, `transcript.rs:387`) do not strip them. A cloned repository can therefore inject terminal escapes or a fake multi-line system message into the chat. It does not loosen the rule, but it is untrusted content shown raw in a codebase that sanitizes engine text everywhere. Fix: pass the whole line (or the problem) through `clean`, and cap the key length shown. Add a test with a key holding `\u001b` and `\n`.
- W2: The file state is shared per resolved folder and replaced by any probe, including `Purpose::Cd`, `Confirm` and `Pick` previews that the user never confirms (`src/app/folder.rs` around line 247: `repo_policies.insert` or `remove` before the purpose is dispatched). Chat A in a folder under a bad or `true` file keeps its rule only until anyone probes that same folder after the file is deleted or fixed (chat B opening or `/cd`-ing there, or A's own unconfirmed `/cd` to the same path); then A is lifted without A having set its folder, and A never gets its notice. The spec says the rule is computed at the chat's folder set and kept until its folder changes again, and "applies at the chat's next folder set or the next start". The effect is the same direction as the file's owner's own action, so it is not an escalation, but it is earlier than the spec and it is a loosening path. Tightening early is harmless. Fix options: store the rule on the chat at its own folder set (the original design), or keep the entry only for folders actually adopted.
- W3: A chat in a linked git worktree (the task board's `<repo>-task-N-...` folders) searches only up to the worktree's own root (`inspect` makes the worktree the root, `workspace.rs:185-193`), not the main repository's, although P1 maps entries from the main repository through `Probed.main_repo`. If `.lzr/policy.toml` is committed, the worktree has it only when its commit contains it; if it is untracked, or the task branch predates it, the task chat is not local only while the main checkout is. Spec text ("up to and including the git root of the chat folder") reads as the worktree root, so this is spec-compliant, but it is inconsistent with the project-entry rule and with the intent of "the rule follows the project". Decide explicitly: either document that a worktree is judged by its own checkout, or also look in `Probed.main_repo` (tighten-only, so safe).
- W4: README (both languages) says "builds before this version ignore the file in silence" without naming a version; the spec requires the README to state "from which version each is enforced". The release is not decided, so a number cannot be written yet. Fill it at release or reword the spec. Not blocking P3 merge; blocks the release notes.

### SUGGESTION
- S1: Add tests for the untested bad states: permission denied on `policy.toml` and on `.lzr` (assert `cannot be read`, skip when running as root), a bare file named `.lzr` (state the intended result: no rule), and a device node.
- S2: No test shows the real probe fills `Probed::policy` (`src/runtime/folder.rs` `judged` calls `repo_policy::find`); the app tests fabricate `Probed`. A `runtime::folder` test with a temp repository holding the file would pin the wiring.
- S3: Open the policy file with `O_NOFOLLOW` (the final component) in `read_regular` or in the policy read, so the symlink check cannot be raced. Today the race only yields a parse of the swapped file, which fails closed or equals an edit.
- S4: Task 3.4 says "refusal and status name the file". Only the refusal guidance names the file; the status prefix stays `local only (project) · ` (P1 text). Either name the file there or fix the task wording.
- S5: A nested git repository inside a marked project (a clone or submodule under `/w/acme/vendor/x`) stops the search at its own `.git`, so a policy in the outer repository does not apply there. This is what the spec says; consider noting it in the README, since project entries do cover it.

## Next
sdd-apply for W1 (and W2/W3 if the owner agrees), then sdd-archive of P3. No CRITICAL, so archive is not blocked by this verify, but W1 is a security hardening item I recommend fixing before merging #1044.

## P3 delta verify (follow-up commit ae6a8fcc: W1, W2, W3, S1)

Head ae6a8fcc, PR #1044 now targets main (#1042 merged). `cargo fmt --check` and `cargo clippy --all-targets --locked -- -D warnings` clean; `cargo test --locked` 14843 passed, 0 failed, 3 ignored. Verdict: PASS WITH WARNINGS (0 CRITICAL, 2 WARNING open, 3 SUGGESTION). W1, W2 (main paths) and W3 are resolved; W4 stays for the release.

- W1 resolved. `RepoPolicy::notice` (src/core/ai/config/repo_policy.rs:51-66) now builds the whole line (path and problem) and passes it through `clean`, `drop_format` and a control-to-space map, so every untrusted byte is covered. `shown` (repo_policy.rs:91) cuts a key at `char_indices().nth(40)`, a char boundary, so it cannot panic or split a character; it cuts before cleaning, so a key of control characters shows shorter, which is harmless. Tests: hostile key (ESC, newline, BEL, U+202E) and long key.
- W2 mostly resolved. `repo_policies` is keyed by pane (src/app.rs:1259), probes fill only `probed_policies` (src/app/folder.rs:250), and `commit_repo_policy` (src/app/local_only.rs:61) runs in `change_folder` (folder.rs:113, so `/cd`, resume with a changed folder and pick), open (picker.rs:326), pick-same-folder (picker.rs:395) and Esc-keep (picker.rs:353). A preview or another chat's probe no longer changes a chat's rule. Findings:
  - WARNING W5: a resume whose stored folder equals the chat's folder returns early without committing (src/app/folder.rs:452-455). The chat keeps its old rule: a deleted or fixed file is not lifted (fails closed), but a file added since the chat's last folder set is not applied (fails open for that file) until the next real folder set. The spec lists resume as a folder set. Fix: call `commit_repo_policy` (and `say_policy_problem`) in that branch, as the pick-same-folder branch does.
  - SUGGESTION S6: Esc-keep with an `Err` probe and a refused `/cd` commit nothing, so the old rule stays (fail closed for a lifted file, and for a chat that never had a file there is no file rule; `mark_unresolved` only applies with user entries). Same for an unchanged `/cd` to the same folder (folder.rs:313). Acceptable, say so in the spec.
  - Commit of a stale probe: `probed_policies` holds the last probe to arrive for a path, not the one for a token, so two probes of one folder answered out of order could commit the older read. Only reads of the same file, a narrow window; the Cd/Confirm/Resume token checks stop stale folder sets themselves. WARNING-level only in theory, recorded as S7.
  - Pane close: `drop_folder_state` (folder.rs:479) does not remove `repo_policies` for the pane, and `probed_policies` is never pruned. Pane ids are never reused (src/core/layout.rs:109), so there is no stale reuse; it is a small leak. S8: remove the pane's entry in `drop_folder_state`.
  - A commit with no probe for the folder would remove the rule (fail open), but every production caller of `change_folder`, open and pick follows a probe of that same path inserted at folder.rs:250; I found no production path without one.
- W3 resolved. `judged` (src/runtime/folder.rs, `policy = find(&real).or_else(|| main_repo.and_then(find))`) reuses `find`, so the fallback has the same 64-level bound, git-root stop, symlink refusal, 4 KiB cap and non-blocking read. The main repository comes from `main_repo_of`, which verifies the link (the git dir must point back and sit under `worktrees/`), and the probe yields exactly one main repository, so there is no ambiguity (the multi-valued `main_repos` map is used for entries only). The worktree's own file is searched first; its `false` or absence falls through to the main one, so it only tightens, and a failed main file fails closed.
- S1 closed: tests for a bare `.lzr`, permission denied (skipped as root) and the real probe. Spec scenario for the worktree added.
- Regressions: none found. Names the file in the refusal, once-per-folder-set line and global > entry > file order are unchanged.
- Still open: W4 (README names no version), S2 closed, S3 (`O_NOFOLLOW`), S4 (status text), S5 (nested repos).

---

# Verify report: Project engine policy, slice P4 (tasks 4.1-4.4)

Change: project-engine-policy (#658). Slice: P4, PR #1046 (feat/project-policy-p4, stacked on #1044), commit ae7e13ff. Mode: openspec, Strict TDD.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 5 WARNING, 4 SUGGESTION)

No path found where a run, worker, retry, relaunch or override choice reaches a cloud engine after the chat moved into a local project, or when it was started from one. The warnings are test gaps on the boundary and three accepted-by-spec leaks of the coordinator and resume.

## Evidence

- `cargo fmt --all -- --check`: clean. `cargo clippy --all-targets --locked -- -D warnings`: clean.
- `cargo test --locked`: 14854 passed, 0 failed, 3 ignored. No `.snap.new`.
- P4 tests ran: 6 in `project_run`, 2 resume tests in `chat_folder`, 1 in `runtime/orchestra/tests.rs`.
- Tasks 4.1-4.4 are all `[x]`; code state matches.

## Strict TDD compliance

| Check | Result |
|---|---|
| TDD Cycle Evidence table in apply-progress | Present, all 4 tasks |
| Tests exist for each row | Yes |
| GREEN confirmed by a run now | Yes (14854 pass) |
| Triangulation | 4.1: 6 cases; 4.2: worker line plus run-end line; 4.3: marked and unmarked |
| RED at runtime | WARNING W1 (process): production code was written before a runtime RED. RED was proved afterwards by stubbing `tighten_run` to `None` and `run_rule` to the chat's rule (3 of 6 failed). Task 4.3 passed on arrival (coverage test, no behaviour change); acceptable and declared. |

Mutation check by me (reverted with `git checkout src`, tree clean):

| Mutation | Result |
|---|---|
| `LocalRule::or` returns `self` always | 2 tests fail (the move-out tests): bites |
| `run_rule` replaced by `chat_rule` at the relaunch roster (src/app/orchestra.rs:1024), the override choice (src/app/orchestra.rs:999) and the sweep roster (src/app/local_only.rs:164) | 14854 pass: NOT covered (W2) |
| `Some(_) => self.run_rule(id)` replaced by `chat_rule` in `turn_effect` (src/app/orchestra.rs:1447) | 14854 pass: NOT covered (W3) |

## Spec compliance matrix

| Requirement / scenario | Test | Result |
|---|---|---|
| Run keeps rule at start; stricter of start and current (`or`) | `a_run_started_in_a_marked_folder_stays_local_after_the_chat_moves_out`, `a_run_that_moved_into_a_marked_folder_and_out_stays_local` | COMPLIANT for `run_rule` itself; the consumers are partly untested (W2, W3) |
| Move into a marked project mid-run | `moving_into_a_marked_project_hands_the_run_a_refusing_roster` (app effect) plus `a_worker_stopped_by_the_project_rule_says_the_project_is_local_only` (runtime) | COMPLIANT, but the two halves are tested separately; no test joins `OrchLocalOnly` to the manager (W4) |
| Local workers go on; looser folder changes nothing | `moving_to_a_looser_or_equal_folder_changes_nothing_for_the_run`; sweep only judges by `refused_by_rule` | COMPLIANT |
| Move out does not loosen (worker refused naming the entry) | roster `LocalOnly { by: acme }` asserted for `Task::Code`; the refusal text itself is P1 | COMPLIANT |
| Resume from another pane | `a_conversation_stored_in_a_marked_folder_resumes_local_only` (+ unmarked twin) | COMPLIANT (stored rows count checked, nothing stored for the rule) |
| Global texts unchanged | existing `local_only_on` tests pass; `StoppedBy::Global` gives `local only is on` and `local only`, identical to before | COMPLIANT |
| README.md and README.es.md in sync, CHANGELOG | same place and content in both; CHANGELOG states the same behaviour plus the run-end line | COMPLIANT (see W5, S3) |

## Adversarial review

- **Same-boundary paths.** `chat_rule` remains only where the chat itself is judged (chat turn, compaction, coordinator turn, the new-run start). Every spawn, retry, relaunch, override choice and swept roster uses `run_rule` or the roster set by `stop_refused` (`live.run.set_roster`, plus `bar` for retries). No cloud path found.
- **`LocalRule::or`** (src/core/ai/config/projects.rs): returns `self` if it requires local, else `other`. Never looser than either input. It keeps the current rule's source when both are local, so the notice may name the new source instead of the start one: cosmetic.
- **`run_rules` staleness.** The entry is only read while the chat has a live run, and every coordinator turn, including a resume, rewrites it (src/app/orchestra.rs:1451). A stale entry can only be stricter or equal for a live run, so the failure direction is safe. It is never removed when a run ends (only with the pane): S1.
- **4.2 workers really stopped.** `stop_refused` calls `cancel_in` for queued and running workers, queued first, so a promoted worker is not one about to be cancelled; a worker mid-turn is cancelled (test uses `Script::Hang`). Barred workers cannot retry. Notice text is exactly `worker N: stopped: this project is local only` (spec). The run-end line `run ended: the project's local only rule stopped its last worker` is not in the spec: S2.
- **`OrchLocalOnly` now carries a `LocalRule`.** `refused_by_local_only(cfg, ..)` is `refused_by_rule(&global_rule(cfg), ..)`, so the global sweep is identical. The global sweep still judges by the global rule only, which is right: the project part already holds from the roster in place.
- **Risk (a) resume escape.** When the stored folder cannot be used, the conversation stays under the pane's folder. The spec says "the rule of the folder it resumes in", so this is compliant, but the stored conversation of a local project may then go to a cloud engine from an unmarked pane (W5). Storing a mark is forbidden by the spec.
- **Risk (b) lazy start rule.** For a run the app did not start, the first folder change uses the rule before the move as the start rule. Correct when the run was created in that chat folder; a run whose origin rule differs from the chat's earlier history is not recoverable without storing it. Accepted. A move that happens before any entry exists (a run adopted after the move) takes the later rule: low.
- **Risk (c) coordinator follows the current rule only.** A run started in a local project, then the chat moved out, lets the next coordinator turn go to a cloud `orchestrate` engine, which then reads the worker results of the local project. The spec (line 30, "the chat's rule") and D6 (spawns, retries, relaunches) allow it, so it is not a violation, but the README sentence "moving out of a local project never loosens a run" is stronger than the behaviour (W5).
- **Race.** Between `change_folder` and the runtime applying `OrchLocalOnly`, a spawn already in flight could start on a refused engine; the same window exists for the global switch. S4.

## Issues

### CRITICAL

None.

### WARNING

- W1 (process): GREEN before a runtime RED; RED proved afterwards by stubbing. Tests do bite for `tighten_run` and `or`.
- W2 (tests): the relaunch roster (src/app/orchestra.rs:1024), the override choice availability (src/app/orchestra.rs:999) and the sweep roster (src/app/local_only.rs:164) can regress to `chat_rule` with all 14854 tests green. These are the spec's "relaunch" and "run-scoped override" paths. Add an app test: run started in a marked folder, chat moved out, relaunch or override choice on a cloud engine is refused.
- W3 (tests): the continuation branch `Some(_) => self.run_rule(id)` in `turn_effect` (src/app/orchestra.rs:1447) is untested; it decides the roster of the next coordinator send of a live run.
- W4 (tests): no test joins `Effect::OrchLocalOnly` (project = true) to `RunManager::stop_refused` through `Chats::local_only_on` (src/runtime/chat.rs:1476); the `project` flag to `StoppedBy` mapping is untested end to end.
- W5 (docs and spec gap): README.md and README.es.md and the CHANGELOG say moving out never loosens a run and that a resumed conversation "is local only too". Both have exceptions: the coordinator turn follows the current rule only (risk c), and a stored folder that cannot be used leaves the pane's rule (risk a). Say so in the README, or decide in the spec that the coordinator turn of a run also takes `run_rule`.

### SUGGESTION

- S1: drop the pane's `run_rules` entry when its run ends, to remove the stale state.
- S2: add the run-end line text for the project cause to the spec (it exists in code, CHANGELOG and tests only).
- S3: the README does not mention the `run ended: ...` line that the CHANGELOG does.
- S4: note the in-flight spawn window in the design, as for the global switch.

## Next

`sdd-apply` for W2, W3, W4 (tests only) and the W5 wording, then `sdd-archive` once P5 and P6 land. No CRITICAL: P4 may merge after W2-W5 are accepted or fixed.

# Delta verify: P4 follow-up (commit 16b9df74, PR #1046)

Scope: `git diff e0d04697..16b9df74` as rebased (commit 16b9df74 on top of 3ce2bee2). Mode: openspec, Strict TDD.

## Verdict: PASS WITH WARNINGS (0 CRITICAL, 2 WARNING, 3 SUGGESTION)

W2, W3, W4, S1, S2 and W5 of the first P4 verify are closed. The owner-intent change (coordinator turns of a live run use `run_rule`) holds: no path found where a coordinator turn of a live run reaches a cloud engine after a move out of a local project, except the side runs listed in W6.

## Evidence

- `cargo fmt --all -- --check`: clean. `cargo clippy --all-targets --locked -- -D warnings`: clean.
- `cargo test --locked` (CARGO_INCREMENTAL=0): lib 14861 passed, 0 failed, 3 ignored; all other targets pass. Tree clean afterwards, `target` removed.
- Mutations (one at a time, `git checkout src` after each, full lib run):

| Mutation | Result |
|---|---|
| `run_rule` to `chat_rule`, override choice (src/app/orchestra.rs:1000) | 1 fails: `an_override_to_a_cloud_engine_is_refused_after_the_chat_left_the_project` |
| same, relaunch roster (src/app/orchestra.rs:1025) | 1 fails: `a_relaunch_after_the_chat_left_the_project_keeps_cloud_roles_refused` |
| same, `turn_availability` (src/app/orchestra.rs:1381) | 1 fails: `a_cloud_coordinator_turn_of_a_run_is_refused_after_the_chat_left_the_project` |
| same, continuation branch of `turn_effect` (src/app/orchestra.rs:1448) | 1 fails: `a_continuation_after_the_chat_left_the_project_keeps_cloud_roles_refused` |
| same, sweep roster in `stop_cloud_work` (src/app/local_only.rs:164) | 14861 pass: equivalent mutant (see below) |
| `run_rules.remove` on `Ended` deleted (src/app/orchestra.rs:587) | 1 fails: `the_start_rule_goes_when_the_run_ends` |
| `StoppedBy` mapping forced to Global in `RunManager::apply_policy` | 1 fails: `the_project_policy_of_the_app_stops_a_cloud_worker_with_the_exact_notice` |
| new `chat_submit` branch: `orch_run().is_some()` replaced by `false` | 1 fails: the coordinator refusal test |
| new `chat_submit` branch: `orch_run().is_some()` replaced by `true` | 14861 pass: NOT covered (W7) |

## Findings per item

- **W2 closed.** Override and relaunch each have a test that bites. The sweep claim is CONFIRMED: `stop_cloud_work` has one caller (src/app.rs:2913, only when the global switch turned on). Then `chat_rule` already requires local with the global source first (`local_rule` puts global first, src/core/ai/config/projects.rs:96-100), and `LocalRule::or` returns `self` when it requires local (projects.rs:89-91). So `run_rule == chat_rule` there: same roster, same `by`. Equivalent mutant.
- **W3 closed.** The continuation test bites on src/app/orchestra.rs:1448.
- **W4 closed.** `RunManager::apply_policy` (src/runtime/orchestra.rs:1797) is the glue `Chats::local_only_on` now calls (src/runtime/chat.rs:1486). The test calls it with the project rule and asserts the exact notice `worker 1: stopped: this project is local only` and `WorkerStatus::Cancelled`. Caveat: it calls `apply_policy` directly, not the `Effect::OrchLocalOnly` to `Chats` hop; that hop is now a one-line delegation, accepted.
- **Item 4 (owner intent).**
  - Can a coordinator turn of a live run reach a cloud engine after a move out? No. `turn_availability` uses `run_rule` (live run: stricter of start and now). Queue drains, resume, typed runs and the GitHub path all go through `turn_availability` (src/app/chat.rs:868/1003, run_resume.rs:180/298, typed_run.rs:229, github.rs:207). The start rule is written at every coordinator send (src/app/orchestra.rs:1452), so it cannot be stale-loose.
  - Refusal visible? Yes: the transcript gets the project text `claude: cloud engine, not used in this project (local only by ai.projects root /w/acme): pick a local engine in the menu (Ctrl+Space m)`, asserted exactly.
  - Composer text kept? Yes, `assert_eq!(composer(&a), "next")`; the branch returns before `send_text`, which is what clears it.
  - Bypass? Only the side runs in W6. No run: `run_rule` falls back to `chat_rule` (`a_cloud_coordinator_turn_without_a_run_follows_the_chat_rule`).
  - New line only in that case? By reading, yes: it needs `orch_run().is_some()` and `Availability::LocalOnly`; `push_system_once` avoids repeats. But the `orch_run` guard is not pinned by a test (W7). It also fires for a live run refused by the global switch (global text), which is consistent.
- **S1 closed** (removal on `Ended`, test bites). `drop_folder_state` already removed it with the pane.
- **S2 closed.** Spec requirement text now has the worker line, the run-end line and the coordinator rule, plus the scenario `Coordinator turn after moving out`. design.md D6 has a "Coordinator turns" bullet.
- **W5 closed.** README.md and README.es.md carry the same two additions in the same place: the coordinator-turn sentence and the resume exception (a stored folder that cannot be used leaves the pane's folder rule; matches src/app/folder.rs:455-470). The Spanish uses neutral forms ("se rechaza", "se olvida"), no voseo. CHANGELOG states the same two points accurately. Residual: S3 of the first verify (README does not mention the `run ended: ...` line) is still open.

## New findings

### WARNING

- W6 (bypass, side runs): compaction, digest and the summary draft of a live run use `chat_rule`, not `run_rule` (`side_availability`, src/app/compact.rs:53; `chat_availability`, src/app/summary.rs:43). After a move out of a local project, with a live run, the conversation (which holds worker results the coordinator received) can go to a cloud `summarize` or `chat` engine. The spec text only names coordinator turns, so this is a gap in the intent, not a spec violation. Decide: use `run_rule` there too, or document it.
- W7 (tests): the guard `chat.orch_run().is_some()` on the new transcript line (src/app/chat.rs:659) is not covered: replacing it with `true` keeps 14861 tests green. Without a live run the line would also appear for any LocalOnly refusal, where the hint on screen is meant to be the only signal. Add a test: a chat with no run and a refused engine pushes no system line.

### SUGGESTION

- S5: `LocalRule::or` keeps the current rule's source when both are local, so the notice may name the new source rather than the start one (cosmetic, carried over).
- S6: README does not mention the `run ended: the project's local only rule stopped its last worker` line (S3 of the first verify, still open).
- S7: the W4 test enters at `RunManager::apply_policy`; a test through `Chats::local_only_on` would join the last hop.

## Next

`sdd-apply` for W7 (one test) and a decision on W6; neither blocks the merge by the spec text. Then `sdd-archive` once P5 and P6 land.

---

# P5 Per-chat model calls (PR #1050, feat/project-policy-p5, stacked on P4)

Mode: Strict TDD. Verified at 54f5f34c. Verdict: **PASS WITH WARNINGS** (0 CRITICAL, 3 WARNING, 3 SUGGESTION).

## Evidence

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --all-targets --locked -- -D warnings` | pass |
| `cargo test --locked` | pass: 14869 lib tests, 3 ignored, integration suites green, no `.snap.new` |
| Tasks 5.1-5.3 | all `[x]`, match the code |
| TDD evidence | apply-progress P5 table present; 5.1 and 5.2 have runtime RED (4 and 2 failures), 5.3 is a declared characterization (passes on arrival, correct: the update check and detection listings were not changed) |

## Spec compliance (requirement "Per-chat model calls follow the chat's rule")

| Scenario or clause | Test | Result |
|---|---|---|
| GitHub in a marked project: only the unmarked chat offers `gh_` tools | `project_calls::the_github_family_is_offered_in_an_unmarked_folder_and_not_in_a_marked_one` (also a grant) | COMPLIANT |
| `/github` answers `GitHub tools are off in this project (local only by {source})` | `the_github_command_refuses_in_a_marked_folder_with_the_source` | COMPLIANT |
| Global switch keeps its text and wins | `the_global_text_wins_when_both_apply`; `ChatRequest.local_only` is `Some(User)` when both apply (`the_turn_carries_the_source_that_requires_local`) | COMPLIANT |
| Only `local = true` servers start, notice ends `(local only by {source})`, plain and loadout path | `external_tests::a_project_rule_starts_only_the_local_server_and_names_the_source`, `connectors::a_project_rule_names_the_source_in_a_loadout_refusal_too` (repository-file source) | COMPLIANT |
| Notice text equals the spec text | `config.rs:300-311` `mcp_refused_by`; same wording as the spec, user source keeps the old text (`mcp_refused_local_only`) | COMPLIANT |
| Update checks, llama-server build search, detection listings follow only the global switch | `update_checks_and_the_newer_build_ignore_the_project_rule`; `ai_detect` still reads `live.local_only()` | COMPLIANT |
| GitHub hint not shown in a marked folder | `the_github_hint_is_not_shown_in_a_marked_folder` | COMPLIANT |

## Mutation check (each applied, tests run, `git checkout src`)

| # | Mutation | Result |
|---|---|---|
| M1 | `offered_families`: `chat_rule(id).required()` to `ai.local_only()` | killed (family test) |
| M2 | `github_off`: always `None` | killed (2 tests) |
| M3 | `offer_tools`: request carries no source | killed (`the_turn_carries_the_source...`) |
| M5 | project notice text changed | killed (2 tests) |
| M8 | `github_hint` back to the global flag | killed |
| M9 | loadout path `narrowed`: `local_only: false` | killed (3 tests) |
| M10 | `Start::run` project branch disabled | killed (6 tests) |
| M4 | `offer_tools`: `run_rule` to `chat_rule` (src/app/tool.rs:761) | survives; equivalent in practice (see S1) |
| M6 | `narrow`: global flag instead of `chat_rule` (src/app/loadout.rs:66) | survives; equivalent (`offered_families` already removes Github before `narrow`) |
| M7 | `github_blocker`: `github_off(id).is_some()` to the global flag (src/app/github.rs:192-195) | survives; see W3 |

## Adversarial review: can a chat under a project rule reach GitHub or a cloud MCP server?

- **Plain chat turn.** `offer_tools` (src/app/tool.rs:758-787) builds the families from `offered_families` (chat rule, GitHub removed) and `request.local_only` from `run_rule(id).by()`. `Start::run` (src/runtime/chat/external.rs:276-320) filters on it, both on the plain path and the loadout path (`narrowed`), and retires servers a previous turn kept. A `Call::Github` is refused by `scope.offers` because the family is not in the turn's list (src/runtime/tools/host.rs:866).
- **Orchestrator.** The coordinator turn takes `Toolset::Orchestrator.families()` (src/app/orchestra.rs:1436), which has no GitHub. MCP servers start only from `Chats::send` (src/runtime/chat.rs:1049); neither coordinator nor workers go through `Externals`. Workers get `github_read: false`, `connectors: None` (src/runtime/orchestra.rs:1986-2008) and the worker toolsets have no GitHub family (src/core/ai/orchestra/mod.rs:115-129). P4's `run_rule` therefore needs nothing more here. No path found.
- **Resume and `/cd`.** Both end in `change_folder` (src/app/folder.rs:102), which ends the GitHub grant and recomputes the rule at the next turn; the MCP set of the next turn is filtered and the cloud servers retired. No path found.
- **`/github`.** `github_submit` computes the project refusal first (src/app/github.rs:140, 155-157); the grant path rechecks with `github_blocker`. `probe_hint` (src/app/github.rs:329) still runs `git` on the local folder (reads `origin`, calls no service), which is fine.
- **Late refusals in the tool host (the implementer's flag).** `ToolHost::set_local_only` (src/runtime/tools/host.rs:359; fed at src/runtime.rs:484 and :514) and the late checks at host.rs:799, 864, 1375 read only the global flag. Classification: **not reachable today, latent**. A chat's rule changes only at a folder set (`change_folder`, `on_resume_probed`, repository file read at the probe), and `ChatState::folder_busy` (src/core/ai/chat/folder.rs:335-340) refuses a folder change while the model answers, while an approval is pending, while a command runs, and while compaction or digest run. The app never reloads `[[ai.projects]]` (no watcher, `resolve_projects` only at start). So a turn that listed GitHub or a cloud server in an unmarked folder cannot be moved into a local project while it runs. This breaks as soon as something recomputes a rule mid-turn: task 6.3 (design D4: "every open chat's rule is recomputed" after a menu save). See W1.
- **Global behaviour and texts.** `ChatRequest.local_only` and `Start.local_only` are `Option<LocalOnlySource>`; `Some(User)` gives `mcp_refused_local_only` and `GITHUB_OFF_LOCAL_ONLY` unchanged (config.rs:300-322); the existing global tests (`local_only_notice`, `local_only_starts_the_local_server...`, `turning_local_only_on_between_turns...`) pass with the new type. The bytes an engine receives do not depend on the field (no adapter reads it).
- **Docs.** README.md and README.es.md carry the same sentence in the same place (P5 text replaces "not covered yet"; Spanish is neutral with "tu" forms, the code strings stay in English); CHANGELOG states the same behaviour and names both sources; spec and tasks updated (5.1-5.3 checked, notice text added to the spec).

## Issues

### CRITICAL

None.

### WARNING

- W1 (latent, fix before P6): the tool host's late refusals (src/runtime/tools/host.rs:799, 864, 1375) and `set_local_only` (src/runtime.rs:484, 514; src/runtime/tools/host.rs:359) know only the global switch, so the project rule is enforced only at turn start. Safe today because a rule changes only while the chat is idle (src/core/ai/chat/folder.rs:335-340), but 6.3 will recompute rules of open chats, possibly mid-turn. Before 6.3: carry the source (or a per-pane rule) in the turn scope, or have 6.3 refuse or defer a recompute for a busy chat. No test pins the invariant "a rule never changes while a turn runs"; add one now.
- W2 (display): `start_servers` (src/app/loadout.rs:174-180) builds the chip's server count with `ai.local_only()`, so the tile chip of a chat under a project rule counts cloud servers that will not start. It is not a data path (the start itself is filtered), but the chip says the opposite of the notice. Use `chat_rule(id).required()` there. `connectors_notice` (src/app/loadout.rs:208) is for task launches and stays global by design.
- W3 (tests): the P5 tests do not exercise the move path end to end (a chat that offers GitHub, `/cd` into a marked project, next turn has no family and a refused server) and `github_blocker` (src/app/github.rs:192-195) survives mutation M7; the grant is also protected by `github_folder_moved`, so it is defence in depth, but it is untested. Add one app test for the `/cd` and one for the resume.

### SUGGESTION

- S1: `offer_tools` takes `run_rule(id)` for the MCP source (src/app/tool.rs:761) and `chat_rule(id)` for the families; mutation M4 survives because coordinator turns start no external servers. Harmless and stricter, but a comment saying why would stop a later reader from "fixing" it.
- S2: the menu's MCP probe and Google link (src/app/connector.rs:122, `refuses_mcp_server`) follow only the global switch. They are explicit user actions in the app-wide menu, not a chat call, which fits the spec; say so in the README or the design (D8) so it is a decision, not an omission.
- S3: the once-only refusal memory (`refusal_is_new`, src/runtime/chat/external.rs) compares names only, so a chat that was local by the global switch and then by a project says nothing new with the new source. Cosmetic.

## Next

No CRITICAL: P5 may merge once W1-W3 are accepted or scheduled (W1 must be settled before P6 task 6.3). Then `sdd-apply` for P6 (optional) or `sdd-archive`.
