# Tasks: Remote git (#973)

## Review Workload Forecast

| Slice | Est. production lines | Notes |
|-------|-----------------------|-------|
| S1a pure policy | ~260 | inert, no docs |
| S1b runner + scratch | ~230 | inert, no docs |
| GATE security review | 0 | blocks S2 |
| S2 fetch + worker plumbing + `u32` | ~350 | closest to budget; docs |
| S3 pull | ~200 | docs |
| S4 push | ~300 | docs |

| Field | Value |
|-------|-------|
| Estimated production lines | ~1340 total, 200-350 per PR (tests, snapshots, comments, blank lines excluded) |
| 400-line budget risk | Medium overall, Low per PR (S2 is the closest) |
| Chained PRs recommended | Yes |
| Suggested split | S1a, S1b, gate, S2, S3, S4 |
| Delivery strategy | auto-chain |
| Chain strategy | stacked-to-main |

Decision needed before apply: No
Chained PRs recommended: Yes
Chain strategy: stacked-to-main
400-line budget risk: Medium

Owner decisions (2026-12-10) applied: (1) a user global-config `hasconfig:remote.*.url` include applies in the network step; the config-origin check stays (every loaded file outside worker-writable places). (2) A repo with `objects/info/alternates` is refused in v1, with a notice. If S2 passes ~400, cut the worker plumbing (2.12-2.14) into S2b.

### Suggested Work Units

| Unit | Goal | PR | Notes |
|------|------|----|-------|
| 1 | Pure policy | S1a | base main; nothing uses it |
| 2 | Runner, scratch | S1b | after S1a; nothing uses it |
| 3 | Security review | gate | fresh adversarial review of S1a+S1b; fixes land first |
| 4 | `git_fetch`, family, ask | S2 | after gate fixes merged; docs |
| 5 | `git_pull` | S3 | after S2; docs |
| 6 | `git_push` | S4 | after S3; docs; final live check |

Every slice ends with `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, `cargo test`. Build in worktrees with `CARGO_INCREMENTAL=0`; never run the suite from `/tmp`. Docs task = `README.md` + `README.es.md` (same sections) + CHANGELOG `[Unreleased]`. Test fixtures use filler tokens (`AAAA...ZZZZ`).

## S1a: Pure policy (PR 1)

- [x] 1.1 Create `src/core/ai/tools/git/remote/{mod,url,env,notice}.rs`; clippy shows no dead_code.
- [x] 1.2 RED `url.rs`: `accepts_https_ssh_scp`, `refuses_ext_fd_dash_o_http_git_file_abs_rel_empty_newline`, `https_userinfo_refused`, `refuses_hash_query_percent_quote_backslash_format_chars`, `redact_changes_url_refused`, `caps_512`.
- [x] 1.3 RED `mod.rs`: `protected_branches_five`, `forbidden_push_forms_unbuildable` (detached, `-f`, `+main`, tag, empty, `:main`), `argv_never_force_tags_delete_mirror_all`, `net_base_has_every_forced_c`, `allow_never_precedes_https_ssh`, `end_of_options_before_urls`, `check_origins_accepts_file_and_command_line_only`, `origin_inside_writable_place_refused`, `scratch_files_quoted_values`, `scratch_files_sha256_format`.
- [x] 1.4 RED `env.rs`: `drops_inherited_git_vars_ld_preload_pager`, `drops_gh_token_github_token`, `passes_ssh_auth_sock_dbus_xdg_proxy`, `ssh_command_fixed_batchmode`, `askpass_empty`, `path_scrubbed_writable_entries`, `check_net_env_rejects_extra`.
- [x] 1.5 RED `notice.rs`: `classify_host_key_ssh_once_by_hand`, `classify_publickey_agent`, `classify_fido_touch`, `classify_auth_failed`, `classify_resolve`, `classify_timeout_fetch_vs_push`, `classify_fsck`, `classify_enospc`, `parse_push_porcelain_rejected_nff`, `tidy_remote_controls_bidi_cap_redact_wrapper`.
- [x] 1.6 RED git-behaviour tests (real git, temp dirs): `a1_empty_git_askpass_disables_core_askpass_and_ssh_askpass`, `a2_git_ssh_command_beats_core_sshcommand`, `a6_file_allow_always_beats_protocol_allow_never`, `a7_unset_global_reads_both_files_show_origin_lists_includes`, `a8_end_of_options_fetch_push_merge_lsremote`, `a12_cli_hookspath_beats_global`.
- [x] 1.7 GREEN: `RemoteOp`, `NET_BASE`, argv builders, `scratch_files`, `check_origins`, `check_url`, `net_env`, `check_net_env`, `classify`, `tidy_remote`.

## S1b: Runner and scratch (PR 2)

- [x] 2.1 RED `runner.rs`: `spawn_net_new_session_group_kill`, `spawn_net_fsize_limit`, `spawn_net_null_stdin`.
- [x] 2.2 RED `net.rs` scratch: `scratch_fresh_distinct_0700`, `scratch_only_forced_keys_empty_hooks`, `scratch_removed_on_drop`, `sweep_dead_pid_and_24h_max_64`, `refuses_chained_alternates_notice`, `refuses_symlinked_objects`, `refuses_objects_outside_common`.
- [x] 2.3 RED git-behaviour tests: `a3_includeif_gitdir_does_not_match_scratch`, `a4_fetch_leaves_alternates_file_objects_only_in_scratch`, `a5_default_alternate_refs_starts_child_and_true_stops_it`, `a9_get_url_push_all_applies_insteadof_pushinsteadof`, `a10_bare_pushes_raw_sha_from_alternates`, `a11_batchmode_strict_unknown_host_fails_fast`, `a13_setsid_dev_tty_enxio`, `a14_global_credential_helper_applies_in_scratch`, `a15_fsckobjects_covers_fetch`, `a16_fsize_error_recognizable`, `a17_jailed_import_needs_only_ro_scratch`.
  - Note: A11 and A17 are partial (no sshd on the dev host; the jail is a stand-in script in tests). `a17_import_rules_grant_the_scratch_read_only` checks the jail spec only.
- [x] 2.4 RED integration (fake `ssh` script, temp bare remote, temp `HOME`): `fake_ssh_fetch_end_to_end`, `fake_ssh_push_end_to_end`, `fake_ssh_records_argv_env`, `fake_ssh_host_key_failure_notice`, `no_prompt_stdin_null_timeout_notice`, `real_repo_git_files_unchanged_by_net_step`, `net_step_cwd_and_paths_in_scratch`.
- [x] 2.5 RED planted canary (config): `canary_core_sshcommand`, `canary_credential_helper`, `canary_fsmonitor`, `canary_askpass`, `canary_insteadof`, `canary_include_path`, `canary_alternate_refs_command`, `canary_packobjectshook`, `canary_hooks_pre_push_post_merge_reference_transaction`; markers outside every jail grant, assert none exist.
- [x] 2.7 RED+GREEN host resolution (review C1): before every net step the runner runs `ssh -G <user@host -p port>` with the hardened env (the `GIT_SSH_COMMAND` options) and applies the `check_url` host rules (no IP in any form, no dotless name, no `localhost`/`.local`/`.internal`/`.localdomain`/`.home.arpa`) to the resolved `hostname`, so a `~/.ssh/config` alias or `HostName` that points at a local host is refused with its own notice. Tests: `ssh_g_alias_to_localhost_refused`, `ssh_g_alias_to_ip_refused`, `ssh_g_public_name_accepted` (fake `ssh` script that prints `hostname ...`).
- [x] 2.6 GREEN: `spawn_net` in `runner.rs`; `NetCtx`, `NetScratch::create`, `sweep_stale`, `net_run`, `effective_urls`, `origins_ok`, `import` in `src/runtime/tools/git/net.rs`.

Review of S1a (two independent security reviews, #991 and #993): every finding is fixed in S1a2 (env, notices, tests) or S1a3 (`url.rs`, `mod.rs`: host policy, `PushBranch`, `SafePath`, origin includes, hardening). The poisoned-alternate canary (alternate repo with `core.alternateRefsCommand`, `core.fsmonitor`, `core.hooksPath`, hooks and `.gitmodules`, real `net_base` fetch argv, no marker) is already scheduled in S1b as 2.3 `a5_default_alternate_refs_starts_child_and_true_stops_it` and 2.5 `canary_alternate_refs_command` / `canary_hooks_*`; it stays there.

Follow-ups (not implemented in S1a): show a host in punycode in the ask; give the fsck notice the raw text as wrapped data; detect SIGXFSZ from the signal instead of the shell exit code 153; refuse a `~/` include when `HOME` is unset instead of reading it as relative.

## S1c: Review gate fixes (stacked on S1b)

- [x] 7.1 ssh reads one vetted config (`-F`), `ProxyCommand=none`, `ProxyJump=none`; `ssh -G` runs with the same `-o` options; the files ssh reads (config, includes, known-hosts, agent socket) are canonicalized and refused under a worker place; `ssh -G` output with a proxy, local command or provider is refused (`guard.rs`).
- [x] 7.2 Global git config places vetted whether or not they exist; env paths (HOME, XDG, SSH_AUTH_SOCK, DBUS, SSL_*) vetted; `git --version` gate; objects re-verified (alternates, dev/ino, links) before every unjailed call; scratch parent validated, scratch locked with `flock`, sweep skips locked folders.
- [x] 7.3 Hardening: `pack.readReverseIndex=false`, `fetch.unpackLimit=1`, `transfer.unpackLimit=1`; protected: prod, production, stable, staging, gh-pages; more local suffixes (.lan .home .corp .intranet .test).
- [ ] 7.4 Follow-up: a CI job that runs the remote-git tests on the minimum git (2.32).
- [ ] 7.5 Follow-up: a jailed `pack-objects`/index step so that no worker-written pack is parsed unjailed (residual risk, see design.md).

## S1d: Judgment-day fixes (stacked on S1c)

- [x] 8.1 Vetted network API: `net_run` and `exec` are private; `vet` is the only maker of `Vetted` (git version, `origins_ok`, `effective_urls`, resolved host and address of every effective URL, push URL included); typed steps `fetch`, `fetched_sha`, `ls_remote`, `push` take it. `NetCtx::new` refuses an empty `writable` and `fsize == 0`.
- [x] 8.2 Local-resolving hosts: injectable `Resolver` (`remote/resolve.rs`); loopback, unspecified, link-local, private, ULA, CGNAT, multicast and the machine's own addresses are refused (`NetFailure::LocalAddress`); the connection is pinned to the vetted address (ssh `HostName` + `HostKeyAlias`, https `http.curloptResolve`, git 2.37).
- [x] 8.3 `objects/` walk once per operation in `vet` (`spawn_blocking`), cheap identity per call (objects and pack inode, alternates absent, only NotFound counts as absent); past the cap `NetFailure::ObjectsTooMany`; entry errors propagate.
- [x] 8.4b `fetch.fsckObjects=true` in `NET_HARDENING`.
- [ ] 8.4a `passwd_home` with `getpwuid_r` and the audit allowlist.
- [x] 8.4c `vet_files` on git, ssh and the ssh config in `exec`, and on the scratch parent in `create`.
- [ ] 8.4d `guard.rs` ssh `Include` fails closed (depth/file cap, unreadable or non-UTF-8 file, unexpandable glob or token), relative includes against `~/.ssh`, `~` against the passwd home, also in `files_named_by`.
- [ ] 8.5a Git config relative `include.path` is resolved against the including file's directory (confirmed by git-config(1)); today it is refused as `Relative`.
- [ ] 8.5b `ssh -F` makes ssh ignore `/etc/ssh/ssh_config` (confirmed by ssh(1)): stop vetting it, fix design.md line 220 and the notice for `ssh_config: None`. The doc comment in `env.rs` is already fixed.

## S1e: Judgment-day round 2 fixes (stacked on S1d)

- [x] 9.1 https proxy: `vet` refuses an https target when `HTTPS_PROXY`, `https_proxy`, `ALL_PROXY` or `all_proxy` is set, or git reports `http.proxy` / `http.<url>.proxy` (`NetFailure::ProxySet`); `http.<url>.followRedirects=false` is set for the URL so scoped config cannot override it.
- [x] 9.2 `ssh -G` runs again with the pin options after the address is vetted; the final output is vetted and its hostname must be the pinned address.
- [x] 9.3 The host key alias keeps the port: `[host]:port` on a port other than 22 unless the config sets an alias; `[`, `]`, `:` allowed and quoted.
- [x] 9.4 Objects window: mtimes and inodes of `objects/`, `objects/pack` and `objects/info` recorded at the walk and compared before every step (`NetFault::ObjectsChanged`); `push` walks again.
- [x] 9.5 `walk_objects` ignores a vanished entry; a lookup timeout is `NetFailure::LookupTimeout`; the Timeout notice uses the real limit and the cap notice the real cap; `is_local` adds 192.0.0.0/24, 198.18/15, 240/4, fec0::/10, 64:ff9b:1::/48, 6to4 and Teredo; `is_own` fails closed and is asked only of the pinned address; `NetFault::LocalHost` names the offending host.
- [x] 9.6 Tests: root-safe 000 walk test, NoPin, pins in every step argv, ObjectsTooMany through `vet`, sweep retry comment.
- [ ] S1f (next): `getpwuid_r`, fail-closed ssh `Include`, relative `include.path`, stop vetting `/etc/ssh/ssh_config`.

## GATE: Security review (blocks S2)

- [ ] G.1 All 17 tests A1-A17 (1.6, 2.3) and canaries (2.5) green on CI and locally.
- [ ] G.2 Fresh-context adversarial security review of S1a+S1b (env, argv, origins, scratch, canaries, [A1]-[A17]); findings recorded.
- [ ] G.3 Every finding fixed (own PR if non-trivial) and merged before S2 starts. Owner sign-off on the review result.

## S2: Fetch, family, ask, workers (PR 3)

- [ ] 3.1 RED `core/ai/tools/registry.rs`: `remote_tools_need_git_and_gitwrite`, `fetch_extra_args_key_error`, `worker_caps_normal_only_not_proposer_not_readonly`, `familyset_u32_all_families_fit`.
- [ ] 3.2 RED `core/ai/chat/approval.rs`: `remote_ask_needs_full_view`, `remote_ask_is_worker_label`, `answers_itself_none`, `only_plain_y_approves`, `held_y_never`, `ask_shows_host_first_redacted_one_line`.
- [ ] 3.3 RED app: `each_fetch_asks_again_in_run_mode`, `denied_paths_run_nothing`, `tile_and_panel_y_never_answer_remote`, `worker_ask_chat_only_notice`, `mode_toggle_does_not_answer`.
- [ ] 3.4 RED host `git_remote.rs` (fake ssh, temp bare): `fetch_updates_origin_ref_tree_head_unchanged`, `fetch_up_to_date`, `fetch_no_tags`, `fetch_only_origin_notice_no_origin`, `url_pinned_insteadof_shown_equals_used`, `url_changed_after_ask_refused`, `error_never_silent_missing_origin_path`, `hostile_remote_text_wrapped`, `git_net_then_git_write_lock_order`, `canaries_none_on_fetch`.
- [ ] 3.5 GREEN: widen `FamilySet` to `u32`; `Family::GitRemote` linked from `GitWrite`; caps in `orchestra/mod.rs`, `orchestra/run.rs`.
- [ ] 3.6 GREEN: `Call::GitFetch{branch}`, `GitPull`, `GitPush` parse; `registry.rs`, `guard/calls.rs`, `app/tool.rs`, `app/run.rs`, `runtime/tools/fs.rs`, `host.rs`, `host/files.rs`, `chat/prompts.rs`.
- [ ] 3.7 GREEN: `RemoteAsk`, `ApprovalAsk::GitRemote`, renderer, key gate in `chat/approval.rs`.
- [ ] 3.8 GREEN: `host/git_remote.rs` `plan_fetch`, `fetch` (reviewed re-check, import under `git_write`); `git_net` mutex.
- [ ] 3.9 Docs: new "Remote git" section in `README.md` + `README.es.md` (tools, ask each time, both rows, `origin` only, https/ssh only, no token env, helper or ssh-agent, ssh once by hand, residual risks of design section 10, chained alternates refused, global `pre-push`/`includeIf` not applied, `hasconfig` matches URL only); CHANGELOG `[Unreleased]`. Test `readmes_same_headings_and_code`.
- [ ] 3.10 Docs fix of the stale "Workers MUST NOT commit" sentence (made false by #987): edit it in this change's delta `openspec/changes/remote-git/specs/git-tools/spec.md` here in S2 (the archive then merges it over `openspec/specs/git-tools/spec.md:25`); also fix any README sentence saying workers cannot commit. Archive task 6.5 checks the merged main spec.

- [ ] 3.11 The approval question renders the full URL (scheme and user), and flags "origin URL changed since you last approved it".
- [ ] 3.12 Every `git config --local` read runs with `--no-includes`, a pinned file and a cleared env.
- [ ] 3.13 `NetCtx` setup: `passwd_home()`, the ssh config path (`~/.ssh/config` of the passwd home, when it exists), `check_git_version`, `ssh_known_hosts_command`; run `origins_ok` and `check_resolved_host` before each net step.

## S3: Pull (PR 4)

- [ ] 4.1 RED `host/git_remote.rs`: `pull_ff_two_commits_no_merge_commit`, `dirty_tracked_refused_before_ask`, `untracked_refused_before_ask`, `non_ff_refused_ref_kept_notice`, `merge_sha_is_fetched_not_reread`, `head_moved_after_ask_refused`, `lock_held_waits_or_refuses`, `canaries_none_on_pull_post_merge_jailed_only`.
- [ ] 4.2 GREEN: `plan_pull`, `pull` (status clean, `merge-base --is-ancestor`, `merge --ff-only`), notices.
- [ ] 4.3 Docs: pull rules in both READMEs, CHANGELOG.

## S4: Push (PR 5)

- [ ] 5.1 RED `host/git_remote.rs` (fake ssh, temp bare): `push_one_sha_to_current_branch_no_other_ref`, `protected_refused_before_ask`, `origin_head_target_refused_by_ls_remote_symref`, `detached_refused`, `head_moved_after_ask_refused`, `remote_non_ff_notice_pull_first`, `only_closure_of_sha_sent`, `outgoing_list_max_10_with_more`, `hostile_hook_text_wrapped`, `fake_ssh_push_end_to_end_via_tool`, `canaries_hooks_none_on_fetch_pull_push` (incl. `post-checkout`), `timeout_push_unknown_state_notice`.
- [ ] 5.2 RED worker: `worker_on_main_push_refused`, `worker_push_ask_chat_only`.
- [ ] 5.3 GREEN: `plan_push`, `push`, outgoing log, `parse_push_porcelain` use.
- [ ] 5.4 Docs: push rules, protected branches, counted-against-local-`origin/<b>` caveat in both READMEs, CHANGELOG.
- [ ] 5.5 Manual live check (`run-lazarobox` skill, isolated home, tmux; never the owner's real remotes): throwaway repo, LOCAL bare remote over the fake ssh script or a file path; ask each of fetch, pull, push, answer `y`, then check denial, protected-branch refusal and host-key notice.

- [ ] 5.0 BLOCKING: gate the push on the default branch of the remote (`ls-remote --symref` HEAD) as well as the protected list: refuse when the pushed branch is the remote default. Run `origins_ok` again right before the push, after the fetch and import.

## Archive (after S4)

- [ ] 6.5 At archive, confirm `openspec/specs/git-tools/spec.md` no longer says "Workers MUST NOT commit" and lists the remote verbs.
