# Apply progress: remote-git

## S1d (stacked on S1c, PR against `feat/remote-git-s1c`)

Done (items 1 to 3 and 4b, 4c of the judgment-day round):

- `Vetted` token and typed steps in `src/runtime/tools/git/net.rs`; `NetCtx` is built through `NetCtx::new(NetSetup)`.
- `src/core/ai/tools/git/remote/resolve.rs`: `Resolver` trait, `SystemResolver`, `is_local`.
- Pin: `Ssh.pin` in `env.rs` (`-o HostName=<ip> -o HostKeyAlias=<name>`), `http.curloptResolve` for https (needs git 2.37, else `NetFault::NoPin`).
- `NetFailure::LocalAddress` and `NetFailure::ObjectsTooMany` with their notices.
- Objects walk once in `vet`; per call only `identity_of` (objects and pack inode, alternates).
- `exec` vets git, ssh and the ssh config; `NetScratch::create` vets the scratch parent.
- `fetch.fsckObjects=true` in `NET_HARDENING`.

Tests are in `net/tests.rs` (fake resolver, fake ssh, no DNS) and `resolve.rs`.

Remaining (not done, the slice reached its size budget): 4a `getpwuid_r`, 4d fail-closed ssh `Include`, 5a and 5b fixes (both suspects confirmed from git-config(1) and ssh(1)).

Known flake: `sweep_leaves_a_locked_scratch_alone` can see a flock held by a process a parallel test forked; the final sweep now retries for 2 s.

## S1e (stacked on S1d)

Round-2 items 1 to 6 done with strict TDD (tests first, failures recorded, then the fix). See `tasks.md` section S1e. Deferred (now S1h, not S1f): `getpwuid_r`, fail-closed ssh `Include`, relative `include.path`, `/etc/ssh/ssh_config` vetting. S1f became the object-store isolation (design section 11).

## S1f (stacked on S1e, PR against `feat/remote-git-s1e`): store, fetch side, removals

Mode: Strict TDD. Tasks 10.1 to 10.7 done.

### TDD Cycle Evidence

| Task | Test file | Layer | Safety net | RED (seen failing at runtime) | GREEN | TRIANGULATE | REFACTOR |
|------|-----------|-------|------------|-------------------------------|-------|-------------|----------|
| 10.4 `store_files`, `set_tip_argv`, `repack_argv` | `remote/mod.rs` | Unit | 74/74 net tests, remote unit tests | 3 tests failed against empty stubs; `repack_argv` 1 failed (overflow on the empty argv) | 3/3, then 1/1 | with and without push URL, sha256 and sha1, bad branch and bad sha | clean |
| 10.1 store open (alternates, config, path, parent, busy, first use) | `net/tests.rs` | Integration | 74/74 | 8 tests failed against a stub `open` (`Err(Parent)`), `sweep_stores` (0) and `store_parent` (None) | 8/8 | link, three modes, file, fresh, writable parent; 31 d vs 29 d, locked, foreign name, max 8 | `open_waiting` retry (flock held by a forked test child) |
| 10.5 `set_tip`, `repack`, fetch negotiation (A21) | `net/tests.rs` | Integration | 64/64 after the type swap (approval tests) | 3 failed against stubs (`set_tip` no-op, `repack` false): A21 on the missing tip ref, `set_tip`, `repack` | 3/3 | A21 two fetches; `set_tip` bad store, bad branches, unknown commit, nested branch; `repack` 1 pack vs 51 | clean |
| 10.5 import is incremental (A22), unjailed step out of reach, planted store, 10.2 jail grants | `net/tests.rs` | Integration, unit | same | passed when first run: they check git and the finished design, not new code. Non-vacuity shown by a mutation (an alternates file written into the store): `unjailed_step_never_opens_a_path_outside_store` and `real_store_planted_during_the_network_step_has_no_effect` failed, then the mutation was reverted | 4/4 | A22 trace has `have <c1>`, `want <c2>`, no `want <c1>`, new pack holds only c2; jail test over 3 engines and 7 programs | clean |
| 10.6 removals | `net/tests.rs`, `notice.rs`, `remote/mod.rs`, `audit.rs` | Approval | 74/74 before; 64/64 after the swap (old tests converted) | the audit test failed on `git/net/store.rs` before the allowlist was updated | green | `libc::kill` is now a refused name | clean |
| A18, A19, A20 (design 11.8, S1g) | `remote/assume.rs` | Assumption (real git) | n/a | passed when first run (git behaviour, no production code); controls inside each test | 3/3 | A19 dangling link and corrupt object, with controls | clean |

### Test summary

- Net module: 74 tests before, 71 after (18 removed, 15 added). Policy module (`remote::`): 75 before, 79 after (4 pure tests added, 3 scratch tests removed, A18-A20 added). Removed: the walk, identities, window, pid sweep, chained-alternates refusals, A10.
- Full suite: `cargo test --locked` 14218 passed in the lib, 0 failed; `cargo fmt --all -- --check` and `cargo clippy --all-targets --locked -- -D warnings` clean.
- Flake fixed on the way: a store dropped and re-opened at once can see `Busy` for a moment (a child forked by a parallel test shares the flock until it execs); the tests wait for it.

### Assumptions

A18, A19, A20, A21, A22 all hold with the git on this host. None failed.

### Not done (by design)

The push side is S1g (`export`, `install_export`, `ls_remote_argv` gains `refs/heads/<b>`, runner stdin and file output). The S1h items were left alone, and `guard.rs` and `env.rs` are untouched.

## S1g (stacked on S1f, PR against `feat/remote-git-s1f`): jailed push export and its verification

Mode: Strict TDD. Tasks 11.1 to 11.4 done. Inert: nothing calls `export`, `install_export` or `ensure_tip` before S2.

### TDD Cycle Evidence

| Task | Test file | Layer | Safety net | RED (seen failing at runtime) | GREEN | TRIANGULATE | REFACTOR |
|------|-----------|-------|------------|-------------------------------|-------|-------------|----------|
| 11.1/11.3 `spawn_streaming` | `runner/tests.rs` | Integration (sh scripts) | 25 runner tests | 4 failed against a stub returning `Err("not written yet")` (3 on the error, 1 on the message) | 4/4 | stdin 3 inputs incl. 300 kB (larger than the pipe buffer), stderr kept apart, over the cap (kills the group, the sink got exactly the cap) and exactly at the cap, failing sink | `write_all` replaced by `io::copy` (the audit bans the name in the runner) |
| 11.4 argv (`ls_remote_argv(branch)`, `remote_tip`, `tips_argv`, `parse_tips`, `export_argv`, `export_input`, `index_pack_argv`, `rev_parse_commit_argv`, `closure_argv`) | `remote/mod.rs` | Unit | 16/16 policy tests | 9 failed against empty stubs (2 existing tests too, through the new `ls_remote_argv`) | 25/25 | two branches, prefix branch `feat/xy`, forged sha, no tips vs tips, sha256-length names via `check_sha` | clean |
| 11.4 notices | `remote/notice.rs` | Unit | 1 | 1 failed against empty text | 1/1 | three variants differ, none names the host | clean |
| 11.2 store file and sweep (`create_private`, `new_export`, `Incoming`, `sweep_incoming`) | `net/tests.rs` | Integration | 71 net tests | 2 failed against stubs | 2/2 | file, link to a file, dangling link, second create; names unique, drop removes, sweep of a file, a link (target untouched) and a folder | `.rev` removed with the pack |
| 11.2 export and install (over cap, corrupt, missing parent, other commit, closure incomplete, pinned non-commit, tip missing, bad sha, C locale) | `net/tests.rs` | Integration (fake jail helper) | 71 | 15 failed against stubs (`export` and `install_export` returned `Failed(Other)`) | 15/15 | cap +/- 1; each refusal also asserts the store packs and `incoming/` are as before and the remote tree is unchanged | `read` wrapped in `in_c` for the locale |
| 11.2 push (only new objects, tip from ls-remote, tip set only after success, tip not kept, planted, secret blob) | `net/tests.rs` | Integration | same | same run | same | `push_sends_only_new_objects` compares pack contents with `rev-list`; `ensure_tip` for absent branch, current, moved; secret blob reaches the store (control) and not the remote | clean |

Mutation checks (each fails a test, then reverted): no `rev-parse` check -> `export_of_other_commit_refused`; no closure walk -> `export_leaving_the_pinned_closure_incomplete_is_refused` (the first version of that test did not reach the walk: `index-pack file` does not install the pack, it needed `--stdin`); no tip after push -> 2 tests; no `over` check -> `export_over_cap_removed_notice`.

### Findings

- `index-pack --strict` already refuses a missing link (commit to parent, tree to blob), so the closure walk is a second wall. It matters only for a store that is already damaged (the pinned commit there, its tree missing); that is the test that needs it.
- `index-pack -o` also writes `<name>.rev`. The store never installs it (`pack.readReverseIndex=false`); `Incoming` removes it.
- `pack-objects` says `fatal: bad object <sha>` for a `--not` commit the repo lacks, and that string is not translated by git here. The export still runs with `LC_ALL=C` and without `LANG`/`LANGUAGE`: a version that translates it would turn "run git_fetch first" into the generic broken notice. Test: the helper writes the locale it saw.
- `tokio::io::copy` for the stdin write: the audit forbids the name `write_all` in the runner.
- The audit grows by `OpenOptions`, `remove_file` (net write names) and `libc::O_NOFOLLOW` (net libc names). `File::create_new` cannot set mode `0600` and `set_permissions` is banned, so `OpenOptions` is the one way.
- Export tests need the repo under `$HOME` (the jail refuses `/tmp` roots): `Sandbox::in_home()`.

### Test summary

- `cargo test --locked`: all green (see the PR). `cargo fmt --all -- --check` and `cargo clippy --all-targets --locked -- -D warnings` clean.

### Risks and not done

- Size: the slice is about 450 production lines (the runner stream alone about 120), over the 400 line budget; it is one coherent unit (the stream, the store file and the checks cannot be tested apart).
- The real `__jail-exec` helper was not run in these tests (fake helper that execs the program, like the git tests). The helper `exec`s the program with the inherited stdin, so the stdin pipe reaches it; an end-to-end check belongs to the S2 smoke test.
- The host (S2) must call, per push: `vet(Push)`, `ensure_tip`, `export`, `install_export`, `push` (which sets the tip). A `TipNotKept` or `ExportNeedsFetch` is shown as its notice.
- A branch pair `feat` and `feat/x` still cannot both have a tip (S1f limit); after a push this is `TipNotKept`.
- `jailed_with` for the export runs with `watch=false` (a read-only verb): no watched-place changes are reported for it.

Round-2 items 1 to 6 done with strict TDD (tests first, failures recorded, then the fix). See `tasks.md` section S1e. Deferred to S1f: `getpwuid_r`, fail-closed ssh `Include`, relative `include.path`, `/etc/ssh/ssh_config` vetting.

## S1h (stacked on S1e; to be rebased onto S1f before merge)

All of 12.1 to 12.8 done with strict TDD (each test written first and seen to fail at runtime, using stubs; see the evidence table). Branch `feat/remote-git-s1h`, inert.

| Item | RED (runtime failure) | GREEN |
|---|---|---|
| 12.1 `getpwuid_r` | `passwd_home_grows_its_buffer_on_erange_and_stops_at_the_cap` (stub `home_of` gave None); audit test refused `getpwuid_r`, `passwd`, `ERANGE`, `uid_t` | `home_of(uid, start, max)` with ERANGE doubling to 64 KiB; allowlist now `getpwuid_r` (not `getpwuid`) |
| 12.7 `is_own` | `is_own_treats_eafnosupport_as_not_own_and_every_other_error_as_own` | `own_via`: EAFNOSUPPORT on bind is "not own"; EMFILE, EACCES, ENOBUFS stay own |
| 12.2 Include fail closed | 6 tests in `tests/s1h.rs` (unreadable, non-UTF-8, glob, chain depth, 70 files, tokens, relative, tilde, `~` in `files_named_by`, tilde known-hosts in a writable passwd home) | `ssh_config_files(user, home)` and `files_named_by(text, home)` return `Result`; quote-aware word split; `%`, `$`, `\`, `[`, `~user`, glob in a folder name are refused; relative = `~/.ssh`; directories are judged, not read |
| 12.4 `-F` | `ssh_config_files` listed `/etc/ssh/ssh_config`; notice test with an empty stub | no system file listed; `notice::NO_SSH_CONFIG` |
| 12.3 relative `include.path` | `a_relative_include_path_is_judged_against_the_including_files_directory` | resolved against the including file's directory (from `--show-origin`), then judged; `..`, `~user`, empty and command-line origins stay `Relative` |
| 12.5 proxy | `a_remote_proxy_is_refused_at_vet`, `the_step_argv_clears_a_proxy_and_a_scoped_resolve_set_after_vetting` (real git `--get-urlmatch`) | `remote_proxy_argv` checked in `check_no_proxy`; `pinned()` adds `http.<url>.curloptResolve`, `http.proxy=`, `http.<url>.proxy=`, `remote.lbx.proxy=` |
| 12.6 DNS | budget, host-carrying and five-concurrent tests (stubs gave 60 s, empty hosts, no cap) | `lookup_budget = min(timeout, 10 s)`; `LOOKUPS` atomic (cap 4) with a `Slot` released by the lookup thread, not by the timeout; `pin_gated` takes the gate so tests do not share the global; `LookupTimeout(String)`, `Unreachable(Option<String>)` |
| 12.8 debts | `the_real_ssh_tests_skip_off_ci_and_fail_in_ci_when_ssh_is_missing` (stub returned None) | `s1h::real_ssh()` used by the three real-ssh tests |

Characterization tests (no production change, so no RED): `teredo_with_a_local_server_or_a_local_client_is_local` (mutation check: flipping the client inversion makes it fail) and `is_own_is_asked_only_for_the_pinned_address`.

Not done on purpose: the objects identity test debt, because S1f deletes that code.

Gotchas:
- A lookup that timed out keeps its blocking thread, so the in-flight slot is released by the thread, not by the timeout.
- The audit skips test-only files only when the parent says `#[cfg(test)] mod x;`: `tests/s1h.rs` needs that mark.
- Tests for S1h live in `net/tests/s1h.rs` to keep the merge with S1f small.

## S1i (stacked on S1h; judgment day round 4)

All ten fixes done with strict TDD (test first, seen to fail at runtime, then the fix). Branch `feat/remote-git-s1i`, inert. Tests: `net/tests/s1i.rs` and the unit tests next to each change.

| Fix | RED (runtime failure) | GREEN |
|---|---|---|
| 1 Tip ref D/F conflict | `tips_of_a_branch_and_of_its_prefix_branch_coexist_in_any_order` (`feat/x` -> `Failed(Other)`), `pushing_feat_then_feat_x_then_feat_keeps_every_tip` (`TipNotKept`); then `the_longest_branch_name_still_gets_a_tip` failed for the first design (hex of a 200-byte name is past 255) | `tip_ref` = `refs/lbx/tip/<sha256(branch)>`; the old `TipNotKept` test now blocks the ref with a folder |
| 2 Memory | runner: `spawn_net_data_limit_stops_a_step_that_allocates_past_it` (perl ate 300 MB under a 128 MiB limit); `index_pack_is_strict_...` (argv) and `an_export_past_the_input_cap_is_refused_by_index_pack_itself` (install `Ok`) | `RLIMIT_DATA` in `new_session_with_cap` (Linux), `NetSetup.data_limit`, `--max-input-size=<fsize>`; `a_pack_that_claims_a_huge_object_...` passes and fails when the limit is removed (mutation check) |
| 3 Store growth | `eviction_removes_the_oldest_unlocked_stores_...` (nothing removed), `open_makes_room_...`, `a_store_over_its_cap_is_packed_and_refused_only_if_still_over` (stub `check_size` was `Ok`) | `evict_stores`, `STORES_MAX`, `check_size` in `vet`, `StoresFull`, `StoreTooBig` |
| 4 CI skips | `a_skip_prints_off_ci_and_fails_in_ci` (stub did not panic) | `s1i::skip_at`/`skipped` at the four sites; the root skip too |
| 5 `check_origins` | `a_path_that_cannot_be_resolved_is_refused_...` (dangling link `Ok`), `a_tilde_include_may_not_climb_out_of_the_home`, env `a_path_entry_that_cannot_be_resolved_...` | `nearest_real` moved to core, `OriginError::Unresolved`, `~/..` refused, `safe_path` drops unresolvable entries |
| 6 `install_export` | `an_idx_rename_that_fails_after_the_pack_rename_leaves_no_orphan_pack` (orphan `.pack` left) | `Moved` drop guard from the first rename |
| 7 `origins_ok` home | `the_step_home_is_...`, `an_empty_or_relative_xdg_config_home_is_unset` (stubs), `origins_ok_judges_a_tilde_include_against_the_step_home` (`Relative`), `an_empty_xdg_config_home_does_not_refuse_the_step` (`Config("git/config")`) | `step_home`, `step_xdg`; `vet` and `origins_ok` lost the `home` parameter |
| 8 Audit per file | `each_net_file_may_use_what_it_uses_and_no_more` (net.rs accepted `DirBuilder`) | `NET_SIDE`, `STORE_SIDE`, `GUARD_SIDE`; `MAY_NET` removed |
| 9 Open race | `a_lock_on_a_folder_that_was_swept_is_retried_once_then_busy` (1 try instead of 2) | `lock_dir` + `same_dir` (dev/ino against `symlink_metadata`) |
| 10 Quotes | `an_include_word_with_a_quote_is_refused` (`Include a'b` listed `~/.ssh/a'b`) | `'` and `"` refused in `include_path` |

Gotchas:
- `RLIMIT_DATA` is per process and counts thread stacks: on a 32-core machine `index-pack` needs about 256 MiB for a 24 MB pack; the production value is 4 GiB (design "S1i notes"). macOS does not enforce it, so it is Linux only.
- `index-pack --max-input-size` exists only as an option; `fetch` has no config for it (only `receive.maxInputSize`), so a fetch relies on `RLIMIT_FSIZE`.
- Git ignores a pack whose name is not the exact hash length: the duplicate-pack test names its copy with 40 hex.
- `repack` in a bare repo also writes a `.bitmap`.
- The hash of the branch, not its hex: a 200-byte branch name (the cap) is a 400-character hex, past `NAME_MAX`.
- Parallel tests that fork can hold a store lock for a moment (the flock lives in the open file): tests that take a lock wait for it (`hold_when_free`).
- Production size: about 400 lines, the budget.

### S1i round 5

| Item | RED (runtime) | GREEN |
|---|---|---|
| Env and Origin notices | `env_notices_name_the_variable_and_the_remedy`, `origin_notices_carry_the_path_...`, `origins_ok_reports_the_offending_path` (generic texts) | `env_notice`, `origin_notice`, `Config(path)` text, `check_origins_at` |
| fsize vs store_max | `store_max_above_fsize_is_refused_at_setup` (`Ok`), `a_repack_killed_by_the_file_size_limit_...` (`Failed(NoSpace)`) | `NetCtx::new` check, SIGXFSZ of the repack is `StoreTooBig`, `STORE_MAX` 1 GiB |
| StoreTooBig text | `a_store_too_big_notice_says_the_history_is_over_the_limit_...` | limit carried, `human_bytes` |
| Module doc | none (doc) | mod.rs lines 3-6 |
| S2 must | none (docs) | tasks 3.23 to 3.26 |

### S1i round 6

- Notices: `paths_and_values_in_notices_are_cleaned_and_cut` failed on a raw newline in a path (`clean` keeps line breaks), so `shown` writes controls out; `the_ssh_word_notice_does_not_blame_a_writable_place`.
- Reasons: `check_origins_at_gives_the_reason_and_the_path_that_was_refused` (mutation: `~/..` as `Relative` fails it), `origins_ok_reports_the_offending_path` asserts the exact reason and path.
- SIGXFSZ: `only_the_file_size_signal_counts_as_hitting_the_limit` (mutation: constant 24 fails); with the `hit_fsize` branch disabled `a_repack_killed_by_the_file_size_limit_...` gives `Failed(NoSpace)`, so that test proves the branch.
- The production change and its tests were written in the same pass for the reasons and the `Include` split, so their evidence is by mutation, not by a failing run before the code.

### S1i round 7

- RED (runtime): with the `SshConfig` variant and the expected-variant `refused()` helper in place, `an_include_that_cannot_be_read_or_decoded_is_refused`, `an_include_chain_past_the_depth_or_file_cap_is_refused` and `vet_files_names_an_unresolvable_path_apart_from_a_writable_one` failed with `Err(Config(..))`. Then guard.rs returned the new variant.
- Mutation: cutting before redacting fails `shown_redacts_before_it_cuts` (`...ghp_AAA` survives); a `>=` in `hit_fsize` fails `only_the_file_size_signal_counts_as_hitting_the_limit` at `(None, Some(26))`.
- `MIN_TOKEN` of redact is 8, so the straddling token has only 3 characters inside the cut; a run of 8 `A` cannot survive a cut-then-redact, so the test checks for `AAA`.
- `sanitize::is_format` is not changed (shared); task 3.27 records the decision.

## S2: git_fetch, family, ask, host (partial)

Branch `feat/remote-git-s2` (base `main`). Tasks done: 3.3, 3.4, 3.6 (fetch only), 3.7, 3.8, 3.9, 3.10, 3.11, 3.12, 3.13, 3.14, 3.21, 3.22. Left for later slices: 3.1 and 3.2 (their registry and approval tests exist but the worker-caps test and `only_plain_y_approves`/`held_y_never` names do not), 3.5 (worker caps in the orchestra), 3.15 to 3.20, 3.23 to 3.27.

### TDD cycle evidence

| Item | RED (runtime) | GREEN | REFACTOR |
|---|---|---|---|
| Family and call | `remote_tools_need_git_and_gitwrite`, `git_fetch_is_offered_only_with_git_and_git_write_on`, `fetch_extra_args_key_error` failed (no family/call) | `Family::GitRemote`, `FamilySet(u32)`, `Call::GitFetch` | `const fn bit` for the linked contains |
| Remote ask | `ask_shows_host_first_redacted_one_line`, `a_changed_url_is_flagged_in_the_question` | `RemoteAsk`, `ApprovalAsk::GitRemote`, prompt arms | notes field joins the notice |
| Pinned reads | `the_origin_read_is_pinned_to_the_repo_config_without_includes`, `the_local_read_follows_no_include_and_reads_no_global_config`, `the_jailed_import_disables_auto_gc_and_maintenance` | argv builders; `origin_url` hardened | test-only gc workaround dropped |
| Audit | `the_git_net_module_may_be_named_and_no_socket_path_may` ("path segment `net`") | `git::net` exemption in `scan` | clippy: bool simplified |
| Host fetch | 14 of 16 `git_remote_tests` failed against the `not yet` stub (the other 2 are refusals that hold before any code) | `git_remote.rs` plan, prepare, fetch, import under `git_write`, repack | `Net` seam on `Exec` for tests |
| App | `each_fetch_asks_again_in_run_mode`, `denied_paths_run_nothing`, `mode_toggle_does_not_answer`, worker remote ask in `worker_git_asks` (panel and tile) | prompt arm and tool.rs arm | none |
| READMEs | `readmes_same_headings_and_code` | both READMEs, same section | test compares headings and bullets only (code comments are translated) |

### Deviations and notes

- `Call::GitFetch` is a unit variant (spec: no arguments), not `GitFetch{branch}`.
- Only `git_fetch` is registered; pull and push parse in S3 and S4.
- The first-use notice is shown while the store holds no tip (not `first_use()`, which the plan would consume).
- The ssh config of the passwd home is used when it exists; else `NO_SSH_CONFIG` is shown in the question every time.
- Origin URL "changed" flag is kept in memory per repo for the session.
- Worker plumbing (3.5) is not in this slice: no worker gets `git_fetch` yet; the README says nothing about workers.
- Production size is about 640 lines (heuristic: tests, comments and blank lines left out), above the 400 budget: the call, the family, the ask and the host are one unit that cannot ship in parts without offering a tool that does nothing.
- Task 3.27 stays an open question for the owner (`notice::shown` and `sanitize::is_format`); not decided here.


## S2b (branch `feat/remote-git-s2b`, base `feat/remote-git-s2`)

Tasks done: 3.1, 3.2 (the missing named tests), 3.5 (worker caps). `Toolset::Code` and `Toolset::Simple` list `Family::GitRemote`; `Toolset::capped` drops it without both git rows and `capped_families` drops it when the worker is stripped (a proposer-style `simple`) or the goal is read-only. Reader roles and the orchestrator never list it. Worker asks stay chat-only (S2 `worker_git_asks`).

TDD: `worker_caps_normal_only_not_proposer_not_readonly` RED (a normal code worker lacked the family) then GREEN. `only_plain_y_approves` and `held_y_never` pass on first run: the key gate already existed from S2 (3.7), so no RED is possible; they pin it. The negative regression `no_other_toolset_or_role_gets_git_fetch_under_a_full_menu` also passes at once for the same reason (its role list was already empty before the change). `git_remote_tests::remote()` now fails a skip in CI (`skip_at`, same pattern as 13.4).

Docs: README and README.es: a Workers bullet in _Remote git_, and "first git tool that reaches a remote". CHANGELOG entry. Production lines: about 12.

## S2c (branch `feat/remote-git-s2c`, base `feat/remote-git-s2b`)

Tasks done: 3.15 to 3.20 and 3.23 to 3.26. 3.27 is left open on purpose (owner decision on `notice::shown`).

TDD: each item has a test that failed at runtime first (a stub or the old code), then the change: `a_dbus_abstract_socket_address_is_refused`, `lacks_a_tip_matches_the_sha_the_export_names`, `the_closure_argv_does_not_grow_with_the_tips` (later folded into `the_checks_after_install_name_the_pinned_sha_and_the_tips`), `a_timeout_and_a_failure_read_differently`, `one_repo_with_hung_lookups_does_not_starve_another`, `a_configured_host_key_alias_is_reported_and_a_derived_one_is_not`, `only_vetted_stores_are_counted_and_evicted`, `open_says_when_it_evicted_a_store`, `net_base_bounds_the_memory_of_packing`.

Measurements (3.23, 3.24; git 2.47.3, 241 MiB repo of ten 24 MiB blob versions, one thread count per row): `repack -adf` peak 539 MiB default; 333 MiB with `pack.windowMemory=256m pack.threads=1` (pack 25 MiB, as before); 29 MiB with `core.bigFileThreshold=16m` but a 241 MiB pack (no deltas), so it is not set. `index-pack --strict` of the 25 MiB pack: 124 MiB default, 52 MiB with one thread and a 32 MiB delta base cache; `bigFileThreshold` did not change it.

Learned: 3.18 as written (stdin) needs stdin in `spawn_net`; the tips are refs of the locked store, so a glob does the same with a constant argv. The per-repo lookup gates leak one counter per repo per process (bounded by the repos used). The first test of `worker_caps` spawn hits `Paused` after three spawns in one run, so each case uses its own run.


## S3 (branch `feat/remote-git-s3`, base `feat/remote-git-s2c`)

Tasks done: 4.1, 4.2, 4.3. Also a fix asked by the S2c verify, its own commit: `NetStore::open` wrote `used` after the folder and its empty dirs, so a crash in between left a folder that 3.25 ignores forever; `used` is now the first file written under the lock (the window between the make and the lock leaves an empty folder only).

What changed: `Call::GitPull` (unit, family `GitRemote`, parse, registry, arms), `plan_remote(op)` and `pull` in `host/git_remote.rs` (`prepare` takes the op; a pull checks a clean tree and reads HEAD before the question; `approved` re-checks URL, branch, host and HEAD after `y`), `go` split into `bring` (network, sha, tip), `bring_in` (jailed import) and, for pull, `fast_forward` under `git_write` (HEAD again, clean again, `merge-base --is-ancestor`, `merge --ff-only <fetched sha>`, HEAD == sha). Pure: `head_commit_argv`, `dirty_argv`, `is_ancestor_argv`, `count_dirty`. Workers: no new code, the family is the cap (S2b); tests list `git_pull` beside `git_fetch`.

TDD: the store fix and every pull test failed at runtime first (`unknown tool` for the host tests; the registry test failed on a missing definition), then GREEN. Passed first time because earlier slices built the gate: the worker cap and key-gate tests need nothing new (the family and the ask are op-agnostic). `merge_sha_is_fetched_not_reread` cannot move the local ref between the import and the merge (no seam); it makes the remote move on after the pack was served and checks HEAD is the fetched sha, and the code never reads a ref for the merge.

Deviation: in the jail stand-in of the tests no jail exists, so `canaries_none_on_pull_post_merge_jailed_only` proves what it can: no outside marker from config or from `pre-push`, `post-checkout`, `post-fetch`, `pre-auto-gc`, and `post-merge` runs through the jailed path only (a marker inside the root).


## S4 (branch `feat/remote-git-s4`, base `feat/remote-git-s3`)

Tasks done: 5.0, 5.1, 5.2, 5.3, 5.4. 5.5 (live check) is reported separately.

What changed: `Call::GitPush` (unit, family `GitRemote`); `plan_remote(Push)` refuses a detached HEAD and a protected branch (`check_push_branch` with the local `origin/HEAD` target and `init.defaultBranch`) before the question, reads HEAD (pinned in `ask.head`) and the outgoing list (`outgoing_log_argv`/`outgoing_count_argv`, at most 10 subjects through `shown`, then `more`); the ask shows the push URL (and a note when the fetch URL differs). `push` in `host/git_remote.rs`: `approved` (URL, branch, host, HEAD), `ls-remote --symref` and the remote default refused (`remote_default`), `ensure_tip`, the export under `git_write` with HEAD read once more, `install_export`, `net::push`, porcelain result, remote text wrapped by `tidy_remote`. `net::push` now runs `origins_ok` again right before the push (5.0, test `origins_are_checked_again_right_before_the_push`, RED first).

TDD: every host test failed at runtime first (`unknown tool`); the registry test failed on a missing definition; the 5.0 test failed (the push ran with a config that had turned into a link). Passed first time because earlier slices built the gate: `worker_git_asks` with a push ask (the key gate and the tile/panel rules are op-agnostic), and `worker_on_main_push_refused` after the plan existed.

Deviations: the remote's default branch (`ls-remote --symref`) is checked after `y` and before anything is sent, not before the question: reaching the server before the answer would break "nothing runs before an answer". The local protected rule (including the local `origin/HEAD`) is before the question. The push does not move the local `origin/<b>`; the README says `git_fetch` does. The store keeps the new tip.

5.5 live check, partial. Isolated HOME under `.claude/manual-rg` (removed), tmux, ollama `qwen3:14b`, a throwaway repo whose origin was `ssh://git@localhost/o/r.git`. Seen in the real binary: `git_push` on `main` -> `error: refused: main is a protected branch (main, master, develop, trunk, prod, production, stable, staging, gh-pages, the def...` (no question, cut at the pane width); `git_pull` with a modified tracked file -> `error: refused: tracked files have changes (staged or not); commit or discard them first, git_pull needs a clean working tree`; `git_push` on `feat/live` -> `error: the origin host is a local name (localhost, .local, .internal ...)`. Not done: the `y` flows for fetch, pull and push, the denial and the host-key notice. The real binary cannot reach a local bare remote: the URL policy refuses file paths and local names, the fake ssh is a test seam only (the app finds ssh in system places), and ssh reads the config of the password-database home, the owner's real `~/.ssh/config`, whatever `HOME` says. Those flows are covered by the fake-ssh host tests.


## Verify fixes S3 and S4 (report `sdd/remote-git/verify-report-s34`)

S3 (on `feat/remote-git-s3`, merged into s4 without a rebase):
- W3: the pull checks the current branch name next to the HEAD sha, under `git_write`, before `merge --ff-only`; a changed branch is refused with `the current branch changed after the question; ask again`. Test: `branch_changed_during_the_fetch_refused` (the fake ssh `.after` hook checks out another branch at the same commit while the fetch runs). RED first: the pull merged into the other branch.
- W7: `fast_forward` takes the import's `changes` and every way out (HEAD moved, branch changed, dirty again, diverged, ahead, merge failure) passes them to `finish` through `refuse`. Test: `diverged_pull_reports_what_the_import_changed` (a `reference-transaction` hook writes `hooks/planted` on the import). RED first: the notice listed no change. `up_to_date_pull_keeps_the_imports_changes_in_the_result` passed first time (guard).
- W4: the pull canary test adds a `reference-transaction` hook (runs in the jail, marker inside the git dir), `core.hooksPath` to an outside dir, an `includeIf` and aliases named like the verbs; both READMEs now say exactly which hooks can run in a pull (`reference-transaction`, `post-merge`), jailed. These passed first time (test-only extension).

S4:
- W1: `coordinator_tools.md` no longer says a worker never pushes; the worker git note drops "pushing" from its chat-only list and gains a remote note (`WORKER_GIT_REMOTE`) for workers that hold the remote family; README.md and README.es.md line 1257 say workers may call `git_fetch`, `git_pull` and `git_push`, asked in the chat. Tests: the coordinator block test and `a_worker_with_remote_git_hears_how_it_works`, RED first.
- W2: `remote_default` no longer fails open. With no HEAD symref, `ls-remote --heads --exit-code` (new `heads_probe_argv`, `net::is_empty`) tells an empty remote (allowed) from one with branches (refused with `did not say which branch is its default`, nothing sent). Tests: `a_non_empty_remote_without_a_default_symref_refuses_the_push` (RED first), `an_empty_remote_takes_the_first_push` (guard).
- Timeout stage: `NetFailure::TimeoutUnsent` and `before_send()`; ls-remote and ensure_tip faults say `nothing was sent`. Tests `timeout_at_ls_remote_says_nothing_was_sent` and `timeout_at_ensure_tip_says_nothing_was_sent` RED first; the fake ssh counts upload-packs (`.n`) and can sleep from the Nth (`.slowread`).
- `ensure_tip` takes the listing of the caller: one connection fewer per push. Test `a_push_lists_the_remote_once` (RED first: 2 upload-packs).
- Host tests added: `init_default_branch_is_protected_before_the_ask`, `a_hostile_commit_subject_is_plain_text_in_the_question` (both passed first time: the code was right, the tests close the gap).
- W4 for push: `canaries_hooks_none_on_fetch_pull_push` adds the same canaries; README push section names the hooks.
- Not changed: W5 (documented), W6 (live check 5.5 stays partial), ignored files in the dirty check.
