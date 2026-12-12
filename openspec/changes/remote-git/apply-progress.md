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
