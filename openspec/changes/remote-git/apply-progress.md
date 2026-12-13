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

Round-2 items 1 to 6 done with strict TDD (tests first, failures recorded, then the fix). See `tasks.md` section S1e. Deferred to S1f: `getpwuid_r`, fail-closed ssh `Include`, relative `include.path`, `/etc/ssh/ssh_config` vetting.
