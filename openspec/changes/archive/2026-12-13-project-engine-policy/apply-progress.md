# Apply progress: Project engine policy

## P1, P1b (merged, released in 1.60.0)

Tasks 1.1-1.10 done.

## P2 Badge and menu mark (PR feat/project-policy-p2)

Mode: Strict TDD. Tasks 2.1-2.4 done.

| Task | RED | GREEN | Refactor |
|---|---|---|---|
| 2.1, 2.2 | `src/ui/components/chat/local_tests.rs` (compile failure: `ChatView::local` missing), plus the `chat_local` app test | `ChatView::local`, `draw_local_badge`; `App::chat_local`; wired in `src/ui/mod.rs` | `draw_orch_badge` and `draw_batch_badge` return the column they end at, so LOCAL draws last in the room left over |
| 2.3 | `src/core/menu/project_mark_tests.rs`, app test over `open_menu` (`with_project_local` and `chat_local` missing) | `task_label_in`, `AiMenu::project_local`, `MenuState::with_project_local`, `OFF_PROJECT_MARK` kept whole by `fit` | `task_label` is a wrapper over `task_label_in` |
| 2.4 | n/a | README.md and README.es.md, CHANGELOG | none |

Deviations: none. The #668 S2 dependency (menu task rows with the global mark) is present, so 2.3 is done. The `Set all tasks` aggregate row is not marked (the spec names task rows only).
Draw order: LOCAL is drawn after the batch badge and takes only the room left of ORCH/mode and right of the batch badge, so it never displaces any of them.

### P2 follow-up (verify W2, S2)

- W2: the open menu's project mark went stale after a focus move, pane exit or `/cd`. RED: `the_open_menu_mark_follows_the_focus_and_the_folder` (src/app/app_tests/project_rule.rs) failed on the shell-focus step. GREEN: `App::update` recomputes the mark on the open menu after every event (`MenuState::set_project_local`).
- S2: the spec now says the mark is for cloud CLI task rows only, never `Set all tasks`, and that it follows the focused chat.

## P3 Repository file `.lzr/policy.toml` (PR feat/project-policy-p3, stacked on P2)

Mode: Strict TDD (`cargo test --locked`). Tasks 3.1-3.7 done. Production lines: about 211 added, 11 changed (tests, fixtures and docs excluded).

### TDD Cycle Evidence

| Task | Test file | Layer | Safety net | RED | GREEN | Triangulation | Refactor |
|---|---|---|---|---|---|---|---|
| 3.1 parse | `src/core/ai/config/repo_policy/tests.rs` | Unit (pure) | n/a (new file) | Compile failure: `parse_policy`, `RepoPolicy` missing | `parse_policy`, `RepoPolicy` (3/3) | true / false / no key / empty, plus 9 failing shapes (type, unknown key at root and in `[ai]`, `ai` not a table, not TOML) | none needed |
| 3.2 search | `src/runtime/repo_policy/tests.rs` | Integration (temp dirs) | n/a (new file) | Compile failure: `find` missing | `find` walks to and including the git root, folder only outside git | git root hit from a subfolder, stops after the root, outside git, nearest wins, `false` goes on up | `failed` closure takes `&str` |
| 3.3 read | `src/runtime/repo_policy/tests.rs` | Integration | n/a | same compile failure | `read_in` over `read_regular` (4 KiB cap) | symlinked file, symlinked `.lzr`, FIFO, directory, 4097 bytes, invalid UTF-8, 4000-byte comment accepted | none |
| 3.4 notice | `repo_policy/tests.rs` (core), `src/app/app_tests/repo_policy.rs` | Unit + App | 14836 lib tests green at P2 base | Compile failure: `Probed::policy`, `notice` missing | `RepoPolicy::notice`, `say_policy_problem` at open and in `change_folder`; guidance names the file via `LocalOnlySource::RepoFile` | open, `/cd`-style folder set twice (two lines), a fixed file clears it | none |
| 3.5 only tightens | `src/app/app_tests/repo_policy.rs` | App | same | same compile failure | `chat_rule` takes the file last (global, then entry, then file) | file under an entry, under the global switch, `None` and local; availability stays `LocalOnly`, never selects an engine | none |
| 3.6 #431 | n/a | docs | n/a | n/a | README ignore rule `.lzr/*` + `!.lzr/policy.toml` (issue 431 introduced the private `.lzr/` folder; this repo's `.gitignore` ignores all of it and is untouched) | n/a | n/a |
| 3.7 docs | n/a | docs | n/a | n/a | README.md and README.es.md (same order), #658 out of "Planned", CHANGELOG | n/a | n/a |

Final run: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` (14836 lib tests passed, 3 ignored) all pass; no `.snap.new`.

### Design notes

- The file is read in the folder probe (`Probed::policy`, `src/runtime/folder.rs`) and kept in `App::repo_policies` keyed by the resolved folder; each probe replaces the entry, so deleting or fixing the file lifts the rule at the next folder set. `chat_rule` stays pure. Same shape as P1's `main_repos`, except an absent file removes the entry (a rule that is gone must not stay).
- The system line is added where a folder is set: open (`on_open_probed`) and `change_folder` (`/cd`, pick, resume), before the P1 line `local only in this project (...)`.
- The source order is global, entry, file (spec); the file's label is its absolute path.

### Deviations

- None from the spec. Open point: the README says builds before this one ignore the file, without a version number (the release is not decided yet).

### P3 follow-up (verify W1-W3, S1)

| Item | RED | GREEN | Triangulation |
|---|---|---|---|
| W1 untrusted key in the notice | `repo_policy/tests.rs`: `a_hostile_key_reaches_the_notice_without_control_or_format_characters` and `a_long_key_is_cut_in_the_notice` failed (ESC, newline, U+202E and BEL reached the line; 500-char key shown whole) | `notice` passes the whole line through `clean`, `drop_format` and a control-to-space map; `shown` cuts a key to 40 characters | ESC + newline + BEL + bidi in one key; long key |
| W2 policy only at the chat's own folder set | `a_preview_or_another_chats_probe_does_not_lift_the_rule_of_a_chat` failed (a preview or another chat's probe lifted the rule) | probes fill `probed_policies`; `commit_repo_policy` moves it into `repo_policies` (by pane) at open, pick, `/cd`, resume | Cd, Confirm, Pick, Open previews from the chat and from another chat; the chat's own `apply_folder` then lifts it |
| W3 linked worktree | `a_linked_worktree_takes_the_file_of_its_main_repository` failed (`policy` was `None`); spec scenario added | `judged` falls back to `find(main_repo)` | main repo's file; worktree's own file wins |
| S1 | `a_regular_file_named_lzr_is_no_rule`, `a_file_or_folder_that_cannot_be_read_fails_closed` (skipped as root, drop guard restores modes), `the_probe_reads_the_repository_file_of_the_folder` (real probe) | pass with the existing code (coverage gaps, not behaviour changes) | file and folder permission denied |

Production change: about 45 added lines. fmt, clippy `-D warnings` and `cargo test --locked` (14843 lib tests) pass. W4 (README version) is left for the release PR.

### P3 follow-up 2 (delta verify W5, S8)

| Item | RED | GREEN |
|---|---|---|
| W5 resume to the same folder | `a_resume_to_the_same_folder_applies_a_file_added_since` (src/app/app_tests/chat_folder.rs) failed: the chat was not local only after the resume | the same-folder branch of `on_resume_probed` calls `commit_repo_policy` and `say_policy_problem` (line once) |
| S8 cleanup | `dropping_the_folder_state_forgets_the_pane_policy_and_unused_previews` failed: the pane's policy and an unused staged folder stayed | `drop_folder_state` removes the pane's `repo_policies` entry and keeps only staged folders some chat is in (a staged folder is probed again right before it is used) |

About 18 production lines. fmt, clippy `-D warnings` and `cargo test --locked` (14845 lib tests) pass.

## P4 Orchestrator runs, folder changes, resume (PR feat/project-policy-p4, stacked on P3)

Mode: Strict TDD (`cargo test --locked`). Tasks 4.1-4.4 done. Production lines: about 112 added, 18 changed (tests, fixtures and docs excluded).

### TDD Cycle Evidence

| Task | Test file | Layer | Safety net | RED | GREEN | Triangulation | Refactor |
|---|---|---|---|---|---|---|---|
| 4.1 run keeps its rule | `src/app/app_tests/project_run.rs` | App | 14848 lib tests green at the P3 base | Compile failure (`App::run_rule`, `Effect::OrchLocalOnly::project` missing); then, with `tighten_run` stubbed to `None` and `run_rule` to the chat's rule, 3 of 6 failed at runtime (the roster not handed over, the rule lost after moving out) | `App::run_rule`, `run_rules` (recorded at a run's start and on each folder change), `LocalRule::or`; relaunch, override choice and the swept roster use `run_rule` | started marked then moved out; moved in then out; no run; moved to looser; already local | `OrchLocalOnly` carries the `LocalRule` instead of the config |
| 4.2 `/cd` stops cloud workers | same + `src/runtime/orchestra/tests.rs` | App + runtime | same | Compile failure (`StoppedBy`, `stop_refused` missing) | `App::tighten_run` from `change_folder` emits `OrchLocalOnly { project: true }`; `RunManager::stop_refused(by)`; notices `worker N: stopped: this project is local only` and `run ended: the project's local only rule stopped its last worker` | worker line and run-end line; global texts unchanged (existing tests) | `local_only_on` is a wrapper over `stop_refused(Global)` |
| 4.3 resume | `src/app/app_tests/chat_folder.rs` | App | same | Passes on arrival: the resume already goes through `restore_folder` and `chat_rule` (P1, P3); coverage test, no behaviour change | none needed | marked stored folder; unmarked stored folder | none |
| 4.4 docs | n/a | docs | n/a | n/a | README.md and README.es.md (same place, same order), CHANGELOG | n/a | n/a |

Final run: `cargo fmt --all -- --check`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` (14854 lib tests passed, 3 ignored) all pass; no `.snap.new`.

### Design notes

- The run's start rule lives in `App::run_rules` by pane: written at a new run's start (a continuation keeps the stricter of the stored and the current one), and on each folder change while a run is live (lazily, from the rule before the move, for a run the app did not start, such as a resumed one). It is only read while the chat has a live run, and is dropped with the pane's folder state. Nothing is stored on disk.
- `tighten_run` runs in `change_folder`, so open, `/cd`, pick and resume all take the same path. It emits `OrchLocalOnly` only when the run's rule did not require local and the new one does; the run manager sweeps queued and running workers on engines `refused_by_rule` names, and moving to a looser folder emits nothing.
- The coordinator turn itself follows the chat's current rule (`turn_availability`), as in P1: D6 speaks of spawns, retries and relaunches.

### Deviations and risks

- None from the spec. A stored folder that cannot be used (unavailable, or the chat is busy at the resume) leaves the conversation in the pane's folder; its rule is that folder's. Judging the stored path's own entry in that case would need a stored mark on the chat, which the spec forbids (nothing stored), so it is left as is.

### P4 follow-up (verify W2-W5, S1, S2, risk c)

Mutation evidence (each mutation applied, the tests run, the mutation reverted):

| Item | Test (`src/app/app_tests/project_run.rs` unless noted) | RED / mutation result |
|---|---|---|
| W2 override gate | `an_override_to_a_cloud_engine_is_refused_after_the_chat_left_the_project` | `run_rule` -> `chat_rule` in `choose_override`: fails |
| W2 relaunch roster | `a_relaunch_after_the_chat_left_the_project_keeps_cloud_roles_refused` | `run_rule` -> `chat_rule` in the `Relaunch` roster: fails |
| W2 swept roster (`stop_cloud_work`) | none possible | equivalent mutant: that code runs only with the global switch on, so `chat_rule` and `run_rule` both give the global source; the call keeps `run_rule` for consistency |
| W3 continuation | `a_continuation_after_the_chat_left_the_project_keeps_cloud_roles_refused` | `run_rule` -> `chat_rule` on the `Some(_)` branch of `turn_effect`: fails |
| W4 effect to run manager | `src/runtime/orchestra/tests.rs::the_project_policy_of_the_app_stops_a_cloud_worker_with_the_exact_notice`, through the new `RunManager::apply_policy` that `Chats::local_only_on` now calls | forcing `by` to Global: fails (notice text differs) |
| Risk c coordinator turns | `a_cloud_coordinator_turn_of_a_run_is_refused_after_the_chat_left_the_project`, `a_cloud_coordinator_turn_without_a_run_follows_the_chat_rule` | real RED: the turn was sent to `claude` (`OrchestrateSend`); then `turn_availability` takes `run_rule`; mutating it back fails |
| Risk c visible refusal | same test | after the fix the refusal was silent (the live run's hint covers the engine guidance), so `chat_submit` writes the guidance line in the transcript (live run and `LocalOnly` only), composer kept |
| S1 | `the_start_rule_goes_when_the_run_ends` | real RED (entry stayed); removing the `run_rules.remove` on `Ended` fails it |

Docs: spec (run-end line, worker line, coordinator-turn rule, new scenario `Coordinator turn after moving out`), design D6 (coordinator turns), README en/es and CHANGELOG (coordinator included; the stored-folder exception named).

### P4 follow-up 2 (delta verify W6, W7, S6)

| Item | Test (`src/app/app_tests/project_run.rs`) | Evidence |
|---|---|---|
| W6 side runs and summary | `side_runs_and_the_summary_of_a_live_run_stay_local_after_the_chat_left_the_project`; `side_runs_and_the_summary_without_a_run_follow_the_chat_rule` | RED at runtime (both availabilities were `Ready` on claude); `side_availability` and `chat_availability` now take `run_rule` (which is `chat_rule` with no live run) |
| W7 guard | `a_refused_send_without_a_run_adds_no_system_line` | mutating the `orch_run().is_some()` guard in `chat_submit` to `true` fails it; reverted |
| S6 | n/a | README (both languages) names the `run ended: ...` line |

Visible notice: the summary draft already gives `cannot_summarize` with the guidance; a refused compaction or digest sends nothing and adds no line, as under the global switch (they are not user actions, and the turn itself is refused visibly).

## P5 Per-chat model calls (PR feat/project-policy-p5, stacked on P4)

Mode: Strict TDD (`cargo test --locked`). Tasks 5.1-5.3 done. Dependency check: #668 S5 and S6 are in `origin/main` (the global `local_only` already gates the GitHub family, `/github`, `Start::run` and the update check), so P5 only swaps the global bool for the chat's rule at each per-chat point.

### TDD Cycle Evidence

| Task | Test file | Layer | Safety net | RED | GREEN | Triangulation | Refactor |
|---|---|---|---|---|---|---|---|
| prep (behaviour-preserving) | existing suites | n/a | 14854 lib tests green at the P4 base | n/a | `ChatRequest.local_only` and `Start.local_only` are `Option<LocalOnlySource>` (the rule's source) instead of a bool; notice stub `mcp_refused_by` returned the old text | suite stayed green | n/a |
| 5.2 MCP set | `src/runtime/chat/external_tests.rs`, `external_tests/connectors.rs` | Integration (fake servers) | same | 2 failed at runtime against the stub (old global text, no source) | `mcp_refused_by`: project text ending `(local only by {source})`, user keeps the old text; both the plain and the loadout path | project entry and repository file sources; loadout path | `narrowed` takes `Option<&LocalOnlySource>` |
| 5.1 GitHub | `src/app/app_tests/project_calls.rs` | App | same | 4 failed at runtime (family offered, `/github` already-on line instead of the refusal, hint shown, request without source) | `offered_families`, `github_off`/`github_blocker`, `github_hint`, `narrow`, `loadout_view_lines` read `chat_rule`; the turn request carries `run_rule(id).by()` | marked, unmarked, grant, global first | `github_off_by` in config |
| 5.3 app-wide calls | same file | App | same | passes on arrival (characterization): `update_check_on` and the llama-server build check read the global switch only | none needed | project rule on: check and ask still happen; global on: they stop | none |

Production lines: about 75 added, 20 changed (tests, fixtures and docs excluded).

### Deviations and risks

- None from the spec. The host's late refusals (a turn that started before the rule changed) stay on the global flag: a chat's rule only changes with its folder, and `/cd` ends the GitHub grant and restarts the MCP set, so no turn lists the family or a cloud server under a project rule.
- The CLI model listings of detection (`ai_detect`) were read, not changed: they follow `live.local_only()` (the global switch) as the spec asks.


### P5 follow-up (verify W1-W3, S1, S2)

| Item | Test | RED / mutation |
|---|---|---|
| W1 invariant | `a_busy_chat_cannot_take_a_folder_so_its_rule_stays` (project_calls.rs) | no code change; mutation: dropping the busy refusal in `cd_submit` fails it. Design D8 says P6 6.3 must defer a busy chat or move the host's late refusals to the per-chat rule |
| W2 chip | `the_chip_counts_only_the_servers_a_project_rule_lets_start` (loadout.rs) | real RED: `ro +2 mcp` where `ro` was expected; `start_servers` takes the pane and reads `chat_rule` |
| W3 move path | `a_chat_moved_into_a_marked_project_loses_github_and_refuses_the_command` | mutation M7 (`github_blocker` reading `ai.local_only()`) fails it; `github_blocker` is `pub(super)` for the test; the move is `apply_folder` (the confirm step of `/cd` is covered by chat_folder tests) |
| S1, S2 | n/a | comment at `offer_tools`; D8 note on the menu probe and Google link |


## P6 Menu row `This project` (PR feat/project-policy-p6, from `origin/main`)

Mode: Strict TDD (`cargo test --locked`). Tasks 6.1-6.3 done. Q6 option (b) chosen by the owner on 2026-12-13; Q7 stays (a).

### Spec decisions (6.1)

- Place: last row of the **Chat** tab, not under `Local only`: the Models tab is the tallest view (`VIEW_BODY`), so a row there grows the popup of every tab and moves the smallest terminal that shows it (about 60 snapshots). The Chat tab has room.
- Value: `no rule` / `local only` (the draft has an entry that names exactly the project root, matched by resolved place); `no git project` for a shell pane, a chat with no folder or a folder outside git (and for HOME itself, a dotfiles repository), with the footer `This project: focus a chat inside a git repository` on a flip.
- A rule the entry cannot undo (repository file, wider entry, unresolved folder) leads the value: `local only by {the repository file|another entry|an unresolved folder} · no entry|entry on`. The entry can still be added or removed; the chat stays local. The global switch is not repeated.
- Write: root as the absolute resolved path (the main repository for a linked worktree); on adds the entry or sets `local_only = true` in the entry that names the root; off removes the entries that name it and are not `local_only = false`.

### D8 decision (6.3)

Defer, by refusing the save. The late refusals of the tool host read one app-wide flag; moving them to a per-chat rule needs a per-turn cell, an effect and a map by pane, and an MCP set already started would stay up. `project_save_refused` judges every open chat against the draft entries and refuses (`not saved: a chat in this project is busy ({reason}); try again when it is idle`, menu stays open, nothing written) when a chat that is not local would become local and `folder_busy` says it is busy. A save that only loosens is never refused. Design D8 records it.

### TDD Cycle Evidence

| Task | Test | Layer | RED | GREEN | Triangulation |
|---|---|---|---|---|---|
| 6.2 write path | `config_edit::tests` (12 new: missing file, append after last entry, twice, flip false in place, no key, remove, duplicates, last entry removes array and empty `ai`, absent no-op, comment-only file, CRLF, wrong shape) | pure | 10 failed at runtime (stub `ConfigEdit::project` fell into the key path: `NotATable` / `[ai.projects]` written) | `project_entry` in `apply_edit`, `take_head` extracted | blank-line cases corrected to what TOML keeps |
| 6.2 entries | `config/projects/tests.rs::menu_row` (7) | pure | 5 failed (stubs returned false / no-op) | `project_on`, `set_project`, `project_edits` | exact vs under vs above, `~` entry matched by place, flip there and back |
| 6.2 row | `menu/project_row_tests.rs` (10) | menu | 7 failed (empty value) | `ItemKind::Project`, `AiMenu::project_value/toggle_project`, `cycle`, `edits` | every cycle key, Enter not repeating (mutation: removing the arm fails), focus change keeps the draft |
| 6.2 probe | `runtime/folder/tests.rs` (2) | runtime, temp dirs | 1 failed (`None`) | `Probed.project_root` | plain repo, linked worktree, outside git, HOME repo (mutation: removing the filter fails) |
| 6.2/6.3 app | `app_tests/project_menu.rs` (9) | app | 9 failed (no facts, no refusal, no retighten) | `project_facts`, `chat_project`/`chat_rule_in`, `project_save_refused`, `retighten_runs`, `project_roots` | wider entry, repo file, global not repeated, busy refused then idle, loosen never held (mutation `tightens = true` fails), two chats under one root, live cloud worker stopped (mutation: dropping `retighten_runs` fails) |
| 6.2 file | `config_write` (2) | runtime, temp dir | passes on arrival (characterization of the integration) | n/a | round trip through `Config::parse`, wrong shape and parse error give footer texts |
| UI | `snapshot_this_project_row_names_the_repository_file` (62 and 36 columns) | TestBackend + insta | new | n/a | the rule that holds comes first, so the narrow cut drops the entry state |

Existing tests changed for the new fifth row of the Chat tab: row counts, wrap order, 4 Chat snapshots.

Production lines: about 430 added and 48 removed in `src/` outside tests (344 added without comments and blank lines). Over the 150-250 estimate because the write path (a new array-of-tables edit, about 100) and the app refactor of `chat_rule` were not in it. Kept as one PR (under 400 net); the split would have been write path then row and app.

### Deviations and risks

- Row on the Chat tab, not the Models tab (reason above).
- An inline `projects = [{...}]` or a non-table `ai` is refused with a footer text (not rewritten).
- The comment-only removal case keeps the blank line that belongs to the next entry.
- The global-switch turn-on sweep is untouched; `retighten_runs` skips a chat whose new rule is the global source.

### P6 follow-up (verify W1-W3, S1)

| Item | Test | RED |
|---|---|---|
| W1 second flip | `the_menu_ignores_input_until_the_answer_of_its_save_arrives` | failed at runtime (`no rule` instead of `local only`); keys are ignored while `SaveFor::Menu` is pending (`a_double_s...` test updated to the new rule) |
| W1 busy at answer | `a_chat_that_became_busy_before_the_answer_keeps_its_rule` | failed (chat became local); `close_menu(Saved)` rechecks, keeps the old entries and says `saved, but not applied: ...` |
| W2 | `removing_the_last_entry_keeps_an_explicit_ai_header_and_its_comments`, `comments_above_a_removed_entry_move_to_the_next_one` | header and comments lost; now only an implicit `ai` goes, comments above a removed entry move to the next entry or the end of the file |
| W3 | `a_repository_above_home_is_not_a_project` | failed (root was the ancestor of HOME); filter is `!home.starts_with(root)` (covers `/`) |
| S1 | README en/es Chat tab list | n/a |
