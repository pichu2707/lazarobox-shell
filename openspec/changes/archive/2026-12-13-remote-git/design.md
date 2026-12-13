# Design: Remote git (fetch, pull, push with the user's credentials)

Change `remote-git`, issue #973 (remainder). Input: `proposal.md`, explore (design B + A hardening), owner answers of 2026-12-10. Read at origin/main after v1.57.0 (#987).

Every git behaviour marked **[A#]** is assumed from knowledge, not run. Each one has a test in S1a/S1b that must pass before the gate (list in "Assumed git behaviours").

## Technical Approach

Unjailed git runs only against a **scratch bare repo** that lazarobox writes byte by byte, never in the user's repo. Its inputs are a validated URL and a branch or sha taken from the ask the user answered. Everything that touches the user's repo runs in the existing toolchain jail: the reads, the import of fetched objects, the ff-only merge.

**Amended (S1f/S1g, section 11):** the scratch no longer borrows the real object store through `objects/info/alternates`. It becomes a persistent per-repo **store** that only lazarobox and its own unjailed git write. Fetches negotiate against the store's own refs. Pushes send a pack that a jailed step exported and the unjailed side verified. The unjailed git never opens a path a worker can write. D3, D4, D5, section 3 and the objects walk of S1c-S1e are superseded where section 11 says so.

```
 plan (no network)                 after an unmodified `y`
 ───────────────────               ─────────────────────────────────────────────
 jailed reads: branch, HEAD,       [git_net lock]
 origin/<b>, outgoing log,           NetScratch::create (0700, by hand)
 status, object format               origin check (config --show-origin)
 unjailed `config --local`           get-url re-check == pinned URL
   (read only): url/pushurl          UNJAILED net step (setsid, allowlist env,
 scratch get-url (insteadOf)            forced -c, timeout, FSIZE cap)
 validate URL ×2, protected        [git_write lock]  (fetch, pull only)
 → ApprovalAsk::GitRemote            JAILED import: fetch <scratch> → origin/<b>
                                     pull: status clean, is-ancestor, merge --ff-only
                                   scratch removed (Drop); stale ones swept
```

## Architecture Decisions

| # | Decision | Rejected alternatives | Rationale |
|---|---|---|---|
| D1 | Pure policy in `core/ai/tools/git/remote/` (no IO), runtime in `runtime/tools/git/net.rs`, host wiring in `runtime/tools/host/git_remote.rs` | Grow `host/git.rs` (already about 1000 lines) | Follows the existing split: core decides words, runtime owns processes, host owns asks. The pure code is unit-testable. |
| D2 | Scratch config, HEAD, refs and alternates **written by lazarobox**, not `git init` | `git init --bare --template=` | `git init` reads `init.templateDir` and the global config. Writing four small files is fully controlled. |
| D3 (superseded by D16) | Push from the scratch with alternates: `push <remote> <sha>:refs/heads/<b>` | `pack-objects` + `send-pack`; jailed push into the scratch first | Simplest option. One unjailed process. Only the closure of one sha is sent. A jailed copy would duplicate the history. |
| D4 (haves superseded by D15) | Fetch into the scratch, seeded with "have" refs (local `origin/<b>` and HEAD), then a **jailed** `fetch <scratch>` into the real repo | Unjailed fetch into the real repo (design A) | The user's repo never sees an unjailed git. This removes the TOCTOU and `.git` symlink residuals of design A. |
| D5 | `-c core.alternateRefsCommand=true` on every unjailed call | Let git list the alternate's refs | By default git starts a child `git for-each-ref` **inside the alternate**, which is the user's repo, and that child reads its planted config **[A5]**. `true` lists nothing; the seeded refs are the haves. |
| D6 | The scratch remote is named `lbx` (`remote.lbx.url`/`pushurl`, quoted values) | Pass the URL on argv; name it `origin` | `get-url --push --all` then applies the global `insteadOf`/`pushInsteadOf` exactly as the run will **[A9]**. The name `lbx` does not pick up global `remote.origin.*` keys. |
| D7 | Real global config is read: `GIT_CONFIG_GLOBAL` **unset** (not `/dev/null`), with `HOME` and `XDG_CONFIG_HOME` passed; system config kept | Set `GIT_CONFIG_GLOBAL=<~/.gitconfig>` | Git reads both `~/.gitconfig` and `$XDG_CONFIG_HOME/git/config` only when the variable is unset **[A7]**. Setting it to one path drops the other file. This is how "use the real global config" is implemented. |
| D8 | **Origin check** before each net step: unjailed `config --show-origin -z --list` in the scratch. Every `file:` origin must canonicalize outside every worker-writable place (derived from `toolchain_spec`/`jail_spec`: the root, the git dirs, caches, scratch parent). Only `file:` and `command line:` origins are accepted | Trust the global config by name | `NEVER_IN_HOME` and the ungranted `HOME` stop a worker from writing `~/.gitconfig` **by path**. They do not stop it through a dotfiles symlink into the project, a project rooted at `~/.config`, or an `include.path` into the root. The origin check covers includes too. |
| D9 | `setsid` + `RLIMIT_FSIZE` (1 GiB) in `pre_exec` for unjailed runs (new `spawn_net` in `runner.rs`) | `process_group(0)` as in `spawn_core` | With no controlling tty, ssh and git cannot open `/dev/tty` and steal the TUI **[A13]**. The group kill still works (pgid = pid). The FSIZE limit bounds a hostile pack. Precedent: `login_path.rs`, `watch.rs`. |
| D10 | New `Family::GitRemote`, linked from `GitWrite`. Workers get it under the #987 caps. Widen `FamilySet` to `u32` | Reuse `GitStage` | `FamilySet(u16)` holds 15 families today; this one is the 16th, which leaves no spare bit. The owner rule (Git **and** Git write rows) maps 1:1 onto the existing `capped`. |
| D11 | One ask variant `ApprovalAsk::GitRemote(Arc<RemoteAsk>)` with `op: Fetch \| Pull \| Push` | Three variants | It holds the same facts. One `needs_full_view` arm and one renderer. |
| D12 | Remote default branch is checked **at push time** with an unjailed `ls-remote --symref lbx HEAD` (same approved credentials) | Trust the local `origin/HEAD` | A worker can rewrite the local `origin/HEAD`. The server's own answer is authoritative. The local check (`FIXED_BASES`, `init.defaultBranch`, local `origin/HEAD`) still refuses at plan time. |
| D13 | `git_net` mutex serializes network steps; `git_write` is held only for import and merge, never during the network wait. Lock order is always `git_net` then `git_write` | One lock for everything | Local writes are never blocked behind a slow remote, and the order prevents deadlocks. |

## 1. Module layout

| File | Action | Content |
|---|---|---|
| `src/core/ai/tools/git/remote/mod.rs` | Create (S1a) | `RemoteOp`, `NET_HARDENING`, `net_base`, the argv builders, `scratch_files`, `check_origins` |
| `src/core/ai/tools/git/remote/url.rs` | Create (S1a) | `RemoteUrl`, `Scheme {Https, Ssh, Scp}`, `check_url`, `shown()`, `host()` |
| `src/core/ai/tools/git/remote/env.rs` | Create (S1a) | `NET_PASSED`, `NET_FIXED`, `net_env(read, ssh) -> Vec<(OsString,OsString)>`, `check_net_env` |
| `src/core/ai/tools/git/remote/notice.rs` | Create (S1a) | `NetFailure`, `classify(stderr, exit, timed_out)`, `notice(host, op)`, `parse_push_porcelain`, `tidy_remote` (sanitize + cap 2 KiB + redact) |
| `src/runtime/tools/runner.rs` | Modify (S1b) | `spawn_net(run, fsize)`: `spawn_with` with `setsid` + `setrlimit` in `pre_exec` |
| `src/runtime/tools/git/net.rs` | Create (S1b) | `NetCtx {git, ssh, scratch_parent, timeout, read}`, `NetScratch::create(parent, fmt, urls, haves)`, `sweep_stale(parent)`, `net_run`, `effective_urls`, `origins_ok`, `import` (jailed, via `jailed()` with `Dirs.ro += scratch`) |
| `src/runtime/tools/host/git_remote.rs` | Create (S2–S4) | `plan_fetch/pull/push`, `fetch/pull/push` (run with `reviewed`) |
| `core/ai/tools/mod.rs`, `registry.rs`, `orchestra/mod.rs`, `orchestra/run.rs`, `chat/approval.rs`, `app/run.rs`, `app/tool.rs`, `guard/calls.rs`, `runtime/tools/fs.rs`, `host.rs`, `host/files.rs`, `chat/prompts.rs` | Modify | `Call::GitFetch{branch: Option}`, `GitPull`, `GitPush`; family, caps, ask, prompt, routing, `git_net` mutex |
| `README.md`, `README.es.md`, `CHANGELOG.md` | Modify per slice | Same sections in both READMEs |

## 2. Unjailed environment (cleared, then exactly this)

| Name | Value | Why |
|---|---|---|
| `PATH` | `scrub()` output, minus any entry inside a worker-writable place | credential helpers (`!gh …`) resolve here |
| `HOME`, `USER` | inherited | `~/.ssh`, `known_hosts`, global config, helpers |
| `XDG_CONFIG_HOME` | inherited if absolute | XDG git config; `gh` hosts file |
| `SSH_AUTH_SOCK` | inherited | ssh-agent |
| `DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR` | inherited | **Kept**: `gh` keyring and `git-credential-libsecret` need the Secret Service. Same precedent as `gh_env`. The helper is user-configured and cannot be written by a worker (D8). |
| `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`, `NO_PROXY`/`no_proxy`, `SSL_CERT_FILE`, `SSL_CERT_DIR` | inherited | proxy and CA (with the system gitconfig) |
| `LC_ALL` | `C` | stable messages for `classify` |
| `GIT_TERMINAL_PROMPT` | `0` | no tty prompt |
| `GIT_ASKPASS` | `` (empty) | skips `core.askPass` and `SSH_ASKPASS` **[A1]** |
| `SSH_ASKPASS_REQUIRE` | `never` | ssh never runs an askpass program |
| `GCM_INTERACTIVE` | `never` | Git Credential Manager never opens a GUI |
| `GIT_SSH_COMMAND` | `<abs ssh> -o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no -o ForwardAgent=no -o ForwardX11=no -o ClearAllForwardings=yes -o PermitLocalCommand=no -o ConnectTimeout=15` | Beats `core.sshCommand` **[A2]**. Command-line `-o` beats `~/.ssh/config`, so the agent is never forwarded to a rewritten host and an unknown host fails **[A11]**. |

Dropped: every other `GIT_*` (`GIT_DIR`, `GIT_CONFIG_*`, `GIT_EXEC_PATH`, `GIT_SSH`, `GIT_SSL_*`, `GIT_TRACE*`), `GH_TOKEN`, `GITHUB_TOKEN`, `DISPLAY`, `WAYLAND_DISPLAY`, `SSH_ASKPASS`. `check_net_env` asserts the result, as `check_env` does for the jail. stdin is null; there is no tty (D9).

## 3. Scratch lifecycle

> **Superseded by section 11 (S1f).** The per-call scratch, its alternates, its seeded haves, the refusals of the real object store and the pid sweep are gone. What replaces them: section 11.3 and the "S1f notes" at the end.

- **Where**: `Scratch::unique(scratch_parent(host), "gitnet")` gives `$XDG_RUNTIME_DIR/lazarobox-run/gitnet-<pid>-<n>-<nanos>` (0700; parent 0700). A worker's jail grants only its own run dir, so it never reaches a sibling.
- **Contents** (written by `store_files`): `HEAD` (`ref: refs/heads/lbx`), `config` (`[core] repositoryformatversion, bare = true`; `[extensions] objectformat` for sha256; `[remote "lbx"] url = "<url>"` plus an optional `pushurl`). ~~`objects/info/alternates` and `refs/lbx/have-N`~~: the store has no alternates and no seeded refs. Values are quoted; the validator refuses `"`, `\` and controls.
- ~~**Refusals**: chained alternates, a symlinked `objects` dir, an objects dir outside the common dir.~~ Gone: the unjailed git never opens the real object store (D18).
- **Cleanup**: `Drop`/`finish` (existing). After a crash or kill, `sweep_stale(parent)` runs before every net op. It removes `gitnet-<pid>-*` when `kill(pid, 0)` says ESRCH, or when the dir is older than 24 h; at most 64 entries. `XDG_RUNTIME_DIR` is also emptied at logout.
- **Disk caps**: `RLIMIT_FSIZE` 1 GiB per file, the network timeout, and ENOSPC/SIGXFSZ mapped to a notice **[A16]**. The haves keep the usual fetch small.
- **Jailed import**: `jailed()` with `Dirs { ro: [scratch], rw: repo.dirs.rw }`, argv `base(dir)` + `-c protocol.file.allow=always` (only this call **[A6]**) + `fetch … <scratch> +refs/lbx/in:refs/remotes/origin/<b>`. `upload-pack` runs in the jail and reads only the scratch config (ours) **[A17]**.

## 4. Exact argv

`NET_BASE` (every unjailed call; `-c` pairs come after the global config, so they win **[A12]**):
`-c core.hooksPath=/dev/null -c core.fsmonitor=false -c core.pager=cat -c core.askPass= -c core.alternateRefsCommand=true -c protocol.allow=never -c protocol.https.allow=always -c protocol.ssh.allow=always -c transfer.fsckObjects=true -c gc.auto=0 -c maintenance.auto=false -c fetch.writeCommitGraph=false -c fetch.prune=false -c fetch.recurseSubmodules=false -c submodule.recurse=false -c push.recurseSubmodules=no -c push.followTags=false -c push.gpgSign=false -c push.pushOption= -c http.followRedirects=false -c http.extraHeader= -c http.cookieFile= -c core.commitGraph=false -c core.multiPackIndex=false -c pack.useBitmaps=false -c core.useReplaceRefs=false -c ssh.variant=ssh --no-pager --git-dir=<scratch>`.
`credential.helper` is **not** reset: the scratch has none, so only the system and global helpers apply. `url.*.insteadOf` comes only from system and global config.

| Step | Where | Argv after the base |
|---|---|---|
| origins | unjailed | `config --show-origin -z --list` |
| effective URL | unjailed | `remote get-url --all lbx`; push: `remote get-url --push --all lbx` (exactly one value) |
| fetch | unjailed | `fetch --no-tags --no-recurse-submodules --no-write-fetch-head --end-of-options lbx +refs/heads/<b>:refs/lbx/in` **[A8]** |
| fetched sha | unjailed | `rev-parse --verify --quiet refs/lbx/in^{commit}` |
| import | jailed | `base(dir)` + file allow + `fetch --no-tags --no-recurse-submodules --no-write-fetch-head --end-of-options <scratch> +refs/lbx/in:refs/remotes/origin/<b>` |
| pull checks | jailed | `status_argv` (refused unless only untracked entries); `merge-base --is-ancestor HEAD <sha>` |
| merge | jailed | `merge --ff-only --no-edit --no-autostash --no-stat --end-of-options <sha>` |
| remote HEAD | unjailed | `ls-remote --symref --end-of-options lbx HEAD` |
| push | unjailed | `push --porcelain --no-verify --no-follow-tags --no-signed --no-recurse-submodules --end-of-options lbx <sha>:refs/heads/<b>` **[A10]** |

`<b>` passes `check_branch`; `<sha>` is 40 or 64 hex characters. There is no `+` on the push, and no `--force`, `--tags`, `--delete` or `--mirror`.

URL validator (`check_url`, applied to the raw config value AND the effective URL):
- `https://host[:port]/path`: no userinfo at all, because a token is often stored as the user name.
- `ssh://[user@]host[:port]/path`, or scp-like `[user@]host:path`.
- user `[A-Za-z0-9._-]+`; host a DNS name or `[v6]`, never starting with `-`; path `[A-Za-z0-9._~/+@-]`, not starting with `-`; 512 bytes at most.
- Refused: `::`, every other scheme, `?`, `#`, `%`, whitespace, controls and format characters, quotes, backslash.
- After `redact()` the URL must be unchanged, otherwise it is refused.

### Host policy and known hosts (review C1)

`check_url` accepts only a public DNS name: no IP in any written form (dotted, short, decimal, hex, octal, IPv6), no name without a dot, no `localhost`, `*.localhost`, `*.local`, `*.internal`, `*.localdomain`, `*.home.arpa`. An sshd on this machine would run the `receive-pack` hooks of a repo a worker planted, as the user, outside the jail. `StrictHostKeyChecking=yes` adds a second wall: only names already in `known_hosts` are reachable, so a public name that resolves to loopback fails closed unless the user once trusted that key. The runner also resolves the host with `ssh -G` and applies the same filter to the resolved `hostname` (task 2.7), so a `~/.ssh/config` alias cannot point at a local host.

`credential.helper` is deliberately not reset (the user's credentials must reach the remote). The consequence: every helper the user configured globally or in the system config runs with the user's rights on each network step, and `check_origins` is what keeps a worker from adding one (it judges every config file and every `include.path` value).

## 5. Ask model

```rust
pub enum RemoteOp { Fetch, Pull, Push }
pub struct RemoteAsk {
    pub op: RemoteOp,
    pub url: String,          // effective URL, one clean line (validated, nothing secret left)
    pub host: String,         // shown first: "github.com" / "host:2222"
    pub branch: String,
    pub old: Option<String>,  // local refs/remotes/origin/<b> (all ops); None = new branch
    pub head: Option<String>, // push: the pinned sha; pull: HEAD at ask time
    pub commits: Vec<String>, // push: outgoing subjects, at most 10, clean lines
    pub more: usize,
    pub worker: Option<(WorkerKey, String)>,
}
```

The prompt is one line, e.g. `push 1a2b3c4 to github.com: origin/feat-x (3 commits; counted against the local origin/feat-x)`, with the full URL on a second line.

- `needs_full_view` is true for every `GitRemote` (chat or worker), so tiles never answer it.
- `is_worker`/`worker()` cover it.
- `answers_itself` returns `None`: there is no arm, and the code falls through.
- The key gate is the same as for `GitBranchDelete`: only an unmodified `y`; a held key never approves.
- The run re-checks, against the `reviewed` ask: the effective URL (recomputed from a fresh `config --local` read), the current branch, and for push HEAD == `head` (else "HEAD moved after the question; ask again"); for pull, HEAD == `head`.
- The worker label is set as in `host.rs:1048`.

## 6. Locking and time limits

| Step | Lock | Timeout |
|---|---|---|
| plan (jailed reads, local config read) | none | 30 s each (`TIMEOUT`) |
| sweep, scratch, origins, get-url | `git_net` | 10 s |
| network fetch / ls-remote / push | `git_net` only | 120 s (`NET_TIMEOUT`); ssh `ConnectTimeout=15` |
| import, status, is-ancestor | `git_net` + `git_write` | 30 s |
| merge --ff-only (post-merge hook in the jail) | `git_net` + `git_write` | 120 s (`COMMIT_TIMEOUT`) |

## 7. Error mapping (`classify`, LC_ALL=C; raw text follows as wrapped data)

| Signal | Notice |
|---|---|
| `Host key verification failed` | "ssh does not know <host>'s key: run `ssh -T <host>` once by hand, check the fingerprint, then ask again" |
| `Permission denied (publickey` | "ssh could not sign in to <host>: load the key in ssh-agent (`ssh-add`). A passphrase key without the agent, or a security key that needs a touch, cannot be used here" |
| `could not read Username`, `terminal prompts disabled`, `Authentication failed`, HTTP 401/403 | "no credentials for <host>: configure a credential helper (GitHub: `gh auth setup-git`)" |
| porcelain `!` with `non-fast-forward`/`fetch first` | "origin/<b> has commits you do not have: pull first" |
| `declined`, `protected branch` | "the remote refused the push (a protected branch or a server rule)" |
| `couldn't find remote ref` | "origin has no branch <b>" |
| `Could not resolve host`, `Connection refused/timed out` | "cannot reach <host>" |
| fsck error | "the remote sent objects that failed the integrity check; nothing was imported" |
| ENOSPC / SIGXFSZ | "not enough space for the download" |
| timeout | fetch/pull: "<host> did not answer in 120 s; nothing changed locally". push: "… the push may or may not have reached it: run git_fetch to check" |
| local: dirty tree / not ff / protected / detached / store busy / unsafe config origin | each has its own fixed refusal text |

## 8. Test seam and canary tests (no network)

- **Seam**: `NetCtx` takes `git`, `ssh` and `read`. The test `ssh` is a script that records its argv and env to a file, then runs `sh -c "$last_arg"` locally, so `git-upload-pack '/tmp/x/remote.git'` serves a temp bare "remote". Fetch and push then run end to end over ssh with no network. A second script prints `Host key verification failed.` and exits 255, for the notice tests. `HOME` is a temp dir with its own `.gitconfig`.
- **Canary**: the real repo gets a `.git/config` with `core.sshCommand`, `credential.helper=!canary`, `core.fsmonitor`, `core.askPass`, `url.<x>.insteadOf`, `include.path`, `core.alternateRefsCommand`, `uploadpack.packObjectsHook`, plus `pre-push`/`post-merge`/`reference-transaction` hooks. Each canary writes to an absolute path **outside every jail grant**: a marker there proves the canary ran unjailed. Run fetch, pull and push, then assert there is no marker. Jailed hook runs inside the root are allowed.
- **Per assumption**: one test each for [A1]–[A17], e.g. a global `core.sshCommand` loses to the env; a global `includeIf gitdir:<root>/` does not match the scratch **[A3]**; after a fetch the store has no alternates file and the real repo's files are unchanged **[A4, for the store]**; a recording `alternateRefsCommand` proves the default would start a child **[A5]**.
- Pure tests cover the URL table (`ext::`, `-oProxyCommand`, `https://tok@`, `git://`, `file:`, `http://`, a trailing `#`), the env allowlist, the argv shape and `classify`.

## 9. Slices (auto-chain, stacked-to-main; production lines only)

| # | Content | Est. |
|---|---|---|
| S1a | `remote/{mod,url,env,notice}.rs`, all pure; nothing uses it yet | ~260 |
| S1b | `spawn_net`, `net.rs` (scratch, sweep, origins, run, import); nothing uses it yet | ~230 |
| **Gate** | Fresh-context security review of S1a+S1b (env, argv, origins, scratch, canaries, [A1]–[A17] green) before S2 merges | – |
| S2 | `git_fetch`, `Family::GitRemote` + `u32`, caps, `RemoteAsk`, prompt, `git_net`, READMEs | ~350 |
| S3 | `git_pull` (status, is-ancestor, merge, notices) | ~200 |
| S4 | `git_push` (protected checks, outgoing log, `ls-remote --symref`, porcelain parse) | ~300 |

Worker plumbing (former S5) is folded into S2, because the family and ask arms are needed there.

## 10. Residual risks (both READMEs, "Remote git" section)

- The user approves a URL a worker rewrote. The ask shows the host first, and the docs say to read it. Pushed data then goes to that host.
- ~~The outgoing list is counted against local remote-tracking refs, which a worker can change.~~ R2 closed with two caveats (#1057): the question is still built from local refs (and says so), but after the `y` the real outgoing set is recounted in the lazarobox-owned store, never in the worker's repo, against the tip the `ls-remote` reported (existing branch), or against the remote's default tip (fetched into the store) and the other store tips (new branch). The ask records the full sorted list of outgoing shas; the push is refused, with a notice and nothing sent, when the real set holds any sha not in that list (identity, not count, so a merge cannot swap a commit). A new branch whose base is unknown to the store gets a notice to fetch the base branch first. Caveats: (1) for a new branch the check excludes the other store tips; a stale one (deleted or force-pushed on the remote) lets the push re-send commits the remote once held, outside the checked set, but only commits the remote had before or the user's own earlier pushed work, never a worker's commit, because the pinned sha is checked. (2) At most 500 outgoing commits (`Net::outgoing_limit`) can be verified, counted first both in the repo (before the question) and in the store; more is refused with `too many outgoing commits to verify (N, at most 500); push it yourself or split the branch`. Connections: an existing branch still makes one; a new branch makes one more, to fetch the default tip.
- The user's global `pre-push` hooks and `core.hooksPath` never run; `includeIf gitdir:` never matches; `hasconfig:remote.*.url` matches only on the URL.
- ~~Repos with `objects/info/alternates` are refused.~~ Superseded by section 11: the unjailed git no longer reads the real store, so such repos work. The jailed export reads what the jail can read.
- An unjailed git parses one pack per push that a worker controls (the jailed export), once, in `index-pack --strict`, before anything else reads it. These are bugs in git's parser, outside lazarobox's control. No race is left: the bytes are lazarobox's copy.
- Pull follows the same branch name on `origin`; `branch.<b>.merge` is ignored.
- A timeout during a push leaves the remote state unknown.

## Assumed git behaviours (each needs a test before the gate)

A1 empty `GIT_ASKPASS` disables `core.askPass` and `SSH_ASKPASS` · A2 `GIT_SSH_COMMAND` beats `core.sshCommand` · A3 `includeIf gitdir:` does not match the scratch · A4 fetch does not write the alternates file and stores objects only in the scratch · A5 the default alternate-refs path starts a child git in the alternate, and `alternateRefsCommand=true` stops it · A6 `protocol.file.allow=always` beats `protocol.allow=never` · A7 an unset `GIT_CONFIG_GLOBAL` reads both global files, and `--show-origin` lists included files · A8 `--end-of-options` works for fetch/push/merge/ls-remote on git 2.32 · A9 `get-url --push --all` applies `insteadOf`/`pushInsteadOf` · A10 a bare repo pushes a raw sha whose objects are only in the alternates · A11 BatchMode with StrictHostKeyChecking=yes fails fast on an unknown host · A12 a command-line `-c core.hooksPath` beats the global one · A13 after setsid, `/dev/tty` gives ENXIO · A14 global credential helpers apply in the scratch · A15 `transfer.fsckObjects` covers fetch · A16 RLIMIT_FSIZE ends git with a recognizable error · A17 the jailed import needs only read access to the scratch.

## Open Questions

- [ ] Should a `hasconfig:remote.*.url` include of the user apply? With D6 it does. Confirm this is wanted.
- [x] ~~Should chained-alternates repos be refused outright?~~ Resolved by section 11: the unjailed side never follows them, so they are allowed.
- [ ] Store disk use: is a per-repo copy of the fetched history acceptable by default, or should the first use show its size? (Section 11.5 proposes a one-time notice.)

## S1b notes (runner and scratch)

- `IdentitiesOnly=yes` is not forced any more. It stopped keys that only an agent holds (ssh-agent, hardware tokens without a `IdentityFile`), and the host and URL rules already bound what the key can reach.
- `KnownHostsCommand=none` needs OpenSSH 8.5 or later. The net step reads `ssh -V` (`ssh_known_hosts_command`); on an older or unreadable version only that option is left out and every other option stays. Nothing else fails open.
- `http.followRedirects=false` stays. A redirect gets its own notice (`NetFailure::Redirect`): set origin to the final URL, with `.git`.
- The scratch `config` is the only source of the URL: `get-url` must return exactly one value (`remote.<name>.url` is multi-valued, so a second value from any other config is refused).
- Runtime audit: `git/net.rs` may create dirs and files and remove its scratch dirs, and call `kill(pid, 0)`; `runner.rs` may `setsid` and `setrlimit(RLIMIT_FSIZE)`. Nothing else was widened.

## S1c notes (review gate fixes)

- ssh reads the config of the password-database home (`getpwuid`), not `$HOME`. The net step names one vetted file with `-F` (or `/dev/null`), forces `ProxyCommand=none` and `ProxyJump=none`, and runs `ssh -G` with the same `-o` options (without the proxy overrides, so a proxy in the config shows and is refused). ~~The system config (`/etc/ssh/ssh_config` and its includes) is still read and is vetted like the user one.~~ Corrected: with `-F` ssh does not read the system config (ssh(1)). S1h stops vetting it and fixes the notice (11.7).
- Every file that ssh or git read (configs, includes, known-hosts files, agent socket, `~/.gitconfig`, the XDG config, `/etc/gitconfig`) is judged by its nearest existing ancestor, canonicalized, whether or not it exists; a dangling link is refused. Env values that name a path get the same check.
- The scratch parent is not in `writable`: no worker rule reaches it, so no exemption is needed for the scratch config. It must be a real directory of the user with mode `& 077 == 0`; the scratch holds an `flock` while it lives.
- Residual risk, accepted: unjailed git parses packs a remote sends (and `pack.readReverseIndex=false`, `fetch.unpackLimit=1` and `transfer.unpackLimit=1` keep that surface small). A jailed pack step is a follow-up (tasks 7.5).
- Residual risk, accepted: an https URL whose public name resolves by DNS to a local address. Only local names are refused by suffix (`.local`, `.internal`, `.lan`, `.home`, `.corp`, `.intranet`, `.test`, ...).
- The unjailed tests that run the real ssh use a sandbox `-F` file plus `ProxyCommand=none` and `ProxyJump=none`; the system config is still read. **Corrected (S1h):** with `-F`, ssh does NOT read `/etc/ssh/ssh_config` (ssh(1)). See 11.7.

## 11. Object-store isolation (owner decision, judgment day round 3)

### 11.1 The hole

The unjailed git reads the real `<common>/objects` through the scratch alternates. A worker writes that store. After every pre-spawn check, and while git is already past the ssh or TLS handshake, the worker can plant `objects/info/alternates`, fanout-dir links or pack/idx links. It can also forge mtimes with `utimensat`. A push can then upload foreign objects (from another repo, given a known hash), or the step can be made to hang on a FIFO. No pre-spawn check can close a race against a process that reads later.

### 11.2 Decision

**The unjailed git never reads a worker-controlled path.** It runs only in a lazarobox-owned **store**. Objects reach the store in two ways only: from the vetted remote (unjailed fetch), and from a jailed export that lazarobox copies and verifies (push).

| # | Decision | Rejected alternatives | Rationale |
|---|---|---|---|
| D14 | The per-call scratch becomes a **persistent per-repo store**: a bare repo written by lazarobox, with no alternates file | Per-call scratch with alternates to the real store (today) | Removes the race at its root. The store's own refs are the negotiation base, so fetches stay incremental. |
| D15 | **Fetch negotiation: the store's refs** (`refs/lbx/tip/<sha256(b)>`: the SHA-256 of the branch name in hex, one path component of fixed length, so `feat` and `feat/x` never conflict as a file and a folder; written only after a vetted fetch or push). The first fetch of a repo downloads the branch history once | (a) Refs-only haves made from vetted shas. (b) Full fetch every time. (c) Shallow scratch (`depth=1`) | (a) Git sends `have` only for commits it holds, and a ref to a missing object is a broken repo, not a hint. (b) Each fetch re-downloads the whole history: the 1 GiB FSIZE cap breaks big repos, and a push would also need a full-closure export every time. (c) The jailed import from a shallow source needs `--update-shallow` once the history is missing locally, and that makes the user's repo shallow. The store costs disk (about the fetched history of the touched branches) and buys small fetches, small pushes and a negotiation base the worker cannot touch. |
| D16 | **Push: jailed export over a pipe.** A jailed `pack-objects --revs --stdout` (revs on stdin: `<sha>`, `--not`, store tips) writes to stdout. Lazarobox streams the bytes into a file it created in the store | Jailed `push`/`fetch` into the store (the jail would need write access to a place the unjailed git reads). A jail-written handoff file (link and replace races) | The jail is never granted write access to the store. The only handoff is a pipe, and the file is lazarobox's own copy, so it cannot change after the copy. |
| D17 | **Verify before push**: size cap while copying, `index-pack --strict`, a connectivity walk, and the pinned sha must be a commit | Trust the jailed exporter | The exporter runs the worker's config inside the jail, so its output is untrusted input, like a remote's pack. |
| D18 | **Delete** the objects walk, the identities, the window and their faults | Narrow the race with ctime and per-directory identities | ctime/identity checks only shrink the window: the read still happens after the last check. Accepting the risk was also rejected, because it is a confidentiality leak to a remote. |

Confidentiality bound: a push carries only objects in the closure of the pinned sha. That closure comes from the jailed export (what the jail can read, so the worker can read it anyway) or from the store (what this origin sent). Foreign objects outside the jail's reach cannot enter.

### 11.3 Where the store lives and why a worker cannot write it

- Path: `$XDG_STATE_HOME/lazarobox/remote-git/<key>/` (default `~/.local/state/...`). `<key>` = the first 32 hex chars of sha256(canonical common dir, NUL, canonical fetch URL), so a URL change starts a new store.
- Not `$XDG_RUNTIME_DIR`: that is tmpfs (RAM), and it is emptied at logout.
- Kept outside the jail grants:
  - The parent (`remote-git/`) passes `check_parent` (a real dir, ours, `mode & 077 == 0`) and `vet_files` against `writable`.
  - No `toolchain_spec`/`jail_spec` grant includes it. A test asserts this for every jail kind.
  - The jailed import gets it as `Dirs.ro` only.
- One `flock` on `<key>/` for the whole operation (another lazarobox instance gets a notice "remote git is busy for this repo"). `git_net` still serializes inside one process.
- Contents: `HEAD`, `config` (rewritten per operation: temp file then `rename`), empty `hooks/`, `refs/lbx/tip/<sha256(b)>`, `refs/lbx/in`, `objects/`, `incoming/` (0700), and `used` (touched per operation).
- Defence in depth: `objects/info/alternates` must not exist (`NotFound` only), or the store is refused and recreated.
- Sweep: stores whose `used` is older than 30 days and that are not locked are removed, at most 8 per call. Per-call `gitnet-*` scratch dirs and their pid sweep go away.
- Packs: when `objects/pack` holds more than 50 packs, an unjailed `repack -a -d -q` runs in the store under the same lock (hardened base, no network). It reads only the store.

### 11.4 Sequences

Fetch / pull:

```
lazarobox            store (unjailed git)          remote        jail (real repo)
  │ lock store, write config
  │ vet (version, origins, URL, host, pin) ───────────────────────┐
  │ fetch +refs/heads/<b>:refs/lbx/in ──► negotiates with refs/lbx/tip/* ──► server
  │ rev-parse refs/lbx/in^{commit} = S
  │ update-ref refs/lbx/tip/<sha256(b)> S
  │ [git_write] import: fetch <store> +refs/lbx/in:refs/remotes/origin/<b> ─────► (store ro)
  │ pull: status, is-ancestor, merge --ff-only S ─────────────────────────────────►
  └ unlock
```

Push:

```
lazarobox            store (unjailed git)          remote        jail (real repo)
  │ lock store, write config, vet (fetch + push URL)
  │ ls-remote --symref lbx HEAD refs/heads/<b>  → default D, remote tip R
  │ R not in store? fetch R's branch into store (incremental), tip updated
  │ [git_write] export: pack-objects --revs --stdout  (stdin: H, --not, tips)  ─►
  │ ◄══ pipe ══ bytes → store/incoming/export-<n>.pack (O_EXCL|O_NOFOLLOW, 0600, cap)
  │ index-pack --strict incoming/export-<n>.pack → rename idx/pack into objects/pack
  │ rev-parse --verify H^{commit} == H (pinned); rev-list --objects H --not <tips> ok
  │ push --porcelain lbx H:refs/heads/<b> ─────────────► server
  │ update-ref refs/lbx/tip/<sha256(b)> H
  └ unlock
```

### 11.5 Handoff rules (push)

- **Path:** `<store>/incoming/export-<pid>-<n>.pack`, created by lazarobox (`O_CREAT|O_EXCL|O_NOFOLLOW`, 0600) in a dir only it writes. The jail never gets a path.
- **Size:** the copy stops at `fsize` (1 GiB). Past that, the export's process group is killed, the file is removed, and the result is `NetFailure::ExportTooBig`. The export runs under a 120 s timeout (`COMMIT_TIMEOUT`), so a FIFO or a hang in the real repo ends there.
- **Verify (unjailed, in the store, hardened base):**
  - `index-pack --strict --stdin` is NOT used. lazarobox runs `index-pack --strict -o <idx> <pack>`, then renames `.pack` and then `.idx` into `objects/pack/pack-<hash>`. The hash comes from index-pack's stdout and must be 40 or 64 hex characters.
  - `rev-parse --verify --quiet <H>^{commit}` must print the pinned `H`.
  - `rev-list --objects --quiet <H> --not <tips>` must exit 0, so the closure is complete in the store.
  - Any failure gives `NetFailure::ExportBroken`, and the pack is removed.
- **The sha:** `H` is the HEAD pinned at ask time and re-checked after `y`. The push argv uses `H`, never a value read from the pack.
- **Tips:** the `--not` list = store tips. A tip the real repo lacks makes the export fail, and the notice says "run git_fetch first". The jailed answer can only make the pack bigger or make it fail. The checks above catch an incomplete pack.
- **First use:** the first operation on a repo prints a one-time notice: "remote git keeps a copy of origin's history for this repo in <path>".

### 11.6 What the existing code becomes

| Code | Fate |
|---|---|
| `identity_of`, `walk_objects`, `gone`, `Stat`, `Identity`, `inodes`, `NetScratch::{verify, verify_since, walk}`, `Vetted.window`, `OBJECTS_WALK_MAX` | Deleted |
| `NetFault::{ChainedAlternates, SymlinkedObjects, ObjectsOutside, ObjectsChanged}`, `NetFailure::ObjectsTooMany` and their notices | Deleted. The "absent then created `info`/`pack`" fault mapping goes away with them |
| `NetScratch::create` | Becomes `NetStore::open(parent, key, url, push_url, sha256)`: create or reuse, lock, rewrite config |
| `scratch_files` | Becomes `store_files`: no `alternates`, no `haves` (store refs are the haves) |
| `Vetted` | Kept (URL, host and pin vetting are unchanged). `scratch` holds the store path |
| `sweep_stale` (pid-based) | Becomes age-based `sweep_stores` |
| `import` | Unchanged, except `Dirs.ro = [store]` |
| `ls_remote_argv` | Also asks `refs/heads/<b>` |
| New | `export` (jailed, stdin revs, stdout to file), `install_export` (cap, index-pack, rename, checks), `NetFailure::{ExportTooBig, ExportBroken}`, jailed runner support for stdin bytes and stdout to a file |

Net effect: about 240 lines of race-narrowing code removed. The remaining checks are about who may write the store, not about when a worker writes the real one.

### 11.7 Small agreed items (S1h)

| Item | Design |
|---|---|
| `getpwuid_r` | `passwd_home` uses `getpwuid_r` with a growable buffer (ERANGE retry, 64 KiB max). The audit allowlist names it |
| ssh `Include` fails closed | Going past the existing caps (`MAX_FILES` 64, `MAX_DEPTH` 6), an unreadable or non-UTF-8 file, a glob that cannot be expanded, or a `%`/`${}` token: each is `NetFault::Config`. A relative include resolves against `~/.ssh` (user file) or `/etc/ssh` (system file). `~` is the passwd home, also in `files_named_by` |
| git relative `include.path` | Resolved against the directory of the including file (from `--show-origin`), then judged. No longer refused as `Relative` |
| `ssh -F` | With `-F`, ssh does not read `/etc/ssh/ssh_config`. `ssh_config_files` stops listing it. The `ssh_config: None` notice says "your ssh Host blocks are not used (ssh runs with -F /dev/null)" |
| Proxy | `check_no_proxy` also refuses `remote.lbx.proxy`. Every https step passes `-c http.proxy= -c http.<url>.proxy=`, plus a scoped `-c http.<url>.curloptResolve=` next to the plain one |
| DNS | A lookup budget of `min(step timeout, 10 s)`, separate from the step's own wait. At most 4 lookups in flight process-wide (atomic counter). Over that, `LookupTimeout` |
| Notices | `NetFailure::LookupTimeout(String)` and `NetFailure::Unreachable(Option<String>)` carry the host looked up (`None`: the host of the URL, for the stderr-classified case). `NetFailure` and `PushResult` are no longer `Copy` |
| `is_own` | `EAFNOSUPPORT` on bind or connect means "not own" (v6 disabled). Every other error still fails closed |

### 11.8 New assumptions (tests before the S1g gate)

- A18: `pack-objects --revs --stdout` with `H --not T…` on stdin gives a non-thin pack of exactly closure(H) − closure(T).
- A19: `index-pack --strict <file>` in the store refuses a corrupt object and a dangling link.
- A20: `push` from a store without alternates that holds the remote tip sends only H − tip.
- A21: a fetch into the store uses its own refs as haves (no `have-N` refs needed).
- A22: the jailed import (upload-pack on a read-only store) is incremental.

## S1f notes (store and fetch side)

- `NetStore::open(parent, writable, common, sha256, url, push_url)` (in `net/store.rs`) is the only maker of a store. `common` is only a name for the key (sha256 of `common`, NUL, the fetch URL, first 32 hex): it is never opened or canonicalized, so no worker path is touched. The caller passes the canonical common dir.
- Order: `vet_files(parent)` against the writable places, then make the parent (0700, recursive), `check_parent`, `sweep_stores`, make `<key>` (0700), `check_parent(<key>)`, `flock` (a second opener gets `NetFault::Busy`, "remote git is busy for this repo"), then the alternates check. An `objects/info/alternates` file (any entry that is not "not found") removes the whole store and ends with `NetFault::StoreAlternates`; the next open makes a clean one. This reconciles 11.3 ("refused and recreated") with the spec ("refused with a notice, no network step runs").
- `HEAD`, `config` and `used` are rewritten on every open through a temp file and a rename, so a key planted between two operations is gone. `hooks/` is created empty and never read (`core.hooksPath=/dev/null` is forced too).
- `store_parent(read)` gives `$XDG_STATE_HOME/lazarobox/remote-git`, else `$HOME/.local/state/lazarobox/remote-git` (the engram `state_dir` rule). `SHARED_IN_HOME` refuses `.local/state` as a grant by itself; the test `no_jail_grant_reaches_the_store_root` shows that no engine (Claude, Codex, Gemini), toolchain, or git spec lists the store root or any folder above or below it, and the import lists one store in `ro` only.
- `sweep_stores` removes `<32 hex>` folders unused for 30 days and not locked, at most 8 per call, from `open`. `used` is the clock, the folder time when it is missing.
- `set_tip(vetted, branch, sha)` is `update-ref refs/lbx/tip/<b> <sha>` (unjailed, in the store, no network) and needs the token of the same store. `repack` runs `repack -a -d -q` past 50 packs (every fetch keeps one pack: `fetch.unpackLimit=1`). The host (S2) calls both after `fetched_sha`; a failed `set_tip` is a visible notice, never silent.
- Known limit (removed in S1i): `refs/lbx/tip/<b>` was a file tree, so branches `feat` and `feat/x` could not both have a tip (git's directory/file conflict). The ref is now `refs/lbx/tip/<sha256(b)>`.
- `first_use()` returns the one-time notice naming the store path (only the open that made the store); showing it is S2's.
- The audit: `git/net/store.rs` joins `MAY_NET`; the net allowlist gains `DirBuilder` and `rename`, and loses `kill`, `ESRCH`, `pid_t`, `getpid` (the pid sweep is gone).
- Deleted: the objects walk, identities, window and their faults, the pid sweep, and the A10 test (a bare repo pushing from alternates; A20 replaces it in S1g). The planted-during-the-step scenario is covered here for fetch and for a push of what the store holds (`real_store_planted_during_the_network_step_has_no_effect`); S1g repeats it with the jailed export.
- Assumption tests: A21 and A22 run against the store; A18, A19 and A20 (real git, `remote/assume.rs`) pass, so the S1g design needs no change.

## S1g notes (push side)

- Host order per push (S2): `vet(Push)`, `ensure_tip(branch)` (asks `ls-remote HEAD refs/heads/<b>`; fetches only when no store tip is the remote's commit), `export(pinned sha)`, `install_export`, `push` (sets `refs/lbx/tip/<b>` after a porcelain pushed or up-to-date). `export` reads the store tips itself, so the `--not` list is never a caller value.
- The stream is `runner::spawn_streaming(run, stdin, cap, sink)`: stdin bytes in, stdout to a sink (at most `cap`, then the group is killed), stderr apart and short. The sink is a closure over the file `NetStore::new_export` made (`create_private`: `create_new`, `O_NOFOLLOW`, `0600`, in `incoming/`). `Incoming` removes `.pack`, `.idx` and `.rev` when dropped; `open` empties `incoming/` under the lock.
- `install_export` order: `index-pack --strict -o`, rename `.pack` then `.idx` to `pack-<hash>` (hash from index-pack's output, 40 or 64 hex), `rev-parse --verify H^{commit}` must print H, `rev-list --objects --quiet H --not <tips>` must exit 0. A failure removes what it installed unless the store already had that pack. `index-pack --strict` also refuses a missing link, so the walk guards a store that is already damaged.
- Failures: `ExportTooBig`, `ExportBroken`, `ExportNeedsFetch` (the jail's stderr names a bad object: a store tip the real repo lacks; the export runs with `LC_ALL=C`) and `NetFault::TipNotKept` (the push went out, the tip could not be written).

## S1i notes (judgment day round 4, design 11.9)

- **Tip ref (D15).** `tip_ref(branch)` is `refs/lbx/tip/<sha256 of the branch name, hex>`. The first design (the name in hex) broke at the longest branch name (200 bytes, 400 hex characters, past the 255 of a file name; found while testing). The hash is one path component of 64 characters, so no file/folder conflict whatever order `feat`, `feat/x`, `feat` are pushed, and no length problem. `tips_argv` and `parse_tips` read object names only, so they did not change.
- **Memory of the unjailed steps that parse worker bytes.** Two limits:
  - `index-pack --strict --max-input-size=<fsize>` for the export (the copy cap and `RLIMIT_FSIZE` stay).
  - `RLIMIT_DATA` of `DATA_LIMIT` (4 GiB) on every net spawn (`spawn_net(run, fsize, Some(data))`). `RLIMIT_DATA` counts the heap and private writable mappings (thread stacks too) and NOT the read-only mappings of packs, so a normal fetch of a big repo is unaffected; `RLIMIT_AS` would count the packs and is refused by the audit. It bounds what a hostile pack does: an object that claims a size git allocates for whole (commit, tree, delta; a blob past `core.bigFileThreshold` is streamed). Measured on this machine (git 2.47, 32 cores): `index-pack --strict` of a 24 MB pack of 4,600 commits runs at 256 MiB and fails at 128 MiB (thread stacks, about 8 MiB each); a pack claiming a 3 GiB commit is refused at 1 GiB with `fatal: Out of memory, malloc failed` and loads when the limit is above the claim. Every ordinary test of this module runs under a 1 GiB limit, so a normal fetch, push, export and `rev-list` fit.
  - Platforms: Linux enforces `RLIMIT_DATA` (since 4.7). macOS does not, so the limit is only set on Linux and is not promised elsewhere. The data limit is not a defence on macOS; there remain the FSIZE cap, the input cap and the timeout.
- **Store growth.**
  - At most `STORES_MAX` (16) stores under the parent. `open` evicts the oldest (`used`) stores that are not locked until the one being opened fits, never the one being opened; if every other one is in use it is `NetFault::StoresFull`, with a notice.
  - A store holds at most `STORE_MAX` (1 GiB, `NetSetup.store_max`, never above `fsize`: a repack writes one pack and `RLIMIT_FSIZE` bounds it; `NetCtx::new` refuses a larger value, and a repack killed by SIGXFSZ is `StoreTooBig`, not "full disk"). `vet` measures the store tree (files, links not followed); past the cap it runs `repack -a -d -q` (unjailed, no network) and measures again; still over is `NetFault::StoreTooBig(path, limit)` and the notice names the limit and the folder. The worst case on disk is `STORES_MAX x STORE_MAX` = 16 GiB. The notice says the history itself is over the limit and that removing the folder only resets the copy.
- **Audit.** `MAY_NET` is gone: `git/net.rs` (`write_all`, `remove_file`, `rename`; no `libc` name), `git/net/store.rs` (the store's writes, `flock`, `O_NOFOLLOW`) and `git/net/guard.rs` (no write; only `geteuid`, `getpwuid_r`, `passwd`, `ERANGE`, `uid_t`) each have their own list, with negative tests per file.
- **Origin check.** `nearest_real` moved to `core/.../remote` and the guard re-exports it. `check_origins` and the `PATH` filter resolve with it and fail closed: a dangling link, a loop or a `..` is refused (`OriginError::Unresolved`; a `PATH` entry is dropped). A `~/` include with `..` is refused. `origins_ok` takes its home from the step's `HOME` (absolute values only, as `net_env` passes it), else the passwd home, else `NetFault::Env("HOME")`; an empty or relative `XDG_CONFIG_HOME` counts as unset.
- **Install.** The pack and index moved by `install_export` are held by a drop guard from the first rename on, so a failed idx rename leaves no `pack-<hash>.pack`.
- **Open race.** After the lock, the held folder's device and inode must equal `symlink_metadata(dir)`; a mismatch (a sweep removed it between the make and the lock) gets one retry, then `NetFault::Busy`.
- **Include words.** `'` and `"` in an ssh `Include` word are refused (ssh reads a quote as the start of a quoted word, we as a letter).
- **CI skips.** The import, `jail_spec` and D18 tests that skip fail instead when `CI` is set (`s1i::skipped`).

### Deferred to S2 (the "S2 must" list is in tasks.md)

Repack ordering, the dbus abstract address, distinct timeout and IO notices, `lacks_a_tip` matching the sha, argv growth for tips, per-repo lookup gates, the `HostKeyAlias` notice and the `NO_SSH_CONFIG` producer.

### Round 5 notes

- `Env(name)`, `Origin(why, path)`, `Config(path)` and `StoreTooBig(path, limit)` notices name the variable or path and the remedy (`env_notice`, `origin_notice`). `check_origins_at` returns the refused path; `check_origins` keeps its old shape.
- A 4 GiB `STORE_MAX` (first S1i value) was wrong: it was above the 1 GiB `fsize`. It is 1 GiB now.

### Round 6 notes

- Every path or value in a notice goes through `notice::shown`: controls written out (`\n`, no raw ESC), bidi removed, secrets redacted, at most 120 characters with an ellipsis, `(empty)` when empty. This covers `Origin`, `Config` and the new `Include(word)`.
- `OriginError::Unjudgeable` is `~user`, `..`, `~/..` and `~/x` without a home ("cannot be expanded or judged here: use a literal absolute path"); `Relative` is a plain relative path or an empty value. A `Writable` include shows the absolute path that was judged.
- `NetFault::Include(word)` is a token, `~user`, glob, quote, unclosed quote or missing home in an ssh config word; it no longer reads as "in a place a worker can write" (that stays `Config(path)`).
- One SIGXFSZ constant and `hit_fsize(exit, signal)` in `notice.rs`.

### Round 7 notes

- `NetFault::Config(path)` is only the writable-place verdict. `NetFault::SshConfig(path, why)` names the other causes (`SshConfigWhy`): unreadable, not UTF-8, more than `MAX_FILES` files, `Include` deeper than `MAX_DEPTH`, and a path that cannot be resolved (also from `vet_files`). Each has its own text and goes through `shown`.
- A dangling link that `vet_files` meets is now `SshConfig(.., Unresolved)`, not `Config`.
- `shown` redacts before it cuts: a secret that straddles the 120-character cut is redacted whole. The `Include` text also names a trailing `/`.
