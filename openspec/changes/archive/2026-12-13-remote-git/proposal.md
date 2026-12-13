# Proposal: Remote git (fetch, pull, push with the user's credentials)

## Intent

Issue #973, remaining part. The git tools (`git_status` ... `git_commit`, #987) stop at the local repository. A model or worker that has committed cannot bring in upstream work or publish its branch; the user leaves lazarobox to run `git fetch`, `git pull` and `git push` by hand.

The jail is why: it hides `HOME`, `~/.ssh`, the ssh agent, the credential helper and the global config (`GIT_CONFIG_GLOBAL=/dev/null`, `git_env` passes only `PATH HOME USER LANG LC_ALL TMPDIR TERM`). Only unauthenticated remotes work. Running git unjailed in the user's repo is unsafe: `.git/config` and hooks are writable by jailed workers (`core.sshCommand`, `credential.helper`, `fsmonitor`, `insteadOf`, `pre-push`, `post-merge`) and would run with the user's credentials.

Outcome: three tools, each asking every time, that reach `origin` with the user's own ssh-agent or credential helper, while nothing a worker planted in the repo can run outside the jail.

## Owner decisions (2026-12-10, binding)

1. Design B plus A's hardening. The unjailed network step only touches a lazarobox-made bare scratch repo, never the user's repo. Checkout and merge stay jailed.
2. Tools: `git_fetch`; `git_pull` (ff-only: fetch, then jailed `merge --ff-only`, refuses a dirty tree); `git_push` (one sha to `refs/heads/<current branch>`; no force, tags, delete or mirror; `--no-verify`).
3. Push to a protected branch (`main`, `master`, `develop`, `trunk`, the target of `origin/HEAD`) is refused. Workers may use the tools, with approval, under the #987 caps (Git and Git write rows; no proposer workers; no read-only goals).
4. Every fetch, pull and push asks. No per-session or per-remote memory. Only an unmodified `y` approves; held keys never approve; no approval mode, standing grant or auto-apply; agent-overview and task-board tiles never answer these asks (worker asks are answered in the chat only).
5. `GH_TOKEN` and `GITHUB_TOKEN` are not passed. Credentials come only from the user's credential helper (real global config, e.g. `gh auth git-credential`) or ssh-agent. Tokens in lazarobox's secrets area: follow-up, #916.
6. The root-owned system gitconfig (proxy, CA) applies to the network step. The user's global `pre-push` hooks and `includeIf` do not apply; documented.
7. Only `https` and ssh (`ssh://`, scp-like). `http://` and `git://` are refused. Only `origin` in v1.
8. Failures (unknown host key, passphrase key without agent, FIDO touch, auth failure) give a clear notice, e.g. "ssh once by hand". Never silent.
9. Remote output is untrusted: sanitized, capped, wrapped as data, URLs and userinfo redacted.

## Scope

### In Scope
- Pure policy: URL validator, protected-branch rule, env allowlist, forced `-c` set, argv builders, output sanitizer.
- Unjailed network runner bound to a scratch bare repo (clean config, no hooks, alternates to the real objects read-only).
- `git_fetch`, `git_pull`, `git_push` with one-line asks showing remote URL (redacted), branch and sha.
- Worker access under #987 caps; asks routed to the chat only.
- Notices for every refusal and network failure.
- README.md and README.es.md together, CHANGELOG `[Unreleased]`, per slice.

### Out of Scope / Non-goals
- Remotes other than `origin`; `http://`, `git://`, `file:`, `ext::`.
- Force push, tags, branch delete, mirror, push of a non-current branch, `pull --rebase` or merge commits.
- Token pass-through (`GH_TOKEN`, `GITHUB_TOKEN`); storing tokens (#916).
- Running the user's global hooks or `includeIf` sections.
- Remembered approvals, approval modes, tile answers.
- Submodule fetch; clone.

## Capabilities

### New Capabilities
- `git-remote`: the three tools, network runner, scratch repo, URL and branch policy, env allowlist, asks, failure notices, output handling.

### Modified Capabilities
- `git-tools`: toggles and verb boundary gain the remote verbs (Git write row).
- `agent-tools`: worker sessions get the remote verbs under #987 caps; their asks are answered in the chat only.
- `agent-overview`, `task-board`: tiles show a pending remote ask but never answer it.

## Approach

- **Fetch.** Unjailed `git fetch <url> <ref>` into the scratch repo; then jailed `git fetch <scratch>` into the real repo (`protocol.file` allowed for that call only, scratch read-only). Updates `refs/remotes/origin/<branch>`.
- **Pull.** Fetch, then jailed `merge --ff-only <sha>` under the `git_write` lock; refused on a dirty tree or a non-fast-forward.
- **Push.** Scratch receives the sha; unjailed `git push --no-verify <url> <sha>:refs/heads/<branch>`. URL and sha are pinned from the answered ask; a moved HEAD after the ask refuses.
- **Hardening of every unjailed call.** Rebuilt env (scrubbed `PATH`, `HOME`, `XDG_CONFIG_HOME`, `SSH_AUTH_SOCK`, `DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR`, proxy vars; every inherited `GIT_*` dropped); `GIT_TERMINAL_PROMPT=0`, empty `GIT_ASKPASS`, `GIT_SSH_COMMAND=ssh -o BatchMode=yes`; null stdin; new session; `core.hooksPath=/dev/null`, `protocol.allow=never` with https/ssh `always`, `transfer.fsckObjects=true`, `gc.auto=0`, `maintenance.auto=false`; timeout.
- **Reuse.** `run_check.rs` inert-config gate, `host/git.rs` reviewed-ask and lock pattern, `reauthor.rs` `remote_contains_argv`, `host/github.rs` `gh_env` as the precedent for unjailed env.

## Slices (auto-chain, stacked-to-main, <=400 production lines each)

| # | Content | Est. prod. lines |
|---|---|---|
| S1a | Pure policy (validator, protected branches, env, `-c` set, argv, sanitizer). Inert | ~230 |
| S1b | Unjailed runner and scratch repo. Inert | ~200 |
| Gate | Dedicated security review of S1a+S1b before S2 | - |
| S2 | `git_fetch` | ~320 |
| S3 | `git_pull` (ff-only) | ~280 |
| S4 | `git_push` | ~330 |
| S5 | Worker plumbing, unless folded per slice | ~150 |

## Affected Areas

| Area | Impact |
|---|---|
| `src/core/ai/tools/git/` (new remote policy module) | New |
| `src/runtime/tools/git.rs`, `src/runtime/tools/host/git.rs` | Modified: net runner, scratch, asks, lock |
| `src/core/ai/tools/git.rs` | Modified: verbs, hardening set |
| `src/runtime/run_check.rs` | Reused/modified: inert gate |
| Worker toolset, agent-overview and task-board tiles | Modified: caps, chat-only answers |

## Risks

| Risk | Likelihood | Mitigation |
|---|---|---|
| Planted repo config or hooks run unjailed | Med | Unjailed git never opens the user's repo; scratch has clean config; forced `-c`; tests per key |
| Credential exfiltration via a crafted URL (`ext::`, `-` prefix, userinfo, `insteadOf`) | Med | Validator; `protocol.allow=never`; URL read from config, pinned in the ask |
| Residual from A: TOCTOU between gate and exec; symlinks in `.git` (`refs/*.lock`) | Low under B | Real repo only touched by jailed git; scratch made fresh by lazarobox |
| A worker rewrites `remote.origin.url` to an attacker host; the user approves without reading | Med | The ask shows the full (redacted) URL and host; validator; helpers answer per host (e.g. `gh` only for its hosts); ssh-agent signs a session but never gives the key; pushed data still leaks, so the host must be visible |
| Alternates expose objects the remote should not get | Low | Push sends one sha's closure only; no mirror or tags |
| Global `includeIf`/`pre-push` silently skipped; user expects them | Med | Documented in both READMEs; notice text |
| Blocking network (host-key prompt, FIDO touch, slow remote) | Med | BatchMode, no prompts, null stdin, timeout, clear notice |
| Untrusted remote text reaches the model | Med | Sanitize, cap, wrap as data, redact URLs |
| Git behaviour assumed from knowledge, not run | Med | Each claim confirmed by temp-repo tests (`cargo test`) |

## Rollback Plan

Each slice is one revertible PR. S1a/S1b expose nothing. Reverting S2-S5 removes the tools; scratch repos are lazarobox-owned temporary data and safe to delete. The user's repo only gains ordinary remote-tracking refs and fast-forwards. No config keys beyond the existing Git rows.

## Dependencies

- #987 git write tools (merged in v1.57.0): `git_write` lock, caps, reviewed ask.
- `git` and `ssh` on `PATH`; user's ssh-agent or credential helper.

## Success Criteria

- [ ] Fetch, pull and push to a private `origin` work over ssh-agent and over `gh auth git-credential`, each after an unmodified `y`.
- [ ] A hook or `core.sshCommand`/`credential.helper`/`fsmonitor` planted in the repo never runs (temp-repo tests).
- [ ] Push to `main` (or the `origin/HEAD` target), force, tag, delete and `http://` URLs are refused with a notice.
- [ ] Pull refuses a dirty tree and a non-fast-forward.
- [ ] Every network failure shows a notice; tile keys never answer a remote ask.
- [ ] Security review of S1a+S1b passed before S2 merges.

## Proposal question round

Answered by the owner on 2026-12-10 (decisions 3-7 above). Open for spec/design: whether `git_fetch` alone could sit under the Git row instead of Git write (assumed: all three need Git write).
